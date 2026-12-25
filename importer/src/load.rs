//! The base import's row builder: rows named by column, encoded as BSATN against the published
//! Module definition for its `load_rows` reducer. ADR 0011 §3 and §4 hold the design.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use serde_json::Value as Json;

/// A value a family names for a column. The published column type decides its encoding.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Int(i128),
    Float(f64),
    Text(String),
    Bool(bool),
    I32s(Vec<i32>),
    F32s(Vec<f32>),
    Bytes(Vec<u8>),
}

impl Value {
    /// Reads a World Source number as its literal: an integer, else a float.
    pub(crate) fn numeric(text: &str) -> Result<Self> {
        if let Ok(n) = text.parse::<i128>() {
            return Ok(Self::Int(n));
        }
        text.parse::<f64>()
            .map(Self::Float)
            .with_context(|| format!("{text:?} is not a number"))
    }
}

macro_rules! int_value {
    ($($ty:ty),*) => {$(
        impl From<$ty> for Value {
            fn from(value: $ty) -> Self {
                Self::Int(i128::from(value))
            }
        }
    )*};
}
int_value!(u8, u16, u32, u64, i8, i16, i32, i64);

impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Self::Int(value as i128)
    }
}

impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Self::Float(f64::from(value))
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<Vec<f32>> for Value {
    fn from(value: Vec<f32>) -> Self {
        Self::F32s(value)
    }
}

impl From<Vec<u8>> for Value {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

#[cfg(test)]
fn value_text(value: &Value) -> String {
    match value {
        Value::Int(n) => n.to_string(),
        Value::Float(x) if f64::from(*x as f32) == *x => (*x as f32).to_string(),
        Value::Float(x) => x.to_string(),
        Value::Text(text) => format!("'{}'", text.replace('\'', "''")),
        Value::Bool(b) => b.to_string(),
        Value::I32s(values) => format!("{values:?}"),
        Value::F32s(values) => format!("{values:?}"),
        Value::Bytes(bytes) => format!("0x{}", hex_text(bytes)),
    }
}

/// The rows `loads` hold for `table`, each as `Row::text` renders it.
#[cfg(test)]
pub(crate) fn loaded_text(loads: &[TableLoad], table: &str) -> Vec<String> {
    loads
        .iter()
        .filter(|load| load.table == table)
        .flat_map(TableLoad::text)
        .collect()
}

#[cfg(test)]
pub(crate) fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter().map(Row::text).collect()
}

/// One row named by column. A column it leaves out takes its published default.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Row(Vec<(&'static str, Value)>);

/// Allocates exactly the listed cells; build a table of many rows this way.
impl<const N: usize> From<[(&'static str, Value); N]> for Row {
    fn from(cells: [(&'static str, Value); N]) -> Self {
        Self(cells.into())
    }
}

impl Row {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub(crate) fn with(mut self, column: &'static str, value: impl Into<Value>) -> Self {
        self.0.push((column, value.into()));
        self
    }

    /// This row with `column` named as `value`, in place of any value it named before.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn set(mut self, column: &'static str, value: impl Into<Value>) -> Self {
        self.0.retain(|(name, _)| *name != column);
        self.with(column, value)
    }

    pub(crate) fn replace_value(&mut self, column: &str, value: impl Into<Value>) {
        let (_, old) = self
            .0
            .iter_mut()
            .find(|(name, _)| *name == column)
            .expect("existing column");
        *old = value.into();
    }

    /// The row's values in naming order, as one SQL `VALUES` tuple renders them.
    #[cfg(test)]
    pub(crate) fn values_text(&self) -> String {
        let values: Vec<_> = self.0.iter().map(|(_, value)| value_text(value)).collect();
        format!("({})", values.join(","))
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        self.0
            .iter()
            .map(|(column, value)| format!("{column}={}", value_text(value)))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// This row with every column `other` names added.
    #[must_use]
    pub(crate) fn and(mut self, other: &Row) -> Self {
        self.0.extend(other.0.iter().cloned());
        self
    }

    pub(crate) fn get(&self, column: &str) -> Option<&Value> {
        self.0
            .iter()
            .find_map(|(name, value)| (*name == column).then_some(value))
    }
}

/// Every row a base import of `family` stores in `table`. Its first batch clears the rows the
/// family owns there, or only those of the listed `scope` keys, so the table reloads as a unit
/// and a rerun repairs a partial load.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TableLoad {
    pub(crate) family: &'static str,
    pub(crate) table: &'static str,
    pub(crate) rows: Vec<Row>,
    pub(crate) scope: Option<Vec<u64>>,
    /// The most rows one call carries, below the byte budget, for a table whose rows are slow
    /// to insert.
    pub(crate) rows_per_call: Option<usize>,
}

/// The rows a plan loads, for its Import Family stamp.
pub(crate) fn row_count(loads: &[TableLoad]) -> u64 {
    loads.iter().map(|load| load.rows.len() as u64).sum()
}

impl TableLoad {
    pub(crate) fn new(family: &'static str, table: &'static str, mut rows: Vec<Row>) -> Self {
        // The plan holds every table's rows at once, so the spare capacity `with` leaves adds up.
        for row in &mut rows {
            row.0.shrink_to_fit();
        }
        Self {
            family,
            table,
            rows,
            scope: None,
            rows_per_call: None,
        }
    }

    #[must_use]
    pub(crate) fn at_most(self, rows_per_call: usize) -> Self {
        Self {
            rows_per_call: Some(rows_per_call),
            ..self
        }
    }

    /// A load whose first batch replaces only the stored rows of the `scope` keys, such as the
    /// spells an `--only` import names; the table's `load_rows` arm names what a key is.
    pub(crate) fn scoped(
        family: &'static str,
        table: &'static str,
        rows: Vec<Row>,
        scope: impl IntoIterator<Item = u64>,
    ) -> Self {
        let mut scope: Vec<u64> = scope.into_iter().collect();
        scope.sort_unstable();
        scope.dedup();
        Self {
            scope: Some(scope),
            ..Self::new(family, table, rows)
        }
    }

    /// The dry run's line for this load: what its first batch replaces.
    pub(crate) fn dry_run_line(&self) -> String {
        let replaced = match self.scope.as_deref() {
            None => "the rows the family owns".to_owned(),
            Some(keys) if keys.len() <= 8 => format!(
                "only the stored rows of scope {}",
                keys.iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(keys) => format!("only the stored rows of {} scopes", keys.len()),
        };
        format!(
            "-- load_rows {} {}: {} rows; the first batch replaces {replaced}.",
            self.family,
            self.table,
            self.rows.len()
        )
    }

    /// Each row as `column=value,...` in naming order, text quoted as SQL quotes it.
    #[cfg(test)]
    pub(crate) fn text(&self) -> Vec<String> {
        self.rows.iter().map(Row::text).collect()
    }

    /// One SQL `INSERT` per row, for a Module test that takes fixture rows as SQL.
    #[cfg(test)]
    pub(crate) fn insert_sql(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| {
                let (columns, values): (Vec<_>, Vec<_>) = row
                    .0
                    .iter()
                    .map(|(column, value)| (*column, value_text(value)))
                    .unzip();
                format!(
                    "INSERT INTO {} ({}) VALUES ({})",
                    self.table,
                    columns.join(","),
                    values.join(",")
                )
            })
            .collect()
    }
}

/// The arguments of one `load_rows` call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Batch {
    pub(crate) family: &'static str,
    pub(crate) table: &'static str,
    pub(crate) mode: Mode,
    pub(crate) row_count: usize,
    /// The BSATN of `Vec<Row>`.
    pub(crate) rows: Vec<u8>,
}

/// The Module's `LoadMode`; SpacetimeDB 2.14 publishes its variant names in snake case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mode {
    Clear,
    Insert,
    Scoped(Vec<u64>),
}

impl Mode {
    const VARIANTS: [&str; 3] = ["clear", "insert", "scoped"];

    pub(crate) fn json(&self) -> Json {
        match self {
            Self::Clear => serde_json::json!({ Self::VARIANTS[0]: [] }),
            Self::Insert => serde_json::json!({ Self::VARIANTS[1]: [] }),
            Self::Scoped(keys) => serde_json::json!({ Self::VARIANTS[2]: keys }),
        }
    }
}

/// The reducer and parameters this importer calls, which the published Module must declare.
pub(crate) const LOAD_ROWS: (&str, [&str; 4]) = ("load_rows", ["family", "table", "mode", "rows"]);

#[derive(Debug, Default)]
pub(crate) struct Published {
    pub(crate) tables: BTreeMap<String, Vec<Column>>,
    load_rows: Option<Signature>,
    /// Each reducer's parameter names, in order.
    reducers: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, PartialEq)]
struct Signature {
    params: Vec<String>,
    modes: Vec<String>,
}

/// A published column in stored order. `default` is the declared default's BSATN.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Column {
    pub(crate) name: String,
    ty: ColumnType,
    default: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnType {
    Bool,
    U8,
    U16,
    U32,
    U64,
    U128,
    I8,
    I16,
    I32,
    I64,
    I128,
    F32,
    F64,
    String,
    I32s,
    F32s,
    Bytes,
    OptionalBytes,
    OptionalF32s,
    /// A SpacetimeDB `Timestamp`, which a row names as its microseconds since the Unix epoch.
    Timestamp,
    /// A column only its published default can fill.
    Composite,
}

impl Published {
    /// Reads a V10 Module definition, as `/schema?version=10` returns it.
    pub(crate) fn read(definition: &Json) -> Result<Self> {
        let section = |kind: &str| {
            definition["sections"]
                .as_array()
                .and_then(|sections| sections.iter().find_map(|section| section.get(kind)))
                .with_context(|| format!("the Module definition has no {kind} section"))
        };
        let types = section("Typespace")?["types"]
            .as_array()
            .context("the Module definition has no types")?;
        let tables = section("Tables")?
            .as_array()
            .context("the Module definition tables are not a list")?
            .iter()
            .map(|table| table_columns(table, types))
            .collect::<Result<_>>()?;
        let reducer_defs: Vec<&Json> = section("Reducers")
            .ok()
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .collect();
        let load_rows = reducer_defs
            .iter()
            .find(|reducer| reducer["source_name"] == LOAD_ROWS.0)
            .map(|reducer| signature(&reducer["params"]["elements"], types))
            .transpose()?;
        let reducers = reducer_defs
            .iter()
            .filter_map(|reducer| {
                let name = reducer["source_name"].as_str()?;
                let params = element_names(&reducer["params"]["elements"]).ok()?;
                Some((name.to_owned(), params))
            })
            .collect();
        Ok(Self {
            tables,
            load_rows,
            reducers,
        })
    }

    /// Refuses a Module without `name(params)`, so a mismatched Module fails before any write.
    pub(crate) fn require_reducer(&self, name: &str, params: &[&str]) -> Result<()> {
        if self.reducers.get(name).is_some_and(|published| {
            published
                .iter()
                .map(String::as_str)
                .eq(params.iter().copied())
        }) {
            return Ok(());
        }
        bail!(
            "the Shard's Module has no {name}({}) reducer, so it does not match this importer: publish the Module from this importer's checkout, then import",
            params.join(", ")
        )
    }

    /// The BSATN of one `table` row. Refuses a name the published table lacks and an omitted
    /// column without a published default.
    pub(crate) fn encode(&self, table: &str, row: &Row) -> Result<Vec<u8>> {
        let columns = self.tables.get(table).with_context(|| {
            format!("the Shard's Module has no table {table}: publish the Module from this importer's checkout, then import")
        })?;
        encode_row(table, columns, row)
    }

    /// Refuses a Module whose `load_rows` parameter names or `LoadMode` variant names differ
    /// from the ones this importer sends.
    pub(crate) fn require_load_rows(&self) -> Result<()> {
        let (name, params) = LOAD_ROWS;
        let expected = Signature {
            params: params.map(str::to_owned).to_vec(),
            modes: Mode::VARIANTS.map(str::to_owned).to_vec(),
        };
        if self.load_rows.as_ref() == Some(&expected) {
            return Ok(());
        }
        bail!(
            "the Shard's Module has no {name}({}) reducer with modes {} and {}, so it does not match this importer: publish the Module from this importer's checkout, then import",
            params.join(", "),
            Mode::VARIANTS[..Mode::VARIANTS.len() - 1].join(", "),
            Mode::VARIANTS[Mode::VARIANTS.len() - 1]
        )
    }

    /// Encodes `load` as `load_rows` batches of at most `batch_bytes` BSATN each. Refuses a name
    /// the published table lacks and an omitted column without a published default.
    pub(crate) fn batches(&self, load: &TableLoad, batch_bytes: usize) -> Result<Vec<Batch>> {
        let TableLoad {
            family,
            table,
            rows,
            scope,
            rows_per_call,
        } = load;
        let rows_per_call = rows_per_call.unwrap_or(usize::MAX);
        let columns = self.tables.get(*table).with_context(|| {
            format!("the Shard's Module has no table {table}: publish the Module from this importer's checkout, then import")
        })?;
        let mut batches: Vec<Batch> = Vec::new();
        let first = scope.clone().map_or(Mode::Clear, Mode::Scoped);
        // A scoped batch's keys travel as JSON beside its rows, which travel as hex at two
        // characters a byte, so they take half their length from that batch's row bytes.
        let keys = match &first {
            Mode::Scoped(_) => first.json().to_string().len().div_ceil(2),
            _ => 0,
        };
        let mut budget = batch_bytes.checked_sub(keys).filter(|budget| *budget > 4).with_context(|| {
            format!("the {table} load lists {} scope keys, more than one load_rows call carries; list fewer", scope.as_ref().map_or(0, Vec::len))
        })?;
        let mut open = Batch::new(family, table, first);
        for row in rows {
            let encoded = encode_row(table, columns, row)?;
            if 4 + encoded.len() > batch_bytes {
                bail!(
                    "a {table} row encodes to {} bytes, more than one load_rows batch carries",
                    encoded.len()
                );
            }
            // Only a scoped batch can go out empty, when its keys leave no room for the row.
            if open.rows.len() + encoded.len() > budget || open.row_count == rows_per_call {
                batches.push(open.finish());
                open = Batch::new(family, table, Mode::Insert);
                budget = batch_bytes;
            }
            open.rows.extend_from_slice(&encoded);
            open.row_count += 1;
        }
        batches.push(open.finish());
        Ok(batches)
    }
}

impl Batch {
    fn new(family: &'static str, table: &'static str, mode: Mode) -> Self {
        Self {
            family,
            table,
            mode,
            row_count: 0,
            rows: vec![0; 4],
        }
    }

    fn finish(mut self) -> Self {
        let count = u32::try_from(self.row_count).expect("a batch fits its bytes, so its count");
        self.rows[..4].copy_from_slice(&count.to_le_bytes());
        self
    }
}

fn table_columns(table: &Json, types: &[Json]) -> Result<(String, Vec<Column>)> {
    let name = table["source_name"]
        .as_str()
        .context("a table has no name")?;
    let row = table["product_type_ref"]
        .as_u64()
        .and_then(|at| types.get(usize::try_from(at).ok()?))
        .with_context(|| format!("{name} has no row type"))?;
    let elements = row["Product"]["elements"]
        .as_array()
        .with_context(|| format!("{name} rows are not a product"))?;
    let mut defaults: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    for default in table["default_values"].as_array().into_iter().flatten() {
        let column = default["col_id"]
            .as_u64()
            .with_context(|| format!("{name} has a default without a column"))?;
        let bytes = default["value"]
            .as_str()
            .and_then(hex_bytes)
            .with_context(|| format!("{name} column {column} has an unreadable default"))?;
        defaults.insert(column, bytes);
    }
    let names =
        element_names(&row["Product"]["elements"]).with_context(|| format!("table {name}"))?;
    let columns = names
        .into_iter()
        .zip(elements)
        .enumerate()
        .map(|(at, (column, element))| Column {
            name: column,
            ty: column_type(&element["algebraic_type"]),
            default: defaults.remove(&(at as u64)),
        })
        .collect();
    Ok((name.to_owned(), columns))
}

fn signature(params: &Json, types: &[Json]) -> Result<Signature> {
    let names = element_names(params).context("reducer load_rows")?;
    let mut mode = params
        .as_array()
        .and_then(|params| params.iter().find(|param| param["name"]["some"] == "mode"))
        .map_or(&Json::Null, |param| &param["algebraic_type"]);
    while let Some(at) = mode["Ref"].as_u64() {
        mode = usize::try_from(at)
            .ok()
            .and_then(|at| types.get(at))
            .context("load_rows mode names a missing type")?;
    }
    let modes = match mode["Sum"]["variants"].as_array() {
        Some(variants) => variants
            .iter()
            .map(|variant| {
                variant["name"]["some"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect(),
        None => Vec::new(),
    };
    Ok(Signature {
        params: names,
        modes,
    })
}

fn element_names(elements: &Json) -> Result<Vec<String>> {
    elements
        .as_array()
        .context("the elements are not a list")?
        .iter()
        .map(|element| {
            element["name"]["some"]
                .as_str()
                .map(str::to_owned)
                .context("an element has no name")
        })
        .collect()
}

fn column_type(ty: &Json) -> ColumnType {
    let Some((kind, _)) = ty.as_object().and_then(|kind| kind.iter().next()) else {
        return ColumnType::Composite;
    };
    match kind.as_str() {
        "Bool" => ColumnType::Bool,
        "U8" => ColumnType::U8,
        "U16" => ColumnType::U16,
        "U32" => ColumnType::U32,
        "U64" => ColumnType::U64,
        "U128" => ColumnType::U128,
        "I8" => ColumnType::I8,
        "I16" => ColumnType::I16,
        "I32" => ColumnType::I32,
        "I64" => ColumnType::I64,
        "I128" => ColumnType::I128,
        "F32" => ColumnType::F32,
        "F64" => ColumnType::F64,
        "String" => ColumnType::String,
        "Array" => match ty["Array"]
            .as_object()
            .and_then(|inner| inner.keys().next())
        {
            Some(inner) if inner == "I32" => ColumnType::I32s,
            Some(inner) if inner == "F32" => ColumnType::F32s,
            Some(inner) if inner == "U8" => ColumnType::Bytes,
            _ => ColumnType::Composite,
        },
        "Sum"
            if matches!(ty["Sum"]["variants"].as_array().map(Vec::as_slice), Some([some,none])
            if some["name"]["some"]=="some" && none["name"]["some"]=="none"
            && matches!(column_type(&some["algebraic_type"]), ColumnType::Bytes | ColumnType::F32s)
            && none["algebraic_type"]["Product"]["elements"].as_array().is_some_and(Vec::is_empty)) =>
        {
            if column_type(&ty["Sum"]["variants"][0]["algebraic_type"]) == ColumnType::Bytes {
                ColumnType::OptionalBytes
            } else {
                ColumnType::OptionalF32s
            }
        }
        "Product" if is_timestamp(&ty["Product"]) => ColumnType::Timestamp,
        _ => ColumnType::Composite,
    }
}

fn is_timestamp(product: &Json) -> bool {
    matches!(
        product["elements"].as_array().map(Vec::as_slice),
        Some([only]) if only["name"]["some"] == "__timestamp_micros_since_unix_epoch__"
            && only["algebraic_type"].get("I64").is_some()
    )
}

fn encode_row(table: &str, columns: &[Column], row: &Row) -> Result<Vec<u8>> {
    let mut named: BTreeMap<&str, &Value> = BTreeMap::new();
    for (name, value) in &row.0 {
        if named.insert(name, value).is_some() {
            bail!("{table}.{name} is named twice in one row");
        }
        if !columns.iter().any(|column| column.name == *name) {
            bail!("the Shard's Module has no column {table}.{name}: publish the Module from this importer's checkout, then import");
        }
    }
    let mut bytes = Vec::new();
    for column in columns {
        match (named.get(column.name.as_str()), &column.default) {
            (Some(value), _) => encode_value(&mut bytes, column.ty, value)
                .with_context(|| format!("{table}.{} cannot hold {value:?}", column.name))?,
            (None, Some(default)) => bytes.extend_from_slice(default),
            (None, None) => bail!(
                "{table}.{} has no published default, and the importer names no value for it",
                column.name
            ),
        }
    }
    Ok(bytes)
}

fn encode_value(out: &mut Vec<u8>, ty: ColumnType, value: &Value) -> Result<()> {
    macro_rules! int {
        ($ty:ty, $n:expr) => {
            out.extend_from_slice(&<$ty>::try_from($n)?.to_le_bytes())
        };
    }
    match (ty, value) {
        (ColumnType::Bool, Value::Bool(b)) => out.push(u8::from(*b)),
        (ColumnType::U8, Value::Int(n)) => int!(u8, *n),
        (ColumnType::U16, Value::Int(n)) => int!(u16, *n),
        (ColumnType::U32, Value::Int(n)) => int!(u32, *n),
        (ColumnType::U64, Value::Int(n)) => int!(u64, *n),
        (ColumnType::U128, Value::Int(n)) => int!(u128, *n),
        (ColumnType::I8, Value::Int(n)) => int!(i8, *n),
        (ColumnType::I16, Value::Int(n)) => int!(i16, *n),
        (ColumnType::I32, Value::Int(n)) => int!(i32, *n),
        (ColumnType::I64 | ColumnType::Timestamp, Value::Int(n)) => int!(i64, *n),
        (ColumnType::I128, Value::Int(n)) => out.extend_from_slice(&n.to_le_bytes()),
        (ColumnType::F32, Value::Float(x)) => out.extend_from_slice(&(*x as f32).to_le_bytes()),
        (ColumnType::F64, Value::Float(x)) => out.extend_from_slice(&x.to_le_bytes()),
        (ColumnType::F32, Value::Int(n)) => out.extend_from_slice(&(*n as f32).to_le_bytes()),
        (ColumnType::F64, Value::Int(n)) => out.extend_from_slice(&(*n as f64).to_le_bytes()),
        (ColumnType::String, Value::Text(text)) => {
            let length = u32::try_from(text.len()).context("the text is over 4 GiB")?;
            out.extend_from_slice(&length.to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        (ColumnType::I32s, Value::I32s(values)) => {
            let length = u32::try_from(values.len()).context("the array is over 4 Gi long")?;
            out.extend_from_slice(&length.to_le_bytes());
            for value in values {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        (ColumnType::F32s, Value::F32s(values)) => {
            let length = u32::try_from(values.len()).context("the array is over 4 Gi long")?;
            out.extend_from_slice(&length.to_le_bytes());
            for value in values {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        (ColumnType::OptionalF32s, Value::F32s(_)) => {
            out.push(0);
            encode_value(out, ColumnType::F32s, value)?;
        }
        (ColumnType::OptionalBytes, Value::Bytes(_)) => {
            out.push(0);
            encode_value(out, ColumnType::Bytes, value)?;
        }
        (ColumnType::Bytes, Value::Bytes(bytes)) => {
            let length = u32::try_from(bytes.len()).context("the bytes are over 4 GiB")?;
            out.extend_from_slice(&length.to_le_bytes());
            out.extend_from_slice(bytes);
        }
        (ty, _) => bail!("the column is a {ty:?}"),
    }
    Ok(())
}

fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

pub(crate) fn hex_text(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0xf)]));
    }
    text
}

/// Sends `loads` to a test Shard the way an import does.
#[cfg(test)]
pub(crate) fn load_into(node: &lyracore_test_support::Standalone, loads: &[TableLoad]) {
    let published = Published::read(&node.describe()).unwrap();
    published.require_load_rows().unwrap();
    for load in loads {
        for batch in published
            .batches(load, crate::shard::LOAD_BATCH_BYTES)
            .unwrap()
        {
            node.assert_call(
                LOAD_ROWS.0,
                &[
                    &Json::from(batch.family).to_string(),
                    &Json::from(batch.table).to_string(),
                    &batch.mode.json().to_string(),
                    &Json::from(hex_text(&batch.rows)).to_string(),
                ],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn navigation_mesh_bytes_use_the_some_variant_and_length_prefix() {
        let ty = column_type(&json!({"Sum":{"variants":[
            {"name":{"some":"some"},"algebraic_type":{"Array":{"U8":[]}}},
            {"name":{"some":"none"},"algebraic_type":{"Product":{"elements":[]}}}
        ]}}));
        let mut bytes = Vec::new();
        encode_value(&mut bytes, ty, &Value::Bytes(vec![1, 7])).unwrap();
        assert_eq!(bytes, [0, 2, 0, 0, 0, 1, 7]);
    }
    #[test]
    fn terrain_liquid_samples_use_the_some_variant_and_length_prefix() {
        let ty = column_type(&json!({"Sum":{"variants":[
            {"name":{"some":"some"},"algebraic_type":{"Array":{"F32":[]}}},
            {"name":{"some":"none"},"algebraic_type":{"Product":{"elements":[]}}}
        ]}}));
        let mut bytes = Vec::new();
        encode_value(&mut bytes, ty, &Value::F32s(vec![1.0])).unwrap();
        assert_eq!(bytes, [0, 1, 0, 0, 0, 0, 0, 128, 63]);
    }
    use std::collections::BTreeSet;

    #[test]
    fn a_planned_row_holds_no_more_than_48_bytes_a_cell() {
        assert!(size_of::<(&'static str, Value)>() <= 48);
        let grown = (0..5).fold(Row::new(), |row, n: u32| row.with("entry", n));
        let load = demo(vec![grown]);
        assert_eq!(load.rows[0].0.capacity(), 5);
        let listed = Row::from([("entry", 1u32.into()), ("bonus", 2i8.into())]);
        assert_eq!(listed.0.capacity(), 2);
    }

    fn definition(load_rows: Option<(&[&str], &[&str])>) -> Json {
        let column =
            |name: &str, kind: Json| json!({"name": {"some": name}, "algebraic_type": kind});
        let reducers: Vec<Json> = load_rows
            .iter()
            .map(|(params, _)| {
                let params: Vec<Json> = params
                    .iter()
                    .map(|&name| match name {
                        "mode" => column(name, json!({"Ref": 1})),
                        _ => column(name, json!({"String": []})),
                    })
                    .collect();
                json!({"source_name": "load_rows", "params": {"elements": params}})
            })
            .collect();
        let modes: Vec<Json> = load_rows
            .map_or(&[][..], |(_, modes)| modes)
            .iter()
            .map(|&name| column(name, json!({"Product": {"elements": []}})))
            .collect();
        json!({"sections": [
            {"Typespace": {"types": [
                {"Product": {"elements": [
                    column("entry", json!({"U32": []})),
                    column("name", json!({"String": []})),
                    column("buy_count", json!({"U32": []})),
                    column("ppm", json!({"F32": []})),
                    column("bonus", json!({"I8": []})),
                    column("quest_only", json!({"Bool": []})),
                ]}},
                {"Sum": {"variants": modes}},
            ]}},
            {"Tables": [{
                "source_name": "game_demo",
                "product_type_ref": 0,
                "default_values": [
                    {"col_id": 2, "value": "01000000"},
                    {"col_id": 5, "value": "00"},
                ],
            }]},
            {"Reducers": reducers},
        ]})
    }

    fn published() -> Published {
        Published::read(&definition(Some((&LOAD_ROWS.1, &Mode::VARIANTS)))).unwrap()
    }

    fn demo(rows: Vec<Row>) -> TableLoad {
        TableLoad::new("items", "game_demo", rows)
    }

    #[test]
    fn a_scoped_load_lists_its_keys_on_the_first_batch_only() {
        let load = TableLoad::scoped("spell", "game_demo", vec![named(7), named(8)], [9, 7, 9]);

        let row_bytes = published().batches(&demo(vec![named(1)]), 1 << 20).unwrap()[0]
            .rows
            .len()
            - 4;

        let batches = published().batches(&load, 4 + row_bytes).unwrap();

        assert_eq!(batches[0].mode, Mode::Scoped(vec![7, 9]));
        assert_eq!(batches[0].mode.json(), json!({"scoped": [7, 9]}));
        assert!(batches[1..].iter().all(|batch| batch.mode == Mode::Insert));
    }

    fn named(entry: u32) -> Row {
        Row::new()
            .with("bonus", -2i8)
            .with("ppm", 1.5f32)
            .with("name", "Ab")
            .with("entry", entry)
    }

    #[test]
    fn a_row_encodes_its_named_columns_in_published_order_and_takes_each_omitted_default() {
        let batches = published().batches(&demo(vec![named(7)]), 1024).unwrap();

        let mut expected = vec![1, 0, 0, 0];
        expected.extend([7, 0, 0, 0]);
        expected.extend([2, 0, 0, 0, b'A', b'b']);
        expected.extend([1, 0, 0, 0]);
        expected.extend(1.5f32.to_le_bytes());
        expected.push(0xfe);
        expected.push(0);
        assert_eq!(batches.len(), 1);
        assert_eq!(
            (batches[0].mode.clone(), batches[0].row_count),
            (Mode::Clear, 1)
        );
        assert_eq!(batches[0].rows, expected);
    }

    #[test]
    fn rows_split_into_batches_by_encoded_size_and_only_the_first_clears() {
        let row_bytes = 4 + 6 + 4 + 4 + 1 + 1;
        let rows = (1..=5).map(named).collect();

        let batches = published().batches(&demo(rows), 4 + 2 * row_bytes).unwrap();

        let shape: Vec<_> = batches
            .iter()
            .map(|batch| (batch.mode.clone(), batch.row_count, batch.rows.len()))
            .collect();
        assert_eq!(
            shape,
            [
                (Mode::Clear, 2, 4 + 2 * row_bytes),
                (Mode::Insert, 2, 4 + 2 * row_bytes),
                (Mode::Insert, 1, 4 + row_bytes),
            ]
        );
        assert_eq!(batches[2].rows[..4], [1, 0, 0, 0]);
    }

    #[test]
    fn a_scoped_batch_gives_its_keys_room_from_its_row_bytes() {
        let row_bytes = 4 + 6 + 4 + 4 + 1 + 1;
        let scope: Vec<u64> = (1..=10).collect();
        let keys = Mode::Scoped(scope.clone())
            .json()
            .to_string()
            .len()
            .div_ceil(2);
        let load = TableLoad::scoped("spell", "game_demo", (1..=5).map(named).collect(), scope);

        let batches = published()
            .batches(&load, 4 + 2 * row_bytes + keys - 1)
            .unwrap();

        let shape: Vec<_> = batches
            .iter()
            .map(|batch| (batch.mode.clone(), batch.row_count))
            .collect();
        assert_eq!(
            shape,
            [
                (Mode::Scoped((1..=10).collect()), 1),
                (Mode::Insert, 2),
                (Mode::Insert, 2),
            ]
        );
        let error = published().batches(&load, keys + 4).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the game_demo load lists 10 scope keys, more than one load_rows call carries; list fewer"
        );
    }

    #[test]
    fn a_capped_load_splits_at_its_row_count_under_the_byte_budget() {
        let load = demo((1..=5).map(named).collect()).at_most(2);

        let batches = published().batches(&load, 1 << 20).unwrap();

        let counts: Vec<_> = batches.iter().map(|batch| batch.row_count).collect();
        assert_eq!(counts, [2, 2, 1]);
        assert_eq!(batches[0].mode, Mode::Clear);
    }

    #[test]
    fn a_load_without_rows_still_clears_the_family_rows() {
        let batches = published().batches(&demo(Vec::new()), 1024).unwrap();

        assert_eq!(batches.len(), 1);
        assert_eq!(
            (batches[0].mode.clone(), batches[0].row_count),
            (Mode::Clear, 0)
        );
        assert_eq!(batches[0].rows, [0, 0, 0, 0]);
    }

    #[test]
    fn a_column_the_published_table_lacks_refuses_the_load() {
        let error = published()
            .batches(&demo(vec![named(7).with("charm", 1u8)]), 1024)
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "the Shard's Module has no column game_demo.charm: publish the Module from this importer's checkout, then import"
        );
    }

    #[test]
    fn an_omitted_column_without_a_published_default_refuses_the_load() {
        let row = Row::new().with("entry", 7u32).with("name", "Ab");

        let error = published().batches(&demo(vec![row]), 1024).unwrap_err();

        assert_eq!(
            error.to_string(),
            "game_demo.ppm has no published default, and the importer names no value for it"
        );
    }

    #[test]
    fn a_value_outside_its_column_type_is_refused_rather_than_narrowed() {
        let wide = Row::new()
            .with("entry", 7u32)
            .with("name", "Ab")
            .with("ppm", 1.5f32)
            .with("bonus", 200u8);

        let error = published().batches(&demo(vec![wide]), 1024).unwrap_err();

        assert!(
            format!("{error:#}").starts_with("game_demo.bonus cannot hold Int(200)"),
            "{error:#}"
        );
    }

    #[test]
    fn a_table_the_published_module_lacks_refuses_the_load() {
        let load = TableLoad {
            table: "game_missing",
            ..demo(Vec::new())
        };

        let error = published().batches(&load, 1024).unwrap_err();

        assert!(error
            .to_string()
            .starts_with("the Shard's Module has no table game_missing"));
    }

    #[test]
    fn a_module_without_this_importers_load_rows_is_refused() {
        let older = Published::read(&definition(None)).unwrap();
        let other_params = Published::read(&definition(Some((
            &["table", "mode", "rows"],
            &Mode::VARIANTS,
        ))))
        .unwrap();
        let other_modes = Published::read(&definition(Some((
            &LOAD_ROWS.1,
            &["Clear", "Insert", "Scoped"],
        ))))
        .unwrap();
        let without_scoped =
            Published::read(&definition(Some((&LOAD_ROWS.1, &["clear", "insert"])))).unwrap();

        for module in [older, other_params, other_modes, without_scoped] {
            assert_eq!(
                module.require_load_rows().unwrap_err().to_string(),
                "the Shard's Module has no load_rows(family, table, mode, rows) reducer with modes clear, insert and scoped, so it does not match this importer: publish the Module from this importer's checkout, then import"
            );
        }
        assert!(published().require_load_rows().is_ok());
    }

    #[test]
    fn a_source_number_keeps_its_literal_kind() {
        assert_eq!(Value::numeric("-12").unwrap(), Value::Int(-12));
        assert_eq!(Value::numeric("2.5").unwrap(), Value::Float(2.5));
        assert!(Value::numeric("ten").is_err());
    }

    #[test]
    fn the_dry_run_names_what_a_scoped_load_replaces() {
        let row = || vec![Row::new().with("id", 1u32)];
        assert_eq!(
            TableLoad::new("spell", "game_spell", row()).dry_run_line(),
            "-- load_rows spell game_spell: 1 rows; the first batch replaces the rows the family owns."
        );
        assert_eq!(
            TableLoad::scoped("spell", "game_spell", row(), [133, 7620]).dry_run_line(),
            "-- load_rows spell game_spell: 1 rows; the first batch replaces only the stored rows of scope 133, 7620."
        );
        assert_eq!(
            TableLoad::scoped("spell", "game_spell", row(), 1..=9).dry_run_line(),
            "-- load_rows spell game_spell: 1 rows; the first batch replaces only the stored rows of 9 scopes."
        );
    }

    #[test]
    fn a_timestamp_column_takes_its_microseconds_as_an_i64() {
        let field = |name: &str| {
            json!({"Product": {"elements": [
                {"name": {"some": name}, "algebraic_type": {"I64": []}}
            ]}})
        };
        assert_eq!(
            column_type(&field("__timestamp_micros_since_unix_epoch__")),
            ColumnType::Timestamp
        );
        assert_eq!(column_type(&field("micros")), ColumnType::Composite);
        let mut bytes = Vec::new();
        encode_value(&mut bytes, ColumnType::Timestamp, &Value::Int(-2)).unwrap();
        assert_eq!(bytes, (-2i64).to_le_bytes());
    }

    #[test]
    fn hex_text_is_lowercase_and_reads_back() {
        assert_eq!(hex_text(&[0, 0xab, 0x7f]), "00ab7f");
        assert_eq!(hex_bytes("00ab7f"), Some(vec![0, 0xab, 0x7f]));
    }

    /// Every (Import Family, table) `load_rows` takes.
    const LOADED: &[(&str, &str)] = &[
        ("casts", "game_creature_cast"),
        ("casts", "game_creature_spell"),
        ("casts", "game_creature_spell_list"),
        ("casts", "game_creature_spell_list_slot"),
        ("creature-ai", "game_creature_ai_broadcast_text"),
        ("creature-ai", "game_creature_ai_summon"),
        ("creature-ai", "game_quest_event_requirement"),
        ("creatures", "game_creature_aggro_link"),
        ("creatures", "game_creature_defense"),
        ("creatures", "game_creature_display"),
        ("creatures", "game_creature_equipment"),
        ("creatures", "game_creature_formation"),
        ("creatures", "game_creature_level_stats"),
        ("creatures", "game_creature_pet_spell_list"),
        ("creatures", "game_creature_population"),
        ("creatures", "game_creature_population_member"),
        ("creatures", "game_creature_population_selection"),
        ("creatures", "game_creature_script_waypoint"),
        ("creatures", "game_creature_spawn"),
        ("creatures", "game_creature_spawn_link"),
        ("creatures", "game_creature_template"),
        ("creatures", "game_creature_waypoint"),
        ("creatures", "game_display_combat_reach"),
        ("dbc", "game_area"),
        ("dbc", "game_area_trigger"),
        ("dbc", "game_auction_house"),
        ("dbc", "game_char_base_info"),
        ("dbc", "game_creature_family"),
        ("dbc", "game_durability_cost"),
        ("dbc", "game_durability_quality"),
        ("dbc", "game_faction"),
        ("dbc", "game_faction_template"),
        ("dbc", "game_graveyard"),
        ("dbc", "game_item_enchantment"),
        ("dbc", "game_item_random_property"),
        ("dbc", "game_item_set_bonus"),
        ("dbc", "game_lock"),
        ("dbc", "game_mail_template"),
        ("dbc", "game_map"),
        ("dbc", "game_mountable_display"),
        ("dbc", "game_race_info"),
        ("dbc", "game_skill_ability"),
        ("dbc", "game_skill_availability"),
        ("dbc", "game_skill_line"),
        ("dbc", "game_start_item"),
        ("dbc", "game_talent"),
        ("dbc", "game_talent_tab"),
        ("dbc", "game_taxi_node"),
        ("dbc", "game_taxi_path"),
        ("dbc", "game_taxi_path_node"),
        ("dbc", "game_taxi_path_transition"),
        ("dbc", "game_transport"),
        ("dbc", "game_transport_animation"),
        ("events", "game_event"),
        ("events", "game_event_creature_data"),
        ("events", "game_event_link"),
        ("events", "game_event_mail"),
        ("events", "game_event_pool"),
        ("events", "game_event_quest"),
        ("events", "game_event_status"),
        ("gameobjects", "game_gameobject"),
        ("gameobjects", "game_gameobject_capture_point"),
        ("gameobjects", "game_gameobject_pool"),
        ("gameobjects", "game_gameobject_pool_link"),
        ("gameobjects", "game_gameobject_pool_member"),
        ("gameobjects", "game_gameobject_query"),
        ("gameobjects", "game_gameobject_requirement"),
        ("gameobjects", "game_gameobject_ritual"),
        ("gameobjects", "game_gameobject_script_start"),
        ("gameobjects", "game_gameobject_sight"),
        ("gameobjects", "game_gameobject_summoned_spawn"),
        ("gameobjects", "game_gameobject_template"),
        ("gameobjects", "game_gameobject_trap"),
        ("gameobjects", "game_gameobject_visibility"),
        ("gameobjects", "game_meeting_stone"),
        ("gameobjects", "game_transport"),
        ("globals", "game_areatrigger_locale"),
        ("globals", "game_areatrigger_teleport"),
        ("globals", "game_cinematic_waypoint"),
        ("globals", "game_class_level_stats"),
        ("globals", "game_createinfo_action"),
        ("globals", "game_createinfo_spell"),
        ("globals", "game_creature_onkill_reputation"),
        ("globals", "game_crit_per_agility"),
        ("globals", "game_dodge_per_agility"),
        ("globals", "game_localized_text"),
        ("globals", "game_graveyard_zone"),
        ("globals", "game_level_stats"),
        ("globals", "game_reputation_reward_rate"),
        ("globals", "game_reputation_spillover"),
        ("globals", "game_start_item"),
        ("globals", "game_start_position"),
        ("globals", "game_tavern_area_trigger"),
        ("go-models", "game_go_model"),
        ("gossip", "game_gossip_condition"),
        ("gossip", "game_gossip_greeting"),
        ("gossip", "game_gossip_menu"),
        ("gossip", "game_gossip_menu_profile"),
        ("gossip", "game_gossip_menu_profile_greeting"),
        ("gossip", "game_gossip_menu_profile_option"),
        ("gossip", "game_gossip_option"),
        ("gossip", "game_gossip_option_detail"),
        ("gossip", "game_gossip_script"),
        ("gossip", "game_gossip_spawn_greeting"),
        ("gossip", "game_npc_text"),
        ("gossip", "game_npc_text_slot"),
        ("gossip", "game_point_of_interest"),
        ("items", "game_auction_house_bot"),
        ("items", "game_creature_loot"),
        ("items", "game_item_property_weight"),
        ("items", "game_item_query"),
        ("items", "game_item_required_target"),
        ("items", "game_item_set_item"),
        ("items", "game_item_template"),
        ("items", "game_item_wrapper"),
        ("items", "game_npc_vendor"),
        ("items", "game_page_text"),
        ("loot", "game_disenchant_loot"),
        ("loot", "game_fishing_loot"),
        ("loot", "game_gameobject_loot"),
        ("loot", "game_item_disenchant"),
        ("loot", "game_item_loot"),
        ("loot", "game_pickpocket_loot"),
        ("loot", "game_skinning_loot"),
        ("pets", "game_creature_charm_spell"),
        ("pets", "game_pet_create_spell"),
        ("pets", "game_pet_level_stats"),
        ("pets", "game_pet_name_part"),
        ("pets", "game_pet_owner_aura"),
        ("pets", "game_pet_teach_spell"),
        ("quests", "game_creature_quest"),
        ("quests", "game_gameobject_quest"),
        ("quests", "game_mail_loot"),
        ("quests", "game_quest_acceptance"),
        ("quests", "game_quest_availability"),
        ("quests", "game_quest_cast_objective"),
        ("quests", "game_quest_emote"),
        ("quests", "game_quest_flags"),
        ("quests", "game_quest_greeting"),
        ("quests", "game_quest_no_spillover"),
        ("quests", "game_quest_objective"),
        ("quests", "game_quest_prerequisite"),
        ("quests", "game_quest_presentation"),
        ("quests", "game_quest_reward_choice"),
        ("quests", "game_quest_reward_item"),
        ("quests", "game_quest_reward_mail"),
        ("quests", "game_quest_script"),
        ("quests", "game_quest_source_requirement"),
        ("quests", "game_quest_template"),
        ("quests", "game_quest_text"),
        ("spell", "game_creature_ai_spell_metadata"),
        ("spell", "game_form"),
        ("spell", "game_form_spell"),
        ("spell", "game_operator_spell_source"),
        ("spell", "game_spell"),
        ("spell", "game_spell_area_mode"),
        ("spell", "game_spell_effect"),
        ("spell", "game_spell_follow_up"),
        ("spell", "game_spell_form"),
        ("spell", "game_spell_group"),
        ("spell", "game_spell_group_rule"),
        ("spell", "game_spell_reagent"),
        ("spell", "game_spell_tool"),
        ("spell", "game_trainer_spell"),
        ("spellmeta", "game_enchant_proc_rate"),
        ("spellmeta", "game_spell_area"),
        ("spellmeta", "game_spell_book_successor"),
        ("spellmeta", "game_spell_chain"),
        ("spellmeta", "game_spell_cone"),
        ("spellmeta", "game_spell_enchant_charges"),
        ("spellmeta", "game_spell_learn"),
        ("spellmeta", "game_spell_proc_event"),
        ("spellmeta", "game_spell_script_target"),
        ("spellmeta", "game_spell_target_position"),
        ("spellmeta", "game_spell_threat"),
        ("trainers", "game_trainer_greeting"),
        ("trainers", "game_trainer_prerequisite"),
        ("trainers", "game_trainer_race"),
        ("trainers", "game_trainer_spell"),
    ];

    /// Tables the importer only clears, so their loads carry no rows.
    const CLEAR_ONLY: [&str; 5] = [
        "game_creature_cast",
        "game_creature_spell",
        "game_creature_population_selection",
        "game_event_status",
        "game_operator_spell_source",
    ];

    #[test]
    #[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
    fn a_built_row_of_every_load_rows_table_encodes_against_the_published_module_and_loads() {
        let mut loads = crate::dbc::tests::sample_loads();
        loads.extend(crate::map_catalogue::tests::sample_loads());
        loads.extend(crate::durability::tests::sample_loads());
        loads.extend(crate::item_property::tests::sample_loads());
        loads.extend(crate::talent::tests::sample_loads());
        loads.extend(crate::transport::tests::sample_loads());
        loads.extend(crate::world_import::source_tests::sample_loads());
        loads.extend(crate::world_import::items_tests::sample_loads());
        loads.extend(crate::world_import::world_sample_loads());
        loads.extend(crate::go_model::tests::sample_loads());
        let built: BTreeSet<_> = loads.iter().map(|load| (load.family, load.table)).collect();
        assert_eq!(built, LOADED.iter().copied().collect());
        let empty: Vec<_> = loads
            .iter()
            .filter(|load| load.rows.is_empty() && !CLEAR_ONLY.contains(&load.table))
            .map(|load| (load.family, load.table))
            .collect();
        assert!(empty.is_empty(), "no sample rows for {empty:?}");
        let mut node = lyracore_test_support::Standalone::start("load-rows-every-table");
        node.publish_module();
        node.assert_call("claim_operator", &[]);

        load_into(&node, &loads);
    }

    #[test]
    #[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
    fn load_rows_takes_exactly_the_listed_tables_for_each_listed_family() {
        let mut node = lyracore_test_support::Standalone::start("load-rows-accepted-tables");
        node.publish_module();
        node.assert_call("claim_operator", &[]);
        let published = Published::read(&node.describe()).unwrap();
        let shard = crate::shard::Shard::on(&node);
        let families: BTreeSet<_> = LOADED.iter().map(|(family, _)| *family).collect();
        let pairs: Vec<_> = families
            .iter()
            .flat_map(|family| {
                published
                    .tables
                    .keys()
                    .map(move |table| (*family, table.as_str()))
            })
            .collect();

        let accepted: BTreeSet<_> = std::thread::scope(|scope| {
            pairs
                .chunks(pairs.len().div_ceil(4))
                .map(|chunk| {
                    scope.spawn(|| {
                        chunk
                            .iter()
                            .filter(|(family, table)| shard.probe(family, table).is_ok())
                            .copied()
                            .collect::<Vec<_>>()
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .flat_map(|probes| probes.join().unwrap())
                .collect()
        });

        assert_eq!(accepted, LOADED.iter().copied().collect());
    }
}
