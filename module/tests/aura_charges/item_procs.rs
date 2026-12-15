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
