//! Independent combat timers from vmangos src/scripts/kalimdor, in UpdateAI order.
use super::{fixed, retry, Action};
use lyracore_shared::creature_spell_list::{
    cast_flag::{AURA_NOT_PRESENT, INTERRUPT_PREVIOUS, TRIGGERED},
    select_flag::{IN_LOS, PLAYER},
    SlotTarget::{self, Caster, RandomThreat, RandomThreatNotTop, Victim},
};

const RANDOM: SlotTarget = RandomThreat { select_flags: 0 };
const OTHER_PLAYER: SlotTarget = RandomThreatNotTop {
    select_flags: PLAYER,
};
const VISIBLE_PLAYER: SlotTarget = RandomThreat {
    select_flags: PLAYER | IN_LOS,
};

// The Barrens, Felwood, Zul'Farrak, Dustwallow Marsh and Darkshore.
const SARILUS: &[Action] = &[
    retry(6490, Caster, (1500, 9000), (9000, 9000)),
    retry(20806, Victim, (3500, 4500), (3500, 4500)),
];
const CURSED_OOZE: &[Action] = &[retry(13483, Caster, (3000, 3000), (60000, 60000))];
const TAINTED_OOZE: &[Action] = &[retry(3335, Caster, (3000, 3000), (60000, 60000))];
const BLY: &[Action] = &[
    fixed(11972, Victim, 5000, 15000),
    fixed(12170, Victim, 8000, 10000),
];
// Shoot follows the ranged swing timer.
const WEEGLI: &[Action] = &[fixed(8858, Victim, 10000, 10000)];
const EMBERSTRIFE: &[Action] = &[
    retry(19983, Victim, (6000, 8000), (6000, 8000)),
    retry(9573, Victim, (8000, 12000), (8000, 12000)),
    retry(8269, Caster, (0, 0), (120500, 120500)).below(60),
];
// Sunder Armor checks the victim's stack count. Net really starts in 0–20 ms.
const MURKDEEP: &[Action] = &[retry(6533, Victim, (0, 20), (9000, 15000))];

// Feralas arena. Invocation uses SendSpellGo and a teleport, outside the cast list.
const MUSHGOG: &[Action] = &[
    retry(22948, RANDOM, (6000, 6000), (7500, 12000)),
    retry(12747, Victim, (2000, 2000), (8000, 12000)),
    retry(21748, Victim, (3500, 3500), (5000, 9000)),
    fixed(8599, Caster, 0, 0).below(20),
];
const RAZZA: &[Action] = &[
    retry(22937, Victim, (5000, 5000), (6000, 6000)),
    retry(16033, Victim, (9000, 9000), (4000, 7000)),
];
const SKARR: &[Action] = &[
    retry(15496, Victim, (7000, 10000), (7000, 10000)),
    retry(15708, Victim, (8000, 12000), (9000, 15000)),
    // feralas.cpp assigns SPELL_KNOCKDOWN the same id as Razza's Chain Lightning.
    retry(16033, Victim, (5000, 7000), (10000, 13000)),
];

// Dire Maul and Maraudon.
const KALENDRIS: &[Action] = &[
    retry(17146, Victim, (5000, 10000), (9000, 11000)).flags(AURA_NOT_PRESENT),
    retry(22919, Victim, (10000, 20000), (18000, 23000)),
    // Mind Blast's cooldown depends on the AI's melee movement state.
    retry(7645, OTHER_PLAYER, (20000, 30000), (25000, 35000)),
    retry(22917, Caster, (0, 0), (0, 0)).below(50),
];
const GORDOK: &[Action] = &[
    // Sunder Armor changes cooldown at five stacks.
    retry(15708, Victim, (15000, 25000), (12000, 20000)),
    retry(16727, Caster, (7000, 8000), (20000, 30000)),
    retry(22886, OTHER_PLAYER, (9000, 12000), (25000, 30000)),
];
const CELEBRAS: &[Action] = &[
    fixed(21807, RANDOM, 8000, 8000),
    fixed(12747, Victim, 2000, 20000),
    fixed(21968, Caster, 30000, 20000).flags(INTERRUPT_PREVIOUS),
];
const KROMCRUSH: &[Action] = &[
    retry(22859, Victim, (7000, 13000), (15000, 20000)),
    retry(19134, Victim, (10000, 10000), (30000, 35000)),
    fixed(22857, Caster, 0, 0).below(25),
];

// Silithus and Ahn'Qiraj.
const ROMANKHAN: &[Action] = &[retry(23772, Caster, (3000, 5000), (3000, 5000))];
// Mind Blast needs the highest-threat visible player. The death cast uses proximity.
const MINDSLAYER: &[Action] = &[
    retry(26044, VISIBLE_PLAYER, (12000, 15000), (12000, 15000)),
    retry(26079, VISIBLE_PLAYER, (10000, 10000), (10000, 10000)),
];
// Vengeance depends on the other gladiator's death.
const GLADIATOR: &[Action] = &[
    retry(5568, Victim, (4000, 4000), (4000, 6000)),
    retry(10966, Victim, (9000, 9000), (10000, 15000)),
];
const NEEDLER: &[Action] = &[retry(20684, Victim, (6000, 12000), (8000, 8000))];
// Attack Order also clears the previous mark and directs the group.
const TUUBID: &[Action] = &[
    retry(26350, Victim, (8000, 8000), (10000, 10000)),
    retry(24317, Caster, (6000, 6000), (15000, 15000)),
];
// Patch 1.10 and later.
const SPAWN_OF_FANKRISS: &[Action] = &[fixed(26662, Caster, 10000, 0).flags(TRIGGERED)];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        3986 => SARILUS,
        7086 => CURSED_OOZE,
        7092 => TAINTED_OOZE,
        7604 => BLY,
        7607 => WEEGLI,
        10321 => EMBERSTRIFE,
        10323 => MURKDEEP,
        11447 => MUSHGOG,
        11487 => KALENDRIS,
        11497 => RAZZA,
        11498 => SKARR,
        11501 => GORDOK,
        12225 => CELEBRAS,
        14325 => KROMCRUSH,
        14862 => ROMANKHAN,
        15246 => MINDSLAYER,
        15324 => GLADIATOR,
        15344 => NEEDLER,
        15392 => TUUBID,
        15630 => SPAWN_OF_FANKRISS,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::Reset;
    use super::*;

    #[test]
    fn kalimdor_entries_preserve_update_order() {
        let cases: &[(u32, &[u32])] = &[
            (3986, &[6490, 20806]),
            (7086, &[13483]),
            (7092, &[3335]),
            (7604, &[11972, 12170]),
            (7607, &[8858]),
            (10321, &[19983, 9573, 8269]),
            (10323, &[6533]),
            (11447, &[22948, 12747, 21748, 8599]),
            (11487, &[17146, 22919, 7645, 22917]),
            (11497, &[22937, 16033]),
            (11498, &[15496, 15708, 16033]),
            (11501, &[15708, 16727, 22886]),
            (12225, &[21807, 12747, 21968]),
            (14325, &[22859, 19134, 22857]),
            (14862, &[23772]),
            (15246, &[26044, 26079]),
            (15324, &[5568, 10966]),
            (15344, &[20684]),
            (15392, &[26350, 24317]),
            (15630, &[26662]),
        ];
        for &(entry, spells) in cases {
            let rotation = actions(entry).unwrap();
            assert!(
                rotation
                    .iter()
                    .map(|a| a.slot.spell_id)
                    .eq(spells.iter().copied()),
                "{entry}"
            );
        }
        assert!(actions(0).is_none());
    }

    #[test]
    fn kalimdor_casts_keep_health_gates_retries_and_one_shots() {
        let frenzy = actions(10321).unwrap()[2];
        assert_eq!(frenzy.below_pct, Some(60));
        assert_eq!(frenzy.reset, Reset::OnSuccess);
        assert_eq!(frenzy.slot.repeat_ms, (120500, 120500));
        for (entry, threshold, reset) in [
            (11447, 20, Reset::OnAttempt),
            (11487, 50, Reset::OnSuccess),
            (14325, 25, Reset::OnAttempt),
        ] {
            let action = actions(entry).unwrap().last().unwrap();
            assert_eq!(action.below_pct, Some(threshold));
            assert_eq!(action.reset, reset);
            assert_eq!(action.slot.target, Caster);
            assert_eq!(action.slot.repeat_ms, (0, 0));
        }
        let enrage = &actions(15630).unwrap()[0].slot;
        assert_eq!(enrage.initial_ms, (10000, 10000));
        assert_eq!(enrage.repeat_ms, (0, 0));
        assert_eq!(enrage.cast_flags, TRIGGERED);
    }

    #[test]
    fn kalimdor_casts_distinguish_threat_filters_and_self_targets() {
        let celebras = actions(12225).unwrap();
        assert_eq!(celebras[0].slot.target, RandomThreat { select_flags: 0 });
        assert_eq!(celebras[1].slot.target, Victim);
        assert_eq!(celebras[2].slot.target, Caster);
        assert_eq!(celebras[2].slot.cast_flags, INTERRUPT_PREVIOUS);
        for entry in [11487, 11501] {
            assert_eq!(
                actions(entry).unwrap()[2].slot.target,
                RandomThreatNotTop {
                    select_flags: PLAYER
                }
            );
        }
        for action in actions(15246).unwrap() {
            assert_eq!(
                action.slot.target,
                RandomThreat {
                    select_flags: PLAYER | IN_LOS
                }
            );
        }
        assert_eq!(actions(15392).unwrap()[1].slot.target, Caster);
    }
}
