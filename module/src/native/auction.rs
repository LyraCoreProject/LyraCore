use std::collections::{HashMap, HashSet};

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

fn view(row: auctions::Auction) -> codec::AuctionView {
    codec::AuctionView {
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
    }
}

fn page_for(
    ctx: &ReducerContext,
    viewer: &Viewer,
    eligibility: Option<&Eligibility>,
    house: u32,
    query: Query,
    session: SearchSession,
) -> (Vec<codec::AuctionView>, u32) {
    let guid = viewer.guid;
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let listed = |row: &auctions::Auction| {
        auctions::known_house(ctx, row.house)
            && market_of(row.house) == market_of(house)
            && row.expires_at.to_micros_since_unix_epoch() > now
    };
    let (rows, offset) = match query {
        Query::Browse(request) => {
            let auctions = ctx.db.game_auction();
            let houses = auctions.by_house();
            let rows: Box<dyn Iterator<Item = _>> = match market_of(house) {
                AuctionMarket::Alliance => Box::new(houses.filter(1u32..=3)),
                AuctionMarket::Horde => Box::new(houses.filter(4u32..=6)),
                AuctionMarket::Neutral => {
                    Box::new(houses.filter(0u32).chain(houses.filter(7u32..)))
                }
            };
            return browse_page(
                rows.filter(listed),
                &request,
                guid,
                session.locale,
                &auctions::locked_against(ctx, session.address),
                item_search(ctx, viewer, eligibility, &request, session.locale),
                |property| suffix(ctx, session.locale, property),
            );
        }
        Query::Owner(offset) => {
            let mut rows: Vec<_> = ctx
                .db
                .game_auction()
                .by_owner()
                .filter(guid)
                .filter(listed)
                .collect();
            rows.sort_unstable_by_key(|row| row.id);
            (rows, offset)
        }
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
                .filter(listed)
                .collect();
            (rows, offset)
        }
    };
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    let page = rows.into_iter().skip(offset as usize).take(PAGE);
    (page.map(view).collect(), total)
}

const PAGE: usize = 50;

/// One page of the matching Listings, and their count. It asks `item` once per Item entry.
fn browse_page(
    listings: impl Iterator<Item = auctions::Auction>,
    request: &codec::AuctionBrowseRequest,
    viewer: u64,
    locale: u8,
    locked: &HashSet<u32>,
    item: impl Fn(u32) -> Option<String>,
    suffix: impl Fn(u32) -> Option<String>,
) -> (Vec<codec::AuctionView>, u32) {
    // BuildListAuctionItems advances the unfiltered iterator before skipping locked rows.
    let unfiltered = request.name.is_empty()
        && request.minimum_level.is_none()
        && request.maximum_level.is_none()
        && request.item_class.is_none()
        && request.item_subclass.is_none()
        && request.quality.is_none()
        && request.inventory_type.is_none()
        && !request.usable_only;
    let search = request.name.to_lowercase();
    let mut items = HashMap::new();
    let mut names = HashMap::new();
    let mut rows: Vec<_> = listings
        .filter(|row| {
            if request.usable_only && row.item_soulbound && row.owner_guid != viewer {
                return false;
            }
            let name = items
                .entry(row.item_entry)
                .or_insert_with(|| item(row.item_entry));
            let Some(name) = name else {
                return false;
            };
            let property = row.random_property_id;
            let named = search.is_empty()
                || *names.entry((row.item_entry, property)).or_insert_with(|| {
                    matches_name(locale, name, &search, || {
                        (property != 0).then(|| suffix(property)).flatten()
                    })
                });
            named && (unfiltered || !locked.contains(&row.id))
        })
        .map(view)
        .collect();
    rows.sort_unstable_by_key(|row| (row.buyout, row.id));
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    let page = rows
        .into_iter()
        .skip(request.offset as usize)
        .filter(|row| !unfiltered || !locked.contains(&row.id))
        .take(PAGE)
        .collect();
    (page, total)
}

fn suffix(ctx: &ReducerContext, locale: u8, property: u32) -> Option<String> {
    use lyracore_shared::constants::localized_text::PROPERTY_SUFFIX;
    let row = ctx
        .db
        .game_item_random_property()
        .property_id()
        .find(property)?;
    let mut suffix = row.suffix;
    super::locale::apply(ctx, locale, PROPERTY_SUFFIX, property, &mut suffix);
    Some(suffix)
}

/// Names an Item that passes every filter of `request` except the name.
fn item_search<'a>(
    ctx: &'a ReducerContext,
    viewer: &'a Viewer,
    eligibility: Option<&'a Eligibility>,
    request: &'a codec::AuctionBrowseRequest,
    locale: u8,
) -> impl Fn(u32) -> Option<String> + 'a {
    use lyracore_shared::constants::localized_text::ITEM;
    let proficiency = codec::learned_proficiency(viewer.class, &viewer.learned);
    let base_standing = |id: u32, race| {
        ctx.db
            .game_faction()
            .faction_id()
            .find(id)
            .filter(|faction| faction.reputation_index >= 0)
            .map(|faction| faction.base_standing_for(race, viewer.class))
    };
    move |entry| {
        let mut item = ctx.db.game_item_template().entry().find(entry)?;
        let passes = in_category(request, &item)
            && (!request.usable_only
                || (meets_requirements(viewer, eligibility, proficiency, &item, base_standing)
                    && !known_recipe(ctx, viewer, &item)));
        if !passes {
            return None;
        }
        if !request.name.is_empty() && !item.name.is_empty() {
            super::locale::apply(ctx, locale, ITEM, entry, &mut item.name);
        }
        Some(item.name)
    }
}

fn in_category(request: &codec::AuctionBrowseRequest, item: &crate::ItemTemplate) -> bool {
    const CHEST: u32 = 5;
    const ROBE: u8 = 20;
    // A maximum level counts only beside a minimum.
    request.minimum_level.is_none_or(|minimum| {
        item.required_level >= minimum
            && request
                .maximum_level
                .is_none_or(|maximum| item.required_level <= maximum)
    }) && request.inventory_type.is_none_or(|wanted| {
        u32::from(item.inventory_type) == wanted || (wanted == CHEST && item.inventory_type == ROBE)
    }) && request
        .item_class
        .is_none_or(|wanted| u32::from(item.class) == wanted)
        && request
            .item_subclass
            .is_none_or(|wanted| u32::from(item.subclass) == wanted)
        && request
            .quality
            .is_none_or(|wanted| u32::from(item.quality) >= wanted)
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

    const LOCALE: u8 = 1;

    struct Market {
        listings: Vec<auctions::Auction>,
        items: HashMap<u32, crate::ItemTemplate>,
        suffixes: HashMap<u32, String>,
        locked: HashSet<u32>,
        viewer: Viewer,
    }

    impl Market {
        fn random(roll: &mut impl FnMut(u32) -> u32) -> Self {
            const WORDS: [&str; 5] = ["Robe", "Blade", "Épée", "곰", ""];
            let items = (1..=30)
                .filter(|entry| entry % 10 != 0)
                .map(|entry| {
                    let name = WORDS[roll(5) as usize];
                    let mut item = crate::ItemTemplate::blank(entry, name);
                    item.class = [2, 4][roll(2) as usize];
                    item.subclass = roll(3) as u8;
                    item.quality = roll(4) as u8;
                    item.required_level = roll(4) as u8 * 10;
                    item.inventory_type = [5, 20, 1][roll(3) as usize];
                    item.allowed_class = [1, 2, 3][roll(3) as usize];
                    (entry, item)
                })
                .collect();
            let suffixes = [(1, "of the Robe"), (2, "of the Bear"), (3, "")]
                .map(|(id, suffix)| (id, suffix.to_owned()))
                .into();
            let listings: Vec<_> = (1..=roll(400))
                .map(|id| auctions::Auction {
                    id,
                    item_entry: 1 + roll(30),
                    item_soulbound: roll(4) == 0,
                    owner_guid: 40 + u64::from(roll(4)),
                    buyout: roll(20) * 100,
                    random_property_id: roll(5),
                    ..listing()
                })
                .collect();
            let locked = (1..=400).filter(|_| roll(5) == 0).collect();
            let viewer = Viewer {
                guid: 42,
                level: 25,
                class: 1,
                learned: vec![],
            };
            Self {
                listings,
                items,
                suffixes,
                locked,
                viewer,
            }
        }

        fn usable(&self, item: &crate::ItemTemplate) -> bool {
            let proficiency = codec::learned_proficiency(self.viewer.class, &[]);
            meets_requirements(&self.viewer, None, proficiency, item, |_, _| None)
        }

        fn page(
            &self,
            request: &codec::AuctionBrowseRequest,
            read: impl Fn(u32),
        ) -> (Vec<u32>, u32) {
            let (rows, total) = browse_page(
                self.listings.iter().rev().cloned(),
                request,
                self.viewer.guid,
                LOCALE,
                &self.locked,
                |entry| {
                    read(entry);
                    let item = self.items.get(&entry)?;
                    (in_category(request, item) && (!request.usable_only || self.usable(item)))
                        .then(|| item.name.clone())
                },
                |property| self.suffixes.get(&property).cloned(),
            );
            (rows.iter().map(|row| row.id).collect(), total)
        }

        /// The rule for one Listing, with nothing remembered from another one.
        fn matches(&self, request: &codec::AuctionBrowseRequest, row: &auctions::Auction) -> bool {
            let Some(item) = self.items.get(&row.item_entry) else {
                return false;
            };
            let level = request.minimum_level.is_none_or(|minimum| {
                (minimum..=request.maximum_level.unwrap_or(u8::MAX)).contains(&item.required_level)
            });
            let slot = match request.inventory_type {
                Some(5) => [5, 20].contains(&item.inventory_type),
                Some(slot) => slot == u32::from(item.inventory_type),
                None => true,
            };
            let kind = [
                (request.item_class, item.class),
                (request.item_subclass, item.subclass),
            ]
            .iter()
            .all(|(wanted, held)| wanted.is_none_or(|wanted| wanted == u32::from(*held)));
            let quality = u32::from(item.quality) >= request.quality.unwrap_or(0);
            let usable = !request.usable_only
                || (self.usable(item)
                    && (!row.item_soulbound || row.owner_guid == self.viewer.guid));
            let full = match self.suffixes.get(&row.random_property_id) {
                Some(suffix) if !suffix.is_empty() => format!("{suffix} {}", item.name),
                _ => item.name.clone(),
            };
            let named = request.name.is_empty()
                || (!item.name.is_empty()
                    && full.to_lowercase().contains(&request.name.to_lowercase()));
            level && slot && kind && quality && usable && named
        }
    }

    fn listing() -> auctions::Auction {
        auctions::Auction {
            id: 0,
            listing_operation_id: 0,
            house: 1,
            owner_guid: 0,
            item_guid: 0,
            item_entry: 0,
            item_stack_count: 1,
            item_durability: 0,
            item_enchant_id: 0,
            item_soulbound: false,
            start_bid: 1,
            buyout: 0,
            highest_bidder_guid: 0,
            highest_bid: 0,
            deposit: 0,
            created_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
            revision: 0,
            deposit_rate: 0,
            consignment_rate: 0,
            random_property_id: 0,
            item_text_id: 0,
        }
    }

    fn any_listing(offset: u32) -> codec::AuctionBrowseRequest {
        codec::AuctionBrowseRequest {
            auctioneer_guid: 1,
            offset,
            name: String::new(),
            minimum_level: None,
            maximum_level: None,
            inventory_type: None,
            item_class: None,
            item_subclass: None,
            quality: None,
            usable_only: false,
        }
    }

    fn dice() -> impl FnMut(u32) -> u32 {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        move |sides| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u32 % sides
        }
    }

    #[test]
    fn a_page_holds_the_listings_that_each_match_on_their_own() {
        const SEARCHES: [&str; 7] = ["robe", "BEAR", "of the", "robe b", "épée", "곰", "zz"];
        let mut roll = dice();
        let (mut filtered, mut paged) = (0, 0);
        for _ in 0..1_000 {
            let market = Market::random(&mut roll);
            let mut maybe =
                |values: &[u32]| (roll(3) == 0).then(|| values[roll(values.len() as u32) as usize]);
            let all = any_listing(maybe(&[1, 50, 100, 1_000]).unwrap_or(0));
            let request = match maybe(&[0]) {
                Some(_) => all,
                None => codec::AuctionBrowseRequest {
                    name: maybe(&[0, 1, 2, 3, 4, 5, 6])
                        .map(|name| SEARCHES[name as usize].to_owned())
                        .unwrap_or_default(),
                    minimum_level: maybe(&[10, 20]).map(|level| level as u8),
                    maximum_level: maybe(&[10, 20]).map(|level| level as u8),
                    inventory_type: maybe(&[1, 5, 20]),
                    item_class: maybe(&[2, 4]),
                    item_subclass: maybe(&[0, 1, 2]),
                    quality: maybe(&[0, 1, 3]),
                    usable_only: maybe(&[1]).is_some(),
                    ..all
                },
            };
            let unfiltered = request == any_listing(request.offset);
            let hidden = |id: &u32| market.locked.contains(id);
            let mut expected: Vec<_> = market
                .listings
                .iter()
                .filter(|row| market.matches(&request, row) && (unfiltered || !hidden(&row.id)))
                .map(|row| (row.buyout, row.id))
                .collect();
            expected.sort_unstable();
            let total = expected.len() as u32;
            let mut ids: Vec<_> = expected.iter().map(|(_, id)| *id).collect();
            ids.drain(..ids.len().min(request.offset as usize));
            ids.retain(|id| !unfiltered || !hidden(id));
            ids.truncate(50);
            filtered += u32::from(!unfiltered && !ids.is_empty());
            paged += u32::from(request.offset > 0 && !ids.is_empty());
            assert_eq!(market.page(&request, |_| {}), (ids, total), "{request:?}");
        }
        assert!(filtered > 100 && paged > 50, "{filtered} {paged}");
    }

    #[test]
    fn a_page_reads_each_item_once() {
        let mut market = Market::random(&mut dice());
        market.listings = (1..=500)
            .map(|id| auctions::Auction {
                id,
                item_entry: 1 + id % 7,
                ..listing()
            })
            .collect();
        let reads = std::cell::RefCell::new(Vec::new());
        market.page(&any_listing(0), |entry| reads.borrow_mut().push(entry));
        reads.borrow_mut().sort_unstable();
        assert_eq!(*reads.borrow(), [1, 2, 3, 4, 5, 6, 7]);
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
