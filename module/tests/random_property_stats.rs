mod support;

use std::collections::BTreeMap;

use lyracore_package_delta::fixture_ids::{BATTERED_BUCKLER, TEST_WOLF_ENTRY};
use support::{poll_until, Field, Standalone, POLL_TIMEOUT};

const ITEM: &str = "5090050";
const POOL: u32 = 5090200;
const PROPERTY: u32 = 5090201;
const ENCHANT: u32 = 5090202;

fn fixture(name: &str, class: u8) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_character SET class = {class} WHERE guid = 1"
    ));
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.insert_row(
        "game_item_random_property",
        &[
            ("property_id", &PROPERTY),
            ("enchant_id_1", &ENCHANT),
            ("suffix", &"of the Stat Fixture"),
        ],
    );
    shard.insert_row(
        "game_item_property_weight",
        &[
            ("id", &POOL),
            ("pool_id", &POOL),
            ("property_id", &PROPERTY),
            ("weight", &10000),
        ],
    );
    shard
}

fn enchantments(shard: &Standalone, effects: &[(u8, i32, u32)]) {
    let ids: Vec<_> = (0..effects.len())
        .map(|index| (u64::from(ENCHANT) * 256 + index as u64, index))
        .collect();
    let mut rows: Vec<[Field; 6]> = Vec::new();
    for ((id, index), (kind, amount, school_mask)) in ids.iter().zip(effects) {
        rows.push([
            ("id", id),
            ("enchant_id", &ENCHANT),
            ("effect_index", index),
            ("kind", kind),
            ("amount", amount),
            ("school_mask", school_mask),
        ]);
    }
    let rows: Vec<&[Field]> = rows.iter().map(|row| &row[..]).collect();
    shard.insert_rows("game_item_enchantment", &rows);
}

fn grant_and_equip(shard: &Standalone) {
    shard.assert_call("debug_grant_item", &["1", ITEM, "1"]);
    shard.assert_call("debug_equip_item", &["1", "23"]);
}

fn world_row(shard: &Standalone) -> BTreeMap<String, String> {
    shard
        .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
        .pop()
        .expect("the fixture player must be live")
}

fn readout(shard: &Standalone, key: &str) -> BTreeMap<String, String> {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_debug_readout WHERE key = '{key}'"
        ))
        .pop()
        .expect("the debug readout must exist")
}

fn create_damage_spell(shard: &Standalone, spell_id: u32, school_mask: u8) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &"Stat fixture damage"),
            ("range_yd", &40),
            ("school_mask", &school_mask),
            ("spell_level", &1),
            ("is_negative", &true),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(u64::from(spell_id) * 4)),
            ("spell_id", &spell_id),
            ("kind", &1),
            ("base_points", &100),
            ("target", &1),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_pools_and_regeneration_follow_working_equipment() {
    let shard = fixture("property-stat-vitals", 8);
    enchantments(&shard, &[(6, 25, 0), (7, 40, 0), (18, 10, 0), (19, 15, 0)]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET random_property = {POOL}, stat_stamina = 0, stat_intellect = 0 WHERE entry = {ITEM}"
    ));
    let bare = world_row(&shard);
    let bare_health: u32 = bare["max_health"].parse().unwrap();
    let bare_mana: u32 = bare["max_power"].parse().unwrap();

    grant_and_equip(&shard);
    let equipped = world_row(&shard);
    assert_eq!(
        equipped["max_health"].parse::<u32>().unwrap(),
        bare_health + 25
    );
    assert_eq!(
        equipped["max_power"].parse::<u32>().unwrap(),
        bare_mana + 40
    );

    shard.assert_call("debug_unequip_item", &["1", "15"]);
    let unequipped = world_row(&shard);
    assert_eq!(
        unequipped["max_health"].parse::<u32>().unwrap(),
        bare_health
    );
    assert_eq!(unequipped["max_power"].parse::<u32>().unwrap(), bare_mana);

    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 23",
    );
    shard.assert_call("debug_equip_item", &["1", "23"]);
    let broken = world_row(&shard);
    assert_eq!(broken["max_health"].parse::<u32>().unwrap(), bare_health);
    assert_eq!(broken["max_power"].parse::<u32>().unwrap(), bare_mana);

    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 70 WHERE owner_guid = 1 AND slot = 15",
    );
    shard.assert_sql("UPDATE game_world_entity SET simulation_indexed = false, health = 100, max_health = 100000, power = 100, max_power = 100000, spirit = 30, mana_regen_paused_until_ms = 0 WHERE guid = 1");
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let row = world_row(&shard);
            row["health"] == "110" && row["power"] == "124"
        }),
        "the scheduled regeneration pass did not apply the expected health and mana"
    );

    shard.assert_sql("UPDATE game_world_entity SET simulation_indexed = false, power = 100, mana_regen_paused_until_ms = 9999999999999 WHERE guid = 1");
    assert!(
        poll_until(POLL_TIMEOUT, || world_row(&shard)["power"] == "104"),
        "flat mana regeneration stopped during the five-second rule"
    );

    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ))
        .pop()
        .unwrap()["guid"]
        .clone();
    shard.assert_sql(
        "UPDATE game_world_entity SET simulation_indexed = false, health = 100, power = 100000, godmode = true WHERE guid = 1",
    );
    shard.assert_call("debug_engage", &[&wolf, "1"]);
    assert!(
        poll_until(POLL_TIMEOUT, || world_row(&shard)["health"] == "106"),
        "flat health regeneration stopped in combat"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn defenses_and_each_magic_resistance_reach_combat_callers() {
    use lyracore_package_delta::fixture_ids::FIXTURE_BLADE;
    use lyracore_shared::spell::taxonomy::{E_BLOCK, E_PARRY};

    let shard = fixture("property-stat-defense", 1);
    support::learn_defense(&shard, 1, E_PARRY);
    support::learn_defense(&shard, 1, E_BLOCK);
    shard.assert_call("debug_equip_weapon", &["1", &FIXTURE_BLADE.to_string()]);
    shard.assert_call("debug_set_skill", &["1", "95", "5"]);
    enchantments(
        &shard,
        &[
            (8, 6, 2),
            (9, 8, 4),
            (10, 10, 8),
            (11, 12, 16),
            (12, 14, 32),
            (13, 16, 64),
            (14, 80, 0),
            (22, 4, 0),
            (23, 200, 0),
            (24, 300, 0),
            (25, 400, 0),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET random_property = {POOL}, stat_armor = 920, holy_res = 1, fire_res = 2, nature_res = 3, frost_res = 4, shadow_res = 5, arcane_res = 6 WHERE entry = {BATTERED_BUCKLER}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ))
        .pop()
        .unwrap()["guid"]
        .clone();

    shard.assert_sql("UPDATE game_world_entity SET agility = 20, unit_bytes_2 = 1 WHERE guid = 1");
    shard.assert_call("debug_compute_swing", &[&wolf, "1"]);
    let bare = readout(&shard, "swing");
    shard.assert_call("debug_compute_swing", &["1", "1"]);
    let bare_pvp = readout(&shard, "swing");
    shard.assert_call("debug_equip_offhand", &["1", &BATTERED_BUCKLER.to_string()]);
    shard.assert_call("debug_compute_swing", &[&wolf, "1"]);
    let equipped = readout(&shard, "swing");
    assert_eq!(
        equipped["defender_defense_skill"].parse::<u32>().unwrap(),
        bare["defender_defense_skill"].parse::<u32>().unwrap() + 4
    );
    assert_eq!(
        equipped["dodge_bp"].parse::<u32>().unwrap(),
        bare["dodge_bp"].parse::<u32>().unwrap() + 216
    );
    assert_eq!(
        equipped["parry_bp"].parse::<u32>().unwrap(),
        bare["parry_bp"].parse::<u32>().unwrap() + 316
    );
    assert_eq!(equipped["block_bp"], "916");
    shard.assert_call("debug_compute_swing", &["1", "1"]);
    let equipped_pvp = readout(&shard, "swing");
    assert_eq!(
        equipped_pvp["hit_miss_bp"].parse::<u32>().unwrap(),
        bare_pvp["hit_miss_bp"].parse::<u32>().unwrap() + 16
    );
    assert_eq!(bare["mitigation_pct"], "7");
    assert_eq!(
        equipped["mitigation_pct"], "68",
        "40 base + 920 template + 80 property armor must mitigate once"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 10 WHERE guid = {wolf}"
    ));
    shard.insert_row(
        "game_conformance_spell_random",
        &[("character_guid", &1), ("target_guid", &1)],
    );
    // vmangos Player::UpdateResistances keeps Holy resistance at 0, so Holy is unresisted.
    for (index, (school, seeds, outcomes)) in [
        (2u8, [32u64, 125], [100, 100]),
        (4, [32, 125], [25, 50]),
        (8, [125, 12], [25, 50]),
        (16, [246, 15], [25, 50]),
        (32, [89, 16], [25, 50]),
        (64, [43, 25], [25, 50]),
    ]
    .into_iter()
    .enumerate()
    {
        let spell = 5090210 + index as u32;
        create_damage_spell(&shard, spell, school);
        for (seed, expected) in seeds.into_iter().zip(outcomes) {
            shard.assert_sql(&format!(
                "UPDATE game_conformance_spell_random SET state = {seed} WHERE character_guid = 1"
            ));
            shard.assert_call("debug_compute_spell", &[&wolf, "1", &spell.to_string()]);
            assert_eq!(
                readout(&shard, "spell")["spell_hit_normal"]
                    .parse::<u32>()
                    .unwrap(),
                expected,
                "school mask {school}, seed {seed} used the wrong resistance"
            );
        }
    }

    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 16",
    );
    shard.assert_call("debug_compute_swing", &[&wolf, "1"]);
    let broken = readout(&shard, "swing");
    assert_eq!(
        broken["defender_defense_skill"],
        bare["defender_defense_skill"]
    );
    assert_eq!(
        broken["dodge_bp"].parse::<u32>().unwrap(),
        bare["dodge_bp"].parse::<u32>().unwrap().saturating_sub(180)
    );
    assert_eq!(
        broken["parry_bp"].parse::<u32>().unwrap(),
        bare["parry_bp"].parse::<u32>().unwrap().saturating_sub(180)
    );
    assert_eq!(broken["block_bp"], "0");
    assert_eq!(broken["mitigation_pct"], "3");
    shard.assert_sql(
        "UPDATE game_conformance_spell_random SET state = 125 WHERE character_guid = 1",
    );
    shard.assert_call("debug_compute_spell", &[&wolf, "1", "5090211"]);
    assert_eq!(readout(&shard, "spell")["spell_hit_normal"], "100");
    support::assert_sheets_fresh(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spell_power_selects_school_and_healing_power_only_affects_heals() {
    let shard = fixture("property-stat-spells", 8);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    enchantments(
        &shard,
        &[(16, 20, 4), (16, 30, 16), (17, 40, 2), (17, 60, 4)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET random_property = {POOL} WHERE entry = {ITEM}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ))
        .pop()
        .unwrap()["guid"]
        .clone();
    for (spell, school) in [(5090230, 4u8), (5090231, 16), (5090232, 64), (5090234, 16)] {
        create_damage_spell(&shard, spell, school);
    }
    shard.assert_sql("UPDATE game_spell_effect SET bonus_coefficient = 1.0 WHERE spell_id >= 5090230 AND spell_id <= 5090234");
    shard.assert_sql("UPDATE game_spell SET damage_class = 3 WHERE spell_id = 5090234");
    let baseline = [5090230u32, 5090231, 5090232, 5090234].map(|spell| {
        shard.assert_call("debug_compute_spell", &["1", &wolf, &spell.to_string()]);
        readout(&shard, "spell")["spell_hit_normal"]
            .parse::<u32>()
            .unwrap()
    });

    grant_and_equip(&shard);
    for (index, (spell, expected_bonus)) in [
        (5090230u32, 20u32),
        (5090231, 30),
        (5090232, 0),
        (5090234, 30),
    ]
    .into_iter()
    .enumerate()
    {
        shard.assert_call("debug_compute_spell", &["1", &wolf, &spell.to_string()]);
        assert_eq!(
            readout(&shard, "spell")["spell_hit_normal"]
                .parse::<u32>()
                .unwrap(),
            baseline[index] + expected_bonus
        );
    }

    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &5090233),
            ("name", &"Stat fixture heal"),
            ("range_yd", &40),
            ("school_mask", &2),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &20360932),
            ("spell_id", &5090233),
            ("kind", &2),
            ("base_points", &100),
            ("bonus_coefficient", &1.0),
        ],
    );
    shard
        .assert_sql("UPDATE game_world_entity SET simulation_indexed = false, health = 100, max_health = 10000 WHERE guid = 1");
    shard.assert_call("debug_cast_at", &["1", "5090233", "1"]);
    let healed: u32 = world_row(&shard)["health"].parse().unwrap();
    assert_eq!(
        healed, 240,
        "healing power adds forty to the 100-point heal"
    );

    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 15",
    );
    shard.assert_call("debug_compute_spell", &["1", &wolf, "5090230"]);
    assert_eq!(
        readout(&shard, "spell")["spell_hit_normal"]
            .parse::<u32>()
            .unwrap(),
        baseline[0]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn weapon_damage_uses_the_selected_main_off_and_ranged_item() {
    let shard = fixture("property-stat-weapons", 8);
    enchantments(&shard, &[(15, 20, 0)]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET random_property = {POOL}, damage_min = 8.0, damage_max = 12.0, delay_ms = 2600 WHERE entry = {ITEM}"
    ));
    shard.assert_sql("UPDATE game_world_entity SET strength = 0, agility = 0 WHERE guid = 1");
    shard.assert_call("debug_equip_weapon", &["1", ITEM]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ))
        .pop()
        .unwrap()["guid"]
        .clone();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, health = 100000, max_health = 100000 WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_compute_swing", &["1", &wolf]);
    let main = readout(&shard, "swing");
    assert_eq!(main["base_min"], "28");
    assert_eq!(main["base_max"], "32");

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET inventory_type = 26, subclass = 19 WHERE entry = {ITEM}"
    ));
    shard.assert_sql("UPDATE game_item_instance SET slot = 17 WHERE owner_guid = 1 AND slot = 15");
    shard.assert_call("debug_set_level", &["1", "1"]);
    let ranged = world_row(&shard);
    assert_eq!(ranged["sheet_ranged_dmg_min"], "28");
    assert_eq!(ranged["sheet_ranged_dmg_max"], "32");
    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 17",
    );
    shard.assert_call("debug_set_level", &["1", "1"]);
    let broken_ranged = world_row(&shard);
    // The broken wand loses both its damage and its enchant. The default
    // attack still has Unit's 1..2 range plus two seconds of ranged AP.
    let power = broken_ranged["sheet_ranged_ap"].parse::<u32>().unwrap() as i32;
    let bonus = power.max(0) as f32 / 14.0 * 2.0;
    for (side, base) in [("min", 1.0), ("max", 2.0)] {
        let key = format!("sheet_ranged_dmg_{side}");
        let whole = broken_ranged[&key].parse::<f32>().unwrap();
        let fraction = broken_ranged[&format!("{key}_fraction")]
            .parse::<f32>()
            .unwrap();
        assert_eq!(whole + fraction, base + bonus);
    }

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET inventory_type = 22, subclass = 7 WHERE entry = {ITEM}"
    ));
    shard.assert_sql("UPDATE game_item_instance SET slot = 16, durability = 70 WHERE owner_guid = 1 AND slot = 17");
    shard.assert_sql("UPDATE game_world_entity SET simulation_indexed = false, strength = 0, agility = 0, health = 100000, max_health = 100000 WHERE guid = 1");
    shard.assert_call("debug_engage", &["1", &wolf]);
    assert!(poll_until(POLL_TIMEOUT, || {
        // The swing clock can be armed before the first off-hand roll.
        !shard
            .query_rows("SELECT key FROM game_debug_readout WHERE key = 'offhand_roll'")
            .is_empty()
    }));
    let offhand_roll = readout(&shard, "offhand_roll");
    assert_eq!(offhand_roll["base_min"], "14");
    assert_eq!(offhand_roll["base_max"], "16");

    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 16",
    );
    let swings = shard.subscribe(&["SELECT * FROM game_combat_event_live WHERE attacker_guid = 1"]);
    let before = shard
        .query_rows("SELECT last_offhand_swing_ms FROM game_melee_attack WHERE attacker_guid = 1")
        [0]["last_offhand_swing_ms"]
        .clone();
    shard.force_melee_swing(1);
    assert!(poll_until(POLL_TIMEOUT, || {
        !support::event_rows(&swings, "game_combat_event_live").is_empty()
    }));
    let after = shard
        .query_rows("SELECT last_offhand_swing_ms FROM game_melee_attack WHERE attacker_guid = 1")
        [0]["last_offhand_swing_ms"]
        .clone();
    assert_eq!(
        after, before,
        "a broken off-hand must not advance its swing clock"
    );
    support::assert_sheets_fresh(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pass_reads_the_equipped_summary_a_direct_fold_reads_after_each_item_change() {
    const TEMPORARY: u32 = 5090203;
    let shard = fixture("equipped-summary", 1);
    enchantments(&shard, &[(6, 25, 0), (14, 80, 0), (9, 8, 4), (23, 200, 0)]);
    shard.insert_rows(
        "game_item_enchantment",
        &[
            &[
                ("id", &(u64::from(TEMPORARY) * 256)),
                ("enchant_id", &TEMPORARY),
                ("effect_index", &0),
                ("kind", &14),
                ("amount", &50),
                ("school_mask", &0),
            ],
            &[
                ("id", &(u64::from(TEMPORARY) * 256 + 1)),
                ("enchant_id", &TEMPORARY),
                ("effect_index", &1),
                ("kind", &1),
                ("amount", &7),
                ("school_mask", &0),
            ],
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET random_property = {POOL}, stat_strength = 9, stat_armor = 30, fire_res = 4 WHERE entry = {ITEM}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_armor = 920, stat_agility = 5, frost_res = 3 WHERE entry = {BATTERED_BUCKLER}"
    ));
    grant_and_equip(&shard);
    shard.assert_call("debug_equip_offhand", &["1", &BATTERED_BUCKLER.to_string()]);

    let audit = |change: &str, slot: u8, value: u32| {
        shard.assert_call(
            "debug_audit_equipped_summary",
            &["1", change, &slot.to_string(), &value.to_string()],
        );
    };
    audit("enchant_temporarily", 15, TEMPORARY);
    audit("unequip", 16, 0);
    audit("equip", 23, 0);
    audit("break", 16, 0);
    audit("set_random_property", 15, 0);
    // Each trap must come from the audit: its message lands in the module log. A path nests the
    // reads of another (an equipped stat folds each Item's stat), so any audit message counts.
    let message = "stale pass memo for ";
    let audit_traps = |reducer: &str, args: &[&str]| {
        let logs = || String::from_utf8_lossy(&shard.module_logs(100_000).stdout).into_owned();
        let logged = || logs().matches(message).count();
        let before = logged();
        let output = shard.call(reducer, args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains("fatal error"),
            "{reducer} {args:?} must trap: {stderr}"
        );
        assert!(
            logged() > before,
            "{reducer} {args:?} trapped without the audit's message; the log ends: {}",
            logs()
                .lines()
                .rev()
                .take(12)
                .collect::<Vec<_>>()
                .join(" | ")
        );
    };
    for path in [
        "equipped_stat",
        "resistance_items",
        "equipped_in_slot",
        "item_stat",
    ] {
        audit_traps("debug_audit_missing_clear", &["1", path, "15"]);
    }
    shard.assert_call("debug_fill_aura_slots", &["1", "1", "false", "3"]);
    for writer in ["insert", "insert_from_item", "update", "delete"] {
        audit_traps("debug_audit_missing_aura_clear", &["1", writer]);
    }
    // A refused writer name must leave every clear on: the reads below would trap otherwise.
    let output = shard.call("debug_audit_missing_aura_clear", &["1", "no_such_writer"]);
    assert!(!output.status.success(), "an unknown writer is refused");
    shard.assert_sql("UPDATE game_aura SET proc_charges = 3 WHERE target_guid = 1");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ))
        .pop()
        .unwrap()["guid"]
        .clone();
    shard.assert_call("debug_audit_aura_writes", &["1", &wolf]);
    for writer in ["update", "delete"] {
        audit_traps("debug_audit_missing_unit_clear", &[&wolf, writer]);
    }
    support::assert_sheets_fresh(&shard);
}
