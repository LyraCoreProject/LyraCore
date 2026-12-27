// Follow-up quests after a turn-in against vmangos 2e863f99e HandleQuestgiverChooseRewardOpcode.
mod support;

use lyracore_package_delta::fixture_ids::SCENARIO_QUESTGIVER_ENTRY;
use lyracore_shared::constants::npc_flags;
use serde_json::json;
use support::{enter_viewer, ReducerConnection, Standalone};

const FIRST: u32 = 5_118_000;
const FOLLOW_UP: u32 = 5_118_001;
const FOLLOW_UP_LEVEL: u32 = 9;
const START: u8 = 0;
const END: u8 = 1;
const CMSG_PING: u32 = 0x1DC;
const CMSG_QUESTGIVER_CHOOSE_REWARD: u32 = 0x18E;
const SMSG_QUESTGIVER_QUEST_DETAILS: u16 = 0x188;
const SMSG_QUESTGIVER_QUEST_COMPLETE: u16 = 0x191;

struct Stage {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
    giver: u64,
}

fn stage(name: &str, follow_up_min_level: u32) -> Stage {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let (guid, connection) = enter_viewer(&shard, "Follower");
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &guid.to_string(),
            &SCENARIO_QUESTGIVER_ENTRY.to_string(),
            "2.0",
        ],
    );
    let giver: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {}, faction_template = 35 WHERE guid = {giver}",
        npc_flags::QUESTGIVER
    ));
    for (quest, min_level, next_quest, role) in [
        (FIRST, 1, FOLLOW_UP, END),
        (FOLLOW_UP, follow_up_min_level, 0, START),
    ] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("min_level", &min_level),
                ("quest_level", &min_level),
                ("title", &"Chain quest"),
                ("zone_or_sort", &12),
                ("next_quest_id", &next_quest),
            ],
        );
        shard.insert_row(
            "game_creature_quest",
            &[
                ("id", &u64::from(quest)),
                ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
                ("quest_entry", &quest),
                ("role", &role),
            ],
        );
    }
    Stage {
        shard,
        connection,
        guid,
        giver,
    }
}

impl Stage {
    fn set_level(&self, level: u32) {
        self.shard.assert_call(
            "debug_set_level",
            &[&self.guid.to_string(), &level.to_string()],
        );
    }

    /// Turns in the first quest and returns the giver and quest of each details window it opens.
    fn turn_in(&mut self) -> Vec<(u64, u32)> {
        self.shard.assert_call(
            "debug_grant_quest",
            &[&self.guid.to_string(), &FIRST.to_string()],
        );
        self.send(CMSG_PING, vec![0; 8]);
        self.connection.drain_packets();
        let mut body = self.giver.to_le_bytes().to_vec();
        body.extend(FIRST.to_le_bytes());
        body.extend(0u32.to_le_bytes());
        self.send(CMSG_QUESTGIVER_CHOOSE_REWARD, body);
        let packets = self.connection.drain_packets();
        assert!(
            packets
                .iter()
                .any(|packet| packet.opcode == Some(SMSG_QUESTGIVER_QUEST_COMPLETE)),
            "the turn-in completes"
        );
        packets
            .iter()
            .filter(|packet| packet.opcode == Some(SMSG_QUESTGIVER_QUEST_DETAILS))
            .map(|packet| {
                (
                    u64::from_le_bytes(packet.body[..8].try_into().unwrap()),
                    u32::from_le_bytes(packet.body[8..12].try_into().unwrap()),
                )
            })
            .collect()
    }

    fn send(&mut self, opcode: u32, body: Vec<u8>) {
        self.connection
            .call("native_world_receive", json!([opcode, body]))
            .unwrap();
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_below_the_follow_ups_minimum_level_gets_no_details() {
    let mut stage = stage("quest-follow-up-below-level", FOLLOW_UP_LEVEL);
    stage.set_level(FOLLOW_UP_LEVEL - 1);
    assert_eq!(stage.turn_in(), []);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_at_the_follow_ups_minimum_level_gets_its_details() {
    let mut stage = stage("quest-follow-up-at-level", FOLLOW_UP_LEVEL);
    stage.set_level(FOLLOW_UP_LEVEL);
    assert_eq!(stage.turn_in(), [(stage.giver, FOLLOW_UP)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chain_without_a_level_gap_opens_its_follow_up() {
    let mut stage = stage("quest-follow-up-no-gap", 1);
    assert_eq!(stage.turn_in(), [(stage.giver, FOLLOW_UP)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disabled_follow_up_gets_no_details() {
    let mut stage = stage("quest-follow-up-disabled", 1);
    stage.shard.insert_row(
        "game_quest_acceptance",
        &[("quest_entry", &FOLLOW_UP), ("disabled", &true)],
    );
    assert_eq!(stage.turn_in(), []);
}
