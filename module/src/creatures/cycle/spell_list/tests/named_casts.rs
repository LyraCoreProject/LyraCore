use super::*;

fn fight(entry: u32, health: u32, distance: f32) -> Fight {
    let mut fight = Fight::of(vec![]);
    fight.casters[0].list_id = 0;
    actor(&mut fight, entry, health, distance);
    fight.threat = vec![unit(HEALER)];
    fight
}

fn actor(fight: &mut Fight, entry: u32, health: u32, distance: f32) {
    fight.casters[0].named =
        Some(named::Named::for_entry(entry, health, 100, || distance).unwrap());
}

#[test]
fn invaders_check_distance_to_the_victim_even_for_self_casts_and_retry_failed_attacks() {
    for (entry, spell, delay, range, target, repeat) in [
        (14455, 17207, 100, 8.0, CREATURE, 9000),
        (14458, 20005, 2000, 5.0, VICTIM, 5000),
        (14460, 23113, 1000, 10.0, CREATURE, 13000),
        (14462, 11428, 100, 5.0, VICTIM, 11000),
    ] {
        let mut f = fight(entry, 100, range);
        f.passes([T0, T0 + delay]);
        assert!(!f.cast_spells().contains(&spell));
        actor(&mut f, entry, 100, range - 0.1);
        f.refused.borrow_mut().insert(spell);
        f.pass(T0 + delay + 1);
        assert!(!f.cast_spells().contains(&spell));
        f.refused.borrow_mut().clear();
        let start = T0 + delay + 2;
        f.pass(start);
        assert_eq!(f.casts.last(), Some(&(CREATURE, spell, target)));
        f.pass(start + repeat - 1);
        assert_eq!(f.cast_spells().iter().filter(|&&s| s == spell).count(), 1);
        f.pass(start + repeat);
        assert_eq!(f.cast_spells().iter().filter(|&&s| s == spell).count(), 2);
    }
}

#[test]
fn invader_shields_wait_after_an_existing_aura_and_shocks_work_at_range() {
    for (entry, shield, repeat) in [(14455, 12550, 10000), (14460, 11968, 6000)] {
        let mut f = fight(entry, 100, 15.0);
        f.auras.insert((CREATURE, shield));
        f.passes([T0, T0 + 100]);
        f.auras.clear();
        f.pass(T0 + 99 + repeat);
        assert!(f.casts.is_empty());
        f.pass(T0 + 100 + repeat);
        assert_eq!(f.casts, [(CREATURE, shield, CREATURE)]);
    }
    for (entry, shock) in [(14458, 19133), (14462, 23114)] {
        let mut f = fight(entry, 100, 15.0);
        f.passes([T0, T0 + 2999]);
        assert!(f.casts.is_empty());
        f.pass(T0 + 3000);
        assert_eq!(f.casts, [(CREATURE, shock, VICTIM)]);
    }
}

#[test]
fn dungeon_scripts_keep_their_first_delays_and_distinguish_victim_from_random_threat() {
    for (entry, delay, spell, target) in [
        (9031, 3000, 13787, CREATURE),
        (9236, 2000, 24673, CREATURE),
        (10432, 2000, 18399, CREATURE),
        (10502, 5000, 15487, VICTIM),
        (10504, 7000, 15570, HEALER),
        (15327, 3000, 25190, HEALER),
        (15343, 2000, 25174, VICTIM),
    ] {
        let mut f = fight(entry, 100, 4.0);
        f.passes([T0, T0 + delay - 1]);
        assert!(f.casts.is_empty());
        f.pass(T0 + delay);
        assert_eq!(f.casts, [(CREATURE, spell, target)]);
    }
    // Hex stays ready until Vosh'gajin finds an attacker, even if that
    // attacker is outside spell range and the cast subsequently fails.
    let mut f = fight(9236, 100, 4.0);
    f.threat.clear();
    f.passes([T0, T0 + 8000]);
    f.threat.push(ListUnit {
        in_spell_range: false,
        ..unit(HEALER)
    });
    f.refused.borrow_mut().insert(16708);
    f.pass(T0 + 8001);
    assert_eq!(f.timers().ready_ms[1], T0 + 23001);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 8002);
    assert_eq!(f.cast_spells(), [24673]);

    let mut f = fight(9031, 100, 4.0);
    f.refused.borrow_mut().insert(15472);
    f.passes([T0, T0 + 7000]);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 7001, T0 + 12000, T0 + 14000, T0 + 16000]);
    assert_eq!(f.cast_spells(), [13787, 12493, 15472, 15471]);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 15471, HEALER)));
}

#[test]
fn gorosh_pauses_bloodlust_above_half_and_landslide_interrupts_below_half() {
    let mut f = fight(9027, 51, 4.0);
    f.pass(T0);
    assert!(f.casts.is_empty());
    actor(&mut f, 9027, 50, 4.0);
    f.pass(T0 + 100);
    assert_eq!(f.cast_spells(), [21049]);
    actor(&mut f, 9027, 51, 4.0);
    f.pass(T0 + 10100);
    actor(&mut f, 9027, 50, 4.0);
    f.pass(T0 + 55099);
    assert_eq!(f.cast_spells(), [21049, 15589, 15708]);
    f.pass(T0 + 55100);
    assert_eq!(f.cast_spells(), [21049, 15589, 15708, 21049]);

    let mut f = fight(12203, 50, 4.0);
    f.pass(T0);
    f.casting.borrow_mut().insert(CREATURE);
    actor(&mut f, 12203, 49, 4.0);
    f.pass(T0 + 1);
    assert_eq!(
        *f.steps.borrow(),
        [Step::Interrupt, Step::Gates(21808), Step::Start(21808)]
    );
}

#[test]
fn polkelt_and_the_hive_zara_soldier_spend_their_one_shot_per_engagement() {
    for (entry, spell, health) in [(10901, 12038, 100), (15320, 22857, 19)] {
        let mut f = fight(entry, health, 4.0);
        f.passes([T0, T0 + 1, T0 + 2]);
        assert_eq!(f.cast_spells(), [spell]);
        f.timers.borrow_mut().clear();
        f.pass(T0 + 3);
        assert_eq!(f.cast_spells(), [spell, spell]);
    }
}

#[test]
fn ferra_and_nightmare_summons_retry_and_filter_their_targets() {
    let mut f = fight(14308, 100, 4.0);
    f.refused.borrow_mut().insert(22911);
    f.pass(T0);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 1, T0 + 5000]);
    assert_eq!(f.cast_spells(), [22911, 17156]);

    let mut f = fight(15302, 100, 4.0);
    f.passes([T0, T0 + 8000, T0 + 10000]);
    assert_eq!(
        f.casts,
        [(CREATURE, 24840, CREATURE), (CREATURE, 24839, VICTIM)]
    );

    let mut f = fight(15260, 100, 4.0);
    f.threat = vec![
        ListUnit {
            is_game_master: true,
            ..unit(30)
        },
        ListUnit {
            power_type: power_type::RAGE,
            ..unit(VICTIM)
        },
        unit(HEALER),
    ];
    f.passes([T0, T0 + 1000, T0 + 4000, T0 + 5000]);
    assert_eq!(
        f.casts,
        [
            (CREATURE, 24957, VICTIM),
            (CREATURE, 16247, VICTIM),
            (CREATURE, 24957, VICTIM),
            (CREATURE, 6726, HEALER)
        ]
    );
}
