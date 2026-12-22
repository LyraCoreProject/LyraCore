//! boss_tomb_of_seven.cpp::UpdateAI. Only the most recent challenger is
//! checked for a wipe. Earlier dwarves can still be fighting when the next joins.
use super::*;
use crate::creatures::{
    eventai::{start_zone_combat, RelayFlagOperation},
    presentation::{apply_relay_faction, apply_relay_unit_flags},
};
use crate::{game_melee_attack, CreatureSpawn};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, Table, TimeDuration};

const ORDER: [u32; 7] = [9035, 9038, 9040, 9037, 9036, 9034, DOOMREL];

#[derive(SpacetimeType, Clone, Copy, PartialEq, Debug)]
pub enum TombStep {
    Call(u8),
    Check(u8),
}

impl TombStep {
    fn next(self) -> Option<(i64, Self)> {
        match self {
            Self::Call(i) if usize::from(i) + 1 < ORDER.len() => Some((25, Self::Check(i))),
            Self::Check(i) => Some((5, Self::Call(i + 1))),
            // Doom'rel himself reports JustReachedHome or JustDied.
            Self::Call(_) => None,
        }
    }
}

#[table(accessor = game_tomb_timer, name = "volatile_game_tomb_timer", scheduled(advance_tomb))]
pub struct TombTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub step: TombStep,
}
crate::outside_table_catalog!(game_tomb_timer);

fn dwarf(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<CreatureSpawn> {
    ctx.db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, MAP))
        .find(|spawn| spawn.instance_id == instance)
}

fn disposition(ctx: &ReducerContext, guid: u64, hostile: bool) {
    const IMMUNE_TO_PLAYER: u32 = 0x100;
    let (faction, operation) = if hostile {
        (54, RelayFlagOperation::Remove)
    } else {
        (35, RelayFlagOperation::Add)
    };
    if let Err(error) = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, operation)
        .and_then(|()| apply_relay_faction(ctx, guid, faction, false))
    {
        spacetimedb::log::warn!("Tomb dwarf {guid}: {error}");
    } else if hostile {
        start_zone_combat(ctx, guid);
    }
}

pub(crate) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id == MAP && unit.instance_id != 0 && ORDER.contains(&unit.entry) {
        disposition(ctx, unit.guid, false);
    }
}

fn restore(ctx: &ReducerContext, mut spawn: CreatureSpawn) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(spawn.guid) {
        if !unit.dead {
            disposition(ctx, unit.guid, false);
            return;
        }
        crate::creatures::despawn_creature_entity(ctx, spawn.guid);
    }
    // The corpse may already have decayed. In both cases the normal spawn
    // hook restores immunity and faction on the new life.
    spawn.respawn_at = crate::time::now(ctx);
    ctx.db.game_creature_spawn().guid().update(spawn);
}

pub(super) fn transition(ctx: &ReducerContext, instance: u64, signal: EncounterSignal) {
    ctx.db.game_tomb_timer().instance().delete(instance);
    match signal {
        EncounterSignal::Begin => advance(ctx, instance, TombStep::Call(0)),
        EncounterSignal::Fail | EncounterSignal::Reset => {
            for entry in ORDER {
                if let Some(spawn) = dwarf(ctx, instance, entry) {
                    restore(ctx, spawn);
                }
            }
        }
        _ => {}
    }
}

fn has_victim(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    crate::creatures::cycle::reselect_victim(ctx, unit.guid);
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)
        .and_then(|attack| ctx.db.game_world_entity().guid().find(attack.target_guid))
        .is_some_and(|victim| !victim.dead && crate::combat::may_harm(ctx, unit, &victim))
}

fn wiped(alive: bool, has_victim: impl FnOnce() -> bool) -> bool {
    alive && !has_victim()
}

fn advance(ctx: &ReducerContext, instance: u64, step: TombStep) {
    let (TombStep::Call(i) | TombStep::Check(i)) = step;
    if let Some(spawn) = dwarf(ctx, instance, ORDER[usize::from(i)]) {
        let unit = ctx.db.game_world_entity().guid().find(spawn.guid);
        match step {
            TombStep::Call(_) => {
                if unit.is_some_and(|unit| !unit.dead) {
                    disposition(ctx, spawn.guid, true);
                } else {
                    restore(ctx, spawn);
                }
            }
            TombStep::Check(_) => {
                if unit.is_some_and(|unit| wiped(!unit.dead, || has_victim(ctx, &unit))) {
                    let signal = EncounterSignal::Fail;
                    if let Some(change) = tomb(ENCOUNTER_IN_PROGRESS, signal, DOOMREL) {
                        apply_tomb(ctx, instance, signal, change);
                    }
                    return;
                }
            }
        }
    }
    if let Some((seconds, step)) = step.next() {
        let now = crate::time::now(ctx);
        let due = now
            .checked_add(TimeDuration::from_micros(seconds * 1_000_000))
            .unwrap_or(now);
        ctx.db.game_tomb_timer().insert(TombTimer {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(ctx, due),
            instance,
            step,
        });
    }
}

#[reducer]
pub fn advance_tomb(ctx: &ReducerContext, timer: TombTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_tomb_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if crate::instance::run_is_live(ctx, timer.instance, MAP)
        && get_encounter_state(ctx, timer.instance, TOMB) == ENCOUNTER_IN_PROGRESS
    {
        advance(ctx, timer.instance, timer.step);
    }
}

#[test]
fn only_a_living_dwarf_without_a_victim_fails_the_tomb() {
    assert!(!wiped(false, || unreachable!()));
    assert!(!wiped(true, || true));
    assert!(wiped(true, || false));
}

#[test]
fn tomb_calls_every_thirty_seconds_and_stops_checking_at_doomrel() {
    let mut step = TombStep::Call(0);
    let mut time = 0;
    for (i, entry) in [9035, 9038, 9040, 9037, 9036, 9034, 9039]
        .into_iter()
        .enumerate()
    {
        assert_eq!(step, TombStep::Call(i as u8));
        assert_eq!(ORDER[i], entry);
        assert_eq!(time, i as i64 * 30);
        if entry == DOOMREL {
            assert_eq!(step.next(), None);
            break;
        }
        let (delay, check) = step.next().unwrap();
        assert_eq!((delay, check), (25, TombStep::Check(i as u8)));
        let (wait, call) = check.next().unwrap();
        time += delay + wait;
        step = call;
    }
}
