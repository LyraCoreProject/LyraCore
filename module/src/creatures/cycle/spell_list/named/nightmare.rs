//! world/dragons_of_nightmare. Each subclass runs between the shared
//! nature aura and the victim check. Summon callbacks are separate.
use super::{fixed, retry, Action, Condition};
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
const SUMMON_PLAYER: Action = retry(24776, Victim, (6001, 6001), (6001, 6001))
    .flags(TRIGGERED)
    .when(Condition::Unreachable);
const FOG_RIGHT: Action = fixed(24813, Caster, 20000, 120300).flags(TRIGGERED);
const FOG_LEFT: Action = fixed(24814, Caster, 20000, 120300).flags(TRIGGERED);
const BREATH: Action = retry(24818, Victim, (7000, 10000), (9000, 11000));
const SWEEP: Action = retry(15847, Caster, (10000, 10000), (6000, 8000));

const fn special(spell: u32, pct: u32) -> Action {
    retry(spell, Caster, (0, 0), (0, 0))
        .below(pct)
        .when(Condition::Threshold)
}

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
    special(24811, 75),
    special(24811, 50),
    special(24811, 25),
    SUMMON_PLAYER,
    FOG_RIGHT,
    FOG_LEFT,
    BREATH,
    SWEEP,
];
const EMERISS: &[Action] = &[
    MARK,
    NATURE,
    special(24910, 75),
    special(24910, 50),
    special(24910, 25),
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
