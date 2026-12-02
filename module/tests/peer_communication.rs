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

    // The reply the Realm Shard settled for the actor: outcome, listed and matched.
    fn settled(&self) -> Option<(String, u32, u32)> {
        self.shard
            .query_database_rows(
                &self.realm,
                &format!(
                    "SELECT outcome, listed, matched FROM game_debug_query_settled WHERE actor = {ACTOR}"
                ),
            )
            .first()
            .map(|row| {
                (
                    row["outcome"].trim_matches('"').to_owned(),
                    row["listed"].parse().unwrap(),
                    row["matched"].parse().unwrap(),
                )
            })
    }

    // The query settles well before its 15 s deadline, with this reply.
    fn settles(&self, expected: (&str, u32, u32)) {
        assert!(
            poll_until(Duration::from_secs(10), || self.settled().is_some()),
            "the query did not settle before its deadline"
        );
        let (outcome, listed, matched) = self.settled().unwrap();
        assert_eq!(
            (outcome.as_str(), listed, matched),
            expected,
            "the query settled with another reply"
        );
    }

    fn query_id(&self) -> String {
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
fn a_who_with_more_matches_than_one_reply_lists_holds_counts_them_all() {
    let realm = Realm::start("who-cap");
    realm.crowd(&realm.first.clone(), 9_400, 60);
    realm.crowd(&realm.second.clone(), 9_500, 60);
    realm.call(
        &realm.first,
        "debug_submit_who",
        &[&ACTOR.to_string(), "false"],
    );
    realm.settles(("who", 49, 120));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_whisper_to_a_character_on_a_shard_that_cannot_run_it_finds_no_such_player() {
    let realm = Realm::start("whisper-unreachable");
    realm.outage(&realm.second);
    realm.call(
        &realm.first,
        "debug_submit_whisper",
        &[&ACTOR.to_string(), r#""Faraway""#],
    );
    realm.settles(("not found", 0, 0));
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
    assert!(realm
        .shard
        .query_database_rows(
            &realm.first,
            "SELECT id FROM game_realm_communication_request"
        )
        .is_empty());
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
