mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, CAST_FLAG_CHANNELED, T_SELF};
use support::{actor, number, Standalone};

const CHARACTER: u64 = 1;

fn spawned(test_name: &str) -> Standalone {
    let mut standalone = Standalone::start(test_name);
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    standalone
}

fn unit_bytes_1(standalone: &Standalone) -> u32 {
    let rows = standalone.query_rows(&format!(
        "SELECT unit_bytes_1 FROM game_world_entity WHERE guid = {CHARACTER}"
    ));
    number(&rows[0], "unit_bytes_1")
}

fn set_stand_state(standalone: &Standalone, state: &str) {
    standalone.assert_call("gw_set_stand_state", &[&actor(CHARACTER), state]);
}

fn refused(standalone: &Standalone, state: &str, tag: &str) {
    let result = standalone.call("gw_set_stand_state", &[&actor(CHARACTER), state]);
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        !result.status.success() && output.contains(tag),
        "gw_set_stand_state({state}) should refuse with {tag}: {output}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_player_sits_and_stands_but_cannot_pick_a_server_state() {
    let standalone = spawned("stand-state");
    let upper_bytes = unit_bytes_1(&standalone) & !0xFF;

    set_stand_state(&standalone, "1");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes | 1, "sitting");
    set_stand_state(&standalone, "8");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes | 8, "kneeling");

    refused(&standalone, "2", "invalid stand state");
    refused(&standalone, "7", "invalid stand state");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes | 8);

    set_stand_state(&standalone, "0");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes, "standing");

    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, dead = true WHERE guid = {CHARACTER}"
    ));
    set_stand_state(&standalone, "1");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes | 1, "a ghost sits");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chair_seats_the_player_within_three_yards_of_the_nearest_slot() {
    let shard = spawned("chair-use");
    let upper = unit_bytes_1(&shard) & !0xff;
    refused(&shard, "6", "invalid stand state");
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "990007", "7", "0", "5", "0", "100", "100", "100", "2", "0", "0", "0",
        ],
    );
    shard.assert_sql("UPDATE game_gameobject_template SET size = 2 WHERE entry = 990007");
    shard.assert_sql("UPDATE game_world_entity SET map_id = 0, x = 100, y = 104, z = 104, orientation = 1 WHERE guid = 1");
    let args = ["1", "990007"];
    support::refused(
        &shard,
        "debug_use_gameobject_entry",
        &args,
        "chair out of range",
    );
    assert_eq!(unit_bytes_1(&shard), upper);

    // Exactly three yards above the end seat, five yards from the bench center.
    shard.assert_sql("UPDATE game_world_entity SET z = 103 WHERE guid = 1");
    shard.assert_call("debug_use_gameobject_entry", &args);
    let rows =
        shard.query_rows("SELECT x, y, z, orientation FROM game_world_entity WHERE guid = 1");
    let pose = ["x", "y", "z", "orientation"].map(|field| number::<f32>(&rows[0], field));
    assert_eq!(pose, [100.0, 104.0, 100.0, 0.0]);
    assert_eq!(unit_bytes_1(&shard), upper | 6);
    set_stand_state(&shard, "0");
    assert_eq!(unit_bytes_1(&shard), upper);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_stands_a_seated_player() {
    let standalone = spawned("stand-on-damage");
    let upper_bytes = unit_bytes_1(&standalone) & !0xFF;
    set_stand_state(&standalone, "3");
    assert_eq!(unit_bytes_1(&standalone), upper_bytes | 3, "sleeping");

    standalone.assert_call("debug_apply_damage", &[&CHARACTER.to_string(), "10", "0"]);
    assert_eq!(
        unit_bytes_1(&standalone),
        upper_bytes,
        "the hit stands the sleeper"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_allowed_request_interrupts_animation_but_only_standing_ends_a_seated_aura() {
    const ANIMATION: u32 = 5_143_701;
    const SEATED: u32 = 5_143_702;
    const CHANNEL: u32 = 5_143_703;
    let shard = spawned("stand-interrupt");
    set_stand_state(&shard, "1");
    let blockers = [5_143_704u32, 5_143_705];
    for spell in blockers {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Animation blocker {spell}")),
                ("attributes", &0x0800_0000u32), // SPELL_ATTR_ALLOW_WHILE_SITTING
                ("duration_ms", &60_000),
                ("attributes_ex", &0x0004_0000u32),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
            ],
        );
        shard.assert_call(
            "debug_force_cast",
            &[&CHARACTER.to_string(), &spell.to_string()],
        );
    }
    for (spell, aura_interrupt, channel_interrupt_flags, cast_flags) in [
        (ANIMATION, 0x1000u16, 0u32, 0),
        (SEATED, 0x2000, 0, 0),
        (CHANNEL, 0, 0x20, CAST_FLAG_CHANNELED),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Stand state fixture {spell}")),
                ("attributes", &0x0800_0000u32), // SPELL_ATTR_ALLOW_WHILE_SITTING
                ("cost", &0),
                ("duration_ms", &60_000),
                ("cast_flags", &cast_flags),
                ("is_negative", &false),
                ("gcd_ms", &0),
                ("range_yd", &30),
                ("aura_interrupt", &aura_interrupt),
                ("channel_interrupt_flags", &channel_interrupt_flags),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("effect_index", &0),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
                ("period_ms", &1_000),
            ],
        );
        shard.assert_call(
            "debug_force_cast",
            &[&CHARACTER.to_string(), &spell.to_string()],
        );
    }
    let held = || {
        let mut ids: Vec<u32> = shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = {CHARACTER}"
            ))
            .iter()
            .map(|row| number(row, "spell_id"))
            .filter(|id| [ANIMATION, SEATED, CHANNEL].contains(id))
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(held(), [ANIMATION, SEATED, CHANNEL]);
    let shed = |spell: u32| {
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&CHARACTER.to_string(), &spell.to_string()],
        );
    };
    shed(blockers[0]);
    set_stand_state(&shard, "0");
    assert_eq!(unit_bytes_1(&shard) & 0xff, 1);
    assert_eq!(held(), [ANIMATION, SEATED, CHANNEL]);

    shed(blockers[1]);
    set_stand_state(&shard, "1");
    assert_eq!(held(), [SEATED], "repeating sit interrupts animation");
    set_stand_state(&shard, "8");
    assert_eq!(held(), [SEATED], "kneeling is not standing");
    set_stand_state(&shard, "0");
    assert!(held().is_empty());

    assert_eq!(unit_bytes_1(&shard) & 0xff, 0);
    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &SEATED.to_string()],
    );
    assert_eq!(unit_bytes_1(&shard) & 0xff, 1);
    assert_eq!(held(), [SEATED]);
    shard.assert_call("debug_apply_damage", &[&CHARACTER.to_string(), "10", "0"]);
    assert_eq!(unit_bytes_1(&shard) & 0xff, 0);
    assert!(
        held().is_empty(),
        "damage stands the Character and ends the seated Aura"
    );
}
