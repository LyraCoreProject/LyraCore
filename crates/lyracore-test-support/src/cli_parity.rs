use super::*;

fn cli(shard: &Standalone, args: &[&str]) -> Output {
    shard
        .command()
        .args(args)
        .output()
        .expect("failed to run the CLI")
}

fn same(direct: &Output, cli: &Output) -> bool {
    direct.status.code() == cli.status.code()
        && direct.stdout == cli.stdout
        && direct.stderr == cli.stderr
}

fn assert_same(direct: Option<Output>, cli: &Output, what: &str) {
    let direct = direct.unwrap_or_else(|| panic!("{what} was left to the CLI"));
    assert!(
        same(&direct, cli),
        "{what}\ndirect:\n{}\nCLI:\n{}",
        describe(&direct),
        describe(cli)
    );
}

#[test]
#[ignore = "starts a SpacetimeDB node and publishes the Module"]
fn direct_requests_print_what_the_cli_prints() {
    let mut shard = Standalone::start("cli-parity");
    shard.publish_module();
    let token = shard.owner_token();
    let token = Some(token.as_str());
    let database = shard.database.clone();
    let server = shard.server.clone();
    let sql = |query: &str| {
        cli(
            &shard,
            &["sql", "-s", &server, "--format", "text", &database, query],
        )
    };
    let call = |reducer: &str, args: &[&str]| {
        let mut command = vec!["call", "-s", &server, &database, reducer, "--"];
        command.extend_from_slice(args);
        cli(&shard, &command)
    };

    let schema = shard.describe();
    let tables: Vec<&str> = schema_section(&schema, "Tables")
        .as_array()
        .expect("Module definition tables")
        .iter()
        .map(|table| table["source_name"].as_str().expect("table name"))
        .collect();
    assert!(tables.len() > 100, "the Module's tables are missing");
    let queries = tables
        .iter()
        .map(|table| format!("SELECT * FROM {table}"))
        .chain(["SELECT database_identity FROM st_module".to_owned()]);
    for query in queries {
        // A schedule can change a row between the two reads, so a difference gets fresh reads.
        let matched = (0..5).any(|_| {
            let direct = shard
                .sql_directly(&database, &query, token)
                .unwrap_or_else(|| panic!("{query} was left to the CLI"));
            same(&direct, &sql(&query))
        });
        assert!(matched, "{query} differs from the CLI");
    }

    // A repeated INSERT of the same row and a repeated DELETE succeed, so both paths write.
    for query in [
        "SELECT * FROM no_such_table",
        "SELEC 1",
        "INSERT INTO game_area_aura_source (aura_id) VALUES (7)",
        "DELETE FROM game_area_aura_source WHERE aura_id = 7",
    ] {
        let direct = shard.sql_directly(&database, query, token);
        assert_same(direct, &sql(query), query);
    }

    let anonymous = |query: &str| {
        cli(
            &shard,
            &[
                "sql",
                "-s",
                &server,
                "--anonymous",
                "--format",
                "text",
                &database,
                query,
            ],
        )
    };
    for query in ["SELECT * FROM game_area", "SELECT * FROM game_account"] {
        let direct = shard.sql_directly(&database, query, None);
        assert_same(direct, &anonymous(query), query);
    }

    for (reducer, args) in [
        ("debug_clear_schedule", ["\"game_duel_schedule\""]),
        ("debug_clear_schedule", ["\"no_such_table\""]),
        ("debug_clear_schedule", ["no_such_table"]),
    ] {
        let direct = shard.call_directly(&database, reducer, &args, token);
        assert_same(direct, &call(reducer, &args), reducer);
    }
    let direct = shard.call_directly(&database, "debug_clear_schedule", &["\"x\""], None);
    let expected = cli(
        &shard,
        &[
            "call",
            "-s",
            &server,
            "--anonymous",
            &database,
            "debug_clear_schedule",
            "\"x\"",
        ],
    );
    assert_same(direct, &expected, "an anonymous call");

    for (reducer, args) in [("no_such_reducer", &[][..]), ("debug_clear_schedule", &[])] {
        assert!(
            shard
                .call_directly(&database, reducer, args, token)
                .is_none(),
            "{reducer} with {args:?} is refused before it runs, and the CLI words that refusal"
        );
    }
}
