//! vmangos instance_dire_maul.cpp GordokBruteAI::UpdateAI.
use super::{cast, fixed, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::ai::hp_pct_below;
use lyracore_shared::creature_spell_list::{
    cast_flag::INTERRUPT_PREVIOUS,
    SlotTarget::{Caster, Victim},
};

pub(super) const ENTRY: u32 = crate::creatures::dire_maul_brute::ENTRY;
const BRUISING_BLOW: usize = 0;
const PUMMEL: usize = 1;
const BACKHAND: usize = 2;
const UPPERCUT: usize = 3;
// The last slot holds whether the brute has enraged, not a deadline.
const ENRAGED: usize = 4;
pub(super) const ACTIONS: &[Action] = &[
    retry(22572, Victim, (6000, 6000), (3000, 8000)),
    retry(15615, Victim, (5000, 5000), (8000, 10000)),
    retry(6253, Victim, (2000, 2000), (5000, 9000)),
    retry(18072, Victim, (0, 0), (6000, 10000)),
    // CastSpell(m_creature, SPELL_ENRAGE, false) skips DoCastSpellIfCan's busy check.
    fixed(15716, Caster, 0, 0).flags(INTERRUPT_PREVIOUS),
];

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let actions = named.actions;
    if timers.ready_ms.len() != actions.len() {
        // A zero timer passes `timer < diff` on the first update.
        timers.ready_ms = actions[..ENRAGED]
            .iter()
            .map(|a| match a.slot.initial_ms {
                (0, 0) => now.saturating_sub(1),
                range => now + rolled(w, range),
            })
            .collect();
        timers.ready_ms.push(0);
    }
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    let (health, max) = (u64::from(named.health), u64::from(named.max_health));
    // GetHealthPercent() > 30.0f and < 30.0f: exactly 30 percent is neither.
    let above = health * 100 > max * 30;
    let below = hp_pct_below(named.health, named.max_health, 30);
    let attempt = |w: &mut W, timers: &mut ListTimers, index: usize, allowed: bool| {
        if now > timers.ready_ms[index] && allowed && cast(w, caster, actions[index], timers, now) {
            timers.ready_ms[index] = now + rolled(w, actions[index].slot.repeat_ms);
        }
    };
    attempt(w, timers, BRUISING_BLOW, above);
    let pummel = above && now > timers.ready_ms[PUMMEL] && w.list_caster_is_casting(caster.victim);
    attempt(w, timers, PUMMEL, pummel);
    if below && timers.ready_ms[ENRAGED] == 0 {
        w.gordok_brute_enrage(caster.guid);
        cast(w, caster, actions[ENRAGED], timers, now);
        timers.ready_ms[ENRAGED] = 1;
    }
    // Backhand counts down only once the enraged brute is below 30 percent.
    if below && timers.ready_ms[ENRAGED] != 0 {
        attempt(w, timers, BACKHAND, true);
    } else {
        timers.ready_ms[BACKHAND] = timers.ready_ms[BACKHAND].saturating_add(elapsed);
    }
    attempt(w, timers, UPPERCUT, true);
}
