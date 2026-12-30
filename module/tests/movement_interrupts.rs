mod support;

use lyracore_package_delta::packed_spell_effect_id;
use support::{actor, fall, number, Standalone};

const CHARACTER: &str = "1";
const START_FORWARD: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_START_FORWARD;
const STOP: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_STOP;
const SET_FACING: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_SET_FACING;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;
const FALL_LAND: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_FALL_LAND;
const JUMP: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_JUMP;
const JUMPING: &str = "[0,32,0,0]";
const FORWARD: &str = "[1,0,0,0]";
const STILL: &str = "[0,0,0,0]";

const ROOT_A: u32 = 5_090_901;
const ROOT_B: u32 = 5_090_902;
const SHADOWMELD: u32 = 5_090_903;
const STEALTH: u32 = 5_090_904;
const FROST_NOVA: u32 = 5_090_905;
const DIVINE_SHIELD: u32 = 5_090_906;
// Source aura SPELL_AURA_SCHOOL_IMMUNITY in an immunity effect's p1: docs/schema.md#damage-shields.
const SCHOOL_IMMUNITY: i32 = 39;

// aura_interrupt bit 0 is break-on-damage and bit 1 break-on-move, from the vanilla interrupt flags.
fn fixture(name: &str) -> (Standalone, [f32; 3]) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
    let a_control = lyracore_shared::spell::taxonomy::A_CONTROL;
    let a_stealth = lyracore_shared::spell::taxonomy::A_STEALTH;
    let m_root = lyracore_shared::spell::taxonomy::M_ROOT;
    for (spell_id, kind, p0, aura_interrupt) in [
        (ROOT_A, a_control, m_root, 0),
        (ROOT_B, a_control, m_root, 0),
        (SHADOWMELD, a_stealth, 0, 2),
        (STEALTH, a_stealth, 0, 0),
        (FROST_NOVA, a_control, m_root, 1),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &format!("Fixture {spell_id}")),
                ("duration_ms", &600000),
                ("school_mask", &1),
                ("aura_interrupt", &aura_interrupt),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("kind", &kind),
                ("p_0", &p0),
                ("p_0_kind", &3),
            ],
        );
    }
    let rows = shard.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    let [x, y, z] = ["x", "y", "z"].map(|axis| number(&rows[0], axis));
    (shard, [x, y, z])
}

fn cast(shard: &Standalone, spell_id: u32) {
    shard.assert_call("debug_force_cast", &[CHARACTER, &spell_id.to_string()]);
}

fn send_move(shard: &Standalone, opcode: u32, flags: &str, at: [f32; 3], o: f32, time_ms: u32) {
    let [x, y, z] = at;
    let args = [
        actor(CHARACTER),
        opcode.to_string(),
        flags.to_string(),
        x.to_string(),
        y.to_string(),
        z.to_string(),
        o.to_string(),
        time_ms.to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

// A movement body with no transport, swimming or jumping tail: flags, timestamp, pose and fall time.
fn landing_body(fall_time_ms: u32) -> String {
    let mut body = vec![0u8; 24];
    body.extend_from_slice(&fall_time_ms.to_le_bytes());
    format!(
        "[{}]",
        body.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
    )
}

fn health(shard: &Standalone) -> u32 {
    let rows = shard.query_rows("SELECT health FROM game_world_entity WHERE guid = 1");
    number(&rows[0], "health")
}

fn position(shard: &Standalone) -> (f32, f32) {
    let rows = shard.query_rows("SELECT x, orientation FROM game_world_entity WHERE guid = 1");
    (number(&rows[0], "x"), number(&rows[0], "orientation"))
}

fn auras(shard: &Standalone, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {spell_id}"
        ))
        .len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rooted_character_turns_but_moves_only_after_the_last_root_ends() {
    let (shard, [x, y, z]) = fixture("movement-root");
    cast(&shard, ROOT_A);
    cast(&shard, ROOT_B);
    let held = position(&shard);

    send_move(&shard, START_FORWARD, FORWARD, [x + 3.0, y, z], 0.5, 10);
    assert_eq!(
        position(&shard),
        held,
        "a steering heartbeat must not translate"
    );

    send_move(&shard, STOP, STILL, [x + 1.0, y, z], 1.5, 20);
    assert_eq!(position(&shard), (x + 1.0, 1.5));
    send_move(&shard, SET_FACING, STILL, [x + 1.0, y, z], 2.5, 30);
    assert_eq!(
        position(&shard),
        (x + 1.0, 2.5),
        "a rooted Character still turns"
    );

    send_move(&shard, FALL_LAND, FORWARD, [x + 2.0, y, z], 2.5, 35);
    assert_eq!(position(&shard).0, x + 2.0, "a landing is never dropped");

    shard.assert_sql(&format!("DELETE FROM game_aura WHERE spell_id = {ROOT_A}"));
    send_move(&shard, START_FORWARD, FORWARD, [x + 4.0, y, z], 2.5, 40);
    assert_eq!(position(&shard).0, x + 2.0, "the second root still holds");

    shard.assert_sql(&format!("DELETE FROM game_aura WHERE spell_id = {ROOT_B}"));
    send_move(&shard, START_FORWARD, FORWARD, [x + 4.0, y, z], 2.5, 50);
    assert_eq!(position(&shard).0, x + 4.0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn moving_ends_shadowmeld_but_keeps_stealth() {
    let (shard, [x, y, z]) = fixture("movement-shadowmeld");
    cast(&shard, SHADOWMELD);
    send_move(&shard, SET_FACING, STILL, [x, y, z], 1.0, 10);
    assert_eq!(
        auras(&shard, SHADOWMELD),
        1,
        "turning in place keeps Shadowmeld"
    );
    send_move(&shard, HEARTBEAT, STILL, [x, y, z], 1.0, 15);
    // The stored row can lag the client; a stop that lands after the cast is not a move.
    send_move(&shard, STOP, STILL, [x + 3.0, y, z], 1.0, 18);
    assert_eq!(
        auras(&shard, SHADOWMELD),
        1,
        "standing still keeps Shadowmeld"
    );
    send_move(&shard, START_FORWARD, FORWARD, [x + 3.0, y, z], 1.0, 20);
    assert_eq!(auras(&shard, SHADOWMELD), 0);

    cast(&shard, SHADOWMELD);
    send_move(&shard, JUMP, JUMPING, [x + 3.0, y, z], 1.0, 25);
    assert_eq!(auras(&shard, SHADOWMELD), 0, "a jump in place is movement");

    cast(&shard, STEALTH);
    send_move(&shard, START_FORWARD, FORWARD, [x + 6.0, y, z], 1.0, 30);
    assert_eq!(auras(&shard, STEALTH), 1, "Rogue Stealth allows movement");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damaging_fall_breaks_an_aura_that_damage_breaks() {
    let (shard, [x, y, z]) = fixture("movement-fall-breaks-aura");
    let full_health = health(&shard);
    cast(&shard, FROST_NOVA);

    send_move(&shard, FALL_LAND, &landing_body(0), [x, y, z], 1.0, 10);
    assert_eq!(auras(&shard, FROST_NOVA), 1, "a harmless landing keeps it");

    fall(&shard, 1, 21.7, 1_500, 20);
    let hurt = health(&shard);
    assert!(
        0 < hurt && hurt < full_health,
        "the fall hurts but does not kill"
    );
    assert_eq!(auras(&shard, FROST_NOVA), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fall_does_nothing_to_a_character_immune_to_physical_damage() {
    let (shard, _) = fixture("movement-fall-immune");
    let full_health = health(&shard);
    cast(&shard, FROST_NOVA);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &DIVINE_SHIELD),
            ("name", &"Fixture Divine Shield"),
            ("duration_ms", &600000),
            ("school_mask", &2),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DIVINE_SHIELD, 0)),
            ("spell_id", &DIVINE_SHIELD),
            ("kind", &lyracore_shared::spell::taxonomy::A_IMMUNITY),
            ("p_0", &0x7F),
            ("p_0_kind", &lyracore_shared::spell::taxonomy::P_SCHOOL_MASK),
            ("p_1", &SCHOOL_IMMUNITY),
        ],
    );
    cast(&shard, DIVINE_SHIELD);
    assert_eq!(auras(&shard, DIVINE_SHIELD), 1, "the immunity must be up");

    fall(&shard, 1, 21.7, 1_500, 10);

    assert_eq!(health(&shard), full_health);
    assert_eq!(auras(&shard, FROST_NOVA), 1, "no damage keeps the root");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damaging_fall_ends_stealth_and_a_harmless_landing_keeps_it() {
    let (shard, [x, y, z]) = fixture("movement-fall-stealth");
    let full_health = health(&shard);
    cast(&shard, STEALTH);

    send_move(&shard, FALL_LAND, &landing_body(0), [x, y, z], 1.0, 10);
    assert_eq!(
        health(&shard),
        full_health,
        "a landing with no fall is free"
    );
    assert_eq!(auras(&shard, STEALTH), 1, "no damage keeps Stealth");

    fall(&shard, 1, 21.7, 3_000, 20);
    assert!(health(&shard) < full_health, "a 21.7 yd fall hurts");
    assert_eq!(auras(&shard, STEALTH), 0, "fall damage ends Stealth");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn landing_requires_a_long_fall_and_uses_the_highest_accepted_sample() {
    let (shard, [x, y, z]) = fixture("movement-fall-peak");
    shard
        .assert_sql("UPDATE game_world_entity SET health = 1000, max_health = 1000 WHERE guid = 1");
    let falling = lyracore_shared::movement_flags::FALLING_FAR;
    let sample = |flags: u32, height: f32, time| {
        let body = serde_json::json!(flags.to_le_bytes()).to_string();
        send_move(&shard, HEARTBEAT, &body, [x, y, z + height], 1.0, time);
    };
    let land = |elapsed, time| {
        send_move(
            &shard,
            FALL_LAND,
            &landing_body(elapsed),
            [x, y, z],
            1.0,
            time,
        );
    };

    land(10_000, 1);
    sample(lyracore_shared::movement_flags::JUMPING, 40.0, 2);
    land(10_000, 3);
    sample(falling, 40.0, 4);
    land(1_228, 5);
    assert_eq!(health(&shard), 1_000);

    // A heartbeat can raise the peak without moving far enough to persist the world pose.
    sample(falling, 14.0, 6);
    sample(falling, 17.0, 7);
    // Older than the stored client time, so it cannot raise the peak.
    sample(falling, 90.0, 5);
    sample(falling, 2.0, 8);
    land(1_229, 9);
    assert_eq!(health(&shard), 1_000 - 63);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn slow_fall_hover_and_swimming_discard_the_earlier_peak() {
    use lyracore_shared::movement_flags::{FALLING_FAR, HOVER, SAFE_FALL};
    use lyracore_shared::opcodes::movement::MSG_MOVE_START_SWIM;

    let (shard, [x, y, z]) = fixture("movement-fall-reset");
    let full = health(&shard);
    let mut time = 0;
    for (opcode, flags) in [
        (HEARTBEAT, FALLING_FAR | SAFE_FALL),
        (HEARTBEAT, FALLING_FAR | HOVER),
        (MSG_MOVE_START_SWIM, FALLING_FAR),
        (STOP, 0),
    ] {
        for (op, bits, height) in [
            (HEARTBEAT, FALLING_FAR, 100.0),
            (opcode, flags, 50.0),
            (HEARTBEAT, FALLING_FAR, 2.0),
        ] {
            time += 1;
            let body = serde_json::json!(bits.to_le_bytes()).to_string();
            send_move(&shard, op, &body, [x, y, z + height], 1.0, time);
        }
        time += 1;
        send_move(
            &shard,
            FALL_LAND,
            &landing_body(8_000),
            [x, y, z],
            1.0,
            time,
        );
        assert_eq!(health(&shard), full);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fall_between_decks_uses_relative_height_only_on_the_same_ship() {
    use lyracore_shared::guid::{compose, MO_TRANSPORT};
    use lyracore_shared::movement_flags::{FALLING_FAR, ON_TRANSPORT};

    let (shard, at) = fixture("movement-fall-decks");
    shard
        .assert_sql("UPDATE game_world_entity SET health = 1000, max_health = 1000 WHERE guid = 1");
    shard.insert_row(
        "game_transport_passenger",
        &[("character_guid", &1u64), ("transport_entry", &42u32)],
    );
    let deck = |entry, height: f32, falling, time| {
        let flags = ON_TRANSPORT | if falling { FALLING_FAR } else { 0 };
        let mut body = flags.to_le_bytes().to_vec();
        body.resize(24, 0);
        body.extend(compose(MO_TRANSPORT, entry).to_le_bytes());
        for v in [0.0, 0.0, height, 0.0] {
            body.extend(v.to_le_bytes());
        }
        body.extend(1229u32.to_le_bytes());
        let opcode = if falling { HEARTBEAT } else { FALL_LAND };
        send_move(
            &shard,
            opcode,
            &serde_json::json!(body).to_string(),
            at,
            0.0,
            time,
        );
    };
    deck(42, 20.0, true, 1);
    deck(43, 3.0, false, 2);
    assert_eq!(health(&shard), 1000);
    deck(42, 20.0, true, 3);
    deck(42, 3.0, false, 4);
    assert_eq!(health(&shard), 937);
    deck(42, 20.0, true, 5);
    send_move(
        &shard,
        FALL_LAND,
        &landing_body(1229),
        [at[0], at[1], -20.0],
        0.0,
        6,
    );
    assert_eq!(health(&shard), 937);
}
