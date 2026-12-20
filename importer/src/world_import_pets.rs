use std::collections::{BTreeMap, HashMap, HashSet};

use super::*;

pub(super) const FAMILY: &str = lyracore_package_delta::PET_FAMILY;

// Spell.dbc SPELL_EFFECT_LEARN_SPELL and SPELL_EFFECT_LEARN_PET_SPELL.
const LEARN_EFFECTS: [u32; 2] = [36, 57];
// Spell.dbc SPELL_EFFECT_DUMMY, SPELL_EFFECT_APPLY_AURA and SPELL_AURA_DUMMY.
const EFFECT_DUMMY: u32 = 3;
const EFFECT_APPLY_AURA: u32 = 6;
const AURA_DUMMY: u32 = 4;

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
    let mut authored = HashSet::new();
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
        authored.insert(entry);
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
    add_class_levels(dump, &authored, &mut rows)?;
    Ok(rows.into_values().collect())
}

/// Pet::InitStatsForLevel reads the owner's level, even outside the wild template's
/// range. Only entries with no PetLevelInfo use the class curve.
fn add_class_levels(
    dump: &impl TableRows,
    authored: &HashSet<u32>,
    rows: &mut BTreeMap<u64, Row>,
) -> Result<()> {
    const SUMMON_PET: u32 = 56;
    let effects = [
        "effect1",
        "effect2",
        "effect3",
        "effectMiscValue1",
        "effectMiscValue2",
        "effectMiscValue3",
    ];
    let mut missing = HashSet::new();
    for spell in dump.columns("spell_template", &effects)?.iter() {
        for (kind, misc) in effects[..3].iter().zip(&effects[3..]) {
            if spell.number::<u32>(kind)? == SUMMON_PET {
                let entry = spell.number::<i32>(misc)?;
                if entry > 1 && !authored.contains(&(entry as u32)) {
                    missing.insert(entry as u32);
                }
            }
        }
    }
    let mut templates = BTreeMap::new();
    if !missing.is_empty() {
        let columns = [
            "entry",
            "unit_class",
            "health_multiplier",
            "mana_multiplier",
            "armor_multiplier",
            "damage_multiplier",
            "damage_variance",
        ];
        for template in dump.columns("creature_template", &columns)?.iter() {
            let entry = template.number::<u32>("entry")?;
            if missing.contains(&entry) {
                templates.insert(entry, Some(template.clone()));
            }
        }
    }
    // Hunter pets are warriors and ignore all template multipliers.
    if !authored.contains(&1) {
        templates.insert(1, None);
    }
    let levels = dump.rows("creature_classlevelstats")?;
    for (entry, template) in templates {
        let factor = |column: &str, default: f32| -> Result<f32> {
            let Some(template) = &template else {
                return Ok(default);
            };
            let value = template.number::<f32>(column)?;
            anyhow::ensure!(
                value.is_finite() && value >= 0.0,
                "invalid {entry}.{column}"
            );
            Ok(value)
        };
        let class = template
            .as_ref()
            .map(|t| t.number::<u32>("unit_class"))
            .transpose()?
            .unwrap_or(1);
        let health = factor("health_multiplier", 1.0)?;
        let mana = factor("mana_multiplier", 0.0)?;
        let armor = factor("armor_multiplier", 1.0)?;
        let damage = factor("damage_multiplier", 0.0)?;
        let variance = factor("damage_variance", 0.0)?;
        anyhow::ensure!(variance <= 1.0, "invalid {entry}.damage_variance");
        for base in levels.iter() {
            let level = base.number::<u32>("level")?;
            if base.number::<u32>("class")? != class || !(1..=255).contains(&level) {
                continue;
            }
            let stat = |column| base.number::<i32>(column).map(|n| n.max(1) as u32);
            let average = base.number::<f32>("melee_damage")? * damage;
            let spread = average * variance;
            let id = (u64::from(entry) << 8) | u64::from(level);
            rows.insert(
                id,
                Row::new()
                    .with("id", id)
                    .with("entry", entry)
                    .with("level", level)
                    .with("health", (stat("health")? as f32 * health) as u32)
                    .with("mana", (base.number::<f32>("mana")?.abs() * mana) as u32)
                    .with("armor", (base.number::<f32>("armor")? * armor) as u32)
                    .with("intellect", stat("intellect")?)
                    .with("spirit", stat("spirit")?)
                    .with("strength", stat("strength")?)
                    .with("agility", stat("agility")?)
                    .with("stamina", stat("stamina")?)
                    .with("damage_min", average - spread)
                    .with("damage_max", average + spread),
            );
        }
    }
    Ok(())
}

/// vmangos `Unit::AddPetAura` runs only from `Aura::HandleAuraDummy` and `Spell::EffectDummy`:
/// the spells with a dummy Aura or a dummy effect.
fn dummy_spells(dump: &impl TableRows) -> Result<HashSet<u32>> {
    const EFFECTS: [(&str, &str); 3] = [
        ("effect1", "effectApplyAuraName1"),
        ("effect2", "effectApplyAuraName2"),
        ("effect3", "effectApplyAuraName3"),
    ];
    let mut columns = vec!["entry"];
    for (effect, aura) in EFFECTS {
        columns.extend([effect, aura]);
    }
    let mut spells = HashSet::new();
    for row in dump.columns("spell_template", &columns)?.iter() {
        let mut dummy = false;
        for (effect, aura) in EFFECTS {
            let effect: u32 = row.number(effect)?;
            dummy |= effect == EFFECT_DUMMY
                || (effect == EFFECT_APPLY_AURA && row.number::<u32>(aura)? == AURA_DUMMY);
        }
        if dummy {
            spells.insert(row.number("entry")?);
        }
    }
    Ok(spells)
}

/// vmangos `SpellMgr::LoadSpellPetAuras`: the Aura a pet of `pet_entry` takes while its owner
/// holds `spell_id`; entry 0 is every pet.
fn owner_aura_rows(dump: &impl TableRows) -> Result<Vec<Row>> {
    let dummy = dummy_spells(dump)?;
    let mut rows = BTreeMap::new();
    for row in dump.rows("spell_pet_auras")?.iter() {
        let (spell, pet, aura): (u32, u32, u32) = (
            row.number("spell")?,
            row.number("pet")?,
            row.number("aura")?,
        );
        if spell == 0 || aura == 0 || !dummy.contains(&spell) {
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

/// One candidate of a charm slot: spell, availability in percent, cooldown bounds in seconds.
type CharmCandidate = (u32, f64, u32, u32);

/// vmangos `CharmInfo::InitCharmCreateSpells` `onlyselfcast`: every implicit target A is the
/// caster (1) or none (0).
fn only_self_cast_spells(dump: &impl TableRows) -> Result<HashMap<u32, bool>> {
    const TARGETS: [&str; 3] = [
        "effectImplicitTargetA1",
        "effectImplicitTargetA2",
        "effectImplicitTargetA3",
    ];
    let mut columns = vec!["entry"];
    columns.extend(TARGETS);
    let mut spells = HashMap::new();
    for row in dump.columns("spell_template", &columns)?.iter() {
        let mut only_self = true;
        for column in TARGETS {
            only_self &= matches!(row.number::<u32>(column)?, 0 | 1);
        }
        spells.insert(row.number("entry")?, only_self);
    }
    Ok(spells)
}

/// vmangos `ObjectMgr::LoadCreatureCharmSpells`: each candidate of a creature's four charm slots.
fn charm_spell_rows(dump: &impl TableRows) -> Result<Vec<Row>> {
    let only_self_cast = only_self_cast_spells(dump)?;
    let mut candidates: BTreeMap<(u32, u8), Vec<CharmCandidate>> = BTreeMap::new();
    for row in dump.rows("creature_charm_spells")?.iter() {
        let (entry, slot): (u32, u8) = (row.number("entry")?, row.number("slot")?);
        let availability: f64 = row.number("availability")?;
        if entry == 0 || slot >= 4 || !(availability > 0.0 && availability <= 100.0) {
            continue;
        }
        let (low, high): (u32, u32) = (row.number("cooldown_min")?, row.number("cooldown_max")?);
        candidates.entry((entry, slot)).or_default().push((
            row.number("spell_id")?,
            availability,
            low.min(high),
            low.max(high),
        ));
    }
    let mut rows = Vec::new();
    for ((entry, slot), mut spells) in candidates {
        spells.sort_by_key(|&(spell, ..)| spell);
        for (ordinal, (spell, availability, cooldown_min, cooldown_max)) in (0u64..16).zip(spells) {
            rows.push(
                Row::new()
                    .with(
                        "id",
                        (u64::from(entry) << 8) | (u64::from(slot) << 4) | ordinal,
                    )
                    .with("creature_entry", entry)
                    .with("slot", slot)
                    .with("availability", availability as f32)
                    .with("spell_id", spell)
                    .with("cooldown_min_secs", cooldown_min)
                    .with("cooldown_max_secs", cooldown_max)
                    .with(
                        "only_self_cast",
                        only_self_cast.get(&spell).copied().unwrap_or(false),
                    ),
            );
        }
    }
    Ok(rows)
}

pub(super) fn plan(dump: &impl TableRows) -> Result<DumpPlan> {
    let (create_spells, teach_spells, missing_spells) = create_spell_rows(dump)?;
    let level_stats = level_stat_rows(dump)?;
    let owner_auras = owner_aura_rows(dump)?;
    let charm_spells = charm_spell_rows(dump)?;
    let mut names = BTreeMap::new();
    for row in dump.rows("pet_name_generation")?.iter() {
        let id = row.number::<u32>("id")?;
        names.insert(
            id,
            Row::new()
                .with("id", id)
                .with("creature_entry", row.number::<u32>("entry")?)
                .with("second", row.number::<u8>("half")? != 0)
                .with("word", row.text("word")?.to_owned()),
        );
    }
    let count = (create_spells.len()
        + level_stats.len()
        + owner_auras.len()
        + teach_spells.len()
        + names.len()
        + charm_spells.len()) as u64;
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
            TableLoad::new(FAMILY, "game_creature_charm_spell", charm_spells),
            TableLoad::new(FAMILY, "game_pet_create_spell", create_spells),
            TableLoad::new(FAMILY, "game_pet_level_stats", level_stats),
            TableLoad::new(FAMILY, "game_pet_name_part", names.into_values().collect()),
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

    const SPELL_COLUMNS: [(&str, &str); 15] = [
        ("entry", INTEGER),
        ("build", INTEGER),
        ("effect1", INTEGER),
        ("effect2", INTEGER),
        ("effect3", INTEGER),
        ("effectApplyAuraName1", INTEGER),
        ("effectApplyAuraName2", INTEGER),
        ("effectApplyAuraName3", INTEGER),
        ("effectTriggerSpell1", INTEGER),
        ("effectMiscValue1", INTEGER),
        ("effectMiscValue2", INTEGER),
        ("effectMiscValue3", INTEGER),
        ("effectImplicitTargetA1", INTEGER),
        ("effectImplicitTargetA2", INTEGER),
        ("effectImplicitTargetA3", INTEGER),
    ];

    /// A `spell_template` row with one effect, aimed at the caster unless it deals damage.
    fn spell(
        entry: i64,
        effect: i64,
        aura: i64,
        trigger: i64,
    ) -> [(&'static str, rusqlite::types::Value); 12] {
        [
            ("entry", N(entry)),
            ("build", N(5875)),
            ("effect1", N(effect)),
            ("effect2", N(0)),
            ("effect3", N(0)),
            ("effectApplyAuraName1", N(aura)),
            ("effectApplyAuraName2", N(0)),
            ("effectApplyAuraName3", N(0)),
            ("effectTriggerSpell1", N(trigger)),
            ("effectImplicitTargetA1", N(if effect == 2 { 6 } else { 1 })),
            ("effectImplicitTargetA2", N(0)),
            ("effectImplicitTargetA3", N(0)),
        ]
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the related fixture tables together in a single source snapshot"
    )]
    fn pet_source() -> crate::world_source::WorldSource {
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
        let charm = |entry, slot, availability, spell, low, high, last_patch| {
            [
                ("entry", N(entry)),
                ("slot", N(slot)),
                ("availability", N(availability)),
                ("spell_id", N(spell)),
                ("cooldown_min", N(low)),
                ("cooldown_max", N(high)),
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
                columns: &SPELL_COLUMNS,
                key: &["entry", "build"],
                rows: &[
                    &spell(3110, 6, 0, 0),
                    &spell(4000, 36, 0, 3110),
                    &spell(17253, 2, 0, 0),
                    &spell(17254, 36, 0, 17253),
                    &spell(17260, 57, 0, 17253),
                    &spell(19028, 3, 0, 0),
                    &spell(19578, 6, 4, 0),
                    &spell(19590, 6, 42, 19591),
                    &spell(23145, 6, 0, 0),
                    &spell(23785, 6, 4, 0),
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
                name: "pet_name_generation",
                columns: &[
                    ("id", INTEGER),
                    ("entry", INTEGER),
                    ("half", INTEGER),
                    ("word", "TEXT"),
                ],
                key: &["id"],
                rows: &[&[
                    ("id", N(1)),
                    ("entry", N(416)),
                    ("half", N(0)),
                    ("word", rusqlite::types::Value::Text("Aba".into())),
                ]],
            },
            FixtureTable {
                name: "creature_charm_spells",
                columns: &[
                    ("entry", INTEGER),
                    ("slot", INTEGER),
                    ("availability", INTEGER),
                    ("spell_id", INTEGER),
                    ("cooldown_min", INTEGER),
                    ("cooldown_max", INTEGER),
                    ("patch_min", INTEGER),
                    ("patch_max", INTEGER),
                ],
                key: &["entry", "slot", "spell_id"],
                rows: &[
                    &charm(1201, 0, 78, 23145, 9, 6, 10),
                    &charm(1201, 0, 22, 17253, 0, 0, 10),
                    &charm(1201, 1, 100, 3110, 10, 15, 10),
                    &charm(1201, 2, 100, 3110, 0, 0, 9),
                    &charm(1201, 4, 100, 3110, 0, 0, 10),
                    &charm(1202, 0, 0, 3110, 0, 0, 10),
                ],
            },
            FixtureTable {
                name: "creature_classlevelstats",
                columns: &[
                    ("class", INTEGER),
                    ("level", INTEGER),
                    ("health", INTEGER),
                    ("mana", INTEGER),
                    ("armor", INTEGER),
                    ("melee_damage", "REAL"),
                    ("strength", INTEGER),
                    ("agility", INTEGER),
                    ("stamina", INTEGER),
                    ("intellect", INTEGER),
                    ("spirit", INTEGER),
                ],
                key: &["class", "level"],
                rows: &[],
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
                    &owner_aura(19028, 0, 25228),
                    &owner_aura(19578, 0, 19579),
                    &owner_aura(19590, 0, 19591),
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
        // A row with no Aura, or whose spell has no dummy Aura or effect, is dropped; entry 0
        // serves every pet.
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_owner_aura"),
            [
                "id=81724637708288,spell_id=19028,pet_entry=0,aura_spell=25228",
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
        // A slot's candidates are numbered by spell; slot 4, a zero chance and an old patch go.
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_creature_charm_spell"),
            [
                "id=307456,creature_entry=1201,slot=0,availability=22,spell_id=17253,\
                 cooldown_min_secs=0,cooldown_max_secs=0,only_self_cast=false",
                "id=307457,creature_entry=1201,slot=0,availability=78,spell_id=23145,\
                 cooldown_min_secs=6,cooldown_max_secs=9,only_self_cast=true",
                "id=307472,creature_entry=1201,slot=1,availability=100,spell_id=3110,\
                 cooldown_min_secs=10,cooldown_max_secs=15,only_self_cast=true",
            ]
        );
        assert_eq!(plan.stamps, [("pets", 13)]);
        assert_eq!(
            crate::load::loaded_text(&plan.loads, "game_pet_name_part"),
            ["id=1,creature_entry=416,second=false,word='Aba'"]
        );
        let manifest: serde_json::Value =
            serde_json::from_str(plan.world_source_manifest.as_ref().unwrap()).unwrap();
        assert_eq!(manifest["findings"][0]["code"], "pets.missing-spell");
        assert_eq!(manifest["findings"][0]["occurrences"], 1);
    }

    #[test]
    fn charm_import_preserves_a_fractional_percent() {
        let source = pet_source();
        let db = source.fixture_connection();
        db.pragma_update(None, "query_only", false).unwrap();
        db.execute_batch(
            "UPDATE creature_charm_spells SET availability=33.3333 WHERE spell_id=17253;",
        )
        .unwrap();
        let rows = crate::load::texts(&charm_spell_rows(&source).unwrap());
        assert!(rows[0].contains("availability=33.3333,"));
    }

    #[test]
    fn missing_pet_entries_use_the_owner_level_and_only_summons_take_multipliers() {
        let source = pet_source();
        let connection = source.fixture_connection();
        connection.pragma_update(None, "query_only", false).unwrap();
        connection
            .execute_batch(
                "ALTER TABLE creature_template ADD COLUMN unit_class INTEGER DEFAULT 1;
                 ALTER TABLE creature_template ADD COLUMN health_multiplier REAL DEFAULT 1.5;
                 ALTER TABLE creature_template ADD COLUMN mana_multiplier REAL DEFAULT 0.5;
                 ALTER TABLE creature_template ADD COLUMN armor_multiplier REAL DEFAULT 0.75;
                 ALTER TABLE creature_template ADD COLUMN damage_multiplier REAL DEFAULT 2;
                 ALTER TABLE creature_template ADD COLUMN damage_variance REAL DEFAULT 0.25;
                 UPDATE spell_template SET effect2=56, effectMiscValue2=1201,
                    effect3=56, effectMiscValue3=416 WHERE entry=3110;
                 INSERT INTO creature_classlevelstats VALUES (1,20,101,50,80,10,23,24,25,26,27);",
            )
            .unwrap();
        let rows = crate::load::texts(&level_stat_rows(&source).unwrap());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], "id=276,entry=1,level=20,health=101,mana=0,armor=80,intellect=26,spirit=27,strength=23,agility=24,stamina=25,damage_min=0,damage_max=0");
        assert!(rows[1].contains("entry=416,level=20,health=400,mana=643"));
        assert_eq!(rows[3], "id=307476,entry=1201,level=20,health=151,mana=25,armor=60,intellect=26,spirit=27,strength=23,agility=24,stamina=25,damage_min=15,damage_max=25");
    }

    /// One load of every table the `pets` family builds, each with rows.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        plan(&pet_source()).unwrap().loads
    }
}
