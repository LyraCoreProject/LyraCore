//! A Shard Start builds the living world from the rows that last
//! (`docs/adr/0013-volatile-tables.md` §3).
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_creature_spawn_guid;
use lyracore_shared::constants::creature_spawn_flags;
use support::{load_spawns, world_spawn, Row, Standalone};

const CLOCK: i64 = 1_800_000_000_000_000;
const RESPAWN_SECS: u32 = 3_600;
const DOWNTIME: i64 = 600_000_000;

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

fn set_clock(shard: &Standalone, now: i64) {
    shard.assert_sql(&format!(
        "UPDATE game_conformance_clock SET now_micros = {now} WHERE id = 0"
    ));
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
    shard.assert_call("debug_advance_roll_batch", &["200"]);
    assert!(unit(&shard, disabled).is_none());
    shard.assert_call("debug_kill_creature", &["1", &dead.to_string()]);
    let due = respawn_at(&shard, dead);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1 WHERE guid = {living}"
    ));
    set_clock(&shard, CLOCK + DOWNTIME);

    // The second start finds the result of the first.
    for _ in 0..2 {
        shard.start_shard_again();
        let back = unit(&shard, living).expect("the living creature is back");
        assert_eq!(back["health"], back["max_health"]);
        assert!(unit(&shard, dead).is_none(), "the corpse is gone");
        assert_eq!(respawn_at(&shard, dead), due);
        assert!(unit(&shard, disabled).is_none());
    }

    set_clock(
        &shard,
        CLOCK + DOWNTIME + i64::from(RESPAWN_SECS) * 1_000_000,
    );
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(unit(&shard, dead).is_some(), "its time has come");
}
