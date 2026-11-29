use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::movement_flags::ON_TRANSPORT;
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::NativePlayer;
use crate::world::game_world_entity;

/// A World Session whose own movement the Native Host relays to observers.
#[table(accessor = game_native_motion_permit)]
pub struct NativeMotionPermit {
    #[primary_key]
    pub connection_id: ConnectionId,
    #[unique]
    pub character_guid: u64,
}

crate::outside_table_catalog!(game_native_motion_permit);

crate::character_owned!(delete, fn sweep_delete_game_native_motion_permit(ctx, character_guid) {
    ctx.db
        .game_native_motion_permit()
        .character_guid()
        .delete(character_guid);
});

// A Motion Permit belongs to its native connection.
crate::character_owned!(not_transported, fn sweep_transfer_game_native_motion_permit());

/// Refreshes the Motion Permit of the Character's World Session, if it has one.
pub(crate) fn refresh_character(ctx: &ReducerContext, guid: u64) {
    if let Some(player) = super::world_session(ctx, guid) {
        let permit = ctx
            .db
            .game_native_motion_permit()
            .connection_id()
            .find(player.connection_id);
        refresh(ctx, &player, permit);
    }
}

/// Refreshes the permit after a movement sample. Of the permit's conditions, a movement changes
/// only whether the Character rides a Transport; every other change refreshes the permit itself.
pub(super) fn moved(ctx: &ReducerContext, player: &NativePlayer, boarding_may_change: bool) {
    let guid = player.character_guid;
    let permit = ctx
        .db
        .game_native_motion_permit()
        .connection_id()
        .find(player.connection_id);
    if !boarding_may_change && permit.as_ref().is_some_and(|p| p.character_guid == guid) {
        return;
    }
    // The movement's side effects can rewrite the World Session row, so read it again.
    match super::world_session(ctx, guid) {
        Some(current) if current.connection_id == player.connection_id => {
            refresh(ctx, &current, permit);
        }
        _ => refresh_character(ctx, guid),
    }
}

/// Holds the permit while the Character moves freely and withdraws it otherwise.
fn refresh(ctx: &ReducerContext, player: &NativePlayer, permit: Option<NativeMotionPermit>) {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    let permitted = player.teleport.is_none()
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|entity| {
                (!entity.dead || entity.player_flags & GHOST != 0)
                    && entity.movement_flags & ON_TRANSPORT == 0
            })
        && !crate::taxi::is_in_flight(ctx, guid)
        && !crate::spell::is_movement_blocked(ctx, guid);
    let permits = ctx.db.game_native_motion_permit();
    match (permit, permitted) {
        (None, true) => {
            permits.insert(NativeMotionPermit {
                connection_id,
                character_guid: guid,
            });
        }
        (Some(permit), true) if permit.character_guid != guid => {
            permits.connection_id().update(NativeMotionPermit {
                connection_id,
                character_guid: guid,
            });
        }
        (Some(_), false) => {
            permits.connection_id().delete(connection_id);
        }
        _ => {}
    }
}

pub(super) fn withdraw(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_motion_permit()
        .connection_id()
        .delete(connection_id);
}
