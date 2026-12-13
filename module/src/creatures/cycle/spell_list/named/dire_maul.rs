//! Dire Maul and the Feralas arena. Reuse the independent timers in kalimdor
//! where the script also needs a movement switch, a pause, or a separate check.
use super::super::{meets_selection, slot_target};
use super::{
    cast, fixed, kalimdor, retry, rolled, Action, ListCaster, ListTimers, Named, Reset,
    SpellListSink,
};
use lyracore_shared::creature_spell_list::{
    cast_flag,
    select_flag::{IN_LOS, NO_TOTEM, PLAYER},
    SlotTarget::{Caster, FarthestThreat, RandomThreat, RandomThreatNotTop, Victim},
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
        11480 | 11483 | 11484 | 11490 | 11496..=11498 | 14325 => kalimdor::actions(entry),
        11487 => Some(KALENDRIS),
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
    if !matches!(named.entry, 14321 | 14323 | 14326 | 11501) {
        update_rotation(named, w, caster, timers, now);
        return true;
    }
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

// Mind Blast uses the movement state from the preceding update. The distance
// marker asks Named::for_entry to sample the victim for the switch below.
const KALENDRIS: &[Action] = &[
    retry(17146, Victim, (5000, 10000), (9000, 11000)).flags(cast_flag::AURA_NOT_PRESENT),
    retry(22919, Victim, (10000, 20000), (18000, 23000)),
    retry(17287, Victim, (0, 0), (7000, 10000)).within(30),
    retry(
        7645,
        RandomThreatNotTop {
            select_flags: PLAYER,
        },
        (20000, 30000),
        (25000, 35000),
    ),
    retry(22917, Caster, (0, 0), (0, 0)).below(50),
];

fn ranged(distance: f32, mana: u32, max_mana: u32, visible: impl FnOnce() -> bool) -> bool {
    (5.0..=30.0).contains(&distance)
        && max_mana != 0
        && u64::from(mana) * 20 >= u64::from(max_mana)
        && visible()
}

fn pause(deadlines: &mut [u64], elapsed: u64) {
    for due in deadlines {
        *due = due.saturating_add(elapsed);
    }
}

// Each trash AI returns after the first attempt. Later timers do not even
// decrement on that update, including when the cast was refused.
fn trash_attempt(deadlines: &mut [u64], now: u64, elapsed: u64) -> Option<usize> {
    let index = deadlines.iter().position(|&due| now > due)?;
    pause(&mut deadlines[index + 1..], elapsed);
    Some(index)
}

fn update_rotation(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let extra = named.actions.len();
    let extra_delay = match named.entry {
        14325 => Some((0, 0)),
        11490 => Some((9000, 12000)),
        11496 => Some((50000, 50000)),
        11497 | 11498 => Some((1000, 1000)),
        _ => None,
    };
    // The aberration's second slot is a latch written by DamageTaken. Combat
    // stop discards it together with the spell deadlines.
    let bolt = named.entry == 11480;
    let len = extra + usize::from(extra_delay.is_some() || bolt);
    if timers.ready_ms.len() != len {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        if let Some(delay) = extra_delay {
            timers.ready_ms.push(now + rolled(w, delay));
        } else if bolt {
            timers.ready_ms.push(0);
        }
    }
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    let trash = matches!(named.entry, 11480 | 11483 | 11484);
    if (trash || matches!(named.entry, 11490 | 11496)) && w.list_caster_is_casting(caster.guid) {
        pause(&mut timers.ready_ms[..len - usize::from(bolt)], elapsed);
        return;
    }
    if trash {
        let next = trash_attempt(&mut timers.ready_ms[..extra], now, elapsed);
        timers.holds_position = next.is_some();
        if let Some(i) = next {
            let action = named.actions[i];
            cast(w, caster, action, timers, now);
            timers.ready_ms[i] = now + rolled(w, action.slot.repeat_ms);
        }
        return;
    }
    for (i, &action) in named.actions.iter().enumerate() {
        if let Some(pct) = action.below_pct {
            if timers.ready_ms[i] == u64::MAX
                || !crate::creatures::ai::hp_pct_below(named.health, named.max_health, pct)
            {
                continue;
            }
        } else if now <= timers.ready_ms[i] {
            continue;
        }
        if cast(w, caster, action, timers, now) || action.reset == Reset::OnAttempt {
            timers.ready_ms[i] = match action.slot.spell_id {
                22857 => {
                    w.list_text(caster.guid, 9477);
                    u64::MAX
                }
                22917 => u64::MAX,
                17287 if timers.holds_position => now + rolled(w, (2000, 3000)),
                _ => now + rolled(w, action.slot.repeat_ms),
            };
        }
    }

    match named.entry {
        11487 => {
            timers.holds_position =
                ranged(named.victim_distance, named.mana, named.max_mana, || {
                    w.list_line_of_sight(caster.guid, caster.victim)
                });
        }
        14325
            if timers.ready_ms[extra] != u64::MAX
                && crate::creatures::ai::hp_pct_below(named.health, named.max_health, 50) =>
        {
            w.list_text(caster.guid, 9478);
            timers.ready_ms[extra] = u64::MAX;
        }
        11490 if now > timers.ready_ms[extra] => {
            // SelectAttackingTarget removes totems first. A pet wins the
            // draw but leaves the timer expired, so do not roll twice.
            let sacrifice = fixed(22651, Victim, 0, 0);
            let candidates: Vec<_> = w
                .list_threat(caster.guid, &sacrifice.slot)
                .into_iter()
                .filter(|u| meets_selection(w, caster, u, NO_TOTEM))
                .collect();
            if !candidates.is_empty() {
                let target = candidates[w.list_roll() as usize % candidates.len()];
                if !target.is_pet {
                    cast(
                        w,
                        &ListCaster {
                            victim: target.guid,
                            ..caster.clone()
                        },
                        sacrifice,
                        timers,
                        now,
                    );
                    timers.ready_ms[extra] = now + rolled(w, (15000, 18000));
                }
            }
        }
        11496 if now > timers.ready_ms[extra] && !w.list_unit_has_aura(caster.guid, 8269) => {
            // Enrage stays due for the rest of this engagement, even after a dispel.
            let enrage =
                fixed(8269, Caster, 0, 0).flags(cast_flag::TRIGGERED | cast_flag::FORCE_CAST);
            cast(w, caster, enrage, timers, now);
        }
        11497 | 11498 if now > timers.ready_ms[extra] => {
            let random = fixed(0, RandomThreat { select_flags: 0 }, 0, 0);
            if slot_target(w, caster, &random.slot)
                .is_some_and(|target| w.arena_invoke(caster.guid, target))
            {
                timers.ready_ms[extra] = now + rolled(w, (5000, 10000));
            }
        }
        _ => {}
    }
}

#[test]
fn kalendris_switches_at_inclusive_range_and_mana_boundaries() {
    for distance in [5.0, 30.0] {
        assert!(ranged(distance, 5, 100, || true));
        assert!(!ranged(distance, 5, 101, || true));
        assert!(!ranged(distance, 5, 100, || false));
    }
    for distance in [4.99, 30.01] {
        assert!(!ranged(distance, 100, 100, || true));
    }
    assert_eq!(actions(11487).unwrap()[2].slot.spell_id, 17287);
}

#[test]
fn blink_skips_chain_lightning_even_when_both_expire_on_the_same_update() {
    let mut due = [12000, 12000];
    pause(&mut due, 500);
    assert_eq!(due, [12500, 12500]);
    assert_eq!(trash_attempt(&mut due, 12500, 100), None);
    let actions = actions(11483).unwrap();
    let first = trash_attempt(&mut due, 12600, 100).unwrap();
    assert_eq!(actions[first].slot.spell_id, 14514);
    assert_eq!(due, [12500, 12600]);
    due[first] = 18600;
    let next = trash_attempt(&mut due, 12700, 100).unwrap();
    assert_eq!(actions[next].slot.spell_id, 15659);
}
