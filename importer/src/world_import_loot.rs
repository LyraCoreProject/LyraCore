use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{ensure, Result};

use crate::dump::TableRows;

type Templates = BTreeMap<u64, Vec<Entry>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LootDrop {
    pub(super) item: u64,
    pub(super) chance_bp: u32,
    pub(super) min_count: u32,
    pub(super) max_count: u32,
    pub(super) group_id: u32,
    pub(super) quest_only: bool,
    /// A group member with vmangos chance 0, whose `chance_bp` is its share of the group's rest.
    pub(super) equal_chance: bool,
    /// The `conditions` entry the row drops under, its reference's when it has none; 0 for none.
    pub(super) condition: u32,
}

impl LootDrop {
    /// A loot row keyed to its owner by `key_column`, as pickpocket, gameobject and item loot hold.
    pub(super) fn row(&self, id: u64, key_column: &'static str, key: u64) -> crate::load::Row {
        let Self {
            item,
            chance_bp,
            min_count,
            max_count,
            group_id,
            quest_only,
            condition,
            ..
        } = *self;
        crate::load::Row::new()
            .with("id", id)
            .with(key_column, key)
            .with("item_entry", item)
            .with("chance_bp", chance_bp)
            .with("count", max_count)
            .with("group_id", group_id)
            .with("quest_only", quest_only)
            .with("min_count", min_count)
            .with("condition_id", condition)
    }

    pub(super) fn creature_row(&self, id: u64, creature_entry: u64) -> crate::load::Row {
        let Self {
            item,
            chance_bp,
            min_count,
            max_count,
            group_id,
            quest_only,
            equal_chance,
            condition,
        } = *self;
        crate::load::Row::new()
            .with("id", id)
            .with("creature_entry", creature_entry)
            .with("item_entry", item)
            .with("chance_bp", chance_bp)
            .with("count", max_count)
            .with("group_id", group_id)
            .with("quest_only", quest_only)
            .with("min_count", min_count)
            .with("equal_chance", equal_chance)
            .with("condition_id", condition)
    }

    pub(super) fn skinning_row(&self, id: u64, skin_loot_id: u64) -> crate::load::Row {
        let Self {
            item,
            chance_bp,
            min_count,
            max_count,
            group_id,
            condition,
            ..
        } = *self;
        crate::load::Row::new()
            .with("id", id)
            .with("skin_loot_id", skin_loot_id)
            .with("item_entry", item)
            .with("chance_bp", chance_bp)
            .with("count", max_count)
            .with("group_id", group_id)
            .with("min_count", min_count)
            .with("condition_id", condition)
    }

    pub(super) fn fishing_row(&self, id: u64, zone_id: u64) -> crate::load::Row {
        let Self {
            item,
            chance_bp,
            min_count,
            max_count,
            group_id,
            equal_chance,
            condition,
            ..
        } = *self;
        crate::load::Row::new()
            .with("id", id)
            .with("zone_id", zone_id)
            .with("item_entry", item)
            .with("chance_bp", chance_bp)
            .with("count", max_count)
            .with("group_id", group_id)
            .with("min_count", min_count)
            .with("equal_chance", equal_chance)
            .with("condition_id", condition)
    }
}

struct Entry {
    item: u64,
    chance: f64,
    reference: i64,
    count: u32,
    group: u32,
    quest_only: bool,
    condition: u32,
}

struct Member {
    item: u64,
    chance: f64,
    min_count: u32,
    max_count: u32,
    quest_only: bool,
    condition: u32,
    equal_chance: bool,
}

struct Roll {
    grouped: bool,
    members: Vec<Member>,
}

fn read(
    dump: &(impl TableRows + ?Sized),
    table: &str,
    forbidden: &HashSet<u64>,
) -> Result<Templates> {
    let mut templates = Templates::new();
    for row in dump.rows(table)?.iter() {
        let item = row.number("item")?;
        let reference = row.number("mincountOrRef")?;
        let chance: f64 = row.number("ChanceOrQuestChance")?;
        ensure!(
            chance.is_finite() && chance.abs() <= 100.0,
            "{table}: invalid loot chance {chance}"
        );
        let entry = row.number("entry")?;
        let count = row.number("maxcount")?;
        let group = row.number("groupid")?;
        // vmangos LootStoreItem::IsValid drops a zero minimum and a maximum below the minimum.
        if reference == 0 || reference > i64::from(count) {
            continue;
        }
        if reference > 0 && forbidden.contains(&item) {
            continue;
        }
        templates.entry(entry).or_default().push(Entry {
            item,
            chance: chance.abs(),
            reference,
            count,
            group,
            quest_only: chance < 0.0,
            condition: row.number("condition_id")?,
        });
    }
    Ok(templates)
}

/// vmangos checks a reference's condition before it fills the reference, so the condition passes
/// to each item of the reference; an item with a condition of its own fails the import.
fn pass_condition(member: &mut Member, condition: u32, reference: u64) -> Result<()> {
    ensure!(
        condition == 0 || member.condition == 0 || member.condition == condition,
        "reference_loot_template: reference {reference} and its item {} name different conditions",
        member.item
    );
    if member.condition == 0 {
        member.condition = condition;
    }
    Ok(())
}

fn expand(
    rows: &[Entry],
    group: u32,
    refs: &Templates,
    path: &mut HashSet<u64>,
) -> Result<Vec<Roll>> {
    let mut rolls = Vec::new();
    let mut groups: BTreeMap<u32, Vec<Member>> = BTreeMap::new();
    for row in rows {
        if group != 0 && (row.reference < 0 || row.group != group) {
            continue;
        }
        if row.reference < 0 {
            if row.chance == 0.0 {
                continue;
            }
            let id = row.reference.unsigned_abs();
            ensure!(
                path.len() < 64 && path.insert(id),
                "reference_loot_template: cyclic or too deep reference {id}"
            );
            // vmangos rolls a reference's chance once and then runs it `count` times, which
            // independent loot rows cannot express.
            ensure!(
                row.count <= 1 || row.chance >= 100.0,
                "reference_loot_template: reference {id} repeats {} times at {}%",
                row.count,
                row.chance
            );
            if let Some(children) = refs.get(&id) {
                for _ in 0..row.count {
                    let mut children = expand(children, row.group, refs, path)?;
                    for roll in &mut children {
                        for member in &mut roll.members {
                            member.chance *= row.chance / 100.0;
                            pass_condition(member, row.condition, id)?;
                        }
                    }
                    rolls.extend(children);
                }
            }
            path.remove(&id);
        } else if row.item != 0 {
            let member = Member {
                item: row.item,
                chance: row.chance,
                min_count: row.reference as u32,
                max_count: row.count,
                quest_only: row.quest_only,
                condition: row.condition,
                equal_chance: false,
            };
            if row.group != 0 {
                groups.entry(row.group).or_default().push(member);
            } else if row.chance > 0.0 {
                rolls.push(Roll {
                    grouped: false,
                    members: vec![member],
                });
            }
        }
    }
    for mut members in groups.into_values() {
        let explicit: f64 = members.iter().map(|member| member.chance).sum();
        let equal = members.iter().filter(|member| member.chance == 0.0).count();
        let share = if equal == 0 {
            0.0
        } else {
            (100.0 - explicit).max(0.0) / equal as f64
        };
        let mut remaining: f64 = 100.0;
        for member in &mut members {
            if member.chance == 0.0 {
                member.chance = share;
                member.equal_chance = true;
            }
            member.chance = member.chance.min(remaining);
            remaining -= member.chance;
        }
        rolls.push(Roll {
            grouped: true,
            members,
        });
    }
    Ok(rolls)
}

/// vmangos `LootStore::LoadLootTable` skips a reference whose condition reads a Character, since it
/// fills a reference before it knows who loots.
fn drop_character_references(
    templates: &mut Templates,
    conditions: &crate::conditions::Conditions,
) {
    for rows in templates.values_mut() {
        rows.retain(|row| {
            row.reference >= 0
                || row.condition == 0
                || lyracore_shared::condition::usable_without_character(row.condition, |id| {
                    conditions.get(&id).copied()
                })
        });
    }
}

fn basis_points(members: &[Member]) -> Vec<u32> {
    let quotas: Vec<_> = members.iter().map(|member| member.chance * 100.0).collect();
    let total = quotas.iter().sum::<f64>().round().min(10000.0) as u32;
    let mut shares: Vec<_> = quotas.iter().map(|quota| quota.floor() as u32).collect();
    let mut order: Vec<_> = (0..members.len()).collect();
    order.sort_by(|&a, &b| {
        (quotas[b] - f64::from(shares[b]))
            .total_cmp(&(quotas[a] - f64::from(shares[a])))
            .then_with(|| a.cmp(&b))
    });
    let remainder = total.saturating_sub(shares.iter().sum());
    for &index in order.iter().take(remainder as usize) {
        shares[index] += 1;
    }
    shares
}

pub(super) fn parse(
    dump: &(impl TableRows + ?Sized),
    table: &str,
) -> Result<HashMap<u64, Vec<LootDrop>>> {
    let forbidden = super::forbidden_items(dump)?;
    let mut refs = read(dump, "reference_loot_template", &forbidden)?;
    let mut templates = read(dump, table, &forbidden)?;
    let conditional_reference = |templates: &Templates| {
        templates
            .values()
            .flatten()
            .any(|row| row.reference < 0 && row.condition != 0)
    };
    if conditional_reference(&refs) || conditional_reference(&templates) {
        let conditions = crate::conditions::read(dump)?;
        drop_character_references(&mut refs, &conditions);
        drop_character_references(&mut templates, &conditions);
    }
    let mut result = HashMap::new();
    for (entry, rows) in templates {
        let rolls = expand(&rows, 0, &refs, &mut HashSet::new())?;
        let mut drops = Vec::new();
        let mut next_group = 1_000_000u32;
        for roll in rolls {
            let (group, shares) = if roll.grouped {
                next_group += 1;
                (next_group, basis_points(&roll.members))
            } else {
                (
                    0,
                    roll.members
                        .iter()
                        .map(|member| (member.chance * 100.0).round().clamp(1.0, 10000.0) as u32)
                        .collect(),
                )
            };
            for (member, chance_bp) in roll.members.into_iter().zip(shares) {
                drops.push(LootDrop {
                    item: member.item,
                    chance_bp,
                    min_count: member.min_count,
                    max_count: member.max_count,
                    group_id: group,
                    quest_only: member.quest_only,
                    equal_chance: member.equal_chance,
                    condition: member.condition,
                });
            }
        }
        if !drops.is_empty() {
            result.insert(entry, drops);
        }
    }
    Ok(result)
}
