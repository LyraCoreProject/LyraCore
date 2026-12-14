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

const fn observer_spell(id: u32, min: u32, max: u32) -> Action {
    retry(id, Victim, (1000, 2000), (min, max))
}
// Order within each class matters when multiple timers expire together.
const MAGE: &[Action] = &[
    observer_spell(17290, 7000, 10000).within(30),
    observer_spell(16170, 10000, 20000),
    observer_spell(13745, 9000, 13000),
    observer_spell(15331, 20000, 30000),
];
const SHAMAN: &[Action] = &[
    observer_spell(8376, 20000, 30000),
    observer_spell(15982, 10000, 15000),
    observer_spell(15234, 7000, 10000),
    observer_spell(15305, 15000, 25000),
];
const PRIEST: &[Action] = &[
    observer_spell(22883, 10000, 15000),
    observer_spell(17194, 7000, 10000),
    observer_spell(17139, 17000, 22000),
    observer_spell(22884, 15000, 20000),
];
fn observer_spells(class: u32) -> &'static [Action] {
    match class {
        2 => SHAMAN,
        3 => PRIEST,
        _ => MAGE,
    }
}
fn observer_target(
    w: &impl SpellListSink,
    caster: &ListCaster,
    named: Named,
    action: Action,
) -> Option<u64> {
    let id = action.slot.spell_id;
    match id {
        16170 => {
            let king = w
                .list_units_near(caster, 30)
                .into_iter()
                .find(|u| u.entry == 11501 && !u.dead && !w.list_unit_has_aura(u.guid, id));
            king.filter(|_| !w.list_roll().is_multiple_of(2))
                .map(|u| u.guid)
                .or_else(|| (!w.list_unit_has_aura(caster.guid, id)).then_some(caster.guid))
        }
        13745 | 15331 | 8376 | 22884 => w
            .nearby_attacker(caster.guid, if id == 8376 { 6. } else { 8. })
            .then_some(caster.guid),
        15982 | 22883 | 17139 => {
            let shield = id == 17139;
            super::super::friends(w, caster, &action.slot, 40, false)
                .filter(|u| u.fights_victim)
                .filter_map(|u| {
                    let missing = w.list_missing_health(u.guid);
                    (missing > if shield { 1 } else { 15000 })
                        .then_some((missing, std::cmp::Reverse(u.guid)))
                })
                .max()
                .map(|(_, guid)| guid.0)
                .or_else(|| {
                    (!shield
                        && crate::creatures::ai::hp_pct_below(named.health, named.max_health, 50))
                    .then_some(caster.guid)
                })
        }
        _ => Some(caster.victim),
    }
}

fn observer(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let actions = observer_spells(w.observer_class(caster.guid));
    if timers.ready_ms.len() != 5 {
        timers.ready_ms = actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.push(now + 2500);
    }
    for (i, &action) in actions.iter().enumerate() {
        if now <= timers.ready_ms[i] {
            continue;
        }
        let Some(target) = observer_target(w, caster, named, action) else {
            continue;
        };
        if cast(
            w,
            &ListCaster {
                victim: target,
                ..caster.clone()
            },
            action,
            timers,
            now,
        ) {
            let repeat = match (timers.holds_position, action.slot.spell_id) {
                (true, 17290 | 15234) => (3000, 4000),
                (true, 17194) => (2000, 3000),
                (true, 13745) => (15000, 25000),
                _ => action.slot.repeat_ms,
            };
            timers.ready_ms[i] = now + rolled(w, repeat);
        }
    }
    timers.holds_position = ranged(named.victim_distance, named.mana, named.max_mana, || {
        w.list_line_of_sight(caster.guid, caster.victim)
    });
    if now > timers.ready_ms[4] {
        w.check_observer(caster);
        timers.ready_ms[4] = now + 2500;
    }
    timers.next_pass_ms = now;
}

#[test]
fn observer_class_sets_cast_order_and_all_four_opening_deadlines() {
    for (class, ids) in [
        (1, [17290, 16170, 13745, 15331]),
        (2, [8376, 15982, 15234, 15305]),
        (3, [22883, 17194, 17139, 22884]),
    ] {
        let actions = observer_spells(class);
        assert_eq!(
            actions.iter().map(|a| a.slot.spell_id).collect::<Vec<_>>(),
            ids
        );
        assert!(actions.iter().all(|a| a.slot.initial_ms == (1000, 2000)));
    }
}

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
const RANDOM: lyracore_shared::creature_spell_list::SlotTarget = RandomThreat {
    select_flags: NO_TOTEM,
};
const DREADSTEED: &[Action] = &[
    retry(16636, RANDOM, (8000, 8000), (10000, 18000)),
    retry(22713, Victim, (10000, 10000), (7000, 12000)),
];
const HEL_NURATH: &[Action] = &[
    retry(17146, Victim, (28000, 28000), (10000, 30000)),
    retry(23224, Victim, (16000, 16000), (20000, 85000)),
    retry(20989, RANDOM, (21000, 21000), (15000, 36000)),
    retry(18670, Victim, (20000, 20000), (6000, 10000)),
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
        14324 => Some(MAGE),
        11501 => Some(KING),
        14502 => Some(DREADSTEED),
        14506 => Some(HEL_NURATH),
        11480 | 11483 | 11484 | 11487 | 11490 | 11496..=11498 | 14325 => kalimdor::actions(entry),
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
    if named.entry == 14324 {
        observer(named, w, caster, timers, now);
        return true;
    }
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

#[test]
fn dreadsteed_charges_randomly_before_buffeting_its_victim() {
    let slots = actions(14502).unwrap();
    assert_eq!(
        (slots[0].slot.target, slots[0].slot.initial_ms),
        (RANDOM, (8000, 8000))
    );
    assert_eq!(
        (slots[1].slot.spell_id, slots[1].slot.repeat_ms),
        (22713, (7000, 12000))
    );
}
#[test]
fn hel_nurath_sleeps_a_random_attacker_and_retries_failed_casts() {
    let slots = actions(14506).unwrap();
    assert_eq!(
        slots.iter().map(|a| a.slot.spell_id).collect::<Vec<_>>(),
        [17146, 23224, 20989, 18670]
    );
    assert_eq!(slots[2].slot.target, RANDOM);
    assert!(slots.iter().all(|a| a.reset != Reset::OnAttempt));
}
