mod support;

use std::time::Duration;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_CONTROL, M_ROOT, M_STUN};
use support::{
    event_rows, leg, leg_destination, leg_point, lone_wolf, number, poll_until, position,
    subscribe_with_fence, Standalone, LEG_YD, POLL_TIMEOUT,
};

const HOLD_SPELL: u32 = 5_091_001;
const WALKED_BEFORE_HOLD: Duration = Duration::from_millis(1_300);

fn hold_spell(shard: &Standalone, mechanic: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &HOLD_SPELL),
            ("name", &"Fixture hold"),
            ("duration_ms", &600_000),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(HOLD_SPELL, 0)),
            ("spell_id", &HOLD_SPELL),
            ("kind", &A_CONTROL),
            ("p_0", &mechanic),
            ("p_0_kind", &3),
        ],
    );
}

fn near(a: (f32, f32, f32), b: (f32, f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05 && (a.2 - b.2).abs() < 0.05
}

fn a_held_walker_stops_where_it_is_drawn(name: &str, mechanic: i32) {
    let mut shard = Standalone::start(name);
    let wolf = lone_wolf(&mut shard);
    let guid = wolf["guid"].clone();
    hold_spell(&shard, mechanic);
    let (dest_x, y, z) = leg_destination(&wolf);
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
    let walk = leg(&shard, &guid);
    let dur_ms: u32 = number(&walk, "dur_ms");
    assert!(dur_ms >= 4_000, "{LEG_YD} yd walked in only {dur_ms} ms");

    let row_query = format!("SELECT * FROM game_world_entity WHERE guid = {guid}");
    let splines = subscribe_with_fence(
        &shard,
        &[&format!(
            "SELECT * FROM game_creature_spline WHERE guid = {guid}"
        )],
    );
    std::thread::sleep(WALKED_BEFORE_HOLD);
    shard.assert_call("debug_force_cast", &[&guid, &HOLD_SPELL.to_string()]);

    let mut halt = None;
    assert!(
        poll_until(POLL_TIMEOUT, || {
            halt = event_rows(&splines, "game_creature_spline")
                .into_iter()
                .find(|row| number::<u32>(row, "dur_ms") == 0);
            halt.is_some()
        }),
        "the held wolf never stopped"
    );
    let halt = halt.unwrap();
    let halted_at = (
        number::<f32>(&halt, "sx"),
        number::<f32>(&halt, "sy"),
        number::<f32>(&halt, "sz"),
    );
    let drawn = leg_point(&walk, number(&halt, "start_micros"));
    assert!(
        near(halted_at, drawn),
        "the stop must be where the client drew the wolf, {drawn:?}, but it is at {halted_at:?}"
    );
    assert!(
        (halted_at.0 - number::<f32>(&walk, "sx")).abs() > 1.0,
        "the wolf must have walked before the hold, or the test cannot tell a stop from a snap \
         back to the leg's start"
    );
    let stored = position(&shard.query_rows(&row_query).remove(0));
    assert!(
        near(stored, halted_at),
        "the stored row must hold the stop {halted_at:?}, but it is at {stored:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_rooted_mid_leg_stops_where_the_client_draws_it() {
    a_held_walker_stops_where_it_is_drawn("creature-leg-stop-root", M_ROOT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_stunned_mid_leg_stops_where_the_client_draws_it() {
    a_held_walker_stops_where_it_is_drawn("creature-leg-stop-stun", M_STUN);
}
