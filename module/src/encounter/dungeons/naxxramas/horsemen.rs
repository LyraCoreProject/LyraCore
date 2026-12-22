//! vMaNGOS d9173eca boss_four_horsemen.cpp and instance_naxxramas.cpp TYPE_FOUR_HORSEMEN.
//! Each rider's death counts toward one shared completion. A rider that reaches home
//! fails the attempt, clears the count and raises the fallen.
use super::*;
use crate::encounter::get_encounter_data;
use crate::threat::{scale_all_threat, ScaleAllThreat};
use crate::world;
use lyracore_package_delta::packed_gameobject_spawn_guid;

pub(crate) const ID: u32 = key(MAP, 8);
const RIDERS: [u32; 4] = [16062, 16063, 16064, 16065];
const ZELIEK: u32 = 16063;
const SPIRITS: [u32; 4] = [16775, 16776, 16777, 16778];
const SPIRIT_RANGE: f32 = 300.0;
// GO_CHEST_HORSEMEN_NORM. DoRespawnGameObject keeps its default MINUTE.
const CHEST: u64 = packed_gameobject_spawn_guid(533039);
const CHEST_SECONDS: u32 = 60;
const ARGENT_DAWN: u32 = 529;
const FIRST_MARK_MS: u64 = 20000;
const MARK_MS: u64 = 12000;
// A failed DoCastSpellIfCan leaves the timer expired, so the next AI update retries.
const MARK_RETRY_MS: u64 = 100;

#[table(
    accessor = game_horseman_mark,
    name = "volatile_game_horseman_mark",
    scheduled(cast_horseman_mark),
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct HorsemanMark {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    pub instance: u64,
}
crate::outside_table_catalog!(game_horseman_mark);

pub(crate) fn rider(entry: u32) -> bool {
    RIDERS.contains(&entry)
}

// m_uiGhostId: the Summon Spirit spell each rider casts as it dies.
fn ghost_spell(entry: u32) -> Option<u32> {
    match entry {
        16062 => Some(28928),
        16063 => Some(28934),
        16064 => Some(28932),
        16065 => Some(28931),
        _ => None,
    }
}

fn mark_spell(entry: u32) -> Option<u32> {
    match entry {
        16062 => Some(28834),
        16063 => Some(28835),
        16064 => Some(28832),
        16065 => Some(28833),
        _ => None,
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_horseman_mark().by_instance().delete(instance);
}

fn arm_mark(ctx: &ReducerContext, rider: &WorldEntity, delay_ms: u64) {
    let marks = ctx.db.game_horseman_mark();
    marks.creature_guid().delete(rider.guid);
    marks.insert(HorsemanMark {
        scheduled_id: 0,
        scheduled_at: time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch(((time::now_ms(ctx) + delay_ms) * 1000) as i64),
        ),
        creature_guid: rider.guid,
        instance: rider.instance_id,
    });
}

/// SetData(SPECIAL) from one rider's JustDied: the state and death count after it.
fn after_death(count: u32) -> (u8, u32) {
    let count = count + 1;
    if count >= 4 {
        (ENCOUNTER_DONE, count)
    } else {
        (SPECIAL, count)
    }
}

fn next_mark(cast: bool) -> u64 {
    if cast {
        MARK_MS
    } else {
        MARK_RETRY_MS
    }
}

/// Aggro marks the attempt in progress and starts the rider's Mark timer from Reset.
/// JustReachedHome fails the attempt for every state but completion.
pub(crate) fn combat(ctx: &ReducerContext, rider: &WorldEntity, engaged: bool) {
    let instance = rider.instance_id;
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let state = get_encounter_state(ctx, instance, ID);
    if engaged {
        if rider.dead {
            return;
        }
        if ctx
            .db
            .game_horseman_mark()
            .creature_guid()
            .find(rider.guid)
            .is_none()
        {
            arm_mark(ctx, rider, FIRST_MARK_MS);
        }
        if state != ENCOUNTER_IN_PROGRESS && state != ENCOUNTER_DONE {
            let count = get_encounter_data(ctx, instance, ID);
            upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, count);
        }
        return;
    }
    ctx.db
        .game_horseman_mark()
        .creature_guid()
        .delete(rider.guid);
    if state == ENCOUNTER_DONE {
        return;
    }
    upsert_state_row(ctx, instance, ID, ENCOUNTER_FAILED, 0);
    for entry in RIDERS {
        let Some(spawn) = ctx
            .db
            .game_creature_spawn()
            .by_entry_map()
            .filter((entry, MAP))
            .find(|spawn| spawn.instance_id == instance)
        else {
            continue;
        };
        let fallen = ctx
            .db
            .game_world_entity()
            .guid()
            .find(spawn.guid)
            .is_none_or(|unit| unit.dead);
        if fallen && spawn.life_seq != 0 {
            if let Err(error) = mobility::respawn(ctx, MAP, instance, spawn.guid, false) {
                spacetimedb::log::warn!("Horseman {entry} in instance {instance}: {error}");
            }
        }
    }
}

pub(crate) fn died(ctx: &ReducerContext, rider: &WorldEntity) {
    let instance = rider.instance_id;
    ctx.db
        .game_horseman_mark()
        .creature_guid()
        .delete(rider.guid);
    if let Some(spell_id) = ghost_spell(rider.entry) {
        let _ = spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: rider.guid,
                caster_level: rider.level as u8,
                spell_id,
                mode: spell::CreatureSpellStartMode::Triggered,
                target: spell::CreatureSpellTarget::Unit(rider.guid),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::DeadCreatureCallback,
            },
        );
    }
    if get_encounter_state(ctx, instance, ID) == ENCOUNTER_DONE {
        return;
    }
    let (state, count) = after_death(get_encounter_data(ctx, instance, ID));
    upsert_state_row(ctx, instance, ID, state, count);
    if state == ENCOUNTER_DONE {
        complete(ctx, rider);
    }
}

fn complete(ctx: &ReducerContext, rider: &WorldEntity) {
    let instance = rider.instance_id;
    // An absent or already visible chest must not prevent completion.
    if let Err(error) =
        crate::gameobject::summon_from_relay(ctx, (MAP, instance), CHEST, CHEST_SECONDS)
    {
        spacetimedb::log::debug!("Four Horsemen chest in instance {instance}: {error}");
    }
    // GetCreatureListWithEntryInGrid around Zeliek, who keeps his place after death.
    let centre = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(ZELIEK)
        .find(|u| u.map_id == MAP && u.instance_id == instance)
        .map_or_else(|| world::position(ctx, rider), |z| world::position(ctx, &z));
    let spirits: Vec<u64> = SPIRITS
        .into_iter()
        .flat_map(|entry| ctx.db.game_world_entity().by_entry().filter(entry))
        .filter(|u| {
            u.map_id == MAP
                && u.instance_id == instance
                && world::position(ctx, u).dist_sq(&centre) <= SPIRIT_RANGE * SPIRIT_RANGE
        })
        .map(|u| u.guid)
        .collect();
    for guid in spirits {
        crate::creatures::despawn_creature_entity(ctx, guid);
    }
    for player in crate::instance::players_in(ctx, MAP, instance) {
        crate::reputation::grant_reputation(ctx, player, ARGENT_DAWN, 100);
    }
}

#[reducer]
pub fn cast_horseman_mark(ctx: &ReducerContext, timer: HorsemanMark) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_horseman_mark()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
    {
        return;
    }
    let Some(rider) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.creature_guid)
        .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == timer.instance)
    else {
        return;
    };
    let Some(spell_id) = mark_spell(rider.entry) else {
        return;
    };
    if !crate::combat::is_engaged(ctx, rider.guid) {
        return;
    }
    let landed = cast(ctx, &rider, spell_id);
    if landed {
        scale_all_threat(
            ctx,
            ScaleAllThreat {
                creature_guid: rider.guid,
                percent: -50,
            },
        );
    }
    arm_mark(ctx, &rider, next_mark(landed));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encounter::ENCOUNTER_NOT_STARTED;

    #[test]
    fn the_fourth_rider_death_completes_the_shared_counter() {
        assert_eq!(after_death(0), (SPECIAL, 1));
        assert_eq!(after_death(1), (SPECIAL, 2));
        assert_eq!(after_death(2), (SPECIAL, 3));
        assert_eq!(after_death(3), (ENCOUNTER_DONE, 4));
        // A wipe stores zero, so the next attempt needs all four deaths again.
        assert_eq!(after_death(0).1, 1);
        assert_ne!(ENCOUNTER_NOT_STARTED, SPECIAL);
        assert_eq!(death_event(16063, || true), Some((MAP, ID)));
        for entry in RIDERS {
            assert!(rider(entry));
            assert_eq!(death_event(entry, || true), Some((MAP, ID)));
        }
        for spirit in SPIRITS {
            assert!(!rider(spirit));
            assert_eq!(death_event(spirit, || false), None);
        }
    }

    #[test]
    fn each_rider_repeats_its_own_mark_twelve_seconds_after_a_cast() {
        assert_eq!(
            RIDERS.map(mark_spell),
            [Some(28834), Some(28835), Some(28832), Some(28833)]
        );
        assert_eq!(mark_spell(16775), None);
        // Each rider leaves the spirit that the fourth death clears.
        assert_eq!(
            RIDERS.map(ghost_spell),
            [Some(28928), Some(28934), Some(28932), Some(28931)]
        );
        assert_eq!(FIRST_MARK_MS, 20000);
        assert_eq!(next_mark(true), 12000);
        assert_eq!(next_mark(false), MARK_RETRY_MS);
        // modifyThreatPercent(-50) halves every entry on the list.
        assert_eq!(crate::threat::threat_after_percent_scale(1001, -50), 500);
    }
}
