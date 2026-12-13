//! vMaNGOS d9173eca Uldaman Reset and UpdateAI timers.
use super::{fixed, retry, Action, Reset};
use lyracore_shared::creature_spell_list::SlotTarget::{Caster, Victim};

const BASILISKS: &[Action] = &[fixed(3636, Victim, 2000, 28000)];
const KEEPERS: &[Action] = &[retry(5568, Victim, (4000, 9000), (4000, 10000))];
const WARDERS: &[Action] = &[Action {
    reset: Reset::OnAttempt,
    ..retry(5568, Victim, (4000, 10000), (10000, 10000))
}];
const ARCHAEDAS: &[Action] = &[fixed(6524, Victim, 60000, 45000)];
const IRONAYA: &[Action] = &[
    fixed(10101, Victim, 0, 0).below(50),
    // Arcing_Timer has no initializer in boss_ironaya.cpp.
    fixed(8374, Caster, 0, 13000),
    fixed(11876, Caster, 0, 0).below(25),
];

pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        4857 => KEEPERS,
        4863 => BASILISKS,
        10120 => WARDERS,
        2748 => ARCHAEDAS,
        7228 => IRONAYA,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_keepers_retry_refused_tramples() {
        let keeper = actions(4857).unwrap()[0];
        let warder = actions(10120).unwrap()[0];
        assert_eq!(keeper, retry(5568, Victim, (4000, 9000), (4000, 10000)));
        assert_eq!(warder.slot.initial_ms, (4000, 10000));
        assert_eq!(warder.slot.repeat_ms, (10000, 10000));
        assert_eq!(warder.reset, Reset::OnAttempt);
        assert_eq!(actions(2748).unwrap(), &[fixed(6524, Victim, 60000, 45000)]);
        assert!(actions(7076).is_none());
    }

    #[test]
    fn ironaya_casts_knockaway_and_stomp_once_at_strict_thresholds() {
        let ironaya = actions(7228).unwrap();
        assert_eq!(ironaya[0], fixed(10101, Victim, 0, 0).below(50));
        assert_eq!(ironaya[1], fixed(8374, Caster, 0, 13000));
        assert_eq!(ironaya[2], fixed(11876, Caster, 0, 0).below(25));
    }
}
