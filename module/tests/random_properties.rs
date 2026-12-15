mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, SCENARIO_VENDOR_ENTRY, TEST_WOLF_ENTRY};
use support::Standalone;

const ITEM: &str = "5090050";
const POOL: &str = "5090100";
const PROPERTY: &str = "5090101";

fn fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    shard.insert_rows(
        "game_item_random_property",
        &[
            &[
                ("property_id", &5090101),
                ("enchant_id_1", &5090103),
                ("suffix", &"of the Fixture"),
            ],
            &[
                ("property_id", &5090102),
                ("suffix", &"of the Other Fixture"),
            ],
        ],
    );
    shard.insert_rows(
        "game_item_enchantment",
        &[
            &[
                ("id", &1303066368),
                ("enchant_id", &5090103),
                ("kind", &3),
                ("amount", &7),
            ],
            &[
                ("id", &1303066369),
                ("enchant_id", &5090103),
                ("effect_index", &1),
                ("kind", &5),
                ("amount", &9),
            ],
        ],
    );
    shard.insert_row(
        "game_item_property_weight",
        &[
            ("id", &5090100),
            ("pool_id", &5090100),
            ("property_id", &5090101),
            ("weight", &10000),
        ],
    );
    shard.assert_sql(&format!("UPDATE game_item_template SET random_property = {POOL}, stat_stamina = 0, bonding = 0 WHERE entry = {ITEM}"));
    shard
}

fn max_health(shard: &Standalone) -> u32 {
    shard.query_rows("SELECT max_health FROM game_world_entity WHERE guid = 1")[0]["max_health"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn loot_keeps_its_property_after_the_pool_changes_and_equipped_stats_follow_it() {
    let shard = fixture("property-loot");
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &5090100),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &ITEM),
            ("chance_bp", &10000),
            ("count", &1),
        ],
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
    ));
    shard.assert_call("debug_apply_damage", &[&wolf[0]["guid"], "100", "1"]);
    assert_eq!(
        shard
            .query_rows("SELECT character_guid FROM game_creature_quest_tap")
            .len(),
        1,
        "damage must acquire the Loot Tag"
    );
    shard.assert_call("debug_kill_nearest", &["1", &TEST_WOLF_ENTRY.to_string()]);
    let loot = shard.query_rows(&format!(
        "SELECT * FROM game_corpse_loot WHERE item_entry = {ITEM}"
    ));
    assert_eq!(loot.len(), 1);
    assert_eq!(loot[0]["random_property_id"], PROPERTY);
    shard.assert_sql(
        "UPDATE game_item_property_weight SET property_id = 5090102 WHERE id = 5090100",
    );
    shard.assert_call(
        "debug_take_loot",
        &["1", &loot[0]["corpse_guid"], &loot[0]["slot"]],
    );
    let item = shard.query_rows(&format!(
        "SELECT * FROM game_item_instance WHERE owner_guid = 1 AND entry = {ITEM}"
    ));
    assert_eq!(item.len(), 1);
    assert_eq!(item[0]["random_property_id"], PROPERTY);
    shard.assert_sql("UPDATE game_world_entity SET stamina = 22 WHERE guid = 1");
    let base = max_health(&shard);
    let base_spirit: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")
        [0]["spirit"]
        .parse()
        .unwrap();
    shard.assert_call("debug_equip_item", &["1", &item[0]["slot"]]);
    assert_eq!(
        max_health(&shard),
        base + 70,
        "seven Stamina above the base curve adds 70 health"
    );
    let spirit: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")[0]
        ["spirit"]
        .parse()
        .unwrap();
    assert_eq!(spirit, base_spirit + 9);
    shard.assert_sql(
        "UPDATE game_item_instance SET enchant_id = 7748 WHERE owner_guid = 1 AND slot = 15",
    );
    shard.assert_call("debug_unequip_item", &["1", "15"]);
    shard.assert_call("debug_equip_item", &["1", "23"]);
    assert_eq!(
        max_health(&shard),
        base + 100,
        "the existing +3 Stamina enchant adds to the property"
    );
    shard.assert_sql(
        "UPDATE game_item_instance SET durability = 0 WHERE owner_guid = 1 AND slot = 15",
    );
    shard.assert_call("debug_unequip_item", &["1", "15"]);
    shard.assert_call("debug_equip_item", &["1", "23"]);
    assert_eq!(
        max_health(&shard),
        base,
        "broken items grant neither overlay"
    );
    let spirit: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")[0]
        ["spirit"]
        .parse()
        .unwrap();
    assert_eq!(spirit, base_spirit);
}

fn create_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &5090100),
            ("name", &"Fixture craft"),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &20360401),
            ("spell_id", &5090100),
            ("effect_index", &1),
            ("kind", &7),
            ("base_points", &2),
            ("p_0", &ITEM),
            ("p_0_kind", &8),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_property_pool_does_not_leave_an_empty_loot_cursor() {
    let shard = fixture("property-missing-loot-pool");
    shard.assert_sql(
        &format!("UPDATE game_creature_template SET money_min = 0, money_max = 0 WHERE entry = {TEST_WOLF_ENTRY}"),
    );
    shard.assert_sql("DELETE FROM game_item_property_weight WHERE id = 5090100");
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &5090100),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &ITEM),
            ("chance_bp", &10000),
            ("count", &1),
        ],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let guid = &wolf[0]["guid"];
    shard.assert_call("debug_apply_damage", &[guid, "10", "1"]);
    shard.assert_call("debug_kill_creature", &["1", guid]);
    assert!(shard
        .query_rows("SELECT id FROM game_corpse_loot")
        .is_empty());
    let corpse = shard.query_rows(&format!(
        "SELECT dynamic_flags FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let flags: u32 = corpse[0]["dynamic_flags"].parse().unwrap();
    assert_eq!(flags & 1, 0, "an omitted drop must not set LOOTABLE");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invalid_creature_drops_leave_valid_loot_at_slot_zero() {
    let shard = fixture("property-mixed-creature");
    shard.assert_sql("DELETE FROM game_item_property_weight WHERE id = 5090100");
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spawn WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_rows(
        "game_creature_loot",
        &[
            &[
                ("id", &5090100),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &ITEM),
                ("chance_bp", &10000),
                ("count", &1),
            ],
            &[
                ("id", &5090101),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &FIXTURE_JERKY),
                ("chance_bp", &10000),
                ("count", &2),
            ],
        ],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(wolf.len(), 1);
    shard.assert_call("debug_apply_damage", &[&wolf[0]["guid"], "10", "1"]);
    shard.assert_call("debug_kill_creature", &["1", &wolf[0]["guid"]]);
    let loot =
        shard.query_rows("SELECT slot,item_entry,count,random_property_id FROM game_corpse_loot");
    assert_eq!(loot.len(), 1);
    assert_eq!(loot[0]["slot"], "0");
    assert_eq!(loot[0]["item_entry"], FIXTURE_JERKY.to_string());
    assert_eq!(loot[0]["count"], "2");
    assert_eq!(loot[0]["random_property_id"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invalid_chest_properties_preserve_valid_drops_and_finish_empty_fallbacks() {
    let shard = fixture("property-mixed-chest");
    shard.assert_sql("UPDATE game_world_entity SET x = 100, y = 100, z = 100 WHERE guid = 1");
    shard.assert_sql("DELETE FROM game_item_property_weight WHERE id = 5090100");
    shard.insert_rows(
        "game_gameobject_loot",
        &[
            &[
                ("id", &5090100),
                ("loot_id", &5090100),
                ("item_entry", &ITEM),
                ("chance_bp", &10000),
                ("count", &1),
            ],
            &[
                ("id", &5090101),
                ("loot_id", &5090100),
                ("item_entry", &FIXTURE_JERKY),
                ("chance_bp", &10000),
                ("count", &2),
            ],
        ],
    );
    for (entry, loot_id) in [("5090110", "5090100"), ("5090111", "0")] {
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                entry, "3", "0", ITEM, "0", "100", "100", "100", loot_id, "0", "0", "0",
            ],
        );
        shard.assert_call("debug_use_gameobject_entry", &["1", entry]);
        let chest = shard.query_rows(&format!(
            "SELECT guid,state FROM game_gameobject WHERE template_entry = {entry}"
        ));
        assert_eq!(chest[0]["state"], "1");
        let loot = shard.query_rows(&format!("SELECT slot,item_entry,count,random_property_id FROM game_corpse_loot WHERE corpse_guid = {}", chest[0]["guid"]));
        if loot_id == "0" {
            assert!(loot.is_empty());
        } else {
            assert_eq!(loot.len(), 1);
            assert_eq!(loot[0]["slot"], "0");
            assert_eq!(loot[0]["item_entry"], FIXTURE_JERKY.to_string());
            assert_eq!(loot[0]["count"], "2");
            assert_eq!(loot[0]["random_property_id"], "0");
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn large_imported_spirit_contributions_do_not_overflow_equipping() {
    let shard = fixture("property-spirit-bound");
    let base: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")[0]
        ["spirit"]
        .parse()
        .unwrap();
    shard.assert_sql("UPDATE game_item_enchantment SET amount = 2147483647 WHERE id = 1303066369");
    shard.assert_call("debug_grant_item", &["1", ITEM, "1"]);
    shard.assert_call("debug_equip_item", &["1", "23"]);
    let spirit: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")[0]
        ["spirit"]
        .parse()
        .unwrap();
    assert_eq!(spirit, base + 2_147_483_647);
    shard.assert_call("debug_unequip_item", &["1", "15"]);
    let spirit: u32 = shard.query_rows("SELECT spirit FROM game_world_entity WHERE guid = 1")[0]
        ["spirit"]
        .parse()
        .unwrap();
    assert_eq!(spirit, base);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn secondary_creation_keeps_the_property_and_stores_at_most_one_stack() {
    let shard = fixture("property-create");
    create_spell(&shard);
    shard.assert_call("debug_grant_item", &["1", ITEM, "15"]);
    let inventory = || {
        let mut items = shard.query_rows(
            "SELECT guid,stack_count,random_property_id FROM game_item_instance WHERE owner_guid = 1",
        );
        items.sort_unstable();
        items
    };
    let before = inventory();
    assert_eq!(before.len(), 15);
    // Spell::CheckItems checks only effect zero. For this second effect,
    // DoCreateItem caps the roll of two at one stack and stores what fits.
    let craft = || shard.assert_call("debug_cast_at", &["1", "5090100", "1"]);
    craft();
    let full = inventory();
    assert_eq!(full.len(), 16);
    assert!(before.iter().all(|item| full.contains(item)));
    assert!(full
        .iter()
        .all(|item| item["stack_count"] == "1" && item["random_property_id"] == PROPERTY));
    craft();
    assert_eq!(inventory(), full);

    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    craft();
    let single = inventory();
    assert_eq!(single.len(), 1);
    assert_eq!(single[0]["stack_count"], "1");
    assert_eq!(single[0]["random_property_id"], PROPERTY);

    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 2 WHERE entry = {ITEM}"
    ));
    craft();
    let created = inventory();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["stack_count"], "2");
    assert_eq!(created[0]["random_property_id"], PROPERTY);
    shard.assert_sql("DELETE FROM game_item_property_weight WHERE id = 5090100");
    let refused = shard.call("debug_grant_item", &["1", ITEM, "1"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        !refused.status.success()
            && text.contains(&format!("invalid property pool {POOL} for item {ITEM}")),
        "{text}"
    );
    assert_eq!(inventory(), created);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn splitting_and_moving_stacks_never_mix_properties() {
    let shard = fixture("property-stacks");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 20 WHERE entry = {ITEM}"
    ));
    shard.assert_call("debug_grant_item", &["1", ITEM, "5"]);
    shard.assert_call("debug_split_item", &["1", "23", "2", "24"]);
    let split = shard.query_rows(
        "SELECT stack_count,random_property_id FROM game_item_instance WHERE owner_guid = 1",
    );
    assert_eq!(split.len(), 2);
    assert!(split
        .iter()
        .all(|item| item["random_property_id"] == PROPERTY));
    shard.assert_sql(
        "UPDATE game_item_property_weight SET property_id = 5090102 WHERE id = 5090100",
    );
    shard.assert_call("debug_grant_item", &["1", ITEM, "4"]);
    shard.assert_call("debug_move_item", &["1", "25", "24"]);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_item_instance WHERE owner_guid = 1")
            .len(),
        3
    );
    shard.assert_call("debug_move_item", &["1", "25", "23"]);
    let merged = shard.query_rows(
        "SELECT stack_count,random_property_id FROM game_item_instance WHERE owner_guid = 1",
    );
    assert_eq!(merged.len(), 2);
    assert!(merged
        .iter()
        .any(|item| item["random_property_id"] == PROPERTY && item["stack_count"] == "5"));
    assert!(merged
        .iter()
        .any(|item| item["random_property_id"] == "5090102" && item["stack_count"] == "4"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn buyback_restores_the_saved_property_without_reading_the_current_pool() {
    let shard = fixture("property-buyback");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &SCENARIO_VENDOR_ENTRY.to_string(), "1"],
    );
    let vendor = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
    ));
    for (index, property) in [PROPERTY, "0"].into_iter().enumerate() {
        shard.assert_call("debug_grant_item", &["1", ITEM, "1"]);
        shard.assert_sql(&format!(
            "UPDATE game_item_instance SET random_property_id = {property} WHERE owner_guid = 1"
        ));
        let original = shard.query_rows("SELECT guid FROM game_item_instance WHERE owner_guid = 1")
            [0]["guid"]
            .clone();
        shard.assert_call("debug_sell_item", &["1", &vendor[0]["guid"], "23"]);
        let sold =
            shard.query_rows("SELECT item_guid FROM game_buyback_item WHERE character_guid = 1");
        assert_eq!(sold.len(), 1);
        assert_eq!(sold[0]["item_guid"], original);
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET random_property = 5090199 WHERE entry = {ITEM}"
        ));
        shard.assert_call(
            "gw_buyback_item",
            &[
                r#"{"guid":1,"ownership":null}"#,
                &vendor[0]["guid"],
                &index.to_string(),
            ],
        );
        let restored = shard.query_rows(
            "SELECT guid,random_property_id FROM game_item_instance WHERE owner_guid = 1",
        );
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0]["guid"], original);
        assert_eq!(restored[0]["random_property_id"], property);
        assert!(shard
            .query_rows("SELECT item_guid FROM game_buyback_item WHERE character_guid = 1")
            .is_empty());
        shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET random_property = {POOL} WHERE entry = {ITEM}"
        ));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cross_shard_transfer_imports_the_saved_item_property() {
    let source = fixture("property-transfer-source");
    source.assert_call("debug_grant_item", &["1", ITEM, "1"]);
    source.assert_call(
        "begin_transfer",
        &[
            "5090150",
            r#"{"guid":1,"ownership":null}"#,
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
            "true",
        ],
    );
    let out = source.query_rows("SELECT blob FROM game_transfer_out WHERE transfer_id = 5090150");
    let mut destination = Standalone::start("property-transfer-destination");
    destination.publish_module();
    destination.assert_call("claim_operator", &[]);
    destination.assert_call("install_guid_range", &["1000000000"]);
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    destination.assert_call(
        "import_character_blob",
        &["5090150", &blob, r#"{"guid":0,"ownership":null}"#],
    );
    destination.assert_call(
        "import_character_blob",
        &["5090150", &blob, r#"{"guid":0,"ownership":null}"#],
    );
    let items = destination
        .query_rows("SELECT random_property_id FROM game_item_instance WHERE owner_guid = 1");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["random_property_id"], PROPERTY);
    source.assert_call(
        "confirm_import",
        &["5090150", r#"{"guid":0,"ownership":null}"#],
    );
    source.assert_call(
        "finish_transfer",
        &["5090150", r#"{"guid":0,"ownership":null}"#],
    );
    destination.assert_call(
        "release_transfer",
        &["5090150", r#"{"guid":0,"ownership":null}"#],
    );
    assert!(source
        .query_rows("SELECT guid FROM game_item_instance WHERE owner_guid = 1")
        .is_empty());
    assert_eq!(
        destination
            .query_rows("SELECT random_property_id FROM game_item_instance WHERE owner_guid = 1"),
        items
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_property_grants_both_attack_power_auras_only_while_worn_and_the_equip_category_starts_once() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{
        A_MOD_COMBAT, A_MOD_STAT, COMBAT_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER, P_COMBAT_FIELD,
        T_SELF,
    };
    let s = fixture("property-auras");
    s.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    s.assert_sql(
        "UPDATE game_item_random_property SET enchant_id_3 = 1563 WHERE property_id = 5090101",
    );
    for (index, field) in [COMBAT_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER]
        .into_iter()
        .enumerate()
    {
        let index = index as u8;
        s.insert_row(
            "game_item_enchantment",
            &[
                ("id", &((1563u64 << 8) + u64::from(index) * 8)),
                ("enchant_id", &1563),
                ("spell_id", &9136),
                ("effect_index", &(index * 8)),
                ("kind", &0),
                ("amount", &2),
            ],
        );
        s.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(9136, index)),
                ("spell_id", &9136),
                ("effect_index", &index),
                ("kind", &A_MOD_COMBAT),
                ("p_0", &field),
                ("p_0_kind", &P_COMBAT_FIELD),
                ("target", &T_SELF),
                ("base_points", &2),
                ("equip_supported", &true),
            ],
        );
    }
    s.insert_row(
        "game_spell",
        &[
            ("spell_id", &9136),
            ("name", &"Attack Power 02"),
            ("attributes", &192),
            ("duration_index", &21),
        ],
    );
    s.insert_row(
        "game_spell",
        &[
            ("spell_id", &7363),
            ("name", &"Fire's Glow"),
            ("category", &99),
            ("category_cooldown_ms", &1000),
            ("duration_ms", &60000),
        ],
    );
    s.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(7363, 0)),
            ("spell_id", &7363),
            ("kind", &A_MOD_STAT),
            ("target", &T_SELF),
            ("base_points", &4),
            ("equip_supported", &true),
        ],
    );
    s.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = 7363, spelltrigger_1 = 1 WHERE entry = {ITEM}"
    ));
    s.assert_call("debug_grant_item", &["1", ITEM, "1"]);
    let count = || {
        s.query_rows("SELECT amount FROM game_aura WHERE target_guid = 1 AND spell_id = 9136")
            .len()
    };
    assert_eq!(count(), 0);
    for _ in 0..2 {
        s.assert_call("debug_equip_item", &["1", "23"]);
        assert_eq!(count(), 2);
        let timers=s.query_rows("SELECT category_ready_micros FROM game_spell_cd WHERE caster_guid = 1 AND spell_id = 7363");
        assert_eq!(timers[0]["category_ready_micros"], "1800000001000000");
        s.assert_call("debug_unequip_item", &["1", "15"]);
        assert_eq!(count(), 0);
        s.assert_call("debug_advance_roll_batch", &["4"]);
    }
}
