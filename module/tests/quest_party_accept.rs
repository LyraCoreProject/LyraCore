// Party-accept quests against vmangos d9173eca HandleQuestConfirmAccept.
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_shared::quest::{QUEST_FLAG_PARTY_ACCEPT, QUEST_FLAG_RAID, QUEST_FLAG_SHARABLE};
use serde_json::json;
use support::{enter_viewer, NativeAudience, ReducerConnection, Standalone};

const CMSG_PING: u32 = 0x01DC;
const CMSG_QUESTGIVER_ACCEPT_QUEST: u32 = 0x0189;
const CMSG_QUEST_CONFIRM_ACCEPT: u32 = 0x019B;
const SMSG_GOSSIP_COMPLETE: u16 = 0x017E;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x0112;
const SMSG_QUESTGIVER_QUEST_INVALID: u16 = 0x018F;
const SMSG_QUESTGIVER_QUEST_FAILED: u16 = 0x0192;
const SMSG_QUESTLOG_FULL: u16 = 0x0195;
const SMSG_QUEST_CONFIRM_ACCEPT: u16 = 0x019C;
const DONT_HAVE_REQ: u32 = 0;
const ALREADY_ON: u32 = 13;
const DUPLICATE_ITEM: u32 = 17;
const ITEM_NOT_FOUND: u8 = 23;

const ESCORT: u32 = 5_097_000;
const ESCORT_ITEM: u32 = 900_971;
const MISSING_ITEM: u32 = 900_972;
const FIRST_FILLER: u32 = ESCORT + 100;
const BANK_SLOT: u8 = 39;
const LOG_SIZE: u32 = 20;

struct Player {
    guid: u64,
    connection: ReducerConnection,
}

impl Player {
    fn send(&mut self, opcode: u32, body: Vec<u8>) {
        let Err(reason) = self
            .connection
            .call("native_world_receive", json!([opcode, body]))
        else {
            return;
        };
        // A rolled-back refusal hands its replies to the Host to deliver.
        let replies: Vec<(u16, Vec<u8>)> =
            serde_json::from_str(reason.strip_prefix("native_reply:").expect(&reason)).unwrap();
        self.connection
            .call("native_world_reply", json!([replies]))
            .unwrap();
    }

    /// The quest window and quest refusal packets sent to this player since the last read.
    fn windows(&mut self) -> Vec<(u16, Vec<u8>)> {
        // The ping returns after every earlier transaction's packets have arrived.
        self.send(CMSG_PING, vec![0u8; 8]);
        let me = self.connection.connection_id();
        let mut packets = self.connection.drain_packets();
        packets.sort_by_key(|packet| packet.id);
        packets
            .into_iter()
            .filter(|packet| matches!(packet.audience, NativeAudience::Connection(to) if to == me))
            .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body)))
            .filter(|(opcode, _)| {
                [
                    SMSG_GOSSIP_COMPLETE,
                    SMSG_INVENTORY_CHANGE_FAILURE,
                    SMSG_QUESTGIVER_QUEST_INVALID,
                    SMSG_QUESTGIVER_QUEST_FAILED,
                    SMSG_QUESTLOG_FULL,
                    SMSG_QUEST_CONFIRM_ACCEPT,
                ]
                .contains(opcode)
            })
            .collect()
    }

    fn confirm(&mut self) -> Vec<(u16, Vec<u8>)> {
        self.windows();
        self.send(CMSG_QUEST_CONFIRM_ACCEPT, ESCORT.to_le_bytes().to_vec());
        self.windows()
    }
}

fn player(realm: &Standalone, name: &str) -> Player {
    let (guid, connection) = enter_viewer(realm, name);
    Player { guid, connection }
}

fn realm(name: &str) -> Standalone {
    let mut realm = Standalone::start(name);
    realm.publish_module();
    realm.assert_call("claim_operator", &[]);
    realm.assert_call("install_guid_range", &["0"]);
    realm
}

fn group(realm: &Standalone, leader: &Player, members: &[&Player], raid: bool) {
    let members: Vec<u64> = members.iter().map(|member| member.guid).collect();
    realm.assert_call(
        "debug_stage_meeting_stone_group",
        &[
            &leader.guid.to_string(),
            &json!(members).to_string(),
            &raid.to_string(),
        ],
    );
}

fn quest(realm: &Standalone, entry: u32, flags: u32, source_item: u32) {
    realm.insert_row(
        "game_quest_template",
        &[
            ("entry", &entry),
            ("quest_level", &1),
            ("title", &"Escort"),
            ("zone_or_sort", &12),
            ("src_item", &source_item),
            ("src_item_count", &u32::from(source_item != 0)),
        ],
    );
    realm.insert_row(
        "game_quest_flags",
        &[("quest_entry", &entry), ("flags", &flags)],
    );
}

/// A quest giver for the escort at the starter's feet, which the starter accepts from.
fn accept_escort(realm: &Standalone, starter: &mut Player) -> u64 {
    realm.assert_call("debug_seed_scenario_fixtures", &[]);
    realm.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    realm.assert_call(
        "debug_spawn_at_feet",
        &[&starter.guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "3"],
    );
    let giver: u64 = realm
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .remove(0)["guid"]
        .parse()
        .unwrap();
    realm.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {}, faction_template = 35 WHERE guid = {giver}",
        lyracore_shared::constants::npc_flags::QUESTGIVER
    ));
    realm.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(ESCORT)),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("quest_entry", &ESCORT),
        ],
    );
    starter.send(CMSG_QUESTGIVER_ACCEPT_QUEST, accept_body(giver));
    assert_eq!(quests(realm, starter.guid), [ESCORT]);
    giver
}

fn accept_body(giver: u64) -> Vec<u8> {
    let mut body = giver.to_le_bytes().to_vec();
    body.extend(ESCORT.to_le_bytes());
    body
}

fn escort_item(realm: &Standalone) {
    realm.insert_row(
        "game_item_template",
        &[
            ("entry", &ESCORT_ITEM),
            ("class", &12),
            ("name", &"Escort token"),
            ("max_stack", &1),
            ("max_count", &1),
        ],
    );
}

fn escort_items(realm: &Standalone, guid: u64) -> usize {
    realm
        .query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {ESCORT_ITEM}"
        ))
        .len()
}

fn prompt(starter: u64) -> Vec<(u16, Vec<u8>)> {
    let mut body = ESCORT.to_le_bytes().to_vec();
    body.extend(b"Escort\0");
    body.extend(starter.to_le_bytes());
    vec![
        (SMSG_GOSSIP_COMPLETE, Vec::new()),
        (SMSG_QUEST_CONFIRM_ACCEPT, body),
    ]
}

fn invalid(reason: u32) -> Vec<(u16, Vec<u8>)> {
    vec![(SMSG_QUESTGIVER_QUEST_INVALID, reason.to_le_bytes().to_vec())]
}

fn quests(realm: &Standalone, guid: u64) -> Vec<u32> {
    let mut quests: Vec<u32> = realm
        .query_rows(&format!(
            "SELECT quest_entry FROM game_character_quest WHERE character_guid = {guid}"
        ))
        .into_iter()
        .map(|row| row["quest_entry"].parse().unwrap())
        .collect();
    quests.sort_unstable();
    quests
}

/// (receiver, sharer) of every Quest Share.
fn offers(realm: &Standalone) -> Vec<(u64, u64)> {
    let mut offers: Vec<(u64, u64)> = realm
        .query_rows("SELECT receiver_guid, sharer_guid FROM game_quest_share")
        .into_iter()
        .map(|row| {
            (
                row["receiver_guid"].parse().unwrap(),
                row["sharer_guid"].parse().unwrap(),
            )
        })
        .collect();
    offers.sort_unstable();
    offers
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_on_the_map_is_asked_and_confirming_takes_the_quest() {
    let realm = realm("quest-party-accept");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    escort_item(&realm);
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, ESCORT_ITEM);
    // Far beyond the 14 yards of a Quest Share push: only the map matters here.
    realm.assert_sql(&format!(
        "UPDATE game_world_entity SET x = -8749.95 WHERE guid = {}",
        member.guid
    ));
    member.windows();

    accept_escort(&realm, &mut starter);

    assert_eq!(member.windows(), prompt(starter.guid));
    assert_eq!(offers(&realm), [(member.guid, starter.guid)]);
    assert!(quests(&realm, member.guid).is_empty());

    assert_eq!(member.confirm(), []);
    assert_eq!(quests(&realm, member.guid), [ESCORT]);
    assert!(offers(&realm).is_empty());
    assert_eq!(escort_items(&realm, member.guid), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_who_cannot_take_it_or_is_on_another_map_is_not_asked() {
    let realm = realm("quest-party-accept-not-asked");
    let mut starter = player(&realm, "Questor");
    let mut holder = player(&realm, "Partymate");
    let mut away = player(&realm, "Faraway");
    group(&realm, &starter, &[&holder, &away], false);
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, 0);
    realm.assert_call(
        "debug_grant_quest",
        &[&holder.guid.to_string(), &ESCORT.to_string()],
    );
    realm.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 1 WHERE guid = {}",
        away.guid
    ));
    holder.windows();
    away.windows();

    accept_escort(&realm, &mut starter);

    assert_eq!(holder.windows(), invalid(ALREADY_ON));
    assert_eq!(away.windows(), []);
    assert!(offers(&realm).is_empty());
    assert_eq!(away.confirm(), []);
    assert!(quests(&realm, away.guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_without_the_flag_asks_nobody_and_cannot_be_confirmed() {
    let realm = realm("quest-party-accept-unflagged");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    quest(&realm, ESCORT, QUEST_FLAG_SHARABLE, 0);
    member.windows();

    accept_escort(&realm, &mut starter);

    assert_eq!(member.windows(), []);
    assert!(offers(&realm).is_empty());
    // A pushed quest leaves a Quest Share that only its details window can use.
    realm.assert_call(
        "debug_push_quest",
        &[&starter.guid.to_string(), &ESCORT.to_string()],
    );
    assert_eq!(member.confirm(), []);
    assert!(quests(&realm, member.guid).is_empty());
    assert_eq!(offers(&realm), [(member.guid, starter.guid)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_confirm_says_why_and_only_a_full_log_ends_the_offer() {
    let realm = realm("quest-party-accept-refused");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, 0);
    accept_escort(&realm, &mut starter);

    realm.assert_sql(&format!(
        "UPDATE game_quest_template SET min_level = 60 WHERE entry = {ESCORT}"
    ));
    assert_eq!(member.confirm(), invalid(DONT_HAVE_REQ));
    assert_eq!(offers(&realm), [(member.guid, starter.guid)]);

    realm.assert_sql(&format!(
        "UPDATE game_quest_template SET min_level = 0 WHERE entry = {ESCORT}"
    ));
    for offset in 0..LOG_SIZE {
        let filler = FIRST_FILLER + offset;
        quest(&realm, filler, 0, 0);
        realm.assert_call(
            "debug_grant_quest",
            &[&member.guid.to_string(), &filler.to_string()],
        );
    }
    assert_eq!(member.confirm(), [(SMSG_QUESTLOG_FULL, Vec::new())]);
    assert_eq!(quests(&realm, member.guid).len(), LOG_SIZE as usize);
    assert!(offers(&realm).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_source_item_already_in_the_bank_is_not_given_again() {
    let realm = realm("quest-party-accept-item-held");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    escort_item(&realm);
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, ESCORT_ITEM);
    accept_escort(&realm, &mut starter);
    realm.assert_call(
        "debug_grant_item",
        &[&member.guid.to_string(), &ESCORT_ITEM.to_string(), "1"],
    );
    realm.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {BANK_SLOT} WHERE owner_guid = {} AND entry = {ESCORT_ITEM}",
        member.guid
    ));

    assert_eq!(member.confirm(), []);

    assert_eq!(quests(&realm, member.guid), [ESCORT]);
    assert_eq!(escort_items(&realm, member.guid), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_source_item_that_cannot_be_stored_says_why_to_a_confirm_and_to_a_giver_accept() {
    let realm = realm("quest-party-accept-item-refused");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    escort_item(&realm);
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, ESCORT_ITEM);
    let giver = accept_escort(&realm, &mut starter);
    // Two of an item limited to one.
    realm.assert_sql(&format!(
        "UPDATE game_quest_template SET src_item_count = 2 WHERE entry = {ESCORT}"
    ));
    let mut failed = ESCORT.to_le_bytes().to_vec();
    failed.extend(DUPLICATE_ITEM.to_le_bytes());

    assert_eq!(
        member.confirm(),
        [(SMSG_QUESTGIVER_QUEST_FAILED, failed.clone())]
    );
    assert!(offers(&realm).is_empty());

    member.send(CMSG_QUESTGIVER_ACCEPT_QUEST, accept_body(giver));
    assert_eq!(
        member.windows(),
        [
            (SMSG_QUESTGIVER_QUEST_FAILED, failed),
            (SMSG_GOSSIP_COMPLETE, Vec::new()),
        ]
    );

    realm.assert_sql(&format!(
        "UPDATE game_quest_template SET src_item = {MISSING_ITEM} WHERE entry = {ESCORT}"
    ));
    member.send(CMSG_QUESTGIVER_ACCEPT_QUEST, accept_body(giver));
    let refused = member.windows();
    assert_eq!(refused[0].0, SMSG_INVENTORY_CHANGE_FAILURE);
    assert_eq!(refused[0].1[0], ITEM_NOT_FOUND);
    assert!(quests(&realm, member.guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shareable_quest_is_confirmed_only_while_its_starter_is_on_it() {
    let realm = realm("quest-party-accept-starter-failed");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], false);
    quest(
        &realm,
        ESCORT,
        QUEST_FLAG_PARTY_ACCEPT | QUEST_FLAG_SHARABLE,
        0,
    );
    accept_escort(&realm, &mut starter);

    realm.assert_call(
        "debug_expire_quest",
        &[&starter.guid.to_string(), &ESCORT.to_string()],
    );

    assert_eq!(member.confirm(), []);
    assert!(quests(&realm, member.guid).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn another_subgroup_is_asked_but_confirms_only_a_quest_allowed_in_raids() {
    let realm = realm("quest-party-accept-subgroup");
    let mut starter = player(&realm, "Questor");
    let mut member = player(&realm, "Partymate");
    group(&realm, &starter, &[&member], true);
    realm.assert_sql(&format!(
        "UPDATE game_group_member SET raid_slot = 1 WHERE character_guid = {}",
        member.guid
    ));
    quest(&realm, ESCORT, QUEST_FLAG_PARTY_ACCEPT, 0);
    member.windows();
    accept_escort(&realm, &mut starter);
    assert_eq!(member.windows(), prompt(starter.guid));

    assert_eq!(member.confirm(), []);
    assert!(quests(&realm, member.guid).is_empty());

    realm.assert_sql(&format!(
        "UPDATE game_quest_flags SET flags = {} WHERE quest_entry = {ESCORT}",
        QUEST_FLAG_PARTY_ACCEPT | QUEST_FLAG_RAID
    ));
    assert_eq!(member.confirm(), []);
    assert_eq!(quests(&realm, member.guid), [ESCORT]);
}
