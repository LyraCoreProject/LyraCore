//! What a viewer scan holds in Module memory follows each write. Fixture builds compare every scan
//! with a full read, so a scan that trusts an old copy traps; see `module/src/aoi/audit.rs`.

use std::time::Duration;

use super::fan_out::character;
use super::support::Standalone;
use super::{fixture, grants, teleport};

const STEALTH: u32 = 1784;
/// A new Module Instance holds nothing between scans for this long.
const OVERLAP: Duration = Duration::from_secs(2);

fn write(shard: &Standalone, unit: &str, write: &str, hold_first: bool, fail: bool) {
    let args = ["1", unit, write, bool_arg(hold_first), bool_arg(fail)];
    let output = shard.call("debug_write_between_scans", &args);
    let said = String::from_utf8_lossy(&output.stderr);
    if fail {
        assert!(said.contains("failed as asked"), "{write}: {said}");
    } else {
        assert!(output.status.success(), "{write}: {said}");
    }
}

fn bool_arg(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// Takes a wolf that stays where it is, 40 yards from the viewer.
fn quiet_wolf(name: &str) -> (Standalone, String) {
    let (shard, wolf) = fixture(name);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    teleport(&shard, "-41");
    std::thread::sleep(OVERLAP);
    teleport(&shard, "-40");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    (shard, wolf)
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_scan_sees_the_writes_of_its_own_call_and_forgets_those_of_a_failed_one() {
    let (shard, wolf) = quiet_wolf("aoi-held-calls");
    for kind in ["move", "delete"] {
        for hold_first in [true, false] {
            if !hold_first {
                // The scan of the failing call then reads every cell again.
                shard.assert_call("debug_forget_sight", &[]);
            }
            write(&shard, &wolf, kind, hold_first, true);
            teleport(&shard, "-41");
            assert_eq!(grants(&shard, &wolf, 0).len(), 1, "{kind} was rolled back");
            teleport(&shard, "-40");
        }
    }
    write(&shard, &wolf, "move", true, false);
    teleport(&shard, "-41");
    assert!(grants(&shard, &wolf, 0).is_empty());
    teleport(&shard, "30");
    write(&shard, &wolf, "delete", true, false);
    teleport(&shard, "31");
    assert!(grants(&shard, &wolf, 0).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_new_leg_and_a_new_veil_reach_the_next_scan() {
    let (shard, wolf) = quiet_wolf("aoi-held-leg-veil");
    let sneak = character(&shard, "Sneak", 1, 1, 0).to_string();
    shard.assert_call("debug_spawn_player_entity", &[&sneak]);
    shard.assert_call("debug_teleport", &[&sneak, "0", "0", "200", "0", "0"]);
    shard.assert_call("debug_force_cast", &[&sneak, &STEALTH.to_string()]);
    for fail in [true, false] {
        write(&shard, &wolf, "veil", true, fail);
        teleport(&shard, "-41");
        assert_eq!(grants(&shard, &wolf, 0).len(), usize::from(fail));
        teleport(&shard, "-40");
    }
    write(&shard, &wolf, "unveil", true, false);
    teleport(&shard, "-41");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    teleport(&shard, "-40");

    shard.assert_call("debug_encounter_move", &[&wolf, "-20", "0", "0", "false"]);
    write(&shard, &wolf, "leg", true, true);
    teleport(&shard, "-41");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    write(&shard, &wolf, "leg", true, false);
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_character_enters_and_leaves_stealth_between_the_moves_of_another() {
    let (shard, _) = quiet_wolf("aoi-held-stealth");
    let sneak = character(&shard, "Sneak", 1, 1, 0).to_string();
    shard.assert_call("debug_spawn_player_entity", &[&sneak]);
    // A wolf that attacks would end Stealth.
    shard.assert_call("debug_clear_creatures", &["0"]);
    let seen_after_a_move = |x: &str| {
        teleport(&shard, x);
        grants(&shard, &sneak, 0).len() == 1
    };
    let stealth = STEALTH.to_string();

    for _ in 0..2 {
        shard.assert_sql("DELETE FROM game_global_cooldown");
        // An edit by SQL drops the held cells, and this move fills them again.
        assert!(seen_after_a_move("-41"));
        shard.assert_call("debug_force_cast", &[&sneak, &stealth]);
        assert!(!seen_after_a_move("-40"));
        write(&shard, &sneak, "unveil", true, true);
        assert!(!seen_after_a_move("-41"), "Stealth ended in a failed call");
        shard.assert_call("debug_shed_spell_auras", &[&sneak, &stealth]);
        assert!(seen_after_a_move("-40"));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn an_edit_by_sql_drops_what_is_held() {
    let (shard, wolf) = quiet_wolf("aoi-held-sql");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = 0, x = 200 WHERE guid = {wolf}"
    ));
    teleport(&shard, "-41");
    assert!(grants(&shard, &wolf, 0).is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 0 WHERE guid = {wolf}"
    ));
    teleport(&shard, "-40");
    assert_eq!(grants(&shard, &wolf, 0).len(), 1);
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE guid = {wolf}"
    ));
    teleport(&shard, "-41");
    assert!(grants(&shard, &wolf, 0).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_shard_start_drops_what_is_held() {
    let (shard, wolf) = quiet_wolf("aoi-held-start");
    shard.start_shard_again();
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_register_aoi_viewer", &["1"]);
    teleport(&shard, "-40");
    assert!(grants(&shard, &wolf, 0).is_empty());
}
