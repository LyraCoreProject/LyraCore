//! instance_shadowfang_keep.cpp and the map 33 movement and generic scripts.
use super::*;
use crate::creatures::{
    eventai::{mobility::game_creature_ai_summon_origin, relay::start_script},
    presentation::apply_relay_stand_state,
};
use crate::encounter::{
    get_encounter_data, EncounterBinding, EncounterSignal, ENCOUNTER_NOT_STARTED,
};
use lyracore_shared::eventai::ScriptTable;
use spacetimedb::TimeDuration;

pub(super) const COURTYARD: u32 = key(SHADOWFANG, 1);
const INTRO: u32 = key(SHADOWFANG, 5);
const VOIDWALKERS: u32 = key(SHADOWFANG, 6);
// Private release latches, separate from the six script fields.
pub(super) const SILVERLAINE: u32 = key(SHADOWFANG, 7);
pub(super) const SPRINGVALE: u32 = key(SHADOWFANG, 8);
const WOLFGUARD: u32 = 3854;

fn patrol(delay: u32) -> Option<u32> {
    match delay {
        7201 => Some(SILVERLAINE),
        7202 => Some(SPRINGVALE),
        _ => None,
    }
}

pub(super) fn hidden(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    let done = |id| get_encounter_state(ctx, spawn.instance_id, id) == ENCOUNTER_DONE;
    match spawn.entry {
        // A dormant instance copy has neither visibility nor combat until released.
        WOLFGUARD => !patrol(spawn.respawn_secs).is_some_and(done),
        10000 => done(INTRO),
        _ => false,
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    let result = match unit.entry {
        WOLFGUARD => apply_relay_faction(ctx, unit.guid, 17, false),
        4444 if get_encounter_state(ctx, unit.instance_id, INTRO) == ENCOUNTER_DONE => {
            apply_relay_stand_state(ctx, unit.guid, 7)
        }
        4275 => {
            // Only Fenrus's temporary Arugal runs generic_scripts 427403.
            let boss = ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(unit.guid)
                .and_then(|origin| ctx.db.game_world_entity().guid().find(origin.summoner_guid));
            if boss.is_some_and(|boss| {
                boss.entry == 4274 && boss.instance_id == unit.instance_id && boss.dead
            }) {
                start_script(ctx, ScriptTable::Generic, 427403, unit.guid, 0);
            }
            return;
        }
        _ => return,
    };
    if let Err(error) = result {
        spacetimedb::log::warn!("Shadowfang creature {}: {error}", unit.guid);
    }
}

// Spell::EffectDummy 6700 ends the intro. Leave Arugal's copy dormant so
// visibility cannot return on a later respawn or instance population pass.
pub(crate) fn portal(ctx: &ReducerContext, target: u64) -> bool {
    let Some(arugal) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|unit| {
            !unit.is_player()
                && unit.entry == 10000
                && unit.map_id == SHADOWFANG
                && unit.instance_id != 0
        })
    else {
        return false;
    };
    upsert_state_row(ctx, arugal.instance_id, INTRO, ENCOUNTER_DONE, 0);
    crate::creatures::despawn_creature_entity(ctx, target);
    true
}

// Script 9536 runs fourteen seconds after its summoner dies.
pub(crate) fn summons_voidwalker(relay_id: u32, boss: &WorldEntity, entry: u32) -> bool {
    relay_id == 9536
        && boss.map_id == SHADOWFANG
        && boss.instance_id != 0
        && boss.entry == 4274
        && entry == 4627
}

fn release_delay(id: u32, respawn_secs: u32, dx: f32, dy: f32, dz: f32) -> Option<TimeDuration> {
    (patrol(respawn_secs) == Some(id) && dx * dx + dy * dy + dz * dz <= 400.0 * 400.0)
        .then(|| TimeDuration::from_micros(6_000_000))
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    if get_encounter_state(ctx, boss.instance_id, id) == ENCOUNTER_DONE {
        return;
    }
    upsert_state_row(ctx, boss.instance_id, id, ENCOUNTER_DONE, 0);
    match id {
        NANDOS => set_object(ctx, boss, 18971, true),
        SILVERLAINE | SPRINGVALE => {
            let now = crate::time::now(ctx);
            let at = crate::world::position(ctx, boss);
            let spawns = ctx.db.game_creature_spawn();
            for mut spawn in spawns.by_entry_map().filter((WOLFGUARD, SHADOWFANG)) {
                if spawn.instance_id != boss.instance_id {
                    continue;
                }
                if let Some(delay) = release_delay(
                    id,
                    spawn.respawn_secs,
                    spawn.x - at.x,
                    spawn.y - at.y,
                    spawn.z - at.z,
                ) {
                    spawn.respawn_at = now.checked_add(delay).unwrap_or(now);
                    spawns.guid().update(spawn);
                }
            }
        }
        // Fenrus opens the sorcerer's door only on object recreation.
        _ => {}
    }
}

fn voidwalker_death(count: u32, signal: EncounterSignal) -> Option<(u32, bool)> {
    (signal == EncounterSignal::Complete).then(|| {
        let next = count.saturating_add(1);
        (next, next > 3)
    })
}

pub(crate) fn apply(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    binding: EncounterBinding,
    signal: EncounterSignal,
) -> Result<(), String> {
    use EncounterBinding::*;
    use EncounterSignal::*;
    let instance = unit.instance_id;
    let id = match (binding, unit.entry) {
        (ShadowfangKeepCourtyard, 3849 | 3850) if signal == Complete => COURTYARD,
        (ShadowfangKeepIntro, 10000) if signal == Complete => INTRO,
        (ShadowfangKeepRethilgore, 3914) => RETHILGORE,
        (ShadowfangKeepFenrus, 4274) => FENRUS,
        (ShadowfangKeepNandos, 3927) => NANDOS,
        (ShadowfangKeepVoidwalker, 4627) => {
            if let Some((count, open)) =
                voidwalker_death(get_encounter_data(ctx, instance, VOIDWALKERS), signal)
            {
                upsert_state_row(ctx, instance, VOIDWALKERS, ENCOUNTER_NOT_STARTED, count);
                if open {
                    set_object(ctx, unit, 18972, true);
                }
            }
            return Ok(());
        }
        _ => {
            return Err(format!(
                "invalid Shadowfang source {} for {binding:?}",
                unit.entry
            ))
        }
    };
    let state = match signal {
        Begin => ENCOUNTER_IN_PROGRESS,
        Fail => ENCOUNTER_FAILED,
        Reset => ENCOUNTER_NOT_STARTED,
        Complete => ENCOUNTER_DONE,
        _ => return Err(format!("invalid Shadowfang signal {signal:?}")),
    };
    if state == ENCOUNTER_DONE && matches!(id, RETHILGORE | FENRUS | NANDOS) {
        died(ctx, unit, id);
    } else {
        upsert_state_row(ctx, instance, id, state, 0);
        if id == COURTYARD {
            set_object(ctx, unit, 18895, true);
        }
    }
    Ok(())
}

#[test]
fn wolfguards_wait_for_their_own_boss_in_range() {
    for (entry, delay) in [(3887, 7201), (4278, 7202)] {
        assert_eq!(
            death_event(entry, || false),
            patrol(delay).map(|id| (33, id))
        );
    }
    assert_ne!(patrol(7201), patrol(7202));
    assert_eq!(patrol(7200), None);
    assert_eq!(
        release_delay(SILVERLAINE, 7201, 240.0, 320.0, 0.0),
        Some(TimeDuration::from_micros(6_000_000))
    );
    assert_eq!(release_delay(SPRINGVALE, 7201, 0.0, 0.0, 0.0), None);
    assert_eq!(release_delay(SPRINGVALE, 7202, 240.0, 320.0, 1.0), None);
}

#[test]
fn voidwalker_evades_do_not_reset_the_four_death_count() {
    use EncounterSignal::*;
    let mut count = 0;
    for expected in 1..=4 {
        assert_eq!(voidwalker_death(count, Begin), None);
        assert_eq!(voidwalker_death(count, Fail), None);
        let (next, open) = voidwalker_death(count, Complete).unwrap();
        assert_eq!(open, expected == 4);
        count = next;
        assert_eq!(count, expected);
    }
}
