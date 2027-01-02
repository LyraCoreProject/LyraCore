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
    pub(crate) event_spawns: usize,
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
    root: u64,
    parent: u64,
    chance: u32,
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

fn population_id(pool: u64) -> u64 {
    (2_u64 << 32) + pool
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
) -> Result<()> {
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
        // One population per pool. Keep even empty children of a retained root: winning
        // a child spends one parent slot regardless of how many creatures it produces.
        let mut pending = vec![(root, 0, 0)];
        let mut members = BTreeMap::new();
        while let Some((id, parent, chance)) = pending.pop() {
            let pool = pools
                .get(&id)
                .with_context(|| format!("missing pool_template {id}"))?;
            if pool.limit == 0 {
                bail!("creature pool {id}: zero limit is unsupported");
            }
            if id == root && pool.limit == 1 {
                for chances in [
                    pool.members.values().copied().collect::<Vec<_>>(),
                    pool.children.iter().map(|&(_, chance)| chance).collect(),
                ] {
                    if !chances.is_empty()
                        && !chances.contains(&0)
                        && chances.iter().sum::<u32>() != 10_000
                    {
                        bail!("creature pool {root}: explicit chances must sum to 100 percent");
                    }
                }
            }
            let group = Group {
                max_count: pool.limit,
                root: population_id(root),
                parent,
                chance,
            };
            if groups.insert(population_id(id), group).is_some() {
                bail!("population id collision for pool {id}");
            }
            for (&guid, &chance) in &pool.members {
                memberships.insert(guid, (population_id(id), chance));
                members.insert(guid, chance);
            }
            pending.extend(
                pool.children
                    .iter()
                    .map(|&(child, chance)| (child, population_id(id), chance)),
            );
        }
        if members
            .keys()
            .map(|guid| maps[guid])
            .collect::<BTreeSet<_>>()
            .len()
            != 1
        {
            bail!("creature pool {root} spans several maps");
        }
        if let Some(event) = pool_event(&members, events) {
            for guid in members.into_keys() {
                let linked = events.entry(guid).or_default();
                linked.retain(|&event| event < 0);
                linked.insert(event);
            }
        }
    }
    Ok(())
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

pub(crate) fn valid_events(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<BTreeSet<u32>> {
    let mut events = BTreeSet::new();
    for row in parse_table(dump, "game_event")?.iter() {
        let entry = row.number::<u32>("entry")?;
        if entry != 0 && row.number::<u32>("length")? > 0 {
            events.insert(entry);
        }
    }
    Ok(events)
}

pub(crate) fn collect(
    dump: &(impl crate::dump::TableRows + ?Sized),
    scope: &WorldImportScope,
) -> Result<PopulationPlan> {
    collect_with_loads(dump, scope, &HashSet::new())
}

/// Disabled placements referenced by LoadCreatureSpawn are still map data.
pub(crate) fn script_loads(dump: &impl crate::dump::TableRows) -> Result<HashSet<u64>> {
    use lyracore_shared::eventai::ScriptTable;
    let mut loads = HashSet::new();
    // instance_ruins_of_ahnqiraj::Update calls LoadCreatureSpawnWithGroup
    // after Kurinnaxx dies. The squad keeps DISABLED until that call.
    let mut grouped = HashSet::from([301311_u64]);
    for table in ScriptTable::ALL
        .into_iter()
        .map(ScriptTable::source_table)
        .chain(["creature_ai_scripts"])
    {
        for row in dump
            .columns(table, &["command", "datalong", "datalong2"])?
            .iter()
        {
            if row.number::<u32>("command")? == 91 {
                let guid = row.number::<u64>("datalong")?;
                loads.insert(guid);
                if row.number::<u32>("datalong2")? != 0 {
                    grouped.insert(guid);
                }
            }
        }
    }
    let groups = dump.columns("creature_groups", &["leader_guid", "member_guid"])?;
    let mut leaders = grouped.clone();
    for row in groups.iter() {
        if grouped.contains(&row.number::<u64>("member_guid")?) {
            leaders.insert(row.number::<u64>("leader_guid")?);
        }
    }
    for row in groups.iter() {
        if leaders.contains(&row.number::<u64>("leader_guid")?) {
            loads.insert(row.number("member_guid")?);
        }
    }
    loads.extend(leaders);
    Ok(loads)
}

pub(crate) fn collect_with_loads(
    dump: &(impl crate::dump::TableRows + ?Sized),
    scope: &WorldImportScope,
    loads: &HashSet<u64>,
) -> Result<PopulationPlan> {
    let mut groups = BTreeMap::new();
    let mut memberships = BTreeMap::new();
    let choices = source_choices(dump)?;
    let mut events: BTreeMap<u64, BTreeSet<i32>> = BTreeMap::new();
    let links = parse_table(dump, "game_event_creature")?;
    let valid = if links.is_empty() {
        BTreeSet::new()
    } else {
        valid_events(dump)?
    };
    for row in links.iter() {
        let guid = number(row, "guid", "game_event_creature")?;
        let event: i32 = number(row, "event", "game_event_creature")?;
        if !valid.contains(&event.unsigned_abs()) {
            continue;
        }
        events.entry(guid).or_default().insert(event);
    }
    add_pools(dump, &mut groups, &mut memberships, &mut events)?;
    // The group rolls all its positions together, independently in each Instance.
    // Keep its id separate from standalone choices (1) and pools (2).
    let mut limits = BTreeMap::<u64, Vec<String>>::new();
    for row in dump.rows("creature_groups_entry_limit")?.iter() {
        let leader = row.number::<u64>("leader_guid")?;
        let entry = row.number::<u32>("creature_id")?;
        let min = row.number::<u32>("min_count")?;
        let max = row.number::<u32>("max_count")?;
        if entry == 0 || max == 0 || min > max {
            bail!("invalid creature group limit for leader {leader}, entry {entry}");
        }
        // The leader rolls with the group even when there is no self-membership row.
        let id = (3_u64 << 32) + leader;
        let entries = limits.entry(id).or_default();
        if entries.is_empty() && memberships.insert(leader, (id, 0)).is_some() {
            bail!("creature {leader} belongs to multiple populations");
        }
        entries.push(format!("{entry},{min},{max},0"));
    }
    if !limits.is_empty() {
        for row in dump.rows("creature_groups")?.iter() {
            let leader = row.number::<u64>("leader_guid")?;
            let id = (3_u64 << 32) + leader;
            if limits.contains_key(&id) {
                let guid = row.number::<u64>("member_guid")?;
                if guid != leader && memberships.insert(guid, (id, 0)).is_some() {
                    bail!("creature {guid} belongs to multiple populations");
                }
            }
        }
    }
    let templates: BTreeSet<u32> = parse_table(dump, "creature_template")?
        .iter()
        .map(|row| number(row, "entry", "creature_template"))
        .collect::<Result<_>>()?;
    let mut plan = PopulationPlan {
        spawns: Vec::new(),
        definition_rows: Vec::new(),
        membership_rows: Vec::new(),
        referenced_entries: HashSet::new(),
        event_spawns: 0,
        event_links: Vec::new(),
    };
    let mut used_groups = BTreeSet::new();
    let mut seen_guids = BTreeSet::new();
    for row in parse_table(dump, "creature")?.iter() {
        if row.number::<u32>("id")? == 0
            || (row.number::<u32>("spawn_flags")? & 2 != 0
                && !loads.contains(&row.number::<u64>("guid")?))
        {
            continue;
        }
        let map: i64 = number(row, cr::MAP, "creature")?;
        let x: f64 = number(row, cr::X, "creature")?;
        let y: f64 = number(row, cr::Y, "creature")?;
        let z: f64 = number(row, cr::Z, "creature")?;
        let entry: u64 = number(row, cr::ID, "creature")?;
        if !(creature_row_kept_in_scope(scope, map, x, y, z, entry)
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
        let direct_choices = choices.get(&guid);
        let referenced =
            std::iter::once(entry as u32).chain(direct_choices.into_iter().flatten().copied());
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
        used_groups.insert(group.map_or(population_id, |g| g.root));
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
                .with("entry", entry)
                .with("choices", choices)
                .with("chance_bp", chance)
                .with("event_ids", ""),
        );
    }
    let retained: Vec<_> = groups
        .iter()
        .filter_map(|(&id, group)| used_groups.contains(&group.root).then_some(id))
        .collect();
    used_groups.extend(retained);
    for id in used_groups {
        let group = groups.get(&id);
        let entries = limits
            .get(&id)
            .map(|rows| rows.join(";"))
            .unwrap_or_default();
        let default_count = u32::from(entries.is_empty());
        plan.definition_rows.push(
            crate::load::Row::new()
                .with("population_id", id)
                .with("max_count", group.map_or(default_count, |g| g.max_count))
                .with("world_state_condition", 0u32)
                .with("world_state_expression", 0u32)
                .with("flags", 0u32)
                .with("entries", entries)
                .with("is_pool", group.is_some())
                .with("parent_id", group.map_or(0, |g| g.parent))
                .with("chance_bp", group.map_or(0, |g| g.chance)),
        );
    }
    eprintln!("creature populations: {} source positions retained, {} groups or random/event slots; {} positions have positive game-event membership", plan.spawns.len(), plan.definition_rows.len(), plan.event_spawns);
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

    #[test]
    fn only_defined_nonzero_duration_events_gate_spawns_even_outside_the_patch() {
        let source = vmangos_source();
        source
            .fixture_connection()
            .execute_batch("INSERT INTO game_event_creature VALUES (1,5),(1,6),(1,-6)")
            .unwrap();
        let plan = collect(&source, &full_scope()).unwrap();
        assert_eq!(plan.event_links, [(world_guid(10, 1), -4)]);
    }

    fn vmangos_source() -> crate::world_source::WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_template (entry INTEGER, patch INTEGER, PRIMARY KEY(entry,patch));
            INSERT INTO creature_template VALUES (10,10),(20,10);
            CREATE TABLE creature (guid INTEGER PRIMARY KEY, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, map INTEGER, position_x REAL, position_y REAL, position_z REAL, orientation REAL, movement_type INTEGER, spawntimesecsmin INTEGER, spawn_flags INTEGER, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (1,10,20,0,0,0,0,1,2,3,0,0,60,0,0,10),(2,10,0,0,0,0,0,1,2,3,0,0,60,2,0,10),(3,20,0,0,0,0,0,1,2,3,0,0,60,0,0,9);
            CREATE TABLE creature_groups_entry_limit (leader_guid INTEGER, creature_id INTEGER, min_count INTEGER, max_count INTEGER);
            CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER);
            CREATE TABLE game_event (entry INTEGER, length INTEGER, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO game_event VALUES (4,10,0,9),(5,0,0,10);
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
    fn limited_group_members_share_a_population_and_keep_their_choices() {
        let source = vmangos_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature SET spawn_flags=0, id2=20 WHERE guid=2;
             INSERT INTO creature_groups VALUES (1,1),(1,2);
             INSERT INTO creature_groups_entry_limit VALUES (1,10,1,1);",
            )
            .unwrap();
        let plan = collect(&source, &full_scope()).unwrap();
        assert_eq!(
            crate::load::texts(&plan.definition_rows),
            ["population_id=12884901889,max_count=0,world_state_condition=0,world_state_expression=0,flags=0,entries='10,1,1,0',is_pool=false,parent_id=0,chance_bp=0"]
        );
        assert_eq!(plan.membership_rows.len(), 2);
        for row in crate::load::texts(&plan.membership_rows) {
            assert!(row.contains("population_id=12884901889,entry=10,choices='10,20'"));
        }
        // The leader can be implicit, with only the other members in creature_groups.
        source
            .fixture_connection()
            .execute(
                "DELETE FROM creature_groups WHERE member_guid=leader_guid",
                [],
            )
            .unwrap();
        let implicit = collect(&source, &full_scope()).unwrap();
        assert_eq!(
            crate::load::texts(&implicit.membership_rows),
            crate::load::texts(&plan.membership_rows)
        );
    }

    #[test]
    fn andorovs_native_load_keeps_the_disabled_formation_together() {
        let source = vmangos_source();
        source
            .fixture_connection()
            .execute_batch(
                "INSERT INTO creature_groups VALUES (301311,301311),(301311,301312),
                (301311,301313),(301311,301314),(301311,301315),(8,9);",
            )
            .unwrap();
        use lyracore_shared::eventai::ScriptTable;
        for table in ScriptTable::ALL
            .into_iter()
            .map(ScriptTable::source_table)
            .chain(["creature_ai_scripts"])
        {
            source
                .fixture_connection()
                .execute_batch(&format!(
                    "CREATE TABLE {table} (command INTEGER, datalong INTEGER, datalong2 INTEGER);"
                ))
                .unwrap();
        }
        let loads = script_loads(&source).unwrap();
        assert_eq!(loads, (301311..=301315).collect());
    }

    #[test]
    fn a_disabled_creature_is_retained_only_when_a_script_can_load_it() {
        let source = vmangos_source();
        let plan = collect_with_loads(&source, &full_scope(), &HashSet::from([2])).unwrap();
        assert_eq!(
            plan.spawns.iter().map(|row| row.0).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(collect(&source, &full_scope()).unwrap().spawns.len(), 1);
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
    fn nested_creature_pools_keep_parent_chances_and_independent_limits() {
        let source = vmangos_source();
        let connection = source.fixture_connection();
        connection.execute_batch("INSERT INTO pool_template VALUES (1,1,0,10),(2,2,0,10); INSERT INTO pool_pool VALUES (2,1,100); INSERT INTO pool_creature VALUES (1,2,0,0,10);").unwrap();
        let plan = collect(&source, &full_scope()).unwrap();
        assert_eq!(plan.spawns.len(), 1);
        assert!(crate::load::texts(&plan.membership_rows)[0].contains("population_id=8589934594,"));
        assert_eq!(
            crate::load::texts(&plan.definition_rows),
            ["population_id=8589934593,max_count=1,world_state_condition=0,world_state_expression=0,flags=0,entries='',is_pool=true,parent_id=0,chance_bp=0",
             "population_id=8589934594,max_count=2,world_state_condition=0,world_state_expression=0,flags=0,entries='',is_pool=true,parent_id=8589934593,chance_bp=10000"]
        );
    }

    /// The `creatures` family's population loads of the fixture: the cleared selections, one
    /// population and its member.
    pub(crate) fn sample_loads() -> Vec<crate::load::TableLoad> {
        collect(&vmangos_source(), &full_scope()).unwrap().loads()
    }
}
