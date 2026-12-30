#[path = "aoi/fan_out.rs"]
mod fan_out;
#[path = "aoi/held.rs"]
mod held;
#[path = "aoi/random_walk.rs"]
mod random_walk;
mod support;
#[path = "aoi/walk.rs"]
mod walk;

use std::time::Duration;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use serde_json::Value;
use support::{fence_subscription, leg, number, poll_until, subscribe_with_fence, Row, Standalone};

// The creature tick advances each leg once per 500 ms; the slack covers a late firing.
const FIRING_MS: f32 = 500.0;
const FIRING_SLACK_MS: f32 = 250.0;
const PAST_EDGE_YD: f32 = 4.0;

fn fixture(name: &str) -> (Standalone, String) {
    fixture_on(Standalone::start(name))
}

fn fixture_on(mut shard: Standalone) -> (Standalone, String) {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    assert!(shard
        .query_rows("SELECT guid FROM game_aoi_viewer")
        .is_empty());
    assert!(shard.query_rows("SELECT id FROM game_aoi_grant").is_empty());
    shard.assert_call("debug_register_aoi_viewer", &["1"]);
    teleport(&shard, "0");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND x = 0"
        ))
        .remove(0)["guid"]
        .clone();
    (shard, wolf)
}

fn teleport(shard: &Standalone, x: &str) {
    shard.assert_call("debug_teleport", &["1", "0", x, "0", "0", "0"]);
}

fn grants(shard: &Standalone, guid: &str, layer: u8) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT * FROM game_aoi_grant WHERE viewer_guid = 1 AND layer = {layer} AND entity_guid = {guid}"
    ))
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn cell_crossings_keep_surviving_grant_ids_and_remove_departures() {
    let (shard, wolf) = fixture("aoi-crossing");
    let original = number::<u64>(&grants(&shard, &wolf, 0)[0], "id");
    teleport(&shard, "10");
    assert_eq!(number::<u64>(&grants(&shard, &wolf, 0)[0], "id"), original);
    teleport(&shard, "50");
    assert_eq!(number::<u64>(&grants(&shard, &wolf, 0)[0], "id"), original);
    teleport(&shard, "101");
    assert_eq!(number::<u64>(&grants(&shard, &wolf, 0)[0], "id"), original);
    teleport(&shard, "104");
    assert!(grants(&shard, &wolf, 0).is_empty());
    teleport(&shard, "0");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn despawn_and_logout_remove_grants_in_the_same_transaction() {
    let (shard, wolf) = fixture("aoi-removal");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    shard.assert_call("debug_clear_creatures", &["0"]);
    assert!(grants(&shard, &wolf, 0).is_empty());
    assert_eq!(grants(&shard, "1", 0).len(), 1);
    shard.assert_call("debug_logout_character", &["1"]);
    assert!(shard.query_rows("SELECT * FROM game_aoi_grant").is_empty());
    assert!(shard.query_rows("SELECT * FROM game_aoi_viewer").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn stealth_revokes_a_grant_and_damage_restores_it() {
    let (shard, wolf) = fixture("aoi-stealth");
    teleport(&shard, "35");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    shard.assert_call("debug_force_cast", &[&wolf, "1784"]);
    assert!(grants(&shard, &wolf, 0).is_empty());
    shard.assert_call("debug_apply_damage", &[&wolf, "1", "0"]);
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
}

/// Both stand five yards apart on one line, so that a Character in stealth is found from the front only.
#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_turn_on_the_spot_finds_and_loses_a_stealthed_character_by_the_facing_of_the_viewer_alone() {
    const EAST: f32 = 0.0;
    const WEST: f32 = std::f32::consts::PI;
    let mut shard = Standalone::start("aoi-turn");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let [west, east, open] = [("Western", 0), ("Eastern", 5), ("Open", 7)].map(|(name, x)| {
        let guid = fan_out::character(&shard, name, 1, 1, x);
        let id = guid.to_string();
        shard.assert_call("debug_spawn_player_entity", &[&id]);
        shard.assert_call("debug_register_aoi_viewer", &[&id]);
        shard.assert_call("debug_teleport", &[&id, "0", &x.to_string(), "0", "0", "0"]);
        guid
    });
    for guid in [west, east] {
        shard.assert_call("debug_force_cast", &[&guid.to_string(), "1784"]);
    }
    let grant = |viewer: u64, unit: u64| {
        let rows = shard.query_rows(&format!(
            "SELECT id FROM game_aoi_grant WHERE viewer_guid = {viewer} AND layer = 0 AND entity_guid = {unit}"
        ));
        rows.first().map(|row| number::<u64>(row, "id"))
    };
    let in_the_open = [grant(west, open), grant(east, open)];
    assert!(in_the_open.iter().all(Option::is_some));
    let turn = |guid: u64, x: &str, facing: f32, time: u32| {
        let opcode = lyracore_shared::opcodes::movement::MSG_MOVE_SET_FACING;
        shard.assert_call(
            "gw_movement_update",
            &[
                &support::actor(guid),
                &opcode.to_string(),
                "[0,0,0,0]",
                x,
                "0",
                "0",
                &facing.to_string(),
                &time.to_string(),
            ],
        );
    };
    let turns = [
        (west, WEST),
        (east, WEST),
        (west, EAST),
        (east, EAST),
        (west, WEST),
        (west, EAST),
        (east, WEST),
    ];
    let (mut west_faces, mut east_faces) = (EAST, EAST);
    for (time, (guid, facing)) in (1u32..).zip(turns) {
        if guid == west {
            west_faces = facing;
            turn(west, "0", facing, time * 100);
        } else {
            east_faces = facing;
            turn(east, "5", facing, time * 100);
        }
        assert_eq!(grant(west, east).is_some(), west_faces == EAST);
        assert_eq!(grant(east, west).is_some(), east_faces == WEST);
    }
    assert_eq!([grant(west, open), grant(east, open)], in_the_open);
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn gameobjects_enter_and_leave_with_the_viewer() {
    let (shard, _) = fixture("aoi-gameobject");
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "509001", "0", "0", "0", "0", "0", "0", "0", "0", "0", "0", "0",
        ],
    );
    let object = shard
        .query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 509001")
        .remove(0)["guid"]
        .clone();
    let original = number::<u64>(&grants(&shard, &object, 1)[0], "id");
    teleport(&shard, "50");
    assert_eq!(
        number::<u64>(&grants(&shard, &object, 1)[0], "id"),
        original
    );
    teleport(&shard, "109");
    assert_eq!(
        number::<u64>(&grants(&shard, &object, 1)[0], "id"),
        original
    );
    teleport(&shard, "112");
    assert!(grants(&shard, &object, 1).is_empty());
    teleport(&shard, "0");
    assert_eq!(grants(&shard, &object, 1).len(), 1);
}

fn number_of(value: &Value) -> f32 {
    value
        .as_f64()
        .map(|number| number as f32)
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or_else(|| panic!("not a number: {value}"))
}

/// Walks the wolf along y = 0 to `dest_x` and returns the x its stored row holds in the
/// transaction that grants (`granted`) or revokes the viewer's Grant of it, with the leg's speed.
fn walk_until_grant_changes(
    shard: &Standalone,
    wolf: &str,
    dest_x: f32,
    granted: bool,
) -> (f32, f32) {
    let updates = subscribe_with_fence(
        shard,
        &[
            &format!("SELECT * FROM game_world_entity WHERE guid = {wolf}"),
            &format!("SELECT * FROM game_aoi_grant WHERE viewer_guid = 1 AND entity_guid = {wolf}"),
            &format!("SELECT * FROM game_creature_spline WHERE guid = {wolf}"),
        ],
    );
    shard.assert_call(
        "debug_encounter_move",
        &[wolf, &dest_x.to_string(), "0", "0", "true"],
    );
    let walk = leg(shard, wolf);
    let dur_ms: u32 = number(&walk, "dur_ms");
    let speed_yd_per_ms = (dest_x - number::<f32>(&walk, "sx")).abs() / dur_ms as f32;
    assert!(
        poll_until(Duration::from_millis(u64::from(dur_ms)) * 3, || {
            !updates.deletes("game_creature_spline").is_empty()
        }),
        "the leg did not land"
    );
    fence_subscription(shard, &updates);
    let change = if granted { "inserts" } else { "deletes" };
    let transaction = updates
        .updates()
        .into_iter()
        .find(|update| {
            update["game_aoi_grant"][change]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        })
        .unwrap_or_else(|| panic!("the walk to {dest_x} never changed the Grant"));
    let stored = transaction["game_world_entity"]["inserts"]
        .as_array()
        .and_then(|rows| rows.first())
        .unwrap_or_else(|| panic!("the Grant changed without a stored pose change: {transaction}"));
    (number_of(&stored["x"]), speed_yd_per_ms)
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_walking_creature_enters_and_leaves_a_viewers_aoi_in_the_firing_after_it_crosses_the_edge() {
    let (shard, _) = fixture("aoi-walking-subject");
    // Both fixture displays use the default 0.389-yard radius.
    let reach_edge = 100.0 + 2.0 * 0.389;
    let keep_edge = reach_edge + 1.0;
    let start_x = keep_edge + PAST_EDGE_YD;
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), &start_x.to_string()],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist")
        .to_string();
    // Without a spawn row the wolf has no home, so its idle passes leave the scripted legs alone.
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    assert!(
        grants(&shard, &wolf, 0).is_empty(),
        "the wolf starts outside the AOI"
    );

    let (entered_x, speed) =
        walk_until_grant_changes(&shard, &wolf, reach_edge - PAST_EDGE_YD, true);
    let one_firing_yd = speed * (FIRING_MS + FIRING_SLACK_MS);
    let past_reach = reach_edge - entered_x;
    assert!(
        (0.0..=one_firing_yd).contains(&past_reach),
        "the Grant must come in the firing after the wolf crosses {reach_edge}, within \
         {one_firing_yd} yd, but it came {past_reach} yd past it"
    );

    let (left_x, speed) = walk_until_grant_changes(&shard, &wolf, keep_edge + PAST_EDGE_YD, false);
    let one_firing_yd = speed * (FIRING_MS + FIRING_SLACK_MS);
    let past_keep = left_x - keep_edge;
    assert!(
        (0.0..=one_firing_yd).contains(&past_keep),
        "the Grant must go in the firing after the wolf crosses {keep_edge}, within \
         {one_firing_yd} yd, but it went {past_keep} yd past it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn anonymous_call_cannot_replace_a_viewers_grant() {
    let (shard, wolf) = fixture_on(Standalone::start_for_strangers("aoi-regrant-authority"));
    let before = number::<u64>(&grants(&shard, &wolf, 0)[0], "id");
    let result = shard.call_anonymous("debug_regrant_unit", &[&wolf, "false", "0", "0"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("operator only"));
    assert_eq!(number::<u64>(&grants(&shard, &wolf, 0)[0], "id"), before);
}
