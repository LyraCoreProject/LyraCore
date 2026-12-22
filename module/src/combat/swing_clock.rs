use spacetimedb::{table, ReducerContext, Table};

use crate::{game_melee_attack, game_world_entity, MeleeAttack, WorldEntity};

/// A Character's Swing Clock, or a creature's unfinished timer between attacks.
/// Each hand holds the Realm Clock ms it last swung or restarted, 0 for never, and the interval it
/// then began, 0 for the current one.
#[table(accessor = game_swing_clock, name = "volatile_game_swing_clock")]
pub struct SwingClock {
    #[primary_key]
    pub character_guid: u64,
    pub main_hand_ms: u64,
    pub off_hand_ms: u64,
    pub ranged_ms: u64,
    #[default(0u32)]
    pub main_hand_interval_ms: u32,
    #[default(0u32)]
    pub off_hand_interval_ms: u32,
    #[default(0u32)]
    pub ranged_interval_ms: u32,
}

crate::outside_table_catalog!(game_swing_clock);

crate::character_owned!(delete, fn sweep_delete_game_swing_clock(ctx, character_guid) {
    ctx.db.game_swing_clock().character_guid().delete(character_guid);
});
// A Transfer drops the Swing Clock, so the first swing after arrival is due at once.
crate::character_owned!(not_transported, fn sweep_transfer_game_swing_clock());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Hand {
    Main,
    Off,
    Ranged,
}

impl SwingClock {
    /// Active creatures keep both timers on the attack itself.
    pub(crate) fn of(ctx: &ReducerContext, attacker_guid: u64) -> Self {
        let carried = is_character(attacker_guid).then(|| {
            ctx.db
                .game_swing_clock()
                .character_guid()
                .find(attacker_guid)
        });
        carried
            .flatten()
            .unwrap_or_else(|| Self::none(attacker_guid))
    }

    pub(super) fn none(character_guid: u64) -> Self {
        Self {
            character_guid,
            main_hand_ms: 0,
            off_hand_ms: 0,
            ranged_ms: 0,
            main_hand_interval_ms: 0,
            off_hand_interval_ms: 0,
            ranged_interval_ms: 0,
        }
    }

    // A hand's carried stamp ahead of the clock predates a clock step back, as a row stamp does,
    // and is never.
    fn carried(&self, hand: Hand, realm_ms: u64) -> (u64, u32) {
        let (ms, interval_ms) = match hand {
            Hand::Main => (self.main_hand_ms, self.main_hand_interval_ms),
            Hand::Off => (self.off_hand_ms, self.off_hand_interval_ms),
            Hand::Ranged => (self.ranged_ms, self.ranged_interval_ms),
        };
        if ms > realm_ms {
            return (0, 0);
        }
        (ms, interval_ms)
    }

    fn carry(&mut self, hand: Hand, ms: u64, interval_ms: u32) {
        let (kept_ms, kept_interval_ms) = match hand {
            Hand::Main => (&mut self.main_hand_ms, &mut self.main_hand_interval_ms),
            Hand::Off => (&mut self.off_hand_ms, &mut self.off_hand_interval_ms),
            Hand::Ranged => (&mut self.ranged_ms, &mut self.ranged_interval_ms),
        };
        (*kept_ms, *kept_interval_ms) = (ms, interval_ms);
    }

    fn reset_melee(&mut self, now: u64, main: u32, off: Option<u32>) {
        self.carry(Hand::Main, now, main);
        if let Some(interval) = off {
            self.carry(Hand::Off, now, interval);
        }
    }

    fn delay_hands(&mut self, now: u64, delay: u32, main: bool, off: bool) {
        if main {
            self.carry(Hand::Main, now, delay);
        }
        if off {
            self.carry(Hand::Off, now, delay);
        }
    }

    fn stamps(&self) -> [(u64, u32); 3] {
        [
            (self.main_hand_ms, self.main_hand_interval_ms),
            (self.off_hand_ms, self.off_hand_interval_ms),
            (self.ranged_ms, self.ranged_interval_ms),
        ]
    }

    /// The ms until `hand` may swing again; 0 is due now. The later of the attack's stamp and the
    /// carried one decides, and the hand waits the interval that stamp began.
    pub(crate) fn wait_ms(
        &self,
        hand: Hand,
        stamp: HandStamp,
        current_ms: impl FnOnce() -> u32,
        realm_ms: u64,
    ) -> u32 {
        self.remaining_ms(hand, stamp, current_ms, realm_ms).max(0) as u32
    }

    /// Preserve overdue time when a single world tick crosses both hand deadlines.
    pub(super) fn remaining_ms(
        &self,
        hand: Hand,
        stamp: HandStamp,
        current_ms: impl FnOnce() -> u32,
        realm_ms: u64,
    ) -> i64 {
        let (carried_ms, carried_interval_ms) = self.carried(hand, realm_ms);
        if carried_ms > realm_stamp(realm_ms, stamp.last_ms) {
            let since_ms = u32::try_from(realm_ms - carried_ms).unwrap_or(u32::MAX);
            return i64::from(began_or_current(carried_interval_ms, current_ms))
                - i64::from(since_ms);
        }
        if stamp.last_ms == 0 {
            return i64::MIN;
        }
        i64::from(began_or_current(stamp.interval_ms, current_ms))
            - i64::from((realm_ms as u32).wrapping_sub(stamp.last_ms))
    }
}

fn began_or_current(began_ms: u32, current_ms: impl FnOnce() -> u32) -> u32 {
    match began_ms {
        0 => current_ms(),
        began_ms => began_ms,
    }
}

/// A hand's stamp on its attack row and the interval it then began, as vmangos resets an attack
/// timer: a later speed change waits for the next swing.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct HandStamp {
    pub(crate) last_ms: u32,
    /// 0 waits the current interval.
    pub(crate) interval_ms: u32,
}

// Unit::DealMeleeDamage uses the earlier timer, with ties going to the main hand.
// GetAttackTime is the current unhasted delay, even when haste changed the running timer.
fn parried_hand(main: u32, off: Option<u32>) -> (Hand, u32) {
    match off {
        Some(wait) if wait < main => (Hand::Off, wait),
        _ => (Hand::Main, main),
    }
}

fn parried_wait(wait: u32, delay: u32) -> u32 {
    let floor = delay as f32 * 0.20;
    if wait as f32 > 3.0 * floor {
        (wait as f32 - 2.0 * floor) as u32
    } else {
        wait.min(floor as u32)
    }
}

// Spell::OnSpellLaunch adds the same delay to both remaining timers, even
// when the character hasn't started attacking. The ranged timer is untouched.
pub(crate) fn delay_charge(ctx: &ReducerContext, caster: &WorldEntity, distance: f32) {
    let now = crate::time::now_ms(ctx);
    let delay = (200.0 + 40.0 * distance.max(0.0)) as u32;
    let mut melee = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(caster.guid)
        .filter(|attack| attack.ranged_spell_id == 0);
    write(ctx, caster.guid, |clock| {
        for hand in [Hand::Main, Hand::Off] {
            let stamp = melee.as_ref().map_or_else(HandStamp::default, |a| {
                if hand == Hand::Main {
                    a.swing_stamp()
                } else {
                    a.offhand_stamp()
                }
            });
            let remaining = clock.wait_ms(
                hand,
                stamp,
                || super::folds::hand_interval(ctx, caster, hand),
                now,
            );
            let interval = remaining.saturating_add(delay);
            clock.carry(hand, now, interval);
            // A swing on this same tick wins a tie with the stored clock.
            if stamp.last_ms != 0 && stamp.last_ms == now as u32 {
                if let Some(attack) = melee.as_mut() {
                    if hand == Hand::Main {
                        attack.swing_interval_ms = interval;
                    } else {
                        attack.offhand_swing_interval_ms = interval;
                    }
                }
            }
        }
    });
    if let Some(attack) = melee {
        MeleeAttack::update(ctx, attack);
    }
}

// A refused first swing must not count as a fired attack for retaliation
// or combat entry. Keep Character retries on the carried hand clocks.
pub(super) fn delay_ready_hands(
    ctx: &ReducerContext,
    guid: u64,
    now: u64,
    delay: u32,
    main: bool,
    off: bool,
) {
    write(ctx, guid, |clock| clock.delay_hands(now, delay, main, off));
}

pub(super) fn parry_haste(ctx: &ReducerContext, defender: &WorldEntity) {
    let guid = defender.guid;
    let realm_ms = crate::time::now_ms(ctx);
    let melee = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .filter(|attack| attack.ranged_spell_id == 0);
    let clock = SwingClock::of(ctx, guid);
    let wait = |hand, stamp: Option<HandStamp>| {
        clock.wait_ms(
            hand,
            stamp.unwrap_or_default(),
            || super::folds::hand_interval(ctx, defender, hand),
            realm_ms,
        )
    };
    let main = wait(Hand::Main, melee.as_ref().map(MeleeAttack::swing_stamp));
    if main == 0 {
        return;
    }
    let off = super::swing::usable_offhand(ctx, defender)
        .map(|_| wait(Hand::Off, melee.as_ref().map(MeleeAttack::offhand_stamp)));
    let (hand, remaining) = parried_hand(main, off);
    let delay = if hand == Hand::Off {
        super::folds::off_hand_attack_time(ctx, defender)
    } else {
        super::folds::main_hand_attack_time(ctx, defender)
    };
    let interval_ms = parried_wait(remaining, delay);
    if interval_ms == remaining {
        return;
    }
    // A running attack wakes on a stamp change. While stopped or shooting, only the
    // Character's carried melee timer changes, leaving the ranged attack untouched.
    if let Some(mut attack) = melee {
        let stamp = HandStamp {
            last_ms: realm_ms as u32,
            interval_ms,
        };
        if hand == Hand::Off {
            attack.stamp_offhand(stamp);
        } else {
            attack.stamp_swing(stamp);
        }
        MeleeAttack::update(ctx, attack);
    } else {
        write(ctx, guid, |clock| clock.carry(hand, realm_ms, interval_ms));
    }
}

/// Unit::AttackStop leaves unfinished hand timers on the unit.
pub(crate) fn park(ctx: &ReducerContext, attack: &MeleeAttack) {
    let realm_ms = crate::time::now_ms(ctx);
    if !is_character(attack.attacker_guid) {
        // Only the main hand carries across a fresh Unit::Attack. No
        // clock row for a dead, removed or already-ready creature.
        let stamp = attack.swing_stamp();
        let last = realm_stamp(realm_ms, stamp.last_ms);
        if attack.ranged_spell_id == 0
            && last != 0
            && realm_ms - last < u64::from(stamp.interval_ms)
            && crate::pass::unit(ctx, attack.attacker_guid).is_some_and(|u| !u.dead)
        {
            write(ctx, attack.attacker_guid, |clock| {
                clock.carry(Hand::Main, last, stamp.interval_ms)
            });
        }
        return;
    }
    let stamps = if attack.ranged_spell_id != 0 {
        [(Hand::Ranged, attack.swing_stamp())].to_vec()
    } else {
        [
            (Hand::Main, attack.swing_stamp()),
            (Hand::Off, attack.offhand_stamp()),
        ]
        .to_vec()
    };
    if stamps.iter().all(|&(_, stamp)| stamp.last_ms == 0) {
        return;
    }
    write(ctx, attack.attacker_guid, |clock| {
        for (hand, stamp) in stamps {
            let ms = realm_stamp(realm_ms, stamp.last_ms);
            // As in wait_ms, the row wins a tie, including a parry on the restart tick.
            if ms != 0 && ms >= clock.carried(hand, realm_ms).0 {
                clock.carry(hand, ms, stamp.interval_ms);
            }
        }
    });
}

/// Spell::cast restarts equipped melee hands at their current hasted intervals.
/// A player reset must not count as a fired swing for retaliation.
pub(crate) fn reset_after_cast(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let now = crate::time::now_ms(ctx);
    let main = super::folds::effective_swing_time(ctx, &unit);
    let off = super::swing::usable_offhand(ctx, &unit)
        .map(|(_, _, delay)| super::folds::melee_swing_interval(ctx, guid, delay));
    if !unit.is_player() {
        if let Some(mut attack) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .filter(|a| a.ranged_spell_id == 0)
        {
            let stamp = |interval_ms| HandStamp {
                last_ms: (now as u32).max(1),
                interval_ms,
            };
            attack.stamp_swing(stamp(main));
            if let Some(interval) = off {
                attack.stamp_offhand(stamp(interval));
            }
            MeleeAttack::update(ctx, attack);
            return;
        }
    }
    write(ctx, guid, |clock| clock.reset_melee(now, main, off));
    MeleeAttack::wake(ctx, guid);
}

// Creature::UpdateEntry and Pet::InitStatsForLevel call SetAttackTime,
// which starts the hand timer at creation. Recover it lazily so idle
// populations need neither a clock row nor a countdown pass.
fn initial_main(
    entered_ms: u64,
    delay: u32,
    now: u64,
    same_entry_respawn: impl FnOnce() -> bool,
) -> Option<HandStamp> {
    if entered_ms == 0 || now.checked_sub(entered_ms)? >= u64::from(delay) || same_entry_respawn() {
        return None;
    }
    Some(HandStamp {
        last_ms: (entered_ms as u32).max(1),
        interval_ms: delay,
    })
}

pub(super) fn take_creature_reset(ctx: &ReducerContext, attack: &mut MeleeAttack) {
    let guid = attack.attacker_guid;
    let clocks = ctx.db.game_swing_clock();
    let now = crate::time::now_ms(ctx);
    let carried = clocks.character_guid().find(guid);
    if carried.is_some() {
        clocks.character_guid().delete(guid);
    }
    let Some(unit) = crate::pass::unit(ctx, guid) else {
        return;
    };
    if let Some(clock) = carried {
        // A later cast, swing or parry replaces the initial deadline,
        // even if the replacement timer has already expired.
        let (ms, interval_ms) = clock.carried(Hand::Main, now);
        if ms != 0 && now - ms < u64::from(interval_ms) {
            attack.stamp_swing(HandStamp {
                last_ms: (ms as u32).max(1),
                interval_ms,
            });
        }
    } else if attack.last_swing_ms == 0 {
        let entered = unit.world_entry_micros.max(0) as u64 / 1000;
        if let Some(stamp) = initial_main(entered, unit.base_attack_time_ms, now, || {
            // Creature::Update reloads equipment, not UpdateEntry, on
            // same-template respawn. A different entry has its own GUID.
            use crate::game_creature_spawn;
            ctx.db
                .game_creature_spawn()
                .guid()
                .find(guid)
                .is_some_and(|s| s.life_seq > 1)
        }) {
            attack.stamp_swing(stamp);
        }
    }
    restart_creature_offhand(ctx, attack, &unit);
}

// Unit::Attack returns early for the same victim. On a real switch
// AttackStop(true) leaves the main hand running, then OFF_ATTACK resets.
pub(super) fn restart_creature_offhand(
    ctx: &ReducerContext,
    attack: &mut MeleeAttack,
    unit: &WorldEntity,
) {
    if let Some((_, _, delay)) = super::swing::usable_offhand(ctx, unit) {
        attack.stamp_offhand(HandStamp {
            last_ms: crate::time::now_ms_u32(ctx).max(1),
            interval_ms: super::folds::melee_swing_interval(ctx, unit.guid, delay),
        });
    }
}

/// Restarts `hand`'s swing now at its current interval, as vmangos `Unit::ResetAttackTimer` does,
/// and brings the attack's Swing Check forward.
pub(crate) fn restart(ctx: &ReducerContext, character_guid: u64, hand: Hand) {
    let realm_ms = crate::time::now_ms(ctx);
    let interval_ms = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .map_or(0, |character| {
            super::folds::hand_interval(ctx, &character, hand)
        });
    write(ctx, character_guid, |clock| {
        clock.carry(hand, realm_ms, interval_ms)
    });
    MeleeAttack::wake(ctx, character_guid);
}

/// The ranged stamp an Auto Shot starts from. The first shot waits out the running or carried
/// ranged interval and at least the wind-up, as vmangos raises the ranged timer to 500 ms.
pub(crate) fn first_shot_stamp(
    ctx: &ReducerContext,
    attacker_guid: u64,
    running: Option<&MeleeAttack>,
    interval_ms: u32,
    realm_ms: u64,
) -> HandStamp {
    let running = running
        .filter(|attack| attack.ranged_spell_id != 0)
        .map_or((0, 0), |attack| {
            (
                realm_stamp(realm_ms, attack.last_swing_ms),
                attack.swing_interval_ms,
            )
        });
    let carried = SwingClock::of(ctx, attacker_guid).carried(Hand::Ranged, realm_ms);
    let wind_up_ms = (realm_ms + u64::from(super::RANGED_INITIAL_SHOT_MS))
        .saturating_sub(u64::from(interval_ms));
    let (ms, began_ms) = [running, carried, (wind_up_ms, interval_ms)]
        .into_iter()
        .max_by_key(|&(ms, began_ms)| ms + u64::from(began_or_current(began_ms, || interval_ms)))
        .unwrap_or((wind_up_ms, interval_ms));
    HandStamp {
        last_ms: (ms as u32).max(1),
        interval_ms: began_ms,
    }
}

/// The Realm Clock ms of an attack row's wrapping 32-bit stamp; 0 stays 0.
fn realm_stamp(realm_ms: u64, stamp: u32) -> u64 {
    match stamp {
        0 => 0,
        stamp => realm_ms.saturating_sub(u64::from((realm_ms as u32).wrapping_sub(stamp))),
    }
}

// Clears a stored stamp a clock step back left ahead of the clock before it changes.
fn write(ctx: &ReducerContext, character_guid: u64, change: impl FnOnce(&mut SwingClock)) {
    let realm_ms = crate::time::now_ms(ctx);
    let clocks = ctx.db.game_swing_clock();
    let stored = clocks.character_guid().find(character_guid);
    let before = stored.as_ref().map(SwingClock::stamps);
    let mut clock = stored.unwrap_or_else(|| SwingClock::none(character_guid));
    for hand in [Hand::Main, Hand::Off, Hand::Ranged] {
        let (ms, interval_ms) = clock.carried(hand, realm_ms);
        clock.carry(hand, ms, interval_ms);
    }
    change(&mut clock);
    match before {
        Some(before) if before == clock.stamps() => {}
        Some(_) => {
            clocks.character_guid().update(clock);
        }
        None => {
            clocks.insert(clock);
        }
    }
}

pub(super) fn is_character(guid: u64) -> bool {
    lyracore_shared::guid::high(guid) == 0
}

#[cfg(test)]
mod tests {
    use super::{parried_hand, parried_wait, realm_stamp, Hand, HandStamp, SwingClock};

    #[test]
    fn first_contact_spends_only_the_unelapsed_creation_interval() {
        let clock = SwingClock::none(1);
        for age in [0, 1000, 1408, 1999, 2000, 9000] {
            let now = 5000 + age;
            let stamp = super::initial_main(5000, 2000, now, || false).unwrap_or_default();
            assert_eq!(
                clock.wait_ms(Hand::Main, stamp, || 2000, now),
                2000u32.saturating_sub(age as u32)
            );
        }
        assert!(super::initial_main(5000, 2000, 5001, || true).is_none());
        assert!(super::initial_main(5000, 2000, 4999, || false).is_none());
    }

    #[test]
    fn spell_reset_uses_each_equipped_hands_delay_and_preserves_auto_shot() {
        let mut clock = SwingClock::none(1);
        clock.carry(Hand::Ranged, 500, 3000);
        clock.reset_melee(1000, 2200, Some(1300));
        clock.reset_melee(1200, 1900, None);
        assert_eq!(clock.stamps(), [(1200, 1900), (1000, 1300), (500, 3000)]);
    }

    #[test]
    fn blocked_hands_keep_the_other_hands_deadline_and_ranged_clock() {
        for (main, off) in [(true, false), (false, true), (true, true)] {
            let mut clock = SwingClock::none(1);
            clock.carry(Hand::Main, 100, 1500);
            clock.carry(Hand::Off, 200, 1700);
            clock.carry(Hand::Ranged, 300, 2000);
            clock.delay_hands(1000, 200, main, off);
            assert_eq!(
                clock.stamps(),
                [
                    if main { (1000, 200) } else { (100, 1500) },
                    if off { (1000, 200) } else { (200, 1700) },
                    (300, 2000),
                ]
            );
        }
    }

    #[test]
    fn a_parry_hastens_only_the_earlier_hand_and_favors_main_on_a_tie() {
        assert_eq!(parried_hand(900, None), (Hand::Main, 900));
        assert_eq!(parried_hand(900, Some(900)), (Hand::Main, 900));
        assert_eq!(parried_hand(900, Some(899)), (Hand::Off, 899));
        assert_eq!(parried_hand(900, Some(0)), (Hand::Off, 0));
    }

    #[test]
    fn a_parry_saves_two_fifths_of_base_delay_but_spares_the_last_fifth() {
        for (wait, after) in [
            (0, 0),
            (399, 399),
            (400, 400),
            (401, 400),
            (1200, 400),
            (1201, 401),
            (2000, 1200),
        ] {
            assert_eq!(parried_wait(wait, 2000), after);
        }
        assert_eq!(parried_wait(1600, 2001), 799, "truncate after subtraction");
    }

    const REALM_MS: u64 = 1_800_000_000_000;

    fn carried(main_hand_ms: u64) -> SwingClock {
        SwingClock {
            main_hand_ms,
            ..SwingClock::none(1)
        }
    }

    fn swung(last_ms: u32) -> HandStamp {
        HandStamp {
            last_ms,
            interval_ms: 0,
        }
    }

    #[test]
    fn a_late_tick_keeps_the_offhand_deadline_before_the_second_main_swing() {
        let mut clock = SwingClock::none(1);
        clock.carry(Hand::Off, REALM_MS - 2000, 1900);
        let main = clock.remaining_ms(
            Hand::Main,
            swung((REALM_MS - 1950) as u32),
            || 1900,
            REALM_MS,
        );
        let off = clock.remaining_ms(Hand::Off, swung(0), || 1900, REALM_MS);
        assert_eq!((off, main), (-100, -50));
    }

    #[test]
    fn a_hand_waits_for_the_later_of_its_attack_stamp_and_its_carried_stamp() {
        let now = REALM_MS as u32;
        let wait = |clock: SwingClock, stamp: u32| {
            clock.wait_ms(Hand::Main, swung(stamp), || 3_600, REALM_MS)
        };
        assert_eq!(wait(carried(0), 0), 0, "a hand that never swung is due");
        assert_eq!(wait(carried(REALM_MS - 1_000), 0), 2_600);
        assert_eq!(wait(carried(REALM_MS - 1_000), now - 3_000), 2_600);
        assert_eq!(wait(carried(REALM_MS - 3_000), now - 1_000), 2_600);
        assert_eq!(wait(carried(REALM_MS - 4_000), 0), 0);
    }

    #[test]
    fn a_hand_waits_the_interval_its_deciding_stamp_began() {
        let now = REALM_MS as u32;
        let slowed = || 4_000;
        let began_fast = HandStamp {
            last_ms: now - 1_000,
            interval_ms: 2_000,
        };
        assert_eq!(
            carried(0).wait_ms(Hand::Main, began_fast, slowed, REALM_MS),
            1_000,
            "vmangos keeps the running attack timer through a slow"
        );
        let restarted_fast = SwingClock {
            main_hand_interval_ms: 1_500,
            ..carried(REALM_MS - 500)
        };
        assert_eq!(
            restarted_fast.wait_ms(Hand::Main, began_fast, slowed, REALM_MS),
            1_000,
            "a restart after the swing keeps the interval it began"
        );
        assert_eq!(
            carried(REALM_MS - 500).wait_ms(Hand::Main, began_fast, slowed, REALM_MS),
            3_500,
            "a carried stamp without its interval waits the current one"
        );
        assert_eq!(
            carried(0).wait_ms(Hand::Main, swung(now - 1_000), slowed, REALM_MS),
            3_000,
            "a row stamp without its interval waits the current one"
        );
    }

    #[test]
    fn a_carried_stamp_a_clock_step_back_left_ahead_is_due() {
        let wait =
            |main_hand_ms| carried(main_hand_ms).wait_ms(Hand::Main, swung(0), || 2_000, REALM_MS);
        assert_eq!(wait(REALM_MS + 1), 0);
        assert_eq!(wait(REALM_MS + 60_000), 0);
        assert_eq!(wait(REALM_MS), 2_000);
    }

    #[test]
    fn a_row_stamp_becomes_the_realm_ms_it_wrapped_from() {
        assert_eq!(realm_stamp(REALM_MS, 0), 0, "a hand that never swung");
        assert_eq!(realm_stamp(REALM_MS, REALM_MS as u32), REALM_MS);
        assert_eq!(
            realm_stamp(REALM_MS, (REALM_MS - 3_000) as u32),
            REALM_MS - 3_000
        );
        let wrapped_realm_ms = (REALM_MS | u64::from(u32::MAX)) + 100;
        assert_eq!(
            realm_stamp(wrapped_realm_ms, (wrapped_realm_ms - 300) as u32),
            wrapped_realm_ms - 300,
            "a stamp taken before the 32-bit clock wrapped"
        );
    }
}
