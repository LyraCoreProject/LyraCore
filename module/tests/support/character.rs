use lyracore_test_support::{ReducerConnection, Standalone};
use serde_json::json;

use super::number;

pub fn provision_test_account(shard: &Standalone, database: &str, username: &str) -> String {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call_database(
        database,
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    shard.query_database_rows(
        database,
        &format!("SELECT id FROM game_account WHERE username = '{username}'"),
    )[0]["id"]
        .clone()
}

pub fn create_warrior(shard: &Standalone, account: &str, name: &str, race: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
            &format!("\"{name}\""),
            race,
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

pub fn enter_test_character(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection
}
