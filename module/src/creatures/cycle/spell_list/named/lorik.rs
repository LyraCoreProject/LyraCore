//! npc_highprotectorlorikAI (western_plaguelands.cpp). UpdateAI keeps Retribution Aura up,
//! then four casts share a one-second cooldown that stays up while Lorik casts.
use super::{attempt, cast, retry, rolled, Action, ListCaster, ListTimers, Named, SpellListSink};
use crate::{spell, WorldEntity};
use lyracore_shared::creature_spell_list::{
    cast_flag::{AURA_NOT_PRESENT, TRIGGERED},
    SlotTarget::{Caster, Victim},
};
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 1846;
const RETRIBUTION_AURA: u32 = 8990;
pub(super) const ACTIONS: &[Action] = &[
    retry(RETRIBUTION_AURA, Caster, (0, 0), (0, 0)).flags(TRIGGERED | AURA_NOT_PRESENT),
    retry(13874, Caster, (2000, 2000), (45000, 45000)), // Divine Shield
    retry(10833, Victim, (7000, 7000), (10000, 12000)), // Arcane Blast
    retry(15493, Caster, (2000, 2000), (2000, 6000)),   // Holy Light
    retry(15655, Victim, (2000, 2000), (9000, 9000)),   // Shield Slam
];
/// `ready_ms` holds each cast's remaining countdown, then the shared cooldown.
const COOLDOWN: usize = ACTIONS.len() - 1;

/// What each cast checks once its countdown has run out.
#[derive(Clone, Copy)]
struct Checks {
    cooldown: u64,
    health: u32,
    max_health: u32,
    mana: u32,
    victim_casting: bool,
}

impl Checks {
    fn health_at_most(&self, pct: u64) -> bool {
        u64::from(self.health) * 100 <= u64::from(self.max_health) * pct
    }

    fn allow(&self, index: usize) -> bool {
        self.cooldown == 0
            && match index {
                0 => self.health_at_most(15),
                1 => true,
                2 => self.health_at_most(60) && self.mana > 700,
                _ => self.victim_casting,
            }
    }
}

// The script uses timer < diff and keeps the remainder of a refused cast.
fn due(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        return true;
    }
    *timer -= diff;
    false
}

pub(super) fn update(
    named: Named,
    w: &mut impl SpellListSink,
    caster: &ListCaster,
    timers: &mut ListTimers,
    now: u64,
) {
    let _ = attempt(w, caster, &ACTIONS[0].slot, timers, now);
    if timers.ready_ms.len() != ACTIONS.len() {
        timers.ready_ms = ACTIONS[1..]
            .iter()
            .map(|action| u64::from(action.slot.initial_ms.0))
            .chain([0])
            .collect();
    }
    let diff = now.saturating_sub(timers.next_pass_ms);
    timers.next_pass_ms = now;
    let mut checks = Checks {
        cooldown: timers.ready_ms[COOLDOWN],
        health: named.health,
        max_health: named.max_health,
        mana: named.mana,
        victim_casting: w.list_caster_is_casting(caster.victim),
    };
    if checks.cooldown > diff {
        checks.cooldown -= diff;
    } else {
        checks.cooldown = u64::from(w.list_caster_is_casting(caster.guid));
    }
    for (index, &action) in ACTIONS[1..].iter().enumerate() {
        let mut remaining = timers.ready_ms[index];
        if !due(&mut remaining, diff) {
            timers.ready_ms[index] = remaining;
            continue;
        }
        if checks.allow(index) && cast(w, caster, action, timers, now) {
            timers.ready_ms[index] = rolled(w, action.slot.repeat_ms);
            checks.cooldown = 1000;
        }
    }
    timers.ready_ms[COOLDOWN] = checks.cooldown;
}

/// Out of combat UpdateAI still restores the aura: at spawn and after an evade strips it.
pub(crate) fn upkeep(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != ENTRY || unit.dead || unit.is_player() {
        return;
    }
    if !spell::auras_on(ctx, unit.guid).any(|aura| aura.spell_id == RETRIBUTION_AURA) {
        let _ = spell::cast_triggered(
            ctx,
            unit.guid,
            RETRIBUTION_AURA,
            unit.level as u8,
            unit.guid,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(cooldown: u64, health: u32, mana: u32, victim_casting: bool) -> Checks {
        Checks {
            cooldown,
            health,
            max_health: 100,
            mana,
            victim_casting,
        }
    }

    #[test]
    fn lorik_gates_each_cast_on_the_shared_cooldown_and_its_own_condition() {
        assert!(checks(0, 15, 0, false).allow(0));
        assert!(!checks(0, 16, 0, false).allow(0));
        assert!(checks(0, 100, 0, false).allow(1));
        assert!(checks(0, 60, 701, false).allow(2));
        assert!(!checks(0, 60, 700, false).allow(2));
        assert!(!checks(0, 61, 701, false).allow(2));
        assert!(checks(0, 100, 0, true).allow(3));
        assert!(!checks(0, 100, 0, false).allow(3));
        for index in 0..4 {
            assert!(!checks(1, 1, 1000, true).allow(index));
        }
    }

    #[test]
    fn lorik_keeps_a_refused_remainder_like_the_script() {
        let mut timer = 2000;
        assert!(!due(&mut timer, 2000));
        assert_eq!(timer, 0);
        assert!(due(&mut timer, 1));
        assert_eq!(timer, 0);
        let mut timer = 50;
        assert!(!due(&mut timer, 30));
        assert_eq!(timer, 20);
    }
}
