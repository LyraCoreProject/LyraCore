mod support;

use serde_json::json;
use support::{number, ReducerConnection, Standalone};

const CMSG_PING: u32 = 0x01DC;
const CMSG_READ_ITEM: u32 = 0x00AD;
const CMSG_PAGE_TEXT_QUERY: u32 = 0x005A;
const SMSG_PAGE_TEXT_QUERY_RESPONSE: u16 = 0x005B;
const SMSG_UPDATE_OBJECT: u16 = 0x00A9;
const SMSG_READ_ITEM_OK: u16 = 0x00AE;
const SMSG_READ_ITEM_FAILED: u16 = 0x00AF;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x0112;
const BACKPACK: u8 = 255;
const BOOK: u32 = 900_701;
const HIGH_LEVEL_BOOK: u32 = 900_702;

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn enter(shard: &Standalone, name: &str) -> (u64, ReducerConnection) {
    let username = name.to_uppercase();
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    let account = shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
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
    let guid: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    );
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection.drain_packets();
    (guid, connection)
}

/// Sends one request and returns the packets it produced, a refusal's replies included.
fn request(connection: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<(u16, Vec<u8>)> {
    // A ping first, so the login packets are delivered and drained before the request.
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
        // A regeneration tick can arrive during either request, independently of the book.
        .filter(|packet| packet.opcode != Some(SMSG_UPDATE_OBJECT))
        .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
        .collect()
}

fn query_body(page: u32) -> Vec<u8> {
    let mut body = page.to_le_bytes().to_vec();
    body.extend(0u64.to_le_bytes());
    body
}

/// (page id, text, next page) of each SMSG_PAGE_TEXT_QUERY_RESPONSE, in the order sent.
fn pages(packets: &[(u16, Vec<u8>)]) -> Vec<(u32, String, u32)> {
    packets
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_PAGE_TEXT_QUERY_RESPONSE)
        .map(|(_, body)| {
            let end = body[4..].iter().position(|byte| *byte == 0).unwrap() + 4;
            (
                u32::from_le_bytes(body[..4].try_into().unwrap()),
                String::from_utf8(body[4..end].to_vec()).unwrap(),
                u32::from_le_bytes(body[end + 1..end + 5].try_into().unwrap()),
            )
        })
        .collect()
}

fn page(shard: &Standalone, id: u32, text: &str, next_page: u32) {
    shard.insert_row(
        "game_page_text",
        &[("page_id", &id), ("text", &text), ("next_page", &next_page)],
    );
}

fn book(shard: &Standalone, entry: u32, page_text: u32, required_level: u32) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &entry),
            ("class", &15),
            ("name", &"Fixture book"),
            ("max_stack", &1),
            ("page_text", &page_text),
            ("required_level", &required_level),
        ],
    );
}

fn grant(shard: &Standalone, guid: u64, entry: u32) -> (u64, u8) {
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &entry.to_string(), "1"],
    );
    let row = shard.query_rows(&format!(
        "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {entry}"
    ))[0]
        .clone();
    (number(&row, "guid"), number(&row, "slot"))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_page_query_answers_every_page_of_the_chain_in_order() {
    let shard = realm("page-text-chain");
    let (_, mut connection) = enter(&shard, "Reader");
    page(&shard, 100, "First page", 101);
    page(&shard, 101, "Second page", 102);
    page(&shard, 102, "Last page", 0);

    let packets = request(&mut connection, CMSG_PAGE_TEXT_QUERY, query_body(100));
    assert_eq!(
        pages(&packets),
        [
            (100, "First page".to_owned(), 101),
            (101, "Second page".to_owned(), 102),
            (102, "Last page".to_owned(), 0),
        ]
    );

    let short = request(
        &mut connection,
        CMSG_PAGE_TEXT_QUERY,
        100u32.to_le_bytes().to_vec(),
    );
    assert_eq!(short, packets);

    let from_the_middle = request(&mut connection, CMSG_PAGE_TEXT_QUERY, query_body(101));
    assert_eq!(pages(&from_the_middle).len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_page_reads_as_item_page_missing_and_ends_the_chain() {
    let shard = realm("page-text-missing");
    let (_, mut connection) = enter(&shard, "Reader");
    page(&shard, 200, "Opening", 201);

    let unknown = request(
        &mut connection,
        CMSG_PAGE_TEXT_QUERY,
        999u32.to_le_bytes().to_vec(),
    );
    assert_eq!(pages(&unknown), [(999, "Item page missing.".to_owned(), 0)]);

    let broken = request(&mut connection, CMSG_PAGE_TEXT_QUERY, query_body(200));
    assert_eq!(
        pages(&broken),
        [
            (200, "Opening".to_owned(), 201),
            (201, "Item page missing.".to_owned(), 0),
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reading_a_book_opens_its_page_and_a_character_below_its_level_is_refused() {
    let shard = realm("page-text-read");
    let (guid, mut connection) = enter(&shard, "Reader");
    page(&shard, 300, "Chapter one", 0);
    book(&shard, BOOK, 300, 0);
    book(&shard, HIGH_LEVEL_BOOK, 300, 60);
    let (readable, readable_slot) = grant(&shard, guid, BOOK);
    let (locked, locked_slot) = grant(&shard, guid, HIGH_LEVEL_BOOK);

    let opened = request(
        &mut connection,
        CMSG_READ_ITEM,
        vec![BACKPACK, readable_slot],
    );
    assert_eq!(
        opened,
        [(SMSG_READ_ITEM_OK, readable.to_le_bytes().repeat(2))]
    );

    let locked_position = vec![BACKPACK, locked_slot];
    let refused = request(&mut connection, CMSG_READ_ITEM, locked_position.clone());
    let mut failure = locked.to_le_bytes().to_vec();
    failure.push(0);
    failure.extend(locked.to_le_bytes());
    let mut level_error = vec![1];
    level_error.extend(60u32.to_le_bytes());
    level_error.extend(locked.to_le_bytes());
    level_error.extend([0; 9]);
    assert_eq!(
        refused,
        [
            (SMSG_READ_ITEM_FAILED, failure),
            (SMSG_INVENTORY_CHANGE_FAILURE, level_error),
        ]
    );

    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &guid),
            ("path_id", &5090102),
            ("source_node_id", &5090100),
            ("destination_node_id", &5090101),
            ("mount_display_id", &1147),
            ("fare", &25),
            ("started_micros", &1),
        ],
    );
    assert_eq!(
        request(
            &mut connection,
            CMSG_READ_ITEM,
            vec![BACKPACK, readable_slot]
        ),
        opened
    );
    assert_eq!(
        request(&mut connection, CMSG_READ_ITEM, locked_position),
        refused
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn missing_items_and_items_without_pages_return_only_an_inventory_error() {
    let shard = realm("page-text-missing-item");
    let (guid, mut connection) = enter(&shard, "Reader");
    book(&shard, BOOK, 0, 0);
    let (_, blank_slot) = grant(&shard, guid, BOOK);
    let mut missing = vec![0; 18];
    missing[0] = 23;
    for position in [[BACKPACK, blank_slot], [0, 0]] {
        let reply = request(&mut connection, CMSG_READ_ITEM, position.to_vec());
        assert_eq!(reply, [(SMSG_INVENTORY_CHANGE_FAILURE, missing.clone())]);
    }
}
