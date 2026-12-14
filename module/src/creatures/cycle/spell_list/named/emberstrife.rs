//! vmangos dustwallow_marsh.cpp npc_emberstrifeAI::UpdateAI.
use super::{cast, rolled, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::ai::hp_pct_below;

pub(super) const ENTRY: u32 = 10321;
const FRENZY: u32 = 8269;
const EMOTE_FRENZY: u32 = 7797;
const EMOTE_WEAKENED: u32 = 11476;

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    // Cleave, Flame Breath, Frenzy, then whether the weakened emote has played.
    let weakened = named.actions.len();
    if timers.ready_ms.len() != weakened + 1 {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.push(0);
    }
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    if timers.ready_ms[weakened] == 0 && hp_pct_below(named.health, named.max_health, 11) {
        timers.ready_ms[weakened] = 1;
        w.list_text(caster.guid, EMOTE_WEAKENED);
    }
    for (index, action) in named.actions.iter().copied().enumerate() {
        let frenzy = action.slot.spell_id == FRENZY;
        // The Frenzy timer counts down only below 60 percent.
        if frenzy && !hp_pct_below(named.health, named.max_health, 60) {
            timers.ready_ms[index] = timers.ready_ms[index].saturating_add(elapsed);
            continue;
        }
        // UpdateAI uses timer < diff.
        if now <= timers.ready_ms[index] {
            continue;
        }
        if cast(w, caster, action, timers, now) {
            if frenzy {
                w.list_text(caster.guid, EMOTE_FRENZY);
            }
            timers.ready_ms[index] = now + rolled(w, action.slot.repeat_ms);
        }
    }
}
