//! world/dragons_of_nightmare. Each subclass runs between the shared
//! nature aura and the victim check. Summon callbacks are separate.
use super::super::{meets_selection, pick};
use super::{
    cast, fixed, retry, rolled, Action, ListCaster, ListTimers, Named, Reset, SpellListSink,
};
use crate::creatures::nightmare::{Banishment, SHADE_SPELLS};
use lyracore_shared::creature_spell_list::{
    cast_flag::{AURA_NOT_PRESENT, TRIGGERED},
    select_flag::PLAYER_NOT_GM,
    SlotTarget::{self, Caster, RandomThreat, Victim},
};

const PLAYER: SlotTarget = RandomThreat {
    select_flags: PLAYER_NOT_GM,
};
const MARK: Action = fixed(25041, Caster, 0, 0).flags(TRIGGERED | AURA_NOT_PRESENT);
const NATURE: Action = retry(25044, Caster, (0, 0), (3000, 5000));
const SUMMON_PLAYER: Action = retry(24776, Victim, (6001, 6001), (6001, 6001)).flags(TRIGGERED);
const FOG_RIGHT: Action = fixed(24813, Caster, 20000, 120300).flags(TRIGGERED);
const FOG_LEFT: Action = fixed(24814, Caster, 20000, 120300).flags(TRIGGERED);
const BREATH: Action = retry(24818, Victim, (7000, 10000), (9000, 11000));
const SWEEP: Action = retry(15847, Caster, (10000, 10000), (6000, 8000));

const YSONDRE: &[Action] = &[
    MARK,
    NATURE,
    retry(24819, PLAYER, (10000, 13000), (8000, 12000)),
    SUMMON_PLAYER,
    FOG_RIGHT,
    FOG_LEFT,
    BREATH,
    SWEEP,
];
const LETHON: &[Action] = &[
    MARK,
    fixed(24834, Caster, 0, 0).flags(TRIGGERED | AURA_NOT_PRESENT),
    NATURE,
    SUMMON_PLAYER,
    FOG_RIGHT,
    FOG_LEFT,
    BREATH,
    SWEEP,
];
const EMERISS: &[Action] = &[
    MARK,
    NATURE,
    retry(24906, Caster, (0, 0), (10000, 10000)),
    retry(24928, PLAYER, (11000, 13000), (10000, 16000)).flags(AURA_NOT_PRESENT),
    SUMMON_PLAYER,
    FOG_RIGHT,
    FOG_LEFT,
    BREATH,
    SWEEP,
];
const TAERAR: &[Action] = &[
    MARK,
    NATURE,
    retry(24857, PLAYER, (11000, 13000), (10000, 16000)),
    retry(22686, Caster, (27000, 30000), (25000, 28000)),
    SUMMON_PLAYER,
    FOG_RIGHT,
    FOG_LEFT,
    BREATH,
    SWEEP,
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        14887 => YSONDRE,
        14888 => LETHON,
        14889 => EMERISS,
        14890 => TAERAR,
        _ => return None,
    })
}

// DoSpawnCreature runs even while Ysondre is casting. Count the threat list
// before applying AttackStart eligibility, then roll separately for each druid.
fn druids<W: SpellListSink>(w: &mut W, caster: &ListCaster) {
    let mut players = w.list_threat(caster.guid, &fixed(0, PLAYER, 0, 0).slot);
    players.retain(|u| u.is_character && !u.dead && !u.is_game_master);
    let count = (players.len() * 3 / 4).clamp(3, 15);
    players.retain(|u| meets_selection(w, caster, u, PLAYER_NOT_GM));
    for _ in 0..count {
        let target = pick(w, &players);
        w.summon_druid(caster.guid, target);
    }
}

fn special<W: SpellListSink>(
    entry: u32,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) -> bool {
    let (spell, text) = match entry {
        14887 => {
            druids(w, caster);
            w.list_text(caster.guid, 10881);
            return true;
        }
        14888 => (24811, 10882),
        14889 => (24910, 10884),
        14890 => (24883, 10887),
        _ => unreachable!(),
    };
    if !cast(w, caster, fixed(spell, Caster, 0, 0), timers, now) {
        return false;
    }
    if entry == 14890 {
        for spell in SHADE_SPELLS {
            cast(
                w,
                caster,
                fixed(spell, Caster, 0, 0).flags(TRIGGERED),
                timers,
                now,
            );
        }
        w.taerar_banish(caster.guid, true);
        // UpdateDragonAI consumes this update's diff immediately after DoSpecialAbility.
        Banishment::start(&mut timers.ready_ms, timers.next_pass_ms);
    }
    w.list_text(caster.guid, text);
    true
}

pub(super) fn update<W: SpellListSink>(
    named: Named,
    w: &mut W,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    // One engagement slot holds the next health threshold. Taerar also needs
    // the banishment deadline and death count for SummonedCreatureJustDied.
    let threshold = named.actions.len();
    let len = threshold + 1 + if named.entry == 14890 { 2 } else { 0 };
    if timers.ready_ms.len() != len {
        timers.ready_ms = named
            .actions
            .iter()
            .map(|a| now + rolled(w, a.slot.initial_ms))
            .collect();
        timers.ready_ms.push(75);
        timers.ready_ms.resize(len, 0);
    }
    let elapsed = now.saturating_sub(timers.next_pass_ms);
    for (i, &action) in named.actions.iter().enumerate() {
        let spell = action.slot.spell_id;
        let ready = timers.ready_ms[i];
        if spell == 24776 {
            let probe = super::ListSlot {
                cast_flags: super::cast_flag::ONLY_IN_MELEE | super::cast_flag::FORCE_CAST,
                ..action.slot
            };
            if w.list_slot_allows(caster, &probe, caster.victim)
                && w.list_line_of_sight(caster.guid, caster.victim)
            {
                timers.ready_ms[i] = now + 6001;
                continue;
            }
        }
        // Lightning Wave alone uses timer < diff.
        if now > ready || (spell != 24819 && now == ready) {
            if cast(w, caster, action, timers, now) || action.reset == Reset::OnAttempt {
                timers.ready_ms[i] = if action.slot.repeat_ms == (0, 0) {
                    u64::MAX
                } else {
                    now + rolled(w, action.slot.repeat_ms)
                };
            }
            if (spell == 25041 && named.entry != 14888) || spell == 24834 {
                w.list_text(
                    caster.guid,
                    match named.entry {
                        14887 => 10880,
                        14888 => 10883,
                        14889 => 10885,
                        _ => 10886,
                    },
                );
            }
        }
        if spell != 25044 {
            continue;
        }
        if w.evade_outside_home_area(caster.guid) {
            return;
        }
        let pct = timers.ready_ms[threshold] as u32;
        let banished = named.entry == 14890 && Banishment::active(&timers.ready_ms);
        if !banished
            && pct != 0
            && crate::creatures::ai::hp_pct_below(named.health, named.max_health, pct)
            && special(named.entry, w, caster, timers, now)
        {
            timers.ready_ms[threshold] -= 25;
        }
        if named.entry == 14890 && Banishment::active(&timers.ready_ms) {
            w.taerar_leash(caster.guid);
            if Banishment::expired(&mut timers.ready_ms, now) {
                w.taerar_banish(caster.guid, false);
            }
            for due in &mut timers.ready_ms[i + 1..threshold] {
                *due = due.saturating_add(elapsed);
            }
            break;
        }
    }
    timers.next_pass_ms = now;
}
