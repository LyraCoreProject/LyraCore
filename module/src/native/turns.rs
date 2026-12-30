//! The turns that waited in the Native Host, which hands them over before each call.

use lyracore_shared::opcodes::movement::MSG_MOVE_SET_FACING;
use spacetimedb::{log, reducer, ConnectionId, ReducerContext, SpacetimeType};

use super::motion_permit::{game_native_motion_permit, NativeMotionPermit};
use super::{codec, MotionRelay};
use crate::compact::special;
use crate::creatures::tick::game_creature_spline;
use crate::{game_melee_attack, game_world_entity, WorldEntity};

#[derive(SpacetimeType)]
pub struct WaitingTurn {
    connection_id: ConnectionId,
    movement_info: Vec<u8>,
    /// The last sample before the turn, if this player makes a request now. The request goes by the place
    /// of the turn too, and an earlier call can have brought only the facing.
    sample: Option<Sample>,
}

#[derive(SpacetimeType)]
pub struct Sample {
    x: f32,
    y: f32,
}

/// The call that these turns waited for follows in this transaction.
#[reducer]
pub fn native_world_turns(ctx: &ReducerContext, turns: Vec<WaitingTurn>) -> Result<(), String> {
    if !crate::helpers::called_by_host(ctx) {
        return Err("only the Host hands over turns".into());
    }
    crate::compact::ready(ctx);
    for turn in turns {
        turn.apply(ctx);
    }
    Ok(())
}

impl WaitingTurn {
    #[expect(
        clippy::disallowed_fields,
        reason = "a player without a leg stands at the stored position"
    )]
    fn apply(self, ctx: &ReducerContext) {
        let Self {
            connection_id,
            movement_info,
            sample,
        } = self;
        let walker = walker(ctx, connection_id);
        if let Some(Sample { x, y }) = sample {
            // Anywhere else, the server has moved the Character since.
            if !walker.is_some_and(|(_, unit)| (unit.x, unit.y) == (x, y)) {
                return;
            }
        } else if let Some((_, mut unit)) =
            walker.filter(|(permit, unit)| permit.turns_wait && !acts(ctx, unit))
        {
            if let Ok(movement) = codec::ClientMovement::decode(&movement_info) {
                unit.orientation = movement.info().orientation;
                unit.update(ctx);
            }
            return;
        }
        // Its place counts too, so this is the turn as it came. A session that ended meanwhile refuses it.
        let turn = super::receive(
            ctx,
            connection_id,
            MotionRelay::Host,
            MSG_MOVE_SET_FACING,
            movement_info,
        );
        if turn.is_err() {
            log::debug!("a turn of {connection_id} came too late");
        }
    }
}

/// The unit that only its player moves. A leg that has ended still holds the facing of the unit, until
/// the client's next report drops it.
fn walker(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
) -> Option<(NativeMotionPermit, WorldEntity)> {
    let permits = ctx.db.game_native_motion_permit().connection_id();
    let permit = permits.find(connection_id)?;
    let unit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(permit.character_guid)?;
    let legs = ctx.db.game_creature_spline().guid();
    let led = special::ask(ctx, unit.guid, special::LEG, || {
        legs.find(unit.guid).is_some()
    });
    (!led).then_some((permit, unit))
}

/// A swing and a pet go by the place and the facing together.
fn acts(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let attacks = ctx.db.game_melee_attack().attacker_guid();
    let pets = ctx.db.game_world_entity().by_owner_guid();
    unit.in_combat()
        || attacks.find(unit.guid).is_some()
        || special::ask(ctx, unit.guid, special::PET, || {
            pets.filter(unit.guid).next().is_some()
        })
}
