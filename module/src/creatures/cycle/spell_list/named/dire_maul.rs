//! Dire Maul North, vmangos boss_guardsAI and boss_king_gordokAI.
use super::{cast, fixed, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use lyracore_shared::creature_spell_list::{
    select_flag::{IN_LOS, PLAYER},
    SlotTarget::{Caster, FarthestThreat, RandomThreatNotTop, Victim},
};

const GUARDS: &[Action] = &[
    retry(
        15749,
        FarthestThreat {
            select_flags: PLAYER | IN_LOS,
        },
        (500, 500),
        (12000, 16000),
    ),
    retry(11972, Victim, (8000, 15000), (10000, 15000)),
    retry(14516, Victim, (10000, 20000), (10000, 15000)),
    retry(10101, Victim, (20000, 30000), (20000, 30000)),
    fixed(8269, Caster, 0, 0),
];
const KING: &[Action] = &[
    retry(15572, Victim, (4000, 8000), (5000, 15000)),
    retry(15708, Victim, (15000, 25000), (12000, 20000)),
    retry(16727, Caster, (7000, 8000), (20000, 30000)),
    retry(
        22886,
        RandomThreatNotTop {
            select_flags: PLAYER,
        },
        (9000, 12000),
        (25000, 30000),
    ),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    match entry {
        14321 | 14323 | 14326 => Some(GUARDS),
        11501 => Some(KING),
        _ => None,
    }
}

// The extra deadline is Gordok's link check or Slip'kik's post-charge check.
// Return false when CombatStop has already deleted the engagement's timers.
pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) -> bool {
    let check = named.actions.len();
    if timers.ready_ms.len() != check + 1 {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.push(if named.entry == 11501 {
            now + 2500
        } else {
            u64::MAX
        });
    }
    if named.entry == 14323 && now >= timers.ready_ms[check] {
        timers.ready_ms[check] = u64::MAX;
        if w.list_unit_has_aura(caster.guid, 22856) {
            w.stop_ice_locked_guard(caster.guid);
            return false;
        }
    }
    for (index, &action) in named.actions.iter().enumerate() {
        if now < timers.ready_ms[index] {
            continue;
        }
        match action.slot.spell_id {
            11972 if !w.list_caster_is_casting(caster.victim) => continue,
            8269 => {
                if crate::creatures::ai::hp_pct_below(named.health, named.max_health, 50) {
                    cast(w, caster, action, timers, now);
                    w.guard_enraged(caster);
                    timers.ready_ms[index] = u64::MAX;
                }
                continue;
            }
            15572 => {
                cast(w, caster, action, timers, now);
                let delay = if w.list_aura_stacks(caster.victim, 15572) == 5 {
                    (15000, 25000)
                } else {
                    action.slot.repeat_ms
                };
                timers.ready_ms[index] = now + rolled(w, delay);
                continue;
            }
            _ => {}
        }
        if cast(w, caster, action, timers, now) {
            timers.ready_ms[index] = now + rolled(w, action.slot.repeat_ms);
            if named.entry == 14323 && action.slot.spell_id == 15749 {
                timers.ready_ms[check] = now + 3000;
            }
        }
    }
    if named.entry == 11501 && now >= timers.ready_ms[check] {
        w.check_observer(caster);
        timers.ready_ms[check] = now + 2500;
    }
    timers.next_pass_ms = timers.ready_ms.iter().copied().min().unwrap_or(now);
    true
}
