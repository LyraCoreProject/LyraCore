mod support;

use lyracore_package_delta::packed_spell_effect_id;
use support::{actor, number, Standalone};

const CHARACTER: &str = "1";
const START_FORWARD: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_START_FORWARD;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;
const FALL_LAND: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_FALL_LAND;
const FORWARD: &str = "[1,0,0,0]";
// FORWARD and SAFE_FALL (0x2000_0000) in the little-endian flag word.
const FORWARD_SLOW_FALLING: &str = "[1,0,0,32]";

// `game_movement_violation.kind` values.
const MOVE_VIOLATION_TELEPORT: u8 = 2;
const MOVE_VIOLATION_FALL: u8 = 3;
const MOVE_VIOLATION_GRAVITY_FLAG: u8 = 4;

// Where the tests that use the virtual clock start it.
const START: i64 = 1_800_000_000_000_000;
const UNKNOWN_TRANSPORT: u64 = 42;

const FEATHER_FALL: u32 = 5_091_001;
// vmangos AuraType SPELL_AURA_FEATHER_FALL, kept in an A_FLAG effect's p1.
const AURA_FEATHER_FALL: i32 = 105;

fn fixture(name: &str) -> (Standalone, [f32; 3]) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
    // The reaper would delete the violations under test.
    shard.clear_schedule("game_event_reaper_schedule");
    let rows = shard.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    let [x, y, z] = ["x", "y", "z"].map(|axis| number(&rows[0], axis));
    (shard, [x, y, z])
}

fn send_move(shard: &Standalone, opcode: u32, flags: &str, at: [f32; 3], time_ms: u32) {
    let [x, y, z] = at;
    let args = [
        actor(CHARACTER),
        opcode.to_string(),
        flags.to_string(),
        x.to_string(),
        y.to_string(),
        z.to_string(),
        "1".to_string(),
        time_ms.to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

// A movement body with no optional tail: flags, timestamp, pose and fall time.
fn landing_body(fall_time_ms: u32) -> String {
    let mut body = vec![0u8; 24];
    body.extend_from_slice(&fall_time_ms.to_le_bytes());
    format!(
        "[{}]",
        body.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
    )
}

fn violations(shard: &Standalone) -> Vec<u8> {
    shard
        .query_rows("SELECT kind FROM game_movement_violation WHERE guid = 1")
        .iter()
        .map(|row| number(row, "kind"))
        .collect()
}

// Sets the virtual clock this long after `START` and runs the reaper once.
fn reap_after(shard: &Standalone, seconds: i64) {
    shard.assert_sql(&format!(
        "UPDATE game_conformance_clock SET now_micros = {} WHERE id = 0",
        START + seconds * 1_000_000
    ));
    shard.assert_call(
        "reap_movement_events",
        &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":1000000}}}"#],
    );
}

fn log_lines(shard: &Standalone) -> Vec<String> {
    String::from_utf8_lossy(&shard.module_logs(1_000).stdout)
        .lines()
        .filter(|line| line.contains("movement violation:"))
        .map(str::to_string)
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_zero_client_time_does_not_turn_the_teleport_check_off() {
    let (shard, [x, y, z]) = fixture("movement-violation-zero-time");
    send_move(&shard, START_FORWARD, FORWARD, [x, y, z], 1_000);
    send_move(&shard, START_FORWARD, FORWARD, [x + 1.0, y, z], 0);
    send_move(&shard, HEARTBEAT, FORWARD, [x + 100.0, y, z], 1_500);
    assert_eq!(violations(&shard), vec![MOVE_VIOLATION_TELEPORT]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_minute_of_teleports_gives_one_log_line_and_a_gm_character_gives_none() {
    let (shard, [x, y, z]) = fixture("movement-violation-log");
    shard.assert_call("debug_start_virtual_clock", &[&START.to_string()]);

    send_move(&shard, START_FORWARD, FORWARD, [x, y, z], 1_000);
    send_move(&shard, HEARTBEAT, FORWARD, [x + 100.0, y, z], 1_500);
    send_move(&shard, HEARTBEAT, FORWARD, [x + 250.0, y, z], 2_000);
    send_move(&shard, HEARTBEAT, FORWARD, [x + 330.0, y, z], 2_500);
    assert_eq!(violations(&shard), vec![MOVE_VIOLATION_TELEPORT; 3]);
    reap_after(&shard, 59);
    assert!(log_lines(&shard).is_empty());
    reap_after(&shard, 60);
    reap_after(&shard, 200);
    let logged = log_lines(&shard);
    assert_eq!(logged.len(), 1, "{logged:?}");
    let name = &shard.query_rows("SELECT name FROM game_character WHERE guid = 1")[0]["name"];
    for part in [
        format!("Character {name} (1), teleport, 3 time(s) in a minute"),
        "largest 150.0 yd".to_string(),
    ] {
        assert!(logged[0].contains(&part), "{part}: {logged:?}");
    }

    shard.assert_sql("UPDATE game_account SET gm_level = 1 WHERE username = 'TEST'");
    send_move(&shard, HEARTBEAT, FORWARD, [x + 500.0, y, z], 3_000);
    reap_after(&shard, 300);
    assert_eq!(log_lines(&shard), logged);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flight_path_a_transport_and_a_knock_back_give_no_log_line() {
    let (shard, [x, y, z]) = fixture("movement-violation-log-exceptions");
    shard.assert_call("debug_start_virtual_clock", &[&START.to_string()]);
    send_move(&shard, START_FORWARD, FORWARD, [x, y, z], 1_000);

    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &1u64),
            ("path_id", &1),
            ("source_node_id", &1),
            ("destination_node_id", &2),
        ],
    );
    send_move(&shard, HEARTBEAT, FORWARD, [x + 100.0, y, z], 1_500);
    assert_eq!(violations(&shard), Vec::<u8>::new(), "a flight path");
    shard.assert_sql("DELETE FROM game_active_taxi_flight WHERE character_guid = 1");

    // A Transport that the Module does not carry riders on.
    let mut aboard = lyracore_shared::movement_flags::ON_TRANSPORT
        .to_le_bytes()
        .to_vec();
    aboard.resize(24, 0);
    let ship =
        lyracore_shared::guid::compose(lyracore_shared::guid::MO_TRANSPORT, UNKNOWN_TRANSPORT);
    aboard.extend(ship.to_le_bytes());
    // The offset on the deck, its facing and the fall time.
    aboard.extend([0u8; 20]);
    let aboard = format!("{aboard:?}");
    send_move(&shard, HEARTBEAT, &aboard, [x + 100.0, y, z], 2_000);
    send_move(&shard, HEARTBEAT, &aboard, [x + 200.0, y, z], 2_500);
    send_move(&shard, HEARTBEAT, FORWARD, [x + 300.0, y, z], 3_000);
    assert_eq!(violations(&shard), Vec::<u8>::new(), "a transport");

    shard.insert_row(
        "game_knock_back_flight",
        &[
            ("character_guid", &1u64),
            ("until_micros", &(START + 10_000_000)),
            ("climb_ms", &0u32),
        ],
    );
    send_move(&shard, HEARTBEAT, FORWARD, [x + 320.0, y, z], 3_500);
    let landing = landing_body(800);
    send_move(&shard, FALL_LAND, &landing, [x + 330.0, y, z], 3_800);
    assert_eq!(violations(&shard), Vec::<u8>::new(), "a knock back");

    reap_after(&shard, 60);
    assert_eq!(log_lines(&shard), Vec::<String>::new());

    // The speed of the knock back, now without one.
    send_move(&shard, HEARTBEAT, FORWARD, [x + 350.0, y, z], 4_300);
    reap_after(&shard, 120);
    let logged = log_lines(&shard);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(
        logged[0].contains("speed, 1 time(s) in a minute"),
        "{logged:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_landing_further_down_than_its_fall_time_allows_is_a_fall_violation() {
    let (shard, [x, y, z]) = fixture("movement-violation-fall");
    send_move(&shard, START_FORWARD, FORWARD, [x, y, z], 1_000);

    // Two seconds of falling cover about 38.6 yd.
    let landed = [x, y, z - 30.0];
    send_move(&shard, FALL_LAND, &landing_body(2_000), landed, 3_000);
    assert_eq!(violations(&shard), Vec::<u8>::new(), "a covered fall");

    send_move(&shard, START_FORWARD, FORWARD, landed, 3_500);
    send_move(&shard, FALL_LAND, &landing_body(0), [x, y, z - 70.0], 4_000);
    assert_eq!(violations(&shard), vec![MOVE_VIOLATION_FALL]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slow_fall_flag_is_a_gravity_violation_only_without_a_feather_fall_aura() {
    let (shard, [x, y, z]) = fixture("movement-violation-gravity-flag");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FEATHER_FALL),
            ("name", &"Fixture Feather Fall"),
            ("duration_ms", &600000),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FEATHER_FALL, 0)),
            ("spell_id", &FEATHER_FALL),
            ("kind", &lyracore_shared::spell::taxonomy::A_FLAG),
            ("p_1", &AURA_FEATHER_FALL),
        ],
    );
    shard.assert_call("debug_force_cast", &[CHARACTER, &FEATHER_FALL.to_string()]);
    send_move(&shard, START_FORWARD, FORWARD, [x, y, z], 1_000);

    send_move(
        &shard,
        HEARTBEAT,
        FORWARD_SLOW_FALLING,
        [x + 3.0, y, z],
        1_500,
    );
    assert_eq!(violations(&shard), Vec::<u8>::new(), "the Aura grants it");

    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE spell_id = {FEATHER_FALL}"
    ));
    send_move(&shard, HEARTBEAT, FORWARD, [x + 6.0, y, z], 2_000);
    send_move(
        &shard,
        HEARTBEAT,
        FORWARD_SLOW_FALLING,
        [x + 9.0, y, z],
        2_500,
    );
    assert_eq!(violations(&shard), vec![MOVE_VIOLATION_GRAVITY_FLAG]);
}
