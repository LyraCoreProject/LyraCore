//! When a creature that a script removes comes back.
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use spacetimedb::Timestamp;
use support::{number, poll_until, Row, Standalone, POLL_TIMEOUT};

const SIMONE: u32 = 14_527;
const DEMON: u32 = 14_533;
const PRECIOUS: u32 = 14_528;
const DEVOURER: u32 = 14_538;
const CLEANER: u32 = 14_503;
const MINUTE: i64 = 60_000_000;
/// Longer than any respawn delay: `timer_never` lies 136 years ahead.
const NEVER: i64 = 50 * 365 * 24 * 60 * MINUTE;

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard
}

fn micros(row: &Row, column: &str) -> i64 {
    Timestamp::parse_from_rfc3339(&row[column])
        .unwrap_or_else(|error| panic!("invalid {column} {:?}: {error}", row[column]))
        .to_micros_since_unix_epoch()
}

fn living(shard: &Standalone, entry: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT guid, world_entry_micros FROM game_world_entity WHERE entry = {entry}"
    ))
}

fn respawn_at(shard: &Standalone, guid: u64) -> i64 {
    let rows = shard.query_rows(&format!(
        "SELECT respawn_at FROM game_creature_spawn WHERE guid = {guid}"
    ));
    micros(&rows[0], "respawn_at")
}

fn spawn(shard: &Standalone, entry: u32) -> u64 {
    let known: Vec<u64> = living(shard, entry)
        .iter()
        .map(|row| number(row, "guid"))
        .collect();
    shard.assert_call("debug_spawn_at_feet", &["1", &entry.to_string(), "3"]);
    living(shard, entry)
        .iter()
        .map(|row| number(row, "guid"))
        .find(|guid| !known.contains(guid))
        .expect("the creature must be in the world")
}

fn stage_simone(name: &str) -> Standalone {
    let shard = stage(name);
    for entry in [SIMONE, DEMON, PRECIOUS, DEVOURER, CLEANER] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Simone fixture"),
                ("display_id", &1),
                ("level", &1),
                ("health", &1_000),
                ("faction_template", &35),
                ("creature_type", &3),
                ("scale", &1.0),
                ("base_attack_time_ms", &2_000),
            ],
        );
    }
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard
}

/// Reveals a new Simone. Returns her guid and the row of the demon that takes her place.
fn reveal(shard: &Standalone) -> (u64, Row) {
    let simone = spawn(shard, SIMONE);
    shard.insert_row(
        "game_simone_reveal",
        &[
            ("actor", &simone),
            ("player", &1),
            ("started_ms", &1),
            ("shouted", &true),
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &["10"]);
    assert!(living(shard, SIMONE).is_empty(), "Simone was not revealed");
    let mut demons = living(shard, DEMON);
    assert_eq!(demons.len(), 1, "{demons:?}");
    (simone, demons.remove(0))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn simone_returns_after_the_delay_of_how_her_challenge_ended() {
    let shard = stage_simone("simone-returns");

    let (simone, demon) = reveal(&shard);
    let revealed: i64 = number(&demon, "world_entry_micros");
    assert_eq!(respawn_at(&shard, simone) - revealed, 35 * MINUTE);

    shard.assert_call("debug_kill_creature", &["1", &demon["guid"]]);
    let corpse = shard.query_rows(&format!(
        "SELECT died_at FROM game_creature_corpse_timer WHERE creature_guid = {}",
        demon["guid"]
    ));
    let died = micros(&corpse[0], "died_at");
    assert_eq!(respawn_at(&shard, simone) - died, 3 * 60 * MINUTE);
    shard.assert_call("debug_force_despawn", &[&demon["guid"]]);
    assert!(poll_until(POLL_TIMEOUT, || {
        shard.assert_call("debug_advance_roll_batch", &["1"]);
        living(&shard, DEMON).is_empty()
    }));

    // Character 1 is no Hunter.
    let (simone, demon) = reveal(&shard);
    shard.assert_call("debug_engage", &[&demon["guid"], "1"]);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert!(living(&shard, DEMON).is_empty(), "the demon stayed");
    let cleaner = living(&shard, CLEANER);
    assert_eq!(cleaner.len(), 1, "{cleaner:?}");
    let dismissed: i64 = number(&cleaner[0], "world_entry_micros");
    assert_eq!(respawn_at(&shard, simone) - dismissed, 15 * MINUTE);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn precious_leaves_when_she_evades_after_simone_died() {
    let shard = stage_simone("simone-precious");
    spawn(&shard, PRECIOUS);
    let (_, demon) = reveal(&shard);
    let devourer = living(&shard, DEVOURER);
    assert_eq!(devourer.len(), 1, "{devourer:?}");

    shard.assert_call("debug_kill_creature", &["1", &demon["guid"]]);
    shard.assert_call("debug_engage", &[&devourer[0]["guid"], "1"]);
    shard.assert_call("debug_add_threat", &[&devourer[0]["guid"], "1", "100"]);
    shard.assert_call("debug_force_despawn", &[&demon["guid"]]);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert!(living(&shard, DEMON).is_empty(), "the corpse stayed");
    assert_eq!(living(&shard, DEVOURER).len(), 1, "Precious left the fight");

    // Nobody is near her any more, so she evades.
    let at = &shard.query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")[0];
    let far = number::<f32>(at, "x") + 1_000.0;
    shard.assert_call(
        "debug_teleport",
        &[
            "1",
            &at["map_id"],
            &far.to_string(),
            &at["y"],
            &at["z"],
            "0",
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(living(&shard, DEVOURER).is_empty(), "Precious stayed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_script_that_kills_a_living_creature_records_when_it_returns() {
    let shard = stage("script-removals");
    let step = |instruction: &str, guid: u64| {
        shard.assert_call(
            "debug_run_script_step",
            &[
                r#""source>source""#,
                &format!("{instruction:?}"),
                &guid.to_string(),
                "0",
            ],
        );
    };
    let present = |guid: u64| {
        !shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()
    };
    let wolf = || {
        let guid = spawn(&shard, TEST_WOLF_ENTRY);
        shard.assert_sql(&format!(
            "UPDATE game_creature_spawn SET respawn_secs = 600, respawn_max_secs = 600 \
             WHERE guid = {guid}"
        ));
        guid
    };
    let now = || Timestamp::now().to_micros_since_unix_epoch();

    // SCRIPT_COMMAND_DESPAWN_CREATURE kills the creature, with the delay of its spawn or its own.
    for (instruction, delay) in [
        ("despawn-source:3000", 10 * MINUTE),
        ("despawn-source:3000:120", 2 * MINUTE),
    ] {
        let guid = wolf();
        step(instruction, guid);
        assert!(present(guid), "{instruction} waits three seconds");
        assert!(respawn_at(&shard, guid) - now() > NEVER, "{instruction}");
        assert!(poll_until(POLL_TIMEOUT, || !present(guid)));
        let left = respawn_at(&shard, guid) - now();
        assert!(
            (delay - MINUTE..=delay).contains(&left),
            "{instruction}: {left}"
        );
    }

    // SCRIPT_COMMAND_REMOVE_OBJECT does not.
    let guid = wolf();
    step("remove-object", guid);
    assert!(poll_until(POLL_TIMEOUT, || !present(guid)));
    assert!(respawn_at(&shard, guid) - now() > NEVER);
}
