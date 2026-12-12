//! vmangos `WorldSession::HandleLogoutRequestOpcode`: away from an inn a logout takes 20 seconds,
//! during which the Character sits rooted and the client can cancel.

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::movement_flags::{AIRBORNE, SWIMMING};
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, ScheduleAt, Table, Timestamp};

use super::{
    game_native_player, game_native_world_connection, NativeActive, NativeWorldConnection,
    NativeWorldState,
};
use crate::character::CharacterDeparture;

/// vmangos `ShouldLogOut` counts whole seconds of `time(nullptr)`.
const COUNTDOWN_SECS: u64 = 20;
const STAND: u8 = 0;
const SIT: u8 = 1;

#[table(accessor = game_native_logout, scheduled(complete_native_logout))]
pub struct NativeLogout {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection_id: ConnectionId,
}

crate::outside_table_catalog!(game_native_logout);

pub(super) fn stop(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_logout()
        .connection_id()
        .delete(connection_id);
}

pub(super) fn request(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    guid: u64,
) -> Result<(), String> {
    let connection_id = connection.connection_id;
    super::loot::close_window(ctx, guid);
    stop(ctx, connection_id);

    // A Character still loading a map has no countdown to run.
    let Ok(entity) = crate::helpers::live_entity(ctx, guid) else {
        super::send(ctx, connection_id, codec::logout_accepted(true), false)?;
        return finish(ctx, connection);
    };
    let refusal = if entity.combat_until_ms > crate::time::now_ms(ctx) {
        Some(codec::logout_denied_in_combat())
    } else if entity.movement_flags & AIRBORNE != 0 {
        Some(codec::logout_denied_airborne())
    } else {
        None
    };
    if let Some(refusal) = refusal {
        return super::send(
            ctx,
            connection_id,
            ServerOpcodeMessage::SMSG_LOGOUT_RESPONSE(refusal),
            false,
        );
    }

    let NativeWorldState::InWorld(NativeActive { account_id, .. }) = connection.state else {
        return Err("invalid world state".into());
    };
    let instant = entity.player_flags & player_flags::RESTING != 0
        || entity.unit_flags & unit_flags::TAXI_FLIGHT != 0
        || crate::auth::gm_level(ctx, account_id) > 0;
    if instant {
        super::send(ctx, connection_id, codec::logout_accepted(true), false)?;
        return finish(ctx, connection);
    }

    show_logging_out(ctx, connection_id, guid, true)?;
    super::send(ctx, connection_id, codec::logout_accepted(false), false)?;

    let due = (crate::time::now_secs(ctx) + COUNTDOWN_SECS) * 1_000_000;
    ctx.db.game_native_logout().insert(NativeLogout {
        id: 0,
        scheduled_at: crate::time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch(due as i64),
        ),
        connection_id,
    });
    Ok(())
}

pub(super) fn cancel(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
) -> Result<(), String> {
    stop(ctx, connection_id);
    super::send(
        ctx,
        connection_id,
        ServerOpcodeMessage::SMSG_LOGOUT_CANCEL_ACK,
        false,
    )?;
    show_logging_out(ctx, connection_id, guid, false)
}

fn can_free_move(ctx: &ReducerContext, guid: u64) -> bool {
    !crate::spell::is_movement_blocked(ctx, guid)
        && !crate::spell::is_fleeing_or_confused(ctx, guid)
}

/// Shows the Character logging out, or no longer. One that may move is also rooted, stops turning
/// and sits, and is freed again on a cancel. vmangos batches these fields into one update.
fn show_logging_out(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    logging_out: bool,
) -> Result<(), String> {
    let mut pose = None;
    if can_free_move(ctx, guid) {
        let mut entity = crate::helpers::live_entity(ctx, guid)?;
        let was = entity.unit_bytes_1;
        let stand_state = was & 0xff;
        let next = if logging_out
            && stand_state == u32::from(STAND)
            && entity.mount_display_id == 0
            && entity.movement_flags & SWIMMING == 0
        {
            Some(SIT)
        } else if !logging_out && stand_state == u32::from(SIT) {
            Some(STAND)
        } else {
            None
        };
        if let Some(next) = next {
            entity.unit_bytes_1 = was & !0xff | u32::from(next);
        }
        let stand_update = codec::stand_state_changed(was, entity.unit_bytes_1)
            .map(ServerOpcodeMessage::SMSG_STANDSTATE_UPDATE);
        let (opcode, body) = codec::build_spline_move_root_raw(guid, logging_out);
        // vmangos sits before it roots, and unroots before it stands.
        if logging_out {
            entity.unit_flags |= unit_flags::STUNNED;
            if let Some(message) = stand_update {
                super::send(ctx, connection_id, message, false)?;
            }
            super::send_raw(ctx, connection_id, opcode, body, false);
        } else {
            entity.unit_flags &= !unit_flags::STUNNED;
            super::send_raw(ctx, connection_id, opcode, body, false);
            if let Some(message) = stand_update {
                super::send(ctx, connection_id, message, false)?;
            }
        }
        let entity = entity.update_unshown(ctx);
        let bytes_1 = codec::client_unit_bytes_1(entity.unit_bytes_1, entity.unit_bytes_0);
        pose = Some((entity.unit_flags, bytes_1));
    }

    let own = player_field_bytes(ctx, guid, logging_out);
    let (opcode, body) = codec::build_logout_values(guid, pose, Some(&own));
    super::send_raw(ctx, connection_id, opcode, body, false);
    if pose.is_some() {
        let (opcode, body) = codec::build_logout_values(guid, pose, None);
        super::visibility::broadcast(ctx, guid, opcode, body, true);
    }
    Ok(())
}

fn player_field_bytes(
    ctx: &ReducerContext,
    guid: u64,
    logging_out: bool,
) -> codec::PlayerFieldBytes {
    use codec::player_field_flags::{CONTROLLING_PET, LOGGING_OUT};
    let mut flags = 0;
    if logging_out {
        flags |= LOGGING_OUT;
    }
    if super::pet::controlling_pet(ctx, guid) {
        flags |= CONTROLLING_PET;
    }
    codec::PlayerFieldBytes {
        flags,
        combo_points: crate::combo::held_points(ctx, guid).min(crate::combo::MAX_COMBO) as u8,
        action_bars: crate::client_state::action_bars(ctx, guid),
        highest_honor_rank: crate::honor::highest_rank(ctx, guid),
    }
}

/// PLAYER_FIELD_BYTES as the Character's own client holds it now.
pub(super) fn held_player_field_bytes(ctx: &ReducerContext, guid: u64) -> codec::PlayerFieldBytes {
    let logging_out = super::world_session(ctx, guid).is_some_and(|session| {
        ctx.db
            .game_native_logout()
            .connection_id()
            .find(session.connection_id)
            .is_some()
    });
    player_field_bytes(ctx, guid, logging_out)
}

/// Sends the Character's own client PLAYER_FIELD_BYTES, which keeps the bit of a pending logout.
pub(super) fn show_player_field_bytes(ctx: &ReducerContext, guid: u64) {
    let bytes = held_player_field_bytes(ctx, guid);
    let (opcode, body) = codec::build_player_field_bytes_values(guid, &bytes);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// Takes the Character out of the world and returns its World Session to Character selection.
fn finish(ctx: &ReducerContext, connection: NativeWorldConnection) -> Result<(), String> {
    let (connection_id, server_seed) = (connection.connection_id, connection.server_seed);
    let NativeWorldState::InWorld(NativeActive { account_id, .. }) = connection.state else {
        return Err("invalid world state".into());
    };
    super::world::leave(ctx, connection_id, CharacterDeparture::Logout);
    ctx.db
        .game_native_world_connection()
        .connection_id()
        .update(NativeWorldConnection {
            state: NativeWorldState::CharacterSelection { account_id },
            ..connection
        });
    if crate::peer::realm_shard(ctx).is_none() {
        for message in codec::logout_sequence() {
            super::send(ctx, connection_id, message, false)?;
        }
    }
    super::realm_shard::return_to_selection(ctx, connection_id, server_seed, account_id)
}

#[reducer]
pub fn complete_native_logout(ctx: &ReducerContext, timer: NativeLogout) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Ok(());
    }
    ctx.db.game_native_logout().id().delete(timer.id);
    let connections = ctx.db.game_native_world_connection();
    let Some(connection) = connections.connection_id().find(timer.connection_id) else {
        return Ok(());
    };
    let players = ctx.db.game_native_player();
    if players.connection_id().find(timer.connection_id).is_none() {
        return Ok(());
    }
    finish(ctx, connection)
}
