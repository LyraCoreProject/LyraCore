mod support;

use std::io::Cursor;

use lyracore_package_delta::{packed_gameobject_spawn_guid, packed_spell_effect_id};
use lyracore_shared::battleground::ARATHI_BASIN_MAP;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_IMMUNITY, A_MOUNTED, E_BLINK, E_DAMAGE, E_SUMMON_PET, E_SUMMON_PLAYER, P_DISPLAY_ID,
    P_ENTRY, P_FLAG, P_RAW, P_SCHOOL_MASK, T_SELF, T_TARGET_ALLY, T_TARGET_ENEMY,
};
use lyracore_test_support::ReducerConnection;
use serde_json::json;
use support::{number, refused, stage_group, Row, Standalone};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags, CMSG_CAST_SPELL,
};

const WARSONG_GULCH: u32 = 489;
// vmangos `STATUS_WAIT_QUEUE` to `STATUS_WAIT_LEAVE`.
const WAIT_QUEUE: u32 = 1;
const WAIT_JOIN: u32 = 2;
const IN_PROGRESS: u32 = 3;
const WAIT_LEAVE: u32 = 4;
// The first test Character `debug_fill_battleground_queue` stages; Alliance comes first.
const FILLED: u64 = 489_000_000;
const FLAG_STAND: u8 = 24;
const LEADER: u64 = 5001;
const MEMBER: u64 = 5002;
const SILVERWING_FLAG: u32 = 179_830;
const WARSONG_FLAG: u32 = 179_831;
const WARSONG_FLAG_GROUND: u32 = 179_786;
const DESERTER: u32 = 26013;
// The Aura an Alliance Character carries the Horde flag under.
const WARSONG_FLAG_AURA: u32 = 23333;
// `game_spell.aura_interrupt` bits 3 to 6: mount, leave world, stealth, invulnerability.
const FLAG_AURA_INTERRUPT: u16 = 0x78;
const MOUNT_FIXTURE: u32 = 5_489_001;
const IMMUNITY_FIXTURE: u32 = 5_489_002;
const SUMMON_FIXTURE: u32 = 5_489_003;
const PROTECTION_FIXTURE: u32 = 5_489_006;
// vmangos SPELL_AURA_MOD_INVISIBILITY, SPELL_AURA_FEIGN_DEATH and SPELL_AURA_MOD_UNATTACKABLE.
const HIDING_FIXTURES: [(u32, i32); 3] = [(5_489_007, 18), (5_489_008, 66), (5_489_009, 93)];
const DIPLOMACY_FIXTURE: u32 = 5_489_011;
// vmangos SPELL_AURA_MOD_REPUTATION_GAIN.
const SOURCE_REPUTATION_GAIN: i32 = 156;
const SILVERWING_SENTINELS: u32 = 890;
const ALL_SCHOOLS: i32 = 0x7F;
// vmangos SPELL_AURA_SCHOOL_IMMUNITY, the source aura an immunity Aura keeps in `p1`.
const SOURCE_SCHOOL_IMMUNITY: i32 = 39;
const DOOR: u8 = 0;
const GATE: u32 = 179_918;
const DOOR_EVENT: u8 = 254;
const WARSONG_GULCH_ZONE: u32 = 3277;
const UNPLACED_TRIGGER: u32 = 5_489_010;
const SMITE_FIXTURE: u32 = 5_489_004;
const PET_FIXTURE: u32 = 5_489_005;
const PET_ENTRY: u32 = 5_489_030;
const ALLIANCE_FACTION: u32 = 5_489_020;
const HORDE_FACTION: u32 = 5_489_021;
// vmangos `BG_WSG_FlagCapturedHonor` and `BG_WSG_WinMatchHonor` in the level 60 bracket.
const CAPTURE_HONOR: u32 = 396;
const WIN_HONOR: u32 = 198;
const MSG_PVP_LOG_DATA: u16 = 0x02E0;
// Each side starts beside the other side's flag, so a test Character reaches it without moving.
const ALLIANCE_START: [f32; 3] = [1523.0, 1481.0, 352.0];
const HORDE_START: [f32; 3] = [933.0, 1433.0, 345.0];
const SMSG_BATTLEFIELD_STATUS: u16 = 0x02D4;
const CMSG_BATTLEFIELD_PORT: u32 = 0x02D5;
const CMSG_LEAVE_BATTLEFIELD: u32 = 0x02E1;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xDC;
const CMSG_CAST_SPELL_OPCODE: u32 = 0x12E;
const CMSG_MESSAGECHAT: u32 = 0x95;
const CMSG_GROUP_DISBAND: u32 = 0x7B;
const CMSG_GROUP_UNINVITE: u32 = 0x75;
const CMSG_GROUP_UNINVITE_GUID: u32 = 0x76;
const SMSG_PARTY_COMMAND_RESULT: u16 = 0x7F;
const CMSG_GROUP_RAID_CONVERT: u32 = 0x28E;
const SMSG_CLIENT_CONTROL_UPDATE: u16 = 0x0159;
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;

fn graveyard(shard: &Standalone, map: u32, id: u32, at: [f32; 3]) {
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &id),
            ("map_id", &map),
            ("x", &at[0]),
            ("y", &at[1]),
            ("z", &at[2]),
            ("o", &0.0),
            ("name", &"Battleground fixture"),
        ],
    );
}

fn spawn_object(shard: &Standalone, entry: u32, type_id: u8, at: [f32; 3]) {
    let args = [
        entry.to_string(),
        type_id.to_string(),
        "1".into(),
        "0".into(),
        WARSONG_GULCH.to_string(),
        at[0].to_string(),
        at[1].to_string(),
        at[2].to_string(),
        "0".into(),
        "0".into(),
        "0".into(),
        "0".into(),
    ];
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    shard.assert_call("debug_spawn_gameobject", &args);
}

fn bind_event(shard: &Standalone, entry: u32, event: u8) {
    shard.insert_row(
        "game_battleground_spawn",
        &[
            ("id", &(u32::from(event) + 1)),
            ("map_id", &WARSONG_GULCH),
            ("spawn", &packed_gameobject_spawn_guid(entry)),
            ("is_gameobject", &true),
            ("event", &event),
            ("variant", &0),
        ],
    );
}

fn flag(shard: &Standalone, entry: u32, event: u8, at: [f32; 3]) {
    spawn_object(shard, entry, FLAG_STAND, [at[0] + 1.0, at[1], at[2]]);
    bind_event(shard, entry, event);
}

fn template(shard: &Standalone, kind: u8, map: u32, min_per_team: u32, starts: [u32; 2]) {
    shard.insert_row(
        "game_battleground_template",
        &[
            ("kind", &kind),
            ("map_id", &map),
            ("min_players_per_team", &min_per_team),
            ("max_players_per_team", &10),
            ("min_level", &1),
            ("max_level", &60),
            ("alliance_win_spell", &0),
            ("alliance_lose_spell", &0),
            ("horde_win_spell", &0),
            ("horde_lose_spell", &0),
            ("alliance_start_loc", &starts[0]),
            ("horde_start_loc", &starts[1]),
            ("alliance_start_o", &0.0),
            ("horde_start_o", &0.0),
            ("player_loot_id", &0),
        ],
    );
}

/// A Shard that can run Warsong Gulch with `min_per_team` Characters a side, on the virtual clock.
fn warsong(name: &str, min_per_team: u32) -> Standalone {
    warsong_at(name, min_per_team, HORDE_START)
}

fn warsong_at(name: &str, min_per_team: u32, horde_start: [f32; 3]) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    template(&shard, 2, WARSONG_GULCH, min_per_team, [769, 770]);
    graveyard(&shard, WARSONG_GULCH, 769, ALLIANCE_START);
    graveyard(&shard, WARSONG_GULCH, 770, horde_start);
    graveyard(&shard, WARSONG_GULCH, 771, ALLIANCE_START);
    graveyard(&shard, WARSONG_GULCH, 772, horde_start);
    flag(&shard, SILVERWING_FLAG, 0, horde_start);
    flag(&shard, WARSONG_FLAG, 1, ALLIANCE_START);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &WARSONG_FLAG_GROUND),
            ("type_id", &26),
            ("display_id", &1),
            ("name", &"Dropped flag fixture"),
        ],
    );
    shard
}

/// A human warrior on map 0 with its own Account; offline, so a teleport moves it with no client.
fn stage(shard: &Standalone, guid: u64, level: u8) {
    let guid = guid.to_string();
    shard.assert_call(
        "debug_stage_meeting_stone_character",
        &[
            &guid,
            &guid,
            "1",
            "1",
            &level.to_string(),
            "0",
            "-8949.95",
            "-132.493",
            "83.5312",
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET online = false WHERE guid = {guid}"
    ));
}

fn fill_at_level(shard: &Standalone, alliance: u32, horde: u32, level: u8) {
    shard.assert_call(
        "debug_fill_battleground_queue",
        &[
            &WARSONG_GULCH.to_string(),
            &alliance.to_string(),
            &horde.to_string(),
            &level.to_string(),
        ],
    );
}

fn fill(shard: &Standalone, alliance: u32, horde: u32) {
    fill_at_level(shard, alliance, horde, 60);
}

fn advance(shard: &Standalone, seconds: u32) {
    let mut left = seconds * TICKS_PER_SECOND;
    while left > 0 {
        let batch = left.min(4000);
        shard.assert_call("debug_advance_roll_batch", &[&batch.to_string()]);
        left -= batch;
    }
}

fn battlegrounds(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(
        "SELECT instance_id, status, bracket, client_instance, alliance_score, horde_score, winner \
         FROM game_battleground",
    )
}

/// The Instance of the one battleground the test runs.
fn instance(shard: &Standalone) -> u64 {
    let rows = battlegrounds(shard);
    assert_eq!(rows.len(), 1, "one battleground runs: {rows:?}");
    number(&rows[0], "instance_id")
}

fn status(shard: &Standalone) -> u32 {
    let rows = battlegrounds(shard);
    let row = rows.first().expect("no battleground runs");
    number(row, "status")
}

fn invitations(shard: &Standalone) -> Vec<u64> {
    let mut invited: Vec<u64> = shard
        .query_rows("SELECT invited_instance FROM game_battleground_queue_group")
        .iter()
        .map(|row| number(row, "invited_instance"))
        .collect();
    invited.sort_unstable();
    invited
}

fn player(shard: &Standalone, guid: u64) -> Option<Row> {
    shard
        .query_rows(&format!(
            "SELECT side, entered, deaths, killing_blows, honorable_kills, bonus_honor, \
             objective_1, objective_2, awaits_resurrection \
             FROM game_battleground_player WHERE character_guid = {guid}"
        ))
        .into_iter()
        .next()
}

fn place(shard: &Standalone, guid: u64) -> (u32, u64, [f32; 3]) {
    let rows = shard.query_rows(&format!(
        "SELECT map_id, instance_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    let row = rows
        .first()
        .unwrap_or_else(|| panic!("{guid} has no entity in the world"));
    (
        number(row, "map_id"),
        number(row, "instance_id"),
        ["x", "y", "z"].map(|axis| number(row, axis)),
    )
}

fn warsong_flag(shard: &Standalone, instance_id: u64, side: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT state, carrier, dropped FROM game_warsong_flag WHERE key = {}",
            instance_id * 2 + side
        ))
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("battleground {instance_id} has no flag of side {side}"))
}

fn copy_of(shard: &Standalone, instance_id: u64, entry: u32) -> Row {
    let mut copies: Vec<Row> = shard
        .query_rows(&format!(
            "SELECT guid, despawned, instance_id FROM game_gameobject WHERE template_entry = {entry}"
        ))
        .into_iter()
        .filter(|row| number::<u64>(row, "instance_id") == instance_id)
        .collect();
    assert_eq!(copies.len(), 1, "one copy of {entry} in the battleground");
    copies.remove(0)
}

/// Both test Characters accept, and the battleground of one Character a side starts.
fn started(name: &str) -> (Standalone, u64) {
    start_warsong(warsong(name, 1))
}

fn start_warsong(shard: Standalone) -> (Standalone, u64) {
    fill(&shard, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    (shard, instance_id)
}

fn take_horde_flag(shard: &Standalone, instance_id: u64) {
    let flag = copy_of(shard, instance_id, WARSONG_FLAG);
    shard.assert_call(
        "debug_use_gameobject",
        &[&FILLED.to_string(), &flag["guid"]],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn balanced_invitations_hold_back_a_second_extra_player_until_the_other_side_queues() {
    let shard = warsong("battleground-balanced", 1);
    shard.assert_call("operator_set_battleground_balanced_invitations", &["true"]);
    fill(&shard, 3, 1);
    let id = instance(&shard);
    assert_eq!(invitations(&shard), [0, id, id, id]);
    fill(&shard, 0, 1);
    assert_eq!(invitations(&shard), [id; 5]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_battlemaster_in_combat_refuses_a_join_then_accepts_a_different_map() {
    let shard = warsong("battleground-battlemaster", 1);
    let (mut connection, player) = world_session(&shard);
    let (map, instance, [x, y, z]) = place(&shard, player);
    let entry = 12345u32;
    let npc = guid::creature(entry, 1);
    shard.insert_row(
        "game_battlemaster",
        &[
            ("creature_entry", &entry),
            ("kind", &lyracore_shared::battleground::WARSONG_GULCH),
        ],
    );
    shard.insert_row(
        "game_world_entity",
        &[
            ("guid", &npc),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("map_id", &map),
            ("instance_id", &instance),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            (
                "type_mask",
                &lyracore_shared::constants::type_mask::CREATURE,
            ),
            ("entry", &entry),
            ("health", &100),
            ("max_health", &100),
            (
                "npc_flags",
                &lyracore_shared::constants::npc_flags::BATTLEMASTER,
            ),
            ("unit_flags", &unit_flags::IN_COMBAT),
        ],
    );
    let mut body = npc.to_le_bytes().to_vec();
    body.extend(WARSONG_GULCH.to_le_bytes());
    body.extend([0; 5]); // First available instance, solo.
    let join = json!([0x02EE, body]);
    assert!(statuses(&mut connection, "native_world_receive", join.clone()).is_empty());
    assert!(invitations(&shard).is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_battlemaster SET kind = {} WHERE creature_entry = {entry}",
        lyracore_shared::battleground::ARATHI_BASIN
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = 0 WHERE guid = {npc}"
    ));
    assert_eq!(
        statuses(&mut connection, "native_world_receive", join),
        [WAIT_QUEUE]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_queue_waits_until_both_sides_hold_the_minimum() {
    let shard = warsong("battleground-queue-minimum", 2);
    fill(&shard, 2, 1);
    assert_eq!(battlegrounds(&shard), [], "the Horde lacks one Character");
    assert_eq!(invitations(&shard), [0, 0, 0], "nobody is invited");

    fill(&shard, 0, 1);
    let instance_id = instance(&shard);
    assert_eq!(status(&shard), WAIT_JOIN);
    assert_eq!(
        invitations(&shard),
        [instance_id; 4],
        "the fourth Character fills the Horde and every entry is invited"
    );
    let instances = shard.query_rows(&format!(
        "SELECT map_id FROM game_instance WHERE instance_id = {instance_id}"
    ));
    assert_eq!(instances[0]["map_id"], "489", "it runs in its own Instance");
    assert_eq!(battlegrounds(&shard)[0]["client_instance"], "1");
    assert_eq!(
        battlegrounds(&shard)[0]["bracket"],
        "5",
        "level 60 of 1 to 60"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn battleground_testing_invites_one_character_and_pauses_the_early_finish() {
    let shard = warsong("battleground-testing", 4);
    shard.assert_call("debug_set_battleground_testing", &["true"]);
    fill(&shard, 1, 0);
    let id = instance(&shard);
    assert_eq!(invitations(&shard), [id]);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    shard.assert_call("debug_skip_battleground_preparation", &[&id.to_string()]);
    advance(&shard, 305);
    assert_eq!(status(&shard), IN_PROGRESS);

    shard.assert_call("debug_set_battleground_testing", &["false"]);
    advance(&shard, 295);
    assert_eq!(status(&shard), IN_PROGRESS);
    advance(&shard, 10);
    assert_eq!(status(&shard), WAIT_LEAVE);
    fill_at_level(&shard, 0, 1, 1);
    assert_eq!(invitations(&shard), [0], "normal minimum applies again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_unanswered_invitation_expires_and_the_empty_battleground_goes() {
    let shard = warsong("battleground-invitation-expiry", 1);
    fill(&shard, 1, 1);
    let instance_id = instance(&shard);
    advance(&shard, 79);
    assert_eq!(invitations(&shard), [instance_id; 2], "80 s to answer");

    advance(&shard, 3);
    assert!(
        invitations(&shard).is_empty(),
        "the queue drops both entries"
    );
    advance(&shard, 2);
    assert_eq!(battlegrounds(&shard), [], "nobody holds a place");
    assert!(
        shard
            .query_rows(&format!(
                "SELECT map_id FROM game_instance WHERE instance_id = {instance_id}"
            ))
            .is_empty(),
        "its Instance is removed with it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_enters_at_the_sides_start_and_the_end_returns_each_character_to_where_it_queued() {
    let shard = warsong("battleground-entry-and-return", 1);
    fill(&shard, 1, 1);
    let queued_at = place(&shard, FILLED);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);

    assert_eq!(
        place(&shard, FILLED),
        (WARSONG_GULCH, instance_id, ALLIANCE_START)
    );
    assert_eq!(
        place(&shard, FILLED + 1),
        (WARSONG_GULCH, instance_id, HORDE_START)
    );
    let alliance = player(&shard, FILLED).expect("the Alliance Character is inside");
    assert_eq!(
        (&alliance["side"][..], &alliance["entered"][..]),
        ("0", "true")
    );
    assert!(
        invitations(&shard).is_empty(),
        "its queue entry became its place"
    );

    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "1"]);
    assert_eq!(status(&shard), WAIT_LEAVE);
    assert_eq!(battlegrounds(&shard)[0]["winner"], "0", "the Horde won");
    advance(&shard, 119);
    assert!(player(&shard, FILLED).is_some(), "two minutes to leave");

    advance(&shard, 3);
    assert_eq!(place(&shard, FILLED), queued_at);
    assert_eq!(place(&shard, FILLED + 1).0, queued_at.0);
    assert!(player(&shard, FILLED).is_none());
    advance(&shard, 2);
    assert_eq!(
        battlegrounds(&shard),
        [],
        "the empty battleground is removed"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_first_arrival_starts_two_minutes_of_preparation_before_the_flags_appear() {
    let shard = warsong("battleground-preparation", 1);
    fill(&shard, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    assert_eq!(status(&shard), WAIT_JOIN);
    assert_eq!(
        copy_of(&shard, instance_id, WARSONG_FLAG)["despawned"],
        "true",
        "no flag stands during the preparation"
    );

    advance(&shard, 118);
    assert_eq!(status(&shard), WAIT_JOIN);
    advance(&shard, 4);
    assert_eq!(status(&shard), IN_PROGRESS);
    for entry in [WARSONG_FLAG, SILVERWING_FLAG] {
        assert_eq!(copy_of(&shard, instance_id, entry)["despawned"], "false");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn three_flag_captures_win_warsong_gulch() {
    let shard = warsong("battleground-warsong-captures", 1);
    warsong_aura(&shard);
    let (shard, instance_id) = start_warsong(shard);
    for captures in 1..=3u32 {
        take_horde_flag(&shard, instance_id);
        let carried = warsong_flag(&shard, instance_id, 1);
        assert_eq!(
            (&carried["state"][..], number::<u64>(&carried, "carrier")),
            ("2", FILLED),
            "the Alliance Character carries the Horde flag"
        );
        assert_eq!(
            copy_of(&shard, instance_id, WARSONG_FLAG)["despawned"],
            "true"
        );

        assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
        shard.assert_call("debug_enter_areatrigger", &[&FILLED.to_string(), "3646"]);
        assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 0);
        let row = &battlegrounds(&shard)[0];
        assert_eq!(number::<u32>(row, "alliance_score"), captures);
        assert_eq!(row["horde_score"], "0");
        let scored = player(&shard, FILLED).unwrap();
        assert_eq!(number::<u32>(&scored, "objective_1"), captures);
        if captures < 3 {
            assert_eq!(status(&shard), IN_PROGRESS);
            assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "1");
            advance(&shard, 23);
            assert_eq!(
                copy_of(&shard, instance_id, WARSONG_FLAG)["despawned"],
                "true",
                "a captured flag is still away at exactly 23 seconds"
            );
            advance(&shard, 1);
            assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "0");
        }
    }
    assert_eq!(status(&shard), WAIT_LEAVE);
    assert_eq!(battlegrounds(&shard)[0]["winner"], "1", "the Alliance won");
    let earned = 3 * CAPTURE_HONOR + WIN_HONOR;
    let scored = player(&shard, FILLED).unwrap();
    assert_eq!(number::<u32>(&scored, "bonus_honor"), earned);
    assert_eq!(week_honor(&shard, FILLED), Some(earned));
    assert_eq!(player(&shard, FILLED + 1).unwrap()["bonus_honor"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn returning_the_home_flag_scores_once_for_a_waiting_carrier() {
    let (shard, instance_id) = carrying("battleground-flag-return");
    let horde = FILLED + 1;
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &3647u32),
            ("map_id", &WARSONG_GULCH),
            ("x", &ALLIANCE_START[0]),
            ("y", &ALLIANCE_START[1]),
            ("z", &ALLIANCE_START[2]),
            ("radius", &4.0f32),
        ],
    );
    let alliance_flag = copy_of(&shard, instance_id, SILVERWING_FLAG);
    shard.assert_call(
        "debug_use_gameobject",
        &[&horde.to_string(), &alliance_flag["guid"]],
    );
    shard.assert_call("debug_enter_areatrigger", &[&horde.to_string(), "3647"]);
    assert_eq!(battlegrounds(&shard)[0]["horde_score"], "0");

    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);
    let dropped = warsong_flag(&shard, instance_id, 1);
    shard.assert_call(
        "debug_use_gameobject",
        &[&horde.to_string(), &dropped["dropped"]],
    );
    assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "0");
    assert_eq!(warsong_flag(&shard, instance_id, 0)["state"], "1");
    assert_eq!(battlegrounds(&shard)[0]["horde_score"], "1");
    shard.assert_call("debug_enter_areatrigger", &[&horde.to_string(), "3647"]);
    let scored = player(&shard, horde).unwrap();
    assert_eq!(scored["objective_1"], "1");
    assert_eq!(scored["objective_2"], "1");
    assert_eq!(battlegrounds(&shard)[0]["horde_score"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_killed_carrier_drops_the_flag_and_it_returns_to_its_base_after_ten_seconds() {
    let (shard, instance_id) = started("battleground-warsong-drop");
    take_horde_flag(&shard, instance_id);
    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);

    let dropped = warsong_flag(&shard, instance_id, 1);
    assert_eq!((&dropped["state"][..], &dropped["carrier"][..]), ("3", "0"));
    let on_ground = shard.query_rows(&format!(
        "SELECT template_entry, instance_id FROM game_gameobject WHERE guid = {}",
        dropped["dropped"]
    ));
    assert_eq!(
        on_ground[0]["template_entry"],
        WARSONG_FLAG_GROUND.to_string()
    );
    assert_eq!(player(&shard, FILLED).unwrap()["deaths"], "1");

    advance(&shard, 10);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "3");
    advance(&shard, 1);
    let returned = warsong_flag(&shard, instance_id, 1);
    assert_eq!(
        (&returned["state"][..], &returned["dropped"][..]),
        ("0", "0")
    );
    assert_eq!(
        copy_of(&shard, instance_id, WARSONG_FLAG)["despawned"],
        "false"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_goes_to_its_sides_graveyard_inside_the_battleground_and_waits_to_be_resurrected() {
    let (shard, instance_id) = started("battleground-graveyard");
    shard.assert_sql("UPDATE game_graveyard SET o = 2.5 WHERE id = 771");
    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&FILLED.to_string()]);

    assert_eq!(
        place(&shard, FILLED),
        (WARSONG_GULCH, instance_id, ALLIANCE_START),
        "graveyard 771, in the battleground's own Instance"
    );
    let ghost = shard.query_rows(&format!(
        "SELECT orientation FROM game_world_entity WHERE guid = {FILLED}"
    ));
    assert_eq!(
        ghost[0]["orientation"], "2.5",
        "facing as the graveyard does"
    );
    assert_eq!(
        player(&shard, FILLED).unwrap()["awaits_resurrection"],
        "true"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_dead_in_a_battleground_is_stored_alive_where_it_queued() {
    let shard = warsong("battleground-dead-logout", 1);
    fill(&shard, 1, 1);
    let (queued_map, _, queued_at) = place(&shard, FILLED);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let max_health = shard.query_rows(&format!(
        "SELECT max_health FROM game_world_entity WHERE guid = {FILLED}"
    ))[0]["max_health"]
        .clone();
    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);

    shard.assert_call("debug_logout_character", &[&FILLED.to_string()]);

    let stored = &shard.query_rows(&format!(
        "SELECT * FROM game_character WHERE guid = {FILLED}"
    ))[0];
    assert_eq!(number::<u32>(stored, "map_id"), queued_map);
    assert_eq!(
        ["x", "y", "z"].map(|axis| number::<f32>(stored, axis)),
        queued_at
    );
    assert_eq!(
        (&stored["pending_ghost"][..], &stored["health"]),
        ("false", &max_health)
    );
    assert!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_corpse WHERE owner_guid = {FILLED}"
            ))
            .is_empty(),
        "leaving the battleground revived it before a release"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_ends_a_battleground_and_leaves_everyone_alive_where_they_queued() {
    let shard = warsong("battleground-restart", 1);
    deserter_spell(&shard);
    fill(&shard, 1, 1);
    let queued = [FILLED, FILLED + 1].map(|guid| place(&shard, guid));
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);

    shard.start_shard_again();

    assert_eq!(battlegrounds(&shard), []);
    for (guid, (map, _, at)) in [FILLED, FILLED + 1].into_iter().zip(queued) {
        assert!(player(&shard, guid).is_none());
        assert_eq!(
            auras(&shard, guid, DESERTER),
            0,
            "a restart is no desertion"
        );
        let stored = &shard.query_rows(&format!(
            "SELECT map_id, x, y, z, pending_ghost FROM game_character WHERE guid = {guid}"
        ))[0];
        assert_eq!(number::<u32>(stored, "map_id"), map);
        assert_eq!(["x", "y", "z"].map(|axis| number::<f32>(stored, axis)), at);
        assert_eq!(stored["pending_ghost"], "false");
    }
    assert!(
        shard
            .query_rows("SELECT character_guid FROM game_character_death")
            .is_empty(),
        "the dead one is alive again"
    );
    assert!(
        shard
            .query_rows("SELECT character_guid FROM game_battleground_entry_point")
            .is_empty(),
        "nobody is left who could return"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_place_in_a_queue_lasts_a_minute_after_a_restart() {
    let shard = warsong("battleground-restart-queue", 2);
    // Like a Character that queued from another Shard, the second one is not online here.
    fill(&shard, 1, 1);
    shard.assert_sql(&format!(
        "UPDATE game_character SET online = true WHERE guid = {FILLED}"
    ));
    let places = || {
        shard
            .query_rows("SELECT id FROM game_battleground_queue_player")
            .len()
    };

    shard.start_shard_again();
    advance(&shard, 58);
    assert_eq!(places(), 2);
    advance(&shard, 4);
    assert_eq!(places(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_queues_as_one_entry_and_a_member_cannot_queue_twice() {
    let shard = warsong("battleground-group-join", 2);
    for guid in [LEADER, MEMBER] {
        stage(&shard, guid, 60);
    }
    stage_group(&shard, LEADER, &[MEMBER]);
    let leader = LEADER.to_string();
    shard.assert_call("debug_queue_for_battleground", &[&leader, "489", "true"]);

    let mut seats = shard.query_rows(
        "SELECT character_guid, group_id, queue_slot FROM game_battleground_queue_player",
    );
    seats.sort_by_key(|row| number::<u64>(row, "character_guid"));
    assert_eq!(seats.len(), 2);
    assert_eq!(
        seats[0]["group_id"], seats[1]["group_id"],
        "one queue entry"
    );
    assert_eq!(seats[1]["queue_slot"], "0");

    let again = shard.call("debug_queue_for_battleground", &[&leader, "489", "true"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&again.stdout),
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(!again.status.success(), "queued twice: {text}");
    assert!(text.contains("GroupMemberQueued"), "{text}");
}

/// A spell whose one effect lands on its target as an Aura.
fn aura_spell(shard: &Standalone, spell_id: u32, aura_interrupt: u16, effect: &[support::Field]) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Battleground fixture {spell_id}")),
            ("duration_ms", &900_000),
            ("spell_level", &1),
            ("aura_interrupt", &aura_interrupt),
        ],
    );
    let id = packed_spell_effect_id(spell_id, 0);
    let mut fields: Vec<support::Field> = vec![("id", &id), ("spell_id", &spell_id)];
    fields.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &fields);
}

fn warsong_aura(shard: &Standalone) {
    aura_spell(
        shard,
        WARSONG_FLAG_AURA,
        FLAG_AURA_INTERRUPT,
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0_kind", &P_RAW),
            ("p_1", &37),
        ],
    );
}

fn auras(shard: &Standalone, guid: u64, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {guid} AND spell_id = {spell_id}"
        ))
        .len()
}

/// The first Alliance test Character has just picked up the Horde flag.
fn carrying(name: &str) -> (Standalone, u64) {
    let shard = warsong_at(name, 1, ALLIANCE_START);
    warsong_aura(&shard);
    let (shard, instance_id) = start_warsong(shard);
    take_horde_flag(&shard, instance_id);
    assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
    (shard, instance_id)
}

fn assert_flag_dropped(shard: &Standalone, instance_id: u64) {
    let flag = warsong_flag(shard, instance_id, 1);
    assert_eq!((&flag["state"][..], &flag["carrier"][..]), ("3", "0"));
    assert_eq!(auras(shard, FILLED, WARSONG_FLAG_AURA), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_carrier_that_mounts_drops_the_flag() {
    let (shard, instance_id) = carrying("battleground-flag-mount");
    aura_spell(
        &shard,
        MOUNT_FIXTURE,
        0,
        &[
            ("kind", &A_MOUNTED),
            ("target", &T_SELF),
            ("p_0", &2404),
            ("p_0_kind", &P_DISPLAY_ID),
        ],
    );
    let rider = FILLED.to_string();

    shard.assert_call("debug_force_cast", &[&rider, &MOUNT_FIXTURE.to_string()]);

    assert_eq!(auras(&shard, FILLED, MOUNT_FIXTURE), 1, "it is mounted");
    assert_flag_dropped(&shard, instance_id);
}

const CHARM: u32 = 5_489_012;

fn control_carrier(shard: &Standalone, source: i32) {
    use lyracore_shared::spell::taxonomy::{A_CONTROL, M_CHARM, P_MECHANIC, T_TARGET_ANY};
    aura_spell(
        shard,
        CHARM,
        0,
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ANY),
            ("p_0", &M_CHARM),
            ("p_0_kind", &P_MECHANIC),
            ("p_1", &source),
            ("base_points", &60),
        ],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &(FILLED + 1).to_string(),
            &CHARM.to_string(),
            &FILLED.to_string(),
        ],
    );
    // Player control spells land at the next 400 ms batch boundary.
    shard.assert_call("debug_advance_roll_batch", &["8"]);
    assert_eq!(auras(shard, FILLED, CHARM), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn possession_prevents_taking_a_flag_until_control_returns() {
    let (shard, instance_id) =
        start_warsong(warsong_at("battleground-flag-control", 1, ALLIANCE_START));
    control_carrier(&shard, 2);
    take_horde_flag(&shard, instance_id);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "0");
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&FILLED.to_string(), &CHARM.to_string()],
    );
    take_horde_flag(&shard, instance_id);
    assert_eq!(
        warsong_flag(&shard, instance_id, 1)["carrier"],
        FILLED.to_string()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn possession_suppresses_the_flag_drop_on_effect_removal() {
    let (shard, instance_id) = carrying("battleground-flag-possess");
    control_carrier(&shard, 2);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&FILLED.to_string(), &WARSONG_FLAG_AURA.to_string()],
    );
    assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 0);
    assert_eq!(
        warsong_flag(&shard, instance_id, 1)["carrier"],
        FILLED.to_string()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_carrier_keeps_the_flag_under_school_immunity() {
    let (shard, instance_id) = carrying("battleground-flag-charm");
    control_carrier(&shard, 6);
    let carrier = FILLED.to_string();
    let charmer = (FILLED + 1).to_string();
    arcane_protection(&shard);
    shard.assert_call(
        "debug_force_cast_at",
        &[&charmer, &ARCANE_PROTECTION.to_string(), &carrier],
    );
    assert_eq!(auras(&shard, FILLED, ARCANE_PROTECTION), 1);
    assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["carrier"], carrier);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_carrier_that_gains_a_school_immunity_drops_the_flag() {
    let (shard, instance_id) = carrying("battleground-flag-immunity");
    aura_spell(
        &shard,
        IMMUNITY_FIXTURE,
        0,
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &ALL_SCHOOLS),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
    let carrier = FILLED.to_string();

    shard.assert_call(
        "debug_force_cast_at",
        &[&carrier, &IMMUNITY_FIXTURE.to_string(), &carrier],
    );

    assert_eq!(auras(&shard, FILLED, IMMUNITY_FIXTURE), 1);
    assert_flag_dropped(&shard, instance_id);
    let dropped = warsong_flag(&shard, instance_id, 1)["dropped"].clone();
    shard.assert_call("debug_use_gameobject", &[&carrier, &dropped]);
    assert_eq!(
        warsong_flag(&shard, instance_id, 1)["carrier"],
        "0",
        "an immune Character cannot take a flag"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn picking_up_a_dropped_flag_reveals_the_carrier() {
    let (shard, instance_id) = carrying("battleground-flag-reveal");
    let (spell, source) = HIDING_FIXTURES[0];
    aura_spell(
        &shard,
        spell,
        0,
        &[
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0_kind", &P_FLAG),
            ("p_1", &source),
        ],
    );
    let carrier = FILLED.to_string();
    shard.assert_call("debug_force_cast", &[&carrier, &spell.to_string()]);
    assert_eq!(auras(&shard, FILLED, spell), 1);
    let dropped = warsong_flag(&shard, instance_id, 1);
    shard.assert_call("debug_use_gameobject", &[&carrier, &dropped["dropped"]]);
    assert_eq!(auras(&shard, FILLED, spell), 0);
    assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["carrier"], carrier);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_carrier_that_turns_invisible_feigns_death_or_becomes_unattackable_drops_the_flag() {
    let (shard, instance_id) = carrying("battleground-flag-hidden");
    let carrier = FILLED.to_string();
    for (index, (spell, source_aura)) in HIDING_FIXTURES.into_iter().enumerate() {
        aura_spell(
            &shard,
            spell,
            0,
            &[
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &source_aura),
            ],
        );
        if index > 0 {
            // The dropped flag goes home after ten seconds.
            advance(&shard, 12);
            take_horde_flag(&shard, instance_id);
            assert_eq!(
                auras(&shard, FILLED, HIDING_FIXTURES[0].0),
                0,
                "the stand reveals the taker"
            );
            assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
            advance(&shard, 1);
        }

        shard.assert_call("debug_force_cast", &[&carrier, &spell.to_string()]);

        assert_eq!(auras(&shard, FILLED, spell), 1);
        assert_flag_dropped(&shard, instance_id);
        if source_aura == 66 {
            let dropped = warsong_flag(&shard, instance_id, 1);
            shard.assert_call("debug_use_gameobject", &[&carrier, &dropped["dropped"]]);
            assert_flag_dropped(&shard, instance_id);
            shard.assert_call("debug_shed_spell_auras", &[&carrier, &spell.to_string()]);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_nearby_creature_can_resist_feign_death_and_spare_the_carried_flag() {
    let (shard, instance_id) = carrying("battleground-feign-resist");
    let (spell, source) = HIDING_FIXTURES[1];
    aura_spell(
        &shard,
        spell,
        0,
        &[
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0_kind", &P_FLAG),
            ("p_1", &source),
        ],
    );
    let creature = guid::creature(PET_ENTRY, 1);
    let (_, _, [x, y, z]) = place(&shard, FILLED);
    shard.insert_row(
        "game_world_entity",
        &[
            ("guid", &creature),
            ("owner_identity", &format!("0x{}", "00".repeat(32))),
            ("map_id", &WARSONG_GULCH),
            ("instance_id", &instance_id),
            ("x", &(x + 2.0)),
            ("y", &y),
            ("z", &z),
            (
                "type_mask",
                &lyracore_shared::constants::type_mask::CREATURE,
            ),
            ("entry", &PET_ENTRY),
            ("level", &60),
            ("health", &100),
            ("max_health", &100),
        ],
    );
    shard.insert_row(
        "game_threat",
        &[
            ("creature_guid", &creature),
            ("source_guid", &FILLED),
            ("threat", &10),
        ],
    );
    shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &u64::MAX),
            ("target_guid", &creature),
            ("draw", &1u32),
        ],
    );
    shard.assert_call(
        "debug_force_cast",
        &[&FILLED.to_string(), &spell.to_string()],
    );
    assert_eq!(auras(&shard, FILLED, spell), 1);
    assert_eq!(auras(&shard, FILLED, WARSONG_FLAG_AURA), 1);
    assert_eq!(
        warsong_flag(&shard, instance_id, 1)["carrier"],
        FILLED.to_string()
    );
    let carrier = FILLED.to_string();
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&carrier, &WARSONG_FLAG_AURA.to_string()],
    );
    assert_flag_dropped(&shard, instance_id);
    let dropped = warsong_flag(&shard, instance_id, 1);
    shard.assert_call("debug_use_gameobject", &[&carrier, &dropped["dropped"]]);
    assert_eq!(auras(&shard, FILLED, spell), 1);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["carrier"], carrier);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_protection_aimed_at_a_flag_carrier_is_refused_and_the_flag_stays() {
    let shard = warsong("battleground-flag-protection", 1);
    warsong_aura(&shard);
    aura_spell(
        &shard,
        PROTECTION_FIXTURE,
        0,
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_TARGET_ALLY),
            ("p_0", &1),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
    fill(&shard, 2, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    take_horde_flag(&shard, instance_id);
    advance(&shard, 1);
    let (carrier, mate) = (FILLED.to_string(), (FILLED + 1).to_string());
    let spell = PROTECTION_FIXTURE.to_string();

    for caster in [&mate, &carrier] {
        refused(
            &shard,
            "debug_force_cast_at",
            &[caster, &spell, &carrier],
            "carried flag",
        );
    }

    assert_eq!(auras(&shard, FILLED, PROTECTION_FIXTURE), 0);
    assert_eq!(
        warsong_flag(&shard, instance_id, 1)["carrier"],
        carrier,
        "the flag stays"
    );
    shard.assert_call("debug_force_cast_at", &[&carrier, &spell, &mate]);
    assert_eq!(
        auras(&shard, FILLED + 1, PROTECTION_FIXTURE),
        1,
        "a teammate without a flag takes it"
    );
}

const ARCANE_PROTECTION: u32 = 21892;

fn arcane_protection(shard: &Standalone) {
    aura_spell(
        shard,
        ARCANE_PROTECTION,
        0,
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_TARGET_ALLY),
            ("p_0", &0x40),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn arcane_protection_lands_on_a_carrier_and_drops_the_flag() {
    let (shard, instance_id) = carrying("battleground-arcane-protection");
    arcane_protection(&shard);
    let carrier = FILLED.to_string();
    shard.assert_call(
        "debug_force_cast_at",
        &[&carrier, &ARCANE_PROTECTION.to_string(), &carrier],
    );
    assert_eq!(auras(&shard, FILLED, ARCANE_PROTECTION), 1);
    assert_flag_dropped(&shard, instance_id);
}

fn standing(shard: &Standalone, guid: u64) -> i32 {
    let rows = shard.query_rows(&format!(
        "SELECT standing FROM game_player_reputation \
         WHERE character_guid = {guid} AND faction_id = {SILVERWING_SENTINELS}"
    ));
    rows.first().map_or(0, |row| number(row, "standing"))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn diplomacy_raises_the_reputation_of_a_flag_capture() {
    let (shard, instance_id) = started("battleground-reputation-gain");
    shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &SILVERWING_SENTINELS),
            ("reputation_index", &1),
        ],
    );
    aura_spell(
        &shard,
        DIPLOMACY_FIXTURE,
        0,
        &[
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("base_points", &20),
            ("p_0_kind", &P_FLAG),
            ("p_1", &SOURCE_REPUTATION_GAIN),
        ],
    );
    shard.assert_call(
        "debug_force_cast",
        &[&FILLED.to_string(), &DIPLOMACY_FIXTURE.to_string()],
    );
    take_horde_flag(&shard, instance_id);

    shard.assert_call("debug_enter_areatrigger", &[&FILLED.to_string(), "3646"]);

    assert_eq!(
        standing(&shard, FILLED),
        42,
        "35 for the capture, raised by 20%"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn warsong_holiday_rewards_captures_both_teams_and_the_winner() {
    let shard = warsong("warsong-holiday", 1);
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &91),
            ("holiday_id", &284),
            ("length_mins", &1),
        ],
    );
    shard.insert_row(
        "game_event_override",
        &[("event_entry", &91), ("running", &true)],
    );
    shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &SILVERWING_SENTINELS),
            ("reputation_index", &1),
        ],
    );
    let (shard, instance_id) = start_warsong(shard);
    take_horde_flag(&shard, instance_id);
    shard.assert_call("debug_enter_areatrigger", &[&FILLED.to_string(), "3646"]);
    assert_eq!(standing(&shard, FILLED), 45);
    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "0"]);
    for (guid, earned) in [
        (FILLED, CAPTURE_HONOR + WIN_HONOR + 396 + 594),
        (FILLED + 1, 594),
    ] {
        assert_eq!(week_honor(&shard, guid), Some(earned));
        assert_eq!(
            number::<u32>(&player(&shard, guid).unwrap(), "bonus_honor"),
            earned
        );
    }
}

fn week_honor(shard: &Standalone, guid: u64) -> Option<u32> {
    shard
        .query_rows(&format!(
            "SELECT week_honor FROM game_character_honor WHERE character_guid = {guid}"
        ))
        .first()
        .map(|row| number(row, "week_honor"))
}

/// Makes the two test Characters hostile and flags the Horde one, so the Alliance one may hit it.
fn rivals(shard: &Standalone) {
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
    for (guid, faction) in [(FILLED, ALLIANCE_FACTION), (FILLED + 1, HORDE_FACTION)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
    let rows = shard.query_rows(&format!(
        "SELECT unit_flags FROM game_world_entity WHERE guid = {}",
        FILLED + 1
    ));
    let flags: u32 = number(&rows[0], "unit_flags");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {}",
        flags | unit_flags::PVP,
        FILLED + 1
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_kill_inside_a_battleground_earns_honor_and_a_win_earns_bonus_honor() {
    let beside = [
        ALLIANCE_START[0] + 2.0,
        ALLIANCE_START[1],
        ALLIANCE_START[2],
    ];
    let shard = warsong_at("battleground-honor", 1, beside);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SMITE_FIXTURE),
            ("name", &"Battleground kill fixture"),
            ("school_mask", &64),
            ("is_negative", &true),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SMITE_FIXTURE, 0)),
            ("spell_id", &SMITE_FIXTURE),
            ("kind", &E_DAMAGE),
            ("base_points", &500),
            ("target", &T_TARGET_ENEMY),
            ("radius_yd", &10.0),
        ],
    );
    fill(&shard, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    rivals(&shard);
    let (killer, victim) = (FILLED.to_string(), (FILLED + 1).to_string());
    let dead = |shard: &Standalone| {
        shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {victim}"
        ))[0]["dead"]
            == "true"
    };

    for _ in 0..40 {
        if dead(&shard) {
            break;
        }
        shard.assert_call(
            "debug_force_cast_at",
            &[&killer, &SMITE_FIXTURE.to_string(), &victim],
        );
    }
    assert!(dead(&shard), "the victim survived forty casts");

    let kill_honor = week_honor(&shard, FILLED).expect("the kill opens the killer's honor");
    assert!(kill_honor > 0, "a level 60 kill of a level 60 pays honor");
    let killer_score = player(&shard, FILLED).unwrap();
    assert_eq!(
        (
            &killer_score["killing_blows"][..],
            &killer_score["honorable_kills"][..]
        ),
        ("1", "1")
    );
    assert_eq!(player(&shard, FILLED + 1).unwrap()["deaths"], "1");
    assert_eq!(week_honor(&shard, FILLED + 1), None, "dying earns nothing");

    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "0"]);

    assert_eq!(week_honor(&shard, FILLED), Some(kill_honor + WIN_HONOR));
    assert_eq!(
        player(&shard, FILLED).unwrap()["bonus_honor"],
        WIN_HONOR.to_string()
    );
    assert_eq!(
        week_honor(&shard, FILLED + 1),
        None,
        "the loser earns nothing"
    );
}

fn map_of(shard: &Standalone, guid: u64) -> u32 {
    place(shard, guid).0
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_character_with_a_place_enters_a_battleground_map_and_an_operator_may_put_one_there() {
    let shard = warsong("battleground-entry-gate", 1);
    stage(&shard, LEADER, 60);
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &UNPLACED_TRIGGER),
            ("target_map", &WARSONG_GULCH),
            ("x", &ALLIANCE_START[0]),
            ("y", &ALLIANCE_START[1]),
            ("z", &ALLIANCE_START[2]),
            ("name", &"Into Warsong Gulch without a place"),
        ],
    );
    let guid = LEADER.to_string();

    shard.assert_call(
        "debug_enter_areatrigger",
        &[&guid, &UNPLACED_TRIGGER.to_string()],
    );
    assert_eq!(map_of(&shard, LEADER), 0, "the teleport Gate refuses it");

    shard.assert_call(
        "debug_teleport",
        &[&guid, "489", "1523", "1481", "352", "0"],
    );
    assert_eq!(
        place(&shard, LEADER),
        (WARSONG_GULCH, 0, ALLIANCE_START),
        "an Operator's teleport still reaches the map"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_inside_a_battleground_cannot_summon() {
    let shard = warsong("battleground-summon-refused", 1);
    aura_spell(
        &shard,
        SUMMON_FIXTURE,
        0,
        &[("kind", &E_SUMMON_PLAYER), ("target", &T_TARGET_ALLY)],
    );
    for guid in [LEADER, MEMBER] {
        stage(&shard, guid, 60);
    }
    stage_group(&shard, LEADER, &[MEMBER]);
    let leader = LEADER.to_string();
    shard.assert_call("debug_queue_for_battleground", &[&leader, "489", "true"]);
    fill(&shard, 0, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    assert_eq!(place(&shard, MEMBER).1, instance_id, "both are inside");

    let summon = shard.call(
        "debug_force_cast_at",
        &[&leader, &SUMMON_FIXTURE.to_string(), &MEMBER.to_string()],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&summon.stdout),
        String::from_utf8_lossy(&summon.stderr)
    );
    assert!(!summon.status.success(), "a summon inside is refused");
    assert!(text.contains("cannot summon"), "{text}");
    assert!(shard
        .query_rows("SELECT summoner_guid FROM game_summon_offer")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gate_opens_only_when_its_battleground_opens_it() {
    let shard = warsong("battleground-gate", 1);
    spawn_object(&shard, GATE, DOOR, [ALLIANCE_START[0] + 2.0, 1481.0, 352.0]);
    bind_event(&shard, GATE, DOOR_EVENT);
    fill(&shard, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    let gate = copy_of(&shard, instance_id, GATE);
    let state = |shard: &Standalone| {
        shard.query_rows(&format!(
            "SELECT state FROM game_gameobject WHERE guid = {}",
            gate["guid"]
        ))[0]["state"]
            .clone()
    };

    let used = shard.call(
        "debug_use_gameobject",
        &[&FILLED.to_string(), &gate["guid"]],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&used.stdout),
        String::from_utf8_lossy(&used.stderr)
    );
    assert!(text.contains("its battleground opens it"), "{text}");
    assert_eq!(state(&shard), "0", "the gate stays shut in the preparation");

    advance(&shard, 118);
    assert_eq!(state(&shard), "0");
    advance(&shard, 4);
    assert_eq!(state(&shard), "1", "the battleground opens it");
    for entry in [WARSONG_FLAG, SILVERWING_FLAG] {
        assert_eq!(copy_of(&shard, instance_id, entry)["despawned"], "false");
    }
}

/// A new human warrior in the world with a World Session, and that session's connection.
fn world_session(shard: &Standalone) -> (ReducerConnection, u64) {
    shard.assert_call("install_guid_range", &["0"]);
    named_session(shard, "WARSONG", "Silverwing")
}

fn named_session(shard: &Standalone, username: &str, name: &str) -> (ReducerConnection, u64) {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    let account = shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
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
    let guid: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    );
    (login(shard, guid), guid)
}

fn login(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection
}

fn logout_queued(shard: &Standalone, connection: ReducerConnection, guid: u64) {
    // End the session before the invitation expires. The default disconnect
    // grace period keeps the character in the world for two minutes.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    drop(connection);
    assert!(support::poll_until(support::POLL_TIMEOUT, || {
        let rows = shard.query_rows(&format!(
            "SELECT offline_since_micros FROM game_battleground_queue_player WHERE character_guid = {guid}"
        ));
        !rows.is_empty() && rows.iter().all(|row| row["offline_since_micros"] != "0")
    }));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_rebuilds_slots_in_kind_order_without_rearming_an_invitation_reminder() {
    let shard = warsong("battleground-reconnect", 1);
    let (mut connection, guid) = world_session(&shard);
    template(&shard, 3, ARATHI_BASIN_MAP, 1, [890, 891]);
    for map in [ARATHI_BASIN_MAP, WARSONG_GULCH] {
        connection
            .call("debug_queue_for_battleground", json!([guid, map, false]))
            .unwrap();
    }
    logout_queued(&shard, connection, guid);
    fill_at_level(&shard, 0, 1, 1);
    let mut connection = login(&shard, guid);
    let slots: Vec<_> = connection
        .drain_packets()
        .into_iter()
        .filter(|packet| packet.opcode == Some(SMSG_BATTLEFIELD_STATUS))
        .map(|packet| {
            let field = |i: usize| u32::from_le_bytes(packet.body[i..i + 4].try_into().unwrap());
            (field(0), field(4), field(13))
        })
        .collect();
    assert_eq!(
        slots,
        [
            (0, WARSONG_GULCH, WAIT_QUEUE),
            (1, ARATHI_BASIN_MAP, WAIT_QUEUE)
        ]
    );
    // PlayerLoggedIn restores the invitation after sending the queue timer.
    assert!(statuses(&mut connection, "native_world_receive", json!([0x02d3, []])).is_empty());
    assert_eq!(
        statuses(&mut connection, "debug_advance_roll_batch", json!([1])),
        [WAIT_JOIN, WAIT_QUEUE]
    );
    connection.drain_packets();
    advance(&shard, 61);
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    assert!(!connection.drain_packets().iter().any(|packet| {
        packet.opcode == Some(SMSG_BATTLEFIELD_STATUS)
            && packet.body.get(13..17) == Some(WAIT_JOIN.to_le_bytes().as_slice())
    }));
    assert!(player(&shard, guid).is_some(), "the invitation still works");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_short_logout_holds_an_expired_invitation_until_the_first_tick_after_login() {
    let shard = warsong("battleground-offline-expiry", 1);
    let (connection, guid) = invited_session(&shard);
    let battle = instance(&shard);
    advance(&shard, 50);
    logout_queued(&shard, connection, guid);
    advance(&shard, 32);
    assert_eq!(
        invitations(&shard),
        [battle],
        "only the offline seat remains"
    );
    let _connection = login(&shard, guid);
    shard.assert_call("debug_tick_battlegrounds", &[]);
    assert!(invitations(&shard).is_empty());
}

/// CMSG_BATTLEFIELD_PORT: the map, then 1 to enter.
fn enter_request() -> Vec<u8> {
    let mut port = WARSONG_GULCH.to_le_bytes().to_vec();
    port.push(1);
    port
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_port_into_a_battleground_and_back_plays_the_login_effect_without_a_raid_reminder() {
    const SMSG_RAID_GROUP_ONLY: u16 = 0x0286;
    const SMSG_SPELL_GO: u16 = 0x0132;
    const LOGIN_EFFECT: u32 = 836;
    let shard = warsong("battleground-no-raid-group-only", 1);
    deserter_spell(&shard);
    let (mut connection, guid) = world_session(&shard);
    fill_at_level(&shard, 0, 1, 1);
    connection
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    connection
        .call(
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, enter_request()]),
        )
        .unwrap();
    let port = |connection: &mut ReducerConnection| {
        connection
            .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
            .unwrap()
            .packets()
            .iter()
            .filter_map(|packet| match packet.opcode {
                Some(SMSG_RAID_GROUP_ONLY) => Some(None),
                // SMSG_SPELL_GO: packed caster, packed item, then the spell id.
                Some(SMSG_SPELL_GO) => Some(Some(packet.body.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let login_effect = |packets: &[Option<Vec<u8>>]| {
        packets.iter().flatten().any(|body| {
            body.windows(4)
                .any(|word| *word == LOGIN_EFFECT.to_le_bytes())
        })
    };
    let arrival = port(&mut connection);
    assert!(!arrival.contains(&None), "arrival starts no countdown");
    assert!(login_effect(&arrival), "arrival plays the login effect");
    assert_eq!(map_of(&shard, guid), WARSONG_GULCH);
    connection
        .call(
            "native_world_receive",
            json!([CMSG_LEAVE_BATTLEFIELD, WARSONG_GULCH.to_le_bytes()]),
        )
        .unwrap();
    let back = port(&mut connection);
    assert!(!back.contains(&None), "the return starts none either");
    assert!(login_effect(&back), "the return plays it again");
    assert_ne!(map_of(&shard, guid), WARSONG_GULCH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_battleground_enforces_pvp_on_a_normal_realm() {
    let shard = warsong("battleground-pvp-flag", 1);
    support::honorless_target_spell(&shard, shard.shard_name());
    deserter_spell(&shard);
    shard.insert_row(
        "game_area",
        &[
            ("id", &WARSONG_GULCH_ZONE),
            ("area_bit", &1),
            ("name", &"Warsong Gulch"),
        ],
    );
    let cell = |at: f32| lyracore_shared::terrain::cell_index(at).unwrap();
    support::put_terrain_cells(
        &shard,
        WARSONG_GULCH,
        &[support::flat_terrain_cell(
            cell(ALLIANCE_START[0]),
            cell(ALLIANCE_START[1]),
            0.0,
            WARSONG_GULCH_ZONE,
        )],
    );
    let (mut connection, guid) = world_session(&shard);
    let flagged = |shard: &Standalone| {
        let rows = shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ));
        number::<u32>(&rows[0], "unit_flags") & unit_flags::PVP != 0
    };
    assert!(!flagged(&shard), "a Normal Realm flags nobody at home");
    fill_at_level(&shard, 0, 1, 1);
    connection
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();

    connection
        .call(
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, enter_request()]),
        )
        .unwrap();
    let acknowledge = |connection: &mut ReducerConnection| {
        const SMSG_UPDATE_AURA_DURATION: u16 = 0x0137;
        let reply = connection
            .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
            .unwrap();
        let packets = reply.packets();
        let mut timers = packets
            .iter()
            .filter(|packet| packet.opcode == Some(SMSG_UPDATE_AURA_DURATION));
        let timer = timers.next().expect("landing grants Honorless Target");
        assert_eq!(&timer.body[1..], &30_000u32.to_le_bytes());
        assert!(timers.next().is_none(), "no old aura timers replayed");
    };
    acknowledge(&mut connection);
    assert_eq!(map_of(&shard, guid), WARSONG_GULCH);
    assert!(flagged(&shard), "the battleground flags its Character");

    // Home has no AreaTable row, so UpdateZone leaves the last enforcement
    // state in effect. Refresh Honorless Target without replaying Deserter.
    connection
        .call(
            "native_world_receive",
            json!([CMSG_LEAVE_BATTLEFIELD, WARSONG_GULCH.to_le_bytes()]),
        )
        .unwrap();
    acknowledge(&mut connection);
    assert_ne!(map_of(&shard, guid), WARSONG_GULCH);
}

fn deserter_spell(shard: &Standalone) {
    aura_spell(
        shard,
        DESERTER,
        0,
        &[("kind", &A_FLAG), ("target", &T_SELF)],
    );
}

/// The status ids of the SMSG_BATTLEFIELD_STATUS packets a call delivered, 0 for an empty slot.
fn statuses(
    connection: &mut ReducerConnection,
    reducer: &str,
    args: serde_json::Value,
) -> Vec<u32> {
    connection
        .call(reducer, args)
        .unwrap()
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_BATTLEFIELD_STATUS))
        .map(|packet| match packet.body.get(13..17) {
            Some(status) => u32::from_le_bytes(status.try_into().unwrap()),
            None => 0,
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_session_sees_each_queue_state_and_leaving_a_running_battleground_makes_a_deserter() {
    let shard = warsong("battleground-world-session", 1);
    deserter_spell(&shard);
    let (mut connection, guid) = world_session(&shard);
    let home = shard.query_rows(&format!(
        "SELECT map_id FROM game_character WHERE guid = {guid}"
    ))[0]["map_id"]
        .clone();
    // A new Character is level 1, so its opponent queues in the same bracket.
    fill_at_level(&shard, 0, 1, 1);

    assert_eq!(
        statuses(
            &mut connection,
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false])
        ),
        [WAIT_QUEUE, WAIT_JOIN],
        "queued, then invited as the queue fills both sides"
    );
    assert_eq!(
        statuses(
            &mut connection,
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, enter_request()])
        ),
        [IN_PROGRESS]
    );
    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
    // 100 rank points are the first Honor Rank, 5.
    shard.assert_call("debug_set_honor", &[&guid.to_string(), "100", "0", "0"]);
    let scoreboard = connection
        .call("native_world_receive", json!([MSG_PVP_LOG_DATA, []]))
        .unwrap()
        .packets()
        .iter()
        .find(|packet| packet.opcode == Some(MSG_PVP_LOG_DATA))
        .map(|packet| packet.body.clone())
        .expect("the scoreboard answers its request");
    assert_eq!(
        scoreboard[..17],
        [
            &[0u8][..],
            &1u32.to_le_bytes()[..],
            &guid.to_le_bytes()[..],
            &5u32.to_le_bytes()[..]
        ]
        .concat(),
        "running, one row: the Character and its Honor Rank"
    );
    let instance_id = instance(&shard);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );

    assert_eq!(
        statuses(
            &mut connection,
            "native_world_receive",
            json!([CMSG_LEAVE_BATTLEFIELD, WARSONG_GULCH.to_le_bytes()])
        ),
        [0],
        "its queue slot empties"
    );
    assert!(player(&shard, guid).is_none());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = {guid} AND spell_id = {DESERTER}"
            ))
            .len(),
        1,
        "it left a battleground in play"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT map_id FROM game_character WHERE guid = {guid}"
        ))[0]["map_id"],
        home,
        "it returns to the map it queued on"
    );

    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    let refused = shard.call(
        "debug_queue_for_battleground",
        &[&guid.to_string(), "489", "false"],
    );
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("Deserter")
            || String::from_utf8_lossy(&refused.stdout).contains("Deserter"),
        "a Deserter cannot queue"
    );
}

/// A creature template and the spell that summons it as its caster's pet.
fn pet_summon(shard: &Standalone) {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &PET_ENTRY),
            ("name", &"Battleground pet fixture"),
            ("display_id", &1),
            ("level", &1),
            ("health", &100),
            ("faction_template", &35),
            ("creature_type", &1),
            ("scale", &1.0),
            ("base_attack_time_ms", &2000),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &PET_FIXTURE),
            ("name", &"Summon pet fixture"),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PET_FIXTURE, 0)),
            ("spell_id", &PET_FIXTURE),
            ("effect_index", &0),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &PET_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

fn pet_of(shard: &Standalone, owner: u64) -> u64 {
    support::live_pet_guid(shard, owner).unwrap_or_else(|| panic!("no live pet for {owner}"))
}

fn assert_pet_beside(shard: &Standalone, owner: u64) {
    let (owner_at, pet_at) = (place(shard, owner), place(shard, pet_of(shard, owner)));
    assert_eq!(
        (pet_at.0, pet_at.1),
        (owner_at.0, 0),
        "the pet of {owner} left the battleground for its owner's map"
    );
    let apart = owner_at
        .2
        .iter()
        .zip(pet_at.2)
        .map(|(owner, pet)| (owner - pet).powi(2))
        .sum::<f32>()
        .sqrt();
    assert!(apart <= 5.0, "the pet of {owner} stands {apart} yd from it");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_leaves_the_battleground_with_its_owner_when_the_match_ends() {
    let shard = warsong("battleground-pet-return", 1);
    pet_summon(&shard);
    let (mut connection, guid) = world_session(&shard);
    // A new Character is level 1, so its opponent queues in the same bracket.
    fill_at_level(&shard, 0, 1, 1);
    connection
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    connection
        .call(
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, enter_request()]),
        )
        .unwrap();
    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    for owner in [guid, FILLED] {
        let caster = owner.to_string();
        shard.assert_call(
            "debug_force_cast_at",
            &[&caster, &PET_FIXTURE.to_string(), &caster],
        );
        assert_eq!(
            place(&shard, pet_of(&shard, owner)).1,
            instance_id,
            "the pet of {owner} stands inside"
        );
    }

    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "1"]);
    // Both pets leave with their owners. Only the sessionless owner has arrived yet.
    advance(&shard, 126);
    assert!(player(&shard, guid).is_none() && player(&shard, FILLED).is_none());
    assert_pet_beside(&shard, FILLED);
    assert!(support::live_pet_guid(&shard, guid).is_none());
    assert!(
        battlegrounds(&shard).is_empty(),
        "the world port no longer holds the Instance"
    );

    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert_pet_beside(&shard, guid);
}

/// vmangos `ByteBuffer::appendPackGUID`: a mask of the non-zero bytes, then those bytes.
fn packed_guid(guid: u64) -> Vec<u8> {
    let mut packed = vec![0u8];
    for (index, byte) in guid.to_le_bytes().into_iter().enumerate() {
        if byte != 0 {
            packed[0] |= 1 << index;
            packed.push(byte);
        }
    }
    packed
}

fn cast(connection: &mut ReducerConnection, spell: u32) -> Result<(), String> {
    let mut frame = Vec::new();
    CMSG_CAST_SPELL {
        spell,
        targets: SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::empty(),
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

fn assert_cast_failure(refused: &str, spell: u32, reason: u8) {
    let body = [spell.to_le_bytes().as_slice(), &[2, reason]]
        .concat()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        refused.contains(&format!("[304, [{body}]]]")),
        "expected SMSG_CAST_RESULT failure {reason:#x}: {refused}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn blink_and_its_item_wait_for_the_gates_and_the_item_stays_unused_after_the_end() {
    const BLINK: u32 = 5_489_012;
    const HEARTHSTONE: u32 = 6948;
    let shard = warsong("battleground-blink", 1);
    let (mut connection, guid) = entered_session(&shard);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    aura_spell(
        &shard,
        BLINK,
        0,
        &[("kind", &E_BLINK), ("target", &T_SELF), ("radius_yd", &5.0)],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&guid.to_string(), &BLINK.to_string()],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {BLINK}, spelltrigger_1 = 0, \
         spellcharges_1 = -1 WHERE entry = {HEARTHSTONE}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[&guid.to_string(), &HEARTHSTONE.to_string(), "1"],
    );
    let item = || {
        shard.query_rows(&format!(
            "SELECT guid, slot, stack_count FROM game_item_instance \
             WHERE owner_guid = {guid} AND entry = {HEARTHSTONE}"
        ))
    };
    let original = item();
    let slot: u8 = number(&original[0], "slot");
    // CMSG_USE_ITEM in the backpack, spell index zero and an empty target mask.
    let use_item = |connection: &mut ReducerConnection| {
        connection
            .call("native_world_receive", json!([0xAB, [255, slot, 0, 0, 0]]))
            .expect_err("the item spell is refused")
    };
    let start = place(&shard, guid);
    assert_eq!(status(&shard), WAIT_JOIN);
    assert_cast_failure(&cast(&mut connection, BLINK).unwrap_err(), BLINK, 0x7A);
    assert_cast_failure(&use_item(&mut connection), BLINK, 0x7A);
    assert_eq!(item(), original);
    assert_eq!(place(&shard, guid), start);

    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    cast(&mut connection, BLINK).unwrap();
    assert_ne!(place(&shard, guid), start);
    let counter: u32 = number(
        &shard.query_rows(&format!(
            "SELECT teleport_counter FROM game_native_player WHERE character_guid = {guid}"
        ))[0],
        "teleport_counter",
    );
    let mut ack = guid.to_le_bytes().to_vec();
    ack.extend(counter.to_le_bytes());
    ack.extend(0u32.to_le_bytes());
    receive(&mut connection, 0xC7, &ack); // MSG_MOVE_TELEPORT_ACK

    shard.assert_call("debug_end_battleground", &[&instance_id.to_string(), "0"]);
    assert_cast_failure(&use_item(&mut connection), BLINK, 0x17);
    assert_eq!(item(), original);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn after_the_end_a_character_stands_still_casts_nothing_and_sees_the_final_scoreboard() {
    let shard = warsong("battleground-after-the-end", 1);
    let (mut connection, guid) = entered_session(&shard);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);

    let permitted = || {
        !shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_native_motion_permit WHERE character_guid = {guid}"
            ))
            .is_empty()
    };
    let heartbeat = |connection: &mut ReducerConnection, time: u32, x: f32| {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(time.to_le_bytes());
        for coordinate in [x, ALLIANCE_START[1], ALLIANCE_START[2], 0.0] {
            body.extend(coordinate.to_le_bytes());
        }
        body.extend(0u32.to_le_bytes());
        receive(
            connection,
            lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT,
            &body,
        );
    };
    heartbeat(&mut connection, 1000, ALLIANCE_START[0] + 5.0);
    let standing = place(&shard, guid);
    assert_eq!(
        standing.2,
        [
            ALLIANCE_START[0] + 5.0,
            ALLIANCE_START[1],
            ALLIANCE_START[2]
        ]
    );
    assert!(permitted());

    let ended = connection
        .call("debug_end_battleground", json!([instance_id, 0]))
        .unwrap();
    let control: Vec<Vec<u8>> = ended
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_CLIENT_CONTROL_UPDATE))
        .map(|packet| packet.body.clone())
        .collect();
    let mut stand_still = packed_guid(guid);
    stand_still.push(0);
    assert_eq!(control, [stand_still], "vmangos BlockMovement");

    assert!(!permitted(), "the Native Host must stop relaying movement");
    heartbeat(&mut connection, 2000, ALLIANCE_START[0] + 10.0);
    assert_eq!(place(&shard, guid), standing);
    assert!(!permitted(), "late movement cannot restore the permit");

    let refused = cast(&mut connection, SMITE_FIXTURE).expect_err("the battleground has ended");
    assert_cast_failure(&refused, SMITE_FIXTURE, 0x17);

    shard.assert_call("debug_logout_character", &[&FILLED.to_string()]);
    assert!(player(&shard, FILLED).is_none(), "the Horde Character left");
    let scoreboard = connection
        .call("native_world_receive", json!([MSG_PVP_LOG_DATA, []]))
        .unwrap()
        .packets()
        .iter()
        .find(|packet| packet.opcode == Some(MSG_PVP_LOG_DATA))
        .map(|packet| packet.body.clone())
        .expect("the scoreboard answers its request");
    assert_eq!(
        scoreboard[..6],
        [&[1u8, 1][..], &2u32.to_le_bytes()[..]].concat(),
        "the Alliance won, and the scoreboard keeps both rows of the end"
    );
}

/// A World Session whose Character holds an invitation to Warsong Gulch.
fn invited_session(shard: &Standalone) -> (ReducerConnection, u64) {
    let (mut connection, guid) = world_session(shard);
    // A new Character is level 1, so its opponent queues in the same bracket.
    fill_at_level(shard, 0, 1, 1);
    connection
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    (connection, guid)
}

fn receive(connection: &mut ReducerConnection, opcode: u32, body: &[u8]) {
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn entering_and_leaving_cancel_combat_then_report_saved_instances_after_the_new_world() {
    const SMSG_CANCEL_COMBAT: u16 = 0x14E;
    const SMSG_TRANSFER_PENDING: u16 = 0x3F;
    const SMSG_NEW_WORLD: u16 = 0x3E;
    const SMSG_UPDATE_INSTANCE_OWNERSHIP: u16 = 0x32B;
    let shard = warsong("battleground-transfer-packets", 1);
    let (mut connection, _) = invited_session(&shard);
    for (opcode, body) in [
        (CMSG_BATTLEFIELD_PORT, enter_request()),
        (CMSG_LEAVE_BATTLEFIELD, WARSONG_GULCH.to_le_bytes().to_vec()),
    ] {
        let reply = connection
            .call("native_world_receive", json!([opcode, body]))
            .unwrap();
        let packets = reply.packets();
        let pending = packets
            .iter()
            .position(|packet| packet.opcode == Some(SMSG_TRANSFER_PENDING))
            .unwrap();
        assert_eq!(packets[pending - 1].opcode, Some(SMSG_CANCEL_COMBAT));
        assert_eq!(packets[pending + 1].opcode, Some(SMSG_NEW_WORLD));
        assert_eq!(
            packets[pending + 2].opcode,
            Some(SMSG_UPDATE_INSTANCE_OWNERSHIP)
        );
        assert_eq!(packets[pending + 2].body, 0u32.to_le_bytes());
        receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    }
}

/// A World Session whose Character stands in Warsong Gulch.
fn entered_session(shard: &Standalone) -> (ReducerConnection, u64) {
    let (mut connection, guid) = invited_session(shard);
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    (connection, guid)
}

/// CMSG_MESSAGECHAT `/afk` with no text.
fn go_afk(connection: &mut ReducerConnection) {
    let body = [0x14u32.to_le_bytes(), 0u32.to_le_bytes()].concat();
    receive(connection, CMSG_MESSAGECHAT, &[body, vec![0]].concat());
}

fn stored_map(shard: &Standalone, guid: u64) -> String {
    shard.query_rows(&format!(
        "SELECT map_id FROM game_character WHERE guid = {guid}"
    ))[0]["map_id"]
        .clone()
}

fn entity_number(shard: &Standalone, guid: u64, column: &str) -> u32 {
    let rows = shard.query_rows(&format!(
        "SELECT {column} FROM game_world_entity WHERE guid = {guid}"
    ));
    number(&rows[0], column)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn going_afk_removes_a_character_from_its_battleground_unless_it_is_in_combat() {
    let shard = warsong("battleground-afk", 1);
    deserter_spell(&shard);
    let (mut connection, guid) = entered_session(&shard);
    let calm = entity_number(&shard, guid, "unit_flags");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {guid}",
        calm | unit_flags::IN_COMBAT
    ));

    go_afk(&mut connection);
    receive(
        &mut connection,
        CMSG_LEAVE_BATTLEFIELD,
        &WARSONG_GULCH.to_le_bytes(),
    );

    assert!(
        player(&shard, guid).is_some(),
        "in combat, neither /afk nor a leave request takes it out"
    );
    assert_eq!(
        entity_number(&shard, guid, "player_flags") & player_flags::AFK,
        0
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {calm} WHERE guid = {guid}"
    ));
    go_afk(&mut connection);

    assert!(player(&shard, guid).is_none());
    assert_eq!(auras(&shard, guid, DESERTER), 1, "it deserted");
    assert_eq!(
        stored_map(&shard, guid),
        "0",
        "it returns to where it queued"
    );
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    assert_ne!(
        entity_number(&shard, guid, "player_flags") & player_flags::AFK,
        0,
        "it is still AFK after the return"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_battleground_ghost_reclaims_its_corpse_only_in_a_running_battle_and_rises_at_full_health() {
    let shard = warsong("battleground-corpse-reclaim", 1);
    fill(&shard, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    let instance_id = instance(&shard);
    let guid = FILLED.to_string();
    shard.assert_call("debug_set_health", &[&guid, "0"]);
    shard.assert_call("debug_repop", &[&guid]);
    // The first death delays the reclaim for 30 seconds.
    advance(&shard, 31);

    support::refused(
        &shard,
        "gw_reclaim_corpse",
        &[&support::actor(FILLED), "0"],
        "not in progress",
    );
    assert_eq!(status(&shard), WAIT_JOIN);

    shard.assert_call(
        "debug_skip_battleground_preparation",
        &[&instance_id.to_string()],
    );
    shard.assert_call("gw_reclaim_corpse", &[&support::actor(FILLED), "0"]);

    assert_eq!(
        entity_number(&shard, FILLED, "health"),
        entity_number(&shard, FILLED, "max_health")
    );
}

// A synthetic lockout naming a missing run forces teleport to refuse after admission begins.
fn refuse_port(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    guid: u64,
    map: u32,
    port: &[u8],
) {
    shard.insert_row(
        "game_raid_lockout",
        &[
            ("character_guid", &guid),
            ("map_id", &map),
            ("instance_id", &999_999),
            ("reset_at_micros", &1_900_000_000_000_000i64),
        ],
    );
    let error = connection
        .call("native_world_receive", json!([CMSG_BATTLEFIELD_PORT, port]))
        .expect_err("the teleport must roll back");
    assert!(error.contains("native_reply:[]"), "{error}");
    shard.assert_sql(&format!(
        "DELETE FROM game_raid_lockout WHERE map_id = {map}"
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_a_second_invitation_switches_battlegrounds_without_deserter() {
    let shard = warsong("battleground-switch", 1);
    deserter_spell(&shard);
    let (mut connection, guid) = invited_session(&shard);
    let home = place(&shard, guid);
    let start = [1285.0, 1281.0, -15.0];
    template(&shard, 3, ARATHI_BASIN_MAP, 1, [890, 891]);
    graveyard(&shard, ARATHI_BASIN_MAP, 890, start);
    graveyard(&shard, ARATHI_BASIN_MAP, 891, [708.0, 708.0, -17.0]);
    shard.assert_call("debug_fill_battleground_queue", &["529", "0", "1", "1"]);
    assert_eq!(
        statuses(
            &mut connection,
            "debug_queue_for_battleground",
            json!([guid, ARATHI_BASIN_MAP, false])
        ),
        [WAIT_QUEUE, WAIT_JOIN]
    );
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    assert_eq!(map_of(&shard, guid), WARSONG_GULCH);

    let mut port = ARATHI_BASIN_MAP.to_le_bytes().to_vec();
    port.push(1);
    let warsong = place(&shard, guid);
    refuse_port(&shard, &mut connection, guid, ARATHI_BASIN_MAP, &port);
    assert_eq!(place(&shard, guid), warsong);
    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
    assert_eq!(auras(&shard, guid, DESERTER), 0);
    assert_eq!(
        statuses(
            &mut connection,
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, port])
        ),
        [IN_PROGRESS, 0],
        "the new match starts before the old slot clears"
    );
    assert_eq!(player(&shard, guid).unwrap()["entered"], "false");
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
    let (map, _, at) = place(&shard, guid);
    assert_eq!((map, at), (ARATHI_BASIN_MAP, start));
    assert_eq!(auras(&shard, guid, DESERTER), 0);

    receive(
        &mut connection,
        CMSG_LEAVE_BATTLEFIELD,
        &ARATHI_BASIN_MAP.to_le_bytes(),
    );
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    assert_eq!(place(&shard, guid), home);
    assert_eq!(auras(&shard, guid, DESERTER), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_can_queue_a_member_playing_another_battleground_and_keeps_the_original_exit() {
    let shard = warsong("battleground-group-switch", 1);
    let (mut connection, guid) = invited_session(&shard);
    let home = place(&shard, guid);
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    stage(&shard, LEADER, 1);
    stage_group(&shard, LEADER, &[guid]);
    let leader = LEADER.to_string();
    shard.assert_call("debug_teleport", &[&leader, "1", "50", "10", "20", "0"]);
    assert_ne!(map_of(&shard, LEADER), home.0);
    refused(
        &shard,
        "debug_queue_for_battleground",
        &[&leader, "489", "true"],
        "GroupMemberQueued",
    );
    template(&shard, 3, ARATHI_BASIN_MAP, 1, [890, 891]);
    shard.assert_call("debug_queue_for_battleground", &[&leader, "529", "true"]);
    let seats = shard.query_rows(&format!(
        "SELECT queue_slot, return_map, return_x, return_y, return_z FROM game_battleground_queue_player WHERE character_guid = {guid}"
    ));
    let seat = &seats[0];
    assert_eq!(seat["queue_slot"], "1");
    assert_eq!(number::<u32>(seat, "return_map"), home.0);
    assert_eq!(
        ["return_x", "return_y", "return_z"].map(|axis| number::<f32>(seat, axis)),
        home.2
    );
    assert_eq!(map_of(&shard, guid), WARSONG_GULCH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_answer_at_the_invitation_deadline_clears_the_slot_before_the_next_tick() {
    let shard = warsong("battleground-late-answer", 1);
    let (mut connection, guid) = invited_session(&shard);
    let home = place(&shard, guid);
    shard.assert_sql(
        "UPDATE game_battleground_queue_group SET invite_expires_micros = 1800000000000000 WHERE side = 0",
    );
    assert_eq!(
        statuses(
            &mut connection,
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, enter_request()])
        ),
        [0]
    );
    assert_eq!(place(&shard, guid), home);
    assert!(player(&shard, guid).is_none());
    assert_eq!(invitations(&shard), [instance(&shard)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_on_a_taxi_flight_ends_the_flight_and_enters() {
    let shard = warsong("battleground-accept-in-flight", 1);
    let (mut connection, guid) = invited_session(&shard);
    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &guid),
            ("path_id", &1),
            ("source_node_id", &1),
            ("destination_node_id", &2),
        ],
    );

    refuse_port(
        &shard,
        &mut connection,
        guid,
        WARSONG_GULCH,
        &enter_request(),
    );
    assert!(player(&shard, guid).is_none());
    assert_eq!(invitations(&shard).len(), 2);
    assert_eq!(
        shard
            .query_rows("SELECT character_guid FROM game_active_taxi_flight")
            .len(),
        1
    );

    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);

    assert!(shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_active_taxi_flight WHERE character_guid = {guid}"
        ))
        .is_empty());
    assert_eq!(map_of(&shard, guid), WARSONG_GULCH);
    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn disconnecting_while_loading_into_a_battleground_makes_a_deserter() {
    let shard = warsong("battleground-loading-disconnect", 1);
    deserter_spell(&shard);
    let (mut connection, guid) = invited_session(&shard);
    let (mut observer, mate) = named_session(&shard, "SENTINEL", "Sentinel");
    observer
        .call(
            "debug_queue_for_battleground",
            json!([mate, WARSONG_GULCH, false]),
        )
        .unwrap();
    receive(&mut observer, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut observer, MSG_MOVE_WORLDPORT_ACK, &[]);
    assert_eq!(map_of(&shard, mate), WARSONG_GULCH);
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    assert_eq!(player(&shard, guid).unwrap()["entered"], "false");

    drop(connection);

    assert!(
        support::poll_until(support::POLL_TIMEOUT, || player(&shard, guid).is_none()),
        "the closed World Session leaves the battleground"
    );
    assert_eq!(auras(&shard, guid, DESERTER), 1);
    assert_eq!(stored_map(&shard, guid), "0", "it rests where it queued");
    receive(&mut observer, 0x02D3, &[]);
    let transitions: Vec<_> = observer
        .drain_packets()
        .into_iter()
        .filter(|packet| packet.body == guid.to_le_bytes())
        .filter_map(|packet| packet.opcode)
        .filter(|opcode| matches!(*opcode, 0x02EC | 0x02ED))
        .collect();
    assert_eq!(
        transitions,
        [0x02EC, 0x02ED],
        "the raid sees a join and a departure"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn inside_a_battleground_a_character_cannot_leave_or_convert_its_group() {
    let shard = warsong("battleground-party-requests", 1);
    let (mut connection, guid) = entered_session(&shard);
    stage(&shard, MEMBER, 1);
    stage_group(&shard, guid, &[MEMBER]);
    let groups = |shard: &Standalone| {
        shard.query_rows("SELECT group_type FROM game_group WHERE group_type = 0")
    };
    let raid = shard.query_rows(&format!(
        "SELECT raid_id FROM game_battleground_player WHERE character_guid = {guid}"
    ))[0]["raid_id"]
        .clone();
    assert_ne!(raid, "0");
    let raid_row = || {
        shard.query_rows(&format!(
            "SELECT group_type, loot_method FROM game_group WHERE group_id = {raid}"
        ))
    };
    assert_eq!(raid_row()[0]["group_type"], "1");
    assert_eq!(raid_row()[0]["loot_method"], "3");

    receive(&mut connection, CMSG_GROUP_RAID_CONVERT, &[]);
    receive(&mut connection, CMSG_GROUP_DISBAND, &[]);

    assert_eq!(groups(&shard).len(), 1, "the Group stands");
    assert_eq!(groups(&shard)[0]["group_type"], "0", "it is still a party");

    receive(
        &mut connection,
        CMSG_LEAVE_BATTLEFIELD,
        &WARSONG_GULCH.to_le_bytes(),
    );
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    receive(&mut connection, CMSG_GROUP_DISBAND, &[]);

    assert!(groups(&shard).is_empty(), "outside, it leaves its Group");
    assert!(
        raid_row().is_empty(),
        "the last departure removes the temporary raid"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_afk_character_enters_a_battleground_not_afk() {
    let shard = warsong("battleground-afk-entry", 1);
    let (mut connection, guid) = invited_session(&shard);
    go_afk(&mut connection);
    assert_ne!(
        entity_number(&shard, guid, "player_flags") & player_flags::AFK,
        0
    );

    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);

    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
    assert_eq!(
        entity_number(&shard, guid, "player_flags") & player_flags::AFK,
        0
    );
    assert!(shard
        .query_rows(&format!(
            "SELECT kind FROM game_character_away WHERE character_guid = {guid}"
        ))
        .is_empty());
}

/// The bodies of the SMSG_PARTY_COMMAND_RESULT packets a client request delivered.
fn party_results(connection: &mut ReducerConnection, opcode: u32, body: &[u8]) -> Vec<Vec<u8>> {
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap()
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_PARTY_COMMAND_RESULT))
        .map(|packet| packet.body.clone())
        .collect()
}

/// SMSG_PARTY_COMMAND_RESULT: the leave operation 2, the member name, then the result.
fn leave_result(member: &str, result: u32) -> Vec<u8> {
    [
        &2u32.to_le_bytes()[..],
        member.as_bytes(),
        &[0],
        &result.to_le_bytes()[..],
    ]
    .concat()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_uninvite_inside_a_battleground_removes_nobody() {
    uninvite_after_arrival("battleground-uninvite", false);
    uninvite_after_arrival("battleground-leader-uninvite", true);
}

fn uninvite_after_arrival(name: &str, leads_on_arrival: bool) {
    let shard = warsong(name, 1);
    let (mut connection, guid) = world_session(&shard);
    // The first Alliance test Character arrives first, so it leads the Battleground Raid.
    fill_at_level(&shard, 1, 1, 1);
    shard.assert_call("debug_accept_battleground_invitations", &[]);
    advance(&shard, 1);
    connection
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    stage(&shard, MEMBER, 1);
    if leads_on_arrival {
        stage_group(&shard, guid, &[MEMBER]);
    }
    receive(&mut connection, CMSG_BATTLEFIELD_PORT, &enter_request());
    receive(&mut connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    // Forming a party later cannot displace the incumbent raid leader.
    if !leads_on_arrival {
        assert_eq!(
            party_results(
                &mut connection,
                CMSG_GROUP_UNINVITE_GUID,
                &MEMBER.to_le_bytes()
            ),
            [leave_result("", 6)],
            "ERR_NOT_LEADER before forming a party"
        );
        stage_group(&shard, guid, &[MEMBER]);
    }
    let expected = if leads_on_arrival { 10 } else { 6 };
    assert_eq!(
        party_results(
            &mut connection,
            CMSG_GROUP_UNINVITE_GUID,
            &MEMBER.to_le_bytes()
        ),
        [leave_result("", expected)],
        "ERR_INTERNAL_BATTLEGROUND for raid leaders, ERR_NOT_LEADER otherwise"
    );
    assert_eq!(
        party_results(&mut connection, CMSG_GROUP_UNINVITE, b"Stranger\0"),
        [leave_result("Stranger", 2)],
        "ERR_TARGET_NOT_IN_GROUP_S"
    );
    assert_eq!(
        shard
            .query_rows("SELECT character_guid FROM game_group_member")
            .len(),
        2,
        "its own Group keeps both members"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn raid_warnings_follow_the_battleground_raid_and_its_assistants() {
    let shard = warsong("battle-raid-warning", 1);
    let (mut leader, _) = invited_session(&shard);
    let (mut member, guid) = named_session(&shard, "SENTINEL", "Sentinel");
    member
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    for connection in [&mut leader, &mut member] {
        receive(connection, CMSG_BATTLEFIELD_PORT, &enter_request());
        receive(connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    }
    let lines = |sender: &mut ReducerConnection, kind: u32| {
        let mut body = kind.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        body.extend(b"Incoming!\0");
        sender
            .call("native_world_receive", json!([CMSG_MESSAGECHAT, body]))
            .unwrap()
            .packets()
            .iter()
            .filter(|packet| {
                packet.opcode == Some(0x96) && packet.body.first() == Some(&(kind as u8))
            })
            .count()
    };
    assert_eq!(lines(&mut leader, 2), 0, "no original raid");
    assert_eq!(lines(&mut leader, 88), 2);
    assert_eq!(lines(&mut member, 88), 0);
    shard.assert_sql(&format!(
        "UPDATE game_battleground_player SET raid_slot = 128 WHERE character_guid = {guid}"
    ));
    assert_eq!(lines(&mut member, 88), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_push_reaches_the_active_battleground_raid_without_a_saved_party() {
    let shard = warsong("battle-raid-quest", 1);
    let (mut leader, sender) = invited_session(&shard);
    let (mut member, guid) = named_session(&shard, "SENTINEL", "Sentinel");
    member
        .call(
            "debug_queue_for_battleground",
            json!([guid, WARSONG_GULCH, false]),
        )
        .unwrap();
    for connection in [&mut leader, &mut member] {
        receive(connection, CMSG_BATTLEFIELD_PORT, &enter_request());
        receive(connection, MSG_MOVE_WORLDPORT_ACK, &[]);
    }
    let quest = 5_096_200u32;
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("quest_level", &1),
            ("title", &"Shared quest"),
            ("zone_or_sort", &12),
        ],
    );
    shard.insert_row(
        "game_quest_flags",
        &[
            ("quest_entry", &quest),
            ("flags", &lyracore_shared::quest::QUEST_FLAG_SHARABLE),
        ],
    );
    shard.assert_call(
        "debug_grant_quest",
        &[&sender.to_string(), &quest.to_string()],
    );
    receive(&mut leader, 0x019d, &quest.to_le_bytes());
    let offers = shard.query_rows(&format!(
        "SELECT sharer_guid FROM game_quest_share WHERE receiver_guid = {guid} AND quest_entry = {quest}"
    ));
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["sharer_guid"], sender.to_string());
}
