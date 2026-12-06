mod support;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use support::{database_identity, module_bytes, poll_until, Standalone};

// The fixture Character who enters; it plays on the first World Shard.
const DELVER: u64 = 9_600;
const DEADMINES: u32 = 36;
const SHADOWFANG_KEEP: u32 = 33;

struct Realm {
    shard: Standalone,
    realm: String,
    // The default World Shard, where the Character plays.
    first: String,
    // The World Shard that hosts the Deadmines.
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
        for (world, other) in [(&realm.first, &realm.second), (&realm.second, &realm.first)] {
            realm.call(
                world,
                "operator_add_peer_shard",
                &[&realm.id(&realm.realm), r#""realm""#],
            );
            realm.call(
                world,
                "operator_add_peer_shard",
                &[&realm.id(other), r#""world""#],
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
        for database in [&realm.realm, &realm.first, &realm.second] {
            realm.call(
                database,
                "operator_set_map_owner",
                &[&DEADMINES.to_string(), &realm.id(&realm.second)],
            );
        }
        realm.call(
            &realm.realm,
            "debug_seat_on_world",
            &[&DELVER.to_string(), "1", &realm.id(&realm.first)],
        );
        realm
    }

    fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    fn call(&self, database: &str, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(database, reducer, args);
    }

    fn outage(&self, database: &str) {
        self.call(database, "debug_set_peer_call_outage", &["true"]);
    }

    fn enter(&self, before_calls: bool) {
        self.enter_as(1, before_calls, 60, false);
    }

    // Starts entry `id`, which expires after `lifetime` seconds, as a Package Character's when
    // `package`.
    fn enter_as(&self, id: u64, before_calls: bool, lifetime: u32, package: bool) {
        self.call(
            &self.first,
            "debug_queue_instance_entry",
            &[
                &id.to_string(),
                &DELVER.to_string(),
                &DEADMINES.to_string(),
                &before_calls.to_string(),
                &lifetime.to_string(),
                &package.to_string(),
            ],
        );
    }

    fn leases(&self) -> usize {
        self.shard
            .query_database_rows(
                &self.second,
                &format!("SELECT id FROM game_instance_entry_lease WHERE guid = {DELVER}"),
            )
            .len()
    }

    // A refused entry leaves no lease on the Instance host and no Instance call on the Realm Shard.
    fn nothing_held(&self) {
        assert_eq!(
            self.leases(),
            0,
            "the Instance host holds a lease for a refused entry"
        );
        // The Realm Shard's Answer goes when its result returns, after the first Shard settled.
        assert!(
            poll_until(Duration::from_secs(10), || self.in_flight(&self.realm) == 0),
            "an Instance call is left on the Realm Shard"
        );
    }

    fn settled(&self) -> Vec<String> {
        let mut outcomes: Vec<String> = self
            .shard
            .query_database_rows(
                &self.first,
                &format!("SELECT outcome FROM game_debug_instance_settled WHERE actor = {DELVER}"),
            )
            .into_iter()
            .map(|row| row["outcome"].trim_matches('"').to_owned())
            .collect();
        outcomes.sort();
        outcomes
    }

    // The first World Shard settles these outcomes well before the 60 s admission deadline.
    fn settles(&self, expected: &[&str]) {
        assert!(
            poll_until(Duration::from_secs(10), || self.settled().len()
                >= expected.len()),
            "the Instance call did not settle before its deadline: {:?}",
            self.settled()
        );
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(
            self.settled(),
            expected,
            "the Instance call settled otherwise"
        );
    }

    fn in_flight(&self, database: &str) -> usize {
        self.shard
            .query_database_rows(database, "SELECT id FROM game_peer_call WHERE kind = 11")
            .len()
    }
}

fn expires() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    (now + 60_000_000).to_string()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_entry_is_admitted_by_its_instance_host_without_its_facts_on_the_realm_shard() {
    // The Realm Shard holds no facts and no Group for the Character: an entry reads only its
    // World Session and its Group, so it does not wait for a Character facts report.
    let realm = Realm::start("instance-entry");
    realm.enter(false);
    realm.settles(&["admitted"]);
    assert_eq!(
        realm
            .shard
            .query_database_rows(
                &realm.second,
                &format!("SELECT id FROM game_instance_entry_lease WHERE guid = {DELVER}"),
            )
            .len(),
        1,
        "the Instance host holds no lease for the arrival"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_entry_the_realm_shard_cannot_run_is_refused_at_once() {
    let realm = Realm::start("instance-entry-undelivered");
    realm.outage(&realm.realm);
    realm.enter(false);
    realm.settles(&["refused"]);
    realm.nothing_held();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_entry_its_instance_host_refuses_is_refused_at_once() {
    let realm = Realm::start("instance-entry-host-refuses");
    // The host already holds the Character, so it refuses the admission.
    realm.shard.insert_row_database(
        &realm.second,
        "game_character",
        &[
            ("guid", &DELVER),
            ("account_id", &DELVER),
            ("name", &"Doubled"),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
        ],
    );
    realm.enter(false);
    realm.settles(&["refused"]);
    realm.nothing_held();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_admission_its_instance_host_cannot_run_is_refused_at_once() {
    let realm = Realm::start("instance-entry-host-undelivered");
    realm.outage(&realm.second);
    realm.enter(false);
    realm.settles(&["refused"]);
    realm.nothing_held();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lost_entry_answer_leaves_its_lease_to_expire_and_a_second_entry_is_admitted() {
    let realm = Realm::start("instance-entry-answer-lost");
    // The host admits the entry, but its answer cannot reach the Character's Shard and is not
    // resent: the entry ends at its deadline and the host's lease at the entry's expiry.
    realm.outage(&realm.first);
    realm.enter_as(1, false, 5, false);
    assert!(
        poll_until(Duration::from_secs(10), || realm.leases() == 1),
        "the Instance host did not admit the entry"
    );
    assert!(
        poll_until(Duration::from_secs(15), || realm.settled() == ["expired"]
            && realm.leases() == 0),
        "the entry did not expire with its lease: {:?}",
        realm.settled()
    );
    realm.call(&realm.first, "debug_set_peer_call_outage", &["false"]);
    realm.enter_as(2, false, 60, false);
    realm.settles(&["admitted", "expired"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_entry_the_realm_shard_cannot_run_reaches_its_relocation_refused_at_once() {
    let realm = Realm::start("instance-entry-package");
    realm.outage(&realm.realm);
    realm.enter_as(1, false, 60, true);
    realm.settles(&["package refused"]);
    realm.nothing_held();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn kept_result_reducers_settle_a_failed_admission_and_a_failed_reset_through_kind_11() {
    let realm = Realm::start("instance-kept-results");
    // An admission from before Peer Calls that its host refuses, then a reset from before them
    // that its target refuses as expired: each result reducer answers through kind 11.
    realm.shard.insert_row_database(
        &realm.second,
        "game_character",
        &[
            ("guid", &DELVER),
            ("account_id", &DELVER),
            ("name", &"Doubled"),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
        ],
    );
    let expires = expires();
    realm.call(
        &realm.first,
        "debug_hold_instance_entry",
        &["7", &DELVER.to_string(), &DEADMINES.to_string(), &expires],
    );
    realm.call(
        &realm.realm,
        "debug_admit_before_calls",
        &[
            &realm.id(&realm.first),
            &realm.id(&realm.second),
            "7",
            &DELVER.to_string(),
            &DEADMINES.to_string(),
            &expires,
        ],
    );
    realm.settles(&["refused"]);
    realm.call(
        &realm.realm,
        "debug_expired_reset_before_calls",
        &[
            &DELVER.to_string(),
            &realm.id(&realm.first),
            &realm.id(&realm.second),
            &DEADMINES.to_string(),
        ],
    );
    realm.settles(&["refused", "reset unavailable"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_admission_over_the_message_ceiling_is_refused_and_never_sent() {
    let realm = Realm::start("instance-entry-oversized");
    realm.call(&realm.realm, "debug_set_admission_padding", &["1100000"]);
    realm.enter(false);
    realm.settles(&["refused"]);
    realm.nothing_held();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reset_answers_from_the_shards_it_reaches_and_reports_the_one_it_cannot() {
    let realm = Realm::start("instance-reset-partial");
    realm.outage(&realm.second);
    realm.call(
        &realm.realm,
        "debug_reset_instances",
        &[
            &DELVER.to_string(),
            &realm.id(&realm.first),
            &realm.id(&realm.first),
            &SHADOWFANG_KEEP.to_string(),
            &realm.id(&realm.second),
            &DEADMINES.to_string(),
        ],
    );
    realm.settles(&["reset", "reset unavailable"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_entry_queued_before_peer_calls_is_still_admitted() {
    let realm = Realm::start("instance-entry-before-calls");
    realm.enter(true);
    realm.settles(&["admitted"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_admission_and_a_refusal_queued_before_peer_calls_still_settle_their_entries() {
    for (refuse, outcome) in [(false, "admitted"), (true, "refused")] {
        let realm = Realm::start(&format!("instance-admission-before-calls-{refuse}"));
        let expires = expires();
        realm.call(
            &realm.first,
            "debug_hold_instance_entry",
            &["7", &DELVER.to_string(), &DEADMINES.to_string(), &expires],
        );
        if refuse {
            realm.call(
                &realm.realm,
                "debug_refuse_entry_before_calls",
                &[
                    &realm.id(&realm.first),
                    "7",
                    &DELVER.to_string(),
                    &DEADMINES.to_string(),
                    &expires,
                ],
            );
        } else {
            realm.call(
                &realm.realm,
                "debug_admit_before_calls",
                &[
                    &realm.id(&realm.first),
                    &realm.id(&realm.second),
                    "7",
                    &DELVER.to_string(),
                    &DEADMINES.to_string(),
                    &expires,
                ],
            );
        }
        realm.settles(&[outcome]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reset_and_a_reset_result_queued_before_peer_calls_still_reach_the_actor() {
    for (result, outcome) in [(false, "reset"), (true, "reset unavailable")] {
        let realm = Realm::start(&format!("instance-reset-before-calls-{result}"));
        realm.call(
            &realm.realm,
            "debug_reset_before_calls",
            &[
                &DELVER.to_string(),
                &realm.id(&realm.first),
                &realm.id(&realm.second),
                &DEADMINES.to_string(),
                &result.to_string(),
            ],
        );
        realm.settles(&[outcome]);
    }
}
