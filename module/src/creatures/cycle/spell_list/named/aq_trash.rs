//! Ruins of Ahn'Qiraj, vmangos d9173eca ruins_of_ahnqiraj.cpp:233-381,539-603.
//! CreatureAISelector chooses both scripts before the fallback EventAI rows,
//! including Gladiator's death speech. Sandstalker runs creature_spells_scripts 26381.
use super::{cast, fixed, rolled, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::{
    ahnqiraj, current_life_seq, eventai, leg,
    spell_list::{self, game_creature_spell_list_state},
};
use crate::{game_creature_spell_list_slot, game_world_entity, WorldEntity};
use lyracore_shared::creature_spell_list::SlotTarget::{Caster, Victim};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const RUINS: u32 = 509;
const GLADIATOR: u32 = 15324;
const HUNTER: u32 = 15335;
const CONSUME: u32 = 25371;
const BURROW: u32 = 26381;

pub(in crate::creatures) fn scripted(unit: &WorldEntity) -> bool {
    unit.map_id == RUINS && unit.instance_id != 0 && matches!(unit.entry, GLADIATOR | HUNTER)
}

pub(in crate::creatures) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if scripted(unit) {
        reset(ctx, unit);
        eventai::start_zone_combat(ctx, unit.guid);
    }
}

pub(in crate::creatures) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == GLADIATOR && scripted(unit) {
        vengeance(ctx, unit.instance_id, false);
    }
}

pub(in crate::creatures) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == GLADIATOR && crate::instance::run_is_live(ctx, death.instance_id, RUINS) {
        vengeance(ctx, death.instance_id, true);
    }
}

const WAITING: u64 = 0;
const PENDING: u64 = 1;
const ENRAGED: u64 = 2;

// The instance counter is only read as > 0 and every new pull clears it.
// Deliver that edge to engaged peers, including ones awaiting their first update.
fn vengeance(ctx: &ReducerContext, instance: u64, pending: bool) {
    let states = ctx.db.game_creature_spell_list_state();
    for peer in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(&GLADIATOR)
        .filter(|u| {
            u.map_id == RUINS
                && u.instance_id == instance
                && !u.dead
                && crate::combat::is_engaged(ctx, u.guid)
        })
    {
        let mut state = states.creature_guid().find(peer.guid);
        let first_update = state.is_none();
        if first_update && pending && spell_list::set_list(ctx, peer.guid, 0) {
            state = states.creature_guid().find(peer.guid);
        }
        let Some(mut state) = state.filter(|s| s.list_id == 0) else {
            continue;
        };
        if first_update {
            state.slot_ready_ms = gladiator_timers(crate::time::now_ms(ctx));
        }
        if signal(&mut state.slot_ready_ms, pending) {
            states.creature_guid().update(state);
        }
    }
}

fn gladiator_timers(now: u64) -> Vec<u64> {
    vec![now + 4000, now + 9000, WAITING]
}

fn signal(slots: &mut [u64], pending: bool) -> bool {
    let [_, _, status] = slots else { return false };
    let next = if pending { PENDING } else { WAITING };
    if *status == ENRAGED || *status == next {
        return false;
    }
    *status = next;
    true
}

pub(super) fn update<W: SpellListSink>(
    ai: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    if ai.entry == GLADIATOR {
        if timers.ready_ms.len() != 3 {
            timers.ready_ms = gladiator_timers(now);
        }
        if timers.ready_ms[2] == PENDING && cast(w, caster, fixed(25164, Caster, 0, 0), timers, now)
        {
            timers.ready_ms[2] = ENRAGED;
        }
    } else if timers.ready_ms.len() != 6 {
        // Poison, Thrash, Consume, saved GUID, damage deadline and charged flag.
        timers.ready_ms = vec![now + 3000, now + 5000, now + 3000, 0, 0, 0];
    }
    for (i, &action) in ai.actions.iter().enumerate() {
        if ai.entry == HUNTER && i == 1 {
            consume(w, caster, timers, now);
        }
        if now > timers.ready_ms[i] && cast(w, caster, action, timers, now) {
            timers.ready_ms[i] = now + rolled(w, action.slot.repeat_ms);
        }
    }
}

fn consume<W: SpellListSink>(w: &mut W, caster: &ListCaster, timers: &mut ListTimers, now: u64) {
    if now <= timers.ready_ms[2] && timers.ready_ms[3] == 0 {
        return;
    }
    let mut aimed = ListCaster {
        timers: None,
        slots: Vec::new(),
        ..*caster
    };
    if now > timers.ready_ms[2] {
        let action = fixed(CONSUME, Victim, 0, 0);
        if let Some(top) = w
            .list_threat(caster.guid, &action.slot)
            .into_iter()
            .find(|u| u.attackable)
        {
            aimed.victim = top.guid;
            if cast(w, &aimed, action, timers, now) {
                timers.ready_ms[2..].copy_from_slice(&[now + 30000, top.guid, now + 1000, 0]);
            }
        }
    }
    aimed.victim = timers.ready_ms[3];
    if aimed.victim == 0 {
        return;
    }
    if w.list_unit_has_aura(aimed.victim, CONSUME) {
        // This plain 25373 gates UpdateAI's SetHealth. Only the holder's separate
        // Aura::TriggerSpell cast supplies leech damage (spell/periodic_child.rs).
        if now > timers.ready_ms[4] && cast(w, &aimed, fixed(25373, Victim, 0, 0), timers, now) {
            timers.ready_ms[4] = now + 1000;
            timers.ready_ms[5] = 1;
            w.scale_victim_threat(&aimed, -100);
            w.consume_health(caster.guid, aimed.victim);
        }
    } else if timers.ready_ms[5] != 0 && cast(w, &aimed, fixed(25383, Victim, 0, 0), timers, now) {
        timers.ready_ms[5] = 0;
    }
}

fn remaining(health: u32, maximum: u32) -> u32 {
    health.saturating_sub(maximum.div_ceil(10))
}

pub(in crate::creatures) fn consume_health(ctx: &ReducerContext, hunter: u64, victim: u64) {
    let units = ctx.db.game_world_entity();
    let Some(mut source) = units.guid().find(hunter).filter(|u| !u.dead) else {
        return;
    };
    leg::stop(ctx, &mut source);
    source.update(ctx);
    let Some(mut target) = units.guid().find(victim) else {
        return;
    };
    if !target.dead {
        target.health = remaining(target.health, target.max_health);
        if target.health != 0 {
            target.update(ctx);
            return;
        }
        if target.is_player() {
            crate::combat::kill_player(ctx, victim, hunter);
        } else {
            crate::combat::kill_creature(ctx, victim, Some(hunter));
        }
    }
    // UpdateAI restores full health independently of KilledUnit's heal cast.
    if !units.guid().find(victim).is_some_and(|v| v.dead) {
        return;
    }
    if let Some(mut live) = units.guid().find(hunter).filter(|u| !u.dead) {
        live.health = live.max_health;
        live.update(ctx);
    }
}

pub(in crate::creatures) fn slay(ctx: &ReducerContext, hunter: u64, victim: u64) {
    let units = ctx.db.game_world_entity();
    let Some(unit) = units
        .guid()
        .find(hunter)
        .filter(|u| u.entry == HUNTER && scripted(u) && !u.dead)
    else {
        return;
    };
    if ctx
        .db
        .game_creature_spell_list_state()
        .creature_guid()
        .find(hunter)
        .is_some_and(|s| {
            s.list_id == 0 && s.slot_ready_ms.len() == 6 && s.slot_ready_ms[3] == victim
        })
    {
        ahnqiraj::cast(
            ctx,
            &unit,
            25378,
            hunter,
            crate::spell::CreatureSpellStartMode::Direct,
        );
    }
}

#[table(
    accessor = game_sandstalker_attack,
    name = "volatile_game_sandstalker_attack",
    scheduled(sandstalker_attack),
)]
pub struct SandstalkerAttack {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub guid: u64,
    pub life: u64,
    pub target: u64,
}
crate::outside_table_catalog!(game_sandstalker_attack);

fn burrow_script(
    list: u32,
    spell: u32,
    script: u32,
    guid: u64,
) -> Option<crate::threat::ScaleAllThreat> {
    (list == 153230 && spell == BURROW && script == BURROW).then_some(
        crate::threat::ScaleAllThreat {
            creature_guid: guid,
            percent: -100,
        },
    )
}

pub(in crate::creatures) fn burrowed(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    list: u32,
    target: u64,
) {
    if unit.entry != 15323 || unit.map_id != RUINS || unit.instance_id == 0 {
        return;
    }
    let Some(reset) = ctx
        .db
        .game_creature_spell_list_slot()
        .id()
        .find(u64::from(list) * 8)
        .and_then(|s| burrow_script(list, s.spell_id, s.script_id, unit.guid))
    else {
        return;
    };
    crate::threat::scale_all_threat(ctx, reset);
    let at = crate::time::now(ctx) + TimeDuration::from_micros(1_000_000);
    ctx.db.game_sandstalker_attack().insert(SandstalkerAttack {
        id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        guid: unit.guid,
        life: current_life_seq(ctx, unit.guid),
        target,
    });
}

#[reducer]
pub fn sandstalker_attack(ctx: &ReducerContext, row: SandstalkerAttack) {
    if crate::time::scheduler_authorized(ctx)
        && current_life_seq(ctx, row.guid) == row.life
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.guid)
            .is_some_and(|unit| {
                unit.entry == 15323 && unit.map_id == RUINS && unit.instance_id != 0 && !unit.dead
            })
    {
        let _ = crate::combat::apply_start_attack(ctx, row.guid, row.target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandstalker_burrow_resets_all_threat_only_for_the_scripted_slot() {
        let reset = burrow_script(153230, 26381, 26381, 17).unwrap();
        assert_eq!((reset.creature_guid, reset.percent), (17, -100));
        assert!(burrow_script(153230, 26381, 0, 17).is_none());
        assert!(burrow_script(153230, 1, 26381, 17).is_none());
        assert!(burrow_script(153231, 26381, 26381, 17).is_none());
    }

    #[test]
    fn consume_subtracts_a_tenth_of_maximum_and_truncates_the_result() {
        assert_eq!(remaining(40, 100), 30);
        assert_eq!(remaining(40, 101), 29);
        assert_eq!(remaining(9, 100), 0);
    }

    #[test]
    fn a_new_pull_cancels_pending_vengeance_but_cannot_rearm_an_enraged_peer() {
        let mut slots = gladiator_timers(100);
        assert!(signal(&mut slots, true));
        assert_eq!(slots, [4100, 9100, PENDING]);
        assert!(signal(&mut slots, false));
        assert_eq!(slots, [4100, 9100, WAITING]);
        slots[2] = ENRAGED;
        assert!(!signal(&mut slots, false));
        assert!(!signal(&mut slots, true));
        assert_eq!(slots[2], ENRAGED);
    }
}
