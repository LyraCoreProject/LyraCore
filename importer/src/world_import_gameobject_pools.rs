// vmangos `PoolManager::LoadFromDB` for GameObjects; read docs/schema.md#gameobject-pools first.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{bail, Result};

use super::GoPlacement;
use crate::creature_population::{chance_bp, pool_limits, pool_parents};
use crate::dump::{parse_table, TableRows};
use crate::load::{Row, TableLoad};

use lyracore_shared::guid::imported_gameobject_point_id as point_id;

/// The guid the Module gives a pooled placement's open-world object.
pub(super) fn point_guid(db_guid: u32) -> u64 {
    lyracore_shared::guid::gameobject_pool_point(point_id(db_guid))
}

// One `arm_pools` call brings up at most this many objects, as one static spawn batch loads.
const ROLL_BATCH_OBJECTS: u64 = 250;

pub(super) struct GameobjectPools {
    owned: HashSet<u32>,
    // The top-level pool of each owned placement whose pool spawns.
    roots: BTreeMap<u32, u64>,
    pool_rows: Vec<Row>,
    member_rows: Vec<Row>,
    link_rows: Vec<Row>,
    /// `arm_pools` payloads: top-level pool ids, grouped by the objects they can bring up.
    pub(super) roll_batches: Vec<String>,
}

impl GameobjectPools {
    /// Whether a pool owns the placement, so it is no static spawn.
    pub(super) fn owns(&self, db_guid: u32) -> bool {
        self.owned.contains(&db_guid)
    }

    /// The top-level pool that rolls an owned placement; `None` when its pool never spawns.
    pub(super) fn root_of(&self, db_guid: u32) -> Option<u64> {
        self.roots.get(&db_guid).copied()
    }

    pub(super) fn loads(&self) -> Vec<TableLoad> {
        let load = |table, rows: &Vec<Row>| {
            TableLoad::new(
                lyracore_package_delta::GAMEOBJECT_FAMILY,
                table,
                rows.clone(),
            )
        };
        vec![
            load("game_gameobject_pool", &self.pool_rows),
            load("game_gameobject_pool_member", &self.member_rows),
            load("game_gameobject_pool_link", &self.link_rows),
        ]
    }
}

fn pool_link(pool: u64, parent: u64, weight: u32, map: i64, chance: u32, miss: u32) -> Row {
    Row::new()
        .with("pool_id", pool)
        .with("parent_pool_id", parent)
        .with("weight", weight)
        .with("map_id", map)
        .with("chance_bp", chance)
        .with("member_miss_bp", miss)
}

/// Roll weights for one pool's members or child pools, in source order, as vmangos
/// `PoolGroup::RollOne` reads their chances; docs/schema.md#gameobject-pools gives the rule.
pub(super) fn pool_weights(limit: u32, chances_bp: &[u32]) -> Vec<u32> {
    const WHOLE_BP: u32 = 10_000;
    if limit != 1 || chances_bp.iter().all(|&chance| chance == 0) {
        return vec![1; chances_bp.len()];
    }
    let equal = chances_bp.iter().filter(|&&chance| chance == 0).count();
    let scale = u32::try_from(equal.max(1)).unwrap_or(u32::MAX);
    let mut reached = 0u32;
    let shares: Vec<Option<u32>> = chances_bp
        .iter()
        .map(|&chance| {
            (chance != 0).then(|| {
                let next = reached.saturating_add(chance).min(WHOLE_BP);
                let share = next - reached;
                reached = next;
                share
            })
        })
        .collect();
    let rest = WHOLE_BP - reached;
    shares
        .into_iter()
        .map(|share| share.map_or(rest, |share| share.saturating_mul(scale)))
        .collect()
}

/// vmangos `CheckPool`: a top-level limit-1 group of only chanced entries must fill a whole roll.
fn top_level_pool_spawns(limit: u32, groups: [&[u32]; 2]) -> bool {
    limit != 1
        || groups.iter().all(|chances| {
            chances.is_empty() || chances.contains(&0) || chances.iter().sum::<u32>() == 10_000
        })
}

/// The most objects a pool can bring up: its limit's worth of members or child pools.
fn roll_bound(
    pool: u64,
    limits: &BTreeMap<u64, u32>,
    children: &BTreeMap<u64, Vec<(u64, u32)>>,
    member_count: &BTreeMap<u64, usize>,
) -> u64 {
    let kids = children.get(&pool).map_or(&[][..], Vec::as_slice);
    let entries = kids.len() + member_count.get(&pool).copied().unwrap_or(0);
    let slots = u64::from(limits.get(&pool).copied().unwrap_or(0)).min(entries as u64);
    let widest_child = kids
        .iter()
        .map(|&(child, _)| roll_bound(child, limits, children, member_count))
        .max()
        .unwrap_or(1);
    slots * widest_child.max(1)
}

/// `arm_pools` payloads from (top-level pool, objects it can bring up), `ROLL_BATCH_OBJECTS` each.
pub(super) fn group_rolls(roots: impl IntoIterator<Item = (u64, u64)>) -> Vec<String> {
    let mut batches = Vec::new();
    let mut batch: Vec<String> = Vec::new();
    let mut batch_objects = 0;
    for (root, objects) in roots {
        if !batch.is_empty() && batch_objects + objects > ROLL_BATCH_OBJECTS {
            batches.push(batch.join(";"));
            batch.clear();
            batch_objects = 0;
        }
        batch.push(root.to_string());
        batch_objects += objects;
    }
    if !batch.is_empty() {
        batches.push(batch.join(";"));
    }
    batches
}

/// The source pools that own placements; one under a pool that never spawns writes no row.
pub(super) fn collect(
    dump: &(impl TableRows + ?Sized),
    placements: &[GoPlacement],
) -> Result<GameobjectPools> {
    let limits = pool_limits(dump)?;
    let parents = pool_parents(dump)?;
    let spawnable = |pool: u64| limits.get(&pool).is_some_and(|&limit| limit != 0);
    let by_guid: BTreeMap<u32, &GoPlacement> = placements
        .iter()
        .filter(|placement| !placement.load_only)
        .map(|placement| (placement.db_guid, placement))
        .collect();
    let membership = pool_membership(dump, &by_guid, spawnable)?;

    let mut root_of: BTreeMap<u64, u64> = BTreeMap::new();
    let mut root_maps: BTreeMap<u64, i64> = BTreeMap::new();
    let mut pool_members: BTreeMap<u64, Vec<(u32, u32)>> = BTreeMap::new();
    let mut never_spawn = 0usize;
    for (&guid, &(pool, chance)) in &membership {
        let mut chain = vec![pool];
        let mut id = pool;
        while let Some(&(parent, _)) = parents.get(&id) {
            if chain.contains(&parent) {
                bail!("cyclic GameObject pool {parent}");
            }
            chain.push(parent);
            id = parent;
        }
        if !chain.iter().all(|&link| spawnable(link)) {
            never_spawn += 1;
            continue;
        }
        let state = by_guid[&guid].initial_state;
        if state != 0 {
            bail!("gameobject {guid}: a pooled placement starts in state {state}, not ready");
        }
        let map = by_guid[&guid].map;
        root_maps
            .entry(id)
            .and_modify(|root_map| *root_map = (*root_map).min(map))
            .or_insert(map);
        for link in chain {
            root_of.insert(link, id);
        }
        pool_members.entry(pool).or_default().push((guid, chance));
    }

    // A selected child consumes a slot even when it has no placement in this import.
    let mut branches: BTreeMap<u64, Vec<(u64, u32)>> = BTreeMap::new();
    for (&child, &(parent, chance)) in &parents {
        branches.entry(parent).or_default().push((child, chance));
    }
    let mut children = BTreeMap::new();
    let mut pending: Vec<_> = root_of
        .keys()
        .copied()
        .filter(|id| root_of[id] == *id)
        .collect();
    while let Some(parent) = pending.pop() {
        if let Some(kids) = branches.remove(&parent) {
            for &(child, _) in &kids {
                root_of.insert(child, root_of[&parent]);
                pending.push(child);
            }
            children.insert(parent, kids);
        }
    }
    let member_chances = |pool: u64| -> Vec<u32> {
        pool_members.get(&pool).map_or_else(Vec::new, |members| {
            members.iter().map(|&(_, chance)| chance).collect()
        })
    };
    let child_chances = |pool: u64| -> Vec<u32> {
        children.get(&pool).map_or_else(Vec::new, |kids| {
            kids.iter().map(|&(_, chance)| chance).collect()
        })
    };
    let silent_roots: BTreeSet<u64> = root_of
        .values()
        .copied()
        .filter(|&root| {
            !top_level_pool_spawns(limits[&root], [&member_chances(root), &child_chances(root)])
        })
        .collect();
    for (pool, members) in &pool_members {
        if silent_roots.contains(&root_of[pool]) {
            never_spawn += members.len();
        }
    }
    root_of.retain(|_, root| !silent_roots.contains(root));
    pool_members.retain(|pool, _| root_of.contains_key(pool));
    children.retain(|parent, _| root_of.contains_key(parent));

    let mut pool_rows = Vec::new();
    let mut link_rows = Vec::new();
    for (&pool, &root) in &root_of {
        pool_rows.push(
            Row::new()
                .with("pool_id", pool)
                .with("max_active", limits.get(&pool).copied().unwrap_or(0))
                .with("in_place", false),
        );
        if pool == root {
            link_rows.push(pool_link(pool, 0, 0, root_maps[&root], 0, 0));
        }
    }
    for (&parent, kids) in &children {
        let chances: Vec<u32> = kids.iter().map(|&(_, chance)| chance).collect();
        for (&(child, chance), weight) in kids.iter().zip(pool_weights(
            limits.get(&parent).copied().unwrap_or(0),
            &chances,
        )) {
            let miss = if limits.get(&child) == Some(&1) {
                pool_members
                    .get(&child)
                    .filter(|members| members.iter().all(|&(_, chance)| chance > 0))
                    .map_or(0, |members| {
                        10_000u32.saturating_sub(members.iter().map(|&(_, chance)| chance).sum())
                    })
            } else {
                0
            };
            link_rows.push(pool_link(
                child,
                parent,
                weight,
                root_maps[&root_of[&child]],
                chance,
                miss,
            ));
        }
    }
    let mut member_rows = Vec::new();
    for (&pool, members) in &pool_members {
        let chances: Vec<u32> = members.iter().map(|&(_, chance)| chance).collect();
        for (&(guid, _), weight) in members.iter().zip(pool_weights(limits[&pool], &chances)) {
            let placement = by_guid[&guid];
            let [x, y, z, o] = placement.position;
            let [rot0, rot1, rot2, rot3] = placement.rotation;
            let (respawn_min, respawn_max) = placement.respawn;
            member_rows.push(
                placement.with_flags(
                    Row::new()
                        .with("point_id", point_id(guid))
                        .with("pool_id", pool)
                        .with("template_entry", placement.entry)
                        .with("map_id", placement.map)
                        .with("x", x)
                        .with("y", y)
                        .with("z", z)
                        .with("orientation", o)
                        .with("weight", weight)
                        .with("rotation_0", rot0)
                        .with("rotation_1", rot1)
                        .with("rotation_2", rot2)
                        .with("rotation_3", rot3)
                        .with("respawn_min_secs", respawn_min)
                        .with("respawn_max_secs", respawn_max)
                        .with("animation_progress", placement.animation_progress),
                ),
            );
        }
    }
    let roots: BTreeSet<u64> = root_of.values().copied().collect();
    let member_count: BTreeMap<u64, usize> = pool_members
        .iter()
        .map(|(&pool, members)| (pool, members.len()))
        .collect();
    let roll_batches = group_rolls(
        roots
            .iter()
            .map(|&root| (root, roll_bound(root, &limits, &children, &member_count))),
    );
    eprintln!(
        "gameobject pools: {} top-level and {} nested pools hold {} placements, rolled in {} \
         batches; {never_spawn} placements belong to a pool that never spawns",
        roots.len(),
        root_of.len() - roots.len(),
        member_rows.len(),
        roll_batches.len()
    );
    let roots = membership
        .iter()
        .filter_map(|(&guid, &(pool, _))| root_of.get(&pool).map(|&root| (guid, root)))
        .collect();
    Ok(GameobjectPools {
        owned: membership.keys().copied().collect(),
        roots,
        pool_rows,
        member_rows,
        link_rows,
        roll_batches,
    })
}

fn pool_membership(
    dump: &(impl TableRows + ?Sized),
    by_guid: &BTreeMap<u32, &GoPlacement>,
    spawnable: impl Fn(u64) -> bool,
) -> Result<BTreeMap<u32, (u64, u32)>> {
    let mut by_entry: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
    for placement in by_guid.values() {
        by_entry
            .entry(placement.entry)
            .or_default()
            .push(placement.db_guid);
    }

    // A guid in both tables keeps its `pool_gameobject` pool; vmangos skips the second listing.
    let mut membership: BTreeMap<u32, (u64, u32)> = BTreeMap::new();
    for row in parse_table(dump, "pool_gameobject")?.iter() {
        let guid: u32 = row.number("guid")?;
        let pool: u64 = row.number("pool_entry")?;
        let chance = chance_bp(row, "chance", "pool_gameobject")?;
        if by_guid.contains_key(&guid) && spawnable(pool) {
            membership.entry(guid).or_insert((pool, chance));
        }
    }
    for row in parse_table(dump, "pool_gameobject_template")?.iter() {
        let entry: u64 = row.number("id")?;
        let pool: u64 = row.number("pool_entry")?;
        let chance = chance_bp(row, "chance", "pool_gameobject_template")?;
        if !spawnable(pool) {
            continue;
        }
        for &guid in by_entry.get(&entry).into_iter().flatten() {
            membership.entry(guid).or_insert((pool, chance));
        }
    }
    Ok(membership)
}
