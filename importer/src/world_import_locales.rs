use super::{global, Row, TableLoad, TableRows};
use anyhow::Result;
use lyracore_shared::constants::localized_text::*;

const SOURCES: &[(&str, &str, &[(u32, &str)])] = &[
    (
        "locales_creature",
        "entry",
        &[(CREATURE, "name_loc"), (SUBNAME, "subname_loc")],
    ),
    ("locales_gameobject", "entry", &[(GAMEOBJECT, "name_loc")]),
    (
        "locales_item",
        "entry",
        &[(ITEM, "name_loc"), (DESCRIPTION, "description_loc")],
    ),
    ("locales_area", "Entry", &[(AREA, "NameLoc")]),
    (
        "locales_broadcast_text",
        "entry",
        &[(MALE, "male_text_loc"), (FEMALE, "female_text_loc")],
    ),
];

pub(super) fn load(dump: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    let mut rows = Vec::new();
    for &(table, id, fields) in SOURCES {
        let source = dump.rows(table)?;
        for &(field, prefix) in fields {
            let columns: Vec<_> = (1..=8).map(|i| format!("{prefix}{i}")).collect();
            for record in source.iter() {
                let mut row = Row::new().with("id", key(field, record.number(id)?));
                let mut present = false;
                for (i, column) in columns.iter().enumerate() {
                    let text = record.optional_text(column)?.unwrap_or_default();
                    present |= !text.is_empty();
                    row = row.with(format!("loc{}", i + 1), text);
                }
                if present {
                    rows.push(row);
                }
            }
        }
    }
    Ok(global("game_localized_text", rows))
}

#[cfg(test)]
pub(super) fn fixture(connection: &rusqlite::Connection) {
    for &(table, id, fields) in SOURCES {
        let mut columns = vec![format!("{id} INTEGER")];
        for &(_, prefix) in fields {
            columns.extend((1..=8).map(|i| format!("{prefix}{i} TEXT")));
        }
        connection
            .execute_batch(&format!("CREATE TABLE {table} ({})", columns.join(",")))
            .unwrap();
    }
    connection.execute_batch("INSERT INTO locales_creature (entry,name_loc2,subname_loc3) VALUES (6,'Vermine kobold','Händler')").unwrap();
}

#[test]
fn creature_names_and_titles_keep_independent_locale_slots() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    fixture(&connection);
    let source = crate::world_source::WorldSource::fixture(connection);
    let rows = load(&source).unwrap().text();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].contains("loc2='Vermine kobold',loc3=''"));
    assert!(rows[1].contains("loc2='',loc3='Händler'"));
}
