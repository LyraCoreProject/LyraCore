//! Map::ScriptCommand_MoveTo. Resolve the destination once, at execution time.
use super::{
    creatures_in_range, next_random, objects_in_range, parse_f32, parse_forced_movement, parse_u32,
    relay_runs, RelayMove, RelaySubject, SearchCenter, OBJECT_RADIUS,
};
use crate::creatures::eventai::{model::PointMove, movement};
use crate::{game_creature_template, game_gameobject, game_world_entity, WorldEntity};
use spacetimedb::ReducerContext;

type Point = (f32, f32, f32);

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoveCoordinates {
    Fixed,
    Offset,
    TowardMover,
    AroundTarget,
    /// IEEE bits of the radius, like the coordinates stored by PointMove.
    Random(u32),
}

impl MoveCoordinates {
    pub(crate) fn needs_target(self) -> bool {
        matches!(self, Self::Offset | Self::TowardMover | Self::AroundTarget)
    }
}

impl PointMove {
    pub(in crate::creatures::eventai) fn start(
        self,
        ctx: &ReducerContext,
        guid: u64,
        selected: u64,
    ) -> Result<(), String> {
        let target = match self.target {
            RelaySubject::Selected => selected,
            RelaySubject::Source => guid,
            selector => {
                let actor = crate::helpers::live_entity(ctx, guid)?;
                lookup(ctx, &actor, selector).ok_or("missing point move target")?
            }
        };
        let [x, y, z] = [self.x, self.y, self.z].map(f32::from_bits);
        let mut state = match self.coordinates {
            MoveCoordinates::AroundTarget => ctx.random(),
            MoveCoordinates::Random(bits) if f32::from_bits(bits) >= 0.1 => ctx.random(),
            _ => 0,
        };
        RelayMove {
            coordinates: self.coordinates,
            forced: self.forced,
            movement: self.movement,
            x,
            y,
            z,
            facing: self.facing.map(f32::from_bits),
            travel_ms: self.travel_ms,
            pathfinding: self.pathfinding,
            route_options: self.route_options,
        }
        .start(ctx, guid, target, self.inform_point, &mut state)
    }
}

fn lookup(ctx: &ReducerContext, actor: &WorldEntity, selector: RelaySubject) -> Option<u64> {
    use crate::map_event::Participant;
    let scope = (actor.map_id, actor.instance_id);
    let center = || SearchCenter::unit(ctx, actor);
    let participant =
        |event, role| crate::map_event::participant(ctx, scope.0, scope.1, event, role);
    match selector {
        RelaySubject::CreatureGuid(guid) => Some(super::local_creature(ctx, scope, guid)),
        RelaySubject::InstanceCreature(key) => super::instance_creature(ctx, actor, key),
        RelaySubject::GameObjectGuid(spawn) => {
            Some(crate::gameobject::spawn_in(ctx, spawn, scope.1))
        }
        RelaySubject::NearbyCreature(search) => {
            creatures_in_range(ctx, scope.0, scope.1, center(), search)
                .into_iter()
                .next()
        }
        RelaySubject::NearbyGameObject(search) => objects_in_range(ctx, scope, center(), search)
            .into_iter()
            .next(),
        RelaySubject::MapEventSource(event) => participant(event, Participant::Source),
        RelaySubject::MapEventTarget(event) => participant(event, Participant::Target),
        RelaySubject::MapEventExtraCreature(extra) => {
            participant(extra.event, Participant::ExtraCreature(extra.entry))
        }
        _ => None,
    }
}

fn anchor(ctx: &ReducerContext, actor: &WorldEntity, guid: u64) -> Option<(Point, f32)> {
    let scope = (actor.map_id, actor.instance_id);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        return ((unit.map_id, unit.instance_id) == scope).then(|| {
            (
                crate::world::position(ctx, &unit).point(),
                crate::combat::reach::bounding_radius(ctx, &unit),
            )
        });
    }
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| !go.despawned && (go.map_id, go.instance_id) == scope)
        .map(|go| ((go.x, go.y, go.z), OBJECT_RADIUS))
}

fn roll(state: &mut u64) -> f32 {
    let (value, next) = next_random(*state);
    *state = next;
    (value >> 40) as f32 / 16_777_216.0
}

fn airborne(center: Point, radius: f32, state: &mut u64) -> Point {
    let (sin, cos) = (roll(state) * std::f32::consts::TAU).sin_cos();
    let u = 2.0 * roll(state) - 1.0;
    let range = roll(state) * radius;
    let flat = range * (1.0 - u * u).sqrt();
    (
        center.0 + flat * cos,
        center.1 + flat * sin,
        center.2 + range * u,
    )
}

fn swim_depth(z: f32, ground: f32, surface: f32, radius: f32) -> Option<f32> {
    let mut low = z - 0.7 * radius;
    if low < ground {
        low = ground + 0.5;
    }
    (low <= surface - 2.0).then_some(low.max(z))
}

fn can_fly(ctx: &ReducerContext, actor: &WorldEntity) -> bool {
    ctx.db
        .game_creature_template()
        .entry()
        .find(actor.entry)
        .is_some_and(|template| {
            template.traits & lyracore_shared::constants::creature_traits::CAN_FLY != 0
        })
}

fn random_position(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    center: Point,
    radius: f32,
    state: &mut u64,
) -> Point {
    let (map, instance) = (actor.map_id, actor.instance_id);
    let (x, y, z) = center;
    let visible = |to: Point| {
        let Some([hx, hy, hz]) =
            crate::vmap::los_ray(ctx, map, instance, [x, y, z], [to.0, to.1, to.2])
        else {
            return to;
        };
        let distance = lyracore_shared::movement_path::distance(center, (hx, hy, hz));
        let t = 1.0 - 0.5 / distance.max(0.5);
        (x + (hx - x) * t, y + (hy - y) * t, z + (hz - z) * t)
    };
    if can_fly(ctx, actor) {
        return visible(airborne(center, radius, state));
    }
    // UNIT_FLAG_USE_SWIM_ANIMATION distinguishes swimmers from bottom walkers.
    if actor.unit_flags & 0x8000 != 0 {
        if let Some(surface) =
            crate::terrain::liquid_level_at(ctx, map, x, y).filter(|&level| z <= level)
        {
            let (sin, cos) = (roll(state) * std::f32::consts::TAU).sin_cos();
            let distance = roll(state) * radius;
            let (sx, sy) = (x + distance * cos, y + distance * sin);
            let floor = crate::terrain::snap_z(ctx, map, instance, sx, sy, z);
            if let Some(depth) = swim_depth(z, floor, surface, radius) {
                return visible((sx, sy, depth));
            }
        }
    }
    let distance = radius * roll(state);
    let mut angle = roll(state) * std::f32::consts::TAU;
    if crate::nav::nav_enabled(ctx) {
        // Lyra stores equal-area walk cells. Sample a walkable direction inside
        // the disk, then cast the opposite ray at the independently rolled radius.
        for _ in 0..16 {
            let range = radius * roll(state).sqrt();
            let (sin, cos) = angle.sin_cos();
            if crate::nav::walkable(ctx, map, x + range * cos, y + range * sin) != Some(false) {
                angle += std::f32::consts::PI;
                break;
            }
            angle = roll(state) * std::f32::consts::TAU;
        }
    }
    let (sin, cos) = angle.sin_cos();
    let point = |d: f32| {
        let (tx, ty) = (x + d * cos, y + d * sin);
        (
            tx,
            ty,
            crate::terrain::snap_z(ctx, map, instance, tx, ty, z),
        )
    };
    let clear = |to| crate::nav::route_segment_clear(ctx, map, instance, center, to);
    let mut dest = point(distance);
    if crate::nav::nav_enabled(ctx) && !clear(dest) {
        let (mut lo, mut hi) = (0.0, distance);
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            if clear(point(mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        dest = point((lo - 0.5).max(0.0));
    }
    if actor.unit_flags & 0x8000 != 0 {
        if let Some(surface) = crate::terrain::liquid_level_at(ctx, map, x, y) {
            let floor = crate::terrain::snap_z(ctx, map, instance, x, y, z);
            if floor <= surface {
                dest.2 = (dest.2 + roll(state) * radius * 0.5).clamp(floor, surface);
            }
        }
    }
    dest
}

fn near_position(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    center: Point,
    radius: f32,
    gap: f32,
    angle: f32,
) -> Point {
    use std::f32::consts::{PI, TAU};
    let (map, instance) = (actor.map_id, actor.instance_id);
    let (x, y, z) = center;
    let size = if radius > 0.0 { radius } else { OBJECT_RADIUS };
    let distance = radius + gap;
    let flying = can_fly(ctx, actor);
    let at = |delta: f32| {
        let (sin, cos) = (angle + delta).sin_cos();
        let (tx, ty) = (x + distance * cos, y + distance * sin);
        let floor = crate::terrain::snap_z(ctx, map, instance, tx, ty, z);
        let tz = if flying { floor.max(z) } else { floor };
        (tx, ty, tz)
    };
    let first = at(0.0);
    if distance <= 0.0 {
        return first;
    }
    let mut occupied = Vec::new();
    for unit in crate::helpers::area_candidates(ctx, map, instance, x, y, distance + size) {
        if unit.guid == actor.guid {
            continue;
        }
        let pos = crate::world::position(ctx, &unit);
        let (dx, dy) = (pos.x - x, pos.y - y);
        let d = dx.hypot(dy);
        if d == 0.0 || (d - distance).abs() > size {
            continue;
        }
        let offset = (dy.atan2(dx) - angle + PI).rem_euclid(TAU) - PI;
        let half = (gap / (d + size + crate::combat::reach::bounding_radius(ctx, &unit)))
            .clamp(-1.0, 1.0)
            .acos();
        occupied.push((offset, half));
    }
    let visible = |p| crate::nav::has_los(ctx, map, instance, center, p);
    let free = |delta: f32| {
        occupied
            .iter()
            .all(|&(a, w)| ((a - delta + PI).rem_euclid(TAU) - PI).abs() + 1e-5 >= w)
    };
    if free(0.0) && visible(first) {
        return first;
    }
    let mut turns = Vec::new();
    for &(a, w) in &occupied {
        turns.extend([a - w, a + w]);
    }
    let step = (gap / (gap + 2.0 * size)).clamp(-1.0, 1.0).acos();
    for i in 1..=64 {
        let turn = step * i as f32;
        if turn > PI {
            break;
        }
        turns.extend([turn, -turn]);
    }
    turns.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    turns
        .into_iter()
        .filter(|&turn| free(turn))
        .map(at)
        .find(|&p| visible(p))
        .unwrap_or(first)
}

impl RelayMove {
    pub(super) fn start(
        self,
        ctx: &ReducerContext,
        guid: u64,
        target: u64,
        inform_point: Option<u32>,
        state: &mut u64,
    ) -> Result<(), String> {
        if !self.forced
            && (crate::spell::auras_on(ctx, guid).any(|a| {
                crate::modifiers::holds_in_place(a.eff_kind, a.eff_p0)
                    && !crate::spell::flees_or_confuses(a.eff_kind, a.eff_p0, a.eff_p1)
            }) || movement::intent(ctx, guid).is_some_and(|intent| intent.immobilized))
        {
            return Err("script mover is immobilized".into());
        }
        let mut to = (self.x, self.y, self.z);
        if self.coordinates != MoveCoordinates::Fixed {
            let actor = crate::helpers::live_entity(ctx, guid)?;
            let target = if self.coordinates.needs_target() {
                anchor(ctx, &actor, target)
            } else {
                None
            };
            let from = crate::world::position(ctx, &actor).point();
            to = match self.coordinates {
                MoveCoordinates::Random(bits) if f32::from_bits(bits) >= 0.1 => {
                    random_position(ctx, &actor, to, f32::from_bits(bits), state)
                }
                MoveCoordinates::AroundTarget | MoveCoordinates::TowardMover => {
                    let (center, radius) = target.ok_or("missing point move target on this map")?;
                    let angle = if self.coordinates == MoveCoordinates::AroundTarget {
                        roll(state) * std::f32::consts::TAU
                    } else {
                        (from.1 - center.1).atan2(from.0 - center.0)
                    };
                    near_position(ctx, &actor, center, radius, self.x, angle)
                }
                _ => self
                    .destination(from, target, state)
                    .ok_or("missing point move target on this map")?,
            };
        }
        crate::creatures::leg::ScriptedMove {
            to,
            run: relay_runs(ctx, guid, self.movement),
            travel_ms: self.travel_ms,
            pathfinding: self.pathfinding,
            inform_point,
        }
        .start_with_options(ctx, guid, self.facing, self.route_options)
    }

    fn destination(
        self,
        from: Point,
        target: Option<(Point, f32)>,
        state: &mut u64,
    ) -> Option<Point> {
        let center = (self.x, self.y, self.z);
        let ((x, y, z), distance) = match self.coordinates {
            MoveCoordinates::Fixed => return Some(center),
            MoveCoordinates::Offset => {
                let ((x, y, z), _) = target?;
                return Some((x + self.x, y + self.y, z + self.z));
            }
            MoveCoordinates::TowardMover => {
                let ((x, y, z), radius) = target?;
                let (x, y) = crate::creatures::leg::distancing_point(
                    (from.0, from.1),
                    (x, y),
                    radius + self.x,
                );
                return Some((x, y, z));
            }
            MoveCoordinates::AroundTarget => {
                let (point, radius) = target?;
                (point, radius + self.x)
            }
            MoveCoordinates::Random(bits) => {
                let radius = f32::from_bits(bits);
                if radius < 0.1 {
                    return Some(center);
                }
                // Map::GetWalkRandomPosition samples radius linearly, then direction.
                (center, radius * roll(state))
            }
        };
        let angle = roll(state) * std::f32::consts::TAU;
        Some((x + distance * angle.cos(), y + distance * angle.sin(), z))
    }

    pub(in crate::creatures::eventai) fn parse(fields: &[&str]) -> Result<Self, String> {
        let (fields, forced) = match fields {
            [fields @ .., "forced"] => (fields, true),
            _ => (fields, false),
        };
        let (mode, fields) = match fields {
            [mode @ ("offset" | "toward" | "around" | "random"), fields @ ..] => (*mode, fields),
            _ => ("fixed", fields),
        };
        let [movement, x, y, z, orientation, travel_ms, route] = fields else {
            return Err(format!("invalid relay move: {}", fields.join(":")));
        };
        let finite = |value| {
            parse_f32(value).and_then(|n| {
                if n.is_finite() {
                    Ok(n)
                } else {
                    Err("non-finite move coordinate".into())
                }
            })
        };
        let coordinates = match mode {
            "offset" => MoveCoordinates::Offset,
            "toward" => MoveCoordinates::TowardMover,
            "around" => MoveCoordinates::AroundTarget,
            "random" => MoveCoordinates::Random(finite(orientation)?.to_bits()),
            _ => MoveCoordinates::Fixed,
        };
        let mut modifiers = route.split('+');
        let pathfinding = match modifiers.next() {
            Some("path") => true,
            Some("straight") => false,
            _ => return Err(format!("unknown relay move route: {route}")),
        };
        let mut route_options = 0;
        for option in modifiers {
            route_options |= match option {
                "fly" => 0x08,
                "force" if pathfinding => 0x40,
                "gentle" if pathfinding => 0x80,
                "line" if pathfinding => 0x100,
                _ => return Err(format!("unknown move option: {option}")),
            };
        }
        Ok(Self {
            coordinates,
            forced,
            movement: parse_forced_movement(movement)?,
            x: finite(x)?,
            y: finite(y)?,
            z: finite(z)?,
            facing: match *orientation {
                "none" => None,
                _ if mode == "random" => None,
                facing => Some(finite(facing)?),
            },
            travel_ms: parse_u32(travel_ms)?,
            pathfinding,
            route_options,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(wire: &str) -> RelayMove {
        RelayMove::parse(&wire.split(':').collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn offsets_and_near_points_use_the_current_target_and_only_its_radius() {
        let from = (10.0, 24.0, 5.0);
        let target = Some(((10.0, 20.0, 7.0), 0.5));
        let mut state = 123;
        let offset = decode("offset:walk:1:-2:3:1.5:0:path:forced");
        assert!(offset.forced);
        assert_eq!(offset.facing, Some(1.5));
        assert_eq!(
            offset.destination(from, target, &mut state),
            Some((11.0, 18.0, 10.0))
        );
        assert_eq!(offset.destination(from, None, &mut state), None);
        let near = decode("toward:run:3:99:99:none:0:straight");
        assert_eq!(
            near.destination(from, target, &mut state),
            Some((10.0, 23.5, 7.0))
        );
        assert_eq!(state, 123);
        let around = decode("around:run:3:99:99:6:0:path");
        let (x, y, z) = around.destination(from, target, &mut state).unwrap();
        assert_eq!(around.facing, Some(6.0));
        assert!(((x - 10.0).hypot(y - 20.0) - 3.5).abs() < 1e-5);
        assert_eq!(z, 7.0);
        assert_eq!(state, next_random(123).1);
    }

    #[test]
    fn random_point_uses_orientation_as_radius_and_keeps_the_authored_center() {
        let from = (100.0, 100.0, 0.0);
        let mut state = 123;
        let tiny = decode("random:run:1:2:3:0.09:0:straight");
        assert_eq!(
            tiny.destination(from, None, &mut state),
            Some((1.0, 2.0, 3.0))
        );
        assert_eq!(state, 123);
        let step = decode("random:run:4012:-3418.92:117.294:5:0:straight");
        assert_eq!(step.facing, None);
        let (x, y, z) = step.destination(from, None, &mut state).unwrap();
        let (radius_roll, next) = next_random(123);
        let expected = (radius_roll >> 40) as f32 / 16_777_216.0 * 5.0;
        assert!(((x - 4012.0).hypot(y + 3418.92) - expected).abs() < 0.001);
        assert_eq!(z, 117.294);
        assert_eq!(state, next_random(next).1);
    }
    #[test]
    fn path_modifiers_survive_relay_decoding() {
        let step = decode("run:1:2:3:none:0:path+fly+force+gentle+line");
        assert!(step.pathfinding);
        assert_eq!(step.route_options, 0x1c8);
    }

    #[test]
    fn flying_points_use_a_sphere_and_swimming_points_keep_bottom_clearance() {
        let mut state = 123;
        let center = (1.0, 2.0, 3.0);
        let point = airborne(center, 5.0, &mut state);
        assert_ne!(point.2, center.2);
        assert!(lyracore_shared::movement_path::distance(center, point) <= 5.0);
        assert_eq!(state, next_random(next_random(next_random(123).1).1).1);
        assert_eq!(swim_depth(3.0, 4.0, 8.0, 5.0), Some(4.5));
        assert_eq!(swim_depth(3.0, 4.0, 6.0, 5.0), None);
        assert_eq!(swim_depth(3.0, -1.0, 8.0, 5.0), Some(3.0));
    }
}
