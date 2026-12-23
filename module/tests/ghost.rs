mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, SCENARIO_VENDOR_ENTRY, TEST_WOLF_ENTRY};
use lyracore_shared::constants::{player_flags, unit_flags, unit_vis_flags};
use lyracore_shared::packing::{power_type, unit_bytes_0};
use lyracore_shared::spell::taxonomy::*;
use lyracore_test_support::{NativeAudience, NativePacket};
use serde_json::json;
use support::{actor, enter_viewer, number, Row, Standalone};
use wire_client::decode::{self, Field};

fn fixture(name: &str, race: u8) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    // The seed has only a warrior start. The resurrecting priest also starts in Northshire.
    use lyracore_shared::constants::start_human_warrior as start;
    shard.insert_row(
        "game_start_position",
        &[
            (
                "race_class",
                &lyracore_package_delta::packed_race_class_id(start::RACE, 5),
            ),
            ("race", &start::RACE),
            ("class", &5),
            ("map_id", &start::MAP_ID),
            ("zone_id", &start::ZONE_ID),
            ("x", &start::X),
            ("y", &start::Y),
            ("z", &start::Z),
            ("orientation", &start::ORIENTATION),
            ("display_id", &49),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET race = {race} WHERE guid = 1"
    ));
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(
        &format!("UPDATE game_creature_template SET entry = 12861, display_id = 1825 WHERE entry = {TEST_WOLF_ENTRY}"),
    );
    for (spell, effects) in [
        (
            8326,
            [
                (A_FLAG, -20, 0, P_FLAG),
                (A_MOD_SPEED, 25, i32::from(SPEED_MOVE), P_SPEED_KIND),
                (A_MOD_SPEED, 25, i32::from(SPEED_SWIM), P_SPEED_KIND),
            ],
        ),
        (
            20584,
            [
                (A_MOD_SPEED, 50, i32::from(SPEED_MOVE), P_SPEED_KIND),
                (A_MOD_SPEED, 50, i32::from(SPEED_SWIM), P_SPEED_KIND),
                (A_TRANSFORM, 0, 12861, P_ENTRY),
            ],
        ),
    ] {
        insert_spell(&shard, spell, "Ghost", &effects);
    }
    shard
}

fn insert_spell(shard: &Standalone, spell: u32, name: &str, effects: &[(u8, i32, i32, u8)]) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("duration_ms", &4294967295u64),
            ("school_mask", &1),
        ],
    );
    for (index, (kind, amount, parameter, parameter_kind)) in effects.iter().copied().enumerate() {
        let id = (spell as u64) * 4 + index as u64;
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &amount),
                ("die_sides", &1),
                ("p_0", &parameter),
                ("p_0_kind", &parameter_kind),
            ],
        );
    }
}

fn entity(shard: &Standalone) -> Row {
    shard
        .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
        .remove(0)
}

fn release(shard: &Standalone) {
    shard.assert_call("debug_set_health", &["1", "0"]);
    shard.assert_call("debug_repop", &["1"]);
}

fn assert_ghost(shard: &Standalone, wisp: bool) {
    let row = entity(shard);
    assert_eq!(row["dead"], "true");
    assert_ne!(number::<u32>(&row, "player_flags") & player_flags::GHOST, 0);
    assert_ne!(
        number::<u32>(&row, "unit_bytes_1") & unit_vis_flags::GHOST,
        0
    );
    assert_eq!(row["health"], "1");
    let auras =
        shard.query_rows("SELECT eff_kind, eff_p0, amount FROM game_aura WHERE target_guid = 1");
    let strongest = |speed: u8| {
        auras
            .iter()
            .filter(|a| {
                number::<u8>(a, "eff_kind") == A_MOD_SPEED
                    && number::<i32>(a, "eff_p0") == i32::from(speed)
            })
            .map(|a| number::<i32>(a, "amount"))
            .max()
    };
    let bonus = if wisp { 50 } else { 25 };
    assert_eq!(strongest(SPEED_MOVE), Some(bonus));
    assert_eq!(strongest(SPEED_SWIM), Some(bonus));
    let native: u32 = number(&row, "native_display_id");
    assert_eq!(
        number::<u32>(&row, "display_id"),
        if wisp { 1825 } else { native }
    );
    let auras = shard.query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1");
    assert_eq!(auras.iter().filter(|a| a["spell_id"] == "8326").count(), 3);
    assert_eq!(
        auras.iter().filter(|a| a["spell_id"] == "20584").count(),
        if wisp { 3 } else { 0 }
    );
}

fn assert_alive(shard: &Standalone) {
    let row = entity(shard);
    assert_eq!(row["dead"], "false");
    assert_eq!(number::<u32>(&row, "player_flags") & player_flags::GHOST, 0);
    assert_eq!(
        number::<u32>(&row, "unit_bytes_1") & unit_vis_flags::GHOST,
        0
    );
    assert_eq!(row["display_id"], row["native_display_id"]);
    assert!(shard
        .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1")
        .iter()
        .all(|a| a["spell_id"] != "8326" && a["spell_id"] != "20584"));
}

const RELEASE_TIMERS: &str =
    "SELECT scheduled_id FROM game_spirit_release_timer WHERE character_guid = 1";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_outdoor_death_releases_once_after_six_minutes() {
    let shard = fixture("ghost-automatic-release", 1);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_set_health", &["1", "0"]);
    assert_eq!(shard.query_rows(RELEASE_TIMERS).len(), 1);
    // Bring only this six-minute wakeup into the next tick, leaving periodic
    // world schedules alone.
    let due =
        "SELECT parked_micros FROM game_conformance_arming WHERE due_micros = 1800000360000000";
    assert_eq!(shard.query_rows(due).len(), 1);
    shard.assert_sql("UPDATE game_conformance_arming SET due_micros = 1800000000050000 WHERE due_micros = 1800000360000000");
    shard.assert_call("debug_advance_virtual_clock", &["49999"]);
    assert_eq!(
        number::<u32>(&entity(&shard), "player_flags") & player_flags::GHOST,
        0
    );
    shard.assert_call("debug_advance_virtual_clock", &["1"]);
    assert_ghost(&shard, false);
    assert!(shard.query_rows(RELEASE_TIMERS).is_empty());
    assert_eq!(corpse_is_bones(&shard), "false");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn resurrection_cancels_release_and_the_streak_decays_while_dead() {
    let shard = fixture("ghost-streak", 1);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_set_health", &["1", "0"]);
    assert_eq!(entity(&shard)["death_expire_micros"], "1800000300000000");
    shard.assert_call("debug_set_health", &["1", "1"]);
    assert!(shard.query_rows(RELEASE_TIMERS).is_empty());
    shard
        .assert_sql("UPDATE game_conformance_clock SET now_micros = 1800000001000000 WHERE id = 0");
    shard.assert_call("debug_set_health", &["1", "0"]);
    assert_eq!(entity(&shard)["death_expire_micros"], "1800000601000000");
    // Release 280 seconds into the second death. One full period remains.
    shard
        .assert_sql("UPDATE game_conformance_clock SET now_micros = 1800000281000000 WHERE id = 0");
    shard.assert_call("debug_repop", &["1"]);
    assert!(shard.query_rows(RELEASE_TIMERS).is_empty());
    assert_eq!(
        shard.query_rows("SELECT reclaim_delay_micros FROM game_corpse WHERE owner_guid = 1")[0]
            ["reclaim_delay_micros"],
        "60000000"
    );
    let ghost = entity(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_corpse SET x = {}, y = {}, z = {} WHERE owner_guid = 1",
        ghost["x"], ghost["y"], ghost["z"]
    ));
    shard
        .assert_sql("UPDATE game_conformance_clock SET now_micros = 1800000310000000 WHERE id = 0");
    support::refused(
        &shard,
        "gw_reclaim_corpse",
        &[&actor("1"), "1"],
        "delay not elapsed",
    );
    shard
        .assert_sql("UPDATE game_conformance_clock SET now_micros = 1800000311000000 WHERE id = 0");
    shard.assert_call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    assert_alive(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ghost_speed_changes_precede_water_walking_and_only_release_unroots() {
    const RUN: u16 = 0xe2;
    const SWIM: u16 = 0xe6;
    const WATER: u16 = 0xde;
    const LAND: u16 = 0xdf;
    const UNROOT: u16 = 0xea;
    let movement = |packets: &[NativePacket]| {
        packets
            .iter()
            .filter_map(|packet| packet.opcode)
            .filter(|&opcode| {
                matches!(
                    opcode,
                    RUN | SWIM | WATER | LAND | UNROOT | SMSG_CORPSE_RECLAIM_DELAY
                )
            })
            .collect::<Vec<_>>()
    };
    // All five orders start with the mover's packed guid followed by a shared u32 counter.
    let counters = |packets: &[NativePacket]| {
        packets
            .iter()
            .filter(|packet| matches!(packet.opcode, Some(RUN | SWIM | WATER | LAND | UNROOT)))
            .map(|packet| {
                let start = 1 + packet.body[0].count_ones() as usize;
                u32::from_le_bytes(packet.body[start..start + 4].try_into().unwrap())
            })
            .collect::<Vec<_>>()
    };
    let shard = fixture("ghost-movement-orders", 1);
    let (guid, mut wire) = enter_viewer(&shard, "Walker");
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    let released = wire.call("debug_repop", json!([guid])).unwrap();
    assert_eq!(
        movement(released.packets()),
        [RUN, SWIM, WATER, UNROOT, SMSG_CORPSE_RECLAIM_DELAY]
    );
    let release_orders = counters(released.packets());
    let first = release_orders[0];
    assert_ne!(first, 0, "death already issued a root order");
    assert_eq!(release_orders, [first, first + 1, first + 2, first + 3]);
    let revived = wire.call("debug_spirit_healer_res", json!([guid])).unwrap();
    assert_eq!(movement(revived.packets()), [RUN, SWIM, LAND]);
    let revive_orders = counters(revived.packets());
    let next = revive_orders[0];
    assert!(next > first + 3);
    assert_eq!(revive_orders, [next, next + 1, next + 2]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn night_elf_release_applies_wisp_and_spirit_healer_restores_native_form() {
    let shard = fixture("ghost-wisp", 4);
    release(&shard);
    assert_ghost(&shard, true);
    shard.assert_call("debug_repop", &["1"]);
    assert_ghost(&shard, true);
    shard.assert_call("debug_spirit_healer_res", &["1"]);
    assert_alive(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn human_release_keeps_native_form() {
    let shard = fixture("ghost-human", 1);
    release(&shard);
    assert_ghost(&shard, false);
    shard.assert_call("debug_spirit_healer_res", &["1"]);
    assert_alive(&shard);
}

fn bind_session(shard: &Standalone) {
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn battleground_recovery_repairs_the_home_bind_before_using_it_as_an_exit() {
    use lyracore_shared::constants::start_human_warrior as start;

    let shard = fixture("ghost-battle-home", start::RACE);
    bind_session(&shard);
    release(&shard);
    shard.assert_call("debug_logout_character", &["1"]);
    // A restart left a saved ghost with no battleground seat or entry point.
    shard.assert_sql(
        "UPDATE game_character SET map_id = 489, home_map = 9999, home_x = 42 WHERE guid = 1",
    );
    shard.assert_sql("UPDATE game_corpse SET map_id = 489 WHERE owner_guid = 1");
    bind_session(&shard);
    shard.assert_call("gw_player_login", &["1", &actor("1")]);

    let player = entity(&shard);
    assert_eq!(number::<u32>(&player, "map_id"), start::MAP_ID);
    assert_eq!(number::<f32>(&player, "x"), start::X);
    assert_alive(&shard);
    let maximum = number::<u32>(&player, "max_health");
    assert!((maximum / 2..maximum).contains(&number::<u32>(&player, "health")));
    assert!(shard
        .query_rows("SELECT guid FROM game_corpse WHERE owner_guid = 1")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wisp_and_corpse_survive_logout_and_world_entry() {
    let shard = fixture("ghost-relog", 4);
    bind_session(&shard);
    release(&shard);
    shard.assert_call("debug_logout_character", &["1"]);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_corpse WHERE owner_guid = 1")
            .len(),
        1
    );
    bind_session(&shard);
    for entry in ["gw_player_login", "gw_player_world_port"] {
        shard.assert_call(entry, &["1", &actor("1")]);
        assert_ghost(&shard, true);
    }
}

fn link_graveyard(shard: &Standalone, [x, y, z]: [f32; 3], grave: u32) {
    use lyracore_shared::terrain::cell_index;

    let area = 5_101_001;
    shard.insert_row("game_area", &[("id", &area), ("name", &"Fixture")]);
    shard.insert_row(
        "game_graveyard_zone",
        &[
            ("row_id", &grave),
            ("safe_loc_id", &grave),
            ("zone_id", &area),
        ],
    );
    let cell = support::flat_terrain_cell(cell_index(x).unwrap(), cell_index(y).unwrap(), z, area);
    support::put_terrain_cells(shard, 0, &[cell]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_passenger_releases_alive_at_full_health_at_the_linked_graveyard() {
    let shard = fixture("ghost-passenger", 1);
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &5_101_000),
            ("x", &150),
            ("y", &200),
            ("z", &30),
            ("name", &"Pier"),
        ],
    );
    link_graveyard(&shard, [100.0, 200.0, 30.0], 5_101_000);
    shard.assert_call("debug_teleport", &["1", "0", "100", "200", "30", "0"]);
    shard.insert_row(
        "game_transport_passenger",
        &[("character_guid", &1u64), ("transport_entry", &42u32)],
    );
    release(&shard);
    assert_alive(&shard);
    let player = entity(&shard);
    assert_eq!(player["health"], player["max_health"]);
    assert_eq!(number::<f32>(&player, "x"), 150.0);
    assert!(shard
        .query_rows("SELECT * FROM game_transport_passenger")
        .is_empty());
}

const CMSG_LOGOUT_REQUEST: u32 = 0x4b;
const SMSG_CORPSE_RECLAIM_DELAY: u16 = 0x0269;

fn release_timer(packets: &[NativePacket], connection: u128, guid: u64) -> Option<bool> {
    support::object_updates(packets, connection, guid)
        .into_iter()
        .rev()
        .find_map(|(_, values)| values.get("field_1222").map(|word| word & 0x08 != 0))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_outdoor_death_sends_the_release_timer_and_a_dungeon_death_clears_it() {
    let shard = fixture("ghost-release-flag", 1);
    let (guid, mut wire) = enter_viewer(&shard, "Walker");
    let died = wire.call("debug_set_health", json!([guid, 0])).unwrap();
    assert_eq!(
        release_timer(died.packets(), wire.connection_id(), guid),
        Some(true)
    );
    wire.call("debug_set_health", json!([guid, 1])).unwrap();
    shard.insert_row(
        "game_map",
        &[("id", &5100123), ("map_type", &1), ("name", &"Dungeon")],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 5100123 WHERE guid = {guid}"
    ));
    let died = wire.call("debug_set_health", json!([guid, 0])).unwrap();
    assert_eq!(
        release_timer(died.packets(), wire.connection_id(), guid),
        Some(false)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_elapsed_reclaim_delay_is_not_replayed_on_login() {
    let shard = fixture("ghost-expired-delay", 1);
    bind_session(&shard);
    release(&shard);
    shard.assert_call("debug_logout_character", &["1"]);
    shard.assert_call("debug_age_corpse", &[CORPSE, "360"]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([43])).unwrap();
    let entered = wire.call("debug_native_enter_world", json!([1])).unwrap();
    assert_ghost(&shard, false);
    assert!(!entered
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(SMSG_CORPSE_RECLAIM_DELAY)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_dead_logs_in_as_a_ghost_at_the_graveyard() {
    let shard = fixture("ghost-dead-logout", 1);
    shard.assert_sql("DELETE FROM game_graveyard_zone");
    shard.assert_sql("DELETE FROM game_graveyard");
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &5_101_000),
            ("x", &-9100.0f32),
            ("y", &100.0f32),
            ("z", &70.0f32),
            ("name", &"Fixture graveyard"),
        ],
    );
    let (sleeper, mut wire) = enter_viewer(&shard, "Sleeper");
    let row = |table: &str, key: &str| {
        shard
            .query_rows(&format!("SELECT * FROM {table} WHERE {key} = {sleeper}"))
            .remove(0)
    };
    let place = |row: &Row| ["x", "y", "z"].map(|axis| number::<f32>(row, axis));
    let died_at = place(&row("game_world_entity", "guid"));
    link_graveyard(&shard, died_at, 5_101_000);
    shard.assert_call("debug_set_health", &[&sleeper.to_string(), "0"]);

    // Resting, the logout is instant.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {sleeper}"
    ));
    wire.call("native_world_receive", json!([CMSG_LOGOUT_REQUEST, []]))
        .unwrap();

    let stored = row("game_character", "guid");
    assert_eq!(
        (
            &stored["online"][..],
            &stored["pending_ghost"][..],
            &stored["health"][..]
        ),
        ("false", "true", "1")
    );
    assert_eq!(place(&stored), [-9100.0, 100.0, 70.0]);
    let corpse = row("game_corpse", "owner_guid");
    assert_eq!(corpse["is_bones"], "false");
    assert_eq!(place(&corpse), died_at);

    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([43])).unwrap();
    let entered = wire
        .call("debug_native_enter_world", json!([sleeper]))
        .unwrap();

    assert_eq!(
        release_timer(entered.packets(), wire.connection_id(), sleeper),
        Some(true)
    );
    let ghost = row("game_world_entity", "guid");
    assert_eq!((&ghost["dead"][..], &ghost["health"][..]), ("true", "1"));
    assert_ne!(
        number::<u32>(&ghost, "player_flags") & player_flags::GHOST,
        0
    );
    assert_eq!(place(&ghost), [-9100.0, 100.0, 70.0]);
    assert!(
        entered
            .packets()
            .iter()
            .any(|packet| packet.opcode == Some(SMSG_CORPSE_RECLAIM_DELAY)),
        "the returning ghost learns when it may reclaim its corpse"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn corpse_reclaim_restores_native_form() {
    let shard = fixture("ghost-reclaim", 4);
    release(&shard);
    let ghost = entity(&shard);
    shard.assert_sql(&format!("UPDATE game_corpse SET x = {}, y = {}, z = {}, reclaim_delay_micros = 0 WHERE owner_guid = 1", ghost["x"], ghost["y"], ghost["z"]));
    shard.assert_call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    assert_alive(&shard);
}

const CORPSE: &str = "17366161638117343233";

fn corpse_is_bones(shard: &Standalone) -> String {
    shard.query_rows("SELECT is_bones FROM game_corpse WHERE owner_guid = 1")[0]["is_bones"].clone()
}

fn move_corpse_to_ghost(shard: &Standalone) {
    let ghost = entity(shard);
    shard.assert_sql(&format!("UPDATE game_corpse SET x = {}, y = {}, z = {}, reclaim_delay_micros = 0 WHERE owner_guid = 1", ghost["x"], ghost["y"], ghost["z"]));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_reclaims_its_corpse_after_six_minutes() {
    let shard = fixture("ghost-reclaim-late", 4);
    release(&shard);
    shard.assert_call("debug_age_corpse", &[CORPSE, "360"]);
    assert_eq!(corpse_is_bones(&shard), "false");
    move_corpse_to_ghost(&shard);
    shard.assert_call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    assert_alive(&shard);
    assert_eq!(corpse_is_bones(&shard), "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_corpse_expires_to_bones_after_three_days_and_a_ghost_cannot_reclaim_it() {
    let shard = fixture("ghost-reclaim-expired", 4);
    release(&shard);
    shard.assert_call("debug_age_corpse", &[CORPSE, "259201"]);
    assert_eq!(corpse_is_bones(&shard), "true");
    move_corpse_to_ghost(&shard);
    let refusal = shard.call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    assert!(!refusal.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&refusal.stdout),
        String::from_utf8_lossy(&refusal.stderr)
    );
    assert!(output.contains("corpse has decayed to bones"), "{output}");
    assert_ghost(&shard, true);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_that_logs_in_after_its_corpse_turned_to_bones_is_revived_at_half_health() {
    let shard = fixture("ghost-login-bones", 4);
    bind_session(&shard);
    release(&shard);
    shard.assert_call("debug_logout_character", &["1"]);
    shard.assert_call("debug_age_corpse", &[CORPSE, "259201"]);
    bind_session(&shard);
    shard.assert_call("gw_player_login", &["1", &actor("1")]);
    assert_alive(&shard);
    let row = entity(&shard);
    let (health, max_health): (u32, u32) = (number(&row, "health"), number(&row, "max_health"));
    assert!(
        (max_health / 2..max_health).contains(&health),
        "{health} of {max_health}"
    );
    assert_eq!(corpse_is_bones(&shard), "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bones_of_a_revived_character_disappear_after_an_hour() {
    let shard = fixture("ghost-bones-expiry", 4);
    release(&shard);
    move_corpse_to_ghost(&shard);
    shard.assert_call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    shard.assert_call("debug_age_corpse", &[CORPSE, "3500"]);
    assert_eq!(corpse_is_bones(&shard), "true");
    shard.assert_call("debug_age_corpse", &[CORPSE, "3601"]);
    assert!(shard
        .query_rows("SELECT guid FROM game_corpse WHERE owner_guid = 1")
        .is_empty());
}

const SMSG_DESTROY_OBJECT: u16 = 0x00aa;
// UPDATETYPE_CREATE_OBJECT, and UPDATETYPE_CREATE_OBJECT2 for an object that just entered the map.
const CREATE_OBJECT: u64 = 2;
const CREATE_OBJECT2: u64 = 3;
// Build 5875 CORPSE_FIELD_FLAGS.
const CORPSE_FIELD_FLAGS: &str = "field_35";
// vmangos Corpse.h CORPSE_FLAG_UNK2 | CORPSE_FLAG_BONES.
const BONES_FLAGS: u64 = 0x05;

#[derive(Debug, PartialEq)]
enum CorpseSeen {
    Destroyed,
    Created { kind: u64, flags: u64 },
}

fn corpse_seen(packets: &[NativePacket], connection: u128) -> Vec<CorpseSeen> {
    let corpse: u64 = CORPSE.parse().unwrap();
    let mut packets = packets.to_vec();
    packets.sort_by_key(|packet| packet.id);
    packets
        .into_iter()
        .filter_map(|packet| {
            let (NativeAudience::Grant(recipient) | NativeAudience::Revoke(recipient)) =
                packet.audience
            else {
                return None;
            };
            let opcode = packet.opcode?;
            if recipient.connection != connection || recipient.entity_guid != corpse {
                return None;
            }
            let body = packet.body;
            if opcode == SMSG_DESTROY_OBJECT {
                assert_eq!(body, corpse.to_le_bytes());
                return Some(CorpseSeen::Destroyed);
            }
            let packet = decode::decode(opcode, &body).unwrap();
            let Some(Field::List(objects)) = packet.fields.get("objects") else {
                panic!("a corpse CREATE carries objects: {packet:?}");
            };
            let [Field::Object(object)] = objects.as_slice() else {
                panic!("a corpse CREATE carries one object: {packet:?}");
            };
            let unsigned = |field: Option<&Field>| match field {
                Some(Field::Unsigned(value) | Field::Guid(value)) => *value,
                other => panic!("expected an unsigned field, got {other:?}"),
            };
            assert_eq!(unsigned(object.get("guid")), corpse);
            let Some(Field::Object(values)) = object.get("values") else {
                panic!("a corpse CREATE carries values: {object:?}");
            };
            Some(CorpseSeen::Created {
                kind: unsigned(object.get("kind")),
                flags: unsigned(values.get(CORPSE_FIELD_FLAGS)),
            })
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_sees_a_revived_characters_corpse_destroyed_then_created_as_bones() {
    let shard = fixture("ghost-bones-viewer", 4);
    let (watcher, mut viewer) = enter_viewer(&shard, "Watcher");
    let at = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {watcher}"
    ))[0];
    viewer
        .call(
            "debug_teleport",
            json!([
                1,
                number::<u32>(at, "map_id"),
                number::<f32>(at, "x"),
                number::<f32>(at, "y"),
                number::<f32>(at, "z"),
                0.0
            ]),
        )
        .unwrap();
    release(&shard);
    let revived = viewer.call("debug_spirit_healer_res", json!([1])).unwrap();
    assert_eq!(corpse_is_bones(&shard), "true");
    assert_eq!(
        corpse_seen(revived.packets(), viewer.connection_id()),
        [
            CorpseSeen::Destroyed,
            CorpseSeen::Created {
                kind: CREATE_OBJECT2,
                flags: BONES_FLAGS
            }
        ],
        "vmangos Map::RemoveCorpses removes the body, then adds bones under the same GUID"
    );

    let (_, mut late) = enter_viewer(&shard, "Latecomer");
    assert_eq!(
        corpse_seen(&late.drain_packets(), late.connection_id()),
        [CorpseSeen::Created {
            kind: CREATE_OBJECT,
            flags: BONES_FLAGS
        }],
        "a viewer arriving later sees only the bones"
    );
}

// Build 5875 CORPSE_FIELD_GUILD and CORPSE_FIELD_ITEM; the main hand is equipment slot 15.
const CORPSE_FIELD_GUILD: &str = "field_34";
const CORPSE_FIELD_ITEM_MAIN_HAND: &str = "field_28";
// vmangos Corpse.h CORPSE_FLAG_UNK2, HIDE_HELM and HIDE_CLOAK.
const RESURRECTABLE_HIDDEN_FLAGS: u64 = 0x04 | 0x08 | 0x10;
const GUILD: u32 = 77;
const BLADE_DISPLAY: u32 = 4321;

/// The values of each corpse CREATE `connection` received, by field name.
fn corpse_creates(
    packets: &[NativePacket],
    connection: u128,
) -> Vec<std::collections::BTreeMap<String, u64>> {
    let corpse: u64 = CORPSE.parse().unwrap();
    packets
        .iter()
        .filter_map(|packet| {
            let NativeAudience::Grant(recipient) = packet.audience else {
                return None;
            };
            if recipient.connection != connection || recipient.entity_guid != corpse {
                return None;
            }
            let decoded = decode::decode(packet.opcode?, &packet.body).unwrap();
            let Some(Field::List(objects)) = decoded.fields.get("objects") else {
                panic!("a corpse CREATE carries objects: {decoded:?}");
            };
            let [Field::Object(object)] = objects.as_slice() else {
                panic!("a corpse CREATE carries one object: {decoded:?}");
            };
            let Some(Field::Object(values)) = object.get("values") else {
                panic!("a corpse CREATE carries values: {object:?}");
            };
            Some(
                values
                    .iter()
                    .filter_map(|(name, field)| match field {
                        Field::Unsigned(value) | Field::Guid(value) => Some((name.clone(), *value)),
                        _ => None,
                    })
                    .collect(),
            )
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_corpse_looks_like_its_character_and_its_bones_keep_only_the_guild() {
    let shard = fixture("ghost-corpse-look", 1);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET display_id = {BLADE_DISPLAY} WHERE entry = {FIXTURE_BLADE}"
    ));
    shard.assert_call("debug_equip_weapon", &["1", &FIXTURE_BLADE.to_string()]);
    let inventory_type: u32 = number(
        &shard.query_rows(&format!(
            "SELECT inventory_type FROM game_item_template WHERE entry = {FIXTURE_BLADE}"
        ))[0],
        "inventory_type",
    );
    shard.insert_row(
        "game_guild_member",
        &[
            ("character_guid", &1),
            ("guild_id", &GUILD),
            ("name", &"Ghost"),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = {} WHERE guid = 1",
        player_flags::HIDE_HELM | player_flags::HIDE_CLOAK
    ));
    let (watcher, mut viewer) = enter_viewer(&shard, "Watcher");
    let at = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {watcher}"
    ))[0];
    viewer
        .call(
            "debug_teleport",
            json!([
                1,
                number::<u32>(at, "map_id"),
                number::<f32>(at, "x"),
                number::<f32>(at, "y"),
                number::<f32>(at, "z"),
                0.0
            ]),
        )
        .unwrap();
    shard.assert_call("debug_set_health", &["1", "0"]);

    let released = viewer.call("debug_repop", json!([1])).unwrap();
    let bodies = corpse_creates(released.packets(), viewer.connection_id());
    let [body] = bodies.as_slice() else {
        panic!("one corpse CREATE for the viewer, got {bodies:?}");
    };
    assert_eq!(body[CORPSE_FIELD_GUILD], u64::from(GUILD));
    assert_eq!(body[CORPSE_FIELD_FLAGS], RESURRECTABLE_HIDDEN_FLAGS);
    assert_eq!(
        body[CORPSE_FIELD_ITEM_MAIN_HAND],
        u64::from(BLADE_DISPLAY | (inventory_type << 24)),
        "vmangos Player::CreateCorpse: display id, with the inventory type in the top byte"
    );

    let revived = viewer.call("debug_spirit_healer_res", json!([1])).unwrap();
    let bodies = corpse_creates(revived.packets(), viewer.connection_id());
    let [bones] = bodies.as_slice() else {
        panic!("one bones CREATE for the viewer, got {bodies:?}");
    };
    assert_eq!(bones[CORPSE_FIELD_GUILD], u64::from(GUILD));
    assert_eq!(bones[CORPSE_FIELD_FLAGS], BONES_FLAGS);
    assert!(
        !bones.contains_key(CORPSE_FIELD_ITEM_MAIN_HAND),
        "vmangos Map::RemoveCorpses clears the bones' items"
    );
}

fn power_after_reclaim(name: &str, class: u32, power_type: u32, max_power: u32, power: u32) -> u32 {
    let shard = fixture(name, 1);
    let bytes: u32 = number(&entity(&shard), "unit_bytes_0");
    let bytes = (bytes & 0x00FF_00FF) | (class << 8) | (power_type << 24);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, unit_bytes_0 = {bytes}, \
         max_power = {max_power}, power = {power} WHERE guid = 1"
    ));
    release(&shard);
    let ghost = entity(&shard);
    shard.assert_sql(&format!("UPDATE game_corpse SET x = {}, y = {}, z = {}, reclaim_delay_micros = 0 WHERE owner_guid = 1", ghost["x"], ghost["y"], ghost["z"]));
    shard.assert_call("gw_reclaim_corpse", &[&actor("1"), "1"]);
    assert_alive(&shard);
    number(&entity(&shard), "power")
}

// The reclaimed Character regenerates at once, so a power that returns above 0 lands within a few ticks.
const REGEN_ALLOWANCE: u32 = 200;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn corpse_reclaim_returns_half_the_mana() {
    let mana = power_after_reclaim("reclaim-mana", 8, 0, 100_000, 100);
    assert!((50_000..50_000 + REGEN_ALLOWANCE).contains(&mana), "{mana}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn corpse_reclaim_returns_no_rage() {
    assert_eq!(power_after_reclaim("reclaim-rage", 1, 1, 1000, 600), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn corpse_reclaim_returns_half_the_energy() {
    let energy = power_after_reclaim("reclaim-energy", 4, 3, 10_000, 100);
    assert!(
        (5_000..5_000 + REGEN_ALLOWANCE).contains(&energy),
        "{energy}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_cannot_use_a_stale_self_resurrection_option() {
    let shard = fixture("ghost-self-res", 4);
    release(&shard);
    insert_spell(
        &shard,
        5090000,
        "Self resurrection",
        &[(E_SELF_RESURRECT, 50, 0, P_NONE)],
    );
    shard.insert_row(
        "game_self_resurrect_option",
        &[("character_guid", &1), ("spell_id", &5090000)],
    );
    let refusal = shard.call("gw_self_resurrect", &[&actor("1")]);
    assert!(!refusal.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&refusal.stdout),
        String::from_utf8_lossy(&refusal.stderr)
    );
    assert!(output.contains("caller is a ghost"), "{output}");
    assert_ghost(&shard, true);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_corpse WHERE owner_guid = 1")
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ghost_effects_cannot_be_cancelled() {
    let shard = fixture("ghost-cancel", 4);
    release(&shard);
    for spell in ["8326", "20584"] {
        assert!(!shard
            .call("gw_cancel_aura", &[&actor("1"), spell])
            .status
            .success());
        assert_ghost(&shard, true);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wisp_survives_cross_shard_transfer() {
    let source = fixture("ghost-transfer-source", 4);
    let destination = fixture("ghost-transfer-destination", 4);
    destination.assert_sql("DELETE FROM game_world_entity WHERE guid = 1");
    release(&source);
    source.assert_call(
        "begin_transfer",
        &[
            "509675",
            &actor("1"),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "true",
        ],
    );
    let out = source.query_rows("SELECT blob FROM game_transfer_out WHERE transfer_id = 509675");
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    let system = actor("0");
    destination.assert_call("import_character_blob", &["509675", &blob, &system]);
    source.assert_call("confirm_import", &["509675", &system]);
    source.assert_call("finish_transfer", &["509675", &system]);
    destination.assert_call("release_transfer", &["509675", &system]);
    bind_session(&destination);
    destination.assert_call("gw_player_world_port", &["1", &actor("1")]);
    assert_ghost(&destination, true);
    destination.assert_call("debug_spirit_healer_res", &["1"]);
    assert_alive(&destination);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_breaks_a_transform_and_restores_the_native_body() {
    let shard = fixture("transform-damage", 1);
    insert_spell(
        &shard,
        5090001,
        "Damage breaking transform",
        &[(A_TRANSFORM, 0, 12861, P_ENTRY)],
    );
    shard.assert_sql("UPDATE game_spell SET aura_interrupt = 1 WHERE spell_id = 5090001");
    shard.assert_call("debug_cast_at", &["1", "5090001", "1"]);
    assert_eq!(entity(&shard)["display_id"], "1825");
    shard.assert_call("debug_apply_damage", &["1", "1", "0"]);
    let row = entity(&shard);
    assert_eq!(row["display_id"], row["native_display_id"]);
    assert!(shard
        .query_rows("SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = 5090001")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_living_transform_survives_logout_and_world_entry() {
    let shard = fixture("transform-relog", 1);
    insert_spell(
        &shard,
        5090001,
        "Living transform",
        &[(A_TRANSFORM, 0, 12861, P_ENTRY)],
    );
    shard.assert_call("debug_cast_at", &["1", "5090001", "1"]);
    shard.assert_call("debug_logout_character", &["1"]);
    bind_session(&shard);
    shard.assert_call("gw_player_login", &["1", &actor("1")]);
    let row = entity(&shard);
    assert_eq!(row["dead"], "false");
    assert_eq!(row["display_id"], "1825");
    shard.assert_call("gw_cancel_aura", &[&actor("1"), "5090001"]);
    assert_eq!(entity(&shard)["display_id"], row["native_display_id"]);
}

fn set_resurrection_vitals(shard: &Standalone, max_health: u32, max_mana: u32) {
    // Keep regeneration from changing the restored amounts before the assertions.
    let flags = number::<u32>(&entity(shard), "unit_flags") | unit_flags::IN_COMBAT;
    let priest = unit_bytes_0(4, 5, 0, power_type::MANA);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, unit_flags = {flags}, \
         combat_until_ms = {0}, mana_regen_paused_until_ms = {0}, unit_bytes_0 = {priest}, \
         max_health = {max_health}, max_power = {max_mana} WHERE guid = 1",
        u64::MAX,
    ));
}

fn offer_resurrection(
    shard: &Standalone,
    name: &str,
    spell: u32,
    effect: (u8, i32, i32, u8),
) -> String {
    let healer = prepare_resurrection(shard, name, spell, effect);
    shard.assert_call("debug_cast_at", &[&healer, &spell.to_string(), "1"]);
    healer
}

fn prepare_resurrection(
    shard: &Standalone,
    name: &str,
    spell: u32,
    effect: (u8, i32, i32, u8),
) -> String {
    shard.assert_call(
        "debug_create_package_character",
        &[r#""ghost-test""#, &format!(r#""{name}""#), "1", "5"],
    );
    let healer = shard
        .query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))
        .remove(0)["guid"]
        .clone();
    shard.assert_call("debug_spawn_player_entity", &[&healer]);
    let target = entity(shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {}, instance_id = {}, x = {}, y = {}, z = {}, \
         orientation = 1.25 WHERE guid = {healer}",
        target["map_id"],
        target["instance_id"],
        number::<f32>(&target, "x") + 3.0,
        target["y"],
        target["z"]
    ));
    insert_spell(shard, spell, "Resurrection", &[effect]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 40.0 WHERE spell_id = {spell}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_TARGET_ALLY} WHERE spell_id = {spell}"
    ));
    healer
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn release_interrupts_an_unfinished_resurrection_but_keeps_a_completed_offer() {
    let shard = fixture("ghost-interrupt", 1);
    shard.assert_call("debug_set_health", &["1", "0"]);
    let effect = (E_RESURRECT, 50, 0, P_NONE);
    let caster = prepare_resurrection(&shard, "Caster", 5090002, effect);
    shard.assert_sql("UPDATE game_spell SET cast_time_ms = 60000 WHERE spell_id = 5090002");
    shard.assert_call("debug_begin_cast", &[&caster, "5090002", "1"]);
    let pending =
        || shard.query_rows("SELECT spell_id FROM game_pending_cast WHERE spell_id = 5090002");
    assert_eq!(pending().len(), 1);
    let healer = offer_resurrection(&shard, "Healer", 5090003, effect);
    shard.assert_call("debug_repop", &["1"]);
    assert!(pending().is_empty());
    assert_eq!(
        shard.query_rows("SELECT caster_guid FROM game_resurrect_request WHERE target_guid = 1")[0]
            ["caster_guid"],
        healer
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_first_resurrection_offer_survives_release_and_keeps_its_amounts() {
    let shard = fixture("ghost-offer", 4);
    shard.clear_schedule("game_melee_schedule");
    shard.assert_call("debug_set_health", &["1", "0"]);
    set_resurrection_vitals(&shard, 100, 80);
    let first = offer_resurrection(&shard, "Healer", 5090002, (E_RESURRECT, 50, 0, P_NONE));
    let cast_at = shard
        .query_rows(&format!(
            "SELECT x,y,z,orientation FROM game_world_entity WHERE guid = {first}"
        ))
        .remove(0);
    shard.assert_call("debug_teleport", &[&first, "0", "600", "100", "30", "2"]);
    shard.assert_call("debug_repop", &["1"]);
    assert_ghost(&shard, true);
    offer_resurrection(&shard, "Second", 5090003, (E_RESURRECT, 90, 0, P_NONE));
    let offer = shard
        .query_rows(
            "SELECT caster_guid, health, mana FROM game_resurrect_request WHERE target_guid = 1",
        )
        .remove(0);
    assert_eq!(offer["caster_guid"], first);
    assert_eq!(offer["health"], "50");
    assert_eq!(offer["mana"], "40");
    set_resurrection_vitals(&shard, 200, 30);
    shard.assert_call("debug_resurrect_response", &["1", "true"]);
    assert_alive(&shard);
    let revived = entity(&shard);
    for axis in ["x", "y", "z", "orientation"] {
        assert_eq!(revived[axis], cast_at[axis], "{axis}");
    }
    assert_eq!(revived["health"], "50");
    assert_eq!(revived["power"], "30");
    assert!(shard
        .query_rows("SELECT target_guid FROM game_resurrect_request WHERE target_guid = 1")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_offer_from_a_lost_dungeon_run_returns_the_ghost_to_the_entrance() {
    let shard = fixture("ghost-lost-run", 1);
    shard.insert_row(
        "game_map",
        &[
            ("id", &36),
            ("internal_name", &"Fixture"),
            ("name", &"Deadmines"),
            ("player_limit", &10),
            ("map_type", &1),
        ],
    );
    shard.insert_row("game_area_trigger", &[("id", &5098010), ("radius", &5)]);
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &5098010),
            ("target_map", &36),
            ("x", &10),
            ("y", &20),
            ("z", &30),
            ("o", &2.0),
            ("name", &"Entrance"),
        ],
    );
    shard.assert_call("debug_teleport", &["1", "36", "100", "200", "30", "0"]);
    shard.assert_call("debug_create_fixture_instance", &["1"]);
    let run = entity(&shard)["instance_id"].clone();
    shard.assert_call("debug_set_health", &["1", "0"]);
    offer_resurrection(&shard, "Healer", 5090002, (E_RESURRECT, 50, 0, P_NONE));
    shard.assert_call("debug_repop", &["1"]);
    assert_eq!(entity(&shard)["map_id"], "0");
    shard.assert_sql("DELETE FROM game_instance_binding WHERE character_guid = 1");
    shard.assert_call("debug_resurrect_response", &["1", "true"]);
    assert_alive(&shard);
    let revived = entity(&shard);
    assert_eq!(revived["map_id"], "36");
    assert_ne!(revived["instance_id"], run);
    assert_ne!(revived["instance_id"], "0");
    assert_eq!(
        ["x", "y", "z", "orientation"].map(|axis| number::<f32>(&revived, axis)),
        [10.0, 20.0, 30.0, 2.0]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepting_resurrection_restores_native_form() {
    let shard = fixture("ghost-accept-res", 4);
    release(&shard);
    set_resurrection_vitals(&shard, 30, 100);
    offer_resurrection(
        &shard,
        "Healer",
        5090002,
        (E_RESURRECT, 75, 23, P_FLAT_MANA),
    );
    shard.assert_call("debug_resurrect_response", &["1", "true"]);
    assert_alive(&shard);
    let revived = entity(&shard);
    assert_eq!(revived["health"], "30");
    assert_eq!(revived["power"], "23");
    assert!(shard
        .query_rows("SELECT guid FROM game_corpse WHERE owner_guid = 1 AND is_bones = false")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spirit_healer_returns_a_distant_ghost_to_the_graveyard_near_its_corpse() {
    use lyracore_shared::terrain::cell_index;

    let shard = fixture("ghost-healer-placement", 1);
    let area = 5098000;
    shard.insert_row("game_area", &[("id", &area), ("name", &"Fixture")]);
    let cells = [100.0, 500.0].map(|x| {
        support::flat_terrain_cell(
            cell_index(x).unwrap(),
            cell_index(200.0).unwrap(),
            30.0,
            area,
        )
    });
    support::put_terrain_cells(&shard, 0, &cells);
    // The closest graveyard horizontally is on a cliff above the corpse.
    for (id, x, z, o) in [
        (5098001, 100, 300, 2.0),
        (5098002, 110, 30, 1.5),
        (5098003, 510, 30, 0.0),
    ] {
        shard.insert_row(
            "game_graveyard",
            &[
                ("id", &id),
                ("x", &x),
                ("y", &200),
                ("z", &z),
                ("o", &o),
                ("name", &"Graveyard"),
            ],
        );
        shard.insert_row(
            "game_graveyard_zone",
            &[("row_id", &id), ("safe_loc_id", &id), ("zone_id", &area)],
        );
    }
    for (death, ghost, expected) in [
        ("100", "500", [110.0, 200.0, 30.0, 1.5]),
        ("500", "100", [510.0, 200.0, 30.0, 2.5]),
        ("100", "100", [100.0, 200.0, 30.0, 2.5]),
        ("900", "500", [500.0, 200.0, 30.0, 2.5]),
    ] {
        shard.assert_call("debug_teleport", &["1", "0", death, "200", "30", "0"]);
        release(&shard);
        let released = entity(&shard);
        let expected_x = match death {
            "100" => 110.0,
            "500" => 510.0,
            _ => 900.0,
        };
        assert_eq!(number::<f32>(&released, "x"), expected_x);
        shard.assert_call("debug_teleport", &["1", "0", ghost, "200", "30", "2.5"]);
        shard.assert_call("debug_spirit_healer_res", &["1"]);
        assert_alive(&shard);
        let row = entity(&shard);
        let pose = ["x", "y", "z", "orientation"].map(|axis| number::<f32>(&row, axis));
        assert_eq!(pose, expected, "death at {death}, ghost at {ghost}");
    }
}

const SPIRIT_HEALER_OPTION: u32 = 509_6740;
const SPIRIT_HEALER_ENTRY: u32 = SCENARIO_VENDOR_ENTRY;
const RESURRECTION_SICKNESS: u32 = 15007;
const BLADE: &str = "5090050";

fn creature_guids(shard: &Standalone) -> Vec<String> {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SPIRIT_HEALER_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].clone())
        .collect()
}

fn spirit_healer(shard: &Standalone, beside: &str, offset: f32) -> String {
    let before = creature_guids(shard);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            beside,
            &SPIRIT_HEALER_ENTRY.to_string(),
            &offset.to_string(),
        ],
    );
    let healer = creature_guids(shard)
        .into_iter()
        .find(|guid| !before.contains(guid))
        .expect("a new Spirit Healer");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {healer}",
        lyracore_shared::constants::npc_flags::SPIRITHEALER
    ));
    healer
}

fn select_spirit_healer(shard: &Standalone, healer: &str) -> bool {
    shard
        .call(
            "debug_gossip_select",
            &[
                "1",
                healer,
                "0",
                &SPIRIT_HEALER_OPTION.to_string(),
                "0",
                &lyracore_shared::constants::gossip_option::SPIRITHEALER.to_string(),
            ],
        )
        .status
        .success()
}

fn timestamp(value: &str) -> i64 {
    spacetimedb::Timestamp::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("invalid durable timestamp {value:?}: {error}"))
        .to_micros_since_unix_epoch()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_chooses_a_spirit_healer_in_reach_and_pays_its_penalties() {
    let shard = fixture("ghost-spirit-healer", 1);
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &SPIRIT_HEALER_OPTION),
            ("entry", &SPIRIT_HEALER_ENTRY),
            ("text", &"Return me to life."),
            (
                "action",
                &lyracore_shared::constants::gossip_option::SPIRITHEALER,
            ),
        ],
    );
    shard.assert_call("debug_set_level", &["1", "15"]);
    let beside_the_living = spirit_healer(&shard, "1", 2.0);
    assert!(
        !select_spirit_healer(&shard, &beside_the_living),
        "a living Character cannot choose the resurrection"
    );
    shard.assert_call("debug_grant_item", &["1", BLADE, "1"]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_durability = 100 WHERE entry = {BLADE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = 15, durability = 100 WHERE owner_guid = 1 AND entry = {BLADE}"
    ));
    release(&shard);
    let healer = spirit_healer(&shard, "1", 2.0);
    let distant = spirit_healer(&shard, "1", 30.0);

    assert!(
        !select_spirit_healer(&shard, &distant),
        "the healer is out of reach"
    );
    assert!(
        !select_spirit_healer(&shard, "1"),
        "a Character is not a Spirit Healer"
    );
    assert!(select_spirit_healer(&shard, &healer));
    assert_ghost(&shard, false);

    shard.assert_call("debug_spirit_healer_res", &["1"]);
    assert_alive(&shard);
    let blade = shard.query_rows(&format!(
        "SELECT durability FROM game_item_instance WHERE owner_guid = 1 AND entry = {BLADE}"
    ));
    assert_eq!(
        blade[0]["durability"], "65",
        "ten percent at death, then twenty-five percent at the Spirit Healer"
    );
    let sickness = shard.query_rows(&format!(
        "SELECT applied_at, expires_at FROM game_aura WHERE target_guid = 1 AND spell_id = {RESURRECTION_SICKNESS}"
    ));
    assert_eq!(
        timestamp(&sickness[0]["expires_at"]) - timestamp(&sickness[0]["applied_at"]),
        5 * 60_000_000,
        "level 15 is sick for five minutes"
    );
    assert!(
        !shard
            .call("debug_spirit_healer_res", &["1"])
            .status
            .success(),
        "a living Character cannot be resurrected again"
    );
}

/// Build 5875 asks once for each creature record, and once for its corpse as it becomes a ghost. Both
/// requests precede the movement tick that acknowledges the teleport, and it repeats neither.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_released_ghost_learns_its_corpse_and_its_spirit_healer_before_it_acknowledges_the_teleport() {
    const CMSG_CREATURE_QUERY: u32 = 0x60;
    const SMSG_CREATURE_QUERY_RESPONSE: u32 = 0x61;
    const MSG_MOVE_TELEPORT_ACK: u32 = 0xc7;
    const CMSG_REPOP_REQUEST: u32 = 0x15a;
    const MSG_CORPSE_QUERY: u32 = 0x216;
    const CMSG_SPIRIT_HEALER_ACTIVATE: u32 = 0x21c;
    // The client lets a ghost talk only to a creature whose record has this type flag.
    const VISIBLE_TO_GHOSTS: u32 = 2;
    const NORTHSHIRE_GRAVEYARD: u32 = 105;

    let shard = fixture("ghost-client-queries", 1);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET type_flags = {VISIBLE_TO_GHOSTS} WHERE entry = {SPIRIT_HEALER_ENTRY}"
    ));
    let (guid, mut wire) = enter_viewer(&shard, "Walker");
    let row = || {
        shard
            .query_rows(&format!(
                "SELECT * FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0)
    };
    let died_at = ["x", "y", "z"].map(|axis| number::<f32>(&row(), axis));
    link_graveyard(&shard, died_at, NORTHSHIRE_GRAVEYARD);
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    let mut reply = |request: u32, body: &[u8], response: u32| {
        wire.call("native_world_receive", json!([request, body]))
            .unwrap()
            .packets()
            .iter()
            .find(|packet| packet.opcode.map(u32::from) == Some(response))
            .map(|packet| packet.body.clone())
    };
    let teleport = reply(CMSG_REPOP_REQUEST, &[], MSG_MOVE_TELEPORT_ACK)
        .expect("a near teleport to the graveyard");
    let healer: u64 = spirit_healer(&shard, &guid.to_string(), 2.0)
        .parse()
        .unwrap();

    let mut query = SPIRIT_HEALER_ENTRY.to_le_bytes().to_vec();
    query.extend(healer.to_le_bytes());
    let record = reply(CMSG_CREATURE_QUERY, &query, SMSG_CREATURE_QUERY_RESPONSE)
        .expect("the Spirit Healer's record");
    assert_eq!(&record[..4], &SPIRIT_HEALER_ENTRY.to_le_bytes());
    // Four names and the subname precede the type flags.
    let mut parts = record[4..].splitn(6, |&byte| byte == 0);
    assert!(!parts.next().unwrap().is_empty(), "a name");
    assert_eq!(
        &parts.nth(4).unwrap()[..4],
        &VISIBLE_TO_GHOSTS.to_le_bytes()
    );

    let mut corpse = vec![1];
    corpse.extend(0u32.to_le_bytes());
    corpse.extend(died_at.into_iter().flat_map(f32::to_le_bytes));
    corpse.extend(0u32.to_le_bytes());
    assert_eq!(
        reply(MSG_CORPSE_QUERY, &[], MSG_CORPSE_QUERY),
        Some(corpse),
        "the corpse where the Character died"
    );
    assert_ne!(
        shard.query_rows("SELECT teleport FROM game_native_player")[0]["teleport"],
        "(none = ())"
    );

    let counter = 1 + teleport[0].count_ones() as usize;
    let mut ack = guid.to_le_bytes().to_vec();
    ack.extend(&teleport[counter..counter + 4]);
    ack.extend(0u32.to_le_bytes());
    reply(MSG_MOVE_TELEPORT_ACK, &ack, MSG_MOVE_TELEPORT_ACK);
    reply(
        CMSG_SPIRIT_HEALER_ACTIVATE,
        &healer.to_le_bytes(),
        CMSG_SPIRIT_HEALER_ACTIVATE,
    );
    assert_eq!(row()["dead"], "false");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn falling_below_the_void_threshold_halves_current_health_and_returns_to_the_graveyard() {
    let shard = fixture("movement-void", 1);
    shard.insert_row(
        "game_graveyard",
        &[
            ("id", &5_101_000),
            ("x", &150),
            ("y", &200),
            ("z", &30),
            ("name", &"Return"),
        ],
    );
    link_graveyard(&shard, [100.0, 200.0, 30.0], 5_101_000);
    shard.assert_call("debug_teleport", &["1", "0", "100", "200", "30", "0"]);
    shard.assert_sql("UPDATE game_world_entity SET health = 81, max_health = 100 WHERE guid = 1");
    let heartbeat = |z: &str, time: &str| {
        shard.assert_call(
            "gw_movement_update",
            &[&actor("1"), "238", "[]", "100", "200", z, "0", time],
        );
    };
    heartbeat("-500", "1");
    assert_eq!(entity(&shard)["health"], "81");
    heartbeat("-501", "2");
    let player = entity(&shard);
    assert_eq!(player["health"], "41");
    assert_eq!(player["dead"], "false");
    assert_eq!(support::position(&player), (150.0, 200.0, 30.0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn transforms_use_weighted_models_and_the_missing_template_placeholder() {
    let shard = fixture("transform-weight", 1);
    shard.assert_sql("UPDATE game_creature_template SET scale = 1.0 WHERE entry = 12861");
    // A zero-weight first display is still the template's default.
    for (id, display, weight) in [(89001, 1825, 0), (89002, 857, 1)] {
        shard.insert_row(
            "game_creature_display",
            &[
                ("id", &id),
                ("entry", &12861),
                ("display_id", &display),
                ("weight", &weight),
                ("scale", &1.0),
            ],
        );
    }
    insert_spell(
        &shard,
        5090001,
        "Weighted transform",
        &[(A_TRANSFORM, 0, 12861, P_ENTRY)],
    );
    shard.assert_call("debug_force_cast", &["1", "5090001"]);
    assert_eq!(entity(&shard)["display_id"], "857");
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(entity(&shard)["display_id"], "857");
    insert_spell(
        &shard,
        8324,
        "Perm. Illusion HE Hunter",
        &[(A_TRANSFORM, 0, 6029, P_ENTRY)],
    );
    shard.assert_call("debug_force_cast", &["1", "8324"]);
    assert_eq!(entity(&shard)["display_id"], "4");
}
