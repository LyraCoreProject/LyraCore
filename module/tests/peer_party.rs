mod support;

use std::time::Duration;

use support::{database_identity, module_bytes, poll_until, Standalone};

// Fixture Characters: Alpha and Gamma play on the first World Shard, Beta on the second.
const ALPHA: u64 = 9_900;
const BETA: u64 = 9_901;
const GAMMA: u64 = 9_902;
const CMSG_GROUP_INVITE: u32 = 0x6e;
const CMSG_GROUP_ACCEPT: u32 = 0x72;
const CMSG_GROUP_UNINVITE: u32 = 0x75;
const CMSG_GROUP_DISBAND: u32 = 0x7b;
const PARTY: u8 = 1;
const GUILD: u8 = 3;
const COMMON: u32 = 7;
// The Deadmines, a Meeting Stone area.
const DEADMINES: u32 = 1581;

struct Realm {
    shard: Standalone,
    realm: String,
    first: String,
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
        let (first, second) = (realm.first.clone(), realm.second.clone());
        realm.resident(ALPHA, "Alpha", &first);
        realm.resident(BETA, "Beta", &second);
        realm.resident(GAMMA, "Gamma", &first);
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

    // A human Character `guid` lives on `world`, online there for the Realm Shard.
    fn resident(&self, guid: u64, name: &str, world: &str) {
        self.shard.insert_row_database(
            world,
            "game_character",
            &[
                ("guid", &guid),
                ("account_id", &guid),
                ("name", &name),
                ("race", &1u8),
                ("class", &1u8),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ],
        );
        self.call(
            &self.realm,
            "debug_seat_on_world",
            &[&guid.to_string(), "1", &self.id(world)],
        );
    }

    fn world_of(&self, guid: u64) -> String {
        if guid == BETA {
            self.second.clone()
        } else {
            self.first.clone()
        }
    }

    // The Realm Shard stores a Character's facts from its first call: a Meeting Stone status.
    fn introduce(&self, guid: u64) {
        self.call(
            &self.world_of(guid),
            "debug_meeting_stone",
            &[&guid.to_string(), "2", "0"],
        );
        self.settled_as(guid, &["accepted"]);
    }

    fn outage(&self, outage: bool) {
        self.call(
            &self.realm,
            "debug_set_peer_call_outage",
            &[&outage.to_string()],
        );
    }

    fn invite(&self, guid: u64, name: &str) {
        let mut body: Vec<u8> = name.as_bytes().to_vec();
        body.push(0);
        self.call(
            &self.world_of(guid),
            "debug_party_command",
            &[
                &guid.to_string(),
                &CMSG_GROUP_INVITE.to_string(),
                &format!("{body:?}"),
            ],
        );
    }

    fn accept(&self, guid: u64) {
        self.call(
            &self.world_of(guid),
            "debug_party_command",
            &[&guid.to_string(), &CMSG_GROUP_ACCEPT.to_string(), "[]"],
        );
    }

    fn chat(&self, guid: u64, kind: u8, message: &str) {
        self.call(
            &self.world_of(guid),
            "debug_party_chat",
            &[
                &guid.to_string(),
                &kind.to_string(),
                &COMMON.to_string(),
                &format!("{message:?}"),
            ],
        );
    }

    fn outcomes(&self, guid: u64) -> Vec<String> {
        self.shard
            .query_database_rows(
                &self.world_of(guid),
                &format!("SELECT id, outcome FROM game_debug_party_settled WHERE actor = {guid}"),
            )
            .into_iter()
            .map(|row| (row["id"].parse::<u64>().unwrap(), row["outcome"].clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_values()
            .collect()
    }

    // Waits until `guid`'s calls settled as `expected`, in order, and clears the record.
    fn settled_as(&self, guid: u64, expected: &[&str]) {
        let world = self.world_of(guid);
        assert!(
            poll_until(Duration::from_secs(30), || self.outcomes(guid) == expected
                && self
                    .count(&world, "SELECT id FROM game_peer_call WHERE kind = 7")
                    == 0),
            "Character {guid} settled as {:?}, not {expected:?}",
            self.outcomes(guid)
        );
        self.shard.assert_sql_database(
            &world,
            &format!("DELETE FROM game_debug_party_settled WHERE actor = {guid}"),
        );
    }

    // The Realm chat lines the Realm Shard relayed, oldest first: (speaker, message, recipients).
    // `game_realm_chat_event` loses a line after a second, so a slow test would miss it there.
    fn lines(&self) -> Vec<(String, String, Vec<u64>)> {
        let mut rows = self.shard.query_database_rows(
            &self.realm,
            "SELECT id, speaker, message, recipients FROM game_debug_realm_chat_line",
        );
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        rows.into_iter()
            .map(|row| {
                // The SQL text runs an array's elements together; every fixture guid has 4 digits.
                let digits: String = row["recipients"]
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect();
                let mut recipients: Vec<u64> = digits
                    .as_bytes()
                    .chunks(4)
                    .map(|guid| std::str::from_utf8(guid).unwrap().parse().unwrap())
                    .collect();
                recipients.sort_unstable();
                (row["speaker"].clone(), row["message"].clone(), recipients)
            })
            .collect()
    }

    fn invited(&self, target: u64) -> bool {
        self.count(
            &self.realm,
            &format!("SELECT id FROM game_group_invite WHERE target_guid = {target}"),
        ) == 1
    }

    fn grouped(&self) {
        for guid in [ALPHA, BETA] {
            self.introduce(guid);
        }
        self.invite(ALPHA, "Beta");
        self.settled_as(ALPHA, &["accepted"]);
        self.accept(BETA);
        self.settled_as(BETA, &["accepted"]);
        assert_eq!(
            self.count(&self.realm, "SELECT character_guid FROM game_group_member"),
            2,
            "the Group did not form"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_invite_is_accepted_refused_or_unavailable_and_never_resent() {
    let realm = Realm::start("party-invite");
    for guid in [ALPHA, BETA] {
        realm.introduce(guid);
    }
    realm.invite(ALPHA, "Nobody");
    realm.settled_as(ALPHA, &["refused"]);
    realm.outage(true);
    realm.invite(ALPHA, "Beta");
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    assert!(
        !realm.invited(BETA),
        "an undelivered invite reached the Realm Shard"
    );
    realm.invite(ALPHA, "Beta");
    realm.settled_as(ALPHA, &["accepted"]);
    assert!(realm.invited(BETA));
    // A resend would be scheduled in the transaction that recorded the outcome.
    assert!(
        !realm
            .shard
            .query_database_rows(
                &realm.world_of(ALPHA),
                "SELECT call FROM game_peer_call_retry"
            )
            .iter()
            .any(|row| row["call"].contains("kind = 7,")),
        "a settled invite was scheduled to go again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_party_line_is_heard_refused_or_unavailable() {
    let realm = Realm::start("party-chat");
    realm.grouped();
    realm.chat(ALPHA, PARTY, "hello");
    realm.settled_as(ALPHA, &["accepted"]);
    assert_eq!(
        realm.lines(),
        vec![(ALPHA.to_string(), "hello".into(), vec![ALPHA, BETA])]
    );
    // Gamma is in no Group, so the Realm Shard refuses.
    realm.introduce(GAMMA);
    realm.chat(GAMMA, PARTY, "alone");
    realm.settled_as(GAMMA, &["refused"]);
    // An empty line is refused on its World Shard and never leaves.
    realm.chat(ALPHA, PARTY, "   ");
    realm.settled_as(ALPHA, &["chat:empty_message"]);
    realm.outage(true);
    realm.chat(ALPHA, PARTY, "lost");
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    assert_eq!(realm.lines().len(), 1, "a refused or lost line was heard");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_line_is_heard_refused_or_unavailable() {
    let realm = Realm::start("party-guild-chat");
    realm.call(
        &realm.realm,
        "debug_report_guild",
        &["7", r#""Chat Guild""#, &ALPHA.to_string()],
    );
    realm.shard.insert_row_database(
        &realm.realm,
        "game_guild_rank",
        &[
            ("id", &0u64),
            ("guild_id", &7u32),
            ("rank_id", &0u32),
            ("name", &"Guild Master"),
            ("rights", &u32::MAX),
        ],
    );
    for guid in [ALPHA, BETA] {
        realm.introduce(guid);
    }
    realm.chat(ALPHA, GUILD, "for the guild");
    realm.settled_as(ALPHA, &["accepted"]);
    assert_eq!(
        realm.lines(),
        vec![(ALPHA.to_string(), "for the guild".into(), vec![ALPHA])]
    );
    realm.chat(BETA, GUILD, "not a member");
    realm.settled_as(BETA, &["refused"]);
    realm.outage(true);
    realm.chat(ALPHA, GUILD, "lost");
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    assert_eq!(realm.lines().len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_meeting_stone_join_is_accepted_refused_or_unavailable() {
    let realm = Realm::start("party-meeting-stone");
    let seekers = || {
        realm.count(
            &realm.realm,
            &format!("SELECT character_guid FROM game_meeting_stone_seeker WHERE character_guid = {ALPHA}"),
        )
    };
    let join = |area: u32| {
        realm.call(
            &realm.first,
            "debug_meeting_stone",
            &[&ALPHA.to_string(), "0", &area.to_string()],
        );
    };
    join(999_999);
    realm.settled_as(ALPHA, &["refused"]);
    realm.outage(true);
    join(DEADMINES);
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    assert_eq!(seekers(), 0);
    join(DEADMINES);
    realm.settled_as(ALPHA, &["accepted"]);
    assert_eq!(seekers(), 1, "the join did not reach the Realm Shard once");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_command_the_realm_shard_refuses_or_cannot_run_is_dropped() {
    let realm = Realm::start("party-package");
    realm.introduce(BETA);
    let invite = || {
        realm.call(
            &realm.first,
            "debug_package_party_invite",
            &[&ALPHA.to_string(), &BETA.to_string()],
        );
    };
    // The Realm Shard never admitted this Package authority.
    invite();
    realm.settled_as(ALPHA, &["refused"]);
    realm.outage(true);
    invite();
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    assert!(!realm.invited(BETA));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_command_queued_before_peer_calls_still_completes() {
    let realm = Realm::start("party-before-calls");
    for guid in [ALPHA, BETA] {
        realm.introduce(guid);
    }
    realm.call(
        &realm.first,
        "debug_party_before_calls",
        &[
            &ALPHA.to_string(),
            &CMSG_GROUP_INVITE.to_string(),
            &format!("{:?}", b"Beta\0".to_vec()),
        ],
    );
    assert!(
        poll_until(Duration::from_secs(30), || realm.invited(BETA)
            && realm
                .count(&realm.first, "SELECT id FROM game_realm_party_command")
                == 0),
        "the invite from before Peer Calls did not complete"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn one_characters_calls_arrive_in_the_order_sent_and_a_refused_one_reorders_nothing() {
    let realm = Realm::start("party-order");
    realm.grouped();
    // A refused invite first, then two lines: the lines arrive after it, in order.
    realm.invite(ALPHA, "Nobody");
    realm.chat(ALPHA, PARTY, "one");
    realm.chat(ALPHA, PARTY, "two");
    realm.settled_as(ALPHA, &["refused", "accepted", "accepted"]);
    let messages: Vec<String> = realm.lines().into_iter().map(|line| line.1).collect();
    assert_eq!(messages, vec!["one".to_string(), "two".into()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn lines_from_two_world_shards_are_addressed_to_each_member_of_the_group_once() {
    let realm = Realm::start("party-two-worlds");
    realm.grouped();
    realm.chat(ALPHA, PARTY, "from the first");
    realm.chat(BETA, PARTY, "from the second");
    realm.settled_as(ALPHA, &["accepted"]);
    realm.settled_as(BETA, &["accepted"]);
    let mut lines = realm.lines();
    lines.sort();
    assert_eq!(
        lines,
        vec![
            (
                ALPHA.to_string(),
                "from the first".into(),
                vec![ALPHA, BETA]
            ),
            (
                BETA.to_string(),
                "from the second".into(),
                vec![ALPHA, BETA]
            ),
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_invite_before_its_targets_facts_is_refused_and_one_from_another_shard_is_unavailable() {
    let realm = Realm::start("party-reports");
    realm.introduce(ALPHA);
    // Gamma has no facts on the Realm Shard yet, as in the moment after its login.
    realm.invite(ALPHA, "Gamma");
    realm.settled_as(ALPHA, &["refused"]);
    realm.introduce(GAMMA);
    realm.invite(ALPHA, "Gamma");
    realm.settled_as(ALPHA, &["accepted"]);
    // The Realm Shard holds Alpha on the second World Shard, as during a Transfer.
    realm.call(
        &realm.realm,
        "debug_seat_on_world",
        &[&ALPHA.to_string(), "1", &realm.id(&realm.second)],
    );
    realm.chat(ALPHA, PARTY, "moving");
    realm.settled_as(ALPHA, &["refused"]);
    assert!(realm.lines().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_kicked_on_one_shard_is_not_heard_by_its_old_group() {
    let realm = Realm::start("party-kicked");
    realm.grouped();
    realm.call(
        &realm.first,
        "debug_party_command",
        &[
            &ALPHA.to_string(),
            &CMSG_GROUP_UNINVITE.to_string(),
            &format!("{:?}", b"Beta\0".to_vec()),
        ],
    );
    realm.settled_as(ALPHA, &["accepted"]);
    realm.chat(BETA, PARTY, "still here?");
    realm.settled_as(BETA, &["refused"]);
    assert!(realm.lines().is_empty(), "the kicked Character was heard");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_meeting_stone_leave_the_realm_shard_cannot_run_leaves_the_seeker_queued() {
    let realm = Realm::start("party-stone-leave");
    let stone = |request: &str, area: u32| {
        realm.call(
            &realm.first,
            "debug_meeting_stone",
            &[&ALPHA.to_string(), request, &area.to_string()],
        );
    };
    let seekers = || {
        realm.count(
            &realm.realm,
            &format!("SELECT character_guid FROM game_meeting_stone_seeker WHERE character_guid = {ALPHA}"),
        )
    };
    stone("0", DEADMINES);
    realm.settled_as(ALPHA, &["accepted"]);
    realm.outage(true);
    stone("1", 0);
    realm.settled_as(ALPHA, &["undelivered"]);
    realm.outage(false);
    // The Realm Shard still queues the Character until a LEAVE lands or its World Session ends.
    assert_eq!(seekers(), 1);
    stone("1", 0);
    realm.settled_as(ALPHA, &["accepted"]);
    assert_eq!(seekers(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_realm_leave_acknowledges_the_leaver_before_clearing_both_rosters() {
    use lyracore_shared::group::event_kind;
    let realm = Realm::start("party-leave");
    realm.grouped();
    realm.call(
        &realm.second,
        "debug_party_command",
        &[&BETA.to_string(), &CMSG_GROUP_DISBAND.to_string(), "[]"],
    );
    realm.settled_as(BETA, &["accepted"]);
    let mut events = realm.shard.query_database_rows(
        &realm.realm,
        &format!(
            "SELECT id, kind, recipient_guid, payload FROM game_group_event WHERE kind = {} OR kind = {}",
            event_kind::LEAVE_SUCCESS, event_kind::DESTROYED
        ),
    );
    events.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["kind"], event_kind::LEAVE_SUCCESS.to_string());
    assert_eq!(events[0]["recipient_guid"], BETA.to_string());
    assert_eq!(events[0]["payload"], "Beta");
    for (row, guid) in events[1..].iter().zip([BETA, ALPHA]) {
        assert_eq!(row["kind"], event_kind::DESTROYED.to_string());
        assert_eq!(row["recipient_guid"], guid.to_string());
    }
}
