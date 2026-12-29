//! Before changing Instance leases, population or removal, read docs/instance-lifecycle.md.

pub(crate) mod blackwing_lair;
pub(crate) mod molten_core;
pub(crate) mod stratholme;
pub(crate) use stratholme::{baron_died, gauntlet_gate_used};

use std::collections::{HashMap, HashSet};

use spacetimedb::{log, reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::{
    game_character, game_creature_move_schedule, game_creature_spawn, game_creature_template,
    game_creature_waypoint, game_encounter_spawn, game_gameobject, game_gameobject_template,
    game_group, game_map, game_world_entity,
};

pub(crate) use lyracore_shared::instance::is_dungeon_map;

pub(crate) struct DungeonMap {
    pub(crate) map_id: u32,
    pub(crate) entrance: (u32, f32, f32, f32, f32),
    pub(crate) release_zone: u32,
    // Never resolve dungeon graveyards by outside-map coordinates.
    pub(crate) release_fallback: (u32, f32, f32, f32, f32),
}

pub(crate) const BOOTSTRAP_DUNGEONS: &[DungeonMap] = &[DungeonMap {
    map_id: 36,
    entrance: (0, -11080.0, 1520.0, 46.0, 0.0),
    release_zone: 1581,
    release_fallback: (0, -10650.0, 1180.0, 34.0, 0.0),
}];

pub(crate) fn dungeon(map_id: u32) -> Option<&'static DungeonMap> {
    BOOTSTRAP_DUNGEONS.iter().find(|d| d.map_id == map_id)
}

pub(crate) fn entrance_fallback(map_id: u32) -> Option<(u32, f32, f32, f32, f32)> {
    dungeon(map_id).map(|d| d.entrance)
}

// ObjectMgr::GetGoBackTrigger only considers the map's configured continent.
// Older fixtures that omit the ghost map retain their open-world fallback.
fn exit_destination(ghost_map: Option<u32>, target: u32) -> bool {
    ghost_map.map_or_else(
        || !lyracore_shared::instance::has_instance_population(target),
        |map| map == target,
    )
}

fn imported_exit(ctx: &ReducerContext, map_id: u32) -> Option<(u32, f32, f32, f32, f32)> {
    use crate::{game_area_trigger, game_areatrigger_teleport};
    let ghost_map = ctx
        .db
        .game_map()
        .id()
        .find(map_id)
        .and_then(|map| u32::try_from(map.ghost_entrance_map).ok());
    let triggers = ctx.db.game_area_trigger();
    let portals = ctx.db.game_areatrigger_teleport();
    portals
        .iter()
        .filter(|portal| exit_destination(ghost_map, portal.target_map))
        .filter(|portal| {
            triggers
                .id()
                .find(portal.trigger_id)
                .is_some_and(|trigger| trigger.map_id == map_id)
        })
        .min_by_key(|portal| portal.trigger_id)
        .map(|portal| (portal.target_map, portal.x, portal.y, portal.z, portal.o))
}

/// HandlePlayerLogin uses a go-back trigger, with a special exit for Naxxramas.
pub(crate) fn refused_login_exit(
    ctx: &ReducerContext,
    map_id: u32,
) -> Option<(u32, f32, f32, f32, f32)> {
    imported_exit(ctx, map_id).or_else(|| missing_login_exit(map_id))
}

#[allow(clippy::approx_constant)] // Literal orientation in Player::LoadFromDB.
fn missing_login_exit(map: u32) -> Option<(u32, f32, f32, f32, f32)> {
    (map == 533).then_some((0, 3362.15, -3379.35, 144.782, 6.28319))
}

pub(crate) fn imported_entrance_fallback(
    ctx: &ReducerContext,
    map_id: u32,
) -> Option<(u32, f32, f32, f32, f32)> {
    use crate::{game_area_trigger, game_areatrigger_teleport};
    imported_exit(ctx, map_id)
        .or_else(|| {
            let triggers = ctx.db.game_area_trigger();
            let portals = ctx.db.game_areatrigger_teleport();
            portals
                .iter()
                .filter(|portal| portal.target_map == map_id)
                .filter_map(|portal| triggers.id().find(portal.trigger_id))
                .filter(|trigger| {
                    !lyracore_shared::instance::has_instance_population(trigger.map_id)
                })
                .min_by_key(|trigger| trigger.id)
                .map(|trigger| (trigger.map_id, trigger.x, trigger.y, trigger.z, 0.0))
        })
        .or_else(|| entrance_fallback(map_id))
}

// The bindings expose only point lookups on a primary key, even when its index is a B-tree.
fn waypoint_ids<T: Table, I: spacetimedb::table::IndexIsRanged>(
    table: &T,
    _id: spacetimedb::UniqueColumn<T, u64, I>,
) -> spacetimedb::RangedIndex<T, (u64,), I> {
    spacetimedb::RangedIndex::__new(table.__backend().clone())
}

pub(crate) fn copy_spawn_waypoints(
    ctx: &ReducerContext,
    source_guid: u64,
    copied_guid: u64,
    next_id: &mut Option<u64>,
) -> Result<(), String> {
    let waypoints = ctx.db.game_creature_waypoint();
    let mut route: Vec<_> = waypoints.by_creature().filter(source_guid).collect();
    if route.is_empty() {
        return Ok(());
    }
    route.sort_by_key(|waypoint| waypoint.id);
    let next = next_id.get_or_insert_with(|| {
        // Even with gaps or a zero ID, N distinct IDs have a maximum of at least N - 1.
        waypoint_ids(&waypoints, waypoints.id())
            .filter(waypoints.count().saturating_sub(1)..)
            .map(|waypoint| waypoint.id)
            .max()
            .unwrap_or(0)
    });
    crate::creatures::patrol::forget_imported(ctx.timestamp);
    for mut waypoint in route {
        *next = next.checked_add(1).ok_or("waypoint id exhausted")?;
        waypoint.id = *next;
        waypoint.creature_guid = copied_guid;
        waypoints.insert(waypoint);
    }
    Ok(())
}

pub(crate) fn remove_spawn_waypoints(ctx: &ReducerContext, guid: u64) {
    let waypoints = ctx.db.game_creature_waypoint();
    for waypoint in waypoints.by_creature().filter(guid).collect::<Vec<_>>() {
        crate::creatures::patrol::forget_imported(ctx.timestamp);
        waypoints.id().delete(waypoint.id);
    }
}

pub(crate) fn remove_spawn_copies(ctx: &ReducerContext, source_guid: u64) {
    let spawns = ctx.db.game_creature_spawn();
    for spawn in spawns
        .by_source_guid()
        .filter(source_guid)
        .collect::<Vec<_>>()
    {
        crate::creatures::despawn_creature_entity(ctx, spawn.guid);
        remove_spawn_waypoints(ctx, spawn.guid);
        crate::items::vendor_stock::forget(ctx, spawn.guid);
        spawns.guid().delete(spawn.guid);
    }
}

pub(crate) const INSTANCE_EMPTY_REAP_MICROS: i64 = 30 * 60 * 1_000_000;

pub(crate) const INSTANCE_REAPER_INTERVAL_MICROS: i64 = 60 * 1_000_000;

// A lease reads empty at run start, so its expiry must exceed the whole dungeon run.
pub(crate) const INSTANCE_LEASE_REAP_MICROS: i64 = 12 * 60 * 60 * 1_000_000;

pub(crate) fn empty_reap_micros(hosts_populations: bool) -> i64 {
    if hosts_populations {
        INSTANCE_EMPTY_REAP_MICROS
    } else {
        INSTANCE_LEASE_REAP_MICROS
    }
}

const REAP_MAX_PER_FIRING: usize = 4;

use crate::creatures::population::INSTANCE_POP_LOW_BAND;
use crate::gameobject::GO_COPY_BAND;

fn next_population_low(slot: &mut u64, mut taken: impl FnMut(u64) -> bool) -> Option<u64> {
    loop {
        *slot += 1;
        if *slot >= INSTANCE_POP_LOW_BAND {
            return None;
        }
        let low = INSTANCE_POP_LOW_BAND | *slot;
        if !taken(low) {
            return Some(low);
        }
    }
}

fn population_guid(ctx: &ReducerContext, slot: &mut u64, entry: u32) -> Result<u64, String> {
    // Dormant instance-zero rows in the Operator and Package spawn ranges share this band.
    let low = next_population_low(slot, |low| {
        let guid = lyracore_package_delta::packed_creature_spawn_guid(entry, low as u32);
        ctx.db.game_creature_spawn().guid().find(guid).is_some()
            || ctx.db.game_world_entity().guid().find(guid).is_some()
    })
    .ok_or_else(|| format!("instance population low exhausted for entry {entry}"))?;
    Ok(lyracore_package_delta::packed_creature_spawn_guid(
        entry, low as u32,
    ))
}

/// A pool may select a point that had no copy when the Instance opened.
/// Reuse a dormant copy and its route when the point has won before.
pub(crate) fn arm_pool_copy(
    ctx: &ReducerContext,
    instance: u64,
    source: u64,
    entry: u32,
    deadline: Timestamp,
) -> Result<bool, String> {
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut copy) = spawns
        .by_source_guid()
        .filter(source)
        .find(|spawn| spawn.instance_id == instance && spawn.entry == entry)
    {
        if ctx.db.game_world_entity().guid().find(copy.guid).is_some()
            || !crate::time::is_never(ctx, copy.respawn_at)
        {
            return Ok(false);
        }
        copy.respawn_at = deadline;
        spawns.guid().update(copy);
        return Ok(true);
    }
    let Some(mut copy) = spawns.guid().find(source) else {
        return Ok(false);
    };
    if !run_is_live(ctx, instance, copy.map_id)
        || ctx
            .db
            .game_creature_template()
            .entry()
            .find(entry)
            .is_none()
    {
        return Ok(false);
    }
    copy.instance_id = instance;
    copy.source_guid = source;
    copy.entry = entry;
    copy.guid = population_guid(ctx, &mut 0, entry)?;
    copy.life_seq = 0;
    copy.respawn_at = deadline;
    copy.despawn_at = crate::time::timer_never(ctx);
    copy_spawn_waypoints(ctx, source, copy.guid, &mut None)?;
    spawns.insert(copy);
    Ok(true)
}

#[table(
    accessor = game_instance,
    index(accessor = by_party, btree(columns = [party_id])),
    index(accessor = by_holder, btree(columns = [holder_guid])),
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct GameInstance {
    #[primary_key]
    #[auto_inc]
    pub instance_id: u64,
    pub map_id: u32,
    pub party_id: u64,
    pub created_at: Timestamp,
    pub last_empty_at_micros: i64,
    pub reset_requested: bool,
    #[default(0u64)]
    pub holder_guid: u64,
    #[default(0u8)]
    pub blackwing_done: u8,
    #[default(0u32)]
    pub molten_core_progress: u32,
    // Instance history survives the champion leaving or deleting the Character.
}

#[table(
    accessor = game_instance_binding,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct GameInstanceBinding {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub instance_id: u64,
    pub map_id: u32,
    #[default(None::<spacetimedb::Identity>)]
    pub world: Option<spacetimedb::Identity>,
}

crate::character_owned!(delete, fn sweep_delete_game_instance_binding(ctx, character_guid) {
    let t = ctx.db.game_instance_binding();
    for b in t.by_character().filter(&character_guid).collect::<Vec<_>>() {
        t.id().delete(b.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_instance_binding(ctx, character_guid, io) {
    table = game_instance_binding,
    by = by_character,
    remint = id,
});

#[table(accessor = game_instance_reaper_schedule, scheduled(reap_instances))]
pub struct InstanceReaperSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

pub(crate) const INSTANCE_REMOVAL_MICROS: i64 =
    lyracore_shared::instance::INSTANCE_REMOVAL_MS as i64 * 1_000;

#[table(
    accessor = game_instance_removal,
    name = "volatile_game_instance_removal",
    scheduled(expire_instance_removal),
)]
pub struct InstanceRemoval {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub character_guid: u64,
    pub instance_id: u64,
    pub group_id: u64,
}

impl InstanceRemoval {
    pub(crate) fn insert(self, ctx: &ReducerContext) {
        let row = ctx.db.game_instance_removal().insert(self);
        crate::native::instance::removal_changed(ctx, row.character_guid, Some(&row));
    }

    pub(crate) fn delete(ctx: &ReducerContext, character_guid: u64) {
        if ctx
            .db
            .game_instance_removal()
            .character_guid()
            .delete(character_guid)
        {
            crate::native::instance::removal_changed(ctx, character_guid, None);
        }
    }
}

crate::character_owned!(delete, fn sweep_delete_game_instance_removal(ctx, character_guid) {
    InstanceRemoval::delete(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_instance_removal());

#[derive(Debug, PartialEq)]
pub(crate) enum InstanceRoute {
    Locked(u64),
    Own(u64),
    Party(u64),
    Create,
}

/// The live Instance a Character's binding names, with the Group that owns it (0 for a solo run).
#[derive(Clone, Copy)]
pub(crate) struct BoundRun {
    pub(crate) instance_id: u64,
    pub(crate) party_id: u64,
}

/// A Raid Lockout routes first, as vmangos `Player::GetBoundInstanceSaveForSelfOrGroup` takes a
/// permanent bind before the Group's. A binding to a Group's run never routes: vmangos keeps that
/// run with the Group, not its members.
pub(crate) fn route_instance(
    locked: Option<u64>,
    bound: Option<BoundRun>,
    party_live: Option<u64>,
) -> InstanceRoute {
    if let Some(id) = locked {
        return InstanceRoute::Locked(id);
    }
    match (bound, party_live) {
        (_, Some(id)) => InstanceRoute::Party(id),
        (
            Some(BoundRun {
                instance_id,
                party_id: 0,
            }),
            None,
        ) => InstanceRoute::Own(instance_id),
        _ => InstanceRoute::Create,
    }
}

/// Why a dungeon entry was refused.
#[derive(Debug)]
pub(crate) enum EntryRefusal {
    /// vmangos `DungeonMap::CanEnter`: the run holds its map's player limit.
    Full,
    TooManyInstances,
    InCombat,
    Other(String),
}

impl std::fmt::Display for EntryRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyInstances => {
                f.write_str("the Account has entered five Instances this hour")
            }
            Self::Full => f.write_str("the Instance holds its map's player limit"),
            Self::InCombat => f.write_str("the Group is fighting a raid encounter in the Instance"),
            Self::Other(detail) => f.write_str(detail),
        }
    }
}

impl From<String> for EntryRefusal {
    fn from(detail: String) -> Self {
        Self::Other(detail)
    }
}

impl From<EntryRefusal> for String {
    fn from(refusal: EntryRefusal) -> Self {
        refusal.to_string()
    }
}

pub(crate) fn players_in(ctx: &ReducerContext, map_id: u32, instance_id: u64) -> Vec<u64> {
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((map_id, instance_id))
        .filter(|entity| entity.is_player())
        .map(|entity| entity.guid)
        .collect()
}

pub(crate) fn runs_of_map(ctx: &ReducerContext, map_id: u32) -> Vec<u64> {
    ctx.db
        .game_instance()
        .by_map()
        .filter(&map_id)
        .map(|run| run.instance_id)
        .collect()
}

#[table(accessor = game_instance_visit, index(accessor = by_account, btree(columns = [account_id])))]
pub struct InstanceVisit {
    #[primary_key]
    pub id: u128,
    pub account_id: u64,
    pub instance_id: u64,
    pub entered_secs: u64,
}

fn hourly_limit_reached(
    visits: impl Iterator<Item = (u64, u64)>,
    run: Option<u64>,
    now: u64,
) -> bool {
    let mut count = 0;
    for (id, entered) in visits {
        if run == Some(id) {
            return false;
        }
        if now.saturating_sub(entered) <= 3600 {
            count += 1;
        }
    }
    count >= 5
}

pub(crate) fn check_hourly_limit(
    ctx: &ReducerContext,
    account: u64,
    run: Option<u64>,
) -> Result<(), EntryRefusal> {
    let visits = ctx.db.game_instance_visit();
    if crate::auth::gm_level(ctx, account) == 0
        && hourly_limit_reached(
            visits
                .by_account()
                .filter(account)
                .map(|v| (v.instance_id, v.entered_secs)),
            run,
            crate::time::now_secs(ctx),
        )
    {
        return Err(EntryRefusal::TooManyInstances);
    }
    Ok(())
}

/// DungeonMap::Add records arrival, so failed transfers never spend an entry.
pub(crate) fn record_visit(ctx: &ReducerContext, entity: &crate::WorldEntity) {
    if entity.instance_id == 0 || !is_dungeon_map(entity.map_id) {
        return;
    }
    let now = crate::time::now_secs(ctx);
    let visits = ctx.db.game_instance_visit();
    for old in visits
        .by_account()
        .filter(entity.account_id)
        .collect::<Vec<_>>()
    {
        if old.instance_id == entity.instance_id || now.saturating_sub(old.entered_secs) > 3600 {
            visits.id().delete(old.id);
        }
    }
    visits.insert(InstanceVisit {
        id: (u128::from(entity.account_id) << 64) | u128::from(entity.instance_id),
        account_id: entity.account_id,
        instance_id: entity.instance_id,
        entered_secs: now,
    });
}

fn instance_full(inside: usize, limit: u32) -> bool {
    inside >= limit as usize
}

fn player_count(
    entrant: u64,
    inside: impl IntoIterator<Item = u64>,
    entering: impl IntoIterator<Item = u64>,
    gm: impl Fn(u64) -> bool,
) -> usize {
    inside
        .into_iter()
        .chain(entering)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|&guid| guid != entrant && !gm(guid))
        .count()
}

fn raid_combat_refuses(
    alive: bool,
    group: u64,
    mut fighting_groups: impl Iterator<Item = u64>,
) -> bool {
    alive && fighting_groups.any(|other| group == other)
}

/// DungeonMap::CanEnter checks capacity before Group::InCombatToInstance.
/// Bootstrap worlds may have no map row.
fn check_entry(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: Option<u64>,
) -> Result<(), EntryRefusal> {
    if let Some(character) = crate::helpers::character_by_guid(ctx, character_guid) {
        check_hourly_limit(ctx, character.account_id, instance_id)?;
    }
    let alive = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|entrant| !entrant.dead);
    check_entry_as(ctx, character_guid, map_id, instance_id, alive)
}

// Player::LoadFromDB checks the saved instance against the personal bind
// before consulting the group. A roster change can leave the old lease alive.
fn login_matches_run(run: u64, personal: Option<u64>, group: impl FnOnce() -> Option<u64>) -> bool {
    personal.or_else(group) == Some(run)
}

pub(crate) fn login_bound(ctx: &ReducerContext, guid: u64, map: u32, run: u64) -> bool {
    if !run_is_live(ctx, run, map) {
        return false;
    }
    let personal = match crate::raid_lockout::destination(ctx, guid, map) {
        Some((_, host)) if host != ctx.database_identity() => return false,
        Some((id, _)) => Some(id),
        None => solo_run_of(ctx, guid, map).map(|saved| saved.instance_id),
    };
    login_matches_run(run, personal, || {
        crate::group::group_of(ctx, guid).and_then(|m| party_run(ctx, m.group_id, map))
    })
}

/// vmangos `WorldSession::HandlePlayerLogin` adds a Character to the run it was saved in through
/// `DungeonMap::CanEnter`, so a full run, or a raid whose encounter its Group fights, refuses it.
pub(crate) fn login_refusal(
    ctx: &ReducerContext,
    character: &crate::Character,
) -> Option<EntryRefusal> {
    let run = character.pending_instance_id;
    if run == 0
        || !is_dungeon_map(character.map_id)
        || ctx.db.game_instance().instance_id().find(run)?.map_id != character.map_id
    {
        return None;
    }
    check_entry_as(
        ctx,
        character.guid,
        character.map_id,
        Some(run),
        !character.pending_ghost,
    )
    .err()
}

fn check_entry_as(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: Option<u64>,
    alive: bool,
) -> Result<(), EntryRefusal> {
    use crate::encounter::{conditions::raid_fight, game_encounter_state};
    let Some(map) = ctx.db.game_map().id().find(map_id) else {
        return Ok(());
    };
    if crate::auth::is_game_master(ctx, character_guid) {
        return Ok(());
    }
    let inside = instance_id.map_or(0, |id| {
        let entering = crate::native::instance_shard::entering(ctx)
            .into_iter()
            .filter_map(|(run, guid, gm)| (run == id && !gm).then_some(guid));
        player_count(
            character_guid,
            players_in(ctx, map_id, id),
            entering,
            |guid| crate::auth::is_game_master(ctx, guid),
        )
    });
    if instance_full(inside, map.player_limit) {
        return Err(EntryRefusal::Full);
    }
    let Some(id) = instance_id.filter(|_| map.map_type == MAP_TYPE_RAID) else {
        return Ok(());
    };
    if !ctx
        .db
        .game_encounter_state()
        .by_pair()
        .filter(id)
        .any(|row| raid_fight(map_id, row.encounter_id, row.state, row.payload))
    {
        return Ok(());
    }
    let Some(member) = crate::group::group_of(ctx, character_guid) else {
        return Ok(());
    };
    let entities = ctx.db.game_world_entity();
    let fighting = entities
        .by_cell()
        .filter((map_id, id))
        .filter(|unit| unit.is_player() && unit.in_combat())
        .filter_map(|unit| crate::group::group_of(ctx, unit.guid).map(|mate| mate.group_id));
    if raid_combat_refuses(alive, member.group_id, fighting) {
        return Err(EntryRefusal::InCombat);
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(crate) enum OccupancyAction {
    ClearStamp,
    Stamp,
    Wait,
    Reap,
}

pub(crate) fn occupancy_action(
    occupied: bool,
    last_empty_at_micros: i64,
    reset_requested: bool,
    now_micros: i64,
    empty_reap_micros: i64,
) -> OccupancyAction {
    if occupied {
        return if last_empty_at_micros != 0 {
            OccupancyAction::ClearStamp
        } else {
            OccupancyAction::Wait
        };
    }
    if reset_requested {
        return OccupancyAction::Reap;
    }
    if last_empty_at_micros == 0 {
        return OccupancyAction::Stamp;
    }
    if now_micros - last_empty_at_micros >= empty_reap_micros {
        OccupancyAction::Reap
    } else {
        OccupancyAction::Wait
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum StrandingFallback {
    Entrance(u32, f32, f32, f32, f32),
    InPlaceOpenWorld,
    HearthstoneHome,
}

pub(crate) fn stranding_fallback(
    entrance: Option<(u32, f32, f32, f32, f32)>,
    is_dungeon: bool,
) -> StrandingFallback {
    match (entrance, is_dungeon) {
        (Some((m, x, y, z, o)), _) => StrandingFallback::Entrance(m, x, y, z, o),
        (None, false) => StrandingFallback::InPlaceOpenWorld,
        (None, true) => StrandingFallback::HearthstoneHome,
    }
}

pub(crate) fn is_non_raid_dungeon_map(map: u32) -> bool {
    is_dungeon_map(map) && !matches!(map, 169 | 249 | 309 | 409 | 469 | 509 | 531 | 533)
}

pub(crate) fn resettable_map(map: u32) -> bool {
    is_non_raid_dungeon_map(map)
}

pub(crate) fn instance_removal_due(
    map_id: u32,
    instance_id: u64,
    theirs: bool,
    gm_level: u8,
) -> bool {
    instance_id != 0 && is_dungeon_map(map_id) && !theirs && gm_level == 0
}

/// `holder` pairs a solo run's holder with its Group; read docs/instance-lifecycle.md before
/// changing who may stay.
pub(crate) fn run_is_theirs(
    run_party: u64,
    holder: Option<(u64, Option<u64>)>,
    character_guid: u64,
    own_group: Option<u64>,
) -> bool {
    if run_party != 0 {
        return own_group == Some(run_party);
    }
    holder.is_none_or(|(holder, holder_group)| {
        holder == character_guid || (own_group.is_some() && holder_group == own_group)
    })
}

const MAP_TYPE_CONTINENT: u32 = 0;
const MAP_TYPE_DUNGEON: u32 = 1;
pub(crate) const MAP_TYPE_RAID: u32 = 2;

/// The map row of a dungeon or a raid, which a battleground is not.
pub(crate) fn dungeon_row(ctx: &ReducerContext, map_id: u32) -> Option<crate::GameMap> {
    ctx.db
        .game_map()
        .id()
        .find(map_id)
        .filter(|map| matches!(map.map_type, MAP_TYPE_DUNGEON | MAP_TYPE_RAID))
}

pub(crate) fn is_instanceable(ctx: &ReducerContext, map_id: u32) -> bool {
    ctx.db
        .game_map()
        .id()
        .find(map_id)
        .is_some_and(|map| map.map_type != MAP_TYPE_CONTINENT)
}

fn raid_refuses(inside: bool, in_raid: bool, gm_level: u8) -> bool {
    !inside && !in_raid && gm_level == 0
}

pub(crate) fn raid_entry_refused(ctx: &ReducerContext, character_guid: u64, map_id: u32) -> bool {
    if !ctx
        .db
        .game_map()
        .id()
        .find(map_id)
        .is_some_and(|map| map.map_type == MAP_TYPE_RAID)
    {
        return false;
    }
    let inside = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|entity| entity.map_id == map_id);
    let gm_level = crate::helpers::character_by_guid(ctx, character_guid).map_or(0, |character| {
        crate::auth::gm_level(ctx, character.account_id)
    });
    raid_refuses(inside, crate::group::in_raid(ctx, character_guid), gm_level)
}

fn binding_is_local(ctx: &ReducerContext, map: u32, world: Option<spacetimedb::Identity>) -> bool {
    use crate::native::directory::game_map_owner;
    world
        .or_else(|| {
            ctx.db
                .game_map_owner()
                .map_id()
                .find(map)
                .map(|owner| owner.world)
        })
        .is_none_or(|world| world == ctx.database_identity())
}

pub(crate) fn run_is_live(ctx: &ReducerContext, instance_id: u64, map_id: u32) -> bool {
    live_instance_for(ctx, instance_id, map_id).is_some()
}

fn live_instance_for(ctx: &ReducerContext, instance_id: u64, map_id: u32) -> Option<GameInstance> {
    ctx.db
        .game_instance()
        .instance_id()
        .find(instance_id)
        .filter(|i| i.map_id == map_id && !i.reset_requested)
}

fn held_by_another(run: &GameInstance, character_guid: u64) -> bool {
    run.party_id == 0 && run.holder_guid != 0 && run.holder_guid != character_guid
}

/// Keep the host's half of a solo binding after the Character and its
/// personal binding travel. Only a successful arrival establishes ownership.
pub(crate) fn remember_solo(ctx: &ReducerContext, guid: u64, map: u32, instance: u64) {
    if instance == 0 || crate::peer::realm_shard(ctx).is_none() {
        return;
    }
    if let Some(mut run) = live_instance_for(ctx, instance, map)
        .filter(|run| run.party_id == 0 && run.holder_guid == 0)
        .filter(|_| !crate::raid_lockout::keeps_run(ctx, instance))
    {
        run.holder_guid = guid;
        ctx.db.game_instance().instance_id().update(run);
    }
}

fn hosted_solo_runs(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = GameInstance> + '_ {
    let split = crate::peer::realm_shard(ctx).is_some();
    ctx.db
        .game_instance()
        .by_holder()
        .filter(guid)
        .filter(move |run| split && guid != 0 && run.party_id == 0 && !run.reset_requested)
}

fn solo_runs_of(ctx: &ReducerContext, character_guid: u64) -> Vec<GameInstance> {
    let carried = ctx
        .db
        .game_instance_binding()
        .by_character()
        .filter(&character_guid)
        .filter(|b| binding_is_local(ctx, b.map_id, b.world))
        .filter_map(|b| live_instance_for(ctx, b.instance_id, b.map_id))
        .filter(|run| run.party_id == 0 && !held_by_another(run, character_guid));
    let mut maps = HashSet::new();
    hosted_solo_runs(ctx, character_guid)
        .chain(carried)
        .filter(|run| maps.insert(run.map_id))
        .collect()
}

fn solo_run_of(ctx: &ReducerContext, character_guid: u64, map_id: u32) -> Option<GameInstance> {
    solo_runs_of(ctx, character_guid)
        .into_iter()
        .find(|run| run.map_id == map_id)
}

/// Records `holder` on the run; with no holder the run is reset so that no binding routes there.
fn release_run(ctx: &ReducerContext, mut run: GameInstance, holder: Option<u64>) {
    let bindings = ctx.db.game_instance_binding();
    for binding in bindings
        .by_instance()
        .filter(&run.instance_id)
        .filter(|b| {
            b.map_id == run.map_id
                && Some(b.character_guid) != holder
                && binding_is_local(ctx, b.map_id, b.world)
        })
        .collect::<Vec<_>>()
    {
        bindings.id().delete(binding.id);
    }
    // A remote holder's travelling binding is on its current World Shard.
    // Inserting another copy here would collide with its next import.
    if let Some(holder) =
        holder.filter(|guid| crate::helpers::character_by_guid(ctx, *guid).is_some())
    {
        bind_character(
            ctx,
            holder,
            run.instance_id,
            run.map_id,
            ctx.database_identity(),
        );
    }
    log::info!(
        "instance {} released by party {} to {holder:?}",
        run.instance_id,
        run.party_id
    );
    if let Some(holder) = holder {
        crate::native::instance_allocation::retained(ctx, holder, run.map_id, run.instance_id);
    }
    run.party_id = 0;
    run.holder_guid = holder.unwrap_or(0);
    run.reset_requested |=
        holder.is_none() && !crate::raid_lockout::keeps_run(ctx, run.instance_id);
    ctx.db.game_instance().instance_id().update(run);
}

fn old_leader_keeps_run(ctx: &ReducerContext, previous: u64, map: u32) -> bool {
    (ctx.db
        .game_world_entity()
        .guid()
        .find(previous)
        .is_some_and(|old| old.is_player())
        || (crate::peer::realm_shard(ctx).is_some()
            && crate::native::realm_party::online(ctx, previous)))
        && solo_run_of(ctx, previous, map).is_none()
        && !crate::raid_lockout::saved_runs_here(ctx, previous)
            .iter()
            .any(|&(saved, _)| saved == map)
}

/// A new leader's run on a different host replaced this Group's temporary run.
pub(crate) fn displaced(ctx: &ReducerContext, group: u64, map: u32, previous: Option<u64>) {
    let Some(run) = ctx
        .db
        .game_instance()
        .by_party()
        .filter(group)
        .find(|run| run.map_id == map && !run.reset_requested)
    else {
        return;
    };
    let permanent = crate::raid_lockout::group_run(ctx, group, map) == Some(run.instance_id);
    let holder = previous.filter(|old| !permanent && old_leader_keeps_run(ctx, *old, map));
    release_run(ctx, run, holder);
}

/// `previous_leader` is `None` when the Group forms or a Shard first sees it; read
/// docs/instance-lifecycle.md before changing a handover.
pub(crate) fn hand_runs_to_leader(
    ctx: &ReducerContext,
    group_id: u64,
    previous_leader: Option<u64>,
) {
    let Some(leader) = ctx
        .db
        .game_group()
        .group_id()
        .find(group_id)
        .map(|group| group.leader_guid)
    else {
        return;
    };
    let mut changed = false;
    let locked = crate::raid_lockout::saved_runs_here(ctx, leader);
    if let Some(previous) = previous_leader.filter(|previous| *previous != leader) {
        let runs: Vec<_> = ctx
            .db
            .game_instance()
            .by_party()
            .filter(&group_id)
            .filter(|run| !run.reset_requested)
            .collect();
        for run in runs {
            // Group::_setLeader drops permanent binds. A boss kill with
            // the leader outside left the Group's bind temporary.
            let permanent =
                crate::raid_lockout::group_run(ctx, group_id, run.map_id) == Some(run.instance_id);
            let leader_holds = locked.contains(&(run.map_id, run.instance_id));
            let leader_elsewhere = locked
                .iter()
                .any(|(map, id)| *map == run.map_id && *id != run.instance_id);
            if leader_holds
                || !(permanent
                    || leader_elsewhere
                    || solo_run_of(ctx, leader, run.map_id).is_some())
            {
                continue;
            }
            // ObjectMgr::GetPlayer requires the old leader to be in the world.
            let keeps_it = !permanent && old_leader_keeps_run(ctx, previous, run.map_id);
            release_run(ctx, run, keeps_it.then_some(previous));
            changed = true;
        }
        crate::raid_lockout::forget_group(ctx, group_id);
    }
    // vmangos `Player::ConvertInstancesToGroup`: the leader's saved runs become the Group's.
    for (map_id, instance_id) in locked {
        if restore_saved_run(ctx, map_id, instance_id) {
            adopt_instance_for_party(ctx, instance_id, group_id);
            if crate::raid_lockout::group_run(ctx, group_id, map_id) != Some(instance_id) {
                crate::raid_lockout::bind_group(ctx, group_id, map_id, instance_id);
                crate::native::instance_allocation::adopted(
                    ctx,
                    group_id,
                    leader,
                    previous_leader,
                    map_id,
                );
            }
            changed = true;
        }
    }
    for run in solo_runs_of(ctx, leader) {
        if adopt_instance_for_party(ctx, run.instance_id, group_id) {
            crate::native::instance_allocation::adopted(
                ctx,
                group_id,
                leader,
                previous_leader,
                run.map_id,
            );
            changed = true;
        }
    }
    if changed {
        // Group::_setLeader transfers binds. Only Group::RemoveMember calls
        // _homebindIfInstance, and only for the player who left.
        for member in crate::group::members_of(ctx, group_id) {
            recheck_instance_removal(ctx, member.character_guid);
        }
    }
}

/// A roster refresh can cancel an existing countdown without starting a new one.
pub(crate) fn recheck_instance_removal(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_instance_removal()
        .character_guid()
        .find(guid)
        .is_some()
    {
        reconcile_instance_removal(ctx, guid);
    }
}

pub(crate) fn hand_run_to_survivor(ctx: &ReducerContext, group_id: u64, survivor: u64) {
    let Some(entity) = ctx.db.game_world_entity().guid().find(survivor) else {
        return;
    };
    let Some(run) = live_instance_for(ctx, entity.instance_id, entity.map_id)
        .filter(|run| run.party_id == group_id && group_id != 0)
    else {
        return;
    };
    if solo_run_of(ctx, survivor, run.map_id).is_none() {
        release_run(ctx, run, Some(survivor));
    }
}

fn party_run(ctx: &ReducerContext, party_id: u64, map_id: u32) -> Option<u64> {
    if let Some(id) = crate::raid_lockout::group_run(ctx, party_id, map_id)
        .filter(|id| run_is_live(ctx, *id, map_id))
    {
        return Some(id);
    }
    ctx.db
        .game_instance()
        .by_party()
        .filter(&party_id)
        .find(|i| i.map_id == map_id && !i.reset_requested)
        .map(|i| i.instance_id)
}

pub(crate) fn bind_character(
    ctx: &ReducerContext,
    character_guid: u64,
    instance_id: u64,
    map_id: u32,
    world: spacetimedb::Identity,
) {
    let t = ctx.db.game_instance_binding();
    let stale: Vec<u64> = t
        .by_character()
        .filter(&character_guid)
        .filter(|b| b.map_id == map_id)
        .map(|b| b.id)
        .collect();
    for id in stale {
        t.id().delete(id);
    }
    t.insert(GameInstanceBinding {
        id: 0,
        character_guid,
        instance_id,
        map_id,
        world: Some(world),
    });
}

struct DungeonEntry {
    route: InstanceRoute,
    party_id: u64,
    stale_binding: Option<u64>,
}

fn dungeon_entry(ctx: &ReducerContext, character_guid: u64, target_map: u32) -> DungeonEntry {
    let group = crate::group::group_of(ctx, character_guid);
    let locked = crate::raid_lockout::locked_run(ctx, character_guid, target_map);
    let bindings = ctx.db.game_instance_binding();
    let own_binding = bindings
        .by_character()
        .filter(&character_guid)
        .find(|b| b.map_id == target_map);
    let held = hosted_solo_runs(ctx, character_guid).find(|run| run.map_id == target_map);
    let bound = held
        .or_else(|| {
            own_binding
                .as_ref()
                .filter(|b| binding_is_local(ctx, b.map_id, b.world))
                .and_then(|b| live_instance_for(ctx, b.instance_id, target_map))
                .filter(|run| !held_by_another(run, character_guid))
        })
        .map(|instance| BoundRun {
            instance_id: instance.instance_id,
            party_id: instance.party_id,
        });
    let party_live = group
        .as_ref()
        .and_then(|g| party_run(ctx, g.group_id, target_map));
    let route = route_instance(locked, bound, party_live);
    DungeonEntry {
        route,
        party_id: group.map_or(0, |g| g.group_id),
        stale_binding: own_binding.filter(|_| bound.is_none()).map(|b| b.id),
    }
}

/// Inspect the binding before choosing a resurrection destination. An exit needs no admission.
pub(crate) fn bound_run(ctx: &ReducerContext, guid: u64, map: u32) -> Option<u64> {
    match dungeon_entry(ctx, guid, map).route {
        InstanceRoute::Locked(id) | InstanceRoute::Own(id) | InstanceRoute::Party(id) => Some(id),
        InstanceRoute::Create => None,
    }
}

/// Refuses before it changes anything, so a refused entry leaves bindings and runs as they were.
pub(crate) fn resolve_or_create_instance(
    ctx: &ReducerContext,
    character_guid: u64,
    target_map: u32,
) -> Result<u64, EntryRefusal> {
    resolve_entry(ctx, character_guid, target_map, None)
}

pub(crate) struct RemoteEntrant {
    pub account: u64,
    pub alive: bool,
    pub gm: bool,
    pub locked: Option<u64>,
}

/// A remote entrant still has its body on the source World Shard.
pub(crate) fn resolve_entry(
    ctx: &ReducerContext,
    character_guid: u64,
    target_map: u32,
    remote: Option<RemoteEntrant>,
) -> Result<u64, EntryRefusal> {
    let DungeonEntry {
        route,
        party_id,
        stale_binding,
    } = dungeon_entry(ctx, character_guid, target_map);
    let route = remote
        .as_ref()
        .and_then(|entrant| entrant.locked)
        .map_or(route, InstanceRoute::Locked);
    let run = match route {
        InstanceRoute::Locked(id) | InstanceRoute::Own(id) | InstanceRoute::Party(id) => Some(id),
        InstanceRoute::Create => None,
    };
    if let InstanceRoute::Locked(id) = route {
        if !restore_saved_run(ctx, target_map, id) {
            return Err(EntryRefusal::Other("the saved raid is unavailable".into()));
        }
    }
    if let Some(entrant) = remote {
        if !entrant.gm {
            check_hourly_limit(ctx, entrant.account, run)?;
            check_entry_as(ctx, character_guid, target_map, run, entrant.alive)?;
        }
    } else {
        check_entry(ctx, character_guid, target_map, run)?;
    }
    if let Some(id) = stale_binding {
        ctx.db.game_instance_binding().id().delete(id);
    }

    let id = match route {
        InstanceRoute::Own(id) => {
            adopt_instance_for_party(ctx, id, party_id);
            bind_character(ctx, character_guid, id, target_map, ctx.database_identity());
            id
        }
        InstanceRoute::Locked(id) | InstanceRoute::Party(id) => {
            bind_character(ctx, character_guid, id, target_map, ctx.database_identity());
            id
        }
        InstanceRoute::Create => {
            let id = create_instance(ctx, 0, target_map, party_id)?;
            bind_character(ctx, character_guid, id, target_map, ctx.database_identity());
            id
        }
    };
    Ok(id)
}

/// A Raid Lockout takes the Character to its saved run instead, as `resolve_or_create_instance`
/// does.
pub(crate) fn admit_existing_party_instance(
    ctx: &ReducerContext,
    character_guid: u64,
    target_map: u32,
    expected_instance: u64,
) -> Result<u64, String> {
    let group = crate::group::group_of(ctx, character_guid)
        .ok_or("Character has no party for the expected instance")?;
    if let Some(locked) = crate::raid_lockout::locked_run(ctx, character_guid, target_map) {
        if !restore_saved_run(ctx, target_map, locked) {
            return Err("the saved raid is unavailable".into());
        }
        check_entry(ctx, character_guid, target_map, Some(locked))?;
        bind_character(
            ctx,
            character_guid,
            locked,
            target_map,
            ctx.database_identity(),
        );
        return Ok(locked);
    }
    live_instance_for(ctx, expected_instance, target_map)
        .ok_or("expected party instance is unavailable")?;
    check_entry(ctx, character_guid, target_map, Some(expected_instance))?;
    if !adopt_instance_for_party(ctx, expected_instance, group.group_id) {
        return Err("expected instance cannot be the party's run".to_string());
    }
    bind_character(
        ctx,
        character_guid,
        expected_instance,
        target_map,
        ctx.database_identity(),
    );
    Ok(expected_instance)
}

fn instance_is_ownerless(ctx: &ReducerContext, party_id: u64) -> bool {
    party_id == 0 || ctx.db.game_group().group_id().find(party_id).is_none()
}

/// True when the Group owns the run afterwards; a Group never takes a second run of one map.
fn adopt_instance_for_party(ctx: &ReducerContext, instance_id: u64, party_id: u64) -> bool {
    if party_id == 0 {
        return false;
    }
    let instances = ctx.db.game_instance();
    let Some(mut inst) = instances.instance_id().find(instance_id) else {
        return false;
    };
    if inst.party_id == party_id
        || crate::raid_lockout::group_run(ctx, party_id, inst.map_id) == Some(instance_id)
    {
        return true;
    }
    if !instance_is_ownerless(ctx, inst.party_id) || party_run(ctx, party_id, inst.map_id).is_some()
    {
        return false;
    }
    inst.party_id = party_id;
    inst.holder_guid = 0;
    instances.instance_id().update(inst);
    log::info!("instance {instance_id} adopted by party {party_id}");
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinReset {
    Done,
    /// This Shard has no Character row of the joining member; its import owes the reset.
    AwaitsArrival,
}

/// vmangos `Group::AddMember` resets a joining member's own runs, except on the map it stands on.
pub(crate) fn unbind_joining_member(ctx: &ReducerContext, character_guid: u64) -> JoinReset {
    let Some(member) = crate::group::group_of(ctx, character_guid) else {
        return JoinReset::Done;
    };
    if ctx
        .db
        .game_group()
        .group_id()
        .find(member.group_id)
        .is_none_or(|group| group.leader_guid == character_guid)
    {
        return JoinReset::Done;
    }
    // The host may hold only the run. Joining from outside relinquishes
    // the same maps as the travelling Character's binding reset below.
    if crate::peer::realm_shard(ctx).is_some() {
        let standing = ctx
            .db
            .game_world_entity()
            .guid()
            .find(character_guid)
            .map(|unit| unit.map_id);
        let saved = crate::helpers::character_by_guid(ctx, character_guid).map(|c| c.map_id);
        for mut run in hosted_solo_runs(ctx, character_guid).collect::<Vec<_>>() {
            if Some(run.map_id) != standing && Some(run.map_id) != saved {
                run.holder_guid = 0;
                ctx.db.game_instance().instance_id().update(run);
            }
        }
    }
    // A Transfer fence hides the Character from gameplay reads while its rows stay on this Shard.
    let Some(character) = ctx.db.game_character().guid().find(character_guid) else {
        return JoinReset::AwaitsArrival;
    };
    unbind_outside_standing_map(ctx, &character);
    JoinReset::Done
}

/// The reset `unbind_joining_member` owed a joining member that has since arrived on this Shard.
pub(crate) fn unbind_arrived_joiner(ctx: &ReducerContext, character_guid: u64) {
    if let Some(character) = ctx.db.game_character().guid().find(character_guid) {
        unbind_outside_standing_map(ctx, &character);
    }
}

fn unbind_outside_standing_map(ctx: &ReducerContext, character: &crate::character::Character) {
    let standing_map = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character.guid)
        .map(|entity| entity.map_id);
    let bindings = ctx.db.game_instance_binding();
    for binding in bindings
        .by_character()
        .filter(&character.guid)
        .collect::<Vec<_>>()
    {
        if binding.map_id != character.map_id && Some(binding.map_id) != standing_map {
            bindings.id().delete(binding.id);
        }
    }
}

pub(crate) fn hosts_instance_populations(ctx: &ReducerContext) -> bool {
    crate::config::server_config(ctx).hosts_instances
}

/// DungeonPersistentState outlives its loaded map. Keep source placement
/// deadlines, never runtime copy ids, so reloading can allocate fresh copies.
#[derive(spacetimedb::SpacetimeType)]
pub struct SavedRespawn {
    pub source: u64,
    pub at: Timestamp,
}

#[table(accessor = game_unloaded_run)]
pub struct UnloadedRun {
    #[primary_key]
    pub instance_id: u64,
    pub creatures: Vec<SavedRespawn>,
    pub objects: Vec<SavedRespawn>,
    #[default(0u8)]
    pub blackwing_done: u8,
    #[default(0u32)]
    pub molten_core_progress: u32,
    /// Explicit final claims only. Older saves have no proof of depletion.
    #[default(None::<Vec<u128>>)]
    pub depleted_chests: Option<Vec<u128>>,
    #[default(None::<blackwing_lair::BlackwingSave>)]
    pub blackwing: Option<blackwing_lair::BlackwingSave>,
}

crate::outside_table_catalog!(game_unloaded_run);

pub(crate) fn unloaded(ctx: &ReducerContext, instance: u64) -> bool {
    ctx.db
        .game_unloaded_run()
        .instance_id()
        .find(instance)
        .is_some()
}

/// A restart leaves no map loaded, so every run is unloaded, and the next Character to enter it
/// loads it again. The run counts as empty from the start on. Returns how many were loaded.
pub(crate) fn unload_all(ctx: &ReducerContext) -> usize {
    let hosted = hosts_instance_populations(ctx);
    let runs = ctx.db.game_instance();
    let mut count = 0;
    for mut run in runs.iter().collect::<Vec<_>>() {
        run.last_empty_at_micros = 0;
        if hosted && !unloaded(ctx, run.instance_id) {
            unload_run(ctx, run);
            count += 1;
        } else {
            runs.instance_id().update(run);
        }
    }
    count
}

fn unload_run(ctx: &ReducerContext, mut run: GameInstance) {
    run.molten_core_progress = molten_core::saved_progress(run.molten_core_progress);
    let instance_id = run.instance_id;
    let creatures = ctx
        .db
        .game_creature_spawn()
        .by_instance()
        .filter(instance_id)
        .filter(|spawn| spawn.source_guid != 0 && spawn.respawn_pending(ctx))
        .map(|spawn| SavedRespawn {
            source: spawn.source_guid,
            at: spawn.respawn_at,
        })
        .collect();
    let objects = ctx
        .db
        .game_gameobject()
        .by_cell()
        .filter((run.map_id, instance_id))
        .filter(|object| {
            object.despawned && object.respawn_at_micros > crate::time::now_micros(ctx)
        })
        .map(|object| SavedRespawn {
            source: crate::gameobject::respawn_key(ctx, &object),
            at: Timestamp::from_micros_since_unix_epoch(object.respawn_at_micros as i64),
        })
        .collect();
    let depleted = crate::gameobject::depleted_chests(ctx, instance_id);
    ctx.db.game_unloaded_run().insert(UnloadedRun {
        depleted_chests: (!depleted.is_empty()).then_some(depleted),
        blackwing: blackwing_lair::snapshot(ctx, run.map_id, instance_id),
        instance_id,
        creatures,
        objects,
        blackwing_done: run.blackwing_done,
        molten_core_progress: run.molten_core_progress,
    });
    teardown_instance_inner(ctx, &run, false);
    ctx.db.game_instance().instance_id().update(run);
}

/// A permanent bind must never fall through to a new run. Recreate a missing
/// lease only from a matching live save and its unloaded population. An id
/// alone cannot tell us which bosses are dead.
pub(crate) fn restore_saved_run(ctx: &ReducerContext, map: u32, instance: u64) -> bool {
    if crate::raid_lockout::save_of(ctx, map, instance).is_none() {
        return false;
    }
    let instances = ctx.db.game_instance();
    if let Some(run) = instances.instance_id().find(instance) {
        return run.map_id == map && !run.reset_requested;
    }
    let Some(snapshot) = ctx.db.game_unloaded_run().instance_id().find(instance) else {
        return false;
    };
    instances.insert(GameInstance {
        instance_id: instance,
        map_id: map,
        party_id: 0,
        created_at: crate::time::now(ctx),
        last_empty_at_micros: 0,
        reset_requested: false,
        holder_guid: 0,
        blackwing_done: snapshot.blackwing_done,
        molten_core_progress: snapshot.molten_core_progress,
    });
    true
}

pub(crate) fn load_run(ctx: &ReducerContext, map: u32, instance: u64) -> Result<(), String> {
    let unloaded = ctx.db.game_unloaded_run();
    let Some(snapshot) = unloaded.instance_id().find(instance) else {
        return Ok(());
    };
    let run = live_instance_for(ctx, instance, map).ok_or("the run is no longer available")?;
    let deadlines = snapshot
        .creatures
        .into_iter()
        .chain(snapshot.objects)
        .filter(|row| row.at > crate::time::now(ctx))
        .map(|row| (row.source, row.at))
        .collect();
    populate_instance(
        ctx,
        instance,
        map,
        &deadlines,
        snapshot.depleted_chests.as_deref().unwrap_or_default(),
    )?;
    if let Some(blackwing) = snapshot.blackwing {
        blackwing.restore(ctx, instance);
    }
    unloaded.instance_id().delete(instance);
    ctx.db.game_instance().instance_id().update(GameInstance {
        last_empty_at_micros: 0,
        ..run
    });
    Ok(())
}

/// Creates the Instance and, on a database that hosts populations, copies its population;
/// `instance_id` 0 allocates a fresh id.
pub(crate) fn create_instance(
    ctx: &ReducerContext,
    instance_id: u64,
    map_id: u32,
    party_id: u64,
) -> Result<u64, String> {
    let inst = ctx.db.game_instance().insert(GameInstance {
        instance_id,
        map_id,
        party_id,
        created_at: crate::time::now(ctx),
        last_empty_at_micros: 0,
        reset_requested: false,
        holder_guid: 0,
        blackwing_done: 0,
        molten_core_progress: 0,
    });
    let instance_id = inst.instance_id;

    if !hosts_instance_populations(ctx) {
        log::info!(
            "create_instance: instance {instance_id} map {map_id} party {party_id} — LEASE only \
             (game_config.hosts_instances is off: this database does not host instance populations)"
        );
        return Ok(instance_id);
    }

    populate_instance(ctx, instance_id, map_id, &HashMap::new(), &[])?;
    Ok(instance_id)
}

fn population_slots(occupied: impl Iterator<Item = (u32, u64)>) -> HashMap<u32, u64> {
    let mut slots = HashMap::<u32, u64>::new();
    for (entry, guid) in occupied {
        if guid & INSTANCE_POP_LOW_BAND != 0 {
            let slot = slots.entry(entry).or_default();
            *slot = (*slot).max(guid & (INSTANCE_POP_LOW_BAND - 1));
        }
    }
    slots
}

fn populate_creatures(
    ctx: &ReducerContext,
    instance_id: u64,
    map_id: u32,
    deadlines: &HashMap<u64, Timestamp>,
) -> Result<u32, String> {
    // An event can change an earlier copy's entry. Snapshot all reservations before the first spawn.
    let entities = ctx.db.game_world_entity();
    let live = entities
        .iter()
        .filter(|unit| !unit.is_player() && unit.entry != 0)
        .map(|unit| (unit.entry, unit.guid));
    let copies = ctx
        .db
        .game_creature_spawn()
        .by_instance()
        .filter(1u64..)
        .map(|spawn| (spawn.entry, spawn.guid));
    let mut max_band_low = population_slots(live.chain(copies));
    let mut next_waypoint_id = None;

    let tracked_wave_guids: std::collections::HashSet<u64> = ctx
        .db
        .game_encounter_spawn()
        .iter()
        .map(|t| t.guid)
        .collect();
    let mut spawns: Vec<crate::CreatureSpawn> = ctx
        .db
        .game_creature_spawn()
        .by_map_instance()
        .filter((map_id, 0u64))
        .filter(|s| !tracked_wave_guids.contains(&s.guid))
        .collect();
    let templates = ctx.db.game_creature_template();
    spawns.sort_unstable_by_key(|s| s.guid);
    let mut spawned = 0u32;
    for mut copy in spawns {
        let source = copy.guid;
        copy.instance_id = instance_id;
        copy.source_guid = source;
        let Some(entry) = crate::creatures::population::entry_for_spawn(ctx, &copy) else {
            continue;
        };
        copy.entry = entry;
        let Some(tmpl) = templates.entry().find(entry) else {
            continue;
        };
        let slot = max_band_low.entry(entry).or_default();
        copy.guid = population_guid(ctx, slot, entry)?;
        copy.life_seq = 1;
        copy.respawn_at = crate::time::timer_never(ctx);
        copy.despawn_at = crate::time::timer_never(ctx);
        // A hidden copy waits with its respawn off until its event or encounter reveals it.
        let entity = if let Some(&at) = deadlines.get(&source) {
            copy.respawn_at = at;
            None
        } else if copy.spawn_flags & lyracore_shared::constants::creature_spawn_flags::DISABLED != 0
            || !crate::game_events::spawn_shows(ctx, source)
            || crate::encounter::dungeons::hidden(ctx, &copy)
            || blackwing_lair::blocks_respawn(ctx, &copy)
            || molten_core::blocks_respawn(ctx, &copy)
        {
            None
        } else if !crate::creatures::linking::can_spawn(ctx, &copy) {
            copy.life_seq = 0;
            copy.respawn_at = crate::time::now(ctx);
            None
        } else {
            Some(crate::creatures::build_creature_entity(
                ctx,
                &copy,
                &tmpl,
                ctx.random(),
                instance_id,
            ))
        };
        let copied_guid = copy.guid;
        ctx.db.game_creature_spawn().insert(copy);
        copy_spawn_waypoints(ctx, source, copied_guid, &mut next_waypoint_id)?;
        if let Some(entity) = entity {
            spawned += u32::from(crate::creatures::spawn::try_insert_creature_entity(
                ctx, entity,
            ));
        }
    }

    Ok(spawned)
}

fn populate_instance(
    ctx: &ReducerContext,
    instance_id: u64,
    map_id: u32,
    deadlines: &HashMap<u64, Timestamp>,
    depleted_chests: &[u128],
) -> Result<(), String> {
    // Restore reservations before the first selection or visibility update.
    if !depleted_chests.is_empty() {
        crate::gameobject::restore_depleted_chests(ctx, instance_id, depleted_chests);
    }
    let _viewers = crate::aoi::populating(ctx, map_id, instance_id);
    let spawned = crate::vmap::with_query_cache(|| {
        let _colliders = crate::go_collider::placing();
        let _reads = crate::pass::hold_reads();
        let _recipients = crate::native::hold_recipients();
        let _ranks = crate::spell::spellbook::hold_ranks();
        crate::creatures::eventai::with_definition_cache(|| {
            populate_creatures(ctx, instance_id, map_id, deadlines)
        })
    })?;
    let templates = ctx.db.game_gameobject_template();
    let mut first_go_seq = 1;
    let mut sources = Vec::new();
    // Copy IDs span all maps and follow the GUIDs of their sources.
    for object in ctx.db.game_gameobject().iter() {
        if object.guid & crate::gameobject::POOL_TAG != 0 {
            continue;
        }
        if object.guid & GO_COPY_BAND != 0 {
            if crate::gameobject::is_gameobject_guid(object.guid) {
                first_go_seq = first_go_seq.max((object.guid & (GO_COPY_BAND - 1)) + 1);
            }
        } else if object.map_id == map_id
            && object.instance_id == 0
            && !crate::gameobject::script::is_summon(object.guid)
            && templates.entry().find(object.template_entry).is_some()
        {
            sources.push(object);
        }
    }
    sources.sort_unstable_by_key(|object| object.guid);
    let mut copied = 0u32;
    for (next_go_seq, src) in (first_go_seq..).zip(&sources) {
        let depleted = !depleted_chests.is_empty()
            && crate::gameobject::raid_chest_depleted(
                ctx,
                instance_id,
                src.guid,
                src.template_entry,
            );
        let copy = crate::gameobject::GameObject {
            guid: crate::gameobject::gameobject_guid(GO_COPY_BAND | next_go_seq),
            template_entry: src.template_entry,
            map_id: src.map_id,
            x: src.x,
            y: src.y,
            z: src.z,
            orientation: src.orientation,
            state: src.state,
            created_at: crate::time::now(ctx),
            respawn_at_micros: deadlines
                .get(&src.guid)
                .filter(|_| !depleted)
                .map_or(0, |at| at.to_micros_since_unix_epoch() as u64),
            instance_id,
            grid_x: 0,
            grid_y: 0,
            cell: 0,
            rotation_0: src.rotation_0,
            rotation_1: src.rotation_1,
            rotation_2: src.rotation_2,
            rotation_3: src.rotation_3,
            animation_progress: src.animation_progress,
            respawn_min_secs: src.respawn_min_secs,
            respawn_max_secs: src.respawn_max_secs,
            spawn_flags: src.spawn_flags,
            // A copy its Game Events hide waits hidden, so a later start shows it in this run.
            despawned: depleted
                || deadlines.contains_key(&src.guid)
                || crate::gameobject::starts_hidden(ctx, src.guid)
                || crate::areatrigger::darkmoon_chest(map_id, src.template_entry)
                || !crate::game_events::spawn_shows(ctx, src.guid),
        }
        .spawn(ctx);
        let Some(copy) = copy else { continue };
        crate::gameobject::link_copy(ctx, &copy, src.guid);
        copied += 1;
    }
    crate::gameobject::arm_instance_pools(ctx, map_id, instance_id, deadlines);

    log::info!(
        "populate_instance: instance {instance_id} map {map_id} — {spawned} creatures, {copied} GO copies"
    );
    Ok(())
}

#[reducer]
pub fn ensure_instance(
    ctx: &ReducerContext,
    instance_id: u64,
    map_id: u32,
    party_id: u64,
    request_actor: crate::account_ownership::SessionActor,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::account_ownership::require_actor(ctx, request_actor)?;
    if instance_id == 0 {
        return Err("instance 0 is the open world — it is never mirrored".to_string());
    }
    if let Some(mut existing) = ctx.db.game_instance().instance_id().find(instance_id) {
        if existing.map_id != map_id {
            return Err(format!(
                "instance {instance_id} already exists here on map {} — refusing to mirror it as \
                 map {map_id} (two shards allocated the same id, which the shared realm index is \
                 meant to prevent)",
                existing.map_id
            ));
        }
        if existing.party_id == party_id {
            return Ok(());
        }
        if party_id != 0 && instance_is_ownerless(ctx, existing.party_id) {
            existing.party_id = party_id;
            existing.holder_guid = 0;
            ctx.db.game_instance().instance_id().update(existing);
            return Ok(());
        }
        return Err(format!(
            "instance {instance_id} belongs to party {}, not party {party_id}",
            existing.party_id
        ));
    }
    let id = create_instance(ctx, instance_id, map_id, party_id)?;
    log::info!("ensure_instance: mirrored instance {id} (map {map_id}, party {party_id})");
    Ok(())
}

// Keep the lease for later party arrivals and refuse eviction while a Character remains inside.
#[reducer]
pub fn evict_instance_population(
    ctx: &ReducerContext,
    instance_id: u64,
    request_actor: crate::account_ownership::SessionActor,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::account_ownership::require_actor(ctx, request_actor)?;
    if instance_id == 0 {
        return Err("instance 0 is the open world — it is never evicted".to_string());
    }
    retire_instance(ctx, instance_id, false);
    Ok(())
}

/// DungeonPersistentState::CanBeUnload keeps the run while the group
/// or a solo player still has a bind, even before the first raid boss dies.
fn keep_raid_state(ctx: &ReducerContext, run: &GameInstance) -> bool {
    if run.reset_requested {
        return false;
    }
    if crate::raid_lockout::keeps_run(ctx, run.instance_id) {
        return true;
    }
    if !crate::raid_lockout::ensure_raid_reset(ctx, run.map_id) {
        return false;
    }
    if run.party_id != 0 {
        return !instance_is_ownerless(ctx, run.party_id);
    }
    // The solo binding travels with its Character. This host still owns
    // the empty raid until the player relinquishes it or the map resets.
    if run.holder_guid != 0 && crate::peer::realm_shard(ctx).is_some() {
        return true;
    }
    ctx.db
        .game_instance_binding()
        .by_instance()
        .filter(run.instance_id)
        .any(|binding| {
            binding.map_id == run.map_id
                && !held_by_another(run, binding.character_guid)
                && binding_is_local(ctx, run.map_id, binding.world)
        })
}

#[reducer]
pub fn reap_instances(ctx: &ReducerContext, _schedule: InstanceReaperSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let instances: Vec<GameInstance> = ctx.db.game_instance().iter().collect();
    if instances.is_empty() {
        return;
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let reap_after = empty_reap_micros(hosts_instance_populations(ctx));
    // A reset can succeed as soon as the last Character leaves. Keep the map until
    // the pet pass has moved its pet to the destination or dismissed it.
    let occupied = occupied_by(ctx, holds_population);
    let mut reaped = 0usize;
    for mut inst in instances {
        match occupancy_action(
            occupied.contains(&inst.instance_id),
            inst.last_empty_at_micros,
            inst.reset_requested,
            now,
            reap_after,
        ) {
            OccupancyAction::ClearStamp => {
                inst.last_empty_at_micros = 0;
                ctx.db.game_instance().instance_id().update(inst);
            }
            OccupancyAction::Stamp => {
                inst.last_empty_at_micros = now;
                ctx.db.game_instance().instance_id().update(inst);
            }
            OccupancyAction::Reap => {
                if reaped >= REAP_MAX_PER_FIRING {
                    continue;
                }
                if keep_raid_state(ctx, &inst) {
                    if unloaded(ctx, inst.instance_id) || !hosts_instance_populations(ctx) {
                        continue;
                    }
                    unload_run(ctx, inst);
                } else {
                    teardown_instance(ctx, inst.instance_id);
                }
                reaped += 1;
            }
            OccupancyAction::Wait => {}
        }
    }
}

fn holds_population(entity: &crate::WorldEntity) -> bool {
    entity.is_player() || crate::creatures::pet_power::is_character_pet(entity)
}

pub(crate) fn occupied_instances(ctx: &ReducerContext) -> HashSet<u64> {
    occupied_by(ctx, |e| e.is_player())
}

fn occupied_by(ctx: &ReducerContext, counts: impl Fn(&crate::WorldEntity) -> bool) -> HashSet<u64> {
    let entities = ctx.db.game_world_entity();
    let mut occupied: HashSet<u64> = entities
        .by_entry()
        .filter(0u32)
        .chain(entities.by_owner_guid().filter(1u64..))
        .filter(|e| e.instance_id != 0 && counts(e))
        .map(|e| e.instance_id)
        .collect();
    occupied.extend(
        crate::native::instance_shard::entering(ctx)
            .into_iter()
            .map(|(id, _, _)| id),
    );
    match crate::transfer::in_transit_instances(ctx) {
        Ok(claimed) => occupied.extend(claimed),
        Err(crate::transfer::TransferClaimReadLimit) => {
            occupied.extend(
                ctx.db
                    .game_instance()
                    .iter()
                    .map(|instance| instance.instance_id),
            );
        }
    }
    occupied
}

pub(crate) fn teardown_instance(ctx: &ReducerContext, instance_id: u64) {
    retire_instance(ctx, instance_id, true);
}

#[derive(Debug, PartialEq)]
enum Retirement {
    Preserve,
    Unload,
    Teardown,
}

fn retirement(saved: bool, unloaded: bool, populated: bool) -> Retirement {
    if !saved {
        Retirement::Teardown
    } else if unloaded || !populated {
        Retirement::Preserve
    } else {
        Retirement::Unload
    }
}

/// Explicit eviction and teardown must keep the same permanent state as the reaper.
fn retire_instance(ctx: &ReducerContext, instance_id: u64, delete_row: bool) {
    let Some(run) = ctx.db.game_instance().instance_id().find(instance_id) else {
        return;
    };
    match retirement(
        crate::raid_lockout::keeps_run(ctx, instance_id),
        unloaded(ctx, instance_id),
        hosts_instance_populations(ctx),
    ) {
        Retirement::Preserve => {}
        Retirement::Unload => {
            if players_in(ctx, run.map_id, instance_id).is_empty() {
                unload_run(ctx, run);
            }
        }
        Retirement::Teardown => teardown_instance_inner(ctx, &run, delete_row),
    }
}

fn teardown_instance_inner(ctx: &ReducerContext, run: &GameInstance, delete_row: bool) {
    let instance_id = run.instance_id;
    if instance_id == 0 {
        return;
    }
    let entities = ctx.db.game_world_entity();
    if entities
        .by_cell()
        .filter((run.map_id, instance_id))
        .any(|e| e.is_player())
    {
        log::warn!("teardown_instance: instance {instance_id} has live players — refused");
        return;
    }

    if delete_row {
        ctx.db.game_unloaded_run().instance_id().delete(instance_id);
    }
    crate::areatrigger::clear_instance_cooldowns(ctx, instance_id, unloaded(ctx, instance_id));
    crate::map_event::clear_instance(ctx, instance_id);
    crate::encounter::script::clear(ctx, instance_id);
    stratholme::clear_instance(ctx, instance_id);
    crate::gameobject::ossirian::clear(ctx, instance_id);
    crate::creatures::onyxia::clear(ctx, instance_id);
    crate::creatures::blackwing::clear(ctx, instance_id);
    crate::creatures::brood_afflictions::clear(ctx, instance_id);
    crate::creatures::patrol::clear_groups(ctx, instance_id);
    crate::creatures::students::clear(ctx, instance_id);
    crate::creatures::nefarian::clear(ctx, instance_id);
    molten_core::ragnaros::clear_instance(ctx, instance_id);
    crate::encounter::dungeons::naxxramas::clear(ctx, instance_id);
    let doomed: Vec<u64> = entities
        .by_cell()
        .filter((run.map_id, instance_id))
        .filter(|e| !e.is_player())
        .map(|e| e.guid)
        .collect();
    for guid in &doomed {
        crate::creatures::despawn_creature_entity(ctx, *guid);
    }

    let spawns = ctx.db.game_creature_spawn();
    let copies: Vec<_> = spawns.by_instance().filter(instance_id).collect();
    for spawn in copies {
        remove_spawn_waypoints(ctx, spawn.guid);
        crate::items::vendor_stock::forget(ctx, spawn.guid);
        spawns.guid().delete(spawn.guid);
    }
    if !unloaded(ctx, instance_id) {
        crate::creatures::population::clear_instance(ctx, instance_id);
    }

    // Player corpses outlive the Instance; see docs/instance-lifecycle.md before deleting them here.
    let gos = ctx.db.game_gameobject();
    let copies: Vec<u64> = gos
        .by_cell()
        .filter((run.map_id, instance_id))
        .map(|g| g.guid)
        .collect();
    for guid in &copies {
        crate::loot::reap_corpse_loot_family(ctx, *guid);
        crate::gameobject::unlink_copy(ctx, *guid);
        crate::GameObject::delete(ctx, guid);
    }
    crate::gameobject::forget_instance_pools(ctx, instance_id);

    crate::creatures::cancel_relay_runs_for_instance(ctx, instance_id);
    crate::encounter::sweep_encounter_state(ctx, instance_id);

    let sched = ctx.db.game_creature_move_schedule();
    let ticks: Vec<u64> = sched
        .iter()
        .filter(|r| r.instance_id == instance_id)
        .map(|r| r.scheduled_id)
        .collect();
    for id in ticks {
        sched.scheduled_id().delete(id);
    }

    // Remove bindings and the Instance last; population must never outlive its parent row.
    if !delete_row {
        log::info!(
            "teardown_instance: instance {instance_id} population EVICTED ({} entities, {} GO \
             copies) — row + bindings kept for later party arrivals",
            doomed.len(),
            copies.len()
        );
        return;
    }
    let bindings = ctx.db.game_instance_binding();
    let stale: Vec<u64> = bindings
        .by_instance()
        .filter(&instance_id)
        .filter(|binding| binding_is_local(ctx, binding.map_id, binding.world))
        .map(|b| b.id)
        .collect();
    for id in stale {
        bindings.id().delete(id);
    }
    crate::raid_lockout::forget_run(ctx, instance_id);
    ctx.db.game_instance().instance_id().delete(instance_id);
    log::info!(
        "teardown_instance: instance {instance_id} reaped ({} entities, {} GO copies)",
        doomed.len(),
        copies.len()
    );
}

/// vmangos `MapPersistentStateManager::_ResetOrWarnAll`: every run of the map ends and loses its
/// bindings on this Shard, and whoever stands in one goes home.
pub(crate) fn reset_runs_of_map(ctx: &ReducerContext, map_id: u32) {
    let runs: Vec<GameInstance> = ctx.db.game_instance().by_map().filter(&map_id).collect();
    let bindings = ctx.db.game_instance_binding();
    for mut run in runs {
        for binding in bindings
            .by_instance()
            .filter(&run.instance_id)
            .filter(|b| b.map_id == map_id && binding_is_local(ctx, b.map_id, b.world))
            .collect::<Vec<_>>()
        {
            bindings.id().delete(binding.id);
        }
        let inside = players_in(ctx, map_id, run.instance_id);
        if !run.reset_requested || run.blackwing_done != 0 || run.molten_core_progress != 0 {
            run.molten_core_progress = 0;
            run.blackwing_done = 0;
            run.reset_requested = true;
            ctx.db.game_instance().instance_id().update(run);
        }
        for guid in inside {
            if let Err(refusal) = crate::character::recall_to_home(ctx, guid) {
                log::warn!("Raid Reset of map {map_id} left {guid} inside: {refusal}");
            }
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub(crate) struct ResetBinding {
    pub map: u32,
    pub instance: u64,
    pub world: Option<spacetimedb::Identity>,
}

fn solo_reset_includes(current_map: Option<u32>, bound_map: u32) -> bool {
    current_map != Some(bound_map)
}

/// The Instances a solo reset asks about. vmangos `Player::ResetInstances` passes over the map the
/// Character is on.
pub(crate) fn reset_bindings(ctx: &ReducerContext, guid: u64) -> Vec<ResetBinding> {
    let here = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .map(|entity| entity.map_id);
    ctx.db
        .game_instance_binding()
        .by_character()
        .filter(guid)
        .filter(|binding| solo_reset_includes(here, binding.map_id))
        .map(|binding| ResetBinding {
            map: binding.map_id,
            instance: binding.instance_id,
            world: binding.world,
        })
        .collect()
}

#[derive(spacetimedb::SpacetimeType)]
pub(crate) enum ResetFailure {
    Occupied,
    Offline,
}

#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct ResetOutcome {
    pub map: u32,
    pub failure: Option<ResetFailure>,
}

pub(crate) fn reset_instances(
    ctx: &ReducerContext,
    guid: u64,
    bindings: &[ResetBinding],
    offline: bool,
) -> Vec<ResetOutcome> {
    let group = crate::group::group_of(ctx, guid)
        .and_then(|member| ctx.db.game_group().group_id().find(member.group_id));
    if group
        .as_ref()
        .is_some_and(|group| group.leader_guid != guid)
    {
        return Vec::new();
    }
    let candidates: Vec<_> = if let Some(group) = group {
        ctx.db
            .game_instance()
            .by_party()
            .filter(group.group_id)
            .collect()
    } else {
        bindings
            .iter()
            .filter(|binding| binding_is_local(ctx, binding.map, binding.world))
            .filter_map(|binding| {
                ctx.db
                    .game_instance()
                    .instance_id()
                    .find(binding.instance)
                    .filter(|instance| {
                        instance.map_id == binding.map
                            && instance_is_ownerless(ctx, instance.party_id)
                            && !held_by_another(instance, guid)
                    })
            })
            .collect()
    };
    let occupied = occupied_instances(ctx);
    let mut results = Vec::new();
    for mut instance in candidates {
        if instance.reset_requested
            || !resettable_map(instance.map_id)
            || !crate::native::directory::owns_map(ctx, instance.map_id)
        {
            continue;
        }
        let failure = if offline {
            Some(ResetFailure::Offline)
        } else if occupied.contains(&instance.instance_id) {
            Some(ResetFailure::Occupied)
        } else {
            None
        };
        let accepted = failure.is_none();
        results.push(ResetOutcome {
            map: instance.map_id,
            failure,
        });
        if accepted {
            instance.reset_requested = true;
            ctx.db.game_instance().instance_id().update(instance);
        }
    }
    results
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn apply_reset_instances(ctx: &ReducerContext, guid: u64) -> Result<u32, String> {
    let results = reset_instances(ctx, guid, &reset_bindings(ctx, guid), false);
    let flagged = results
        .iter()
        .filter(|result| result.failure.is_none())
        .count() as u32;
    if flagged == 0 {
        Err("no unoccupied instance eligible for reset".to_string())
    } else {
        Ok(flagged)
    }
}

#[derive(Clone, Copy)]
struct RemovalStanding {
    instance_id: u64,
    group_id: u64,
    in_world: bool,
}

fn instance_removal_standing(
    ctx: &ReducerContext,
    character_guid: u64,
    leaving: bool,
) -> Option<RemovalStanding> {
    let character = crate::helpers::character_by_guid(ctx, character_guid)?;
    let entity = ctx.db.game_world_entity().guid().find(character_guid);
    let (map_id, instance_id) = match &entity {
        Some(_) if !character.online => return None,
        Some(entity) => (entity.map_id, entity.instance_id),
        None => (character.map_id, character.pending_instance_id),
    };
    let run = ctx
        .db
        .game_instance()
        .instance_id()
        .find(instance_id)
        .filter(|instance| instance.map_id == map_id);
    let own_group = crate::group::group_of(ctx, character_guid).map(|member| member.group_id);
    let theirs = run.as_ref().is_none_or(|run| {
        let holder = (run.holder_guid != 0).then(|| {
            let group = crate::group::group_of(ctx, run.holder_guid).map(|member| member.group_id);
            (run.holder_guid, group)
        });
        // Group::_homebindIfInstance exempts only permanent binds. A solo
        // bind handed to the departing leader still routes a later visit.
        let departing_holder = run.holder_guid == character_guid
            && own_group.is_none()
            && (leaving
                || ctx
                    .db
                    .game_instance_removal()
                    .character_guid()
                    .find(character_guid)
                    .is_some_and(|timer| timer.instance_id == instance_id));
        (!departing_holder && run_is_theirs(run.party_id, holder, character_guid, own_group))
            || own_group.is_some_and(|group| {
                crate::raid_lockout::group_run(ctx, group, map_id) == Some(instance_id)
            })
            || crate::raid_lockout::holds_lockout(ctx, character_guid, run.instance_id)
    });
    instance_removal_due(
        map_id,
        instance_id,
        theirs,
        crate::auth::gm_level(ctx, character.account_id),
    )
    .then_some(RemovalStanding {
        instance_id,
        group_id: run.map_or(0, |run| run.party_id),
        in_world: entity.is_some(),
    })
}

fn adopt_for_regrouped_member(ctx: &ReducerContext, character_guid: u64) -> Option<u64> {
    let standing = instance_removal_standing(ctx, character_guid, false)
        .filter(|standing| standing.group_id != 0)?;
    let own_group = crate::group::group_of(ctx, character_guid)?.group_id;
    adopt_instance_for_party(ctx, standing.instance_id, own_group).then_some(own_group)
}

pub(crate) fn reconcile_instance_removal(ctx: &ReducerContext, character_guid: u64) {
    reconcile_removal(ctx, character_guid, false);
}

pub(crate) fn left_group_in_instance(ctx: &ReducerContext, character_guid: u64) {
    reconcile_removal(ctx, character_guid, true);
}

fn reconcile_removal(ctx: &ReducerContext, character_guid: u64, leaving: bool) {
    if let Some(group_id) = adopt_for_regrouped_member(ctx, character_guid) {
        reconcile_group_members(ctx, group_id);
        return;
    }
    let removals = ctx.db.game_instance_removal();
    let running = removals.character_guid().find(character_guid);
    let standing = instance_removal_standing(ctx, character_guid, leaving);
    if let (Some(row), Some(standing)) = (&running, standing) {
        if row.instance_id == standing.instance_id {
            return;
        }
    }
    if let Some(row) = running {
        InstanceRemoval::delete(ctx, row.character_guid);
    }
    if let Some(standing) = standing.filter(|standing| standing.in_world) {
        let due = crate::time::now(ctx).to_micros_since_unix_epoch() + INSTANCE_REMOVAL_MICROS;
        InstanceRemoval {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(
                ctx,
                Timestamp::from_micros_since_unix_epoch(due),
            ),
            character_guid,
            instance_id: standing.instance_id,
            group_id: standing.group_id,
        }
        .insert(ctx);
    }
}

fn reconcile_group_members(ctx: &ReducerContext, group_id: u64) {
    for member in crate::group::members_of(ctx, group_id) {
        reconcile_instance_removal(ctx, member.character_guid);
    }
}

#[reducer]
pub fn expire_instance_removal(
    ctx: &ReducerContext,
    removal: InstanceRemoval,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".to_string());
    }
    fire_instance_removal(ctx, &removal);
    Ok(())
}

pub(crate) fn fire_instance_removal(ctx: &ReducerContext, removal: &InstanceRemoval) {
    let removals = ctx.db.game_instance_removal();
    if removals
        .character_guid()
        .find(removal.character_guid)
        .is_none_or(|running| running.scheduled_id != removal.scheduled_id)
    {
        return;
    }
    let standing = instance_removal_standing(ctx, removal.character_guid, false);
    InstanceRemoval::delete(ctx, removal.character_guid);
    if let Some(group_id) = adopt_for_regrouped_member(ctx, removal.character_guid) {
        reconcile_group_members(ctx, group_id);
        return;
    }
    match standing {
        Some(standing) if standing.instance_id == removal.instance_id => {
            if let Err(refusal) = crate::character::recall_to_home(ctx, removal.character_guid) {
                log::warn!(
                    "Instance Removal of {} refused, rearmed: {refusal}",
                    removal.character_guid
                );
                left_group_in_instance(ctx, removal.character_guid);
            }
        }
        _ => reconcile_instance_removal(ctx, removal.character_guid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_entrances_are_outside_their_dungeon() {
        for dungeon in BOOTSTRAP_DUNGEONS {
            assert!(is_dungeon_map(dungeon.map_id));
            assert!(!is_dungeon_map(dungeon.entrance.0));
        }
    }

    fn bound(instance_id: u64, party_id: u64) -> Option<BoundRun> {
        Some(BoundRun {
            instance_id,
            party_id,
        })
    }

    #[test]
    fn login_checks_the_saved_run_after_the_party_changes() {
        for (personal, party, allowed) in [
            (None, None, false),
            (None, Some(1), true),
            (None, Some(2), false),
            (Some(2), Some(1), false),
            (Some(1), Some(2), true),
            (Some(1), None, true),
        ] {
            assert_eq!(login_matches_run(1, personal, || party), allowed);
        }
    }

    #[test]
    fn the_go_back_trigger_must_land_on_the_selected_continent() {
        assert!(exit_destination(Some(0), 0));
        assert!(!exit_destination(Some(0), 1));
        assert!(!exit_destination(Some(1), 0));
        assert!(exit_destination(Some(1), 1));
        assert!(!exit_destination(None, 36));
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn a_reset_naxxramas_save_has_a_fixed_exit_without_a_portal() {
        assert_eq!(
            missing_login_exit(533),
            Some((0, 3362.15, -3379.35, 144.782, 6.28319))
        );
        assert_eq!(missing_login_exit(531), None);
    }

    #[test]
    fn a_character_without_a_run_starts_a_fresh_one() {
        assert_eq!(route_instance(None, None, None), InstanceRoute::Create);
    }

    #[test]
    fn a_solo_run_takes_its_holder_back() {
        assert_eq!(
            route_instance(None, bound(7, 0), None),
            InstanceRoute::Own(7)
        );
    }

    #[test]
    fn the_groups_run_comes_before_a_members_solo_run() {
        assert_eq!(
            route_instance(None, bound(7, 0), Some(9)),
            InstanceRoute::Party(9)
        );
        assert_eq!(route_instance(None, None, Some(9)), InstanceRoute::Party(9));
    }

    #[test]
    fn a_binding_to_a_groups_run_starts_a_fresh_run_outside_that_group() {
        assert_eq!(
            route_instance(None, bound(7, 42), None),
            InstanceRoute::Create
        );
    }

    #[test]
    fn a_binding_to_a_former_groups_run_gives_way_to_the_new_groups_run() {
        assert_eq!(
            route_instance(None, bound(7, 42), Some(9)),
            InstanceRoute::Party(9)
        );
    }

    #[test]
    fn a_saved_run_unloads_once_and_only_tears_down_after_reset() {
        assert_eq!(retirement(true, false, true), Retirement::Unload);
        assert_eq!(retirement(true, true, true), Retirement::Preserve);
        assert_eq!(retirement(true, false, false), Retirement::Preserve);
        assert_eq!(retirement(false, true, true), Retirement::Teardown);
        assert_eq!(
            route_instance(Some(17), None, None),
            InstanceRoute::Locked(17)
        );
    }

    #[test]
    fn a_raid_lockout_routes_before_the_groups_run_and_a_solo_run() {
        assert_eq!(
            route_instance(Some(3), bound(7, 0), Some(9)),
            InstanceRoute::Locked(3)
        );
        assert_eq!(
            route_instance(Some(3), None, None),
            InstanceRoute::Locked(3)
        );
    }

    #[test]
    fn only_living_members_of_the_fighting_group_are_refused() {
        assert!(raid_combat_refuses(true, 7, [8, 7].into_iter()));
        assert!(!raid_combat_refuses(false, 7, [7].into_iter()));
        assert!(!raid_combat_refuses(true, 7, [8].into_iter()));
        assert!(!raid_combat_refuses(true, 7, std::iter::empty()));
    }

    #[test]
    fn capacity_counts_pending_entrants_once_and_excludes_gms_and_self() {
        assert_eq!(
            player_count(1, [1, 2, 3], [1, 2, 4, 4, 5], |guid| matches!(guid, 3 | 5)),
            2
        );
        assert!(instance_full(player_count(1, [2], [3], |_| false), 2));
    }

    #[test]
    fn hourly_limit_allows_reentry_and_expires_after_the_full_hour() {
        let visits = [(1, 100), (2, 120), (3, 140), (4, 160), (5, 180)];
        assert!(hourly_limit_reached(visits.into_iter(), None, 3700));
        assert!(hourly_limit_reached(visits.into_iter(), Some(6), 3700));
        assert!(!hourly_limit_reached(visits.into_iter(), Some(5), 3700));
        assert!(!hourly_limit_reached(visits.into_iter(), None, 3701));
    }

    #[test]
    fn a_run_is_full_at_its_maps_player_limit() {
        assert!(!instance_full(39, 40));
        assert!(instance_full(40, 40));
        assert!(!instance_full(4, 5));
        assert!(instance_full(5, 5));
        assert!(
            instance_full(0, 0),
            "a zero limit excludes even the first entrant"
        );
        assert!(instance_full(100, 0));
    }

    #[test]
    fn a_reset_waits_for_the_departing_characters_pet_before_reaping() {
        let owner = 42;
        let mut pet =
            crate::helpers::tests::entity(crate::creatures::pet_guid_for(owner), 36, 1, 0, 0);
        pet.owner_guid = owner;
        assert!(!pet.is_player());
        let reap = |entity| {
            occupancy_action(
                holds_population(entity),
                0,
                true,
                60_000_000,
                INSTANCE_EMPTY_REAP_MICROS,
            )
        };
        assert_eq!(reap(&pet), OccupancyAction::Wait);
        let npc = crate::helpers::tests::entity(13, 36, 1, 0, 0);
        assert_eq!(reap(&npc), OccupancyAction::Reap);
    }

    #[test]
    fn occupancy_action_covers_stamp_clear_wait_and_both_reap_paths() {
        let now = 1_800_000_000_000_000i64;
        let t = empty_reap_micros(true);
        assert_eq!(t, INSTANCE_EMPTY_REAP_MICROS);
        assert_eq!(
            occupancy_action(true, now - 1, false, now, t),
            OccupancyAction::ClearStamp
        );
        assert_eq!(
            occupancy_action(true, 0, false, now, t),
            OccupancyAction::Wait
        );
        assert_eq!(
            occupancy_action(true, 0, true, now, t),
            OccupancyAction::Wait
        );
        assert_eq!(
            occupancy_action(false, 0, false, now, t),
            OccupancyAction::Stamp
        );
        let stamped = now - INSTANCE_EMPTY_REAP_MICROS;
        assert_eq!(
            occupancy_action(false, stamped + 1, false, now, t),
            OccupancyAction::Wait
        );
        assert_eq!(
            occupancy_action(false, stamped, false, now, t),
            OccupancyAction::Reap
        );
        assert_eq!(
            occupancy_action(false, 0, true, now, t),
            OccupancyAction::Reap
        );
        assert_eq!(
            occupancy_action(false, now - 1, true, now, t),
            OccupancyAction::Reap
        );
    }

    #[test]
    fn a_lease_only_database_holds_its_stub_rows_far_past_the_thirty_minute_run_timer() {
        let now = 1_800_000_000_000_000i64;
        let hosting = empty_reap_micros(true);
        let lease = empty_reap_micros(false);

        let entered = now - 40 * 60 * 1_000_000;
        assert_eq!(
            occupancy_action(false, entered, false, now, hosting),
            OccupancyAction::Reap
        );
        assert_eq!(
            occupancy_action(false, entered, false, now, lease),
            OccupancyAction::Wait,
            "a lease outlives a 30-minute run"
        );

        let longest_supported_run = 8 * 60 * 60 * 1_000_000i64;
        assert_eq!(
            occupancy_action(false, now - longest_supported_run, false, now, lease),
            OccupancyAction::Wait,
            "a lease outlives an 8-hour raid night"
        );

        let ancient = now - INSTANCE_LEASE_REAP_MICROS;
        assert_eq!(
            occupancy_action(false, ancient, false, now, lease),
            OccupancyAction::Reap
        );
        for t in [hosting, lease] {
            assert_eq!(
                occupancy_action(true, ancient, true, now, t),
                OccupancyAction::ClearStamp
            );
            assert_eq!(
                occupancy_action(true, 0, true, now, t),
                OccupancyAction::Wait
            );
        }
    }

    #[test]
    fn stranding_fallback_prefers_entrance_then_in_place_then_home() {
        assert_eq!(
            stranding_fallback(entrance_fallback(36), true),
            StrandingFallback::Entrance(0, -11080.0, 1520.0, 46.0, 0.0)
        );
        assert_eq!(
            stranding_fallback(None, false),
            StrandingFallback::InPlaceOpenWorld
        );
        assert_eq!(
            stranding_fallback(None, true),
            StrandingFallback::HearthstoneHome
        );
    }

    #[test]
    fn instance_removal_is_due_only_for_a_character_in_a_run_that_is_not_theirs() {
        assert!(instance_removal_due(36, 7, false, 0), "another's run");
        assert!(!instance_removal_due(36, 7, true, 0), "its own run");
        assert!(!instance_removal_due(36, 0, false, 0), "the open world");
        assert!(
            !instance_removal_due(0, 7, false, 0),
            "an instance of an open-world map is not a dungeon"
        );
        assert!(!instance_removal_due(36, 7, false, 1), "a GM");
    }

    fn run(party_id: u64, holder_guid: u64) -> GameInstance {
        GameInstance {
            instance_id: 7,
            map_id: 36,
            party_id,
            created_at: Timestamp::from_micros_since_unix_epoch(0),
            last_empty_at_micros: 0,
            reset_requested: false,
            holder_guid,
            blackwing_done: 0,
            molten_core_progress: 0,
        }
    }

    #[test]
    fn a_binding_routes_into_or_resets_a_solo_run_only_for_its_holder() {
        assert!(!held_by_another(&run(0, 1), 1), "the holder");
        assert!(
            held_by_another(&run(0, 2), 1),
            "a binding the leaver carried to the survivor's run"
        );
        assert!(
            !held_by_another(&run(0, 0), 1),
            "a solo run without a holder routes whoever is bound to it"
        );
        assert!(
            !held_by_another(&run(42, 2), 1),
            "a Group's run has no holder"
        );
    }

    #[test]
    fn a_groups_run_is_its_members_and_a_solo_run_is_its_holders_and_their_groups() {
        assert!(!run_is_theirs(42, None, 1, None), "left the Group");
        assert!(
            !run_is_theirs(42, None, 1, Some(43)),
            "joining another Group does not cancel"
        );
        assert!(run_is_theirs(42, None, 1, Some(42)), "a member");
        assert!(run_is_theirs(0, Some((1, None)), 1, None), "the holder");
        assert!(
            !run_is_theirs(0, Some((2, None)), 1, None),
            "the member who left a disbanded Group's run, now the survivor's"
        );
        assert!(
            run_is_theirs(0, Some((2, Some(42))), 1, Some(42)),
            "a member of the holder's Group"
        );
        assert!(
            !run_is_theirs(0, Some((2, Some(42))), 1, Some(43)),
            "a member of another Group"
        );
        assert!(
            run_is_theirs(0, None, 1, None),
            "a solo run nobody holds turns nobody out"
        );
    }

    #[test]
    fn only_a_raid_member_or_a_gm_enters_a_raid_map() {
        assert!(raid_refuses(false, false, 0), "solo or party");
        assert!(!raid_refuses(false, true, 0), "raid member");
        assert!(!raid_refuses(false, false, 1), "a GM");
        assert!(!raid_refuses(true, false, 0), "already inside");
    }

    #[test]
    fn solo_reset_skips_the_current_map_but_keeps_other_bindings() {
        assert!(!solo_reset_includes(Some(34), 34));
        assert!(solo_reset_includes(Some(34), 36));
        assert!(solo_reset_includes(Some(0), 34));
        assert!(solo_reset_includes(None, 34));
    }

    #[test]
    fn manual_reset_excludes_raids_but_includes_upper_blackrock_spire() {
        for map in [29, 36, 44, 229, 269, 429] {
            assert!(resettable_map(map));
        }
        for map in [0, 1, 30, 169, 249, 309, 409, 469, 509, 531, 533] {
            assert!(!resettable_map(map));
        }
    }

    #[test]
    fn an_event_template_does_not_reserve_the_next_entrys_low() {
        use lyracore_package_delta::packed_creature_spawn_guid as guid;
        let mut live = vec![(3, guid(3, 0x800003))];
        let dormant = [(3, guid(3, 0x800007)), (4, guid(4, 0x800009))];
        let mut slots = population_slots(live.iter().chain(&dormant).copied());
        let first = next_population_low(slots.entry(1).or_default(), |_| false).unwrap();
        // The event changes the first creature's entry to 2 but leaves 1 in its GUID.
        live.push((2, guid(1, first as u32)));
        let second = next_population_low(slots.entry(2).or_default(), |low| {
            live.iter().any(|&(_, id)| id == guid(2, low as u32))
        });
        assert_eq!(second, Some(0x800001));
        assert_eq!(slots[&3], 7);
        assert_eq!(slots[&4], 9);
    }

    #[test]
    fn instance_population_and_wave_allocators_never_share_a_low() {
        let mut lows = vec![1u64, 3, 150_000, 0x80_0001];
        let mut slot = 0;
        let population = next_population_low(&mut slot, |low| lows.contains(&low));
        assert_eq!(population, Some(0x80_0002));
        lows.push(0x80_0002);
        assert_eq!(
            crate::creatures::population::next_spawn_low(lows.into_iter()),
            150_001
        );
    }

    #[test]
    fn instance_population_lows_run_out_at_the_top_of_the_band() {
        let mut slot = 0x7F_FFFE;
        assert_eq!(next_population_low(&mut slot, |_| false), Some(0xFF_FFFF));
        assert_eq!(next_population_low(&mut slot, |_| false), None);
    }
}
