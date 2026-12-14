mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::movement_flags::FORWARD;
use lyracore_shared::opcodes::movement as m;
use lyracore_shared::spell::taxonomy::{A_CONTROL, M_FEAR, M_POLY, M_ROOT, M_STUN};
use lyracore_test_support::{NativeAudience, NativePacket, ReducerConnection};
use serde_json::json;
use support::Standalone;

const PLAYER: u64 = 1;
const ROOT: u32 = 5_091_001;
const STUN: u32 = 5_091_002;
const CMSG_REPOP_REQUEST: u32 = 0x15a;
const MSG_MOVE_TELEPORT_ACK: u32 = 0xc7;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slow_reaches_observers_only_once_per_matching_speed_acknowledgement() {
    use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, SPEED_MOVE, T_SELF};
    const SLOW: u32 = 5_091_003;
    let mut shard = Standalone::start("motion-speed");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SLOW),
            ("name", &"Slow"),
            ("duration_ms", &600_000),
            ("school_mask", &1),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SLOW, 0)),
            ("spell_id", &SLOW),
            ("kind", &A_MOD_SPEED),
            ("base_points", &-30),
            ("target", &T_SELF),
            ("p_0", &i32::from(SPEED_MOVE)),
            ("p_0_kind", &1),
        ],
    );
    let rows = shard.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    let (x, y, z) = support::position(&rows[0]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    let cast = wire
        .call("debug_force_cast", json!([PLAYER, SLOW]))
        .unwrap();
    assert!(!cast
        .packets()
        .iter()
        .any(|p| matches!(p.opcode, Some(0x2fe..=0x300 | 0xcd | 0xcf | 0xd3))));
    let mut counters = std::collections::BTreeSet::new();
    for (time, force, request, observed) in [
        (1, 0xe2, 0xe3, 0xcd),
        (2, 0xe4, 0xe5, 0xcf),
        (3, 0xe6, 0xe7, 0xd3),
    ] {
        let order = cast
            .packets()
            .iter()
            .find(|p| p.opcode == Some(force))
            .unwrap();
        assert_eq!(order.body[..2], [1, 1]);
        assert!(counters.insert(order.body[2..6].to_vec()));
        let info = movement_info(0, time, (x + 1.0, y, z));
        let mut body = PLAYER.to_le_bytes().to_vec();
        body.extend(&order.body[2..6]);
        body.extend(&info);
        body.extend(&order.body[6..]);
        let receipt = wire
            .call("native_world_receive", json!([request, body]))
            .unwrap();
        let relays: Vec<_> = receipt
            .packets()
            .iter()
            .filter(|p| p.opcode == Some(observed))
            .collect();
        assert_eq!(relays.len(), 1);
        assert!(relays_movement_of(relays[0], wire.connection_id()));
        assert_eq!(
            relays[0].body,
            [&[1u8, 1][..], &info, &order.body[6..]].concat()
        );
        let repeat = wire
            .call("native_world_receive", json!([request, body]))
            .unwrap();
        assert!(!repeat.packets().iter().any(|p| p.opcode == Some(observed)));
    }
    let rows = shard.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    assert!((support::position(&rows[0]).0 - (x + 1.0)).abs() < 0.01);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_movement_the_module_relays_reaches_observers_in_the_transaction_that_applies_it() {
    let mut shard = Standalone::start("motion-relay");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    let at = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {PLAYER}"
    ));
    let (x, y, z) = support::position(&at[0]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    wire.drain_packets();

    for (time, opcode) in [
        m::MSG_MOVE_START_FORWARD,
        m::MSG_MOVE_SET_PITCH,
        m::MSG_MOVE_HEARTBEAT,
        m::MSG_MOVE_SET_FACING,
    ]
    .into_iter()
    .enumerate()
    {
        let info = movement_info(FORWARD, time as u32 + 1, (x, y, z));
        wire.call("native_world_receive", json!([opcode, info]))
            .unwrap();
        let relays: Vec<_> = wire
            .drain_packets()
            .into_iter()
            .filter(|packet| relays_movement_of(packet, wire.connection_id()))
            .collect();
        assert_eq!(relays.len(), 1, "0x{opcode:03X}: {relays:?}");
        assert_eq!(relays[0].opcode, Some(opcode as u16));
        assert!(
            relays[0].body.ends_with(&info),
            "0x{opcode:03X}: the relay carries the mover's packed guid and its MovementInfo"
        );
    }

    let reset = movement_info(0, 5, (x, y, z + 1.0));
    let rows = wire
        .call("native_world_receive", json!([0x02ca, reset]))
        .unwrap();
    assert!(!rows
        .packets()
        .iter()
        .any(|p| relays_movement_of(p, wire.connection_id())));
    let mut skip = PLAYER.to_le_bytes().to_vec();
    skip.extend(20u32.to_le_bytes());
    let rows = wire
        .call("native_world_receive", json!([0x02ce, skip]))
        .unwrap();
    let relay = rows
        .packets()
        .iter()
        .find(|p| p.opcode == Some(0x319))
        .unwrap();
    assert!(relays_movement_of(relay, wire.connection_id()));
    assert_eq!(relay.body, [1, 1, 20, 0, 0, 0]);
    let rows =
        shard.query_rows("SELECT x, y, z, last_move_ms FROM game_world_entity WHERE guid = 1");
    assert_eq!(support::number::<u32>(&rows[0], "last_move_ms"), 25);
    assert!((support::position(&rows[0]).2 - (z + 1.0)).abs() < 0.01);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_motion_permit_ends_with_root_stun_death_and_teleport_and_returns_after_them() {
    let mut shard = Standalone::start("motion-permit");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    const FEAR: u32 = 5_091_004;
    const CONFUSE: u32 = 5_091_005;
    for (spell_id, mechanic, source) in [
        (ROOT, M_ROOT, 0),
        (STUN, M_STUN, 0),
        (FEAR, M_FEAR, 7),
        (CONFUSE, M_POLY, 5),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &format!("Fixture {spell_id}")),
                ("duration_ms", &600000),
                ("school_mask", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("kind", &A_CONTROL),
                ("p_0", &mechanic),
                ("p_1", &source),
                ("p_0_kind", &3),
            ],
        );
    }
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    let mut session = Session { wire, time: 0 };

    session.sample(&shard);
    assert!(permitted(&shard), "a free mover holds a permit");

    for (spell_id, hold) in [
        (ROOT, "root"),
        (STUN, "stun"),
        (FEAR, "fear"),
        (CONFUSE, "confusion"),
    ] {
        shard.assert_call(
            "debug_force_cast",
            &[&PLAYER.to_string(), &spell_id.to_string()],
        );
        assert!(!permitted(&shard), "a {hold} withdraws the permit");
        session.wire.drain_packets();
        session.sample(&shard);
        if matches!(spell_id, FEAR | CONFUSE) {
            assert!(!session
                .wire
                .drain_packets()
                .iter()
                .any(|packet| packet.opcode == Some(m::MSG_MOVE_HEARTBEAT as u16)
                    && relays_movement_of(packet, session.wire.connection_id())));
        }
        assert!(
            !permitted(&shard),
            "a movement under a {hold} grants no permit"
        );
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&PLAYER.to_string(), &spell_id.to_string()],
        );
        assert!(
            permitted(&shard),
            "the end of the {hold} restores the permit"
        );
    }

    shard.assert_call("debug_set_health", &[&PLAYER.to_string(), "0"]);
    assert!(!permitted(&shard), "death withdraws the permit");
    session.sample(&shard);
    assert!(
        !permitted(&shard),
        "a dead Character's movement grants no permit"
    );
    session
        .wire
        .call("native_world_receive", json!([CMSG_REPOP_REQUEST, []]))
        .unwrap();
    session.acknowledge_teleport(&shard);
    session.sample(&shard);
    assert!(permitted(&shard), "a released ghost moves under a permit");

    let (x, y, z) = session.position(&shard);
    shard.assert_call(
        "debug_teleport",
        &[
            &PLAYER.to_string(),
            &map_id(&shard).to_string(),
            &(x + 10.0).to_string(),
            &y.to_string(),
            &z.to_string(),
            "0.0",
        ],
    );
    assert!(
        !permitted(&shard),
        "a pending teleport withdraws the permit"
    );
    session.sample(&shard);
    assert!(
        !permitted(&shard),
        "movement before the acknowledgement grants no permit"
    );
    session.near_ack(PLAYER + 1, 0);
    session.sample(&shard);
    assert!(
        !permitted(&shard),
        "another mover cannot finish the teleport"
    );
    session.near_ack(PLAYER, u32::MAX);
    session.sample(&shard);
    assert!(
        permitted(&shard),
        "the mover completes the near teleport even with a mismatched counter"
    );
}

struct Session {
    wire: ReducerConnection,
    time: u32,
}

impl Session {
    /// Sends a heartbeat at the Character's stored position on the Module path.
    fn sample(&mut self, shard: &Standalone) {
        self.time += 100;
        let info = movement_info(0, self.time, self.position(shard));
        self.wire
            .call("native_world_receive", json!([m::MSG_MOVE_HEARTBEAT, info]))
            .unwrap();
    }

    fn position(&self, shard: &Standalone) -> (f32, f32, f32) {
        let rows = shard.query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {PLAYER}"
        ));
        support::position(&rows[0])
    }

    fn near_ack(&mut self, mover: u64, counter: u32) {
        let mut ack = mover.to_le_bytes().to_vec();
        ack.extend(counter.to_le_bytes());
        ack.extend(self.time.to_le_bytes());
        self.wire
            .call("native_world_receive", json!([MSG_MOVE_TELEPORT_ACK, ack]))
            .unwrap();
    }

    /// Acknowledges whichever teleport is pending; the Module ignores the acknowledgement that does
    /// not match.
    fn acknowledge_teleport(&mut self, shard: &Standalone) {
        let rows = shard.query_rows(&format!(
            "SELECT teleport_counter FROM game_native_player WHERE character_guid = {PLAYER}"
        ));
        let counter: u32 = support::number(&rows[0], "teleport_counter");
        self.near_ack(PLAYER, counter);
        self.wire
            .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
            .unwrap();
    }
}

fn permitted(shard: &Standalone) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_native_motion_permit WHERE character_guid = {PLAYER}"
        ))
        .is_empty()
}

fn map_id(shard: &Standalone) -> u32 {
    let rows = shard.query_rows(&format!(
        "SELECT map_id FROM game_world_entity WHERE guid = {PLAYER}"
    ));
    support::number(&rows[0], "map_id")
}

fn relays_movement_of(packet: &NativePacket, mover_connection: u128) -> bool {
    packet.audience
        == NativeAudience::Aoi {
            layer: 0,
            entity_guid: PLAYER,
            exclude_connection: Some(mover_connection),
        }
}

// 1.12 MovementInfo without Transport, swim pitch or jump: flags, time, x, y, z, facing, fall time.
fn movement_info(flags: u32, time: u32, (x, y, z): (f32, f32, f32)) -> Vec<u8> {
    let mut info = Vec::new();
    info.extend(flags.to_le_bytes());
    info.extend(time.to_le_bytes());
    for value in [x, y, z, 0.0] {
        info.extend(value.to_le_bytes());
    }
    info.extend(0u32.to_le_bytes());
    info
}
