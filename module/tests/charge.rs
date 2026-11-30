mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{E_CHARGE, T_TARGET_ENEMY};
use support::{number, Row, Standalone};

const PLAYER: u64 = 1;
const CHARGE: u32 = 5_140_001;
const CHARGE_FROM_YD: f32 = 20.0;
const VIRTUAL_START_MICROS: i64 = 1_800_000_000_000_000;
const STEP_MICROS: i64 = 50_000;
// Two 100 ms melee ticks: the first swing comes at the first melee tick after the landing.
const PROMPT_MS: u32 = 200;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charging_character_reports_no_swing_error_and_swings_once_it_lands() {
    let (shard, wolf) = stage("charge-first-swing");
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
    let landed_ms = ((started / 1_000) as u32).wrapping_add(duration_ms);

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
    let after_landing_ms = swung_ms.wrapping_sub(landed_ms);
    assert!(
        after_landing_ms < PROMPT_MS,
        "the first swing comes {after_landing_ms} ms after the {duration_ms} ms leg lands; a swing \
         before the landing wraps to a huge value"
    );
}

fn stage(name: &str) -> (Standalone, u64) {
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
            ("is_negative", &true),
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
    // The wolf stands, and the Charge leg's row stays after it lands.
    shard.clear_schedule("game_creature_move_schedule");
    (shard, wolf)
}

fn attack(shard: &Standalone) -> Option<Row> {
    shard
        .query_rows(&format!(
            "SELECT swing_error, last_swing_ms FROM game_melee_attack WHERE attacker_guid = {PLAYER}"
        ))
        .pop()
}
