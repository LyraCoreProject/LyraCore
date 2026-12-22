use lyracore_protocol::messages::vanilla::{
    opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    InventoryResult, SMSG_AUCTION_COMMAND_RESULT_AuctionCommandAction as Action,
    SMSG_AUCTION_COMMAND_RESULT_AuctionCommandResult as BidResult,
    SMSG_AUCTION_COMMAND_RESULT_AuctionCommandResultTwo as ResultTwo,
};
use lyracore_shared::auction::{bid_increment, AuctionRefusal};
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType,
    Table, TimeDuration,
};

use super::peer_call::{self, Answer as CallAnswer, Outcome};
use super::{
    auction as wire,
    directory::{self, game_character_directory},
    realm_shard::game_native_away,
    Rollback,
};
use crate::{
    auction::{
        self as auctions, game_auction, game_auction_operation_receipt, Auction,
        AuctionOperationReceipt,
    },
    game_item_instance,
    items::dynflags::{DynFlags, StoredFlags},
    items::DetachedItem,
    mail_text::game_item_text,
    peer::{realm_shard, require_sender},
    remote_bindings::peer as remote,
};

#[derive(SpacetimeType)]
pub enum Request {
    Query(QueryRequest),
    List(ListingRequest),
    RepeatListing(AuctionOperationReceipt),
    Bid(BidRequest),
    Quote(CancellationQuote),
    Cancel(Cancellation),
    Import(ListingImport),
    /// A `List` whose Item has dynflags.
    ListFlagged(FlaggedListing),
    /// A letter whose original author is known, even if the seller is someone else.
    ListSigned(SignedListing),
    /// The World held no copper. Only the Realm knows which refusal precedes the balance check.
    UnfundedBid(BidRequest),
    UsableQuery(UsableQuery),
    ListItem(Box<ItemListing>),
}

impl Request {
    fn list(
        listing: ListingRequest,
        dynflags: Option<DynFlags>,
        creator_guid: u64,
        original: DetachedItem,
    ) -> Self {
        Self::ListItem(Box::new(ItemListing {
            listing,
            dynflags,
            creator_guid,
            original: Some(original),
        }))
    }

    fn bid(bid: BidRequest, debit: Result<(), AuctionRefusal>) -> Result<(Self, u32), Rollback> {
        let offer = bid.offer;
        match debit {
            Ok(()) => Ok((Self::Bid(bid), offer)),
            Err(AuctionRefusal::NotEnoughMoney) => Ok((Self::UnfundedBid(bid), 0)),
            Err(error) => Err(Rollback::silent(error.as_tag())),
        }
    }

    fn into_listing(self) -> Option<ItemListing> {
        let legacy = |listing, dynflags, creator_guid| {
            Some(ItemListing {
                listing,
                dynflags,
                creator_guid,
                original: None,
            })
        };
        match self {
            Self::ListItem(row) => Some(*row),
            Self::List(listing) => legacy(listing, None, 0),
            Self::ListFlagged(flagged) => {
                legacy(flagged.listing, Some(flagged.dynflags.with_crafter(0)), 0)
            }
            Self::ListSigned(signed) => {
                let crafter = if signed.listing.text.is_none() {
                    signed.creator_guid
                } else {
                    0
                };
                legacy(
                    signed.listing,
                    signed.dynflags.map(|f| f.with_crafter(crafter)),
                    signed.creator_guid,
                )
            }
            Self::Query(_)
            | Self::UsableQuery(_)
            | Self::RepeatListing(_)
            | Self::Bid(_)
            | Self::UnfundedBid(_)
            | Self::Quote(_)
            | Self::Cancel(_)
            | Self::Import(_) => None,
        }
    }
}

#[derive(SpacetimeType)]
pub enum Answer {
    Query(Vec<AuctionPacket>),
    Quote(u32),
    Complete(Completion),
    Listed(u32),
}

#[derive(SpacetimeType)]
pub struct AuctionOutcome {
    accepted: bool,
    packets: Vec<AuctionPacket>,
}

#[table(accessor = game_auction_transaction, index(accessor = by_character, btree(columns = [guid])))]
pub struct AuctionTransaction {
    #[primary_key]
    pub operation: u64,
    pub guid: u64,
    pub connection: u128,
    pub request: Vec<u8>,
    pub copper: u32,
    pub outcome: Option<AuctionOutcome>,
}

#[table(accessor = game_auction_deletion)]
pub struct AuctionDeletion {
    #[primary_key]
    pub guid: u64,
    #[unique]
    pub selection_id: u64,
    pub world: Identity,
}

pub(super) fn begin_deletion(
    ctx: &ReducerContext,
    guid: u64,
    selection_id: u64,
    world: Identity,
) -> Result<(), Rollback> {
    if ctx.db.game_auction_deletion().guid().find(guid).is_some() {
        return Err(Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_DELETE(
                lyracore_protocol::codec::build_char_delete_response(
                    lyracore_protocol::codec::CharDeleteOutcome::Failed,
                ),
            ),
            "Character deletion pending",
        ));
    }
    ctx.db.game_auction_deletion().insert(AuctionDeletion {
        guid,
        selection_id,
        world,
    });
    Ok(())
}

pub(super) fn finish_deletion(ctx: &ReducerContext, selection_id: u64, world: Identity) {
    if let Some(row) = ctx
        .db
        .game_auction_deletion()
        .selection_id()
        .find(selection_id)
        .filter(|row| row.world == world)
    {
        ctx.db.game_auction_deletion().guid().delete(row.guid);
    }
}

/// Peer Call kind 10: a failed request refunds, and an answer other than a page resends until it
/// lands. See `docs/architecture.md#peer-calls`.
#[derive(SpacetimeType)]
pub(crate) enum Message {
    /// A Character's auction request, from its World Shard to the Realm Shard.
    Request(RequestCall),
    /// The Realm Shard's answer, back to the Character's World Shard.
    Answer(AnswerCall),
}

/// `request` holds the `Request` bytes, which the transaction compares.
#[derive(SpacetimeType)]
pub(crate) struct RequestCall {
    pub operation: u64,
    pub guid: u64,
    pub connection: u128,
    pub request: Vec<u8>,
}

/// `answer` holds the `Answer` bytes.
#[derive(SpacetimeType)]
pub(crate) struct AnswerCall {
    pub operation: u64,
    pub guid: u64,
    pub connection: u128,
    pub answer: Vec<u8>,
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Auction;

    fn subject(&self) -> String {
        match self {
            Self::Request(call) => format!(
                "auction request {} of Character {}",
                call.operation, call.guid
            ),
            Self::Answer(call) => format!(
                "auction answer {} to Character {}",
                call.operation, call.guid
            ),
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Request(call) => request(
            ctx,
            call.operation,
            call.guid,
            call.connection,
            call.request,
        ),
        Message::Answer(call) => {
            answer(ctx, call.operation, call.guid, call.connection, call.answer)
        }
    }
}

pub(super) fn answered(
    ctx: &ReducerContext,
    _target: Identity,
    message: Message,
    outcome: Outcome,
) -> CallAnswer {
    let reason = match outcome {
        Outcome::Accepted => return CallAnswer::Settled,
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
        Outcome::Abandoned(abandonment) => abandonment.reason("not a Peer Shard"),
    };
    match message {
        Message::Answer(call) if is_page(&call.answer) => CallAnswer::Settled,
        Message::Answer(_) => CallAnswer::Resend,
        Message::Request(call) => {
            request_failed(
                ctx,
                call.operation,
                call.guid,
                call.connection,
                &call.request,
                &reason,
            );
            CallAnswer::Settled
        }
    }
}

// A page commits nothing on either Shard, so a page that fails is not sent again.
fn is_page(answer: &[u8]) -> bool {
    matches!(peer_call::decode(answer), Ok(Answer::Query(_)))
}

/// The outboxes from before Peer Calls. No production path writes them; their receivers and result
/// reducers stay until their rows drain (ADR 0010 decision 6).
#[table(accessor = game_realm_auction_request, outbox(remote::idc_realm_auction_request))]
pub struct RealmAuctionRequest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub operation: u64,
    pub guid: u64,
    pub connection: u128,
    pub request: Vec<u8>,
}

#[table(accessor = game_world_auction_answer, outbox(remote::idc_world_auction_answer))]
pub struct WorldAuctionAnswer {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub operation: u64,
    pub guid: u64,
    pub connection: u128,
    pub answer: Vec<u8>,
}

#[derive(SpacetimeType)]
pub enum Retry {
    Settle(u64),
    /// Written before Peer Calls; a row left runs as a kind 10 answer. Publish B can remove it.
    Deliver(AuctionDelivery),
}

#[table(accessor = game_auction_retry, scheduled(retry_auction))]
pub struct AuctionRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub retry: Retry,
}

/// The list request a World Session has in flight; vmangos answers one at a time per session
/// (`ReceivedAHListRequest`).
#[table(accessor = game_auction_browse, name = "volatile_game_auction_browse")]
pub struct AuctionBrowse {
    #[primary_key]
    pub connection: u128,
    pub operation: u64,
    #[index(btree)]
    pub started_micros: i64,
}

// A page that fails on the Realm Shard never reaches the World Shard, so its request stops
// blocking the session after this long.
const BROWSE_WAIT_MICROS: i64 = 30_000_000;

crate::outside_table_catalog!(
    game_auction_browse,
    game_auction_transaction,
    game_auction_deletion,
    game_realm_auction_request,
    game_world_auction_answer,
    game_auction_retry
);
crate::virtual_clock_exempt!(game_auction_retry);

fn encode<T: spacetimedb::Serialize>(value: &T) -> Vec<u8> {
    bsatn::to_vec(value).expect("auction request encodes")
}

// Older queued requests begin with their BSATN Request tag. An envelope keeps those
// readable and binds the seller's address to the original request through retries.
#[derive(SpacetimeType)]
struct SessionRequest {
    session: wire::SearchSession,
    request: Request,
}

fn encode_request(request: Request, session: wire::SearchSession) -> Vec<u8> {
    if session.address == 0 && session.locale == 0 {
        return encode(&request);
    }
    let mut bytes = vec![0xff];
    bytes.extend(encode(&SessionRequest { session, request }));
    bytes
}

fn decode_request(bytes: &[u8]) -> Result<SessionRequest, String> {
    match bytes.strip_prefix(&[0xff]) {
        Some(payload) => peer_call::decode(payload),
        None => Ok(SessionRequest {
            session: wire::SearchSession::default(),
            request: peer_call::decode(bytes)?,
        }),
    }
}

fn packet(message: ServerOpcodeMessage) -> Vec<AuctionPacket> {
    let packet = super::bounded(message);
    vec![AuctionPacket {
        opcode: packet.opcode,
        body: packet.body,
    }]
}

fn unavailable() -> ServerOpcodeMessage {
    super::rollback::unavailable("Auction")
}

pub(crate) fn pending(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_auction_transaction()
        .by_character()
        .filter(guid)
        .next()
        .is_some()
}

fn ready(ctx: &ReducerContext, guid: u64) -> Result<(), Rollback> {
    if pending(ctx, guid) || ctx.db.game_auction().iter().next().is_some() {
        return Err(Rollback::reply(
            unavailable(),
            "Auction transaction is pending or this World Shard holds Listings from before its Shard role",
        ));
    }
    Ok(())
}

// A request goes only to a Realm Shard that is a Peer Shard: a call to another Shard could wait in
// the outbox, with the Character's copper held, until that Shard came back.
fn queue(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    request: Vec<u8>,
) -> Result<(), String> {
    let realm = realm_shard(ctx)
        .filter(|realm| crate::peer::is_peer(ctx, *realm))
        .ok_or("World Shard has no Realm Shard")?;
    let call = RequestCall {
        operation,
        guid,
        connection,
        request,
    };
    peer_call::try_send(ctx, realm, &Message::Request(call))?;
    Ok(())
}

fn start(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: ConnectionId,
    request: Request,
    copper: u32,
) -> Result<(), String> {
    let request = match request {
        Request::List(_)
        | Request::ListFlagged(_)
        | Request::ListSigned(_)
        | Request::ListItem(_) => encode_request(request, wire::search_session(ctx, guid)),
        _ => encode(&request),
    };
    queue(ctx, operation, guid, connection.to_u128(), request.clone())?;
    ctx.db
        .game_auction_transaction()
        .insert(AuctionTransaction {
            operation,
            guid,
            connection: connection.to_u128(),
            request,
            copper,
            outcome: None,
        });
    Ok(())
}

fn operation(ctx: &ReducerContext) -> Result<u64, String> {
    Ok(*crate::auth::reserve_guids(ctx, 1, u64::MAX)?.start())
}

fn text(ctx: &ReducerContext, id: u32) -> Result<(Option<String>, u64), String> {
    if id == 0 {
        return Ok((None, 0));
    }
    ctx.db
        .game_item_text()
        .id()
        .find(id)
        .map(|row| (Some(row.text), row.creator_guid))
        .ok_or("Listing is missing its Item Text".into())
}

fn import_text(
    ctx: &ReducerContext,
    id: u32,
    text: Option<String>,
    creator_guid: u64,
) -> Result<u32, String> {
    match (id, text) {
        (0, None) => Ok(0),
        (_, Some(text)) => crate::mail_text::import_signed_text(ctx, text, 1, creator_guid),
        (_, None) => Err("Listing is missing its Item Text".into()),
    }
}

fn debit(ctx: &ReducerContext, guid: u64, copper: u32) -> Result<(), AuctionRefusal> {
    let mut actor =
        crate::helpers::acting_entity_by_guid(ctx, guid).ok_or(AuctionRefusal::NotEnoughMoney)?;
    actor.money = actor
        .money
        .checked_sub(copper)
        .ok_or(AuctionRefusal::NotEnoughMoney)?;
    actor.update(ctx);
    Ok(())
}

pub(super) fn browse(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    auctioneer: u64,
    body: &[u8],
) -> Result<(), Rollback> {
    query(ctx, connection, guid, auctioneer, 0, body.to_vec())
}

fn query(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    auctioneer: u64,
    kind: u8,
    body: Vec<u8>,
) -> Result<(), Rollback> {
    ready(ctx, guid)?;
    if browsing(ctx, connection) {
        return Ok(());
    }
    let Some(house) = auctions::auction_house_for_interaction(ctx, guid, auctioneer) else {
        return Ok(());
    };
    send_query(ctx, connection, guid, house.id, kind, body)
}

// A World Session's list request in flight drops the next, as vmangos drops it.
fn browsing(ctx: &ReducerContext, connection: ConnectionId) -> bool {
    let started = ctx.timestamp.to_micros_since_unix_epoch() - BROWSE_WAIT_MICROS;
    ctx.db
        .game_auction_browse()
        .started_micros()
        .delete(..started);
    ctx.db
        .game_auction_browse()
        .connection()
        .find(connection.to_u128())
        .is_some()
}

fn send_query(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    house: u32,
    kind: u8,
    body: Vec<u8>,
) -> Result<(), Rollback> {
    let actor =
        crate::helpers::acting_entity_by_guid(ctx, guid).ok_or("Auction viewer is missing")?;
    let usable_only = kind == 0
        && lyracore_protocol::codec::decode_auction_browse(&body)
            .is_ok_and(|browse| browse.usable_only);
    let (viewer, eligibility) = wire::viewer(ctx, &actor, usable_only);
    let query = QueryRequest {
        viewer,
        house,
        kind,
        body,
    };
    let request = match eligibility {
        Some(eligibility) => Request::UsableQuery(UsableQuery { query, eligibility }),
        None => Request::Query(query),
    };
    let operation = operation(ctx)?;
    queue(
        ctx,
        operation,
        guid,
        connection.to_u128(),
        encode_request(request, wire::search_session(ctx, guid)),
    )?;
    ctx.db.game_auction_browse().insert(AuctionBrowse {
        connection: connection.to_u128(),
        operation,
        started_micros: ctx.timestamp.to_micros_since_unix_epoch(),
    });
    Ok(())
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Rollback> {
    ready(ctx, guid)?;
    use ClientOpcodeMessage as C;
    let operation = operation(ctx)?;
    match message {
        C::CMSG_AUCTION_LIST_OWNER_ITEMS(request) => query(
            ctx,
            connection,
            guid,
            request.auctioneer.guid(),
            1,
            request.list_from.to_le_bytes().to_vec(),
        ),
        C::CMSG_AUCTION_LIST_BIDDER_ITEMS(request) => query(
            ctx,
            connection,
            guid,
            request.auctioneer.guid(),
            2,
            wire::bidder_body(request.start_from_page, request.outbid_item_ids),
        ),
        C::CMSG_AUCTION_SELL_ITEM(request) => {
            if ctx
                .db
                .game_item_instance()
                .guid()
                .find(request.item.guid())
                .is_none()
            {
                let house =
                    auctions::auction_house_for_interaction(ctx, guid, request.auctioneer.guid())
                        .ok_or_else(|| {
                        Rollback::reply(
                            wire::command(
                                0,
                                Action::Started {
                                    result2: ResultTwo::ErrDatabase,
                                },
                            ),
                            "auctioneer unavailable",
                        )
                    })?;
                if let Some(receipt) = ctx
                    .db
                    .game_auction_operation_receipt()
                    .by_actor()
                    .filter(guid)
                    .filter(|row| {
                        row.item_guid == request.item.guid()
                            && row.house == house.id
                            && row.start_bid == request.starting_bid
                            && row.buyout == request.buyout
                            && row.duration_minutes == request.auction_duration_in_minutes
                    })
                    .max_by_key(|row| (row.created_micros, row.operation_id))
                {
                    start(
                        ctx,
                        operation,
                        guid,
                        connection,
                        Request::RepeatListing(receipt),
                        0,
                    )?;
                    return Ok(());
                }
            }
            let (receipt, dynflags, original) = auctions::realm::reserve_listing(
                ctx,
                operation,
                guid,
                request.auctioneer.guid(),
                request.item.guid(),
                auctions::ListingTerms {
                    start_bid: request.starting_bid,
                    buyout: request.buyout,
                    duration_minutes: request.auction_duration_in_minutes,
                },
            )
            .map_err(|error| {
                Rollback::reply(
                    wire::command(
                        0,
                        Action::Started {
                            result2: wire::result_two(error),
                        },
                    ),
                    error.as_tag(),
                )
            })?;
            let copper = receipt.deposit;
            let (text, creator_guid) = text(ctx, receipt.item_text_id)?;
            start(
                ctx,
                operation,
                guid,
                connection,
                Request::list(
                    ListingRequest { receipt, text },
                    dynflags,
                    creator_guid,
                    original,
                ),
                copper,
            )?;
            Ok(())
        }
        C::CMSG_AUCTION_PLACE_BID(request) => {
            let house =
                auctions::auction_house_for_interaction(ctx, guid, request.auctioneer.guid())
                    .ok_or_else(|| {
                        Rollback::reply(
                            wire::bid_refusal(
                                request.auction_id,
                                &auctions::native::BidRefusal::Auction(
                                    AuctionRefusal::ItemNotFound,
                                ),
                            ),
                            "auctioneer unavailable",
                        )
                    })?;
            let offer = request.price.as_int();
            let bid = BidRequest {
                house: house.id,
                id: request.auction_id,
                offer,
            };
            let (request, held) = Request::bid(bid, debit(ctx, guid, offer))?;
            start(ctx, operation, guid, connection, request, held)?;
            Ok(())
        }
        C::CMSG_AUCTION_REMOVE_ITEM(request) => {
            let Some(house) =
                auctions::auction_house_for_interaction(ctx, guid, request.auctioneer.guid())
            else {
                return Ok(());
            };
            start(
                ctx,
                operation,
                guid,
                connection,
                Request::Quote(CancellationQuote {
                    house: house.id,
                    id: request.auction_id,
                }),
                0,
            )?;
            Ok(())
        }
        _ => Err("opcode is not an auction request".into()),
    }
}

#[reducer]
pub fn idc_realm_auction_request(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    request: Vec<u8>,
) -> Result<(), String> {
    self::request(ctx, operation, guid, connection, request)
}

fn request(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    request: Vec<u8>,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let SessionRequest { request, session } = decode_request(&request)?;
    if ctx.db.game_auction_deletion().guid().find(guid).is_some() {
        return Err("Character deletion is pending".into());
    }
    if ctx
        .db
        .game_character_directory()
        .guid()
        .find(guid)
        .is_none_or(|entry| entry.world != ctx.sender())
    {
        return Err("World Shard does not own this Character".into());
    }
    let funded = matches!(&request, Request::Bid(_));
    let answer = match request {
        Request::Query(query) => query.answer(ctx, guid, None, session)?,
        Request::UsableQuery(UsableQuery { query, eligibility }) => {
            query.answer(ctx, guid, Some(&eligibility), session)?
        }
        Request::RepeatListing(receipt) => {
            if receipt.actor_guid != guid
                || ctx
                    .db
                    .game_auction()
                    .id()
                    .find(receipt.auction_id)
                    .is_none_or(|row| {
                        row.owner_guid != guid || row.listing_operation_id != receipt.operation_id
                    })
            {
                return Err(Rollback::reply(
                    wire::command(
                        0,
                        Action::Started {
                            result2: ResultTwo::ErrInventory {
                                inventory_result2: InventoryResult::ItemNotFound,
                            },
                        },
                    ),
                    "Listing is no longer active",
                )
                .into_reducer_error());
            }
            Answer::Complete(Completion {
                spent: 0,
                packets: packet(wire::command(
                    receipt.auction_id,
                    Action::Started {
                        result2: ResultTwo::Ok,
                    },
                )),
            })
        }
        Request::List(_)
        | Request::ListFlagged(_)
        | Request::ListSigned(_)
        | Request::ListItem(_) => {
            let ItemListing {
                listing: ListingRequest { mut receipt, text },
                dynflags,
                creator_guid,
                original,
            } = request.into_listing().expect("listing request");
            if receipt.actor_guid != guid || receipt.operation_id != operation {
                return Err("Listing owner changed".into());
            }
            receipt.item_text_id = import_text(ctx, receipt.item_text_id, text, creator_guid)?;
            if let Some(original) = original {
                if crate::items::item_guid_exists(ctx, receipt.item_guid) {
                    return Err(format!("ITEM_GUID_CONFLICT: item {}", receipt.item_guid));
                }
                original.hold(ctx, receipt.item_guid, guid, receipt.item_text_id)?;
            }
            let id = auctions::realm::accept_listing(ctx, receipt, dynflags);
            auctions::lock_listing(ctx, id, session.address);
            Answer::Listed(id)
        }
        Request::Bid(bid) | Request::UnfundedBid(bid) => {
            let BidRequest { house, id, offer } = bid;
            let accepted = auctions::realm::bid(ctx, operation, guid, house, id, offer, funded)
                .map_err(|error| wire::bid_rollback(id, error).into_reducer_error())?;
            Answer::Complete(Completion {
                spent: accepted.debit,
                packets: packet(wire::command(
                    id,
                    Action::BidPlaced {
                        result: BidResult::Ok {
                            auction_outbid1: bid_increment(accepted.price),
                        },
                    },
                )),
            })
        }
        Request::Quote(CancellationQuote { house, id }) => Answer::Quote(
            auctions::realm::cancellation_cut(ctx, guid, house, id).map_err(|error| {
                Rollback::reply(
                    wire::command(
                        0,
                        Action::Removed {
                            result2: ResultTwo::ErrDatabase,
                        },
                    ),
                    error.as_tag(),
                )
                .into_reducer_error()
            })?,
        ),
        Request::Cancel(Cancellation { house, id, paid }) => {
            auctions::realm::cancel(ctx, operation, guid, house, id, paid).map_err(|error| {
                Rollback::reply(
                    wire::command(
                        0,
                        Action::Removed {
                            result2: ResultTwo::ErrDatabase,
                        },
                    ),
                    error.as_tag(),
                )
                .into_reducer_error()
            })?;
            Answer::Complete(Completion {
                spent: paid,
                packets: packet(wire::command(
                    id,
                    Action::Removed {
                        result2: ResultTwo::Ok,
                    },
                )),
            })
        }
        Request::Import(_) => return Err("Listing import is retired".into()),
    };
    deliver(
        ctx,
        ctx.sender(),
        operation,
        guid,
        connection,
        encode(&answer),
    )?;
    Ok(())
}

// An answer over the Message Ceiling fails its request, so nothing commits and the World Shard
// refunds.
fn deliver(
    ctx: &ReducerContext,
    database: Identity,
    operation: u64,
    guid: u64,
    connection: u128,
    answer: Vec<u8>,
) -> Result<(), crate::peer::OversizedMessage> {
    let call = AnswerCall {
        operation,
        guid,
        connection,
        answer,
    };
    peer_call::try_send(ctx, database, &Message::Answer(call))
}

fn send(ctx: &ReducerContext, guid: u64, connection: u128, packets: Vec<AuctionPacket>) {
    let connection = ConnectionId::from_u128(connection);
    if super::rollback::connection_holds(ctx, connection, guid) {
        for AuctionPacket { opcode, body } in packets {
            super::send_raw(ctx, connection, opcode, body, false);
        }
    }
}

#[reducer]
pub fn idc_world_auction_answer(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    answer: Vec<u8>,
) -> Result<(), String> {
    self::answer(ctx, operation, guid, connection, answer)
}

// Accepts every answer it can decode, so a resent or duplicate answer lands, and acts only on an
// open transaction with the answer's operation and Character.
fn answer(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    answer: Vec<u8>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let answer: Answer = peer_call::decode(&answer)?;
    if let Answer::Query(packets) = answer {
        end_browse(ctx, connection, operation);
        send(ctx, guid, connection, packets);
        return Ok(());
    }
    let Some(mut row) = ctx
        .db
        .game_auction_transaction()
        .operation()
        .find(operation)
        .filter(|row| row.guid == guid && row.outcome.is_none())
    else {
        return Ok(());
    };
    let stored = decode_request(&row.request).map(|envelope| envelope.request);
    match answer {
        Answer::Listed(id) => {
            let Some(ItemListing {
                listing: ListingRequest { mut receipt, .. },
                ..
            }) = stored.ok().and_then(Request::into_listing)
            else {
                spacetimedb::log::error!(
                    "auction answer {operation} lists a Listing its transaction did not ask for"
                );
                return Ok(());
            };
            receipt.auction_id = id;
            if let Err(error) = ctx.db.game_auction_operation_receipt().try_insert(receipt) {
                spacetimedb::log::error!(
                    "auction answer {operation} lists a receipt this World Shard holds: {error}"
                );
            }
            let spent = row.copper;
            let packets = packet(wire::command(
                id,
                Action::Started {
                    result2: ResultTwo::Ok,
                },
            ));
            finish(ctx, row, true, spent, packets);
        }
        Answer::Quote(copper) => {
            let Ok(Request::Quote(CancellationQuote { house, id })) = stored else {
                spacetimedb::log::error!(
                    "auction answer {operation} quotes a cut its transaction did not ask for"
                );
                return Ok(());
            };
            let cancel = encode(&Request::Cancel(Cancellation {
                house,
                id,
                paid: copper,
            }));
            // The Cancel is the transaction's second request, holding the cut.
            if debit(ctx, guid, copper).is_err() {
                finish(ctx, row, false, 0, Vec::new());
                return Ok(());
            }
            if let Err(error) = queue(ctx, operation, guid, connection, cancel.clone()) {
                spacetimedb::log::error!("auction cancel {operation} not sent: {error}");
                row.copper = copper;
                finish(ctx, row, false, 0, packet(unavailable()));
                return Ok(());
            }
            row.request = cancel;
            row.copper = copper;
            ctx.db.game_auction_transaction().operation().update(row);
        }
        Answer::Complete(Completion { spent, packets }) => finish(ctx, row, true, spent, packets),
        Answer::Query(_) => unreachable!(),
    }
    Ok(())
}

#[reducer(on_result(game_realm_auction_request))]
pub fn realm_auction_request_answered(
    ctx: &ReducerContext,
    call: RealmAuctionRequest,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    realm_auction_request_result(ctx, call, result);
    Ok(())
}

fn realm_auction_request_result(
    ctx: &ReducerContext,
    call: RealmAuctionRequest,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        request_failed(
            ctx,
            call.operation,
            call.guid,
            call.connection,
            &call.request,
            &error,
        );
    }
}

// The Realm Shard committed nothing of a request that failed, so its transaction refunds.
fn request_failed(
    ctx: &ReducerContext,
    operation: u64,
    guid: u64,
    connection: u128,
    request: &[u8],
    error: &str,
) {
    end_browse(ctx, connection, operation);
    let packets = super::rollback::refusal_replies(error, unavailable())
        .into_iter()
        .map(|(opcode, body)| AuctionPacket { opcode, body })
        .collect();
    if let Some(row) = ctx
        .db
        .game_auction_transaction()
        .operation()
        .find(operation)
        .filter(|row| row.outcome.is_none() && row.request == request)
    {
        finish(ctx, row, false, 0, packets);
    } else {
        send(ctx, guid, connection, packets);
    }
}

fn end_browse(ctx: &ReducerContext, connection: u128, operation: u64) {
    if ctx
        .db
        .game_auction_browse()
        .connection()
        .find(connection)
        .is_some_and(|row| row.operation == operation)
    {
        ctx.db.game_auction_browse().connection().delete(connection);
    }
}

fn finish(
    ctx: &ReducerContext,
    mut row: AuctionTransaction,
    accepted: bool,
    spent: u32,
    packets: Vec<AuctionPacket>,
) {
    if spent > row.copper {
        spacetimedb::log::error!(
            "auction {} charged {spent} copper of the {} it held: the Realm Shard recorded the \
             higher amount, so its Mail to the other party carries {} copper nobody paid",
            row.operation,
            row.copper,
            spent - row.copper
        );
    }
    row.copper = row.copper.saturating_sub(spent);
    let operation = row.operation;
    row.outcome = Some(AuctionOutcome { accepted, packets });
    ctx.db.game_auction_transaction().operation().update(row);
    settle(ctx, operation);
}

// Never fails on a stored transaction: a result or scheduled reducer that fails loses its row.
fn settle(ctx: &ReducerContext, operation: u64) {
    let Some(mut row) = ctx
        .db
        .game_auction_transaction()
        .operation()
        .find(operation)
    else {
        return;
    };
    let Some(outcome) = &row.outcome else {
        return;
    };
    row.copper = crate::helpers::credit_purse(ctx, row.guid, row.copper);
    if row.copper != 0 {
        ctx.db.game_auction_transaction().operation().update(row);
        later(ctx, Retry::Settle(operation));
        return;
    }
    let request = decode_request(&row.request).map(|envelope| envelope.request);
    if let Err(error) = &request {
        spacetimedb::log::error!("auction transaction {operation} is unreadable: {error}");
    }
    if let Some(ItemListing {
        listing: ListingRequest { receipt, .. },
        dynflags,
        original,
        ..
    }) = request.ok().and_then(Request::into_listing)
    {
        if outcome.accepted {
            crate::mail_text::drop_letter_text(ctx, receipt.item_text_id);
        } else {
            if crate::items::item_guid_exists(ctx, receipt.item_guid) {
                ctx.db.game_auction_transaction().operation().update(row);
                later(ctx, Retry::Settle(operation));
                return;
            }
            auctions::realm::return_listing(ctx, receipt, dynflags, original);
        }
    }
    send(
        ctx,
        row.guid,
        row.connection,
        row.outcome.expect("settlement has an outcome").packets,
    );
    ctx.db
        .game_auction_transaction()
        .operation()
        .delete(operation);
    crate::ghost::payment_settled(ctx, row.guid);
}

fn later(ctx: &ReducerContext, retry: Retry) {
    ctx.db.game_auction_retry().insert(AuctionRetry {
        id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(1_000_000)).into(),
        retry,
    });
}

// An answer from before Peer Calls that failed goes again as a kind 10 answer, which resends.
#[reducer(on_result(game_world_auction_answer))]
pub fn world_auction_answered(
    ctx: &ReducerContext,
    call: WorldAuctionAnswer,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    world_auction_result(ctx, call, result);
    Ok(())
}

fn world_auction_result(
    ctx: &ReducerContext,
    call: WorldAuctionAnswer,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        spacetimedb::log::warn!(
            "Auction result {} to {} waits: {error}",
            call.operation,
            call.database.0
        );
        resend_answer(
            ctx,
            call.database.0,
            call.operation,
            call.guid,
            call.connection,
            call.answer,
        );
    }
}

fn resend_answer(
    ctx: &ReducerContext,
    database: Identity,
    operation: u64,
    guid: u64,
    connection: u128,
    answer: Vec<u8>,
) {
    if is_page(&answer) {
        return;
    }
    if let Err(oversized) = deliver(ctx, database, operation, guid, connection, answer) {
        spacetimedb::log::error!("auction answer {operation} cannot be sent: {oversized}");
    }
}

#[reducer]
pub fn retry_auction(ctx: &ReducerContext, retry: AuctionRetry) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    match retry.retry {
        Retry::Settle(operation) => settle(ctx, operation),
        Retry::Deliver(AuctionDelivery {
            database,
            operation,
            guid,
            connection,
            answer,
        }) => resend_answer(ctx, database, operation, guid, connection, answer),
    }
    Ok(())
}

/// Auction work that removing `shard` would strand: on a World Shard, every transaction waiting on
/// `shard` as its Realm Shard and the requests to it; on the Realm Shard, the answers to it other
/// than pages, as Peer Calls, rows from before them and old resends.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    let calls = peer_call::unsettled::<Message>(ctx)
        .into_iter()
        .filter(|(target, message)| {
            *target == shard && !matches!(message, Message::Answer(call) if is_page(&call.answer))
        })
        .count();
    let transactions = if realm_shard(ctx) == Some(shard) {
        ctx.db
            .game_auction_transaction()
            .iter()
            .filter(|row| row.outcome.is_none())
            .count()
    } else {
        0
    };
    let before_calls = ctx
        .db
        .game_realm_auction_request()
        .iter()
        .filter(|row| row.database.0 == shard)
        .count()
        + ctx
            .db
            .game_world_auction_answer()
            .iter()
            .filter(|row| row.database.0 == shard && !is_page(&row.answer))
            .count()
        + ctx
            .db
            .game_auction_retry()
            .iter()
            .filter(
                |row| matches!(&row.retry, Retry::Deliver(delivery) if delivery.database == shard && !is_page(&delivery.answer)),
            )
            .count();
    calls + transactions + before_calls
}

pub(super) fn notice(ctx: &ReducerContext, guid: u64, message: ServerOpcodeMessage) {
    let Some(entry) = ctx.db.game_character_directory().guid().find(guid) else {
        return;
    };
    let Some(away) = ctx
        .db
        .game_native_away()
        .account_id()
        .find(entry.account_id)
        .filter(|away| away.character_guid == guid)
    else {
        return;
    };
    super::realm_communication::deliver(
        ctx,
        super::realm_communication::Participant {
            guid,
            account_id: entry.account_id,
            connection: away.connection_id.to_u128(),
        },
        packet(message)
            .into_iter()
            .map(|packet| (packet.opcode, packet.body))
            .collect(),
        None,
    );
}

#[derive(SpacetimeType)]
pub struct QueryRequest {
    viewer: wire::Viewer,
    house: u32,
    kind: u8,
    body: Vec<u8>,
}

#[derive(SpacetimeType)]
pub struct UsableQuery {
    query: QueryRequest,
    eligibility: wire::Eligibility,
}

impl QueryRequest {
    fn answer(
        self,
        ctx: &ReducerContext,
        guid: u64,
        eligibility: Option<&wire::Eligibility>,
        session: wire::SearchSession,
    ) -> Result<Answer, String> {
        if self.viewer.guid != guid {
            return Err("Auction viewer changed".into());
        }
        Ok(Answer::Query(packet(wire::realm_page(
            ctx,
            &self.viewer,
            eligibility,
            self.house,
            self.kind,
            &self.body,
            session,
        )?)))
    }
}

#[derive(SpacetimeType)]
pub struct ListingRequest {
    receipt: AuctionOperationReceipt,
    text: Option<String>,
}

#[derive(SpacetimeType)]
pub struct ItemListing {
    listing: ListingRequest,
    dynflags: Option<DynFlags>,
    creator_guid: u64,
    original: Option<DetachedItem>,
}

#[derive(SpacetimeType)]
pub struct FlaggedListing {
    listing: ListingRequest,
    dynflags: StoredFlags,
}

#[derive(SpacetimeType)]
pub struct SignedListing {
    listing: ListingRequest,
    dynflags: Option<StoredFlags>,
    creator_guid: u64,
}

#[derive(SpacetimeType)]
pub struct BidRequest {
    house: u32,
    id: u32,
    offer: u32,
}

#[derive(SpacetimeType)]
pub struct CancellationQuote {
    house: u32,
    id: u32,
}

#[derive(SpacetimeType)]
pub struct Cancellation {
    house: u32,
    id: u32,
    paid: u32,
}

#[derive(SpacetimeType)]
pub struct ListingImport {
    listing: Auction,
    receipt: AuctionOperationReceipt,
    text: Option<String>,
}

#[derive(SpacetimeType)]
pub struct Completion {
    spent: u32,
    packets: Vec<AuctionPacket>,
}

#[derive(SpacetimeType)]
pub struct AuctionDelivery {
    database: Identity,
    operation: u64,
    guid: u64,
    connection: u128,
    answer: Vec<u8>,
}

#[derive(SpacetimeType)]
pub struct AuctionPacket {
    opcode: u16,
    body: Vec<u8>,
}

/// Starts auction transactions for `peer_call::fixture` without World Sessions: a fixture
/// Character holds its copper in its stored Character row, which `credit_purse` refunds into.
#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture_parts {
    use super::*;
    use crate::game_character;

    fn debit_stored(ctx: &ReducerContext, guid: u64, copper: u32) -> Result<(), String> {
        let mut character =
            crate::helpers::character_by_guid(ctx, guid).ok_or("fixture Character is missing")?;
        character.money = character
            .money
            .checked_sub(copper)
            .ok_or("fixture Character is short of copper")?;
        ctx.db.game_character().guid().update(character);
        Ok(())
    }

    // Opens a transaction holding `copper` and sends `request` as a kind 10 call, or through the
    // outbox from before Peer Calls.
    fn begin(
        ctx: &ReducerContext,
        guid: u64,
        request: Request,
        copper: u32,
        before_calls: bool,
    ) -> Result<u64, String> {
        debit_stored(ctx, guid, copper)?;
        let operation = operation(ctx)?;
        let request = encode(&request);
        if before_calls {
            let realm = realm_shard(ctx).ok_or("not a World Shard")?;
            crate::peer::queue(
                ctx.db.game_realm_auction_request(),
                RealmAuctionRequest {
                    id: 0,
                    database: remote::Identity(realm),
                    operation,
                    guid,
                    connection: u128::from(guid),
                    request: request.clone(),
                },
            )?;
        } else {
            queue(ctx, operation, guid, u128::from(guid), request.clone())?;
        }
        ctx.db
            .game_auction_transaction()
            .insert(AuctionTransaction {
                operation,
                guid,
                connection: u128::from(guid),
                request,
                copper,
                outcome: None,
            });
        Ok(operation)
    }

    /// Lists one Item `entry` of `seller` in house 1 at the 15% deposit and 5% cut.
    pub(in crate::native) fn list(
        ctx: &ReducerContext,
        seller: u64,
        entry: u32,
        start_bid: u32,
        buyout: u32,
        deposit: u32,
        before_calls: bool,
    ) -> Result<u64, String> {
        let now = ctx.timestamp.to_micros_since_unix_epoch();
        let receipt = AuctionOperationReceipt {
            operation_id: 0,
            auction_id: 0,
            actor_guid: seller,
            item_guid: (u64::from(entry) << 32) | seller,
            item_entry: entry,
            item_stack_count: 1,
            item_durability: 0,
            item_enchant_id: 0,
            item_soulbound: false,
            start_bid,
            buyout,
            duration_minutes: 120,
            deposit,
            created_micros: now,
            expires_micros: now + 7_200_000_000,
            house: 1,
            deposit_rate: 15,
            consignment_rate: 5,
            random_property_id: 0,
            item_text_id: 0,
        };
        // The Realm Shard refuses a receipt whose operation is not the request's.
        let operation = super::operation(ctx)?;
        let receipt = AuctionOperationReceipt {
            operation_id: operation,
            ..receipt
        };
        debit_stored(ctx, seller, deposit)?;
        let request = encode(&Request::List(ListingRequest {
            receipt,
            text: None,
        }));
        if before_calls {
            let realm = realm_shard(ctx).ok_or("not a World Shard")?;
            crate::peer::queue(
                ctx.db.game_realm_auction_request(),
                RealmAuctionRequest {
                    id: 0,
                    database: remote::Identity(realm),
                    operation,
                    guid: seller,
                    connection: u128::from(seller),
                    request: request.clone(),
                },
            )?;
        } else {
            queue(ctx, operation, seller, u128::from(seller), request.clone())?;
        }
        ctx.db
            .game_auction_transaction()
            .insert(AuctionTransaction {
                operation,
                guid: seller,
                connection: u128::from(seller),
                request,
                copper: deposit,
                outcome: None,
            });
        Ok(operation)
    }

    /// Bids `offer` copper of `bidder` on Listing `id` in house 1.
    pub(in crate::native) fn bid(
        ctx: &ReducerContext,
        bidder: u64,
        id: u32,
        offer: u32,
        before_calls: bool,
    ) -> Result<u64, String> {
        begin(
            ctx,
            bidder,
            Request::Bid(BidRequest {
                house: 1,
                id,
                offer,
            }),
            offer,
            before_calls,
        )
    }

    /// Lists Item `item_guid` from the bags of in-world `seller` in house 1, as a sell packet does
    /// past its auctioneer.
    pub(in crate::native) fn list_from_bags(
        ctx: &ReducerContext,
        seller: u64,
        item_guid: u64,
        start_bid: u32,
        buyout: u32,
    ) -> Result<u64, String> {
        let operation = operation(ctx)?;
        let (receipt, dynflags, original) = auctions::realm::reserve_fixture_listing(
            ctx,
            operation,
            seller,
            item_guid,
            auctions::ListingTerms {
                start_bid,
                buyout,
                duration_minutes: 120,
            },
        )
        .map_err(|error| error.as_tag().to_string())?;
        let copper = receipt.deposit;
        let (text, creator_guid) = text(ctx, receipt.item_text_id)?;
        start(
            ctx,
            operation,
            seller,
            ConnectionId::from_u128(u128::from(seller)),
            Request::list(
                ListingRequest { receipt, text },
                dynflags,
                creator_guid,
                original,
            ),
            copper,
        )?;
        Ok(operation)
    }

    /// Cancels Listing `id` of in-world `seller` in house 1: the Quote, then the Cancel.
    pub(in crate::native) fn cancel(
        ctx: &ReducerContext,
        seller: u64,
        id: u32,
    ) -> Result<u64, String> {
        begin(
            ctx,
            seller,
            Request::Quote(CancellationQuote { house: 1, id }),
            0,
            false,
        )
    }

    /// Asks for page `kind` of house 1 for in-world `guid`, unless its list request is in flight.
    pub(in crate::native) fn query(
        ctx: &ReducerContext,
        guid: u64,
        kind: u8,
        body: Vec<u8>,
    ) -> Result<(), String> {
        let connection = ConnectionId::from_u128(u128::from(guid));
        ready(ctx, guid).map_err(|rollback| rollback.into_reducer_error())?;
        if !browsing(ctx, connection) {
            send_query(ctx, connection, guid, 1, kind, body)
                .map_err(|rollback| rollback.into_reducer_error())?;
        }
        Ok(())
    }

    /// The Realm Shard answers list request `operation` of `guid` on `world` with an empty page.
    pub(in crate::native) fn page(
        ctx: &ReducerContext,
        world: Identity,
        operation: u64,
        guid: u64,
    ) -> Result<(), String> {
        let answer = encode(&Answer::Query(Vec::new()));
        deliver(ctx, world, operation, guid, u128::from(guid), answer)?;
        Ok(())
    }

    /// The Realm Shard answers `operation` of `guid` on `world` complete, charging `spent`.
    pub(in crate::native) fn answer(
        ctx: &ReducerContext,
        world: Identity,
        operation: u64,
        guid: u64,
        spent: u32,
        before_calls: bool,
    ) -> Result<(), String> {
        let answer = encode(&Answer::Complete(Completion {
            spent,
            packets: Vec::new(),
        }));
        if before_calls {
            crate::peer::queue(
                ctx.db.game_world_auction_answer(),
                WorldAuctionAnswer {
                    id: 0,
                    database: remote::Identity(world),
                    operation,
                    guid,
                    connection: u128::from(guid),
                    answer,
                },
            )?;
        } else {
            deliver(ctx, world, operation, guid, u128::from(guid), answer)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auction_requests_carry_the_search_session_and_accept_legacy_requests() {
        let query = || {
            Request::Query(QueryRequest {
                viewer: wire::Viewer {
                    guid: 1,
                    level: 2,
                    class: 3,
                    learned: vec![],
                },
                house: 1,
                kind: 0,
                body: vec![],
            })
        };
        for (locale, address) in [(0, 0), (1, 123)] {
            let bytes = encode_request(query(), wire::SearchSession { locale, address });
            let decoded = decode_request(&bytes).unwrap();
            assert_eq!(
                (decoded.session.locale, decoded.session.address),
                (locale, address)
            );
            assert!(matches!(decoded.request, Request::Query(_)));
        }
    }

    #[test]
    fn usable_queries_append_a_variant_and_keep_legacy_viewers_readable() {
        let query = || QueryRequest {
            viewer: wire::Viewer {
                guid: 42,
                level: 30,
                class: 3,
                learned: vec![77],
            },
            house: 1,
            kind: 0,
            body: vec![9],
        };
        let mut legacy = vec![0];
        legacy.extend(42u64.to_le_bytes());
        legacy.extend(30u32.to_le_bytes());
        legacy.push(3);
        legacy.extend(1u32.to_le_bytes());
        legacy.extend(77u32.to_le_bytes());
        legacy.extend(1u32.to_le_bytes());
        legacy.push(0);
        legacy.extend(1u32.to_le_bytes());
        legacy.push(9);
        assert_eq!(encode(&Request::Query(query())), legacy);
        assert!(matches!(
            peer_call::decode::<Request>(&legacy),
            Ok(Request::Query(_))
        ));

        let eligibility = wire::Eligibility {
            race: 4,
            dead: false,
            highest_rank: 6,
            skills: vec![wire::AuctionSkill {
                line: 43,
                value: 145,
            }],
            standings: vec![wire::AuctionStanding {
                faction: 72,
                standing: -100,
            }],
        };
        let bytes = encode(&Request::UsableQuery(UsableQuery {
            query: query(),
            eligibility,
        }));
        assert_eq!(bytes[0], 10);
        let Request::UsableQuery(UsableQuery { query, eligibility }) =
            peer_call::decode(&bytes).unwrap()
        else {
            panic!("lost usable search");
        };
        assert_eq!(query.viewer.learned, [77]);
        assert_eq!(eligibility.race, 4);
        assert_eq!(eligibility.highest_rank, 6);
        assert_eq!(eligibility.skills[0].value, 145);
        assert_eq!(eligibility.standings[0].standing, -100);
    }

    #[test]
    fn an_unfunded_bid_reaches_the_realm_with_no_copper_held() {
        let bid = || BidRequest {
            house: 1,
            id: 41,
            offer: 500,
        };
        let Ok((request, held)) = Request::bid(bid(), Err(AuctionRefusal::NotEnoughMoney)) else {
            panic!("the Realm must check the Listing first");
        };
        assert_eq!(held, 0);
        assert!(matches!(
            peer_call::decode::<Request>(&encode(&request)).unwrap(),
            Request::UnfundedBid(BidRequest {
                house: 1,
                id: 41,
                offer: 500
            })
        ));
        assert!(matches!(
            Request::bid(bid(), Ok(())),
            Ok((Request::Bid(_), 500))
        ));
    }

    #[test]
    fn a_pending_listing_keeps_the_letter_author_separate_from_seller_and_gift_creator() {
        let listing = || ListingRequest {
            receipt: AuctionOperationReceipt {
                operation_id: 1,
                auction_id: 0,
                actor_guid: 7,
                item_guid: 42,
                item_entry: 8383,
                item_stack_count: 1,
                item_durability: 0,
                item_enchant_id: 0,
                item_soulbound: false,
                start_bid: 1,
                buyout: 0,
                duration_minutes: 120,
                deposit: 0,
                created_micros: 0,
                expires_micros: 7_200_000_000,
                house: 1,
                deposit_rate: 15,
                consignment_rate: 5,
                random_property_id: 0,
                item_text_id: 8,
            },
            text: Some("Hello".into()),
        };
        let flags = DynFlags {
            crafter_guid: 0,
            unlocked: false,
            wrapped_entry: 8383,
            wrapped_unlocked: false,
            gift_creator_guid: 9,
        };
        let old = Request::ListFlagged(FlaggedListing {
            listing: listing(),
            dynflags: flags.stored(),
        });
        assert_eq!(old.into_listing().unwrap().dynflags, Some(flags));
        for dynflags in [None, Some(flags)] {
            let legacy = Request::ListSigned(SignedListing {
                listing: listing(),
                dynflags: dynflags.map(DynFlags::stored),
                creator_guid: 11,
            });
            let request = peer_call::decode::<Request>(&encode(&legacy)).unwrap();
            let ItemListing {
                listing,
                dynflags: restored_flags,
                creator_guid,
                original,
            } = request.into_listing().unwrap();
            assert!(original.is_none());
            assert_eq!(creator_guid, 11);
            assert_eq!(listing.receipt.item_text_id, 8);
            assert_eq!(listing.text.as_deref(), Some("Hello"));
            assert_eq!(restored_flags, dynflags);
        }
    }
}
