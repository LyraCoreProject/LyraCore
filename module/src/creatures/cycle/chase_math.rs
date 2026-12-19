//! Movement calculations shared by the initial and subsequent chase decisions.
use super::Point;

/// MoveSpline::CommonInitializer starts at one millisecond and truncates
/// each segment independently, including the vertical distance.
pub(super) fn duration(start: Point, points: &[(f32, f32, f32)], speed: f32) -> u32 {
    deadlines(start, points, speed).last().unwrap_or(1)
}

pub(super) fn deadlines(
    start: Point,
    points: &[(f32, f32, f32)],
    speed: f32,
) -> impl Iterator<Item = u32> + '_ {
    let scale = 1000.0 / speed;
    let mut from = start;
    let mut ms = 1u32;
    points.iter().map(move |&(x, y, z)| {
        let to = Point { x, y, z };
        ms = ms.saturating_add((super::dist_sq(from, to).sqrt() * scale) as u32);
        from = to;
        ms
    })
}

/// Unit::ExtrapolateMovement leads a chase by 200 ms and a follow by 500 ms.
pub(super) fn projection(
    mut at: Point,
    facing: f32,
    flags: u32,
    speed: f32,
    pitch: f32,
    jump: Option<[f32; 4]>,
    t: f32,
) -> (Point, f32) {
    use lyracore_shared::movement_flags as mv;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
    let origin = (at, facing);
    if flags & (mv::ROOT | mv::ON_TRANSPORT | mv::FALLING_FAR | mv::PITCH_UP | mv::PITCH_DOWN) != 0
    {
        return origin;
    }
    let mut heading = facing;
    let strafe = if flags & mv::FORWARD != 0 {
        FRAC_PI_4
    } else {
        FRAC_PI_2
    };
    let angle = if flags & mv::BACKWARD != 0 {
        PI
    } else if flags & mv::STRAFE_LEFT != 0 {
        strafe
    } else if flags & mv::STRAFE_RIGHT != 0 {
        -strafe
    } else {
        0.0
    };
    let direction = facing + angle;
    if flags & mv::JUMPING != 0 {
        let Some([cos, sin, xy, vertical]) = jump else {
            return origin;
        };
        if xy.abs() > 60.15 || vertical.abs() > 60.15 || cos.abs() > 1.0 || sin.abs() > 1.0 {
            return origin;
        }
        at.x += cos * xy * t;
        at.y += sin * xy * t;
        at.z += t * (vertical - 0.5 * 19.291_105 * t);
    } else if flags & mv::STEERING != 0 {
        let (rise, horizontal) = pitch.sin_cos();
        at.z += t * speed * rise;
        if flags & (mv::TURN_LEFT | mv::TURN_RIGHT) != 0 {
            let sign = if flags & mv::TURN_LEFT != 0 {
                1.0
            } else {
                -1.0
            };
            let turn = sign * 0.75 * lyracore_shared::constants::speeds::TURN_RATE * t;
            let radius = sign * 1.295 * speed / PI * horizontal;
            heading += turn;
            at.x += radius * ((direction + turn).sin() - direction.sin());
            at.y += radius * (direction.cos() - (direction + turn).cos());
        } else {
            let (sin, cos) = direction.sin_cos();
            at.x += t * speed * horizontal * cos;
            at.y += t * speed * horizontal * sin;
        }
    }
    if mv::valid_position(at.x, at.y, at.z, heading) {
        (at, heading)
    } else {
        origin
    }
}

/// GetRandomAttackPoint takes the bearing before extrapolating the target.
pub(super) fn contact(owner: Point, actual: Point, future: Point, stop: f32, turn: f32) -> Point {
    let gap = super::dist_sq(owner, future).sqrt();
    if gap <= stop {
        return owner;
    }
    if turn == 0.0 && actual == future {
        let ratio = stop / gap;
        return Point {
            x: future.x + (owner.x - future.x) * ratio,
            y: future.y + (owner.y - future.y) * ratio,
            z: future.z + (owner.z - future.z) * ratio,
        };
    }
    let bearing = (owner.y - actual.y).atan2(owner.x - actual.x) + turn;
    let z = (owner.z - future.z) * stop / gap;
    let horizontal = (stop * stop - z * z).max(0.0).sqrt();
    Point {
        x: future.x + horizontal * bearing.cos(),
        y: future.y + horizontal * bearing.sin(),
        z: future.z + z,
    }
}

/// Route construction samples the ground at terrain intervals. Straight
/// stretches need only their end point; packed offsets round each axis
/// by up to a quarter yard. The caller still checks the entire shortcut.
pub(super) fn straight(from: (f32, f32, f32), points: &[(f32, f32, f32)]) -> bool {
    let Some(&(x, y, z)) = points.last() else {
        return false;
    };
    let (dx, dy, dz) = (x - from.0, y - from.1, z - from.2);
    let length_sq = dx * dx + dy * dy + dz * dz;
    let mut last = 0.0;
    points.iter().all(|&(px, py, pz)| {
        let (a, b, c) = (px - from.0, py - from.1, pz - from.2);
        let t = (a * dx + b * dy + c * dz) / length_sq;
        let forward = t >= last && t <= 1.0;
        last = t;
        forward
            && (a - t * dx).abs() <= 0.25
            && (b - t * dy).abs() <= 0.25
            && (c - t * dz).abs() <= 0.25
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::movement_flags as flags;
    fn predict(at: Point, heading: f32, flags: u32, speed: f32) -> Point {
        projection(at, heading, flags, speed, 0.0, None, 0.2).0
    }
    const HERE: Point = Point {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    #[test]
    fn ground_samples_on_a_line_are_not_extra_spline_segments() {
        let end = (22.5, 0.0, 0.0);
        assert!(straight(
            (0.0, 0.0, 0.0),
            &[(5.25, 0.0, 0.0), (10.5, 0.0, 0.0), end]
        ));
        assert!(!straight((0.0, 0.0, 0.0), &[(5.25, 1.0, 0.0), end]));
        assert!(!straight((0.0, 0.0, 0.0), &[(5.25, 0.0, 1.0), end]));
    }

    #[test]
    fn chase_duration_includes_the_initial_millisecond_and_truncates_each_segment() {
        assert_eq!(duration(HERE, &[(22.5, 0.0, 0.0)], 8.0), 2813);
        assert_eq!(
            duration(HERE, &[(0.0, 0.0, 4.5), (4.5, 0.0, 4.5)], 8.0),
            1125
        );
    }
    #[test]
    fn steady_run_and_sharp_turn_lead_by_two_tenths_along_the_new_heading() {
        let now = Point { x: 20.0, ..HERE };
        let run = predict(now, 0.0, flags::FORWARD, 7.0);
        let turn = predict(now, std::f32::consts::FRAC_PI_2, flags::FORWARD, 7.0);
        assert!((contact(HERE, now, run, 1.5, 0.0).x - 19.9).abs() < 0.001);
        let aim = contact(HERE, now, turn, 1.5, 0.0);
        assert!((aim.x - 18.5).abs() < 0.001 && (aim.y - 1.4).abs() < 0.001);
        assert_eq!(predict(now, 0.0, 0, 7.0), now);
    }
}
