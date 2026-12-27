mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_BLADE, FIXTURE_JERKY, TEST_WOLF_ELDER_ENTRY, TEST_WOLF_ENTRY, WELL_FED_SPELL,
};
use lyracore_package_delta::{
    packed_creature_spawn_guid, packed_gameobject_spawn_guid, packed_spell_effect_id,
};
use lyracore_shared::game_event::{
    DARKMOON_FAIRE_ELWYNN, DARKMOON_FAIRE_ELWYNN_BUILDING, DARKMOON_FAIRE_EVENTS,
    DARKMOON_FAIRE_MULGORE,
};
use lyracore_shared::guid::gameobject_pool_point;
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, E_DAMAGE, T_SELF};
use support::{
    load_placements, load_spawns, number, refused, wolves_beside, world_placement, world_spawn,
    Standalone,
};

const CHARACTER: u64 = 1;
const VIRTUAL_START_SECS: i64 = 1_800_000_000;
const YEAR_MINS: u32 = 525_600;

const FESTIVAL: u32 = 5_300_001;
const LANTERN: u32 = 5_300_100;
const POOLED_LANTERN: u32 = 5_300_101;
const LANTERN_POOL: u32 = 5_300_200;
const LANTERN_POINT: u64 = 5_300_300;

const WOLF_WHILE_RUNNING: u32 = 3_000_001;
const WOLF_WHILE_STOPPED: u32 = 3_000_002;
const LANTERN_WHILE_RUNNING: u32 = 5_300_401;
const LANTERN_WHILE_STOPPED: u32 = 5_300_402;
const PARTIAL_LANTERNS: u32 = 5_300_501;

const WOLF_POOL: u64 = 5_300_800;
const FIRST_POOL_WOLF: u32 = 3_000_005;
const SECOND_POOL_WOLF: u32 = 3_000_006;
// In basis points: the member that always wins its pool's roll, and one that takes what is left.
const ALWAYS: u32 = 10_000;
const OTHERWISE: u32 = 0;

// 2026-12-06 23:59:30 UTC, thirty seconds before the Darkmoon Faire opens in Elwynn.
const FAIRE_BUILDING_SECS: i64 = 1_796_601_570;
const FAIRE_BUILDER_WOLF: u32 = 3_000_003;
const DRESSED_WOLF: u32 = 3_000_004;
const ELWYNN_FAIRE_LANTERN: u32 = 5_300_403;
const MULGORE_FAIRE_LANTERN: u32 = 5_300_404;

const FESTIVAL_MAIL_TEMPLATE: u32 = 5_300_600;
const WOLF_AXE: u32 = 5_300_700;
const WOLF_AXE_DISPLAY: u32 = 8_478;
// The mask bit of vmangos race 1, Human; the seeded Character is a Human.
const HUMAN_RACE_MASK: u32 = 0x1;
const HUMAN: &str = "1";
const ORC: &str = "2";
// vmangos `MAIL_CREATURE` and `MAIL_CHECK_MASK_RETURNED`.
const MAIL_CREATURE: &str = "3";
const MAIL_CHECK_MASK_RETURNED: &str = "2";

struct Place {
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
}

impl Place {
    fn position(&self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

fn realm(name: &str) -> (Standalone, Place) {
    realm_at(name, VIRTUAL_START_SECS)
}

fn realm_at(name: &str, start_secs: i64) -> (Standalone, Place) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&(start_secs * 1_000_000).to_string()],
    );
    let at = shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
    ))[0]
        .clone();
    // Far enough from the Character that no wolf engages it.
    let place = Place {
        map_id: number(&at, "map_id"),
        x: number::<f32>(&at, "x") + 300.0,
        y: number(&at, "y"),
        z: number(&at, "z"),
    };
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &LANTERN),
            ("type_id", &5),
            ("name", &"Festival lantern"),
        ],
    );
    (shard, place)
}

#[derive(Clone, Copy)]
enum Kind {
    Calendar,
    Scripted,
    Disabled,
}

/// A yearly Game Event whose window opens at `start_secs` for `length_mins`.
fn festival(shard: &Standalone, start_secs: i64, length_mins: u32, kind: Kind) {
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &FESTIVAL),
            ("start_secs", &start_secs),
            ("end_secs", &(VIRTUAL_START_SECS + 100_000_000)),
            ("occurrence_mins", &YEAR_MINS),
            ("length_mins", &length_mins),
            ("scripted", &matches!(kind, Kind::Scripted)),
            ("disabled", &matches!(kind, Kind::Disabled)),
            ("description", &"Fixture festival"),
        ],
    );
}

fn link(shard: &Standalone, spawn_guid: u64, while_inactive: bool) {
    link_to(shard, spawn_guid, FESTIVAL, while_inactive);
}

fn link_to(shard: &Standalone, spawn_guid: u64, event_entry: u32, while_inactive: bool) {
    shard.insert_row(
        "game_event_link",
        &[
            ("link_id", &spawn_guid),
            ("spawn_guid", &spawn_guid),
            ("event_entry", &event_entry),
            ("while_inactive", &while_inactive),
        ],
    );
}

fn wolf_guid(low: u32) -> u64 {
    packed_creature_spawn_guid(TEST_WOLF_ENTRY, low)
}

fn lantern_guid(low: u32) -> u64 {
    packed_gameobject_spawn_guid(low)
}

/// Links a wolf and a lantern to the festival and another pair to its absence, then imports them.
fn festival_spawns(shard: &Standalone, at: &Place) {
    link(shard, wolf_guid(WOLF_WHILE_RUNNING), false);
    link(shard, wolf_guid(WOLF_WHILE_STOPPED), true);
    link(shard, lantern_guid(LANTERN_WHILE_RUNNING), false);
    link(shard, lantern_guid(LANTERN_WHILE_STOPPED), true);
    import_spawns(
        shard,
        at,
        &[WOLF_WHILE_RUNNING, WOLF_WHILE_STOPPED],
        &[LANTERN_WHILE_RUNNING, LANTERN_WHILE_STOPPED],
    );
}

fn import_spawns(shard: &Standalone, at: &Place, wolves: &[u32], lanterns: &[u32]) {
    import_wolves(shard, at, wolves);
    let lanterns: Vec<_> = lanterns
        .iter()
        .map(|&low| world_placement(lantern_guid(low), LANTERN, at.map_id, at.position(), 1))
        .collect();
    load_placements(shard, "insert", &lanterns);
}

fn import_wolves(shard: &Standalone, at: &Place, wolves: &[u32]) {
    let wolves: Vec<_> = wolves
        .iter()
        .map(|&low| {
            world_spawn(
                wolf_guid(low),
                TEST_WOLF_ENTRY,
                at.map_id,
                at.position(),
                0,
                60,
            )
        })
        .collect();
    load_spawns(shard, "insert", &wolves);
}

fn in_world(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {guid}"
        ))
        .is_empty()
}

fn has_spawn(shard: &Standalone, guid: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE guid = {guid}"
        ))
        .is_empty()
}

fn shown(shard: &Standalone, guid: u64) -> bool {
    let rows = shard.query_rows(&format!(
        "SELECT despawned FROM game_gameobject WHERE guid = {guid}"
    ));
    assert_eq!(rows.len(), 1, "GameObject {guid} keeps its row");
    rows[0]["despawned"] == "false"
}

/// Which of the festival's wolves and lanterns are up: the running pair, then the stopped pair.
fn festival_world(shard: &Standalone) -> [bool; 4] {
    [
        in_world(shard, wolf_guid(WOLF_WHILE_RUNNING)),
        shown(shard, lantern_guid(LANTERN_WHILE_RUNNING)),
        in_world(shard, wolf_guid(WOLF_WHILE_STOPPED)),
        shown(shard, lantern_guid(LANTERN_WHILE_STOPPED)),
    ]
}

const RUNNING: [bool; 4] = [true, true, false, false];
const STOPPED: [bool; 4] = [false, false, true, true];

/// Ten virtual seconds of scheduler ticks, enough for the respawn pass.
fn settle(shard: &Standalone) {
    shard.assert_call("debug_advance_roll_batch", &["200"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_inside_its_window_when_the_world_loads_shows_its_spawns_at_once() {
    let (shard, at) = realm("game-event-loaded-inside");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Calendar);
    festival_spawns(&shard, &at);

    settle(&shard);

    assert_eq!(festival_world(&shard), RUNNING);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_minute_pass_ends_an_event_through_the_despawn_path_and_brings_back_its_absent_spawns() {
    let (shard, at) = realm("game-event-calendar-end");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Calendar);
    festival_spawns(&shard, &at);
    settle(&shard);
    assert_eq!(festival_world(&shard), RUNNING);

    shard.assert_call("debug_advance_roll_batch", &["1200"]);

    assert_eq!(festival_world(&shard), STOPPED);
    assert!(
        has_spawn(&shard, wolf_guid(WOLF_WHILE_RUNNING)),
        "the despawned wolf keeps its spawn for the next festival"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_operator_start_and_stop_hold_over_the_calendar_until_cleared() {
    let (shard, at) = realm("game-event-operator");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    festival_spawns(&shard, &at);
    settle(&shard);
    assert_eq!(festival_world(&shard), STOPPED);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(festival_world(&shard), RUNNING);

    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    assert_eq!(
        festival_world(&shard),
        RUNNING,
        "the minute pass keeps an Operator start"
    );

    shard.assert_call("debug_event_clear", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(
        festival_world(&shard),
        STOPPED,
        "the calendar has it stopped"
    );

    refused(&shard, "debug_event_start", &["5300999"], "does not exist");
    refused(
        &shard,
        "debug_event_clear",
        &[&FESTIVAL.to_string()],
        "has no Operator hold",
    );
    assert!(shard
        .query_rows("SELECT event_entry FROM game_event_override")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_running_instances_copy_of_an_event_object_follows_the_event() {
    const DUNGEON: u32 = 36;
    const TO_DUNGEON: u32 = 5_300_900;
    const FLAME: u32 = 5_300_901;
    const FLAME_SPAWN: u32 = 5_300_902;
    const GOOBER: u8 = 10;
    let (shard, at) = realm("game-event-instance-copy");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    shard.insert_row(
        "game_map",
        &[
            ("id", &DUNGEON),
            ("internal_name", &"Fixture"),
            ("name", &"Fixture"),
            ("map_type", &1u32),
            ("player_limit", &5u32),
            ("reset_delay", &0u32),
        ],
    );
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &TO_DUNGEON),
            ("map_id", &at.map_id),
            ("x", &at.x),
            ("y", &at.y),
            ("z", &at.z),
            ("radius", &5.0f32),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &TO_DUNGEON),
            ("target_map", &DUNGEON),
            ("x", &10.0f32),
            ("y", &20.0f32),
            ("z", &30.0f32),
            ("o", &0.0f32),
            ("name", &"Fixture entrance"),
        ],
    );
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &FLAME),
            ("type_id", &GOOBER),
            ("name", &"Festival flame"),
        ],
    );
    let source = lantern_guid(FLAME_SPAWN);
    link(&shard, source, false);
    load_placements(
        &shard,
        "insert",
        &[world_placement(
            source,
            FLAME,
            DUNGEON,
            [10.0, 25.0, 30.0],
            1,
        )],
    );
    settle(&shard);
    assert!(!shown(&shard, source), "the festival has not started");

    shard.assert_call(
        "debug_enter_areatrigger",
        &[&CHARACTER.to_string(), &TO_DUNGEON.to_string()],
    );
    let copies = shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject_copy WHERE source_guid = {source}"
    ));
    assert_eq!(copies.len(), 1, "the run copies the hidden flame");
    let copy: u64 = number(&copies[0], "guid");
    assert!(!shown(&shard, copy), "and keeps it hidden");

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert!(
        shown(&shard, copy),
        "a start shows the copy in the running Instance"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert!(!shown(&shard, copy), "a stop hides it again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_negative_link_spawn_shows_while_its_event_is_stopped_and_leaves_while_it_runs() {
    let (shard, at) = realm("game-event-negative-link");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    festival_spawns(&shard, &at);
    settle(&shard);
    assert_eq!(
        festival_world(&shard),
        STOPPED,
        "a scripted event without its script stays stopped"
    );

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(festival_world(&shard), RUNNING);

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(festival_world(&shard), STOPPED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disabled_event_shows_neither_its_spawns_nor_its_absence_spawns() {
    let (shard, at) = realm("game-event-disabled");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Disabled);
    festival_spawns(&shard, &at);

    settle(&shard);

    assert_eq!(festival_world(&shard), [false; 4]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_operator_cannot_start_or_stop_a_zero_length_event() {
    let (shard, _) = realm("game-event-zero-length");
    festival(&shard, VIRTUAL_START_SECS, 0, Kind::Calendar);
    for reducer in ["debug_event_start", "debug_event_stop"] {
        refused(&shard, reducer, &[&FESTIVAL.to_string()], "zero length");
    }
    refused(
        &shard,
        "debug_event_clear",
        &[&FESTIVAL.to_string()],
        "no Operator hold",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stop_part_way_through_a_start_takes_every_shown_spawn_down() {
    let (shard, at) = realm("game-event-partial-start");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let lanterns: Vec<u64> = (PARTIAL_LANTERNS..PARTIAL_LANTERNS + 3)
        .map(lantern_guid)
        .collect();
    for &guid in &lanterns {
        link(&shard, guid, false);
    }
    let placements: Vec<_> = lanterns
        .iter()
        .map(|&guid| world_placement(guid, LANTERN, at.map_id, at.position(), 1))
        .collect();
    load_placements(&shard, "insert", &placements);
    shard.assert_call("debug_run_game_event_pass", &["500"]);
    let up = || lanterns.iter().filter(|&&guid| shown(&shard, guid)).count();
    assert_eq!(up(), 0);

    shard.insert_row(
        "game_event_override",
        &[("event_entry", &FESTIVAL), ("running", &true)],
    );
    shard.assert_call("debug_run_game_event_pass", &["1"]);
    assert_eq!(up(), 1, "a pass with room for one change shows one lantern");

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(up(), 0, "the stop reaches the lantern the start showed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_respawn_due_while_its_event_does_not_run_brings_nothing_back() {
    let (shard, at) = realm("game-event-respawn-gate");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    festival_spawns(&shard, &at);

    settle(&shard);

    let wolf = wolf_guid(WOLF_WHILE_RUNNING);
    assert!(!in_world(&shard, wolf), "the imported respawn is refused");
    assert!(has_spawn(&shard, wolf));
    let lantern = lantern_guid(LANTERN_WHILE_RUNNING);
    assert!(!shown(&shard, lantern), "the lantern imports hidden");

    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_at_micros = 1 WHERE guid = {lantern}"
    ));
    settle(&shard);

    assert!(!shown(&shard, lantern));
    let rows = shard.query_rows(&format!(
        "SELECT respawn_at_micros FROM game_gameobject WHERE guid = {lantern}"
    ));
    assert_eq!(
        number::<u64>(&rows[0], "respawn_at_micros"),
        0,
        "the hidden lantern waits for its event, not a timer"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pool_tied_to_an_event_rolls_only_while_the_event_runs() {
    let (shard, at) = realm("game-event-pool");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &POOLED_LANTERN),
            ("type_id", &5),
            ("name", &"Pooled festival lantern"),
        ],
    );
    shard.insert_row(
        "game_gameobject_pool",
        &[("pool_id", &LANTERN_POOL), ("max_active", &1)],
    );
    shard.insert_row(
        "game_gameobject_pool_link",
        &[
            ("pool_id", &LANTERN_POOL),
            ("parent_pool_id", &0),
            ("weight", &0),
            ("map_id", &at.map_id),
        ],
    );
    shard.insert_row(
        "game_gameobject_pool_member",
        &[
            ("point_id", &LANTERN_POINT),
            ("pool_id", &LANTERN_POOL),
            ("template_entry", &POOLED_LANTERN),
            ("map_id", &at.map_id),
            ("x", &at.x),
            ("y", &at.y),
            ("z", &at.z),
            ("weight", &1),
        ],
    );
    shard.insert_row(
        "game_event_pool",
        &[("pool_id", &LANTERN_POOL), ("event_entry", &FESTIVAL)],
    );
    let pooled = || {
        shard.query_rows(&format!(
            "SELECT despawned FROM game_gameobject WHERE template_entry = {POOLED_LANTERN}"
        ))
    };

    shard.assert_call("arm_all_pools", &[]);
    assert!(pooled().is_empty(), "the pool waits for its event");

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    let up = pooled();
    assert_eq!(up.len(), 1, "the event rolls its pool: {up:?}");
    assert_eq!(up[0]["despawned"], "false");

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert!(pooled().is_empty(), "the event's end takes its pool down");
}

/// A creature pool with one place; each member respawns 60 seconds after its death.
fn wolf_pool(shard: &Standalone, at: &Place, members: &[(u32, u32)]) {
    shard.insert_row(
        "game_creature_population",
        &[
            ("population_id", &WOLF_POOL),
            ("max_count", &1),
            ("is_pool", &true),
        ],
    );
    for &(low, chance_bp) in members {
        shard.insert_row(
            "game_creature_population_member",
            &[
                ("source_guid", &wolf_guid(low)),
                ("population_id", &WOLF_POOL),
                ("entry", &TEST_WOLF_ENTRY),
                ("chance_bp", &chance_bp),
            ],
        );
    }
    let lows: Vec<u32> = members.iter().map(|&(low, _)| low).collect();
    import_wolves(shard, at, &lows);
}

fn pool_wolves(shard: &Standalone) -> [bool; 2] {
    [FIRST_POOL_WOLF, SECOND_POOL_WOLF].map(|low| in_world(shard, wolf_guid(low)))
}

/// Hands the certain roll to the second wolf, so the next roll shows which way it went.
fn favour_second_pool_wolf(shard: &Standalone) {
    for (low, chance_bp) in [(FIRST_POOL_WOLF, OTHERWISE), (SECOND_POOL_WOLF, ALWAYS)] {
        shard.assert_sql(&format!(
            "UPDATE game_creature_population_member SET chance_bp = {chance_bp} \
             WHERE source_guid = {}",
            wolf_guid(low)
        ));
    }
}

fn kill_pool_wolf(shard: &Standalone, low: u32) {
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &wolf_guid(low).to_string()],
    );
    // A minute of corpse, which covers the dead member's minute of respawn delay.
    shard.assert_call("debug_advance_roll_batch", &["1400"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_pool_members_place_rolls_again_as_its_corpse_goes() {
    let (shard, at) = realm("game-event-pool-rotation");
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [true, false]);

    favour_second_pool_wolf(&shard);
    kill_pool_wolf(&shard, FIRST_POOL_WOLF);
    assert_eq!(pool_wolves(&shard), [false, true]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pool_member_tied_to_the_absence_of_a_missing_event_still_takes_its_place() {
    let (shard, at) = realm("game-event-pool-missing-event");
    link(&shard, wolf_guid(FIRST_POOL_WOLF), true);
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [true, false]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pooled_creature_its_event_hides_gives_up_its_place_and_can_win_it_back() {
    let (shard, at) = realm("game-event-pool-absence");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    link(&shard, wolf_guid(FIRST_POOL_WOLF), true);
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [true, false]);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert!(
        !in_world(&shard, wolf_guid(FIRST_POOL_WOLF)),
        "the hidden member leaves at once"
    );
    settle(&shard);
    assert_eq!(
        pool_wolves(&shard),
        [false, true],
        "its replacement comes up without waiting out a respawn delay"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(
        pool_wolves(&shard),
        [false, true],
        "the replacement keeps its place until it dies"
    );

    kill_pool_wolf(&shard, SECOND_POOL_WOLF);
    assert_eq!(pool_wolves(&shard), [true, false]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hidden_pool_member_with_no_replacement_leaves_and_comes_back_after_its_event() {
    let (shard, at) = realm("game-event-pool-no-replacement");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    link(&shard, wolf_guid(FIRST_POOL_WOLF), true);
    wolf_pool(&shard, &at, &[(FIRST_POOL_WOLF, OTHERWISE)]);
    settle(&shard);
    assert!(in_world(&shard, wolf_guid(FIRST_POOL_WOLF)));

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert!(!in_world(&shard, wolf_guid(FIRST_POOL_WOLF)));

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert!(in_world(&shard, wolf_guid(FIRST_POOL_WOLF)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_pool_tied_to_an_event_rolls_again_at_each_start() {
    let (shard, at) = realm("game-event-creature-pool-reroll");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    link(&shard, wolf_guid(FIRST_POOL_WOLF), false);
    link(&shard, wolf_guid(SECOND_POOL_WOLF), false);
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [true, false]);

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(pool_wolves(&shard), [false, false]);
    assert!(shard
        .query_rows("SELECT id FROM game_creature_population_selection")
        .is_empty());

    // Swapped chances show whether the next start rolls or keeps what it had.
    favour_second_pool_wolf(&shard);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [false, true]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pooled_lantern_its_event_hides_stays_out_of_its_pools_rolls() {
    const FIRST_POINT: u64 = LANTERN_POINT + 1;
    const SECOND_POINT: u64 = LANTERN_POINT + 2;
    let (shard, at) = realm("game-event-pooled-absence");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &POOLED_LANTERN),
            ("type_id", &5),
            ("name", &"Pooled festival lantern"),
        ],
    );
    shard.insert_row(
        "game_gameobject_pool",
        &[("pool_id", &LANTERN_POOL), ("max_active", &1)],
    );
    let point = |point_id: u64| {
        shard.insert_row(
            "game_gameobject_pool_member",
            &[
                ("point_id", &point_id),
                ("pool_id", &LANTERN_POOL),
                ("template_entry", &POOLED_LANTERN),
                ("map_id", &at.map_id),
                ("x", &at.x),
                ("y", &at.y),
                ("z", &at.z),
                ("weight", &1),
                ("respawn_min_secs", &180u32),
                ("respawn_max_secs", &180u32),
            ],
        );
    };
    point(FIRST_POINT);
    link(&shard, gameobject_pool_point(FIRST_POINT), true);
    // Each lantern of the pool as its guid and whether it shows.
    let up = || -> Vec<(u64, bool)> {
        shard
            .query_rows(&format!(
                "SELECT guid, despawned FROM game_gameobject \
                 WHERE template_entry = {POOLED_LANTERN}"
            ))
            .iter()
            .map(|row| (number(row, "guid"), row["despawned"] == "false"))
            .collect()
    };
    let first = gameobject_pool_point(FIRST_POINT);
    let second = gameobject_pool_point(SECOND_POINT);

    shard.assert_call("arm_all_pools", &[]);
    assert_eq!(up(), [(first, true)]);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert!(up().is_empty(), "no other point can take its place");

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(up(), [(first, false)], "it waits out its respawn delay");

    point(SECOND_POINT);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(up(), [(second, false)]);

    shard.assert_call("arm_all_pools", &[]);
    assert_eq!(up(), [(second, true)]);
}

/// Scripted events with no calendar dates, as for the Darkmoon Faire.
fn scripted_event(shard: &Standalone, event_entry: u32) {
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &event_entry),
            ("start_secs", &0i64),
            ("end_secs", &0i64),
            ("occurrence_mins", &YEAR_MINS),
            ("length_mins", &2_592_000u32),
            ("scripted", &true),
            ("disabled", &false),
            ("description", &"Fixture scripted event"),
        ],
    );
}

fn invasion_template(shard: &Standalone, entry: u32) {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &entry),
            ("name", &"Scourge Invasion"),
            ("level", &60),
            ("max_level", &60),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("faction_template", &35),
        ],
    );
}

fn active_events(shard: &Standalone) -> Vec<u32> {
    let mut active: Vec<u32> = shard
        .query_rows("SELECT event_entry FROM game_event_started")
        .iter()
        .map(|row| number(row, "event_entry"))
        .collect();
    active.sort_unstable();
    active
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn omen_minions_stay_until_the_boss_leaves_the_world() {
    let (shard, at) = realm("omen-minions");
    scripted_event(&shard, 43);
    // Give Moonlight a cast time so the death callback's self-cast is observable.
    for (spell, cast_ms) in [(26344, 0), (26392, 1000)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Festival fixture"),
                ("cast_time_ms", &cast_ms),
                ("school_mask", &1),
                ("range_yd", &10),
            ],
        );
    }
    for entry in [15879, 15467] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Festival fixture"),
                ("level", &5),
                ("max_level", &5),
                ("health", &100),
                ("max_level_health", &100),
                ("scale", &1),
                ("base_attack_time_ms", &2000),
                ("faction_template", &35),
            ],
        );
    }
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &180874),
            ("type_id", &8),
            ("name", &"Omen launcher"),
        ],
    );
    load_placements(
        &shard,
        "insert",
        &[world_placement(
            lantern_guid(5_300_409),
            180874,
            at.map_id,
            at.position(),
            1,
        )],
    );
    let launch = |ids: std::ops::RangeInclusive<u32>| {
        let rockets: Vec<_> = ids
            .map(|id| {
                world_spawn(
                    packed_creature_spawn_guid(15879, id),
                    15879,
                    at.map_id,
                    at.position(),
                    0,
                    3600,
                )
            })
            .collect();
        load_spawns(&shard, "insert", &rockets);
        settle(&shard);
    };
    launch(1..=2);
    assert!(!active_events(&shard).contains(&43));
    launch(3..=3);
    assert!(active_events(&shard).contains(&43));
    launch(4..=19);
    assert!(shard
        .query_rows("SELECT guid FROM game_world_entity WHERE entry = 15467")
        .is_empty());
    launch(20..=20);
    let bosses = shard.query_rows("SELECT guid FROM game_world_entity WHERE entry = 15467");
    assert_eq!(bosses.len(), 1);
    let boss: u64 = number(&bosses[0], "guid");
    shard.assert_call("debug_kill_creature", &["1", &boss.to_string()]);
    let state = shard.query_rows("SELECT respawn_after FROM game_omen WHERE event_entry = 43");
    assert_eq!(
        number::<i64>(&state[0], "respawn_after"),
        VIRTUAL_START_SECS + 40 + 900
    );
    let casts = shard.query_rows(&format!(
        "SELECT target_guid FROM game_pending_cast WHERE caster_guid = {boss} AND spell_id = 26392"
    ));
    assert_eq!(number::<u64>(&casts[0], "target_guid"), boss);
    // Omen is a temporary summon. The death callback replaces its own
    // lifetime with the five-minute removal deadline.
    let removals = shard.query_rows(&format!(
        "SELECT remaining_ms FROM game_creature_ai_summon_expiry WHERE creature_guid = {boss}"
    ));
    assert_eq!(removals.len(), 1);
    assert_eq!(number::<u32>(&removals[0], "remaining_ms"), 300_000);
    shard.assert_call("debug_advance_roll_batch", &["3000"]);
    assert!(in_world(&shard, boss));
    assert!(active_events(&shard).contains(&43));
    shard.assert_call("debug_advance_roll_batch", &["3000"]);
    assert!(!in_world(&shard, boss));
    assert!(!active_events(&shard).contains(&43));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn event_announcements_default_off_and_send_once_per_start() {
    let (shard, _) = realm("game-event-announcements");
    let (guid, _wire) = support::enter_viewer(&shard, "Herald");
    scripted_event(&shard, FESTIVAL);
    let messages = || {
        shard.query_rows(&format!(
        "SELECT message FROM game_system_message_event WHERE recipient_guid = {guid} AND message = 'Fixture scripted event'"
    )).len()
    };
    let event = FESTIVAL.to_string();
    shard.assert_call("debug_event_start", &[&event]);
    assert_eq!(messages(), 0);
    shard.assert_call("set_game_event_announcements", &["true"]);
    shard.assert_call("debug_event_stop", &[&event]);
    shard.assert_call("debug_event_start", &[&event]);
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    assert_eq!(messages(), 1);
    shard.assert_call("set_game_event_announcements", &["false"]);
    shard.assert_call("debug_event_stop", &[&event]);
    shard.assert_call("debug_event_start", &[&event]);
    assert_eq!(messages(), 1);
    shard.assert_call("set_game_event_announcements", &["true"]);
    // The event becomes active while the Host is down.
    let started = format!("SELECT event_entry FROM game_event_started WHERE event_entry = {event}");
    shard.assert_sql(&started.replace("SELECT event_entry", "DELETE"));
    shard.start_shard_again();
    assert_eq!(shard.query_rows(&started).len(), 1);
    assert_eq!(messages(), 0, "the start announced an event");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_that_begins_after_a_restart_is_announced() {
    let (shard, _) = realm("game-event-after-restart");
    festival(&shard, VIRTUAL_START_SECS + 30, 60, Kind::Calendar);
    shard.assert_call("set_game_event_announcements", &["true"]);
    shard.start_shard_again();
    let (guid, _wire) = support::enter_viewer(&shard, "Herald");
    let messages = || {
        shard.query_rows(&format!(
            "SELECT message FROM game_system_message_event WHERE recipient_guid = {guid} AND message = 'Fixture festival'"
        )).len()
    };
    let pass = || shard.assert_call("debug_run_game_event_pass", &["100"]);
    pass();
    assert_eq!(messages(), 0);
    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    pass();
    assert_eq!(active_events(&shard), [FESTIVAL]);
    assert_eq!(messages(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn enabled_campaigns_start_and_advance_without_operator_holds() {
    let (shard, _) = realm("game-event-campaigns");
    for entry in [13, 17, 22, 52, 53, 54, 68, 69, 73, 83, 84, 96] {
        scripted_event(&shard, entry);
    }
    for (id, value) in [
        (17000u32, 50u32),
        (30011, 4),
        (30015, 50),
        (30050, 1),
        (30051, VIRTUAL_START_SECS as u32),
    ] {
        shard.insert_row(
            "game_saved_variable",
            &[("variable_id", &id), ("value", &value)],
        );
    }
    let pass = || shard.assert_call("debug_run_game_event_pass", &["100"]);
    pass();
    assert_eq!(
        active_events(&shard),
        [13, 17, 22, 52, 53, 68, 69, 83, 84, 96]
    );
    shard.assert_sql("UPDATE game_saved_variable SET value = 1 WHERE variable_id = 30051");
    pass();
    assert_eq!(
        active_events(&shard),
        [13, 17, 22, 52, 53, 54, 68, 69, 73, 83, 84, 96]
    );
    shard.assert_call("debug_event_stop", &["13"]);
    assert_eq!(active_events(&shard), [17, 22, 52, 53, 54, 83, 84, 96]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_last_elemental_loot_delay_resets_all_four_rifts_for_the_next_invasion() {
    let (shard, _) = realm("game-event-rifts");
    for entry in [13, 68, 69, 70, 71, 72, 73, 74, 75] {
        scripted_event(&shard, entry);
    }
    for i in 0..4u32 {
        for (id, value) in [(30008 + i, 6u32), (30017 + i, u32::from(i == 3))] {
            shard.insert_row(
                "game_saved_variable",
                &[("variable_id", &id), ("value", &value)],
            );
        }
    }
    let pass = || shard.assert_call("debug_run_game_event_pass", &["100"]);
    pass();
    assert_eq!(active_events(&shard), [13, 73]);
    pass();
    pass();
    assert!(active_events(&shard).is_empty());
    let next: i64 = number(
        &shard.query_rows("SELECT value FROM game_saved_variable WHERE variable_id = 30016")[0],
        "value",
    );
    assert!((2 * 86400..=4 * 86400).contains(&(next - VIRTUAL_START_SECS)));
    shard.assert_sql("UPDATE game_saved_variable SET value = 0 WHERE variable_id = 30016");
    pass();
    assert_eq!(active_events(&shard), [13, 68, 69, 70, 71]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn holding_a_holiday_controls_its_hourly_show() {
    let midnight = VIRTUAL_START_SECS / 86400 * 86400;
    let (shard, _) = realm_at("game-event-show", midnight + 9 * 60 + 30);
    for entry in [6, 34, 39] {
        scripted_event(&shard, entry);
    }
    shard.assert_call("debug_event_start", &["34"]);
    assert_eq!(active_events(&shard), [6, 34]);
    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    assert_eq!(active_events(&shard), [34, 39]);
    shard.assert_call("debug_event_clear", &["34"]);
    assert!(active_events(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_replaces_the_mouths_and_the_city_leaders_of_the_invasion() {
    let (shard, _) = realm("game-event-scourge-restart");
    for entry in [16995, 16394, 16382, 16383] {
        invasion_template(&shard, entry);
    }
    for entry in [17, 90, 91, 92, 93, 94, 95] {
        scripted_event(&shard, entry);
    }
    shard.assert_call("debug_event_start", &["17"]);
    for city in [171497, 171519] {
        shard.assert_sql(&format!(
            "UPDATE game_saved_variable SET value = 1 WHERE variable_id = {city}"
        ));
    }
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    let column = |query: &str, column: &str| -> Vec<u64> {
        let rows = shard.query_rows(query);
        let mut values: Vec<_> = rows.iter().map(|row| number(row, column)).collect();
        values.sort_unstable();
        values
    };
    let living = |entries: &[u32]| {
        let mut guids: Vec<u64> = entries
            .iter()
            .flat_map(|entry| {
                column(
                    &format!("SELECT guid FROM game_world_entity WHERE entry = {entry}"),
                    "guid",
                )
            })
            .collect();
        guids.sort_unstable();
        guids
    };
    let leaders = || column("SELECT leader FROM game_scourge_city", "leader");
    let mouths = || {
        column(
            "SELECT creature_guid FROM game_invasion_mouth",
            "creature_guid",
        )
    };
    let check = || {
        assert_eq!((leaders().len(), mouths().len()), (2, 6));
        assert_eq!(leaders(), living(&[16394, 16382]));
        assert_eq!(
            leaders(),
            column("SELECT leader FROM game_scourge_city_action", "leader")
        );
        assert_eq!(mouths(), living(&[16995]));
        assert_eq!(active_events(&shard), [17, 90, 91, 92, 93, 94, 95]);
    };
    check();
    for _ in 0..2 {
        let before = (leaders(), mouths());
        shard.start_shard_again();
        check();
        assert!(leaders().iter().all(|guid| !before.0.contains(guid)));
        assert!(mouths().iter().all(|guid| !before.1.contains(guid)));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn scourge_zone_events_resume_saved_counts_and_stop_with_the_campaign() {
    let (shard, at) = realm("game-event-scourge-zones");
    invasion_template(&shard, 16995);
    for (id, line) in [
        (13121, "start"),
        (13125, "start"),
        (13122, "periodic"),
        (13123, "periodic"),
        (13124, "periodic"),
        (13126, "periodic"),
        (13163, "end"),
        (13164, "end"),
        (13165, "end"),
    ] {
        shard.insert_row(
            "game_creature_ai_broadcast_text",
            &[("id", &id), ("male_text", &line), ("chat_type", &1)],
        );
    }
    let speech = support::subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_chat_event_live WHERE chat_type = 6"],
    );
    let mouths = || {
        shard
            .query_rows("SELECT creature_guid FROM game_invasion_mouth")
            .len()
    };
    let speakers = || {
        shard
            .query_rows("SELECT guid FROM game_world_entity WHERE entry = 16995")
            .len()
    };
    for entry in [17, 90, 91, 92, 93, 94, 95] {
        scripted_event(&shard, entry);
    }
    shard.assert_call("debug_event_start", &["17"]);
    // Bring the new one-shot Mouth timers into the next tick without moving any other schedules.
    let timers = || {
        shard.query_rows("SELECT parked_micros, due_micros FROM game_conformance_arming WHERE interval_micros = 0")
    };
    let before = timers();
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    let yells: Vec<_> = timers()
        .into_iter()
        .filter(|row| {
            let delay = number::<i64>(row, "due_micros") - VIRTUAL_START_SECS * 1_000_000;
            (150_000_000..=3_600_000_000).contains(&delay) && !before.contains(row)
        })
        .collect();
    assert_eq!(yells.len(), 6);
    for timer in yells {
        shard.assert_sql(&format!(
            "UPDATE game_conformance_arming SET due_micros = {} WHERE parked_micros = {}",
            VIRTUAL_START_SECS * 1_000_000 + 50_000,
            timer["parked_micros"]
        ));
    }
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_eq!(active_events(&shard), [17, 90, 91, 92, 93, 94, 95]);
    let saved = |key: u32| -> u32 {
        let rows = shard.query_rows(&format!(
            "SELECT value FROM game_saved_variable WHERE variable_id = {key}"
        ));
        number(&rows[0], "value")
    };
    let remaining = || [17090, 17091, 17092, 17093, 17094, 17095].map(saved);
    assert_eq!(remaining(), [3, 3, 2, 2, 2, 2]);
    assert_eq!((mouths(), speakers()), (6, 6));
    shard.assert_sql("UPDATE game_saved_variable SET value = 1 WHERE variable_id = 17091");
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    assert_eq!(remaining(), [3, 1, 2, 2, 2, 2]);
    // Keep the fixture placement and give its live creature the health helper's entry.
    let health = wolf_guid(WOLF_WHILE_RUNNING);
    link_to(&shard, health, 91, false);
    import_wolves(&shard, &at, &[WOLF_WHILE_RUNNING]);
    settle(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET entry = 16421 WHERE guid = {health}"
    ));
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &health.to_string()],
    );
    assert_eq!(remaining(), [3, 0, 2, 2, 2, 2]);
    assert_eq!((mouths(), speakers()), (6, 6));
    assert!(shard
        .query_rows("SELECT value FROM game_saved_variable WHERE variable_id = 17000")
        .is_empty());
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    assert_eq!((mouths(), speakers()), (5, 5));
    assert_eq!(remaining(), [3, 0, 2, 2, 2, 2]);
    assert_eq!(saved(17000), 1);
    assert_eq!(saved(17001), 440);
    // settle advanced the virtual clock by ten seconds before the last death.
    assert!((2700..=3600).contains(&(saved(17440) - (VIRTUAL_START_SECS as u32 + 10))));
    shard.assert_call("debug_run_game_event_pass", &["100"]);
    assert_eq!(saved(17000), 1);
    assert_eq!(active_events(&shard), [17, 90, 92, 93, 94, 95]);
    shard.assert_call("debug_event_stop", &["17"]);
    assert!(active_events(&shard).is_empty());
    assert_eq!(remaining(), [0; 6]);
    assert_eq!((mouths(), speakers()), (0, 0));
    support::fence_subscription(&shard, &speech);
    let lines = support::event_rows(&speech, "game_chat_event_live");
    let count = |message: &str| {
        lines
            .iter()
            .filter(|line| line["message"] == message)
            .count()
    };
    assert_eq!((count("start"), count("periodic"), count("end")), (6, 6, 1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_third_zap_destroys_a_necropolis_that_the_damage_left_alive() {
    const HEALTH: u32 = 16421;
    const ZAP: u32 = 28386;
    let (shard, at) = realm("game-event-necropolis-zaps");
    invasion_template(&shard, HEALTH);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &ZAP),
            ("name", &"Zap Necropolis"),
            ("school_mask", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(ZAP, 0)),
            ("spell_id", &ZAP),
            ("effect_index", &0),
            ("kind", &E_DAMAGE),
            ("base_points", &10),
            ("target", &T_SELF),
        ],
    );
    let health = packed_creature_spawn_guid(HEALTH, 1);
    let spawn = world_spawn(health, HEALTH, at.map_id, at.position(), 0, 3600);
    load_spawns(&shard, "insert", &[spawn]);
    settle(&shard);

    let alive_after: Vec<bool> = (0..3)
        .map(|_| {
            shard.assert_call("debug_force_cast", &[&health.to_string(), &ZAP.to_string()]);
            shard.assert_call("debug_advance_roll_batch", &["20"]);
            shard
                .query_rows(&format!(
                    "SELECT dead FROM game_world_entity WHERE guid = {health}"
                ))
                .iter()
                .any(|row| row["dead"] == "false")
        })
        .collect();

    assert_eq!(alive_after, [true, true, false]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_operator_invasion_follows_saved_victories_through_completion() {
    let (shard, _) = realm("game-event-scourge");
    for entry in [17, 96, 97, 98, 99] {
        scripted_event(&shard, entry);
    }
    shard.insert_row(
        "game_saved_variable",
        &[("variable_id", &17000u32), ("value", &50u32)],
    );
    shard.assert_call("debug_event_start", &["17"]);
    for (won, expected) in [(50, [17u32, 96]), (100, [17, 97]), (150, [98, 99])] {
        shard.assert_sql(&format!(
            "UPDATE game_saved_variable SET value = {won} WHERE variable_id = 17000"
        ));
        shard.assert_call("debug_run_game_event_pass", &["100"]);
        assert_eq!(active_events(&shard), expected);
        let snapshot = shard.query_rows("SELECT event_entry FROM game_invasion_update");
        assert_eq!(snapshot.is_empty(), won == 150);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_darkmoon_faire_builds_then_opens_at_its_months_site_without_an_operator() {
    let (shard, at) = realm_at("game-event-darkmoon-faire", FAIRE_BUILDING_SECS);
    for event_entry in DARKMOON_FAIRE_EVENTS {
        scripted_event(&shard, event_entry);
    }
    let builder = wolf_guid(FAIRE_BUILDER_WOLF);
    let elwynn = lantern_guid(ELWYNN_FAIRE_LANTERN);
    let mulgore = lantern_guid(MULGORE_FAIRE_LANTERN);
    link_to(&shard, builder, DARKMOON_FAIRE_ELWYNN_BUILDING, false);
    link_to(&shard, elwynn, DARKMOON_FAIRE_ELWYNN, false);
    link_to(&shard, mulgore, DARKMOON_FAIRE_MULGORE, false);
    import_spawns(
        &shard,
        &at,
        &[FAIRE_BUILDER_WOLF],
        &[ELWYNN_FAIRE_LANTERN, MULGORE_FAIRE_LANTERN],
    );
    settle(&shard);
    assert_eq!(
        [
            in_world(&shard, builder),
            shown(&shard, elwynn),
            shown(&shard, mulgore)
        ],
        [true, false, false],
        "the Faire builds in Elwynn on the Sunday before its first Monday"
    );

    shard.assert_call("debug_advance_roll_batch", &["1200"]);

    assert_eq!(
        [
            in_world(&shard, builder),
            shown(&shard, elwynn),
            shown(&shard, mulgore)
        ],
        [false, true, false],
        "the Faire opens in Elwynn on December's first Monday"
    );
}

/// While the festival runs, the spawn is a Test Wolf Elder with the fixture blade and Well Fed.
fn dress_for_festival(shard: &Standalone, spawn_guid: u64) {
    shard.insert_row(
        "game_event_creature_data",
        &[
            ("data_id", &1u64),
            ("spawn_guid", &spawn_guid),
            ("event_entry", &FESTIVAL),
            ("creature_entry", &TEST_WOLF_ELDER_ENTRY),
            ("main_hand", &FIXTURE_BLADE),
            ("off_hand", &0u32),
            ("ranged", &0u32),
            ("start_spell", &WELL_FED_SPELL),
            ("end_spell", &0u32),
        ],
    );
}

#[derive(Debug, PartialEq)]
struct Wear {
    entry: u32,
    level: u32,
    main_hand_display: u32,
    well_fed: bool,
}

fn wear(shard: &Standalone, guid: u64) -> Wear {
    let entity = shard.query_rows(&format!(
        "SELECT entry, level FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(entity.len(), 1, "creature {guid} is in the world");
    let main_hand_display = shard
        .query_rows(&format!(
            "SELECT main_hand FROM game_encounter_equip WHERE creature_guid = {guid}"
        ))
        .first()
        .map_or(0, |row| number(row, "main_hand"));
    let well_fed = shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {guid}"
        ))
        .iter()
        .any(|row| number::<u32>(row, "spell_id") == WELL_FED_SPELL);
    Wear {
        entry: number(&entity[0], "entry"),
        level: number(&entity[0], "level"),
        main_hand_display,
        well_fed,
    }
}

fn own_wear() -> Wear {
    Wear {
        entry: TEST_WOLF_ENTRY,
        level: 1,
        main_hand_display: 0,
        well_fed: false,
    }
}

fn festival_wear(shard: &Standalone) -> Wear {
    let blade = shard.query_rows(&format!(
        "SELECT display_id FROM game_item_template WHERE entry = {FIXTURE_BLADE}"
    ));
    Wear {
        entry: TEST_WOLF_ELDER_ENTRY,
        level: 8,
        main_hand_display: number(&blade[0], "display_id"),
        well_fed: true,
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_display_wins_at_spawn_and_restores_the_next_model_on_stop() {
    let (shard, at) = realm("game-event-display");
    let wolf = wolf_guid(DRESSED_WOLF);
    let own = 5_301_000u32;
    let first = own + 1;
    let second = own + 2;
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET display_id = {own}, scale = 1.5 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    for (event, model, scale) in [(FESTIVAL, first, 0.5), (FESTIVAL + 1, second, 2.0)] {
        shard.insert_row(
            "game_display_combat_reach",
            &[
                ("display_id", &model),
                ("display_scale", &scale),
                ("combat_reach", &1.5),
            ],
        );
        shard.insert_row(
            "game_event",
            &[("event_entry", &event), ("length_mins", &1u32)],
        );
        shard.insert_row(
            "game_event_creature_data",
            &[
                ("data_id", &u64::from(event)),
                ("spawn_guid", &wolf),
                ("event_entry", &event),
                ("display_id", &model),
            ],
        );
    }
    let check = |model: u32, scale: f32| {
        let rows = shard.query_rows(&format!(
            "SELECT entry, display_id, native_display_id, scale_x FROM game_world_entity WHERE guid = {wolf}"
        ));
        assert_eq!(number::<u32>(&rows[0], "entry"), TEST_WOLF_ENTRY);
        assert_eq!(number::<u32>(&rows[0], "display_id"), model);
        assert_eq!(number::<u32>(&rows[0], "native_display_id"), model);
        assert_eq!(number::<f32>(&rows[0], "scale_x"), scale);
    };
    shard.assert_call("debug_event_start", &[&(FESTIVAL + 1).to_string()]);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    check(second, 2.0);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    check(first, 0.5);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    check(second, 2.0);
    shard.assert_call("debug_event_stop", &[&(FESTIVAL + 1).to_string()]);
    check(own, 1.5);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_end_spell_waits_for_a_real_stop() {
    let (shard, at) = realm("game-event-end-spell");
    let wolf = wolf_guid(DRESSED_WOLF);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    shard.insert_row(
        "game_event_creature_data",
        &[
            ("data_id", &1u64),
            ("spawn_guid", &wolf),
            ("event_entry", &FESTIVAL),
            ("end_spell", &WELL_FED_SPELL),
        ],
    );
    shard.assert_call("debug_run_game_event_pass", &["500"]);
    assert!(!wear(&shard, wolf).well_fed);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert!(wear(&shard, wolf).well_fed);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert!(!wear(&shard, wolf).well_fed);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shared_start_aura_lasts_until_both_events_stop() {
    let (shard, at) = realm("game-event-shared-aura");
    let wolf = wolf_guid(DRESSED_WOLF);
    for event in [FESTIVAL, FESTIVAL + 1] {
        shard.insert_row(
            "game_event",
            &[("event_entry", &event), ("length_mins", &1u32)],
        );
        shard.insert_row(
            "game_event_creature_data",
            &[
                ("data_id", &u64::from(event)),
                ("spawn_guid", &wolf),
                ("event_entry", &event),
                ("start_spell", &WELL_FED_SPELL),
            ],
        );
    }
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    shard.assert_call("debug_event_start", &[&(FESTIVAL + 1).to_string()]);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert!(wear(&shard, wolf).well_fed);
    shard.assert_call("debug_event_stop", &[&(FESTIVAL + 1).to_string()]);
    assert!(!wear(&shard, wolf).well_fed);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_corpse_changes_template_and_equipment_without_returning_to_life() {
    let (shard, at) = realm("game-event-corpse");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    let model = 5_301_003u32;
    shard.assert_sql(&format!(
        "UPDATE game_event_creature_data SET display_id = {model} WHERE data_id = 1"
    ));
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &wolf.to_string()],
    );
    let assert_dead = |in_costume: bool| {
        let rows = shard.query_rows(&format!(
            "SELECT dead, health, native_display_id, display_id FROM game_world_entity WHERE guid = {wolf}"
        ));
        assert_eq!(rows[0]["dead"], "true");
        assert_eq!(rows[0]["health"], "0");
        for column in ["native_display_id", "display_id"] {
            assert_eq!(number::<u32>(&rows[0], column) == model, in_costume);
        }
    };
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    // A display without its model addon fails InitEntry before the costume changes.
    assert_dead(false);
    assert_eq!(wear(&shard, wolf), own_wear());
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    shard.insert_row(
        "game_display_combat_reach",
        &[
            ("display_id", &model),
            ("display_scale", &1.0),
            ("combat_reach", &1.5),
        ],
    );
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_dead(true);
    assert_eq!(
        wear(&shard, wolf),
        Wear {
            well_fed: false,
            ..festival_wear(&shard)
        }
    );
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_dead(false);
    assert_eq!(wear(&shard, wolf), own_wear());
    shard.assert_call("debug_advance_roll_batch", &["2400"]);
    assert_eq!(wear(&shard, wolf), own_wear());
    let spawn = shard.query_rows(&format!(
        "SELECT life_seq FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    assert_eq!(spawn[0]["life_seq"], "2");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_live_creature_takes_its_event_data_as_the_event_starts_and_its_own_as_it_stops() {
    let (shard, at) = realm("game-event-creature-data-live");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    assert_eq!(wear(&shard, wolf), own_wear());

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(
        wear(&shard, wolf),
        festival_wear(&shard),
        "the same creature changes in place"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(wear(&shard, wolf), own_wear());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_spawns_while_its_event_runs_comes_in_its_event_data() {
    let (shard, at) = realm("game-event-creature-data-spawn");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);

    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);

    assert_eq!(wear(&shard, wolf), festival_wear(&shard));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_respawns_while_its_event_runs_comes_back_in_its_event_data() {
    let (shard, at) = realm("game-event-creature-data-respawn");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    assert_eq!(wear(&shard, wolf), festival_wear(&shard));

    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &wolf.to_string()],
    );
    // Two virtual minutes: the corpse decays after one and the 60-second respawn is then due.
    shard.assert_call("debug_advance_roll_batch", &["2400"]);

    let spawn = shard.query_rows(&format!(
        "SELECT life_seq FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    assert_eq!(spawn[0]["life_seq"], "2", "the wolf lived a second life");
    assert_eq!(
        wear(&shard, wolf),
        festival_wear(&shard),
        "the new life takes its equipment and start spell again"
    );
}

const OWN_TEMPLATE_AURA: u32 = 5_300_901;
const EVENT_TEMPLATE_AURA: u32 = 5_300_902;
const OWN_TEMPLATE_MOUNT: u32 = 2_404;
const EVENT_TEMPLATE_MOUNT: u32 = 2_328;

/// Makes both template Aura spells; only the Elder, the event's template, gets a rest state.
fn rest_the_event_template(shard: &Standalone) {
    for spell_id in [OWN_TEMPLATE_AURA, EVENT_TEMPLATE_AURA] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &format!("Template Aura fixture {spell_id}")),
                ("gcd_ms", &0),
                ("duration_ms", &u32::MAX),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("effect_index", &0),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET mount_display_id = {EVENT_TEMPLATE_MOUNT}, \
         aura_1 = {EVENT_TEMPLATE_AURA} WHERE entry = {TEST_WOLF_ELDER_ENTRY}"
    ));
}

fn template_auras(shard: &Standalone, guid: u64) -> Vec<u32> {
    let mut held: Vec<u32> = shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {guid}"
        ))
        .iter()
        .map(|row| number(row, "spell_id"))
        .filter(|spell| [OWN_TEMPLATE_AURA, EVENT_TEMPLATE_AURA].contains(spell))
        .collect();
    held.sort_unstable();
    held
}

fn mount_of(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT mount_display_id FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "mount_display_id",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_takes_another_template_takes_its_auras_and_keeps_its_default_mount() {
    let (shard, at) = realm("creature-template-rest-swap");
    rest_the_event_template(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET mount_display_id = {OWN_TEMPLATE_MOUNT}, \
         aura_1 = {OWN_TEMPLATE_AURA} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    assert_eq!(template_auras(&shard, wolf), [OWN_TEMPLATE_AURA]);
    assert_eq!(mount_of(&shard, wolf), OWN_TEMPLATE_MOUNT);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(template_auras(&shard, wolf), [EVENT_TEMPLATE_AURA]);
    assert_eq!(
        mount_of(&shard, wolf),
        OWN_TEMPLATE_MOUNT,
        "vmangos Creature::LoadCreatureAddon keeps the default mount on a reload"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(template_auras(&shard, wolf), [OWN_TEMPLATE_AURA]);
    assert_eq!(mount_of(&shard, wolf), OWN_TEMPLATE_MOUNT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_spawns_in_its_event_template_takes_that_templates_rest_state() {
    let (shard, at) = realm("creature-template-rest-spawn");
    rest_the_event_template(&shard);
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);

    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);

    assert_eq!(template_auras(&shard, wolf), [EVENT_TEMPLATE_AURA]);
    assert_eq!(mount_of(&shard, wolf), EVENT_TEMPLATE_MOUNT);

    // Dismount first so the old display cannot mask a missing reload.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET mount_display_id = 0 WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert!(template_auras(&shard, wolf).is_empty());
    assert_eq!(mount_of(&shard, wolf), EVENT_TEMPLATE_MOUNT);
}

fn arm_wolves(shard: &Standalone) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &WOLF_AXE),
            ("name", &"Fixture wolf axe"),
            ("class", &2u8),
            ("display_id", &WOLF_AXE_DISPLAY),
            ("inventory_type", &13u8),
            ("sheath", &3u8),
        ],
    );
    shard.insert_row(
        "game_creature_equipment",
        &[
            ("id", &(u64::from(TEST_WOLF_ENTRY) << 8)),
            ("entry", &TEST_WOLF_ENTRY),
            ("weight", &1u32),
            ("main_hand", &WOLF_AXE),
            ("off_hand", &0u32),
            ("ranged", &0u32),
        ],
    );
}

fn armed_wear() -> Wear {
    Wear {
        main_hand_display: WOLF_AXE_DISPLAY,
        ..own_wear()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_shows_its_template_equipment_and_takes_it_again_when_its_event_template_ends() {
    let (shard, at) = realm("creature-template-equipment-entry");
    arm_wolves(&shard);
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    dress_for_festival(&shard, wolf);
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    assert_eq!(
        wear(&shard, wolf),
        armed_wear(),
        "the spawned wolf shows its axe"
    );

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(wear(&shard, wolf), festival_wear(&shard));

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(
        wear(&shard, wolf),
        armed_wear(),
        "its own template comes back with its axe"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_takes_its_template_equipment_back_when_its_event_equipment_comes_off() {
    let (shard, at) = realm("creature-template-equipment-take-off");
    arm_wolves(&shard);
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    shard.insert_row(
        "game_event_creature_data",
        &[
            ("data_id", &1u64),
            ("spawn_guid", &wolf),
            ("event_entry", &FESTIVAL),
            ("creature_entry", &0u32),
            ("main_hand", &FIXTURE_BLADE),
            ("off_hand", &0u32),
            ("ranged", &0u32),
            ("start_spell", &0u32),
            ("end_spell", &0u32),
        ],
    );
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    assert_eq!(wear(&shard, wolf), armed_wear());

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    let blade = festival_wear(&shard).main_hand_display;
    assert_eq!(
        wear(&shard, wolf),
        Wear {
            main_hand_display: blade,
            ..own_wear()
        },
        "the same wolf holds the event's blade"
    );

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(
        wear(&shard, wolf),
        armed_wear(),
        "the blade comes off for its axe"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_distinguishes_items_with_the_same_display() {
    let (shard, at) = realm("game-event-lookalike");
    arm_wolves(&shard);
    let other = WOLF_AXE + 1;
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &other),
            ("name", &"Another axe"),
            ("display_id", &WOLF_AXE_DISPLAY),
        ],
    );
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    let wolf = wolf_guid(DRESSED_WOLF);
    shard.insert_row(
        "game_event_creature_data",
        &[
            ("data_id", &1u64),
            ("spawn_guid", &wolf),
            ("event_entry", &FESTIVAL),
            ("main_hand", &other),
        ],
    );
    import_wolves(&shard, &at, &[DRESSED_WOLF]);
    settle(&shard);
    let item = || {
        let rows = shard.query_rows(&format!(
            "SELECT main_hand_item FROM game_encounter_equip WHERE creature_guid = {wolf}"
        ));
        number::<u32>(&rows[0], "main_hand_item")
    };
    assert_eq!(item(), WOLF_AXE);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(item(), other);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(item(), WOLF_AXE);
}

/// An offline Character of `race` on the seeded Character's Account.
fn offline_character(shard: &Standalone, name: &str, race: &str) -> u64 {
    let account = shard.query_rows(&format!(
        "SELECT account_id FROM game_character WHERE guid = {CHARACTER}"
    ))[0]["account_id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
            race,
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

/// A realm whose festival mails its Humans a letter with a blade. Besides the seeded Human in the
/// world it holds an offline Human, whose guid it returns, and an offline Orc.
fn festival_mail_realm(name: &str) -> (Standalone, u64) {
    let (shard, _) = realm(name);
    let offline_human = offline_character(&shard, "Reveler", HUMAN);
    offline_character(&shard, "Grunt", ORC);
    shard.insert_row(
        "game_mail_template",
        &[
            ("id", &FESTIVAL_MAIL_TEMPLATE),
            ("body", &"The festival has begun, $n."),
        ],
    );
    shard.insert_row(
        "game_mail_loot",
        &[
            ("mail_template_id", &FESTIVAL_MAIL_TEMPLATE),
            ("chance_bp", &10_000u32),
            ("min_count", &1u32),
            ("item_entry", &FIXTURE_BLADE),
            ("count", &1u32),
        ],
    );
    shard.insert_row(
        "game_event_mail",
        &[
            ("id", &1u64),
            ("event_entry", &FESTIVAL),
            ("race_mask", &HUMAN_RACE_MASK),
            ("quest_entry", &0u32),
            ("mail_template_id", &FESTIVAL_MAIL_TEMPLATE),
            ("sender_entry", &TEST_WOLF_ENTRY),
        ],
    );
    (shard, offline_human)
}

/// The recipients of every festival letter, one entry per letter.
fn festival_mail(shard: &Standalone) -> Vec<u64> {
    let mut recipients: Vec<u64> = shard
        .query_rows(&format!(
            "SELECT recipient_guid FROM game_mail WHERE mail_template_id = {FESTIVAL_MAIL_TEMPLATE}"
        ))
        .iter()
        .map(|row| number(row, "recipient_guid"))
        .collect();
    recipients.sort_unstable();
    recipients
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_start_mails_each_character_of_its_races_once() {
    let (shard, offline_human) = festival_mail_realm("game-event-mail-start");
    festival(&shard, VIRTUAL_START_SECS + 30, 10, Kind::Calendar);
    settle(&shard);
    assert!(
        festival_mail(&shard).is_empty(),
        "the festival has not begun"
    );

    shard.assert_call("debug_advance_roll_batch", &["1200"]);

    assert_eq!(
        festival_mail(&shard),
        [CHARACTER, offline_human],
        "both Humans get the letter, online or not, and the Orc none"
    );
    let letter = &shard.query_rows(&format!(
        "SELECT sender_kind, sender_entry, check_flags, item_entry, item_stack_count, \
         deliver_micros FROM game_mail WHERE mail_template_id = {FESTIVAL_MAIL_TEMPLATE}"
    ))[0];
    let (sender_entry, item_entry) = (TEST_WOLF_ENTRY.to_string(), FIXTURE_BLADE.to_string());
    assert_eq!(
        [
            "sender_kind",
            "sender_entry",
            "check_flags",
            "item_entry",
            "item_stack_count",
            "deliver_micros",
        ]
        .map(|column| letter[column].as_str()),
        [
            MAIL_CREATURE,
            sender_entry.as_str(),
            MAIL_CHECK_MASK_RETURNED,
            item_entry.as_str(),
            "1",
            "0",
        ],
        "a creature letter from the sender that cannot be returned, with the template's item"
    );

    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    assert_eq!(
        festival_mail(&shard),
        [CHARACTER, offline_human],
        "the next pass of the running festival sends no second letter"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_mails_again_only_when_it_starts_again_after_a_stop() {
    let (shard, offline_human) = festival_mail_realm("game-event-mail-restart");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    settle(&shard);
    let once = [CHARACTER, offline_human];

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(festival_mail(&shard), once, "a running event mails once");

    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(festival_mail(&shard), once, "a stop sends no letter");

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(
        festival_mail(&shard),
        [CHARACTER, CHARACTER, offline_human, offline_human],
        "the next start mails again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disabled_event_mails_again_at_its_next_operator_start_after_a_clear() {
    let (shard, offline_human) = festival_mail_realm("game-event-mail-disabled");
    festival(&shard, VIRTUAL_START_SECS - 30, 10, Kind::Disabled);
    settle(&shard);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    shard.assert_call("debug_event_clear", &[&FESTIVAL.to_string()]);
    assert_eq!(
        festival_mail(&shard),
        [CHARACTER, offline_human],
        "the Operator start mails and the clear sends nothing"
    );

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(
        festival_mail(&shard),
        [CHARACTER, CHARACTER, offline_human, offline_human],
        "the clear stopped the event, so the next start mails again"
    );
}

const WHILE_FESTIVAL: u32 = 900_301;
const OUTSIDE_FESTIVAL: u32 = 900_302;

/// `WHILE_FESTIVAL` holds while the festival runs and `OUTSIDE_FESTIVAL`, reversed, while it does
/// not.
fn festival_conditions(shard: &Standalone) {
    let active_game_event = lyracore_shared::condition::ConditionKind::ActiveGameEvent.code();
    for (condition_id, flags) in [(WHILE_FESTIVAL, 0u8), (OUTSIDE_FESTIVAL, 1)] {
        shard.insert_row(
            "game_gossip_condition",
            &[
                ("condition_id", &condition_id),
                ("kind", &active_game_event),
                ("value_1", &FESTIVAL),
                ("value_2", &0u32),
                ("value_3", &0u32),
                ("value_4", &0u32),
                ("flags", &flags),
            ],
        );
    }
}

/// Two wolf loot rows on the festival: `JERKY` drops while it runs and `BLADE`, reversed, while it
/// does not; `group_id` 0 rolls each alone and 1 puts both in one group.
fn festival_loot(shard: &Standalone, group_id: u32) {
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    festival_conditions(shard);
    for (id, item_entry, condition_id) in [
        (900_201u64, FIXTURE_JERKY, WHILE_FESTIVAL),
        (900_202, FIXTURE_BLADE, OUTSIDE_FESTIVAL),
    ] {
        shard.insert_row(
            "game_creature_loot",
            &[
                ("id", &id),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &item_entry),
                ("chance_bp", &10_000u32),
                ("count", &1u32),
                ("group_id", &group_id),
                ("condition_id", &condition_id),
            ],
        );
    }
}

/// A fishing-shaped group: `JERKY` at 60% while the festival runs, and `BLADE` with no chance of
/// its own, which the import gave the 40% left.
fn festival_group_with_an_equal_chance_member(shard: &Standalone) {
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    festival_conditions(shard);
    shard.insert_rows(
        "game_creature_loot",
        &[
            &[
                ("id", &900_201u64),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &FIXTURE_JERKY),
                ("chance_bp", &6_000u32),
                ("count", &1u32),
                ("group_id", &1u32),
                ("condition_id", &WHILE_FESTIVAL),
            ],
            &[
                ("id", &900_202u64),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &FIXTURE_BLADE),
                ("chance_bp", &4_000u32),
                ("count", &1u32),
                ("group_id", &1u32),
                ("equal_chance", &true),
            ],
        ],
    );
}

fn loot_of_a_kill(shard: &Standalone, wolf: &str) -> Vec<u32> {
    shard.assert_call("debug_apply_damage", &[wolf, "1", &CHARACTER.to_string()]);
    shard.assert_call("debug_kill_creature", &[&CHARACTER.to_string(), wolf]);
    let mut items: Vec<u32> = shard
        .query_rows(&format!(
            "SELECT item_entry FROM game_corpse_loot WHERE corpse_guid = {wolf}"
        ))
        .iter()
        .map(|row| number(row, "item_entry"))
        .collect();
    items.sort_unstable();
    items
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn event_loot_drops_while_its_event_runs_and_reversed_loot_while_it_does_not() {
    let (shard, _) = realm("game-event-loot");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    festival_loot(&shard, 0);
    let wolves = wolves_beside(&shard, &CHARACTER.to_string(), &[3.0, 4.0]);

    // Ungrouped conditions apply when each looter views or takes a slot.
    // Both guaranteed candidates are stored before that check.
    let check = |wolf: &str, allowed: u32| {
        assert_eq!(loot_of_a_kill(&shard, wolf), [FIXTURE_BLADE, FIXTURE_JERKY]);
        let slots = shard.query_rows(&format!(
            "SELECT slot, item_entry FROM game_corpse_loot WHERE corpse_guid = {wolf}"
        ));
        for row in slots {
            let args = &["1", wolf, row["slot"].as_str()];
            if number::<u32>(&row, "item_entry") == allowed {
                shard.assert_call("debug_take_loot", args);
            } else {
                refused(&shard, "debug_take_loot", args, "loot:item_unavailable");
            }
        }
    };
    check(&wolves[0], FIXTURE_BLADE);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    check(&wolves[1], FIXTURE_JERKY);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_grouped_explicit_member_whose_event_condition_fails_is_skipped_for_the_next_member() {
    let (shard, _) = realm("game-event-loot-group");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    festival_loot(&shard, 1);
    let wolves = wolves_beside(&shard, &CHARACTER.to_string(), &[3.0, 4.0]);

    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(loot_of_a_kill(&shard, &wolves[0]), [FIXTURE_JERKY]);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(loot_of_a_kill(&shard, &wolves[1]), [FIXTURE_BLADE]);
}

fn faction_of_a_spawned_wolf(shard: &Standalone) -> String {
    let wolf = &wolves_beside(shard, &CHARACTER.to_string(), &[3.0])[0];
    shard.query_rows(&format!(
        "SELECT faction_template FROM game_world_entity WHERE guid = {wolf}"
    ))[0]["faction_template"]
        .clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_eventai_rule_on_a_game_event_runs_only_while_the_event_runs() {
    let (shard, _) = realm("game-event-eventai");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    let rules =
        format!("1,spawn,100,4294967295,once,lists:0:1:,script:0:0:event.{FESTIVAL},faction:35");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[
            &serde_json::to_string(&lyracore_shared::eventai::encode_definition(
                &format!("entry:{TEST_WOLF_ENTRY}"),
                &rules,
            ))
            .unwrap(),
        ],
    );

    assert_ne!(faction_of_a_spawned_wolf(&shard), "35");
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    assert_eq!(faction_of_a_spawned_wolf(&shard), "35");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equal_chance_member_takes_the_whole_rest_of_its_group_while_an_event_member_fails() {
    let (shard, _) = realm("game-event-loot-equal-chance");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    festival_group_with_an_equal_chance_member(&shard);
    let wolves = wolves_beside(&shard, &CHARACTER.to_string(), &[3.0, 4.0, 5.0, 6.0]);

    for wolf in &wolves {
        assert_eq!(loot_of_a_kill(&shard, wolf), [FIXTURE_BLADE]);
    }
}

/// A mail realm holding four Humans, the seeded Character first, and an Orc.
fn crowded_festival_realm(name: &str) -> (Standalone, Vec<u64>) {
    let (shard, offline_human) = festival_mail_realm(name);
    let humans = vec![
        CHARACTER,
        offline_human,
        offline_character(&shard, "Dancer", HUMAN),
        offline_character(&shard, "Juggler", HUMAN),
    ];
    (shard, humans)
}

fn sorted(mut guids: Vec<u64>) -> Vec<u64> {
    guids.sort_unstable();
    guids
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_event_start_mails_its_recipients_over_several_passes_each_once() {
    let (shard, humans) = crowded_festival_realm("game-event-mail-batches");
    festival(&shard, VIRTUAL_START_SECS + 86_400, 1, Kind::Calendar);
    shard.insert_row(
        "game_event_override",
        &[("event_entry", &FESTIVAL), ("running", &true)],
    );

    for sent in 1..=humans.len() {
        shard.assert_call("debug_run_game_event_pass", &["1"]);
        if sent == 1 {
            offline_character(&shard, "Latecomer", HUMAN);
        }
        let mailed = festival_mail(&shard);
        assert_eq!(
            mailed.len(),
            sent,
            "a pass with room for one letter sends one"
        );
        let mut distinct = mailed.clone();
        distinct.dedup();
        assert_eq!(distinct, mailed, "no Character is mailed twice");
    }
    assert_eq!(
        festival_mail(&shard),
        sorted(humans.clone()),
        "every Human of the start is mailed; the Orc and the Human created after it are not"
    );

    shard.assert_call("debug_run_game_event_pass", &["1"]);
    assert_eq!(
        festival_mail(&shard),
        sorted(humans),
        "a finished mailing sends nothing on the next pass"
    );
    assert!(
        shard
            .query_rows("SELECT mailing_id FROM game_event_mailing")
            .is_empty(),
        "a finished mailing leaves the queue"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stop_part_way_through_a_mailing_leaves_the_rest_of_its_letters_to_go() {
    let (shard, humans) = crowded_festival_realm("game-event-mail-stop");
    festival(&shard, VIRTUAL_START_SECS + 30, 10, Kind::Calendar);
    shard.assert_call("debug_clear_schedule", &["game_event_schedule"]);
    shard.assert_call("debug_advance_roll_batch", &["1200"]);

    shard.assert_call("debug_run_game_event_pass", &["1"]);
    assert_eq!(festival_mail(&shard).len(), 1, "the start sends one letter");

    shard.insert_row(
        "game_event_override",
        &[("event_entry", &FESTIVAL), ("running", &false)],
    );
    shard.assert_call("debug_run_game_event_pass", &["1"]);
    assert_eq!(
        festival_mail(&shard).len(),
        2,
        "the stop does not cancel the mailing"
    );

    shard.assert_call("debug_run_game_event_pass", &["500"]);
    assert_eq!(
        festival_mail(&shard),
        sorted(humans),
        "the rest of the Humans get their letter, once"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn restarting_a_pool_reserves_its_dead_member_until_the_original_respawn() {
    let (shard, at) = realm("game-event-pool-saved-death");
    festival(&shard, VIRTUAL_START_SECS - 30, 1, Kind::Scripted);
    for low in [FIRST_POOL_WOLF, SECOND_POOL_WOLF] {
        link(&shard, wolf_guid(low), false);
    }
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [true, false]);
    shard.assert_call(
        "debug_kill_creature",
        &[
            &CHARACTER.to_string(),
            &wolf_guid(FIRST_POOL_WOLF).to_string(),
        ],
    );
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    favour_second_pool_wolf(&shard);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(pool_wolves(&shard), [false, false]);
    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    assert_eq!(pool_wolves(&shard), [true, false]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_running_instance_rolls_event_creatures_and_replaces_an_excluded_member() {
    let (shard, at) = realm("game-event-instance-creature-pool");
    scripted_event(&shard, FESTIVAL);
    let exclusion = FESTIVAL + 1;
    scripted_event(&shard, exclusion);
    let first = wolf_guid(FIRST_POOL_WOLF);
    let second = wolf_guid(SECOND_POOL_WOLF);
    link(&shard, first, false);
    link(&shard, second, false);
    shard.insert_row(
        "game_event_link",
        &[
            ("link_id", &exclusion),
            ("spawn_guid", &first),
            ("event_entry", &exclusion),
            ("while_inactive", &true),
        ],
    );
    wolf_pool(
        &shard,
        &at,
        &[(FIRST_POOL_WOLF, ALWAYS), (SECOND_POOL_WOLF, OTHERWISE)],
    );
    shard.assert_call("debug_create_fixture_instance", &[&CHARACTER.to_string()]);
    let run: u64 = number(
        &shard.query_rows(&format!(
            "SELECT instance_id FROM game_world_entity WHERE guid = {CHARACTER}"
        ))[0],
        "instance_id",
    );
    assert_ne!(run, 0);
    let wolves = || {
        [first, second].map(|source| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE source_guid = {source} AND instance_id = {run}"
        )).iter().any(|row| in_world(&shard, number(row, "guid")))
    })
    };
    assert_eq!(wolves(), [false, false]);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(wolves(), [true, false]);
    shard.assert_call("debug_event_start", &[&exclusion.to_string()]);
    settle(&shard);
    assert_eq!(wolves(), [false, true]);
    shard.assert_call("debug_event_stop", &[&FESTIVAL.to_string()]);
    assert_eq!(wolves(), [false, false]);
    shard.assert_call("debug_event_stop", &[&exclusion.to_string()]);
    favour_second_pool_wolf(&shard);
    shard.assert_call("debug_event_start", &[&FESTIVAL.to_string()]);
    settle(&shard);
    assert_eq!(wolves(), [false, true]);
}
