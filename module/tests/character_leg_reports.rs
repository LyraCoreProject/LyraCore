mod support;

use std::time::Duration;

use support::{actor, number, Row, Standalone};

const CHARACTER: &str = "1";
const STOP: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_STOP;
const STILL: &str = "[0,0,0,0]";

/// A Character on a straight server leg of `yards` along x, with the creature tick off so that
/// only a client report can end the leg row.
fn character_on_a_leg(name: &str, yards: f32) -> (Standalone, Row) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
    shard.clear_schedule("game_creature_move_schedule");
    let at = stored(&shard);
    let (x, y, z): (f32, f32, f32) = (number(&at, "x"), number(&at, "y"), number(&at, "z"));
    shard.assert_call(
        "debug_creature_path",
        &[
            CHARACTER,
            &(x + yards).to_string(),
            &y.to_string(),
            &z.to_string(),
            "false",
        ],
    );
    assert!(leg_row(&shard), "the Character starts a server leg");
    (shard, at)
}

fn stored(shard: &Standalone) -> Row {
    shard
        .query_rows(&format!(
            "SELECT x, y, z, last_move_ms FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0)
}

fn leg_row(shard: &Standalone) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT guid FROM game_creature_spline WHERE guid = {CHARACTER}"
        ))
        .is_empty()
}

/// A client report that the Character stands at `x` past its stored point.
fn report_at(shard: &Standalone, start: &Row, x: f32) {
    let time_ms = number::<u32>(&stored(shard), "last_move_ms").wrapping_add(1_000);
    let args = [
        actor(CHARACTER),
        STOP.to_string(),
        STILL.to_string(),
        x.to_string(),
        start["y"].clone(),
        start["z"].clone(),
        "0".to_string(),
        time_ms.to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_client_report_after_a_landing_ends_the_landed_leg() {
    // One yard at walking speed lands in 0.4 s.
    let (shard, start) = character_on_a_leg("leg-report-landed", 1.0);
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        leg_row(&shard),
        "with the creature tick off the landed row stays"
    );
    let reported = number::<f32>(&start, "x") + 1.5;
    report_at(&shard, &start, reported);
    assert!(
        !leg_row(&shard),
        "the client's report after the landing ends the leg, so the report is where it is"
    );
    assert_eq!(number::<f32>(&stored(&shard), "x"), reported);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_client_report_during_a_server_leg_keeps_the_leg() {
    // Thirty yards at walking speed take 12 s.
    let (shard, start) = character_on_a_leg("leg-report-in-flight", 30.0);
    report_at(&shard, &start, number::<f32>(&start, "x") + 25.0);
    assert!(
        leg_row(&shard),
        "a report mid-leg leaves the leg, so the Character stays where the leg draws it"
    );
}
