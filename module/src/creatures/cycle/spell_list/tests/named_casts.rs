use super::*;

#[test]
fn imported_combat_scripts_select_a_named_rotation() {
    let scripts = lyracore_shared::creature_scripts::COMBAT_SCRIPTS;
    assert!(scripts.windows(2).all(|pair| pair[0].0 < pair[1].0));
    for &(entry, script) in scripts {
        assert!(
            named::Named::for_entry(entry, 100, 100, || 4.0).is_some(),
            "{entry} {script}"
        );
    }
}

fn fight(entry: u32, health: u32, distance: f32) -> Fight {
    let mut fight = Fight::of(vec![]);
    fight.casters[0].list_id = 0;
    if entry == 10323 {
        fight.sunder_spell = 11971;
    }
    actor(&mut fight, entry, health, distance);
    fight.threat = vec![unit(HEALER)];
    fight
}

fn actor(fight: &mut Fight, entry: u32, health: u32, distance: f32) {
    fight.casters[0].named =
        Some(named::Named::for_entry(entry, health, 100, || distance).unwrap());
}

#[test]
fn ironaya_rearms_arcing_smash_on_refusal_and_waits_past_thirteen_seconds() {
    let mut f = fight(7228, 100, 4.0);
    f.refused.borrow_mut().insert(8374);
    f.pass(T0);
    assert_eq!(f.timers().ready_ms[1], T0 + 13000);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 13000);
    assert!(f.casts.is_empty());
    f.pass(T0 + 13001);
    assert_eq!(f.casts, [(CREATURE, 8374, CREATURE)]);
}

#[test]
fn uldaman_threat_switches_on_refusal_and_only_slumber_repeats() {
    for (entry, spell, delay) in [(7228, 10101, 0), (4863, 3636, 2001)] {
        let mut f = fight(entry, 49, 4.0);
        f.threat = vec![unit(VICTIM), unit(HEALER)];
        f.refused.borrow_mut().insert(spell);
        f.pass(T0);
        if delay != 0 {
            f.pass(T0 + delay - 1);
            assert!(f.threat_changes.is_empty());
            f.pass(T0 + delay);
        }
        assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -100)]);
        assert_eq!(f.casters[0].victim, HEALER);
        f.refused.borrow_mut().clear();
        f.pass(T0 + delay + 28000);
        assert_eq!(f.threat_changes.len(), 1);
        f.pass(T0 + delay + 28001);
        if entry == 4863 {
            assert_eq!(f.casts, [(CREATURE, spell, HEALER)]);
            assert_eq!(f.threat_changes[1], (CREATURE, HEALER, -100));
        } else {
            assert_eq!(f.threat_changes.len(), 1);
            assert!(!f.cast_spells().contains(&spell));
        }
    }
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
fn doomrel_summons_once_at_half_health_even_between_whole_percentages() {
    let mut f = fight(9039, 100, 4.0);
    for (elapsed, health) in [(0, 501), (1, 500), (2, 499)] {
        f.casters[0].named = named::Named::for_entry(9039, health, 1000, || 4.0);
        f.pass(T0 + elapsed);
        if health > 500 {
            assert!(f.casts.is_empty());
        } else {
            assert_eq!(f.casts, [(CREATURE, 15092, CREATURE)]);
        }
    }
}

#[test]
fn krastinov_drops_threat_on_attempt_but_emotes_only_on_frenzy_success() {
    let mut f = fight(11261, 25, 4.0);
    f.refused.borrow_mut().extend([8269, 18103]);
    f.passes([T0, T0 + 1000, T0 + 9000]);
    assert!(f.texts.is_empty());
    assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -100)]);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 9001);
    assert_eq!(f.texts, [(CREATURE, 7797)]);
    assert_eq!(f.threat_changes.len(), 1);
    f.pass(T0 + 19000);
    assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -100); 2]);
    assert_eq!(f.texts.len(), 1);
}

#[test]
fn grizzle_emotes_only_after_a_successful_frenzy() {
    let mut f = fight(9028, 50, 4.0);
    f.refused.borrow_mut().insert(8269);
    f.pass(T0);
    assert!(f.texts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 1);
    assert_eq!(f.texts, [(CREATURE, 7797)]);
    f.pass(T0 + 15000);
    assert_eq!(f.texts.len(), 1);
    f.pass(T0 + 15001);
    assert_eq!(f.texts, [(CREATURE, 7797); 2]);
}

#[test]
fn vishas_yells_once_at_each_health_threshold_until_reset() {
    let mut f = fight(3983, 61, 4.0);
    f.pass(T0);
    assert!(f.texts.is_empty());
    actor(&mut f, 3983, 60, 4.0);
    f.pass(T0 + 1);
    assert_eq!(f.texts, [(CREATURE, 6206)]);
    actor(&mut f, 3983, 100, 4.0);
    f.pass(T0 + 2);
    actor(&mut f, 3983, 25, 4.0);
    f.passes([T0 + 3, T0 + 4]);
    assert_eq!(f.texts, [(CREATURE, 6206), (CREATURE, 6207)]);
    // One update can cross both thresholds; UpdateAI checks 60% first.
    let mut g = fight(3983, 30, 4.0);
    g.pass(T0);
    assert_eq!(g.texts, [(CREATURE, 6206), (CREATURE, 6207)]);
}

#[test]
fn lorik_blocks_holy_light_for_a_second_after_divine_shield() {
    let mut f = fight(1846, 15, 4.0);
    f.casters[0].named.as_mut().unwrap().mana = 1000;
    let spells = |f: &Fight| -> Vec<u32> {
        f.cast_spells()
            .into_iter()
            .filter(|&spell| spell != 8990)
            .collect()
    };
    f.passes([T0, T0 + 2001]);
    assert_eq!(spells(&f), [13874]);
    f.pass(T0 + 3002);
    assert_eq!(spells(&f), [13874]);
    f.pass(T0 + 4003);
    assert_eq!(spells(&f), [13874, 15493]);
}

#[test]
fn malicia_repeats_healing_touch_from_the_timer_left_before_the_update() {
    for (remaining, delay) in [(0, 5500), (1, 5500), (2, 30000)] {
        let mut f = fight(10505, 100, 4.0);
        let due = T0 + 25000;
        f.passes([T0, due - remaining]);
        assert!(!f.cast_spells().contains(&9889));
        f.refused.borrow_mut().insert(9889);
        f.pass(due + 1);
        let repeat = due + 1 + delay;
        assert_eq!(f.timers().ready_ms[6], repeat);
        f.refused.borrow_mut().clear();
        f.pass(repeat);
        assert!(!f.cast_spells().contains(&9889));
        f.pass(repeat + 1);
        assert_eq!(f.casts.last(), Some(&(CREATURE, 9889, CREATURE)));
    }
}

#[test]
fn dungeon_scripts_keep_their_first_delays_and_distinguish_victim_from_random_threat() {
    for (entry, delay, spell, target) in [
        (9031, 3000, 13787, CREATURE),
        (9236, 2000, 24673, CREATURE),
        (10384, 20000, 16336, VICTIM),
        (10385, 20000, 16336, VICTIM),
        (10432, 2000, 18399, CREATURE),
        (10502, 5000, 15487, VICTIM),
        (10504, 7000, 15570, HEALER),
        (10507, 15000, 20691, VICTIM),
        (10508, 2000, 18100, CREATURE),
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

#[test]
fn alterac_commanders_share_cooldowns_only_after_success() {
    let mut f = fight(11948, 100, 4.0);
    f.refused.borrow_mut().insert(19135);
    f.passes([T0, T0 + 12000]);
    assert_eq!(f.casts, [(CREATURE, 19136, VICTIM)]);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 12999, T0 + 13000, T0 + 13999, T0 + 14000]);
    assert_eq!(f.cast_spells(), [19136, 19135, 15588]);

    let mut f = fight(11946, 31, 4.0);
    f.passes([T0, T0 + 1000]);
    assert!(f.casts.is_empty());
    actor(&mut f, 11946, 30, 4.0);
    f.passes([T0 + 1001, T0 + 8000, T0 + 18000]);
    assert_eq!(f.cast_spells(), [28747, 13736, 19128]);

    let mut f = fight(11947, 100, 4.0);
    f.passes([T0, T0 + 4000, T0 + 7000, T0 + 9000]);
    assert_eq!(f.cast_spells(), [15284, 16856, 19134]);

    let mut f = fight(11949, 100, 16.0);
    f.threat.insert(0, unit(VICTIM));
    f.passes([T0, T0 + 1750, T0 + 2750]);
    assert_eq!(
        f.casts,
        [
            (CREATURE, 5530, VICTIM),
            (CREATURE, 15534, HEALER),
            (CREATURE, 20420, VICTIM)
        ]
    );
}

#[test]
fn warmasters_pair_whirlwinds_and_retry_a_missed_window() {
    for entry in 14762..=14777 {
        let mut f = fight(entry, 30, 4.0);
        f.passes([T0, T0 + 4000, T0 + 8000, T0 + 12000, T0 + 13999, T0 + 14000]);
        assert_eq!(f.cast_spells(), [8599, 23511, 20684, 13736, 13736]);
        assert!(f.casts.iter().all(|cast| cast.2 == CREATURE));
        assert_eq!(f.timers().ready_ms[0], T0 + 25000);
        f.pass(T0 + 25000);
        f.refused.borrow_mut().insert(13736);
        f.pass(T0 + 27000);
        f.refused.borrow_mut().clear();
        f.pass(T0 + 29000);
        assert_eq!(f.timers().ready_ms[0], T0 + 31000);
    }
}

#[test]
fn alterac_riders_pause_all_timers_outside_thirty_yards() {
    for entry in 14943..=14948 {
        let mut f = fight(entry, 100, 30.0);
        f.passes([T0, T0 + 20000]);
        assert!(f.casts.is_empty());
        actor(&mut f, entry, 100, 29.9);
        f.passes([T0 + 20001, T0 + 27999, T0 + 28000, T0 + 33000]);
        assert_eq!(f.cast_spells(), [22088, 22088, 15285, 22088, 21188]);
        assert!(f.casts.iter().all(|cast| cast.2 == VICTIM));
    }
}

#[test]
fn alterac_escorts_keep_healing_cooldowns_and_world_boss_cast_order() {
    for (entry, attack) in [(13236, 15616), (13284, 21401)] {
        let mut f = fight(entry, 69, 4.0);
        // The spawn shield and aggro totem are still present.
        f.auras.insert((CREATURE, 12550));
        f.near.push(ListUnit {
            entry: 2630,
            ..friend(FRIEND)
        });
        f.pass(T0);
        actor(&mut f, entry, 70, 4.0);
        f.passes([T0 + 5000, T0 + 7000]);
        actor(&mut f, entry, 69, 4.0);
        f.pass(T0 + 7001);
        assert_eq!(
            f.casts,
            [
                (CREATURE, 12492, CREATURE),
                (CREATURE, attack, VICTIM),
                (CREATURE, 12492, CREATURE)
            ]
        );
    }
    for entry in [13442, 13443] {
        let mut f = fight(entry, 100, 4.0);
        f.passes([T0, T0 + 3000, T0 + 7000]);
        assert_eq!(f.cast_spells(), [21668, 22127, 21668]);
    }
    let mut f = fight(13256, 100, 4.0);
    f.passes([T0, T0 + 10000]);
    assert_eq!(f.cast_spells(), [21367, 21369, 14907, 19133, 15878, 16869]);
    let mut f = fight(13419, 100, 4.0);
    f.passes([T0, T0 + 10000]);
    assert_eq!(f.cast_spells(), [20654, 21670, 21669, 21668, 21667]);
    assert_eq!(f.casts[0].2, CREATURE);
}

#[test]
fn nightmare_dragons_require_more_than_six_continuous_seconds_without_sight() {
    for entry in 14887..=14890 {
        let mut f = fight(entry, 100, 4.0);
        f.blind.insert(VICTIM);
        f.passes([T0, T0 + 6000]);
        f.blind.clear();
        f.pass(T0 + 6001);
        f.blind.insert(VICTIM);
        f.pass(T0 + 12001);
        assert!(!f.cast_spells().contains(&24776));
        f.refused.borrow_mut().insert(24776);
        f.pass(T0 + 12002);
        f.refused.borrow_mut().clear();
        f.passes([T0 + 12003, T0 + 18003, T0 + 18004]);
        assert_eq!(
            f.casts
                .iter()
                .filter(|&&cast| cast == (CREATURE, 24776, VICTIM))
                .count(),
            2
        );
    }
}

#[test]
fn nightmare_dragons_stop_before_their_special_when_the_home_area_changes() {
    let mut f = fight(14889, 24, 4.);
    f.outside_home = true;
    f.pass(T0);
    assert!(f.cast_spells().contains(&25044));
    assert!(!f.cast_spells().contains(&24910));
}

#[test]
fn nightmare_dragons_spend_one_threshold_per_successful_update() {
    for (entry, spell, aggro, special) in
        [(14888, 24811, 10883, 10882), (14889, 24910, 10885, 10884)]
    {
        let mut f = fight(entry, 75, 4.0);
        f.pass(T0);
        assert!(!f.cast_spells().contains(&spell));
        actor(&mut f, entry, 24, 4.0);
        f.refused.borrow_mut().insert(spell);
        f.pass(T0 + 1);
        assert_eq!(
            f.steps
                .borrow()
                .iter()
                .filter(|&&step| step == Step::Gates(spell))
                .count(),
            1
        );
        assert_eq!(f.texts, [(CREATURE, aggro)]);
        f.refused.borrow_mut().clear();
        for i in 1..=4 {
            f.pass(T0 + 1 + i);
            assert_eq!(f.texts[1..], vec![(CREATURE, special); i.min(3) as usize]);
            assert_eq!(
                f.cast_spells().iter().filter(|&&id| id == spell).count() as u64,
                i.min(3)
            );
        }
    }
}

#[test]
fn icecrown_guardian_retries_blood_tap_until_success_then_waits_fifteen_seconds() {
    let mut f = fight(16441, 100, 4.0);
    f.passes([T0, T0 + 15000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(28470);
    f.pass(T0 + 15001);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 15002, T0 + 30002]);
    assert_eq!(f.casts, [(CREATURE, 28470, VICTIM)]);
    f.pass(T0 + 30003);
    assert_eq!(f.cast_spells(), [28470, 28470]);
}

#[test]
fn claw_tentacles_and_abominations_retry_their_victim_casts_independently() {
    for (entry, spell, first) in [
        (15725, 26141, 2000),
        (15728, 26141, 2000),
        (16428, 28467, 7500),
    ] {
        let mut f = fight(entry, 100, 4.0);
        f.refused.borrow_mut().insert(spell);
        f.passes([T0, T0 + first]);
        assert!(f.casts.is_empty());
        f.refused.borrow_mut().clear();
        f.pass(T0 + first + 1);
        assert_eq!(f.casts, [(CREATURE, spell, VICTIM)]);
    }
    let mut f = fight(15728, 100, 4.0).rolling([0, 1000]);
    f.passes([T0, T0 + 2000, T0 + 6000, T0 + 7000]);
    assert_eq!(f.cast_spells(), [26141, 6524, 26141, 3391]);
}

#[test]
fn huhuran_replaces_sting_permanently_on_health_or_timeout() {
    for (health, delay) in [(30, 33000), (31, 300000)] {
        let mut f = fight(15509, 31, 4.0);
        f.passes([T0, T0 + 18000]);
        assert!(f.casts.contains(&(CREATURE, 26180, VICTIM)));
        actor(&mut f, 15509, health, 4.0);
        let transition = T0 + delay;
        f.pass(transition);
        assert!(!f.cast_spells().contains(&26068));
        actor(&mut f, 15509, 100, 4.0);
        f.pass(transition + 1);
        assert_eq!(f.casts.last(), Some(&(CREATURE, 26068, CREATURE)));
        f.auras.insert((CREATURE, 26068));
        f.pass(transition + 40000);
        f.auras.clear();
        f.pass(transition + 40001);
        let spells = f.cast_spells();
        assert_eq!(spells.iter().filter(|&&id| id == 26180).count(), 2);
        assert_eq!(spells.iter().filter(|&&id| id == 26068).count(), 2);
    }
}

#[test]
fn nightmare_dragons_filter_random_players_and_keep_both_fog_casts() {
    for (entry, spell) in [(14887, 24819), (14889, 24928), (14890, 24857)] {
        let mut f = fight(entry, 100, 4.0);
        f.threat = vec![
            ListUnit {
                is_game_master: true,
                ..unit(VICTIM)
            },
            ListUnit {
                is_character: false,
                ..unit(FRIEND)
            },
            unit(HEALER),
        ];
        f.passes([T0, T0 + 11000, T0 + 20000]);
        assert!(f.casts.contains(&(CREATURE, spell, HEALER)));
        assert!(f.casts.contains(&(CREATURE, 24818, VICTIM)));
        assert!(f.casts.contains(&(CREATURE, 15847, CREATURE)));
        assert!(f
            .cast_spells()
            .windows(2)
            .any(|pair| pair == [24813, 24814]));
    }
}

#[test]
fn feugen_retries_static_field_without_delaying_war_stomp() {
    let mut f = fight(15930, 100, 4.0);
    f.refused.borrow_mut().insert(28135);
    f.passes([T0, T0 + 6000]);
    assert_eq!(f.timers().ready_ms, [T0 + 15000, T0 + 6100]);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 6099);
    assert!(f.casts.is_empty());
    f.passes([T0 + 6100, T0 + 12100, T0 + 15000]);
    assert_eq!(f.cast_spells(), [28135, 28135, 28125]);
    assert!(f.casts.iter().all(|cast| cast.2 == CREATURE));
    assert_eq!(f.timers().ready_ms, [T0 + 30000, T0 + 18100]);
}

#[test]
fn grobbulus_retries_slime_spray_after_100_ms_before_starting_the_repeat_timer() {
    let mut f = fight(15931, 100, 0.);
    f.refused.borrow_mut().insert(28157);
    f.passes([T0, T0 + 20000]);
    assert_eq!(f.timers().ready_ms[0], T0 + 20100);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 20099);
    assert!(f.casts.is_empty());
    f.pass(T0 + 20100);
    assert_eq!(f.casts, [(CREATURE, 28157, VICTIM)]);
    assert_eq!(f.timers().ready_ms[0], T0 + 50100);
}

#[test]
fn lucifron_retries_doom_after_100_ms_then_repeats_from_success() {
    let mut f = fight(12118, 100, 0.);
    f.refused.borrow_mut().insert(19702);
    f.passes([T0, T0 + 6000, T0 + 10000]);
    assert_eq!(f.timers().ready_ms[0], T0 + 10100);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 10099);
    assert_eq!(f.cast_spells(), [19460]);
    f.pass(T0 + 10100);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 19702, CREATURE)));
    assert_eq!(f.timers().ready_ms[0], T0 + 30100);
}

#[test]
fn gehennas_retries_only_the_refused_shadow_bolt() {
    let mut f = fight(12259, 100, 0.);
    f.refused.borrow_mut().insert(19728);
    f.passes([T0, T0 + 3000]);
    assert_eq!(f.casts, [(CREATURE, 19729, VICTIM)]);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 3100);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 19728, HEALER)));
    assert_eq!(&f.timers().ready_ms[2..], &[T0 + 6100, T0 + 6000]);
}

#[test]
fn geddon_interrupts_and_holds_position_once_strictly_below_five_percent() {
    let mut f = fight(12056, 5, 0.);
    f.casting.borrow_mut().insert(CREATURE);
    f.pass(T0);
    assert!(!f.timers().holds_position);
    actor(&mut f, 12056, 4, 0.);
    f.passes([T0 + 1, T0 + 2]);
    assert_eq!(f.cast_spells(), [20478]);
    assert_eq!(f.steps.borrow().first(), Some(&Step::Interrupt));
    assert!(f.timers().holds_position);
}

#[test]
fn sulfuron_inspires_an_unbuffed_fighting_creature_before_himself() {
    let mut f = fight(12098, 100, 0.);
    f.near = vec![friend(12), friend(FRIEND), unit(HEALER)];
    f.auras.insert((12, 19779));
    f.passes([T0, T0 + 13000]);
    assert_eq!(f.searched_radius.get(), 45);
    assert_eq!(
        &f.casts[..2],
        &[(CREATURE, 19779, FRIEND), (CREATURE, 19779, CREATURE)]
    );
    assert_eq!(f.timers().ready_ms[1], T0 + 33000);
}

#[test]
fn firewalker_opens_at_six_seconds_then_fires_six_blossoms_and_repeats() {
    let mut f = fight(11666, 100, 0.);
    f.passes([T0, T0 + 5999]);
    assert!(f.casts.is_empty());
    f.pass(T0 + 6000);
    for second in 7..=13 {
        f.pass(T0 + second * 1000);
    }
    assert_eq!(
        f.cast_spells(),
        [19636, 19637, 19637, 19637, 19637, 19637, 19637]
    );
    f.pass(T0 + 18000);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 19636, CREATURE)));
}

#[test]
fn golemagg_keeps_earthquake_dormant_until_damage_arms_it_and_retries_on_failure() {
    let mut f = fight(11988, 9, 0.);
    f.pass(T0);
    assert_eq!(f.timers().ready_ms[2], u64::MAX);
    {
        let mut timers = f.timers.borrow_mut();
        let state = timers.get_mut(&CREATURE).unwrap();
        crate::instance::molten_core::reactions::arm_earthquake(
            &mut state.ready_ms,
            &mut state.next_pass_ms,
            T0,
        );
        crate::instance::molten_core::reactions::arm_earthquake(
            &mut state.ready_ms,
            &mut state.next_pass_ms,
            T0 + 1,
        );
        assert_eq!(state.next_pass_ms, T0 + 5000);
        assert_eq!(state.ready_ms[2], T0 + 5000);
    }
    f.refused.borrow_mut().insert(19798);
    f.pass(T0 + 5000);
    assert_eq!(f.timers().next_pass_ms, T0 + 6000);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 6000);
    assert_eq!(f.casts, [(CREATURE, 19798, VICTIM)]);
    assert_eq!(f.timers().ready_ms[2], T0 + 11000);
}

#[test]
fn garr_and_firesworn_retry_one_second_after_a_refusal() {
    for (entry, spell, target) in [(12057, 19496, CREATURE), (12099, 15732, VICTIM)] {
        let mut f = fight(entry, 100, 0.);
        f.refused.borrow_mut().insert(spell);
        f.passes([T0, T0 + 10000]);
        assert_eq!(f.timers().next_pass_ms, T0 + 11000);
        f.refused.borrow_mut().clear();
        f.pass(T0 + 11000);
        assert_eq!(f.casts, [(CREATURE, spell, target)]);
    }
}

#[test]
fn shazzrah_gate_is_triggered_and_repeats_only_after_success() {
    let mut f = fight(12264, 100, 0.);
    f.casting.borrow_mut().insert(CREATURE);
    f.refused.borrow_mut().insert(23138);
    f.passes([T0, T0 + 25000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 25100);
    assert_eq!(f.casts, [(CREATURE, 23138, CREATURE)]);
    assert_eq!(f.timers().ready_ms[4], T0 + 50100);
}

#[test]
fn lava_surger_pauses_during_banish_then_picks_the_farthest_visible_player_in_range() {
    let mut f = fight(12101, 100, 0.);
    f.threat = vec![
        ListUnit {
            distance_yd: 10.,
            ..unit(VICTIM)
        },
        ListUnit {
            distance_yd: 20.,
            ..unit(HEALER)
        },
        ListUnit {
            distance_yd: 25.,
            ..unit(22)
        },
        ListUnit {
            distance_yd: 30.,
            in_spell_range: false,
            ..unit(23)
        },
        ListUnit {
            distance_yd: 35.,
            is_character: false,
            ..unit(24)
        },
    ];
    f.blind.insert(22);
    f.pass(T0);
    f.casters[0].named.as_mut().unwrap().stunned = true;
    f.pass(T0 + 3000);
    f.casters[0].named.as_mut().unwrap().stunned = false;
    f.pass(T0 + 3999);
    assert!(f.casts.is_empty());
    f.pass(T0 + 4000);
    assert_eq!(f.casts, [(CREATURE, 19196, HEALER)]);
    assert_eq!(f.timers().ready_ms, [T0 + 9000]);
}

#[test]
fn ancient_core_hound_keeps_one_debuff_per_engagement_and_resets_cone_on_attempt() {
    let mut f = fight(11673, 100, 0.).rolling([0, 0, 5]);
    f.refused.borrow_mut().insert(19630);
    f.passes([T0, T0 + 4000]);
    assert_eq!(f.casts, [(CREATURE, 19771, VICTIM)]);
    assert_eq!(f.timers().ready_ms[0], T0 + 10000);
    f.passes([T0 + 12000, T0 + 26000]);
    assert_eq!(f.cast_spells().iter().filter(|&&id| id == 19372).count(), 2);
    f.timers.borrow_mut().clear();
    f.pass(T0 + 27000);
    assert_eq!(f.timers().ready_ms[3], 19364);
}

#[test]
fn gordok_guards_call_once_below_half_even_when_enrage_fails() {
    for entry in [14321, 14323, 14326] {
        let mut f = fight(entry, 50, 2.0);
        f.pass(T0);
        assert!(f.guard_calls.is_empty());
        assert!(f.casts.is_empty());
        actor(&mut f, entry, 49, 2.0);
        f.refused.borrow_mut().insert(8269);
        f.pass(T0 + 1);
        f.refused.borrow_mut().clear();
        f.pass(T0 + 2);
        assert_eq!(*f.steps.borrow(), [Step::Gates(8269)]);
        assert_eq!(f.guard_calls, [(CREATURE, VICTIM)]);
        assert!(f.casts.is_empty());
        f.timers.borrow_mut().clear();
        f.pass(T0 + 3);
        assert_eq!(f.casts, [(CREATURE, 8269, CREATURE)]);
        assert_eq!(f.guard_calls.len(), 2);
    }
}

#[test]
fn guards_charge_the_farthest_eligible_player_and_wait_for_a_cast_to_bash() {
    let mut f = fight(14321, 100, 2.0);
    let at = |guid, distance_yd| ListUnit {
        distance_yd,
        combat_distance_yd: distance_yd - 3.0,
        ..unit(guid)
    };
    f.threat = vec![
        unit(VICTIM),
        at(HEALER, 12.0),
        ListUnit {
            is_character: false,
            ..at(31, 15.0)
        },
        at(32, 18.0),
        ListUnit {
            in_spell_range: false,
            ..at(33, 50.0)
        },
    ];
    f.blind.insert(32);
    f.passes([T0, T0 + 499]);
    assert!(f.casts.is_empty());
    f.passes([T0 + 500, T0 + 8000]);
    assert_eq!(f.casts, [(CREATURE, 15749, HEALER)]);
    f.casting.borrow_mut().insert(VICTIM);
    f.passes([T0 + 8001, T0 + 10000, T0 + 20000]);
    assert_eq!(
        f.cast_spells(),
        [15749, 11972, 14516, 15749, 11972, 14516, 10101]
    );
}

#[test]
fn only_slipkik_checks_ice_lock_three_seconds_after_a_successful_charge() {
    for entry in [14321, 14323, 14326] {
        let mut f = fight(entry, 100, 2.0);
        f.refused.borrow_mut().insert(15749);
        f.passes([T0, T0 + 500]);
        f.refused.borrow_mut().clear();
        f.pass(T0 + 1000);
        f.auras.insert((CREATURE, 22856));
        f.pass(T0 + 3999);
        assert!(f.timers.borrow().contains_key(&CREATURE));
        f.pass(T0 + 4000);
        assert_eq!(f.timers.borrow().contains_key(&CREATURE), entry != 14323);
    }
}

#[test]
fn gordok_checks_the_current_victim_independently_of_sunder_stacks() {
    for (stacks, delay) in [(4, 5000), (5, 15000)] {
        let mut f = fight(11501, 100, 2.0);
        f.sunder_stacks = stacks;
        f.passes([T0, T0 + 2499]);
        assert!(f.observer_checks.is_empty());
        f.passes([T0 + 2500, T0 + 4000]);
        assert_eq!(f.casts, [(CREATURE, 15572, VICTIM)]);
        assert_eq!(f.timers().ready_ms[0], T0 + 4000 + delay);
        f.casters[0].victim = HEALER;
        f.passes([T0 + 4999, T0 + 5000]);
        assert_eq!(f.observer_checks, [VICTIM, HEALER]);
    }
}

#[test]
fn gordok_charges_a_player_below_the_top_threat_after_his_melee_spells() {
    let mut f = fight(11501, 100, 2.0);
    f.threat = vec![
        unit(VICTIM),
        ListUnit {
            is_character: false,
            ..unit(31)
        },
        unit(HEALER),
    ];
    f.passes([T0, T0 + 15000]);
    assert_eq!(
        f.casts,
        [
            (CREATURE, 15572, VICTIM),
            (CREATURE, 15708, VICTIM),
            (CREATURE, 16727, CREATURE),
            (CREATURE, 22886, HEALER),
        ]
    );
}

#[test]
fn berserker_spends_enrage_once_strictly_below_half_health() {
    let mut f = fight(11352, 50, 4.0);
    f.pass(T0);
    assert!(f.casts.is_empty());
    actor(&mut f, 11352, 49, 4.0);
    f.pass(T0 + 500);
    assert_eq!(f.casts, [(CREATURE, 8269, CREATURE)]);
    actor(&mut f, 11352, 99, 4.0);
    f.pass(T0 + 1000);
    actor(&mut f, 11352, 20, 4.0);
    f.pass(T0 + 121000);
    assert_eq!(f.cast_spells(), [8269, 11130, 15588, 16508]);
}

#[test]
fn hakkar_retries_refused_aspects_and_casts_thekal_and_arlokk_on_himself() {
    let mut f = fight(14834, 100, 4.0);
    f.refused.borrow_mut().insert(24687);
    f.passes([T0, T0 + 4000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.passes([T0 + 4500, T0 + 7000, T0 + 8000, T0 + 12000, T0 + 18000]);
    assert_eq!(
        f.casts,
        [
            (CREATURE, 24687, VICTIM),
            (CREATURE, 24688, VICTIM),
            (CREATURE, 24689, CREATURE),
            (CREATURE, 24686, VICTIM),
            (CREATURE, 24687, VICTIM),
            (CREATURE, 24688, VICTIM),
            (CREATURE, 24690, CREATURE),
        ]
    );
}

#[test]
fn wyrmthalak_summons_once_below_51_percent_even_while_casting() {
    use crate::creatures::eventai::mobility::SummonDespawn;
    let mut f = fight(9568, 51, 4.0).rolling([1, 0]);
    f.threat = vec![unit(VICTIM), unit(HEALER)];
    f.pass(T0);
    assert!(f.reinforcements.is_empty());
    f.casting.borrow_mut().insert(CREATURE);
    f.casters[0].named = named::Named::for_entry(9568, 509, 1000, || 4.0);
    f.pass(T0 + 1);
    assert_eq!(f.reinforcements.len(), 2);
    for ((source, entry, at, target), (expected, point, attacker)) in f.reinforcements.iter().zip([
        (9216, (-39.35538, -513.4565, 88.472046, 4.679872), HEALER),
        (9268, (-49.87588, -511.89694, 88.19516, 4.613114), VICTIM),
    ]) {
        assert_eq!((*source, *entry, *target), (CREATURE, expected, attacker));
        assert_eq!((at.x, at.y, at.z, at.orientation), point);
        assert_eq!(
            (at.lifetime_ms, at.despawn),
            (10000, SummonDespawn::TimedOutOfCombat)
        );
    }
    actor(&mut f, 9568, 100, 4.0);
    f.pass(T0 + 2000);
    actor(&mut f, 9568, 20, 4.0);
    f.pass(T0 + 6000);
    assert_eq!(f.reinforcements.len(), 2);
    f.timers.borrow_mut().clear();
    f.threat.clear();
    f.pass(T0 + 6001);
    assert_eq!(f.reinforcements.len(), 4);
    assert!(f.reinforcements[2..].iter().all(|s| s.3 == VICTIM));
}

#[test]
fn wyrmthalak_resets_on_attempt_and_only_cleaves_the_victim() {
    let mut f = fight(9568, 100, 4.0);
    f.refused.borrow_mut().insert(23511);
    f.passes([T0, T0 + 2000]);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 2001, T0 + 6000, T0 + 12000, T0 + 13000, T0 + 20000]);
    assert_eq!(
        f.casts,
        [
            (CREATURE, 20691, VICTIM),
            (CREATURE, 23511, CREATURE),
            (CREATURE, 20686, CREATURE),
            (CREATURE, 20691, VICTIM),
            (CREATURE, 11130, CREATURE),
            (CREATURE, 20691, VICTIM),
        ]
    );
}

#[test]
fn core_hound_retries_serrated_bite_until_success_then_rolls_again() {
    let mut f = fight(11671, 100, 0.).rolling([0, 3000]);
    f.passes([T0, T0 + 3999]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(19771);
    f.pass(T0 + 4000);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 4100);
    assert_eq!(f.casts, [(CREATURE, 19771, VICTIM)]);
    assert_eq!(f.timers().ready_ms, [T0 + 11100]);
}

#[test]
fn jindo_retries_the_totem_until_allowed_then_rearms_it() {
    let mut f = fight(11380, 100, 4.0);
    f.refused.borrow_mut().insert(24262);
    f.passes([T0, T0 + 9999, T0 + 10000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.passes([T0 + 10500, T0 + 20499]);
    assert_eq!(f.casts, [(CREATURE, 24262, CREATURE)]);
    f.pass(T0 + 20500);
    assert_eq!(f.cast_spells(), [24262, 24262]);
}

#[test]
fn mind_blast_uses_the_highest_visible_player_in_range_and_retries() {
    let mut f = fight(15246, 100, 4.);
    let mut pet = unit(30);
    pet.is_character = false;
    let mut distant = unit(31);
    distant.in_spell_range = false;
    f.blind.insert(VICTIM);
    f.threat = vec![pet, distant, unit(VICTIM), unit(HEALER), unit(32)];
    f.refused.borrow_mut().insert(26048);
    f.passes([T0, T0 + 5000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 5001);
    assert_eq!(f.casts, [(CREATURE, 26048, HEALER)]);
    assert_eq!(f.timers().ready_ms[1], T0 + 14001);
}

#[test]
fn ayamiss_summons_one_larva_only_when_paralyze_starts() {
    let mut f = fight(15369, 100, 4.);
    f.refused.borrow_mut().insert(25725);
    f.passes([T0, T0 + 10000]);
    assert!(f.larvae.is_empty());
    f.refused.borrow_mut().clear();
    f.passes([T0 + 10001, T0 + 25000]);
    assert_eq!(f.larvae, [CREATURE]);
    f.pass(T0 + 25001);
    assert_eq!(f.larvae, [CREATURE, CREATURE]);
}

#[test]
fn romankhan_rechecks_nonplayers_and_only_casts_sanity_at_full_mana() {
    let mut f = fight(14862, 100, 4.);
    f.casters[0].named.as_mut().unwrap().max_mana = 100;
    f.threat[0].is_character = false;
    f.passes([T0, T0 + 8001]);
    assert_eq!(f.cast_spells(), [23772]);
    f.threat[0].is_character = true;
    f.casters[0].named.as_mut().unwrap().mana = 100;
    f.pass(T0 + 9001);
    assert_eq!(f.cast_spells(), [23772, 23773]);
    f.pass(T0 + 9002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 23774, HEALER)));
    f.casters[0].named.as_mut().unwrap().mana = 99;
    f.pass(T0 + 9100);
    f.casters[0].named.as_mut().unwrap().mana = 100;
    f.pass(T0 + 9200);
    assert_eq!(f.cast_spells(), [23772, 23773, 23774, 23773]);
}

#[test]
fn moam_checks_mana_every_update_outside_stone_form() {
    let mut f = fight(15340, 100, 4.);
    f.casters[0].named.as_mut().unwrap().mana = 24999;
    f.pass(T0);
    f.casters[0].named.as_mut().unwrap().mana = 25000;
    f.auras.insert((CREATURE, 25685));
    f.pass(T0 + 500);
    f.auras.clear();
    f.refused.borrow_mut().insert(25672);
    f.pass(T0 + 1000);
    assert!(f.casts.is_empty() && f.texts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 1500);
    assert_eq!(f.casts, [(CREATURE, 25672, VICTIM)]);
    assert_eq!(f.texts, [(CREATURE, 11473)]);
}

#[test]
fn moam_stone_pauses_attacks_and_restores_the_saved_victim_on_full_mana_or_timeout() {
    for (duration, mana) in [(10000, 30000), (90000, 29999)] {
        let mut f = fight(15340, 100, 4.);
        f.casters[0].named.as_mut().unwrap().max_mana = 30000;
        f.passes([T0, T0 + 89999]);
        assert_eq!(f.cast_spells(), [15550, 18941, 25754]);
        f.casts.clear();
        let start = T0 + 90000;
        f.pass(start);
        assert_eq!(
            f.casts,
            [(CREATURE, 25684, CREATURE), (CREATURE, 25685, CREATURE)]
        );
        assert_eq!(f.texts, [(CREATURE, 11474)]);
        f.auras.insert((CREATURE, 25685));
        f.casters[0].victim = HEALER;
        f.casters[0].named.as_mut().unwrap().mana = 29999;
        f.casts.clear();
        let end = start + duration;
        f.pass(end - 1);
        assert!(f.auras.contains(&(CREATURE, 25685)));
        assert_eq!(f.casters[0].victim, HEALER);
        f.casters[0].named.as_mut().unwrap().mana = mana;
        f.pass(end);
        assert!(f.casts.is_empty());
        assert!(f.auras.is_empty());
        assert_eq!(f.casters[0].victim, VICTIM);
        f.pass(end + 1);
        assert_eq!(f.casts, [(CREATURE, 25672, VICTIM)]);
        f.casters[0].named.as_mut().unwrap().mana = 0;
        f.pass(end + 5999);
        assert_eq!(f.casts.len(), 1);
        f.pass(end + 6000);
        assert_eq!(f.cast_spells(), [25672, 25754]);
        f.pass(end + 89999);
        f.casts.clear();
        f.pass(end + 90000);
        assert_eq!(f.cast_spells(), [25684, 25685]);
    }
}

#[test]
fn moam_retries_refused_energize_and_rearms_once_on_last_fiend_death() {
    let mut f = fight(15340, 100, 4.);
    f.refused.borrow_mut().insert(25685);
    f.passes([T0, T0 + 90000]);
    assert_eq!(f.cast_spells(), [25684, 15550, 18941, 25754]);
    assert!(f.texts.is_empty());
    f.refused.borrow_mut().clear();
    f.casts.clear();
    let start = T0 + 90500;
    f.pass(start);
    assert_eq!(f.cast_spells(), [25684, 25685]);
    let mut slots = f.timers().ready_ms;
    let death = start + 1250;
    use crate::creatures::ahnqiraj::leave_stone;
    assert_eq!(leave_stone(&mut slots, start, death), Some(VICTIM));
    assert_eq!(
        slots,
        [death + 90000, 0, death + 10500, death + 7500, death + 5500]
    );
    assert_eq!(leave_stone(&mut slots, death, death + 500), None);
}

#[test]
fn ossirian_rearms_strength_from_the_last_weakness_only() {
    let mut f = fight(15339, 100, 4.);
    f.pass(T0);
    assert_eq!(f.timers().ready_ms[1], u64::MAX);
    let mut timers = f.timers();
    for delay in [1000, 20000] {
        crate::creatures::ahnqiraj::weaken(&mut timers.ready_ms, T0 + delay);
    }
    assert_eq!(
        timers.ready_ms,
        [T0 + 30000, T0 + 65000, T0 + 25000, T0 + 20000]
    );
    f.timers.borrow_mut().insert(CREATURE, timers);
    f.pass(T0 + 64999);
    assert!(!f.cast_spells().contains(&25176));
    f.refused.borrow_mut().insert(25176);
    f.pass(T0 + 65000);
    assert!(!f.cast_spells().contains(&25176));
    f.refused.borrow_mut().clear();
    f.pass(T0 + 65001);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 25176, CREATURE)));
    assert_eq!(f.timers().ready_ms[1], u64::MAX);
}

#[test]
fn huhuran_emotes_on_transition_even_when_frenzy_fails() {
    let mut f = fight(15509, 100, 4.);
    f.pass(T0);
    actor(&mut f, 15509, 30, 4.);
    f.refused.borrow_mut().insert(26051);
    f.pass(T0 + 25000);
    assert_eq!(f.texts, [(CREATURE, 4428)]);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 25001, T0 + 25002]);
    assert_eq!(f.texts, [(CREATURE, 4428), (CREATURE, 7797)]);
}

#[test]
fn spawn_of_fankriss_enrages_once_without_speech() {
    let mut f = fight(15630, 100, 4.);
    f.passes([T0, T0 + 9999]);
    assert!(f.casts.is_empty());
    f.passes([T0 + 10000, T0 + 20000]);
    assert_eq!(f.casts, [(CREATURE, 26662, CREATURE)]);
    assert!(f.texts.is_empty());
}

#[test]
fn spire_charge_openers_switch_targets_on_different_conditions() {
    for (entry, spell, first_retry, delay) in
        [(9819, 15749, HEALER, 8000), (10430, 16636, VICTIM, 15000)]
    {
        let mut f = fight(entry, 100, 4.0);
        f.auras.insert((CREATURE, 15506));
        f.refused.borrow_mut().insert(spell);
        f.pass(T0);
        f.refused.borrow_mut().clear();
        f.pass(T0 + 1);
        assert_eq!(f.casts, [(CREATURE, spell, first_retry)]);
        f.threat = vec![unit(VICTIM), unit(HEALER)];
        f.pass(T0 + delay);
        f.rolls.borrow_mut().push_back(1);
        f.pass(T0 + delay + 1);
        assert_eq!(
            f.casts
                .iter()
                .filter(|c| c.1 == spell)
                .copied()
                .collect::<Vec<_>>(),
            [(CREATURE, spell, first_retry), (CREATURE, spell, HEALER)]
        );
    }
}

#[test]
fn veteran_checks_the_chosen_attackers_cast_before_rolling_for_bash() {
    let mut f = fight(9819, 100, 4.0);
    f.threat = vec![unit(VICTIM), unit(HEALER)];
    f.casting.borrow_mut().insert(HEALER);
    f.pass(T0);
    f.rolls.borrow_mut().extend([0, 1, 3, 1, 0]);
    f.passes([T0 + 2000, T0 + 2001]);
    assert_eq!(f.casts, [(CREATURE, 15749, VICTIM)]);
    f.pass(T0 + 2002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 11972, HEALER)));
    assert_eq!(f.timers().ready_ms[1], T0 + 12002);
}

#[test]
fn thermaplugg_retries_activation_and_keeps_phase_two_after_healing() {
    let mut f = fight(7800, 50, 4.0);
    f.passes([T0, T0 + 10000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(11511);
    f.pass(T0 + 10001);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 10002);
    assert_eq!(f.casts, [(CREATURE, 11511, CREATURE)]);
    assert_eq!(f.timers().ready_ms[1], T0 + 22002);
    actor(&mut f, 7800, 49, 4.0);
    f.pass(T0 + 16000);
    actor(&mut f, 7800, 90, 4.0);
    f.passes([T0 + 17000, T0 + 17001, T0 + 22002, T0 + 22003]);
    assert_eq!(f.cast_spells(), [11511, 11130, 11795]);
    assert_eq!(f.timers().ready_ms[..2], [T0 + 29001, T0 + 28003]);
}

#[test]
fn murkdeep_checks_sunder_stacks_without_delaying_net_and_retries_refused_casts() {
    let mut f = fight(10323, 100, 3.0).rolling([5, 20, 6000, 4000]);
    f.sunder_stacks = 5;
    f.passes([T0, T0 + 5]);
    assert_eq!(f.timers().ready_ms[0], T0 + 5);
    f.pass(T0 + 6);
    f.sunder_stacks = 4;
    f.pass(T0 + 20);
    assert!(f.casts.is_empty());
    f.pass(T0 + 21);
    assert_eq!(f.casts, [(CREATURE, 6533, VICTIM)]);
    assert_eq!(f.timers().ready_ms[1], T0 + 15021);
    f.pass(T0 + 5006);
    assert_eq!(f.cast_spells(), [6533]);
    f.refused.borrow_mut().insert(11971);
    f.pass(T0 + 5007);
    assert_eq!(f.cast_spells(), [6533]);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 5008);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 11971, VICTIM)));
    assert_eq!(f.timers().ready_ms[0], T0 + 14008);
}

#[test]
fn murkdeep_flees_before_attacking_once_below_fifteen_percent_per_fight() {
    let mut f = fight(10323, 15, 3.0);
    f.pass(T0);
    assert!(f.flees.is_empty());
    actor(&mut f, 10323, 14, 3.0);
    f.pass(T0 + 1);
    assert_eq!(f.flees, [CREATURE]);
    assert!(f.casts.is_empty());
    f.pass(T0 + 2);
    assert_eq!(f.cast_spells(), [11971, 6533]);
    actor(&mut f, 10323, 90, 3.0);
    f.pass(T0 + 3);
    actor(&mut f, 10323, 1, 3.0);
    f.pass(T0 + 4);
    assert_eq!(f.flees, [CREATURE]);
    f.timers.borrow_mut().clear();
    f.pass(T0 + 5);
    assert_eq!(f.flees, [CREATURE, CREATURE]);
}

#[test]
fn ysondre_counts_living_players_and_rolls_each_druid_target_independently() {
    let mut f = fight(14887, 75, 4.0);
    f.pass(T0);
    assert_eq!(f.texts, [(CREATURE, 10880)]);
    actor(&mut f, 14887, 24, 4.0);
    f.casting.borrow_mut().insert(CREATURE);
    f.threat.clear();
    f.pass(T0 + 1);
    assert_eq!(f.druids, [None; 3]);
    f.threat = (100..107).map(unit).collect();
    f.threat.extend([
        ListUnit {
            is_game_master: true,
            ..unit(201)
        },
        ListUnit {
            dead: true,
            ..unit(202)
        },
        ListUnit {
            is_character: false,
            ..unit(203)
        },
    ]);
    f.rolls.borrow_mut().extend([0, 6, 1, 1, 4]);
    f.pass(T0 + 2);
    assert_eq!(
        f.druids[3..],
        [Some(100), Some(106), Some(101), Some(101), Some(104)]
    );
    f.threat = (100..130).map(unit).collect();
    f.passes([T0 + 3, T0 + 4]);
    assert_eq!(f.druids.len(), 3 + 5 + 15);
    assert_eq!(f.texts[1..], [(CREATURE, 10881); 3]);
}

#[test]
fn taerar_retries_stun_then_pauses_combat_through_the_timeout_update() {
    let mut f = fight(14890, 74, 4.0);
    f.refused.borrow_mut().insert(24883);
    f.pass(T0);
    assert!(f.banishments.is_empty());
    assert_eq!(f.texts, [(CREATURE, 10886)]);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 1);
    assert!(f.cast_spells().ends_with(&[24883, 24841, 24842, 24843]));
    assert_eq!(f.texts[1..], [(CREATURE, 10887)]);
    f.pass(T0 + 119999);
    assert_eq!(f.banishments, [true]);
    f.pass(T0 + 120000);
    assert_eq!(f.banishments, [true, false]);
    assert_eq!(f.leash_extensions, 3);
    assert!(!f.cast_spells().contains(&24818));
    f.pass(T0 + 126999);
    assert!(!f.cast_spells().contains(&24818));
    f.pass(T0 + 127000);
    assert!(f.cast_spells().contains(&24818));
}

#[test]
fn noxxion_retries_refused_casts_and_freezes_both_spells_during_each_split() {
    let mut f = fight(13282, 100, 4.0);
    f.passes([T0, T0 + 7000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(21687);
    f.pass(T0 + 7001);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 7002, T0 + 16001, T0 + 16003, T0 + 19000]);
    assert_eq!(f.cast_spells(), [21687, 22916, 21687]);
    assert!(f.splits.is_empty());
    f.casting.borrow_mut().insert(CREATURE);
    f.pass(T0 + 19001);
    assert_eq!(f.splits, [(CREATURE, VICTIM)]);
    assert!(!f.list_caster_is_casting(CREATURE));
    assert_eq!(f.timers().next_pass_ms, T0 + 34001);
    assert_eq!(f.timers().ready_ms, [T0 + 40003, T0 + 43001, T0 + 74001]);
    f.passes([T0 + 34000, T0 + 40003]);
    assert_eq!(f.casts.len(), 3);
    f.pass(T0 + 40004);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 21687, VICTIM)));
    f.casters[0].victim = HEALER;
    f.pass(T0 + 74001);
    assert_eq!(f.splits.len(), 1);
    f.pass(T0 + 74002);
    assert_eq!(f.splits[1], (CREATURE, HEALER));
}

#[test]
fn celebras_interrupts_for_corrupt_forces_and_resets_even_a_refused_cast() {
    let mut f = fight(12225, 100, 4.0);
    f.passes([T0, T0 + 2000]);
    assert!(f.casts.is_empty());
    f.passes([T0 + 2001, T0 + 8001]);
    assert_eq!(
        f.casts,
        [(CREATURE, 12747, VICTIM), (CREATURE, 21807, HEALER)]
    );
    f.casting.borrow_mut().insert(CREATURE);
    f.refused.borrow_mut().insert(21968);
    f.pass(T0 + 30000);
    assert!(f.list_caster_is_casting(CREATURE));
    f.pass(T0 + 30001);
    assert!(!f.list_caster_is_casting(CREATURE));
    f.refused.borrow_mut().clear();
    f.pass(T0 + 50001);
    assert!(!f.cast_spells().contains(&21968));
    f.pass(T0 + 50002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 21968, CREATURE)));
}

#[test]
fn gargoyles_trigger_stoneskin_and_emote_only_after_a_successful_start() {
    for entry in [16168, 16446] {
        let mut f = fight(entry, 30, 4.0);
        f.pass(T0);
        actor(&mut f, entry, 29, 4.0);
        f.refused.borrow_mut().insert(28995);
        f.pass(T0 + 1);
        assert!(f.texts.is_empty());
        f.refused.borrow_mut().clear();
        f.cast_ms.insert(28995, 6000);
        f.pass(T0 + 2);
        f.casting.borrow_mut().clear();
        f.auras.insert((CREATURE, 28995));
        f.pass(T0 + 3);
        assert_eq!(f.casts, [(CREATURE, 28995, CREATURE); 2]);
        assert_eq!(f.texts, [(CREATURE, 10755)]);
        assert_eq!(
            *f.steps.borrow(),
            [
                Step::Gates(28995),
                Step::Gates(28995),
                Step::Start(28995),
                Step::Start(28995)
            ]
        );
    }
}

#[test]
fn acid_volley_skips_only_the_instance_copy_of_spawn_88095() {
    for (entry, spawn) in [(16168, 88094), (16168, 88095), (16446, 88856)] {
        let mut f = fight(entry, 100, 4.0).rolling([3700]);
        f.source_spawn = Some(lyracore_shared::guid::creature(entry, spawn));
        f.passes([T0, T0 + 6500]);
        assert!(f.casts.is_empty());
        f.refused.borrow_mut().insert(29325);
        f.pass(T0 + 6501);
        f.refused.borrow_mut().clear();
        f.passes([T0 + 6502, T0 + 14502]);
        assert_eq!(f.casts.len(), usize::from(spawn != 88095));
        f.pass(T0 + 14503);
        assert_eq!(
            f.casts,
            vec![(CREATURE, 29325, CREATURE); if spawn == 88095 { 0 } else { 2 }]
        );
    }
}

#[test]
fn acid_volley_countdown_wraps_when_it_expires_during_a_cast() {
    let mut f = fight(16446, 100, 4.0);
    f.pass(T0);
    f.casting.borrow_mut().insert(CREATURE);
    f.pass(T0 + 2801);
    f.casting.borrow_mut().clear();
    f.pass(T0 + 3000);
    assert!(f.casts.is_empty());
    assert_eq!(f.timers().ready_ms, [T0 + 2800 + (1_u64 << 32)]);
}

#[test]
fn demetria_retries_friendly_dispel_before_switching_to_the_victim_on_the_same_timer() {
    let mut f = fight(12339, 30, 4.0);
    f.auras.insert((CREATURE, 16592));
    f.near.push(ListUnit {
        controlled: true,
        ..friend(FRIEND)
    });
    f.refused.borrow_mut().insert(17201);
    f.pass(T0);
    assert!(f.casts.is_empty());
    assert_eq!(f.searched_radius.get(), 15);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 1);
    assert_eq!(f.casts, [(CREATURE, 17201, FRIEND)]);
    f.near.clear();
    f.pass(T0 + 6001);
    assert!(!f.cast_spells().contains(&19476));
    f.pass(T0 + 6002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 19476, VICTIM)));
}

#[test]
fn demetria_skips_top_threat_for_dominate_and_screams_once_below_thirty_percent() {
    let mut f = fight(12339, 30, 4.0);
    f.threat = vec![unit(VICTIM), unit(HEALER)];
    f.pass(T0);
    assert_eq!(f.cast_spells(), [16592, 19476]);
    f.auras.insert((CREATURE, 16592));
    f.pass(T0 + 3000);
    assert!(!f.cast_spells().contains(&17194));
    f.pass(T0 + 3001);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 17194, VICTIM)));
    f.pass(T0 + 6000);
    assert!(!f.cast_spells().contains(&14515));
    actor(&mut f, 12339, 29, 4.0);
    f.refused.borrow_mut().insert(13704);
    f.pass(T0 + 6001);
    assert!(f.casts.contains(&(CREATURE, 14515, HEALER)));
    assert!(!f.cast_spells().contains(&13704));
    f.refused.borrow_mut().clear();
    f.passes([T0 + 6002, T0 + 9001, T0 + 15001, T0 + 35000]);
    let spells = f.cast_spells();
    assert!(spells.contains(&17146) && spells.contains(&17165));
    assert_eq!(spells.iter().filter(|&&id| id == 13704).count(), 1);
}

#[test]
fn scarlet_troopers_use_the_imported_heal_on_a_friend_missing_over_eighty_percent() {
    // creature_spells 123520, slot 3 (17233). The trooper has no named rotation.
    assert!(named::Named::for_entry(12352, 100, 100, || 4.0).is_none());
    let mut f = Fight::of(Vec::new());
    let heal = SlotTarget::of(17, 0, 80);
    f.near.push(ListUnit {
        missing_health_pct: 80,
        ..friend(FRIEND)
    });
    assert_eq!(target_of(&f, heal), None);
    f.near[0].missing_health_pct = 81;
    assert_eq!(target_of(&f, heal), Some(FRIEND));
}

#[test]
fn jandice_interrupts_and_freezes_curse_and_split_while_invisible() {
    let mut f = fight(10503, 100, 4.0);
    f.passes([T0, T0 + 10000]);
    assert!(f.casts.is_empty());
    f.passes([T0 + 10001, T0 + 15000]);
    assert_eq!(f.casts, [(CREATURE, 16098, VICTIM)]);
    assert!(f.splits.is_empty());
    f.casting.borrow_mut().insert(CREATURE);
    f.pass(T0 + 15001);
    assert!(!f.list_caster_is_casting(CREATURE));
    assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -99)]);
    assert_eq!(f.splits, [(CREATURE, VICTIM)]);
    assert_eq!(f.timers().next_pass_ms, T0 + 18001);
    assert_eq!(f.timers().ready_ms, [T0 + 43001, T0 + 43001]);
    f.casters[0].victim = HEALER;
    f.pass(T0 + 43001);
    assert_eq!(f.splits.len(), 1);
    f.pass(T0 + 43002);
    assert_eq!(f.casts[1], (CREATURE, 16098, HEALER));
    assert_eq!(f.splits[1], (CREATURE, HEALER));
    assert_eq!(f.threat_changes[1], (CREATURE, HEALER, -99));
}

#[test]
fn a_jandice_illusion_retries_cleave_until_it_lands() {
    let mut f = fight(11439, 100, 4.0).rolling([6000, 10000]);
    f.passes([T0, T0 + 8000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(15584);
    f.pass(T0 + 8001);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 8002);
    assert_eq!(f.casts, [(CREATURE, 15584, VICTIM)]);
    assert_eq!(f.timers().ready_ms, [T0 + 23002]);
}

#[test]
fn tendris_invokes_before_entangle_and_waits_even_on_refusal() {
    let mut f = fight(11489, 100, 0.0);
    f.pass(T0);
    assert!(f.steps.borrow().is_empty());
    f.can_invoke = true;
    f.refused.borrow_mut().insert(22994);
    f.pass(T0 + 1);
    assert_eq!(
        *f.steps.borrow(),
        [Step::Invoke(VICTIM), Step::Gates(22994)]
    );
    f.refused.borrow_mut().clear();
    f.casters[0].victim = HEALER;
    f.pass(T0 + 10001);
    assert_eq!(f.cast_spells(), [5568, 22916, 22924]);
    f.steps.borrow_mut().clear();
    f.pass(T0 + 10002);
    assert_eq!(
        *f.steps.borrow(),
        [Step::Invoke(HEALER), Step::Gates(22994), Step::Start(22994)]
    );
    assert_eq!(f.casts.last(), Some(&(CREATURE, 22994, HEALER)));
}

#[test]
fn tendris_pauses_while_casting_and_reapplies_missing_enrage_below_thirty() {
    let mut f = fight(11489, 30, 0.0);
    f.can_invoke = true;
    f.pass(T0);
    assert_eq!(f.cast_spells(), [22994]);
    actor(&mut f, 11489, 29, 0.0);
    f.casting.borrow_mut().insert(CREATURE);
    f.pass(T0 + 11000);
    assert_eq!(f.cast_spells(), [22994]);
    f.casting.borrow_mut().clear();
    f.pass(T0 + 11001);
    f.auras.insert((CREATURE, 8269));
    f.pass(T0 + 13000);
    assert_eq!(f.cast_spells(), [22994, 8269]);
    f.auras.clear();
    f.pass(T0 + 13001);
    assert_eq!(f.cast_spells(), [22994, 8269, 22916, 8269]);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 8269, CREATURE)));
    assert_eq!(f.timers().ready_ms[4], T0 + 21000);
}

#[test]
fn emperors_retry_until_a_bug_is_available_then_restart_the_countdown() {
    for (entry, spell, delay) in [(15275, 802, 10000), (15276, 804, 7000)] {
        let mut f = fight(entry, 100, 4.0);
        f.casting.borrow_mut().insert(CREATURE);
        f.passes([T0, T0 + delay]);
        assert!(f.bug_attempts.is_empty());
        f.pass(T0 + delay + 1);
        assert_eq!(f.bug_attempts, [spell]);
        f.near.push(unit(FRIEND));
        f.passes([T0 + delay + 2, T0 + 2 * delay + 2]);
        assert_eq!(f.bug_attempts, [spell, spell]);
        f.pass(T0 + 2 * delay + 3);
        assert_eq!(f.bug_attempts, [spell, spell, spell]);
        assert!(f.casts.is_empty());
    }
}

#[test]
fn flesh_hunter_retries_ticks_on_the_saved_top_threat_target_and_spits_once() {
    let mut f = fight(15335, 100, 4.0);
    f.passes([T0, T0 + 3000]);
    assert!(f.casts.is_empty());
    f.pass(T0 + 3001);
    assert_eq!(
        f.casts,
        [(CREATURE, 25424, HEALER), (CREATURE, 25371, HEALER)]
    );
    f.auras.insert((HEALER, 25371));
    f.threat = vec![unit(VICTIM)];
    f.pass(T0 + 4001);
    assert!(f.threat_changes.is_empty());
    f.refused.borrow_mut().insert(25373);
    f.pass(T0 + 4002);
    assert!(f.threat_changes.is_empty());
    f.refused.borrow_mut().clear();
    f.passes([T0 + 4003, T0 + 5003, T0 + 5004]);
    assert_eq!(f.threat_changes, [(CREATURE, HEALER, -100); 2]);
    assert_eq!(f.consume_ticks, [(CREATURE, HEALER); 2]);
    f.auras.clear();
    f.refused.borrow_mut().insert(25383);
    f.pass(T0 + 5005);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 5006, T0 + 5007]);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 25383, HEALER)));
    assert_eq!(f.cast_spells(), [25424, 25371, 25373, 3391, 25373, 25383]);
}

#[test]
fn gladiator_retries_vengeance_before_attacks_and_enrages_once_without_speech() {
    let mut f = fight(15324, 100, 4.0);
    f.passes([T0, T0 + 4000]);
    assert!(f.casts.is_empty());
    f.timers.borrow_mut().get_mut(&CREATURE).unwrap().ready_ms[2] = 1;
    f.refused.borrow_mut().insert(25164);
    f.pass(T0 + 4001);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 4002, T0 + 9000, T0 + 9001]);
    assert_eq!(f.cast_spells(), [5568, 25164, 5568, 10966]);
    assert_eq!(f.casts[1], (CREATURE, 25164, CREATURE));
    assert!(f.texts.is_empty());
}

#[test]
fn obsidion_retries_ground_smash_without_delaying_knock_away() {
    let mut f = fight(8400, 100, 4.0);
    f.passes([T0, T0 + 8000]);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().insert(12734);
    f.pass(T0 + 8001);
    assert!(f.casts.is_empty());
    f.refused.borrow_mut().clear();
    f.passes([T0 + 8002, T0 + 12000]);
    assert_eq!(f.casts, [(CREATURE, 12734, VICTIM)]);
    f.passes([T0 + 12001, T0 + 16002]);
    assert_eq!(f.cast_spells(), [12734, 10101]);
    f.pass(T0 + 16003);
    assert_eq!(f.cast_spells(), [12734, 10101, 12734]);
}

#[test]
fn angerforge_retries_refused_sunder_and_alarms_on_the_same_update() {
    let mut f = fight(9033, 30, 4.0).rolling([5000, 10000]);
    f.passes([T0, T0 + 10000]);
    assert!(f.steps.borrow().is_empty());
    assert!(f.texts.is_empty());
    actor(&mut f, 9033, 29, 4.0);
    f.refused.borrow_mut().insert(15572);
    f.pass(T0 + 10001);
    assert_eq!(*f.steps.borrow(), [Step::Gates(15572)]);
    assert_eq!(f.texts, [(CREATURE, 5286)]);
    assert_eq!(f.alarms, [CREATURE]);
    f.refused.borrow_mut().clear();
    f.passes([T0 + 10002, T0 + 25002]);
    assert_eq!(f.casts, [(CREATURE, 15572, VICTIM)]);
    f.pass(T0 + 25003);
    assert_eq!(f.cast_spells(), [15572, 15572]);
    assert_eq!(f.alarms, [CREATURE]);
}

#[test]
fn angerforge_alarm_pauses_at_thirty_percent_and_waits_past_equality() {
    let mut f = fight(9033, 29, 4.0);
    f.passes([T0, T0 + 60000]);
    assert_eq!(f.alarms, [CREATURE]);
    actor(&mut f, 9033, 30, 4.0);
    f.pass(T0 + 300000);
    actor(&mut f, 9033, 29, 4.0);
    f.pass(T0 + 420000);
    assert_eq!(f.alarms, [CREATURE]);
    f.pass(T0 + 420001);
    assert_eq!(f.alarms, [CREATURE, CREATURE]);
    assert_eq!(f.texts, [(CREATURE, 5286); 2]);
}

#[test]
fn sartura_royal_guard_knocks_back_outside_whirlwind_and_switches_targets_inside_it() {
    let mut f = fight(15984, 100, 4.0);
    f.passes([T0, T0 + 5000]);
    assert!(f.random_threats.is_empty());
    f.pass(T0 + 5001);
    assert_eq!(f.random_threats, [CREATURE]);
    f.pass(T0 + 6001);
    assert_eq!(f.casts, [(CREATURE, 19813, VICTIM)]);
    f.pass(T0 + 8001);
    assert_eq!(f.cast_spells(), [19813, 26038]);
    assert_eq!(f.random_threats.len(), 2);
    // Knockback is due from T0 + 14001 but waits for the spin to end.
    f.passes([T0 + 9002, T0 + 14002]);
    assert_eq!(f.random_threats.len(), 4);
    assert_eq!(f.cast_spells(), [19813, 26038]);
    f.pass(T0 + 16001);
    assert_eq!(f.random_threats.len(), 5);
    f.pass(T0 + 16002);
    assert_eq!(f.cast_spells(), [19813, 26038, 19813]);
    assert_eq!(f.timers().ready_ms[..2], [T0 + 18001, 0]);
}

#[test]
fn crimson_guardsman_flees_once_below_fifteen_percent_before_casting() {
    let mut f = fight(10418, 90, 3.0);
    f.pass(T0);
    actor(&mut f, 10418, 14, 3.0);
    f.pass(T0 + 1);
    assert_eq!(f.flees, [CREATURE]);
    assert!(f.casts.is_empty());
    f.passes([T0 + 2000, T0 + 5000, T0 + 7000]);
    assert_eq!(f.flees, [CREATURE]);
    assert_eq!(f.cast_spells(), [15749, 11972, 6713]);
}

#[test]
fn ramstein_knockout_drops_the_victims_threat_only_when_it_starts() {
    let mut f = fight(10439, 100, 4.0);
    f.pass(T0);
    f.refused.borrow_mut().insert(17307);
    f.pass(T0 + 12000);
    assert!(f.threat_changes.is_empty());
    f.refused.borrow_mut().clear();
    f.pass(T0 + 12001);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 17307, VICTIM)));
    assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -100)]);
}

#[test]
fn barthilas_casts_furious_anger_every_four_seconds_for_twenty_six_attempts() {
    let mut f = fight(10435, 100, 4.0);
    f.pass(T0);
    f.pass(T0 + 5000);
    assert!(!f.cast_spells().contains(&16791));
    let mut now = T0 + 5001;
    for _ in 0..30 {
        f.pass(now);
        now += 4001;
    }
    let angers: Vec<_> = f.casts.iter().filter(|c| c.1 == 16791).collect();
    assert_eq!(angers.len(), 26);
    assert!(angers
        .iter()
        .all(|&&cast| cast == (CREATURE, 16791, CREATURE)));
}

#[test]
fn nerubenkan_webs_restore_the_victims_threat_and_scarabs_attack_a_random_attacker() {
    let mut f = fight(10437, 100, 4.0).rolling([0, 1, 2]);
    f.victim_threat = 500;
    f.pass(T0);
    f.pass(T0 + 3001);
    assert_eq!(f.scarabs, [(CREATURE, 10577, 8, HEALER)]);
    f.pass(T0 + 7001);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 4962, VICTIM)));
    assert_eq!(f.threat_changes, [(CREATURE, VICTIM, -100)]);
    f.auras.insert((VICTIM, 4962));
    f.pass(T0 + 7002);
    assert!(f.restored_threat.is_empty());
    f.auras.clear();
    f.pass(T0 + 7003);
    assert_eq!(f.restored_threat, [(CREATURE, VICTIM, 500)]);
    f.pass(T0 + 7004);
    assert_eq!(f.restored_threat.len(), 1);
    f.pass(T0 + 9002);
    assert_eq!(f.scarabs[1], (CREATURE, 10876, 1, HEALER));
}

#[test]
fn emberstrife_emotes_frenzy_on_success_and_weakness_once_below_eleven_percent() {
    let mut f = fight(10321, 70, 4.0);
    f.refused.borrow_mut().extend([19983, 9573]);
    f.passes([T0, T0 + 5000]);
    assert!(f.casts.is_empty());
    actor(&mut f, 10321, 59, 4.0);
    f.refused.borrow_mut().insert(8269);
    f.pass(T0 + 5001);
    assert!(f.texts.is_empty());
    f.refused.borrow_mut().remove(&8269);
    f.pass(T0 + 5002);
    assert_eq!(f.casts, [(CREATURE, 8269, CREATURE)]);
    assert_eq!(f.texts, [(CREATURE, 7797)]);
    f.pass(T0 + 125_502);
    assert_eq!(f.cast_spells(), [8269]);
    f.pass(T0 + 125_503);
    assert_eq!(f.cast_spells(), [8269, 8269]);
    actor(&mut f, 10321, 10, 4.0);
    f.passes([T0 + 125_504, T0 + 125_505]);
    assert_eq!(
        f.texts,
        [(CREATURE, 7797), (CREATURE, 7797), (CREATURE, 11476)]
    );
}

#[test]
fn emberstrife_frenzy_waits_while_above_sixty_percent() {
    let mut f = fight(10321, 61, 4.0);
    f.refused.borrow_mut().extend([19983, 9573]);
    f.passes([T0, T0 + 60_000, T0 + 120_000]);
    assert!(f.casts.is_empty());
    assert!(f.texts.is_empty());
}

#[test]
fn high_priestess_heals_the_emperor_only_while_he_is_hurt() {
    for entry in [8929, 10076] {
        let mut f = fight(entry, 100, 4.0);
        f.pass(T0);
        f.pass(T0 + 12000);
        assert_eq!(f.cast_spells(), [15654, 10934]);
        // The heal timer expires here, but the emperor is whole, so it only restarts.
        f.pass(T0 + 12001);
        assert_eq!(f.cast_spells(), [15654, 10934]);
        f.hurt.insert(FRIEND);
        f.pass(T0 + 22001);
        assert!(!f.cast_spells().contains(&15586));
        f.pass(T0 + 22002);
        assert_eq!(f.casts.last(), Some(&(CREATURE, 15586, FRIEND)));
        assert_eq!(f.cast_spells(), [15654, 10934, 15587, 10934, 15586]);
    }
}

#[test]
fn gordok_brute_trades_bruising_blow_for_backhand_once_it_enrages_below_thirty_percent() {
    let mut f = fight(11441, 50, 4.0);
    f.pass(T0);
    assert_eq!(f.cast_spells(), [18072]);
    f.pass(T0 + 5001);
    assert_eq!(f.cast_spells(), [18072]);
    f.casting.borrow_mut().insert(VICTIM);
    f.pass(T0 + 6001);
    assert_eq!(f.cast_spells(), [18072, 22572, 15615, 18072]);
    f.casting.borrow_mut().clear();
    actor(&mut f, 11441, 29, 4.0);
    f.pass(T0 + 6002);
    assert_eq!(f.brute_enrages, [CREATURE]);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 15716, CREATURE)));
    f.passes([T0 + 9002, T0 + 20_000]);
    assert_eq!(f.brute_enrages.len(), 1);
    let spells = f.cast_spells();
    assert!(spells[5..].contains(&6253));
    assert!(!spells[5..].contains(&22572));
    assert_eq!(spells.iter().filter(|&&s| s == 15716).count(), 1);
}

#[test]
fn sartura_switches_threat_for_fifteen_seconds_only_after_whirlwind_starts() {
    let mut f = fight(15516, 100, 4.0);
    f.passes([T0, T0 + 5001, T0 + 8000]);
    assert_eq!(f.random_threats, [CREATURE]);
    f.refused.borrow_mut().insert(26083);
    f.pass(T0 + 8001);
    assert_eq!(f.random_threats, [CREATURE]);
    f.refused.borrow_mut().clear();
    let start = T0 + 8002;
    f.passes([start, start + 1000]);
    assert_eq!(f.cast_spells(), [26083]);
    assert_eq!(f.random_threats.len(), 2);
    f.passes([start + 1001, start + 14000, start + 15000]);
    assert_eq!(f.random_threats.len(), 4);
    assert_eq!(f.timers().ready_ms[..2], [start + 20000, 0]);
    f.passes([start + 20000, start + 20001]);
    assert_eq!(f.cast_spells(), [26083, 26083]);
}

#[test]
fn alzzin_summons_once_below_45_percent_and_pauses_inactive_form_timers() {
    let mut f = fight(11492, 45, 4.0);
    f.pass(T0);
    assert!(f.splits.is_empty());
    actor(&mut f, 11492, 44, 4.0);
    f.passes([T0 + 2001, T0 + 12000]);
    assert_eq!(f.splits, [(CREATURE, VICTIM)]);
    assert!(f.cast_spells().contains(&22662));
    assert!(!f.cast_spells().contains(&22660));
    assert_eq!(f.timers().ready_ms[2], 3000);
    f.pass(T0 + 12001);
    assert!(f.cast_spells().contains(&22660));
    assert_eq!(f.timers().ready_ms[2], 2999);
    let paused = f.timers().ready_ms[0];
    f.pass(T0 + 15001);
    assert!(f.cast_spells().contains(&22689));
    assert_eq!(f.timers().ready_ms[0], paused);
    assert_eq!(f.splits.len(), 1);
}

#[test]
fn thurloga_replaces_dead_earthbind_totems_and_shamans_refresh_missing_shields() {
    let mut f = fight(13236, 100, 4.0);
    f.near.push(ListUnit {
        entry: 2630,
        ..friend(FRIEND)
    });
    f.passes([T0, T0 + 1]);
    assert!(f.casts.is_empty());
    assert_eq!(f.searched_radius.get(), 20);
    f.near[0].dead = true;
    f.pass(T0 + 2);
    assert_eq!(f.casts, [(CREATURE, 15786, CREATURE)]);
    f.pass(T0 + 14002);
    assert_eq!(f.cast_spells().iter().filter(|&&id| id == 15786).count(), 1);
    f.pass(T0 + 14003);
    assert_eq!(f.cast_spells().last(), Some(&15786));

    let mut f = fight(13284, 100, 4.0);
    f.auras.insert((CREATURE, 12550));
    f.passes([T0, T0 + 1]);
    assert!(f.casts.is_empty());
    f.auras.clear();
    f.pass(T0 + 2);
    assert_eq!(f.casts, [(CREATURE, 12550, CREATURE)]);
    f.pass(T0 + 9002);
    assert_eq!(f.cast_spells(), [12550, 21401]);
    f.pass(T0 + 9003);
    assert_eq!(f.cast_spells(), [12550, 21401, 12550]);
}

#[test]
fn va_jashni_heals_the_first_friend_sharing_the_victim_missing_over_one_hp() {
    let mut f = fight(16055, 100, 5.0);
    let units = vec![
        ListUnit {
            fights_victim: false,
            ..friend(1)
        },
        ListUnit {
            selectable: false,
            ..friend(2)
        },
        friend(3),
        friend(4),
        friend(5),
    ];
    assert_eq!(
        named::arena::heal_target(units, |guid| match guid {
            3 => 1,
            4 => 2,
            _ => 100,
        }),
        Some(4)
    );
    f.passes([T0, T0 + 30001]);
    assert!(f.casts.is_empty());
    assert_eq!(f.searched_radius.get(), 40);
}

#[test]
fn dagran_checks_a_second_player_but_hits_the_victim_and_resets_failed_avatar() {
    let mut f = fight(9019, 100, 5.0);
    f.threat = vec![unit(VICTIM), friend(FRIEND)];
    f.passes([T0, T0 + 5001]);
    assert!(f.casts.is_empty());
    f.threat.push(unit(HEALER));
    f.refused.borrow_mut().insert(17492);
    f.pass(T0 + 5002);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 5003);
    assert_eq!(f.casts, [(CREATURE, 17492, VICTIM)]);
    assert_eq!(f.timers().ready_ms[0], T0 + 15003);
    f.threat.truncate(1);
    f.refused.borrow_mut().insert(15636);
    f.pass(T0 + 18001);
    f.refused.borrow_mut().clear();
    f.pass(T0 + 36001);
    assert_eq!(f.casts.len(), 1);
    f.pass(T0 + 36002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 15636, CREATURE)));
}

#[test]
fn hunter_killer_retries_charge_until_a_player_enters_the_band() {
    let mut f = fight(15620, 100, 4.0);
    f.threat = vec![
        friend(FRIEND),
        ListUnit {
            distance_yd: 30.0,
            ..unit(VICTIM)
        },
    ];
    f.pass(T0);
    let due = f.timers().ready_ms[1];
    f.pass(due);
    assert_eq!(f.timers().ready_ms[1], due);
    f.threat.extend([unit(HEALER), unit(VICTIM)]);
    f.pass(due + 1);
    assert!(f.casts.contains(&(CREATURE, 25821, HEALER)));
    assert!((30000..=35000).contains(&(f.timers().ready_ms[1] - due - 1)));
}

fn field_duty_healer(entry: u32, spell: u32) {
    let mut f = fight(entry, 100, 3.0);
    f.near = vec![
        friend(CREATURE),
        ListUnit {
            distance_yd: 55.0,
            ..friend(FRIEND)
        },
    ];
    f.missing_health.insert(CREATURE, 1);
    f.passes([T0, T0 + 12000]);
    assert!(f.casts.is_empty());
    f.missing_health.insert(FRIEND, 2);
    f.pass(T0 + 12001);
    assert_eq!(f.casts, [(CREATURE, spell, FRIEND)]);
    assert_eq!(f.timers().ready_ms[0], T0 + 24001);
}

#[test]
fn merok_heals_an_injured_ally_fighting_the_same_victim() {
    field_duty_healer(15613, 15982);
}

#[test]
fn shai_retries_flash_heal_when_the_first_search_is_empty() {
    field_duty_healer(15615, 17138);
}

#[test]
fn twilight_corrupter_retries_pet_rolls_restores_threat_and_swallows_the_first_dead_player() {
    let mut f = fight(15625, 100, 4.0);
    f.victim_threat = 701;
    f.threat = vec![
        ListUnit {
            is_character: false,
            ..unit(VICTIM)
        },
        unit(HEALER),
    ];
    f.passes([T0, T0 + 10000, T0 + 10001]);
    assert_eq!(f.texts, [(CREATURE, 11269)]);
    assert_eq!(f.cast_spells(), [25805]);
    f.threat.remove(0);
    f.pass(T0 + 10002);
    assert_eq!(f.casts.last(), Some(&(CREATURE, 25806, HEALER)));
    f.auras.insert((HEALER, 25806));
    f.pass(T0 + 10003);
    assert!(f.restored_threat.is_empty());
    f.auras.clear();
    f.pass(T0 + 10004);
    assert_eq!(f.threat_changes, [(CREATURE, HEALER, -100)]);
    assert_eq!(f.restored_threat, [(CREATURE, HEALER, 701)]);
    f.timers.borrow_mut().get_mut(&CREATURE).unwrap().ready_ms[5] = HEALER;
    f.pass(T0 + 11000);
    assert_eq!(f.casts.len(), 2);
    f.passes([T0 + 11001, T0 + 13000]);
    assert_eq!(f.casts[2..], [(CREATURE, 21307, CREATURE); 40]);
}
