use super::{Position, WorldEntity};
use spacetimedb::ReducerContext;

/// A position around a unit or object, with the requested space between model edges.
pub(crate) fn near_point(
    ctx: &ReducerContext,
    center: u64,
    at: Position,
    radius: f32,
    searcher: &WorldEntity,
    gap: f32,
) -> (f32, f32, f32) {
    near_point_with(ctx, center, at, radius, searcher, gap, |offset, radii| {
        let (sin, cos) = (at.orientation + offset).sin_cos();
        (at.x + (gap + radii) * cos, at.y + (gap + radii) * sin)
    })
}

fn near_point_with(
    ctx: &ReducerContext,
    center: u64,
    at: Position,
    radius: f32,
    searcher: &WorldEntity,
    gap: f32,
    point: impl Fn(f32, f32) -> (f32, f32),
) -> (f32, f32, f32) {
    let searcher_radius = crate::combat::reach::bounding_radius(ctx, searcher);
    let distance = gap + searcher_radius;
    let outer = distance + 2.0 * radius;
    let mut occupied = Vec::new();
    for unit in crate::helpers::entities_near(
        ctx,
        searcher.map_id,
        searcher.instance_id,
        at.x,
        at.y,
        outer,
    ) {
        use crate::creatures::tick::game_creature_spline;
        if unit.guid == center || unit.guid == searcher.guid {
            continue;
        }
        let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        if !unit.is_player()
            && !unit.dead
            && crate::world::moving_leg(&unit, leg.as_ref()).is_some()
        {
            continue;
        }
        let pos = crate::world::position_on_leg(&unit, leg.as_ref(), crate::time::now_micros(ctx));
        let range = at.dist_2d_sq(&pos).sqrt();
        if (distance..=outer).contains(&range) {
            let angle = (pos.y - at.y).atan2(pos.x - at.x) - at.orientation;
            let other = crate::combat::reach::bounding_radius(ctx, &unit);
            let width = (distance / (range + radius + other)).acos();
            occupied.push((angle.sin().atan2(angle.cos()), width));
        }
    }
    let height =
        |x, y| crate::terrain::snap_z(ctx, searcher.map_id, searcher.instance_id, x, y, at.z);
    let (x, y) = arrival_point(point, gap, radius, searcher_radius, &occupied, |x, y| {
        crate::nav::has_los(
            ctx,
            searcher.map_id,
            searcher.instance_id,
            at.point(),
            (x, y, height(x, y)),
        )
    });
    (x, y, height(x, y))
}

/// WorldObject::GetNearPointAroundPosition tests the original point first. Its
/// alternate points omit the searcher's radius and its final fallback is the original.
fn arrival_point(
    point: impl Fn(f32, f32) -> (f32, f32),
    gap: f32,
    center_radius: f32,
    searcher_radius: f32,
    occupied: &[(f32, f32)],
    visible: impl Fn(f32, f32) -> bool,
) -> (f32, f32) {
    use std::f32::consts::{PI, TAU};

    let original = point(0.0, center_radius + searcher_radius);
    let free = |offset: f32| {
        occupied.iter().all(|&(angle, width)| {
            let difference = (angle - offset).abs();
            difference.min(TAU - difference) >= width
        })
    };
    if free(0.0) && visible(original.0, original.1) {
        return original;
    }
    // ObjectPosSelector::FirstAngle prefers the empty side of a single obstruction.
    if let &[(angle, width)] = occupied {
        let offset = if angle >= 0.0 {
            angle - width
        } else {
            angle + width
        };
        let candidate = point(offset, center_radius);
        if visible(candidate.0, candidate.1) {
            return candidate;
        }
    }
    let distance = gap + searcher_radius;
    let size = if center_radius > 0.0 {
        center_radius
    } else {
        0.389
    };
    let step = (distance / (distance + 2.0 * size)).acos();
    for n in 1..=64 {
        let angle = n as f32 * step;
        if angle > PI {
            break;
        }
        for offset in [angle, -angle] {
            let candidate = point(offset, center_radius);
            if free(offset) && visible(candidate.0, candidate.1) {
                return candidate;
            }
        }
    }
    original
}

#[test]
fn vacuum_avoids_occupied_and_hidden_angles_then_falls_back_to_the_original() {
    let point = |angle: f32, radii: f32| ((2.0 + radii) * angle.cos(), (2.0 + radii) * angle.sin());
    let occupied = [(0.0, 0.7)];
    let alternative = arrival_point(point, 2.0, 1.0, 0.5, &occupied, |_, y| y > 0.0);
    assert!(alternative.1 > 0.0);
    assert!((alternative.0.hypot(alternative.1) - 3.0).abs() < 0.001);
    assert_eq!(
        arrival_point(point, 2.0, 1.0, 0.5, &occupied, |_, _| false),
        (3.5, 0.0)
    );
}

#[test]
fn a_summon_uses_both_radii_along_the_facing_and_avoids_occupied_landings() {
    let point = |offset: f32, radii: f32| {
        let (sin, cos) = (std::f32::consts::FRAC_PI_2 + offset).sin_cos();
        (10.0 + radii * cos, 20.0 + radii * sin)
    };
    let landing = |occupied: &[(f32, f32)]| {
        arrival_point(point, 0.0, 0.388_888_9, 1.5, occupied, |_, _| true)
    };
    let (x, y) = landing(&[]);
    assert!((x - 10.0).abs() < 1e-4 && (y - 21.888_89).abs() < 1e-4);
    let (x, y) = landing(&[(0.0, 0.7)]);
    assert!(x > 10.0);
    assert!(((x - 10.0).hypot(y - 20.0) - 0.388_888_9).abs() < 1e-4);
}
