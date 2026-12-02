mod support;

use std::time::Duration;

use lyracore_shared::terrain::cell_index;
use serde_json::json;
use support::{
    event_rows, leg, leg_destination, leg_point, lone_wolf, number, poll_until,
    subscribe_with_fence, NavigationCellRow, Standalone, POLL_TIMEOUT,
};

const NEAR: (f32, f32) = (-8900.0, -132.0);
const FAR: (f32, f32) = (-9000.0, -132.0);
const OTHER_MAP: u32 = 1;
const OTHER: (f32, f32) = (100.0, 100.0);

fn cell((x, y): (f32, f32)) -> (u16, u16) {
    (cell_index(x).unwrap(), cell_index(y).unwrap())
}

fn row(map_id: u32, at: (f32, f32), walkable: bool) -> NavigationCellRow {
    let (cell_x, cell_y) = cell(at);
    NavigationCellRow {
        map_id,
        cell_x,
        cell_y,
        base_z: 0.0,
        walkable,
    }
}

fn fixture_cell(at: (f32, f32), walkable: bool) -> serde_json::Value {
    let (cell_x, cell_y) = cell(at);
    json!({
        "cell_x": cell_x,
        "cell_y": cell_y,
        "base_z": 0.0,
        "walk": vec![if walkable { 255 } else { 0 }; lyracore_shared::nav::WALK_BYTES],
        "obs": [],
    })
}

/// What `nav::walkable` answers at `at`, as `debug_nav_probe` logs it.
fn walkable(shard: &Standalone, map_id: u32, at: (f32, f32)) -> String {
    shard.assert_call(
        "debug_nav_probe",
        &[&map_id.to_string(), &at.0.to_string(), &at.1.to_string()],
    );
    let logs = String::from_utf8_lossy(&shard.module_logs(50).stdout).into_owned();
    let probe = format!(
        "nav probe ({:.1},{:.1}) map {map_id}: walkable=",
        at.0, at.1
    );
    let line = logs
        .lines()
        .rev()
        .find_map(|line| line.split_once(&probe).map(|(_, rest)| rest.to_owned()))
        .expect("the probe logs its answer");
    line.split_whitespace().next().unwrap().to_owned()
}

fn revision(shard: &Standalone) -> u64 {
    shard
        .query_rows("SELECT revision FROM game_navigation_revision")
        .first()
        .map_or(0, |row| number(row, "revision"))
}

fn refused(shard: &Standalone, reducer: &str, args: &[&str]) -> String {
    let output = shard.call(reducer, args);
    assert!(!output.status.success(), "{reducer} was accepted");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_planned_path_halts_where_it_is_drawn_once_per_activation_of_any_map_and_not_at_staging() {
    let mut shard = Standalone::start("navigation-generation-halt");
    let wolf = lone_wolf(&mut shard);
    let guid = wolf["guid"].clone();
    let map_id: u32 = number(&wolf, "map_id");
    let start = (number::<f32>(&wolf, "x"), number::<f32>(&wolf, "y"));
    let (dest_x, y, z) = leg_destination(&wolf);
    let mid_x = (start.0 + dest_x) / 2.0;
    let points = json!([{"x": mid_x, "y": y, "z": z}, {"x": dest_x, "y": y, "z": z}]);
    let splines = subscribe_with_fence(
        &shard,
        &[&format!(
            "SELECT * FROM game_creature_spline WHERE guid = {guid}"
        )],
    );
    shard.assert_call(
        "debug_creature_waypoints",
        &[&guid, &points.to_string(), "false"],
    );
    let walk = leg(&shard, &guid);
    let halts = || {
        event_rows(&splines, "game_creature_spline")
            .into_iter()
            .filter(|row| number::<u32>(row, "dur_ms") == 0)
            .collect::<Vec<_>>()
    };

    let before = revision(&shard);
    support::stage_geometry_generation(&shard, 1, support::NAVIGATION, map_id, 1);
    support::append_navigation_cells(&shard, 1, &[row(map_id, start, true)]);
    std::thread::sleep(Duration::from_millis(1_200));
    assert!(halts().is_empty(), "staging must not halt a planned path");
    assert_eq!(revision(&shard), before, "staging changes no navigation");

    shard.assert_call("activate_geometry_generation", &["1"]);
    assert_eq!(
        revision(&shard),
        before + 1,
        "activation changes navigation once"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || !halts().is_empty()),
        "the activation never halted the planned path"
    );
    let halt = halts().remove(0);
    let halted_at = (number::<f32>(&halt, "sx"), number::<f32>(&halt, "sy"));
    let drawn = leg_point(&walk, number(&halt, "start_micros"));
    assert!(
        (halted_at.0 - drawn.0).abs() < 0.05 && (halted_at.1 - drawn.1).abs() < 0.05,
        "the wolf halts where it is drawn, {drawn:?}, not at {halted_at:?}"
    );
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(halts().len(), 1, "one activation halts the path once");

    let halted = shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {guid}"
    ));
    let from_x: f32 = number(&halted[0], "x");
    let again = json!([
        {"x": (from_x + dest_x) / 2.0, "y": y, "z": z},
        {"x": dest_x, "y": y, "z": z}
    ]);
    shard.assert_call(
        "debug_creature_waypoints",
        &[&guid, &again.to_string(), "false"],
    );
    support::import_navigation_generation(&shard, 2, &[row(OTHER_MAP, OTHER, true)]);
    assert_eq!(
        revision(&shard),
        before + 2,
        "each map's activation changes navigation once"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || halts().len() == 2),
        "the revision is one counter for the Shard, so another map's activation halts the new path too"
    );

    let fixture = json!([fixture_cell(start, false)]).to_string();
    let refusal = refused(
        &shard,
        "debug_put_navigation_cells",
        &[&map_id.to_string(), &fixture],
    );
    assert!(refusal.contains("imported"), "{refusal}");
    let unrelated = (OTHER_MAP + 1).to_string();
    let refusal = refused(
        &shard,
        "debug_put_navigation_cells",
        &[&unrelated, &fixture],
    );
    assert!(
        refusal.contains("imported"),
        "a fixture writes no map of a Shard that imported navigation: {refusal}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn legacy_navigation_stays_read_per_map_until_that_map_has_a_generation_and_is_then_removable() {
    let mut shard = Standalone::start("navigation-generation-legacy");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let legacy = |map_id: u32, cells: serde_json::Value| {
        shard.assert_call(
            "debug_put_legacy_navigation",
            &[&map_id.to_string(), &cells.to_string()],
        );
    };
    legacy(
        0,
        json!([fixture_cell(NEAR, false), fixture_cell(FAR, false)]),
    );
    legacy(OTHER_MAP, json!([fixture_cell(OTHER, false)]));
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(walkable(&shard, 0, NEAR), "Some(false)");
    assert_eq!(walkable(&shard, OTHER_MAP, OTHER), "Some(false)");
    let refusal = refused(&shard, "remove_legacy_navigation", &["0", "0"]);
    assert!(refusal.contains("still read"), "{refusal}");
    let fixture = json!([fixture_cell(NEAR, true)]).to_string();
    let refusal = refused(&shard, "debug_put_navigation_cells", &["0", &fixture]);
    assert!(refusal.contains("would hide"), "{refusal}");

    support::import_navigation_generation(&shard, 1, &[row(0, NEAR, true)]);
    assert_eq!(walkable(&shard, 0, NEAR), "Some(true)");
    assert_eq!(
        walkable(&shard, 0, FAR),
        "None",
        "a map with an active generation reads none of its legacy cells"
    );
    assert_eq!(walkable(&shard, OTHER_MAP, OTHER), "Some(false)");
    let sweep = |columns: std::ops::Range<u16>| {
        for first_column in columns.step_by(4) {
            shard.assert_call(
                "remove_legacy_navigation",
                &["0", &first_column.to_string()],
            );
        }
    };
    sweep(0..cell(NEAR).0 / 4 * 4);
    assert_eq!(
        shard.query_rows("SELECT key FROM game_nav_chunk").len(),
        3,
        "an interrupted sweep leaves the columns it did not reach"
    );
    sweep(0..1024);
    let left = shard.query_rows("SELECT map_id FROM game_nav_chunk");
    assert_eq!(left.len(), 1, "the other map keeps its legacy row");
    assert_eq!(left[0]["map_id"], OTHER_MAP.to_string());
    assert_eq!(walkable(&shard, OTHER_MAP, OTHER), "Some(false)");
    assert_eq!(walkable(&shard, 0, NEAR), "Some(true)");

    shard.assert_sql("DELETE FROM game_gameobject WHERE map_id = 0");
    shard.assert_call("arm_all_pools", &[]);
    assert!(
        !shard
            .query_rows("SELECT guid FROM game_gameobject WHERE map_id = 0")
            .is_empty(),
        "a map whose legacy rows are swept still counts as imported through its generation"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fixture_writes_only_its_own_generation_and_a_reimport_replaces_it() {
    let mut shard = Standalone::start("navigation-generation-fixture");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_put_navigation_cells", &["5", "[]"]);
    assert!(
        shard
            .query_rows("SELECT id FROM game_geometry_generation WHERE map_id = 5")
            .is_empty(),
        "an empty put creates no fixture generation"
    );
    let (cell_x, cell_y) = cell(NEAR);
    support::put_terrain_cells(
        &shard,
        0,
        &[support::flat_terrain_cell(cell_x, cell_y, 0.0, 0)],
    );
    let before = revision(&shard);
    let fixture = json!([fixture_cell(NEAR, false)]).to_string();
    shard.assert_call("debug_put_navigation_cells", &["0", &fixture]);
    assert_eq!(
        revision(&shard),
        before + 1,
        "a map with fixture terrain takes fixture navigation"
    );
    assert_eq!(walkable(&shard, 0, NEAR), "Some(false)");
    shard.assert_call(
        "debug_put_legacy_navigation",
        &[
            "0",
            &json!([fixture_cell((-9100.0, -132.0), false)]).to_string(),
        ],
    );
    let refusal = refused(&shard, "remove_legacy_navigation", &["0", "0"]);
    assert!(
        refusal.contains("no active imported"),
        "a fixture generation does not replace legacy rows: {refusal}"
    );

    support::import_navigation_generation(&shard, 1, &[row(0, FAR, true)]);
    assert_eq!(
        walkable(&shard, 0, NEAR),
        "None",
        "the import replaced the fixture"
    );
    assert_eq!(walkable(&shard, 0, FAR), "Some(true)");
    let fixture_generation = (u64::MAX - (1 << 32)).to_string();
    while !shard
        .query_rows(&format!(
            "SELECT id FROM game_geometry_generation WHERE id = {fixture_generation}"
        ))
        .is_empty()
    {
        shard.assert_call("discard_geometry_generation", &[&fixture_generation]);
    }
    assert!(shard
        .query_rows(&format!(
            "SELECT key FROM game_navigation_cell WHERE generation_id = {fixture_generation}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_discard_call_deletes_a_bounded_batch_and_the_next_call_finishes_the_generation() {
    let mut shard = Standalone::start("navigation-generation-bounded-discard");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let cell = |cell_x: u16, cell_y: u16| NavigationCellRow {
        map_id: 0,
        cell_x,
        cell_y,
        base_z: 0.0,
        walkable: true,
    };
    let first_band: Vec<_> = (0..4)
        .flat_map(|x| (0..650).map(move |y| (x, y)))
        .map(|(x, y)| cell(x, y))
        .collect();
    let second_band: Vec<_> = (0..100).map(|y| cell(4, y)).collect();
    let total = first_band.len() + second_band.len();
    support::stage_geometry_generation(&shard, 1, support::NAVIGATION, 0, total as u32);
    for batch in first_band.chunks(1_300) {
        support::append_navigation_cells(&shard, 1, batch);
    }
    support::append_navigation_cells(&shard, 1, &second_band);
    let left = || {
        shard
            .query_rows("SELECT key FROM game_navigation_cell WHERE generation_id = 1")
            .len()
    };
    assert_eq!(left(), total);

    shard.assert_call("discard_geometry_generation", &["1"]);
    assert_eq!(
        left(),
        second_band.len(),
        "a call stops after the band that reaches its 2,500-cell budget"
    );
    assert_eq!(
        shard.query_rows("SELECT stored_cells FROM game_geometry_generation WHERE id = 1")[0]
            ["stored_cells"],
        second_band.len().to_string()
    );
    shard.assert_call("discard_geometry_generation", &["1"]);
    assert_eq!(left(), 0);
    assert!(shard
        .query_rows("SELECT id FROM game_geometry_generation WHERE id = 1")
        .is_empty());
}
