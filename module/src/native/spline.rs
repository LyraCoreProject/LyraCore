//! The controller may finish only the newest spline sent for its mover.
use lyracore_protocol::codec::ClientMovement;
use lyracore_shared::opcodes::movement::{MSG_MOVE_HEARTBEAT, MSG_MOVE_STOP};
use spacetimedb::{ReducerContext, SpacetimeType};

use super::{game_native_player, NativePlayer};

pub(super) const DONE: u32 = 0x02C9;

#[derive(SpacetimeType)]
pub struct PendingSpline {
    pub(super) mover: u64,
    id: u32,
    x: f32,
    y: f32,
    z: f32,
}

pub(super) fn launched(
    ctx: &ReducerContext,
    controller: u64,
    mover: u64,
    id: u32,
    [x, y, z]: [f32; 3],
) {
    if let Some(mut player) = super::world_session(ctx, controller) {
        if player.teleport.is_none() {
            player.pending_spline = Some(PendingSpline { mover, id, x, y, z });
            ctx.db.game_native_player().connection_id().update(player);
        }
    }
}

fn consume(
    pending: &mut Option<PendingSpline>,
    mover: u64,
    id: u32,
    movement: &ClientMovement,
) -> Option<u16> {
    let leg = pending.take_if(|leg| leg.mover == mover && leg.id == id)?;
    // MovementAnticheat::HandleSplineDone consumes even a rejected completion.
    if !lyracore_shared::guid::is_unit(mover) {
        // Player legs and taxi paths are both launched in world coordinates.
        let at = &movement.info().position;
        if (at.x - leg.x).powi(2) + (at.y - leg.y).powi(2) + (at.z - leg.z).powi(2) > 100.0 {
            return None;
        }
    }
    Some(
        if movement.carries(lyracore_shared::movement_flags::MASK_MOVING) {
            MSG_MOVE_HEARTBEAT as u16
        } else {
            MSG_MOVE_STOP as u16
        },
    )
}

pub(super) fn done(
    ctx: &ReducerContext,
    mut player: NativePlayer,
    body: &[u8],
) -> Result<(), String> {
    let Some(leg) = &player.pending_spline else {
        return Ok(());
    };
    // MoveSplineDone::ReadFromWorldPacket reads MovementInfo, spline id and an unused float.
    let (body, tail) = body
        .split_last_chunk::<8>()
        .ok_or("short spline completion")?;
    let id = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let guid = player.character_guid;
    let mover = leg.mover;
    if id != leg.id || !super::motion_permit::is_confirmed_mover(ctx, guid, mover) {
        return Ok(());
    }
    let movement = ClientMovement::decode(body).map_err(|error| error.to_string())?;
    if !crate::world::valid_movement(0, &movement) {
        return Ok(());
    }
    let opcode = consume(&mut player.pending_spline, mover, id, &movement);
    ctx.db.game_native_player().connection_id().update(player);
    if let Some(opcode) = opcode {
        let entity = crate::helpers::live_entity(ctx, mover)?;
        let relay = crate::world::RelayedMotion {
            body,
            sender_guid: guid,
        };
        crate::world::complete_spline(ctx, entity, opcode, &movement, relay)?;
        super::motion_permit::refresh_character(ctx, guid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_mover_spline_finishes_once_and_relays_its_gait() {
        let launch = || {
            Some(PendingSpline {
                mover: 7,
                id: 5,
                x: 10.0,
                y: 0.0,
                z: 0.0,
            })
        };
        let stopped = ClientMovement::from_flags(0);
        let mut pending = launch();
        assert_eq!(consume(&mut pending, 8, 5, &stopped), None);
        assert_eq!(consume(&mut pending, 7, 4, &stopped), None);
        assert_eq!(
            consume(&mut pending, 7, 5, &stopped),
            Some(MSG_MOVE_STOP as u16)
        );
        assert_eq!(consume(&mut pending, 7, 5, &stopped), None);
        let moving = ClientMovement::from_flags(lyracore_shared::movement_flags::FORWARD);
        assert_eq!(
            consume(&mut launch(), 7, 5, &moving),
            Some(MSG_MOVE_HEARTBEAT as u16)
        );
        let mut far = launch();
        far.as_mut().unwrap().z = 1.0;
        assert_eq!(consume(&mut far, 7, 5, &moving), None);
        assert!(far.is_none());
    }
}
