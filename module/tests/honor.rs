mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, SCENARIO_VENDOR_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec::{self, HonorView};
use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
use lyracore_shared::constants::{creature_traits, unit_flags};
use lyracore_shared::spell::taxonomy::{
    A_PERIODIC_DAMAGE, CAST_FLAG_IGNORE_RESISTANCES, E_BLINK, E_DAMAGE, E_RESURRECT,
    T_GROUND_AREA_AT_CASTER, T_SELF, T_TARGET_ALLY, T_TARGET_ENEMY,
};
use lyracore_test_support::ReducerConnection;
use serde_json::json;
use support::{actor, number, refused, Standalone, HONORLESS_TARGET};

const ALLIANCE_FACTION: u32 = 5_200_400;
const HORDE_FACTION: u32 = 5_200_401;
const STORMWIND_FACTION: u32 = 5_200_402;
const SMITE: u32 = 5_200_403;
const GROUP: u64 = 5_200_404;
const BURNING_GROUND: u32 = 5_200_405;
const LEAP: u32 = 5_200_406;
const RESURRECTION: u32 = 5_200_407;
// Faction.dbc Stormwind, one of the factions vmangos GetReputationPriceDiscount names.
const STORMWIND: u32 = 72;
const HUMAN: &str = "1";
const ORC: &str = "2";
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xdc;
const MSG_INSPECT_HONOR_STATS: u32 = 0x2d6;
const CMSG_CHAR_ENUM: u32 = 0x37;
const SMSG_CHAR_ENUM: u16 = 0x3b;
const CMSG_LOGOUT_REQUEST: u32 = 0x4b;
const PACKET_WAIT: Duration = Duration::from_secs(10);
// A level 1 Character killing a level 1 Character alone: 0.1212 * 188.3 = 22.8 honor.
const LONE_KILL_HONOR: u32 = 22;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn killing_an_enemy_character_is_an_honorable_kill_with_pvp_credit() {
    let (shard, account) = realm("honor-kill");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    let mut wire = enter(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    rivals(&shard, &[killer], &[victim]);
    wire.drain_packets();

    kill(&shard, killer, victim);

    let earned = honor(&shard, killer).expect("the kill opens the killer's honor");
    assert_eq!(count(&earned, "today_honorable_kills"), 1);
    assert_eq!(count(&earned, "today_honor"), LONE_KILL_HONOR);
    assert_eq!(count(&earned, "week_honorable_kills"), 1);
    assert_eq!(count(&earned, "week_honor"), LONE_KILL_HONOR);
    assert!(
        honor(&shard, victim).is_none(),
        "dying earns the victim nothing"
    );
    // vmangos HonorMgr::SendPVPCredit names an unranked victim with the first rank, 5.
    let mut credit = 22_i32.to_le_bytes().to_vec();
    credit.extend(victim.to_le_bytes());
    credit.extend(5_u32.to_le_bytes());
    let fields = codec::build_honor_values(
        killer,
        &HonorView {
            today_honorable_kills: 1,
            week_honorable_kills: 1,
            week_honor: LONE_KILL_HONOR,
            lifetime_honorable_kills: 1,
            ..HonorView::default()
        },
        Default::default(),
    );
    let sent = packets_until(&mut wire, &fields);
    let credits: Vec<_> = sent
        .iter()
        .filter(|(opcode, _)| *opcode == 0x028c)
        .map(|(_, body)| body.as_slice())
        .collect();
    assert_eq!(credits, [credit.as_slice()]);
    assert!(
        sent.contains(&fields),
        "the Honor tab fields reach the killer"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_shares_a_kill_among_its_members_in_reward_range() {
    let (shard, account) = realm("honor-group");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let ally = character(&shard, &account, "Ally", HUMAN);
    let straggler = character(&shard, &account, "Straggler", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    // IsWithinLootXPDist adds both default radii (0.389 each) to 74 yards.
    spawn_beside(&shard, ally, victim, 74.5);
    spawn_beside(&shard, straggler, victim, 74.8);
    rivals(&shard, &[killer, ally, straggler], &[victim]);
    group(&shard, &[killer, ally, straggler]);

    kill(&shard, killer, victim);

    // Two members in range halve the kill, and a Group of two has no bonus: 22.8 / 2 = 11.4.
    for member in [killer, ally] {
        let earned = honor(&shard, member).expect("a member in range shares the kill");
        assert_eq!(count(&earned, "today_honorable_kills"), 1);
        assert_eq!(count(&earned, "today_honor"), 11);
    }
    assert!(
        honor(&shard, straggler).is_none(),
        "a member out of reward range earns nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logging_out_clears_only_the_victims_honor_damage_history() {
    let (shard, account) = realm("honor-logout");
    let attacker = character(&shard, &account, "Attacker", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, attacker);
    spawn_beside(&shard, victim, attacker, 2.0);
    rivals(&shard, &[attacker], &[victim]);
    flag(&shard, attacker);

    let has_damage = |guid: u64| {
        !shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_honor_damage WHERE character_guid = {guid}"
            ))
            .is_empty()
    };
    for (target, source) in [(victim, attacker), (attacker, victim)] {
        shard.assert_call(
            "debug_apply_damage",
            &[&target.to_string(), "5", &source.to_string()],
        );
        assert!(has_damage(target));
    }

    shard.assert_call("debug_logout_character", &[&victim.to_string()]);

    assert!(!has_damage(victim));
    assert!(has_damage(attacker));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_kill_of_one_victim_on_one_day_is_worth_a_tenth_less() {
    let (shard, account) = realm("honor-repeat");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    rivals(&shard, &[killer], &[victim]);

    kill(&shard, killer, victim);
    shard.assert_call("debug_set_health", &[&victim.to_string(), "50"]);
    flag(&shard, victim);
    kill(&shard, killer, victim);

    let earned = honor(&shard, killer).expect("the kills open the killer's honor");
    assert_eq!(count(&earned, "today_honorable_kills"), 2);
    // 22.8 for the first kill and 0.9 * 22.8 = 20.5 for the second.
    assert_eq!(count(&earned, "today_honor"), LONE_KILL_HONOR + 20);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_by_the_tick_of_a_ground_areas_aura_is_an_honorable_kill() {
    let (shard, account) = realm("honor-ground-area-tick");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    rivals(&shard, &[killer], &[victim]);
    // Only a flagged Character's harmful area reaches another Character.
    flag(&shard, killer);
    burning_ground_spell(&shard);

    let caster = killer.to_string();
    shard.assert_call(
        "debug_force_cast_at",
        &[&caster, &BURNING_GROUND.to_string(), &caster],
    );
    shard.assert_call("debug_advance_roll_batch", &["25"]);

    assert!(dead(&shard, victim), "the first tick kills the victim");
    let earned = honor(&shard, killer).expect("the tick's damage earns the kill");
    assert_eq!(count(&earned, "today_honorable_kills"), 1);
    assert_eq!(count(&earned, "today_honor"), LONE_KILL_HONOR);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_grey_victim_is_no_honorable_kill() {
    let (shard, account) = realm("honor-grey");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    shard.assert_call("debug_set_level", &[&killer.to_string(), "60"]);
    rivals(&shard, &[killer], &[victim]);

    kill(&shard, killer, victim);

    assert!(
        honor(&shard, killer).is_none(),
        "vmangos Player::IsHonorOrXPTarget: a level 1 victim is grey to a level 60 killer"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_victim_with_honorless_target_is_no_honorable_kill() {
    let (shard, account) = realm("honor-honorless");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    rivals(&shard, &[killer], &[victim]);
    support::honorless_target_spell(&shard, shard.shard_name());
    shard.assert_call(
        "debug_force_cast",
        &[&victim.to_string(), &HONORLESS_TARGET.to_string()],
    );
    assert!(support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        victim
    ));

    kill(&shard, killer, victim);

    assert!(
        honor(&shard, killer).is_none(),
        "vmangos Player::RewardHonorOnDeath pays nothing for a victim with NO_PVP_CREDIT"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_to_another_map_into_an_enemy_capital_casts_honorless_target() {
    let (shard, account) = realm("honor-teleport");
    let raider = character(&shard, &account, "Raider", ORC);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 1, x = 300.0, y = 300.0, z = 30.0 WHERE guid = {raider}"
    ));
    support::honorless_target_spell(&shard, shard.shard_name());
    stormwind(&shard, 0.0, 0.0);
    let mut wire = enter(&shard, raider);
    assert!(
        !support::holds_honorless_target(&shard, shard.shard_name(), raider),
        "a login casts nothing"
    );

    shard.assert_call(
        "debug_teleport",
        &[&raider.to_string(), "0", "0.0", "0.0", "0.0", "0.0"],
    );
    wire.call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();

    assert!(
        support::holds_honorless_target(&shard, shard.shard_name(), raider),
        "vmangos DELAYED_CAST_HONORLESS_TARGET in a PvP-enforced area"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_on_one_map_casts_honorless_target_on_the_living_only() {
    let (shard, account) = realm("honor-near-teleport");
    let raider = character(&shard, &account, "Raider", ORC);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = 500.0, y = 500.0, z = 30.0 WHERE guid = {raider}"
    ));
    support::honorless_target_spell(&shard, shard.shard_name());
    stormwind(&shard, 10.0, 10.0);
    let _wire = enter(&shard, raider);

    // vmangos Unit::AddSpellAuraHolder drops the Aura on a ghost.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true WHERE guid = {raider}"
    ));
    teleport_into_stormwind(&shard, raider);
    assert!(!support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        raider
    ));

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = false WHERE guid = {raider}"
    ));
    teleport_into_stormwind(&shard, raider);
    assert!(support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        raider
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_leap_inside_an_enemy_capital_casts_no_honorless_target() {
    let (shard, account) = realm("honor-leap");
    let raider = character(&shard, &account, "Raider", ORC);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = 10.0, y = 10.0, z = 0.0, orientation = 0.0 \
         WHERE guid = {raider}"
    ));
    support::honorless_target_spell(&shard, shard.shard_name());
    leap_spell(&shard);
    stormwind(&shard, 10.0, 10.0);
    let _wire = enter(&shard, raider);

    shard.assert_call(
        "debug_force_cast",
        &[&raider.to_string(), &LEAP.to_string()],
    );

    assert!((position(&shard, raider).1 - 15.0).abs() < 0.1, "it leapt");
    assert!(
        !support::holds_honorless_target(&shard, shard.shard_name(), raider),
        "vmangos Unit::NearTeleportTo keeps combat and casts nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_resurrection_from_a_player_in_an_enemy_capital_casts_honorless_target() {
    let (shard, account) = realm("honor-resurrection");
    let raider = character(&shard, &account, "Raider", ORC);
    let healer = character(&shard, &account, "Healer", ORC);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = 10.0, y = 10.0, z = 0.0 WHERE guid = {raider}"
    ));
    spawn(&shard, raider);
    spawn_beside(&shard, healer, raider, 1.0);
    support::honorless_target_spell(&shard, shard.shard_name());
    resurrection_spell(&shard);
    stormwind(&shard, 10.0, 10.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = {raider}"
    ));
    shard.assert_call(
        "debug_cast_at",
        &[
            &healer.to_string(),
            &RESURRECTION.to_string(),
            &raider.to_string(),
        ],
    );

    shard.assert_call("debug_resurrect_response", &[&raider.to_string(), "true"]);

    assert!(!dead(&shard, raider));
    assert!(support::holds_honorless_target(
        &shard,
        shard.shard_name(),
        raider
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_civilian_with_no_experience_multiplier_is_a_dishonorable_kill() {
    let (shard, account) = realm("honor-civilian-zero-xp");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET civilian = true, traits = {} \
         WHERE entry = {TEST_WOLF_ENTRY}",
        creature_traits::ZERO_XP_MULTIPLIER
    ));
    tagged_wolf(&shard, killer);

    kill_wolf(&shard, killer);

    let earned = honor(&shard, killer).expect("the level 1 civilian is not grey, but counts");
    assert_eq!(count(&earned, "today_dishonorable_kills"), 1);
    let experience = &shard.query_rows(&format!(
        "SELECT xp FROM game_world_entity WHERE guid = {killer}"
    ))[0];
    assert_eq!(experience["xp"], "0", "the kill gives no experience");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lone_tagger_gets_a_racial_leaders_honor_dead_and_out_of_reward_range() {
    let (shard, account) = realm("honor-lone-tagger");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET racial_leader = true WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    tagged_wolf(&shard, killer);
    let (_, x, _, _) = position(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, dead = true WHERE guid = {killer}",
        x + 500.0
    ));

    kill_wolf(&shard, killer);

    let earned = honor(&shard, killer).expect("vmangos Unit::Kill still rewards the tagger");
    assert_eq!(count(&earned, "week_honor"), 488);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tagger_that_has_since_joined_a_group_gets_no_honor_out_of_reward_range() {
    let (shard, account) = realm("honor-late-group");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let friend = character(&shard, &account, "Friend", HUMAN);
    spawn(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET racial_leader = true WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    tagged_wolf(&shard, killer);
    group(&shard, &[killer, friend]);
    let (_, x, _, _) = position(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {killer}",
        x + 500.0
    ));

    kill_wolf(&shard, killer);

    assert!(
        honor(&shard, killer).is_none(),
        "vmangos RewardGroupAtKill skips a member out of range"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_defense_takes_a_line_from_honor_rank_15_and_names_the_speakers_rank() {
    let (shard, account) = realm("honor-world-defense");
    let officer = character(&shard, &account, "Officer", HUMAN);
    let mut wire = enter(&shard, officer);
    let join = json!({
        "channel_name": "WorldDefense",
        "password": "",
        "target_guid": 0,
        "target_name": "",
        "target_race": 0,
        "target_ignores_actor": false,
        "speaker": { "race": 1, "chat_tag": 0 },
    });
    shard.assert_call(
        "realm_channel_op",
        &[&actor(officer), "0", &join.to_string()],
    );
    let say = json!({
        "kind": 0x0E,
        "language": 7,
        "channel_name": "WorldDefense",
        "target_guid": 0,
        "message": "inc",
        "speaker": { "race": 1, "chat_tag": 0 },
    })
    .to_string();

    // 44,000 rank points are Honor Rank 14, and 45,000 are 15.
    set_honor(&shard, officer, "44000.0", 0, 0);
    refused(
        &shard,
        "realm_chat",
        &[&actor(officer), &say],
        "chat:channel:muted",
    );
    set_honor(&shard, officer, "45000.0", 0, 0);
    wire.drain_packets();
    shard.assert_call("realm_chat", &[&actor(officer), &say]);

    let line = codec::build_realm_chat_line(
        0x0E,
        officer,
        7,
        0,
        "WorldDefense".to_string(),
        "inc".to_string(),
        15,
    )
    .unwrap();
    let line =
        lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(line)))
            .unwrap();
    let line = (line.opcode, line.body);
    assert!(packets_until(&mut wire, &line).contains(&line));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_character_list_marks_a_character_that_has_held_an_honor_rank() {
    let (shard, account) = realm("honor-character-list");
    let ranked = character(&shard, &account, "Ranked", HUMAN);
    character(&shard, &account, "Unranked", HUMAN);
    let mut wire = enter(&shard, ranked);
    set_honor(&shard, ranked, "2050.0", 0, 0);
    set_honor(&shard, ranked, "0.0", 0, 0);
    // Resting, the logout is instant.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {ranked}"
    ));
    wire.call("native_world_receive", json!([CMSG_LOGOUT_REQUEST, []]))
        .unwrap();

    let reply = wire
        .call("native_world_receive", json!([CMSG_CHAR_ENUM, []]))
        .unwrap();

    let body = &reply
        .packets()
        .iter()
        .find(|packet| packet.opcode == Some(SMSG_CHAR_ENUM))
        .expect("the Character list is answered")
        .body;
    let mut frame = u16::try_from(body.len() + 2)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    frame.extend_from_slice(&SMSG_CHAR_ENUM.to_le_bytes());
    frame.extend_from_slice(body);
    let ServerOpcodeMessage::SMSG_CHAR_ENUM(list) =
        ServerOpcodeMessage::read_unencrypted(&mut frame.as_slice()).unwrap()
    else {
        panic!("the reply is not a Character list");
    };
    let flags = |name: &str| {
        let listed = list.characters.iter().find(|c| c.name == name);
        listed.expect("the Character is listed").flags.as_int()
    };
    // vmangos CHARACTER_FLAG_HAS_PVP_RANK, kept after the rank held now is lost.
    assert_eq!(flags("Ranked"), 0x200);
    assert_eq!(flags("Unranked"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn killing_a_grey_civilian_is_a_dishonorable_kill_that_costs_rank_points() {
    let (shard, account) = realm("honor-civilian");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let mut wire = enter(&shard, killer);
    shard.assert_call("debug_set_level", &[&killer.to_string(), "60"]);
    // 2050 rank points are the second rank, byte 6; a level 60 killer loses 100 of them.
    set_honor(&shard, killer, "2050.0", 0, 0);
    assert_eq!(rank_byte(&shard, killer), 6);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET civilian = true WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let civilian = tagged_wolf(&shard, killer);
    wire.drain_packets();

    kill_wolf(&shard, killer);

    let earned = honor(&shard, killer).expect("the kill is counted");
    assert_eq!(count(&earned, "today_dishonorable_kills"), 1);
    assert_eq!(count(&earned, "week_dishonorable_kills"), 1);
    assert_eq!(count(&earned, "today_honorable_kills"), 0);
    assert_eq!(number::<f32>(&earned, "rank_points"), 1950.0);
    assert_eq!(count(&earned, "highest_rank"), 6, "the highest rank stays");
    assert_eq!(
        rank_byte(&shard, killer),
        5,
        "viewers read the lower rank from PLAYER_BYTES_3"
    );
    let credit = codec::build_pvp_credit(-100, civilian, 0);
    assert!(
        packets_until(&mut wire, &credit).contains(&credit),
        "SMSG_PVP_CREDIT carries the negative honor"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_civilian_that_yields_experience_is_no_dishonorable_kill() {
    let (shard, account) = realm("honor-civilian-xp");
    let killer = character(&shard, &account, "Killer", HUMAN);
    spawn(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET civilian = true WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    tagged_wolf(&shard, killer);

    kill_wolf(&shard, killer);

    assert!(
        honor(&shard, killer).is_none(),
        "vmangos Player::RewardHonor: a level 1 civilian is not grey to a level 1 killer"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn killing_a_racial_leader_is_an_honorable_kill_worth_488() {
    let (shard, account) = realm("honor-leader");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let mut wire = enter(&shard, killer);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET racial_leader = true WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let leader = tagged_wolf(&shard, killer);
    wire.drain_packets();

    kill_wolf(&shard, killer);

    let earned = honor(&shard, killer).expect("the kill is counted");
    assert_eq!(count(&earned, "today_honorable_kills"), 1);
    assert_eq!(count(&earned, "week_honor"), 488);
    // vmangos HonorMgr::SendPVPCredit names a racial leader with rank 19.
    let credit = codec::build_pvp_credit(488, leader, 19);
    assert!(packets_until(&mut wire, &credit).contains(&credit));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rank_shows_to_viewers_at_world_entry_and_honor_answers_a_friends_inspect() {
    let (shard, account) = realm("honor-inspect");
    let ranked = character(&shard, &account, "Ranked", HUMAN);
    let friend = character(&shard, &account, "Friend", HUMAN);
    // 5200 rank points are the third rank, byte 7, 200 of 5000 points into it: bar 10.
    set_honor(&shard, ranked, "5200.0", 20, 3000);
    shard.assert_sql(&format!(
        "UPDATE game_character_honor SET standing = 42 WHERE character_guid = {ranked}"
    ));
    spawn(&shard, ranked);
    assert_eq!(
        rank_byte(&shard, ranked),
        7,
        "world entry stamps the rank byte before viewers build the CREATE"
    );
    let mut wire = enter(&shard, friend);
    wire.drain_packets();

    wire.call(
        "native_world_receive",
        json!([MSG_INSPECT_HONOR_STATS, ranked.to_le_bytes().to_vec()]),
    )
    .unwrap();

    let view = HonorView {
        last_week_standing: 42,
        week_honorable_kills: 20,
        week_honor: 3000,
        lifetime_honorable_kills: 20,
        highest_rank: 7,
        rank_progress: 10,
        ..HonorView::default()
    };
    let stats = codec::build_inspect_honor_stats(ranked, &view);
    assert!(
        packets_until(&mut wire, &stats).contains(&stats),
        "MSG_INSPECT_HONOR_STATS answers with the target's honor"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_day_roll_moves_todays_kills_and_honor_to_yesterday() {
    let (shard, account) = realm("honor-day");
    let killer = character(&shard, &account, "Killer", HUMAN);
    let victim = character(&shard, &account, "Victim", ORC);
    spawn(&shard, killer);
    spawn_beside(&shard, victim, killer, 2.0);
    rivals(&shard, &[killer], &[victim]);
    kill(&shard, killer, victim);

    shard.assert_call("debug_roll_honor_day", &[]);

    let rolled = honor(&shard, killer).expect("the killer keeps its honor");
    assert_eq!(count(&rolled, "today_honorable_kills"), 0);
    assert_eq!(count(&rolled, "today_honor"), 0);
    assert_eq!(count(&rolled, "yesterday_honorable_kills"), 1);
    assert_eq!(count(&rolled, "yesterday_honor"), LONE_KILL_HONOR);
    assert_eq!(
        count(&rolled, "week_honor"),
        LONE_KILL_HONOR,
        "the week keeps it"
    );

    shard.assert_call("debug_roll_honor_day", &[]);
    let lapsed = honor(&shard, killer).expect("the killer keeps its honor");
    assert_eq!(count(&lapsed, "yesterday_honorable_kills"), 0);
    assert_eq!(count(&lapsed, "yesterday_honor"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_weekly_pass_ranks_each_team_and_turns_standings_into_rank_points() {
    let (shard, account) = realm("honor-week");
    let first = character(&shard, &account, "First", HUMAN);
    let second = character(&shard, &account, "Second", HUMAN);
    let idle = character(&shard, &account, "Idle", HUMAN);
    let horde = character(&shard, &account, "Horde", ORC);
    spawn(&shard, first);
    set_honor(&shard, first, "0.0", 20, 1000);
    set_honor(&shard, second, "0.0", 20, 400);
    // Fourteen kills are one short of the minimum for a standing.
    set_honor(&shard, idle, "10000.0", 14, 5000);
    set_honor(&shard, horde, "0.0", 15, 900);

    shard.assert_call("debug_roll_honor_week", &[]);

    // A pool of two: the top scorer earns 5000 and 400 honor earns 640 (honor/standing.rs).
    let top = honor(&shard, first).expect("the pass keeps the row");
    assert_eq!(count(&top, "standing"), 1);
    assert_eq!(number::<f32>(&top, "rank_points"), 5000.0);
    assert_eq!(count(&top, "highest_rank"), 7);
    assert_eq!(count(&top, "last_week_honorable_kills"), 20);
    assert_eq!(count(&top, "last_week_honor"), 1000);
    assert_eq!(count(&top, "stored_honorable_kills"), 20);
    assert_eq!(count(&top, "week_honorable_kills"), 0);
    assert_eq!(count(&top, "week_honor"), 0);
    assert_eq!(
        rank_byte(&shard, first),
        7,
        "a Character in the world shows its new rank"
    );
    let runner_up = honor(&shard, second).expect("the pass keeps the row");
    assert_eq!(count(&runner_up, "standing"), 2);
    assert_eq!(number::<f32>(&runner_up, "rank_points"), 640.0);
    assert_eq!(count(&runner_up, "highest_rank"), 5);
    // Without a standing the rank points only decay: 10000 - 2000 / 2.
    let decayed = honor(&shard, idle).expect("the pass keeps the row");
    assert_eq!(count(&decayed, "standing"), 0);
    assert_eq!(number::<f32>(&decayed, "rank_points"), 9000.0);
    assert_eq!(count(&decayed, "highest_rank"), 8);
    assert_eq!(count(&decayed, "last_week_honorable_kills"), 14);
    // The other team has its own standings; a pool of one earns 3000.
    let lone = honor(&shard, horde).expect("the pass keeps the row");
    assert_eq!(count(&lone, "standing"), 1);
    assert_eq!(number::<f32>(&lone, "rank_points"), 3000.0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_operator_can_set_the_weekly_kill_minimum_decay_and_faction_pool() {
    let (shard, account) = realm("honor-settings");
    let ranked = character(&shard, &account, "Ranked", HUMAN);
    let idle = character(&shard, &account, "Idle", HUMAN);
    shard.assert_call("set_honor_config", &["0", "2", "5", "0.1", "2", "false"]);
    set_honor(&shard, ranked, "0.0", 5, 1000);
    set_honor(&shard, idle, "10000.0", 4, 2000);
    shard.assert_call("debug_roll_honor_week", &[]);

    // A fixed pool of two gives the lone qualifier the sixth bracket.
    let top = honor(&shard, ranked).unwrap();
    assert_eq!(count(&top, "standing"), 1);
    assert_eq!(number::<f32>(&top, "rank_points"), 5000.0);
    let inactive = honor(&shard, idle).unwrap();
    assert_eq!(count(&inactive, "standing"), 0);
    assert_eq!(number::<f32>(&inactive, "rank_points"), 9500.0);

    // Restoring the patch defaults requires fifteen kills again.
    shard.assert_call("set_honor_config", &["0", "2", "0", "0.2", "0", "false"]);
    set_honor(&shard, ranked, "0.0", 5, 1000);
    shard.assert_call("debug_roll_honor_week", &[]);
    assert_eq!(count(&honor(&shard, ranked).unwrap(), "standing"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn city_protector_uses_the_best_stored_standing_per_race_before_the_weekly_flush() {
    let (shard, account) = realm("honor-title");
    let first = character(&shard, &account, "First", HUMAN);
    let second = character(&shard, &account, "Second", HUMAN);
    let orc = character(&shard, &account, "Orcish", ORC);
    spawn(&shard, first);
    spawn(&shard, second);
    let title = |guid| {
        let bytes: u32 = number(
            &shard.query_rows(&format!(
                "SELECT player_bytes_3 FROM game_world_entity WHERE guid = {guid}"
            ))[0],
            "player_bytes_3",
        );
        (bytes >> 16) & 0xff
    };
    shard.assert_call("set_honor_config", &["3", "0", "0", "0.2", "0", "true"]);
    set_honor(&shard, first, "0.0", 15, 1000);
    set_honor(&shard, second, "0.0", 15, 500);
    set_honor(&shard, orc, "0.0", 15, 600);
    shard.assert_call("debug_roll_honor_week", &[]);
    assert_eq!(title(first), 0);

    set_honor(&shard, second, "0.0", 15, 800);
    shard.assert_call("debug_roll_honor_week", &[]);
    spawn(&shard, orc);
    assert_eq!((title(first), title(second), title(orc)), (1, 0, 2));
    assert_eq!(rank_byte(&shard, first), 6);

    shard.assert_call("debug_roll_honor_week", &[]);
    assert_eq!((title(first), title(second), title(orc)), (0, 1, 0));
    shard.assert_call("set_honor_config", &["3", "0", "0", "0.2", "0", "false"]);
    assert_eq!(title(second), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_vendor_asks_an_honor_rank_item_for_the_rank_held_now() {
    let (shard, buyer, vendor) = vendor_stage("honor-vendor-rank");
    // Rank byte 7 is the third rank.
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET required_honor_rank = 7, required_level = 1 \
         WHERE entry = {FIXTURE_JERKY}"
    ));

    let refusal = buy(&shard, buyer, vendor).unwrap_err();
    assert!(
        refusal.contains("purchase requires honor rank"),
        "{refusal}"
    );

    set_honor(&shard, buyer, "5000.0", 0, 0);
    buy(&shard, buyer, vendor).unwrap();

    // vmangos Player::BuyItemFromVendor reads the current rank at 1.12, not the highest.
    set_honor(&shard, buyer, "100.0", 0, 0);
    let refusal = buy(&shard, buyer, vendor).unwrap_err();
    assert!(
        refusal.contains("purchase requires honor rank"),
        "{refusal}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_capital_faction_vendor_takes_a_tenth_off_from_the_third_rank() {
    let (shard, buyer, vendor) = vendor_stage("honor-vendor-discount");
    let money = |shard: &Standalone| -> u32 {
        number(
            &shard.query_rows(&format!(
                "SELECT money FROM game_world_entity WHERE guid = {buyer}"
            ))[0],
            "money",
        )
    };

    // Rank byte 6, the second rank, pays the full 100 copper.
    set_honor(&shard, buyer, "2000.0", 0, 0);
    let before = money(&shard);
    buy(&shard, buyer, vendor).unwrap();
    assert_eq!(before - money(&shard), 100);

    set_honor(&shard, buyer, "5000.0", 0, 0);
    let before = money(&shard);
    buy(&shard, buyer, vendor).unwrap();
    assert_eq!(
        before - money(&shard),
        90,
        "vmangos GetReputationPriceDiscount"
    );

    shard.assert_sql(&format!(
        "UPDATE game_faction_template SET faction = {STORMWIND_FACTION} WHERE id = {STORMWIND_FACTION}"
    ));
    let before = money(&shard);
    buy(&shard, buyer, vendor).unwrap();
    assert_eq!(
        before - money(&shard),
        100,
        "another faction's vendor gives no rank discount"
    );
}

fn realm(name: &str) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    // Orcs share the seeded Human home. Without its continent, login attempts
    // to repair the bind from an Orc starting position the fixture lacks.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"HONOR\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'HONOR'")[0]["id"].clone();
    // With no roll armed and the virtual clock stopped, only the debug rolls move a day or a week.
    shard.clear_schedule("game_honor_roll_schedule");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    // No creature acts on the stopped clock; the seeded wolf goes so that a test's own is unique.
    for table in ["game_creature_spawn", "game_world_entity"] {
        shard.assert_sql(&format!(
            "DELETE FROM {table} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
    smite_spell(&shard);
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

fn spawn(shard: &Standalone, guid: u64) {
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
}

fn position(shard: &Standalone, guid: u64) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

/// Brings `guid` into the world `offset` yards along +x from `anchor`, whatever its race's start.
fn spawn_beside(shard: &Standalone, guid: u64, anchor: u64, offset: f32) {
    let (map_id, x, y, z) = position(shard, anchor);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
    spawn(shard, guid);
}

/// Makes the two sides hostile and flags the Horde side, so the Alliance side may attack it.
fn rivals(shard: &Standalone, alliance: &[u64], horde: &[u64]) {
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
    for (side, faction) in [(alliance, ALLIANCE_FACTION), (horde, HORDE_FACTION)] {
        for guid in side {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
            ));
        }
    }
    for &guid in horde {
        flag(shard, guid);
    }
}

fn flag(shard: &Standalone, guid: u64) {
    let flags: u32 = number(
        &shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "unit_flags",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {guid}",
        flags | unit_flags::PVP
    ));
}

fn group(shard: &Standalone, members: &[u64]) {
    shard.insert_row(
        "game_group",
        &[("group_id", &GROUP), ("leader_guid", &members[0])],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in (GROUP * 1_000..).zip(members) {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &GROUP),
                ("character_guid", character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
}

/// A damage spell that kills a level 1 Character in a cast or two.
fn smite_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SMITE),
            ("name", &"Honor kill fixture"),
            ("school_mask", &64),
            ("is_negative", &true),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SMITE, 0)),
            ("spell_id", &SMITE),
            ("kind", &E_DAMAGE),
            ("base_points", &500),
            ("target", &T_TARGET_ENEMY),
            ("radius_yd", &10.0),
        ],
    );
}

/// A Ground Area on its caster whose Aura ticks 500 damage a second for 6 s.
fn burning_ground_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &BURNING_GROUND),
            ("name", &"Honor ground area fixture"),
            ("school_mask", &4),
            ("is_negative", &true),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &1),
            ("duration_ms", &6_000),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(BURNING_GROUND, 0)),
            ("spell_id", &BURNING_GROUND),
            ("kind", &A_PERIODIC_DAMAGE),
            ("base_points", &500),
            ("period_ms", &1_000),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("radius_yd", &10.0),
        ],
    );
}

/// Stormwind City (area 1519, an Alliance capital) under the terrain cell holding `x`, `y`.
fn stormwind(shard: &Standalone, x: f32, y: f32) {
    // DBCEnums.h AREA_FLAG_CAPITAL 0x100 with the flags Stormwind carries.
    shard.insert_row(
        "game_area",
        &[
            ("id", &1519),
            ("area_bit", &1),
            ("flags", &312),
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

fn teleport_into_stormwind(shard: &Standalone, guid: u64) {
    shard.assert_call(
        "debug_teleport",
        &[&guid.to_string(), "0", "10.0", "10.0", "0.0", "0.0"],
    );
}

fn resurrection_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &RESURRECTION),
            ("name", &"Honor resurrection fixture"),
            ("spell_level", &1),
            ("gcd_ms", &0),
            ("range_yd", &40),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(RESURRECTION, 0)),
            ("spell_id", &RESURRECTION),
            ("kind", &E_RESURRECT),
            ("target", &T_TARGET_ALLY),
            ("base_points", &50),
        ],
    );
}

/// A self-targeted spell leap of 5 yards.
fn leap_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &LEAP),
            ("name", &"Honor leap fixture"),
            ("spell_level", &1),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(LEAP, 0)),
            ("spell_id", &LEAP),
            ("kind", &E_BLINK),
            ("target", &T_SELF),
            ("radius_yd", &5.0),
        ],
    );
}

fn dead(shard: &Standalone, guid: u64) -> bool {
    shard.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {guid}"
    ))[0]["dead"]
        == "true"
}

fn kill(shard: &Standalone, killer: u64, victim: u64) {
    for _ in 0..40 {
        if dead(shard, victim) {
            return;
        }
        shard.assert_call(
            "debug_force_cast_at",
            &[&killer.to_string(), &SMITE.to_string(), &victim.to_string()],
        );
    }
    assert!(dead(shard, victim), "the victim survived forty casts");
}

/// A level 1 test wolf beside `killer` that `killer` has tagged.
fn tagged_wolf(shard: &Standalone, killer: u64) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&killer.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolves = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(wolves.len(), 1, "the kill target must be unique");
    let wolf: u64 = number(&wolves[0], "guid");
    for table in ["game_creature_quest_tap", "game_creature_quest_tap_member"] {
        shard.insert_row(
            table,
            &[("creature_guid", &wolf), ("character_guid", &killer)],
        );
    }
    wolf
}

fn kill_wolf(shard: &Standalone, killer: u64) {
    shard.assert_call(
        "debug_kill_nearest",
        &[&killer.to_string(), &TEST_WOLF_ENTRY.to_string()],
    );
}

fn set_honor(shard: &Standalone, guid: u64, rank_points: &str, week_kills: u32, week_honor: u32) {
    shard.assert_call(
        "debug_set_honor",
        &[
            &guid.to_string(),
            rank_points,
            &week_kills.to_string(),
            &week_honor.to_string(),
        ],
    );
}

fn honor(shard: &Standalone, guid: u64) -> Option<BTreeMap<String, String>> {
    shard
        .query_rows(&format!(
            "SELECT rank_points, highest_rank, standing, stored_honorable_kills, \
             stored_dishonorable_kills, last_week_honorable_kills, last_week_honor, \
             week_honorable_kills, week_dishonorable_kills, week_honor, today_honorable_kills, \
             today_dishonorable_kills, today_honor, yesterday_honorable_kills, yesterday_honor \
             FROM game_character_honor WHERE character_guid = {guid}"
        ))
        .into_iter()
        .next()
}

fn count(row: &BTreeMap<String, String>, column: &str) -> u32 {
    number(row, column)
}

/// The Honor Rank viewers read: byte 3 of PLAYER_BYTES_3.
fn rank_byte(shard: &Standalone, guid: u64) -> u32 {
    let bytes: u32 = number(
        &shard.query_rows(&format!(
            "SELECT player_bytes_3 FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "player_bytes_3",
    );
    bytes >> 24
}

/// The packets `wire` received, read until `wanted` arrives or ten seconds pass.
fn packets_until(wire: &mut ReducerConnection, wanted: &(u16, Vec<u8>)) -> Vec<(u16, Vec<u8>)> {
    let deadline = Instant::now() + PACKET_WAIT;
    let mut packets = Vec::new();
    while !packets.contains(wanted) && Instant::now() < deadline {
        let batch = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
        packets.extend(
            batch
                .into_iter()
                .filter_map(|packet| packet.opcode.map(|opcode| (opcode, packet.body))),
        );
    }
    packets
}

/// A buyer beside the scenario vendor, here of the Stormwind faction, selling jerky at 100 copper.
fn vendor_stage(name: &str) -> (Standalone, u64, u64) {
    let (shard, account) = realm(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let buyer = character(&shard, &account, "Buyer", HUMAN);
    spawn(&shard, buyer);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &buyer.to_string(),
            &SCENARIO_VENDOR_ENTRY.to_string(),
            "2.0",
        ],
    );
    let vendor: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .unwrap();
    shard.insert_row(
        "game_faction_template",
        &[("id", &STORMWIND_FACTION), ("faction", &STORMWIND)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {STORMWIND_FACTION} WHERE guid = {vendor}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 50000 WHERE guid = {buyer}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET buy_price = 100, buy_count = 1, max_stack = 20 \
         WHERE entry = {FIXTURE_JERKY}"
    ));
    (shard, buyer, vendor)
}

fn buy(shard: &Standalone, buyer: u64, vendor: u64) -> Result<(), String> {
    let output = shard.call(
        "debug_buy_item",
        &[
            &buyer.to_string(),
            &vendor.to_string(),
            &FIXTURE_JERKY.to_string(),
            "1",
        ],
    );
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}
