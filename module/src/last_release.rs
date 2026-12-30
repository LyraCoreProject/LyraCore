//! A Realm keeps its database when it updates from LyraCore 0.1. The Host refuses new tables that do more
//! than add to the old ones, but it says so only to the Operator who updates. This test says it before.

use serde_json::{json, Value};
use spacetimedb::rt::registry::Registry;
use spacetimedb::spacetimedb_lib::RawModuleDef;
use spacetimedb_sats::serde::SerdeWrapper;
use spacetimedb_schema::{auto_migrate::ponder_migrate, def::ModuleDef};
use std::collections::HashMap;

#[path = "../../native-host/src/native/additive.rs"]
mod additive;

/// The tables of the last 0.1 Release, made by `scripts/record-schema.py`.
const RECORDED: &str = include_str!("../tests/schema-0.1.json");

fn recorded() -> ModuleDef {
    let mut file: Value = serde_json::from_str(RECORDED).unwrap();
    let types = file["Types"].take();
    let types = types.as_array().unwrap();
    let numbers: HashMap<_, _> = types
        .iter()
        .zip(0..)
        .map(|(entry, number)| (entry["name"].as_str().unwrap(), number))
        .collect();
    let mut bodies = json!(types.iter().map(|entry| &entry["type"]).collect::<Vec<_>>());
    number_types(&mut bodies, &numbers);
    number_types(&mut file, &numbers);
    let names = numbers.iter().map(|(name, number)| {
        json!({"source_name": {"scope": [], "source_name": name}, "ty": number, "custom_ordering": true})
    });
    let sections = json!([
        {"CaseConversionPolicy": {"None": []}},
        {"Typespace": {"types": bodies}},
        {"Types": names.collect::<Vec<_>>()},
        {"Tables": file["Tables"]},
        {"Reducers": file["Reducers"]},
        {"Schedules": file["Schedules"]},
        {"Outboxes": file["Outboxes"]},
        {"ExplicitNames": {"entries": file["ExplicitNames"]}},
    ]);
    let schema = json!({"V10": {"sections": sections}}).to_string();
    let SerdeWrapper(schema): SerdeWrapper<RawModuleDef> = serde_json::from_str(&schema).unwrap();
    schema.try_into().unwrap()
}

/// The file names each type, because the numbers move.
fn number_types(value: &mut Value, numbers: &HashMap<&str, usize>) {
    match value {
        Value::Array(parts) => parts
            .iter_mut()
            .for_each(|part| number_types(part, numbers)),
        Value::Object(fields) => {
            for (key, part) in fields {
                if key == "Ref" || key == "product_type_ref" {
                    *part = json!(numbers[part.as_str().unwrap()]);
                } else {
                    number_types(part, numbers);
                }
            }
        }
        _ => {}
    }
}

#[test]
fn an_update_from_0_1_keeps_every_row() {
    let registry = Registry::load().unwrap();
    let new = RawModuleDef::V10(registry.schema().clone());
    // The Host serves column names in snake case, so both sides take the form that it serves.
    let new = RawModuleDef::V10(ModuleDef::try_from(new).unwrap().into());
    let new: ModuleDef = new.try_into().unwrap();
    let old = recorded();
    let plan = ponder_migrate(&old, &new).unwrap_or_else(|error| panic!("{error:#}"));
    let mut removed = additive::tables_removed(&plan).unwrap();
    // A stopped Realm holds no rows of a Volatile Table.
    removed.retain(|name| !name.starts_with("volatile_"));
    assert!(
        removed.is_empty(),
        "a Realm of LyraCore 0.1 can have rows in these tables: {removed:?}"
    );
}
