use lyracore_protocol::codec;

pub(crate) mod addon;
pub(crate) mod admission;
pub(crate) mod auction;
pub(crate) mod aura;
pub(crate) use aura::{
    sweep_delete_game_native_channel_reset, sweep_transfer_game_native_channel_reset,
};
pub(crate) mod battleground;
pub(crate) mod book;
pub(crate) use book::{sweep_delete_game_skill_slots, sweep_transfer_game_skill_slots};
mod cast;
pub(crate) mod channel;
mod character;
pub(crate) mod character_names;
pub(crate) mod charm;
pub(crate) mod chat;
mod chat_flood;
pub(crate) mod combat;
pub(crate) mod creature;
pub(crate) mod death;
#[cfg(feature = "conformance_test_fixture")]
pub(crate) mod debug;
pub(crate) mod directory;
pub(crate) mod duel;
pub(crate) mod economy;
pub(crate) mod environment;
mod equipment_display;
pub(crate) mod fact_report;
mod goname;
pub(crate) mod gossip;
pub(crate) mod guild;
mod handoff;
pub(crate) mod health;
pub(crate) mod instance;
pub(crate) mod instance_allocation;
mod instance_reset;
pub(crate) mod instance_shard;
pub(crate) mod inventory;
pub(crate) mod locale;
pub(crate) mod logon;
pub(crate) mod logout;
pub(crate) mod loot;
pub(crate) mod mail;
pub(crate) mod meeting_stone;
pub(crate) mod member_stats;
pub(crate) mod motion_permit;
pub(crate) mod movement_orders;
mod name_policy;
pub(crate) mod session_population;
mod spline;
pub(crate) use name_policy::pet_name_allowed;
pub(crate) mod notices;
pub(crate) mod object;
mod owner;
mod package_actor;
pub(crate) mod package_creation;
pub(crate) mod package_guild;
pub(crate) mod package_relocation;
pub(crate) mod party;
pub(crate) mod peer_call;
pub(crate) mod pet;
pub(crate) mod petition;
pub(crate) mod play_time;
mod preference_sync;
mod preferences;
pub(crate) mod progression;
pub(crate) mod pvp;
pub(crate) mod query;
pub(crate) mod quest;
pub(crate) mod realm_auction;
mod realm_communication;
pub(crate) mod realm_events;
pub(crate) use realm_communication::announce_redemption;
pub(crate) mod realm_guild;
pub(crate) mod realm_honor;
pub(crate) mod realm_mail;
pub(crate) mod realm_party;
pub(crate) mod realm_petition;
pub(crate) mod realm_report;
pub(crate) mod realm_shard;
mod recipient;
pub(crate) use recipient::hold_recipients;
use crate::ladder;
use recipient::recipient;
pub(crate) mod replacement;
pub(crate) mod reputation;
mod rollback;
pub(crate) mod save;
mod social;
pub(crate) mod spell;
mod stable;
pub(crate) mod summon;
pub(crate) mod taxi;
pub(crate) mod teleport;
pub(crate) mod ticket;
pub(crate) mod trade;
mod trainer;
mod transfer;
mod transfer_call;
mod transfer_resolve;
mod transport;
mod unavailable;
mod view;
pub(crate) mod visibility;
mod who;
mod world;
pub(crate) use transport::create as ship_descriptor;
pub(crate) use world::unit_descriptor;

// `module/build.rs` names `character_owned!` and `game_tick_pass!` markers by their top-level module.
pub(crate) use instance_shard::{
    sweep_delete_game_instance_entry, sweep_transfer_game_instance_entry,
};
pub(crate) use logout::{
    sweep_delete_game_disconnected_character, sweep_transfer_game_disconnected_character,
};
pub(crate) use member_stats::{
    sweep_delete_game_native_member_stats, sweep_transfer_game_native_member_stats,
};
pub(crate) use motion_permit::{
    sweep_delete_game_native_motion_permit, sweep_transfer_game_native_motion_permit,
};
pub(crate) use party::{
    sweep_delete_game_group_transfer_roster, sweep_transfer_game_group_transfer_roster,
};
pub(crate) use realm_party::{
    sweep_delete_game_group_join_reset, sweep_transfer_game_group_join_reset,
};
pub(crate) use teleport::expire_near_teleports_pass;
pub(crate) use ticket::review::{
    sweep_delete_game_gm_ticket_cursor, sweep_delete_game_gm_ticket_review,
    sweep_transfer_game_gm_ticket_cursor, sweep_transfer_game_gm_ticket_review,
};
pub(crate) use ticket::{
    sweep_delete_game_gm_ticket, sweep_delete_game_gm_ticket_listener,
    sweep_transfer_game_gm_ticket, sweep_transfer_game_gm_ticket_listener,
};
pub(crate) use transfer::{
    arriving_from as transfer_arriving_from, departed as forget_transfer_departure,
    departures_toward as transfer_departures_toward,
    forget_measurement as forget_transfer_measurement, measure_transfer,
    pending_toward as transfer_pending_toward,
};
#[cfg(feature = "debug_reducers")]
pub(crate) use transfer::{game_native_transfer_moved_retry, game_native_transfer_release_retry};

pub(crate) fn is_world_porting(ctx: &ReducerContext, guid: u64) -> bool {
    recipient(ctx, guid).is_some_and(|player| player.world_porting)
}

/// Whether a guild or Auction payment of this Character still awaits its Realm result.
pub(crate) fn payment_pending(ctx: &ReducerContext, guid: u64) -> bool {
    realm_petition::payment_pending(ctx, guid) || realm_auction::pending(ctx, guid)
}

/// Whether a Realm transaction must settle on this Shard before the Character may leave it.
pub(crate) fn realm_result_pending(ctx: &ReducerContext, guid: u64) -> bool {
    realm_petition::pending(ctx, guid)
        || realm_auction::pending(ctx, guid)
        || realm_honor::pending(ctx, guid)
}

pub(crate) fn has_world_session(ctx: &ReducerContext, guid: u64) -> bool {
    recipient(ctx, guid).is_some()
}

pub(crate) fn is_teleporting(ctx: &ReducerContext, guid: u64) -> bool {
    world_session(ctx, guid).is_some_and(|player| player.teleport.is_some())
}

pub(crate) fn world_session_characters(ctx: &ReducerContext) -> Vec<u64> {
    ctx.db
        .game_native_player()
        .iter()
        .map(|player| player.character_guid)
        .collect()
}

pub(crate) fn end_world_session(ctx: &ReducerContext, guid: u64) {
    if let Some(player) = world_session(ctx, guid) {
        disconnect(ctx, player.connection_id);
    }
}

pub(crate) fn cinematic_active(ctx: &ReducerContext, guid: u64) -> bool {
    let players = ctx.db.game_native_player();
    let viewer = players.character_guid().find_shared(guid);
    viewer.is_some_and(|viewer| viewer.cinematic_active)
}

pub(crate) fn world_session(ctx: &ReducerContext, guid: u64) -> Option<NativePlayer> {
    ctx.db
        .game_native_player()
        .character_guid()
        .find(guid)
        .inspect(NativePlayer::remember_recipient)
}

#[derive(SpacetimeType)]
pub enum NativeAudience {
    Connection(ConnectionId),
    Aoi(NativeAoi),
    Grant(NativeRecipient),
    Revoke(NativeRecipient),
    Clear(ConnectionId),
    Handoff(handoff::NativeHandoffTarget),
}
#[derive(SpacetimeType)]
pub struct NativeAoi {
    pub layer: u8,
    pub entity_guid: u64,
    pub exclude_connection: Option<ConnectionId>,
}

#[derive(SpacetimeType)]
pub struct NativeRecipient {
    pub connection_id: ConnectionId,
    pub layer: u8,
    pub entity_guid: u64,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct NativeActive {
    pub account_id: u64,
    pub character_guid: u64,
}

use lyracore_protocol::messages::vanilla::{
    opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    SMSG_AUTH_CHALLENGE, SMSG_AUTH_RESPONSE, SMSG_PONG,
};
use lyracore_protocol::world::Packet;
use rustc_hash::FxHashSet;
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, SpacetimeType, Table};
use std::cell::RefCell;
use std::rc::Rc;

use crate::outside_writes::Derived;
use crate::{game_account, game_character, game_session, Refusal};
use rollback::{Rollback, Unhandled};
use transfer::game_native_transfer_pending;

#[derive(SpacetimeType, Clone)]
pub enum NativeWorldState {
    AwaitingProof,
    Queued { account_id: u64 },
    CharacterSelection { account_id: u64 },
    InWorld(NativeActive),
}

impl NativeWorldState {
    pub(crate) fn account_id(&self) -> Option<u64> {
        match self {
            NativeWorldState::AwaitingProof => None,
            NativeWorldState::Queued { account_id }
            | NativeWorldState::CharacterSelection { account_id }
            | NativeWorldState::InWorld(NativeActive { account_id, .. }) => Some(*account_id),
        }
    }
}

#[table(accessor = game_native_world_connection, name = "volatile_game_native_world_connection")]
#[derive(Clone)]
pub struct NativeWorldConnection {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub server_seed: u32,
    pub state: NativeWorldState,
    /// Retired: no unavailable notice is rate-limited now, and SpacetimeDB cannot drop a column.
    pub unavailable_notices: u8,
    #[default(None::<chat_flood::ChatFlood>)]
    pub chat_flood: Option<chat_flood::ChatFlood>,
    #[default(0i64)]
    pub who_until_micros: i64,
    #[default(None::<party::BroadcastCooldowns>)]
    pub group_broadcasts: Option<party::BroadcastCooldowns>,
    #[default(None::<addon::AddonLimit>)]
    pub addon_limit: Option<addon::AddonLimit>,
    /// What the world proof covers, recorded when authentication or adoption verifies it.
    #[default(None::<proof::ProvenSession>)]
    pub proven: Option<proof::ProvenSession>,
}

mod proof {
    use spacetimedb::SpacetimeType;

    /// The Account name and Session key a World Session's world proof covers. Only `verify`
    /// creates one.
    #[derive(SpacetimeType, Clone)]
    pub struct ProvenSession {
        username: String,
        session_key: Vec<u8>,
    }

    impl ProvenSession {
        pub(super) fn verify(
            username: &str,
            session_key: &[u8],
            server_seed: u32,
            client_seed: u32,
            client_proof: &[u8],
        ) -> Option<Self> {
            let key = session_key.try_into().ok()?;
            let proof = client_proof.try_into().ok()?;
            lyracore_protocol::world::matches_world_proof(
                username,
                key,
                server_seed,
                client_seed,
                proof,
            )
            .then(|| Self {
                username: username.to_owned(),
                session_key: session_key.to_vec(),
            })
        }
    }

    /// Whether a World Session that recorded `proven` may still act with this Account and
    /// Session. Equal values stand in for hashing the proof again.
    pub(super) fn holds(
        account: &crate::Account,
        session: &crate::auth::Session,
        proven: Option<&ProvenSession>,
    ) -> bool {
        !account.banned
            && session.identity.is_some()
            && session.identity == account.identity
            && proven.is_some_and(|proven| {
                proven.username == account.username && proven.session_key == session.session_key
            })
    }

    #[cfg(test)]
    mod tests {
        use spacetimedb::{Identity, Timestamp};

        use super::{holds, ProvenSession};
        use crate::auth::Session;
        use crate::Account;

        // SHA-1 for CONFORMANCE, client seed 0, server seed 42 and key [0x5a; 40].
        const PROOF: [u8; 20] = [
            0, 219, 190, 39, 108, 63, 12, 6, 223, 186, 9, 97, 43, 173, 114, 133, 133, 42, 164, 178,
        ];

        fn proven() -> ProvenSession {
            ProvenSession::verify("CONFORMANCE", &[0x5a; 40], 42, 0, &PROOF)
                .expect("the worked proof verifies")
        }

        fn account() -> Account {
            Account {
                id: 7,
                username: "CONFORMANCE".into(),
                salt: vec![0; 32],
                verifier: vec![0; 32],
                identity: Some(Identity::from_byte_array([1; 32])),
                banned: false,
                alpha_test_tools: false,
                gm_level: 0,
            }
        }

        fn session() -> Session {
            Session {
                account_id: 7,
                session_key: vec![0x5a; 40],
                identity: Some(Identity::from_byte_array([1; 32])),
                created_at: Timestamp::UNIX_EPOCH,
                expires_at: Timestamp::UNIX_EPOCH,
            }
        }

        #[test]
        fn a_proof_verifies_only_for_its_account_name_and_session_key() {
            assert!(ProvenSession::verify("CONFORMANCE", &[0x5b; 40], 42, 0, &PROOF).is_none());
            assert!(ProvenSession::verify("OTHER", &[0x5a; 40], 42, 0, &PROOF).is_none());
            assert!(ProvenSession::verify("CONFORMANCE", &[0x5a; 39], 42, 0, &PROOF).is_none());
        }

        #[test]
        fn an_expired_session_still_holds_the_proof_it_covers() {
            assert!(holds(&account(), &session(), Some(&proven())));
        }

        #[test]
        fn a_world_session_without_a_recorded_proof_does_not_hold() {
            assert!(!holds(&account(), &session(), None));
        }

        #[test]
        fn a_ban_ends_the_hold() {
            let banned = Account {
                banned: true,
                ..account()
            };
            assert!(!holds(&banned, &session(), Some(&proven())));
        }

        #[test]
        fn a_session_without_an_identity_or_with_another_identity_does_not_hold() {
            let unbound = Session {
                identity: None,
                ..session()
            };
            let other = Session {
                identity: Some(Identity::from_byte_array([2; 32])),
                ..session()
            };
            let unbound_account = Account {
                identity: None,
                ..account()
            };
            assert!(!holds(&account(), &unbound, Some(&proven())));
            assert!(!holds(&unbound_account, &unbound, Some(&proven())));
            assert!(!holds(&account(), &other, Some(&proven())));
        }

        #[test]
        fn another_session_key_or_account_name_does_not_hold() {
            let replaced = Session {
                session_key: vec![0x5b; 40],
                ..session()
            };
            let renamed = Account {
                username: "OTHER".into(),
                ..account()
            };
            assert!(!holds(&account(), &replaced, Some(&proven())));
            assert!(!holds(&renamed, &session(), Some(&proven())));
        }
    }
}

#[table(accessor = game_native_player, name = "volatile_game_native_player",
    index(accessor = by_ack, btree(columns = [ack_due_micros])),
    index(accessor = by_save, btree(columns = [next_save_micros])),
    index(accessor = by_open_loot, btree(columns = [open_loot])),
    index(accessor = by_zone, btree(columns = [zone_id]))
)]
pub struct NativePlayer {
    #[primary_key]
    pub connection_id: ConnectionId,
    #[unique]
    pub character_guid: u64,
    #[unique]
    pub account_id: u64,
    pub open_loot: u64,
    pub gossip_menu: Option<gossip::NativeGossipMenu>,
    pub teleport: Option<teleport::NativeTeleport>,
    pub teleport_counter: u32,
    #[default(0u32)]
    pub zone_id: u32,
    #[default(0u32)]
    pub gossip_root_menu_id: u32,
    #[default(0i64)]
    pub teleport_started_micros: i64,
    #[default(None::<teleport::NativeTeleportOrigin>)]
    pub teleport_origin: Option<teleport::NativeTeleportOrigin>,
    #[default(None::<movement_orders::MovementOrders>)]
    pub movement_orders: Option<movement_orders::MovementOrders>,
    #[default(0u64)]
    pub current_banker_guid: u64,
    // Player::KillPlayer and login set this bit. Resurrection leaves it alone.
    #[default(false)]
    pub release_timer: bool,
    #[default(false)]
    pub cinematic_active: bool,
    #[default(0u8)]
    pub locale: u8,
    #[default(None::<spline::PendingSpline>)]
    pub pending_spline: Option<spline::PendingSpline>,
    #[default(None::<movement_orders::ConfirmedSpeeds>)]
    pub confirmed_speeds: Option<movement_orders::ConfirmedSpeeds>,
    #[default(None::<movement_orders::MovementTail>)]
    pub movement_tail: Option<movement_orders::MovementTail>,
    #[default(0i64)]
    pub next_save_micros: i64,
    #[default(None::<u8>)]
    pub invisibility_rank: Option<u8>,
    // Idle sessions have no deadline and use u64::MAX.
    pub ack_due_micros: u64,
    // Client-reported round trip. Charge caps total extrapolation at 1500 ms.
    #[default(0u32)]
    pub latency_ms: u32,
}

pub(crate) fn group_event(
    ctx: &ReducerContext,
    recipient: u64,
    kind: u8,
    other: u64,
    payload: &str,
) {
    party::group_event(ctx, recipient, kind, other, payload);
    death::group_event(ctx, recipient, kind);
    quest::group_event(ctx, recipient, kind, other, payload);
    loot::group_event(ctx, recipient, kind, other, payload);
}

crate::character_owned!(delete, fn sweep_delete_game_native_player(ctx, character_guid) {
    end_world_session(ctx, character_guid);
});

// A World Session belongs to its native connection.
crate::character_owned!(not_transported, fn sweep_transfer_game_native_player());

#[table(accessor = game_native_cipher, name = "volatile_game_native_cipher")]
pub struct NativeCipher {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub username: String,
    pub session_key: Vec<u8>,
    pub client_seed: u32,
    pub client_proof: Vec<u8>,
}

#[table(accessor = game_native_packet, name = "volatile_game_native_packet", event)]
#[derive(Clone)]
pub struct NativePacket {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub audience: NativeAudience,
    pub opcode: Option<u16>,
    pub body: Vec<u8>,
    pub close_after: bool,
    pub not_before_micros: i64,
    pub authentication_complete: bool,
}

crate::outside_table_catalog!(
    game_native_world_connection,
    game_native_player,
    game_native_cipher,
    game_native_packet
);

fn connection_id(ctx: &ReducerContext) -> Result<ConnectionId, String> {
    crate::helpers::require_operator(ctx)?;
    ctx.connection_id()
        .ok_or_else(|| "native request requires a connection".into())
}

fn send(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    message: ServerOpcodeMessage,
    close_after: bool,
) -> Result<(), String> {
    let packet = lyracore_protocol::world::encode(&message).map_err(|error| error.to_string())?;
    send_raw(ctx, connection_id, packet.opcode, packet.body, close_after);
    Ok(())
}

fn send_raw(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    opcode: u16,
    body: Vec<u8>,
    close_after: bool,
) {
    combat::deliver(ctx, direct_packet(connection_id, opcode, body, close_after));
}

fn send_raw_with_id(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    opcode: u16,
    body: Vec<u8>,
    close_after: bool,
) -> u64 {
    ladder::packet(ctx, direct_packet(connection_id, opcode, body, close_after))
}

fn direct_packet(
    connection_id: ConnectionId,
    opcode: u16,
    body: Vec<u8>,
    close_after: bool,
) -> NativePacket {
    NativePacket {
        id: 0,
        audience: NativeAudience::Connection(connection_id),
        opcode: Some(opcode),
        body,
        close_after,
        not_before_micros: 0,
        authentication_complete: false,
    }
}

/// Encodes a server message whose size the Module bounds; a broken bound panics.
fn bounded(message: ServerOpcodeMessage) -> Packet {
    lyracore_protocol::world::encode(&message).expect("bounded server message fits a world frame")
}

/// What delivery does with a server message that does not fit a world frame.
#[derive(Clone, Copy)]
enum EncodeFailure {
    /// The Module bounds the message, so the failure is a broken invariant.
    Panic,
    /// Log it and end the World Session.
    Disconnect,
    /// Log it; the World Session continues without the message.
    Log,
}

/// Sends `message` to `guid`'s World Session; a Character without one on this Shard gets
/// nothing. Returns whether it had one.
fn send_to_character(
    ctx: &ReducerContext,
    guid: u64,
    message: ServerOpcodeMessage,
    on_failure: EncodeFailure,
) -> bool {
    let Some(player) = recipient(ctx, guid) else {
        return false;
    };
    let packet = match on_failure {
        EncodeFailure::Panic => bounded(message),
        EncodeFailure::Disconnect | EncodeFailure::Log => {
            match lyracore_protocol::world::encode(&message) {
                Ok(packet) => packet,
                Err(error) => {
                    spacetimedb::log::error!(
                        "native {message} for {guid} does not encode: {error}"
                    );
                    if matches!(on_failure, EncodeFailure::Disconnect) {
                        disconnect(ctx, player.connection_id);
                    }
                    return true;
                }
            }
        }
    };
    send_raw(ctx, player.connection_id, packet.opcode, packet.body, false);
    true
}

pub(crate) fn rested_xp_changed(ctx: &ReducerContext, guid: u64, balance: u32) {
    let (opcode, body) = codec::build_rested_xp_values(guid, balance);
    send_raw_to_character(ctx, guid, opcode, body);
}

fn send_raw_to_character(ctx: &ReducerContext, guid: u64, opcode: u16, body: Vec<u8>) -> bool {
    send_packets_to_character(ctx, guid, [Packet { opcode, body }])
}

fn send_packets_to_character(
    ctx: &ReducerContext,
    guid: u64,
    packets: impl IntoIterator<Item = Packet>,
) -> bool {
    let Some(player) = recipient(ctx, guid) else {
        return false;
    };
    for packet in packets {
        send_raw(ctx, player.connection_id, packet.opcode, packet.body, false);
    }
    true
}

pub(crate) fn disconnect(ctx: &ReducerContext, connection_id: ConnectionId) {
    end_connection(ctx, connection_id, ConnectionEnd::Disconnect);
}

pub(crate) fn close(ctx: &ReducerContext) {
    if let Some(connection_id) = ctx.connection_id() {
        end_connection(ctx, connection_id, ConnectionEnd::Closed);
    }
}

/// Settles what outlasts the World Sessions of the last run, whose own rows are gone. The Characters
/// depart in `character::depart_at_restart`. Nothing is left for `client_disconnected` to settle,
/// which comes for each of the lost connections after the start.
pub(crate) fn end_sessions_at_restart(ctx: &ReducerContext) {
    play_time::restarted(ctx);
    handoff::end_at_restart(ctx);
    if crate::peer::world_shard(ctx).is_some() {
        realm_party::restarted(ctx);
        realm_guild::restarted(ctx);
    }
}

enum ConnectionEnd {
    /// The Module ends the connection and asks the Host to close it.
    Disconnect,
    /// The Host has closed the connection.
    Closed,
}

fn end_connection(ctx: &ReducerContext, connection_id: ConnectionId, end: ConnectionEnd) {
    let connection = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id);
    let open = connection.is_some();
    if let Some(connection) = connection {
        teleport::finish_on_close(ctx, &connection);
        if !handoff::handed_off(ctx, connection_id) {
            if let Some(account) = connection.state.account_id() {
                play_time::leave(ctx, account);
            }
        }
    }
    auction::forget_peer(ctx, connection_id);
    preferences::forget_logout(ctx, connection_id);
    realm_shard::closing(ctx, connection_id);
    handoff::clear_handed_off(ctx, connection_id);
    realm_shard::clear_return(ctx, connection_id);
    realm_shard::cancel_selection(ctx, connection_id);
    #[cfg(feature = "conformance_test_fixture")]
    debug::close(ctx, connection_id);
    match end {
        ConnectionEnd::Disconnect => {
            ctx.db.game_native_packet().insert(NativePacket {
                id: 0,
                audience: NativeAudience::Connection(connection_id),
                opcode: None,
                body: Vec::new(),
                close_after: true,
                not_before_micros: 0,
                authentication_complete: false,
            });
        }
        ConnectionEnd::Closed => logon::close(ctx, connection_id),
    }
    admission::remove(ctx, connection_id);
    if !matches!(end, ConnectionEnd::Closed)
        || !open
        || !logout::delay_disconnect(ctx, connection_id)
    {
        world::leave(
            ctx,
            connection_id,
            crate::character::CharacterDeparture::Logout,
        );
    }
    ctx.db
        .game_native_transfer_pending()
        .connection_id()
        .delete(connection_id);
    ctx.db
        .game_native_cipher()
        .connection_id()
        .delete(connection_id);
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .delete(connection_id);
    // A connection that ends before this Shard adopts it leaves its Handoff unused.
    if !open {
        handoff::abandon(ctx, connection_id);
    }
}

fn clear_audience(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db.game_native_packet().insert(NativePacket {
        id: 0,
        audience: NativeAudience::Clear(connection_id),
        opcode: None,
        body: Vec::new(),
        close_after: false,
        not_before_micros: 0,
        authentication_complete: false,
    });
}

#[derive(SpacetimeType)]
pub struct NativeReply {
    pub opcode: u16,
    pub body: Vec<u8>,
}

// A failed request rolls back before the host submits its Module-encoded reply.
#[reducer]
pub fn native_world_reply(ctx: &ReducerContext, packets: Vec<NativeReply>) -> Result<(), String> {
    let connection_id = connection_id(ctx)?;
    if ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .is_none()
    {
        return Err("native connection is not open".into());
    }
    if packets.len() > 256 {
        return Err("too many native refusal replies".into());
    }
    for NativeReply { opcode, body } in packets {
        if body.len() > usize::from(u16::MAX) - 2 {
            return Err("native reply exceeds a world frame".into());
        }
        send_raw(ctx, connection_id, opcode, body, false);
    }
    Ok(())
}

#[reducer]
pub fn native_world_open(ctx: &ReducerContext, server_seed: u32) -> Result<(), String> {
    let connection_id = connection_id(ctx)?;
    let connections = ctx.db.game_native_world_connection();
    if connections.connection_id().find(connection_id).is_some() {
        return Err("native connection is already open".into());
    }
    if connections.count() == 0 {
        crate::weather::clear_forecasts(ctx);
    }
    connections.insert(NativeWorldConnection {
        connection_id,
        server_seed,
        state: NativeWorldState::AwaitingProof,
        unavailable_notices: 0,
        chat_flood: None,
        who_until_micros: 0,
        group_broadcasts: None,
        addon_limit: None,
        proven: None,
    });
    send(
        ctx,
        connection_id,
        ServerOpcodeMessage::SMSG_AUTH_CHALLENGE(SMSG_AUTH_CHALLENGE { server_seed }),
        false,
    )
}

#[reducer]
pub fn native_world_receive(
    ctx: &ReducerContext,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), String> {
    let connection_id = connection_id(ctx)?;
    receive(ctx, connection_id, MotionRelay::Module, opcode, body)
        .map_err(Rollback::into_reducer_error)
}

/// Which tier sends observers a mover's movement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MotionRelay {
    Module,
    Host,
}

/// Applies movement the Host already relayed under the connection's Motion Permit.
#[reducer]
pub fn native_world_motion(ctx: &ReducerContext, opcode: u32, body: Vec<u8>) -> Result<(), String> {
    let _move = ladder::begin();
    if ladder::cut(ladder::NOTHING) {
        return Ok(());
    }
    if ladder::cut(ladder::READS) {
        let movement = codec::ClientMovement::decode(&body).map_err(|error| error.to_string())?;
        std::hint::black_box(&movement);
        ladder::send_recorded(ctx);
        return Ok(());
    }
    let connection_id = connection_id(ctx)?;
    if !crate::motion::is_client_motion(opcode) {
        return Err(format!("native motion carries opcode 0x{opcode:03x}"));
    }
    receive(ctx, connection_id, MotionRelay::Host, opcode, body)
        .map_err(Rollback::into_reducer_error)
}

// WorldSession::HandleWardenDataOpcode returns before reading the body when
// the Realm has no Warden service. This opcode is valid only after proof.
fn disabled_warden(state: &NativeWorldState, opcode: u32) -> bool {
    opcode == codec::CMSG_WARDEN_DATA_OPCODE && state.account_id().is_some()
}

#[test]
fn disabled_warden_ignores_authenticated_data_without_accepting_it_as_proof() {
    use NativeWorldState::*;
    assert!(!disabled_warden(&AwaitingProof, 0x02e7));
    for state in [
        Queued { account_id: 1 },
        CharacterSelection { account_id: 1 },
        InWorld(NativeActive {
            account_id: 1,
            character_guid: 3,
        }),
    ] {
        assert!(disabled_warden(&state, 0x02e7));
        assert!(!disabled_warden(&state, codec::CMSG_PING_OPCODE));
    }
}

fn receive(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    relay: MotionRelay,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), Rollback> {
    let _recipients = hold_recipients();
    let connection = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .ok_or("native connection is not open")?;
    if let Some(account_id) = connection.state.account_id() {
        check_proof(ctx, &connection, account_id)?;
    }
    if disabled_warden(&connection.state, opcode) {
        if matches!(
            connection.state,
            NativeWorldState::CharacterSelection { .. }
        ) {
            preferences::forget_logout(ctx, connection_id);
        }
        return Ok(());
    }
    match connection.state {
        NativeWorldState::AwaitingProof => Ok(authenticate(ctx, connection, opcode, &body)?),
        NativeWorldState::CharacterSelection { account_id } => {
            if transfer::pending(ctx, connection_id) {
                return Ok(());
            }
            if realm_shard::returning(ctx, connection_id) && opcode != codec::CMSG_PING_OPCODE {
                // The Host may still deliver the last writes here until it sees the Handoff.
                preferences::at_selection(ctx, connection_id, account_id, opcode, &body);
                return Ok(());
            }
            select(ctx, connection, account_id, opcode, body)
        }
        NativeWorldState::Queued { .. } => {
            if unavailable::is_obsolete(opcode) {
                return Ok(());
            }
            let message = lyracore_protocol::world::decode(opcode, &body)
                .map_err(|error| error.to_string())?;
            if let ClientOpcodeMessage::CMSG_PING(ping) = message {
                Ok(send(
                    ctx,
                    connection_id,
                    ServerOpcodeMessage::SMSG_PONG(SMSG_PONG {
                        sequence_id: ping.sequence_id,
                    }),
                    false,
                )?)
            } else {
                Err("World Session is waiting in the Login Queue".into())
            }
        }
        NativeWorldState::InWorld(NativeActive { character_guid, .. }) => {
            // A Transfer leaves the world before it marks the connection pending.
            let player = ctx
                .db
                .game_native_player()
                .connection_id()
                .find(connection_id)
                .filter(|player| player.character_guid == character_guid)
                .inspect(NativePlayer::remember_recipient);
            if opcode == codec::CMSG_TELEPORT_TO_UNIT_OPCODE {
                if let Some(player) = player {
                    goname::packet(ctx, &player, &body);
                }
                return Ok(());
            }
            if player.is_none() && transfer::pending(ctx, connection_id) {
                return Ok(());
            }
            if unavailable::is_obsolete(opcode) {
                return Ok(());
            }
            let player = player.ok_or("native World Session is no longer current")?;
            world::receive(ctx, connection, player, relay, opcode, &body)
        }
    }
}

/// Character selection's routing table. World requests can remain in flight after logout, so it
/// ignores, without decoding, every opcode it does not list.
fn select(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    account_id: u64,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), Rollback> {
    use codec::{
        CMSG_CHAR_CREATE_OPCODE, CMSG_CHAR_DELETE_OPCODE, CMSG_CHAR_ENUM_OPCODE,
        CMSG_CHAR_RENAME_OPCODE, CMSG_PING_OPCODE, CMSG_PLAYER_LOGIN_OPCODE,
    };
    preferences::at_selection(ctx, connection.connection_id, account_id, opcode, &body);
    let is_realm_shard = crate::peer::world_shard(ctx).is_some();
    match opcode {
        CMSG_PLAYER_LOGIN_OPCODE if is_realm_shard => {
            realm_shard::enter_world(ctx, connection, &body)
        }
        CMSG_PLAYER_LOGIN_OPCODE => world::login(ctx, connection, &body),
        CMSG_CHAR_CREATE_OPCODE
        | CMSG_CHAR_ENUM_OPCODE
        | CMSG_CHAR_DELETE_OPCODE
        | CMSG_CHAR_RENAME_OPCODE
            if is_realm_shard =>
        {
            realm_shard::route_selection(ctx, connection.connection_id, account_id, opcode, body)
        }
        CMSG_CHAR_CREATE_OPCODE
        | CMSG_CHAR_ENUM_OPCODE
        | CMSG_CHAR_DELETE_OPCODE
        | CMSG_CHAR_RENAME_OPCODE
        | codec::CMSG_GUILD_QUERY_OPCODE
        | CMSG_PING_OPCODE => {
            let Some(reply) = selection_reply(ctx, account_id, opcode, &body)? else {
                return Ok(());
            };
            let renamed = renamed_guid(&reply);
            send(ctx, connection.connection_id, reply, false)?;
            if let Some(guid) = renamed {
                // World::InvalidatePlayerDataToAllClient follows the successful response.
                invalidate_player_name(ctx, guid);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn invalidate_player_name(ctx: &ReducerContext, guid: u64) {
    for player in ctx.db.game_native_player().iter() {
        send_raw(
            ctx,
            player.connection_id,
            0x031c,
            guid.to_le_bytes().to_vec(),
            false,
        );
    }
}

fn renamed_guid(reply: &ServerOpcodeMessage) -> Option<u64> {
    use lyracore_protocol::messages::vanilla::SMSG_CHAR_RENAME;
    if let ServerOpcodeMessage::SMSG_CHAR_RENAME(message) = reply {
        if let SMSG_CHAR_RENAME::ResponseSuccess { character, .. } = message.as_ref() {
            return Some(character.guid());
        }
    }
    None
}

#[test]
fn only_a_successful_rename_invalidates_the_other_players_name_cache() {
    let reply = |result| {
        ServerOpcodeMessage::SMSG_CHAR_RENAME(Box::new(codec::build_char_rename_response(
            0x12345678, result,
        )))
    };
    assert_eq!(renamed_guid(&reply(Ok("Name".into()))), Some(0x12345678));
    assert_eq!(
        renamed_guid(&reply(Err(codec::CharCreateOutcome::NameInUse))),
        None
    );
}

/// The reply to a Character selection request, or None for a request selection ignores.
fn selection_reply(
    ctx: &ReducerContext,
    account_id: u64,
    opcode: u32,
    body: &[u8],
) -> Result<Option<ServerOpcodeMessage>, Rollback> {
    let message =
        lyracore_protocol::world::decode(opcode, body).map_err(|error| error.to_string())?;
    Ok(Some(match message {
        ClientOpcodeMessage::CMSG_PING(ping) => ServerOpcodeMessage::SMSG_PONG(SMSG_PONG {
            sequence_id: ping.sequence_id,
        }),
        ClientOpcodeMessage::CMSG_GUILD_QUERY(request) => guild::query(ctx, request.guild_id),
        ClientOpcodeMessage::CMSG_CHAR_ENUM => {
            let characters = ctx
                .db
                .game_character()
                .by_account()
                .filter(account_id)
                .map(|character| view::character(ctx, character))
                .collect::<Vec<_>>();
            ServerOpcodeMessage::SMSG_CHAR_ENUM(Box::new(
                codec::build_char_enum_by_creation(&characters, |guid| {
                    use crate::character::game_local_character_name;
                    ctx.db
                        .game_local_character_name()
                        .character_guid()
                        .find(guid)
                        .map_or(0, |row| row.created_micros)
                })
                .map_err(|error| error.to_string())?,
            ))
        }
        ClientOpcodeMessage::CMSG_CHAR_CREATE(request) => {
            character::create(ctx, account_id, *request)?
        }
        ClientOpcodeMessage::CMSG_CHAR_DELETE(request) => {
            character::delete(ctx, account_id, request.guid.guid())?
        }
        ClientOpcodeMessage::CMSG_CHAR_RENAME(request) => {
            character::rename(ctx, account_id, request.character.guid(), &request.new_name)
        }
        _ => return Ok(None),
    }))
}

fn authenticate(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    opcode: u32,
    body: &[u8],
) -> Result<(), String> {
    let frame =
        lyracore_protocol::world::client_frame(opcode, body).map_err(|error| error.to_string())?;
    let claim = codec::auth_session::read_auth_session(&mut frame.as_slice())
        .map_err(|error| error.to_string())?;
    if body.get(..4) != Some(5875u32.to_le_bytes().as_slice()) {
        return auth_failure(
            ctx,
            connection.connection_id,
            SMSG_AUTH_RESPONSE::AuthVersionMismatch,
        );
    }
    let Some(account) = ctx
        .db
        .game_account()
        .username()
        .find(claim.username.to_ascii_uppercase())
    else {
        return auth_failure(
            ctx,
            connection.connection_id,
            SMSG_AUTH_RESPONSE::AuthUnknownAccount,
        );
    };
    if account.banned {
        return auth_failure(
            ctx,
            connection.connection_id,
            SMSG_AUTH_RESPONSE::AuthBanned,
        );
    }
    let Some(session) = ctx.db.game_session().account_id().find(account.id) else {
        return auth_failure(
            ctx,
            connection.connection_id,
            SMSG_AUTH_RESPONSE::AuthFailed,
        );
    };
    let proven = (session.expires_at > crate::time::now(ctx)
        && session.identity.is_some()
        && session.identity == account.identity)
        .then(|| {
            proof::ProvenSession::verify(
                &account.username,
                &session.session_key,
                connection.server_seed,
                claim.client_seed,
                &claim.client_proof,
            )
        })
        .flatten();
    let Some(proven) = proven else {
        return auth_failure(
            ctx,
            connection.connection_id,
            SMSG_AUTH_RESPONSE::AuthFailed,
        );
    };
    ctx.db.game_native_cipher().insert(NativeCipher {
        connection_id: connection.connection_id,
        username: account.username,
        session_key: session.session_key,
        client_seed: claim.client_seed,
        client_proof: claim.client_proof.to_vec(),
    });
    let connection_id = connection.connection_id;
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .update(NativeWorldConnection {
            state: NativeWorldState::Queued {
                account_id: account.id,
            },
            proven: Some(proven),
            ..connection
        });
    admission::request(ctx, connection_id, account.id)?;
    send(
        ctx,
        connection_id,
        ServerOpcodeMessage::SMSG_ADDON_INFO(Box::new(codec::auth_session::build_addon_info(
            &claim.addon_info,
        ))),
        false,
    )
}

fn auth_failure(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    reply: SMSG_AUTH_RESPONSE,
) -> Result<(), String> {
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .delete(connection_id);
    send(
        ctx,
        connection_id,
        ServerOpcodeMessage::SMSG_AUTH_RESPONSE(Box::new(reply)),
        true,
    )
}

/// The Account of an authenticated World Session, while the Account is not banned and its Session
/// still holds the world proof. See docs/architecture.md#host-listeners-and-admission.
fn current_account(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    account_id: u64,
) -> Result<Rc<crate::Account>, String> {
    let account = ctx
        .db
        .game_account()
        .id()
        .find_shared(account_id)
        .ok_or("Account no longer exists")?;
    #[cfg(feature = "conformance_test_fixture")]
    if let Some(mut account) = ctx.db.game_account().id().find(account_id) {
        if debug::account(ctx, connection.connection_id, &mut account)? {
            return Ok(Rc::new(account));
        }
    }
    let session = ctx
        .db
        .game_session()
        .account_id()
        .find_shared(account_id)
        .ok_or("Session no longer exists")?;
    if !proof::holds(&account, &session, connection.proven.as_ref()) {
        return Err("authenticated Session is no longer current".into());
    }
    Ok(account)
}

/// `current_account` for every message of a client. A World Session that passed passes again until
/// one of the rows that the check reads can have changed.
fn check_proof(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    account_id: u64,
) -> Result<(), String> {
    thread_local! {
        static PASSED: RefCell<Derived<FxHashSet<ConnectionId>>> = RefCell::default();
    }
    let revision = [
        ctx.db.game_native_world_connection().revision(),
        ctx.db.game_account().revision(),
        ctx.db.game_session().revision(),
    ]
    .into_iter()
    .sum();
    let id = connection.connection_id;
    if PASSED.with_borrow_mut(|passed| passed.at(revision).contains(&id)) {
        #[cfg(feature = "conformance_test_fixture")]
        current_account(ctx, connection, account_id)?;
        return Ok(());
    }
    current_account(ctx, connection, account_id)?;
    PASSED.with_borrow_mut(|passed| passed.at(revision).insert(id));
    Ok(())
}

// Login-proof expiry does not revoke an established World Session; see docs/architecture.md.
pub(crate) fn active_session_accounts(ctx: &ReducerContext) -> std::collections::HashSet<u64> {
    let mut active = local_session_accounts(ctx);
    active.extend(realm_shard::away_accounts(ctx));
    active.extend(handoff::waiting_accounts(ctx));
    active
}

pub(crate) fn vendor_session_population(ctx: &ReducerContext) -> usize {
    if let Some(count) = session_population::current(ctx) {
        return count;
    }
    let mut active = active_session_accounts(ctx);
    for connection in ctx.db.game_native_world_connection().iter() {
        if let NativeWorldState::Queued { account_id } = connection.state {
            active.remove(&account_id);
        }
    }
    active.len()
}

fn local_session_accounts(ctx: &ReducerContext) -> std::collections::HashSet<u64> {
    ctx.db
        .game_native_world_connection()
        .iter()
        .filter_map(|connection| {
            let account_id = connection.state.account_id()?;
            current_account(ctx, &connection, account_id)
                .is_ok()
                .then_some(account_id)
        })
        .collect()
}

fn actor(ctx: &ReducerContext, guid: u64) -> Result<crate::WorldEntity, Refusal> {
    let entity = settled_actor(ctx, guid)?;
    crate::taxi::reject_action_while_in_flight(ctx, guid)?;
    Ok(entity)
}

/// As `actor`, for a request that a Character in flight may make.
fn settled_actor(ctx: &ReducerContext, guid: u64) -> Result<crate::WorldEntity, Refusal> {
    if is_teleporting(ctx, guid) {
        return Err("Character is teleporting".into());
    }
    available_entity(ctx, guid)
}

fn available_entity(ctx: &ReducerContext, guid: u64) -> Result<crate::WorldEntity, Refusal> {
    crate::helpers::acting_entity_by_guid(ctx, guid)
        .ok_or_else(|| "Character is not available".into())
}

fn available_character(ctx: &ReducerContext, guid: u64) -> Result<crate::Character, Refusal> {
    crate::helpers::character_by_guid(ctx, guid).ok_or_else(|| "Character is not available".into())
}

#[cfg(test)]
mod tests {
    use spacetimedb::sats::bsatn;
    use spacetimedb::ConnectionId;

    use super::{
        handoff::NativeHandoffTarget, NativeAoi, NativeAudience, NativeCipher, NativePacket,
        NativeRecipient,
    };

    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../native-host/src/delivery_rows.rs"
    ));

    const CONNECTION: ConnectionId = ConnectionId::from_u128(7);

    fn packet(
        id: u64,
        audience: NativeAudience,
        opcode: Option<u16>,
        body: Vec<u8>,
    ) -> NativePacket {
        NativePacket {
            id,
            audience,
            opcode,
            body,
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        }
    }

    #[test]
    fn cipher_row_matches_the_host_fixture() {
        let cipher = NativeCipher {
            connection_id: CONNECTION,
            username: "AB".into(),
            session_key: vec![1, 2],
            client_seed: 9,
            client_proof: vec![3],
        };
        assert_eq!(bsatn::to_vec(&cipher).unwrap(), CIPHER);
    }

    #[test]
    fn packet_rows_match_the_host_fixture() {
        let recipient = || NativeRecipient {
            connection_id: CONNECTION,
            layer: 2,
            entity_guid: 8,
        };
        let rows = [
            (
                NativePacket {
                    close_after: true,
                    not_before_micros: 6,
                    ..packet(
                        1,
                        NativeAudience::Connection(CONNECTION),
                        Some(0x1dd),
                        vec![42],
                    )
                },
                CONNECTION_PACKET,
            ),
            (
                NativePacket {
                    authentication_complete: true,
                    ..packet(
                        2,
                        NativeAudience::Aoi(NativeAoi {
                            layer: 1,
                            entity_guid: 8,
                            exclude_connection: Some(CONNECTION),
                        }),
                        Some(0xb5),
                        vec![43, 44],
                    )
                },
                AOI_PACKET,
            ),
            (
                packet(3, NativeAudience::Grant(recipient()), None, Vec::new()),
                GRANT_PACKET,
            ),
            (
                packet(4, NativeAudience::Revoke(recipient()), Some(0xaa), vec![8]),
                REVOKE_PACKET,
            ),
            (
                packet(5, NativeAudience::Clear(CONNECTION), None, Vec::new()),
                CLEAR_PACKET,
            ),
            (
                packet(
                    6,
                    NativeAudience::Handoff(NativeHandoffTarget {
                        connection_id: CONNECTION,
                        database: spacetimedb::Identity::from_byte_array([9; 32]),
                    }),
                    None,
                    Vec::new(),
                ),
                HANDOFF_PACKET,
            ),
        ];
        for (row, fixture) in rows {
            assert_eq!(bsatn::to_vec(&row).unwrap(), fixture, "packet {}", row.id);
        }
    }

    #[test]
    fn motion_permit_row_matches_the_host_fixture() {
        let permit = super::motion_permit::NativeMotionPermit {
            connection_id: CONNECTION,
            character_guid: 8,
        };
        assert_eq!(bsatn::to_vec(&permit).unwrap(), MOTION_PERMIT);
    }
}

mod bench;
