mod support;

use std::time::{Duration, Instant};

use support::{poll_until, wolves_beside, Standalone};

/// Every timer that the doze changes, with its full pace.
const TIMERS: [(&str, &str); 3] = [
    ("game_creature_move_schedule", "+0.125000"),
    ("game_melee_schedule", "+0.100000"),
    ("game_aura_schedule", "+1.000000"),
];
const DOZING: &str = "+4.000000";
const ONE_PASS: Duration = Duration::from_secs(10);

/// A Realm on the real clock whose only Character stands beside a dead wolf.
fn realm(mut shard: Standalone) -> (Standalone, String) {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let wolf = wolves_beside(&shard, "1", &[5.0]).remove(0);
    shard.assert_call("debug_kill_creature", &["1", &wolf]);
    (shard, wolf)
}

fn paces(shard: &Standalone) -> [Vec<String>; 3] {
    TIMERS.map(|(table, _)| {
        let rows = shard.query_rows(&format!("SELECT scheduled_at FROM {table}"));
        rows.iter().map(|row| row["scheduled_at"].clone()).collect()
    })
}

/// The creature pass is slow, and the melee and Aura passes have no timer.
fn dozes(shard: &Standalone) -> bool {
    let [creatures, melee, auras] = paces(shard);
    assert_eq!(creatures.len(), 1);
    creatures[0].contains(DOZING) && melee.is_empty() && auras.is_empty()
}

fn at_full_pace(shard: &Standalone) -> bool {
    let paces = paces(shard);
    let mut pairs = paces.iter().zip(TIMERS);
    pairs.all(|(timers, (_, full))| timers.len() == 1 && timers[0].contains(full))
}

fn leave(shard: &Standalone) {
    shard.assert_sql("DELETE FROM game_world_entity WHERE guid = 1");
}

/// The slow creature pass removes the wolf's corpse and brings the objects back.
fn assert_due_work_happens(shard: &Standalone, wolf: &str) {
    shard.assert_call("debug_force_despawn", &[wolf]);
    shard.assert_sql("UPDATE game_gameobject SET despawned = true, respawn_at_micros = 1");
    let corpse = format!("SELECT guid FROM game_world_entity WHERE guid = {wolf}");
    let gone = "SELECT guid FROM game_gameobject WHERE respawn_at_micros = 1";
    assert!(poll_until(ONE_PASS, || shard
        .query_rows(&corpse)
        .is_empty()));
    assert!(poll_until(ONE_PASS, || shard.query_rows(gone).is_empty()));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_dozes_a_minute_after_its_last_character() {
    let (shard, wolf) = realm(Standalone::start("doze-minute"));
    std::thread::sleep(Duration::from_secs(1));
    assert!(at_full_pace(&shard));
    leave(&shard);
    let left = Instant::now();

    assert!(poll_until(Duration::from_secs(90), || dozes(&shard)));
    assert!(left.elapsed() > Duration::from_secs(55));
    assert_due_work_happens(&shard, &wolf);
    assert!(dozes(&shard));

    shard.assert_call("debug_spawn_player_entity", &["1"]);
    assert!(at_full_pace(&shard), "the entry itself wakes the Shard");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_world_entry_leaves_every_timer_of_a_dozing_shard_running() {
    let (shard, wolf) = realm(Standalone::start("doze-failed-entry"));
    leave(&shard);
    shard.assert_call("debug_doze", &[]);
    assert!(dozes(&shard));

    let refused = shard.call("debug_fail_player_entity", &["1"]);
    assert!(!refused.status.success());
    assert!(dozes(&shard));
    assert_due_work_happens(&shard, &wolf);

    shard.assert_call("debug_spawn_player_entity", &["1"]);
    assert!(at_full_pace(&shard));
    shard.assert_call("debug_doze", &[]);
    assert!(
        poll_until(ONE_PASS, || at_full_pace(&shard)),
        "a pass that finds a Character ends the doze"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dozing_shard_survives_a_restart_and_a_repair_wakes_it() {
    let (mut shard, _) = realm(Standalone::start_persistent("doze-restart"));
    leave(&shard);
    shard.assert_call("debug_doze", &[]);
    shard.restart_persistent();
    shard.start_shard_again();
    assert!(dozes(&shard));

    shard.assert_sql("UPDATE game_gameobject SET despawned = true, respawn_at_micros = 1");
    let gone = "SELECT guid FROM game_gameobject WHERE respawn_at_micros = 1";
    assert!(poll_until(ONE_PASS, || shard.query_rows(gone).is_empty()));

    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(at_full_pace(&shard));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_letter_an_auction_and_a_respawn_come_due_in_a_dozing_shard() {
    let (shard, _) = realm(Standalone::start("doze-due-work"));
    let wolf = wolves_beside(&shard, "1", &[9.0]).remove(0);
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = 8 WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_kill_creature", &["1", &wolf]);
    leave(&shard);
    shard.assert_call("debug_doze", &[]);
    let respawned = || {
        let alive =
            format!("SELECT guid FROM game_world_entity WHERE guid = {wolf} AND dead = false");
        !shard.query_rows(&alive).is_empty()
    };
    assert!(!respawned());

    // It deletes the auction notices after a second, and the letters take two.
    shard.clear_schedule("game_event_reaper_schedule");
    shard.assert_call("debug_stage_mail_expiry_fixture", &[]);
    shard.assert_call("debug_stage_auction_expiry_fixture", &[]);
    // Old letters go back in a half-hourly sweep. A delayed letter has its own timer.
    shard.assert_call("debug_run_mail_sweep", &[]);
    shard.assert_call("debug_run_mail_sweep", &[]);
    shard.wait_until_call_succeeds("debug_verify_mail_expiry_fixture", &[]);
    shard.wait_until_call_succeeds("debug_verify_auction_expiry_fixture", &[]);
    assert!(poll_until(2 * ONE_PASS, respawned));
    assert!(dozes(&shard));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dozing_shard_wakes_to_bring_up_a_full_batch_of_creatures() {
    const COPIES: u64 = 300;
    let (shard, _) = realm(Standalone::start("doze-respawns"));
    let wolves = wolves_beside(&shard, "1", &[9.0, 12.0]);
    let (master, wolf) = (&wolves[0], &wolves[1]);
    // The copies of `wolf` cannot come up while its linked master waits for its own respawn.
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = 3600 WHERE guid = {master}"
    ));
    shard.assert_call("debug_kill_creature", &["1", master]);
    let wolf_guid: u64 = wolf.parse().unwrap();
    shard.insert_row(
        "game_creature_spawn_link",
        &[
            ("source_guid", &wolf_guid),
            ("master_guid", &master.parse::<u64>().unwrap()),
            ("requires_ready", &true),
        ],
    );
    leave(&shard);
    shard.assert_call("debug_doze", &[]);
    shard.assert_call("debug_queue_respawns", &[wolf, &COPIES.to_string()]);
    let first = wolf_guid + 1;
    let copies = format!(
        "SELECT guid FROM game_world_entity WHERE guid >= {first} AND guid < {}",
        first + COPIES
    );
    let copies_up = || shard.query_rows(&copies).len() as u64;

    std::thread::sleep(ONE_PASS);
    assert_eq!(copies_up(), 0);
    assert!(dozes(&shard), "blocked spawns do not keep the Shard awake");

    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spawn_link WHERE source_guid = {wolf}"
    ));
    assert!(poll_until(ONE_PASS, || at_full_pace(&shard)));
    assert!(poll_until(ONE_PASS, || copies_up() == COPIES));
}
