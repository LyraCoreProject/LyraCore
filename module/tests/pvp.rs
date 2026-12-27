mod support;

use std::io::Cursor;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::spatial::{grid_cell, grid_cell_id};
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, E_DAMAGE, E_DUEL, E_HEAL, E_SUMMON_PET, P_ENTRY, P_GAMEOBJECT_ENTRY, P_SCHOOL_MASK,
    T_AREA_ENEMY, T_SELF, T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY,
};
use lyracore_test_support::ReducerConnection;
use serde_json::json;
use support::{actor, number, poll_until, Standalone, POLL_TIMEOUT};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags,
    SpellCastTargets_SpellCastTargetFlags_Unit, CMSG_CAST_SPELL,
};
use wow_world_messages::Guid;

const ALLIANCE_FACTION: u32 = 5_091_400;
const HORDE_FACTION: u32 = 5_091_401;
const ARCANE_BURST: u32 = 5_091_402;
const DUEL_CHALLENGE: u32 = 5_091_403;
const DUEL_FLAG: u32 = 5_091_404;
const MENDING_TOUCH: u32 = 5_091_405;
const IGNORE_CONTACT: u32 = 5_091_406;
const DUEL: u64 = 5_091_407;
const ABSORB_SHIELD: u32 = 5_091_408;
const RAGE_BURST: u32 = 5_091_409;
const QUIET_TOUCH: u32 = 5_091_410;
const LOUD_TOUCH: u32 = 5_091_411;
const QUIET_BLESSING: u32 = 5_091_412;
const SUMMON_WOLF: u32 = 5_091_413;
const LOUD_BLESSING: u32 = 5_091_414;
const INITIAL_QUIET_BLESSING: u32 = 5_091_415;
// vmangos SPELL_ATTR_EX_NO_THREAT and SPELL_ATTR_EX2_NO_INITIAL_THREAT.
const NO_THREAT: (u32, u32) = (0x400, 0);
const NO_INITIAL_THREAT: (u32, u32) = (0, 0x0040_0000);
const PLAIN: (u32, u32) = (0, 0);
const HUMAN: &str = "1";
const ORC: &str = "2";
const CMSG_TOGGLE_PVP: u32 = 0x253;
const CMSG_CAST_SPELL_OPCODE: u32 = 0x12e;
const CMSG_ATTACKSWING: u32 = 0x141;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;
// 1.12.1 SpellCastResult values from vmangos SpellDefines.h.
const NO_DUELING: u8 = 0x47;
const TARGET_DUELING: u8 = 0x68;
// `state::REQUESTED` and `state::ACTIVE` in `module/src/duel.rs`.
const REQUESTED: u8 = 0;
const ACTIVE: u8 = 2;
// vmangos Player::UpdatePvP holds the flag 300 s, 6000 ticks of the 50 ms virtual clock.
const PVP_FLAG_TICKS: u32 = 6000;
// Battle Ring (AreaTable.dbc 2177, in Stranglethorn Vale 33): flags 0xD0 hold AREA_FLAG_ARENA.
const BATTLE_RING: u32 = 2177;
const STRANGLETHORN_VALE: u32 = 33;
const BATTLE_RING_FLAGS: u32 = 0xD0;
const ARENA_PARTY: u64 = 5_091_416;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missile_still_damages_a_hostile_character_whose_pvp_flag_dropped() {
    let (shard, account) = realm("pvp-missile-in-flight");
    let mage = character(&shard, &account, "Mage", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    for guid in [mage, rival] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, mage, rival);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    set_flagged(&shard, rival);
    let before = health(&shard, rival);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &[&mage.to_string(), &rival.to_string(), "5", "500000"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {rival}",
        flags(&shard, rival).0 & !unit_flags::PVP
    ));
    advance(&shard, 11);
    assert_eq!(health(&shard, rival), before - 5);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_spell_hits_an_enemy_character_only_when_both_characters_are_flagged() {
    let (shard, account) = realm("pvp-area-spell");
    let mage = character(&shard, &account, "Mage", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    for guid in [mage, rival] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, mage, rival);
    damage_spell(&shard, ARCANE_BURST, 0, T_AREA_ENEMY);
    let mage_flags = flags(&shard, mage).0;
    let rival_health = health(&shard, rival);
    let burst = |shard: &Standalone| {
        for _ in 0..5 {
            shard.assert_call(
                "debug_force_cast",
                &[&mage.to_string(), &ARCANE_BURST.to_string()],
            );
        }
    };

    burst(&shard);
    assert_eq!(
        health(&shard, rival),
        rival_health,
        "vmangos IsValidAttackTarget"
    );

    set_flagged(&shard, rival);
    burst(&shard);
    assert_eq!(
        health(&shard, rival),
        rival_health,
        "vmangos CanAttackWithoutEnablingPvP: an unflagged caster's area spares Characters"
    );
    assert_eq!(
        flags(&shard, mage).0 & unit_flags::PVP,
        mage_flags & unit_flags::PVP,
        "an area that spares the flagged Character leaves its caster unflagged"
    );

    set_flagged(&shard, mage);
    let mut casts = 0;
    while health(&shard, rival) == rival_health {
        casts += 1;
        assert!(casts <= 20, "the flagged rival never took the area damage");
        shard.assert_call(
            "debug_force_cast",
            &[&mage.to_string(), &ARCANE_BURST.to_string()],
        );
    }
    assert!(
        timer(&shard, rival).is_some(),
        "harm from a flagged Character refreshes the victim's flag"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_characters_of_one_faction_harm_each_other_only_inside_an_arena_area() {
    let (shard, fighter, rival) = arena_pair("pvp-arena-harm");
    damage_spell(&shard, ARCANE_BURST, 0, T_TARGET_ENEMY);
    // Harm to a flagged Character flags its attacker, unless the two are FFA PvP.
    set_flagged(&shard, rival);
    assert!(
        !strike(&shard, fighter, rival),
        "two Characters of one faction are friends outside an arena area"
    );

    enter_arena(&shard, &[fighter, rival]);
    for guid in [fighter, rival] {
        assert_ne!(
            flags(&shard, guid).1 & player_flags::FFA_PVP,
            0,
            "vmangos Player::UpdateArea sets PLAYER_FLAGS_FFA_PVP, which the client sees"
        );
    }
    let unflagged = flags(&shard, fighter).0 & unit_flags::PVP;
    let rival_health = health(&shard, rival);
    let mut casts = 0;
    while health(&shard, rival) == rival_health {
        casts += 1;
        assert!(casts <= 20, "the FFA PvP rival never took the damage");
        assert!(
            strike(&shard, fighter, rival),
            "vmangos GetReactionTo: two FFA PvP Characters are hostile"
        );
    }
    assert_eq!(
        flags(&shard, fighter).0 & unit_flags::PVP,
        unflagged,
        "vmangos TogglePlayerPvPFlagOnAttackVictim: harm between FFA PvP Characters flags neither"
    );

    // The next terrain cell, which holds no area, 40 yd from the fighter.
    shard.assert_call("debug_check_rest_at", &[&rival.to_string(), "0", "40", "0"]);
    assert_eq!(
        flags(&shard, rival).1 & player_flags::FFA_PVP,
        0,
        "leaving the arena area ends FFA PvP"
    );
    assert!(
        !strike(&shard, fighter, rival),
        "outside the arena area the rival is a friend again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_crossing_the_arena_boundary_updates_ffa_in_both_directions() {
    let (shard, ghost, _) = arena_pair("pvp-ghost-arena");
    shard.assert_call("debug_set_health", &[&ghost.to_string(), "0"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, player_flags = {} WHERE guid = {ghost}",
        flags(&shard, ghost).1 | player_flags::GHOST
    ));
    let heartbeat = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT.to_string();
    for (x, time, expected) in [("0", "1000", true), ("40", "2000", false)] {
        shard.assert_call(
            "gw_movement_update",
            &[&actor(ghost), &heartbeat, "[]", x, "0", "0", "0", time],
        );
        assert_eq!(
            flags(&shard, ghost).1 & player_flags::FFA_PVP != 0,
            expected
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_ffa_realm_keeps_a_flagged_player_ffa_outside_the_arena_until_rest() {
    let (shard, fighter, rival) = arena_pair("pvp-ffa-rest");
    shard.assert_sql("UPDATE game_realm SET realm_type = 16 WHERE id = 1");
    set_flagged(&shard, fighter);
    enter_arena(&shard, &[fighter, rival]);
    for guid in [fighter, rival] {
        shard.assert_call("debug_check_rest_at", &[&guid.to_string(), "0", "40", "0"]);
        assert_eq!(
            flags(&shard, guid).1 & player_flags::FFA_PVP != 0,
            guid == fighter
        );
    }
    stormwind(&shard, 100.0, 100.0, 256);
    shard.assert_call(
        "debug_check_rest_at",
        &[&fighter.to_string(), "0", "100", "100"],
    );
    let (unit, player) = flags(&shard, fighter);
    assert_ne!(unit & unit_flags::PVP, 0);
    assert_ne!(player & player_flags::RESTING, 0);
    assert_eq!(player & player_flags::FFA_PVP, 0);
    shard.assert_call(
        "debug_check_rest_at",
        &[&fighter.to_string(), "0", "40", "0"],
    );
    assert_ne!(flags(&shard, fighter).1 & player_flags::FFA_PVP, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_resurrected_in_an_arena_area_is_ffa_pvp_at_once() {
    let (shard, fighter, _) = arena_pair("pvp-arena-resurrection");
    shard.assert_call("debug_set_health", &[&fighter.to_string(), "0"]);
    // Place the corpse without a movement update so only resurrection can set the bit.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 0.0, y = 0.0 WHERE guid = {fighter}"
    ));
    assert_eq!(flags(&shard, fighter).1 & player_flags::FFA_PVP, 0);

    shard.assert_call("debug_set_health", &[&fighter.to_string(), "100"]);

    assert_ne!(
        flags(&shard, fighter).1 & player_flags::FFA_PVP,
        0,
        "vmangos Player::ResurrectPlayer runs UpdateZone, which runs UpdateArea"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_spell_hits_an_ffa_pvp_rival_while_neither_is_flagged() {
    let (shard, mage, rival) = arena_pair("pvp-arena-area");
    damage_spell(&shard, ARCANE_BURST, 0, T_AREA_ENEMY);
    enter_arena(&shard, &[mage, rival]);
    let rival_health = health(&shard, rival);
    let mut casts = 0;
    while health(&shard, rival) == rival_health {
        casts += 1;
        assert!(casts <= 20, "the FFA PvP rival never took the area damage");
        shard.assert_call(
            "debug_force_cast",
            &[&mage.to_string(), &ARCANE_BURST.to_string()],
        );
    }
    assert_eq!(
        flags(&shard, rival).0 & unit_flags::PVP,
        0,
        "vmangos CanAttackWithoutEnablingPvP admits two FFA PvP Characters without the PvP Flag"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_characters_of_one_group_stay_friends_in_an_arena_area() {
    let (shard, fighter, rival) = arena_pair("pvp-arena-group");
    damage_spell(&shard, ARCANE_BURST, 0, T_TARGET_ENEMY);
    shard.insert_row(
        "game_group",
        &[("group_id", &ARENA_PARTY), ("leader_guid", &fighter)],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, guid) in [(ARENA_PARTY, fighter), (ARENA_PARTY + 1, rival)] {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &ARENA_PARTY),
                ("character_guid", &guid),
                ("owner_identity", &no_identity),
            ],
        );
    }

    enter_arena(&shard, &[fighter, rival]);

    assert_ne!(flags(&shard, rival).1 & player_flags::FFA_PVP, 0);
    assert!(
        !strike(&shard, fighter, rival),
        "vmangos GetReactionTo: members of one group are friends before FFA PvP counts"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_with_a_cost_on_a_flagged_enemy_flags_its_caster() {
    let (shard, account) = realm("pvp-cost-spell");
    let warrior = character(&shard, &account, "Warrior", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    for guid in [warrior, rival] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, warrior, rival);
    damage_spell(&shard, RAGE_BURST, 100, T_TARGET_ENEMY);
    set_flagged(&shard, rival);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    // Keep the attacker in combat past the thirty-second contested duration.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {}, combat_until_ms = 1800000040000 WHERE guid = {warrior}",
        flags(&shard, warrior).0 | unit_flags::IN_COMBAT
    ));
    shard.assert_call("debug_set_power", &[&warrior.to_string(), "1000"]);

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &warrior.to_string(),
            &RAGE_BURST.to_string(),
            &rival.to_string(),
        ],
    );
    assert_ne!(flags(&shard, warrior).1 & player_flags::CONTESTED_PVP, 0);
    assert_eq!(flags(&shard, rival).1 & player_flags::CONTESTED_PVP, 0);
    assert!(power(&shard, warrior) <= 900, "the cast spends its rage");
    assert_ne!(
        flags(&shard, warrior).0 & unit_flags::PVP,
        0,
        "vmangos DoAllEffectOnTarget flags the caster after it takes the cost"
    );
    advance(&shard, 610);
    assert_ne!(flags(&shard, warrior).1 & player_flags::CONTESTED_PVP, 0);
    advance(&shard, 900);
    assert_eq!(flags(&shard, warrior).1 & player_flags::CONTESTED_PVP, 0);
    assert_ne!(flags(&shard, warrior).0 & unit_flags::PVP, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_swing_the_flagged_target_absorbs_still_flags_the_attacker() {
    let (shard, account) = realm("pvp-absorbed-swing");
    shard.clear_schedule("game_creature_move_schedule");
    let warrior = character(&shard, &account, "Warrior", HUMAN);
    let rival = character(&shard, &account, "Shielded", HUMAN);
    for guid in [warrior, rival] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, warrior, rival);
    absorb_spell(&shard);
    shard.assert_call(
        "debug_force_cast",
        &[&rival.to_string(), &ABSORB_SHIELD.to_string()],
    );
    let at = &shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {warrior}"
    ))[0];
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, x = {}, unit_flags = {} \
         WHERE guid = {rival}",
        number::<f32>(at, "x") + 1.0,
        flags(&shard, rival).0 | unit_flags::PVP
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0.0 WHERE guid = {warrior}"
    ));
    support::honorless_target_spell(&shard, shard.shard_name());
    shard.assert_call(
        "debug_force_cast",
        &[&warrior.to_string(), &support::HONORLESS_TARGET.to_string()],
    );
    let honorless = || support::holds_honorless_target(&shard, shard.shard_name(), warrior);
    assert!(honorless());
    let rival_health = health(&shard, rival);

    shard.assert_call("debug_engage", &[&warrior.to_string(), &rival.to_string()]);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            shard.force_melee_swing(warrior);
            flags(&shard, warrior).0 & unit_flags::PVP != 0
        }),
        "vmangos UpdateMeleeAttackingState flags the attacker at the swing"
    );
    assert!(
        !honorless(),
        "the swing ends Honorless Target even at zero damage"
    );
    assert_eq!(
        health(&shard, rival),
        rival_health,
        "no swing got through the absorb"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn neither_a_character_nor_its_pet_may_attack_an_unflagged_enemy_character() {
    let (shard, account) = realm("pvp-unflagged-melee");
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let hunter = character(&shard, &account, "Hunter", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    let mut connection = enter(&shard, hunter);
    shard.assert_call("debug_spawn_player_entity", &[&rival.to_string()]);
    hostile_factions(&shard, hunter, rival);

    let _ = connection.call(
        "native_world_receive",
        json!([CMSG_ATTACKSWING, rival.to_le_bytes()]),
    );
    assert!(
        melee_target(&shard, hunter).is_none(),
        "vmangos IsValidAttackTarget refuses CMSG_ATTACKSWING"
    );

    shard.assert_call(
        "debug_spawn_at_feet",
        &[&hunter.to_string(), &TEST_WOLF_ENTRY.to_string(), "5"],
    );
    let pet: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))[0],
        "guid",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = {hunter}, \
         faction_template = {ALLIANCE_FACTION} WHERE guid = {pet}"
    ));
    let rival_health = health(&shard, rival);
    shard.assert_call("debug_engage", &[&pet.to_string(), &rival.to_string()]);
    assert!(
        poll_until(POLL_TIMEOUT, || melee_target(&shard, pet).is_none()),
        "the pet's melee at an unflagged enemy Character ends"
    );
    assert_eq!(health(&shard, rival), rival_health);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enemy_capital_holds_the_flag_and_it_drops_300_s_after_leaving() {
    let (shard, account) = realm("pvp-enforced-zone");
    shard.clear_schedule("game_creature_move_schedule");
    let raider = character(&shard, &account, "Raider", ORC);
    shard.assert_call("debug_spawn_player_entity", &[&raider.to_string()]);
    stormwind(&shard, 0.0, 0.0, 312);
    let unflagged = flags(&shard, raider).0;
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let check_zone_at = |x: &str, y: &str| {
        shard.assert_call("debug_check_rest_at", &[&raider.to_string(), "0", x, y]);
    };

    check_zone_at("0", "0");
    let flagged = flags(&shard, raider).0;
    assert_eq!(
        flagged,
        unflagged | unit_flags::PVP,
        "vmangos Player::UpdateZone"
    );
    let countdown = timer(&shard, raider);
    check_zone_at("0", "0");
    assert_eq!(
        timer(&shard, raider),
        countdown,
        "a held zone writes no timer"
    );
    advance(&shard, PVP_FLAG_TICKS);
    assert_eq!(flags(&shard, raider).0, flagged, "the zone holds the flag");

    check_zone_at("5000", "5000");
    advance(&shard, PVP_FLAG_TICKS - 1);
    assert_eq!(flags(&shard, raider).0, flagged);
    advance(&shard, 1);
    assert_eq!(flags(&shard, raider).0, unflagged);

    check_zone_at("0", "0");
    // A move with no zone check, such as a near teleport or a ghost's run, leaves the zone too.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 5000.0, y = 5000.0 WHERE guid = {raider}"
    ));
    advance(&shard, PVP_FLAG_TICKS);
    assert_eq!(
        flags(&shard, raider).0,
        flagged,
        "the countdown starts at the expiry"
    );
    advance(&shard, PVP_FLAG_TICKS);
    assert_eq!(
        flags(&shard, raider).0,
        unflagged,
        "a stale zone cannot hold the flag"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn toggling_pvp_flags_at_once_and_the_flag_drops_five_minutes_after_desire_clears() {
    let (shard, account) = realm("pvp-toggle");
    shard.clear_schedule("game_creature_move_schedule");
    let guid = character(&shard, &account, "Toggler", HUMAN);
    let mut connection = enter(&shard, guid);
    let (unit_flags_before, player_flags_before) = flags(&shard, guid);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let flagged = (
        unit_flags_before | unit_flags::PVP,
        player_flags_before | player_flags::PVP_DESIRED,
    );

    toggle(&mut connection, &[]);
    assert_eq!(
        flags(&shard, guid),
        flagged,
        "a bare toggle sets PVP_DESIRED"
    );
    advance(&shard, PVP_FLAG_TICKS);
    assert_eq!(
        flags(&shard, guid),
        flagged,
        "PVP_DESIRED freezes the countdown"
    );

    toggle(&mut connection, &[0]);
    let undesired = (flagged.0, player_flags_before);
    assert_eq!(flags(&shard, guid), undesired);
    advance(&shard, PVP_FLAG_TICKS - 1);
    assert_eq!(flags(&shard, guid), undesired);
    advance(&shard, 1);
    assert_eq!(
        flags(&shard, guid),
        (unit_flags_before, player_flags_before)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flag_effect_freezes_only_the_remaining_pvp_countdown() {
    use lyracore_shared::spell::taxonomy::{A_IMMUNITY, P_RAW};
    const FLAG: u32 = 5_091_417;
    let (shard, account) = realm("pvp-carrier");
    shard.clear_schedule("game_creature_move_schedule");
    let guid = character(&shard, &account, "Carrier", HUMAN);
    let mut connection = enter(&shard, guid);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FLAG),
            ("name", &"Flag fixture"),
            ("duration_ms", &900_000),
            ("spell_level", &1),
            ("aura_interrupt", &0x40),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FLAG, 0)),
            ("spell_id", &FLAG),
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0_kind", &P_RAW),
            ("p_1", &37),
        ],
    );
    toggle(&mut connection, &[1]);
    toggle(&mut connection, &[0]);
    advance(&shard, PVP_FLAG_TICKS - 20);
    help(&shard, guid, guid, FLAG);
    advance(&shard, PVP_FLAG_TICKS + 1);
    assert!(helper_flagged(&shard, guid));
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&guid.to_string(), &FLAG.to_string()],
    );
    advance(&shard, 19);
    assert!(helper_flagged(&shard, guid));
    advance(&shard, 1);
    assert!(!helper_flagged(&shard, guid));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn silithus_flag_click_marks_the_recipient_contested_without_starting_combat() {
    use lyracore_shared::spell::taxonomy::{A_FLAG, E_SCRIPTED};
    let (shard, account) = realm("pvp-silithus");
    let caster = character(&shard, &account, "Caster", HUMAN);
    let target = character(&shard, &account, "Carrier", HUMAN);
    for guid in [caster, target] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for (id, kind, aim) in [(29518, E_SCRIPTED, T_TARGET_ALLY), (29519, A_FLAG, T_SELF)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Silithus fixture"),
                ("duration_ms", &60_000),
                ("spell_level", &1),
                ("range_yd", &30),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &aim),
            ],
        );
    }
    help(&shard, caster, target, 29518);
    let carried = shard.query_rows(&format!(
        "SELECT spell_id FROM game_aura WHERE target_guid = {target} \
         AND caster_guid = {target} AND spell_id = 29519"
    ));
    assert_eq!(carried.len(), 1);
    assert_eq!(flags(&shard, target).0 & unit_flags::IN_COMBAT, 0);
    assert_eq!(flags(&shard, caster).1 & player_flags::CONTESTED_PVP, 0);
    assert_ne!(flags(&shard, target).1 & player_flags::CONTESTED_PVP, 0);
    advance(&shard, 1);
    assert_eq!(flags(&shard, target).1 & player_flags::CONTESTED_PVP, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_pvp_flag_and_pvp_desired_survive_logout_and_login_restarts_the_countdown() {
    let (shard, account) = realm("pvp-relog");
    // Closing the test socket should log out immediately even with the virtual clock stopped.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    shard.clear_schedule("game_creature_move_schedule");
    let guid = character(&shard, &account, "Relogger", HUMAN);
    let mut connection = enter(&shard, guid);
    let (unit_flags_before, player_flags_before) = flags(&shard, guid);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let desired = (
        unit_flags_before | unit_flags::PVP,
        player_flags_before | player_flags::PVP_DESIRED,
    );

    toggle(&mut connection, &[]);
    let mut connection = relog(&shard, connection, guid);
    assert_eq!(
        flags(&shard, guid),
        desired,
        "vmangos Player::LoadFromDB restores CHARACTER_FLAG_PVP_ENABLED and _DESIRED"
    );

    toggle(&mut connection, &[0]);
    advance(&shard, PVP_FLAG_TICKS / 2);
    let _connection = relog(&shard, connection, guid);
    let flagged = (desired.0, player_flags_before);
    assert_eq!(flags(&shard, guid), flagged);
    advance(&shard, PVP_FLAG_TICKS - 1);
    assert_eq!(
        flags(&shard, guid),
        flagged,
        "vmangos UpdatePvP(true) at load restarts the 300 s countdown"
    );
    advance(&shard, 1);
    assert_eq!(
        flags(&shard, guid),
        (unit_flags_before, player_flags_before)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_near_teleport_stops_both_attacks_without_erasing_creature_threat() {
    let (shard, rival, player) = flagged_ally_in_combat("pvp-near-teleport");
    shard.clear_schedule("game_melee_schedule");
    for (by, target) in [(player, rival), (rival, player)] {
        shard.assert_call("debug_engage", &[&by.to_string(), &target.to_string()]);
        assert_eq!(melee_target(&shard, by), Some(target.to_string()));
    }
    let creature = lyracore_shared::guid::creature(620, 1);
    shard.insert_row(
        "game_threat",
        &[
            ("creature_guid", &creature),
            ("source_guid", &player),
            ("threat", &10),
        ],
    );
    assert_ne!(flags(&shard, player).0 & unit_flags::IN_COMBAT, 0);
    shard.assert_call(
        "debug_teleport",
        &[&player.to_string(), "0", "300", "300", "30", "0"],
    );
    assert_eq!(flags(&shard, player).0 & unit_flags::IN_COMBAT, 0);
    assert_eq!(melee_target(&shard, player), None);
    assert_eq!(melee_target(&shard, rival), None);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {creature} AND source_guid = {player}"
        )).len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_far_teleport_pauses_the_countdown_until_the_loading_screen_ends() {
    let (shard, account) = realm("pvp-far-teleport");
    shard.clear_schedule("game_creature_move_schedule");
    let guid = character(&shard, &account, "Traveller", HUMAN);
    let mut connection = enter(&shard, guid);
    let (unit_flags_before, player_flags_before) = flags(&shard, guid);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    toggle(&mut connection, &[]);
    toggle(&mut connection, &[0]);
    advance(&shard, PVP_FLAG_TICKS / 2);

    shard.assert_call(
        "debug_teleport",
        &[&guid.to_string(), "1", "300.0", "300.0", "30.0", "0.0"],
    );
    assert_eq!(timer(&shard, guid), None);
    // vmangos Player::Update counts the flag down only in world.
    advance(&shard, PVP_FLAG_TICKS);
    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();

    let flagged = (unit_flags_before | unit_flags::PVP, player_flags_before);
    assert_eq!(flags(&shard, guid), flagged);
    advance(&shard, PVP_FLAG_TICKS / 2 - 1);
    assert_eq!(flags(&shard, guid), flagged);
    advance(&shard, 1);
    assert_eq!(
        flags(&shard, guid),
        (unit_flags_before, player_flags_before)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transfer_carries_the_paused_countdown_to_the_destination() {
    let (source, _) = realm("pvp-transfer-source");
    let mut destination = Standalone::start("pvp-transfer-destination");
    destination.publish_module();
    destination.assert_call("claim_operator", &[]);
    destination.assert_call("install_guid_range", &["1000000000"]);
    source.assert_sql("UPDATE game_character SET pvp_flagged = true WHERE guid = 1");
    // Half the countdown, as a far teleport leaves it.
    source.insert_row(
        "game_pvp_countdown_pause",
        &[("character_guid", &1u64), ("remaining_ms", &150_000u64)],
    );

    let transfer = "5091416";
    source.assert_call(
        "begin_transfer",
        &[
            transfer,
            &actor(1),
            "1",
            "0",
            "300",
            "300",
            "30",
            "0",
            "true",
        ],
    );
    let out = source.query_rows(&format!(
        "SELECT blob FROM game_transfer_out WHERE transfer_id = {transfer}"
    ));
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    let system = actor(0);
    destination.assert_call("import_character_blob", &[transfer, &blob, &system]);
    source.assert_call("confirm_import", &[transfer, &system]);
    source.assert_call("finish_transfer", &[transfer, &system]);
    destination.assert_call("release_transfer", &[transfer, &system]);
    destination.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    destination.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    destination.assert_call("gw_player_world_port", &["1", &actor(1)]);

    assert_ne!(flags(&destination, 1).0 & unit_flags::PVP, 0);
    advance(&destination, PVP_FLAG_TICKS / 2 - 1);
    assert_ne!(flags(&destination, 1).0 & unit_flags::PVP, 0);
    advance(&destination, 1);
    assert_eq!(flags(&destination, 1).0 & unit_flags::PVP, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_combat_assist_inherits_contested_for_thirty_seconds_without_pvp_combat() {
    let (shard, helper, ally) = flagged_ally_in_combat("pvp-contested-help");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = {} WHERE guid = {ally}",
        flags(&shard, ally).1 | player_flags::CONTESTED_PVP
    ));
    help_spell(&shard, QUIET_TOUCH, NO_THREAT, T_TARGET_ANY);
    help_spell(&shard, LOUD_TOUCH, PLAIN, T_TARGET_ANY);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let contested = || flags(&shard, helper).1 & player_flags::CONTESTED_PVP != 0;
    help(&shard, helper, ally, QUIET_TOUCH);
    assert!(!contested());
    help(&shard, helper, ally, LOUD_TOUCH);
    assert!(contested());
    advance(&shard, 599);
    assert!(contested());
    advance(&shard, 1);
    assert!(!contested());
    assert!(helper_flagged(&shard, helper));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_no_threat_spell_does_not_flag_the_helper_of_a_flagged_character_in_combat() {
    let (shard, helper, ally) = flagged_ally_in_combat("pvp-no-threat-help");
    help_spell(&shard, QUIET_TOUCH, NO_THREAT, T_TARGET_ANY);
    help_spell(&shard, LOUD_TOUCH, PLAIN, T_TARGET_ANY);

    help(&shard, helper, ally, QUIET_TOUCH);
    assert!(
        !helper_flagged(&shard, helper),
        "vmangos DoSpellHitOnUnit skips SetInCombatWithAssisted for SPELL_ATTR_EX_NO_THREAT"
    );

    help(&shard, helper, ally, LOUD_TOUCH);
    assert!(
        helper_flagged(&shard, helper),
        "help to a flagged Character in combat flags"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_no_threat_spell_with_an_ally_target_kind_still_flags_its_helper_in_combat() {
    let (shard, helper, ally) = flagged_ally_in_combat("pvp-no-threat-ally-kind");
    help_spell(&shard, QUIET_BLESSING, NO_THREAT, T_TARGET_ALLY);

    help(&shard, helper, ally, QUIET_BLESSING);
    assert!(
        helper_flagged(&shard, helper),
        "vmangos DoSpellHitOnUnit falls through to the IsFriendlyTarget flag, as Blessing of Wisdom does"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_no_initial_threat_spell_flags_nothing_on_a_target_in_combat() {
    let (shard, helper, ally) = flagged_ally_in_combat("pvp-no-initial-threat-help");
    help_spell(
        &shard,
        INITIAL_QUIET_BLESSING,
        NO_INITIAL_THREAT,
        T_TARGET_ALLY,
    );
    help_spell(&shard, LOUD_BLESSING, PLAIN, T_TARGET_ALLY);

    help(&shard, helper, ally, INITIAL_QUIET_BLESSING);
    assert!(
        !helper_flagged(&shard, helper),
        "vmangos DoSpellHitOnUnit skips an assist for SPELL_ATTR_EX2_NO_INITIAL_THREAT, ally kind or not"
    );

    help(&shard, helper, ally, LOUD_BLESSING);
    assert!(helper_flagged(&shard, helper));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_helping_its_flagged_owner_renews_the_owner_countdown() {
    let (shard, account) = realm("pvp-pet-heals-owner");
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let hunter = character(&shard, &account, "Hunter", HUMAN);
    let bystander = character(&shard, &account, "Bystander", HUMAN);
    let mut connection = enter(&shard, hunter);
    shard.assert_call("debug_spawn_player_entity", &[&bystander.to_string()]);
    hostile_factions(&shard, hunter, bystander);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    summon_spell(&shard);
    heal_spell(&shard);
    shard.assert_call(
        "debug_force_cast",
        &[&hunter.to_string(), &SUMMON_WOLF.to_string()],
    );
    let pet: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {hunter}"
        ))[0],
        "guid",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ALLIANCE_FACTION} WHERE guid = {pet}"
    ));
    toggle(&mut connection, &[]);
    toggle(&mut connection, &[0]);

    advance(&shard, PVP_FLAG_TICKS / 2);
    help(&shard, pet, hunter, MENDING_TOUCH);
    advance(&shard, PVP_FLAG_TICKS / 2 + 500);
    assert_ne!(
        flags(&shard, hunter).0 & unit_flags::PVP,
        0,
        "vmangos DoSpellHitOnUnit: UpdatePvP(true) restarts the 300 s countdown the pet's help renewed"
    );
    advance(&shard, PVP_FLAG_TICKS / 2);
    assert_eq!(flags(&shard, hunter).0 & unit_flags::PVP, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_takes_its_owner_flag_and_follows_every_change() {
    let (shard, account) = realm("pvp-pet-flag");
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let hunter = character(&shard, &account, "Hunter", HUMAN);
    let mut connection = enter(&shard, hunter);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    summon_spell(&shard);
    let summon = || {
        shard.assert_call(
            "debug_force_cast",
            &[&hunter.to_string(), &SUMMON_WOLF.to_string()],
        );
    };
    let pet_flagged = || {
        let pets = shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE owner_guid = {hunter}"
        ));
        assert_eq!(pets.len(), 1, "one pet follows the Character");
        number::<u32>(&pets[0], "unit_flags") & unit_flags::PVP != 0
    };

    summon();
    assert!(!pet_flagged(), "an unflagged owner's pet shows no PvP icon");

    toggle(&mut connection, &[]);
    assert!(
        pet_flagged(),
        "vmangos Unit::SetPvP applies the flag to the owner's pet"
    );

    toggle(&mut connection, &[0]);
    advance(&shard, PVP_FLAG_TICKS);
    assert_eq!(flags(&shard, hunter).0 & unit_flags::PVP, 0);
    assert!(!pet_flagged(), "the flag drops from the pet with its owner");

    toggle(&mut connection, &[]);
    summon();
    assert!(
        pet_flagged(),
        "vmangos summon effects flag a pet its flagged owner summons"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_duel_challenge_refuses_with_the_vmangos_cast_result() {
    let (shard, account) = realm("duel-challenge");
    shard.clear_schedule("game_duel_schedule");
    let challenger = character(&shard, &account, "Challenger", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    let third = character(&shard, &account, "Third", HUMAN);
    for guid in [rival, third] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    duel_spell(&shard);
    let mut connection = enter(&shard, challenger);
    shard.assert_call(
        "debug_learn_spell",
        &[&challenger.to_string(), &DUEL_CHALLENGE.to_string()],
    );

    insert_duel(&shard, third, rival, REQUESTED);
    let refused = challenge(&mut connection, rival).expect_err("the rival is dueling");
    assert!(
        refused.contains(&cast_result(TARGET_DUELING)),
        "vmangos Spell::CheckCast: {refused}"
    );
    assert_eq!(duels(&shard), 1);

    shard.assert_sql("DELETE FROM game_duel");
    insert_duel(&shard, challenger, rival, ACTIVE);
    let refused = challenge(&mut connection, rival).expect_err("they already duel");
    assert!(
        refused.contains(&cast_result(TARGET_DUELING)),
        "vmangos Spell::CheckCast refuses the own opponent before EffectDuel: {refused}"
    );

    shard.assert_sql("DELETE FROM game_duel");
    shard.insert_row(
        "game_character_contact",
        &[
            ("id", &IGNORE_CONTACT),
            ("owner_guid", &rival),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("target_guid", &challenger),
            ("is_ignore", &true),
        ],
    );
    challenge(&mut connection, rival).expect("an ignored challenge drops without a cast result");
    assert_eq!(duels(&shard), 0);

    shard.assert_sql(&format!(
        "DELETE FROM game_character_contact WHERE id = {IGNORE_CONTACT}"
    ));
    let at = &shard.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {challenger}"
    ))[0];
    // Stormwind's AreaTable.dbc flags lack AREA_FLAG_DUEL (0x40).
    stormwind(&shard, number(at, "x"), number(at, "y"), 312);
    let refused = challenge(&mut connection, rival).expect_err("a capital forbids Duels");
    assert!(
        refused.contains(&cast_result(NO_DUELING)),
        "vmangos Spell::EffectDuel: {refused}"
    );
    assert_eq!(duels(&shard), 0);

    shard.assert_sql("UPDATE game_area SET flags = 376 WHERE id = 1519");
    assert!(shard
        .query_rows("SELECT scheduled_id FROM game_duel_schedule")
        .is_empty());
    challenge(&mut connection, rival).expect("AREA_FLAG_DUEL allows the Duel");
    assert_eq!(duels(&shard), 1);
    assert_eq!(
        shard
            .query_rows("SELECT scheduled_id FROM game_duel_schedule")
            .len(),
        1,
        "the challenge starts the Duel tick"
    );
    challenge(&mut connection, third).expect("a free opponent replaces the pending challenge");
    let pending = shard.query_rows("SELECT initiator_guid, challenged_guid, state FROM game_duel");
    assert_eq!(pending.len(), 1);
    assert_eq!(number::<u64>(&pending[0], "initiator_guid"), challenger);
    assert_eq!(number::<u64>(&pending[0], "challenged_guid"), third);
    assert_eq!(number::<u8>(&pending[0], "state"), REQUESTED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_third_character_cannot_heal_a_duelist_once_the_duel_starts() {
    let (shard, account) = realm("duel-outside-heal");
    shard.clear_schedule("game_duel_schedule");
    let duelist = character(&shard, &account, "Duelist", HUMAN);
    let opponent = character(&shard, &account, "Opponent", HUMAN);
    let healer = character(&shard, &account, "Healer", HUMAN);
    for guid in [duelist, opponent, healer] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    heal_spell(&shard);
    shard.assert_call("debug_set_health", &[&duelist.to_string(), "1"]);
    insert_duel(&shard, duelist, opponent, ACTIVE);

    let refused = shard.call(
        "debug_force_cast_at",
        &[
            &healer.to_string(),
            &MENDING_TOUCH.to_string(),
            &duelist.to_string(),
        ],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(!refused.status.success(), "vmangos IsValidHelpfulTarget");
    assert!(text.contains("targets allies"), "{text}");
    assert_eq!(health(&shard, duelist), 1);

    shard.assert_sql(&format!("UPDATE game_duel SET state = {REQUESTED}"));
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &healer.to_string(),
            &MENDING_TOUCH.to_string(),
            &duelist.to_string(),
        ],
    );
    assert!(
        health(&shard, duelist) > 1,
        "a Duel not yet started allows help"
    );
}

fn realm(name: &str) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"PVP\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'PVP'")[0]["id"].clone();
    (shard, account)
}

fn character(shard: &Standalone, account: &str, name: &str, race: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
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

fn enter(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection
}

/// Closes the World Session, which logs the Character out, and enters the world again.
fn relog(shard: &Standalone, connection: ReducerConnection, guid: u64) -> ReducerConnection {
    drop(connection);
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()),
        "the closed World Session logs the Character out"
    );
    enter(shard, guid)
}

/// Stormwind City (area 1519, an Alliance capital) under the terrain cell holding `x`, `y`.
fn stormwind(shard: &Standalone, x: f32, y: f32, flags: u32) {
    shard.insert_row(
        "game_area",
        &[
            ("id", &1519),
            ("area_bit", &1),
            ("flags", &flags),
            ("faction_group", &2),
            ("name", &"Stormwind City"),
        ],
    );
    let cell = |at: f32| lyracore_shared::terrain::cell_index(at).unwrap();
    support::put_terrain_cells(
        shard,
        0,
        &[support::flat_terrain_cell(cell(x), cell(y), 0.0, 1519)],
    );
}

/// Two Human Characters in the world, and Battle Ring under the terrain cell holding 0, 0.
fn arena_pair(name: &str) -> (Standalone, u64, u64) {
    let (shard, account) = realm(name);
    let fighter = character(&shard, &account, "Fighter", HUMAN);
    let rival = character(&shard, &account, "Rival", HUMAN);
    for guid in [fighter, rival] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, fighter, rival);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ALLIANCE_FACTION} WHERE guid = {rival}"
    ));
    shard.insert_row(
        "game_area",
        &[
            ("id", &BATTLE_RING),
            ("parent_area_id", &STRANGLETHORN_VALE),
            ("area_bit", &1),
            ("flags", &BATTLE_RING_FLAGS),
            ("name", &"Battle Ring"),
        ],
    );
    let cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    support::put_terrain_cells(
        &shard,
        0,
        &[support::flat_terrain_cell(cell, cell, 0.0, BATTLE_RING)],
    );
    (shard, fighter, rival)
}

/// vmangos `Player::UpdateArea` for each of `guids` at 0, 0 on map 0, as movement runs it; the
/// packed cell follows, as area spells find units by it.
fn enter_arena(shard: &Standalone, guids: &[u64]) {
    let (grid_x, grid_y) = grid_cell(0.0, 0.0);
    for guid in guids {
        shard.assert_call("debug_check_rest_at", &[&guid.to_string(), "0", "0", "0"]);
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET grid_x = {grid_x}, grid_y = {grid_y}, cell = {} \
             WHERE guid = {guid}",
            grid_cell_id(grid_x, grid_y)
        ));
    }
}

/// Whether `by` may cast ARCANE_BURST on `target`.
fn strike(shard: &Standalone, by: u64, target: u64) -> bool {
    shard
        .call(
            "debug_force_cast_at",
            &[
                &by.to_string(),
                &ARCANE_BURST.to_string(),
                &target.to_string(),
            ],
        )
        .status
        .success()
}

fn hostile_factions(shard: &Standalone, alliance: u64, horde: u64) {
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &ALLIANCE_FACTION),
                ("faction", &ALLIANCE_FACTION),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &HORDE_FACTION),
                ("faction", &HORDE_FACTION),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
    for (guid, faction) in [(alliance, ALLIANCE_FACTION), (horde, HORDE_FACTION)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
}

fn set_flagged(shard: &Standalone, guid: u64) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {guid}",
        flags(shard, guid).0 | unit_flags::PVP
    ));
}

/// A damage spell aimed at `target`; a nonzero cost is in rage, power type 1.
fn damage_spell(shard: &Standalone, spell: u32, rage_cost: u32, target: u8) {
    let power_type = u8::from(rage_cost > 0);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"PvP area burst fixture"),
            ("school_mask", &64),
            ("is_negative", &true),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &1),
            ("power_type", &power_type),
            ("cost", &rage_cost),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &E_DAMAGE),
            ("base_points", &5),
            ("target", &target),
            ("radius_yd", &10.0),
        ],
    );
}

fn absorb_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &ABSORB_SHIELD),
            ("name", &"PvP absorb shield fixture"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(ABSORB_SHIELD, 0)),
            ("spell_id", &ABSORB_SHIELD),
            ("kind", &A_ABSORB),
            ("base_points", &100_000),
            ("target", &T_SELF),
            ("p_0", &1),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
}

fn duel_spell(shard: &Standalone) {
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &DUEL_FLAG),
            ("type_id", &16),
            ("display_id", &787),
            ("name", &"PvP duel flag fixture"),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &DUEL_CHALLENGE),
            ("name", &"PvP duel challenge fixture"),
            ("range_yd", &30),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DUEL_CHALLENGE, 0)),
            ("spell_id", &DUEL_CHALLENGE),
            ("kind", &E_DUEL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &DUEL_FLAG),
            ("p_0_kind", &P_GAMEOBJECT_ENTRY),
        ],
    );
}

fn heal_spell(shard: &Standalone) {
    help_spell(shard, MENDING_TOUCH, PLAIN, T_TARGET_ALLY);
}

/// A flagged Alliance `ally` in combat beside an unflagged Alliance `helper`.
fn flagged_ally_in_combat(name: &str) -> (Standalone, u64, u64) {
    let (shard, account) = realm(name);
    let helper = character(&shard, &account, "Helper", HUMAN);
    let ally = character(&shard, &account, "Ally", HUMAN);
    for guid in [helper, ally] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    }
    hostile_factions(&shard, helper, ally);
    // The creature tick takes a unit with no combat deadline out of combat.
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ALLIANCE_FACTION}, unit_flags = {} \
         WHERE guid = {ally}",
        flags(&shard, ally).0 | unit_flags::PVP | unit_flags::IN_COMBAT
    ));
    (shard, helper, ally)
}

fn help(shard: &Standalone, helper: u64, target: u64, spell: u32) {
    shard.assert_call(
        "debug_force_cast_at",
        &[&helper.to_string(), &spell.to_string(), &target.to_string()],
    );
}

fn helper_flagged(shard: &Standalone, helper: u64) -> bool {
    flags(shard, helper).0 & unit_flags::PVP != 0
}

fn help_spell(
    shard: &Standalone,
    spell: u32,
    (attributes_ex, attributes_ex_2): (u32, u32),
    target: u8,
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"PvP help fixture"),
            ("school_mask", &2),
            ("range_yd", &30),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &1),
            ("attributes_ex", &attributes_ex),
            ("attributes_ex_2", &attributes_ex_2),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &E_HEAL),
            ("base_points", &20),
            ("target", &target),
        ],
    );
}

fn summon_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SUMMON_WOLF),
            ("name", &"PvP summon wolf fixture"),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON_WOLF, 0)),
            ("spell_id", &SUMMON_WOLF),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

fn insert_duel(shard: &Standalone, initiator: u64, challenged: u64, state: u8) {
    let at = shard.query_rows(&format!(
        "SELECT map_id, instance_id, x, y, z FROM game_world_entity WHERE guid = {challenged}"
    ));
    shard.insert_row(
        "game_duel",
        &[
            ("id", &DUEL),
            ("flag_entry", &DUEL_FLAG),
            ("initiator_guid", &initiator),
            ("challenged_guid", &challenged),
            ("map_id", &at[0]["map_id"]),
            ("instance_id", &at[0]["instance_id"]),
            ("flag_x", &at[0]["x"]),
            ("flag_y", &at[0]["y"]),
            ("flag_z", &at[0]["z"]),
            ("state", &state),
        ],
    );
}

fn timer(shard: &Standalone, guid: u64) -> Option<String> {
    shard
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_pvp_flag_timer WHERE character_guid = {guid}"
        ))
        .first()
        .map(|row| row["scheduled_id"].clone())
}

fn melee_target(shard: &Standalone, attacker: u64) -> Option<String> {
    shard
        .query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {attacker}"
        ))
        .first()
        .map(|row| row["target_guid"].clone())
}

fn duels(shard: &Standalone) -> usize {
    shard.query_rows("SELECT id FROM game_duel").len()
}

fn toggle(connection: &mut ReducerConnection, body: &[u8]) {
    connection
        .call("native_world_receive", json!([CMSG_TOGGLE_PVP, body]))
        .unwrap();
}

fn challenge(connection: &mut ReducerConnection, target: u64) -> Result<(), String> {
    let mut frame = Vec::new();
    CMSG_CAST_SPELL {
        spell: DUEL_CHALLENGE,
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
    connection
        .call(
            "native_world_receive",
            json!([CMSG_CAST_SPELL_OPCODE, &frame[6..]]),
        )
        .map(|_| ())
}

/// The refused cast's last reply: SMSG_CAST_RESULT (0x130) with the spell, status 2 and `result`.
fn cast_result(result: u8) -> String {
    let body = DUEL_CHALLENGE
        .to_le_bytes()
        .iter()
        .chain(&[2, result])
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    format!("[304, [{body}]]]")
}

fn flags(shard: &Standalone, guid: u64) -> (u32, u32) {
    let row = &shard.query_rows(&format!(
        "SELECT unit_flags, player_flags FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    (number(row, "unit_flags"), number(row, "player_flags"))
}

fn power(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "power",
    )
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "health",
    )
}

fn advance(shard: &Standalone, ticks: u32) {
    let mut left = ticks;
    while left > 0 {
        let batch = left.min(4000);
        shard.assert_call("debug_advance_roll_batch", &[&batch.to_string()]);
        left -= batch;
    }
}
