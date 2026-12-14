//! thousand_needles.cpp, event_test_of_endurance and npc_grenka_bloodscreechAI.
use crate::creatures::{
    eventai::mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    SummonLocation,
};
use crate::{game_gameobject, game_world_entity, time, WorldEntity};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, PACIFIED, SPAWNING};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const GRENKA: u32 = 4490;
const HARPY: u32 = 4100;
const WAITING: u32 = SPAWNING | PACIFIED | IMMUNE_TO_NPC;
const FIRST: [f32; 4] = [-5587.69, -1571.45, 11.21, 6.14];
const SECOND: [f32; 4] = [-5589.63, -1575.89, 11.75, 6.02];

// Grenka occupies the second position herself in the final wave.
const WAVES: [(i64, &[[f32; 4]]); 3] = [
    (5000, &[FIRST]),
    (20000, &[FIRST, SECOND]),
    (35000, &[FIRST]),
];

fn location([x, y, z, orientation]: [f32; 4]) -> SummonLocation {
    SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 60_000,
        despawn: SummonDespawn::TimedOrDead,
    }
}

#[table(accessor = game_endurance_wave, scheduled(advance_endurance_wave))]
pub struct EnduranceWave {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub wave: u8,
}
crate::outside_table_catalog!(game_endurance_wave);

pub(crate) fn prepare(unit: &mut WorldEntity) {
    if unit.entry == GRENKA {
        unit.unit_flags |= WAITING;
    }
}

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    unit.entry == GRENKA && unit.unit_flags & SPAWNING != 0
}

pub(crate) fn start(ctx: &ReducerContext, user: &WorldEntity, target: u64) {
    let Some(go) = ctx.db.game_gameobject().guid().find(target) else {
        return;
    };
    if !user.is_player() || super::named_use::nearby_creature(ctx, &go, GRENKA, 100.0).is_some() {
        return;
    }
    let Ok(actor) = mobility::place_object_summon(ctx, &go, GRENKA, location(SECOND)) else {
        return;
    };
    let life = mobility::summon_life_seq(ctx, actor);
    for (wave, &(delay, _)) in WAVES.iter().enumerate() {
        let at = time::now(ctx) + TimeDuration::from_micros(delay * 1000);
        ctx.db.game_endurance_wave().insert(EnduranceWave {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, at),
            actor,
            life,
            player: user.guid,
            wave: wave as u8,
        });
    }
}

#[reducer]
pub fn advance_endurance_wave(ctx: &ReducerContext, row: EnduranceWave) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_endurance_wave()
            .scheduled_id()
            .delete(row.scheduled_id)
        || mobility::summon_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(mut boss) = units
        .guid()
        .find(row.actor)
        .filter(|u| !u.dead && hidden(u))
    else {
        return;
    };
    let (map, instance) = (boss.map_id, boss.instance_id);
    let attack = |guid| {
        if units.guid().find(row.player).is_some_and(|p| {
            p.is_player() && !p.dead && crate::helpers::in_same_partition(&p, map, instance)
        }) {
            crate::combat::arm_creature_engagement(ctx, guid, row.player, false);
        }
    };
    let wave = usize::from(row.wave);
    for &point in WAVES[wave].1 {
        if let Ok(harpy) = mobility::place_temporary_summon(ctx, &boss, HARPY, location(point)) {
            attack(harpy);
        }
    }
    if wave + 1 == WAVES.len() {
        boss.unit_flags &= !WAITING;
        boss.update(ctx);
        crate::aoi::refresh_entity(ctx, row.actor);
        attack(row.actor);
    }
}

// SummonedCreatureJustDied clears the harpy's loot. Suppress the fill
// before it can start any group rolls.
pub(crate) fn unrewarded(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.entry == HARPY
        && ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(unit.guid)
            .and_then(|origin| ctx.db.game_world_entity().guid().find(origin.summoner_guid))
            .is_some_and(|unit| unit.entry == GRENKA)
}

#[test]
fn grenka_waits_through_two_waves_then_joins_the_fourth_harpy() {
    let mut boss = WorldEntity::blank(1, 1, 0, SECOND);
    boss.entry = GRENKA;
    prepare(&mut boss);
    assert!(hidden(&boss));
    assert_eq!(
        WAVES.map(|(ms, points)| (ms, points.len())),
        [(5000, 1), (20000, 2), (35000, 1)]
    );
    assert_eq!(WAVES[1].1, &[FIRST, SECOND]);
    assert_eq!(WAVES[2].1, &[FIRST]);
    boss.unit_flags &= !WAITING;
    assert!(!hidden(&boss));
    assert_eq!(location(SECOND).lifetime_ms, 60_000);
}
