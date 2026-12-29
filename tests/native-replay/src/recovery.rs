// Shard Start changes session and logout fields. These gameplay values must survive it.
use super::*;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::ProductValue;
use spacetimedb_schema::schema::{Schema, TableSchema};

const SAVED: &[(&str, &[&str])] = &[
    (
        "game_character",
        &["guid", "money", "xp", "level", "map_id", "x", "y", "z"],
    ),
    (
        "game_item_instance",
        &["guid", "owner_guid", "entry", "stack_count", "slot"],
    ),
    (
        "game_mail",
        &[
            "id",
            "sender_guid",
            "recipient_guid",
            "money",
            "item_entry",
            "item_stack_count",
        ],
    ),
    (
        "game_character_quest",
        &["character_guid", "quest_entry", "rewarded"],
    ),
    (
        "game_player_reputation",
        &["character_guid", "faction_id", "standing"],
    ),
];

pub type Saved = BTreeMap<String, BTreeMap<Vec<u8>, Vec<Vec<u8>>>>;

pub fn capture(def: &ModuleDef, tables: &Tables) -> Result<Saved> {
    let mut saved = Saved::new();
    for &(name, fields) in SAVED {
        let table = def
            .tables()
            .find(|t| &*t.accessor_name == name)
            .context("missing recovery table")?;
        let schema = TableSchema::from_module_def(def, table, (), TableId::SENTINEL);
        let mut records = BTreeMap::new();
        for bytes in tables.get(name).into_iter().flatten() {
            let row = ProductValue::decode(&schema.row_type, &mut &bytes[..])?;
            let mut cells = vec![];
            for field in fields {
                let col = schema
                    .get_column_id_by_name(field)
                    .with_context(|| format!("missing {name}.{field}"))?;
                cells.push(bsatn::to_vec(&row.elements[col.0 as usize])?);
            }
            let mut key = cells[0].clone();
            if matches!(name, "game_character_quest" | "game_player_reputation") {
                key.extend(&cells[1]);
            }
            ensure!(
                records.insert(key, cells).is_none(),
                "duplicate saved row in {name}"
            );
        }
        saved.insert(name.to_owned(), records);
    }
    Ok(saved)
}

pub fn check(before: Saved, after: Saved) -> Result<()> {
    for &(table, fields) in SAVED {
        ensure!(
            before[table].len() == after[table].len(),
            "row count changed on restart in {table}"
        );
        for (key, old) in &before[table] {
            let new = after[table]
                .get(key)
                .with_context(|| format!("lost {table} row {key:?} on restart"))?;
            for ((field, a), b) in fields.iter().zip(old).zip(new) {
                ensure!(
                    a == b,
                    "{table}.{field} changed on restart for {key:?}: {a:?} to {b:?}"
                );
            }
        }
    }
    Ok(())
}
