mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::Standalone;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_level_cap_keeps_excess_xp_and_preserves_rested_xp_on_later_kills() {
    let mut standalone = Standalone::start("xp-cap");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_seed_scenario_fixtures", &[]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    standalone.assert_call("debug_set_level", &["1", "59"]);
    standalone.assert_sql("UPDATE game_world_entity SET xp = 209799 WHERE guid = 1");

    grant_xp(&standalone, 1_000_000);
    assert_capped(&standalone);

    grant_xp(&standalone, 25);
    assert_capped(&standalone);

    standalone.assert_sql("UPDATE game_character SET rested_xp = 1000 WHERE guid = 1");
    standalone.assert_sql(&format!(
        "DELETE FROM game_creature_spawn WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    standalone.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    standalone.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let creatures = standalone.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(creatures.len(), 1, "the kill target must be unique");
    let creature = &creatures[0]["guid"];
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {creature}"
    ));
    standalone.insert_row(
        "game_creature_quest_tap",
        &[("creature_guid", &creature), ("character_guid", &1)],
    );
    standalone.assert_call("debug_kill_nearest", &["1", &TEST_WOLF_ENTRY.to_string()]);

    assert_capped(&standalone);
    let character = standalone.query_rows("SELECT rested_xp FROM game_character WHERE guid = 1");
    assert_eq!(character[0]["rested_xp"], "1000");
    let corpse = standalone.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {creature}"
    ));
    assert_eq!(corpse[0]["dead"], "true");
}

fn grant_xp(standalone: &Standalone, amount: u32) {
    let source = serde_json::to_string(&format!("grant_xp(event.actor, {amount})")).unwrap();
    standalone.assert_call(
        "debug_run_runtime_script",
        &["\"fixture.xp-cap\"", "\"on_kill\"", &source, "1", "0"],
    );
}

fn assert_capped(standalone: &Standalone) {
    let entity = standalone
        .query_rows("SELECT level, xp, next_level_xp FROM game_world_entity WHERE guid = 1");
    assert_eq!(entity[0]["level"], "60");
    // Only one point of the initial million is needed to reach level 60.
    assert_eq!(entity[0]["xp"], "999999");
    assert_eq!(entity[0]["next_level_xp"], "0");
    let character = standalone.query_rows("SELECT level FROM game_character WHERE guid = 1");
    assert_eq!(character[0]["level"], "60");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trial_xp_stops_at_twenty_until_verification_or_staff_access() {
    let mut shard = Standalone::start("trial-xp");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("set_gm_level", &[r#""Tester""#, "0"]);
    shard.assert_call("debug_set_level", &["1", "20"]);
    shard.assert_sql("UPDATE game_world_entity SET xp = 0 WHERE guid = 1");
    let xp =
        || shard.query_rows("SELECT xp FROM game_world_entity WHERE guid = 1")[0]["xp"].clone();
    let id = shard.query_rows("SELECT account_id FROM game_character WHERE guid = 1")[0]
        ["account_id"]
        .clone();
    grant_xp(&shard, 10);
    assert_eq!(xp(), "10");
    shard.assert_call("set_restrict_unverified_accounts", &["true"]);
    grant_xp(&shard, 10);
    assert_eq!(xp(), "10");
    shard.assert_call("set_account_verified", &[&id, "true"]);
    grant_xp(&shard, 10);
    assert_eq!(xp(), "20");
    shard.assert_call("set_account_verified", &[&id, "false"]);
    shard.assert_call("set_gm_level", &[r#""Tester""#, "1"]);
    grant_xp(&shard, 10);
    assert_eq!(xp(), "30");
}
