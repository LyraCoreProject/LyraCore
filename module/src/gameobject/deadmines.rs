//! Deadmines object callbacks from deadmines.cpp and instance_deadmines.cpp.
use spacetimedb::ReducerContext;

use super::lifecycle::{schedule, ObjectAction};
use super::{game_gameobject, named_use, GameObject};
use crate::creatures::{
    eventai::mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    leg::{self, ScriptedMove},
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::{game_creature_spawn, game_world_entity, WorldEntity};

const IRON_CLAD: u32 = 16397;
const GUNPOWDER: u32 = 17155;
const OVERSEER: u32 = 634;

fn iron_clad(ctx: &ReducerContext, source: &GameObject) -> Option<GameObject> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((IRON_CLAD, source.map_id, source.instance_id))
        .find(|door| !door.despawned)
}

pub(super) fn lever_ready(ctx: &ReducerContext, lever: &GameObject) -> bool {
    lever.instance_id == 0 || iron_clad(ctx, lever).is_some_and(|door| door.state == 0)
}

pub(super) fn cannon(ctx: &ReducerContext, cannon: &GameObject) -> Result<(), String> {
    if cannon.instance_id == 0 || !named_use::begin_encounter(ctx, cannon)? {
        return Ok(());
    }
    let Some(mut door) = iron_clad(ctx, cannon) else {
        return Ok(());
    };
    // UseDoorOrButton(0, true) breaks a closed door into ACTIVE_ALTERNATIVE.
    let guid = door.guid;
    if door.state == 0 && super::activate_door_or_button(ctx, &mut door) {
        door.state = 2;
        door.update(ctx);
    }
    schedule(ctx, guid, ObjectAction::FirstAlarm, 3_000_000);
    Ok(())
}

fn pirate_run(respawn_secs: u32, distance_sq: f32) -> Option<ScriptedMove> {
    (respawn_secs == 43202 && distance_sq <= 400.0 * 400.0).then_some(ScriptedMove {
        to: (-99.6611, -671.071_66, 7.42241),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(0),
    })
}

pub(super) fn alarm(ctx: &ReducerContext, door: &GameObject, first: bool) {
    let units = || {
        ctx.db
            .game_world_entity()
            .by_cell()
            .filter((door.map_id, door.instance_id))
    };
    let Some(smite) = units().find(|unit| unit.entry == 646) else {
        return;
    };
    if !first {
        named_use::say(ctx, smite, 1149);
        return;
    }
    for pirate in units().filter(|unit| unit.entry == 657 && !unit.dead) {
        let Some(spawn) = ctx.db.game_creature_spawn().guid().find(pirate.guid) else {
            continue;
        };
        if let Some(run) = pirate_run(
            spawn.respawn_secs,
            crate::world::distance_sq(ctx, &smite, &pirate),
        ) {
            let _ = run.start(ctx, pirate.guid);
        }
    }
    named_use::say(ctx, smite, 1148);
    schedule(ctx, door.guid, ObjectAction::SecondAlarm, 15_000_000);
}

pub(super) fn gunpowder(ctx: &ReducerContext, powder: &GameObject) -> Result<(), String> {
    if !named_use::begin_encounter(ctx, powder)? {
        return Ok(());
    }
    let guid = place_object_summon(
        ctx,
        powder,
        OVERSEER,
        SummonLocation {
            x: -131.290_83,
            y: -591.243_1,
            z: 18.077_19,
            orientation: 4.792_192,
            lifetime_ms: 310_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    )?;
    overseer_move(0).start(ctx, guid)
}

fn overseer_move(point: u32) -> ScriptedMove {
    ScriptedMove {
        to: if point == 0 {
            (-128.925_98, -616.494_6, 13.532_34)
        } else {
            (-115.263_67, -617.396_1, 13.579_387)
        },
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(point),
    }
}

/// Only successful point arrivals advance the route. Other Overseers keep their own movement.
pub(crate) fn overseer_arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != OVERSEER || unit.dead || point > 1 {
        return;
    }
    let origins = ctx.db.game_creature_ai_summon_origin();
    let Some(mut origin) = origins.creature_guid().find(unit.guid) else {
        return;
    };
    if ctx
        .db
        .game_gameobject()
        .guid()
        .find(origin.summoner_guid)
        .is_none_or(|go| go.template_entry != GUNPOWDER || go.instance_id != unit.instance_id)
    {
        return;
    }
    if point == 0 {
        let _ = overseer_move(1).start(ctx, unit.guid);
    } else {
        let (x, y, z) = overseer_move(1).to;
        origin.home = Some(CreaturePathPoint { x, y, z });
        origins.creature_guid().update(origin);
        if let Some(mut overseer) = ctx.db.game_world_entity().guid().find(unit.guid) {
            leg::face(ctx, &mut overseer, 6.182_347);
            overseer.update(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smite_only_calls_the_nearby_alarm_patrol() {
        assert!(pirate_run(43201, 0.0).is_none());
        assert!(pirate_run(43202, 401.0 * 401.0).is_none());
        let movement = pirate_run(43202, 400.0 * 400.0).unwrap();
        assert!(movement.run && movement.pathfinding);
        assert_eq!(movement.inform_point, Some(0));
    }

    #[test]
    fn gunpowder_overseer_walks_two_distinct_pathfinding_legs() {
        let first = overseer_move(0);
        let last = overseer_move(1);
        assert_eq!((first.inform_point, last.inform_point), (Some(0), Some(1)));
        assert!(first.pathfinding && last.pathfinding && !first.run && !last.run);
        assert_eq!(first.to, (-128.925_98, -616.494_6, 13.532_34));
        assert_eq!(last.to, (-115.263_67, -617.396_1, 13.579_387));
    }
}
