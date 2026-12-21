//! Spell order and delays in milliseconds from the corresponding vmangos Reset and UpdateAI.
use super::{fixed, retry, Action, Condition};
use lyracore_shared::creature_spell_list::{
    cast_flag::{self, AURA_NOT_PRESENT, INTERRUPT_PREVIOUS, TRIGGERED},
    select_flag::{PLAYER_NOT_GM, POWER_MANA},
    SlotTarget::{Caster, RandomThreat, Victim},
};

const RANDOM: lyracore_shared::creature_spell_list::SlotTarget = RandomThreat { select_flags: 0 };

// Blackrock Depths and Blackrock Spire
const GOROSH: &[Action] = &[
    fixed(15589, Caster, 12000, 15000),
    fixed(15708, Victim, 22000, 15000),
    fixed(21049, Caster, 0, 45000).below(51),
];
const ANUBSHIAH: &[Action] = &[
    fixed(15472, Victim, 7000, 7000),
    fixed(15470, RANDOM, 24000, 18000),
    fixed(12493, Victim, 12000, 45000),
    fixed(13787, Caster, 3000, 300000),
    fixed(15471, RANDOM, 16000, 12000),
];
const VOSHGAJIN: &[Action] = &[
    fixed(24673, Caster, 2000, 45000),
    fixed(16708, RANDOM, 8000, 15000).require_target(),
    fixed(20691, Victim, 14000, 7000),
];

// Scholomance
const VECTUS: &[Action] = &[
    fixed(18399, Caster, 2000, 30000),
    fixed(16046, Victim, 14000, 12000),
];
const ILLUCIA: &[Action] = &[
    fixed(18671, Victim, 18000, 30000),
    fixed(20603, RANDOM, 9000, 12000),
    fixed(15487, Victim, 5000, 14000),
    fixed(6215, Victim, 30000, 30000),
];
const ALEXEI: &[Action] = &[
    fixed(15570, RANDOM, 7000, 12000),
    fixed(17820, Victim, 15000, 20000),
];
const POLKELT: &[Action] = &[
    // Aggro, once even if the aura is already present.
    fixed(12038, Caster, 0, 0).flags(TRIGGERED | AURA_NOT_PRESENT),
    fixed(24928, Victim, 38000, 32000),
    fixed(8245, Victim, 45000, 25000),
    fixed(18151, Victim, 35000, 38000),
];

// Maraudon and Dire Maul
const LANDSLIDE: &[Action] = &[
    fixed(18670, Victim, 8000, 15000),
    fixed(5568, Caster, 2000, 8000),
    fixed(21808, Caster, 0, 60000)
        .below(50)
        .flags(INTERRUPT_PREVIOUS),
];
const FERRA: &[Action] = &[
    retry(17156, Victim, (5000, 10000), (15000, 20000)),
    retry(22911, Victim, (0, 0), (6000, 10000)),
];

// world/elemental_invasions.cpp, npc_invaderAI. Only the shields reset on failure.
const WHIRLING: &[Action] = &[
    retry(12550, Caster, (100, 200), (10000, 12000)).shield(),
    retry(17207, Caster, (100, 500), (9000, 12000)).within(8),
];
const WATERY: &[Action] = &[
    retry(20005, Victim, (2000, 5000), (5000, 8000)).within(5),
    retry(19133, Victim, (3000, 5000), (8000, 15000)),
];
const BLAZING: &[Action] = &[
    retry(11968, Caster, (100, 200), (6000, 8000)).shield(),
    retry(23113, Caster, (1000, 5000), (13000, 18000)).within(10),
];
const THUNDERING: &[Action] = &[
    retry(11428, Victim, (100, 500), (11000, 15000)).within(5),
    retry(23114, Victim, (3000, 5000), (9000, 13000)),
];

// world/dragons_of_nightmare
const DRUID: &[Action] = &[
    retry(
        16247,
        RandomThreat {
            select_flags: PLAYER_NOT_GM,
        },
        (4000, 10000),
        (13000, 16000),
    )
    .flags(AURA_NOT_PRESENT),
    retry(24957, Victim, (1000, 5000), (3000, 6000)),
    retry(
        6726,
        RandomThreat {
            select_flags: PLAYER_NOT_GM | POWER_MANA,
        },
        (5000, 12000),
        (10000, 14000),
    )
    .flags(AURA_NOT_PRESENT),
];
const SHADE: &[Action] = &[
    retry(24839, Victim, (10000, 12000), (10000, 15000)),
    retry(24840, Caster, (8000, 15000), (15000, 20000)),
];

// ruins_of_ahnqiraj.cpp
const SOLDIER: &[Action] = &[
    retry(25497, RANDOM, (5000, 5000), (5000, 10000)),
    fixed(22857, Caster, 0, 0).below(20),
];
const STINGER: &[Action] = &[retry(25190, RANDOM, (3000, 3000), (5000, 5000))];
const SWARMGUARD: &[Action] = &[retry(25174, Victim, (2000, 2000), (8000, 12000))];

// boss_cthun.cpp. Only Hamstring counts time in melee.
const HAMSTRING: Action = retry(26141, Victim, (2000, 2000), (5000, 5000)).when(Condition::Melee);
const CLAW: &[Action] = &[HAMSTRING];
const GIANT_CLAW: &[Action] = &[
    HAMSTRING,
    retry(6524, Victim, (6000, 12000), (6000, 12000)).flags(TRIGGERED),
    retry(3391, Victim, (6000, 12000), (6000, 12000)),
];
// boss_kelthuzad.cpp. Mortal Wound stays ready until melee resumes.
const ABOMINATION: &[Action] =
    &[retry(28467, Victim, (7500, 7500), (7500, 7500)).flags(cast_flag::ONLY_IN_MELEE)];

const GUARDIAN: &[Action] = &[retry(28470, Victim, (15000, 15000), (15000, 15000))];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        9027 => GOROSH,
        9031 => ANUBSHIAH,
        9236 => VOSHGAJIN,
        10432 => VECTUS,
        10502 => ILLUCIA,
        10504 => ALEXEI,
        10901 => POLKELT,
        12203 => LANDSLIDE,
        14308 => FERRA,
        14455 => WHIRLING,
        14458 => WATERY,
        14460 => BLAZING,
        14462 => THUNDERING,
        15260 => DRUID,
        15302 => SHADE,
        15320 => SOLDIER,
        15327 => STINGER,
        15343 => SWARMGUARD,
        15725 => CLAW,
        15728 => GIANT_CLAW,
        16428 => ABOMINATION,
        16441 => GUARDIAN,
        _ => return None,
    })
}
