use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
            AuctionHouse, InventoryResult, MSG_AUCTION_HELLO_Server,
            SMSG_AUCTION_COMMAND_RESULT_AuctionCommandAction as Action,
            SMSG_AUCTION_COMMAND_RESULT_AuctionCommandResult as BidResult,
            SMSG_AUCTION_COMMAND_RESULT_AuctionCommandResultTwo as ResultTwo,
            SMSG_AUCTION_COMMAND_RESULT,
        },
        Guid,
    },
};
use lyracore_shared::auction::{auction_notice, bid_increment, market_of, AuctionRefusal};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{Rollback, Unhandled};
use crate::{
    auction::{self as auctions, game_auction, native::BidRefusal, AuctionNotice},
    game_item_random_property, game_item_template, game_player_spell, game_spell_effect,
    game_world_entity,
};

enum Query {
    Browse(codec::AuctionBrowseRequest),
    Owner(u32),
    Bidder(u32, Vec<u32>),
}

pub(super) fn browse(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    body: &[u8],
) -> Result<(), Rollback> {
    let request = codec::decode_auction_browse(body).map_err(|cause| cause.to_string())?;
    super::actor(ctx, guid)?;
    if crate::peer::realm_shard(ctx).is_some() {
        return super::realm_auction::browse(ctx, connection, guid, request.auctioneer_guid, body);
    }
    let Some(house) = auctions::auction_house_for_interaction(ctx, guid, request.auctioneer_guid)
    else {
        return Ok(());
    };
    let (rows, total) = page(ctx, guid, house.id, Query::Browse(request));
    Ok(super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_AUCTION_LIST_RESULT(Box::new(codec::build_auction_list_result(
            &rows,
            total,
            crate::time::now(ctx).to_micros_since_unix_epoch(),
        ))),
        false,
    )?)
}

pub(super) fn hello(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), String> {
    super::actor(ctx, guid)?;
    let Some(house) = auctions::auction_house_for_interaction(ctx, guid, npc) else {
        return Ok(());
    };
    let packet = ServerOpcodeMessage::MSG_AUCTION_HELLO(Box::new(MSG_AUCTION_HELLO_Server {
        auctioneer: Guid::new(npc),
        auction_house: AuctionHouse::try_from(house.id).map_err(|cause| cause.to_string())?,
    }));
    super::send(ctx, connection, packet, false)
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    use ClientOpcodeMessage as C;
    let packet = match message {
        C::MSG_AUCTION_HELLO(request) => {
            return Ok(hello(ctx, connection, guid, request.auctioneer.guid())?);
        }
        C::CMSG_AUCTION_LIST_OWNER_ITEMS(request) => {
            if forwards(ctx, guid)? {
                return realm(
                    ctx,
                    connection,
                    guid,
                    C::CMSG_AUCTION_LIST_OWNER_ITEMS(request),
                );
            }
            let Some(house) =
                auctions::auction_house_for_interaction(ctx, guid, request.auctioneer.guid())
            else {
                return Ok(());
            };
            let (rows, total) = page(ctx, guid, house.id, Query::Owner(request.list_from));
            ServerOpcodeMessage::SMSG_AUCTION_OWNER_LIST_RESULT(Box::new(
                codec::build_auction_owner_list_result(
                    &rows,
                    total,
                    crate::time::now(ctx).to_micros_since_unix_epoch(),
                ),
            ))
        }
        C::CMSG_AUCTION_LIST_BIDDER_ITEMS(request) => {
            if forwards(ctx, guid)? {
                return realm(
                    ctx,
                    connection,
                    guid,
                    C::CMSG_AUCTION_LIST_BIDDER_ITEMS(request),
                );
            }
            let Some(house) =
                auctions::auction_house_for_interaction(ctx, guid, request.auctioneer.guid())
            else {
                return Ok(());
            };
            let (rows, total) = page(
                ctx,
                guid,
                house.id,
                Query::Bidder(request.start_from_page, request.outbid_item_ids),
            );
            ServerOpcodeMessage::SMSG_AUCTION_BIDDER_LIST_RESULT(Box::new(
                codec::build_auction_bidder_list_result(
                    &rows,
                    total,
                    crate::time::now(ctx).to_micros_since_unix_epoch(),
                ),
            ))
        }
        C::CMSG_AUCTION_SELL_ITEM(request) => {
            let forward = forwards(ctx, guid)?;
            if request.starting_bid == 0 || request.auction_duration_in_minutes == 0 {
                return Ok(());
            }
            if request.starting_bid > 2_000_000_000 || request.buyout > 2_000_000_000 {
                return Err(Rollback::reply(
                    command(
                        0,
                        Action::Started {
                            result2: ResultTwo::ErrNotEnoughMoney,
                        },
                    ),
                    "auction price exceeds client limit",
                )
                .into());
            }
            if request.buyout != 0 && request.starting_bid > request.buyout {
                // No Auction exists yet to supply the higher bidder fields.
                return Err(Rollback::reply(
                    command(
                        0,
                        Action::Started {
                            result2: ResultTwo::ErrHigherBid {
                                auction_outbid3: 0,
                                higher_bidder2: Guid::new(0),
                                new_bid2: 0,
                            },
                        },
                    ),
                    "auction starting bid exceeds buyout",
                )
                .into());
            }
            if forward {
                return realm(ctx, connection, guid, C::CMSG_AUCTION_SELL_ITEM(request));
            }
            let auction_id = auctions::native::list(
                ctx,
                guid,
                request.auctioneer.guid(),
                request.item.guid(),
                auctions::ListingTerms {
                    start_bid: request.starting_bid,
                    buyout: request.buyout,
                    duration_minutes: request.auction_duration_in_minutes,
                },
            )
            .map_err(|refusal| {
                Rollback::reply(
                    command(
                        0,
                        Action::Started {
                            result2: result_two(refusal),
                        },
                    ),
                    refusal.as_tag(),
                )
            })?;
            command(
                auction_id,
                Action::Started {
                    result2: ResultTwo::Ok,
                },
            )
        }
        C::CMSG_AUCTION_PLACE_BID(request) => {
            let forward = forwards(ctx, guid)?;
            if request.auction_id == 0 || request.price.as_int() == 0 {
                return Err(Rollback::reply(
                    bid_refusal(0, &AuctionRefusal::ItemNotFound.into()),
                    "invalid bid",
                )
                .into());
            }
            if forward {
                return realm(ctx, connection, guid, C::CMSG_AUCTION_PLACE_BID(request));
            }
            let price = auctions::native::bid(
                ctx,
                guid,
                request.auctioneer.guid(),
                request.auction_id,
                request.price.as_int(),
            )
            .map_err(|refusal| bid_rollback(request.auction_id, refusal))?;
            command(
                request.auction_id,
                Action::BidPlaced {
                    result: BidResult::Ok {
                        auction_outbid1: bid_increment(price),
                    },
                },
            )
        }
        C::CMSG_AUCTION_REMOVE_ITEM(request) => {
            if forwards(ctx, guid)? {
                return realm(ctx, connection, guid, C::CMSG_AUCTION_REMOVE_ITEM(request));
            }
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(request.auctioneer.guid())
                .is_none()
            {
                return Ok(());
            }
            auctions::native::cancel(ctx, guid, request.auctioneer.guid(), request.auction_id)
                .map_err(|refusal| {
                    if refusal == AuctionRefusal::NotEnoughMoney {
                        Rollback::silent(refusal.as_tag())
                    } else {
                        Rollback::reply(
                            command(
                                0,
                                Action::Removed {
                                    result2: ResultTwo::ErrDatabase,
                                },
                            ),
                            refusal.as_tag(),
                        )
                    }
                })?;
            command(
                request.auction_id,
                Action::Removed {
                    result2: ResultTwo::Ok,
                },
            )
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(super::send(ctx, connection, packet, false)?)
}

/// Runs the actor Gate; true when the Realm, not this World, answers the request.
fn forwards(ctx: &ReducerContext, guid: u64) -> Result<bool, Rollback> {
    super::actor(ctx, guid)?;
    Ok(crate::peer::realm_shard(ctx).is_some())
}

fn realm(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    Ok(super::realm_auction::receive(
        ctx, connection, guid, message,
    )?)
}

pub(super) fn command(auction_id: u32, action: Action) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_AUCTION_COMMAND_RESULT(Box::new(SMSG_AUCTION_COMMAND_RESULT {
        auction_id,
        action,
    }))
}

pub(super) fn result_two(refusal: AuctionRefusal) -> ResultTwo {
    match refusal {
        AuctionRefusal::ItemNotFound => ResultTwo::ErrItemNotFound,
        // vmangos AuctionHouseHandler answers AUCTION_ERR_INVENTORY with EQUIP_ERR_ITEM_NOT_FOUND.
        AuctionRefusal::ItemNotListable => ResultTwo::ErrInventory {
            inventory_result2: InventoryResult::ItemNotFound,
        },
        AuctionRefusal::NotEnoughMoney => ResultTwo::ErrNotEnoughMoney,
        AuctionRefusal::InvalidTerms | AuctionRefusal::Database => ResultTwo::ErrDatabase,
    }
}

fn page(
    ctx: &ReducerContext,
    guid: u64,
    house: u32,
    query: Query,
) -> (Vec<codec::AuctionView>, u32) {
    let Some(user) = crate::helpers::acting_entity_by_guid(ctx, guid) else {
        return (Vec::new(), 0);
    };
    let viewer = viewer(ctx, &user);
    page_for(ctx, &viewer, Some(&user), house, query)
}

#[derive(spacetimedb::SpacetimeType)]
pub struct Viewer {
    pub guid: u64,
    pub level: u32,
    pub class: u8,
    pub learned: Vec<u32>,
}

pub(super) fn viewer(ctx: &ReducerContext, actor: &crate::WorldEntity) -> Viewer {
    Viewer {
        guid: actor.guid,
        level: actor.level,
        class: actor.class(),
        learned: ctx
            .db
            .game_player_spell()
            .by_character()
            .filter(actor.guid)
            .map(|spell| spell.spell_id)
            .collect(),
    }
}

fn matches_name(base: &str, search: &str, suffix: impl FnOnce() -> Option<String>) -> bool {
    if search.is_empty() {
        return true;
    }
    if base.is_empty() {
        return false;
    }
    let base = base.to_lowercase();
    base.contains(search)
        || suffix().is_some_and(|suffix| {
            !suffix.is_empty() && format!("{base} {}", suffix.to_lowercase()).contains(search)
        })
}

fn meets_requirements(
    ctx: &ReducerContext,
    viewer: &Viewer,
    user: Option<&crate::WorldEntity>,
    item: &crate::ItemTemplate,
) -> bool {
    use lyracore_shared::race_class::{mask_admits, ZeroMask};

    if let Some(user) = user {
        return crate::items::check_can_use(ctx, user, item).is_ok();
    }
    // The Realm has only the viewer fields the World sent with this query.
    mask_admits(item.allowed_class, viewer.class, ZeroMask::AdmitsNone)
        && u32::from(item.required_level) <= viewer.level
        && (item.required_spell == 0 || viewer.learned.contains(&item.required_spell))
}

fn known_recipe(ctx: &ReducerContext, viewer: &Viewer, item: &crate::ItemTemplate) -> bool {
    const RECIPE: u8 = 9;
    item.class == RECIPE
        && item.spellid_1 != 0
        && ctx
            .db
            .game_spell_effect()
            .id()
            .find(lyracore_package_delta::packed_spell_effect_id(
                item.spellid_1,
                0,
            ))
            .is_some_and(|effect| {
                effect.trigger_spell != 0 && viewer.learned.contains(&effect.trigger_spell)
            })
}

fn page_for(
    ctx: &ReducerContext,
    viewer: &Viewer,
    user: Option<&crate::WorldEntity>,
    house: u32,
    query: Query,
) -> (Vec<codec::AuctionView>, u32) {
    let guid = viewer.guid;
    let (mut rows, offset) = match &query {
        Query::Browse(request) => (
            ctx.db.game_auction().iter().collect::<Vec<_>>(),
            request.offset,
        ),
        Query::Owner(offset) => (
            ctx.db.game_auction().by_owner().filter(guid).collect(),
            *offset,
        ),
        Query::Bidder(offset, refresh) => {
            // vmangos counts refreshes in request order, even repeats, before current bids.
            let mut bids = ctx
                .db
                .game_auction()
                .by_highest_bidder()
                .filter(guid)
                .collect::<Vec<_>>();
            bids.sort_unstable_by_key(|row| row.id);
            let rows = refresh
                .iter()
                .filter_map(|id| ctx.db.game_auction().id().find(*id))
                .chain(bids)
                .collect();
            (rows, *offset)
        }
    };
    let proficiency = codec::learned_proficiency(viewer.class, &viewer.learned);
    let name = if let Query::Browse(request) = &query {
        request.name.to_lowercase()
    } else {
        String::new()
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    rows.retain(|row| {
        if market_of(row.house) != market_of(house)
            || row.expires_at.to_micros_since_unix_epoch() <= now
        {
            return false;
        }
        let Query::Browse(request) = &query else {
            return true;
        };
        ctx.db
            .game_item_template()
            .entry()
            .find(row.item_entry)
            .is_some_and(|item| {
                const CHEST: u32 = 5;
                const ROBE: u8 = 20;
                request.minimum_level.is_none_or(|minimum| {
                    item.required_level >= minimum
                        && request
                            .maximum_level
                            .is_none_or(|maximum| item.required_level <= maximum)
                }) && request.inventory_type.is_none_or(|wanted| {
                    u32::from(item.inventory_type) == wanted
                        || (wanted == CHEST && item.inventory_type == ROBE)
                }) && request
                    .item_class
                    .is_none_or(|wanted| u32::from(item.class) == wanted)
                    && request
                        .item_subclass
                        .is_none_or(|wanted| u32::from(item.subclass) == wanted)
                    && request.quality.is_none_or(|wanted| item.quality >= wanted)
                    && (!request.usable_only
                        || (proficiency.can_equip(item.class, item.subclass)
                            && meets_requirements(ctx, viewer, user, &item)
                            && !known_recipe(ctx, viewer, &item)))
                    && matches_name(&item.name, &name, || {
                        if row.random_property_id == 0 {
                            return None;
                        }
                        ctx.db
                            .game_item_random_property()
                            .property_id()
                            .find(row.random_property_id)
                            .map(|property| property.suffix)
                    })
            })
    });
    match query {
        Query::Browse(_) => rows.sort_unstable_by_key(|row| (row.buyout, row.id)),
        Query::Owner(_) => rows.sort_unstable_by_key(|row| row.id),
        Query::Bidder(..) => {}
    }
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    (
        rows.into_iter()
            .skip(offset as usize)
            .take(50)
            .map(|row| codec::AuctionView {
                id: row.id,
                item_entry: row.item_entry,
                item_stack_count: row.item_stack_count,
                item_enchant_id: row.item_enchant_id,
                owner_guid: row.owner_guid,
                start_bid: row.start_bid,
                buyout: row.buyout,
                highest_bidder_guid: row.highest_bidder_guid,
                highest_bid: row.highest_bid,
                expires_at_micros: row.expires_at.to_micros_since_unix_epoch(),
                random_property_id: row.random_property_id,
            })
            .collect(),
        total,
    )
}

pub(crate) fn notice(ctx: &ReducerContext, row: &AuctionNotice) {
    let Ok(house) = AuctionHouse::try_from(row.house) else {
        spacetimedb::log::warn!(
            "auction notice {} has an unknown house {}",
            row.id,
            row.house
        );
        return;
    };
    let packet = match row.kind {
        auction_notice::OUTBID | auction_notice::WON => {
            ServerOpcodeMessage::SMSG_AUCTION_BIDDER_NOTIFICATION(Box::new(
                codec::build_auction_bidder_notification(
                    house,
                    row.auction_id,
                    row.bidder_guid,
                    row.bid,
                    row.out_bid,
                    row.item_entry,
                    row.random_property_id,
                ),
            ))
        }
        auction_notice::SOLD | auction_notice::EXPIRED | auction_notice::NEW_BID => {
            ServerOpcodeMessage::SMSG_AUCTION_OWNER_NOTIFICATION(Box::new(
                codec::build_auction_owner_notification(
                    row.auction_id,
                    row.bid,
                    row.out_bid,
                    row.bidder_guid,
                    row.item_entry,
                    row.random_property_id,
                ),
            ))
        }
        auction_notice::REMOVED => ServerOpcodeMessage::SMSG_AUCTION_REMOVED_NOTIFICATION(
            Box::new(codec::build_auction_removed_notification(
                row.auction_id,
                row.item_entry,
                row.random_property_id,
            )),
        ),
        _ => {
            spacetimedb::log::warn!("auction notice {} has an unknown kind {}", row.id, row.kind);
            return;
        }
    };
    if crate::peer::world_shard(ctx).is_some() {
        super::realm_auction::notice(ctx, row.recipient_guid, packet);
        return;
    }
    super::send_to_character(ctx, row.recipient_guid, packet, super::EncodeFailure::Panic);
}

pub(super) fn bid_rollback(id: u32, refusal: BidRefusal) -> Rollback {
    if let BidRefusal::Auction(AuctionRefusal::NotEnoughMoney) = refusal {
        return Rollback::silent("auction bid exceeds balance");
    }
    Rollback::reply(
        bid_refusal(id, &refusal),
        format!("auction bid: {refusal:?}"),
    )
}

pub(super) fn bid_refusal(id: u32, refusal: &BidRefusal) -> ServerOpcodeMessage {
    let (id, result) = match *refusal {
        BidRefusal::Auction(AuctionRefusal::ItemNotFound) => (0, BidResult::ErrItemNotFound),
        BidRefusal::Auction(_) => (id, BidResult::ErrDatabase),
        BidRefusal::Own => (0, BidResult::ErrBidOwn),
        BidRefusal::BelowStart => (0, BidResult::ErrBidIncrement),
        BidRefusal::Increment => (id, BidResult::ErrBidIncrement),
        BidRefusal::HigherBid {
            bidder_guid,
            current_bid,
            minimum_increment,
        } => (
            id,
            BidResult::ErrHigherBid {
                auction_outbid2: minimum_increment,
                higher_bidder: Guid::new(bidder_guid),
                new_bid: current_bid,
            },
        ),
    };
    command(id, Action::BidPlaced { result })
}

// Older Worlds sent only the offset. Any following words are refresh IDs.
pub(super) fn bidder_body(offset: u32, refresh: Vec<u32>) -> Vec<u8> {
    std::iter::once(offset)
        .chain(refresh)
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn bidder_query(body: &[u8]) -> Result<Query, String> {
    let (words, remainder) = body.as_chunks::<4>();
    let (offset, refresh) = words.split_first().ok_or("missing bidder offset")?;
    if !remainder.is_empty() {
        return Err("invalid bidder refresh IDs".into());
    }
    Ok(Query::Bidder(
        u32::from_le_bytes(*offset),
        refresh.iter().copied().map(u32::from_le_bytes).collect(),
    ))
}

pub(super) fn realm_page(
    ctx: &ReducerContext,
    viewer: &Viewer,
    house: u32,
    kind: u8,
    body: &[u8],
) -> Result<ServerOpcodeMessage, String> {
    let query = match kind {
        0 => Query::Browse(codec::decode_auction_browse(body).map_err(|error| error.to_string())?),
        1 => Query::Owner(u32::from_le_bytes(
            body.try_into().map_err(|_| "invalid Listing offset")?,
        )),
        2 => bidder_query(body)?,
        _ => return Err("unknown Listing query".into()),
    };
    let (rows, total) = page_for(ctx, viewer, None, house, query);
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    Ok(match kind {
        0 => ServerOpcodeMessage::SMSG_AUCTION_LIST_RESULT(Box::new(
            codec::build_auction_list_result(&rows, total, now),
        )),
        1 => ServerOpcodeMessage::SMSG_AUCTION_OWNER_LIST_RESULT(Box::new(
            codec::build_auction_owner_list_result(&rows, total, now),
        )),
        _ => ServerOpcodeMessage::SMSG_AUCTION_BIDDER_LIST_RESULT(Box::new(
            codec::build_auction_bidder_list_result(&rows, total, now),
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auction_name_search_includes_the_listed_property_suffix() {
        let suffix = || Some("of the Bear".to_owned());
        assert!(matches_name("Blade", "blade of the", suffix));
        assert!(matches_name("Blade", "bear", suffix));
        assert!(!matches_name("Blade", "bear", || None));
        assert!(!matches_name("", "bear", suffix));
        assert!(matches_name("Blade", "lade", || panic!("base matched")));
    }

    #[test]
    fn a_missing_auction_replies_before_an_unfunded_offer_is_silenced() {
        use crate::native::rollback::replies_in;
        let missing = bid_rollback(41, AuctionRefusal::ItemNotFound.into()).into_reducer_error();
        assert_eq!(
            replies_in(&missing).unwrap(),
            vec![(0x25b, vec![0, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0])]
        );
        let short = bid_rollback(41, AuctionRefusal::NotEnoughMoney.into()).into_reducer_error();
        assert!(replies_in(&short).unwrap().is_empty());
    }

    #[test]
    fn realm_bidder_queries_preserve_offsets_and_ordered_refresh_ids() {
        for ids in [vec![], vec![19, 7, 19]] {
            let body = bidder_body(50, ids.clone());
            if ids.is_empty() {
                assert_eq!(body, 50u32.to_le_bytes());
            }
            let Query::Bidder(offset, refresh) = bidder_query(&body).unwrap() else {
                panic!("expected bidder query");
            };
            assert_eq!(offset, 50);
            assert_eq!(refresh, ids);
            assert!(bidder_query(&body[1..]).is_err());
        }
    }

    #[test]
    fn a_listing_vmangos_refuses_for_the_item_answers_the_inventory_pair() {
        assert_eq!(
            result_two(AuctionRefusal::ItemNotListable),
            ResultTwo::ErrInventory {
                inventory_result2: InventoryResult::ItemNotFound
            }
        );
        assert_eq!(
            result_two(AuctionRefusal::ItemNotFound),
            ResultTwo::ErrItemNotFound,
            "a zero item guid, or an Auction or Character that is not there, answers the bare code"
        );
    }
}
