//! A Shard Start ends the stay of each Character that was in the world, as of its last save
//! (`docs/adr/0013-volatile-tables.md` §6).
use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY};
use lyracore_shared::constants::player_flags;
use lyracore_shared::spell::taxonomy::{E_SELF_RESURRECT, T_SELF};
use lyracore_test_support::Standalone;

use super::quest_reward_spell::{buff, spell};
use super::{enter, fixture};

/// 2027-01-15T08:00:00Z. The times below are milliseconds after it.
const CLOCK: i64 = 1_800_000_000;
const HOUR: i64 = 3_600_000;
const SAVED: i64 = 10_800;
const STARTED: i64 = HOUR + 13_100;
const TIMED_QUEST: u32 = 5_091_320;
const TIMED_BUFF: u32 = 5_091_321;
const SELF_RESURRECTION: u32 = 3026;

/// Moves the clock without firing a timer, as while the Shard is down.
fn set_clock(shard: &Standalone, millis: i64) {
    shard.assert_sql(&format!(
        "UPDATE game_conformance_clock SET now_micros = {} WHERE id = 0",
        micros(millis)
    ));
}

fn micros(millis: i64) -> i64 {
    CLOCK * 1_000_000 + millis * 1_000
}

fn restart(shard: &Standalone) {
    shard.assert_sql("DELETE FROM game_creature_tick_cursor");
    shard.assert_call("debug_start_shard", &[]);
}

/// A Character and the content that gives it an Item, a quest and a buff of a minute each.
fn stage(name: &str) -> (Standalone, u64) {
    let (shard, guid, _) = fixture(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_start_virtual_clock", &[&micros(0).to_string()]);
    for entry in [FIXTURE_BLADE, FIXTURE_JERKY] {
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET duration_secs = 60 WHERE entry = {entry}"
        ));
    }
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &TIMED_QUEST),
            ("quest_level", &2),
            ("title", &"Timed quest"),
            ("zone_or_sort", &12),
            ("limit_time", &60),
        ],
    );
    buff(&shard, TIMED_BUFF, T_SELF);
    (shard, guid)
}

fn call(shard: &Standalone, reducer: &str, guid: u64, args: &[u32]) {
    let args: Vec<_> = std::iter::once(guid.to_string())
        .chain(args.iter().map(u32::to_string))
        .collect();
    shard.assert_call(
        reducer,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

/// The two Items' remaining milliseconds, and whether their countdown is stopped.
fn item_time(shard: &Standalone, guid: u64) -> [(i64, bool); 2] {
    [FIXTURE_JERKY, FIXTURE_BLADE].map(|entry| {
        let item = shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {entry}"
        ))[0]["guid"]
            .clone();
        let row = shard
            .query_rows(&format!(
                "SELECT remaining_micros, paused FROM game_item_lifetime WHERE item_guid = {item}"
            ))
            .remove(0);
        (
            row["remaining_micros"].parse::<i64>().unwrap() / 1_000,
            row["paused"] == "true",
        )
    })
}

fn quest_deadline(shard: &Standalone, guid: u64) -> i64 {
    shard.query_rows(&format!(
        "SELECT deadline_micros FROM game_character_quest \
         WHERE character_guid = {guid} AND quest_entry = {TIMED_QUEST}"
    ))[0]["deadline_micros"]
        .parse()
        .unwrap()
}

fn character(shard: &Standalone, guid: u64) -> std::collections::BTreeMap<String, String> {
    shard
        .query_rows(&format!("SELECT * FROM game_character WHERE guid = {guid}"))
        .remove(0)
}

/// Gives an Item, the quest and the buff, saves, gives the other Item, and leaves the Shard down
/// for an hour. No two of these fall on the same fraction of a second.
fn play_until_the_shard_goes_down(shard: &Standalone, guid: u64) {
    call(shard, "debug_grant_item", guid, &[FIXTURE_JERKY, 1]);
    call(shard, "debug_grant_quest", guid, &[TIMED_QUEST]);
    call(shard, "debug_force_cast", guid, &[TIMED_BUFF]);
    set_clock(shard, SAVED);
    call(shard, "debug_set_money", guid, &[777]);
    set_clock(shard, 12_500);
    call(shard, "debug_grant_item", guid, &[FIXTURE_BLADE, 1]);
    set_clock(shard, STARTED);
}

fn assert_left_at_the_save(shard: &Standalone, guid: u64) {
    let left = character(shard, guid);
    let saved = micros(SAVED).to_string();
    assert_eq!(
        (&left["online"][..], &left["money"][..]),
        ("false", "777"),
        "{left:?}"
    );
    assert_eq!(
        [&left["last_logout_micros"], &left["saved_at_micros"]],
        [&saved, &saved]
    );
    assert_eq!(
        item_time(shard, guid),
        [(49_200, true), (60_000, true)],
        "an Item from after the save keeps the time that it started with"
    );
    // Whole seconds count, as at a logout: 49 are left, and 3603 passed.
    assert_eq!(
        quest_deadline(shard, guid),
        micros(SAVED + 3_603_000 + 49_000)
    );
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {guid}"
        ))
        .is_empty());
}

fn assert_resumed(shard: &Standalone, guid: u64) {
    assert_eq!(item_time(shard, guid), [(49_200, false), (60_000, false)]);
    let aura = shard.query_rows(&format!(
        "SELECT expires_at FROM game_aura WHERE target_guid = {guid} AND spell_id = {TIMED_BUFF}"
    ));
    // The buff had 49.2 seconds left, and the clock shows 09:00:13.1.
    assert!(
        aura[0]["expires_at"].starts_with("2027-01-15T09:01:02.3"),
        "{aura:?}"
    );
    assert_eq!(quest_deadline(shard, guid), micros(STARTED + 49_000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_hour_of_downtime_costs_a_character_in_the_world_no_time() {
    let (shard, guid) = stage("restart-departure");
    shard.assert_call("set_limit_play_time", &["true"]);
    let connection = enter(&shard, guid);
    play_until_the_shard_goes_down(&shard, guid);
    assert_eq!(character(&shard, guid)["online"], "true");

    restart(&shard);

    assert_left_at_the_save(&shard, guid);
    let played = shard.query_rows("SELECT played_secs, online FROM game_account_play_time");
    assert_eq!(
        (&played[0]["played_secs"][..], &played[0]["online"][..]),
        ("10", "false"),
        "play counts up to the save, and downtime does not: {played:?}"
    );
    assert!(
        shard
            .query_rows("SELECT connection_id FROM game_native_world_connection")
            .is_empty(),
        "the World Session ended"
    );
    let left = character(&shard, guid);
    restart(&shard);
    assert_eq!(
        character(&shard, guid),
        left,
        "a second start finds nobody in the world"
    );
    assert_left_at_the_save(&shard, guid);

    drop(connection);
    let _connection = enter(&shard, guid);
    assert_resumed(&shard, guid);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sessionless_character_leaves_at_a_restart_and_resumes_with_its_body() {
    let (shard, _) = stage("restart-sessionless");
    shard.assert_call(
        "debug_create_package_character",
        &["\"restart_test\"", "\"Walker\"", "1", "1"],
    );
    let guid: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Walker'")[0]
        ["guid"]
        .parse()
        .unwrap();
    call(&shard, "debug_restore_sessionless_body", guid, &[]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET resting = true WHERE guid = {guid}"
    ));
    play_until_the_shard_goes_down(&shard, guid);

    restart(&shard);
    assert_left_at_the_save(&shard, guid);

    call(&shard, "debug_restore_sessionless_body", guid, &[]);
    assert_resumed(&shard, guid);
    let back = character(&shard, guid);
    assert_eq!(back["last_logout_micros"], "0", "it is in the world again");
    assert_eq!(
        (&back["resting"][..], &back["rested_since_micros"]),
        ("true", &micros(STARTED).to_string()),
        "it rests on from here"
    );

    // A crash before the next save does not give the hour back a second time.
    restart(&shard);
    call(&shard, "debug_restore_sessionless_body", guid, &[]);
    assert_resumed(&shard, guid);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_was_dead_at_a_restart_enters_dead_and_can_still_resurrect_itself() {
    let (shard, guid) = stage("restart-dead");
    let connection = enter(&shard, guid);
    call(&shard, "debug_set_health", guid, &[0]);
    spell(&shard, SELF_RESURRECTION, &[(E_SELF_RESURRECT, T_SELF, 0)]);
    shard.insert_row(
        "game_self_resurrect_option",
        &[("character_guid", &guid), ("spell_id", &SELF_RESURRECTION)],
    );
    // The saved Character decides who was in the world, with or without the rows of its session.
    for table in ["game_native_player", "game_native_world_connection"] {
        shard.assert_sql(&format!("DELETE FROM {table}"));
    }
    set_clock(&shard, HOUR);

    restart(&shard);
    drop(connection);
    let _connection = enter(&shard, guid);

    let unit = shard
        .query_rows(&format!(
            "SELECT dead, player_flags FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    let flags: u32 = unit["player_flags"].parse().unwrap();
    assert_eq!(
        (&unit["dead"][..], flags & player_flags::GHOST),
        ("true", 0),
        "the restart released nobody's spirit"
    );
    let release = shard.query_rows(&format!(
        "SELECT release_at FROM game_character_death WHERE character_guid = {guid}"
    ));
    assert!(
        release[0]["release_at"].contains("2027-01-15T09:06:00"),
        "six minutes to use it in: {release:?}"
    );
    call(&shard, "debug_self_resurrect", guid, &[]);
    let unit = shard.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(unit[0]["dead"], "false");
}
