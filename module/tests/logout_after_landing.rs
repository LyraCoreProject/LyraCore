mod support;

use lyracore_shared::movement_flags::JUMPING;
use lyracore_shared::opcodes::movement::{MSG_MOVE_FALL_LAND, MSG_MOVE_HEARTBEAT};
use serde_json::json;
use support::{number, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_landing_in_the_same_client_tick_as_a_fall_allows_logout() {
    let mut shard = Standalone::start("logout-after-landing");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();

    let row =
        &shard.query_rows("SELECT x, y, z, orientation FROM game_world_entity WHERE guid = 1")[0];
    let pose = ["x", "y", "z", "orientation"].map(|column| number::<f32>(row, column));
    let movement_flags = || {
        number::<u32>(
            &shard.query_rows("SELECT movement_flags FROM game_world_entity WHERE guid = 1")[0],
            "movement_flags",
        )
    };
    let move_time_ms = 715_921_346u32;
    for (opcode, flags) in [(MSG_MOVE_HEARTBEAT, JUMPING), (MSG_MOVE_FALL_LAND, 0)] {
        let mut body = flags.to_le_bytes().to_vec();
        body.extend_from_slice(&move_time_ms.to_le_bytes());
        body.extend(pose.into_iter().flat_map(f32::to_le_bytes));
        body.extend_from_slice(&0u32.to_le_bytes());
        if flags == JUMPING {
            body.extend_from_slice(&[0; 16]);
        }
        wire.call("native_world_receive", json!([opcode, body]))
            .unwrap();
        assert_eq!(movement_flags(), flags);
    }

    let logout = wire
        .call("native_world_receive", json!([0x4b, []]))
        .unwrap();
    assert!(
        logout.packets().iter().any(|packet| {
            packet.opcode == Some(0x4c) && packet.body.len() == 5 && packet.body[..4] == [0; 4]
        }),
        "the landing lets logout start"
    );
}
