use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};

pub(crate) const NAME: &str = "vmangos-4641790";
const PROFILE: &str = include_str!("../manifests/vmangos-4641790.json");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Import,
    Strict,
    Report,
}

pub(crate) struct SourceProfile {
    definition: Value,
    tables: TableContracts,
    mode: Mode,
    checked: RefCell<BTreeMap<String, CheckedTable>>,
}

#[derive(Default)]
struct CheckedTable {
    observed: i64,
    findings: BTreeMap<String, BTreeMap<i64, Finding>>,
}

#[derive(Default)]
struct Finding {
    occurrences: i64,
    ids: BTreeSet<u32>,
}

fn source_key(table: &str) -> Option<&'static str> {
    match table {
        _ if table.ends_with("_scripts") => Some("id"),
        "conditions" => Some("condition_entry"),
        _ => None,
    }
}

enum TableContracts {
    Pinned,
    // A test fixture's own schema stands in for the pinned table contracts.
    #[cfg(test)]
    FixtureSchema,
}

impl SourceProfile {
    #[cfg(test)]
    pub(crate) fn load() -> Result<Self> {
        Self::with_mode(Mode::Strict)
    }

    pub(crate) fn with_mode(mode: Mode) -> Result<Self> {
        let definition: Value = serde_json::from_str(PROFILE)?;
        ensure!(
            definition["name"] == NAME && definition["format_version"] == 1,
            "invalid vmangos Source Profile"
        );
        Ok(Self {
            definition,
            tables: TableContracts::Pinned,
            mode,
            checked: RefCell::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            definition: json!({"name": "fixture"}),
            tables: TableContracts::FixtureSchema,
            mode: Mode::Strict,
            checked: RefCell::default(),
        }
    }

    pub(crate) fn check_table(&self, connection: &Connection, table: &str) -> Result<()> {
        if self.checked.borrow().contains_key(table) {
            return Ok(());
        }
        let contract = &match self.tables {
            TableContracts::Pinned => self.definition["tables"][table].clone(),
            #[cfg(test)]
            TableContracts::FixtureSchema => fixture_contract(connection, table)?,
        };
        let columns = contract["columns"]
            .as_object()
            .with_context(|| format!("{NAME}: unapproved source table {table}"))?;
        let mut statement = connection.prepare("SELECT name, type FROM pragma_table_info(?1)")?;
        let actual = statement
            .query_map([table], |row| {
                Ok((row.get::<_, String>("name")?, row.get::<_, String>("type")?))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        for (expected, names) in columns {
            for column in names.as_array().context("invalid profile column list")? {
                let column = column.as_str().context("invalid profile column name")?;
                let found = actual
                    .get(column)
                    .with_context(|| format!("{NAME}: {table}.{column}: missing column"))?;
                ensure!(
                    affinity(found) == expected,
                    "{NAME}: {table}.{column}: expected {expected}, got {found}"
                );
            }
        }
        let mut checked = CheckedTable::default();
        self.check_contract_values(connection, table, contract, &mut checked)?;
        checked.observed = connection.query_row(
            &format!("SELECT count(*) AS total FROM {}", quote(table)),
            [],
            |row| row.get::<_, i64>("total"),
        )?;
        self.checked.borrow_mut().insert(table.to_owned(), checked);
        Ok(())
    }

    fn check_contract_values(
        &self,
        connection: &Connection,
        table: &str,
        contract: &Value,
        checked: &mut CheckedTable,
    ) -> Result<()> {
        if self.mode == Mode::Report {
            return Ok(());
        }
        let mut tolerant = (self.mode == Mode::Import).then_some(checked);
        if let Some(values) = contract["values"].as_object() {
            for (column, approved) in values {
                check_values(
                    tolerant.as_deref_mut(),
                    connection,
                    table,
                    column,
                    &[],
                    |value| {
                        approved
                            .as_array()
                            .is_some_and(|allowed| allowed.contains(&json!(value)))
                    },
                )?;
            }
        }
        if let Some(bits) = contract["bits"].as_object() {
            for (column, allowed) in bits {
                let allowed = allowed.as_u64().context("invalid profile flag bits")?;
                check_values(
                    tolerant.as_deref_mut(),
                    connection,
                    table,
                    column,
                    &[],
                    |value| u64::try_from(value).is_ok_and(|value| value & !allowed == 0),
                )?;
            }
        }
        for (group, key, selector) in [
            ("command_bits", "command", "command"),
            ("target_bits", "target", "target_type"),
        ] {
            if let Some(bits) = contract[group].as_array() {
                for rule in bits {
                    let selected = rule[key].as_i64().context("invalid profile selector")?;
                    let mut filters = vec![(selector, selected)];
                    if let Some(field) = rule.get("field") {
                        ensure!(group == "command_bits", "field requires a command selector");
                        filters
                            .push(("datalong", field.as_i64().context("invalid profile field")?));
                    }
                    let column = rule["column"]
                        .as_str()
                        .context("invalid profile flag column")?;
                    let allowed = rule["allowed"]
                        .as_u64()
                        .context("invalid profile flag bits")?;
                    check_values(
                        tolerant.as_deref_mut(),
                        connection,
                        table,
                        column,
                        &filters,
                        |value| u64::try_from(value).is_ok_and(|value| value & !allowed == 0),
                    )?;
                }
            }
        }
        if let Some(values) = contract["command_values"].as_array() {
            for rule in values {
                let command = rule["command"]
                    .as_i64()
                    .context("invalid profile command")?;
                let column = rule["column"]
                    .as_str()
                    .context("invalid profile command column")?;
                let allowed = rule["allowed"]
                    .as_array()
                    .context("invalid profile command values")?;
                check_values(
                    tolerant.as_deref_mut(),
                    connection,
                    table,
                    column,
                    &[("command", command)],
                    |value| allowed.contains(&json!(value)),
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn skipped_ids(&self, table: &str) -> BTreeSet<u32> {
        self.checked
            .borrow()
            .get(table)
            .into_iter()
            .flat_map(|checked| checked.findings.values())
            .flat_map(|values| values.values())
            .flat_map(|finding| finding.ids.iter().copied())
            .collect()
    }

    pub(crate) fn rejected_keys(&self, table: &str) -> Option<(&'static str, BTreeSet<u32>)> {
        let key = source_key(table)?;
        let ids = self.skipped_ids(table);
        (!ids.is_empty()).then_some((key, ids))
    }

    pub(crate) fn imports_scripts(&self) -> bool {
        matches!(self.tables, TableContracts::Pinned) && self.mode != Mode::Report
    }

    pub(crate) fn report(&self) -> Value {
        let mut counts = BTreeMap::new();
        let mut findings = Vec::new();
        for (table, checked) in self.checked.borrow().iter() {
            let locked = &self.definition["tables"][table]["locked_rows"];
            counts.insert(
                table.clone(),
                json!({"locked": locked, "observed": checked.observed}),
            );
            for (column, values) in &checked.findings {
                for (value, finding) in values {
                    findings.push(json!({
                        "classification": "unapproved", "code": "source-profile.unapproved",
                        "table": table, "column": column, "value": value,
                        "occurrences": finding.occurrences, "source_ids": finding.ids,
                    }));
                }
            }
        }
        json!({
            "name": NAME, "accepted_commit": self.definition["commit"],
            "counts": counts, "counts_gate": false, "findings": findings,
        })
    }

    pub(crate) fn summary(&self, commit: &str) -> String {
        let checked = self.checked.borrow();
        let count = checked
            .values()
            .flat_map(|t| t.findings.values())
            .map(BTreeMap::len)
            .sum::<usize>();
        let commit = if commit.is_empty() { "unknown" } else { commit };
        let prefix = format!("World Source findings for {commit}");
        if count == 0 {
            return format!("{prefix}: no unsupported values found.");
        }
        let mut affected = Vec::new();
        let mut omissions = 0;
        for table in checked.keys() {
            let ids = self.skipped_ids(table);
            if ids.is_empty() {
                continue;
            }
            omissions += ids.len();
            let names = ids
                .iter()
                .filter_map(|id| match (table.as_str(), *id) {
                    ("areatrigger_scripts", 762) => Some("Morridune summon"),
                    ("creature_movement_scripts", 799803 | 799807) => {
                        Some("Emi Shortfuse cave-ins")
                    }
                    ("gameobject_scripts", 32384..=32386) => {
                        Some("Sparklematic 5200 animation and reuse delay")
                    }
                    ("gameobject_scripts", 32930..=32933) => Some("Fires of Aku'mai"),
                    _ => None,
                })
                .collect::<BTreeSet<_>>();
            if names.is_empty() {
                affected.push(table.clone());
            } else {
                affected.push(format!(
                    "{table} ({})",
                    names.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        format!(
            "{prefix}: You can continue. Unsupported values: {count}. Script or condition IDs skipped: {omissions}. Affected tables: {}. Some interactions may be incomplete.",
            affected.join(", ")
        )
    }
}

#[cfg(test)]
fn fixture_contract(connection: &Connection, table: &str) -> Result<Value> {
    let mut statement = connection.prepare("SELECT name, type FROM pragma_table_info(?1)")?;
    let mut columns = BTreeMap::<&str, Vec<String>>::new();
    for column in statement.query_map([table], |row| {
        Ok((row.get::<_, String>("name")?, row.get::<_, String>("type")?))
    })? {
        let (name, declaration) = column?;
        columns
            .entry(affinity(&declaration))
            .or_default()
            .push(name);
    }
    Ok(json!({ "columns": columns }))
}

fn check_values(
    mut tolerant: Option<&mut CheckedTable>,
    connection: &Connection,
    table: &str,
    column: &str,
    filters: &[(&str, i64)],
    accepted: impl Fn(i64) -> bool,
) -> Result<()> {
    let filter = if filters.is_empty() {
        String::new()
    } else {
        format!(
            " WHERE {}",
            filters
                .iter()
                .map(|(column, value)| format!("{} = {value}", quote(column)))
                .collect::<Vec<_>>()
                .join(" AND ")
        )
    };
    // Only scripts and conditions have a safe unit to omit. Removing a spawn,
    // template or pool independently would break references in other families.
    let key = tolerant.as_ref().and_then(|_| source_key(table));
    let group_id = key.unwrap_or("NULL");
    let mut statement = connection.prepare(&format!(
        "SELECT {}, {group_id}, count(*) FROM {}{filter} GROUP BY 1, 2 ORDER BY 1",
        quote(column),
        quote(table)
    ))?;
    let mut rows = statement.query([])?;
    let mut unapproved = BTreeSet::new();
    while let Some(row) = rows.next()? {
        let value = row.get::<_, i64>(0)?;
        if accepted(value) {
            continue;
        }
        if let (Some(checked), Some(_)) = (tolerant.as_deref_mut(), key) {
            let finding = checked
                .findings
                .entry(column.to_owned())
                .or_default()
                .entry(value)
                .or_default();
            finding.occurrences += row.get::<_, i64>(2)?;
            finding.ids.insert(row.get(1)?);
        } else {
            unapproved.insert(value);
        }
    }
    if !unapproved.is_empty() {
        let mut error = json!({
            "source_profile": NAME, "classification": "unapproved", "table": table,
            "column": column, "filters": filters.iter().copied().collect::<BTreeMap<_,_>>(),
            "values": unapproved,
        });
        if tolerant.is_some() {
            error["action"] =
                json!("Please report this snapshot. To use the tested one, run lyracore import without --latest.");
        }
        bail!("{error}");
    }
    Ok(())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn affinity(declaration: &str) -> &'static str {
    let name = declaration.to_ascii_uppercase();
    if name.contains("INT") {
        "integer"
    } else if ["CHAR", "CLOB", "TEXT"]
        .iter()
        .any(|part| name.contains(part))
    {
        "text"
    } else if ["REAL", "FLOA", "DOUB"]
        .iter()
        .any(|part| name.contains(part))
    {
        "real"
    } else if name.is_empty() || name.contains("BLOB") {
        "blob"
    } else {
        "numeric"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_profile_accepts_dodge_rates_and_pet_auras() {
        let database = Connection::open_in_memory().unwrap();
        database
            .execute_batch(
                "CREATE TABLE player_dodge_per_agility (class INTEGER, level INTEGER, rate FLOAT);
                 CREATE TABLE spell_pet_auras (spell INTEGER, pet INTEGER, aura INTEGER);",
            )
            .unwrap();
        let profile = SourceProfile::load().unwrap();
        for (table, locked) in [("player_dodge_per_agility", 440), ("spell_pet_auras", 23)] {
            profile.check_table(&database, table).unwrap();
            assert_eq!(profile.report()["counts"][table]["locked"], locked);
        }
    }

    fn profile() -> SourceProfile {
        SourceProfile {
            definition: json!({"tables": {
                "events": {"columns":{"integer":["kind","flags"]},"values":{"kind":[1,2]},"bits":{"flags":3},"locked_rows":1},
                "other": {"columns":{"text":["name"]},"locked_rows":0}
            }}),
            tables: TableContracts::Pinned,
            mode: Mode::Strict,
            checked: RefCell::default(),
        }
    }

    #[test]
    fn changed_counts_and_combinations_of_approved_bits_pass() {
        let database = Connection::open_in_memory().unwrap();
        database.execute_batch("CREATE TABLE events (kind INTEGER, flags INTEGER, new_column TEXT); INSERT INTO events VALUES (1,1,''),(2,3,'');").unwrap();
        let profile = profile();
        profile.check_table(&database, "events").unwrap();
        assert_eq!(
            profile.report()["counts"]["events"],
            json!({"locked":1,"observed":2})
        );
        assert_eq!(profile.report()["counts_gate"], false);
    }

    #[test]
    fn unknown_values_and_bits_are_refusals() {
        for (kind, flags, column) in [(9, 1, "kind"), (1, 4, "flags")] {
            let database = Connection::open_in_memory().unwrap();
            database.execute_batch(&format!("CREATE TABLE events (kind INTEGER, flags INTEGER); INSERT INTO events VALUES ({kind},{flags});")).unwrap();
            let error = profile()
                .check_table(&database, "events")
                .unwrap_err()
                .to_string();
            let finding: Value = serde_json::from_str(&error).unwrap();
            assert_eq!(finding["classification"], "unapproved");
            assert_eq!(finding["column"], column);
        }
    }

    #[test]
    fn empty_tables_still_need_the_column_contract_and_other_tables_remain_readable() {
        for declaration in ["kind INTEGER", "kind INTEGER, flags TEXT"] {
            let database = Connection::open_in_memory().unwrap();
            database
                .execute_batch(&format!(
                    "CREATE TABLE events ({declaration}); CREATE TABLE other (name TEXT);"
                ))
                .unwrap();
            let profile = profile();
            assert!(profile
                .check_table(&database, "events")
                .unwrap_err()
                .to_string()
                .contains("events.flags"));
            profile.check_table(&database, "other").unwrap();
        }
    }

    #[test]
    fn command_flag_checks_apply_to_their_command_only() {
        let database = Connection::open_in_memory().unwrap();
        database.execute_batch("CREATE TABLE scripts (command INTEGER, datalong2 INTEGER); INSERT INTO scripts VALUES (15,2),(28,999);").unwrap();
        check_values(
            None,
            &database,
            "scripts",
            "datalong2",
            &[("command", 15)],
            |value| value & !3 == 0,
        )
        .unwrap();
        database
            .execute("INSERT INTO scripts VALUES (15,4)", [])
            .unwrap();
        let error = check_values(
            None,
            &database,
            "scripts",
            "datalong2",
            &[("command", 15)],
            |value| value & !3 == 0,
        )
        .unwrap_err();
        assert_eq!(
            serde_json::from_str::<Value>(&error.to_string()).unwrap(),
            json!({
                "classification": "unapproved",
                "column": "datalong2",
                "filters": {"command": 15},
                "source_profile": "vmangos-4641790",
                "table": "scripts",
                "values": [4],
            })
        );
    }

    #[test]
    fn field_and_target_flag_contracts_reject_new_bits_without_gating_other_parameters() {
        let database = Connection::open_in_memory().unwrap();
        database.execute_batch("CREATE TABLE scripts (command INTEGER, datalong INTEGER, datalong2 INTEGER, target_type INTEGER, target_param1 INTEGER); INSERT INTO scripts VALUES (4,46,256,0,9000),(4,147,3,4,0);").unwrap();
        let make_profile = || SourceProfile {
            definition: json!({"tables":{"scripts":{
                "columns":{"integer":["command","datalong","datalong2","target_type","target_param1"]},
                "command_bits":[{"command":4,"field":46,"column":"datalong2","allowed":768}],
                "target_bits":[{"target":4,"column":"target_param1","allowed":0}],
                "locked_rows":1
            }}}),
            tables: TableContracts::Pinned,
            mode: Mode::Strict,
            checked: RefCell::default(),
        };
        make_profile().check_table(&database, "scripts").unwrap();
        database
            .execute("UPDATE scripts SET datalong2=1024 WHERE datalong=46", [])
            .unwrap();
        assert!(make_profile()
            .check_table(&database, "scripts")
            .unwrap_err()
            .to_string()
            .contains("datalong2"));
        database
            .execute("UPDATE scripts SET datalong2=768 WHERE datalong=46", [])
            .unwrap();
        database
            .execute("UPDATE scripts SET target_param1=1 WHERE target_type=4", [])
            .unwrap();
        assert!(make_profile()
            .check_table(&database, "scripts")
            .unwrap_err()
            .to_string()
            .contains("target_param1"));
    }
}
