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

    if can_free_move(ctx, guid) {
        if entity.unit_bytes_1 & 0xff == u32::from(STAND)
            && entity.mount_display_id == 0
            && entity.movement_flags & SWIMMING == 0
        {
            crate::world::apply_set_stand_state(ctx, entity, SIT)?;
        }
        set_held(ctx, connection_id, guid, true)?;
    }
    show_logging_out(ctx, connection_id, guid, true);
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
    if can_free_move(ctx, guid) {
        set_held(ctx, connection_id, guid, false)?;
        let entity = crate::helpers::live_entity(ctx, guid)?;
        if entity.unit_bytes_1 & 0xff == u32::from(SIT) {
            crate::world::apply_set_stand_state(ctx, entity, STAND)?;
        }
    }
    show_logging_out(ctx, connection_id, guid, false);
    Ok(())
}

fn can_free_move(ctx: &ReducerContext, guid: u64) -> bool {
    !crate::spell::is_movement_blocked(ctx, guid)
        && !crate::spell::is_fleeing_or_confused(ctx, guid)
}

/// Roots the Character and stops it turning, or frees it again.
fn set_held(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    held: bool,
) -> Result<(), String> {
    let (opcode, body) = codec::build_spline_move_root_raw(guid, held);
    super::send_raw(ctx, connection_id, opcode, body, false);
    let mut entity = crate::helpers::live_entity(ctx, guid)?;
    if held {
        entity.unit_flags |= unit_flags::STUNNED;
    } else {
        entity.unit_flags &= !unit_flags::STUNNED;
    }
    entity.update(ctx);
    Ok(())
}

fn show_logging_out(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    logging_out: bool,
) {
    let (opcode, body) = codec::build_logging_out_values(
        guid,
        logging_out,
        crate::combo::held_points(ctx, guid).min(crate::combo::MAX_COMBO) as u8,
        crate::client_state::action_bars(ctx, guid),
        crate::honor::highest_rank(ctx, guid),
    );
    super::send_raw(ctx, connection_id, opcode, body, false);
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
