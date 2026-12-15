mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_BLADE, FIXTURE_JERKY, FIXTURE_REINS, RECRUITS_TUNIC, SCENARIO_VENDOR_ENTRY,
};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec;
use lyracore_shared::constants::npc_flags::BANKER;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_DISARM, A_FLAG, M_STUN, P_FLAG, P_MECHANIC, P_NONE, T_SELF,
};
use serde_json::json;
use support::{number, ReducerConnection, Standalone};

const CMSG_BANKER_ACTIVATE: u32 = 0x01B7;
const CMSG_AUTOSTORE_BANK_ITEM: u32 = 0x0282;
const CMSG_AUTOBANK_ITEM: u32 = 0x0283;
const CMSG_AUTOEQUIP_ITEM: u32 = 0x010A;
const CMSG_AUTOSTORE_BAG_ITEM: u32 = 0x010B;
const CMSG_SWAP_ITEM: u32 = 0x010C;
const CMSG_SPLIT_ITEM: u32 = 0x010E;
const CMSG_DESTROYITEM: u32 = 0x0111;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x0112;
// vmangos InventoryResult codes.
const DOESNT_GO_TO_SLOT: u8 = 0x03;
const DOESNT_GO_INTO_BAG: u8 = 0x10;
const ITEM_CANT_STACK: u8 = 0x13;
const SPLIT_TOO_MANY: u8 = 0x1A;
const COULDNT_SPLIT: u8 = 0x1B;
const ONLY_EMPTY_BAGS: u8 = 0x1F;
const ONLY_ONE_QUIVER: u8 = 0x21;
const TOO_FAR_FROM_BANK: u8 = 0x23;
const INVENTORY_FULL: u8 = 0x32;
const BANK_FULL: u8 = 0x33;
const YOU_ARE_STUNNED: u8 = 0x25;
const YOU_ARE_DEAD: u8 = 0x26;
const INTERNAL_BAG_ERROR: u8 = 0x28;
const ONLY_ONE_AMMO_POUCH: u8 = 0x2A;
const UNCHANGED: u8 = 0x3B;
const NOT_IN_COMBAT: u8 = 0x3C;
const NOT_WHILE_DISARMED: u8 = 0x3D;
const ANY_BAG: u8 = 0;
const INVENTORY: u8 = 255;
const QUIVER: u8 = 19;
const SECOND_BAG: u8 = 20;
const CHEST: u8 = 4;
const MAIN_HAND: u8 = 15;
const BANK_SLOT: u8 = 39;
const FIXTURE_CONTROL: u32 = 5_164_000;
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
    inventory_replies(wire, opcode, body)
        .into_iter()
        .map(|body| body[0])
        .collect()
}

fn inventory_replies(wire: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<Vec<u8>> {
    wire.drain_packets();
    if let Err(reason) = wire.call("native_world_receive", json!([opcode, body])) {
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(reason.strip_prefix("native_reply:").expect(&reason)).unwrap();
        wire.call("native_world_reply", json!([replies])).unwrap();
    }
    wire.drain_packets()
        .into_iter()
        .filter(|packet| packet.opcode == Some(SMSG_INVENTORY_CHANGE_FAILURE))
        .map(|packet| packet.body)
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_24_slot_bag_holds_24_items_and_a_client_reaches_its_last_position() {
    let (shard, mut wire) = stage("bag-family-felcloth");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 1, subclass = 0, container_slots = 24, \
         bag_family = 0 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, FIXTURE_BLADE, 39);
    grant(&shard, FIXTURE_JERKY, 1);
    let bag_positions: Vec<u8> = (120..=137).chain(192..=197).collect();
    let mut slots: Vec<u8> = held(&shard, FIXTURE_BLADE)
        .into_iter()
        .chain(held(&shard, FIXTURE_JERKY))
        .map(|(slot, _)| slot)
        .collect();
    slots.sort_unstable();
    assert_eq!(slots, [(23..=38).collect(), bag_positions].concat());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(197, 1)], "position 23");
    let overflow = shard.call("debug_grant_item", &["1", &FIXTURE_BLADE.to_string(), "1"]);
    assert!(!overflow.status.success(), "all 40 slots are full");

    // CMSG_SWAP_ITEM: destination bag and slot, then source bag and slot.
    let to_backpack = vec![INVENTORY, 23, QUIVER, 23];
    assert_eq!(refusals(&mut wire, CMSG_SWAP_ITEM, to_backpack), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 1)]);
    let past_the_bag = vec![QUIVER, 24, INVENTORY, 23];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, past_the_bag),
        [DOESNT_GO_TO_SLOT]
    );
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_36_slot_bag_accepts_a_swap_at_position_35() {
    let (shard, mut wire) = stage("bag-family-36");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 1, subclass = 0, container_slots = 36, \
         bag_family = 0 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, FIXTURE_BLADE, 51);
    grant(&shard, FIXTURE_JERKY, 1);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(72, 1)]);
    let overflow = shard.call("debug_grant_item", &["1", &FIXTURE_BLADE.to_string(), "1"]);
    assert!(!overflow.status.success());
    let blade = item_guid(&shard, 23);
    let swap = vec![INVENTORY, 23, QUIVER, 35];
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, swap).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 1)]);
    assert_eq!(item_guid(&shard, 72), blade);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_quiver_or_ammo_pouch_is_refused_and_the_worn_one_can_be_replaced() {
    let (shard, mut wire) = stage("bag-family-one-quiver");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 11, subclass = 2, inventory_type = 18, \
         container_slots = 4, bag_family = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_BLADE, 1);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    let to_second_bag = vec![INVENTORY, SECOND_BAG, INVENTORY, 23];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, to_second_bag.clone()),
        [ONLY_ONE_QUIVER]
    );
    assert_eq!(
        refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![INVENTORY, 23]),
        [ONLY_ONE_QUIVER]
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = 3 WHERE entry = {FIXTURE_REINS}"
    ));
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, to_second_bag),
        [ONLY_ONE_AMMO_POUCH],
        "the error names the worn ammo pouch"
    );
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);

    let onto_the_worn_one = vec![INVENTORY, QUIVER, INVENTORY, 23];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, onto_the_worn_one),
        [0u8; 0]
    );
    assert_eq!(held(&shard, FIXTURE_BLADE), [(QUIVER, 1)]);
    assert_eq!(held(&shard, FIXTURE_REINS), [(23, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn autostore_fills_the_named_bag_under_its_family_rules() {
    let (shard, mut wire) = stage("bag-family-autostore");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 1, subclass = 0, inventory_type = 18, \
         container_slots = 6, max_stack = 1, bag_family = 0 WHERE entry = {RECRUITS_TUNIC}"
    ));
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, SECOND_BAG);
    grant(&shard, FIXTURE_BLADE, 1);
    grant(&shard, FIXTURE_JERKY, 25);
    shard.assert_sql(
        "UPDATE game_item_instance SET stack_count = 15 WHERE owner_guid = 1 AND slot = 120",
    );
    shard.assert_sql(
        "UPDATE game_item_instance SET slot = 24, stack_count = 10 \
         WHERE owner_guid = 1 AND slot = 121",
    );
    // CMSG_AUTOSTORE_BAG_ITEM: source bag and slot, then the destination bag.
    let mut autostore = |from: [u8; 2], bag: u8| {
        refusals(
            &mut wire,
            CMSG_AUTOSTORE_BAG_ITEM,
            vec![from[0], from[1], bag],
        )
    };

    assert_eq!(autostore([INVENTORY, 23], QUIVER), [DOESNT_GO_INTO_BAG]);
    assert_eq!(autostore([INVENTORY, 23], SECOND_BAG), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(138, 1)]);
    assert_eq!(autostore([SECOND_BAG, 0], INVENTORY), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    assert_eq!(
        autostore([INVENTORY, 23], INVENTORY),
        [UNCHANGED],
        "the blade already sits in the backpack's first free slot"
    );

    assert_eq!(autostore([INVENTORY, 24], QUIVER), [0u8; 0]);
    assert_eq!(
        held(&shard, FIXTURE_JERKY),
        [(120, 20), (121, 5)],
        "the quiver's partial stack is topped up first"
    );
    assert_eq!(autostore([QUIVER, 1], INVENTORY), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 5), (120, 20)]);
    assert_eq!(
        autostore([INVENTORY, QUIVER], SECOND_BAG),
        [ONLY_EMPTY_BAGS]
    );

    move_by_sql(&shard, FIXTURE_BLADE, 15);
    assert_eq!(autostore([INVENTORY, 15], SECOND_BAG), [0u8; 0]);
    assert_eq!(
        held(&shard, FIXTURE_BLADE),
        [(138, 1)],
        "unequipped into the bag"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn autostore_distinguishes_any_bag_from_the_backpack_and_merges_before_moving() {
    let (shard, mut wire) = stage("autostore-any-bag");
    grant(&shard, FIXTURE_JERKY, 25);
    shard.assert_sql("UPDATE game_item_instance SET slot = 23 WHERE owner_guid = 1 AND slot = 121");
    let mut store =
        |bag| inventory_replies(&mut wire, CMSG_AUTOSTORE_BAG_ITEM, vec![INVENTORY, 23, bag]);
    let arrows = item_guid(&shard, 23);
    assert_eq!(store(INVENTORY), [inventory_error(UNCHANGED, arrows)]);
    assert!(store(ANY_BAG).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(120, 20), (121, 5)]);
    assert_eq!(item_guid(&shard, 121), arrows);

    // An existing partial stack takes precedence over a free slot in the quiver.
    shard.assert_sql(
        "UPDATE game_item_instance SET slot = 23, stack_count = 10 \
         WHERE owner_guid = 1 AND slot = 120",
    );
    assert!(store(ANY_BAG).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(121, 15)]);
    assert_eq!(item_guid(&shard, 121), arrows);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn autostore_validates_the_source_then_the_destination_before_unequipping() {
    let (shard, mut wire) = stage("autostore-refusals");
    grant(&shard, FIXTURE_BLADE, 1);
    let blade = item_guid(&shard, 23);
    let quiver = item_guid(&shard, QUIVER);
    let mut store = |slot, bag| {
        inventory_replies(
            &mut wire,
            CMSG_AUTOSTORE_BAG_ITEM,
            vec![INVENTORY, slot, bag],
        )
    };
    assert!(store(24, SECOND_BAG).is_empty());
    assert!(store(254, QUIVER).is_empty());
    for bag in [SECOND_BAG, 23] {
        assert_eq!(store(23, bag), [inventory_error(DOESNT_GO_TO_SLOT, 0)]);
    }
    for (slot, code, item) in [
        (23, DOESNT_GO_INTO_BAG, blade),
        (QUIVER, INTERNAL_BAG_ERROR, quiver),
    ] {
        assert_eq!(store(slot, QUIVER), [bag_error(code, item, QUIVER)]);
    }
    grant(&shard, FIXTURE_JERKY, 1);
    assert_eq!(
        store(QUIVER, SECOND_BAG),
        [inventory_error(DOESNT_GO_TO_SLOT, 0)]
    );
    assert_eq!(
        store(QUIVER, ANY_BAG),
        [inventory_error(ONLY_EMPTY_BAGS, quiver)]
    );
    assert_eq!(item_guid(&shard, QUIVER), quiver);
    assert_eq!(item_guid(&shard, 23), blade);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(120, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_granted_stack_never_tops_up_an_equipped_thrown_stack() {
    let (shard, _wire) = stage("bag-family-thrown");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2, subclass = 16, inventory_type = 25, \
         max_stack = 200 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_BLADE, 50);
    move_by_sql(&shard, FIXTURE_BLADE, 17);
    grant(&shard, FIXTURE_BLADE, 20);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(17, 50), (23, 20)]);
}

fn spawn_banker(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &SCENARIO_VENDOR_ENTRY.to_string(), "1"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {BANKER} WHERE entry = {SCENARIO_VENDOR_ENTRY}"
    ));
    let bankers = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
    ));
    number(&bankers[0], "guid")
}

fn open_bank(wire: &mut ReducerConnection, banker: u64) {
    wire.call(
        "native_world_receive",
        json!([CMSG_BANKER_ACTIVATE, banker.to_le_bytes()]),
    )
    .unwrap();
}

fn item_guid(shard: &Standalone, slot: u8) -> u64 {
    let rows = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = 1 AND slot = {slot}"
    ));
    number(&rows[0], "guid")
}

fn inventory_error(code: u8, item: u64) -> Vec<u8> {
    bag_error(code, item, 0)
}

fn bag_error(code: u8, item: u64, bag: u8) -> Vec<u8> {
    let mut body = vec![code];
    body.extend(item.to_le_bytes());
    body.extend([0; 8]); // No second item.
    body.push(bag);
    body
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bank_transfers_follow_the_open_banker_and_the_requested_direction() {
    let (shard, mut wire) = stage("bank-transfer");
    grant(&shard, FIXTURE_BLADE, 1);
    let blade = item_guid(&shard, 23);
    let banker = spawn_banker(&shard);
    for opcode in [CMSG_AUTOBANK_ITEM, CMSG_AUTOSTORE_BANK_ITEM] {
        assert!(inventory_replies(&mut wire, opcode, vec![INVENTORY, 24]).is_empty());
        assert_eq!(
            inventory_replies(&mut wire, opcode, vec![INVENTORY, 23]),
            [inventory_error(TOO_FAR_FROM_BANK, blade)]
        );
    }
    open_bank(&mut wire, banker);
    assert!(refusals(&mut wire, CMSG_AUTOSTORE_BANK_ITEM, vec![INVENTORY, 23]).is_empty());
    assert_eq!(item_guid(&shard, BANK_SLOT), blade);
    assert_eq!(
        inventory_replies(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, BANK_SLOT]),
        [inventory_error(UNCHANGED, blade)]
    );

    move_by_sql(&shard, FIXTURE_BLADE, BANK_SLOT + 1);
    assert!(refusals(
        &mut wire,
        CMSG_AUTOBANK_ITEM,
        vec![INVENTORY, BANK_SLOT + 1]
    )
    .is_empty());
    assert_eq!(item_guid(&shard, BANK_SLOT), blade);

    spawn_banker(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 50000 WHERE guid = {banker}"
    ));
    let other = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY} AND guid != {banker}"
    ));
    assert_eq!(
        inventory_replies(
            &mut wire,
            CMSG_AUTOSTORE_BANK_ITEM,
            vec![INVENTORY, BANK_SLOT]
        ),
        [inventory_error(TOO_FAR_FROM_BANK, blade)]
    );
    open_bank(&mut wire, number(&other[0], "guid"));
    assert!(refusals(
        &mut wire,
        CMSG_AUTOSTORE_BANK_ITEM,
        vec![INVENTORY, BANK_SLOT]
    )
    .is_empty());
    assert_eq!(item_guid(&shard, 23), blade);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn full_bank_and_full_bags_identify_the_unmoved_item() {
    let (shard, mut wire) = stage("bank-capacity");
    open_bank(&mut wire, spawn_banker(&shard));
    for count in [16, 8] {
        grant(&shard, FIXTURE_BLADE, u32::from(count));
        for slot in 23..23 + count {
            assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, slot]).is_empty());
        }
    }
    grant(&shard, FIXTURE_BLADE, 16);
    for (opcode, slot, code) in [
        (CMSG_AUTOBANK_ITEM, 23, BANK_FULL),
        (CMSG_AUTOSTORE_BANK_ITEM, 23, BANK_FULL),
        (CMSG_AUTOSTORE_BANK_ITEM, BANK_SLOT, INVENTORY_FULL),
    ] {
        let blade = item_guid(&shard, slot);
        assert_eq!(
            inventory_replies(&mut wire, opcode, vec![INVENTORY, slot]),
            [inventory_error(code, blade)]
        );
        assert_eq!(item_guid(&shard, slot), blade);
    }

    // A partial bank stack has room for two. Refuse the whole split if the third cannot fit.
    grant(&shard, FIXTURE_JERKY, 38);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = 1 AND slot = {BANK_SLOT}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {BANK_SLOT} WHERE owner_guid = 1 AND slot = 121"
    ));
    let arrows = item_guid(&shard, 120);
    let bank = item_guid(&shard, BANK_SLOT);
    assert_eq!(
        inventory_replies(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![QUIVER, 0, INVENTORY, BANK_SLOT, 3],
        ),
        [inventory_error(BANK_FULL, arrows)]
    );
    assert_eq!(held(&shard, FIXTURE_JERKY), [(BANK_SLOT, 18), (120, 20)]);
    assert_eq!(item_guid(&shard, 120), arrows);
    assert_eq!(item_guid(&shard, BANK_SLOT), bank);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bank_slot_purchases_charge_every_priced_row_then_refuse() {
    let (shard, mut wire) = stage("bank-slot-prices");
    let banker = spawn_banker(&shard);
    let state = || {
        let rows = shard.query_rows(
            "SELECT money, bank_bag_slots, player_bytes_2 FROM game_world_entity WHERE guid = 1",
        );
        let player = &rows[0];
        (
            number::<u32>(player, "money"),
            number::<u8>(player, "bank_bag_slots"),
            number::<u32>(player, "player_bytes_2").to_le_bytes()[2],
        )
    };
    shard.assert_call("debug_set_money", &["1", "361000"]);
    for _ in 0..4 {
        wire.call("debug_buy_bank_slot", json!([1, banker]))
            .unwrap();
    }
    assert_eq!(state(), (0, 4, 4));

    for (slot, price) in [(5, 500_000_u32), (6, 1_000_000)]
        .into_iter()
        .chain((7..=12).map(|slot| (slot, 999_999_999)))
    {
        shard.assert_call("debug_set_money", &["1", &(price - 1).to_string()]);
        let error = wire
            .call("debug_buy_bank_slot", json!([1, banker]))
            .unwrap_err();
        assert!(
            error.contains(&format!("[1] not enough money (need {price})")),
            "{error}"
        );
        assert_eq!(state(), (price - 1, slot - 1, slot - 1));

        shard.assert_call("debug_set_money", &["1", &price.to_string()]);
        wire.call("debug_buy_bank_slot", json!([1, banker]))
            .unwrap();
        assert_eq!(state(), (0, slot, slot));
    }
    let error = wire
        .call("debug_buy_bank_slot", json!([1, banker]))
        .unwrap_err();
    assert!(error.contains("[0] no bank bag slots left"), "{error}");
    assert_eq!(state(), (0, 12, 12));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn buying_a_bank_slot_from_self_requires_bank_command_access() {
    let (shard, mut wire) = stage("bank-slot-self");
    shard.assert_call("debug_set_money", &["1", "1000"]);
    for level in ["0", "1"] {
        shard.assert_call("set_gm_level", &["\"Tester\"", level]);
        let error = wire.call("debug_buy_bank_slot", json!([1, 1])).unwrap_err();
        assert!(error.contains("[2] target is not a banker"), "{error}");
    }
    shard.assert_call("set_gm_level", &["\"Tester\"", "2"]);
    let error = wire.call("debug_buy_bank_slot", json!([1, 2])).unwrap_err();
    assert!(error.contains("[2]"), "{error}");
    wire.call("debug_buy_bank_slot", json!([1, 1])).unwrap();
    let rows =
        shard.query_rows("SELECT money, bank_bag_slots FROM game_world_entity WHERE guid = 1");
    assert_eq!(number::<u32>(&rows[0], "money"), 0);
    assert_eq!(number::<u8>(&rows[0], "bank_bag_slots"), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bank_and_bags_top_up_partial_stacks_when_no_slot_is_empty() {
    let (shard, mut wire) = stage("bag-family-bank");
    grant(&shard, FIXTURE_JERKY, 85);
    grant(&shard, FIXTURE_BLADE, 15);
    assert_eq!(
        held(&shard, FIXTURE_JERKY),
        [(23, 5), (120, 20), (121, 20), (122, 20), (123, 20)]
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {BANK_SLOT} WHERE owner_guid = 1 AND slot = 23"
    ));
    grant(&shard, FIXTURE_BLADE, 1);
    shard.assert_sql(
        "UPDATE game_item_instance SET stack_count = 15 WHERE owner_guid = 1 AND slot = 123",
    );
    open_bank(&mut wire, spawn_banker(&shard));
    assert!(refusals(
        &mut wire,
        CMSG_AUTOSTORE_BANK_ITEM,
        vec![INVENTORY, BANK_SLOT]
    )
    .is_empty());
    assert_eq!(
        held(&shard, FIXTURE_JERKY),
        [(120, 20), (121, 20), (122, 20), (123, 20)],
        "the bank stack tops up the quiver's partial stack"
    );

    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {BANK_SLOT}, stack_count = 10 \
         WHERE owner_guid = 1 AND slot = 122"
    ));
    shard.assert_sql(
        "UPDATE game_item_instance SET stack_count = 5 WHERE owner_guid = 1 AND slot = 123",
    );
    assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![QUIVER, 3]).is_empty());
    assert_eq!(
        held(&shard, FIXTURE_JERKY),
        [(BANK_SLOT, 15), (120, 20), (121, 20)],
        "the bag stack tops up the bank's partial stack"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn armour_waits_out_combat_and_a_stun_but_a_weapon_does_not_wait_for_combat() {
    let (shard, mut wire) = stage("bag-family-combat");
    grant(&shard, RECRUITS_TUNIC, 1);
    grant(&shard, FIXTURE_BLADE, 1);
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(23, 1)]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {IN_COMBAT}, combat_active = true, \
         combat_until_ms = 4000000000000 WHERE guid = 1"
    ));

    assert_eq!(
        refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![INVENTORY, 23]),
        [NOT_IN_COMBAT]
    );
    let to_chest = vec![INVENTORY, CHEST, INVENTORY, 23];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, to_chest),
        [NOT_IN_COMBAT]
    );
    assert_eq!(
        refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![INVENTORY, 24]),
        [0u8; 0]
    );
    assert_eq!(held(&shard, FIXTURE_BLADE), [(MAIN_HAND, 1)]);

    shard.assert_sql(
        "UPDATE game_world_entity SET unit_flags = 0, combat_active = false, combat_until_ms = 0 \
         WHERE guid = 1",
    );
    control(&shard, A_CONTROL, M_STUN, P_MECHANIC, 0);
    assert_eq!(
        refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![INVENTORY, 23]),
        [YOU_ARE_STUNNED]
    );
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(23, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_swap_refused_on_the_return_move_names_the_displaced_item_first() {
    let (shard, mut wire) = stage("bag-swap-return-refused");
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, CHEST);
    grant(&shard, FIXTURE_BLADE, 1);
    let tunic = item_guid(&shard, CHEST);
    let blade = item_guid(&shard, 23);

    // The worn tunic goes to the backpack, but the blade cannot take the chest slot back.
    let replies = inventory_replies(
        &mut wire,
        CMSG_SWAP_ITEM,
        vec![INVENTORY, 23, INVENTORY, CHEST],
    );
    let [reply] = replies.as_slice() else {
        panic!("one refusal expected: {replies:?}");
    };
    assert_eq!(reply[1..9], blade.to_le_bytes(), "{reply:?}");
    assert_eq!(reply[9..17], tunic.to_le_bytes(), "{reply:?}");
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(CHEST, 1)]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);

    // Moving the blade toward the chest slot is the forward move: the source comes first.
    let replies = inventory_replies(
        &mut wire,
        CMSG_SWAP_ITEM,
        vec![INVENTORY, CHEST, INVENTORY, 23],
    );
    let [reply] = replies.as_slice() else {
        panic!("one refusal expected: {replies:?}");
    };
    assert_eq!(reply[1..9], blade.to_le_bytes(), "{reply:?}");
    assert_eq!(reply[9..17], tunic.to_le_bytes(), "{reply:?}");
}

fn control(shard: &Standalone, kind: u8, mechanic: i32, parameter_kind: u8, source: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FIXTURE_CONTROL),
            ("name", &"Fixture Control"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FIXTURE_CONTROL, 0)),
            ("spell_id", &FIXTURE_CONTROL),
            ("kind", &kind),
            ("target", &T_SELF),
            ("p_0", &mechanic),
            ("p_0_kind", &parameter_kind),
            ("p_1", &source),
        ],
    );
    shard.assert_call("debug_force_cast", &["1", &FIXTURE_CONTROL.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn split_fills_the_target_then_the_named_bag_and_refuses_invalid_counts_and_stacks() {
    let (shard, mut wire) = stage("bag-split-merge");
    grant(&shard, FIXTURE_BLADE, 1);
    grant(&shard, FIXTURE_JERKY, 35);
    shard.assert_sql("UPDATE game_item_instance SET slot = 24 WHERE owner_guid = 1 AND slot = 120");
    let mut split = |bag, slot, count| {
        refusals(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![INVENTORY, 24, bag, slot, count],
        )
    };
    assert_eq!(split(QUIVER, 1, 0), [0u8; 0]);
    assert_eq!(split(INVENTORY, 24, 1), [0u8; 0]);
    assert_eq!(split(QUIVER, 1, 20), [COULDNT_SPLIT]);
    assert_eq!(split(QUIVER, 1, 21), [SPLIT_TOO_MANY]);
    assert_eq!(split(INVENTORY, 23, 1), [ITEM_CANT_STACK]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 20), (121, 15)]);
    assert_eq!(split(QUIVER, 1, 3), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 17), (121, 18)]);
    assert_eq!(split(QUIVER, 1, 6), [0u8; 0]);
    assert_eq!(split(QUIVER, 1, 1), [ITEM_CANT_STACK]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 11), (120, 4), (121, 20)]);

    // Both stacks in the backpack. The overflow merges back into the reduced source.
    shard.assert_sql("UPDATE game_item_instance SET slot = 25, stack_count = 18 WHERE owner_guid = 1 AND slot = 121");
    assert_eq!(split(INVENTORY, 25, 5), [0u8; 0]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(24, 9), (25, 20), (120, 4)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn combat_blocks_removing_armour_and_bags_and_disarm_protects_both_sides_of_a_swap() {
    let (shard, mut wire) = stage("bag-unequip");
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, CHEST);
    grant(&shard, FIXTURE_BLADE, 1);
    move_by_sql(&shard, FIXTURE_BLADE, MAIN_HAND);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {IN_COMBAT}, combat_active = true, \
         combat_until_ms = 4000000000000 WHERE guid = 1"
    ));
    let swap = |from, to| vec![INVENTORY, to, INVENTORY, from];
    let destroy = |slot| vec![INVENTORY, slot, 1, 0, 0, 0];
    for slot in [CHEST, QUIVER] {
        assert_eq!(
            refusals(&mut wire, CMSG_SWAP_ITEM, swap(slot, 23)),
            [NOT_IN_COMBAT]
        );
        assert_eq!(
            refusals(
                &mut wire,
                CMSG_AUTOSTORE_BAG_ITEM,
                vec![INVENTORY, slot, INVENTORY]
            ),
            [NOT_IN_COMBAT]
        );
        assert_eq!(
            refusals(&mut wire, CMSG_DESTROYITEM, destroy(slot)),
            [NOT_IN_COMBAT]
        );
    }
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, swap(MAIN_HAND, 23)),
        [0u8; 0]
    );
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, swap(23, MAIN_HAND)),
        [0u8; 0]
    );
    grant(&shard, FIXTURE_BLADE, 1);
    control(&shard, A_DISARM, 0, P_NONE, 0);
    for body in [swap(MAIN_HAND, 23), swap(23, MAIN_HAND)] {
        assert_eq!(
            refusals(&mut wire, CMSG_SWAP_ITEM, body),
            [NOT_WHILE_DISARMED]
        );
    }
    assert_eq!(
        refusals(&mut wire, CMSG_DESTROYITEM, destroy(MAIN_HAND)),
        [NOT_WHILE_DISARMED]
    );
    assert_eq!(held(&shard, FIXTURE_BLADE), [(MAIN_HAND, 1), (23, 1)]);
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(CHEST, 1)]);
    assert_eq!(held(&shard, FIXTURE_REINS), [(QUIVER, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_character_can_rearrange_and_destroy_carried_items_but_cannot_swap_gear() {
    let (shard, mut wire) = stage("bag-dead");
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, CHEST);
    grant(&shard, FIXTURE_JERKY, 5);
    shard.assert_sql("UPDATE game_world_entity SET health = 0, dead = true WHERE guid = 1");
    assert_eq!(
        refusals(
            &mut wire,
            CMSG_SWAP_ITEM,
            vec![INVENTORY, 23, INVENTORY, CHEST]
        ),
        [YOU_ARE_DEAD]
    );
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(CHEST, 1)]);
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, vec![INVENTORY, 23, QUIVER, 0]),
        [0u8; 0]
    );
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 5)]);
    assert_eq!(
        refusals(&mut wire, CMSG_DESTROYITEM, vec![INVENTORY, 23, 0, 0, 0, 0]),
        [0u8; 0]
    );
    assert!(held(&shard, FIXTURE_JERKY).is_empty());
}

fn spare_bag(shard: &Standalone, capacity: u8) {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 1, subclass = 0, inventory_type = 18, \
         container_slots = {capacity}, bag_family = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(shard, FIXTURE_BLADE, 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spare_bag_must_take_every_stack_before_the_swap_packs_them_in_order() {
    let (shard, mut wire) = stage("bag-replace");
    spare_bag(&shard, 1);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET container_slots = 36 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, FIXTURE_JERKY, 21);
    let first = item_guid(&shard, 120);
    let second = item_guid(&shard, 121);
    shard.assert_sql("UPDATE game_item_instance SET slot = 72 WHERE slot = 121");
    let replace = vec![INVENTORY, QUIVER, INVENTORY, 23];
    let reverse = vec![INVENTORY, 23, INVENTORY, QUIVER];
    assert_eq!(refusals(&mut wire, CMSG_SWAP_ITEM, replace.clone()), [0x15]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = 1, container_slots = 2 WHERE entry = {FIXTURE_BLADE}"
    ));
    assert_eq!(refusals(&mut wire, CMSG_SWAP_ITEM, reverse.clone()), [0x05]);
    assert_eq!(held(&shard, FIXTURE_REINS), [(QUIVER, 1)]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 1)]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(72, 1), (120, 20)]);

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    let old = item_guid(&shard, QUIVER);
    let new = item_guid(&shard, 23);
    wire.drain_packets();
    wire.call("native_world_receive", json!([CMSG_SWAP_ITEM, reverse]))
        .unwrap();
    let packets = wire.drain_packets();
    for (item, previous, position) in [(first, 0, 0), (second, 35, 1)] {
        let mut fields = codec::update_mask::UpdateMaskValues::new();
        fields.set_u64(codec::update_mask::idx::ITEM_CONTAINED, new);
        for (opcode, body) in [
            codec::build_container_slot_values(old, previous, 0),
            codec::build_container_slot_values(new, position, item),
            codec::build_values_update_raw(item, &fields),
        ] {
            assert!(packets
                .iter()
                .any(|p| p.opcode == Some(opcode) && p.body == body));
        }
    }
    assert_eq!(held(&shard, FIXTURE_BLADE), [(QUIVER, 1)]);
    assert_eq!(item_guid(&shard, 120), first);
    assert_eq!(item_guid(&shard, 121), second);
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, replace).is_empty());
    assert_eq!(held(&shard, FIXTURE_REINS), [(QUIVER, 1)]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(120, 20), (121, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn worn_bags_keep_their_positions_and_release_open_loot_on_exchange() {
    let (shard, mut wire) = stage("bag-exchange");
    spare_bag(&shard, 36);
    let bag = item_guid(&shard, 23);
    wire.drain_packets();
    wire.call(
        "native_world_receive",
        json!([CMSG_AUTOEQUIP_ITEM, [INVENTORY, 23]]),
    )
    .unwrap();
    assert!(wire
        .drain_packets()
        .iter()
        .any(|packet| packet.opcode == Some(0x113) && packet.body == bag.to_le_bytes()));
    assert_eq!(item_guid(&shard, SECOND_BAG), bag);
    grant(&shard, FIXTURE_JERKY, 3);
    grant(&shard, RECRUITS_TUNIC, 1);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 4, inventory_type = 0, money_min = 7, \
         money_max = 7 WHERE entry = {RECRUITS_TUNIC}"
    ));
    move_by_sql(&shard, RECRUITS_TUNIC, 76); // Second bag, position 35.
    let loot = item_guid(&shard, 76);
    let open = || {
        number::<u64>(
            &shard.query_rows("SELECT open_loot FROM game_native_player WHERE character_guid = 1")
                [0],
            "open_loot",
        )
    };
    assert!(refusals(&mut wire, 0x0ac, vec![SECOND_BAG, 35]).is_empty());
    assert_eq!(open(), loot);
    let swap = |to, from| vec![INVENTORY, to, INVENTORY, from];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, swap(23, SECOND_BAG)),
        [ONLY_EMPTY_BAGS]
    );
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, swap(22, SECOND_BAG)).is_empty());
    assert_eq!(item_guid(&shard, 116), loot);
    assert_eq!(open(), loot);
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, swap(QUIVER, 22)).is_empty());
    assert_eq!(open(), 0);
    assert_eq!(item_guid(&shard, QUIVER), bag);
    assert_eq!(item_guid(&shard, 72), loot);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(174, 3)]);
    assert_eq!(
        refusals(
            &mut wire,
            CMSG_SWAP_ITEM,
            vec![INVENTORY, QUIVER, QUIVER, 35]
        ),
        [0x05]
    );
    assert_eq!(item_guid(&shard, 72), loot);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn relics_require_their_class_for_both_guid_and_automatic_equip() {
    let (shard, mut wire) = stage("bag-relics");
    grant(&shard, RECRUITS_TUNIC, 1);
    let relic = item_guid(&shard, 23);
    let equip = |slot| {
        let mut body = relic.to_le_bytes().to_vec();
        body.push(slot);
        body
    };
    for (class, subclass) in [(2, 7), (11, 8), (7, 9), (9, 0)] {
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET class = 4, subclass = {subclass}, inventory_type = 28, \
             allowed_class = 2047 WHERE entry = {RECRUITS_TUNIC}"
        ));
        shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 257 WHERE guid = 1");
        assert_eq!(refusals(&mut wire, 0x10f, equip(17)), [0x14]);
        assert_eq!(item_guid(&shard, 23), relic);
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_bytes_0 = {} WHERE guid = 1",
            1 + class * 256
        ));
        assert!(refusals(&mut wire, 0x10f, equip(24)).is_empty());
        assert_eq!(item_guid(&shard, 23), relic);
        assert!(refusals(&mut wire, 0x10f, equip(17)).is_empty());
        assert_eq!(item_guid(&shard, 17), relic);
        move_by_sql(&shard, RECRUITS_TUNIC, 23);
        assert!(refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![INVENTORY, 23]).is_empty());
        assert_eq!(item_guid(&shard, 17), relic);
        move_by_sql(&shard, RECRUITS_TUNIC, 23);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn combat_weapon_switches_start_the_class_timer_and_global_cooldown() {
    let (shard, mut wire) = stage("bag-switch");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    grant(&shard, FIXTURE_BLADE, 1);
    grant(&shard, FIXTURE_BLADE, 1);
    let equip = vec![INVENTORY, MAIN_HAND, INVENTORY, 23];
    for (class, spell, ticks) in [(1, 6119u32, 30), (4, 6123, 20)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Weapon Switch"),
                ("gcd_ms", &(ticks * 50)),
                ("gcd_category", &133),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_bytes_0 = {}, unit_flags = {IN_COMBAT}, \
             combat_active = true, combat_until_ms = 4000000000000 WHERE guid = 1",
            1 + class * 256
        ));
        wire.drain_packets();
        wire.call("native_world_receive", json!([CMSG_SWAP_ITEM, equip]))
            .unwrap();
        let mut expected = 1u64.to_le_bytes().to_vec();
        expected.extend(spell.to_le_bytes());
        expected.extend(0u32.to_le_bytes());
        assert!(wire
            .drain_packets()
            .iter()
            .any(|packet| packet.opcode == Some(0x134) && packet.body == expected));
        assert_eq!(
            shard
                .query_rows(
                    "SELECT * FROM game_global_cooldown WHERE caster_guid = 1 AND category = 133"
                )
                .len(),
            1
        );
        let swap = vec![INVENTORY, MAIN_HAND, INVENTORY, 24];
        shard.assert_call("debug_advance_roll_batch", &[&(ticks - 1).to_string()]);
        assert_eq!(refusals(&mut wire, CMSG_SWAP_ITEM, swap.clone()), [0x27]);
        let next = item_guid(&shard, 24);
        shard.assert_call("debug_advance_roll_batch", &["1"]);
        assert!(refusals(&mut wire, CMSG_SWAP_ITEM, swap).is_empty());
        assert_eq!(item_guid(&shard, MAIN_HAND), next);
        shard.assert_call("debug_advance_roll_batch", &[&ticks.to_string()]);
        assert!(refusals(
            &mut wire,
            CMSG_SWAP_ITEM,
            vec![INVENTORY, 23, INVENTORY, MAIN_HAND]
        )
        .is_empty());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auto_equip_finds_room_outside_a_bag_that_rejects_the_displaced_item() {
    let (shard, mut wire) = stage("bag-auto-return");
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, CHEST);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 5, \
         bag_family = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_BLADE, 1);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(120, 1)]);
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, vec![INVENTORY, CHEST, QUIVER, 0]),
        [DOESNT_GO_INTO_BAG]
    );
    assert!(refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![QUIVER, 0]).is_empty());
    assert_eq!(held(&shard, FIXTURE_BLADE), [(CHEST, 1)]);
    assert_eq!(held(&shard, RECRUITS_TUNIC), [(23, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_target_and_an_equipped_stack_swap_instead_of_merging() {
    let (shard, mut wire) = stage("bag-stack-swap");
    grant(&shard, FIXTURE_JERKY, 23);
    let full = item_guid(&shard, 120);
    let partial = item_guid(&shard, 121);
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, vec![QUIVER, 0, QUIVER, 1]).is_empty());
    assert_eq!(item_guid(&shard, 120), partial);
    assert_eq!(item_guid(&shard, 121), full);

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2, subclass = 14, inventory_type = 25 WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_sql("UPDATE game_item_instance SET slot = 17 WHERE slot = 120");
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, vec![INVENTORY, 17, QUIVER, 1]).is_empty());
    assert_eq!(item_guid(&shard, 17), full);
    assert_eq!(item_guid(&shard, 121), partial);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(17, 20), (121, 3)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn moving_a_stack_recreates_it_detached_then_in_its_new_container_with_charges() {
    let (shard, mut wire) = stage("bag-move-creates");
    grant(&shard, FIXTURE_JERKY, 4);
    let item = item_guid(&shard, 120);
    let bag = item_guid(&shard, QUIVER);
    for (body, container) in [
        (vec![INVENTORY, 23, QUIVER, 0], 1),
        (vec![QUIVER, 0, INVENTORY, 23], bag),
    ] {
        wire.drain_packets();
        wire.call("native_world_receive", json!([CMSG_SWAP_ITEM, body]))
            .unwrap();
        let packets = wire.drain_packets();
        let creates = [0, container].map(|contained| {
            let expected = codec::build_item_create_object(&codec::ItemInstanceView {
                guid: item,
                owner_guid: 1,
                contained_guid: Some(contained),
                entry: FIXTURE_JERKY,
                stack_count: 4,
                spell_charges: [-1, 0, 0, 0, 0],
                ..Default::default()
            })
            .packet();
            packets
                .iter()
                .position(|p| p.opcode == Some(expected.opcode) && p.body == expected.body)
                .expect("item create")
        });
        assert!(creates[0] < creates[1]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn splitting_to_a_bag_merges_then_fills_without_losing_the_source() {
    let (shard, mut wire) = stage("bag-split-autostore");
    grant(&shard, FIXTURE_JERKY, 38);
    shard.assert_sql("UPDATE game_item_instance SET slot = 23 WHERE owner_guid = 1 AND slot = 120");
    let source = item_guid(&shard, 23);
    let partial = item_guid(&shard, 121);
    assert_eq!(
        inventory_replies(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![SECOND_BAG, 0, QUIVER, 1, 1]
        ),
        [inventory_error(0x17, 0)]
    );
    assert_eq!(
        inventory_replies(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![INVENTORY, 23, SECOND_BAG, u8::MAX, 5],
        ),
        [inventory_error(DOESNT_GO_TO_SLOT, 0)]
    );
    let mut split = |bag, count| {
        refusals(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![INVENTORY, 23, bag, u8::MAX, count],
        )
    };
    assert_eq!(split(QUIVER, 20), [COULDNT_SPLIT]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 20), (121, 18)]);
    assert!(split(QUIVER, 5).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 15), (120, 3), (121, 20)]);
    assert_eq!(item_guid(&shard, 23), source);
    assert_eq!(item_guid(&shard, 121), partial);
    assert!(split(INVENTORY, 2).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 15), (120, 3), (121, 20)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn splitting_to_equipment_binds_only_the_new_stack_and_never_displaces_a_target() {
    let (shard, mut wire) = stage("bag-split-equip");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 2, subclass = 14, inventory_type = 25, \
         bonding = 2, max_stack = 20 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_BLADE, 15);
    let source = item_guid(&shard, 23);
    let mut split = |slot| {
        refusals(
            &mut wire,
            CMSG_SPLIT_ITEM,
            vec![INVENTORY, 23, INVENTORY, slot, 5],
        )
    };
    assert_eq!(split(CHEST), [0x14]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(23, 15)]);
    assert!(split(17).is_empty());
    let equipped = item_guid(&shard, 17);
    assert_ne!(source, equipped);
    assert_eq!(split(17), [0x14]);
    assert_eq!(held(&shard, FIXTURE_BLADE), [(17, 5), (23, 10)]);
    assert_eq!(item_guid(&shard, 23), source);
    assert_eq!(item_guid(&shard, 17), equipped);
    let bound = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = 1 \
         AND entry = {FIXTURE_BLADE} AND soulbound = true"
    ));
    assert_eq!(bound.len(), 1);
    assert_eq!(number::<u64>(&bound[0], "guid"), equipped);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn purchased_bank_bags_keep_positions_through_swaps_splits_and_withdrawal() {
    let (shard, mut wire) = stage("bank-bag-addresses");
    let banker = spawn_banker(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET container_slots = 36 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, FIXTURE_JERKY, 10);
    let quiver = item_guid(&shard, QUIVER);
    let arrows = item_guid(&shard, 120);
    let mount = vec![INVENTORY, 63, INVENTORY, QUIVER];
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, mount.clone()),
        [TOO_FAR_FROM_BANK]
    );
    open_bank(&mut wire, banker);
    assert_eq!(refusals(&mut wire, CMSG_SWAP_ITEM, mount.clone()), [0x22]);
    shard.assert_call("debug_set_money", &["1", "1000"]);
    wire.call("debug_buy_bank_slot", json!([1, banker]))
        .unwrap();
    assert!(refusals(&mut wire, CMSG_SWAP_ITEM, mount).is_empty());

    let contents = || {
        let rows = shard.query_rows(
            "SELECT bank_position, stack_count FROM game_item_instance WHERE owner_guid = 1 AND slot = 63"
        );
        let mut rows: Vec<(u8, u32)> = rows
            .iter()
            .map(|row| (number(row, "bank_position"), number(row, "stack_count")))
            .collect();
        rows.sort_unstable();
        rows
    };
    assert_eq!(contents(), [(0, 1), (1, 10)]);
    assert!(refusals(&mut wire, CMSG_SPLIT_ITEM, vec![63, 0, 63, 35, 4]).is_empty());
    assert_eq!(contents(), [(0, 1), (1, 6), (36, 4)]);
    assert_eq!(
        refusals(&mut wire, CMSG_DESTROYITEM, vec![INVENTORY, 63, 0, 0, 0, 0]),
        [ONLY_EMPTY_BAGS]
    );
    assert!(refusals(&mut wire, CMSG_AUTOSTORE_BANK_ITEM, vec![63, 35]).is_empty());
    assert_eq!(contents(), [(0, 1), (1, 6)]);
    assert_eq!(held(&shard, FIXTURE_JERKY), [(23, 4), (63, 6)]);
    assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, 23]).is_empty());
    assert_eq!(contents(), [(0, 1), (1, 10)]);
    wire.drain_packets();
    wire.call(
        "native_world_receive",
        json!([CMSG_SWAP_ITEM, [63, 35, 63, 0]]),
    )
    .unwrap();
    let packets = wire.drain_packets();
    for (opcode, body) in [
        codec::build_container_slot_values(quiver, 0, 0),
        codec::build_container_slot_values(quiver, 35, arrows),
    ] {
        assert!(packets
            .iter()
            .any(|packet| packet.opcode == Some(opcode) && packet.body == body));
    }
    for guid in [0, arrows] {
        let (_, body) = codec::build_inv_slot_values(1, 63, guid).unwrap();
        assert!(packets.iter().all(|packet| packet.body != body));
    }
    assert!(refusals(
        &mut wire,
        CMSG_SWAP_ITEM,
        vec![INVENTORY, QUIVER, INVENTORY, 63]
    )
    .is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(72, 10)]);
    assert!(contents().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auto_bank_prefers_a_matching_bank_bag_and_rejects_the_wrong_family() {
    let (shard, mut wire) = stage("bank-bag-family");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 2 WHERE entry = {FIXTURE_REINS}"
    ));
    open_bank(&mut wire, spawn_banker(&shard));
    shard.assert_sql("UPDATE game_world_entity SET bank_bag_slots = 6 WHERE guid = 1");
    assert!(refusals(
        &mut wire,
        CMSG_SWAP_ITEM,
        vec![INVENTORY, 68, INVENTORY, QUIVER]
    )
    .is_empty());
    assert_eq!(shard.query_rows("SELECT guid FROM game_item_instance WHERE owner_guid = 1 AND slot = 68 AND soulbound = true").len(), 1);
    grant(&shard, FIXTURE_JERKY, 5);
    assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, 23]).is_empty());
    assert_eq!(held(&shard, FIXTURE_JERKY), [(68, 5)]);
    grant(&shard, FIXTURE_BLADE, 1);
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, vec![68, 1, INVENTORY, 23]),
        [DOESNT_GO_INTO_BAG]
    );
    assert_eq!(
        refusals(&mut wire, CMSG_SWAP_ITEM, vec![68, 4, INVENTORY, 23]),
        [DOESNT_GO_TO_SLOT]
    );
    assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, 23]).is_empty());
    assert_eq!(held(&shard, FIXTURE_BLADE), [(BANK_SLOT, 1)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn self_bank_requires_command_access_then_clears_feign_and_allows_transfers() {
    let (shard, mut wire) = stage("bank-command-session");
    grant(&shard, FIXTURE_BLADE, 1);
    let blade = item_guid(&shard, 23);
    shard.assert_call("set_gm_level", &["\"Tester\"", "1"]);
    control(&shard, A_FLAG, 0, P_FLAG, 66); // SPELL_AURA_FEIGN_DEATH
    let feigning = || {
        !shard
            .query_rows(&format!(
        "SELECT spell_id FROM game_aura WHERE target_guid = 1 AND spell_id = {FIXTURE_CONTROL}"
    ))
            .is_empty()
    };
    assert!(feigning());
    wire.drain_packets();
    open_bank(&mut wire, 1);
    assert!(!wire.drain_packets().iter().any(|p| p.opcode == Some(0x1b8)));
    assert!(feigning());
    assert_eq!(
        refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, 23]),
        [TOO_FAR_FROM_BANK]
    );

    shard.assert_call("set_gm_level", &["\"Tester\"", "2"]);
    open_bank(&mut wire, 1);
    assert!(wire
        .drain_packets()
        .iter()
        .any(|p| p.opcode == Some(0x1b8) && p.body == 1u64.to_le_bytes()));
    assert!(!feigning());
    assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, 23]).is_empty());
    assert_eq!(item_guid(&shard, BANK_SLOT), blade);
    assert!(refusals(
        &mut wire,
        CMSG_AUTOSTORE_BANK_ITEM,
        vec![INVENTORY, BANK_SLOT]
    )
    .is_empty());
    assert_eq!(item_guid(&shard, 23), blade);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auto_equip_from_a_special_bank_bag_returns_displaced_gear_only_to_the_bank() {
    let (shard, mut wire) = stage("bank-auto-return");
    open_bank(&mut wire, spawn_banker(&shard));
    shard.assert_sql("UPDATE game_world_entity SET bank_bag_slots = 1 WHERE guid = 1");
    for count in [16, 8] {
        grant(&shard, FIXTURE_BLADE, u32::from(count));
        for slot in 23..23 + count {
            assert!(refusals(&mut wire, CMSG_AUTOBANK_ITEM, vec![INVENTORY, slot]).is_empty());
        }
    }
    grant(&shard, RECRUITS_TUNIC, 1);
    move_by_sql(&shard, RECRUITS_TUNIC, CHEST);
    let tunic = item_guid(&shard, CHEST);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 4, subclass = 1, inventory_type = 5, \
         bag_family = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    grant(&shard, FIXTURE_BLADE, 1);
    let blade = item_guid(&shard, 120);
    let bag = item_guid(&shard, QUIVER);
    assert!(refusals(
        &mut wire,
        CMSG_SWAP_ITEM,
        vec![INVENTORY, 63, INVENTORY, QUIVER]
    )
    .is_empty());

    // GetItemByGuid finds the contents but skips the mounted bank bag itself.
    let equip = |guid: u64, slot: u8| {
        let mut body = guid.to_le_bytes().to_vec();
        body.push(slot);
        body
    };
    assert!(refusals(&mut wire, 0x10f, equip(bag, QUIVER)).is_empty());
    assert_eq!(held(&shard, FIXTURE_REINS), [(63, 1)]);
    for (opcode, body, reason, bag_slot) in [
        (0x10f, equip(blade, CHEST), DOESNT_GO_INTO_BAG, 63),
        (CMSG_AUTOEQUIP_ITEM, vec![63, 0], BANK_FULL, 0),
    ] {
        let mut expected = vec![reason];
        expected.extend(tunic.to_le_bytes());
        expected.extend(blade.to_le_bytes());
        expected.push(bag_slot);
        assert_eq!(inventory_replies(&mut wire, opcode, body), [expected]);
        assert_eq!(item_guid(&shard, CHEST), tunic);
    }

    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1 AND slot = 39");
    assert!(refusals(&mut wire, CMSG_AUTOEQUIP_ITEM, vec![63, 0]).is_empty());
    assert_eq!(item_guid(&shard, CHEST), blade);
    assert_eq!(item_guid(&shard, BANK_SLOT), tunic);
}
