// Set Ammo against vmangos d9173eca HandleSetAmmoOpcode, Player::SetAmmo and Player::CanUseAmmo;
// the ranged strike's use of the choice is in trade_offered_items.rs, which stages one.
mod support;

use lyracore_package_delta::packed_race_class_id;
use serde_json::json;
use support::{number, ReducerConnection, Standalone};

const CMSG_PING: u32 = 0x01DC;
const CMSG_SET_AMMO: u32 = 0x0268;
const CMSG_SET_ACTIONBAR_TOGGLES: u32 = 0x02BF;
const SMSG_UPDATE_OBJECT: u16 = 0x00A9;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x0112;
const ARROWS: u32 = 900_801;
const SPARE_ARROWS: u32 = 900_802;
const STEEL_BAR: u32 = 900_803;
const HIGH_LEVEL_ARROWS: u32 = 900_804;

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn account(shard: &Standalone, name: &str) -> String {
    let username = name.to_uppercase();
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone()
}

fn create(shard: &Standalone, account: &str, name: &str, race: u8, class: u8) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
            &format!("\"{name}\""),
            &race.to_string(),
            &class.to_string(),
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

fn enter(shard: &Standalone, name: &str) -> (u64, ReducerConnection) {
    let account = account(shard, name);
    let guid = create(shard, &account, name, 1, 1);
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection.drain_packets();
    (guid, connection)
}

fn request(connection: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<(u16, Vec<u8>)> {
    connection
        .call("native_world_receive", json!([CMSG_PING, vec![0u8; 8]]))
        .unwrap();
    connection.drain_packets();
    if let Err(reason) = connection.call("native_world_receive", json!([opcode, body])) {
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(reason.strip_prefix("native_reply:").expect(&reason)).unwrap();
        connection
            .call("native_world_reply", json!([replies]))
            .unwrap();
    }
    connection
        .drain_packets()
        .into_iter()
        .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
        .collect()
}

fn template(
    shard: &Standalone,
    entry: u32,
    class: u8,
    subclass: u8,
    inventory_type: u8,
    level: u32,
) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &entry),
            ("name", &"Fixture item"),
            ("class", &class),
            ("subclass", &subclass),
            ("inventory_type", &inventory_type),
            ("max_stack", &200u32),
            ("required_level", &level),
        ],
    );
}

fn ammo_ids(shard: &Standalone, guid: u64) -> Vec<String> {
    shard
        .query_rows(&format!(
            "SELECT ammo_id FROM game_character_client_state WHERE character_guid = {guid}"
        ))
        .into_iter()
        .map(|row| row["ammo_id"].clone())
        .collect()
}

fn set_ammo(connection: &mut ReducerConnection, item: u32) -> Vec<(u16, Vec<u8>)> {
    request(connection, CMSG_SET_AMMO, item.to_le_bytes().to_vec())
}

/// The VALUES updates among `packets` whose body carries `item` as a little-endian word.
fn updates_naming(packets: &[(u16, Vec<u8>)], item: u32) -> usize {
    let word = item.to_le_bytes();
    packets
        .iter()
        .filter(|(opcode, body)| {
            *opcode == SMSG_UPDATE_OBJECT && body.windows(4).any(|window| window == word)
        })
        .count()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chosen_ammunition_is_kept_sent_to_its_owner_and_cleared_by_zero() {
    let shard = realm("ammunition-choose");
    template(&shard, ARROWS, 6, 2, 24, 0);
    template(&shard, SPARE_ARROWS, 6, 2, 24, 0);
    let (guid, mut connection) = enter(&shard, "Archer");
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &ARROWS.to_string(), "20"],
    );
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &SPARE_ARROWS.to_string(), "20"],
    );

    let chosen = set_ammo(&mut connection, ARROWS);
    assert_eq!(ammo_ids(&shard, guid), [ARROWS.to_string()]);
    assert_eq!(
        updates_naming(&chosen, ARROWS),
        1,
        "PLAYER_AMMO_ID reaches its owner"
    );

    let again = set_ammo(&mut connection, ARROWS);
    assert_eq!(
        updates_naming(&again, ARROWS),
        0,
        "vmangos returns when the choice is unchanged"
    );

    set_ammo(&mut connection, SPARE_ARROWS);
    assert_eq!(ammo_ids(&shard, guid), [SPARE_ARROWS.to_string()]);

    let cleared = set_ammo(&mut connection, 0);
    assert!(ammo_ids(&shard, guid).is_empty());
    assert!(
        cleared
            .iter()
            .any(|(opcode, _)| *opcode == SMSG_UPDATE_OBJECT),
        "an emptied PLAYER_AMMO_ID reaches its owner"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn set_ammo_refuses_what_the_character_does_not_carry_or_cannot_use_as_ammunition() {
    let shard = realm("ammunition-refused");
    template(&shard, ARROWS, 6, 2, 24, 0);
    template(&shard, STEEL_BAR, 7, 0, 0, 0);
    template(&shard, HIGH_LEVEL_ARROWS, 6, 2, 24, 60);
    let (guid, mut connection) = enter(&shard, "Archer");
    for entry in [STEEL_BAR, HIGH_LEVEL_ARROWS] {
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &entry.to_string(), "5"],
        );
    }

    for item in [ARROWS, STEEL_BAR, HIGH_LEVEL_ARROWS] {
        let refused = set_ammo(&mut connection, item);
        assert!(
            refused
                .iter()
                .any(|(opcode, _)| *opcode == SMSG_INVENTORY_CHANGE_FAILURE),
            "item {item} is refused"
        );
        assert!(
            ammo_ids(&shard, guid).is_empty(),
            "item {item} chose nothing"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rogue_equips_the_whole_starting_stack() {
    const KNIVES: u32 = 2947;
    let shard = realm("rogue-starting-stack");
    template(&shard, KNIVES, 2, 16, 25, 0);
    shard.insert_row(
        "game_start_item",
        &[
            ("id", &1u64),
            ("race_class", &(packed_race_class_id(1, 4) as u16)),
            ("item_entry", &KNIVES),
            ("count", &100u32),
        ],
    );
    let account = account(&shard, "Rogue");
    let guid = create(&shard, &account, "Rogue", 1, 4);
    let items = shard.query_rows(&format!(
        "SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = {guid} AND entry = {KNIVES}"
    ));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["slot"], "17");
    assert_eq!(items[0]["stack_count"], "100");
    assert!(ammo_ids(&shard, guid).iter().all(|id| id == "0"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_hunters_starting_ammunition_is_its_chosen_ammunition() {
    const HUMAN: u8 = 1;
    const HUNTER: u8 = 3;
    let shard = realm("ammunition-start");
    template(&shard, ARROWS, 6, 2, 24, 0);
    shard.insert_row(
        "game_start_item",
        &[
            ("id", &1u64),
            ("race_class", &(packed_race_class_id(HUMAN, HUNTER) as u16)),
            ("item_entry", &ARROWS),
            ("count", &100u32),
        ],
    );
    let account = account(&shard, "Hunter");
    let guid = create(&shard, &account, "Hunter", HUMAN, HUNTER);

    assert_eq!(ammo_ids(&shard, guid), [ARROWS.to_string()]);
    let items = shard.query_rows(&format!(
        "SELECT slot, stack_count FROM game_item_instance WHERE owner_guid = {guid} AND entry = {ARROWS}"
    ));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["slot"], "23");
    assert_eq!(items[0]["stack_count"], "100");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_repair_after_a_publish_chooses_carried_ammunition_once() {
    const BOW: u32 = 900_805;
    const BULLETS: u32 = 900_806;
    const RANGED_SLOT: u8 = 17;
    let shard = realm("ammunition-backfill");
    let (guid, _connection) = enter(&shard, "Veteran");
    template(&shard, ARROWS, 6, 2, 24, 0);
    template(&shard, BULLETS, 6, 3, 24, 0);
    template(&shard, BOW, 2, 2, 15, 0);
    // Bullets sit in a lower slot than the arrows, and the equipped bow cannot fire bullets.
    for (entry, slot) in [(BOW, RANGED_SLOT), (BULLETS, 30), (ARROWS, 31)] {
        let count = if entry == BOW { "1" } else { "50" };
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &entry.to_string(), count],
        );
        shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {slot}, soulbound = false \
             WHERE owner_guid = {guid} AND entry = {entry}"
        ));
    }
    let account: u64 = number(
        &shard.query_rows(&format!(
            "SELECT account_id FROM game_character WHERE guid = {guid}"
        ))[0],
        "account_id",
    );
    // A Character from before the publish has no row, and the repair has not run yet.
    shard.assert_sql("DELETE FROM game_character_client_state");
    shard.assert_sql("DELETE FROM game_account_tutorial");
    shard.assert_sql("DELETE FROM game_import_meta WHERE family = 'client_state_backfill'");
    let tutorial_rows = || {
        shard.query_rows(&format!(
            "SELECT flags FROM game_account_tutorial WHERE account_id = {account}"
        ))
    };
    assert!(ammo_ids(&shard, guid).is_empty());

    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        ammo_ids(&shard, guid),
        [ARROWS.to_string()],
        "the arrows the bow fires win over the bullets in the lower slot"
    );
    let tutorials = tutorial_rows();
    assert_eq!(tutorials.len(), 1);
    assert_eq!(
        tutorials[0]["flags"]
            .to_string()
            .matches("4294967295")
            .count(),
        8,
        "every hint stays seen, as it was sent before"
    );

    // The Character puts its ammunition away; a second repair must not choose it again.
    shard.assert_call("debug_set_ammo", &[&guid.to_string(), "0"]);
    assert!(ammo_ids(&shard, guid).is_empty());
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(ammo_ids(&shard, guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_repair_chooses_ammunition_for_a_character_that_only_toggled_an_action_bar() {
    let shard = realm("ammunition-backfill-bars");
    let (guid, mut connection) = enter(&shard, "Veteran");
    template(&shard, ARROWS, 6, 2, 24, 0);
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &ARROWS.to_string(), "50"],
    );
    shard.assert_sql("DELETE FROM game_character_client_state");
    shard.assert_sql("DELETE FROM game_import_meta WHERE family = 'client_state_backfill'");
    // The Character logged in between the publish and the repair and toggled an action bar.
    request(&mut connection, CMSG_SET_ACTIONBAR_TOGGLES, vec![2]);

    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(ammo_ids(&shard, guid), [ARROWS.to_string()]);
    let rows = shard.query_rows(&format!(
        "SELECT action_bars FROM game_character_client_state WHERE character_guid = {guid}"
    ));
    assert_eq!(rows[0]["action_bars"], "2");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn starting_quivers_and_pouches_take_the_matching_stack_and_leave_food_in_the_backpack() {
    let shard = realm("starting-ammo-bags");
    for (race, name, bag, ammo, subclass, family) in [
        (2u8, "Bowhunter", 2101u32, 2512u32, 2u8, 1u32),
        (3, "Gunhunter", 2102, 2516, 3, 2),
    ] {
        let key = packed_race_class_id(race, 3) as u16;
        shard.insert_row(
            "game_item_template",
            &[
                ("entry", &bag),
                ("name", &"Ammo bag"),
                ("class", &11),
                ("subclass", &subclass),
                ("inventory_type", &18),
                ("container_slots", &6),
                ("bag_family", &family),
                ("max_stack", &1),
            ],
        );
        template(&shard, ammo, 6, subclass, 24, 0);
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET bag_family = {family} WHERE entry = {ammo}"
        ));
        let mut outfit = [(6948, 1), (ammo, 200), (52, 5), (bag, 1)];
        if race == 3 {
            outfit.swap(1, 3);
        }
        for (index, (entry, count)) in outfit.into_iter().enumerate() {
            shard.insert_row(
                "game_start_item",
                &[
                    ("id", &(u64::from(key) * 10 + index as u64)),
                    ("race_class", &key),
                    ("item_entry", &entry),
                    ("count", &count),
                ],
            );
        }
        let owner = create(&shard, &account(&shard, name), name, race, 3);
        assert_eq!(ammo_ids(&shard, owner), [ammo.to_string()]);
        let rows = shard.query_rows(&format!(
            "SELECT entry,slot,stack_count FROM game_item_instance WHERE owner_guid = {owner}"
        ));
        assert_eq!(rows.len(), 4);
        let inside = lyracore_shared::item::bag_content_slot(19, 0).unwrap();
        for (entry, slot, count) in [
            (bag, 19, 1),
            (ammo, inside, 200),
            (6948, 23, 1),
            (52, 24, 5),
        ] {
            let item = rows
                .iter()
                .find(|r| r["entry"] == entry.to_string())
                .unwrap();
            assert_eq!(item["slot"], slot.to_string(), "{entry}");
            assert_eq!(item["stack_count"], count.to_string());
        }
    }
}
