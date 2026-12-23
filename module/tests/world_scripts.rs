// vmangos d9173eca WaypointMovementGenerator::OnArrived and GetResetPosition, GameObject::Use and
// Map::ScriptCommand_RespawnGameObject.
mod support;

use std::time::Duration;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_gameobject_spawn_guid;
use lyracore_shared::eventai::ScriptTable;
use support::{number, poll_until, Row, Standalone};

const CHARACTER: u64 = 1;
const FIRST_POINT: u64 = 5_152_001;
const SECOND_POINT: u64 = 5_152_002;
const HOUR_MS: u32 = 3_600_000;
const BUTTON_ENTRY: u32 = 5_152_100;
const SUMMONED_ENTRY: u32 = 5_152_101;
// vmangos GAMEOBJECT_TYPE_BUTTON, GAMEOBJECT_TYPE_TRAP and GAMEOBJECT_TYPE_GOOBER.
const BUTTON: u8 = 1;
const TRAP: u8 = 6;
const GOOBER: u8 = 10;

fn publish(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard
}

fn entity(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
        .unwrap_or_else(|| panic!("unit {guid} must be in the world"))
}

fn reached_waypoint(shard: &Standalone, guid: u64) -> Option<u64> {
    shard
        .query_rows(&format!(
            "SELECT reached_waypoint FROM game_creature_patrol WHERE creature_guid = {guid}"
        ))
        .pop()
        .map(|row| number(&row, "reached_waypoint"))
}

fn returning_home(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT creature_guid FROM game_creature_ai_returning_home WHERE creature_guid = {guid}"
        ))
        .is_empty()
}

fn leg_end(shard: &Standalone, guid: u64) -> Option<(f32, f32)> {
    shard
        .query_rows(&format!(
            "SELECT dx, dy FROM game_creature_spline WHERE guid = {guid}"
        ))
        .pop()
        .map(|leg| (number(&leg, "dx"), number(&leg, "dy")))
}

fn waypoint(shard: &Standalone, guid: u64, id: u64, [x, y, z]: [f32; 3], wait_ms: u32) {
    shard.insert_row(
        "game_creature_waypoint",
        &[
            ("id", &id),
            ("creature_guid", &guid),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            ("wait_ms", &wait_ms),
            ("orientation", &100.0f32),
            ("wander_yd", &0.0f32),
            ("script_id", &0u32),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_active_spawn_patrols_without_a_character_nearby() {
    use lyracore_shared::{constants::creature_spawn_flags, guid};
    use support::{load_spawns, world_spawn};

    let shard = publish("active-spawn-patrol");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let character = entity(&shard, CHARACTER);
    let map = number(&character, "map_id");
    let (x, y, z) = (
        number::<f32>(&character, "x"),
        number::<f32>(&character, "y"),
        number::<f32>(&character, "z"),
    );
    let active = guid::creature(TEST_WOLF_ENTRY, 900_011);
    let ordinary = guid::creature(TEST_WOLF_ENTRY, 900_012);
    let neighbour = guid::creature(TEST_WOLF_ENTRY, 900_013);
    let mut patroller = world_spawn(active, TEST_WOLF_ENTRY, map, [x + 2000.0, y, z], 2, 0);
    patroller.spawn_flags = creature_spawn_flags::ACTIVE;
    let sleeper = world_spawn(ordinary, TEST_WOLF_ENTRY, map, [x + 3000.0, y, z], 2, 0);
    let beside = world_spawn(neighbour, TEST_WOLF_ENTRY, map, [x + 2020.0, y, z], 2, 0);
    load_spawns(&shard, "insert", &[patroller, sleeper, beside]);
    for (guid, start, first) in [
        (ordinary, x + 3000.0, FIRST_POINT + 2),
        (neighbour, x + 2020.0, FIRST_POINT + 4),
    ] {
        for (id, ahead) in [(first, 5.0f32), (first + 1, 10.0)] {
            waypoint(&shard, guid, id, [start + ahead, y, z], HOUR_MS);
        }
    }
    // The patroller wakes its neighbour only from its second point on, where its script activates it.
    waypoint(&shard, active, FIRST_POINT, [x + 2005.0, y, z], 0);
    waypoint(&shard, active, SECOND_POINT, [x + 2045.0, y, z], HOUR_MS);
    shard.assert_sql(&format!(
        "UPDATE game_creature_waypoint SET script_id = 1 WHERE id = {SECOND_POINT}"
    ));
    let packed = format!(
        "{},1;0,0,0,source>optional-selected,set-active:1",
        ScriptTable::CreatureMovement as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    for _ in 0..10 {
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        if reached_waypoint(&shard, active) == Some(FIRST_POINT) {
            break;
        }
    }
    assert_eq!(reached_waypoint(&shard, active), Some(FIRST_POINT));
    assert_eq!(number::<u64>(&entity(&shard, ordinary), "wp_target"), 0);
    assert_eq!(number::<u64>(&entity(&shard, neighbour), "wp_target"), 0);

    assert!(advance_until(&shard, || {
        reached_waypoint(&shard, neighbour) == Some(FIRST_POINT + 4)
    }));
    assert_eq!(number::<u64>(&entity(&shard, ordinary), "wp_target"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_patroller_walks_back_to_the_waypoint_where_it_left_its_path() {
    let shard = publish("world-scripts-patrol-home");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 1000, \
         max_health = 1000 WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {wolf}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &wolf),
            ("engagement_id", &1),
            ("react_state", &0u8),
        ],
    );
    let at = entity(&shard, wolf);
    let (x, y, z): (f32, f32, f32) = (number(&at, "x"), number(&at, "y"), number(&at, "z"));
    let second = (x + 30.0, y);
    for (id, ahead, wait_ms) in [(FIRST_POINT, 20.0f32, 0u32), (SECOND_POINT, 30.0, HOUR_MS)] {
        waypoint(&shard, wolf, id, [x + ahead, y, z], wait_ms);
    }

    for _ in 0..60 {
        if reached_waypoint(&shard, wolf) == Some(SECOND_POINT) {
            break;
        }
        shard.assert_call("debug_advance_roll_batch", &["10"]);
    }
    assert_eq!(
        reached_waypoint(&shard, wolf),
        Some(SECOND_POINT),
        "the patrol starts at its first point and arrives at the second"
    );

    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    // Nothing disengages it: the fight is gone and its combat time runs out.
    shard.assert_sql(&format!(
        "DELETE FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_threat WHERE creature_guid = {wolf}"
    ));
    let mut home_leg = None;
    for _ in 0..200 {
        shard.assert_call("debug_advance_roll_batch", &["5"]);
        if returning_home(&shard, wolf) {
            home_leg = leg_end(&shard, wolf).or(home_leg);
        } else if home_leg.is_some() {
            break;
        }
    }
    let (dx, dy) = home_leg.expect("vmangos Creature::OnLeaveCombat takes a patroller home");
    assert!(
        (dx - second.0).hypot(dy - second.1) < 0.01,
        "the final home leg ends at the last waypoint {second:?}, got ({dx}, {dy})"
    );
    assert!(
        !returning_home(&shard, wolf),
        "the patroller arrives where it left its path"
    );

    // Back on its path it reaches its first point, then waits an hour at its second.
    let reaches = |point| advance_until(&shard, || reached_waypoint(&shard, wolf) == Some(point));
    assert!(
        reaches(FIRST_POINT) && reaches(SECOND_POINT),
        "the patroller goes on along its path"
    );
    let at = entity(&shard, wolf);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {} WHERE guid = {CHARACTER}",
        number::<f32>(&at, "x") + 1.0,
        number::<f32>(&at, "y")
    ));
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);
    shard.assert_call("debug_advance_roll_batch", &["10"]);
    shard.assert_sql(&format!(
        "DELETE FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_threat WHERE creature_guid = {wolf}"
    ));
    assert!(
        reaches(FIRST_POINT),
        "vmangos WaypointMovementGenerator::Reset ends the hour's wait a fight at the point cut \
         short, so the patroller walks on to its first point"
    );
}

/// Advances the virtual clock five batches at a time until `done`, at most 200 times.
fn advance_until(shard: &Standalone, done: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        if done() {
            return true;
        }
        shard.assert_call("debug_advance_roll_batch", &["5"]);
    }
    done()
}

fn spawn_gameobject(shard: &Standalone, entry: u32, type_id: u8, x: f32) {
    let args = [
        entry.to_string(),
        type_id.to_string(),
        "10".to_string(),
        "0".to_string(),
        "0".to_string(),
        x.to_string(),
        "100".to_string(),
        "100".to_string(),
        "0".to_string(),
        "0".to_string(),
        "0".to_string(),
        "0".to_string(),
    ];
    shard.assert_call(
        "debug_spawn_gameobject",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

fn shown(shard: &Standalone, guid: u64) -> bool {
    shard.query_rows(&format!(
        "SELECT despawned FROM game_gameobject WHERE guid = {guid}"
    ))[0]["despawned"]
        == "false"
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_button_checks_the_required_objects_pose_and_the_guard_life_before_use() {
    let shard = publish("button-requirements");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {CHARACTER}"
    ));
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    spawn_gameobject(&shard, SUMMONED_ENTRY, BUTTON, 101.0);
    let button = packed_gameobject_spawn_guid(BUTTON_ENTRY);
    let other = packed_gameobject_spawn_guid(SUMMONED_ENTRY);
    shard.insert_row(
        "game_gameobject_requirement",
        &[("go_guid", &button), ("required_guid", &other)],
    );
    let entry = BUTTON_ENTRY.to_string();
    let args = ["1", entry.as_str()];
    let blocked = || {
        support::refused(
            &shard,
            "debug_use_gameobject_entry",
            &args,
            "requirement not met",
        )
    };
    blocked();
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET state = 2 WHERE guid = {other}"
    ));
    blocked();
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET state = 1 WHERE guid = {other}"
    ));
    shard.assert_call("debug_use_gameobject_entry", &args);

    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let guard: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))[0],
        "guid",
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_requirement SET required_guid = {guard} WHERE go_guid = {button}"
    ));
    blocked();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true WHERE guid = {guard}"
    ));
    shard.assert_call("debug_use_gameobject_entry", &args);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn another_pull_does_not_extend_a_buttons_auto_close_timer() {
    let shard = publish("button-auto-close");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {CHARACTER}"
    ));
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET data_0 = {} WHERE entry = {BUTTON_ENTRY}",
        60_u32 << 16
    ));
    let pull = || {
        shard.assert_call(
            "debug_use_gameobject_entry",
            &[&CHARACTER.to_string(), &BUTTON_ENTRY.to_string()],
        )
    };
    let state = || {
        let rows = shard.query_rows(&format!(
            "SELECT state, respawn_at_micros FROM game_gameobject WHERE template_entry = {BUTTON_ENTRY}"
        ));
        (
            number::<u8>(&rows[0], "state"),
            number::<u64>(&rows[0], "respawn_at_micros"),
        )
    };
    pull();
    let (opened, deadline) = state();
    assert_eq!(opened, 1);
    assert_ne!(deadline, 0);
    // Shorten the timer so a second pull that re-arms it is observable even in the same second.
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_at_micros = {} WHERE template_entry = {BUTTON_ENTRY}",
        deadline - 10_000_000
    ));
    pull();
    assert_eq!(state(), (1, deadline - 10_000_000));
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_at_micros = 1 WHERE template_entry = {BUTTON_ENTRY}"
    ));
    assert!(poll_until(Duration::from_secs(10), || state() == (0, 0)));

    // The pose resets on the deadline pass. Reuse becomes possible
    // only when the following object update finishes deactivation.
    let button = &shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject WHERE template_entry = {BUTTON_ENTRY}"
    ))[0]["guid"];
    assert!(poll_until(Duration::from_secs(10), || shard
        .query_rows(&format!(
            "SELECT go_guid FROM game_script_object_pending WHERE go_guid = {button}"
        ))
        .is_empty()));

    // An initially open button activates closed. Command 80 can then change its
    // pose without granting a new use or preventing the scheduled reset.
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET data_1 = {} WHERE entry = {BUTTON_ENTRY}",
        lyracore_shared::constants::go_activation::START_OPEN
    ));
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET state = 1 WHERE template_entry = {BUTTON_ENTRY}"
    ));
    pull();
    let (closed, deadline) = state();
    assert_eq!(closed, 0);
    assert_ne!(deadline, 0);
    let packed = format!(
        "{},{BUTTON_ENTRY};0,0,0,source>optional-selected,set-go-state:0",
        ScriptTable::GameObject as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    pull();
    assert!(poll_until(Duration::from_secs(10), || state() == (1, deadline)));
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_at_micros = {} WHERE template_entry = {BUTTON_ENTRY}",
        deadline - 10_000_000
    ));
    pull();
    assert_eq!(state(), (1, deadline - 10_000_000));
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_at_micros = 1 WHERE template_entry = {BUTTON_ENTRY}"
    ));
    assert!(poll_until(Duration::from_secs(10), || state() == (0, 0)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn using_a_button_starts_its_spawn_script_which_shows_a_summoned_spawn_for_its_time() {
    let shard = publish("world-scripts-button");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {CHARACTER}"
    ));
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    let hidden = |entry, kind, x| {
        if kind == TRAP {
            let mut data = vec![0_i32; 24];
            data[7] = 60;
            let query = (entry, String::new(), data, 0u32);
            shard.assert_load_rows(
                "gameobjects",
                "game_gameobject_query",
                "insert",
                &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
            );
        }
        spawn_gameobject(&shard, entry, kind, x);
        let guid = packed_gameobject_spawn_guid(entry);
        shard.insert_row("game_gameobject_summoned_spawn", &[("guid", &guid)]);
        shard.assert_sql(&format!(
            "UPDATE game_gameobject SET despawned = true WHERE guid = {guid}"
        ));
        guid
    };
    let summoned = hidden(SUMMONED_ENTRY, GOOBER, 104.0);
    let selected = hidden(SUMMONED_ENTRY + 1, TRAP, 1000.0);
    let source = hidden(SUMMONED_ENTRY + 2, TRAP, 106.0);
    let pending = || {
        !shard
            .query_rows(&format!(
                "SELECT go_guid FROM game_trap_arming WHERE go_guid = {selected}"
            ))
            .is_empty()
    };
    let cooldown = || {
        shard.query_rows(&format!(
            "SELECT ready_at FROM game_gameobject_trap_cooldown WHERE go_guid = {source}"
        ))
    };
    // Only the nearby trap receives an update before command 9.
    assert!(poll_until(Duration::from_secs(10), || !cooldown().is_empty()));
    let armed = cooldown();
    assert!(pending());
    // vmangos keys `gameobject_scripts` by the spawn's guid, which is the template entry here.
    // The Character who uses the button is the script's source, so it summons the wolf.
    let steps = format!(
        "0,0,0,source>source,failure-policy:continue\
         ~0,0,1,source>optional-selected,respawn-gameobject:{summoned}:5\
         ~0,0,2,gameobject-guid:{source}>gameobject-guid:{selected},respawn-gameobject:0:1\
         ~0,0,3,gameobject-guid:{source}>source,respawn-gameobject:0:1\
         ~0,0,4,source>optional-selected,summon:{TEST_WOLF_ENTRY}:60000:0:0:102:100:100:0:\
         timed:0:0:0:0:0:0"
    );
    let packed = format!("{},{BUTTON_ENTRY};{steps}", ScriptTable::GameObject as u8);
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);

    shard.assert_call(
        "debug_use_gameobject_entry",
        &[&CHARACTER.to_string(), &BUTTON_ENTRY.to_string()],
    );
    assert!(
        poll_until(Duration::from_secs(10), || shown(&shard, summoned)),
        "the button's script shows the summoned spawn"
    );
    assert!(
        shown(&shard, selected),
        "command 9 prefers the target object"
    );
    assert!(
        shown(&shard, source),
        "a unit target leaves the source object"
    );
    assert!(!pending(), "command 9 bypasses the first-update delay");
    assert_eq!(cooldown(), armed, "command 9 keeps an existing cooldown");
    assert!(
        poll_until(Duration::from_secs(10), || !shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .is_empty()),
        "a script a Character starts summons beside the Character"
    );
    let hides_at: u64 = number(
        &shard.query_rows(&format!(
            "SELECT respawn_at_micros FROM game_gameobject WHERE guid = {summoned}"
        ))[0],
        "respawn_at_micros",
    );
    assert_ne!(hides_at, 0, "the summon lasts the command's seconds");
    assert!(
        poll_until(Duration::from_secs(30), || !shown(&shard, summoned)),
        "the summoned spawn hides again when its time is up"
    );
    assert_eq!(
        number::<u64>(
            &shard.query_rows(&format!(
                "SELECT respawn_at_micros FROM game_gameobject WHERE guid = {summoned}"
            ))[0],
            "respawn_at_micros"
        ),
        0,
        "a hidden summoned spawn waits for its next summon, not a respawn"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_scripted_trap_uses_spend_both_charges_without_a_default_cooldown() {
    let shard = publish("world-scripts-trap-charges");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {CHARACTER}"
    ));
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &SUMMONED_ENTRY.to_string(),
            "6",
            "10",
            "2",
            "0",
            "104",
            "100",
            "100",
            "0",
            "0",
            "60",
            "0",
        ],
    );
    let trap = packed_gameobject_spawn_guid(SUMMONED_ENTRY);
    let packed = format!(
        "{},{BUTTON_ENTRY};0,0,0,source>source,failure-policy:abort\
         ~0,0,1,source>gameobject-guid:{trap},activate-object:use\
         ~0,0,2,gameobject-guid:{trap}>source,activate-object:use",
        ScriptTable::GameObject as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    shard.assert_call(
        "debug_use_gameobject_entry",
        &[&CHARACTER.to_string(), &BUTTON_ENTRY.to_string()],
    );
    assert!(poll_until(Duration::from_secs(10), || !shown(&shard, trap)));
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_gameobject_uses WHERE guid = {trap}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_then_loading_a_static_object_restores_its_placement() {
    let shard = publish("world-scripts-reload-object");
    shard.assert_call(
        "debug_teleport",
        &[&CHARACTER.to_string(), "0", "100", "100", "100", "0"],
    );
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    spawn_gameobject(&shard, SUMMONED_ENTRY, GOOBER, 104.0);
    let guid = packed_gameobject_spawn_guid(SUMMONED_ENTRY);
    let run = |step: String| {
        let packed = format!(
            "{},{BUTTON_ENTRY};0,0,0,source>source,failure-policy:abort~0,0,1,{step}",
            ScriptTable::GameObject as u8
        );
        shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
        shard.assert_call(
            "debug_use_gameobject_entry",
            &[&CHARACTER.to_string(), &BUTTON_ENTRY.to_string()],
        );
    };
    run(format!("gameobject-guid:{guid}>source,remove-object"));
    assert!(poll_until(Duration::from_secs(10), || !shown(&shard, guid)));
    run(format!("source>optional-selected,load-gameobject:{guid}"));
    assert!(poll_until(Duration::from_secs(10), || shown(&shard, guid)));
    let restored = shard.query_rows(&format!(
        "SELECT template_entry, respawn_at_micros FROM game_gameobject WHERE guid = {guid}"
    ));
    assert_eq!(
        number::<u32>(&restored[0], "template_entry"),
        SUMMONED_ENTRY
    );
    assert_eq!(number::<u64>(&restored[0], "respawn_at_micros"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn script_load_reveals_disabled_objects_and_preserves_a_pending_respawn() {
    let shard = publish("world-scripts-load-object");
    shard.assert_call(
        "debug_teleport",
        &[&CHARACTER.to_string(), "0", "100", "100", "100", "0"],
    );
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    spawn_gameobject(&shard, SUMMONED_ENTRY, GOOBER, 104.0);
    let guid = packed_gameobject_spawn_guid(SUMMONED_ENTRY);
    spawn_gameobject(&shard, SUMMONED_ENTRY + 1, GOOBER, 106.0);
    let timed = packed_gameobject_spawn_guid(SUMMONED_ENTRY + 1);
    shard.insert_row(
        "game_gameobject_summoned_spawn",
        &[("guid", &guid), ("load_only", &true)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET despawned = true WHERE guid = {guid}"
    ));
    // Import negative-time placements with DISABLED through the normal
    // metadata-before-placement path. Only an explicit load makes 9 valid.
    let [unloaded, resident, summoned] = [2, 3, 4].map(|offset| {
        let id = packed_gameobject_spawn_guid(SUMMONED_ENTRY + offset);
        shard.insert_row(
            "game_gameobject_summoned_spawn",
            &[("guid", &id), ("load_only", &false)],
        );
        let mut row = support::world_placement(id, SUMMONED_ENTRY, 0, [103., 100., 100.], 0);
        row.spawn_flags = lyracore_shared::constants::creature_spawn_flags::DISABLED;
        support::load_placements(&shard, "insert", &[row]);
        assert!(!shown(&shard, id));
        id
    });
    let steps = format!(
        "0,0,0,source>source,failure-policy:continue\
         ~0,0,1,source>optional-selected,respawn-gameobject:{unloaded}:60\
         ~0,0,2,source>source,failure-policy:abort\
         ~0,0,3,source>optional-selected,load-gameobject:{resident}\
         ~0,0,4,source>optional-selected,load-gameobject:{summoned}\
         ~0,0,5,source>optional-selected,load-gameobject:{summoned}\
         ~0,0,6,source>optional-selected,respawn-gameobject:{summoned}:60\
         ~0,0,7,source>optional-selected,load-gameobject:{guid}\
         ~0,0,8,gameobject-guid:{guid}>source,set-go-state:2\
         ~0,0,9,source>optional-selected,load-gameobject:{guid}\
         ~0,0,10,gameobject-guid:{guid}>gameobject-guid:{summoned},set-go-flags:64\
         ~0,0,11,gameobject-guid:{guid}>gameobject-guid:{summoned},modify-go-flags:16:add\
         ~0,0,12,source>optional-selected,despawn-go:{timed}:60\
         ~0,0,13,source>optional-selected,load-gameobject:{timed}\
         ~0,0,14,source>optional-selected,set-go-state:2"
    );
    let packed = format!("{},{BUTTON_ENTRY};{steps}", ScriptTable::GameObject as u8);
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    shard.assert_call(
        "debug_use_gameobject_entry",
        &[&CHARACTER.to_string(), &BUTTON_ENTRY.to_string()],
    );
    assert!(poll_until(Duration::from_secs(10), || {
        shard.query_rows(&format!(
            "SELECT state FROM game_gameobject WHERE template_entry = {BUTTON_ENTRY}"
        ))[0]["state"]
            == "2"
    }));
    assert!(!shown(&shard, unloaded));
    assert!(!shown(&shard, resident));
    assert!(shown(&shard, summoned));
    let flags = shard.query_rows(&format!(
        "SELECT flags FROM game_script_object_flags WHERE guid = {guid}"
    ));
    assert_eq!(number::<u32>(&flags[0], "flags"), 80);
    assert!(shown(&shard, guid));
    let loaded = &shard.query_rows(&format!(
        "SELECT state, respawn_at_micros FROM game_gameobject WHERE guid = {guid}"
    ))[0];
    assert_eq!(number::<u32>(loaded, "state"), 2);
    assert_eq!(number::<u64>(loaded, "respawn_at_micros"), 0);
    assert!(poll_until(Duration::from_secs(10), || !shown(
        &shard, timed
    )));
    let row = &shard.query_rows(&format!(
        "SELECT respawn_at_micros FROM game_gameobject WHERE guid = {timed}"
    ))[0];
    assert_ne!(number::<u64>(row, "respawn_at_micros"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn add_aura_uses_the_other_unit_as_caster_and_only_overrides_duration_when_requested() {
    let shard = publish("world-scripts-add-aura");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100, godmode = true WHERE guid = 1");
    support::honorless_target_spell(&shard, shard.shard_name());
    let spell = support::HONORLESS_TARGET;
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 1000 WHERE spell_id = {spell}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1"],
    );
    let wolf = number::<u64>(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))[0],
        "guid",
    );
    spawn_gameobject(&shard, BUTTON_ENTRY, BUTTON, 100.0);
    let packed = format!(
        "{},{BUTTON_ENTRY};0,0,0,source>optional-selected,add-aura:{spell}:1~0,0,1,creature-guid:{wolf}>source,add-aura:{spell}:0",
        ScriptTable::GameObject as u8
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    shard.assert_call(
        "debug_use_gameobject_entry",
        &["1", &BUTTON_ENTRY.to_string()],
    );
    let recipients = || {
        let rows = shard.query_rows(&format!(
            "SELECT target_guid FROM game_aura WHERE caster_guid = {CHARACTER} AND spell_id = {spell}"
        ));
        let mut targets = rows
            .iter()
            .map(|row| number::<u64>(row, "target_guid"))
            .collect::<Vec<_>>();
        targets.sort_unstable();
        targets
    };
    // Map::ScriptsStart queues even zero-delay commands for the next update.
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(recipients(), [CHARACTER, wolf]);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert_eq!(recipients(), [CHARACTER]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spell_scripts_apply_the_hit_then_change_inventory_events_and_cooldowns_in_order() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_SELF};

    let shard = publish("world-spell-scripts");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    support::honorless_target_spell(&shard, shard.shard_name());
    let child = support::HONORLESS_TARGET;
    let item = 5_152_202u32;
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &item),
            ("name", &"Scripted item"),
            ("max_stack", &10u32),
        ],
    );
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &123u32),
            ("length_mins", &5u32),
            ("occurrence_mins", &60u32),
            ("end_secs", &1_900_000_000i64),
        ],
    );
    for id in [11513u32, 5784] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Script effect"),
                ("spell_level", &1),
                ("gcd_ms", &0),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &E_SCRIPTED),
                ("target", &T_SELF),
                ("p_1", &77i32),
            ],
        );
        shard.assert_call("debug_learn_spell", &["1", &id.to_string()]);
    }
    // Substitute an observable aura for the flourish and a fixture item for the phial.
    let table = ScriptTable::Spell as u8;
    let packed = format!(
        "{table},11513;0,0,1,source>optional-selected,create-item:{item}:3\n\
         {table},5784;0,0,1,source>optional-selected,cast-options:{child}:1:0:0:0:0\
         ~0,0,2,source>source,remove-item:{item}:1\
         ~0,0,3,source>source,game-event:123:1:1\
         ~0,0,4,source>source,add-cooldown:11513:60000\
         ~0,0,5,source>source,add-cooldown:{child}:60000\
         ~1000,0,6,source>source,remove-cooldown:11513\
         ~1000,0,7,source>source,game-event:123:0:1\
         ~2000,0,8,source>source,remove-cooldown:0\
         ~2000,0,9,source>source,remove-item:{item}:9"
    );
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    let inventory = || {
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {item}"
        ))
    };
    let cooldowns = || shard.query_rows("SELECT spell_id FROM game_spell_cd WHERE caster_guid = 1");
    let running = || {
        shard.query_rows("SELECT running FROM game_event_override WHERE event_entry = 123")[0]
            ["running"]
            .clone()
    };
    shard.assert_call("debug_cast_spell", &["1", "11513", "0"]);
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(inventory()[0]["stack_count"], "3");
    shard.assert_call("debug_cast_spell", &["1", "5784", "0"]);
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert!(support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        CHARACTER
    ));
    assert_eq!(inventory()[0]["stack_count"], "2");
    assert_eq!(running(), "true");
    assert_eq!(cooldowns().len(), 2);
    assert!(advance_until(&shard, || running() == "false"));
    assert_eq!(cooldowns().len(), 1);
    assert_eq!(cooldowns()[0]["spell_id"], child.to_string());
    assert!(advance_until(&shard, || inventory().is_empty()));
    assert!(cooldowns().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bell_already_in_view_rings_once_for_a_mid_hour_start() {
    let shard = publish("bell-manual-start");
    // 01:30 on a twelve-hour clock, so the bell strikes just once.
    shard.assert_call("debug_start_virtual_clock", &["1800019800000000"]);
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &78u32),
            ("length_mins", &1u32),
            ("scripted", &true),
        ],
    );
    shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &175885u32), ("script_name", &"go_bells")],
    );
    spawn_gameobject(&shard, 175885, 5, 100.0);
    let timer = format!(
        "SELECT due_micros FROM game_gameobject_ai_timer WHERE go_guid = {}",
        packed_gameobject_spawn_guid(175885)
    );
    shard.assert_call("debug_advance_roll_batch", &["60"]);
    assert_eq!(shard.query_rows(&timer).len(), 1);
    shard.assert_call("debug_event_start", &["78"]);
    shard.assert_call("debug_advance_roll_batch", &["200"]);
    assert!(shard.query_rows(&timer).is_empty());
}
