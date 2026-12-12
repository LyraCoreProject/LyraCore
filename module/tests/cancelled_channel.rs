mod support;

use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_MOD_HEALTH_REGEN_PCT, A_PERIODIC_TRIGGER, CAST_FLAG_CHANNELED, E_TRIGGER, T_SELF,
};
use serde_json::json;
use support::{actor, number, NativePacket, ReducerConnection, Standalone, WorldSessionObserver};

const CHARACTER: u64 = 1;
const CHANNEL: u32 = 5_143_501;
const CANCEL_CAST: u32 = 0x012F;
const CANCEL_CHANNEL: u32 = 0x013B;
const OTHER: u32 = CHANNEL + 1;
const CHANNEL_MS: u32 = 3_000;
const MSG_CHANNEL_UPDATE: u16 = 0x013A;
const SMSG_SPELL_FAILED_OTHER: u16 = 0x02A6;
const START_FORWARD: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_START_FORWARD;
const FORWARD: &str = "[1,0,0,0]";
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;
const PACKET_WAIT: Duration = Duration::from_secs(10);

/// Where the channel's one Aura points: at its caster, or at a wolf from an Aura on its caster.
#[derive(Clone, Copy)]
enum Aim {
    Caster,
    Wolf,
}

struct Staged {
    shard: Standalone,
    /// The unit the channel aims at.
    target: u64,
    /// The World Session of `CHARACTER`, the caster.
    caster: ReducerConnection,
    /// The World Session of a second Character a yard from the caster.
    bystander: ReducerConnection,
}

/// `CHARACTER` channels `CHANNEL` at `aim`, watched by a second Character in its own World Session.
fn stage(name: &str, aim: Aim) -> Staged {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_event_reaper_schedule");
    shard.clear_schedule("game_melee_schedule");
    let mut caster = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    caster.call("native_world_open", json!([42])).unwrap();
    caster
        .call("debug_native_enter_world", json!([CHARACTER]))
        .unwrap();
    let bystander = enter_beside_caster(&shard);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CHANNEL),
            ("name", &"Cancelled channel fixture"),
            ("cost", &0),
            ("duration_ms", &CHANNEL_MS),
            ("cast_flags", &CAST_FLAG_CHANNELED),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("range_yd", &30),
        ],
    );
    let (kind, target) = match aim {
        Aim::Caster => (A_MOD_HEALTH_REGEN_PCT, CHARACTER),
        Aim::Wolf => (A_PERIODIC_TRIGGER, spawn_wolf(&shard)),
    };
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CHANNEL, 0)),
            ("spell_id", &CHANNEL),
            ("effect_index", &0),
            ("kind", &kind),
            ("target", &T_SELF),
            ("period_ms", &1_000),
        ],
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &CHANNEL.to_string(),
            &target.to_string(),
        ],
    );
    assert!(channelling(&shard), "the channel must start");
    Staged {
        shard,
        target,
        caster,
        bystander,
    }
}

fn enter_beside_caster(shard: &Standalone) -> ReducerConnection {
    shard.assert_call(
        "debug_create_package_character",
        &[r#""cancelled-channel""#, r#""Bystander""#, "1", "1"],
    );
    let bystander: u64 = number(
        &shard
            .query_rows("SELECT guid FROM game_character WHERE name = 'Bystander'")
            .remove(0),
        "guid",
    );
    let (map_id, x, y, z) = caster_position(shard);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} \
         WHERE guid = {bystander}",
        x + 1.0
    ));
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([43])).unwrap();
    wire.call("debug_native_enter_world", json!([bystander]))
        .unwrap();
    wire
}

fn spawn_wolf(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "5.0"],
    );
    let wolf: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse().ok())
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE guid = {wolf}"
    ));
    wolf
}

fn caster_position(shard: &Standalone) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

fn channelling(shard: &Standalone) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE caster_guid = {CHARACTER} AND spell_id = {CHANNEL}"
        ))
        .is_empty()
}

fn step_forward(shard: &Standalone) {
    let (_, x, y, z) = caster_position(shard);
    let args = [
        actor(CHARACTER),
        START_FORWARD.to_string(),
        FORWARD.to_string(),
        (x + 3.0).to_string(),
        y.to_string(),
        z.to_string(),
        "0".to_string(),
        "10".to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

/// Every packet `wire` has seen, in send order, once one passes `done` or the wait runs out.
fn packets_until(
    wire: &mut ReducerConnection,
    done: impl Fn(&[NativePacket]) -> bool,
) -> Vec<NativePacket> {
    let deadline = Instant::now() + PACKET_WAIT;
    let mut packets = wire.drain_packets();
    packets.extend(wire.wait_for_packets(Duration::from_secs(1)).unwrap());
    while !done(&packets) && Instant::now() < deadline {
        packets.extend(wire.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
    packets.sort_by_key(|packet| packet.id);
    packets
}

fn has_opcode(packets: &[NativePacket], opcode: u16) -> bool {
    packets.iter().any(|packet| packet.opcode == Some(opcode))
}

/// The packets the caster's World Session receives that close a channel's bar or fail it.
fn caster_channel_packets(staged: &mut Staged) -> Vec<(Option<u16>, Vec<u8>)> {
    let connection = staged.caster.connection_id();
    let packets = packets_until(&mut staged.caster, |packets| {
        has_opcode(packets, MSG_CHANNEL_UPDATE)
    });
    let mut session = WorldSessionObserver::new(connection);
    session
        .received(&packets)
        .into_iter()
        .filter(|packet| {
            matches!(
                packet.opcode,
                Some(MSG_CHANNEL_UPDATE | SMSG_SPELL_FAILED_OTHER)
            )
        })
        .map(|packet| (packet.opcode, packet.body))
        .collect()
}

fn spell_failed_other() -> (Option<u16>, Vec<u8>) {
    (
        Some(SMSG_SPELL_FAILED_OTHER),
        [&CHARACTER.to_le_bytes()[..], &CHANNEL.to_le_bytes()].concat(),
    )
}

fn channel_bar_closed() -> (Option<u16>, Vec<u8>) {
    (Some(MSG_CHANNEL_UPDATE), 0u32.to_le_bytes().to_vec())
}

/// vmangos `Spell::cancel`: MSG_CHANNEL_UPDATE 0 to the caster, then SMSG_SPELL_FAILED_OTHER to
/// the caster and every unit that sees it.
fn assert_cancelled(staged: &mut Staged) {
    assert_eq!(
        caster_channel_packets(staged),
        [channel_bar_closed(), spell_failed_other()]
    );
    let connection = staged.bystander.connection_id();
    let packets = packets_until(&mut staged.bystander, |packets| {
        has_opcode(packets, SMSG_SPELL_FAILED_OTHER)
    });
    let mut session = WorldSessionObserver::new(connection);
    let failures: Vec<(Option<u16>, Vec<u8>)> = session
        .received(&packets)
        .into_iter()
        .filter(|packet| packet.opcode == Some(SMSG_SPELL_FAILED_OTHER))
        .map(|packet| (packet.opcode, packet.body))
        .collect();
    assert_eq!(
        failures,
        [spell_failed_other()],
        "the Character beside the caster sees the channel fail"
    );
}

fn cancel(staged: &mut Staged, opcode: u32, spell: u32) {
    staged
        .caster
        .call("native_world_receive", json!([opcode, spell.to_le_bytes()]))
        .unwrap();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancel_cast_matches_the_channel_by_spell_id() {
    let mut staged = stage("cancel-cast-channel-id", Aim::Caster);
    cancel(&mut staged, CANCEL_CAST, OTHER);
    assert!(channelling(&staged.shard));
    cancel(&mut staged, CANCEL_CAST, CHANNEL);
    assert!(!channelling(&staged.shard));
    assert_cancelled(&mut staged);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn channel_cancel_ignores_the_id_and_leaves_a_cast_and_queued_strike_alone() {
    let mut staged = stage("cancel-channel-slots", Aim::Caster);
    cancel(&mut staged, CANCEL_CHANNEL, OTHER);
    assert!(!channelling(&staged.shard));
    assert_cancelled(&mut staged);

    staged.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &OTHER),
            ("name", &"Timed cast"),
            ("cast_time_ms", &10_000),
            ("duration_ms", &CHANNEL_MS),
            ("gcd_ms", &0),
        ],
    );
    staged.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(OTHER, 0)),
            ("spell_id", &OTHER),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
        ],
    );
    staged
        .shard
        .assert_call("debug_begin_cast", &["1", &OTHER.to_string(), "1"]);
    staged
        .shard
        .assert_sql("UPDATE game_world_entity SET next_swing_spell = 78 WHERE guid = 1");
    let pending = |shard: &Standalone| {
        shard
            .query_rows("SELECT spell_id FROM game_pending_cast WHERE caster_guid = 1")
            .len()
    };
    let queued = |shard: &Standalone| {
        number::<u32>(
            &shard.query_rows("SELECT next_swing_spell FROM game_world_entity WHERE guid = 1")[0],
            "next_swing_spell",
        )
    };
    assert_eq!(pending(&staged.shard), 1);
    cancel(&mut staged, CANCEL_CHANNEL, OTHER);
    assert_eq!(pending(&staged.shard), 1);
    assert_eq!(queued(&staged.shard), 78);
    cancel(&mut staged, CANCEL_CAST, CHANNEL);
    assert_eq!(pending(&staged.shard), 1);
    assert_eq!(queued(&staged.shard), 0);
    cancel(&mut staged, CANCEL_CAST, OTHER);
    assert_eq!(pending(&staged.shard), 0);

    staged
        .shard
        .assert_call("debug_begin_cast", &["1", &OTHER.to_string(), "1"]);
    assert_eq!(pending(&staged.shard), 1);
    cancel(&mut staged, CANCEL_CAST, 0);
    assert_eq!(pending(&staged.shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn channel_cancel_preserves_a_triggered_channel_until_a_direct_recast() {
    let mut staged = stage("cancel-triggered-channel", Aim::Caster);
    cancel(&mut staged, CANCEL_CHANNEL, CHANNEL);
    assert!(!channelling(&staged.shard));
    staged.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &OTHER),
            ("name", &"Trigger channel"),
            ("gcd_ms", &0),
        ],
    );
    staged.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(OTHER, 0)),
            ("spell_id", &OTHER),
            ("kind", &E_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &CHANNEL),
        ],
    );
    staged
        .shard
        .assert_call("debug_force_cast", &["1", &OTHER.to_string()]);
    assert!(channelling(&staged.shard));
    cancel(&mut staged, CANCEL_CHANNEL, CHANNEL);
    assert!(channelling(&staged.shard));
    cancel(&mut staged, CANCEL_CAST, CHANNEL);
    assert!(!channelling(&staged.shard));
    staged
        .shard
        .assert_call("debug_force_cast", &["1", &CHANNEL.to_string()]);
    assert!(channelling(&staged.shard));
    cancel(&mut staged, CANCEL_CHANNEL, CHANNEL);
    assert!(!channelling(&staged.shard));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_caster_who_moves_ends_its_channel_and_a_character_beside_it_sees_it_fail() {
    let mut staged = stage("cancelled-channel-caster-moves", Aim::Caster);

    step_forward(&staged.shard);

    assert!(!channelling(&staged.shard), "moving must end the channel");
    assert_cancelled(&mut staged);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_a_channels_last_aura_ends_the_channel_and_a_character_beside_it_sees_it_fail() {
    let mut staged = stage("cancelled-channel-aura-cancelled", Aim::Caster);

    staged
        .shard
        .assert_call("gw_cancel_aura", &[&actor(CHARACTER), &CHANNEL.to_string()]);

    assert!(
        !channelling(&staged.shard),
        "cancelling its Aura must end the channel"
    );
    assert_cancelled(&mut staged);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_that_runs_its_full_duration_sends_no_failure() {
    let mut staged = stage("cancelled-channel-completes", Aim::Caster);

    staged.shard.assert_call(
        "debug_advance_roll_batch",
        &[&((CHANNEL_MS / 1000 + 1) * TICKS_PER_SECOND).to_string()],
    );

    assert!(!channelling(&staged.shard), "the channel must run out");
    assert_eq!(caster_channel_packets(&mut staged), [channel_bar_closed()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_whose_auras_sit_on_its_caster_runs_on_when_the_unit_it_aims_at_dies() {
    // vmangos `Spell::HasValidUnitPresentInTargetList`: Arcane Missiles needs only a living caster.
    let mut staged = stage("cancelled-channel-target-dies", Aim::Wolf);

    staged.shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &staged.target.to_string()],
    );
    staged.shard.assert_call(
        "debug_advance_roll_batch",
        &[&(TICKS_PER_SECOND + 2).to_string()],
    );
    assert!(
        channelling(&staged.shard),
        "the channel must outlive the unit it aims at"
    );

    staged.shard.assert_call(
        "debug_advance_roll_batch",
        &[&((CHANNEL_MS / 1000) * TICKS_PER_SECOND).to_string()],
    );
    assert!(!channelling(&staged.shard), "the channel must run out");
    assert_eq!(caster_channel_packets(&mut staged), [channel_bar_closed()]);
}
