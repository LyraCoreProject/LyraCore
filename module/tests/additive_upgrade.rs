mod support;

use std::fs;

use serde_json::Value;
use support::{
    actor, event_rows, fence_subscription, module_bytes, poll_until, schema_section,
    subscribe_with_fence, Row, Standalone, POLL_TIMEOUT,
};

const LEGACY_NOTIFICATIONS: &[&str] = &[
    "game_combat_event",
    "game_spell_cast_event",
    "game_spell_impact_event",
];

// Empty in the baseline, so the upgrade drops them (docs/danger-zones.md#removing-a-table).
const DROPPED_NOTIFICATIONS: &[&str] = &["game_chat_event", "game_emote_event"];

// Columns END-appended after the upgrade baseline; every other published column must stay intact.
const APPENDED_NOTIFICATION_COLUMNS: &[(&str, &[&str])] = &[
    ("game_combat_event", &["school", "resisted"]),
    (
        "game_spell_cast_event",
        &["blocked_amount", "strike_swing_report"],
    ),
    ("game_spell_impact_event", &["blocked"]),
];

fn assert_saved_taxi_flight_upgrade(baseline: &[u8]) {
    let mut shard = Standalone::start("taxi-resume-schema-upgrade");
    shard.publish_module_bytes(baseline);
    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &42),
            ("path_id", &6),
            ("source_node_id", &2),
            ("destination_node_id", &4),
            ("mount_display_id", &6852),
            ("fare", &110),
            ("current_node_index", &17),
            ("started_micros", &1800000000000000i64),
        ],
    );
    let before = shard
        .query_rows("SELECT * FROM game_active_taxi_flight WHERE character_guid = 42")
        .pop()
        .unwrap();
    shard.publish_module_bytes(module_bytes());
    let after = shard
        .query_rows("SELECT * FROM game_active_taxi_flight WHERE character_guid = 42")
        .pop()
        .unwrap();
    assert_eq!(after["first_destination_node_index"], "1");
    assert_eq!(after["current_leg_index"], "0");
    assert_eq!(after["fare_modifier"].parse::<f32>().unwrap(), 1.0);
    for (column, value) in before {
        assert_eq!(after[&column], value, "{column}");
    }
    assert!(shard
        .query_rows("SELECT * FROM game_combat_check_schedule")
        .is_empty());
}

// Navigation the baseline imports through its clear-first reducer stays read after the upgrade,
// per map, until a generation of that map replaces it.
fn assert_legacy_navigation_upgrade(baseline: &[u8]) {
    use lyracore_shared::terrain::cell_index;
    let (cell_x, cell_y) = (cell_index(100.0).unwrap(), cell_index(200.0).unwrap());
    let mut shard = Standalone::start("navigation-legacy-upgrade");
    shard.publish_module_bytes(baseline);
    shard.assert_call("claim_operator", &[]);
    let blocked = "00".repeat(lyracore_shared::nav::WALK_BYTES);
    let legacy = [0, 1]
        .map(|map| format!("{map},{cell_x},{cell_y},0,{blocked},"))
        .join(";");
    shard.assert_call(
        "import_nav_chunks",
        &[&serde_json::to_string(&legacy).unwrap()],
    );
    let chunks = "SELECT * FROM game_nav_chunk";
    let before = shard.query_rows(chunks);
    assert_eq!(before.len(), 2);

    shard.publish_module_bytes(module_bytes());
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        shard.query_rows(chunks),
        before,
        "the publish keeps legacy navigation"
    );
    let walkable = |map: u32| {
        shard.assert_call("debug_nav_probe", &[&map.to_string(), "100", "200"]);
        let logs = String::from_utf8_lossy(&shard.module_logs(50).stdout).into_owned();
        let probe = format!("nav probe (100.0,200.0) map {map}: walkable=");
        logs.lines()
            .rev()
            .find_map(|line| line.split_once(&probe).map(|(_, rest)| rest.to_owned()))
            .and_then(|rest| rest.split_whitespace().next().map(str::to_owned))
            .expect("the probe logs its answer")
    };
    assert_eq!(walkable(0), "Some(false)");
    assert_eq!(walkable(1), "Some(false)");

    support::import_navigation_generation(
        &shard,
        7,
        &[support::NavigationCellRow {
            map_id: 0,
            cell_x,
            cell_y,
            base_z: 0.0,
            walkable: true,
        }],
    );
    for first_column in (0..1024).step_by(4) {
        shard.assert_call(
            "remove_legacy_navigation",
            &["0", &first_column.to_string()],
        );
    }
    let left = shard.query_rows(chunks);
    assert_eq!(left.len(), 1, "the reimported map's legacy rows are gone");
    assert_eq!(left[0]["map_id"], "1");
    assert_eq!(walkable(0), "Some(true)", "map 0 reads its generation");
    assert_eq!(
        walkable(1),
        "Some(false)",
        "map 1 still reads its legacy row"
    );
}

// Terrain the baseline imports through its clear-first reducer stays read after the upgrade, per
// map, until a generation of that map replaces it.
fn assert_legacy_terrain_upgrade(baseline: &[u8]) {
    use lyracore_shared::terrain::cell_index;
    const CAPITAL: u32 = 5_099_401;
    const FIELD: u32 = 5_099_402;
    let at = |map: u32| (map, cell_index(100.0).unwrap(), cell_index(200.0).unwrap());
    let mut shard = Standalone::start("terrain-legacy-upgrade");
    shard.publish_module_bytes(baseline);
    shard.assert_call("claim_operator", &[]);
    let heights = ["60"; 145].join(":");
    let legacy = [at(0), at(1)]
        .map(|(map, x, y)| format!("{map},{x},{y},60,1,0,{CAPITAL},{heights},{}", u64::MAX))
        .join(";");
    shard.assert_call(
        "import_terrain_chunks",
        &[&serde_json::to_string(&legacy).unwrap()],
    );
    let chunks = "SELECT * FROM game_terrain_chunk";
    let before = shard.query_rows(chunks);
    assert_eq!(before.len(), 2);

    shard.publish_module_bytes(module_bytes());
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        shard.query_rows(chunks),
        before,
        "the publish keeps legacy terrain"
    );
    for (id, flags) in [(CAPITAL, 0x100), (FIELD, 0)] {
        shard.insert_row(
            "game_area",
            &[
                ("id", &id),
                ("area_bit", &(id - 5_099_400)),
                ("flags", &flags),
                ("name", &"Upgrade area"),
            ],
        );
    }
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let rests_on = |map: u32| {
        shard.assert_call(
            "debug_check_rest_at",
            &["1", &map.to_string(), "100", "200"],
        );
        shard.query_rows("SELECT resting FROM game_world_entity WHERE guid = 1")[0]["resting"]
            == "true"
    };
    assert!(
        rests_on(0) && rests_on(1),
        "both maps read their legacy area"
    );

    let (map, cell_x, cell_y) = at(0);
    support::import_terrain_generation(
        &shard,
        7,
        &[support::TerrainCellRow {
            map_id: map,
            cell_x,
            cell_y,
            height: 60.0,
            area_id: FIELD,
        }],
    );
    for first_column in (0..1024).step_by(16) {
        shard.assert_call("remove_legacy_terrain", &["0", &first_column.to_string()]);
    }
    let left = shard.query_rows(chunks);
    assert_eq!(left.len(), 1, "the reimported map's legacy rows are gone");
    assert_eq!(left[0]["map_id"], "1");
    assert_eq!(
        shard
            .query_rows("SELECT key FROM game_terrain_deep_water")
            .len(),
        1,
        "the other map keeps its legacy deep water"
    );
    assert!(!rests_on(0), "map 0 reads its generation");
    assert!(rests_on(1), "map 1 still reads its legacy area");
}

#[test]
#[ignore = "requires LYRACORE_TEST_BASELINE_WASM from 859c7257 and the SpacetimeDB 2.14.0 CLI"]
fn populated_old_module_upgrades_without_clearing() {
    let baseline_path = std::env::var_os("LYRACORE_TEST_BASELINE_WASM")
        .expect("set LYRACORE_TEST_BASELINE_WASM to the Module Wasm built at 859c7257c74d2c371dea8ed743cfbccd596cac11 plus module/tests/fixtures/upgrade-baseline.patch, with debug_reducers,package_test_fixture");
    let baseline = fs::read(baseline_path).expect("read the baseline Module Wasm");
    assert!(baseline.starts_with(b"\0asm"), "baseline is not Wasm");
    assert_saved_taxi_flight_upgrade(&baseline);
    assert_legacy_terrain_upgrade(&baseline);
    assert_legacy_navigation_upgrade(&baseline);
    let current = module_bytes();
    let mut shard = populated_old_module(&baseline);
    let character_before = character(&shard);
    let entity_before = entity(&shard);
    let spell_before = shard.query_rows("SELECT * FROM game_spell WHERE spell_id = 5090100");
    let effect_before = shard.query_rows("SELECT * FROM game_spell_effect WHERE id = 20360400");
    for column in [
        "custom_flags",
        "min_target_level",
        "single_target_key",
        "form_mask",
        "form_exclude",
        "attributes_ex_2",
        "visual_id",
        "duration_index",
        "category",
        "category_cooldown_ms",
        "equipped_item_subclass_mask",
        "equipped_item_inventory_mask",
        "attributes_ex_3",
        "attributes_ex_4",
        "damage_class",
        "gcd_category",
        "interrupt_flags",
        "channel_interrupt_flags",
        "prevention_type",
        "max_affected_targets",
        "speed_yps",
        "attributes_ex",
        "cost_per_second",
        "min_range_yd",
        "base_level",
        "cost_per_level",
        "cost_percentage",
        "cost_per_second_per_level",
        "recovery_ms",
        "required_targets",
        "allowed_targets",
        "spell_focus",
        "target_creature_type",
        "caster_aura_state",
        "target_aura_state",
        "max_target_level",
        "first_unit_target",
        "admission_flags",
    ] {
        assert!(
            !spell_before[0].contains_key(column),
            "the baseline already has {column}"
        );
    }
    assert!(!effect_before[0].contains_key("bonus_coefficient"));
    assert!(!effect_before[0].contains_key("equip_supported"));
    assert!(!effect_before[0].contains_key("modifier_mask_high"));
    let legacy_emotes = shard.query_rows("SELECT * FROM game_emote_event WHERE sender_guid = 1");
    assert!(legacy_emotes.is_empty(), "main emits only live emotes");
    let old_schema = shard.describe();
    let motion_schedule = "SELECT * FROM game_motion_publish_schedule";
    assert_eq!(
        shard.query_rows(motion_schedule).len(),
        1,
        "the baseline arms the motion tick"
    );

    shard.publish_module_bytes(current);

    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .query_rows(motion_schedule)
            .is_empty()),
        "the retired motion tick deletes its schedule row the first time it fires"
    );

    assert_eq!(upgraded_character(&shard), character_before);
    let mut entity_after = entity(&shard);
    for column in [
        "sheet_ap_modifiers",
        "sheet_ranged_ap_modifiers",
        "sheet_ranged_dmg_min_fraction",
        "sheet_ranged_dmg_max_fraction",
        "sheet_ranged_crit_bp",
        "reserve_power",
        "reserve_max_power",
        "hidden_energy",
        "sheet_ap_multiplier",
        "sheet_ranged_ap_multiplier",
        "swing_time_ms",
        "off_hand_swing_time_ms",
        "emote_state",
        "melee_school",
        "traits",
        "ranged_swing_time_ms",
        "defense_target",
        "hunter_parry_target",
        "hunter_parry_until_ms",
    ] {
        assert!(!entity_before.contains_key(column));
        assert_eq!(entity_after.remove(column).as_deref(), Some("0"));
    }
    assert!(!entity_before.contains_key("reserve_power_type"));
    assert_eq!(
        entity_after.remove("reserve_power_type").as_deref(),
        Some("255"),
        "an upgraded unit holds no Reserve Pool"
    );
    assert_eq!(entity_after, entity_before);
    let mut spell_after = shard.query_rows("SELECT * FROM game_spell WHERE spell_id = 5090100");
    for column in [
        "custom_flags",
        "min_target_level",
        "single_target_key",
        "form_mask",
        "form_exclude",
        "attributes_ex_2",
        "visual_id",
        "duration_index",
        "category",
        "category_cooldown_ms",
        "equipped_item_subclass_mask",
        "equipped_item_inventory_mask",
        "attributes_ex_3",
        "attributes_ex_4",
        "damage_class",
        "gcd_category",
        "max_affected_targets",
        "speed_yps",
        "attributes_ex",
        "cost_per_second",
        "min_range_yd",
        "base_level",
        "cost_per_level",
        "cost_percentage",
        "cost_per_second_per_level",
        "recovery_ms",
        "required_targets",
        "allowed_targets",
        "spell_focus",
        "target_creature_type",
        "caster_aura_state",
        "target_aura_state",
        "max_target_level",
        "first_unit_target",
        "admission_flags",
    ] {
        assert_eq!(
            spell_after[0].remove(column).as_deref(),
            Some("0"),
            "{column}"
        );
    }
    assert_eq!(
        spell_after[0].remove("equipped_item_class").as_deref(),
        Some("-1")
    );
    for (column, default) in [
        ("interrupt_flags", "2"),
        ("channel_interrupt_flags", "4"),
        ("prevention_type", "1"),
    ] {
        assert_eq!(
            spell_after[0].remove(column).as_deref(),
            Some(default),
            "{column}"
        );
    }
    assert_eq!(
        spell_after, spell_before,
        "published spell columns must survive"
    );
    let mut effect_after = shard.query_rows("SELECT * FROM game_spell_effect WHERE id = 20360400");
    assert_eq!(
        effect_after[0].remove("bonus_coefficient").as_deref(),
        Some("-1")
    );
    assert_eq!(
        effect_after[0].remove("equip_supported").as_deref(),
        Some("false")
    );
    assert_eq!(
        effect_after[0].remove("modifier_mask_high").as_deref(),
        Some("0")
    );
    assert_eq!(
        effect_after, effect_before,
        "published effect columns must survive"
    );
    let new_schema = shard.describe();
    for name in DROPPED_NOTIFICATIONS {
        table(&old_schema, name);
        assert!(
            !has_table(&new_schema, name),
            "the upgrade must drop the empty {name}"
        );
        table(&new_schema, &format!("{name}_live"));
    }
    for name in LEGACY_NOTIFICATIONS {
        assert_eq!(
            without_appended_columns(table_schema(&new_schema, name), name),
            table_schema(&old_schema, name),
            "the published schema of {name} must stay intact"
        );
        table(&new_schema, &format!("{name}_live"));
    }

    shard.assert_call("debug_arm_instance_tick", &["0", "100"]);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let row = entity(&shard);
            row["simulation_indexed"] == "true"
                && row["regeneration_pending"] == "true"
                && row["combat_active"] == "true"
        }),
        "the scheduled backfill must derive simulation columns from preserved gameplay state"
    );
    assert_eq!(upgraded_character(&shard), character_before);

    let events = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_emote_event_live WHERE sender_guid = 1"],
    );
    send_emote(&shard, 35);
    fence_subscription(&shard, &events);
    let emotes = event_rows(&events, "game_emote_event_live");
    assert_eq!(emotes.len(), 1);
    assert_eq!(emotes[0]["sender_guid"], "1");
    assert_eq!(emotes[0]["text_emote"], "35");
    assert!(shard
        .query_rows("SELECT * FROM game_emote_event_live")
        .is_empty());
}

fn populated_old_module(baseline: &[u8]) -> Standalone {
    let mut shard = Standalone::start("additive-upgrade");
    shard.publish_module_bytes(baseline);
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.clear_schedule("game_event_reaper_schedule");
    shard.assert_sql("UPDATE game_character SET money = 123456, xp = 37 WHERE guid = 1");
    let in_combat = lyracore_shared::constants::unit_flags::IN_COMBAT;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 17, max_health = 100, power = 0, max_power = 0, \
         simulation_indexed = false, regeneration_pending = false, combat_active = false, \
         unit_flags = {in_combat}, combat_until_ms = {} WHERE guid = 1",
        u64::MAX
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &5090100),
            ("name", &"Upgrade fixture"),
            ("cost", &5),
            ("range_yd", &30),
            ("duration_ms", &3000),
            ("school_mask", &1),
            ("spell_level", &1),
            ("max_duration_ms", &18000),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &20360400),
            ("spell_id", &5090100),
            ("kind", &1),
            ("base_points", &10),
            ("points_per_combo", &2.5),
        ],
    );
    send_emote(&shard, 34);
    shard
}

fn send_emote(shard: &Standalone, text_emote: u32) {
    shard.assert_call(
        "gw_send_emote",
        &[&actor("1"), &text_emote.to_string(), "66", "0"],
    );
}

fn character(shard: &Standalone) -> Row {
    shard
        .query_rows("SELECT * FROM game_character WHERE guid = 1")
        .remove(0)
}

fn upgraded_character(shard: &Standalone) -> Row {
    let mut row = character(shard);
    assert_eq!(row.remove("rest_state").as_deref(), Some("0"));
    assert_eq!(row.remove("drunk_value").as_deref(), Some("0"));
    assert_eq!(row.remove("hide_equipment_flags").as_deref(), Some("0"));
    assert_eq!(row.remove("pvp_flagged").as_deref(), Some("false"));
    assert_eq!(row.remove("pvp_desired").as_deref(), Some("false"));
    assert_eq!(row.remove("hidden_energy").as_deref(), Some("0"));
    assert_eq!(row.remove("form_power_type").as_deref(), Some("255"));
    assert_eq!(row.remove("form_power").as_deref(), Some("0"));
    assert_eq!(row.remove("level_played_start_secs").as_deref(), Some("0"));
    assert_eq!(row.remove("last_respec_secs").as_deref(), Some("0"));
    assert_eq!(row.remove("rename_required").as_deref(), Some("false"));
    assert_eq!(row.remove("home_area").as_deref(), Some("0"));
    assert_eq!(
        row.remove("rested_fraction").unwrap().parse::<f32>(),
        Ok(0.0)
    );
    row
}

fn entity(shard: &Standalone) -> Row {
    shard
        .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
        .remove(0)
}

fn has_table(schema: &Value, name: &str) -> bool {
    schema_section(schema, "Tables")
        .as_array()
        .expect("Module tables")
        .iter()
        .any(|table| table["source_name"] == name)
}

fn table<'a>(schema: &'a Value, name: &str) -> &'a Value {
    schema_section(schema, "Tables")
        .as_array()
        .expect("Module tables")
        .iter()
        .find(|table| table["source_name"] == name)
        .unwrap_or_else(|| panic!("missing table {name}"))
}

fn without_appended_columns(mut definition: Value, name: &str) -> Value {
    let appended = APPENDED_NOTIFICATION_COLUMNS
        .iter()
        .find(|(table, _)| *table == name)
        .map_or(&[][..], |(_, columns)| *columns);
    for column in appended.iter().rev() {
        let columns = definition["row_type"]["Product"]["elements"]
            .as_array_mut()
            .expect("table columns");
        let last = columns.pop().expect("an appended column");
        assert_eq!(
            last["name"]["some"], *column,
            "{name} must append {column} at the end"
        );
        let col_id = columns.len() as u64;
        let defaults = definition["default_values"]
            .as_array_mut()
            .expect("column defaults");
        let default = defaults
            .iter()
            .position(|entry| entry["col_id"].as_u64() == Some(col_id))
            .map(|index| defaults.remove(index))
            .unwrap_or_else(|| panic!("{name}.{column} must be defaulted"));
        // A default value is hex BSATN; an appended column defaults to zero.
        assert!(
            default["value"]
                .as_str()
                .is_some_and(|value| value.bytes().all(|digit| digit == b'0')),
            "{name}.{column} must default to zero: {default}"
        );
    }
    definition
}

fn table_schema(schema: &Value, name: &str) -> Value {
    let mut definition = table(schema, name).clone();
    let type_ref = definition
        .as_object_mut()
        .unwrap()
        .remove("product_type_ref")
        .expect("table row type")
        .as_u64()
        .expect("table row type reference") as usize;
    let types = schema_section(schema, "Typespace")["types"]
        .as_array()
        .expect("typespace");
    definition["row_type"] = resolve_type(&types[type_ref], types);
    definition
}

fn resolve_type(value: &Value, types: &[Value]) -> Value {
    match value {
        Value::Object(fields) => {
            if let Some(type_ref) = fields.get("Ref").and_then(Value::as_u64) {
                return resolve_type(&types[type_ref as usize], types);
            }
            Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| (name.clone(), resolve_type(value, types)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| resolve_type(value, types))
                .collect(),
        ),
        value => value.clone(),
    }
}
