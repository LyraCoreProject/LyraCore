//! `operator_resolve_transfer` and the Transfer legs that must take a resend. The test's own
//! identity is listed as a Peer Shard, so it speaks for the other end of each Transfer.

mod support;

use std::process::Output;

use support::{database_identity, Standalone};

const KIND_RELOCATION: u16 = 3;
const KIND_RESOLVE: u16 = 14;
const PACKAGE: &str = "fixture.relocation";

fn realm_hex() -> String {
    format!("0x{}", "11".repeat(32))
}

fn identity_json(hex: &str) -> String {
    format!(r#"{{"__identity__":"{hex}"}}"#)
}

fn operator_hex(shard: &Standalone) -> String {
    shard.query_rows("SELECT identity FROM game_operator")[0]["identity"].clone()
}

fn this_hex(shard: &Standalone) -> String {
    let json = database_identity(shard, shard.shard_name());
    json.trim_start_matches(r#"{"__identity__":""#)
        .trim_end_matches(r#""}"#)
        .to_owned()
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    let digits = hex.trim_start_matches("0x");
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
        .collect()
}

/// An Identity's BSATN: its u256, little-endian.
fn identity_bytes(hex: &str) -> Vec<u8> {
    hex_bytes(hex).into_iter().rev().collect()
}

/// A World Shard of a Realm Shard that never answers, which lists the test's identity as a Peer.
fn world(name: &str) -> Standalone {
    world_after(name, |_| ())
}

/// As `world`, running `before_role` while the Shard still holds the whole Realm.
fn world_after(name: &str, before_role: impl FnOnce(&Standalone)) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    before_role(&shard);
    let operator = identity_json(&operator_hex(&shard));
    let realm = identity_json(&realm_hex());
    shard.assert_call("operator_add_peer_shard", &[&realm, r#""realm""#]);
    shard.assert_call("operator_add_peer_shard", &[&operator, r#""peer""#]);
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm}}}}}"#)],
    );
    shard
}

fn peer_call(shard: &Standalone, kind: u16, payload: Vec<u8>) -> Output {
    shard.call(
        "idc_peer_call",
        &[&kind.to_string(), &format!("{payload:?}"), "0"],
    )
}

fn ask(shard: &Standalone, transfer_id: u64, guid: u64) -> Output {
    let mut payload = vec![0];
    payload.extend(transfer_id.to_le_bytes());
    payload.extend(guid.to_le_bytes());
    peer_call(shard, KIND_RESOLVE, payload)
}

fn answer(shard: &Standalone, transfer_id: u64, held: bool) -> Output {
    let mut payload = vec![1];
    payload.extend(transfer_id.to_le_bytes());
    payload.push(u8::from(held));
    peer_call(shard, KIND_RESOLVE, payload)
}

/// The answers this Shard queued, as (transfer id, held).
fn answers(shard: &Standalone) -> Vec<(u64, bool)> {
    let rows = shard.query_rows("SELECT payload FROM game_peer_call WHERE kind = 14");
    rows.iter()
        .map(|row| {
            let bytes = hex_bytes(&row["payload"]);
            assert_eq!(bytes[0], 1, "a queued kind 14 call that is not an answer");
            let transfer_id = u64::from_le_bytes(bytes[1..9].try_into().unwrap());
            (transfer_id, bytes[9] == 1)
        })
        .collect()
}

fn refusals(shard: &Standalone) -> Vec<(String, String)> {
    shard
        .query_rows("SELECT transfer_id, character_guid FROM game_transfer_refusal")
        .into_iter()
        .map(|row| (row["transfer_id"].clone(), row["character_guid"].clone()))
        .collect()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn refused(output: &Output, reason: &str) {
    assert!(!output.status.success(), "accepted, expected {reason:?}");
    assert!(stderr(output).contains(reason), "{}", stderr(output));
}

/// A Package relocation's crossing, as kind 3 encodes it.
fn crossing(id: u64, guid: u64, realm: &str, target: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(id.to_le_bytes());
    bytes.extend(guid.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend((PACKAGE.len() as u32).to_le_bytes());
    bytes.extend(PACKAGE.as_bytes());
    bytes.extend(identity_bytes(realm));
    bytes.extend(identity_bytes(target));
    bytes.extend(0u64.to_le_bytes());
    bytes
}

fn native_import(shard: &Standalone, transfer_id: u64) -> Output {
    let realm = identity_json(&realm_hex());
    let transfer = transfer_id.to_string();
    shard.call(
        "idc_native_transfer",
        &[
            &realm, &transfer, "0", "0", "[]", "[]", "0", "[]", "9", "0", "[]", "0", "[]", "true",
        ],
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_target_that_never_imported_a_transfer_answers_never_and_refuses_its_import_for_good() {
    let shard = world("transfer-resolve-never");
    assert!(
        ask(&shard, 7, 9).status.success(),
        "the question was refused"
    );
    assert_eq!(refusals(&shard), [("7".into(), "9".into())]);
    assert_eq!(answers(&shard), [(7, false)]);

    refused(&native_import(&shard, 7), "never imported");
    let mut import = vec![0];
    import.extend(crossing(7, 9, &realm_hex(), &this_hex(&shard)));
    import.extend(0u32.to_le_bytes());
    import.extend(0u32.to_le_bytes());
    refused(
        &peer_call(&shard, KIND_RELOCATION, import),
        "never imported",
    );

    assert!(
        ask(&shard, 7, 9).status.success(),
        "the second question was refused"
    );
    assert_eq!(
        answers(&shard),
        [(7, false), (7, false)],
        "a never must stay never"
    );
    assert_eq!(refusals(&shard).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_target_holding_the_arrival_answers_held_and_marks_nothing() {
    let shard = world("transfer-resolve-held");
    let operator = identity_json(&operator_hex(&shard));
    shard.assert_call("debug_insert_native_transfer_arrival", &[&operator, "8"]);

    assert!(
        ask(&shard, 8, 9).status.success(),
        "the question was refused"
    );
    assert_eq!(answers(&shard), [(8, true)]);
    assert!(
        refusals(&shard).is_empty(),
        "a held Transfer was marked refused"
    );
    refused(&ask(&shard, 8, 10), "arrived here with Character 9");
    assert_eq!(answers(&shard).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_target_holding_the_character_outside_the_transfer_refuses_to_answer() {
    let shard = world("transfer-resolve-outside");
    let guid = shard.query_rows("SELECT guid FROM game_character")[0]["guid"].clone();
    refused(&ask(&shard, 11, guid.parse().unwrap()), "settle it by hand");
    assert!(refusals(&shard).is_empty());
    assert!(answers(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_release_that_already_ran_is_accepted_again() {
    let shard = world("transfer-release-replay");
    let operator = identity_json(&operator_hex(&shard));
    let realm = identity_json(&realm_hex());
    shard.assert_call("debug_insert_native_transfer_arrival", &[&operator, "12"]);
    let release = || {
        shard.call(
            "idc_native_transfer_release",
            &[&realm, "12", "9", "12", "false"],
        )
    };
    assert!(release().status.success(), "{}", stderr(&release()));
    assert!(shard
        .query_rows("SELECT transfer_id FROM game_transfer_in")
        .is_empty());
    assert!(
        release().status.success(),
        "a replayed native release was refused"
    );

    let mut package = vec![2];
    package.extend(crossing(13, 9, &realm_hex(), &this_hex(&shard)));
    let replay = peer_call(&shard, KIND_RELOCATION, package);
    assert!(replay.status.success(), "{}", stderr(&replay));

    shard.assert_call("debug_insert_package_arrival", &[&operator, "14"]);
    let mut mismatched = vec![2];
    mismatched.extend(crossing(14, 9, &realm_hex(), &this_hex(&shard)));
    refused(
        &peer_call(&shard, KIND_RELOCATION, mismatched),
        "does not match",
    );
}

/// A live Package Character, as `peer_shards.rs` makes one.
fn package_character(shard: &Standalone) -> String {
    shard.assert_call(
        "debug_create_package_character",
        &[&format!(r#""{PACKAGE}""#), r#""Mover""#, "1", "1"],
    );
    let guid =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Mover'")[0]["guid"].clone();
    shard.assert_call("debug_spawn_player_entity", &[&guid]);
    guid
}

fn relocation(shard: &Standalone) -> (String, String) {
    let row = shard
        .query_rows("SELECT id, result FROM game_package_relocation")
        .pop()
        .unwrap();
    (row["id"].clone(), row["result"].clone())
}

fn count(shard: &Standalone, query: &str) -> usize {
    shard.query_rows(query).len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_source_settles_its_escrow_by_its_targets_answer() {
    let shard = world_after("transfer-resolve-source", |shard| {
        package_character(shard);
    });
    let guid =
        shard.query_rows("SELECT guid FROM game_character WHERE name = 'Mover'")[0]["guid"].clone();
    let target = identity_json(&operator_hex(&shard));
    let entity = format!("SELECT guid FROM game_world_entity WHERE guid = {guid}");

    shard.assert_call("debug_begin_package_relocation", &[&target, &guid]);
    let (id, _) = relocation(&shard);
    assert_eq!(
        count(&shard, "SELECT transfer_id FROM game_transfer_departure"),
        1
    );
    refused(
        &shard.call("operator_resolve_transfer", &[&id]),
        "may still run on its target",
    );

    assert!(answer(&shard, id.parse().unwrap(), false).status.success());
    let (_, result) = relocation(&shard);
    assert!(result.contains("never imported"), "{result}");
    assert_eq!(count(&shard, &entity), 1, "the Character is not live again");
    assert_eq!(
        count(&shard, "SELECT transfer_id FROM game_transfer_out"),
        0
    );
    assert_eq!(
        count(&shard, "SELECT transfer_id FROM game_transfer_departure"),
        0
    );
    assert!(
        answer(&shard, id.parse().unwrap(), true).status.success(),
        "a late answer for a settled Transfer must be accepted and do nothing"
    );
    assert_eq!(count(&shard, &entity), 1);

    shard.assert_sql("DELETE FROM game_package_relocation");
    shard.assert_call("debug_begin_package_relocation", &[&target, &guid]);
    let (id, _) = relocation(&shard);
    assert!(answer(&shard, id.parse().unwrap(), true).status.success());
    assert_eq!(
        count(
            &shard,
            &format!("SELECT guid FROM game_character WHERE guid = {guid}")
        ),
        0,
        "the held Transfer kept its source copy"
    );
    assert_eq!(
        count(&shard, "SELECT transfer_id FROM game_transfer_out"),
        0
    );
    assert_eq!(
        count(&shard, "SELECT transfer_id FROM game_transfer_departure"),
        0
    );
    let calls = shard.query_rows("SELECT database, payload FROM game_peer_call WHERE kind = 3");
    assert!(
        calls
            .iter()
            .any(|row| row["payload"].starts_with("0x01") && row["database"].contains("11111111")),
        "the roll forward sent no directory move to the Realm Shard: {calls:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_result_from_anything_but_the_host_is_refused() {
    let shard = world("transfer-result-forged");
    let realm = identity_json(&realm_hex());
    let call = format!(
        r#"{{"id":1,"database":{realm},"realm":{realm},"transfer_id":5,"connection":0,"server_seed":0,"account":[],"session":[],"client_seed":0,"client_proof":[],"character_guid":9,"teleport_counter":0,"blob":[],"revision":0,"origin":[],"world_port":true}}"#
    );
    let anonymous = shard.call_anonymous("native_transfer_answered", &[&call, r#"{"ok":[]}"#]);
    assert!(
        !anonymous.status.success(),
        "a client called a result reducer"
    );
    refused(
        &shard.call("native_transfer_answered", &[&call, r#"{"ok":[]}"#]),
        "only the host",
    );
}
