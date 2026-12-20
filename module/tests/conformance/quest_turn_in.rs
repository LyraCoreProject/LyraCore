// Behavior checks for quest_reward, quest_completion, quest_offers and quest_progress against
// vmangos d9173eca, src/game/Handlers/QuestHandler.cpp and Player::RewardQuest.
use lyracore_package_delta::fixture_ids::{
    FIXTURE_BLADE, FIXTURE_JERKY, FIXTURE_REINS, SCENARIO_QUESTGIVER_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_shared::constants::npc_flags;
use lyracore_shared::spell::taxonomy::{A_FLAG, T_SELF};
use lyracore_test_support::{ReducerConnection, Standalone};
use serde_json::json;
use std::collections::BTreeMap;

use super::buy_in_slot::{delivered, grant, inventory, request};
use super::quest_reward_spell::buff;
use super::{enter, fixture};

const QUEST: u32 = 5_091_200;
const OBJECTIVE_QUEST: u32 = 5_091_201;
const UNRELATED_QUEST: u32 = 5_091_202;
const WORN_ITEM_QUEST: u32 = 5_091_203;
const ABANDON_QUEST: u32 = 5_091_204;
const AUTO_QUEST: u32 = 5_091_205;
const FAILED_QUEST: u32 = 5_091_206;
const KILL_QUEST: u32 = 5_091_207;
// The Aura of a creature the living cannot see.
const CREATURE_GHOST_AURA: u32 = 9036;
const WORN_ITEM_STAMINA: u32 = 20;
// Spell.dbc SPELL_AURA_FEIGN_DEATH.
const AURA_FEIGN_DEATH: i32 = 66;
const FEIGN_SPELL: u32 = 5_091_250;
const REQUIRED_COUNT: u32 = 5;
const CHOICE_COUNT: u32 = 2;

const CMSG_QUESTGIVER_HELLO: u32 = 0x184;
const CMSG_QUESTGIVER_COMPLETE_QUEST: u32 = 0x18A;
const CMSG_QUESTGIVER_REQUEST_REWARD: u32 = 0x18C;
const CMSG_QUESTGIVER_CHOOSE_REWARD: u32 = 0x18E;
const CMSG_QUESTLOG_REMOVE_QUEST: u32 = 0x194;
const SMSG_QUESTGIVER_REQUEST_ITEMS: u16 = 0x18B;
const SMSG_QUESTGIVER_OFFER_REWARD: u16 = 0x18D;
const SMSG_ITEM_PUSH_RESULT: u16 = 0x166;
const SMSG_LOG_XPGAIN: u16 = 0x1D0;
const SMSG_LEVELUP_INFO: u16 = 0x1D4;
const SMSG_QUESTGIVER_QUEST_COMPLETE: u16 = 0x191;
const SMSG_QUESTGIVER_QUEST_FAILED: u16 = 0x192;
const SMSG_SET_FACTION_VISIBLE: u16 = 0x123;
const SMSG_SET_FACTION_STANDING: u16 = 0x124;
const CMSG_GOSSIP_HELLO: u32 = 0x17B;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x112;
const SMSG_QUESTGIVER_QUEST_INVALID: u16 = 0x18F;
const NOT_ENOUGH_MONEY_REASON: u32 = 22;
const EQUIP_ERR_ITEM_NOT_FOUND: u8 = 0x17;
const EQUIP_ERR_INVENTORY_FULL: u8 = 0x32;
const SMSG_UPDATE_OBJECT: u16 = 0xA9;
const PLAYER_XP: u16 = 716;
const PLAYER_NEXT_LEVEL_XP: u16 = 717;
const PLAYER_QUEST_LOG_1_1: u16 = 198;
const PLAYER_QUEST_LOG_1_2: u16 = 199;
const PLAYER_QUEST_LOG_1_3: u16 = 200;
const QUEST_STATE_COMPLETE: u32 = 1;
const FACTION: u32 = 72;
const INVENTORY_FULL_REASON: u32 = 4;
const DUPLICATE_ITEM_REASON: u32 = 17;
const QUEST_COST: u32 = 500;
const QUEST_XP: u32 = 110;
const BACKPACK_SLOTS: u32 = 16;

fn stage(name: &str) -> (Standalone, ReducerConnection, u64, u64) {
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
    seed_quest(&shard, QUEST, 0, true);
    seed_quest(&shard, OBJECTIVE_QUEST, FIXTURE_REINS, true);
    seed_quest(&shard, UNRELATED_QUEST, 0, false);
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    connection.drain_packets();
    (shard, connection, guid, giver)
}

fn seed_quest(shard: &Standalone, quest: u32, required_item: u32, giver_ends_it: bool) {
    let id = u64::from(quest);
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("quest_level", &2),
            ("title", &"Turn-in quest"),
            ("reward_xp", &QUEST_XP),
            ("zone_or_sort", &12),
            ("repeatable", &false),
        ],
    );
    shard.insert_row(
        "game_quest_text",
        &[
            ("quest_entry", &quest),
            ("details", &"Details."),
            ("objectives", &"Objectives."),
            ("offer_reward_text", &"Reward."),
            ("request_items_text", &"Request."),
        ],
    );
    shard.insert_row(
        "game_quest_flags",
        &[("quest_entry", &quest), ("flags", &8)],
    );
    shard.insert_row(
        "game_quest_emote",
        &[
            ("quest_entry", &quest),
            ("incomplete_emote", &6),
            ("complete_emote", &1),
            ("offer_reward_emote_1", &2),
            ("offer_reward_emote_2", &0),
            ("offer_reward_emote_3", &0),
            ("offer_reward_emote_4", &0),
            ("offer_reward_delay_1", &0),
            ("offer_reward_delay_2", &0),
            ("offer_reward_delay_3", &0),
            ("offer_reward_delay_4", &0),
        ],
    );
    shard.insert_rows(
        "game_quest_reward_choice",
        &[
            &[
                ("id", &(id * 2)),
                ("quest_entry", &quest),
                ("choice_index", &0),
                ("item_entry", &FIXTURE_BLADE),
                ("count", &1),
            ],
            &[
                ("id", &(id * 2 + 1)),
                ("quest_entry", &quest),
                ("choice_index", &1),
                ("item_entry", &FIXTURE_REINS),
                ("count", &CHOICE_COUNT),
            ],
        ],
    );
    if giver_ends_it {
        shard.insert_row(
            "game_creature_quest",
            &[
                ("id", &id),
                ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
                ("quest_entry", &quest),
                ("role", &1),
            ],
        );
    }
    if required_item != 0 {
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &id),
                ("quest_entry", &quest),
                ("obj_index", &0),
                ("kind", &1),
                ("target_entry", &required_item),
                ("required_count", &REQUIRED_COUNT),
            ],
        );
    }
}

fn grant_quest(shard: &Standalone, guid: u64, quest: u32) {
    shard.assert_call(
        "debug_grant_quest",
        &[&guid.to_string(), &quest.to_string()],
    );
}

fn quest_request(
    connection: &mut ReducerConnection,
    opcode: u32,
    giver: u64,
    quest: u32,
    reward: Option<u32>,
) -> Vec<(u16, Vec<u8>)> {
    let mut body = giver.to_le_bytes().to_vec();
    body.extend(quest.to_le_bytes());
    body.extend(reward.map(u32::to_le_bytes).into_iter().flatten());
    request(connection, opcode, body)
}

fn hello(connection: &mut ReducerConnection, giver: u64) -> Vec<(u16, Vec<u8>)> {
    request(
        connection,
        CMSG_QUESTGIVER_HELLO,
        giver.to_le_bytes().to_vec(),
    )
}

fn only_ends(shard: &Standalone, quest: u32) {
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE quest_entry != {quest}"
    ));
}

fn completable(request_tail: &[u8]) -> u32 {
    let items = word(request_tail, 16) as usize;
    word(request_tail, 24 + 12 * items)
}

fn pushed_items(replies: &[(u16, Vec<u8>)]) -> Vec<u32> {
    let mut items: Vec<u32> = replies
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_ITEM_PUSH_RESULT)
        .map(|(_, body)| word(body, 25))
        .collect();
    items.dedup();
    items
}

fn opcodes(packets: &[(u16, Vec<u8>)]) -> Vec<u16> {
    packets.iter().map(|(opcode, _)| *opcode).collect()
}

fn word(body: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(body[offset..offset + 4].try_into().unwrap())
}

// Request-items body after the guid, quest id and the title and text strings.
fn after_request_strings(body: &[u8]) -> &[u8] {
    let mut rest = &body[12..];
    for _ in 0..2 {
        let end = rest.iter().position(|byte| *byte == 0).unwrap();
        rest = &rest[end + 1..];
    }
    rest
}

fn entries(shard: &Standalone, guid: u64) -> Vec<(String, String)> {
    inventory(shard, guid)
        .iter()
        .map(|row| (row["entry"].clone(), row["stack_count"].clone()))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_second_choice_is_the_only_choice_reward_and_its_push_hides_from_chat() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-second-choice");
    grant_quest(&shard, guid, QUEST);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(1),
    );

    let granted = entries(&shard, guid);
    assert!(granted
        .iter()
        .all(|(entry, _)| *entry == FIXTURE_REINS.to_string()));
    assert_eq!(
        granted
            .iter()
            .map(|(_, count)| count.parse::<u32>().unwrap())
            .sum::<u32>(),
        CHOICE_COUNT
    );
    let push = &replies
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_ITEM_PUSH_RESULT)
        .expect("the reward item push")
        .1;
    assert_eq!(word(push, 8), 1, "received from an NPC");
    assert_eq!(word(push, 16), 0, "no chat line for a quest reward");
    assert_eq!(word(push, 25), FIXTURE_REINS);
    let mut announced = opcodes(&replies);
    announced.retain(|opcode| {
        [
            SMSG_ITEM_PUSH_RESULT,
            SMSG_LOG_XPGAIN,
            SMSG_QUESTGIVER_QUEST_COMPLETE,
        ]
        .contains(opcode)
    });
    announced.dedup();
    assert_eq!(
        announced,
        [
            SMSG_ITEM_PUSH_RESULT,
            SMSG_LOG_XPGAIN,
            SMSG_QUESTGIVER_QUEST_COMPLETE
        ],
        "items, XP gain, then the completion popup"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_turn_in_re_offers_the_reward_only_to_a_giver_that_ends_the_quest() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-refused");
    grant_quest(&shard, guid, QUEST);
    grant_quest(&shard, guid, UNRELATED_QUEST);

    let beyond_the_choices = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(6),
    );
    assert!(beyond_the_choices.is_empty());
    let rewarded = shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {QUEST}"
    ));
    assert_eq!(rewarded[0]["rewarded"], "false");

    let not_ended_here = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        UNRELATED_QUEST,
        Some(0),
    );
    assert!(not_ended_here.is_empty());

    quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    );
    let repeated = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    );
    assert_eq!(opcodes(&repeated), [SMSG_QUESTGIVER_OFFER_REWARD]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_with_items_shows_the_request_window_until_the_items_are_handed_in() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-request-items");
    grant_quest(&shard, guid, OBJECTIVE_QUEST);

    let incomplete = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert_eq!(opcodes(&incomplete), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    let tail = after_request_strings(&incomplete[0].1);
    assert_eq!(word(tail, 4), 6, "incomplete emote");
    assert_eq!(word(tail, 16), 1, "one required item");
    assert_eq!(word(tail, 20), FIXTURE_REINS);
    assert_eq!(word(tail, 24), REQUIRED_COUNT);
    assert_eq!(word(tail, 32 + 4), 0, "not completable");
    assert!(quest_request(
        &mut connection,
        CMSG_QUESTGIVER_REQUEST_REWARD,
        giver,
        OBJECTIVE_QUEST,
        None
    )
    .is_empty());

    shard.assert_call(
        "debug_grant_item",
        &[
            &guid.to_string(),
            &FIXTURE_REINS.to_string(),
            &REQUIRED_COUNT.to_string(),
        ],
    );
    let complete = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert_eq!(opcodes(&complete), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    let tail = after_request_strings(&complete[0].1);
    assert_eq!(word(tail, 4), 1, "complete emote");
    assert_eq!(word(tail, 32 + 4), 3, "completable");

    let offer = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_REQUEST_REWARD,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert_eq!(opcodes(&offer), [SMSG_QUESTGIVER_OFFER_REWARD]);

    let slot: u16 = item_slots(&shard, guid, FIXTURE_REINS)[0].parse().unwrap();
    let field = 486 + 2 * slot;
    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        OBJECTIVE_QUEST,
        Some(0),
    );
    let reward = shard.query_rows(&format!("SELECT guid, slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {FIXTURE_BLADE}"));
    assert_eq!(reward[0]["slot"], slot.to_string());
    let reward_guid: u64 = reward[0]["guid"].parse().unwrap();
    let changes: Vec<_> = character_updates(&replies, guid)
        .into_iter()
        .filter_map(|fields| {
            Some(u64::from(*fields.get(&field)?) | (u64::from(fields[&(field + 1)]) << 32))
        })
        .collect();
    assert_eq!(
        changes,
        [reward_guid],
        "only the final reward occupies the consumed slot"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_item_turn_in_does_not_publish_intermediate_delivery_counts() {
    let (shard, mut connection, guid, giver) = stage("quest-multi-item-turn-in");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {REQUIRED_COUNT} WHERE entry = {FIXTURE_REINS}"
    ));
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &(u64::from(OBJECTIVE_QUEST) + 1_000_000)),
            ("quest_entry", &OBJECTIVE_QUEST),
            ("obj_index", &1),
            ("kind", &1),
            ("target_entry", &FIXTURE_JERKY),
            ("required_count", &1),
        ],
    );
    // Live pickups populate the displayed count, unlike items owned at acceptance.
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    // Backpack order deliberately opposes the required-item order.
    let first = grant(&shard, guid, FIXTURE_REINS, REQUIRED_COUNT, 24);
    let second = grant(&shard, guid, FIXTURE_JERKY, 1, 23);
    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        OBJECTIVE_QUEST,
        Some(0),
    );
    assert_eq!(pushed_items(&replies), [FIXTURE_BLADE]);
    let removed: Vec<_> = replies
        .iter()
        .filter(|(opcode, _)| *opcode == 0xaa)
        .map(|(_, body)| u64::from_le_bytes(body[..8].try_into().unwrap()))
        .collect();
    assert_eq!(removed, [first, second]);
    let counts: Vec<_> = character_updates(&replies, guid)
        .into_iter()
        .filter_map(|fields| fields.get(&PLAYER_QUEST_LOG_1_2).copied())
        .collect();
    assert_eq!(counts, [0], "only the completion flag should clear");

    // Pay two from a stack of three and receive two back into that stack.
    // The other delivery must see the debit before the reward is announced.
    for (quest, required) in [(QUEST, CHOICE_COUNT), (UNRELATED_QUEST, 3)] {
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &u64::from(quest)),
                ("quest_entry", &quest),
                ("obj_index", &0),
                ("kind", &1),
                ("target_entry", &FIXTURE_REINS),
                ("required_count", &required),
            ],
        );
        grant_quest(&shard, guid, quest);
    }
    let retained = grant(&shard, guid, FIXTURE_REINS, 3, 24);
    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(1),
    );
    let progress: Vec<_> = replies
        .iter()
        .filter(|(op, _)| *op == 0x19a)
        .map(|(_, body)| (word(body, 0), word(body, 4)))
        .collect();
    assert_eq!(progress, [(FIXTURE_REINS, CHOICE_COUNT)]);
    let destroyed: Vec<_> = replies
        .iter()
        .filter(|(op, _)| *op == 0xaa)
        .map(|(_, body)| u64::from_le_bytes(body[..8].try_into().unwrap()))
        .collect();
    assert_eq!(destroyed.len(), 1, "only the temporary merge GUID");
    assert_ne!(destroyed[0], retained);
    assert_eq!(pushed_items(&replies), [FIXTURE_REINS]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {retained}"
        ))[0]["stack_count"],
        "3"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {UNRELATED_QUEST}"
        ))[0]["counts"],
        "3"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn hello_at_a_giver_of_one_item_quest_shows_the_request_window_that_closes_on_cancel() {
    let (shard, mut connection, guid, giver) = stage("quest-hello-request-items");
    only_ends(&shard, OBJECTIVE_QUEST);
    grant_quest(&shard, guid, OBJECTIVE_QUEST);

    let incomplete = hello(&mut connection, giver);
    assert_eq!(opcodes(&incomplete), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    let tail = after_request_strings(&incomplete[0].1);
    assert_eq!(word(tail, 8), 1, "close on cancel");
    assert_eq!(completable(tail), 0);

    shard.assert_call(
        "debug_grant_item",
        &[
            &guid.to_string(),
            &FIXTURE_REINS.to_string(),
            &REQUIRED_COUNT.to_string(),
        ],
    );
    let complete = hello(&mut connection, giver);
    assert_eq!(opcodes(&complete), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    let tail = after_request_strings(&complete[0].1);
    assert_eq!(word(tail, 8), 1, "close on cancel");
    assert_eq!(completable(tail), 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn hello_offers_the_reward_of_an_unfinished_quest_that_has_no_request_text() {
    let (shard, mut connection, guid, giver) = stage("quest-hello-no-request-text");
    only_ends(&shard, OBJECTIVE_QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_quest_text SET request_items_text = '' WHERE quest_entry = {OBJECTIVE_QUEST}"
    ));
    grant_quest(&shard, guid, OBJECTIVE_QUEST);

    assert_eq!(
        opcodes(&hello(&mut connection, giver)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn complete_quest_offers_the_reward_of_an_unfinished_quest_that_has_no_request_text() {
    let (shard, mut connection, guid, giver) = stage("quest-complete-no-request-text");
    shard.assert_sql(&format!(
        "UPDATE game_quest_text SET request_items_text = '' WHERE quest_entry = {OBJECTIVE_QUEST}"
    ));
    grant_quest(&shard, guid, OBJECTIVE_QUEST);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert_eq!(opcodes(&replies), [SMSG_QUESTGIVER_OFFER_REWARD]);
}

fn assert_refused_with_notice(replies: &[(u16, Vec<u8>)], reason: u32) {
    assert_eq!(
        opcodes(replies),
        [SMSG_QUESTGIVER_QUEST_FAILED, SMSG_QUESTGIVER_OFFER_REWARD],
        "the notice comes before the re-offer"
    );
    assert_eq!(word(&replies[0].1, 0), QUEST);
    assert_eq!(word(&replies[0].1, 4), reason);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_backpack_refuses_the_turn_in_with_an_inventory_full_notice() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-full-bags");
    grant_quest(&shard, guid, QUEST);
    for _ in 0..BACKPACK_SLOTS {
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
    }
    let before = entries(&shard, guid);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    );

    assert_refused_with_notice(&replies, INVENTORY_FULL_REASON);
    assert_eq!(entries(&shard, guid), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unique_reward_the_character_cannot_hold_refuses_the_turn_in_as_a_duplicate_item() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-duplicate");
    grant_quest(&shard, guid, QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 1 WHERE entry = {FIXTURE_REINS}"
    ));

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(1),
    );

    assert_refused_with_notice(&replies, DUPLICATE_ITEM_REASON);
    assert!(entries(&shard, guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reputation_is_announced_before_the_xp_gain() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-reputation");
    shard.assert_sql(&format!(
        "DELETE FROM game_faction WHERE faction_id = {FACTION}"
    ));
    shard.assert_sql(super::faction_world::STORMWIND);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET rew_rep_faction_1 = {FACTION}, rew_rep_value_1 = 25 WHERE entry = {QUEST}"
    ));
    grant_quest(&shard, guid, QUEST);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    );

    let mut announced = opcodes(&replies);
    // Stormwind is already visible to a Human. Only the standing changes on turn-in.
    assert!(!announced.contains(&SMSG_SET_FACTION_VISIBLE));
    announced.retain(|opcode| [SMSG_SET_FACTION_STANDING, SMSG_LOG_XPGAIN].contains(opcode));
    assert_eq!(announced, [SMSG_SET_FACTION_STANDING, SMSG_LOG_XPGAIN]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_chosen_item_is_announced_before_the_fixed_reward_items() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-reward-order");
    shard.insert_row(
        "game_quest_reward_item",
        &[
            ("quest_entry", &QUEST),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &1),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {CHOICE_COUNT}, max_count = 0 WHERE entry = {FIXTURE_REINS}"
    ));
    shard.insert_row(
        "game_quest_reward_item",
        &[
            ("quest_entry", &QUEST),
            ("item_entry", &FIXTURE_REINS),
            ("count", &1),
        ],
    );
    grant_quest(&shard, guid, QUEST);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(1),
    );

    let expected = [FIXTURE_REINS, FIXTURE_JERKY, FIXTURE_REINS];
    assert_eq!(pushed_items(&replies), expected);
    let mut order = Vec::new();
    let mut created = Vec::new();
    for (opcode, body) in &replies {
        match *opcode {
            SMSG_ITEM_PUSH_RESULT => order.push(("push", word(body, 25))),
            SMSG_QUESTGIVER_QUEST_COMPLETE => order.push(("complete", QUEST)),
            SMSG_UPDATE_OBJECT => {
                for update in super::properties::updates(*opcode, body).unwrap() {
                    if matches!(update.kind, 2 | 3) {
                        let entry = update
                            .fields
                            .get(&lyracore_protocol::codec::update_mask::idx::OBJECT_ENTRY);
                        if let Some(&entry) = entry.filter(|id| expected.contains(id)) {
                            created.push(update.guid);
                            order.push(("create", entry));
                        }
                    }
                    if update.guid == guid && update.fields.get(&PLAYER_QUEST_LOG_1_1) == Some(&0) {
                        order.push(("clear", QUEST));
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(
        order,
        [
            ("create", FIXTURE_REINS),
            ("push", FIXTURE_REINS),
            ("create", FIXTURE_JERKY),
            ("push", FIXTURE_JERKY),
            ("create", FIXTURE_REINS),
            ("push", FIXTURE_REINS),
            ("complete", QUEST),
            ("clear", QUEST),
        ]
    );
    assert_ne!(created[0], created[2]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_level_up_turn_in_sends_the_next_level_threshold_with_the_xp() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-level-up");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET reward_xp = 1000 WHERE entry = {QUEST}"
    ));
    grant_quest(&shard, guid, QUEST);

    let replies = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    );

    let fields: std::collections::BTreeMap<u16, u32> = replies
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_UPDATE_OBJECT)
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .collect();
    assert!(fields.contains_key(&PLAYER_XP), "{fields:?}");
    assert!(fields.contains_key(&PLAYER_NEXT_LEVEL_XP), "{fields:?}");
}

fn money(shard: &Standalone, guid: u64) -> u32 {
    shard.query_rows(&format!(
        "SELECT money FROM game_world_entity WHERE guid = {guid}"
    ))[0]["money"]
        .parse()
        .unwrap()
}

fn xp(shard: &Standalone, guid: u64) -> u32 {
    shard.query_rows(&format!(
        "SELECT xp FROM game_world_entity WHERE guid = {guid}"
    ))[0]["xp"]
        .parse()
        .unwrap()
}

fn rewarded(shard: &Standalone) -> String {
    shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {QUEST}"
    ))[0]["rewarded"]
        .clone()
}

fn request_reward(
    connection: &mut ReducerConnection,
    giver: u64,
    quest: u32,
) -> Vec<(u16, Vec<u8>)> {
    quest_request(
        connection,
        CMSG_QUESTGIVER_REQUEST_REWARD,
        giver,
        quest,
        None,
    )
}

fn choose_reward(connection: &mut ReducerConnection, giver: u64) -> Vec<(u16, Vec<u8>)> {
    quest_request(
        connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        QUEST,
        Some(0),
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_collector_counts_only_paid_supplies_and_cheers_after_the_completion_popup() {
    let (shard, mut connection, guid, giver) = stage("quest-war-effort");
    // Patch 10 quest 8492 delivers twenty copper bars to the Alliance collector.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = 257 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!("UPDATE game_world_entity SET entry = 15383, faction_template = 55, npc_flags = 3 WHERE guid = {giver}"));
    shard.assert_sql(&format!(
        "UPDATE game_creature_quest SET creature_entry = 15383 WHERE quest_entry = {QUEST}"
    ));
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &2840),
            ("name", &"Copper Bar"),
            ("max_stack", &20),
        ],
    );
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &QUEST),
            ("quest_entry", &QUEST),
            ("obj_index", &0),
            ("kind", &1),
            ("target_entry", &2840),
            ("required_count", &20),
        ],
    );
    shard.insert_row(
        "game_saved_variable",
        &[("variable_id", &30024), ("value", &89_990)],
    );
    let stock = || {
        shard.query_rows("SELECT value FROM game_saved_variable WHERE variable_id = 30024")[0]
            ["value"]
            .clone()
    };
    let flags = || {
        shard.query_rows(&format!(
            "SELECT npc_flags FROM game_world_entity WHERE guid = {giver}"
        ))[0]["npc_flags"]
            .clone()
    };
    grant_quest(&shard, guid, QUEST);
    choose_reward(&mut connection, giver);
    assert_eq!(stock(), "89990");
    assert_eq!(flags(), "3");

    grant(&shard, guid, 2840, 20, 23);
    let replies = choose_reward(&mut connection, giver);
    assert_eq!(stock(), "90010");
    assert_eq!(flags(), "1");
    let mut cheer = 4u32.to_le_bytes().to_vec();
    cheer.extend(giver.to_le_bytes());
    let popup = replies
        .iter()
        .position(|(opcode, _)| *opcode == SMSG_QUESTGIVER_QUEST_COMPLETE)
        .unwrap();
    assert!(replies[popup + 1..].contains(&(0x103, cheer)));
    grant(&shard, guid, 2840, 20, 24);
    choose_reward(&mut connection, giver);
    assert_eq!(stock(), "90010");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_max_level_bonus_hits_the_money_cap_before_the_quest_cost() {
    let (shard, mut connection, guid, giver) = stage("quest-money-cap");
    let cap = 0x7FFF_FFFEu32;
    shard.assert_sql(&format!("UPDATE game_quest_template SET required_money = 30, reward_money_max_level = 870 WHERE entry = {QUEST}"));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60, money = {} WHERE guid = {guid}",
        cap - 5
    ));
    grant_quest(&shard, guid, QUEST);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(money(&shard, guid), cap - 30);
    assert_eq!(word(completion_popup(&replies), 12), 870 - 30);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gameobject_can_pay_at_a_distance_only_on_the_same_map() {
    let (shard, mut connection, guid, _) = stage("quest-distant-object");
    grant_quest(&shard, guid, QUEST);
    let entry = 5_091_260u32;
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &entry.to_string(),
            "2",
            "1",
            "0",
            "0",
            "5000",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    shard.insert_row(
        "game_gameobject_quest",
        &[
            ("id", &u64::from(entry)),
            ("go_entry", &entry),
            ("quest_entry", &QUEST),
            ("role", &1),
        ],
    );
    let giver = lyracore_package_delta::packed_gameobject_spawn_guid(entry);
    assert_eq!(
        opcodes(&request_reward(&mut connection, giver, QUEST)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET map_id = 1 WHERE guid = {giver}"
    ));
    assert!(request_reward(&mut connection, giver, QUEST).is_empty());
    assert!(choose_reward(&mut connection, giver).is_empty());
    assert_eq!(rewarded(&shard), "false");

    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET map_id = 0 WHERE guid = {giver}"
    ));
    assert!(
        opcodes(&choose_reward(&mut connection, giver)).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE)
    );
    assert_eq!(rewarded(&shard), "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_can_pay_at_a_distance_only_in_the_same_instance() {
    let (shard, mut connection, guid, giver) = stage("quest-distant-creature");
    grant_quest(&shard, guid, QUEST);
    assert_eq!(
        opcodes(&request_reward(&mut connection, giver, QUEST)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 5000, instance_id = 99 WHERE guid = {giver}"
    ));
    assert!(request_reward(&mut connection, giver, QUEST).is_empty());
    assert!(choose_reward(&mut connection, giver).is_empty());
    assert_eq!(rewarded(&shard), "false");

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 0 WHERE guid = {giver}"
    ));
    assert!(
        opcodes(&choose_reward(&mut connection, giver)).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE)
    );
    assert_eq!(rewarded(&shard), "true");
    assert_eq!(
        opcodes(&request_reward(&mut connection, giver, QUEST)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    assert_eq!(
        opcodes(&choose_reward(&mut connection, giver)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    assert_eq!(item_slots(&shard, guid, FIXTURE_BLADE).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auto_complete_offer_checks_acceptance_before_delivery_and_payment() {
    let (shard, mut connection, guid, giver) = stage("quest-request-auto");
    seed_auto_complete(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET min_level = 60 WHERE entry = {AUTO_QUEST}"
    ));
    assert!(request_reward(&mut connection, giver, AUTO_QUEST).is_empty());
    shard.assert_sql(&format!("UPDATE game_quest_template SET min_level = 1, required_money = {QUEST_COST} WHERE entry = {AUTO_QUEST}"));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 0 WHERE guid = {guid}"
    ));

    assert_eq!(
        opcodes(&request_reward(&mut connection, giver, AUTO_QUEST)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    let choose = |connection: &mut ReducerConnection| {
        quest_request(
            connection,
            CMSG_QUESTGIVER_CHOOSE_REWARD,
            giver,
            AUTO_QUEST,
            Some(0),
        )
    };
    assert_equip_error_then_offer(&choose(&mut connection), EQUIP_ERR_ITEM_NOT_FOUND);
    shard.assert_call(
        "debug_grant_item",
        &[
            &guid.to_string(),
            &FIXTURE_REINS.to_string(),
            &REQUIRED_COUNT.to_string(),
        ],
    );
    assert_eq!(
        opcodes(&request_reward(&mut connection, giver, AUTO_QUEST)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    let refused = choose(&mut connection);
    assert_eq!(
        opcodes(&refused),
        [SMSG_QUESTGIVER_QUEST_INVALID, SMSG_QUESTGIVER_OFFER_REWARD]
    );
    assert_eq!(word(&refused[0].1, 0), NOT_ENOUGH_MONEY_REASON);
    assert!(item_slots(&shard, guid, FIXTURE_BLADE).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn completion_uses_the_supplied_guid_but_only_an_ender_offers_the_reward() {
    let (shard, mut connection, guid, giver) = stage("quest-complete-unrelated");
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    shard.assert_call(
        "debug_grant_item",
        &[
            &guid.to_string(),
            &FIXTURE_REINS.to_string(),
            &REQUIRED_COUNT.to_string(),
        ],
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE quest_entry = {OBJECTIVE_QUEST}"
    ));

    let window = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert_eq!(opcodes(&window), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    assert_eq!(&window[0].1[..8], &giver.to_le_bytes());
    assert_eq!(completable(after_request_strings(&window[0].1)), 3);
    assert!(quest_request(
        &mut connection,
        CMSG_QUESTGIVER_REQUEST_REWARD,
        giver,
        OBJECTIVE_QUEST,
        None
    )
    .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_cost_stays_incomplete_without_the_money_and_is_taken_with_it() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-cost");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET required_money = {QUEST_COST} WHERE entry = {QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = {} WHERE guid = {guid}",
        QUEST_COST - 1
    ));
    grant_quest(&shard, guid, QUEST);
    let xp_before = xp(&shard, guid);

    let window = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        QUEST,
        None,
    );
    assert_eq!(opcodes(&window), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    let tail = after_request_strings(&window[0].1);
    assert_eq!(word(tail, 12), QUEST_COST, "the cost is the required money");
    assert_eq!(completable(tail), 0);
    let refused = choose_reward(&mut connection, giver);
    assert_eq!(opcodes(&refused), [SMSG_QUESTGIVER_OFFER_REWARD]);
    assert_eq!(money(&shard, guid), QUEST_COST - 1);
    assert_eq!(xp(&shard, guid), xp_before);
    assert_eq!(rewarded(&shard), "false");

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = {} WHERE guid = {guid}",
        QUEST_COST + 40
    ));
    let offer = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        QUEST,
        None,
    );
    assert_eq!(opcodes(&offer), [SMSG_QUESTGIVER_OFFER_REWARD]);
    let accepted = choose_reward(&mut connection, giver);

    let complete = accepted
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_QUESTGIVER_QUEST_COMPLETE)
        .expect("the completion popup");
    assert_eq!(word(&complete.1, 12), 0u32.wrapping_sub(QUEST_COST));
    assert_eq!(money(&shard, guid), 40);
    assert_eq!(rewarded(&shard), "true");
    let resent_incomplete = character_updates(&accepted, guid)
        .into_iter()
        .any(|fields| {
            fields.get(&PLAYER_QUEST_LOG_1_1) == Some(&QUEST)
                && fields.get(&PLAYER_QUEST_LOG_1_2).map(|packed| packed >> 24) == Some(0)
        });
    assert!(
        !resent_incomplete,
        "paying the cost must not resend the handed-in quest as incomplete"
    );
}

fn set_money(connection: &mut ReducerConnection, guid: u64, copper: u32) -> Vec<(u16, Vec<u8>)> {
    connection
        .call("debug_set_money", json!([guid, copper]))
        .unwrap();
    delivered(connection)
}

pub(super) fn character_updates(replies: &[(u16, Vec<u8>)], guid: u64) -> Vec<BTreeMap<u16, u32>> {
    replies
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_UPDATE_OBJECT)
        .flat_map(|(opcode, body)| super::properties::updates(*opcode, body).unwrap())
        .filter(|update| update.guid == guid)
        .map(|update| update.fields)
        .collect()
}

fn log_slot_state(replies: &[(u16, Vec<u8>)], guid: u64) -> Option<u32> {
    character_updates(replies, guid)
        .into_iter()
        .find_map(|fields| fields.get(&PLAYER_QUEST_LOG_1_2).map(|packed| packed >> 24))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn banked_delivery_items_complete_the_log_but_cannot_pay_for_the_reward() {
    const CMSG_QUESTGIVER_ACCEPT_QUEST: u32 = 0x189;
    let (shard, mut connection, guid, giver) = stage("quest-banked-delivery");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {REQUIRED_COUNT} WHERE entry = {FIXTURE_REINS}"
    ));
    let stack = grant(&shard, guid, FIXTURE_REINS, REQUIRED_COUNT - 1, 39);
    let (_, bag_stack) = super::buy_in_slot::grant_in_bank_bag(&shard, guid, FIXTURE_REINS, 1);
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &(u64::from(OBJECTIVE_QUEST) + 1_000_000)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &OBJECTIVE_QUEST),
            ("role", &0),
        ],
    );
    let accepted = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_ACCEPT_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    assert!(character_updates(&accepted, guid).iter().any(|fields| {
        fields.get(&PLAYER_QUEST_LOG_1_2) == Some(&(QUEST_STATE_COMPLETE << 24))
    }));

    let choose = |connection: &mut ReducerConnection| {
        quest_request(
            connection,
            CMSG_QUESTGIVER_CHOOSE_REWARD,
            giver,
            OBJECTIVE_QUEST,
            Some(0),
        )
    };
    assert_equip_error_then_offer(&choose(&mut connection), EQUIP_ERR_ITEM_NOT_FOUND);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["39", "63"]);
    assert!(item_slots(&shard, guid, FIXTURE_BLADE).is_empty());

    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 23 WHERE guid = {stack}"
    ));
    assert_equip_error_then_offer(&choose(&mut connection), EQUIP_ERR_ITEM_NOT_FOUND);
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 24, bank_position = 0 WHERE guid = {bag_stack}"
    ));
    assert!(opcodes(&choose(&mut connection)).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE));
    assert!(item_slots(&shard, guid, FIXTURE_REINS).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn losing_carried_items_reopens_delivery_and_bank_transfers_preserve_the_shortfall() {
    const CMSG_DESTROYITEM: u32 = 0x111;
    const CMSG_SPLIT_ITEM: u32 = 0x10E;
    const CMSG_BANKER_ACTIVATE: u32 = 0x1B7;
    const CMSG_AUTOSTORE_BANK_ITEM: u32 = 0x282;
    const SMSG_QUESTUPDATE_ADD_ITEM: u16 = 0x19A;
    let (shard, mut connection, guid, giver) = stage("quest-delivery-loss");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 5 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, guid, FIXTURE_REINS, 5, 39);
    grant(&shard, guid, FIXTURE_REINS, 3, 23);
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    let replies = request(&mut connection, CMSG_DESTROYITEM, vec![255, 23, 1, 0, 0, 0]);
    assert_eq!(log_slot_state(&replies, guid), Some(0));
    let progress = || {
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {OBJECTIVE_QUEST}"
        ))[0]["counts"]
            .clone()
    };
    assert_eq!(progress(), "2");
    assert!(request_reward(&mut connection, giver, OBJECTIVE_QUEST).is_empty());

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {giver}",
        npc_flags::BANKER
    ));
    request(
        &mut connection,
        CMSG_BANKER_ACTIVATE,
        giver.to_le_bytes().into(),
    );
    request(&mut connection, CMSG_SPLIT_ITEM, vec![255, 23, 255, 24, 1]);
    request(&mut connection, CMSG_AUTOSTORE_BANK_ITEM, vec![255, 24]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["23", "39", "40"]);
    assert_eq!(progress(), "2");
    request(&mut connection, CMSG_AUTOSTORE_BANK_ITEM, vec![255, 40]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["23", "39"]);
    assert_eq!(progress(), "2");
    connection
        .call("debug_grant_item", json!([guid, FIXTURE_REINS, 3]))
        .unwrap();
    let replies = delivered(&mut connection);
    assert!(replies
        .iter()
        .any(|(opcode, body)| *opcode == SMSG_QUESTUPDATE_ADD_ITEM
            && word(body, 0) == FIXTURE_REINS
            && word(body, 4) == 3));
    assert_eq!(log_slot_state(&replies, guid), Some(QUEST_STATE_COMPLETE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_source_item_quest_reopens_another_delivery_despite_banked_copies() {
    let (shard, mut connection, guid, _) = stage("quest-abandon-shared-delivery");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 5 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, guid, FIXTURE_REINS, 5, 39);
    grant(&shard, guid, FIXTURE_REINS, 1, 23);
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET src_item = {FIXTURE_REINS}, src_item_count = 1 WHERE entry = {QUEST}"
    ));
    grant_quest(&shard, guid, QUEST);
    let replies = request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![1]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["39"]);
    assert_eq!(log_slot_state(&replies, guid), Some(0));
    let cleared = lyracore_protocol::codec::update_mask::quest_log_field(1, 0);
    let item = lyracore_protocol::codec::inventory_field(23).unwrap();
    let updates: Vec<_> = character_updates(&replies, guid)
        .into_iter()
        .filter(|fields| {
            [PLAYER_QUEST_LOG_1_2, cleared, item, item + 1]
                .iter()
                .any(|field| fields.contains_key(field))
        })
        .collect();
    assert_eq!(
        updates.len(),
        1,
        "abandonment split the owner update: {updates:?}"
    );
    for field in [cleared, item, item + 1] {
        assert_eq!(updates[0].get(&field), Some(&0), "field {field}");
    }
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {OBJECTIVE_QUEST}"
        ))[0]["counts"],
        "0"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn delivery_updates_credit_only_the_remainder_after_banked_items() {
    const SMSG_QUESTUPDATE_ADD_ITEM: u16 = 0x19A;
    let (shard, mut connection, guid, _) = stage("quest-partial-bank");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {REQUIRED_COUNT} WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, guid, FIXTURE_REINS, REQUIRED_COUNT - 1, 39);
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    connection.drain_packets();
    connection
        .call("debug_grant_item", json!([guid, FIXTURE_REINS, 2]))
        .unwrap();
    let replies = delivered(&mut connection);
    let gains: Vec<_> = replies
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_QUESTUPDATE_ADD_ITEM)
        .map(|(_, body)| (word(body, 0), word(body, 4)))
        .collect();
    assert_eq!(gains, [(FIXTURE_REINS, 1)]);
    let packed = (QUEST_STATE_COMPLETE << 24) | REQUIRED_COUNT;
    assert!(character_updates(&replies, guid)
        .iter()
        .any(|fields| fields.get(&PLAYER_QUEST_LOG_1_2) == Some(&packed)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_quest_log_slot_follows_the_money_when_it_crosses_a_quest_cost() {
    let (shard, mut connection, guid, _) = stage("quest-turn-in-cost-slot");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET required_money = {QUEST_COST} WHERE entry = {QUEST}"
    ));
    shard.assert_call(
        "debug_set_money",
        &[&guid.to_string(), &(QUEST_COST - 1).to_string()],
    );
    grant_quest(&shard, guid, QUEST);
    connection.drain_packets();

    let gained = set_money(&mut connection, guid, QUEST_COST);
    assert_eq!(log_slot_state(&gained, guid), Some(QUEST_STATE_COMPLETE));

    let more = set_money(&mut connection, guid, QUEST_COST * 2);
    assert_eq!(log_slot_state(&more, guid), None, "no cost was crossed");

    let lost = set_money(&mut connection, guid, QUEST_COST - 1);
    assert_eq!(log_slot_state(&lost, guid), Some(0));

    // IncompleteQuest removes the live bit without forgetting the visit.
    shard.insert_row(
        "game_character_quest_event_credit",
        &[("character_guid", &guid), ("quest_entry", &QUEST)],
    );
    let regained = set_money(&mut connection, guid, QUEST_COST);
    assert_eq!(log_slot_state(&regained, guid), Some(QUEST_STATE_COMPLETE));
    let spent = set_money(&mut connection, guid, QUEST_COST - 1);
    assert_eq!(log_slot_state(&spent, guid), Some(0));
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT id FROM game_character_quest_event_credit WHERE character_guid = {guid} AND quest_entry = {QUEST}"
        )).len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_with_explicit_zero_xp_grants_none_and_a_quest_with_xp_grants_it() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-zero-xp");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET reward_xp = 0 WHERE entry = {QUEST}"
    ));
    grant_quest(&shard, guid, QUEST);
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    shard.assert_sql(&format!(
        "DELETE FROM game_quest_objective WHERE quest_entry = {OBJECTIVE_QUEST}"
    ));

    let xp_before = xp(&shard, guid);

    let zero = choose_reward(&mut connection, giver);

    assert!(opcodes(&zero).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE));
    assert!(!opcodes(&zero).contains(&SMSG_LOG_XPGAIN));
    assert_eq!(xp(&shard, guid), xp_before);

    let normal = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        OBJECTIVE_QUEST,
        Some(0),
    );

    assert!(opcodes(&normal).contains(&SMSG_LOG_XPGAIN));
    assert_eq!(xp(&shard, guid), xp_before + QUEST_XP);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_with_five_reputation_rewards_grants_all_five() {
    const FACTIONS: [(u32, i32); 5] = [
        (9101, 250),
        (9102, 100),
        (9103, 75),
        (9104, -50),
        (9105, 25),
    ];
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-five-reputations");
    for (slot, (faction, value)) in FACTIONS.iter().enumerate() {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", faction),
                ("reputation_index", &(30 + slot as i32)),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_quest_template SET rew_rep_faction_{n} = {faction}, rew_rep_value_{n} = {value} WHERE entry = {QUEST}",
            n = slot + 1
        ));
    }
    grant_quest(&shard, guid, QUEST);

    choose_reward(&mut connection, giver);

    assert_eq!(fixture_standings(&shard, guid), FACTIONS);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_reputation_falls_with_the_level_above_the_quest_and_a_loss_does_not() {
    const FACTIONS: [(u32, i32); 2] = [(9201, 100), (9202, -50)];
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-reputation-scaling");
    for (slot, (faction, value)) in FACTIONS.iter().enumerate() {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", faction),
                ("reputation_index", &(30 + slot as i32)),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_quest_template SET rew_rep_faction_{n} = {faction}, rew_rep_value_{n} = {value} WHERE entry = {QUEST}",
            n = slot + 1
        ));
    }
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 8 WHERE guid = {guid}"
    ));
    grant_quest(&shard, guid, QUEST);

    choose_reward(&mut connection, giver);

    // Quest level 2, Character level 8: 80% of the gain.
    assert_eq!(fixture_standings(&shard, guid), [(9201, 80), (9202, -50)]);
}

/// Factions 9301 and 9304 spill half of a change over to 9302 and 9305, and 9301 a quarter to 9303.
fn stage_spillover(shard: &Standalone) {
    // 9303 comes before 9302 in the reputation list, and both before 9301.
    for (faction, reputation_index) in [(9301, 32), (9302, 31), (9303, 30), (9304, 33), (9305, 34)]
    {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", &faction),
                ("reputation_index", &reputation_index),
            ],
        );
    }
    for (faction, related, rate, quarter) in
        [(9301, 9302, 0.5f32, Some(9303)), (9304, 9305, 0.5, None)]
    {
        shard.insert_row(
            "game_reputation_spillover",
            &[
                ("faction", &faction),
                ("faction_1", &related),
                ("rate_1", &rate),
                ("max_rank_1", &7),
                ("faction_2", &quarter.unwrap_or(0)),
                ("rate_2", &0.25f32),
                ("max_rank_2", &7),
            ],
        );
    }
    for (slot, (faction, value)) in [(9301, 100), (9304, 80)].into_iter().enumerate() {
        shard.assert_sql(&format!(
            "UPDATE game_quest_template SET rew_rep_faction_{n} = {faction}, rew_rep_value_{n} = {value} WHERE entry = {QUEST}",
            n = slot + 1
        ));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_reputation_spills_over_to_the_related_factions() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-spillover");
    stage_spillover(&shard);
    // A faction at the cap does not move and is still listed.
    shard.assert_call(
        "debug_grant_reputation",
        &[&guid.to_string(), "9303", "42999"],
    );
    grant_quest(&shard, guid, QUEST);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(
        fixture_standings(&shard, guid),
        [
            (9301, 100),
            (9302, 50),
            (9303, 42999),
            (9304, 80),
            (9305, 40)
        ]
    );
    assert_eq!(
        standing_packets(&replies),
        [
            vec![(32, 100), (30, 42999), (31, 50)],
            vec![(33, 80), (34, 40)],
        ],
        "one packet per reward: the faction itself, then its spillover in list order"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_rates_and_repeated_spillover_slots_send_each_final_standing_once() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-spillover-rates");
    stage_spillover(&shard);
    for (faction, rate) in [(9301, 1.5f32), (9304, 0.0)] {
        shard.insert_row(
            "game_reputation_reward_rate",
            &[
                ("faction", &faction),
                ("quest_rate", &rate),
                ("creature_rate", &1.0f32),
                ("spell_rate", &1.0f32),
            ],
        );
    }
    // The self-share still qualifies at Neutral before the primary gain crosses into Friendly.
    shard.assert_call(
        "debug_grant_reputation",
        &[&guid.to_string(), "9301", "2950"],
    );
    shard.assert_sql(
        "UPDATE game_reputation_spillover SET faction_2 = 9302, faction_3 = 9301, rate_3 = 0.5, max_rank_3 = 3 WHERE faction = 9301"
    );
    grant_quest(&shard, guid, QUEST);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(
        standing_packets(&replies),
        [vec![(32, 3175), (31, 112)], vec![(33, 0), (34, 0)],],
    );
    assert_eq!(
        fixture_standings(&shard, guid),
        [(9301, 3175), (9302, 112), (9304, 0), (9305, 0)]
    );
}

/// The `(reputation index, standing)` entries of each SMSG_SET_FACTION_STANDING, in send order.
fn standing_packets(replies: &[(u16, Vec<u8>)]) -> Vec<Vec<(u32, i32)>> {
    replies
        .iter()
        .filter(|(opcode, _)| *opcode == SMSG_SET_FACTION_STANDING)
        .map(|(_, body)| {
            let entries: Vec<_> = body[4..]
                .chunks_exact(8)
                .map(|entry| (word(entry, 0), word(entry, 4) as i32))
                .collect();
            assert_eq!(word(body, 0) as usize, entries.len());
            entries
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_spillover_mask_bit_keeps_that_reward_from_spilling_over() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-spillover-mask");
    stage_spillover(&shard);
    shard.insert_row(
        "game_quest_no_spillover",
        &[("quest_entry", &QUEST), ("reward_mask", &1)],
    );
    grant_quest(&shard, guid, QUEST);

    choose_reward(&mut connection, giver);

    assert_eq!(
        fixture_standings(&shard, guid),
        [(9301, 100), (9304, 80), (9305, 40)],
        "the first reward spills nowhere and the second still does"
    );
}

/// The standings with the factions a test inserted above 9100, by faction.
fn fixture_standings(shard: &Standalone, guid: u64) -> Vec<(u32, i32)> {
    let mut granted: Vec<(u32, i32)> = shard
        .query_rows(&format!(
            "SELECT faction_id, standing FROM game_player_reputation WHERE character_guid = {guid} AND faction_id > 9100"
        ))
        .iter()
        .map(|row| {
            (
                row["faction_id"].parse().unwrap(),
                row["standing"].parse().unwrap(),
            )
        })
        .collect();
    granted.sort_unstable();
    granted
}

fn completion_popup(replies: &[(u16, Vec<u8>)]) -> &[u8] {
    &replies
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_QUESTGIVER_QUEST_COMPLETE)
        .expect("the completion popup")
        .1
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_xp_falls_with_the_level_above_the_quest_and_the_popup_shows_it() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-xp-scaling");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 8 WHERE guid = {guid}"
    ));
    grant_quest(&shard, guid, QUEST);
    let xp_before = xp(&shard, guid);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(
        xp(&shard, guid),
        xp_before + 88,
        "quest level 2, Character level 8: 80%"
    );
    assert_eq!(word(completion_popup(&replies), 8), 88);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_turn_in_that_reaches_level_60_grants_xp_but_displays_the_money_bonus() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-reach-cap");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET quest_level = 59, reward_money = 30, reward_money_max_level = 870 WHERE entry = {QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 59, xp = 209799, next_level_xp = 209800, money = 5 WHERE guid = {guid}"
    ));
    grant_quest(&shard, guid, QUEST);

    let replies = choose_reward(&mut connection, giver);

    let mut progress = opcodes(&replies);
    progress.retain(|opcode| [SMSG_LOG_XPGAIN, SMSG_LEVELUP_INFO].contains(opcode));
    assert_eq!(progress, [SMSG_LOG_XPGAIN, SMSG_LEVELUP_INFO]);
    assert_eq!(logged_xp(&replies), QUEST_XP);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT level FROM game_world_entity WHERE guid = {guid}"
        ))[0]["level"],
        "60"
    );
    assert_eq!(money(&shard, guid), 5 + 30, "the bonus is only displayed");
    let popup = completion_popup(&replies);
    assert_eq!(word(popup, 8), 0);
    assert_eq!(word(popup, 12), 30 + 870);
}

fn logged_xp(replies: &[(u16, Vec<u8>)]) -> u32 {
    let (_, body) = replies
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_LOG_XPGAIN)
        .expect("the XP gain");
    word(body, 8)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_gm_xp_rate_changes_the_grant_and_log_but_not_the_quest_popup() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-gm-rate");
    shard.insert_row(
        "game_world_config",
        &[("key", &"xprate"), ("value", &20_000u32)],
    );
    grant_quest(&shard, guid, QUEST);
    let before = xp(&shard, guid);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(xp(&shard, guid), before + 2 * QUEST_XP);
    assert_eq!(logged_xp(&replies), 2 * QUEST_XP);
    assert_eq!(word(completion_popup(&replies), 8), QUEST_XP);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_level_60_turn_in_pays_the_max_level_money_instead_of_xp() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-max-level");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET reward_money = 30, reward_money_max_level = 870 WHERE entry = {QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60, money = 5 WHERE guid = {guid}"
    ));
    grant_quest(&shard, guid, QUEST);

    let replies = choose_reward(&mut connection, giver);

    assert_eq!(money(&shard, guid), 5 + 30 + 870);
    assert!(!opcodes(&replies).contains(&SMSG_LOG_XPGAIN));
    let popup = completion_popup(&replies);
    assert_eq!(word(popup, 8), 0, "no XP at the cap");
    assert_eq!(word(popup, 12), 30 + 870);
}

fn max_health(shard: &Standalone, guid: u64) -> u32 {
    shard.query_rows(&format!(
        "SELECT max_health FROM game_world_entity WHERE guid = {guid}"
    ))[0]["max_health"]
        .parse()
        .unwrap()
}

fn blade_slots(shard: &Standalone, guid: u64) -> Vec<String> {
    item_slots(shard, guid, FIXTURE_BLADE)
}

fn stage_worn_item_quest(name: &str) -> (Standalone, ReducerConnection, u64, u64, u32) {
    let (shard, connection, guid, giver) = stage(name);
    seed_quest(&shard, WORN_ITEM_QUEST, FIXTURE_BLADE, true);
    shard.assert_sql(&format!(
        "UPDATE game_quest_objective SET required_count = 1 WHERE quest_entry = {WORN_ITEM_QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_stamina = {WORN_ITEM_STAMINA} WHERE entry = {FIXTURE_BLADE}"
    ));
    let base_health = max_health(&shard, guid);
    (shard, connection, guid, giver, base_health)
}

fn turn_in_for_reins(connection: &mut ReducerConnection, giver: u64) {
    quest_request(
        connection,
        CMSG_QUESTGIVER_CHOOSE_REWARD,
        giver,
        WORN_ITEM_QUEST,
        Some(1),
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_collect_turn_in_hands_in_the_carried_copy_and_keeps_the_worn_one() {
    let (shard, mut connection, guid, giver, base_health) =
        stage_worn_item_quest("quest-worn-copy");
    grant(&shard, guid, FIXTURE_BLADE, 1, 23);
    connection
        .call("debug_equip_item", json!([guid, 23]))
        .unwrap();
    grant(&shard, guid, FIXTURE_BLADE, 1, 23);
    let worn_health = max_health(&shard, guid);
    assert!(worn_health > base_health, "the worn blade adds stamina");
    grant_quest(&shard, guid, WORN_ITEM_QUEST);

    turn_in_for_reins(&mut connection, giver);

    assert_eq!(blade_slots(&shard, guid), ["15"]);
    assert_eq!(max_health(&shard, guid), worn_health);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn handing_in_the_only_copy_while_it_is_worn_removes_its_stats() {
    let (shard, mut connection, guid, giver, base_health) =
        stage_worn_item_quest("quest-worn-only-copy");
    grant(&shard, guid, FIXTURE_BLADE, 1, 23);
    connection
        .call("debug_equip_item", json!([guid, 23]))
        .unwrap();
    assert!(
        max_health(&shard, guid) > base_health,
        "the worn blade adds stamina"
    );
    grant_quest(&shard, guid, WORN_ITEM_QUEST);

    turn_in_for_reins(&mut connection, giver);

    assert!(blade_slots(&shard, guid).is_empty());
    assert_eq!(max_health(&shard, guid), base_health);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_quest_whose_source_item_is_worn_removes_the_item_and_its_stats() {
    let (shard, mut connection, guid, _giver, base_health) =
        stage_worn_item_quest("quest-abandon-worn-source");
    grant(&shard, guid, FIXTURE_BLADE, 1, 23);
    connection
        .call("debug_equip_item", json!([guid, 23]))
        .unwrap();
    assert!(
        max_health(&shard, guid) > base_health,
        "the worn blade adds stamina"
    );
    grant_quest(&shard, guid, WORN_ITEM_QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET src_item = {FIXTURE_BLADE}, src_item_count = 1 \
         WHERE entry = {WORN_ITEM_QUEST}"
    ));

    request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);

    assert!(blade_slots(&shard, guid).is_empty());
    assert_eq!(max_health(&shard, guid), base_health);
}

fn item_slots(shard: &Standalone, guid: u64, entry: u32) -> Vec<String> {
    let mut slots: Vec<String> = shard
        .query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE owner_guid = {guid} AND entry = {entry}"
        ))
        .iter()
        .map(|row| row["slot"].clone())
        .collect();
    slots.sort();
    slots
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_a_quest_destroys_its_quest_bonded_required_items_in_bags_and_bank() {
    let (shard, mut connection, guid, _giver) = stage("quest-abandon-bonded-items");
    seed_quest(&shard, ABANDON_QUEST, FIXTURE_REINS, true);
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &(u64::from(ABANDON_QUEST) + 1_000_000)),
            ("quest_entry", &ABANDON_QUEST),
            ("obj_index", &1),
            ("kind", &1),
            ("target_entry", &FIXTURE_JERKY),
            ("required_count", &1),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 4, max_stack = 1 WHERE entry = {FIXTURE_REINS}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 0, max_stack = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    // Insert both pairs in reverse destruction order.
    let second = grant(&shard, guid, FIXTURE_REINS, 1, 24);
    let first = grant(&shard, guid, FIXTURE_REINS, 1, 23);
    let (_, nested) = super::buy_in_slot::grant_in_bank_bag(&shard, guid, FIXTURE_REINS, 1);
    let bag = super::buy_in_slot::BANK_BAG;
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 4 WHERE entry = {bag}"
    ));
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &(u64::from(ABANDON_QUEST) + 2_000_000)),
            ("quest_entry", &ABANDON_QUEST),
            ("obj_index", &2),
            ("kind", &1),
            ("target_entry", &bag),
            ("required_count", &1),
        ],
    );
    let bank = grant(&shard, guid, FIXTURE_REINS, 1, 39);
    grant(&shard, guid, FIXTURE_JERKY, 1, 25);
    grant(&shard, guid, FIXTURE_JERKY, 1, 40);
    grant_quest(&shard, guid, ABANDON_QUEST);

    let replies = request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    let removed: Vec<_> = replies
        .iter()
        .filter(|(opcode, _)| *opcode == 0xaa)
        .map(|(_, body)| u64::from_le_bytes(body[..8].try_into().unwrap()))
        .collect();
    assert_eq!(removed, [first, second, bank, nested]);

    assert!(
        item_slots(&shard, guid, FIXTURE_REINS).is_empty(),
        "every quest-bonded copy is destroyed, bank included"
    );
    assert_eq!(item_slots(&shard, guid, bag), ["63"]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_JERKY), ["25", "40"]);
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_character_quest WHERE quest_entry = {ABANDON_QUEST}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn failing_a_repeatable_untimed_quest_destroys_its_quest_bonded_required_items() {
    let (shard, mut connection, guid, _giver) = stage("quest-fail-bonded-items");
    seed_quest(&shard, ABANDON_QUEST, FIXTURE_REINS, true);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET repeatable = true, limit_time = 0 WHERE entry = {ABANDON_QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 4, max_stack = 1 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, guid, FIXTURE_REINS, 1, 23);
    grant_quest(&shard, guid, ABANDON_QUEST);

    // RemoveQuestAtSlot cannot take a worn source bag while it holds an item.
    // Neither abandonment nor the repeatable failure may orphan its contents.
    let bag_entry = super::buy_in_slot::BANK_BAG;
    let (bag, held) = super::buy_in_slot::grant_in_bank_bag(&shard, guid, FIXTURE_JERKY, 1);
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 19 WHERE guid = {bag}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 120, bank_position = 0 WHERE guid = {held}"
    ));
    shard.assert_sql(&format!("UPDATE game_quest_template SET src_item = {bag_entry}, src_item_count = 1 WHERE entry = {ABANDON_QUEST}"));
    connection.drain_packets();
    let refused = request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert_eq!(opcodes(&refused), [SMSG_INVENTORY_CHANGE_FAILURE]);
    connection
        .call("debug_expire_quest", json!([guid, ABANDON_QUEST]))
        .unwrap();
    let blocked = delivered(&mut connection);
    assert_eq!(
        opcodes(&blocked),
        [SMSG_QUESTUPDATE_FAILED, SMSG_INVENTORY_CHANGE_FAILURE]
    );
    assert_eq!(blocked[1], refused[0]);
    assert_eq!(item_slots(&shard, guid, bag_entry), ["19"]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_JERKY), ["120"]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["23"]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT failed FROM game_character_quest WHERE quest_entry = {ABANDON_QUEST}"
        ))[0]["failed"],
        "false"
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 24 WHERE guid = {held}"
    ));

    connection.drain_packets();
    connection
        .call("debug_expire_quest", json!([guid, ABANDON_QUEST]))
        .unwrap();
    const SMSG_QUESTUPDATE_FAILED: u16 = 0x196;
    let replies = delivered(&mut connection);
    assert!(replies.contains(&(
        SMSG_QUESTUPDATE_FAILED,
        ABANDON_QUEST.to_le_bytes().to_vec()
    )));
    let updates = character_updates(&replies, guid);
    assert!(updates
        .iter()
        .any(|fields| fields.get(&PLAYER_QUEST_LOG_1_1) == Some(&0)));
    assert!(updates
        .iter()
        .all(|fields| fields.get(&PLAYER_QUEST_LOG_1_3) != Some(&1)));

    assert!(item_slots(&shard, guid, bag_entry).is_empty());
    assert_eq!(item_slots(&shard, guid, FIXTURE_JERKY), ["24"]);
    assert!(item_slots(&shard, guid, FIXTURE_REINS).is_empty());
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_character_quest WHERE quest_entry = {ABANDON_QUEST}"
        ))
        .is_empty());
}

fn assert_equip_error_then_offer(replies: &[(u16, Vec<u8>)], error: u8) {
    assert_eq!(
        opcodes(replies),
        [SMSG_INVENTORY_CHANGE_FAILURE, SMSG_QUESTGIVER_OFFER_REWARD]
    );
    assert_eq!(replies[0].1[0], error);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rewards_that_fit_one_by_one_but_not_together_show_the_inventory_full_equip_error() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-combined-rewards");
    shard.insert_row(
        "game_quest_reward_item",
        &[
            ("quest_entry", &QUEST),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &1),
        ],
    );
    grant_quest(&shard, guid, QUEST);
    for _ in 1..BACKPACK_SLOTS {
        shard.assert_call(
            "debug_grant_item",
            &[&guid.to_string(), &FIXTURE_BLADE.to_string(), "1"],
        );
    }
    let before = entries(&shard, guid);

    let replies = choose_reward(&mut connection, giver);

    assert_equip_error_then_offer(&replies, EQUIP_ERR_INVENTORY_FULL);
    assert_eq!(entries(&shard, guid), before);
    assert_eq!(rewarded(&shard), "false");
}

/// A repeatable auto-complete quest for items, the only quest the giver starts and ends.
fn seed_auto_complete(shard: &Standalone) {
    seed_quest(shard, AUTO_QUEST, FIXTURE_REINS, true);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET repeatable = true WHERE entry = {AUTO_QUEST}"
    ));
    shard.insert_row(
        "game_quest_acceptance",
        &[
            ("quest_entry", &AUTO_QUEST),
            ("auto_complete", &true),
            ("start_spell", &0),
            ("breadcrumb_for", &0),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &(u64::from(AUTO_QUEST) + 1_000_000)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &AUTO_QUEST),
            ("role", &0),
        ],
    );
    only_ends(shard, AUTO_QUEST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_unpaid_auto_complete_cost_is_announced_on_hello_and_on_complete() {
    let (shard, mut connection, guid, giver) = stage("quest-auto-complete-cost");
    seed_auto_complete(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET required_money = {QUEST_COST} WHERE entry = {AUTO_QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 0 WHERE guid = {guid}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[
            &guid.to_string(),
            &FIXTURE_REINS.to_string(),
            &REQUIRED_COUNT.to_string(),
        ],
    );

    let greeted = hello(&mut connection, giver);
    let asked = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        AUTO_QUEST,
        None,
    );

    for replies in [greeted, asked] {
        assert_eq!(
            opcodes(&replies),
            [SMSG_QUESTGIVER_QUEST_INVALID, SMSG_QUESTGIVER_REQUEST_ITEMS]
        );
        assert_eq!(word(&replies[0].1, 0), NOT_ENOUGH_MONEY_REASON);
        assert_eq!(completable(after_request_strings(&replies[1].1)), 0);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_untaken_repeatable_auto_complete_quest_is_turned_in_again_and_again() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-auto-complete");
    seed_auto_complete(&shard);
    let turn_in = |connection: &mut ReducerConnection| {
        quest_request(
            connection,
            CMSG_QUESTGIVER_CHOOSE_REWARD,
            giver,
            AUTO_QUEST,
            Some(0),
        )
    };

    let window = hello(&mut connection, giver);
    assert_eq!(opcodes(&window), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
    assert_eq!(completable(after_request_strings(&window[0].1)), 0);
    assert_equip_error_then_offer(&turn_in(&mut connection), EQUIP_ERR_ITEM_NOT_FOUND);

    for turns in 1..=2 {
        shard.assert_call(
            "debug_grant_item",
            &[
                &guid.to_string(),
                &FIXTURE_REINS.to_string(),
                &REQUIRED_COUNT.to_string(),
            ],
        );
        let window = hello(&mut connection, giver);
        assert_eq!(opcodes(&window), [SMSG_QUESTGIVER_REQUEST_ITEMS]);
        assert_eq!(completable(after_request_strings(&window[0].1)), 3);

        let replies = turn_in(&mut connection);

        assert!(opcodes(&replies).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE));
        assert!(item_slots(&shard, guid, FIXTURE_REINS).is_empty());
        assert_eq!(item_slots(&shard, guid, FIXTURE_BLADE).len(), turns);
    }
    let attempts = shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {AUTO_QUEST}"
    ));
    assert_eq!(attempts.len(), 1, "{attempts:?}");
    assert_eq!(attempts[0]["rewarded"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_quest_in_the_log_takes_no_kill_credit() {
    use lyracore_protocol::codec::update_mask::quest_log_field;
    const SMSG_QUESTUPDATE_ADD_KILL: u16 = 0x199;
    const CMSG_QUESTLOG_SWAP_QUEST: u32 = 0x193;
    let (shard, connection, guid, _giver) = stage("quest-failed-no-credit");
    for quest in [FAILED_QUEST, KILL_QUEST] {
        seed_quest(&shard, quest, 0, false);
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &u64::from(quest)),
                ("quest_entry", &quest),
                ("obj_index", &0),
                ("kind", &0),
                ("target_entry", &TEST_WOLF_ENTRY),
                ("required_count", &REQUIRED_COUNT),
            ],
        );
        grant_quest(&shard, guid, quest);
    }
    shard.assert_call(
        "debug_expire_quest",
        &[&guid.to_string(), &FAILED_QUEST.to_string()],
    );
    // A third quest requires one kill and a delivery. After the first
    // kill, a login recount will find its missing item without completing it.
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &9_200_100u64),
            ("quest_entry", &OBJECTIVE_QUEST),
            ("obj_index", &1),
            ("kind", &0),
            ("target_entry", &TEST_WOLF_ENTRY),
            ("required_count", &1),
        ],
    );
    grant_quest(&shard, guid, OBJECTIVE_QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = {REQUIRED_COUNT} WHERE entry = {FIXTURE_REINS}"
    ));
    let stack = grant(&shard, guid, FIXTURE_REINS, REQUIRED_COUNT - 1, 23);
    let tap_wolf = || {
        shard.assert_call(
            "debug_spawn_at_feet",
            &[&guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "3.0"],
        );
        let wolf = shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
            ))
            .iter()
            .map(|row| row["guid"].parse::<u64>().unwrap())
            .max()
            .unwrap();
        shard.assert_call(
            "debug_apply_damage",
            &[&wolf.to_string(), "1", &guid.to_string()],
        );
        wolf
    };
    shard.assert_call(
        "debug_kill_creature",
        &[&guid.to_string(), &tap_wolf().to_string()],
    );

    let count = |quest: u32| {
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {quest}"
        ))[0]["counts"]
            .clone()
    };
    assert_eq!(count(KILL_QUEST), "1");
    assert_eq!(count(FAILED_QUEST), "0");

    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    drop(connection);
    assert!(lyracore_test_support::poll_until(
        lyracore_test_support::POLL_TIMEOUT,
        || shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET stack_count = {REQUIRED_COUNT} WHERE guid = {stack}"
    ));
    let mut connection = enter(&shard, guid);
    assert_eq!(shard.query_rows(&format!(
        "SELECT incomplete FROM game_character_quest_delivery WHERE character_guid = {guid} AND quest_entry = {OBJECTIVE_QUEST}"
    ))[0]["incomplete"], "true");

    // Swap two progressing quests around the recounted one. Both kill
    // notices follow log order and precede a single update of all three slots.
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &9_200_101u64),
            ("quest_entry", &UNRELATED_QUEST),
            ("obj_index", &0),
            ("kind", &0),
            ("target_entry", &TEST_WOLF_ENTRY),
            ("required_count", &REQUIRED_COUNT),
        ],
    );
    grant_quest(&shard, guid, UNRELATED_QUEST);
    request(&mut connection, CMSG_QUESTLOG_SWAP_QUEST, vec![1, 3]);
    let wolf = tap_wolf();
    connection.drain_packets();
    connection
        .call("debug_kill_creature", json!([guid, wolf]))
        .unwrap();
    let mut notices = Vec::new();
    let mut masks = 0;
    for (opcode, body) in delivered(&mut connection) {
        if opcode == SMSG_QUESTUPDATE_ADD_KILL {
            notices.push(u32::from_le_bytes(body[..4].try_into().unwrap()));
        } else if opcode == SMSG_UPDATE_OBJECT {
            for row in super::properties::updates(opcode, &body).unwrap() {
                if row.guid != guid
                    || !(1..=3).any(|slot| row.fields.contains_key(&quest_log_field(slot, 1)))
                {
                    continue;
                }
                masks += 1;
                assert_eq!(notices, [UNRELATED_QUEST, KILL_QUEST]);
                assert_eq!(row.fields.get(&quest_log_field(1, 1)), Some(&1));
                assert_eq!(
                    row.fields.get(&quest_log_field(2, 1)),
                    Some(&((QUEST_STATE_COMPLETE << 24) | (1 << 6)))
                );
                assert_eq!(row.fields.get(&quest_log_field(3, 1)), Some(&2));
            }
        }
    }
    assert_eq!(masks, 1);
    assert_eq!(notices, [UNRELATED_QUEST, KILL_QUEST]);
    assert_eq!(count(FAILED_QUEST), "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_character_turns_in_only_at_a_giver_that_serves_the_dead() {
    let (shard, mut connection, guid, giver) = stage("quest-turn-in-ghost");
    only_ends(&shard, QUEST);
    buff(&shard, CREATURE_GHOST_AURA, T_SELF);
    grant_quest(&shard, guid, QUEST);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0, player_flags = 16 WHERE guid = {guid}"
    ));
    let xp_before = xp(&shard, guid);
    let gossip = |connection: &mut ReducerConnection| {
        request(connection, CMSG_GOSSIP_HELLO, giver.to_le_bytes().to_vec())
    };
    let request_reward = |connection: &mut ReducerConnection| {
        quest_request(
            connection,
            CMSG_QUESTGIVER_REQUEST_REWARD,
            giver,
            QUEST,
            None,
        )
    };

    assert!(gossip(&mut connection).is_empty());
    assert!(hello(&mut connection, giver).is_empty());
    assert!(choose_reward(&mut connection, giver).is_empty());
    assert_eq!(rewarded(&shard), "false");

    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET type_flags = 2 WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    assert_eq!(
        opcodes(&gossip(&mut connection)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    assert_eq!(
        opcodes(&hello(&mut connection, giver)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );
    let completed = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_COMPLETE_QUEST,
        giver,
        QUEST,
        None,
    );
    assert_eq!(opcodes(&completed), [SMSG_QUESTGIVER_OFFER_REWARD]);
    // The reward request also needs a giver the living cannot see.
    assert!(request_reward(&mut connection).is_empty());
    shard.assert_call(
        "debug_cast_at",
        &[
            &giver.to_string(),
            &CREATURE_GHOST_AURA.to_string(),
            &giver.to_string(),
        ],
    );
    assert_eq!(
        opcodes(&request_reward(&mut connection)),
        [SMSG_QUESTGIVER_OFFER_REWARD]
    );

    let replies = choose_reward(&mut connection, giver);

    assert!(opcodes(&replies).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE));
    assert!(!opcodes(&replies).contains(&SMSG_LOG_XPGAIN));
    assert_eq!(xp(&shard, guid), xp_before);
    assert_eq!(rewarded(&shard), "true");
}

// vmangos `CanInteractWithNPC` and `HandleQuestgiverHelloOpcode`.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_greeting_refuses_feigning_players_and_ghost_givers() {
    let (shard, mut connection, guid, giver) = stage("quest-hello-ghost-feign");
    only_ends(&shard, QUEST);
    grant_quest(&shard, guid, QUEST);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FEIGN_SPELL),
            ("name", &"Feign Death without an interrupt flag"),
            ("school_mask", &1),
            ("duration_ms", &60_000),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(u64::from(FEIGN_SPELL) << 2)),
            ("spell_id", &FEIGN_SPELL),
            ("effect_index", &0),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &AURA_FEIGN_DEATH),
        ],
    );
    let feigning = |shard: &Standalone| {
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {FEIGN_SPELL}"
            ))
            .is_empty()
    };
    shard.assert_call(
        "debug_cast_at",
        &[
            &guid.to_string(),
            &FEIGN_SPELL.to_string(),
            &guid.to_string(),
        ],
    );
    assert!(feigning(&shard));

    assert!(hello(&mut connection, giver).is_empty());
    assert!(feigning(&shard));
    request(&mut connection, 0x136, FEIGN_SPELL.to_le_bytes().to_vec());
    assert!(!feigning(&shard));
    assert!(!hello(&mut connection, giver).is_empty());

    let seen = |shard: &Standalone| {
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_aoi_grant WHERE viewer_guid = {guid} AND entity_guid = {giver}"
            ))
            .is_empty()
    };
    assert!(seen(&shard));
    buff(&shard, CREATURE_GHOST_AURA, T_SELF);
    shard.assert_call(
        "debug_cast_at",
        &[
            &giver.to_string(),
            &CREATURE_GHOST_AURA.to_string(),
            &giver.to_string(),
        ],
    );
    connection.drain_packets();

    assert!(!seen(&shard));
    assert!(hello(&mut connection, giver).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_quest_that_expires_offline_reports_failure_once_on_return() {
    const SMSG_QUESTUPDATE_FAILEDTIMER: u16 = 0x197;
    let (shard, connection, guid, giver) = stage("quest-timer-return");
    // Disconnect must put the Character offline before we advance the virtual clock.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET limit_time = 1 WHERE entry = {QUEST}"
    ));
    grant_quest(&shard, guid, QUEST);
    // The debug grant bypasses the timed acceptance path.
    shard.assert_sql(&format!(
        "UPDATE game_character_quest SET deadline_micros = 1800000001000000 \
         WHERE character_guid = {guid} AND quest_entry = {QUEST}"
    ));
    drop(connection);
    assert!(lyracore_test_support::poll_until(
        lyracore_test_support::POLL_TIMEOUT,
        || shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()
    ));

    let attempt = || {
        shard
            .query_rows(&format!(
                "SELECT failed, deadline_micros FROM game_character_quest \
             WHERE character_guid = {guid} AND quest_entry = {QUEST}"
            ))
            .remove(0)
    };
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    let offline = attempt();
    assert_eq!(offline["failed"], "false");
    assert_eq!(offline["deadline_micros"], "1800000001000000");

    let mut returning = enter(&shard, guid);
    let replies = choose_reward(&mut returning, giver);
    assert_eq!(opcodes(&replies), [SMSG_QUESTGIVER_OFFER_REWARD]);
    assert_eq!(attempt()["deadline_micros"], "1800000001000000");
    returning
        .call("debug_advance_roll_batch", json!([40]))
        .unwrap();
    let failures: Vec<_> = delivered(&mut returning)
        .into_iter()
        .filter(|(opcode, _)| *opcode == SMSG_QUESTUPDATE_FAILEDTIMER)
        .collect();
    assert_eq!(
        failures,
        [(SMSG_QUESTUPDATE_FAILEDTIMER, QUEST.to_le_bytes().to_vec())]
    );
    let expired = attempt();
    assert_eq!(expired["failed"], "true");
    assert_eq!(expired["deadline_micros"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn abandoning_counts_banked_source_items_but_removes_only_carried_copies() {
    let (shard, mut connection, guid, _) = stage("quest-abandon-partial-source");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 1 WHERE entry = {FIXTURE_REINS}"
    ));
    grant(&shard, guid, FIXTURE_REINS, 1, 23);
    grant_quest(&shard, guid, QUEST);
    // Simulate one source item already consumed.
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET src_item = {FIXTURE_REINS}, src_item_count = 2 WHERE entry = {QUEST}"
    ));
    request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["23"]);

    grant(&shard, guid, FIXTURE_REINS, 1, 39);
    grant_quest(&shard, guid, QUEST);
    request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    assert_eq!(item_slots(&shard, guid, FIXTURE_REINS), ["39"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_quest_log_sends_the_deadline_then_the_failed_state_and_timer() {
    const CMSG_QUESTGIVER_ACCEPT_QUEST: u32 = 0x189;
    const QUEST_STATE_FAIL: u32 = 2;
    let (shard, mut connection, guid, giver) = stage("quest-log-deadline");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET limit_time = 90 WHERE entry = {OBJECTIVE_QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_quest SET role = 0 WHERE quest_entry = {OBJECTIVE_QUEST}"
    ));
    let accepted = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_ACCEPT_QUEST,
        giver,
        OBJECTIVE_QUEST,
        None,
    );
    let timer = |replies: &[(u16, Vec<u8>)]| {
        character_updates(replies, guid)
            .into_iter()
            .find_map(|fields| fields.get(&PLAYER_QUEST_LOG_1_3).copied())
    };
    assert_eq!(timer(&accepted), Some(1_800_000_090));
    connection
        .call("debug_expire_quest", json!([guid, OBJECTIVE_QUEST]))
        .unwrap();
    let failed = delivered(&mut connection);
    assert_eq!(log_slot_state(&failed, guid), Some(QUEST_STATE_FAIL));
    assert_eq!(timer(&failed), Some(1));

    // FailQuest adds FAIL to the live slot even if the player was ready to
    // turn in. Let the actual timer pass expire a completed second quest.
    request(&mut connection, CMSG_QUESTLOG_REMOVE_QUEST, vec![0]);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET limit_time = 1 WHERE entry = {QUEST}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_quest SET role = 0 WHERE quest_entry = {QUEST}"
    ));
    let accepted = quest_request(
        &mut connection,
        CMSG_QUESTGIVER_ACCEPT_QUEST,
        giver,
        QUEST,
        None,
    );
    assert_eq!(log_slot_state(&accepted, guid), Some(QUEST_STATE_COMPLETE));
    connection
        .call("debug_advance_roll_batch", json!([40]))
        .unwrap();
    let expired = delivered(&mut connection);
    assert_eq!(
        log_slot_state(&expired, guid),
        Some(QUEST_STATE_COMPLETE | QUEST_STATE_FAIL)
    );
    assert_eq!(timer(&expired), Some(1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cleansed_plant_create_uses_the_replacement_templates_faction_and_scale() {
    use lyracore_protocol::codec::update_mask::idx;
    let (shard, mut connection, guid, _) = stage("quest-cleansed-plant");
    grant_quest(&shard, guid, QUEST);
    let plant = 164888u32;
    let cleansed = 164883u32;
    for (entry, kind) in [(plant, 2), (cleansed, 10)] {
        shard.insert_row(
            "game_gameobject_template",
            &[
                ("entry", &entry),
                ("type_id", &kind),
                ("name", &"Felwood plant"),
                ("display_id", &3255),
                ("size", &2.0f32),
            ],
        );
    }
    let queries = [(plant, 7u32), (cleansed, 35u32)]
        .map(|(entry, faction)| (entry, String::new(), vec![0i32; 24], faction));
    shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&queries.to_vec()).unwrap(),
    );
    shard.insert_row(
        "game_gameobject_quest",
        &[
            ("id", &u64::from(plant)),
            ("go_entry", &plant),
            ("quest_entry", &QUEST),
            ("role", &1),
        ],
    );
    shard.assert_call(
        "debug_spawn_gameobject_at_feet",
        &[&guid.to_string(), &plant.to_string(), "2.0"],
    );
    let giver =
        lyracore_package_delta::packed_gameobject_spawn_guid(plant) | (u64::from(plant) << 24);
    let creates = |packets: &[(u16, Vec<u8>)], entry| {
        packets
            .iter()
            .filter(|p| p.0 == SMSG_UPDATE_OBJECT)
            .flat_map(|(op, body)| super::properties::updates(*op, body).unwrap())
            .find(|u| matches!(u.kind, 2 | 3) && u.fields.get(&idx::OBJECT_ENTRY) == Some(&entry))
            .map(|u| u.fields)
    };
    let initial = super::buy_in_slot::delivered_while(&mut connection, Vec::new(), |p| {
        creates(p, plant).is_none()
    });
    assert_eq!(
        creates(&initial, plant).unwrap()[&idx::GAMEOBJECT_FACTION],
        7
    );
    let replies = choose_reward(&mut connection, giver);
    assert!(
        opcodes(&replies).contains(&SMSG_QUESTGIVER_QUEST_COMPLETE),
        "{replies:?}"
    );
    let fields = creates(&replies, cleansed).expect("replacement plant CREATE");
    for (field, value) in [
        (idx::GAMEOBJECT_FACTION, 35),
        (idx::GAMEOBJECT_TYPE_ID, 10),
        (idx::GAMEOBJECT_DISPLAYID, 3255),
        (idx::OBJECT_SCALE_X, 2.0f32.to_bits()),
        (idx::GAMEOBJECT_ANIMPROGRESS, 100),
    ] {
        assert_eq!(fields.get(&field), Some(&value), "{fields:?}");
    }
    assert!(!fields.contains_key(&idx::GAMEOBJECT_LEVEL));
}
