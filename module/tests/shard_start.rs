//! A Shard Start builds the living world from the rows that last
//! (`docs/adr/0013-volatile-tables.md` §3).
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_creature_spawn_guid;
use lyracore_shared::constants::creature_spawn_flags;
use lyracore_shared::eventai::encode_definition;
use support::{load_spawns, world_spawn, Row, Standalone};

const CLOCK: i64 = 1_800_000_000_000_000;
const RESPAWN_SECS: u32 = 60;
const PLAYED_SECS: u32 = 10;
// The clock afterwards fires all the schedules that it skipped at once, and only so many.
const DOWNTIME_SECS: u32 = 10;
const TICKS_PER_SECOND: u32 = 20;

fn unit(shard: &Standalone, guid: u64) -> Option<Row> {
    shard
        .query_rows(&format!(
            "SELECT health, max_health FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
}

fn respawn_at(shard: &Standalone, guid: u64) -> String {
    shard.query_rows(&format!(
        "SELECT respawn_at FROM game_creature_spawn WHERE guid = {guid}"
    ))[0]["respawn_at"]
        .clone()
}

fn set_clock(shard: &Standalone, seconds: u32) {
    let now = CLOCK + i64::from(seconds) * 1_000_000;
    shard.assert_sql(&format!(
        "UPDATE game_conformance_clock SET now_micros = {now} WHERE id = 0"
    ));
}

fn advance(shard: &Standalone, seconds: u32) {
    let ticks = seconds * TICKS_PER_SECOND;
    shard.assert_call("debug_advance_roll_batch", &[&ticks.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_puts_the_living_back_and_leaves_the_dead_their_respawn_time() {
    let mut shard = Standalone::start("shard-start-creatures");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &[&CLOCK.to_string()]);
    let guids = [3_000_017, 3_000_018, 3_000_019]
        .map(|low| packed_creature_spawn_guid(TEST_WOLF_ENTRY, low));
    let [living, dead, disabled] = guids;
    let mut spawns = guids.map(|guid| {
        world_spawn(
            guid,
            TEST_WOLF_ENTRY,
            0,
            [1_000.0, 1_000.0, 0.0],
            0,
            RESPAWN_SECS,
        )
    });
    spawns[2].spawn_flags = creature_spawn_flags::DISABLED;
    load_spawns(&shard, "insert", &spawns);
    advance(&shard, PLAYED_SECS);
    assert!(unit(&shard, disabled).is_none());
    shard.assert_call("debug_kill_creature", &["1", &dead.to_string()]);
    let due = respawn_at(&shard, dead);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1 WHERE guid = {living}"
    ));
    set_clock(&shard, PLAYED_SECS + DOWNTIME_SECS);

    // The second start finds the result of the first.
    for _ in 0..2 {
        shard.start_shard_again();
        let back = unit(&shard, living).expect("the living creature is back");
        assert_eq!(back["health"], back["max_health"]);
        assert!(unit(&shard, dead).is_none(), "the corpse is gone");
        assert_eq!(respawn_at(&shard, dead), due);
        assert!(unit(&shard, disabled).is_none());
    }

    advance(&shard, RESPAWN_SECS);
    assert!(unit(&shard, dead).is_some(), "its time has come");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_gives_each_creature_the_script_state_of_its_first_life() {
    let mut shard = Standalone::start("shard-start-eventai");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &[&CLOCK.to_string()]);
    let guids = [3_000_017, 3_000_018, 3_000_019]
        .map(|low| packed_creature_spawn_guid(TEST_WOLF_ENTRY, low));
    // Placed first, so a leak of its own rule would reach the other two.
    let [with_spawn_rule, second, third] = guids;
    let rules = [
        encode_definition(
            &format!("entry:{TEST_WOLF_ENTRY}"),
            "900001,aggro,100,4294967295,once,all,ordinary,phase:7",
        ),
        encode_definition(
            &format!("guid:{with_spawn_rule}"),
            "900002,spawn,100,4294967295,once,all,ordinary,phase:3",
        ),
    ]
    .join("\n");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&serde_json::to_string(&rules).unwrap()],
    );
    let spawns = guids.map(|guid| {
        world_spawn(
            guid,
            TEST_WOLF_ENTRY,
            0,
            [1_000.0, 1_000.0, 0.0],
            0,
            RESPAWN_SECS,
        )
    });
    load_spawns(&shard, "insert", &spawns);
    advance(&shard, PLAYED_SECS);

    let states = || {
        guids.map(|guid| {
            shard.query_rows(&format!(
                "SELECT phase, definition_revision, react_state, active_object \
                 FROM game_creature_ai_state WHERE creature_guid = {guid}"
            ))
        })
    };
    let first_life = states();
    let phase = |guid| {
        let at = guids.iter().position(|&placed| placed == guid).unwrap();
        first_life[at][0]["phase"].clone()
    };
    assert_eq!([with_spawn_rule, second, third].map(phase), ["3", "0", "0"]);
    set_clock(&shard, PLAYED_SECS + DOWNTIME_SECS);
    shard.start_shard_again();
    assert_eq!(states(), first_life);
}
