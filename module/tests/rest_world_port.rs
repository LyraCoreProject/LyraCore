mod support;

use support::{actor, number, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_port_keeps_rested_state_below_the_login_threshold() {
    let mut shard = Standalone::start("rest-world-port");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("UPDATE game_character SET rested_xp = 5, rest_state = 1 WHERE guid = 1");
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    // A seat would place the arrival. This Transfer names its destination.
    shard.insert_row(
        "game_transport_passenger",
        &[("character_guid", &1u64), ("transport_entry", &42u32)],
    );
    shard.assert_call(
        "begin_transfer",
        &[
            "1",
            &actor("1"),
            "1",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "false",
        ],
    );
    shard.assert_call("import_character", &["1"]);
    shard.assert_call("finish_transfer", &["1", &actor("1")]);

    shard.assert_call("gw_player_world_port", &["1", &actor("1")]);

    let character =
        &shard.query_rows("SELECT rest_state, rested_xp FROM game_character WHERE guid = 1")[0];
    assert_eq!(character["rest_state"], "1");
    assert_eq!(character["rested_xp"], "5");
    let entity =
        &shard.query_rows("SELECT player_bytes_2 FROM game_world_entity WHERE guid = 1")[0];
    assert_eq!(entity["player_bytes_2"].parse::<u32>().unwrap() >> 24, 1);
    assert_eq!(
        shard.query_rows("SELECT map_id FROM game_world_entity WHERE guid = 1")[0]["map_id"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn first_login_credits_time_since_creation() {
    let mut shard = Standalone::start("first-login-rest");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call(
        "create_character",
        &["1", "\"Sleeper\"", "2", "1", "0", "0", "0", "0", "0", "0"],
    );
    let query = "SELECT guid, last_logout_micros, saved_at_micros FROM game_character \
        WHERE name = 'Sleeper'";
    let saved = &shard.query_rows(query)[0];
    let created = number::<u64>(saved, "last_logout_micros");
    assert!(created > 0);
    assert_eq!(number::<u64>(saved, "saved_at_micros"), created);
    let guid = &saved["guid"];
    let login = created + 32 * 3600 * 1_000_000;
    shard.assert_call("debug_start_virtual_clock", &[&login.to_string()]);
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    shard.assert_call("gw_player_login", &["1", &actor(guid)]);
    let logged_in = &shard.query_rows(&format!(
        "SELECT rested_xp, last_logout_micros, saved_at_micros FROM game_character \
         WHERE guid = {guid}"
    ))[0];
    // Level 1 requires 400 XP. Outside an inn, 32 hours earns 2.5% of that.
    assert_eq!(logged_in["rested_xp"], "10");
    assert_eq!(logged_in["last_logout_micros"], "0");
    assert_eq!(number::<u64>(logged_in, "saved_at_micros"), login);

    // An hour of rest in an inn is due. A restart counts on from the save, so the credit moves it.
    let entered = login - 3_600_000_000;
    shard.assert_sql(&format!(
        "UPDATE game_character SET resting = true, rested_since_micros = {entered} \
         WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET resting = true WHERE guid = {guid}"
    ));
    for _ in 0..20 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    let rested = &shard.query_rows(&format!(
        "SELECT rested_xp, rested_since_micros, saved_at_micros FROM game_character \
         WHERE guid = {guid}"
    ))[0];
    assert!(number::<u32>(rested, "rested_xp") > 10);
    assert!(number::<u64>(rested, "rested_since_micros") > entered);
    assert!(number::<u64>(rested, "saved_at_micros") > login);
}
