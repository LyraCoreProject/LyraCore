use std::collections::{BTreeMap, HashMap};

use super::*;

pub(super) const FAMILY: &str = lyracore_package_delta::PET_FAMILY;

// Spell.dbc SPELL_EFFECT_LEARN_SPELL and SPELL_EFFECT_LEARN_PET_SPELL.
const LEARN_EFFECTS: [u32; 2] = [36, 57];

/// vmangos `ObjectMgr::LoadPetCreateSpells`: a `pet_spell_data` list wins over the create row.
fn create_spell_rows(dump: &impl TableRows) -> Result<(Vec<Row>, usize)> {
    let mut teaches: HashMap<u32, Option<u32>> = HashMap::new();
    for row in dump
        .columns(
            "spell_template",
            &["entry", "effect1", "effectTriggerSpell1"],
        )?
        .iter()
    {
        let learn = LEARN_EFFECTS.contains(&row.number("effect1")?);
        teaches.insert(
            row.number("entry")?,
            learn.then_some(row.number("effectTriggerSpell1")?),
        );
    }
    let slots = |row: &crate::world_source::Row, columns: [&str; 4]| -> Result<[u32; 4]> {
        let mut spells = [0u32; 4];
        for (spell, column) in spells.iter_mut().zip(columns) {
            *spell = row.number(column)?;
        }
        Ok(spells)
    };
    let mut lists = HashMap::new();
    for row in dump.rows("pet_spell_data")?.iter() {
        lists.insert(
            row.number::<u32>("entry")?,
            slots(row, ["spell_id1", "spell_id2", "spell_id3", "spell_id4"])?,
        );
    }
    let mut spells_of: BTreeMap<u32, [u32; 4]> = BTreeMap::new();
    for row in dump.rows("petcreateinfo_spell")?.iter() {
        let taught = slots(row, ["spell1", "spell2", "spell3", "spell4"])?
            .map(|spell| teaches.get(&spell).copied().flatten().unwrap_or(spell));
        spells_of.insert(row.number("entry")?, taught);
    }
    for row in dump
        .columns("creature_template", &["entry", "pet_spell_list_id"])?
        .iter()
    {
        if let Some(list) = lists.get(&row.number::<u32>("pet_spell_list_id")?) {
            spells_of.insert(row.number("entry")?, *list);
        }
    }
    let mut missing = 0;
    let mut rows = Vec::new();
    for (entry, spells) in spells_of {
        let spells = spells.map(|spell| {
            if spell != 0 && !teaches.contains_key(&spell) {
                missing += 1;
                0
            } else {
                spell
            }
        });
        if spells[0] != 0 {
            let [first, second, third, fourth] = spells;
            rows.push(
                Row::new()
                    .with("creature_entry", entry)
                    .with("spell_1", first)
                    .with("spell_2", second)
                    .with("spell_3", third)
                    .with("spell_4", fourth),
            );
        }
    }
    Ok((rows, missing))
}

/// vmangos `ObjectMgr::LoadPetLevelInfo`: one row per pet entry and level from 1 to 255.
fn level_stat_rows(dump: &impl TableRows) -> Result<Vec<Row>> {
    let mut rows = BTreeMap::new();
    for row in dump
        .columns(
            "pet_levelstats",
            &[
                "entry",
                "level",
                "health",
                "mana",
                "armor",
                "intellect",
                "spirit",
            ],
        )?
        .iter()
    {
        let (entry, level): (u32, u32) = (row.number("entry")?, row.number("level")?);
        if !(1..=255).contains(&level) {
            continue;
        }
        let id = (u64::from(entry) << 8) | u64::from(level);
        rows.insert(
            id,
            Row::new()
                .with("id", id)
                .with("entry", entry)
                .with("level", level)
                .with("health", row.number::<u32>("health")?)
                .with("mana", row.number::<u32>("mana")?)
                .with("armor", row.number::<u32>("armor")?)
                .with("intellect", row.number::<u32>("intellect")?)
                .with("spirit", row.number::<u32>("spirit")?),
        );
    }
    Ok(rows.into_values().collect())
}

pub(super) fn plan(dump: &impl TableRows) -> Result<DumpPlan> {
    let (create_spells, missing_spells) = create_spell_rows(dump)?;
    let level_stats = level_stat_rows(dump)?;
    let count = (create_spells.len() + level_stats.len()) as u64;
    let manifest = serde_json::json!({
        "format_version": 1,
        "source": "vmangos",
        "family": FAMILY,
        "patch": crate::source_selection::PATCH,
        "client_build": crate::source_selection::CLIENT_BUILD,
        "findings": [{
            "code": "pets.missing-spell",
            "classification": "unsupported",
            "occurrences": missing_spells,
        }],
    });
    Ok(DumpPlan {
        loads: vec![
            TableLoad::new(FAMILY, "game_pet_create_spell", create_spells),
            TableLoad::new(FAMILY, "game_pet_level_stats", level_stats),
        ],
        stamps: vec![(FAMILY, count)],
        world_source_manifest: Some(serde_json::to_string_pretty(&manifest)?),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_source::{sqlite_fixture, FixtureTable};
    use rusqlite::types::Value::Integer as N;

    const INTEGER: &str = "INTEGER";

    fn pet_source() -> crate::world_source::WorldSource {
        let spell = |entry, effect, trigger| {
            [
                ("entry", N(entry)),
                ("build", N(5875)),
                ("effect1", N(effect)),
                ("effectTriggerSpell1", N(trigger)),
            ]
        };
        let template = |entry, list| {
            [
                ("entry", N(entry)),
                ("patch", N(10)),
                ("pet_spell_list_id", N(list)),
            ]
        };
        let list = |entry, build, first, second| {
            [
                ("entry", N(entry)),
                ("build", N(build)),
                ("spell_id1", N(first)),
                ("spell_id2", N(second)),
                ("spell_id3", N(0)),
                ("spell_id4", N(0)),
            ]
        };
        let create = |entry, first, second, last_patch| {
            [
                ("entry", N(entry)),
                ("spell1", N(first)),
                ("spell2", N(second)),
                ("spell3", N(0)),
                ("spell4", N(0)),
                ("patch_min", N(0)),
                ("patch_max", N(last_patch)),
            ]
        };
        let stats = |entry, level, mana| {
            [
                ("entry", N(entry)),
                ("level", N(level)),
                ("health", N(400)),
                ("mana", N(mana)),
                ("armor", N(900)),
                ("intellect", N(70)),
                ("spirit", N(80)),
            ]
        };
        sqlite_fixture(&[
            FixtureTable {
                name: "spell_template",
                columns: &[
                    ("entry", INTEGER),
                    ("build", INTEGER),
                    ("effect1", INTEGER),
                    ("effectTriggerSpell1", INTEGER),
                ],
                key: &["entry", "build"],
                rows: &[
                    &spell(3110, 6, 0),
                    &spell(4000, 36, 3110),
                    &spell(17253, 2, 0),
                    &spell(23145, 6, 0),
                ],
            },
            FixtureTable {
                name: "creature_template",
                columns: &[
                    ("entry", INTEGER),
                    ("patch", INTEGER),
                    ("pet_spell_list_id", INTEGER),
                ],
                key: &["entry", "patch"],
                rows: &[&template(416, 0), &template(1201, 5800), &template(1202, 0)],
            },
            FixtureTable {
                name: "pet_spell_data",
                columns: &[
                    ("entry", INTEGER),
                    ("build", INTEGER),
                    ("spell_id1", INTEGER),
                    ("spell_id2", INTEGER),
                    ("spell_id3", INTEGER),
                    ("spell_id4", INTEGER),
                ],
                key: &["entry", "build"],
                rows: &[
                    &list(5800, 0, 17253, 0),
                    &list(5800, 4695, 17253, 23145),
                    &list(5800, 6005, 1, 1),
                ],
            },
            FixtureTable {
                name: "petcreateinfo_spell",
                columns: &[
                    ("entry", INTEGER),
                    ("spell1", INTEGER),
                    ("spell2", INTEGER),
                    ("spell3", INTEGER),
                    ("spell4", INTEGER),
                    ("patch_min", INTEGER),
                    ("patch_max", INTEGER),
                ],
                key: &["entry"],
                rows: &[
                    &create(416, 4000, 9999, 10),
                    &create(1201, 3110, 0, 10),
                    &create(1202, 3110, 0, 9),
                ],
            },
            FixtureTable {
                name: "pet_levelstats",
                columns: &[
                    ("entry", INTEGER),
                    ("level", INTEGER),
                    ("health", INTEGER),
                    ("mana", INTEGER),
                    ("armor", INTEGER),
                    ("intellect", INTEGER),
                    ("spirit", INTEGER),
                ],
                key: &["entry", "level"],
                rows: &[
                    &stats(416, 20, 643),
                    &stats(416, 0, 1),
                    &stats(416, 21, 677),
                ],
            },
        ])
        .unwrap()
    }

    #[test]
    fn a_pet_takes_its_dbc_list_else_its_create_row_and_a_learn_spell_names_what_it_teaches() {
        let source = pet_source();
        let plan = plan(&source).unwrap();
        // Learn spell 4000 teaches 3110 and unknown 9999 ends the list; 1201 takes its list.
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_create_spell"),
            [
                "creature_entry=416,spell_1=3110,spell_2=0,spell_3=0,spell_4=0",
                "creature_entry=1201,spell_1=17253,spell_2=23145,spell_3=0,spell_4=0",
            ]
        );
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_level_stats"),
            [
                "id=106516,entry=416,level=20,health=400,mana=643,armor=900,intellect=70,spirit=80",
                "id=106517,entry=416,level=21,health=400,mana=677,armor=900,intellect=70,spirit=80",
            ]
        );
        assert_eq!(plan.stamps, [("pets", 4)]);
        let manifest: serde_json::Value =
            serde_json::from_str(plan.world_source_manifest.as_ref().unwrap()).unwrap();
        assert_eq!(manifest["findings"][0]["code"], "pets.missing-spell");
        assert_eq!(manifest["findings"][0]["occurrences"], 1);
    }

    /// One load of every table the `pets` family builds, each with rows.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        plan(&pet_source()).unwrap().loads
    }
}
