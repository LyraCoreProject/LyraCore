use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use lyracore_shared::movement_flags::{BACKWARD, FORWARD, MASK_MOVING, WALK_MODE};
use spacetimedb::{ReducerContext, Timestamp};

use crate::creatures::catalogue::{game_display_combat_reach, DisplayCombatReach};
use crate::creatures::tick::CreatureSpline;
use crate::outside_writes::Remembered;
use crate::world::Position;
use crate::WorldEntity;

// vmangos DEFAULT_COMBAT_REACH, BASE_MELEERANGE_OFFSET, ATTACK_DISTANCE and LEEWAY_BONUS_RANGE.
pub(crate) const DEFAULT_COMBAT_REACH_YD: f32 = 1.5;
const BASE_MELEERANGE_OFFSET_YD: f32 = 4.0 / 3.0;
pub(crate) const MELEE_REACH_FLOOR_YD: f32 = 5.0;
pub(crate) const LEEWAY_BONUS_YD: f32 = 2.66;
// UNIT_DEFAULT_MELEE_Z_LIMIT; vmangos compares it with the squared height difference.
const MELEE_Z_LIMIT_SQ: f32 = 36.0;
// Deliberate Deviation `moving_character_reach_floor`, conformance/features/combat/auto_attack.toml
const CHARACTER_PURSUIT_REACH_YD: f32 = 9.0;

/// One side of a Melee Reach test.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct MeleeBody {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub combat_reach: f32,
    pub is_character: bool,
    pub moving: bool,
}

impl MeleeBody {
    pub(crate) fn of(ctx: &ReducerContext, unit: &WorldEntity) -> Self {
        Self::on_leg(ctx, unit, CreatureSpline::find(ctx, unit.guid))
    }

    /// The unit's body when the caller already read its leg row.
    pub(crate) fn on_leg(
        ctx: &ReducerContext,
        unit: &WorldEntity,
        leg: Option<Rc<CreatureSpline>>,
    ) -> Self {
        place_on_leg(
            unit,
            leg.as_deref(),
            crate::time::now_micros(ctx),
            combat_reach(ctx, unit),
        )
        .body
    }
}

pub(crate) struct Placed {
    pub body: MeleeBody,
    pub at: Position,
    pub in_flight: bool,
}

pub(crate) fn placed(ctx: &ReducerContext, unit: &WorldEntity) -> Placed {
    let leg = CreatureSpline::find(ctx, unit.guid);
    place_on_leg(
        unit,
        leg.as_deref(),
        crate::time::now_micros(ctx),
        combat_reach(ctx, unit),
    )
}

fn place_on_leg(
    unit: &WorldEntity,
    leg: Option<&CreatureSpline>,
    now_micros: u64,
    combat_reach: f32,
) -> Placed {
    let at = crate::world::position_on_leg(unit, leg, now_micros);
    let in_flight = crate::world::leg_in_flight(unit, leg, now_micros);
    let moving = if unit.is_player() {
        moving_without_walking(unit.movement_flags)
    } else {
        in_flight && leg.is_some_and(|s| s.run)
    };
    Placed {
        body: MeleeBody {
            x: at.x,
            y: at.y,
            z: at.z,
            combat_reach,
            is_character: unit.is_player(),
            moving,
        },
        at,
        in_flight,
    }
}

/// vmangos `WorldObject::IsMovingButNotWalking`: a moving flag, and neither walk mode nor backward.
pub(crate) const fn moving_without_walking(movement_flags: u32) -> bool {
    movement_flags & MASK_MOVING != 0 && movement_flags & (WALK_MODE | BACKWARD) == 0
}

/// The leg’s gait alone does not establish whether it has landed.
pub(crate) const fn leg_movement_flags(dur_ms: u32, run: bool) -> u32 {
    match (dur_ms > 0, run) {
        (false, _) => 0,
        (true, true) => FORWARD,
        (true, false) => FORWARD | WALK_MODE,
    }
}

thread_local! {
    static DISPLAYS: RefCell<Remembered<HashMap<u32, DisplayCombatReach>>> = RefCell::default();
}

pub(crate) fn forget_displays(now: Timestamp) {
    DISPLAYS.with_borrow_mut(|rows| rows.forget(now));
}

pub(crate) fn start_over() {
    DISPLAYS.take();
}

fn read_display(
    now: Timestamp,
    id: u32,
    find: impl FnOnce() -> Option<DisplayCombatReach>,
) -> Option<DisplayCombatReach> {
    DISPLAYS.with_borrow_mut(|held| {
        if !held.can_hold(now) {
            return find();
        }
        let rows = held.read(now, HashMap::new);
        if let Some(row) = rows.get(&id) {
            return Some(*row);
        }
        let row = find()?;
        rows.insert(id, row);
        Some(row)
    })
}

pub(crate) fn display(ctx: &ReducerContext, id: u32) -> Option<DisplayCombatReach> {
    let find = || ctx.db.game_display_combat_reach().display_id().find(id);
    let row = read_display(ctx.timestamp, id, find);
    crate::pass::audit("display reach", || row, find);
    row
}

/// vmangos `GetObjectBoundingRadius`, which `IsWithinDist` adds to a distance for each unit.
pub(crate) fn bounding_radius(ctx: &ReducerContext, unit: &WorldEntity) -> f32 {
    crate::creatures::presentation::model_extents(ctx, unit).bounding_radius
}

/// The display's reach scaled by the unit's scale over the display's (`Unit::UpdateModelData`).
pub(crate) fn combat_reach(ctx: &ReducerContext, unit: &WorldEntity) -> f32 {
    unit_reach_and_scale(ctx, unit).0
}

/// A unit's combat reach, and its scale over its display's, from one read of the display row.
pub(crate) fn unit_reach_and_scale(ctx: &ReducerContext, unit: &WorldEntity) -> (f32, f32) {
    let Some(display) = display(ctx, unit.display_id).filter(|row| row.bounding_radius > 0.0)
    else {
        return (DEFAULT_COMBAT_REACH_YD, 1.0);
    };
    let reach = scaled_reach(&display, unit);
    let scale = if display.combat_reach > 0.0 {
        reach / display.combat_reach
    } else {
        1.0
    };
    (reach, scale)
}

pub(crate) fn collision_height(ctx: &ReducerContext, unit: &WorldEntity) -> f32 {
    display(ctx, unit.display_id)
        .filter(|display| {
            display.display_scale > 0.0 && display.collision_height > 0.0 && unit.scale_x > 0.0
        })
        .map_or(2.0, |display| {
            display.collision_height * (unit.scale_x / display.display_scale)
        })
}

fn scaled_reach(display: &DisplayCombatReach, unit: &WorldEntity) -> f32 {
    let unit_scale = if unit.scale_x > 0.0 {
        unit.scale_x
    } else {
        display.display_scale
    };
    display.combat_reach * unit_scale / display.display_scale
}

/// vmangos `Unit::GetCombatReachToTarget` without leeway, from two combat reaches.
pub(crate) fn standing_reach_yd(a: f32, b: f32) -> f32 {
    (a.max(DEFAULT_COMBAT_REACH_YD) + b.max(DEFAULT_COMBAT_REACH_YD) + BASE_MELEERANGE_OFFSET_YD)
        .max(MELEE_REACH_FLOOR_YD)
}

/// The 2D distance inside which `attacker`'s melee reaches `target`.
pub(crate) fn melee_reach_yd(attacker: &MeleeBody, target: &MeleeBody) -> f32 {
    let reach = standing_reach_yd(attacker.combat_reach, target.combat_reach);
    let leeway = (attacker.is_character || target.is_character) && attacker.moving && target.moving;
    match (leeway, attacker.is_character && !target.is_character) {
        (false, _) => reach,
        (true, false) => reach + LEEWAY_BONUS_YD,
        (true, true) => (reach + LEEWAY_BONUS_YD).max(CHARACTER_PURSUIT_REACH_YD),
    }
}

/// A flat test under 6 yd of height, as vmangos `Unit::CanReachWithMeleeAutoAttackAtPosition`.
pub(crate) fn in_melee_reach(attacker: &MeleeBody, target: &MeleeBody) -> bool {
    let (dx, dy, dz) = (
        attacker.x - target.x,
        attacker.y - target.y,
        attacker.z - target.z,
    );
    let reach = melee_reach_yd(attacker, target);
    dx * dx + dy * dy < reach * reach && dz * dz < MELEE_Z_LIMIT_SQ
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creature(x: f32, combat_reach: f32) -> MeleeBody {
        MeleeBody {
            x,
            y: 0.0,
            z: 0.0,
            combat_reach,
            is_character: false,
            moving: false,
        }
    }

    fn character(x: f32) -> MeleeBody {
        MeleeBody {
            is_character: true,
            ..creature(x, 1.5)
        }
    }

    fn moving(body: MeleeBody) -> MeleeBody {
        MeleeBody {
            moving: true,
            ..body
        }
    }

    fn reach_row(combat_reach: f32, display_scale: f32) -> DisplayCombatReach {
        DisplayCombatReach {
            display_id: 1,
            combat_reach,
            display_scale,
            collision_height: 2.0,
            bounding_radius: 0.389,
            run_speed_rate: 1.0,
            walk_speed_rate: 1.0,
        }
    }

    #[test]
    fn an_sql_edit_changes_the_held_displays_reach_at_the_next_call() {
        let now = Timestamp::UNIX_EPOCH;
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        unit.scale_x = 2.;
        let reach = |yards| {
            scaled_reach(
                &read_display(now, 1, || Some(reach_row(yards, 1.))).unwrap(),
                &unit,
            )
        };
        crate::outside_writes::lyracore_forget();
        assert_eq!(reach(1.5), 3.);
        assert_eq!(reach(4.), 3.);
        crate::outside_writes::lyracore_forget();
        assert_eq!(reach(4.), 8.);
    }

    #[test]
    fn a_failed_import_cannot_leave_a_display_in_the_next_call() {
        let ctx = ReducerContext::__dummy();
        let original = reach_row(1.5, 1.);
        let edited = reach_row(3., 2.);
        crate::outside_writes::lyracore_forget();
        assert_eq!(
            read_display(ctx.timestamp, 1, || Some(original)),
            Some(original)
        );
        crate::aoi::held::forget(&ctx);
        assert_eq!(
            read_display(ctx.timestamp, 1, || Some(edited)),
            Some(edited)
        );
        assert_eq!(
            read_display(ctx.timestamp, 1, || Some(original)),
            Some(original)
        );
    }

    #[test]
    fn a_character_in_a_form_reaches_by_the_form_scale_over_the_form_models_scale() {
        let mut cat = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        cat.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        let cat_model = reach_row(2.0, 1.0);
        cat.scale_x = 1.25;
        assert_eq!(scaled_reach(&cat_model, &cat), 2.5, "no Form");
        cat.scale_x = 1.25 * 0.8;
        let reach = scaled_reach(&cat_model, &cat);
        assert!(
            (reach - 2.0).abs() < 1e-6,
            "Cat Form scales the native scale: {reach}"
        );
    }

    #[test]
    fn a_normal_pair_reaches_five_yards() {
        let reach = melee_reach_yd(&character(0.0), &creature(0.0, 1.5));
        assert_eq!(reach, 5.0, "1.5 + 1.5 + 4/3 yd is under the 5 yd floor");
        assert!(in_melee_reach(&character(0.0), &creature(4.9, 1.5)));
        assert!(!in_melee_reach(&character(0.0), &creature(5.1, 1.5)));
    }

    #[test]
    fn a_large_creature_reaches_past_five_yards() {
        // vmangos creature_display_info_addon display 589 has a combat reach of 10 yd.
        let large = creature(0.0, 10.0);
        let reach = melee_reach_yd(&large, &character(12.0));
        assert!((reach - (10.0 + 1.5 + 4.0 / 3.0)).abs() < 1e-5, "{reach}");
        assert!(in_melee_reach(&large, &character(12.5)));
        assert!(in_melee_reach(&character(12.5), &large));
        assert!(!in_melee_reach(&large, &character(13.0)));
    }

    #[test]
    fn a_reach_under_the_default_counts_as_the_default() {
        assert_eq!(
            melee_reach_yd(&creature(0.0, 0.0), &creature(0.0, 4.0)),
            1.5 + 4.0 + 4.0 / 3.0
        );
    }

    #[test]
    fn the_test_is_flat_under_a_six_yard_height_limit() {
        let attacker = character(0.0);
        let above = |z| MeleeBody {
            z,
            ..creature(3.0, 1.5)
        };
        assert!(in_melee_reach(&attacker, &above(5.9)));
        assert!(!in_melee_reach(&attacker, &above(6.0)));
    }

    #[test]
    fn only_a_unit_moving_without_walking_or_backing_up_gets_leeway() {
        use lyracore_shared::movement_flags::{
            FALLING_FAR, JUMPING, PITCH_DOWN, PITCH_UP, SPLINE_ELEVATION, STRAFE_LEFT,
        };
        let cases = [
            ("standing", 0, false),
            ("walk mode while standing", WALK_MODE, false),
            ("running", FORWARD, true),
            ("strafing", STRAFE_LEFT, true),
            ("jumping", JUMPING, true),
            ("falling far", FALLING_FAR, true),
            ("pitching up", PITCH_UP, true),
            ("pitching down", PITCH_DOWN, true),
            ("on a spline's elevation", SPLINE_ELEVATION, true),
            ("walking", FORWARD | WALK_MODE, false),
            ("backing up", BACKWARD, false),
        ];
        for (case, flags, expected) in cases {
            assert_eq!(moving_without_walking(flags), expected, "{case}");
        }
    }

    #[test]
    fn a_stored_leg_moves_its_creature_and_a_walking_one_walks_it() {
        let cases = [
            ("no leg", 0, true, false),
            ("a parked leg", 0, false, false),
            ("a running leg", 4_000, true, true),
            ("a walking leg", 4_000, false, false),
        ];
        for (case, dur_ms, run, expected) in cases {
            let flags = leg_movement_flags(dur_ms, run);
            assert_eq!(moving_without_walking(flags), expected, "{case}");
        }
    }

    #[test]
    fn a_landed_chaser_loses_leeway_before_its_leg_row_is_removed() {
        let wolf = crate::helpers::tests::entity(lyracore_shared::guid::creature(1, 1), 0, 0, 0, 0);
        let leg = CreatureSpline {
            guid: wolf.guid,
            start_micros: 1_000_000,
            dur_ms: 1_000,
            sx: 0.,
            sy: 0.,
            sz: 0.,
            dx: 7.,
            dy: 0.,
            dz: 0.,
            map_id: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            spline_id: 1,
            run: true,
            cell: wolf.cell,
            facing: false,
            facing_angle: 0.,
            path: None,
            back_off_from: 0,
            inform_point: None,
            flying: false,
            ignore_ground: false,
            scripted_point: false,
            charge_victim: 0,
            walk_speed: 2.5,
        };
        let chaser = |now| place_on_leg(&wolf, Some(&leg), now, 1.5).body;
        let runner = moving(character(13.));
        assert!(in_melee_reach(&chaser(1_999_999), &runner));
        assert_eq!(chaser(2_000_000).x, 7.);
        assert!(!in_melee_reach(&chaser(2_000_000), &runner));
        assert!(in_melee_reach(&chaser(2_100_000), &moving(character(11.9))));
    }

    #[test]
    fn leeway_needs_both_units_moving_and_a_character_in_the_pair() {
        let cases = [
            ("both still", character(0.0), creature(0.0, 1.5), 5.0),
            ("one still", moving(character(0.0)), creature(0.0, 1.5), 5.0),
            (
                "creature at a moving Character",
                moving(creature(0.0, 1.5)),
                moving(character(0.0)),
                5.0 + 2.66,
            ),
            (
                "two creatures",
                moving(creature(0.0, 1.5)),
                moving(creature(0.0, 1.5)),
                5.0,
            ),
            (
                "two moving Characters",
                moving(character(0.0)),
                moving(character(0.0)),
                5.0 + 2.66,
            ),
        ];
        for (case, attacker, target, reach) in cases {
            assert_eq!(melee_reach_yd(&attacker, &target), reach, "{case}");
        }
    }

    #[test]
    fn a_moving_character_covers_the_post_flee_tick_gap_for_a_pinned_chaser() {
        use crate::creatures::MOVE_TICK_SECS;
        use lyracore_shared::constants::speeds::RUN;
        let worst_case_gap = 5.0 + RUN * MOVE_TICK_SECS;
        let reach = melee_reach_yd(&moving(character(0.0)), &moving(creature(0.0, 1.5)));
        assert!(
            reach >= worst_case_gap,
            "reach {reach} yd must cover the worst-case post-flee-tick gap {worst_case_gap} yd"
        );
        let large = melee_reach_yd(&moving(character(0.0)), &moving(creature(0.0, 10.0)));
        assert_eq!(large, 10.0 + 1.5 + 4.0 / 3.0 + 2.66);
    }
}
