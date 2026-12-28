mod support;

use lyracore_package_delta::packed_race_class_id;
use lyracore_protocol::messages::vanilla::Race;
use serde_json::json;
use support::{actor, number, Row, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn new_characters_know_the_starting_taxi_nodes_of_their_race() {
    let shard = start("starting-taxi-nodes");
    for (name, race, expected) in [
        ("Alden", Race::Human, &[2][..]),
        ("Gorak", Race::Orc, &[23]),
        ("Thrain", Race::Dwarf, &[6]),
        ("Lethar", Race::NightElf, &[26, 27]),
        ("Vesper", Race::Undead, &[11]),
        ("Garren", Race::Tauren, &[22]),
        ("Quillen", Race::Gnome, &[6]),
        ("Zarek", Race::Troll, &[23]),
    ] {
        let guid = create(&shard, name, race);
        assert_eq!(node_ids(&known(&shard, &guid)), expected, "{race:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn existing_characters_gain_missing_starting_taxi_nodes_once_at_login() {
    let shard = start("starting-taxi-nodes-upgrade");
    let guid = create(&shard, "Lethar", Race::NightElf);
    shard.assert_sql(&format!(
        "DELETE FROM game_character_taxi_node WHERE character_guid = {guid}"
    ));
    for node in [26, 44] {
        shard.insert_row(
            "game_character_taxi_node",
            &[("character_guid", &guid), ("node_id", &node)],
        );
    }
    let before = known(&shard, &guid);
    let session_key = json!(vec![7u8; 40]).to_string();
    shard.assert_call(
        "establish_session",
        &["1", &session_key, r#"{"__identity__":"0x1"}"#],
    );

    let login = || shard.assert_call("gw_player_login", &["1", &actor(&guid)]);
    login();
    let after = known(&shard, &guid);
    assert_eq!(node_ids(&after), [26, 27, 44]);
    assert!(before.iter().all(|node| after.contains(node)));

    shard.assert_call("debug_logout_character", &[&guid]);
    login();
    assert_eq!(known(&shard, &guid), after);
}

fn start(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn create(shard: &Standalone, name: &str, race: Race) -> String {
    let warrior = 1;
    let race = race.as_int();
    if race != Race::Human.as_int() {
        shard.insert_row(
            "game_start_position",
            &[
                ("race_class", &packed_race_class_id(race, warrior)),
                ("race", &race),
                ("class", &warrior),
            ],
        );
    }
    shard.assert_call(
        "create_character",
        &[
            "1",
            &json!(name).to_string(),
            &race.to_string(),
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .clone()
}

fn known(shard: &Standalone, guid: &str) -> Vec<Row> {
    let mut rows = shard.query_rows(&format!(
        "SELECT id, node_id FROM game_character_taxi_node WHERE character_guid = {guid}"
    ));
    rows.sort_unstable_by_key(|row| number::<u32>(row, "node_id"));
    rows
}

fn node_ids(rows: &[Row]) -> Vec<u32> {
    rows.iter().map(|row| number(row, "node_id")).collect()
}
