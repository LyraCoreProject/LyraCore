mod support;

use std::time::Duration;

use support::{database_identity, module_bytes, poll_until, Standalone};

// The recipient of every Mail in these tests.
const RECIPIENT: u64 = 9_100;

struct Mailroom {
    shard: Standalone,
    realm: String,
    // The default World Shard, where the letters are written.
    sender: String,
    // The World Shard that owns map 1 and holds the recipient.
    receiver: String,
}

impl Mailroom {
    fn start(name: &str) -> Self {
        let mut shard = Standalone::start_persistent(name);
        shard.publish_module();
        let realm = shard.shard_name().to_owned();
        let sender = format!("{realm}-sender");
        let receiver = format!("{realm}-receiver");
        for world in [&sender, &receiver] {
            shard.publish_named_module_bytes(world, module_bytes());
        }
        let room = Self {
            shard,
            realm,
            sender,
            receiver,
        };
        for database in [&room.realm, &room.sender, &room.receiver] {
            room.call(database, "claim_operator", &[]);
        }
        for world in [&room.sender, &room.receiver] {
            room.call(
                &room.realm,
                "operator_add_peer_shard",
                &[&room.id(world), r#""world""#],
            );
        }
        room.call(
            &room.realm,
            "operator_set_shard_role",
            &[&format!(
                r#"{{"some":{{"realm":{}}}}}"#,
                room.id(&room.sender)
            )],
        );
        room.call(
            &room.realm,
            "operator_set_map_owner",
            &["1", &room.id(&room.receiver)],
        );
        for world in [&room.sender, &room.receiver] {
            room.call(
                world,
                "operator_add_peer_shard",
                &[&room.id(&room.realm), r#""realm""#],
            );
            room.call(
                world,
                "operator_set_shard_role",
                &[&format!(
                    r#"{{"some":{{"world":{}}}}}"#,
                    room.id(&room.realm)
                )],
            );
        }
        room.hold(&room.receiver.clone());
        room
    }

    fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    fn call(&self, database: &str, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(database, reducer, args);
    }

    fn count(&self, database: &str, query: &str) -> usize {
        self.shard.query_database_rows(database, query).len()
    }

    // Puts the recipient on `world` and points the Realm Shard's directory at it.
    fn hold(&self, world: &str) {
        self.shard.insert_row_database(
            world,
            "game_character",
            &[
                ("guid", &RECIPIENT),
                ("account_id", &1u64),
                ("name", &"Postbox"),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
        self.call(
            &self.realm,
            "debug_set_directory_entries",
            &[&RECIPIENT.to_string(), "1", &self.id(world)],
        );
    }

    fn letters(&self, database: &str, subject: &str) -> usize {
        self.count(
            database,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {RECIPIENT} AND subject = '{subject}'"
            ),
        )
    }

    fn waiting(&self, database: &str) -> usize {
        self.count(database, "SELECT id FROM game_mail_forward_retry")
    }

    fn outage(&self, database: &str, outage: bool) {
        self.call(
            database,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn send(&self, money: u32, subject: &str) {
        self.call(
            &self.sender,
            "debug_send_mail_parcel",
            &[
                &RECIPIENT.to_string(),
                &money.to_string(),
                &format!("\"{subject}\""),
            ],
        );
    }

    fn eventually(&self, seconds: u64, failure: &str, condition: impl FnMut() -> bool) {
        assert!(
            poll_until(Duration::from_secs(seconds), condition),
            "{failure}"
        );
    }

    // The parcel landed once on `world` and stays landed once.
    fn lands_once(&self, world: &str, subject: &str) {
        self.eventually(30, "the parcel did not land", || {
            self.letters(world, subject) > 0
        });
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(self.letters(world, subject), 1, "the parcel landed twice");
        for database in [&self.realm, &self.sender, &self.receiver] {
            assert_eq!(
                self.waiting(database),
                0,
                "a copy of the parcel still waits"
            );
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_its_recipients_shard_cannot_run_routes_again_and_lands_once() {
    let room = Mailroom::start("mail-undelivered");
    room.outage(&room.receiver, true);
    room.send(250, "undelivered");
    room.eventually(30, "the undelivered parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    assert_eq!(room.letters(&room.receiver, "undelivered"), 0);
    room.outage(&room.receiver, false);
    room.lands_once(&room.receiver, "undelivered");
    assert_eq!(
        room.count(
            &room.receiver,
            &format!("SELECT id FROM game_mail WHERE recipient_guid = {RECIPIENT} AND money = 250"),
        ),
        1,
        "the parcel lost its money"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_queued_in_the_outbox_from_before_peer_calls_still_lands() {
    let room = Mailroom::start("mail-before-calls");
    room.call(
        &room.sender,
        "debug_queue_mail_before_calls",
        &[
            &room.id(&room.realm),
            &RECIPIENT.to_string(),
            "100",
            r#""before calls""#,
        ],
    );
    room.lands_once(&room.receiver, "before calls");
    assert_eq!(
        room.count(&room.sender, "SELECT id FROM game_mail_forward"),
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_whose_recipient_moved_between_attempts_lands_once_on_its_new_shard() {
    let room = Mailroom::start("mail-moved");
    room.outage(&room.receiver, true);
    room.send(75, "moved");
    room.eventually(30, "the undelivered parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    room.hold(&room.sender);
    room.lands_once(&room.sender, "moved");
    room.outage(&room.receiver, false);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        room.letters(&room.receiver, "moved"),
        0,
        "the old Shard got it too"
    );
    assert_eq!(room.letters(&room.sender, "moved"), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_that_cannot_be_read_or_sent_stays_waiting_with_its_money() {
    let room = Mailroom::start("mail-kept");
    let ids = || {
        let mut ids: Vec<String> = room
            .shard
            .query_database_rows(&room.sender, "SELECT id FROM game_mail_forward_retry")
            .into_iter()
            .map(|row| row["id"].clone())
            .collect();
        ids.sort();
        ids
    };
    // Over the Message Ceiling with its Letter Copy text, so it cannot be sent.
    room.call(
        &room.sender,
        "debug_queue_mail_retry",
        &[&RECIPIENT.to_string(), "500", "1100000", "true"],
    );
    room.call(
        &room.sender,
        "debug_queue_mail_retry",
        &[&RECIPIENT.to_string(), "0", "0", "false"],
    );
    let queued = ids();
    assert_eq!(queued.len(), 2);
    room.eventually(
        30,
        "a parcel that cannot be read or sent was dropped or never tried",
        || {
            let now = ids();
            now.len() == 2 && now.iter().all(|id| !queued.contains(id))
        },
    );
    assert_eq!(
        room.letters(&room.receiver, "stuck"),
        0,
        "an oversized parcel was sent"
    );
    let output = room.shard.call_database(
        &room.sender,
        "operator_remove_peer_shard",
        &[&room.id(&room.realm)],
    );
    assert!(!output.status.success(), "removal stranded two parcels");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("2 Mail parcel(s)")
            || String::from_utf8_lossy(&output.stdout).contains("2 Mail parcel(s)"),
        "the refusal does not count the parcels"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_a_world_shard_waits_for_the_mail_routed_to_it() {
    let room = Mailroom::start("mail-removal");
    room.outage(&room.receiver, true);
    room.send(10, "removal");
    room.eventually(30, "the undelivered parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    let output = room.shard.call_database(
        &room.realm,
        "operator_remove_peer_shard",
        &[&room.id(&room.receiver)],
    );
    assert!(!output.status.success(), "removal stranded a parcel");
    room.outage(&room.receiver, false);
    room.lands_once(&room.receiver, "removal");
    room.call(
        &room.realm,
        "operator_remove_peer_shard",
        &[&room.id(&room.receiver)],
    );
}
