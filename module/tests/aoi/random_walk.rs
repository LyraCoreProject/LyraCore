//! The fixture build also checks each AOI pass against a full read; see `module/src/aoi/audit.rs`.

use std::collections::BTreeSet;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;

use super::fan_out::character;
use super::support::{number, position, Standalone};

const STEALTH: u32 = 1784;
const STEPS: u32 = 120;
/// Two 0.389-yard radii past 100 yards, with the one-yard margin of a held Grant above it.
const SEEN_YD: f32 = 100.7;
const LOST_YD: f32 = 101.9;
/// The stored pose of a walking creature trails its leg by at most one firing.
const WALK_YD: f32 = 10.0;

struct Dice(u32);

impl Dice {
    fn roll(&mut self, low: f32, high: f32) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        low + (high - low) * (self.0 >> 8) as f32 / (1 << 24) as f32
    }
}

fn held(shard: &Standalone) -> BTreeSet<(u64, u64)> {
    shard
        .query_rows("SELECT viewer_guid, entity_guid FROM game_aoi_grant WHERE layer = 0")
        .iter()
        .map(|row| (number(row, "viewer_guid"), number(row, "entity_guid")))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn random_walks_across_cells_grant_exactly_the_units_in_sight() {
    let mut shard = Standalone::start("aoi-random-walk");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let players: Vec<u64> = ["Walker", "Runner", "Watcher", "Sneak"]
        .into_iter()
        .map(|name| character(&shard, name, 1, 1, 0))
        .collect();
    for guid in &players {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
        shard.assert_call("debug_register_aoi_viewer", &[&guid.to_string()]);
        teleport(&shard, *guid, 0.0, 110.0, 0.0);
    }
    let sneak = players[3];
    shard.assert_call(
        "debug_force_cast",
        &[&sneak.to_string(), &STEALTH.to_string()],
    );
    // The wolf keeps 60 yards from the players, so it never fights them.
    teleport(&shard, players[0], 0.0, 0.0, 0.0);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&players[0].to_string(), &TEST_WOLF_ENTRY.to_string(), "90"],
    );
    let wolf: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    // Without a spawn row the wolf has no home, so its idle passes leave the scripted legs alone.
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spawn WHERE guid = {wolf}"
    ));

    let mut dice = Dice(7);
    let mut before = held(&shard);
    let (mut entered, mut left, mut hidden) = (0, 0, 0);
    for step in 0..STEPS {
        if step % 15 == 0 {
            let x = if step % 30 == 0 { "-90" } else { "90" };
            shard.assert_call(
                "debug_encounter_move",
                &[&wolf.to_string(), x, "0", "0", "true"],
            );
        }
        let walker = players[step as usize % players.len()];
        teleport(
            &shard,
            walker,
            dice.roll(-130.0, 130.0),
            dice.roll(60.0, 170.0),
            dice.roll(0.0, 6.0),
        );
        let now = held(&shard);
        entered += now.difference(&before).count();
        left += before.difference(&now).count();
        let units = shard.query_rows("SELECT guid, x, y, z FROM game_world_entity");
        let at = |guid: u64| {
            let row = units
                .iter()
                .find(|row| number::<u64>(row, "guid") == guid)
                .unwrap_or_else(|| panic!("unit {guid} left the world"));
            position(row)
        };
        for &viewer in &players {
            assert!(now.contains(&(viewer, viewer)), "{viewer} lost itself");
            for subject in players.iter().copied().chain([wolf]) {
                if viewer == subject {
                    continue;
                }
                let ((vx, vy, _), (sx, sy, _)) = (at(viewer), at(subject));
                let distance = (vx - sx).hypot(vy - sy);
                let slack = if subject == wolf { WALK_YD } else { 0.0 };
                let sees = now.contains(&(viewer, subject));
                let pair = format!("step {step}: {viewer} sees {subject} at {distance} yd");
                if subject == sneak {
                    // Equal levels detect a stealthed Character within 9 yards.
                    if distance > 30.0 {
                        assert!(!sees, "{pair} through stealth");
                        hidden += usize::from(distance < SEEN_YD);
                    }
                } else if distance < SEEN_YD - slack {
                    assert!(sees, "{pair}: missing");
                } else if distance > LOST_YD + slack {
                    assert!(!sees, "{pair}: too far");
                }
            }
        }
        before = now;
    }
    assert!(
        entered > 20 && left > 20 && hidden > 20,
        "the walk must cross the edge both ways: {entered} entered, {left} left, {hidden} hidden"
    );
    let logs = shard.module_logs(5_000);
    let logs = String::from_utf8_lossy(&logs.stdout);
    let differences: Vec<_> = logs
        .lines()
        .filter(|line| line.contains("AOI AUDIT"))
        .collect();
    assert!(differences.is_empty(), "{differences:?}");
}

fn teleport(shard: &Standalone, guid: u64, x: f32, y: f32, o: f32) {
    let [guid, x, y, o] = [
        guid.to_string(),
        x.to_string(),
        y.to_string(),
        o.to_string(),
    ];
    shard.assert_call("debug_teleport", &[&guid, "0", &x, &y, "0", &o]);
}
