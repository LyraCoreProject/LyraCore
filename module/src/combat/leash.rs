use super::tables::PURSUIT_WINDOW_MS;
use crate::creatures::tick::{game_creature_spline, CreaturePathPoint};
use crate::{game_creature_ai_state, game_creature_template, world, WorldEntity};
use spacetimedb::ReducerContext;

// The start belongs to the fight, even when the creature changes victims.
pub(super) fn remember_start(ctx: &ReducerContext, creature: &WorldEntity) {
    let at = world::position(ctx, creature);
    let interrupted = ctx
        .db
        .game_creature_spline()
        .guid()
        .find(creature.guid)
        .is_some_and(|leg| {
            (leg.path.is_some() || leg.inform_point.is_some() || leg.scripted_point)
                && world::leg_in_flight(creature, Some(&leg), crate::time::now_micros(ctx))
        });
    crate::creatures::eventai::mobility::change_state(ctx, creature.guid, |state| {
        state.combat_start = Some(CreaturePathPoint {
            x: at.x,
            y: at.y,
            z: at.z,
        });
        state.interrupted_route = interrupted;
    });
}

pub(crate) fn pursuit_deadline_ms(now_ms: u32) -> u32 {
    now_ms.wrapping_add(PURSUIT_WINDOW_MS).max(1)
}

pub(super) fn expired(now: u32, deadline: u32) -> bool {
    deadline != 0 && now.wrapping_sub(deadline) as i32 > 0
}

pub(super) fn outside(ctx: &ReducerContext, creature: &WorldEntity, victim: &WorldEntity) -> bool {
    if crate::instance::dungeon_row(ctx, creature.map_id).is_some() {
        return false;
    }
    let Some(start) = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature.guid)
        .and_then(|state| state.combat_start)
    else {
        remember_start(ctx, creature);
        return false;
    };
    let origin = world::Position {
        x: start.x,
        y: start.y,
        z: start.z,
        orientation: 0.,
    };
    beyond_threat_area(
        origin,
        world::position(ctx, creature),
        world::position(ctx, victim),
        || attack_distance(ctx, creature, victim),
    )
}

fn attack_distance(ctx: &ReducerContext, creature: &WorldEntity, victim: &WorldEntity) -> f32 {
    let base = ctx
        .db
        .game_creature_template()
        .entry()
        .find(creature.entry)
        .map_or(0., |t| t.detection_range());
    let level = if victim.owner_guid == 0 {
        victim.level
    } else {
        crate::pass::unit(ctx, victim.owner_guid)
            .filter(|u| u.is_player())
            .map_or(victim.level, |u| u.level)
    };
    use crate::modifiers::{aura_amounts, concealment, detection};
    let modifiers = detection(aura_amounts(ctx, creature.guid), creature.level).0
        + concealment(aura_amounts(ctx, victim.guid)).0;
    crate::creatures::aggro_radius(creature.level, level, base, modifiers)
}

fn beyond_threat_area(
    origin: world::Position,
    creature: world::Position,
    victim: world::Position,
    attack_distance: impl FnOnce() -> f32,
) -> bool {
    // Either unit can keep the fight alive. Delay aura and template reads
    // until both have left the configured minimum threat radius.
    let closest = origin.dist_sq(&creature).min(origin.dist_sq(&victim));
    closest >= 50. * 50. && closest >= (attack_distance() * 1.5).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_threat_boundary_excludes_the_radius_itself_on_either_axis() {
        let at = |x, z| world::Position {
            x,
            y: 0.,
            z,
            orientation: 0.,
        };
        let start = at(0., 0.);
        assert!(!beyond_threat_area(
            start,
            at(50., 0.),
            at(0., 49.999),
            || 20.
        ));
        assert!(beyond_threat_area(start, at(50., 0.), at(0., 50.), || 20.));
        assert!(!beyond_threat_area(
            start,
            at(59.999, 0.),
            at(0., 60.),
            || 40.
        ));
        assert!(beyond_threat_area(start, at(60., 0.), at(0., 60.), || 40.));
    }

    #[test]
    fn threat_area_extends_for_long_sight_and_expires_strictly_after_twelve_seconds() {
        let at = |z| world::Position {
            x: 0.,
            y: 0.,
            z,
            orientation: 0.,
        };
        for (a, b) in [(49., 80.), (80., 49.)] {
            assert!(!beyond_threat_area(at(0.), at(a), at(b), || panic!()));
        }
        assert!(beyond_threat_area(at(0.), at(51.), at(80.), || 20.));
        assert!(!beyond_threat_area(at(0.), at(51.), at(80.), || 45.));
        assert!(beyond_threat_area(at(0.), at(68.), at(80.), || 45.));
        let deadline = pursuit_deadline_ms(50_000);
        assert!(!expired(62_000, deadline));
        assert!(expired(62_001, deadline));
        assert!(!expired(u32::MAX, pursuit_deadline_ms(u32::MAX - 20)));
    }

    #[test]
    fn a_pursuit_deadline_never_stamps_the_never_refreshed_sentinel() {
        assert_eq!(pursuit_deadline_ms(u32::MAX - PURSUIT_WINDOW_MS + 1), 1);
        assert!(!expired(50_000, 0));
    }
}
