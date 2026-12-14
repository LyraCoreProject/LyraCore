//! Alzzin the Wildshaper, instance_dire_maul.cpp. Each form pauses the other two.
use super::{cast, fixed, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use crate::creatures::ai::hp_pct_below;
use lyracore_shared::creature_spell_list::{
    cast_flag::AURA_NOT_PRESENT,
    select_flag::{PLAYER, POWER_MANA},
    SlotTarget::{Caster, RandomThreat, Victim},
};

pub(super) const ALZZIN: &[Action] = &[
    retry(22662, Victim, (2000, 5000), (8000, 10000)).flags(AURA_NOT_PRESENT),
    retry(
        22661,
        RandomThreat {
            select_flags: PLAYER | POWER_MANA,
        },
        (5000, 10000),
        (12000, 15000),
    ),
    retry(22689, Victim, (3000, 7000), (8000, 10000)).flags(AURA_NOT_PRESENT),
    retry(19319, Victim, (5000, 10000), (8000, 15000)),
    retry(10101, Victim, (6000, 11000), (16000, 20000)),
    retry(22691, Victim, (5000, 10000), (16000, 20000)),
    retry(7948, Caster, (5000, 8000), (10000, 15000)).flags(AURA_NOT_PRESENT),
    retry(22128, Caster, (1000, 3000), (10000, 15000)).flags(AURA_NOT_PRESENT),
];

const CHANGE: usize = ALZZIN.len();
const FORM: usize = CHANGE + 1;
const SUMMONED: usize = FORM + 1;
const LEASH: usize = SUMMONED + 1;
const FORMS: [u32; 3] = [0, 22660, 22688];

pub(super) fn update(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) -> bool {
    if timers.ready_ms.len() != LEASH + 1 {
        timers.ready_ms = ALZZIN
            .iter()
            .map(|a| rolled(w, a.slot.initial_ms))
            .collect();
        timers
            .ready_ms
            .extend([rolled(w, (12000, 15000)), 0, 0, 3000]);
        timers.next_pass_ms = now;
    }
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    if timers.ready_ms[SUMMONED] == 0 && hp_pct_below(named.health, named.max_health, 45) {
        timers.ready_ms[SUMMONED] = 1;
        w.alzzin_wave(caster.guid, caster.victim);
    }
    if timers.ready_ms[LEASH] < elapsed {
        timers.ready_ms[LEASH] = 3000;
        if w.evade_outside_alzzin_room(caster.guid) {
            return false;
        }
    } else {
        timers.ready_ms[LEASH] -= elapsed;
    }
    let mut form = timers.ready_ms[FORM] as usize;
    if timers.ready_ms[CHANGE] < elapsed {
        let next = [[1, 2], [0, 2], [0, 1]][form][(w.list_roll() % 2) as usize];
        if next != 0 {
            cast(w, caster, fixed(FORMS[next], Caster, 0, 0), timers, now);
        }
        if form != 0 {
            w.alzzin_remove_form(caster.guid, FORMS[form]);
        }
        form = next;
        timers.ready_ms[FORM] = form as u64;
        timers.ready_ms[CHANGE] = rolled(w, (12000, 15000));
    } else {
        timers.ready_ms[CHANGE] -= elapsed;
    }
    for (i, &action) in ALZZIN.iter().enumerate() {
        if i != 7 && ![0..2, 2..4, 4..7][form].contains(&i) {
            continue;
        }
        if timers.ready_ms[i] >= elapsed {
            timers.ready_ms[i] -= elapsed;
            continue;
        }
        if (i == 6 && !hp_pct_below(named.health, named.max_health, 50)) || (i == 7 && form != 0) {
            continue;
        }
        if cast(w, caster, action, timers, now) {
            timers.ready_ms[i] = rolled(w, action.slot.repeat_ms);
        }
    }
    true
}

// battleground_alterac.cpp: leave an expired timer ready while the effect is present.
pub(super) fn already_active(
    w: &impl SpellListSink,
    caster: &ListCaster,
    entry: u32,
    spell: u32,
) -> bool {
    match (entry, spell) {
        (13236, 15786) => w
            .list_units_near(caster, 20)
            .iter()
            .any(|u| u.entry == 2630 && !u.dead),
        (13284, 12550) => w.list_unit_has_aura(caster.guid, spell),
        _ => false,
    }
}
