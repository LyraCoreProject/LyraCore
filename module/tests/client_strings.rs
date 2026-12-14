mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, FIXTURE_REINS};
use lyracore_shared::mail::OVER_SEND_LIMITS;
use serde_json::json;
use support::{actor, number, ReducerConnection, Row, Standalone};

const SEND_MAIL: u32 = 0x238;
const SEND_MAIL_RESULT: u16 = 0x239;
const GUILD_INFO_TEXT: u32 = 0x2fc;
const MAILBOX_ENTRY: u32 = 900_238;
const MAILBOX_GO_TYPE: &str = "19";
const POSTAGE: u64 = 30;
const SENDER_MONEY: u64 = 3_000 * 10_000;
const BACKPACK_SLOT: u8 = 23;

/// A Character logged in through a native World Session beside a mailbox, and a recipient on its
/// Account.
struct Mailroom {
    shard: Standalone,
    wire: ReducerConnection,
    mailbox: u64,
    recipient: String,
}

fn mailroom(name: &str) -> Mailroom {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call(
        "create_character",
        &["1", "\"Other\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let recipient =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Other'")[0]["guid"].clone();
    shard.assert_sql("DELETE FROM game_item_instance WHERE owner_guid = 1");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    shard.assert_call("debug_set_money", &["1", &SENDER_MONEY.to_string()]);
    let at = shard
        .query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")
        .remove(0);
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &MAILBOX_ENTRY.to_string(),
            MAILBOX_GO_TYPE,
            "0",
            "0",
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
            "0",
            "0",
            "0",
            "0",
        ],
    );
    Mailroom {
        shard,
        wire,
        mailbox: lyracore_package_delta::packed_gameobject_spawn_guid(MAILBOX_ENTRY),
        recipient,
    }
}

/// What a `CMSG_SEND_MAIL` carries after its text.
#[derive(Clone, Copy)]
struct Enclosure {
    item_guid: u64,
    money: u32,
    cod: u32,
}

impl Mailroom {
    fn grant(&self, entry: u32, slot: u8) -> u64 {
        self.shard.assert_sql(&format!(
            "UPDATE game_item_template SET bonding = 0 WHERE entry = {entry}"
        ));
        self.shard
            .assert_call("debug_grant_item", &["1", &entry.to_string(), "1"]);
        self.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {slot}, soulbound = false \
             WHERE owner_guid = 1 AND entry = {entry}"
        ));
        number(
            &self.shard.query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE entry = {entry}"
            ))[0],
            "guid",
        )
    }

    fn send(&mut self, subject: &str, body: &str, enclosure: &Enclosure) -> Vec<u16> {
        self.try_send(subject, body, enclosure).unwrap()
    }

    fn try_send(
        &mut self,
        subject: &str,
        body: &str,
        enclosure: &Enclosure,
    ) -> Result<Vec<u16>, String> {
        self.try_send_to("Other", subject, body, enclosure)
    }

    fn try_send_to(
        &mut self,
        receiver: &str,
        subject: &str,
        body: &str,
        enclosure: &Enclosure,
    ) -> Result<Vec<u16>, String> {
        let mut request = self.mailbox.to_le_bytes().to_vec();
        for text in [receiver, subject, body] {
            request.extend(text.as_bytes());
            request.push(0);
        }
        // Two unknown words, the item guid, money, cash on delivery and two more unknown words.
        request.extend([0; 8]);
        request.extend(enclosure.item_guid.to_le_bytes());
        request.extend(enclosure.money.to_le_bytes());
        request.extend(enclosure.cod.to_le_bytes());
        request.extend([0; 8]);
        self.wire
            .call("native_world_receive", json!([SEND_MAIL, request]))
            .map(|rows| rows.packets().iter().filter_map(|p| p.opcode).collect())
    }

    fn letters(&self) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {}",
                self.recipient
            ))
            .len()
    }

    fn letter(&self, subject: &str) -> Row {
        self.shard
            .query_rows(&format!(
                "SELECT * FROM game_mail WHERE recipient_guid = {} AND subject = '{subject}'",
                self.recipient
            ))
            .remove(0)
    }

    fn money(&self) -> u64 {
        number(
            &self
                .shard
                .query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0],
            "money",
        )
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mail_checks_the_mailbox_before_the_recipient_and_drops_an_empty_name() {
    let mut room = mailroom("mail-send-validation");
    let plain = Enclosure {
        item_guid: 0,
        money: 0,
        cod: 50,
    };
    let mailbox = room.mailbox;
    room.mailbox = 0;
    let error = room.try_send_to("", "Test", "", &plain).unwrap_err();
    let replies: Vec<(u16, Vec<u8>)> =
        serde_json::from_str(error.strip_prefix("native_reply:").unwrap()).unwrap();
    // Mail ID zero, MAIL_SEND and MAIL_ERR_INTERNAL_ERROR, as little-endian words.
    assert_eq!(
        replies,
        [(SEND_MAIL_RESULT, vec![0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0])]
    );
    room.mailbox = mailbox;
    assert_eq!(
        room.try_send_to("", "Test", "", &plain),
        Err("native_reply:[]".into())
    );
    for opcode in [0x245, 0x246, 0x248] {
        let request = [0u8; 12];
        assert_eq!(
            room.wire
                .call("native_world_receive", json!([opcode, request]))
                .err()
                .as_deref(),
            Some("native_reply:[]")
        );
    }
    assert_eq!(room.letters(), 0);
    assert_eq!(room.money(), SENDER_MONEY);
    room.send("No item", "", &plain);
    let letter = room.letter("No item");
    assert_eq!(letter["cod"], "0");
    assert_eq!(letter["deliver_micros"], "0");
    assert_eq!(room.money(), SENDER_MONEY - POSTAGE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mail_delete_requires_a_mailbox_and_accepts_pending_and_missing_letters() {
    const MAIL_DELETE: u32 = 0x249;
    let mut room = mailroom("mail-delete");
    room.shard.assert_call(
        "debug_seed_mail",
        &["1", &room.recipient, "\"Pending\"", "\"\"", "0"],
    );
    let id: u32 = number(
        &room
            .shard
            .query_rows("SELECT id FROM game_mail WHERE subject = 'Pending'")[0],
        "id",
    );
    room.shard.assert_sql(&format!(
        "UPDATE game_mail SET deliver_micros = 9999999999999999 WHERE id = {id}"
    ));
    let exists = || {
        !room
            .shard
            .query_rows(&format!("SELECT id FROM game_mail WHERE id = {id}"))
            .is_empty()
    };
    let mut delete = |mailbox: u64| {
        let mut request = mailbox.to_le_bytes().to_vec();
        request.extend(id.to_le_bytes());
        room.wire
            .call("native_world_receive", json!([MAIL_DELETE, request]))
            .map(|rows| {
                rows.packets()
                    .iter()
                    .filter(|packet| packet.opcode == Some(SEND_MAIL_RESULT))
                    .map(|packet| packet.body.clone())
                    .collect::<Vec<_>>()
            })
    };
    assert_eq!(delete(0), Err("native_reply:[]".into()));
    assert!(exists());
    // SMSG_SEND_MAIL_RESULT carries the letter ID, MAIL_DELETED and MAIL_OK.
    let replies = [[id.to_le_bytes(), 4u32.to_le_bytes(), 0u32.to_le_bytes()].concat()];
    for _ in 0..2 {
        assert_eq!(delete(room.mailbox).unwrap(), replies);
        assert!(!exists());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_letter_of_257_bytes_carries_the_money_its_sender_attached() {
    let mut room = mailroom("client-strings-money");
    let gold_10 = 10 * 10_000;
    let enclosure = Enclosure {
        item_guid: 0,
        money: gold_10,
        cod: 0,
    };

    let answer = room.send("Ten gold", &"b".repeat(257), &enclosure);

    assert!(answer.contains(&SEND_MAIL_RESULT), "{answer:?}");
    let letter = room.letter("Ten gold");
    assert_eq!(number::<u32>(&letter, "money"), gold_10);
    assert_eq!(letter["body"].len(), 257);
    assert_eq!(room.money(), SENDER_MONEY - u64::from(gold_10) - POSTAGE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn long_letters_carry_their_money_cash_on_delivery_and_item_whole() {
    let mut room = mailroom("client-strings-letters");
    let mut paid = 0;
    for (index, (body_bytes, entry)) in [
        (257, FIXTURE_BLADE),
        (300, FIXTURE_JERKY),
        (500, FIXTURE_REINS),
    ]
    .into_iter()
    .enumerate()
    {
        let enclosure = Enclosure {
            item_guid: room.grant(entry, BACKPACK_SLOT + index as u8),
            money: 1_000 + index as u32,
            cod: 2_000 + index as u32,
        };
        let subject = format!("Letter {body_bytes}");

        let answer = room.send(&subject, &"b".repeat(body_bytes), &enclosure);

        assert!(
            answer.contains(&SEND_MAIL_RESULT),
            "{body_bytes}: {answer:?}"
        );
        let letter = room.letter(&subject);
        assert_eq!(letter["body"].len(), body_bytes);
        assert_eq!(number::<u32>(&letter, "money"), enclosure.money);
        assert_eq!(number::<u32>(&letter, "cod"), enclosure.cod);
        assert_eq!(number::<u32>(&letter, "item_entry"), entry);
        paid += u64::from(enclosure.money) + POSTAGE;
        assert_eq!(room.money(), SENDER_MONEY - paid, "{body_bytes}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_send_over_the_client_limits_is_dropped_unanswered_and_stores_nothing() {
    const GOLD_10_000: u32 = 100_000_000;
    let mut room = mailroom("client-strings-limits");
    let item_guid = room.grant(FIXTURE_JERKY, BACKPACK_SLOT);
    let plain = Enclosure {
        item_guid: 0,
        money: 0,
        cod: 0,
    };
    let priced = |cod| Enclosure {
        item_guid,
        money: 0,
        cod,
    };
    for (subject, body, enclosure) in [
        ("s".repeat(65), String::new(), plain),
        ("Long body".into(), "b".repeat(501), plain),
        ("s".repeat(65), String::new(), priced(GOLD_10_000 + 1)),
    ] {
        assert_eq!(
            room.try_send(&subject, &body, &enclosure),
            Err("native_reply:[]".into()),
            "vmangos answers an oversized send with nothing and keeps the World Session"
        );
        assert_eq!(room.letters(), 0, "the refused send stored a Mail");
        assert_eq!(
            room.money(),
            SENDER_MONEY,
            "the refused send charged postage"
        );
    }
    // The seeded sender is a GM and receives the staff notice, but no mail result.
    let excessive = priced(GOLD_10_000 + 1);
    assert_eq!(room.send("Dear", "", &excessive), [0x96]); // SMSG_MESSAGECHAT
    room.shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
    assert!(room.send("Dear", "", &excessive).is_empty());
    assert_eq!(room.letters(), 0);
    assert_eq!(room.money(), SENDER_MONEY);

    support::refused(
        &room.shard,
        "realm_mail_send",
        &[
            &actor(1),
            &room.recipient,
            "\"Operator letter\"",
            &format!("\"{}\"", "b".repeat(501)),
            "0",
            "0",
            "0",
            "true",
        ],
        OVER_SEND_LIMITS,
    );

    let at_the_limits = "s".repeat(64);
    let answer = room.send(&at_the_limits, &"b".repeat(500), &priced(GOLD_10_000));

    assert!(answer.contains(&SEND_MAIL_RESULT), "{answer:?}");
    let letter = room.letter(&at_the_limits);
    assert_eq!(letter["body"].len(), 500);
    assert_eq!(number::<u32>(&letter, "cod"), GOLD_10_000);
    assert_eq!(room.money(), SENDER_MONEY - POSTAGE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn postage_overflow_answers_not_enough_money_and_keeps_the_purse() {
    let mut room = mailroom("mail-postage-overflow");
    let enclosure = Enclosure {
        item_guid: 0,
        money: u32::MAX - 29,
        cod: 0,
    };
    let error = room.try_send("Overflow", "", &enclosure).unwrap_err();
    let replies: Vec<(u16, Vec<u8>)> =
        serde_json::from_str(error.strip_prefix("native_reply:").unwrap()).unwrap();
    // Mail ID zero, MAIL_SEND and MAIL_ERR_NOT_ENOUGH_MONEY.
    assert_eq!(
        replies,
        [(SEND_MAIL_RESULT, vec![0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0])]
    );
    assert_eq!(room.letters(), 0);
    assert_eq!(room.money(), SENDER_MONEY);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_info_text_of_500_characters_is_stored_whole() {
    let mut room = mailroom("client-strings-guild-info");
    let leader = room
        .shard
        .query_rows("SELECT name FROM game_character WHERE guid = 1")[0]["name"]
        .clone();
    room.shard.assert_call(
        "realm_guild_op",
        &[
            &actor(1),
            &format!(
                r#"{{"gmCreate":{{"leader_guid":1,"leader_name":"{leader}","leader_team":469,"leader_realm_account":1,"gm_level":1,"name":"Long Info"}}}}"#
            ),
        ],
    );
    let info = "i".repeat(500);
    let mut request = info.as_bytes().to_vec();
    request.push(0);

    room.wire
        .call("native_world_receive", json!([GUILD_INFO_TEXT, request]))
        .unwrap();

    let stored = room
        .shard
        .query_rows("SELECT info FROM game_guild WHERE name = 'Long Info'")[0]["info"]
        .clone();
    assert_eq!(stored, info);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn repeated_mail_reads_decrement_the_session_count_until_the_list_refreshes() {
    let mut room = mailroom("mail-unread");
    for subject in ["\"First\"", "\"Second\""] {
        room.shard.assert_call(
            "debug_seed_mail",
            &["1", &room.recipient, subject, "\"\"", "0"],
        );
    }
    let id: u32 = number(
        &room
            .shard
            .query_rows("SELECT id FROM game_mail WHERE subject = 'First'")[0],
        "id",
    );
    let mut read = room.mailbox.to_le_bytes().to_vec();
    read.extend(id.to_le_bytes());
    let check = |wire: &mut ReducerConnection, unread| {
        let rows = wire
            .call("native_world_receive", json!([0x284, []]))
            .unwrap();
        let signal = lyracore_shared::mail::unread_mail_signal(unread).to_le_bytes();
        assert!(rows
            .packets()
            .iter()
            .any(|packet| packet.opcode == Some(0x284) && packet.body == signal));
    };
    check(&mut room.wire, true);
    for unread in [true, false, false] {
        room.wire
            .call("native_world_receive", json!([0x247, read]))
            .unwrap();
        check(&mut room.wire, unread);
    }
    room.wire
        .call(
            "native_world_receive",
            json!([0x23a, room.mailbox.to_le_bytes()]),
        )
        .unwrap();
    check(&mut room.wire, true);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trial_mail_rejects_the_sender_and_offline_receiver_but_allows_staff_delivery() {
    let mut room = mailroom("trial-mail");
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    room.shard.assert_call(
        "provision_account",
        &[r#""RECEIVER""#, &credentials, &credentials],
    );
    let id = room
        .shard
        .query_rows("SELECT id FROM game_account WHERE username = 'RECEIVER'")[0]["id"]
        .clone();
    room.shard.assert_sql(&format!(
        "UPDATE game_character SET account_id = {id} WHERE guid = {}",
        room.recipient
    ));
    room.shard
        .assert_call("set_gm_level", &[r#""Tester""#, "0"]);
    room.shard
        .assert_call("set_restrict_unverified_accounts", &["true"]);
    let plain = Enclosure {
        item_guid: 0,
        money: 0,
        cod: 0,
    };
    let refused = |error: String| {
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(error.strip_prefix("native_reply:").unwrap()).unwrap();
        assert_eq!(
            replies,
            [(SEND_MAIL_RESULT, vec![0, 0, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0])]
        );
    };
    refused(
        room.try_send_to("Missing", "trial", "", &plain)
            .unwrap_err(),
    );
    room.shard
        .assert_call("set_account_verified", &["1", "true"]);
    refused(room.try_send("trial", "", &plain).unwrap_err());
    assert_eq!(room.letters(), 0);
    room.shard
        .assert_call("set_gm_level", &[r#""Tester""#, "1"]);
    room.send("staff", "", &plain);
    assert_eq!(room.letters(), 1);
}
