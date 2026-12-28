mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{E_CHARGE, T_TARGET_ENEMY};
use support::{actor, leg, leg_point, number, Row, Standalone};

const PLAYER: u64 = 1;
const CHARGE: u32 = 5_140_001;
const CHARGE_FROM_YD: f32 = 20.0;
const VIRTUAL_START_MICROS: i64 = 1_800_000_000_000_000;
const STEP_MICROS: i64 = 50_000;
// A 20 yd charge delays ready hands by 200 ms plus 40 ms per yard between hitboxes.
const MAX_WAIT_MS: u32 = 200 + CHARGE_FROM_YD as u32 * 40;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charging_character_reports_no_swing_error_and_swings_once_it_lands() {
    let (shard, wolf) = stage("charge-first-swing", Advance::Off);
    // The attack is armed before the Charge, as a client that sent CMSG_ATTACKSWING arms it.
    shard.assert_call("debug_engage", &[&PLAYER.to_string(), &wolf.to_string()]);
    shard.assert_call(
        "debug_force_cast_at",
        &[&PLAYER.to_string(), &CHARGE.to_string(), &wolf.to_string()],
    );
    let leg = shard
        .query_rows(&format!(
            "SELECT start_micros, dur_ms FROM game_creature_spline WHERE guid = {PLAYER}"
        ))
        .pop()
        .expect("the Charge moves the Character on a leg");
    let started: u64 = number(&leg, "start_micros");
    let duration_ms: u32 = number(&leg, "dur_ms");
    // The melee row keeps Realm Clock milliseconds as a wrapping u32.
    assert!(
        (640..=660).contains(&duration_ms),
        "15.5 yards at 24 yd/s, got {duration_ms} ms"
    );

    let mut swung_ms = None;
    for _ in 0..60 {
        shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
        let row = attack(&shard).expect("the melee attack stays armed");
        assert_eq!(
            number::<u8>(&row, "swing_error"),
            0,
            "a charging Character records no swing error, so the client is sent none"
        );
        let last_swing: u32 = number(&row, "last_swing_ms");
        if last_swing != 0 {
            swung_ms = Some(last_swing);
            break;
        }
    }
    let swung_ms = swung_ms.expect("the Character swings once it has landed");
    let elapsed = swung_ms.wrapping_sub((started / 1_000) as u32);
    assert!(
        elapsed >= duration_ms && elapsed > 850 && elapsed <= MAX_WAIT_MS + 200,
        "the first swing follows the launch delay and the {duration_ms} ms leg, got {elapsed} ms"
    );
}

#[derive(PartialEq)]
enum Advance {
    /// The creature tick runs on the virtual clock and advances the Charge leg.
    On,
    /// The wolf stands, and the Charge leg's row stays after it lands.
    Off,
}

fn stage(name: &str, advance: Advance) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&PLAYER.to_string(), &TEST_WOLF_ENTRY.to_string(), "5"],
    );
    let wolf: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    let player = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {PLAYER}"
        ))
        .remove(0);
    let (x, y, z): (f32, f32, f32) = (
        number(&player, "x"),
        number(&player, "y"),
        number(&player, "z"),
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true, orientation = 0.0 WHERE guid = {PLAYER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {y}, z = {z}, health = 1000000, \
         max_health = 1000000 WHERE guid = {wolf}",
        x + CHARGE_FROM_YD
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CHARGE),
            ("name", &"Charge fixture"),
            ("range_yd", &25),
            ("school_mask", &1),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CHARGE, 0)),
            ("spell_id", &CHARGE),
            ("kind", &E_CHARGE),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&VIRTUAL_START_MICROS.to_string()],
    );
    if advance == Advance::Off {
        shard.clear_schedule("game_creature_move_schedule");
        // Keep the target fixed through landing. AttackStart launches a chase immediately.
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET traits = {} WHERE guid = {wolf}",
            lyracore_shared::constants::creature_traits::SESSILE
        ));
    }
    (shard, wolf)
}

fn charge(shard: &Standalone, wolf: u64) -> Row {
    shard.assert_call(
        "debug_force_cast_at",
        &[&PLAYER.to_string(), &CHARGE.to_string(), &wolf.to_string()],
    );
    leg(shard, &PLAYER.to_string())
}

fn stand_beside_wall(shard: &Standalone, guid: u64) -> (f32, f32, f32) {
    use lyracore_shared::nav::{sub_center, walk_set, WALK_BYTES, WALK_DIM};
    use lyracore_shared::terrain::cell_index;
    use serde_json::json;

    let row = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    let [x, y, z] = ["x", "y", "z"].map(|axis| number::<f32>(&row, axis));
    let [cx, cy] = [x, y].map(|v| cell_index(v).unwrap());
    let mut cells = Vec::new();
    let mut ground = Vec::new();
    for cell_x in cx - 1..=cx + 1 {
        for cell_y in cy - 1..=cy + 1 {
            ground.push(support::flat_terrain_cell(cell_x, cell_y, z, 0));
            let mut walk = vec![255; WALK_BYTES];
            for nx in 0..WALK_DIM {
                for ny in 0..WALK_DIM {
                    let dx = sub_center(cell_x, nx, WALK_DIM) - x;
                    let dy = sub_center(cell_y, ny, WALK_DIM) - y;
                    if dx.abs() < 6. && dy > -1. {
                        walk_set(&mut walk, nx, ny, false);
                    }
                }
            }
            cells.push(json!({
                "cell_x": cell_x, "cell_y": cell_y, "base_z": z, "walk": walk, "obs": [],
            }));
        }
    }
    support::put_terrain_cells(shard, 0, &ground);
    shard.assert_call(
        "debug_put_navigation_cells",
        &["0", &json!(cells).to_string()],
    );
    (x, y, z)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn charge_lands_in_reach_of_a_target_in_a_wall_margin() {
    let (shard, wolf) = stage("charge-wall-margin", Advance::Off);
    let (x, y, z) = stand_beside_wall(&shard, wolf);
    let leg = charge(&shard, wolf);
    let [dx, dy, dz] = ["dx", "dy", "dz"].map(|axis| number::<f32>(&leg, axis));
    assert!((x - dx).hypot(y - dy) < 5.);
    assert!((dz - z).abs() < 0.01);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_chases_past_a_blocked_contact_point_to_the_victims_side() {
    let (shard, wolf) = stage("chase-wall-margin", Advance::On);
    let (x, y, z) = stand_beside_wall(&shard, PLAYER);
    // Creatures ignore a Character in god mode.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false WHERE guid = {PLAYER}"
    ));
    shard.assert_call("debug_engage", &[&wolf.to_string(), &PLAYER.to_string()]);
    // Each creature takes its turn in a pass that spans half a second.
    for _ in 0..60 {
        if on_leg(&shard, wolf) {
            break;
        }
        shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
    }
    let leg = leg(&shard, &wolf.to_string());
    let [dx, dy, dz] = ["dx", "dy", "dz"].map(|axis| number::<f32>(&leg, axis));
    assert!((x - dx).hypot(y - dy) < 5. && dy < y);
    assert!((dz - z).abs() < 0.01);
}

/// The Character's stored point, and where its Charge leg drew it when that point was written.
fn stored_and_drawn(shard: &Standalone, leg: &Row) -> ((f32, f32), (f32, f32)) {
    let row = shard
        .query_rows(&format!(
            "SELECT x, y, last_move_ms FROM game_world_entity WHERE guid = {PLAYER}"
        ))
        .remove(0);
    let started: i64 = number(leg, "start_micros");
    // `last_move_ms` keeps Realm Clock milliseconds as a wrapping u32.
    let elapsed_ms = number::<u32>(&row, "last_move_ms").wrapping_sub((started / 1_000) as u32);
    let (x, y, _) = leg_point(leg, started + i64::from(elapsed_ms) * 1_000);
    ((number(&row, "x"), number(&row, "y")), (x, y))
}

fn near(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05
}

fn on_leg(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT guid FROM game_creature_spline WHERE guid = {guid}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charging_character_is_stored_where_its_leg_draws_it_at_each_firing_and_at_its_landing() {
    let (shard, wolf) = stage("charge-stored-rows", Advance::On);
    let leg = charge(&shard, wolf);
    let mut stored = vec![stored_and_drawn(&shard, &leg)];
    for _ in 0..60 {
        if !on_leg(&shard, PLAYER) {
            break;
        }
        shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
        let now = stored_and_drawn(&shard, &leg);
        if stored.last().is_none_or(|last| last.0 != now.0) {
            stored.push(now);
        }
    }
    assert!(
        !on_leg(&shard, PLAYER),
        "the Charge leg lands and its row goes"
    );
    let (landing, walk) = stored.split_last().unwrap();
    let destination = (number::<f32>(&leg, "dx"), number::<f32>(&leg, "dy"));
    assert!(
        near(landing.0, destination),
        "the landing stores the destination {destination:?}: {stored:?}"
    );
    assert!(
        walk.len() >= 2,
        "the Character is stored at its leg's start and again mid-leg: {stored:?}"
    );
    for (at, drawn) in walk {
        assert!(
            near(*at, *drawn),
            "each write stores where the leg drew the Character then: {stored:?}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_mid_charge_is_saved_where_its_leg_last_drew_it() {
    let (shard, wolf) = stage("charge-logout", Advance::On);
    let leg = charge(&shard, wolf);
    let start = (number::<f32>(&leg, "sx"), number::<f32>(&leg, "sy"));
    let mut written = None;
    for _ in 0..20 {
        shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
        let now = stored_and_drawn(&shard, &leg);
        if !near(now.0, start) {
            written = Some(now);
            break;
        }
    }
    let (stored, drawn) = written.expect("a firing writes the charging Character mid-leg");
    assert!(on_leg(&shard, PLAYER), "the Charge has not landed yet");
    shard.assert_call("debug_logout_character", &[&PLAYER.to_string()]);

    let saved = shard
        .query_rows(&format!(
            "SELECT x, y FROM game_character WHERE guid = {PLAYER}"
        ))
        .remove(0);
    let saved = (number::<f32>(&saved, "x"), number::<f32>(&saved, "y"));
    assert!(
        near(saved, stored) && near(saved, drawn),
        "the save holds the point the leg drew at its last write, {drawn:?}, not {saved:?}"
    );
    let destination = (number::<f32>(&leg, "dx"), number::<f32>(&leg, "dy"));
    assert!(
        !near(saved, start) && !near(saved, destination),
        "the save is mid-leg: {saved:?}"
    );
}

fn attack(shard: &Standalone) -> Option<Row> {
    shard
        .query_rows(&format!(
            "SELECT swing_error, last_swing_ms FROM game_melee_attack WHERE attacker_guid = {PLAYER}"
        ))
        .pop()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hostile_charge_starts_melee_on_landing_only_if_the_victim_is_still_selected() {
    for (name, keep, reported) in [
        ("charge-selected", true, false),
        ("charge-cleared", false, false),
        ("charge-reported", true, true),
        ("charge-reported-cleared", false, true),
    ] {
        // With the creature tick off, only the client's report can end the leg.
        let advance = if reported { Advance::Off } else { Advance::On };
        let (shard, wolf) = stage(name, advance);
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET target_guid = {wolf} WHERE guid = {PLAYER}"
        ));
        let leg = charge(&shard, wolf);
        assert!(attack(&shard).is_none());
        if !keep {
            shard.assert_sql("UPDATE game_world_entity SET target_guid = 0 WHERE guid = 1");
        }
        if reported {
            for _ in 0..=number::<i64>(&leg, "dur_ms") * 1_000 / STEP_MICROS {
                shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
            }
            assert!(on_leg(&shard, PLAYER) && attack(&shard).is_none());
            report_stop_at_landing(&shard, &leg);
        }
        for _ in 0..60 {
            if !on_leg(&shard, PLAYER) {
                break;
            }
            shard.assert_call("debug_advance_virtual_clock", &[&STEP_MICROS.to_string()]);
        }
        assert!(!on_leg(&shard, PLAYER));
        assert_eq!(attack(&shard).is_some(), keep, "{name}");
    }
}

fn report_stop_at_landing(shard: &Standalone, leg: &Row) {
    let row = shard
        .query_rows(&format!(
            "SELECT last_move_ms FROM game_world_entity WHERE guid = {PLAYER}"
        ))
        .remove(0);
    let time_ms = number::<u32>(&row, "last_move_ms").wrapping_add(1_000);
    let stop = lyracore_shared::opcodes::movement::MSG_MOVE_STOP;
    let still = "[0,0,0,0]";
    shard.assert_call(
        "gw_movement_update",
        &[
            &actor(PLAYER.to_string()),
            &stop.to_string(),
            still,
            &leg["dx"],
            &leg["dy"],
            &leg["dz"],
            "0",
            &time_ms.to_string(),
        ],
    );
}
