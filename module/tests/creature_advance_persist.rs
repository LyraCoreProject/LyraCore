mod support;

use std::time::Duration;

use lyracore_shared::spatial::{grid_cell, GRID_CELL_SIZE, MAP_COORD_MAX};
use support::{
    event_rows, fence_subscription, leg, lone_wolf, number, poll_until, position,
    subscribe_with_fence, Row, Standalone,
};

// The creature tick advances each leg once per 500 ms; the slack covers a late firing.
const FIRING_MS: f32 = 500.0;
const FIRING_SLACK_MS: f32 = 250.0;
// At run speed this keeps the leg in its first cell for several firings.
const MIN_YD_TO_EDGE: f32 = 15.0;
const PAST_EDGE_YD: f32 = 3.0;

fn changed_columns(from: &Row, to: &Row) -> Vec<String> {
    from.keys()
        .filter(|column| from[*column] != to[*column])
        .cloned()
        .collect()
}

/// The x of the cell edge a leg along x from `x` meets first at least `MIN_YD_TO_EDGE` away, and
/// the direction it walks.
fn edge_ahead(x: f32, y: f32) -> (f32, f32) {
    let (grid_x, _) = grid_cell(x, y);
    let low = MAP_COORD_MAX - (grid_x + 1) as f32 * GRID_CELL_SIZE;
    let high = MAP_COORD_MAX - grid_x as f32 * GRID_CELL_SIZE;
    if high - x >= MIN_YD_TO_EDGE {
        (high, 1.0)
    } else {
        (low, -1.0)
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walking_creature_stores_its_leg_start_the_cell_it_enters_and_its_landing() {
    let mut shard = Standalone::start("creature-advance-persist");
    let wolf = lone_wolf(&mut shard);
    let guid = wolf["guid"].clone();
    let (x, y, z) = position(&wolf);
    let (edge_x, direction) = edge_ahead(x, y);
    let dest_x = edge_x + direction * PAST_EDGE_YD;
    assert_ne!(grid_cell(dest_x, y), grid_cell(x, y));

    shard.assert_call(
        "debug_encounter_move",
        &[
            &guid,
            &dest_x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "true",
        ],
    );
    let row_query = format!("SELECT * FROM game_world_entity WHERE guid = {guid}");
    let leg = leg(&shard, &guid);
    let leg_start = (number::<f32>(&leg, "sx"), number::<f32>(&leg, "sy"));
    let at_start = shard.query_rows(&row_query).remove(0);
    assert_eq!(
        (number::<f32>(&at_start, "x"), number::<f32>(&at_start, "y")),
        leg_start,
        "the stored row holds the leg's start"
    );
    let dur_ms: u32 = number(&leg, "dur_ms");
    let speed_yd_per_ms = (dest_x - leg_start.0).abs() / dur_ms as f32;

    let updates = subscribe_with_fence(
        &shard,
        &[
            &row_query,
            &format!("SELECT * FROM game_creature_spline WHERE guid = {guid}"),
        ],
    );
    assert!(
        poll_until(Duration::from_millis(u64::from(dur_ms)) * 3, || {
            !updates.deletes("game_creature_spline").is_empty()
        }),
        "the leg did not land"
    );
    fence_subscription(&shard, &updates);
    let mut stored: Vec<Row> = event_rows(&updates, "game_world_entity");
    stored.dedup();

    let [crossing, landing] = stored.as_slice() else {
        panic!(
            "the walk must write the stored row only on its cell crossing and landing: {stored:?}"
        );
    };
    let moved = changed_columns(crossing, landing);
    assert!(
        moved.iter().all(|column| matches!(
            column.as_str(),
            "x" | "y" | "z" | "grid_x" | "grid_y" | "cell" | "last_move_ms"
        )),
        "only the walk may change the stored row, but {moved:?} changed"
    );
    let crossed_x: f32 = number(crossing, "x");
    assert_ne!(
        grid_cell(crossed_x, y),
        grid_cell(x, y),
        "the first write is in the next cell: {crossing:?}"
    );
    let past_edge_yd = (crossed_x - edge_x) * direction;
    let one_firing_yd = speed_yd_per_ms * (FIRING_MS + FIRING_SLACK_MS);
    assert!(
        (0.0..=one_firing_yd).contains(&past_edge_yd),
        "the crossing must be stored in the firing after the leg passes the edge at {edge_x}, \
         within {one_firing_yd} yd, but it was stored {past_edge_yd} yd past it"
    );
    assert!(
        (number::<f32>(landing, "x") - dest_x).abs() < 0.01
            && (number::<f32>(landing, "y") - y).abs() < 0.01,
        "the landing must store the destination ({dest_x}, {y}): {landing:?}"
    );
}

fn due_micros(shard: &Standalone, guid: &str) -> u64 {
    let rows = shard.query_rows(&format!(
        "SELECT due_micros FROM game_creature_leg_due WHERE guid = {guid}"
    ));
    rows.first().map_or(0, |row| number(row, "due_micros"))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walking_creatures_leg_is_next_due_as_it_enters_the_next_cell_and_then_as_it_lands() {
    let mut shard = Standalone::start("creature-leg-due");
    let wolf = lone_wolf(&mut shard);
    let guid = wolf["guid"].clone();
    let (x, y, z) = position(&wolf);
    let (edge_x, direction) = edge_ahead(x, y);
    let dest_x = edge_x + direction * PAST_EDGE_YD;

    shard.assert_call(
        "debug_encounter_move",
        &[
            &guid,
            &dest_x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "false",
        ],
    );
    let leg = leg(&shard, &guid);
    let start_micros: u64 = number(&leg, "start_micros");
    let dur_ms: u64 = number(&leg, "dur_ms");
    let sx: f32 = number(&leg, "sx");
    let edge_micros =
        start_micros + ((edge_x - sx).abs() / (dest_x - sx).abs() * (dur_ms * 1000) as f32) as u64;
    assert_eq!(
        due_micros(&shard, &guid),
        start_micros,
        "a new leg is due at its first firing"
    );

    let timeout = Duration::from_millis(dur_ms) * 3;
    assert!(
        poll_until(timeout, || due_micros(&shard, &guid) != start_micros),
        "the first firing did not look at the leg"
    );
    let at_entry = due_micros(&shard, &guid);
    assert!(
        (edge_micros.saturating_sub(5_000)..=edge_micros + 5_000).contains(&at_entry),
        "after its first look the leg is next due as it enters the next cell, near \
         {edge_micros}, not {at_entry}"
    );
    let arrival_micros = start_micros + dur_ms * 1000;
    assert!(
        poll_until(timeout, || due_micros(&shard, &guid) != at_entry),
        "the leg was not looked at as it entered the next cell"
    );
    let after_entry = due_micros(&shard, &guid);
    assert!(
        after_entry == arrival_micros || after_entry == 0,
        "after its cell entry the leg is next due as it lands at {arrival_micros}, not \
         {after_entry}"
    );
    assert!(
        poll_until(timeout, || due_micros(&shard, &guid) == 0),
        "the landed leg keeps its due row"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_replanned_within_its_cell_writes_no_row_until_it_lands_facing_its_new_leg() {
    let mut shard = Standalone::start("creature-replan-in-cell");
    let wolf = lone_wolf(&mut shard);
    let guid = wolf["guid"].clone();
    let (x, y, z) = position(&wolf);
    let (_, direction) = edge_ahead(x, y);
    let away_x = x + direction * (MIN_YD_TO_EDGE - 5.0);
    let mv = |to_x: f32| {
        shard.assert_call(
            "debug_encounter_move",
            &[
                &guid,
                &to_x.to_string(),
                &y.to_string(),
                &z.to_string(),
                "false",
            ],
        );
    };
    mv(away_x);
    let first = leg(&shard, &guid);
    let first_spline: u64 = number(&first, "spline_id");
    std::thread::sleep(Duration::from_millis(1_200));

    let row_query = format!("SELECT * FROM game_world_entity WHERE guid = {guid}");
    let updates = subscribe_with_fence(&shard, &[&row_query]);
    mv(x);
    let second = leg(&shard, &guid);
    assert_ne!(number::<u64>(&second, "spline_id"), first_spline);
    let (sx, dx): (f32, f32) = (number(&second, "sx"), number(&second, "dx"));
    assert!(
        (sx - x).abs() > 0.5 && (dx - x).abs() < 0.01,
        "the second leg starts where the first drew the wolf: {second:?}"
    );
    let dur_ms: u64 = number(&second, "dur_ms");
    let spline_query = format!("SELECT * FROM game_creature_spline WHERE guid = {guid}");
    assert!(
        poll_until(Duration::from_millis(dur_ms) * 3, || {
            shard.query_rows(&spline_query).is_empty()
        }),
        "the second leg did not land"
    );
    fence_subscription(&shard, &updates);
    let mut stored: Vec<Row> = event_rows(&updates, "game_world_entity");
    stored.dedup();
    let [landing] = stored.as_slice() else {
        panic!("a re-plan within the cell writes no row; only the landing does: {stored:?}");
    };
    assert!(
        (number::<f32>(landing, "x") - x).abs() < 0.01,
        "the landing stores the destination: {landing:?}"
    );
    let facing: f32 = number(landing, "orientation");
    let along = if direction > 0.0 {
        std::f32::consts::PI
    } else {
        0.0
    };
    let off = (facing - along).rem_euclid(std::f32::consts::TAU);
    assert!(
        off.min(std::f32::consts::TAU - off) < 0.01,
        "the wolf lands facing along its second leg ({along}), not {facing}"
    );
}
