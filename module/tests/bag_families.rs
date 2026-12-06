mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, FIXTURE_REINS};
use serde_json::json;
use support::{number, ReducerConnection, Standalone};

const CMSG_SWAP_ITEM: u32 = 0x010C;
const CMSG_SPLIT_ITEM: u32 = 0x010E;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x0112;
// vmangos EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2.
const DOESNT_GO_INTO_BAG: u8 = 16;
const INVENTORY: u8 = 255;
const QUIVER: u8 = 19;
const KEYRING: u8 = 81;

/// A Character wearing a quiver (the reins), with jerky made into arrows and a blade of no family.
fn stage(name: &str) -> (Standalone, ReducerConnection) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("DELETE FROM game_item_instance");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 11, subclass = 2, inventory_type = 18, \
         container_slots = 4, max_stack = 1, bag_family = 1 WHERE entry = {FIXTURE_REINS}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 6, subclass = 2, bag_family = 1, max_stack = 20 \
         WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1, bag_family = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_REINS, 1);
    move_by_sql(&shard, FIXTURE_REINS, QUIVER);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    (shard, wire)
}

fn grant(shard: &Standalone, entry: u32, count: u32) {
    shard.assert_call(
        "debug_grant_item",
        &["1", &entry.to_string(), &count.to_string()],
    );
}

fn move_by_sql(shard: &Standalone, entry: u32, slot: u8) {
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {slot} WHERE owner_guid = 1 AND entry = {entry}"
    ));
}

/// The slot and stack count of each `entry` the Character holds, in slot order.
fn held(shard: &Standalone, entry: u32) -> Vec<(u8, u32)> {
    let mut held: Vec<(u8, u32)> = shard
        .query_rows(&format!(
            "SELECT slot, stack_count FROM game_item_instance \
             WHERE owner_guid = 1 AND entry = {entry}"
        ))
        .iter()
        .map(|row| (number(row, "slot"), number(row, "stack_count")))
        .collect();
    held.sort_unstable();
    held
}

/// The result codes of the SMSG_INVENTORY_CHANGE_FAILURE packets one request draws.
fn refusals(wire: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<u8> {
    wire.drain_packets();
    if let Err(reason) = wire.call("native_world_receive", json!([opcode, body])) {
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(reason.strip_prefix("native_reply:").expect(&reason)).unwrap();
        wire.call("native_world_reply", json!([replies])).unwrap();
    }
    wire.drain_packets()
        .into_iter()
        .filter(|packet| packet.opcode == Some(SMSG_INVENTORY_CHANGE_FAILURE))
        .map(|packet| packet.body[0])
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_keyring_and_a_quiver_refuse_a_move_swap_or_split_of_what_they_do_not_take() {
    let (shard, mut wire) = stage("bag-family-moves");
    grant(&shard, FIXTURE_BLADE, 1);
    grant(&shard, FIXTURE_JERKY, 10);
    move_by_sql(&shard, FIXTURE_JERKY, 24);
    // CMSG_SWAP_ITEM: destination bag and slot, then source bag and slot.
    let swap = |to: [u8; 2], from: [u8; 2]| [to, from].concat();
    // CMSG_SPLIT_ITEM: source bag and slot, destination bag and slot, count.
    let split = |to: [u8; 2]| vec![INVENTORY, 24, to[0], to[1], 4];

    for destination in [[INVENTORY, KEYRING], [QUIVER, 0]] {
        let body = swap(destination, [INVENTORY, 23]);
        assert_eq!(
            refusals(&mut wire, CMSG_SWAP_ITEM, body),
            [DOESNT_GO_INTO_BAG],
            "a blade to {destination:?}"
        );
    }
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    assert_eq!(
        refusals(&mut wire, CMSG_SPLIT_ITEM, split([INVENTORY, KEYRING])),
        [DOESNT_GO_INTO_BAG]
    );
    assert_eq!(
        refusals(&mut wire, CMSG_SPLIT_ITEM, split([QUIVER, 0])),
        [0u8; 0]
    );
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 6), (120, 4)]);

    for (to, from) in [
        ([QUIVER, 0], [INVENTORY, 23]),
        ([INVENTORY, 23], [QUIVER, 0]),
    ] {
        assert_eq!(
            refusals(&mut wire, CMSG_SWAP_ITEM, swap(to, from)),
            [DOESNT_GO_INTO_BAG]
        );
    }
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 6), (120, 4)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_granted_item_takes_the_keyring_or_its_own_bag_and_no_other_family_bag() {
    let (shard, _wire) = stage("bag-family-grant");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bag_family = 9, max_stack = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    grant(&shard, FIXTURE_JERKY, 1);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(KEYRING, 1)]);

    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bag_family = 1, max_stack = 20 WHERE entry = {FIXTURE_JERKY}"
    ));
    grant(&shard, FIXTURE_JERKY, 5);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(120, 5)]);

    grant(&shard, FIXTURE_BLADE, 16);
    let overflow = shard.call("debug_grant_item", &["1", &FIXTURE_BLADE.to_string(), "1"]);
    assert!(
        !overflow.status.success(),
        "the quiver's free slots are no room for a blade"
    );
    assert_eq!(held(&shard, FIXTURE_BLADE).len(), 16);
}
