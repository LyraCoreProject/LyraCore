use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_shared::loot_roll::vote_kind;
use lyracore_test_support::{NativeAudience, ReducerConnection, Standalone};
use serde_json::json;

use super::buy_in_slot::request;
use super::loot_refusals::{
    assert_loot_error, carried_by, open_corpse_on, stage, teach_skinning, Stage,
    LOOT_ERROR_DIDNT_KILL,
};

const CMSG_GROUP_UNINVITE_GUID: u32 = 0x076;
const CMSG_LOOT_METHOD: u32 = 0x07a;
const CMSG_AUTOSTORE_LOOT_ITEM: u32 = 0x108;
const CMSG_LOOT_ROLL: u32 = 0x2a0;
const CMSG_LOOT_MASTER_GIVE: u32 = 0x2a3;
const CMSG_LOOT: u32 = 0x15d;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x112;
const SMSG_LOOT_ROLL_WON: u16 = 0x29f;
const SMSG_LOOT_ROLL: u16 = 0x2a2;
const SMSG_MONSTER_MOVE: u16 = 0x0dd;
const SMSG_LOOT_RESPONSE: u16 = 0x160;
const SMSG_LOOT_RELEASE_RESPONSE: u16 = 0x161;
const SMSG_LOOT_REMOVED: u16 = 0x162;
const SMSG_LOOT_MASTER_LIST: u16 = 0x2a4;

// vmangos LootSlotType.
const ALLOW_LOOT: u8 = 0;
const ROLL_ONGOING: u8 = 1;
const MASTER: u8 = 2;

const ROUND_ROBIN: u8 = 1;
const MASTER_LOOT: u32 = 2;
const UNCOMMON: u32 = 2;

const JERKY_ROW: u64 = 900_001;
const FREE_ROW: u64 = 900_005;
const ROLL: u64 = 917_100;
const CHEST: u32 = 917_101;

pub(super) fn group_with(stage: &Stage, members: &[u64]) -> String {
    stage.shard.assert_call(
        "debug_stage_meeting_stone_group",
        &[
            &stage.character.to_string(),
            &serde_json::json!(members).to_string(),
            "false",
        ],
    );
    stage.shard.query_rows("SELECT group_id FROM game_group")[0]["group_id"].clone()
}

/// A Character on the second looter's Account, in the world and eligible for the corpse.
fn third_looter(stage: &Stage) -> u64 {
    let account = stage
        .shard
        .query_rows("SELECT id FROM game_account WHERE username = 'SECOND'")[0]["id"]
        .clone();
    stage.shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Third\"",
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
    let third: u64 = stage
        .shard
        .query_rows("SELECT guid FROM game_character WHERE name = 'Third'")[0]["guid"]
        .parse()
        .unwrap();
    stage
        .shard
        .assert_call("debug_spawn_player_entity", &[&third.to_string()]);
    stage.shard.insert_row(
        "game_corpse_loot_eligible",
        &[
            ("id", &900_004),
            ("corpse_guid", &stage.corpse),
            ("eligible_guid", &third),
        ],
    );
    third
}

/// Puts the jerky under a Loot Roll of `group`; a voter with `Some(vote)` has already voted.
fn stage_roll(shard: &Standalone, corpse: u64, group: &str, voters: &[(u64, Option<u8>)]) {
    shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET withheld = true WHERE id = {JERKY_ROW}"
    ));
    shard.insert_row(
        "game_loot_roll",
        &[
            ("id", &ROLL),
            ("corpse_guid", &corpse),
            ("slot", &0),
            ("item_entry", &FIXTURE_JERKY),
            ("deadline_micros", &i64::MAX),
            ("promotion_source", &format!("0x{}", "00".repeat(32))),
            ("group_id", &group),
        ],
    );
    for (index, (voter, cast)) in voters.iter().enumerate() {
        let id = ROLL + 1 + index as u64;
        match cast {
            Some(vote) => shard.insert_row(
                "game_loot_roll_vote",
                &[
                    ("id", &id),
                    ("roll_id", &ROLL),
                    ("voter_guid", voter),
                    ("voted", &true),
                    ("vote", vote),
                ],
            ),
            None => shard.insert_row(
                "game_loot_roll_vote",
                &[("id", &id), ("roll_id", &ROLL), ("voter_guid", voter)],
            ),
        }
    }
}

/// A chest with jerky at the feet of the Character.
fn spawn_chest(stage: &Stage) -> u64 {
    stage.shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &CHEST),
            ("type_id", &3),
            ("name", &"Master chest"),
            ("lock_id", &super::item_loot::OPENING),
            ("data_0", &FIXTURE_JERKY),
        ],
    );
    let at = &stage.shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
        stage.character
    ))[0];
    stage.shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &CHEST.to_string(),
            "3",
            "0",
            "0",
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
            "0",
            "0",
            "0",
            "0",
        ],
    );
    stage.shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject WHERE template_entry = {CHEST}"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

fn vote_body(corpse: u64, vote: u8) -> Vec<u8> {
    let mut body = corpse.to_le_bytes().to_vec();
    body.extend(0u32.to_le_bytes());
    body.push(vote);
    body
}

fn vote(connection: &mut ReducerConnection, corpse: u64, vote: u8) {
    request(connection, CMSG_LOOT_ROLL, vote_body(corpse, vote));
}

fn master_give_body(corpse: u64, target: u64) -> Vec<u8> {
    let mut body = corpse.to_le_bytes().to_vec();
    body.push(0);
    body.extend(target.to_le_bytes());
    body
}

fn master_give(
    connection: &mut ReducerConnection,
    corpse: u64,
    target: u64,
) -> Vec<(u16, Vec<u8>)> {
    let mut replies = request(
        connection,
        CMSG_LOOT_MASTER_GIVE,
        master_give_body(corpse, target),
    );
    replies.retain(|(opcode, _)| *opcode != SMSG_MONSTER_MOVE);
    replies
}

/// Sends one world request and returns each packet it delivered with the connection it went to.
pub(super) fn exchange(
    connection: &mut ReducerConnection,
    opcode: u32,
    body: Vec<u8>,
) -> Vec<(u128, u16, Vec<u8>)> {
    connection
        .call("native_world_receive", json!([0x1dcu32, vec![0u8; 8]]))
        .unwrap();
    connection.drain_packets();
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap();
    connection
        .drain_packets()
        .into_iter()
        .filter_map(|packet| match packet.audience {
            NativeAudience::Connection(to) => packet.opcode.map(|opcode| (to, opcode, packet.body)),
            _ => None,
        })
        .collect()
}

/// The connections a delivery took `slot` out of a Loot Window on.
pub(super) fn removed_from(delivered: &[(u128, u16, Vec<u8>)], slot: u8) -> Vec<u128> {
    let mut windows: Vec<u128> = delivered
        .iter()
        .filter(|(_, opcode, body)| *opcode == SMSG_LOOT_REMOVED && body[..] == [slot])
        .map(|(to, _, _)| *to)
        .collect();
    windows.sort_unstable();
    windows
}

struct Window {
    /// Each listed row's loot slot and slot type.
    rows: Vec<(u8, u8)>,
    master_list: Option<Vec<u64>>,
}

fn open_window(connection: &mut ReducerConnection, corpse: u64) -> Window {
    let own = connection.connection_id();
    let delivered: Vec<(u16, Vec<u8>)> =
        exchange(connection, CMSG_LOOT, corpse.to_le_bytes().into())
            .into_iter()
            .filter(|(to, _, _)| *to == own)
            .map(|(_, opcode, body)| (opcode, body))
            .collect();
    let (_, body) = delivered
        .iter()
        .find(|(opcode, body)| *opcode == SMSG_LOOT_RESPONSE && body[8] != 0)
        .expect("a Loot Window opens");
    // Guid, loot type and money take 13 bytes, then the item count and 22 bytes per item.
    let rows = (0..usize::from(body[13]))
        .map(|item| (body[14 + item * 22], body[14 + item * 22 + 21]))
        .collect();
    // A u8 count, then each eligible looter's full guid.
    let master_list = delivered
        .iter()
        .find(|(opcode, _)| *opcode == SMSG_LOOT_MASTER_LIST)
        .map(|(_, body)| {
            let mut listed: Vec<u64> = body[1..]
                .chunks_exact(8)
                .map(|guid| u64::from_le_bytes(guid.try_into().unwrap()))
                .collect();
            listed.sort_unstable();
            listed
        });
    Window { rows, master_list }
}

/// A row that is not master_only, which every looter may take.
fn free_row(stage: &Stage) {
    stage.shard.insert_row(
        "game_corpse_loot",
        &[
            ("id", &FREE_ROW),
            ("corpse_guid", &stage.corpse),
            ("slot", &1),
            ("item_entry", &FIXTURE_BLADE),
            ("count", &1),
        ],
    );
}

fn sorted(mut guids: Vec<u64>) -> Vec<u64> {
    guids.sort_unstable();
    guids
}

fn set_loot_method(connection: &mut ReducerConnection, method: u32, master: u64) {
    let mut body = method.to_le_bytes().to_vec();
    body.extend(master.to_le_bytes());
    body.extend(UNCOMMON.to_le_bytes());
    request(connection, CMSG_LOOT_METHOD, body);
}

fn uninvite(connection: &mut ReducerConnection, target: u64) {
    request(
        connection,
        CMSG_GROUP_UNINVITE_GUID,
        target.to_le_bytes().into(),
    );
}

fn take(connection: &mut ReducerConnection) {
    request(connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
}

fn master_loot_by(stage: &mut Stage, members: &[u64]) {
    group_with(stage, members);
    set_loot_method(&mut stage.connection, MASTER_LOOT, stage.character);
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET quality = {UNCOMMON} WHERE entry = {FIXTURE_JERKY}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET quality = 1 WHERE entry = {FIXTURE_BLADE}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET master_only = true WHERE id = {JERKY_ROW}"
    ));
}

/// The jerky row's `(reserved_for, withheld)`.
fn jerky_row(shard: &Standalone) -> (String, String) {
    let row = shard.query_rows(&format!(
        "SELECT reserved_for, withheld FROM game_corpse_loot WHERE id = {JERKY_ROW}"
    ))[0]
        .clone();
    (row["reserved_for"].clone(), row["withheld"].clone())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_round_robin_designees_release_lets_another_looter_take_its_item() {
    let mut stage = stage("group-loot-round-robin-release");
    let (second, mut second_connection) = stage.second_looter();
    group_with(&stage, &[second]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = {ROUND_ROBIN}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET designated_looter_guid = {} WHERE id = {JERKY_ROW}",
        stage.character
    ));
    assert!(open_corpse_on(&mut second_connection, stage.corpse).is_empty());
    assert_eq!(stage.open_corpse(), [0]);

    stage.release(stage.corpse);

    assert_eq!(open_corpse_on(&mut second_connection, stage.corpse), [0]);
    take(&mut second_connection);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_need_vote_closes_the_roll_without_drawing_a_greed_die() {
    let mut stage = stage("group-loot-roll-markers");
    let (second, mut other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, None)],
    );
    let first = exchange(
        &mut other,
        CMSG_LOOT_ROLL,
        vote_body(stage.corpse, vote_kind::GREED),
    );
    let last = exchange(
        &mut stage.connection,
        CMSG_LOOT_ROLL,
        vote_body(stage.corpse, vote_kind::NEED),
    );
    let mut observed = None;
    for recipient in [stage.connection.connection_id(), other.connection_id()] {
        let replies = |packets: &[(u128, u16, Vec<u8>)]| {
            packets
                .iter()
                .filter(|(to, op, _)| {
                    *to == recipient && matches!(*op, SMSG_LOOT_ROLL | SMSG_LOOT_ROLL_WON)
                })
                .map(|(_, op, body)| {
                    let start = if *op == SMSG_LOOT_ROLL { 12 } else { 24 };
                    let player = u64::from_le_bytes(body[start..start + 8].try_into().unwrap());
                    (*op, player, body[32], body[33])
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(replies(&first), [(SMSG_LOOT_ROLL, second, 128, 2)]);
        let closed = replies(&last);
        let die = closed[1].2;
        assert!((1..=100).contains(&die));
        assert_eq!(*observed.get_or_insert(die), die);
        assert_eq!(
            closed,
            [
                (SMSG_LOOT_ROLL, stage.character, 0, 0),
                (SMSG_LOOT_ROLL, stage.character, die, 1),
                (SMSG_LOOT_ROLL_WON, stage.character, die, 1),
            ]
        );
    }
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
}

fn assert_failed_award(stage: &mut Stage, choice: u8, reason: u8) {
    let delivered = exchange(
        &mut stage.connection,
        CMSG_LOOT_ROLL,
        vote_body(stage.corpse, choice),
    );
    let winner = stage.connection.connection_id();
    let mut failure = vec![reason];
    failure.extend([0; 17]);
    let mut replies = delivered.iter().filter(|(to, op, _)| {
        *op == SMSG_INVENTORY_CHANGE_FAILURE || (*to == winner && *op == SMSG_LOOT_ROLL_WON)
    });
    let (_, opcode, won) = replies.next().expect("winner announcement");
    assert_eq!(*opcode, SMSG_LOOT_ROLL_WON);
    assert_eq!(won[24..32], stage.character.to_le_bytes());
    assert_eq!(won[33], choice);
    assert_eq!(
        replies.next(),
        Some(&(winner, SMSG_INVENTORY_CHANGE_FAILURE, failure))
    );
    assert_eq!(replies.next(), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_need_winner_already_holding_the_unique_item_hears_the_storage_error() {
    let mut stage = stage("group-loot-unique-winner");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    stage.shard.assert_call(
        "debug_grant_item",
        &[
            &stage.character.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );

    assert_failed_award(&mut stage, vote_kind::NEED, 0x11);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(
        jerky_row(&stage.shard),
        (stage.character.to_string(), "false".to_string())
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_need_winner_with_full_bags_keeps_the_item_reserved() {
    let mut stage = stage("group-loot-need-winner-full-bags");
    let (second, mut second_connection) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.fill_backpack();

    assert_failed_award(&mut stage, vote_kind::NEED, 0x32);

    assert_eq!(
        jerky_row(&stage.shard),
        (stage.character.to_string(), "false".to_string())
    );
    assert!(open_corpse_on(&mut second_connection, stage.corpse).is_empty());
}

/// Starts the clock long after the corpse was due to decay.
fn decay_corpse(stage: &Stage) {
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &["2000000000000000"]);
    stage.shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_won_item_that_did_not_fit_comes_by_mail_when_its_corpse_goes() {
    let mut stage = stage("group-loot-won-mail");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.fill_backpack();
    assert_failed_award(&mut stage, vote_kind::NEED, 0x32);

    decay_corpse(&stage);

    let letters = stage.shard.query_rows(
        "SELECT recipient_guid, sender_entry, item_entry, item_stack_count FROM game_mail",
    );
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0]["recipient_guid"], stage.character.to_string());
    assert_eq!(letters[0]["sender_entry"], TEST_WOLF_ENTRY.to_string());
    assert_eq!(letters[0]["item_entry"], FIXTURE_JERKY.to_string());
    assert_eq!(letters[0]["item_stack_count"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_mails_a_won_item_that_did_not_fit() {
    let mut stage = stage("group-loot-restart-won");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.fill_backpack();
    assert_failed_award(&mut stage, vote_kind::NEED, 0x32);

    stage.shard.start_shard_again();

    assert_eq!(stage.loot_rows(), 0, "the corpse is gone");
    let letters = stage
        .shard
        .query_rows("SELECT recipient_guid, sender_entry, item_entry FROM game_mail");
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0]["recipient_guid"], stage.character.to_string());
    assert_eq!(letters[0]["sender_entry"], TEST_WOLF_ENTRY.to_string());
    assert_eq!(letters[0]["item_entry"], FIXTURE_JERKY.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_ends_a_loot_roll_and_frees_the_item_of_a_chest() {
    let stage = stage("group-loot-restart-roll");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    let chest = spawn_chest(&stage);
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET corpse_guid = {chest} WHERE id = {JERKY_ROW}"
    ));
    stage_roll(
        &stage.shard,
        chest,
        &group,
        &[(stage.character, Some(vote_kind::NEED)), (second, None)],
    );

    stage.shard.start_shard_again();

    for table in ["game_loot_roll", "game_loot_roll_vote"] {
        assert!(stage
            .shard
            .query_rows(&format!("SELECT id FROM {table}"))
            .is_empty());
    }
    let loot = stage
        .shard
        .query_rows("SELECT corpse_guid, withheld FROM game_corpse_loot");
    assert_eq!(loot.len(), 1, "nobody won the item");
    assert_eq!(
        (&loot[0]["corpse_guid"], &loot[0]["withheld"][..]),
        (&chest.to_string(), "false")
    );
    assert_eq!(stage.carried(FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_won_item_of_more_than_one_stack_comes_in_a_letter_for_each_stack() {
    let mut stage = stage("group-loot-won-mail-stacks");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET count = 25 WHERE id = {JERKY_ROW}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 20 WHERE entry = {FIXTURE_JERKY}"
    ));
    stage.fill_backpack();
    assert_failed_award(&mut stage, vote_kind::NEED, 0x32);

    decay_corpse(&stage);

    let mut stacks: Vec<u32> = stage
        .shard
        .query_rows(&format!(
            "SELECT item_stack_count FROM game_mail WHERE recipient_guid = {} AND item_entry = {FIXTURE_JERKY}",
            stage.character
        ))
        .iter()
        .map(|row| row["item_stack_count"].parse().unwrap())
        .collect();
    stacks.sort_unstable();
    assert_eq!(stacks, [5, 20]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_won_item_whose_winner_is_deleted_goes_to_the_other_looters() {
    let mut stage = stage("group-loot-deleted-winner");
    let (second, mut second_connection) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.fill_backpack();
    assert_failed_award(&mut stage, vote_kind::NEED, 0x32);
    assert!(open_corpse_on(&mut second_connection, stage.corpse).is_empty());

    stage
        .shard
        .assert_call("debug_delete_character", &[&stage.character.to_string()]);

    assert_eq!(open_corpse_on(&mut second_connection, stage.corpse), [0]);
    take(&mut second_connection);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    assert!(stage
        .shard
        .query_rows("SELECT id FROM game_mail")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_greed_winner_with_full_bags_frees_the_item_to_every_looter() {
    let mut stage = stage("group-loot-greed-winner-full-bags");
    let (second, mut second_connection) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    stage.fill_backpack();

    assert_failed_award(&mut stage, vote_kind::GREED, 0x32);

    assert_eq!(
        jerky_row(&stage.shard),
        ("0".to_string(), "false".to_string())
    );
    assert_eq!(open_corpse_on(&mut second_connection, stage.corpse), [0]);
    take(&mut second_connection);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_who_leaves_the_group_loses_its_loot_roll_vote() {
    let mut stage = stage("group-loot-leaver-vote");
    let (second, mut second_connection) = stage.second_looter();
    let third = third_looter(&stage);
    let group = group_with(&stage, &[second, third]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[
            (stage.character, Some(vote_kind::PASS)),
            (second, None),
            (third, Some(vote_kind::NEED)),
        ],
    );

    uninvite(&mut stage.connection, third);

    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_loot_roll_vote WHERE voter_guid = {third}"
        ))
        .is_empty());
    vote(&mut second_connection, stage.corpse, vote_kind::GREED);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    assert_eq!(carried_by(&stage.shard, third, FIXTURE_JERKY), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_chosen_after_the_kill_gives_the_item_and_the_old_master_cannot() {
    let mut stage = stage("group-loot-master-changed");
    let (second, mut second_connection) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);

    stage.open_corpse();
    set_loot_method(&mut stage.connection, MASTER_LOOT, second);
    let refused = master_give(&mut stage.connection, stage.corpse, stage.character);
    assert_loot_error(&refused, stage.corpse, LOOT_ERROR_DIDNT_KILL);

    assert_eq!(stage.loot_rows(), 1, "the old master's give is refused");
    open_window(&mut second_connection, stage.corpse);
    master_give(&mut second_connection, stage.corpse, stage.character);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_give_to_a_character_who_left_the_group_is_refused() {
    let mut stage = stage("group-loot-master-give-leaver");
    let (second, _second_connection) = stage.second_looter();
    let third = third_looter(&stage);
    master_loot_by(&mut stage, &[second, third]);

    open_window(&mut stage.connection, stage.corpse);
    uninvite(&mut stage.connection, third);
    let refused = master_give(&mut stage.connection, stage.corpse, third);
    assert_loot_error(&refused, stage.corpse, 14);

    assert_eq!(carried_by(&stage.shard, third, FIXTURE_JERKY), 0);
    assert_eq!(stage.loot_rows(), 1);
    master_give(&mut stage.connection, stage.corpse, second);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_master_sees_its_give_list_and_gives_a_master_row_to_a_member() {
    let mut stage = stage("group-loot-master-window");
    let (second, _second_connection) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    free_row(&stage);

    let window = open_window(&mut stage.connection, stage.corpse);
    assert_eq!(window.rows, [(0, MASTER), (1, ALLOW_LOOT)]);
    assert_eq!(
        window.master_list,
        Some(sorted(vec![stage.character, second]))
    );

    let delivered = exchange(
        &mut stage.connection,
        CMSG_LOOT_MASTER_GIVE,
        master_give_body(stage.corpse, second),
    );
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    assert_eq!(
        removed_from(&delivered, 0),
        [stage.connection.connection_id()]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_give_checks_corpse_eligibility_even_when_the_row_is_hidden_from_the_target() {
    let mut stage = stage("group-loot-master-condition");
    let (second, mut second_connection) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    const LEVEL_60: u32 = 931_102;
    stage.shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &LEVEL_60),
            (
                "kind",
                &lyracore_shared::condition::ConditionKind::Level.code(),
            ),
            ("value_1", &60u32),
            ("value_2", &1u32),
            ("value_3", &0u32),
            ("value_4", &0u32),
            ("flags", &0u8),
        ],
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {}",
        stage.character
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 1 WHERE guid = {second}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET condition_id = {LEVEL_60} WHERE id = {JERKY_ROW}"
    ));
    assert!(open_corpse_on(&mut second_connection, stage.corpse).is_empty());
    assert_eq!(
        open_window(&mut stage.connection, stage.corpse).rows,
        [(0, MASTER)]
    );

    master_give(&mut stage.connection, stage.corpse, second);

    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_under_master_loot_sees_the_master_row_and_takes_only_the_free_row() {
    let mut stage = stage("group-loot-master-member-window");
    let (second, mut second_connection) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    free_row(&stage);

    let window = open_window(&mut second_connection, stage.corpse);
    assert_eq!(window.rows, [(0, MASTER), (1, ALLOW_LOOT)]);
    assert_eq!(
        window.master_list,
        Some(sorted(vec![stage.character, second]))
    );

    request(&mut second_connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    request(&mut second_connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![1]);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 0);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_BLADE), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_master_list_leaves_out_a_member_beyond_loot_reward_reach() {
    let mut stage = stage("group-loot-master-list-reach");
    let (second, _second_connection) = stage.second_looter();
    let third = third_looter(&stage);
    master_loot_by(&mut stage, &[second, third]);
    let corpse_x: f32 = stage.shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {}",
        stage.corpse
    ))[0]["x"]
        .parse()
        .unwrap();
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {third}",
        corpse_x + 100.0
    ));

    let window = open_window(&mut stage.connection, stage.corpse);

    assert_eq!(
        window.master_list,
        Some(sorted(vec![stage.character, second]))
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_row_under_a_loot_roll_shows_as_roll_ongoing_and_leaves_open_windows_when_won() {
    let mut stage = stage("group-loot-roll-ongoing-window");
    let (second, mut second_connection) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );

    let window = open_window(&mut second_connection, stage.corpse);
    assert_eq!(window.rows, [(0, ROLL_ONGOING)]);

    let delivered = exchange(
        &mut stage.connection,
        CMSG_LOOT_ROLL,
        vote_body(stage.corpse, vote_kind::NEED),
    );
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(
        removed_from(&delivered, 0),
        [second_connection.connection_id()]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_departed_member_can_skin_only_after_the_timer_expires() {
    let mut stage = super::loot_refusals::stage_with_skin("group-loot-leaver-skins", true);
    let (second, mut second_connection) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_corpse_kill_group WHERE corpse_guid = {}",
        stage.corpse
    ));
    stage.shard.insert_row(
        "game_corpse_kill_group",
        &[
            ("corpse_guid", &stage.corpse),
            ("group_id", &group.parse::<u64>().unwrap()),
            ("looter_guid", &stage.character),
        ],
    );
    uninvite(&mut stage.connection, second);

    let refused = super::loot_refusals::loot_replies(request(
        &mut second_connection,
        CMSG_LOOT,
        stage.corpse.to_le_bytes().into(),
    ));
    assert_loot_error(&refused, stage.corpse, LOOT_ERROR_DIDNT_KILL);

    stage.shard.assert_sql(&format!(
        "DELETE FROM game_corpse_loot WHERE corpse_guid = {}",
        stage.corpse
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 0 WHERE guid = {}",
        stage.corpse
    ));
    teach_skinning(&stage.shard, second);
    stage.shard.assert_sql(&format!(
        "UPDATE game_creature_corpse_timer SET public_skinning_micros = 9000000000000000000 WHERE creature_guid = {}",
        stage.corpse
    ));
    let refused = super::loot_refusals::cast_skin(&mut second_connection, stage.corpse);
    assert!(
        refused.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(8613, 112)
        )),
        "{refused:?}"
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_creature_corpse_timer SET public_skinning_micros = 0 WHERE creature_guid = {}",
        stage.corpse
    ));
    let opened = super::loot_refusals::cast_skin(&mut second_connection, stage.corpse);
    assert!(
        opened.iter().any(|p| p.0 == 0x160 && p.1[8] == 2),
        "{opened:?}"
    );
    assert_eq!(carried_by(&stage.shard, second, 2318), 0);
    take(&mut second_connection);

    let skinned = stage.shard.query_rows(&format!(
        "SELECT skinned FROM game_world_entity WHERE guid = {}",
        stage.corpse
    ));
    assert_eq!(skinned[0]["skinned"], "true");
    assert_eq!(carried_by(&stage.shard, second, 2318), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reopening_the_same_corpse_releases_the_round_robin_turn_before_listing() {
    let mut stage = stage("group-loot-reopen");
    let (second, mut other) = stage.second_looter();
    group_with(&stage, &[second]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = {ROUND_ROBIN}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET designated_looter_guid = {} WHERE id = {JERKY_ROW}",
        stage.character
    ));
    assert_eq!(stage.open_corpse(), [0]);
    let replies = request(
        &mut stage.connection,
        CMSG_LOOT,
        stage.corpse.to_le_bytes().into(),
    );
    let opcodes: Vec<_> = replies
        .iter()
        .map(|(op, _)| *op)
        .filter(|op| matches!(*op, SMSG_LOOT_RELEASE_RESPONSE | SMSG_LOOT_RESPONSE))
        .collect();
    assert_eq!(opcodes, [SMSG_LOOT_RELEASE_RESPONSE, SMSG_LOOT_RESPONSE]);
    assert_eq!(open_corpse_on(&mut other, stage.corpse), [0]);
    take(&mut other);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_give_requires_an_open_source_a_valid_recipient_and_reward_reach() {
    let mut stage = stage("group-loot-master-gates");
    let (second, _other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    let corpse = stage.corpse;
    let refused = |stage: &mut Stage, target, error| {
        let replies = master_give(&mut stage.connection, corpse, target);
        assert_loot_error(&replies, corpse, error);
        assert_eq!(stage.loot_rows(), 1);
        assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 0);
    };
    refused(&mut stage, second, LOOT_ERROR_DIDNT_KILL);
    stage.open_corpse();
    refused(&mut stage, 0, 10);
    let mut missing = master_give_body(corpse, second);
    missing[8] = 99;
    let mut replies = request(&mut stage.connection, CMSG_LOOT_MASTER_GIVE, missing);
    replies.retain(|(opcode, _)| *opcode != SMSG_MONSTER_MOVE);
    let mut released = corpse.to_le_bytes().to_vec();
    released.push(1);
    let mut failure = vec![0x17];
    failure.extend([0; 17]);
    assert_eq!(
        replies,
        [
            (SMSG_LOOT_RELEASE_RESPONSE, released),
            (SMSG_INVENTORY_CHANGE_FAILURE, failure)
        ]
    );
    stage.open_corpse();
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 8192 WHERE guid = {second}"
    ));
    refused(&mut stage, second, 14);
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 0 WHERE guid = {second}"
    ));
    let x: f32 = stage.shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {corpse}"
    ))[0]["x"]
        .parse()
        .unwrap();
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {corpse}",
        x + 100.0
    ));
    refused(&mut stage, second, 4);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_master_give_names_a_chest_by_the_id_that_the_client_sent() {
    let mut stage = stage("group-loot-master-chest");
    let (second, _other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    let chest = spawn_chest(&stage);
    let sent = chest | (u64::from(CHEST) << 24);

    let replies = master_give(&mut stage.connection, sent, second);

    assert_loot_error(&replies, sent, LOOT_ERROR_DIDNT_KILL);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn failed_master_storage_tells_both_players_and_preserves_the_award_for_retry() {
    let mut stage = stage("group-loot-master-storage");
    let (second, other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    stage.shard.assert_call(
        "debug_grant_item",
        &[&second.to_string(), &FIXTURE_JERKY.to_string(), "1"],
    );
    stage.fill_backpack();
    stage.open_corpse();
    let master = stage.connection.connection_id();
    for (target, recipient, storage, error) in [
        (second, other.connection_id(), 0x11, 13),
        (stage.character, master, 0x32, 12),
    ] {
        let delivered = exchange(
            &mut stage.connection,
            CMSG_LOOT_MASTER_GIVE,
            master_give_body(stage.corpse, target),
        );
        let mut failure = vec![storage];
        failure.extend([0; 17]);
        assert!(delivered.contains(&(recipient, SMSG_INVENTORY_CHANGE_FAILURE, failure)));
        let mut response = stage.corpse.to_le_bytes().to_vec();
        response.extend([0, error]);
        assert!(delivered.contains(&(master, SMSG_LOOT_RESPONSE, response)));
        assert!(removed_from(&delivered, 0).is_empty());
        assert_eq!(stage.loot_rows(), 1);
        assert_eq!(stage.carried(FIXTURE_JERKY), 0);
        assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    }
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_count = 2 WHERE entry = {FIXTURE_JERKY}"
    ));
    master_give(&mut stage.connection, stage.corpse, second);
    assert_eq!(stage.loot_rows(), 0);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn current_loot_method_controls_an_already_open_shared_row() {
    let mut stage = stage("group-loot-method-switch");
    let (second, mut other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET master_only = false, designated_looter_guid = {} WHERE id = {JERKY_ROW}",
        stage.character
    ));
    set_loot_method(&mut stage.connection, 0, 0);
    assert_eq!(
        open_window(&mut other, stage.corpse).rows,
        [(0, ALLOW_LOOT)]
    );
    set_loot_method(&mut stage.connection, MASTER_LOOT, stage.character);
    take(&mut other);
    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(open_window(&mut other, stage.corpse).rows, [(0, MASTER)]);
    set_loot_method(&mut stage.connection, 0, 0);
    take(&mut other);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_to_master_loot_cannot_redirect_an_unresolved_roll() {
    let mut stage = stage("group-loot-master-pending-roll");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage_roll(
        &stage.shard,
        stage.corpse,
        &group,
        &[(stage.character, None), (second, Some(vote_kind::PASS))],
    );
    set_loot_method(&mut stage.connection, MASTER_LOOT, stage.character);
    stage.open_corpse();
    let refused = master_give(&mut stage.connection, stage.corpse, second);
    assert_loot_error(&refused, stage.corpse, LOOT_ERROR_DIDNT_KILL);
    assert_eq!(stage.loot_rows(), 1);
    vote(&mut stage.connection, stage.corpse, vote_kind::NEED);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 0);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_open_marks_below_threshold_items_even_after_the_threshold_falls() {
    let mut stage = stage("group-loot-master-threshold");
    let (second, mut other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    assert_eq!(open_window(&mut other, stage.corpse).rows, [(0, MASTER)]);
    let mut body = MASTER_LOOT.to_le_bytes().to_vec();
    body.extend(stage.character.to_le_bytes());
    body.extend(3u32.to_le_bytes());
    request(&mut stage.connection, CMSG_LOOT_METHOD, body);
    // Raising the threshold alone does not mark a row in an existing window.
    take(&mut other);
    assert_eq!(stage.loot_rows(), 1);
    assert_eq!(
        open_window(&mut other, stage.corpse).rows,
        [(0, ALLOW_LOOT)]
    );
    set_loot_method(&mut stage.connection, MASTER_LOOT, stage.character);
    assert_eq!(
        open_window(&mut other, stage.corpse).rows,
        [(0, ALLOW_LOOT)]
    );
    take(&mut other);
    assert_eq!(carried_by(&stage.shard, second, FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_need_winner_cannot_take_a_reserved_item_under_master_loot() {
    let mut stage = stage("group-loot-master-reserved");
    let (second, _other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    let winner = stage.character;
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET reserved_for = {winner}, master_only = false WHERE id = {JERKY_ROW}"
    ));
    assert_eq!(
        open_window(&mut stage.connection, stage.corpse).rows,
        [(0, MASTER)]
    );
    take(&mut stage.connection);
    assert_eq!(stage.loot_rows(), 1);
    master_give(&mut stage.connection, stage.corpse, winner);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn disband_does_not_transfer_an_ineligible_looters_rights() {
    let mut stage = stage("group-loot-disband-ineligible");
    let (second, _other) = stage.second_looter();
    let group = group_with(&stage, &[second]);
    stage.shard.assert_sql(&format!(
        "DELETE FROM game_corpse_loot_eligible WHERE eligible_guid = {second}"
    ));
    stage.shard.insert_row(
        "game_corpse_kill_group",
        &[
            ("corpse_guid", &stage.corpse),
            ("group_id", &group.parse::<u64>().unwrap()),
            ("looter_guid", &second),
        ],
    );
    assert_eq!(stage.open_corpse(), [0]);
    uninvite(&mut stage.connection, second);
    assert!(stage
        .shard
        .query_rows("SELECT group_id FROM game_group")
        .is_empty());
    let mut replies = request(
        &mut stage.connection,
        CMSG_LOOT,
        stage.corpse.to_le_bytes().into(),
    );
    replies.retain(|(opcode, _)| *opcode != SMSG_MONSTER_MOVE);
    assert_loot_error(&replies, stage.corpse, LOOT_ERROR_DIDNT_KILL);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_master_can_give_an_open_chests_item_only_to_an_eligible_looter() {
    let mut stage = stage("group-loot-master-chest");
    let (second, _other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    let chest = spawn_chest(&stage);
    super::item_loot::open_chest(&stage.shard, &mut stage.connection, stage.character, chest);
    let refused = master_give(&mut stage.connection, chest, second);
    assert_loot_error(&refused, chest, 14);
    master_give(&mut stage.connection, chest, stage.character);
    assert_eq!(stage.carried(FIXTURE_JERKY), 1);
    assert_eq!(stage.loot_rows(), 1, "the creature still holds its item");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_master_item_template_tells_both_players_and_keeps_the_row() {
    let mut stage = stage("group-loot-master-missing");
    let (second, other) = stage.second_looter();
    master_loot_by(&mut stage, &[second]);
    stage.open_corpse();
    stage.shard.assert_sql(&format!(
        "UPDATE game_corpse_loot SET item_entry = 4294967294 WHERE id = {JERKY_ROW}"
    ));
    let delivered = exchange(
        &mut stage.connection,
        CMSG_LOOT_MASTER_GIVE,
        master_give_body(stage.corpse, second),
    );
    let mut failure = vec![0x17];
    failure.extend([0; 17]);
    assert!(delivered.contains(&(
        other.connection_id(),
        SMSG_INVENTORY_CHANGE_FAILURE,
        failure
    )));
    let mut error = stage.corpse.to_le_bytes().to_vec();
    error.extend([0, 14]);
    assert!(delivered.contains(&(stage.connection.connection_id(), SMSG_LOOT_RESPONSE, error)));
    assert_eq!(stage.loot_rows(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn corpse_money_pays_each_nearby_member_once_and_discards_the_remainder() {
    use super::buy_in_slot::money;
    const CMSG_LOOT_MONEY: u32 = 0x15e;
    const SMSG_LOOT_MONEY_NOTIFY: u16 = 0x163;
    const SMSG_LOOT_CLEAR_MONEY: u16 = 0x165;
    let mut stage = stage("corpse-group-money");
    let (second, other) = stage.second_looter();
    let distant = third_looter(&stage);
    let absent = 900_812u64;
    group_with(&stage, &[second, distant, absent]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 12000.0 WHERE guid = {distant}"
    ));
    let corpse = stage.corpse;
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 17 WHERE guid = {corpse}"
    ));
    let balances = || {
        [stage.character, second, distant, corpse]
            .map(|guid| money(&stage.shard, guid).parse::<u32>().unwrap())
    };
    let [a, b, c, _] = balances();
    assert_eq!(open_corpse_on(&mut stage.connection, corpse), [0]);
    let paid = exchange(&mut stage.connection, CMSG_LOOT_MONEY, vec![]);
    assert_eq!(balances(), [a + 8, b + 8, c, 0]);
    assert_eq!(
        paid.iter()
            .filter(|(_, opcode, _)| *opcode == SMSG_LOOT_MONEY_NOTIFY)
            .count(),
        2
    );
    for member in [stage.connection.connection_id(), other.connection_id()] {
        let shares: Vec<_> = paid
            .iter()
            .filter(|(to, op, _)| *to == member && *op == SMSG_LOOT_MONEY_NOTIFY)
            .map(|(_, _, body)| body.as_slice())
            .collect();
        assert_eq!(shares, [8u32.to_le_bytes().as_slice()]);
    }
    let own = stage.connection.connection_id();
    let notifications: Vec<_> = paid
        .iter()
        .filter(|(to, op, _)| {
            *to == own && matches!(*op, SMSG_LOOT_CLEAR_MONEY | SMSG_LOOT_MONEY_NOTIFY)
        })
        .map(|(_, op, body)| (*op, body.as_slice()))
        .collect();
    assert_eq!(
        notifications,
        [
            (SMSG_LOOT_CLEAR_MONEY, &[][..]),
            (SMSG_LOOT_MONEY_NOTIFY, 8u32.to_le_bytes().as_slice())
        ]
    );
    // An empty purse refuses the duplicate request without any client reply.
    let duplicate = stage
        .connection
        .call("native_world_receive", json!([CMSG_LOOT_MONEY, []]));
    assert_eq!(duplicate.err().as_deref(), Some("native_reply:[]"));
    assert_eq!(balances(), [a + 8, b + 8, c, 0]);
}
