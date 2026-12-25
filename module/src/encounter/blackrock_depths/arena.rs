//! npc_grimstone and instance_blackrock_depths::CustomSpellCasted, d9173eca.
use super::*;
use crate::creatures::{
    eventai::{
        mobility::{force_despawn, game_creature_ai_summon_origin, SummonDespawn},
        start_zone_combat,
    },
    place_temporary_summon,
    tick::CreaturePathPoint,
    SummonLocation,
};
use crate::encounter::{dungeons::dialogue::say_by_guid as say, get_encounter_data, script};
use spacetimedb::rand::Rng;

const RING: u32 = BRD;
const THELDREN: u32 = BRD | 30;
const CHALLENGER: u32 = 42;
const GRIMSTONE: u32 = 10096;
const BOSS: u32 = 110;
const FIRST: u32 = 111;
const GATES: [u32; 4] = [161525, 161522, 161524, 161523];
const CROWD: [u32; 7] = [8916, 8896, 8902, 8904, 8893, 8894, 8895];
const MONSTERS: [u32; 6] = [8925, 8926, 8927, 8928, 8933, 8932];

pub(crate) fn may_hide(u: &WorldEntity) -> bool {
    u.entry == GRIMSTONE && u.map_id == MAP
}

pub(crate) fn hidden(ctx: &ReducerContext, u: &WorldEntity) -> bool {
    may_hide(u) && get_encounter_state(ctx, u.instance_id, BRD | 249) == ENCOUNTER_IN_PROGRESS
}

fn spectator(entry: u32, x: f32, y: f32, z: f32) -> bool {
    CROWD.contains(&entry)
        && (-38.63..=-28.63).contains(&z)
        && (x - 595.78).hypot(y + 188.65) < 69.0
}

pub(crate) fn created(ctx: &ReducerContext, u: &WorldEntity) {
    if CROWD.contains(&u.entry)
        && !u.dead
        && get_encounter_state(ctx, u.instance_id, RING) == ENCOUNTER_DONE
    {
        let p = crate::world::position(ctx, u);
        if spectator(u.entry, p.x, p.y, p.z) {
            let _ = crate::creatures::presentation::apply_relay_faction(ctx, u.guid, 15, false);
        }
    }
}

pub(crate) fn challenge(ctx: &ReducerContext, caster: u64) {
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id != 0)
    else {
        return;
    };
    let i = player.instance_id;
    if get_encounter_state(ctx, i, THELDREN) == ENCOUNTER_NOT_STARTED {
        script::remember(ctx, i, CHALLENGER, caster);
        upsert_state_row(ctx, i, THELDREN, ENCOUNTER_IN_PROGRESS, 0);
    }
}

fn roster(active: bool, present: bool, mut roll: impl FnMut(usize) -> usize) -> Vec<u32> {
    if !active {
        return vec![9027 + roll(6) as u32];
    }
    if !present {
        return vec![];
    }
    let mut party = vec![[16053, 16055][roll(2)]];
    for _ in 0..3 {
        party.push([16058, 16051, 16052, 16049, 16050, 16054][roll(6)]);
    }
    party.push(16059);
    party
}

fn spawn(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    entry: u32,
    (x, y, z, orientation): (f32, f32, f32, f32),
) -> Option<u64> {
    place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::WithCorpse,
        },
    )
    .ok()
}

fn fighter(
    ctx: &ReducerContext,
    g: &WorldEntity,
    entry: u32,
    slot: u32,
    at: (f32, f32, f32, f32),
    challenge: bool,
) {
    if let Some(id) = spawn(ctx, g, entry, at) {
        script::remember(ctx, g.instance_id, slot, id);
        let origins = ctx.db.game_creature_ai_summon_origin();
        if let Some(mut o) = origins.creature_guid().find(id) {
            o.home = Some(CreaturePathPoint {
                x: 596.28516,
                y: -188.69894,
                z: -54.132175,
            });
            origins.creature_guid().update(o);
        }
        let (x, y, z) = if challenge {
            (644.3, -175.989, -53.739)
        } else {
            (596.28516, -188.69894, -54.132175)
        };
        let _ = crate::creatures::leg::move_to_point(ctx, id, x, y, z, true);
        start_zone_combat(ctx, id);
    }
}

fn actor(ctx: &ReducerContext, i: u64, field: u32) -> Option<WorldEntity> {
    script::guid(ctx, i, field)
        .and_then(|id| ctx.db.game_world_entity().guid().find(id))
        .filter(|u| u.map_id == MAP && u.instance_id == i)
}

pub(crate) fn enter(ctx: &ReducerContext, p: &WorldEntity) {
    let i = p.instance_id;
    match get_encounter_state(ctx, i, RING) {
        ENCOUNTER_DONE | ENCOUNTER_IN_PROGRESS => return,
        ENCOUNTER_FAILED => {
            if let Some(b) = actor(ctx, i, BOSS) {
                set_door(ctx, i, GATES[3], false);
                let _ = crate::combat::apply_start_attack(ctx, b.guid, p.guid);
                upsert_state_row(ctx, i, RING, ENCOUNTER_IN_PROGRESS, 0);
                later(ctx, i, 2500, DepthsStep::Arena(18));
                return;
            }
        }
        _ => {}
    }
    if spawn(ctx, p, GRIMSTONE, (625.559, -205.618, -52.735, 2.609)).is_some() {
        upsert_state_row(ctx, i, BRD | 249, ENCOUNTER_NOT_STARTED, 0);
        upsert_state_row(ctx, i, RING, ENCOUNTER_IN_PROGRESS, 0);
        later(ctx, i, 1000, DepthsStep::Arena(0));
    }
}

fn wiped(ctx: &ReducerContext, g: &WorldEntity) -> bool {
    let a = crate::world::position(ctx, g);
    !ctx.db
        .game_world_entity()
        .by_cell()
        .filter((MAP, g.instance_id))
        .any(|u| {
            if !u.is_player() || !u.in_combat() {
                return false;
            }
            let b = crate::world::position(ctx, &u);
            (a.x - b.x).hypot(a.y - b.y).hypot(a.z - b.z) < 80.0
        })
}

fn finish(ctx: &ReducerContext, i: u64) {
    upsert_state_row(ctx, i, RING, ENCOUNTER_DONE, 0);
    for entry in CROWD {
        for u in ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .filter(|u| u.instance_id == i && u.map_id == MAP)
        {
            created(ctx, &u);
        }
    }
    if get_encounter_state(ctx, i, THELDREN) == ENCOUNTER_IN_PROGRESS {
        upsert_state_row(ctx, i, THELDREN, ENCOUNTER_DONE, 0);
        for p in ctx
            .db
            .game_world_entity()
            .by_cell()
            .filter((MAP, i))
            .filter(|u| u.is_player())
        {
            crate::quest::credit_kill(ctx, p.guid, 16166, 0);
        }
        // ScriptedInstance::DoRespawnGameObject defaults to one minute.
        let _ = crate::gameobject::summon_from_relay(
            ctx,
            (MAP, i),
            packed_gameobject_spawn_guid(399068),
            60,
        );
    }
}

pub(super) fn advance(ctx: &ReducerContext, i: u64, phase: u8) {
    let Some(g) = living(ctx, i, GRIMSTONE) else {
        return;
    };
    if matches!(phase, 5 | 9 | 10 | 12 | 17) {
        upsert_state_row(
            ctx,
            i,
            BRD | 249,
            if matches!(phase, 5 | 10 | 17) {
                ENCOUNTER_IN_PROGRESS
            } else {
                ENCOUNTER_NOT_STARTED
            },
            0,
        );
        crate::aoi::refresh_entity(ctx, g.guid);
    }
    let gate = |index: usize, open| set_door(ctx, i, GATES[index], open);
    let travel = |n: usize| {
        let (x, y, z, _) = arena_route::ROUTE[n];
        living(ctx, i, GRIMSTONE).map_or(1, |unit| walk(ctx, unit, (x, y, z), false, None))
    };
    let teleport = || {
        let _ = crate::spell::cast_triggered(ctx, g.guid, 6422, g.level as u8, g.guid);
    };
    let (ms, next) = match phase {
        0 => {
            say(ctx, g.guid, 5441);
            gate(3, false);
            (travel(0), 1)
        }
        1 => {
            say(ctx, g.guid, 5442);
            (5000, 2)
        }
        2 => (travel(1), 3),
        3 => {
            say(ctx, g.guid, 5443);
            (7000, 4)
        }
        4 => {
            gate(0, true);
            teleport();
            (3000, 5)
        }
        5..=10 => {
            let (start, count, ms) = WAVES[usize::from(phase - 5)];
            if phase == 5 {
                travel(2);
            }
            if phase == 9 {
                say(ctx, g.guid, 5444);
            }
            if phase == 10 {
                say(ctx, g.guid, 5445);
            }
            let entry = if start == 0 || start == 4 {
                let entry = MONSTERS[ctx.rng().gen_range(0..6)];
                upsert_state_row(ctx, i, RING, ENCOUNTER_IN_PROGRESS, entry);
                entry
            } else {
                get_encounter_data(ctx, i, RING)
            };
            for slot in start..start + count {
                fighter(
                    ctx,
                    &g,
                    entry,
                    FIRST + slot,
                    (608.96, -235.322, -53.907, 1.857),
                    false,
                );
            }
            (ms, phase + 1)
        }
        11 | 18 => {
            let boss = phase == 18;
            let slots = if boss {
                BOSS..BOSS + 1
            } else {
                FIRST..FIRST + 8
            };
            if !slots
                .clone()
                .any(|s| actor(ctx, i, s).is_some_and(|u| !u.dead))
            {
                if boss {
                    (5000, 19)
                } else {
                    (10000, 12)
                }
            } else if wiped(ctx, &g) {
                gate(0, false);
                gate(1, false);
                gate(3, true);
                if boss {
                    upsert_state_row(ctx, i, RING, ENCOUNTER_FAILED, 0);
                } else {
                    for slot in slots {
                        if let Some(u) = actor(ctx, i, slot) {
                            let _ = force_despawn(ctx, u.guid, 0);
                        }
                    }
                    let _ = force_despawn(ctx, g.guid, 0);
                    upsert_state_row(ctx, i, RING, ENCOUNTER_NOT_STARTED, 0);
                }
                return;
            } else {
                (2500, phase)
            }
        }
        12 => {
            gate(0, false);
            (travel(3), 13)
        }
        13 => (travel(4), 14),
        14 => {
            say(ctx, g.guid, 5446);
            (5000, 15)
        }
        15 => {
            gate(1, true);
            (3000, 16)
        }
        16 => {
            teleport();
            (2000, 17)
        }
        17 => {
            let active = get_encounter_state(ctx, i, THELDREN) == ENCOUNTER_IN_PROGRESS;
            let present = actor(ctx, i, CHALLENGER).is_some_and(|u| u.is_player());
            let group = roster(active, present, |n| ctx.rng().gen_range(0..n));
            if group.is_empty() {
                return;
            }
            for (n, entry) in group.into_iter().enumerate() {
                let (slot, x, y, z) = match (active, n) {
                    (true, 0) => (FIRST, 647.3, -176.989, -54.739),
                    (true, 1..=3) => (
                        FIRST + n as u32,
                        645.8,
                        -178.989 + 3.0 * (n - 1) as f32,
                        -53.739,
                    ),
                    _ => (BOSS, 644.3, -175.989, -53.739),
                };
                fighter(ctx, &g, entry, slot, (x, y, z, 3.418), active);
            }
            (2500, 18)
        }
        19 => {
            gate(1, false);
            gate(2, true);
            gate(3, true);
            (travel(5), 20)
        }
        _ => return finish(ctx, i),
    };
    later(ctx, i, ms, DepthsStep::Arena(next));
}

#[test]

fn grimstone_requires_the_challenger_and_draws_damage_dealers_with_replacement() {
    assert_eq!(roster(false, false, |_| 5), [9032]);
    assert!(roster(true, false, |_| unreachable!()).is_empty());
    assert_eq!(
        roster(true, true, |n| n - 1),
        [16055, 16054, 16054, 16054, 16059]
    );
    assert_eq!(
        roster(true, true, |_| 0),
        [16053, 16058, 16058, 16058, 16059]
    );
}

#[test]

fn arena_spectators_only_turn_neutral_inside_the_gallery() {
    assert!(spectator(8916, 595.78, -188.65, -38.63));
    assert!(!spectator(8916, 595.78, -188.65, -54.0));
    assert!(!spectator(8916, 665.0, -188.65, -35.0));
    assert!(!spectator(9545, 595.78, -188.65, -35.0));
}

const WAVES: [(u32, u32, u32); 6] = [
    (0, 1, 3000),
    (1, 2, 4000),
    (3, 1, 12000),
    (4, 1, 3000),
    (5, 2, 4000),
    (7, 1, 2500),
];
#[test]
fn grimstone_calls_two_groups_of_four_before_the_boss() {
    for (n, group) in WAVES.chunks_exact(3).enumerate() {
        assert_eq!(group[0].0, 4 * n as u32);
        assert_eq!(group.iter().map(|w| w.1).sum::<u32>(), 4);
    }
}
