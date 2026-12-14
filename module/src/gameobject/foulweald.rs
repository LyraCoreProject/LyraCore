//! ashenvale.cpp, event_king_of_the_foulweald. The mound owns two attacker slots.
use super::{
    game_gameobject,
    lifecycle::{self, game_gameobject_ai_timer, ObjectAction},
    nearest_object, now_micros, remove_from_script,
    script::ObjectSummon,
    GameObject,
};
use crate::creatures::{
    eventai::mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    leg::ScriptedMove,
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::{game_world_entity, spell, WorldEntity};
use spacetimedb::ReducerContext;

const MOUND: u32 = 178206;
const BANNER: u32 = 178205;
const ENRAGED: u32 = 12921;
const CHIEF: u32 = 12918;
const SPAWNS: [[f32; 3]; 4] = [
    [2237.48, -1524.45, 89.7827],
    [2202.16, -1544.48, 87.796],
    [2235.44, -1578.43, 86.4944],
    [2260.9, -1547.91, 89.1733],
];

fn summon(
    ctx: &ReducerContext,
    mound: &GameObject,
    entry: u32,
    slot: usize,
) -> Result<u64, String> {
    let [x, y, z] = SPAWNS[slot];
    let guid = place_object_summon(
        ctx,
        mound,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation: 0.0,
            lifetime_ms: if entry == CHIEF { 120_000 } else { 420_000 },
            despawn: SummonDespawn::TimedOrDead,
        },
    )?;
    let origins = ctx.db.game_creature_ai_summon_origin();
    if let Some(mut origin) = origins.creature_guid().find(guid) {
        origin.home = Some(CreaturePathPoint {
            x: mound.x,
            y: mound.y,
            z: mound.z,
        });
        origins.creature_guid().update(origin);
    }
    if entry == ENRAGED {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            let _ = spell::cast_triggered(ctx, guid, 6821, unit.level as u8, guid);
        }
    }
    let movement = ScriptedMove {
        to: (mound.x, mound.y, mound.z),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    };
    let _ = movement.start(ctx, guid);
    Ok(guid)
}

pub(crate) fn start(ctx: &ReducerContext, target: u64) {
    let Some(mound) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(target)
        .filter(|go| go.template_entry == MOUND && !go.despawned)
    else {
        return;
    };
    if ctx
        .db
        .game_gameobject_ai_timer()
        .go_guid()
        .find(target)
        .is_some()
    {
        return;
    }
    let [first, second] = [0, 1].map(|slot| summon(ctx, &mound, ENRAGED, slot).unwrap_or(0));
    lifecycle::schedule(
        ctx,
        target,
        ObjectAction::Foulweald(vec![first, second]),
        170_000_001,
    );
}

fn replacement(attackers: &[u64], dead: u64, now: u64, deadline: u64) -> Option<usize> {
    if now >= deadline || dead == 0 {
        return None;
    }
    attackers.iter().position(|&guid| guid == dead)
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, entry: u32) {
    if entry != ENRAGED {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
    else {
        return;
    };
    let timers = ctx.db.game_gameobject_ai_timer();
    let Some(mut timer) = timers.go_guid().find(origin.summoner_guid) else {
        return;
    };
    let ObjectAction::Foulweald(attackers) = &mut timer.action else {
        return;
    };
    let Some(slot) = replacement(attackers, guid, now_micros(ctx), timer.due_micros) else {
        return;
    };
    let Some(mound) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(origin.summoner_guid)
        .filter(|go| !go.despawned)
    else {
        return;
    };
    if let Ok(next) = summon(ctx, &mound, ENRAGED, (ctx.random::<u32>() % 4) as usize) {
        attackers[slot] = next;
        timers.go_guid().update(timer);
    }
}

fn banner(ctx: &ReducerContext, mound: &GameObject) -> Option<GameObject> {
    nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((BANNER, mound.map_id, mound.instance_id))
            .filter(|go| !go.despawned),
        [mound.x, mound.y, mound.z],
        10.0,
    )
}

pub(super) fn chief(ctx: &ReducerContext, mound: &GameObject) {
    if summon(ctx, mound, CHIEF, 3).is_ok() {
        if let Some(go) = banner(ctx, mound) {
            let light = ObjectSummon {
                entry: 178207,
                seconds: 120,
                x_bits: go.x.to_bits(),
                y_bits: go.y.to_bits(),
                z_bits: go.z.to_bits(),
                orientation_bits: 0,
            };
            let _ = light.place(ctx, mound.guid);
        }
    }
    lifecycle::schedule(ctx, mound.guid, ObjectAction::FoulwealdEnd, 120_000_001);
}

pub(super) fn end(ctx: &ReducerContext, mound: &GameObject) {
    lifecycle::cancel(ctx, mound.guid);
    if let Some(go) = banner(ctx, mound) {
        let _ = remove_from_script(ctx, &go);
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != ENRAGED || point != 1 || unit.dead || crate::combat::is_engaged(ctx, unit.guid)
    {
        return;
    }
    let at = crate::world::position(ctx, unit);
    let Some(go) = nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((BANNER, unit.map_id, unit.instance_id))
            .filter(|go| !go.despawned),
        [at.x, at.y, at.z],
        1.5,
    ) else {
        return;
    };
    let mut request = spell::CastRequest::new(unit.guid, 20786, unit.level as u8, 0);
    request.dest = Some((go.x, go.y, go.z));
    let _ = spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living);
    crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, 8398);
}

pub(crate) fn hit(ctx: &ReducerContext, unit: &WorldEntity, spell: u32) {
    if spell != 20783 || unit.entry != ENRAGED {
        return;
    }
    let at = crate::world::position(ctx, unit);
    if let Some(mound) = nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((MOUND, unit.map_id, unit.instance_id)),
        [at.x, at.y, at.z],
        3.0,
    ) {
        end(ctx, &mound);
    }
}

#[test]
fn only_current_foulweald_attackers_are_replaced_before_the_defense_expires() {
    let mut slots = [41, 42];
    let deadline = 170_000_001;
    assert_eq!(replacement(&slots, 99, 1, deadline), None);
    let slot = replacement(&slots, 42, 169_000_000, deadline).unwrap();
    slots[slot] = 43;
    assert_eq!(slots, [41, 43]);
    assert_eq!(replacement(&slots, 42, 169_500_000, deadline), None);
    assert_eq!(replacement(&slots, 43, 170_000_000, deadline), Some(1));
    assert_eq!(replacement(&slots, 41, deadline, deadline), None);
}
