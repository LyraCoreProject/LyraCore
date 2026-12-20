// Quest availability and giver marks against vmangos d9173eca: Player::CanTakeQuest,
// Player::CanSeeStartQuest, WorldSession::GetDialogStatus and GameEventMgr::UpdateEventQuests.
use lyracore_package_delta::{
    fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, SCENARIO_QUESTGIVER_ENTRY},
    packed_spell_effect_id,
};
use lyracore_shared::constants::npc_flags;
use lyracore_shared::spell::taxonomy::{A_MOD_STAT, P_STAT_ID, STAT_STR, T_SELF};
use lyracore_test_support::{ReducerConnection, Standalone};

use super::buy_in_slot::{grant, request};
use super::{enter, fixture};

const FIRST: u32 = 5_113_000;
const SECOND: u32 = 5_113_001;
const EXCLUSIVE_GROUP: i32 = 5_113;
const CMSG_QUESTGIVER_STATUS_QUERY: u32 = 0x182;
const CMSG_QUESTGIVER_QUERY_QUEST: u32 = 0x186;
const SMSG_QUESTGIVER_QUEST_DETAILS: u16 = 0x188;
const CMSG_QUESTGIVER_ACCEPT_QUEST: u32 = 0x189;
const CMSG_QUESTLOG_REMOVE_QUEST: u32 = 0x194;
const CMSG_QUESTGIVER_CHOOSE_REWARD: u32 = 0x18e;
const SMSG_QUESTGIVER_STATUS: u16 = 0x183;
const SMSG_QUESTGIVER_QUEST_INVALID: u16 = 0x18F;
const SMSG_GOSSIP_COMPLETE: u16 = 0x17E;
const DONT_HAVE_REQ: u32 = 0;
const STATUS_NONE: u8 = 0;
const STATUS_UNAVAILABLE: u8 = 1;
const STATUS_CHAT: u8 = 2;
const STATUS_REWARD_REP: u8 = 4;
const STATUS_AVAILABLE: u8 = 5;
const STATUS_REWARD2: u8 = 7;
const START_SPELL: u32 = 5_113_100;

struct Stage {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
    giver: u64,
}

fn stage(name: &str) -> Stage {
    let (shard, guid, _) = fixture(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The seeded chicken and wolf wander into the replies unless the creature cycle stops.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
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
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE creature_entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    let connection = enter(&shard, guid);
    Stage {
        shard,
        connection,
        guid,
        giver,
    }
}

fn offer(stage: &Stage, quest: u32, min_level: u32, quest_level: u32) {
    offer_repeatable(stage, quest, min_level, quest_level, false);
}

fn offer_repeatable(stage: &Stage, quest: u32, min_level: u32, quest_level: u32, repeatable: bool) {
    stage.shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("min_level", &min_level),
            ("quest_level", &quest_level),
            ("title", &"Availability quest"),
            ("zone_or_sort", &12),
            ("repeatable", &repeatable),
        ],
    );
    stage.shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(quest)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &quest),
            ("role", &0),
        ],
    );
}

fn quest_request(stage: &mut Stage, opcode: u32, quest: u32) -> Vec<(u16, Vec<u8>)> {
    let mut body = stage.giver.to_le_bytes().to_vec();
    body.extend(quest.to_le_bytes());
    request(&mut stage.connection, opcode, body)
}

fn accept(stage: &mut Stage, quest: u32) -> Vec<(u16, Vec<u8>)> {
    quest_request(stage, CMSG_QUESTGIVER_ACCEPT_QUEST, quest)
}

fn status(stage: &mut Stage) -> Vec<(u16, Vec<u8>)> {
    request(
        &mut stage.connection,
        CMSG_QUESTGIVER_STATUS_QUERY,
        stage.giver.to_le_bytes().to_vec(),
    )
}

fn status_reply(stage: &Stage, status: u8) -> Vec<(u16, Vec<u8>)> {
    let mut body = stage.giver.to_le_bytes().to_vec();
    body.extend(u32::from(status).to_le_bytes());
    vec![(SMSG_QUESTGIVER_STATUS, body)]
}

fn dont_have_req() -> Vec<(u16, Vec<u8>)> {
    vec![
        (
            SMSG_QUESTGIVER_QUEST_INVALID,
            DONT_HAVE_REQ.to_le_bytes().to_vec(),
        ),
        (SMSG_GOSSIP_COMPLETE, Vec::new()),
    ]
}

fn has_quest(stage: &Stage, quest: u32) -> bool {
    !stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_character_quest WHERE character_guid = {} AND quest_entry = {quest}",
            stage.guid
        ))
        .is_empty()
}

fn accepted(stage: &mut Stage, quest: u32) {
    let replies = accept(stage, quest);
    assert!(
        !replies
            .iter()
            .any(|(opcode, _)| *opcode == SMSG_QUESTGIVER_QUEST_INVALID),
        "{replies:?}"
    );
    assert!(has_quest(stage, quest), "{replies:?}");
}

fn refused(stage: &mut Stage, quest: u32, replies: Vec<(u16, Vec<u8>)>) {
    assert_eq!(accept(stage, quest), replies);
    assert!(!has_quest(stage, quest));
}

fn prerequisite(stage: &Stage, quest: u32, prev_quest: u32, must_be_active: bool) {
    stage.shard.insert_row(
        "game_quest_prerequisite",
        &[
            ("id", &u64::from(quest)),
            ("quest_entry", &quest),
            ("prev_quest_entry", &prev_quest),
            ("must_be_active", &must_be_active),
        ],
    );
}

fn set_level(stage: &Stage, level: u32) {
    stage.shard.assert_call(
        "debug_set_level",
        &[&stage.guid.to_string(), &level.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_seeded_prerequisite_row_holds_the_quest_until_its_predecessor_is_rewarded() {
    let mut stage = stage("quest-availability-next-quest-id");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 1, 1);
    prerequisite(&stage, SECOND, FIRST, false);

    refused(&mut stage, SECOND, dont_have_req());
    accepted(&mut stage, FIRST);
    refused(&mut stage, SECOND, dont_have_req());
    stage.shard.assert_sql(&format!(
        "UPDATE game_character_quest SET rewarded = true WHERE quest_entry = {FIRST}"
    ));
    accepted(&mut stage, SECOND);
}

fn turn_in(stage: &Stage, quest: u32) {
    let relation = u64::from(quest) + 1_000_000_000;
    stage.shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &relation),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &quest),
            ("role", &1),
        ],
    );
    stage.shard.assert_call(
        "debug_turn_in_quest",
        &[
            &stage.guid.to_string(),
            &stage.giver.to_string(),
            &quest.to_string(),
            "0",
        ],
    );
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE id = {relation}"
    ));
}

fn retakes(stage: &Stage) -> usize {
    stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_character_quest_retake WHERE character_guid = {}",
            stage.guid
        ))
        .len()
}

fn repeatable_unlocks_second(stage: &mut Stage) {
    offer_repeatable(stage, FIRST, 1, 1, true);
    offer(stage, SECOND, 1, 1);
    prerequisite(stage, SECOND, FIRST, false);
    accepted(stage, FIRST);
    turn_in(stage, FIRST);
    accepted(stage, FIRST);
    assert_eq!(retakes(stage), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn retaking_a_rewarded_repeatable_quest_keeps_the_quest_it_unlocked() {
    let mut stage = stage("quest-availability-repeatable-retake");
    repeatable_unlocks_second(&mut stage);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, SECOND);
    turn_in(&stage, FIRST);
    assert_eq!(retakes(&stage), 0, "the turn-in holds the reward record");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_retaken_repeatable_quest_keeps_its_reward_record() {
    let mut stage = stage("quest-availability-repeatable-abandon");
    repeatable_unlocks_second(&mut stage);

    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    let rows = stage.shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {FIRST}"
    ));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["rewarded"], "true");
    accepted(&mut stage, SECOND);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_negative_prerequisite_needs_its_quest_in_the_log() {
    let mut stage = stage("quest-availability-active-prerequisite");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 1, 1);
    prerequisite(&stage, SECOND, FIRST, true);

    refused(&mut stage, SECOND, dont_have_req());
    accepted(&mut stage, FIRST);
    accepted(&mut stage, SECOND);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_exclusive_group_lets_a_character_take_one_of_its_quests() {
    let mut stage = stage("quest-availability-exclusive-group");
    for quest in [FIRST, SECOND] {
        offer(&stage, quest, 1, 1);
        stage.shard.insert_row(
            "game_quest_availability",
            &[
                ("quest_entry", &quest),
                ("exclusive_group", &EXCLUSIVE_GROUP),
                ("max_level", &0),
            ],
        );
    }

    accepted(&mut stage, FIRST);
    refused(&mut stage, SECOND, dont_have_req());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_maximum_level_closes_the_quest_one_level_above_it() {
    let mut stage = stage("quest-availability-maximum-level");
    offer(&stage, FIRST, 1, 1);
    stage.shard.insert_row(
        "game_quest_availability",
        &[
            ("quest_entry", &FIRST),
            ("exclusive_group", &0),
            ("max_level", &5),
        ],
    );

    set_level(&stage, 6);
    refused(&mut stage, FIRST, vec![(SMSG_GOSSIP_COMPLETE, Vec::new())]);
    set_level(&stage, 5);
    accepted(&mut stage, FIRST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_of_the_chain_in_the_log_closes_the_quests_after_it() {
    let mut stage = stage("quest-availability-previous-chain");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 1, 1);
    stage.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET next_quest_id = {SECOND} WHERE entry = {FIRST}"
    ));
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));

    accepted(&mut stage, FIRST);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, SECOND, dont_have_req());

    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, SECOND);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rewarded_repeatable_quest_shows_the_blue_mark() {
    let mut stage = stage("quest-availability-repeatable-mark");
    offer_repeatable(&stage, FIRST, 1, 1, true);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));

    accepted(&mut stage, FIRST);
    turn_in(&stage, FIRST);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_REWARD_REP));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_up_to_seven_levels_ahead_shows_the_grey_mark() {
    let mut stage = stage("quest-availability-upcoming");
    set_level(&stage, 10);
    offer(&stage, FIRST, 18, 20);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));

    offer(&stage, SECOND, 13, 15);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_UNAVAILABLE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_five_levels_below_the_character_shows_no_yellow_mark() {
    let mut stage = stage("quest-availability-trivial");
    set_level(&stage, 10);
    offer(&stage, FIRST, 1, 5);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_CHAT));

    offer(&stage, SECOND, 1, 6);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
}

const CHARACTER_FACTION: u32 = 5_113_000;
const GIVER_FACTION: u32 = 5_113_001;

fn set_factions(stage: &Stage, giver_enemy_group: u32) {
    for (id, faction_group, enemy_group) in [
        (CHARACTER_FACTION, 1u32, 0u32),
        (GIVER_FACTION, 0, giver_enemy_group),
    ] {
        stage.shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &id),
                ("faction_group", &faction_group),
                ("enemy_group", &enemy_group),
            ],
        );
    }
    for (guid, template) in [
        (stage.guid, CHARACTER_FACTION),
        (stage.giver, GIVER_FACTION),
    ] {
        stage.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {template} WHERE guid = {guid}"
        ));
    }
}

fn grant_reputation(stage: &Stage, amount: i32) {
    stage.shard.assert_call(
        "debug_grant_reputation",
        &[
            &stage.guid.to_string(),
            &GIVER_FACTION.to_string(),
            &amount.to_string(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hostile_quest_giver_shows_no_mark() {
    let mut stage = stage("quest-availability-hostile");
    offer(&stage, FIRST, 1, 1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));

    set_factions(&stage, 1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reputation_giver_hides_its_mark_only_from_a_hostile_rank() {
    let mut stage = stage("quest-availability-reputation");
    offer(&stage, FIRST, 1, 1);
    set_factions(&stage, 1);
    stage.shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &GIVER_FACTION),
            ("reputation_index", &60),
            ("base_standing", &0),
        ],
    );
    grant_reputation(&stage, -3000);
    stage.shard.assert_sql(&format!(
        "UPDATE game_player_reputation SET at_war = true WHERE character_guid = {}",
        stage.guid
    ));
    assert_eq!(
        status(&mut stage),
        status_reply(&stage, STATUS_AVAILABLE),
        "an Unfriendly rank at war is not hostile"
    );

    grant_reputation(&stage, -1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
}

const REQUIRED_FACTION: u32 = 5_113_002;
const FRIENDLY: i32 = 3000;
const HONORED: i32 = 9000;
const COOKING: u32 = 185;

fn require(stage: &Stage, quest: u32, columns: &str) {
    stage.shard.assert_sql(&format!(
        "UPDATE game_quest_template SET {columns} WHERE entry = {quest}"
    ));
}

fn reputation_quest(stage: &Stage, columns: &str, base_standing: i32) {
    offer(stage, FIRST, 1, 1);
    require(stage, FIRST, columns);
    stage.shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &REQUIRED_FACTION),
            ("reputation_index", &61),
            ("base_standing", &base_standing),
        ],
    );
}

fn gain_required_reputation(stage: &Stage, amount: i32) {
    stage.shard.assert_call(
        "debug_grant_reputation",
        &[
            &stage.guid.to_string(),
            &REQUIRED_FACTION.to_string(),
            &amount.to_string(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_minimum_reputation_quest_opens_at_friendly() {
    let mut stage = stage("quest-availability-minimum-reputation");
    reputation_quest(
        &stage,
        &format!(
            "required_min_rep_faction = {REQUIRED_FACTION}, required_min_rep_value = {FRIENDLY}"
        ),
        FRIENDLY - 1,
    );

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, dont_have_req());
    gain_required_reputation(&stage, 1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, FIRST);
}

// Cenarion Circle's Faction.dbc slots: a Night Elf or Tauren Druid starts at 2000.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tauren_druid_needs_only_1000_more_for_a_friendly_cenarion_circle_quest() {
    let mut stage = stage("quest-availability-druid-base-reputation");
    offer(&stage, FIRST, 1, 1);
    require(
        &stage,
        FIRST,
        &format!(
            "required_min_rep_faction = {REQUIRED_FACTION}, required_min_rep_value = {FRIENDLY}"
        ),
    );
    stage.shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &REQUIRED_FACTION),
            ("reputation_index", &61),
            ("base_standing", &0),
            ("base_race_mask_1", &255),
            ("base_class_mask_1", &479),
            ("base_standing_2", &2000),
            ("base_race_mask_2", &40),
            ("base_class_mask_2", &1024),
        ],
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_character SET race = 6, class = 11 WHERE guid = {}",
        stage.guid
    ));

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    gain_required_reputation(&stage, 999);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    gain_required_reputation(&stage, 1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, FIRST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_maximum_reputation_quest_closes_at_its_cap() {
    let mut stage = stage("quest-availability-maximum-reputation");
    reputation_quest(
        &stage,
        &format!(
            "required_max_rep_faction = {REQUIRED_FACTION}, required_max_rep_value = {HONORED}"
        ),
        HONORED,
    );

    assert_eq!(
        status(&mut stage),
        status_reply(&stage, STATUS_NONE),
        "with no stored standing the faction's base standing counts"
    );
    refused(&mut stage, FIRST, dont_have_req());
    gain_required_reputation(&stage, -1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, FIRST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_skill_quest_is_refused_below_its_skill_value() {
    let mut stage = stage("quest-availability-skill");
    offer(&stage, FIRST, 1, 1);
    require(
        &stage,
        FIRST,
        &format!("required_skill = {COOKING}, required_skill_value = 50"),
    );
    stage.shard.assert_call(
        "debug_learn_profession",
        &[&stage.guid.to_string(), &COOKING.to_string(), "75"],
    );

    set_cooking(&stage, 49);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, dont_have_req());
    set_cooking(&stage, 50);
    accepted(&mut stage, FIRST);
}

fn set_cooking(stage: &Stage, value: u32) {
    stage.shard.assert_sql(&format!(
        "UPDATE game_player_skill SET current = {value} WHERE character_guid = {} AND skill_line = {COOKING}",
        stage.guid
    ));
}

const FESTIVAL: u32 = 5_113_100;

/// Ties `quest` to a scripted Game Event, which stays stopped until an Operator starts it.
fn festival_quest(stage: &Stage, quest: u32) {
    stage.shard.insert_row(
        "game_event",
        &[
            ("event_entry", &FESTIVAL),
            ("start_secs", &0i64),
            ("end_secs", &i64::from(i32::MAX)),
            ("occurrence_mins", &525_600u32),
            ("length_mins", &1_440u32),
            ("scripted", &true),
            ("disabled", &false),
            ("description", &"Fixture festival"),
        ],
    );
    stage.shard.insert_row(
        "game_event_quest",
        &[("quest_entry", &quest), ("event_entry", &FESTIVAL)],
    );
}

fn festival(stage: &Stage, reducer: &str) {
    stage.shard.assert_call(reducer, &[&FESTIVAL.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_quest_is_offered_only_while_its_event_runs() {
    let mut stage = stage("quest-availability-event");
    offer(&stage, FIRST, 1, 1);
    festival_quest(&stage, FIRST);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, vec![(SMSG_GOSSIP_COMPLETE, Vec::new())]);

    festival(&stage, "debug_event_start");
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, FIRST);
}

// vmangos GetDialogStatus hides an inactive quest from its ender; CanRewardQuest does not check it.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_accepted_event_quest_stays_in_the_log_and_rewards_when_its_event_ends() {
    let mut stage = stage("quest-availability-event-end");
    offer(&stage, FIRST, 1, 1);
    stage.shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &(u64::from(FIRST) + 1_000_000_000)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &FIRST),
            ("role", &1),
        ],
    );
    festival_quest(&stage, FIRST);
    festival(&stage, "debug_event_start");
    accepted(&mut stage, FIRST);

    festival(&stage, "debug_event_stop");

    assert!(has_quest(&stage, FIRST));
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    let mut body = stage.giver.to_le_bytes().to_vec();
    body.extend(FIRST.to_le_bytes());
    body.extend(0u32.to_le_bytes());
    request(&mut stage.connection, CMSG_QUESTGIVER_CHOOSE_REWARD, body);
    let rows = stage.shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {FIRST}"
    ));
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["rewarded"], "true");
}

fn acceptance_row(
    stage: &Stage,
    quest: u32,
    auto_complete: bool,
    start_spell: u32,
    breadcrumb_for: u32,
) {
    stage.shard.insert_row(
        "game_quest_acceptance",
        &[
            ("quest_entry", &quest),
            ("auto_complete", &auto_complete),
            ("start_spell", &start_spell),
            ("breadcrumb_for", &breadcrumb_for),
        ],
    );
}

fn breadcrumb_pair(stage: &Stage) {
    offer(stage, FIRST, 1, 1);
    offer(stage, SECOND, 1, 1);
    acceptance_row(stage, FIRST, false, 0, SECOND);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_breadcrumb_requires_a_present_active_target() {
    let mut stage = stage("quest-breadcrumb-unavailable-target");
    offer(&stage, FIRST, 1, 1);
    acceptance_row(&stage, FIRST, false, 0, SECOND);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, dont_have_req());

    offer(&stage, SECOND, 1, 1);
    disable_quest(&stage, SECOND);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, dont_have_req());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_breadcrumb_is_hidden_and_refused_once_its_target_is_taken() {
    let mut stage = stage("quest-breadcrumb-target-taken");
    breadcrumb_pair(&stage);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));

    accepted(&mut stage, SECOND);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    refused(&mut stage, FIRST, dont_have_req());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_target_is_refused_while_its_breadcrumb_is_unrewarded_in_the_log() {
    let mut stage = stage("quest-breadcrumb-in-log");
    breadcrumb_pair(&stage);

    accepted(&mut stage, FIRST);
    refused(&mut stage, SECOND, dont_have_req());
    turn_in(&stage, FIRST);

    accepted(&mut stage, SECOND);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_breadcrumb_waits_until_its_target_can_be_taken() {
    let mut stage = stage("quest-breadcrumb-target-level");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 5, 5);
    acceptance_row(&stage, FIRST, false, 0, SECOND);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_UNAVAILABLE));
    refused(&mut stage, FIRST, dont_have_req());

    set_level(&stage, 5);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    accepted(&mut stage, FIRST);
}

fn end_relation(stage: &Stage, quest: u32) {
    stage.shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &(u64::from(quest) + 1_000_000_000)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &quest),
            ("role", &1),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auto_complete_quest_shows_the_blue_mark_before_it_is_taken() {
    let mut stage = stage("quest-auto-complete-start-mark");
    offer(&stage, FIRST, 1, 1);
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));

    acceptance_row(&stage, FIRST, true, 0, 0);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_REWARD_REP));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_untaken_auto_complete_quest_marks_its_ender_as_complete() {
    let mut stage = stage("quest-auto-complete-end-mark");
    offer(&stage, FIRST, 1, 1);
    acceptance_row(&stage, FIRST, true, 0, 0);
    end_relation(&stage, FIRST);

    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_REWARD2));
}

fn start_spell_fixture(stage: &Stage) {
    stage.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &START_SPELL),
            ("name", &"Quest start spell fixture"),
            ("school_mask", &1),
            ("range_yd", &30),
            ("duration_ms", &60_000),
            ("spell_level", &1),
        ],
    );
    stage.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(START_SPELL, 0)),
            ("spell_id", &START_SPELL),
            ("effect_index", &0u8),
            ("kind", &A_MOD_STAT),
            ("base_points", &5),
            ("target", &T_SELF),
            ("trigger_spell", &0),
            ("p_0", &i32::from(STAT_STR)),
            ("p_0_kind", &P_STAT_ID),
        ],
    );
}

fn start_spell_casters(stage: &Stage) -> Vec<String> {
    stage
        .shard
        .query_rows(&format!(
            "SELECT caster_guid FROM game_aura WHERE target_guid = {} AND spell_id = {START_SPELL}",
            stage.guid
        ))
        .into_iter()
        .map(|row| row["caster_guid"].clone())
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_a_quest_casts_its_start_spell_on_the_character() {
    let mut stage = stage("quest-start-spell");
    offer(&stage, FIRST, 1, 1);
    acceptance_row(&stage, FIRST, false, START_SPELL, 0);
    start_spell_fixture(&stage);
    assert!(start_spell_casters(&stage).is_empty());

    let replies = accept(&mut stage, FIRST);
    assert!(has_quest(&stage, FIRST));
    assert!(!replies.iter().any(|p| p.0 == SMSG_QUESTGIVER_QUEST_INVALID));
    let close = replies
        .iter()
        .position(|p| p.0 == SMSG_GOSSIP_COMPLETE)
        .unwrap();
    let duration = replies.iter().position(|p| p.0 == 0x0137).unwrap();
    use lyracore_protocol::codec::update_mask::{idx::QUEST_LOG_SLOTS, quest_log_field};
    let log = replies
        .iter()
        .position(|(opcode, body)| {
            super::properties::updates(*opcode, body)
                .unwrap()
                .iter()
                .any(|update| {
                    update.guid == stage.guid
                        && (0..QUEST_LOG_SLOTS).any(|slot| {
                            update.fields.get(&quest_log_field(slot, 0)) == Some(&FIRST)
                        })
                })
        })
        .unwrap();
    assert!(close < log && log < duration, "{replies:?}");

    assert_eq!(start_spell_casters(&stage), [stage.guid.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_accept_casts_no_start_spell() {
    let mut stage = stage("quest-start-spell-refused");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 1, 1);
    acceptance_row(&stage, FIRST, false, START_SPELL, 0);
    prerequisite(&stage, FIRST, SECOND, false);
    start_spell_fixture(&stage);

    refused(&mut stage, FIRST, dont_have_req());

    assert!(start_spell_casters(&stage).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_empty_giver_replies_but_a_missing_giver_is_silent() {
    let mut stage = stage("quest-missing-giver");
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_NONE));
    stage.giver = lyracore_shared::guid::creature(SCENARIO_QUESTGIVER_ENTRY, 0xFF_FFFF);
    assert!(status(&mut stage).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_queries_resolve_the_giver_in_the_characters_instance_without_a_range_check() {
    let mut stage = stage("quest-query-instance");
    offer(&stage, FIRST, 1, 1);
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 5000 WHERE guid = {}",
        stage.giver
    ));
    assert_eq!(status(&mut stage), status_reply(&stage, STATUS_AVAILABLE));
    let details = quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST);
    assert_eq!(details[0].0, SMSG_QUESTGIVER_QUEST_DETAILS);

    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 99 WHERE guid = {}",
        stage.giver
    ));
    assert!(status(&mut stage).is_empty());
    assert_eq!(
        quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST),
        [(SMSG_GOSSIP_COMPLETE, Vec::new())]
    );
}

fn item_offer(name: &str) -> Stage {
    let mut stage = stage(name);
    offer(&stage, FIRST, 1, 1);
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {}",
        stage.guid
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET start_quest = {FIRST} WHERE entry = {FIXTURE_BLADE}"
    ));
    stage.giver = grant(&stage.shard, stage.guid, FIXTURE_BLADE, 1, 23);
    stage
}

fn starter_present(stage: &Stage) -> bool {
    !stage
        .shard
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE guid = {}",
            stage.giver
        ))
        .is_empty()
}

fn disable_quest(stage: &Stage, quest: u32) {
    stage.shard.insert_row(
        "game_quest_acceptance",
        &[("quest_entry", &quest), ("disabled", &true)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disabled_item_quest_shows_details_but_keeps_its_starter() {
    let mut stage = item_offer("quest-disabled-item-starter");
    disable_quest(&stage, FIRST);
    let details = quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST);
    assert_eq!(details[0].0, SMSG_QUESTGIVER_QUEST_DETAILS);
    refused(&mut stage, FIRST, vec![(SMSG_GOSSIP_COMPLETE, Vec::new())]);
    assert!(starter_present(&stage));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_giver_lookup_finds_bank_bag_contents_but_skips_the_mounted_bag() {
    let mut stage = stage("quest-bank-bag-starter");
    offer(&stage, FIRST, 1, 1);
    let (bag, starter) =
        super::buy_in_slot::grant_in_bank_bag(&stage.shard, stage.guid, FIXTURE_BLADE, 1);
    for entry in [FIXTURE_BLADE, super::buy_in_slot::BANK_BAG] {
        stage.shard.assert_sql(&format!(
            "UPDATE game_item_template SET start_quest = {FIRST} WHERE entry = {entry}"
        ));
    }
    stage.giver = bag;
    assert_eq!(
        quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST),
        [(SMSG_GOSSIP_COMPLETE, Vec::new())]
    );
    refused(&mut stage, FIRST, vec![(SMSG_GOSSIP_COMPLETE, Vec::new())]);
    assert!(starter_present(&stage));

    stage.giver = starter;
    let details = quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST);
    assert_eq!(details[0].0, SMSG_QUESTGIVER_QUEST_DETAILS);
    accepted(&mut stage, FIRST);
    assert!(!starter_present(&stage));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_successful_accept_consumes_the_selected_starter() {
    let mut stage = item_offer("quest-consume-starter");
    let other = stage.giver;
    stage.giver = grant(&stage.shard, stage.guid, FIXTURE_BLADE, 1, 24);
    let details = quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST);
    assert_eq!(details[0].0, SMSG_QUESTGIVER_QUEST_DETAILS);
    require(&stage, FIRST, "min_level = 60");
    refused(&mut stage, FIRST, dont_have_req());
    assert!(starter_present(&stage));

    require(&stage, FIRST, "min_level = 1");
    accepted(&mut stage, FIRST);
    assert!(!starter_present(&stage));
    assert_eq!(
        quest_request(&mut stage, CMSG_QUESTGIVER_QUERY_QUEST, FIRST),
        [(SMSG_GOSSIP_COMPLETE, Vec::new())]
    );
    stage.giver = other;
    assert!(starter_present(&stage));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_keeps_its_starter_when_it_is_the_source_or_a_required_item() {
    let mut source = item_offer("quest-starter-source");
    require(
        &source,
        FIRST,
        &format!("src_item = {FIXTURE_BLADE}, src_item_count = 1"),
    );
    accepted(&mut source, FIRST);
    assert!(starter_present(&source));
    drop(source);

    let mut required = item_offer("quest-starter-objective");
    required.shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &u64::from(FIRST)),
            ("quest_entry", &FIRST),
            ("obj_index", &0),
            ("kind", &1),
            ("target_entry", &FIXTURE_BLADE),
            ("required_count", &1),
        ],
    );
    accepted(&mut required, FIRST);
    assert!(starter_present(&required));
}

fn assert_list_greeting(stage: &mut Stage, title: &str, delay: u32, emote: u32) {
    let replies = request(
        &mut stage.connection,
        0x184,
        stage.giver.to_le_bytes().to_vec(),
    );
    let (_, body) = replies.iter().find(|(opcode, _)| *opcode == 0x185).unwrap();
    let mut header = stage.giver.to_le_bytes().to_vec();
    header.extend(title.as_bytes());
    header.push(0);
    header.extend(delay.to_le_bytes());
    header.extend(emote.to_le_bytes());
    header.push(2);
    assert!(body.starts_with(&header), "{body:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_lists_prefer_the_givers_greeting_to_the_first_gossip_broadcast() {
    let mut stage = stage("quest-list-greeting");
    offer(&stage, FIRST, 1, 1);
    offer(&stage, SECOND, 1, 1);
    assert_list_greeting(&mut stage, "", 0, 0);
    stage.shard.insert_row(
        "game_gossip_menu",
        &[("entry", &SCENARIO_QUESTGIVER_ENTRY), ("text_id", &FIRST)],
    );
    stage.shard.insert_row(
        "game_npc_text_slot",
        &[
            ("id", &FIRST),
            ("text_id", &FIRST),
            ("slot_index", &0),
            ("text_male", &"Welcome"),
            ("emote_delay_1", &300),
            ("emote_id_1", &5),
        ],
    );
    assert_list_greeting(&mut stage, "Welcome", 300, 5);
    for (object, title) in [(true, "Object"), (false, "Hello $c")] {
        let id = lyracore_shared::quest::greeting_id(SCENARIO_QUESTGIVER_ENTRY, object);
        stage.shard.insert_row(
            "game_quest_greeting",
            &[
                ("id", &id),
                ("title", &title),
                ("emote_delay", &250),
                ("emote", &1),
            ],
        );
    }
    assert_list_greeting(&mut stage, "Hello $c", 250, 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_beached_object_grants_one_fresh_copy_even_when_the_source_item_is_owned() {
    let mut stage = stage("quest-beached-source");
    stage.shard.insert_row(
        "game_item_template",
        &[("entry", &12289), ("max_stack", &1)],
    );
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {}",
        stage.guid
    ));
    for (entry, quest, copies) in [(176190u32, 4722, 1), (176196, 4727, 2), (176191, 4732, 2)] {
        if quest == 4732 {
            // The two existing copies satisfy the source requirement even with a full backpack.
            for slot in 25..39 {
                grant(&stage.shard, stage.guid, FIXTURE_BLADE, 1, slot);
            }
        }
        offer(&stage, quest, 1, 1);
        require(&stage, quest, "src_item = 12289, src_item_count = 1");
        stage.shard.insert_row(
            "game_gameobject_template",
            &[("entry", &entry), ("type_id", &2), ("display_id", &1)],
        );
        stage.shard.assert_call(
            "debug_spawn_gameobject_at_feet",
            &[&stage.guid.to_string(), &entry.to_string(), "1"],
        );
        stage.shard.insert_row(
            "game_gameobject_quest",
            &[
                ("id", &entry),
                ("go_entry", &entry),
                ("quest_entry", &quest),
                ("role", &0),
            ],
        );
        stage.giver = lyracore_package_delta::packed_gameobject_spawn_guid(entry);
        accepted(&mut stage, quest);
        let items = stage.shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = 12289",
            stage.guid
        ));
        assert_eq!(items.len(), copies);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_keeps_the_starter_when_it_is_the_source_item() {
    let mut stage = item_offer("quest-abandon-starter");
    require(
        &stage,
        FIRST,
        &format!("src_item = {FIXTURE_BLADE}, src_item_count = 1"),
    );
    accepted(&mut stage, FIRST);
    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert!(!has_quest(&stage, FIRST));
    assert!(starter_present(&stage));
    accepted(&mut stage, FIRST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flying_character_can_move_and_abandon_a_quest() {
    const CMSG_QUESTLOG_SWAP_QUEST: u32 = 0x193;
    let mut stage = stage("quest-log-flight");
    offer(&stage, FIRST, 1, 1);
    accepted(&mut stage, FIRST);
    stage.shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &stage.guid),
            ("path_id", &5090102),
            ("source_node_id", &5090100),
            ("destination_node_id", &5090101),
            ("mount_display_id", &1147),
            ("fare", &25),
            ("started_micros", &1_800_000_000_000_000i64),
        ],
    );
    request(&mut stage.connection, CMSG_QUESTLOG_SWAP_QUEST, vec![0, 3]);
    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert!(has_quest(&stage, FIRST));
    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![3]);
    assert!(!has_quest(&stage, FIRST));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_a_pvp_quest_flags_the_character_and_starts_the_countdown() {
    use lyracore_shared::constants::unit_flags;
    let mut stage = stage("quest-pvp-accept");
    offer(&stage, FIRST, 60, 60);
    require(&stage, FIRST, "quest_type = 41");
    let flagged = |stage: &Stage| {
        let entity = stage.shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
            stage.guid
        ));
        entity[0]["unit_flags"].parse::<u32>().unwrap() & unit_flags::PVP != 0
    };
    refused(&mut stage, FIRST, dont_have_req());
    assert!(!flagged(&stage));
    require(&stage, FIRST, "min_level = 1");
    accepted(&mut stage, FIRST);
    assert!(flagged(&stage));
    assert_eq!(
        stage
            .shard
            .query_rows(&format!(
                "SELECT scheduled_id FROM game_pvp_flag_timer WHERE character_guid = {}",
                stage.guid
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_replaces_a_different_source_item_with_the_consumed_starter() {
    let mut stage = item_offer("quest-abandon-restore-starter");
    require(
        &stage,
        FIRST,
        &format!("src_item = {FIXTURE_JERKY}, src_item_count = 1"),
    );
    accepted(&mut stage, FIRST);
    assert!(!starter_present(&stage));
    let only_item = |stage: &Stage| {
        let items = stage.shard.query_rows(&format!(
            "SELECT entry FROM game_item_instance WHERE owner_guid = {}",
            stage.guid
        ));
        assert_eq!(items.len(), 1);
        items[0]["entry"].parse::<u32>().unwrap()
    };
    assert_eq!(only_item(&stage), FIXTURE_JERKY);
    request(&mut stage.connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert!(!has_quest(&stage, FIRST));
    assert_eq!(only_item(&stage), FIXTURE_BLADE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn source_item_requires_room_before_accept_then_reuses_the_starter_slot() {
    const DESTROY: u16 = 0xaa;
    const PUSH: u16 = 0x166;
    const FAILED: u16 = 0x192;
    let mut stage = item_offer("quest-starter-slot");
    require(
        &stage,
        FIRST,
        &format!("src_item = {FIXTURE_JERKY}, src_item_count = 1"),
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    stage.shard.assert_call(
        "debug_grant_item",
        &[&stage.guid.to_string(), &FIXTURE_BLADE.to_string(), "15"],
    );
    let refused = accept(&mut stage, FIRST);
    assert!(refused.iter().any(|p| p.0 == FAILED), "{refused:?}");
    assert!(!has_quest(&stage, FIRST));
    assert!(starter_present(&stage));
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {} AND slot = 38",
        stage.guid
    ));
    let packets = accept(&mut stage, FIRST);
    assert!(has_quest(&stage, FIRST));
    assert!(!starter_present(&stage));
    assert_eq!(
        packets
            .iter()
            .map(|p| p.0)
            .filter(|&op| matches!(op, DESTROY | PUSH))
            .collect::<Vec<_>>(),
        [DESTROY, PUSH]
    );
    let source = stage.shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_JERKY}",
        stage.guid
    ));
    assert_eq!(source.len(), 1);
    assert_eq!(source[0]["slot"], "23");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_the_badge_quest_clears_its_activation_for_the_quest_taker() {
    let mut stage = stage("quest-badge");
    let entry = 21042u32;
    let quest = 1252u32;
    offer(&stage, quest, 1, 1);
    require(
        &stage,
        quest,
        &format!("src_item = {FIXTURE_JERKY}, src_item_count = 1"),
    );
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {} AND entry = {FIXTURE_JERKY}",
        stage.guid
    ));
    stage.shard.insert_row(
        "game_gameobject_quest",
        &[
            ("id", &entry),
            ("go_entry", &entry),
            ("quest_entry", &quest),
            ("role", &0),
        ],
    );
    stage.shard.insert_row(
        "game_gameobject_template",
        &[("entry", &entry), ("type_id", &2), ("display_id", &1)],
    );
    stage.shard.assert_call(
        "debug_spawn_gameobject_at_feet",
        &[&stage.guid.to_string(), &entry.to_string(), "1"],
    );
    stage.giver =
        lyracore_package_delta::packed_gameobject_spawn_guid(entry) | (u64::from(entry) << 24);
    let replies = accept(&mut stage, quest);
    assert!(has_quest(&stage, quest), "{replies:?}");
    let refresh =
        lyracore_protocol::codec::build_gameobject_activation_values(stage.giver, 100, false);
    let activation = replies.iter().position(|p| p == &refresh).unwrap();
    let create = replies
        .iter()
        .position(|p| p.0 == 169 && matches!(p.1.get(5), Some(2 | 3)))
        .unwrap();
    let push = replies.iter().position(|p| p.0 == 358).unwrap();
    let close = replies
        .iter()
        .position(|p| p.0 == SMSG_GOSSIP_COMPLETE)
        .unwrap();
    let log = replies
        .iter()
        .position(|p| {
            p.0 == 169
                && lyracore_protocol::codec::values_mask::parse_values_updates(&p.1)
                    .iter()
                    .any(|u| {
                        u.guid == stage.guid && u.fields.iter().any(|(_, value)| *value == quest)
                    })
        })
        .unwrap();
    assert!(
        activation < create && create < push && push < close && close < log,
        "{replies:?}"
    );
}
