// vmangos d9173eca Player::PrepareGossipMenu and Player::OnGossipSelect, GOSSIP_OPTION_GOSSIP.
mod support;

use lyracore_package_delta::fixture_ids::SCENARIO_VENDOR_ENTRY;
use lyracore_shared::constants::{gossip_condition, gossip_option, npc_flags, player_flags};
use lyracore_shared::eventai::gossip_script_scope;
use serde_json::json;
use support::{ReducerConnection, Standalone};

const GOSSIP_HELLO: u32 = 0x17b;
const GOSSIP_SELECT_OPTION: u32 = 0x17c;
const GOSSIP_MESSAGE: u16 = 0x17d;
const GOSSIP_COMPLETE: u16 = 0x17e;
const LIST_INVENTORY: u16 = 0x19f;
const GOSSIP_POI: u16 = 0x224;
const BATTLEFIELD_LIST: u16 = 0x23d;
const AUCTION_HELLO: u16 = 0x255;
const LIST_STABLED_PETS: u16 = 0x26f;
const GOSSIP_NPC_FLAG: u32 = 1;
const ENTRY_OPTION: u32 = 5_130_001;
const PROFILE_OPTION: u32 = 5_130_002;
const MENU: u32 = 5_130_010;
const NEXT_MENU: u32 = 5_130_011;
const BANK: u32 = 5_130_020;
const INN: u32 = 5_130_021;

fn stage(name: &str) -> (Standalone, ReducerConnection, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("set_gm_level", &[r#""Tester""#, "0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(
        "UPDATE game_world_entity SET movement_flags = 0, unit_flags = 0 WHERE guid = 1",
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &SCENARIO_VENDOR_ENTRY.to_string(), "2"],
    );
    let npc: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
    ))[0]["guid"]
        .parse()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {GOSSIP_NPC_FLAG} WHERE guid = {npc}"
    ));
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    (shard, wire, npc)
}

fn entry_option(shard: &Standalone, text: &str, action_menu_id: u32) {
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &ENTRY_OPTION),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text", &text),
            ("action", &gossip_option::GOSSIP),
            ("action_menu_id", &action_menu_id),
        ],
    );
}

fn menu_with_option(shard: &Standalone, menu: u32, text: &str, action_menu_id: u32) {
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &menu), ("text_id", &1)],
    );
    shard.insert_row(
        "game_gossip_menu_profile_option",
        &[
            ("row_id", &PROFILE_OPTION),
            ("menu_id", &menu),
            ("text", &text),
            ("action", &gossip_option::GOSSIP),
            ("action_menu_id", &action_menu_id),
        ],
    );
}

fn point(shard: &Standalone, entry: u32, x: f32, y: f32, name: &str) {
    shard.insert_row(
        "game_point_of_interest",
        &[
            ("entry", &entry),
            ("x", &x),
            ("y", &y),
            ("icon", &6),
            ("flags", &99),
            ("name", &name),
        ],
    );
}

fn detail(shard: &Standalone, id: u32, scope: u8, owner: u32, poi_id: u32, labels: (&str, &str)) {
    shard.insert_row(
        "game_gossip_option_detail",
        &[
            ("id", &id),
            ("scope", &scope),
            ("owner", &owner),
            ("poi_id", &poi_id),
            ("male_text", &labels.0),
            ("female_text", &labels.1),
        ],
    );
}

fn poi_body(x: f32, y: f32, name: &str) -> Vec<u8> {
    let mut body = 99u32.to_le_bytes().to_vec();
    body.extend(x.to_le_bytes());
    body.extend(y.to_le_bytes());
    body.extend(6u32.to_le_bytes());
    body.extend(0u32.to_le_bytes());
    body.extend(name.as_bytes());
    body.push(0);
    body
}

/// The gossip packets one request returns, in order.
fn gossip_packets(wire: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<(u16, Vec<u8>)> {
    let mut packets = wire
        .call("native_world_receive", json!([opcode, body]))
        .unwrap()
        .packets()
        .to_vec();
    // The Host sends one transaction's packets in id order.
    packets.sort_by_key(|packet| packet.id);
    packets
        .iter()
        .filter_map(|packet| {
            let opcode = packet.opcode?;
            [
                GOSSIP_MESSAGE,
                GOSSIP_COMPLETE,
                GOSSIP_POI,
                LIST_INVENTORY,
                BATTLEFIELD_LIST,
                AUCTION_HELLO,
                LIST_STABLED_PETS,
            ]
            .contains(&opcode)
            .then(|| (opcode, packet.body.clone()))
        })
        .collect()
}

fn hello(wire: &mut ReducerConnection, npc: u64) -> Vec<(u16, Vec<u8>)> {
    gossip_packets(wire, GOSSIP_HELLO, npc.to_le_bytes().to_vec())
}

fn choose_first(wire: &mut ReducerConnection, npc: u64) -> Vec<(u16, Vec<u8>)> {
    let mut body = npc.to_le_bytes().to_vec();
    body.extend(0u32.to_le_bytes());
    gossip_packets(wire, GOSSIP_SELECT_OPTION, body)
}

fn opcodes(packets: &[(u16, Vec<u8>)]) -> Vec<u16> {
    packets.iter().map(|(opcode, _)| *opcode).collect()
}

/// The first option's label: guid, text id, count, then index, icon, coded and the C string.
fn first_label(packets: &[(u16, Vec<u8>)]) -> String {
    assert_eq!(opcodes(packets), [GOSSIP_MESSAGE]);
    let label: Vec<u8> = packets[0].1[22..]
        .iter()
        .copied()
        .take_while(|byte| *byte != 0)
        .collect();
    String::from_utf8(label).unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invalid_indexes_and_out_of_range_clicks_leave_the_displayed_menu_open() {
    let (shard, mut wire, npc) = stage("gossip-option-refusal");
    entry_option(&shard, "Directions", MENU);
    menu_with_option(&shard, MENU, "The bank", 0);
    assert_eq!(first_label(&hello(&mut wire, npc)), "Directions");

    let mut body = npc.to_le_bytes().to_vec();
    body.extend(1u32.to_le_bytes());
    assert!(gossip_packets(&mut wire, GOSSIP_SELECT_OPTION, body).is_empty());

    let x = shard.query_rows("SELECT x FROM game_world_entity WHERE guid = 1")[0]["x"]
        .parse::<f32>()
        .unwrap();
    let move_to = |at: f32| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = {at} WHERE guid = 1"
        ));
    };
    move_to(x + 30.0);
    assert!(choose_first(&mut wire, npc).is_empty());
    move_to(x);
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "The bank");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn choosing_a_direction_option_marks_its_point_of_interest_before_the_next_menu() {
    let (shard, mut wire, npc) = stage("gossip-option-poi");
    entry_option(&shard, "The bank", MENU);
    menu_with_option(&shard, MENU, "The inn", NEXT_MENU);
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &NEXT_MENU), ("text_id", &1)],
    );
    point(&shard, BANK, -8885.5, 640.0, "Stormwind Bank");
    point(&shard, INN, -8867.5, 673.5, "The Gilded Rose");
    detail(
        &shard,
        1,
        gossip_script_scope::ENTRY_OPTION,
        ENTRY_OPTION,
        BANK,
        ("", ""),
    );
    detail(
        &shard,
        2,
        gossip_script_scope::PROFILE_OPTION,
        PROFILE_OPTION,
        INN,
        ("", ""),
    );
    assert_eq!(opcodes(&hello(&mut wire, npc)), [GOSSIP_MESSAGE]);

    let bank = choose_first(&mut wire, npc);
    assert_eq!(opcodes(&bank), [GOSSIP_POI, GOSSIP_MESSAGE]);
    assert_eq!(bank[0].1, poi_body(-8885.5, 640.0, "Stormwind Bank"));

    let inn = choose_first(&mut wire, npc);
    assert_eq!(opcodes(&inn), [GOSSIP_POI, GOSSIP_MESSAGE]);
    assert_eq!(inn[0].1, poi_body(-8867.5, 673.5, "The Gilded Rose"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_option_without_a_point_of_interest_marks_nothing() {
    let (shard, mut wire, npc) = stage("gossip-option-no-poi");
    entry_option(&shard, "Farewell", gossip_option::CLOSE_MENU);
    point(&shard, BANK, -8885.5, 640.0, "Stormwind Bank");
    hello(&mut wire, npc);

    assert_eq!(opcodes(&choose_first(&mut wire, npc)), [GOSSIP_COMPLETE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_female_character_reads_the_female_label_until_the_option_text_changes() {
    let (shard, mut wire, npc) = stage("gossip-option-gender");
    entry_option(&shard, "Well met, sir.", 0);
    detail(
        &shard,
        1,
        gossip_script_scope::ENTRY_OPTION,
        ENTRY_OPTION,
        0,
        ("Well met, sir.", "Well met, madam."),
    );
    shard.assert_sql("UPDATE game_character SET gender = 0 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Well met, sir.");

    shard.assert_sql("UPDATE game_character SET gender = 1 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Well met, madam.");

    // A Package update of the option's text wins over the imported female form.
    shard.assert_sql(&format!(
        "UPDATE game_gossip_option SET text = 'Greetings.' WHERE row_id = {ENTRY_OPTION}"
    ));
    assert_eq!(first_label(&hello(&mut wire, npc)), "Greetings.");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_closing_option_credits_non_event_talk_objectives() {
    let (shard, mut wire, npc) = stage("gossip-talk-credit");
    entry_option(&shard, "Tell me more", 0);
    let normal = 5130040u32;
    let event = normal + 1;
    shard.insert_row(
        "game_quest_event_requirement",
        &[("id", &event), ("quest_entry", &event)],
    );
    for quest in [normal, event] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("quest_level", &1),
                ("title", &"Listen"),
                ("zone_or_sort", &12),
            ],
        );
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &quest),
                ("quest_entry", &quest),
                ("target_entry", &SCENARIO_VENDOR_ENTRY),
                ("required_count", &1),
            ],
        );
        shard.assert_call("debug_grant_quest", &["1", &quest.to_string()]);
    }
    let count = |quest: u32| {
        shard.query_rows(&format!("SELECT counts FROM game_character_quest WHERE character_guid = 1 AND quest_entry = {quest}"))[0]["counts"].trim_matches(['[',']']).split(',').next().unwrap().trim().parse::<u32>().unwrap()
    };
    hello(&mut wire, npc);
    assert!(choose_first(&mut wire, npc).is_empty());
    assert_eq!(count(normal), 0);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_option SET action_menu_id = {} WHERE row_id = {ENTRY_OPTION}",
        gossip_option::CLOSE_MENU
    ));
    assert_eq!(opcodes(&choose_first(&mut wire, npc)), [GOSSIP_COMPLETE]);
    assert_eq!(count(normal), 1);
    assert_eq!(count(event), 0);
}

fn service(shard: &Standalone, npc: u64, flag: u32, action: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        flag | npc_flags::GOSSIP
    ));
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &ENTRY_OPTION),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text", &"Service"),
            ("action", &action),
        ],
    );
}

fn empty_options(packets: &[(u16, Vec<u8>)]) {
    assert_eq!(opcodes(packets), [GOSSIP_MESSAGE]);
    assert_eq!(&packets[0].1[12..16], &0u32.to_le_bytes());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spirit_guide_prepares_the_menu_again_for_a_ghost() {
    let (shard, mut wire, npc) = stage("gossip-spirit-guide");
    service(
        &shard,
        npc,
        npc_flags::SPIRITGUIDE,
        gossip_option::SPIRITGUIDE,
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0, player_flags = {} WHERE guid = 1",
        player_flags::GHOST
    ));
    assert_eq!(first_label(&hello(&mut wire, npc)), "Service");
    shard.assert_sql(&format!(
        "UPDATE game_gossip_option SET text = 'Again' WHERE row_id = {ENTRY_OPTION}"
    ));
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "Again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_stable_option_offers_only_a_hunter_their_pets() {
    let (shard, mut wire, npc) = stage("gossip-stable");
    service(
        &shard,
        npc,
        npc_flags::STABLEMASTER,
        gossip_option::STABLEPET,
    );
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 257 WHERE guid = 1");
    empty_options(&hello(&mut wire, npc));
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 769 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Service");
    let mut body = npc.to_le_bytes().to_vec();
    body.extend([0, 0]);
    assert_eq!(choose_first(&mut wire, npc), [(LIST_STABLED_PETS, body)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auctioneer_option_opens_the_creatures_auction_house() {
    let (shard, mut wire, npc) = stage("gossip-auction-house");
    service(
        &shard,
        npc,
        npc_flags::AUCTIONEER,
        gossip_option::AUCTIONEER,
    );
    shard.insert_row("game_faction_template", &[("id", &5_130_100)]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 5130100 WHERE guid = {npc} OR guid = 1"
    ));
    if shard
        .query_rows("SELECT id FROM game_auction_house WHERE id = 7")
        .is_empty()
    {
        shard.insert_row(
            "game_auction_house",
            &[
                ("id", &7),
                ("deposit_rate", &15),
                ("consignment_rate", &5),
                ("name", &"Neutral"),
            ],
        );
    }
    assert_eq!(first_label(&hello(&mut wire, npc)), "Service");
    let mut body = npc.to_le_bytes().to_vec();
    body.extend(7u32.to_le_bytes());
    assert_eq!(choose_first(&mut wire, npc), [(AUCTION_HELLO, body)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_battlemaster_offers_the_list_only_at_the_battleground_level() {
    use lyracore_shared::battleground::{WARSONG_GULCH, WARSONG_GULCH_MAP};
    let (shard, mut wire, npc) = stage("gossip-battlemaster");
    service(
        &shard,
        npc,
        npc_flags::BATTLEMASTER,
        gossip_option::BATTLEFIELD,
    );
    shard.insert_row(
        "game_battlemaster",
        &[
            ("creature_entry", &SCENARIO_VENDOR_ENTRY),
            ("kind", &WARSONG_GULCH),
        ],
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_battleground_template WHERE kind = {WARSONG_GULCH}"
    ));
    shard.insert_row(
        "game_battleground_template",
        &[
            ("kind", &WARSONG_GULCH),
            ("map_id", &WARSONG_GULCH_MAP),
            ("min_level", &10),
            ("max_level", &60),
        ],
    );
    shard.assert_sql("UPDATE game_character SET level = 9 WHERE guid = 1");
    empty_options(&hello(&mut wire, npc));
    shard.assert_sql("UPDATE game_character SET level = 10 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Service");
    let mut body = npc.to_le_bytes().to_vec();
    body.extend(WARSONG_GULCH_MAP.to_le_bytes());
    body.extend([0; 5]);
    assert_eq!(choose_first(&mut wire, npc), [(BATTLEFIELD_LIST, body)]);
}

fn level_ten_option(shard: &Standalone, action: u32, target: u32) {
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &ENTRY_OPTION),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text", &"Directions"),
            ("action", &action),
            ("action_menu_id", &target),
            ("cond_type", &gossip_condition::LEVEL),
            ("cond_value_1", &10),
            ("cond_value_2", &1),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gm_sees_a_marked_option_only_when_bypassing_its_condition() {
    let (shard, mut wire, npc) = stage("gossip-gm-condition");
    level_ten_option(&shard, gossip_option::GOSSIP, MENU);
    menu_with_option(&shard, MENU, "The bank", 0);
    shard.assert_sql("UPDATE game_world_entity SET level = 9 WHERE guid = 1");
    empty_options(&hello(&mut wire, npc));
    shard.assert_call("set_gm_level", &[r#""Tester""#, "1"]);
    assert_eq!(
        first_label(&hello(&mut wire, npc)),
        "Directions (GM mode is ON)"
    );
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "The bank");
    shard.assert_sql("UPDATE game_world_entity SET level = 10 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Directions");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_displayed_option_keeps_its_condition_result_until_the_next_menu() {
    let (shard, mut wire, npc) = stage("gossip-prepared-condition");
    level_ten_option(&shard, gossip_option::GOSSIP, MENU);
    menu_with_option(&shard, MENU, "The bank", 0);
    shard.assert_sql("UPDATE game_world_entity SET level = 10 WHERE guid = 1");
    assert_eq!(first_label(&hello(&mut wire, npc)), "Directions");
    shard.assert_sql("UPDATE game_world_entity SET level = 9 WHERE guid = 1");
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "The bank");
    empty_options(&hello(&mut wire, npc));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_giver_condition_controls_the_list_without_a_clickable_line() {
    let (shard, mut wire, npc) = stage("gossip-quest-list");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::QUESTGIVER
    ));
    level_ten_option(&shard, gossip_option::QUESTGIVER, 0);
    let quest = 5_130_104;
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("quest_level", &10),
            ("title", &"An errand"),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &quest),
            ("creature_entry", &SCENARIO_VENDOR_ENTRY),
            ("quest_entry", &quest),
            ("role", &0),
        ],
    );
    for (level, quests) in [(9, 0u32), (10, 1)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {level} WHERE guid = 1"
        ));
        let packets = hello(&mut wire, npc);
        empty_options(&packets);
        assert_eq!(&packets[0].1[16..20], &quests.to_le_bytes());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_submenu_requires_any_flag_in_the_imported_mask_when_prepared() {
    let (shard, mut wire, npc) = stage("gossip-profile-mask");
    entry_option(&shard, "Directions", MENU);
    menu_with_option(&shard, MENU, "Repairs", gossip_option::CLOSE_MENU);
    shard.insert_row(
        "game_gossip_option_detail",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::PROFILE_OPTION),
            ("owner", &PROFILE_OPTION),
            ("npc_flags", &(npc_flags::REPAIR | npc_flags::BANKER)),
        ],
    );
    hello(&mut wire, npc);
    let hidden = choose_first(&mut wire, npc);
    assert_eq!(opcodes(&hidden), [GOSSIP_MESSAGE]);
    assert_eq!(&hidden[0].1[12..16], &0u32.to_le_bytes());
    assert!(choose_first(&mut wire, npc).is_empty());

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::REPAIR
    ));
    hello(&mut wire, npc);
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "Repairs");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {GOSSIP_NPC_FLAG} WHERE guid = {npc}"
    ));
    assert_eq!(opcodes(&choose_first(&mut wire, npc)), [GOSSIP_COMPLETE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_armorer_offers_only_the_vendor_line_to_open_inventory() {
    let (shard, mut wire, npc) = stage("gossip-armorer");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::VENDOR | npc_flags::REPAIR
    ));
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &ENTRY_OPTION),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text", &"Show me your stock"),
            ("action", &gossip_option::ARMORER),
        ],
    );
    let menu = hello(&mut wire, npc);
    assert_eq!(first_label(&menu), "I'd like to browse your goods.");
    assert_eq!(&menu[0].1[12..16], &1u32.to_le_bytes());
    let packets = choose_first(&mut wire, npc);
    assert_eq!(opcodes(&packets), [LIST_INVENTORY]);
    assert_eq!(&packets[0].1[..8], &npc.to_le_bytes());
    assert!(packets[0].1[8] > 0);

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::REPAIR
    ));
    empty_options(&hello(&mut wire, npc));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_coded_option_requires_a_nonempty_answer_before_opening_its_submenu() {
    let (shard, mut wire, npc) = stage("gossip-coded");
    let artifact = json!({
        "kind": "script", "version": 1, "package": "test_fixture.gossip",
        "source_hash": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "scripts": [{ "script_id": 100_902, "name": "gossip.answer", "event": "on_gossip_select",
            "priority": 0, "enabled": true,
            "source": "if event.code == 'answer' then grant_xp(event.actor, 1) elseif event.code == '' then grant_xp(event.actor, 2) end" }]
    }).to_string();
    shard.assert_call(
        "apply_package_deltas",
        &["\"script\"", &serde_json::to_string(&artifact).unwrap()],
    );
    let xp = || {
        shard.query_rows("SELECT xp FROM game_world_entity WHERE guid = 1")[0]["xp"]
            .parse::<u32>()
            .unwrap()
    };
    let before = xp();
    entry_option(&shard, "Password", MENU);
    menu_with_option(&shard, MENU, "Welcome", 0);
    shard.insert_row(
        "game_gossip_option_detail",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::ENTRY_OPTION),
            ("owner", &ENTRY_OPTION),
            ("coded", &true),
        ],
    );
    let opened = hello(&mut wire, npc);
    assert_eq!(first_label(&opened), "Password");
    assert_eq!(opened[0].1[21], 1);
    assert!(choose_first(&mut wire, npc).is_empty());
    let mut click = npc.to_le_bytes().to_vec();
    click.extend(0u32.to_le_bytes());
    click.push(0);
    assert!(gossip_packets(&mut wire, GOSSIP_SELECT_OPTION, click.clone()).is_empty());
    assert_eq!(xp(), before);
    click.pop();
    click.extend(b"answer\0");
    let next = gossip_packets(&mut wire, GOSSIP_SELECT_OPTION, click.clone());
    assert_eq!(first_label(&next), "Welcome");
    assert_eq!(next[0].1[21], 0);
    assert_eq!(xp(), before + 1);
    // The submenu option is uncoded, so the same packet must pass an empty code.
    assert!(gossip_packets(&mut wire, GOSSIP_SELECT_OPTION, click).is_empty());
    assert_eq!(xp(), before + 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn vendor_menu_masks_select_direct_or_template_inventory() {
    use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY};

    let (shard, mut wire, npc) = stage("gossip-vendor-mask");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::VENDOR
    ));
    shard.assert_sql(&format!(
        "UPDATE game_npc_vendor SET from_template = true WHERE creature_entry = {SCENARIO_VENDOR_ENTRY} AND item_entry = {FIXTURE_JERKY}"
    ));
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &ENTRY_OPTION),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text", &"Browse"),
            ("action", &gossip_option::VENDOR),
        ],
    );
    for (mask, expected) in [
        (1, vec![FIXTURE_BLADE]),
        (2, vec![FIXTURE_JERKY]),
        (0, vec![FIXTURE_BLADE, FIXTURE_JERKY]),
        (u32::MAX, vec![FIXTURE_BLADE, FIXTURE_JERKY]),
        (4, vec![]),
    ] {
        shard.assert_sql(&format!(
            "UPDATE game_gossip_option SET action_menu_id = {mask} WHERE row_id = {ENTRY_OPTION}"
        ));
        assert_eq!(first_label(&hello(&mut wire, npc)), "Browse");
        let packets = choose_first(&mut wire, npc);
        assert_eq!(opcodes(&packets), [LIST_INVENTORY]);
        let body = &packets[0].1;
        assert_eq!(usize::from(body[8]), expected.len());
        let items = body[9..]
            .chunks_exact(28)
            .map(|row| u32::from_le_bytes(row[4..8].try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(items, expected, "vendor inventory mask {mask}");
    }
}

fn gossip_object(shard: &Standalone, entry: u32, kind: u8, word: usize) -> u64 {
    shard.insert_row(
        "game_gameobject_template",
        &[("entry", &entry), ("type_id", &kind), ("name", &"Tablet")],
    );
    let mut data = vec![0_i32; 24];
    data[word] = MENU as i32;
    shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![(entry, String::new(), data, 5_130_101u32)])
            .unwrap(),
    );
    shard.assert_call(
        "debug_spawn_gameobject_at_feet",
        &["1", &entry.to_string(), "1"],
    );
    lyracore_package_delta::packed_gameobject_spawn_guid(entry)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn object_option_uses_the_object_for_range_and_the_player_for_conjured_items() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::eventai::ScriptTable;
    use lyracore_shared::spell::taxonomy::{E_CREATE_ITEM, P_ITEM_ENTRY, T_TARGET_ALLY};
    use support::{poll_until, POLL_TIMEOUT};

    let (shard, mut wire, _) = stage("object-option-credit");
    let object = gossip_object(&shard, 5_130_035, 2, 3);
    // Outside the second quest's radius but still within interaction distance.
    let x = shard.query_rows("SELECT x FROM game_world_entity WHERE guid = 1")[0]["x"]
        .parse::<f32>()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = 1",
        x + 3.5
    ));
    menu_with_option(&shard, MENU, "Examine", gossip_option::CLOSE_MENU);
    for quest in [4285, 4287] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("quest_level", &1),
                ("title", &"Examine"),
            ],
        );
        shard.insert_row(
            "game_quest_event_requirement",
            &[("id", &quest), ("quest_entry", &quest)],
        );
        shard.assert_call("debug_grant_quest", &["1", &quest.to_string()]);
    }
    for (spell, item) in [(9977, 7970), (9949, 5060)] {
        shard.insert_row(
            "game_item_template",
            &[("entry", &item), ("name", &"Tools"), ("max_stack", &1)],
        );
        shard.insert_row("game_spell", &[("spell_id", &spell), ("name", &"Conjure")]);
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &E_CREATE_ITEM),
                ("base_points", &1),
                ("target", &T_TARGET_ALLY),
                ("p_0", &item),
                ("p_0_kind", &P_ITEM_ENTRY),
            ],
        );
    }
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &2177),
            ("scope", &gossip_script_scope::PROFILE_OPTION),
            ("owner", &PROFILE_OPTION),
            ("script_id", &2177),
        ],
    );
    let script = format!(
        "{},2177;0,0,0,source>source,failure-policy:continue\
         ~0,0,1,selected>source,creature-control:script-quest-event:4285:50:0\
         ~0,0,3,source>optional-selected,creature-control:script-quest-event:4287:1:0\
         ~0,0,5,source>optional-selected,cast-options:9977:1:0:0:0:0\
         ~0,0,7,source>optional-selected,cast-options:9949:1:0:0:0:0",
        ScriptTable::Gossip as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{script:?}")]);
    assert_eq!(
        first_label(&gossip_packets(
            &mut wire,
            0x0b1,
            object.to_le_bytes().to_vec()
        )),
        "Examine"
    );
    assert_eq!(opcodes(&choose_first(&mut wire, object)), [GOSSIP_COMPLETE]);
    let credit = "SELECT quest_entry FROM game_character_quest_event_credit \
                  WHERE character_guid = 1 AND quest_entry = 4285";
    assert!(poll_until(POLL_TIMEOUT, || shard.query_rows(credit).len() == 1));
    let distant = "SELECT failed FROM game_character_quest \
                   WHERE character_guid = 1 AND quest_entry = 4287";
    assert_eq!(shard.query_rows(distant)[0]["failed"], "true");
    for item in [7970, 5060] {
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_item_instance WHERE owner_guid = 1 AND entry = {item}"
                ))
                .len(),
            1
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn object_gossip_checks_directional_reactions_and_nearby_players() {
    let (shard, mut wire, _) = stage("object-reaction");
    let giver = gossip_object(&shard, 5_130_031, 2, 3);
    menu_with_option(&shard, MENU, "Read", 0);
    shard.insert_row(
        "game_faction_template",
        &[("id", &5_130_101), ("enemy_group", &1)],
    );
    shard.insert_row(
        "game_faction_template",
        &[("id", &5_130_102), ("faction_group", &1)],
    );
    shard.assert_sql("UPDATE game_world_entity SET faction_template = 5130102 WHERE guid = 1");
    shard.insert_row(
        "game_gossip_condition",
        &[("condition_id", &5130103), ("kind", &44), ("value_1", &3)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_gossip_menu_profile_option SET cond_type = {}, cond_value_1 = 5130103 WHERE row_id = {PROFILE_OPTION}",
        gossip_condition::REFERENCE
    ));
    let mut open = || gossip_packets(&mut wire, 0x0b1, giver.to_le_bytes().to_vec());
    // The player sees a neutral object, while the object sees a hostile player.
    assert_eq!(first_label(&open()), "Read");
    shard.assert_sql(
        "UPDATE game_gossip_condition SET flags = 2, value_1 = 1 WHERE condition_id = 5130103",
    );
    assert_eq!(first_label(&open()), "Read");
    shard.assert_sql(
        "UPDATE game_gossip_condition SET kind = 56, value_2 = 5 WHERE condition_id = 5130103",
    );
    assert_eq!(first_label(&open()), "Read");
    shard.assert_sql("UPDATE game_gossip_condition SET value_1 = 2 WHERE condition_id = 5130103");
    empty_options(&open());
    shard.assert_sql(
        "UPDATE game_faction_template SET enemy_group = 0, friend_group = 1 WHERE id = 5130101",
    );
    assert_eq!(first_label(&open()), "Read");
    shard.assert_sql(
        "UPDATE game_gossip_condition SET flags = 3, value_1 = 1 WHERE condition_id = 5130103",
    );
    assert_eq!(first_label(&open()), "Read");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn object_gossip_filters_services_and_reverses_script_parties_on_selection() {
    use lyracore_shared::eventai::ScriptTable;
    const USE: u32 = 0x0b1;
    let (shard, mut wire, _) = stage("object-gossip");
    let giver = gossip_object(&shard, 5_130_031, 2, 3);
    let tablet = gossip_object(&shard, 5_130_032, 10, 19);
    menu_with_option(&shard, MENU, "Read", NEXT_MENU);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_menu_profile_option SET option_index = 1, cond_type = {} WHERE row_id = {PROFILE_OPTION}",
        gossip_condition::GAMEOBJECT
    ));
    shard.insert_row(
        "game_gossip_menu_profile_option",
        &[
            ("row_id", &5_130_033),
            ("menu_id", &MENU),
            ("action", &gossip_option::VENDOR),
            ("text", &"Shop"),
        ],
    );
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &NEXT_MENU), ("text_id", &2)],
    );
    shard.insert_row(
        "game_gossip_menu_profile_option",
        &[
            ("row_id", &5_130_034),
            ("menu_id", &NEXT_MENU),
            ("action", &gossip_option::GOSSIP),
            ("text", &"Done"),
            ("action_menu_id", &gossip_option::CLOSE_MENU),
        ],
    );
    let table = ScriptTable::Gossip;
    let mut scripts = Vec::new();
    for (id, scope, owner, text) in [
        (41_u32, gossip_script_scope::PROFILE_GREETING, MENU, 1),
        (42, gossip_script_scope::PROFILE_OPTION, PROFILE_OPTION, 0),
    ] {
        shard.insert_row(
            "game_gossip_script",
            &[
                ("id", &id),
                ("scope", &scope),
                ("owner", &owner),
                ("text_id", &text),
                ("script_id", &id),
            ],
        );
        scripts.push(format!(
            "{},{id};60000,0,0,source>source,failure-policy:continue",
            table as u8
        ));
    }
    shard.assert_call(
        "debug_load_scripts",
        &[&format!("{:?}", scripts.join("\n"))],
    );
    assert_eq!(
        first_label(&gossip_packets(
            &mut wire,
            USE,
            giver.to_le_bytes().to_vec()
        )),
        "Read"
    );
    assert!(choose_first(&mut wire, tablet).is_empty());
    assert_eq!(
        first_label(&gossip_packets(
            &mut wire,
            USE,
            tablet.to_le_bytes().to_vec()
        )),
        "Read"
    );
    assert!(choose_first(&mut wire, giver).is_empty());
    let x = shard.query_rows("SELECT x FROM game_world_entity WHERE guid = 1")[0]["x"]
        .parse::<f32>()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = 1",
        x + 30.0
    ));
    assert!(choose_first(&mut wire, tablet).is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x} WHERE guid = 1"
    ));
    assert_eq!(first_label(&choose_first(&mut wire, tablet)), "Done");
    assert_eq!(opcodes(&choose_first(&mut wire, tablet)), [GOSSIP_COMPLETE]);
    assert!(choose_first(&mut wire, tablet).is_empty());
    for (script, source, target) in [(41, tablet, 1), (42, 1, tablet)] {
        let rows = shard.query_rows(&format!(
            "SELECT selected_guid FROM game_creature_ai_relay_run WHERE relay_id = {} AND source_guid = {source}",
            table.relay_id(script).unwrap()
        ));
        assert_eq!(rows[0]["selected_guid"], target.to_string());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn object_quest_list_uses_the_default_option_condition_and_the_objects_greeting() {
    let (shard, mut wire, _) = stage("object-quest-list");
    let entry = 5_130_031;
    let giver = gossip_object(&shard, entry, 2, 3);
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &MENU), ("text_id", &17)],
    );
    shard.insert_row(
        "game_gossip_menu_profile_option",
        &[
            ("row_id", &PROFILE_OPTION),
            ("menu_id", &0),
            ("action", &gossip_option::QUESTGIVER),
            ("cond_type", &gossip_condition::LEVEL),
            ("cond_value_1", &10),
            ("cond_value_2", &1),
        ],
    );
    let quest = 5_130_104;
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("quest_level", &10),
            ("title", &"An errand"),
        ],
    );
    shard.insert_row(
        "game_gameobject_quest",
        &[
            ("id", &quest),
            ("go_entry", &entry),
            ("quest_entry", &quest),
            ("role", &0),
        ],
    );
    for (level, quests) in [(9, 0u32), (10, 1)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {level} WHERE guid = 1"
        ));
        let packets = gossip_packets(&mut wire, 0x0b1, giver.to_le_bytes().to_vec());
        empty_options(&packets);
        assert_eq!(&packets[0].1[8..12], &17u32.to_le_bytes());
        assert_eq!(&packets[0].1[16..20], &quests.to_le_bytes());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_greeting_runs_once_and_a_zero_menu_direction_stays_selectable() {
    use lyracore_shared::eventai::ScriptTable;
    let (shard, mut wire, npc) = stage("gossip-zero-menu");
    entry_option(&shard, "Directions", MENU);
    menu_with_option(&shard, MENU, "The bank", 0);
    point(&shard, BANK, -8885.5, 640.0, "Stormwind Bank");
    detail(
        &shard,
        1,
        gossip_script_scope::PROFILE_OPTION,
        PROFILE_OPTION,
        BANK,
        ("", ""),
    );
    let table = ScriptTable::Gossip;
    let script = 41_u32;
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &script),
            ("scope", &gossip_script_scope::PROFILE_GREETING),
            ("owner", &MENU),
            ("text_id", &1),
            ("script_id", &script),
        ],
    );
    let steps = format!(
        "{},{script};60000,0,0,source>source,failure-policy:continue",
        table as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{steps:?}")]);

    assert_eq!(first_label(&hello(&mut wire, npc)), "Directions");
    assert_eq!(first_label(&choose_first(&mut wire, npc)), "The bank");
    for _ in 0..2 {
        assert_eq!(
            choose_first(&mut wire, npc),
            [(GOSSIP_POI, poi_body(-8885.5, 640.0, "Stormwind Bank"))]
        );
    }
    let runs = shard.query_rows(&format!(
        "SELECT selected_guid FROM game_creature_ai_relay_run WHERE relay_id = {} AND source_guid = {npc}",
        table.relay_id(script).unwrap()
    ));
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["selected_guid"], "1");
}
