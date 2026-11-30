mod support;

use lyracore_module::CreatureLoot;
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
            "lies outside the rows a base import owns",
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
            "game_creature_loot",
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
