// vmangos World.cpp CreatureFamilyAssistanceRadius default.
pub(super) const ASSIST_RADIUS: f32 = 10.0;

pub(crate) fn hp_pct_below(health: u32, max_health: u32, pct: u32) -> bool {
    health > 0 && (health as u64) * 100 < (max_health as u64) * (pct as u64)
}

// vmangos World.cpp CreatureFamilyFleeDelay, used by Creature::DoFlee.
pub(crate) const SCRIPT_FLEE_MS: u32 = 7_000;

// A cancelled flee stays closed even when the millisecond clock wraps.
pub(crate) const ROUT_SPENT_MS: u32 = 1;

pub(crate) fn rout_window_open(now_ms: u32, rout_ends_ms: u32) -> bool {
    rout_ends_ms > ROUT_SPENT_MS
        && (1..=SCRIPT_FLEE_MS + 2).contains(&rout_ends_ms.wrapping_sub(now_ms))
}

// Reserve both never-started and spent when the millisecond clock wraps.
pub(crate) fn rout_close_ms(now_ms: u32, duration_ms: u32) -> u32 {
    now_ms.wrapping_add(duration_ms).max(ROUT_SPENT_MS + 1)
}

// Creature::Update sets health aura states using strict 6/11/16 percent
// thresholds. Unit::UpdateSpeed takes only the strongest active reduction.
pub(crate) fn wounded_slow_factor(health: u32, max_health: u32) -> f32 {
    if hp_pct_below(health, max_health, 6) {
        0.5
    } else if hp_pct_below(health, max_health, 11) {
        0.6
    } else if hp_pct_below(health, max_health, 16) {
        0.7
    } else {
        1.0
    }
}

const BASE_AGGRO_RADIUS: f32 = 20.0;
const MIN_AGGRO_RADIUS: f32 = 5.0;
const MAX_LEVEL_BONUS: f32 = 25.0;

// Infinite x or y saturates the grid index outside normal active cells.
pub(crate) fn finite_point(x: f32, y: f32, z: f32) -> bool {
    x.is_finite() && y.is_finite() && z.is_finite()
}

pub(crate) fn is_aggro_candidate(dead: bool, godmode: bool, taxi_flying: bool) -> bool {
    !dead && !godmode && !taxi_flying
}

pub(crate) fn aggro_radius(
    creature_level: u32,
    player_level: u32,
    template_aggro_range: f32,
    modifiers: f32,
) -> f32 {
    // A zero template field means the default in Module content.
    let base = if template_aggro_range == 0. {
        BASE_AGGRO_RADIUS
    } else {
        template_aggro_range
    };
    let bonus = (creature_level as f32 - player_level as f32).min(MAX_LEVEL_BONUS);
    (base + bonus + modifiers).max(base.min(MIN_AGGRO_RADIUS))
}

pub(crate) const fn combat_active_radius(template_aggro_max: f32) -> f32 {
    let base = if template_aggro_max > BASE_AGGRO_RADIUS {
        template_aggro_max
    } else {
        BASE_AGGRO_RADIUS
    };
    base + MAX_LEVEL_BONUS + ASSIST_RADIUS
}

pub(crate) fn aggro_override_cutoff(visibility_floor: f32) -> u32 {
    let cutoff = visibility_floor - ASSIST_RADIUS - MAX_LEVEL_BONUS;
    if cutoff < 0.0 {
        return 0;
    }
    cutoff.floor() as u32 + 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StealthResponse {
    Detect,
    Alert,
    Ignore,
}

pub(crate) fn stealth_response(
    creature_level: u32,
    target_level: u32,
    detect_bonus: i32,
    stealth: i32,
    front: bool,
    distance: f32,
) -> StealthResponse {
    if distance < 1.5 {
        return StealthResponse::Detect;
    }
    if distance > 30.0 {
        return StealthResponse::Ignore;
    }
    let base = 5.0 / 6.0;
    let per_level = if creature_level > target_level.saturating_add(3) {
        base * 2.0
    } else {
        base
    };
    let skill_diff = creature_level as f32 * 5.0 + detect_bonus as f32 - stealth as f32;
    let mut visible = (base + skill_diff * per_level / 5.0).clamp(0.0, 30.0);
    if !front {
        visible -= 9.0;
    }
    if distance <= visible {
        StealthResponse::Detect
    } else if distance <= visible + 5.0 {
        StealthResponse::Alert
    } else {
        StealthResponse::Ignore
    }
}

pub(crate) fn flee_step(cx: f32, cy: f32, tx: f32, ty: f32, dist: f32) -> (f32, f32) {
    let (dx, dy) = (cx - tx, cy - ty);
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return (cx + dist, cy);
    }
    (cx + dx / len * dist, cy + dy / len * dist)
}

// vmangos FearMovementGenerator::_getPoint takes its first bearing from the caster.
// Once the initial timer passes, the next destination can lie in any direction.
pub(crate) fn feared_flee_step(
    (x, y): (f32, f32),
    source: Option<(f32, f32)>,
    elapsed_micros: u64,
    direction_roll: u32,
    distance_roll: u32,
) -> (f32, f32) {
    use std::f32::consts::{PI, TAU};

    let direction = direction_roll as f32 / u32::MAX as f32;
    let distance = distance_roll as f32 / u32::MAX as f32;
    let (angle, radius) = if elapsed_micros < 2_000_000 {
        let bearing = source
            .map(|(sx, sy)| (x - sx, y - sy))
            .filter(|(dx, dy)| dx * dx + dy * dy > 0.25)
            .map_or(direction * TAU, |(dx, dy)| {
                dy.atan2(dx) + (2.0 * direction - 1.0) * 0.95 * PI
            });
        (bearing, (0.8 + 0.5 * distance) * FLEE_LEG_YD)
    } else {
        (direction * TAU, (0.6 + 0.6 * distance) * 20.0)
    };
    (x + angle.cos() * radius, y + angle.sin() * radius)
}

pub(crate) const CHASE_LEASH_SQ: f32 = combat_active_radius(0.0) * combat_active_radius(0.0);

pub(crate) const FLEE_LEG_YD: f32 = 28.0;

pub(crate) fn spline_t(now_us: u64, start_micros: u64, dur_ms: u32) -> f32 {
    let dur_us = (dur_ms as u64) * 1000;
    if dur_us == 0 {
        return 1.0;
    }
    (now_us.saturating_sub(start_micros) as f32 / dur_us as f32).clamp(0.0, 1.0)
}

pub(crate) const RETURN_LEASH_SQ: f32 = 225.0;

pub(crate) const WANDER_RADIUS: f32 = 6.0;

pub(crate) fn wander_point(
    home_x: f32,
    home_y: f32,
    rand_a: u32,
    rand_b: u32,
    radius: f32,
) -> (f32, f32) {
    let angle = (rand_a as f32 / u32::MAX as f32) * std::f32::consts::TAU;
    let r = (rand_b as f32 / u32::MAX as f32) * radius;
    (home_x + r * angle.cos(), home_y + r * angle.sin())
}

/// The longest leg or wait. The World Source has waits of up to an hour. An end that nobody cleared
/// looks unfinished again for this long at the close of each 49.7-day clock turn.
pub(crate) const LONGEST_LEG_MS: u32 = 12 * 60 * 60 * 1000;

/// Whether a leg or wait still runs. The clock wraps, so an end that is too far ahead lies in the
/// past, and zero is no leg.
pub(crate) fn leg_in_flight(now_ms: u32, leg_ends_ms: u32) -> bool {
    leg_ends_ms != 0 && (1..=LONGEST_LEG_MS).contains(&leg_ends_ms.wrapping_sub(now_ms))
}

/// The end of a wait whose length comes from content, never zero.
pub(crate) fn wait_ends_ms(now_ms: u32, wait_ms: u32) -> u32 {
    now_ms.wrapping_add(wait_ms.min(LONGEST_LEG_MS)).max(1)
}

fn leg_duration_ms(from: (f32, f32), to: (f32, f32), speed: f32) -> u32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    ((dx * dx + dy * dy).sqrt() / speed * 1000.0) as u32
}

pub(crate) fn leg_toward(from: (f32, f32), to: (f32, f32), speed: f32) -> Option<(f32, f32, u32)> {
    if to == from {
        return None;
    }
    Some((to.0, to.1, leg_duration_ms(from, to, speed)))
}

pub(crate) fn next_waypoint_idx(cur_idx: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (cur_idx + 1) % len
    }
}

pub(crate) fn nearest_waypoint_idx(cx: f32, cy: f32, pts: &[(f32, f32)]) -> usize {
    pts.iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let da = (a.0 - cx).powi(2) + (a.1 - cy).powi(2);
            let db = (b.0 - cx).powi(2) + (b.1 - cy).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creatures::tick::cadence::MOVE_TICK_SECS;
    use lyracore_shared::constants;
    use lyracore_shared::movement_path::chase_step;

    #[test]
    fn hp_pct_below_requires_life_and_a_strict_threshold() {
        assert!(hp_pct_below(49, 100, 50));
        assert!(!hp_pct_below(50, 100, 50));
        assert!(!hp_pct_below(80, 100, 50));
        assert!(!hp_pct_below(0, 100, 50));
    }

    #[test]
    fn hp_pct_below_widens_products_past_u32_overflow_boundary() {
        const LAST_SAFE_TIMES_100: u32 = u32::MAX / 100;
        assert!(!hp_pct_below(LAST_SAFE_TIMES_100, LAST_SAFE_TIMES_100, 50));
        assert!(!hp_pct_below(
            LAST_SAFE_TIMES_100 + 1,
            LAST_SAFE_TIMES_100 + 1,
            50,
        ));

        assert!(!hp_pct_below(u32::MAX, u32::MAX, 50));
        assert!(hp_pct_below(u32::MAX / 10, u32::MAX, 50));
    }

    #[test]
    fn aggro_modifiers_and_level_apply_before_the_floor_even_on_tuned_templates() {
        assert_eq!(aggro_radius(10, 10, 0., 0.0), 20.0);
        assert_eq!(aggro_radius(10, 10, 17.25, 0.), 17.25);
        assert_eq!(aggro_radius(99, 10, 0., 0.0), 45.0);
        assert_eq!(aggro_radius(1, 60, 0., 0.0), 5.0);
        assert_eq!(aggro_radius(13, 10, 8., 2.0), 13.0);
        assert_eq!(aggro_radius(10, 10, 3., -20.0), 3.0);
        assert_eq!(aggro_radius(10, 10, 20., -20.0), 5.0);
    }

    #[test]
    fn aggro_override_cutoff_is_exactly_the_overrides_that_can_beat_the_visibility_floor() {
        let floor = lyracore_shared::spatial::BOX_HALF_SPAN as f32
            * lyracore_shared::spatial::GRID_CELL_SIZE;
        let cutoff = aggro_override_cutoff(floor);
        assert_eq!(
            cutoff, 66,
            "100yd floor − 10yd assist margin − 25yd level bonus"
        );
        for t in 0..200u32 {
            let beats_floor = combat_active_radius(t as f32) > floor;
            assert_eq!(
                beats_floor,
                t >= cutoff,
                "override {t}: cutoff must agree with the real radius comparison"
            );
        }
        assert_eq!(aggro_override_cutoff(ASSIST_RADIUS - 1.0), 0);
    }

    #[test]
    fn a_creature_displaced_far_from_home_steps_all_the_way_back() {
        let (home_x, home_y) = (-100.0_f32, 250.0_f32);
        let step = constants::speeds::RUN * MOVE_TICK_SECS;
        let start = 300.0_f32;
        let dist_sq = |p: (f32, f32)| (p.0 - home_x).powi(2) + (p.1 - home_y).powi(2);
        let mut pos = (home_x + start, home_y);
        let mut prev_sq = dist_sq(pos);
        let mut ticks = 0u32;
        while dist_sq(pos) > RETURN_LEASH_SQ {
            let next = chase_step(pos.0, pos.1, home_x, home_y, step, 0.0);
            assert_ne!(next, pos, "return stalled after {ticks} ticks");
            pos = next;
            let now_sq = dist_sq(pos);
            assert!(now_sq < prev_sq, "step {ticks} did not close the gap");
            prev_sq = now_sq;
            ticks += 1;
            assert!(ticks < 10_000, "no arrival from {start} yd out");
        }
        assert_eq!(ticks, 82, "(300 - 15) yd at 3.5 yd per tick");
    }

    #[test]
    fn stealth_collision_skill_scaling_rear_penalty_and_alert_edges() {
        use StealthResponse::*;
        assert_eq!(stealth_response(1, 60, 0, 300, false, 1.49), Detect);
        assert_eq!(stealth_response(1, 60, 0, 300, false, 1.5), Ignore);
        assert_eq!(stealth_response(4, 1, 0, 5, true, 3.3), Detect);
        assert_eq!(stealth_response(4, 1, 0, 5, true, 3.4), Alert);
        assert_eq!(stealth_response(5, 1, 0, 5, true, 7.5), Detect);
        assert_eq!(stealth_response(10, 10, 1, 45, true, 1.8), Detect);
        assert_eq!(stealth_response(60, 1, 0, 5, false, 21.0), Detect);
        assert_eq!(stealth_response(60, 1, 0, 5, false, 26.0), Alert);
        assert_eq!(stealth_response(60, 1, 0, 5, false, 26.01), Ignore);
        assert_eq!(stealth_response(60, 1, 0, 5, true, 30.01), Ignore);
    }

    #[test]
    fn flee_step_runs_away_from_target() {
        let (x, y) = flee_step(10.0, 0.0, 0.0, 0.0, 12.0);
        assert!((x - 22.0).abs() < 0.01, "x {x} expected ~22.0");
        assert!((y - 0.0).abs() < 0.01, "y {y} expected ~0.0");

        let (x, y) = flee_step(5.0, 5.0, 5.0, 5.0, 12.0);
        assert!(
            x.is_finite() && y.is_finite(),
            "fallback must be finite, got ({x},{y})"
        );
        let d = ((x - 5.0).powi(2) + (y - 5.0).powi(2)).sqrt();
        assert!(
            (d - 12.0).abs() < 0.01,
            "fallback distance {d} expected ~12.0"
        );
    }

    #[test]
    fn fear_changes_radius_and_drops_the_caster_bearing_at_two_seconds() {
        let step =
            |age, roll| feared_flee_step((0.0, 0.0), Some((-5.0, 0.0)), age, u32::MAX / 2, roll);
        assert!((step(1_999_999, 0).0 - 22.4).abs() < 0.001);
        assert!((step(1_999_999, u32::MAX).0 - 36.4).abs() < 0.001);
        assert!((step(2_000_000, 0).0 + 12.0).abs() < 0.001);
        assert!((step(2_000_000, u32::MAX).0 + 24.0).abs() < 0.001);
    }

    #[test]
    fn initial_fear_has_a_wide_arc_and_no_preferred_axis_without_a_bearing() {
        let step = |source| feared_flee_step((0.0, 0.0), source, 0, 0, 0);
        let (x, y) = step(Some((-5.0, 0.0)));
        assert!(x < -22.0 && y < -3.0);
        assert_eq!(step(None), step(Some((0.5, 0.0))));
        assert_eq!(step(None), step(Some((0.0, 0.0))));
    }

    #[test]
    fn wander_point_stays_within_radius_of_home() {
        let (hx, hy) = (-100.0_f32, 250.0_f32);
        let radius = WANDER_RADIUS;
        let eps = 1e-3;
        let rolls = [
            (0u32, 0u32),
            (u32::MAX, u32::MAX),
            (u32::MAX / 2, u32::MAX / 4),
            (1, u32::MAX),
            (u32::MAX, 1),
            (123_456_789, 987_654_321),
            (0xDEAD_BEEF, 0x1234_5678),
            (u32::MAX / 3, u32::MAX / 7),
        ];
        for (ra, rb) in rolls {
            let (px, py) = wander_point(hx, hy, ra, rb, radius);
            let d = ((px - hx).powi(2) + (py - hy).powi(2)).sqrt();
            assert!(
                d <= radius + eps,
                "wander dist {d} exceeds radius {radius} for rolls ({ra},{rb}) → ({px},{py})"
            );
            assert!(
                px.is_finite() && py.is_finite(),
                "non-finite point for rolls ({ra},{rb})"
            );
        }
        let (px, py) = wander_point(hx, hy, 9999, 0, radius);
        assert!(
            (px - hx).abs() < eps && (py - hy).abs() < eps,
            "rand_b 0 must land on home"
        );
        let (px, py) = wander_point(hx, hy, 0, u32::MAX, radius);
        let d = ((px - hx).powi(2) + (py - hy).powi(2)).sqrt();
        assert!(
            (d - radius).abs() < eps,
            "max rand_b should sit on the rim, dist {d} vs {radius}"
        );
    }

    #[test]
    fn wounded_slow_factor_steps_at_the_health_aura_boundaries() {
        for (health, factor) in [
            (59, 0.5),
            (60, 0.6),
            (109, 0.6),
            (110, 0.7),
            (159, 0.7),
            (160, 1.0),
        ] {
            assert_eq!(wounded_slow_factor(health, 1000), factor);
        }
        assert_eq!(wounded_slow_factor(0, 0), 1.0);
    }

    #[test]
    fn spline_t_interpolates_and_clamps() {
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(approx(spline_t(0, 0, 1000), 0.0));
        assert!(approx(spline_t(250_000, 0, 1000), 0.25));
        assert!(approx(spline_t(500_000, 0, 1000), 0.5));
        assert!(approx(spline_t(1_000_000, 0, 1000), 1.0));
        assert!(approx(spline_t(2_000_000, 0, 1000), 1.0));
        assert!(approx(spline_t(0, 500_000, 1000), 0.0));
        assert!(approx(spline_t(0, 0, 0), 1.0));
        let t = spline_t(250_000, 0, 1000);
        assert!(approx(0.0 + (10.0 - 0.0) * t, 2.5));
    }

    #[test]
    fn chase_step_at_tick_scale_glues_to_a_fleeing_target() {
        let run = constants::speeds::RUN * MOVE_TICK_SECS;
        let (x, _) = chase_step(0.0, 0.0, 20.0, 0.0, run, 4.0);
        assert!((x - 3.5).abs() < 0.01, "x {x} expected ~3.5 (RUN*0.5 step)");
        let (mut cx, mut tx) = (0.0f32, 20.0f32);
        for _ in 0..20 {
            cx = chase_step(cx, 0.0, tx, 0.0, run, 4.0).0;
            tx += 0.5;
        }
        assert!(
            tx - cx <= 5.0,
            "should stay glued within ~one leg, gap {}",
            tx - cx
        );
    }

    #[test]
    fn a_rout_window_never_stamps_the_never_started_sentinel() {
        assert_eq!(
            rout_close_ms(50_000, SCRIPT_FLEE_MS),
            50_000 + SCRIPT_FLEE_MS
        );
        let start = u32::MAX - SCRIPT_FLEE_MS + 1;
        let end = rout_close_ms(start, SCRIPT_FLEE_MS);
        assert!(rout_window_open(start, end));
        assert!(!rout_window_open(start, ROUT_SPENT_MS));
        assert!(!rout_window_open(end, end));
    }

    #[test]
    fn a_leg_ends_once_on_the_wrapping_clock() {
        const DAY_MS: u32 = 86_400_000;
        let end = u32::MAX - 5_000;
        assert!(leg_in_flight(end - 1, end));
        for since_ms in [0, 1, 5_000, 5_001, 25 * DAY_MS, 49 * DAY_MS] {
            assert!(
                !leg_in_flight(end.wrapping_add(since_ms), end),
                "{since_ms}"
            );
        }

        let (start, across) = (u32::MAX - 999, 2_000);
        for now in [start, u32::MAX, 0, across - 1] {
            assert!(leg_in_flight(now, across), "{now}");
        }
        assert!(!leg_in_flight(across, across));

        for now in [0, 1, 1 << 31, u32::MAX - 5_000, u32::MAX] {
            assert!(!leg_in_flight(now, 0), "zero is no leg at {now}");
        }
    }

    #[test]
    fn a_wait_ends_inside_the_window_and_never_at_zero() {
        assert_eq!(wait_ends_ms(1_000, 3_597_000), 3_598_000);
        assert_eq!(wait_ends_ms(u32::MAX - 999, 1_000), 1);
        assert!(leg_in_flight(7, wait_ends_ms(7, u32::MAX)));
    }

    #[test]
    fn a_rout_ends_inside_the_pursuit_window() {
        const {
            assert!(SCRIPT_FLEE_MS < crate::combat::PURSUIT_WINDOW_MS);
        }
    }

    #[test]
    fn waypoint_cursor_traverses_in_order() {
        assert_eq!(next_waypoint_idx(0, 4), 1);
        assert_eq!(next_waypoint_idx(2, 4), 3);
        assert_eq!(next_waypoint_idx(3, 4), 0);
        let pts = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (30.0, 0.0)];
        assert_eq!(nearest_waypoint_idx(19.0, 0.0, &pts), 2);
        assert_eq!(nearest_waypoint_idx(-5.0, 0.0, &pts), 0);
        let mut idx = nearest_waypoint_idx(0.0, 0.0, &pts);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..4 {
            seen.insert(idx);
            idx = next_waypoint_idx(idx, pts.len());
        }
        assert_eq!(seen.len(), 4, "ordered traversal visits all waypoints");
    }
}
