mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_PERIODIC_DAMAGE, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, E_NEXT_SWING, E_SCRIPTED,
    E_WEAPON_STRIKE, T_TARGET_ENEMY,
};
use support::{event_rows, fence_subscription, subscribe_with_fence, Standalone};

const WOLF_HEALTH: u32 = 100_000;
const NORMAL_HIT: u32 = 9_999;
const QUEUED_STRIKE: u32 = 5_099_801;
const WEAPON_STRIKE: u32 = 5_099_802;
const STRIKE_BONUS: u32 = 11;
const SPELL_ATTR_NO_ACTIVE_DEFENSE: u32 = 0x0020_0000;
const DEEP_WOUNDS_RANK_3: u32 = 12868;
const DEEP_WOUNDS_BLEED: u32 = 12721;
// vmangos SpellDamageClass.
const DAMAGE_CLASS_MELEE: u8 = 2;
// vmangos SPELL_ATTR_NO_ACTIVE_DEFENSE: the target cannot dodge, parry or block it.
const NO_ACTIVE_DEFENSE: u32 = 0x0020_0000;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_white_main_hand_hit_rolls_the_fraction_of_its_attack_power_bonus() {
    let mut shard = Standalone::start("main-hand-fraction-white");
    let wolf = level_one_warrior_beside_a_wolf(&mut shard);
    shard.assert_call("debug_engage", &["1", &wolf.to_string()]);

    // vmangos Player::CalculateMinMaxDamage: 1-2 + 33 / 14 * 2.0 is 5.714-6.714, which
    // Unit::CalculateMeleeDamage rounds up as often as its fraction says.
    assert_eq!(swing(&shard, [NORMAL_HIT, 0, 0]), 5);
    assert_eq!(swing(&shard, [NORMAL_HIT, 0, 9_999]), 6);
    assert_eq!(swing(&shard, [NORMAL_HIT, u32::MAX, 0]), 6);
    assert_eq!(swing(&shard, [NORMAL_HIT, u32::MAX, 9_999]), 7);

    // The blade: 1-3 + 33 / 14 * 1.9 is 5.479-7.479.
    equip_blade(&shard, 1, 3, 1900);
    assert_eq!(swing(&shard, [NORMAL_HIT, 0, 0]), 5);
    assert_eq!(swing(&shard, [NORMAL_HIT, 0, 9_999]), 6);
    assert_eq!(swing(&shard, [NORMAL_HIT, u32::MAX, 9_999]), 8);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_queued_strike_rolls_the_fraction_of_its_attack_power_bonus() {
    let mut shard = Standalone::start("main-hand-fraction-queued");
    let wolf = level_one_warrior_beside_a_wolf(&mut shard);
    stage_spell(&shard, QUEUED_STRIKE, E_NEXT_SWING);
    shard.assert_call("debug_engage", &["1", &wolf.to_string()]);

    // 5.714-6.714 + 11; the last draw stays above the partial block chance.
    for (weapon, expected) in [(0, 5 + STRIKE_BONUS), (9_998, 6 + STRIKE_BONUS)] {
        shard.assert_call(
            "debug_cast_at",
            &["1", &QUEUED_STRIKE.to_string(), &wolf.to_string()],
        );
        assert_eq!(swing(&shard, [NORMAL_HIT, weapon, 9_999]), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_weapon_strike_scales_its_fractional_attack_power_bonus_before_armor() {
    let mut shard = Standalone::start("main-hand-fraction-cast");
    let wolf = level_one_warrior_beside_a_wolf(&mut shard);
    stage_spell(&shard, WEAPON_STRIKE, E_WEAPON_STRIKE);
    equip_blade(&shard, 40, 40, 2000);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_0 = 150 WHERE spell_id = {WEAPON_STRIKE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {}, attributes = {SPELL_ATTR_NO_ACTIVE_DEFENSE}
         WHERE spell_id = {WEAPON_STRIKE}",
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT,
    ));

    let before = wolf_health(&shard, wolf);
    shard.assert_call(
        "debug_cast_at",
        &["1", &WEAPON_STRIKE.to_string(), &wolf.to_string()],
    );
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    // (40 + 33 / 14 * 2.0 + 11) * 1.5 is 83.571 before the zero-armor cut.
    assert_eq!(before - wolf_health(&shard, wolf), 83);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deep_wounds_bleeds_for_the_average_with_the_fraction_of_the_attack_power_bonus() {
    let mut shard = Standalone::start("main-hand-fraction-deep-wounds");
    let wolf = level_one_warrior_beside_a_wolf(&mut shard);
    stage_spell(&shard, DEEP_WOUNDS_RANK_3, E_SCRIPTED);
    stage_spell(&shard, DEEP_WOUNDS_BLEED, A_PERIODIC_DAMAGE);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {NO_ACTIVE_DEFENSE} \
         WHERE spell_id = {DEEP_WOUNDS_RANK_3} OR spell_id = {DEEP_WOUNDS_BLEED}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 12000 WHERE spell_id = {DEEP_WOUNDS_BLEED}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET period_ms = 3000 WHERE spell_id = {DEEP_WOUNDS_BLEED}"
    ));
    equip_blade(&shard, 42, 42, 2000);

    shard.assert_call(
        "debug_force_cast_at",
        &["1", &DEEP_WOUNDS_RANK_3.to_string(), &wolf.to_string()],
    );

    // vmangos SpellEffects.cpp case 12868: 42 + 33 / 14 * 2.0 is 46.714, and 60% of it in four
    // ticks is 7.007. A whole 46 would give 6.9.
    let bleed = shard.query_rows(&format!(
        "SELECT amount FROM game_aura WHERE target_guid = {wolf} AND spell_id = {DEEP_WOUNDS_BLEED}"
    ));
    assert_eq!(bleed.len(), 1, "{bleed:?}");
    assert_eq!(support::number::<i32>(&bleed[0], "amount"), 7);
}

/// Level 1 with 25 Strength: 1 * 3 + 25 * 2 - 20 = 33 attack power, and nothing in either hand.
fn level_one_warrior_beside_a_wolf(shard: &mut Standalone) -> u64 {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    shard.assert_sql("UPDATE game_character SET class = 1, level = 1 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET strength = 25, health = {WOLF_HEALTH}, \
         max_health = {WOLF_HEALTH} WHERE guid = 1"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| support::number(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, level = 1, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    wolf
}

fn equip_blade(shard: &Standalone, min: u32, max: u32, delay_ms: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET damage_min = {min}.0, damage_max = {max}.0, \
         delay_ms = {delay_ms}, stat_strength = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    shard.assert_call("debug_equip_weapon", &["1", &FIXTURE_BLADE.to_string()]);
    shard.assert_sql("UPDATE game_world_entity SET strength = 25 WHERE guid = 1");
}

fn stage_spell(shard: &Standalone, spell_id: u32, kind: u8) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &"Main hand fixture"),
            ("range_yd", &5),
            ("school_mask", &1),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("damage_class", &DAMAGE_CLASS_MELEE),
            ("is_negative", &true),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &kind),
            ("base_points", &STRIKE_BONUS),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &100),
            ("p_0_kind", &255),
        ],
    );
}

/// The damage of one main hand swing from scripted (table, weapon, block) draws.
fn swing(shard: &Standalone, draws: [u32; 3]) -> u32 {
    let events = subscribe_with_fence(
        shard,
        &["SELECT * FROM game_combat_event_live WHERE attacker_guid = 1"],
    );
    shard.assert_call("debug_script_swing_draws", &["1", &format!("{draws:?}")]);
    shard.force_melee_swing(1);
    shard.assert_call("debug_advance_roll_batch", &["4"]);
    fence_subscription(shard, &events);
    let swings = event_rows(&events, "game_combat_event_live");
    assert_eq!(swings.len(), 1, "{swings:?}");
    assert_eq!(swings[0]["hit_info"], "0", "{swings:?}");
    support::number(&swings[0], "damage")
}

fn wolf_health(shard: &Standalone, wolf: u64) -> u32 {
    support::number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {wolf}"
        ))[0],
        "health",
    )
}
