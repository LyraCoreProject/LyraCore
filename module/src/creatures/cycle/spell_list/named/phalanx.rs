//! Blackrock Depths, blackrock_depths.cpp::mob_phalanxAI combat timers.
use super::{fixed, Action, SlotTarget};

pub(super) const ENTRY: u32 = 9502;
pub(super) const ACTIONS: &[Action] = &[
    fixed(15588, SlotTarget::Victim, 12000, 10000),
    // Healing pauses the remaining volley countdown, including its initial zero.
    fixed(15285, SlotTarget::Victim, 0, 15000).below(51),
    fixed(14099, SlotTarget::Victim, 15000, 10000),
];

// A zero timer fires on the first positive diff. Later deadlines use timer < diff.
pub(super) fn strict(action: &Action, first_update: bool) -> bool {
    !first_update || action.slot.initial_ms.0 != 0
}

#[cfg(test)]
mod tests {
    use super::super::{Condition, Named, Reset};
    use super::*;
    use crate::creatures::ai::hp_pct_below;

    #[test]
    fn victim_casts_reset_on_attempt_in_script_order() {
        let named = Named::for_entry(9502, 100, 100, || unreachable!()).unwrap();
        let slots = named.actions.iter().map(|action| {
            assert_eq!(action.slot.target, SlotTarget::Victim);
            assert_eq!(action.reset, Reset::OnAttempt);
            assert_eq!(action.condition, Condition::Always);
            assert!(strict(action, false));
            (
                action.slot.spell_id,
                action.slot.initial_ms,
                action.slot.repeat_ms,
            )
        });
        assert!(slots.eq([
            (15588, (12000, 12000), (10000, 10000)),
            (15285, (0, 0), (15000, 15000)),
            (14099, (15000, 15000), (10000, 10000)),
        ]));
    }

    #[test]
    fn only_volley_starts_ready_and_pauses_at_51_percent() {
        let [clap, volley, blow] = ACTIONS else {
            unreachable!()
        };
        assert!(strict(clap, true));
        assert!(!strict(volley, true));
        assert!(strict(blow, true));
        assert_eq!((clap.below_pct, blow.below_pct), (None, None));
        let threshold = volley.below_pct.unwrap();
        assert!(!hp_pct_below(510, 1000, threshold));
        assert!(hp_pct_below(509, 1000, threshold));
    }
}
