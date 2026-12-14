use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::{log, table, ReducerContext, SpacetimeType, Table, Timestamp};

use crate::{game_creature_spawn, game_creature_template, game_world_entity, CreatureSpawn};

// Creature guid lows below these bits belong to authored, Operator, Package and wave spawns.
// Bit 23 holds Instance copies; respawning copies still reserve their sequence.
pub(crate) const INSTANCE_POP_LOW_BAND: u64 = 0x80_0000;
// Bit 22 holds EventAI summons.
pub(crate) const SUMMON_LOW_BAND: u64 = 0x40_0000;

/// The low after the highest of `lows` outside the Instance copy and summon bands.
pub(crate) fn next_spawn_low(lows: impl Iterator<Item = u64>) -> u64 {
    lows.filter(|low| low & (INSTANCE_POP_LOW_BAND | SUMMON_LOW_BAND) == 0)
        .max()
        .unwrap_or(0)
        + 1
}

#[table(accessor = game_creature_population, index(accessor = by_parent, btree(columns = [parent_id])))]
pub struct CreaturePopulation {
    #[primary_key]
    pub population_id: u64,
    pub max_count: u32,
    pub world_state_condition: u32,
    pub world_state_expression: u32,
    pub flags: u32,
    pub entries: String,
    #[default(false)]
    pub is_pool: bool,
    #[default(0u64)]
    pub parent_id: u64,
    #[default(0u32)]
    pub chance_bp: u32,
}

#[table(accessor = game_creature_population_member, index(accessor = by_population, btree(columns = [population_id])))]
#[derive(Clone)]
pub struct CreaturePopulationMember {
    #[primary_key]
    pub source_guid: u64,
    pub population_id: u64,
    pub entry: u32,
    pub choices: String,
    pub chance_bp: u32,
    // Signed vmangos events; read only until Game Event Links exist, see `entry_for_spawn`.
    pub event_ids: String,
}

#[derive(Clone, SpacetimeType)]
pub struct PopulationAssignment {
    pub source_guid: u64,
    pub entry: u32,
}

#[table(
    accessor = game_creature_population_selection,
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_population, btree(columns = [population_id]))
)]
pub struct CreaturePopulationSelection {
    #[primary_key]
    pub id: String,
    pub population_id: u64,
    pub instance_id: u64,
    pub assignments: Vec<PopulationAssignment>,
}

crate::outside_table_catalog!(
    game_creature_population,
    game_creature_population_member,
    game_creature_population_selection
);

#[derive(Clone)]
struct EntryChoice {
    entry: u32,
    minimum: u32,
    maximum: u32,
    chance: u32,
}

struct Member {
    guid: u64,
    entry: u32,
    choices: Vec<u32>,
    chance_bp: u32,
    kept_out: bool,
}

fn numbers<T: std::str::FromStr>(text: &str) -> Result<Vec<T>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|field| {
            field
                .parse()
                .map_err(|_| format!("invalid population number {field:?}"))
        })
        .collect()
}

fn decode_entries(text: &str) -> Result<Vec<EntryChoice>, String> {
    text.split(';')
        .filter(|row| !row.is_empty())
        .map(|row| {
            let values = numbers::<u32>(row)?;
            let [entry, minimum, maximum, chance] = values.as_slice() else {
                return Err(format!("population entry needs four fields: {row}"));
            };
            if *entry == 0 || *chance > 100 || (*maximum != 0 && minimum > maximum) {
                return Err(format!("invalid population entry {row}"));
            }
            Ok(EntryChoice {
                entry: *entry,
                minimum: *minimum,
                maximum: *maximum,
                chance: *chance,
            })
        })
        .collect()
}

/// `honour_event_ids` keeps a member with a positive event out, as before Game Event Links.
fn decode_member(
    member: &CreaturePopulationMember,
    honour_event_ids: bool,
) -> Result<Member, String> {
    let choices = numbers::<u32>(&member.choices)?;
    let events = numbers::<i32>(&member.event_ids)?;
    if member.chance_bp > 10_000 || choices.contains(&0) || events.contains(&0) {
        return Err(format!("invalid population member {}", member.source_guid));
    }
    Ok(Member {
        guid: member.source_guid,
        entry: member.entry,
        choices,
        chance_bp: member.chance_bp,
        kept_out: honour_event_ids && events.iter().any(|event| *event > 0),
    })
}

/// Whether the member's `event_ids` name a positive event, which kept it out of selections.
fn held_out_by_event_ids(member: &CreaturePopulationMember) -> bool {
    numbers::<i32>(&member.event_ids).is_ok_and(|events| events.iter().any(|&event| event > 0))
}

/// Drops the selections of a population made while `event_ids` kept its event members out, and
/// clears those ids, so the population rolls again once now that Game Event Links decide.
fn forget_event_id_selections(ctx: &ReducerContext, population_id: u64, root_id: u64) {
    let selections = ctx.db.game_creature_population_selection();
    let stale: Vec<String> = selections
        .by_population()
        .filter(root_id)
        .map(|selection| selection.id)
        .collect();
    for id in stale {
        selections.id().delete(id);
    }
    let members = ctx.db.game_creature_population_member();
    let marked: Vec<CreaturePopulationMember> = members
        .by_population()
        .filter(population_id)
        .filter(|member| !member.event_ids.is_empty())
        .collect();
    for mut member in marked {
        member.event_ids.clear();
        members.source_guid().update(member);
    }
}

pub(crate) fn check_definitions(ctx: &ReducerContext) -> Result<(), String> {
    let templates = ctx.db.game_creature_template();
    let populations = ctx.db.game_creature_population();
    for population in populations.iter() {
        if population.chance_bp > 10_000
            || (population.parent_id != 0
                && (!population.is_pool
                    || root_population(ctx, population.population_id)
                        .is_none_or(|root| !root.is_pool)))
        {
            return Err(format!(
                "population {}: invalid pool link",
                population.population_id
            ));
        }
        let entries = decode_entries(&population.entries)?;
        let mut seen = BTreeSet::new();
        let chance_sum: u32 = entries.iter().map(|entry| entry.chance).sum();
        if chance_sum > 100 {
            return Err(format!(
                "population {}: entry chance sum exceeds 100",
                population.population_id
            ));
        }
        for entry in entries {
            if !seen.insert(entry.entry) || templates.entry().find(entry.entry).is_none() {
                return Err(format!(
                    "population {}: duplicate or missing creature entry {}",
                    population.population_id, entry.entry
                ));
            }
        }
    }
    for member in ctx.db.game_creature_population_member().iter() {
        let source = decode_member(&member, true)?;
        let Some(population) = populations.population_id().find(member.population_id) else {
            return Err(format!(
                "population member {} references missing group {}",
                member.source_guid, member.population_id
            ));
        };
        let entries = decode_entries(&population.entries)?;
        if source.entry == 0
            && source.choices.is_empty()
            && entries.is_empty()
            && population.world_state_condition == 0
            && population.world_state_expression == 0
        {
            return Err(format!(
                "population member {} has no creature entry",
                source.guid
            ));
        }
        for entry in source
            .choices
            .iter()
            .copied()
            .chain((source.entry != 0).then_some(source.entry))
        {
            if templates.entry().find(entry).is_none() {
                return Err(format!(
                    "population member {} references missing creature entry {entry}",
                    source.guid
                ));
            }
        }
    }
    Ok(())
}

fn choose_index(len: usize, draw: &mut impl FnMut() -> u64) -> usize {
    (draw() % len as u64) as usize
}

/// One roll for a place of a pool with `limit` places (vmangos `PoolGroup::RollOne`). A one-place
/// pool takes its chanced members' shares off one roll and picks evenly among the others only when
/// none of them wins. A kept-out member never wins, but its share still counts, so a roll can miss
/// and leave the place empty until the next one.
fn roll_one<'a>(
    limit: u32,
    members: &'a [Member],
    draw: &mut impl FnMut() -> u64,
) -> Option<&'a Member> {
    crate::pool::roll_one(limit, members, |m| m.chance_bp, |m| !m.kept_out, draw)
}

fn assignment(member: &Member, draw: &mut impl FnMut() -> u64) -> PopulationAssignment {
    PopulationAssignment {
        source_guid: member.guid,
        entry: if member.choices.is_empty() {
            member.entry
        } else {
            member.choices[choose_index(member.choices.len(), draw)]
        },
    }
}

fn select_pool(
    limit: u32,
    members: &[Member],
    draw: &mut impl FnMut() -> u64,
) -> Vec<PopulationAssignment> {
    select_pool_slots(limit, limit, members, draw)
}

fn select_pool_slots(
    limit: u32,
    slots: u32,
    members: &[Member],
    draw: &mut impl FnMut() -> u64,
) -> Vec<PopulationAssignment> {
    let chosen: Vec<&Member> = if limit == 1 {
        roll_one(limit, members, draw).into_iter().collect()
    } else {
        let mut eligible: Vec<&Member> = members.iter().filter(|member| !member.kept_out).collect();
        for index in (1..eligible.len()).rev() {
            let other = choose_index(index + 1, draw);
            eligible.swap(index, other);
        }
        eligible.truncate(slots as usize);
        eligible
    };
    chosen
        .into_iter()
        .map(|member| assignment(member, draw))
        .collect()
}

// CreatureGroup::ChooseCreatureId checks the maximum first. Force a missing
// entry only when the remaining eligible positions cannot spare another roll.
fn limited_choice(
    choices: &[u32],
    remaining: &[&Member],
    entries: &[EntryChoice],
    counts: &BTreeMap<u32, u32>,
    draw: &mut impl FnMut() -> u64,
) -> u32 {
    let mut available = choices.to_vec();
    available.sort_unstable();
    available.dedup();
    available.retain(|&id| {
        let count = counts.get(&id).copied().unwrap_or(0);
        !entries
            .iter()
            .any(|e| e.entry == id && e.maximum != 0 && count >= e.maximum)
    });
    for &id in &available {
        let Some(limit) = entries.iter().find(|e| e.entry == id) else {
            continue;
        };
        let needed = limit
            .minimum
            .saturating_sub(counts.get(&id).copied().unwrap_or(0));
        if needed > 0 {
            let other_slots = remaining.iter().filter(|m| m.choices.contains(&id)).count();
            if other_slots <= needed as usize {
                return id;
            }
        }
    }
    let candidates = if available.is_empty() {
        choices
    } else {
        &available
    };
    candidates[choose_index(candidates.len(), draw)]
}

fn select(
    population: &CreaturePopulation,
    members: &[Member],
    entries: &[EntryChoice],
    mut draw: impl FnMut() -> u64,
) -> Vec<PopulationAssignment> {
    if population.world_state_condition != 0 || population.world_state_expression != 0 {
        return Vec::new();
    }
    if population.is_pool {
        return select_pool(population.max_count, members, &mut draw);
    }
    let mut eligible: Vec<&Member> = members
        .iter()
        .filter(|member| {
            !member.kept_out
                && (member.chance_bp == 0 || draw() % 10_000 < u64::from(member.chance_bp))
        })
        .collect();
    for index in (1..eligible.len()).rev() {
        let other = choose_index(index + 1, &mut draw);
        eligible.swap(index, other);
    }
    if population.max_count > 0 {
        eligible.truncate(population.max_count as usize);
    }
    eligible.sort_by_key(|member| member.entry == 0 && member.choices.is_empty());
    let mut counts = BTreeMap::<u32, u32>::new();
    let mut selected = Vec::new();
    for (index, member) in eligible.iter().enumerate() {
        let entry = if !member.choices.is_empty() && !entries.is_empty() {
            Some(limited_choice(
                &member.choices,
                &eligible[index + 1..],
                entries,
                &counts,
                &mut draw,
            ))
        } else if !member.choices.is_empty() {
            Some(member.choices[choose_index(member.choices.len(), &mut draw)])
        } else if member.entry != 0 {
            Some(member.entry)
        } else {
            let available: Vec<&EntryChoice> = entries
                .iter()
                .filter(|entry| {
                    entry.maximum == 0
                        || counts.get(&entry.entry).copied().unwrap_or(0) < entry.maximum
                })
                .collect();
            let minimum: Vec<&EntryChoice> = available
                .iter()
                .copied()
                .filter(|entry| counts.get(&entry.entry).copied().unwrap_or(0) < entry.minimum)
                .collect();
            if !minimum.is_empty() {
                Some(minimum[choose_index(minimum.len(), &mut draw)].entry)
            } else {
                let mut roll = (draw() % 100 + 1) as u32;
                let explicit = available.iter().find(|entry| {
                    if entry.chance == 0 {
                        return false;
                    }
                    if roll <= entry.chance {
                        return true;
                    }
                    roll -= entry.chance;
                    false
                });
                if let Some(entry) = explicit {
                    Some(entry.entry)
                } else {
                    let equal: Vec<_> =
                        available.iter().filter(|entry| entry.chance == 0).collect();
                    if equal.is_empty() {
                        None
                    } else {
                        Some(equal[choose_index(equal.len(), &mut draw)].entry)
                    }
                }
            }
        };
        if let Some(entry) = entry {
            *counts.entry(entry).or_default() += 1;
            selected.push(PopulationAssignment {
                source_guid: member.guid,
                entry,
            });
        }
    }
    selected
}

/// The population's members, with those a Game Event's absence keeps out of a pool's rolls.
fn rollable_members(
    ctx: &ReducerContext,
    population: &CreaturePopulation,
    honour_event_ids: bool,
) -> Result<Vec<Member>, String> {
    ctx.db
        .game_creature_population_member()
        .by_population()
        .filter(population.population_id)
        .map(|row| {
            let mut member = decode_member(&row, honour_event_ids)?;
            member.kept_out |=
                population.is_pool && crate::game_events::kept_out_of_pools(ctx, member.guid);
            Ok::<_, String>(member)
        })
        .collect()
}

fn selection_id(population_id: u64, instance_id: u64) -> String {
    format!("{population_id}:{instance_id}")
}

// Each Instance caches one selection at the root, shared by every pack member.
fn root_population(ctx: &ReducerContext, id: u64) -> Option<CreaturePopulation> {
    let populations = ctx.db.game_creature_population();
    if id == 0 {
        return None;
    }
    let mut pool = populations.population_id().find(id)?;
    let mut seen = BTreeSet::new();
    while pool.parent_id != 0 {
        if !seen.insert(pool.population_id) {
            return None;
        }
        pool = populations.population_id().find(pool.parent_id)?;
    }
    Some(pool)
}

/// PoolGroup::SpawnObject restores members with a pending respawn before
/// rolling the remaining slots. The copy, if any, owns the chosen entry.
fn pending_place(ctx: &ReducerContext, source: u64, instance: u64) -> Option<PopulationAssignment> {
    let spawns = ctx.db.game_creature_spawn();
    let now = crate::time::now(ctx);
    spawns
        .guid()
        .find(source)
        .into_iter()
        .chain(spawns.by_source_guid().filter(source))
        .find(|spawn| {
            spawn.instance_id == instance
                && spawn.respawn_at > now
                && !crate::time::is_never(ctx, spawn.respawn_at)
        })
        .map(|spawn| PopulationAssignment {
            source_guid: source,
            entry: spawn.entry,
        })
}

fn select_tree(
    ctx: &ReducerContext,
    population: &CreaturePopulation,
    restoring: Option<u64>,
    honour_event_ids: bool,
    draw: &mut impl FnMut() -> u64,
) -> Result<Vec<PopulationAssignment>, String> {
    let entries = decode_entries(&population.entries)?;
    let members = rollable_members(ctx, population, honour_event_ids)?;
    if !population.is_pool
        || population.world_state_condition != 0
        || population.world_state_expression != 0
    {
        return Ok(select(population, &members, &entries, draw));
    }
    let mut children: Vec<_> = ctx
        .db
        .game_creature_population()
        .by_parent()
        .filter(population.population_id)
        .collect();
    if children.is_empty() {
        let limit = population.max_count;
        let Some(instance) = restoring else {
            return Ok(select_pool(limit, &members, draw));
        };
        let mut members = members;
        let mut saved: Vec<_> = members
            .iter()
            .filter(|member| !member.kept_out)
            .filter_map(|member| pending_place(ctx, member.guid, instance))
            .take(limit as usize)
            .collect();
        let slots = limit - saved.len() as u32;
        if slots > 0 {
            keep_out_holders(&mut members, &saved);
            saved.extend(select_pool_slots(limit, slots, &members, draw));
        }
        return Ok(saved);
    }
    children.sort_by_key(|child| child.population_id);
    let mut selected = Vec::new();
    let mut held = BTreeSet::new();
    while held.len() < population.max_count as usize {
        let Some(child) = roll_child(&children, population.max_count, &held, draw) else {
            break;
        };
        held.insert(child.population_id);
        selected.extend(select_tree(ctx, child, restoring, honour_event_ids, draw)?);
    }
    let remaining = population.max_count - held.len() as u32;
    if remaining > 0 {
        selected.extend(select_pool_slots(
            population.max_count,
            remaining,
            &members,
            draw,
        ));
    }
    Ok(selected)
}

pub(crate) fn entry_for_spawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> Option<u32> {
    let source_guid = crate::creatures::source_of(spawn);
    let Some(member) = ctx
        .db
        .game_creature_population_member()
        .source_guid()
        .find(source_guid)
    else {
        return (spawn.entry != 0).then_some(spawn.entry);
    };
    // Before the `events` family is imported, `event_ids` keep event members out as they did.
    let definition = root_population(ctx, member.population_id)?;
    let links_exist = crate::game_events::links_exist(ctx);
    if links_exist && held_out_by_event_ids(&member) {
        forget_event_id_selections(ctx, member.population_id, definition.population_id);
    }
    let selections = ctx.db.game_creature_population_selection();
    let id = selection_id(definition.population_id, spawn.instance_id);
    if let Some(selection) = selections.id().find(&id) {
        return selection
            .assignments
            .iter()
            .find(|assignment| assignment.source_guid == source_guid)
            .map(|assignment| assignment.entry);
    }
    use crate::game_events::game_event_link;
    let gated = definition.is_pool
        && links_exist
        && ctx
            .db
            .game_event_link()
            .by_spawn()
            .filter(source_guid)
            .any(|link| !link.while_inactive);
    if gated && crate::game_events::pool_event_stopped(ctx, source_guid) {
        return None;
    }
    let parsed = select_tree(
        ctx,
        &definition,
        gated.then_some(spawn.instance_id),
        !links_exist,
        &mut || ctx.random::<u64>(),
    );
    let assignments = match parsed {
        Ok(assignments) => assignments,
        Err(error) => {
            log::error!(
                "population {} cannot select creatures: {error}",
                member.population_id
            );
            return None;
        }
    };
    let entry = assignments
        .iter()
        .find(|assignment| assignment.source_guid == source_guid)
        .map(|assignment| assignment.entry);
    selections.insert(CreaturePopulationSelection {
        id,
        population_id: definition.population_id,
        instance_id: spawn.instance_id,
        assignments,
    });
    entry
}

pub(crate) fn is_pool_member(ctx: &ReducerContext, source_guid: u64) -> bool {
    ctx.db
        .game_creature_population_member()
        .source_guid()
        .find(source_guid)
        .and_then(|member| {
            ctx.db
                .game_creature_population()
                .population_id()
                .find(member.population_id)
        })
        .is_some_and(|population| population.is_pool)
}

/// Selections live at the root, even for a member of a nested pack.
fn rolled_pool(
    ctx: &ReducerContext,
    instance: u64,
    source_guid: u64,
) -> Option<(CreaturePopulation, CreaturePopulationSelection)> {
    let member = ctx
        .db
        .game_creature_population_member()
        .source_guid()
        .find(source_guid)?;
    let population = ctx
        .db
        .game_creature_population()
        .population_id()
        .find(member.population_id)
        .filter(|population| {
            population.is_pool
                && population.world_state_condition == 0
                && population.world_state_expression == 0
        })?;
    let selection = ctx
        .db
        .game_creature_population_selection()
        .id()
        .find(selection_id(
            root_population(ctx, member.population_id)?.population_id,
            instance,
        ))?;
    Some((population, selection))
}

/// A member holds one place at most.
fn keep_out_holders(members: &mut [Member], held: &[PopulationAssignment]) {
    for member in members {
        member.kept_out |= held.iter().any(|place| place.source_guid == member.guid);
    }
}

/// Arms the open-world spawn that stands for `place` to come up at `from`.
fn arm_place(ctx: &ReducerContext, place: &PopulationAssignment, from: Timestamp) {
    let spawns = ctx.db.game_creature_spawn();
    let copy = spawns
        .by_source_guid()
        .filter(place.source_guid)
        .find(|spawn| spawn.instance_id == 0 && spawn.entry == place.entry);
    let Some(mut spawn) = copy.or_else(|| spawns.guid().find(place.source_guid)) else {
        return;
    };
    spawn.respawn_at = from;
    spawns.guid().update(spawn);
}

/// Each loaded map has its own pool roll. A stopped pool has no selection,
/// so find runs by map even when there is no copy of the linked spawn yet.
pub(crate) fn follow_events(ctx: &ReducerContext, source_guid: u64, shows: bool) -> usize {
    use crate::instance::game_instance;
    let Some(member) = ctx
        .db
        .game_creature_population_member()
        .source_guid()
        .find(source_guid)
    else {
        return 0;
    };
    let Some(population) = root_population(ctx, member.population_id).filter(|pool| {
        pool.is_pool && pool.world_state_condition == 0 && pool.world_state_expression == 0
    }) else {
        return 0;
    };
    let selections = ctx.db.game_creature_population_selection();
    if !shows && crate::game_events::pool_event_stopped(ctx, source_guid) {
        let ids: Vec<_> = selections
            .by_population()
            .filter(population.population_id)
            .map(|row| row.id)
            .collect();
        if ids.is_empty() {
            return 0;
        }
        for id in ids {
            selections.id().delete(id);
        }
        return ctx
            .db
            .game_creature_population_member()
            .by_population()
            .filter(population.population_id)
            .map(|member| crate::creatures::hide_spawn_for_events(ctx, member.source_guid))
            .sum();
    }
    let mut changed = 0;
    if let Some(selection) = selections
        .id()
        .find(selection_id(population.population_id, 0))
    {
        changed += refill_event_pool(ctx, &population, selection, source_guid, shows);
    }
    if !crate::instance::hosts_instance_populations(ctx) {
        return changed;
    }
    let Some(mut source) = ctx.db.game_creature_spawn().guid().find(source_guid) else {
        return changed;
    };
    for run in ctx.db.game_instance().by_map().filter(&source.map_id) {
        if crate::instance::unloaded(ctx, run.instance_id) {
            continue;
        }
        let id = selection_id(population.population_id, run.instance_id);
        if let Some(selection) = selections.id().find(&id) {
            changed += refill_event_pool(ctx, &population, selection, source_guid, shows);
        } else if shows {
            source.instance_id = run.instance_id;
            source.source_guid = source_guid;
            let _ = entry_for_spawn(ctx, &source);
            if let Some(selection) = selections.id().find(&id) {
                for place in selection.assignments {
                    changed += usize::from(arm_copy(
                        ctx,
                        run.instance_id,
                        &place,
                        crate::time::now(ctx),
                    ));
                }
            }
        }
    }
    changed
}

fn arm_copy(
    ctx: &ReducerContext,
    instance: u64,
    place: &PopulationAssignment,
    deadline: Timestamp,
) -> bool {
    match crate::instance::arm_pool_copy(ctx, instance, place.source_guid, place.entry, deadline) {
        Ok(armed) => armed,
        Err(error) => {
            log::error!(
                "instance {instance} cannot arm pool member {}: {error}",
                place.source_guid
            );
            false
        }
    }
}

fn refill_event_pool(
    ctx: &ReducerContext,
    population: &CreaturePopulation,
    mut selection: CreaturePopulationSelection,
    source_guid: u64,
    shows: bool,
) -> usize {
    let selections = ctx.db.game_creature_population_selection();
    let held = selection.assignments.len();
    if !shows {
        selection
            .assignments
            .retain(|place| place.source_guid != source_guid);
    }
    let released = selection.assignments.len() < held;
    if !released && held >= population.max_count as usize {
        return 0;
    }
    let mut members = match rollable_members(ctx, population, false) {
        Ok(members) => members,
        Err(error) => {
            log::error!(
                "population {} cannot select creatures: {error}",
                population.population_id
            );
            return 0;
        }
    };
    let mut draw = || ctx.random::<u64>();
    let mut taken = 0;
    while selection.assignments.len() < population.max_count as usize {
        keep_out_holders(&mut members, &selection.assignments);
        let Some(member) = roll_one(population.max_count, &members, &mut draw) else {
            break;
        };
        let place = assignment(member, &mut draw);
        if selection.instance_id == 0 {
            arm_place(ctx, &place, crate::time::now(ctx));
            taken += 1;
        } else {
            taken += usize::from(arm_copy(
                ctx,
                selection.instance_id,
                &place,
                crate::time::now(ctx),
            ));
        }
        selection.assignments.push(place);
    }
    if released || selection.assignments.len() > held {
        selections.id().update(selection);
    }
    taken
}

fn roll_child<'a>(
    children: &'a [CreaturePopulation],
    limit: u32,
    held: &BTreeSet<u64>,
    draw: &mut impl FnMut() -> u64,
) -> Option<&'a CreaturePopulation> {
    crate::pool::roll_one(
        limit,
        children,
        |child| child.chance_bp,
        |child| !held.contains(&child.population_id),
        draw,
    )
}

fn retire_place(ctx: &ReducerContext, instance: u64, source: u64) {
    let spawns = ctx.db.game_creature_spawn();
    let copies: Vec<_> = spawns
        .guid()
        .find(source)
        .into_iter()
        .chain(spawns.by_source_guid().filter(source))
        .filter(|s| s.instance_id == instance)
        .collect();
    for mut copy in copies {
        if ctx.db.game_world_entity().guid().find(copy.guid).is_some() {
            crate::creatures::despawn_creature_entity(ctx, copy.guid);
        }
        copy.respawn_at = crate::time::timer_never(ctx);
        copy.despawn_at = copy.respawn_at;
        spawns.guid().update(copy);
    }
}

/// PoolManager::UpdatePool rolls the member or its parent pack. At decay or
/// taming the winner inherits the departing member's armed respawn.
pub(crate) fn reroll_dead_members_place(ctx: &ReducerContext, spawn: &mut CreatureSpawn) {
    let source_guid = crate::creatures::source_of(spawn);
    let instance = spawn.instance_id;
    let Some((population, mut selection)) = rolled_pool(ctx, instance, source_guid) else {
        return;
    };
    let Some(place) = selection
        .assignments
        .iter()
        .position(|p| p.source_guid == source_guid)
    else {
        return;
    };
    selection.assignments.remove(place);
    let honour_events = !crate::game_events::links_exist(ctx);
    let mut draw = || ctx.random::<u64>();
    let mut retired = Vec::new();
    let winners = if population.parent_id == 0 {
        let Ok(mut members) = rollable_members(ctx, &population, honour_events) else {
            return;
        };
        keep_out_holders(&mut members, &selection.assignments);
        let Some(member) = roll_one(population.max_count, &members, &mut draw) else {
            return;
        };
        if member.guid == source_guid {
            return;
        }
        vec![assignment(member, &mut draw)]
    } else {
        let pools = ctx.db.game_creature_population();
        let Some(parent) = pools.population_id().find(population.parent_id) else {
            return;
        };
        let mut children: Vec<_> = pools.by_parent().filter(parent.population_id).collect();
        children.sort_by_key(|child| child.population_id);
        // PoolGroup::SpawnObject rolls while the old child is still marked
        // spawned. It releases that pack only once a sibling has won.
        let mut held = BTreeSet::from([population.population_id]);
        let members = ctx.db.game_creature_population_member();
        selection.assignments.retain(|p| {
            let Some(member) = members.source_guid().find(p.source_guid) else {
                return true;
            };
            if member.population_id == population.population_id {
                retired.push(p.source_guid);
                return false;
            }
            held.insert(member.population_id);
            true
        });
        let Some(child) = roll_child(&children, parent.max_count, &held, &mut draw) else {
            return;
        };
        let Ok(winners) = select_tree(ctx, child, None, honour_events, &mut draw) else {
            return;
        };
        winners
    };
    if winners.is_empty() {
        return;
    }
    for (index, next) in winners.iter().enumerate() {
        if instance == 0 {
            arm_place(ctx, next, spawn.respawn_at);
        } else if !arm_copy(ctx, instance, next, spawn.respawn_at) {
            for armed in &winners[..index] {
                retire_place(ctx, instance, armed.source_guid);
            }
            return;
        }
    }
    for source in retired {
        retire_place(ctx, instance, source);
    }
    spawn.respawn_at = crate::time::timer_never(ctx);
    selection.assignments.extend(winners);
    ctx.db
        .game_creature_population_selection()
        .id()
        .update(selection);
}

pub(crate) fn clear_instance(ctx: &ReducerContext, instance_id: u64) {
    let selections = ctx.db.game_creature_population_selection();
    let ids: Vec<String> = selections
        .by_instance()
        .filter(instance_id)
        .map(|selection| selection.id)
        .collect();
    for id in ids {
        selections.id().delete(id);
    }
}

pub(crate) fn clear_all(ctx: &ReducerContext) {
    let selections = ctx.db.game_creature_population_selection();
    let ids: Vec<String> = selections.iter().map(|selection| selection.id).collect();
    for id in ids {
        selections.id().delete(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(max_count: u32, entries: &str) -> CreaturePopulation {
        CreaturePopulation {
            population_id: 1,
            max_count,
            world_state_condition: 0,
            world_state_expression: 0,
            flags: 0,
            entries: entries.to_owned(),
            is_pool: false,
            parent_id: 0,
            chance_bp: 0,
        }
    }

    #[test]
    fn instance_pack_reroll_leaves_other_holders_in_place() {
        let children = [11, 12, 13].map(|population_id| CreaturePopulation {
            population_id,
            parent_id: 4294,
            is_pool: true,
            ..definition(4, "")
        });
        let held = BTreeSet::from([11, 12]);
        let pick = |roll| {
            roll_child(&children, 2, &held, &mut || roll)
                .unwrap()
                .population_id
        };
        assert_eq!((pick(0), pick(1)), (13, 13));
        assert_ne!(selection_id(4294, 1), selection_id(4294, 2));
    }

    fn member(guid: u64, entry: u32) -> Member {
        Member {
            guid,
            entry,
            choices: Vec::new(),
            chance_bp: 0,
            kept_out: false,
        }
    }

    #[test]
    fn legacy_pool_uses_one_fractional_roll_then_the_default() {
        let mut rare = member(1, 10);
        rare.chance_bp = 750;
        let members = [rare, member(2, 20)];
        assert_eq!(select_pool(1, &members, &mut || 749)[0].entry, 10);
        assert_eq!(select_pool(1, &members, &mut || 750)[0].entry, 20);
        assert_eq!(select_pool(1, &members, &mut || 9_999)[0].entry, 20);
    }

    fn chanced(guid: u64, chance_bp: u32) -> Member {
        let mut member = member(guid, 10);
        member.chance_bp = chance_bp;
        member
    }

    fn rolled(members: &[Member], roll: u64) -> Option<u64> {
        roll_one(1, members, &mut || roll).map(|member| member.guid)
    }

    #[test]
    fn a_one_place_pool_rolls_its_chanced_members_before_its_equal_ones() {
        let mut members = [
            chanced(1, 200),
            chanced(2, 200),
            chanced(3, 200),
            chanced(4, 0),
        ];
        assert_eq!(rolled(&members, 0), Some(1));
        assert_eq!(rolled(&members, 399), Some(2));
        assert_eq!(rolled(&members, 599), Some(3));
        assert_eq!(rolled(&members, 600), Some(4));

        // A kept-out member's share passes to the next chanced one.
        members[0].kept_out = true;
        assert_eq!(rolled(&members, 0), Some(2));

        let mut halves = [chanced(1, 5_000), chanced(2, 5_000), chanced(3, 0)];
        assert_eq!(rolled(&halves, 4_999), Some(1));
        assert_eq!(rolled(&halves, 9_999), Some(2));

        // With no equal member left, the last chanced one's share goes to nobody.
        halves[1].kept_out = true;
        halves[2].kept_out = true;
        assert_eq!(rolled(&halves, 9_999), None);
    }

    #[test]
    fn multi_member_pool_ignores_explicit_chances_and_preserves_event_gates() {
        let members: Vec<_> = (1..=8)
            .map(|guid| {
                let mut member = member(guid, 10);
                member.chance_bp = 75;
                member.kept_out = guid > 6;
                member
            })
            .collect();
        let selected = select_pool(4, &members, &mut || 9_999);
        assert_eq!(selected.len(), 4);
        assert!(selected.iter().all(|choice| choice.source_guid <= 6));
    }

    #[test]
    fn blackwing_packs_have_one_spellbinder_and_one_or_two_of_each_other_entry() {
        let group = definition(0, "12467,1,1,0;12465,1,2,0;12464,1,2,0;12463,1,2,0");
        let entries = decode_entries(&group.entries).unwrap();
        let members: Vec<_> = (84519..84525)
            .map(|guid| Member {
                choices: vec![12467, 12465, 12464, 12463],
                ..member(guid, 12467)
            })
            .collect();
        for mut rolls in 0..4096u64 {
            // The first five draws shuffle interchangeable slots.
            rolls <<= 10;
            let selected = select(&group, &members, &entries, || {
                let roll = rolls % 4;
                rolls /= 4;
                roll
            });
            assert_eq!(selected.len(), 6);
            for limit in &entries {
                let n = selected.iter().filter(|m| m.entry == limit.entry).count() as u32;
                assert!((limit.minimum..=limit.maximum).contains(&n));
            }
        }
    }

    #[test]
    fn group_selection_obeys_entry_minimum_and_maximum() {
        let group = definition(3, "10,2,2,0;20,1,1,0");
        let members = vec![member(1, 0), member(2, 0), member(3, 0), member(4, 0)];
        let assignments = select(
            &group,
            &members,
            &decode_entries(&group.entries).unwrap(),
            || 0,
        );
        assert_eq!(assignments.len(), 3);
        assert_eq!(assignments.iter().filter(|a| a.entry == 10).count(), 2);
        assert_eq!(assignments.iter().filter(|a| a.entry == 20).count(), 1);
    }

    #[test]
    fn fixed_members_consume_minimum_before_group_choices() {
        let group = definition(0, "10,1,1,0;20,1,1,0");
        let assignments = select(
            &group,
            &[member(1, 0), member(2, 10)],
            &decode_entries(&group.entries).unwrap(),
            || 0,
        );
        assert_eq!(
            assignments
                .iter()
                .find(|a| a.source_guid == 1)
                .unwrap()
                .entry,
            20
        );
    }

    #[test]
    fn explicit_entry_probability_leaves_remaining_share_to_equal_choices() {
        let group = definition(1, "10,0,0,25;20,0,0,0");
        let entries = decode_entries(&group.entries).unwrap();
        assert_eq!(
            select(&group, &[member(1, 0)], &entries, || 24)[0].entry,
            10
        );
        assert_eq!(
            select(&group, &[member(1, 0)], &entries, || 25)[0].entry,
            20
        );
    }

    #[test]
    fn conditional_populations_remain_dormant() {
        let mut group = definition(0, "");
        group.world_state_condition = 19998;
        assert!(select(&group, &[member(1, 0)], &[], || 0).is_empty());
    }

    #[test]
    fn positive_event_membership_and_failed_slot_chance_remain_dormant() {
        let group = definition(0, "");
        let mut event = member(1, 10);
        event.kept_out = true;
        let mut chance = member(2, 20);
        chance.chance_bp = 1_000;
        let selected = select(&group, &[event, chance, member(3, 30)], &[], || 5_000);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].source_guid, 3);
    }

    fn event_member(event_ids: &str) -> CreaturePopulationMember {
        CreaturePopulationMember {
            source_guid: 1,
            population_id: 1,
            entry: 10,
            choices: String::new(),
            chance_bp: 0,
            event_ids: event_ids.to_owned(),
        }
    }

    #[test]
    fn negative_event_membership_spawns_when_no_events_are_active() {
        let member = decode_member(&event_member("-4"), true).unwrap();
        let selected = select(&definition(0, ""), &[member], &[], || 0);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].entry, 10);
    }

    #[test]
    fn event_ids_keep_no_member_out_once_game_event_links_decide() {
        let source = event_member("7");
        assert!(held_out_by_event_ids(&source));
        assert!(decode_member(&source, true).unwrap().kept_out);
        let member = decode_member(&source, false).unwrap();
        assert_eq!(select(&definition(0, ""), &[member], &[], || 0).len(), 1);
    }

    #[test]
    fn independent_random_slots_can_choose_each_definition() {
        let group = definition(0, "");
        let mut slot = member(1, 0);
        slot.choices = vec![10, 20];
        assert_eq!(select(&group, &[slot], &[], || 1)[0].entry, 20);
    }
}
