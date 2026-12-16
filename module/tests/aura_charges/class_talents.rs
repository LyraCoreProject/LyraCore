use super::*;
use lyracore_shared::spell::taxonomy::{
    A_PERIODIC_HEAL, E_CAST_FRIEND_OR_FOE, E_ENERGIZE, P_POWER_TYPE, P_SPELL_ID,
};

const CRITICAL: u32 = 2;

// The proc pass runs on the next update. Keep melee retaliation out of that update.
fn passive_target(s: &mut Standalone) -> u64 {
    let wolf = stage(s);
    s.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {wolf}"
    ));
    s.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &wolf),
            ("engagement_id", &1),
            ("react_state", &0),
        ],
    );
    wolf
}

fn carrier(s: &Standalone, id: u32, family: u8, flags: u32, kind: u8, points: i32, child: u32) {
    aura_spell(
        s,
        Charged {
            spell_id: id,
            school_mask: HOLY,
            target: T_SELF,
            proc_flags: flags,
            charges: 0,
        },
        &[(kind, points, 0, P_NONE)],
    );
    set_spell(s, id, &format!("family_name = {family}"));
    s.assert_sql(&format!(
        "UPDATE game_spell_effect SET trigger_spell = {child} WHERE spell_id = {id}"
    ));
}

fn gate(s: &Standalone, first: u32, family: u8, mask: u64, result: u32) {
    s.insert_row(
        "game_spell_proc_event",
        &[
            ("spell_id", &first),
            ("family_name", &family),
            ("family_flags", &mask),
            ("proc_ex", &result),
        ],
    );
}

fn melee_special(s: &Standalone, flags: u32) {
    effect_spell(
        s, COSTLY_BOLT, (E_DAMAGE, T_TARGET_ENEMY, 0, P_NONE),
        &format!("damage_class = 2, school_mask = 1, attributes = {ATTR_NO_ACTIVE_DEFENSE}, cast_flags = {flags}"),
    );
}

fn refund(s: &Standalone, child: u32) {
    effect_spell(
        s,
        child,
        (E_ENERGIZE, T_SELF, 0, P_POWER_TYPE),
        "school_mask = 2",
    );
}

fn remove(s: &Standalone, guid: u64, id: u32) {
    s.assert_call(
        "debug_shed_spell_auras",
        &[&guid.to_string(), &id.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn illumination_refunds_the_original_cost_for_every_rank_and_holy_shock_heal() {
    let mut s = Standalone::start("illumination-ranks");
    stage(&mut s);
    use_mana(&s);
    certain_spell_crit(&s);
    cast(&s, CERTAIN_SPELL_CRIT, PLAYER);
    refund(&s, 20272);
    gate(&s, 20210, 10, 0xc020_0000, CRITICAL);
    effect_spell(
        &s,
        635,
        (E_HEAL, T_SELF, 0, P_NONE),
        "family_name = 10, family_flags = 2147483648, damage_class = 1, cost = 35",
    );
    for id in [20210, 20212, 20213, 20214, 20215] {
        // Fix the chance at 100% to test what happens after the talent wins its roll.
        carrier(&s, id, 10, 0x4400, A_PROC_TRIGGER, 0, 18350);
        cast(&s, id, PLAYER);
        set_spell(&s, 635, &format!("cast_flags = {CAST_FLAG_CANNOT_CRIT}"));
        cast(&s, 635, PLAYER);
        assert_eq!(power(&s), MANA - 35, "ordinary heal with {id}");
        set_spell(&s, 635, "cast_flags = 0");
        cast(&s, 635, PLAYER);
        assert_eq!(power(&s), MANA - 35, "critical heal with {id}");
        s.assert_call("debug_set_power", &["1", "1000"]);
        if id != 20215 {
            remove(&s, PLAYER, id);
        }
    }
    for (parent, child, cost) in [
        (20473, 25914, 225),
        (20929, 25913, 275),
        (20930, 25903, 325),
    ] {
        effect_spell(
            &s,
            parent,
            (E_CAST_FRIEND_OR_FOE, T_TARGET_ANY, 25912, P_SPELL_ID),
            &format!(
                "is_negative = false, family_name = 10, family_flags = 2097152, cost = {cost}"
            ),
        );
        s.assert_sql(&format!(
            "UPDATE game_spell_effect SET trigger_spell = {child} WHERE spell_id = {parent}"
        ));
        effect_spell(
            &s,
            child,
            (E_HEAL, T_TARGET_ALLY, 0, P_NONE),
            "is_negative = false, family_name = 10, family_flags = 2097152, damage_class = 1",
        );
        cast(&s, parent, PLAYER);
        assert_eq!(power(&s), MANA, "Holy Shock {parent}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn shadowguard_retaliates_with_the_damage_spell_of_each_rank() {
    let mut s = Standalone::start("shadowguard-ranks");
    let wolf = passive_target(&mut s);
    bolt(
        &s,
        FIRE_BOLT,
        FIRE,
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
    );
    s.insert_row(
        "game_spell_proc_event",
        &[("spell_id", &18137), ("proc_ex", &0x403), ("icd_ms", &3500)],
    );
    let mut previous = 0;
    for (rank, (id, child, damage)) in [
        (18137, 28377, 20),
        (19308, 28378, 35),
        (19309, 28379, 51),
        (19310, 28380, 70),
        (19311, 28381, 90),
        (19312, 28382, 116),
    ]
    .into_iter()
    .enumerate()
    {
        s.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &id),
                ("prev_spell", &previous),
                ("first_spell", &18137),
                ("rank", &(rank + 1)),
                ("req_spell", &0),
            ],
        );
        previous = id;
        carrier(&s, id, 6, 0x222a8, A_PROC_TRIGGER, damage, 28376);
        set_spell(&s, id, "proc_charges = 3");
        bolt(
            &s,
            child,
            0x20,
            CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
        );
        s.assert_sql(&format!(
            "UPDATE game_spell_effect SET base_points = {damage} WHERE spell_id = {child}"
        ));
        cast(&s, id, PLAYER);
        let before = health(&s, wolf);
        cast_by(&s, wolf, FIRE_BOLT, PLAYER);
        settle_victim_procs(&s);
        assert_eq!(before - health(&s, wolf), damage as u32, "Shadowguard {id}");
        assert_eq!(charges(&s, PLAYER, id), Some(2));
        if matches!(id, 18137 | 19312) {
            cast_by(&s, wolf, FIRE_BOLT, PLAYER);
            settle_victim_procs(&s);
            assert_eq!(charges(&s, PLAYER, id), Some(2));
            // The second cast and its proc pass advanced 850 ms. Finish the 3500 ms cooldown.
            s.assert_call("debug_advance_roll_batch", &["53"]);
            cast_by(&s, wolf, FIRE_BOLT, PLAYER);
            settle_victim_procs(&s);
            assert_eq!(charges(&s, PLAYER, id), Some(1));
            assert_eq!(before - health(&s, wolf), 2 * damage as u32);
        }
        remove(&s, PLAYER, id);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn blessed_recovery_heals_its_holder_over_three_ticks_at_the_talent_rank() {
    let mut s = Standalone::start("blessed-recovery-ranks");
    let wolf = passive_target(&mut s);
    gate(&s, 27811, 0, 0, CRITICAL);
    aura_spell(
        &s,
        Charged {
            spell_id: CERTAIN_SPELL_CRIT,
            school_mask: PHYSICAL,
            target: T_SELF,
            proc_flags: 0,
            charges: 0,
        },
        &[(A_MOD_COMBAT, 10000, i32::from(COMBAT_CRIT), P_COMBAT_FIELD)],
    );
    cast(&s, CERTAIN_SPELL_CRIT, PLAYER);
    melee_special(&s, CAST_FLAG_ALWAYS_HIT);
    // ALWAYS_HIT guarantees contact, not the critical outcome required by the proc.
    // Hold the melee spell roll inside the crit band for all three ranks.
    s.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &PLAYER),
            ("target_guid", &wolf),
            ("draw", &5050u32),
        ],
    );
    s.assert_sql(&format!(
        "UPDATE game_spell_effect SET base_points = 600 WHERE spell_id = {COSTLY_BOLT}"
    ));
    for (id, child, pct) in [(27811, 27813, 8), (27815, 27817, 16), (27816, 27818, 25)] {
        carrier(&s, id, 6, 0x2a8, A_PROC_TRIGGER, pct, 18350);
        aura_spell(
            &s,
            Charged {
                spell_id: child,
                school_mask: HOLY,
                target: T_SELF,
                proc_flags: 0,
                charges: 0,
            },
            &[(A_PERIODIC_HEAL, 1, 0, P_NONE)],
        );
        set_spell(&s, child, "duration_ms = 6000");
        s.assert_sql(&format!(
            "UPDATE game_spell_effect SET period_ms = 2000 WHERE spell_id = {child}"
        ));
        cast_by(&s, wolf, id, wolf);
        let before = health(&s, wolf);
        cast(&s, COSTLY_BOLT, wolf);
        let injured = health(&s, wolf);
        assert!(before - injured > 600, "rank {id} requires a critical hit");
        let tick = (before - injured) * pct as u32 / 300;
        assert!(tick > 0);
        settle_victim_procs(&s);
        assert_eq!(
            s.query_rows(&format!(
                "SELECT amount FROM game_aura WHERE target_guid = {wolf} AND spell_id = {child}"
            ))[0]["amount"],
            tick.to_string()
        );
        for n in 1..=3 {
            s.assert_call("debug_advance_roll_batch", &["40"]);
            assert_eq!(health(&s, wolf), injured + n * tick, "rank {id} tick {n}");
        }
        remove(&s, wolf, id);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn blade_flurry_copies_the_hit_once_to_another_enemy() {
    let mut s = Standalone::start("blade-flurry-dummy");
    let first = stage(&mut s);
    let second = spawn_wolf(&s);
    carrier(&s, 13877, 8, 0x14, A_FLAG, 0, 22482);
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT;
    bolt(&s, 22482, PHYSICAL, flags);
    melee_special(&s, flags);
    cast(&s, 13877, PLAYER);
    cast(&s, COSTLY_BOLT, first);
    assert!(health(&s, first) < WOLF_HEALTH);
    assert_eq!(health(&s, first), health(&s, second));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn master_of_elements_refunds_the_ranked_fraction_only_on_a_critical_hit() {
    let mut s = Standalone::start("master-of-elements");
    let wolf = passive_target(&mut s);
    use_mana(&s);
    certain_spell_crit(&s);
    cast(&s, CERTAIN_SPELL_CRIT, PLAYER);
    refund(&s, 29077);
    gate(&s, 29074, 0, 0, CRITICAL);
    bolt(&s, FIRE_BOLT, FIRE, CAST_FLAG_ALWAYS_HIT);
    set_spell(&s, FIRE_BOLT, "cost = 100");
    for (id, pct) in [(29074, 10), (29075, 20), (29076, 30)] {
        carrier(&s, id, 3, DEAL_HARMFUL_SPELL, A_FLAG, pct, 0);
        cast(&s, id, PLAYER);
        let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
        set_spell(
            &s,
            FIRE_BOLT,
            &format!("cast_flags = {}", flags | CAST_FLAG_CANNOT_CRIT),
        );
        let before = power(&s);
        cast(&s, FIRE_BOLT, wolf);
        assert_eq!(power(&s), before - 100);
        set_spell(&s, FIRE_BOLT, &format!("cast_flags = {flags}"));
        let before = power(&s);
        cast(&s, FIRE_BOLT, wolf);
        assert_eq!(power(&s), before - 100 + pct as u32);
        remove(&s, PLAYER, id);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn magic_absorption_restores_max_mana_percentage_on_a_resist() {
    let mut s = Standalone::start("magic-absorption");
    let wolf = passive_target(&mut s);
    use_mana(&s);
    set_level(&s, PLAYER, 60);
    s.assert_call("debug_set_power", &["1", "500"]);
    gate(&s, 29441, 0, 0, 8);
    carrier(&s, 29447, 3, TAKE_HARMFUL_SPELL, A_FLAG, 5, 0);
    refund(&s, 29442);
    cast(&s, 29447, PLAYER);
    effect_spell(
        &s,
        FIRE_BOLT,
        (E_DAMAGE, T_TARGET_ENEMY, 0, P_NONE),
        "damage_class = 1",
    );
    s.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &wolf),
            ("target_guid", &PLAYER),
            ("state", &SPELL_ROLL_SEED),
        ],
    );
    assert_eq!(cast_miss_code(&s, wolf, FIRE_BOLT, PLAYER), "2");
    settle_victim_procs(&s);
    assert_eq!(health(&s, PLAYER), PLAYER_HEALTH);
    assert_eq!(power(&s), 550);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eye_for_an_eye_returns_a_share_of_a_magic_crit_capped_at_half_max_health() {
    let mut s = Standalone::start("eye-for-an-eye");
    let wolf = passive_target(&mut s);
    certain_spell_crit(&s);
    cast(&s, CERTAIN_SPELL_CRIT, PLAYER);
    gate(&s, 9799, 0, 0, 0x402);
    carrier(&s, 25988, 0, TAKE_HARMFUL_SPELL, A_FLAG, 30, 0);
    cast_by(&s, wolf, 25988, wolf);
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT;
    bolt(&s, 25997, HOLY, flags);
    bolt(&s, FIRE_BOLT, FIRE, CAST_FLAG_ALWAYS_HIT);
    s.assert_sql(&format!(
        "UPDATE game_spell_effect SET base_points = 200 WHERE spell_id = {FIRE_BOLT}"
    ));
    let before = health(&s, PLAYER);
    cast(&s, FIRE_BOLT, wolf);
    let damage = WOLF_HEALTH - health(&s, wolf);
    assert_eq!(damage, 300);
    settle_victim_procs(&s);
    assert_eq!(before - health(&s, PLAYER), damage * 30 / 100);

    // With 250 absorbed the paladin survives. The cap still applies to the original 300.
    aura_spell(
        &s,
        Charged {
            spell_id: POWER_WORD_SHIELD,
            school_mask: HOLY,
            target: T_SELF,
            proc_flags: 0,
            charges: 0,
        },
        &[(A_ABSORB, 250, i32::from(FIRE), P_SCHOOL_MASK)],
    );
    cast_by(&s, wolf, POWER_WORD_SHIELD, wolf);
    s.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 150, max_health = 150 WHERE guid = {wolf}"
    ));
    let before = health(&s, PLAYER);
    cast(&s, FIRE_BOLT, wolf);
    assert_eq!(health(&s, wolf), 100);
    settle_victim_procs(&s);
    assert_eq!(before - health(&s, PLAYER), 75);
}
