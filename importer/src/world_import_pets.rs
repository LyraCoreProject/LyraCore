use std::collections::{BTreeMap, HashMap};

use super::*;

pub(super) const FAMILY: &str = lyracore_package_delta::PET_FAMILY;

// Spell.dbc SPELL_EFFECT_LEARN_SPELL and SPELL_EFFECT_LEARN_PET_SPELL.
const LEARN_EFFECTS: [u32; 2] = [36, 57];

/// vmangos `ObjectMgr::LoadPetCreateSpells`: a `pet_spell_data` list wins over the create row.
/// Beside each pet's create spells it returns the learn spell that taught one: the create row's
/// own learn spell, or for a list the highest learn spell that teaches the listed spell.
fn create_spell_rows(dump: &impl TableRows) -> Result<(Vec<Row>, Vec<Row>, usize)> {
    let mut teaches: HashMap<u32, Option<u32>> = HashMap::new();
    let mut learn_of: HashMap<u32, u32> = HashMap::new();
    for row in dump
        .columns(
            "spell_template",
            &["entry", "effect1", "effectTriggerSpell1"],
        )?
        .iter()
    {
        let entry: u32 = row.number("entry")?;
        let taught: u32 = row.number("effectTriggerSpell1")?;
        let learn = LEARN_EFFECTS.contains(&row.number("effect1")?);
        teaches.insert(entry, learn.then_some(taught));
        if learn && taught != 0 {
            let highest = learn_of.entry(taught).or_insert(entry);
            *highest = (*highest).max(entry);
        }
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
    // Each slot is the pet's spell and the learn spell that names it, or 0.
    let mut spells_of: BTreeMap<u32, [(u32, u32); 4]> = BTreeMap::new();
    for row in dump.rows("petcreateinfo_spell")?.iter() {
        let created = slots(row, ["spell1", "spell2", "spell3", "spell4"])?.map(|spell| {
            match teaches.get(&spell).copied().flatten() {
                Some(taught) => (taught, spell),
                None => (spell, 0),
            }
        });
        spells_of.insert(row.number("entry")?, created);
    }
    for row in dump
        .columns("creature_template", &["entry", "pet_spell_list_id"])?
        .iter()
    {
        if let Some(list) = lists.get(&row.number::<u32>("pet_spell_list_id")?) {
            spells_of.insert(
                row.number("entry")?,
                list.map(|spell| (spell, learn_of.get(&spell).copied().unwrap_or(0))),
            );
        }
    }
    let mut missing = 0;
    let mut rows = Vec::new();
    let mut teach_rows = BTreeMap::new();
    for (entry, spells) in spells_of {
        let spells = spells.map(|(spell, learn)| {
            if spell != 0 && !teaches.contains_key(&spell) {
                missing += 1;
                (0, 0)
            } else {
                (spell, learn)
            }
        });
        if spells[0].0 != 0 {
            let [first, second, third, fourth] = spells.map(|(spell, _)| spell);
            rows.push(
                Row::new()
                    .with("creature_entry", entry)
                    .with("spell_1", first)
                    .with("spell_2", second)
                    .with("spell_3", third)
                    .with("spell_4", fourth),
            );
            for (spell, learn) in spells {
                if spell != 0 && learn != 0 {
                    let id = (u64::from(entry) << 32) | u64::from(spell);
                    teach_rows.insert(
                        id,
                        Row::new()
                            .with("id", id)
                            .with("creature_entry", entry)
                            .with("pet_spell", spell)
                            .with("learn_spell", learn),
                    );
                }
            }
        }
    }
    Ok((rows, teach_rows.into_values().collect(), missing))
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
                "strength",
                "agility",
                "stamina",
                "dmg_min",
                "dmg_max",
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
                .with("spirit", row.number::<u32>("spirit")?)
                .with("strength", row.number::<u32>("strength")?)
                .with("agility", row.number::<u32>("agility")?)
                .with("stamina", row.number::<u32>("stamina")?)
                .with("damage_min", row.number::<f32>("dmg_min")?)
                .with("damage_max", row.number::<f32>("dmg_max")?),
        );
    }
    Ok(rows.into_values().collect())
}

/// vmangos `SpellMgr::LoadSpellPetAuras`: the Aura a pet of `pet_entry` takes while its owner
/// holds `spell_id`; entry 0 is every pet.
fn owner_aura_rows(dump: &impl TableRows) -> Result<Vec<Row>> {
    let mut rows = BTreeMap::new();
    for row in dump.rows("spell_pet_auras")?.iter() {
        let (spell, pet, aura): (u32, u32, u32) = (
            row.number("spell")?,
            row.number("pet")?,
            row.number("aura")?,
        );
        if spell == 0 || aura == 0 {
            continue;
        }
        let id = (u64::from(spell) << 32) | u64::from(pet);
        rows.insert(
            id,
            Row::new()
                .with("id", id)
                .with("spell_id", spell)
                .with("pet_entry", pet)
                .with("aura_spell", aura),
        );
    }
    Ok(rows.into_values().collect())
}

pub(super) fn plan(dump: &impl TableRows) -> Result<DumpPlan> {
    let (create_spells, teach_spells, missing_spells) = create_spell_rows(dump)?;
    let level_stats = level_stat_rows(dump)?;
    let owner_auras = owner_aura_rows(dump)?;
    let count =
        (create_spells.len() + level_stats.len() + owner_auras.len() + teach_spells.len()) as u64;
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
            TableLoad::new(FAMILY, "game_pet_owner_aura", owner_auras),
            TableLoad::new(FAMILY, "game_pet_teach_spell", teach_spells),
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
                ("strength", N(60)),
                ("agility", N(50)),
                ("stamina", N(90)),
                ("dmg_min", rusqlite::types::Value::Real(30.5)),
                ("dmg_max", rusqlite::types::Value::Real(42.25)),
            ]
        };
        let owner_aura =
            |spell, pet, aura| [("spell", N(spell)), ("pet", N(pet)), ("aura", N(aura))];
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
                    &spell(17254, 36, 17253),
                    &spell(17260, 57, 17253),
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
                    ("strength", INTEGER),
                    ("agility", INTEGER),
                    ("stamina", INTEGER),
                    ("dmg_min", "REAL"),
                    ("dmg_max", "REAL"),
                ],
                key: &["entry", "level"],
                rows: &[
                    &stats(416, 20, 643),
                    &stats(416, 0, 1),
                    &stats(416, 21, 677),
                ],
            },
            FixtureTable {
                name: "spell_pet_auras",
                columns: &[("spell", INTEGER), ("pet", INTEGER), ("aura", INTEGER)],
                key: &["spell", "pet"],
                rows: &[
                    &owner_aura(19578, 0, 19579),
                    &owner_aura(23785, 416, 23759),
                    &owner_aura(23785, 417, 0),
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
                "id=106516,entry=416,level=20,health=400,mana=643,armor=900,intellect=70,spirit=80,strength=60,agility=50,stamina=90,damage_min=30.5,damage_max=42.25",
                "id=106517,entry=416,level=21,health=400,mana=677,armor=900,intellect=70,spirit=80,strength=60,agility=50,stamina=90,damage_min=30.5,damage_max=42.25",
            ]
        );
        // A row with no Aura is dropped; entry 0 serves every pet.
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_owner_aura"),
            [
                "id=84086869721088,spell_id=19578,pet_entry=0,aura_spell=19579",
                "id=102155797135776,spell_id=23785,pet_entry=416,aura_spell=23759",
            ]
        );
        // 416's create row names its learn spell; 1201's list takes the highest one that teaches.
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_teach_spell"),
            [
                "id=1786706398246,creature_entry=416,pet_spell=3110,learn_spell=4000",
                "id=5158255739749,creature_entry=1201,pet_spell=17253,learn_spell=17260",
            ]
        );
        assert_eq!(plan.stamps, [("pets", 8)]);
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
