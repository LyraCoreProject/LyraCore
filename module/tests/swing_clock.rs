mod support;

use std::cell::{Cell, RefCell};
use std::io::Cursor;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags;
use lyracore_shared::spell::taxonomy::{
    A_DISARM, A_MOD_SPEED, CAST_FLAG_RANGED_AUTO_REPEAT, P_NONE, P_SPEED_KIND, SPEED_RANGED_SWING,
    SPEED_SWING, T_SELF,
};
use lyracore_test_support::{ReducerConnection, TableSubscription};
use serde_json::json;
use support::{
    event_rows, fence_subscription, number, object_updates, subscribe_with_fence, NativePacket,
    Row, Standalone,
};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags,
    SpellCastTargets_SpellCastTargetFlags_Unit, CMSG_CAST_SPELL,
};
use wow_world_messages::Guid;

const CMSG_ATTACKSWING: u32 = 0x141;
const CMSG_ATTACKSTOP: u32 = 0x142;
const CMSG_SHEATHE_OBSOLETE: u32 = 0x152;
const SMSG_ATTACKSTART: u16 = 0x143;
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
const DISARM: u32 = 5_091_903;
const SLOW: u32 = 5_091_904;
const RAPID_FIRE: u32 = 5_091_905;
const HASTE: u32 = 5_091_906;
// vmangos BASE_ATTACK_TIME: an unarmed or disarmed hand, and a Character's empty ranged slot.
const BASE_ATTACK_TIME_MS: u64 = 2_000;
// Build 5875 UNIT_FIELD_RANGEDATTACKTIME, which only the owner receives.
const RANGEDATTACKTIME: &str = "field_128";
// UPDATETYPE_VALUES; 2 and 3 are the CREATE kinds.
const VALUES: u64 = 0;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_holds_both_ready_hands_then_main_swings_first() {
    let fight = Fight::start("swing-clock-cast");
    fight.equip_off_hand(1_000);
    fight.stage_self_aura(
        RAPID_FIRE,
        "Swing clock cast",
        (A_MOD_SPEED, 40, i32::from(SPEED_RANGED_SWING), P_SPEED_KIND),
    );
    fight.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 1500 WHERE spell_id = {RAPID_FIRE}"
    ));
    let warrior = fight.warrior.to_string();
    fight
        .shard
        .assert_call("debug_learn_spell", &[&warrior, &RAPID_FIRE.to_string()]);
    fight.shard.assert_call(
        "debug_begin_cast",
        &[&warrior, &RAPID_FIRE.to_string(), &warrior],
    );
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(3_000);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 3, "{swings:?}");
    assert_fired_at(swings[0], 1_500, "both hands wait through the cast");
    assert_eq!(
        swings[1] - swings[0],
        200,
        "the off hand waits for the animation"
    );
    assert_eq!(
        swings[2] - swings[1],
        1_000,
        "the off hand starts its full interval"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_off_hand_swing_delays_a_nearly_ready_main_hand() {
    let fight = Fight::start("swing-clock-display");
    fight.equip_off_hand(3_600);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(4_000);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 3, "{swings:?}");
    assert_eq!(swings[1], 3_600, "the off hand started one tick earlier");
    assert_eq!(
        swings[2] - swings[1],
        200,
        "the main hand waits for the animation"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dodged_off_hand_swing_gives_rage_and_opens_both_reaction_windows() {
    let fight = Fight::start("swing-clock-off-hand-dodge");
    fight.equip_off_hand(1_000);
    let warrior = fight.warrior;
    let wolf = fight.near[0];
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET power = 0, level = 1 WHERE guid = {warrior}"
    ));
    fight.shard.assert_sql(&format!(
        "UPDATE game_item_template SET damage_min = 40.0, damage_max = 40.0 WHERE entry = {OFF_HAND_BLADE}"
    ));
    fight.shard.assert_call(
        "debug_compute_swing",
        &[&warrior.to_string(), &wolf.to_string()],
    );
    let readout = |key: &str| {
        fight
            .shard
            .query_rows(&format!(
                "SELECT * FROM game_debug_readout WHERE key = '{key}'"
            ))
            .remove(0)
    };
    let table = readout("swing");
    let dodge = number::<u32>(&table, "hit_miss_bp") + number::<u32>(&table, "dodge_bp") / 2;
    let prevented = number::<u32>(&readout("offhand_swing"), "base_min");
    assert!(prevented >= 20);
    // The main hand misses. The off hand draws a dodge and minimum damage.
    fight.shard.assert_call(
        "debug_script_swing_draws",
        &[
            &warrior.to_string(),
            &json!([0, 0, 0, dodge, 0, 0]).to_string(),
        ],
    );
    let state = |guid| {
        fight.shard.query_rows(&format!(
            "SELECT power, overpower_until_ms, revenge_until_ms FROM game_world_entity WHERE guid = {guid}"
        )).remove(0)
    };
    fight.attack(wolf);
    fight.advance(STEP_MS);
    assert_eq!(number::<u32>(&state(warrior), "power"), 0);
    fight.advance(1_000);
    let after = state(warrior);
    // Level one converts this damage range to ten power units per credited point.
    assert_eq!(number::<u32>(&after, "power"), (prevented * 3 / 4) * 10);
    assert!(number::<u64>(&after, "overpower_until_ms") > 0);
    assert!(number::<u64>(&state(wolf), "revenge_until_ms") > 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn parrying_a_white_swing_brings_the_next_swing_check_forward() {
    let fight = Fight::with_first_parry("swing-clock-parry", true);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(2_500);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(
        swings[1] - swings[0],
        2_160,
        "a parry saves 40% of the 3600 ms blade delay",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_parry_shortens_the_earlier_off_hand_timer() {
    let fight = Fight::with_first_parry("swing-clock-off-parry", true);
    fight.equip_off_hand(2_000);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(2_000);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(
        swings[1],
        1_200,
        "the off hand saves 800 ms from its initial delay",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disarm_leaves_the_off_hand_swinging() {
    let fight = Fight::start("swing-clock-off-disarm");
    fight.equip_off_hand(1_000);
    fight.stage_self_aura(DISARM, "Swing clock disarm", (A_DISARM, 0, 0, P_NONE));
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(STEP_MS);
    fight.cast_on_self(DISARM);
    fight.advance(1_000);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(
        swings[1],
        1_000,
        "CanUseEquippedWeapon allows OFF_ATTACK during Disarm",
    );
}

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
fn the_attack_request_answers_as_vmangos_handle_attack_swing_does() {
    let fight = Fight::start("swing-clock-replies");
    let receive = |opcode: u32, body: Vec<u8>| {
        fight
            .connection
            .borrow_mut()
            .call("native_world_receive", json!([opcode, body]))
            .map(|rows| rows.packets().to_vec())
    };
    let attack_stop = |victim: u64, dead: u32| {
        let message = lyracore_protocol::messages::vanilla::SMSG_ATTACKSTOP {
            player: Guid::new(fight.warrior),
            enemy: Guid::new(victim),
            unknown1: dead,
        };
        let packet = lyracore_protocol::world::encode(
            &lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage::SMSG_ATTACKSTOP(
                Box::new(message),
            ),
        )
        .unwrap();
        let body: Vec<String> = packet.body.iter().map(u8::to_string).collect();
        format!("native_reply:[[{}, [{}]]]", packet.opcode, body.join(", "))
    };
    let wolf = fight.near[0];

    for guid in [
        0,
        lyracore_shared::guid::compose(lyracore_shared::guid::GAMEOBJECT, 1),
    ] {
        assert!(receive(CMSG_ATTACKSWING, guid.to_le_bytes().to_vec())
            .unwrap()
            .is_empty());
    }
    assert_eq!(fight.attack_target(fight.warrior), None);

    let started = receive(CMSG_ATTACKSWING, wolf.to_le_bytes().to_vec()).unwrap();
    assert!(
        started
            .iter()
            .any(|packet| packet.opcode == Some(SMSG_ATTACKSTART)),
        "a new attack starts with SMSG_ATTACKSTART"
    );
    let again = receive(CMSG_ATTACKSWING, wolf.to_le_bytes().to_vec()).unwrap();
    assert!(
        !again
            .iter()
            .any(|packet| packet.opcode == Some(SMSG_ATTACKSTART)),
        "vmangos Unit::Attack returns false for the current victim and the handler sends nothing"
    );

    assert_eq!(
        receive(
            CMSG_ATTACKSWING,
            0xF130_0000_00FF_FFFFu64.to_le_bytes().to_vec()
        )
        .unwrap_err(),
        attack_stop(0, 0),
        "vmangos SendAttackStop(nullptr) for a unit not on the map"
    );
    assert_eq!(
        receive(CMSG_ATTACKSWING, fight.warrior.to_le_bytes().to_vec()).unwrap_err(),
        attack_stop(fight.warrior, 0)
    );
    let other = fight.near[1];
    for flags in [0x0000_0002, unit_flags::NOT_SELECTABLE] {
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_flags = {flags} WHERE guid = {other}"
        ));
        assert_eq!(
            receive(CMSG_ATTACKSWING, other.to_le_bytes().to_vec()).unwrap_err(),
            attack_stop(other, 0)
        );
    }
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = {}",
        fight.near[1]
    ));
    assert_eq!(
        receive(CMSG_ATTACKSWING, fight.near[1].to_le_bytes().to_vec()).unwrap_err(),
        attack_stop(fight.near[1], 1),
        "vmangos stops the attack at a dead target with SMSG_ATTACKSTOP, not ATTACKSWING_DEADTARGET"
    );
    assert!(
        receive(CMSG_SHEATHE_OBSOLETE, vec![0]).unwrap().is_empty(),
        "vmangos leaves CMSG_SHEATHE_OBSOLETE unhandled"
    );
    assert_eq!(
        fight.shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {}",
            fight.warrior
        ))[0]["target_guid"],
        wolf.to_string(),
        "no refusal ends the attack"
    );
}

fn stop_body(attacker: u64, victim: u64, dead: bool) -> Vec<u8> {
    use lyracore_protocol::messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_ATTACKSTOP};
    lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_ATTACKSTOP(Box::new(
        SMSG_ATTACKSTOP {
            player: Guid::new(attacker),
            enemy: Guid::new(victim),
            unknown1: u32::from(dead),
        },
    )))
    .unwrap()
    .body
}

fn stops(fight: &Fight) -> Vec<Vec<u8>> {
    fight.send(CMSG_ATTACKSWING, 0_u64.to_le_bytes().to_vec());
    fight
        .connection
        .borrow_mut()
        .drain_packets()
        .into_iter()
        .filter(|p| p.opcode == Some(0x144))
        .map(|p| p.body)
        .collect()
}

fn cast_direct_hit(fight: &Fight, wolf: u64, spell: u32, damage: i32) {
    cast_hit(
        fight,
        wolf,
        spell,
        lyracore_shared::spell::taxonomy::E_DAMAGE,
        damage,
    );
}

fn cast_hit(fight: &Fight, wolf: u64, spell: u32, kind: u8, damage: i32) {
    use lyracore_shared::spell::taxonomy::{
        A_PERIODIC_DAMAGE, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT,
        CAST_FLAG_IGNORE_RESISTANCES, T_TARGET_ENEMY,
    };
    let period = if kind == A_PERIODIC_DAMAGE {
        1000u32
    } else {
        0
    };
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_IGNORE_RESISTANCES;
    fight.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &format!("Hit {spell}")),
            ("duration_ms", &(period * 2)),
            ("school_mask", &4),
            ("is_negative", &true),
            ("cast_flags", &flags),
            ("gcd_ms", &0),
        ],
    );
    fight.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &kind),
            ("period_ms", &period),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &damage),
        ],
    );
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[
            &fight.warrior.to_string(),
            &spell.to_string(),
            &wolf.to_string(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn lethal_spell_stops_both_directions_once_without_rearming_the_corpse() {
    let fight = Fight::start("spell-stops");
    let wolf = fight.near[0];
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = 100 WHERE guid = {wolf}"
    ));
    cast_direct_hit(&fight, wolf, 5091950, 5);
    assert_eq!(fight.attack_target(wolf), Some(fight.warrior));
    assert_eq!(fight.attack_target(fight.warrior), None);
    assert!(stops(&fight).is_empty());
    cast_direct_hit(&fight, wolf, 5091951, 100000);
    fight.advance(200);
    assert_eq!(fight.attack_target(wolf), None);
    assert_eq!(
        stops(&fight),
        [
            stop_body(wolf, fight.warrior, true),
            stop_body(fight.warrior, wolf, false)
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn instant_kill_rewards_the_warrior_for_remaining_health_only() {
    use lyracore_shared::spell::taxonomy::E_INSTAKILL;
    let fight = Fight::start("instant-rage");
    let warrior = fight.warrior;
    let pool = |guid: u64, field: &str| -> u32 {
        number(
            &fight.shard.query_rows(&format!(
                "SELECT {field} FROM game_world_entity WHERE guid = {guid}"
            ))[0],
            field,
        )
    };
    for (i, health) in [80, 500].into_iter().enumerate() {
        let wolf = fight.near[i];
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET power = 0, level = 1 WHERE guid = {warrior}"
        ));
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = false, health = {health}, max_health = {health} WHERE guid = {wolf}"
        ));
        cast_direct_hit(&fight, wolf, 5091950 + i as u32, 5);
        assert_eq!(pool(warrior, "power"), 0, "ordinary spell damage");
        let remaining = pool(wolf, "health");
        assert!(remaining > 0 && remaining < health);
        // No clock advancement or white swing. At level one each point
        // dealt here gives ten tenths of rage, capped at a full bar.
        cast_hit(&fight, wolf, 5091960 + i as u32, E_INSTAKILL, 100000);
        assert_eq!(pool(warrior, "power"), (remaining * 10).min(1000));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn instakill_and_periodic_death_stop_the_existing_victim_once_each_way() {
    use lyracore_shared::spell::taxonomy::{A_PERIODIC_DAMAGE, E_INSTAKILL};
    for (name, spell, kind, delay) in [
        ("instant-stops", 18761, E_INSTAKILL, 0),
        ("tick-stops", 5091953, A_PERIODIC_DAMAGE, 1000),
    ] {
        let fight = Fight::start(name);
        let wolf = fight.near[0];
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = false, health = 100 WHERE guid = {wolf}"
        ));
        // Unit::DealDamage establishes the non-swinging victim on the first
        // direct hit. Neither a lethal hit nor a tick creates a new one.
        cast_direct_hit(&fight, wolf, 5091950, 5);
        assert!(stops(&fight).is_empty());
        cast_hit(&fight, wolf, spell, kind, 100000);
        if delay != 0 {
            fight.advance(delay - 100);
            assert!(stops(&fight).is_empty());
        }
        fight.advance(300);
        assert_eq!(
            stops(&fight),
            [
                stop_body(wolf, fight.warrior, true),
                stop_body(fight.warrior, wolf, false),
            ],
            "{name}"
        );
        assert_eq!(fight.attack_target(wolf), None);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lethal_swing_stops_the_creature_then_every_attacker_once() {
    let fight = Fight::start("swing-multiple-stops");
    let wolf = fight.near[0];
    let caster = 5091954u64;
    let at = &fight.shard.query_rows(&format!(
        "SELECT map_id,x,y,z FROM game_world_entity WHERE guid = {}",
        fight.warrior
    ))[0];
    fight.shard.assert_call(
        "debug_stage_meeting_stone_character",
        &[
            &caster.to_string(),
            &caster.to_string(),
            "1",
            "8",
            "20",
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
        ],
    );
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = 100 WHERE guid = {wolf}"
    ));
    cast_direct_hit(&fight, wolf, 5091950, 10);
    fight.attack(wolf);
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[&caster.to_string(), "5091950", &wolf.to_string()],
    );
    assert_eq!(fight.attack_target(wolf), Some(fight.warrior));
    assert!(stops(&fight).is_empty());
    fight
        .shard
        .assert_call("debug_set_health", &[&wolf.to_string(), "1"]);
    fight.shard.assert_call(
        "debug_script_swing_draws",
        &[&fight.warrior.to_string(), "[9999,0,0]"],
    );
    fight.advance(400);
    let mut packets = stops(&fight);
    assert_eq!(packets.first(), Some(&stop_body(wolf, fight.warrior, true)));
    let mut attackers = [
        stop_body(fight.warrior, wolf, false),
        stop_body(caster, wolf, false),
    ];
    packets[1..].sort();
    attackers.sort();
    assert_eq!(packets[1..], attackers);
    assert_eq!(fight.attack_target(wolf), None);
    assert_eq!(fight.attack_target(fight.warrior), None);
    assert!(fight
        .shard
        .query_rows(&format!(
            "SELECT attacker_guid FROM game_spell_victim WHERE target_guid = {wolf}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn promoting_a_spell_victim_is_silent_and_switching_or_stopping_ends_each_attack_once() {
    let fight = Fight::start("spell-switch");
    let [first, second] = fight.near;
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = 100 WHERE guid = {first}"
    ));
    cast_direct_hit(&fight, first, 5091950, 5);
    fight.attack(first);
    assert_eq!(fight.attack_target(fight.warrior), Some(first));
    assert!(stops(&fight).is_empty());
    fight.attack(second);
    fight.send(CMSG_ATTACKSTOP, Vec::new());
    fight.send(CMSG_ATTACKSTOP, Vec::new());
    assert_eq!(
        stops(&fight),
        [
            stop_body(fight.warrior, first, false),
            stop_body(fight.warrior, second, false)
        ]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stun_and_fear_pause_swings_without_ending_the_attack() {
    use lyracore_shared::spell::taxonomy::{A_CONTROL, M_FEAR, M_STUN, P_MECHANIC};
    for (name, mechanic, source) in [("stun", M_STUN, 12), ("fear", M_FEAR, 7)] {
        let fight = Fight::start(&format!("swing-pause-{name}"));
        let wolf = fight.near[0];
        let events = fight.watch();
        fight.attack(wolf);
        let spell = 5091952;
        fight.stage_self_aura(spell, name, (A_CONTROL, 0, mechanic, P_MECHANIC));
        fight.shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET p_1 = {source} WHERE spell_id = {spell}"
        ));
        fight.cast_on_self(spell);
        fight.advance(200);
        assert_eq!(fight.attack_target(fight.warrior), Some(wolf));
        assert!(stops(&fight).is_empty(), "{name}");
        let swings = melee_swing_times(&fight, &events);
        assert!(swings.is_empty(), "{name}: {swings:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logout_ends_the_spell_victim_and_the_retaliation_once() {
    let fight = Fight::start("spell-logout");
    let wolf = fight.near[0];
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = 100 WHERE guid = {wolf}"
    ));
    cast_direct_hit(&fight, wolf, 5091950, 5);
    assert_eq!(fight.attack_target(wolf), Some(fight.warrior));
    fight
        .shard
        .assert_call("debug_logout_character", &[&fight.warrior.to_string()]);
    assert_eq!(
        stops(&fight),
        [
            stop_body(fight.warrior, wolf, false),
            stop_body(wolf, fight.warrior, false)
        ]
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
fn the_first_swing_gives_the_creature_a_victim_before_the_next_tick() {
    let fight = Fight::start("swing-first-victim");
    let wolf = fight.near[0];
    fight.attack(wolf);
    assert_eq!(fight.attack_target(wolf), None);
    fight.advance(100);
    assert_eq!(fight.attack_target(wolf), Some(fight.warrior));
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
fn cancel_cast_stops_only_the_matching_auto_repeat_and_never_a_melee_swing() {
    let fight = Fight::start("cancel-cast-repeat");
    fight.equip_wand(3_000);
    let cancel = |spell: u32| {
        fight
            .connection
            .borrow_mut()
            .call("native_world_receive", json!([0x012F, spell.to_le_bytes()]))
            .unwrap();
    };
    fight.shoot(fight.far);
    assert_eq!(fight.attack_target(fight.warrior), Some(fight.far));
    cancel(SHOOT + 1);
    assert_eq!(fight.attack_target(fight.warrior), Some(fight.far));
    cancel(SHOOT);
    assert_eq!(fight.attack_target(fight.warrior), None);
    fight.attack(fight.near[0]);
    cancel(0);
    assert_eq!(fight.attack_target(fight.warrior), Some(fight.near[0]));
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
    let shots = ranged_shot_times(&fight, &events);
    assert_eq!(
        shots.len(),
        2,
        "vmangos raises the ranged timer only to 500 ms at a cast: shots at 0.5 and 3.5 s, {shots:?}"
    );
    assert_fired_at(shots[0], 500, "the first shot waits its wind-up");
    assert_fired_at(shots[1], 3_500, "the second shot waits the wand's delay");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disarm_restarts_the_main_hand_swing() {
    let fight = Fight::start("swing-clock-disarm");
    fight.stage_self_aura(DISARM, "Swing clock disarm", (A_DISARM, 0, 0, P_NONE));
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(2_000);
    fight.cast_on_self(DISARM);
    fight.advance(2_400);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 2, "{swings:?}");
    assert_fired_at(swings[0], 0, "the first swing");
    assert_fired_at(
        swings[1],
        2_000 + BASE_ATTACK_TIME_MS,
        "vmangos SetAttackTime(BASE_ATTACK, BASE_ATTACK_TIME) resets the main-hand timer",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_last_disarm_to_end_restarts_each_hand_that_holds_a_weapon() {
    let fight = Fight::start("swing-clock-disarm-ends");
    fight.equip_off_hand(1_000);
    fight.stage_self_aura(DISARM, "Swing clock disarm", (A_DISARM, 0, 0, P_NONE));
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(STEP_MS);
    fight.cast_on_self(DISARM);
    let disarmed = || {
        let units = fight.shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
            fight.warrior
        ));
        units[0]["unit_flags"].parse::<u32>().unwrap() & 0x0020_0000 != 0
    };
    assert!(disarmed());
    fight.advance(STEP_MS);
    fight.shard.assert_call(
        "debug_shed_spell_auras",
        &[&fight.warrior.to_string(), &DISARM.to_string()],
    );
    assert!(!disarmed());
    fight.advance(3_800);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 5, "{swings:?}");
    assert_fired_at(swings[0], 0, "the first main-hand swing");
    for (swing, due_ms) in swings[1..4].iter().zip([1_400, 2_400, 3_400]) {
        assert_fired_at(
            *swing,
            due_ms,
            "Player::SetRegularAttackTime restarts the off hand when the Disarm ends at 400 ms",
        );
    }
    assert_fired_at(
        swings[4],
        400 + MAIN_HAND_MS,
        "and the main hand with the blade's delay",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slow_while_the_main_hand_waits_applies_from_its_next_swing() {
    let fight = Fight::start("swing-clock-slow");
    fight.stage_self_aura(
        SLOW,
        "Swing clock slow",
        (A_MOD_SPEED, -50, i32::from(SPEED_SWING), P_SPEED_KIND),
    );
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(1_000);
    fight.cast_on_self(SLOW);
    for _ in 0..4 {
        fight.advance(2_050);
    }
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 3, "{swings:?}");
    assert_fired_at(swings[0], 0, "the first swing");
    assert_fired_at(
        swings[1],
        MAIN_HAND_MS,
        "vmangos ApplyAttackTimePercentMod leaves the running attack timer alone",
    );
    assert_fired_at(
        swings[2],
        swings[1] + MAIN_HAND_MS * 3 / 2,
        "the swing after waits the slowed interval",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ranged_haste_leaves_the_melee_swing_alone() {
    let fight = Fight::start("swing-clock-ranged-haste");
    fight.stage_self_aura(
        RAPID_FIRE,
        "Swing clock rapid fire",
        (A_MOD_SPEED, 40, i32::from(SPEED_RANGED_SWING), P_SPEED_KIND),
    );
    fight.cast_on_self(RAPID_FIRE);
    let sheet = fight.shard.query_rows(&format!(
        "SELECT swing_time_ms, ranged_swing_time_ms FROM game_world_entity WHERE guid = {}",
        fight.warrior
    ));
    assert_eq!(
        number::<u64>(&sheet[0], "swing_time_ms"),
        MAIN_HAND_MS,
        "viewers still see the blade's delay"
    );
    assert_eq!(
        number::<u64>(&sheet[0], "ranged_swing_time_ms"),
        1_428,
        "vmangos HandleAuraModRangedHaste hastes only RANGED_ATTACK: 2000 * 100 / 140"
    );
    let swings = fight.melee_swings_over(25, |_, _| {});
    assert_main_hand_kept(&swings);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ranged_haste_between_two_auto_shots_speeds_the_shot_after_the_next() {
    let fight = Fight::start("swing-clock-auto-shot-haste");
    fight.equip_wand(3_000);
    fight.stage_self_aura(
        RAPID_FIRE,
        "Swing clock rapid fire",
        (A_MOD_SPEED, 40, i32::from(SPEED_RANGED_SWING), P_SPEED_KIND),
    );
    let events = fight.watch();
    fight.shoot(fight.far);
    fight.advance(1_000);
    fight.cast_on_self(RAPID_FIRE);
    for _ in 0..3 {
        fight.advance(1_800);
    }
    let shots = ranged_shot_times(&fight, &events);
    assert_eq!(shots.len(), 3, "{shots:?}");
    assert_fired_at(shots[0], 500, "the first shot waits its wind-up");
    assert_fired_at(
        shots[1],
        3_500,
        "vmangos ApplyAttackTimePercentMod leaves the running ranged timer alone",
    );
    assert_fired_at(
        shots[2],
        shots[1] + 3_000 * 100 / 140,
        "the shot after waits the hasted interval",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_off_hand_swings_at_its_hasted_interval() {
    let fight = Fight::start("swing-clock-off-hand-haste");
    fight.equip_off_hand(1_000);
    fight.stage_self_aura(
        HASTE,
        "Swing clock haste",
        (A_MOD_SPEED, 25, i32::from(SPEED_SWING), P_SPEED_KIND),
    );
    fight.cast_on_self(HASTE);
    let events = fight.watch();
    fight.attack(fight.near[0]);
    fight.advance(2_500);
    let swings = melee_swing_times(&fight, &events);
    assert_eq!(swings.len(), 4, "{swings:?}");
    assert_fired_at(swings[0], 0, "the main hand of a new attack swings at once");
    for (swing, due_ms) in swings[1..].iter().zip([800, 1_600, 2_400]) {
        assert_fired_at(
            *swing,
            due_ms,
            "vmangos HandleModMeleeSpeedPct hastes OFF_ATTACK too: 1000 * 100 / 125",
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_owner_reads_its_ranged_attack_time_in_create_and_values() {
    let fight = Fight::start("swing-clock-ranged-attack-time");
    let connection = fight.connection.borrow().connection_id();
    let created: Vec<u64> = object_updates(&fight.entered, connection, fight.warrior)
        .into_iter()
        .filter(|(kind, _)| *kind != VALUES)
        .filter_map(|(_, values)| values.get(RANGEDATTACKTIME).copied())
        .collect();
    assert_eq!(
        created,
        [BASE_ATTACK_TIME_MS],
        "the warrior's own CREATE; an empty ranged slot keeps vmangos BASE_ATTACK_TIME"
    );
    fight.stage_self_aura(
        RAPID_FIRE,
        "Swing clock rapid fire",
        (A_MOD_SPEED, 40, i32::from(SPEED_RANGED_SWING), P_SPEED_KIND),
    );
    let cast = fight
        .connection
        .borrow_mut()
        .call("debug_force_cast", json!([fight.warrior, RAPID_FIRE]))
        .unwrap();
    let sent: Vec<u64> = object_updates(cast.packets(), connection, fight.warrior)
        .into_iter()
        .filter(|(kind, _)| *kind == VALUES)
        .filter_map(|(_, values)| values.get(RANGEDATTACKTIME).copied())
        .collect();
    // vmangos ApplyPercentModFloatValue: 2000 * 100 / 140, truncated.
    assert_eq!(sent, [1_428]);
}

struct Fight {
    shard: Standalone,
    connection: RefCell<ReducerConnection>,
    entered: Vec<NativePacket>,
    warrior: u64,
    near: [u64; 2],
    far: u64,
    elapsed_ms: Cell<u64>,
}

impl Fight {
    /// A warrior with a 3.6 s blade faces two wolves in reach and a third 15 yd ahead; nobody
    /// can die, and the virtual clock stands at `CLOCK_START_MICROS`.
    fn start(name: &str) -> Self {
        Self::with_first_parry(name, false)
    }

    fn with_first_parry(name: &str, parry: bool) -> Self {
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
        let entered = connection
            .call("debug_native_enter_world", json!([warrior]))
            .unwrap()
            .packets()
            .to_vec();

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
        // Start with both hands ready before the first forced parry.
        let wolf_entered_micros = CLOCK_START_MICROS - 3_000_000;
        // Movement is frozen here, so no movement tick can turn a
        // retaliating wolf toward the warrior before its first swing.
        let offsets = [(1.5_f32, -0.5_f32), (1.5, 0.5), (15.0, 0.0)];
        for (wolf, (ahead, side)) in wolves.iter().zip(offsets) {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET x = {}, y = {}, orientation = {}, world_entry_micros = {wolf_entered_micros} WHERE guid = {wolf}",
                x + ahead,
                y + side,
                (-side).atan2(-ahead).rem_euclid(std::f32::consts::TAU),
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
        // Keep random parry haste out of clock assertions. Only the selected wolf's
        // first retaliation enters the parry band, and only in the parry case.
        for wolf in &wolves {
            let mut draws = [0_u32; 24];
            if parry && *wolf == wolves[0] {
                support::learn_defense(&shard, warrior, lyracore_shared::spell::taxonomy::E_PARRY);
                shard.assert_call(
                    "debug_compute_swing",
                    &[&wolf.to_string(), &warrior.to_string()],
                );
                let table =
                    &shard.query_rows("SELECT * FROM game_debug_readout WHERE key = 'swing'")[0];
                let width: u32 = number(table, "parry_bp");
                assert!(width > 0);
                draws[0] = number::<u32>(table, "hit_miss_bp")
                    + number::<u32>(table, "dodge_bp")
                    + width / 2;
            }
            shard.assert_call(
                "debug_script_swing_draws",
                &[&wolf.to_string(), &json!(draws).to_string()],
            );
        }
        shard.assert_call(
            "debug_start_virtual_clock",
            &[&CLOCK_START_MICROS.to_string()],
        );
        Self {
            shard,
            connection: RefCell::new(connection),
            entered,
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
        // AttackStart can close the wand's minimum range even with the creature tick off.
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET traits = {} WHERE guid = {}",
            lyracore_shared::constants::creature_traits::SESSILE,
            self.far
        ));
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

    /// A spell that puts one Aura, `(kind, amount, parameter, parameter kind)`, on its caster.
    fn stage_self_aura(
        &self,
        spell: u32,
        name: &str,
        (kind, amount, parameter, parameter_kind): (u8, i32, i32, u8),
    ) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &name),
                ("school_mask", &1),
                ("duration_ms", &600_000),
                ("spell_level", &1),
                ("gcd_ms", &0),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("effect_index", &0),
                ("kind", &kind),
                ("base_points", &amount),
                ("target", &T_SELF),
                ("p_0", &parameter),
                ("p_0_kind", &parameter_kind),
            ],
        );
    }

    fn cast_on_self(&self, spell: u32) {
        self.shard.assert_call(
            "debug_force_cast",
            &[&self.warrior.to_string(), &spell.to_string()],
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
    let mut swings: Vec<u64> = event_rows(events, "game_combat_event_live")
        .iter()
        .filter(|row| row["ranged_spell_id"] == "0")
        .map(|row| fight.offset_ms(row))
        .collect();
    swings.sort_unstable();
    swings
}

fn ranged_shot_times(fight: &Fight, events: &TableSubscription) -> Vec<u64> {
    fence_subscription(&fight.shard, events);
    let mut shots: Vec<u64> = event_rows(events, "game_combat_event_live")
        .iter()
        .filter(|row| row["ranged_spell_id"] != "0")
        .map(|row| fight.offset_ms(row))
        .collect();
    shots.sort_unstable();
    shots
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
