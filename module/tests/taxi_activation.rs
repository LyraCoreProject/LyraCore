mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_INERT, E_SUMMON_PET, M_STUN, P_ENTRY, P_FLAG, P_MECHANIC, T_SELF,
};
use lyracore_shared::trade::event_kind;
use lyracore_test_support::NativePacket;
use serde_json::json;
use support::{number, Standalone};

const FLIGHT_MASTER_ENTRY: u32 = 51_004;
const SOURCE_NODE: u32 = 5_090_301;
const DESTINATION_NODE: u32 = 5_090_302;
const SOURCE_CLIENT_NODE: u32 = 253;
const DESTINATION_CLIENT_NODE: u32 = 254;
const FARE: u32 = 25;
// A flight of 200 s at 32 yd/s outlasts a slow test.
const FLIGHT_YARDS: f32 = 6400.0;
const MISSING_MASTER: u64 = 0xf130_00ff_ffff_ffff;
const ACTIVATE_TAXI: u32 = 0x1ad;
const ACTIVATE_TAXI_EXPRESS: u32 = 0x312;
const CANCEL_COMBAT: u16 = 0x14e;
const ACTIVATE_TAXI_REPLY: u16 = 0x1ae;
const TOGGLE_PVP: u32 = 0x253;
const TAXI_NODE_STATUS_QUERY: u32 = 0x1aa;
const TAXI_NODE_STATUS: u16 = 0x1ab;
const REVERSE_PATH: u32 = 5_090_306;
const UNCATALOGUED_CLIENT_NODE: u32 = 9_999;
const UNVISITED_NODE: u32 = 5_090_307;
const UNVISITED_CLIENT_NODE: u32 = 252;
const UNVISITED_PATH: u32 = 5_090_308;
const ONE_TEAM_NODE: u32 = 5_090_309;
const ONE_TEAM_CLIENT_NODE: u32 = 251;
const OFF_NETWORK_NODE: u32 = 5_090_310;
const OFF_NETWORK_CLIENT_NODE: u32 = 250;
const TAXI_QUERY_AVAILABLE_NODES: u32 = 0x1ac;
const SHOW_TAXI_NODES: u16 = 0x1a9;
const NEW_TAXI_PATH: u16 = 0x1af;
const GOSSIP_HELLO: u32 = 0x17b;
const GOSSIP_MESSAGE: u16 = 0x17d;
const TAXI_GOSSIP_OPTION: u32 = 5_090_393;
const FIRST_VISIT_NODE: u32 = 5_090_311;
const FIRST_VISIT_CLIENT_NODE: u32 = 249;
const FLIGHT_MASTER_QUEST: u32 = 5_090_394;
const FAR_YARDS: f32 = 500.0;
const HORDE_RACE: u32 = 2;
const ALLIANCE_RACE: u32 = 1;
const MOUNT_DISPLAY: u32 = 1147;
const SLOW_CAST: u32 = 5_090_391;
const STUN_SELF: u32 = 5_090_392;
const ENDS_ON_MOUNT: u32 = 5_090_395;
const SNEAK: u32 = 5_090_396;
const PLAY_DEAD: u32 = 5_090_397;
const OUTLASTS_FLIGHT: u32 = 5_090_398;
// `game_spell.aura_interrupt` bit 3, vmangos AURA_INTERRUPT_MOUNT_CANCELS.
const MOUNT_CANCELS: u16 = 0x8;
const CAT_FORM: u32 = 768;
const HOSTILE_FACTION_TEMPLATE: u32 = 14;
const FRIENDLY_FACTION_TEMPLATE: u32 = 1;

// vmangos UnitDefines.h UnitFlags.
const REMOVE_CLIENT_CONTROL: u32 = 0x0000_0004;
const IN_COMBAT: u32 = 0x0008_0000;
const NOT_SELECTABLE: u32 = 0x0200_0000;

fn stage(name: &str, money: u32) -> (Standalone, support::ReducerConnection, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_money", &["1", &money.to_string()]);
    shard.assert_sql(
        "UPDATE game_world_entity SET movement_flags = 0, unit_flags = 0 WHERE guid = 1",
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let master = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {FLIGHT_MASTER_ENTRY}"
    ))[0]["guid"]
        .clone();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = 9 WHERE guid = {master}"
    ));
    let player =
        &shard.query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")[0];
    let (map_id, x, y, z): (u32, f32, f32, f32) = (
        number(player, "map_id"),
        number(player, "x"),
        number(player, "y"),
        number(player, "z"),
    );
    // A node at the origin has no position, so the nodes stand one yard off the Character.
    let node_y = y + 1.0;
    for (id, client_node, node_x) in [
        (SOURCE_NODE, SOURCE_CLIENT_NODE, x),
        (DESTINATION_NODE, DESTINATION_CLIENT_NODE, x + FLIGHT_YARDS),
    ] {
        shard.insert_row(
            "game_taxi_node",
            &[
                ("id", &id),
                ("client_node_id", &client_node),
                ("map_id", &map_id),
                ("x", &node_x),
                ("y", &node_y),
                ("z", &z),
                ("name", &"Activation fixture"),
                ("mount_display_horde", &295),
                ("mount_display_alliance", &MOUNT_DISPLAY),
            ],
        );
    }
    insert_path(&shard);
    for (id, index, node_x) in [(5_090_304u32, 0u32, x), (5_090_305, 1, x + FLIGHT_YARDS)] {
        shard.insert_row(
            "game_taxi_path_node",
            &[
                ("id", &id),
                ("path_id", &5_090_303),
                ("node_index", &index),
                ("map_id", &map_id),
                ("x", &node_x),
                ("y", &y),
                ("z", &z),
                ("flags", &0),
                ("delay_ms", &0),
            ],
        );
    }
    for node in [SOURCE_NODE, DESTINATION_NODE] {
        know(&shard, node);
    }
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    (shard, wire, master)
}

fn insert_path(shard: &Standalone) {
    shard.insert_row(
        "game_taxi_path",
        &[
            ("id", &5_090_303),
            ("source_node_id", &SOURCE_NODE),
            ("destination_node_id", &DESTINATION_NODE),
            ("fare", &FARE),
        ],
    );
}

fn know(shard: &Standalone, node: u32) {
    shard.insert_row(
        "game_character_taxi_node",
        &[("id", &0), ("character_guid", &1), ("node_id", &node)],
    );
}

fn activate(wire: &mut support::ReducerConnection, master: &str) -> Vec<NativePacket> {
    activate_guid(wire, master.parse().unwrap())
}

fn activate_guid(wire: &mut support::ReducerConnection, master: u64) -> Vec<NativePacket> {
    activate_nodes(wire, master, SOURCE_CLIENT_NODE, DESTINATION_CLIENT_NODE)
}

fn activate_nodes(
    wire: &mut support::ReducerConnection,
    master: u64,
    source: u32,
    destination: u32,
) -> Vec<NativePacket> {
    let mut body = master.to_le_bytes().to_vec();
    body.extend(source.to_le_bytes());
    body.extend(destination.to_le_bytes());
    wire.call("native_world_receive", json!([ACTIVATE_TAXI, body]))
        .unwrap()
        .packets()
        .to_vec()
}

fn express(wire: &mut support::ReducerConnection, master: u64, nodes: &[u32]) -> Vec<NativePacket> {
    let mut body = master.to_le_bytes().to_vec();
    body.extend(0u32.to_le_bytes());
    body.extend((nodes.len() as u32).to_le_bytes());
    body.extend(nodes.iter().flat_map(|node| node.to_le_bytes()));
    wire.call("native_world_receive", json!([ACTIVATE_TAXI_EXPRESS, body]))
        .unwrap()
        .packets()
        .to_vec()
}

fn node_status_replies(wire: &mut support::ReducerConnection, master: u64) -> Vec<Vec<u8>> {
    wire.call(
        "native_world_receive",
        json!([TAXI_NODE_STATUS_QUERY, master.to_le_bytes().to_vec()]),
    )
    .unwrap()
    .packets()
    .iter()
    .filter(|packet| packet.opcode == Some(TAXI_NODE_STATUS))
    .map(|packet| packet.body.clone())
    .collect()
}

fn node_status(master: u64, known: bool) -> Vec<u8> {
    let mut body = master.to_le_bytes().to_vec();
    body.push(u8::from(known));
    body
}

fn known_node_status(master: u64) -> Vec<u8> {
    node_status(master, true)
}

fn stun_the_character(shard: &Standalone) {
    const AURA_MOD_STUN: i32 = 12;
    insert_self_spell(shard, STUN_SELF, 0, A_CONTROL, M_STUN, AURA_MOD_STUN);
    shard.assert_call("debug_force_cast", &["1", &STUN_SELF.to_string()]);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {STUN_SELF}"
            ))
            .len(),
        1
    );
}

fn insert_reverse_path(shard: &Standalone) {
    shard.insert_row(
        "game_taxi_path",
        &[
            ("id", &REVERSE_PATH),
            ("source_node_id", &DESTINATION_NODE),
            ("destination_node_id", &SOURCE_NODE),
            ("fare", &FARE),
        ],
    );
}

fn replies(packets: &[NativePacket]) -> Vec<Vec<u8>> {
    packets
        .iter()
        .filter(|packet| packet.opcode == Some(ACTIVATE_TAXI_REPLY))
        .map(|packet| packet.body.clone())
        .collect()
}

fn status(code: u8) -> Vec<u8> {
    vec![code, 0, 0, 0]
}

fn money(shard: &Standalone) -> u32 {
    number(
        &shard.query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0],
        "money",
    )
}

fn flights(shard: &Standalone) -> usize {
    shard
        .query_rows("SELECT character_guid FROM game_active_taxi_flight")
        .len()
}

fn toggle_pvp(wire: &mut support::ReducerConnection, body: &[u8]) {
    wire.call("native_world_receive", json!([TOGGLE_PVP, body]))
        .unwrap();
}

/// The Character's PvP Flag, its `PVP_DESIRED` and whether a countdown runs.
fn pvp_state(shard: &Standalone) -> (bool, bool, bool) {
    let row = &shard
        .query_rows("SELECT unit_flags, player_flags FROM game_world_entity WHERE guid = 1")[0];
    let countdown = !shard
        .query_rows("SELECT scheduled_id FROM game_pvp_flag_timer WHERE character_guid = 1")
        .is_empty();
    (
        number::<u32>(row, "unit_flags") & unit_flags::PVP != 0,
        number::<u32>(row, "player_flags") & player_flags::PVP_DESIRED != 0,
        countdown,
    )
}

fn assert_unchanged(shard: &Standalone, what: &str) {
    assert_eq!((flights(shard), money(shard)), (0, 1000), "{what}");
}

fn column(shard: &Standalone, table: &str, filter: &str, column: &str) -> String {
    shard.query_rows(&format!("SELECT {column} FROM {table} WHERE {filter}"))[0][column].clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flying_character_can_query_node_status_but_cannot_book_again() {
    let (shard, mut wire, master) = stage("taxi-activation-flying", 1000);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - FARE));

    let guid = master.parse().unwrap();
    assert_eq!(
        node_status_replies(&mut wire, guid),
        [known_node_status(guid)]
    );
    assert!(node_status_replies(&mut wire, MISSING_MASTER).is_empty());
    assert!(replies(&activate(&mut wire, &master)).is_empty());
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - FARE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_off_drops_a_pvp_flag_the_character_does_not_want() {
    let (shard, mut wire, master) = stage("taxi-activation-pvp-drop", 1000);
    toggle_pvp(&mut wire, &[]);
    toggle_pvp(&mut wire, &[0]);
    assert_eq!(pvp_state(&shard), (true, false, true));

    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!(
        pvp_state(&shard),
        (false, false, false),
        "vmangos ActivateTaxiPathTo calls UpdatePvP(false, true)"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_off_keeps_the_pvp_flag_of_a_character_that_wants_pvp() {
    let (shard, mut wire, master) = stage("taxi-activation-pvp-keep", 1000);
    toggle_pvp(&mut wire, &[]);

    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!(pvp_state(&shard), (true, true, true));
}

/// A self Aura that keeps the Spell.dbc aura type it comes from in `p1`.
fn insert_flag_aura(shard: &Standalone, spell_id: u32, aura_interrupt: u16, source_aura: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Take-off fixture {spell_id}")),
            ("duration_ms", &600_000u32),
            ("spell_level", &1),
            ("aura_interrupt", &aura_interrupt),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0_kind", &P_FLAG),
            ("p_1", &source_aura),
        ],
    );
}

fn held_spells(shard: &Standalone, spells: &[u32]) -> Vec<u32> {
    let mut held: Vec<u32> = shard
        .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1")
        .iter()
        .map(|row| number(row, "spell_id"))
        .filter(|spell| spells.contains(spell))
        .collect();
    held.sort_unstable();
    held
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_take_off_ends_stealth_and_the_auras_that_mounting_ends() {
    let (shard, mut wire, master) = stage("taxi-activation-auras", 1000);
    // vmangos SPELL_AURA_MOD_STEALTH is 16.
    let fixtures = [
        (ENDS_ON_MOUNT, MOUNT_CANCELS, 0),
        (SNEAK, 0, 16),
        (OUTLASTS_FLIGHT, 0, 0),
    ];
    for (spell, aura_interrupt, source_aura) in fixtures {
        insert_flag_aura(&shard, spell, aura_interrupt, source_aura);
        shard.assert_call("debug_force_cast", &["1", &spell.to_string()]);
    }
    let spells = fixtures.map(|(spell, ..)| spell);
    assert_eq!(held_spells(&shard, &spells), spells);

    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!(held_spells(&shard, &spells), [OUTLASTS_FLIGHT]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn feign_death_blocks_learning_and_booking_but_allows_node_status() {
    let (shard, mut wire, master) = stage("taxi-feign-death", 1000);
    let guid = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        guid,
        (FIRST_VISIT_NODE, FIRST_VISIT_CLIENT_NODE),
        true,
        true,
    );
    insert_flag_aura(&shard, PLAY_DEAD, 0, 66);
    shard.assert_call("debug_force_cast", &["1", &PLAY_DEAD.to_string()]);

    assert!(received_packets(&mut wire, TAXI_QUERY_AVAILABLE_NODES, guid).is_empty());
    assert!(!learned(&shard, FIRST_VISIT_NODE));
    assert_eq!(
        node_status_replies(&mut wire, guid),
        [node_status(guid, false)]
    );
    assert!(replies(&activate(&mut wire, &master)).is_empty());
    assert_eq!(held_spells(&shard, &[PLAY_DEAD]), [PLAY_DEAD]);
    assert_unchanged(&shard, "feigning death");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn pending_logout_refuses_a_flight_before_node_validation_until_cancelled() {
    let (shard, mut wire, master) = stage("taxi-logout", 1000);
    shard.assert_sql("UPDATE game_account SET gm_level = 0 WHERE id = 1");
    shard.assert_sql("UPDATE game_world_entity SET player_flags = 0 WHERE guid = 1");
    wire.call("native_world_receive", json!([0x4b, []]))
        .unwrap();
    let guid = master.parse().unwrap();
    assert!(replies(&express(&mut wire, guid, &[SOURCE_CLIENT_NODE])).is_empty());
    let packets = activate_nodes(
        &mut wire,
        guid,
        SOURCE_CLIENT_NODE,
        UNCATALOGUED_CLIENT_NODE,
    );
    assert_eq!(replies(&packets), [status(7)]);
    assert!(!packets
        .iter()
        .any(|packet| packet.opcode == Some(CANCEL_COMBAT)));
    assert_eq!(replies(&activate(&mut wire, &master)), [status(7)]);
    assert_unchanged(&shard, "pending logout");

    wire.call("native_world_receive", json!([0x4e, []]))
        .unwrap();
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_flight_master_gets_no_reply() {
    let (shard, mut wire, _master) = stage("taxi-activation-missing", 1000);
    assert!(replies(&activate_guid(&mut wire, MISSING_MASTER)).is_empty());
    assert_unchanged(&shard, "a missing flight master");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_request_out_of_range_of_the_flight_master_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-range", 1000);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 500 WHERE guid = {master}"
    ));
    assert!(replies(&activate(&mut wire, &master)).is_empty());
    assert_eq!((flights(&shard), money(&shard)), (0, 1000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_express_request_gets_no_reply_where_vmangos_is_silent() {
    let (shard, mut wire, master) = stage("taxi-activation-express", 1000);
    let master: u64 = master.parse().unwrap();
    let nodes = [SOURCE_CLIENT_NODE, DESTINATION_CLIENT_NODE];
    assert!(replies(&express(&mut wire, MISSING_MASTER, &nodes)).is_empty());
    assert!(replies(&express(&mut wire, master, &[])).is_empty());
    assert!(replies(&express(&mut wire, master, &nodes[..1])).is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 500 WHERE guid = {master}"
    ));
    assert!(replies(&express(&mut wire, master, &nodes)).is_empty());
    assert_unchanged(&shard, "an express request");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_two_node_express_request_flies() {
    let (shard, mut wire, master) = stage("taxi-activation-express-flies", 1000);
    let nodes = [SOURCE_CLIENT_NODE, DESTINATION_CLIENT_NODE];
    assert_eq!(
        replies(&express(&mut wire, master.parse().unwrap(), &nodes)),
        [status(0)]
    );
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - FARE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_hop_express_request_in_combat_gets_status_7() {
    let (shard, mut wire, master) = stage("taxi-activation-express-combat", 1000);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {IN_COMBAT} WHERE guid = 1"
    ));
    let nodes = [
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        SOURCE_CLIENT_NODE,
    ];
    assert_eq!(
        replies(&express(&mut wire, master.parse().unwrap(), &nodes)),
        [status(7)]
    );
    assert_eq!((flights(&shard), money(&shard)), (0, 1000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_hop_express_request_with_an_unvisited_node_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-express-unvisited", 1000);
    let destination = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_taxi_node WHERE id = {DESTINATION_NODE}"
    ))[0];
    let (map_id, x, y, z): (u32, f32, f32, f32) = (
        number(destination, "map_id"),
        number(destination, "x"),
        number(destination, "y"),
        number(destination, "z"),
    );
    // The third node is catalogued and has a path from the second, so only the visit check
    // can keep this request silent.
    shard.insert_row(
        "game_taxi_node",
        &[
            ("id", &UNVISITED_NODE),
            ("client_node_id", &UNVISITED_CLIENT_NODE),
            ("map_id", &map_id),
            ("x", &(x + FLIGHT_YARDS)),
            ("y", &y),
            ("z", &z),
            ("name", &"Unvisited fixture"),
            ("mount_display_horde", &295),
            ("mount_display_alliance", &MOUNT_DISPLAY),
        ],
    );
    shard.insert_row(
        "game_taxi_path",
        &[
            ("id", &UNVISITED_PATH),
            ("source_node_id", &DESTINATION_NODE),
            ("destination_node_id", &UNVISITED_NODE),
            ("fare", &FARE),
        ],
    );
    let nodes = [
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        UNVISITED_CLIENT_NODE,
    ];
    assert!(replies(&express(&mut wire, master.parse().unwrap(), &nodes)).is_empty());
    assert_eq!((flights(&shard), money(&shard)), (0, 1000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_hop_express_request_with_a_leg_without_a_path_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-express-no-path", 1000);
    let nodes = [
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        SOURCE_CLIENT_NODE,
    ];
    assert!(replies(&express(&mut wire, master.parse().unwrap(), &nodes)).is_empty());
    assert_eq!((flights(&shard), money(&shard)), (0, 1000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_hop_express_request_with_a_leg_the_module_cannot_fly_gets_status_2() {
    let (shard, mut wire, master) = stage("taxi-activation-express-multi-hop", 1000);
    // The reverse path has no points, so the Module has no route to fly for the second leg.
    insert_reverse_path(&shard);
    let nodes = [
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        SOURCE_CLIENT_NODE,
    ];
    assert_eq!(
        replies(&express(&mut wire, master.parse().unwrap(), &nodes)),
        [status(2)]
    );
    assert_eq!((flights(&shard), money(&shard)), (0, 1000));
}

const HOP_NODES: [u32; 3] = [5_090_320, 5_090_321, 5_090_322];
const HOP_CLIENT_NODES: [u32; 3] = [245, 246, 247];
const HOP_PATHS: [u32; 2] = [5_090_323, 5_090_324];
const HOP_FARES: [u32; 2] = [25, 30];
const HOP_YARDS: f32 = 64.0;

/// Nodes A, B and C stand 64 yards apart east of the Character. Paths A to B and B to C have
/// three points each, so the joined route is A, A + 32, B + 32, C.
fn insert_hops(shard: &Standalone, known: &[usize]) -> (f32, f32) {
    let player =
        &shard.query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")[0];
    let (map_id, x, y, z): (u32, f32, f32, f32) = (
        number(player, "map_id"),
        number(player, "x"),
        number(player, "y"),
        number(player, "z"),
    );
    for (hop, (id, client_node)) in HOP_NODES.into_iter().zip(HOP_CLIENT_NODES).enumerate() {
        shard.insert_row(
            "game_taxi_node",
            &[
                ("id", &id),
                ("client_node_id", &client_node),
                ("map_id", &map_id),
                ("x", &(x + hop as f32 * HOP_YARDS)),
                ("y", &(y + 1.0)),
                ("z", &z),
                ("name", &"Hop fixture"),
                ("mount_display_horde", &295),
                ("mount_display_alliance", &MOUNT_DISPLAY),
            ],
        );
    }
    for (leg, (path_id, fare)) in HOP_PATHS.into_iter().zip(HOP_FARES).enumerate() {
        shard.insert_row(
            "game_taxi_path",
            &[
                ("id", &path_id),
                ("source_node_id", &HOP_NODES[leg]),
                ("destination_node_id", &HOP_NODES[leg + 1]),
                ("fare", &fare),
            ],
        );
        for index in 0..3u32 {
            shard.insert_row(
                "game_taxi_path_node",
                &[
                    ("id", &(5_090_330 + leg as u32 * 3 + index)),
                    ("path_id", &path_id),
                    ("node_index", &index),
                    ("map_id", &map_id),
                    ("x", &(x + (leg as f32 + index as f32 / 2.0) * HOP_YARDS)),
                    ("y", &y),
                    ("z", &z),
                    ("flags", &0),
                    ("delay_ms", &0),
                ],
            );
        }
    }
    for &hop in known {
        know(shard, HOP_NODES[hop]);
    }
    (x, y + 1.0)
}

fn advance(wire: &mut support::ReducerConnection, ticks: usize) {
    for _ in 0..ticks {
        wire.call("debug_advance_virtual_clock", json!([50_000]))
            .unwrap();
    }
}

fn position(shard: &Standalone) -> (f32, f32) {
    let player = &shard.query_rows("SELECT x, y FROM game_world_entity WHERE guid = 1")[0];
    (number(player, "x"), number(player, "y"))
}

fn onward_legs(shard: &Standalone) -> usize {
    shard
        .query_rows("SELECT id FROM game_taxi_flight_leg")
        .len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_three_node_route_pays_each_leg_on_entry_and_lands_at_the_last_node() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-flies", 1000);
    let (x, node_y) = insert_hops(&shard, &[0, 1, 2]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - 25));

    // The second leg starts one second out, at A + 32; the route lands after four seconds.
    advance(&mut wire, 40);
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - 25 - 30));
    advance(&mut wire, 60);
    assert_eq!((flights(&shard), money(&shard)), (0, 1000 - 25 - 30));
    assert_eq!(position(&shard), (x + 2.0 * HOP_YARDS, node_y));
    assert_eq!(onward_legs(&shard), 0);

    let rows = shard.query_rows(
        "SELECT teleport_counter, teleport_started_micros FROM game_native_player WHERE character_guid = 1",
    );
    let counter: u32 = number(&rows[0], "teleport_counter");
    let started: i64 = number(&rows[0], "teleport_started_micros");
    let mut ack = 1u64.to_le_bytes().to_vec();
    ack.extend(counter.to_le_bytes());
    ack.extend(0u32.to_le_bytes());
    let result = wire
        .call("native_world_receive", json!([0xc7, ack]))
        .unwrap();
    let stamps: Vec<_> = result
        .packets()
        .iter()
        .filter(|p| p.opcode == Some(0xc5))
        .map(|p| {
            assert_eq!(p.body[..2], [1, 1]);
            u32::from_le_bytes(p.body[6..10].try_into().unwrap())
        })
        .collect();
    let now = 1_800_000_000_000u64 + 5000;
    assert!(started > 0 && (started / 1000) < now as i64);
    assert_eq!(stamps, [(started / 1000) as u32, now as u32]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_three_node_route_lands_on_the_real_scheduler() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-real-clock", 1000);
    let (x, node_y) = insert_hops(&shard, &[0, 1, 2]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );

    // A point every 32 yd, one a second, re-arms the route clock at each of them.
    let mut seen_x = Vec::new();
    assert!(support::poll_until(
        std::time::Duration::from_secs(10),
        || {
            let (flown_x, _) = position(&shard);
            if seen_x.last() != Some(&flown_x) {
                seen_x.push(flown_x);
            }
            flights(&shard) == 0
        }
    ));
    assert!(seen_x.len() >= 4, "route clock fired at {seen_x:?}");
    assert_eq!(money(&shard), 1000 - 25 - 30);
    assert_eq!(position(&shard), (x + 2.0 * HOP_YARDS, node_y));
    assert_eq!(onward_legs(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flight_that_lands_in_an_enemy_capital_casts_honorless_target() {
    let (shard, mut wire, master) = stage("taxi-activation-honorless", 1000);
    let (x, node_y) = insert_hops(&shard, &[0, 1, 2]);
    let player = &shard.query_rows("SELECT map_id, z FROM game_world_entity WHERE guid = 1")[0];
    support::orgrimmar(
        &shard,
        shard.shard_name(),
        number(player, "map_id"),
        [x + 2.0 * HOP_YARDS, node_y, number(player, "z")],
    );
    support::honorless_target_spell(&shard, shard.shard_name());
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );
    advance(&mut wire, 40);
    assert!(!support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        1
    ));

    advance(&mut wire, 60);

    assert_eq!(flights(&shard), 0);
    assert!(
        support::holds_honorless_target(&shard, shard.shard_name(), 1),
        "vmangos FlightPathMovementGenerator::Finalize"
    );
    assert_eq!(pvp_state(&shard), (true, false, true));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_route_needs_money_for_every_leg() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-fare", 25 + 30 - 1);
    insert_hops(&shard, &[0, 1, 2]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(3)]
    );
    assert_eq!((flights(&shard), money(&shard)), (0, 25 + 30 - 1));
    assert_eq!(onward_legs(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_route_through_an_unvisited_middle_node_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-unvisited-middle", 1000);
    insert_hops(&shard, &[0, 2]);
    assert!(replies(&express(
        &mut wire,
        master.parse().unwrap(),
        &HOP_CLIENT_NODES
    ))
    .is_empty());
    assert_unchanged(&shard, "an unvisited middle node");
    assert_eq!(onward_legs(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_relog_mid_route_flies_only_the_current_leg_and_never_pays_the_next() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-relog", 1000);
    let (x, node_y) = insert_hops(&shard, &[0, 1, 2]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );
    advance(&mut wire, 10);
    let mut wire = relog(&shard, wire);
    assert_eq!(onward_legs(&shard), 0);

    advance(&mut wire, 60);
    assert_eq!((flights(&shard), money(&shard)), (0, 1000 - 25));
    assert_eq!(position(&shard), (x + HOP_YARDS, node_y));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_relog_on_the_last_leg_lands_at_the_last_node_without_paying_again() {
    let (shard, mut wire, master) = stage("taxi-multi-hop-relog-last-leg", 1000);
    let (x, node_y) = insert_hops(&shard, &[0, 1, 2]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );
    advance(&mut wire, 40);
    assert_eq!(money(&shard), 1000 - 25 - 30);
    let mut wire = relog(&shard, wire);
    assert_eq!(onward_legs(&shard), 0);

    advance(&mut wire, 60);
    assert_eq!((flights(&shard), money(&shard)), (0, 1000 - 25 - 30));
    assert_eq!(position(&shard), (x + 2.0 * HOP_YARDS, node_y));
    assert_eq!(onward_legs(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_taxi_menu_marks_every_known_node_including_one_without_a_direct_path() {
    let (shard, mut wire, master) = stage("taxi-menu-known-mask", 1000);
    insert_hops(&shard, &[0, 1, 2]);
    // Without the stage's source node, hop A is the flight master's nearest node.
    shard.assert_sql(&format!(
        "DELETE FROM game_taxi_node WHERE id = {SOURCE_NODE}"
    ));
    let master: u64 = master.parse().unwrap();
    let menus: Vec<Vec<u8>> = received_packets(&mut wire, TAXI_QUERY_AVAILABLE_NODES, master)
        .into_iter()
        .filter(|(opcode, _)| *opcode == SHOW_TAXI_NODES)
        .map(|(_, body)| body)
        .collect();
    let [menu] = menus.as_slice() else {
        panic!("expected one taxi menu, got {menus:?}");
    };
    assert!(menu.starts_with(&taxi_menu(master, HOP_CLIENT_NODES[0])));
    // The mask follows the 16-byte header; client node n is bit n - 1.
    let mask = &menu[16..];
    for client_node in HOP_CLIENT_NODES {
        let bit = (client_node - 1) as usize;
        assert_ne!(
            mask[bit / 8] & (1 << (bit % 8)),
            0,
            "client node {client_node}"
        );
    }
}

fn relog(shard: &Standalone, wire: support::ReducerConnection) -> support::ReducerConnection {
    drop(wire);
    assert!(support::poll_until(
        std::time::Duration::from_secs(5),
        || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()
    ));
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn not_enough_money_cancels_combat_before_status_3() {
    let (shard, mut wire, master) = stage("taxi-activation-fare", FARE - 1);
    let packets = activate(&mut wire, &master);
    let booking: Vec<_> = packets
        .iter()
        .filter_map(|packet| packet.opcode)
        .filter(|&opcode| matches!(opcode, CANCEL_COMBAT | ACTIVATE_TAXI_REPLY))
        .collect();
    assert_eq!(booking, [CANCEL_COMBAT, ACTIVATE_TAXI_REPLY]);
    assert_eq!(replies(&packets), [status(3)]);
    assert_eq!((flights(&shard), money(&shard)), (0, FARE - 1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_paid_flight_dismisses_the_pet_and_clears_extra_attacks() {
    use lyracore_package_delta::fixture_ids::FIXTURE_JERKY;

    const SUMMON: u32 = 5_090_399;
    let (shard, mut wire, master) = stage("taxi-activation-pet", FARE - 1);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SUMMON),
            ("name", &"Summon wolf"),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON, 0)),
            ("spell_id", &SUMMON),
            ("effect_index", &0),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
    shard.assert_call("debug_force_cast_at", &["1", &SUMMON.to_string(), "1"]);
    // Pet::Unsummon reads the spell's current reagents at dismissal.
    shard.insert_row(
        "game_spell_reagent",
        &[
            ("id", &(u64::from(SUMMON) << 3)),
            ("spell_id", &SUMMON),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &2),
        ],
    );
    let refunded = || {
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
        ))
    };
    shard.insert_row("game_extra_attack", &[("attacker_guid", &1), ("count", &2)]);
    let extra_attacks =
        || shard.query_rows("SELECT * FROM game_extra_attack WHERE attacker_guid = 1");
    let pet = lyracore_shared::guid::character_pet(1);
    let live_pet = || {
        shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {pet}"
        ))
    };
    assert_eq!(live_pet().len(), 1);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(3)]);
    assert_eq!(live_pet().len(), 1);
    assert_eq!(extra_attacks().len(), 1);
    assert!(refunded().is_empty());

    shard.assert_call("debug_set_money", &["1", &FARE.to_string()]);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert!(live_pet().is_empty());
    assert!(extra_attacks().is_empty());
    assert_eq!(refunded()[0]["stack_count"], "2");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_refusal_vmangos_answers_gets_its_status() {
    let (shard, mut wire, master) = stage("taxi-activation-statuses", 1000);
    let source_at = |axis: &str| -> f32 {
        column(
            &shard,
            "game_taxi_node",
            &format!("id = {SOURCE_NODE}"),
            axis,
        )
        .parse()
        .unwrap()
    };
    let (source_x, source_y, source_z) = (source_at("x"), source_at("y"), source_at("z"));
    let player_map = column(&shard, "game_world_entity", "guid = 1", "map_id");
    let node = |assignment: String| {
        format!("UPDATE game_taxi_node SET {assignment} WHERE id = {SOURCE_NODE}")
    };
    let player =
        |assignment: &str| format!("UPDATE game_world_entity SET {assignment} WHERE guid = 1");
    let cases = [
        (
            "in combat",
            player(&format!("unit_flags = {IN_COMBAT}")),
            player("unit_flags = 0"),
            7,
        ),
        (
            "in combat and mounted, which vmangos checks first",
            player(&format!(
                "unit_flags = {IN_COMBAT}, mount_display_id = {MOUNT_DISPLAY}"
            )),
            player("unit_flags = 0, mount_display_id = 0"),
            7,
        ),
        (
            "mounted",
            player(&format!("mount_display_id = {MOUNT_DISPLAY}")),
            player("mount_display_id = 0"),
            8,
        ),
        (
            "source node out of reach",
            node(format!("x = {}", source_x + 100.0)),
            node(format!("x = {source_x}")),
            4,
        ),
        (
            "source node on another map",
            node("map_id = 999".into()),
            node(format!("map_id = {player_map}")),
            4,
        ),
        (
            "source node without a position",
            node("x = 0, y = 0, z = 0".into()),
            node(format!("x = {source_x}, y = {source_y}, z = {source_z}")),
            1,
        ),
        (
            "no mount display",
            node("mount_display_horde = 0, mount_display_alliance = 0".into()),
            node(format!(
                "mount_display_horde = 295, mount_display_alliance = {MOUNT_DISPLAY}"
            )),
            1,
        ),
        (
            "an unsupported route",
            "UPDATE game_taxi_path_node SET delay_ms = 1 WHERE id = 5090304".into(),
            "UPDATE game_taxi_path_node SET delay_ms = 0 WHERE id = 5090304".into(),
            2,
        ),
    ];
    for (what, set, reset, expected) in cases {
        shard.assert_sql(&set);
        assert_eq!(
            replies(&activate(&mut wire, &master)),
            [status(expected)],
            "{what}"
        );
        assert_unchanged(&shard, what);
        shard.assert_sql(&reset);
    }
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_casting_character_gets_status_7() {
    let (shard, mut wire, master) = stage("taxi-activation-casting", 1000);
    insert_self_spell(&shard, SLOW_CAST, 60_000, A_INERT, 0, 0);
    shard.assert_call("debug_begin_cast", &["1", &SLOW_CAST.to_string(), "1"]);
    assert_eq!(
        shard
            .query_rows("SELECT caster_guid FROM game_pending_cast")
            .len(),
        1
    );
    assert_eq!(replies(&activate(&mut wire, &master)), [status(7)]);
    assert_unchanged(&shard, "a casting Character");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shapeshifted_character_gets_status_9() {
    let (shard, mut wire, master) = stage("taxi-activation-shapeshifted", 1000);
    shard.assert_call("debug_seed_druid_forms", &[]);
    shard.assert_call("debug_force_cast", &["1", &CAT_FORM.to_string()]);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(9)]);
    assert_unchanged(&shard, "a shapeshifted Character");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_moving_character_still_gets_its_flight() {
    let (shard, mut wire, master) = stage("taxi-activation-moving", 1000);
    shard.assert_sql("UPDATE game_world_entity SET movement_flags = 1 WHERE guid = 1");
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - FARE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sitting_character_still_gets_its_flight() {
    let (shard, mut wire, master) = stage("taxi-activation-sitting", 1000);
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_1 = 1 WHERE guid = 1");
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!((flights(&shard), money(&shard)), (1, 1000 - FARE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flight_master_that_cannot_be_used_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-master", 1000);
    // A hostile flight master must not pull the Character into combat before the last case.
    shard.clear_schedule("game_creature_move_schedule");
    let entity = |assignment: &str| {
        format!("UPDATE game_world_entity SET {assignment} WHERE guid = {master}")
    };
    let health = column(
        &shard,
        "game_world_entity",
        &format!("guid = {master}"),
        "health",
    );
    let faction = column(
        &shard,
        "game_world_entity",
        &format!("guid = {master}"),
        "faction_template",
    );
    seed_hostile_factions(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {FRIENDLY_FACTION_TEMPLATE} WHERE guid = 1"
    ));
    let cases = [
        (
            "dead",
            entity("dead = true, health = 0"),
            entity(&format!("dead = false, health = {health}")),
        ),
        (
            "not a flight master",
            entity("npc_flags = 0"),
            entity("npc_flags = 9"),
        ),
        (
            "not selectable",
            entity(&format!("unit_flags = {NOT_SELECTABLE}")),
            entity("unit_flags = 0"),
        ),
        (
            "in combat",
            entity(&format!("unit_flags = {IN_COMBAT}")),
            entity("unit_flags = 0"),
        ),
        (
            "hostile",
            entity(&format!("faction_template = {HOSTILE_FACTION_TEMPLATE}")),
            entity(&format!("faction_template = {faction}")),
        ),
    ];
    for (what, set, reset) in cases {
        shard.assert_sql(&set);
        assert!(
            replies(&activate(&mut wire, &master)).is_empty(),
            "a flight master that is {what}"
        );
        assert_unchanged(&shard, what);
        shard.assert_sql(&reset);
    }
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_cannot_interact_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-character", 1000);
    let health = column(&shard, "game_world_entity", "guid = 1", "health");
    let player =
        |assignment: &str| format!("UPDATE game_world_entity SET {assignment} WHERE guid = 1");
    let cases = [
        (
            "dead",
            player("dead = true, health = 0"),
            player(&format!("dead = false, health = {health}")),
        ),
        (
            "without client control",
            player(&format!("unit_flags = {REMOVE_CLIENT_CONTROL}")),
            player("unit_flags = 0"),
        ),
    ];
    for (what, set, reset) in cases {
        shard.assert_sql(&set);
        assert!(
            replies(&activate(&mut wire, &master)).is_empty(),
            "a Character that is {what}"
        );
        assert_unchanged(&shard, what);
        shard.assert_sql(&reset);
    }
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stunned_character_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-stunned", 1000);
    stun_the_character(&shard);
    assert!(replies(&activate(&mut wire, &master)).is_empty());
    assert_unchanged(&shard, "a stunned Character");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_node_vmangos_does_not_accept_gets_no_reply() {
    let (shard, mut wire, master) = stage("taxi-activation-nodes", 1000);
    let master: u64 = master.parse().unwrap();
    let silent = |wire: &mut support::ReducerConnection, source, destination, what: &str| {
        assert!(
            replies(&activate_nodes(wire, master, source, destination)).is_empty(),
            "{what}"
        );
        assert_unchanged(&shard, what);
    };
    silent(
        &mut wire,
        SOURCE_CLIENT_NODE,
        SOURCE_CLIENT_NODE,
        "the same node twice",
    );
    silent(
        &mut wire,
        SOURCE_CLIENT_NODE,
        UNCATALOGUED_CLIENT_NODE,
        "a node outside the catalogue",
    );

    shard.assert_sql("DELETE FROM game_taxi_path WHERE id = 5090303");
    silent(
        &mut wire,
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        "two nodes without a path",
    );
    insert_path(&shard);

    shard.assert_sql(&format!(
        "DELETE FROM game_character_taxi_node WHERE node_id = {DESTINATION_NODE}"
    ));
    silent(
        &mut wire,
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        "an unvisited destination",
    );
    know(&shard, DESTINATION_NODE);

    shard.assert_sql(&format!(
        "DELETE FROM game_character_taxi_node WHERE node_id = {SOURCE_NODE}"
    ));
    silent(
        &mut wire,
        SOURCE_CLIENT_NODE,
        DESTINATION_CLIENT_NODE,
        "an unvisited source",
    );
    know(&shard, SOURCE_NODE);

    assert_eq!(
        replies(&activate(&mut wire, &master.to_string())),
        [status(0)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn refusals_come_in_the_vmangos_order() {
    let (shard, mut wire, master) = stage("taxi-activation-order", 1000);
    let player = |assignment: &str| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET {assignment} WHERE guid = 1"
        ))
    };
    let source_x: f32 = column(
        &shard,
        "game_taxi_node",
        &format!("id = {SOURCE_NODE}"),
        "x",
    )
    .parse()
    .unwrap();

    player(&format!("unit_flags = {IN_COMBAT}"));
    shard.assert_sql(&format!(
        "DELETE FROM game_character_taxi_node WHERE node_id = {DESTINATION_NODE}"
    ));
    assert_eq!(
        replies(&activate(&mut wire, &master)),
        [status(7)],
        "combat comes before an unknown node"
    );
    know(&shard, DESTINATION_NODE);

    player(&format!(
        "unit_flags = {}",
        IN_COMBAT | REMOVE_CLIENT_CONTROL
    ));
    assert_eq!(
        replies(&activate(&mut wire, &master)),
        [status(7)],
        "combat comes before the lack of client control"
    );

    player(&format!(
        "unit_flags = 0, mount_display_id = {MOUNT_DISPLAY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_taxi_node SET x = {} WHERE id = {SOURCE_NODE}",
        source_x + 100.0
    ));
    assert_eq!(
        replies(&activate(&mut wire, &master)),
        [status(8)],
        "a mount comes before the reach of the source node"
    );
    assert_unchanged(&shard, "an ordered refusal");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stunned_character_still_gets_the_node_status() {
    let (shard, mut wire, master) = stage("taxi-activation-status-stunned", 1000);
    stun_the_character(&shard);
    let master: u64 = master.parse().unwrap();
    assert_eq!(
        node_status_replies(&mut wire, master),
        [known_node_status(master)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flight_master_in_combat_still_gets_the_node_status() {
    let (shard, mut wire, master) = stage("taxi-activation-status-combat", 1000);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {IN_COMBAT} WHERE guid = {master}"
    ));
    let master: u64 = master.parse().unwrap();
    assert_eq!(
        node_status_replies(&mut wire, master),
        [known_node_status(master)]
    );
}

fn insert_node_at_master(
    shard: &Standalone,
    master: u64,
    (id, client_node): (u32, u32),
    own_mount_alliance: bool,
    in_taxi_network: bool,
) {
    let flight_master = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {master}"
    ))[0];
    let (map_id, x, y, z): (u32, f32, f32, f32) = (
        number(flight_master, "map_id"),
        number(flight_master, "x"),
        number(flight_master, "y"),
        number(flight_master, "z"),
    );
    // The importer fills the Alliance display from the Horde entry; only the flags differ.
    shard.insert_row(
        "game_taxi_node",
        &[
            ("id", &id),
            ("client_node_id", &client_node),
            ("map_id", &map_id),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            ("name", &"Nearest-node fixture"),
            ("mount_display_horde", &295),
            ("mount_display_alliance", &295),
            ("own_mount_horde", &true),
            ("own_mount_alliance", &own_mount_alliance),
            ("in_taxi_network", &in_taxi_network),
        ],
    );
}

fn set_race(shard: &Standalone, race: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {race} WHERE guid = 1"
    ));
}

fn received_packets(
    wire: &mut support::ReducerConnection,
    opcode: u32,
    master: u64,
) -> Vec<(u16, Vec<u8>)> {
    wire.call(
        "native_world_receive",
        json!([opcode, master.to_le_bytes().to_vec()]),
    )
    .unwrap()
    .packets()
    .iter()
    .map(|packet| (packet.opcode.unwrap(), packet.body.clone()))
    .collect()
}

fn taxi_menu_prefixes(wire: &mut support::ReducerConnection, master: u64) -> Vec<Vec<u8>> {
    received_packets(wire, TAXI_QUERY_AVAILABLE_NODES, master)
        .into_iter()
        .filter(|(opcode, _)| *opcode == SHOW_TAXI_NODES)
        .map(|(_, body)| body[..16].to_vec())
        .collect()
}

fn taxi_menu(master: u64, source_client_node: u32) -> Vec<u8> {
    let mut prefix = 1u32.to_le_bytes().to_vec();
    prefix.extend(master.to_le_bytes());
    prefix.extend(source_client_node.to_le_bytes());
    prefix
}

fn learned(shard: &Standalone, node: u32) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_character_taxi_node WHERE character_guid = 1 AND node_id = {node}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_node_status_skips_a_node_without_a_mount_for_the_characters_team() {
    let (shard, mut wire, master) = stage("taxi-activation-status-team", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (ONE_TEAM_NODE, ONE_TEAM_CLIENT_NODE),
        false,
        true,
    );
    for (race, known) in [(HORDE_RACE, false), (ALLIANCE_RACE, true)] {
        set_race(&shard, race);
        assert_eq!(
            node_status_replies(&mut wire, master),
            [node_status(master, known)],
            "race {race}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_node_status_skips_a_node_outside_the_taxi_network() {
    let (shard, mut wire, master) = stage("taxi-activation-status-network", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (OFF_NETWORK_NODE, OFF_NETWORK_CLIENT_NODE),
        true,
        false,
    );
    assert_eq!(
        node_status_replies(&mut wire, master),
        [known_node_status(master)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_taxi_menu_opens_on_the_nearest_node_however_far() {
    let (shard, mut wire, master) = stage("taxi-activation-menu-far", 1000);
    let master: u64 = master.parse().unwrap();
    // The seeded Northshire nodes stand within 10 yards of the master; without them only the
    // far node qualifies, which the old 10-yard lookup refused.
    shard.assert_sql("DELETE FROM game_taxi_node WHERE id = 5090100");
    shard.assert_sql("DELETE FROM game_taxi_node WHERE id = 5090101");
    let x: f32 = number(
        &shard.query_rows(&format!(
            "SELECT x FROM game_taxi_node WHERE id = {SOURCE_NODE}"
        ))[0],
        "x",
    );
    shard.assert_sql(&format!(
        "UPDATE game_taxi_node SET x = {} WHERE id = {SOURCE_NODE}",
        x + FAR_YARDS
    ));
    assert_eq!(
        taxi_menu_prefixes(&mut wire, master),
        [taxi_menu(master, SOURCE_CLIENT_NODE)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_taxi_menu_opens_on_and_teaches_the_node_with_the_characters_team_mount() {
    let (shard, mut wire, master) = stage("taxi-activation-menu-team", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (ONE_TEAM_NODE, ONE_TEAM_CLIENT_NODE),
        false,
        true,
    );
    set_race(&shard, ALLIANCE_RACE);
    assert_eq!(
        taxi_menu_prefixes(&mut wire, master),
        [taxi_menu(master, SOURCE_CLIENT_NODE)]
    );
    assert!(!learned(&shard, ONE_TEAM_NODE));
    set_race(&shard, HORDE_RACE);
    assert!(taxi_menu_prefixes(&mut wire, master).is_empty());
    assert!(learned(&shard, ONE_TEAM_NODE));
    assert_eq!(
        taxi_menu_prefixes(&mut wire, master),
        [taxi_menu(master, ONE_TEAM_CLIENT_NODE)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_taxi_menu_opens_on_and_teaches_only_a_node_in_the_taxi_network() {
    let (shard, mut wire, master) = stage("taxi-activation-menu-network", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (OFF_NETWORK_NODE, OFF_NETWORK_CLIENT_NODE),
        true,
        false,
    );
    assert_eq!(
        taxi_menu_prefixes(&mut wire, master),
        [taxi_menu(master, SOURCE_CLIENT_NODE)]
    );
    assert!(!learned(&shard, OFF_NETWORK_NODE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_first_visit_teaches_the_node_and_announces_the_path_without_a_menu() {
    let (shard, mut wire, master) = stage("taxi-activation-first-visit", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (FIRST_VISIT_NODE, FIRST_VISIT_CLIENT_NODE),
        true,
        true,
    );
    assert!(!learned(&shard, FIRST_VISIT_NODE));
    assert_eq!(
        received_packets(&mut wire, TAXI_QUERY_AVAILABLE_NODES, master),
        [
            (NEW_TAXI_PATH, Vec::new()),
            (TAXI_NODE_STATUS, known_node_status(master)),
        ]
    );
    assert!(learned(&shard, FIRST_VISIT_NODE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_visit_opens_the_menu_and_announces_nothing() {
    let (shard, mut wire, master) = stage("taxi-activation-second-visit", 1000);
    let master: u64 = master.parse().unwrap();
    insert_node_at_master(
        &shard,
        master,
        (FIRST_VISIT_NODE, FIRST_VISIT_CLIENT_NODE),
        true,
        true,
    );
    received_packets(&mut wire, TAXI_QUERY_AVAILABLE_NODES, master);
    let visit = received_packets(&mut wire, TAXI_QUERY_AVAILABLE_NODES, master);
    assert_eq!(
        visit.iter().map(|(opcode, _)| *opcode).collect::<Vec<_>>(),
        [SHOW_TAXI_NODES]
    );
    assert!(visit[0]
        .1
        .starts_with(&taxi_menu(master, FIRST_VISIT_CLIENT_NODE)));
}

fn give_the_flight_master_a_taxi_gossip_option(shard: &Standalone) {
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &TAXI_GOSSIP_OPTION),
            ("entry", &FLIGHT_MASTER_ENTRY),
            ("text", &"I'd like to fly."),
            ("action", &lyracore_shared::constants::gossip_option::TAXI),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_first_gossip_hello_teaches_the_node_and_opens_no_gossip_menu() {
    let (shard, mut wire, master) = stage("taxi-activation-first-hello", 1000);
    let master: u64 = master.parse().unwrap();
    give_the_flight_master_a_taxi_gossip_option(&shard);
    insert_node_at_master(
        &shard,
        master,
        (FIRST_VISIT_NODE, FIRST_VISIT_CLIENT_NODE),
        true,
        true,
    );
    assert_eq!(
        received_packets(&mut wire, GOSSIP_HELLO, master),
        [
            (NEW_TAXI_PATH, Vec::new()),
            (TAXI_NODE_STATUS, known_node_status(master)),
        ]
    );
    assert!(learned(&shard, FIRST_VISIT_NODE));
    let hello = received_packets(&mut wire, GOSSIP_HELLO, master);
    assert_eq!(
        hello.iter().map(|(opcode, _)| *opcode).collect::<Vec<_>>(),
        [GOSSIP_MESSAGE]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_first_gossip_hello_at_a_quest_giver_teaches_the_node_and_still_opens_the_gossip_menu() {
    let (shard, mut wire, master) = stage("taxi-activation-first-hello-quest", 1000);
    let master: u64 = master.parse().unwrap();
    give_the_flight_master_a_taxi_gossip_option(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {master}",
        9 | lyracore_shared::constants::npc_flags::QUESTGIVER
    ));
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &FLIGHT_MASTER_QUEST),
            ("quest_level", &1),
            ("title", &"Flight master quest"),
            ("zone_or_sort", &12),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &u64::from(FLIGHT_MASTER_QUEST)),
            ("creature_entry", &FLIGHT_MASTER_ENTRY),
            ("quest_entry", &FLIGHT_MASTER_QUEST),
        ],
    );
    insert_node_at_master(
        &shard,
        master,
        (FIRST_VISIT_NODE, FIRST_VISIT_CLIENT_NODE),
        true,
        true,
    );
    let hello = received_packets(&mut wire, GOSSIP_HELLO, master);
    assert_eq!(
        hello.iter().map(|(opcode, _)| *opcode).collect::<Vec<_>>(),
        [NEW_TAXI_PATH, TAXI_NODE_STATUS, GOSSIP_MESSAGE]
    );
    assert!(learned(&shard, FIRST_VISIT_NODE));
}

fn insert_self_spell(
    shard: &Standalone,
    spell_id: u32,
    cast_time_ms: u32,
    kind: u8,
    mechanic: i32,
    source_aura: i32,
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Taxi fixture {spell_id}")),
            ("school_mask", &1u8),
            ("range_yd", &30),
            ("is_negative", &false),
            ("cast_time_ms", &cast_time_ms),
            ("duration_ms", &600_000u32),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("effect_index", &0u8),
            ("kind", &kind),
            ("target", &T_SELF),
            ("p_0", &mechanic),
            ("p_0_kind", &P_MECHANIC),
            ("p_1", &source_aura),
        ],
    );
}

fn seed_hostile_factions(shard: &Standalone) {
    for (id, faction, group, friends, enemies) in [(1, 1, 3, 2, 12), (14, 16, 8, 0, 1)] {
        shard.assert_sql(&format!(
            "DELETE FROM game_faction_template WHERE id = {id}"
        ));
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &faction),
                ("faction_group", &group),
                ("friend_group", &friends),
                ("enemy_group", &enemies),
            ],
        );
    }
}

const DISCOUNT_TEMPLATE: u32 = 5_090_501;
const STORMWIND_FACTION: u32 = 72;
const FIXTURE_FACTION: u32 = 50900;
const NON_CAPITAL_FACTION: u32 = 5_090_502;
const PRICED_FARES: [u32; 2] = [1000, 2000];

/// The flight master serves for `faction`, and each hop's fare is a round `PRICED_FARES` figure.
fn price_flights_at(shard: &Standalone, master: &str, faction: u32) {
    shard.insert_row(
        "game_faction_template",
        &[("id", &DISCOUNT_TEMPLATE), ("faction", &faction)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {DISCOUNT_TEMPLATE} WHERE guid = {master}"
    ));
    for (path, fare) in HOP_PATHS.into_iter().zip(PRICED_FARES) {
        shard.assert_sql(&format!(
            "UPDATE game_taxi_path SET fare = {fare} WHERE id = {path}"
        ));
    }
}

fn set_honor(shard: &Standalone, rank_points: &str) {
    shard.assert_call("debug_set_honor", &["1", rank_points, "0", "0"]);
}

fn fly_the_first_leg(wire: &mut support::ReducerConnection, master: &str) {
    assert_eq!(
        replies(&express(
            wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES[..2]
        )),
        [status(0)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_honored_character_pays_ten_percent_less_for_a_flight() {
    let (shard, mut wire, master) = stage("taxi-fare-honored", 10_000);
    insert_hops(&shard, &[0, 1]);
    price_flights_at(&shard, &master, FIXTURE_FACTION);
    shard.assert_call(
        "debug_grant_reputation",
        &["1", &FIXTURE_FACTION.to_string(), "9000"],
    );

    fly_the_first_leg(&mut wire, &master);

    assert_eq!(
        money(&shard),
        10_000 - 900,
        "vmangos GetReputationPriceDiscount"
    );
    assert_eq!(
        column(
            &shard,
            "game_active_taxi_flight",
            "character_guid = 1",
            "fare"
        ),
        "900"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rank_three_character_pays_five_percent_less_at_a_capital_flight_master() {
    let (shard, mut wire, master) = stage("taxi-fare-rank-three", 10_000);
    insert_hops(&shard, &[0, 1]);
    price_flights_at(&shard, &master, STORMWIND_FACTION);
    set_honor(&shard, "5000.0");

    fly_the_first_leg(&mut wire, &master);

    assert_eq!(money(&shard), 10_000 - 950);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rank_four_character_pays_full_fare_at_a_flight_master_outside_the_capitals() {
    let (shard, mut wire, master) = stage("taxi-fare-rank-four-other-faction", 10_000);
    insert_hops(&shard, &[0, 1]);
    price_flights_at(&shard, &master, NON_CAPITAL_FACTION);
    set_honor(&shard, "10000.0");

    fly_the_first_leg(&mut wire, &master);

    assert_eq!(money(&shard), 10_000 - 1000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rank_four_route_pays_every_leg_at_ten_percent_off() {
    let (shard, mut wire, master) = stage("taxi-fare-rank-four-route", 10_000);
    insert_hops(&shard, &[0, 1, 2]);
    price_flights_at(&shard, &master, STORMWIND_FACTION);
    set_honor(&shard, "10000.0");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(0)]
    );
    assert_eq!((flights(&shard), money(&shard)), (1, 10_000 - 900));

    advance(&mut wire, 40);
    assert_eq!((flights(&shard), money(&shard)), (1, 10_000 - 900 - 1800));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_route_needs_the_discounted_money_for_every_leg() {
    let (shard, mut wire, master) = stage("taxi-fare-discounted-route-money", 900 + 1800 - 1);
    insert_hops(&shard, &[0, 1, 2]);
    price_flights_at(&shard, &master, STORMWIND_FACTION);
    set_honor(&shard, "10000.0");
    assert_eq!(
        replies(&express(
            &mut wire,
            master.parse().unwrap(),
            &HOP_CLIENT_NODES
        )),
        [status(3)]
    );
    assert_eq!((flights(&shard), money(&shard)), (0, 900 + 1800 - 1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taking_off_cancels_a_trade_and_neither_side_opens_one_during_the_flight() {
    const INITIATE_TRADE: u32 = 0x116;
    let (shard, mut wire, master) = stage("taxi-trade", FARE - 1);
    shard.clear_schedule("game_event_reaper_schedule");
    shard.assert_call(
        "create_character",
        &["1", "\"Trader\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let trader = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Trader'")[0]
        ["guid"]
        .clone();
    shard.assert_call("debug_spawn_player_entity", &[&trader]);
    let at = &shard.query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")[0];
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {}, x = {}, y = {}, z = {} WHERE guid = {trader}",
        at["map_id"], at["x"], at["y"], at["z"]
    ));
    let initiate = json!([
        INITIATE_TRADE,
        trader.parse::<u64>().unwrap().to_le_bytes().to_vec()
    ]);
    let sessions = || shard.query_rows("SELECT id FROM game_trade_session").len();
    let events = |recipient: &str, kind: u8| {
        shard
            .query_rows(&format!(
                "SELECT id FROM game_trade_event \
                 WHERE recipient_guid = {recipient} AND kind = {kind}"
            ))
            .len()
    };
    wire.call("native_world_receive", initiate.clone()).unwrap();
    assert_eq!(sessions(), 1);

    assert_eq!(replies(&activate(&mut wire, &master)), [status(3)]);
    assert_eq!(sessions(), 0);
    assert_eq!(events("1", event_kind::TRADE_CANCELED), 1);
    assert_eq!(events(&trader, event_kind::TRADE_CANCELED), 1);

    shard.assert_call("debug_set_money", &["1", "100"]);
    wire.call("native_world_receive", initiate.clone()).unwrap();
    assert_eq!(sessions(), 1);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!(sessions(), 0);
    assert_eq!(events("1", event_kind::TRADE_CANCELED), 2);
    assert_eq!(events(&trader, event_kind::TRADE_CANCELED), 2);

    wire.call("native_world_receive", initiate).unwrap();
    assert_eq!(events("1", event_kind::TARGET_TO_FAR), 1);
    shard.assert_call("gw_initiate_trade", &[&support::actor(&trader), "1"]);
    assert_eq!(events(&trader, event_kind::TARGET_TO_FAR), 1);
    assert_eq!(sessions(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rider_can_say_yell_and_emote_in_a_learned_language() {
    let (shard, mut wire, master) = stage("taxi-speech", 1000);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    for kind in [0_u32, 5, 8] {
        for language in [0_u32, 7] {
            let mut body = kind.to_le_bytes().to_vec();
            body.extend(language.to_le_bytes());
            body.extend(b"hello\0");
            let result = wire
                .call("native_world_receive", json!([0x95, body]))
                .unwrap();
            let lines: Vec<_> = result
                .packets()
                .iter()
                .filter(|p| matches!(p.opcode, Some(0x96 | 0x1cb)))
                .map(|p| (p.opcode, p.body[0]))
                .collect();
            if language == 0 {
                assert!(lines.is_empty(), "{lines:?}");
            } else {
                assert_eq!(lines, [(Some(0x96), kind as u8)]);
            }
        }
    }
    assert_eq!(flights(&shard), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dismount_reports_flight_without_interrupting_the_taxi() {
    let (shard, mut wire, master) = stage("taxi-chat-dismount", 1000);
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    let mut body = 0_u32.to_le_bytes().to_vec();
    body.extend(7_u32.to_le_bytes());
    body.extend(b".dismount\0");
    let result = wire
        .call("native_world_receive", json!([0x95, body]))
        .unwrap();
    let mut lines = result.packets().iter().filter(|p| p.opcode == Some(0x96));
    let reply = lines.next().unwrap();
    assert_eq!(
        reply.audience,
        lyracore_test_support::NativeAudience::Connection(wire.connection_id())
    );
    assert!(reply.body.ends_with(b"Cannot do that while flying.\0\0"));
    assert!(lines.next().is_none());
    assert_eq!(flights(&shard), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summon_response_stops_the_taxi_and_takes_the_latest_offer() {
    let (shard, mut wire, master) = stage("taxi-summon", 1000);
    let rows = shard.query_rows("SELECT map_id FROM game_world_entity WHERE guid = 1");
    let map = &rows[0]["map_id"];
    for (summoner, x) in [("2", "10"), ("3", "20")] {
        shard.assert_call(
            "debug_offer_summon",
            &["1", summoner, map, "0", x, "30", "40"],
        );
    }
    assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
    assert_eq!(flights(&shard), 1);
    wire.call("native_world_receive", json!([0x2ac, 2u64.to_le_bytes()]))
        .unwrap();
    assert_eq!(flights(&shard), 0);
    for table in [
        "game_summon_offer",
        "game_taxi_passenger_spline",
        "game_taxi_flight_schedule",
        "game_taxi_flight_leg",
    ] {
        assert!(shard
            .query_rows(&format!("SELECT * FROM {table}"))
            .is_empty());
    }
    let rows = shard.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    assert_eq!(support::position(&rows[0]), (20.0, 30.0, 40.0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_battleground_summon_spends_the_offer() {
    let (shard, mut wire, _) = stage("summon-refused", 1000);
    shard.assert_call(
        "debug_offer_summon",
        &["1", "2", "489", "1", "10", "20", "30"],
    );
    wire.call("native_world_receive", json!([0x2ac, 2u64.to_le_bytes()]))
        .unwrap();
    assert!(shard
        .query_rows("SELECT * FROM game_summon_offer")
        .is_empty());
    let rows = shard.query_rows("SELECT map_id FROM game_world_entity WHERE guid = 1");
    assert_ne!(rows[0]["map_id"], "489");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mount_flourish_includes_the_rider_and_observers_even_on_foot() {
    let (_shard, mut wire, master) = stage("mount-flourish", 1000);
    for mounted in [false, true] {
        if mounted {
            assert_eq!(replies(&activate(&mut wire, &master)), [status(0)]);
        }
        let result = wire
            .call("native_world_receive", json!([0x171, []]))
            .unwrap();
        let mut replies = result.packets().iter().filter(|p| p.opcode == Some(0x172));
        let packet = replies.next().unwrap();
        assert_eq!(packet.body, 1u64.to_le_bytes());
        assert_eq!(
            packet.audience,
            lyracore_test_support::NativeAudience::Aoi {
                layer: 0,
                entity_guid: 1,
                exclude_connection: None,
            }
        );
        assert!(replies.next().is_none());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn flight_master_spell_starts_the_specified_free_route() {
    let (shard, _wire, master) = stage("flight-path-spell", 100);
    shard.assert_sql("UPDATE game_taxi_path SET fare = 0 WHERE id = 5090303");
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_TARGET_ALLY};
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &29931),
            ("name", &"World cast"),
            ("range_yd", &30),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(29931, 0),
            ),
            ("spell_id", &29931),
            ("kind", &E_SCRIPTED),
            ("target", &T_TARGET_ALLY),
            ("p_0", &5090303),
            ("p_1", &123),
            ("base_points", &1),
            ("die_sides", &1),
        ],
    );
    shard.assert_call("debug_force_cast_at", &[&master, "29931", "1"]);
    assert_eq!((flights(&shard), money(&shard)), (1, 100));
}
