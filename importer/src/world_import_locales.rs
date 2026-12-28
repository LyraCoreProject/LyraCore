use super::{global, Row, TableLoad, TableRows};
use anyhow::Result;
use lyracore_shared::constants::localized_text::*;

type LocaleSource<'a> = (&'a str, &'a str, &'a [(u32, &'a str)]);

const SOURCES: &[LocaleSource<'static>] = &[
    (
        "locales_creature",
        "entry",
        &[(CREATURE, "name_loc"), (SUBNAME, "subname_loc")],
    ),
    ("locales_gameobject", "entry", &[(GAMEOBJECT, "name_loc")]),
    (
        "locales_gossip_menu_option",
        "menu_id",
        &[(GOSSIP, "option_text_loc")],
    ),
    (
        "locales_item",
        "entry",
        &[(ITEM, "name_loc"), (DESCRIPTION, "description_loc")],
    ),
    ("locales_spell", "entry", &[(SPELL_NAME, "name_loc")]),
    ("locales_area", "Entry", &[(AREA, "NameLoc")]),
    (
        "locales_broadcast_text",
        "entry",
        &[(MALE, "male_text_loc"), (FEMALE, "female_text_loc")],
    ),
    (
        "locales_quest",
        "entry",
        &[
            (TITLE, "Title_loc"),
            (DETAILS, "Details_loc"),
            (OBJECTIVES, "Objectives_loc"),
            (OFFER, "OfferRewardText_loc"),
            (REQUEST, "RequestItemsText_loc"),
            (END, "EndText_loc"),
            (LABEL1, "ObjectiveText1_loc"),
            (LABEL2, "ObjectiveText2_loc"),
            (LABEL3, "ObjectiveText3_loc"),
            (LABEL4, "ObjectiveText4_loc"),
        ],
    ),
    ("locales_page_text", "entry", &[(PAGE, "Text_loc")]),
    (
        "locales_points_of_interest",
        "entry",
        &[(POI, "icon_name_loc")],
    ),
    ("npc_trainer_greeting", "entry", &[(TRAINER, "content_loc")]),
    ("mangos_string", "entry", &[(SYSTEM, "content_loc")]),
    (
        "quest_greeting",
        "entry",
        &[(GREETING_CREATURE, "content_loc")],
    ),
];

const LOCALE_COLUMNS: [&str; 8] = [
    "loc_1", "loc_2", "loc_3", "loc_4", "loc_5", "loc_6", "loc_7", "loc_8",
];

pub(super) fn load(dump: &(impl TableRows + ?Sized), client: Option<&str>) -> Result<TableLoad> {
    let mut rows = Vec::new();
    for &(table, id, fields) in SOURCES {
        let source = dump.rows(table)?;
        for &(field, prefix) in fields {
            let slots = if field == SPELL_NAME { 6 } else { 8 };
            let columns: Vec<_> = (1..=slots).map(|i| format!("{prefix}{i}")).collect();
            for record in source.iter() {
                let field = if table == "quest_greeting" && record.number::<u8>("type")? == 1 {
                    GREETING_OBJECT
                } else {
                    field
                };
                let entry = if field == GOSSIP {
                    gossip_option(record.number(id)?, record.number("id")?)
                } else {
                    record.number(id)?
                };
                if field == SYSTEM && (801..=803).contains(&entry) {
                    let text = record.optional_text("content_default")?.unwrap_or_default();
                    let mut base = Row::new()
                        .with("id", key(SYSTEM_DEFAULT, entry))
                        .with(LOCALE_COLUMNS[0], text);
                    for &name in &LOCALE_COLUMNS[1..] {
                        base = base.with(name, "");
                    }
                    rows.push(base);
                }
                let mut row = Row::new().with("id", key(field, entry));
                let mut present = false;
                for (column, name) in columns.iter().zip(LOCALE_COLUMNS) {
                    let text = record.optional_text(column)?.unwrap_or_default();
                    present |= !text.is_empty();
                    row = row.with(name, text);
                }
                for &name in &LOCALE_COLUMNS[slots..] {
                    row = row.with(name, "");
                }
                if present {
                    rows.push(row);
                }
            }
        }
    }
    if let Some(dir) = client {
        use wow_dbc::{vanilla_tables::item_random_properties::ItemRandomProperties, DbcTable};
        let mut chain = crate::dbc::open_chain(std::path::Path::new(dir))?;
        let properties: ItemRandomProperties = crate::dbc::read_table(&mut chain)?;
        for property in properties.rows() {
            let suffix = &property.suffix;
            let mut row = Row::new().with("id", key(PROPERTY_SUFFIX, property.id.id));
            // The DBC has seven non-English columns. Missing translations use internalName.
            for (text, name) in [
                &suffix.ko_kr,
                &suffix.fr_fr,
                &suffix.de_de,
                &suffix.en_cn,
                &suffix.en_tw,
                &suffix.es_es,
                &suffix.es_mx,
                &property.name,
            ]
            .into_iter()
            .zip(LOCALE_COLUMNS)
            {
                let value = if text.is_empty() {
                    &property.name
                } else {
                    text
                };
                row = row.with(name, value.as_str());
            }
            rows.push(row);
        }
    }
    Ok(global("game_localized_text", rows))
}

#[cfg(test)]
pub(super) fn fixture(connection: &rusqlite::Connection) {
    for &(table, id, fields) in SOURCES {
        let mut columns = vec![format!("{id} INTEGER")];
        if table == "mangos_string" {
            columns.push("content_default TEXT".into());
        }
        if table == "locales_gossip_menu_option" {
            columns.push("id INTEGER".into());
        }
        if table == "quest_greeting" {
            columns.push("type INTEGER".into());
        }
        for &(field, prefix) in fields {
            let slots = if field == SPELL_NAME { 6 } else { 8 };
            columns.extend((1..=slots).map(|i| format!("{prefix}{i} TEXT")));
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
    let rows = load(&source, None).unwrap().text();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].contains("loc_2='Vermine kobold',loc_3=''"));
    assert!(rows[1].contains("loc_2='',loc_3='Händler'"));
}

#[test]
fn translated_options_keep_the_source_slot_including_menu_zero() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    fixture(&connection);
    connection
        .execute_batch(
            "INSERT INTO locales_gossip_menu_option (menu_id,id,option_text_loc3)
        VALUES (0,0,'Standard'),(900,2,'Weg'),(900,9,'Passwort')",
        )
        .unwrap();
    let source = crate::world_source::WorldSource::fixture(connection);
    let rows = load(&source, None).unwrap().text();
    for (entry, label) in [
        (0, "Standard"),
        (900 + (2 << 16), "Weg"),
        (900 + (9 << 16), "Passwort"),
    ] {
        assert!(rows.iter().any(
            |row| row.starts_with(&format!("id={},", key(GOSSIP, entry)))
                && row.contains(&format!("loc_3='{label}'"))
        ));
    }
}

#[test]
fn quest_two_and_greetings_keep_independent_translations() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    fixture(&connection);
    connection.execute_batch("INSERT INTO locales_quest (entry,Title_loc3,OfferRewardText_loc3,RequestItemsText_loc3,ObjectiveText4_loc3) VALUES (2,'Titel','Belohnung','Bitte','Ziel');
    INSERT INTO quest_greeting (entry,type,content_loc3) VALUES (2,0,'Person'),(2,1,'Objekt');
    INSERT INTO locales_page_text (entry,Text_loc3) VALUES (2,'Seite');
    INSERT INTO locales_points_of_interest (entry,icon_name_loc3) VALUES (2,'Ort');
    INSERT INTO npc_trainer_greeting (entry,content_loc3) VALUES (2,'Lehrer');
    INSERT INTO mangos_string (entry,content_loc3) VALUES (332,'Spielmeister');").unwrap();
    let source = crate::world_source::WorldSource::fixture(connection);
    let rows = load(&source, None).unwrap().text();
    for (field, value) in [
        (TITLE, "Titel"),
        (OFFER, "Belohnung"),
        (REQUEST, "Bitte"),
        (LABEL4, "Ziel"),
        (GREETING_CREATURE, "Person"),
        (GREETING_OBJECT, "Objekt"),
        (PAGE, "Seite"),
        (POI, "Ort"),
        (TRAINER, "Lehrer"),
        (SYSTEM, "Spielmeister"),
    ] {
        let id = key(field, if field == SYSTEM { 332 } else { 2 });
        assert!(rows
            .iter()
            .any(|r| r.contains(&format!("id={id},")) && r.contains(&format!("loc_3='{value}'"))));
    }
}

#[test]
fn spell_names_keep_six_locale_slots_and_skip_empty_translations() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    fixture(&connection);
    connection
        .execute_batch(
            "INSERT INTO locales_spell (entry,name_loc1,name_loc6)
             VALUES (42,'냉기','Escarcha'),(43,'',NULL)",
        )
        .unwrap();
    crate::vmangos_profile::SourceProfile::load()
        .unwrap()
        .check_table(&connection, "locales_spell")
        .unwrap();
    let source = crate::world_source::WorldSource::fixture(connection);
    let rows = load(&source, None).unwrap().text();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[2],
        format!(
            "id={},loc_1='냉기',loc_2='',loc_3='',loc_4='',loc_5='',loc_6='Escarcha',loc_7='',loc_8=''",
            key(SPELL_NAME, 42)
        )
    );
}
