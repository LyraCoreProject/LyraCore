mod support;

use std::time::{Duration, Instant};

use support::{module_bytes, poll_until, Standalone};

// `st_module` stores the database identity as a u256, which SQL prints in decimal.
fn identity_hex(shard: &Standalone, database: &str) -> String {
    let rows = shard.query_database_rows(database, "SELECT database_identity FROM st_module");
    let mut limbs = [0u64; 4];
    for digit in rows[0]["database_identity"].bytes() {
        let mut carry = u128::from(digit - b'0');
        for limb in limbs.iter_mut().rev() {
            let wide = u128::from(*limb) * 10 + carry;
            *limb = wide as u64;
            carry = wide >> 64;
        }
    }
    let hex: String = limbs.iter().map(|limb| format!("{limb:016x}")).collect();
    format!("0x{hex}")
}

fn identity(shard: &Standalone, database: &str) -> String {
    format!(r#"{{"__identity__":"{}"}}"#, identity_hex(shard, database))
}

fn confirmed(shard: &Standalone, database: &str) -> Option<String> {
    let rows = shard.query_database_rows(database, "SELECT confirmed FROM game_peer_shard");
    rows.first().map(|row| row["confirmed"].clone())
}

fn settled(shard: &Standalone, database: &str) -> bool {
    shard
        .query_database_rows(database, "SELECT id FROM game_peer_hello")
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn peer_shards_confirm_each_other_once_both_list_the_other() {
    let mut shard = Standalone::start_persistent("peer-shards");
    shard.publish_module();
    let first = shard.shard_name().to_owned();
    let second = format!("{first}-second");
    shard.publish_named_module_bytes(&second, module_bytes());
    for database in [&first, &second] {
        shard.assert_call_database(database, "claim_operator", &[]);
    }
    let (first_identity, second_identity) = (identity(&shard, &first), identity(&shard, &second));

    shard.assert_call_database(
        &first,
        "operator_add_peer_shard",
        &[&second_identity, r#""second""#],
    );
    assert!(
        poll_until(Duration::from_secs(20), || settled(&shard, &first)),
        "the first Shard's hello was never answered"
    );
    assert_eq!(
        confirmed(&shard, &first).as_deref(),
        Some("false"),
        "a Shard that does not list the caller refuses its hello"
    );

    shard.assert_call_database(
        &second,
        "operator_add_peer_shard",
        &[&first_identity, r#""first""#],
    );
    assert!(
        poll_until(Duration::from_secs(20), || {
            settled(&shard, &second)
                && confirmed(&shard, &first).as_deref() == Some("true")
                && confirmed(&shard, &second).as_deref() == Some("true")
        }),
        "both Shards should confirm once each lists the other: first {:?}, second {:?}",
        confirmed(&shard, &first),
        confirmed(&shard, &second),
    );
}

fn count(shard: &Standalone, database: &str, table: &str) -> usize {
    shard
        .query_database_rows(database, &format!("SELECT * FROM {table}"))
        .len()
}

// An invitation that the target refuses is resent. The resend stops once the Operator removes the
// target from `game_peer_shard`.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_guild_retry_stops_when_its_target_leaves_the_peer_shards() {
    let mut shard = Standalone::start_persistent("package-guild-retry-peer");
    shard.publish_module();
    let first = shard.shard_name().to_owned();
    let second = format!("{first}-second");
    shard.publish_named_module_bytes(&second, module_bytes());
    for database in [&first, &second] {
        shard.assert_call_database(database, "claim_operator", &[]);
    }
    // Only the first Shard lists the second, so the second refuses everything the first sends.
    shard.assert_call_database(
        &first,
        "operator_add_peer_shard",
        &[&identity(&shard, &second), r#""second""#],
    );

    shard.assert_call_database(
        &first,
        "debug_queue_package_guild_invitation",
        &[&identity(&shard, &second), "9", "1"],
    );
    assert!(
        poll_until(Duration::from_secs(20), || count(
            &shard,
            &first,
            "game_peer_call_retry"
        ) == 1),
        "the refused invitation was not scheduled for retry"
    );

    shard.assert_call_database(
        &first,
        "operator_remove_peer_shard",
        &[&identity(&shard, &second)],
    );
    assert!(
        poll_until(Duration::from_secs(20), || idle_calls(&shard, &first)),
        "the retry kept sending to a Shard that is no longer a Peer Shard"
    );
    stays_idle(&shard, &first, "the dropped retry was queued again");
}

// A Package Character creation result that the target refuses is resent. Once the Operator
// removes the target from `game_peer_shard`, the resend stops and the request settles as created.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_creation_retry_stops_and_settles_when_its_target_leaves_the_peer_shards() {
    let mut shard = Standalone::start_persistent("package-creation-retry-peer");
    shard.publish_module();
    let first = shard.shard_name().to_owned();
    let second = format!("{first}-second");
    shard.publish_named_module_bytes(&second, module_bytes());
    for database in [&first, &second] {
        shard.assert_call_database(database, "claim_operator", &[]);
    }
    // Only the first Shard lists the second, so the second refuses everything the first sends.
    shard.assert_call_database(
        &first,
        "operator_add_peer_shard",
        &[&identity(&shard, &second), r#""second""#],
    );

    shard.assert_call_database(
        &first,
        "debug_queue_package_creation_result",
        &[&identity(&shard, &second), "9"],
    );
    assert!(
        poll_until(Duration::from_secs(20), || count(
            &shard,
            &first,
            "game_peer_call_retry"
        ) == 1),
        "the refused creation result was not scheduled for retry"
    );
    let result = |shard: &Standalone| {
        shard.query_database_rows(&first, "SELECT result FROM game_package_character_request")[0]
            ["result"]
            .clone()
    };
    assert_eq!(result(&shard), "(pending = ())");

    shard.assert_call_database(
        &first,
        "operator_remove_peer_shard",
        &[&identity(&shard, &second)],
    );
    // The request settles in the transaction that drops its call.
    assert!(
        poll_until(Duration::from_secs(20), || result(&shard)
            == "(created = 9)"),
        "the request did not settle once its target left the Peer Shards"
    );
    assert!(
        idle_calls(&shard, &first),
        "the retry kept sending to a Shard that is no longer a Peer Shard"
    );
    stays_idle(&shard, &first, "the dropped retry was queued again");
}

fn text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

// Publishes two Shards where only the first lists the second, so the second refuses what the
// first sends.
fn shard_listing_a_refusing_peer(name: &str) -> (Standalone, String, String) {
    let mut shard = Standalone::start_persistent(name);
    shard.publish_module();
    let first = shard.shard_name().to_owned();
    let second = format!("{first}-second");
    shard.publish_named_module_bytes(&second, module_bytes());
    for database in [&first, &second] {
        shard.assert_call_database(database, "claim_operator", &[]);
    }
    shard.assert_call_database(
        &first,
        "operator_add_peer_shard",
        &[&identity(&shard, &second), r#""second""#],
    );
    (shard, first, second)
}

// `name` is what `operator_add_peer_shard` listed the Shard as.
fn is_listed(shard: &Standalone, database: &str, name: &str) -> bool {
    shard
        .query_database_rows(database, "SELECT name FROM game_peer_shard")
        .iter()
        .any(|row| row["name"].contains(name))
}

fn assert_removal_refused(shard: &Standalone, first: &str, removed: (&str, &str), pending: &str) {
    let (second, name) = removed;
    let output = shard.call_database(
        first,
        "operator_remove_peer_shard",
        &[&identity(shard, second)],
    );
    let output_text = text(&output);
    assert!(
        !output.status.success() && output_text.contains(pending),
        "removal should refuse with {pending}: {output_text}"
    );
    assert!(
        is_listed(shard, first, name),
        "the refused removal still removed the Peer Shard"
    );
}

// A send in flight when a retry table is cleared queues a new retry, so this retries until a
// removal lands while nothing is pending.
fn remove_once_settled(
    shard: &Standalone,
    first: &str,
    removed: (&str, &str),
    retry_tables: &[&str],
) {
    let (second, name) = removed;
    assert!(
        poll_until(Duration::from_secs(20), || {
            for table in retry_tables {
                shard.assert_call_database(
                    first,
                    "debug_clear_schedule",
                    &[&format!(r#""{table}""#)],
                );
            }
            shard
                .call_database(
                    first,
                    "operator_remove_peer_shard",
                    &[&identity(shard, second)],
                )
                .status
                .success()
        }),
        "the Peer Shard stayed listed after its work finished"
    );
    assert!(
        !is_listed(shard, first, name),
        "the Peer Shard is still listed"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pending_transfer_release_blocks_removing_its_peer_shard() {
    let (shard, first, second) = shard_listing_a_refusing_peer("transfer-removal-peer");
    shard.assert_call_database(
        &first,
        "debug_queue_native_transfer_release",
        &[&identity(&shard, &second), "9"],
    );
    // A release from before kind 13 resends as kind 13.
    assert!(
        poll_until(Duration::from_secs(20), || count(
            &shard,
            &first,
            "game_peer_call_retry"
        ) == 1),
        "the refused release was not scheduled for retry"
    );

    assert_removal_refused(&shard, &first, (&second, "second"), "1 Transfer message(s)");

    remove_once_settled(
        &shard,
        &first,
        (&second, "second"),
        &["game_peer_call_retry"],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pending_package_relocation_blocks_removing_its_peer_shard() {
    let (shard, first, second) = shard_listing_a_refusing_peer("relocation-removal-peer");
    shard.assert_call_database(
        &first,
        "debug_queue_package_relocation_release",
        &[&identity(&shard, &second), &identity(&shard, &second)],
    );
    assert!(
        poll_until(Duration::from_secs(20), || count(
            &shard,
            &first,
            "game_peer_call_retry"
        ) == 1),
        "the refused relocation release was not scheduled for retry"
    );

    assert_removal_refused(
        &shard,
        &first,
        (&second, "second"),
        "1 Package relocation message(s)",
    );

    remove_once_settled(
        &shard,
        &first,
        (&second, "second"),
        &["game_peer_call_retry"],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn work_toward_a_destination_blocks_removing_it_though_another_shard_receives_it() {
    let (mut shard, first, second) = shard_listing_a_refusing_peer("destination-removal-peer");
    let third = format!("{first}-third");
    shard.publish_named_module_bytes(&third, module_bytes());
    shard.assert_call_database(&third, "claim_operator", &[]);
    shard.assert_call_database(
        &first,
        "operator_add_peer_shard",
        &[&identity(&shard, &third), r#""third""#],
    );
    shard.assert_call_database(
        &first,
        "debug_queue_native_transfer_moved",
        &[&identity(&shard, &second), &identity(&shard, &third)],
    );
    shard.assert_call_database(
        &first,
        "debug_queue_package_relocation_release",
        &[&identity(&shard, &second), &identity(&shard, &third)],
    );
    assert!(
        poll_until(Duration::from_secs(20), || {
            count(&shard, &first, "game_peer_call_retry") == 2
        }),
        "the refused messages were not scheduled for retry"
    );

    assert_removal_refused(
        &shard,
        &first,
        (&third, "third"),
        "1 Transfer message(s), 1 Package relocation message(s)",
    );

    remove_once_settled(&shard, &first, (&third, "third"), &["game_peer_call_retry"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transfer_arriving_from_a_peer_shard_blocks_removing_it() {
    let (shard, first, second) = shard_listing_a_refusing_peer("transfer-arrival-removal-peer");
    shard.assert_call_database(
        &first,
        "debug_insert_native_transfer_arrival",
        &[&identity(&shard, &second), "7"],
    );

    assert_removal_refused(&shard, &first, (&second, "second"), "1 Transfer arrival(s)");

    shard.assert_sql_database(
        &first,
        "DELETE FROM game_native_handoff WHERE transfer_id = 7",
    );
    shard.assert_sql_database(&first, "DELETE FROM game_transfer_in WHERE transfer_id = 7");
    remove_once_settled(&shard, &first, (&second, "second"), &[]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_relocation_arriving_from_a_peer_shard_blocks_removing_it() {
    let (shard, first, second) = shard_listing_a_refusing_peer("relocation-arrival-removal-peer");
    shard.assert_call_database(
        &first,
        "debug_insert_package_arrival",
        &[&identity(&shard, &second), "7"],
    );

    assert_removal_refused(
        &shard,
        &first,
        (&second, "second"),
        "1 Package relocation arrival(s)",
    );

    shard.assert_sql_database(&first, "DELETE FROM game_package_arrival WHERE id = 7");
    remove_once_settled(&shard, &first, (&second, "second"), &[]);
}

// Publishes two Shards that list each other, so each runs what the other sends.
fn mutual_peer_shards(name: &str) -> (Standalone, String, String) {
    let (shard, first, second) = shard_listing_a_refusing_peer(name);
    list_first_on_second(&shard, &first, &second);
    (shard, first, second)
}

fn list_first_on_second(shard: &Standalone, first: &str, second: &str) {
    shard.assert_call_database(
        second,
        "operator_add_peer_shard",
        &[&identity(shard, first), r#""first""#],
    );
}

// Retry, call, retry: a call that moves between the tables during the reads is still seen.
fn idle_calls(shard: &Standalone, database: &str) -> bool {
    count(shard, database, "game_peer_call_retry") == 0
        && count(shard, database, "game_peer_call") == 0
        && count(shard, database, "game_peer_call_retry") == 0
}

// A retry row can fire and be replaced between reading its id and abandoning it.
fn abandon_waiting(shard: &Standalone, database: &str) -> (String, std::process::Output) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(id) = retry_ids(shard, database).into_iter().next() {
            let output = shard.call_database(database, "operator_abandon_peer_call", &[&id]);
            if output.status.success()
                || !text(&output).contains("no Peer Call waits to resend with this id")
            {
                return (id, output);
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no call waited to resend"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stays_idle(shard: &Standalone, database: &str, failure: &str) {
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(250));
        assert!(idle_calls(shard, database), "{failure}");
    }
}

// The second Shard answers every Peer Call as Undelivered, as a Shard on an older Module does.
fn start_outage(shard: &Standalone, second: &str) {
    shard.assert_call_database(second, "debug_set_peer_call_outage", &["true"]);
}

fn creation_result(shard: &Standalone, database: &str) -> String {
    shard.query_database_rows(
        database,
        "SELECT result FROM game_package_character_request",
    )[0]["result"]
        .clone()
}

fn settles_refused(shard: &Standalone, database: &str, reason: &str) {
    assert!(
        poll_until(Duration::from_secs(30), || creation_result(shard, database)
            != "(pending = ())"),
        "the Package Character request never settled"
    );
    let result = creation_result(shard, database);
    assert!(
        result.contains("refused") && result.contains(reason) && !result.contains("peer_refusal"),
        "the request should settle as refused because {reason}: {result}"
    );
}

fn retry_ids(shard: &Standalone, database: &str) -> Vec<String> {
    shard
        .query_database_rows(database, "SELECT id FROM game_peer_call_retry")
        .into_iter()
        .map(|row| row["id"].clone())
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_undelivered_request_resends_with_backoff_and_is_refused_once_its_target_leaves() {
    let (shard, first, second) = mutual_peer_shards("peer-call-backoff");
    start_outage(&shard, &second);
    shard.assert_call_database(
        &first,
        "debug_queue_package_creation_request",
        &[&identity(&shard, &second)],
    );

    // Each failed send queues one retry row; record when each one first appears.
    let mut retries: Vec<(String, Instant)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while retries.len() < 4 && Instant::now() < deadline {
        for id in retry_ids(&shard, &first) {
            if !retries.iter().any(|(seen, _)| *seen == id) {
                retries.push((id, Instant::now()));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        retries.len(),
        4,
        "the undelivered request was not resent three times"
    );
    // The resends wait 1, 2 and 4 seconds; a fixed one-second wait would return within about 1 s.
    let third_wait = retries[3].1 - retries[2].1;
    assert!(
        third_wait >= Duration::from_secs(3),
        "the third resend waited only {third_wait:?}"
    );
    assert_eq!(creation_result(&shard, &first), "(pending = ())");

    shard.assert_call_database(
        &first,
        "operator_remove_peer_shard",
        &[&identity(&shard, &second)],
    );
    settles_refused(&shard, &first, "never ran the request");
    assert!(
        idle_calls(&shard, &first),
        "the abandoned request kept a call"
    );
    stays_idle(&shard, &first, "the abandoned request was queued again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_peer_call_settles_through_its_kind_without_resending() {
    let (shard, first, second) = mutual_peer_shards("peer-call-refusal");
    // As the first Shard's Realm Shard, the second runs the request until its name Gate refuses:
    // the first Shard never reported its Character names.
    shard.assert_call_database(
        &second,
        "operator_set_shard_role",
        &[&format!(
            r#"{{"some":{{"realm":{}}}}}"#,
            identity(&shard, &first)
        )],
    );
    shard.assert_call_database(
        &first,
        "debug_queue_package_creation_request",
        &[&identity(&shard, &second)],
    );
    settles_refused(&shard, &first, "names have not been reported");
    assert_eq!(
        count(&shard, &second, "game_package_account"),
        0,
        "the refused request kept the Package Account it created"
    );
    stays_idle(&shard, &first, "the refused call was resent");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_operator_abandons_a_waiting_call_unless_its_kind_resends_until_it_lands() {
    let (shard, first, second) = mutual_peer_shards("peer-call-abandon");
    start_outage(&shard, &second);
    let abandon = |id: &str| shard.call_database(&first, "operator_abandon_peer_call", &[id]);

    shard.assert_call_database(
        &first,
        "debug_queue_package_relocation_release",
        &[&identity(&shard, &second), &identity(&shard, &second)],
    );
    assert!(
        poll_until(Duration::from_secs(20), || retry_ids(&shard, &first).len()
            == 1),
        "the undelivered release was not scheduled to resend"
    );
    let (_, output) = abandon_waiting(&shard, &first);
    assert!(
        !output.status.success() && text(&output).contains("resends until it lands"),
        "abandoning a relocation release should refuse: {}",
        text(&output)
    );
    // A send in flight when the retry is cleared queues a new retry, so clear until none is.
    assert!(
        poll_until(Duration::from_secs(20), || {
            shard.assert_call_database(
                &first,
                "debug_clear_schedule",
                &[r#""game_peer_call_retry""#],
            );
            idle_calls(&shard, &first)
        }),
        "the release kept resending after its retry was cleared"
    );

    shard.assert_call_database(
        &first,
        "debug_queue_package_creation_request",
        &[&identity(&shard, &second)],
    );
    assert!(
        poll_until(Duration::from_secs(20), || retry_ids(&shard, &first).len()
            == 1),
        "the undelivered request was not scheduled to resend"
    );
    let (request, output) = abandon_waiting(&shard, &first);
    assert!(
        output.status.success(),
        "the waiting request was not abandoned: {}",
        text(&output)
    );
    settles_refused(&shard, &first, "never ran the request");
    assert!(
        !abandon(&request).status.success(),
        "abandoning a call that no longer waits should refuse"
    );
    stays_idle(&shard, &first, "the abandoned request was resent");
}

// A live Package Character on `first`, a World Shard of a Realm Shard that never answers.
fn package_mover(shard: &Standalone, first: &str) -> String {
    for (reducer, args) in [
        ("install_guid_range", vec!["0"]),
        ("debug_seed_scenario_fixtures", vec![]),
        (
            "debug_create_package_character",
            vec![r#""fixture.relocation""#, r#""Mover""#, "1", "1"],
        ),
    ] {
        shard.assert_call_database(first, reducer, &args);
    }
    let guid = shard.query_database_rows(
        first,
        "SELECT guid FROM game_character WHERE name = 'Mover'",
    )[0]["guid"]
        .clone();
    shard.assert_call_database(first, "debug_spawn_player_entity", &[&guid]);
    let realm = format!(r#"{{"__identity__":"0x{}"}}"#, "11".repeat(32));
    shard.assert_call_database(first, "operator_add_peer_shard", &[&realm, r#""realm""#]);
    shard.assert_call_database(
        first,
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm}}}}}"#)],
    );
    guid
}

// Kind 13 carries Package relocation, kind 3 its rows from before; calls to the Realm Shard that
// never answers do not count. A call moves from `game_peer_call` to its retry table between two
// reads, so each look reads the retry table on both sides, and two looks in a row find nothing.
fn no_relocation_calls(shard: &Standalone, database: &str) -> bool {
    let look = || {
        count(shard, database, "game_peer_call_retry") == 0
            && shard
                .query_database_rows(
                    database,
                    "SELECT id FROM game_peer_call WHERE kind = 13 OR kind = 3",
                )
                .is_empty()
            && count(shard, database, "game_peer_call_retry") == 0
    };
    look() && look()
}

fn relocation_result(shard: &Standalone, database: &str) -> String {
    shard.query_database_rows(database, "SELECT result FROM game_package_relocation")[0]["result"]
        .clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_relocation_too_large_to_send_is_refused_and_a_smaller_one_still_reaches_its_target() {
    // A command-line argument holds at most 128 KiB, so ten letters carry the Character past 1 MiB.
    const LETTERS: usize = 10;
    const LETTER_BYTES: usize = 120 * 1024;
    let (shard, first, second) = mutual_peer_shards("peer-call-oversized-import");
    let guid = package_mover(&shard, &first);
    let body = format!("\"{}\"", "b".repeat(LETTER_BYTES));
    for _ in 0..LETTERS {
        shard.assert_call_database(
            &first,
            "debug_seed_mail",
            &[&guid, "0", r#""Heavy""#, &body, "0"],
        );
    }
    let target = identity(&shard, &second);

    shard.assert_call_database(&first, "debug_begin_package_relocation", &[&target, &guid]);
    let result = relocation_result(&shard, &first);
    assert!(
        result.contains("refused") && result.contains("bytes allowed between Shards"),
        "the oversized relocation should settle refused with its size: {result}"
    );
    let entity = format!("SELECT guid FROM game_world_entity WHERE guid = {guid}");
    assert_eq!(
        shard.query_database_rows(&first, &entity).len(),
        1,
        "the Character left its source"
    );
    assert_eq!(
        count(&shard, &first, "game_transfer_out"),
        0,
        "the Escrow stayed"
    );
    assert!(
        no_relocation_calls(&shard, &first),
        "the oversized Import was queued"
    );

    shard.assert_sql_database(
        &first,
        &format!("DELETE FROM game_mail WHERE recipient_guid = {guid}"),
    );
    shard.assert_sql_database(&first, "DELETE FROM game_package_relocation");
    shard.assert_call_database(&first, "debug_begin_package_relocation", &[&target, &guid]);
    assert!(
        poll_until(Duration::from_secs(20), || no_relocation_calls(
            &shard, &first
        ) && relocation_result(
            &shard, &first
        ) != "(pending = ())"),
        "the smaller Import never reached its target on the same lane"
    );
    let result = relocation_result(&shard, &first);
    assert!(
        !result.contains("allowed between Shards"),
        "the smaller relocation was refused for its size: {result}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_abandoned_import_restores_its_character_on_the_source_and_settles_refused() {
    let (shard, first, second) = mutual_peer_shards("peer-call-abandon-import");
    let guid = package_mover(&shard, &first);
    start_outage(&shard, &second);

    shard.assert_call_database(
        &first,
        "debug_begin_package_relocation",
        &[&identity(&shard, &second), &guid],
    );
    let entity = format!("SELECT guid FROM game_world_entity WHERE guid = {guid}");
    assert!(
        shard.query_database_rows(&first, &entity).is_empty(),
        "the Transfer did not freeze the Character"
    );
    assert!(
        poll_until(Duration::from_secs(20), || retry_ids(&shard, &first).len()
            == 1),
        "the undelivered import was not scheduled to resend"
    );
    let import = retry_ids(&shard, &first).remove(0);
    shard.assert_call_database(&first, "operator_abandon_peer_call", &[&import]);

    let result = shard.query_database_rows(&first, "SELECT result FROM game_package_relocation")[0]
        ["result"]
        .clone();
    assert!(
        result.contains("refused") && result.contains("never ran the import"),
        "the abandoned relocation should settle as refused: {result}"
    );
    assert_eq!(
        shard.query_database_rows(&first, &entity).len(),
        1,
        "the Character is not live again on its source"
    );
    assert_eq!(
        count(&shard, &first, "game_transfer_out"),
        0,
        "the Escrow stayed"
    );
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(250));
        assert!(
            no_relocation_calls(&shard, &first),
            "the abandoned import was resent"
        );
    }
}

// Kind 2 carries a Package guild message. This one clears guid 9's invitation at `revision`:
// variant 1 (Invitation), guid and revision as u64 LE, then variant 1 (`none`) of the Option.
fn cleared_invitation(revision: u64) -> Vec<u8> {
    let mut payload = vec![1];
    payload.extend(9u64.to_le_bytes());
    payload.extend(revision.to_le_bytes());
    payload.push(1);
    payload
}

fn invitation_revision(shard: &Standalone, database: &str) -> Option<String> {
    shard
        .query_database_rows(
            database,
            "SELECT revision FROM game_package_guild_invitation",
        )
        .first()
        .map(|row| row["revision"].clone())
}

fn make_second_a_world_of_first(shard: &Standalone, first: &str, second: &str) {
    shard.assert_call_database(
        second,
        "operator_set_shard_role",
        &[&format!(
            r#"{{"some":{{"world":{}}}}}"#,
            identity(shard, first)
        )],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_peer_call_its_target_cannot_decode_or_name_is_undelivered_and_resends() {
    let (shard, first, second) = mutual_peer_shards("peer-call-undecodable");
    make_second_a_world_of_first(&shard, &first, &second);
    let send = |kind: u16, payload: Vec<u8>| {
        shard.assert_call_database(
            &first,
            "debug_queue_peer_call",
            &[
                &identity(&shard, &second),
                &kind.to_string(),
                &format!("{payload:?}"),
            ],
        );
    };

    send(u16::MAX, Vec::new());
    let mut longer = cleared_invitation(5);
    longer.push(0);
    send(2, longer);
    assert!(
        poll_until(Duration::from_secs(20), || retry_ids(&shard, &first).len()
            == 2),
        "the unknown kind and the undecodable payload were not both scheduled to resend"
    );
    assert_eq!(
        invitation_revision(&shard, &second),
        None,
        "the target applied an invitation it could not decode"
    );

    send(2, cleared_invitation(5));
    assert!(
        poll_until(Duration::from_secs(20), || invitation_revision(
            &shard, &second
        )
        .as_deref()
            == Some("5")),
        "the same invitation without the extra byte did not commit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rows_queued_before_the_channel_settle_and_resend_through_it() {
    let (shard, first, second) = shard_listing_a_refusing_peer("peer-call-before-channel");
    let queue = |revision: u64, retry: bool| {
        shard.assert_call_database(
            &first,
            "debug_queue_peer_call_before_channel",
            &[
                &identity(&shard, &second),
                "2",
                &format!("{:?}", cleared_invitation(revision)),
                &retry.to_string(),
            ],
        );
    };

    // The second Shard's kept receiver refuses an outbox row from before the channel.
    queue(5, false);
    assert!(
        poll_until(Duration::from_secs(20), || {
            count(&shard, &first, "game_package_guild_delivery") == 0
                && retry_ids(&shard, &first).len() == 1
        }),
        "the refused invitation did not move to the channel's retry table"
    );
    assert_eq!(count(&shard, &first, "game_package_guild_retry"), 0);

    list_first_on_second(&shard, &first, &second);
    make_second_a_world_of_first(&shard, &first, &second);
    assert!(
        poll_until(Duration::from_secs(30), || invitation_revision(
            &shard, &second
        )
        .as_deref()
            == Some("5")),
        "the invitation's resend through the channel did not land"
    );

    queue(7, true);
    assert!(
        poll_until(Duration::from_secs(20), || invitation_revision(
            &shard, &second
        )
        .as_deref()
            == Some("7")),
        "a retry row from before the channel did not resend through it"
    );
    assert_eq!(count(&shard, &first, "game_package_guild_retry"), 0);
    assert!(
        poll_until(Duration::from_secs(20), || idle_calls(&shard, &first)),
        "a delivered invitation left a call behind"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_its_realm_shard_drops_a_world_shards_unsent_character_facts() {
    let (shard, first, second) = mutual_peer_shards("fact-report-removed");
    make_second_a_world_of_first(&shard, &first, &second);
    shard.assert_call_database(
        &second,
        "debug_report_character_facts",
        &["8100", "3", r#""Unsent""#, "0", "0"],
    );
    assert_eq!(count(&shard, &second, "game_character_fact_report"), 3);
    shard.assert_call_database(
        &second,
        "operator_remove_peer_shard",
        &[&identity(&shard, &first)],
    );
    for table in [
        "game_character_fact_report",
        "game_peer_report_key",
        "game_peer_report_due",
    ] {
        assert_eq!(
            count(&shard, &second, table),
            0,
            "{table} kept rows for the removed Realm Shard"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_too_large_for_its_destination_shard_is_refused_before_anything_changes() {
    // Eight letters bring the Character to about 1,000,000 bytes: under the 1 MiB Message Ceiling
    // but inside the 64 KiB a Transfer keeps free when it measures.
    const LETTERS: usize = 8;
    const LETTER_BYTES: usize = 124_000;
    let (shard, first, second) = mutual_peer_shards("transfer-ceiling-request");
    for (reducer, args) in [
        ("install_guid_range", vec!["0"]),
        ("debug_seed_scenario_fixtures", vec![]),
        (
            "create_character",
            vec!["1", r#""Other""#, "1", "1", "0", "0", "0", "0", "0", "0"],
        ),
    ] {
        shard.assert_call_database(&first, reducer, &args);
    }
    let realm = format!(r#"{{"__identity__":"0x{}"}}"#, "11".repeat(32));
    shard.assert_call_database(&first, "operator_add_peer_shard", &[&realm, r#""realm""#]);
    shard.assert_call_database(
        &first,
        "operator_set_shard_role",
        &[&format!(r#"{{"some":{{"world":{realm}}}}}"#)],
    );
    shard.assert_call_database(
        &first,
        "operator_set_map_owner",
        &["0", &identity(&shard, &first)],
    );
    shard.assert_call_database(
        &first,
        "operator_set_map_owner",
        &["1", &identity(&shard, &second)],
    );
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", serde_json::json!([42]))
        .unwrap();
    wire.call("debug_native_enter_world", serde_json::json!([1]))
        .unwrap();
    let other = shard.query_database_rows(
        &first,
        "SELECT guid FROM game_character WHERE name = 'Other'",
    )[0]["guid"]
        .clone();
    let in_combat = lyracore_shared::constants::unit_flags::IN_COMBAT;
    shard.assert_sql_database(
        &first,
        &format!("UPDATE game_world_entity SET unit_flags = {in_combat} WHERE guid = 1"),
    );
    shard.assert_call_database(
        &first,
        "debug_stage_meeting_stone_group",
        &["1", &format!("[{other}]"), "false"],
    );
    let body = format!("\"{}\"", "b".repeat(LETTER_BYTES));
    for _ in 0..LETTERS {
        shard.assert_call_database(
            &first,
            "debug_seed_mail",
            &["1", "0", r#""Heavy""#, &body, "0"],
        );
    }
    let state = || {
        [
            "SELECT map_id FROM game_world_entity WHERE guid = 1".to_string(),
            format!(
                "SELECT guid FROM game_world_entity WHERE guid = 1 AND unit_flags = {in_combat}"
            ),
            "SELECT character_guid FROM game_group_member".to_string(),
            "SELECT transfer_id FROM game_transfer_out".to_string(),
            "SELECT id FROM game_peer_call WHERE kind = 13".to_string(),
        ]
        .map(|query| shard.query_database_rows(&first, &query).len())
    };
    let before = state();
    assert_eq!(
        before,
        [1, 1, 2, 0, 0],
        "the Character is in world, in combat and in a Group"
    );
    let toward_second = ["1", "1", "0", "0", "0", "0"];

    // The first size measurement sends the notice. Exercise the native
    // summon before the operator request can populate the measurement cache.
    shard.assert_call_database(
        &first,
        "debug_offer_summon",
        &["1", &other, "1", "0", "0", "0", "0"],
    );
    let summoner: u64 = other.parse().unwrap();
    let mut accept = || {
        wire.call(
            "native_world_receive",
            serde_json::json!([0x2acu32, summoner.to_le_bytes().to_vec()]),
        )
        .unwrap()
    };
    assert!(
        accept().packets().is_empty(),
        "combat refuses the summon silently"
    );
    assert_eq!(count(&shard, &first, "game_summon_offer"), 1);
    assert_eq!(count(&shard, &first, "game_native_player"), 1);
    shard.assert_sql_database(
        &first,
        "UPDATE game_world_entity SET unit_flags = 0 WHERE guid = 1",
    );
    let refused = accept();
    assert!(
        refused
            .packets()
            .iter()
            .any(|packet| packet.opcode == Some(150)
                && String::from_utf8_lossy(&packet.body).contains("Unable to travel there")),
        "a summon too large to accept answers with the system message"
    );
    assert_eq!(
        count(&shard, &first, "game_summon_offer"),
        0,
        "accepting spends the offer"
    );
    assert_eq!(count(&shard, &first, "game_native_player"), 1);

    shard.assert_sql_database(
        &first,
        &format!("UPDATE game_world_entity SET unit_flags = {in_combat} WHERE guid = 1"),
    );
    let refused = shard.call_database(&first, "debug_teleport", &toward_second);

    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(
        !refused.status.success() && text.contains("too large to move"),
        "the teleport should be refused for its size: {text}"
    );
    assert_eq!(
        state(),
        before,
        "the refused teleport changed the Character"
    );

    shard.assert_call_database(&first, "operator_delete_oldest_mail", &["1", "1", "false"]);
    assert_eq!(count(&shard, &first, "game_mail"), LETTERS - 1);
    shard.assert_call_database(&first, "debug_teleport", &toward_second);
    assert!(
        shard
            .query_database_rows(&first, "SELECT guid FROM game_world_entity WHERE guid = 1")
            .is_empty(),
        "the World Port toward the other Shard did not begin"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transfer_departure_toward_a_peer_shard_blocks_removing_it() {
    let (shard, first, second) = mutual_peer_shards("peer-shards-departure");
    let guid = package_mover(&shard, &first);
    shard.assert_call_database(
        &first,
        "debug_set_transfer_fault",
        &[r#"{"loseImport":[]}"#, "true"],
    );
    shard.assert_call_database(
        &first,
        "debug_begin_package_relocation",
        &[&identity(&shard, &second), &guid],
    );
    assert!(
        no_relocation_calls(&shard, &first),
        "the lost Import was queued"
    );

    assert_removal_refused(
        &shard,
        &first,
        (&second, "second"),
        "1 Transfer departure(s)",
    );
}
