use spacetimedb::{table, ReducerContext, Table};

use crate::{MeleeAttack, WorldEntity};

/// A Character's Swing Clock as its melee attacks leave it; see `CONTEXT.md` (Swing Clock).
/// Each hand holds the Realm Clock ms it last swung or restarted; 0 is never.
#[table(accessor = game_swing_clock)]
pub struct SwingClock {
    #[primary_key]
    pub character_guid: u64,
    pub main_hand_ms: u64,
    pub off_hand_ms: u64,
}

crate::outside_table_catalog!(game_swing_clock);

crate::character_owned!(delete, fn sweep_delete_game_swing_clock(ctx, character_guid) {
    ctx.db.game_swing_clock().character_guid().delete(character_guid);
});
// A Swing Clock belongs to the live entity; after a Transfer the first swing is due at once.
crate::character_owned!(not_transported, fn sweep_transfer_game_swing_clock());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Hand {
    Main,
    Off,
}

impl SwingClock {
    /// The attacker's carried Swing Clock; a creature carries none.
    pub(crate) fn of(ctx: &ReducerContext, attacker: &WorldEntity) -> Self {
        let carried = attacker.is_player().then(|| {
            ctx.db
                .game_swing_clock()
                .character_guid()
                .find(attacker.guid)
        });
        carried
            .flatten()
            .unwrap_or_else(|| Self::none(attacker.guid))
    }

    fn none(character_guid: u64) -> Self {
        Self {
            character_guid,
            main_hand_ms: 0,
            off_hand_ms: 0,
        }
    }

    fn hand_ms(&self, hand: Hand) -> u64 {
        match hand {
            Hand::Main => self.main_hand_ms,
            Hand::Off => self.off_hand_ms,
        }
    }

    /// The ms until `hand` may swing again: it waits out its interval from the later of the
    /// attack's own stamp and the carried one. 0 is due now.
    pub(crate) fn wait_ms(
        &self,
        hand: Hand,
        attack_stamp_ms: u32,
        interval_ms: u32,
        realm_ms: u64,
    ) -> u32 {
        let attack_wait_ms =
            super::swing::swing_wait_ms(realm_ms as u32, attack_stamp_ms, interval_ms);
        let carried_ms = self.hand_ms(hand);
        // A carried stamp further ahead than the longest Swing Check predates a clock step back.
        let carried_wait_ms =
            if carried_ms == 0 || carried_ms > super::swing::stepped_back_after(realm_ms) {
                0
            } else {
                u32::try_from((carried_ms + u64::from(interval_ms)).saturating_sub(realm_ms))
                    .unwrap_or(u32::MAX)
            };
        attack_wait_ms.max(carried_wait_ms)
    }
}

/// Keeps a Character's hand stamps when its melee attack ends or gives way to another target or
/// to Auto Shot, as vmangos keeps the attack timers on the unit.
pub(crate) fn park(ctx: &ReducerContext, attack: &MeleeAttack) {
    if attack.ranged_spell_id != 0
        || !is_character(attack.attacker_guid)
        || (attack.last_swing_ms == 0 && attack.last_offhand_swing_ms == 0)
    {
        return;
    }
    let realm_ms = crate::time::now_ms(ctx);
    let realm_stamp = |stamp: u32| match stamp {
        0 => 0,
        stamp => realm_ms.saturating_sub(u64::from((realm_ms as u32).wrapping_sub(stamp))),
    };
    write(ctx, attack.attacker_guid, |clock| {
        clock.main_hand_ms = clock.main_hand_ms.max(realm_stamp(attack.last_swing_ms));
        clock.off_hand_ms = clock
            .off_hand_ms
            .max(realm_stamp(attack.last_offhand_swing_ms));
    });
}

/// Restarts `hand`'s swing now, as vmangos `Unit::ResetAttackTimer` does.
pub(crate) fn restart(ctx: &ReducerContext, character_guid: u64, hand: Hand) {
    let realm_ms = crate::time::now_ms(ctx);
    write(ctx, character_guid, |clock| match hand {
        Hand::Main => clock.main_hand_ms = realm_ms,
        Hand::Off => clock.off_hand_ms = realm_ms,
    });
}

fn write(ctx: &ReducerContext, character_guid: u64, change: impl FnOnce(&mut SwingClock)) {
    let clocks = ctx.db.game_swing_clock();
    match clocks.character_guid().find(character_guid) {
        Some(mut clock) => {
            let before = (clock.main_hand_ms, clock.off_hand_ms);
            change(&mut clock);
            if (clock.main_hand_ms, clock.off_hand_ms) != before {
                clocks.character_guid().update(clock);
            }
        }
        None => {
            let mut clock = SwingClock::none(character_guid);
            change(&mut clock);
            clocks.insert(clock);
        }
    }
}

fn is_character(guid: u64) -> bool {
    lyracore_shared::guid::high(guid) == 0
}

#[cfg(test)]
mod tests {
    use super::{Hand, SwingClock};

    const REALM_MS: u64 = 1_800_000_000_000;

    fn carried(main_hand_ms: u64) -> SwingClock {
        SwingClock {
            character_guid: 1,
            main_hand_ms,
            off_hand_ms: 0,
        }
    }

    #[test]
    fn a_hand_waits_for_the_later_of_its_attack_stamp_and_its_carried_stamp() {
        let now = REALM_MS as u32;
        let wait =
            |clock: SwingClock, stamp: u32| clock.wait_ms(Hand::Main, stamp, 3_600, REALM_MS);
        assert_eq!(wait(carried(0), 0), 0, "a hand that never swung is due");
        assert_eq!(wait(carried(REALM_MS - 1_000), 0), 2_600);
        assert_eq!(wait(carried(REALM_MS - 1_000), now - 3_000), 2_600);
        assert_eq!(wait(carried(REALM_MS - 3_000), now - 1_000), 2_600);
        assert_eq!(wait(carried(REALM_MS - 4_000), 0), 0);
    }

    #[test]
    fn a_carried_stamp_ahead_of_the_clock_delays_the_hand_unless_it_predates_a_step_back() {
        let wait = |main_hand_ms| carried(main_hand_ms).wait_ms(Hand::Main, 0, 2_000, REALM_MS);
        assert_eq!(
            wait(REALM_MS + 1_200),
            3_200,
            "a delayed swing waits past its interval"
        );
        assert_eq!(wait(REALM_MS + 60_000), 0);
    }
}
