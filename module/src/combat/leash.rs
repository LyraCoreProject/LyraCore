use super::reach::bounding_radius;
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

// Creature::IsOutOfThreatArea compares whole seconds strictly, including across the u32 wrap.
pub(super) fn last_protected_ms(now_ms: u64) -> u32 {
    pursuit_deadline_ms((now_ms - now_ms % 1000 + 999) as u32)
}

fn pursuit_deadline_ms(now_ms: u32) -> u32 {
    now_ms.wrapping_add(PURSUIT_WINDOW_MS).max(1)
}

pub(crate) fn expired(now: u32, deadline: u32) -> bool {
    deadline != 0 && now.wrapping_sub(deadline) as i32 > 0
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum LeashAction {
    Seed,
    Evade,
    SelectVictim,
}

pub(super) fn check_pursuit(
    now: u32,
    deadline: u32,
    direct: bool,
    outside: impl FnOnce() -> bool,
) -> Option<LeashAction> {
    if (deadline != 0 && !expired(now, deadline)) || !outside() {
        return None;
    }
    Some(if deadline == 0 {
        LeashAction::Seed
    } else if direct {
        LeashAction::Evade
    } else {
        LeashAction::SelectVictim
    })
}

// Creature::Update samples UNIT_STATE_NO_FREE_MOVE on each three-second combat pulse.
pub(super) fn refresh_under_control(
    now: u32,
    rout_ends: u32,
    blocked: impl FnOnce() -> bool,
) -> bool {
    crate::creatures::rout_window_open(now, rout_ends) || blocked()
}

fn combat_origin(ctx: &ReducerContext, creature: &WorldEntity) -> Option<world::Position> {
    let Some(start) = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature.guid)
        .and_then(|state| state.combat_start)
    else {
        remember_start(ctx, creature);
        return None;
    };
    Some(world::Position {
        x: start.x,
        y: start.y,
        z: start.z,
        orientation: 0.,
    })
}

// Creature::Update checks this even in a dungeon, independently of pursuit extensions.
pub(super) fn outside_template_leash(ctx: &ReducerContext, creature: &WorldEntity) -> bool {
    let Some(template) = ctx
        .db
        .game_creature_template()
        .entry()
        .find(creature.entry)
        .filter(|t| t.leash_range > 0.)
    else {
        return false;
    };
    combat_origin(ctx, creature).is_some_and(|origin| {
        outside_body(
            origin.dist_sq(&world::position(ctx, creature)),
            template.leash_range,
            bounding_radius(ctx, creature),
        )
    })
}

fn outside_body(distance_sq: f32, range: f32, radius: f32) -> bool {
    distance_sq >= (range + radius).powi(2)
}

// The origin and attacker do not move during one ordered threat selection.
pub(crate) fn outside_threat_area<'a>(
    ctx: &'a ReducerContext,
    creature: &'a WorldEntity,
) -> impl Fn(&WorldEntity) -> bool + 'a {
    let origin = if crate::instance::dungeon_row(ctx, creature.map_id).is_some() {
        None
    } else {
        combat_origin(ctx, creature)
    };
    let positions = origin.map(|origin| (origin, world::position(ctx, creature)));
    move |victim: &WorldEntity| {
        positions.is_some_and(|(origin, at)| {
            beyond_threat_area(origin, at, world::position(ctx, victim), || {
                (
                    attack_distance(ctx, creature, victim),
                    bounding_radius(ctx, creature),
                    bounding_radius(ctx, victim),
                )
            })
        })
    }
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
    dimensions: impl FnOnce() -> (f32, f32, f32),
) -> bool {
    // Avoid template, aura and model reads while either center is inside the minimum.
    let creature_sq = origin.dist_sq(&creature);
    let victim_sq = origin.dist_sq(&victim);
    if creature_sq.min(victim_sq) < 50. * 50. {
        return false;
    }
    let (attack, creature_radius, victim_radius) = dimensions();
    let range = (attack * 1.5).max(50.);
    outside_body(creature_sq, range, creature_radius)
        && outside_body(victim_sq, range, victim_radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unextended_pursuit_starts_its_clock_only_outside_the_threat_area() {
        assert_eq!(check_pursuit(10_000, 0, false, || false), None);
        assert_eq!(
            check_pursuit(20_000, 0, false, || true),
            Some(LeashAction::Seed)
        );
    }

    #[test]
    fn an_expired_chase_checks_threat_before_the_next_swing() {
        let deadline = last_protected_ms(10_500);
        assert_eq!(check_pursuit(22_999, deadline, false, || panic!()), None);
        assert_eq!(
            check_pursuit(23_000, deadline, false, || true),
            Some(LeashAction::SelectVictim)
        );
        assert_eq!(
            check_pursuit(23_000, deadline, true, || true),
            Some(LeashAction::Evade)
        );
        assert_eq!(check_pursuit(23_000, deadline, false, || false), None);
    }

    #[test]
    fn control_and_active_flight_extend_pursuit_until_they_end() {
        let now = 12_001;
        assert!(refresh_under_control(now, 0, || true));
        assert!(refresh_under_control(now, now + 1, || panic!()));
        assert!(!refresh_under_control(now, now, || false));
        assert!(!refresh_under_control(now, 0, || false));
        assert!(!expired(now + 12_000, pursuit_deadline_ms(now)));
    }

    #[test]
    fn the_template_leash_uses_the_creature_body_at_the_exact_boundary() {
        assert!(!outside_body(40.49f32.powi(2), 40., 0.5));
        assert!(outside_body(40.5f32.powi(2), 40., 0.5));
    }

    #[test]
    fn either_body_can_keep_the_fight_inside_the_threat_area() {
        let at = |z| world::Position {
            x: 0.,
            y: 0.,
            z,
            orientation: 0.,
        };
        let outside = |a, b| beyond_threat_area(at(0.), at(a), at(b), || (20., 2., 0.5));
        assert!(!outside(51.99, 60.));
        assert!(!outside(60., 50.49));
        assert!(outside(52., 50.5));
    }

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
            || (20., 0., 0.)
        ));
        assert!(beyond_threat_area(start, at(50., 0.), at(0., 50.), || (
            20., 0., 0.
        )));
        assert!(!beyond_threat_area(
            start,
            at(59.999, 0.),
            at(0., 60.),
            || (40., 0., 0.)
        ));
        assert!(beyond_threat_area(start, at(60., 0.), at(0., 60.), || (
            40., 0., 0.
        )));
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
        assert!(beyond_threat_area(at(0.), at(51.), at(80.), || (
            20., 0., 0.
        )));
        assert!(!beyond_threat_area(at(0.), at(51.), at(80.), || (
            45., 0., 0.
        )));
        assert!(beyond_threat_area(at(0.), at(68.), at(80.), || (
            45., 0., 0.
        )));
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
