//! boss_high_inquisitor_fairbanksAI::UpdateAI (scarlet_monastery) in its own order, with its
//! uint32 countdowns. Dispel_Timer never counts down, so Dispel Magic never casts.
use super::{cast, fixed, Action, ListCaster, ListTimers, Named, SpellListSink};
use lyracore_shared::creature_spell_list::SlotTarget::{Caster, RandomThreatNotTop, Victim};

pub(crate) const ENTRY: u32 = 4542;
pub(super) const ACTIONS: &[Action] = &[
    fixed(12039, Caster, 30000, 30000), // Heal
    fixed(12096, RandomThreatNotTop { select_flags: 0 }, 40000, 40000), // Fear
    fixed(8399, Victim, 30000, 30000),  // Sleep, aimed at the top of the threat list
    fixed(11647, Caster, 0, 0),         // Power Word: Shield
    fixed(8282, Victim, 10000, 25000),  // Curse of Blood
];
// `ready_ms` holds the Heal, Fear, Sleep and Curse countdowns, then whether the shield is spent.
const HEAL: usize = 0;
const FEAR: usize = 1;
const SLEEP: usize = 2;
const CURSE: usize = 3;
const SHIELD: usize = 4;

/// `Heal_Timer < diff` with health or a cast in the way runs `Heal_Timer -= diff` and wraps,
/// which leaves Heal unavailable for the rest of the engagement.
fn heal_countdown(timer: u64, diff: u64, able: bool) -> (bool, u64) {
    if able && timer < diff {
        return (true, 30000);
    }
    (false, u64::from((timer as u32).wrapping_sub(diff as u32)))
}

// Every other timer resets on the attempt, whatever the cast does.
fn due(timer: &mut u64, diff: u64, reset: u64) -> bool {
    if *timer < diff {
        *timer = reset;
        return true;
    }
    *timer -= diff;
    false
}

fn health_at_most(named: &Named, pct: u64) -> bool {
    u64::from(named.health) * 100 <= u64::from(named.max_health) * pct
}

pub(super) fn update(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    if timers.ready_ms.len() != ACTIONS.len() {
        timers.ready_ms = vec![30000, 40000, 30000, 10000, 0];
    }
    let diff = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    let low = health_at_most(&named, 25);

    let able = low && !w.list_caster_is_casting(caster.guid);
    let (heal, remaining) = heal_countdown(timers.ready_ms[HEAL], diff, able);
    timers.ready_ms[HEAL] = remaining;
    if heal {
        cast(w, caster, ACTIONS[HEAL], timers, now);
    }

    let mut fear = timers.ready_ms[FEAR];
    if due(&mut fear, diff, 40000) {
        cast(w, caster, ACTIONS[FEAR], timers, now);
    }
    timers.ready_ms[FEAR] = fear;

    let mut sleep = timers.ready_ms[SLEEP];
    if due(&mut sleep, diff, 30000) {
        let action = ACTIONS[SLEEP];
        if let Some(top) = w.list_threat(caster.guid, &action.slot).first() {
            let aimed = ListCaster {
                victim: top.guid,
                ..caster.clone()
            };
            cast(w, &aimed, action, timers, now);
        }
    }
    timers.ready_ms[SLEEP] = sleep;

    if timers.ready_ms[SHIELD] == 0 && low {
        cast(w, caster, ACTIONS[3], timers, now);
        timers.ready_ms[SHIELD] = 1;
    }

    let mut curse = timers.ready_ms[CURSE];
    if due(&mut curse, diff, 25000) {
        cast(w, caster, ACTIONS[4], timers, now);
    }
    timers.ready_ms[CURSE] = curse;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fairbanks_heal_wraps_its_timer_when_due_above_a_quarter_health() {
        assert_eq!(heal_countdown(30000, 100, true), (false, 29900));
        assert_eq!(heal_countdown(99, 100, true), (true, 30000));
        let (healed, left) = heal_countdown(99, 100, false);
        assert!(!healed);
        assert_eq!(left, u64::from(u32::MAX));
        // A wrapped timer never comes due again in practice.
        assert!(!heal_countdown(left, 100, true).0);
    }

    #[test]
    fn fairbanks_resets_his_other_timers_on_the_attempt() {
        let mut timer = 100;
        assert!(!due(&mut timer, 100, 40000));
        assert_eq!(timer, 0);
        assert!(due(&mut timer, 1, 40000));
        assert_eq!(timer, 40000);
    }
}
