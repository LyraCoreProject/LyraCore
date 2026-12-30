mod support;

use support::{module_bytes_with_features, MigrationPolicy, Standalone};

const PACKAGE: &str = "test_fixture";
const PACKAGE_WITH_HYPHEN: &str = "test-fixture";

fn arg(value: &str) -> String {
    serde_json::to_string(value).expect("a string encodes as JSON")
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn count(shard: &Standalone, query: &str) -> usize {
    shard.query_rows(query).len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn teardown_leaves_a_package_character_dormant_and_forgets_the_package_config() {
    let shard = stage("package-teardown-dormant");
    shard.assert_call(
        "debug_create_package_character",
        &[&arg(PACKAGE), &arg("Sleeper"), "1", "1"],
    );
    let character =
        shard.query_rows("SELECT guid, account_id FROM game_character WHERE name = 'Sleeper'");
    let guid = character[0]["guid"].clone();
    let account_id = character[0]["account_id"].clone();
    shard.assert_call("debug_spawn_player_entity", &[&guid]);
    shard.assert_call("debug_set_sessionless_action_consent", &[&guid, "true"]);
    shard.assert_call(
        "debug_emit_sessionless_group_intent",
        &[&guid, "1", "false"],
    );
    shard.assert_call(
        "set_package_config",
        &[&arg(PACKAGE), &arg("greeting"), &arg("hello"), "true"],
    );

    let owned = [
        ("live entity", format!("SELECT guid FROM game_world_entity WHERE guid = {guid}")),
        (
            "Sessionless Action Consent",
            format!("SELECT character_guid FROM game_sessionless_action_consent WHERE character_guid = {guid}"),
        ),
        (
            "Package Config",
            format!("SELECT id FROM game_package_config WHERE package_name = '{PACKAGE}'"),
        ),
    ];
    for (what, query) in &owned {
        assert_eq!(
            count(&shard, query),
            1,
            "the fixture did not create the {what}"
        );
    }

    shard.assert_call(
        "debug_request_package_character",
        &[&arg(PACKAGE), &arg("Unread"), "1", "1"],
    );
    assert_eq!(
        count(&shard, "SELECT id FROM game_package_character_request"),
        1
    );
    shard.assert_call("teardown_package", &[&arg(PACKAGE_WITH_HYPHEN)]);
    assert_eq!(
        count(&shard, "SELECT id FROM game_package_character_request"),
        0
    );

    for (what, query) in &owned {
        assert_eq!(count(&shard, query), 0, "teardown left the {what}");
    }
    let dormant = shard.query_rows(&format!(
        "SELECT online FROM game_character WHERE guid = {guid}"
    ));
    assert_eq!(dormant.len(), 1, "teardown deleted the Character");
    assert_eq!(dormant[0]["online"], "false");
    assert_eq!(
        count(
            &shard,
            &format!("SELECT id FROM game_account WHERE id = {account_id}")
        ),
        1,
        "teardown deleted the Package-owned Account"
    );
    assert_eq!(
        count(
            &shard,
            &format!(
                "SELECT package_name FROM game_package_teardown WHERE package_name = '{PACKAGE}'"
            )
        ),
        1,
        "teardown did not record the Package"
    );

    shard.assert_call("teardown_package", &[&arg(PACKAGE)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn teardown_refuses_a_package_this_build_does_not_compile() {
    let shard = stage("package-teardown-unknown");
    let output = shard.call("teardown_package", &[&arg("not-installed")]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success(),
        "an unknown Package was torn down: {text}"
    );
    assert!(text.contains("not a Package this build compiles"), "{text}");
    assert_eq!(
        count(&shard, "SELECT package_name FROM game_package_teardown"),
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_publish_without_a_package_needs_its_teardown_and_keeps_the_other_rows() {
    const TABLES: [&str; 3] = [
        "pkg_test_fixture_log",
        "pkg_test_fixture_timer",
        "pkg_test_fixture_message",
    ];
    let without = module_bytes_with_features("debug_reducers");
    let mut shard = Standalone::start("package-teardown-publish");
    shard.publish_module_bytes(without);
    shard.assert_call("claim_operator", &[]);
    shard.publish_module();
    shard.assert_call("test_fixture_fill", &[]);
    let rows =
        |shard: &Standalone| TABLES.map(|table| count(shard, &format!("SELECT * FROM {table}")));
    let operator = shard.query_rows("SELECT * FROM game_operator");

    let refusal = shard
        .try_publish_module_bytes(without, MigrationPolicy::BreakClients)
        .expect_err("the rows of the Package must stop the publish");
    assert!(
        TABLES.iter().any(|table| refusal.contains(table)),
        "{refusal}"
    );
    assert_eq!(rows(&shard), [1, 1, 0]);

    shard.assert_call("teardown_package", &[&arg(PACKAGE)]);
    assert_eq!(rows(&shard), [0, 0, 0]);
    shard.publish_module_bytes(without);
    for table in TABLES {
        let left = format!("SELECT table_id FROM st_table WHERE table_name = '{table}'");
        assert_eq!(count(&shard, &left), 0, "the publish kept {table}");
    }
    assert_eq!(shard.query_rows("SELECT * FROM game_operator"), operator);

    shard.publish_module();
    shard.assert_call("test_fixture_fill", &[]);
    assert_eq!(rows(&shard), [1, 1, 0]);
}
