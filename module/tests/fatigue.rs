mod support;

use std::time::{Duration, Instant};

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
use lyracore_shared::constants::player_flags;
use lyracore_shared::terrain::cell_index;
use lyracore_test_support::{NativePacket, ReducerConnection};
use serde_json::json;
use support::{actor, number, poll_until, Standalone, POLL_TIMEOUT};

const PLAYER: &str = "1";
const MAP_ID: u32 = 0;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;

const DEEP_WATER: (f32, f32, f32) = (-8900.0, -132.0, -1.0);
const SAFE_WATER: (f32, f32, f32) = (-9000.0, -132.0, -1.0);

const STEALTH: u32 = 5_116_201;
const FROST_NOVA: u32 = 5_116_202;
// AURA_INTERRUPT_DAMAGE_CANCELS, kept in `aura_interrupt` bit 0.
const BREAKS_ON_DAMAGE: u16 = 0x1;

const FULL_FATIGUE_MS: u32 = 60_000;
// SMSG_ENVIRONMENTAL_DAMAGE_LOG: guid u64, then the damage type u8, then the damage.
const DAMAGE_LOG_TYPE_END: usize = 9;
const PACKET_WAIT: Duration = Duration::from_secs(10);

fn fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let cells: Vec<_> = [(DEEP_WATER, u64::MAX), (SAFE_WATER, 0)]
        .iter()
        .map(|((x, y, _), deep_water_tiles)| {
            let (cell_x, cell_y) = (cell_index(*x).unwrap(), cell_index(*y).unwrap());
            let mut cell = support::flat_terrain_cell(cell_x, cell_y, -50.0, 0);
            cell["has_liquid"] = json!(true);
            cell["deep_water_tiles"] = json!(deep_water_tiles);
            cell
        })
        .collect();
    support::put_terrain_cells(&shard, MAP_ID, &cells);
    shard.assert_call("debug_spawn_player_entity", &[PLAYER]);
    shard
}

fn move_to(shard: &Standalone, (x, y, z): (f32, f32, f32), move_time_ms: u32) {
    shard.assert_call(
        "gw_movement_update",
        &[
            &actor(PLAYER),
            &HEARTBEAT.to_string(),
            "[]",
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "0.0",
            &move_time_ms.to_string(),
        ],
    );
}

fn fatigue_rows(shard: &Standalone) -> Vec<support::Row> {
    shard.query_rows(&format!(
        "SELECT * FROM game_fatigue_state WHERE entity_guid = {PLAYER}"
    ))
}

fn enter_world(shard: &Standalone) -> ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call(
        "debug_native_enter_world",
        json!([PLAYER.parse::<u64>().unwrap()]),
    )
    .unwrap();
    wire.drain_packets();
    wire
}

fn encoded(message: ServerOpcodeMessage) -> lyracore_protocol::world::Packet {
    lyracore_protocol::world::encode(&message).unwrap()
}

fn receives(wire: &mut ReducerConnection, expected: impl Fn(&NativePacket) -> bool) -> bool {
    let deadline = Instant::now() + PACKET_WAIT;
    while Instant::now() < deadline {
        if wire
            .wait_for_packets(Duration::from_secs(1))
            .unwrap()
            .iter()
            .any(&expected)
        {
            return true;
        }
    }
    false
}

fn receives_exactly(wire: &mut ReducerConnection, message: ServerOpcodeMessage) -> bool {
    let packet = encoded(message);
    receives(wire, |received| {
        received.opcode == Some(packet.opcode) && received.body == packet.body
    })
}

fn exhaust_now(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_fatigue_state SET remaining_micros = 0 WHERE entity_guid = {PLAYER}"
    ));
}

fn entity(shard: &Standalone) -> support::Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {PLAYER}"
        ))
        .remove(0)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn entering_water_clears_both_the_mount_aura_and_its_display() {
    use lyracore_package_delta::fixture_ids::FIXTURE_MOUNT_SPELL;
    use lyracore_shared::spell_custom::BREAK_IN_WATER;

    let shard = fixture("water-dismount");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET custom_flags = {BREAK_IN_WATER} WHERE spell_id = {FIXTURE_MOUNT_SPELL}"
    ));
    shard.assert_call(
        "debug_force_cast",
        &[PLAYER, &FIXTURE_MOUNT_SPELL.to_string()],
    );
    assert_ne!(number::<u32>(&entity(&shard), "mount_display_id"), 0);
    move_to(&shard, (SAFE_WATER.0, SAFE_WATER.1, -5.0), 1000);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {FIXTURE_MOUNT_SPELL}"
        ))
        .is_empty());
    let rider = entity(&shard);
    assert_eq!(number::<u32>(&rider, "mount_display_id"), 0);
    assert_eq!(number::<u32>(&rider, "run_speed_mult_bp"), 10_000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deep_water_exhausts_a_motionless_character_and_safe_water_recovers_it() {
    let shard = fixture("fatigue-exhaustion");
    let mut wire = enter_world(&shard);
    move_to(&shard, SAFE_WATER, 1000);
    assert!(
        fatigue_rows(&shard).is_empty(),
        "safe water starts no timer"
    );

    move_to(&shard, DEEP_WATER, 2000);
    assert_eq!(fatigue_rows(&shard)[0]["in_deep_water"], "true");
    assert!(
        receives_exactly(
            &mut wire,
            codec::build_fatigue_timer_start(true, FULL_FATIGUE_MS, FULL_FATIGUE_MS)
        ),
        "deep water starts the draining fatigue timer"
    );

    let max_health: u32 = number(&entity(&shard), "max_health");
    exhaust_now(&shard);
    assert!(
        poll_until(POLL_TIMEOUT, || number::<u32>(&entity(&shard), "health")
            < max_health),
        "the tick exhausts the Character without movement"
    );
    let exhaustion = encoded(codec::build_exhaustion_damage_log(
        PLAYER.parse().unwrap(),
        0,
    ));
    assert!(
        receives(&mut wire, |received| {
            received.opcode == Some(exhaustion.opcode)
                && received.body.get(..DAMAGE_LOG_TYPE_END)
                    == exhaustion.body.get(..DAMAGE_LOG_TYPE_END)
        }),
        "the Character's client logs the exhaustion damage"
    );

    move_to(&shard, SAFE_WATER, 3000);
    assert!(
        poll_until(POLL_TIMEOUT, || fatigue_rows(&shard).is_empty()),
        "safe water recovers the timer"
    );
    assert!(
        receives_exactly(&mut wire, codec::build_fatigue_timer_stop()),
        "recovery stops the fatigue timer"
    );
    assert_eq!(entity(&shard)["dead"], "false");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_exhausted_ghost_returns_to_a_graveyard() {
    let shard = fixture("fatigue-ghost");
    shard.assert_call("debug_set_health", &[PLAYER, "0"]);
    shard.assert_call("debug_repop", &[PLAYER]);
    assert_ne!(
        number::<u32>(&entity(&shard), "player_flags") & player_flags::GHOST,
        0
    );

    move_to(&shard, DEEP_WATER, 1000);
    assert_eq!(fatigue_rows(&shard).len(), 1, "a ghost feels fatigue");
    exhaust_now(&shard);

    assert!(
        poll_until(POLL_TIMEOUT, || fatigue_rows(&shard).is_empty()),
        "exhaustion ends the ghost's timer"
    );
    let ghost = entity(&shard);
    assert_ne!(
        number::<f32>(&ghost, "x"),
        DEEP_WATER.0,
        "moved to a graveyard"
    );
    assert_eq!(ghost["dead"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn exhaustion_damage_ends_stealth() {
    let shard = fixture("fatigue-stealth");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STEALTH),
            ("name", &"Fixture Stealth"),
            ("duration_ms", &600000),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STEALTH, 0)),
            ("spell_id", &STEALTH),
            ("kind", &lyracore_shared::spell::taxonomy::A_STEALTH),
            ("p_0", &0),
            ("p_0_kind", &3),
        ],
    );
    move_to(&shard, DEEP_WATER, 1000);
    shard.assert_call("debug_force_cast", &[PLAYER, &STEALTH.to_string()]);
    let stealth_auras = || {
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {STEALTH}"
            ))
            .len()
    };
    assert_eq!(stealth_auras(), 1);

    let max_health: u32 = number(&entity(&shard), "max_health");
    exhaust_now(&shard);
    assert!(
        poll_until(POLL_TIMEOUT, || number::<u32>(&entity(&shard), "health")
            < max_health),
        "the tick exhausts the Character"
    );
    assert_eq!(stealth_auras(), 0, "exhaustion damage ends Stealth");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn exhaustion_damage_breaks_an_aura_that_damage_breaks() {
    let shard = fixture("fatigue-breaks-aura");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FROST_NOVA),
            ("name", &"Fixture Frost Nova"),
            ("duration_ms", &600000),
            ("school_mask", &1),
            ("aura_interrupt", &BREAKS_ON_DAMAGE),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FROST_NOVA, 0)),
            ("spell_id", &FROST_NOVA),
            ("kind", &lyracore_shared::spell::taxonomy::A_CONTROL),
            ("p_0", &lyracore_shared::spell::taxonomy::M_ROOT),
            ("p_0_kind", &lyracore_shared::spell::taxonomy::P_MECHANIC),
        ],
    );
    move_to(&shard, DEEP_WATER, 1000);
    shard.assert_call("debug_force_cast", &[PLAYER, &FROST_NOVA.to_string()]);
    let roots = || {
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {FROST_NOVA}"
            ))
            .len()
    };
    assert_eq!(roots(), 1);

    let max_health: u32 = number(&entity(&shard), "max_health");
    exhaust_now(&shard);
    assert!(
        poll_until(POLL_TIMEOUT, || number::<u32>(&entity(&shard), "health")
            < max_health),
        "the tick exhausts the Character"
    );
    assert_eq!(roots(), 0, "exhaustion damage breaks the root");
}
