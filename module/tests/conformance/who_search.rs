use super::{count_opcode, enter, fixture};
use serde_json::json;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn consecutive_who_requests_each_receive_a_reply() {
    let (shard, guid, _) = fixture("who-consecutive");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut own = enter(&shard, guid);
    let mut body = 1_u32.to_le_bytes().to_vec();
    body.extend(60_u32.to_le_bytes());
    body.extend([0, 0]);
    for word in [u32::MAX, u32::MAX, 0, 0] {
        body.extend(word.to_le_bytes());
    }
    for _ in 0..2 {
        let result = own
            .call("native_world_receive", json!([0x62, body]))
            .unwrap();
        assert_eq!(count_opcode(result.packets(), 0x63), 1);
    }
}
