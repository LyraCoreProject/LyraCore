// vmangos d9173eca Player::PrepareGossipMenu and Player::OnGossipSelect, GOSSIP_OPTION_GOSSIP.
mod support;

use lyracore_package_delta::fixture_ids::SCENARIO_VENDOR_ENTRY;
use lyracore_shared::constants::gossip_option;
use lyracore_shared::eventai::gossip_script_scope;
use serde_json::json;
use support::{ReducerConnection, Standalone};

const GOSSIP_HELLO: u32 = 0x17b;
const GOSSIP_SELECT_OPTION: u32 = 0x17c;
const GOSSIP_MESSAGE: u16 = 0x17d;
const GOSSIP_COMPLETE: u16 = 0x17e;
const GOSSIP_POI: u16 = 0x224;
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
            [GOSSIP_MESSAGE, GOSSIP_COMPLETE, GOSSIP_POI]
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
