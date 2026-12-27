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
        condition_id: 0,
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
    shard_with_loot_on(Standalone::start(name))
}

fn shard_with_loot_on(mut shard: Standalone) -> Standalone {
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
    let shard = shard_with_loot_on(Standalone::start_for_strangers("load-rows-operator"));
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
        range_index: 0,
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

fn scoped_call(
    shard: &Standalone,
    table: &str,
    scopes: &[u64],
    rows: &[(u32, u32)],
) -> std::process::Output {
    let rows = bsatn::to_vec(&rows.to_vec()).unwrap();
    let args = [
        "\"spell\"".to_string(),
        format!("{table:?}"),
        format!("{{\"scoped\":{scopes:?}}}"),
        format!("\"{}\"", hex(&rows)),
    ];
    shard.call("load_rows", &args.each_ref().map(String::as_str))
}

fn follow_ups(shard: &Standalone) -> Vec<(String, String)> {
    let mut rows: Vec<_> = shard
        .query_rows("SELECT spell_id, follow_up_spell_id FROM game_spell_follow_up")
        .into_iter()
        .map(|row| (row["spell_id"].clone(), row["follow_up_spell_id"].clone()))
        .collect();
    rows.sort();
    rows
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scoped_load_replaces_only_its_listed_scopes_and_refuses_a_row_outside_them() {
    let mut shard = Standalone::start("load-rows-scoped");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("DELETE FROM game_spell_follow_up");
    for (spell, follow_up) in [(10u32, 1u32), (20, 2), (60_000, 3)] {
        shard.insert_row(
            "game_spell_follow_up",
            &[("spell_id", &spell), ("follow_up_spell_id", &follow_up)],
        );
    }

    let output = scoped_call(&shard, "game_spell_follow_up", &[10, 60_000], &[(10, 7)]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        follow_ups(&shard),
        [("10", "7"), ("20", "2"), ("60000", "3")].map(|(a, b)| (a.to_string(), b.to_string())),
        "spell 20 is not listed and spell 60,000 lies past the family's spells"
    );

    for (table, scopes, rows, refusal) in [
        (
            "game_spell_follow_up",
            &[10u64][..],
            &[(20u32, 8u32)][..],
            "`game_spell_follow_up` row 20: lies outside the scopes its load lists",
        ),
        (
            "game_spell_follow_up",
            &[60_000][..],
            &[(60_000, 8)][..],
            "`game_spell_follow_up` row 60000: lies outside the rows a base import owns",
        ),
    ] {
        let output = scoped_call(&shard, table, scopes, rows);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(text.contains(refusal), "{text}");
    }
    let rows = bsatn::to_vec(&Vec::<CreatureLoot>::new()).unwrap();
    let args = [
        "\"items\"".to_string(),
        "\"game_creature_loot\"".to_string(),
        "{\"scoped\":[1]}".to_string(),
        format!("\"{}\"", hex(&rows)),
    ];
    let output = shard.call("load_rows", &args.each_ref().map(String::as_str));
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("`game_creature_loot` takes no scoped load"),
        "{text}"
    );
    assert_eq!(follow_ups(&shard).len(), 3);

    shard.insert_row(
        "game_spell_group",
        &[
            ("id", &9_000_001u64),
            ("group_id", &1062u32),
            ("spell_id", &9884u32),
        ],
    );
    let groups = shard.query_rows("SELECT id FROM game_spell_group").len();
    for table in [
        "game_form",
        "game_form_spell",
        "game_spell_group",
        "game_spell_group_rule",
    ] {
        let text = call(&shard, "spell", table, "clear", &0u32.to_le_bytes());
        assert!(
            text.contains(&format!("`{table}` takes no clear")),
            "{text}"
        );
    }
    assert_eq!(
        shard.query_rows("SELECT id FROM game_spell_group").len(),
        groups
    );
}
