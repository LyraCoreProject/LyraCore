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
        self.reside(world, RECIPIENT);
        self.point(world, RECIPIENT);
    }

    // Character `guid` lives on `world`.
    fn reside(&self, world: &str, guid: u64) {
        self.shard.insert_row_database(
            world,
            "game_character",
            &[
                ("guid", &guid),
                ("account_id", &1u64),
                ("name", &format!("Postbox{}", letters_of(guid))),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
    }

    // The Realm Shard's directory names `world` for Character `guid`.
    fn point(&self, world: &str, guid: u64) {
        self.call(
            &self.realm,
            "debug_set_directory_entries",
            &[&guid.to_string(), "1", &self.id(world)],
        );
    }

    fn letters(&self, database: &str, subject: &str) -> usize {
        self.letters_to(database, RECIPIENT, subject)
    }

    fn letters_to(&self, database: &str, guid: u64, subject: &str) -> usize {
        self.count(
            database,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {guid} AND subject = '{subject}'"
            ),
        )
    }

    fn in_flight(&self, database: &str) -> usize {
        self.count(database, "SELECT id FROM game_peer_call WHERE kind = 12")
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
        self.send_to(RECIPIENT, money, subject);
    }

    fn send_to(&self, guid: u64, money: u32, subject: &str) {
        self.call(
            &self.sender,
            "debug_send_mail_parcel",
            &[
                &guid.to_string(),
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
        self.lands_once_to(world, RECIPIENT, subject);
    }

    // Reads follow a copy's path, sender to Realm Shard to receiver, and count the letters last.
    fn lands_once_to(&self, world: &str, guid: u64, subject: &str) {
        self.eventually(
            30,
            "the parcel did not land, or a copy of it still waits",
            || {
                self.count(&self.sender, "SELECT id FROM game_mail_forward") == 0
                    && [&self.sender, &self.realm, &self.receiver]
                        .into_iter()
                        .all(|database| {
                            self.waiting(database) == 0
                                && self.in_flight(database) == 0
                                && self.waiting(database) == 0
                        })
                    && self.letters_to(world, guid, subject) > 0
            },
        );
        assert_eq!(
            self.letters_to(world, guid, subject),
            1,
            "the parcel landed twice"
        );
    }

    fn removal_refused(&self, database: &str, removed: &str, parcels: usize) {
        let output = self
            .shard
            .call_database(database, "operator_remove_peer_shard", &[removed]);
        assert!(!output.status.success(), "removal stranded Mail");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            text.contains(&format!("{parcels} Mail parcel(s)")),
            "the refusal does not count {parcels} parcels: {text}"
        );
    }
}

// A name made of letters only, which Character names require.
fn letters_of(guid: u64) -> String {
    guid.to_string()
        .bytes()
        .map(|digit| char::from(b'a' + digit - b'0'))
        .collect()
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
    // Each row is kept again 2 s after it is queued, so each id is read right after its queue.
    room.call(
        &room.sender,
        "debug_queue_mail_retry",
        &[&RECIPIENT.to_string(), "500", "1100000", "true"],
    );
    let mut queued = ids();
    room.call(
        &room.sender,
        "debug_queue_mail_retry",
        &[&RECIPIENT.to_string(), "0", "0", "false"],
    );
    queued.extend(
        ids()
            .into_iter()
            .filter(|id| !queued.contains(id))
            .collect::<Vec<_>>(),
    );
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
    room.removal_refused(&room.sender, &room.id(&room.realm), 2);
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
    // The parcel is either on its way or waiting to route: both count.
    for _ in 0..5 {
        room.removal_refused(&room.realm, &room.id(&room.receiver), 1);
        std::thread::sleep(Duration::from_millis(300));
    }
    room.outage(&room.receiver, false);
    room.lands_once(&room.receiver, "removal");
    room.call(
        &room.realm,
        "operator_remove_peer_shard",
        &[&room.id(&room.receiver)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_refused_where_its_recipient_does_not_live_yet_lands_once_it_does() {
    let room = Mailroom::start("mail-refused");
    let guid = 9_101;
    room.point(&room.receiver, guid);
    room.send_to(guid, 20, "refused");
    room.eventually(30, "the refused parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    room.reside(&room.receiver, guid);
    room.lands_once_to(&room.receiver, guid, "refused");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_the_realm_shard_cannot_run_waits_on_its_world_shard_and_lands_once() {
    let room = Mailroom::start("mail-realm-outage");
    room.outage(&room.realm, true);
    room.send(30, "realm outage");
    room.eventually(30, "the parcel did not wait on its World Shard", || {
        room.waiting(&room.sender) > 0
    });
    room.outage(&room.realm, false);
    room.lands_once(&room.receiver, "realm outage");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn money_in_flight_to_a_deleted_recipient_is_discarded() {
    let room = Mailroom::start("mail-deleted-recipient");
    // The fixture letters come from Character 9000001.
    let sender = 9_000_001;
    room.reside(&room.receiver, sender);
    room.point(&room.receiver, sender);
    let deleted = 9_102;
    room.call(
        &room.sender,
        "debug_report_character_deleted",
        &[&deleted.to_string()],
    );
    room.eventually(30, "the deletion did not reach the Realm Shard", || {
        room.count(
            &room.realm,
            &format!(
                "SELECT guid FROM game_character_profile WHERE guid = {deleted} AND deleted = true"
            ),
        ) == 1
    });
    room.send_to(deleted, 40, "discarded");
    room.eventually(30, "the parcel did not settle", || {
        [&room.sender, &room.realm, &room.receiver]
            .into_iter()
            .all(|database| room.in_flight(database) == 0 && room.waiting(database) == 0)
    });
    assert_eq!(room.letters_to(&room.receiver, sender, "discarded"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deleting_a_character_returns_its_priced_item_mail_to_a_sender_on_another_shard() {
    let room = Mailroom::start("mail-deleted-holder");
    // The fixture letters come from Character 9000001.
    let sender = 9_000_001;
    room.reside(&room.sender, sender);
    room.point(&room.sender, sender);
    room.send(40, "priced");
    room.lands_once(&room.receiver, "priced");
    room.shard.assert_sql_database(
        &room.receiver,
        &format!(
            "UPDATE game_mail SET item_entry = 5090050, item_stack_count = 1, cod = 250 \
             WHERE recipient_guid = {RECIPIENT}"
        ),
    );
    room.call(
        &room.receiver,
        "debug_delete_character",
        &[&RECIPIENT.to_string()],
    );
    room.lands_once_to(&room.sender, sender, "priced");
    assert_eq!(room.letters(&room.receiver, "priced"), 0);
    let back = room.shard.query_database_rows(
        &room.sender,
        &format!(
            "SELECT money, cod, check_flags, item_entry FROM game_mail \
             WHERE recipient_guid = {sender}"
        ),
    );
    assert_eq!(
        ["money", "cod", "check_flags", "item_entry"].map(|column| back[0][column].as_str()),
        ["40", "0", "2", "5090050"],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_refused_before_peer_calls_routes_again_through_them_and_lands_once() {
    let room = Mailroom::start("mail-old-refused");
    let guid = 9_103;
    room.point(&room.receiver, guid);
    room.call(
        &room.realm,
        "debug_queue_mail_before_calls",
        &[
            &room.id(&room.receiver),
            &guid.to_string(),
            "30",
            r#""old refused""#,
        ],
    );
    room.eventually(30, "the refused parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    room.reside(&room.receiver, guid);
    room.lands_once_to(&room.receiver, guid, "old refused");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parcel_for_a_shard_that_is_not_a_peer_shard_waits_and_is_never_sent() {
    let room = Mailroom::start("mail-not-peer");
    room.call(
        &room.realm,
        "operator_remove_peer_shard",
        &[&room.id(&room.receiver)],
    );
    room.send(15, "not a peer");
    room.eventually(30, "the parcel did not wait to route", || {
        room.waiting(&room.realm) > 0
    });
    for _ in 0..10 {
        assert_eq!(
            room.in_flight(&room.realm),
            0,
            "a parcel went to a Shard that is not a Peer Shard"
        );
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(
        room.letters(&room.receiver, "not a peer"),
        0,
        "a parcel landed on a Shard that is not a Peer Shard"
    );
    room.call(
        &room.realm,
        "operator_add_peer_shard",
        &[&room.id(&room.receiver), r#""world""#],
    );
    room.lands_once(&room.receiver, "not a peer");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_a_peer_shard_waits_for_a_parcel_still_on_its_way_to_it() {
    let room = Mailroom::start("mail-in-flight");
    // A Peer Shard that never answers: no database has this identity.
    let gone = format!(r#"{{"__identity__":"0xc200{}"}}"#, "7".repeat(60));
    room.call(
        &room.realm,
        "operator_add_peer_shard",
        &[&gone, r#""world""#],
    );
    let guid = 9_104;
    room.call(
        &room.realm,
        "debug_set_directory_entries",
        &[&guid.to_string(), "1", &gone],
    );
    room.send_to(guid, 50, "in flight");
    room.eventually(30, "the parcel did not leave for the silent Shard", || {
        room.in_flight(&room.realm) == 1
    });
    room.removal_refused(&room.realm, &gone, 1);
    assert_eq!(room.in_flight(&room.realm), 1, "the parcel left the outbox");
}
