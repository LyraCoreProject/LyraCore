mod support;

use std::time::Duration;

use support::{actor, database_identity, module_bytes, poll_until, Standalone};

// The fixture Characters; each starts with 1,000 copper.
const BUYER: u64 = 9_800;
const SELLER: u64 = 9_801;
const RIVAL: u64 = 9_803;
const ITEM: u32 = 2_589;
const START: u64 = 1_000;
// The Worn Shortsword every new Module holds, which a test lists from the seller's bags at a 15
// copper deposit.
const SWORD: u32 = 25;
const DEPOSIT: u64 = 15;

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

    // Character `guid` enters the world on `world`, its copper now in its World Entity, with one
    // Worn Shortsword in its bags; returns the Item's guid.
    fn in_world_with_sword(&self, world: &str, guid: u64) -> String {
        self.call(world, "debug_spawn_player_entity", &[&guid.to_string()]);
        self.shard.assert_sql_database(
            world,
            &format!(
                "UPDATE game_item_template SET bonding = 0, sell_price = 100 WHERE entry = {SWORD}"
            ),
        );
        self.call(
            world,
            "debug_grant_item",
            &[&guid.to_string(), &SWORD.to_string(), "1"],
        );
        let item = format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {SWORD}"
        );
        let item = self
            .value(world, &item, "guid")
            .expect("the sword is in the bags");
        self.shard.assert_sql_database(
            world,
            &format!("UPDATE game_item_instance SET soulbound = false WHERE guid = {item}"),
        );
        item
    }

    // Lists the seller's sword as a gift they wrapped, and waits for the Listing.
    fn list_gift(&self, buyout: u32) -> String {
        let sword = self.in_world_with_sword(&self.second, SELLER);
        self.shard.insert_row_database(
            &self.second,
            "game_item_dynflags",
            &[
                ("item_guid", &sword),
                ("owner_guid", &SELLER),
                ("unlocked", &false),
                ("wrapped_entry", &ITEM),
                ("wrapped_unlocked", &false),
                ("gift_creator_guid", &SELLER),
            ],
        );
        self.call(
            &self.second,
            "debug_auction_list_from_bags",
            &[&SELLER.to_string(), &sword, "100", &buyout.to_string()],
        );
        self.eventually("the Listing did not reach the Realm Shard", || {
            self.listing().is_some()
        });
        self.settled();
        sword
    }

    fn sword_in_bags(&self, world: &str, guid: u64) -> usize {
        self.count(
            world,
            &format!(
                "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {SWORD}"
            ),
        )
    }

    fn mail(&self, world: &str, guid: u64, condition: &str) -> usize {
        self.count(
            world,
            &format!("SELECT id FROM game_mail WHERE recipient_guid = {guid} AND {condition}"),
        )
    }

    fn live_money(&self, world: &str, guid: u64) -> u64 {
        self.value(
            world,
            &format!("SELECT money FROM game_world_entity WHERE guid = {guid}"),
            "money",
        )
        .unwrap()
        .parse()
        .unwrap()
    }

    // Lists the sword of in-world `seller` on `world` at a start bid of 100.
    fn list_sword(&self, world: &str, seller: u64, item: &str) {
        self.call(
            world,
            "debug_auction_list_from_bags",
            &[&seller.to_string(), item, "100", "0"],
        );
    }

    fn listing(&self) -> Option<String> {
        self.value(&self.realm, "SELECT id FROM game_auction", "id")
    }

    fn highest_bid(&self) -> Option<String> {
        self.value(
            &self.realm,
            "SELECT highest_bid FROM game_auction",
            "highest_bid",
        )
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
        self.bid_as(BUYER, listing, offer, before_calls);
    }

    fn bid_as(&self, bidder: u64, listing: &str, offer: u32, before_calls: bool) {
        self.call(
            &self.first,
            "debug_auction_bid",
            &[
                &bidder.to_string(),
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

    // No Shard holds an auction transaction, list request, auction retry, kind 10 call or Peer Call
    // retry of any kind.
    fn settled(&self) {
        self.eventually("auction work was left behind", || {
            [&self.realm, &self.first, &self.second]
                .iter()
                .all(|database| {
                    self.open(database) == 0
                        && self.count(database, "SELECT connection FROM game_auction_browse") == 0
                        && self.count(database, "SELECT id FROM game_auction_retry") == 0
                        && self.quiet(database, 10)
                })
        });
    }

    // Retry, call, retry: a call that moves between the tables during the reads is still seen.
    fn quiet(&self, database: &str, kind: u8) -> bool {
        self.count(database, "SELECT id FROM game_peer_call_retry") == 0
            && self.count(
                database,
                &format!("SELECT id FROM game_peer_call WHERE kind = {kind}"),
            ) == 0
            && self.count(database, "SELECT id FROM game_peer_call_retry") == 0
    }

    // The Mail a cancel sends from the Realm Shard is a kind 12 call.
    fn mail_settled(&self) {
        self.eventually("auction Mail was left behind", || {
            [&self.realm, &self.first, &self.second]
                .iter()
                .all(|database| self.quiet(database, 12))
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
    let sword = realm.in_world_with_sword(&realm.first.clone(), 9_802);
    realm.list_sword(&realm.first.clone(), 9_802, &sword);
    realm.settled();
    assert_eq!(
        realm.live_money(&realm.first, 9_802),
        START,
        "the deposit was not refunded"
    );
    assert_eq!(
        realm.sword_in_bags(&realm.first, 9_802),
        0,
        "the listing did not take the Item from the bags"
    );
    assert_eq!(
        realm.mail(&realm.first, 9_802, &format!("item_entry = {SWORD}")),
        1,
        "the Item did not come back by Mail once"
    );
    assert_eq!(realm.count(&realm.realm, "SELECT id FROM game_auction"), 0);
    assert_eq!(
        realm.value(
            &realm.first,
            "SELECT item_guid FROM game_mail_item_guid",
            "item_guid"
        ),
        Some(sword)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wrapped_gift_sold_to_a_buyer_on_another_shard_arrives_wrapped() {
    let realm = Realm::start("auction-gift");
    let sword = realm.list_gift(500);
    assert_eq!(
        realm.count(
            &realm.realm,
            "SELECT listing_operation_id FROM game_auction_dynflags"
        ),
        1,
        "the Listing does not hold the gift's flags"
    );

    let listing = realm.listing().unwrap();
    realm.bid(&listing, 500, false);
    realm.settled();
    realm.mail_settled();

    realm.eventually("the buyer did not get the gift", || {
        realm.mail(&realm.first, BUYER, &format!("item_entry = {SWORD}")) == 1
    });
    let mail = realm
        .value(
            &realm.first,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {BUYER} AND item_entry = {SWORD}"
            ),
            "id",
        )
        .unwrap();
    assert_eq!(
        realm.value(
            &realm.first,
            &format!("SELECT item_guid FROM game_mail_item_guid WHERE mail_id = {mail}"),
            "item_guid"
        ),
        Some(sword)
    );
    let flags = realm
        .value(
            &realm.first,
            &format!("SELECT dynflags FROM game_mail_dynflags WHERE mail_id = {mail}"),
            "dynflags",
        )
        .expect("the buyer's Mail holds the gift's flags");
    assert!(flags.contains(&SELLER.to_string()), "{flags}");
    assert_eq!(
        realm.count(
            &realm.realm,
            "SELECT listing_operation_id FROM game_auction_dynflags"
        ),
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cancelled_gift_listing_returns_the_gift_wrapped() {
    let realm = Realm::start("auction-gift-cancel");
    let sword = realm.list_gift(0);
    let listing = realm.listing().unwrap();

    realm.call(
        &realm.second,
        "debug_auction_cancel",
        &[&SELLER.to_string(), &listing],
    );
    realm.settled();
    realm.mail_settled();

    realm.eventually("the gift did not come back by Mail", || {
        realm.mail(&realm.second, SELLER, &format!("item_entry = {SWORD}")) == 1
    });
    let mail = realm
        .value(
            &realm.second,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {SELLER} AND item_entry = {SWORD}"
            ),
            "id",
        )
        .unwrap();
    realm.call(
        &realm.second,
        "realm_mail_take_item",
        &[&actor(SELLER), &mail],
    );
    let flags = realm
        .shard
        .query_database_rows(&realm.second, "SELECT * FROM game_item_dynflags");
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(flags[0]["item_guid"], sword);
    assert_eq!(
        (
            flags[0]["wrapped_entry"].as_str(),
            flags[0]["gift_creator_guid"].as_str()
        ),
        (ITEM.to_string().as_str(), SELLER.to_string().as_str())
    );
    assert_eq!(
        realm.count(
            &realm.realm,
            "SELECT listing_operation_id FROM game_auction_dynflags"
        ),
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auction_item_identity_survives_a_failed_buyout_and_collection_on_another_shard() {
    let realm = Realm::start("auction-item-identity");
    let sword = realm.in_world_with_sword(&realm.second, SELLER);
    for world in [&realm.first, &realm.second] {
        realm.shard.assert_sql_database(
            world,
            &format!(
                "UPDATE game_item_template SET max_stack = 20, bonding = 0 WHERE entry = {SWORD}"
            ),
        );
    }
    realm.shard.assert_sql_database(&realm.second, &format!(
        "UPDATE game_item_instance SET stack_count = 20, durability = 7, enchant_id = 9, random_property_id = 117 WHERE guid = {sword}"
    ));
    let state = format!("SELECT guid, created_at, stack_count, durability, enchant_id, random_property_id FROM game_item_instance WHERE guid = {sword}");
    let before = realm.shard.query_database_rows(&realm.second, &state);
    assert_eq!(before.len(), 1);
    let locations = || {
        let count = |table: &str, key: &str| {
            let query = format!("SELECT {key} FROM {table} WHERE {key} = {sword}");
            [&realm.realm, &realm.first, &realm.second]
                .into_iter()
                .map(|db| realm.count(db, &query))
                .sum::<usize>()
        };
        (
            count("game_item_instance", "guid"),
            count("game_auction", "item_guid"),
            count("game_mail_item_guid", "item_guid"),
            count("game_detached_item", "item_guid"),
        )
    };
    assert_eq!(locations(), (1, 0, 0, 0));
    realm.call(
        &realm.second,
        "debug_auction_list_from_bags",
        &[&SELLER.to_string(), &sword, "100", "500"],
    );
    realm.settled();
    let listing = realm.listing().unwrap();
    assert_eq!(locations(), (0, 1, 0, 1));

    // The conflict is detected when attaching the winner's Item, after close_listing.
    realm.shard.insert_row_database(
        &realm.realm,
        "game_mail_item_guid",
        &[("mail_id", &99), ("item_guid", &sword)],
    );
    realm.bid(&listing, 500, false);
    realm.settled();
    realm.mail_settled();
    assert_eq!(realm.money(&realm.first, BUYER), START);
    assert_eq!(realm.listing().as_ref(), Some(&listing));
    assert_eq!(
        realm.count(&realm.realm, "SELECT auction_id FROM game_auction_expiry"),
        1
    );
    assert_eq!(realm.mail(&realm.first, BUYER, "item_entry > 0"), 0);
    assert_eq!(realm.mail(&realm.second, SELLER, "money > 0"), 0);
    realm.shard.assert_sql_database(
        &realm.realm,
        "DELETE FROM game_mail_item_guid WHERE mail_id = 99",
    );
    assert_eq!(locations(), (0, 1, 0, 1));

    realm.bid(&listing, 500, false);
    realm.settled();
    realm.mail_settled();
    assert_eq!(locations(), (0, 0, 1, 1));
    let mail = realm
        .value(
            &realm.first,
            &format!(
                "SELECT id FROM game_mail WHERE recipient_guid = {BUYER} AND item_entry = {SWORD}"
            ),
            "id",
        )
        .unwrap();
    realm.call(
        &realm.first,
        "debug_spawn_player_entity",
        &[&BUYER.to_string()],
    );
    realm.call(
        &realm.first,
        "realm_mail_take_item",
        &[&actor(BUYER), &mail],
    );
    assert_eq!(locations(), (1, 0, 0, 0));
    assert_eq!(realm.sword_in_bags(&realm.first, BUYER), 1);
    assert_eq!(
        realm.shard.query_database_rows(&realm.first, &state),
        before
    );
    assert!(!realm
        .shard
        .call_database(
            &realm.first,
            "realm_mail_take_item",
            &[&actor(BUYER), &mail]
        )
        .status
        .success());
    assert_eq!(locations(), (1, 0, 0, 0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_repeated_sale_and_answer_change_nothing_after_both_shards_delete_their_receipts() {
    let realm = Realm::start("auction-receipts-deleted");
    let sword = realm.in_world_with_sword(&realm.second, SELLER);
    let seller = SELLER.to_string();
    let sale = [seller.as_str(), sword.as_str(), "100", "500"];
    realm.call(&realm.second, "debug_auction_list_from_bags", &sale);
    realm.settled();
    let receipts = "SELECT operation_id FROM game_auction_operation_receipt";
    let operation = realm
        .value(&realm.realm, receipts, "operation_id")
        .expect("the Realm Shard holds the receipt");
    assert_eq!(
        realm.value(&realm.second, receipts, "operation_id"),
        Some(operation.clone())
    );
    realm.bid(&realm.listing().unwrap(), 500, false);
    realm.settled();
    realm.mail_settled();
    realm.eventually("the sale did not reach both Characters by Mail", || {
        realm.mail(&realm.first, BUYER, &format!("item_entry = {SWORD}")) == 1
            && realm.mail(&realm.second, SELLER, "money > 0") == 1
    });

    let holding = [&realm.realm, &realm.second];
    for database in holding {
        realm.shard.assert_sql_database(
            database,
            "UPDATE game_auction_operation_receipt SET expires_micros = 0",
        );
    }
    // The walk over the receipts runs in one second of each minute.
    let deleted = poll_until(Duration::from_secs(90), || {
        holding.iter().all(|database| {
            realm.call(
                database,
                "reap_movement_events",
                &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":1000000}}}"#],
            );
            realm.count(database, receipts) == 0
        })
    });
    assert!(deleted, "a receipt was left behind");

    let everything = || {
        let mut rows = Vec::new();
        for database in [&realm.realm, &realm.first, &realm.second] {
            for query in [
                "SELECT id FROM game_auction",
                "SELECT guid, owner_guid FROM game_item_instance",
                "SELECT item_guid FROM game_detached_item",
                "SELECT mail_id, item_guid FROM game_mail_item_guid",
                "SELECT id, recipient_guid, item_entry, money FROM game_mail",
            ] {
                let mut found = realm.shard.query_database_rows(database, query);
                found.sort();
                rows.push((database, query, found));
            }
        }
        let purses = (
            realm.money(&realm.first, BUYER),
            realm.live_money(&realm.second, SELLER),
        );
        (rows, purses)
    };
    let before = everything();
    assert_eq!(before.1, (START - 500, START - DEPOSIT));

    let repeated = realm
        .shard
        .call_database(&realm.second, "debug_auction_list_from_bags", &sale);
    assert!(!repeated.status.success(), "the sword was sold twice");
    realm.call(
        &realm.realm,
        "debug_auction_answer",
        &[
            &realm.id(&realm.second),
            &operation,
            &seller,
            &DEPOSIT.to_string(),
            "false",
        ],
    );
    realm.settled();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(everything(), before);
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
    realm.bid(&listing, 150, false);
    realm.settled();
    assert_eq!(realm.money(&realm.first, BUYER), START - 150);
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
    assert_eq!(realm.mail(&realm.first, BUYER, "money > 0"), 0);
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quote_then_a_cancel_charges_the_cut_once_and_ends_the_listing() {
    let realm = Realm::start("auction-cancel");
    let second = realm.second.clone();
    let sword = realm.in_world_with_sword(&second, SELLER);
    realm.list_sword(&second, SELLER, &sword);
    realm.settled();
    let listing = realm.listing().expect("the sword is listed");
    assert_eq!(realm.sword_in_bags(&second, SELLER), 0);
    realm.bid(&listing, 150, false);
    realm.settled();
    realm.call(
        &second,
        "debug_auction_cancel",
        &[&SELLER.to_string(), &listing],
    );
    realm.settled();
    realm.mail_settled();
    assert_eq!(realm.listing(), None, "the Listing is still active");
    // The seller paid the deposit and the 5% cut of the 150 bid, once.
    assert_eq!(realm.live_money(&second, SELLER), START - DEPOSIT - 7);
    assert_eq!(
        realm.mail(&second, SELLER, &format!("item_entry = {SWORD}")),
        1
    );
    // The bidder's 150 comes back by Mail.
    assert_eq!(realm.money(&realm.first, BUYER), START - 150);
    assert_eq!(realm.mail(&realm.first, BUYER, "money = 150"), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cancel_refused_because_a_new_bid_changed_the_cut_refunds_it_and_the_seller_can_retry() {
    let realm = Realm::start("auction-cancel-changed");
    let (first, second) = (realm.first.clone(), realm.second.clone());
    realm.resident(RIVAL, "Rival", &first);
    let sword = realm.in_world_with_sword(&second, SELLER);
    realm.list_sword(&second, SELLER, &sword);
    realm.settled();
    let listing = realm.listing().expect("the sword is listed");
    realm.bid(&listing, 150, false);
    realm.settled();
    // The quote of a 7 copper cut waits for the seller's Shard while a rival bids 300.
    realm.outage(&second, true);
    realm.call(
        &second,
        "debug_auction_cancel",
        &[&SELLER.to_string(), &listing],
    );
    realm.eventually("the quote did not wait to resend", || {
        realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0
    });
    realm.bid_as(RIVAL, &listing, 300, false);
    realm.eventually("the rival's bid did not land", || {
        realm.highest_bid() == Some("300".into()) && realm.open(&first) == 0
    });
    realm.outage(&second, false);
    realm.settled();
    assert_eq!(
        realm.highest_bid(),
        Some("300".into()),
        "the Listing was cancelled"
    );
    assert_eq!(
        realm.live_money(&second, SELLER),
        START - DEPOSIT,
        "the 7 copper cut was not refunded"
    );
    // The seller retries at the new cut, 5% of 300.
    realm.call(
        &second,
        "debug_auction_cancel",
        &[&SELLER.to_string(), &listing],
    );
    realm.settled();
    realm.mail_settled();
    assert_eq!(
        realm.listing(),
        None,
        "the retried cancel did not end the Listing"
    );
    assert_eq!(realm.live_money(&second, SELLER), START - DEPOSIT - 15);
    assert_eq!(
        realm.mail(&second, SELLER, &format!("item_entry = {SWORD}")),
        1
    );
    assert_eq!(realm.money(&first, BUYER), START - 150);
    assert_eq!(realm.mail(&first, BUYER, "money = 150"), 1);
    assert_eq!(realm.money(&first, RIVAL), START - 300);
    assert_eq!(realm.mail(&first, RIVAL, "money = 300"), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_answer_the_world_shard_refuses_resends_and_settles_once_it_lists_the_realm_shard_again() {
    let realm = Realm::start("auction-answer-refused");
    let first = realm.first.clone();
    let listing = realm.list(&realm.second.clone(), SELLER, 0, false);
    realm.settled();
    realm.outage(&first, true);
    realm.bid(&listing, 150, false);
    realm.eventually("the answer did not wait to resend", || {
        realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0
    });
    // The buyer's Shard stops listing the Realm Shard, so it refuses the answer as
    // "peer_refusal:caller is not a Peer Shard" rather than leaving it Undelivered.
    realm.call(
        &first,
        "debug_forget_peer_shard",
        &[&realm.id(&realm.realm)],
    );
    realm.outage(&first, false);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(realm.open(&first), 1, "the refused answer settled the bid");
    // The answer moves between the two tables, and two reads are not one snapshot: an answer
    // refused between them is in the retry table by the third read.
    let resending = realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0
        || realm.count(
            &realm.realm,
            "SELECT id FROM game_peer_call WHERE kind = 10",
        ) > 0
        || realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") > 0;
    assert!(
        resending,
        "the Realm Shard stopped resending a refused answer"
    );
    realm.call(
        &first,
        "operator_add_peer_shard",
        &[&realm.id(&realm.realm), r#""realm""#],
    );
    realm.settled();
    assert_eq!(realm.money(&first, BUYER), START - 150);
    assert_eq!(realm.highest_bid(), Some("150".into()));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_session_has_one_list_request_in_flight() {
    let realm = Realm::start("auction-one-list");
    let first = realm.first.clone();
    realm.call(&first, "debug_spawn_player_entity", &[&BUYER.to_string()]);
    let owner_page = |realm: &Realm| {
        realm.call(
            &first,
            "debug_auction_query",
            &[&BUYER.to_string(), "1", "[0,0,0,0]"],
        );
    };
    let in_flight = |realm: &Realm| {
        realm.value(
            &first,
            "SELECT operation FROM game_auction_browse",
            "operation",
        )
    };
    // The page is lost on its way back and not resent, so the list request stays in flight.
    let lost_page = |realm: &Realm| {
        realm.eventually("the lost page was not settled", || {
            realm.count(&first, "SELECT id FROM game_peer_call WHERE kind = 10") == 0
                && realm.count(
                    &realm.realm,
                    "SELECT id FROM game_peer_call WHERE kind = 10",
                ) == 0
                && realm.count(&realm.realm, "SELECT id FROM game_peer_call_retry") == 0
        });
    };
    realm.outage(&first, true);
    owner_page(&realm);
    let request = in_flight(&realm).expect("the list request is in flight");
    lost_page(&realm);
    realm.outage(&first, false);
    owner_page(&realm);
    assert_eq!(
        in_flight(&realm),
        Some(request.clone()),
        "a second list request went out while one was in flight"
    );
    // Its page arrives, and the next request goes out.
    let page = |realm: &Realm, request: &str| {
        realm.call(
            &realm.realm,
            "debug_auction_page",
            &[&realm.id(&first), request, &BUYER.to_string()],
        );
    };
    page(&realm, &request);
    realm.eventually("the page did not end the list request", || {
        in_flight(&realm).is_none()
    });
    realm.outage(&first, true);
    owner_page(&realm);
    let next = in_flight(&realm).expect("the list request after the page did not go out");
    assert_ne!(next, request);
    lost_page(&realm);
    realm.outage(&first, false);
    page(&realm, &next);
    realm.settled();
}
