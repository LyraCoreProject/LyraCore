mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::Standalone;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn setting_level_updates_learned_skill_caps_in_the_open_session() {
    use lyracore_protocol::codec::update_mask::idx;
    use serde_json::json;
    use support::{enter_viewer, number, object_updates};

    let mut shard = Standalone::start("level-skills");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let (guid, mut client) = enter_viewer(&shard, "Learner");
    let connection = client.connection_id();
    client.call("debug_set_level", json!([guid, 4])).unwrap();

    // Locate the packed current/maximum word for each skill in this session's slot order.
    let mut skills = Vec::new();
    for (line, current) in [(173, 13u64), (95, 17)] {
        let learned = client
            .call("debug_set_skill", json!([guid, line, current]))
            .unwrap();
        let updates = object_updates(learned.packets(), connection, guid);
        let field = (0..idx::SKILL_SLOTS)
            .map(|slot| format!("field_{}", idx::PLAYER_SKILL_INFO_1_1 + 3 * slot + 1))
            .find(|key| {
                updates.iter().any(|(kind, fields)| {
                    *kind == 0 && fields.get(key) == Some(&((20 << 16) | current))
                })
            })
            .expect("learning Daggers or Defense sends its rank and cap");
        skills.push((line, current, field));
    }

    for (level, cap, points) in [(14, 70u64, 5), (4, 20, 0)] {
        let changed = client
            .call("debug_set_level", json!([guid, level]))
            .unwrap();
        let updates = object_updates(changed.packets(), connection, guid);
        let talent_field = format!("field_{}", idx::PLAYER_CHARACTER_POINTS1);
        assert!(updates
            .iter()
            .any(|(kind, fields)| { *kind == 0 && fields.get(&talent_field) == Some(&points) }));
        for (line, current, field) in &skills {
            let rows = shard.query_rows(&format!(
                "SELECT current, max_rank FROM game_player_skill WHERE character_guid = {guid} AND skill_line = {line}"
            ));
            assert_eq!(number::<u64>(&rows[0], "current"), *current);
            assert_eq!(number::<u64>(&rows[0], "max_rank"), cap);
            let sent = updates
                .iter()
                .rev()
                .filter(|(kind, _)| *kind == 0)
                .find_map(|(_, fields)| fields.get(field).copied());
            assert_eq!(
                sent,
                Some((cap << 16) | *current),
                "skill {line} at level {level}"
            );
        }
    }
}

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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn play_warnings_change_the_next_xp_award_once_per_boundary() {
    let mut shard = Standalone::start("play-time-xp");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", serde_json::json!([42]))
        .unwrap();
    wire.call("debug_native_enter_world", serde_json::json!([1]))
        .unwrap();
    shard.assert_call("set_limit_play_time", &["true"]);
    shard.assert_sql("UPDATE game_world_entity SET xp = 0 WHERE guid = 1");
    let xp =
        || shard.query_rows("SELECT xp FROM game_world_entity WHERE guid = 1")[0]["xp"].clone();
    let mut tick = || {
        shard.assert_call("tick_creatures", &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":100000}},"instance_id":18446744073709551615}"#]);
        wire.call(
            "native_world_receive",
            serde_json::json!([0x1dc, vec![0u8; 8]]),
        )
        .unwrap();
        wire.drain_packets()
            .into_iter()
            .filter(|p| p.opcode == Some(757))
            .map(|p| p.body)
            .collect::<Vec<_>>()
    };
    for (elapsed, kind, remaining, total) in [
        (9000, 0x1000u32, 1800u32, "11"),
        (10800, 0x2000, 7200, "16"),
        (16200, 0x2000, 1800, "21"),
        (18000, 0x8000_0000, 0, "21"),
    ] {
        shard.assert_sql(&format!("UPDATE game_account_play_time SET played_secs = {elapsed}, next_secs = 1800000000 WHERE account_id = 1"));
        let mut expected = kind.to_le_bytes().to_vec();
        expected.extend(remaining.to_le_bytes());
        assert_eq!(tick(), [expected]);
        assert!(tick().is_empty());
        grant_xp(&shard, 11);
        assert_eq!(xp(), total);
    }
    shard.assert_call("set_limit_play_time", &["false"]);
    grant_xp(&shard, 11);
    assert_eq!(xp(), "32");
}
