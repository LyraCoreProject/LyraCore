//! The fixture build fails a pass that differs from a full read: `module/src/aoi/audit.rs`.

use std::collections::BTreeSet;

use lyracore_package_delta::fixture_ids::{TEST_WOLF_ELDER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_TRANSFORM, E_ADD_FARSIGHT, P_ENTRY, T_GROUND_AREA_AT_CASTER, T_SELF,
};
use serde_json::json;

use super::fan_out::character;
use super::support::{actor, number, position, Standalone};

const STEALTH: u32 = 1784;
const TRANSFORM: u32 = 5_150_303;
const FAR_SIGHT: u32 = 5_150_304;
/// Two 0.389-yard radii past 100 yards.
const EDGE_YD: f32 = 100.8;

struct World {
    shard: Standalone,
}

impl World {
    fn new(name: &str) -> Self {
        Self::on(Standalone::start(name))
    }

    fn on(mut shard: Standalone) -> Self {
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call("debug_seed_scenario_fixtures", &[]);
        Self { shard }
    }

    fn viewer(&self, name: &str, x: f32, y: f32) -> u64 {
        let guid = character(&self.shard, name, 1, 1, 0);
        self.enter(guid);
        self.step(guid, x, y);
        guid
    }

    fn enter(&self, guid: u64) {
        let guid = guid.to_string();
        self.shard
            .assert_call("debug_spawn_player_entity", &[&guid]);
        self.shard
            .assert_call("debug_register_aoi_viewer", &[&guid]);
    }

    fn step(&self, guid: u64, x: f32, y: f32) {
        let [guid, x, y] = [guid.to_string(), x.to_string(), y.to_string()];
        self.shard
            .assert_call("debug_teleport", &[&guid, "0", &x, &y, "0", "0"]);
    }

    fn walk(&self, walker: u64, xs: impl IntoIterator<Item = i32>, y: f32) {
        for x in xs {
            self.step(walker, x as f32, y);
        }
    }

    /// Turns on the spot, by the clock of the client.
    fn turn(&self, guid: u64, facing: f32, time_ms: u32) {
        let (x, y) = self.at(guid);
        let opcode = lyracore_shared::opcodes::movement::MSG_MOVE_SET_FACING;
        let place = [x, y, 0., facing].map(|value| value.to_string());
        let [x, y, z, facing] = place.each_ref().map(String::as_str);
        let [actor, opcode, time] = [actor(guid), opcode.to_string(), time_ms.to_string()];
        self.shard.assert_call(
            "gw_movement_update",
            &[&actor, &opcode, "[0,0,0,0]", x, y, z, facing, &time],
        );
    }

    fn wolves(&self) -> BTreeSet<u64> {
        let wolves = self.shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ));
        wolves.iter().map(|row| number(row, "guid")).collect()
    }

    /// A creature that nothing moves but the test.
    fn wolf(&self, beside: u64, ahead: &str) -> u64 {
        // An Instance has copies of the wolves of its map.
        let others = self.wolves();
        let beside = beside.to_string();
        self.shard.assert_call(
            "debug_spawn_at_feet",
            &[&beside, &TEST_WOLF_ENTRY.to_string(), ahead],
        );
        let mut wolves = self.wolves().into_iter();
        let wolf = wolves.find(|guid| !others.contains(guid));
        let wolf = wolf.expect("the spawned wolf must exist");
        self.shard.assert_sql(&format!(
            "DELETE FROM game_creature_spawn WHERE guid = {wolf}"
        ));
        wolf
    }

    /// A GameObject at the middle of map 0.
    fn object(&self) -> u64 {
        let place = ["0"; 11];
        let args: Vec<_> = std::iter::once("509001").chain(place).collect();
        self.shard.assert_call("debug_spawn_gameobject", &args);
        let query = "SELECT guid FROM game_gameobject WHERE template_entry = 509001";
        number(&self.shard.query_rows(query)[0], "guid")
    }

    fn sees(&self, viewer: u64, subject: u64) -> bool {
        let query = format!(
            "SELECT id FROM game_aoi_grant WHERE viewer_guid = {viewer} AND entity_guid = {subject}"
        );
        !self.shard.query_rows(&query).is_empty()
    }

    fn at(&self, guid: u64) -> (f32, f32) {
        let query = format!("SELECT x, y, z FROM game_world_entity WHERE guid = {guid}");
        let (x, y, _) = position(&self.shard.query_rows(&query)[0]);
        (x, y)
    }

    fn spell(&self, spell: u32, kind: u8, target: u8, entry: u32) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Sight fixture"),
                ("gcd_ms", &0),
                ("duration_ms", &600_000),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("effect_index", &0),
                ("kind", &kind),
                ("target", &target),
                ("p_0", &entry),
                ("p_0_kind", &P_ENTRY),
            ],
        );
    }

    fn cast(&self, caster: u64, spell: u32) {
        self.shard.assert_call(
            "debug_force_cast",
            &[&caster.to_string(), &spell.to_string()],
        );
    }
}

struct Dice(u32);

impl Dice {
    fn roll(&mut self, low: f32, high: f32) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        low + (high - low) * (self.0 >> 8) as f32 / (1 << 24) as f32
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn viewers_that_walk_in_turn_beside_a_walking_creature_keep_exact_grants() {
    let world = World::new("aoi-walk-turns");
    let middle = world.viewer("Middle", 0., 0.);
    let wolf = world.wolf(middle, "60");
    let walkers = ["East", "West", "Sneak"].map(|name| world.viewer(name, 0., 100.));
    world.cast(walkers[2], STEALTH);
    let mut places: [(f32, f32); 3] = [(98., 4.), (-98., 4.), (60., 78.)];
    let mut dice = Dice(11);
    let mut changes = 0;
    let mut before = walkers.map(|walker| world.sees(walker, middle));
    for round in 0..40 {
        if round % 10 == 0 {
            let [x, y] = [["-60", "20"], ["60", "-20"]][round / 10 % 2];
            world.shard.assert_call(
                "debug_encounter_move",
                &[&wolf.to_string(), x, y, "0", "false"],
            );
        }
        for (walker, (x, y)) in walkers.iter().zip(&mut places) {
            // Back towards the edge of the sight of the Character in the middle.
            let inward = if x.hypot(*y) > 100. { -1. } else { 1. };
            *x += inward * x.signum() * dice.roll(0., 5.);
            *y += dice.roll(-4., 4.);
            world.step(*walker, *x, *y);
        }
        world.step(middle, dice.roll(-2., 2.), dice.roll(-2., 2.));
        let now = walkers.map(|walker| world.sees(walker, middle));
        changes += now.iter().zip(&before).filter(|(a, b)| a != b).count();
        before = now;
    }
    assert!(changes > 5, "only {changes} pairs changed at the edge");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_stops_halfway_through_its_leg_is_judged_where_it_stands() {
    let world = World::new("aoi-walk-leg-stop");
    let viewer = world.viewer("Watcher", 0., 0.);
    let wolf = world.wolf(viewer, "92");
    world.walk(viewer, [1, 0], 0.);
    assert!(world.sees(viewer, wolf));
    let wolf_id = wolf.to_string();
    world.shard.assert_call(
        "debug_encounter_move",
        &[&wolf_id, "160", "0", "0", "false"],
    );
    // The last scan before the stop holds the whole leg, which crosses the edge.
    world.walk(viewer, [1, 0], 0.);
    world
        .shard
        .assert_call("debug_set_health", &[&wolf_id, "0"]);
    world.walk(viewer, [-4, 0], 0.);
    let (x, _) = world.at(wolf);
    assert!(x < 150., "the wolf must stop before the end, not at {x}");
    assert_eq!(world.sees(viewer, wolf), x < EDGE_YD);
    world.walk(viewer, [8, 16, 24], 0.);
    assert!(world.sees(viewer, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_call_leaves_no_trace_in_the_next_step() {
    let world = World::new("aoi-walk-failed-call");
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 20., 0.);
    world.walk(viewer, [1, 0], 0.);
    // Each write moves a Character by 90 yards and scans before the call fails.
    for (camera, moved) in [(viewer, viewer), (viewer, other), (other, viewer)] {
        let [camera, moved] = [camera, moved].map(|guid| guid.to_string());
        let args = [&camera, &moved, "move", "true", "true"];
        let output = world.shard.call("debug_write_between_scans", &args);
        assert!(String::from_utf8_lossy(&output.stderr).contains("failed as asked"));
        world.step(viewer, 1., 0.);
        world.step(other, 21., 0.);
        assert!(world.sees(viewer, other) && world.sees(other, viewer));
        world.step(viewer, 0., 0.);
        world.step(other, 20., 0.);
    }
    // In sight from where the failed call had brought the viewer, and from the next step.
    world.step(other, 102., 0.);
    world.step(viewer, 0., 0.);
    assert!(!world.sees(viewer, other));
    let viewer_id = viewer.to_string();
    let args = [&viewer_id, &viewer_id, "move", "true", "true"];
    let output = world.shard.call("debug_write_between_scans", &args);
    assert!(String::from_utf8_lossy(&output.stderr).contains("failed as asked"));
    world.step(viewer, 2., 0.);
    assert!(world.sees(viewer, other) && world.sees(other, viewer));
}

/// The rules can write in this call before their tables have watchers again.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_first_call_after_an_edit_leaves_a_unit_hidden() {
    let world = World::new("aoi-walk-failed-first-call");
    let viewer = world.viewer("Watcher", 0., 0.);
    let wolf = world.wolf(viewer, "40");
    let bystander = world.viewer("Bystander", 60., 0.);
    // The ghost Aura is a copy of one that hides.
    world.cast(bystander, STEALTH);
    let [camera, hidden] = [bystander, wolf].map(|guid| guid.to_string());
    // The last call that wrote an Aura is not about the wolf.
    for unit in [&hidden, &camera] {
        let args = [&camera, unit, "veil", "false", "false"];
        world.shard.assert_call("debug_write_between_scans", &args);
    }
    world.walk(viewer, [1, 0], 0.);
    assert!(!world.sees(viewer, wolf));
    world.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = 1 WHERE guid = {viewer}"
    ));
    let args = [&camera, &hidden, "unveil", "false", "true"];
    let output = world.shard.call("debug_write_between_scans", &args);
    assert!(String::from_utf8_lossy(&output.stderr).contains("failed as asked"));
    world.walk(viewer, [1, 0], 0.);
    assert!(!world.sees(viewer, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_write_to_a_table_of_the_special_word_makes_its_character_unsure() {
    let world = World::new("aoi-walk-special-word");
    // The tables have watchers from the first scan on.
    let viewer = world.viewer("Watcher", 0., 0.);
    world.step(viewer, 1., 0.);
    world.shard.assert_call("debug_probe_special_word", &[]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_import_hides_an_object_with_its_own_sight_range() {
    let world = World::new("aoi-walk-far-object");
    let object = world.object();
    world.shard.insert_row(
        "game_gameobject_sight",
        &[("go_guid", &object), ("map_id", &0), ("distance_yd", &200)],
    );
    let viewer = world.viewer("Watcher", 130., 0.);
    world.walk(viewer, [131, 130], 0.);
    assert!(world.sees(viewer, object));
    let server_only = (509_001u32, true, 0u32);
    world.shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_visibility",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![server_only]).unwrap(),
    );
    world.walk(viewer, [131], 0.);
    assert!(!world.sees(viewer, object));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walker_asks_again_about_a_unit_that_lost_what_hid_it() {
    let world = World::new("aoi-walk-unveil");
    let viewer = world.viewer("Watcher", 0., 0.);
    let wolf = world.wolf(viewer, "40");
    let bystander = world.viewer("Bystander", 60., 0.);
    // The ghost Aura is a copy of one that hides.
    world.cast(bystander, STEALTH);
    for (write, seen) in [("veil", false), ("unveil", true)] {
        let args = [
            &bystander.to_string(),
            &wolf.to_string(),
            write,
            "false",
            "false",
        ];
        world.shard.assert_call("debug_write_between_scans", &args);
        world.walk(viewer, [1, 0], 0.);
        assert_eq!(world.sees(viewer, wolf), seen, "after {write}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_login_sees_the_units_that_stood_there_before() {
    let world = World::new("aoi-walk-login");
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 20., 0.);
    world.walk(viewer, [1, 0], 0.);
    world
        .shard
        .assert_call("debug_logout_character", &[&viewer.to_string()]);
    world.enter(viewer);
    assert!(world.sees(viewer, other) && world.sees(other, viewer));
    world.walk(viewer, [1, 0], 0.);
    assert!(world.sees(viewer, other) && world.sees(other, viewer));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_leaves_no_unit_and_no_object_behind() {
    let world = World::new("aoi-walk-teleport");
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 20., 0.);
    let object = world.object();
    world.walk(viewer, [1, 0], 0.);
    assert!(world.sees(viewer, other) && world.sees(viewer, object));
    world.step(viewer, 2_000., 0.);
    assert!(!world.sees(viewer, other) && !world.sees(viewer, object));
    assert!(!world.sees(other, viewer));
    world.step(viewer, 0., 0.);
    assert!(world.sees(viewer, other) && world.sees(viewer, object));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walk_finds_and_loses_a_character_in_stealth() {
    let world = World::new("aoi-walk-stealth");
    let sneak = world.viewer("Sneak", 0., 0.);
    world.cast(sneak, STEALTH);
    let viewer = world.viewer("Watcher", 40., 0.);
    assert!(!world.sees(viewer, sneak));
    world.walk(viewer, (0..40).rev().step_by(3), 0.);
    assert!(world.sees(viewer, sneak), "nobody hides at one yard");
    world.walk(viewer, (1..40).step_by(3), 0.);
    assert!(!world.sees(viewer, sneak));
    // The walk of the hidden one itself.
    world.walk(sneak, (0..37).step_by(3), 0.);
    assert!(world.sees(viewer, sneak));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_sees_a_character_only_near_its_corpse_until_it_revives() {
    let world = World::new("aoi-walk-ghost");
    super::support::instance::insert_ghost_spell(&world.shard);
    let ghost = world.viewer("Ghost", 0., 0.);
    let walker = world.viewer("Walker", 60., 0.);
    world.walk(ghost, [1, 0], 0.);
    let id = ghost.to_string();
    world.shard.assert_call("debug_set_health", &[&id, "0"]);
    world.shard.assert_call("debug_repop", &[&id]);
    world.walk(ghost, (15..=60).step_by(15), 0.);
    assert!(world.sees(ghost, walker) && !world.sees(walker, ghost));
    world.walk(walker, (75..=120).step_by(5), 0.);
    assert!(!world.sees(ghost, walker), "the corpse is 120 yards away");
    world.walk(walker, (60..120).rev().step_by(5), 0.);
    assert!(world.sees(ghost, walker) && !world.sees(walker, ghost));
    world.walk(walker, (64..=119).step_by(5), 0.);
    assert!(!world.sees(ghost, walker));
    world.shard.assert_call("debug_spirit_healer_res", &[&id]);
    world.walk(ghost, [59, 60], 0.);
    assert!(world.sees(ghost, walker) && world.sees(walker, ghost));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gm_that_walks_sees_the_hidden_only_in_gm_mode() {
    let world = World::new("aoi-walk-gm");
    let sneak = world.viewer("Sneak", 0., 0.);
    world.cast(sneak, STEALTH);
    let gm = character(&world.shard, "Master", 1, 1, 60);
    world
        .shard
        .assert_call("set_gm_level", &["\"MASTER\"", "3"]);
    let mut session = super::support::enter_test_character(&world.shard, gm);
    world.walk(gm, [61, 60], 0.);
    assert!(!world.sees(gm, sneak));
    for (command, sees) in [(".gm on", true), (".gm off", false)] {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        body.extend(command.as_bytes());
        body.push(0);
        session
            .call("native_world_receive", json!([0x0095u32, body]))
            .unwrap();
        world.walk(gm, [61, 60], 0.);
        assert_eq!(world.sees(gm, sneak), sees, "after {command}");
        world.walk(sneak, [1, 0], 0.);
        assert_eq!(world.sees(gm, sneak), sees, "after {command}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walker_crosses_the_sight_of_an_eye_away_from_its_body() {
    let world = World::new("aoi-walk-remote-eye");
    world.spell(FAR_SIGHT, E_ADD_FARSIGHT, T_GROUND_AREA_AT_CASTER, 0);
    let seer = world.viewer("Seer", 0., 0.);
    let walker = world.viewer("Walker", -90., 0.);
    world.shard.assert_call(
        "debug_spawn_ground_area",
        &[&seer.to_string(), &FAR_SIGHT.to_string()],
    );
    world.walk(seer, (15..=60).step_by(15), 0.);
    world.walk(walker, [-91, -90], 0.);
    assert!(world.sees(seer, walker) && !world.sees(walker, seer));
    world.walk(walker, (90..=110).step_by(4).map(|x: i32| -x), 0.);
    assert!(!world.sees(seer, walker));
    world.walk(walker, (90..=110).rev().step_by(4).map(|x: i32| -x), 0.);
    assert!(world.sees(seer, walker));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_grows_sees_and_is_seen_from_farther_away() {
    const WIDE_DISPLAY: u32 = 5_150_500;
    let world = World::new("aoi-walk-growth");
    world.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET display_id = {WIDE_DISPLAY}, scale = 1.0 \
         WHERE entry = {TEST_WOLF_ELDER_ENTRY}"
    ));
    world.shard.insert_row(
        "game_display_combat_reach",
        &[
            ("display_id", &WIDE_DISPLAY),
            ("combat_reach", &12.),
            ("display_scale", &1.),
            ("bounding_radius", &12.),
        ],
    );
    world.spell(TRANSFORM, A_TRANSFORM, T_SELF, TEST_WOLF_ELDER_ENTRY);
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 106., 0.);
    world.walk(viewer, [1, 0], 0.);
    assert!(!world.sees(viewer, other) && !world.sees(other, viewer));
    world.cast(viewer, TRANSFORM);
    world.walk(viewer, [1, 0], 0.);
    assert!(world.sees(viewer, other) && world.sees(other, viewer));
    world.shard.assert_call(
        "debug_shed_spell_auras",
        &[&viewer.to_string(), &TRANSFORM.to_string()],
    );
    world.walk(viewer, [1, 0], 0.);
    assert!(!world.sees(viewer, other) && !world.sees(other, viewer));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_is_teleported_off_its_leg_leaves_the_sight_of_a_walker() {
    let world = World::new("aoi-walk-leg-teleport");
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 20., 0.);
    world.walk(viewer, [1, 0], 0.);
    // The teleport reads sight while the leg still holds the Character near.
    world.shard.assert_call(
        "debug_creature_path",
        &[&other.to_string(), "60", "0", "0", "false"],
    );
    world.step(other, 175., 0.);
    world.walk(viewer, [5], 0.);
    assert!(!world.sees(viewer, other) && !world.sees(other, viewer));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_turn_between_two_steps_hides_no_change_from_the_second() {
    let world = World::new("aoi-walk-turn-between");
    let viewer = world.viewer("Watcher", 0., 0.);
    let other = world.viewer("Other", 20., 0.);
    world.walk(viewer, [1, 0], 0.);
    // The teleport reads sight before it ends the leg, so no pass asks about the end of it.
    world.shard.assert_call(
        "debug_creature_path",
        &[&other.to_string(), "60", "0", "0", "false"],
    );
    world.step(other, 175., 0.);
    world.turn(viewer, 1., 100);
    world.walk(viewer, [5], 0.);
    assert!(!world.sees(viewer, other) && !world.sees(other, viewer));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walker_does_not_find_a_huge_unit_beyond_the_cells_around_it() {
    const HUGE_DISPLAY: u32 = 5_150_501;
    let world = World::new("aoi-walk-huge-unit");
    world.shard.insert_row(
        "game_creature_display",
        &[
            ("id", &HUGE_DISPLAY),
            ("display_id", &HUGE_DISPLAY),
            ("scale", &1.),
            ("bounding_radius", &80.),
        ],
    );
    let giant_beside = world.viewer("Beside", 175., 0.);
    let giant = world.wolf(giant_beside, "0");
    world.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET display_id = {HUGE_DISPLAY}, scale_x = 1.0 WHERE guid = {giant}"
    ));
    let viewer = world.viewer("Watcher", 0., 0.);
    for (xs, sees) in [([1, 0], false), ([15, 20], true), ([1, 0], false)] {
        world.walk(viewer, xs, 0.);
        assert_eq!(world.sees(viewer, giant), sees, "at {xs:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_with_a_sight_range_of_its_own_enters_and_leaves_at_that_range() {
    let world = World::new("aoi-walk-far-unit");
    let viewer = world.viewer("Watcher", 0., 0.);
    let giant = world.wolf(viewer, "0");
    world.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET visibility_milliyards = 400000 WHERE guid = {giant}"
    ));
    for (xs, sees) in [([396, 398], true), ([408, 410], false), ([399, 397], true)] {
        world.walk(viewer, xs, 0.);
        assert_eq!(world.sees(viewer, giant), sees, "at {xs:?}");
        world.walk(viewer, [xs[1] - 1, xs[1]], 0.);
        assert_eq!(world.sees(viewer, giant), sees, "at {xs:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_object_that_appears_between_two_steps_is_in_sight_after_the_second() {
    let world = World::new("aoi-walk-object");
    let viewer = world.viewer("Watcher", 96., 0.);
    world.walk(viewer, [95, 96], 0.);
    let object = world.object();
    // A held object stays ten yards longer than a new one takes to appear.
    for (x, sees) in [
        (99, true),
        (103, true),
        (109, true),
        (112, false),
        (103, false),
        (99, true),
    ] {
        world.walk(viewer, [x], 0.);
        assert_eq!(world.sees(viewer, object), sees, "at {x} yards");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_of_a_closed_instance_is_met_by_nobody() {
    let world = World::new("aoi-walk-instance");
    let [outside, inside] = ["Outside", "Inside"].map(|name| world.viewer(name, 0., 0.));
    let guid = inside.to_string();
    for turn in 0..2 {
        world
            .shard
            .assert_call("debug_create_fixture_instance", &[&guid]);
        let wolf = world.wolf(inside, "20");
        let query = format!("SELECT instance_id FROM game_world_entity WHERE guid = {wolf}");
        let run = world.shard.query_rows(&query)[0]["instance_id"].clone();
        assert_ne!(run, "0");
        assert!(world.sees(inside, wolf), "in run {turn}");
        world.walk(outside, [1, 2], 0.);
        assert!(!world.sees(outside, wolf) && !world.sees(outside, inside));
        world
            .shard
            .assert_call("debug_enter_instance", &[&guid, "0"]);
        assert!(world.sees(inside, outside) && !world.sees(inside, wolf));
        world.shard.assert_call("debug_reap_instance", &[&run]);
        world.walk(inside, [1, 2], 0.);
        world.walk(outside, [1, 2], 0.);
        assert!(!world.sees(inside, wolf) && !world.sees(outside, wolf));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_change_of_map_leaves_every_unit_behind_and_the_way_back_finds_them() {
    let world = World::new("aoi-walk-map");
    let [stays, leaves] = ["Stays", "Leaves"].map(|name| world.viewer(name, 0., 0.));
    let wolf = world.wolf(stays, "20");
    assert!(world.sees(leaves, wolf) && world.sees(stays, leaves));
    let guid = leaves.to_string();
    world
        .shard
        .assert_call("debug_teleport", &[&guid, "1", "0", "0", "0", "0"]);
    world.walk(stays, [1, 2], 0.);
    assert!(!world.sees(leaves, wolf) && !world.sees(stays, leaves));
    world.walk(leaves, [3, 2], 0.);
    assert!(world.sees(leaves, wolf) && world.sees(stays, leaves));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_that_starts_again_knows_the_rows_that_it_kept() {
    let mut world = World::on(Standalone::start_persistent("aoi-walk-restart"));
    let object = world.object();
    let viewer = world.viewer("Watcher", 96., 0.);
    world.walk(viewer, [95, 96], 0.);
    assert!(world.sees(viewer, object));
    world.shard.restart_persistent();
    world.shard.start_shard_again();
    world.enter(viewer);
    for (x, sees) in [(99, true), (109, true), (112, false), (99, true)] {
        world.walk(viewer, [x], 0.);
        assert_eq!(world.sees(viewer, object), sees, "at {x} yards");
    }
}
