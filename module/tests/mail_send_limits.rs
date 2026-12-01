mod support;

use lyracore_shared::mail::OVER_SEND_LIMITS;
use serde_json::json;
use support::{number, refused, ReducerConnection, Standalone};

const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
const SEND_MAIL: u32 = 0x238;
const SEND_MAIL_RESULT: u16 = 0x239;
const MAILBOX_ENTRY: &str = "900238";
const MAILBOX_GO_TYPE: &str = "19";
const SENDER_MONEY: u32 = 1000;
const POSTAGE: u32 = 30;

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
            MAILBOX_ENTRY,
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
    let mailbox =
        lyracore_package_delta::packed_gameobject_spawn_guid(MAILBOX_ENTRY.parse().unwrap());
    Mailroom {
        shard,
        wire,
        mailbox,
        recipient,
    }
}

impl Mailroom {
    fn send(&mut self, subject: &str, body: &str) -> Result<Vec<u16>, String> {
        let mut request = self.mailbox.to_le_bytes().to_vec();
        for text in ["Other", subject, body] {
            request.extend(text.as_bytes());
            request.push(0);
        }
        // Two unknown words, the item guid, money, cash on delivery and two more unknown words.
        request.extend([0; 32]);
        self.wire
            .call("native_world_receive", json!([SEND_MAIL, request]))
            .map(|rows| rows.packets().iter().filter_map(|p| p.opcode).collect())
    }

    fn subjects(&self) -> Vec<String> {
        self.shard
            .query_rows(&format!(
                "SELECT subject FROM game_mail WHERE recipient_guid = {}",
                self.recipient
            ))
            .into_iter()
            .map(|row| row["subject"].clone())
            .collect()
    }

    fn money(&self) -> u32 {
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
fn an_oversized_subject_or_body_is_refused_and_stores_nothing() {
    let mut room = mailroom("mail-send-limits");

    assert_eq!(
        room.send(&"s".repeat(65), ""),
        Err("native_reply:[]".into()),
        "vmangos answers an oversized subject with nothing and keeps the World Session"
    );
    assert!(room.subjects().is_empty(), "the refused send stored a Mail");
    assert_eq!(
        room.money(),
        SENDER_MONEY,
        "the refused send charged postage"
    );

    let recipient = room.recipient.clone();
    let send_args = |body: &str| {
        [
            ACTOR.to_string(),
            recipient.clone(),
            "\"Long letter\"".into(),
            format!("\"{body}\""),
            "0".into(),
            "0".into(),
            "0".into(),
            "true".into(),
        ]
    };
    let oversized = send_args(&"b".repeat(501));
    let oversized: Vec<&str> = oversized.iter().map(String::as_str).collect();
    refused(&room.shard, "realm_mail_send", &oversized, OVER_SEND_LIMITS);
    assert!(room.subjects().is_empty(), "the refused body stored a Mail");
    assert_eq!(
        room.money(),
        SENDER_MONEY,
        "the refused body charged postage"
    );

    let at_the_limits = "s".repeat(64);
    // The 1.12 decoder reads at most 255 bytes of a client string.
    let answer = room.send(&at_the_limits, &"b".repeat(255)).unwrap();
    assert!(answer.contains(&SEND_MAIL_RESULT), "{answer:?}");
    let longest = send_args(&"b".repeat(500));
    let longest: Vec<&str> = longest.iter().map(String::as_str).collect();
    room.shard.assert_call("realm_mail_send", &longest);
    assert_eq!(room.subjects(), [at_the_limits, "Long letter".into()]);
    assert_eq!(room.money(), SENDER_MONEY - 2 * POSTAGE);
}
