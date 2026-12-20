//! A reimport of each world Import Family over stored rows on both sides of each table's bound.

use lyracore_package_delta::ids::{
    CURATED_RESERVED_ID_FLOOR, FIXTURE_SPELL_ID_FLOOR, OPERATOR_TEMPLATE_ID_FLOOR,
};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, T_TARGET_ENEMY};
use lyracore_test_support::{Field, Standalone};

use super::vmangos_creatures::tests::unkillable_template;
use super::world_sample_loads;
use crate::load::{Row, TableLoad, Value};
use crate::shard::Shard;

/// The bound one table's arm in `load_rows` reads.
struct Bound {
    table: &'static str,
    key: &'static str,
    /// The column the bound reads; the key unless named.
    column: &'static str,
    /// A stored value inside the bound: the reimport replaces its row.
    owned: u64,
    /// The first stored value past the bound, when the bound keeps any: its row survives.
    kept: Option<u64>,
    /// A value past the bound that a batch row is refused for; `None` when the family owns every
    /// row of the table.
    outside: Option<u64>,
}

const fn over(table: &'static str, key: &'static str, owned: u64) -> Bound {
    Bound {
        table,
        key,
        column: key,
        owned,
        kept: None,
        outside: Some(0),
    }
}

/// A table the family owns whole: every stored row goes.
const fn whole(table: &'static str, key: &'static str, owned: u64) -> Bound {
    Bound {
        table,
        key,
        column: key,
        owned,
        kept: None,
        outside: None,
    }
}

const fn below(table: &'static str, key: &'static str, floor: u32) -> Bound {
    Bound {
        table,
        key,
        column: key,
        owned: floor as u64 - 1,
        kept: Some(floor as u64),
        outside: Some(floor as u64),
    }
}

const fn below_on(
    table: &'static str,
    key: &'static str,
    column: &'static str,
    floor: u32,
) -> Bound {
    Bound {
        table,
        key,
        column,
        owned: floor as u64 - 1,
        kept: Some(floor as u64),
        outside: Some(floor as u64),
    }
}

/// The keys of the replaced and kept rows seeded for the `index`th bound, where the bound reads
/// another column than the key.
fn seeded_keys(index: usize) -> (u64, u64) {
    let first = 900_001 + 2 * index as u64;
    (first, first + 1)
}

fn keys(node: &Standalone, bound: &Bound) -> Vec<String> {
    node.query_rows(&format!("SELECT {} FROM {}", bound.key, bound.table))
        .into_iter()
        .map(|row| row[bound.key].clone())
        .collect()
}

fn seed(node: &Standalone, bound: &Bound, key: u64, value: u64) {
    let mut fields: Vec<Field<'_>> = vec![(bound.column, &value)];
    if bound.column != bound.key {
        fields.push((bound.key, &key));
    }
    match bound.table {
        "game_quest_source_requirement" => fields.push(("item_entry", &1)),
        "game_spell_area" => {
            fields.push(("spell_id", &1));
            fields.push(("area_id", &1));
        }
        "game_spell_script_target" => fields.push(("spell_id", &1)),
        _ => {}
    }
    node.insert_row(bound.table, &fields);
}

fn int(value: &Value) -> String {
    match value {
        Value::Int(value) => value.to_string(),
        other => panic!("a key holds {other:?}"),
    }
}

/// Seeds a row on each side of every bound, reimports `family` from its sample World Source,
/// then sends each table a batch row past its bound. `outside` builds that row for a table whose
/// sample load carries none.
fn reimport(family: &str, bounds: &[Bound], outside: impl Fn(&Bound) -> Option<Row>) {
    let mut node = Standalone::start(&format!("world-reimport-{family}"));
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    let loads: Vec<TableLoad> = world_sample_loads()
        .into_iter()
        .filter(|load| load.family == family)
        .collect();
    assert!(
        loads.iter().any(|load| !load.rows.is_empty()),
        "{family} has no sample rows"
    );
    for (index, bound) in bounds.iter().enumerate() {
        let (replaced, kept_key) = seeded_keys(index);
        seed(&node, bound, replaced, bound.owned);
        if let Some(kept) = bound.kept {
            seed(&node, bound, kept_key, kept);
        }
    }
    let shard = Shard::on(&node);

    shard.load(&shard.prepare_loads(&loads).unwrap()).unwrap();

    for (index, bound) in bounds.iter().enumerate() {
        let (replaced, kept_key) = seeded_keys(index);
        let stored = keys(&node, bound);
        let key = |seeded: u64, value: u64| {
            if bound.column == bound.key {
                value
            } else {
                seeded
            }
            .to_string()
        };
        assert!(
            !stored.contains(&key(replaced, bound.owned)),
            "{} {} = {} survived",
            bound.table,
            bound.column,
            bound.owned
        );
        if let Some(kept) = bound.kept {
            assert!(
                stored.contains(&key(kept_key, kept)),
                "{} {} = {kept} was replaced",
                bound.table,
                bound.column
            );
        }
        let load = loads.iter().find(|load| load.table == bound.table).unwrap();
        for row in &load.rows {
            let loaded = int(row.get(bound.key).unwrap());
            assert!(
                stored.contains(&loaded),
                "{} {loaded} not loaded",
                bound.table
            );
        }

        let Some(past) = bound.outside else {
            continue;
        };
        let row = load
            .rows
            .first()
            .map(|row| row.clone().set(bound.column, past))
            .or_else(|| outside(bound))
            .unwrap();
        let probe = TableLoad {
            rows: vec![row],
            ..load.clone()
        };
        let refusal = shard
            .prepare_loads(&[probe])
            .and_then(|batches| shard.load(&batches))
            .unwrap_err();
        assert!(
            format!("{refusal:#}").contains("lies outside the rows a base import owns"),
            "{} {} = {past}: {refusal:#}",
            bound.table,
            bound.column
        );
    }
}

fn none(_: &Bound) -> Option<Row> {
    None
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_loot_reimport_replaces_source_and_package_loot_and_keeps_pickpocket_rows_naming_an_operator_template(
) {
    reimport(
        "loot",
        &[
            below_on(
                "game_pickpocket_loot",
                "id",
                "creature_entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            below_on(
                "game_pickpocket_loot",
                "id",
                "item_entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            over("game_skinning_loot", "id", 9_000_001),
            over("game_gameobject_loot", "id", 9_000_001),
            over("game_fishing_loot", "id", 9_000_001),
            over("game_item_loot", "id", 9_000_001),
            over("game_item_disenchant", "entry", 9_000_001),
            over("game_disenchant_loot", "id", 9_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gossip_reimport_replaces_menus_texts_and_options_below_1_000_000_and_every_profile_greeting_and_condition(
) {
    reimport(
        "gossip",
        &[
            below("game_gossip_menu", "entry", CURATED_RESERVED_ID_FLOOR),
            below("game_npc_text", "text_id", CURATED_RESERVED_ID_FLOOR),
            below("game_npc_text_slot", "id", CURATED_RESERVED_ID_FLOOR),
            below("game_gossip_option", "row_id", CURATED_RESERVED_ID_FLOOR),
            over("game_gossip_condition", "condition_id", 12_000_001),
            over("game_gossip_greeting", "row_id", 12_000_001),
            over("game_gossip_menu_profile", "menu_id", 12_000_001),
            over("game_gossip_menu_profile_greeting", "row_id", 12_000_001),
            over("game_gossip_menu_profile_option", "row_id", 12_000_001),
            over("game_gossip_option_detail", "id", 12_000_001),
            over("game_gossip_spawn_greeting", "guid", 12_000_001),
            over("game_point_of_interest", "entry", 12_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quests_reimport_replaces_every_quest_row_package_quests_included() {
    reimport(
        "quests",
        &[
            over("game_quest_template", "entry", 8_000_001),
            over("game_quest_text", "quest_entry", 8_000_001),
            over("game_quest_presentation", "quest_entry", 8_000_001),
            over("game_quest_greeting", "id", 8_000_001),
            over("game_quest_flags", "quest_entry", 8_000_001),
            over("game_quest_emote", "quest_entry", 8_000_001),
            over("game_quest_objective", "id", 8_000_001),
            Bound {
                column: "quest_entry",
                ..over("game_quest_source_requirement", "id", 8_000_001)
            },
            over("game_quest_cast_objective", "id", 8_000_001),
            over("game_quest_reward_item", "id", 8_000_001),
            over("game_quest_reward_choice", "id", 8_000_001),
            over("game_quest_acceptance", "quest_entry", 8_000_001),
            over("game_quest_availability", "quest_entry", 8_000_001),
            over("game_quest_no_spillover", "quest_entry", 8_000_001),
            over("game_quest_prerequisite", "id", 8_000_001),
            over("game_creature_quest", "id", 8_000_001),
            over("game_gameobject_quest", "id", 8_000_001),
            over("game_quest_reward_mail", "quest_entry", 8_000_001),
            over("game_mail_loot", "id", 8_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trainers_reimport_replaces_offers_races_and_prerequisites_including_package_offers() {
    reimport(
        "trainers",
        &[
            whole("game_trainer_greeting", "trainer_entry", 11_000_001),
            over("game_trainer_race", "trainer_entry", 11_000_001),
            over("game_trainer_prerequisite", "trainer_entry", 11_000_001),
            over("game_trainer_spell", "id", 11_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_casts_reimport_clears_flat_casts_of_source_creatures_and_keeps_those_of_operator_creatures() {
    let operator = u64::from(OPERATOR_TEMPLATE_ID_FLOOR);
    reimport(
        "casts",
        &[
            below(
                "game_creature_cast",
                "creature_entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            below_on(
                "game_creature_spell",
                "id",
                "creature_entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
        ],
        |bound| {
            Some(match bound.table {
                "game_creature_cast" => Row::new()
                    .with("creature_entry", operator)
                    .with("spell_id", 133u32),
                _ => Row::new()
                    .with("id", 1u64)
                    .with("creature_entry", operator)
                    .with("spell_id", 133u32)
                    .with("priority", 0u8)
                    .with("condition", 0u8)
                    .with("condition_value", 0u8),
            })
        },
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spellmeta_reimport_replaces_proc_events_below_spell_50_000_and_every_other_spellmeta_row() {
    reimport(
        "spellmeta",
        &[
            below("game_spell_proc_event", "spell_id", FIXTURE_SPELL_ID_FLOOR),
            over("game_spell_book_successor", "spell_id", 14_000_001),
            over("game_spell_chain", "spell_id", 14_000_001),
            over("game_spell_area", "id", 14_000_001),
            over("game_spell_cone", "spell_id", 14_000_001),
            over("game_spell_learn", "id", 14_000_001),
            over("game_enchant_proc_rate", "spell_id", 14_000_001),
            over("game_spell_enchant_charges", "spell_id", 14_000_001),
            over("game_spell_threat", "spell_id", 14_000_001),
            over("game_spell_script_target", "id", 14_000_001),
            over("game_spell_target_position", "spell_id", 14_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_ai_reimport_replaces_every_relay_row_package_texts_included() {
    reimport(
        "creature-ai",
        &[
            over("game_creature_ai_broadcast_text", "id", 17_000_001),
            over("game_creature_ai_summon", "id", 17_000_001),
            over("game_quest_event_requirement", "id", 17_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pets_reimport_replaces_every_table_of_the_pets_family() {
    reimport(
        "pets",
        &[
            over("game_creature_charm_spell", "id", 900_001),
            over("game_pet_create_spell", "creature_entry", 900_001),
            over("game_pet_level_stats", "id", 900_001),
            over("game_pet_name_part", "id", 900_001),
            over("game_pet_owner_aura", "id", 900_001),
            over("game_pet_teach_spell", "id", 900_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_reimport_replaces_source_creatures_and_keeps_every_row_of_an_operator_template() {
    reimport(
        "creatures",
        &[
            below(
                "game_creature_template",
                "entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            below("game_creature_defense", "entry", OPERATOR_TEMPLATE_ID_FLOOR),
            below_on(
                "game_creature_level_stats",
                "id",
                "entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            below_on(
                "game_creature_display",
                "id",
                "entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            below_on(
                "game_creature_equipment",
                "id",
                "entry",
                OPERATOR_TEMPLATE_ID_FLOOR,
            ),
            over("game_display_combat_reach", "display_id", 900_101),
            over("game_creature_script_waypoint", "id", 900_101),
            over("game_creature_waypoint", "id", 900_101),
            over("game_creature_population", "population_id", 900_101),
            over("game_creature_spawn_link", "source_guid", 900_101),
            over("game_creature_aggro_link", "source_guid", 900_101),
            over("game_creature_formation", "source_guid", 900_101),
            over("game_creature_population_member", "source_guid", 900_101),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_imported_unkillable_boss_survives_until_a_script_clears_the_floor() {
    const ENTRY: &str = "5090042";
    const LETHAL_SPELL: u32 = 5_150_501;
    let mut node = Standalone::start("world-import-unkillable-boss");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.assert_call("install_guid_range", &["0"]);
    let (loads, _) = unkillable_template("boss_jeklik", "");
    let shard = Shard::on(&node);
    shard.load(&shard.prepare_loads(&loads).unwrap()).unwrap();
    node.insert_row(
        "game_spell",
        &[
            ("spell_id", &LETHAL_SPELL),
            ("name", &"Lethal fixture"),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    node.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(LETHAL_SPELL, 0)),
            ("spell_id", &LETHAL_SPELL),
            ("effect_index", &0),
            ("kind", &E_DAMAGE),
            ("base_points", &1_000_000),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    node.assert_call("debug_spawn_player_entity", &["1"]);
    node.assert_call("debug_spawn_at_feet", &["1", ENTRY, "1.0"]);
    let boss = node.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {ENTRY}"
    ))[0]["guid"]
        .clone();

    node.assert_call("debug_cast_at", &["1", &LETHAL_SPELL.to_string(), &boss]);

    let rows = node.query_rows(&format!(
        "SELECT dead, health FROM game_world_entity WHERE guid = {boss}"
    ));
    assert_eq!(rows[0]["dead"], "false");
    assert_eq!(rows[0]["health"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gameobjects_reimport_replaces_every_template_and_pool_row() {
    reimport(
        "gameobjects",
        &[
            over("game_gameobject_template", "entry", 900_101),
            over("game_gameobject_trap", "entry", 900_101),
            over("game_meeting_stone", "entry", 900_101),
            over("game_gameobject_capture_point", "entry", 900_101),
            over("game_gameobject_ritual", "entry", 900_101),
            whole("game_gameobject_script_start", "entry", 900_101),
            whole("game_gameobject_visibility", "entry", 900_101),
            whole("game_gameobject_requirement", "go_guid", 900_101),
            whole("game_gameobject_sight", "go_guid", 900_101),
            whole("game_gameobject_summoned_spawn", "guid", 900_101),
            whole("game_gameobject_pool", "pool_id", 900_101),
            whole("game_gameobject_pool_member", "point_id", 900_101),
            whole("game_gameobject_pool_link", "pool_id", 900_101),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_events_reimport_replaces_every_game_event_row() {
    reimport(
        "events",
        &[
            whole("game_event", "event_entry", 900_101),
            whole("game_event_link", "link_id", 900_101),
            whole("game_event_pool", "pool_id", 900_101),
            whole("game_event_quest", "quest_entry", 900_101),
            whole("game_event_creature_data", "data_id", 900_101),
            whole("game_event_mail", "id", 900_101),
        ],
        none,
    );
}

/// Creature 620's seeded template as the Operator Content API takes a new creature's fields.
fn operator_creature_fields(node: &Standalone) -> serde_json::Value {
    let template = node
        .query_rows("SELECT * FROM game_creature_template WHERE entry = 620")
        .remove(0);
    let mut fields: serde_json::Map<String, serde_json::Value> = template
        .into_iter()
        .filter(|(column, _)| {
            ![
                "entry",
                "mechanic_immune_mask",
                "call_for_help_range",
                "school_immune_mask",
                "mana",
                "max_level_mana",
                "unit_class",
                "civilian",
                "racial_leader",
                "run_speed_rate",
                "walk_speed_rate",
                "totem_spell_id",
                "aggro_shortfall",
                "visibility_mod",
                "combat_ping",
                "force_raid_combat",
                "calls_guards",
                "training_dummy",
                "creator_loot",
                "no_owner_threat",
                "inhabit_type",
                "extra_flags",
                "xp_multiplier",
                "leash_range",
                "movement_type",
            ]
            .contains(&column.as_str())
        })
        .map(|(column, value)| {
            let value = if column == "name" || column == "subname" {
                serde_json::json!(value)
            } else {
                serde_json::from_str(&value).unwrap()
            };
            (column, value)
        })
        .collect();
    fields.insert("faction_template".into(), serde_json::json!(50909));
    fields.insert("max_level".into(), fields["level"].clone());
    fields.insert("max_level_health".into(), fields["health"].clone());
    serde_json::Value::Object(fields)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_operator_creature_authored_after_an_import_keeps_its_rows_through_a_reimport() {
    let mut node = Standalone::start("world-reimport-operator-creature");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.insert_row("game_faction_template", &[("id", &50909)]);
    // The creatures import replaces seeded creature 620, so its fields are read first.
    let fields = operator_creature_fields(&node);
    let mut loads = super::items_tests::sample_loads();
    loads.extend(
        world_sample_loads()
            .into_iter()
            .filter(|load| matches!(load.family, "creatures" | "loot" | "casts")),
    );
    let shard = Shard::on(&node);
    shard.load(&shard.prepare_loads(&loads).unwrap()).unwrap();
    let entry = OPERATOR_TEMPLATE_ID_FLOOR;
    let item = loads
        .iter()
        .find(|load| load.table == "game_item_template")
        .and_then(|load| load.rows.first())
        .map(|row| int(row.get("entry").unwrap()))
        .unwrap();
    let loot = serde_json::json!({"item_entry": item.parse::<u32>().unwrap(), "chance_bp": 7500, "min_count": 1, "count": 2, "group_id": 1, "quest_only": false, "condition_id": 0});
    let edits = serde_json::json!([
        {"createCreature": {"fields": fields}},
        {"setCreatureDisplays": {"entry": entry, "displays": [
            {"display_id": 100, "scale": 1.0, "weight": 1, "gender": 0, "bounding_radius": 0.5}
        ]}},
        {"setCreatureLoot": {"creature_entry": entry, "rows": [loot.clone()]}},
        {"setPickpocketLoot": {"creature_entry": entry, "rows": [loot]}},
        {"setCreatureSpells": {"creature_entry": entry, "spells": [
            {"spell_id": 133, "priority": 7, "condition": 0, "condition_value": 0}
        ]}},
        {"setCreatureCast": {"creature_entry": entry, "spell_id": {"some": 133}}}
    ]);
    node.assert_call("operator_apply_creature_edits", &[&edits.to_string()]);
    let tables = [
        ("game_creature_template", "entry"),
        ("game_creature_display", "entry"),
        ("game_creature_loot", "creature_entry"),
        ("game_pickpocket_loot", "creature_entry"),
        ("game_creature_spell", "creature_entry"),
        ("game_creature_cast", "creature_entry"),
    ];
    let authored = || {
        tables.map(|(table, column)| {
            node.query_rows(&format!("SELECT * FROM {table} WHERE {column} = {entry}"))
        })
    };
    let before = authored();
    for (rows, (table, _)) in before.iter().zip(tables) {
        assert_eq!(rows.len(), 1, "{table}");
    }
    let kept = |table: &str, column: &str| {
        node.query_rows(&format!(
            "SELECT id FROM {table} WHERE {column} >= {OPERATOR_TEMPLATE_ID_FLOOR}"
        ))
        .into_iter()
        .map(|row| row["id"].parse().unwrap())
        .collect::<Vec<u64>>()
    };
    super::require_kept_pickpocket_ids_clear(&loads, || {
        Ok(kept("game_pickpocket_loot", "creature_entry"))
    })
    .unwrap();
    super::vmangos_creatures::require_kept_display_ids_clear(&loads, || {
        Ok(kept("game_creature_display", "entry")
            .into_iter()
            .map(|id| (id, entry))
            .collect())
    })
    .unwrap();

    shard.load(&shard.prepare_loads(&loads).unwrap()).unwrap();

    assert_eq!(authored(), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gameobject_pool_reload_empties_the_members_and_links_until_they_reload() {
    let mut node = Standalone::start("world-reimport-pool-window");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.insert_row(
        "game_gameobject_pool_member",
        &[("point_id", &900_001u64), ("pool_id", &900u32)],
    );
    node.insert_row("game_gameobject_pool_link", &[("pool_id", &900u32)]);
    let pools: Vec<TableLoad> = world_sample_loads()
        .into_iter()
        .filter(|load| load.table == "game_gameobject_pool")
        .collect();
    let shard = Shard::on(&node);

    shard.load(&shard.prepare_loads(&pools).unwrap()).unwrap();

    for table in ["game_gameobject_pool_member", "game_gameobject_pool_link"] {
        assert!(
            node.query_rows(&format!("SELECT pool_id FROM {table}"))
                .is_empty(),
            "{table}"
        );
    }
    assert_eq!(
        node.query_rows("SELECT pool_id FROM game_gameobject_pool")
            .len(),
        pools[0].rows.len()
    );
}

/// A scoped table's bound: a stored row of `owned` is in the load's scope and replaced, one of
/// `kept` lies outside every listed scope and survives.
const fn scoped_on(
    table: &'static str,
    key: &'static str,
    column: &'static str,
    owned: u64,
    kept: u64,
    outside: Option<u64>,
) -> Bound {
    Bound {
        table,
        key,
        column,
        owned,
        kept: Some(kept),
        outside,
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_reimport_replaces_spells_below_50_000_the_curated_offers_and_the_forms_and_groups_it_names(
) {
    let floor = FIXTURE_SPELL_ID_FLOOR;
    let package_form = u64::from(lyracore_package_delta::ids::PACKAGE_FORM_ID_FLOOR);
    // The Module seeds fixture spells from 50,000, so a kept spell row sits above them.
    let past_fixtures = |table, key| Bound {
        table,
        key,
        column: key,
        owned: u64::from(floor) - 1,
        kept: Some(4_999_999),
        outside: Some(u64::from(floor)),
    };
    reimport(
        "spell",
        &[
            past_fixtures("game_spell", "spell_id"),
            below_on("game_spell_effect", "id", "spell_id", floor),
            below_on("game_spell_reagent", "id", "spell_id", floor),
            past_fixtures("game_creature_ai_spell_metadata", "spell_id"),
            past_fixtures("game_spell_tool", "spell_id"),
            past_fixtures("game_spell_follow_up", "spell_id"),
            below_on("game_spell_area_mode", "id", "spell_id", floor),
            below_on("game_spell_form", "id", "spell_id", floor),
            Bound {
                table: "game_trainer_spell",
                key: "id",
                column: "id",
                owned: 5_200_499,
                kept: Some(5_200_500),
                outside: Some(5_200_500),
            },
            Bound {
                table: "game_trainer_spell",
                key: "id",
                column: "id",
                owned: 5_200_001,
                kept: Some(5_199_999),
                outside: Some(5_199_999),
            },
            scoped_on(
                "game_form_spell",
                "id",
                "form_id",
                17,
                18,
                Some(package_form),
            ),
            scoped_on("game_spell_group", "id", "group_id", 1007, 1008, None),
        ],
        none,
    );
}

/// Loads `loads` on `node` and returns the stored keys of `table`, sorted.
fn load_and_list(node: &Standalone, loads: &[TableLoad], table: &str, key: &str) -> Vec<String> {
    let shard = Shard::on(node);
    shard.load(&shard.prepare_loads(loads).unwrap()).unwrap();
    let mut keys: Vec<String> = node
        .query_rows(&format!("SELECT {key} FROM {table}"))
        .into_iter()
        .map(|row| row[key].clone())
        .collect();
    keys.sort();
    keys
}

fn row_keys(load: &TableLoad, key: &str) -> Vec<String> {
    let mut keys: Vec<String> = load
        .rows
        .iter()
        .map(|row| int(row.get(key).unwrap()))
        .collect();
    keys.sort();
    keys
}

/// The refusal of `load` with its first row's `column` set to `value`.
fn refusal(node: &Standalone, load: &TableLoad, column: &'static str, value: Value) -> String {
    let shard = Shard::on(node);
    let row = load.rows[0].clone().set(column, value);
    let error = shard
        .prepare_loads(&[TableLoad {
            rows: vec![row],
            ..load.clone()
        }])
        .and_then(|batches| shard.load(&batches))
        .unwrap_err();
    format!("{error:#}")
}

fn family_samples(family: &str) -> Vec<TableLoad> {
    world_sample_loads()
        .into_iter()
        .filter(|load| load.family == family)
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_spawn_reimport_replaces_every_spawn_and_starts_each_from_the_realm_clock() {
    let mut node = Standalone::start("world-reimport-creature-spawns");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.assert_call("install_guid_range", &["0"]);
    let creatures = family_samples(lyracore_package_delta::CREATURE_FAMILY);
    let spawns = creatures
        .iter()
        .find(|load| load.table == "game_creature_spawn")
        .unwrap();
    load_and_list(&node, &creatures, "game_creature_spawn", "guid");
    node.assert_call(
        "operator_create_creature_spawn",
        &[
            "5090042",
            r#"{"map_id":0,"x":4.0,"y":0.0,"z":0.0,"orientation":0.0,"movement_type":0,"respawn_secs":60,"rest":null}"#,
        ],
    );
    assert_eq!(
        node.query_rows("SELECT guid FROM game_creature_spawn")
            .len(),
        spawns.rows.len() + 1
    );
    let guid = row_keys(spawns, "guid").remove(0);
    let scales = || {
        node.query_rows(&format!(
            "SELECT scale_x FROM game_world_entity WHERE guid = {guid}"
        ))
        .into_iter()
        .map(|row| row["scale_x"].clone())
        .collect::<Vec<_>>()
    };
    assert!(
        lyracore_test_support::poll_until(std::time::Duration::from_secs(30), || !scales()
            .is_empty()),
        "the imported spawn comes up"
    );
    // A creature the clear failed to despawn would keep this scale.
    node.assert_sql(&format!(
        "UPDATE game_world_entity SET scale_x = 3.5 WHERE guid = {guid}"
    ));

    let stored = load_and_list(
        &node,
        std::slice::from_ref(spawns),
        "game_creature_spawn",
        "guid",
    );

    assert_eq!(
        stored,
        row_keys(spawns, "guid"),
        "the authored spawn is gone"
    );
    assert_eq!(
        node.query_rows("SELECT map_id FROM game_creature_spawn_map")
            .len(),
        1
    );
    assert!(
        lyracore_test_support::poll_until(std::time::Duration::from_secs(30), || {
            scales().first().is_some_and(|scale| scale != "3.5")
        }),
        "the reimport despawns the creature and its reloaded spawn's timer starts now: {:?}",
        scales()
    );
    let text = refusal(&node, spawns, "respawn_at", Value::Int(1));
    assert!(
        text.contains("a world spawn names its runtime columns as zero"),
        "{text}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gameobject_reimport_replaces_every_placement_and_clears_picked_locks() {
    let mut node = Standalone::start("world-reimport-placements");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.assert_call("install_guid_range", &["0"]);
    let gameobjects = family_samples(lyracore_package_delta::GAMEOBJECT_FAMILY);
    let placements = gameobjects
        .iter()
        .find(|load| load.table == "game_gameobject")
        .unwrap();
    assert!(!placements.rows.is_empty());
    load_and_list(&node, &gameobjects, "game_gameobject", "guid");
    node.assert_call(
        "operator_create_gameobject",
        &[r#"{"template_entry":5090042,"map_id":0,"x":4.0,"y":0.0,"z":0.0,"orientation":0.0,"state":1,"rotation_0":0.0,"rotation_1":0.0,"rotation_2":0.0,"rotation_3":0.0}"#],
    );
    let static_guid = row_keys(placements, "guid").remove(0);
    node.insert_row("game_gameobject_unlocked", &[("go_guid", &static_guid)]);

    let stored = load_and_list(
        &node,
        std::slice::from_ref(placements),
        "game_gameobject",
        "guid",
    );

    assert_eq!(
        stored,
        row_keys(placements, "guid"),
        "the authored placement is gone"
    );
    assert!(node
        .query_rows("SELECT go_guid FROM game_gameobject_unlocked")
        .is_empty());
    let text = refusal(&node, placements, "despawned", Value::Bool(true));
    assert!(
        text.contains("a world placement names its runtime columns as zero"),
        "{text}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_model_reimport_replaces_every_model_and_refuses_an_invalid_one() {
    let mut node = Standalone::start("world-reimport-models");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    let models = crate::go_model::tests::sample_loads().remove(0);
    let old = TableLoad {
        rows: vec![models.rows[0].clone().set("entry", 5_090_043u32)],
        ..models.clone()
    };
    load_and_list(&node, &[old], "game_go_model", "entry");

    let stored = load_and_list(
        &node,
        std::slice::from_ref(&models),
        "game_go_model",
        "entry",
    );

    assert_eq!(stored, row_keys(&models, "entry"));
    let text = refusal(&node, &models, "blob", Value::Bytes(vec![0xff]));
    assert!(text.contains("invalid go_model blob"), "{text}");
}
