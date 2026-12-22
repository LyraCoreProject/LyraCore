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
use lyracore_shared::auction::{
    auction_notice, bid_increment, market_of, AuctionMarket, AuctionRefusal,
};
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, Table};

use super::{Rollback, Unhandled};
use crate::{
    auction::{self as auctions, game_auction, native::BidRefusal, AuctionNotice},
    game_faction, game_item_random_property, game_item_template, game_player_spell,
    game_spell_effect, game_world_entity,
    reputation::game_player_reputation,
    skill::game_player_skill,
};

#[table(accessor = game_native_world_peer, name = "volatile_game_native_world_peer")]
pub struct WorldPeer {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub address: u128,
}
crate::outside_table_catalog!(game_native_world_peer);

#[reducer]
pub fn native_world_peer(ctx: &ReducerContext, peer: String) -> Result<(), String> {
    let connection_id = super::connection_id(ctx)?;
    let ip = peer
        .parse::<std::net::IpAddr>()
        .map_err(|_| "invalid world address")?;
    // Addresses only need equality across Worlds. Keep the literal out of the auction log.
    let digest = blake3::hash(ip.to_canonical().to_string().as_bytes());
    let address = u128::from_le_bytes(digest.as_bytes()[..16].try_into().unwrap());
    ctx.db.game_native_world_peer().insert(WorldPeer {
        connection_id,
        address,
    });
    Ok(())
}

pub(super) fn forget_peer(ctx: &ReducerContext, connection: ConnectionId) {
    ctx.db
        .game_native_world_peer()
        .connection_id()
        .delete(connection);
}

#[derive(Default, spacetimedb::SpacetimeType)]
pub(crate) struct SearchSession {
    pub locale: u8,
    pub address: u128,
}

pub(crate) fn search_session(ctx: &ReducerContext, guid: u64) -> SearchSession {
    let Some(player) = super::world_session(ctx, guid) else {
        return SearchSession::default();
    };
    SearchSession {
        locale: player.locale,
        address: ctx
            .db
            .game_native_world_peer()
            .connection_id()
            .find(player.connection_id)
            .map_or(0, |peer| peer.address),
    }
}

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

pub(crate) fn hello(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    auctioneer: u64,
) -> Result<(), String> {
    super::actor(ctx, guid)?;
    let Some(house) = auctions::auction_house_for_interaction(ctx, guid, auctioneer) else {
        return Ok(());
    };
    let packet = ServerOpcodeMessage::MSG_AUCTION_HELLO(Box::new(MSG_AUCTION_HELLO_Server {
        auctioneer: Guid::new(auctioneer),
        auction_house: AuctionHouse::try_from(house.id).map_err(|cause| cause.to_string())?,
    }));
    super::send(ctx, connection, packet, false)
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep auction opcode handling together with auctioneer validation"
)]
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
            if crate::auth::trial_restricted(ctx, guid) {
                return Err(Rollback::reply(
                    command(
                        0,
                        Action::Started {
                            result2: ResultTwo::ErrRestrictedAccount,
                        },
                    ),
                    "trial account cannot use auctions",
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
                use auctions::native::ListingRefusal;
                let failed = |reason| {
                    command(
                        0,
                        Action::Started {
                            result2: result_two(reason),
                        },
                    )
                };
                match refusal {
                    ListingRefusal::Auction(reason) => Rollback::reply(failed(reason), reason.as_tag()),
                    ListingRefusal::AccountLimit => Rollback::messages(
                        [
                            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
                                "You have reached the limit of active auctions on your account.".into(),
                            ))),
                            failed(AuctionRefusal::Database),
                        ],
                        "auction account limit",
                    ),
                }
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
            if crate::auth::trial_restricted(ctx, guid) {
                return Err(Rollback::reply(
                    command(
                        0,
                        Action::BidPlaced {
                            result: BidResult::ErrRestrictedAccount,
                        },
                    ),
                    "trial account cannot use auctions",
                )
                .into());
            }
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
            if !crate::gameobject::is_gameobject_guid(request.auctioneer.guid())
                && ctx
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
    let usable = matches!(&query, Query::Browse(request) if request.usable_only);
    let (viewer, eligibility) = viewer(ctx, &user, usable);
    page_for(
        ctx,
        &viewer,
        eligibility.as_ref(),
        house,
        query,
        search_session(ctx, guid),
    )
}

#[derive(spacetimedb::SpacetimeType)]
pub struct Viewer {
    pub guid: u64,
    pub level: u32,
    pub class: u8,
    pub learned: Vec<u32>,
}

// Keep Viewer unchanged for queued Query requests from older Worlds.
#[derive(spacetimedb::SpacetimeType)]
pub struct Eligibility {
    pub race: u8,
    pub dead: bool,
    pub highest_rank: u8,
    pub skills: Vec<AuctionSkill>,
    pub standings: Vec<AuctionStanding>,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct AuctionSkill {
    pub line: u32,
    pub value: u16,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct AuctionStanding {
    pub faction: u32,
    pub standing: i32,
}

pub(super) fn viewer(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    usable: bool,
) -> (Viewer, Option<Eligibility>) {
    let mut viewer = Viewer {
        guid: actor.guid,
        level: actor.level,
        class: actor.class(),
        learned: Vec::new(),
    };
    if !usable {
        return (viewer, None);
    }
    viewer.learned = ctx
        .db
        .game_player_spell()
        .by_character()
        .filter(actor.guid)
        .map(|spell| spell.spell_id)
        .collect();
    let eligibility = Eligibility {
        race: actor.race(),
        dead: actor.dead,
        highest_rank: crate::honor::highest_rank(ctx, actor.guid),
        skills: ctx
            .db
            .game_player_skill()
            .by_character()
            .filter(actor.guid)
            .map(|skill| AuctionSkill {
                line: skill.skill_line,
                value: crate::skill::effective_skill(ctx, &skill, false),
            })
            .collect(),
        standings: ctx
            .db
            .game_player_reputation()
            .by_character()
            .filter(actor.guid)
            .map(|row| AuctionStanding {
                faction: row.faction_id,
                standing: row.standing,
            })
            .collect(),
    };
    (viewer, Some(eligibility))
}

fn matches_name(
    locale: u8,
    base: &str,
    search: &str,
    suffix: impl FnOnce() -> Option<String>,
) -> bool {
    if search.is_empty() {
        return true;
    }
    if base.is_empty() {
        return false;
    }
    let base = base.to_lowercase();
    base.contains(search)
        || suffix().is_some_and(|suffix| {
            if suffix.is_empty() {
                return false;
            }
            let suffix = suffix.to_lowercase();
            super::locale::item_name(locale, &base, &suffix).contains(search)
        })
}

impl Eligibility {
    fn skill(&self, line: u32) -> Option<u16> {
        self.skills
            .iter()
            .find(|skill| skill.line == line)
            .map(|skill| skill.value)
    }

    // ItemPrototype::GetProficiencySkill, with Player::CanUseItem's fist override.
    fn proficient(
        &self,
        item: &crate::ItemTemplate,
        fallback: lyracore_shared::item::Proficiency,
    ) -> bool {
        use lyracore_shared::item::{item_class, weapon_subclass};
        let line = match (item.class, item.subclass) {
            (item_class::ARMOR, 1) => 415,
            (item_class::ARMOR, 2) => 414,
            (item_class::ARMOR, 3) => 413,
            (item_class::ARMOR, 4) => 293,
            (item_class::ARMOR, 6) => 433,
            (item_class::WEAPON, weapon_subclass::FISHING_POLE) => {
                crate::skill::skill_line::FISHING
            }
            (item_class::WEAPON, 17) => 253,
            (item_class::WEAPON, 0..=8 | 10 | 13 | 15 | 16 | 18 | 19) => {
                crate::skill::weapon_subclass_to_skill_line(item.subclass)
            }
            _ => return true,
        };
        // Some Characters have armor passives without seeded armor lines.
        self.skill(line).map_or_else(
            || item.class == item_class::ARMOR && fallback.can_equip(item.class, item.subclass),
            |value| value != 0,
        )
    }
}

fn meets_requirements(
    viewer: &Viewer,
    eligibility: Option<&Eligibility>,
    proficiency: lyracore_shared::item::Proficiency,
    item: &crate::ItemTemplate,
    base_standing: impl FnOnce(u32, u8) -> Option<i32>,
) -> bool {
    use crate::items::{
        meets_required_honor_rank, meets_required_reputation, meets_required_skill,
    };
    use lyracore_shared::race_class::{mask_admits, ZeroMask};

    if !mask_admits(item.allowed_class, viewer.class, ZeroMask::AdmitsNone)
        || u32::from(item.required_level) > viewer.level
        || (item.required_spell != 0 && !viewer.learned.contains(&item.required_spell))
    {
        return false;
    }
    let Some(user) = eligibility else {
        // Legacy usable-only requests lack the World skill and reputation snapshot.
        return proficiency.can_equip(item.class, item.subclass);
    };
    if user.dead
        || !mask_admits(item.allowed_race, user.race, ZeroMask::AdmitsNone)
        || !meets_required_honor_rank(u32::from(user.highest_rank), item.required_honor_rank)
        || !user.proficient(item, proficiency)
    {
        return false;
    }
    if item.required_skill != 0 {
        let skill = user.skill(item.required_skill).filter(|value| *value != 0);
        if !meets_required_skill(item.required_skill, item.required_skill_rank, skill) {
            return false;
        }
    }
    let faction = item.required_reputation_faction;
    if faction == 0 {
        return true;
    }
    let standing = user
        .standings
        .iter()
        .find(|row| row.faction == faction)
        .map(|row| row.standing)
        .or_else(|| base_standing(faction, user.race));
    meets_required_reputation(faction, item.required_reputation_rank, standing)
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
    eligibility: Option<&Eligibility>,
    house: u32,
    query: Query,
    session: SearchSession,
) -> (Vec<codec::AuctionView>, u32) {
    use crate::auction::game_auction_lock;
    use lyracore_shared::constants::localized_text::{ITEM, PROPERTY_SUFFIX};
    let available = |id| {
        auctions::available_for(
            ctx.db.game_auction_lock().auction_id().find(id),
            session.address,
        )
    };
    // BuildListAuctionItems advances the unfiltered iterator before skipping locked rows.
    let unfiltered = matches!(&query, Query::Browse(r) if r.name.is_empty()
        && r.minimum_level.is_none() && r.maximum_level.is_none()
        && r.item_class.is_none() && r.item_subclass.is_none() && r.quality.is_none()
        && r.inventory_type.is_none() && !r.usable_only);
    let guid = viewer.guid;
    let (mut rows, offset) = match &query {
        Query::Browse(request) => {
            let auctions = ctx.db.game_auction();
            let houses = auctions.by_house();
            let rows = match market_of(house) {
                AuctionMarket::Alliance => houses.filter(1u32..=3).collect::<Vec<_>>(),
                AuctionMarket::Horde => houses.filter(4u32..=6).collect(),
                AuctionMarket::Neutral => {
                    houses.filter(0u32).chain(houses.filter(7u32..)).collect()
                }
            };
            (rows, request.offset)
        }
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
    let base_standing = |id: u32, race| {
        ctx.db
            .game_faction()
            .faction_id()
            .find(id)
            .filter(|faction| faction.reputation_index >= 0)
            .map(|faction| faction.base_standing_for(race, viewer.class))
    };
    let name = if let Query::Browse(request) = &query {
        request.name.to_lowercase()
    } else {
        String::new()
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    rows.retain(|row| {
        if !auctions::known_house(ctx, row.house)
            || market_of(row.house) != market_of(house)
            || row.expires_at.to_micros_since_unix_epoch() <= now
        {
            return false;
        }
        let Query::Browse(request) = &query else {
            return true;
        };
        if !unfiltered && !available(row.id) {
            return false;
        }
        ctx.db
            .game_item_template()
            .entry()
            .find(row.item_entry)
            .is_some_and(|mut item| {
                if !name.is_empty() {
                    if item.name.is_empty() {
                        return false;
                    }
                    super::locale::apply(ctx, session.locale, ITEM, row.item_entry, &mut item.name);
                }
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
                    && request
                        .quality
                        .is_none_or(|wanted| u32::from(item.quality) >= wanted)
                    && (!request.usable_only
                        || ((!row.item_soulbound || row.owner_guid == viewer.guid)
                            && meets_requirements(
                                viewer,
                                eligibility,
                                proficiency,
                                &item,
                                base_standing,
                            )
                            && !known_recipe(ctx, viewer, &item)))
                    && matches_name(session.locale, &item.name, &name, || {
                        if row.random_property_id == 0 {
                            return None;
                        }
                        ctx.db
                            .game_item_random_property()
                            .property_id()
                            .find(row.random_property_id)
                            .map(|mut property| {
                                super::locale::apply(
                                    ctx,
                                    session.locale,
                                    PROPERTY_SUFFIX,
                                    row.random_property_id,
                                    &mut property.suffix,
                                );
                                property.suffix
                            })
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
            .filter(|row| !unfiltered || available(row.id))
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
    eligibility: Option<&Eligibility>,
    house: u32,
    kind: u8,
    body: &[u8],
    session: SearchSession,
) -> Result<ServerOpcodeMessage, String> {
    let query = match kind {
        0 => Query::Browse(codec::decode_auction_browse(body).map_err(|error| error.to_string())?),
        1 => Query::Owner(u32::from_le_bytes(
            body.try_into().map_err(|_| "invalid Listing offset")?,
        )),
        2 => bidder_query(body)?,
        _ => return Err("unknown Listing query".into()),
    };
    let (rows, total) = page_for(ctx, viewer, eligibility, house, query, session);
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
    fn usable_search_checks_race_life_effective_skill_honor_and_standing() {
        let viewer = Viewer {
            guid: 42,
            level: 30,
            class: 3,
            learned: vec![77],
        };
        let proficiency = codec::learned_proficiency(viewer.class, &viewer.learned);
        let mut user = Eligibility {
            race: 4,
            dead: false,
            highest_rank: 6,
            skills: vec![AuctionSkill {
                line: 171,
                value: 145,
            }],
            standings: Vec::new(),
        };
        let mut item = crate::ItemTemplate::blank(1, "Recipe");
        item.class = 9;
        item.allowed_race = 8;
        item.allowed_class = 4;
        item.required_level = 30;
        item.required_spell = 77;
        item.required_skill = 171;
        item.required_skill_rank = 145;
        item.required_honor_rank = 6;
        item.required_reputation_faction = 72;
        item.required_reputation_rank = 4;
        let usable = |user: &Eligibility, item: &crate::ItemTemplate| {
            meets_requirements(&viewer, Some(user), proficiency, item, |id, race| {
                assert_eq!((id, race), (72, 4));
                Some(3000)
            })
        };
        assert!(usable(&user, &item));
        user.standings.push(AuctionStanding {
            faction: 72,
            standing: 2999,
        });
        assert!(!usable(&user, &item));
        user.standings[0].standing = 3000;
        assert!(usable(&user, &item));
        user.dead = true;
        assert!(!usable(&user, &item));
        user.dead = false;
        user.race = 1;
        assert!(!usable(&user, &item));
        user.race = 4;
        user.highest_rank = 5;
        assert!(!usable(&user, &item));
        user.highest_rank = 6;
        user.skills[0].value = 144;
        assert!(!usable(&user, &item));
        item.required_skill_rank = 0;
        user.skills[0].value = 0;
        assert!(!usable(&user, &item));
        user.skills.clear();
        assert!(!usable(&user, &item));
    }

    #[test]
    fn usable_fist_weapons_require_fist_skill_even_with_unarmed_skill() {
        use crate::skill::skill_line::{FIST, UNARMED};
        let mut user = Eligibility {
            race: 1,
            dead: false,
            highest_rank: 0,
            skills: vec![AuctionSkill {
                line: UNARMED,
                value: 100,
            }],
            standings: Vec::new(),
        };
        let mut item = crate::ItemTemplate::blank(1, "Claw");
        item.class = 2;
        item.subclass = 13;
        let proficiency = codec::learned_proficiency(1, &[]);
        assert!(!user.proficient(&item, proficiency));
        user.skills.push(AuctionSkill {
            line: FIST,
            value: 1,
        });
        assert!(user.proficient(&item, proficiency));
    }

    #[test]
    fn localized_property_search_observes_word_order_and_spacing() {
        let suffix = || Some("곰의".to_owned());
        assert!(matches_name(1, "검", "곰의 검", suffix));
        assert!(!matches_name(1, "검", "검 곰의", suffix));
        for locale in [4, 5] {
            assert!(matches_name(locale, "劍", "熊之劍", || Some(
                "熊之".into()
            )));
            assert!(!matches_name(locale, "劍", "熊之 劍", || Some(
                "熊之".into()
            )));
        }
        assert!(matches_name(2, "Épée", "épée de l’ours", || Some(
            "de l’Ours".into()
        )));
    }

    #[test]
    fn auction_name_search_includes_the_listed_property_suffix() {
        let suffix = || Some("of the Bear".to_owned());
        assert!(matches_name(0, "Blade", "blade of the", suffix));
        assert!(matches_name(0, "Blade", "bear", suffix));
        assert!(!matches_name(0, "Blade", "bear", || None));
        assert!(!matches_name(0, "", "bear", suffix));
        assert!(matches_name(0, "Blade", "lade", || panic!("base matched")));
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
