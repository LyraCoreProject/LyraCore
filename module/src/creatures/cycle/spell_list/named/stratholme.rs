//! vmangos stratholme boss_magistrate_barthilas.cpp and boss_nerubenkan.cpp UpdateAI.
use super::super::slot_target;
use super::{cast, fixed, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use lyracore_shared::creature_spell_list::{
    cast_flag::INTERRUPT_PREVIOUS,
    SlotTarget::{Caster, RandomThreat},
};

pub(super) const BARTHILAS: u32 = 10435;
pub(super) const NERUBENKAN: u32 = 10437;
pub(super) const ENCASING_WEBS: u32 = 4962;
pub(super) const CRYPT_SCARAB: u32 = 10577;
pub(super) const UNDEAD_SCARAB: u32 = 10876;

// CastSpell(m_creature, SPELL_FURIOUS_ANGER, false) bypasses DoCastSpellIfCan's busy check.
const FURIOUS_ANGER: Action = fixed(16791, Caster, 5000, 4000).flags(INTERRUPT_PREVIOUS);
// AngerCount stops the casts after the 26th attempt.
const ANGER_ATTEMPTS: u64 = 26;
const RAISE_SCARAB: Action = retry(
    0,
    RandomThreat { select_flags: 0 },
    (3000, 3000),
    (6000, 10000),
);

pub(super) fn handles(entry: u32) -> bool {
    matches!(entry, BARTHILAS | NERUBENKAN)
}

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let timed = named.actions.len() + 1;
    // The extra timer comes after the rotation; the state after it is not a deadline.
    let (extra, state) = match named.entry {
        BARTHILAS => (FURIOUS_ANGER, 1),
        _ => (RAISE_SCARAB, 2),
    };
    if timers.ready_ms.len() != timed + state {
        timers.ready_ms = named
            .actions
            .iter()
            .chain([&extra])
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.resize(timed + state, 0);
    }
    let webs = named.entry == NERUBENKAN;
    let finish = |timers: &mut ListTimers| {
        // A webbed victim is checked on every update until the web is gone.
        timers.next_pass_ms = if webs && timers.ready_ms[timed] != 0 {
            now
        } else {
            timers.ready_ms[..timed]
                .iter()
                .copied()
                .min()
                .unwrap_or(now)
        };
    };
    if named.entry == BARTHILAS {
        // UpdateAI uses timer < diff, and returns for the update once AngerCount passes 25.
        if now > timers.ready_ms[timed - 1] {
            timers.ready_ms[timed - 1] = now + 4000;
            if timers.ready_ms[timed] >= ANGER_ATTEMPTS {
                finish(timers);
                return;
            }
            timers.ready_ms[timed] += 1;
            cast(w, caster, extra, timers, now);
        }
    } else {
        restore_webbed_threat(w, caster, timers, timed);
    }
    for (index, action) in named.actions.iter().copied().enumerate() {
        if now <= timers.ready_ms[index] {
            continue;
        }
        let started = cast(w, caster, action, timers, now);
        if started && action.slot.spell_id == ENCASING_WEBS {
            timers.ready_ms[timed] = caster.victim;
            timers.ready_ms[timed + 1] = u64::try_from(w.victim_threat(caster)).unwrap_or(0);
            w.scale_victim_threat(caster, -100);
        }
        if started || action.reset == super::Reset::OnAttempt {
            timers.ready_ms[index] = now + rolled(w, action.slot.repeat_ms);
        }
    }
    if webs && now > timers.ready_ms[timed - 1] {
        if let Some(target) = slot_target(w, caster, &extra.slot) {
            // RaiseUndeadScarab(target, urand(0, 1) != 0): 4, 6 or 8 crypt scarabs, else one.
            let (entry, count) = if !w.list_roll().is_multiple_of(2) {
                (CRYPT_SCARAB, 4 + 2 * (w.list_roll() % 3))
            } else {
                (UNDEAD_SCARAB, 1)
            };
            w.raise_scarabs(caster.guid, entry, count, target);
            timers.ready_ms[timed - 1] = now + rolled(w, extra.slot.repeat_ms);
        }
    }
    finish(timers);
}

// The webbed victim gets back the threat it had once the web is gone. A player who left the map
// loses the claim.
fn restore_webbed_threat<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    timed: usize,
) {
    let webbed = timers.ready_ms[timed];
    if webbed == 0 || w.list_unit_has_aura(webbed, ENCASING_WEBS) {
        return;
    }
    let threat = i64::try_from(timers.ready_ms[timed + 1]).unwrap_or(i64::MAX);
    w.restore_threat(caster.guid, webbed, threat);
    timers.ready_ms[timed] = 0;
    timers.ready_ms[timed + 1] = 0;
}
