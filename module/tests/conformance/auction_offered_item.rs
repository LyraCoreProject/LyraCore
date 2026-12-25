use lyracore_test_support::actor;

use super::buy_in_slot::{money, request};
use super::{enter, fixture, Standalone};
use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, SCENARIO_VENDOR_ENTRY};

const CMSG_AUCTION_SELL_ITEM: u32 = 0x256;
const CMSG_AUCTION_REMOVE_ITEM: u32 = 0x257;
const CMSG_AUCTION_PLACE_BID: u32 = 0x25a;
const SMSG_AUCTION_COMMAND_RESULT: u16 = 0x25b;
const AUCTIONEER_AND_VENDOR: u32 = 4100;
// Auction 0, action Started, result ErrInventory, then InventoryResult ItemNotFound as one byte.
const NOT_TRADEABLE_REPLY: [u8; 13] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0x17];
// Auction 0, action Started, then result ErrItemNotFound: vmangos answers a zero item guid so.
const ZERO_GUID_REPLY: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0];
const SELLER_MONEY: u32 = 50_000;

/// A Character with `SELLER_MONEY` copper at an Auctioneer that has an Auction House.
fn auction_fixture(name: &str) -> (Standalone, u64, String, u64) {
    let (shard, guid, account) = fixture(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&guid.to_string(), &SCENARIO_VENDOR_ENTRY.to_string(), "2.0"],
    );
    let auctioneer: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap();
    // Once any faction template exists, a trade needs both Characters' templates to be friendly.
    let player_faction = shard.query_rows(&format!(
        "SELECT faction_template FROM game_world_entity WHERE guid = {guid}"
    ))[0]["faction_template"]
        .clone();
    shard.assert_sql(&format!(
        "DELETE FROM game_faction_template WHERE id = {player_faction} OR id = 5090001"
    ));
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &player_faction),
            ("faction", &1),
            ("faction_group", &3),
            ("friend_group", &2),
            ("enemy_group", &12),
        ],
    );
    shard.insert_row("game_faction_template", &[("id", &5090001)]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {AUCTIONEER_AND_VENDOR}, \
         faction_template = 5090001 WHERE guid = {auctioneer}"
    ));
    if shard
        .query_rows("SELECT * FROM game_auction_house WHERE id = 7")
        .is_empty()
    {
        shard.insert_row(
            "game_auction_house",
            &[
                ("id", &7),
                ("deposit_rate", &15),
                ("consignment_rate", &5),
                ("name", &"Offered item auction"),
            ],
        );
    }

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = {SELLER_MONEY} WHERE guid = {guid}"
    ));
    (shard, guid, account, auctioneer)
}

fn sell_item_body(auctioneer: u64, item: u64) -> Vec<u8> {
    let mut sell = auctioneer.to_le_bytes().to_vec();
    sell.extend(item.to_le_bytes());
    sell.extend(1u32.to_le_bytes());
    sell.extend(2u32.to_le_bytes());
    sell.extend(120u32.to_le_bytes());
    sell
}

fn assert_detached_before_destroy(packets: &[(u16, Vec<u8>)], item: u64, seller: u64) {
    // MoveItemFromInventory sends a CREATE with the seller still owning the
    // item but no containing bag or player, then destroys it for that seller.
    use wire_client::decode::{decode, Field};
    let destroyed = packets
        .iter()
        .position(|(opcode, body)| *opcode == 0xaa && body.as_slice() == item.to_le_bytes())
        .expect("the seller loses the listed item");
    assert!(packets[..destroyed].iter().any(|(opcode, body)| {
        if *opcode != 0xa9 {
            return false;
        }
        let packet = decode(*opcode, body).unwrap();
        let Some(Field::List(objects)) = packet.fields.get("objects") else {
            return false;
        };
        objects.iter().any(|object| {
            let Field::Object(object) = object else {
                return false;
            };
            let Some(Field::Object(values)) = object.get("values") else {
                return false;
            };
            object.get("kind") == Some(&Field::Unsigned(2))
                && object.get("guid") == Some(&Field::Guid(item))
                && values.get("field_6") == Some(&Field::Unsigned(seller))
                && !values.contains_key("field_8")
        })
    }));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn temporary_enchantment_pauses_until_a_cancelled_listing_is_collected() {
    let (shard, guid, _, auctioneer) = auction_fixture("auction-temporary-enchantment");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let item = super::buyback::grant(&shard, guid, FIXTURE_BLADE, 1);
    super::buyback::poison(&shard, &mut connection, guid, item);
    let enchantment = || {
        shard.query_rows(&format!(
            "SELECT enchant_id, duration_ms, charges, expires_at FROM game_temporary_enchantment WHERE item_guid = {item}"
        ))
    };

    let applied = shard.query_rows("SELECT now_micros FROM game_conformance_clock")[0]
        ["now_micros"]
        .parse::<i64>()
        .unwrap();
    let set_time = |micros: i64| {
        shard.assert_sql(&format!(
            "UPDATE game_conformance_clock SET now_micros = {micros} WHERE id = 0"
        ));
    };

    // Spend ten seconds of the minute in the bags, then leave the blade listed past expiry.
    set_time(applied + 10_000_000);
    request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, item),
    );
    let listing = shard.query_rows(&format!(
        "SELECT id FROM game_auction WHERE item_guid = {item}"
    ))[0]["id"]
        .parse::<u32>()
        .unwrap();
    assert!(enchantment().is_empty());
    set_time(applied + 120_000_000);
    let mut cancel = auctioneer.to_le_bytes().to_vec();
    cancel.extend(listing.to_le_bytes());
    request(&mut connection, CMSG_AUCTION_REMOVE_ITEM, cancel);
    let mail = shard.query_rows(&format!(
        "SELECT mail_id FROM game_mail_item_guid WHERE item_guid = {item}"
    ))[0]["mail_id"]
        .clone();
    assert!(enchantment().is_empty());

    // Another minute in Mail must leave all fifty seconds intact.
    let collected = applied + 180_000_000;
    set_time(collected);
    shard.assert_call("realm_mail_take_item", &[&actor(guid), &mail]);
    let resumed = enchantment();
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0]["enchant_id"], "323");
    assert_eq!(resumed[0]["charges"], "40");
    assert_eq!(resumed[0]["duration_ms"], "50000");
    let due = collected + 50_000_000;
    let expiry = shard.query_rows(&format!(
        "SELECT parked_micros FROM game_conformance_arming WHERE due_micros = {due}"
    ));
    assert_eq!(expiry.len(), 1, "{resumed:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_repeated_sell_request_never_sells_twice_before_or_after_its_receipt_is_deleted() {
    const START: i64 = 1_800_000_000_000_000;
    const DAY: i64 = 86_400_000_000;
    let (shard, guid, _, auctioneer) = auction_fixture("auction-repeated-sale");
    shard.assert_call("debug_start_virtual_clock", &[&START.to_string()]);
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let item = super::buyback::grant(&shard, guid, FIXTURE_BLADE, 1);
    let set_time = |micros: i64| {
        shard.assert_sql(&format!(
            "UPDATE game_conformance_clock SET now_micros = {micros} WHERE id = 0"
        ));
    };
    // `record_cleanup::sweep` walks one table in each of the first seconds of a minute.
    let clean_after = |days: i64| {
        for second in 0..5 {
            set_time(START + days * DAY + second * 1_000_000);
            shard.assert_call(
                "reap_movement_events",
                &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":1000000}}}"#],
            );
        }
        set_time(START);
    };
    let receipts = || {
        shard
            .query_rows("SELECT operation_id FROM game_auction_operation_receipt")
            .len()
    };
    let listings = || shard.query_rows("SELECT id FROM game_auction");

    let sell = |connection: &mut _| {
        request(
            connection,
            CMSG_AUCTION_SELL_ITEM,
            sell_item_body(auctioneer, item),
        )
    };
    sell(&mut connection);
    let listed = listings();
    assert_eq!(listed.len(), 1);
    let listing: u32 = listed[0]["id"].parse().unwrap();
    let purse = money(&shard, guid);

    let mut accepted = listing.to_le_bytes().to_vec();
    accepted.extend([0; 8]);
    let repeated = sell(&mut connection);
    assert!(
        repeated.contains(&(SMSG_AUCTION_COMMAND_RESULT, accepted)),
        "the receipt answers with the same Listing: {repeated:?}"
    );
    assert_eq!(listings(), listed);
    assert_eq!(money(&shard, guid), purse);

    clean_after(40);
    assert_eq!(receipts(), 1, "settlement of an open Listing needs it");

    let mut cancel = auctioneer.to_le_bytes().to_vec();
    cancel.extend(listing.to_le_bytes());
    request(&mut connection, CMSG_AUCTION_REMOVE_ITEM, cancel);
    assert!(listings().is_empty());
    // The Listing ran for two hours, so its thirty days are not over.
    clean_after(30);
    assert_eq!(receipts(), 1);
    let refused = sell(&mut connection);
    assert!(
        refused.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{refused:?}"
    );

    clean_after(31);
    assert_eq!(receipts(), 0);
    assert!(shard
        .query_rows("SELECT id FROM game_auction_receipt_order")
        .is_empty());
    let refused = sell(&mut connection);
    assert!(
        refused.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{refused:?}"
    );
    assert!(listings().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_offered_in_a_trade_cannot_be_listed_until_the_trade_ends() {
    let (shard, guid, account, auctioneer) = auction_fixture("auction-offered-item");
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Partner\"",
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
    let partner = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Partner'")[0]
        ["guid"]
        .clone();
    shard.assert_call("debug_spawn_player_entity", &[&partner]);
    let position = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    let at = &position[0];
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {}, z = {} WHERE guid = {partner}",
        at["x"], at["y"], at["z"]
    ));

    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    connection.drain_packets();
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
    );
    let carried = shard.query_rows(&format!(
        "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let blade = &carried[0];
    let (item, slot): (u64, String) = (blade["guid"].parse().unwrap(), blade["slot"].clone());

    shard.assert_call("gw_initiate_trade", &[&actor(guid), &partner]);
    shard.assert_call("gw_begin_trade", &[&actor(&partner)]);
    shard.assert_call("gw_set_trade_item", &[&actor(guid), "0", &slot]);
    let sessions =
        shard.query_rows("SELECT initiator_guid, target_guid, open FROM game_trade_session");
    assert_eq!(sessions.len(), 1, "the trade opened: {sessions:?}");
    assert_eq!(
        (
            sessions[0]["initiator_guid"].as_str(),
            sessions[0]["target_guid"].as_str(),
            sessions[0]["open"].as_str()
        ),
        (guid.to_string().as_str(), partner.as_str(), "true")
    );
    let offered = || {
        shard.query_rows(&format!(
            "SELECT trade_slot FROM game_trade_slot WHERE item_guid = {item} AND owner_guid = {guid}"
        ))
    };
    assert_eq!(offered().len(), 1, "the blade is offered");

    let sell = sell_item_body(auctioneer, item);
    let refused = request(&mut connection, CMSG_AUCTION_SELL_ITEM, sell.clone());
    assert!(
        refused.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{refused:?}"
    );
    assert_eq!(offered().len(), 1, "the blade is still offered");
    assert!(shard.query_rows("SELECT * FROM game_auction").is_empty());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item} AND owner_guid = {guid}"
            ))
            .len(),
        1,
        "the offered item stays with the seller"
    );

    shard.assert_call("gw_cancel_trade", &[&actor(guid)]);
    assert!(shard
        .query_rows("SELECT id FROM game_trade_session")
        .is_empty());
    let packets = request(&mut connection, CMSG_AUCTION_SELL_ITEM, sell);
    assert_detached_before_destroy(&packets, item, guid);
    let listed = shard.query_rows("SELECT item_guid FROM game_auction");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["item_guid"], item.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_soulbound_quest_bonded_item_cannot_be_listed() {
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-quest-bonded-item");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 4 WHERE entry = {FIXTURE_BLADE}"
    ));
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    connection.drain_packets();
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
    );
    let carried = shard.query_rows(&format!(
        "SELECT guid, soulbound FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    assert_eq!(carried[0]["soulbound"], "true", "the grant bound it");
    let item: u64 = carried[0]["guid"].parse().unwrap();

    let refused = request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, item),
    );

    assert!(
        refused.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{refused:?}"
    );
    assert!(shard.query_rows("SELECT * FROM game_auction").is_empty());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item} AND owner_guid = {guid}"
            ))
            .len(),
        1,
        "the item stays with the seller"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_zero_item_guid_answers_the_bare_code_and_a_missing_item_the_inventory_pair() {
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-missing-item");
    let mut connection = enter(&shard, guid);
    connection.drain_packets();

    let zero = request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, 0),
    );
    assert!(
        zero.contains(&(SMSG_AUCTION_COMMAND_RESULT, ZERO_GUID_REPLY.to_vec())),
        "{zero:?}"
    );

    let missing = request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, 4_000_000_000),
    );
    assert!(
        missing.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{missing:?}"
    );
    assert!(shard.query_rows("SELECT * FROM game_auction").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conjured_item_cannot_be_listed() {
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-conjured-item");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 2 WHERE entry = {FIXTURE_BLADE}"
    ));
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    connection.drain_packets();
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
    );
    let item: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
    ))[0]["guid"]
        .parse()
        .unwrap();

    let refused = request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, item),
    );

    assert!(
        refused.contains(&(SMSG_AUCTION_COMMAND_RESULT, NOT_TRADEABLE_REPLY.to_vec())),
        "{refused:?}"
    );
    assert!(shard.query_rows("SELECT * FROM game_auction").is_empty());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item} AND owner_guid = {guid}"
            ))
            .len(),
        1,
        "the item stays with the seller"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bid_on_a_missing_auction_returns_item_not_found_with_id_zero() {
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-missing-bid");
    let mut connection = enter(&shard, guid);
    assert_eq!(money(&shard, guid), SELLER_MONEY.to_string());
    assert!(shard.query_rows("SELECT id FROM game_auction").is_empty());

    let mut bid = auctioneer.to_le_bytes().to_vec();
    bid.extend(42u32.to_le_bytes());
    bid.extend(100u32.to_le_bytes());
    let replies = request(&mut connection, CMSG_AUCTION_PLACE_BID, bid);

    let item_not_found = vec![0, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0];
    assert!(
        replies.contains(&(SMSG_AUCTION_COMMAND_RESULT, item_not_found)),
        "{replies:?}"
    );
    assert_eq!(money(&shard, guid), SELLER_MONEY.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invalid_listing_prices_and_zero_bids_leave_the_purse_unchanged() {
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-prices");
    let mut connection = enter(&shard, guid);
    for (start, buyout, duration, result) in [
        (0u32, 2u32, 120u32, None),
        (1, 2, 0, None),
        (2_000_000_001, 0, 120, Some(3u32)),
        (1, 2_000_000_001, 120, Some(3)),
        (2_000_000_000, 0, 120, Some(4)),
        (100, 90, 120, Some(5)),
        (100, 100, 120, Some(4)),
    ] {
        let mut sell = auctioneer.to_le_bytes().to_vec();
        sell.extend(0u64.to_le_bytes());
        sell.extend(start.to_le_bytes());
        sell.extend(buyout.to_le_bytes());
        sell.extend(duration.to_le_bytes());
        let replies = request(&mut connection, CMSG_AUCTION_SELL_ITEM, sell);
        let mut results = replies
            .iter()
            .filter(|(opcode, _)| *opcode == SMSG_AUCTION_COMMAND_RESULT);
        if let Some(code) = result {
            let mut body = vec![0; 8];
            body.extend(code.to_le_bytes());
            if code == 5 {
                body.extend([0; 16]); // No bidder, bid or increment on a refused Listing.
            }
            assert_eq!(results.next(), Some(&(SMSG_AUCTION_COMMAND_RESULT, body)));
        }
        assert_eq!(results.next(), None);
    }
    let mut bid = auctioneer.to_le_bytes().to_vec();
    bid.extend(42u32.to_le_bytes());
    bid.extend(0u32.to_le_bytes());
    let replies = request(&mut connection, CMSG_AUCTION_PLACE_BID, bid);
    assert!(replies.contains(&(
        SMSG_AUCTION_COMMAND_RESULT,
        vec![0, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0]
    )));
    assert_eq!(money(&shard, guid), SELLER_MONEY.to_string());
    assert!(shard.query_rows("SELECT id FROM game_auction").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auction_search_filters_and_orders_before_paging_and_counts_bidder_refreshes() {
    const BROWSE: u32 = 0x258;
    const LIST: u16 = 0x25c;
    const BIDDER: u32 = 0x264;
    const BIDDER_LIST: u16 = 0x265;
    let (shard, guid, _account, auctioneer) = auction_fixture("auction-search");
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let mut list = |buyout: u32| {
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
        let item: u64 = shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
        ))[0]["guid"]
            .parse()
            .unwrap();
        let mut sell = sell_item_body(auctioneer, item);
        sell[20..24].copy_from_slice(&buyout.to_le_bytes());
        request(&mut connection, CMSG_AUCTION_SELL_ITEM, sell);
        shard.query_rows(&format!(
            "SELECT id FROM game_auction WHERE item_guid = {item}"
        ))[0]["id"]
            .parse::<u32>()
            .unwrap()
    };
    let expensive = list(100);
    let cheap = list(10);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET inventory_type = 20, quality = 3, required_level = 12 WHERE entry = {FIXTURE_BLADE}"
    ));

    let browse = |npc: u64, minimum: u8, quality: u32| {
        let mut body = npc.to_le_bytes().to_vec();
        body.extend(1u32.to_le_bytes()); // Skip the cheaper Listing.
        body.extend([0, minimum, 10]); // Empty name, then level bounds.
        for field in [5, u32::MAX, u32::MAX, quality] {
            body.extend(field.to_le_bytes());
        }
        body.push(0);
        body
    };
    let missing = request(&mut connection, BROWSE, browse(0, 0, 2));
    assert!(missing.iter().all(|(opcode, _)| *opcode != LIST));
    for body in [
        browse(auctioneer, 1, 2),
        browse(auctioneer, 0, 4),
        browse(auctioneer, 0, 0x100),
    ] {
        assert!(request(&mut connection, BROWSE, body).contains(&(LIST, vec![0; 8])));
    }
    let assert_page = |packets: Vec<(u16, Vec<u8>)>, opcode: u16, expected: &[u32], total: u32| {
        let (_, body) = packets.iter().find(|(op, _)| *op == opcode).unwrap();
        assert_eq!(body.len(), 8 + 64 * expected.len());
        assert_eq!(&body[..4], &(expected.len() as u32).to_le_bytes());
        for (row, id) in body[4..body.len() - 4].chunks_exact(64).zip(expected) {
            assert_eq!(&row[..4], &id.to_le_bytes());
        }
        assert_eq!(&body[body.len() - 4..], &total.to_le_bytes());
    };
    assert_page(
        request(&mut connection, BROWSE, browse(auctioneer, 0, 2)),
        LIST,
        &[expensive],
        2,
    );

    // Only the cheaper row carries this property. The total must exclude the other row.
    shard.insert_row(
        "game_item_random_property",
        &[("property_id", &900_705), ("suffix", &"of the Bear")],
    );
    shard.assert_sql(&format!(
        "UPDATE game_auction SET random_property_id = 900705 WHERE id = {cheap}"
    ));
    let mut named = browse(auctioneer, 0, 2);
    named[8..12].copy_from_slice(&0u32.to_le_bytes());
    named.splice(12..12, b"BEAR".iter().copied());
    assert_page(request(&mut connection, BROWSE, named), LIST, &[cheap], 1);

    // A recipe is usable until the viewer learns the spell its first effect teaches.
    const TEACHER: u32 = 900_706;
    const TAUGHT: u32 = 900_707;
    for spell in [TEACHER, TAUGHT] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Auction recipe"),
                ("spell_level", &1),
            ],
        );
    }
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(TEACHER, 0),
            ),
            ("spell_id", &TEACHER),
            ("kind", &lyracore_shared::spell::taxonomy::E_LEARN_SPELL),
            ("trigger_spell", &TAUGHT),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET class = 9, required_level = 1, spellid_1 = {TEACHER}, \
         allowed_class = 0 WHERE entry = {FIXTURE_BLADE}"
    ));
    let mut usable = browse(auctioneer, 0, 2);
    *usable.last_mut().unwrap() = 1;
    assert_page(
        request(&mut connection, BROWSE, usable.clone()),
        LIST,
        &[],
        0,
    );
    const PLAYABLE_CLASSES: u32 = 0x5df;
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET allowed_class = {PLAYABLE_CLASSES} WHERE entry = {FIXTURE_BLADE}"
    ));
    assert_page(
        request(&mut connection, BROWSE, usable.clone()),
        LIST,
        &[expensive],
        2,
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&guid.to_string(), &TAUGHT.to_string()],
    );
    assert_page(request(&mut connection, BROWSE, usable), LIST, &[], 0);
    assert_page(
        request(&mut connection, BROWSE, browse(auctioneer, 0, 2)),
        LIST,
        &[expensive],
        2,
    );

    // The missing ID takes no position. The repeated ID counts again as a current bid.
    shard.assert_sql(&format!("UPDATE game_auction SET highest_bidder_guid = {guid}, highest_bid = 1 WHERE id = {expensive}"));
    let mut bidder = auctioneer.to_le_bytes().to_vec();
    for field in [1, 3, expensive, u32::MAX, cheap] {
        bidder.extend(field.to_le_bytes());
    }
    assert_page(
        request(&mut connection, BIDDER, bidder),
        BIDDER_LIST,
        &[cheap, expensive],
        3,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn another_character_on_the_account_counts_toward_the_market_limit() {
    let (shard, guid, account, auctioneer) = auction_fixture("auction-account-limit");
    shard.assert_call(
        "create_character",
        &[&account, "\"Alt\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let alt =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Alt'")[0]["guid"].clone();
    shard.assert_call(
        "set_package_config",
        &[
            "\"auction\"",
            "\"Auction.AccountConcurrentLimit\"",
            "\"1\"",
            "true",
        ],
    );
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let grant = || {
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
        shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
        ))[0]["guid"]
            .parse::<u64>()
            .unwrap()
    };
    let first = sell_item_body(auctioneer, grant());
    request(&mut connection, CMSG_AUCTION_SELL_ITEM, first.clone());
    assert_eq!(shard.query_rows("SELECT id FROM game_auction").len(), 1);
    let before = money(&shard, guid);
    let replay = request(&mut connection, CMSG_AUCTION_SELL_ITEM, first);
    assert!(replay
        .iter()
        .any(|(op, body)| *op == SMSG_AUCTION_COMMAND_RESULT && body[8..] == [0; 4]));
    shard.assert_sql(&format!(
        "UPDATE game_auction SET owner_guid = {alt} WHERE owner_guid = {guid}"
    ));
    let item = grant();
    let replies = request(
        &mut connection,
        CMSG_AUCTION_SELL_ITEM,
        sell_item_body(auctioneer, item),
    );
    let message = b"You have reached the limit of active auctions on your account.";
    assert!(replies
        .iter()
        .any(|(op, body)| *op == 0x96 && body.windows(message.len()).any(|w| w == message)));
    assert!(replies.contains(&(
        SMSG_AUCTION_COMMAND_RESULT,
        vec![0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]
    )));
    assert_eq!(money(&shard, guid), before);
    assert_eq!(shard.query_rows("SELECT id FROM game_auction").len(), 1);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item}"
            ))
            .len(),
        1
    );
    // The seller and highest bidder may both leave before settlement.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Bidder\"",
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
    let bidder = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Bidder'")[0]
        ["guid"]
        .clone();
    shard.assert_sql(&format!("UPDATE game_auction SET highest_bidder_guid = {bidder}, highest_bid = 1 WHERE owner_guid = {alt}"));
    for leaving in [&alt, &bidder] {
        shard.assert_call("delete_character", &[&account, &actor(leaving)]);
        assert!(shard
            .query_rows(&format!(
                "SELECT guid FROM game_character WHERE guid = {leaving}"
            ))
            .is_empty());
    }
    assert_eq!(shard.query_rows(&format!("SELECT id FROM game_auction WHERE owner_guid = {alt} AND highest_bidder_guid = {bidder}")).len(),1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn both_inventory_auctioneers_can_list_in_stormwind() {
    let (shard, guid, _) = fixture("auction-inventory-world");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    for statement in super::inventory_world::STATEMENTS {
        shard.assert_sql(statement);
    }
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = {SELLER_MONEY} WHERE guid = {guid}"
    ));
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    for entry in ["8670", "8719"] {
        shard.assert_call("debug_spawn_at_feet", &[&guid.to_string(), entry, "2.0"]);
        let npc = shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {entry}"
        ))[0]["guid"]
            .parse::<u64>()
            .unwrap();
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
        let item = shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
        ))[0]["guid"]
            .parse::<u64>()
            .unwrap();
        let packets = request(
            &mut connection,
            CMSG_AUCTION_SELL_ITEM,
            sell_item_body(npc, item),
        );
        let listing = shard.query_rows(&format!(
            "SELECT id FROM game_auction WHERE house = 1 AND item_guid = {item}"
        ));
        assert_eq!(listing.len(), 1, "auctioneer {entry}: {packets:?}");
        let mut ok = listing[0]["id"]
            .parse::<u32>()
            .unwrap()
            .to_le_bytes()
            .to_vec();
        ok.extend([0; 8]);
        assert!(packets.contains(&(SMSG_AUCTION_COMMAND_RESULT, ok)));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trial_auction_refusals_precede_item_and_bid_lookup() {
    let (shard, guid, account, auctioneer) = auction_fixture("auction-trial");
    let mut connection = enter(&shard, guid);
    shard.assert_call("set_restrict_unverified_accounts", &["true"]);
    let mut bid = auctioneer.to_le_bytes().to_vec();
    bid.extend(42u32.to_le_bytes());
    bid.extend(100u32.to_le_bytes());
    let sell = sell_item_body(auctioneer, 0);
    for (opcode, body, action) in [
        (CMSG_AUCTION_SELL_ITEM, sell.clone(), 0),
        (CMSG_AUCTION_PLACE_BID, bid, 2),
    ] {
        let replies = request(&mut connection, opcode, body);
        let restricted = vec![0, 0, 0, 0, action, 0, 0, 0, 13, 0, 0, 0];
        assert!(
            replies.contains(&(SMSG_AUCTION_COMMAND_RESULT, restricted)),
            "{replies:?}"
        );
    }
    assert_eq!(money(&shard, guid), SELLER_MONEY.to_string());
    shard.assert_call("set_account_verified", &[&account, "true"]);
    assert!(request(&mut connection, CMSG_AUCTION_SELL_ITEM, sell)
        .contains(&(SMSG_AUCTION_COMMAND_RESULT, ZERO_GUID_REPLY.to_vec())));
}
