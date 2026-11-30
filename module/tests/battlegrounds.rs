mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_FLAG, T_SELF};
use lyracore_test_support::ReducerConnection;
use serde_json::json;
use support::{group_op, number, Row, Standalone};

const WARSONG_GULCH: u32 = 489;
// vmangos `STATUS_WAIT_QUEUE` to `STATUS_WAIT_LEAVE`.
const WAIT_QUEUE: u32 = 1;
const WAIT_JOIN: u32 = 2;
const IN_PROGRESS: u32 = 3;
const WAIT_LEAVE: u32 = 4;
// The first test Character `debug_fill_battleground_queue` stages; Alliance comes first.
const FILLED: u64 = 489_000_000;
const ALLIANCE_FLAG_SPAWN: u64 = 9_489_001;
const HORDE_FLAG_SPAWN: u64 = 9_489_002;
const SILVERWING_FLAG: u32 = 179_830;
const WARSONG_FLAG: u32 = 179_831;
const WARSONG_FLAG_GROUND: u32 = 179_786;
const DESERTER: u32 = 26013;
// Each side starts beside the other side's flag, so a test Character reaches it without moving.
const ALLIANCE_START: [f32; 3] = [1523.0, 1481.0, 352.0];
const HORDE_START: [f32; 3] = [933.0, 1433.0, 345.0];
const SMSG_BATTLEFIELD_STATUS: u16 = 0x02D4;
const CMSG_BATTLEFIELD_PORT: u32 = 0x02D5;
const CMSG_LEAVE_BATTLEFIELD: u32 = 0x02E1;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0xDC;
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;

fn graveyard(shard: &Standalone, id: u32, at: [f32; 3]) {
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &id),
            ("map_id", &WARSONG_GULCH),
            ("x", &at[0]),
            ("y", &at[1]),
            ("z", &at[2]),
            ("o", &0.0),
            ("name", &"Warsong Gulch fixture"),
        ],
    );
}

fn flag(shard: &Standalone, spawn: u64, entry: u32, event: u8, at: [f32; 3]) {
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &entry),
            ("type_id", &24),
            ("display_id", &1),
            ("name", &"Flag fixture"),
            ("data0", &0),
            ("data1", &0),
        ],
    );
    shard.insert_row(
        "game_gameobject",
        &[
            ("guid", &spawn),
            ("template_entry", &entry),
            ("map_id", &WARSONG_GULCH),
            ("x", &(at[0] + 1.0)),
            ("y", &at[1]),
            ("z", &at[2]),
            ("orientation", &0.0),
            ("state", &0),
        ],
    );
    shard.insert_row(
        "game_battleground_spawn",
        &[
            ("id", &u32::from(event + 1)),
            ("map_id", &WARSONG_GULCH),
            ("spawn", &spawn),
            ("is_gameobject", &true),
            ("event", &event),
            ("variant", &0),
        ],
    );
}

/// A Shard that can run Warsong Gulch with `min_per_team` Characters a side, on the virtual clock.
fn warsong(name: &str, min_per_team: u32) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_battleground_template",
        &[
            ("kind", &2),
            ("map_id", &WARSONG_GULCH),
            ("min_players_per_team", &min_per_team),
            ("max_players_per_team", &10),
            ("min_level", &1),
            ("max_level", &60),
            ("alliance_win_spell", &0),
            ("alliance_lose_spell", &0),
            ("horde_win_spell", &0),
            ("horde_lose_spell", &0),
            ("alliance_start_loc", &769),
            ("horde_start_loc", &770),
            ("alliance_start_o", &0.0),
            ("horde_start_o", &0.0),
        ],
    );
    graveyard(&shard, 769, ALLIANCE_START);
    graveyard(&shard, 770, HORDE_START);
    graveyard(&shard, 771, ALLIANCE_START);
    graveyard(&shard, 772, HORDE_START);
    flag(&shard, ALLIANCE_FLAG_SPAWN, SILVERWING_FLAG, 0, HORDE_START);
    flag(&shard, HORDE_FLAG_SPAWN, WARSONG_FLAG, 1, ALLIANCE_START);
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &WARSONG_FLAG_GROUND),
            ("type_id", &26),
            ("display_id", &1),
            ("name", &"Dropped flag fixture"),
            ("data0", &0),
            ("data1", &0),
        ],
    );
    shard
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
    number(&battlegrounds(shard)[0], "status")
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
            "SELECT side, entered, deaths, objective_1, objective_2, awaits_resurrection \
             FROM game_battleground_player WHERE character_guid = {guid}"
        ))
        .into_iter()
        .next()
}

fn place(shard: &Standalone, guid: u64) -> (u32, u64, [f32; 3]) {
    let rows = shard.query_rows(&format!(
        "SELECT map_id, instance_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    let row = &rows[0];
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
        .remove(0)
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
    let shard = warsong(name, 1);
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
    let (shard, instance_id) = started("battleground-warsong-captures");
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

        shard.assert_call("debug_enter_areatrigger", &[&FILLED.to_string(), "3646"]);
        let row = &battlegrounds(&shard)[0];
        assert_eq!(number::<u32>(row, "alliance_score"), captures);
        assert_eq!(row["horde_score"], "0");
        let scored = player(&shard, FILLED).unwrap();
        assert_eq!(number::<u32>(&scored, "objective_1"), captures);
        if captures < 3 {
            assert_eq!(status(&shard), IN_PROGRESS);
            assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "1");
            advance(&shard, 22);
            assert_eq!(
                copy_of(&shard, instance_id, WARSONG_FLAG)["despawned"],
                "true",
                "a captured flag stays away 23 s"
            );
            advance(&shard, 3);
            assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "0");
        }
    }
    assert_eq!(status(&shard), WAIT_LEAVE);
    assert_eq!(battlegrounds(&shard)[0]["winner"], "1", "the Alliance won");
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

    advance(&shard, 9);
    assert_eq!(warsong_flag(&shard, instance_id, 1)["state"], "3");
    advance(&shard, 3);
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
    shard.assert_call("debug_set_health", &[&FILLED.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&FILLED.to_string()]);

    assert_eq!(
        place(&shard, FILLED),
        (WARSONG_GULCH, instance_id, ALLIANCE_START),
        "graveyard 771, in the battleground's own Instance"
    );
    assert_eq!(
        player(&shard, FILLED).unwrap()["awaits_resurrection"],
        "true"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_queues_as_one_entry_and_a_member_cannot_queue_twice() {
    let shard = warsong("battleground-group-join", 2);
    for guid in ["1", "2"] {
        shard.assert_call("debug_spawn_player_entity", &[guid]);
    }
    group_op(&shard, "0", 1, 2, 0);
    group_op(&shard, "1", 2, 0, 0);
    shard.assert_call("debug_queue_for_battleground", &["1", "489", "true"]);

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

    let again = shard.call("debug_queue_for_battleground", &["1", "489", "true"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&again.stdout),
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(!again.status.success(), "queued twice: {text}");
    assert!(text.contains("GroupMemberQueued"), "{text}");
}

fn deserter_spell(shard: &Standalone) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &DESERTER),
            ("name", &"Deserter fixture"),
            ("duration_ms", &900_000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DESERTER, 0)),
            ("spell_id", &DESERTER),
            ("kind", &A_FLAG),
            ("base_points", &0),
            ("target", &T_SELF),
        ],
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
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"WARSONG\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'WARSONG'")[0]["id"].clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Silverwing\"",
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
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Silverwing'")[0],
        "guid",
    );
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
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
    let mut port = WARSONG_GULCH.to_le_bytes().to_vec();
    port.push(1);
    assert_eq!(
        statuses(
            &mut connection,
            "native_world_receive",
            json!([CMSG_BATTLEFIELD_PORT, port])
        ),
        [IN_PROGRESS]
    );
    connection
        .call("native_world_receive", json!([MSG_MOVE_WORLDPORT_ACK, []]))
        .unwrap();
    assert_eq!(player(&shard, guid).unwrap()["entered"], "true");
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
