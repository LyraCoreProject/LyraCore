//! Hillsbrad's go_dusty_rugAI. The rug keeps the original group throughout the scene.
use super::{game_gameobject_ai_timer, schedule, ObjectAction};
use crate::creatures::{leg::ScriptedMove, presentation::apply_relay_stand_state};
use crate::{game_gameobject, game_world_entity, GameObject};
use spacetimedb::ReducerContext;

const KEG: u32 = 1729;
const FARMER: u32 = 2284;

pub(crate) fn start(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_gameobject_ai_timer()
        .go_guid()
        .find(guid)
        .is_some()
    {
        return;
    }
    let Some(rug) = ctx.db.game_gameobject().guid().find(guid) else {
        return;
    };
    let scope = (rug.map_id, rug.instance_id);
    // The keg is a hidden, negative-respawn spawn. Refresh it before the first walk.
    for mut keg in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((KEG, scope.0, scope.1))
    {
        if (keg.x - rug.x).powi(2) + (keg.y - rug.y).powi(2) + (keg.z - rug.z).powi(2)
            >= 10.778_f32.powi(2)
        {
            continue;
        }
        if keg.despawned {
            let spawn = crate::gameobject::spawn_guid_of(ctx, &keg);
            let _ = crate::gameobject::summon_from_relay(ctx, scope, spawn, 120);
        } else {
            keg.respawn_at_micros = crate::gameobject::now_micros(ctx) + 120_000_000;
            keg.update(ctx);
        }
        break;
    }
    schedule(ctx, guid, ObjectAction::GatherFarmers, 2_000_001);
}

fn keg(ctx: &ReducerContext, rug: &GameObject) -> Option<GameObject> {
    crate::gameobject::nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((KEG, rug.map_id, rug.instance_id)),
        [rug.x, rug.y, rug.z],
        10.,
    )
}

fn contact([x, y, z]: [f32; 3], [fx, fy]: [f32; 2], radius: f32) -> (f32, f32, f32) {
    let angle = (fy - y).atan2(fx - x);
    let reach = 0.389 + radius + 0.5;
    (x + reach * angle.cos(), y + reach * angle.sin(), z)
}

pub(super) fn gather(ctx: &ReducerContext, rug: &GameObject) {
    let mut farmers = Vec::new();
    if let Some(keg) = keg(ctx, rug) {
        for farmer in
            crate::helpers::entities_near(ctx, rug.map_id, rug.instance_id, rug.x, rug.y, 30.)
        {
            if farmer.dead || farmer.entry != FARMER {
                continue;
            }
            let at = crate::world::position(ctx, &farmer);
            if (at.x - rug.x).powi(2) + (at.y - rug.y).powi(2) + (at.z - rug.z).powi(2) > 900. {
                continue;
            }
            farmers.push(farmer.guid);
            let movement = ScriptedMove {
                to: contact(
                    [keg.x, keg.y, keg.z],
                    [at.x, at.y],
                    crate::combat::reach::bounding_radius(ctx, &farmer),
                ),
                run: false,
                travel_ms: 0,
                pathfinding: true,
                inform_point: Some(1),
            };
            let _ = movement.start(ctx, farmer.guid);
        }
    }
    schedule(ctx, rug.guid, ObjectAction::KneelFarmer(farmers), 4_500_001);
}

pub(super) fn kneel(ctx: &ReducerContext, rug: &GameObject, farmers: Vec<u64>) {
    if let Some(&first) = farmers.first() {
        let _ = apply_relay_stand_state(ctx, first, 8);
    }
    schedule(ctx, rug.guid, ObjectAction::KegSmoke(farmers), 2_000_001);
}

fn smoke([x, y, z]: [f32; 3]) -> crate::gameobject::script::ObjectSummon {
    crate::gameobject::script::ObjectSummon {
        entry: 1730,
        seconds: 120,
        x_bits: x.to_bits(),
        y_bits: y.to_bits(),
        z_bits: (z + 1.).to_bits(),
        orientation_bits: 0,
    }
}

pub(super) fn finish(ctx: &ReducerContext, rug: &GameObject, farmers: Vec<u64>) {
    if let Some(keg) = keg(ctx, rug) {
        let _ = smoke([keg.x, keg.y, keg.z]).place(ctx, rug.guid);
    }
    if let Some(&first) = farmers.first() {
        let _ = apply_relay_stand_state(ctx, first, 0);
    }
    for guid in farmers {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| {
                unit.entry == FARMER
                    && !unit.dead
                    && unit.map_id == rug.map_id
                    && unit.instance_id == rug.instance_id
            })
        {
            crate::combat::force_creature_death(ctx, guid);
        }
    }
    schedule(ctx, rug.guid, ObjectAction::RugCooldown, 20_000_001);
}

#[test]
fn farmers_stop_on_their_side_of_the_keg_and_smoke_appears_one_yard_above() {
    let at = [1., -943., 62.];
    let (x, y, z) = contact(at, [7., -943.], 0.5);
    assert!((x - 2.389).abs() < 0.00001);
    assert_eq!((y, z), (-943., 62.));
    let cloud = smoke(at);
    assert_eq!(
        (cloud.entry, cloud.seconds, f32::from_bits(cloud.z_bits)),
        (1730, 120, 63.)
    );
}
