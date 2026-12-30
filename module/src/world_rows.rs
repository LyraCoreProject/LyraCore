//! The Row Loader. Before changing how it reads a row type, read
//! docs/adr/0011-load-world-data-through-one-row-loader.md.

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use spacetimedb::sats::algebraic_value::de::ValueDeserializer;
use spacetimedb::sats::algebraic_value::ser::value_serialize;
use spacetimedb::sats::{
    bsatn, AlgebraicType, AlgebraicValue, ArrayValue, ProductType, ProductValue, SumValue,
    Typespace,
};
use spacetimedb::spacetimedb_lib::db::raw_def::v9::RawModuleDefV9Builder;
use spacetimedb::table::TableInternal;
use spacetimedb::{reducer, DeserializeOwned, ReducerContext, Serialize, SpacetimeType};

use crate::helpers::require_operator;

mod base_import;
#[cfg(test)]
mod catalogue;

/// How one `load_rows` batch meets the rows its Import Family already stored in the table.
#[derive(SpacetimeType, Debug, Clone, PartialEq, Eq)]
pub enum LoadMode {
    /// Deletes the stored rows the family owns in the table, then inserts the batch.
    Clear,
    /// Inserts the batch; a stored row with the same key refuses it.
    Insert,
    /// Deletes the stored rows the family owns in the table whose scope key is listed, then inserts
    /// the batch, each row of which must fall in a listed scope. The table's arm names its scope
    /// key, such as a spell id; a table without one refuses the load.
    Scoped(Vec<u64>),
}

/// The base import's write path: one batch of `table` for the Import Family `family`, as the
/// BSATN of `Vec<Row>`, in one transaction. ADR 0011 §3 holds the Gates.
#[reducer]
pub fn load_rows(
    ctx: &ReducerContext,
    family: String,
    table: String,
    mode: LoadMode,
    rows: Vec<u8>,
) -> Result<(), String> {
    require_operator(ctx)?;
    let replaced_spell_rows =
        family == lyracore_package_delta::SPELL_FAMILY && mode != LoadMode::Insert;
    if matches!(
        table.as_str(),
        "game_creature_waypoint" | "game_creature_formation"
    ) {
        crate::creatures::patrol::forget_imported(ctx.timestamp);
    }
    if table == "game_creature_waypoint" && mode != LoadMode::Insert {
        crate::creatures::patrol::end_walks(ctx);
    }
    base_import::load(ctx, &family, &table, mode, &rows)?;
    crate::creatures::patrol_sleep::forget_imported(ctx.timestamp);
    crate::aoi::held::forget(ctx);
    if matches!(
        table.as_str(),
        "game_area_trigger" | "game_tavern_area_trigger"
    ) {
        crate::rest::forget_taverns(ctx);
    }
    if table == "game_spell" {
        crate::spell::movement::forget(ctx);
    }
    if table == "game_item_set_item" {
        crate::items::forget_sets(ctx);
    }
    if family == lyracore_package_delta::QUEST_FAMILY {
        crate::quest::reward_casts::forget();
    }
    if replaced_spell_rows {
        crate::package_import::invalidate_spell_provenance(ctx);
    }
    Ok(())
}

/// Decodes the BSATN of `Vec<R>` and refuses bytes left after the last row, which
/// `bsatn::from_slice` would ignore.
pub(crate) fn decode_rows<R: DeserializeOwned>(bytes: &[u8]) -> Result<Vec<R>, String> {
    let mut reader = bytes;
    let rows =
        bsatn::from_reader(&mut reader).map_err(|e| format!("the rows do not decode: {e}"))?;
    if !reader.is_empty() {
        return Err(format!("{} bytes follow the last row", reader.len()));
    }
    Ok(rows)
}

/// A world-data row type, which the Row Loader writes by the column names its table reflects.
/// `module/build.rs` implements it for every claimable table.
pub(crate) trait WorldRow: SpacetimeType + Serialize + DeserializeOwned + 'static {
    type Table: spacetimedb::Table<Row = Self>;
    type Key: Into<AlgebraicValue>;
}

include!(concat!(env!("OUT_DIR"), "/world_rows.rs"));

/// One column as the row type reflects it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Column {
    pub(crate) name: String,
    pub(crate) ty: AlgebraicType,
    pub(crate) default: Option<AlgebraicValue>,
}

/// A row type's table, primary key position and columns in stored order.
#[derive(Debug)]
pub(crate) struct RowShape {
    pub(crate) table: &'static str,
    pub(crate) key: Option<usize>,
    pub(crate) columns: Vec<Column>,
    positions: BTreeMap<String, usize>,
    typespace: Typespace,
}

impl RowShape {
    fn position(&self, name: &str) -> Option<usize> {
        self.positions.get(name).copied()
    }

    fn key_text(&self, row: &ProductValue) -> String {
        self.key.map_or_else(
            || "without a primary key".to_owned(),
            |at| {
                format!(
                    "{}={}",
                    self.columns[at].name,
                    value_text(&row.elements[at])
                )
            },
        )
    }

    fn type_text(&self, ty: &AlgebraicType) -> String {
        match ty {
            AlgebraicType::Ref(at) => self.type_text(&self.typespace[*at]),
            other => scalar_name(other).map_or_else(|| format!("{other:?}"), str::to_owned),
        }
    }
}

/// Why the Row Loader refused to set a column; it names the table, the key and the column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ColumnRefusal {
    table: &'static str,
    key: String,
    column: String,
    reason: RefusalReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RefusalReason {
    NoSuchColumn,
    WrongType { expected: String, found: String },
}

impl fmt::Display for ColumnRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            table,
            key,
            column,
            reason,
        } = self;
        match reason {
            RefusalReason::NoSuchColumn => {
                write!(f, "`{table}` row {key} has no column `{column}`")
            }
            RefusalReason::WrongType { expected, found } => write!(
                f,
                "`{table}` row {key}: column `{column}` holds a {expected}, not a {found}"
            ),
        }
    }
}

/// The reflected shape of `R`, computed once per Module instance.
pub(crate) fn shape<R: WorldRow>() -> Rc<RowShape> {
    thread_local! {
        static SHAPES: RefCell<BTreeMap<TypeId, Rc<RowShape>>> =
            const { RefCell::new(BTreeMap::new()) };
    }
    SHAPES.with(|shapes| {
        Rc::clone(
            shapes
                .borrow_mut()
                .entry(TypeId::of::<R>())
                .or_insert_with(|| Rc::new(reflect::<R>())),
        )
    })
}

fn reflect<R: WorldRow>() -> RowShape {
    let mut types = RawModuleDefV9Builder::new();
    let row_type = types.add_type::<R>();
    let typespace = types.typespace().clone();
    let resolved = match &row_type {
        AlgebraicType::Ref(at) => &typespace[*at],
        other => other,
    };
    let AlgebraicType::Product(product) = resolved else {
        unreachable!("a `#[table]` row type reflects as a product")
    };
    let table = <R::Table as TableInternal>::TABLE_NAME;
    // `get_default_col_values` is doc-hidden in SpacetimeDB 2.14; recheck it on every upgrade.
    let defaults = <R::Table as TableInternal>::get_default_col_values()
        .into_iter()
        .map(|default| (default.col_id, default.value))
        .collect();
    let columns = columns_with_defaults(table, product, defaults, &typespace);
    let positions = columns
        .iter()
        .enumerate()
        .map(|(at, column)| (column.name.clone(), at))
        .collect();
    RowShape {
        table,
        key: <R::Table as TableInternal>::PRIMARY_KEY.map(usize::from),
        columns,
        positions,
        typespace,
    }
}

/// Pairs each column with its declared default; panics at the first reflect when a default does
/// not fit its column's type or names no column, so a changed `col_id` cannot shift defaults.
fn columns_with_defaults(
    table: &str,
    product: &ProductType,
    mut defaults: BTreeMap<u16, AlgebraicValue>,
    typespace: &Typespace,
) -> Vec<Column> {
    let columns = product
        .elements
        .iter()
        .enumerate()
        .map(|(at, element)| {
            let name = element
                .name()
                .map(ToString::to_string)
                .unwrap_or_else(|| unreachable!("a `#[table]` row type names every column"));
            let ty = element.algebraic_type.clone();
            let default = u16::try_from(at).ok().and_then(|at| defaults.remove(&at));
            if let Some(default) = &default {
                assert!(
                    ty.type_check(default, typespace),
                    "`{table}.{name}` declares a default of another type: {default:?}"
                );
            }
            Column { name, ty, default }
        })
        .collect();
    assert!(
        defaults.is_empty(),
        "`{table}` declares defaults for column ids it lacks: {:?}",
        defaults.keys().collect::<Vec<_>>()
    );
    columns
}

/// Returns `row` with each named column set to its value. A name the row lacks or a value of
/// another type refuses the whole write.
pub(crate) fn set_columns<'a, R: WorldRow>(
    row: &R,
    columns: impl IntoIterator<Item = (&'a str, AlgebraicValue)>,
) -> Result<R, ColumnRefusal> {
    let shape = shape::<R>();
    let AlgebraicValue::Product(mut product) = value_serialize(row) else {
        unreachable!("a `#[table]` row serialises as a product")
    };
    for (name, value) in columns {
        let refusal = |reason| ColumnRefusal {
            table: shape.table,
            key: shape.key_text(&product),
            column: name.to_owned(),
            reason,
        };
        let Some(at) = shape.position(name) else {
            return Err(refusal(RefusalReason::NoSuchColumn));
        };
        let expected = &shape.columns[at].ty;
        if !expected.type_check(&value, &shape.typespace) {
            return Err(refusal(RefusalReason::WrongType {
                expected: shape.type_text(expected),
                found: value_type_text(&value),
            }));
        }
        product.elements[at] = value;
    }
    Ok(decode(product))
}

/// A row of `R` at `key`: each column takes its declared `#[default]`, else its type's zero
/// (`0`, `false`, `""`, empty, `None`, the first variant).
pub(crate) fn defaulted<R: WorldRow>(key: R::Key) -> R {
    let shape = shape::<R>();
    let mut elements: Vec<AlgebraicValue> = shape
        .columns
        .iter()
        .map(|column| {
            column
                .default
                .clone()
                .unwrap_or_else(|| zero(&column.ty, &shape.typespace))
        })
        .collect();
    let at = shape
        .key
        .unwrap_or_else(|| unreachable!("build.rs implements `WorldRow` only for keyed tables"));
    elements[at] = key.into();
    decode(ProductValue {
        elements: elements.into(),
    })
}

// Elements fit their columns: set values and defaults are type-checked, zeros and keys are typed.
fn decode<R: WorldRow>(product: ProductValue) -> R {
    R::deserialize(ValueDeserializer::new(AlgebraicValue::Product(product)))
        .unwrap_or_else(|e| unreachable!("a type-checked row decodes: {e:?}"))
}

fn zero(ty: &AlgebraicType, typespace: &Typespace) -> AlgebraicValue {
    match ty {
        AlgebraicType::Ref(at) => zero(&typespace[*at], typespace),
        AlgebraicType::Sum(sum) if sum.is_option() => AlgebraicValue::OptionNone(),
        AlgebraicType::Sum(sum) => {
            let first = sum
                .variants
                .first()
                .unwrap_or_else(|| unreachable!("a stored sum type has a variant"));
            AlgebraicValue::Sum(SumValue::new(0, zero(&first.algebraic_type, typespace)))
        }
        AlgebraicType::Product(product) => AlgebraicValue::product(
            product
                .elements
                .iter()
                .map(|element| zero(&element.algebraic_type, typespace))
                .collect::<Vec<_>>(),
        ),
        AlgebraicType::Array(array) => {
            AlgebraicValue::Array(empty_array(&array.elem_ty, typespace))
        }
        AlgebraicType::String => AlgebraicValue::String("".into()),
        AlgebraicType::Bool => AlgebraicValue::Bool(false),
        AlgebraicType::I8 => AlgebraicValue::I8(0),
        AlgebraicType::U8 => AlgebraicValue::U8(0),
        AlgebraicType::I16 => AlgebraicValue::I16(0),
        AlgebraicType::U16 => AlgebraicValue::U16(0),
        AlgebraicType::I32 => AlgebraicValue::I32(0),
        AlgebraicType::U32 => AlgebraicValue::U32(0),
        AlgebraicType::I64 => AlgebraicValue::I64(0),
        AlgebraicType::U64 => AlgebraicValue::U64(0),
        AlgebraicType::I128 => AlgebraicValue::I128(0.into()),
        AlgebraicType::U128 => AlgebraicValue::U128(0.into()),
        AlgebraicType::I256 => AlgebraicValue::I256(Box::new(0.into())),
        AlgebraicType::U256 => AlgebraicValue::U256(Box::new(0u8.into())),
        AlgebraicType::F32 => AlgebraicValue::F32(0.0.into()),
        AlgebraicType::F64 => AlgebraicValue::F64(0.0.into()),
    }
}

fn empty_array(elem: &AlgebraicType, typespace: &Typespace) -> ArrayValue {
    match elem {
        AlgebraicType::Ref(at) => empty_array(&typespace[*at], typespace),
        AlgebraicType::Sum(_) => ArrayValue::Sum(Box::new([])),
        AlgebraicType::Product(_) => ArrayValue::Product(Box::new([])),
        AlgebraicType::Array(_) => ArrayValue::Array(Box::new([])),
        AlgebraicType::String => ArrayValue::String(Box::new([])),
        AlgebraicType::Bool => ArrayValue::Bool(Box::new([])),
        AlgebraicType::I8 => ArrayValue::I8(Box::new([])),
        AlgebraicType::U8 => ArrayValue::U8(Box::new([])),
        AlgebraicType::I16 => ArrayValue::I16(Box::new([])),
        AlgebraicType::U16 => ArrayValue::U16(Box::new([])),
        AlgebraicType::I32 => ArrayValue::I32(Box::new([])),
        AlgebraicType::U32 => ArrayValue::U32(Box::new([])),
        AlgebraicType::I64 => ArrayValue::I64(Box::new([])),
        AlgebraicType::U64 => ArrayValue::U64(Box::new([])),
        AlgebraicType::I128 => ArrayValue::I128(Box::new([])),
        AlgebraicType::U128 => ArrayValue::U128(Box::new([])),
        AlgebraicType::I256 => ArrayValue::I256(Box::new([])),
        AlgebraicType::U256 => ArrayValue::U256(Box::new([])),
        AlgebraicType::F32 => ArrayValue::F32(Box::new([])),
        AlgebraicType::F64 => ArrayValue::F64(Box::new([])),
    }
}

fn value_text(value: &AlgebraicValue) -> String {
    match value {
        AlgebraicValue::U8(n) => n.to_string(),
        AlgebraicValue::U16(n) => n.to_string(),
        AlgebraicValue::U32(n) => n.to_string(),
        AlgebraicValue::U64(n) => n.to_string(),
        AlgebraicValue::I32(n) => n.to_string(),
        AlgebraicValue::I64(n) => n.to_string(),
        AlgebraicValue::String(s) => format!("{:?}", &**s),
        other => format!("{other:?}"),
    }
}

// The Package Delta format's type tags, so a refusal reads like the claim it refuses.
fn scalar_name(ty: &AlgebraicType) -> Option<&'static str> {
    Some(match ty {
        AlgebraicType::U8 => "u8",
        AlgebraicType::U16 => "u16",
        AlgebraicType::U32 => "u32",
        AlgebraicType::U64 => "u64",
        AlgebraicType::I8 => "i8",
        AlgebraicType::I16 => "i16",
        AlgebraicType::I32 => "i32",
        AlgebraicType::I64 => "i64",
        AlgebraicType::F32 => "f32",
        AlgebraicType::F64 => "f64",
        AlgebraicType::Bool => "bool",
        AlgebraicType::String => "string",
        _ => return None,
    })
}

fn value_type_text(value: &AlgebraicValue) -> String {
    match value.type_of() {
        Some(ty) => scalar_name(&ty).map_or_else(|| format!("{ty:?}"), str::to_owned),
        None => "sum value".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::tables::{ItemTemplate, ALL_PLAYABLE_CLASS_MASK, ALL_PLAYABLE_RACE_MASK};
    use crate::{CreatureSpawn, Spell};

    #[test]
    fn a_defaulted_row_takes_each_declared_default_including_a_constant_expression() {
        let item: ItemTemplate = defaulted(25);

        assert_eq!(item.entry, 25);
        assert_eq!(item.allowed_class, ALL_PLAYABLE_CLASS_MASK);
        assert_eq!(item.allowed_race, ALL_PLAYABLE_RACE_MASK);
        assert_eq!(item.buy_count, 1);
        assert_eq!(item.name, "");
        assert_eq!(item.class, 0);
    }

    #[test]
    fn named_columns_of_every_scalar_type_take_their_values() {
        let spell = set_columns(
            &defaulted::<Spell>(133),
            [
                ("name", AlgebraicValue::String("Kindled Bolt".into())),
                ("power_type", AlgebraicValue::U8(3)),
                ("aura_interrupt", AlgebraicValue::U16(7)),
                ("cost", AlgebraicValue::U32(40)),
                ("family_flags", AlgebraicValue::U64(u64::MAX)),
                ("equipped_item_class", AlgebraicValue::I32(-2)),
                ("speed_yps", AlgebraicValue::F32(24.5.into())),
                ("is_negative", AlgebraicValue::Bool(true)),
            ],
        )
        .expect("every column is the spell's");

        assert_eq!(spell.name, "Kindled Bolt");
        assert_eq!(
            (spell.power_type, spell.aura_interrupt, spell.cost),
            (3, 7, 40)
        );
        assert_eq!(spell.family_flags, u64::MAX);
        assert_eq!(spell.equipped_item_class, -2);
        assert!((spell.speed_yps - 24.5).abs() < f32::EPSILON);
        assert!(spell.is_negative);
        assert_eq!(spell.spell_id, 133, "an unnamed column keeps its value");
    }

    #[test]
    fn a_nested_product_column_takes_its_value() {
        let at = AlgebraicValue::product([AlgebraicValue::I64(1_000_000)]);

        let spawn = set_columns(&defaulted::<CreatureSpawn>(9), [("respawn_at", at)])
            .expect("a timestamp is a product of its micros");

        assert_eq!(
            spawn.respawn_at,
            spacetimedb::Timestamp::from_micros_since_unix_epoch(1_000_000)
        );
        assert_eq!(spawn.despawn_at, spacetimedb::Timestamp::UNIX_EPOCH);
    }

    fn two_u32_columns() -> ProductType {
        ProductType::from([
            ("entry", AlgebraicType::U32),
            ("buy_count", AlgebraicType::U32),
        ])
    }

    #[test]
    fn each_declared_default_lands_on_the_column_it_names() {
        let defaults = BTreeMap::from([(1, AlgebraicValue::U32(1))]);

        let columns = columns_with_defaults(
            "game_demo",
            &two_u32_columns(),
            defaults,
            &Typespace::default(),
        );

        assert_eq!(columns[0].default, None);
        assert_eq!(columns[1].default, Some(AlgebraicValue::U32(1)));
    }

    #[test]
    #[should_panic(expected = "`game_demo.buy_count` declares a default of another type")]
    fn a_default_of_another_type_fails_the_first_reflect() {
        let defaults = BTreeMap::from([(1, AlgebraicValue::String("1".into()))]);

        columns_with_defaults(
            "game_demo",
            &two_u32_columns(),
            defaults,
            &Typespace::default(),
        );
    }

    #[test]
    #[should_panic(expected = "`game_demo` declares defaults for column ids it lacks: [2]")]
    fn a_default_for_a_column_past_the_row_fails_the_first_reflect() {
        let defaults = BTreeMap::from([(2, AlgebraicValue::U32(1))]);

        columns_with_defaults(
            "game_demo",
            &two_u32_columns(),
            defaults,
            &Typespace::default(),
        );
    }

    #[test]
    fn a_name_the_row_lacks_is_refused_with_its_table_key_and_column() {
        let refusal = set_columns(
            &defaulted::<ItemTemplate>(25),
            [("charm", AlgebraicValue::U8(1))],
        )
        .err()
        .expect("the item has no `charm`");

        assert_eq!(
            refusal.to_string(),
            "`game_item_template` row entry=25 has no column `charm`"
        );
    }

    #[test]
    fn a_value_of_another_type_is_refused_rather_than_narrowed() {
        let refusal = set_columns(
            &defaulted::<ItemTemplate>(25),
            [("buy_price", AlgebraicValue::U8(9))],
        )
        .err()
        .expect("a u8 is not a u32");

        assert_eq!(
            refusal.to_string(),
            "`game_item_template` row entry=25: column `buy_price` holds a u32, not a u8"
        );
    }
}
