mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use support::{database_identity, module_bytes, poll_until, ReducerConnection, Standalone};

const SPEAKER: u64 = 9_950;
const PARTY: u8 = 1;
const RAID: u8 = 2;
const GUILD: u8 = 3;
const OFFICER: u8 = 4;
const SMSG_MESSAGECHAT: u16 = 0x96;
const CMSG_GROUP_INVITE: u32 = 0x6e;
const CMSG_GROUP_ACCEPT: u32 = 0x72;
const CMSG_GROUP_RAID_CONVERT: u32 = 0x28e;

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
        self.say(GUILD, "for the guild");
    }

    // The speaker says one line of `kind` and the Realm Shard has run it.
    fn say(&self, kind: u8, text: &str) {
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
                &kind.to_string(),
                "7",
                &format!("{text:?}"),
            ],
        );
        assert!(
            poll_until(Duration::from_secs(30), || settled(&self.worlds[0])
                > before),
            "the line did not settle"
        );
    }

    // A stored fixture Character `guid` on `world`, which kind 7 fixtures send for.
    fn stored(&self, world: &str, guid: u64) {
        self.shard.insert_row_database(
            world,
            "game_character",
            &[
                ("guid", &guid),
                ("account_id", &guid),
                ("name", &format!("Member{guid}")),
                ("race", &1u8),
                ("class", &1u8),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
    }

    fn sessions(&self, world: usize, first: u64, count: u32) {
        self.call(
            &self.worlds[world],
            "debug_world_sessions",
            &[&first.to_string(), &count.to_string()],
        );
    }

    fn listen(&self, world: usize) -> ReducerConnection {
        self.shard
            .connect_shard_reducers(&self.worlds[world], &["SELECT * FROM game_native_packet"])
    }

    // A Fan-out row is unanswered until its World Shard has sent it.
    fn fan_outs_answered(&self) -> bool {
        self.shard
            .query_database_rows(
                &self.realm,
                "SELECT id FROM game_realm_fan_out WHERE answered = false",
            )
            .is_empty()
    }

    fn party_command(&self, world: usize, guid: u64, opcode: u32, body: &[u8]) {
        self.call(
            &self.worlds[world],
            "debug_party_command",
            &[&guid.to_string(), &opcode.to_string(), &format!("{body:?}")],
        );
    }
}

// The chat lines each World Session received on `wire`, once the Realm Shard holds no Fan-out
// (each goes when its World Shard has sent it) and `expected` lines have come.
fn received(realm: &Realm, wire: &mut ReducerConnection, expected: u32) -> BTreeMap<u128, u32> {
    assert!(
        poll_until(Duration::from_secs(30), || realm.fan_outs_answered()),
        "a Fan-out waited for its World Shard"
    );
    let mut lines = BTreeMap::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let heard = lines.values().sum::<u32>();
        if heard >= expected || Instant::now() > deadline {
            // Anything more is a line sent twice, already committed and on its way.
            let more = wire
                .wait_for_packets(Duration::from_millis(500))
                .unwrap_or_default();
            if more.is_empty() {
                break;
            }
            count_lines(&mut lines, more);
            continue;
        }
        let packets = wire
            .wait_for_packets(Duration::from_secs(1))
            .unwrap_or_default();
        count_lines(&mut lines, packets);
    }
    lines
}

fn count_lines(lines: &mut BTreeMap<u128, u32>, packets: Vec<support::NativePacket>) {
    for packet in packets {
        if let (Some(SMSG_MESSAGECHAT), support::NativeAudience::Connection(connection)) =
            (packet.opcode, &packet.audience)
        {
            *lines.entry(*connection).or_insert(0) += 1;
        }
    }
}

fn each_once(lines: &BTreeMap<u128, u32>, guids: impl IntoIterator<Item = u64>) -> bool {
    let expected: BTreeMap<u128, u32> = guids
        .into_iter()
        .map(|guid| (u128::from(guid), 1))
        .collect();
    *lines == expected
}

/// Rows and calls the Realm Shard queues for one guild line, by recipients and World Shards.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_line_costs_one_delivery_per_world_shard_that_holds_a_recipient() {
    let realm = Realm::start("fan-out-bench", 4);
    let mut table = Vec::new();
    let mut guild = 50;
    for worlds in [1usize, 2, 4] {
        for members in [10u32, 100, 500] {
            guild += 1;
            let first = 100_000 + u64::from(guild) * 1_000;
            realm.guild(guild, first, members, worlds);
            let (deliveries, fan_outs) = (
                realm.counted(&realm.realm, "delivery"),
                realm.counted(&realm.realm, "fan_out"),
            );
            realm.speak();
            let (deliveries, fan_outs) = (
                realm.counted(&realm.realm, "delivery") - deliveries,
                realm.counted(&realm.realm, "fan_out") - fan_outs,
            );
            table.push(format!(
                "{} recipients over {worlds} World Shard(s): {deliveries} per-recipient rows, {fan_outs} Fan-out rows",
                members + 1
            ));
            assert_eq!(deliveries, 0, "a guild line went per recipient");
            assert_eq!(
                fan_outs, worlds as u64,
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
    let realm = Realm::start("fan-out-reach", 2);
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
    assert!(
        poll_until(Duration::from_secs(30), || realm.fan_outs_answered()),
        "a Fan-out waited for its World Shard"
    );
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
    let mut shard = Standalone::start("fan-out-time");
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

/// Each recipient's World Session gets a guild line once, the speaker's included; a listener who
/// ignores the speaker gets none, and an officer line reaches no one below officer.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_and_an_officer_line_reach_each_listener_once_and_skip_an_ignorer_and_a_non_officer() {
    let realm = Realm::start("fan-out-guild", 1);
    // 400001 ignores the speaker; 400002 is below officer.
    realm.guild(71, 400_000, 3, 1);
    realm.sessions(0, SPEAKER, 1);
    realm.sessions(0, 400_000, 3);
    realm.shard.insert_row_database(
        &realm.worlds[0],
        "game_character_contact",
        &[
            ("id", &0u64),
            ("owner_guid", &400_001u64),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("target_guid", &SPEAKER),
            ("is_ignore", &true),
        ],
    );
    // Use the default Member rank. Replacing ranks across transactions
    // lets rank recovery restore Officer rights between inserts.
    realm.shard.assert_sql_database(
        &realm.realm,
        "UPDATE game_guild_member SET rank_id = 3 WHERE character_guid = 400002",
    );
    let mut wire = realm.listen(0);
    realm.say(GUILD, "guild");
    let lines = received(&realm, &mut wire, 3);
    assert!(
        each_once(&lines, [SPEAKER, 400_000, 400_002]),
        "guild line: {lines:?}"
    );
    realm.say(OFFICER, "officers");
    let lines = received(&realm, &mut wire, 2);
    assert!(
        each_once(&lines, [SPEAKER, 400_000]),
        "officer line: {lines:?}"
    );
}

/// A party and a raid line reach every member on both World Shards once, the speaker's echo
/// included.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_party_and_a_raid_line_reach_every_member_once_with_the_speakers_echo() {
    let realm = Realm::start("fan-out-party", 2);
    // 410000 plays on the first World Shard, 410001 on the second.
    realm.guild(72, 410_000, 2, 2);
    realm.stored(&realm.worlds[0], 410_000);
    realm.stored(&realm.worlds[1], 410_001);
    realm.sessions(0, SPEAKER, 1);
    realm.sessions(0, 410_000, 1);
    realm.sessions(1, 410_001, 1);
    // An invite and its accept travel on different World Shards' lanes, so each waits for the last.
    let rows = |query: &str| realm.shard.query_database_rows(&realm.realm, query).len();
    for (world, guid, members) in [(0, 410_000u64, 2), (1, 410_001, 3)] {
        let mut name = format!("Member{guid}").into_bytes();
        name.push(0);
        realm.party_command(0, SPEAKER, CMSG_GROUP_INVITE, &name);
        assert!(
            poll_until(Duration::from_secs(30), || rows(&format!(
                "SELECT id FROM game_group_invite WHERE target_guid = {guid}"
            )) == 1),
            "the Realm Shard did not store the invite"
        );
        realm.party_command(world, guid, CMSG_GROUP_ACCEPT, &[]);
        assert!(
            poll_until(Duration::from_secs(30), || rows(
                "SELECT character_guid FROM game_group_member"
            ) == members),
            "the Group did not form"
        );
    }
    let (mut first, mut second) = (realm.listen(0), realm.listen(1));
    realm.say(PARTY, "party");
    let (on_first, on_second) = (
        received(&realm, &mut first, 2),
        received(&realm, &mut second, 1),
    );
    assert!(
        each_once(&on_first, [SPEAKER, 410_000]),
        "party line: {on_first:?}"
    );
    assert!(
        each_once(&on_second, [410_001]),
        "party line: {on_second:?}"
    );
    realm.party_command(0, SPEAKER, CMSG_GROUP_RAID_CONVERT, &[]);
    realm.say(RAID, "raid");
    let (on_first, on_second) = (
        received(&realm, &mut first, 2),
        received(&realm, &mut second, 1),
    );
    assert!(
        each_once(&on_first, [SPEAKER, 410_000]),
        "raid line: {on_first:?}"
    );
    assert!(each_once(&on_second, [410_001]), "raid line: {on_second:?}");
}

/// A guild line to 1,100 recipients on one World Shard goes as two Fan-outs and reaches each once.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_line_to_more_than_1000_recipients_on_one_world_shard_reaches_each_once() {
    let realm = Realm::start("fan-out-large", 1);
    realm.guild(73, 420_000, 1_100, 1);
    realm.sessions(0, SPEAKER, 1);
    realm.sessions(0, 420_000, 1_100);
    let mut wire = realm.listen(0);
    let before = realm.counted(&realm.realm, "fan_out");
    realm.speak();
    let lines = received(&realm, &mut wire, 1_101);
    assert_eq!(realm.counted(&realm.realm, "fan_out") - before, 2);
    assert!(
        each_once(&lines, std::iter::once(SPEAKER).chain(420_000..421_100)),
        "{} World Sessions got the line, {} of them more than once",
        lines.len(),
        lines.values().filter(|count| **count > 1).count()
    );
}

/// A Fan-out its World Shard refuses goes again and reaches each recipient once.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_fan_out_goes_again_and_reaches_each_recipient_once() {
    let realm = Realm::start("fan-out-refused", 1);
    realm.guild(74, 430_000, 2, 1);
    realm.sessions(0, SPEAKER, 1);
    realm.sessions(0, 430_000, 2);
    let mut wire = realm.listen(0);
    realm.call(&realm.worlds[0], "debug_set_peer_call_outage", &["true"]);
    realm.speak();
    assert!(
        poll_until(Duration::from_secs(30), || !realm
            .shard
            .query_database_rows(&realm.realm, "SELECT id FROM game_realm_fan_out_retry")
            .is_empty()),
        "the World Shard did not refuse the Fan-out"
    );
    // A refused Fan-out's reducer committed nothing, so no packet of it exists.
    let mut lines = BTreeMap::new();
    count_lines(
        &mut lines,
        wire.wait_for_packets(Duration::from_millis(500))
            .unwrap_or_default(),
    );
    assert!(lines.is_empty(), "a refused line was delivered");
    realm.call(&realm.worlds[0], "debug_set_peer_call_outage", &["false"]);
    let lines = received(&realm, &mut wire, 3);
    assert!(each_once(&lines, [SPEAKER, 430_000, 430_001]), "{lines:?}");
}

/// A Fan-out that has expired when it reaches its World Shard reaches no one.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_expired_fan_out_reaches_no_one() {
    let realm = Realm::start("fan-out-expired", 1);
    realm.guild(75, 440_000, 1, 1);
    realm.sessions(0, 440_000, 1);
    let mut wire = realm.listen(0);
    realm.call(
        &realm.realm,
        "debug_fan_out_expired",
        &[&realm.id(&realm.worlds[0]), "440000"],
    );
    assert!(
        poll_until(Duration::from_secs(10), || realm
            .shard
            .query_database_rows(&realm.realm, "SELECT id FROM game_world_fan_out")
            .is_empty()),
        "the expired Fan-out was not answered"
    );
    let mut lines = BTreeMap::new();
    count_lines(
        &mut lines,
        wire.wait_for_packets(Duration::from_millis(500))
            .unwrap_or_default(),
    );
    assert!(lines.is_empty(), "an expired line was delivered");
    assert_eq!(realm.counted(&realm.worlds[0], "reached"), 0);
}

/// Guild lines a second that the delivery lane to one World Shard carries, each line reaching 26
/// and 501 World Sessions there.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_delivery_lane_carries_guild_lines_with_a_fan_out_of_25_and_500() {
    let realm = Realm::start("fan-out-throughput", 1);
    realm.sessions(0, SPEAKER, 1);
    let mut report = Vec::new();
    for (guild, first, members, lines) in
        [(76u32, 450_000u64, 25u32, 200u32), (77, 460_000, 500, 100)]
    {
        realm.guild(guild, first, members, 1);
        realm.sessions(0, first, members);
        let before = realm.counted(&realm.worlds[0], "reached");
        let expected = before + u64::from(lines) * u64::from(members + 1);
        let start = Instant::now();
        realm.call(
            &realm.realm,
            "debug_guild_lines",
            &[&SPEAKER.to_string(), &lines.to_string()],
        );
        assert!(
            poll_until(Duration::from_secs(120), || realm
                .counted(&realm.worlds[0], "reached")
                >= expected),
            "the lines did not all arrive"
        );
        let elapsed = start.elapsed();
        report.push(format!(
            "fan-out of {}: {lines} lines in {elapsed:?}, {:.0} rows a second",
            members + 1,
            f64::from(lines) / elapsed.as_secs_f64()
        ));
    }
    println!("{}", report.join("\n"));
}

/// A line parked for a Handoff that is never adopted goes when the Handoff's 30 s wait ends.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parked_line_goes_when_its_handoff_stops_waiting() {
    let realm = Realm::start("fan-out-parked-expiry", 1);
    let world = &realm.worlds[0];
    realm.call(world, "debug_await_adoption", &["470000", "2"]);
    let start = Instant::now();
    realm.call(
        world,
        "debug_fan_out",
        &[&SPEAKER.to_string(), "470000", "2"],
    );
    let parked = || {
        realm
            .shard
            .query_database_rows(world, "SELECT id FROM game_world_parked_line")
            .len()
    };
    assert_eq!(parked(), 2, "the lines were not parked");
    assert!(
        poll_until(Duration::from_secs(45), || parked() == 0),
        "the parked lines outlived their Handoff's wait"
    );
    assert!(
        start.elapsed() >= Duration::from_secs(29),
        "the parked lines went before their Handoff stopped waiting"
    );
}

/// The Realm Shard sends on only a line it sent to the World Shard that hands it back.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hand_back_of_a_line_the_realm_shard_did_not_send_there_delivers_nothing() {
    let realm = Realm::start("fan-out-hand-back-refused", 1);
    let world = &realm.worlds[0];
    let before = realm.counted(&realm.realm, "fan_out");
    realm.call(world, "debug_hand_back", &["987654", "480000"]);
    // Its answer is back once the World Shard holds no kind 9 call.
    assert!(
        poll_until(Duration::from_secs(20), || realm
            .shard
            .query_database_rows(world, "SELECT id FROM game_peer_call WHERE kind = 9")
            .is_empty()),
        "the hand-back was not answered"
    );
    assert_eq!(realm.counted(&realm.realm, "fan_out"), before);
    assert!(realm
        .shard
        .query_database_rows(&realm.realm, "SELECT id FROM game_realm_handed_back")
        .is_empty());
}

impl Realm {
    // Fan-out `fan_out_id`'s line for fixture Character `guid`, handed back by `world`, and the
    // Realm Shard's answer to it.
    fn hand_back(&self, world: &str, fan_out_id: &str, guid: u64) {
        self.call(world, "debug_hand_back", &[fan_out_id, &guid.to_string()]);
        assert!(
            poll_until(Duration::from_secs(20), || self
                .shard
                .query_database_rows(world, "SELECT id FROM game_peer_call WHERE kind = 9")
                .is_empty()),
            "the hand-back was not answered"
        );
    }

    fn kept_lines(&self) -> Vec<support::Row> {
        self.shard.query_database_rows(
            &self.realm,
            "SELECT id, fan_out_id FROM game_realm_handed_back",
        )
    }

    // The answered Fan-out rows the Realm Shard keeps for `world`: (id, fan_out as SQL text).
    fn kept_fan_outs(&self, world: &str) -> Vec<(String, String)> {
        let identity = self.id(world);
        let hex = identity[identity.find("0x").unwrap() + 2..identity.len() - 2].to_lowercase();
        self.shard
            .query_database_rows(
                &self.realm,
                "SELECT id, world, fan_out FROM game_realm_fan_out WHERE answered = true",
            )
            .into_iter()
            .filter(|row| row["world"].to_lowercase().contains(&hex))
            .map(|row| (row["id"].clone(), row["fan_out"].clone()))
            .collect()
    }
}

fn sequence_of(fan_out: &str) -> String {
    let at = fan_out
        .find("sequence = ")
        .expect("a Fan-out has a sequence")
        + "sequence = ".len();
    fan_out[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect()
}

/// A World Shard hands a line back for a connection a Transfer released from it, and never for one
/// that simply ended.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_line_for_a_connection_that_ended_is_dropped_and_one_a_transfer_released_goes_back() {
    let realm = Realm::start("fan-out-released", 1);
    let world = &realm.worlds[0];
    realm.call(
        world,
        "debug_fan_out",
        &[&SPEAKER.to_string(), "490000", "2"],
    );
    assert_eq!(
        realm.counted(world, "hand_back"),
        0,
        "a line for an ended connection went back"
    );
    realm.call(world, "debug_released", &["490001"]);
    realm.call(
        world,
        "debug_fan_out",
        &[&SPEAKER.to_string(), "490000", "2"],
    );
    assert_eq!(realm.counted(world, "hand_back"), 1);
}

/// The Realm Shard sends a hand-back on only for a line it sent the handing World Shard for that
/// recipient, and a line it forwarded can be handed back again by its new World Shard.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_realm_shard_sends_on_only_its_own_line_to_the_shard_that_hands_it_back() {
    let realm = Realm::start("fan-out-hand-back-trust", 2);
    let (first, second) = (realm.worlds[0].clone(), realm.worlds[1].clone());
    // 510000 and 510001 are on the first World Shard, 510002 and 510003 on the second.
    realm.guild(79, 510_000, 4, 2);
    // The line never expires: every step below needs it, and together they can outlast 15 s.
    realm.call(&realm.realm, "debug_lasting_fan_out_line", &["510000", "4"]);
    assert!(
        poll_until(Duration::from_secs(30), || realm.fan_outs_answered()),
        "a Fan-out waited for its World Shard"
    );
    let (line, text) = realm.kept_fan_outs(&first).remove(0);
    let sent = realm.counted(&realm.realm, "fan_out");

    realm.hand_back(&second, &line, 510_000);
    realm.hand_back(&first, &line, 510_002);
    realm.call(&first, "debug_set_peer_call_outage", &["true"]);
    realm.call(&realm.realm, "debug_fan_out_line", &["510000", "false"]);
    let event = realm.shard.query_database_rows(
        &realm.realm,
        "SELECT id FROM game_realm_fan_out WHERE answered = false",
    )[0]["id"]
        .clone();
    realm.hand_back(&first, &event, 510_000);
    realm.call(&first, "debug_set_peer_call_outage", &["false"]);
    assert!(
        realm.kept_lines().is_empty(),
        "a hand-back it may not send on was kept"
    );
    assert_eq!(realm.counted(&realm.realm, "fan_out"), sent + 1);

    // Its own line, for a recipient it named, waits for a newer arrival, then goes there.
    realm.hand_back(&first, &line, 510_000);
    assert_eq!(realm.kept_lines().len(), 1);
    realm.shard.assert_sql_database(
        &realm.realm,
        &format!(
            "UPDATE game_character_directory SET world = {} WHERE guid = 510000",
            {
                let identity = realm.id(&second);
                identity[identity.find("0x").unwrap()..identity.len() - 2].to_owned()
            }
        ),
    );
    realm.call(
        &realm.realm,
        "debug_native_away",
        &["510000", "510000", &realm.id(&second), "510000"],
    );
    assert!(
        poll_until(Duration::from_secs(10), || realm.kept_lines().is_empty()
            && realm
                .kept_fan_outs(&second)
                .iter()
                .any(|(_, fan_out)| sequence_of(fan_out) == sequence_of(&text))),
        "the kept line did not go on to the new World Shard with its sequence"
    );
    let (forwarded, _) = realm
        .kept_fan_outs(&second)
        .into_iter()
        .find(|(_, fan_out)| sequence_of(fan_out) == sequence_of(&text))
        .unwrap();
    realm.hand_back(&second, &forwarded, 510_000);
    let kept = realm.kept_lines();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["fan_out_id"], forwarded);
}

/// A Character that a reaped Instance sends on at adoption hands its Parked Lines back.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn parked_lines_go_back_when_the_character_departs_at_adoption() {
    let realm = Realm::start("fan-out-depart-at-adoption", 1);
    let world = &realm.worlds[0];
    realm.call(world, "debug_await_adoption", &["520000", "1"]);
    for _ in 0..2 {
        realm.call(
            world,
            "debug_fan_out",
            &[&SPEAKER.to_string(), "520000", "1"],
        );
    }
    let parked = || {
        realm
            .shard
            .query_database_rows(world, "SELECT id FROM game_world_parked_line")
            .len()
    };
    assert_eq!(parked(), 2);
    realm.call(world, "debug_depart_at_adoption", &["520000"]);
    assert_eq!(parked(), 0);
    assert_eq!(realm.counted(world, "hand_back"), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ticket_settings_and_operator_actions_reach_the_owning_world() {
    use serde_json::json;
    let realm = Realm::start("ticket-queue", 2);
    let owner = &realm.worlds[1];
    let wait = Duration::from_secs(30);
    let rows = |database: &str, sql: &str| realm.shard.query_database_rows(database, sql);
    // Create the stored character before attaching the World, so its initial
    // profile report supplies the Realm directory and name reservation.
    realm.call(owner, "operator_set_shard_role", &[r#"{"none":[]}"#]);
    realm.call(owner, "install_guid_range", &["1000000000"]);
    let credentials = format!("{:?}", [0u8; 32]);
    realm.call(
        owner,
        "provision_account",
        &[r#""ASKER""#, &credentials, &credentials],
    );
    let account = rows(
        owner,
        "SELECT id FROM game_account WHERE username = 'ASKER'",
    )[0]["id"]
        .clone();
    realm.call(
        owner,
        "create_character",
        &[
            &account,
            r#""Asker""#,
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    realm.call(
        owner,
        "operator_set_shard_role",
        &[&format!(
            r#"{{"some":{{"world":{}}}}}"#,
            realm.id(&realm.realm)
        )],
    );
    let guid = support::number::<u64>(
        &rows(
            owner,
            "SELECT guid FROM game_character WHERE name = 'Asker'",
        )[0],
        "guid",
    );
    assert!(poll_until(wait, || !rows(
        &realm.realm,
        "SELECT guid FROM game_character_profile WHERE name = 'Asker'"
    )
    .is_empty()));

    realm.call(&realm.realm, "set_gm_ticket_system", &["false", "8"]);
    assert!(poll_until(wait, || realm.worlds.iter().all(|world| !rows(
        world,
        "SELECT id FROM game_gm_ticket_system WHERE enabled = false AND min_level = 8"
    )
    .is_empty())));
    realm.call(&realm.worlds[0], "set_gm_ticket_system", &["true", "0"]);
    assert!(poll_until(wait, || !rows(
        owner,
        "SELECT id FROM game_gm_ticket_system WHERE enabled = true AND min_level = 0"
    )
    .is_empty()));

    let mut wire = realm.listen(1);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([guid]))
        .unwrap();
    wire.drain_packets();
    let mut body = vec![0u8; 17];
    body.extend_from_slice(b"Help\0\0");
    wire.call("native_world_receive", json!([0x0205, body]))
        .unwrap();
    assert_eq!(
        rows(owner, "SELECT character_guid FROM game_gm_ticket").len(),
        1
    );
    assert!(poll_until(wait, || !rows(
        &realm.worlds[0],
        "SELECT revision FROM game_ticket_queue_ages"
    )
    .is_empty()));
    realm.call(
        &realm.realm,
        "complete_gm_ticket",
        &[r#""Asker""#, r#""Answered here""#],
    );
    assert!(poll_until(wait, || rows(
        owner,
        "SELECT answer FROM game_gm_ticket"
    )[0]["answer"]
        .contains("Answered here")));
    wire.call("native_world_receive", json!([0x0205, body]))
        .unwrap();
    realm.call(&realm.realm, "close_gm_ticket", &[r#""Asker""#]);
    assert!(poll_until(wait, || rows(
        owner,
        "SELECT character_guid FROM game_gm_ticket"
    )
    .is_empty()));
    assert_eq!(rows(owner, "SELECT id FROM game_closed_gm_ticket").len(), 2);
    assert!(rows(&realm.realm, "SELECT id FROM game_closed_gm_ticket").is_empty());
}

/// A start changes the ticket queue. It sends no second report while one waits, and the Realm Shard
/// still learns of the last change.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_realm_learns_the_ticket_queue_of_the_last_shard_start() {
    let realm = Realm::start("ticket-queue-restart", 1);
    let world = &realm.worlds[0];
    let only = |database: &str, column: &str, table: &str| {
        let rows = realm
            .shard
            .query_database_rows(database, &format!("SELECT {column} FROM {table}"));
        rows.first().map(|row| row[column].clone())
    };
    let changed = || only(world, "last_change_micros", "game_gm_ticket_system").unwrap();
    realm.call(&realm.realm, "debug_set_peer_call_outage", &["true"]);
    realm.shard.start_shard_again_database(world);
    let first = changed();
    realm.shard.start_shard_again_database(world);
    let last = changed();
    assert_ne!(first, last);
    realm.call(&realm.realm, "debug_set_peer_call_outage", &["false"]);
    assert!(
        poll_until(Duration::from_secs(60), || {
            only(&realm.realm, "ages", "game_ticket_queue_ages")
                .is_some_and(|ages| ages.contains(&last))
        }),
        "the Realm Shard has {:?}, not {last}",
        only(&realm.realm, "ages", "game_ticket_queue_ages")
    );
}
