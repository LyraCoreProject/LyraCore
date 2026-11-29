mod support;

use support::{module_bytes_with_features, schema_section, MigrationPolicy, Standalone};

const EMPTY: &str = "game_table_removal_empty";
const HELD: &str = "game_table_removal_held";
const SCHEDULE: &str = "game_table_removal_schedule";

fn tables(shard: &Standalone) -> Vec<String> {
    schema_section(&shard.describe(), "Tables")
        .as_array()
        .expect("Module tables")
        .iter()
        .map(|table| {
            table["source_name"]
                .as_str()
                .expect("table name")
                .to_owned()
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI"]
fn only_a_client_breaking_publish_drops_undeclared_tables_and_only_while_they_are_empty() {
    let declaring = module_bytes_with_features("debug_reducers,table_removal_fixture");
    let undeclaring = module_bytes_with_features("debug_reducers");
    let mut shard = Standalone::start("table-removal");
    shard.publish_module_bytes(&declaring);
    shard.assert_call("claim_operator", &[]);
    let operator = shard.query_rows("SELECT * FROM game_operator");
    let schema = shard.describe();

    let refusal = shard
        .try_publish_module_bytes(&undeclaring, MigrationPolicy::Compatible)
        .expect_err("dropping a table disconnects every client, which Compatible refuses");
    assert!(refusal.contains("client-breaking change"), "{refusal}");
    assert_eq!(
        shard.describe(),
        schema,
        "a refused publish changes nothing"
    );

    shard.insert_row(HELD, &[("id", &7)]);
    let held = shard.query_rows(&format!("SELECT * FROM {HELD}"));
    let refusal = shard
        .try_publish_module_bytes(&undeclaring, MigrationPolicy::BreakClients)
        .expect_err("a removed table that holds a row must abort the publish");
    assert!(refusal.contains("table contains data"), "{refusal}");
    assert_eq!(
        shard.describe(),
        schema,
        "an aborted publish changes nothing"
    );
    assert_eq!(shard.query_rows(&format!("SELECT * FROM {HELD}")), held);
    assert_eq!(shard.query_rows("SELECT * FROM game_operator"), operator);

    shard.assert_sql(&format!("DELETE FROM {HELD} WHERE id = 7"));
    shard.publish_module_bytes(&undeclaring);
    let remaining = tables(&shard);
    for removed in [EMPTY, HELD, SCHEDULE] {
        assert!(!remaining.iter().any(|name| name == removed), "{removed}");
    }
    assert_eq!(shard.query_rows("SELECT * FROM game_operator"), operator);
}
