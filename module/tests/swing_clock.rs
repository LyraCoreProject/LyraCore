mod support;

use std::cell::RefCell;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_test_support::ReducerConnection;
use serde_json::json;
use support::{event_rows, fence_subscription, number, subscribe_with_fence, Standalone};

const CMSG_ATTACKSWING: u32 = 0x141;
const CMSG_ATTACKSTOP: u32 = 0x142;
const WEAPON_DELAY_MS: u32 = 3_600;
// Five seconds of 200 ms steps, each four 50 ms ticks of the virtual clock.
const STEPS: u32 = 25;
const TICKS_PER_STEP: u32 = 4;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn resending_the_attack_request_keeps_the_swing_clock() {
    let fight = Fight::start("swing-clock-resend");
    let swings = fight.swings_while(|fight, _| fight.attack(fight.wolves[0]));
    assert_eq!(
        swings, 2,
        "vmangos Unit::Attack ignores the victim it already attacks: swings at 0 and 3.6 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stopping_and_starting_the_attack_keeps_the_swing_clock() {
    let fight = Fight::start("swing-clock-toggle");
    let swings = fight.swings_while(|fight, _| {
        fight.send(CMSG_ATTACKSTOP, Vec::new());
        fight.attack(fight.wolves[0]);
    });
    assert_eq!(
        swings, 2,
        "vmangos Unit::AttackStop leaves the attack timers running: swings at 0 and 3.6 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_to_another_target_keeps_the_main_hand_swing_clock() {
    let fight = Fight::start("swing-clock-switch");
    let swings = fight.swings_while(|fight, step| {
        let victim = if step < 5 { 0 } else { 1 };
        fight.attack(fight.wolves[victim]);
    });
    assert_eq!(
        swings, 2,
        "vmangos Unit::Attack restarts only the off hand at a new victim: swings at 0 and 3.6 s"
    );
}

struct Fight {
    shard: Standalone,
    connection: RefCell<ReducerConnection>,
    warrior: u64,
    wolves: [u64; 2],
}

impl Fight {
    /// A warrior with a 3.6 s blade faces two wolves in reach; nobody can die.
    fn start(name: &str) -> Self {
        let mut shard = Standalone::start(name);
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        shard.clear_schedule("game_creature_move_schedule");
        let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
        shard.assert_call(
            "provision_account",
            &["\"SWING\"", &credentials, &credentials],
        );
        let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'SWING'")[0]
            ["id"]
            .clone();
        shard.assert_call(
            "create_character",
            &[
                &account,
                "\"Swinger\"",
                "1",
                "1",
                "0",
                "0",
                "0",
                "0",
                "0",
                "0",
            ],
        );
        let warrior: u64 = number(
            &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Swinger'")[0],
            "guid",
        );
        shard.assert_sql(&format!(
            "DELETE FROM game_item_instance WHERE owner_guid = {warrior}"
        ));
        let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
        connection.call("native_world_open", json!([42])).unwrap();
        connection
            .call("debug_native_enter_world", json!([warrior]))
            .unwrap();

        shard.assert_sql(&format!(
            "UPDATE game_item_template SET delay_ms = {WEAPON_DELAY_MS} WHERE entry = {FIXTURE_BLADE}"
        ));
        shard.assert_call(
            "debug_equip_weapon",
            &[&warrior.to_string(), &FIXTURE_BLADE.to_string()],
        );
        for _ in 0..2 {
            shard.assert_call(
                "debug_spawn_at_feet",
                &[&warrior.to_string(), &TEST_WOLF_ENTRY.to_string(), "1"],
            );
        }
        let wolves: Vec<u64> = shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .iter()
            .map(|row| number(row, "guid"))
            .collect();
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = true WHERE entry = {TEST_WOLF_ENTRY}"
        ));
        let wolves = [wolves[0], wolves[1]];
        let at = &shard.query_rows(&format!(
            "SELECT x, y FROM game_world_entity WHERE guid = {warrior}"
        ))[0];
        for (wolf, side) in wolves.iter().zip([-0.5, 0.5]) {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET x = {}, y = {} WHERE guid = {wolf}",
                number::<f32>(at, "x") + 1.5,
                number::<f32>(at, "y") + side,
            ));
        }
        // Face +x, toward the wolves.
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = true, orientation = 0.0 WHERE guid = {warrior}"
        ));
        shard.assert_call(
            "debug_compute_swing",
            &[&warrior.to_string(), &wolves[0].to_string()],
        );
        assert_eq!(
            shard.query_rows("SELECT * FROM game_debug_readout WHERE key = 'swing'")[0]
                ["attack_time_ms"],
            WEAPON_DELAY_MS.to_string(),
            "the warrior swings the blade"
        );
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        Self {
            shard,
            connection: RefCell::new(connection),
            warrior,
            wolves,
        }
    }

    fn send(&self, opcode: u32, body: Vec<u8>) {
        let _ = self
            .connection
            .borrow_mut()
            .call("native_world_receive", json!([opcode, body]));
    }

    fn attack(&self, target: u64) {
        self.send(CMSG_ATTACKSWING, target.to_le_bytes().to_vec());
    }

    /// The warrior's swings over five seconds that begin with an attack on the first wolf and
    /// run `every_step` with the step's number each 200 ms.
    fn swings_while(&self, every_step: impl Fn(&Self, u32)) -> usize {
        let events = subscribe_with_fence(
            &self.shard,
            &[&format!(
                "SELECT * FROM game_combat_event_live WHERE attacker_guid = {}",
                self.warrior
            )],
        );
        self.attack(self.wolves[0]);
        for step in 0..STEPS {
            self.shard
                .assert_call("debug_advance_roll_batch", &[&TICKS_PER_STEP.to_string()]);
            every_step(self, step);
        }
        fence_subscription(&self.shard, &events);
        event_rows(&events, "game_combat_event_live").len()
    }
}
