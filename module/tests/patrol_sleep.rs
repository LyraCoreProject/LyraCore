mod support;

use lyracore_module::{CreatureSpawn, CreatureWaypoint};
use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::creature_spawn_flags;
use lyracore_shared::eventai::ScriptTable;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{A_CONTROL, M_STUN};
use support::{
    distance, drawn_at_virtual_now, enter_viewer_beside, load_spawns, number, world_spawn, Row,
    Standalone,
};

const CHARACTER: u64 = 1;
const LEADER: u64 = guid::creature(TEST_WOLF_ENTRY, 900_021);
const FOLLOWER: u64 = guid::creature(TEST_WOLF_ENTRY, 900_022);
/// Walks the same route 500 yards away and never sleeps.
const TWIN: u64 = guid::creature(TEST_WOLF_ENTRY, 900_023);
const MARKER: u64 = guid::creature(TEST_WOLF_ENTRY, 900_024);
/// Another entry of the follower's spawn.
const COPY: u64 = guid::creature(TEST_WOLF_ENTRY, 900_025);
const FIRST_POINT: u64 = 5_153_001;
const LAST_POINT: u64 = 5_153_002;
const HOUR_MS: u32 = 3_600_000;
const START_X: f32 = 2000.0;
const FIRST_X: f32 = 2010.0;
const LAST_X: f32 = 2110.0;
/// More than the walk from the first point to the last.
const WALK_SECS: u32 = 60;
// The cells of a sleeping leader and follower.
const SLEEPING: i64 = i64::MIN + 1;

fn world(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_register_aoi_viewer", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    stand(&shard, 0.0);
    shard
}

/// Takes the Character to `x`, 20 yards beside the route.
fn stand(shard: &Standalone, x: f32) {
    let guid = CHARACTER.to_string();
    shard.assert_call(
        "debug_teleport",
        &[&guid, "0", &x.to_string(), "20", "0", "0"],
    );
}

/// `script_id` starts at the last point.
fn route(leader: u64, first: u64, [y, last_x]: [f32; 2], script_id: u32) -> Vec<CreatureWaypoint> {
    [
        (first, FIRST_X, 0, 0),
        (first + 1, last_x, HOUR_MS, script_id),
    ]
    .map(|(id, x, wait_ms, script_id)| CreatureWaypoint {
        id,
        creature_guid: leader,
        x,
        y,
        z: 0.0,
        wait_ms,
        orientation: 100.0,
        wander_yd: 0.0,
        script_id,
        source_point: 0,
    })
    .into()
}

fn load_routes(shard: &Standalone, mode: &str, routes: &[CreatureWaypoint]) {
    let rows = spacetimedb::sats::bsatn::to_vec(routes).unwrap();
    shard.assert_load_rows("creatures", "game_creature_waypoint", mode, &rows);
}

fn patrol(guid: u64, y: f32) -> CreatureSpawn {
    let mut spawn = world_spawn(guid, TEST_WOLF_ENTRY, 0, [START_X, y, 0.0], 2, 5);
    spawn.spawn_flags = creature_spawn_flags::ACTIVE;
    spawn
}

/// A leader and its follower on a route whose last point holds them for an hour.
fn spawn_group(shard: &Standalone, script_id: u32, others: &[CreatureSpawn]) {
    let points = route(LEADER, FIRST_POINT, [0.0, LAST_X], script_id);
    load_routes(shard, "insert", &points);
    for (source, distance) in [(LEADER, 0.0f32), (FOLLOWER, 5.0)] {
        shard.insert_row(
            "game_creature_formation",
            &[
                ("source_guid", &source),
                ("leader_guid", &LEADER),
                ("distance", &distance),
                ("angle", &std::f32::consts::PI),
                ("options", &1u32),
            ],
        );
    }
    let follower = world_spawn(
        FOLLOWER,
        TEST_WOLF_ENTRY,
        0,
        [START_X - 5.0, 0.0, 0.0],
        0,
        5,
    );
    let mut spawns = vec![patrol(LEADER, 0.0), follower];
    spawns.extend_from_slice(others);
    load_spawns(shard, "insert", &spawns);
}

fn unit(shard: &Standalone, guid: u64) -> Option<Row> {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
}

fn sleeps(shard: &Standalone, guid: u64) -> bool {
    unit(shard, guid).is_some_and(|row| number::<i64>(&row, "cell") <= SLEEPING)
}

fn group_sleeps(shard: &Standalone) -> [bool; 2] {
    [LEADER, FOLLOWER].map(|guid| sleeps(shard, guid))
}

fn advance(shard: &Standalone, seconds: u32) {
    shard.assert_call("debug_advance_roll_batch", &[&(seconds * 20).to_string()]);
}

fn advance_until(shard: &Standalone, what: &str, done: impl Fn() -> bool) {
    for _ in 0..90 {
        if done() {
            return;
        }
        advance(shard, 1);
    }
    panic!("{what}");
}

fn fall_asleep(shard: &Standalone) {
    advance_until(shard, "the whole group must fall asleep", || {
        group_sleeps(shard) == [true, true]
    });
}

fn drawn(shard: &Standalone, guid: u64) -> (f32, f32, f32) {
    drawn_at_virtual_now(shard, &guid.to_string())
}

fn reached_waypoint(shard: &Standalone, guid: u64) -> Option<u64> {
    shard
        .query_rows(&format!(
            "SELECT reached_waypoint FROM game_creature_patrol WHERE creature_guid = {guid}"
        ))
        .pop()
        .map(|row| number(&row, "reached_waypoint"))
}

fn returns_home(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT creature_guid FROM game_creature_ai_returning_home WHERE creature_guid = {guid}"
        ))
        .is_empty()
}

fn assert_waits_at_last_point(shard: &Standalone) {
    assert_eq!(group_sleeps(shard), [false, false]);
    let leader = drawn(shard, LEADER);
    let off = distance(leader, (LAST_X, 0.0, 0.0));
    assert!(
        off < 0.1,
        "the leader waits at its last point, not {leader:?}"
    );
    let follower = drawn(shard, FOLLOWER);
    assert!(
        distance(leader, follower) < 6.0,
        "the follower stands behind its leader at {leader:?}, not {follower:?}"
    );
    assert_eq!(reached_waypoint(shard, LEADER), Some(LAST_POINT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flying_patrol_wakes_on_its_climb_and_flies_on_in_formation() {
    use lyracore_shared::{constants::creature_traits, terrain::cell_index};

    let shard = world("patrol-sleep-flight");
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {} WHERE entry = {TEST_WOLF_ENTRY}",
        creature_traits::CAN_FLY
    ));
    let cell = |x| cell_index(x).unwrap();
    let ground: Vec<_> = (cell(LAST_X)..=cell(START_X))
        .map(|x| support::flat_terrain_cell(x, cell(0.0), 0.0, 0))
        .collect();
    support::put_terrain_cells(&shard, 0, &ground);
    spawn_group(&shard, 0, &[]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_waypoint SET z = 10 WHERE id = {LAST_POINT}"
    ));
    fall_asleep(&shard);
    advance(&shard, 4);
    stand(&shard, 2060.0);
    assert_eq!(group_sleeps(&shard), [false, false]);
    let (x, _, z) = drawn(&shard, LEADER);
    assert!(x > FIRST_X && x < LAST_X - 40.0, "woke at {x}");
    assert!((z - (x - FIRST_X) / 10.0).abs() < 0.01, "woke at {x}, {z}");
    let follower = drawn(&shard, FOLLOWER);
    assert!(distance(follower, (x - 5.0, 0.0, z)) < 0.1, "{follower:?}");

    advance(&shard, 2);
    for guid in [LEADER, FOLLOWER] {
        let legs = shard.query_rows(&format!(
            "SELECT flying, sz, dz FROM game_creature_spline WHERE guid = {guid}"
        ));
        assert_eq!(legs[0]["flying"], "true");
        assert!((number::<f32>(&legs[0], "sz") - z).abs() < 0.01);
        assert_eq!(number::<f32>(&legs[0], "dz"), 10.0);
    }
}

fn sleeping_group(name: &str) -> Standalone {
    let shard = world(name);
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_follower_wakes_when_an_import_removes_its_formation() {
    let shard = sleeping_group("patrol-sleep-formation");
    shard.assert_load_rows(
        "creatures",
        "game_creature_formation",
        "clear",
        &0u32.to_le_bytes(),
    );
    stand(&shard, 2060.0);
    advance(&shard, 2);
    assert_eq!(group_sleeps(&shard), [false, false]);
    assert!(unit(&shard, FOLLOWER).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_follower_wakes_when_an_edit_deletes_its_slot_without_an_import() {
    let shard = sleeping_group("patrol-sleep-slot");
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_formation WHERE source_guid = {FOLLOWER}"
    ));
    stand(&shard, 2060.0);
    advance(&shard, 2);
    assert_eq!(group_sleeps(&shard), [false, false]);
    assert!(unit(&shard, FOLLOWER).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_follower_wakes_when_a_script_tells_it_to_leave() {
    let shard = sleeping_group("patrol-sleep-leave");
    shard.assert_call(
        "debug_run_script_step",
        &[
            "\"selected>source\"",
            "\"leave-group\"",
            &CHARACTER.to_string(),
            &FOLLOWER.to_string(),
        ],
    );
    assert_eq!(group_sleeps(&shard), [false, false]);
    assert!(distance(drawn(&shard, FOLLOWER), (LAST_X - 5.0, 0.0, 0.0)) < 0.1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sleeping_patrol_wakes_where_an_awake_one_walks() {
    let shard = world("patrol-sleep-walk");
    load_routes(
        &shard,
        "insert",
        &route(TWIN, FIRST_POINT + 10, [500.0, LAST_X], 0),
    );
    let mut twin = patrol(TWIN, 500.0);
    twin.visibility_mod = 100.0;
    spawn_group(&shard, 0, &[twin]);
    fall_asleep(&shard);
    let asleep_at = unit(&shard, LEADER).unwrap();
    advance(&shard, 10);
    assert_eq!(group_sleeps(&shard), [true, true]);
    assert!(!sleeps(&shard, TWIN));
    assert_eq!(
        unit(&shard, LEADER).unwrap()["x"],
        asleep_at["x"],
        "nothing writes a sleeping patrol"
    );

    stand(&shard, 2060.0);
    assert_eq!(group_sleeps(&shard), [false, false]);
    for _ in 0..2 {
        let (leader, twin) = (drawn(&shard, LEADER), drawn(&shard, TWIN));
        assert!(
            leader.0 > FIRST_X && twin.0 < LAST_X,
            "both walk between the points: {leader:?} {twin:?}"
        );
        assert!(
            (leader.0 - twin.0).abs() < 1.5 && leader.1.abs() < 0.5,
            "the patrol goes on at {leader:?}, as its twin at {twin:?}"
        );
        let follower = drawn(&shard, FOLLOWER);
        assert!(
            distance(leader, follower) < 8.0,
            "the follower walks behind {leader:?}, not at {follower:?}"
        );
        advance(&shard, 3);
    }

    advance_until(&shard, "the patrol reaches its last point", || {
        reached_waypoint(&shard, LEADER) == Some(LAST_POINT)
    });
    stand(&shard, 0.0);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    stand(&shard, 2060.0);
    assert_waits_at_last_point(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_enters_beside_a_sleeping_patrol_sees_it_at_once() {
    let shard = world("patrol-sleep-enter");
    let marker = world_spawn(MARKER, TEST_WOLF_ENTRY, 0, [LAST_X, 30.0, 0.0], 0, 5);
    spawn_group(&shard, 0, &[marker]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    assert_eq!(group_sleeps(&shard), [true, true]);

    let (viewer, _connection) = enter_viewer_beside(&shard, "Sleeptest", MARKER);
    assert_waits_at_last_point(&shard);
    for guid in [LEADER, FOLLOWER] {
        assert!(
            !shard
                .query_rows(&format!(
                    "SELECT id FROM game_aoi_grant WHERE viewer_guid = {viewer} AND entity_guid = {guid}"
                ))
                .is_empty(),
            "the entry itself shows {guid}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_wakes_the_group_until_the_member_lives_again() {
    let shard = world("patrol-sleep-kill");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    shard.assert_call("debug_kill_creature", &["1", &FOLLOWER.to_string()]);
    assert_eq!(group_sleeps(&shard), [false, false]);
    let lives = || unit(&shard, FOLLOWER).is_some_and(|row| row["dead"] == "false");
    advance_until(&shard, "the follower lives again", || {
        assert!(lives() || !sleeps(&shard, LEADER));
        lives()
    });
    fall_asleep(&shard);
    shard.assert_call("debug_kill_creature", &["1", &LEADER.to_string()]);
    assert_eq!(group_sleeps(&shard), [false, false]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    stand(&shard, 2060.0);
    assert_waits_at_last_point(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_patrol_goes_home_from_a_fight_before_it_sleeps() {
    let shard = world("patrol-sleep-fight");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    stand(&shard, 2030.0);
    // Each step keeps its victim within the chase.
    for y in [30.0f32, 45.0, 60.0] {
        let at = drawn(&shard, LEADER).0.to_string();
        shard.assert_call("debug_teleport", &["1", "0", &at, &y.to_string(), "0", "0"]);
        shard.assert_call("debug_engage", &[&LEADER.to_string(), "1"]);
        advance_until(&shard, "the leader follows its victim", || {
            drawn(&shard, LEADER).1 > y - 10.0
        });
    }
    shard.assert_sql(&format!(
        "DELETE FROM game_melee_attack WHERE attacker_guid = {LEADER}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_threat WHERE creature_guid = {LEADER}"
    ));
    stand(&shard, 0.0);
    advance_until(&shard, "the leader goes home", || {
        assert!(!sleeps(&shard, LEADER), "it sleeps off its route");
        returns_home(&shard, LEADER)
    });
    fall_asleep(&shard);
    assert!(!returns_home(&shard, LEADER));
    advance(&shard, WALK_SECS);
    stand(&shard, 2060.0);
    assert_waits_at_last_point(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_patrol_ends_its_script_before_it_sleeps() {
    let shard = world("patrol-sleep-script-run");
    // The second step comes an hour after the first.
    let packed = format!(
        "{},1;0,0,0,source>source,emote:1~{HOUR_MS},0,0,source>source,emote:1",
        ScriptTable::CreatureMovement as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    spawn_group(&shard, 1, &[]);
    stand(&shard, 2060.0);
    advance_until(&shard, "the patrol reaches its last point", || {
        reached_waypoint(&shard, LEADER) == Some(LAST_POINT)
    });
    stand(&shard, 0.0);
    advance(&shard, 40);
    assert_eq!(group_sleeps(&shard), [false, false]);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_relay_run WHERE source_guid = {LEADER}"
    ));
    fall_asleep(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_patrol_that_another_module_instance_put_to_sleep_wakes() {
    let shard = world("patrol-sleep-instance");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    let asleep = [LEADER, FOLLOWER].map(|guid| (guid, unit(&shard, guid).unwrap()));
    stand(&shard, 2060.0);
    advance(&shard, 1);
    assert_eq!(group_sleeps(&shard), [false, false]);
    stand(&shard, 0.0);

    // Raw SQL puts the group to sleep again behind the back of the Module's memory.
    for (guid, row) in &asleep {
        let (cell, next, leaves) = (&row["cell"], &row["wp_target"], &row["leg_ends_ms"]);
        for sql in [
            format!("DELETE FROM game_creature_spline WHERE guid = {guid}"),
            format!(
                "UPDATE game_creature_ai_state SET active_object = false WHERE creature_guid = {guid}"
            ),
            format!(
                "UPDATE game_world_entity SET cell = {cell}, wp_target = {next}, \
                 leg_ends_ms = {leaves} WHERE guid = {guid}"
            ),
        ] {
            shard.assert_sql(&sql);
        }
    }
    assert_eq!(group_sleeps(&shard), [true, true]);
    advance(&shard, WALK_SECS);
    stand(&shard, 2060.0);
    assert_waits_at_last_point(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_and_an_import_start_a_sleeping_patrol_over() {
    let shard = world("patrol-sleep-restart");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    shard.start_shard_again();
    assert_eq!(group_sleeps(&shard), [false, false]);
    fall_asleep(&shard);

    // An import moves the last point while the group sleeps.
    let points = route(LEADER, FIRST_POINT, [0.0, FIRST_X + 40.0], 0);
    load_routes(&shard, "clear", &points);
    advance(&shard, WALK_SECS);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_register_aoi_viewer", &[&CHARACTER.to_string()]);
    stand(&shard, 2060.0);
    let leader = drawn(&shard, LEADER);
    let off = distance(leader, (FIRST_X + 40.0, 0.0, 0.0));
    assert!(
        off < 0.1,
        "the leader waits at the moved point, not {leader:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_patrol_that_is_heard_from_afar_never_sleeps() {
    let shard = world("patrol-sleep-yell");
    let table = ScriptTable::CreatureMovement as u8;
    let packed =
        format!("{table},1;0,0,0,source>source,emote:1\n{table},2;0,0,0,source>source,talk-as:1:1");
    shard.insert_row("game_creature_ai_broadcast_text", &[("id", &1u32)]);
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    let points = route(TWIN, FIRST_POINT + 10, [500.0, LAST_X], 2);
    load_routes(&shard, "insert", &points);
    spawn_group(&shard, 1, &[patrol(TWIN, 500.0)]);
    fall_asleep(&shard);
    advance(&shard, 30);
    assert!(
        !sleeps(&shard, TWIN),
        "a yell carries past those who wake it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_camera_keeps_a_patrol_awake_far_from_its_character() {
    let shard = world("patrol-sleep-camera");
    let marker = world_spawn(MARKER, TEST_WOLF_ENTRY, 0, [LAST_X, 30.0, 0.0], 0, 5);
    spawn_group(&shard, 0, &[marker]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    let cell = &unit(&shard, MARKER).unwrap()["cell"];
    let body = &unit(&shard, CHARACTER).unwrap()["cell"];
    let look = |remote: bool, cell: &str| {
        shard.assert_sql(&format!(
            "UPDATE game_aoi_viewer SET remote = {remote}, cell = {cell} WHERE guid = {CHARACTER}"
        ));
    };
    look(true, cell);
    advance(&shard, 1);
    assert_waits_at_last_point(&shard);
    advance(&shard, 30);
    assert_eq!(group_sleeps(&shard), [false, false]);
    look(false, body);
    fall_asleep(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_moves_a_sleeping_patrol_from_where_its_timetable_puts_it() {
    let shard = world("patrol-sleep-script");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    shard.assert_call(
        "debug_encounter_move",
        &[&LEADER.to_string(), "2110", "30", "0", "false"],
    );
    assert_eq!(group_sleeps(&shard), [false, false]);
    let leader = drawn(&shard, LEADER);
    let off = distance(leader, (LAST_X, 0.0, 0.0));
    assert!(
        off < 0.1,
        "the leg starts at the last point, not {leader:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_write_to_a_sleeping_unit_wakes_its_group_first() {
    let shard = world("patrol-sleep-write");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    advance(&shard, WALK_SECS);
    shard.assert_call("debug_set_health", &[&LEADER.to_string(), "1"]);
    assert_waits_at_last_point(&shard);
    assert_eq!(unit(&shard, LEADER).unwrap()["health"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_follower_that_comes_up_as_another_entry_sleeps_with_its_leader() {
    let shard = world("patrol-sleep-copy");
    let at = [START_X - 5.0, 0.0, 0.0];
    let copy = world_spawn(COPY, TEST_WOLF_ENTRY, 0, at, 0, 5);
    spawn_group(&shard, 0, &[copy]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET source_guid = {FOLLOWER} WHERE guid = {COPY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = 86400, respawn_max_secs = 86400 \
         WHERE guid = {FOLLOWER}"
    ));
    advance_until(&shard, "both members come up", || {
        [FOLLOWER, COPY].map(|guid| unit(&shard, guid).is_some()) == [true, true]
    });
    for guid in [FOLLOWER, COPY] {
        shard.assert_call("debug_force_despawn", &[&guid.to_string()]);
    }
    advance_until(&shard, "the copy must fall asleep with its leader", || {
        sleeps(&shard, LEADER) && sleeps(&shard, COPY)
    });
    advance(&shard, WALK_SECS);
    stand(&shard, 2060.0);
    let (leader, copy) = (drawn(&shard, LEADER), drawn(&shard, COPY));
    assert!(!sleeps(&shard, LEADER) && !sleeps(&shard, COPY));
    assert!(
        distance(leader, copy) < 6.0,
        "the copy stands behind its leader at {leader:?}, not {copy:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_that_comes_up_wakes_its_sleeping_leader() {
    let shard = world("patrol-sleep-member");
    spawn_group(&shard, 0, &[]);
    fall_asleep(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = 60, respawn_max_secs = 60 \
         WHERE guid = {FOLLOWER}"
    ));
    shard.assert_call("debug_force_despawn", &[&FOLLOWER.to_string()]);
    assert!(!sleeps(&shard, LEADER));
    assert!(
        shard
            .query_rows(&format!(
                "SELECT creature_guid FROM game_creature_ai_state WHERE creature_guid = {FOLLOWER}"
            ))
            .is_empty(),
        "a unit that left keeps nobody awake"
    );
    advance_until(&shard, "the leader sleeps without its follower", || {
        sleeps(&shard, LEADER)
    });
    assert!(unit(&shard, FOLLOWER).is_none());
    for _ in 0..1000 {
        if unit(&shard, FOLLOWER).is_some() {
            break;
        }
        shard.assert_call("debug_advance_roll_batch", &["2"]);
    }
    assert_eq!(group_sleeps(&shard), [false, false]);
    fall_asleep(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stun_a_script_and_a_death_stop_a_long_walk_where_it_is_drawn() {
    const STUN: u32 = 5_153_100;
    const STUN_SECS: u32 = 10;
    let [stunned, scripted, killed] = [LEADER, FOLLOWER, TWIN];
    let shard = world("patrol-long-walk");
    stand(&shard, 2060.0);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STUN),
            ("name", &"Fixture stun"),
            ("duration_ms", &(STUN_SECS * 1_000)),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STUN, 0)),
            ("spell_id", &STUN),
            ("kind", &A_CONTROL),
            ("p_0", &M_STUN),
            ("p_0_kind", &3),
        ],
    );
    // Each walks its own 100 yards, out of reach of one straight leg.
    let walkers = [
        (stunned, 0u64, 0.0),
        (scripted, 10, 45.0),
        (killed, 20, 90.0),
    ];
    let points: Vec<_> = walkers
        .iter()
        .flat_map(|&(guid, id, y)| route(guid, FIRST_POINT + id, [y, LAST_X], 0))
        .collect();
    load_routes(&shard, "insert", &points);
    load_spawns(
        &shard,
        "insert",
        &walkers.map(|(guid, _, y)| patrol(guid, y)),
    );

    let guids = [stunned, scripted, killed];
    let leg_ms = |guid: u64| {
        let query = format!("SELECT dur_ms FROM game_creature_spline WHERE guid = {guid}");
        let leg = shard.query_rows(&query).pop();
        leg.map_or(0, |leg| number::<u32>(&leg, "dur_ms"))
    };
    advance_until(&shard, "all three walk the whole way in one leg", || {
        guids.map(leg_ms).iter().all(|&ms| ms > 30_000)
    });
    advance(&shard, 10);
    let before = guids.map(|guid| drawn(&shard, guid));
    assert!(before.iter().all(|at| at.0 > FIRST_X + 20.0), "{before:?}");

    shard.assert_call(
        "debug_force_cast",
        &[&stunned.to_string(), &STUN.to_string()],
    );
    shard.assert_call(
        "debug_run_script_step",
        &[
            "\"source>source\"",
            "\"set-movement:stationary:walk\"",
            &scripted.to_string(),
            &scripted.to_string(),
        ],
    );
    shard.assert_call("debug_kill_creature", &["1", &killed.to_string()]);
    advance(&shard, 3);
    assert_eq!(guids.map(leg_ms), [0; 3], "nobody is under way");
    for (guid, before) in guids.into_iter().zip(before) {
        let at = drawn(&shard, guid);
        // It stops in its next movement firing, up to half a second and 1.25 yards later.
        assert!(
            distance(at, before) < 1.5,
            "{guid} stopped at {at:?}, and the client drew it at {before:?}"
        );
    }

    advance(&shard, STUN_SECS);
    advance_until(&shard, "the patrol goes on when the stun ends", || {
        reached_waypoint(&shard, stunned) == Some(LAST_POINT)
    });
    let at = drawn(&shard, scripted);
    assert!(
        distance(at, before[1]) < 1.5,
        "the script holds it at {at:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_import_ends_a_long_walk_to_a_point_that_it_moves() {
    let shard = world("patrol-walk-import");
    stand(&shard, 2060.0);
    let to = |last_x| route(LEADER, FIRST_POINT, [0.0, last_x], 0);
    load_routes(&shard, "insert", &to(LAST_X));
    load_spawns(&shard, "insert", &[patrol(LEADER, 0.0)]);
    advance_until(&shard, "the patrol walks to its last point", || {
        unit(&shard, LEADER).is_some() && drawn(&shard, LEADER).0 > FIRST_X + 10.0
    });

    let before = drawn(&shard, LEADER);
    load_routes(&shard, "clear", &to(FIRST_X - 50.0));
    let at = drawn(&shard, LEADER);
    assert!(
        distance(at, before) < 0.1,
        "it stops where the client drew it, at {before:?} and not {at:?}"
    );
    advance(&shard, 3);
    let after = drawn(&shard, LEADER);
    assert!(
        after.0 < before.0 - 4.0,
        "it turns to the moved point: {before:?}, then {after:?}"
    );
}
