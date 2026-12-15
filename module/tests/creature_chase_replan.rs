mod support;

use std::time::Duration;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::{
    event_rows, leg, leg_destination, leg_point, number, poll_until, subscribe_with_fence, Row,
    Standalone,
};

const PLAYER: u64 = 1;
const WOLF_AHEAD_YD: f32 = 25.0;
const SIDESTEP_YD: f32 = 12.0;
const CHASED_BEFORE_SIDESTEP: Duration = Duration::from_millis(900);
const CHASED_AFTER_SIDESTEP: Duration = Duration::from_millis(2_500);
// Longer than the 2 s a creature stands still before it backs out of a Character.
const WALKED_BEFORE_REPLAN: Duration = Duration::from_millis(2_500);
const WALKED_AFTER_REPLAN: Duration = Duration::from_millis(500);
const BACK_OFF_AFTER_STILL_MICROS: u64 = 2_000_000;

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
    let first = legs
        .iter()
        .find(|leg| number::<u32>(leg, "dur_ms") > 0)
        .unwrap();
    let (dx, dy, _) = point(first, ["dx", "dy", "dz"]);
    assert!(
        ((dx - x).hypot(dy - y) - 4.5).abs() < 0.01,
        "the first run ends half a yard inside standing melee reach: {first:?}"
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_stopped_on_a_replanned_leg_stands_still_2_s_before_it_backs_out_of_a_character() {
    let mut shard = Standalone::start("creature-back-off-wait");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&PLAYER.to_string(), &TEST_WOLF_ENTRY.to_string(), "8"],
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
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {PLAYER} OR guid = {wolf}"
    ));
    let stored_query = format!("SELECT * FROM game_world_entity WHERE guid = {wolf}");
    let home = shard.query_rows(&stored_query).remove(0);
    let (home_x, home_y, z) = point(&home, ["x", "y", "z"]);
    let (away_x, away_y, _) = leg_destination(&home);
    let walk_to = |x: f32, y: f32| {
        shard.assert_call(
            "debug_encounter_move",
            &[
                &wolf,
                &x.to_string(),
                &y.to_string(),
                &z.to_string(),
                "false",
            ],
        );
    };
    walk_to(away_x, away_y);
    std::thread::sleep(WALKED_BEFORE_REPLAN);
    walk_to(home_x, home_y);
    std::thread::sleep(WALKED_AFTER_REPLAN);
    shard.assert_call(
        "debug_creature_face",
        &[&wolf, &home_x.to_string(), &home_y.to_string()],
    );
    let stopped_micros: u64 = number(&leg(&shard, &wolf), "start_micros");
    let stopped = shard.query_rows(&stored_query).remove(0);
    let (x, y, _) = point(&stopped, ["x", "y", "z"]);

    let splines = subscribe_with_fence(
        &shard,
        &[&format!(
            "SELECT * FROM game_creature_spline WHERE guid = {wolf}"
        )],
    );
    shard.assert_call(
        "debug_teleport",
        &[
            &PLAYER.to_string(),
            &stopped["map_id"],
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "0",
        ],
    );
    shard.assert_call("debug_engage", &[&wolf, &PLAYER.to_string()]);
    let back_off = || {
        event_rows(&splines, "game_creature_spline")
            .into_iter()
            .find(|leg| number::<u64>(leg, "back_off_from") != 0)
    };
    assert!(
        poll_until(Duration::from_secs(5), || back_off().is_some()),
        "the wolf never backed out of the Character standing inside it"
    );
    let backed_off_micros: u64 = number(&back_off().unwrap(), "start_micros");
    assert!(
        backed_off_micros >= stopped_micros + BACK_OFF_AFTER_STILL_MICROS - 1_000,
        "the stop ended a leg in flight, so the wolf must stand still 2 s from it before backing \
         off, but it backed off {} ms after the stop",
        (backed_off_micros - stopped_micros) / 1_000
    );
}
