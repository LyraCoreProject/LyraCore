mod support;

use lyracore_module::{CreatureLoot, CreatureSpellList, CreatureSpellListSlot, StartItem};
use spacetimedb::sats::bsatn;
use support::Standalone;

const OPERATOR_ENTRY: u32 = 5_200_500;

fn loot(id: u64, creature_entry: u32, item_entry: u32) -> CreatureLoot {
    CreatureLoot {
        id,
        creature_entry,
        item_entry,
        chance_bp: 10_000,
        count: 1,
        group_id: 0,
        quest_only: false,
        min_count: 1,
        event_entry: 0,
        event_reversed: false,
        equal_chance: false,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn args(family: &str, table: &str, mode: &str, rows: &[u8]) -> [String; 4] {
    [
        format!("{family:?}"),
        format!("{table:?}"),
        format!("{{\"{mode}\":[]}}"),
        format!("\"{}\"", hex(rows)),
    ]
}

fn call(shard: &Standalone, family: &str, table: &str, mode: &str, rows: &[u8]) -> String {
    let args = args(family, table, mode, rows);
    let output = shard.call("load_rows", &args.each_ref().map(String::as_str));
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn load(shard: &Standalone, mode: &str, rows: Vec<CreatureLoot>) {
    let rows = bsatn::to_vec(&rows).unwrap();
    let args = args("items", "game_creature_loot", mode, &rows);
    shard.assert_call("load_rows", &args.each_ref().map(String::as_str));
}

fn loot_ids(shard: &Standalone) -> Vec<String> {
    let mut ids: Vec<String> = shard
        .query_rows("SELECT id FROM game_creature_loot")
        .into_iter()
        .map(|row| row["id"].clone())
        .collect();
    ids.sort();
    ids
}

fn shard_with_loot(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("DELETE FROM game_creature_loot");
    for (id, creature, item) in [
        (1, 100, 25),
        (2, 100, OPERATOR_ENTRY),
        (3, OPERATOR_ENTRY, 25),
    ] {
        shard.insert_row(
            "game_creature_loot",
            &[
                ("id", &id),
                ("creature_entry", &creature),
                ("item_entry", &item),
                ("chance_bp", &10_000),
                ("count", &1),
                ("group_id", &0),
            ],
        );
    }
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_clear_reloads_the_base_rows_and_keeps_rows_that_name_an_operator_template() {
    let shard = shard_with_loot("load-rows-clear");

    load(&shard, "clear", vec![loot(10, 100, 26)]);
    load(&shard, "insert", vec![loot(11, 101, 27), loot(12, 101, 28)]);

    assert_eq!(loot_ids(&shard), ["10", "11", "12", "2", "3"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_batch_leaves_the_table_as_it_was() {
    let shard = shard_with_loot("load-rows-refusals");
    let base = bsatn::to_vec(&vec![loot(10, 100, 26)]).unwrap();
    let mut trailing = base.clone();
    trailing.push(0);
    let operator_row = bsatn::to_vec(&vec![loot(10, 100, OPERATOR_ENTRY)]).unwrap();
    let duplicate = bsatn::to_vec(&vec![loot(1, 100, 26)]).unwrap();

    for (family, table, mode, rows, refusal) in [
        (
            "items",
            "game_creature_loot",
            "clear",
            &trailing,
            "1 bytes follow the last row",
        ),
        (
            "items",
            "game_creature_loot",
            "clear",
            &operator_row,
            "`game_creature_loot` row 10: lies outside the rows a base import owns",
        ),
        (
            "loot",
            "game_creature_loot",
            "clear",
            &base,
            "`game_creature_loot` is not a table the `loot` Import Family loads",
        ),
        (
            "items",
            "game_item_instance",
            "clear",
            &base,
            "`game_item_instance` is not a table the `items` Import Family loads",
        ),
        (
            "items",
            "game_creature_loot",
            "insert",
            &duplicate,
            "`game_creature_loot` row 1: insertion error on table `game_creature_loot`:duplicate unique column",
        ),
        (
            "items",
            "game_vendor_stock",
            "clear",
            &bsatn::to_vec(&Vec::<u8>::new()).unwrap(),
            "`game_vendor_stock` is not a table the `items` Import Family loads",
        ),
    ] {
        let output = call(&shard, family, table, mode, rows);
        assert!(
            output.contains(refusal),
            "{family} {table} {mode}: {output}"
        );
        assert_eq!(loot_ids(&shard), ["1", "2", "3"], "{refusal}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_operator_loads_rows() {
    let shard = shard_with_loot("load-rows-operator");
    let rows = bsatn::to_vec(&vec![loot(10, 100, 26)]).unwrap();
    let args = args("items", "game_creature_loot", "clear", &rows);

    let output = shard.call_anonymous("load_rows", &args.each_ref().map(String::as_str));

    assert!(!output.status.success());
    assert_eq!(loot_ids(&shard), ["1", "2", "3"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_vendor_offer_clear_restarts_every_vendors_stock() {
    let shard = shard_with_loot("load-rows-vendor-stock");
    for (key, vendor_guid) in [(7u128, 100u64), (8, u64::from(OPERATOR_ENTRY))] {
        shard.insert_row(
            "game_vendor_stock",
            &[
                ("key", &key),
                ("vendor_guid", &vendor_guid),
                ("count", &1),
                ("last_increment_seconds", &0),
                ("restock_seconds", &60),
            ],
        );
    }
    let no_offers = bsatn::to_vec(&Vec::<u8>::new()).unwrap();

    let offers = |mode| args("items", "game_npc_vendor", mode, &no_offers);

    shard.assert_call(
        "load_rows",
        &offers("insert").each_ref().map(String::as_str),
    );
    assert_eq!(
        shard.query_rows("SELECT key FROM game_vendor_stock").len(),
        2
    );
    shard.assert_call("load_rows", &offers("clear").each_ref().map(String::as_str));

    assert!(shard
        .query_rows("SELECT key FROM game_vendor_stock")
        .is_empty());
}

fn start_item(id: u64) -> StartItem {
    StartItem {
        id,
        race_class: 257,
        item_entry: 25,
        count: 1,
    }
}

fn start_item_ids(shard: &Standalone) -> Vec<u64> {
    let mut ids: Vec<u64> = shard
        .query_rows("SELECT id FROM game_start_item")
        .into_iter()
        .map(|row| row["id"].parse().unwrap())
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_dbc_and_globals_families_each_reload_only_their_slice_of_start_items() {
    let mut shard = Standalone::start("load-rows-start-items");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("DELETE FROM game_start_item");
    for id in [5u64, 1_000_005] {
        shard.insert_row(
            "game_start_item",
            &[("id", &id), ("race_class", &257), ("item_entry", &25)],
        );
    }
    let load = |family: &str, mode: &str, ids: &[u64]| {
        let rows = bsatn::to_vec(&ids.iter().copied().map(start_item).collect::<Vec<_>>()).unwrap();
        call(&shard, family, "game_start_item", mode, &rows)
    };

    load("dbc", "clear", &[6]);
    assert_eq!(start_item_ids(&shard), [6, 1_000_005]);
    load("globals", "clear", &[1_000_007]);
    assert_eq!(start_item_ids(&shard), [6, 1_000_007]);

    for (family, id) in [("dbc", 1_000_009u64), ("globals", 7)] {
        let output = load(family, "insert", &[id]);
        assert!(
            output.contains(&format!(
                "`game_start_item` row {id}: lies outside the rows a base import owns"
            )),
            "{family}: {output}"
        );
    }
    assert_eq!(start_item_ids(&shard), [6, 1_000_007]);
}

fn list_slot(list_id: u32, slot: u8) -> CreatureSpellListSlot {
    CreatureSpellListSlot {
        id: u64::from(list_id) * 8 + u64::from(slot) - 1,
        list_id,
        slot,
        spell_id: 133,
        probability: 100,
        cast_target: 1,
        target_param_1: 0,
        target_param_2: 0,
        cast_flags: 8,
        initial_min_ms: 0,
        initial_max_ms: 0,
        repeat_min_ms: 2_000,
        repeat_max_ms: 2_000,
        script_id: 0,
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_casts_clear_reloads_every_spell_list_row() {
    let mut shard = Standalone::start("load-rows-spell-lists");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let load = |table: &str, mode: &str, rows: Vec<u8>| {
        let args = args("casts", table, mode, &rows);
        shard.assert_call("load_rows", &args.each_ref().map(String::as_str));
    };
    let slots = |rows: Vec<CreatureSpellListSlot>| bsatn::to_vec(&rows).unwrap();
    let links = |rows: Vec<CreatureSpellList>| bsatn::to_vec(&rows).unwrap();
    let link = |creature_entry, list_id| CreatureSpellList {
        creature_entry,
        list_id,
    };

    load(
        "game_creature_spell_list_slot",
        "clear",
        slots(vec![list_slot(4760, 1), list_slot(4760, 2)]),
    );
    load(
        "game_creature_spell_list_slot",
        "insert",
        slots(vec![list_slot(5890, 1)]),
    );
    load(
        "game_creature_spell_list",
        "clear",
        links(vec![link(476, 4760), link(589, 5890)]),
    );
    load(
        "game_creature_spell_list_slot",
        "clear",
        slots(vec![list_slot(4740, 3)]),
    );
    load(
        "game_creature_spell_list",
        "clear",
        links(vec![link(OPERATOR_ENTRY, 4740)]),
    );

    let stored_slots =
        shard.query_rows("SELECT id, list_id, slot FROM game_creature_spell_list_slot");
    assert_eq!(stored_slots.len(), 1, "{stored_slots:?}");
    assert_eq!(
        (
            stored_slots[0]["id"].as_str(),
            stored_slots[0]["list_id"].as_str(),
            stored_slots[0]["slot"].as_str()
        ),
        ("37922", "4740", "3")
    );
    let stored_links =
        shard.query_rows("SELECT creature_entry, list_id FROM game_creature_spell_list");
    assert_eq!(stored_links.len(), 1, "{stored_links:?}");
    assert_eq!(
        stored_links[0]["creature_entry"],
        OPERATOR_ENTRY.to_string()
    );
}
