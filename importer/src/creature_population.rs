use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{bail, Context, Result};

use crate::dump::{cr, parse_table};
use crate::world_import::{creature_row_kept_in_scope, world_guid, CreatureSpawnRow};
use crate::world_import_scope::WorldImportScope;

pub(crate) struct PopulationPlan {
    pub(crate) spawns: Vec<CreatureSpawnRow>,
    pub(crate) definition_rows: Vec<crate::load::Row>,
    pub(crate) membership_rows: Vec<crate::load::Row>,
    pub(crate) referenced_entries: HashSet<u64>,
    pub(crate) conditional_spawns: usize,
    pub(crate) event_spawns: usize,
    pub(crate) unsupported_pools: Vec<u64>,
    /// `(spawn guid, signed vmangos event)` of each retained spawn; every member of a top-level
    /// pool carries the pool's event from `pool_event`.
    pub(crate) event_links: Vec<(u64, i32)>,
}

impl PopulationPlan {
    /// The selections, cleared and left empty so each population rolls again, then the
    /// populations and their members.
    pub(crate) fn loads(&self) -> Vec<crate::load::TableLoad> {
        let load = |table, rows: &Vec<crate::load::Row>| {
            crate::load::TableLoad::new(
                lyracore_package_delta::CREATURE_FAMILY,
                table,
                rows.clone(),
            )
        };
        vec![
            load("game_creature_population_selection", &Vec::new()),
            load("game_creature_population", &self.definition_rows),
            load("game_creature_population_member", &self.membership_rows),
        ]
    }
}

struct Group {
    max_count: u32,
    condition: u32,
    expression: u32,
    flags: u32,
    entries: Vec<(u32, u32, u32, u32)>,
    is_pool: bool,
}

fn number<T: std::str::FromStr>(
    row: &crate::world_source::Row,
    column: &str,
    table: &str,
) -> Result<T> {
    row.number(column)
        .with_context(|| format!("{table}.{column}"))
}

struct Pool {
    limit: u32,
    members: BTreeMap<u64, u32>,
    children: Vec<(u64, u32)>,
}

pub(crate) fn chance_bp(row: &crate::world_source::Row, column: &str, table: &str) -> Result<u32> {
    let chance: f64 = number(row, column, table)?;
    if !chance.is_finite() || !(0.0..=100.0).contains(&chance) {
        bail!("{table}: invalid chance {chance}");
    }
    Ok((chance * 100.0).round() as u32)
}

fn flatten_pool(
    id: u64,
    pools: &BTreeMap<u64, Pool>,
    visiting: &mut BTreeSet<u64>,
    dormant: &mut bool,
) -> Result<BTreeMap<u64, u32>> {
    let pool = pools
        .get(&id)
        .with_context(|| format!("missing pool_template {id}"))?;
    if !visiting.insert(id) {
        bail!("cyclic creature pool {id}");
    }
    let mut members = pool.members.clone();
    if !pool.children.is_empty() {
        if pool.limit != 1 || !members.is_empty() {
            *dormant = true;
        }
        let mut size = None;
        for &(child, chance) in &pool.children {
            let child_pool = pools
                .get(&child)
                .with_context(|| format!("missing pool_template {child}"))?;
            let leaves = flatten_pool(child, pools, visiting, dormant)?;
            if chance != 0
                || child_pool.limit != 1
                || leaves.values().any(|chance| *chance != 0)
                || size.is_some_and(|size| size != leaves.len())
            {
                *dormant = true;
            }
            size = Some(leaves.len());
            for (guid, chance) in leaves {
                if members.insert(guid, chance).is_some() {
                    bail!("duplicate creature {guid} in pool {id}");
                }
            }
        }
    }
    visiting.remove(&id);
    Ok(members)
}

/// Each `pool_template` entry's `max_limit`.
pub(crate) fn pool_limits(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<BTreeMap<u64, u32>> {
    let mut limits = BTreeMap::new();
    for row in parse_table(dump, "pool_template")?.iter() {
        let id: u64 = number(row, "entry", "pool_template")?;
        if limits
            .insert(id, number(row, "max_limit", "pool_template")?)
            .is_some()
        {
            bail!("duplicate pool_template {id}");
        }
    }
    Ok(limits)
}

/// Each `pool_pool` child's mother pool and its chance in basis points.
pub(crate) fn pool_parents(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<BTreeMap<u64, (u64, u32)>> {
    let mut parents = BTreeMap::new();
    for row in parse_table(dump, "pool_pool")?.iter() {
        let child: u64 = number(row, "pool_id", "pool_pool")?;
        let parent: u64 = number(row, "mother_pool", "pool_pool")?;
        let chance = chance_bp(row, "chance", "pool_pool")?;
        if parents.insert(child, (parent, chance)).is_some() {
            bail!("pool {child} has several parents");
        }
    }
    Ok(parents)
}

/// The event that gates a whole top-level pool: vmangos `GameEventMgr::LoadFromDB` takes the
/// first positive event it reads among the pool's members, here the lowest guid's lowest event.
/// A member's other positive events then do not apply.
fn pool_event(members: &BTreeMap<u64, u32>, events: &BTreeMap<u64, BTreeSet<i32>>) -> Option<i32> {
    members
        .keys()
        .find_map(|guid| events.get(guid)?.iter().copied().find(|&event| event > 0))
}

fn add_pools(
    dump: &(impl crate::dump::TableRows + ?Sized),
    groups: &mut BTreeMap<u64, Group>,
    memberships: &mut BTreeMap<u64, (u64, u32)>,
    events: &mut BTreeMap<u64, BTreeSet<i32>>,
) -> Result<Vec<u64>> {
    let mut unsupported = Vec::new();
    let mut pools: BTreeMap<u64, Pool> = pool_limits(dump)?
        .into_iter()
        .map(|(id, limit)| {
            (
                id,
                Pool {
                    limit,
                    members: BTreeMap::new(),
                    children: Vec::new(),
                },
            )
        })
        .collect();
    let creatures = parse_table(dump, "creature")?;
    let mut by_entry = BTreeMap::<u64, Vec<u64>>::new();
    let mut maps = BTreeMap::<u64, i64>::new();
    for row in creatures.iter() {
        let guid = number(row, cr::GUID, "creature")?;
        by_entry
            .entry(number(row, cr::ID, "creature")?)
            .or_default()
            .push(guid);
        maps.insert(guid, number(row, cr::MAP, "creature")?);
    }
    let mut used = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for table in ["pool_creature", "pool_creature_template"] {
        for row in parse_table(dump, table)?.iter() {
            let source = number(
                row,
                if table == "pool_creature" {
                    "guid"
                } else {
                    "id"
                },
                table,
            )?;
            let id = number(row, "pool_entry", table)?;
            let chance = chance_bp(row, "chance", table)?;
            let pool = pools
                .get_mut(&id)
                .with_context(|| format!("{table}: missing pool_template {id}"))?;
            let guids = if table == "pool_creature" {
                vec![source]
            } else {
                by_entry.get(&source).cloned().unwrap_or_default()
            };
            for guid in guids {
                if !maps.contains_key(&guid) || !seen.insert(guid) {
                    bail!("{table}: missing or multiply pooled creature {guid}");
                }
                pool.members.insert(guid, chance);
                used.insert(id);
            }
        }
    }
    let mut parents = BTreeMap::new();
    for (child, (parent, chance)) in pool_parents(dump)? {
        parents.insert(child, parent);
        if let Some(pool) = pools.get_mut(&parent) {
            pool.children.push((child, chance));
        }
    }
    let mut roots = BTreeSet::new();
    for mut id in used {
        let mut chain = BTreeSet::new();
        while let Some(parent) = parents.get(&id) {
            if !chain.insert(id) {
                bail!("cyclic creature pool {id}");
            }
            id = *parent;
        }
        roots.insert(id);
    }
    let mut object_pools = BTreeSet::new();
    for table in ["pool_gameobject", "pool_gameobject_template"] {
        for row in parse_table(dump, table)?.iter() {
            let mut id = number(row, "pool_entry", table)?;
            let mut chain = BTreeSet::new();
            while let Some(parent) = parents.get(&id) {
                if !chain.insert(id) {
                    bail!("cyclic GameObject pool {id}");
                }
                id = *parent;
            }
            object_pools.insert(id);
        }
    }
    for root in roots {
        if object_pools.contains(&root) {
            bail!("pool {root} mixes creatures and GameObjects");
        }
        let mut dormant = false;
        let members = flatten_pool(root, &pools, &mut BTreeSet::new(), &mut dormant)?;
        if dormant {
            unsupported.push(root);
        }
        let pool = &pools[&root];
        if pool.limit == 0 {
            bail!("creature pool {root}: zero limit is unsupported");
        }
        let map_ids: BTreeSet<_> = members.keys().map(|guid| maps[guid]).collect();
        if map_ids.len() != 1 {
            bail!("creature pool {root} spans several maps");
        }
        if !dormant
            && pool.limit == 1
            && members.values().all(|chance| *chance != 0)
            && members.values().sum::<u32>() != 10_000
        {
            bail!("creature pool {root}: explicit chances must sum to 100 percent");
        }
        let pool_event = pool_event(&members, events);
        let population_id = (2_u64 << 32) + root;
        if groups
            .insert(
                population_id,
                Group {
                    max_count: pool.limit,
                    condition: if dormant { u32::MAX } else { 0 },
                    expression: 0,
                    flags: 0,
                    entries: Vec::new(),
                    is_pool: true,
                },
            )
            .is_some()
        {
            bail!("population id collision for pool {root}");
        }
        for (guid, chance) in members {
            if memberships.insert(guid, (population_id, chance)).is_some() {
                bail!("creature {guid} belongs to both a spawn group and a pool");
            }
            if let Some(event) = pool_event {
                let linked = events.entry(guid).or_default();
                linked.retain(|&event| event < 0);
                linked.insert(event);
            }
        }
    }
    Ok(unsupported)
}

pub(crate) fn vmangos_entry_choices(row: &crate::world_source::Row) -> Result<Vec<u32>> {
    let mut entries = Vec::new();
    for column in ["id", "id2", "id3", "id4", "id5"] {
        let entry = row.number(column)?;
        if entry == 0 {
            break;
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn source_choices(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<BTreeMap<u64, Vec<u32>>> {
    let mut choices: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
    for row in dump.rows("creature")?.iter() {
        let entries = vmangos_entry_choices(row)?;
        if entries.len() > 1 {
            choices.insert(row.number("guid")?, entries);
        }
    }
    Ok(choices)
}

pub(crate) fn collect(
    dump: &(impl crate::dump::TableRows + ?Sized),
    scope: &WorldImportScope,
) -> Result<PopulationPlan> {
    let mut groups = BTreeMap::new();
    let mut memberships = BTreeMap::new();
    let choices = source_choices(dump)?;
    let mut events: BTreeMap<u64, BTreeSet<i32>> = BTreeMap::new();
    for row in parse_table(dump, "game_event_creature")?.iter() {
        let guid = number(row, "guid", "game_event_creature")?;
        let event = number(row, "event", "game_event_creature")?;
        if event == 0 {
            bail!("game_event_creature {guid}: event zero");
        }
        events.entry(guid).or_default().insert(event);
    }
    let unsupported_pools = add_pools(dump, &mut groups, &mut memberships, &mut events)?;
    let templates: BTreeSet<u32> = parse_table(dump, "creature_template")?
        .iter()
        .map(|row| number(row, "entry", "creature_template"))
        .collect::<Result<_>>()?;
    let mut plan = PopulationPlan {
        spawns: Vec::new(),
        definition_rows: Vec::new(),
        membership_rows: Vec::new(),
        referenced_entries: HashSet::new(),
        conditional_spawns: 0,
        event_spawns: 0,
        unsupported_pools,
        event_links: Vec::new(),
    };
    let mut used_groups = BTreeSet::new();
    let mut seen_guids = BTreeSet::new();
    for row in parse_table(dump, "creature")?.iter() {
        if row.number::<u32>("spawn_flags")? & 2 != 0 || row.number::<u32>("id")? == 0 {
            continue;
        }
        let map: i64 = number(row, cr::MAP, "creature")?;
        let x: f64 = number(row, cr::X, "creature")?;
        let y: f64 = number(row, cr::Y, "creature")?;
        let z: f64 = number(row, cr::Z, "creature")?;
        let raw_entry: u64 = number(row, cr::ID, "creature")?;
        if !(creature_row_kept_in_scope(scope, map, x, y, z, raw_entry)
            || scope.contains_map(map)
                && choices
                    .get(&row.number::<u64>("guid")?)
                    .is_some_and(|entries| {
                        entries
                            .iter()
                            .any(|entry| scope.forced_creature_entries.contains(&u64::from(*entry)))
                    }))
        {
            continue;
        }
        let guid: u64 = number(row, cr::GUID, "creature")?;
        if guid == 0 || guid > 0xff_ffff || !seen_guids.insert(guid) {
            bail!("invalid or duplicate creature source guid {guid}");
        }
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            bail!("creature {guid}: non-finite position");
        }
        let member = memberships.get(&guid);
        let group = member.and_then(|(id, _)| groups.get(id));
        let conditional = group.is_some_and(|g| g.condition != 0 || g.expression != 0);
        let direct_choices = choices.get(&guid);
        let entry = if raw_entry != 0 {
            raw_entry
        } else {
            direct_choices.and_then(|entries| entries.first()).copied()
                .or_else(|| group.and_then(|g| g.entries.first().map(|e| e.0)))
                .map(u64::from)
                .or_else(|| conditional.then_some(0))
                .with_context(|| format!("creature {guid}: entry zero has no creature_spawn_entry, spawn_group_entry, or conditional source"))?
        };
        let mut referenced = Vec::new();
        if raw_entry != 0 {
            referenced.push(raw_entry as u32);
        }
        if let Some(entries) = direct_choices {
            referenced.extend(entries);
        }
        if let Some(group) = group {
            referenced.extend(group.entries.iter().map(|e| e.0));
        }
        for candidate in referenced {
            plan.referenced_entries.insert(u64::from(candidate));
            if !templates.contains(&candidate) {
                bail!(
                    "creature {guid}: population references missing creature_template {candidate}"
                );
            }
        }
        let orientation: f64 = number(row, cr::O, "creature")?;
        if !orientation.is_finite() {
            bail!("creature {guid}: non-finite orientation");
        }
        plan.spawns.push((
            guid,
            entry,
            x,
            y,
            z,
            orientation,
            number(row, "movement_type", "creature")?,
            number(row, cr::SPAWN_TIME_SECS_MIN, "creature")?,
            map,
        ));
        plan.conditional_spawns += usize::from(conditional);
        let event_ids = events.get(&guid);
        plan.event_spawns += usize::from(event_ids.is_some_and(|ids| ids.iter().any(|id| *id > 0)));
        plan.event_links.extend(
            event_ids
                .into_iter()
                .flatten()
                .map(|&event| (world_guid(entry, guid), event)),
        );
        if member.is_none() && direct_choices.is_none() {
            continue;
        }
        let (population_id, chance) = member.copied().unwrap_or(((1_u64 << 32) + guid, 0));
        used_groups.insert(population_id);
        let choices = direct_choices
            .map(|entries| {
                entries
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        plan.membership_rows.push(
            crate::load::Row::new()
                .with("source_guid", world_guid(entry, guid))
                .with("population_id", population_id)
                .with("entry", raw_entry)
                .with("choices", choices)
                .with("chance_bp", chance)
                .with("event_ids", ""),
        );
    }
    for id in used_groups {
        let (max, condition, expression, flags, entries, is_pool) =
            if let Some(group) = groups.get(&id) {
                (
                    group.max_count,
                    group.condition,
                    group.expression,
                    group.flags,
                    group
                        .entries
                        .iter()
                        .map(|(e, min, max, chance)| format!("{e},{min},{max},{chance}"))
                        .collect::<Vec<_>>()
                        .join(";"),
                    group.is_pool,
                )
            } else {
                (1, 0, 0, 0, String::new(), false)
            };
        plan.definition_rows.push(
            crate::load::Row::new()
                .with("population_id", id)
                .with("max_count", max)
                .with("world_state_condition", condition)
                .with("world_state_expression", expression)
                .with("flags", flags)
                .with("entries", entries)
                .with("is_pool", is_pool),
        );
    }
    eprintln!("creature populations: {} source positions retained, {} groups or random/event slots; {} positions require world-state conditions; {} positions have positive game-event membership", plan.spawns.len(), plan.definition_rows.len(), plan.conditional_spawns, plan.event_spawns);
    Ok(plan)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn full_scope() -> WorldImportScope {
        WorldImportScope::canonical(
            crate::world_import_scope::WorldImportProfile::parse("full-world").unwrap(),
        )
        .unwrap()
    }

    fn vmangos_source() -> crate::world_source::WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_template (entry INTEGER, patch INTEGER, PRIMARY KEY(entry,patch));
            INSERT INTO creature_template VALUES (10,10),(20,10);
            CREATE TABLE creature (guid INTEGER PRIMARY KEY, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, map INTEGER, position_x REAL, position_y REAL, position_z REAL, orientation REAL, movement_type INTEGER, spawntimesecsmin INTEGER, spawn_flags INTEGER, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (1,10,20,0,0,0,0,1,2,3,0,0,60,0,0,10),(2,10,0,0,0,0,0,1,2,3,0,0,60,2,0,10),(3,20,0,0,0,0,0,1,2,3,0,0,60,0,0,9);
            CREATE TABLE game_event_creature (guid INTEGER, event INTEGER);
            INSERT INTO game_event_creature VALUES (1,-4);
            CREATE TABLE pool_template (entry INTEGER, max_limit INTEGER, patch_min INTEGER, patch_max INTEGER);
            CREATE TABLE pool_creature (guid INTEGER, pool_entry INTEGER, chance REAL, patch_min INTEGER, patch_max INTEGER);
            CREATE TABLE pool_creature_template (id INTEGER, pool_entry INTEGER, chance REAL, patch_min INTEGER, patch_max INTEGER);
            CREATE TABLE pool_pool (pool_id INTEGER, mother_pool INTEGER, chance REAL);
            CREATE TABLE pool_gameobject (guid INTEGER, pool_entry INTEGER, patch_min INTEGER, patch_max INTEGER);
            CREATE TABLE pool_gameobject_template (id INTEGER, pool_entry INTEGER, patch_min INTEGER, patch_max INTEGER);").unwrap();
        crate::world_source::WorldSource::fixture(connection)
    }

    #[test]
    fn vmangos_choices_disabled_spawns_and_signed_events_reach_population_rows() {
        let source = vmangos_source();
        let plan = collect(&source, &full_scope()).unwrap();
        assert_eq!(plan.spawns.len(), 1);
        assert_eq!(plan.referenced_entries, HashSet::from([10, 20]));
        assert_eq!(
            crate::load::texts(&plan.membership_rows),
            [format!(
                "source_guid={},population_id=4294967297,entry=10,choices='10,20',chance_bp=0,event_ids=''",
                world_guid(10, 1)
            )]
        );
        assert_eq!(plan.event_links, [(world_guid(10, 1), -4)]);
    }

    #[test]
    fn vmangos_population_stops_choices_at_the_first_empty_slot() {
        for (slots, expected) in [("10,0,20,0,0", vec![10]), ("0,0,20,0,0", vec![])] {
            let source = vmangos_source();
            let connection = source.fixture_connection();
            connection.execute_batch(&format!(
                "DELETE FROM creature; INSERT INTO creature VALUES (1,{slots},0,1,2,3,0,0,60,0,0,10)"
            )).unwrap();
            let plan = collect(&source, &full_scope()).unwrap();
            assert_eq!(
                plan.spawns.iter().map(|spawn| spawn.1).collect::<Vec<_>>(),
                expected
            );
            assert_eq!(plan.referenced_entries, expected.into_iter().collect());
            let links = if slots.starts_with("10") {
                vec![(world_guid(10, 1), -4)]
            } else {
                vec![]
            };
            assert!(plan.membership_rows.is_empty());
            assert_eq!(plan.event_links, links);
        }
    }

    #[test]
    fn a_pool_takes_the_first_positive_event_of_its_lowest_member() {
        let members = BTreeMap::from([(3, 0), (5, 0), (8, 0)]);
        let events = BTreeMap::from([
            (3, BTreeSet::from([-2])),
            (5, BTreeSet::from([12, 4])),
            (8, BTreeSet::from([1])),
        ]);
        assert_eq!(pool_event(&members, &events), Some(4));
        assert_eq!(pool_event(&BTreeMap::from([(3, 0)]), &events), None);
    }

    #[test]
    fn unrepresentable_vmangos_nested_pool_is_retained_but_inactive() {
        let source = vmangos_source();
        let connection = source.fixture_connection();
        connection.execute_batch("INSERT INTO pool_template VALUES (1,1,0,10),(2,2,0,10); INSERT INTO pool_pool VALUES (2,1,0); INSERT INTO pool_creature VALUES (1,2,0,0,10);").unwrap();
        let plan = collect(&source, &full_scope()).unwrap();
        assert_eq!(plan.spawns.len(), 1);
        assert_eq!(plan.unsupported_pools, [1]);
        assert_eq!(plan.conditional_spawns, 1);
        assert_eq!(
            crate::load::texts(&plan.definition_rows),
            ["population_id=8589934593,max_count=1,world_state_condition=4294967295,world_state_expression=0,flags=0,entries='',is_pool=true"]
        );
    }

    /// The `creatures` family's population loads of the fixture: the cleared selections, one
    /// population and its member.
    pub(crate) fn sample_loads() -> Vec<crate::load::TableLoad> {
        collect(&vmangos_source(), &full_scope()).unwrap().loads()
    }
}
