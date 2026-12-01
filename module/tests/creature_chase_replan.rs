mod support;

use std::time::Duration;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::{event_rows, leg_point, number, subscribe_with_fence, Row, Standalone};

const PLAYER: u64 = 1;
const WOLF_AHEAD_YD: f32 = 25.0;
const SIDESTEP_YD: f32 = 12.0;
const CHASED_BEFORE_SIDESTEP: Duration = Duration::from_millis(900);
const CHASED_AFTER_SIDESTEP: Duration = Duration::from_millis(2_500);

fn point(row: &Row, axes: [&str; 3]) -> (f32, f32, f32) {
    let [x, y, z] = axes.map(|axis| number::<f32>(row, axis));
    (x, y, z)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chasing_creature_starts_each_new_leg_where_the_client_draws_it() {
    let mut shard = Standalone::start("creature-chase-replan");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0.0 WHERE guid = {PLAYER}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &PLAYER.to_string(),
            &TEST_WOLF_ENTRY.to_string(),
            &WOLF_AHEAD_YD.to_string(),
        ],
    );
    let wolf: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {PLAYER} OR guid = {wolf}"
    ));
    let player = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {PLAYER}"
        ))
        .remove(0);
    let (x, y, z) = point(&player, ["x", "y", "z"]);

    let splines = subscribe_with_fence(
        &shard,
        &[&format!(
            "SELECT * FROM game_creature_spline WHERE guid = {wolf}"
        )],
    );
    shard.assert_call("debug_engage", &[&wolf.to_string(), &PLAYER.to_string()]);
    std::thread::sleep(CHASED_BEFORE_SIDESTEP);
    shard.assert_call(
        "debug_teleport",
        &[
            &PLAYER.to_string(),
            &player["map_id"],
            &x.to_string(),
            &(y + SIDESTEP_YD).to_string(),
            &z.to_string(),
            "0",
        ],
    );
    std::thread::sleep(CHASED_AFTER_SIDESTEP);

    let legs = event_rows(&splines, "game_creature_spline");
    let moving = legs
        .iter()
        .filter(|leg| number::<u32>(leg, "dur_ms") > 0)
        .count();
    assert!(
        moving >= 2,
        "the sidestep must make the chasing wolf plan a second leg: {legs:?}"
    );
    for pair in legs.windows(2) {
        let (previous, next) = (&pair[0], &pair[1]);
        let expected = leg_point(previous, number(next, "start_micros"));
        let start = point(next, ["sx", "sy", "sz"]);
        assert!(
            (start.0 - expected.0).abs() < 0.05
                && (start.1 - expected.1).abs() < 0.05
                && (start.2 - expected.2).abs() < 0.05,
            "a new leg must start where the client draws the wolf, {expected:?}, but it starts \
             at {start:?}: {previous:?} -> {next:?}"
        );
    }
}
