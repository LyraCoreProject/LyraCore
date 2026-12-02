mod support;

use std::time::Duration;

use support::{database_identity, module_bytes, poll_until, Standalone};

// The fixture Characters; each starts with 1,000 copper.
const BUYER: u64 = 9_800;
const SELLER: u64 = 9_801;
const ITEM: u32 = 2_589;
const START: u64 = 1_000;

struct Realm {
    shard: Standalone,
    realm: String,
    // The default World Shard, where the buyer plays.
    first: String,
    // The World Shard where the seller plays.
    second: String,
}

impl Realm {
    fn start(name: &str) -> Self {
        let mut shard = Standalone::start_persistent(name);
        shard.publish_module();
        let realm = shard.shard_name().to_owned();
        let first = format!("{realm}-first");
        let second = format!("{realm}-second");
        for world in [&first, &second] {
            shard.publish_named_module_bytes(world, module_bytes());
        }
        let realm = Self {
            shard,
            realm,
            first,
            second,
        };
        for database in [&realm.realm, &realm.first, &realm.second] {
            realm.call(database, "claim_operator", &[]);
        }
        // Auction operations take their ids from the World Shard's GUID range.
        realm.call(&realm.first, "install_guid_range", &["1000000000"]);
        realm.call(&realm.second, "install_guid_range", &["2000000000"]);
        // A new Module holds the Characters every Shard starts with; two World Shards holding the
        // same ones would refuse each other's profiles for good.
        for world in [&realm.first, &realm.second] {
            for row in realm
                .shard
                .query_database_rows(world, "SELECT guid FROM game_character")
            {
                realm.call(world, "debug_delete_character", &[&row["guid"]]);
            }
        }
        for world in [&realm.first, &realm.second] {
            realm.call(
                &realm.realm,
                "operator_add_peer_shard",
                &[&realm.id(world), r#""world""#],
            );
        }
        realm.call(
            &realm.realm,
            "operator_set_shard_role",
            &[&format!(
                r#"{{"some":{{"realm":{}}}}}"#,
                realm.id(&realm.first)
            )],
        );
        realm.call(
            &realm.realm,
            "operator_set_map_owner",
            &["1", &realm.id(&realm.second)],
        );
        for world in [&realm.first, &realm.second] {
            realm.call(
                world,
                "operator_add_peer_shard",
                &[&realm.id(&realm.realm), r#""realm""#],
            );
            realm.call(
                world,
                "operator_set_shard_role",
                &[&format!(
                    r#"{{"some":{{"world":{}}}}}"#,
                    realm.id(&realm.realm)
                )],
            );
        }
        realm.resident(BUYER, "Buyer", &realm.first.clone());
        realm.resident(SELLER, "Seller", &realm.second.clone());
        realm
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

    fn value(&self, database: &str, query: &str, column: &str) -> Option<String> {
        self.shard
            .query_database_rows(database, query)
            .first()
            .map(|row| row[column].clone())
    }

    // Character `guid` lives on `world` with 1,000 copper and is online there for the Realm Shard.
    fn resident(&self, guid: u64, name: &str, world: &str) {
        self.shard.insert_row_database(
            world,
            "game_character",
            &[
                ("guid", &guid),
                ("account_id", &guid),
                ("name", &name),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
                ("money", &START),
            ],
        );
        self.call(
            &self.realm,
            "debug_seat_on_world",
            &[&guid.to_string(), "1", &self.id(world)],
        );
    }

    fn money(&self, world: &str, guid: u64) -> u64 {
        self.value(
            world,
            &format!("SELECT money FROM game_character WHERE guid = {guid}"),
            "money",
        )
        .unwrap()
        .parse()
        .unwrap()
    }

    fn outage(&self, database: &str, outage: bool) {
        self.call(
            database,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn list(&self, world: &str, seller: u64, buyout: u32, before_calls: bool) -> String {
        self.call(
            world,
            "debug_auction_list",
            &[
                &seller.to_string(),
                &ITEM.to_string(),
                "100",
                &buyout.to_string(),
                "10",
                &before_calls.to_string(),
            ],
        );
        self.eventually("the Listing did not reach the Realm Shard", || {
            self.count(&self.realm, "SELECT id FROM game_auction") == 1
        });
        self.value(&self.realm, "SELECT id FROM game_auction", "id")
            .unwrap()
    }

    fn bid(&self, listing: &str, offer: u32, before_calls: bool) {
        self.call(
            &self.first,
            "debug_auction_bid",
            &[
                &BUYER.to_string(),
                listing,
                &offer.to_string(),
                &before_calls.to_string(),
            ],
        );
    }

    fn eventually(&self, failure: &str, condition: impl FnMut() -> bool) {
        assert!(poll_until(Duration::from_secs(30), condition), "{failure}");
    }

    fn open(&self, world: &str) -> usize {
        self.count(world, "SELECT operation FROM game_auction_transaction")
    }

    // Nothing is left anywhere: no transaction, auction retry or Peer Call of kind 10.
    fn settled(&self) {
        self.eventually("auction work was left behind", || {
            [&self.realm, &self.first, &self.second]
                .iter()
                .all(|database| {
                    self.open(database) == 0
                        && self.count(database, "SELECT id FROM game_auction_retry") == 0
                        && self.count(database, "SELECT id FROM game_peer_call WHERE kind = 10")
                            == 0
                        && self.count(database, "SELECT id FROM game_peer_call_retry") == 0
                })
        });
    }

    fn removal_refused(&self, database: &str, removed: &str) {
        let output = self
            .shard
            .call_database(database, "operator_remove_peer_shard", &[removed]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success() && text.contains("auction transaction(s) or answer(s)"),
            "removal did not wait for auction work: {text}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bid_the_realm_shard_cannot_run_refunds_exactly_once() {
    let realm = Realm::start("auction-bid-undelivered");
    let listing = realm.list(&realm.second.clone(), SELLER, 0, false);
    realm.settled();
    realm.outage(&realm.realm, true);
    realm.bid(&listing, 150, false);
    realm.settled();
    realm.outage(&realm.realm, false);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        realm.money(&realm.first, BUYER),
        START,
        "the bid was not refunded once"
    );
    assert_eq!(
        realm.value(
            &realm.realm,
            "SELECT highest_bid FROM game_auction",
            "highest_bid"
        ),
        Some("0".into()),
        "the Realm Shard took a bid it never ran"
    );
    assert_eq!(realm.money(&realm.second, SELLER), START - 10);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_listing_the_realm_shard_refuses_returns_its_item_and_deposit() {
    let realm = Realm::start("auction-list-refused");
    // The Realm Shard's directory names the first World Shard for nobody but the buyer, so it
    // refuses a listing from the first World Shard for the seller placed there.
    realm.shard.insert_row_database(
        &realm.first,
        "game_character",
        &[
            ("guid", &9_802u64),
            ("account_id", &9_802u64),
            ("name", &"Stranger"),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("money", &START),
        ],
    );
    realm.call(
        &realm.first,
        "debug_auction_list",
        &["9802", &ITEM.to_string(), "100", "0", "10", "false"],
    );
    realm.settled();
    assert_eq!(
        realm.money(&realm.first, 9_802),
        START,
        "the deposit was not refunded"
    );
    assert_eq!(
        realm.count(
            &realm.first,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = 9802 AND item_entry = {ITEM}"
            ),
        ),
        1,
        "the Item did not come back by Mail once"
    );
    assert_eq!(realm.count(&realm.realm, "SELECT id FROM game_auction"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_answer_the_world_shard_cannot_run_resends_settles_once_and_a_duplicate_changes_nothing() {
    let realm = Realm::start("auction-answer-resent");
    let listing = realm.list(&realm.second.clone(), SELLER, 0, false);
    realm.settled();
    realm.outage(&realm.first, true);
    realm.bid(&listing, 150, false);
    realm.eventually("the answer did not wait to resend", || {
        realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0
    });
    let operation = realm
        .value(
            &realm.first,
            "SELECT operation FROM game_auction_transaction",
            "operation",
        )
        .expect("the bid's transaction is open");
    // Removal waits for the open transaction and for the answer on its way.
    realm.removal_refused(&realm.first, &realm.id(&realm.realm));
    realm.removal_refused(&realm.realm, &realm.id(&realm.first));
    realm.outage(&realm.first, false);
    realm.settled();
    assert_eq!(realm.money(&realm.first, BUYER), START - 150);
    // A duplicate of the answer, and an answer for an operation that never existed, are accepted
    // and change nothing.
    for operation in [operation.as_str(), "424242"] {
        realm.call(
            &realm.realm,
            "debug_auction_answer",
            &[
                &realm.id(&realm.first),
                operation,
                &BUYER.to_string(),
                "150",
                "false",
            ],
        );
    }
    realm.settled();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        realm.money(&realm.first, BUYER),
        START - 150,
        "a duplicate answer charged again"
    );
    assert_eq!(
        realm.value(
            &realm.realm,
            "SELECT highest_bid FROM game_auction",
            "highest_bid"
        ),
        Some("150".into())
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_buyout_pays_its_seller_on_another_shard_once_while_the_buyers_answer_waits() {
    let realm = Realm::start("auction-buyout");
    let listing = realm.list(&realm.second.clone(), SELLER, 500, false);
    realm.settled();
    realm.outage(&realm.first, true);
    realm.bid(&listing, 500, false);
    realm.eventually(
        "the seller was not paid while the buyer's answer waited",
        || {
            realm.count(
                &realm.second,
                &format!("SELECT id FROM game_mail WHERE recipient_guid = {SELLER} AND money > 0"),
            ) == 1
        },
    );
    realm.outage(&realm.first, false);
    realm.settled();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(realm.money(&realm.first, BUYER), START - 500);
    // Proceeds: the price less the 5% cut, with the deposit back.
    assert_eq!(
        realm.value(
            &realm.second,
            &format!("SELECT money FROM game_mail WHERE recipient_guid = {SELLER} AND money > 0"),
            "money"
        ),
        Some("485".into())
    );
    assert_eq!(
        realm.count(
            &realm.second,
            &format!("SELECT id FROM game_mail WHERE recipient_guid = {SELLER}"),
        ),
        1,
        "the seller was paid more than once"
    );
    realm.eventually("the buyer did not get the Item once", || {
        realm.count(
            &realm.first,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {BUYER} AND item_entry = {ITEM}"
            ),
        ) == 1
    });
    assert_eq!(realm.count(&realm.realm, "SELECT id FROM game_auction"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_request_and_an_answer_queued_before_peer_calls_still_complete() {
    let realm = Realm::start("auction-before-calls");
    let listing = realm.list(&realm.second.clone(), SELLER, 0, true);
    realm.settled();
    assert_eq!(realm.money(&realm.second, SELLER), START - 10);
    // The bid's own answer waits behind an outage; an answer from before Peer Calls settles it
    // first, and the resent one then changes nothing.
    realm.outage(&realm.first, true);
    realm.bid(&listing, 150, false);
    realm.eventually("the answer did not wait to resend", || {
        realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0
    });
    let operation = realm
        .value(
            &realm.first,
            "SELECT operation FROM game_auction_transaction",
            "operation",
        )
        .expect("the bid's transaction is open");
    realm.call(
        &realm.realm,
        "debug_auction_answer",
        &[
            &realm.id(&realm.first),
            &operation,
            &BUYER.to_string(),
            "150",
            "true",
        ],
    );
    realm.eventually(
        "the answer from before Peer Calls did not settle the bid",
        || realm.open(&realm.first) == 0,
    );
    realm.outage(&realm.first, false);
    realm.settled();
    assert_eq!(realm.money(&realm.first, BUYER), START - 150);
}
