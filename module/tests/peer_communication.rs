mod support;

use std::time::Duration;

use support::{database_identity, module_bytes, poll_until, Standalone};

// The fixture Character who asks; it is online on the first World Shard.
const ACTOR: u64 = 9_300;

struct Realm {
    shard: Standalone,
    realm: String,
    // The default World Shard, where the actor plays.
    first: String,
    // A second World Shard, which owns map 1.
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
        // A new Module holds the Characters every Shard starts with; two World Shards holding the
        // same ones would never both report their names.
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
        realm.seat(ACTOR, 1, &realm.first.clone());
        assert!(
            poll_until(Duration::from_secs(30), || realm
                .shard
                .query_database_rows(&realm.realm, "SELECT world FROM game_character_names_ready")
                .len()
                == 2),
            "the World Shards did not both report their names"
        );
        realm
    }

    fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    fn call(&self, database: &str, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(database, reducer, args);
    }

    // Fixture Characters `first..first + count` are online on `world` for the Realm Shard.
    fn seat(&self, first: u64, count: u32, world: &str) {
        self.call(
            &self.realm,
            "debug_seat_on_world",
            &[&first.to_string(), &count.to_string(), &self.id(world)],
        );
    }

    // `world` lists fixture Characters `first..first + count` in its part of every Who.
    fn crowd(&self, world: &str, first: u64, count: u32) {
        self.seat(first, count, world);
        self.call(
            world,
            "debug_set_who_crowd",
            &[&first.to_string(), &count.to_string()],
        );
    }

    fn outage(&self, world: &str) {
        self.call(world, "debug_set_peer_call_outage", &["true"]);
    }

    // Every reply the Realm Shard settled for the actor: outcome, listed, matched and names.
    fn settled(&self) -> Vec<(String, u32, u32, String)> {
        self.shard
            .query_database_rows(
                &self.realm,
                &format!(
                    "SELECT outcome, listed, matched, names FROM game_debug_query_settled WHERE actor = {ACTOR}"
                ),
            )
            .into_iter()
            .map(|row| {
                (
                    row["outcome"].trim_matches('"').to_owned(),
                    row["listed"].parse().unwrap(),
                    row["matched"].parse().unwrap(),
                    row["names"].trim_matches('"').to_owned(),
                )
            })
            .collect()
    }

    // The query settles within `seconds` with this one reply, and leaves no query or tally row.
    fn settles_within(&self, seconds: u64, expected: (&str, u32, u32)) -> String {
        assert!(
            poll_until(Duration::from_secs(seconds), || !self.settled().is_empty()),
            "the query did not settle in time"
        );
        std::thread::sleep(Duration::from_secs(1));
        let settled = self.settled();
        assert_eq!(
            settled.len(),
            1,
            "the query settled more than once: {settled:?}"
        );
        let (outcome, listed, matched, names) = settled[0].clone();
        assert_eq!(
            (outcome.as_str(), listed, matched),
            expected,
            "the query settled with another reply"
        );
        for table in ["game_realm_query", "game_realm_query_tally"] {
            assert!(
                self.shard
                    .query_database_rows(&self.realm, &format!("SELECT * FROM {table}"))
                    .is_empty(),
                "the settled query left a row in {table}"
            );
        }
        names
    }

    // The query settles well before its 15 s deadline.
    fn settles(&self, expected: (&str, u32, u32)) -> String {
        self.settles_within(10, expected)
    }

    // What each World Shard answer listed and counted, as the Realm Shard folded it.
    fn answers(&self) -> Vec<(u32, u32)> {
        let mut answers: Vec<_> = self
            .shard
            .query_database_rows(
                &self.realm,
                "SELECT listed, matched FROM game_debug_query_answer",
            )
            .into_iter()
            .map(|row| {
                (
                    row["listed"].parse().unwrap(),
                    row["matched"].parse().unwrap(),
                )
            })
            .collect();
        answers.sort();
        answers
    }

    fn who(&self) {
        self.call(
            &self.first,
            "debug_submit_who",
            &[&ACTOR.to_string(), "false"],
        );
    }

    fn query_id(&self) -> String {
        assert!(
            poll_until(Duration::from_secs(10), || !self
                .shard
                .query_database_rows(&self.realm, "SELECT id FROM game_realm_query")
                .is_empty()),
            "the Realm Shard opened no query"
        );
        self.shard
            .query_database_rows(&self.realm, "SELECT id FROM game_realm_query")[0]["id"]
            .clone()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_who_lists_the_world_shards_that_answer_when_one_cannot_run_it() {
    let realm = Realm::start("who-partial");
    realm.crowd(&realm.first.clone(), 9_400, 10);
    realm.crowd(&realm.second.clone(), 9_500, 5);
    realm.outage(&realm.second);
    realm.call(
        &realm.first,
        "debug_submit_who",
        &[&ACTOR.to_string(), "false"],
    );
    realm.settles(("who", 10, 10));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_capped_who_counts_nonmatching_sessions_and_lists_both_shards() {
    let realm = Realm::start("who-cap");
    realm.crowd(&realm.first.clone(), 9_400, 60);
    realm.crowd(&realm.second.clone(), 9_500, 60);
    realm.who();
    // The actor is online but is outside both matching crowds.
    let names = realm.settles(("who", 49, 121));
    // Each World Shard answered one reply's worth and counted the rest.
    assert_eq!(realm.answers(), [(49, 60), (49, 60)]);
    let from = |prefix: &str| {
        names
            .split(',')
            .filter(|name| name.starts_with(prefix))
            .count()
    };
    let (first, second) = (from("Crowd94"), from("Crowd95"));
    assert_eq!(first + second, 49);
    assert!(
        first >= 24 && second >= 24,
        "a capped /who listed one Shard over the other: {first} and {second}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_whisper_to_a_name_no_world_shard_reported_asks_none_and_finds_no_such_player() {
    let realm = Realm::start("whisper-nowhere");
    realm.call(
        &realm.first,
        "debug_submit_whisper",
        &[&ACTOR.to_string(), r#""Faraway""#, "0"],
    );
    realm.settles(("not found", 0, 0));
    assert!(realm.answers().is_empty(), "a World Shard was asked");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_whisper_to_an_unknown_name_asks_every_shard_while_one_has_not_reported_its_names() {
    let realm = Realm::start("whisper-unknown");
    realm.call(
        &realm.realm,
        "debug_set_names_ready",
        &[&realm.id(&realm.second), "false"],
    );
    realm.call(
        &realm.first,
        "debug_submit_whisper",
        &[&ACTOR.to_string(), r#""Faraway""#, "0"],
    );
    realm.settles(("not found", 0, 0));
    assert_eq!(realm.answers().len(), 2, "not every World Shard was asked");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_request_queued_before_peer_calls_is_still_answered() {
    let realm = Realm::start("who-request-before-calls");
    realm.crowd(&realm.first.clone(), 9_400, 3);
    realm.call(
        &realm.first,
        "debug_submit_who",
        &[&ACTOR.to_string(), "true"],
    );
    realm.settles(("who", 3, 3));
    // The old request's row goes when its result reaches the first Shard, beside the query.
    assert!(
        poll_until(Duration::from_secs(10), || realm
            .shard
            .query_database_rows(
                &realm.first,
                "SELECT id FROM game_realm_communication_request"
            )
            .is_empty()),
        "the request from before Peer Calls stayed queued"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_query_queued_before_peer_calls_is_still_answered() {
    let realm = Realm::start("who-query-before-calls");
    realm.crowd(&realm.first.clone(), 9_400, 3);
    realm.call(
        &realm.realm,
        "debug_open_who",
        &[&ACTOR.to_string(), &realm.id(&realm.first), "true"],
    );
    realm.settles(("who", 3, 3));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_answer_queued_before_peer_calls_still_settles_its_query() {
    let realm = Realm::start("who-answer-before-calls");
    realm.call(
        &realm.realm,
        "debug_open_who",
        &[&ACTOR.to_string(), &realm.id(&realm.first), "false"],
    );
    let query = realm.query_id();
    realm.call(&realm.first, "debug_answer_before_calls", &[&query]);
    realm.settles(("who", 0, 0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_who_settles_at_its_deadline_from_the_shards_that_answered_and_ignores_a_late_answer() {
    let realm = Realm::start("who-deadline");
    realm.crowd(&realm.first.clone(), 9_400, 4);
    realm.crowd(&realm.second.clone(), 9_500, 3);
    realm.call(&realm.second, "debug_withhold_answers", &["true"]);
    realm.who();
    let query = realm.query_id();
    std::thread::sleep(Duration::from_secs(10));
    assert!(
        realm.settled().is_empty(),
        "the query settled before its deadline"
    );
    realm.settles_within(10, ("who", 4, 4));
    realm.call(&realm.second, "debug_answer_late", &[&query, "50"]);
    // The late answer's call goes once its result is back from the Realm Shard.
    assert!(
        poll_until(Duration::from_secs(20), || realm
            .shard
            .query_database_rows(
                &realm.second,
                "SELECT id FROM game_peer_call WHERE kind = 9"
            )
            .is_empty()),
        "the late answer never reached the Realm Shard"
    );
    assert_eq!(
        realm.settled().len(),
        1,
        "a late answer settled the query again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_whisper_asks_only_its_known_targets_shard_and_is_unavailable_when_that_shard_is_silent() {
    let realm = Realm::start("whisper-routed");
    let target = 9_700;
    realm.seat(target, 1, &realm.second.clone());
    realm.call(
        &realm.realm,
        "debug_name_character",
        &[&target.to_string(), r#""Faraway""#],
    );
    realm.call(&realm.second, "debug_withhold_answers", &["true"]);
    realm.call(
        &realm.first,
        "debug_submit_whisper",
        &[&ACTOR.to_string(), r#""Faraway""#, "0"],
    );
    realm.query_id();
    // Routed: the query waits for the target's Shard alone, and the first Shard is never asked.
    let hex = |database: &str| {
        let id = realm.id(database);
        id[id.find("0x").unwrap() + 2..id.len() - 2].to_lowercase()
    };
    let remaining = realm
        .shard
        .query_database_rows(&realm.realm, "SELECT remaining FROM game_realm_query")[0]
        ["remaining"]
        .to_lowercase();
    assert!(
        remaining.contains(&hex(&realm.second)) && !remaining.contains(&hex(&realm.first)),
        "the whisper did not ask only its target's Shard: {remaining}"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        realm.settled().is_empty(),
        "the routed whisper settled without its Shard"
    );
    assert!(
        realm.answers().is_empty(),
        "the whisper asked another World Shard"
    );
    // The target's Shard never answers, so the whisper is unavailable at its deadline, and no
    // reply goes toward the target.
    realm.settles_within(15, ("unavailable", 0, 0));
    assert_eq!(
        realm
            .shard
            .query_database_rows(&realm.realm, "SELECT id FROM game_realm_delivery")
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_muted_whisper_checks_the_online_targets_realm_rank_and_acceptance() {
    for (name, staff, accepts, outcome) in [
        ("whisper-muted", false, false, "muted"),
        ("whisper-hidden", true, false, "not found"),
        ("whisper-open", true, true, "whisper"),
        ("whisper-command", true, false, "whisper"),
    ] {
        let realm = Realm::start(name);
        let target = if staff {
            realm.call(&realm.realm, "set_gm_level", &[r#""Tester""#, "3"]);
            // Fixture Participants use their Account id as their Character guid.
            realm.shard.query_database_rows(
                &realm.realm,
                "SELECT id FROM game_account WHERE username = 'TEST'",
            )[0]["id"]
                .parse::<u64>()
                .unwrap()
        } else {
            9700
        };
        if accepts {
            realm.call(
                &realm.realm,
                "set_package_config",
                &[r#""chat""#, r#""GM.WhisperingTo""#, r#""1""#, "true"],
            );
        }
        realm.seat(target, 1, &realm.second);
        if name == "whisper-command" {
            realm.call(
                &realm.second,
                "debug_staff_whispers",
                &[&target.to_string(), "true"],
            );
            assert!(poll_until(Duration::from_secs(30), || !realm
                .shard
                .query_database_rows(
                    &realm.realm,
                    &format!("SELECT staff FROM game_staff_accept_whispers WHERE staff = {target}")
                )
                .is_empty()));
        }
        let target_name = format!(r#""Crowd{target}""#);
        realm.call(
            &realm.realm,
            "debug_name_character",
            &[&target.to_string(), &target_name],
        );
        realm.call(&realm.second, "debug_withhold_answers", &["true"]);
        realm.call(
            &realm.first,
            "debug_submit_whisper",
            &[&ACTOR.to_string(), &target_name, "8"],
        );
        let query = realm.query_id();
        realm.call(
            &realm.second,
            "debug_answer_whisper",
            &[&query, &target.to_string()],
        );
        realm.settles((outcome, 0, 0));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_whisper_to_a_known_character_that_is_offline_asks_no_world_shard() {
    let realm = Realm::start("whisper-offline");
    realm.call(
        &realm.realm,
        "debug_name_character",
        &["9701", r#""Sleeper""#],
    );
    realm.call(
        &realm.first,
        "debug_submit_whisper",
        &[&ACTOR.to_string(), r#""Sleeper""#, "10"],
    );
    realm.settles(("not found", 0, 0));
    assert!(
        realm.answers().is_empty(),
        "an offline target's whisper asked a World Shard"
    );
}
