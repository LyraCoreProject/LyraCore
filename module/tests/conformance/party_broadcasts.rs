use super::{add_observer, count_opcode, enter, fixture, group_op};
use serde_json::json;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn repeated_party_broadcasts_reach_members_without_a_delay() {
    let (shard, leader, _) = fixture("party-repeat-broadcast");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let member = add_observer(&shard, 0, 0);
    let mut own = enter(&shard, leader);
    let _member = enter(&shard, member);
    group_op(&shard, 0, leader, member);
    group_op(&shard, 1, member, 0);
    for (opcode, body, recipients) in [
        (0x01d5, vec![0u8; 8], 1),
        (0x01fb, vec![0; 8], 2),
        (0x0322, vec![], 2),
    ] {
        for _ in 0..2 {
            let result = own
                .call("native_world_receive", json!([opcode, body]))
                .unwrap();
            assert_eq!(count_opcode(result.packets(), opcode), recipients);
        }
    }
}
