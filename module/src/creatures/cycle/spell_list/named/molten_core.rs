//! vmangos d9173eca burning_steppes/molten_core. EventMap bosses have
//! explicit failure delays. Countdown scripts retry on the next update.
use super::super::{friends, in_creature_search, meets_selection, pick, ListTimers};
use super::{
    attempt, fixed, retry, rolled, Action, Attempt, ListCaster, Named, SpellListSink, INTERRUPTING,
};
use lyracore_shared::creature_spell_list::{
    cast_flag, select_flag,
    SlotTarget::{self, Caster, RandomThreat, Victim},
};

const RANDOM: SlotTarget = RandomThreat { select_flags: 0 };
const PLAYER: SlotTarget = RandomThreat {
    select_flags: select_flag::PLAYER,
};

const SHAZZRAH: &[Action] = &[
    retry(19712, Victim, (2000, 2000), (3000, 5000)),
    retry(19713, Victim, (10000, 10000), (20000, 20000)).flags(cast_flag::AURA_NOT_PRESENT),
    retry(19714, Caster, (5000, 5000), (7000, 14000)),
    retry(19715, Victim, (15000, 15000), (16000, 18000)),
    retry(23138, Caster, (25000, 30000), (25000, 35000)).flags(cast_flag::TRIGGERED),
];
const GEHENNAS: &[Action] = &[
    retry(19717, RANDOM, (6000, 12000), (6000, 12000)),
    retry(19716, Caster, (5000, 10000), (25000, 30000)),
    retry(19728, RANDOM, (3000, 6000), (3000, 6000)),
    retry(19729, Victim, (3000, 6000), (3000, 6000)),
];
const LUCIFRON: &[Action] = &[
    fixed(19702, Caster, 10000, 20000),
    fixed(19703, Caster, 20000, 15000),
    fixed(19460, RANDOM, 6000, 6000),
];
const SULFURON: &[Action] = &[
    retry(19778, Victim, (15000, 15000), (15000, 20000)),
    retry(19779, Caster, (13000, 13000), (20000, 26000)),
    retry(19780, Victim, (6000, 6000), (12000, 15000)),
    retry(19781, RANDOM, (2000, 2000), (12000, 16000)),
    retry(19777, Victim, (10000, 10000), (15000, 18000)),
];
const GEDDON: &[Action] = &[
    fixed(20478, Caster, 0, 0).flags(cast_flag::TRIGGERED | cast_flag::INTERRUPT_PREVIOUS),
    retry(20475, PLAYER, (15000, 20000), (12000, 15000)),
    retry(19659, Caster, (10000, 15000), (20000, 30000)),
    retry(19695, Caster, (18000, 24000), (18000, 24000)),
];
const FIREWALKER: &[Action] = &[
    fixed(19636, Caster, 6000, 12000),
    fixed(19635, Victim, 20000, 20000),
    fixed(19637, RANDOM, 0, 1000),
];
const GOLEMAGG: &[Action] = &[
    fixed(20228, RANDOM, 7000, 7000),
    fixed(20553, Caster, 10000, 2000),
    fixed(19798, Victim, 0, 5000),
];
const DEBUFFS: [u32; 6] = [19364, 19365, 19366, 19367, 19369, 19372];
const ANCIENT_HOUND: &[Action] = &[
    retry(19630, Caster, (4000, 7000), (6000, 8000)),
    retry(DEBUFFS[0], Caster, (12000, 15000), (14000, 24000)),
    fixed(19771, Victim, 4000, 6000).flags(cast_flag::ONLY_IN_MELEE),
];
const SURGER: &[Action] = &[retry(19196, Victim, (1000, 2000), (5000, 6000))];
const RAGER: &[Action] = &[fixed(19820, Victim, 7000, 10000)];
const FIRESWORN: &[Action] = &[fixed(15732, Victim, 10000, 20000)];
const GARR: &[Action] = &[
    retry(19492, Caster, (15000, 15000), (15, 20)),
    retry(19496, Caster, (10000, 10000), (10, 15)),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        12259 => GEHENNAS,
        12264 => SHAZZRAH,
        12118 => LUCIFRON,
        12098 => SULFURON,
        12056 => GEDDON,
        11666 => FIREWALKER,
        11988 => GOLEMAGG,
        11672 => RAGER,
        12101 => SURGER,
        11673 => ANCIENT_HOUND,
        12099 => FIRESWORN,
        12057 => GARR,
        _ => return None,
    })
}

fn cast<W: SpellListSink>(
    w: &mut W,
    caster: &ListCaster,
    action: Action,
    timers: &mut ListTimers,
    now: u64,
) -> bool {
    let slot = &action.slot;
    if caster.fleeing
        || (slot.cast_flags & INTERRUPTING == 0 && w.list_caster_is_casting(caster.guid))
    {
        return false;
    }
    let Attempt::Started { busy_ms } = attempt(w, caster, slot, timers, now) else {
        return false;
    };
    if busy_ms != 0 {
        timers.cast_spell_id = slot.spell_id;
        timers.cast_ends_ms = now + u64::from(busy_ms);
    }
    true
}

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let actions = named.actions;
    let ready = &mut timers.ready_ms;
    if ready.len() != actions.len() + usize::from(matches!(named.entry, 11666 | 11673)) {
        *ready = actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        match named.entry {
            11988 => ready[2] = u64::MAX, // DamageTaken schedules the first Earthquake.
            11673 => ready.push(u64::from(DEBUFFS[w.list_roll() as usize % DEBUFFS.len()])),
            11666 => {
                ready[2] = u64::MAX;
                ready.push(0); // remaining Fire Blossoms
            }
            _ => {}
        }
    }
    if named.entry == 12101 {
        // Keep checking for Banish each update, even while Surge is cooling down.
        if named.stunned {
            ready[0] += now.saturating_sub(timers.next_pass_ms);
        } else if ready[0] <= now {
            let action = actions[0];
            let target = w
                .list_threat(caster.guid, &action.slot)
                .into_iter()
                .rev()
                .filter(|unit| {
                    unit.in_spell_range
                        && meets_selection(
                            w,
                            caster,
                            unit,
                            select_flag::PLAYER | select_flag::IN_LOS,
                        )
                })
                .max_by(|a, b| a.distance_yd.total_cmp(&b.distance_yd));
            if let Some(target) = target {
                let aimed = ListCaster {
                    victim: target.guid,
                    ..caster.clone()
                };
                if cast(w, &aimed, action, timers, now) {
                    timers.ready_ms[0] = now + rolled(w, action.slot.repeat_ms);
                }
            }
        }
        timers.next_pass_ms = now;
        return;
    }
    let single = matches!(named.entry, 11988 | 11672 | 12057 | 12099);
    let first = ready[..actions.len()]
        .iter()
        .enumerate()
        .min_by_key(|(_, time)| **time)
        .map(|(i, _)| i);
    for (i, mut action) in actions.iter().copied().enumerate() {
        if now < timers.ready_ms[i] || (single && first != Some(i)) {
            continue;
        }
        if named.entry == 11673 && i == 1 {
            action.slot.spell_id = timers.ready_ms[3] as u32;
        }
        let id = action.slot.spell_id;
        if id == 19771 {
            let mut reach = action.slot;
            reach.cast_flags |= cast_flag::FORCE_CAST;
            if !w.list_slot_allows(caster, &reach, caster.victim) {
                continue;
            }
        }
        if id == 20478 {
            if crate::creatures::ai::hp_pct_below(named.health, named.max_health, 5) {
                cast(w, caster, action, timers, now);
                timers.holds_position = true;
                timers.ready_ms[i] = u64::MAX;
                break;
            }
            continue;
        }
        if id == 19779 {
            let candidates: Vec<_> = friends(w, caster, &action.slot, 45, false)
                .filter(in_creature_search)
                .filter(|unit| unit.in_combat && !w.list_unit_has_aura(unit.guid, id))
                .collect();
            if let Some(victim) = pick(w, &candidates) {
                let aimed = ListCaster {
                    victim,
                    ..caster.clone()
                };
                if !cast(w, &aimed, fixed(id, Victim, 0, 0), timers, now) {
                    break;
                }
            }
        }
        let success = cast(w, caster, action, timers, now);
        if id == 19636 {
            timers.ready_ms[2] = now + 1000;
            timers.ready_ms[3] = 6;
        }
        timers.ready_ms[i] = match id {
            19637 => {
                timers.ready_ms[3] -= 1;
                if timers.ready_ms[3] == 0 {
                    u64::MAX
                } else {
                    now + 1000
                }
            }
            19492 | 19496 if success => now + 1000 * rolled(w, action.slot.repeat_ms),
            19630 | 19771 => now + rolled(w, action.slot.repeat_ms),
            _ if success => now + rolled(w, action.slot.repeat_ms),
            19702 | 19703 => now + 100,
            19460 => u64::MAX,
            _ if single => now + 1000,
            _ => now,
        };
    }
    timers.next_pass_ms = *timers.ready_ms[..actions.len()].iter().min().unwrap();
}
