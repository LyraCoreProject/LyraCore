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
        // The World Shard's full profile report marks keys when it lands, after joining returns.
        assert!(
            poll_until(Duration::from_secs(30), || realm
                .count(&realm.realm, "game_character_names_ready")
                == 1
                && realm.idle()),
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

    // No key, report or replay waits.
    fn idle(&self) -> bool {
        [
            "game_peer_report_due",
            "game_peer_report",
            "game_peer_report_key",
            "game_peer_report_replay",
        ]
        .into_iter()
        .all(|table| self.count(&self.realm, table) == 0)
    }

    fn store_events(&self, count: u32, recipient: u64, revision: u64) {
        self.call(
            "debug_store_group_events",
            &[
                &count.to_string(),
                &recipient.to_string(),
                &revision.to_string(),
            ],
        );
    }

    fn held(&self, subject: u64) -> bool {
        self.value(
            &self.realm,
            &format!("SELECT held_until FROM game_peer_report_key WHERE subject = {subject}"),
            "held_until",
        )
        .is_some_and(|until| until != "0")
    }

    fn poison(&self, subject: u64, poisoned: bool) {
        self.shard.assert_call_database(
            &self.world,
            "debug_poison_peer_report",
            &[&subject.to_string(), &poisoned.to_string()],
        );
    }

    fn names(&self, guids: std::ops::Range<u64>, name: &str) -> usize {
        guids
            .filter(|guid| self.world_name(*guid).as_deref() == Some(name))
            .count()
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
        self.reports(world)
            .into_iter()
            .map(|(profiles, _)| profiles)
            .collect()
    }

    // The profile and Group event counts of each report `world` applied, oldest first.
    fn reports(&self, world: &str) -> Vec<(usize, usize)> {
        let mut rows = self.rows(
            world,
            "SELECT id, profiles, events FROM game_debug_peer_report_received",
        );
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        rows.iter()
            .map(|row| {
                (
                    row["profiles"].parse().unwrap(),
                    row["events"].parse().unwrap(),
                )
            })
            .collect()
    }

    // The Group events that passed the World Shard's revision fence, in ascending order.
    fn played_events(&self) -> Vec<u64> {
        let mut events: Vec<u64> = self
            .rows(
                &self.world,
                "SELECT event FROM game_debug_peer_report_played",
            )
            .iter()
            .map(|row| row["event"].parse().unwrap())
            .collect();
        events.sort_unstable();
        events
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
    realm.settles("the Realm Shard did not see its report accepted");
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
    let store = |count: u32| realm.store_events(count, 0, 0);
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
    realm.settles("the Realm Shard did not see its report accepted");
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
    let store = |count: u32| realm.store_events(count, 0, 0);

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
    realm.settles("the Realm Shard did not see its report accepted");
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
fn a_key_the_world_shard_cannot_apply_is_held_and_the_keys_behind_it_arrive() {
    let realm = Realm::start("peer-report-poison");
    realm.poison(777, true);
    realm.report_profiles(770, 10, "Pois");
    realm.eventually(60, "the poisoned key was not held", || realm.held(777));
    realm.eventually(
        30,
        "the keys behind the poisoned one did not arrive",
        || realm.names(770..780, "Pois") == 9,
    );
    assert_eq!(realm.world_name(777), None);

    realm.poison(777, false);
    realm.report_profiles(777, 1, "Cured");
    realm.eventually(60, "the held key was not sent again after its hold", || {
        realm.world_name(777).as_deref() == Some("Cured")
    });
    realm.settles("the delivered key stayed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_key_the_world_shard_cannot_apply_is_held_while_group_events_keep_coming() {
    let realm = Realm::start("peer-report-poison-events");
    realm.poison(787, true);
    realm.report_profiles(780, 10, "Busy");
    let started = std::time::Instant::now();
    while !(realm.held(787) && realm.names(780..790, "Busy") == 9) {
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the poisoned key was not held, or the keys behind it did not arrive, while Group \
             events kept coming"
        );
        realm.store_events(1, 0, 0);
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(realm.world_name(787), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_event_the_world_shard_cannot_apply_is_dropped_and_the_rest_arrive() {
    let realm = Realm::start("peer-report-poison-event");
    realm.poison(4242, true);
    realm.store_events(3, 0, 0);
    realm.store_events(1, 4242, 0);
    realm.store_events(3, 0, 0);
    realm.eventually(90, "the other Group events did not arrive", || {
        realm.delivered_events(&realm.world).len() == 6
    });
    realm.settles("the lane did not settle after dropping the event");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_event_older_than_the_membership_its_world_shard_holds_is_dropped() {
    let realm = Realm::start("peer-report-event-fence");
    realm.call("debug_report_group", &["6300", "[7401, 7402]"]);
    let membership = || {
        realm.value(
            &realm.world,
            "SELECT revision FROM game_party_membership WHERE guid = 7401",
            "revision",
        )
    };
    realm.eventually(45, "the Group did not reach the World Shard", || {
        membership().is_some()
    });
    realm.settles("the Group report did not settle");
    let revision: u64 = membership().unwrap().parse().unwrap();
    realm.store_events(1, 7401, revision - 1);
    realm.store_events(1, 7401, 0);
    realm.eventually(30, "the World Shard did not receive both events", || {
        realm.delivered_events(&realm.world).len() == 2
    });
    let delivered = realm.delivered_events(&realm.world);
    assert_eq!(
        realm.played_events(),
        delivered[1..],
        "only the event newer than the membership should play"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn keys_wait_until_every_pending_group_event_has_gone() {
    let realm = Realm::start("peer-report-events-first");
    let before = realm.reports(&realm.world).len();
    realm.store_events(300, 0, 0);
    realm.report_profiles(960, 1, "AfterEvents");
    realm.eventually(45, "the profile did not arrive", || {
        realm.world_name(960).as_deref() == Some("AfterEvents")
    });
    realm.settles("the Realm Shard did not settle its reports");
    let reports = realm.reports(&realm.world)[before..].to_vec();
    let carrying = reports
        .iter()
        .position(|(profiles, _)| *profiles == 1)
        .expect("a report carried the profile");
    let events: usize = reports[..=carrying].iter().map(|(_, events)| events).sum();
    assert_eq!(
        events, 300,
        "the profile went before every event: {reports:?}"
    );
    assert!(
        reports.iter().all(|(_, events)| *events <= 256),
        "a report carried more than 256 events: {reports:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_change_made_before_a_world_shard_owns_a_map_reaches_it() {
    let mut realm = Realm::start("peer-report-new-map-owner");
    let second = format!("{}-second", realm.realm);
    realm
        .shard
        .publish_named_module_bytes(&second, module_bytes());
    realm
        .shard
        .assert_call_database(&second, "claim_operator", &[]);
    realm.list(&second);
    realm.join(&second);
    realm.report_profiles(970, 1, "Window");
    realm.call("operator_set_map_owner", &["1", &realm.id(&second)]);
    realm.eventually(
        45,
        "the change made before the map owner did not arrive",
        || {
            realm
                .value(
                    &second,
                    "SELECT name FROM game_character_profile WHERE guid = 970",
                    "name",
                )
                .as_deref()
                == Some("Window")
        },
    );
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lane_parked_on_a_held_key_sends_a_new_key_and_a_new_event_at_once() {
    let realm = Realm::start("peer-report-parked");
    realm.poison(777, true);
    realm.report_profiles(777, 1, "Parked");
    realm.eventually(30, "the poisoned key was not held", || realm.held(777));
    realm.report_profiles(778, 1, "Woken");
    realm.eventually(5, "a key marked while the lane was parked waited", || {
        realm.world_name(778).as_deref() == Some("Woken")
    });
    let before = realm.delivered_events(&realm.world).len();
    realm.store_events(1, 0, 0);
    realm.eventually(
        5,
        "an event stored while the lane was parked waited",
        || realm.delivered_events(&realm.world).len() > before,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_event_the_world_shard_cannot_apply_does_not_hold_back_pending_keys() {
    let realm = Realm::start("peer-report-poison-event-keys");
    realm.poison(4343, true);
    realm.store_events(1, 4343, 0);
    realm.report_profiles(985, 4, "Kept");
    realm.eventually(
        90,
        "the keys behind the poisoned event did not arrive",
        || realm.names(985..989, "Kept") == 4,
    );
    realm.settles("the lane did not settle after dropping the event");
    assert!(
        realm.delivered_events(&realm.world).is_empty(),
        "the poisoned event was delivered"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_report_sent_again_after_its_result_was_lost_plays_each_event_once() {
    let realm = Realm::start("peer-report-seen-events");
    realm.call("debug_send_report_twice", &[&realm.id(&realm.world), "3"]);
    realm.eventually(30, "the World Shard did not apply both copies", || {
        realm.reports(&realm.world).len() >= 2
    });
    realm.settles("the copies did not settle");
    assert!(
        exactly_once(realm.delivered_events(&realm.world), 3),
        "the copy played its events again: {:?}",
        realm.delivered_events(&realm.world)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_world_shard_receives_every_key_across_batches_and_stages() {
    let mut realm = Realm::start("peer-report-replay");
    let second = format!("{}-second", realm.realm);
    realm
        .shard
        .publish_named_module_bytes(&second, module_bytes());
    realm
        .shard
        .assert_call_database(&second, "claim_operator", &[]);
    realm.list(&second);
    realm.join(&second);
    realm.report_profiles(5000, 600, "Replay");
    realm.call("debug_report_guild", &["81", r#""Replayguild""#, "8101"]);
    realm.call("operator_set_map_owner", &["1", &realm.id(&second)]);
    let on_second = |query: &str, column: &str| realm.value(&second, query, column);
    realm.eventually(90, "the new World Shard did not receive every key", || {
        realm
            .rows(
                &second,
                "SELECT guid FROM game_character_profile WHERE name = 'Replay'",
            )
            .len()
            == 600
            && on_second("SELECT name FROM game_guild WHERE guild_id = 81", "name").as_deref()
                == Some("Replayguild")
            && on_second(
                "SELECT guild_id FROM game_guild_member WHERE character_guid = 8101",
                "guild_id",
            )
            .as_deref()
                == Some("81")
    });
    realm.settles("the replay did not settle");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_that_only_hosts_instances_receives_the_state() {
    let mut realm = Realm::start("peer-report-instance-host");
    realm.call("operator_set_map_owner", &["36", &realm.id(&realm.world)]);
    let second = format!("{}-second", realm.realm);
    realm
        .shard
        .publish_named_module_bytes(&second, module_bytes());
    realm
        .shard
        .assert_call_database(&second, "claim_operator", &[]);
    realm.list(&second);
    realm.join(&second);
    realm.report_profiles(976, 1, "Host");
    realm.call(
        "operator_set_instance_host",
        &["36", &realm.id(&second), "true"],
    );
    realm.eventually(45, "the Instance host did not receive the change", || {
        realm
            .value(
                &second,
                "SELECT name FROM game_character_profile WHERE guid = 976",
                "name",
            )
            .as_deref()
            == Some("Host")
    });
}

impl Realm {
    fn report_facts(&self, world: &str, first: u64, count: u32, name: &str, level: u8) {
        self.report_online_facts(world, first, count, name, level, 0);
    }

    // Facts of Characters online on World Session `connection`, or offline when it is 0.
    fn report_online_facts(
        &self,
        world: &str,
        first: u64,
        count: u32,
        name: &str,
        level: u8,
        connection: u128,
    ) {
        self.shard.assert_call_database(
            world,
            "debug_report_character_facts",
            &[
                &first.to_string(),
                &count.to_string(),
                &format!("{name:?}"),
                &level.to_string(),
                &connection.to_string(),
            ],
        );
    }

    fn hold_in_directory(&self, first: u64, count: u32, world: &str) {
        self.call(
            "debug_set_directory_entries",
            &[&first.to_string(), &count.to_string(), &self.id(world)],
        );
    }

    // The name and World Shard of the Realm Shard's Group copy of Character `guid`.
    fn realm_copy(&self, guid: u64) -> Option<(String, String)> {
        self.rows(
            &self.realm,
            &format!("SELECT name, world FROM game_party_character WHERE guid = {guid}"),
        )
        .first()
        .map(|row| {
            (
                row["name"].trim_matches('"').to_owned(),
                row["world"].clone(),
            )
        })
    }

    // The facts count of each report the Realm Shard applied, oldest first.
    fn facts_received(&self) -> Vec<usize> {
        let mut rows = self.rows(
            &self.realm,
            "SELECT id, facts FROM game_debug_peer_report_received",
        );
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        rows.iter()
            .map(|row| row["facts"].parse().unwrap())
            .collect()
    }

    // No fact, key or report of `world` waits.
    fn world_idle(&self, world: &str) -> bool {
        [
            "game_peer_report_due",
            "game_peer_report",
            "game_peer_report_key",
            "game_character_fact_report",
            "game_character_guild_fact_report",
        ]
        .into_iter()
        .all(|table| self.count(world, table) == 0)
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_holds_one_fact_row_per_character_while_its_realm_shard_refuses() {
    let realm = Realm::start("fact-report-refused");
    realm.hold_in_directory(8001, 1, &realm.world);
    realm.outage(&realm.realm, true);
    realm.report_facts(&realm.world, 8001, 1, "First", 10);
    realm.eventually(20, "the undelivered facts were not scheduled again", || {
        realm
            .rows(&realm.world, "SELECT attempt FROM game_peer_report_due")
            .iter()
            .any(|row| row["attempt"] != "0")
    });
    realm.report_facts(&realm.world, 8001, 1, "Second", 11);
    realm.report_facts(&realm.world, 8001, 1, "Third", 12);
    assert_eq!(realm.count(&realm.world, "game_character_fact_report"), 1);
    assert_eq!(
        realm.count(&realm.world, "game_character_guild_fact_report"),
        1
    );
    assert_eq!(
        realm.count(&realm.world, "game_peer_report_key"),
        2,
        "three changes of one Character should hold one presence key and one guild key"
    );

    let before = realm.facts_received().len();
    realm.outage(&realm.realm, false);
    // After a refusal the keys go one per report, so the guild facts can land after the Group's.
    realm.eventually(
        45,
        "the Realm Shard did not receive the latest presence and guild facts",
        || {
            realm
                .realm_copy(8001)
                .is_some_and(|(name, _)| name == "Third")
                && realm
                    .value(
                        &realm.realm,
                        "SELECT level FROM game_guild_character WHERE guid = 8001",
                        "level",
                    )
                    .as_deref()
                    == Some("12")
        },
    );
    realm.eventually(20, "the World Shard kept its facts", || {
        realm.world_idle(&realm.world)
    });
    let received: Vec<_> = realm.facts_received()[before..]
        .iter()
        .copied()
        .filter(|facts| *facts > 0)
        .collect();
    assert_eq!(
        received.iter().sum::<usize>(),
        2,
        "the latest presence and guild facts should arrive once: {received:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn facts_from_a_world_shard_that_no_longer_holds_the_character_change_nothing() {
    let mut realm = Realm::start("fact-report-departure");
    let second = realm.add_world();
    realm.settles("the second World Shard's first reports did not settle");

    // The departure reaches the Realm Shard after the Character arrived on the second World Shard.
    realm.hold_in_directory(8002, 1, &second);
    realm.report_facts(&second, 8002, 1, "Arrived", 0);
    realm.eventually(30, "the arrival's facts did not arrive", || {
        realm
            .realm_copy(8002)
            .is_some_and(|(name, _)| name == "Arrived")
    });
    realm.report_facts(&realm.world, 8002, 1, "Departed", 0);
    realm.eventually(30, "the stale departure held back its World Shard", || {
        realm.world_idle(&realm.world)
    });
    assert_eq!(
        realm.realm_copy(8002).map(|(name, _)| name).as_deref(),
        Some("Arrived"),
        "a departure from the World Shard the Character left undid its arrival"
    );

    // The departure reaches the Realm Shard first; the arrival's newer revision replaces it.
    realm.hold_in_directory(8003, 1, &realm.world);
    realm.report_facts(&realm.world, 8003, 1, "Departed", 0);
    realm.eventually(30, "the departure did not arrive", || {
        realm
            .realm_copy(8003)
            .is_some_and(|(name, _)| name == "Departed")
    });
    realm.hold_in_directory(8003, 1, &second);
    realm.report_facts(&second, 8003, 1, "Arrived", 0);
    realm.eventually(30, "the arrival did not replace the departure", || {
        realm
            .realm_copy(8003)
            .is_some_and(|(name, _)| name == "Arrived")
    });
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn many_characters_facts_arrive_in_reports_of_at_most_256() {
    let realm = Realm::start("fact-report-chunks");
    realm.hold_in_directory(9000, 600, &realm.world);
    let before = realm.facts_received().len();
    realm.report_facts(&realm.world, 9000, 600, "Many", 0);
    realm.eventually(
        60,
        "the Realm Shard did not receive every Character's facts",
        || {
            realm
                .rows(
                    &realm.realm,
                    "SELECT guid FROM game_party_character WHERE name = 'Many'",
                )
                .len()
                == 600
        },
    );
    let received: Vec<_> = realm.facts_received()[before..]
        .iter()
        .copied()
        .filter(|facts| *facts > 0)
        .collect();
    assert_eq!(
        received,
        [256, 256, 88],
        "the facts were not split by key count"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn facts_the_realm_shard_cannot_apply_are_held_and_the_rest_arrive() {
    let realm = Realm::start("fact-report-poison");
    realm.hold_in_directory(8070, 10, &realm.world);
    realm
        .shard
        .assert_call_database(&realm.realm, "debug_poison_peer_report", &["8077", "true"]);
    realm.report_facts(&realm.world, 8070, 10, "Pois", 0);
    realm.eventually(60, "the other Characters' facts did not arrive", || {
        realm
            .rows(
                &realm.realm,
                "SELECT guid FROM game_party_character WHERE name = 'Pois'",
            )
            .len()
            == 9
    });
    realm.eventually(30, "the poisoned facts were not held", || {
        realm
            .value(
                &realm.world,
                "SELECT held_until FROM game_peer_report_key WHERE subject = 8077",
                "held_until",
            )
            .is_some_and(|until| until != "0")
    });
    assert_eq!(realm.realm_copy(8077), None);

    realm
        .shard
        .assert_call_database(&realm.realm, "debug_poison_peer_report", &["8077", "false"]);
    realm.eventually(
        60,
        "the held Character's facts did not land after the fault cleared",
        || realm.realm_copy(8077).is_some(),
    );
    realm.eventually(20, "the World Shard kept the recovered facts", || {
        realm.world_idle(&realm.world)
    });
}

fn guild_row(realm: &Realm, guid: u64) -> Option<String> {
    realm.value(
        &realm.realm,
        &format!("SELECT facts FROM game_guild_character WHERE guid = {guid}"),
        "facts",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn online_facts_need_the_current_world_session_and_a_departure_signs_nobody_off() {
    let realm = Realm::start("fact-report-online");
    realm.hold_in_directory(8300, 1, &realm.world);
    realm.call("debug_set_away", &["8300", "77", &realm.id(&realm.world)]);
    realm.report_online_facts(&realm.world, 8300, 1, "Online", 5, 77);
    realm.eventually(30, "the online facts did not land", || {
        realm
            .realm_copy(8300)
            .is_some_and(|(name, _)| name == "Online")
            && guild_row(&realm, 8300).is_some_and(|facts| facts.contains("online = true"))
    });
    realm.report_online_facts(&realm.world, 8300, 1, "Replaced", 6, 78);
    realm.eventually(
        30,
        "the World Shard kept facts of an old World Session",
        || realm.world_idle(&realm.world),
    );
    assert_eq!(
        realm.realm_copy(8300).map(|(name, _)| name).as_deref(),
        Some("Online"),
        "facts of a World Session that is not current were applied"
    );

    // A departure reports presence alone, which is no guild sign-off.
    realm.report_facts(&realm.world, 8300, 1, "Departed", 0);
    realm.eventually(30, "the departure did not land", || {
        realm
            .realm_copy(8300)
            .is_some_and(|(name, _)| name == "Departed")
    });
    assert!(
        guild_row(&realm, 8300).is_some_and(|facts| facts.contains("online = true")),
        "a departure signed the Character off its guild"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn package_facts_go_under_their_authority_and_an_older_authority_is_skipped() {
    let realm = Realm::start("fact-report-package");
    realm.call("debug_set_package_account", &["1"]);
    realm.hold_in_directory(8400, 1, &realm.world);
    let report = |name: &str, authority: u64| {
        realm.shard.assert_call_database(
            &realm.world,
            "debug_report_package_facts",
            &["8400", &format!("{name:?}"), &authority.to_string()],
        );
    };
    report("Bot", 2);
    realm.eventually(30, "the Package Character's facts did not land", || {
        realm
            .realm_copy(8400)
            .is_some_and(|(name, _)| name == "Bot")
    });
    report("Stale", 1);
    realm.eventually(
        30,
        "facts under an older authority held back the World Shard",
        || realm.world_idle(&realm.world),
    );
    assert_eq!(
        realm.realm_copy(8400).map(|(name, _)| name).as_deref(),
        Some("Bot"),
        "facts under an older Package authority were applied"
    );
    report("Newer", 3);
    realm.eventually(30, "facts under a newer authority did not land", || {
        realm
            .realm_copy(8400)
            .is_some_and(|(name, _)| name == "Newer")
    });
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn package_guild_facts_republish_the_guild_only_when_presence_changes() {
    let realm = Realm::start("fact-report-package-guild");
    realm.call("debug_set_package_account", &["1"]);
    realm.hold_in_directory(8401, 1, &realm.world);
    realm.call("debug_report_guild", &["91", r#""Botguild""#, "8401"]);
    let report = |level: u8| {
        realm.shard.assert_call_database(
            &realm.world,
            "debug_report_package_guild_facts",
            &["8401", &level.to_string(), "1"],
        );
    };
    let projection = || {
        realm.value(
            &realm.realm,
            "SELECT revision FROM game_guild_projection WHERE guild_id = 91",
            "revision",
        )
    };
    report(10);
    realm.eventually(
        30,
        "the Package Character's guild facts did not land",
        || guild_row(&realm, 8401).is_some() && realm.world_idle(&realm.world),
    );
    realm.settles("the first guild facts did not settle");
    let published = projection();
    for level in [11, 12] {
        report(level);
        realm.eventually(30, "the guild facts did not land", || {
            guild_row(&realm, 8401).is_some_and(|facts| facts.contains(&format!("level = {level}")))
        });
    }
    realm.stays_idle("guild facts that changed no presence marked keys for the World Shards");
    assert_eq!(
        projection(),
        published,
        "guild facts that changed no presence republished the guild"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn presence_from_before_reports_does_not_undo_newer_facts() {
    let realm = Realm::start("fact-report-old-presence");
    realm.hold_in_directory(8500, 1, &realm.world);
    realm.report_facts(&realm.world, 8500, 1, "Newer", 0);
    realm.eventually(30, "the facts did not land", || {
        realm
            .realm_copy(8500)
            .is_some_and(|(name, _)| name == "Newer")
    });
    realm.shard.assert_call_database(
        &realm.world,
        "debug_queue_presence_before_reports",
        &[&realm.id(&realm.realm), "8500", r#""Older""#, "1"],
    );
    realm.eventually(
        30,
        "the presence from before reports was not delivered",
        || realm.count(&realm.world, "game_party_presence") == 0,
    );
    assert_eq!(
        realm.realm_copy(8500).map(|(name, _)| name).as_deref(),
        Some("Newer"),
        "an older presence undid newer facts"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn keys_marked_again_during_their_flight_go_behind_the_keys_that_waited() {
    let realm = Realm::start("peer-report-remarked");
    realm.outage(&realm.world, true);
    realm.call(
        "debug_change_profiles_in_flight",
        &[
            &realm.id(&realm.world),
            "1000",
            "300",
            r#""Before""#,
            r#""After""#,
        ],
    );
    let ids = |subjects: std::ops::Range<u64>| -> Vec<u64> {
        realm
            .rows(
                &realm.realm,
                &format!(
                    "SELECT id FROM game_peer_report_key WHERE subject >= {} AND subject < {}",
                    subjects.start, subjects.end
                ),
            )
            .iter()
            .map(|row| row["id"].parse().unwrap())
            .collect()
    };
    let (waited, remarked) = (ids(1256..1300), ids(1000..1256));
    assert_eq!((waited.len(), remarked.len()), (44, 256));
    assert!(
        waited.iter().max() < remarked.iter().min(),
        "keys marked again during their flight kept their place ahead of the keys that waited"
    );
    realm.outage(&realm.world, false);
    realm.eventually(60, "the profiles did not arrive", || {
        realm.names(1000..1300, "After") == 300
    });
}

fn realm_deleted(realm: &Realm, guid: u64) -> Option<String> {
    realm.value(
        &realm.realm,
        &format!("SELECT deleted FROM game_character_profile WHERE guid = {guid}"),
        "deleted",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shards_profile_changes_and_name_report_reach_the_realm_shard_as_peer_calls() {
    let realm = Realm::start("profile-call");
    realm.eventually(30, "the World Shard's name report did not complete", || {
        realm.count(&realm.realm, "game_character_names_ready") == 1
    });
    realm
        .shard
        .assert_call_database(&realm.world, "debug_report_character_deleted", &["8200"]);
    realm.eventually(
        30,
        "the deletion tombstone did not reach the Realm Shard",
        || realm_deleted(&realm, 8200).as_deref() == Some("true"),
    );
    realm.eventually(
        20,
        "the World Shard kept a deletion the Realm Shard accepted",
        || realm.count(&realm.world, "game_unconfirmed_deletion") == 0,
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_profile_change_the_realm_shard_does_not_run_resends_until_it_lands() {
    let realm = Realm::start("profile-call-resend");
    realm.outage(&realm.realm, true);
    realm
        .shard
        .assert_call_database(&realm.world, "debug_report_character_deleted", &["8201"]);
    realm.eventually(
        20,
        "the undelivered profile change was not scheduled to resend",
        || realm.count(&realm.world, "game_peer_call_retry") > 0,
    );
    realm.outage(&realm.realm, false);
    realm.eventually(45, "the resent profile change did not land", || {
        realm_deleted(&realm, 8201).as_deref() == Some("true")
    });
    // Retry, call, retry: a call that moves between the tables during the reads is still seen.
    realm.eventually(20, "the profile change left a call behind", || {
        realm.count(&realm.world, "game_peer_call_retry") == 0
            && realm.count(&realm.world, "game_peer_call") == 0
            && realm.count(&realm.world, "game_peer_call_retry") == 0
    });
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_abandoned_deletion_goes_again_with_the_next_full_profile_report() {
    let realm = Realm::start("profile-call-abandoned");
    realm.outage(&realm.realm, true);
    realm
        .shard
        .assert_call_database(&realm.world, "debug_report_character_deleted", &["8203"]);
    // A retry row can fire and be replaced between reading its id and abandoning it.
    realm.eventually(
        20,
        "the undelivered deletion was not scheduled to resend",
        || {
            realm
                .value(&realm.world, "SELECT id FROM game_peer_call_retry", "id")
                .is_some_and(|retry| {
                    realm
                        .shard
                        .call_database(&realm.world, "operator_abandon_peer_call", &[&retry])
                        .status
                        .success()
                })
        },
    );
    assert_eq!(
        realm.count(&realm.world, "game_unconfirmed_deletion"),
        1,
        "the abandoned deletion was not kept"
    );
    realm.outage(&realm.realm, false);
    realm
        .shard
        .assert_call_database(&realm.world, "operator_report_character_profiles", &[]);
    realm.eventually(
        45,
        "the full report did not carry the abandoned deletion",
        || realm_deleted(&realm, 8203).as_deref() == Some("true"),
    );
    realm.eventually(20, "the World Shard kept the accepted deletion", || {
        realm.count(&realm.world, "game_unconfirmed_deletion") == 0
    });
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_abandons_a_stuck_profile_resend_and_its_deletion_goes_with_the_next_full_report() {
    let realm = Realm::start("profile-retry-abandoned");
    realm.shard.assert_call_database(
        &realm.world,
        "debug_queue_stuck_profiles_retry",
        &[&realm.id(&realm.realm), "8206"],
    );
    let retry = realm
        .value(
            &realm.world,
            "SELECT id FROM game_character_profiles_retry",
            "id",
        )
        .unwrap();
    realm
        .shard
        .assert_call_database(&realm.world, "operator_abandon_profiles_retry", &[&retry]);
    assert_eq!(
        realm.count(&realm.world, "game_character_profiles_retry"),
        0
    );
    assert_eq!(
        realm.count(&realm.world, "game_unconfirmed_deletion"),
        1,
        "the abandoned deletion was not kept"
    );
    realm
        .shard
        .assert_call_database(&realm.world, "operator_report_character_profiles", &[]);
    realm.eventually(
        45,
        "the full report did not carry the abandoned deletion",
        || realm_deleted(&realm, 8206).as_deref() == Some("true"),
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_realm_shard_refuses_to_abandon_a_profile_resend() {
    let realm = Realm::start("profile-retry-realm");
    realm.shard.assert_call_database(
        &realm.realm,
        "debug_queue_stuck_profiles_retry",
        &[&realm.id(&realm.world), "8207"],
    );
    let retry = realm
        .value(
            &realm.realm,
            "SELECT id FROM game_character_profiles_retry",
            "id",
        )
        .unwrap();
    let output =
        realm
            .shard
            .call_database(&realm.realm, "operator_abandon_profiles_retry", &[&retry]);
    assert!(
        !output.status.success(),
        "the Realm Shard abandoned a profile resend"
    );
    assert_eq!(
        realm.count(&realm.realm, "game_character_profiles_retry"),
        1
    );
    assert_eq!(realm.count(&realm.realm, "game_unconfirmed_deletion"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_older_profile_does_not_undo_a_newer_deletion() {
    let realm = Realm::start("profile-call-older");
    realm
        .shard
        .assert_call_database(&realm.world, "debug_report_character_deleted", &["8204"]);
    realm.eventually(30, "the deletion did not land", || {
        realm_deleted(&realm, 8204).as_deref() == Some("true")
    });
    realm.shard.assert_call_database(
        &realm.world,
        "debug_queue_profile_before_calls",
        &[&realm.id(&realm.realm), "8204", r#""Revived""#, "1"],
    );
    // A refusal would keep a retry row for its 1 s wait, so it is read once the row has gone.
    realm.eventually(30, "the older profile was not delivered", || {
        realm.count(&realm.world, "game_character_profiles") == 0
    });
    assert_eq!(
        realm.count(&realm.world, "game_character_profiles_retry"),
        0,
        "the Realm Shard refused the older profile"
    );
    assert_eq!(
        realm_deleted(&realm, 8204).as_deref(),
        Some("true"),
        "an older profile revived a deleted Character"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_report_of_more_than_128_characters_arrives_in_parts() {
    let mut realm = Realm::start("profile-call-parts");
    // A World Shard that joins with 200 Characters and 10 unconfirmed deletions reports them in two
    // parts, and only both parts together make its names ready. The Realm Shard takes profiles only
    // from a World Shard that owns a map.
    let world = format!("{}-many", realm.realm);
    realm
        .shard
        .publish_named_module_bytes(&world, module_bytes());
    realm
        .shard
        .assert_call_database(&world, "claim_operator", &[]);
    // A new Module holds the Characters every Shard starts with, which the first World Shard owns.
    for row in realm.rows(&world, "SELECT guid FROM game_character") {
        realm
            .shard
            .assert_call_database(&world, "debug_delete_character", &[&row["guid"]]);
    }
    let no_identity = format!("0x{}", "00".repeat(32));
    for guid in 8600..8800u64 {
        let letters: String = (guid - 8600)
            .to_string()
            .bytes()
            .map(|digit| char::from(b'a' + digit - b'0'))
            .collect();
        let name = format!("Many{letters}");
        realm.shard.insert_row_database(
            &world,
            "game_character",
            &[
                ("guid", &guid),
                ("account_id", &1u64),
                ("name", &name),
                ("owner_identity", &no_identity),
            ],
        );
    }
    for guid in 8800..8810u64 {
        realm.shard.insert_row_database(
            &world,
            "game_unconfirmed_deletion",
            &[("guid", &guid), ("account_id", &1u64), ("revision", &1u64)],
        );
    }
    realm.list(&world);
    realm.shard.assert_call_database(
        &realm.realm,
        "operator_set_map_owner",
        &["1", &realm.id(&world)],
    );
    realm.join(&world);
    realm.eventually(60, "the two parts did not make the names ready", || {
        realm.count(&realm.realm, "game_character_names_ready") == 2
    });
    let profiles = |deleted: bool, range: std::ops::Range<u64>| {
        realm
            .rows(
                &realm.realm,
                &format!(
                    "SELECT guid FROM game_character_profile WHERE deleted = {deleted} \
                     AND guid >= {} AND guid < {}",
                    range.start, range.end
                ),
            )
            .len()
    };
    assert_eq!(
        profiles(false, 8600..8800),
        200,
        "a Character's profile is missing"
    );
    assert_eq!(profiles(true, 8800..8810), 10, "a deletion is missing");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_profile_change_refused_for_a_while_lands_once_the_refusal_ends() {
    let realm = Realm::start("profile-call-refused");
    realm.call("operator_remove_peer_shard", &[&realm.id(&realm.world)]);
    realm
        .shard
        .assert_call_database(&realm.world, "debug_report_character_deleted", &["8205"]);
    // The call moves between the two tables, and two reads are not one snapshot: a call that was
    // refused between them is in the retry table by the third read.
    let waiting = || {
        realm.count(&realm.world, "game_peer_call_retry") > 0
            || realm.count(&realm.world, "game_peer_call") > 0
            || realm.count(&realm.world, "game_peer_call_retry") > 0
    };
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        assert!(waiting(), "the refused profile change was dropped");
    }
    realm.list(&realm.world);
    realm.eventually(
        45,
        "the profile change did not land after the refusal ended",
        || realm_deleted(&realm, 8205).as_deref() == Some("true"),
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_facts_that_fail_hold_only_their_key_and_the_presence_lands() {
    let realm = Realm::start("fact-report-guild-held");
    realm.hold_in_directory(8090, 1, &realm.world);
    realm.call("debug_poison_guild_facts", &["8090", "true"]);
    realm.report_facts(&realm.world, 8090, 1, "Split", 10);
    realm.eventually(
        60,
        "the presence did not land while the guild facts failed",
        || {
            realm
                .realm_copy(8090)
                .is_some_and(|(name, _)| name == "Split")
        },
    );
    let keys = || {
        realm.rows(
            &realm.world,
            "SELECT kind, held_until FROM game_peer_report_key WHERE subject = 8090",
        )
    };
    realm.eventually(60, "the failing guild facts were not held alone", || {
        let keys = keys();
        keys.len() == 1 && keys[0]["kind"] == "8" && keys[0]["held_until"] != "0"
    });
    assert_eq!(
        guild_row(&realm, 8090),
        None,
        "failing guild facts were applied"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_character_reporting_from_another_world_shard_has_its_invitation_reported_there() {
    let mut realm = Realm::start("fact-report-package-moved");
    let second = realm.add_world();
    realm.settles("the second World Shard's first reports did not settle");
    realm.call("debug_set_package_account", &["1"]);
    let invitation = |world: &str| {
        realm.value(
            world,
            "SELECT revision FROM game_package_guild_invitation WHERE guid = 8410",
            "revision",
        )
    };
    let report = |world: &str, authority: &str| {
        realm.shard.assert_call_database(
            world,
            "debug_report_package_guild_facts",
            &["8410", "10", authority],
        );
    };
    realm.hold_in_directory(8410, 1, &realm.world);
    report(&realm.world, "1");
    realm.eventually(
        30,
        "the first World Shard did not get the invitation",
        || invitation(&realm.world).is_some(),
    );
    realm.hold_in_directory(8410, 1, &second);
    report(&second, "2");
    realm.eventually(
        30,
        "the World Shard the Package Character moved to did not get it",
        || invitation(&second).is_some(),
    );
}
