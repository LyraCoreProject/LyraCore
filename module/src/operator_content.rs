// The Operator Content API; read docs/operator-content-api.md before changing a contract.
mod characters;
mod creatures;
mod items;
pub(crate) mod spells;

use lyracore_package_delta::{
    is_operator_spawn_id, is_package_creature_id, is_package_gameobject_id,
    packed_creature_spawn_guid, packed_gameobject_spawn_guid, MAX_CREATURE_GUID_COMPONENT,
    OPERATOR_SPAWN_ID_CEIL, OPERATOR_SPAWN_ID_FLOOR,
};
use lyracore_shared::guid;
use lyracore_shared::terrain::cell_index;
use spacetimedb::{log, reducer, ReducerContext, SpacetimeType, Table};

use crate::creatures::population::game_creature_population_member;
use crate::creatures::{MOVEMENT_IDLE, MOVEMENT_RANDOM, MOVEMENT_WAYPOINT};
use crate::game_world_entity;
use crate::gameobject::{
    game_gameobject, game_gameobject_pool_member, game_gameobject_template, is_gameobject_guid,
    GameObject, GameObjectPoolMember, GO_COPY_BAND, POOL_TAG,
};
use crate::{
    game_creature_spawn, game_creature_spawn_map, game_creature_template, game_creature_waypoint,
    CreatureSpawn, CreatureSpawnMap, CreatureWaypoint,
};

// vmangos d9173eca LootMgr.cpp LootStore::LoadLootTable checks the condition on each row.
// Player::IsVendorItemVisible likewise reads the offer's own condition.
fn check_condition(ctx: &ReducerContext, id: u32) -> Result<(), String> {
    if id != 0 && crate::condition::stored(ctx, id).is_none() {
        return Err(format!("condition {id} does not exist"));
    }
    Ok(())
}

fn next_template_id(last: u32) -> Result<u32, String> {
    use lyracore_package_delta::ids::{OPERATOR_TEMPLATE_ID_CEIL, OPERATOR_TEMPLATE_ID_FLOOR};
    let next = last.saturating_add(1);
    if next > OPERATOR_TEMPLATE_ID_CEIL {
        return Err(format!(
            "the Operator Template Range ({OPERATOR_TEMPLATE_ID_FLOOR} to \
             {OPERATOR_TEMPLATE_ID_CEIL}) is exhausted"
        ));
    }
    Ok(next)
}

const MAX_SPAWN_EDITS: usize = 256;
const MAX_WAYPOINTS_PER_SPAWN: usize = 256;
const MAX_BATCH_WAYPOINTS: usize = 4096;

#[derive(SpacetimeType, Clone, Copy)]
pub struct CreatureSpawnPlacement {
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub movement_type: u8,
    pub respawn_secs: u32,
    pub rest: Option<CreatureSpawnRest>,
}

#[derive(SpacetimeType, Clone, Copy, Debug)]
pub struct CreatureSpawnRest {
    pub wander_distance: f32,
    pub respawn_max_secs: u32,
    pub spawn_flags: u32,
    pub health_percent: u8,
    pub mana_percent: u8,
    pub stand_state: u8,
    pub sheath_state: u8,
    pub emote_state: u32,
    pub mount_display_id: i32,
    pub aura_1: u32,
    pub aura_2: u32,
    pub aura_3: u32,
    pub aura_4: u32,
    pub has_addon: bool,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct CreatureSpawnCreate {
    pub entry: u32,
    pub placement: CreatureSpawnPlacement,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct CreatureSpawnUpdate {
    pub guid: u64,
    pub placement: CreatureSpawnPlacement,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct WaypointPoint {
    pub wait_ms: u32,
    pub orientation: f32,
    pub wander_yd: f32,
    pub script_id: u32,
    pub source_point: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureWaypoints {
    pub guid: u64,
    pub points: Vec<WaypointPoint>,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct GameObjectSpawnFields {
    pub template_entry: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub state: u8,
    pub rotation_0: f32,
    pub rotation_1: f32,
    pub rotation_2: f32,
    pub rotation_3: f32,
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct GameObjectSpawnUpdate {
    pub guid: u64,
    pub fields: GameObjectSpawnFields,
}

#[derive(SpacetimeType, Clone)]
pub enum SpawnEdit {
    CreateCreature(CreatureSpawnCreate),
    UpdateCreature(CreatureSpawnUpdate),
    DeleteCreature(u64),
    SetCreatureWaypoints(CreatureWaypoints),
    CreateGameObject(GameObjectSpawnFields),
    UpdateGameObject(GameObjectSpawnUpdate),
    DeleteGameObject(u64),
}

#[reducer]
pub fn operator_create_creature_spawn(
    ctx: &ReducerContext,
    entry: u32,
    placement: CreatureSpawnPlacement,
) -> Result<(), String> {
    apply_one(
        ctx,
        SpawnEdit::CreateCreature(CreatureSpawnCreate { entry, placement }),
    )
}

#[reducer]
pub fn operator_update_creature_spawn(
    ctx: &ReducerContext,
    guid: u64,
    placement: CreatureSpawnPlacement,
) -> Result<(), String> {
    apply_one(
        ctx,
        SpawnEdit::UpdateCreature(CreatureSpawnUpdate { guid, placement }),
    )
}

#[reducer]
pub fn operator_delete_creature_spawn(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    apply_one(ctx, SpawnEdit::DeleteCreature(guid))
}

#[reducer]
pub fn operator_set_creature_waypoints(
    ctx: &ReducerContext,
    guid: u64,
    points: Vec<WaypointPoint>,
) -> Result<(), String> {
    apply_one(
        ctx,
        SpawnEdit::SetCreatureWaypoints(CreatureWaypoints { guid, points }),
    )
}

#[reducer]
pub fn operator_create_gameobject(
    ctx: &ReducerContext,
    fields: GameObjectSpawnFields,
) -> Result<(), String> {
    apply_one(ctx, SpawnEdit::CreateGameObject(fields))
}

#[reducer]
pub fn operator_update_gameobject(
    ctx: &ReducerContext,
    guid: u64,
    fields: GameObjectSpawnFields,
) -> Result<(), String> {
    apply_one(
        ctx,
        SpawnEdit::UpdateGameObject(GameObjectSpawnUpdate { guid, fields }),
    )
}

#[reducer]
pub fn operator_delete_gameobject(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    apply_one(ctx, SpawnEdit::DeleteGameObject(guid))
}

/// Applies every edit in order in one transaction; any Refusal rolls back the whole batch.
#[reducer]
pub fn operator_apply_spawn_edits(
    ctx: &ReducerContext,
    edits: Vec<SpawnEdit>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch_size(&edits)?;
    let mut ids = SpawnIds::default();
    let mut changes = Vec::with_capacity(edits.len());
    for (index, edit) in edits.into_iter().enumerate() {
        changes.push(
            apply(ctx, &mut ids, edit).map_err(|reason| format!("spawn edit {index}: {reason}"))?,
        );
    }
    for change in changes {
        log_change(ctx, &change);
    }
    Ok(())
}

fn apply_one(ctx: &ReducerContext, edit: SpawnEdit) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let change = apply(ctx, &mut SpawnIds::default(), edit)?;
    log_change(ctx, &change);
    Ok(())
}

// Log only after every edit applied: a refused batch rolls back, but a log line stays.
fn log_change(ctx: &ReducerContext, change: &str) {
    log::info!("operator {} {change}", ctx.sender());
}

fn check_batch_size(edits: &[SpawnEdit]) -> Result<(), String> {
    if edits.len() > MAX_SPAWN_EDITS {
        return Err(format!(
            "a batch holds at most {MAX_SPAWN_EDITS} spawn edits, got {}",
            edits.len()
        ));
    }
    let points: usize = edits
        .iter()
        .map(|edit| match edit {
            SpawnEdit::SetCreatureWaypoints(route) => route.points.len(),
            _ => 0,
        })
        .sum();
    if points > MAX_BATCH_WAYPOINTS {
        return Err(format!(
            "a batch holds at most {MAX_BATCH_WAYPOINTS} waypoints, got {points}"
        ));
    }
    Ok(())
}

fn apply(ctx: &ReducerContext, ids: &mut SpawnIds, edit: SpawnEdit) -> Result<String, String> {
    match edit {
        SpawnEdit::CreateCreature(create) => create_creature(ctx, ids, create),
        SpawnEdit::UpdateCreature(update) => update_creature(ctx, update),
        SpawnEdit::DeleteCreature(guid) => delete_creature(ctx, guid),
        SpawnEdit::SetCreatureWaypoints(route) => set_waypoints(ctx, ids, route),
        SpawnEdit::CreateGameObject(fields) => create_gameobject(ctx, ids, fields),
        SpawnEdit::UpdateGameObject(update) => update_gameobject(ctx, update),
        SpawnEdit::DeleteGameObject(guid) => delete_gameobject(ctx, guid),
    }
}

// Each cursor holds the last identifier this transaction used, or None before the first scan.
#[derive(Default)]
struct SpawnIds {
    creature: Option<u32>,
    gameobject: Option<u32>,
    waypoint: Option<u64>,
}

impl SpawnIds {
    fn next_creature_spawn_id(&mut self, ctx: &ReducerContext) -> Result<u32, String> {
        let last = *self.creature.get_or_insert_with(|| {
            ctx.db
                .game_creature_spawn()
                .iter()
                .filter(|spawn| guid::is_creature(spawn.guid))
                .map(|spawn| guid::creature_spawn_id(spawn.guid))
                .filter(|&id| is_operator_spawn_id(id))
                .max()
                .unwrap_or(OPERATOR_SPAWN_ID_FLOOR - 1)
        });
        let next = next_operator_spawn_id(last)?;
        self.creature = Some(next);
        Ok(next)
    }

    fn next_gameobject_spawn_id(&mut self, ctx: &ReducerContext) -> Result<u32, String> {
        let last = *self.gameobject.get_or_insert_with(|| {
            ctx.db
                .game_gameobject()
                .iter()
                .filter(|go| is_gameobject_guid(go.guid))
                .filter_map(|go| u32::try_from(guid::low(go.guid)).ok())
                .filter(|&id| is_operator_spawn_id(id))
                .max()
                .unwrap_or(OPERATOR_SPAWN_ID_FLOOR - 1)
        });
        let next = next_operator_spawn_id(last)?;
        self.gameobject = Some(next);
        Ok(next)
    }

    fn next_waypoint_id(&mut self, ctx: &ReducerContext) -> Result<u64, String> {
        let last = *self.waypoint.get_or_insert_with(|| {
            ctx.db
                .game_creature_waypoint()
                .iter()
                .map(|waypoint| waypoint.id)
                .max()
                .unwrap_or(0)
        });
        let next = last.checked_add(1).ok_or("waypoint id exhausted")?;
        self.waypoint = Some(next);
        Ok(next)
    }
}

fn next_operator_spawn_id(last: u32) -> Result<u32, String> {
    let next = last.saturating_add(1);
    if next > OPERATOR_SPAWN_ID_CEIL {
        return Err(format!(
            "the Operator Spawn Range ({OPERATOR_SPAWN_ID_FLOOR} to {OPERATOR_SPAWN_ID_CEIL}) is exhausted"
        ));
    }
    Ok(next)
}

fn create_creature(
    ctx: &ReducerContext,
    ids: &mut SpawnIds,
    create: CreatureSpawnCreate,
) -> Result<String, String> {
    let CreatureSpawnCreate { entry, placement } = create;
    if entry > MAX_CREATURE_GUID_COMPONENT {
        return Err(format!(
            "creature entry {entry} does not fit a creature guid"
        ));
    }
    if ctx
        .db
        .game_creature_template()
        .entry()
        .find(entry)
        .is_none()
    {
        return Err(format!("creature template {entry} does not exist"));
    }
    check_creature_placement(ctx, &placement, None)?;
    let guid = packed_creature_spawn_guid(entry, ids.next_creature_spawn_id(ctx)?);
    let mut spawn = CreatureSpawn {
        guid,
        entry,
        map_id: placement.map_id,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
        respawn_at: crate::time::now(ctx),
        despawn_at: crate::time::now(ctx),
        movement_type: MOVEMENT_IDLE,
        ..crate::world_rows::defaulted(guid)
    };
    place_creature(ctx, &mut spawn, &placement);
    let created = describe_creature(&spawn);
    ctx.db
        .game_creature_spawn()
        .try_insert(spawn)
        .map_err(|e| format!("creature spawn {guid} cannot be inserted: {e}"))?;
    Ok(format!("created creature spawn {guid}: {created}"))
}

fn update_creature(ctx: &ReducerContext, update: CreatureSpawnUpdate) -> Result<String, String> {
    let CreatureSpawnUpdate { guid, placement } = update;
    let old = authored_creature_spawn(ctx, guid)?;
    check_creature_placement(ctx, &placement, Some(old.movement_type))?;
    retire_live_creature(ctx, guid);
    let mut spawn = old.clone();
    place_creature(ctx, &mut spawn, &placement);
    let updated = describe_creature(&spawn);
    ctx.db.game_creature_spawn().guid().update(spawn);
    Ok(format!(
        "updated creature spawn {guid}: {} -> {updated}",
        describe_creature(&old)
    ))
}

fn delete_creature(ctx: &ReducerContext, guid: u64) -> Result<String, String> {
    let old = authored_creature_spawn(ctx, guid)?;
    if let Some(member) = ctx
        .db
        .game_creature_population_member()
        .source_guid()
        .find(guid)
    {
        return Err(format!(
            "creature spawn {guid} is a member of population {}; the import owns the group",
            member.population_id
        ));
    }
    let route = ctx
        .db
        .game_creature_waypoint()
        .by_creature()
        .filter(guid)
        .count();
    retire_live_creature(ctx, guid);
    crate::instance::remove_spawn_copies(ctx, guid);
    crate::instance::remove_spawn_waypoints(ctx, guid);
    crate::items::vendor_stock::forget(ctx, guid);
    ctx.db.game_creature_spawn().guid().delete(guid);
    Ok(format!(
        "deleted creature spawn {guid}: {} with {route} waypoint(s)",
        describe_creature(&old)
    ))
}

fn set_waypoints(
    ctx: &ReducerContext,
    ids: &mut SpawnIds,
    route: CreatureWaypoints,
) -> Result<String, String> {
    let CreatureWaypoints { guid, points } = route;
    let spawn = authored_creature_spawn(ctx, guid)?;
    if points.len() > MAX_WAYPOINTS_PER_SPAWN {
        return Err(format!(
            "a patrol holds at most {MAX_WAYPOINTS_PER_SPAWN} waypoints, got {}",
            points.len()
        ));
    }
    for point in &points {
        check_position(point.x, point.y, point.z, point.orientation)?;
        if !point.wander_yd.is_finite() || point.wander_yd < 0.0 {
            return Err("waypoint wander distance must be finite and nonnegative".into());
        }
    }
    let waypoints = ctx.db.game_creature_waypoint();
    let mut old: Vec<CreatureWaypoint> = waypoints.by_creature().filter(guid).collect();
    old.sort_by_key(|waypoint| waypoint.id);
    retire_live_creature(ctx, guid);
    crate::instance::remove_spawn_waypoints(ctx, guid);
    let mut written = Vec::with_capacity(points.len());
    for point in points {
        written.push(waypoints.insert(point.row(ids.next_waypoint_id(ctx)?, guid)));
    }
    let mut respawned = spawn;
    rearm_respawn(ctx, &mut respawned);
    ctx.db.game_creature_spawn().guid().update(respawned);
    Ok(format!(
        "set the patrol of creature spawn {guid}: [{}] -> [{}]",
        describe_route(old.iter()),
        describe_route(written.iter())
    ))
}

fn create_gameobject(
    ctx: &ReducerContext,
    ids: &mut SpawnIds,
    fields: GameObjectSpawnFields,
) -> Result<String, String> {
    check_gameobject_fields(ctx, &fields)?;
    let guid = packed_gameobject_spawn_guid(ids.next_gameobject_spawn_id(ctx)?);
    let go = insert_gameobject(ctx, guid, &fields, (0, 0), 100, 0)?;
    Ok(format!(
        "created gameobject spawn {guid}: {}",
        describe_gameobject(&go)
    ))
}

fn gameobject_update_fields(
    ctx: &ReducerContext,
    old: &GameObject,
    mut fields: GameObjectSpawnFields,
) -> Result<GameObjectSpawnFields, String> {
    use crate::gameobject::{door_or_button_active, opened_phase, ChestPhase};
    use lyracore_shared::constants::go_type;

    if fields.state == old.state {
        let kind = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(old.template_entry)
            .map(|template| template.type_id);
        fields.state = match kind {
            Some(go_type::DOOR | go_type::BUTTON) if door_or_button_active(ctx, old.guid) => {
                u8::from(old.state == 0)
            }
            Some(go_type::DOOR | go_type::BUTTON) => old.state,
            _ if old.respawn_at_micros != 0 => 0,
            Some(go_type::CHEST) if opened_phase(ctx, old) == ChestPhase::Opened => 0,
            _ => old.state,
        };
    }
    check_gameobject_fields(ctx, &fields)?;
    Ok(fields)
}

fn update_gameobject(
    ctx: &ReducerContext,
    update: GameObjectSpawnUpdate,
) -> Result<String, String> {
    let GameObjectSpawnUpdate { guid, fields } = update;
    if let Some(member) = crate::gameobject::world_pool_member(ctx, guid) {
        return update_pool_member(ctx, guid, member, fields);
    }
    let old = authored_gameobject(ctx, guid)?;
    let fields = gameobject_update_fields(ctx, &old, fields)?;
    crate::gameobject::despawn_from_relay(ctx, guid)?;
    let respawn_range = (old.respawn_min_secs, old.respawn_max_secs);
    let go = insert_gameobject(
        ctx,
        guid,
        &fields,
        respawn_range,
        old.animation_progress,
        old.spawn_flags,
    )?;
    Ok(format!(
        "updated gameobject spawn {guid}: {} -> {}",
        describe_gameobject(&old),
        describe_gameobject(&go)
    ))
}

/// Moves an open-world pool member within its map and shows its object at once with the edit.
fn update_pool_member(
    ctx: &ReducerContext,
    guid: u64,
    mut member: GameObjectPoolMember,
    fields: GameObjectSpawnFields,
) -> Result<String, String> {
    let old = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("gameobject spawn {guid} does not exist"))?;
    if fields.map_id != member.map_id {
        return Err(format!(
            "gameobject {guid} is a member of pool {}; the import owns the pool's map",
            member.pool_id
        ));
    }
    let fields = gameobject_update_fields(ctx, &old, fields)?;
    member.template_entry = fields.template_entry;
    member.x = fields.x;
    member.y = fields.y;
    member.z = fields.z;
    member.orientation = fields.orientation;
    member.rotation_0 = fields.rotation_0;
    member.rotation_1 = fields.rotation_1;
    member.rotation_2 = fields.rotation_2;
    member.rotation_3 = fields.rotation_3;
    let pool_id = member.pool_id;
    let animation_progress = member.animation_progress;
    let spawn_flags = member.spawn_flags;
    let respawn_range = (member.respawn_min_secs, member.respawn_max_secs);
    ctx.db
        .game_gameobject_pool_member()
        .point_id()
        .update(member);
    crate::gameobject::despawn_from_relay(ctx, guid)?;
    let go = insert_gameobject(
        ctx,
        guid,
        &fields,
        respawn_range,
        animation_progress,
        spawn_flags,
    )?;
    Ok(format!(
        "updated gameobject {guid} of pool {pool_id}: {} -> {}",
        describe_gameobject(&old),
        describe_gameobject(&go)
    ))
}

fn delete_gameobject(ctx: &ReducerContext, guid: u64) -> Result<String, String> {
    if let Some(member) = crate::gameobject::world_pool_member(ctx, guid) {
        return Err(format!(
            "gameobject {guid} is a member of pool {}; the import owns the pool",
            member.pool_id
        ));
    }
    let old = authored_gameobject(ctx, guid)?;
    crate::gameobject::despawn_from_relay(ctx, guid)?;
    Ok(format!(
        "deleted gameobject spawn {guid}: {}",
        describe_gameobject(&old)
    ))
}

/// Only an instance-zero spawn row outside the Package band that is not itself a copy.
fn authored_creature_spawn(ctx: &ReducerContext, guid: u64) -> Result<CreatureSpawn, String> {
    if !guid::is_creature(guid) {
        return Err(format!("{guid} is not a creature spawn guid"));
    }
    if is_package_creature_id(guid::creature_spawn_id(guid)) {
        return Err(format!(
            "creature spawn {guid} is in the Package Creature Range"
        ));
    }
    let spawn = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("creature spawn {guid} does not exist"))?;
    if spawn.instance_id != 0 || spawn.source_guid != 0 {
        return Err(format!("{guid} is not an authored creature spawn"));
    }
    Ok(spawn)
}

/// Only an instance-zero row outside the pool and instance-copy bands and the Package band.
fn authored_gameobject(ctx: &ReducerContext, guid: u64) -> Result<GameObject, String> {
    if !is_gameobject_guid(guid) || guid & (POOL_TAG | GO_COPY_BAND) != 0 {
        return Err(format!("{guid} is not a gameobject spawn guid"));
    }
    if u32::try_from(guid::low(guid)).is_ok_and(is_package_gameobject_id) {
        return Err(format!(
            "gameobject spawn {guid} is in the Package Gameobject Range"
        ));
    }
    let go = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("gameobject spawn {guid} does not exist"))?;
    if go.instance_id != 0 {
        return Err(format!("{guid} is not an authored gameobject spawn"));
    }
    Ok(go)
}

fn check_creature_placement(
    ctx: &ReducerContext,
    placement: &CreatureSpawnPlacement,
    previous_movement: Option<u8>,
) -> Result<(), String> {
    check_position(placement.x, placement.y, placement.z, placement.orientation)?;
    if let Some(rest) = placement.rest {
        if !rest.wander_distance.is_finite()
            || rest.wander_distance < 0.0
            || (rest.respawn_max_secs != 0 && rest.respawn_max_secs < placement.respawn_secs)
            || !(1..=100).contains(&rest.health_percent)
            || rest.mana_percent > 100
            || rest.stand_state >= 9
            || rest.sheath_state >= 3
            || rest.mount_display_id < -1
        {
            return Err(
                "invalid creature wander distance, respawn range, resources or rest state".into(),
            );
        }
        for spell in [rest.aura_1, rest.aura_2, rest.aura_3, rest.aura_4] {
            if spell != 0 {
                creatures::check_spell(ctx, spell)?;
            }
        }
    }
    check_map(ctx, placement.map_id, placement.x, placement.y)?;
    match placement.movement_type {
        MOVEMENT_IDLE | MOVEMENT_RANDOM | MOVEMENT_WAYPOINT => Ok(()),
        3 if previous_movement == Some(3) => Ok(()),
        other => Err(format!(
            "cannot set movement type {other}: expected idle ({MOVEMENT_IDLE}), random ({MOVEMENT_RANDOM}) or \
             waypoint ({MOVEMENT_WAYPOINT})"
        )),
    }
}

fn check_gameobject_fields(
    ctx: &ReducerContext,
    fields: &GameObjectSpawnFields,
) -> Result<(), String> {
    check_position(fields.x, fields.y, fields.z, fields.orientation)?;
    let rotation = [
        fields.rotation_0,
        fields.rotation_1,
        fields.rotation_2,
        fields.rotation_3,
    ];
    if !rotation.iter().all(|value| value.is_finite()) {
        return Err("the rotation must be finite".to_string());
    }
    check_map(ctx, fields.map_id, fields.x, fields.y)?;
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(fields.template_entry)
        .is_none()
    {
        return Err(format!(
            "gameobject template {} does not exist",
            fields.template_entry
        ));
    }
    if fields.state > 1 {
        return Err(format!("gameobject state {} is not 0 or 1", fields.state));
    }
    Ok(())
}

fn check_position(x: f32, y: f32, z: f32, orientation: f32) -> Result<(), String> {
    if ![x, y, z, orientation].iter().all(|value| value.is_finite()) {
        return Err("the position and orientation must be finite".to_string());
    }
    let limit = lyracore_shared::spatial::MAP_COORD_MAX;
    if cell_index(x).is_none() || cell_index(y).is_none() || z.abs() > limit {
        return Err(format!("({x}, {y}, {z}) is outside the map bounds"));
    }
    Ok(())
}

/// A map is known when it holds instance-zero spawns, or terrain or navigation covers the position.
fn check_map(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Result<(), String> {
    let has_spawns = ctx
        .db
        .game_creature_spawn_map()
        .map_id()
        .find(map_id)
        .is_some()
        || ctx
            .db
            .game_creature_spawn()
            .by_map_instance()
            .filter((map_id, 0u64))
            .next()
            .is_some()
        || ctx
            .db
            .game_gameobject()
            .by_map()
            .filter(map_id)
            .any(|go| go.instance_id == 0);
    let has_ground = match (cell_index(x), cell_index(y)) {
        (Some(cell_x), Some(cell_y)) => {
            crate::terrain::has_terrain_cell(ctx, map_id, x, y)
                || crate::nav::has_navigation_cell(ctx, map_id, cell_x, cell_y)
        }
        _ => false,
    };
    if has_spawns || has_ground {
        Ok(())
    } else {
        Err(format!("map {map_id} is not loaded at ({x}, {y})"))
    }
}

fn place_creature(
    ctx: &ReducerContext,
    spawn: &mut CreatureSpawn,
    placement: &CreatureSpawnPlacement,
) {
    spawn.map_id = placement.map_id;
    spawn.x = placement.x;
    spawn.y = placement.y;
    spawn.z = placement.z;
    spawn.orientation = placement.orientation;
    spawn.movement_type = placement.movement_type;
    spawn.set_respawn_secs(placement.respawn_secs);
    if let Some(rest) = placement.rest {
        rest.apply(spawn);
    }
    rearm_respawn(ctx, spawn);
    let maps = ctx.db.game_creature_spawn_map();
    if maps.map_id().find(placement.map_id).is_none() {
        maps.insert(CreatureSpawnMap {
            map_id: placement.map_id,
        });
    }
}

// An instance map's source rows stay dormant; each Instance copies them when it is created.
fn rearm_respawn(ctx: &ReducerContext, spawn: &mut CreatureSpawn) {
    spawn.respawn_at = if lyracore_shared::instance::has_instance_population(spawn.map_id) {
        crate::time::timer_never(ctx)
    } else {
        crate::time::now(ctx)
    };
    spawn.despawn_at = crate::time::timer_never(ctx);
}

// Running Instances keep their copies until they reset.
fn retire_live_creature(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_world_entity().guid().find(guid).is_some() {
        crate::creatures::despawn_creature_entity(ctx, guid);
    }
    let spawns = ctx.db.game_creature_spawn();
    let copies: Vec<u64> = spawns
        .by_source_guid()
        .filter(guid)
        .filter(|copy| copy.instance_id == 0)
        .map(|copy| copy.guid)
        .collect();
    for copy in copies {
        crate::creatures::despawn_creature_entity(ctx, copy);
        crate::instance::remove_spawn_waypoints(ctx, copy);
        crate::items::vendor_stock::forget(ctx, copy);
        spawns.guid().delete(copy);
    }
}

/// `respawn_range` is the spawn's own respawn range in seconds; an update keeps the source's range.
fn insert_gameobject(
    ctx: &ReducerContext,
    guid: u64,
    fields: &GameObjectSpawnFields,
    respawn_range: (u32, u32),
    animation_progress: u32,
    spawn_flags: u32,
) -> Result<GameObject, String> {
    let (respawn_min_secs, respawn_max_secs) = respawn_range;
    GameObject {
        guid,
        template_entry: fields.template_entry,
        map_id: fields.map_id,
        x: fields.x,
        y: fields.y,
        z: fields.z,
        orientation: fields.orientation,
        state: fields.state,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: fields.rotation_0,
        rotation_1: fields.rotation_1,
        rotation_2: fields.rotation_2,
        rotation_3: fields.rotation_3,
        animation_progress,
        spawn_flags,
        respawn_min_secs,
        respawn_max_secs,
        // An edited summoned spawn still waits for its summon.
        despawned: crate::gameobject::starts_hidden(ctx, guid),
    }
    .try_insert(ctx)
    .map_err(|e| format!("gameobject spawn {guid} cannot be inserted: {e}"))
}

impl CreatureSpawnRest {
    fn from_spawn(spawn: &CreatureSpawn) -> Self {
        CreatureSpawnRest {
            wander_distance: spawn.wander_distance,
            respawn_max_secs: spawn.respawn_max_secs,
            spawn_flags: spawn.spawn_flags,
            health_percent: spawn.health_percent,
            mana_percent: spawn.mana_percent,
            stand_state: spawn.stand_state,
            sheath_state: spawn.sheath_state,
            emote_state: spawn.emote_state,
            mount_display_id: spawn.mount_display_id,
            aura_1: spawn.aura_1,
            aura_2: spawn.aura_2,
            aura_3: spawn.aura_3,
            aura_4: spawn.aura_4,
            has_addon: spawn.has_addon,
        }
    }

    fn apply(self, spawn: &mut CreatureSpawn) {
        spawn.wander_distance = self.wander_distance;
        spawn.respawn_max_secs = self.respawn_max_secs;
        spawn.spawn_flags = self.spawn_flags;
        spawn.health_percent = self.health_percent;
        spawn.mana_percent = self.mana_percent;
        spawn.stand_state = self.stand_state;
        spawn.sheath_state = self.sheath_state;
        spawn.emote_state = self.emote_state;
        spawn.mount_display_id = self.mount_display_id;
        spawn.aura_1 = self.aura_1;
        spawn.aura_2 = self.aura_2;
        spawn.aura_3 = self.aura_3;
        spawn.aura_4 = self.aura_4;
        spawn.has_addon = self.has_addon;
    }
}

fn describe_creature(spawn: &CreatureSpawn) -> String {
    format!(
        "entry {} map {} at ({}, {}, {}) facing {} movement {} respawn {}s rest {:?}",
        spawn.entry,
        spawn.map_id,
        spawn.x,
        spawn.y,
        spawn.z,
        spawn.orientation,
        spawn.movement_type,
        spawn.respawn_secs,
        CreatureSpawnRest::from_spawn(spawn)
    )
}

fn describe_gameobject(go: &GameObject) -> String {
    format!(
        "template {} map {} at ({}, {}, {}) facing {} state {} rotation ({}, {}, {}, {})",
        go.template_entry,
        go.map_id,
        go.x,
        go.y,
        go.z,
        go.orientation,
        go.state,
        go.rotation_0,
        go.rotation_1,
        go.rotation_2,
        go.rotation_3
    )
}

impl WaypointPoint {
    fn row(self, id: u64, creature_guid: u64) -> CreatureWaypoint {
        CreatureWaypoint {
            id,
            creature_guid,
            x: self.x,
            y: self.y,
            z: self.z,
            wait_ms: self.wait_ms,
            orientation: self.orientation,
            wander_yd: self.wander_yd,
            script_id: self.script_id,
            source_point: self.source_point,
        }
    }
}

fn describe_route<'a>(points: impl Iterator<Item = &'a CreatureWaypoint>) -> String {
    points
        .map(|p| {
            format!(
                "#{} ({}, {}, {}) wait {} facing {} wander {} script {}",
                p.source_point, p.x, p.y, p.z, p.wait_ms, p.orientation, p.wander_yd, p.script_id
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meld_requests_decode_as_operator_arguments() {
        use serde_json::Value;
        use spacetimedb_sats::serde::deserialize;

        let mut requests: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("../tests/fixtures/editor-requests.json")).unwrap();
        let spells = requests.remove("operator_apply_spell_edits").unwrap();
        let (edits,): (Vec<spells::SpellEdit>,) = deserialize(spells).unwrap();
        assert!(!edits.is_empty());

        // The Host publishes lower camel case variant names. The Rust SATS derive uses the identifier.
        let mut variants = |name: &str| {
            let mut args = requests.remove(name).unwrap();
            let edits = args[0].as_array_mut().unwrap();
            assert!(!edits.is_empty());
            for edit in edits {
                let object = edit.as_object_mut().unwrap();
                assert_eq!(object.len(), 1);
                let mut key = object.keys().next().unwrap().clone();
                let fields = object.remove(&key).unwrap();
                assert!(key.as_bytes()[0].is_ascii_lowercase());
                key[..1].make_ascii_uppercase();
                object.insert(key, fields);
            }
            args
        };
        let _: (Vec<SpawnEdit>,) = deserialize(variants("operator_apply_spawn_edits")).unwrap();
        let _: (Vec<items::ItemEdit>,) =
            deserialize(variants("operator_apply_item_edits")).unwrap();
        let _: (Vec<creatures::CreatureEdit>,) =
            deserialize(variants("operator_apply_creature_edits")).unwrap();
        assert!(requests.is_empty(), "unchecked Meld requests: {requests:?}");
    }

    #[test]
    fn placement_overrides_resources_and_rest_without_changing_identity() {
        let mut spawn: CreatureSpawn = crate::world_rows::defaulted(42);
        let rest = CreatureSpawnRest {
            wander_distance: 9.,
            respawn_max_secs: 180,
            health_percent: 60,
            mana_percent: 0,
            stand_state: 3,
            aura_2: 123,
            mount_display_id: 0,
            ..CreatureSpawnRest::from_spawn(&spawn)
        };
        rest.apply(&mut spawn);
        assert_eq!(
            (spawn.guid, spawn.wander_distance, spawn.respawn_max_secs),
            (42, 9., 180)
        );
        assert_eq!(
            (
                spawn.health_percent,
                spawn.mana_percent,
                spawn.stand_state,
                spawn.aura_2,
                spawn.mount_display_id
            ),
            (60, 0, 3, 123, 0)
        );
    }

    #[test]
    fn edited_patrol_keeps_arrival_actions() {
        let row = WaypointPoint {
            x: 1.,
            y: 2.,
            z: 3.,
            wait_ms: 4000,
            orientation: 1.25,
            wander_yd: 5.,
            script_id: 42,
            source_point: 7,
        }
        .row(10, 20);
        assert_eq!(
            (
                row.wait_ms,
                row.orientation,
                row.wander_yd,
                row.script_id,
                row.source_point
            ),
            (4000, 1.25, 5., 42, 7)
        );
    }

    #[test]
    fn template_allocation_starts_in_range_and_refuses_exhaustion() {
        use lyracore_package_delta::ids::{OPERATOR_TEMPLATE_ID_CEIL, OPERATOR_TEMPLATE_ID_FLOOR};
        assert_eq!(
            next_template_id(OPERATOR_TEMPLATE_ID_FLOOR - 1),
            Ok(5_200_500)
        );
        assert_eq!(next_template_id(5_200_541), Ok(5_200_542));
        assert!(next_template_id(OPERATOR_TEMPLATE_ID_CEIL).is_err());
    }

    #[test]
    fn the_next_spawn_id_starts_at_the_floor_and_refuses_past_the_ceiling() {
        assert_eq!(
            next_operator_spawn_id(OPERATOR_SPAWN_ID_FLOOR - 1),
            Ok(14_000_000)
        );
        assert_eq!(next_operator_spawn_id(14_000_041), Ok(14_000_042));
        assert_eq!(
            next_operator_spawn_id(14_999_999),
            Err("the Operator Spawn Range (14000000 to 14999999) is exhausted".to_string())
        );
    }

    #[test]
    fn a_position_must_be_finite_and_inside_the_map() {
        assert!(check_position(-8_949.95, -132.493, 83.5312, 0.0).is_ok());
        let not_finite = Err("the position and orientation must be finite".to_string());
        assert_eq!(check_position(f32::NAN, 0.0, 0.0, 0.0), not_finite);
        assert_eq!(check_position(0.0, 0.0, 0.0, f32::INFINITY), not_finite);
        for (x, y, z, shown) in [
            (17_100.0, 0.0, 0.0, "(17100, 0, 0)"),
            (0.0, -17_100.0, 0.0, "(0, -17100, 0)"),
            (0.0, 0.0, 20_000.0, "(0, 0, 20000)"),
        ] {
            assert_eq!(
                check_position(x, y, z, 0.0),
                Err(format!("{shown} is outside the map bounds"))
            );
        }
    }
}
