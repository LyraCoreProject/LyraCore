//! `operator_resolve_transfer` and the Transfer legs that must take a resend. The test's own
//! identity is listed as a Peer Shard, so it speaks for the other end of each Transfer.

mod support;

use std::process::Output;
use std::time::Duration;

use lyracore_shared::constants::unit_flags;
use support::{
    database_identity, holds_honorless_target, honorless_target_spell, module_bytes, number,
    orgrimmar, poll_until, Standalone,
};

const KIND_RELOCATION: u16 = 3;
const KIND_TRANSFER: u16 = 13;
const KIND_RESOLVE: u16 = 14;
const PACKAGE: &str = "fixture.relocation";
// vmangos Player::UpdatePvP holds the flag 300 s, 6000 ticks of the 50 ms virtual clock.
const PVP_FLAG_TICKS: u32 = 6000;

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
    world_after(Standalone::start(name), |_| ())
}

/// As `world`, running `before_role` while the Shard still holds the whole Realm.
fn world_after(mut shard: Standalone, before_role: impl FnOnce(&Standalone)) -> Standalone {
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

/// A kind 13 message of a Package relocation: `step` 0 is the Import, 2 the Release.
fn transfer_step(step: u8, id: u64, guid: u64, realm: &str, target: &str) -> Vec<u8> {
    let mut bytes = vec![step];
    bytes.extend(id.to_le_bytes());
    bytes.extend(guid.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend(identity_bytes(realm));
    bytes.extend(identity_bytes(target));
    bytes.extend(0u64.to_le_bytes());
    bytes.push(0);
    bytes.extend((PACKAGE.len() as u32).to_le_bytes());
    bytes.extend(PACKAGE.as_bytes());
    bytes
}

/// A kind 13 Release of a World Session Transfer, with its connection and `connected` flag.
fn session_release(id: u64, guid: u64, target: &str, connection: u128, connected: bool) -> Vec<u8> {
    let mut bytes = vec![2];
    bytes.extend(id.to_le_bytes());
    bytes.extend(guid.to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    bytes.extend(identity_bytes(&realm_hex()));
    bytes.extend(identity_bytes(target));
    bytes.extend(0u64.to_le_bytes());
    bytes.push(1);
    bytes.extend(connection.to_le_bytes());
    bytes.push(u8::from(connected));
    bytes.push(1);
    bytes
}

/// Kind 13's Import of a Package relocation, with an empty Account and blob.
fn transfer_import(id: u64, guid: u64, realm: &str, target: &str) -> Vec<u8> {
    let mut bytes = transfer_step(0, id, guid, realm, target);
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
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
        &peer_call(&shard, KIND_RELOCATION, import.clone()),
        "never imported",
    );
    refused(
        &shard.call("idc_package_relocation", &[&format!("{import:?}")]),
        "never imported",
    );
    refused(
        &peer_call(
            &shard,
            KIND_TRANSFER,
            transfer_import(7, 9, &realm_hex(), &this_hex(&shard)),
        ),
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
    refused(
        &ask(&shard, 11, guid.parse().unwrap()),
        "outside Transfer 11",
    );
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
    let replay = peer_call(
        &shard,
        KIND_TRANSFER,
        transfer_step(2, 13, 9, &realm_hex(), &this_hex(&shard)),
    );
    assert!(replay.status.success(), "{}", stderr(&replay));

    // A World Session Release on kind 13: it lifts the fence, a replay answers Ok, and the release
    // the source sends after it lost the connection still lands.
    shard.assert_call("debug_insert_native_transfer_arrival", &[&operator, "15"]);
    let target = this_hex(&shard);
    for connected in [true, true, false] {
        let release = peer_call(
            &shard,
            KIND_TRANSFER,
            session_release(15, 9, &target, 15, connected),
        );
        assert!(release.status.success(), "{}", stderr(&release));
    }
    assert!(shard
        .query_rows("SELECT transfer_id FROM game_transfer_in WHERE transfer_id = 15")
        .is_empty());
    assert!(shard
        .query_rows("SELECT transfer_id FROM game_native_handoff WHERE transfer_id = 15")
        .is_empty());

    shard.assert_call("debug_insert_package_arrival", &[&operator, "14"]);
    let mut mismatched = vec![2];
    mismatched.extend(crossing(14, 9, &realm_hex(), &this_hex(&shard)));
    refused(
        &peer_call(&shard, KIND_RELOCATION, mismatched),
        "does not match",
    );
    refused(
        &peer_call(
            &shard,
            KIND_TRANSFER,
            transfer_step(2, 14, 9, &realm_hex(), &this_hex(&shard)),
        ),
        "does not match",
    );
}

/// A live Package Character, as `peer_shards.rs` makes one.
fn package_character(shard: &Standalone) -> String {
    let guid = offline_package_character(shard);
    shard.assert_call("debug_spawn_player_entity", &[&guid]);
    guid
}

/// A human Package Character with no body.
fn offline_package_character(shard: &Standalone) -> String {
    shard.assert_call(
        "debug_create_package_character",
        &[&format!(r#""{PACKAGE}""#), r#""Mover""#, "1", "1"],
    );
    mover(shard)
}

fn mover(shard: &Standalone) -> String {
    shard.query_rows("SELECT guid FROM game_character WHERE name = 'Mover'")[0]["guid"].clone()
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
fn the_source_settles_its_fence_by_its_targets_answer() {
    let shard = world_after(Standalone::start("transfer-resolve-source"), |shard| {
        package_character(shard);
    });
    let guid = mover(&shard);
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
    let calls = shard.query_rows("SELECT database, payload FROM game_peer_call WHERE kind = 13");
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
    let shard = world_after(
        Standalone::start_for_strangers("transfer-result-forged"),
        |_| (),
    );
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

/// What breaks the Transfer invariant among `databases` for Character `guid`: an unfenced copy beside
/// any other copy, or no copy at all.
fn violation(shard: &Standalone, databases: &[&str], guid: &str) -> Option<String> {
    let mut held = Vec::new();
    for database in databases {
        let any = |query: String| !shard.query_database_rows(database, &query).is_empty();
        let copy = any(format!(
            "SELECT guid FROM game_character WHERE guid = {guid}"
        ));
        let fenced = any(format!(
            "SELECT transfer_id FROM game_transfer_out WHERE character_guid = {guid}"
        )) || any(format!(
            "SELECT transfer_id FROM game_transfer_in WHERE character_guid = {guid}"
        ));
        held.push((database.to_string(), copy, fenced));
    }
    let copies = held.iter().filter(|(_, copy, _)| *copy).count();
    let live = held.iter().any(|(_, copy, fenced)| *copy && !fenced);
    match (copies, live) {
        (0, _) => Some(format!("no copy of {guid}: {held:?}")),
        (2.., true) => Some(format!(
            "an unfenced copy of {guid} beside another: {held:?}"
        )),
        _ => None,
    }
}

/// Fails when two looks in a row break the invariant: one look reads the Shards one after another.
fn one_copy(shard: &Standalone, databases: &[&str], guid: &str) {
    if violation(shard, databases, guid).is_some() {
        if let Some(broken) = violation(shard, databases, guid) {
            panic!("{broken}");
        }
    }
}

/// A source and a target World Shard of a Realm Shard that never answers. They list each other and
/// the test's identity, and the source holds a live Package Character whose relocations lose their
/// Import, so each leaves a source fence and its departure and nothing else.
fn pair(name: &str) -> (Standalone, String, String, String) {
    let mut shard = Standalone::start_persistent(name);
    shard.publish_module();
    let source = shard.shard_name().to_owned();
    let target = format!("{source}-target");
    shard.publish_named_module_bytes(&target, module_bytes());
    let realm = identity_json(&realm_hex());
    for database in [&source, &target] {
        shard.assert_call_database(database, "claim_operator", &[]);
        shard.assert_call_database(database, "install_guid_range", &["0"]);
        shard.assert_call_database(database, "debug_seed_scenario_fixtures", &[]);
    }
    shard.assert_call_database(
        &source,
        "debug_create_package_character",
        &[&format!(r#""{PACKAGE}""#), r#""Mover""#, "1", "1"],
    );
    let guid = shard.query_database_rows(
        &source,
        "SELECT guid FROM game_character WHERE name = 'Mover'",
    )[0]["guid"]
        .clone();
    shard.assert_call_database(&source, "debug_spawn_player_entity", &[&guid]);
    let operator = identity_json(&operator_hex(&shard));
    for (database, other) in [(&source, &target), (&target, &source)] {
        let other = database_identity(&shard, other);
        for peer in [&realm, &operator, &other] {
            shard.assert_call_database(database, "operator_add_peer_shard", &[peer, r#""peer""#]);
        }
        shard.assert_call_database(
            database,
            "operator_set_shard_role",
            &[&format!(r#"{{"some":{{"world":{realm}}}}}"#)],
        );
    }
    shard.assert_call_database(
        &source,
        "debug_set_transfer_fault",
        &[r#"{"loseImport":[]}"#, "true"],
    );
    (shard, source, target, guid)
}

/// Starts a relocation toward `target` whose Import is lost; returns its Transfer id.
fn stuck_relocation(shard: &Standalone, source: &str, target: &str, guid: &str) -> String {
    shard.assert_call_database(
        source,
        "debug_begin_package_relocation",
        &[&database_identity(shard, target), guid],
    );
    let id = shard.query_database_rows(source, "SELECT id FROM game_package_relocation")[0]["id"]
        .clone();
    assert!(
        holds_fence(shard, source, &id),
        "the relocation left no source fence"
    );
    id
}

fn rows(shard: &Standalone, database: &str, query: &str) -> usize {
    shard.query_database_rows(database, query).len()
}

fn holds_fence(shard: &Standalone, source: &str, id: &str) -> bool {
    let fence = format!("SELECT transfer_id FROM game_transfer_out WHERE transfer_id = {id}");
    let departure =
        format!("SELECT transfer_id FROM game_transfer_departure WHERE transfer_id = {id}");
    rows(shard, source, &fence) == 1 && rows(shard, source, &departure) == 1
}

fn turned_back(shard: &Standalone, source: &str, id: &str) -> bool {
    shard
        .query_database_rows(
            source,
            &format!("SELECT result FROM game_package_relocation WHERE id = {id}"),
        )
        .first()
        .is_some_and(|row| row["result"].contains("never imported"))
        && !holds_fence(shard, source, id)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_source_keeps_its_fence_when_the_target_answers_neither() {
    let (shard, source, target, guid) = pair("transfer-resolve-neither");
    let both = [source.as_str(), target.as_str()];
    let id = stuck_relocation(&shard, &source, &target, &guid);
    one_copy(&shard, &both, &guid);
    shard.assert_call_database(
        &target,
        "debug_insert_native_transfer_arrival",
        &[&database_identity(&shard, &source), &id],
    );

    shard.assert_call_database(&source, "operator_resolve_transfer", &[&id]);
    let asked = |database: &str| {
        rows(
            &shard,
            database,
            "SELECT id FROM game_peer_call WHERE kind = 14",
        ) + rows(&shard, database, "SELECT id FROM game_peer_call_retry")
    };
    assert!(
        poll_until(Duration::from_secs(20), || asked(&source) == 0),
        "the refused question never settled"
    );
    one_copy(&shard, &both, &guid);
    assert!(
        holds_fence(&shard, &source, &id),
        "a refused question settled the fence"
    );
    assert_eq!(
        asked(&target),
        0,
        "the target answered a question it refused"
    );
    assert_eq!(
        rows(
            &shard,
            &target,
            "SELECT transfer_id FROM game_transfer_refusal"
        ),
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_question_while_the_first_answer_is_on_its_way_is_refused() {
    let (shard, source, target, guid) = pair("transfer-resolve-twice");
    let both = [source.as_str(), target.as_str()];
    let id = stuck_relocation(&shard, &source, &target, &guid);
    shard.assert_call_database(&source, "debug_set_peer_call_outage", &["true"]);
    let answers_waiting = || {
        rows(
            &shard,
            &target,
            "SELECT id FROM game_peer_call WHERE kind = 14",
        ) + rows(&shard, &target, "SELECT id FROM game_peer_call_retry")
    };

    shard.assert_call_database(&source, "operator_resolve_transfer", &[&id]);
    assert!(
        poll_until(Duration::from_secs(20), || answers_waiting() == 1),
        "the first answer did not wait for the source"
    );
    one_copy(&shard, &both, &guid);
    assert!(holds_fence(&shard, &source, &id));
    refused(
        &shard.call_database(&source, "operator_resolve_transfer", &[&id]),
        "may still be on its way",
    );
    assert_eq!(answers_waiting(), 1, "a second question was sent");
    assert_eq!(
        rows(
            &shard,
            &target,
            "SELECT transfer_id FROM game_transfer_refusal"
        ),
        1
    );

    shard.assert_call_database(&source, "debug_set_peer_call_outage", &["false"]);
    assert!(
        poll_until(Duration::from_secs(60), || answers_waiting() == 0
            && turned_back(&shard, &source, &id)),
        "the answers did not settle the Transfer"
    );
    one_copy(&shard, &both, &guid);
    let entity = format!("SELECT guid FROM game_world_entity WHERE guid = {guid}");
    assert_eq!(
        rows(&shard, &source, &entity),
        1,
        "the Character is not live on its source"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_answer_from_a_shard_that_is_not_the_target_is_refused() {
    let (shard, source, target, guid) = pair("transfer-resolve-stranger");
    let id = stuck_relocation(&shard, &source, &target, &guid);
    let mut payload = vec![1];
    payload.extend(id.parse::<u64>().unwrap().to_le_bytes());
    payload.push(0);
    refused(
        &shard.call_database(
            &source,
            "idc_peer_call",
            &[&KIND_RESOLVE.to_string(), &format!("{payload:?}"), "0"],
        ),
        "target answers",
    );
    assert!(
        holds_fence(&shard, &source, &id),
        "a stranger's answer settled the fence"
    );
    one_copy(&shard, &[source.as_str(), target.as_str()], &guid);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_question_its_target_cannot_run_resends_and_can_be_abandoned() {
    let (shard, source, target, guid) = pair("transfer-resolve-undelivered");
    let both = [source.as_str(), target.as_str()];
    let id = stuck_relocation(&shard, &source, &target, &guid);
    shard.assert_call_database(&target, "debug_set_peer_call_outage", &["true"]);

    shard.assert_call_database(&source, "operator_resolve_transfer", &[&id]);
    let waiting = || shard.query_database_rows(&source, "SELECT id FROM game_peer_call_retry");
    assert!(
        poll_until(Duration::from_secs(20), || waiting().len() == 1),
        "the undelivered question was not scheduled to resend"
    );
    refused(
        &shard.call_database(&source, "operator_resolve_transfer", &[&id]),
        "may still run on its target",
    );
    let retry = waiting()[0]["id"].clone();
    shard.assert_call_database(&source, "operator_abandon_peer_call", &[&retry]);
    assert!(
        holds_fence(&shard, &source, &id),
        "abandoning the question settled the fence"
    );
    one_copy(&shard, &both, &guid);

    shard.assert_call_database(&target, "debug_set_peer_call_outage", &["false"]);
    shard.assert_call_database(&source, "operator_resolve_transfer", &[&id]);
    assert!(
        poll_until(Duration::from_secs(30), || turned_back(
            &shard, &source, &id
        )),
        "the second question did not settle the Transfer"
    );
    one_copy(&shard, &both, &guid);
    assert_eq!(
        rows(
            &shard,
            &target,
            "SELECT transfer_id FROM game_transfer_refusal"
        ),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_realm_shard_rearms_a_directory_row_from_its_own_profile_so_the_waiting_move_applies() {
    let mut shard = Standalone::start("transfer-rearm-directory");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let source = operator_hex(&shard);
    let target = format!("0x{}", "22".repeat(32));
    for peer in [&source, &target] {
        shard.assert_call(
            "operator_add_peer_shard",
            &[&identity_json(peer), r#""peer""#],
        );
    }
    shard.assert_call(
        "operator_set_shard_role",
        &[&format!(
            r#"{{"some":{{"realm":{}}}}}"#,
            identity_json(&source)
        )],
    );
    let elsewhere = format!("0x{}", "33".repeat(32));
    shard.insert_row(
        "game_character_profile",
        &[
            ("guid", &77),
            ("account_id", &5),
            ("world", &source),
            ("revision", &9),
            ("name", &"Mover"),
        ],
    );
    shard.insert_row(
        "game_character_directory",
        &[("guid", &77), ("account_id", &5), ("world", &elsewhere)],
    );
    shard.insert_row(
        "game_character_directory_version",
        &[("guid", &77), ("revision", &99), ("world", &elsewhere)],
    );
    let move_to_target = || {
        shard.call(
            "idc_native_transfer_moved",
            &[&identity_json(&target), "5", "77", "5", "0", "50"],
        )
    };
    refused(&move_to_target(), "only the current World Shard");

    shard.assert_call("operator_rearm_character_directory", &["77"]);
    let entry =
        shard.query_rows("SELECT account_id, world FROM game_character_directory WHERE guid = 77");
    assert_eq!(entry[0]["account_id"], "5");
    assert!(entry[0]["world"].contains(&source[2..]), "{entry:?}");
    let version =
        shard.query_rows("SELECT revision FROM game_character_directory_version WHERE guid = 77");
    assert_eq!(version[0]["revision"], "0");

    assert!(
        move_to_target().status.success(),
        "the re-armed move was refused"
    );
    let moved = shard.query_rows("SELECT world FROM game_character_directory WHERE guid = 77");
    assert!(moved[0]["world"].contains(&target[2..]), "{moved:?}");
    refused(
        &shard.call("operator_rearm_character_directory", &["78"]),
        "no live profile",
    );

    // A finished move whose profile has not come yet: the directory names a World Shard of this
    // Realm other than the one the profile still names.
    shard.assert_call("operator_set_map_owner", &["1", &identity_json(&target)]);
    shard.insert_row(
        "game_character_profile",
        &[
            ("guid", &79),
            ("account_id", &5),
            ("world", &source),
            ("revision", &9),
            ("name", &"Arrived"),
        ],
    );
    shard.insert_row(
        "game_character_directory",
        &[("guid", &79), ("account_id", &5), ("world", &target)],
    );
    shard.insert_row(
        "game_character_directory_version",
        &[("guid", &79), ("revision", &60), ("world", &target)],
    );
    refused(
        &shard.call("operator_rearm_character_directory", &["79"]),
        "may have finished",
    );
    let kept = shard.query_rows("SELECT world FROM game_character_directory WHERE guid = 79");
    assert!(kept[0]["world"].contains(&target[2..]), "{kept:?}");
}

fn advance(shard: &Standalone, database: &str, ticks: u32) {
    let mut left = ticks;
    while left > 0 {
        let batch = left.min(4000);
        shard.assert_call_database(database, "debug_advance_roll_batch", &[&batch.to_string()]);
        left -= batch;
    }
}

fn flagged(shard: &Standalone, database: &str, guid: &str) -> bool {
    let query = format!("SELECT unit_flags FROM game_world_entity WHERE guid = {guid}");
    let row = &shard.query_database_rows(database, &query)[0];
    number::<u32>(row, "unit_flags") & unit_flags::PVP != 0
}

/// Stops creature movement and starts the virtual clock that `advance` moves.
fn freeze_time(shard: &Standalone, database: &str) {
    shard.assert_call_database(
        database,
        "debug_clear_schedule",
        &[r#""game_creature_move_schedule""#],
    );
    shard.assert_call_database(database, "debug_start_virtual_clock", &["1800000000000000"]);
}

/// Gives `guid` a PvP Flag with a fresh 300 s countdown, as a saved flag does at world entry.
fn flag_with_countdown(shard: &Standalone, database: &str, guid: &str) {
    shard.assert_sql_database(
        database,
        &format!("UPDATE game_character SET pvp_flagged = true WHERE guid = {guid}"),
    );
    shard.assert_sql_database(
        database,
        &format!("DELETE FROM game_world_entity WHERE guid = {guid}"),
    );
    shard.assert_call_database(database, "debug_spawn_player_entity", &[guid]);
}

/// Relocates `guid` toward a Peer Shard that never imports it, so the source takes it back.
fn relocate_and_return(shard: &Standalone, guid: &str) {
    let target = identity_json(&operator_hex(shard));
    shard.assert_call("debug_begin_package_relocation", &[&target, guid]);
    let (id, _) = relocation(shard);
    assert!(answer(shard, id.parse().unwrap(), false).status.success());
}

/// `pair()` moved under a Realm Shard that answers, so a relocation completes. The target owns
/// map 1, where `debug_begin_package_relocation` sends the Character.
fn answering_pair(name: &str) -> (Standalone, String, String, String) {
    let (mut shard, source, target, guid) = pair(name);
    let realm = format!("{source}-realm");
    shard.publish_named_module_bytes(&realm, module_bytes());
    shard.assert_call_database(&realm, "claim_operator", &[]);
    for world in [&source, &target] {
        shard.assert_call_database(
            &realm,
            "operator_add_peer_shard",
            &[&database_identity(&shard, world), r#""world""#],
        );
    }
    shard.assert_call_database(
        &realm,
        "operator_set_shard_role",
        &[&format!(
            r#"{{"some":{{"realm":{}}}}}"#,
            database_identity(&shard, &source)
        )],
    );
    let account: u64 = number(
        &shard.query_database_rows(
            &source,
            &format!("SELECT account_id FROM game_character WHERE guid = {guid}"),
        )[0],
        "account_id",
    );
    shard.insert_row_database(
        &realm,
        "game_package_account",
        &[("account_id", &account), ("package_name", &PACKAGE)],
    );
    let realm_identity = database_identity(&shard, &realm);
    for world in [&source, &target] {
        shard.assert_call_database(
            world,
            "operator_add_peer_shard",
            &[&realm_identity, r#""realm""#],
        );
        shard.assert_call_database(
            world,
            "operator_set_shard_role",
            &[&format!(r#"{{"some":{{"world":{realm_identity}}}}}"#)],
        );
    }
    let entry = format!("SELECT guid FROM game_character_directory WHERE guid = {guid}");
    assert!(
        poll_until(Duration::from_secs(20), || rows(&shard, &realm, &entry)
            == 1),
        "the source never reported its Character to the Realm Shard"
    );
    shard.assert_call_database(
        &target,
        "operator_set_map_owner",
        &["1", &database_identity(&shard, &target)],
    );
    shard.assert_call_database(
        &source,
        "debug_set_transfer_fault",
        &[r#"{"loseImport":[]}"#, "false"],
    );
    (shard, source, target, guid)
}

/// Relocates `guid` and waits for the target to release it.
fn relocate_to(shard: &Standalone, source: &str, target: &str, guid: &str) {
    shard.assert_call_database(
        source,
        "debug_begin_package_relocation",
        &[&database_identity(shard, target), guid],
    );
    let entity = format!("SELECT guid FROM game_world_entity WHERE guid = {guid}");
    assert!(
        poll_until(Duration::from_secs(60), || rows(shard, target, &entity)
            == 1),
        "the target never released the Character"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_relocation_resumes_the_pvp_countdown_on_its_target() {
    let (shard, source, target, guid) = answering_pair("transfer-package-arrival-countdown");
    freeze_time(&shard, &source);
    freeze_time(&shard, &target);
    flag_with_countdown(&shard, &source, &guid);
    advance(&shard, &source, PVP_FLAG_TICKS / 2);

    relocate_to(&shard, &source, &target, &guid);

    advance(&shard, &target, PVP_FLAG_TICKS / 2 - 1);
    assert!(flagged(&shard, &target, &guid));
    advance(&shard, &target, 1);
    assert!(
        !flagged(&shard, &target, &guid),
        "the countdown restarted at 300 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_character_arriving_in_an_enemy_capital_gets_honorless_target() {
    let (shard, source, target, guid) = answering_pair("transfer-package-arrival-honorless");
    orgrimmar(&shard, &target, 1, [0.0, 0.0, 0.0]);
    honorless_target_spell(&shard, &target);

    relocate_to(&shard, &source, &target, &guid);

    assert!(holds_honorless_target(&shard, &target, &guid));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_package_relocation_keeps_the_running_pvp_countdown() {
    let shard = world_after(Standalone::start("transfer-package-countdown"), |shard| {
        offline_package_character(shard);
    });
    let guid = mover(&shard);
    freeze_time(&shard, shard.shard_name());
    flag_with_countdown(&shard, shard.shard_name(), &guid);
    advance(&shard, shard.shard_name(), PVP_FLAG_TICKS / 2);

    relocate_and_return(&shard, &guid);

    advance(&shard, shard.shard_name(), PVP_FLAG_TICKS / 2 - 1);
    assert!(flagged(&shard, shard.shard_name(), &guid));
    advance(&shard, shard.shard_name(), 1);
    assert!(
        !flagged(&shard, shard.shard_name(), &guid),
        "the countdown restarted at 300 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_relocation_puts_a_package_character_back_in_an_enemy_capital_with_honorless_target() {
    let shard = world_after(Standalone::start("transfer-package-honorless"), |shard| {
        package_character(shard);
    });
    let guid = mover(&shard);
    let player = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    orgrimmar(
        &shard,
        shard.shard_name(),
        number(player, "map_id"),
        [
            number(player, "x"),
            number(player, "y"),
            number(player, "z"),
        ],
    );
    honorless_target_spell(&shard, shard.shard_name());

    relocate_and_return(&shard, &guid);

    assert!(holds_honorless_target(&shard, shard.shard_name(), &guid));
}
