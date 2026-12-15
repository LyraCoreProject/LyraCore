use super::*;
use lyracore_shared::spell::taxonomy::{
    A_MOD_DAMAGE_DONE_FLAT, A_MOD_HEALING, E_ENERGIZE, P_POWER_TYPE,
};

fn buff(s: &Standalone, id: u32, flags: u32, stacks: u8, effects: &[(u8, i32, i32, u8)]) {
    aura_spell(
        s,
        Charged {
            spell_id: id,
            school_mask: HOLY,
            target: T_SELF,
            proc_flags: flags,
            charges: 0,
        },
        effects,
    );
    set_spell(s, id, &format!("max_stacks = {stacks}"));
}

fn strike(s: &Standalone) {
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT;
    effect_spell(s, COSTLY_BOLT, (E_DAMAGE,T_TARGET_ENEMY,0,P_NONE),
        &format!("damage_class = 2, school_mask = 1, attributes = {ATTR_NO_ACTIVE_DEFENSE}, cast_flags = {flags}"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_two_zandalarian_trinkets_spend_only_the_stack_for_the_qualifying_event() {
    let mut s = Standalone::start("zandalarian-procs");
    let wolf = stage(&mut s);
    buff(&s, 24658, 0, 1, &[(A_FLAG, 0, 0, P_NONE)]);
    buff(
        &s,
        24659,
        0x15550,
        12,
        &[
            (A_MOD_DAMAGE_DONE_FLAT, 17, 126, P_SCHOOL_MASK),
            (A_MOD_HEALING, 34, 126, P_SCHOOL_MASK),
        ],
    );
    s.insert_row(
        "game_spell_proc_event",
        &[("spell_id", &24659), ("proc_ex", &0x80000)],
    );
    buff(&s, 24661, 0x154, 1, &[(A_FLAG, 0, 0, P_NONE)]);
    buff(
        &s,
        24662,
        0,
        20,
        &[(A_MOD_DAMAGE_DONE_FLAT, 2, 1, P_SCHOOL_MASK)],
    );
    strike(&s);
    bolt(
        &s,
        FIRE_BOLT,
        FIRE,
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
    );
    effect_spell(
        &s,
        635,
        (E_HEAL, T_SELF, 0, P_NONE),
        "damage_class = 1, school_mask = 2",
    );
    let check = |power: u8, strength: u8| {
        let rows =
            s.query_rows("SELECT stacks FROM game_aura WHERE target_guid = 1 AND spell_id = 24659");
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row["stacks"], power.to_string());
        }
        assert_eq!(aura_column(&s, PLAYER, 24662, "stacks"), Some(strength));
    };
    cast(&s, 24658, PLAYER);
    cast(&s, 24661, PLAYER);
    check(12, 20);
    cast(&s, COSTLY_BOLT, wolf);
    check(12, 19);
    cast(&s, FIRE_BOLT, wolf);
    check(11, 19);
    cast(&s, 635, PLAYER);
    check(10, 19);
    // A non-damaging magic cast and a percentage burn spend nothing. A normal DoT
    // spends one stack at cast end, independent of its subsequent ticks.
    buff(&s, 5090711, 0, 1, &[(A_FLAG, 0, 0, P_NONE)]);
    cast(&s, 5090711, PLAYER);
    check(10, 19);
    for (id, mode, remaining) in [(5090712, -1, 10), (5090713, 0, 9)] {
        aura_spell(
            &s,
            Charged {
                spell_id: id,
                school_mask: FIRE,
                target: T_TARGET_ENEMY,
                proc_flags: 0,
                charges: 0,
            },
            &[(A_PERIODIC_DAMAGE, 1, 0, P_NONE)],
        );
        set_spell(
            &s,
            id,
            &format!("damage_class = 1, cast_flags = {CAST_FLAG_ALWAYS_HIT}"),
        );
        s.assert_sql(&format!(
            "UPDATE game_spell_effect SET p_1 = {mode}, period_ms = 2000 WHERE spell_id = {id}"
        ));
        cast(&s, id, wolf);
        check(remaining, 19);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripted_trinket_proc_with_no_visual_still_consumes_a_stack() {
    let mut s = Standalone::start("mercurial-procs");
    let wolf = stage(&mut s);
    buff(
        &s,
        26464,
        0,
        10,
        &[(A_MOD_RESISTANCE, 10, 126, P_SCHOOL_MASK)],
    );
    buff(
        &s,
        26463,
        TAKE_HARMFUL_SPELL,
        1,
        &[(A_PROC_TRIGGER, 0, 0, P_NONE)],
    );
    s.assert_sql("UPDATE game_spell_effect SET trigger_spell = 26465 WHERE spell_id = 26463");
    effect_spell(&s, 26465, (E_SCRIPTED, T_SELF, 0, P_RAW), "visual_id = 0");
    s.assert_sql("UPDATE game_spell_effect SET p_1 = 77 WHERE spell_id = 26465");
    bolt(
        &s,
        FIRE_BOLT,
        FIRE,
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
    );
    cast(&s, 26464, PLAYER);
    cast(&s, 26463, PLAYER);
    assert_eq!(aura_column(&s, PLAYER, 26464, "stacks"), Some(10));
    cast_by(&s, wolf, FIRE_BOLT, PLAYER);
    settle_victim_procs(&s);
    assert_eq!(aura_column(&s, PLAYER, 26464, "stacks"), Some(9));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spinal_reaper_rewards_only_eligible_fatal_blows_and_respects_its_cooldown() {
    let mut s = Standalone::start("spinal-reaper");
    let wolf = stage(&mut s);
    use_mana(&s);
    set_level(&s, PLAYER, 10);
    s.assert_call("debug_set_power", &["1", "300"]);
    buff(&s, 21185, 2, 1, &[(A_PROC_TRIGGER, 0, 0, P_NONE)]);
    s.assert_sql("UPDATE game_spell_effect SET trigger_spell = 21186 WHERE spell_id = 21185");
    s.insert_row(
        "game_spell_proc_event",
        &[("spell_id", &21185), ("icd_ms", &10000)],
    );
    effect_spell(
        &s,
        21186,
        (E_ENERGIZE, T_SELF, 0, P_POWER_TYPE),
        "school_mask = 1",
    );
    s.assert_sql("UPDATE game_spell_effect SET base_points = 150 WHERE spell_id = 21186");
    bolt(
        &s,
        FIRE_BOLT,
        FIRE,
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
    );
    cast(&s, 21185, PLAYER);
    let kill = |target: u64, level: u32| {
        s.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {level}, health = 1 WHERE guid = {target}"
        ));
        cast(&s, FIRE_BOLT, target);
        assert_eq!(health(&s, target), 0);
    };
    kill(wolf, 4);
    assert_eq!(power(&s), 300);
    kill(spawn_wolf(&s), 10);
    assert_eq!(power(&s), 450);
    kill(spawn_wolf(&s), 10);
    assert_eq!(power(&s), 450);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_temporary_rockbiter_enchant_grants_both_effects_and_expires_without_removing_other_bonuses() {
    use lyracore_shared::item_property::{DODGE, UNKNOWN};
    use lyracore_shared::spell::taxonomy::{COMBAT_DODGE, E_ENCHANT_HELD_ITEM, P_ENCHANT_ID};
    let mut s = Standalone::start("rockbiter-enchant");
    let wolf = stage(&mut s);
    // Death's Embrace has one unmapped attack power effect and one flat dodge stat.
    buff(
        &s,
        24153,
        0,
        1,
        &[
            (
                A_MOD_COMBAT,
                28,
                i32::from(COMBAT_ATTACK_POWER),
                P_COMBAT_FIELD,
            ),
            (A_MOD_COMBAT, 100, i32::from(COMBAT_DODGE), P_COMBAT_FIELD),
        ],
    );
    buff(
        &s,
        15567,
        0x14,
        1,
        &[
            (
                A_MOD_COMBAT,
                58,
                i32::from(COMBAT_ATTACK_POWER),
                P_COMBAT_FIELD,
            ),
            (A_PROC_TRIGGER, 0, 0, P_NONE),
        ],
    );
    for (enchant, spell, kind, index, amount) in [
        (2585u32, 24153, UNKNOWN, 0u8, 28),
        (2585, 24153, DODGE, 8, 100),
        (6, 15567, UNKNOWN, 0, 58),
        (6, 15567, UNKNOWN, 8, 0),
    ] {
        s.insert_row(
            "game_item_enchantment",
            &[
                ("id", &((u64::from(enchant) << 8) + u64::from(index))),
                ("enchant_id", &enchant),
                ("effect_index", &index),
                ("kind", &kind),
                ("amount", &amount),
                ("spell_id", &spell),
            ],
        );
    }
    for id in [15567, 24153] {
        set_spell(
            &s,
            id,
            "attributes = 128, duration_index = 21, family_name = 11",
        );
        s.assert_sql(&format!(
            "UPDATE game_spell_effect SET equip_supported = true WHERE spell_id = {id}"
        ));
    }
    s.assert_sql("UPDATE game_spell_effect SET trigger_spell = 20865 WHERE spell_id = 15567 AND effect_index = 1");
    effect_spell(
        &s,
        20865,
        (E_SCRIPTED, T_TARGET_ENEMY, 0, P_RAW),
        "family_name = 11, visual_id = 0",
    );
    s.assert_sql("UPDATE game_spell_effect SET base_points = 10, p_1 = 77 WHERE spell_id = 20865");
    effect_spell(
        &s,
        8017,
        (E_ENCHANT_HELD_ITEM, T_SELF, 6, P_ENCHANT_ID),
        "school_mask = 8",
    );
    s.assert_sql("UPDATE game_spell_effect SET base_points = 3 WHERE spell_id = 8017");
    if s.query_rows(&format!(
        "SELECT entry FROM game_item_template WHERE entry = {FIXTURE_BLADE}"
    ))
    .is_empty()
    {
        s.insert_row(
            "game_item_template",
            &[
                ("entry", &FIXTURE_BLADE),
                ("name", &"Rockbiter fixture"),
                ("class", &2u8),
                ("delay_ms", &2000u32),
            ],
        );
    } else {
        s.assert_sql(&format!(
            "UPDATE game_item_template SET delay_ms = 2000 WHERE entry = {FIXTURE_BLADE}"
        ));
    }
    s.assert_sql(&format!("UPDATE game_item_instance SET enchant_id = 2585 WHERE owner_guid = 1 AND entry = {FIXTURE_BLADE}"));
    strike(&s);
    let auras = |id: u32| {
        s.query_rows(&format!(
            "SELECT amount,eff_p1 FROM game_aura WHERE target_guid = 1 AND spell_id = {id}"
        ))
    };
    cast(&s, 8017, PLAYER);
    let rows = auras(15567);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row["amount"] == "58"));
    assert!(rows.iter().any(|row| row["eff_p1"] == "20865"));
    assert_eq!(auras(24153).len(), 1);
    assert_eq!(auras(24153)[0]["amount"], "28");
    cast(&s, COSTLY_BOLT, wolf);
    let damage = WOLF_HEALTH - health(&s, wolf);
    let threat = s.query_rows(&format!(
        "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = 1"
    ));
    assert_eq!(threat[0]["threat"], (damage + 20).to_string());
    s.assert_call("debug_advance_roll_batch", &["60"]);
    assert!(auras(15567).is_empty());
    assert_eq!(auras(24153).len(), 1);
}
