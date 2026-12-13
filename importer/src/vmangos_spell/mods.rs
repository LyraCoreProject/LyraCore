use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};

use crate::dump::TableRows;
use crate::world_source::{Cell, Row, TableBuilder};

const SPELL: &[(&str, &str)] = &[
    ("procChance", "procChance"),
    ("procFlags", "procFlags"),
    ("procCharges", "procCharges"),
    ("DurationIndex", "durationIndex"),
    ("Category", "category"),
    ("CastingTimeIndex", "castingTimeIndex"),
    ("StackAmount", "stackAmount"),
    ("SpellIconID", "spellIconId"),
    ("activeIconID", "activeIconId"),
    ("manaCost", "manaCost"),
    ("Attributes", "attributes"),
    ("AttributesEx", "attributesEx"),
    ("AttributesEx2", "attributesEx2"),
    ("AttributesEx3", "attributesEx3"),
    ("AttributesEx4", "attributesEx4"),
    ("Custom", "customFlags"),
    ("InterruptFlags", "interruptFlags"),
    ("AuraInterruptFlags", "auraInterruptFlags"),
    ("ChannelInterruptFlags", "channelInterruptFlags"),
    ("Dispel", "dispel"),
    ("Stances", "stances"),
    ("StancesNot", "stancesNot"),
    ("SpellVisual", "spellVisual1"),
    ("ManaCostPercentage", "manaCostPercentage"),
    ("StartRecoveryCategory", "startRecoveryCategory"),
    ("StartRecoveryTime", "startRecoveryTime"),
    ("MaxAffectedTargets", "maxAffectedTargets"),
    ("MaxTargetLevel", "maxTargetLevel"),
    ("DmgClass", "dmgClass"),
    ("rangeIndex", "rangeIndex"),
    ("RecoveryTime", "recoveryTime"),
    ("CategoryRecoveryTime", "categoryRecoveryTime"),
    ("SpellFamilyName", "spellFamilyName"),
    ("SpellFamilyFlags", "spellFamilyFlags"),
    ("Mechanic", "mechanic"),
    ("EquippedItemClass", "equippedItemClass"),
];

const EFFECT: &[(&str, &str)] = &[
    ("Effect", "effect"),
    ("EffectDieSides", "effectDieSides"),
    ("EffectBaseDice", "effectBaseDice"),
    ("EffectBasePoints", "effectBasePoints"),
    ("EffectAmplitude", "effectAmplitude"),
    ("EffectChainTarget", "effectChainTarget"),
    ("EffectMechanic", "effectMechanic"),
    ("EffectImplicitTargetA", "effectImplicitTargetA"),
    ("EffectImplicitTargetB", "effectImplicitTargetB"),
    ("EffectRadiusIndex", "effectRadiusIndex"),
    ("EffectApplyAuraName", "effectApplyAuraName"),
    ("EffectItemType", "effectItemType"),
    ("EffectMiscValue", "effectMiscValue"),
    ("EffectTriggerSpell", "effectTriggerSpell"),
    ("EffectDicePerLevel", "effectDicePerLevel"),
    ("EffectRealPointsPerLevel", "effectRealPointsPerLevel"),
    ("EffectPointsPerComboPoint", "effectPointsPerComboPoint"),
    ("EffectMultipleValue", "effectMultipleValue"),
];

// SpellModMgr::LoadSpellMods uses signed reads for the unsigned-field guard.
// Zero clears ordinary fields, but leaves Custom and SpellFamilyFlags alone.
fn explicit(row: &Row, column: &str) -> Result<bool> {
    Ok(match column {
        "Custom" => row.number::<u32>(column)? != 0,
        "SpellFamilyFlags" => row.number::<u64>(column)? != 0,
        "EffectItemType" => row.number::<i64>(column)? >= 0,
        "EquippedItemClass" | "EffectDieSides" | "EffectBasePoints" | "EffectMiscValue" => {
            row.number::<i32>(column)? != -1
        }
        "EffectDicePerLevel"
        | "EffectRealPointsPerLevel"
        | "EffectPointsPerComboPoint"
        | "EffectMultipleValue" => row.number::<f32>(column)? != -1.0,
        _ => (0..=i64::from(i32::MAX)).contains(&row.number::<i64>(column)?),
    })
}

type Fields = HashMap<String, String>;

#[derive(Default)]
pub(crate) struct SpellMods {
    fields: HashMap<u32, Fields>,
    spell_ids: BTreeSet<u32>,
}

impl SpellMods {
    pub(crate) fn load(source: &impl TableRows) -> Result<Self> {
        let mut mods = Self::default();
        for row in source.rows("spell_mod")?.iter() {
            let id = row.number("Id")?;
            mods.spell_ids.insert(id);
            let fields = mods.fields.entry(id).or_default();
            for &(column, name) in SPELL {
                if explicit(row, column)? {
                    fields.insert(name.into(), row.numeric_text(column)?.into());
                }
            }
        }
        for row in source.rows("spell_effect_mod")?.iter() {
            let index: i64 = row.number("EffectIndex")?;
            if !(0..3).contains(&index) {
                continue;
            }
            let fields = mods.fields.entry(row.number("Id")?).or_default();
            for &(column, name) in EFFECT {
                if explicit(row, column)? {
                    fields.insert(
                        format!("{name}{}", index + 1),
                        row.numeric_text(column)?.into(),
                    );
                }
            }
        }
        for &(id, speed) in lyracore_importer::spell_overrides::SPELL_SPEEDS {
            mods.fields
                .entry(id)
                .or_default()
                .insert("speed".into(), speed.to_string());
        }
        Ok(mods)
    }

    // SpellModMgr creates entries only for spell_mod, before reading spell_effect_mod.
    // OverwriteSpellEntry is bounded by the spell_template map, not the largest mod.
    pub(crate) fn custom_templates(&self, templates: &[Row], columns: &[&str]) -> Result<Vec<Row>> {
        let mut missing = self.spell_ids.clone();
        let mut highest = 0;
        for row in templates {
            let id = row.number::<u32>("entry")?;
            highest = highest.max(id);
            missing.remove(&id);
        }
        let mut table = TableBuilder::new("spell_template", columns.iter().map(|s| s.to_string()));
        for id in missing.range(..=highest) {
            // SpellEntry defaults all other numeric fields to zero.
            table.push(
                columns
                    .iter()
                    .map(|&column| match column {
                        "entry" => Cell::Number(id.to_string().into()),
                        "name" => Cell::Text("CustomSpell".into()),
                        "script_name" => Cell::Text("".into()),
                        "rangeIndex" => Cell::Number("1".into()),
                        "equippedItemClass" => Cell::Number("-1".into()),
                        _ => Cell::Number("0".into()),
                    })
                    .collect(),
            )?;
        }
        Ok(table.finish())
    }

    pub(crate) fn apply<'a>(&'a self, template: &'a Row) -> Result<SpellRow<'a>> {
        Ok(SpellRow {
            template,
            fields: self.fields.get(&template.number::<u32>("entry")?),
        })
    }
}

// Resolve overrides before deriving guardian shapes, single-target keys and proc slots.
pub(crate) struct SpellRow<'a> {
    pub(super) template: &'a Row,
    pub(super) fields: Option<&'a Fields>,
}

impl SpellRow<'_> {
    pub(crate) fn number<T: std::str::FromStr>(&self, column: &str) -> Result<T> {
        match self.fields.and_then(|fields| fields.get(column)) {
            Some(value) => value
                .parse()
                .ok()
                .with_context(|| format!("spell_template.{column}: invalid override {value}")),
            None => self.template.number(column),
        }
    }

    pub(crate) fn named_values(&self) -> Result<std::collections::BTreeMap<String, String>> {
        let mut values = self.template.named_values()?;
        if let Some(fields) = self.fields {
            values.extend(fields.clone());
        }
        Ok(values)
    }
}

#[cfg(test)]
pub(crate) fn create_mod_tables(connection: &rusqlite::Connection) {
    for (table, keys, fields) in [
        ("spell_mod", "Id INTEGER PRIMARY KEY", SPELL),
        (
            "spell_effect_mod",
            "Id INTEGER, EffectIndex INTEGER",
            EFFECT,
        ),
    ] {
        let columns = fields
            .iter()
            .map(|&(column, _)| {
                let default = if matches!(column, "Custom" | "SpellFamilyFlags") {
                    0
                } else {
                    -1
                };
                format!("{column} NUMERIC DEFAULT {default}")
            })
            .collect::<Vec<_>>()
            .join(",");
        connection
            .execute_batch(&format!("CREATE TABLE {table} ({keys}, {columns})"))
            .unwrap();
    }
}
