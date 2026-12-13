//! Blackrock Depths arena_challenge_ai.cpp, in UpdateAI order.
use super::{retry, Action, SlotTarget};
use SlotTarget::{Caster, Victim};

const RANDOM: SlotTarget = SlotTarget::RandomThreat { select_flags: 0 };

const LEFTY: &[Action] = &[retry(27673, Victim, (2000, 2000), (2000, 3000))];
const SNOKH_BLACKSPINE: &[Action] = &[
    retry(17273, Victim, (15000, 15000), (10000, 20000)),
    retry(13878, Victim, (4000, 4000), (3000, 5000)),
    retry(18399, RANDOM, (20000, 20000), (10000, 20000)),
    retry(13323, RANDOM, (30000, 30000), (25000, 30000)),
];
const KORV: &[Action] = &[
    retry(21401, RANDOM, (10000, 10000), (10000, 12000)),
    retry(15786, Caster, (20000, 20000), (20000, 20000)),
    retry(11314, Caster, (20000, 20000), (20000, 20000)),
];
const VOLIDA: &[Action] = &[
    retry(27618, RANDOM, (4000, 4000), (14000, 18000)),
    retry(12557, Victim, (20000, 20000), (20000, 20000)),
];
// Charge searches world players by minimum horizontal distance, independent of threat.
const THELDREN: &[Action] = &[
    retry(17547, Victim, (10000, 10000), (8000, 15000)),
    retry(19134, Victim, (30000, 30000), (30000, 40000)),
];

// Va'jashni (16055) needs an absolute HP deficit before the victim check.
pub(super) fn actions(entry: u32) -> Option<&'static [Action]> {
    Some(match entry {
        16049 => LEFTY,
        16051 => SNOKH_BLACKSPINE,
        16053 => KORV,
        16058 => VOLIDA,
        16059 => THELDREN,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Named, Reset};
    use super::*;

    fn rotation(entry: u32) -> &'static [Action] {
        Named::for_entry(entry, 100, 100, || unreachable!())
            .unwrap()
            .actions
    }

    #[test]
    fn arena_casts_retry_failures_even_on_fixed_cooldowns() {
        for entry in [16049, 16051, 16053, 16058, 16059] {
            for action in rotation(entry) {
                assert_eq!(action.reset, Reset::OnSuccess);
            }
        }
        let [shock, earthbind, nova] = rotation(16053) else {
            unreachable!()
        };
        assert_eq!((shock.slot.spell_id, shock.slot.target), (21401, RANDOM));
        assert_eq!(
            (earthbind.slot.spell_id, nova.slot.spell_id),
            (15786, 11314)
        );
        for totem in [earthbind, nova] {
            assert_eq!(totem.slot.target, Caster);
            assert_eq!(totem.slot.initial_ms, (20000, 20000));
            assert_eq!(totem.slot.repeat_ms, (20000, 20000));
        }
    }

    #[test]
    fn arena_attackers_keep_script_order_and_target_selection() {
        let casts = |entry| {
            rotation(entry)
                .iter()
                .map(|a| (a.slot.spell_id, a.slot.target))
        };
        assert!(casts(16049).eq([(27673, Victim)]));
        assert!(casts(16051).eq([
            (17273, Victim),
            (13878, Victim),
            (18399, RANDOM),
            (13323, RANDOM),
        ]));
        assert!(casts(16058).eq([(27618, RANDOM), (12557, Victim)]));
        assert!(casts(16059).eq([(17547, Victim), (19134, Victim)]));
    }
}
