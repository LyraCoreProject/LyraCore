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
    let (guid, first) = enter_viewer(&shard, "Traveler");
    let played = || {
        let rows = shard.query_rows(&format!(
            "SELECT played_total_secs FROM game_character WHERE guid = {guid}"
        ));
        number::<u32>(&rows[0], "played_total_secs")
    };
    let initial = played();
    shard.assert_call("debug_advance_virtual_clock", &["3000000"]);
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
    shard.assert_call("debug_advance_virtual_clock", &["2000000"]);
    let mut second = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    second.call("native_world_open", json!([42])).unwrap();
    second
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    assert!(!waiting());
    assert_eq!(played(), initial + 5);
}
