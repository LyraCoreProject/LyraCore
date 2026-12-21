mod support;

use lyracore_shared::condition::ConditionKind;
use lyracore_shared::constants::player_flags;
use lyracore_shared::faction::TEAM_HORDE;
use lyracore_shared::quest::objective_kind;
use lyracore_shared::spell::taxonomy::*;
use serde_json::json;
use support::{actor, enter_viewer, number, Row, Standalone};

const DEADMINES_GHOST: u64 = 1;

const DEADMINES: u32 = 36;
const RAID_MAP: u32 = 409;
const TO_DEADMINES: u32 = 5_340_001;
const TO_RAID: u32 = 5_340_002;
const GHOST_SPELL: u32 = 8326;
const REAPED_RUN: u64 = 901;
const BLACKROCK_DEPTHS: u32 = 230;
const TO_BLACKROCK_DEPTHS: u32 = 5_340_003;
// Below `TO_RAID`, as the entrance in Blackrock Depths is the raid's lowest trigger id.
const RAID_ENTRANCE_IN_DEPTHS: u32 = 5_340_000;
const EXPLORE_TRIGGER: u32 = 5_340_004;
const EXPLORE_QUEST: u32 = 5_340_100;
const HORDE_ONLY: u32 = 5_340_200;
const AREA_TRIGGER_MESSAGE: u16 = 0x2b8;
const INVITE: &str = "0";
const ACCEPT: &str = "1";
const RAID_CONVERT: &str = "6";

fn entity(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0)
}

fn character(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!("SELECT * FROM game_character WHERE guid = {guid}"))
        .remove(0)
}

fn create_character(shard: &Standalone, name: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            "1",
            &format!("\"{name}\""),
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
    shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

fn insert_ghost_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &GHOST_SPELL),
            ("name", &"Ghost"),
            ("duration_ms", &4294967295u64),
            ("school_mask", &1),
        ],
    );
    for (index, (kind, amount, parameter, parameter_kind)) in [
        (A_FLAG, -20, 0, P_FLAG),
        (A_MOD_SPEED, 25, i32::from(SPEED_MOVE), P_SPEED_KIND),
        (A_MOD_SPEED, 25, i32::from(SPEED_SWIM), P_SPEED_KIND),
    ]
    .into_iter()
    .enumerate()
    {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(GHOST_SPELL) * 4 + index as u64)),
                ("spell_id", &GHOST_SPELL),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &amount),
                ("die_sides", &1),
                ("p_0", &parameter),
                ("p_0_kind", &parameter_kind),
            ],
        );
    }
}

fn has_ghost_aura(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {guid} AND spell_id = {GHOST_SPELL}"
        ))
        .is_empty()
}

fn release_with_corpse_on(shard: &Standalone, guid: u64, corpse_map: u32) -> u32 {
    let max_health = number(&entity(shard, guid), "max_health");
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&guid.to_string()]);
    assert_eq!(entity(shard, guid)["dead"], "true");
    assert!(has_ghost_aura(shard, guid));
    shard.assert_sql(&format!(
        "UPDATE game_corpse SET map_id = {corpse_map} WHERE owner_guid = {guid}"
    ));
    max_health
}

fn has_resurrectable_corpse(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT guid FROM game_corpse WHERE owner_guid = {guid} AND is_bones = false"
        ))
        .is_empty()
}

fn assert_revived_inside_deadmines(shard: &Standalone, guid: u64, max_health: u32) {
    let entered = character(shard, guid);
    assert_eq!(entered["map_id"], DEADMINES.to_string());
    assert_eq!(entered["pending_ghost"], "false");
    assert_eq!(number::<u32>(&entered, "health"), max_health / 2);
    assert!(!has_resurrectable_corpse(shard, guid));
}

fn assert_revived_outside(shard: &Standalone, guid: u64, max_health: u32) {
    let refused = entity(shard, guid);
    assert_eq!(refused["map_id"], "0", "a solo Character stays outside");
    assert_eq!(refused["dead"], "false", "the refused ghost is revived");
    assert_eq!(
        number::<u32>(&refused, "player_flags") & player_flags::GHOST,
        0
    );
    assert!(!has_ghost_aura(shard, guid));
    let health: u32 = number(&refused, "health");
    assert!(
        (max_health / 2..max_health).contains(&health),
        "{health} of {max_health}"
    );
    assert!(!has_resurrectable_corpse(shard, guid));
}

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
    insert_ghost_spell(&shard);
    insert_map(&shard, RAID_MAP, 2, "Molten Core");
    insert_map(&shard, DEADMINES, 1, "Deadmines");
    insert_portal(&shard, TO_DEADMINES, 0, DEADMINES, [10.0, 20.0, 30.0]);
    insert_portal(&shard, TO_RAID, 0, RAID_MAP, [10.0, 20.0, 30.0]);
    shard
}

fn insert_map(shard: &Standalone, map: u32, map_type: u32, name: &str) {
    shard.insert_row(
        "game_map",
        &[
            ("id", &map),
            ("internal_name", &"Fixture"),
            ("name", &name),
            ("player_limit", &if map_type == 2 { 40 } else { 10 }),
            ("map_type", &map_type),
        ],
    );
}

fn insert_portal(shard: &Standalone, trigger: u32, from: u32, to: u32, [x, y, z]: [f32; 3]) {
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &trigger),
            ("map_id", &from),
            ("x", &0.0f32),
            ("y", &0.0f32),
            ("z", &0.0f32),
            ("radius", &5.0f32),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &trigger),
            ("target_map", &to),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            ("o", &0.0f32),
            ("name", &"Fixture entrance"),
        ],
    );
}

fn enter_trigger(shard: &Standalone, guid: u64, trigger: u32) {
    shard.assert_call(
        "debug_enter_areatrigger",
        &[&guid.to_string(), &trigger.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_corpse_query_marks_the_dungeon_entrance_when_terrain_is_available() {
    use lyracore_shared::terrain::cell_index;

    const QUERY: u16 = 0x0216;
    let shard = realm("ghost-query-entrance");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([DEADMINES_GHOST]))
        .unwrap();
    release_with_corpse_on(&shard, DEADMINES_GHOST, DEADMINES);
    shard.assert_sql("UPDATE game_map SET ghost_entrance_map = 0, ghost_entrance_x = 100, ghost_entrance_y = 200 WHERE id = 36");
    let mut query = || {
        wire.call("native_world_receive", json!([QUERY, []]))
            .unwrap()
            .packets()
            .iter()
            .find(|packet| packet.opcode == Some(QUERY))
            .unwrap()
            .body
            .clone()
    };
    let fallback = query();
    assert_eq!(&fallback[1..5], &DEADMINES.to_le_bytes());

    let cell = support::flat_terrain_cell(
        cell_index(100.0).unwrap(),
        cell_index(200.0).unwrap(),
        32.0,
        0,
    );
    support::put_terrain_cells(&shard, 0, &[cell]);
    let mut expected = vec![1];
    expected.extend(0_u32.to_le_bytes());
    for coordinate in [100.0_f32, 200.0, 32.0] {
        expected.extend(coordinate.to_le_bytes());
    }
    expected.extend(DEADMINES.to_le_bytes());
    assert_eq!(query(), expected);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn portal_requirements_refuse_before_revival_and_send_the_selected_message() {
    let shard = realm("portal-requirements");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([DEADMINES_GHOST]))
        .unwrap();
    let health = release_with_corpse_on(&shard, DEADMINES_GHOST, DEADMINES);
    let level = number::<u32>(&entity(&shard, DEADMINES_GHOST), "level");
    shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &HORDE_ONLY),
            ("kind", &ConditionKind::Team.code()),
            ("value_1", &TEAM_HORDE),
        ],
    );
    let mut attempt = |minimum: u32, condition: u32, text: &str| {
        shard.assert_sql(&format!(
            "UPDATE game_areatrigger_teleport SET required_level = {minimum}, condition_id = {condition}, message = '{text}' WHERE trigger_id = {TO_DEADMINES}"
        ));
        wire.call(
            "debug_enter_areatrigger",
            json!([DEADMINES_GHOST, TO_DEADMINES]),
        )
        .unwrap()
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(AREA_TRIGGER_MESSAGE))
        .map(|packet| packet.body.clone())
        .collect::<Vec<_>>()
    };
    let message = |text: &str| {
        let mut body = (text.len() as u32 + 1).to_le_bytes().to_vec();
        body.extend_from_slice(text.as_bytes());
        body.push(0);
        [body]
    };
    assert_eq!(
        attempt(level + 1, 0, ""),
        message(&format!(
            "You must be at least level {} to enter.",
            level + 1
        ))
    );
    assert_eq!(
        attempt(level + 1, HORDE_ONLY, "Keep out."),
        message("Keep out.")
    );
    assert_eq!(
        attempt(level, HORDE_ONLY, "Horde only."),
        message("Horde only.")
    );
    assert!(attempt(level, HORDE_ONLY, "").is_empty());
    assert!(has_resurrectable_corpse(&shard, DEADMINES_GHOST));
    assert!(dungeon_runs(&shard).is_empty());
    assert!(attempt(level, 0, "").is_empty());
    assert_revived_inside_deadmines(&shard, DEADMINES_GHOST, health);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_whose_corpse_is_outside_is_refused_the_dungeon_with_a_message() {
    let shard = realm("ghost-refused-dungeon");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([DEADMINES_GHOST]))
        .unwrap();
    release_with_corpse_on(&shard, DEADMINES_GHOST, 0);

    let messages: Vec<Vec<u8>> = wire
        .call(
            "debug_enter_areatrigger",
            json!([DEADMINES_GHOST, TO_DEADMINES]),
        )
        .unwrap()
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(AREA_TRIGGER_MESSAGE))
        .map(|packet| packet.body.clone())
        .collect();

    // SMSG_AREA_TRIGGER_MESSAGE: u32 length with its terminator, then the text.
    let text = b"You cannot enter Deadmines while in ghost form.\0";
    let mut expected = (text.len() as u32).to_le_bytes().to_vec();
    expected.extend_from_slice(text);
    assert_eq!(messages, [expected]);
    let ghost = entity(&shard, DEADMINES_GHOST);
    assert_eq!(ghost["map_id"], "0");
    assert_eq!(ghost["dead"], "true");
    assert!(has_ghost_aura(&shard, DEADMINES_GHOST));
    assert!(has_resurrectable_corpse(&shard, DEADMINES_GHOST));
    assert!(dungeon_runs(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_whose_corpse_is_in_an_inner_dungeon_lands_at_its_entrance() {
    let shard = realm("ghost-inner-dungeon");
    insert_map(&shard, BLACKROCK_DEPTHS, 1, "Blackrock Depths");
    insert_portal(
        &shard,
        TO_BLACKROCK_DEPTHS,
        0,
        BLACKROCK_DEPTHS,
        [1.0, 2.0, 3.0],
    );
    insert_portal(
        &shard,
        RAID_ENTRANCE_IN_DEPTHS,
        BLACKROCK_DEPTHS,
        RAID_MAP,
        [40.0, 50.0, 60.0],
    );
    let member = create_character(&shard, "RaidMember");
    for guid in [DEADMINES_GHOST, member] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    for (op, actor_guid, target) in [
        (INVITE, DEADMINES_GHOST, member),
        (ACCEPT, member, 0),
        (RAID_CONVERT, DEADMINES_GHOST, 0),
    ] {
        shard.assert_call(
            "realm_group_op",
            &[op, &actor(actor_guid), &target.to_string(), "0", "0", "0"],
        );
    }
    let max_health = release_with_corpse_on(&shard, DEADMINES_GHOST, RAID_MAP);
    shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &HORDE_ONLY),
            ("kind", &ConditionKind::Team.code()),
            ("value_1", &TEAM_HORDE),
        ],
    );
    let require_inside = |condition: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_areatrigger_teleport SET condition_id = {condition} \
             WHERE trigger_id = {RAID_ENTRANCE_IN_DEPTHS}"
        ));
    };

    // The inner entrance's condition decides, not that of the trigger the ghost walks into.
    require_inside(HORDE_ONLY);
    enter_trigger(&shard, DEADMINES_GHOST, TO_BLACKROCK_DEPTHS);
    let refused = entity(&shard, DEADMINES_GHOST);
    assert_eq!(refused["map_id"], "0");
    assert_eq!(refused["dead"], "true");
    assert!(has_resurrectable_corpse(&shard, DEADMINES_GHOST));

    require_inside(0);
    enter_trigger(&shard, DEADMINES_GHOST, TO_BLACKROCK_DEPTHS);

    let landed = character(&shard, DEADMINES_GHOST);
    assert_eq!(landed["map_id"], RAID_MAP.to_string());
    assert_eq!(
        ["x", "y", "z"].map(|axis| number::<f32>(&landed, axis)),
        [40.0, 50.0, 60.0]
    );
    assert_eq!(landed["pending_ghost"], "false");
    assert_eq!(number::<u32>(&landed, "health"), max_health / 2);
    assert!(!has_resurrectable_corpse(&shard, DEADMINES_GHOST));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_gets_no_exploration_credit_from_an_area_trigger() {
    let shard = realm("ghost-exploration");
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &EXPLORE_QUEST),
            ("quest_level", &10),
            ("title", &"Explore"),
        ],
    );
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &EXPLORE_QUEST),
            ("quest_entry", &EXPLORE_QUEST),
            ("kind", &objective_kind::EXPLORE_AREATRIGGER),
            ("target_entry", &EXPLORE_TRIGGER),
            ("required_count", &2),
        ],
    );
    shard.assert_call("debug_spawn_player_entity", &[&DEADMINES_GHOST.to_string()]);
    shard.assert_call(
        "debug_grant_quest",
        &[&DEADMINES_GHOST.to_string(), &EXPLORE_QUEST.to_string()],
    );
    let counts = || {
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE character_guid = {DEADMINES_GHOST}"
        ))[0]["counts"]
            .clone()
    };
    let untouched = counts();
    enter_trigger(&shard, DEADMINES_GHOST, EXPLORE_TRIGGER);
    let credited = counts();
    assert_ne!(credited, untouched);

    release_with_corpse_on(&shard, DEADMINES_GHOST, 0);
    enter_trigger(&shard, DEADMINES_GHOST, EXPLORE_TRIGGER);

    assert_eq!(counts(), credited);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_revives_at_the_entrance_of_the_map_holding_its_corpse() {
    let shard = realm("ghost-instance-entry");
    let raid_ghost = create_character(&shard, "RaidGhost");
    let teleported_ghost = create_character(&shard, "TeleportedGhost");
    for guid in [DEADMINES_GHOST, raid_ghost, teleported_ghost] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }

    let max_health = release_with_corpse_on(&shard, DEADMINES_GHOST, DEADMINES);
    shard.assert_call(
        "debug_enter_areatrigger",
        &[&DEADMINES_GHOST.to_string(), &TO_DEADMINES.to_string()],
    );
    assert_revived_inside_deadmines(&shard, DEADMINES_GHOST, max_health);

    let max_health = release_with_corpse_on(&shard, raid_ghost, RAID_MAP);
    shard.assert_call(
        "debug_enter_areatrigger",
        &[&raid_ghost.to_string(), &TO_RAID.to_string()],
    );
    assert_revived_outside(&shard, raid_ghost, max_health);

    let max_health = release_with_corpse_on(&shard, teleported_ghost, DEADMINES);
    shard.assert_call(
        "debug_teleport",
        &[
            &teleported_ghost.to_string(),
            &DEADMINES.to_string(),
            "10",
            "20",
            "30",
            "0",
        ],
    );
    assert_revived_inside_deadmines(&shard, teleported_ghost, max_health);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_whose_dungeon_run_was_reaped_keeps_its_corpse_and_revives_at_the_entrance() {
    let shard = realm("ghost-reaped-instance");
    shard.assert_call("debug_spawn_player_entity", &[&DEADMINES_GHOST.to_string()]);
    shard.assert_call(
        "ensure_instance",
        &[
            &REAPED_RUN.to_string(),
            &DEADMINES.to_string(),
            "0",
            &actor(DEADMINES_GHOST),
        ],
    );
    let max_health = release_with_corpse_on(&shard, DEADMINES_GHOST, DEADMINES);
    shard.assert_sql(&format!(
        "UPDATE game_corpse SET instance_id = {REAPED_RUN} WHERE owner_guid = {DEADMINES_GHOST}"
    ));

    shard.assert_call("debug_reap_instance", &[&REAPED_RUN.to_string()]);
    assert!(dungeon_runs(&shard).is_empty());
    assert!(
        has_resurrectable_corpse(&shard, DEADMINES_GHOST),
        "the corpse outlives its Instance"
    );

    shard.assert_call(
        "debug_enter_areatrigger",
        &[&DEADMINES_GHOST.to_string(), &TO_DEADMINES.to_string()],
    );
    assert_revived_inside_deadmines(&shard, DEADMINES_GHOST, max_health);
    let runs = dungeon_runs(&shard);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_ne!(
        runs[0],
        REAPED_RUN.to_string(),
        "the ghost entered a new run"
    );
}

const CMSG_LOGOUT_REQUEST: u32 = 0x4b;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dungeon_release_ranks_linked_graveyards_from_the_ghost_entrance() {
    let shard = realm("ghost-release-entrance");
    const ZONE: u32 = 5_101_000;
    shard.assert_sql("UPDATE game_map SET linked_zone = 5101000, ghost_entrance_map = 0, ghost_entrance_x = 0, ghost_entrance_y = 200 WHERE id = 36");
    shard.insert_row(
        "game_area",
        &[("id", &ZONE), ("map_id", &DEADMINES), ("name", &"Dungeon")],
    );
    // The portal stands at the origin. The second grave is closest to the
    // ghost entrance in two dimensions, even though it is high above it.
    for (id, y, z) in [(ZONE, 1, 0), (ZONE + 1, 199, 500)] {
        shard.insert_row(
            "game_graveyard",
            &[("id", &id), ("y", &y), ("z", &z), ("name", &"Outside")],
        );
        shard.insert_row(
            "game_graveyard_zone",
            &[("row_id", &id), ("safe_loc_id", &id), ("zone_id", &ZONE)],
        );
    }
    let (guid, mut wire) = enter_viewer(&shard, "Walker");
    enter_trigger(&shard, guid, TO_DEADMINES);
    wire.call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert_eq!(entity(&shard, guid)["map_id"], DEADMINES.to_string());
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&guid.to_string()]);
    let ghost = character(&shard, guid);
    assert_eq!(ghost["map_id"], "0");
    assert_eq!(number::<f32>(&ghost, "y"), 199.0);
    assert_eq!(number::<f32>(&ghost, "z"), 500.0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_dead_in_a_dungeon_leaves_its_corpse_there_and_returns_a_ghost() {
    let shard = realm("ghost-dead-logout-instance");
    shard.assert_sql("DELETE FROM game_graveyard_zone");
    shard.assert_sql("DELETE FROM game_graveyard");
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &5_101_000),
            ("x", &50.0f32),
            ("y", &60.0f32),
            ("z", &70.0f32),
            ("name", &"Fixture graveyard"),
        ],
    );
    let (sleeper, mut wire) = enter_viewer(&shard, "Sleeper");
    enter_trigger(&shard, sleeper, TO_DEADMINES);
    wire.call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    let inside = entity(&shard, sleeper);
    assert_eq!(inside["map_id"], DEADMINES.to_string());
    shard.assert_call("debug_set_health", &[&sleeper.to_string(), "0"]);

    assert!(shard
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_spirit_release_timer WHERE character_guid = {sleeper}"
        ))
        .is_empty());

    // Resting, the logout is instant.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {sleeper}"
    ));
    wire.call("native_world_receive", json!([CMSG_LOGOUT_REQUEST, []]))
        .unwrap();

    let stored = character(&shard, sleeper);
    assert_eq!(
        (
            &stored["online"][..],
            &stored["pending_ghost"][..],
            &stored["map_id"][..],
            &stored["pending_instance_id"][..]
        ),
        ("false", "true", "0", "0")
    );
    assert_eq!(
        ["x", "y", "z"].map(|axis| number::<f32>(&stored, axis)),
        [50.0, 60.0, 70.0]
    );
    let corpse = &shard.query_rows(&format!(
        "SELECT map_id, instance_id, is_bones FROM game_corpse WHERE owner_guid = {sleeper}"
    ))[0];
    assert_eq!(
        (
            &corpse["map_id"],
            &corpse["instance_id"],
            &corpse["is_bones"][..]
        ),
        (&inside["map_id"], &inside["instance_id"], "false")
    );

    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([43])).unwrap();
    wire.call("debug_native_enter_world", json!([sleeper]))
        .unwrap();
    let ghost = entity(&shard, sleeper);
    assert_eq!((&ghost["map_id"][..], &ghost["dead"][..]), ("0", "true"));
    assert!(has_ghost_aura(&shard, sleeper));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_login_into_a_full_dungeon_run_lands_at_its_go_back_trigger() {
    const OUT_OF_DEADMINES: u32 = 5_340_997;
    let shard = realm("full-run-login");
    insert_portal(
        &shard,
        OUT_OF_DEADMINES,
        DEADMINES,
        0,
        [111.0, 222.0, 333.0],
    );
    let (sleeper, mut wire) = enter_viewer(&shard, "Sleeper");
    enter_trigger(&shard, sleeper, TO_DEADMINES);
    wire.call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    let run = entity(&shard, sleeper)["instance_id"].clone();
    assert_eq!(dungeon_runs(&shard), std::slice::from_ref(&run));
    // Earlier connections stay open: dropping one would end the session of the next.
    let (mut rejoined, _) = log_out_and_back_in(&shard, sleeper, &mut wire);
    let back = entity(&shard, sleeper);
    assert_eq!(
        (&back["map_id"][..], &back["instance_id"]),
        ("36", &run),
        "a run with room takes its Character back"
    );

    shard.assert_sql("UPDATE game_map SET player_limit = 0 WHERE id = 36");
    // Put the exit in enemy territory so the landing must cast Honorless Target.
    support::honorless_target_spell(&shard, shard.shard_name());
    shard.insert_row(
        "game_area",
        &[
            ("id", &1497),
            ("area_bit", &1),
            ("flags", &0x100),
            ("faction_group", &4),
            ("name", &"Undercity"),
        ],
    );
    let cell = |at| lyracore_shared::terrain::cell_index(at).unwrap();
    support::put_terrain_cells(
        &shard,
        0,
        &[support::flat_terrain_cell(
            cell(111.0),
            cell(222.0),
            333.0,
            1497,
        )],
    );
    let (mut again, opcodes) = log_out_and_back_in(&shard, sleeper, &mut rejoined);
    let redirect: Vec<_> = opcodes
        .into_iter()
        .filter(|opcode| matches!(*opcode, 0x236 | 0x3e..=0x40))
        .collect();
    assert_eq!(redirect, [0x236, 0x40, 0x3f, 0x3e]);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {sleeper}"
        ))
        .is_empty());
    let arrival = again
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert!(!arrival
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(0x236)));
    assert!(support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        sleeper
    ));
    let refused = entity(&shard, sleeper);
    assert_eq!(
        (&refused["map_id"][..], &refused["instance_id"][..]),
        ("0", "0")
    );
    assert_eq!(
        ["x", "y", "z"].map(|axis| number::<f32>(&refused, axis)),
        [111.0, 222.0, 333.0]
    );
    assert_eq!(character(&shard, sleeper)["pending_instance_id"], "0");
}

fn log_out_and_back_in(
    shard: &Standalone,
    guid: u64,
    wire: &mut support::ReducerConnection,
) -> (support::ReducerConnection, Vec<u16>) {
    // Resting, the logout is instant.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
    ));
    wire.call("native_world_receive", json!([CMSG_LOGOUT_REQUEST, []]))
        .unwrap();
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([43])).unwrap();
    let login = wire
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    let mut packets: Vec<_> = login.packets().iter().collect();
    packets.sort_by_key(|packet| packet.id);
    (
        wire,
        packets
            .into_iter()
            .filter_map(|packet| packet.opcode)
            .collect(),
    )
}

fn dungeon_runs(shard: &Standalone) -> Vec<String> {
    shard
        .query_rows(&format!(
            "SELECT instance_id FROM game_instance WHERE map_id = {DEADMINES}"
        ))
        .into_iter()
        .map(|row| row["instance_id"].clone())
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_orb_of_command_revives_only_an_attuned_ghost_with_a_blackwing_corpse() {
    let shard = realm("ghost-orb-of-command");
    insert_map(&shard, 469, 2, "Blackwing Lair");
    shard.insert_row("game_area_trigger", &[("id", &3847), ("radius", &5)]);
    let member = create_character(&shard, "OrbMember");
    for guid in [DEADMINES_GHOST, member] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    shard.assert_call(
        "debug_stage_meeting_stone_group",
        &["1", &json!([member]).to_string(), "true"],
    );
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &7761),
            ("quest_level", &60),
            ("title", &"Blackhand's Command"),
        ],
    );
    shard.assert_call("debug_grant_quest", &["1", "7761"]);
    let max_health = release_with_corpse_on(&shard, DEADMINES_GHOST, 469);
    enter_trigger(&shard, 1, 3847);
    assert!(has_ghost_aura(&shard, 1));
    shard.assert_sql("UPDATE game_character_quest SET rewarded = true WHERE quest_entry = 7761");
    shard.assert_sql("UPDATE game_corpse SET map_id = 409 WHERE owner_guid = 1");
    enter_trigger(&shard, 1, 3847);
    assert!(has_ghost_aura(&shard, 1));
    shard.assert_sql("UPDATE game_corpse SET map_id = 469 WHERE owner_guid = 1");
    enter_trigger(&shard, 1, 3847);
    let landed = character(&shard, 1);
    assert_eq!(landed["map_id"], "469");
    assert_eq!(number::<u32>(&landed, "health"), max_health / 2);
    assert_eq!(
        ["x", "y", "z"].map(|axis| number::<f32>(&landed, axis)),
        [-7672.32, -1107.05, 396.651]
    );
    assert!(!has_resurrectable_corpse(&shard, 1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_dungeon_interrupts_a_turn_sensitive_channel_but_spares_an_animation_channel() {
    const CHANNEL: u32 = 5_340_301;
    let shard = realm("portal-channel");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("UPDATE game_map SET player_limit = 0 WHERE id = 36");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CHANNEL),
            ("name", &"Portal channel"),
            ("duration_ms", &60_000),
            ("range_yd", &30),
            ("gcd_ms", &0),
            ("channel_interrupt_flags", &0x20),
            ("cast_flags", &CAST_FLAG_CHANNELED),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(CHANNEL, 0),
            ),
            ("spell_id", &CHANNEL),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
            ("period_ms", &1_000),
        ],
    );
    let channeling = || {
        !shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = 1 AND spell_id = {CHANNEL}"
            ))
            .is_empty()
    };
    shard.assert_call("debug_force_cast", &["1", &CHANNEL.to_string()]);
    assert!(channeling());
    enter_trigger(&shard, 1, TO_DEADMINES);
    assert!(channeling());
    shard.assert_sql(&format!(
        "UPDATE game_spell SET channel_interrupt_flags = 16 WHERE spell_id = {CHANNEL}"
    ));
    enter_trigger(&shard, 1, TO_DEADMINES);
    assert!(!channeling());
    assert!(dungeon_runs(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_zero_limit_refuses_the_first_entrant_before_creating_a_run_except_for_a_gm() {
    let shard = realm("zero-limit");
    shard.insert_row(
        "game_map",
        &[("id", &269), ("map_type", &1), ("player_limit", &0)],
    );
    insert_portal(&shard, 5340999, 0, 269, [1.0, 2.0, 3.0]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    enter_trigger(&shard, 1, 5340999);
    assert_eq!(character(&shard, 1)["map_id"], "0");
    assert!(shard
        .query_rows("SELECT instance_id FROM game_instance WHERE map_id = 269")
        .is_empty());
    shard.assert_call("set_gm_level", &["\"Tester\"", "3"]);
    shard.assert_sql(
        "UPDATE game_areatrigger_teleport SET required_level = 61 WHERE trigger_id = 5340999",
    );
    enter_trigger(&shard, 1, 5340999);
    assert_eq!(character(&shard, 1)["map_id"], "269");
    assert_eq!(
        shard
            .query_rows("SELECT instance_id FROM game_instance WHERE map_id = 269")
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_darkmoon_chest_starts_hidden_and_only_its_own_completed_quest_reveals_it() {
    let shard = realm("darkmoon-chest");
    insert_map(&shard, 43, 1, "Wailing Caverns");
    insert_portal(&shard, 5340998, 0, 43, [10.0, 20.0, 30.0]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    for (map, portal, entry, trigger, quest) in [
        (36, TO_DEADMINES, 180024, 3746, 7938),
        (43, 5340998, 180055, 3766, 7944),
    ] {
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                "2",
                "51",
                "0",
                &map.to_string(),
                "10",
                "21",
                "30",
                "0",
                "0",
                "0",
                "0",
            ],
        );
        shard.insert_row(
            "game_area_trigger",
            &[("id", &trigger), ("map_id", &map), ("radius", &6)],
        );
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("quest_level", &10),
                ("title", &"Your Fortune Awaits You..."),
            ],
        );
        enter_trigger(&shard, 1, portal);
        let run = number::<u64>(&entity(&shard, 1), "instance_id");
        assert_ne!(run, 0);
        let hidden = || {
            shard.query_rows(&format!("SELECT despawned FROM game_gameobject WHERE template_entry = {entry} AND instance_id = {run}"))[0]["despawned"] == "true"
        };
        assert!(hidden());
        enter_trigger(&shard, 1, trigger);
        assert!(hidden());
        shard.assert_call("debug_grant_quest", &["1", &quest.to_string()]);
        enter_trigger(&shard, 1, trigger);
        assert!(!hidden());
        shard.assert_call("debug_teleport", &["1", "0", "0", "0", "0", "0"]);
    }
}
