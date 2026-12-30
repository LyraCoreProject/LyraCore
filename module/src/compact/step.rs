//! The ordinary move: a Character walks or turns, and nothing else about it has to change.
//! docs/architecture.md#the-ordinary-move

use std::rc::Rc;

use lyracore_protocol::codec::ClientMovement;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::movement_flags::{
    corrected, PITCH_DOWN, PITCH_UP, STEERING, TURN_LEFT, TURN_RIGHT, WALK_MODE,
};
use lyracore_shared::opcodes::movement::{
    MSG_MOVE_FALL_LAND, MSG_MOVE_JUMP, MSG_MOVE_START_SWIM, MSG_MOVE_STOP_SWIM,
};
use spacetimedb::ReducerContext;

use super::special;
use crate::aoi::walk::Walk;
use crate::world::{snapshot_needs_persist, MoveClock, MovementDelta, Position, RelayedMotion};
use crate::WorldEntity;

const PLAIN: u32 = STEERING | TURN_LEFT | TURN_RIGHT | PITCH_UP | PITCH_DOWN | WALK_MODE;

/// All that an ordinary move changes, known before the first write.
struct Step {
    old: Rc<WorldEntity>,
    new: Rc<WorldEntity>,
    /// A short heartbeat leaves the row as it is.
    writes: bool,
    walk: Option<Walk>,
}

/// Whether the move was ordinary and is done. If not, nothing has happened yet.
pub(crate) fn take(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u16,
    movement: &ClientMovement,
    relay: Option<&RelayedMotion<'_>>,
) -> bool {
    let Some(step) = Step::plan(ctx, guid, opcode, movement) else {
        return false;
    };
    #[cfg(feature = "conformance_test_fixture")]
    if step.new.last_move_ms.is_multiple_of(2) {
        audit::run_the_rules(ctx, &step, opcode, movement, relay);
        return true;
    }
    let _reads = crate::pass::hold_reads();
    step.run(ctx);
    if let Some(relay) = relay {
        crate::native::visibility::motion(ctx, guid, opcode, relay);
    }
    true
}

/// What the row alone says.
fn is_ordinary(unit: &WorldEntity) -> bool {
    use player_flags::{CONTESTED_PVP, GHOST};
    unit.is_player()
        && unit.simulation_indexed
        && !unit.dead
        && !unit.is_flying()
        && unit.emote_state == 0
        && unit.owner_guid == 0
        && unit.movement_flags & !PLAIN == 0
        && unit.unit_flags & unit_flags::POSSESSED == 0
        && unit.player_flags & (CONTESTED_PVP | GHOST) == 0
        && (unit.instance_id == 0
            || lyracore_shared::battleground::kind_of_map(unit.map_id).is_none())
}

impl Step {
    fn plan(
        ctx: &ReducerContext,
        guid: u64,
        opcode: u16,
        movement: &ClientMovement,
    ) -> Option<Self> {
        let info = movement.info();
        let at = Position {
            x: info.position.x,
            y: info.position.y,
            z: info.position.z,
            orientation: info.orientation,
        };
        let ends_a_state = matches!(
            opcode.into(),
            MSG_MOVE_FALL_LAND | MSG_MOVE_JUMP | MSG_MOVE_START_SWIM | MSG_MOVE_STOP_SWIM
        );
        if ends_a_state || movement.flags() & !PLAIN != 0 || at.z < -500. || !super::ready(ctx) {
            return None;
        }
        let old = crate::pass::unit(ctx, guid)?;
        if !is_ordinary(&old)
            || !crate::world::valid_movement(old.last_move_ms, movement)
            || !special::is_plain(ctx, guid)
        {
            return None;
        }
        let mut new = (*old).clone();
        let clock = match info.timestamp {
            0 => MoveClock::Unchanged,
            ms => MoveClock::At(ms),
        };
        let crossing = new.place(at.x, at.y, at.z, clock);
        new.orientation = at.orientation;
        new.movement_flags = corrected(movement.flags());
        new.movement_received_micros = crate::time::now_micros(ctx);

        let delta = MovementDelta {
            opcode,
            old_x: old.x,
            old_y: old.y,
            old_z: old.z,
            x: at.x,
            y: at.y,
            z: at.z,
            old_move_ms: old.last_move_ms,
            move_time_ms: info.timestamp,
            old_flags: old.movement_flags,
            flags: new.movement_flags,
            fall_time_ms: movement.fall_time_ms(),
        };
        let relocated = (old.x, old.y, old.z) != (at.x, at.y, at.z);
        let second = info.timestamp / 1000 != old.last_move_ms / 1000;
        let enters = relocated || crossing.changed();
        let new_flags = old.movement_flags != new.movement_flags;
        if (enters || second) && !keeps_its_place(ctx, &new, enters, second)
            || (enters || second || new_flags) && in_water(ctx, &new, at)
            || relocated && crate::gameobject::approaches(ctx, &new)
            || delta.moved() && !crate::world::is_plausible(ctx, &new, &delta)
        {
            return None;
        }
        let drift_sq = (at.x - old.x).powi(2) + (at.y - old.y).powi(2) + (at.z - old.z).powi(2);
        let writes = relocated && old.in_combat()
            || snapshot_needs_persist(opcode, crossing.changed(), new_flags, false, drift_sq);
        let new = Rc::new(new);
        let walk = if writes && Walk::is_due(ctx, &old, &new) {
            Some(Walk::plan(ctx, &old, &new, at)?)
        } else {
            None
        };
        Some(Self {
            old,
            new,
            writes,
            walk,
        })
    }

    fn run(self, ctx: &ReducerContext) {
        let mut unit = Rc::unwrap_or_clone(self.new);
        if self.writes {
            unit = unit.walk(ctx);
            if let Some(walk) = self.walk {
                walk.finish(ctx, &unit);
            }
            crate::combat::character_moved(ctx, &self.old, &unit);
        }
        crate::world::remember_safe_position(ctx, &unit);
    }
}

/// Whether the area, the zone, the rest and the PvP state stay as they are.
fn keeps_its_place(ctx: &ReducerContext, unit: &WorldEntity, enters: bool, second: bool) -> bool {
    let area = crate::terrain::area_at_height(ctx, unit.map_id, unit.x, unit.y, unit.z);
    let entered = area.as_deref().filter(|_| enters);
    entered.is_none_or(|area| {
        crate::terrain::zone_of(area) == unit.zone_id
            && crate::exploration::is_known(ctx, unit.guid, area)
    }) && (!second || crate::rest::is_settled(ctx, unit, area.as_deref()))
}

fn in_water(ctx: &ReducerContext, unit: &WorldEntity, at: Position) -> bool {
    crate::fatigue::feels_fatigue(unit) && crate::terrain::liquid_at(ctx, unit.map_id, at).is_some()
}

/// Every second ordinary move of a fixture build runs all rules, and they must do what the plan says.
/// The other half runs the plan.
#[cfg(feature = "conformance_test_fixture")]
mod audit {
    use super::*;

    pub(super) fn run_the_rules(
        ctx: &ReducerContext,
        step: &Step,
        opcode: u16,
        movement: &ClientMovement,
        relay: Option<&RelayedMotion<'_>>,
    ) {
        let guid = step.new.guid;
        let mut grants = crate::aoi::walk::grants_around(ctx, guid);
        if let Some(walk) = &step.walk {
            walk.change(guid, &mut grants);
        }
        let relay = relay.map(|relay| RelayedMotion { ..*relay });
        let old = WorldEntity::clone(&step.old);
        crate::world::apply_movement_update(ctx, old, opcode, movement, relay)
            .expect("STEP AUDIT: the rules refuse an ordinary move");
        let row = if step.writes { &step.new } else { &step.old };
        let stored = crate::pass::unit(ctx, guid);
        assert!(
            stored.as_ref() == Some(row),
            "STEP AUDIT: the row of {guid}"
        );
        let after = crate::aoi::walk::grants_around(ctx, guid);
        assert_eq!(after, grants, "STEP AUDIT: the Grants of {guid}");
        let safe = crate::world::safe_position(ctx, guid);
        let at = [step.new.x, step.new.y, step.new.z];
        assert_eq!(safe, Some(at), "STEP AUDIT: the safe place of {guid}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::movement_flags::{FALLING_FAR, ON_TRANSPORT, SWIMMING};

    #[test]
    fn a_state_that_a_move_changes_leaves_the_step() {
        let mut walker = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        walker.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        walker.simulation_indexed = true;
        assert!(is_ordinary(&walker));
        let states: [(&str, fn(&mut WorldEntity)); 11] = [
            ("a creature", |unit| unit.type_mask = 0),
            ("not indexed yet", |unit| unit.simulation_indexed = false),
            ("dead", |unit| unit.dead = true),
            ("a held emote", |unit| unit.emote_state = 1),
            ("owned", |unit| unit.owner_guid = 8),
            ("falling", |unit| unit.movement_flags = FALLING_FAR),
            ("swimming", |unit| unit.movement_flags = SWIMMING),
            ("aboard", |unit| unit.movement_flags = ON_TRANSPORT),
            ("possessed", |unit| unit.unit_flags = unit_flags::POSSESSED),
            ("contested", |unit| {
                unit.player_flags = player_flags::CONTESTED_PVP;
            }),
            ("a ghost", |unit| unit.player_flags = player_flags::GHOST),
        ];
        for (state, set) in states {
            let mut unit = walker.clone();
            set(&mut unit);
            assert!(!is_ordinary(&unit), "{state}");
        }
    }
}
