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
        let realm = Self {
            shard,
            realm,
            world,
        };
        for database in [&realm.realm, &realm.world] {
            realm
                .shard
                .assert_call_database(database, "claim_operator", &[]);
        }
        realm.list(&realm.world);
        realm.shard.assert_call_database(
            &realm.realm,
            "operator_set_shard_role",
            &[&format!(
                r#"{{"some":{{"realm":{}}}}}"#,
                realm.id(&realm.world)
            )],
        );
        realm.join(&realm.world);
        assert!(
            poll_until(Duration::from_secs(30), || realm.idle()),
            "the Realm Shard did not settle its first reports"
        );
        realm
    }

    // Lists the Realm Shard on `world`, which the Realm Shard lists, and gives `world` its World role.
    fn join(&self, world: &str) {
        self.shard.assert_call_database(
            world,
            "operator_add_peer_shard",
            &[&self.id(&self.realm), r#""realm""#],
        );
        self.shard.assert_call_database(
            world,
            "operator_set_shard_role",
            &[&format!(
                r#"{{"some":{{"world":{}}}}}"#,
                self.id(&self.realm)
            )],
        );
    }

    fn list(&self, world: &str) {
        self.shard.assert_call_database(
            &self.realm,
            "operator_add_peer_shard",
            &[&self.id(world), r#""world""#],
        );
    }

    // A second World Shard, which owns map 1.
    fn add_world(&mut self) -> String {
        let world = format!("{}-second", self.realm);
        self.shard
            .publish_named_module_bytes(&world, module_bytes());
        self.shard
            .assert_call_database(&world, "claim_operator", &[]);
        self.list(&world);
        self.join(&world);
        self.shard.assert_call_database(
            &self.realm,
            "operator_set_map_owner",
            &["1", &self.id(&world)],
        );
        world
    }

    fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    fn rows(&self, database: &str, query: &str) -> Vec<support::Row> {
        self.shard.query_database_rows(database, query)
    }

    fn value(&self, database: &str, query: &str, column: &str) -> Option<String> {
        self.rows(database, query)
            .first()
            .map(|row| row[column].trim_matches('"').to_owned())
    }

    fn count(&self, database: &str, table: &str) -> usize {
        self.rows(database, &format!("SELECT * FROM {table}")).len()
    }

    // No report due, in flight or waiting; a skipped key may stay.
    fn idle(&self) -> bool {
        self.count(&self.realm, "game_peer_report_due") == 0
            && self.count(&self.realm, "game_peer_report") == 0
            && self
                .rows(
                    &self.realm,
                    "SELECT id FROM game_peer_report_key WHERE failures < 3",
                )
                .is_empty()
    }

    fn refused(&self) -> bool {
        self.rows(&self.realm, "SELECT attempt FROM game_peer_report_due")
            .iter()
            .any(|row| row["attempt"] != "0")
    }

    fn outage(&self, world: &str, outage: bool) {
        self.shard.assert_call_database(
            world,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn call(&self, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(&self.realm, reducer, args);
    }

    fn report_profiles(&self, first: u64, count: u32, name: &str) {
        self.call(
            "debug_report_profiles",
            &[&first.to_string(), &count.to_string(), &format!("{name:?}")],
        );
    }

    fn world_name(&self, guid: u64) -> Option<String> {
        self.value(
            &self.world,
            &format!("SELECT name FROM game_character_profile WHERE guid = {guid}"),
            "name",
        )
    }

    // The profile count of each report `world` applied, oldest first.
    fn received(&self, world: &str) -> Vec<usize> {
        let mut rows = self.rows(
            world,
            "SELECT id, profiles FROM game_debug_peer_report_received",
        );
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        rows.iter()
            .map(|row| row["profiles"].parse().unwrap())
            .collect()
    }

    // The Group events of every report `world` applied, in ascending order.
    fn delivered_events(&self, world: &str) -> Vec<u64> {
        let mut events: Vec<u64> = self
            .rows(world, "SELECT event FROM game_debug_peer_report_event")
            .iter()
            .map(|row| row["event"].parse().unwrap())
            .collect();
        events.sort_unstable();
        events
    }

    fn settles(&self, failure: &str) {
        assert!(
            poll_until(Duration::from_secs(60), || self.idle()),
            "{failure}"
        );
    }

    fn stays_idle(&self, failure: &str) {
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(250));
            assert!(self.idle(), "{failure}");
        }
    }

    fn eventually(&self, seconds: u64, failure: &str, condition: impl FnMut() -> bool) {
        assert!(
            poll_until(Duration::from_secs(seconds), condition),
            "{failure}"
        );
    }
}

fn exactly_once(events: Vec<u64>, count: usize) -> bool {
    let mut unique = events.clone();
    unique.dedup();
    events.len() == count && unique.len() == count
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refusing_world_shard_holds_one_due_row_and_receives_only_the_latest_value() {
    let realm = Realm::start("peer-report-refused");
    realm.outage(&realm.world, true);
    realm.report_profiles(900, 1, "Alpha");
    realm.eventually(20, "the undelivered report was not scheduled again", || {
        realm.refused()
    });
    realm.report_profiles(900, 1, "Beta");
    realm.report_profiles(900, 1, "Gamma");
    assert_eq!(realm.count(&realm.realm, "game_peer_report_due"), 1);
    assert_eq!(
        realm.count(&realm.realm, "game_peer_report_key"),
        1,
        "three changes of one profile should hold one key"
    );

    let before = realm.received(&realm.world).len();
    realm.outage(&realm.world, false);
    realm.eventually(
        45,
        "the World Shard never received the latest profile",
        || realm.world_name(900).as_deref() == Some("Gamma"),
    );
    realm.stays_idle("the Realm Shard kept reporting after the World Shard accepted");
    assert_eq!(
        realm.received(&realm.world)[before..],
        [1],
        "the World Shard should apply one report carrying the latest profile"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_key_changed_while_its_report_is_in_flight_survives_that_report() {
    let realm = Realm::start("peer-report-in-flight");
    realm.call(
        "debug_change_profile_in_flight",
        &[&realm.id(&realm.world), "910", r#""Before""#, r#""After""#],
    );
    realm.eventually(
        30,
        "the change made while a report was in flight never reached the World Shard",
        || realm.world_name(910).as_deref() == Some("After"),
    );
    realm.settles("the Realm Shard did not settle its reports");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_event_reaches_a_refusing_world_shard_exactly_once() {
    let realm = Realm::start("peer-report-events");
    let store = |count: u32| realm.call("debug_store_group_events", &[&count.to_string()]);
    let delivered = || realm.delivered_events(&realm.world);

    realm.outage(&realm.world, true);
    store(3);
    realm.eventually(20, "the undelivered report was not sent again", || {
        realm.refused()
    });
    store(2);
    realm.outage(&realm.world, false);
    realm.eventually(
        45,
        "the World Shard did not receive the events stored during its outage",
        || delivered().len() >= 5,
    );
    store(1);
    realm.eventually(
        20,
        "the World Shard did not receive the event stored after its outage",
        || delivered().len() >= 6,
    );
    realm.stays_idle("the Realm Shard kept reporting after the World Shard accepted");
    assert!(
        exactly_once(delivered(), 6),
        "each Group event should arrive exactly once: {:?}",
        delivered()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_shards_at_different_accepted_events_each_receive_every_group_event_once() {
    let mut realm = Realm::start("peer-report-two-worlds");
    let second = realm.add_world();
    realm.settles("the second World Shard's first reports did not settle");
    let store = |count: u32| realm.call("debug_store_group_events", &[&count.to_string()]);

    realm.outage(&second, true);
    store(3);
    realm.eventually(
        20,
        "the first World Shard did not receive its events",
        || realm.delivered_events(&realm.world).len() >= 3,
    );
    realm.eventually(
        20,
        "the second World Shard's report was not refused",
        || realm.refused(),
    );
    store(2);
    realm.eventually(
        20,
        "the first World Shard did not receive later events",
        || realm.delivered_events(&realm.world).len() >= 5,
    );
    realm.outage(&second, false);
    realm.eventually(45, "the second World Shard did not catch up", || {
        realm.delivered_events(&second).len() >= 5
    });
    realm.stays_idle("the Realm Shard kept reporting after both World Shards accepted");
    for world in [&realm.world, &second] {
        let events = realm.delivered_events(world);
        assert!(
            exactly_once(events.clone(), 5),
            "{world} should receive each Group event once: {events:?}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_large_change_set_arrives_in_reports_of_at_most_256_keys() {
    let realm = Realm::start("peer-report-chunks");
    let before = realm.received(&realm.world).len();
    realm.report_profiles(1000, 600, "Many");
    realm.eventually(60, "the World Shard did not receive every profile", || {
        realm
            .rows(
                &realm.world,
                "SELECT guid FROM game_character_profile WHERE name = 'Many'",
            )
            .len()
            == 600
    });
    assert_eq!(
        realm.received(&realm.world)[before..],
        [256, 256, 88],
        "the change set was not split by key count"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_report_over_one_mebibyte_is_halved_until_it_fits() {
    let realm = Realm::start("peer-report-bytes");
    let before = realm.received(&realm.world).len();
    // 300 profiles of about 5 KB: 256 of them make 1.3 MB, 128 make 650 KB.
    realm.report_profiles(3000, 300, &"N".repeat(5000));
    realm.eventually(60, "the World Shard did not receive every profile", || {
        realm
            .rows(
                &realm.world,
                "SELECT guid FROM game_character_profile WHERE guid >= 3000 AND guid < 3300",
            )
            .len()
            == 300
    });
    assert_eq!(
        realm.received(&realm.world)[before..],
        [128, 172],
        "the oversized report was not halved"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn keys_go_out_oldest_first_whatever_their_kind() {
    let realm = Realm::start("peer-report-order");
    realm.outage(&realm.world, true);
    realm.report_profiles(950, 1, "First");
    realm.call("debug_mark_groups", &["1000000", "300"]);
    realm.eventually(20, "the undelivered report was not scheduled again", || {
        realm.refused()
    });
    let before = realm.received(&realm.world).len();
    realm.outage(&realm.world, false);
    realm.eventually(45, "the World Shard received no report", || {
        realm.received(&realm.world).len() > before
    });
    assert_eq!(
        realm.received(&realm.world)[before],
        1,
        "the profile marked before 300 Group keys should go in the first report"
    );
    realm.settles("the Realm Shard did not settle its reports");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_key_the_world_shard_cannot_apply_is_isolated_and_skipped() {
    let realm = Realm::start("peer-report-poison");
    let poison = |poisoned: bool| {
        realm.shard.assert_call_database(
            &realm.world,
            "debug_poison_peer_report",
            &["777", &poisoned.to_string()],
        );
    };
    let failures = || {
        realm.value(
            &realm.realm,
            "SELECT failures FROM game_peer_report_key WHERE subject = 777",
            "failures",
        )
    };
    poison(true);
    realm.report_profiles(770, 10, "Pois");
    realm.eventually(120, "the poisoned key was not skipped", || {
        failures().as_deref() == Some("3")
    });
    realm.settles("the other keys did not reach the World Shard");
    let names: Vec<_> = (770..780).map(|guid| realm.world_name(guid)).collect();
    assert_eq!(
        names
            .iter()
            .filter(|name| name.as_deref() == Some("Pois"))
            .count(),
        9,
        "every key but the poisoned one should arrive: {names:?}"
    );
    assert_eq!(realm.world_name(777), None);

    poison(false);
    realm.report_profiles(777, 1, "Cured");
    realm.eventually(
        60,
        "the skipped key did not send again after it changed",
        || realm.world_name(777).as_deref() == Some("Cured"),
    );
    realm.eventually(20, "the delivered key stayed", || failures().is_none());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn every_key_kind_and_its_deletion_reach_the_world_shard() {
    let realm = Realm::start("peer-report-kinds");
    let world = realm.id(&realm.world);
    let on_world = |query: &str, column: &str| realm.value(&realm.world, query, column);
    let guild = || on_world("SELECT name FROM game_guild WHERE guild_id = 61", "name");
    let member = || {
        on_world(
            "SELECT guild_id FROM game_guild_member WHERE character_guid = 7101",
            "guild_id",
        )
    };
    let leader = || {
        on_world(
            "SELECT leader_guid FROM game_group WHERE group_id = 6100",
            "leader_guid",
        )
    };
    let grouped = || {
        on_world(
            "SELECT group_id FROM game_group_member WHERE character_guid = 7103",
            "group_id",
        )
    };
    let copy = || {
        on_world(
            "SELECT guid FROM game_party_character WHERE guid = 7102",
            "guid",
        )
    };
    let deleted = || {
        on_world(
            "SELECT deleted FROM game_character_profile WHERE guid = 7104",
            "deleted",
        )
    };
    let invitation = || {
        on_world(
            "SELECT invitation FROM game_package_guild_invitation WHERE guid = 7105",
            "invitation",
        )
    };

    realm.call("debug_report_guild", &["61", r#""Sixguild""#, "7101"]);
    realm.call("debug_report_group", &["6100", "[7102, 7103]"]);
    realm.report_profiles(7104, 1, "Six");
    realm.call("debug_report_package_invitation", &[&world, "7105", "61"]);
    realm.eventually(45, "a key kind did not reach the World Shard", || {
        guild().as_deref() == Some("Sixguild")
            && member().as_deref() == Some("61")
            && leader().as_deref() == Some("7102")
            && grouped().as_deref() == Some("6100")
            && copy().is_some()
            && deleted().as_deref() == Some("false")
            && invitation().is_some_and(|invitation| invitation.contains("guild_id = 61"))
    });

    realm.call("debug_disband_guild", &["61"]);
    realm.call("debug_report_group", &["6100", "[]"]);
    realm.call("debug_report_profile_deleted", &["7102"]);
    realm.call("debug_report_profile_deleted", &["7104"]);
    realm.call("debug_report_package_invitation", &[&world, "7105", "0"]);
    realm.eventually(45, "a deletion did not reach the World Shard", || {
        guild().is_none()
            && member().is_none()
            && leader().is_none()
            && grouped().is_none()
            && copy().is_none()
            && deleted().as_deref() == Some("true")
            && invitation().as_deref() == Some("(none = ())")
    });
    realm.settles("the Realm Shard did not settle its reports");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guilds_from_before_the_shard_role_are_skipped_and_the_rest_applies() {
    let realm = Realm::start("peer-report-local-guilds");
    for (id, name) in [(70u32, "Clash"), (72, "Local72")] {
        let key = name.to_lowercase();
        realm.shard.insert_row_database(
            &realm.world,
            "game_guild",
            &[
                ("guild_id", &id),
                ("name_key", &key),
                ("name", &name),
                ("leader_guid", &1u64),
                ("team", &469u32),
            ],
        );
    }
    let on_world = |query: &str, column: &str| realm.value(&realm.world, query, column);
    let guild = |id: u32| {
        on_world(
            &format!("SELECT name FROM game_guild WHERE guild_id = {id}"),
            "name",
        )
    };
    let member = |guid: u64| {
        on_world(
            &format!("SELECT guild_id FROM game_guild_member WHERE character_guid = {guid}"),
            "guild_id",
        )
    };

    realm.call("debug_report_guild", &["71", r#""Clash""#, "7201"]);
    realm.call("debug_report_guild", &["72", r#""Realm72""#, "7202"]);
    realm.call("debug_report_guild", &["73", r#""Fine""#, "7203"]);
    realm.eventually(45, "the guild without a clash did not arrive", || {
        guild(73).as_deref() == Some("Fine") && member(7203).as_deref() == Some("73")
    });
    realm.settles("a guild clash held back the World Shard's reports");
    assert_eq!(
        guild(70).as_deref(),
        Some("Clash"),
        "the local guild lost its name"
    );
    assert_eq!(
        guild(71),
        None,
        "a guild with a local guild's name was projected"
    );
    assert_eq!(
        guild(72).as_deref(),
        Some("Local72"),
        "a local guild was replaced"
    );
    assert_eq!(
        member(7202),
        None,
        "a membership of a local guild was projected"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_listed_again_receives_the_whole_state() {
    let realm = Realm::start("peer-report-listed-again");
    realm.outage(&realm.world, true);
    realm.report_profiles(920, 3, "Again");
    realm.eventually(20, "the undelivered report was not scheduled again", || {
        realm.refused()
    });
    realm.call("operator_remove_peer_shard", &[&realm.id(&realm.world)]);
    realm.settles("the removed World Shard kept its keys or due report");
    realm.stays_idle("a report to the removed World Shard was scheduled again");

    realm.outage(&realm.world, false);
    realm.list(&realm.world);
    realm.eventually(
        45,
        "the World Shard listed again did not receive the state",
        || (920..923).all(|guid| realm.world_name(guid).as_deref() == Some("Again")),
    );
    realm.settles("the Realm Shard did not settle its reports");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_result_that_arrives_after_its_world_shard_was_listed_again_has_no_effect() {
    let realm = Realm::start("peer-report-late-result");
    realm.call(
        "debug_list_peer_again_in_flight",
        &[&realm.id(&realm.world), "930", r#""Late""#],
    );
    realm.eventually(30, "the World Shard did not receive the profile", || {
        realm.world_name(930).as_deref() == Some("Late")
    });
    realm.settles("the late result left the lane unsettled");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn snapshots_queued_before_reports_do_not_undo_a_report() {
    let realm = Realm::start("peer-report-old-snapshots");
    let grouped = || {
        realm.value(
            &realm.world,
            "SELECT group_id FROM game_group_member WHERE character_guid = 7302",
            "group_id",
        )
    };
    realm.call("debug_report_group", &["6200", "[7301, 7302]"]);
    realm.report_profiles(7302, 1, "Newer");
    realm.eventually(45, "the World Shard did not receive the report", || {
        grouped().as_deref() == Some("6200") && realm.world_name(7302).as_deref() == Some("Newer")
    });

    realm.call(
        "debug_queue_snapshots_before_reports",
        &[&realm.id(&realm.world), "7302", r#""Older""#, "1"],
    );
    realm.eventually(
        30,
        "the snapshots from before reports were not delivered",
        || {
            realm.count(&realm.realm, "game_character_profiles") == 0
                && realm.count(&realm.realm, "game_world_party_update") == 0
        },
    );
    assert_eq!(realm.world_name(7302).as_deref(), Some("Newer"));
    assert_eq!(
        grouped().as_deref(),
        Some("6200"),
        "an older snapshot removed a newer Group membership"
    );
}
