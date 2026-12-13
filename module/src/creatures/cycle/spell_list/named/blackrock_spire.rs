//! vmangos blackrock_spire/{boss_overlord_wyrmthalak,boss_the_beast,ubrs_trash}.cpp
use super::super::slot_target;
use super::{cast, fixed, rolled, ListCaster, ListTimers, Named, Reset, SpellListSink};
use crate::creatures::{eventai::mobility::SummonDespawn, SummonLocation};
use lyracore_shared::creature_spell_list::SlotTarget::{RandomThreat, Victim};

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    // One extra engagement timer tracks the unspent summon or opening charge.
    let opening = named.actions.len();
    if timers.ready_ms.len() != opening + 1 {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.push(now);
    }
    for (index, mut action) in named.actions.iter().copied().enumerate() {
        if now < timers.ready_ms[index] {
            continue;
        }
        let spell = action.slot.spell_id;
        if matches!(spell, 15749 | 16636) && timers.ready_ms[opening] != u64::MAX {
            action.slot.target = Victim;
        }
        let started = if spell == 11972 {
            // Choose first, then check that same attacker for a non-melee cast.
            let Some(target) = slot_target(w, caster, &action.slot) else {
                continue;
            };
            if !w.list_caster_is_casting(target) || !w.list_roll().is_multiple_of(4) {
                continue;
            }
            action.slot.target = Victim;
            cast(
                w,
                &ListCaster {
                    victim: target,
                    ..caster.clone()
                },
                action,
                timers,
                now,
            )
        } else {
            cast(w, caster, action, timers, now)
        };
        // The Veteran changes targets even after a refusal. The Beast retries its victim.
        if spell == 15749 || (spell == 16636 && started) {
            timers.ready_ms[opening] = u64::MAX;
        }
        if started || action.reset == Reset::OnAttempt {
            timers.ready_ms[index] = now + rolled(w, action.slot.repeat_ms);
        }
    }
    if named.entry == 9568
        && timers.ready_ms[opening] != u64::MAX
        && crate::creatures::ai::hp_pct_below(named.health, named.max_health, 51)
    {
        for (entry, x, y, z, orientation) in [
            (9216, -39.35538, -513.4565, 88.472046, 4.679872),
            (9268, -49.87588, -511.89694, 88.19516, 4.613114),
        ] {
            let at = SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 10000,
                despawn: SummonDespawn::TimedOutOfCombat,
            };
            let random = fixed(0, RandomThreat { select_flags: 0 }, 0, 0);
            let target = slot_target(w, caster, &random.slot).unwrap_or(caster.victim);
            w.summon_attacker(caster.guid, entry, at, target);
        }
        timers.ready_ms[opening] = u64::MAX;
    }
    timers.next_pass_ms = *timers.ready_ms.iter().min().unwrap();
}
