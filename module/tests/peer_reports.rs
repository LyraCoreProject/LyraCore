mod support;

use std::time::Duration;

use support::{database_identity, module_bytes, poll_until, Standalone};

struct Realm {
    shard: Standalone,
    realm: String,
    world: String,
}

impl Realm {
    // A Realm Shard and one World Shard, listed on each other, with no report due.
    fn start(name: &str) -> Self {
        let mut shard = Standalone::start_persistent(name);
        shard.publish_module();
        let realm = shard.shard_name().to_owned();
        let world = format!("{realm}-world");
        shard.publish_named_module_bytes(&world, module_bytes());
        for database in [&realm, &world] {
            shard.assert_call_database(database, "claim_operator", &[]);
        }
        let (realm_id, world_id) = (
            database_identity(&shard, &realm),
            database_identity(&shard, &world),
        );
        shard.assert_call_database(
            &realm,
            "operator_add_peer_shard",
            &[&world_id, r#""world""#],
        );
        shard.assert_call_database(
            &world,
            "operator_add_peer_shard",
            &[&realm_id, r#""realm""#],
        );
        shard.assert_call_database(
            &realm,
            "operator_set_shard_role",
            &[&format!(r#"{{"some":{{"realm":{world_id}}}}}"#)],
        );
        shard.assert_call_database(
            &world,
            "operator_set_shard_role",
            &[&format!(r#"{{"some":{{"world":{realm_id}}}}}"#)],
        );
        let realm = Self {
            shard,
            realm,
            world,
        };
        assert!(
            poll_until(Duration::from_secs(30), || realm.idle()),
            "the Realm Shard did not settle its first reports"
        );
        realm
    }

    fn count(&self, database: &str, table: &str) -> usize {
        self.shard
            .query_database_rows(database, &format!("SELECT * FROM {table}"))
            .len()
    }

    fn idle(&self) -> bool {
        self.count(&self.realm, "game_peer_report_due") == 0
            && self.count(&self.realm, "game_peer_report_key") == 0
            && self.count(&self.realm, "game_peer_report") == 0
    }

    fn attempts(&self) -> u32 {
        self.shard
            .query_database_rows(&self.realm, "SELECT attempt FROM game_peer_report_due")
            .first()
            .map_or(0, |row| row["attempt"].parse().unwrap())
    }

    fn outage(&self, outage: bool) {
        self.shard.assert_call_database(
            &self.world,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn report_profiles(&self, first: u64, count: u32, name: &str) {
        self.shard.assert_call_database(
            &self.realm,
            "debug_report_profiles",
            &[&first.to_string(), &count.to_string(), &format!("{name:?}")],
        );
    }

    fn world_name(&self, guid: u64) -> Option<String> {
        self.shard
            .query_database_rows(
                &self.world,
                &format!("SELECT name FROM game_character_profile WHERE guid = {guid}"),
            )
            .first()
            .map(|row| row["name"].trim_matches('"').to_owned())
    }

    // The profile count of each report the World Shard applied, oldest first.
    fn received(&self) -> Vec<usize> {
        let mut rows = self.shard.query_database_rows(
            &self.world,
            "SELECT id, profiles FROM game_debug_peer_report_received",
        );
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        rows.iter()
            .map(|row| row["profiles"].parse().unwrap())
            .collect()
    }

    // The Group events of every report the World Shard applied, in ascending order.
    fn delivered_events(&self) -> Vec<u64> {
        let mut events: Vec<u64> = (self.shard.query_database_rows(
            &self.world,
            "SELECT event FROM game_debug_peer_report_event",
        ))
        .iter()
        .map(|row| row["event"].parse().unwrap())
        .collect();
        events.sort_unstable();
        events
    }

    fn stays_idle(&self, failure: &str) {
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(250));
            assert!(self.idle(), "{failure}");
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refusing_world_shard_holds_one_due_row_and_receives_only_the_latest_value() {
    let realm = Realm::start("peer-report-refused");
    realm.outage(true);
    realm.report_profiles(900, 1, "Alpha");
    assert!(
        poll_until(Duration::from_secs(20), || realm.attempts() >= 1),
        "the undelivered report was not scheduled again"
    );
    realm.report_profiles(900, 1, "Beta");
    realm.report_profiles(900, 1, "Gamma");
    assert_eq!(realm.count(&realm.realm, "game_peer_report_due"), 1);
    assert_eq!(
        realm.count(&realm.realm, "game_peer_report_key"),
        1,
        "three changes of one profile should hold one key"
    );

    let before = realm.received().len();
    realm.outage(false);
    assert!(
        poll_until(Duration::from_secs(45), || realm.world_name(900).as_deref()
            == Some("Gamma")),
        "the World Shard never received the latest profile"
    );
    realm.stays_idle("the Realm Shard kept reporting after the World Shard accepted");
    assert_eq!(
        realm.received()[before..],
        [1],
        "the World Shard should apply one report carrying the latest profile"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_key_changed_while_its_report_is_in_flight_survives_that_report() {
    let realm = Realm::start("peer-report-in-flight");
    let world = database_identity(&realm.shard, &realm.world);
    realm.shard.assert_call_database(
        &realm.realm,
        "debug_change_profile_in_flight",
        &[&world, "910", r#""Before""#, r#""After""#],
    );
    assert!(
        poll_until(Duration::from_secs(30), || realm.world_name(910).as_deref()
            == Some("After")),
        "the change made while a report was in flight never reached the World Shard"
    );
    assert!(
        poll_until(Duration::from_secs(20), || realm.idle()),
        "the Realm Shard did not settle its reports"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_event_reaches_a_refusing_world_shard_exactly_once() {
    let realm = Realm::start("peer-report-events");
    let store = |count: u32| {
        realm.shard.assert_call_database(
            &realm.realm,
            "debug_store_group_events",
            &[&count.to_string()],
        );
    };
    let delivered = || realm.delivered_events();

    realm.outage(true);
    store(3);
    assert!(
        poll_until(Duration::from_secs(20), || realm.attempts() >= 2),
        "the undelivered report was not sent again"
    );
    store(2);
    realm.outage(false);
    assert!(
        poll_until(Duration::from_secs(45), || delivered().len() >= 5),
        "the World Shard did not receive the events stored during its outage"
    );
    store(1);
    assert!(
        poll_until(Duration::from_secs(20), || delivered().len() >= 6),
        "the World Shard did not receive the event stored after its outage"
    );
    realm.stays_idle("the Realm Shard kept reporting after the World Shard accepted");
    let mut events = delivered();
    events.dedup();
    assert_eq!(
        (delivered().len(), events.len()),
        (6, 6),
        "each Group event should arrive exactly once"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_large_change_set_arrives_in_reports_of_at_most_256_keys() {
    let realm = Realm::start("peer-report-chunks");
    let before = realm.received().len();
    realm.report_profiles(1000, 600, "Many");
    assert!(
        poll_until(Duration::from_secs(60), || realm
            .shard
            .query_database_rows(
                &realm.world,
                "SELECT guid FROM game_character_profile WHERE name = 'Many'"
            )
            .len()
            == 600),
        "the World Shard did not receive every profile"
    );
    assert_eq!(
        realm.received()[before..],
        [256, 256, 88],
        "the change set was not split by key count"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_a_world_shard_drops_its_keys_and_due_report() {
    let realm = Realm::start("peer-report-removed");
    realm.outage(true);
    realm.report_profiles(920, 3, "Removed");
    assert!(
        poll_until(Duration::from_secs(20), || realm.attempts() >= 1),
        "the undelivered report was not scheduled again"
    );
    let world = database_identity(&realm.shard, &realm.world);
    realm
        .shard
        .assert_call_database(&realm.realm, "operator_remove_peer_shard", &[&world]);
    assert!(
        poll_until(Duration::from_secs(20), || realm.idle()),
        "the removed World Shard kept its keys or due report"
    );
    realm.stays_idle("a report to the removed World Shard was scheduled again");
}
