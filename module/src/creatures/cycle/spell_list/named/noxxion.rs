//! boss_noxxionAI checks both casts before splitting, then freezes all three timers.
use super::{cast, retry, Action, ListCaster, ListTimers, SpellListSink};
use lyracore_shared::creature_spell_list::SlotTarget::Victim;

pub(super) const ACTIONS: &[Action] = &[
    retry(21687, Victim, (7000, 7000), (9000, 9000)),
    retry(22916, Victim, (16000, 16000), (12000, 12000)),
];

pub(super) fn update<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    if timers.ready_ms.len() != 3 {
        timers.ready_ms = ACTIONS
            .iter()
            .map(|a| now + u64::from(a.slot.initial_ms.0))
            .chain([now + 19000])
            .collect();
    }
    for (i, action) in ACTIONS.iter().enumerate() {
        if now > timers.ready_ms[i] && cast(w, caster, *action, timers, now) {
            timers.ready_ms[i] = now + u64::from(action.slot.repeat_ms.0);
        }
    }
    if now > timers.ready_ms[2] {
        let pause = crate::encounter::dungeons::maraudon::HIDDEN_MS;
        timers.ready_ms[2] = now + 40000;
        for due in &mut timers.ready_ms {
            *due += pause;
        }
        timers.next_pass_ms = now + pause;
        timers.cast_spell_id = 0;
        timers.cast_ends_ms = 0;
        w.interrupt_list_caster(caster.guid);
        w.noxxion_split(caster.guid, caster.victim);
    }
}
