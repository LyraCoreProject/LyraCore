use super::*;

#[test]
fn health_buffs_truncate_after_scaling_maximum_health() {
    assert_eq!(HealthBuff::LastStand.child(1019), (12976, 305));
    assert_eq!(HealthBuff::GiftOfLife.child(1019), (23782, 152));
    assert_eq!(HealthBuff::LastStand.child(1), (12976, 0));
}

#[test]
fn blood_fury_requires_positive_whole_attack_power() {
    assert_eq!(blood_fury(25, 403), Some(100));
    assert_eq!(blood_fury(25, 3), None);
    assert_eq!(blood_fury(25, -400), None);
}

#[test]
fn berserking_uses_whole_health_percent_then_three_percent_steps() {
    for (health, expected) in [
        (1000, 10),
        (980, 10),
        (979, 11),
        (700, 20),
        (410, 29),
        (409, 30),
        (1, 30),
    ] {
        assert_eq!(berserking(health, 1000), expected);
    }
}

#[test]
fn egg_explosion_uses_combat_distance_and_stops_falling_at_twenty_five_yards() {
    assert_eq!(egg_damage(-2.0), 500.0);
    assert_eq!(egg_damage(12.5), 300.0);
    assert_eq!(egg_damage(25.0), 100.0);
    assert_eq!(egg_damage(50.0), 100.0);
}

#[test]
fn deep_wounds_scales_the_average_before_dividing_into_four_ticks() {
    assert_eq!(wound_tick(1, [90.0, 131.0]), 5);
    assert_eq!(wound_tick(2, [90.0, 131.0]), 11);
    assert_eq!(wound_tick(3, [90.0, 131.0]), 16);
}

#[test]
fn deep_wounds_averages_the_decimal_off_hand_range() {
    // A 50-52 off hand at 1.4 s with 22 attack power: (50 + 2.2) / 2 to (52 + 2.2) / 2.
    // 60% of the 26.6 average is 3.99 a tick; the whole points 26-28 would give 4.05.
    assert_eq!(wound_tick(3, [26.1, 27.1]), 3);
}

#[test]
fn swing_time_uses_the_interval_at_the_last_swing_and_handles_clock_wrap() {
    let remaining = |now, last_ms, interval_ms, current| {
        empty_clock().wait_ms(
            Hand::Main,
            HandStamp {
                last_ms,
                interval_ms,
            },
            || current,
            now,
        )
    };
    assert_eq!(remaining(1500, 1000, 2000, 3000), 1500);
    assert_eq!(remaining(1500, 1000, 0, 3000), 2500);
    assert_eq!(remaining(1500, 0, 2000, 3000), 0);
    assert_eq!(remaining(3000, 1000, 2000, 3000), 0);
    assert_eq!(remaining(10, u32::MAX - 9, 100, 0), 80);
}

fn empty_clock() -> SwingClock {
    SwingClock {
        character_guid: 1,
        main_hand_ms: 0,
        off_hand_ms: 0,
        ranged_ms: 0,
        main_hand_interval_ms: 0,
        off_hand_interval_ms: 0,
        ranged_interval_ms: 0,
    }
}

#[test]
fn deep_wounds_compares_carried_hands_even_without_an_active_victim() {
    let unit = WorldEntity::blank(1, 0, 0, [0.0; 4]);
    let mut clock = empty_clock();
    clock.main_hand_ms = 1000;
    clock.main_hand_interval_ms = 2000;
    let idle = HandStamp::default();
    assert!(wound_uses_offhand(&clock, 1500, idle, idle, &unit));
    let newer = HandStamp {
        last_ms: 1200,
        interval_ms: 2000,
    };
    assert!(!wound_uses_offhand(&clock, 1500, idle, newer, &unit));
    assert!(!wound_uses_offhand(&clock, 3000, idle, idle, &unit));
}
