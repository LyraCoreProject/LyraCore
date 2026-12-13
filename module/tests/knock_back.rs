mod support;

use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::opcodes::movement as m;
use lyracore_shared::spell::taxonomy::{E_DAMAGE, E_KNOCK_BACK, T_SELF, T_TARGET_ENEMY};
use lyracore_test_support::{NativePacket, ReducerConnection};
use serde_json::json;
use support::{number, Standalone};

const CHARACTER: u64 = 1;
const SMSG_MOVE_KNOCK_BACK: u16 = 0x00EF;
const PACKET_WAIT: Duration = Duration::from_secs(10);
// Like Colossal Smash 26167: 50 yd/s out and 50 yd/s up, in tenths of a yard per second.
const LAUNCH: u32 = 5_117_216;
const LAUNCH_TENTHS: i32 = 500;
// Like Knock Away 10101: 7.5 yd/s out and 11.3 yd/s up.
const KNOCK_AWAY: u32 = 5_117_217;
const LONG_CAST: u32 = 5_117_218;
const LONG_CAST_MS: u32 = 10_000;
// 20 yd/s straight up: 2.07 s in the air on flat ground. Counted from the launch that is a 41.5 yd
// fall; from the highest point it is 10.4 yd, too short to hurt.
const HIGH_THROW: u32 = 5_117_219;
const HIGH_THROW_TENTHS: i32 = 200;
const HIGH_THROW_AIRTIME_MS: u32 = 2_074;
const FORWARD: u32 = 1;
// `game_movement_violation.kind` MOVE_VIOLATION_SPEED.
const MOVE_VIOLATION_SPEED: u8 = 1;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_knock_back_throws_a_character_whose_flight_is_excused_until_it_lands() {
    let shard = stage("knock-back-character");
    insert_knock_back(&shard, LAUNCH, T_SELF, LAUNCH_TENTHS, LAUNCH_TENTHS);
    let mut wire = enter_world(&shard);
    let at = shard.query_rows(&format!(
        "SELECT x, y, z, orientation FROM game_world_entity WHERE guid = {CHARACTER}"
    ));
    let [x, y, z, orientation] = ["x", "y", "z", "orientation"].map(|c| number::<f32>(&at[0], c));

    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &LAUNCH.to_string()],
    );
    let packet = wait_for(&mut wire, SMSG_MOVE_KNOCK_BACK);
    assert_eq!(
        packet.body[..6],
        [0x01u8, 0x01, 0, 0, 0, 0],
        "the packed guid, then a zero counter"
    );
    let floats: Vec<f32> = packet.body[6..]
        .chunks_exact(4)
        .map(|word| f32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    // vmangos `Unit::KnockBackFrom`: a unit that throws itself flies backwards from its facing.
    let backwards = orientation + std::f32::consts::PI;
    for (sent, expected) in floats
        .iter()
        .zip([backwards.cos(), backwards.sin(), 50.0, -50.0])
    {
        assert!((sent - expected).abs() < 1e-5, "{floats:?}");
    }
    assert_eq!(floats.len(), 4);

    // 40 yd/s and 33 yd/s are past the 12.6 yd/s a running Character may report.
    send_move(
        &mut wire,
        m::MSG_MOVE_START_FORWARD,
        FORWARD,
        [x, y, z],
        1_000,
        0,
    );
    send_move(
        &mut wire,
        m::MSG_MOVE_HEARTBEAT,
        0,
        [x + 20.0, y, z],
        1_500,
        0,
    );
    send_move(
        &mut wire,
        m::MSG_MOVE_FALL_LAND,
        0,
        [x + 30.0, y, z],
        1_800,
        800,
    );
    assert_eq!(
        violations(&shard),
        Vec::<u8>::new(),
        "vmangos `CheckSpeedHack` excuses the flight and the landing that ends it"
    );
    assert!(
        shard
            .query_rows("SELECT character_guid FROM game_knock_back_flight")
            .is_empty(),
        "the landing ends the flight"
    );

    send_move(
        &mut wire,
        m::MSG_MOVE_HEARTBEAT,
        FORWARD,
        [x + 50.0, y, z],
        2_300,
        0,
    );
    assert_eq!(violations(&shard), vec![MOVE_VIOLATION_SPEED]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_knock_back_that_lands_where_it_rose_deals_no_fall_damage() {
    let shard = stage("knock-back-fall");
    insert_knock_back(&shard, HIGH_THROW, T_SELF, 0, HIGH_THROW_TENTHS);
    let mut wire = enter_world(&shard);
    let health = format!("SELECT health FROM game_world_entity WHERE guid = {CHARACTER}");
    let before = shard.query_rows(&health);
    let at = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
    ));
    let [x, y, z] = ["x", "y", "z"].map(|c| number::<f32>(&at[0], c));

    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &HIGH_THROW.to_string()],
    );
    wait_for(&mut wire, SMSG_MOVE_KNOCK_BACK);
    send_move(
        &mut wire,
        m::MSG_MOVE_HEARTBEAT,
        lyracore_shared::movement_flags::FALLING_FAR,
        [x, y, z + 10.4],
        2_037,
        1_037,
    );
    send_move(
        &mut wire,
        m::MSG_MOVE_FALL_LAND,
        0,
        [x, y, z],
        1_000 + HIGH_THROW_AIRTIME_MS,
        HIGH_THROW_AIRTIME_MS,
    );
    assert_eq!(
        shard.query_rows(&health),
        before,
        "vmangos measures a fall from its highest point"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_knock_back_breaks_a_creatures_cast_and_leaves_it_where_it_stands() {
    let shard = stage("knock-back-creature");
    insert_knock_back(&shard, KNOCK_AWAY, T_TARGET_ENEMY, 75, 113);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &LONG_CAST),
            ("name", &"Long cast fixture"),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_time_ms", &LONG_CAST_MS),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(LONG_CAST, 0)),
            ("spell_id", &LONG_CAST),
            ("kind", &E_DAMAGE),
            ("base_points", &1),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    // The seeded world already holds a test wolf; the spawned one has the highest guid.
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid, x, y, z FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .max_by_key(|row| number::<u64>(row, "guid"))
        .unwrap();
    let guid = wolf["guid"].clone();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true WHERE guid = {guid}"
    ));
    shard.assert_call(
        "debug_begin_cast",
        &[&guid, &LONG_CAST.to_string(), &CHARACTER.to_string()],
    );
    let casting = format!("SELECT spell_id FROM game_pending_cast WHERE caster_guid = {guid}");
    assert!(
        !shard.query_rows(&casting).is_empty(),
        "the wolf is mid-cast"
    );

    shard.assert_call(
        "debug_force_cast_at",
        &[&CHARACTER.to_string(), &KNOCK_AWAY.to_string(), &guid],
    );
    assert!(
        shard.query_rows(&casting).is_empty(),
        "vmangos `Unit::KnockBack` interrupts the unit's cast"
    );
    let after = shard
        .query_rows(&format!(
            "SELECT guid, x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    assert_eq!(
        after, wolf,
        "vmangos moves only a Character a knock back throws"
    );
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    // No tick runs between two calls, so a creature stays where the test reads it.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    // The reaper would delete the violations under test.
    shard.clear_schedule("game_event_reaper_schedule");
    // A GM's Characters log no movement violations, and the seeded Tester's Account is a GM.
    shard.assert_sql("UPDATE game_account SET gm_level = 0 WHERE username = 'TEST'");
    shard
}

fn insert_knock_back(shard: &Standalone, spell_id: u32, target: u8, out: i32, up: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Knock back fixture {spell_id}")),
            ("range_yd", &30),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &E_KNOCK_BACK),
            ("target", &target),
            ("p_0", &out),
            ("base_points", &up),
        ],
    );
}

fn enter_world(shard: &Standalone) -> ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([CHARACTER]))
        .unwrap();
    wire.drain_packets();
    wire
}

fn wait_for(wire: &mut ReducerConnection, opcode: u16) -> NativePacket {
    let deadline = Instant::now() + PACKET_WAIT;
    while Instant::now() < deadline {
        let packets = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
        if let Some(packet) = packets.into_iter().find(|p| p.opcode == Some(opcode)) {
            return packet;
        }
    }
    panic!("no packet with opcode {opcode:#06x}");
}

// A MovementInfo with no optional tail: flags, timestamp, pose and fall time.
fn send_move(
    wire: &mut ReducerConnection,
    opcode: u32,
    flags: u32,
    [x, y, z]: [f32; 3],
    time_ms: u32,
    fall_time_ms: u32,
) {
    let mut body = flags.to_le_bytes().to_vec();
    body.extend_from_slice(&time_ms.to_le_bytes());
    for value in [x, y, z, 0.0] {
        body.extend_from_slice(&value.to_le_bytes());
    }
    body.extend_from_slice(&fall_time_ms.to_le_bytes());
    wire.call("native_world_receive", json!([opcode, body]))
        .unwrap();
}

fn violations(shard: &Standalone) -> Vec<u8> {
    shard
        .query_rows(&format!(
            "SELECT kind FROM game_movement_violation WHERE guid = {CHARACTER}"
        ))
        .iter()
        .map(|row| number(row, "kind"))
        .collect()
}
