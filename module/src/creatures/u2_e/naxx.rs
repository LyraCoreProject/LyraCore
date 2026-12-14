//! boss_razuvious.cpp and boss_thaddius.cpp.
use super::*;
use crate::{
    creatures::{
        cycle,
        eventai::mobility::{game_creature_ai_summon_origin, SummonDespawn},
        place_temporary_summon, SummonLocation,
    },
    threat,
};

pub(super) const INSTRUCTOR: u32 = 16061;
const UNDERSTUDY: u32 = 16803;
pub(super) const STALAGG: u32 = 15929;
const FEUGEN: u32 = 15930;
pub(super) const PULL_MS: u64 = 20500;

fn positions() -> [SummonLocation; 4] {
    [
        (2757.48, -3111.52, 3.92699),
        (2762.05, -3084.47, 2.1293),
        (2778.91, -3114.14, 5.28835),
        (2781.87, -3088.19, 0.907571),
    ]
    .map(|(x, y, orientation)| SummonLocation {
        x,
        y,
        z: 267.768,
        orientation,
        lifetime_ms: 60000,
        despawn: SummonDespawn::CorpseTimed,
    })
}

pub(crate) fn reached_home(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        respawn(ctx, &unit);
    }
}

fn replace(boss: &WorldEntity, add: &WorldEntity, summoner: Option<u64>) -> bool {
    add.entry == UNDERSTUDY
        && add.instance_id == boss.instance_id
        && add.map_id == boss.map_id
        && summoner == Some(boss.guid)
}

pub(super) fn respawn(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.entry != INSTRUCTOR || boss.map_id != 533 || boss.instance_id == 0 || boss.dead {
        return;
    }
    let units = ctx.db.game_world_entity();
    let origins = ctx.db.game_creature_ai_summon_origin();
    let old: Vec<_> = units
        .by_entry()
        .filter(UNDERSTUDY)
        .filter(|u| {
            replace(
                boss,
                u,
                origins
                    .creature_guid()
                    .find(u.guid)
                    .map(|r| r.summoner_guid),
            )
        })
        .map(|u| u.guid)
        .collect();
    for guid in old {
        crate::creatures::despawn_creature_entity(ctx, guid);
    }
    for location in positions() {
        if let Ok(guid) = place_temporary_summon(ctx, boss, UNDERSTUDY, location) {
            if let Some(mut add) = units.guid().find(guid) {
                add.emote_state = 333;
                add.update(ctx);
            }
        }
    }
}

// Both rows for a given tank must be read before changing either one.
fn exchange(
    a: u64,
    b: u64,
    first: u64,
    second: u64,
    mut read: impl FnMut(u64, u64) -> i64,
    mut credit: impl FnMut(u64, u64, i64),
) {
    for tank in [first, second] {
        let delta = read(b, tank) - read(a, tank);
        credit(a, tank, delta);
        credit(b, tank, -delta);
        if first == second {
            break;
        }
    }
}

fn pull(ctx: &ReducerContext, stalagg: &WorldEntity, first: u64) -> Option<()> {
    let units = ctx.db.game_world_entity();
    let feugen = units.by_entry().filter(FEUGEN).find(|u| {
        !u.dead && u.health != 0 && crate::helpers::in_same_partition(u, 533, stalagg.instance_id)
    })?;
    let second = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(feugen.guid)?
        .target_guid;
    units.guid().find(second).filter(|u| !u.dead)?;
    exchange(
        stalagg.guid,
        feugen.guid,
        first,
        second,
        |boss, tank| threat::threat_of(ctx, boss, tank),
        |boss, tank, delta| threat::credit_threat(ctx, boss, tank, delta),
    );
    for (boss, target) in [(stalagg, second), (&feugen, first)] {
        spell::interrupt_scripted(ctx, boss.guid, 0, true);
        cast(
            ctx,
            boss,
            28337,
            target,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
    cycle::direct_attack(ctx, stalagg.guid, second);
    cycle::direct_attack(ctx, feugen.guid, first);
    Some(())
}

pub(super) fn magnetic_pull(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    victim: u64,
    now: u64,
    due: u64,
) -> u64 {
    if now < due {
        due
    } else if pull(ctx, unit, victim).is_some() {
        now + PULL_MS
    } else {
        now + 100
    }
}

#[test]
fn razuvious_replaces_only_his_own_four_understudies() {
    let boss = WorldEntity::blank(11, 533, 1, [0.; 4]);
    let mut add = WorldEntity::blank(12, 533, 1, [0.; 4]);
    add.entry = UNDERSTUDY;
    assert!(replace(&boss, &add, Some(11)));
    assert!(!replace(&boss, &add, None));
    assert!(!replace(&boss, &add, Some(10)));
    add.instance_id = 2;
    assert!(!replace(&boss, &add, Some(11)));
    let group = positions();
    assert_eq!(group.len(), 4);
    assert_eq!(group[1].x, 2762.05);
    assert!(group
        .iter()
        .all(|p| p.lifetime_ms == 60000 && matches!(p.despawn, SummonDespawn::CorpseTimed)));
}

#[test]
fn magnetic_pull_exchanges_both_tanks_threat_including_negative_deltas() {
    let original = [[70, 5, 8], [0, 92, 11]];
    let mut changed = original;
    exchange(
        0,
        1,
        0,
        1,
        |a, b| original[a as usize][b as usize],
        |a, b, delta| changed[a as usize][b as usize] += delta,
    );
    assert_eq!(changed, [[0, 92, 8], [70, 5, 11]]);
    assert_eq!(PULL_MS, 20500);
}
