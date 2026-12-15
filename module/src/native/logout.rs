//! vmangos `WorldSession::HandleLogoutRequestOpcode`: away from an inn a logout takes 20 seconds,
//! during which the Character sits rooted and the client can cancel.

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{
    opcodes::ServerOpcodeMessage, LogoutResult, LogoutSpeed, SMSG_LOGOUT_RESPONSE,
};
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

fn logout_refusal(combat: bool, movement: u32, frozen: bool) -> Option<SMSG_LOGOUT_RESPONSE> {
    if combat {
        Some(codec::logout_denied_in_combat())
    } else if movement & AIRBORNE != 0 {
        Some(codec::logout_denied_airborne())
    } else if frozen {
        Some(SMSG_LOGOUT_RESPONSE {
            result: LogoutResult::FailureFrozenByGm,
            speed: LogoutSpeed::Delayed,
        })
    } else {
        None
    }
}

fn instant_logout(resting: bool, flying: bool, security: u8, threshold: u8) -> bool {
    resting || flying || security >= threshold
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
    let refusal = logout_refusal(
        entity.combat_until_ms > crate::time::now_ms(ctx),
        entity.movement_flags,
        crate::spell::has_aura(ctx, guid, 9454),
    );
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
    let instant = instant_logout(
        entity.player_flags & player_flags::RESTING != 0,
        entity.unit_flags & unit_flags::TAXI_FLIGHT != 0,
        crate::auth::gm_level(ctx, account_id),
        super::world::settings(ctx).instant_logout,
    );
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

/// A lost socket releases its World Session immediately. Only the body stays for two minutes.
#[table(accessor = game_disconnected_character, scheduled(expire_disconnected_character))]
pub struct DisconnectedCharacter {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub account_id: u64,
    #[unique]
    pub character_guid: u64,
    pub zone_id: u32,
}

crate::outside_table_catalog!(game_disconnected_character);
crate::character_owned!(delete, fn sweep_delete_game_disconnected_character(ctx, character_guid) {
    ctx.db.game_disconnected_character().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_disconnected_character());

pub(super) fn delay_disconnect(ctx: &ReducerContext, connection_id: ConnectionId) -> bool {
    let Some(player) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection_id)
    else {
        return false;
    };
    if player.teleport == Some(super::teleport::NativeTeleport::WorldPort)
        || !super::world::settings(ctx).force_logout_delay
    {
        return false;
    }
    let Ok(entity) = crate::helpers::live_entity(ctx, player.character_guid) else {
        return false;
    };
    crate::character::persist_entity(ctx, &entity, false);
    // Saving closes the played-time span. The disconnected player remains in the world.
    if let Some(mut character) = crate::helpers::character_by_guid(ctx, entity.guid) {
        use crate::game_character;
        character.session_start_micros = crate::time::now_micros(ctx);
        ctx.db.game_character().guid().update(character);
    }
    super::world::detach(ctx, &player, CharacterDeparture::Logout);
    let due = crate::time::now(ctx).to_micros_since_unix_epoch() + 120_000_000;
    ctx.db
        .game_disconnected_character()
        .insert(DisconnectedCharacter {
            id: 0,
            scheduled_at: crate::time::schedule_time(
                ctx,
                Timestamp::from_micros_since_unix_epoch(due),
            ),
            account_id: player.account_id,
            character_guid: player.character_guid,
            zone_id: player.zone_id,
        });
    true
}

pub(super) fn finish_disconnected(ctx: &ReducerContext, account_id: u64) {
    if let Some(timer) = ctx
        .db
        .game_disconnected_character()
        .account_id()
        .find(account_id)
    {
        ctx.db.game_disconnected_character().id().delete(timer.id);
        super::world::remove_body(
            ctx,
            timer.character_guid,
            timer.zone_id,
            CharacterDeparture::Logout,
        );
    }
}

#[reducer]
pub fn expire_disconnected_character(ctx: &ReducerContext, timer: DisconnectedCharacter) {
    if crate::time::scheduler_authorized(ctx)
        && !super::has_world_session(ctx, timer.character_guid)
    {
        ctx.db.game_disconnected_character().id().delete(timer.id);
        super::world::remove_body(
            ctx,
            timer.character_guid,
            timer.zone_id,
            CharacterDeparture::Logout,
        );
    }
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
    let mut stood_up = false;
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
            stood_up = next == STAND;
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
        let mut entity = entity.update_unshown(ctx);
        super::aura::fields::held(ctx, &entity).apply(&mut entity);
        let bytes_1 = codec::client_unit_bytes_1(entity.unit_bytes_1, entity.unit_bytes_0);
        pose = Some((entity.unit_flags, bytes_1));
    }

    let own = player_field_bytes(ctx, guid, Some(logging_out));
    let (opcode, body) = codec::build_logout_values(guid, pose, Some(own));
    super::send_raw(ctx, connection_id, opcode, body, false);
    if pose.is_some() {
        let (opcode, body) = codec::build_logout_values(guid, pose, None);
        super::visibility::broadcast(ctx, guid, opcode, body, true);
    }
    if stood_up {
        crate::spell::break_auras_on_standing(ctx, guid);
    }
    Ok(())
}

fn player_field_bytes(
    ctx: &ReducerContext,
    guid: u64,
    logging_out: Option<bool>,
) -> codec::PlayerFieldBytes {
    let session = super::world_session(ctx, guid);
    codec::PlayerFieldBytes {
        controlling_pet: crate::creatures::pet::pet_of(ctx, guid).is_some(),
        aura_flags: super::aura::fields::private_flags(crate::spell::auras_on(ctx, guid)),
        track_stealthed: crate::spell::auras_on(ctx, guid).any(|a| super::aura::tracks_hidden(&a)),
        logging_out: logging_out.unwrap_or_else(|| {
            session
                .as_ref()
                .is_some_and(|owner| pending(ctx, owner.connection_id))
        }),
        release_timer: session.is_some_and(|owner| owner.release_timer),
        combo_points: crate::combo::held_points(ctx, guid).min(crate::combo::MAX_COMBO) as u8,
        action_bars: crate::client_state::action_bars(ctx, guid),
        highest_honor_rank: crate::honor::highest_rank(ctx, guid),
    }
}

/// PLAYER_FIELD_BYTES as the Character's own client holds it now.
pub(super) fn held_player_field_bytes(ctx: &ReducerContext, guid: u64) -> codec::PlayerFieldBytes {
    player_field_bytes(ctx, guid, None)
}

pub(crate) fn is_logging_out(ctx: &ReducerContext, guid: u64) -> bool {
    super::world_session(ctx, guid).is_some_and(|session| pending(ctx, session.connection_id))
}

fn pending(ctx: &ReducerContext, connection: ConnectionId) -> bool {
    ctx.db
        .game_native_logout()
        .connection_id()
        .find(connection)
        .is_some()
}

/// Sends the Character's own client PLAYER_FIELD_BYTES, which keeps the bit of a pending logout.
pub(super) fn show_player_field_bytes(ctx: &ReducerContext, guid: u64) {
    let bytes = held_player_field_bytes(ctx, guid);
    let (opcode, body) = codec::build_player_field_bytes_values(guid, bytes);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// Takes the Character out of the world and returns its World Session to Character selection.
fn finish(ctx: &ReducerContext, connection: NativeWorldConnection) -> Result<(), String> {
    let (connection_id, server_seed) = (connection.connection_id, connection.server_seed);
    let NativeWorldState::InWorld(NativeActive {
        account_id,
        character_guid,
    }) = connection.state
    else {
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
    super::preferences::remember_logout(ctx, connection_id, character_guid);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_logout_includes_the_threshold_and_preserves_rest_and_flight() {
        assert!(instant_logout(false, false, 0, 0));
        assert!(!instant_logout(false, false, 1, 2));
        assert!(instant_logout(false, false, 2, 2));
        assert!(instant_logout(true, false, 0, 2));
        assert!(instant_logout(false, true, 0, 2));
    }

    #[test]
    fn a_gm_freeze_denies_logout_after_combat_and_falling_checks() {
        assert_eq!(
            logout_refusal(true, AIRBORNE, true)
                .unwrap()
                .result
                .as_int(),
            1
        );
        assert_eq!(
            logout_refusal(false, AIRBORNE, true)
                .unwrap()
                .result
                .as_int(),
            3
        );
        let frozen = logout_refusal(false, 0, true).unwrap();
        assert_eq!(frozen.result.as_int(), 2);
        assert_eq!(frozen.speed, LogoutSpeed::Delayed);
        assert!(logout_refusal(false, 0, false).is_none());
    }
}
