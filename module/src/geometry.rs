pub(crate) fn distance_3d(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32) -> f32 {
    let (dx, dy, dz) = (ax - bx, ay - by, az - bz);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

// vmangos Spell::AddUnitTarget: a travelling spell covers at least 5 yd; the time is floored.
pub(crate) fn projectile_travel_ms(distance_yd: f32, speed_yps: f32) -> u32 {
    if speed_yps <= 0.0 {
        return 0;
    }
    (distance_yd.max(5.0) / speed_yps * 1000.0).floor() as u32
}

// Orientation is radians from +X, increasing counterclockwise toward +Y.
pub(crate) fn is_behind(ax: f32, ay: f32, tx: f32, ty: f32, target_orientation: f32) -> bool {
    let (dx, dy) = (ax - tx, ay - ty);
    if dx == 0.0 && dy == 0.0 {
        return false;
    }
    // The dot product keeps the side boundary symmetric under f32 rounding.
    dx * target_orientation.cos() + dy * target_orientation.sin() <= 0.0
}

// Uses a 180-degree facing arc; vanilla uses roughly 120 degrees.
pub(crate) fn is_facing(ax: f32, ay: f32, attacker_orientation: f32, tx: f32, ty: f32) -> bool {
    let (dx, dy) = (tx - ax, ty - ay);
    if dx == 0.0 && dy == 0.0 {
        return true;
    }
    dx * attacker_orientation.cos() + dy * attacker_orientation.sin() > 0.0
}

/// vmangos `WorldObject::HasInArc`: whether the offset `(dx, dy)` lies within `arc` radians
/// centred on `orientation`.
pub(crate) fn in_arc(orientation: f32, (dx, dy): (f32, f32), arc: f32) -> bool {
    use std::f32::consts::{PI, TAU};
    if arc <= 0.0 {
        return false;
    }
    if arc >= TAU {
        return true;
    }
    let off = (dy.atan2(dx) - orientation + PI).rem_euclid(TAU) - PI;
    off.abs() <= arc / 2.0
}

#[cfg(test)]
mod tests {
    use super::{in_arc, is_behind, projectile_travel_ms};

    #[test]
    fn in_arc_takes_half_the_arc_on_each_side_of_the_facing() {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, PI, TAU};
        let ahead_at = |degrees: f32| {
            let angle = degrees.to_radians();
            (angle.cos(), angle.sin())
        };
        assert!(in_arc(0.0, ahead_at(29.0), FRAC_PI_3));
        assert!(in_arc(0.0, ahead_at(-29.0), FRAC_PI_3));
        assert!(!in_arc(0.0, ahead_at(31.0), FRAC_PI_3));
        assert!(!in_arc(0.0, ahead_at(180.0), FRAC_PI_3));
        assert!(in_arc(PI, ahead_at(-170.0), FRAC_PI_3));
        assert!(in_arc(FRAC_PI_2, ahead_at(100.0), FRAC_PI_3));
        assert!(!in_arc(0.0, ahead_at(0.0), 0.0));
        assert!(in_arc(0.0, ahead_at(180.0), TAU));
    }

    #[test]
    fn is_behind_rear_hemisphere() {
        use std::f32::consts::{FRAC_PI_2, PI};
        assert!(is_behind(-1.0, 0.0, 0.0, 0.0, 0.0));
        assert!(!is_behind(1.0, 0.0, 0.0, 0.0, 0.0));
        assert!(is_behind(0.0, 1.0, 0.0, 0.0, 0.0));
        assert!(is_behind(0.0, -1.0, 0.0, 0.0, 0.0));
        assert!(!is_behind(1.0, 0.5, 0.0, 0.0, 0.0));
        assert!(!is_behind(1.0, -0.5, 0.0, 0.0, 0.0));
        assert!(is_behind(1.0, 0.0, 0.0, 0.0, PI));
        assert!(!is_behind(-1.0, 0.0, 0.0, 0.0, PI));
        assert!(is_behind(1.0, 0.0, 0.0, 0.0, -PI));
        assert!(is_behind(0.0, -1.0, 0.0, 0.0, FRAC_PI_2));
        assert!(!is_behind(0.0, 1.0, 0.0, 0.0, FRAC_PI_2));
        assert!(!is_behind(0.0, 0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn projectile_travel_ms_scales_distance_over_speed() {
        assert_eq!(projectile_travel_ms(21.0, 21.0), 1000);
        assert_eq!(projectile_travel_ms(10.0, 20.0), 500);
        assert_eq!(projectile_travel_ms(30.0, 0.0), 0);
        assert_eq!(projectile_travel_ms(30.0, -1.0), 0);
    }

    #[test]
    fn projectile_travel_ms_floors_and_never_covers_less_than_5_yards() {
        assert_eq!(projectile_travel_ms(10.0, 24.0), 416);
        assert_eq!(projectile_travel_ms(3.0, 40.0), 125);
        assert_eq!(projectile_travel_ms(0.0, 20.0), 250);
    }
}

#[cfg(test)]
mod facing_tests {
    use super::is_facing;
    use std::f32::consts::PI;

    #[test]
    fn front_and_behind_at_the_cardinal_orientations() {
        assert!(is_facing(0.0, 0.0, 0.0, 5.0, 0.0));
        assert!(!is_facing(0.0, 0.0, 0.0, -5.0, 0.0));
        assert!(is_facing(0.0, 0.0, PI, -5.0, 0.0));
        assert!(!is_facing(0.0, 0.0, PI, 5.0, 0.0));
        assert!(is_facing(0.0, 0.0, PI / 2.0, 0.0, 5.0));
        assert!(!is_facing(0.0, 0.0, PI / 2.0, 0.0, -5.0));
    }

    #[test]
    fn the_90_degree_seam_is_exclusive_and_diagonals_resolve() {
        assert!(!is_facing(0.0, 0.0, 0.0, 0.0, 5.0));
        assert!(!is_facing(0.0, 0.0, 0.0, 0.0, -5.0));
        assert!(is_facing(0.0, 0.0, 0.0, 0.1, 5.0));
        assert!(!is_facing(0.0, 0.0, 0.0, -0.1, 5.0));
    }

    #[test]
    fn wrapped_and_negative_orientations_behave() {
        assert!(is_facing(0.0, 0.0, 2.0 * PI, 5.0, 0.001));
        assert!(is_facing(0.0, 0.0, -PI / 2.0, 0.0, -5.0));
        assert!(!is_facing(0.0, 0.0, -PI / 2.0, 0.0, 5.0));
    }

    #[test]
    fn coincident_points_always_face() {
        assert!(is_facing(3.0, -4.0, 1.234, 3.0, -4.0));
    }
}
