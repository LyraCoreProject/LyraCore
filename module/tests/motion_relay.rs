mod support;

use lyracore_shared::movement_flags::FORWARD;
use lyracore_shared::opcodes::movement as m;
use lyracore_test_support::{NativeAudience, NativePacket};
use serde_json::json;
use support::Standalone;

const PLAYER: u64 = 1;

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
