mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_shared::guid;
use spacetimedb::Timestamp;
use support::{
    event_rows, fence_subscription, poll_until, subscribe_with_fence, wait_for_event_rows, Row,
    Standalone, TableSubscription, POLL_TIMEOUT,
};

const WOLF: u64 = guid::creature(TEST_WOLF_ENTRY, 1);
const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
const FROST_ARMOR: &str = "168";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fireball_can_be_cast_again_when_its_cast_bar_finishes() {
    let shard = fixture("fireball-global-cooldown", 2000, 1500, 0);
    let casts = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND spell_id = 133"],
    );
    cast_fireball(&shard);
    let completed_at = timestamp(&completion(&shard, &casts), "created_at");
    let ready_at = timestamp(&global_cooldown(&shard), "ready_at");
    assert!(
        ready_at <= completed_at,
        "Fireball started another global cooldown at launch: ready {ready_at}, launched {completed_at}"
    );
    cast_fireball(&shard);
    assert_eq!(
        shard
            .query_rows("SELECT * FROM game_pending_cast WHERE caster_guid = 1")
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_short_cast_finishes_during_its_original_global_cooldown() {
    let shard = fixture("short-cast-global-cooldown", 500, 5000, 7000);
    let casts = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND spell_id = 133"],
    );
    cast_fireball(&shard);
    let started_at = timestamp(
        wait_for_event_rows(&casts, "game_spell_cast_event_live")
            .iter()
            .find(|row| row["cast_time_ms"] == "500")
            .expect("the timed cast starts"),
        "created_at",
    );
    let original_cooldown = global_cooldown(&shard);
    assert_eq!(
        timestamp(&original_cooldown, "ready_at"),
        started_at + 4_900_000
    );
    let completed_at = timestamp(&completion(&shard, &casts), "created_at");
    assert!(completed_at < timestamp(&original_cooldown, "ready_at"));
    assert_eq!(global_cooldown(&shard), original_cooldown);
    let spell_cooldown = shard.query_rows("SELECT * FROM game_spell_cd WHERE caster_guid = 1");
    assert_eq!(
        timestamp(&spell_cooldown[0], "ready_at"),
        completed_at + 7_000_000
    );
    // vmangos Spell::CheckCast checks the spell cooldown before the global cooldown.
    assert_cast_refused(&shard, "spell not ready (cooldown)");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_cast_still_starts_a_global_cooldown() {
    let shard = fixture("instant-cast-global-cooldown", 0, 5000, 0);
    let casts = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND spell_id = 133"],
    );
    cast_fireball(&shard);
    let launched_at = timestamp(
        &wait_for_event_rows(&casts, "game_spell_cast_event_live")[0],
        "created_at",
    );
    assert_eq!(
        timestamp(&global_cooldown(&shard), "ready_at"),
        launched_at + 4_900_000
    );
    assert_global_cooldown_refusal(&shard);
    shard.assert_call("gw_cancel_cast", &[ACTOR]);
    assert_global_cooldown_refusal(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_a_timed_cast_releases_its_global_cooldown() {
    let shard = fixture("cancelled-cast-global-cooldown", 60000, 60000, 0);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    cast_fireball(&shard);
    assert_global_cooldown_refusal(&shard);
    shard.assert_call("gw_cancel_cast", &[ACTOR]);
    assert!(shard
        .query_rows("SELECT * FROM game_pending_cast")
        .is_empty());
    assert!(shard
        .query_rows("SELECT * FROM game_global_cooldown")
        .is_empty());
    // Let the second Fireball outlive its GCD. Park its scheduled row
    // while installing a newer instant cooldown in the same category.
    stage_frost_armor(&shard, 60000, 133);
    shard.assert_sql("UPDATE game_spell SET gcd_ms = 500 WHERE spell_id = 133");
    cast_fireball(&shard);
    let pending =
        shard.query_rows("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = 1");
    let first = global_cooldown(&shard);
    assert_ne!(first["pending_cast_id"], "0");
    assert_eq!(first["pending_cast_id"], pending[0]["scheduled_id"]);
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    shard.assert_call("debug_reassign_pending_casts", &["1", &WOLF.to_string()]);
    cast_frost_armor(&shard);
    shard.assert_call("debug_reassign_pending_casts", &[&WOLF.to_string(), "1"]);
    let newer = global_cooldown(&shard);
    assert_eq!(newer["id"], first["id"]);
    assert_eq!(newer["pending_cast_id"], "0");
    assert!(timestamp(&newer, "ready_at") > timestamp(&first, "ready_at"));
    assert_eq!(
        shard.query_rows("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = 1"),
        pending
    );
    shard.assert_call("gw_cancel_cast", &[ACTOR]);
    assert!(shard
        .query_rows("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = 1")
        .is_empty());
    assert_eq!(global_cooldown(&shard), newer);
    assert_global_cooldown_refusal(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_of_another_category_is_cast_during_a_global_cooldown() {
    let shard = fixture("other-category-global-cooldown", 0, 60000, 0);
    stage_frost_armor(&shard, 0, 0);
    cast_fireball(&shard);
    cast_frost_armor(&shard);
    assert_global_cooldown_refusal(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_a_timed_cast_keeps_the_global_cooldown_of_another_category() {
    let shard = fixture("cancel-keeps-other-category", 60000, 60000, 0);
    stage_frost_armor(&shard, 60000, 0);
    cast_frost_armor(&shard);
    cast_fireball(&shard);
    shard.assert_call("gw_cancel_cast", &[ACTOR]);
    let cooldowns = shard.query_rows("SELECT * FROM game_global_cooldown WHERE caster_guid = 1");
    assert_eq!(cooldowns.len(), 1, "{cooldowns:?}");
    assert_eq!(cooldowns[0]["category"], "0");
    cast_fireball(&shard);
    let result = shard.call("gw_cast_spell", &[ACTOR, FROST_ARMOR, "1"]);
    assert!(String::from_utf8_lossy(&result.stderr).contains("global cooldown"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_cast_does_not_start_a_global_cooldown() {
    let shard = fixture("refused-cast-global-cooldown", 2000, 1500, 0);
    shard.assert_sql("UPDATE game_spell SET cost = 1000 WHERE spell_id = 133");
    shard.assert_call("debug_set_power", &["1", "0"]);
    let result = shard.call("gw_cast_spell", &[ACTOR, "133", &WOLF.to_string()]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("not enough power: have 0, need 1000"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(shard
        .query_rows("SELECT * FROM game_global_cooldown")
        .is_empty());
    assert!(shard
        .query_rows("SELECT * FROM game_pending_cast")
        .is_empty());
    shard.assert_call("debug_set_power", &["1", "1000"]);
    cast_fireball(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_longer_shared_timer_blocks_another_spell_after_launch() {
    let shard = fixture("shared-spell-recovery", 0, 0, 60000);
    stage_frost_armor(&shard, 0, 0);
    shard.assert_sql("UPDATE game_spell SET category = 30, category_cooldown_ms = 60000, recovery_ms = 12000 WHERE spell_id = 133");
    shard.assert_sql("UPDATE game_spell SET category = 30 WHERE spell_id = 168");
    cast_fireball(&shard);
    let rows = shard.query_rows("SELECT * FROM game_spell_cd WHERE caster_guid = 1");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["category"], "30");
    assert_eq!(
        rows[0]["category_ready_micros"].parse::<i64>().unwrap(),
        timestamp(&rows[0], "ready_at") + 48_000_000
    );
    let result = shard.call("gw_cast_spell", &[ACTOR, FROST_ARMOR, "1"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("spell not ready (cooldown)"));
    shard.assert_sql("UPDATE game_spell SET category = 31 WHERE spell_id = 168");
    cast_frost_armor(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wand_recovery_starts_the_global_category_without_start_recovery() {
    let shard = fixture("wand-global-recovery", 0, 0, 60000);
    shard.assert_sql("UPDATE game_spell SET category = 351, gcd_category = 0 WHERE spell_id = 133");
    cast_fireball(&shard);
    let global = global_cooldown(&shard);
    let rows = shard.query_rows("SELECT * FROM game_spell_cd WHERE caster_guid = 1");
    assert_eq!(global["category"], "133");
    assert_eq!(global["ready_at"], rows[0]["ready_at"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn event_recovery_waits_for_the_last_self_aura() {
    let shard = fixture("self-aura-recovery", 0, 0, 0);
    stage_frost_armor(&shard, 0, 0);
    // Frost Armor supplies two self effects. Give it Feign Death's cooldown rule.
    shard.assert_sql(
        "UPDATE game_spell SET attributes = 33554432, cooldown_ms = 30000 WHERE spell_id = 168",
    );
    let casts = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND spell_id = 168"],
    );
    cast_frost_armor(&shard);
    let launch = wait_for_event_rows(&casts, "game_spell_cast_event_live");
    assert_eq!(launch[0]["cooldown_ms"], "0");
    let result = shard.call("gw_cast_spell", &[ACTOR, FROST_ARMOR, "1"]);
    assert!(!result.status.success());
    shard.assert_call("gw_cancel_aura", &[ACTOR, FROST_ARMOR]);
    let timers = shard
        .query_rows("SELECT ready_at FROM game_spell_cd WHERE caster_guid = 1 AND spell_id = 168");
    assert_eq!(timers.len(), 1);
    assert!(timestamp(&timers[0], "ready_at") >= timestamp(&launch[0], "created_at") + 30_000_000);
    let result = shard.call("gw_cast_spell", &[ACTOR, FROST_ARMOR, "1"]);
    assert!(!result.status.success());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logout_discards_global_and_held_recovery_but_a_loaded_aura_starts_its_timer_on_removal() {
    let shard = fixture("event-recovery-logout", 0, 0, 0);
    shard.assert_call("install_guid_range", &["0"]);
    stage_frost_armor(&shard, 1500, 133);
    shard.assert_sql(
        "UPDATE game_spell SET attributes = 33554432, cooldown_ms = 30000 WHERE spell_id = 168",
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    cast_frost_armor(&shard);
    let timers = || {
        shard.query_rows("SELECT id FROM game_spell_cd WHERE caster_guid = 1 AND spell_id = 168")
    };
    let globals = || shard.query_rows("SELECT id FROM game_global_cooldown WHERE caster_guid = 1");
    assert_eq!(timers().len(), 1);
    assert_eq!(globals().len(), 1);
    shard.assert_call("debug_logout_character", &["1"]);
    assert!(timers().is_empty());
    assert!(globals().is_empty());
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    shard.assert_call("gw_player_login", &["1", ACTOR]);
    assert!(!shard
        .query_rows("SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = 168")
        .is_empty());
    assert!(timers().is_empty());
    shard.assert_call("gw_cancel_aura", &[ACTOR, FROST_ARMOR]);
    let active = shard
        .query_rows("SELECT ready_at FROM game_spell_cd WHERE caster_guid = 1 AND spell_id = 168");
    assert_eq!(timestamp(&active[0], "ready_at"), 1_800_000_030_000_000);
}

fn fixture(name: &str, cast_ms: u32, gcd_ms: u32, cooldown_ms: u32) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("UPDATE game_character SET class = 8 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_learn_spell", &["1", "133"]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = {cast_ms}, gcd_ms = {gcd_ms}, gcd_category = 133, \
         cooldown_ms = {cooldown_ms} WHERE spell_id = 133"
    ));
    shard
}

fn cast_fireball(shard: &Standalone) {
    shard.assert_call("gw_cast_spell", &[ACTOR, "133", &WOLF.to_string()]);
}

fn stage_frost_armor(shard: &Standalone, gcd_ms: u32, gcd_category: u32) {
    shard.assert_call("debug_learn_spell", &["1", FROST_ARMOR]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET gcd_ms = {gcd_ms}, gcd_category = {gcd_category} \
         WHERE spell_id = {FROST_ARMOR}"
    ));
}

fn cast_frost_armor(shard: &Standalone) {
    shard.assert_call("gw_cast_spell", &[ACTOR, FROST_ARMOR, "1"]);
}

fn completion(shard: &Standalone, casts: &TableSubscription) -> Row {
    assert!(
        poll_until(POLL_TIMEOUT, || {
            event_rows(casts, "game_spell_cast_event_live")
                .iter()
                .any(|row| row["is_completion"] == "true")
        }),
        "the timed cast did not launch"
    );
    fence_subscription(shard, casts);
    let mut rows: Vec<_> = event_rows(casts, "game_spell_cast_event_live")
        .into_iter()
        .filter(|row| row["is_completion"] == "true")
        .collect();
    assert_eq!(rows.len(), 1);
    rows.remove(0)
}

fn global_cooldown(shard: &Standalone) -> Row {
    let mut rows = shard.query_rows("SELECT * FROM game_global_cooldown WHERE caster_guid = 1");
    assert_eq!(rows.len(), 1, "an accepted cast starts the global cooldown");
    rows.remove(0)
}

fn timestamp(row: &Row, column: &str) -> i64 {
    Timestamp::parse_from_rfc3339(&row[column])
        .unwrap()
        .to_micros_since_unix_epoch()
}

fn assert_global_cooldown_refusal(shard: &Standalone) {
    assert_cast_refused(shard, "global cooldown");
}

fn assert_cast_refused(shard: &Standalone, reason: &str) {
    let result = shard.call("gw_cast_spell", &[ACTOR, "133", &WOLF.to_string()]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && stderr.contains(reason),
        "{stderr}"
    );
}
