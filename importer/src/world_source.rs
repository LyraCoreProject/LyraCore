mod line_breaks;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};

use crate::dump::TableRows;
use crate::vmangos_profile::{Mode, SourceProfile};

#[derive(Clone, Debug)]
pub(crate) enum Cell {
    Null,
    Number(Box<str>),
    Text(Box<str>),
}

impl TryFrom<Value> for Cell {
    type Error = anyhow::Error;

    fn try_from(value: Value) -> Result<Self> {
        Ok(match value {
            Value::Null => Self::Null,
            Value::Integer(value) => Self::Number(value.to_string().into()),
            Value::Real(value) if value.is_finite() => Self::Number(value.to_string().into()),
            Value::Text(value) => Self::Text(value.into()),
            _ => bail!("unsupported World Source value type"),
        })
    }
}

#[derive(Debug)]
struct TableStorage {
    table: String,
    indices: HashMap<String, usize>,
    text: String,
}

#[derive(Clone, Debug)]
enum StoredCell {
    Null,
    Zero,
    Number(std::ops::Range<u32>),
    Text(std::ops::Range<u32>),
}

pub(crate) struct TableBuilder {
    columns: TableStorage,
    rows: Vec<Box<[StoredCell]>>,
}

impl TableBuilder {
    pub(crate) fn new(table: &str, names: impl IntoIterator<Item = String>) -> Self {
        Self {
            columns: TableStorage {
                table: table.into(),
                indices: names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| (name, index))
                    .collect(),
                text: String::new(),
            },
            rows: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, mut cells: Vec<Cell>) -> Result<()> {
        if cells.len() != self.columns.indices.len() {
            bail!("{}: row does not match its column list", self.columns.table);
        }
        line_breaks::restore(&self.columns, &mut cells);
        let cells = cells
            .into_iter()
            .map(|cell| {
                let (number, value) = match cell {
                    Cell::Null => return Ok(StoredCell::Null),
                    Cell::Number(value) => (true, value),
                    Cell::Text(value) => (false, value),
                };
                let start = u32::try_from(self.columns.text.len())?;
                self.columns.text.push_str(&value);
                let end = u32::try_from(self.columns.text.len())
                    .context("source table text exceeds 4 GiB")?;
                Ok(if number {
                    StoredCell::Number(start..end)
                } else {
                    StoredCell::Text(start..end)
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.rows.push(cells.into_boxed_slice());
        Ok(())
    }

    pub(crate) fn finish(self) -> Vec<Row> {
        let columns = Arc::new(self.columns);
        self.rows
            .into_iter()
            .map(|cells| Row {
                columns: Arc::clone(&columns),
                cells,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    columns: Arc<TableStorage>,
    cells: Box<[StoredCell]>,
}

impl Row {
    pub(crate) fn has_column(&self, column: &str) -> bool {
        self.columns.indices.contains_key(column)
    }

    fn cell(&self, column: &str) -> Result<&StoredCell> {
        self.columns
            .indices
            .get(column)
            .and_then(|&index| self.cells.get(index))
            .with_context(|| format!("{}.{}: missing column", self.columns.table, column))
    }

    fn value(&self, range: &std::ops::Range<u32>) -> &str {
        &self.columns.text[range.start as usize..range.end as usize]
    }

    pub(crate) fn number<T: std::str::FromStr>(&self, column: &str) -> Result<T> {
        self.numeric_text(column)?.parse().map_err(|_| {
            anyhow::anyhow!(
                "{}.{}: invalid {}",
                self.columns.table,
                column,
                std::any::type_name::<T>()
            )
        })
    }

    pub(crate) fn numeric_text(&self, column: &str) -> Result<&str> {
        match self.cell(column)? {
            StoredCell::Number(value) => Ok(self.value(value).trim()),
            StoredCell::Zero => Ok("0"),
            _ => bail!("{}.{}: expected a number", self.columns.table, column),
        }
    }

    pub(crate) fn text(&self, column: &str) -> Result<&str> {
        match self.cell(column)? {
            StoredCell::Text(value) => Ok(self.value(value)),
            _ => bail!("{}.{}: expected text", self.columns.table, column),
        }
    }

    pub(crate) fn optional_text(&self, column: &str) -> Result<Option<&str>> {
        match self.cell(column)? {
            StoredCell::Null => Ok(None),
            StoredCell::Text(value) => Ok(Some(self.value(value))),
            _ => bail!("{}.{}: expected text or NULL", self.columns.table, column),
        }
    }

    // A source override replaces only projected numeric fields. Preserve NULL and text cells.
    pub(crate) fn replace_numbers(&mut self, fields: &HashMap<String, String>) -> Result<()> {
        if !fields.keys().any(|name| self.has_column(name)) {
            return Ok(());
        }
        let names = self.columns.indices.keys();
        let mut table = TableBuilder::new(&self.columns.table, names.clone().cloned());
        let cells = names
            .map(|name| {
                if let Some(value) = fields.get(name) {
                    return Ok(Cell::Number(value.as_str().into()));
                }
                Ok(match self.cell(name)? {
                    StoredCell::Null => Cell::Null,
                    StoredCell::Text(range) => Cell::Text(self.value(range).into()),
                    _ => Cell::Number(self.numeric_text(name)?.into()),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        table.push(cells)?;
        *self = table.finish().pop().expect("one projected row");
        Ok(())
    }

    pub(crate) fn named_values(&self) -> Result<BTreeMap<String, String>> {
        self.columns
            .indices
            .keys()
            .map(|name| {
                let value = match self.cell(name)? {
                    StoredCell::Text(range) => self.value(range),
                    _ => self.raw(name)?,
                };
                Ok((name.clone(), value.to_owned()))
            })
            .collect()
    }

    pub(crate) fn raw(&self, column: &str) -> Result<&str> {
        Ok(match self.cell(column)? {
            StoredCell::Null => "NULL",
            StoredCell::Zero => "0",
            StoredCell::Number(value) => self.value(value).trim(),
            StoredCell::Text(value) => self.value(value),
        })
    }
}

pub(crate) struct CachedSource<'a, T> {
    source: &'a T,
    tables: BTreeMap<&'static str, std::cell::OnceCell<Vec<Row>>>,
}

impl<'a, T: TableRows> CachedSource<'a, T> {
    pub(crate) fn new(source: &'a T) -> Self {
        Self {
            source,
            tables: [
                "creature",
                "creature_template",
                "creature_ai_events",
                "creature_ai_scripts",
                "generic_scripts",
                "conditions",
            ]
            .into_iter()
            .map(|name| (name, std::cell::OnceCell::new()))
            .collect(),
        }
    }
}

impl<T: TableRows> TableRows for CachedSource<'_, T> {
    fn rows(&self, table: &str) -> Result<Cow<'_, [Row]>> {
        let Some(cell) = self.tables.get(table) else {
            return self.source.rows(table);
        };
        if cell.get().is_none() {
            let rows = self.source.rows(table)?.into_owned();
            cell.set(rows).expect("source cache is initialized once");
        }
        Ok(Cow::Borrowed(cell.get().expect("initialized above")))
    }

    fn columns(&self, table: &str, columns: &[&str]) -> Result<Cow<'_, [Row]>> {
        if !self.tables.contains_key(table) {
            return self.source.columns(table, columns);
        }
        let rows = self.rows(table)?;
        if let Some(row) = rows.first() {
            for column in columns {
                row.cell(column)?;
            }
        } else {
            self.source.columns(table, columns)?;
        }
        Ok(rows)
    }

    fn source_hash(&self) -> Result<String> {
        self.source.source_hash()
    }

    fn skipped_ids(&self, table: &str) -> Result<BTreeSet<u32>> {
        self.source.skipped_ids(table)
    }

    fn source_profile_report(&self) -> Option<serde_json::Value> {
        self.source.source_profile_report()
    }
}

pub(crate) struct WorldSource {
    connection: Connection,
    profile: crate::vmangos_profile::SourceProfile,
}

impl WorldSource {
    pub(crate) fn findings_summary(&self, commit: &str) -> String {
        self.profile.summary(commit)
    }

    pub(crate) fn raw_rows(&self, table: &str) -> Result<Vec<Row>> {
        read_rows(&self.connection, table, None, &self.profile)
    }

    fn selected_rows(&self, table: &str, projection: Option<&[&str]>) -> Result<Vec<Row>> {
        // The optional bot has no stock on worlds without its source table.
        if table == "auctionhousebot" && !self.connection.table_exists(None, table)? {
            return Ok(Vec::new());
        }
        let mut rows = read_rows(&self.connection, table, projection, &self.profile)?;
        if table == "spell_template" {
            // Small schema fixtures may model only the fields read by a dependency scan.
            #[cfg(test)]
            if !self.connection.table_exists(None, "spell_effect_mod")? {
                return Ok(rows);
            }
            if let Some(first) = rows.first() {
                let columns = first
                    .columns
                    .indices
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>();
                let mods = crate::vmangos_spell::SpellMods::load(self)?;
                let custom = mods.custom_templates(&rows, &columns)?;
                rows.extend(custom);
                mods.apply(&mut rows)?;
            }
        }
        Ok(rows)
    }

    pub(crate) fn open(path: &Path) -> Result<Self> {
        let mode = if std::env::var("LYRACORE_STRICT_SOURCE_PROFILE").as_deref() == Ok("1") {
            Mode::Strict
        } else {
            Mode::Import
        };
        Self::open_with_mode(path, mode)
    }

    pub(crate) fn open_report(path: &Path) -> Result<Self> {
        Self::open_with_mode(path, Mode::Report)
    }

    fn open_with_mode(path: &Path, mode: Mode) -> Result<Self> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("open World Source {}", path.display()))?;
        connection.pragma_update(None, "trusted_schema", false)?;
        connection.pragma_update(None, "query_only", true)?;
        Ok(Self {
            connection,
            profile: SourceProfile::with_mode(mode)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(connection: Connection) -> Self {
        Self {
            connection,
            profile: crate::vmangos_profile::SourceProfile::fixture(),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_connection(&self) -> &Connection {
        &self.connection
    }
}

impl TableRows for WorldSource {
    fn rows(&self, table: &str) -> Result<Cow<'_, [Row]>> {
        self.selected_rows(table, None).map(Cow::Owned)
    }

    fn columns(&self, table: &str, columns: &[&str]) -> Result<Cow<'_, [Row]>> {
        self.selected_rows(table, Some(columns)).map(Cow::Owned)
    }

    fn skipped_ids(&self, table: &str) -> Result<BTreeSet<u32>> {
        // A family-only import may write a script reference before the AI pass,
        // or without running it at all.
        if self.profile.imports_scripts() {
            check_table(&self.connection, table)?;
            self.profile.check_table(&self.connection, table)?;
        }
        Ok(self.profile.skipped_ids(table))
    }

    fn source_profile_report(&self) -> Option<serde_json::Value> {
        Some(self.profile.report())
    }

    fn source_hash(&self) -> Result<String> {
        let path = self
            .connection
            .path()
            .filter(|path| !path.is_empty())
            .context("World Source has no file to hash")?;
        crate::dump::sha256_file(Path::new(path))
    }
}

fn read_rows(
    connection: &Connection,
    table: &str,
    requested: Option<&[&str]>,
    profile: &crate::vmangos_profile::SourceProfile,
) -> Result<Vec<Row>> {
    check_table(connection, table)?;
    profile.check_table(connection, table)?;
    let mut metadata =
        connection.prepare("SELECT name, pk FROM pragma_table_info(?1) ORDER BY pk")?;
    let metadata = metadata
        .query_map([table], |row| {
            Ok((row.get::<_, String>("name")?, row.get::<_, u32>("pk")?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let primary_key = metadata
        .iter()
        .filter(|(_, ordinal)| *ordinal > 0)
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let available = metadata
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<BTreeSet<_>>();
    let rejected = profile.rejected_keys(table);
    let columns = if let Some(requested) = requested {
        let mut columns = requested
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<BTreeSet<_>>();
        if let Some((key, _)) = &rejected {
            columns.insert((*key).to_owned());
        }
        columns.extend(primary_key.iter().cloned());
        columns.extend(
            crate::source_selection::required_columns(table)
                .iter()
                .map(|name| (*name).to_owned()),
        );
        for name in [
            "patch",
            "build",
            "patch_min",
            "patch_max",
            "build_min",
            "build_max",
            "condition_id",
        ] {
            if available.contains(name) {
                columns.insert(name.to_owned());
            }
        }
        for name in &columns {
            anyhow::ensure!(available.contains(name), "{table}.{name}: missing column");
        }
        columns
    } else {
        available
    };
    let projection = columns
        .iter()
        .map(|name| quote_identifier(name))
        .collect::<Vec<_>>()
        .join(",");
    let mut statement = connection.prepare(&format!(
        "SELECT {projection} FROM {}",
        quote_identifier(table)
    ))?;
    // Resolve the named projection once; source column ordinals are never assumed.
    let indices = columns
        .iter()
        .map(|name| statement.column_index(name))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let rejected = rejected
        .map(|(key, ids)| statement.column_index(key).map(|i| (i, ids)))
        .transpose()?;
    let mut output = TableBuilder::new(table, columns.iter().cloned());
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if let Some((index, ids)) = &rejected {
            if ids.contains(&row.get::<_, u32>(*index)?) {
                continue;
            }
        }
        let cells = indices
            .iter()
            .map(|&index| Cell::try_from(row.get::<_, Value>(index)?))
            .collect::<Result<Vec<_>>>()?;
        output.push(cells)?;
    }
    let selected = crate::source_selection::select(table, &columns, &primary_key, output.finish())?;
    if !crate::source_selection::condition_is_static(table) || selected.is_empty() {
        return Ok(selected);
    }
    let ids = selected
        .iter()
        .map(|row| row.number::<u32>("condition_id"))
        .collect::<Result<Vec<_>>>()?;
    if ids.iter().all(|&id| id == 0) {
        return Ok(selected);
    }
    let conditions = crate::source_selection::static_conditions(&read_rows(
        connection,
        "conditions",
        None,
        profile,
    )?)?;
    Ok(selected
        .into_iter()
        .zip(ids)
        .filter_map(
            |(mut row, id)| match conditions.get(&id).copied().flatten() {
                Some(false) => None,
                Some(true) => {
                    row.cells[row.columns.indices["condition_id"]] = StoredCell::Zero;
                    Some(row)
                }
                None => Some(row),
            },
        )
        .collect())
}

fn check_table(connection: &Connection, table: &str) -> Result<()> {
    let kind: String = connection
        .query_row(
            "SELECT type FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
            [table],
            |row| row.get("type"),
        )
        .with_context(|| format!("missing source table {table}"))?;
    if kind != "table" {
        bail!("{table}: expected a source table, got {kind}");
    }
    Ok(())
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[cfg(test)]
pub(crate) struct FixtureTable<'a> {
    pub name: &'a str,
    pub columns: &'a [(&'a str, &'a str)],
    pub key: &'a [&'a str],
    pub rows: &'a [&'a [(&'a str, Value)]],
}

#[cfg(test)]
pub(crate) fn sqlite_fixture(tables: &[FixtureTable<'_>]) -> Result<WorldSource> {
    let connection = Connection::open_in_memory()?;
    for table in tables {
        let mut definitions = table
            .columns
            .iter()
            .map(|(name, kind)| format!("{} {kind}", quote_identifier(name)))
            .collect::<Vec<_>>();
        if !table.key.is_empty() {
            definitions.push(format!(
                "PRIMARY KEY ({})",
                table
                    .key
                    .iter()
                    .map(|name| quote_identifier(name))
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        connection.execute_batch(&format!(
            "CREATE TABLE {} ({})",
            quote_identifier(table.name),
            definitions.join(",")
        ))?;
        for row in table.rows {
            let names = row
                .iter()
                .map(|(name, _)| quote_identifier(name))
                .collect::<Vec<_>>()
                .join(",");
            let parameters = vec!["?"; row.len()].join(",");
            connection.execute(
                &format!(
                    "INSERT INTO {} ({names}) VALUES ({parameters})",
                    quote_identifier(table.name)
                ),
                rusqlite::params_from_iter(row.iter().map(|(_, value)| value)),
            )?;
        }
    }
    connection.pragma_update(None, "trusted_schema", false)?;
    connection.pragma_update(None, "query_only", true)?;
    Ok(WorldSource::fixture(connection))
}

#[cfg(test)]
pub(crate) fn fixture_sql(schema_and_rows: &str) -> WorldSource {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(schema_and_rows).unwrap();
    connection
        .pragma_update(None, "trusted_schema", false)
        .unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
    WorldSource::fixture(connection)
}

#[cfg(test)]
pub(crate) fn script_fixture(table: &str, sql: &str) -> WorldSource {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(&format!(
            "CREATE TABLE {table} (
                id INTEGER, command INTEGER, dataint INTEGER DEFAULT 0,
                dataint2 INTEGER DEFAULT 0, dataint3 INTEGER DEFAULT 0, dataint4 INTEGER DEFAULT 0,
                datalong INTEGER DEFAULT 0, datalong2 INTEGER DEFAULT 0,
                datalong3 INTEGER DEFAULT 0, datalong4 INTEGER DEFAULT 0,
                condition_id INTEGER DEFAULT 0, data_flags INTEGER DEFAULT 0,
                delay INTEGER DEFAULT 0, priority INTEGER DEFAULT 0, target_type INTEGER DEFAULT 0,
                target_param1 INTEGER DEFAULT 0, target_param2 INTEGER DEFAULT 0,
                x REAL DEFAULT 0, y REAL DEFAULT 0, z REAL DEFAULT 0, o REAL DEFAULT 0);
            {sql}"
        ))
        .unwrap();
    WorldSource {
        connection,
        profile: SourceProfile::with_mode(Mode::Import).unwrap(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_reads_reordered_columns_and_checks_requested_types() {
        let sqlite = sqlite_fixture(&[FixtureTable {
            name: "example",
            columns: &[
                ("name", "TEXT"),
                ("entry", "INTEGER"),
                ("optional", "INTEGER"),
            ],
            key: &[],
            rows: &[&[
                ("entry", Value::Integer(42)),
                ("name", Value::Text("O'Brien".into())),
            ]],
        }])
        .unwrap();
        let sqlite_rows = sqlite.rows("example").unwrap();
        let row = &sqlite_rows[0];
        assert_eq!(row.number::<u32>("entry").unwrap(), 42);
        assert_eq!(row.text("name").unwrap(), "O'Brien");
        assert_eq!(
            row.number::<u32>("name").unwrap_err().to_string(),
            "example.name: expected a number"
        );
        assert_eq!(
            row.text("entry").unwrap_err().to_string(),
            "example.entry: expected text"
        );
        assert_eq!(
            row.number::<u32>("optional").unwrap_err().to_string(),
            "example.optional: expected a number"
        );
        assert!(row
            .number::<u32>("missing")
            .unwrap_err()
            .to_string()
            .contains("example.missing"));
    }

    #[test]
    fn combined_cache_keeps_patch_selection_and_checked_projection() {
        let source = sqlite_fixture(&[FixtureTable {
            name: "creature_template",
            columns: &[("entry", "INTEGER"), ("patch", "INTEGER"), ("name", "TEXT")],
            key: &["entry", "patch"],
            rows: &[
                &[
                    ("entry", Value::Integer(1)),
                    ("patch", Value::Integer(9)),
                    ("name", Value::Text("old".into())),
                ],
                &[
                    ("entry", Value::Integer(1)),
                    ("patch", Value::Integer(10)),
                    ("name", Value::Text("selected".into())),
                ],
            ],
        }])
        .unwrap();
        let cached = CachedSource::new(&source);
        assert_eq!(
            cached.columns("creature_template", &["name"]).unwrap()[0]
                .text("name")
                .unwrap(),
            "selected"
        );
        assert_eq!(cached.rows("creature_template").unwrap().len(), 1);
        assert_eq!(
            cached
                .columns("creature_template", &["missing"])
                .unwrap_err()
                .to_string(),
            "creature_template.missing: missing column"
        );
        assert_eq!(
            cached.rows("missing").unwrap_err().to_string(),
            "missing source table missing"
        );
    }

    #[test]
    fn sqlite_selection_uses_named_primary_key_columns() {
        let source = sqlite_fixture(&[FixtureTable {
            name: "item_template",
            columns: &[("name", "TEXT"), ("patch", "INTEGER"), ("entry", "INTEGER")],
            key: &["entry", "patch"],
            rows: &[
                &[
                    ("entry", Value::Integer(4)),
                    ("patch", Value::Integer(9)),
                    ("name", Value::Text("old".into())),
                ],
                &[
                    ("name", Value::Text("current".into())),
                    ("entry", Value::Integer(4)),
                    ("patch", Value::Integer(10)),
                ],
            ],
        }])
        .unwrap();
        let rows = source.rows("item_template").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text("name").unwrap(), "current");
    }

    #[test]
    fn projection_keeps_selection_keys_and_refuses_missing_columns() {
        let source = sqlite_fixture(&[FixtureTable {
            name: "item_template",
            columns: &[("entry", "INTEGER"), ("patch", "INTEGER"), ("name", "TEXT")],
            key: &["entry", "patch"],
            rows: &[
                &[
                    ("entry", Value::Integer(4)),
                    ("patch", Value::Integer(9)),
                    ("name", Value::Text("old".into())),
                ],
                &[
                    ("entry", Value::Integer(4)),
                    ("patch", Value::Integer(10)),
                    ("name", Value::Text("selected".into())),
                ],
            ],
        }])
        .unwrap();
        let rows = source.columns("item_template", &["name"]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text("name").unwrap(), "selected");
        assert_eq!(rows[0].number::<u32>("entry").unwrap(), 4);
        assert_eq!(
            source
                .columns("item_template", &["missing"])
                .unwrap_err()
                .to_string(),
            "item_template.missing: missing column"
        );
    }

    #[test]
    fn sqlite_file_is_read_only_and_does_not_create_a_missing_file() {
        let path = std::env::temp_dir().join(format!("world-source-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let error = WorldSource::open(&path)
            .err()
            .expect("missing World Source must fail to open");
        assert_eq!(
            error.to_string(),
            format!("open World Source {}", path.display())
        );
        assert_eq!(
            error
                .downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::CannotOpen)
        );
        assert!(!path.exists());
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch("CREATE TABLE example (entry INTEGER); INSERT INTO example VALUES (42); CREATE VIEW indirect AS SELECT * FROM example;").unwrap();
        drop(connection);
        let source = WorldSource::open(&path).unwrap();
        assert!(source
            .rows("example")
            .unwrap_err()
            .to_string()
            .contains("unapproved source table"));
        assert_eq!(
            source.rows("indirect").unwrap_err().to_string(),
            "indirect: expected a source table, got view"
        );
        let connection = source.fixture_connection();
        assert_eq!(
            connection
                .query_row("SELECT entry FROM example", [], |row| row
                    .get::<_, u32>("entry"))
                .unwrap(),
            42
        );
        assert_eq!(
            connection
                .execute("DELETE FROM example", [])
                .unwrap_err()
                .to_string(),
            "attempt to write a readonly database"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn numeric_access_refuses_overflow_fractional_integers_and_blob_cells() {
        let source = sqlite_fixture(&[FixtureTable {
            name: "example",
            columns: &[("number", "REAL")],
            key: &[],
            rows: &[&[("number", Value::Real(1.5))]],
        }])
        .unwrap();
        assert_eq!(
            source.rows("example").unwrap()[0]
                .number::<u32>("number")
                .unwrap_err()
                .to_string(),
            "example.number: invalid u32"
        );
        let source = sqlite_fixture(&[FixtureTable {
            name: "example",
            columns: &[("number", "INTEGER")],
            key: &[],
            rows: &[&[("number", Value::Integer(256))]],
        }])
        .unwrap();
        assert_eq!(
            source.rows("example").unwrap()[0]
                .number::<u8>("number")
                .unwrap_err()
                .to_string(),
            "example.number: invalid u8"
        );
        assert_eq!(
            Cell::try_from(Value::Blob(vec![1]))
                .unwrap_err()
                .to_string(),
            "unsupported World Source value type"
        );
    }

    #[test]
    fn pinned_profile_keeps_taxi_joins_available_by_build_5875() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "CREATE TABLE taxi_path_transitions (in_path INTEGER, out_path INTEGER, in_node INTEGER, out_node INTEGER, comment TEXT, build_min INTEGER, PRIMARY KEY(in_path,out_path));
             INSERT INTO taxi_path_transitions VALUES (499,482,20,1,'Everlook via Valormok',5875),(499,483,21,2,NULL,5876);",
        ).unwrap();
        let source = WorldSource {
            connection,
            profile: SourceProfile::load().unwrap(),
        };
        let rows = source.rows("taxi_path_transitions").unwrap();
        assert_eq!(rows.len(), 1);
        for (key, expected) in [
            ("in_path", 499),
            ("out_path", 482),
            ("in_node", 20),
            ("out_node", 1),
        ] {
            assert_eq!(rows[0].number::<u32>(key).unwrap(), expected);
        }
    }

    fn profiled_fixture(sql: &str, mode: Mode) -> WorldSource {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(sql).unwrap();
        WorldSource {
            connection,
            profile: SourceProfile::with_mode(mode).unwrap(),
        }
    }

    #[test]
    fn snapshot_drift_skips_whole_scripts_and_counts_once_across_projections() {
        let source = script_fixture(
            "generic_scripts",
            "INSERT INTO generic_scripts(id,command,dataint) VALUES
                (7,0,0),(7,10,32),(7,10,32),(8,0,32),(9,10,16);",
        );
        let cached = CachedSource::new(&source);
        assert_eq!(
            source
                .columns("generic_scripts", &["command"])
                .unwrap()
                .len(),
            2
        );
        let ids = cached
            .rows("generic_scripts")
            .unwrap()
            .iter()
            .map(|r| r.number::<u32>("id").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, [8, 9]);
        assert_eq!(
            cached.skipped_ids("generic_scripts").unwrap(),
            BTreeSet::from([7])
        );
        assert_eq!(
            cached.source_profile_report().unwrap()["findings"],
            serde_json::json!([{
                "classification":"unapproved", "code":"source-profile.unapproved",
                "table":"generic_scripts", "column":"dataint", "value":32,
                "occurrences":2, "source_ids":[7]
            }])
        );
        assert_eq!(
            source.findings_summary("abc"),
            "World Source findings for abc: You can continue. Unsupported values: 1. Script or condition IDs skipped: 1. Affected tables: generic_scripts. Some interactions may be incomplete."
        );
    }

    #[test]
    fn source_summary_counts_the_omitted_trigger_once_for_three_unknown_values() {
        let source = script_fixture(
            "areatrigger_scripts",
            "INSERT INTO areatrigger_scripts(id,command,target_type) VALUES (762,998,999),(762,999,999);",
        );
        assert_eq!(
            source.skipped_ids("areatrigger_scripts").unwrap(),
            BTreeSet::from([762])
        );
        let summary = source.findings_summary("abc");
        assert!(summary.contains("Unsupported values: 3. Script or condition IDs skipped: 1."));
        assert!(summary.contains("Morridune summon"));
    }

    #[test]
    fn snapshot_drift_rejects_template_flags_but_keeps_report_rows() {
        let sql = "CREATE TABLE gameobject_template (
                entry INTEGER, patch INTEGER, flags INTEGER, type INTEGER, size REAL,
                icon TEXT, name TEXT, script_name TEXT, displayId INTEGER, faction INTEGER,
                maxgold INTEGER, mingold INTEGER,
                data0 INTEGER, data1 INTEGER, data2 INTEGER, data3 INTEGER, data4 INTEGER,
                data5 INTEGER, data6 INTEGER, data7 INTEGER, data8 INTEGER, data9 INTEGER,
                data10 INTEGER, data11 INTEGER, data12 INTEGER, data13 INTEGER, data14 INTEGER,
                data15 INTEGER, data16 INTEGER, data17 INTEGER, data18 INTEGER, data19 INTEGER,
                data20 INTEGER, data21 INTEGER, data22 INTEGER, data23 INTEGER,
                PRIMARY KEY(entry,patch));
             INSERT INTO gameobject_template(entry,patch,flags) VALUES
                (1,0,0),(1,10,128),(2,0,1);";
        let source = profiled_fixture(sql, Mode::Import);
        let error = source
            .columns("gameobject_template", &["entry"])
            .unwrap_err()
            .to_string();
        let finding: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(finding["table"], "gameobject_template");
        assert_eq!(finding["column"], "flags");
        assert_eq!(finding["values"], serde_json::json!([128]));
        assert!(error.contains("report") && error.contains("without --latest"));

        let report = profiled_fixture(sql, Mode::Report);
        let rows = report.raw_rows("gameobject_template").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|row| row.number::<u32>("flags").unwrap() == 128));
    }

    #[test]
    fn snapshot_drift_skips_only_rejected_conditions() {
        let sql = "CREATE TABLE conditions (condition_entry INTEGER, type INTEGER, value1 INTEGER,
               value2 INTEGER, value3 INTEGER, value4 INTEGER, flags INTEGER);
             INSERT INTO conditions VALUES (1,999,0,0,0,0,0),(2,32,0,0,0,0,0);";
        let source = profiled_fixture(sql, Mode::Import);
        let rows = source.columns("conditions", &["type"]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].number::<i64>("type").unwrap(), 32);
        assert_eq!(
            source.source_profile_report().unwrap()["findings"][0]["source_ids"],
            serde_json::json!([1])
        );
        assert_eq!(
            profiled_fixture(sql, Mode::Report)
                .raw_rows("conditions")
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn snapshot_drift_never_relaxes_schema_checks() {
        let source = profiled_fixture(
            "CREATE TABLE conditions (condition_entry INTEGER, flags INTEGER);",
            Mode::Import,
        );
        assert!(source
            .rows("conditions")
            .unwrap_err()
            .to_string()
            .contains("conditions.type: missing column"));
        assert!(source
            .rows("generic_scripts")
            .unwrap_err()
            .to_string()
            .contains("missing source table generic_scripts"));
        source
            .connection
            .execute("ALTER TABLE conditions ADD COLUMN type TEXT", [])
            .unwrap();
        assert!(source
            .rows("conditions")
            .unwrap_err()
            .to_string()
            .contains("conditions.type: expected integer, got TEXT"));
    }

    #[test]
    fn snapshot_drift_strict_mode_refuses_the_first_violation() {
        let source = profiled_fixture(
            "CREATE TABLE conditions (condition_entry INTEGER, type INTEGER, value1 INTEGER,
               value2 INTEGER, value3 INTEGER, value4 INTEGER, flags INTEGER);
             INSERT INTO conditions VALUES (1,999,0,0,0,0,16);",
            Mode::Strict,
        );
        let error = source.rows("conditions").unwrap_err().to_string();
        let finding: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(finding["column"], "type");
        assert_eq!(finding["values"], serde_json::json!([999]));
    }

    #[test]
    fn profiled_reads_reject_unapproved_conditions_before_row_selection() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE conditions (condition_entry INTEGER, type INTEGER, value1 INTEGER, value2 INTEGER, value3 INTEGER, value4 INTEGER, flags INTEGER); INSERT INTO conditions VALUES (1,999,0,0,0,0,0);").unwrap();
        let source = WorldSource {
            connection,
            profile: SourceProfile::load().unwrap(),
        };
        let error = source.rows("conditions").unwrap_err().to_string();
        let finding: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(finding["table"], "conditions");
        assert_eq!(finding["values"], serde_json::json!([999]));
    }
}
