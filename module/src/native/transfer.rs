use lyracore_protocol::codec::{CMSG_PLAYER_LOGIN_OPCODE, MSG_MOVE_WORLDPORT_ACK_OPCODE};
use spacetimedb::sats::bsatn;
use spacetimedb::{
    reducer, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table,
};

use super::directory::{
    self, game_character_directory, game_character_directory_version, CharacterDirectory,
    CharacterDirectoryVersion,
};
use super::handoff::{game_native_handoff, NativeHandoff};
use super::peer_call::{self, Answer, Outcome};
use super::realm_shard::{store_account, store_session};
use super::teleport::NativeTeleportOrigin;
use super::transfer_call::{self, Adoption, Crossing, Leg, Traveller, WorldSession};
use super::{
    game_native_cipher, game_native_player, game_native_world_connection, NativePlayer,
    NativeWorldConnection,
};
use crate::items::game_buyback_state;
use crate::peer::{is_peer, realm_shard, OversizedMessage};
use crate::remote_bindings::peer as remote;
use crate::transfer::{self, game_transfer_in, game_transfer_out, CtxShard};
use crate::{game_account, game_character, game_session};

#[table(accessor = game_native_transfer_pending, name = "volatile_game_native_transfer_pending")]
pub struct NativeTransferPending {
    #[primary_key]
    pub connection_id: ConnectionId,
}

/// A source fence's departure record; see `docs/character-transfer.md#a-stuck-transfer`.
#[table(accessor = game_transfer_departure)]
pub struct TransferDeparture {
    #[primary_key]
    pub transfer_id: u64,
    pub character_guid: u64,
    pub target: Identity,
    pub passenger: DeparturePassenger,
    pub created_micros: i64,
    /// When `operator_resolve_transfer` last asked the target, or 0.
    pub asked_micros: i64,
}

#[derive(SpacetimeType, Clone)]
pub enum DeparturePassenger {
    WorldSession(WorldSessionDeparture),
    /// The crossing as the Import carried it, which the target stored and its Release must match.
    Package(super::package_relocation::Crossing),
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct WorldSessionDeparture {
    pub connection: u128,
    pub origin: Option<NativeTeleportOrigin>,
    /// The directory revision the Import carried, which the target observed.
    pub revision: u64,
}

/// A Transfer this Shard told its source it never imported. It refuses that Transfer's Import for
/// good; transfer ids come from the source's GUID range and are never reused, so it never expires.
#[table(accessor = game_transfer_refusal)]
pub struct TransferRefusal {
    #[primary_key]
    pub transfer_id: u64,
    pub source: Identity,
    pub character_guid: u64,
}

pub(super) fn depart(
    ctx: &ReducerContext,
    transfer_id: u64,
    character_guid: u64,
    target: Identity,
    passenger: DeparturePassenger,
) {
    let departures = ctx.db.game_transfer_departure();
    departures.transfer_id().delete(transfer_id);
    departures.insert(TransferDeparture {
        transfer_id,
        character_guid,
        target,
        passenger,
        created_micros: ctx.timestamp.to_micros_since_unix_epoch(),
        asked_micros: 0,
    });
}

/// Deletes the departure of `transfer_id`; the ledger calls it with each deletion of a source fence.
pub(crate) fn departed(ctx: &ReducerContext, transfer_id: u64) {
    ctx.db
        .game_transfer_departure()
        .transfer_id()
        .delete(transfer_id);
}

pub(super) fn require_not_refused(ctx: &ReducerContext, transfer_id: u64) -> Result<(), String> {
    match ctx
        .db
        .game_transfer_refusal()
        .transfer_id()
        .find(transfer_id)
    {
        Some(_) => Err(format!(
            "Transfer {transfer_id} was answered as never imported here"
        )),
        None => Ok(()),
    }
}

/// A fault a test puts on a Transfer; each is on or off on its own.
#[cfg(feature = "package_test_fixture")]
#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq)]
pub enum TransferFault {
    /// The Import is never sent, as if its outbox row were lost before delivery.
    LoseImport,
    /// The Import's result reducer does nothing, as if it had failed and the host dropped the call.
    LoseResult,
    /// A Package relocation goes as kind 3, as a Shard sent it before kind 13.
    LegacyKind3,
    /// A Package Import's Account ends in one byte more than its layout, as a longer one would.
    TrailingAccountByte,
    /// A Package Import's export blob ends in one byte more than its layout.
    TrailingBlobByte,
    /// A World Session Transfer goes on `game_native_transfer`, as a Shard sent it before kind 13.
    LegacyNativeOutbox,
    /// A World Session's directory move waits 2 s in `game_native_transfer_moved_retry`, as a
    /// resend queued before kind 13 did.
    LegacyNativeMovedRetry,
}

#[cfg(feature = "package_test_fixture")]
impl TransferFault {
    fn id(self) -> u8 {
        match self {
            Self::LoseImport => 0,
            Self::LoseResult => 1,
            Self::LegacyKind3 => 2,
            Self::TrailingAccountByte => 3,
            Self::TrailingBlobByte => 4,
            Self::LegacyNativeOutbox => 5,
            Self::LegacyNativeMovedRetry => 6,
        }
    }
}

#[cfg(feature = "package_test_fixture")]
#[table(accessor = game_debug_transfer_fault)]
pub struct TransferFaultRow {
    #[primary_key]
    pub id: u8,
    pub fault: TransferFault,
}

#[cfg(feature = "package_test_fixture")]
crate::outside_table_catalog!(game_debug_transfer_fault);

#[cfg(feature = "package_test_fixture")]
pub(super) fn has_fault(ctx: &ReducerContext, fault: TransferFault) -> bool {
    ctx.db
        .game_debug_transfer_fault()
        .id()
        .find(fault.id())
        .is_some()
}

#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_set_transfer_fault(
    ctx: &ReducerContext,
    fault: TransferFault,
    on: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let faults = ctx.db.game_debug_transfer_fault();
    faults.id().delete(fault.id());
    if on {
        faults.insert(TransferFaultRow {
            id: fault.id(),
            fault,
        });
    }
    Ok(())
}

pub(super) fn pending(ctx: &ReducerContext, connection_id: ConnectionId) -> bool {
    ctx.db
        .game_native_transfer_pending()
        .connection_id()
        .find(connection_id)
        .is_some()
}

#[table(accessor = game_native_transfer, outbox(remote::idc_native_transfer))]
pub struct NativeTransfer {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub realm: remote::Identity,
    pub transfer_id: u64,
    pub connection: u128,
    pub server_seed: u32,
    pub account: Vec<u8>,
    pub session: Vec<u8>,
    pub client_seed: u32,
    pub client_proof: Vec<u8>,
    pub character_guid: u64,
    pub teleport_counter: u32,
    pub blob: Vec<u8>,
    pub revision: u64,
    pub origin: Vec<u8>,
    #[default(true)]
    pub world_port: bool,
}

/// How a World Port acknowledgement leaves this Shard.
pub(super) enum Departure {
    /// The destination is on this Shard.
    Local,
    /// The Character is behind its source fence and its Import is queued.
    Started,
    /// The Transfer would exceed the Message Ceiling; nothing changed.
    TooLarge(OversizedMessage),
}

pub(super) fn begin(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    player: &NativePlayer,
) -> Result<Departure, String> {
    begin_character(
        ctx,
        connection,
        player.account_id,
        player.character_guid,
        player.teleport_counter,
        player.teleport_origin,
        true,
    )
}

pub(super) fn begin_character(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    account_id: u64,
    guid: u64,
    teleport_counter: u32,
    origin: Option<NativeTeleportOrigin>,
    world_port: bool,
) -> Result<Departure, String> {
    let Some(character) = crate::helpers::character_by_guid(ctx, guid) else {
        return Err("Character no longer exists".into());
    };
    let Some(target) =
        directory::transfer_destination(ctx, guid, character.map_id, character.pending_instance_id)
    else {
        return Ok(Departure::Local);
    };
    if !is_peer(ctx, target) {
        return Err("destination World Shard is not a Peer Shard".into());
    }
    let realm = realm_shard(ctx).ok_or("Transfer requires a Realm Shard")?;
    let account = ctx
        .db
        .game_account()
        .id()
        .find(account_id)
        .ok_or("Account no longer exists")?;
    let session = ctx
        .db
        .game_session()
        .account_id()
        .find(account_id)
        .ok_or("Session no longer exists")?;
    let cipher = ctx
        .db
        .game_native_cipher()
        .connection_id()
        .find(connection.connection_id)
        .ok_or("world proof is missing")?;
    let destination = transfer::Destination {
        map_id: character.map_id,
        instance_id: character.pending_instance_id,
        x: character.x,
        y: character.y,
        z: character.z,
        o: character.orientation,
    };
    let account = bsatn::to_vec(&account).map_err(|error| error.to_string())?;
    let session = super::realm_shard::session_blob(ctx, &session);
    let world_session = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection.connection_id);
    let revision = directory::revision(ctx);
    let aboard = crate::transport::passenger(ctx, guid);
    let transfer_id = *crate::auth::reserve_guids(ctx, 1, u64::MAX)?.start();
    super::world::leave(
        ctx,
        connection.connection_id,
        crate::character::CharacterDeparture::Transfer,
    );
    let mut character = crate::helpers::character_by_guid(ctx, guid)
        .ok_or("Character vanished during departure")?;
    character.relocate(destination);
    ctx.db.game_character().guid().update(character);
    transfer::apply_begin(&mut CtxShard { ctx }, transfer_id, guid, destination, true)?;
    let fence = ctx
        .db
        .game_transfer_out()
        .transfer_id()
        .find(transfer_id)
        .ok_or("Transfer did not create its source fence")?;
    let import = transfer_call::Message::Import(transfer_call::Import {
        crossing: Crossing {
            id: transfer_id,
            guid,
            account_id,
            realm,
            target,
            revision,
        },
        traveller: Traveller::WorldSession(WorldSession {
            connection: connection.connection_id.to_u128(),
            connected: true,
            adoption: Some(Adoption {
                server_seed: connection.server_seed,
                client_seed: cipher.client_seed,
                client_proof: cipher.client_proof,
                session,
                teleport_counter,
                world_port,
            }),
        }),
        account,
        blob: fence.blob,
    });
    #[cfg(feature = "package_test_fixture")]
    let legacy =
        has_fault(ctx, TransferFault::LegacyNativeOutbox).then(|| legacy_import(&import, origin));
    #[cfg(not(feature = "package_test_fixture"))]
    let legacy: Option<NativeTransfer> = None;
    let fits = match &legacy {
        Some(row) => crate::peer::check(&ctx.db.game_native_transfer(), row),
        None => peer_call::check(ctx, target, &import),
    };
    // The departure can write rows the measurement did not see; undo it rather than wedge the lane.
    if let Err(too_large) = fits {
        transfer::apply_abort(&mut CtxShard { ctx }, transfer_id)?;
        if let Some(world_session) = world_session {
            ctx.db.game_native_player().insert(world_session);
        }
        if let Some(aboard) = aboard {
            crate::transport::reboard(ctx, aboard);
        }
        return Ok(Departure::TooLarge(too_large));
    }
    ctx.db
        .game_native_transfer_pending()
        .insert(NativeTransferPending {
            connection_id: connection.connection_id,
        });
    #[cfg(feature = "package_test_fixture")]
    let lost = has_fault(ctx, TransferFault::LoseImport);
    #[cfg(not(feature = "package_test_fixture"))]
    let lost = false;
    match legacy {
        _ if lost => {}
        Some(row) => {
            crate::peer::queue(ctx.db.game_native_transfer(), row)
                .expect("a checked Transfer fits");
        }
        None => peer_call::send(ctx, target, &import),
    }
    depart(
        ctx,
        transfer_id,
        guid,
        target,
        DeparturePassenger::WorldSession(WorldSessionDeparture {
            connection: connection.connection_id.to_u128(),
            origin,
            revision,
        }),
    );
    Ok(Departure::Started)
}

/// The World Session Import as `game_native_transfer` carried it before kind 13.
#[cfg(feature = "package_test_fixture")]
fn legacy_import(
    import: &transfer_call::Message,
    origin: Option<NativeTeleportOrigin>,
) -> NativeTransfer {
    let transfer_call::Message::Import(import) = import else {
        unreachable!("only an Import goes on game_native_transfer");
    };
    let Traveller::WorldSession(WorldSession {
        connection,
        adoption: Some(adoption),
        ..
    }) = &import.traveller
    else {
        unreachable!("a World Session Import carries its adoption");
    };
    let crossing = &import.crossing;
    NativeTransfer {
        id: 0,
        database: remote::Identity(crossing.target),
        realm: remote::Identity(crossing.realm),
        transfer_id: crossing.id,
        connection: *connection,
        server_seed: adoption.server_seed,
        account: import.account.clone(),
        session: adoption.session.clone(),
        client_seed: adoption.client_seed,
        client_proof: adoption.client_proof.clone(),
        character_guid: crossing.guid,
        teleport_counter: adoption.teleport_counter,
        blob: import.blob.clone(),
        revision: crossing.revision,
        origin: bsatn::to_vec(&origin).expect("an origin encodes"),
        world_port: adoption.world_port,
    }
}

/// Bytes a Transfer keeps free under the Message Ceiling when it measures a Character before it
/// departs: the Account, Session and proof it carries, and rows the departure writes, such as a
/// despawned pet's state.
const DEPARTURE_MARGIN_BYTES: usize = 64 * 1024;

/// How long a Character found too large stays refused without another export, so a client that
/// repeats a request cannot make the Shard export it for every packet.
const TOO_LARGE_REUSE_MICROS: i64 = 5_000_000;

/// Whether a Transfer of a Character fits one message, and whether this call measured it.
pub(crate) struct Measurement {
    pub(crate) verdict: Result<(), OversizedMessage>,
    pub(crate) fresh: bool,
}

// Measured verdicts by Character guid, with when they were measured. This Module instance keeps
// them only to save exports; a lost entry costs one export more.
type Measured = std::collections::BTreeMap<u64, (i64, Result<(), OversizedMessage>)>;

thread_local! {
    static MEASURED: std::cell::RefCell<Measured> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

/// Measures a Transfer of `guid`. A verdict that it fits answers the rest of this transaction, so
/// every Gate of one teleport shares it; a verdict that it is too large answers for five seconds.
/// A Character whose rows cannot be exported passes, so the Transfer itself reports why.
pub(crate) fn measure_transfer(ctx: &ReducerContext, guid: u64) -> Measurement {
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let recent = MEASURED.with_borrow_mut(|measured| {
        measured.retain(|_, (at, verdict)| {
            *at <= now
                && match verdict {
                    Ok(()) => *at == now,
                    Err(_) => now - *at < TOO_LARGE_REUSE_MICROS,
                }
        });
        measured.get(&guid).map(|(_, verdict)| *verdict)
    });
    if let Some(verdict) = recent {
        return Measurement {
            verdict,
            fresh: false,
        };
    }
    let anywhere = transfer::Destination {
        map_id: 0,
        instance_id: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        o: 0.0,
    };
    let verdict = match transfer::current_blob(ctx, guid, anywhere) {
        Ok(blob) => crate::peer::fits("game_peer_call", blob.len(), DEPARTURE_MARGIN_BYTES),
        Err(_) => Ok(()),
    };
    MEASURED.with_borrow_mut(|measured| measured.insert(guid, (now, verdict)));
    Measurement {
        verdict,
        fresh: true,
    }
}

/// Drops `guid`'s reused measurement after it shrank.
pub(crate) fn forget_measurement(guid: u64) {
    MEASURED.with_borrow_mut(|measured| measured.remove(&guid));
}

fn require_world_peer(ctx: &ReducerContext, realm: Identity) -> Result<(), String> {
    if realm_shard(ctx) == Some(realm) && ctx.sender() != realm && is_peer(ctx, ctx.sender()) {
        Ok(())
    } else {
        Err("caller is not a Peer Shard".into())
    }
}

/// A World Session Import that `game_native_transfer` delivers; it drains (ADR 0010 step 4.3).
#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn idc_native_transfer(
    ctx: &ReducerContext,
    realm: Identity,
    transfer_id: u64,
    connection: u128,
    server_seed: u32,
    account: Vec<u8>,
    session: Vec<u8>,
    client_seed: u32,
    client_proof: Vec<u8>,
    character_guid: u64,
    teleport_counter: u32,
    blob: Vec<u8>,
    revision: u64,
    origin: Vec<u8>,
    world_port: bool,
) -> Result<(), String> {
    require_world_peer(ctx, realm)?;
    let _ = origin;
    import_arrival(
        ctx,
        Arrival {
            realm,
            transfer_id,
            character_guid,
            account_id: None,
            connection,
            account,
            blob,
            revision,
            adoption: Adoption {
                server_seed,
                client_seed,
                client_proof,
                session,
                teleport_counter,
                world_port,
            },
        },
    )
}

struct Arrival {
    realm: Identity,
    transfer_id: u64,
    character_guid: u64,
    /// The Account kind 13's crossing names; the old receiver's call names none.
    account_id: Option<u64>,
    connection: u128,
    account: Vec<u8>,
    blob: Vec<u8>,
    revision: u64,
    adoption: Adoption,
}

fn import_arrival(ctx: &ReducerContext, arrival: Arrival) -> Result<(), String> {
    let Arrival {
        realm,
        transfer_id,
        character_guid,
        account_id,
        connection,
        account,
        blob,
        revision,
        adoption,
    } = arrival;
    require_world_peer(ctx, realm)?;
    require_not_refused(ctx, transfer_id)?;
    // Strict: kind 13 pins these layouts, and a longer layout must not decode silently.
    let account_row: crate::auth::Account = peer_call::decode(&account)
        .map_err(|error| format!("the Import's Account does not decode: {error}"))?;
    let session_row: crate::auth::Session =
        peer_call::decode(super::realm_shard::session_parts(&adoption.session).bytes)
            .map_err(|error| format!("the Import's Session does not decode: {error}"))?;
    let decoded: transfer::ExportBlob = peer_call::decode(&blob)
        .map_err(|error| format!("the Import's export blob does not decode: {error}"))?;
    let character = transfer::decode_character_row(transfer_id, &decoded.character_row)?;
    if decoded.transfer_id != transfer_id
        || decoded.character_guid != character_guid
        || character.guid != character_guid
        || account_id.is_some_and(|id| id != account_row.id)
        || !super::instance_allocation::hosts(ctx, decoded.dest_map_id, ctx.database_identity())
    {
        return Err("Transfer destination or Character does not match".into());
    }
    let account = store_account(ctx, &account)?;
    if character.account_id != account.id || session_row.account_id != account.id || account.banned
    {
        return Err("Account cannot Transfer this Character".into());
    }
    store_session(ctx, &adoption.session)?;
    if ctx
        .db
        .game_transfer_in()
        .transfer_id()
        .find(transfer_id)
        .is_none()
        && (transfer::is_in_transit(ctx, character_guid)
            || crate::helpers::character_by_guid(ctx, character_guid).is_some())
    {
        return Err("Transfer target already holds this Character".into());
    }
    let first_import = ctx
        .db
        .game_transfer_in()
        .transfer_id()
        .find(transfer_id)
        .is_none();
    transfer::apply_import_blob(&mut CtxShard { ctx }, transfer_id, blob)?;
    if adoption.world_port
        && ctx
            .db
            .game_buyback_state()
            .character_guid()
            .find(character_guid)
            .is_none()
    {
        return Err("World Port Transfer has no buyback World Session state".into());
    }
    if first_import {
        crate::battleground::queue::imported(
            ctx,
            character_guid,
            connection,
            decoded.dest_map_id,
            decoded.dest_instance_id,
        )?;
        super::instance_shard::imported(
            ctx,
            character_guid,
            connection,
            decoded.dest_map_id,
            decoded.dest_instance_id,
            None,
        )?;
    }
    directory::observe_revision(ctx, revision);
    let connection_id = ConnectionId::from_u128(connection);
    let handoffs = ctx.db.game_native_handoff();
    handoffs.connection_id().delete(connection_id);
    handoffs.insert(NativeHandoff {
        connection_id,
        server_seed: adoption.server_seed,
        account_id: account.id,
        client_seed: adoption.client_seed,
        client_proof: adoption.client_proof,
        character_guid: Some(character_guid),
        world_port: adoption.world_port,
        teleport_counter: adoption.teleport_counter,
        transfer_id,
        transfer_source: Some(ctx.sender()),
    });
    Ok(())
}

#[table(accessor = game_native_transfer_moved, outbox(remote::idc_native_transfer_moved))]
pub struct NativeTransferMoved {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub world: remote::Identity,
    pub transfer_id: u64,
    pub character_guid: u64,
    pub account_id: u64,
    pub connection: u128,
    pub revision: u64,
}

// Never fails after the host's check; see `docs/character-transfer.md#a-stuck-transfer`.
#[reducer(on_result(game_native_transfer))]
pub fn native_transfer_answered(
    ctx: &ReducerContext,
    call: NativeTransfer,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    #[cfg(feature = "package_test_fixture")]
    if has_fault(ctx, TransferFault::LoseResult) {
        spacetimedb::log::warn!(
            "Transfer {} result dropped by a test fault",
            call.transfer_id
        );
        return Ok(());
    }
    match result {
        Err(error) => {
            spacetimedb::log::warn!("Transfer {} refused: {error}", call.transfer_id);
            let origin = bsatn::from_slice(&call.origin).unwrap_or_else(|error| {
                spacetimedb::log::error!(
                    "Transfer {} carries an unreadable origin ({error}); its departure record names it",
                    call.transfer_id
                );
                departure_origin(ctx, call.transfer_id)
            });
            abort(
                ctx,
                call.transfer_id,
                call.character_guid,
                origin,
                call.connection,
            );
        }
        Ok(()) => roll_forward(
            ctx,
            call.transfer_id,
            call.character_guid,
            call.realm.0,
            call.database.0,
            call.connection,
            call.revision,
        ),
    }
    Ok(())
}

fn departure_origin(ctx: &ReducerContext, transfer_id: u64) -> Option<NativeTeleportOrigin> {
    match ctx
        .db
        .game_transfer_departure()
        .transfer_id()
        .find(transfer_id)
        .map(|departure| departure.passenger)
    {
        Some(DeparturePassenger::WorldSession(departure)) => departure.origin,
        _ => None,
    }
}

/// Settles a Transfer its target never imported: the Character returns to its origin on this Shard
/// and its World Session ends.
pub(super) fn abort(
    ctx: &ReducerContext,
    transfer_id: u64,
    guid: u64,
    origin: Option<NativeTeleportOrigin>,
    connection: u128,
) {
    let fenced = ctx
        .db
        .game_transfer_out()
        .transfer_id()
        .find(transfer_id)
        .is_some();
    if !fenced {
        spacetimedb::log::error!(
            "Transfer {transfer_id} has no source fence here to abort; Character {guid} is left as it is"
        );
    } else if let Err(error) = transfer::apply_abort(&mut CtxShard { ctx }, transfer_id) {
        spacetimedb::log::error!("Transfer {transfer_id} keeps its source fence: {error}");
    } else {
        clear_pending_playtest(ctx, guid);
        if origin.is_none() {
            spacetimedb::log::error!(
                "Transfer {transfer_id} aborted without an origin: Character {guid} stays at its destination"
            );
        }
        super::teleport::restore_origin(ctx, guid, origin);
    }
    super::disconnect(ctx, ConnectionId::from_u128(connection));
}

/// Settles a Transfer its target imported: the source copy goes and the Realm Shard is told.
/// `revision` need only be newer than the Realm Shard's for this Character; the target stores none.
pub(super) fn roll_forward(
    ctx: &ReducerContext,
    transfer_id: u64,
    guid: u64,
    realm: Identity,
    target: Identity,
    connection: u128,
    revision: u64,
) {
    let Some(account_id) = ctx
        .db
        .game_character()
        .guid()
        .find(guid)
        .map(|character| character.account_id)
    else {
        spacetimedb::log::error!(
            "Transfer {transfer_id} was imported but Character {guid} is missing here; it keeps its source fence"
        );
        return;
    };
    if let Err(error) = transfer::apply_confirm(&mut CtxShard { ctx }, transfer_id)
        .and_then(|()| transfer::apply_finish_step(&mut CtxShard { ctx }, transfer_id))
    {
        spacetimedb::log::error!(
            "Transfer {transfer_id} was imported but its source cannot finish: {error}"
        );
        return;
    }
    let crossing = Crossing {
        id: transfer_id,
        guid,
        account_id,
        realm,
        target,
        revision,
    };
    #[cfg(feature = "package_test_fixture")]
    if has_fault(ctx, TransferFault::LegacyNativeMovedRetry) {
        ctx.db
            .game_native_transfer_moved_retry()
            .insert(NativeTransferMovedRetry {
                scheduled_id: 0,
                scheduled_at: (ctx.timestamp + spacetimedb::TimeDuration::from_micros(2_000_000))
                    .into(),
                call: NativeTransferMoved {
                    id: 0,
                    database: remote::Identity(realm),
                    world: remote::Identity(target),
                    transfer_id,
                    character_guid: guid,
                    account_id,
                    connection,
                    revision,
                },
            });
        return;
    }
    send_moved(ctx, crossing, connection);
}

fn leg(crossing: Crossing, connection: u128, connected: bool) -> Leg {
    Leg {
        crossing,
        traveller: Traveller::WorldSession(WorldSession {
            connection,
            connected,
            adoption: None,
        }),
    }
}

fn send_moved(ctx: &ReducerContext, crossing: Crossing, connection: u128) {
    let realm = crossing.realm;
    peer_call::send(
        ctx,
        realm,
        &transfer_call::Message::Moved(leg(crossing, connection, true)),
    );
}

fn send_release(ctx: &ReducerContext, crossing: Crossing, connection: u128, connected: bool) {
    let target = crossing.target;
    peer_call::send(
        ctx,
        target,
        &transfer_call::Message::Release(leg(crossing, connection, connected)),
    );
}

impl NativeTransferMoved {
    fn crossing(&self) -> Crossing {
        Crossing {
            id: self.transfer_id,
            guid: self.character_guid,
            account_id: self.account_id,
            realm: self.database.0,
            target: self.world.0,
            revision: self.revision,
        }
    }
}

impl NativeTransferRelease {
    /// The crossing of a release from before kind 13, which names no Account or revision: the
    /// target matches a World Session Release by its Handoff.
    fn crossing(&self) -> Crossing {
        Crossing {
            id: self.transfer_id,
            guid: self.character_guid,
            account_id: 0,
            realm: self.realm.0,
            target: self.database.0,
            revision: 0,
        }
    }
}

/// Makes this Realm Shard's directory name the World Shard and Account its own profile row of `guid`
/// names, at revision 0, so that World Shard's waiting directory move applies in full. It writes
/// only routing; see `docs/character-transfer.md#a-stuck-transfer`.
#[reducer]
pub fn operator_rearm_character_directory(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    use super::directory::game_character_profile;
    crate::helpers::require_operator(ctx)?;
    if crate::peer::world_shard(ctx).is_none() {
        return Err("only a Realm Shard keeps the Character directory".into());
    }
    let profile = ctx
        .db
        .game_character_profile()
        .guid()
        .find(guid)
        .filter(|profile| !profile.deleted)
        .ok_or("this Realm Shard has no live profile of that Character")?;
    let directory = ctx.db.game_character_directory();
    if let Some(entry) = directory
        .guid()
        .find(guid)
        .filter(|entry| entry.world != profile.world)
        .filter(|entry| is_peer(ctx, entry.world) && directory::worlds(ctx).contains(&entry.world))
    {
        return Err(format!(
            "the directory names {}, a World Shard of this Realm, where the profile names {}: the \
             Character's move may have finished before its profile came; see \
             docs/character-transfer.md#a-stuck-transfer",
            entry.world, profile.world
        ));
    }
    directory.guid().delete(guid);
    directory.insert(CharacterDirectory {
        guid,
        account_id: profile.account_id,
        world: profile.world,
    });
    let versions = ctx.db.game_character_directory_version();
    versions.guid().delete(guid);
    versions.insert(CharacterDirectoryVersion {
        guid,
        revision: 0,
        world: profile.world,
    });
    spacetimedb::log::warn!(
        "Operator re-armed the directory of Character {guid} to name {}",
        profile.world
    );
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum MovePlan {
    Apply,
    AlreadyApplied,
}

fn plan_move(
    entry: &CharacterDirectory,
    version: &CharacterDirectoryVersion,
    sender: Identity,
    target: Identity,
    account_id: u64,
    revision: u64,
) -> Result<MovePlan, String> {
    if entry.account_id != account_id {
        return Err("Character directory Account cannot change".into());
    }
    if entry.world == target && version.world == target {
        return Ok(MovePlan::AlreadyApplied);
    }
    if version.world != sender {
        return Err("only the current World Shard can Transfer a Character directory entry".into());
    }
    if revision <= version.revision {
        return Err("Character directory holds a newer revision than this Transfer".into());
    }
    Ok(MovePlan::Apply)
}

/// Ok means the directory names `world` afterwards: the source then releases the Character.
#[reducer]
pub fn idc_native_transfer_moved(
    ctx: &ReducerContext,
    world: Identity,
    transfer_id: u64,
    character_guid: u64,
    account_id: u64,
    connection: u128,
    revision: u64,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    if !is_peer(ctx, world) || world == ctx.sender() {
        return Err("Transfer target is not another Peer World Shard".into());
    }
    let directory = ctx.db.game_character_directory();
    let mut entry = directory
        .guid()
        .find(character_guid)
        .ok_or("Character directory entry is missing")?;
    let versions = ctx.db.game_character_directory_version();
    let mut version = versions
        .guid()
        .find(character_guid)
        .ok_or("Character directory revision is missing")?;
    if plan_move(&entry, &version, ctx.sender(), world, account_id, revision)?
        == MovePlan::AlreadyApplied
    {
        return Ok(());
    }
    entry.world = world;
    version.world = world;
    version.revision = revision;
    directory.guid().update(entry);
    versions.guid().update(version);
    super::replacement::moved(ctx, account_id, connection, ctx.sender(), world);
    directory::observe_revision(ctx, revision);
    super::realm_party::moved(ctx, character_guid);
    super::realm_communication::moved(ctx, character_guid);
    let _ = transfer_id;
    Ok(())
}

#[table(accessor = game_native_transfer_moved_retry, scheduled(retry_native_transfer_moved))]
pub struct NativeTransferMovedRetry {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: NativeTransferMoved,
}
crate::virtual_clock_exempt!(game_native_transfer_moved_retry);

#[reducer]
pub fn retry_native_transfer_moved(
    ctx: &ReducerContext,
    retry: NativeTransferMovedRetry,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    send_moved(ctx, retry.call.crossing(), retry.call.connection);
    Ok(())
}

#[table(accessor = game_native_transfer_release_retry, scheduled(retry_native_transfer_release))]
pub struct NativeTransferReleaseRetry {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: NativeTransferRelease,
}
crate::virtual_clock_exempt!(game_native_transfer_release_retry);

#[reducer]
pub fn retry_native_transfer_release(
    ctx: &ReducerContext,
    retry: NativeTransferReleaseRetry,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    send_release(
        ctx,
        retry.call.crossing(),
        retry.call.connection,
        retry.call.connected,
    );
    Ok(())
}

#[table(accessor = game_native_transfer_release, outbox(remote::idc_native_transfer_release))]
pub struct NativeTransferRelease {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub realm: remote::Identity,
    pub transfer_id: u64,
    pub character_guid: u64,
    pub connection: u128,
    pub connected: bool,
}

/// Counts the Transfer outbox and retry rows that address `shard` or name it as the destination
/// World Shard.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    let moved = |call: &NativeTransferMoved| call.database.0 == shard || call.world.0 == shard;
    ctx.db
        .game_native_transfer()
        .iter()
        .filter(|call| call.database.0 == shard)
        .count()
        + ctx
            .db
            .game_native_transfer_moved()
            .iter()
            .filter(moved)
            .count()
        + ctx
            .db
            .game_native_transfer_moved_retry()
            .iter()
            .filter(|retry| moved(&retry.call))
            .count()
        + ctx
            .db
            .game_native_transfer_release()
            .iter()
            .filter(|call| call.database.0 == shard)
            .count()
        + ctx
            .db
            .game_native_transfer_release_retry()
            .iter()
            .filter(|retry| retry.call.database.0 == shard)
            .count()
        + peer_call::unsettled::<transfer_call::Message>(ctx)
            .iter()
            .filter(|(to, message)| {
                message.session().is_some() && (*to == shard || message.crossing().target == shard)
            })
            .count()
}

/// Whether an Import of Transfer `transfer_id` may still run on its target: queued on either path.
pub(super) fn import_pending(ctx: &ReducerContext, transfer_id: u64) -> bool {
    ctx.db
        .game_native_transfer()
        .iter()
        .any(|call| call.transfer_id == transfer_id)
        || peer_call::unsettled::<transfer_call::Message>(ctx)
            .iter()
            .any(|(_, message)| {
                matches!(message, transfer_call::Message::Import(import)
                if import.crossing.id == transfer_id && message.session().is_some())
            })
}

/// Counts the departures whose target is `shard`: Transfers that only asking `shard` can settle.
pub(crate) fn departures_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    ctx.db
        .game_transfer_departure()
        .iter()
        .filter(|departure| departure.target == shard)
        .count()
}

/// Counts the Handoffs that a Transfer from `shard` still fences, until its release.
pub(crate) fn arriving_from(ctx: &ReducerContext, shard: Identity) -> usize {
    ctx.db
        .game_native_handoff()
        .iter()
        .filter(|handoff| {
            handoff.transfer_source == Some(shard) && super::handoff::fenced(ctx, handoff)
        })
        .count()
}

/// Queues a Transfer release to `target`, which a test makes refuse it.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_native_transfer_release(
    ctx: &ReducerContext,
    target: Identity,
    character_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::peer::queue(
        ctx.db.game_native_transfer_release(),
        NativeTransferRelease {
            id: 0,
            database: remote::Identity(target),
            realm: remote::Identity(ctx.database_identity()),
            transfer_id: 0,
            character_guid,
            connection: 0,
            connected: false,
        },
    )?;
    Ok(())
}

/// Queues a directory update addressed to `database` for a Transfer toward `world`, which a test
/// makes refuse it.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_native_transfer_moved(
    ctx: &ReducerContext,
    database: Identity,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::peer::queue(
        ctx.db.game_native_transfer_moved(),
        NativeTransferMoved {
            id: 0,
            database: remote::Identity(database),
            world: remote::Identity(world),
            transfer_id: 0,
            character_guid: 9,
            account_id: 0,
            connection: 0,
            revision: 0,
        },
    )?;
    Ok(())
}

/// Records a Transfer from `source` whose release has not arrived.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_insert_native_transfer_arrival(
    ctx: &ReducerContext,
    source: Identity,
    transfer_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.game_transfer_in().insert(transfer::TransferIn {
        transfer_id,
        character_guid: 9,
        blob: Vec::new(),
        created_micros: 0,
        bot_intent_id: 0,
        bot_controller_generation: 0,
        bot_intent_created_micros: 0,
        bot_intent_source: Identity::ZERO,
        source_map_id: 0,
        source_instance_id: 0,
        source_locator_revision: 0,
    });
    ctx.db.game_native_handoff().insert(NativeHandoff {
        connection_id: ConnectionId::from_u128(u128::from(transfer_id)),
        server_seed: 0,
        account_id: 0,
        client_seed: 0,
        client_proof: Vec::new(),
        character_guid: Some(9),
        world_port: true,
        teleport_counter: 0,
        transfer_id,
        transfer_source: Some(source),
    });
    Ok(())
}

crate::outside_table_catalog!(
    game_transfer_departure,
    game_transfer_refusal,
    game_native_transfer_pending,
    game_native_transfer,
    game_native_transfer_moved,
    game_native_transfer_moved_retry,
    game_native_transfer_release_retry,
    game_native_transfer_release
);

#[reducer(on_result(game_native_transfer_moved))]
pub fn native_transfer_moved_answered(
    ctx: &ReducerContext,
    call: NativeTransferMoved,
    result: Result<(), String>,
) {
    if crate::peer::require_host_result(ctx).is_err() {
        return;
    }
    match result {
        Err(error) => {
            spacetimedb::log::error!(
                "Transfer {} directory update waits: {error}",
                call.transfer_id
            );
            send_moved(ctx, call.crossing(), call.connection);
        }
        Ok(()) => send_release(ctx, call.crossing(), call.connection, true),
    }
}

#[reducer]
pub fn idc_native_transfer_release(
    ctx: &ReducerContext,
    realm: Identity,
    transfer_id: u64,
    character_guid: u64,
    connection: u128,
    connected: bool,
) -> Result<(), String> {
    release(
        ctx,
        realm,
        transfer_id,
        character_guid,
        connection,
        connected,
    )
}

/// Lifts the arrival fence and hands the World Session to the Handoff: a connected release starts
/// its adoption deadline, the release after the source lost the connection drops it. Matched by the
/// Handoff, and Ok again once the Handoff is gone.
fn release(
    ctx: &ReducerContext,
    realm: Identity,
    transfer_id: u64,
    character_guid: u64,
    connection: u128,
    connected: bool,
) -> Result<(), String> {
    require_world_peer(ctx, realm)?;
    let handoff = ctx
        .db
        .game_native_handoff()
        .connection_id()
        .find(ConnectionId::from_u128(connection));
    // A released Handoff that this Shard abandoned has already reported its World Session closed.
    if handoff.is_none()
        && ctx
            .db
            .game_transfer_in()
            .transfer_id()
            .find(transfer_id)
            .is_none()
    {
        if !connected && !super::has_world_session(ctx, character_guid) {
            clear_pending_playtest(ctx, character_guid);
        }
        return Ok(());
    }
    let handoff = handoff
        .filter(|handoff| {
            handoff.transfer_id == transfer_id
                && handoff.transfer_source == Some(ctx.sender())
                && handoff.character_guid == Some(character_guid)
        })
        .ok_or("Transfer release does not match its Handoff")?;
    if let Some(receipt) = ctx.db.game_transfer_in().transfer_id().find(transfer_id) {
        if receipt.character_guid != character_guid {
            return Err("Transfer receipt belongs to another Character".into());
        }
        transfer::apply_release(&mut CtxShard { ctx }, transfer_id)?;
    }
    if connected {
        super::handoff::await_adoption(
            ctx,
            handoff.connection_id,
            if handoff.world_port {
                MSG_MOVE_WORLDPORT_ACK_OPCODE
            } else {
                CMSG_PLAYER_LOGIN_OPCODE
            },
        );
    } else {
        super::handoff::abandon(ctx, handoff.connection_id);
    }
    Ok(())
}

pub(super) fn clear_pending_playtest(ctx: &ReducerContext, guid: u64) {
    if let Some(mut character) = crate::helpers::character_by_guid(ctx, guid) {
        let (godmode, speed) = crate::character::persisted_gm_playtest(
            character.pending_godmode,
            character.pending_run_speed_mult_bp,
            true,
        );
        character.pending_godmode = godmode;
        character.pending_run_speed_mult_bp = speed;
        ctx.db.game_character().guid().update(character);
    }
}

#[reducer(on_result(game_native_transfer_release))]
pub fn native_transfer_release_answered(
    ctx: &ReducerContext,
    call: NativeTransferRelease,
    result: Result<(), String>,
) {
    if crate::peer::require_host_result(ctx).is_err() {
        return;
    }
    match result {
        Err(error) => {
            spacetimedb::log::error!("Transfer {} release waits: {error}", call.transfer_id);
            send_release(ctx, call.crossing(), call.connection, call.connected);
        }
        Ok(()) => released(ctx, call.crossing(), call.connection, call.connected),
    }
}

/// The target released the Character: hand the connection to it, or, when the connection is gone,
/// tell it so once.
fn released(ctx: &ReducerContext, crossing: Crossing, connection: u128, connected: bool) {
    let connection_id = ConnectionId::from_u128(connection);
    if ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .is_some()
    {
        super::handoff::write_marker(ctx, connection_id, crossing.target);
        super::realm_communication::released(ctx, connection_id);
    } else {
        ctx.db
            .game_native_transfer_pending()
            .connection_id()
            .delete(connection_id);
        if connected {
            send_release(ctx, crossing, connection, false);
        }
    }
}

/// A World Session's step on kind 13; `peer_call::apply` checked that a Peer Shard sent it.
pub(super) fn apply(ctx: &ReducerContext, message: transfer_call::Message) -> Result<(), String> {
    let session = message
        .session()
        .cloned()
        .ok_or("not a World Session Transfer")?;
    let here = ctx.database_identity();
    match message {
        transfer_call::Message::Import(import) => {
            let crossing = import.crossing;
            if crossing.target != here {
                return Err("Transfer target does not match".into());
            }
            let adoption = session
                .adoption
                .ok_or("the World Session Import carries no adoption")?;
            import_arrival(
                ctx,
                Arrival {
                    realm: crossing.realm,
                    transfer_id: crossing.id,
                    character_guid: crossing.guid,
                    account_id: Some(crossing.account_id),
                    connection: session.connection,
                    account: import.account,
                    blob: import.blob,
                    revision: crossing.revision,
                    adoption,
                },
            )
        }
        transfer_call::Message::Moved(Leg { crossing, .. }) => {
            if crossing.realm != here {
                return Err("Transfer Realm Shard does not match".into());
            }
            idc_native_transfer_moved(
                ctx,
                crossing.target,
                crossing.id,
                crossing.guid,
                crossing.account_id,
                session.connection,
                crossing.revision,
            )
        }
        transfer_call::Message::Release(Leg { crossing, .. }) => {
            if crossing.target != here {
                return Err("Transfer target does not match".into());
            }
            release(
                ctx,
                crossing.realm,
                crossing.id,
                crossing.guid,
                session.connection,
                session.connected,
            )
        }
    }
}

// A World Session Import that failed in any way turns back at once: a player waits, and a failure
// means its target committed nothing. Moved and Release resend until they land.
pub(super) fn answered(
    ctx: &ReducerContext,
    message: transfer_call::Message,
    outcome: Outcome,
) -> Answer {
    let Some(session) = message.session().cloned() else {
        return Answer::Settled;
    };
    match (message, outcome) {
        (transfer_call::Message::Moved(Leg { crossing, .. }), Outcome::Accepted) => {
            send_release(ctx, crossing, session.connection, true);
        }
        (transfer_call::Message::Release(Leg { crossing, .. }), Outcome::Accepted) => {
            released(ctx, crossing, session.connection, session.connected);
        }
        (transfer_call::Message::Moved(_) | transfer_call::Message::Release(_), _) => {
            return Answer::Resend;
        }
        (transfer_call::Message::Import(import), Outcome::Accepted) => {
            let crossing = import.crossing;
            #[cfg(feature = "package_test_fixture")]
            if has_fault(ctx, TransferFault::LoseResult) {
                spacetimedb::log::warn!("Transfer {} result dropped by a test fault", crossing.id);
                return Answer::Settled;
            }
            roll_forward(
                ctx,
                crossing.id,
                crossing.guid,
                crossing.realm,
                crossing.target,
                session.connection,
                crossing.revision,
            );
        }
        (transfer_call::Message::Import(import), _) => {
            let crossing = import.crossing;
            let origin = departure_origin(ctx, crossing.id);
            abort(ctx, crossing.id, crossing.guid, origin, session.connection);
        }
    }
    Answer::Settled
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: u64 = 42;
    const ACCOUNT: u64 = 7;

    fn source() -> Identity {
        Identity::from_byte_array([1; 32])
    }

    fn target() -> Identity {
        Identity::from_byte_array([2; 32])
    }

    fn directory_at(
        world: Identity,
        revision: u64,
    ) -> (CharacterDirectory, CharacterDirectoryVersion) {
        (
            CharacterDirectory {
                guid: GUID,
                account_id: ACCOUNT,
                world,
            },
            CharacterDirectoryVersion {
                guid: GUID,
                revision,
                world,
            },
        )
    }

    fn plan(
        world: Identity,
        current: u64,
        sender: Identity,
        revision: u64,
    ) -> Result<MovePlan, String> {
        let (entry, version) = directory_at(world, current);
        plan_move(&entry, &version, sender, target(), ACCOUNT, revision)
    }

    // The margin a departure keeps covers kind 13's envelope with room to spare for the rows the
    // departure writes after the measurement.
    #[test]
    fn a_world_session_import_envelope_fits_well_inside_the_departure_margin() {
        let identity = Some(Identity::from_byte_array([0xff; 32]));
        let account = crate::auth::Account {
            id: u64::MAX,
            username: "W".repeat(32),
            salt: vec![0xff; 32],
            verifier: vec![0xff; 32],
            identity,
            banned: true,
            alpha_test_tools: true,
            gm_level: u8::MAX,
        };
        let session = crate::auth::Session {
            account_id: u64::MAX,
            session_key: vec![0xff; 40],
            identity,
            created_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
        };
        let import = transfer_call::Message::Import(transfer_call::Import {
            crossing: Crossing {
                id: u64::MAX,
                guid: u64::MAX,
                account_id: u64::MAX,
                realm: source(),
                target: target(),
                revision: u64::MAX,
            },
            traveller: Traveller::WorldSession(WorldSession {
                connection: u128::MAX,
                connected: true,
                adoption: Some(Adoption {
                    server_seed: u32::MAX,
                    client_seed: u32::MAX,
                    client_proof: vec![0xff; 20],
                    session: bsatn::to_vec(&session).unwrap(),
                    teleport_counter: u32::MAX,
                    world_port: true,
                }),
            }),
            account: bsatn::to_vec(&account).unwrap(),
            blob: Vec::new(),
        });
        let row = super::super::peer_call::PeerCall {
            id: u64::MAX,
            database: remote::Identity(target()),
            kind: u16::MAX,
            payload: bsatn::to_vec(&import).unwrap(),
            attempt: u32::MAX,
        };
        let envelope = bsatn::to_len(&row).unwrap();
        assert!(envelope <= 1024, "{envelope}");
        assert!(DEPARTURE_MARGIN_BYTES - envelope >= 63 * 1024);
    }

    #[test]
    fn a_newer_move_from_the_current_owner_applies() {
        assert_eq!(plan(source(), 10, source(), 11), Ok(MovePlan::Apply));
    }

    #[test]
    fn a_move_the_directory_already_shows_is_accepted_without_change() {
        assert_eq!(
            plan(target(), 11, source(), 11),
            Ok(MovePlan::AlreadyApplied)
        );
    }

    #[test]
    fn an_older_move_from_the_owner_is_refused_while_the_directory_names_the_source() {
        assert!(plan(source(), 12, source(), 11).is_err());
        assert!(plan(source(), 11, source(), 11).is_err());
    }

    #[test]
    fn a_move_from_a_world_shard_that_does_not_own_the_entry_is_refused() {
        let other = Identity::from_byte_array([3; 32]);
        assert!(plan(other, 10, source(), 11).is_err());
    }

    #[test]
    fn a_move_for_another_account_is_refused_even_when_the_directory_names_the_target() {
        let (entry, version) = directory_at(target(), 11);
        assert!(plan_move(&entry, &version, source(), target(), ACCOUNT + 1, 11).is_err());
    }
}
