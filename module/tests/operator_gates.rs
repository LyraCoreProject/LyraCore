mod support;

use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use support::{module_bytes, schema_section, Standalone};

const OPEN: &[&str] = &["claim_operator"];

const GATE_REFUSALS: &[&str] = &[
    "operator only",
    "loot:boundary_operator_rejected",
    "caller is not a Peer Shard",
];

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn every_operator_reducer_refuses_an_anonymous_caller() {
    let mut shard = Standalone::start_for_strangers("operator-gates");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);

    for (name, args) in [
        (
            "debug_bench_los",
            &["0", "0", "0", "1", "1", "257", "1", "false"][..],
        ),
        (
            "debug_bench_collision_gate",
            &["0", "0", "0", "1", "1", "257", "1"][..],
        ),
    ] {
        assert_refused(&shard.call(name, args), "1 to 256 directions");
    }

    let gated = operator_reducers(&shard.describe());
    for known in [
        "debug_grant_item",
        "debug_delete_character",
        "debug_bench_los",
        "gw_player_login",
        "realm_mail_send",
        "set_realm_address",
        "begin_transfer",
    ] {
        assert!(
            gated.iter().any(|(name, _)| name == known),
            "{known} is missing from the gated set"
        );
    }
    assert!(gated.iter().all(|(name, _)| name != "claim_operator"));
    let claim = shard.call_anonymous("claim_operator", &[]);
    let claim_text = output_text(&claim);
    assert!(
        !claim.status.success() && claim_text.contains("operator already claimed"),
        "an open reducer answers an anonymous caller itself: {claim_text}"
    );

    let open: Vec<String> = gated
        .iter()
        .filter_map(|(reducer, args)| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let output = shard.call_anonymous(reducer, &args);
            let text = output_text(&output);
            let refused =
                !output.status.success() && GATE_REFUSALS.iter().any(|gate| text.contains(gate));
            (!refused).then(|| format!("{reducer}: {text}"))
        })
        .collect();
    assert!(
        open.is_empty(),
        "{} of {} gated reducers let a non-Operator through:\n{}",
        open.len(),
        gated.len(),
        open.join("\n")
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_database_itself_starts_or_stops_a_shard() {
    let mut shard = Standalone::start_persistent_for_strangers("shard-start-gate");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credential = json!(vec![1u8; 32]).to_string();
    shard.assert_call(
        "provision_account",
        &[r#""SHARDSTART""#, &credential, &credential],
    );
    let account = shard
        .query_rows("SELECT id FROM game_account WHERE username = 'SHARDSTART'")
        .remove(0)["id"]
        .clone();
    let (identity, token) = shard.issue_identity();
    let identity = json!({ "__identity__": format!("0x{identity}") }).to_string();
    let key = json!(vec![1u8; 40]).to_string();
    shard.assert_call("establish_session", &[&account, &key, &identity]);

    // Only a start inserts the first tick.
    shard.assert_sql("DELETE FROM game_creature_tick_cursor");
    let listed: &[&str] = &[r#"["volatile_game_creature_tick_cursor"]"#];
    for (reducer, args) in [
        ("native_shard_start", listed),
        ("native_shard_publish", listed),
        ("native_shard_stop", &[]),
        ("debug_start_shard", &[]),
    ] {
        assert_refused(&shard.call_anonymous(reducer, args), "operator only");
        assert_refused(
            &shard.call_with_token(&token, reducer, args),
            "operator only",
        );
    }
    let host_only = [
        ("native_shard_start", listed),
        ("native_shard_publish", listed),
        ("native_shard_stop", &[]),
    ];
    for (reducer, args) in host_only {
        assert_refused(&shard.call(reducer, args), "only the Host may call this");
    }

    // A publisher can create a database under its own identity, and then calls with that identity.
    let publisher = shard.query_rows("SELECT identity FROM game_operator")[0]["identity"]
        .trim_start_matches("0x")
        .to_owned();
    shard.publish_named_module_bytes(&publisher, module_bytes());
    shard.assert_call_database(&publisher, "claim_operator", &[]);
    shard.assert_sql_database(&publisher, "DELETE FROM game_creature_tick_cursor");
    for (reducer, args) in host_only {
        assert_refused(
            &shard.call_database(&publisher, reducer, args),
            "only the Host may call this",
        );
    }
    let schedule = r#"{"id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":1000000}}}"#;
    assert_refused(
        &shard.call_database(&publisher, "check_away_revocations", &[schedule]),
        "scheduler only",
    );
    let started = || shard.query_rows("SELECT * FROM game_creature_tick_cursor");
    assert!(started().is_empty());

    shard.start_shard_again();
    assert_eq!(started().len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_that_has_not_started_says_so() {
    const NOT_STARTED: &str = "this Shard has not started";
    let mut shard = Standalone::start("shard-not-started");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("DELETE FROM game_creature_tick_cursor");

    assert_refused(&shard.call("debug_repair_after_publish", &[]), NOT_STARTED);
    let refusals = || {
        let logs = shard.module_logs(1_000);
        assert!(logs.status.success(), "{}", output_text(&logs));
        output_text(&logs)
            .lines()
            .filter(|line| line.contains(NOT_STARTED) && line.contains("tick_creatures"))
            .count()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while refusals() == 0 {
        assert!(Instant::now() < deadline, "the creature pass stays silent");
        sleep(Duration::from_millis(100));
    }
    sleep(Duration::from_secs(2));
    assert_eq!(refusals(), 1, "each firing logs the refusal");

    shard.start_shard_again();
    shard.assert_call("debug_repair_after_publish", &[]);
}

#[track_caller]
fn assert_refused(output: &std::process::Output, refusal: &str) {
    let text = output_text(output);
    assert!(!output.status.success() && text.contains(refusal), "{text}");
}

// SpacetimeDB 2.14 lets a database's owner call a result reducer.
const HOST_RESULTS: &[&str] = &[
    "peer_hello_answered",
    "world_session_end_answered",
    "selection_answered",
    "world_entry_answered",
    "return_answered",
    "peer_call_answered",
    "package_creation_answered",
    "package_guild_answered",
    "character_profiles_answered",
    "mail_forward_answered",
    "world_query_answered",
    "realm_communication_answered",
    "world_instance_entry_answered",
    "realm_instance_entry_answered",
    "world_instance_reset_answered",
    "realm_auction_request_answered",
    "world_auction_answered",
    "realm_guild_command_answered",
    "world_guild_update_answered",
    "realm_party_command_answered",
    "world_party_update_answered",
    "world_delivery_answered",
    "world_fan_out_answered",
];

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn kept_result_reducers_refuse_a_result_the_host_did_not_deliver() {
    let mut shard = Standalone::start("host-results");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let schema = shard.describe();
    let open: Vec<String> = HOST_RESULTS
        .iter()
        .filter_map(|reducer| {
            let params = reducer_params(&schema, reducer);
            let args: Vec<&str> = params.iter().map(String::as_str).collect();
            let output = shard.call_database(shard.shard_name(), reducer, &args);
            let text = output_text(&output);
            let refused =
                !output.status.success() && text.contains("only the host delivers a call's result");
            (!refused).then(|| format!("{reducer}: {text}"))
        })
        .collect();
    assert!(
        open.is_empty(),
        "result reducers took a result from the owner:\n{}",
        open.join("\n")
    );
}

fn reducer_params(schema: &Value, name: &str) -> Vec<String> {
    let typespace = schema_section(schema, "Typespace")["types"]
        .as_array()
        .expect("typespace");
    let reducer = schema_section(schema, "Reducers")
        .as_array()
        .expect("reducers")
        .iter()
        .find(|reducer| reducer["source_name"] == name)
        .unwrap_or_else(|| panic!("{name} is not a reducer"));
    reducer["params"]["elements"]
        .as_array()
        .expect("reducer params")
        .iter()
        .map(|param| minimal(&param["algebraic_type"], typespace).to_string())
        .collect()
}

fn operator_reducers(schema: &Value) -> Vec<(String, Vec<String>)> {
    let typespace = schema_section(schema, "Typespace")["types"]
        .as_array()
        .expect("typespace");
    let function_names = |kind| -> Vec<&str> {
        schema_section(schema, kind)
            .as_array()
            .expect(kind)
            .iter()
            .map(|entry| entry["function_name"].as_str().expect("function name"))
            .collect()
    };
    let scheduled = function_names("Schedules");
    let lifecycle = function_names("LifeCycleReducers");
    schema_section(schema, "Reducers")
        .as_array()
        .expect("reducers")
        .iter()
        .filter_map(|reducer| {
            let name = reducer["source_name"].as_str().expect("reducer name");
            // Outbox result callbacks are private; no client can call them.
            let callable = reducer["visibility"].get("ClientCallable").is_some();
            let open = !callable
                || OPEN.contains(&name)
                || scheduled.contains(&name)
                || lifecycle.contains(&name);
            let args = reducer["params"]["elements"]
                .as_array()
                .expect("reducer params")
                .iter()
                .map(|param| minimal(&param["algebraic_type"], typespace).to_string())
                .collect();
            (!open).then(|| (name.to_owned(), args))
        })
        .collect()
}

fn minimal(ty: &Value, typespace: &[Value]) -> Value {
    let (kind, inner) = ty
        .as_object()
        .and_then(|object| object.iter().next())
        .expect("an algebraic type");
    match kind.as_str() {
        "Ref" => minimal(&typespace[inner.as_u64().unwrap() as usize], typespace),
        "Product" => Value::Object(
            inner["elements"]
                .as_array()
                .unwrap()
                .iter()
                .map(|field| {
                    let name = field["name"]["some"].as_str().expect("a named field");
                    (
                        name.to_owned(),
                        minimal(&field["algebraic_type"], typespace),
                    )
                })
                .collect::<Map<_, _>>(),
        ),
        "Sum" => {
            let variant = &inner["variants"][0];
            let name = variant["name"]["some"].as_str().expect("a named variant");
            json!({ name: minimal(&variant["algebraic_type"], typespace) })
        }
        "Array" => json!([]),
        "String" => json!(""),
        "Bool" => json!(false),
        "F32" | "F64" => json!(0.0),
        "U256" | "I256" => json!("0x1"),
        _ => json!(1),
    }
}

fn output_text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
