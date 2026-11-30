mod support;

use std::cell::{Cell, RefCell};
use std::io::Cursor;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_shared::constants::unit_flags;
use lyracore_shared::spell::taxonomy::CAST_FLAG_RANGED_AUTO_REPEAT;
use lyracore_test_support::{ReducerConnection, TableSubscription};
use serde_json::json;
use support::{event_rows, fence_subscription, number, subscribe_with_fence, Row, Standalone};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags,
    SpellCastTargets_SpellCastTargetFlags_Unit, CMSG_CAST_SPELL,
};
use wow_world_messages::Guid;

const CMSG_ATTACKSWING: u32 = 0x141;
const CMSG_ATTACKSTOP: u32 = 0x142;
const CMSG_CAST_SPELL_OPCODE: u32 = 0x12e;
const CLOCK_START_MICROS: i64 = 1_800_000_000_000_000;
const MAIN_HAND_MS: u64 = 3_600;
const STEP_MS: u64 = 200;
// A due swing fires on the next 100 ms melee tick.
const TICK_MS: u64 = 100;
const OFF_HAND_BLADE: u32 = 5_091_901;
const WAND: u32 = 5_091_902;
const SHOOT: u32 = 5019;
const MAIN_HAND_SLOT: &str = "15";
const RANGED_SLOT: u8 = 17;
const WAND_SUBCLASS: u8 = 19;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn resending_the_attack_request_keeps_the_swing_clock() {
    let fight = Fight::start("swing-clock-resend");
    let swings = fight.melee_swings_over(25, |fight, _| fight.attack(fight.near[0]));
    assert_eq!(
        swings.len(),
        2,
        "vmangos Unit::Attack ignores the victim it already attacks: swings at 0 and 3.6 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stopping_and_starting_the_attack_keeps_the_swing_clock() {
    let fight = Fight::start("swing-clock-toggle");
    let swings = fight.melee_swings_over(25, |fight, _| {
        fight.send(CMSG_ATTACKSTOP, Vec::new());
        fight.attack(fight.near[0]);
    });
    assert_eq!(
        swings.len(),
        2,
        "vmangos Unit::AttackStop leaves the attack timers running: swings at 0 and 3.6 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_to_another_target_keeps_the_main_hand_swing_clock() {
    let fight = Fight::start("swing-clock-switch");
    let swings = fight.melee_swings_over(25, |fight, step| {
        fight.attack(fight.near[usize::from(step >= 5)]);
    });
    assert_main_hand_kept(&swings);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_between_two_targets_every_step_keeps_the_main_hand_swing_clock() {
    let fight = Fight::start("swing-clock-alternate");
    let swings = fight.melee_swings_over(25, |fight, step| {
        fight.attack(fight.near[usize::from(step % 2 == 0)]);
    });
    assert_main_hand_kept(&swings);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_attack_and_a_new_target_restart_the_off_hand() {
    let fight = Fight::start("swing-clock-off-hand");
    fight.equip_off_hand(1_000);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(1_500);
    fight.attack(fight.near[1]);
    fight.advance(1_500);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 3, "{swings:?}");
    assert_fired_at(swings[0], 0, "the main hand of a new attack swings at once");
    assert_fired_at(swings[1], 1_000, "vmangos Unit::Attack delays the off hand");
    assert_fired_at(swings[2], 2_500, "a new target restarts the off hand");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_off_hand_miss_before_the_main_hand_makes_the_new_target_retaliate() {
    let fight = Fight::start("swing-clock-off-hand-retaliation");
    fight.equip_off_hand(1_000);
    // Another faction template keeps the second wolf out of the first wolf's call for assistance.
    let faction: u32 = number(
        &fight.shard.query_rows(&format!(
            "SELECT faction_template FROM game_world_entity WHERE guid = {}",
            fight.near[1]
        ))[0],
        "faction_template",
    );
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {} WHERE guid = {}",
        faction + 1,
        fight.near[1]
    ));
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(STEP_MS);
    assert!(
        fight.attack_target(fight.near[1]).is_none(),
        "the second wolf waits"
    );
    fight.attack(fight.near[1]);
    // A draw of 0 rolls the bottom of the Attack Table: a miss.
    fight.shard.assert_call(
        "debug_script_swing_draws",
        &[&fight.warrior.to_string(), "[0]"],
    );
    fight.advance(1_600);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(swings[1], 1_200, "the restarted off hand swings first");
    assert_eq!(
        fight.attack_target(fight.near[1]),
        Some(fight.warrior),
        "vmangos Unit::AttackerStateUpdate calls AttackedBy for a missed swing too"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_weapon_change_in_combat_restarts_its_hand_while_not_attacking() {
    let fight = Fight::start("swing-clock-weapon-change");
    fight.shard.assert_call(
        "debug_unequip_item",
        &[&fight.warrior.to_string(), MAIN_HAND_SLOT],
    );
    let flags: u32 = number(
        &fight.shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
            fight.warrior
        ))[0],
        "unit_flags",
    );
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {}, combat_until_ms = {} WHERE guid = {}",
        flags | unit_flags::IN_COMBAT,
        u64::MAX / 2,
        fight.warrior
    ));
    let events = fight.watch();
    fight.shard.assert_call(
        "debug_equip_weapon",
        &[&fight.warrior.to_string(), &FIXTURE_BLADE.to_string()],
    );
    fight.advance(1_000);
    fight.attack(fight.near[0]);
    fight.advance(3_000);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 1, "{swings:?}");
    assert_fired_at(
        swings[0],
        MAIN_HAND_MS,
        "vmangos resets the attack timer of a weapon equipped in combat",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn auto_shot_between_two_melee_swings_keeps_the_main_hand_swing_clock() {
    let fight = Fight::start("swing-clock-auto-shot-between");
    fight.equip_wand(3_000);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(STEP_MS);
    fight.shoot(fight.far);
    fight.advance(STEP_MS);
    fight.attack(fight.near[0]);
    fight.advance(3_600);
    let swings = melee_swing_times(&fight, &events);
    assert_main_hand_kept(&swings);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn recasting_auto_shot_keeps_the_ranged_swing_clock() {
    let fight = Fight::start("swing-clock-auto-shot");
    fight.equip_wand(3_000);
    let events = fight.watch();
    fight.shoot(fight.far);
    // A re-cast more often than the 500 ms wind-up holds every shot back, in vmangos too.
    for _ in 0..10 {
        fight.advance(600);
        fight.shoot(fight.far);
    }
    fence_subscription(&fight.shard, &events);
    let shots: Vec<u64> = event_rows(&events, "game_combat_event_live")
        .iter()
        .filter(|row| row["ranged_spell_id"] != "0")
        .map(|row| fight.offset_ms(row))
        .collect();
    assert_eq!(
        shots.len(),
        2,
        "vmangos raises the ranged timer only to 500 ms at a cast: shots at 0.5 and 3.5 s, {shots:?}"
    );
    assert_fired_at(shots[0], 500, "the first shot waits its wind-up");
    assert_fired_at(shots[1], 3_500, "the second shot waits the wand's delay");
}

struct Fight {
    shard: Standalone,
    connection: RefCell<ReducerConnection>,
    warrior: u64,
    near: [u64; 2],
    far: u64,
    elapsed_ms: Cell<u64>,
}

impl Fight {
    /// A warrior with a 3.6 s blade faces two wolves in reach and a third 15 yd ahead; nobody
    /// can die, and the virtual clock stands at `CLOCK_START_MICROS`.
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
            "UPDATE game_item_template SET delay_ms = {MAIN_HAND_MS} WHERE entry = {FIXTURE_BLADE}"
        ));
        shard.assert_call(
            "debug_equip_weapon",
            &[&warrior.to_string(), &FIXTURE_BLADE.to_string()],
        );
        while shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .len()
            < 3
        {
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
        let at = &shard.query_rows(&format!(
            "SELECT x, y FROM game_world_entity WHERE guid = {warrior}"
        ))[0];
        let (x, y): (f32, f32) = (number(at, "x"), number(at, "y"));
        for (wolf, (ahead, side)) in wolves.iter().zip([(1.5, -0.5), (1.5, 0.5), (15.0, 0.0)]) {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET x = {}, y = {} WHERE guid = {wolf}",
                x + ahead,
                y + side,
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
            MAIN_HAND_MS.to_string(),
            "the warrior swings the blade"
        );
        shard.assert_call(
            "debug_start_virtual_clock",
            &[&CLOCK_START_MICROS.to_string()],
        );
        Self {
            shard,
            connection: RefCell::new(connection),
            warrior,
            near: [wolves[0], wolves[1]],
            far: wolves[2],
            elapsed_ms: Cell::new(0),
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

    fn shoot(&self, target: u64) {
        let mut frame = Vec::new();
        CMSG_CAST_SPELL {
            spell: SHOOT,
            targets: SpellCastTargets {
                target_flags: SpellCastTargets_SpellCastTargetFlags::new_unit(
                    SpellCastTargets_SpellCastTargetFlags_Unit {
                        unit_target: Guid::new(target),
                    },
                ),
            },
        }
        .write_unencrypted_client(&mut Cursor::new(&mut frame))
        .unwrap();
        // A client frame is a two-byte size and a four-byte opcode before the body.
        self.send(CMSG_CAST_SPELL_OPCODE, frame[6..].to_vec());
    }

    fn advance(&self, ms: u64) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[&(ms / 50).to_string()]);
        self.elapsed_ms.set(self.elapsed_ms.get() + ms);
    }

    fn equip_off_hand(&self, delay_ms: u32) {
        self.shard.insert_row(
            "game_item_template",
            &[
                ("entry", &OFF_HAND_BLADE),
                ("class", &2),
                ("subclass", &7),
                ("name", &"Swing clock off-hand blade"),
                ("inventory_type", &13),
                ("damage_min", &1.0),
                ("damage_max", &2.0),
                ("delay_ms", &delay_ms),
            ],
        );
        self.shard.assert_call(
            "debug_equip_offhand",
            &[&self.warrior.to_string(), &OFF_HAND_BLADE.to_string()],
        );
    }

    fn equip_wand(&self, delay_ms: u32) {
        self.shard.insert_row(
            "game_item_template",
            &[
                ("entry", &WAND),
                ("class", &2),
                ("subclass", &WAND_SUBCLASS),
                ("name", &"Swing clock wand"),
                ("inventory_type", &26),
                ("damage_min", &1.0),
                ("damage_max", &2.0),
                ("delay_ms", &delay_ms),
            ],
        );
        self.shard.assert_call(
            "debug_equip_offhand",
            &[&self.warrior.to_string(), &WAND.to_string()],
        );
        self.shard.assert_sql(&format!(
            "UPDATE game_item_instance SET slot = {RANGED_SLOT} \
             WHERE owner_guid = {} AND entry = {WAND}",
            self.warrior
        ));
        self.shard
            .assert_sql(&format!("DELETE FROM game_spell WHERE spell_id = {SHOOT}"));
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &SHOOT),
                ("name", &"Swing clock shoot"),
                ("school_mask", &64),
                ("damage_class", &1),
                ("cast_flags", &CAST_FLAG_RANGED_AUTO_REPEAT),
            ],
        );
        self.shard.assert_call(
            "debug_learn_spell",
            &[&self.warrior.to_string(), &SHOOT.to_string()],
        );
    }

    fn watch(&self) -> TableSubscription {
        subscribe_with_fence(
            &self.shard,
            &[&format!(
                "SELECT * FROM game_combat_event_live WHERE attacker_guid = {}",
                self.warrior
            )],
        )
    }

    fn attack_target(&self, attacker: u64) -> Option<u64> {
        self.shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {attacker}"
            ))
            .first()
            .map(|row| number(row, "target_guid"))
    }

    /// The ms since the clock started at which an event happened.
    fn offset_ms(&self, event: &Row) -> u64 {
        let micros = spacetimedb::Timestamp::parse_from_rfc3339(&event["created_at"])
            .expect("event timestamp")
            .to_micros_since_unix_epoch();
        u64::try_from((micros - CLOCK_START_MICROS) / 1_000).expect("an event after the start")
    }

    /// The warrior's melee swing times over `steps` 200 ms steps that begin with an attack on
    /// the first wolf and run `every_step` with the step's number after each.
    fn melee_swings_over(&self, steps: u32, every_step: impl Fn(&Self, u32)) -> Vec<u64> {
        let events = self.watch();
        self.attack(self.near[0]);
        for step in 0..steps {
            self.advance(STEP_MS);
            every_step(self, step);
        }
        melee_swing_times(self, &events)
    }
}

fn melee_swing_times(fight: &Fight, events: &TableSubscription) -> Vec<u64> {
    fence_subscription(&fight.shard, events);
    event_rows(events, "game_combat_event_live")
        .iter()
        .filter(|row| row["ranged_spell_id"] == "0")
        .map(|row| fight.offset_ms(row))
        .collect()
}

fn assert_fired_at(fired_ms: u64, due_ms: u64, what: &str) {
    assert!(
        (due_ms..=due_ms + TICK_MS).contains(&fired_ms),
        "{what}: due at {due_ms} ms, fired at {fired_ms} ms"
    );
}

/// Swings at the start and one main-hand interval later.
fn assert_main_hand_kept(swings: &[u64]) {
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(swings[0], 0, "the first swing");
    assert_fired_at(
        swings[1],
        swings[0] + MAIN_HAND_MS,
        "the main hand waits out the interval it began at the first swing",
    );
}
