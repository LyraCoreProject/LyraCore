mod support;

use std::time::{Duration, Instant};

use support::{database_identity, module_bytes, poll_until, Standalone};

const SPEAKER: u64 = 9_950;
const GUILD: u8 = 3;

struct Realm {
    shard: Standalone,
    realm: String,
    worlds: Vec<String>,
}

impl Realm {
    fn start(name: &str, worlds: usize) -> Self {
        let mut shard = Standalone::start_persistent(name);
        shard.publish_module();
        let realm = shard.shard_name().to_owned();
        let worlds: Vec<String> = (0..worlds)
            .map(|index| format!("{realm}-w{index}"))
            .collect();
        for world in &worlds {
            shard.publish_named_module_bytes(world, module_bytes());
        }
        let realm = Self {
            shard,
            realm,
            worlds,
        };
        realm.call(&realm.realm, "claim_operator", &[]);
        for world in &realm.worlds {
            realm.call(world, "claim_operator", &[]);
            for row in realm
                .shard
                .query_database_rows(world, "SELECT guid FROM game_character")
            {
                realm.call(world, "debug_delete_character", &[&row["guid"]]);
            }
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
                realm.id(&realm.worlds[0])
            )],
        );
        for (map, world) in realm.worlds.iter().enumerate().skip(1) {
            realm.call(
                &realm.realm,
                "operator_set_map_owner",
                &[&map.to_string(), &realm.id(world)],
            );
        }
        for world in &realm.worlds {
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
        realm.shard.insert_row_database(
            &realm.worlds[0],
            "game_character",
            &[
                ("guid", &SPEAKER),
                ("account_id", &SPEAKER),
                ("name", &"Speaker"),
                ("race", &1u8),
                ("class", &1u8),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
        realm
    }

    fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    fn call(&self, database: &str, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(database, reducer, args);
    }

    fn counted(&self, database: &str, lane: &str) -> u64 {
        self.shard
            .query_database_rows(
                database,
                &format!("SELECT rows FROM game_debug_outbox_count WHERE lane = '{lane}'"),
            )
            .first()
            .map_or(0, |row| row["rows"].parse().unwrap())
    }

    // Guild `guild` of the speaker and `members` members from `first`, spread evenly over the
    // first `worlds` World Shards, every one online for the Realm Shard and able to hear.
    fn guild(&self, guild: u32, first: u64, members: u32, worlds: usize) {
        self.call(
            &self.realm,
            "debug_report_guild",
            &[
                &guild.to_string(),
                &format!("\"Guild {guild}\""),
                &SPEAKER.to_string(),
            ],
        );
        self.shard.insert_row_database(
            &self.realm,
            "game_guild_rank",
            &[
                ("id", &0u64),
                ("guild_id", &guild),
                ("rank_id", &0u32),
                ("name", &"Member"),
                ("rights", &u32::MAX),
            ],
        );
        self.call(
            &self.realm,
            "debug_seat_guild_members",
            &[
                &guild.to_string(),
                &SPEAKER.to_string(),
                "1",
                &self.id(&self.worlds[0]),
            ],
        );
        let share = members / worlds as u32;
        for (index, world) in self.worlds.iter().take(worlds).enumerate() {
            let count = if index + 1 == worlds {
                members - share * (worlds as u32 - 1)
            } else {
                share
            };
            self.call(
                &self.realm,
                "debug_seat_guild_members",
                &[
                    &guild.to_string(),
                    &(first + share as u64 * index as u64).to_string(),
                    &count.to_string(),
                    &self.id(world),
                ],
            );
        }
    }

    // The speaker says one guild line and the Realm Shard has run it.
    fn speak(&self) {
        let settled = |database: &str| {
            self.shard
                .query_database_rows(
                    database,
                    &format!(
                        "SELECT outcome FROM game_debug_party_settled WHERE actor = {SPEAKER}"
                    ),
                )
                .len()
        };
        let before = settled(&self.worlds[0]);
        self.call(
            &self.worlds[0],
            "debug_party_chat",
            &[
                &SPEAKER.to_string(),
                &GUILD.to_string(),
                "7",
                r#""for the guild""#,
            ],
        );
        assert!(
            poll_until(Duration::from_secs(30), || settled(&self.worlds[0])
                > before),
            "the guild line did not settle"
        );
    }
}

/// Rows and calls the Realm Shard queues for one guild line, by recipients and World Shards.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_line_costs_one_delivery_per_world_shard_that_holds_a_recipient() {
    let realm = Realm::start("broadcast-bench", 4);
    let mut table = Vec::new();
    let mut guild = 50;
    for worlds in [1usize, 2, 4] {
        for members in [10u32, 100, 500] {
            guild += 1;
            let first = 100_000 + u64::from(guild) * 1_000;
            realm.guild(guild, first, members, worlds);
            let (deliveries, broadcasts) = (
                realm.counted(&realm.realm, "delivery"),
                realm.counted(&realm.realm, "broadcast"),
            );
            realm.speak();
            let (deliveries, broadcasts) = (
                realm.counted(&realm.realm, "delivery") - deliveries,
                realm.counted(&realm.realm, "broadcast") - broadcasts,
            );
            table.push(format!(
                "{} recipients over {worlds} World Shard(s): {deliveries} per-recipient rows, {broadcasts} broadcast rows",
                members + 1
            ));
            assert_eq!(deliveries, 0, "a guild line went per recipient");
            assert_eq!(
                broadcasts, worlds as u64,
                "a guild line did not go once per World Shard"
            );
        }
    }
    println!("{}", table.join("\n"));
}

/// Each recipient that is in the world on its World Shard gets the line once; one the Realm
/// Shard places on a World Shard that does not hold it misses it.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_line_reaches_each_world_session_once_and_skips_a_recipient_who_moved() {
    let realm = Realm::start("broadcast-reach", 2);
    realm.guild(70, 200_000, 6, 2);
    // Members 200000..200002 play on the first World Shard and 200003..200005 on the second.
    realm.call(
        &realm.worlds[0],
        "debug_world_sessions",
        &[&SPEAKER.to_string(), "1"],
    );
    realm.call(&realm.worlds[0], "debug_world_sessions", &["200000", "3"]);
    // 200005 has left the second World Shard; the Realm Shard has not heard yet.
    realm.call(&realm.worlds[1], "debug_world_sessions", &["200003", "2"]);
    realm.speak();
    assert!(
        poll_until(Duration::from_secs(30), || realm
            .counted(&realm.worlds[0], "reached")
            == 4
            && realm.counted(&realm.worlds[1], "reached") == 2),
        "reached {} and {}",
        realm.counted(&realm.worlds[0], "reached"),
        realm.counted(&realm.worlds[1], "reached")
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        realm.counted(&realm.worlds[0], "reached"),
        4,
        "a recipient got the line twice"
    );
    assert_eq!(realm.counted(&realm.worlds[1], "reached"), 2);
}

/// How long one World Shard takes to send a line to 500 World Sessions in one reducer.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_sends_one_line_to_500_world_sessions_in_one_short_reducer() {
    let mut shard = Standalone::start("broadcast-fan-out");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_world_sessions", &["300000", "500"]);
    let timed = |count: &str| {
        (0..5)
            .map(|_| {
                let start = Instant::now();
                shard.assert_call("debug_fan_out", &[&SPEAKER.to_string(), "300000", count]);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let empty = timed("0");
    let full = timed("500");
    let reached: u64 = shard
        .query_rows("SELECT rows FROM game_debug_outbox_count WHERE lane = 'reached'")[0]["rows"]
        .parse()
        .unwrap();
    assert_eq!(reached, 5 * 500, "a fan-out missed a World Session");
    let spent = full.saturating_sub(empty);
    println!("500 recipients: {full:?} per call, {empty:?} for none, {spent:?} for the sends");
    assert!(
        spent < Duration::from_millis(250),
        "500 sends took {spent:?}"
    );
}
