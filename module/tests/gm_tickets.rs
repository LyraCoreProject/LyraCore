// GM tickets against vmangos d9173eca GMTicketHandler.cpp and TicketCommands.cpp.
mod support;

use std::time::Duration;

use serde_json::json;
use support::{actor, number, poll_until, NativeAudience, ReducerConnection, Row, Standalone};

const CMSG_PING: u32 = 0x01DC;
const CMSG_LOGOUT_REQUEST: u32 = 0x004B;
const CMSG_GMTICKET_CREATE: u32 = 0x0205;
const CMSG_GMTICKET_UPDATETEXT: u32 = 0x0207;
const CMSG_GMTICKET_GETTICKET: u32 = 0x0211;
const CMSG_GMTICKET_DELETETICKET: u32 = 0x0217;
const CMSG_GMTICKET_SYSTEMSTATUS: u32 = 0x021A;
const SMSG_MESSAGECHAT: u16 = 0x0096;
const SMSG_QUERY_TIME_RESPONSE: u16 = 0x01CF;
const SMSG_GMTICKET_CREATE: u16 = 0x0206;
const SMSG_GMTICKET_UPDATETEXT: u16 = 0x0208;
const SMSG_GMTICKET_GETTICKET: u16 = 0x0212;
const SMSG_GMTICKET_DELETETICKET: u16 = 0x0218;
const SMSG_GMTICKET_SYSTEMSTATUS: u16 = 0x021B;

type Packets = Vec<(u16, Vec<u8>)>;

fn realm(name: &str, guid_base: &str) -> Standalone {
    realm_on(Standalone::start(name), guid_base)
}

fn realm_on(mut shard: Standalone, guid_base: &str) -> Standalone {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &[guid_base]);
    shard
}

fn account(shard: &Standalone, username: &str) -> String {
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

fn character(shard: &Standalone, account: &str, name: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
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
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

fn login(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection.drain_packets();
    connection
}

fn ticket_packets(connection: &mut ReducerConnection) -> Packets {
    connection
        .drain_packets()
        .into_iter()
        .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
        .filter(|(opcode, _)| {
            matches!(
                *opcode,
                SMSG_MESSAGECHAT
                    | SMSG_QUERY_TIME_RESPONSE
                    | SMSG_GMTICKET_CREATE
                    | SMSG_GMTICKET_UPDATETEXT
                    | SMSG_GMTICKET_GETTICKET
                    | SMSG_GMTICKET_DELETETICKET
                    | SMSG_GMTICKET_SYSTEMSTATUS
            )
        })
        .collect()
}

fn request(connection: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Packets {
    connection
        .call("native_world_receive", json!([CMSG_PING, vec![0u8; 8]]))
        .unwrap();
    connection.drain_packets();
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap();
    ticket_packets(connection)
}

fn submission(category: u8, text: &str) -> Vec<u8> {
    let mut body = vec![category];
    body.extend_from_slice(&0u32.to_le_bytes());
    for axis in [-8949.95f32, -132.493, 83.5312] {
        body.extend_from_slice(&axis.to_le_bytes());
    }
    body.extend_from_slice(text.as_bytes());
    body.extend_from_slice(&[0, 0]);
    body
}

fn edit(category: u8, text: &str) -> Vec<u8> {
    let mut body = vec![category];
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    body
}

fn word(opcode: u16, value: u32) -> (u16, Vec<u8>) {
    (opcode, value.to_le_bytes().to_vec())
}

/// Last modification, oldest open ticket and last queue change, in days before the two flags.
fn ages(packet: &(u16, Vec<u8>)) -> [f32; 3] {
    let (opcode, body) = packet;
    assert_eq!(*opcode, SMSG_GMTICKET_GETTICKET);
    std::array::from_fn(|index| {
        let offset = body.len() - 14 + 4 * index;
        f32::from_le_bytes(body[offset..offset + 4].try_into().unwrap())
    })
}

/// The text and category of an SMSG_GMTICKET_GETTICKET that holds a ticket.
fn shown(packet: &(u16, Vec<u8>)) -> (String, u8) {
    let (opcode, body) = packet;
    assert_eq!(*opcode, SMSG_GMTICKET_GETTICKET);
    assert_eq!(body[..4], 6u32.to_le_bytes(), "{body:?}");
    let end = 4 + body[4..].iter().position(|byte| *byte == 0).unwrap();
    assert_eq!(body.len(), end + 2 + 12 + 2, "{body:?}");
    for days in ages(packet) {
        assert!((0.0..1.0).contains(&days), "{days}");
    }
    assert_eq!(body[end + 14..], [0, 0], "neither escalated nor opened");
    (
        String::from_utf8(body[4..end].to_vec()).unwrap(),
        body[end + 1],
    )
}

fn said(packet: &(u16, Vec<u8>), line: &str) {
    assert_eq!(packet.0, SMSG_MESSAGECHAT);
    assert!(
        packet
            .1
            .windows(line.len())
            .any(|window| window == line.as_bytes()),
        "{line}: {:?}",
        String::from_utf8_lossy(&packet.1)
    );
}

fn tickets(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(
        "SELECT character_guid, ticket_number, category, message, map_id FROM game_gm_ticket",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_submits_reads_edits_and_deletes_its_ticket() {
    let shard = realm("gm-ticket-window", "0");
    let account = account(&shard, "PLAYER");
    let guid = character(&shard, &account, "Stuck");
    let mut connection = login(&shard, guid);

    assert_eq!(
        request(&mut connection, CMSG_GMTICKET_SYSTEMSTATUS, Vec::new()),
        [word(SMSG_GMTICKET_SYSTEMSTATUS, 1)]
    );
    let empty = request(&mut connection, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(empty.len(), 2, "{empty:?}");
    assert_eq!(empty[0].0, SMSG_QUERY_TIME_RESPONSE);
    assert_eq!(empty[1], word(SMSG_GMTICKET_GETTICKET, 10));
    assert_eq!(
        request(&mut connection, CMSG_GMTICKET_UPDATETEXT, edit(1, "early")),
        [word(SMSG_GMTICKET_UPDATETEXT, 5)]
    );

    assert_eq!(
        request(
            &mut connection,
            CMSG_GMTICKET_CREATE,
            submission(1, "I am stuck")
        ),
        [word(SMSG_GMTICKET_CREATE, 2)]
    );
    let created = tickets(&shard);
    assert_eq!(created.len(), 1);
    assert_eq!(number::<u64>(&created[0], "character_guid"), guid);
    assert_eq!(created[0]["message"], "I am stuck");
    assert_eq!(
        request(
            &mut connection,
            CMSG_GMTICKET_CREATE,
            submission(4, "another")
        ),
        [word(SMSG_GMTICKET_CREATE, 3)]
    );
    assert_eq!(tickets(&shard), created, "a refused create changes nothing");

    assert_eq!(
        request(
            &mut connection,
            CMSG_GMTICKET_UPDATETEXT,
            edit(4, "My sword is gone")
        ),
        [word(SMSG_GMTICKET_UPDATETEXT, 4)]
    );

    let mut connection = login(&shard, guid);
    let after_relog = request(&mut connection, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(after_relog.len(), 2, "{after_relog:?}");
    assert_eq!(shown(&after_relog[1]), ("My sword is gone".to_string(), 4));
    shard.assert_call("set_gm_ticket_admin_security", &["6"]);
    assert_eq!(
        shard.query_rows("SELECT admin_security FROM game_gm_ticket_system")[0]["admin_security"],
        "6"
    );
    shard.insert_row(
        "game_gm_ticket_review",
        &[
            ("character_guid", &guid),
            ("status", &2),
            ("viewed", &true),
            ("comment", &"investigating"),
            ("response", &"draft"),
        ],
    );

    assert_eq!(
        request(&mut connection, CMSG_GMTICKET_DELETETICKET, Vec::new()),
        [
            word(SMSG_GMTICKET_DELETETICKET, 9),
            word(SMSG_GMTICKET_GETTICKET, 10)
        ]
    );
    assert!(tickets(&shard).is_empty());
    let history = shard.query_rows("SELECT ticket, closed_by, review FROM game_closed_gm_ticket");
    assert_eq!(history.len(), 1);
    assert!(history[0]["review"].contains("investigating"));
    assert!(history[0]["review"].contains("draft"));
    assert!(shard
        .query_rows("SELECT * FROM game_gm_ticket_review")
        .is_empty());
    assert!(history[0]["ticket"].contains("My sword is gone"));
    assert_eq!(history[0]["closed_by"], format!("(player = {guid})"));
    assert!(
        request(&mut connection, CMSG_GMTICKET_DELETETICKET, Vec::new()).is_empty(),
        "vmangos answers nothing when there is no ticket"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_closed_queue_a_low_level_and_an_unknown_category_take_no_ticket() {
    let shard = realm("gm-ticket-gates", "0");
    let account = account(&shard, "PLAYER");
    let guid = character(&shard, &account, "Early");
    let mut connection = login(&shard, guid);

    shard.assert_call("set_gm_ticket_system", &["false", "0"]);
    assert_eq!(
        request(&mut connection, CMSG_GMTICKET_SYSTEMSTATUS, Vec::new()),
        [word(SMSG_GMTICKET_SYSTEMSTATUS, 0)]
    );
    assert!(request(&mut connection, CMSG_GMTICKET_CREATE, submission(1, "help")).is_empty());

    shard.assert_call("set_gm_ticket_system", &["true", "10"]);
    let low = request(&mut connection, CMSG_GMTICKET_CREATE, submission(1, "help"));
    assert_eq!(low.len(), 1, "{low:?}");
    said(&low[0], "You can't use the ticket system before level 10");

    shard.assert_call("set_gm_ticket_system", &["true", "0"]);
    assert!(request(
        &mut connection,
        CMSG_GMTICKET_CREATE,
        submission(11, "help")
    )
    .is_empty());
    assert!(tickets(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_operator_completes_or_closes_a_ticket_and_the_character_is_told() {
    let shard = realm_on(Standalone::start_for_strangers("gm-ticket-operator"), "0");
    // Start 50 ms before a clock second so two short advances straddle its boundary.
    shard.assert_call("debug_start_virtual_clock", &["1800000000950000"]);
    let account = account(&shard, "PLAYER");
    let guid = character(&shard, &account, "Asker");
    let mut connection = login(&shard, guid);
    request(
        &mut connection,
        CMSG_GMTICKET_CREATE,
        submission(1, "I am stuck"),
    );

    shard.assert_call("debug_advance_virtual_clock", &["25000"]);
    let open = request(&mut connection, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(ages(&open[1]), [0.0; 3]);

    shard.assert_call("debug_advance_virtual_clock", &["25000"]);
    const SECOND: f32 = 1.0 / 86_400.0;
    let open = request(&mut connection, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(ages(&open[1]), [SECOND; 3]);

    connection
        .call("complete_gm_ticket", json!(["Asker", "Try /unstuck."]))
        .unwrap();
    let told = ticket_packets(&mut connection);
    assert_eq!(told.len(), 2, "{told:?}");
    let (answered, _) = shown(&told[0]);
    assert_eq!(ages(&told[0]), [SECOND, 0.0, SECOND]);
    assert!(answered.starts_with("I am stuck\n\n"), "{answered}");
    assert!(
        answered.ends_with("completed.\n\n    GM answer:\nTry /unstuck."),
        "{answered}"
    );
    said(&told[1], "Your ticket has been edited with a response.");
    for (reducer, args) in [
        ("close_gm_ticket", json!(["Asker"])),
        ("complete_gm_ticket", json!(["Asker", ""])),
        ("close_gm_ticket", json!(["Nobody"])),
    ] {
        assert!(connection.call(reducer, args).is_err(), "{reducer}");
    }

    let refused = request(&mut connection, CMSG_GMTICKET_UPDATETEXT, edit(1, "more"));
    assert_eq!(refused.len(), 3, "{refused:?}");
    said(
        &refused[0],
        "This ticket has already been completed. Please open a new one.",
    );
    assert_eq!(shown(&refused[1]).0, answered);
    assert_eq!(ages(&refused[1]), [SECOND, 0.0, 0.0]);
    assert_eq!(refused[2], word(SMSG_GMTICKET_UPDATETEXT, 5));

    let mut connection = login(&shard, guid);
    let after_relog = request(&mut connection, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(after_relog.len(), 3, "{after_relog:?}");
    assert_eq!(shown(&after_relog[1]).0, answered);
    said(
        &after_relog[2],
        "Your ticket has been edited with a response.",
    );

    assert_eq!(
        request(
            &mut connection,
            CMSG_GMTICKET_CREATE,
            submission(1, "still stuck")
        ),
        [word(SMSG_GMTICKET_CREATE, 2)],
        "a new ticket replaces a completed one"
    );
    connection
        .call("close_gm_ticket", json!(["Asker"]))
        .unwrap();
    assert_eq!(
        ticket_packets(&mut connection),
        [word(SMSG_GMTICKET_DELETETICKET, 9)]
    );
    assert!(tickets(&shard).is_empty());
    let history = shard.query_rows("SELECT ticket, closed_by FROM game_closed_gm_ticket");
    assert_eq!(history.len(), 2);
    assert!(history
        .iter()
        .any(|row| row["ticket"].contains("Try /unstuck.")
            && row["closed_by"] == format!("(player = {guid})")));
    assert!(history
        .iter()
        .any(|row| row["ticket"].contains("still stuck")
            && row["closed_by"].starts_with("(operator = ")));
    assert!(shard
        .query_rows_anonymous("SELECT * FROM game_closed_gm_ticket")
        .is_err());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bad_replacement_closes_the_answer_only_when_the_queue_is_enabled() {
    let shard = realm("gm-ticket-replace", "0");
    let account = account(&shard, "PLAYER");
    let guid = character(&shard, &account, "Asker");
    let mut player = login(&shard, guid);
    request(&mut player, CMSG_GMTICKET_CREATE, submission(1, "help"));
    shard.assert_call("complete_gm_ticket", &["\"Asker\"", "\"done\""]);
    for enabled in [false, true] {
        shard.assert_call("set_gm_ticket_system", &[&enabled.to_string(), "0"]);
        assert!(request(&mut player, CMSG_GMTICKET_CREATE, submission(11, "bad")).is_empty());
        assert_eq!(tickets(&shard).is_empty(), enabled);
        assert_eq!(
            shard
                .query_rows("SELECT id FROM game_closed_gm_ticket")
                .len(),
            usize::from(enabled)
        );
    }
    let read = request(&mut player, CMSG_GMTICKET_GETTICKET, Vec::new());
    assert_eq!(read[1], word(SMSG_GMTICKET_GETTICKET, 10));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_an_enabled_online_game_master_receives_ticket_events() {
    let shard = realm_on(Standalone::start_for_strangers("gm-ticket-events"), "0");
    let asker = character(&shard, &account(&shard, "PLAYER"), "Asker");
    let staff_account = account(&shard, "STAFF");
    let staff = character(&shard, &staff_account, "Helper");
    let mut player = login(&shard, asker);
    let gm = login(&shard, staff);
    let reducer = "set_gm_ticket_notifications";
    let enable = &["\"Helper\"", "true"];
    shard.assert_call("set_gm_level", &["\"Helper\"", "2"]);
    assert!(!shard.call(reducer, enable).status.success());
    shard.assert_call("set_gm_level", &["\"Helper\"", "3"]);
    assert!(!shard.call_anonymous(reducer, enable).status.success());
    let mut send = |opcode, body: Vec<u8>, expected: Option<&str>| {
        let rows = player
            .call("native_world_receive", json!([opcode, body]))
            .unwrap();
        let messages: Vec<_> = rows
            .packets()
            .iter()
            .filter(|p| p.opcode == Some(SMSG_MESSAGECHAT))
            .collect();
        assert_eq!(
            messages.len(),
            usize::from(expected.is_some()),
            "{messages:?}"
        );
        if let Some(line) = expected {
            let packet = messages[0];
            assert_eq!(
                packet.audience,
                NativeAudience::Connection(gm.connection_id())
            );
            let text = String::from_utf8_lossy(&packet.body);
            assert!(
                text.contains(line) && text.contains("Asker") && !text.contains("private"),
                "{text}"
            );
        }
    };
    send(CMSG_GMTICKET_CREATE, submission(4, "private"), None);
    send(CMSG_GMTICKET_DELETETICKET, Vec::new(), None);
    shard.assert_call(reducer, enable);
    send(
        CMSG_GMTICKET_CREATE,
        submission(4, "private"),
        Some("Category:|r|cffff00ff Item."),
    );
    send(CMSG_GMTICKET_CREATE, submission(1, "duplicate"), None);
    send(
        CMSG_GMTICKET_UPDATETEXT,
        edit(1, "private"),
        Some("edited their ticket"),
    );
    send(
        CMSG_GMTICKET_DELETETICKET,
        Vec::new(),
        Some("abandoned their ticket"),
    );
    shard.assert_call("set_gm_level", &["\"Helper\"", "2"]);
    send(CMSG_GMTICKET_CREATE, submission(4, "private"), None);
    shard.assert_call("set_gm_level", &["\"Helper\"", "3"]);
    shard.assert_sql(&format!(
        "UPDATE game_account SET banned = true WHERE id = {staff_account}"
    ));
    send(CMSG_GMTICKET_UPDATETEXT, edit(1, "private"), None);
    shard.assert_sql(&format!(
        "UPDATE game_account SET banned = false WHERE id = {staff_account}"
    ));
    shard.assert_call(reducer, &["\"Helper\"", "false"]);
    send(CMSG_GMTICKET_DELETETICKET, Vec::new(), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ticket_moves_with_its_character_and_goes_with_a_deleted_one() {
    let source = realm("gm-ticket-source", "0");
    let destination = realm("gm-ticket-destination", "1000000000");
    let first_account = account(&source, "MOVER");
    let moving = character(&source, &first_account, "Mover");
    let second_account = account(&source, "LEAVER");
    let leaving = character(&source, &second_account, "Leaver");
    for guid in [moving, leaving] {
        let mut connection = login(&source, guid);
        request(
            &mut connection,
            CMSG_GMTICKET_CREATE,
            submission(1, "I am stuck"),
        );
        // Resting, the logout is instant.
        source.assert_sql(&format!(
            "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
        ));
        request(&mut connection, CMSG_LOGOUT_REQUEST, Vec::new());
    }

    source.assert_call("delete_character", &[&second_account, &actor(leaving)]);
    let held = tickets(&source);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(number::<u64>(&held[0], "character_guid"), moving);

    let transfer = "73091";
    source.assert_call(
        "begin_transfer",
        &[
            transfer,
            &actor(moving),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "true",
        ],
    );
    let out = source.query_rows(&format!(
        "SELECT blob FROM game_transfer_out WHERE transfer_id = {transfer}"
    ));
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    let system = actor("0");
    account(&destination, "MOVER");
    let local = character(&destination, &account(&destination, "LOCAL"), "Local");
    let mut resident = login(&destination, local);
    request(&mut resident, CMSG_GMTICKET_CREATE, submission(1, "local"));
    let existing = tickets(&destination);
    assert_eq!(existing[0]["ticket_number"], held[0]["ticket_number"]);
    destination.assert_call("import_character_blob", &[transfer, &blob, &system]);
    let arrived = tickets(&destination);
    assert_eq!(arrived.len(), 2);
    assert!(arrived.contains(&existing[0]));
    let imported = arrived
        .iter()
        .find(|row| number::<u64>(row, "character_guid") == moving)
        .unwrap();
    assert_ne!(imported["ticket_number"], existing[0]["ticket_number"]);
    let mut expected = held[0].clone();
    expected.insert("ticket_number".into(), imported["ticket_number"].clone());
    assert_eq!(imported, &expected);
    source.assert_call("confirm_import", &[transfer, &system]);
    source.assert_call("finish_transfer", &[transfer, &system]);
    assert!(tickets(&source).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_start_resets_the_ticket_queue_age() {
    let shard = realm("ticket-shard-start", "0");
    let account = account(&shard, "PLAYER");
    let guid = character(&shard, &account, "Asker");
    shard.assert_call("debug_start_virtual_clock", &["1800000000950000"]);
    let mut connection = login(&shard, guid);
    assert_eq!(
        request(&mut connection, CMSG_GMTICKET_CREATE, submission(1, "Help")),
        [word(SMSG_GMTICKET_CREATE, 2)]
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    let read = |connection: &mut ReducerConnection| {
        let packets = request(connection, CMSG_GMTICKET_GETTICKET, Vec::new());
        let ticket = &packets[1];
        assert_eq!(shown(ticket), ("Help".into(), 1));
        let body = &ticket.1;
        let start = body.len() - 14;
        [0, 4, 8].map(|i| f32::from_le_bytes(body[start + i..start + i + 4].try_into().unwrap()))
    };
    let [modified, oldest, changed] = read(&mut connection);
    assert!(modified > 0.0);
    assert_eq!([oldest, changed], [modified; 2]);
    drop(connection);
    shard.start_shard_again();
    let mut connection = login(&shard, guid);
    assert_eq!(read(&mut connection), [modified, oldest, 0.0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_shard_start_queues_no_second_report_to_the_realm() {
    let shard = realm("ticket-start-report", "0");
    // A Realm Shard that never answers: no database has this identity.
    let gone = format!(r#"{{"__identity__":"0xc200{}"}}"#, "7".repeat(60));
    shard.assert_call("operator_add_peer_shard", &[&gone, r#""realm""#]);
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{gone}}}}}"#)],
    );
    for _ in 0..2 {
        shard.start_shard_again();
        let reports = || {
            let retries = shard.query_rows("SELECT call FROM game_peer_call_retry");
            let waiting = retries
                .iter()
                .filter(|row| row["call"].contains("kind = 73,"));
            let queued = shard.query_rows("SELECT id FROM game_peer_call WHERE kind = 73");
            waiting.count() + queued.len()
        };
        // A read of the two tables can fall between the moves of a call from one to the other.
        assert!(
            poll_until(Duration::from_secs(10), || (0..3).all(|_| reports() == 1)),
            "{} reports wait",
            reports()
        );
    }
}
