//! Map::ScriptCommand_MoveTo. Resolve the destination once, at execution time.
use super::{
    creatures_in_range, next_random, objects_in_range, parse_f32, parse_forced_movement, parse_u32,
    relay_runs, RelayMove, RelaySubject, SearchCenter, OBJECT_RADIUS,
};
use crate::creatures::eventai::{model::PointMove, movement};
use crate::{game_gameobject, game_world_entity, WorldEntity};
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
            to = self
                .destination(crate::world::position(ctx, &actor).point(), target, state)
                .ok_or("missing point move target on this map")?;
            let snap =
                || crate::terrain::snap_z(ctx, actor.map_id, actor.instance_id, to.0, to.1, to.2);
            match self.coordinates {
                MoveCoordinates::AroundTarget | MoveCoordinates::TowardMover => to.2 = snap(),
                MoveCoordinates::Random(bits) if f32::from_bits(bits) >= 0.1 => {
                    let center = (self.x, self.y, self.z);
                    to.2 = snap();
                    if !crate::nav::route_segment_clear(
                        ctx,
                        actor.map_id,
                        actor.instance_id,
                        center,
                        to,
                    ) {
                        to = center;
                    }
                }
                _ => {}
            }
        }
        crate::creatures::leg::ScriptedMove {
            to,
            run: relay_runs(ctx, guid, self.movement),
            travel_ms: self.travel_ms,
            pathfinding: self.pathfinding,
            inform_point,
        }
        .start_facing(ctx, guid, self.facing)
    }

    fn destination(
        self,
        from: Point,
        target: Option<(Point, f32)>,
        state: &mut u64,
    ) -> Option<Point> {
        let mut roll = || {
            let (value, next) = next_random(*state);
            *state = next;
            (value >> 40) as f32 / 16_777_216.0
        };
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
                (center, radius * roll())
            }
        };
        let angle = roll() * std::f32::consts::TAU;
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
            pathfinding: match *route {
                "path" => true,
                "straight" => false,
                route => return Err(format!("unknown relay move route: {route}")),
            },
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
}
