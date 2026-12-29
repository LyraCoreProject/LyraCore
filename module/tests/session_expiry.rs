mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use spacetimedb::Timestamp;
use support::{poll_until, Standalone};

#[test]
#[ignore = "requires SpacetimeDB 2.14.0 and the Wasm toolchain"]
fn logon_renews_expired_sessions_and_the_scheduler_reaps_only_expired_rows() {
    let mut standalone = Standalone::start_for_strangers("session-expiry");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    assert!(standalone
        .query_rows("SELECT * FROM game_session_reaper_schedule")
        .is_empty());
    let unarmed = standalone.call("debug_accelerate_session_reaper", &[]);
    assert!(!unarmed.status.success());
    assert!(String::from_utf8_lossy(&unarmed.stderr).contains("Session reaper is not armed"));

    for table in [
        "game_account",
        "game_session",
        "game_session_reaper_schedule",
    ] {
        let read = standalone.query_rows_anonymous(&format!("SELECT * FROM {table}"));
        assert!(read.is_err(), "anonymous read exposed {table}");
    }
    assert!(standalone
        .query_rows_anonymous("SELECT * FROM game_realm")
        .is_ok());

    let renewed = provision(&standalone, "SESSIONRENEW");
    let expired = provision(&standalone, "SESSIONEXPIRE");
    establish(&standalone, &renewed, 3);
    let first = session(&standalone, &renewed);
    assert_lifetime(&first);
    let schedule = standalone.query_rows("SELECT * FROM game_session_reaper_schedule");
    assert_eq!(schedule.len(), 1);
    assert!(schedule[0]["scheduled_at"].contains("+300.000000"));

    standalone.assert_call("debug_expire_session", &[&renewed]);
    let stale = session(&standalone, &renewed);
    assert_eq!(stale["expires_at"], stale["created_at"]);
    establish(&standalone, &renewed, 4);
    let fresh = session(&standalone, &renewed);
    assert_lifetime(&fresh);
    assert_ne!(fresh["session_key"], first["session_key"]);
    assert!(timestamp(&fresh["created_at"]) > timestamp(&first["created_at"]));
    assert_eq!(
        standalone.query_rows("SELECT * FROM game_session_reaper_schedule"),
        schedule,
        "another logon must preserve the existing reaper schedule"
    );

    establish(&standalone, &expired, 5);
    standalone.assert_call("debug_expire_session", &[&expired]);
    let before = session(&standalone, &expired);
    let output = standalone.call(
        "reap_sessions",
        &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":300000000}}}"#],
    );
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "an external caller ran the reaper"
    );
    assert!(message.contains("scheduler only"), "{message}");
    assert_eq!(session(&standalone, &expired), before);

    assert!(!standalone
        .call_anonymous("debug_accelerate_session_reaper", &[])
        .status
        .success());
    assert_eq!(
        standalone.query_rows("SELECT * FROM game_session_reaper_schedule"),
        schedule
    );
    standalone.assert_call("debug_accelerate_session_reaper", &[]);
    let accelerated = standalone.query_rows("SELECT * FROM game_session_reaper_schedule");
    assert_eq!(accelerated.len(), 1);
    assert_eq!(accelerated[0]["scheduled_id"], schedule[0]["scheduled_id"]);
    assert!(accelerated[0]["scheduled_at"].contains("+1.000000"));
    assert_reaped(&standalone, &expired);
    assert_eq!(session(&standalone, &renewed), fresh);
    assert_eq!(
        standalone.query_rows("SELECT * FROM game_session_reaper_schedule"),
        accelerated,
        "the recurring schedule remains armed after its first invocation"
    );
    establish(&standalone, &expired, 6);
    assert_lifetime(&session(&standalone, &expired));
    standalone.assert_call("debug_expire_session", &[&expired]);
    assert_reaped(&standalone, &expired);
    assert_eq!(session(&standalone, &renewed), fresh);
}

fn assert_reaped(standalone: &Standalone, account: &str) {
    assert!(
        poll_until(Duration::from_secs(15), || standalone
            .query_rows(&format!(
                "SELECT * FROM game_session WHERE account_id = {account}"
            ))
            .is_empty()),
        "the scheduled reaper did not run"
    );
}

fn provision(standalone: &Standalone, name: &str) -> String {
    let credential = serde_json::to_string(&vec![1u8; 32]).unwrap();
    standalone.assert_call(
        "provision_account",
        &[
            &serde_json::to_string(name).unwrap(),
            &credential,
            &credential,
        ],
    );
    let rows = standalone.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{name}'"
    ));
    assert_eq!(rows.len(), 1);
    rows[0]["id"].clone()
}

fn establish(standalone: &Standalone, account: &str, key: u8) {
    let key = serde_json::to_string(&vec![key; 40]).unwrap();
    standalone.assert_call(
        "establish_session",
        &[account, &key, r#"{"__identity__":"0x1"}"#],
    );
}

fn session(standalone: &Standalone, account: &str) -> BTreeMap<String, String> {
    let mut rows = standalone.query_rows(&format!(
        "SELECT * FROM game_session WHERE account_id = {account}"
    ));
    assert_eq!(rows.len(), 1);
    rows.pop().unwrap()
}

fn timestamp(value: &str) -> i64 {
    Timestamp::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("invalid durable timestamp {value:?}: {error}"))
        .to_micros_since_unix_epoch()
}

fn assert_lifetime(row: &BTreeMap<String, String>) {
    assert_eq!(
        timestamp(&row["expires_at"]) - timestamp(&row["created_at"]),
        3_600_000_000,
        "a logon starts one fresh hour"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sigkill_during_play_restores_saves_timers_and_login() {
    let mut shard = Standalone::start_persistent("kill-during-play");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let account = support::provision_conformance_account(&shard, shard.shard_name());
    let guid = support::create_warrior(&shard, &account, "Survivor", "1");
    let login = |shard: &Standalone| {
        let mut wire = support::authenticate_conformance_account(shard, &account);
        // CMSG_PLAYER_LOGIN must produce SMSG_LOGIN_VERIFY_WORLD.
        let response = wire
            .call(
                "native_world_receive",
                serde_json::json!([0x3du32, guid.to_le_bytes()]),
            )
            .unwrap();
        assert!(response.packets().iter().any(|p| p.opcode == Some(0x236)));
        wire
    };
    let wire = login(&shard);
    let offline = provision(&shard, "REAPAFTERKILL");
    establish(&shard, &offline, 7);
    shard.assert_call("debug_accelerate_session_reaper", &[]);
    shard.assert_call("debug_rearm_creature_tick", &["600000"]);
    let schedules = "SELECT * FROM game_session_reaper_schedule";
    let before = shard.query_rows(schedules);
    assert_eq!(before.len(), 1);
    let rows = |shard: &Standalone, query: &str| {
        let mut rows = shard.query_rows(query);
        rows.sort();
        rows
    };
    let items = format!("SELECT * FROM game_item_instance WHERE owner_guid = {guid}");
    let inventory = rows(&shard, &items);
    assert!(!inventory.is_empty());
    let accounts = rows(&shard, "SELECT * FROM game_account");
    let saved_session = session(&shard, &account);
    let ticks = "SELECT tick FROM game_creature_tick_cursor";
    shard.assert_call(
        "debug_set_money_and_creature_tick",
        &[&guid.to_string(), "3842", "927"],
    );
    assert_eq!(shard.query_rows(ticks)[0]["tick"], "927");

    shard.restart_persistent();
    drop(wire);
    if !shard.uses_native_rules() {
        // Upstream standalone does not run Shard Start on recovery.
        shard.start_shard_again();
    }

    assert_eq!(rows(&shard, "SELECT * FROM game_account"), accounts);
    assert_eq!(rows(&shard, &items), inventory);
    assert_eq!(session(&shard, &account), saved_session);
    assert_eq!(shard.query_rows(schedules), before);
    assert_eq!(shard.query_rows(ticks)[0]["tick"], "0");
    assert!(shard
        .query_rows("SELECT * FROM game_native_player")
        .is_empty());
    let saved = shard.query_rows(&format!(
        "SELECT money, online FROM game_character WHERE guid = {guid}"
    ));
    assert_eq!(saved[0]["online"], "false");
    assert_eq!(saved[0]["money"], "3842");
    shard.assert_call("debug_expire_session", &[&offline]);
    assert_reaped(&shard, &offline);
    assert_eq!(shard.query_rows(schedules), before);
    let _wire = login(&shard);
    let live = shard.query_rows(&format!(
        "SELECT money FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["money"], "3842");
}
