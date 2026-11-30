mod support;

use std::io::Cursor;
use std::time::Duration;

use serde_json::json;
use support::{database_identity, module_bytes, poll_until, ReducerConnection, Standalone};
use wow_world_messages::vanilla::{ClientMessage, CMSG_AUTH_SESSION};

// SHA-1 for CONFORMANCE, client seed 0, server seed 42 and key [0x5a; 40].
const PROOF: [u8; 20] = [
    0, 219, 190, 39, 108, 63, 12, 6, 223, 186, 9, 97, 43, 173, 114, 133, 133, 42, 164, 178,
];
const KEY: u8 = 0x5a;
const SERVER_SEED: u32 = 42;
const CMSG_AUTH_SESSION_OPCODE: u32 = 0x1ed;
const CMSG_PING_OPCODE: u32 = 0x1dc;
const BOUND_IDENTITY: &str = r#"{"__identity__":"0x1234"}"#;

fn ping(wire: &mut ReducerConnection) -> Result<(), String> {
    // CMSG_PING carries a sequence id and the client's latency.
    let body = [7u32.to_le_bytes(), 0u32.to_le_bytes()].concat();
    wire.call("native_world_receive", json!([CMSG_PING_OPCODE, body]))
        .map(|_| ())
}

fn provision(shard: &Standalone, database: &str, username: &str) -> String {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call_database(
        database,
        "provision_account",
        &[&format!("\"{username}\""), &credentials, &credentials],
    );
    shard.query_database_rows(
        database,
        &format!("SELECT id FROM game_account WHERE username = '{username}'"),
    )[0]["id"]
        .clone()
}

fn establish(shard: &Standalone, database: &str, account: &str, key: u8) {
    shard.assert_call_database(
        database,
        "establish_session",
        &[
            account,
            &serde_json::to_string(&vec![key; 40]).unwrap(),
            BOUND_IDENTITY,
        ],
    );
}

fn start(name: &str) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let account = provision(&shard, shard.shard_name(), "CONFORMANCE");
    (shard, account)
}

/// An established World Session of CONFORMANCE at Character selection, past one request.
fn established(shard: &Standalone, account: &str) -> ReducerConnection {
    establish(shard, shard.shard_name(), account, KEY);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([SERVER_SEED]))
        .unwrap();
    let mut frame = Vec::new();
    CMSG_AUTH_SESSION {
        build: 5875,
        server_id: 0,
        username: "CONFORMANCE".into(),
        client_seed: 0,
        client_proof: PROOF,
        addon_info: vec![],
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    // A client frame is a two-byte size and a four-byte opcode before the body.
    wire.call(
        "native_world_receive",
        json!([CMSG_AUTH_SESSION_OPCODE, &frame[6..]]),
    )
    .unwrap();
    ping(&mut wire).expect("an authenticated World Session answers a ping");
    wire
}

fn assert_refused(wire: &mut ReducerConnection, revocation: &str) {
    let refusal = ping(wire).expect_err(revocation);
    assert!(
        refusal.contains("no longer"),
        "{revocation}: unexpected refusal {refusal}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ban_refuses_the_next_request_of_an_established_world_session() {
    let (shard, account) = start("world-session-gate-ban");
    let mut wire = established(&shard, &account);
    shard.assert_sql(&format!(
        "UPDATE game_account SET banned = true WHERE id = {account}"
    ));
    assert_refused(&mut wire, "a banned Account kept its World Session");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_deleted_session_refuses_the_next_request_of_an_established_world_session() {
    let (shard, account) = start("world-session-gate-deleted");
    let mut wire = established(&shard, &account);
    shard.assert_sql(&format!(
        "DELETE FROM game_session WHERE account_id = {account}"
    ));
    assert_refused(&mut wire, "a deleted Session kept its World Session");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_replacement_login_proof_refuses_the_next_request_of_an_established_world_session() {
    let (shard, account) = start("world-session-gate-replaced");
    let mut wire = established(&shard, &account);
    establish(&shard, shard.shard_name(), &account, KEY + 1);
    assert_refused(&mut wire, "a replaced Session kept its World Session");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_established_world_session_continues_past_session_expiry_and_the_reaper() {
    let (shard, account) = start("world-session-gate-expiry");
    let mut wire = established(&shard, &account);
    let idle = provision(&shard, shard.shard_name(), "IDLE");
    establish(&shard, shard.shard_name(), &idle, KEY);
    shard.assert_call("debug_expire_session", &[&account]);
    shard.assert_call("debug_expire_session", &[&idle]);
    shard.assert_call("debug_accelerate_session_reaper", &[]);
    let sessions = |id: &str| {
        shard
            .query_rows(&format!(
                "SELECT account_id FROM game_session WHERE account_id = {id}"
            ))
            .len()
    };
    assert!(
        poll_until(Duration::from_secs(10), || sessions(&idle) == 0),
        "the reaper did not reap the expired Session without a World Session"
    );
    assert_eq!(
        sessions(&account),
        1,
        "the reaper kept the established Session"
    );
    ping(&mut wire).expect("an established World Session outlives its Session's expiry");
}

/// A Realm Shard and a World Shard that list each other, and a World Session of CONFORMANCE the
/// World Shard adopted by Handoff and the Realm Shard records as away there.
struct Split {
    shard: Standalone,
    realm: String,
    world: String,
    account: String,
    wire: ReducerConnection,
}

fn split(name: &str) -> Split {
    let mut shard = Standalone::start_persistent(name);
    shard.publish_module();
    let world = format!("{}-world", shard.shard_name());
    shard.publish_named_module_bytes(&world, module_bytes());
    let realm = shard.shard_name().to_string();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call_database(&world, "claim_operator", &[]);
    let realm_identity = database_identity(&shard, &realm);
    let world_identity = database_identity(&shard, &world);
    shard.assert_call("operator_add_peer_shard", &[&world_identity, "\"world\""]);
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"realm":{world_identity}}}}}"#)],
    );
    shard.assert_call_database(
        &world,
        "operator_add_peer_shard",
        &[&realm_identity, "\"realm\""],
    );
    shard.assert_call_database(
        &world,
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm_identity}}}}}"#)],
    );
    let account = provision(&shard, &realm, "CONFORMANCE");
    assert_eq!(provision(&shard, &world, "CONFORMANCE"), account);
    establish(&shard, &realm, &account, KEY);
    establish(&shard, &world, &account, KEY);

    let mut wire = shard.connect_shard_reducers(&world, &["SELECT * FROM game_native_packet"]);
    let connection = wire.connection_id();
    shard.assert_call_database(
        &world,
        "debug_native_expect_handoff",
        &[
            &format!(r#"{{"__connection_id__":{connection}}}"#),
            &SERVER_SEED.to_string(),
            "\"CONFORMANCE\"",
            "0",
            &serde_json::to_string(&PROOF).unwrap(),
        ],
    );
    wire.call("native_world_adopt", json!([])).unwrap();
    shard.assert_call(
        "debug_native_away",
        &[&account, &connection.to_string(), &world_identity, "0"],
    );
    Split {
        shard,
        realm,
        world,
        account,
        wire,
    }
}

impl Split {
    /// Asserts that the World Shard ends the away World Session within the revocation check's
    /// five-second period, with margin for delivery, after an SQL write on the Realm Shard.
    fn assert_ended_after(&mut self, sql: &str, revocation: &str) {
        ping(&mut self.wire).expect("the adopted World Session answers a ping");
        self.shard.assert_sql(sql);
        let mut refusal = None;
        assert!(
            poll_until(Duration::from_secs(15), || {
                refusal = ping(&mut self.wire).err();
                refusal.is_some()
            }),
            "{revocation}"
        );
        let refusal = refusal.unwrap();
        assert!(
            refusal.contains("not open"),
            "{revocation}: unexpected refusal {refusal}"
        );
    }

    fn world_session(&self, column: &str) -> String {
        self.shard.query_database_rows(
            &self.world,
            &format!(
                "SELECT {column} FROM game_session WHERE account_id = {}",
                self.account
            ),
        )[0][column]
            .clone()
    }

    /// Replaces the Session on the Realm Shard and waits until the World Shard holds the new key.
    fn replace_session(&self) {
        let before = self.world_session("session_key");
        establish(&self.shard, &self.realm, &self.account, KEY + 1);
        assert!(
            poll_until(Duration::from_secs(20), || self
                .world_session("session_key")
                != before),
            "the Account update did not reach the World Shard"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_refuses_the_next_request_of_an_away_world_session_whose_account_copy_is_banned() {
    let mut split = split("world-session-gate-split-ban");
    ping(&mut split.wire).expect("the adopted World Session answers a ping");
    split.shard.assert_sql_database(
        &split.world,
        &format!(
            "UPDATE game_account SET banned = true WHERE id = {}",
            split.account
        ),
    );
    assert_refused(
        &mut split.wire,
        "a World Shard kept an away World Session of a banned Account copy",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_refuses_the_first_request_of_an_adopted_world_session_whose_session_was_replaced()
{
    let mut split = split("world-session-gate-split-replaced-first");
    split.replace_session();
    assert_refused(
        &mut split.wire,
        "an adopted World Session kept a replaced Session",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_refuses_the_next_request_of_an_away_world_session_whose_session_was_replaced() {
    let mut split = split("world-session-gate-split-replaced");
    ping(&mut split.wire).expect("the adopted World Session answers a ping");
    split.replace_session();
    assert_refused(
        &mut split.wire,
        "an away World Session kept a replaced Session",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_ends_an_away_world_session_whose_account_the_realm_shard_bans_by_sql() {
    let mut split = split("world-session-gate-split-sql-ban");
    let sql = format!(
        "UPDATE game_account SET banned = true WHERE id = {}",
        split.account
    );
    split.assert_ended_after(
        &sql,
        "a World Shard kept an away World Session of a banned Account",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_ends_an_away_world_session_whose_session_the_realm_shard_deletes_by_sql() {
    let mut split = split("world-session-gate-split-sql-delete");
    let sql = format!(
        "DELETE FROM game_session WHERE account_id = {}",
        split.account
    );
    split.assert_ended_after(
        &sql,
        "a World Shard kept an away World Session of a deleted Session",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_away_world_session_continues_past_session_expiry_and_the_realm_shards_reaper() {
    let mut split = split("world-session-gate-split-expiry");
    let idle = provision(&split.shard, &split.realm, "IDLE");
    establish(&split.shard, &split.realm, &idle, KEY);
    split
        .shard
        .assert_call("debug_expire_session", &[&split.account]);
    split.shard.assert_call("debug_expire_session", &[&idle]);
    split
        .shard
        .assert_call("debug_accelerate_session_reaper", &[]);
    let sessions = |id: &str| {
        split
            .shard
            .query_rows(&format!(
                "SELECT account_id FROM game_session WHERE account_id = {id}"
            ))
            .len()
    };
    assert!(
        poll_until(Duration::from_secs(10), || sessions(&idle) == 0),
        "the reaper did not reap the expired Session without a World Session"
    );
    let revocation_check_period = Duration::from_secs(5);
    std::thread::sleep(revocation_check_period + Duration::from_secs(1));
    assert_eq!(
        sessions(&split.account),
        1,
        "the reaper took the Session of an away World Session"
    );
    ping(&mut split.wire).expect("an away World Session outlives its Session's expiry");
}
