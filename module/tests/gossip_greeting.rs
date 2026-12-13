mod support;

use lyracore_package_delta::fixture_ids::SCENARIO_VENDOR_ENTRY;
use lyracore_shared::condition::ConditionKind;
use serde_json::json;
use support::{ReducerConnection, Standalone};

const GOSSIP_HELLO: u32 = 0x17b;
const GOSSIP_MESSAGE: u16 = 0x17d;
const GOSSIP_NPC_FLAG: u32 = 1;
const FALLBACK_TEXT: u32 = 5_110_001;
const LOW_TEXT: u32 = 5_110_002;
const HIGH_TEXT: u32 = 5_110_003;
const LOW_CONDITION: u32 = 5_110_010;
const HIGH_CONDITION: u32 = 5_110_020;
const FESTIVAL: u32 = 5_110_030;
const MENU: u32 = 5_110_040;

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
    shard.insert_row(
        "game_gossip_menu",
        &[
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text_id", &FALLBACK_TEXT),
        ],
    );
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    (shard, wire, npc)
}

fn greeting_text(wire: &mut ReducerConnection, npc: u64) -> u32 {
    let packets = wire
        .call(
            "native_world_receive",
            json!([GOSSIP_HELLO, npc.to_le_bytes().to_vec()]),
        )
        .unwrap();
    let message: Vec<_> = packets
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(GOSSIP_MESSAGE))
        .collect();
    assert_eq!(message.len(), 1, "one gossip message per hello");
    u32::from_le_bytes(message[0].body[8..12].try_into().unwrap())
}

fn insert_condition(shard: &Standalone, id: u32, kind: ConditionKind, value1: u32, flags: u8) {
    shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &id),
            ("kind", &kind.code()),
            ("value_1", &value1),
            ("flags", &flags),
        ],
    );
}

fn insert_greeting(shard: &Standalone, row_id: u32, text_id: u32, condition_id: u32) {
    shard.insert_row(
        "game_gossip_greeting",
        &[
            ("row_id", &row_id),
            ("entry", &SCENARIO_VENDOR_ENTRY),
            ("text_id", &text_id),
            ("condition_id", &condition_id),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_greeting_with_a_game_event_condition_shows_while_the_event_runs() {
    let (shard, mut wire, npc) = stage("gossip-greeting-event");
    shard.insert_row(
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
    insert_condition(
        &shard,
        LOW_CONDITION,
        ConditionKind::ActiveGameEvent,
        FESTIVAL,
        0,
    );
    insert_greeting(&shard, 1, LOW_TEXT, LOW_CONDITION);
    assert_eq!(greeting_text(&mut wire, npc), FALLBACK_TEXT);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(greeting_text(&mut wire, npc), LOW_TEXT);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(greeting_text(&mut wire, npc), FALLBACK_TEXT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_satisfied_greeting_with_the_highest_condition_id_wins_and_an_unavailable_one_is_skipped() {
    let (shard, mut wire, npc) = stage("gossip-greeting-highest");
    insert_condition(&shard, LOW_CONDITION, ConditionKind::Always, 0, 0);
    insert_condition(&shard, HIGH_CONDITION, ConditionKind::Always, 0, 0);
    insert_greeting(&shard, 1, HIGH_TEXT, HIGH_CONDITION);
    insert_greeting(&shard, 2, LOW_TEXT, LOW_CONDITION);
    assert_eq!(greeting_text(&mut wire, npc), HIGH_TEXT);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET flags = 1 WHERE condition_id = {HIGH_CONDITION}"
    ));
    assert_eq!(greeting_text(&mut wire, npc), LOW_TEXT);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET flags = 1 WHERE condition_id = {LOW_CONDITION}"
    ));
    assert_eq!(greeting_text(&mut wire, npc), FALLBACK_TEXT);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET flags = 0, kind = 99 WHERE condition_id = {HIGH_CONDITION}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET flags = 0 WHERE condition_id = {LOW_CONDITION}"
    ));
    assert_eq!(greeting_text(&mut wire, npc), LOW_TEXT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_replacement_menu_selects_its_greeting_by_condition_too() {
    let (shard, mut wire, npc) = stage("gossip-greeting-profile");
    insert_condition(&shard, HIGH_CONDITION, ConditionKind::Always, 0, 1);
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &MENU), ("text_id", &FALLBACK_TEXT)],
    );
    shard.insert_row(
        "game_gossip_menu_profile_greeting",
        &[
            ("row_id", &1),
            ("menu_id", &MENU),
            ("text_id", &HIGH_TEXT),
            ("condition_id", &HIGH_CONDITION),
        ],
    );
    let entity = &shard.query_rows(&format!(
        "SELECT map_id,instance_id FROM game_world_entity WHERE guid = {npc}"
    ))[0];
    shard.insert_row(
        "game_creature_gossip_menu_override",
        &[
            ("creature_guid", &npc),
            ("menu_id", &MENU),
            ("map_id", &entity["map_id"]),
            ("instance_id", &entity["instance_id"]),
        ],
    );
    assert_eq!(greeting_text(&mut wire, npc), FALLBACK_TEXT);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET flags = 0 WHERE condition_id = {HIGH_CONDITION}"
    ));
    assert_eq!(greeting_text(&mut wire, npc), HIGH_TEXT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spawn_greeting_only_applies_without_an_entry_menu() {
    let (shard, mut wire, npc) = stage("gossip-spawn-greeting");
    shard.insert_row(
        "game_gossip_spawn_greeting",
        &[("guid", &npc), ("text_id", &HIGH_TEXT)],
    );
    assert_eq!(greeting_text(&mut wire, npc), FALLBACK_TEXT);
    shard.assert_sql(&format!(
        "DELETE FROM game_gossip_menu WHERE entry = {SCENARIO_VENDOR_ENTRY}"
    ));
    assert_eq!(greeting_text(&mut wire, npc), HIGH_TEXT);
    shard.assert_sql(&format!(
        "DELETE FROM game_gossip_spawn_greeting WHERE guid = {npc}"
    ));
    assert_ne!(greeting_text(&mut wire, npc), HIGH_TEXT);
}
