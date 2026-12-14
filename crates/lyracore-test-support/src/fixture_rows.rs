use std::collections::BTreeMap;
use std::fmt::Display;

use lyracore_shared::import_sql::{canonical, PublishedColumn};

pub type Field<'a> = (&'a str, &'a dyn Display);

pub(crate) struct FixtureSchema {
    tables: BTreeMap<String, Vec<Column>>,
}

struct Column {
    name: String,
    quoted: bool,
    identity: bool,
    defaults_to_none: bool,
    declared: Option<String>,
    zero: Result<String, String>,
}

impl FixtureSchema {
    pub(crate) fn from_describe(schema: &serde_json::Value) -> Self {
        let types = crate::schema_section(schema, "Typespace")["types"]
            .as_array()
            .expect("Module definition types");
        let tables = crate::schema_section(schema, "Tables")
            .as_array()
            .expect("Module definition tables")
            .iter()
            .map(|table| {
                let name = table["source_name"]
                    .as_str()
                    .expect("table name")
                    .to_owned();
                let row =
                    &types[table["product_type_ref"].as_u64().expect("table row type") as usize];
                let defaults: BTreeMap<u64, &str> = table["default_values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|default| {
                        (
                            default["col_id"].as_u64().expect("default column"),
                            default["value"].as_str().expect("default value"),
                        )
                    })
                    .collect();
                let columns = row["Product"]["elements"]
                    .as_array()
                    .expect("table row is a product")
                    .iter()
                    .enumerate()
                    .map(|(index, element)| {
                        let kind = &element["algebraic_type"];
                        let name = element["name"]["some"].as_str().expect("column name");
                        let declared = defaults.get(&(index as u64)).map(|bytes| {
                            declared_default(kind, bytes).unwrap_or_else(|| {
                                panic!(
                                    "the declared default of {} is not readable as {}",
                                    name,
                                    type_name(kind)
                                )
                            })
                        });
                        let resolved = kind["Ref"]
                            .as_u64()
                            .map_or(kind, |index| &types[index as usize]);
                        let variants = &resolved["Sum"]["variants"];
                        Column {
                            identity: is_identity(kind),
                            defaults_to_none: defaults.get(&(index as u64)) == Some(&"01")
                                && variants[0]["name"]["some"] == "some"
                                && variants[1]["name"]["some"] == "none",
                            name: name.to_owned(),
                            quoted: kind.get("String").is_some(),
                            zero: match declared {
                                Some(None) => {
                                    Err(format!("{} with a declared default", type_name(kind)))
                                }
                                _ => zero(kind).ok_or_else(|| type_name(kind)),
                            },
                            declared: declared.flatten(),
                        }
                    })
                    .collect();
                (name, columns)
            })
            .collect();
        Self { tables }
    }

    pub(crate) fn columns(&self, table: &str) -> Option<Vec<PublishedColumn>> {
        let columns = self.tables.get(table)?;
        Some(
            columns
                .iter()
                .map(|column| PublishedColumn {
                    name: column.name.clone(),
                    default: column.declared.clone(),
                })
                .collect(),
        )
    }

    pub(crate) fn insert(&self, table: &str, rows: &[&[Field]]) -> String {
        self.encode(table, rows, false)
    }

    /// Match the debug reducer's closed set of fixture row types. No SQL
    /// fallback is safe for these tables, even if all Option fields are None.
    pub(crate) fn reducer_rows(&self, table: &str, rows: &[&[Field]]) -> Option<String> {
        let variant = match table {
            "game_creature_ai_state" => "creatureAiState",
            "game_event_creature_data" => "eventCreatureData",
            "game_raid_lockout" => "raidLockout",
            "game_transport_passenger" => "transportPassenger",
            "game_world_entity" => "worldEntity",
            _ => return None,
        };
        let values = self.encode(table, rows, true);
        Some(format!(r#"{{"{variant}":{values}}}"#))
    }

    fn encode(&self, table: &str, rows: &[&[Field]], typed: bool) -> String {
        let columns = self
            .tables
            .get(table)
            .unwrap_or_else(|| panic!("the published Module has no table `{table}`"));
        assert!(!rows.is_empty(), "an insert into {table} needs a row");
        let values: Vec<String> = rows
            .iter()
            .map(|fields| {
                let mut named = BTreeMap::new();
                for (name, value) in *fields {
                    let column = columns
                        .iter()
                        .find(|column| column.name == *name)
                        .unwrap_or_else(|| panic!("{}", unknown_column(table, name, columns)));
                    let text = value.to_string();
                    let literal = if typed && column.quoted {
                        serde_json::to_string(&text).unwrap()
                    } else if column.quoted {
                        format!("'{}'", text.replace('\'', "''"))
                    } else {
                        text
                    };
                    assert!(
                        named.insert(*name, literal).is_none(),
                        "{table}.{name} is named twice"
                    );
                }
                let cells: Vec<String> = columns
                    .iter()
                    .map(|column| {
                        let value = match named.get(column.name.as_str()) {
                            Some(literal) => literal.clone(),
                            None if typed && column.defaults_to_none => r#"{"none":[]}"#.to_owned(),
                            None => match (&column.declared, &column.zero) {
                                (Some(default), _) | (None, Ok(default))
                                    if typed && column.quoted =>
                                {
                                    serde_json::to_string(
                                        &default[1..default.len() - 1].replace("''", "'"),
                                    )
                                    .unwrap()
                                }
                                (Some(default), _) | (None, Ok(default)) => default.clone(),
                                (None, Err(kind)) => panic!(
                                    "{table}.{} is {kind}, which has no SQL zero; name its value",
                                    column.name
                                ),
                            },
                        };
                        if typed && column.identity {
                            format!(r#"["{value}"]"#)
                        } else {
                            value
                        }
                    })
                    .collect();
                if typed {
                    format!("[{}]", cells.join(","))
                } else {
                    format!("({})", cells.join(","))
                }
            })
            .collect();
        if typed {
            return format!("[{}]", values.join(","));
        }
        format!(
            "INSERT INTO {table} ({}) VALUES {}",
            column_list(columns),
            values.join(",")
        )
    }
}

fn unknown_column(table: &str, name: &str, columns: &[Column]) -> String {
    let published = canonical(name);
    if columns.iter().any(|column| column.name == published) {
        return format!("{table} has no column `{name}`; its published name is `{published}`");
    }
    format!(
        "{table} has no column `{name}`; its columns are {}",
        column_list(columns)
    )
}

fn column_list(columns: &[Column]) -> String {
    columns
        .iter()
        .map(|column| column.name.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn zero(kind: &serde_json::Value) -> Option<String> {
    if is_identity(kind) {
        return Some(format!("0x{}", "0".repeat(64)));
    }
    Some(match primitive(kind)?.as_str() {
        "Bool" => "false".into(),
        "String" => "''".into(),
        "F32" | "F64" => "0.0".into(),
        "U8" | "U16" | "U32" | "U64" | "U128" | "I8" | "I16" | "I32" | "I64" | "I128" => "0".into(),
        _ => return None,
    })
}

// SpacetimeDB stores a declared `#[default(..)]` as the value's little-endian BSATN bytes. The
// inner `None` is a type SQL INSERT has no literal for, such as an Option or an enum.
fn declared_default(kind: &serde_json::Value, hex: &str) -> Option<Option<String>> {
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    fn array<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
        bytes.try_into().ok()
    }
    if is_identity(kind) {
        let big_endian: String = array::<32>(&bytes)?
            .iter()
            .rev()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        return Some(Some(format!("0x{big_endian}")));
    }
    let Some(name) = primitive(kind) else {
        return Some(None);
    };
    Some(Some(match name.as_str() {
        "Bool" => (array::<1>(&bytes)?[0] != 0).to_string(),
        "U8" => u8::from_le_bytes(array(&bytes)?).to_string(),
        "U16" => u16::from_le_bytes(array(&bytes)?).to_string(),
        "U32" => u32::from_le_bytes(array(&bytes)?).to_string(),
        "U64" => u64::from_le_bytes(array(&bytes)?).to_string(),
        "U128" => u128::from_le_bytes(array(&bytes)?).to_string(),
        "I8" => i8::from_le_bytes(array(&bytes)?).to_string(),
        "I16" => i16::from_le_bytes(array(&bytes)?).to_string(),
        "I32" => i32::from_le_bytes(array(&bytes)?).to_string(),
        "I64" => i64::from_le_bytes(array(&bytes)?).to_string(),
        "I128" => i128::from_le_bytes(array(&bytes)?).to_string(),
        "F32" => format!("{:?}", f32::from_le_bytes(array(&bytes)?)),
        "F64" => format!("{:?}", f64::from_le_bytes(array(&bytes)?)),
        "String" => {
            let length = u32::from_le_bytes(array(bytes.get(..4)?)?) as usize;
            let text = std::str::from_utf8(bytes.get(4..)?).ok()?;
            if text.len() != length {
                return None;
            }
            format!("'{}'", text.replace('\'', "''"))
        }
        _ => return Some(None),
    }))
}

fn is_identity(kind: &serde_json::Value) -> bool {
    kind["Product"]["elements"]
        .as_array()
        .is_some_and(|elements| {
            elements.len() == 1 && elements[0]["name"]["some"] == "__identity__"
        })
}

fn type_name(kind: &serde_json::Value) -> String {
    if is_identity(kind) {
        return "an Identity".into();
    }
    let special = kind["Product"]["elements"][0]["name"]["some"].as_str();
    match (primitive(kind), special) {
        (Some(name), _) => name,
        (None, Some("__timestamp_micros_since_unix_epoch__")) => "a Timestamp".into(),
        (None, Some("__time_duration_micros__")) => "a TimeDuration".into(),
        _ if kind.get("Array").is_some() => "a Vec".into(),
        _ if kind.get("Sum").is_some() || kind.get("Ref").is_some() => "an Option or enum".into(),
        _ => kind.to_string(),
    }
}

fn primitive(kind: &serde_json::Value) -> Option<String> {
    let object = kind.as_object()?;
    let (name, payload) = object.iter().next()?;
    (object.len() == 1 && payload.as_array().is_some_and(Vec::is_empty)).then(|| name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> FixtureSchema {
        let column =
            |name: &str, kind: &str| json!({"name": {"some": name}, "algebraic_type": {kind: []}});
        FixtureSchema::from_describe(&json!({"sections": [
            {"Typespace": {"types": [{"Product": {"elements": [
                column("id", "U32"),
                column("name", "String"),
                column("hostile", "Bool"),
                column("radius", "F32"),
                column("bonus", "F32"),
                column("class", "I32"),
                {"name": {"some": "owner"}, "algebraic_type": {"Product": {"elements": []}}},
            ]}}]}},
            {"Tables": [{
                "source_name": "game_fixture",
                "product_type_ref": 0,
                "default_values": [
                    {"col_id": 4, "value": "000080bf"},
                    {"col_id": 5, "value": "ffffffff"},
                ],
            }]},
        ]}))
    }

    #[test]
    fn unnamed_columns_take_their_declared_default_or_the_zero_of_their_type() {
        let sql = schema().insert(
            "game_fixture",
            &[&[("id", &7), ("name", &"Hogger's"), ("owner", &"0x01")]],
        );
        assert_eq!(
            sql,
            "INSERT INTO game_fixture (id,name,hostile,radius,bonus,class,owner) \
             VALUES (7,'Hogger''s',false,0.0,-1.0,-1,0x01)"
        );
    }

    #[test]
    fn a_batch_writes_every_row_in_one_statement() {
        let sql = schema().insert(
            "game_fixture",
            &[
                &[("id", &1), ("owner", &"0x01")],
                &[("id", &2), ("hostile", &true), ("owner", &"0x02")],
            ],
        );
        assert!(sql.ends_with("VALUES (1,'',false,0.0,-1.0,-1,0x01),(2,'',true,0.0,-1.0,-1,0x02)"));
    }

    #[test]
    #[should_panic(expected = "game_fixture has no column `nmae`; its columns are \
                               id,name,hostile,radius,bonus,class,owner")]
    fn an_unknown_column_lists_the_real_columns() {
        schema().insert("game_fixture", &[&[("id", &1), ("nmae", &"x")]]);
    }

    #[test]
    #[should_panic(expected = "the published Module has no table `game_missing`")]
    fn an_unknown_table_is_refused() {
        schema().insert("game_missing", &[&[("id", &1)]]);
    }

    #[test]
    #[should_panic(expected = "game_fixture.owner is")]
    fn a_column_without_a_sql_zero_must_be_named() {
        schema().insert("game_fixture", &[&[("id", &1)]]);
    }

    fn published_types() -> FixtureSchema {
        let column = |name: &str, kind: serde_json::Value| json!({"name": {"some": name}, "algebraic_type": kind});
        let identity = json!({"Product": {"elements": [
            {"name": {"some": "__identity__"}, "algebraic_type": {"U256": []}},
        ]}});
        let option = json!({"Sum": {"variants": [
            {"name": {"some": "some"}, "algebraic_type": {"U32": []}},
            {"name": {"some": "none"}, "algebraic_type": {"Product": {"elements": []}}},
        ]}});
        FixtureSchema::from_describe(&json!({"sections": [
            {"Typespace": {"types": [
                {"Product": {"elements": [
                    column("value_1", json!({"U32": []})),
                    column("owner", identity.clone()),
                    column("source", identity),
                    column("label", json!({"String": []})),
                ]}},
                {"Product": {"elements": [
                    column("id", json!({"U32": []})),
                    column("cap", option),
                ]}},
            ]}},
            {"Tables": [
                {
                    "source_name": "game_fixture",
                    "product_type_ref": 0,
                    "default_values": [
                        {"col_id": 2, "value": format!("01{}", "00".repeat(31))},
                        {"col_id": 3, "value": "050000004f27426f62"},
                    ],
                },
                {
                    "source_name": "game_capped",
                    "product_type_ref": 1,
                    "default_values": [{"col_id": 1, "value": "01"}],
                },
            ]},
        ]}))
    }

    #[test]
    fn an_identity_takes_its_declared_default_or_the_zero_identity_and_a_string_its_default() {
        let sql = published_types().insert("game_fixture", &[&[("value_1", &1)]]);
        let zero = "0".repeat(64);
        let source = format!("{}01", "0".repeat(62));
        assert_eq!(
            sql,
            format!(
                "INSERT INTO game_fixture (value_1,owner,source,label) \
                 VALUES (1,0x{zero},0x{source},'O''Bob')"
            )
        );
    }

    #[test]
    fn typed_rows_preserve_option_defaults_and_batch_order_without_sql_literals() {
        let schema = published_types();
        assert_eq!(
            schema.encode("game_capped", &[&[("id", &1)], &[("id", &2)]], true),
            r#"[[1,{"none":[]}],[2,{"none":[]}]]"#
        );
        let values = schema.encode("game_fixture", &[&[("value_1", &7)]], true);
        let rows: serde_json::Value = serde_json::from_str(&values).unwrap();
        assert_eq!(rows[0][1][0], format!("0x{}", "0".repeat(64)));
        assert_eq!(rows[0][3], "O'Bob");
    }

    #[test]
    fn a_sql_writer_gets_each_declared_default_it_can_write() {
        let schema = published_types();
        let defaults = |table| -> Vec<(String, Option<String>)> {
            schema
                .columns(table)
                .unwrap()
                .into_iter()
                .map(|column| (column.name, column.default))
                .collect()
        };
        let source = format!("0x{}01", "0".repeat(62));
        assert_eq!(
            defaults("game_fixture"),
            [
                ("value_1".into(), None),
                ("owner".into(), None),
                ("source".into(), Some(source)),
                ("label".into(), Some("'O''Bob'".into())),
            ]
        );
        assert_eq!(
            defaults("game_capped"),
            [("id".into(), None), ("cap".into(), None)]
        );
    }

    #[test]
    #[should_panic(
        expected = "game_fixture has no column `value1`; its published name is `value_1`"
    )]
    fn a_rust_field_name_points_at_the_published_name() {
        published_types().insert("game_fixture", &[&[("value1", &1)]]);
    }

    #[test]
    #[should_panic(
        expected = "game_capped.cap is an Option or enum with a declared default, which has no SQL zero"
    )]
    fn a_declared_default_sql_cannot_write_must_be_named() {
        published_types().insert("game_capped", &[&[("id", &1)]]);
    }
}
