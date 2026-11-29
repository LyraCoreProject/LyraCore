mod support;

use std::io::Cursor;
use std::time::Duration;

use serde_json::json;
use support::{module_bytes, poll_until, ReducerConnection, Standalone};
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

// `st_module` stores the database identity as a u256, which SQL prints in decimal.
fn database_identity(shard: &Standalone, database: &str) -> String {
    let decimal = &shard.query_database_rows(database, "SELECT database_identity FROM st_module")
        [0]["database_identity"];
    let mut limbs = [0u64; 4];
    for digit in decimal.bytes() {
        let mut carry = u128::from(digit - b'0');
        for limb in limbs.iter_mut().rev() {
            let wide = u128::from(*limb) * 10 + carry;
            *limb = wide as u64;
            carry = wide >> 64;
        }
    }
    let hex: String = limbs.iter().map(|limb| format!("{limb:016x}")).collect();
    format!(r#"{{"__identity__":"0x{hex}"}}"#)
}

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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_world_shard_refuses_the_next_request_of_an_away_world_session_its_account_update_bans() {
    let mut shard = Standalone::start_persistent("world-session-gate-split");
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
    ping(&mut wire).expect("the adopted World Session answers a ping");
    shard.assert_call(
        "debug_native_away",
        &[&account, &connection.to_string(), &world_identity, "0"],
    );

    shard.assert_sql(&format!(
        "UPDATE game_account SET banned = true WHERE id = {account}"
    ));
    establish(&shard, &realm, &account, KEY);
    assert!(
        poll_until(Duration::from_secs(20), || shard.query_database_rows(
            &world,
            &format!("SELECT banned FROM game_account WHERE id = {account}")
        )[0]["banned"]
            == "true"),
        "the Account update did not reach the World Shard"
    );
    assert_refused(&mut wire, "a World Shard kept a banned away World Session");
}
