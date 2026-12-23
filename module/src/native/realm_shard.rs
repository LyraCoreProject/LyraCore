//! A Realm split into a Realm Shard and World Shards. The Realm Shard keeps logon, Accounts,
//! Sessions, the Login Queue and the Character directory. It routes Character selection to the
//! World Shards and hands World Sessions to them to enter the world.

use lyracore_protocol::codec::{
    CMSG_CHAR_CREATE_OPCODE, CMSG_CHAR_DELETE_OPCODE, CMSG_CHAR_ENUM_OPCODE,
    CMSG_CHAR_RENAME_OPCODE, CMSG_LOGOUT_REQUEST_OPCODE, CMSG_PLAYER_LOGIN_OPCODE,
    SMSG_CHAR_CREATE_OPCODE, SMSG_CHAR_DELETE_OPCODE, SMSG_CHAR_ENUM_OPCODE,
    SMSG_CHAR_RENAME_OPCODE,
};
use spacetimedb::sats::bsatn;
use spacetimedb::{
    reducer, table, ConnectionId, Identity, ReducerContext, ScheduleAt, Table, TimeDuration,
    Timestamp,
};

use super::directory::{self, game_character_directory, game_map_owner};
use super::handoff::NativeHandoff;
use super::preference_sync::{self, Snapshot};
use super::{
    game_native_cipher, game_native_world_connection, NativeActive, NativeWorldConnection,
    NativeWorldState, Rollback,
};
use crate::auth::{Account, Session};
use crate::game_character;
use crate::peer::{realm_shard, require_sender, world_shard};
use crate::remote_bindings::peer as remote;
use crate::{game_account, game_session};

/// An Account whose World Session this Realm Shard handed to a World Shard.
#[table(accessor = game_native_away, name = "volatile_game_native_away")]
pub struct NativeAway {
    #[primary_key]
    pub account_id: u64,
    pub connection_id: ConnectionId,
    #[default(None::<Identity>)]
    pub world: Option<Identity>,
    #[default(0u64)]
    pub character_guid: u64,
    /// This Realm Shard's stamp for the arrival of the World Session on `world`, unique per
    /// arrival; 0 for a record from before arrivals were stamped.
    #[default(0u64)]
    pub arrival: u64,
}

pub(crate) fn away_accounts(ctx: &ReducerContext) -> Vec<u64> {
    ctx.db
        .game_native_away()
        .iter()
        .map(|away| away.account_id)
        .collect()
}

fn at_selection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
) -> Option<NativeWorldConnection> {
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .filter(|connection| {
            matches!(
                connection.state,
                NativeWorldState::CharacterSelection { .. }
            )
        })
}

fn blob<T: spacetimedb::Serialize>(row: &T) -> Vec<u8> {
    bsatn::to_vec(row).expect("a table row encodes")
}

pub(super) fn store_account(ctx: &ReducerContext, account: &[u8]) -> Result<Account, String> {
    let account: Account = bsatn::from_slice(account).map_err(|error| error.to_string())?;
    let accounts = ctx.db.game_account();
    accounts.id().delete(account.id);
    accounts.username().delete(&account.username);
    Ok(accounts.insert(account))
}

// Keep the original Session bytes for the default language and accept sessions
// from peers predating locale negotiation. Non-default locales carry a tagged envelope.
const LOCALIZED_SESSION: &[u8] = b"LYRA-LOCALE\x01";
pub(super) fn session_blob(ctx: &ReducerContext, session: &Session) -> Vec<u8> {
    Snapshot::capture(ctx, session.account_id).wrap(&localized_session(ctx, session))
}

fn localized_session(ctx: &ReducerContext, session: &Session) -> Vec<u8> {
    let locale = crate::auth::account_locale(ctx, session.account_id);
    // The low bits remain the DBC locale. Windows sessions keep the existing envelope.
    let locale = locale | (u8::from(crate::auth::mac_client(ctx, session.account_id)) << 7);
    let bytes = blob(session);
    if let Some((played, since)) = super::play_time::history(ctx, session.account_id) {
        return [
            LOCALIZED_SESSION,
            &[locale | 0x40],
            &played.to_le_bytes(),
            &since.to_le_bytes(),
            &bytes,
        ]
        .concat();
    }
    if locale == 0 {
        return bytes;
    }
    [LOCALIZED_SESSION, &[locale], bytes.as_slice()].concat()
}

pub(super) struct SessionParts<'a> {
    locale: u8,
    mac: bool,
    history: Option<(u64, u64)>,
    preferences: Option<Snapshot>,
    pub bytes: &'a [u8],
}

pub(super) fn session_parts(session: &[u8]) -> SessionParts<'_> {
    let (preferences, session) = Snapshot::split(session);
    let mut parts = SessionParts {
        preferences,
        locale: 0,
        mac: false,
        history: None,
        bytes: session,
    };
    if let Some([tag, rest @ ..]) = session.strip_prefix(LOCALIZED_SESSION) {
        if tag & 0x3f > 8 {
            return parts;
        }
        parts.bytes = if tag & 0x40 != 0 {
            let Some((played, rest)) = rest.split_first_chunk::<8>() else {
                return parts;
            };
            let Some((since, rest)) = rest.split_first_chunk::<8>() else {
                return parts;
            };
            parts.history = Some((u64::from_le_bytes(*played), u64::from_le_bytes(*since)));
            rest
        } else {
            rest
        };
        parts.locale = tag & 0x3f;
        parts.mac = tag & 0x80 != 0;
    }
    parts
}

pub(super) fn store_session(ctx: &ReducerContext, session: &[u8]) -> Result<(), String> {
    use super::game_native_player;
    let parts = session_parts(session);
    let session: Session = super::peer_call::decode(parts.bytes)?;
    if let Some(snapshot) = parts.preferences {
        snapshot.install(ctx, session.account_id)?;
    }
    crate::auth::set_account_locale(ctx, session.account_id, parts.locale, parts.mac);
    if let Some((played, since)) = parts.history {
        if ctx
            .db
            .game_native_player()
            .account_id()
            .find(session.account_id)
            .is_none()
        {
            super::play_time::inherit(ctx, session.account_id, played, since);
        }
    }
    let sessions = ctx.db.game_session();
    sessions.account_id().delete(session.account_id);
    sessions.insert(session);
    Ok(())
}

#[table(accessor = game_selection_request, outbox(remote::idc_selection_request))]
pub struct SelectionRequest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub account: Vec<u8>,
    pub opcode: u32,
    pub body: Vec<u8>,
    #[default(0u64)]
    pub selection_id: u64,
}

pub(super) fn relay_selection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    world: spacetimedb::Identity,
    account_id: u64,
    opcode: u32,
    body: Vec<u8>,
    selection_id: u64,
) -> Result<(), String> {
    let account = ctx
        .db
        .game_account()
        .id()
        .find(account_id)
        .ok_or("Account no longer exists")?;
    crate::peer::queue(
        ctx.db.game_selection_request(),
        SelectionRequest {
            id: 0,
            database: remote::Identity(world),
            connection: connection_id.to_u128(),
            account: blob(&account),
            opcode,
            body,
            selection_id,
        },
    )?;
    Ok(())
}

// A refused request rolls back on the World Shard; its error carries the refusal packets.
#[reducer(on_result(game_selection_request))]
pub fn selection_answered(
    ctx: &ReducerContext,
    request: SelectionRequest,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    let connection_id = ConnectionId::from_u128(request.connection);
    let Err(error) = result else {
        return Ok(());
    };
    // IDC retries Transport Loss; this callback carries the receiver's durable outcome.
    if matches!(
        request.opcode,
        CMSG_CHAR_CREATE_OPCODE | CMSG_CHAR_RENAME_OPCODE
    ) {
        super::character_names::refused(ctx, request.selection_id, request.database.0);
    }
    super::realm_auction::finish_deletion(ctx, request.selection_id, request.database.0);
    if request.selection_id != 0 {
        if request.opcode == CMSG_CHAR_ENUM_OPCODE || super::rollback::replies_in(&error).is_none()
        {
            fail_selection(ctx, request.selection_id);
            return Ok(());
        }
        ctx.db
            .game_pending_selection()
            .id()
            .delete(request.selection_id);
    }
    let Some(packets) = super::rollback::replies_in(&error) else {
        spacetimedb::log::warn!("World Shard refused a selection request: {error}");
        if at_selection(ctx, connection_id).is_some() {
            super::disconnect(ctx, connection_id);
        }
        return Ok(());
    };
    if at_selection(ctx, connection_id).is_none() {
        return Ok(());
    }
    for (opcode, body) in packets {
        super::send_raw(ctx, connection_id, opcode, body, false);
    }
    Ok(())
}

#[table(accessor = game_world_entry, outbox(remote::idc_world_entry))]
pub struct WorldEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub server_seed: u32,
    pub account: Vec<u8>,
    pub session: Vec<u8>,
    pub client_seed: u32,
    pub client_proof: Vec<u8>,
    pub character_guid: u64,
}

pub(super) fn enter_world(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    body: &[u8],
) -> Result<(), Rollback> {
    let NativeWorldState::CharacterSelection { account_id } = connection.state else {
        return Err("character login requires character selection".into());
    };
    if ctx
        .db
        .game_pending_selection()
        .connection_id()
        .find(connection.connection_id)
        .is_some()
    {
        return Err(Rollback::silent("Character selection request is pending"));
    }
    let character_guid = super::world::login_guid(body)?;
    let Some(world) = directory::character_world(ctx, account_id, character_guid) else {
        return Err(Rollback::reply(
            lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage::SMSG_CHARACTER_LOGIN_FAILED(
                lyracore_protocol::codec::build_character_login_failed()),
            "Character directory has no Character for this Account"));
    };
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
    crate::peer::queue(
        ctx.db.game_world_entry(),
        WorldEntry {
            id: 0,
            database: remote::Identity(world),
            connection: connection.connection_id.to_u128(),
            server_seed: connection.server_seed,
            account: blob(&account),
            session: session_blob(ctx, &session),
            client_seed: cipher.client_seed,
            client_proof: cipher.client_proof,
            character_guid,
        },
    )
    .map_err(String::from)?;
    record_pending(
        ctx,
        connection.connection_id,
        CMSG_PLAYER_LOGIN_OPCODE,
        vec![world],
        SELECTION_MICROS,
    );
    Ok(())
}

/// Whether `pending` is the unexpired Character login that waits on `world`.
fn entering(pending: &PendingSelection, world: Identity, now: Timestamp) -> bool {
    pending.request_opcode == CMSG_PLAYER_LOGIN_OPCODE
        && pending.remaining == [world]
        && matches!(pending.scheduled_at, ScheduleAt::Time(due) if due > now)
}

const RENAME_REQUIRED: &str = "Character name requires a rename";

#[reducer(on_result(game_world_entry))]
pub fn world_entry_answered(
    ctx: &ReducerContext,
    entry: WorldEntry,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    let connection_id = ConnectionId::from_u128(entry.connection);
    // An IDC error rolls back the World Shard transaction. Commit the rename
    // separately, even when the requesting connection has already gone away.
    if result.as_ref().is_err_and(|error| error == RENAME_REQUIRED) {
        let request = SelectionRequest {
            id: 0,
            database: entry.database,
            connection: entry.connection,
            account: entry.account,
            opcode: CMSG_PLAYER_LOGIN_OPCODE,
            body: entry.character_guid.to_le_bytes().to_vec(),
            selection_id: 0,
        };
        if let Err(error) = crate::peer::queue(ctx.db.game_selection_request(), request) {
            spacetimedb::log::error!("Cannot record Character rename requirement: {error}");
        }
    }
    let Some(connection) = at_selection(ctx, connection_id) else {
        return Ok(());
    };
    let NativeWorldState::CharacterSelection { account_id } = connection.state else {
        return Ok(());
    };
    if !ctx
        .db
        .game_pending_selection()
        .connection_id()
        .find(connection_id)
        .is_some_and(|pending| entering(&pending, entry.database.0, ctx.timestamp))
    {
        return Ok(());
    }
    if let Err(error) = result {
        cancel_selection(ctx, connection_id);
        spacetimedb::log::debug!("World Shard refused world entry: {error}");
        let _ = super::send(
            ctx,
            connection_id,
            lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage::SMSG_CHARACTER_LOGIN_FAILED(
                lyracore_protocol::codec::build_character_login_failed(),
            ),
            false,
        );
        return Ok(());
    }
    let aways = ctx.db.game_native_away();
    if let Some(previous) = aways.account_id().find(account_id) {
        // On the same World Shard, world entry itself replaces the earlier World Session.
        if let Some(world) = previous
            .world
            .or_else(|| world_shard(ctx))
            .filter(|world| *world != entry.database.0)
        {
            super::replacement::end_away(ctx, world, &previous);
        }
        super::chat::end_whispers(ctx, previous.character_guid);
        crate::meeting_stone::remove_solo_seeker(ctx, previous.character_guid);
    }
    crate::meeting_stone::remove_solo_seeker(ctx, entry.character_guid);
    super::chat::begin_whispers(
        ctx,
        entry.character_guid,
        crate::auth::gm_level(ctx, account_id),
    );
    aways.account_id().delete(account_id);
    aways.insert(NativeAway {
        account_id,
        connection_id,
        world: Some(entry.database.0),
        character_guid: entry.character_guid,
        arrival: directory::revision(ctx),
    });
    super::replacement::arm_revocation_check(ctx);
    super::handoff::write_marker(ctx, connection_id, entry.database.0);
    Ok(())
}

#[table(accessor = game_account_update, outbox(remote::idc_account_update))]
pub struct AccountUpdate {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub account: Vec<u8>,
    pub session: Vec<u8>,
}

/// Sends Account and Session changes to each World Shard that holds a World Session of the
/// Account, including one whose end this Realm Shard still owes.
pub(crate) fn account_changed(ctx: &ReducerContext, account_id: u64) {
    let mut worlds = super::replacement::owed_worlds(ctx, account_id);
    worlds.extend(
        ctx.db
            .game_native_away()
            .account_id()
            .find(account_id)
            .and_then(|away| away.world.or_else(|| world_shard(ctx))),
    );
    worlds.sort();
    worlds.dedup();
    if worlds.is_empty() {
        return;
    }
    let (Some(account), Some(session)) = (
        ctx.db.game_account().id().find(account_id),
        ctx.db.game_session().account_id().find(account_id),
    ) else {
        return;
    };
    for world in worlds {
        let update = AccountUpdate {
            id: 0,
            database: remote::Identity(world),
            account: blob(&account),
            // Authentication changes must not overwrite in-flight World preferences.
            session: localized_session(ctx, &session),
        };
        if let Err(oversized) = crate::peer::queue(ctx.db.game_account_update(), update) {
            spacetimedb::log::error!("Account {account_id} is not updated on {world}: {oversized}");
        }
    }
}

#[reducer]
pub fn idc_selection_request(
    ctx: &ReducerContext,
    connection: u128,
    account: Vec<u8>,
    opcode: u32,
    body: Vec<u8>,
    selection_id: u64,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    if opcode == lyracore_protocol::codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE {
        let account: Account = super::peer_call::decode(&account)?;
        return super::preferences::apply_late(ctx, account.id, &body);
    }
    if opcode == CMSG_PLAYER_LOGIN_OPCODE {
        // The refused login is only a request to recheck the stored name.
        // Never install the older Account snapshot from that request.
        let account: Account = bsatn::from_slice(&account).map_err(|error| error.to_string())?;
        let guid = super::world::login_guid(&body)?;
        if let Some(character) = crate::helpers::character_by_guid(ctx, guid) {
            if character.account_id == account.id
                && super::name_policy::requires_rename(ctx, &character, account.gm_level)
            {
                super::name_policy::mark_for_rename(ctx, character);
            }
        }
        return Ok(());
    }
    let account = store_account(ctx, &account)?;
    let listed = || -> Vec<u64> {
        ctx.db
            .game_character()
            .by_account()
            .filter(account.id)
            .map(|character| character.guid)
            .collect()
    };
    let before = listed();
    let reply = super::selection_reply(ctx, account.id, opcode, &body)
        .map_err(Rollback::into_reducer_error)?;
    if let Some(message) = reply {
        let packet =
            lyracore_protocol::world::encode(&message).map_err(|error| error.to_string())?;
        let revision = directory::revision(ctx);
        // Send the new profile with the reply so the Realm swaps reservations
        // and publishes the spelling in the same transaction as the answer.
        let directory_changes = if let Some(guid) = super::renamed_guid(&message) {
            let character = crate::helpers::character_by_guid(ctx, guid)
                .ok_or("renamed Character disappeared")?;
            blob(&directory::CharacterProfile {
                guid,
                account_id: account.id,
                world: ctx.database_identity(),
                revision,
                name: character.name,
                race: character.race,
                class: character.class,
                gender: character.gender,
                deleted: false,
            })
        } else if opcode == CMSG_CHAR_RENAME_OPCODE {
            Vec::new()
        } else {
            blob(&selection_directory_changes(
                opcode,
                &before,
                &listed(),
                |guid| crate::transfer::is_in_transit(ctx, guid),
            ))
        };
        crate::peer::queue(
            ctx.db.game_selection_result(),
            SelectionResult {
                id: 0,
                database: remote::Identity(ctx.sender()),
                connection,
                opcode: packet.opcode,
                body: packet.body,
                selection_id,
                account_id: account.id,
                directory_changes,
                revision,
            },
        )?;
    }
    Ok(())
}

fn selection_directory_changes(
    opcode: u32,
    before: &[u64],
    after: &[u64],
    in_transit: impl Fn(u64) -> bool,
) -> Vec<(u64, bool)> {
    let deleted = before
        .iter()
        .filter(|guid| !after.contains(guid))
        .map(|&guid| (guid, false));
    let present = after
        .iter()
        .filter(|guid| opcode != CMSG_CHAR_CREATE_OPCODE || !before.contains(guid))
        .map(|&guid| (guid, true));
    deleted
        .chain(present)
        .filter(|&(guid, _)| !in_transit(guid))
        .collect()
}

#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn idc_world_entry(
    ctx: &ReducerContext,
    connection: u128,
    server_seed: u32,
    account: Vec<u8>,
    session: Vec<u8>,
    client_seed: u32,
    client_proof: Vec<u8>,
    character_guid: u64,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let account = store_account(ctx, &account)?;
    store_session(ctx, &session)?;
    let character = crate::helpers::character_by_guid(ctx, character_guid)
        .ok_or("Character no longer exists")?;
    if character.account_id != account.id || account.banned {
        return Err("Account cannot log in this Character".into());
    }
    if !directory::owns_map(ctx, character.map_id) {
        return Err("World Shard does not own the Character map".into());
    }
    if character.rename_required {
        return Err("Character is locked for rename".into());
    }
    if super::name_policy::requires_rename(ctx, &character, account.gm_level) {
        return Err(RENAME_REQUIRED.into());
    }
    super::handoff::expect(
        ctx,
        NativeHandoff {
            connection_id: ConnectionId::from_u128(connection),
            server_seed,
            account_id: account.id,
            client_seed,
            client_proof,
            character_guid: Some(character_guid),
            world_port: false,
            teleport_counter: 0,
            transfer_id: 0,
            transfer_source: None,
        },
        CMSG_PLAYER_LOGIN_OPCODE,
    );
    Ok(())
}

#[reducer]
pub fn idc_account_update(
    ctx: &ReducerContext,
    account: Vec<u8>,
    session: Vec<u8>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    store_account(ctx, &account)?;
    store_session(ctx, &session)
}

#[table(accessor = game_selection_result, outbox(remote::idc_selection_result))]
pub struct SelectionResult {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub opcode: u16,
    pub body: Vec<u8>,
    pub selection_id: u64,
    pub account_id: u64,
    pub directory_changes: Vec<u8>,
    pub revision: u64,
}

#[table(accessor = game_return_to_selection, outbox(remote::idc_return_to_selection))]
pub struct ReturnToSelection {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub server_seed: u32,
    pub account_id: u64,
    pub client_seed: u32,
    pub client_proof: Vec<u8>,
}

#[table(accessor = game_native_return_pending, name = "volatile_game_native_return_pending")]
pub struct NativeReturnPending {
    #[primary_key]
    pub connection_id: ConnectionId,
}

pub(super) fn returning(ctx: &ReducerContext, connection_id: ConnectionId) -> bool {
    ctx.db
        .game_native_return_pending()
        .connection_id()
        .find(connection_id)
        .is_some()
}

pub(super) fn clear_return(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_return_pending()
        .connection_id()
        .delete(connection_id);
}

/// Hands a logged-out World Session back to the Realm Shard.
pub(super) fn return_to_selection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    server_seed: u32,
    account_id: u64,
) -> Result<(), String> {
    let Some(realm) = realm_shard(ctx) else {
        return Ok(());
    };
    ctx.db
        .game_native_return_pending()
        .insert(NativeReturnPending { connection_id });
    if preference_sync::pending(ctx, connection_id) {
        return Ok(());
    }
    queue_return(ctx, connection_id, server_seed, account_id, realm)
}

pub(super) fn resume_return(ctx: &ReducerContext, connection_id: ConnectionId, account_id: u64) {
    let Some(connection) = at_selection(ctx, connection_id) else {
        return;
    };
    if let Some(realm) = realm_shard(ctx) {
        if queue_return(
            ctx,
            connection_id,
            connection.server_seed,
            account_id,
            realm,
        )
        .is_ok()
        {
            return;
        }
    }
    report_closed(ctx, connection_id, account_id);
    super::disconnect(ctx, connection_id);
}

fn queue_return(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    server_seed: u32,
    account_id: u64,
    realm: Identity,
) -> Result<(), String> {
    let cipher = ctx
        .db
        .game_native_cipher()
        .connection_id()
        .find(connection_id)
        .ok_or("world proof is missing")?;
    crate::peer::queue(
        ctx.db.game_return_to_selection(),
        ReturnToSelection {
            id: 0,
            database: remote::Identity(realm),
            connection: connection_id.to_u128(),
            server_seed,
            account_id,
            client_seed: cipher.client_seed,
            client_proof: cipher.client_proof,
        },
    )?;
    Ok(())
}

#[reducer(on_result(game_return_to_selection))]
pub fn return_answered(
    ctx: &ReducerContext,
    call: ReturnToSelection,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    let connection_id = ConnectionId::from_u128(call.connection);
    if at_selection(ctx, connection_id).is_none() {
        return Ok(());
    }
    match result {
        Ok(()) => super::handoff::write_marker(ctx, connection_id, call.database.0),
        Err(error) => {
            spacetimedb::log::debug!("Realm Shard refused the return to selection: {error}");
            super::disconnect(ctx, connection_id);
        }
    }
    Ok(())
}

#[table(accessor = game_world_session_closed, outbox(remote::idc_world_session_closed))]
pub struct WorldSessionClosed {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub account_id: u64,
}

/// Tells the Realm Shard that a World Session it handed here ended in the world. A World Session
/// this Shard handed on lives on elsewhere, so its close here is not reported.
pub(super) fn closing(ctx: &ReducerContext, connection_id: ConnectionId) {
    let Some(connection) = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .filter(|_| !super::handoff::handed_off(ctx, connection_id))
    else {
        return;
    };
    if preference_sync::defer_close(ctx, connection_id) {
        return;
    }
    if let NativeWorldState::InWorld(NativeActive { account_id, .. }) = connection.state {
        report_closed(ctx, connection_id, account_id);
    }
}

/// Tells the Realm Shard that a World Session it handed to this World Shard has ended.
pub(super) fn report_closed(ctx: &ReducerContext, connection_id: ConnectionId, account_id: u64) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    crate::peer::queue(
        ctx.db.game_world_session_closed(),
        WorldSessionClosed {
            id: 0,
            database: remote::Identity(realm),
            connection: connection_id.to_u128(),
            account_id,
        },
    )
    .expect("a World Session close has fixed-size fields");
}

#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn idc_selection_result(
    ctx: &ReducerContext,
    connection: u128,
    opcode: u16,
    body: Vec<u8>,
    selection_id: u64,
    account_id: u64,
    directory_changes: Vec<u8>,
    revision: u64,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    if opcode == SMSG_CHAR_RENAME_OPCODE {
        if !directory_changes.is_empty() {
            let profile: directory::CharacterProfile =
                super::peer_call::decode(&directory_changes)?;
            if profile.account_id != account_id || profile.deleted || profile.revision != revision {
                return Err("invalid rename profile".into());
            }
            directory::apply_profiles(ctx, directory::ProfileReport::changes(vec![profile]))?;
        }
        // A refusal or a superseded profile still settles its reservation,
        // even if the waiting connection has already gone away.
        super::character_names::refused(ctx, selection_id, ctx.sender());
    } else {
        directory::apply(ctx, account_id, &directory_changes, revision)?;
    }
    if opcode == SMSG_CHAR_CREATE_OPCODE && body == [0x2e] {
        super::character_names::created(ctx, selection_id, account_id, &directory_changes)?;
    }
    if opcode == SMSG_CHAR_CREATE_OPCODE && body.len() == 1 && body[0] != 0x2e {
        super::character_names::refused(ctx, selection_id, ctx.sender());
    }
    super::realm_auction::finish_deletion(ctx, selection_id, ctx.sender());
    let connection_id = ConnectionId::from_u128(connection);
    if selection_id != 0 {
        selection_answer(ctx, selection_id, connection_id, opcode, body)?;
    } else if at_selection(ctx, connection_id).is_some() {
        super::send_raw(ctx, connection_id, opcode, body, false);
    }
    Ok(())
}

#[reducer]
pub fn idc_return_to_selection(
    ctx: &ReducerContext,
    connection: u128,
    server_seed: u32,
    account_id: u64,
    client_seed: u32,
    client_proof: Vec<u8>,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let connection_id = ConnectionId::from_u128(connection);
    let away = ctx
        .db
        .game_native_away()
        .account_id()
        .find(account_id)
        .ok_or("Account has no away World Session")?;
    if away.connection_id != connection_id
        || away.world.or_else(|| world_shard(ctx)) != Some(ctx.sender())
    {
        return Err("World Session belongs to another World Shard".into());
    }
    super::preferences::remember_logout(ctx, connection_id, away.character_guid);
    super::chat::end_whispers(ctx, away.character_guid);
    super::battleground::route::away_ended(ctx, away.character_guid, away.world);
    crate::meeting_stone::remove_solo_seeker(ctx, away.character_guid);
    ctx.db.game_native_away().account_id().delete(account_id);
    super::handoff::expect(
        ctx,
        NativeHandoff {
            connection_id,
            server_seed,
            account_id,
            client_seed,
            client_proof,
            character_guid: None,
            world_port: false,
            teleport_counter: 0,
            transfer_id: 0,
            transfer_source: None,
        },
        CMSG_LOGOUT_REQUEST_OPCODE,
    );
    Ok(())
}

#[reducer]
pub fn idc_world_session_closed(
    ctx: &ReducerContext,
    connection: u128,
    account_id: u64,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    super::replacement::closed(ctx, connection, account_id, ctx.sender());
    Ok(())
}

/// Drops the away record of `connection` on `world`; with `arrival`, only the record of that
/// arrival.
pub(super) fn drop_away(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
    world: Identity,
    arrival: Option<u64>,
) {
    let aways = ctx.db.game_native_away();
    if let Some(away) = aways.account_id().find(account_id).filter(|away| {
        away.connection_id == ConnectionId::from_u128(connection)
            && away.world.or_else(|| world_shard(ctx)) == Some(world)
            && arrival.is_none_or(|arrival| arrival == away.arrival)
    }) {
        super::play_time::leave(ctx, account_id);
        super::chat::end_whispers(ctx, away.character_guid);
        super::battleground::route::away_ended(ctx, away.character_guid, away.world);
        crate::meeting_stone::remove_solo_seeker(ctx, away.character_guid);
        aways.account_id().delete(account_id);
        super::session_population::changed(ctx);
        super::realm_guild::away_ended(ctx, &away);
        super::realm_communication::away_ended(ctx, away.character_guid);
    }
}

/// Records on this Realm Shard that `world` holds the World Session `connection` of a Character,
/// as a new arrival there.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_native_away(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
    world: Identity,
    character_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let aways = ctx.db.game_native_away();
    aways.account_id().delete(account_id);
    aways.insert(NativeAway {
        account_id,
        connection_id: ConnectionId::from_u128(connection),
        world: Some(world),
        character_guid,
        arrival: directory::revision(ctx),
    });
    super::replacement::arm_revocation_check(ctx);
    Ok(())
}

/// Drops the away World Session of `connection`, as the close report of its World Shard does.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_native_drop_away(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let world = ctx
        .db
        .game_native_away()
        .account_id()
        .find(account_id)
        .filter(|away| away.connection_id == ConnectionId::from_u128(connection))
        .and_then(|away| away.world.or_else(|| crate::peer::world_shard(ctx)))
        .ok_or("the Account has no away World Session for this connection")?;
    drop_away(ctx, account_id, connection, world, None);
    Ok(())
}

/// A request of a connection that waits on another Shard: a Character selection request, a
/// Character login, or a Handoff that waits for its connection.
#[table(
    accessor = game_pending_selection,
    name = "volatile_game_pending_selection",
    scheduled(expire_pending_selection),
)]
pub struct PendingSelection {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[unique]
    pub connection_id: ConnectionId,
    pub scheduled_at: ScheduleAt,
    pub request_opcode: u32,
    pub remaining: Vec<Identity>,
    pub bodies: Vec<Vec<u8>>,
    /// The World Shard of each entry in `bodies`.
    pub answered: Vec<Identity>,
}
crate::virtual_clock_exempt!(game_pending_selection);

const SELECTION_MICROS: i64 = 10_000_000;

/// Records the connection's pending request, replacing an earlier one; it expires after `micros`.
pub(super) fn record_pending(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    request_opcode: u32,
    remaining: Vec<Identity>,
    micros: i64,
) -> PendingSelection {
    cancel_selection(ctx, connection_id);
    ctx.db.game_pending_selection().insert(PendingSelection {
        id: 0,
        connection_id,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(micros)).into(),
        request_opcode,
        remaining,
        bodies: Vec::new(),
        answered: Vec::new(),
    })
}

pub(super) fn cancel_selection(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_pending_selection()
        .connection_id()
        .delete(connection_id);
}

fn fail_selection(ctx: &ReducerContext, id: u64) {
    if let Some(pending) = ctx.db.game_pending_selection().id().find(id) {
        cancel_selection(ctx, pending.connection_id);
        if at_selection(ctx, pending.connection_id).is_some() {
            super::disconnect(ctx, pending.connection_id);
        }
    }
}

#[reducer]
pub fn expire_pending_selection(
    ctx: &ReducerContext,
    pending: PendingSelection,
) -> Result<(), String> {
    if !crate::helpers::called_by_host(ctx) {
        return Err("scheduler only".into());
    }
    if ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(pending.connection_id)
        .is_none()
    {
        super::handoff::abandon(ctx, pending.connection_id);
    }
    fail_selection(ctx, pending.id);
    Ok(())
}

pub(super) fn route_selection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account_id: u64,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), Rollback> {
    use lyracore_protocol::codec;
    use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
    use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;

    if ctx
        .db
        .game_pending_selection()
        .connection_id()
        .find(connection_id)
        .is_some()
    {
        return Err(Rollback::silent("Character selection request is pending"));
    }
    let message =
        lyracore_protocol::world::decode(opcode, &body).map_err(|error| error.to_string())?;
    let deleting = match &message {
        ClientOpcodeMessage::CMSG_CHAR_DELETE(request) => Some(request.guid.guid()),
        _ => None,
    };
    let creating = match &message {
        ClientOpcodeMessage::CMSG_CHAR_CREATE(request) => Some((
            super::character::validate_creation(ctx, account_id, request)?.0,
            request.race.as_int(),
        )),
        _ => None,
    };
    let world = match message {
        ClientOpcodeMessage::CMSG_CHAR_ENUM => {
            let mut worlds: Vec<Identity> = ctx
                .db
                .game_character_directory()
                .by_account()
                .filter(account_id)
                .map(|entry| entry.world)
                .collect();
            if worlds.is_empty() && ctx.db.game_map_owner().iter().next().is_none() {
                worlds.extend(world_shard(ctx));
            }
            worlds.sort();
            worlds.dedup();
            if worlds.is_empty() {
                super::send_raw(ctx, connection_id, SMSG_CHAR_ENUM_OPCODE, vec![0], false);
                return Ok(());
            }
            let pending =
                record_pending(ctx, connection_id, opcode, worlds.clone(), SELECTION_MICROS);
            for world in worlds {
                relay_selection(
                    ctx,
                    connection_id,
                    world,
                    account_id,
                    opcode,
                    body.clone(),
                    pending.id,
                )?;
            }
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_CHAR_CREATE(request) => {
            directory::create_world(ctx, request.race.as_int(), request.class.as_int()).ok_or_else(
                || {
                    Rollback::reply(
                        ServerOpcodeMessage::SMSG_CHAR_CREATE(codec::build_char_create_response(
                            codec::CharCreateOutcome::Failed,
                        )),
                        "start map has no World Shard",
                    )
                },
            )?
        }
        ClientOpcodeMessage::CMSG_CHAR_RENAME(request) => {
            let guid = request.character.guid();
            let refusal = |reason| {
                Rollback::reply(
                    ServerOpcodeMessage::SMSG_CHAR_RENAME(Box::new(
                        codec::build_char_rename_response(guid, Err(reason)),
                    )),
                    "Character rename refused",
                )
            };
            let name = super::character::validate_rename(ctx, account_id, &request.new_name)
                .map_err(refusal)?;
            let world = ctx
                .db
                .game_character_directory()
                .guid()
                .find(guid)
                .filter(|entry| entry.account_id == account_id)
                .ok_or_else(|| refusal(codec::CharCreateOutcome::Failed))?
                .world;
            let pending = record_pending(ctx, connection_id, opcode, vec![world], SELECTION_MICROS);
            super::character_names::reserve_rename(ctx, &name, account_id, world, pending.id, guid)
                .map_err(|error| refusal(super::character::create_outcome(&error)))?;
            return Ok(relay_selection(
                ctx,
                connection_id,
                world,
                account_id,
                opcode,
                body,
                pending.id,
            )?);
        }
        ClientOpcodeMessage::CMSG_CHAR_DELETE(request) => {
            let Some(world) = directory::character_world(ctx, account_id, request.guid.guid())
            else {
                return Ok(());
            };
            world
        }
        _ => return Ok(()),
    };
    let pending = record_pending(ctx, connection_id, opcode, vec![world], SELECTION_MICROS);
    if let Some(guid) = deleting {
        super::realm_auction::begin_deletion(ctx, guid, pending.id, world)?;
    }
    if let Some((name, race)) = creating {
        super::character_names::reserve(ctx, &name, account_id, world, pending.id, race).map_err(
            |refusal| {
                Rollback::reply(
                    ServerOpcodeMessage::SMSG_CHAR_CREATE(codec::build_char_create_response(
                        super::character::create_outcome(&refusal),
                    )),
                    refusal,
                )
            },
        )?;
    }
    Ok(relay_selection(
        ctx,
        connection_id,
        world,
        account_id,
        opcode,
        body,
        pending.id,
    )?)
}

fn selection_answer(
    ctx: &ReducerContext,
    id: u64,
    connection_id: ConnectionId,
    opcode: u16,
    body: Vec<u8>,
) -> Result<(), String> {
    let Some(mut pending) = ctx.db.game_pending_selection().id().find(id) else {
        return Ok(());
    };
    if pending.connection_id != connection_id {
        return Err("Character selection connection does not match".into());
    }
    let Some(index) = pending
        .remaining
        .iter()
        .position(|world| *world == ctx.sender())
    else {
        return Err("unexpected World Shard selection reply".into());
    };
    if pending.request_opcode != CMSG_CHAR_ENUM_OPCODE {
        let expected = match pending.request_opcode {
            CMSG_CHAR_CREATE_OPCODE => SMSG_CHAR_CREATE_OPCODE,
            CMSG_CHAR_DELETE_OPCODE => SMSG_CHAR_DELETE_OPCODE,
            CMSG_CHAR_RENAME_OPCODE => SMSG_CHAR_RENAME_OPCODE,
            _ => 0,
        };
        if opcode != expected {
            fail_selection(ctx, id);
            return Ok(());
        }
        cancel_selection(ctx, connection_id);
        if at_selection(ctx, connection_id).is_some() {
            super::send_raw(ctx, connection_id, opcode, body, false);
        }
        return Ok(());
    }
    if opcode != SMSG_CHAR_ENUM_OPCODE || body.is_empty() {
        fail_selection(ctx, id);
        return Ok(());
    }
    pending.remaining.remove(index);
    pending.bodies.push(body);
    pending.answered.push(ctx.sender());
    if pending.remaining.is_empty() {
        // Merge in World Shard order, so the client lists the Characters in the same order each time.
        let mut answers: Vec<_> = pending.answered.iter().zip(&pending.bodies).collect();
        answers.sort_by_key(|(world, _)| **world);
        let bodies: Vec<Vec<u8>> = answers.into_iter().map(|(_, body)| body.clone()).collect();
        match merge_enumerations(&bodies) {
            Ok(body) => {
                cancel_selection(ctx, connection_id);
                if at_selection(ctx, connection_id).is_some() {
                    super::send_raw(ctx, connection_id, SMSG_CHAR_ENUM_OPCODE, body, false);
                }
            }
            Err(_) => fail_selection(ctx, id),
        }
    } else {
        ctx.db.game_pending_selection().id().update(pending);
    }
    Ok(())
}

fn merge_enumerations(bodies: &[Vec<u8>]) -> Result<Vec<u8>, &'static str> {
    let mut merged = vec![0u8];
    for body in bodies {
        let (&count, entries) = body.split_first().ok_or("missing Character count")?;
        merged[0] = merged[0]
            .checked_add(count)
            .ok_or("Character count overflow")?;
        if usize::from(merged[0]) > crate::character::CHARACTERS_PER_ACCOUNT
            || (count == 0) != entries.is_empty()
        {
            return Err("invalid Character list");
        }
        merged.extend_from_slice(entries);
    }
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_character_list_has_one_count_and_preserves_entries() {
        assert_eq!(
            merge_enumerations(&[vec![1, 11, 12], vec![0], vec![2, 21, 22, 23]]),
            Ok(vec![3, 11, 12, 21, 22, 23])
        );
        assert_eq!(merge_enumerations(&[]), Ok(vec![0]));
    }

    #[test]
    fn malformed_or_oversized_lists_fail_instead_of_wrapping_the_count() {
        for bodies in [
            vec![vec![]],
            vec![vec![0, 1]],
            vec![vec![1]],
            vec![vec![10, 1], vec![1, 2]],
            vec![vec![255, 1], vec![1, 2]],
        ] {
            assert!(merge_enumerations(&bodies).is_err());
        }
    }

    #[test]
    fn a_character_list_leaves_a_character_in_transit_out_of_its_directory_changes() {
        assert_eq!(
            selection_directory_changes(CMSG_CHAR_ENUM_OPCODE, &[1, 2], &[1, 2], |guid| guid == 1),
            vec![(2, true)]
        );
    }

    fn login(world: Identity, due: i64) -> PendingSelection {
        PendingSelection {
            id: 1,
            connection_id: ConnectionId::from_u128(7),
            scheduled_at: ScheduleAt::Time(Timestamp::from_micros_since_unix_epoch(due)),
            request_opcode: CMSG_PLAYER_LOGIN_OPCODE,
            remaining: vec![world],
            bodies: Vec::new(),
            answered: Vec::new(),
        }
    }

    #[test]
    fn session_preferences_preserve_the_inner_transfer_payload() {
        let bytes = [17, 23, 29];
        assert_eq!(session_parts(&bytes).bytes, &bytes);
        for (tag, locale, mac) in [(2, 2, false), (128, 0, true), (131, 3, true)] {
            let wrapped = [LOCALIZED_SESSION, &[tag], &bytes].concat();
            let parts = session_parts(&wrapped);
            assert_eq!(
                (parts.locale, parts.mac, parts.bytes),
                (locale, mac, &bytes[..])
            );
        }
    }

    #[test]
    fn a_world_entry_answer_counts_only_within_its_login_window() {
        let world = Identity::from_byte_array([1; 32]);
        let other = Identity::from_byte_array([2; 32]);
        let now = Timestamp::from_micros_since_unix_epoch(100);
        assert!(entering(&login(world, 101), world, now));
        assert!(!entering(&login(world, 100), world, now));
        assert!(!entering(&login(other, 101), world, now));
        let enumeration = PendingSelection {
            request_opcode: CMSG_CHAR_ENUM_OPCODE,
            ..login(world, 101)
        };
        assert!(!entering(&enumeration, world, now));
    }

    #[test]
    fn a_character_delete_reports_the_deleted_character_absent() {
        assert_eq!(
            selection_directory_changes(CMSG_CHAR_DELETE_OPCODE, &[1, 2], &[2], |_| false),
            vec![(1, false), (2, true)]
        );
    }
}

crate::outside_table_catalog!(
    game_native_away,
    game_selection_request,
    game_world_entry,
    game_account_update,
    game_selection_result,
    game_return_to_selection,
    game_native_return_pending,
    game_world_session_closed,
    game_pending_selection
);

#[test]
fn session_handoffs_preserve_locale_and_accept_legacy_english_rows() {
    let legacy = [17u8; 64];
    let parts = session_parts(&legacy);
    assert_eq!((parts.locale, parts.bytes), (0, legacy.as_slice()));
    let tagged = [LOCALIZED_SESSION, &[3], legacy.as_slice()].concat();
    let parts = session_parts(&tagged);
    assert_eq!((parts.locale, parts.bytes), (3, legacy.as_slice()));
}
