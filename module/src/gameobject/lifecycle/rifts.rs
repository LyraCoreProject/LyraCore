//! vmangos d9173eca elemental_invasions.cpp, elemental_invasion_riftAI.
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{place_object_summon, SummonDespawn},
        movement, DefaultMovement, HomePose, HomePosition, IdleMovementIntent, MovementOperation,
        RandomMovementIntent,
    },
    SummonLocation,
};

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct Rift {
    pub(super) event: u32,
    pub(super) since: u32,
    pub(super) invaders: Vec<u64>,
}

pub(super) fn element(name: &str) -> Option<u32> {
    Some(match name {
        "go_elemental_invasion_rift_fire" => 68,
        "go_elemental_invasion_rift_air" => 69,
        "go_elemental_invasion_rift_earth" => 70,
        "go_elemental_invasion_rift_water" => 71,
        _ => return None,
    })
}

fn invader(event: u32, zone: Option<u32>) -> Option<u32> {
    match (event, zone) {
        (68, Some(490)) => Some(14460),
        (69, Some(1377)) => Some(14455),
        (70, Some(16)) => Some(14462),
        (71, Some(618)) => Some(14458),
        _ => None,
    }
}

impl Rift {
    pub(super) fn pulse(mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        let zone = crate::terrain::zone_id_at_height(ctx, go.map_id, go.x, go.y, go.z);
        if let Some(entry) =
            invader(self.event, zone).filter(|_| crate::game_events::running(ctx, self.event))
        {
            let count = crate::game_events::rift_population(
                ctx,
                self.event,
                (now / 1_000_000) as u32,
                &mut self.since,
            );
            self.invaders
                .retain(|guid| ctx.db.game_world_entity().guid().find(*guid).is_some());
            for _ in self.invaders.len()..count {
                if let Ok(guid) = place_object_summon(
                    ctx,
                    go,
                    entry,
                    SummonLocation {
                        x: go.x,
                        y: go.y,
                        z: go.z,
                        orientation: 0.,
                        lifetime_ms: 3_600_000,
                        despawn: SummonDespawn::TimedOrDead,
                    },
                ) {
                    wander(ctx, go, guid);
                    self.invaders.push(guid);
                }
            }
        }
        schedule(ctx, go.guid, ObjectAction::Rift(self), 70_000_001);
    }
}

fn wander(ctx: &ReducerContext, go: &GameObject, guid: u64) {
    let mut at = [go.x, go.y, go.z];
    for _ in 0..20 {
        if let Some(point) =
            crate::nav::ground_point(ctx, go.map_id, at, 65., || ctx.random::<f32>())
        {
            at = point;
            if (at[0] - go.x).hypot(at[1] - go.y) > 15. {
                break;
            }
        }
    }
    at[2] = crate::terrain::snap_z(ctx, go.map_id, go.instance_id, at[0], at[1], at[2]);
    let [x, y, z] = at.map(f32::to_bits);
    let facing = (ctx.random::<f32>() * std::f32::consts::TAU).to_bits();
    let revision = eventai::current_definition_revision(ctx, guid);
    movement::apply(
        ctx,
        guid,
        revision,
        MovementOperation::SetHome(HomePosition::Provided(HomePose { x, y, z, facing })),
    );
    let idle = IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent { radius_yd: 30 });
    movement::apply(
        ctx,
        guid,
        revision,
        MovementOperation::SetDefault(DefaultMovement {
            idle,
            always_replace: true,
        }),
    );
    if !crate::combat::is_engaged(ctx, guid) {
        movement::apply(ctx, guid, revision, MovementOperation::ReplaceIdle(idle));
    }
}

#[test]
fn each_rift_replenishes_only_its_own_zone() {
    for (name, zone, entry) in [
        ("fire", 490, 14460),
        ("air", 1377, 14455),
        ("earth", 16, 14462),
        ("water", 618, 14458),
    ] {
        let event = element(&format!("go_elemental_invasion_rift_{name}")).unwrap();
        assert_eq!(invader(event, Some(zone)), Some(entry));
        assert_eq!(invader(event, Some(zone + 1)), None);
    }
}
