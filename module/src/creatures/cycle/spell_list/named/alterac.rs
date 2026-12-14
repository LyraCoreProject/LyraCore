//! battlegrounds/battleground_alterac.cpp, in UpdateAI priority order.
//! The commanders share a script cooldown across their own spells.
use super::super::ListTimers;
use super::{
    attempt, fixed, retry, rolled, Action, Attempt, Condition, ListCaster, Named, SpellListSink,
};
use lyracore_shared::creature_spell_list::{
    cast_flag::TRIGGERED,
    SlotTarget::{Caster, SecondThreat, Victim},
};

const DREK_THAR: &[Action] = &[
    retry(13736, Caster, (8000, 12000), (12000, 16000)),
    retry(19128, Victim, (18000, 18000), (16000, 24000)),
    retry(28747, Caster, (1000, 1000), (120000, 120000)),
];
const VANNDAR: &[Action] = &[
    retry(19135, Caster, (12000, 20000), (20000, 30000)),
    retry(19136, Victim, (8000, 8000), (8000, 10000)),
    retry(15588, Caster, (5000, 5000), (5000, 8000)),
];
const GALVANGAR: &[Action] = &[
    // Shout starts 1–5 seconds after the initial Whirlwind deadline.
    retry(19134, Victim, (1000, 5000), (24000, 32000)),
    retry(15284, Victim, (4000, 4000), (7000, 9000)),
    retry(16856, Victim, (7000, 7000), (9000, 13000)),
];
const BALINDA: &[Action] = &[
    retry(22746, Victim, (1500, 1500), (12000, 16000)).within(10),
    retry(
        15534,
        SecondThreat { select_flags: 0 },
        (1750, 1750),
        (16000, 20000),
    ),
    retry(5530, Victim, (0, 0), (8000, 12000)),
    retry(20420, Victim, (0, 0), (2500, 3000)),
];
const WARMASTER: &[Action] = &[
    retry(13736, Caster, (12000, 12000), (11000, 13000)),
    retry(8599, Caster, (0, 0), (120000, 120000)),
    retry(20684, Caster, (8000, 8000), (8000, 10000)),
    retry(23511, Caster, (4000, 4000), (14000, 20000)),
];

const LOKHOLAR: &[Action] = &[
    retry(21367, Victim, (10000, 10000), (10000, 12000)),
    retry(21369, Victim, (1000, 1000), (4500, 6500)),
    retry(14907, Victim, (8500, 8500), (8000, 12000)),
    retry(19133, Victim, (4000, 4000), (3000, 5000)),
    retry(15878, Victim, (9000, 9000), (10000, 12000)),
    retry(16869, Victim, (5500, 5500), (8000, 12000)),
];
const IVUS: &[Action] = &[
    retry(20654, Caster, (8500, 8500), (6000, 8000)),
    retry(21670, Victim, (5500, 5500), (3000, 7000)),
    retry(21669, Victim, (7000, 7000), (8000, 12000)),
    retry(21668, Victim, (10000, 10000), (3000, 7000)),
    retry(21667, Victim, (1000, 1000), (1000, 3000)),
];

const HEALING_WAVE: Action = fixed(12492, Caster, 0, 7000).when(Condition::HealthBelow(70));
const THURLOGA: &[Action] = &[
    retry(16006, Victim, (10000, 10000), (15000, 18000)),
    retry(15616, Victim, (5000, 5000), (8000, 9000)),
    retry(15234, Victim, (7500, 7500), (11000, 12000)),
    HEALING_WAVE,
    fixed(15786, Caster, 0, 14000),
];
const SHAMAN: &[Action] = &[
    retry(21401, Victim, (5000, 5000), (5000, 6000)),
    HEALING_WAVE,
    retry(12550, Caster, (0, 0), (9000, 11000)).shield(),
];
const ROOTS: Action = retry(22127, Victim, (3000, 3000), (9000, 13000));
const RENFERAL: &[Action] = &[
    ROOTS,
    fixed(15981, Caster, 10000, 17000).flags(TRIGGERED),
    fixed(21668, Victim, 0, 7000),
];
const DRUID: &[Action] = &[
    ROOTS,
    Action {
        reset: super::Reset::OnAttempt,
        ..retry(21668, Victim, (0, 0), (7000, 9500))
    },
];
const RIDER: &[Action] = &[
    retry(22088, Victim, (0, 0), (5000, 5000))
        .within(30)
        .when(Condition::PauseOutsideRange),
    retry(15285, Victim, (8000, 8000), (7500, 7500))
        .within(30)
        .when(Condition::PauseOutsideRange),
    retry(21188, Victim, (13000, 13000), (9000, 9000))
        .within(30)
        .when(Condition::PauseOutsideRange),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        11946 => DREK_THAR,
        11947 => GALVANGAR,
        11948 => VANNDAR,
        11949 => BALINDA,
        13236 => THURLOGA,
        13256 => LOKHOLAR,
        13284 => SHAMAN,
        13419 => IVUS,
        13442 => RENFERAL,
        13443 => DRUID,
        _ if warmaster(entry) => WARMASTER,
        14943..=14948 => RIDER,
        _ => return None,
    })
}

use crate::creatures::alterac_command::warmaster;

pub(super) fn commander(entry: u32) -> bool {
    (11946..=11949).contains(&entry) || warmaster(entry)
}

pub(super) fn update_commander<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    // The last warmaster timer marks the end of the four-second Whirlwind window.
    let window = named.actions.len();
    let warmaster = warmaster(named.entry);
    let mut initial_whirlwind = None;
    if timers.ready_ms.len() != window + usize::from(warmaster) {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        if warmaster {
            timers.ready_ms.push(0);
        } else if named.entry == 11947 {
            let delay = rolled(w, (8000, 12000));
            timers.ready_ms[0] += delay;
            initial_whirlwind = Some(now + delay);
        }
    }
    if now < timers.next_pass_ms || caster.fleeing || w.list_caster_is_casting(caster.guid) {
        return;
    }
    for (index, action) in named.actions.iter().enumerate() {
        if (index == 0 && matches!(named.entry, 11947 | 11949)) || (warmaster && index == 2) {
            let gcd = w.alterac_special(caster.guid, now, initial_whirlwind);
            if gcd > 0 {
                timers.next_pass_ms = now + gcd;
                break;
            }
        }
        if now < timers.ready_ms[index] {
            continue;
        }
        let slot = &action.slot;
        match slot.spell_id {
            28747 | 8599 if u64::from(named.health) * 100 > u64::from(named.max_health) * 30 => {
                continue
            }
            22746 if named.victim_distance >= 10.0 => {
                timers.ready_ms[index] = now + 2000;
                continue;
            }
            5530 if named.victim_distance <= 15.0 => {
                // The reference resets Cone of Cold here, leaving Frostbolt ready.
                timers.ready_ms[0] = now + 2000;
                continue;
            }
            _ => {}
        }
        match attempt(w, caster, slot, timers, now) {
            Attempt::NoTarget if slot.spell_id == 15534 => {
                timers.ready_ms[index] = now + 2000;
                continue;
            }
            Attempt::Started { busy_ms } => {
                if busy_ms > 0 {
                    timers.cast_spell_id = slot.spell_id;
                    timers.cast_ends_ms = now + u64::from(busy_ms);
                }
            }
            _ => continue,
        }
        let whirlwind = slot.spell_id == 13736;
        timers.next_pass_ms = now + if whirlwind { 2000 } else { 1000 };
        timers.ready_ms[index] = if warmaster && whirlwind && now >= timers.ready_ms[window] {
            timers.ready_ms[window] = now + 4000;
            now + 2000
        } else {
            now + rolled(w, slot.repeat_ms)
        };
        break;
    }
}
