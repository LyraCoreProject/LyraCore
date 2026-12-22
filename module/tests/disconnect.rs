mod support;

use std::time::Duration;

use serde_json::json;
use support::{enter_viewer, number, poll_until, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn reconnect_counts_time_before_and_during_disconnect_once() {
    let mut shard = Standalone::start("disconnect-played-time");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let (guid, mut first) = enter_viewer(&shard, "Traveler");
    let played = || {
        let rows = shard.query_rows(&format!(
            "SELECT played_total_secs FROM game_character WHERE guid = {guid}"
        ));
        number::<u32>(&rows[0], "played_total_secs")
    };
    let initial = played();
    for _ in 0..60 {
        first
            .call("debug_advance_virtual_clock", json!([50000]))
            .unwrap();
    }
    drop(first);
    let waiting = || {
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_disconnected_character WHERE character_guid = {guid}"
            ))
            .is_empty()
    };
    assert!(poll_until(Duration::from_secs(5), waiting));
    assert_eq!(played(), initial + 3);
    let mut clock = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    for _ in 0..40 {
        clock
            .call("debug_advance_virtual_clock", json!([50000]))
            .unwrap();
    }
    let mut second = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    second.call("native_world_open", json!([42])).unwrap();
    second
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    assert!(!waiting());
    assert_eq!(played(), initial + 5);
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_change_to_what_a_character_owns_saves_the_whole_character() {
    let mut shard = Standalone::start("disconnect-whole-save");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let (guid, _connection) = enter_viewer(&shard, "Saver");
    let saved = || {
        shard
            .query_rows(&format!(
                "SELECT money, health, saved_at_micros FROM game_character WHERE guid = {guid}"
            ))
            .remove(0)
    };
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 7 WHERE guid = {guid}"
    ));
    assert_ne!(saved()["health"], "7");

    shard.assert_call("debug_set_money", &[&guid.to_string(), "123"]);

    let saved = saved();
    assert_eq!(saved["money"], "123");
    assert_eq!(saved["health"], "7", "the health beside that money");
    assert_eq!(saved["saved_at_micros"], "1800000000000000");
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn abandoned_return_to_selection_stops_the_account_clock() {
    let (shard, socket) = return_to_selection("disconnect-return");
    drop(socket);
    assert!(poll_until(Duration::from_secs(5), || shard
        .query_rows("SELECT connection_id FROM game_native_handoff")
        .is_empty()));
    let rows = shard.query_rows("SELECT * FROM game_account_play_time");
    assert_eq!(rows[0]["online"], "false");
    assert_eq!(number::<u64>(&rows[0], "played_secs"), 17);
}

/// `client_disconnected` for the connection of the last run finds nothing to settle.
#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_restart_ends_a_handoff_that_waits_for_its_connection() {
    let (shard, _socket) = return_to_selection("disconnect-restart");
    shard.start_shard_again();
    assert!(shard
        .query_rows("SELECT connection_id FROM game_native_handoff")
        .is_empty());
    let rows = shard.query_rows("SELECT * FROM game_account_play_time");
    assert_eq!(rows[0]["online"], "false");
    assert_eq!(number::<u64>(&rows[0], "played_secs"), 12);
}

/// The World Session of an Account that has played for 12 seconds, and 5 more at `since_secs`, waits
/// for the socket.
fn return_to_selection(name: &str) -> (Standalone, support::ReducerConnection) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let credentials = serde_json::to_string(&[0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"TRAVELER\"", &credentials, &credentials],
    );

    let socket = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    let id = socket.connection_id();
    shard.assert_call(
        "debug_native_expect_handoff",
        &[
            &format!(r#"{{"__connection_id__":{id}}}"#),
            "0",
            "\"TRAVELER\"",
            "0",
            "[]",
        ],
    );
    let handoffs = shard.query_rows("SELECT account_id FROM game_native_handoff");
    let account = number::<u64>(&handoffs[0], "account_id");
    shard.insert_row(
        "game_account_play_time",
        &[
            ("account_id", &account),
            ("played_secs", &12u64),
            ("since_secs", &1799999995u64),
            ("online", &true),
            ("next_secs", &u64::MAX),
        ],
    );
    (shard, socket)
}
