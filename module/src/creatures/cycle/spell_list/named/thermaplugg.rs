//! boss_thermapluggAI::UpdateAI shares both countdowns across the phase change.
use super::{cast, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use lyracore_shared::creature_spell_list::SlotTarget::{Caster, Victim};

pub(super) const ACTIONS: &[Action] = &[
    retry(10101, Victim, (17000, 20000), (17000, 20000)),
    retry(11511, Caster, (10000, 15000), (12000, 17000)),
];

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    // The third slot latches phase two, even after a heal.
    if timers.ready_ms.len() != 3 {
        timers.ready_ms = vec![
            now + rolled(w, ACTIONS[0].slot.initial_ms),
            now + rolled(w, ACTIONS[1].slot.initial_ms),
            0,
        ];
    }
    let phase_change = timers.ready_ms[2] == 0
        && crate::creatures::ai::hp_pct_below(named.health, named.max_health, 50);
    if phase_change {
        timers.ready_ms[2] = 1;
    }
    let phase_two = timers.ready_ms[2] != 0;
    let knock = if phase_two {
        retry(11130, Caster, (0, 0), (12000, 12000))
    } else {
        ACTIONS[0]
    };
    if now > timers.ready_ms[0] && cast(w, caster, knock, timers, now) {
        timers.ready_ms[0] = now + rolled(w, knock.slot.repeat_ms);
    }
    let activate = if phase_two {
        retry(11795, Caster, (0, 0), (6000, 12000))
    } else {
        ACTIONS[1]
    };
    let success = now > timers.ready_ms[1] && cast(w, caster, activate, timers, now);
    if success {
        // Activation repeats roll whole seconds, unlike the initial delay.
        let (min, max) = activate.slot.repeat_ms;
        timers.ready_ms[1] = now + 1000 * rolled(w, (min / 1000, max / 1000));
    }
    let announce = success && rolled(w, (0, 5)) == 0;
    w.thermaplugg_update(caster.guid, phase_change, announce);
    // Check health and independently armed faces on each update with a victim.
    timers.next_pass_ms = 0;
}
