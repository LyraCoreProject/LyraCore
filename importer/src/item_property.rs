use crate::dbc;
use crate::dump::{field, parse_table};
use crate::load::{Row, TableLoad};
use crate::spell_dbc::{read_spells, Spell};
use anyhow::{bail, Context, Result};
use lyracore_shared::item_property as kind;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use wow_dbc::vanilla_tables::{
    item_random_properties::ItemRandomProperties, spell_item_enchantment::SpellItemEnchantment,
};
use wow_dbc::DbcTable;
use wow_mpq::PatchChain;

#[derive(Debug, PartialEq)]
struct Effect {
    index: u8,
    kind: u8,
    amount: i32,
    spell_id: u32,
    school_mask: u32,
}

fn resistance_kind(school: u32) -> Option<u8> {
    match school {
        0 => Some(kind::ARMOR),
        1..=6 => Some(kind::HOLY_RESISTANCE + school as u8 - 1),
        _ => None,
    }
}

fn aura_kinds(aura: u32, misc: u32) -> Vec<(u8, u32)> {
    match (aura, misc) {
        (29, u32::MAX) => (kind::STRENGTH..=kind::SPIRIT)
            .map(|kind| (kind, 0))
            .collect(),
        (29, 0..=4) => vec![(kind::STRENGTH + misc as u8, 0)],
        (22, mask) if mask > 0 && mask & !0x7f == 0 => (0..7)
            .filter(|school| mask & (1 << school) != 0)
            .map(|school| (resistance_kind(school).unwrap(), 1 << school))
            .collect(),
        (34, _) => vec![(kind::HEALTH, 0)],
        (35, 0) => vec![(kind::MANA, 0)],
        (13, mask) if mask > 0 && mask & !0x7f == 0 => {
            let mut kinds = Vec::new();
            if mask & 1 != 0 {
                kinds.push((kind::WEAPON_DAMAGE, 1));
            }
            if mask & 0x7e != 0 {
                kinds.push((kind::SPELL_POWER, mask & 0x7e));
            }
            kinds
        }
        (135, _) => vec![(kind::HEALING_POWER, 0)],
        (84, _) => vec![(kind::HEALTH_PER_FIVE, 0)],
        (85, 0) => vec![(kind::MANA_PER_FIVE, 0)],
        (52, _) => vec![(kind::CRIT, 0)],
        (54, _) => vec![(kind::HIT, 0)],
        (30, 95) => vec![(kind::DEFENSE, 0)],
        (49, _) => vec![(kind::DODGE, 0)],
        (47, _) => vec![(kind::PARRY, 0)],
        (51, _) => vec![(kind::BLOCK, 0)],
        _ => vec![(kind::UNKNOWN, 0)],
    }
}

fn spell_effects(slot: u8, spell: &Spell) -> Result<Vec<Effect>> {
    let mut mapped = Vec::new();
    for subeffect in 0..3 {
        if spell.effect[subeffect] == 0 {
            continue;
        }
        let aura = spell.effect_aura[subeffect];
        let flat = spell.effect[subeffect] == 6
            && spell.effect_real_points_per_level[subeffect] == 0.0
            && spell.effect_dice_per_level[subeffect] == 0.0
            && spell.effect_points_per_combo[subeffect] == 0.0
            && spell.effect_die_sides[subeffect] <= 1
            && spell.equipment[0] == u32::MAX;
        let kinds = if flat {
            aura_kinds(aura, spell.effect_misc_value[subeffect])
        } else {
            vec![(kind::UNKNOWN, 0)]
        };
        let amount = spell.effect_base_points[subeffect]
            .checked_add(i32::try_from(spell.effect_base_dice[subeffect])?)
            .context("enchantment spell amount overflows")?;
        for (expanded, (kind, school_mask)) in kinds.into_iter().enumerate() {
            let amount = match kind {
                kind::CRIT | kind::HIT | kind::DODGE | kind::PARRY | kind::BLOCK => amount
                    .checked_mul(100)
                    .context("enchantment basis points overflow")?,
                _ => amount,
            };
            mapped.push(Effect {
                index: slot * 64 + subeffect as u8 * 8 + expanded as u8,
                kind,
                amount,
                spell_id: spell.id,
                school_mask,
            });
        }
    }
    if mapped.is_empty() {
        mapped.push(Effect {
            index: slot * 64,
            kind: kind::UNKNOWN,
            amount: 0,
            spell_id: spell.id,
            school_mask: 0,
        });
    }
    Ok(mapped)
}

/// The `dbc` family's Random Property and enchantment catalogue, and its Random Property ids.
pub(crate) fn catalogue(chain: &mut PatchChain) -> Result<([TableLoad; 2], BTreeSet<u32>)> {
    let properties: ItemRandomProperties = dbc::read_table(chain)?;
    let enchantments: SpellItemEnchantment = dbc::read_table(chain)?;
    let spells = read_spells(&chain.read_file("DBFilesClient\\Spell.dbc")?)?;
    catalogue_rows(&properties, &enchantments, &spells)
}

fn catalogue_rows(
    properties: &ItemRandomProperties,
    enchantments: &SpellItemEnchantment,
    spells: &[Spell],
) -> Result<([TableLoad; 2], BTreeSet<u32>)> {
    for (name, count) in [
        ("ItemRandomProperties.dbc", properties.rows().len()),
        ("SpellItemEnchantment.dbc", enchantments.rows().len()),
        ("Spell.dbc", spells.len()),
    ] {
        if count == 0 {
            bail!("{name} contains no rows; item catalogues were not changed");
        }
    }
    let spells: HashMap<_, _> = spells.iter().map(|row| (row.id, row)).collect();
    let enchant_ids: BTreeSet<_> = enchantments.rows().iter().map(|row| row.id.id).collect();
    for (id, ..) in kind::COMPATIBILITY_ENCHANTMENTS {
        if enchant_ids.contains(&id) {
            bail!("client enchantment {id} collides with an authored compatibility entry");
        }
    }
    let mut property_rows = BTreeMap::new();
    for property in properties.rows() {
        let id = property.id.id;
        if id == 0 {
            bail!("Random Property ID zero is reserved for plain items");
        }
        if property.spell_item_enchantment[3..]
            .iter()
            .any(|id| *id != 0)
        {
            bail!("Random Property {id} has more than three enchantments");
        }
        for enchant in property
            .spell_item_enchantment
            .into_iter()
            .filter(|id| *id != 0)
        {
            if !enchant_ids.contains(&enchant) {
                bail!("Random Property {id} references missing enchantment {enchant}");
            }
        }
        let [first, second, third, _, _] = property.spell_item_enchantment;
        let row = Row::new()
            .with("property_id", id)
            .with("enchant_id_1", first)
            .with("enchant_id_2", second)
            .with("enchant_id_3", third)
            .with(
                "suffix",
                if property.suffix.en_gb.is_empty() {
                    property.name.as_str()
                } else {
                    property.suffix.en_gb.as_str()
                },
            );
        if property_rows.insert(id, row).is_some() {
            bail!("duplicate Random Property {id}");
        }
    }
    let mut enchant_rows = BTreeMap::new();
    for enchant in enchantments.rows() {
        let enchant_id = enchant.id.id;
        let mut effects = Vec::new();
        for slot in 0..3 {
            let source_kind = enchant.enchantment_type[slot];
            if source_kind == 0 {
                continue;
            }
            let argument = enchant.effect_arg[slot];
            if source_kind == 3 {
                if let Some(spell) = spells.get(&(argument as u32)) {
                    effects.extend(spell_effects(slot as u8, spell)?);
                    continue;
                }
            }
            let kind = match source_kind {
                1 => kind::COMBAT_SPELL,
                2 => kind::WEAPON_DAMAGE,
                4 => resistance_kind(argument as u32).unwrap_or(kind::UNKNOWN),
                5 => match argument {
                    0 => kind::MANA,
                    1 => kind::HEALTH,
                    3 => kind::AGILITY,
                    4 => kind::STRENGTH,
                    5 => kind::INTELLECT,
                    6 => kind::SPIRIT,
                    7 => kind::STAMINA,
                    _ => kind::UNKNOWN,
                },
                _ => kind::UNKNOWN,
            };
            effects.push(Effect {
                index: slot as u8 * 64,
                kind,
                amount: enchant.effect_points_min[slot],
                spell_id: if matches!(source_kind, 1 | 3) {
                    argument as u32
                } else {
                    0
                },
                school_mask: 0,
            });
        }
        if effects.is_empty() {
            effects.push(Effect {
                index: 0,
                kind: kind::UNKNOWN,
                amount: 0,
                spell_id: 0,
                school_mask: 0,
            });
        }
        // Three DBC slots occupy indices 0..192. Keep the enchantment's binding
        // effect separate from the stat and proc effects they contribute.
        if enchant.flags & 1 != 0 {
            effects.push(Effect {
                index: 192,
                kind: kind::SOULBIND,
                amount: 0,
                spell_id: 0,
                school_mask: 0,
            });
        }
        for effect in effects {
            insert_effect(&mut enchant_rows, enchant_id, effect)?;
        }
    }
    for (id, _, kind, amount) in kind::COMPATIBILITY_ENCHANTMENTS {
        insert_effect(
            &mut enchant_rows,
            id,
            Effect {
                index: 0,
                kind,
                amount,
                spell_id: 0,
                school_mask: 0,
            },
        )?;
    }
    eprintln!("Random Properties: {} properties, {} normalized enchantment effects, including two authored compatibility entries", property_rows.len(), enchant_rows.len());
    let ids = property_rows.keys().copied().collect();
    let loads = [
        dbc::catalogue(
            "game_item_random_property",
            property_rows.into_values().collect(),
        ),
        dbc::catalogue(
            "game_item_enchantment",
            enchant_rows.into_values().collect(),
        ),
    ];
    Ok((loads, ids))
}

fn insert_effect(rows: &mut BTreeMap<u64, Row>, enchant_id: u32, effect: Effect) -> Result<()> {
    let id = (u64::from(enchant_id) << 8) | u64::from(effect.index);
    let row = Row::new()
        .with("id", id)
        .with("enchant_id", enchant_id)
        .with("effect_index", effect.index)
        .with("kind", effect.kind)
        .with("amount", effect.amount)
        .with("spell_id", effect.spell_id)
        .with("school_mask", effect.school_mask);
    if rows.insert(id, row).is_some() {
        bail!("duplicate enchantment effect {id}");
    }
    Ok(())
}

fn decimal_weight_at_precision(value: &str, precision: u32) -> Result<u32> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > precision as usize
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        bail!("invalid property weight {value}");
    }
    let whole: u32 = whole.parse()?;
    let fraction: u32 = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>()? * 10_u32.pow(precision - fraction.len() as u32)
    };
    let weight = whole
        .checked_mul(10_u32.pow(precision))
        .and_then(|n| n.checked_add(fraction))
        .context("property weight overflows")?;
    if weight == 0 {
        bail!("property weight must be positive");
    }
    Ok(weight)
}

pub(crate) fn template_pool(row: &crate::world_source::Row) -> Result<u32> {
    let entry = field(row, crate::dump::it::ENTRY)?;
    crate::dump::it::read(row, crate::dump::it::RANDOM_PROPERTY)?
        .parse::<u32>()
        .with_context(|| format!("item {entry} has an invalid Property Pool ID"))
}

fn property_weights(
    raw: &[crate::world_source::Row],
    properties: &BTreeSet<u32>,
) -> Result<(BTreeMap<u64, Row>, BTreeSet<u32>)> {
    let mut rows = BTreeMap::new();
    let mut pools = BTreeSet::new();
    for row in raw.iter() {
        let pool: u32 = field(row, "entry")?
            .parse()
            .context("invalid Property Pool ID")?;
        let property: u32 = field(row, "ench")?
            .parse()
            .context("invalid Random Property ID")?;
        if pool == 0 || !properties.contains(&property) {
            bail!("pool {pool} references missing Random Property {property}");
        }
        let weight = decimal_weight_at_precision(row.numeric_text("chance")?, 4)?;
        let id = (u64::from(pool) << 32) | u64::from(property);
        let member = Row::new()
            .with("id", id)
            .with("pool_id", pool)
            .with("property_id", property)
            .with("weight", weight);
        if rows.insert(id, member).is_some() {
            bail!("duplicate property {property} in pool {pool}");
        }
        pools.insert(pool);
    }
    Ok((rows, pools))
}

/// The items family's Property Pool weights, checked against the client's Random Properties.
pub(crate) fn pool_weights(
    dump: &(impl crate::dump::TableRows + ?Sized),
    dbc_dir: Option<&str>,
) -> Result<Option<TableLoad>> {
    let raw = parse_table(dump, "item_enchantment_template")?;
    let property_column = "random_property";
    let required: BTreeSet<u32> = dump
        .columns("item_template", &["entry", property_column])?
        .iter()
        .map(template_pool)
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|id| *id != 0)
        .collect();
    if raw.is_empty() && required.is_empty() {
        return Ok(None);
    }
    let dir = dbc_dir.context(
        "Random Properties require --dbc to check pool and enchantment references before apply",
    )?;
    let mut chain = dbc::open_chain(std::path::Path::new(dir))?;
    let (_, properties) = catalogue(&mut chain)?;
    let (rows, pools) = property_weights(&raw, &properties)?;
    if let Some(pool) = required.difference(&pools).next() {
        bail!("item template references missing Property Pool {pool}");
    }
    eprintln!(
        "Random Properties: {} members in {} pools",
        rows.len(),
        pools.len()
    );
    Ok(Some(TableLoad::new(
        lyracore_package_delta::ITEM_FAMILY,
        "game_item_property_weight",
        rows.into_values().collect(),
    )))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::load::Value;

    #[test]
    fn vmangos_pool_weights_preserve_four_decimal_places_after_patch_selection() {
        use crate::dump::TableRows;
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::{Integer as N, Real as F};
        let source = sqlite_fixture(&[FixtureTable {
            name: "item_enchantment_template",
            columns: &[
                ("chance", "REAL"),
                ("entry", "INTEGER"),
                ("ench", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["entry", "ench", "patch_min", "patch_max"],
            rows: &[
                &[
                    ("entry", N(1)),
                    ("ench", N(2)),
                    ("chance", F(0.1234)),
                    ("patch_min", N(10)),
                    ("patch_max", N(10)),
                ],
                &[
                    ("entry", N(1)),
                    ("ench", N(3)),
                    ("chance", F(99.8766)),
                    ("patch_min", N(10)),
                    ("patch_max", N(10)),
                ],
                &[
                    ("entry", N(1)),
                    ("ench", N(4)),
                    ("chance", F(100.0)),
                    ("patch_min", N(0)),
                    ("patch_max", N(9)),
                ],
            ],
        }])
        .unwrap();
        let (rows, pools) = property_weights(
            &source.rows("item_enchantment_template").unwrap(),
            &BTreeSet::from([2, 3]),
        )
        .unwrap();
        assert_eq!(pools, BTreeSet::from([1]));
        let weights: Vec<_> = rows
            .into_values()
            .map(|row| (row.get("id").cloned(), row.get("weight").cloned()))
            .collect();
        assert_eq!(
            weights,
            [
                (Some(Value::Int(4_294_967_298)), Some(Value::Int(1234))),
                (Some(Value::Int(4_294_967_299)), Some(Value::Int(998_766))),
            ]
        );
    }

    #[test]
    fn spell_columns_keep_equipment_masks_out_of_all_three_effect_slots() {
        let mut bytes = b"WDBC".to_vec();
        for value in [1u32, 173, 692, 1] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.resize(713, 0);
        for (column, value) in [
            (0, 509_0003),
            (58, u32::MAX),
            (60, 1_048_608),
            (61, 6),
            (62, 6),
            (63, 6),
            (64, 1),
            (65, 1),
            (66, 1),
            (67, 1),
            (68, 1),
            (69, 1),
            (76, 6),
            (77, 14),
            (78, 0),
            (91, 29),
            (92, 34),
            (93, 54),
            (106, 2),
        ] {
            let at = 20 + column * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let spells = read_spells(&bytes).unwrap();
        let effects = spell_effects(0, &spells[0]).unwrap();
        assert_eq!(
            effects,
            vec![
                Effect {
                    index: 0,
                    kind: kind::STAMINA,
                    amount: 7,
                    spell_id: 509_0003,
                    school_mask: 0
                },
                Effect {
                    index: 8,
                    kind: kind::HEALTH,
                    amount: 15,
                    spell_id: 509_0003,
                    school_mask: 0
                },
                Effect {
                    index: 16,
                    kind: kind::HIT,
                    amount: 100,
                    spell_id: 509_0003,
                    school_mask: 0
                },
            ]
        );
        bytes[12..16].copy_from_slice(&688u32.to_le_bytes());
        assert_eq!(
            read_spells(&bytes).unwrap_err().to_string(),
            "Spell.dbc requires the build 5875 layout: 173 fields, 692 bytes per row"
        );
    }

    fn synthetic_table<T: DbcTable>(fields: u32) -> T {
        let mut bytes = b"WDBC".to_vec();
        for value in [1, fields, fields * 4, 1] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.resize(20 + fields as usize * 4 + 1, 0);
        T::read(&mut std::io::Cursor::new(bytes)).unwrap()
    }

    fn catalogues() -> (ItemRandomProperties, SpellItemEnchantment, Vec<Spell>) {
        let mut properties: ItemRandomProperties = synthetic_table(16);
        properties.rows[0].id.id = 509_0001;
        properties.rows[0].spell_item_enchantment = [509_0002, 0, 0, 0, 0];
        properties.rows[0].suffix.en_gb = "of the Fixture".to_owned();
        let mut enchantments: SpellItemEnchantment = synthetic_table(24);
        enchantments.rows[0].id.id = 509_0002;
        enchantments.rows[0].enchantment_type = [5, 5, 77];
        enchantments.rows[0].effect_arg = [7, 4, 0];
        enchantments.rows[0].effect_points_min = [7, 9, 11];
        (properties, enchantments, vec![Spell::default()])
    }

    #[test]
    fn catalogue_keeps_all_effect_slots_unknowns_and_compatibility_amounts() {
        let (properties, enchantments, spells) = catalogues();
        let ([properties, enchantments], ids) =
            catalogue_rows(&properties, &enchantments, &spells).unwrap();
        assert_eq!(ids, BTreeSet::from([509_0001]));
        assert_eq!(
            (properties.family, properties.table, enchantments.table),
            ("dbc", "game_item_random_property", "game_item_enchantment")
        );
        assert_eq!(
            properties.text(),
            ["property_id=5090001,enchant_id_1=5090002,enchant_id_2=0,enchant_id_3=0,suffix='of the Fixture'"]
        );
        let effects = enchantments.text();
        for row in [
            "id=1303040512,enchant_id=5090002,effect_index=0,kind=3,amount=7,spell_id=0,school_mask=0",
            "id=1303040576,enchant_id=5090002,effect_index=64,kind=1,amount=9,spell_id=0,school_mask=0",
            "id=1303040640,enchant_id=5090002,effect_index=128,kind=0,amount=11,spell_id=0,school_mask=0",
            "id=1982720,enchant_id=7745,effect_index=0,kind=1,amount=3,spell_id=0,school_mask=0",
            "id=1983488,enchant_id=7748,effect_index=0,kind=3,amount=3,spell_id=0,school_mask=0",
        ] {
            assert!(effects.iter().any(|effect| effect == row), "missing {row}: {effects:?}");
        }
        assert_eq!(effects.len(), 5, "three effects, two compatibility effects");
    }

    #[test]
    fn a_combat_spell_keeps_its_kind_and_an_absent_equip_spell_stays_unknown() {
        let (properties, mut enchantments, spells) = catalogues();
        enchantments.rows[0].enchantment_type = [1, 3, 0];
        enchantments.rows[0].effect_arg = [509_0098, 509_0099, 0];
        let ([_, enchantments], _) = catalogue_rows(&properties, &enchantments, &spells).unwrap();
        let effects = enchantments.text();
        for row in [
            "id=1303040512,enchant_id=5090002,effect_index=0,kind=26,amount=7,spell_id=5090098,school_mask=0",
            "id=1303040576,enchant_id=5090002,effect_index=64,kind=0,amount=9,spell_id=5090099,school_mask=0",
        ] {
            assert!(effects.iter().any(|effect| effect == row), "missing {row}: {effects:?}");
        }
    }

    #[test]
    fn empty_or_inconsistent_catalogues_produce_no_import_statements() {
        for (missing, name) in [
            (0, "ItemRandomProperties.dbc"),
            (1, "SpellItemEnchantment.dbc"),
            (2, "Spell.dbc"),
        ] {
            let (mut properties, mut enchantments, mut spells) = catalogues();
            match missing {
                0 => properties.rows.clear(),
                1 => enchantments.rows.clear(),
                _ => spells.clear(),
            }
            assert_eq!(
                catalogue_rows(&properties, &enchantments, &spells)
                    .unwrap_err()
                    .to_string(),
                format!("{name} contains no rows; item catalogues were not changed")
            );
        }
        let (mut properties, mut enchantments, spells) = catalogues();
        properties.rows[0].spell_item_enchantment[1] = 509_0099;
        assert_eq!(
            catalogue_rows(&properties, &enchantments, &spells)
                .unwrap_err()
                .to_string(),
            "Random Property 5090001 references missing enchantment 5090099"
        );
        properties.rows[0].spell_item_enchantment[1] = 0;
        enchantments.rows[0].id.id = 7745;
        assert!(catalogue_rows(&properties, &enchantments, &spells)
            .unwrap_err()
            .to_string()
            .contains("collides"));
    }

    #[test]
    fn equip_spell_expands_stats_and_retains_unmapped_effects() {
        let mut spell = Spell::default();
        let spell = &mut spell;
        spell.id = 509_0003;
        spell.equipment[0] = u32::MAX;
        spell.effect = [6, 6, 2];
        spell.effect_aura[0] = 29;
        spell.effect_base_dice = [1; 3];
        spell.effect_misc_value[0] = u32::MAX;
        spell.effect_base_points = [6, 8, 10];
        let mapped = spell_effects(1, spell).unwrap();
        assert_eq!(mapped.len(), 7);
        assert_eq!(
            mapped.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 0, 0]
        );
        assert_eq!(
            mapped.iter().map(|e| e.amount).collect::<Vec<_>>(),
            [7, 7, 7, 7, 7, 9, 11]
        );
        assert_eq!(
            mapped.iter().map(|e| e.index).collect::<Vec<_>>(),
            [64, 65, 66, 67, 68, 72, 80]
        );
        assert!(mapped.iter().all(|e| e.spell_id == 509_0003));
    }

    #[test]
    fn decimal_weights_keep_four_decimal_places() {
        assert_eq!(decimal_weight_at_precision("0.01", 4).unwrap(), 100);
        assert_eq!(decimal_weight_at_precision("99.52", 4).unwrap(), 995200);
        assert_eq!(decimal_weight_at_precision("131.01", 4).unwrap(), 1310100);
        assert_eq!(decimal_weight_at_precision("1.2", 4).unwrap(), 12000);
        assert_eq!(
            decimal_weight_at_precision("0", 4).unwrap_err().to_string(),
            "property weight must be positive"
        );
        for value in ["-1", "NaN", "1.00001", "1e2"] {
            assert_eq!(
                decimal_weight_at_precision(value, 4)
                    .unwrap_err()
                    .to_string(),
                format!("invalid property weight {value}")
            );
        }
    }
    #[test]
    fn primary_stats_and_multischool_resistance_keep_all_contributions() {
        assert_eq!(aura_kinds(29, 2), vec![(kind::STAMINA, 0)]);
        assert_eq!(
            aura_kinds(29, u32::MAX),
            vec![(1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]
        );
        assert_eq!(
            aura_kinds(22, 0x7e),
            vec![(8, 2), (9, 4), (10, 8), (11, 16), (12, 32), (13, 64)]
        );
        assert_eq!(aura_kinds(13, 16), vec![(kind::SPELL_POWER, 16)]);
        assert_eq!(aura_kinds(999, 0), vec![(kind::UNKNOWN, 0)]);
    }
    #[test]
    fn authored_enchants_keep_existing_stored_meanings() {
        assert_eq!(
            kind::COMPATIBILITY_ENCHANTMENTS,
            [
                (7745, 823, kind::STRENGTH, 3),
                (7748, 724, kind::STAMINA, 3)
            ]
        );
    }

    /// The `dbc` family's catalogue and the `items` family's weights, built by their builders.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        use crate::dump::TableRows;
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::{Integer as N, Real as F};
        let (properties, enchantments, spells) = catalogues();
        let (catalogue, ids) = catalogue_rows(&properties, &enchantments, &spells).unwrap();
        let source = sqlite_fixture(&[FixtureTable {
            name: "item_enchantment_template",
            columns: &[
                ("chance", "REAL"),
                ("entry", "INTEGER"),
                ("ench", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["entry", "ench", "patch_min", "patch_max"],
            rows: &[&[
                ("entry", N(1)),
                ("ench", N(509_0001)),
                ("chance", F(12.5)),
                ("patch_min", N(0)),
                ("patch_max", N(10)),
            ]],
        }])
        .unwrap();
        let (weights, _) =
            property_weights(&source.rows("item_enchantment_template").unwrap(), &ids).unwrap();
        let mut loads = Vec::from(catalogue);
        loads.push(TableLoad::new(
            lyracore_package_delta::ITEM_FAMILY,
            "game_item_property_weight",
            weights.into_values().collect(),
        ));
        loads
    }
}
