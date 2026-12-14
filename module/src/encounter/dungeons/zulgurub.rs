//! instance_zulgurub::UpdateHakkarPowerStacks. Thekal uses field 6, skipping Ohgan.
use super::{
    get_encounter_state, key, living, upsert_state_row, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS,
};
use crate::creatures::eventai::mobility;
use crate::encounter::{get_encounter_data, ENCOUNTER_NOT_STARTED};
use crate::{game_creature_spawn, game_world_entity, spell, WorldEntity};
use spacetimedb::ReducerContext;

pub(crate) mod creatures;
pub(crate) mod jeklik;

pub(crate) const MAP: u32 = 309;
const HAKKAR: u32 = 14834;
const POWER: u32 = 24692;
const PRIESTS: [(u32, u32); 5] = [(14515, 1), (14517, 2), (14507, 3), (14510, 4), (14509, 6)];
// Thekal's EventAI notification also writes the raw field through conditions::record.
const DONE: u32 = 3;

pub(super) const GAHZRANKA: u32 = key(MAP, 12);
const GAHZRANKA_ENTRY: u32 = 15114;
const CAMERA_SHAKE: u32 = 12816;

/// ProcessEventId_event_summon_gahzranka (event 9104 from the Mudskunk Lure). Only an
/// unstarted encounter accepts it. The shake precedes the lookup, as in vmangos.
pub(crate) fn fished(ctx: &ReducerContext, caster: &WorldEntity) {
    let instance = caster.instance_id;
    if !caster.is_player()
        || caster.map_id != MAP
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || get_encounter_state(ctx, instance, GAHZRANKA) != ENCOUNTER_NOT_STARTED
    {
        return;
    }
    let _ = spell::cast_triggered(
        ctx,
        caster.guid,
        CAMERA_SHAKE,
        caster.level as u8,
        caster.guid,
    );
    let Some(spawn) = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((GAHZRANKA_ENTRY, MAP))
        .find(|spawn| spawn.instance_id == instance)
    else {
        return;
    };
    upsert_state_row(ctx, instance, GAHZRANKA, ENCOUNTER_IN_PROGRESS, 0);
    // Creature::Respawn leaves a living Gahz'ranka where he is.
    let living = ctx
        .db
        .game_world_entity()
        .guid()
        .find(spawn.guid)
        .is_some_and(|unit| !unit.dead);
    if !living {
        if let Err(error) = mobility::respawn(ctx, MAP, instance, spawn.guid, false) {
            spacetimedb::log::warn!("Gahz'ranka in instance {instance}: {error}");
        }
    }
}

/// boss_gahzrankaAI: Aggro marks the encounter in progress and Reset clears an unfinished one.
pub(super) fn gahzranka_combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    let instance = unit.instance_id;
    if unit.entry != GAHZRANKA_ENTRY
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
    {
        return;
    }
    if let Some(state) = gahzranka_state(get_encounter_state(ctx, instance, GAHZRANKA), engaged) {
        upsert_state_row(ctx, instance, GAHZRANKA, state, 0);
    }
}

fn gahzranka_state(state: u8, engaged: bool) -> Option<u8> {
    match (state, engaged) {
        (ENCOUNTER_DONE, _) => None,
        (_, true) => Some(ENCOUNTER_IN_PROGRESS),
        (_, false) => Some(ENCOUNTER_NOT_STARTED),
    }
}

pub(super) fn encounter(entry: u32) -> Option<u32> {
    PRIESTS
        .iter()
        .find(|&&(npc, _)| npc == entry)
        .map(|&(_, field)| key(MAP, field))
}

fn needed(mut data: impl FnMut(u32) -> u32) -> u8 {
    PRIESTS
        .iter()
        .filter(|&&(_, field)| data(key(MAP, field)) != DONE)
        .count() as u8
}

// InstanceData::SetData(TYPE_HAKKAR_POWER, 0) recalculates the stacks from priest deaths.
pub(crate) fn power_down(ctx: &ReducerContext, caster: u64) {
    if let Some(source) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|unit| unit.map_id == MAP && unit.instance_id != 0)
    {
        refresh(ctx, &source);
    }
}

fn refresh(ctx: &ReducerContext, source: &WorldEntity) {
    let Some(boss) = living(ctx, source, HAKKAR) else {
        return;
    };
    let stacks = needed(|id| get_encounter_data(ctx, boss.instance_id, id));
    let rows: Vec<_> = spell::auras_on(ctx, boss.guid)
        .filter(|a| a.spell_id == POWER)
        .collect();
    if stacks == 0 {
        spell::shed_auras(ctx, rows);
    } else if rows.is_empty() {
        for _ in 0..stacks {
            spell::cast::resolve::apply_script_auras(ctx, POWER, boss.guid, &boss, true);
        }
    } else {
        for mut row in rows {
            if row.stacks != stacks {
                row.stacks = stacks;
                let projections = spell::AuraProjections::of(POWER, row.eff_kind, row.eff_p0);
                row.update(ctx);
                projections.refresh(ctx, boss.guid);
            }
        }
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    creatures::created(ctx, unit);
    if unit.entry == GAHZRANKA_ENTRY {
        super::approach_home(
            ctx,
            unit.guid,
            BEACH,
            BEACH_FACING,
            (-11709.348, -1749.965, 8.733),
            false,
        );
    }
    if unit.entry == HAKKAR || encounter(unit.entry).is_some() {
        refresh(ctx, unit);
    }
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    if boss.entry == jeklik::BOSS {
        jeklik::forget(ctx, boss.guid);
    }
    upsert_state_row(ctx, boss.instance_id, id, ENCOUNTER_DONE, DONE);
    refresh(ctx, boss);
}

#[test]
fn hakkar_counts_unfinished_priests_only() {
    let mut finished = vec![key(MAP, 5)];
    for (i, entry) in [14509, 14517, 14507, 14510, 14515].into_iter().enumerate() {
        assert_eq!(
            needed(|id| if finished.contains(&id) { DONE } else { 2 }),
            5 - i as u8
        );
        finished.push(encounter(entry).unwrap());
    }
    assert_eq!(
        needed(|id| if finished.contains(&id) { DONE } else { 0 }),
        0
    );
    for entry in [11347, 11348, 11391, HAKKAR] {
        assert_eq!(encounter(entry), None);
    }
}

#[test]
fn gahzranka_resets_until_he_dies_and_answers_only_an_unstarted_lure() {
    assert_eq!(
        gahzranka_state(ENCOUNTER_NOT_STARTED, true),
        Some(ENCOUNTER_IN_PROGRESS)
    );
    assert_eq!(
        gahzranka_state(ENCOUNTER_IN_PROGRESS, false),
        Some(ENCOUNTER_NOT_STARTED)
    );
    assert_eq!(gahzranka_state(ENCOUNTER_DONE, true), None);
    assert_eq!(gahzranka_state(ENCOUNTER_DONE, false), None);
    assert_eq!(GAHZRANKA, key(309, 12));
    assert_eq!(
        super::death_event(GAHZRANKA_ENTRY, || true),
        Some((MAP, GAHZRANKA))
    );
    assert_eq!(encounter(GAHZRANKA_ENTRY), None);
}

const BEACH: (f32, f32, f32) = (-11688.95, -1777.21, 12.593);
const BEACH_FACING: f32 = 5.81;

fn hide_seconds(state: u8) -> Option<i64> {
    (state != ENCOUNTER_IN_PROGRESS).then_some(259_200)
}

/// CheckSpawnStatus runs on creation as well as after a natural respawn.
/// The lure can still force a respawn while this deadline is pending.
pub(crate) fn hide_unfished(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry != GAHZRANKA_ENTRY || unit.map_id != MAP || unit.instance_id == 0 {
        return false;
    }
    let Some(seconds) = hide_seconds(get_encounter_state(ctx, unit.instance_id, GAHZRANKA)) else {
        return false;
    };
    crate::creatures::despawn_creature_entity(ctx, unit.guid);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(unit.guid) {
        spawn.respawn_at =
            crate::time::now(ctx) + spacetimedb::TimeDuration::from_micros(seconds * 1_000_000);
        spawns.guid().update(spawn);
    }
    true
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != GAHZRANKA_ENTRY || unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    match point {
        0 => {
            super::face(ctx, unit.guid, 5.3478);
            super::approach_point(ctx, unit.guid, BEACH, false, 1);
        }
        1 => super::face(ctx, unit.guid, BEACH_FACING),
        _ => {}
    }
}

#[test]
fn only_a_fished_gahzranka_can_leave_the_water() {
    for state in [
        ENCOUNTER_NOT_STARTED,
        ENCOUNTER_DONE,
        super::ENCOUNTER_FAILED,
    ] {
        assert_eq!(hide_seconds(state), Some(72 * 3600));
    }
    assert_eq!(hide_seconds(ENCOUNTER_IN_PROGRESS), None);
    assert_eq!(
        hide_seconds(gahzranka_state(ENCOUNTER_IN_PROGRESS, false).unwrap()),
        Some(259_200)
    );
}
