use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::*;
use crate::world_source::Row;

type Findings = BTreeMap<&'static str, BTreeSet<String>>;

fn finding(findings: &mut Findings, code: &'static str, key: impl ToString) {
    findings.entry(code).or_default().insert(key.to_string());
}

/// One `creature_classlevelstats` row: the base stats of a unit class at one level.
struct ClassLevelStats {
    health: f32,
    melee_damage: f32,
    armor: f32,
    mana: f32,
    intellect: f32,
    spirit: f32,
}

impl ClassLevelStats {
    // vmangos `LoadCreatureClassLevelStats` takes a negative mana as positive and raises an
    // intellect or spirit below 1 to 1.
    fn read(base: &Row) -> Result<Self> {
        Ok(Self {
            health: base.number("health")?,
            melee_damage: base.number("melee_damage")?,
            armor: base.number("armor")?,
            mana: base.number::<f32>("mana")?.abs(),
            intellect: base.number::<f32>("intellect")?.max(1.0),
            spirit: base.number::<f32>("spirit")?.max(1.0),
        })
    }
}

/// A template's stats at one level, as `game_creature_level_stats` holds them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LevelStats {
    health: u32,
    damage_min: u32,
    damage_max: u32,
    armor: u32,
    mana: u32,
    intellect: u32,
    spirit: u32,
}

fn derived_stats(template: &Row, base: &Row) -> Result<LevelStats> {
    scaled_stats(template, &ClassLevelStats::read(base)?)
}

fn scaled_stats(template: &Row, base: &ClassLevelStats) -> Result<LevelStats> {
    let health_multiplier: f32 = template.number("health_multiplier")?;
    let damage_multiplier: f32 = template.number("damage_multiplier")?;
    let armor_multiplier: f32 = template.number("armor_multiplier")?;
    let mana_multiplier: f32 = template.number("mana_multiplier")?;
    let variance: f32 = template.number("damage_variance")?;
    anyhow::ensure!(
        [
            base.health,
            base.melee_damage,
            base.armor,
            base.mana,
            base.intellect,
            base.spirit,
            health_multiplier,
            damage_multiplier,
            armor_multiplier,
            mana_multiplier,
            variance
        ]
        .iter()
        .all(|n| n.is_finite() && *n >= 0.0)
            && variance <= 1.0,
        "creature_template {}: invalid stat multiplier",
        template.number::<u32>("entry")?
    );
    let average = base.melee_damage * damage_multiplier;
    let result = [
        base.health * health_multiplier,
        average * (1.0 - variance),
        average * (1.0 + variance),
        base.armor * armor_multiplier,
        base.mana * mana_multiplier,
        base.intellect,
        base.spirit,
    ];
    anyhow::ensure!(
        result.iter().all(|n| n.is_finite() && *n < u32::MAX as f32),
        "creature stats exceed u32"
    );
    Ok(LevelStats {
        health: result[0].round().max(1.0) as u32,
        damage_min: result[1].round() as u32,
        damage_max: result[2].round() as u32,
        armor: result[3] as u32,
        mana: result[4].round() as u32,
        intellect: result[5] as u32,
        spirit: result[6] as u32,
    })
}

fn extrapolated_stat(start: f32, end: f32, level: u32, last_level: u32, armor: bool) -> f32 {
    let (start, end) = if armor {
        (start.max(1.0), end.max(1.0))
    } else {
        (start, end)
    };
    start + (level - 1) as f32 / (last_level - 1) as f32 * (end - start)
}

fn flags(row: &Row, restored: u32) -> Result<(u32, u32)> {
    let static1: u32 = row.number("static_flags1")?;
    let static2: u32 = row.number("static_flags2")?;
    let mut unit = (static1 & restored & 0x60) << 3;
    for (source, target) in [
        (0x200, 0x0200_0000),
        (0x1000_0000, 0x8000),
        (0x0040_0000, 0x1000),
    ] {
        if static1 & source != 0 {
            unit |= target;
        }
    }
    if row.number::<u32>("rank")? > 0 {
        unit |= 0x40;
    }
    let mut kind = 0;
    for (source, target) in [
        (0x10, 1),
        (0x0020_0000, 2),
        (0x0001_0000, 4),
        (0x0080_0000, 8),
        (0x0100_0000, 16),
        (0x4000_0000, 32),
    ] {
        if static1 & source != 0 {
            kind |= target;
        }
    }
    if static2 & 8 != 0 {
        kind |= 64;
    }
    Ok((unit, kind))
}

struct ModelAttributes {
    gender: u8,
    alternate: u32,
    bounding_radius: f32,
    combat_reach: f32,
}

fn model_attributes(dump: &impl TableRows) -> Result<BTreeMap<u32, ModelAttributes>> {
    let models = dump.columns(
        "creature_display_info_addon",
        &[
            "display_id",
            "gender",
            "display_id_other_gender",
            "bounding_radius",
            "combat_reach",
        ],
    )?;
    models
        .iter()
        .map(|row| {
            let gender: u8 = row.number("gender")?;
            anyhow::ensure!(gender <= 2, "creature model has invalid gender {gender}");
            let radius: f32 = row.number("bounding_radius")?;
            anyhow::ensure!(
                radius.is_finite() && radius >= 0.0,
                "creature model has invalid radius {radius}"
            );
            let reach: f32 = row.number("combat_reach")?;
            anyhow::ensure!(
                reach.is_finite() && reach >= 0.0,
                "creature model has invalid combat reach {reach}"
            );
            Ok((
                row.number::<u32>("display_id")?,
                ModelAttributes {
                    gender,
                    alternate: row.number::<u32>("display_id_other_gender")?,
                    bounding_radius: radius,
                    combat_reach: reach,
                },
            ))
        })
        .collect()
}

// vmangos `Unit::UpdateModelData` falls back to the default reach for a model without a radius.
fn display_reaches(
    models: &BTreeMap<u32, ModelAttributes>,
    scales: &HashMap<u32, f32>,
) -> Vec<String> {
    models
        .iter()
        .filter(|(_, model)| model.bounding_radius > 0.0)
        .map(|(display, model)| {
            let scale = scales
                .get(display)
                .copied()
                .filter(|s| *s > 0.0)
                .unwrap_or(1.0);
            format!("({display},{},{scale})", model.combat_reach)
        })
        .collect()
}

// vmangos `ObjectMgr::LoadEquipmentTemplates` keeps items of these inventory types: weapons,
// shields, held off-hand items, ranged and thrown weapons and relics.
const HAND_INVENTORY_TYPES: [u32; 10] = [13, 14, 15, 17, 21, 22, 23, 25, 26, 28];

/// One `creature_equip_template` row: its probability and main hand, off hand and ranged items.
struct EquipmentChoice {
    probability: u32,
    items: [u32; 3],
}

/// `creature_equip_template` choices by equipment entry, in source order.
type EquipmentChoices = BTreeMap<u32, Vec<EquipmentChoice>>;

/// An item the World Source lacks or no hand holds becomes no item.
fn equipment_choices(dump: &impl TableRows) -> Result<EquipmentChoices> {
    let mut hand_items = HashSet::new();
    for row in dump
        .columns("item_template", &["entry", "inventory_type"])?
        .iter()
    {
        if HAND_INVENTORY_TYPES.contains(&row.number("inventory_type")?) {
            hand_items.insert(row.number::<u32>("entry")?);
        }
    }
    let held = |item: u32| if hand_items.contains(&item) { item } else { 0 };
    let mut choices = EquipmentChoices::new();
    for row in dump.rows("creature_equip_template")?.iter() {
        choices
            .entry(row.number("entry")?)
            .or_default()
            .push(EquipmentChoice {
                probability: row.number("probability")?,
                items: [
                    held(row.number("item1")?),
                    held(row.number("item2")?),
                    held(row.number("item3")?),
                ],
            });
    }
    Ok(choices)
}

/// A template's `game_creature_equipment` rows, one for each choice. A choice of probability 0
/// stays, so a template whose choices all weigh 0 keeps a creature's current slots.
fn equipment_rows(entry: u64, choices: &[EquipmentChoice]) -> Result<Vec<String>> {
    choices
        .iter()
        .zip(0u64..)
        .map(|(choice, index)| {
            anyhow::ensure!(
                index < 256,
                "creature {entry}: more than 256 equipment choices"
            );
            let [main_hand, off_hand, ranged] = choice.items;
            Ok(format!(
                "({},{entry},{},{main_hand},{off_hand},{ranged})",
                (entry << 8) | index,
                choice.probability
            ))
        })
        .collect()
}

/// The template's stats at each level of `levels`, from its class-level stats and multipliers; a
/// level above the class's last one extrapolates from level one, as vmangos does.
fn level_stats(
    row: &Row,
    base: &BTreeMap<(u32, u32), &Row>,
    entry: u64,
    class: u32,
    levels: std::ops::RangeInclusive<u32>,
) -> Result<Vec<LevelStats>> {
    levels
        .map(|level| {
            if let Some(base) = base.get(&(class, level)) {
                return derived_stats(row, base);
            }
            let (last_level, last) = base
                .iter()
                .filter(|((c, _), _)| *c == class)
                .map(|((_, level), row)| (*level, *row))
                .next_back()
                .context("missing creature class stats")?;
            anyhow::ensure!(
                level > last_level && last_level > 1,
                "creature {entry}: missing class {class}, level {level} stats"
            );
            let first = base
                .get(&(class, 1))
                .context("missing level-one creature stats")?;
            let (first, last) = (ClassLevelStats::read(first)?, ClassLevelStats::read(last)?);
            // vmangos interpolates in float and stores integral stats truncated.
            let extrapolate = |stat: fn(&ClassLevelStats) -> f32, integral: bool, armor: bool| {
                let value = extrapolated_stat(stat(&first), stat(&last), level, last_level, armor);
                if integral {
                    value.trunc()
                } else {
                    value
                }
            };
            scaled_stats(
                row,
                &ClassLevelStats {
                    health: extrapolate(|s| s.health, true, false),
                    melee_damage: extrapolate(|s| s.melee_damage, false, false),
                    armor: extrapolate(|s| s.armor, true, true),
                    mana: extrapolate(|s| s.mana, true, false),
                    intellect: extrapolate(|s| s.intellect, true, false),
                    spirit: extrapolate(|s| s.spirit, true, false),
                },
            )
        })
        .collect()
}

fn template_findings(row: &Row, entry: u64, restored: u32, findings: &mut Findings) -> Result<()> {
    let extra = row.number::<u32>("flags_extra")?;
    if !row
        .optional_text("script_name")?
        .unwrap_or_default()
        .is_empty()
    {
        finding(findings, "creatures.script", entry);
    }
    if !row.optional_text("auras")?.unwrap_or_default().is_empty() {
        finding(findings, "creatures.auras", entry);
    }
    if row.number::<u32>("static_flags1")? & 0x60 & !restored != 0 {
        finding(findings, "creatures.scripted-immunity", entry);
    }
    if row.number::<u32>("static_flags1")? & !0x51e1_4270 != 0
        || row.number::<u32>("static_flags2")? & !8 != 0
    {
        finding(findings, "creatures.static-behavior", entry);
    }
    if extra & !0x14 != 0 {
        finding(findings, "creatures.template-behavior", entry);
    }
    for name in ["spawn_spell_id", "totem_spell_id", "immunity_flags"] {
        if row.number::<u32>(name)? != 0 {
            finding(findings, "creatures.template-behavior", entry);
        }
    }
    Ok(())
}

fn templates(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    spawned: &HashSet<u64>,
    client: Option<&str>,
    statements: &mut Vec<String>,
    findings: &mut Findings,
    immunities: &BTreeMap<u64, u32>,
) -> Result<()> {
    let scales = client
        .map(dbc::load_display_scales)
        .transpose()?
        .unwrap_or_default();
    let models = model_attributes(dump)?;
    let base_rows = dump.rows("creature_classlevelstats")?;
    let base = base_rows
        .iter()
        .map(|r| Ok(((r.number::<u32>("class")?, r.number::<u32>("level")?), r)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut templates = Vec::new();
    let mut levels = Vec::new();
    let mut displays = Vec::new();
    let mut defenses = Vec::new();
    let mut equipment = Vec::new();
    let choices = equipment_choices(dump)?;
    for row in dump.rows("creature_template")?.iter() {
        let entry: u64 = row.number("entry")?;
        if u32::try_from(entry).is_ok_and(lyracore_package_delta::ids::is_operator_template_id) {
            bail!("creature_template entry {entry} belongs to the Operator Template Range");
        }
        if !entries.contains(&entry) {
            continue;
        }
        let class = row.number::<u32>("unit_class")?;
        let unit_class = u8::try_from(class)
            .with_context(|| format!("creature {entry}: invalid unit class {class}"))?;
        let min = row.number::<u32>("level_min")?;
        let max = row.number::<u32>("level_max")?;
        if min == 0 {
            anyhow::ensure!(
                !spawned.contains(&entry),
                "creature {entry}: spawned template has level zero"
            );
            finding(findings, "creatures.level-zero", entry);
            continue;
        }
        anyhow::ensure!(
            min <= max && max <= 255,
            "creature {entry}: invalid level range"
        );
        let stats = level_stats(row, &base, entry, class, min..=max)?;
        for (offset, level_stats) in stats.iter().enumerate() {
            let level = min + offset as u32;
            let id = (entry << 8) | u64::from(level);
            let LevelStats {
                health,
                damage_min,
                damage_max,
                armor,
                mana,
                intellect,
                spirit,
            } = level_stats;
            levels.push(format!(
                "({id},{entry},{level},{health},{damage_min},{damage_max},{armor},{mana},{intellect},{spirit})"
            ));
        }
        let first = stats[0];
        let (health, low, high, armor) = (
            first.health,
            first.damage_min,
            first.damage_max,
            first.armor,
        );
        let last = stats.last().unwrap();
        let (max_health, max_level_mana) = (last.health, last.mana);
        let restored = immunities.get(&entry).copied().unwrap_or(0);
        let (unit, kind) = flags(row, restored)?;
        let extra = row.number::<u32>("flags_extra")?;
        let no_parry = extra & 4 != 0;
        let no_block = extra & 16 != 0;
        let no_defense = row.number::<u32>("static_flags1")? & 0x4000 != 0;
        defenses.push(format!("({entry},{no_parry},{no_block},{no_defense})"));
        let mut display = 0;
        let mut scale = 1.0;
        let mut display_rows = Vec::new();
        let total: u32 = row.number("display_total_probability")?;
        let mut weight_sum = 0_u64;
        let mut contiguous = true;
        for slot in 1..=4 {
            let model: u32 = row.number(&format!("display_id{slot}"))?;
            let weight: u32 = row.number(&format!("display_probability{slot}"))?;
            let model_scale: f32 = row.number(&format!("display_scale{slot}"))?;
            anyhow::ensure!(
                model_scale.is_finite() && model_scale >= 0.0,
                "creature {entry}: invalid display scale"
            );
            if model == 0 {
                contiguous = false;
                continue;
            }
            let model_scale = if model_scale > 0.0 {
                model_scale
            } else {
                scales
                    .get(&model)
                    .copied()
                    .filter(|n| *n > 0.0)
                    .unwrap_or(1.0)
            };
            if display == 0 {
                display = model;
                scale = model_scale;
            }
            let weight = if total == 0 {
                u32::from(contiguous)
            } else {
                weight
            };
            weight_sum += u64::from(weight);
            let id = (entry << 3) | slot;
            let (gender, alternate, radius) = models.get(&model).map_or((0, 0, 0.389), |m| {
                (m.gender, m.alternate, m.bounding_radius)
            });
            if !models.contains_key(&model) {
                finding(findings, "creatures.missing-model-gender", entry);
            }
            if alternate != 0 {
                finding(findings, "creatures.alternate-gender-model", entry);
            }
            display_rows.push(format!(
                "({id},{entry},{model},{model_scale},{weight},{gender},{radius})"
            ));
        }
        anyhow::ensure!(
            total == 0 || weight_sum == u64::from(total),
            "creature {entry}: display probability total differs from slots"
        );
        displays.extend(display_rows);
        if let Some(choices) = choices.get(&row.number("equipment_id")?) {
            equipment.extend(equipment_rows(entry, choices)?);
        }
        let fields = [
            "faction",
            "npc_flags",
            "type",
            "pet_family",
            "rank",
            "base_attack_time",
            "gold_min",
            "gold_max",
            "pickpocket_loot_id",
            "skinning_loot_id",
            "trainer_type",
            "trainer_class",
            "mechanic_immune_mask",
            "school_immune_mask",
        ]
        .iter()
        .map(|c| row.number::<u32>(c))
        .collect::<Result<Vec<_>>>()?;
        let mut call_for_help_range: f32 = row.number("call_for_help_range")?;
        if !(call_for_help_range.is_finite() && call_for_help_range >= 0.0) {
            finding(findings, "creatures.negative-call-for-help-range", entry);
            call_for_help_range = 5.0;
        }
        let civilian = row.number::<u32>("civilian")? != 0;
        let racial_leader = row.number::<u32>("racial_leader")? != 0;
        templates.push(format!("({entry},{},{},{display},{min},{health},{},{},{unit},{},{},{kind},{},{scale},{},{},{},{max},{max_health},0,{low},{high},{armor},{},{},{},{},{},{call_for_help_range},{},{},{max_level_mana},{unit_class},{civilian},{racial_leader})",
            sql_text(row.text("name")?), sql_text(row.optional_text("subname")?.unwrap_or_default()), fields[0], fields[1], fields[2], fields[3], fields[4], fields[5], fields[6], fields[7], fields[8], fields[9], fields[10], fields[11], fields[12], fields[13], first.mana));
        template_findings(row, entry, restored, findings)?;
    }
    for (table, key, columns, rows) in [
        ("game_creature_template", "entry", "entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader", templates),
        ("game_creature_defense", "entry", "entry,no_parry,no_block,no_defense", defenses),
        ("game_creature_level_stats", "id", "id,entry,level,health,damage_min,damage_max,armor,mana,intellect,spirit", levels),
        ("game_creature_display", "id", "id,entry,display_id,scale,weight,gender,bounding_radius", displays),
        ("game_creature_equipment", "id", "id,entry,weight,main_hand,off_hand,ranged", equipment),
        ("game_display_combat_reach", "display_id", "display_id,combat_reach,display_scale", display_reaches(&models, &scales)),
    ] {
        statements.push(format!("DELETE FROM {table} WHERE {key} > 0"));
        push_insert(statements, table, columns, &rows);
    }
    Ok(())
}

fn waypoints(
    dump: &impl TableRows,
    spawns: &[CreatureSpawnRow],
    statements: &mut Vec<String>,
    findings: &mut Findings,
) -> Result<()> {
    let mut paths = [
        BTreeMap::<u64, BTreeMap<u32, (f32, f32, f32)>>::new(),
        BTreeMap::new(),
    ];
    for (index, table, key) in [
        (0, "creature_movement", "id"),
        (1, "creature_movement_template", "entry"),
    ] {
        for row in dump.rows(table)?.iter() {
            let owner: u64 = row.number(key)?;
            let point: u32 = row.number("point")?;
            if row.number::<u32>("path_id")? != 0 {
                finding(
                    findings,
                    "creatures.alternate-path",
                    format!("{table}:{owner}"),
                );
                continue;
            }
            let position = (
                row.number::<f32>("position_x")?,
                row.number::<f32>("position_y")?,
                row.number::<f32>("position_z")?,
            );
            anyhow::ensure!(
                [position.0, position.1, position.2]
                    .iter()
                    .all(|n| n.is_finite()),
                "{table} {owner}: invalid position"
            );
            anyhow::ensure!(
                paths[index]
                    .entry(owner)
                    .or_default()
                    .insert(point, position)
                    .is_none(),
                "{table} {owner}: duplicate point {point}"
            );
            if row.number::<u32>("script_id")? != 0
                || row.number::<u32>("waittime")? != 0
                || row.number::<f32>("wander_distance")? != 0.0
                || row.number::<f32>("orientation")? != 0.0
            {
                finding(
                    findings,
                    "creatures.waypoint-detail",
                    format!("{table}:{owner}:{point}"),
                );
            }
        }
    }
    let mut rows = Vec::new();
    for &(guid, entry, _, _, _, _, movement, _, _) in spawns {
        if movement != 2 {
            continue;
        }
        let path = paths[0].get(&guid).or_else(|| paths[1].get(&entry));
        if let Some(path) = path {
            for &(x, y, z) in path.values() {
                rows.push(format!(
                    "({},{},{x},{y},{z})",
                    rows.len() + 1,
                    world_guid(entry, guid)
                ));
            }
        }
    }
    statements.push("DELETE FROM game_creature_waypoint WHERE id > 0".into());
    push_insert(
        statements,
        "game_creature_waypoint",
        "id,creature_guid,x,y,z",
        &rows,
    );
    Ok(())
}

fn casts(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    statements: &mut Vec<String>,
    findings: &mut Findings,
) -> Result<()> {
    let ids = dump
        .columns("spell_template", &["entry"])?
        .iter()
        .map(|r| r.number::<u32>("entry"))
        .collect::<Result<HashSet<_>>>()?;
    let lists = dump.rows("creature_spells")?;
    let lists = lists
        .iter()
        .map(|r| Ok((r.number::<u32>("entry")?, r)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut casts = Vec::new();
    let mut rotations = Vec::new();
    for row in dump
        .columns("creature_template", &["entry", "spell_list_id"])?
        .iter()
    {
        let entry: u64 = row.number("entry")?;
        let list: u32 = row.number("spell_list_id")?;
        if !entries.contains(&entry) || list == 0 {
            continue;
        }
        let spells = lists
            .get(&list)
            .with_context(|| format!("creature {entry}: missing spell list {list}"))?;
        let mut selected = Vec::new();
        for slot in 1..=8 {
            let spell: u32 = spells.number(&format!("spellId_{slot}"))?;
            if spell == 0 {
                continue;
            }
            if ids.contains(&spell) {
                selected.push(spell);
            } else {
                finding(
                    findings,
                    "creatures.missing-spell",
                    format!("{entry}:{spell}"),
                );
            }
            finding(
                findings,
                "creatures.spell-slot-detail",
                format!("{entry}:{list}:{slot}"),
            );
        }
        if let Some(first) = selected.first() {
            casts.push(format!("({entry},{first})"));
            if selected.len() > 1 {
                for (index, spell) in selected.iter().enumerate() {
                    let (priority, condition) = if index == 0 { (10, 0) } else { (20, 3) };
                    rotations.push(format!(
                        "({},{entry},{spell},{priority},{condition},0)",
                        rotations.len() + 1
                    ));
                }
            }
        }
    }
    statements.push("DELETE FROM game_creature_cast WHERE creature_entry > 0".into());
    statements.push("DELETE FROM game_creature_spell WHERE id > 0".into());
    push_insert(
        statements,
        "game_creature_cast",
        "creature_entry,spell_id",
        &casts,
    );
    push_insert(
        statements,
        "game_creature_spell",
        "id,creature_entry,spell_id,priority,condition,condition_value",
        &rotations,
    );
    Ok(())
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let mut findings = Findings::new();
    let entries = vmangos_creature_entries(dump, args)?;
    let mut plan = DumpPlan::default();
    let mut immunities = BTreeMap::new();
    if args.family.as_deref() == Some("casts") {
        casts(dump, &entries, &mut plan.stmts, &mut findings)?;
    } else {
        let population = creature_population::collect(dump, &args.scope)?;
        for pool in &population.unsupported_pools {
            finding(&mut findings, "creatures.nested-pool", pool);
        }
        immunities = eventai::vmangos::restorable_immunities(dump, &entries)?;
        templates(
            dump,
            &entries,
            &population.referenced_entries,
            args.dbc.as_deref(),
            &mut plan.stmts,
            &mut findings,
            &immunities,
        )?;
        waypoints(dump, &population.spawns, &mut plan.stmts, &mut findings)?;
        population.append_statements(&mut plan.stmts);
        let payload = build_packed_spawn_payload(&population.spawns);
        plan.spawn_batches = payload
            .split(';')
            .filter(|r| !r.is_empty())
            .collect::<Vec<_>>()
            .chunks(SPAWN_BATCH)
            .map(|rows| rows.join(";"))
            .collect();
        plan.spawn_row_count = population.spawns.len();
        let retained = population
            .spawns
            .iter()
            .map(|s| s.0)
            .collect::<HashSet<_>>();
        for row in dump.rows("creature")?.iter() {
            let guid: u64 = row.number("guid")?;
            if row.number::<u32>("id")? == 0 {
                finding(&mut findings, "creatures.spawn-entry-zero", guid);
            }
            if !retained.contains(&guid) {
                continue;
            }
            if row.number::<u32>("spawn_flags")? & !2 != 0 {
                finding(&mut findings, "creatures.spawn-flags", guid);
            }
            if row.number::<i64>("spawntimesecsmin")? != row.number::<i64>("spawntimesecsmax")? {
                finding(&mut findings, "creatures.respawn-range", guid);
            }
            if row.number::<f32>("health_percent")? != 100.0
                || row.number::<f32>("mana_percent")? != 100.0
            {
                finding(&mut findings, "creatures.spawn-resources", guid);
            }
            if row.number::<f32>("visibility_mod")? != 0.0
                || row.number::<f32>("wander_distance")? != 0.0
            {
                finding(&mut findings, "creatures.spawn-distance", guid);
            }
        }
        for row in dump.rows("creature_groups")?.iter() {
            finding(
                &mut findings,
                "creatures.formation",
                row.number::<u64>("member_guid")?,
            );
        }
        for table in [
            "pool_template",
            "pool_creature",
            "pool_creature_template",
            "pool_pool",
        ] {
            for row in dump.rows(table)?.iter() {
                if row.number::<u32>("flags")? != 0 {
                    finding(
                        &mut findings,
                        "creatures.pool-flags",
                        format!(
                            "{table}:{}",
                            row.raw(if table == "pool_template" {
                                "entry"
                            } else if table == "pool_pool" {
                                "pool_id"
                            } else if table == "pool_creature" {
                                "guid"
                            } else {
                                "id"
                            })?
                        ),
                    );
                }
            }
        }
    }
    let family = if args.family.as_deref() == Some("casts") {
        "casts"
    } else {
        "creatures"
    };
    plan.stamps = vec![(
        family,
        insert_row_count(&plan.stmts) + plan.spawn_row_count as u64,
    )];
    plan.world_source_manifest = Some(serde_json::to_string_pretty(&serde_json::json!({
        "format_version": 1, "source": "vmangos", "family": family, "patch": 10, "client_build": 5875,
        "restored_spawn_immunities": immunities,
        "findings": findings.into_iter().map(|(code, keys)| serde_json::json!({"code": code, "classification": "unsupported", "occurrences": keys.len(), "source_ids": keys})).collect::<Vec<_>>()
    }))?);
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_source::{Cell, TableBuilder};

    fn numbers(table: &str, fields: &[(&str, &str)]) -> Row {
        let mut builder = TableBuilder::new(table, fields.iter().map(|(name, _)| name.to_string()));
        builder
            .push(
                fields
                    .iter()
                    .map(|(_, value)| Cell::Number((*value).into()))
                    .collect(),
            )
            .unwrap();
        builder.finish().remove(0)
    }

    fn template_source() -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let fields = "entry patch unit_class level_min level_max health_multiplier damage_multiplier armor_multiplier mana_multiplier damage_variance static_flags1 static_flags2 display_total_probability display_id1 display_probability1 display_scale1 display_id2 display_probability2 display_scale2 display_id3 display_probability3 display_scale3 display_id4 display_probability4 display_scale4 faction npc_flags type pet_family rank base_attack_time gold_min gold_max pickpocket_loot_id skinning_loot_id trainer_type trainer_class spawn_spell_id totem_spell_id immunity_flags mechanic_immune_mask school_immune_mask flags_extra call_for_help_range equipment_id civilian racial_leader";
        let columns = fields
            .split_whitespace()
            .map(|name| format!("{name} INTEGER DEFAULT 0"))
            .collect::<Vec<_>>()
            .join(",");
        connection.execute_batch(&format!("CREATE TABLE creature_template ({columns}, name TEXT DEFAULT '', subname TEXT DEFAULT '', script_name TEXT DEFAULT '', auras TEXT DEFAULT '', PRIMARY KEY (entry,patch));
            INSERT INTO creature_template (entry,patch,unit_class,level_min,level_max,health_multiplier,damage_multiplier,armor_multiplier,display_id1,faction,rank,base_attack_time) VALUES (5090042,10,1,10,10,1,1,1,100,35,3,2000);
            CREATE TABLE creature_ai_events (creature_id INTEGER,action1_script INTEGER,action2_script INTEGER,action3_script INTEGER);
            CREATE TABLE creature_ai_scripts (id INTEGER,command INTEGER,datalong INTEGER,datalong2 INTEGER);
            CREATE TABLE creature_display_info_addon (display_id INTEGER, build INTEGER, gender INTEGER, display_id_other_gender INTEGER, bounding_radius REAL DEFAULT 0.389, combat_reach REAL DEFAULT 1.5, PRIMARY KEY(display_id,build));
            CREATE TABLE creature_classlevelstats (class INTEGER, level INTEGER, health REAL, melee_damage REAL, armor REAL, mana INTEGER DEFAULT 0, intellect INTEGER DEFAULT 1, spirit INTEGER DEFAULT 1);
            INSERT INTO creature_classlevelstats (class,level,health,melee_damage,armor) VALUES (1,10,100,20,50);
            CREATE TABLE creature_equip_template (entry INTEGER, probability INTEGER DEFAULT 1, item1 INTEGER DEFAULT 0, item2 INTEGER DEFAULT 0, item3 INTEGER DEFAULT 0, patch_min INTEGER DEFAULT 0, patch_max INTEGER DEFAULT 10, PRIMARY KEY (entry,item1,item2,item3));
            CREATE TABLE item_template (entry INTEGER, patch INTEGER DEFAULT 0, inventory_type INTEGER, PRIMARY KEY (entry,patch));")).unwrap();
        WorldSource::fixture(connection)
    }

    #[test]
    fn vmangos_spawn_choices_and_dependencies_stop_at_the_first_zero() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("CREATE TABLE creature (guid INTEGER, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, spawn_flags INTEGER, map INTEGER, position_x REAL, position_y REAL, position_z REAL, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (1,5090042,0,5090043,0,0,0,0,1,2,3,0,10),(2,0,5090044,0,0,0,0,0,1,2,3,0,10);").unwrap();
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--map",
            "1",
            "--include-map",
            "0",
        ]);
        let entries = vmangos_creature_entries(&source, &args).unwrap();
        assert!(entries.contains(&5090042));
        assert!(!entries.contains(&5090043));
        assert!(!entries.contains(&5090044));
    }

    #[test]
    fn zero_primary_entry_skips_the_spawn_and_reports_its_guid() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("CREATE TABLE creature (guid INTEGER, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, spawn_flags INTEGER, map INTEGER, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (42,0,5090042,0,0,0,0,0,0,10);").unwrap();
        for table in [
            "game_event_creature",
            "pool_template",
            "pool_creature",
            "pool_creature_template",
            "pool_pool",
            "pool_gameobject",
            "pool_gameobject_template",
            "creature_movement",
            "creature_movement_template",
            "creature_groups",
        ] {
            connection
                .execute_batch(&format!(
                    "CREATE TABLE {table} (id INTEGER, patch_min INTEGER, patch_max INTEGER)"
                ))
                .unwrap();
        }
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            "creatures",
            "--world-profile",
            "full-world",
        ]);
        let imported = plan(&source, &args).unwrap();
        assert_eq!(imported.spawn_row_count, 0);
        assert!(imported.spawn_batches.is_empty());
        let manifest: serde_json::Value =
            serde_json::from_str(imported.world_source_manifest.as_ref().unwrap()).unwrap();
        assert!(manifest["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["code"] == "creatures.spawn-entry-zero"
                && finding["source_ids"] == serde_json::json!(["42"])));
    }

    #[test]
    fn creature_defense_flags_survive_import() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute(
                "UPDATE creature_template SET flags_extra = 20, static_flags1 = 16384",
                [],
            )
            .unwrap();
        let mut statements = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(statements.iter().any(|sql| sql ==
            "INSERT INTO game_creature_defense (entry,no_parry,no_block,no_defense) VALUES (5090042,true,true,true)"));
    }

    #[test]
    fn mechanic_immune_mask_reaches_the_template_and_is_no_finding() {
        let source = template_source();
        let stun_and_fear = (1u32 << (12 - 1)) | (1 << (5 - 1));
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET mechanic_immune_mask = ?1",
                [stun_and_fear],
            )
            .unwrap();
        let mut statements = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut findings,
            &BTreeMap::new(),
        )
        .unwrap();
        let insert = statements
            .iter()
            .find(|sql| sql.starts_with("INSERT INTO game_creature_template "))
            .unwrap();
        assert!(
            insert.contains(
                ",trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader) VALUES"
            ) && insert.ends_with(&format!(",0,0,{stun_and_fear},0,0,0,0,1,false,false)")),
            "{insert}"
        );
        assert!(
            !findings.contains_key("creatures.template-behavior"),
            "{findings:?}"
        );
    }

    #[test]
    fn school_immune_mask_reaches_the_template_and_is_no_finding() {
        let source = template_source();
        let fire_and_frost = (1u32 << 2) | (1 << 4);
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET school_immune_mask = ?1",
                [fire_and_frost],
            )
            .unwrap();
        let mut statements = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut findings,
            &BTreeMap::new(),
        )
        .unwrap();
        let insert = statements
            .iter()
            .find(|sql| sql.starts_with("INSERT INTO game_creature_template "))
            .unwrap();
        assert!(
            insert.ends_with(&format!(",0,0,{fire_and_frost},0,0,1,false,false)")),
            "{insert}"
        );
        assert!(
            !findings.contains_key("creatures.template-behavior"),
            "{findings:?}"
        );
    }

    #[test]
    fn template_equipment_keeps_every_source_choice_with_hand_items_only() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_template SET equipment_id = 7;
                INSERT INTO item_template (entry,inventory_type) VALUES (2488,13),(2129,14),(6256,2);
                INSERT INTO creature_equip_template (entry,probability,item1,item2,item3) VALUES
                    (7,3,2488,2129,0),(7,0,2488,0,0),(7,1,6256,0,9999),(8,1,2488,0,0);",
            )
            .unwrap();
        let mut statements = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let first = 5090042u64 << 8;
        assert!(
            statements.iter().any(|sql| sql
                == &format!(
                    "INSERT INTO game_creature_equipment (id,entry,weight,main_hand,off_hand,ranged) VALUES ({first},5090042,3,2488,2129,0),({},5090042,0,2488,0,0),({},5090042,1,0,0,0)",
                    first + 1,
                    first + 2
                )),
            "{statements:?}"
        );
    }

    #[test]
    fn call_for_help_range_reaches_the_template() {
        let source = template_source();
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET call_for_help_range = 12.5",
                [],
            )
            .unwrap();
        let mut statements = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let insert = statements
            .iter()
            .find(|sql| sql.starts_with("INSERT INTO game_creature_template "))
            .unwrap();
        assert!(
            insert.contains(
                ",mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader) VALUES"
            )
                && insert.ends_with(",0,12.5,0,0,0,1,false,false)"),
            "{insert}"
        );
    }

    #[test]
    fn a_negative_call_for_help_range_is_a_finding_and_becomes_five_yards() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET call_for_help_range = -1", [])
            .unwrap();
        let mut statements = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut findings,
            &BTreeMap::new(),
        )
        .unwrap();
        let insert = statements
            .iter()
            .find(|sql| sql.starts_with("INSERT INTO game_creature_template "))
            .unwrap();
        assert!(insert.ends_with(",0,0,5,0,0,0,1,false,false)"), "{insert}");
        assert_eq!(
            findings.get("creatures.negative-call-for-help-range"),
            Some(&BTreeSet::from(["5090042".to_string()]))
        );
    }

    #[test]
    fn a_civilian_and_a_racial_leader_reach_the_template() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET civilian = 1", [])
            .unwrap();
        let import = |source: &WorldSource| {
            let mut statements = Vec::new();
            templates(
                source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut statements,
                &mut Findings::new(),
                &BTreeMap::new(),
            )
            .unwrap();
            statements
                .into_iter()
                .find(|sql| sql.starts_with("INSERT INTO game_creature_template "))
                .unwrap()
        };
        let insert = import(&source);
        assert!(insert.ends_with(",0,0,0,1,true,false)"), "{insert}");
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET civilian = 0, racial_leader = 1",
                [],
            )
            .unwrap();
        let insert = import(&source);
        assert!(insert.ends_with(",0,0,0,1,false,true)"), "{insert}");
    }

    #[test]
    fn class_level_stats_apply_multipliers_variance_and_source_rounding() {
        let base = numbers(
            "creature_classlevelstats",
            &[
                ("health", "101"),
                ("melee_damage", "12.5"),
                ("armor", "101"),
                ("mana", "101"),
                ("intellect", "40"),
                ("spirit", "35"),
            ],
        );
        let template = numbers(
            "creature_template",
            &[
                ("entry", "10"),
                ("health_multiplier", "1.5"),
                ("damage_multiplier", "2"),
                ("armor_multiplier", "0.5"),
                ("mana_multiplier", "1.5"),
                ("damage_variance", "0.2"),
            ],
        );
        assert_eq!(
            derived_stats(&template, &base).unwrap(),
            LevelStats {
                health: 152,
                damage_min: 20,
                damage_max: 30,
                armor: 50,
                mana: 152,
                intellect: 40,
                spirit: 35,
            }
        );
        let zero = numbers(
            "creature_classlevelstats",
            &[
                ("health", "0"),
                ("melee_damage", "0"),
                ("armor", "0"),
                ("mana", "0"),
                ("intellect", "0"),
                ("spirit", "0"),
            ],
        );
        let zero = derived_stats(&template, &zero).unwrap();
        assert_eq!(
            (zero.health, zero.mana, zero.intellect, zero.spirit),
            (1, 0, 1, 1)
        );
        let negative_mana = numbers(
            "creature_classlevelstats",
            &[
                ("health", "1"),
                ("melee_damage", "1"),
                ("armor", "0"),
                ("mana", "-100"),
                ("intellect", "1"),
                ("spirit", "1"),
            ],
        );
        assert_eq!(derived_stats(&template, &negative_mana).unwrap().mana, 150);
    }

    #[test]
    fn a_caster_template_reaches_the_template_and_level_stats_with_its_mana() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_template SET unit_class = 8, level_max = 11, mana_multiplier = 2;
                INSERT INTO creature_classlevelstats VALUES (8,10,90,15,40,300,70,60),(8,11,99,16,44,330,74,63);",
            )
            .unwrap();
        let mut statements = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let insert = |table: &str| {
            statements
                .iter()
                .find(|sql| sql.starts_with(&format!("INSERT INTO {table} ")))
                .unwrap()
                .clone()
        };
        let template = insert("game_creature_template");
        assert!(template.ends_with(",600,660,8,false,false)"), "{template}");
        let levels = insert("game_creature_level_stats");
        assert!(
            levels.contains(",600,70,60)") && levels.contains(",660,74,63)"),
            "{levels}"
        );
    }

    #[test]
    fn extrapolated_armor_uses_nonzero_endpoints() {
        assert_eq!(extrapolated_stat(0.0, 0.0, 3, 2, true), 1.0);
        assert_eq!(extrapolated_stat(0.0, 5.0, 3, 2, true), 9.0);
        assert_eq!(extrapolated_stat(0.0, 5.0, 3, 2, false), 10.0);
    }

    #[test]
    fn only_waypoint_movement_emits_source_paths() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement VALUES (1,1,0,10,20,30,0,0,0,0);
            CREATE TABLE creature_movement_template (entry INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement_template VALUES (10,1,0,40,50,60,0,0,0,0);").unwrap();
        let source = crate::world_source::WorldSource::fixture(connection);
        for movement in [0, 1, 2, 3] {
            let spawns = [
                (1, 10, 0.0, 0.0, 0.0, 0.0, movement, 60, 0),
                (2, 10, 0.0, 0.0, 0.0, 0.0, movement, 60, 0),
            ];
            let mut statements = Vec::new();
            waypoints(&source, &spawns, &mut statements, &mut Findings::new()).unwrap();
            if movement == 2 {
                assert_eq!(insert_row_count(&statements), 2);
                let sql = statements.join("\n");
                assert!(sql.contains(&format!("(1,{},10,20,30)", world_guid(10, 1))));
                assert!(sql.contains(&format!("(2,{},40,50,60)", world_guid(10, 2))));
            } else {
                assert_eq!(insert_row_count(&statements), 0);
            }
        }
    }

    #[test]
    fn scripted_immunity_does_not_make_imported_creatures_unattackable() {
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "96"),
                ("static_flags2", "0"),
                ("rank", "3"),
            ],
        );
        assert_eq!(flags(&row, 0).unwrap().0, 0x40);
    }

    #[test]
    fn invalid_stats_fail_before_sql_generation() {
        let base = numbers(
            "creature_classlevelstats",
            &[
                ("health", "101"),
                ("melee_damage", "12.5"),
                ("armor", "101"),
                ("mana", "0"),
                ("intellect", "1"),
                ("spirit", "1"),
            ],
        );
        for (variance, mana_multiplier) in [("-1", "1"), ("1.1", "1"), ("NaN", "1"), ("0", "-1")] {
            let template = numbers(
                "creature_template",
                &[
                    ("entry", "10"),
                    ("health_multiplier", "1"),
                    ("damage_multiplier", "1"),
                    ("armor_multiplier", "1"),
                    ("mana_multiplier", mana_multiplier),
                    ("damage_variance", variance),
                ],
            );
            assert_eq!(
                derived_stats(&template, &base).unwrap_err().to_string(),
                "creature_template 10: invalid stat multiplier"
            );
        }
    }

    #[test]
    fn source_static_flags_supply_unit_and_client_type_flags() {
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "4294967295"),
                ("static_flags2", "8"),
                ("rank", "1"),
            ],
        );
        assert_eq!(flags(&row, 0).unwrap(), (0x0200_9040, 0x7f));
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "0"),
                ("static_flags2", "0"),
                ("rank", "0"),
            ],
        );
        assert_eq!(flags(&row, 0).unwrap(), (0, 0));
    }

    #[test]
    fn only_immunity_bits_with_a_proven_clear_are_restored() {
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "96"),
                ("static_flags2", "0"),
                ("rank", "0"),
            ],
        );
        assert_eq!(flags(&row, 0).unwrap().0, 0);
        assert_eq!(flags(&row, 0x20).unwrap().0, 0x100);
        assert_eq!(flags(&row, 0x40).unwrap().0, 0x200);
    }
    #[test]
    fn imported_creatures_cannot_use_the_operator_template_range() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute_batch("UPDATE creature_template SET entry = 5200500")
            .unwrap();
        let refusal = templates(
            &source,
            &HashSet::from([5200500]),
            &HashSet::new(),
            None,
            &mut Vec::new(),
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap_err();
        assert!(
            refusal.to_string().contains("Operator Template Range"),
            "{refusal}"
        );
    }

    #[test]
    fn selected_model_gender_follows_the_display_and_build() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("INSERT INTO creature_display_info_addon VALUES (100,4222,0,0,0.5,1.5),(100,5875,1,0,0.75,4.05),(100,6000,2,0,1.0,1.5);").unwrap();
        let mut statements = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut statements,
            &mut Findings::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let display = statements
            .iter()
            .find(|s| s.starts_with("INSERT INTO game_creature_display "))
            .unwrap();
        assert!(display.contains("(id,entry,display_id,scale,weight,gender,bounding_radius)"));
        assert!(display.ends_with(",5090042,100,1,1,1,0.75)"));
        assert!(statements.iter().any(|s| s
            == "INSERT INTO game_display_combat_reach (display_id,combat_reach,display_scale) VALUES (100,4.05,1)"));
    }

    #[test]
    fn a_display_reach_carries_its_dbc_scale_and_a_model_without_radius_keeps_the_default() {
        let model = |bounding_radius, combat_reach| ModelAttributes {
            gender: 0,
            alternate: 0,
            bounding_radius,
            combat_reach,
        };
        // vmangos tauren male display 59 and a model with no radius.
        let models = BTreeMap::from([(59, model(0.9747, 4.05)), (60, model(0.0, 3.75))]);
        let scales = HashMap::from([(59, 1.35)]);
        assert_eq!(display_reaches(&models, &scales), ["(59,4.05,1.35)"]);
    }
}
