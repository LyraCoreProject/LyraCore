//! A reimport of each world Import Family over stored rows on both sides of each table's bound.

use lyracore_package_delta::ids::{
    CURATED_RESERVED_ID_FLOOR, FIXTURE_SPELL_ID_FLOOR, OPERATOR_TEMPLATE_ID_FLOOR,
};
use lyracore_test_support::Standalone;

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
}

const fn over(table: &'static str, key: &'static str, owned: u64) -> Bound {
    Bound {
        table,
        key,
        column: key,
        owned,
        kept: None,
    }
}

const fn below(table: &'static str, key: &'static str, floor: u32) -> Bound {
    Bound {
        table,
        key,
        column: key,
        owned: floor as u64 - 1,
        kept: Some(floor as u64),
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
    if bound.column == bound.key {
        node.insert_row(bound.table, &[(bound.key, &value)]);
    } else {
        node.insert_row(bound.table, &[(bound.key, &key), (bound.column, &value)]);
    }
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

        let past = bound.kept.unwrap_or(0);
        let row = load
            .rows
            .first()
            .map(|row| row.clone().set(bound.column, past))
            .or_else(|| outside(bound))
            .unwrap();
        let refusal = shard
            .prepare_loads(&[TableLoad::new(load.family, load.table, vec![row])])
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
            over("game_quest_flags", "quest_entry", 8_000_001),
            over("game_quest_emote", "quest_entry", 8_000_001),
            over("game_quest_objective", "id", 8_000_001),
            over("game_quest_cast_objective", "id", 8_000_001),
            over("game_quest_reward_item", "id", 8_000_001),
            over("game_quest_reward_choice", "id", 8_000_001),
            over("game_quest_availability", "quest_entry", 8_000_001),
            over("game_quest_prerequisite", "id", 8_000_001),
            over("game_creature_quest", "id", 8_000_001),
            over("game_gameobject_quest", "id", 8_000_001),
            over("game_quest_reward_mail", "quest_entry", 8_000_001),
            over("game_mail_loot", "mail_template_id", 8_000_001),
        ],
        none,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trainers_reimport_replaces_every_offer_package_offers_included() {
    reimport(
        "trainers",
        &[over("game_trainer_spell", "id", 11_000_001)],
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
            over("game_spell_chain", "spell_id", 14_000_001),
            over("game_spell_learn", "id", 14_000_001),
            over("game_enchant_proc_rate", "spell_id", 14_000_001),
            over("game_spell_enchant_charges", "spell_id", 14_000_001),
            over("game_spell_threat", "spell_id", 14_000_001),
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
fn a_pets_reimport_replaces_every_pet_create_spell_and_level_stat() {
    reimport(
        "pets",
        &[
            over("game_pet_create_spell", "creature_entry", 900_001),
            over("game_pet_level_stats", "id", 900_001),
        ],
        none,
    );
}
