//! Blackrock Depths combat timers in ScriptedAI::UpdateAI order.
use super::{fixed, retry, rolled, Action, ListSlot, SpellListSink};
use lyracore_shared::creature_spell_list::{
    cast_flag::AURA_NOT_PRESENT,
    select_flag::POWER_MANA,
    SlotTarget::{Caster, RandomThreat, RandomThreatNotTop, Victim},
};

// Neither random cast passes a power filter, including Mana Burn.
const GERSTAHN: &[Action] = &[
    fixed(14032, RandomThreat { select_flags: 0 }, 4000, 7000),
    fixed(14033, RandomThreat { select_flags: 0 }, 14000, 10000),
    fixed(13704, Victim, 32000, 30000),
    fixed(12040, Caster, 8000, 25000),
];

// npc_golem_lord_argelmach: each timer resets only after a successful cast, and Lightning
// Shield waits while its aura holds.
const ARGELMACH: &[Action] = &[
    retry(15507, Caster, (0, 0), (15000, 15000)).flags(AURA_NOT_PRESENT),
    retry(15305, Victim, (5000, 5000), (14000, 14000)),
    retry(15605, Victim, (2000, 2000), (6000, 6000)),
];

const DAGRAN: &[Action] = &[
    retry(17492, Victim, (5000, 7500), (10000, 15000)),
    fixed(15636, Caster, 18000, 18000),
];

const MAGMUS: &[Action] = &[
    fixed(13900, Victim, 5000, 6000),
    // Only time below 51% counts against War Stomp, which starts ready.
    fixed(24375, Victim, 0, 8000).below(51),
];

// blackrock_depths.cpp::boss_plugger_spazzringAI arms these on Aggro.
// Demon Armor runs only out of combat.
const PLUGGER: &[Action] = &[
    retry(
        8994,
        RandomThreatNotTop { select_flags: 0 },
        (9000, 15000),
        (26000, 28000),
    ),
    retry(12742, Victim, (5000, 8000), (25000, 25000)),
    retry(12739, Victim, (1000, 1000), (3600, 6300)),
    retry(
        13338,
        RandomThreat {
            select_flags: POWER_MANA,
        },
        (14000, 14000),
        (19000, 31000),
    ),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    match entry {
        9018 => Some(GERSTAHN),
        9019 => Some(DAGRAN),
        9499 => Some(PLUGGER),
        9938 => Some(MAGMUS),
        8983 => Some(ARGELMACH),
        _ => None,
    }
}

// Aggro rolls milliseconds, but successful casts roll whole seconds or tenths.
pub(super) fn plugger_repeat(w: &impl SpellListSink, slot: &ListSlot) -> u64 {
    let step = if slot.spell_id == 12739 { 100 } else { 1000 };
    let (min, max) = slot.repeat_ms;
    rolled(w, (min / step, max / step)) * u64::from(step)
}

#[cfg(test)]
mod tests {
    use super::super::{Named, Reset};
    use super::*;
    use crate::creatures::ai::hp_pct_below;

    fn rotation(entry: u32) -> &'static [Action] {
        Named::for_entry(entry, 100, 100, || unreachable!())
            .unwrap()
            .actions
    }

    #[test]
    fn argelmach_keeps_the_script_order_and_resets_only_on_success() {
        let actions = rotation(8983);
        let spells: Vec<_> = actions.iter().map(|a| a.slot.spell_id).collect();
        assert_eq!(spells, [15507, 15305, 15605]);
        assert!(actions.iter().all(|a| a.reset == Reset::OnSuccess));
        assert_eq!(
            actions
                .iter()
                .map(|a| a.slot.initial_ms.0)
                .collect::<Vec<_>>(),
            [0, 5000, 2000]
        );
        assert_eq!(actions[0].slot.cast_flags, AURA_NOT_PRESENT);
    }

    #[test]
    fn gerstahn_resets_even_when_a_random_target_is_missing() {
        let actions = rotation(9018);
        assert!(actions.iter().all(|a| a.reset == Reset::OnAttempt));
        let random = RandomThreat { select_flags: 0 };
        assert!(actions
            .iter()
            .map(|a| (
                a.slot.spell_id,
                a.slot.target,
                a.slot.initial_ms.0,
                a.slot.repeat_ms.0
            ))
            .eq([
                (14032, random, 4000, 7000),
                (14033, random, 14000, 10000),
                (13704, Victim, 32000, 30000),
                (12040, Caster, 8000, 25000),
            ]));
    }

    #[test]
    fn magmus_pauses_only_war_stomp_at_51_percent() {
        let [burst, stomp] = rotation(9938) else {
            unreachable!()
        };
        assert_eq!(*burst, fixed(13900, Victim, 5000, 6000));
        let threshold = stomp.below_pct.unwrap();
        assert!(!hp_pct_below(510, 1000, threshold));
        assert!(hp_pct_below(509, 1000, threshold));
        assert_eq!(*stomp, fixed(24375, Victim, 0, 8000).below(threshold));
    }

    #[test]
    fn plugger_retries_until_success_and_filters_only_the_random_casts() {
        let actions = rotation(9499);
        assert!(actions.iter().all(|a| a.reset == Reset::OnSuccess));
        let [banish, immolate, bolt, curse] = actions else {
            unreachable!()
        };
        assert_eq!(banish.slot.target, RandomThreatNotTop { select_flags: 0 });
        assert_eq!(immolate.slot.target, Victim);
        assert_eq!(bolt.slot.target, Victim);
        assert_eq!(
            curse.slot.target,
            RandomThreat {
                select_flags: POWER_MANA
            }
        );
        assert!(actions
            .iter()
            .map(|a| (a.slot.spell_id, a.slot.initial_ms, a.slot.repeat_ms))
            .eq([
                (8994, (9000, 15000), (26000, 28000)),
                (12742, (5000, 8000), (25000, 25000)),
                (12739, (1000, 1000), (3600, 6300)),
                (13338, (14000, 14000), (19000, 31000)),
            ]));
    }
}
