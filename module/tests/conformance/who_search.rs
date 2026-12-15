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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mixed_case_contacts_survive_login_in_guid_order() {
    let (shard, guid, account) = fixture("social-list-order");
    let first = super::add_observer(&shard, 0, 0);
    shard.assert_call(
        "create_character",
        &[
            &account,
            r#""Élène""#,
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let second: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Élène'")[0]
        ["guid"]
        .parse()
        .unwrap();
    assert!(first < second);
    let mut own = enter(&shard, guid);
    for opcode in [0x69, 0x6c] {
        for name in ["élÈNE", "Observer"] {
            own.call(
                "native_world_receive",
                json!([opcode, format!("{name}\0").as_bytes()]),
            )
            .unwrap();
        }
    }
    let mut replacement = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    replacement.call("native_world_open", json!([42])).unwrap();
    let login = replacement
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    for opcode in [0x67, 0x6b] {
        let mut expected = vec![2];
        for target in [first, second] {
            expected.extend(target.to_le_bytes());
            if opcode == 0x67 {
                expected.push(0); // Offline friend
            }
        }
        let packet = login
            .packets()
            .iter()
            .find(|p| p.opcode == Some(opcode))
            .unwrap();
        assert_eq!(packet.body, expected);
    }
}
