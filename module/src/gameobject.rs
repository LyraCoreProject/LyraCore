pub(crate) mod casting;
mod chest;
pub(crate) use chest::{
    depleted_chests, raid_chest_depleted, record_chest_claim, restore_depleted_chests,
};
pub(crate) mod darrowshire;
pub(crate) mod deadmines;
pub(crate) mod dreadsteed;
pub(crate) mod endurance;
pub(crate) mod environment;
pub(crate) use environment::{
    active_placement_in, approach, sweep_delete_game_trap_approach,
    sweep_transfer_game_trap_approach,
};
pub(crate) mod fishing;
pub(crate) mod foulweald;
pub(crate) mod lifecycle;
pub(crate) mod named_use;
pub(crate) mod ossirian;
pub(crate) mod pawn;
pub(crate) mod razorfen_downs;
pub(crate) mod scarab;
pub(crate) mod script;
pub(crate) mod trap_cells;
pub(crate) mod urok;
mod wide;
pub(crate) use script::{
    sweep_delete_game_world_object_mask, sweep_transfer_game_world_object_mask,
};
pub(crate) use wide::{clear_wide_traps, rebuild_wide_traps, refresh_wide_traps, wide_radius};

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use lyracore_shared::constants::{go_activation, go_type};
use lyracore_shared::eventai::ScriptTable;
use spacetimedb::{reducer, table, ReducerContext, Table, TimeDuration, Timestamp};

use self::fishing::game_fishing_channel;
use crate::game_corpse_loot;
use crate::game_corpse_loot_eligible;
use crate::game_creature_spawn_map;
use crate::game_gameobject_loot;
use crate::game_item_instance;
use crate::game_map;
use crate::game_spell;
use crate::game_world_entity;
use crate::native::game_native_player;
use crate::spell::{CastGateRefusal, CastRefusalReason};

pub(crate) fn can_gather(learned: u32, required: u32) -> Result<(), String> {
    if learned == 0 {
        return Err("you have not learned this gathering skill".to_string());
    }
    if learned < required {
        return Err("your skill is too low to gather this node".to_string());
    }
    Ok(())
}

#[table(accessor = game_gameobject_template, public, index(accessor = by_type, btree(columns = [type_id])))]
pub struct GameObjectTemplate {
    #[primary_key]
    pub entry: u32,
    pub type_id: u8,
    pub display_id: u32,
    pub name: String,
    pub data0: u32,
    pub data1: u32,
    #[default(0u32)]
    pub gather_skill_line: u32,
    #[default(0u32)]
    pub respawn_secs: u32,
    #[default(0u32)]
    pub gather_gray: u32,
    #[default(0u32)]
    pub lock_id: u32,
    #[default(0f32)]
    pub size: f32,
    // Copper a chest rolls between when it opens, as vmangos mingold..maxgold.
    #[default(0u32)]
    pub money_min: u32,
    #[default(0u32)]
    pub money_max: u32,
    #[default(0u32)]
    pub flags: u32,
    // Unscaled display bounds in local coordinates. All zeros indicate no bounds.
    #[default(0f32)]
    pub bound_min_x: f32,
    #[default(0f32)]
    pub bound_min_y: f32,
    #[default(0f32)]
    pub bound_min_z: f32,
    #[default(0f32)]
    pub bound_max_x: f32,
    #[default(0f32)]
    pub bound_max_y: f32,
    #[default(0f32)]
    pub bound_max_z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[table(accessor = game_gameobject_trap)]
pub struct GameObjectTrap {
    #[primary_key]
    pub entry: u32,
    pub spell_id: u32,
    pub cooldown_secs: u32,
}

/// GameObjectInfo::capturePoint data4 through data11, in GameObject::Use order.
#[table(accessor = game_gameobject_capture_point)]
pub struct GameObjectCapturePoint {
    #[primary_key]
    pub entry: u32,
    pub win_1: u32,
    pub win_2: u32,
    pub contested_1: u32,
    pub contested_2: u32,
    pub progress_1: u32,
    pub progress_2: u32,
    pub neutral_1: u32,
    pub neutral_2: u32,
}

impl GameObjectCapturePoint {
    fn events(&self) -> impl Iterator<Item = u32> {
        [
            self.win_1,
            self.win_2,
            self.contested_1,
            self.contested_2,
            self.progress_1,
            self.progress_2,
            self.neutral_1,
            self.neutral_2,
        ]
        .into_iter()
        .filter(|id| *id != 0)
    }
}

/// Only server-only templates and stealthed traps have a row. Server-only wins
/// even if the trap is also stealthed and the viewer detects traps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[table(accessor = game_gameobject_visibility)]
pub struct GameObjectVisibility {
    #[primary_key]
    pub entry: u32,
    pub server_only: bool,
    pub faction: u32,
}

/// Visibility overrides from gameobject.visibility_mod or the placement’s AI.
#[table(accessor = game_gameobject_sight, index(accessor = by_map, btree(columns = [map_id])))]
pub struct GameObjectSight {
    #[primary_key]
    pub go_guid: u64,
    pub map_id: u32,
    pub distance_yd: f32,
}

impl GameObjectSight {
    pub(crate) fn object(&self, ctx: &ReducerContext, instance_id: u64) -> Option<GameObject> {
        placed_object(ctx, self.go_guid, self.map_id, instance_id)
    }
}

pub(crate) fn placed_object(
    ctx: &ReducerContext,
    source: u64,
    map_id: u32,
    instance_id: u64,
) -> Option<GameObject> {
    let guid = if let (Some(point), true) = (pool_point_id_of(source), instance_id != 0) {
        PoolScope::Instance {
            instance_id,
            map_id,
        }
        .active_guid(ctx, point)?
    } else {
        spawn_in(ctx, source, instance_id)
    };
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|o| o.map_id == map_id && o.instance_id == instance_id)
}

fn placement_guid(ctx: &ReducerContext, object: &GameObject) -> Option<u64> {
    placement_of(ctx, object.guid, object.instance_id)
}

fn placement_of(ctx: &ReducerContext, guid: u64, instance_id: u64) -> Option<u64> {
    if let Some(id) = pool_copy_id_of(guid) {
        let copy = ctx.db.game_gameobject_pool_copy().copy_id().find(id)?;
        Some(pool_point_guid(copy.point_id))
    } else {
        Some(source_guid(ctx, guid, instance_id))
    }
}

/// Scripts and CONDITION_SPAWN_GUID use the database ID even for a pool copy.
pub(crate) fn db_spawn_id(ctx: &ReducerContext, object: &GameObject) -> Option<u32> {
    placement_spawn_id(placement_guid(ctx, object)?)
}

fn placement_spawn_id(guid: u64) -> Option<u32> {
    if let Some(point) = pool_point_id_of(guid) {
        return lyracore_shared::guid::imported_gameobject_spawn_id(point);
    }
    u32::try_from(lyracore_shared::guid::low(guid))
        .ok()
        .filter(|id| *id != 0)
}

/// Raid unload deletes pool copies. Only the tagged point key survives a reroll.
pub(crate) fn respawn_key(ctx: &ReducerContext, object: &GameObject) -> u64 {
    placement_guid(ctx, object).unwrap_or(object.guid)
}

#[table(accessor = game_gameobject_requirement)]
pub struct GameObjectRequirement {
    #[primary_key]
    pub go_guid: u64,
    pub required_guid: u64,
}

// GameObject::IsUseRequirementMet only considers a prerequisite present in this map copy.
fn requirement_met(ctx: &ReducerContext, object: &GameObject, user: u64) -> bool {
    use crate::game_creature_spawn;
    let Some(requirement) = placement_guid(ctx, object)
        .and_then(|guid| ctx.db.game_gameobject_requirement().go_guid().find(guid))
    else {
        return true;
    };
    if crate::auth::is_game_master(ctx, user) {
        return true;
    }
    let source = requirement.required_guid;
    let scope = (object.map_id, object.instance_id);
    if is_gameobject_guid(source) {
        // Map::GetGameObject still finds a resident spawn waiting to respawn.
        // A custom animation can be in use without entering GO_STATE_ACTIVE.
        return placed_object(ctx, source, scope.0, scope.1)
            .filter(|required| resident_placement(ctx, required))
            .is_none_or(|required| {
                if required.respawn_at_micros == 0 {
                    return required.state == 1;
                }
                ctx.db
                    .game_gameobject_template()
                    .entry()
                    .find(required.template_entry)
                    .is_some_and(|t| {
                        crate::native::object::visible_state(
                            required.state,
                            t.type_id,
                            t.data1,
                            true,
                        ) == 0
                    })
            });
    }
    let guid = if object.instance_id == 0 {
        source
    } else {
        let Some(copy) = ctx
            .db
            .game_creature_spawn()
            .by_source_guid()
            .filter(source)
            .find(|spawn| (spawn.map_id, spawn.instance_id) == scope)
        else {
            return true;
        };
        copy.guid
    };
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_none_or(|unit| (unit.map_id, unit.instance_id) != scope || unit.dead)
}

pub(crate) fn has_own_sight(
    ctx: &ReducerContext,
    overrides: &[GameObjectSight],
    guid: u64,
    (map_id, instance_id): (u32, u64),
) -> bool {
    !overrides.is_empty()
        && placement_of(ctx, guid, instance_id).is_some_and(|guid| {
            overrides
                .iter()
                .any(|row| row.go_guid == guid && row.map_id == map_id)
        })
}

pub(crate) fn sight(ctx: &ReducerContext, object: &GameObject) -> Option<GameObjectSight> {
    let guid = placement_guid(ctx, object)?;
    ctx.db
        .game_gameobject_sight()
        .go_guid()
        .find(guid)
        .filter(|row| row.map_id == object.map_id)
}

/// The build 5875 icon and signed data words before gameplay-specific packing.
#[table(accessor = game_gameobject_query)]
pub struct GameObjectQuery {
    #[primary_key]
    pub entry: u32,
    pub icon: String,
    pub data: Vec<i32>,
    #[default(0u32)]
    pub faction: u32,
}

// A type-18 template's vmangos summoningRitual data: data0, data1, data2, data3 and data6.
#[table(accessor = game_gameobject_ritual)]
pub struct GameObjectRitual {
    #[primary_key]
    pub entry: u32,
    pub required_participants: u32,
    pub spell_id: u32,
    pub anim_spell_id: u32,
    pub persistent: bool,
    pub casters_grouped: bool,
}

#[table(
    accessor = game_gameobject_trap_cooldown,
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct GameObjectTrapCooldown {
    #[primary_key]
    pub go_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub ready_at: Timestamp,
}

#[table(accessor = game_lock, public, index(accessor = by_lock, btree(columns = [lock_id])))]
pub struct GameLock {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub lock_id: u32,
    pub index: u8,
    pub kind: u8,
    pub property: u32,
    pub required_skill: u32,
}

pub(crate) const LOCK_KIND_ITEM: u8 = 1;
pub(crate) const LOCK_KIND_SKILL: u8 = 2;
/// A Lock.dbc lock type the importer has no skill line for (Open, Disarm Trap, Slow Open and the
/// rest): `property` keeps the lock type id, which a spell's OPEN_LOCK misc value names.
pub(crate) const LOCK_KIND_LOCKTYPE: u8 = 3;

pub(crate) fn is_real_lock_opener(kind: u8, property: u32) -> bool {
    (kind == LOCK_KIND_SKILL && property != 0) || kind == LOCK_KIND_ITEM
}

// Script command 80 changes the visible state independently of GO_ACTIVATED.
#[table(accessor = game_active_door_or_button)]
pub struct ActiveDoorOrButton {
    #[primary_key]
    pub guid: u64,
}

pub(crate) fn door_or_button_active(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_active_door_or_button()
        .guid()
        .find(guid)
        .is_some()
}

/// Per-placement uses survive a goober's animation reset, but never its removal.
#[table(accessor = game_gameobject_uses)]
pub struct GameObjectUses {
    #[primary_key]
    pub guid: u64,
    pub count: u32,
}

fn spend_use(ctx: &ReducerContext, guid: u64, limit: u32) -> bool {
    match limit {
        0 => return false,
        1 => return true,
        _ => {}
    }
    let uses = ctx.db.game_gameobject_uses();
    if let Some(mut row) = uses.guid().find(guid) {
        if row.count >= limit - 1 {
            uses.guid().delete(guid);
            return true;
        }
        row.count += 1;
        uses.guid().update(row);
    } else {
        uses.insert(GameObjectUses { guid, count: 1 });
    }
    false
}

#[table(accessor = game_gameobject_unlocked, public)]
pub struct GameObjectUnlocked {
    #[primary_key]
    pub go_guid: u64,
}

fn clear_lock(ctx: &ReducerContext, go_guid: u64) {
    ctx.db.game_gameobject_unlocked().go_guid().delete(go_guid);
    ctx.db.game_gameobject_skillups().go_guid().delete(go_guid);
}

#[table(accessor=game_gameobject_skillups)]
pub struct GameObjectSkillups {
    #[primary_key]
    pub go_guid: u64,
    pub skilled_players: Vec<u64>,
}

impl GameObjectSkillups {
    // Spell::EffectOpenLock adds the player to the spawn's skill-up list only on success.
    fn try_skill(&mut self, player: u64, gain: impl FnOnce() -> bool) -> bool {
        if self.skilled_players.contains(&player) || !gain() {
            return false;
        }
        self.skilled_players.push(player);
        true
    }
}

#[table(
    accessor = game_gameobject,
    public,
    index(accessor = by_map, btree(columns = [map_id])),
    index(accessor = by_grid, btree(columns = [map_id, grid_x, grid_y])),

    index(accessor = by_spawn_flags, btree(columns = [spawn_flags])),
    index(accessor = by_respawn_at, btree(columns = [respawn_at_micros])),
    index(
        accessor = by_template_scope,
        btree(columns = [template_entry, map_id, instance_id])
    ),
    // SpacetimeDB 2.14.0 serves AOI subscriptions with three equality-indexed columns.
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell]))
)]
pub struct GameObject {
    #[primary_key]
    pub guid: u64,
    pub template_entry: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub state: u8,
    pub created_at: Timestamp,
    #[default(0u64)]
    pub respawn_at_micros: u64,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
    #[default(0i64)]
    pub cell: i64,
    // SpacetimeDB normalizes rotation0 to rotation_0; keep field and stored column names identical.
    #[default(0.0f32)]
    pub rotation_0: f32,
    #[default(0.0f32)]
    pub rotation_1: f32,
    #[default(0.0f32)]
    pub rotation_2: f32,
    #[default(0.0f32)]
    pub rotation_3: f32,
    // The source spawn's respawn range in seconds; 0 and 0 take the template's `respawn_secs`.
    #[default(0u32)]
    pub respawn_min_secs: u32,
    #[default(0u32)]
    pub respawn_max_secs: u32,
    // A looted chest or gathered node is hidden from every client until it respawns.
    #[default(false)]
    pub despawned: bool,
    #[default(100u32)]
    pub animation_progress: u32,
    // Active placements also keep nearby grids awake without viewers.
    #[default(0u32)]
    pub spawn_flags: u32,
}

impl GameObjectTemplate {
    fn is_fishing_hole(&self) -> bool {
        self.type_id == go_type::FISHING_HOLE && self.gather_skill_line == 0
    }
}

pub(crate) fn client_type(kind: u8, gather_skill_line: u32) -> u8 {
    if kind == go_type::GATHER && gather_skill_line != 0 {
        go_type::CHEST
    } else {
        kind
    }
}

fn necropolis(entry: u32) -> bool {
    matches!(entry, 181154 | 181373 | 181374 | 181215 | 181223)
}

impl GameObject {
    fn stamp_cell(&mut self) {
        let (grid_x, grid_y) = lyracore_shared::spatial::grid_cell(self.x, self.y);
        self.grid_x = grid_x;
        self.grid_y = grid_y;
        self.cell = lyracore_shared::spatial::grid_cell_id(grid_x, grid_y);
    }

    // GameObject::Create checks the template before registering the object with the map.
    pub(crate) fn try_insert(mut self, ctx: &ReducerContext) -> Result<Self, String> {
        let template = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(self.template_entry)
            .ok_or_else(|| {
                format!(
                    "gameobject {} has no template for entry {}",
                    self.guid, self.template_entry
                )
            })?;
        let reopen = named_use::viewing_room_open(ctx, &self)
            || crate::encounter::dungeons::reopen(ctx, &self);
        if reopen {
            self.state = 1;
            self.respawn_at_micros = 0;
        }
        crate::instance::blackwing_lair::restore_object(ctx, &mut self);
        crate::instance::molten_core::restore(ctx, &mut self);
        crate::encounter::dungeons::maraudon::restore_spewer(ctx, &mut self);
        crate::encounter::blackrock_depths::restore_door(ctx, &mut self);
        self.stamp_cell();
        let object = ctx.db.game_gameobject().try_insert(self)?;
        crate::aoi::objects::changed(ctx, &object);
        if template.type_id == go_type::TRAP {
            wide::insert(ctx, &object);
        }
        // GoNecropolis keeps the world placement active even beyond ordinary
        // visibility. Placements already stay resident here. Register the sight
        // override before AOI sees the object, including initially hidden spawns.
        if object.instance_id == 0 && necropolis(object.template_entry) {
            let sights = ctx.db.game_gameobject_sight();
            let row = GameObjectSight {
                go_guid: object.guid,
                map_id: object.map_id,
                distance_yd: 3000.0,
            };
            if sights.go_guid().find(object.guid).is_some() {
                sights.go_guid().update(row);
            } else {
                sights.insert(row);
            }
        }
        crate::creatures::magrami::created(ctx, &object);
        crate::creatures::onyxia::created(ctx, &object);
        if !object.despawned || object.respawn_at_micros != 0 {
            load_delay(ctx, &object, &template);
        }
        if object.despawned && object.respawn_at_micros == 0 && disabled_spawn(&object) {
            // Command 82 must load the placement before command 9 can show
            // a disabled negative-time spawn. Do not arm an unloaded trap.
            script::mark_unloaded(ctx, object.guid);
        } else if (template.type_id == go_type::TRAP || environment::active_spawn(&object))
            && (!object.despawned
                || object.respawn_at_micros != 0
                || (object.instance_id == 0
                    && summoned_only_spawn(ctx, object.guid)
                    && crate::game_events::spawn_shows(ctx, object.guid)))
        {
            environment::loaded(ctx, &object, template.type_id);
        }
        if !object.despawned {
            lifecycle::shown(ctx, &object, false);
        }
        if reopen {
            ctx.db
                .game_active_door_or_button()
                .insert(ActiveDoorOrButton { guid: object.guid });
        }
        #[cfg(feature = "conformance_test_fixture")]
        crate::native::debug::record_birth(
            ctx,
            object.guid,
            object.map_id,
            object.instance_id,
            object.cell,
        );
        crate::go_collider::register(ctx, &object);
        crate::aoi::gameobject_changed(ctx, &object, true);
        Ok(object)
    }

    /// A failed spawn must not abort the rest of an instance or battleground.
    pub(crate) fn spawn(self, ctx: &ReducerContext) -> Option<Self> {
        self.try_insert(ctx)
            .inspect_err(|error| spacetimedb::log::warn!("Skipping gameobject spawn: {error}"))
            .ok()
    }

    pub(crate) fn insert(self, ctx: &ReducerContext) -> Self {
        let guid = self.guid;
        self.try_insert(ctx)
            .unwrap_or_else(|e| panic!("gameobject {guid} did not insert: {e}"))
    }

    pub(crate) fn update(mut self, ctx: &ReducerContext) -> Self {
        self.stamp_cell();
        let old = ctx.db.game_gameobject().guid().find(self.guid);
        // Event starts and respawns can reveal a placement long after its original load.
        let old = match old {
            Some(previous)
                if !self.despawned
                    && (previous.despawned || previous.template_entry != self.template_entry)
                    && ctx
                        .db
                        .game_gameobject_template()
                        .entry()
                        .find(self.template_entry)
                        .is_none() =>
            {
                spacetimedb::log::warn!(
                    "Skipping gameobject {} with missing template {}",
                    self.guid,
                    self.template_entry
                );
                return previous;
            }
            other => other,
        };
        let object = ctx.db.game_gameobject().guid().update(self);
        for row in old.iter().chain([&object]) {
            crate::aoi::objects::changed(ctx, row);
        }
        if old.as_ref().is_none_or(|old| {
            old.template_entry != object.template_entry
                || old.map_id != object.map_id
                || old.instance_id != object.instance_id
                || old.cell != object.cell
        }) {
            wide::moved(ctx, &object);
        }
        if old.as_ref().is_some_and(|old| {
            old.template_entry != object.template_entry
                || old.respawn_min_secs != object.respawn_min_secs
                || old.respawn_max_secs != object.respawn_max_secs
        }) {
            // A package edit can replace the definition without deleting the GUID.
            forget_delay(ctx, object.guid);
            // A queued override from the old placement must not be reapplied
            // by script::advance after the edit.
            script::clear_delay_override(ctx, object.guid);
            if !object.despawned || object.respawn_at_micros != 0 {
                load_resident_delay(ctx, &object);
            }
        }
        if old.as_ref().is_none_or(|old| {
            (
                old.template_entry,
                old.map_id,
                old.instance_id,
                old.x,
                old.y,
                old.z,
                old.despawned,
            ) != (
                object.template_entry,
                object.map_id,
                object.instance_id,
                object.x,
                object.y,
                object.z,
                object.despawned,
            )
        }) {
            crate::go_collider::register(ctx, &object);
        }
        if old.as_ref().is_none_or(|old| {
            old.map_id != object.map_id
                || old.instance_id != object.instance_id
                || old.cell != object.cell
                || old.despawned != object.despawned
                || old.template_entry != object.template_entry
                || ((old.x, old.y) != (object.x, object.y) && sight(ctx, &object).is_some())
        }) {
            crate::aoi::gameobject_changed(ctx, &object, old.is_none());
        }
        if let Some(old) = old {
            if !old.despawned
                && (object.despawned
                    || old.template_entry != object.template_entry
                    || old.map_id != object.map_id
                    || old.instance_id != object.instance_id)
            {
                crate::transport::remove_elevator(ctx, object.guid);
            }
            if old.despawned != object.despawned {
                script::clear_pending(ctx, object.guid);
                if object.despawned {
                    if object.template_entry == 181136 {
                        crate::creatures::eventai::scourge::circle(ctx, &object, false);
                    }
                    casting::cancel(ctx, object.guid);
                    lifecycle::cancel(ctx, object.guid);
                    // Hidden placements retain the flags chosen by deactivation.
                    // Only removal discards their script state.
                    chest::clear(ctx, object.guid);
                } else {
                    lifecycle::shown(ctx, &object, old.respawn_at_micros != 0);
                }
            }
            crate::native::object::changed(ctx, &old, &object);
        }
        object
    }

    pub(crate) fn delete(ctx: &ReducerContext, guid: impl std::borrow::Borrow<u64>) -> bool {
        let guid = *guid.borrow();
        if guid != 0 {
            if has_loot_openers(ctx, guid) || loot_window_open(ctx, guid) {
                discard_loot(ctx, guid);
            }
            clear_lock(ctx, guid);
            cancel_depletion(guid);
        }
        casting::cancel(ctx, guid);
        lifecycle::cancel(ctx, guid);
        chest::clear(ctx, guid);
        if script::is_summon(guid) {
            fishing::finish(ctx, guid);
        }
        crate::aoi::remove_subject(ctx, crate::aoi::GAME_OBJECT, guid);
        forget_delay(ctx, guid);
        environment::cancel_arming(ctx, guid);
        wide::remove(ctx, guid);
        script::forget(ctx, guid);
        ctx.db.game_gameobject_uses().guid().delete(guid);
        ctx.db.game_active_door_or_button().guid().delete(guid);
        if ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .is_some_and(|object| object.instance_id == 0 && necropolis(object.template_entry))
        {
            ctx.db.game_gameobject_sight().go_guid().delete(guid);
        }
        ctx.db
            .game_gameobject_trap_cooldown()
            .go_guid()
            .delete(guid);
        let object = ctx.db.game_gameobject().guid().find(guid);
        if let Some(object) = &object {
            ctx.db.game_gameobject().guid().delete(guid);
            crate::aoi::objects::changed(ctx, object);
            crate::transport::remove_elevator(ctx, guid);
        }
        crate::go_collider::remove(ctx, guid);
        object.is_some()
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn gameobject_destination_evidence(
    ctx: &ReducerContext,
    template_entry: u32,
    map_id: u32,
    instance_id: u64,
    limit: usize,
) -> Vec<GameObject> {
    const MAX_RESULTS: usize = 128;
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((template_entry, map_id, instance_id))
        .filter(|object| !object.despawned)
        .take(limit.min(MAX_RESULTS))
        .collect()
}

#[table(accessor = game_gameobject_pool, public)]
pub struct GameObjectPool {
    #[primary_key]
    pub pool_id: u32,
    pub max_active: u32,
    // Unused: every pool rolls a used member's replacement and shows it after its respawn delay.
    #[default(false)]
    pub in_place: bool,
}

// `weight` is a member's share of a roll; docs/schema.md#gameobject-pools gives the rule.
#[table(accessor = game_gameobject_pool_member, public,
        index(accessor = by_pool, btree(columns = [pool_id])))]
pub struct GameObjectPoolMember {
    #[primary_key]
    #[auto_inc]
    pub point_id: u64,
    pub pool_id: u32,
    pub template_entry: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub weight: u32,
    #[default(0.0f32)]
    pub rotation_0: f32,
    #[default(0.0f32)]
    pub rotation_1: f32,
    #[default(0.0f32)]
    pub rotation_2: f32,
    #[default(0.0f32)]
    pub rotation_3: f32,
    // The source spawn's respawn range in seconds; 0 and 0 take the template's `respawn_secs`.
    #[default(0u32)]
    pub respawn_min_secs: u32,
    #[default(0u32)]
    pub respawn_max_secs: u32,
    #[default(100u32)]
    pub animation_progress: u32,
    // Active placements also keep nearby grids awake without viewers.
    #[default(0u32)]
    pub spawn_flags: u32,
}

/// A pool's parent, as vmangos `pool_pool`, and its map; docs/schema.md#gameobject-pools.
#[table(
    accessor = game_gameobject_pool_link,
    index(accessor = by_parent, btree(columns = [parent_pool_id])),
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct GameObjectPoolLink {
    #[primary_key]
    pub pool_id: u32,
    // 0 for a top-level pool.
    pub parent_pool_id: u32,
    // The pool's share of a roll among its parent's child pools.
    pub weight: u32,
    pub map_id: u32,
    // Raw chance, before sharing the remainder. Needed when the old child cannot win.
    #[default(0u32)]
    pub chance_bp: u32,
    #[default(0u32)]
    pub member_miss_bp: u32,
}

/// A child occupies its parent's slot even if it rolled no object.
#[table(accessor = game_gameobject_pool_selection, index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct GameObjectPoolSelection {
    #[primary_key]
    pub id: u128,
    pub instance_id: u64,
}

/// A pool member's object in one Instance; its guid is `pool_copy_guid(copy_id)`.
#[table(
    accessor = game_gameobject_pool_copy,
    index(accessor = by_instance_point, btree(columns = [instance_id, point_id]))
)]
pub struct GameObjectPoolCopy {
    #[primary_key]
    #[auto_inc]
    pub copy_id: u64,
    pub instance_id: u64,
    pub point_id: u64,
}

/// A world spawn initially hidden until summoned or loaded by a script; docs/schema.md#summoned-gameobject-spawns.
#[table(accessor = game_gameobject_summoned_spawn)]
pub struct GameObjectSummonedSpawn {
    #[primary_key]
    pub guid: u64,
    #[default(false)]
    pub load_only: bool,
}

/// Sparse use settings, including camera/goober `data2` and chest `data6` events.
#[table(accessor = game_gameobject_script_start)]
pub struct GameObjectScriptStart {
    #[primary_key]
    pub entry: u32,
    // The `event_scripts` script; 0 leaves a goober its spawn's `gameobject_scripts` script.
    pub event_id: u32,
    // The quest a Character must hold incomplete for a goober's script to start; 0 for none.
    pub quest_id: u32,
    #[default(0u32)]
    pub chest_level: u32,
    #[default(false)]
    pub allow_mounted: bool,
    #[default("")]
    pub script_name: String,
    #[default(0u32)]
    pub linked_trap: u32,
    #[default(0u32)]
    pub goober_spell: u32,
    #[default(false)]
    pub party_only: bool,
    #[default(0u32)]
    pub page_id: u32,
}

/// The world spawn an Instance's copy was made from, so a script naming the spawn finds the copy.
#[table(
    accessor = game_gameobject_copy,
    index(accessor = by_source, btree(columns = [source_guid, instance_id]))
)]
pub struct GameObjectCopy {
    #[primary_key]
    pub guid: u64,
    pub source_guid: u64,
    pub instance_id: u64,
}

crate::outside_table_catalog!(
    game_active_door_or_button,
    game_object_respawn_delay,
    game_gameobject_uses,
    game_gameobject_copy,
    game_gameobject_pool_selection,
    game_gameobject_query,
    game_gameobject_visibility,
    game_gameobject_sight,
    game_gameobject_requirement,
    game_gameobject_script_start,
    game_gameobject_summoned_spawn
);

pub const POOL_TAG: u64 = lyracore_shared::guid::GAMEOBJECT_POOL_TAG;
// Bit 46 reserves gameobject Instance copies below pool bit 47; a pool member's copy sets both.
pub(crate) const GO_COPY_BAND: u64 = 1 << 46;
// Bit 45 reserves Duel flags below the Instance copies.
pub(crate) const DUEL_FLAG_BAND: u64 = 1 << 45;
// Bit 44 reserves Summoning Ritual objects below the Duel flags.
pub(crate) const RITUAL_BAND: u64 = 1 << 44;
// Bit 41 reserves Hunter Traps below the Arathi Basin buffs.
pub(crate) const HUNTER_TRAP_BAND: u64 = 1 << 41;

pub(crate) fn gameobject_guid(low: u64) -> u64 {
    lyracore_shared::guid::compose(lyracore_shared::guid::GAMEOBJECT, low)
}

pub(crate) use lyracore_shared::guid::is_gameobject as is_gameobject_guid;

/// The guid of a Shard-local object `local_id` in `band`; `None` once the band is exhausted.
pub(crate) fn banded_object_guid(band: u64, character_guid: u64, local_id: u64) -> Option<u64> {
    // Shard-local ids need the realm-wide GUID slot of their Character to stay unique.
    let range_size = crate::auth::GUID_RANGE_SIZE;
    if local_id >= range_size {
        return None;
    }
    let shard_slot = character_guid / range_size;
    let payload = shard_slot.checked_mul(range_size)?.checked_add(local_id)?;
    (payload < band).then_some(gameobject_guid(band | payload))
}

/// The `local_id` that `banded_object_guid` put in `guid`; `None` for a guid outside `band`.
pub(crate) fn banded_local_id(band: u64, guid: u64) -> Option<u64> {
    let low = lyracore_shared::guid::low(guid);
    (is_gameobject_guid(guid) && low & !(band - 1) == band)
        .then(|| (low & (band - 1)) % crate::auth::GUID_RANGE_SIZE)
}

/// Replaces the template's standalone spawn at its packed guid; keeps an existing template row.
#[cfg(feature = "debug_reducers")]
pub(crate) fn spawn_standalone(
    ctx: &ReducerContext,
    template: GameObjectTemplate,
    map_id: u32,
    [x, y, z]: [f32; 3],
) -> GameObject {
    let template_entry = template.entry;
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(template_entry)
        .is_none()
    {
        ctx.db.game_gameobject_template().insert(template);
    }
    let guid = lyracore_package_delta::packed_gameobject_spawn_guid(template_entry);
    GameObject::delete(ctx, guid);
    GameObject {
        guid,
        template_entry,
        map_id,
        x,
        y,
        z,
        orientation: 0.0,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .insert(ctx)
}

pub(crate) use lyracore_shared::guid::gameobject_pool_point as pool_point_guid;

/// The pool point of an open-world pool object's guid.
pub(crate) fn pool_point_id_of(guid: u64) -> Option<u64> {
    (is_gameobject_guid(guid) && guid & (POOL_TAG | GO_COPY_BAND) == POOL_TAG)
        .then_some(guid & (GO_COPY_BAND - 1))
}

fn pool_copy_guid(copy_id: u64) -> u64 {
    gameobject_guid(POOL_TAG | GO_COPY_BAND | (copy_id & (GO_COPY_BAND - 1)))
}

fn pool_copy_id_of(guid: u64) -> Option<u64> {
    (is_gameobject_guid(guid) && guid & (POOL_TAG | GO_COPY_BAND) == POOL_TAG | GO_COPY_BAND)
        .then_some(guid & (GO_COPY_BAND - 1))
}

pub(crate) fn weighted_pick(weights: &[u32], roll: u32) -> Option<usize> {
    let mut cum = 0u32;
    for (i, &w) in weights.iter().enumerate() {
        cum = cum.saturating_add(w);
        if roll < cum {
            return Some(i);
        }
    }
    None
}

fn pick_weighted<'a, T>(
    ctx: &ReducerContext,
    candidates: &'a [T],
    miss: u32,
    weight: impl Fn(&T) -> u32,
) -> Option<&'a T> {
    let weights: Vec<u32> = candidates.iter().map(weight).collect();
    let total = weights.iter().fold(miss, |sum, w| sum.saturating_add(*w));
    if total == 0 {
        return None;
    }
    weighted_pick(&weights, ctx.random::<u32>() % total).map(|index| &candidates[index])
}

// Imported data holds three levels; the cap stops a malformed link cycle.
const MAX_POOL_DEPTH: u32 = 8;

/// Where a pool rolls: the open world, or one Instance of the pool's map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PoolScope {
    World,
    Instance { instance_id: u64, map_id: u32 },
}

impl PoolScope {
    fn instance_id(self) -> u64 {
        match self {
            Self::World => 0,
            Self::Instance { instance_id, .. } => instance_id,
        }
    }

    fn selection_id(self, pool_id: u32) -> u128 {
        (u128::from(self.instance_id()) << 32) | u128::from(pool_id)
    }

    fn admits_map(self, map_id: u32) -> bool {
        match self {
            Self::World => true,
            Self::Instance { map_id: own, .. } => own == map_id,
        }
    }

    /// The guid of the point's object in this scope, while the point is up here.
    fn active_guid(self, ctx: &ReducerContext, point_id: u64) -> Option<u64> {
        match self {
            Self::World => {
                let guid = pool_point_guid(point_id);
                ctx.db.game_gameobject().guid().find(guid).map(|_| guid)
            }
            Self::Instance { instance_id, .. } => ctx
                .db
                .game_gameobject_pool_copy()
                .by_instance_point()
                .filter((instance_id, point_id))
                .next()
                .map(|copy| pool_copy_guid(copy.copy_id)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PoolTiming<'a> {
    Now,
    AfterRespawnDelay,
    Restore(&'a HashMap<u64, Timestamp>),
}

impl PoolTiming<'_> {
    fn saved(self, ctx: &ReducerContext, point_id: u64) -> Option<u64> {
        let Self::Restore(deadlines) = self else {
            return None;
        };
        let at = deadlines.get(&pool_point_guid(point_id))?;
        (*at > crate::time::now(ctx)).then(|| at.to_micros_since_unix_epoch() as u64)
    }
}

/// The maps an open-world pool arms on: an imported map that no Instance copies.
struct MapFence {
    imported: HashSet<u32>,
    instanceable: HashSet<u32>,
}

impl MapFence {
    fn load(ctx: &ReducerContext) -> Self {
        Self {
            imported: imported_spatial_maps(ctx),
            ..Self::instanceable(ctx)
        }
    }

    /// Fences only the maps an Instance copies, without reading terrain or navigation.
    fn instanceable(ctx: &ReducerContext) -> Self {
        Self {
            imported: HashSet::new(),
            instanceable: ctx
                .db
                .game_map()
                .iter()
                .map(|map| map.id)
                .filter(|&map_id| crate::instance::is_instanceable(ctx, map_id))
                .collect(),
        }
    }

    fn admits(&self, map_id: u32) -> bool {
        pool_member_map_is_live(map_id, &self.imported) && !self.instanceable.contains(&map_id)
    }
}

fn imported_spatial_maps(ctx: &ReducerContext) -> HashSet<u32> {
    crate::terrain::imported_maps(ctx)
        .into_iter()
        .chain(crate::nav::imported_maps(ctx))
        .chain(
            ctx.db
                .game_creature_spawn_map()
                .iter()
                .map(|map| map.map_id),
        )
        .collect()
}

pub(crate) fn pool_member_map_is_live(member_map: u32, imported_maps: &HashSet<u32>) -> bool {
    imported_maps.is_empty() || imported_maps.contains(&member_map)
}

pub(crate) fn eligible_pool_candidates<'a>(
    members: &'a [GameObjectPoolMember],
    active_points: &HashSet<u64>,
    admits_map: impl Fn(u32) -> bool,
) -> Vec<&'a GameObjectPoolMember> {
    members
        .iter()
        .filter(|m| m.weight > 0 && admits_map(m.map_id) && !active_points.contains(&m.point_id))
        .collect()
}

fn pool_limit(ctx: &ReducerContext, pool_id: u32) -> u32 {
    ctx.db
        .game_gameobject_pool()
        .pool_id()
        .find(pool_id)
        .map_or(0, |pool| pool.max_active)
}

fn pool_members(ctx: &ReducerContext, pool_id: u32) -> Vec<GameObjectPoolMember> {
    ctx.db
        .game_gameobject_pool_member()
        .by_pool()
        .filter(&pool_id)
        .collect()
}

fn child_pools(ctx: &ReducerContext, pool_id: u32) -> Vec<GameObjectPoolLink> {
    if pool_id == 0 {
        return Vec::new();
    }
    ctx.db
        .game_gameobject_pool_link()
        .by_parent()
        .filter(&pool_id)
        .collect()
}

/// The pool member an object stands for, and the scope its pool rolls in.
fn pool_point_of(ctx: &ReducerContext, guid: u64) -> Option<(GameObjectPoolMember, PoolScope)> {
    let members = ctx.db.game_gameobject_pool_member();
    if let Some(point_id) = pool_point_id_of(guid) {
        return members
            .point_id()
            .find(point_id)
            .map(|member| (member, PoolScope::World));
    }
    let copy = ctx
        .db
        .game_gameobject_pool_copy()
        .copy_id()
        .find(pool_copy_id_of(guid)?)?;
    let member = members.point_id().find(copy.point_id)?;
    let scope = PoolScope::Instance {
        instance_id: copy.instance_id,
        map_id: member.map_id,
    };
    Some((member, scope))
}

/// The open-world pool member whose object `guid` is.
pub(crate) fn world_pool_member(ctx: &ReducerContext, guid: u64) -> Option<GameObjectPoolMember> {
    ctx.db
        .game_gameobject_pool_member()
        .point_id()
        .find(pool_point_id_of(guid)?)
}

fn pool_is_active(ctx: &ReducerContext, scope: PoolScope, pool_id: u32, depth: u32) -> bool {
    depth <= MAX_POOL_DEPTH
        && (ctx
            .db
            .game_gameobject_pool_selection()
            .id()
            .find(scope.selection_id(pool_id))
            .is_some()
            || pool_members(ctx, pool_id)
                .iter()
                .any(|m| scope.active_guid(ctx, m.point_id).is_some())
            || child_pools(ctx, pool_id)
                .iter()
                .any(|child| pool_is_active(ctx, scope, child.pool_id, depth + 1)))
}

fn despawn_point(ctx: &ReducerContext, scope: PoolScope, point_id: u64) {
    let Some(guid) = scope.active_guid(ctx, point_id) else {
        return;
    };
    GameObject::delete(ctx, guid);
    if let Some(copy_id) = pool_copy_id_of(guid) {
        ctx.db.game_gameobject_pool_copy().copy_id().delete(copy_id);
    }
}

fn despawn_pool(ctx: &ReducerContext, scope: PoolScope, pool_id: u32, depth: u32) {
    if depth > MAX_POOL_DEPTH {
        return;
    }
    ctx.db
        .game_gameobject_pool_selection()
        .id()
        .delete(scope.selection_id(pool_id));
    for member in pool_members(ctx, pool_id) {
        despawn_point(ctx, scope, member.point_id);
    }
    for child in child_pools(ctx, pool_id) {
        despawn_pool(ctx, scope, child.pool_id, depth + 1);
    }
}

// PoolGroup<GameObject>::Spawn1Object calls SetRespawnTime on a newly
// selected member, even in an instance. A zero delay leaves it spawned.
fn replacement_respawn_at(ctx: &ReducerContext, object: &GameObject) -> u64 {
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry);
    // PoolManager preserves the unscaled LoadFromDB roll. The subsequent
    // insert sees the same retained base even when this wait is randomized.
    let delay = compute_respawn_delay(
        ctx,
        object.spawn_flags,
        base_delay(ctx, object, template.as_ref()),
    );
    respawn_deadline(ctx, delay)
}

fn respawn_deadline(ctx: &ReducerContext, delay: u32) -> u64 {
    if delay == 0 {
        0
    } else {
        (crate::time::now_secs(ctx) + u64::from(delay)) * 1_000_000
    }
}

fn activate_point(
    ctx: &ReducerContext,
    scope: PoolScope,
    member: &GameObjectPoolMember,
    timing: PoolTiming<'_>,
) {
    let instance_id = scope.instance_id();
    let guid = match scope {
        PoolScope::World => pool_point_guid(member.point_id),
        PoolScope::Instance { instance_id, .. } => pool_copy_guid(
            ctx.db
                .game_gameobject_pool_copy()
                .insert(GameObjectPoolCopy {
                    copy_id: 0,
                    instance_id,
                    point_id: member.point_id,
                })
                .copy_id,
        ),
    };
    let mut object = GameObject {
        guid,
        template_entry: member.template_entry,
        map_id: member.map_id,
        x: member.x,
        y: member.y,
        z: member.z,
        orientation: member.orientation,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: member.rotation_0,
        rotation_1: member.rotation_1,
        rotation_2: member.rotation_2,
        rotation_3: member.rotation_3,
        animation_progress: member.animation_progress,
        respawn_min_secs: member.respawn_min_secs,
        respawn_max_secs: member.respawn_max_secs,
        spawn_flags: member.spawn_flags,
        despawned: false,
    };
    object.respawn_at_micros = match timing {
        PoolTiming::AfterRespawnDelay => replacement_respawn_at(ctx, &object),
        _ => timing.saved(ctx, member.point_id).unwrap_or(0),
    };
    object.despawned = object.respawn_at_micros != 0;
    object.state = u8::from(object.despawned);
    object.insert(ctx);
}

// A spent point still occupies its slot, even when no copy survived unload.
fn spent_point(ctx: &ReducerContext, scope: PoolScope, member: &GameObjectPoolMember) -> bool {
    scope.admits_map(member.map_id)
        && raid_chest_depleted(
            ctx,
            scope.instance_id(),
            pool_point_guid(member.point_id),
            member.template_entry,
        )
}

fn active_points(
    ctx: &ReducerContext,
    scope: PoolScope,
    members: &[GameObjectPoolMember],
) -> HashSet<u64> {
    members
        .iter()
        .filter(|m| scope.active_guid(ctx, m.point_id).is_some() || spent_point(ctx, scope, m))
        .map(|m| m.point_id)
        .collect()
}

fn active_child_pools(
    ctx: &ReducerContext,
    scope: PoolScope,
    children: &[GameObjectPoolLink],
    left_out: Option<u32>,
    depth: u32,
) -> HashSet<u32> {
    children
        .iter()
        .filter(|child| {
            Some(child.pool_id) != left_out && pool_is_active(ctx, scope, child.pool_id, depth + 1)
        })
        .map(|child| child.pool_id)
        .collect()
}

/// Rolls the pool's members up to its limit (vmangos `PoolGroup::SpawnObject`); returns how many.
fn fill_members(
    ctx: &ReducerContext,
    scope: PoolScope,
    pool_id: u32,
    timing: PoolTiming<'_>,
    fence: Option<&MapFence>,
    depth: u32,
) -> usize {
    let limit = pool_limit(ctx, pool_id) as usize;
    let members = pool_members(ctx, pool_id);
    let mut taken = active_points(ctx, scope, &members);
    // Child pools and members share the limit, as vmangos `mSpawnedPools` counts both.
    let children_up = active_child_pools(ctx, scope, &child_pools(ctx, pool_id), None, depth).len();
    let held = taken.len() + children_up;
    let restore_timers = matches!(timing, PoolTiming::Restore(_))
        && (held == 0 || chest::reserved_pools(ctx, scope).contains(&pool_id));
    let mut brought_up = 0;
    // Only an all-explicit, one-place group has an unclaimed tail. Its weights
    // are already in basis points, so the tail belongs on the same roll.
    let miss = if held == 0 && limit == 1 {
        ctx.db
            .game_gameobject_pool_link()
            .pool_id()
            .find(pool_id)
            .map_or(0, |link| link.member_miss_bp)
    } else {
        0
    };
    while held + brought_up < limit {
        let candidates = eligible_pool_candidates(&members, &taken, |map_id| {
            scope.admits_map(map_id) && fence.is_none_or(|fence| fence.admits(map_id))
        });
        // PoolGroup::SpawnObject restores timed points before rolling remaining
        // places in a fresh group. Child group selection is still a new roll.
        let saved = if restore_timers {
            candidates
                .iter()
                .find(|m| timing.saved(ctx, m.point_id).is_some())
        } else {
            None
        };
        let Some(chosen) = saved.or_else(|| pick_weighted(ctx, &candidates, miss, |m| m.weight))
        else {
            break;
        };
        taken.insert(chosen.point_id);
        // Checked on the pick, not on every candidate, to read one link list per object.
        if crate::game_events::kept_out_of_pools(ctx, pool_point_guid(chosen.point_id)) {
            continue;
        }
        // Reject before reserving an instance copy ID or counting the point as active.
        if ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(chosen.template_entry)
            .is_none()
        {
            spacetimedb::log::warn!(
                "Skipping pool point {} with missing template {}",
                chosen.point_id,
                chosen.template_entry
            );
            continue;
        }
        activate_point(ctx, scope, chosen, timing);
        brought_up += 1;
    }
    brought_up
}

/// Rolls child pools, never `left_out`, up to the pool's limit; returns whether any came up.
fn fill_children(
    ctx: &ReducerContext,
    scope: PoolScope,
    pool_id: u32,
    timing: PoolTiming<'_>,
    fence: Option<&MapFence>,
    left_out: Option<u32>,
    depth: u32,
) -> bool {
    let mut children = child_pools(ctx, pool_id);
    if children.is_empty() {
        return false;
    }
    children.sort_by_key(|child| child.pool_id);
    let limit = pool_limit(ctx, pool_id);
    let members_up = active_points(ctx, scope, &pool_members(ctx, pool_id)).len();
    let mut active = active_child_pools(ctx, scope, &children, left_out, depth);
    // Recreate actual selections before rolling the other slots. Merely counting a
    // depleted descendant as active in pool_is_active would skip its unspent siblings.
    let reserved = chest::reserved_pools(ctx, scope);
    let mut brought_up = false;
    while active.len() + members_up < limit as usize {
        let eligible = |child: &GameObjectPoolLink| {
            Some(child.pool_id) != left_out && !active.contains(&child.pool_id)
        };
        let chosen = if let Some(child) = children
            .iter()
            .find(|child| eligible(child) && reserved.contains(&child.pool_id))
        {
            Some(child)
        } else if children.iter().any(|child| child.chance_bp != 0) {
            crate::pool::roll_one(
                limit,
                &children,
                |child| child.chance_bp,
                eligible,
                &mut || ctx.random::<u64>(),
            )
        } else {
            // Also supports weighted links imported before raw chances were stored.
            let candidates: Vec<_> = children.iter().filter(|child| eligible(child)).collect();
            pick_weighted(ctx, &candidates, 0, |child| child.weight).copied()
        };
        let Some(child) = chosen else { break };
        let chosen = child.pool_id;
        active.insert(chosen);
        ctx.db
            .game_gameobject_pool_selection()
            .insert(GameObjectPoolSelection {
                id: scope.selection_id(chosen),
                instance_id: scope.instance_id(),
            });
        spawn_pool(ctx, scope, chosen, timing, fence, depth + 1);
        brought_up = true;
    }
    brought_up
}

/// Brings up child pools, then members (vmangos `PoolManager::SpawnPool`); whether any came up.
fn spawn_pool(
    ctx: &ReducerContext,
    scope: PoolScope,
    pool_id: u32,
    timing: PoolTiming<'_>,
    fence: Option<&MapFence>,
    depth: u32,
) -> bool {
    if depth > MAX_POOL_DEPTH {
        return false;
    }
    let children = fill_children(ctx, scope, pool_id, timing, fence, None, depth);
    let members = fill_members(ctx, scope, pool_id, timing, fence, depth) > 0;
    children || members
}

/// Takes a used object out of its pool and rolls a replacement; `false` outside a pool.
/// docs/schema.md#gameobject-pools gives the rule.
pub(crate) fn pool_member_used_up(ctx: &ReducerContext, guid: u64) -> bool {
    let Some((member, scope)) = pool_point_of(ctx, guid) else {
        return false;
    };
    despawn_point(ctx, scope, member.point_id);
    update_pool(ctx, scope, member.pool_id, None);
    true
}

/// PoolManager::UpdatePool rotates a selected child at its parent, even when the
/// trigger is an event ending and the point itself has no live object.
fn update_pool(
    ctx: &ReducerContext,
    scope: PoolScope,
    pool_id: u32,
    fence: Option<&MapFence>,
) -> bool {
    let timing = PoolTiming::AfterRespawnDelay;
    let Some(parent) = ctx
        .db
        .game_gameobject_pool_link()
        .pool_id()
        .find(pool_id)
        .map(|link| link.parent_pool_id)
        .filter(|&parent| parent != 0)
    else {
        return fill_members(ctx, scope, pool_id, timing, fence, 0) > 0;
    };
    if chest::reserved_pools(ctx, scope).contains(&pool_id) {
        return spawn_pool(ctx, scope, pool_id, timing, fence, 0);
    }
    let moved = fill_children(ctx, scope, parent, timing, fence, Some(pool_id), 0);
    if moved {
        despawn_pool(ctx, scope, pool_id, 0);
    }
    moved
}

/// Deletes `gathered_guid` and rolls the pool's members up again at once.
#[cfg(feature = "debug_reducers")]
pub(crate) fn reroll_pool(ctx: &ReducerContext, pool_id: u32, gathered_guid: u64) {
    crate::GameObject::delete(ctx, gathered_guid);
    fill_members(ctx, PoolScope::World, pool_id, PoolTiming::Now, None, 0);
}

fn arm_world_root(ctx: &ReducerContext, pool_id: u32, fence: &MapFence) {
    despawn_pool(ctx, PoolScope::World, pool_id, 0);
    if crate::game_events::pool_shows(ctx, pool_id) {
        spawn_pool(
            ctx,
            PoolScope::World,
            pool_id,
            PoolTiming::Now,
            Some(fence),
            0,
        );
    }
}

/// PoolManager::SpawnPoolInMaps and UpdatePoolInMaps visit each loaded copy of the map.
fn event_scopes(ctx: &ReducerContext, map: Option<u32>) -> Vec<PoolScope> {
    use crate::instance::game_instance;
    let mut scopes = Vec::new();
    if map.is_none_or(|map| !crate::instance::is_instanceable(ctx, map)) {
        scopes.push(PoolScope::World);
    }
    if let Some(map_id) = map.filter(|_| crate::instance::hosts_instance_populations(ctx)) {
        scopes.extend(
            ctx.db
                .game_instance()
                .by_map()
                .filter(&map_id)
                .filter(|run| !crate::instance::unloaded(ctx, run.instance_id))
                .map(|run| PoolScope::Instance {
                    instance_id: run.instance_id,
                    map_id,
                }),
        );
    }
    scopes
}

pub(crate) fn show_event_pool(ctx: &ReducerContext, pool_id: u32, shows: bool) -> usize {
    let map = ctx
        .db
        .game_gameobject_pool_link()
        .pool_id()
        .find(pool_id)
        .map(|link| link.map_id);
    let mut changed = 0;
    for scope in event_scopes(ctx, map) {
        if pool_is_active(ctx, scope, pool_id, 0) == shows {
            continue;
        }
        if shows {
            let fence = (scope == PoolScope::World).then(|| MapFence::instanceable(ctx));
            spawn_pool(ctx, scope, pool_id, PoolTiming::Now, fence.as_ref(), 0);
        } else {
            despawn_pool(ctx, scope, pool_id, 0);
        }
        changed += 1;
    }
    changed
}

pub(crate) fn arm_pool(ctx: &ReducerContext, pool_id: u32) {
    arm_world_root(ctx, pool_id, &MapFence::load(ctx));
}

fn is_world_root(ctx: &ReducerContext, pool_id: u32) -> bool {
    ctx.db
        .game_gameobject_pool_link()
        .pool_id()
        .find(pool_id)
        .is_none_or(|link| link.parent_pool_id == 0)
}

fn top_pool(ctx: &ReducerContext, mut pool_id: u32) -> u32 {
    for _ in 0..MAX_POOL_DEPTH {
        match ctx.db.game_gameobject_pool_link().pool_id().find(pool_id) {
            Some(link) if link.parent_pool_id != 0 => pool_id = link.parent_pool_id,
            _ => break,
        }
    }
    pool_id
}

// One roll call takes at most 250 pools; the importer groups them to bring up at most 250 objects.
const MAX_POOLS_PER_ROLL: usize = 250;

/// Rolls the listed top-level open-world pools afresh, as `;`-separated pool ids.
#[reducer]
pub fn arm_pools(ctx: &ReducerContext, packed: String) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let pool_ids = packed
        .split(';')
        .filter(|id| !id.is_empty())
        .map(|id| id.parse::<u32>().map_err(|_| format!("bad pool id: {id}")))
        .collect::<Result<Vec<u32>, String>>()?;
    if pool_ids.len() > MAX_POOLS_PER_ROLL {
        return Err(format!(
            "{} pools are more than one call rolls ({MAX_POOLS_PER_ROLL})",
            pool_ids.len()
        ));
    }
    if let Some(pool_id) = pool_ids.iter().find(|&&id| !is_world_root(ctx, id)) {
        return Err(format!("pool {pool_id} is not a top-level pool"));
    }
    let fence = MapFence::instanceable(ctx);
    for pool_id in pool_ids {
        arm_world_root(ctx, pool_id, &fence);
    }
    Ok(())
}

/// Rolls every top-level open-world pool afresh; a Realm with more than one call's worth refuses.
#[reducer]
pub fn arm_all_pools(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let roots: Vec<u32> = ctx
        .db
        .game_gameobject_pool()
        .iter()
        .map(|pool| pool.pool_id)
        .filter(|&pool_id| is_world_root(ctx, pool_id))
        .collect();
    if roots.len() > MAX_POOLS_PER_ROLL {
        return Err(format!(
            "{} top-level pools are more than one call rolls; roll them with arm_pools in batches",
            roots.len()
        ));
    }
    let fence = MapFence::load(ctx);
    for pool_id in roots {
        arm_world_root(ctx, pool_id, &fence);
    }
    Ok(())
}

/// Rolls the top-level pools of `map_id` for a new Instance of that map.
pub(crate) fn arm_instance_pools(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    deadlines: &HashMap<u64, Timestamp>,
) {
    let scope = PoolScope::Instance {
        instance_id,
        map_id,
    };
    let roots: Vec<u32> = ctx
        .db
        .game_gameobject_pool_link()
        .by_map()
        .filter(&map_id)
        .filter(|link| link.parent_pool_id == 0)
        .map(|link| link.pool_id)
        .filter(|&pool_id| crate::game_events::pool_shows(ctx, pool_id))
        .collect();
    let timing = if deadlines.is_empty() {
        PoolTiming::Now
    } else {
        PoolTiming::Restore(deadlines)
    };
    for pool_id in roots {
        spawn_pool(ctx, scope, pool_id, timing, None, 0);
    }
}

/// Forgets an Instance's pool objects; the caller deletes the objects themselves.
pub(crate) fn forget_instance_pools(ctx: &ReducerContext, instance_id: u64) {
    chest::clear_instance(ctx, instance_id);
    let selections = ctx.db.game_gameobject_pool_selection();
    for id in selections
        .by_instance()
        .filter(instance_id)
        .map(|row| row.id)
        .collect::<Vec<_>>()
    {
        selections.id().delete(id);
    }
    let copies = ctx.db.game_gameobject_pool_copy();
    let copy_ids: Vec<u64> = copies
        .by_instance_point()
        .filter(instance_id)
        .map(|copy| copy.copy_id)
        .collect();
    for copy_id in copy_ids {
        copies.copy_id().delete(copy_id);
    }
}

const RESPAWN_WINDOW_MICROS: u64 = 180_000_000;

pub(crate) fn respawn_window_micros(respawn_secs: u32) -> u64 {
    if respawn_secs == 0 {
        RESPAWN_WINDOW_MICROS
    } else {
        respawn_secs as u64 * 1_000_000
    }
}

// DoLootRelease starts this cooldown only if the chest still holds loot.
const PARTLY_LOOTED_CHEST_SECS: u32 = 5 * 60;

fn now_micros(ctx: &ReducerContext) -> u64 {
    crate::time::now(ctx).to_micros_since_unix_epoch() as u64
}

// LoadFromDB samples a placement range once per loaded lifetime. Keep the
// authored range intact for instance copies, operator edits and later loads.
// Fixed ranges and live template fallbacks need no row unless overridden.
#[table(accessor = game_object_respawn_delay)]
pub struct ObjectRespawnDelay {
    #[primary_key]
    pub go_guid: u64,
    pub seconds: u32,
}

fn forget_delay(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_object_respawn_delay().go_guid().delete(guid);
}

fn set_delay(ctx: &ReducerContext, go_guid: u64, seconds: u32) {
    let delays = ctx.db.game_object_respawn_delay();
    let row = ObjectRespawnDelay { go_guid, seconds };
    if let Some(old) = delays.go_guid().find(go_guid) {
        if old.seconds != seconds {
            delays.go_guid().update(row);
        }
    } else {
        delays.insert(row);
    }
}

fn variable_delay(object: &GameObject) -> bool {
    object.respawn_min_secs.max(1) < object.respawn_max_secs
}

fn load_delay(ctx: &ReducerContext, object: &GameObject, template: &GameObjectTemplate) {
    if variable_delay(object) {
        base_delay(ctx, object, Some(template));
    }
}

fn load_resident_delay(ctx: &ReducerContext, object: &GameObject) {
    if !variable_delay(object) {
        return;
    }
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    {
        base_delay(ctx, object, Some(&template));
    }
}

fn configured_delay(ctx: &ReducerContext, object: &GameObject, fallback: u32) -> u32 {
    let draw = if variable_delay(object) {
        ctx.random()
    } else {
        0
    };
    spawn_respawn_secs(
        object.respawn_min_secs,
        object.respawn_max_secs,
        fallback,
        draw,
    )
}

fn base_delay(
    ctx: &ReducerContext,
    object: &GameObject,
    template: Option<&GameObjectTemplate>,
) -> u32 {
    if let Some(row) = ctx
        .db
        .game_object_respawn_delay()
        .go_guid()
        .find(object.guid)
    {
        return row.seconds;
    }
    if let Some(t) = template {
        let query = match t.type_id {
            go_type::QUESTGIVER | go_type::FLAG_STAND | go_type::FLAG_DROP => {
                ctx.db.game_gameobject_query().entry().find(t.entry)
            }
            _ => None,
        };
        if persistent_placement(t, query.as_ref()) {
            return 0;
        }
    }
    // Placements resident across publish have no historical roll. Sample
    // them at first use and retain that value just as on a fresh load.
    let seconds = configured_delay(ctx, object, template.map_or(0, |t| t.respawn_secs));
    if variable_delay(object) {
        set_delay(ctx, object.guid, seconds);
    }
    seconds
}

fn placement_delay(
    ctx: &ReducerContext,
    object: &GameObject,
    template: &GameObjectTemplate,
) -> u32 {
    compute_respawn_delay(
        ctx,
        object.spawn_flags,
        base_delay(ctx, object, Some(template)),
    )
}

fn compute_respawn_delay(ctx: &ReducerContext, flags: u32, base: u32) -> u32 {
    if base == 0 {
        return 0;
    }
    use lyracore_shared::constants::creature_spawn_flags::{
        DYNAMIC_RESPAWN_TIME, RANDOM_RESPAWN_TIME,
    };
    let percent = if flags & RANDOM_RESPAWN_TIME != 0 {
        90 + ctx.random::<u32>() % 21
    } else {
        100
    };
    let sessions = if flags & DYNAMIC_RESPAWN_TIME != 0 {
        crate::native::vendor_session_population(ctx) as u32
    } else {
        0
    };
    adjusted_respawn(base, percent, sessions)
}

fn adjusted_respawn(base: u32, percent: u32, sessions: u32) -> u32 {
    const POPULATION: u32 = 2500;
    let rolled = (u64::from(base) * u64::from(percent) / 100).min(u64::from(u32::MAX));
    (rolled * u64::from(POPULATION) / u64::from(sessions.max(POPULATION))) as u32
}

/// A spawn's respawn delay in seconds: a `draw` from its own range, else `template_secs`.
/// vmangos GetRandomRespawnTime draws between `spawntimesecsmin` and `spawntimesecsmax`.
pub(crate) fn spawn_respawn_secs(
    min_secs: u32,
    max_secs: u32,
    template_secs: u32,
    draw: u32,
) -> u32 {
    if max_secs == 0 {
        return template_secs;
    }
    let low = min_secs.clamp(1, max_secs);
    let span = u64::from(max_secs - low) + 1;
    low + u32::try_from(u64::from(draw) % span).expect("a remainder below the span fits in u32")
}

/// GameObject::getLootState is independent of the visible GO_STATE and summon lifetime.
pub(crate) fn loot_state(ctx: &ReducerContext, object: &GameObject, kind: u8) -> u8 {
    let pending = script::deactivating(ctx, object.guid);
    // A trap is GO_NOT_READY only until its first Update. The resulting
    // start-delay cooldown blocks detection but leaves its loot state READY.
    let waiting = match kind {
        go_type::CHEST => chest::restocking(ctx, object.guid),
        go_type::TRAP => environment::awaiting_update(ctx, object.guid),
        _ => false,
    };
    loot_state_for(kind, object.state, pending, waiting, || match kind {
        go_type::DOOR | go_type::BUTTON => door_or_button_active(ctx, object.guid),
        go_type::CHEST => opened_phase(ctx, object) == ChestPhase::Opened,
        go_type::GOOBER => object.state != 0,
        go_type::FISHING_NODE => loot_window_open(ctx, object.guid),
        go_type::FISHING_HOLE => has_loot_openers(ctx, object.guid),
        _ => false,
    })
}

fn loot_state_for(
    kind: u8,
    state: u8,
    pending: bool,
    waiting: bool,
    active: impl FnOnce() -> bool,
) -> u8 {
    if pending {
        3
    } else if waiting || (kind == go_type::FISHING_NODE && state == 0) {
        0
    } else if active() {
        2
    } else {
        1
    }
}

#[test]
fn loot_state_distinguishes_waiting_bobbers_restock_and_queued_deactivation() {
    use go_type::{CHEST, DOOR, FISHING_NODE};
    assert_eq!(loot_state_for(FISHING_NODE, 0, false, false, || false), 0);
    assert_eq!(loot_state_for(FISHING_NODE, 1, false, false, || false), 1);
    assert_eq!(loot_state_for(CHEST, 0, false, true, || true), 0);
    assert_eq!(loot_state_for(CHEST, 0, false, false, || true), 2);
    assert_eq!(loot_state_for(DOOR, 1, false, false, || false), 1);
    assert_eq!(loot_state_for(DOOR, 0, true, false, || true), 3);
}

/// The loot lifecycle of a chest, independent of its visible pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChestPhase {
    /// Closed, with no loot rolled.
    Ready,
    /// Loot rolled: open, or closed again by a Loot Release that left loot.
    Opened,
    /// Looted and hidden until it respawns.
    Despawned,
}

// Legacy publish repair predates opener records and must infer use from the placement.
pub(crate) fn chest_phase(state: u8, respawn_at_micros: u64, despawned: bool) -> ChestPhase {
    if despawned {
        ChestPhase::Despawned
    } else if state == 0 && respawn_at_micros == 0 {
        ChestPhase::Ready
    } else {
        ChestPhase::Opened
    }
}

// A configured zero leaves a depleted chest gone. Random or population
// scaling must not turn a timed placement into a permanent depletion.
fn depletion_delay(kind: u8, instance_id: u64, base: u32, scaled: u32) -> u32 {
    match kind {
        go_type::CHEST if base == 0 => 0,
        go_type::CHEST => scaled.max(1),
        go_type::FISHING_HOLE if instance_id != 0 => 0,
        _ => scaled,
    }
}

fn record_loot_opener(ctx: &ReducerContext, source: u64, viewer: u64) -> (u64, bool) {
    let openers = ctx.db.game_corpse_loot_eligible();
    if let Some(opener) = openers
        .by_corpse()
        .filter(source)
        .find(|row| row.eligible_guid == viewer)
    {
        return (opener.id, false);
    }
    let opener = openers.insert(crate::CorpseLootEligible {
        id: 0,
        corpse_guid: source,
        eligible_guid: viewer,
    });
    (opener.id, true)
}

fn record_chest_opener(ctx: &ReducerContext, source: u64, viewer: u64) -> u64 {
    let (id, first) = record_loot_opener(ctx, source, viewer);
    crate::loot::fill_chest_lists(ctx, source, viewer, id, first);
    id
}

// Fishing holes use their owner's current catch, separate from chest assignments.
fn fishing_hole_holds_loot(ctx: &ReducerContext, chest_guid: u64, looter_guid: u64) -> bool {
    if crate::loot::purse(ctx, chest_guid) != 0 {
        return true;
    }
    let takers: Vec<u64> = ctx
        .db
        .game_corpse_loot_eligible()
        .by_corpse()
        .filter(&chest_guid)
        .map(|opener| opener.eligible_guid)
        .chain(std::iter::once(looter_guid))
        .collect();
    ctx.db
        .game_corpse_loot()
        .by_corpse()
        .filter(&chest_guid)
        .any(|row| takers.iter().any(|&taker| row.takeable_by(ctx, taker)))
}

// A partial release leaves GO_ACTIVATED and its existing roll intact.
// Reaping the roll on full release also clears its opener records.
fn has_loot_openers(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_corpse_loot_eligible()
        .by_corpse()
        .filter(guid)
        .next()
        .is_some()
}

fn other_loot_window_open(ctx: &ReducerContext, go_guid: u64, character_guid: u64) -> bool {
    ctx.db
        .game_native_player()
        .by_open_loot()
        .filter(go_guid)
        .any(|player| player.character_guid != character_guid)
}

// Loot::clear invalidates every viewer. A forced reset must not run
// DoLootRelease again when a former opener disconnects or closes the window.
fn discard_loot(ctx: &ReducerContext, go_guid: u64) {
    crate::loot::reap_corpse_loot_family(ctx, go_guid);
    let players = ctx.db.game_native_player();
    let open: Vec<_> = players.by_open_loot().filter(go_guid).collect();
    for mut player in open {
        player.open_loot = 0;
        players.connection_id().update(player);
    }
}

// A deferred GO_JUST_DEACTIVATED belongs to this placement's current
// lifetime. A replacement can reuse the same GUID before the pass ends.
fn cancel_depletion(guid: u64) {
    crate::pass::with_open(|pass| pass.depleted_chests.retain(|&pending| pending != guid));
}

// DoLootRelease clears loot immediately. GameObject::Update processes
// GO_JUST_DEACTIVATED after the spell has sent its loot window and execution log.
fn despawn_chest(ctx: &ReducerContext, chest: GameObject, template: &GameObjectTemplate) {
    discard_loot(ctx, chest.guid);
    if crate::pass::with_open(|pass| pass.depleted_chests.push(chest.guid)).is_none() {
        hide_depleted_chest(ctx, chest, template);
    }
}

pub(crate) fn finish_depleted_chest(ctx: &ReducerContext, guid: u64) {
    let Some(chest) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| !go.despawned)
    else {
        return;
    };
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(chest.template_entry)
    {
        hide_depleted_chest(ctx, chest, &template);
    }
}

fn hide_depleted_chest(ctx: &ReducerContext, mut chest: GameObject, template: &GameObjectTemplate) {
    if summoned_only(ctx, &chest) {
        hide(ctx, chest);
        return;
    }
    deactivation_visuals(ctx, &chest, template);
    let base = base_delay(ctx, &chest, Some(template));
    let scaled = compute_respawn_delay(ctx, chest.spawn_flags, base);
    let delay = depletion_delay(template.type_id, chest.instance_id, base, scaled);
    if delay != 0 && pool_member_used_up(ctx, chest.guid) {
        return;
    }
    chest.despawned = true;
    chest.respawn_at_micros = respawn_deadline(ctx, delay);
    chest.update(ctx);
}

/// Release closes a chest with loot left and starts its five-minute cooldown.
pub(crate) fn chest_loot_released(ctx: &ReducerContext, looter_guid: u64, go_guid: u64) {
    let Some(chest) = ctx.db.game_gameobject().guid().find(go_guid) else {
        return;
    };
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(chest.template_entry)
    else {
        return;
    };
    if template.type_id == go_type::FISHING_NODE {
        if script::creator(ctx, go_guid) == looter_guid {
            let _ = despawn_from_relay(ctx, go_guid);
        }
        return;
    }
    if template.is_fishing_hole() {
        if ctx
            .db
            .game_corpse_loot_eligible()
            .by_corpse()
            .filter(go_guid)
            .any(|row| row.eligible_guid == looter_guid)
            && !fishing_hole_holds_loot(ctx, go_guid, looter_guid)
        {
            fishing::release_hole(ctx, chest, &template);
        }
        return;
    }
    if template.type_id != go_type::CHEST
        || chest::restocking(ctx, go_guid)
        || chest.despawned
        || !ctx
            .db
            .game_corpse_loot_eligible()
            .by_corpse()
            .filter(go_guid)
            .any(|opener| opener.eligible_guid == looter_guid)
    {
        return;
    }
    if chest::temporary_party_loot(ctx, &chest) {
        chest::ready(ctx, chest);
    } else if chest::holds_loot(ctx, go_guid) {
        chest::close(ctx, chest, 0);
    } else {
        chest_emptied(ctx, looter_guid, chest, &template);
    }
}

/// Releases each open chest as one of its looters would. A restart has closed their windows.
pub(crate) fn release_chests_at_restart(ctx: &ReducerContext) {
    let objects = ctx.db.game_gameobject();
    let openers = ctx.db.game_corpse_loot_eligible();
    let open: BTreeMap<u64, u64> = openers
        .iter()
        .map(|opener| (opener.corpse_guid, opener.eligible_guid))
        .filter(|&(source, _)| objects.guid().find(source).is_some_and(|go| go.state == 1))
        .collect();
    for (chest, looter) in open {
        chest_loot_released(ctx, looter, chest);
    }
}

/// vmangos `DoLootRelease`: run the chest event before checking for another use.
fn chest_emptied(
    ctx: &ReducerContext,
    looter_guid: u64,
    mut chest: GameObject,
    template: &GameObjectTemplate,
) {
    let event_id = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(template.entry)
        .map_or(0, |start| start.event_id);
    if event_id != 0 {
        // An opener ID belongs to one roll even when the placement GUID is reused.
        let openers = ctx.db.game_corpse_loot_eligible();
        let Some(opener) = openers.by_corpse().filter(chest.guid).next() else {
            return;
        };
        if let Some(looter) = ctx.db.game_world_entity().guid().find(looter_guid) {
            crate::spell::send_event::dispatch(ctx, &looter, event_id, chest.guid);
        } else {
            crate::creatures::start_script(
                ctx,
                ScriptTable::Event,
                event_id,
                looter_guid,
                chest.guid,
            );
        }
        // The event can retire this roll or remove its placement synchronously.
        if openers.id().find(opener.id).is_none() {
            return;
        }
        let Some(current) = ctx.db.game_gameobject().guid().find(chest.guid) else {
            return;
        };
        if current.despawned || current.template_entry != template.entry {
            return;
        }
        chest = current;
    }
    chest::emptied(ctx, looter_guid, chest, template);
}

pub(crate) fn loot_window_open(ctx: &ReducerContext, go_guid: u64) -> bool {
    ctx.db
        .game_native_player()
        .by_open_loot()
        .filter(go_guid)
        .next()
        .is_some()
}

// GameObject::Update compares time(nullptr) strictly past the whole-second cooldown.
// A zero delay disables door/button resets, but a goober still deactivates next second.
fn reset_deadline(now: u64, kind: u8, auto_close: u32, lifetime: u64) -> u64 {
    let seconds = auto_close >> 16;
    if seconds == 0 && kind != go_type::GOOBER {
        return lifetime;
    }
    activation_deadline(now, seconds, lifetime)
}

fn activation_deadline(now: u64, seconds: u32, lifetime: u64) -> u64 {
    let reset = (now / 1_000_000 + u64::from(seconds) + 1) * 1_000_000;
    if lifetime == 0 {
        reset
    } else {
        reset.min(lifetime)
    }
}

// SwitchDoorOrButton toggles the current pose on both use and reset.
// ACTIVE_ALTERNATIVE (2) closes just like ACTIVE (1 in Module storage).
fn switched_state(state: u8) -> u8 {
    u8::from(state == 0)
}

fn activate_door_or_button(ctx: &ReducerContext, object: &mut GameObject) -> bool {
    if door_or_button_active(ctx, object.guid) || script::deactivating(ctx, object.guid) {
        return false;
    }
    ctx.db
        .game_active_door_or_button()
        .insert(ActiveDoorOrButton { guid: object.guid });
    object.state = switched_state(object.state);
    true
}

pub(crate) fn use_door_or_button(
    ctx: &ReducerContext,
    object: GameObject,
    template: &GameObjectTemplate,
) {
    switch_door_or_button(ctx, object, template, false);
}

pub(crate) fn use_alternative_door_or_button(
    ctx: &ReducerContext,
    object: GameObject,
    template: &GameObjectTemplate,
) {
    switch_door_or_button(ctx, object, template, true);
}

fn switch_door_or_button(
    ctx: &ReducerContext,
    mut object: GameObject,
    template: &GameObjectTemplate,
    alternative: bool,
) {
    if begin_door_use(ctx, &mut object, template, alternative) {
        object.update(ctx);
    }
}

fn begin_door_use(
    ctx: &ReducerContext,
    object: &mut GameObject,
    template: &GameObjectTemplate,
    alternative: bool,
) -> bool {
    if !activate_door_or_button(ctx, object) {
        return false;
    }
    if alternative && object.state == 1 {
        object.state = 2;
    }
    object.respawn_at_micros = reset_deadline(
        now_micros(ctx),
        template.type_id,
        template.data0,
        object.respawn_at_micros,
    );
    true
}

fn end_door_use(ctx: &ReducerContext, object: &mut GameObject) -> bool {
    if !ctx
        .db
        .game_active_door_or_button()
        .guid()
        .delete(object.guid)
    {
        return false;
    }
    object.state = switched_state(object.state);
    true
}

// ResetDoorOrButton switches the pose now. Until the next Update processes
// GO_JUST_DEACTIVATED even another script cannot reopen it.
fn reset_door_or_button(ctx: &ReducerContext, object: &mut GameObject) -> bool {
    if script::deactivating(ctx, object.guid) || !end_door_use(ctx, object) {
        return false;
    }
    object.respawn_at_micros = 0;
    script::queue_deactivation(ctx, object.guid, 0);
    true
}

fn clear_activation(ctx: &ReducerContext, object: &mut GameObject, kind: u8) {
    match kind {
        go_type::DOOR | go_type::BUTTON => {
            end_door_use(ctx, object);
        }
        go_type::GOOBER => {
            object.state = 0;
            ctx.db
                .game_gameobject_trap_cooldown()
                .go_guid()
                .delete(object.guid);
        }
        _ => {}
    }
}

// GameObject::Update, GO_JUST_DEACTIVATED. NO_DESPAWN added at load is
// not a template flag. Instances retain only the two mutable lock bits.
fn deactivation_visuals(
    ctx: &ReducerContext,
    object: &GameObject,
    template: &GameObjectTemplate,
) -> bool {
    if object.animation_progress == 0 {
        let consumable = match template.type_id {
            go_type::GOOBER => template.data1 & go_activation::CONSUMABLE != 0,
            go_type::CHEST => ctx
                .db
                .game_gameobject_query()
                .entry()
                .find(template.entry)
                .is_some_and(|q| q.data.get(3).is_some_and(|&word| word != 0)),
            _ => false,
        };
        if !consumable {
            return false;
        }
    }
    crate::native::object::despawn_anim(ctx, object.guid);
    let base = loaded_flags(ctx, object, template);
    let current = script::flags(ctx, object.guid, base);
    let mut flags = template.flags;
    if crate::instance::is_instanceable(ctx, object.map_id) {
        const LOCK_OR_NO_INTERACT: u32 = 0x02 | 0x10;
        flags = (flags & !LOCK_OR_NO_INTERACT) | (current & LOCK_OR_NO_INTERACT);
    }
    // Only persist an override when reading the placement would yield
    // different flags (including NO_DESPAWN added at load).
    if flags == base {
        script::clear_flags(ctx, object.guid);
    } else {
        script::store_flags(ctx, object.guid, flags);
    }
    flags != current
}

fn reset_activation(ctx: &ReducerContext, mut object: GameObject, template: &GameObjectTemplate) {
    if matches!(template.type_id, go_type::DOOR | go_type::BUTTON) {
        if reset_door_or_button(ctx, &mut object) {
            object.update(ctx);
        }
        return;
    }
    deactivation_visuals(ctx, &object, template);
    clear_activation(ctx, &mut object, template.type_id);
    object.respawn_at_micros = 0;
    if summoned_only(ctx, &object) {
        hide(ctx, object);
        return;
    }
    if object.instance_id == 0 {
        clear_lock(ctx, object.guid);
    }
    let delay = placement_delay(ctx, &object, template);
    if delay != 0 {
        if pool_member_used_up(ctx, object.guid) {
            return;
        }
        object.despawned = true;
        object.respawn_at_micros = respawn_deadline(ctx, delay);
    }
    object.update(ctx);
}

/// Runs an object's elapsed cooldown, summon or respawn timer.
pub(crate) fn respawn_timer_elapsed(ctx: &ReducerContext, go_guid: u64) {
    let Some(object) = ctx.db.game_gameobject().guid().find(go_guid) else {
        return;
    };
    if object.respawn_at_micros == 0 || object.respawn_at_micros > now_micros(ctx) {
        return;
    }
    if !crate::game_events::spawn_shows(ctx, spawn_guid_of(ctx, &object)) {
        unload(ctx, object);
        return;
    }
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry);
    if template
        .as_ref()
        .is_some_and(|row| row.type_id == go_type::FISHING_NODE)
    {
        if let Some(cast) = ctx.db.game_fishing_channel().bobber().find(go_guid) {
            fishing::elapsed(ctx, object, cast);
            return;
        }
    }
    if let Some(template) = template.as_ref().filter(|template| {
        !object.despawned
            && match template.type_id {
                go_type::DOOR | go_type::BUTTON => door_or_button_active(ctx, object.guid),
                go_type::GOOBER => object.state != 0,
                _ => false,
            }
    }) {
        reset_activation(ctx, object, template);
        return;
    }
    if let Some(template) = template
        .as_ref()
        .filter(|t| t.type_id == go_type::CHEST && !object.despawned)
    {
        chest::elapsed(ctx, object, template);
        return;
    }
    // GameObject::Update (GO_READY) wakes a linked trap on spawn timer
    // expiry, not on a door's auto-close or a chest's restock.
    if template.as_ref().is_some_and(|t| {
        matches!(
            t.type_id,
            go_type::BUTTON | go_type::CHEST | SPELL_FOCUS | go_type::GOOBER
        )
    }) {
        respawn_linked_trap(ctx, &object);
    }
    if summoned_only(ctx, &object) {
        if loot_window_open(ctx, go_guid) {
            return;
        }
        // Temporary objects expire through GameObject::Delete. A permanent
        // placement with a negative spawn time only goes dormant.
        if script::is_summon(go_guid) {
            let _ = remove_from_script(ctx, &object);
        } else {
            // ClearAllUsesData runs on timer expiry, before a later
            // command 9 can reuse the same negative-time placement.
            ctx.db.game_gameobject_uses().guid().delete(go_guid);
            ctx.db.game_gameobject_skillups().go_guid().delete(go_guid);
            hide(ctx, object);
        }
        return;
    }
    if let Some(delay) = environment::mine_delay(ctx, &object) {
        let mut mine = object;
        mine.respawn_at_micros = respawn_deadline(ctx, delay);
        mine.update(ctx);
        return;
    }
    // A visible, inactive door may have a script-selected pose. Expiring a
    // stale timer must not turn that pose into an activation or a respawn.
    if !object.despawned
        && template
            .as_ref()
            .is_some_and(|t| matches!(t.type_id, go_type::DOOR | go_type::BUTTON))
    {
        let mut resting = object;
        resting.respawn_at_micros = 0;
        resting.update(ctx);
        return;
    }
    if object.despawned || object.state == 1 {
        // GO_READY expiry explicitly clears the slow-open banner's delay
        // after its spawn animation. Script loads are not timer expiry.
        if template.is_some_and(|t| has_slow_open_lock(ctx, t.lock_id)) {
            set_delay(ctx, object.guid, 0);
        }
        respawn(ctx, object);
    }
}

/// Shows or hides a world object as its Game Events decide: a hidden one waits despawned with no
/// respawn time, and shows again in the state it had, a chest or node unused. A summoned spawn
/// waits for its summon. Returns whether it changed.
pub(crate) fn show_for_events(ctx: &ReducerContext, guid: u64, shows: bool) -> bool {
    if let Some(point_id) = pool_point_id_of(guid) {
        return show_pool_point_for_events(ctx, point_id, shows);
    }
    let Some(object) = ctx.db.game_gameobject().guid().find(guid) else {
        return false;
    };
    let hidden = object.despawned && object.respawn_at_micros == 0;
    match (shows, hidden) {
        (true, true) if starts_hidden(ctx, spawn_guid_of(ctx, &object)) => {
            // Negative spawn times are resident but invisible. Disabled
            // placements still wait for an explicit load.
            if summoned_only(ctx, &object) && !script::unloaded(ctx, guid) {
                environment::placement_loaded(ctx, &object);
            }
            return false;
        }
        (true, true) => return reload_placement(ctx, object),
        (false, false) => unload(ctx, object),
        (false, true) => {
            // Event removal also unloads a temporarily hidden placement.
            forget_loaded_state(ctx, &object);
            if disabled_spawn(&object) {
                script::mark_unloaded(ctx, guid);
            }
            return false;
        }
        (true, false) => return false,
    }
    true
}

/// A pool point linked to an event's absence: a hidden one that is up leaves and its pool rolls
/// again, and a returned one can win an empty place (vmangos `PoolManager::UpdatePool`).
fn show_pool_point_for_events(ctx: &ReducerContext, point_id: u64, shows: bool) -> bool {
    let Some(member) = ctx
        .db
        .game_gameobject_pool_member()
        .point_id()
        .find(point_id)
    else {
        return false;
    };
    let mut changed = false;
    for scope in event_scopes(ctx, Some(member.map_id)) {
        if spent_point(ctx, scope, &member) {
            if !shows && scope.active_guid(ctx, point_id).is_some() {
                despawn_point(ctx, scope, point_id);
                changed = true;
            }
            continue;
        }
        if !shows {
            if let Some(guid) = scope.active_guid(ctx, point_id) {
                changed |= pool_member_used_up(ctx, guid);
            }
            continue;
        }
        let fence = (scope == PoolScope::World).then(|| MapFence::instanceable(ctx));
        if pool_is_active(ctx, scope, member.pool_id, 0) {
            changed |= update_pool(ctx, scope, member.pool_id, fence.as_ref());
        } else {
            let top = top_pool(ctx, member.pool_id);
            changed |= crate::game_events::pool_shows(ctx, top)
                && spawn_pool(
                    ctx,
                    scope,
                    top,
                    PoolTiming::AfterRespawnDelay,
                    fence.as_ref(),
                    0,
                );
        }
    }
    changed
}

fn reload_placement(ctx: &ReducerContext, mut object: GameObject) -> bool {
    if chest::depleted(ctx, &object) {
        return false;
    }
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    else {
        spacetimedb::log::warn!(
            "Skipping unloaded gameobject {} with missing template {}",
            object.guid,
            object.template_entry
        );
        return false;
    };
    // LoadFromDB(force) bypasses the disabled flag, not a negative
    // spawn time. A removed summon stays hidden until command 9.
    if summoned_only(ctx, &object) {
        script::clear_pending(ctx, object.guid);
        environment::loaded(ctx, &object, template.type_id);
        return true;
    }
    load_delay(ctx, &object, &template);
    environment::loaded(ctx, &object, template.type_id);
    if matches!(template.type_id, go_type::CHEST | go_type::GATHER) {
        respawn(ctx, object);
    } else {
        object.despawned = false;
        object.update(ctx);
    }
    true
}

// Event removal and script deletion take the placement out of the map.
// Unlike temporary deactivation, reloading starts with its original flags.
fn forget_loaded_state(ctx: &ReducerContext, object: &GameObject) {
    forget_delay(ctx, object.guid);
    ctx.db.game_gameobject_uses().guid().delete(object.guid);
    clear_lock(ctx, object.guid);
    environment::forget_trap(ctx, object);
    script::clear_flags(ctx, object.guid);
}

fn disabled_spawn(object: &GameObject) -> bool {
    object.spawn_flags & lyracore_shared::constants::creature_spawn_flags::DISABLED != 0
}

fn unload(ctx: &ReducerContext, object: GameObject) {
    let disabled = disabled_spawn(&object);
    let guid = object.guid;
    forget_loaded_state(ctx, &object);
    hide(ctx, object);
    // A full unload ends the explicit load. Ordinary timed hiding does not.
    if disabled {
        script::mark_unloaded(ctx, guid);
    }
}

/// Hides the object with no respawn time: until its Game Events show it or a script summons it.
fn hide(ctx: &ReducerContext, mut object: GameObject) {
    if script::is_summon(object.guid) {
        let _ = despawn_from_relay(ctx, object.guid);
        return;
    }
    discard_loot(ctx, object.guid);
    // A later event or summon must not reveal a permanently active object.
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .filter(|t| t.type_id != go_type::GOOBER || object.respawn_at_micros != 0)
    {
        clear_activation(ctx, &mut object, template.type_id);
    }
    object.despawned = true;
    object.respawn_at_micros = 0;
    object.update(ctx);
}

/// Shows the object again, preserving the resting pose of doors and buttons.
pub(crate) fn respawn(ctx: &ReducerContext, mut object: GameObject) {
    if chest::depleted(ctx, &object) {
        return;
    }
    chest::clear(ctx, object.guid);
    ctx.db.game_gameobject_uses().guid().delete(object.guid);
    cancel_depletion(object.guid);
    discard_loot(ctx, object.guid);
    clear_lock(ctx, object.guid);
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry);
    if let Some(kind @ (go_type::DOOR | go_type::BUTTON)) = template.as_ref().map(|t| t.type_id) {
        clear_activation(ctx, &mut object, kind);
    } else {
        object.state = 0;
    }
    object.despawned = false;
    object.respawn_at_micros = 0;
    let object = object.update(ctx);
    // vmangos Update adds a PvP banner with a Slow Open lock back with a reset packet to everyone.
    if template.is_some_and(|t| has_slow_open_lock(ctx, t.lock_id)) {
        crate::native::object::reset_state(ctx, object.guid);
    }
}

/// vmangos tests `lock->Index[1] == LOCKTYPE_SLOW_OPEN`.
pub(crate) fn has_slow_open_lock(ctx: &ReducerContext, lock_id: u32) -> bool {
    lock_id != 0
        && ctx
            .db
            .game_lock()
            .by_lock()
            .filter(&lock_id)
            .any(|row| is_slow_open_slot(&row))
}

fn is_slow_open_slot(row: &GameLock) -> bool {
    const LOCKTYPE_SLOW_OPEN: u32 = 17;
    row.index == 1 && row.kind == LOCK_KIND_LOCKTYPE && row.property == LOCKTYPE_SLOW_OPEN
}

/// The world spawn `object` stands for: itself, or the spawn an Instance copied it from.
pub(crate) fn spawn_guid_of(ctx: &ReducerContext, object: &GameObject) -> u64 {
    source_guid(ctx, object.guid, object.instance_id)
}

fn source_guid(ctx: &ReducerContext, guid: u64, instance_id: u64) -> u64 {
    if instance_id == 0 {
        return guid;
    }
    ctx.db
        .game_gameobject_copy()
        .guid()
        .find(guid)
        .map_or(guid, |copy| copy.source_guid)
}

/// The object that stands for world spawn `spawn_guid` in `instance_id`: its copy, or itself.
pub(crate) fn spawn_in(ctx: &ReducerContext, spawn_guid: u64, instance_id: u64) -> u64 {
    if instance_id == 0 {
        return spawn_guid;
    }
    ctx.db
        .game_gameobject_copy()
        .by_source()
        .filter((spawn_guid, instance_id))
        .next()
        .map_or(spawn_guid, |copy| copy.guid)
}

pub(crate) fn starts_hidden(ctx: &ReducerContext, spawn_guid: u64) -> bool {
    ctx.db
        .game_gameobject_summoned_spawn()
        .guid()
        .find(spawn_guid)
        .is_some()
}

fn summoned_only_spawn(ctx: &ReducerContext, spawn_guid: u64) -> bool {
    ctx.db
        .game_gameobject_summoned_spawn()
        .guid()
        .find(spawn_guid)
        .is_some_and(|spawn| !spawn.load_only)
}

fn summoned_only(ctx: &ReducerContext, object: &GameObject) -> bool {
    script::is_summon(object.guid) || summoned_only_spawn(ctx, spawn_guid_of(ctx, object))
}

/// Game Events and scripts can both keep a placement hidden at import.
pub(crate) fn rests_hidden(ctx: &ReducerContext, guid: u64) -> bool {
    !crate::game_events::spawn_shows(ctx, guid) || starts_hidden(ctx, guid)
}

pub(crate) fn link_copy(ctx: &ReducerContext, copy: &GameObject, source_guid: u64) {
    ctx.db.game_gameobject_copy().insert(GameObjectCopy {
        guid: copy.guid,
        source_guid,
        instance_id: copy.instance_id,
    });
    // A negative spawn time means resident but invisible. For instance copies
    // the source (and therefore that distinction) only becomes known here.
    if copy.despawned
        && copy.respawn_at_micros == 0
        && summoned_only_spawn(ctx, source_guid)
        && !script::unloaded(ctx, copy.guid)
        && crate::game_events::spawn_shows(ctx, source_guid)
    {
        environment::placement_loaded(ctx, copy);
    }
    if sight(ctx, copy).is_some() {
        crate::aoi::gameobject_changed(ctx, copy, false);
    }
}

pub(crate) fn unlink_copy(ctx: &ReducerContext, copy_guid: u64) {
    ctx.db.game_gameobject_copy().guid().delete(copy_guid);
}

/// Imported placements stay resident. Loading an existing object preserves its state
/// and any pending respawn. A disabled placement waits hidden for this command.
pub(crate) fn load_from_script(ctx: &ReducerContext, spawn_guid: u64, object: GameObject) {
    if object.despawned
        && object.respawn_at_micros == 0
        && ctx
            .db
            .game_gameobject_summoned_spawn()
            .guid()
            .find(spawn_guid)
            .is_some_and(|spawn| spawn.load_only)
        && crate::game_events::spawn_shows(ctx, spawn_guid)
    {
        reload_placement(ctx, object);
    }
}

fn needs_load(hidden: bool, deadline: u64, unloaded: bool, disabled: bool) -> bool {
    hidden && deadline == 0 && (unloaded || disabled)
}

pub(crate) fn load_placement(
    ctx: &ReducerContext,
    scope: (u32, u64),
    spawn: u64,
) -> Result<(), String> {
    let objects = ctx.db.game_gameobject();
    let local = spawn_in(ctx, spawn, scope.1);
    let resident = objects
        .guid()
        .find(local)
        .filter(|go| (go.map_id, go.instance_id) == scope);
    if let Some(object) = resident {
        if chest::depleted(ctx, &object) {
            return Ok(());
        }
        if needs_load(
            object.despawned,
            object.respawn_at_micros,
            script::unloaded(ctx, local),
            ctx.db
                .game_gameobject_summoned_spawn()
                .guid()
                .find(spawn)
                .is_some_and(|spawn| spawn.load_only),
        ) {
            if !crate::combat::grid_active_at(ctx, scope.0, scope.1, object.x, object.y) {
                return Err("cannot load a gameobject outside an active grid".into());
            }
            if crate::game_events::spawn_shows(ctx, spawn) && !reload_placement(ctx, object) {
                return Err("cannot load a gameobject without its template".into());
            }
        }
        return Ok(());
    }

    // An instance may not have copied this type at creation. Load the original
    // placement into this run, reusing a surviving copy link if one exists.
    let mut copy = objects
        .guid()
        .find(spawn)
        .filter(|go| scope.1 != 0 && go.instance_id == 0 && go.map_id == scope.0)
        .ok_or("missing gameobject placement on this map")?;
    if raid_chest_depleted(ctx, scope.1, spawn, copy.template_entry) {
        return Ok(());
    }
    if !crate::combat::grid_active_at(ctx, scope.0, scope.1, copy.x, copy.y) {
        return Err("cannot load a gameobject outside an active grid".into());
    }
    copy.guid = if local != spawn {
        local
    } else {
        let links = ctx.db.game_gameobject_copy();
        (1..GO_COPY_BAND)
            .map(|id| gameobject_guid(GO_COPY_BAND | id))
            .find(|guid| objects.guid().find(*guid).is_none() && links.guid().find(*guid).is_none())
            .ok_or("instance gameobject range exhausted")?
    };
    copy.instance_id = scope.1;
    copy.created_at = crate::time::now(ctx);
    copy.respawn_at_micros = 0;
    let summoned = summoned_only_spawn(ctx, spawn);
    let allowed = crate::game_events::spawn_shows(ctx, spawn);
    copy.despawned = summoned || !allowed;
    let copy = copy.try_insert(ctx)?;
    if summoned && allowed {
        // This copy is being created by the load command itself.
        script::clear_pending(ctx, copy.guid);
    }
    if local == spawn {
        link_copy(ctx, &copy, spawn);
    } else if summoned && allowed {
        environment::placement_loaded(ctx, &copy);
    }
    Ok(())
}

/// Command 81 deactivates a live placement. A nonzero delay overrides the spawn
/// range in seconds. A summoned object goes back to waiting for its next summon.
pub(crate) fn deactivate_from_script(ctx: &ReducerContext, mut object: GameObject, seconds: u32) {
    if seconds != 0 {
        set_delay(ctx, object.guid, seconds);
    }
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry);
    let previous_state = object.state;
    if let Some(template) = &template {
        if template.type_id == go_type::CHEST {
            let restock = chest::restock_delay(ctx, template.entry);
            if restock != 0 {
                ctx.db.game_gameobject_uses().guid().delete(object.guid);
                discard_loot(ctx, object.guid);
                chest::close(ctx, object, restock);
                return;
            }
        }
        clear_activation(ctx, &mut object, template.type_id);
    }
    if script::is_summon(object.guid) {
        let _ = remove_from_script(ctx, &object);
        return;
    }
    let flags_changed = if let Some(template) = &template {
        if object.instance_id == 0
            && matches!(template.type_id, go_type::DOOR | go_type::BUTTON)
            && !summoned_only(ctx, &object)
        {
            clear_lock(ctx, object.guid);
        }
        deactivation_visuals(ctx, &object, template)
    } else {
        if object.animation_progress != 0 {
            crate::native::object::despawn_anim(ctx, object.guid);
        }
        false
    };
    let flags_only = flags_changed && previous_state == object.state;
    finish_despawn(
        ctx,
        object,
        template,
        DespawnReason::Deactivate { flags_only },
    );
}

/// GameObject::Despawn sends the animation even at zero animation progress.
pub(crate) fn despawn_placement(ctx: &ReducerContext, object: GameObject) {
    crate::native::object::despawn_anim(ctx, object.guid);
    if script::is_summon(object.guid) {
        let _ = despawn_from_relay(ctx, object.guid);
        return;
    }
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry);
    let guid = object.guid;
    finish_despawn(ctx, object, template, DespawnReason::Direct);
    // DestroyForNearbyPlayers is explicit even when a zero delay leaves
    // the original spawn eligible to appear on the next visibility pass.
    crate::aoi::remove_subject(ctx, crate::aoi::GAME_OBJECT, guid);
}

enum DespawnReason {
    Deactivate { flags_only: bool },
    Direct,
    Firecracker,
}

fn finish_despawn(
    ctx: &ReducerContext,
    mut object: GameObject,
    template: Option<GameObjectTemplate>,
    reason: DespawnReason,
) {
    if summoned_only(ctx, &object) || chest::depleted(ctx, &object) {
        hide(ctx, object);
        return;
    }
    let base = base_delay(ctx, &object, template.as_ref());
    let delay = match reason {
        DespawnReason::Deactivate { .. } => compute_respawn_delay(ctx, object.spawn_flags, base),
        // Despawn falls back to the authored range even for a persistent
        // door. SetRespawnTime makes this fallback the new base delay.
        DespawnReason::Direct | DespawnReason::Firecracker if base == 0 => {
            let seconds = configured_delay(
                ctx,
                &object,
                template.as_ref().map_or(0, |t| t.respawn_secs),
            );
            if seconds != 0 {
                set_delay(ctx, object.guid, seconds);
            }
            seconds
        }
        DespawnReason::Direct | DespawnReason::Firecracker => base,
    };
    discard_loot(ctx, object.guid);
    if delay != 0 && pool_member_used_up(ctx, object.guid) {
        return;
    }
    // The firecracker switches pose for its respawn delay. respawn clears the activation.
    if matches!(reason, DespawnReason::Firecracker)
        && delay != 0
        && template.is_some_and(|t| matches!(t.type_id, go_type::BUTTON | go_type::DOOR))
    {
        activate_door_or_button(ctx, &mut object);
    }
    object.despawned = delay != 0;
    object.respawn_at_micros = respawn_deadline(ctx, delay);
    let object = object.update(ctx);
    // Flags live outside the placement row. A zero-delay reset with
    // unchanged pose produces no native object delta of its own.
    if delay == 0 && matches!(reason, DespawnReason::Deactivate { flags_only: true }) {
        crate::native::object::flags_changed(ctx, &object);
    }
}

/// vmangos `Map::ScriptCommand_RespawnGameObject`: shows summoned spawn `spawn_guid` for `secs`.
pub(crate) fn summon_from_relay(
    ctx: &ReducerContext,
    (map_id, instance_id): (u32, u64),
    spawn_guid: u64,
    secs: u32,
) -> Result<(), String> {
    let guid = spawn_in(ctx, spawn_guid, instance_id);
    let mut object = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|object| object.map_id == map_id && object.instance_id == instance_id)
        .ok_or_else(|| format!("relay summoned gameobject {spawn_guid} is not on this map"))?;
    if !summoned_only_spawn(ctx, spawn_guid) {
        return Err(format!(
            "relay gameobject {spawn_guid} is not a summoned spawn"
        ));
    }
    // RespawnGameObject resolves a resident object, not a DB placement
    // removed by command 41. Only a load can bring that placement back.
    if script::unloaded(ctx, guid) {
        return Err(format!("relay gameobject {spawn_guid} is unloaded"));
    }
    if !object.despawned {
        return Err(format!("relay gameobject {spawn_guid} is already shown"));
    }
    if !crate::game_events::spawn_shows(ctx, spawn_guid) {
        return Err(format!(
            "relay gameobject {spawn_guid} is hidden by its Game Events"
        ));
    }
    let type_id = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .ok_or_else(|| {
            format!(
                "relay gameobject {spawn_guid} has no template for entry {}",
                object.template_entry
            )
        })?
        .type_id;
    if matches!(type_id, go_type::DOOR | go_type::FISHING_NODE) {
        return Err(format!(
            "relay gameobject {spawn_guid} cannot be respawned by script"
        ));
    }
    cancel_depletion(guid);
    discard_loot(ctx, guid);
    clear_lock(ctx, guid);
    if matches!(type_id, go_type::CHEST | go_type::GATHER) {
        ctx.db.game_gameobject_uses().guid().delete(guid);
        object.state = 0;
    }
    object.despawned = false;
    // ScriptCommand_RespawnGameObject sets a minimum five-second lifetime.
    // SetRespawnTime uses whole seconds and Update expires at equality.
    object.respawn_at_micros = (crate::time::now_secs(ctx) + u64::from(secs.max(5))) * 1_000_000;
    // Command 9 sets GO_READY. Skip a pending first update without
    // clearing a cooldown that has already started.
    environment::cancel_arming(ctx, guid);
    object.update(ctx);
    Ok(())
}

fn relay_object(
    ctx: &ReducerContext,
    scope: (u32, u64),
    guid: u64,
) -> Result<(GameObject, GameObjectTemplate), String> {
    let object = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|object| !object.despawned && (object.map_id, object.instance_id) == scope)
        .ok_or_else(|| format!("relay gameobject {guid} is not on this map"))?;
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .ok_or_else(|| format!("relay gameobject {guid} has no template"))?;
    Ok((object, template))
}

fn scripted_reset_deadline(now: u64, auto_close: u32, seconds: u32, lifetime: u64) -> u64 {
    // Update only checks the use timer if the template enables automatic reset.
    if auto_close >> 16 == 0 {
        lifetime
    } else {
        activation_deadline(now, seconds.max(3), lifetime)
    }
}

/// OpenDoor and CloseDoor use the same delay for the door and optional target button.
pub(crate) fn switch_door_from_relay(
    ctx: &ReducerContext,
    scope: (u32, u64),
    spawn_guid: u64,
    secs: u32,
    target: u64,
    open: bool,
) -> Result<(), String> {
    let (door, template) = relay_object(ctx, scope, spawn_in(ctx, spawn_guid, scope.1))?;
    if template.type_id != go_type::DOOR || (door.state != 0) == open {
        return Err(format!(
            "relay gameobject {spawn_guid} is not a door in the required state"
        ));
    }
    let use_object = |mut object: GameObject, template: GameObjectTemplate| {
        if activate_door_or_button(ctx, &mut object) {
            object.respawn_at_micros = scripted_reset_deadline(
                now_micros(ctx),
                template.data0,
                secs,
                object.respawn_at_micros,
            );
            object.update(ctx);
        }
    };
    use_object(door, template);
    if is_gameobject_guid(target) {
        if let Ok((button, template)) = relay_object(ctx, scope, target) {
            if template.type_id == go_type::BUTTON {
                use_object(button, template);
            }
        }
    }
    Ok(())
}

pub(crate) fn reset_from_relay_in(
    ctx: &ReducerContext,
    scope: (u32, u64),
    guid: u64,
) -> Result<(), String> {
    let (object, template) = relay_object(ctx, scope, guid)?;
    if !matches!(template.type_id, go_type::DOOR | go_type::BUTTON) {
        return Err(format!("relay gameobject {guid} is not a door or button"));
    }
    if door_or_button_active(ctx, object.guid) {
        reset_activation(ctx, object, &template);
    }
    Ok(())
}

/// Links each Instance copy made before `game_gameobject_copy` existed to the summoned world spawn
/// at its place, and hides it until a script shows it. Returns the number linked. Idempotent.
pub(crate) fn link_summoned_copies(ctx: &ReducerContext) -> u64 {
    let mut linked = 0;
    let summoned: Vec<u64> = ctx
        .db
        .game_gameobject_summoned_spawn()
        .iter()
        .filter(|row| !row.load_only)
        .map(|row| row.guid)
        .collect();
    for spawn_guid in summoned {
        let Some(spawn) = ctx.db.game_gameobject().guid().find(spawn_guid) else {
            continue;
        };
        let copies: Vec<GameObject> = ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter(spawn.template_entry)
            .filter(|copy| {
                copy.map_id == spawn.map_id
                    && copy.instance_id != 0
                    && (copy.x, copy.y, copy.z) == (spawn.x, spawn.y, spawn.z)
                    && ctx
                        .db
                        .game_gameobject_copy()
                        .guid()
                        .find(copy.guid)
                        .is_none()
            })
            .collect();
        for copy in copies {
            link_copy(ctx, &copy, spawn_guid);
            if disabled_spawn(&copy) {
                unload(ctx, copy);
            } else {
                hide(ctx, copy);
            }
            linked += 1;
        }
    }
    linked
}

/// Recover legacy opened or depleted chests missing a timer in any map copy.
/// A placement can override its template delay in either direction.
pub(crate) fn stamp_opened_chests(ctx: &ReducerContext) -> u64 {
    let templates: Vec<_> = ctx
        .db
        .game_gameobject_template()
        .iter()
        .filter(|template| template.type_id == go_type::CHEST)
        .collect();
    let now = now_micros(ctx);
    let mut stamped = 0;
    for template in templates {
        let opened: Vec<GameObject> = ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter(template.entry)
            .filter(|chest| {
                chest.respawn_at_micros == 0
                    && chest_phase(chest.state, chest.respawn_at_micros, chest.despawned)
                        != ChestPhase::Ready
                    && !loot_window_open(ctx, chest.guid)
                    && !script::is_summon(chest.guid)
                    && !script::unloaded(ctx, chest.guid)
                    && !crate::areatrigger::darkmoon_chest(chest.map_id, chest.template_entry)
                    && placement_guid(ctx, chest).is_some_and(|source| !rests_hidden(ctx, source))
            })
            .collect();
        for mut chest in opened {
            let base = base_delay(ctx, &chest, Some(&template));
            if base == 0 {
                continue;
            }
            // Old instance depletions have no timestamp. Start a fresh wait
            // rather than giving a free refill on publish. Open rolls and
            // legacy world chests still enter the next maintenance pass.
            chest.respawn_at_micros = if chest.despawned && chest.instance_id != 0 {
                let scaled = compute_respawn_delay(ctx, chest.spawn_flags, base);
                respawn_deadline(
                    ctx,
                    depletion_delay(template.type_id, chest.instance_id, base, scaled),
                )
            } else {
                now
            };
            chest.update(ctx);
            stamped += 1;
        }
    }
    stamped
}

fn lock_requires_opening(ctx: &ReducerContext, lock_id: u32) -> bool {
    ctx.db
        .game_lock()
        .by_lock()
        .filter(&lock_id)
        .any(|r| is_real_lock_opener(r.kind, r.property))
}

fn locked_shut(ctx: &ReducerContext, go_guid: u64, lock_id: u32) -> bool {
    lock_id != 0
        && lock_requires_opening(ctx, lock_id)
        && ctx
            .db
            .game_gameobject_unlocked()
            .go_guid()
            .find(go_guid)
            .is_none()
}

// GameObject::PlayerCanUse checks every nonzero door key without consuming it.
// A skill-only lock still needs the separate unlock path.
fn has_door_keys(locks: impl Iterator<Item = GameLock>, has_key: impl Fn(u32) -> bool) -> bool {
    let mut found_key = false;
    for lock in locks {
        if lock.kind == LOCK_KIND_ITEM && lock.property != 0 {
            if !has_key(lock.property) {
                return false;
            }
            found_key = true;
        }
    }
    found_key
}

fn door_refuses_user(ctx: &ReducerContext, guid: u64, lock: u32, user: u64) -> bool {
    locked_shut(ctx, guid, lock) && !carries_door_keys(ctx, user, lock)
}

fn carries_door_keys(ctx: &ReducerContext, user: u64, lock_id: u32) -> bool {
    has_door_keys(ctx.db.game_lock().by_lock().filter(&lock_id), |key| {
        ctx.db
            .game_item_instance()
            .by_owner_guid()
            .filter(&user)
            .any(|item| {
                item.entry == key
                    && item.stack_count > 0
                    && crate::items::is_carried_slot(item.slot)
                    && !crate::trade::item_is_offered(ctx, user, item.guid)
            })
    })
}

pub(crate) fn usable_go(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(GameObject, GameObjectTemplate), crate::actor::ActionRefusal> {
    reachable_go(ctx, caster_guid, go_guid).map_err(Into::into)
}

pub(crate) fn auction_house_id(ctx: &ReducerContext, guid: u64, client_id: u64) -> Option<u32> {
    let target = script::server_id(ctx, client_id);
    if script::removing(ctx, target)
        || !crate::helpers::acting_entity_by_guid(ctx, guid)
            .is_some_and(|user| user.is_player() && !user.dead)
    {
        return None;
    }
    let (go, template) = reachable_go(ctx, guid, target).ok()?;
    (template.type_id == go_type::AUCTION_HOUSE
        && (1..=7).contains(&template.data0)
        && script::client_id(ctx, &go) == client_id
        && runtime_flags(ctx, &go, &template) & GO_FLAG_NO_INTERACT == 0)
        .then_some(template.data0)
}

enum ReachRefusal {
    OtherMap,
    OtherInstance,
    OutOfRange,
    Refused(crate::actor::ActionRefusal),
}

impl From<ReachRefusal> for crate::actor::ActionRefusal {
    fn from(refusal: ReachRefusal) -> Self {
        use crate::actor::{ActionRefusal, ActionRefusalKind};
        match refusal {
            ReachRefusal::OtherMap => ActionRefusal::new(
                ActionRefusalKind::OtherPartition,
                "gameobject on another map",
            ),
            ReachRefusal::OtherInstance => ActionRefusal::new(
                ActionRefusalKind::OtherPartition,
                "gameobject in another instance",
            ),
            ReachRefusal::OutOfRange => {
                ActionRefusal::new(ActionRefusalKind::OutOfRange, "gameobject out of range")
            }
            ReachRefusal::Refused(refusal) => refusal,
        }
    }
}

// GameObjectInfo::GetInteractionDistance, build 5875.
fn interaction_radius(kind: u8) -> f32 {
    match kind {
        go_type::QUESTGIVER | go_type::TEXT | go_type::FLAG_STAND | go_type::FLAG_DROP | 27 => {
            5.55556
        }
        4 => 10.0,                                       // binder
        go_type::CHAIR | go_type::FISHING_NODE => 100.0, // chair and fishing node
        12 => 0.0,                                       // area damage
        _ => 5.0,
    }
}

pub(crate) const SPELL_FOCUS: u8 = 8;

// GetSpellForLock stops at the first non-skill alternative. Its inner
// effect loop indexes the lock's Index and Skill arrays by effect slot.
fn lock_slot(locks: &[GameLock], slot: u8, lock_type: i32) -> Option<u32> {
    use crate::skill::skill_line::{HERBALISM, LOCKPICKING, MINING};
    let line = match lock_type {
        1 => Some(LOCKPICKING),
        2 => Some(HERBALISM),
        3 => Some(MINING),
        _ => None,
    };
    locks
        .iter()
        .find(|row| {
            row.index == slot
                && match row.kind {
                    LOCK_KIND_SKILL => line == Some(row.property),
                    LOCK_KIND_LOCKTYPE => i64::from(row.property) == i64::from(lock_type),
                    _ => false,
                }
        })
        .map(|row| row.required_skill)
}

fn lock_spell_range(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    template: &GameObjectTemplate,
) -> Option<f32> {
    use crate::game_spell_effect;
    use lyracore_shared::spell::taxonomy::E_OPEN_LOCK;
    if template.lock_id == 0
        || !player.is_player()
        || (template.type_id != SPELL_FOCUS && template.display_id == 0)
    {
        return None;
    }
    let locks: Vec<_> = ctx
        .db
        .game_lock()
        .by_lock()
        .filter(template.lock_id)
        .collect();
    if locks
        .iter()
        .min_by_key(|row| row.index)
        .is_none_or(|row| !matches!(row.kind, LOCK_KIND_SKILL | LOCK_KIND_LOCKTYPE))
    {
        return None;
    }
    ctx.db
        .game_spell_effect()
        .by_kind()
        .filter(E_OPEN_LOCK)
        .find_map(|effect| {
            let required = lock_slot(&locks, effect.effect_index, effect.p0)?;
            if !crate::spell::knows_spell(ctx, player.guid, effect.spell_id) {
                return None;
            }
            let spell = ctx.db.game_spell().spell_id().find(effect.spell_id)?;
            let amount = crate::spell::effect_amount(
                effect.base_points,
                effect.die_sides,
                effect.per_level,
                spell.effect_level_delta(player.level),
                if effect.die_sides > 1 {
                    ctx.random()
                } else {
                    0
                },
            );
            (i64::from(amount) >= i64::from(required)).then_some(spell.range_yd as f32)
        })
}

struct InteractionBounds {
    min: [f32; 3],
    max: [f32; 3],
    rotation: [f32; 4],
    yaw: f32,
}

impl InteractionBounds {
    fn new(go: &GameObject, tmpl: &GameObjectTemplate) -> Self {
        let size = if tmpl.size > 0.0 { tmpl.size } else { 1.0 };
        Self {
            min: [tmpl.bound_min_x, tmpl.bound_min_y, tmpl.bound_min_z].map(|v| v * size),
            max: [tmpl.bound_max_x, tmpl.bound_max_y, tmpl.bound_max_z].map(|v| v * size),
            rotation: [go.rotation_0, go.rotation_1, go.rotation_2, go.rotation_3],
            yaw: go.orientation,
        }
    }

    fn contains(&self, delta: [f32; 3], radius: f32) -> bool {
        if self.min == [0.0; 3] && self.max == [0.0; 3] {
            return delta.iter().map(|v| v * v).sum::<f32>() <= radius * radius;
        }
        // The model scales, but interaction padding is always in world yards.
        crate::go_collider::local_point(delta, [0.0; 3], self.rotation, self.yaw, 1.0).is_some_and(
            |p| (0..3).all(|i| p[i] >= self.min[i] - radius && p[i] <= self.max[i] + radius),
        )
    }

    fn use_model(&mut self, vertices: impl IntoIterator<Item = [f32; 3]>, scale: f32) {
        let mut vertices = vertices.into_iter();
        let Some(first) = vertices.next() else { return };
        self.min = first.map(|v| v * scale);
        self.max = self.min;
        for point in vertices {
            for (i, v) in point.into_iter().enumerate() {
                self.min[i] = self.min[i].min(v * scale);
                self.max[i] = self.max[i].max(v * scale);
            }
        }
    }

    fn sight_target(&self, origin: [f32; 3]) -> [f32; 3] {
        if self.min == [0.0; 3] && self.max == [0.0; 3] {
            return [origin[0], origin[1], origin[2] + 1.0];
        }
        let [x, y, z, w] = self.rotation;
        let center = std::array::from_fn(|i| (self.min[i] + self.max[i]) * 0.5);
        // Applying the inverse transform with a conjugate rotates the center into world space.
        let offset =
            crate::go_collider::local_point(center, [0.0; 3], [-x, -y, -z, w], -self.yaw, 1.0)
                .unwrap_or_default();
        std::array::from_fn(|i| origin[i] + offset[i])
    }
}

/// GameObject::GetLosCheckPosition prefers display bounds, then collision geometry.
pub(crate) fn sight_target(ctx: &ReducerContext, go: &GameObject) -> Option<[f32; 3]> {
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(go.template_entry)?;
    Some(object_sight_target(
        ctx,
        go,
        InteractionBounds::new(go, &template),
    ))
}

fn object_sight_target(
    ctx: &ReducerContext,
    go: &GameObject,
    mut bounds: InteractionBounds,
) -> [f32; 3] {
    use crate::go_model::game_go_model;
    if bounds.min == [0.0; 3] && bounds.max == [0.0; 3] {
        if let Some(model) = ctx.db.game_go_model().entry().find(go.template_entry) {
            if let Ok(triangles) = lyracore_shared::vmap::decode(&model.blob) {
                bounds.use_model(triangles.iter().flat_map(|t| t.verts), model.scale);
            }
        }
    }
    bounds.sight_target([go.x, go.y, go.z])
}

#[test]
fn sight_uses_the_scaled_collision_center_when_display_bounds_are_missing() {
    let mut bounds = InteractionBounds {
        min: [0.0; 3],
        max: [0.0; 3],
        rotation: [0.0; 4],
        yaw: 0.0,
    };
    assert_eq!(bounds.sight_target([5.0; 3]), [5.0, 5.0, 6.0]);
    bounds.use_model([[1.0, -1.0, 2.0], [3.0, 1.0, 4.0]], 2.0);
    assert_eq!(bounds.sight_target([5.0; 3]), [9.0, 5.0, 11.0]);
}

// Object.cpp, IsWithinLOSInMap. Overlapping objects already have sight.
fn interaction_sight_origin(
    [x, y, z]: [f32; 3],
    delta: [f32; 3],
    radius: f32,
    height: impl FnOnce() -> f32,
) -> Option<[f32; 3]> {
    let overlap = radius + 0.389;
    (delta.iter().map(|d| d * d).sum::<f32>() >= overlap * overlap).then(|| [x, y, z + height()])
}

// GameObject::Use checks static LOS for chairs and lever buttons even
// when a script activates them outside the normal interaction range.
fn requires_static_sight(template: &GameObjectTemplate) -> bool {
    template.type_id == go_type::CHAIR
        || (template.type_id == go_type::BUTTON && template.display_id == 295)
}

fn interaction_sight_clear(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    at: crate::world::Position,
    go: &GameObject,
    bounds: InteractionBounds,
) -> bool {
    let eye = interaction_sight_origin(
        [at.x, at.y, at.z],
        [at.x - go.x, at.y - go.y, at.z - go.z],
        crate::combat::reach::bounding_radius(ctx, user),
        || crate::combat::reach::collision_height(ctx, user),
    );
    eye.is_none_or(|from| {
        crate::vmap::static_los_clear(ctx, go.map_id, from, object_sight_target(ctx, go, bounds))
    })
}

fn reachable_go(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(GameObject, GameObjectTemplate), ReachRefusal> {
    use crate::actor::{ActionRefusal, ActionRefusalKind};

    let go = ctx
        .db
        .game_gameobject()
        .guid()
        .find(go_guid)
        .filter(|go| !go.despawned && script::visible_in_world(ctx, caster_guid, go_guid))
        .ok_or_else(|| {
            ReachRefusal::Refused(ActionRefusal::new(
                ActionRefusalKind::MissingTarget,
                "no such gameobject",
            ))
        })?;
    let player = crate::helpers::live_entity(ctx, caster_guid).map_err(|_| {
        ReachRefusal::Refused(ActionRefusal::new(
            ActionRefusalKind::MissingActor,
            "user not in world",
        ))
    })?;
    if player.map_id != go.map_id {
        return Err(ReachRefusal::OtherMap);
    }
    if player.instance_id != go.instance_id {
        return Err(ReachRefusal::OtherInstance);
    }
    let at = crate::world::position(ctx, &player);
    let tmpl = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(go.template_entry)
        .ok_or_else(|| {
            ReachRefusal::Refused(ActionRefusal::new(
                ActionRefusalKind::MissingTarget,
                format!("no gameobject template {}", go.template_entry),
            ))
        })?;
    if tmpl.type_id == go_type::CHEST && chest::restocking(ctx, go.guid) {
        return Err(ReachRefusal::Refused(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "chest is restocking",
        )));
    }
    let bounds = InteractionBounds::new(&go, &tmpl);
    let delta = [at.x - go.x, at.y - go.y, at.z - go.z];
    let within = match lock_spell_range(ctx, &player, &tmpl) {
        Some(radius) if tmpl.type_id == SPELL_FOCUS => {
            delta.iter().map(|v| v * v).sum::<f32>() <= radius * radius
        }
        Some(radius) => bounds.contains(delta, radius),
        None => bounds.contains(delta, interaction_radius(tmpl.type_id)),
    };
    if !within
        || (requires_static_sight(&tmpl) && !interaction_sight_clear(ctx, &player, at, &go, bounds))
    {
        return Err(ReachRefusal::OutOfRange);
    }
    if !requirement_met(ctx, &go, caster_guid) {
        return Err(ReachRefusal::Refused(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "gameobject requirement not met",
        )));
    }
    Ok((go, tmpl))
}

pub(crate) fn apply_pick_lock(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(), CastGateRefusal> {
    unlock_gameobject(ctx, caster_guid, go_guid, None).map(|_| ())
}

// Spell.cpp 5657 and 6008. Immunity applies at preparation as well.
// Busy objects are checked at resolution, after competing casts may have landed.
pub(crate) fn check_opening_state(
    ctx: &ReducerContext,
    guid: u64,
    go: &GameObject,
    template: &GameObjectTemplate,
    resolving: bool,
) -> Result<(), CastGateRefusal> {
    if immune_use(ctx, guid, template) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::DamageImmune,
            "cannot open this lock while immune",
        ));
    }
    if resolving
        && opening_busy(
            template.type_id,
            || loot_window_open(ctx, go.guid),
            || crate::native::object::view(ctx, go).is_ok_and(|view| view.flags & 1 != 0),
        )
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::ChestInUse,
            "object is already in use",
        ));
    }
    Ok(())
}

fn opening_busy(kind: u8, looted: impl FnOnce() -> bool, in_use: impl FnOnce() -> bool) -> bool {
    (kind == go_type::CHEST && looted()) || in_use()
}

#[test]
fn opening_checks_looters_only_for_chests_and_in_use_for_every_object() {
    for (kind, loot, active, expected) in [
        (go_type::CHEST, true, false, true),
        (go_type::CHEST, false, false, false),
        (go_type::BUTTON, true, false, false),
        (go_type::GOOBER, false, true, true),
    ] {
        assert_eq!(opening_busy(kind, || loot, || active), expected);
    }
}

pub(crate) fn opening_target(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(GameObject, GameObjectTemplate), CastGateRefusal> {
    reachable_go(ctx, caster_guid, go_guid).map_err(|refusal| {
        let reason = match refusal {
            ReachRefusal::OtherMap | ReachRefusal::OutOfRange => CastRefusalReason::OutOfRange,
            ReachRefusal::OtherInstance | ReachRefusal::Refused(_) => CastRefusalReason::Unreported,
        };
        CastGateRefusal::other(reason, crate::actor::ActionRefusal::from(refusal).detail)
    })
}

pub(crate) fn unlock_by_spell(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
    effect: &crate::SpellEffect,
    cast_item_entry: Option<u32>,
) -> Result<GameObject, CastGateRefusal> {
    unlock_gameobject(ctx, caster_guid, go_guid, Some((effect, cast_item_entry)))
}

fn unlock_gameobject(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
    cast: Option<(&crate::SpellEffect, Option<u32>)>,
) -> Result<GameObject, CastGateRefusal> {
    let (go, tmpl) = opening_target(ctx, caster_guid, go_guid)?;
    check_opening_state(ctx, caster_guid, &go, &tmpl, true)?;
    if tmpl.lock_id == 0 {
        return Err(CastGateRefusal::other(
            CastRefusalReason::AlreadyOpen,
            "it is not locked",
        ));
    }
    let climb = if let Some((effect, item)) = cast {
        crate::items::object_opening(
            ctx,
            caster_guid,
            effect,
            tmpl.lock_id,
            item,
            // CheckCast already rolled the attempt at completion.
            false,
        )
        .map_err(|reason| CastGateRefusal::other(reason, "this spell cannot open the lock"))?
    } else {
        let mut satisfied = false;
        let mut climb: Option<(u32, u32)> = None;
        for row in ctx.db.game_lock().by_lock().filter(&tmpl.lock_id) {
            if !is_real_lock_opener(row.kind, row.property) {
                continue;
            }
            if row.kind == LOCK_KIND_SKILL {
                let current = crate::skill::skill_value(ctx, caster_guid, row.property, false);
                if current >= row.required_skill {
                    satisfied = true;
                    climb = Some((row.property, row.required_skill));
                    break;
                }
            } else if row.kind == LOCK_KIND_ITEM
                && crate::items::item_count(ctx, caster_guid, row.property) > 0
            {
                satisfied = true;
                break;
            }
        }
        if !satisfied {
            return Err("your Lockpicking is too low".to_string().into());
        }
        climb
    };
    let locks = ctx.db.game_gameobject_unlocked();
    if locks.go_guid().find(go_guid).is_none() {
        locks.insert(GameObjectUnlocked { go_guid });
    }
    // SendLoot and the open callbacks precede UpdateGatherSkill. The
    // operator's pick-lock action only unlocks, without using the object.
    if cast.is_some() {
        use_picked_chest(ctx, caster_guid, go_guid).map_err(|refusal| refusal.detail)?;
    }
    if let Some((line, required)) = climb {
        let gains = ctx.db.game_gameobject_skillups();
        let mut lock = gains
            .go_guid()
            .find(go_guid)
            .unwrap_or_else(|| GameObjectSkillups {
                go_guid,
                skilled_players: Vec::new(),
            });
        if lock.try_skill(caster_guid, || {
            crate::skill::gain_lock_skill(ctx, caster_guid, line, required)
        }) && ctx
            .db
            .game_gameobject()
            .guid()
            .find(go_guid)
            .is_some_and(|row| row.template_entry == go.template_entry)
        {
            // A script may have removed the placement while opening it.
            if lock.skilled_players.len() == 1 {
                gains.insert(lock);
            } else {
                gains.go_guid().update(lock);
            }
        }
    }
    Ok(go)
}

pub(crate) fn request_use_gameobject(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(), crate::actor::ActionRefusal> {
    // Delete queues removal until the next map update, but the client
    // may no longer use the object during that interval.
    if script::removing(ctx, go_guid) {
        return Ok(());
    }
    let (go, tmpl) = usable_go(ctx, caster_guid, go_guid)?;
    use_resolved_gameobject(ctx, caster_guid, go, tmpl, UseSource::Request)
        .map(drop)
        .map_err(Into::into)
}

pub(crate) fn apply_use_gameobject(
    ctx: &ReducerContext,
    caster_guid: u64,
    go_guid: u64,
) -> Result<(), String> {
    let (go, tmpl) = usable_go(ctx, caster_guid, go_guid).map_err(String::from)?;
    use_resolved_gameobject(ctx, caster_guid, go, tmpl, UseSource::Operator).map(drop)
}

pub(crate) fn use_picked_chest(
    ctx: &ReducerContext,
    guid: u64,
    target: u64,
) -> Result<(), crate::actor::ActionRefusal> {
    let (object, template) = reachable_go(ctx, guid, target)?;
    if object.template_entry == 179784 && object.map_id == 469 && object.instance_id != 0 {
        lifecycle::suppress(ctx, object);
        return Ok(());
    }
    if object.template_entry == crate::encounter::dungeons::maraudon::SPEWER {
        crate::encounter::dungeons::maraudon::destroy_spewer(ctx, object);
        return Ok(());
    }
    // Spell::SendLoot invokes Use before the GOOpen callback, including on
    // doors, buttons and goobers. Only a chest can request a loot window.
    if !matches!(
        template.type_id,
        go_type::QUESTGIVER
            | SPELL_FOCUS
            | go_type::CHEST
            | go_type::DOOR
            | go_type::BUTTON
            | go_type::GOOBER
    ) {
        return Ok(());
    }
    let brazier = template.type_id == go_type::BUTTON
        && ctx
            .db
            .game_gameobject_script_start()
            .entry()
            .find(template.entry)
            .is_some_and(|s| s.script_name == "go_brazier_herald");
    let entry = template.entry;
    let show = use_resolved_gameobject(ctx, guid, object, template, UseSource::Spell)?;
    crate::encounter::dungeons::stratholme::opened(ctx, guid, entry);
    if brazier {
        let user = crate::helpers::live_entity(ctx, guid)?;
        if let Some(object) = ctx.db.game_gameobject().guid().find(target) {
            named_use::brazier(ctx, &user, &object)?;
        }
    }
    if show {
        crate::native::loot::show_picked_chest(ctx, guid, target);
    }
    Ok(())
}

fn chair_slot(
    go: &GameObject,
    template: &GameObjectTemplate,
    at: crate::world::Position,
) -> crate::world::Position {
    let center = crate::world::Position {
        x: go.x,
        y: go.y,
        z: go.z,
        orientation: go.orientation,
    };
    closest_chair_slot(center, template.data0, template.size, at)
}

// Project onto the row of slots perpendicular to the chair's facing. Numbering
// from zero makes round() choose the later slot on a tie, as in GetClosestChairSlotPosition.
fn closest_chair_slot(
    mut center: crate::world::Position,
    slots: u32,
    size: f32,
    user: crate::world::Position,
) -> crate::world::Position {
    if slots <= 1 || size <= 0.0 {
        return center;
    }
    let (sin, cos) = center.orientation.sin_cos();
    let along = (user.y - center.y) * cos - (user.x - center.x) * sin;
    let last = (slots - 1) as f32;
    let slot = (along / size + last * 0.5).round().clamp(0.0, last);
    let offset = size * (slot - last * 0.5);
    center.x -= offset * sin;
    center.y += offset * cos;
    center
}

// GameObjectInfo::CannotBeUsedUnderImmunity. Gathering nodes are stored
// separately but retain the client chest type.
fn blocks_immune(kind: u8, word: impl FnOnce(usize) -> i32) -> bool {
    kind == go_type::CHEST || no_damage_immune_index(kind).is_some_and(|index| word(index) != 0)
}

fn no_damage_immune_index(kind: u8) -> Option<usize> {
    Some(match kind {
        go_type::DOOR | go_type::FLAG_DROP => 3,
        go_type::BUTTON => 4,
        go_type::QUESTGIVER | go_type::FLAG_STAND => 5,
        go_type::GOOBER => 11,
        _ => return None,
    })
}

// GameObject::LoadFromDB applies this only to default spawns. The same
// noDamageImmune word also controls GetDespawnPossibility.
pub(crate) fn spawn_flags(
    ctx: &ReducerContext,
    object: &GameObject,
    template: &GameObjectTemplate,
    query: Option<&GameObjectQuery>,
) -> u32 {
    const GO_FLAG_NO_DESPAWN: u32 = 32;
    if persistent_placement(template, query) && !summoned_only(ctx, object) {
        template.flags | GO_FLAG_NO_DESPAWN
    } else {
        template.flags
    }
}

fn loaded_flags(ctx: &ReducerContext, object: &GameObject, template: &GameObjectTemplate) -> u32 {
    let query = no_damage_immune_index(template.type_id)
        .filter(|_| {
            !matches!(
                template.type_id,
                go_type::DOOR | go_type::BUTTON | go_type::GOOBER
            )
        })
        .and_then(|_| ctx.db.game_gameobject_query().entry().find(template.entry));
    spawn_flags(ctx, object, template, query.as_ref())
}

/// ModifyFlags reads the live placement, including NO_DESPAWN added at load.
/// A previous FieldSet overrides even those load-time bits.
pub(crate) fn runtime_flags(
    ctx: &ReducerContext,
    object: &GameObject,
    template: &GameObjectTemplate,
) -> u32 {
    script::flags(ctx, object.guid, loaded_flags(ctx, object, template))
}

fn persistent_placement(template: &GameObjectTemplate, query: Option<&GameObjectQuery>) -> bool {
    // The World importer packs both noDamageImmune and consumable into
    // DESPAWN for the same three types that use reset_activation.
    match template.type_id {
        go_type::DOOR | go_type::BUTTON | go_type::GOOBER => {
            template.data1 & go_activation::DESPAWN == 0
        }
        other => no_damage_immune_index(other)
            .is_some_and(|index| query.is_some_and(|q| q.data.get(index) == Some(&0))),
    }
}

pub(crate) fn immune_use(ctx: &ReducerContext, guid: u64, template: &GameObjectTemplate) -> bool {
    use lyracore_shared::spell::taxonomy::{A_IMMUNITY, P_SCHOOL_MASK};
    // HandleAuraModSchoolImmunity sets UNIT_FLAG_IMMUNE for positive
    // school immunities that purge effects, even with partial school coverage.
    const SCHOOL_IMMUNITY: i32 = 39;
    const IMMUNITY_PURGES_EFFECT: u32 = 0x8000;
    crate::spell::auras_on(ctx, guid).any(|a| {
        a.eff_kind == A_IMMUNITY
            && a.eff_p0_kind == P_SCHOOL_MASK
            && a.eff_p1 & 0xff == SCHOOL_IMMUNITY
            && ctx
                .db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|spell| {
                    !spell.negative() && spell.attributes_ex & IMMUNITY_PURGES_EFFECT != 0
                })
    }) && blocks_immune(
        client_type(template.type_id, template.gather_skill_line),
        |index| {
            ctx.db
                .game_gameobject_query()
                .entry()
                .find(template.entry)
                .and_then(|query| query.data.get(index).copied())
                .unwrap_or_default()
        },
    )
}

fn usable_mounted(kind: u8, allow_mounted: bool) -> bool {
    match kind {
        19 => true, // mailbox
        go_type::QUESTGIVER | go_type::TEXT | go_type::GOOBER | go_type::SPELLCASTER => {
            allow_mounted
        }
        _ => false,
    }
}

enum UseSource {
    Operator,
    Request,
    Spell,
    Script,
}

const GO_FLAG_NO_INTERACT: u32 = 0x10;

/// Returns whether the client can open a chest Loot Window for this use.
#[expect(
    clippy::too_many_lines,
    reason = "Keep the object type dispatch together with shared use and script preconditions"
)]
fn use_resolved_gameobject(
    ctx: &ReducerContext,
    caster_guid: u64,
    mut go: GameObject,
    tmpl: GameObjectTemplate,
    source: UseSource,
) -> Result<bool, String> {
    let scripted = matches!(source, UseSource::Script);
    // HandleGameObjectUseOpcode checks the template flags before scripts and hooks.
    use crate::encounter::dungeons::blackfathom;
    if matches!(source, UseSource::Request | UseSource::Operator)
        && (script::flags(ctx, go.guid, tmpl.flags) & GO_FLAG_NO_INTERACT != 0
            || named_use::anub_door_used(ctx, &go)
            || blackfathom::lit(ctx, &go))
    {
        return Err("gameobject is not interactive".to_string());
    }
    if !scripted && tmpl.type_id == go_type::GENERIC && go.template_entry != urok::BANNER {
        return Err("generic gameobjects cannot be used".to_string());
    }
    // WorldSession::HandleGameObjectUseOpcode runs PlayerCanUse before
    // interrupting auras or entering GameObject::Use and its AI hooks.
    // A scripted activation calls Use directly.
    if matches!(source, UseSource::Request | UseSource::Operator) {
        if tmpl.type_id == go_type::DOOR
            && door_refuses_user(ctx, go.guid, tmpl.lock_id, caster_guid)
        {
            return Err("it is locked".into());
        }
        if tmpl.type_id == go_type::CHAIR {
            let user = crate::helpers::live_entity(ctx, caster_guid)?;
            let at = crate::world::position(ctx, &user);
            if at.dist_sq(&chair_slot(&go, &tmpl, at)) > 3.0 * 3.0 {
                return Err("chair out of range".into());
            }
        }
        crate::spell::break_auras_on_gameobject_use(ctx, caster_guid);
    }
    let settings = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(tmpl.entry);
    let user = crate::helpers::live_entity(ctx, caster_guid)?;
    let player = user.is_player();
    let name = settings.as_ref().map_or("", |s| s.script_name.as_str());
    // GameObjectAI::OnUse runs before the mounted check and the player's GOHello hook.
    if go.template_entry == urok::BANNER {
        if go.map_id == 229 && go.instance_id != 0 {
            crate::encounter::dungeons::blackrock_spire::urok::used(ctx, &go, &user);
        } else {
            urok::strike(ctx, &go, &user);
        }
        return Ok(false);
    }
    if go.template_entry == 175245 && go.map_id == 229 {
        crate::encounter::dungeons::blackrock_spire::rookery::start(ctx, go.instance_id);
        return Ok(false);
    }
    if name == "go_suppression" && go.map_id == 469 && go.instance_id != 0 {
        lifecycle::suppress(ctx, go);
        return Ok(false);
    }
    if go.template_entry == 170567 && go.map_id == 230 && go.instance_id != 0 {
        if let Some(crest) = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(9680u32)
            .filter(|u| {
                if u.instance_id != go.instance_id || u.map_id != go.map_id || u.dead {
                    return false;
                }
                let p = crate::world::position(ctx, u);
                (p.x - go.x).hypot(p.y - go.y).hypot(p.z - go.z) < 50.0
            })
            .min_by_key(|u| u.guid)
        {
            crate::encounter::dungeons::dialogue::say(ctx, crest, 5258);
        }
    }
    if go.map_id == 429 && matches!(go.template_entry, 179672..=179674) {
        crate::encounter::dungeons::dire_maul::ritual::repair(ctx, &go);
        return Ok(false);
    }
    if name == "go_fire_of_akumai" && blackfathom::enabled(ctx, &go) {
        blackfathom::light(ctx, go);
        return Ok(false);
    }
    if name == "ossirian_crystal" && ossirian::used(ctx, &go) {
        return Ok(false);
    }
    if name == "go_anub_door" {
        named_use::anub_door(ctx, &go);
    }
    if name == "go_unforged_seal" {
        remove_from_script(ctx, &go)?;
        return Ok(false);
    }
    if name == "go_lunar_festival_firecracker" {
        lifecycle::firecracker_used(ctx, go.guid);
        return Ok(false);
    }
    if name == "go_sandworm_base" {
        if spend_use(ctx, go.guid, 2) {
            remove_from_script(ctx, &go)?;
            return Ok(false);
        }
        crate::native::object::custom_anim(ctx, go.guid, 0);
    }
    if name == "go_herod_lever" {
        named_use::herod_lever(ctx, &go);
        return Ok(false);
    }
    if name == "go_warpwood_pod" {
        let trap = settings.as_ref().map_or(0, |s| s.linked_trap);
        if tmpl.type_id == go_type::CHEST && named_use::warpwood_pod(ctx, &user, trap)? {
            deactivate_from_script(ctx, go, 0);
        }
        return Ok(false);
    }
    if name == "go_supply_crate" {
        named_use::supply_crate(ctx, &user)?;
    }
    if player && immune_use(ctx, caster_guid, &tmpl) {
        return Ok(false);
    }
    // Trap AI may veto the use. Linked and scripted traps also enter
    // trigger_trap directly, so handle their mount there after the AI.
    if player
        && tmpl.type_id != go_type::TRAP
        && !usable_mounted(
            tmpl.type_id,
            settings.as_ref().is_some_and(|s| s.allow_mounted),
        )
    {
        crate::mount::dismount(ctx, caster_guid);
    }
    if player {
        match name {
            "go_orbe_domination" => {
                crate::instance::blackwing_lair::use_orb(ctx, &go, &user);
                return Ok(false);
            }
            "go_defias_cannon" => deadmines::cannon(ctx, &go)?,
            "go_defias_gunpowder" if go.instance_id != 0 => {
                deadmines::gunpowder(ctx, &go)?;
                return Ok(false);
            }
            "go_gnomeface_button" => named_use::gnomeface_button(ctx, &go),
            "go_thunderbrew_laguer_keg" => {
                crate::encounter::blackrock_depths::thunderbrew::use_keg(ctx, &user, &go)
            }
            "go_bar_ale_mug" => crate::encounter::blackrock_depths::bar::stolen(ctx, &user),
            "go_door_lever_dm" if !deadmines::lever_ready(ctx, &go) => return Ok(false),
            "go_field_repair_bot_74A" => {
                named_use::repair_bot(ctx, &user)?;
                return Ok(false);
            }
            "go_hand_of_iruxos_crystal" => {
                if tmpl.type_id == go_type::GOOBER {
                    named_use::iruxos(ctx, &user)?;
                }
                return Ok(false);
            }
            "go_book_celebras" => {
                crate::encounter::dungeons::maraudon::read(ctx, &user, &go)?;
                return Ok(false);
            }
            "go_table_theka" => {
                named_use::tablet_of_theka(ctx, caster_guid, go.guid);
                return Ok(false);
            }
            "go_silithyste" => {
                named_use::silithyst(ctx, &user, go)?;
                return Ok(false);
            }
            _ => {}
        }
    }
    // PlayerCanUse checks door keys only. Rune buttons run GOHello before normal button use.
    if crate::instance::molten_core::is_rune(go.map_id, go.template_entry) {
        crate::instance::molten_core::use_rune(ctx, caster_guid, go);
        return Ok(false);
    }
    let (used_go_guid, used_go_entry, used_go_instance) =
        (go.guid, go.template_entry, go.instance_id);
    // A consumed chest or gathering node may already be gone when its script returns.
    let linked_trap = settings.as_ref().map_or(0, |s| s.linked_trap);
    let origin = (go.map_id, go.instance_id, [go.x, go.y, go.z]);
    let mut script = use_script(ctx, &go, &tmpl);
    let mut opened_roll = None;
    let mut use_spell = 0;
    let mut spent = false;
    match tmpl.type_id {
        go_type::QUESTGIVER if player => {
            crate::native::gossip::open_object(ctx, &user, &go, tmpl.type_id)?;
        }
        go_type::TEXT if player => {
            // Older World imports preserved text.pageID only in the query data.
            if tmpl.data0 != 0
                || ctx
                    .db
                    .game_gameobject_query()
                    .entry()
                    .find(tmpl.entry)
                    .and_then(|query| query.data.first().copied())
                    .is_some_and(|page| page != 0)
            {
                crate::native::object::page_text(ctx, caster_guid, go.guid);
            }
        }
        go_type::AUCTION_HOUSE if player => {
            if let Some(session) = crate::native::world_session(ctx, caster_guid) {
                crate::native::auction::hello(
                    ctx,
                    session.connection_id,
                    caster_guid,
                    script::client_id(ctx, &go),
                )?;
            }
        }
        // ScriptCommand_ActivateGameObject invokes Use, bypassing the
        // client-only generic rejection but still running AI and GOHello.
        go_type::GENERIC if scripted => {
            script::queue_deactivation(ctx, go.guid, 0);
            return Ok(false);
        }
        go_type::CHAIR => {
            if !player {
                return Ok(false);
            }
            let at = crate::world::position(ctx, &user);
            let seat = chair_slot(&go, &tmpl, at);
            crate::world::sit_in_chair(
                ctx,
                caster_guid,
                go.map_id,
                go.instance_id,
                seat.pose(),
                tmpl.data1,
            )?;
        }
        go_type::CHEST if scripted && !player => return Ok(false),
        go_type::CHEST if name == "go_supply_crate" => {
            // The AI deactivates the crate, but GameObject::Use still starts its spawn script.
            deactivate_from_script(ctx, go, 0);
        }
        // Use starts the script and linked trap. Opening loot is a separate player request.
        go_type::CHEST if scripted || matches!(source, UseSource::Request) => {}
        go_type::TRAP => {
            let trap = ctx.db.game_gameobject_trap().entry().find(tmpl.entry);
            let spell = trap
                .as_ref()
                .and_then(|t| ctx.db.game_spell().spell_id().find(t.spell_id));
            trigger_trap(ctx, &user, go, &tmpl, trap, spell);
        }
        go_type::CHEST => {
            let opens_window = matches!(source, UseSource::Spell)
                && crate::native::world_session(ctx, caster_guid).is_some();
            opened_roll = use_chest(ctx, &user, go, &tmpl, settings.as_ref(), opens_window)?;
        }
        go_type::GOOBER => {
            // PlayerCanUse checks keys for doors only. A direct client use of a
            // goober goes straight to its quest gate. Explicit opens still check locks.
            if matches!(source, UseSource::Operator | UseSource::Spell)
                && locked_shut(ctx, go.guid, tmpl.lock_id)
            {
                return Err("it is locked".to_string());
            }
            if crate::instance::blackwing_lair::use_egg(ctx, &mut go, &user) {
                go.update(ctx);
                return Ok(false);
            }
            if player {
                match name {
                    "go_stone_of_binding" => named_use::stone_of_binding(ctx, &go),
                    "go_gong" if razorfen_downs::use_gong(ctx, &go)? => return Ok(false),
                    "go_scarlet_cannon" => named_use::scarlet_cannon(ctx, &user)?,
                    "go_gong_of_bethekk" if !named_use::begin_encounter(ctx, &go)? => {
                        return Ok(false)
                    }
                    // Both ambushes claim the object even without a quest. The
                    // Landmark consumes use. The basket still runs normal events.
                    "go_inconspicuous_landmark" => {
                        if go.state == 0 {
                            named_use::landmark(ctx, &user, &go)?;
                            go.state = 1;
                            go.respawn_at_micros = now_micros(ctx) + 600_000_000;
                            go.update(ctx);
                        }
                        return Ok(false);
                    }
                    "go_lards_picnic_basket" => {
                        if go.state != 0 {
                            return Ok(false);
                        }
                        named_use::picnic_basket(ctx, &user)?;
                        go.state = 1;
                        go.respawn_at_micros = now_micros(ctx) + 300_000_000;
                        go = go.update(ctx);
                    }
                    "go_resonite_cask" => named_use::resonite_cask(ctx, &go)?,
                    _ => {}
                }
            }
            // GameObjectInfo::GetCooldown uses goober.data6. A refused
            // quest still consumes this timer. Activation replaces it below.
            let cooldown = ctx
                .db
                .game_gameobject_query()
                .entry()
                .find(tmpl.entry)
                .and_then(|q| q.data.get(6).copied())
                .unwrap_or(0) as u32;
            if cooldown != 0 {
                if use_cooling_down(ctx, go.guid) {
                    return Ok(false);
                }
                start_use_cooldown(ctx, &go, cooldown);
            }
            if player {
                if settings.as_ref().is_some_and(|start| start.page_id != 0) {
                    crate::native::object::page_text(ctx, caster_guid, go.guid);
                } else {
                    crate::native::gossip::open_object(ctx, &user, &go, tmpl.type_id)?;
                }
                // A synchronous event can change the quest before credit.
                use crate::quest::game_quest_template;
                let quest = settings.as_ref().map(|start| start.quest_id).filter(|&id| {
                    id != 0 && ctx.db.game_quest_template().entry().find(id).is_some()
                });
                let eligible = || {
                    quest.is_none_or(|id| crate::quest::quest_is_incomplete(ctx, caster_guid, id))
                };
                if !eligible() {
                    return Ok(false);
                }
                match settings.as_ref().map_or(0, |start| start.event_id) {
                    0 => {
                        if let Some((table, id)) = script {
                            crate::creatures::start_script(ctx, table, id, caster_guid, go.guid);
                        }
                    }
                    747 => crate::creatures::regional_ai::endurance(ctx, &go, caster_guid)?,
                    event => crate::spell::send_event::dispatch(ctx, &user, event, go.guid),
                }
                if !eligible() {
                    return Ok(false);
                }
                crate::quest::on_gameobject_cast(ctx, caster_guid, &go, 0);
            }
            // Creature users skip player events and credit but still trigger the trap.
            script = None;
            if linked_trap != 0 {
                trigger_linked_trap(ctx, &user, linked_trap, origin);
            }
            // The event or trap may have replaced or removed this placement.
            let Some(current) = ctx
                .db
                .game_gameobject()
                .guid()
                .find(go.guid)
                .filter(|row| !row.despawned && row.template_entry == go.template_entry)
            else {
                return Ok(false);
            };
            go = current;
            // SetLootState(GO_ACTIVATED) supersedes an earlier command 81,
            // including one run by the use event. Delete remains final.
            script::cancel_deactivation(ctx, go.guid);
            if cooldown != 0 {
                start_use_cooldown(ctx, &go, tmpl.data0 >> 16);
            }
            use_spell = settings.as_ref().map_or(0, |s| s.goober_spell);
            if tmpl.data1 & go_activation::CUSTOM_ANIM != 0 {
                crate::native::object::custom_anim(ctx, go.guid, 0);
            }
            if !player || name != "go_lards_picnic_basket" {
                let lifetime = if summoned_only(ctx, &go) {
                    go.respawn_at_micros
                } else {
                    0
                };
                go.state = 1;
                // The first animation must not shorten Ouro's summon lifetime.
                if name != "go_sandworm_base" || !script::is_summon(go.guid) {
                    go.respawn_at_micros =
                        reset_deadline(now_micros(ctx), tmpl.type_id, tmpl.data0, lifetime);
                }
                go.update(ctx);
            }
        }
        go_type::FISHING_NODE => {
            if player {
                fishing::reel(ctx, &user, go);
            }
            return Ok(false);
        }
        go_type::FISHING_HOLE if tmpl.is_fishing_hole() => {
            if player {
                fishing::open_hole(ctx, caster_guid, go, &tmpl);
            }
            return Ok(false);
        }
        go_type::GATHER => {
            if go.state != 0 {
                return Err("node already gathered".to_string());
            }
            let line = tmpl.gather_skill_line;
            let learned = crate::skill::skill_value(ctx, caster_guid, line, false);
            can_gather(learned, tmpl.data1)?;
            // Grant before depletion so a full bag leaves the node gatherable.
            crate::items::grant_item(ctx, caster_guid, tmpl.data0, 1)?;
            crate::skill::gain_profession_skill(
                ctx,
                caster_guid,
                line,
                tmpl.data1,
                tmpl.gather_gray,
            );
            if !pool_member_used_up(ctx, go.guid) {
                let delay = placement_delay(ctx, &go, &tmpl);
                go.state = 1;
                go.despawned = true;
                go.respawn_at_micros =
                    crate::time::now_secs(ctx) * 1_000_000 + respawn_window_micros(delay);
                go.update(ctx);
            }
        }
        go_type::DOOR | go_type::BUTTON => {
            if crate::encounter::dungeons::locked(ctx, &go)
                || (!scripted
                    && tmpl.type_id == go_type::BUTTON
                    && locked_shut(ctx, go.guid, tmpl.lock_id))
                || (matches!(source, UseSource::Spell)
                    && tmpl.type_id == go_type::DOOR
                    && door_refuses_user(ctx, go.guid, tmpl.lock_id, caster_guid))
            {
                return Err("it is locked".to_string());
            }
            if crate::battleground::holds(ctx, &go) {
                return Err("its battleground opens it".to_string());
            }
            if player
                && matches!(
                    name,
                    "go_ritual_wheel" | "go_ritual_candle" | "go_ritual_bell"
                )
            {
                dreadsteed::repair(ctx, go);
                return Ok(false);
            }
            if name == "go_cell_door" {
                crate::creatures::jail_break::opened(ctx, &go)?;
            }
            if name == "go_viewing_room_door" && go.instance_id != 0 {
                crate::encounter::set_encounter_state(
                    ctx,
                    go.instance_id,
                    go.template_entry,
                    crate::encounter::ENCOUNTER_DONE,
                )?;
            }
            if player
                && matches!(name, "go_shadowforge_brazier" | "go_relic_coffer_door")
                && !door_or_button_active(ctx, go.guid)
                && !script::deactivating(ctx, go.guid)
            {
                crate::encounter::blackrock_depths::object_used(ctx, &user, &go, name);
            }
            if player && go.template_entry == 124371 {
                crate::encounter::dungeons::uldaman::keystone(ctx, &user, &go)?;
            }
            if player && name == "go_troll_cage" {
                crate::encounter::dungeons::zulfarrak::open_cages(ctx, &go);
            }
            if player && name == "go_panther_cage" {
                named_use::panther_cage(ctx, &user, &go)?;
            }
            // UseDoorOrButton skips reactivation, but GameObject::Use still starts the script.
            use_door_or_button(ctx, go, &tmpl);
        }
        go_type::SPELLCASTER => {
            // GameObject::Use sets GO_FLAG_LOCKED before testing party membership.
            const LOCKED: u32 = 2;
            if runtime_flags(ctx, &go, &tmpl) != LOCKED {
                script::set_flags(ctx, &go, LOCKED);
            }
            if settings.as_ref().is_some_and(|s| s.party_only)
                && !script::party_member(ctx, &user, &go)
            {
                return Ok(false);
            }
            if casting::exhausted(ctx, go.guid) {
                return Ok(false);
            }
            use_spell = tmpl.data0;
            spent = spend_use(ctx, go.guid, tmpl.data1);
        }
        go_type::SUMMONING_RITUAL => crate::summoning_ritual::assist(ctx, caster_guid, go)?,
        go_type::FLAG_STAND | go_type::FLAG_DROP => {
            crate::battleground::object_used(ctx, caster_guid, &go);
        }
        go_type::CAPTURE_POINT => {
            // vMaNGOS starts every configured slot, including duplicate IDs.
            if let Some(point) = ctx
                .db
                .game_gameobject_capture_point()
                .entry()
                .find(tmpl.entry)
            {
                for event in point.events() {
                    crate::spell::send_event::dispatch(ctx, &user, event, go.guid);
                }
            }
        }
        go_type::CAMERA if player => {
            if tmpl.data1 != 0 {
                crate::native::environment::trigger_cinematic(ctx, caster_guid, tmpl.data1);
            }
            if let Some(start) = settings.filter(|s| s.event_id != 0) {
                script = Some((ScriptTable::Event, start.event_id));
            }
        }
        _ => {}
    }
    match script {
        Some((ScriptTable::Event, event)) => {
            crate::spell::send_event::dispatch(ctx, &user, event, used_go_guid);
        }
        Some((table, id)) => {
            crate::creatures::start_script(ctx, table, id, caster_guid, used_go_guid)
        }
        None => {}
    }
    if linked_trap != 0 && tmpl.type_id != go_type::GOOBER {
        trigger_linked_trap(ctx, &user, linked_trap, origin);
    }
    if use_spell != 0 || spent {
        casting::direct(ctx, &user, used_go_guid, use_spell, spent);
    }
    crate::hooks::fire_on_go_used(
        ctx,
        &crate::hooks::GoUsedPayload {
            go_guid: used_go_guid,
            go_entry: used_go_entry,
            user_guid: caster_guid,
            instance_id: used_go_instance,
        },
    );
    // A linked trap or Use callback may retire this roll or remove the
    // opener before SendLoot. A fresh roll on the same GUID cannot replace it.
    Ok(opened_roll.is_some_and(|id| {
        ctx.db.game_corpse_loot_eligible().id().find(id).is_some()
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster_guid)
                .is_some_and(|actor| {
                    !actor.dead
                        && (actor.map_id, actor.instance_id) == (user.map_id, user.instance_id)
                })
    }))
}

/// The placements that wake the creatures around them. Every firing of the creature tick asks.
pub(crate) fn active_placements(
    ctx: &ReducerContext,
    covers: impl Fn(u64) -> bool,
) -> Vec<Rc<GameObject>> {
    use crate::outside_writes::Derived;
    type Placements = Rc<[Rc<GameObject>]>;
    thread_local! {
        static ACTIVE: RefCell<Derived<Option<Placements>>> = RefCell::default();
    }
    let objects = ctx.db.game_gameobject();
    let read = || -> Placements {
        // Combined flags also carry ACTIVE.
        let flagged = objects.by_spawn_flags().filter(1u32..);
        let active = flagged.filter(environment::active_spawn);
        active.map(Rc::new).collect()
    };
    let active = ACTIVE.with_borrow_mut(|held| {
        let held = held.at(objects.revision());
        held.get_or_insert_with(read).clone()
    });
    let facts = |placements: &Placements| -> Vec<_> {
        let fact = |go: &Rc<GameObject>| (go.guid, go.x, go.y, go.despawned, go.respawn_at_micros);
        placements.iter().map(fact).collect()
    };
    crate::pass::audit("what wakes cells", || facts(&active), || facts(&read()));
    active
        .iter()
        .filter(|go| wakes_cells(go, &covers, || resident_placement(ctx, go)))
        .cloned()
        .collect()
}

/// Outside an Instance a hidden object wakes nothing until a scene shows it, and a dungeon map
/// holds no creatures.
fn wakes_cells(
    go: &GameObject,
    covers: impl Fn(u64) -> bool,
    resident: impl FnOnce() -> bool,
) -> bool {
    let hidden = go.despawned && go.respawn_at_micros == 0;
    environment::active_spawn(go)
        && covers(go.instance_id)
        && (go.instance_id != 0
            || !hidden && !lyracore_shared::instance::has_instance_population(go.map_id))
        && resident()
}

// A grid visit includes spent traps and inactive script summons, but
// not placements that were never loaded or were removed from the map.
fn resident_placement(ctx: &ReducerContext, object: &GameObject) -> bool {
    !object.despawned
        || object.respawn_at_micros != 0
        || (summoned_only(ctx, object)
            && !script::unloaded(ctx, object.guid)
            && crate::game_events::spawn_shows(ctx, spawn_guid_of(ctx, object)))
}

/// GameObject::TriggerLinkedGameObject checks the nearest matching placement, even
/// when it is hidden. A spent trap does not redirect its link to a more distant one.
pub(crate) fn nearest_object(
    objects: impl Iterator<Item = GameObject>,
    center: [f32; 3],
    radius: f32,
) -> Option<GameObject> {
    nearest_placement(objects, center, radius, |_| true).filter(|object| !object.despawned)
}

fn nearest_placement(
    objects: impl Iterator<Item = GameObject>,
    [x, y, z]: [f32; 3],
    radius: f32,
    include: impl Fn(&GameObject) -> bool,
) -> Option<GameObject> {
    // IsWithinDistInMap adds both GameObjects' bounding radii.
    let range = radius + 2.0 * 0.389;
    objects
        .filter_map(|object| {
            let (dx, dy, dz) = (object.x - x, object.y - y, object.z - z);
            let distance = dx * dx + dy * dy + dz * dz;
            (distance < range * range && include(&object)).then_some((distance, object))
        })
        .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)))
        .map(|(_, object)| object)
}

// RespawnLinkedGameObject uses a fixed search radius, unlike the spell
// range used to trigger the trap. Select the neighbour before testing state.
fn respawn_linked_trap(ctx: &ReducerContext, parent: &GameObject) {
    let Some(entry) = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(parent.template_entry)
        .map(|settings| settings.linked_trap)
        .filter(|&entry| entry != 0)
    else {
        return;
    };
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .is_none_or(|template| template.type_id != go_type::TRAP)
    {
        return;
    }
    let candidates = ctx.db.game_gameobject().by_template_scope().filter((
        entry,
        parent.map_id,
        parent.instance_id,
    ));
    let Some(mut trap) = nearest_placement(candidates, [parent.x, parent.y, parent.z], 0.5, |go| {
        resident_placement(ctx, go)
    }) else {
        return;
    };
    // Respawn only advances an outstanding timer on a default spawn.
    // Let the normal deadline pass enforce event visibility and reset uses.
    let now = now_micros(ctx);
    if trap.despawned && trap.respawn_at_micros > now && !summoned_only(ctx, &trap) {
        trap.respawn_at_micros = now;
        trap.update(ctx);
    }
}

fn trigger_linked_trap(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    entry: u32,
    (map, instance, center): (u32, u64, [f32; 3]),
) {
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .filter(|t| t.type_id == go_type::TRAP)
    else {
        return;
    };
    let trap = ctx.db.game_gameobject_trap().entry().find(entry);
    let spell = trap
        .as_ref()
        .and_then(|t| ctx.db.game_spell().spell_id().find(t.spell_id));
    let range = spell.as_ref().map_or(0.5, |s| s.range_yd as f32);
    let candidates = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, map, instance));
    let Some(object) =
        nearest_placement(candidates, center, range, |go| resident_placement(ctx, go))
            .filter(|go| !go.despawned)
    else {
        return;
    };
    trigger_trap(ctx, user, object, &template, trap, spell);
}

fn gordunni_child(spell: u32, roll: impl FnOnce() -> bool) -> Option<u32> {
    (spell == 19395).then(|| if roll() { 19394 } else { 11756 })
}

/// Scripted activations enter the same cast paths as GameObject::Use.
pub(crate) fn cast_object_spell(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    guid: u64,
    _origin: [f32; 3],
    spell_id: u32,
) {
    let Some(object) = ctx.db.game_gameobject().guid().find(guid) else {
        return;
    };
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .is_some_and(|t| matches!(t.type_id, go_type::GOOBER | go_type::SPELLCASTER))
    {
        casting::direct(ctx, user, guid, spell_id, false);
    } else {
        casting::trap(ctx, user, &object, spell_id);
    }
}

/// Returns whether the spell itself deactivated the object, regardless of remaining charges.
fn after_cast(ctx: &ReducerContext, user: &crate::WorldEntity, guid: u64, spell_id: u32) -> bool {
    crate::battleground::spells::banner_trigger(ctx, guid, user.guid, spell_id);
    lifecycle::cannon_prep(ctx, guid, user.guid, spell_id);
    let Some(child) = gordunni_child(spell_id, || {
        crate::spell::integer_roll(ctx, user.guid, 1) != 0
    }) else {
        return false;
    };
    if let Err(reason) =
        crate::spell::cast_triggered(ctx, user.guid, child, user.level as u8, user.guid)
    {
        spacetimedb::log::info!("Gordunni Trap child {child}: {reason}");
    }
    if let Some(object) = ctx.db.game_gameobject().guid().find(guid) {
        deactivate_from_script(ctx, object, 0);
    }
    true
}

pub(crate) fn use_scripted_trap(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    object: GameObject,
) {
    let entry = object.template_entry;
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .filter(|t| t.type_id == go_type::TRAP && !object.despawned)
    else {
        return;
    };
    let trap = ctx.db.game_gameobject_trap().entry().find(entry);
    let spell = trap
        .as_ref()
        .and_then(|t| ctx.db.game_spell().spell_id().find(t.spell_id));
    let guid = object.guid;
    trigger_trap(ctx, user, object, &template, trap, spell);
    crate::native::object::custom_anim(ctx, guid, 0);
}

fn trigger_trap(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    object: GameObject,
    template: &GameObjectTemplate,
    trap: Option<GameObjectTrap>,
    spell: Option<crate::Spell>,
) {
    let activate = || {
        if user.is_player() {
            crate::mount::dismount(ctx, user.guid);
        }
        use_trap_after_ai(ctx, user, &object, template, trap, spell);
    };
    if environment::alterac_mine(template.entry) {
        if let Some(data) = ctx.db.game_gameobject_query().entry().find(template.entry) {
            environment::trigger_mine(ctx, user, object.guid, data.faction, activate);
        }
    } else if environment::allowed(ctx, user, template.entry, false) {
        activate();
    }
}

// The importer stores a trap row only for a nonzero spell. The query
// still contains the original cooldown. Never infer a spell-less trap
// from missing data or from a missing definition for a real spell.
fn trap_without_spell(query: &GameObjectQuery) -> Option<GameObjectTrap> {
    if *query.data.get(3)? != 0 {
        return None;
    }
    Some(GameObjectTrap {
        entry: query.entry,
        spell_id: 0,
        cooldown_secs: *query.data.get(5)? as u32,
    })
}

fn use_trap_after_ai(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    object: &GameObject,
    template: &GameObjectTemplate,
    trap: Option<GameObjectTrap>,
    spell: Option<crate::Spell>,
) {
    // GameObject::Use applies only explicit cooldowns, before attempting the cast.
    let trap = trap.or_else(|| {
        if template.type_id != go_type::TRAP {
            return None;
        }
        ctx.db
            .game_gameobject_query()
            .entry()
            .find(template.entry)
            .and_then(|query| trap_without_spell(&query))
    });
    if let Some(trap) = trap.filter(|t| t.cooldown_secs != 0) {
        if use_cooling_down(ctx, object.guid) {
            return;
        }
        start_use_cooldown(ctx, object, trap.cooldown_secs);
    }
    let deactivated = spell.is_some_and(|spell| casting::trap(ctx, user, object, spell.spell_id));
    if template.data1 & go_activation::CUSTOM_ANIM != 0 {
        crate::native::object::custom_anim(ctx, object.guid, 0);
    }
    if !deactivated && spend_use(ctx, object.guid, template.data0) {
        script::queue_deactivation(ctx, object.guid, 0);
    }
}

crate::game_hook!(on_creature_death, fn object_boss_died(ctx, payload) {
    named_use::finish_encounter(ctx, payload.instance_id, payload.entry);
    // Imported death lists increment the gong themselves. Keep the native
    // fallback for populations without those lists, once per death.
    if matches!(payload.entry, 7349 | 7351)
        && !crate::creatures::eventai::has_encounter_notification(
            ctx, payload.creature_guid, crate::encounter::EncounterBinding::RazorfenDownsGong,
        )
    {
        razorfen_downs::died(ctx, payload.instance_id, payload.entry);
    }
    darrowshire::died(ctx, payload.creature_guid, payload.entry);
    foulweald::died(ctx, payload.creature_guid, payload.entry);
    urok::died(ctx, payload.creature_guid, payload.entry);
    ossirian::reset(ctx, payload.instance_id, payload.entry);
});

/// vmangos keys gameobject_scripts by the original spawn, including inside instances.
fn use_script(
    ctx: &ReducerContext,
    object: &GameObject,
    template: &GameObjectTemplate,
) -> Option<(ScriptTable, u32)> {
    if !matches!(
        template.type_id,
        go_type::DOOR | go_type::BUTTON | go_type::CHEST | go_type::GOOBER
    ) {
        return None;
    }
    db_spawn_id(ctx, object).map(|spawn| (ScriptTable::GameObject, spawn))
}

/// SetGoState can move the lid without changing loot. SendLoot records an
/// opener even for an empty window, and partial release keeps the opener.
pub(crate) fn opened_phase(ctx: &ReducerContext, chest: &GameObject) -> ChestPhase {
    if chest.despawned {
        ChestPhase::Despawned
    } else if has_loot_openers(ctx, chest.guid) || chest::restocking(ctx, chest.guid) {
        ChestPhase::Opened
    } else {
        ChestPhase::Ready
    }
}

fn can_loot_chest(opener_level: u32, chest_level: u32) -> bool {
    chest_level <= opener_level.saturating_add(10)
}

fn use_chest(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    mut chest: GameObject,
    template: &GameObjectTemplate,
    settings: Option<&GameObjectScriptStart>,
    opens_window: bool,
) -> Result<Option<u64>, String> {
    let caster_guid = user.guid;
    // GO_JUST_DEACTIVATED has discarded the old roll but is not GO_READY.
    if chest::depleted(ctx, &chest)
        || crate::pass::with_open(|pass| pass.depleted_chests.contains(&chest.guid))
            .unwrap_or(false)
    {
        return Err("chest already looted".to_string());
    }
    let level = settings.map_or(0, |s| s.chest_level);
    if locked_shut(ctx, chest.guid, template.lock_id) {
        return Err("it is locked".to_string());
    }
    // Player::SendLoot checks even an already rolled chest before showing its remaining loot.
    if level != 0 && !can_loot_chest(user.level, level) {
        crate::native::loot::refuse_chest(ctx, caster_guid, chest.guid);
        return Ok(None);
    }
    match opened_phase(ctx, &chest) {
        ChestPhase::Despawned => return Err("chest already looted".to_string()),
        ChestPhase::Ready => {
            if user.is_player() && settings.is_some_and(|s| s.script_name == "go_shallow_grave") {
                named_use::shallow_grave(ctx, &chest)?;
            }
            roll_chest_loot(ctx, &chest, template, user);
            // A live window has no partial-release deadline yet. Keep a
            // cleanup timer for an unattended roll with no client to release it.
            if !opens_window && !summoned_only(ctx, &chest) {
                chest.respawn_at_micros =
                    activation_deadline(now_micros(ctx), PARTLY_LOOTED_CHEST_SECS, 0);
            }
        }
        // vmangos SendLoot shows an activated chest's remaining loot to any opener.
        ChestPhase::Opened => {}
    }
    let opener = record_chest_opener(ctx, chest.guid, caster_guid);
    chest.state = 1;
    // Player::SendLoot opens even an empty roll. DoLootRelease decides
    // whether to despawn it. Scripted uses may have no client to release it.
    if opens_window
        || chest::holds_loot(ctx, chest.guid)
        || chest::temporary_party_loot(ctx, &chest)
        || other_loot_window_open(ctx, chest.guid, caster_guid)
    {
        chest.update(ctx);
    } else {
        chest_emptied(ctx, caster_guid, chest, template);
    }
    Ok(opens_window.then_some(opener))
}

fn roll_chest_loot(
    ctx: &ReducerContext,
    chest: &GameObject,
    template: &GameObjectTemplate,
    user: &crate::WorldEntity,
) {
    let chest_guid = chest.guid;
    crate::loot::reap_corpse_loot_family(ctx, chest_guid);
    let rows: Vec<crate::loot::LootRow> = if template.data1 != 0 {
        ctx.db
            .game_gameobject_loot()
            .by_loot()
            .filter(&template.data1)
            .map(crate::loot::LootRow::from)
            .collect()
    } else {
        Vec::new()
    };
    let (looters, owner) = chest::group_fill(ctx, chest, template, user);
    let mut conditions =
        crate::loot::LootConditions::for_group_chest(ctx, chest_guid, &looters, owner);
    let mut winners = crate::loot::roll_loot_rows(ctx, chest_guid, rows, &mut conditions);
    if winners.is_empty() && template.data0 != 0 {
        winners.push(crate::loot::LootDrop {
            item_entry: template.data0,
            count: 1,
            quest_only: false,
            condition_id: 0,
        });
    }
    // Roll once. FillPlayerDependentLoot gives each group member the
    // same list assignment a later opener receives from FillNotNormalLootFor.
    crate::loot::insert_corpse_rows(
        ctx,
        chest_guid,
        winners,
        &[],
        crate::loot::UnneededQuestDrop::Chest,
        &mut conditions,
    );
    for viewer in looters {
        if viewer != user.guid {
            record_chest_opener(ctx, chest_guid, viewer);
        }
    }
    crate::loot::stock_purse(ctx, chest_guid, 0, (template.money_min, template.money_max));
}

pub(crate) fn remove_from_script(ctx: &ReducerContext, object: &GameObject) -> Result<(), String> {
    // A script can already have sent the animation and queued deletion
    // before the lifetime expires on the faster deadline clock.
    if !script::removing(ctx, object.guid) {
        deletion_animation(ctx, object);
    }
    despawn_from_relay(ctx, object.guid)
}

fn deletion_animation(ctx: &ReducerContext, object: &GameObject) {
    // GameObject::Delete suppresses the animation for an inactive ritual.
    let ritual = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .is_some_and(|template| template.type_id == go_type::SUMMONING_RITUAL);
    if !ritual || object.state == 1 {
        crate::native::object::despawn_anim(ctx, object.guid);
    }
}

pub(crate) fn despawn_from_relay(ctx: &ReducerContext, go_guid: u64) -> Result<(), String> {
    if ctx.db.game_gameobject().guid().find(go_guid).is_none() {
        return Err(format!("relay gameobject {go_guid} is missing"));
    }
    GameObject::delete(ctx, go_guid);
    Ok(())
}

/// Spell::EffectActivateObject (86). Open uses the object, whereas the
/// compound door actions only change its activation and runtime flags.
pub(crate) fn activate_by_spell(
    ctx: &ReducerContext,
    caster_guid: u64,
    target: &GameObject,
    action: i32,
) {
    const LOCKED: u32 = 0x02;
    const NO_INTERACT: u32 = 0x10;
    // Area targets are collected together. A preceding action can remove,
    // hide or replace a placement before its turn.
    let guid = target.guid;
    let Ok((mut object, template)) = relay_object(ctx, (target.map_id, target.instance_id), guid)
    else {
        return;
    };
    if object.template_entry != target.template_entry {
        return;
    }
    let flag = match action {
        1..=4 => return crate::native::object::custom_anim(ctx, guid, (action - 1) as u32),
        5 | 8 => {
            if !is_gameobject_guid(caster_guid) {
                let _ = activate_from_relay(ctx, caster_guid, guid);
            }
            return;
        }
        6 | 9 => Some((LOCKED, false)),
        7 | 18 => Some((LOCKED, true)),
        10 | 12 | 13 => None,
        15 => {
            let entry = object.template_entry;
            despawn_placement(ctx, object);
            // A zero-delay placement can remain live. Never enqueue a
            // second despawn for a deleted summon or a hidden placement.
            if ctx
                .db
                .game_gameobject()
                .guid()
                .find(guid)
                .is_some_and(|go| !go.despawned && go.template_entry == entry)
            {
                script::queue_deactivation(ctx, guid, 0);
            }
            return;
        }
        16 => Some((NO_INTERACT, true)),
        17 => Some((NO_INTERACT, false)),
        _ => return,
    };
    let switched = match action {
        9 | 12 => begin_door_use(ctx, &mut object, &template, action == 12),
        10 | 13 | 18 => reset_door_or_button(ctx, &mut object),
        _ => false,
    };

    // A door can already be in the requested pose and still need the flag
    // change. Publish both together when it does switch.
    if let Some((bit, set)) = flag {
        let base = loaded_flags(ctx, &object, &template);
        let current = script::flags(ctx, guid, base);
        let next = if set { current | bit } else { current & !bit };
        if next != current {
            if next == base {
                script::clear_flags(ctx, guid);
            } else {
                script::store_flags(ctx, guid, next);
            }
            if !switched {
                crate::native::object::flags_changed(ctx, &object);
            }
        }
    }
    if switched {
        object.update(ctx);
    }
}

pub(crate) fn activate_from_relay(
    ctx: &ReducerContext,
    source_guid: u64,
    go_guid: u64,
) -> Result<(), String> {
    let source = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or_else(|| format!("relay object user {source_guid} is unavailable"))?;
    let (object, template) = relay_object(ctx, (source.map_id, source.instance_id), go_guid)?;
    if requires_static_sight(&template)
        && !interaction_sight_clear(
            ctx,
            &source,
            crate::world::position(ctx, &source),
            &object,
            InteractionBounds::new(&object, &template),
        )
    {
        return Ok(());
    }
    if template.type_id != go_type::TRAP {
        return use_resolved_gameobject(ctx, source_guid, object, template, UseSource::Script)
            .map(drop);
    }
    let trap = ctx.db.game_gameobject_trap().entry().find(template.entry);
    let spell = trap
        .as_ref()
        .and_then(|t| ctx.db.game_spell().spell_id().find(t.spell_id));
    trigger_trap(ctx, &source, object, &template, trap, spell);
    Ok(())
}

fn use_cooling_down(ctx: &ReducerContext, go_guid: u64) -> bool {
    ctx.db
        .game_gameobject_trap_cooldown()
        .go_guid()
        .find(go_guid)
        // Direct Use permits the deadline second. Proximity detection
        // waits until the following second (GameObject.cpp:467,1424).
        .is_some_and(|cooldown| {
            cooldown.ready_at.to_micros_since_unix_epoch() / 1_000_000
                > crate::time::now(ctx).to_micros_since_unix_epoch() / 1_000_000
        })
}

fn start_use_cooldown(ctx: &ReducerContext, object: &GameObject, cooldown_secs: u32) {
    let go_guid = object.guid;
    let ready_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(
            i64::from(cooldown_secs) * 1_000_000,
        ))
        .unwrap_or(crate::time::now(ctx));
    let cooldowns = ctx.db.game_gameobject_trap_cooldown();
    let row = GameObjectTrapCooldown {
        go_guid,
        map_id: object.map_id,
        instance_id: object.instance_id,
        ready_at,
    };
    if cooldowns.go_guid().find(go_guid).is_some() {
        cooldowns.go_guid().update(row);
    } else {
        cooldowns.insert(row);
    }
}

fn trap_cooldown_secs(source_cooldown_secs: u32) -> u32 {
    if source_cooldown_secs == 0 {
        4
    } else {
        source_cooldown_secs
    }
}

pub(crate) fn clear_relay_trap_cooldowns_for_instance(ctx: &ReducerContext, instance_id: u64) {
    let cooldowns = ctx.db.game_gameobject_trap_cooldown();
    for row in cooldowns
        .by_instance()
        .filter(&instance_id)
        .collect::<Vec<_>>()
    {
        cooldowns.go_guid().delete(row.go_guid);
    }
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_pick_lock_entry(
    ctx: &ReducerContext,
    character_guid: u64,
    go_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let go = ctx
        .db
        .game_gameobject()
        .iter()
        .find(|g| g.template_entry == go_entry)
        .ok_or_else(|| format!("no spawned gameobject of entry {go_entry}"))?;
    Ok(apply_pick_lock(ctx, character_guid, go.guid)?)
}

/// A row names its runtime columns as zero; `docs/data-ingestion.md` says what a clear removes.
pub(crate) fn load_placements(
    ctx: &ReducerContext,
    mode: crate::world_rows::LoadMode,
    bytes: &[u8],
) -> Result<(), String> {
    use crate::world_rows::LoadMode;
    let rows: Vec<GameObject> =
        crate::world_rows::decode_rows(bytes).map_err(|e| format!("`game_gameobject`: {e}"))?;
    if let Some(row) = rows.iter().find(|row| {
        row.created_at != Timestamp::UNIX_EPOCH
            || row.respawn_at_micros != 0
            || row.instance_id != 0
            || (row.grid_x, row.grid_y, row.cell) != (0, 0, 0)
            || row.despawned
    }) {
        return Err(format!(
            "`game_gameobject` row {}: a world placement names its runtime columns as zero",
            row.guid
        ));
    }
    match mode {
        LoadMode::Clear => {
            // A slice of only pooled placements sends an empty first batch to clear old objects.
            if rows.is_empty() && ctx.db.game_gameobject_pool_member().count() == 0 {
                return Err("`game_gameobject`: the import names no placement".to_string());
            }
            clear_placements(ctx);
        }
        LoadMode::Insert => {}
        LoadMode::Scoped(_) => return Err("`game_gameobject` takes no scoped load".to_string()),
    }
    let now = crate::time::now(ctx);
    for mut object in rows {
        let guid = object.guid;
        object.created_at = now;
        object.despawned = rests_hidden(ctx, guid);
        object
            .try_insert(ctx)
            .map_err(|e| format!("`game_gameobject` row {guid}: {e}"))?;
    }
    Ok(())
}

fn clear_placements(ctx: &ReducerContext) {
    let guids: Vec<u64> = ctx.db.game_gameobject().iter().map(|g| g.guid).collect();
    for g in guids {
        crate::GameObject::delete(ctx, g);
    }
    let unlocked = ctx.db.game_gameobject_unlocked();
    let picked: Vec<u64> = unlocked.iter().map(|row| row.go_guid).collect();
    for go_guid in picked {
        clear_lock(ctx, go_guid);
    }
    let selections = ctx.db.game_gameobject_pool_selection();
    for id in selections.iter().map(|row| row.id).collect::<Vec<_>>() {
        selections.id().delete(id);
    }
    let pool_copies = ctx.db.game_gameobject_pool_copy();
    let copy_ids: Vec<u64> = pool_copies.iter().map(|copy| copy.copy_id).collect();
    for copy_id in copy_ids {
        pool_copies.copy_id().delete(copy_id);
    }
    let copies = ctx.db.game_gameobject_copy();
    let copied: Vec<u64> = copies.iter().map(|copy| copy.guid).collect();
    for guid in copied {
        copies.guid().delete(guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spawn_allows_one_successful_skill_gain_per_player() {
        let mut lock = GameObjectSkillups {
            go_guid: 1,
            skilled_players: vec![],
        };
        assert!(!lock.try_skill(7, || false));
        assert!(lock.try_skill(7, || true));
        assert!(!lock.try_skill(7, || panic!("already gained")));
        assert!(lock.try_skill(8, || true));
        assert_eq!(lock.skilled_players, [7, 8]);
    }

    #[test]
    fn unlocking_effects_match_their_own_lock_slot_and_skill_line() {
        let locks = [
            GameLock {
                id: 1,
                lock_id: 7,
                index: 0,
                kind: LOCK_KIND_SKILL,
                property: 633,
                required_skill: 75,
            },
            GameLock {
                id: 2,
                lock_id: 7,
                index: 1,
                kind: LOCK_KIND_SKILL,
                property: 186,
                required_skill: 25,
            },
        ];
        assert_eq!(lock_slot(&locks, 0, 1), Some(75));
        assert_eq!(lock_slot(&locks, 1, 3), Some(25));
        assert_eq!(lock_slot(&locks, 0, 3), None);
        assert_eq!(lock_slot(&locks, 1, 2), None);
        assert_eq!(lock_slot(&locks, 2, 1), None);
        assert_eq!(lock_slot(&locks, 0, 99), None);
    }

    #[test]
    fn only_the_second_lock_slot_naming_slow_open_marks_a_banner() {
        let slot = |index, kind, property| GameLock {
            id: 1,
            lock_id: 9,
            index,
            kind,
            property,
            required_skill: 0,
        };
        assert!(is_slow_open_slot(&slot(1, LOCK_KIND_LOCKTYPE, 17)));
        assert!(!is_slow_open_slot(&slot(0, LOCK_KIND_LOCKTYPE, 17)));
        assert!(!is_slow_open_slot(&slot(1, LOCK_KIND_LOCKTYPE, 5)));
        assert!(!is_slow_open_slot(&slot(1, LOCK_KIND_ITEM, 17)));
    }

    #[test]
    fn unlocking_effects_also_match_lock_types_without_a_skill_line() {
        // Open (5) and Slow Open (17) keep their lock type id, as a spell's OPEN_LOCK misc value names it.
        let locks = [
            GameLock {
                id: 1,
                lock_id: 8,
                index: 0,
                kind: LOCK_KIND_LOCKTYPE,
                property: 17,
                required_skill: 1,
            },
            GameLock {
                id: 2,
                lock_id: 8,
                index: 1,
                kind: LOCK_KIND_LOCKTYPE,
                property: 5,
                required_skill: 0,
            },
        ];
        assert_eq!(lock_slot(&locks, 0, 17), Some(1));
        assert_eq!(lock_slot(&locks, 1, 5), Some(0));
        assert_eq!(lock_slot(&locks, 0, 5), None);
        assert_eq!(lock_slot(&locks, 1, 1), None);
        assert!(!is_real_lock_opener(LOCK_KIND_LOCKTYPE, 17));
    }

    #[test]
    fn only_invasion_necropolises_have_extended_sight() {
        for entry in [181154, 181373, 181374, 181215, 181223] {
            assert!(necropolis(entry));
        }
        assert!(!necropolis(181172)); // City necropolis
        assert!(!necropolis(181136)); // Summoning circle
    }

    #[test]
    fn a_chest_can_be_at_most_ten_levels_above_the_opener() {
        assert!(can_loot_chest(1, 0));
        assert!(can_loot_chest(25, 35));
        assert!(!can_loot_chest(24, 35));
    }

    #[test]
    fn capture_point_starts_nonzero_slots_in_order_including_repeats() {
        let point = GameObjectCapturePoint {
            entry: 1,
            win_1: 0,
            win_2: 42,
            contested_1: 17,
            contested_2: 42,
            progress_1: 0,
            progress_2: 29,
            neutral_1: 1,
            neutral_2: 2,
        };
        assert_eq!(point.events().collect::<Vec<_>>(), [42, 17, 42, 29, 1, 2]);
    }

    #[test]
    fn immunity_always_blocks_chests_and_reads_each_other_types_own_word() {
        assert!(blocks_immune(go_type::CHEST, |_| unreachable!()));
        assert!(blocks_immune(
            client_type(go_type::GATHER, 186),
            |_| unreachable!()
        ));
        assert!(!blocks_immune(go_type::CHAIR, |_| unreachable!()));
        for (kind, slot) in [
            (go_type::DOOR, 3),
            (go_type::BUTTON, 4),
            (go_type::QUESTGIVER, 5),
            (go_type::GOOBER, 11),
            (go_type::FLAG_STAND, 5),
            (go_type::FLAG_DROP, 3),
        ] {
            assert!(blocks_immune(kind, |index| i32::from(index == slot)));
            assert!(!blocks_immune(kind, |index| i32::from(index != slot)));
        }
    }

    #[test]
    fn mounted_use_depends_on_type_and_template_permission() {
        assert!(usable_mounted(19, false));
        for kind in [
            go_type::QUESTGIVER,
            9,
            go_type::GOOBER,
            go_type::SPELLCASTER,
        ] {
            assert!(!usable_mounted(kind, false));
            assert!(usable_mounted(kind, true));
        }
        for kind in [go_type::CHAIR, go_type::CHEST, go_type::CAMERA, 14] {
            assert!(!usable_mounted(kind, true));
        }
    }

    #[test]
    fn only_resident_active_placements_in_this_tick_scope_wake_creatures() {
        use lyracore_shared::constants::creature_spawn_flags::{ACTIVE, DYNAMIC_RESPAWN_TIME};
        let mut go = fixture_object();
        go.instance_id = 17;
        let scope = |id| id == 17;
        assert!(!wakes_cells(&go, scope, || unreachable!()));
        go.spawn_flags = ACTIVE | DYNAMIC_RESPAWN_TIME;
        assert!(wakes_cells(&go, scope, || true));
        assert!(!wakes_cells(&go, scope, || false));
        go.instance_id = 18;
        assert!(!wakes_cells(&go, scope, || unreachable!()));
    }

    #[test]
    fn a_hidden_open_world_placement_wakes_creatures_only_while_a_scene_shows_it() {
        let mut go = fixture_object();
        go.spawn_flags = lyracore_shared::constants::creature_spawn_flags::ACTIVE;
        go.despawned = true;
        assert!(!wakes_cells(&go, |_| true, || true));
        go.despawned = false;
        assert!(wakes_cells(&go, |_| true, || true));
        go.despawned = true;
        go.respawn_at_micros = 1;
        assert!(wakes_cells(&go, |_| true, || true));
        go.respawn_at_micros = 0;
        go.instance_id = 17;
        assert!(wakes_cells(&go, |_| true, || true));
        (go.instance_id, go.despawned, go.map_id) = (0, false, 533);
        assert!(!wakes_cells(&go, |_| true, || unreachable!()));
    }

    fn fixture_object() -> GameObject {
        GameObject {
            guid: 1,
            template_entry: 0,
            map_id: 1,
            x: 2_133.0,
            y: -4_477.0,
            z: 0.0,
            orientation: 0.0,
            state: 0,
            created_at: Timestamp::UNIX_EPOCH,
            respawn_at_micros: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            cell: 0,
            rotation_0: 0.0,
            rotation_1: 0.0,
            rotation_2: 0.0,
            rotation_3: 0.0,
            animation_progress: 100,
            respawn_min_secs: 0,
            respawn_max_secs: 0,
            spawn_flags: 0,
            despawned: false,
        }
    }

    #[test]
    fn only_the_placement_with_its_own_sight_on_this_map_skips_the_near_scan() {
        let ctx = ReducerContext::__dummy();
        let mut object = fixture_object();
        let overrides = [GameObjectSight {
            go_guid: object.guid,
            map_id: object.map_id,
            distance_yd: 350.,
        }];
        let own = |object: &GameObject, overrides: &[GameObjectSight]| {
            let partition = (object.map_id, object.instance_id);
            has_own_sight(&ctx, overrides, object.guid, partition)
        };
        assert!(!own(&object, &[]));
        assert!(own(&object, &overrides));
        object.map_id = 0;
        assert!(!own(&object, &overrides));
        object.map_id = 1;
        object.guid += 1;
        assert!(!own(&object, &overrides));
    }

    #[test]
    fn a_linked_trap_checks_vertical_range_and_never_skips_a_spent_neighbour() {
        let origin = [0.0; 3];
        let at = |z, despawned| GameObject {
            x: 0.0,
            y: 0.0,
            z,
            despawned,
            ..fixture_object()
        };
        let nearest = |objects: Vec<_>| nearest_object(objects.into_iter(), origin, 0.0);
        assert!(nearest(vec![at(0.78, false)]).is_none());
        assert_eq!(
            nearest(vec![at(0.77, false), at(0.2, false)]).unwrap().z,
            0.2
        );
        assert!(nearest(vec![at(0.77, false), at(0.2, true)]).is_none());
    }

    #[test]
    fn a_stamp_derives_the_grid_cell_from_the_position() {
        let mut object = fixture_object();
        object.stamp_cell();
        let (grid_x, grid_y) = lyracore_shared::spatial::grid_cell(2_133.0, -4_477.0);
        assert_eq!((object.grid_x, object.grid_y), (grid_x, grid_y));
        assert_eq!(
            object.cell,
            lyracore_shared::spatial::cell_id_at(2_133.0, -4_477.0)
        );
        assert_ne!(object.cell, 0, "a real position is not cell (0, 0)");
    }

    #[test]
    fn only_gordunni_trap_rolls_one_of_two_self_casts_on_the_user() {
        assert_eq!(gordunni_child(19395, || false), Some(11756));
        assert_eq!(gordunni_child(19395, || true), Some(19394));
        assert_eq!(gordunni_child(19394, || panic!()), None);
    }

    #[test]
    fn proximity_trap_uses_the_source_default_only_for_zero_cooldown() {
        assert_eq!(trap_cooldown_secs(0), 4);
        assert_eq!(trap_cooldown_secs(1), 1);
        assert_eq!(trap_cooldown_secs(30), 30);
    }

    #[test]
    fn chair_slots_follow_facing_and_ties_choose_the_later_slot() {
        use crate::world::Position;
        let center = Position {
            x: 10.0,
            y: 20.0,
            z: 4.0,
            orientation: 0.0,
        };
        let user = Position { y: 14.0, ..center };
        assert_eq!(closest_chair_slot(center, 0, 2.0, user), center);
        assert_eq!(closest_chair_slot(center, 1, 2.0, user), center);
        assert_eq!(closest_chair_slot(center, 4, 2.0, user).y, 17.0);
        assert_eq!(closest_chair_slot(center, 4, 2.0, center).y, 21.0);
        let rotated = Position {
            orientation: std::f32::consts::FRAC_PI_2,
            ..center
        };
        let user = Position { x: 11.6, ..center };
        assert_eq!(
            closest_chair_slot(rotated, 5, 1.5, user),
            Position { x: 11.5, ..rotated }
        );
    }

    #[test]
    fn lever_and_chair_sight_starts_at_current_collision_height_unless_overlapping() {
        let at = [2.0, 3.0, 4.0];
        assert_eq!(
            interaction_sight_origin(at, [0.5, 0., 0.], 0.4, || unreachable!()),
            None
        );
        for height in [0.75, 3.25] {
            assert_eq!(
                interaction_sight_origin(at, [0., 0., 1.], 0.4, || height),
                Some([2., 3., 4. + height])
            );
        }
    }

    #[test]
    fn a_quest_object_uses_its_model_and_questgiver_reach_at_acceptance() {
        let mut bounds = InteractionBounds {
            min: [0.0; 3],
            max: [0.0; 3],
            rotation: [0.0; 4],
            yaw: 0.0,
        };
        let reach = interaction_radius(go_type::QUESTGIVER);
        assert!(bounds.contains([5.55, 0.0, 0.0], reach));
        assert!(!bounds.contains([5.56, 0.0, 0.0], reach));
        bounds.max = [6.0, 1.0, 1.0];
        assert!(bounds.contains([11.0, 0.0, 0.0], reach));
    }

    #[test]
    fn interaction_range_expands_rotated_bounds_and_uses_center_for_unbounded_gates() {
        let mut bounds = InteractionBounds {
            min: [0.0; 3],
            max: [0.0; 3],
            rotation: [0.0; 4],
            yaw: std::f32::consts::FRAC_PI_2,
        };
        let radius = interaction_radius(go_type::DOOR);
        assert!(bounds.contains([3.0, 4.0, 0.0], radius));
        assert!(!bounds.contains([5.25, 0.0, 0.0], radius));
        assert!(bounds.contains([5.25, 0.0, 0.0], interaction_radius(go_type::QUESTGIVER)));
        bounds.max = [4.0, 1.0, 2.0];
        assert!(bounds.contains([0.0, 8.5, 0.0], radius));
        assert!(!bounds.contains([8.5, 0.0, 0.0], radius));
        assert!(!bounds.contains([0.0, 0.0, 7.1], radius));
        let center = bounds.sight_target([10.0, 12.0, 0.0]);
        for (a, b) in center.into_iter().zip([9.5, 14.0, 1.0]) {
            assert!((a - b).abs() < 0.0001);
        }
    }

    #[test]
    fn go_type_ids_are_the_client_gameobject_types() {
        assert_eq!(go_type::DOOR, 0);
        assert_eq!(go_type::BUTTON, 1);
        assert_eq!(go_type::CHEST, 3);
        assert_eq!(go_type::GENERIC, 5);
        assert_eq!(go_type::TRAP, 6);
        assert_eq!(go_type::GOOBER, 10);
        assert_eq!(go_type::SPELLCASTER, 22);
    }

    #[test]
    fn auto_close_truncates_fixed_point_delay_and_waits_past_the_deadline() {
        for kind in [go_type::DOOR, go_type::BUTTON] {
            assert_eq!(reset_deadline(1_900_000, kind, 0xffff, 0), 0);
            assert_eq!(reset_deadline(1_900_000, kind, 0x2ffff, 0), 4_000_000);
        }
        assert_eq!(reset_deadline(1_900_000, go_type::GOOBER, 0, 0), 2_000_000);
    }

    #[test]
    fn activation_never_extends_a_summoned_objects_lifetime() {
        assert_eq!(
            reset_deadline(1_000_000, go_type::BUTTON, 0, 2_000_000),
            2_000_000
        );
        assert_eq!(
            reset_deadline(1_000_000, go_type::GOOBER, 0x50000, 2_000_000),
            2_000_000
        );
    }

    #[test]
    fn load_only_recreates_unloaded_or_disabled_placements_without_a_timer() {
        assert!(needs_load(true, 0, true, false));
        assert!(needs_load(true, 0, false, true));
        assert!(!needs_load(false, 0, true, true));
        assert!(!needs_load(true, 1, true, true));
        assert!(!needs_load(true, 0, false, false));
    }

    #[test]
    fn closing_a_door_obeys_auto_close_and_the_three_second_minimum() {
        assert_eq!(scripted_reset_deadline(100, 0, 7200, 0), 0);
        assert_eq!(scripted_reset_deadline(100, 1 << 16, 0, 0), 4_000_000);
        assert_eq!(
            scripted_reset_deadline(100, 1 << 16, 7200, 0),
            7_201_000_000
        );
        assert_eq!(scripted_reset_deadline(100, 1 << 16, 7200, 5), 5);
    }

    #[test]
    fn door_use_and_reset_toggle_the_current_pose() {
        assert_eq!(switched_state(0), 1);
        assert_eq!(switched_state(1), 0);
        assert_eq!(switched_state(2), 0);
        assert_eq!(activation_deadline(1_900_000, 3, 0), 5_000_000);
    }

    #[test]
    fn direct_door_use_requires_every_nonzero_key_even_with_a_skill_alternative() {
        let lock = |kind, property| GameLock {
            id: 0,
            lock_id: 1,
            index: 0,
            kind,
            property,
            required_skill: 0,
        };
        let entries = || {
            [
                lock(LOCK_KIND_SKILL, 633),
                lock(LOCK_KIND_ITEM, 0),
                lock(LOCK_KIND_ITEM, 42),
                lock(LOCK_KIND_ITEM, 43),
            ]
            .into_iter()
        };
        assert!(!has_door_keys(entries(), |_| false));
        assert!(!has_door_keys(entries(), |key| key == 42));
        assert!(has_door_keys(entries(), |key| matches!(key, 42 | 43)));
        assert!(!has_door_keys(entries().take(2), |_| true));
    }

    #[test]
    fn is_real_lock_opener_ignores_property_zero_skill_slots() {
        assert!(
            is_real_lock_opener(LOCK_KIND_SKILL, 633),
            "Lockpicking 633 skill row is a real opener"
        );
        assert!(
            is_real_lock_opener(LOCK_KIND_SKILL, 186),
            "any real SkillLine (Mining) is a real opener"
        );
        assert!(
            !is_real_lock_opener(LOCK_KIND_SKILL, 0),
            "property==0 skill slot (unmapped LockType) is NOT an opener"
        );
        assert!(
            is_real_lock_opener(LOCK_KIND_ITEM, 5397),
            "an item-key row is a real opener"
        );
        assert!(
            !is_real_lock_opener(0, 633),
            "an unmodeled lock kind is never an opener"
        );
        assert!(
            !is_real_lock_opener(9, 633),
            "an unmodeled lock kind is never an opener"
        );
        assert!(
            is_real_lock_opener(LOCK_KIND_SKILL, 633) && !is_real_lock_opener(LOCK_KIND_SKILL, 0)
        );
    }

    #[test]
    fn can_gather_admits_learned_and_rejects_unlearned_or_too_low() {
        assert!(can_gather(1, 1).is_ok());
        assert!(can_gather(75, 1).is_ok());
        assert_eq!(
            can_gather(0, 1).unwrap_err(),
            "you have not learned this gathering skill"
        );
        assert_eq!(
            can_gather(5, 25).unwrap_err(),
            "your skill is too low to gather this node"
        );
    }

    #[test]
    fn respawn_window_micros_defaults_to_the_const_else_scales_seconds() {
        assert_eq!(respawn_window_micros(0), RESPAWN_WINDOW_MICROS);
        assert_eq!(respawn_window_micros(0), 180_000_000);
        assert_eq!(respawn_window_micros(30), 30_000_000);
        assert_eq!(respawn_window_micros(1), 1_000_000);
        assert_eq!(respawn_window_micros(180), RESPAWN_WINDOW_MICROS);
    }

    #[test]
    fn only_a_zero_base_leaves_a_depleted_chest_gone() {
        for instance in [0, 7] {
            assert_eq!(depletion_delay(go_type::CHEST, instance, 600, 540), 540);
            assert_eq!(depletion_delay(go_type::CHEST, instance, 0, 0), 0);
            for scaled in [adjusted_respawn(1, 90, 0), adjusted_respawn(1, 100, 5000)] {
                assert_eq!(scaled, 0);
                assert_eq!(depletion_delay(go_type::CHEST, instance, 1, scaled), 1);
            }
        }
    }

    #[test]
    fn a_spent_fishing_hole_still_respawns_only_in_the_world() {
        assert_eq!(depletion_delay(go_type::FISHING_HOLE, 0, 600, 540), 540);
        assert_eq!(depletion_delay(go_type::FISHING_HOLE, 7, 600, 540), 0);
    }

    #[test]
    fn a_closed_chest_without_a_timer_is_ready_and_a_rolled_one_is_opened_until_it_despawns() {
        assert_eq!(chest_phase(0, 0, false), ChestPhase::Ready);
        assert_eq!(chest_phase(1, 900_001_000, false), ChestPhase::Opened);
        assert_eq!(chest_phase(0, 300_001_000, false), ChestPhase::Opened);
        assert_eq!(chest_phase(1, 0, false), ChestPhase::Opened);
        assert_eq!(chest_phase(1, 600_001_000, true), ChestPhase::Despawned);
        assert_eq!(chest_phase(1, 0, true), ChestPhase::Despawned);
    }

    #[test]
    fn random_respawn_rolls_before_scaling_above_realm_population() {
        assert_eq!(adjusted_respawn(101, 90, 2500), 90);
        assert_eq!(adjusted_respawn(101, 110, 0), 111);
        assert_eq!(adjusted_respawn(101, 110, 5000), 55);
        assert_eq!(adjusted_respawn(101, 100, 2501), 100);
    }

    #[test]
    fn a_spawn_without_its_own_range_takes_its_template_respawn_time() {
        assert_eq!(spawn_respawn_secs(0, 0, 600, 12_345), 600);
        assert_eq!(spawn_respawn_secs(0, 0, 0, 12_345), 0);
    }

    #[test]
    fn a_spawn_draws_its_respawn_time_from_its_own_range_inclusive() {
        assert_eq!(spawn_respawn_secs(300, 600, 7_200, 0), 300);
        assert_eq!(spawn_respawn_secs(300, 600, 7_200, 300), 600);
        assert_eq!(spawn_respawn_secs(300, 600, 7_200, 301), 300);
        assert_eq!(spawn_respawn_secs(120, 120, 7_200, u32::MAX), 120);
    }

    #[test]
    fn a_spawn_range_never_draws_zero_or_beyond_its_maximum() {
        assert_eq!(spawn_respawn_secs(0, 60, 7_200, 0), 1);
        assert_eq!(spawn_respawn_secs(900, 60, 7_200, 5), 60);
        assert_eq!(spawn_respawn_secs(1, u32::MAX, 0, u32::MAX - 1), u32::MAX);
    }

    #[test]
    fn pool_member_map_is_live_admits_everything_before_any_real_import() {
        let none_imported: HashSet<u32> = HashSet::new();
        assert!(
            pool_member_map_is_live(0, &none_imported),
            "map 0 admitted pre-import"
        );
        assert!(
            pool_member_map_is_live(1, &none_imported),
            "map 1 admitted pre-import"
        );
        assert!(
            pool_member_map_is_live(36, &none_imported),
            "any map admitted pre-import"
        );
    }

    #[test]
    fn pool_member_map_is_live_gates_by_map_once_something_is_really_imported() {
        let map_1_imported: HashSet<u32> = [1].into_iter().collect();
        assert!(
            pool_member_map_is_live(1, &map_1_imported),
            "the imported map itself stays live"
        );
        assert!(
            !pool_member_map_is_live(0, &map_1_imported),
            "init's map-0 fixture is foreign now"
        );
        assert!(
            !pool_member_map_is_live(36, &map_1_imported),
            "any other foreign map is refused too"
        );
        let multi_map: HashSet<u32> = [0, 36].into_iter().collect();
        assert!(pool_member_map_is_live(0, &multi_map));
        assert!(pool_member_map_is_live(36, &multi_map));
        assert!(!pool_member_map_is_live(1, &multi_map));
    }

    #[test]
    fn eligible_pool_candidates_applies_weight_map_and_already_active_together() {
        fn member(point_id: u64, map_id: u32, weight: u32) -> GameObjectPoolMember {
            GameObjectPoolMember {
                point_id,
                pool_id: 2,
                template_entry: 1731,
                map_id,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
                weight,
                rotation_0: 0.0,
                rotation_1: 0.0,
                rotation_2: 0.0,
                rotation_3: 0.0,
                animation_progress: 100,
                respawn_min_secs: 0,
                respawn_max_secs: 0,
                spawn_flags: 0,
            }
        }
        let live_map: HashSet<u32> = [1].into_iter().collect();
        let members = vec![
            member(1, 1, 5),
            member(2, 1, 0),
            member(3, 0, 5),
            member(4, 1, 5),
        ];
        let active_points: HashSet<u64> = [4].into_iter().collect();
        let out = eligible_pool_candidates(&members, &active_points, |map_id| {
            pool_member_map_is_live(map_id, &live_map)
        });
        let ids: Vec<u64> = out.iter().map(|m| m.point_id).collect();
        assert_eq!(
            ids,
            vec![1],
            "only the live-map, weighted, inactive member survives all three gates"
        );
    }

    #[test]
    fn weighted_pick_lands_each_roll_in_its_cumulative_band() {
        let w = [20u32, 20, 20, 20, 20, 2];
        assert_eq!(weighted_pick(&w, 0), Some(0));
        assert_eq!(weighted_pick(&w, 19), Some(0));
        assert_eq!(weighted_pick(&w, 20), Some(1));
        assert_eq!(weighted_pick(&w, 99), Some(4));
        assert_eq!(weighted_pick(&w, 100), Some(5));
        assert_eq!(weighted_pick(&w, 101), Some(5));
        let w0 = [10u32, 0, 10];
        assert_eq!(weighted_pick(&w0, 9), Some(0));
        assert_eq!(weighted_pick(&w0, 10), Some(2));
        assert_eq!(weighted_pick(&[5u32, 5], 10), None);
    }

    #[test]
    fn pool_point_guid_tagged_namespace_is_disjoint_from_standalone() {
        for point_id in [1u64, 2, 3, 4, 42, 9999] {
            let guid = pool_point_guid(point_id);
            assert!(is_gameobject_guid(guid));
            assert_ne!(guid & POOL_TAG, 0, "tagged as a pool point");
            assert_eq!(
                pool_point_id_of(guid),
                Some(point_id),
                "round-trips to point_id"
            );
        }
        for standalone in [3, 4, 50102, 1234].map(gameobject_guid) {
            assert_eq!(
                pool_point_id_of(standalone),
                None,
                "standalone GO is not a pool point"
            );
            assert_ne!(
                standalone,
                pool_point_guid(standalone & 0x7FFF_FFFF_FFFF),
                "disjoint from pooled"
            );
        }
    }

    #[test]
    fn gather_deplete_routes_pooled_to_its_pool_and_standalone_to_in_place() {
        let pooled = pool_point_guid(1_000_000);
        assert_eq!(
            pool_point_id_of(pooled),
            Some(1_000_000),
            "pooled point → its pool rolls the replacement"
        );
        let standalone = gameobject_guid(50102);
        assert_eq!(
            pool_point_id_of(standalone),
            None,
            "standalone gather node → in-place respawn timer"
        );
        assert_eq!(
            respawn_window_micros(300),
            300_000_000,
            "standalone vein arms its 300s window"
        );
        assert_eq!(
            respawn_window_micros(0),
            RESPAWN_WINDOW_MICROS,
            "default node keeps the 3-min fallback"
        );
    }

    #[test]
    fn tier_variety_weighted_reroll_is_eightyfive_fifteen_and_repeats_the_common_tier() {
        let w = [85u32, 15];
        assert_eq!(weighted_pick(&w, 0), Some(0), "low roll → Copper");
        assert_eq!(
            weighted_pick(&w, 84),
            Some(0),
            "band end (half-open) → still Copper"
        );
        assert_eq!(weighted_pick(&w, 85), Some(1), "the Tin band starts at 85");
        assert_eq!(
            weighted_pick(&w, 99),
            Some(1),
            "…and ends at 99 → 15/100 rolls hit Tin"
        );
        let copper = (0..100u32)
            .filter(|&r| weighted_pick(&w, r) == Some(0))
            .count();
        let tin = (0..100u32)
            .filter(|&r| weighted_pick(&w, r) == Some(1))
            .count();
        assert_eq!(
            (copper, tin),
            (85, 15),
            "the band split IS the weight split (no flip, repeats allowed)"
        );
        let coords = [(-9620.11f32, -46.3336f32, 47.3641f32); 2];
        for roll in [0u32, 50, 84, 85, 99] {
            let idx = weighted_pick(&w, roll).unwrap();
            assert_eq!(
                coords[idx], coords[0],
                "a rolled tier spawns at the SAME co-located coord (no wander)"
            );
        }
    }

    #[test]
    fn tier_variety_skill_gate_blocks_a_rolled_tin_for_a_low_char() {
        let (copper_req, tin_req) = (1u32, 65u32);
        assert!(
            can_gather(50, copper_req).is_ok(),
            "a rolled Copper is always tappable"
        );
        assert_eq!(
            can_gather(50, tin_req).unwrap_err(),
            "your skill is too low to gather this node",
            "a rolled Tin teases a low char until Mining 65"
        );
        assert!(
            can_gather(65, tin_req).is_ok(),
            "Mining 65 unlocks the rolled Tin"
        );
        assert_eq!(
            can_gather(0, copper_req).unwrap_err(),
            "you have not learned this gathering skill"
        );
    }

    #[test]
    fn go_copy_band_is_disjoint_from_pool_static_and_debug_namespaces() {
        let copy_guid = gameobject_guid(GO_COPY_BAND | 1);
        const { assert!(DUEL_FLAG_BAND < GO_COPY_BAND && GO_COPY_BAND < POOL_TAG) };
        assert_eq!(pool_point_id_of(copy_guid), None);
        const { assert!(GO_COPY_BAND > 0xFF_FFFF) };
        assert_ne!(copy_guid, pool_point_guid(1));
    }

    #[test]
    fn a_pool_members_instance_copy_guid_is_disjoint_from_points_and_plain_copies() {
        let pool_copy = pool_copy_guid(7);
        assert_eq!(pool_copy_id_of(pool_copy), Some(7));
        assert_eq!(pool_point_id_of(pool_copy), None);
        assert_eq!(pool_copy_id_of(pool_point_guid(7)), None);
        assert_eq!(pool_copy_id_of(gameobject_guid(GO_COPY_BAND | 7)), None);
        assert_ne!(pool_copy, gameobject_guid(GO_COPY_BAND | 7));
    }

    #[test]
    fn an_open_world_point_never_reaches_the_instance_copy_band() {
        let point = lyracore_shared::guid::imported_gameobject_point_id(3_998_642);
        assert_eq!(placement_spawn_id(pool_point_guid(point)), Some(3_998_642));
        assert_eq!(placement_spawn_id(gameobject_guid(42)), Some(42));
        for unrelated in [
            pool_point_guid(42),
            pool_point_guid(1 << 40),
            pool_point_guid(point | (1 << 39)),
            gameobject_guid(point),
            pool_copy_guid(42),
        ] {
            assert_eq!(placement_spawn_id(unrelated), None);
        }
        assert_eq!(pool_point_id_of(pool_point_guid(point)), Some(point));
        assert_eq!(pool_point_guid(point) & GO_COPY_BAND, 0);
    }

    #[test]
    fn a_banded_guid_gives_back_its_local_id_and_no_other_band_does() {
        let character_guid = 3 * crate::auth::GUID_RANGE_SIZE + 17;
        let guid = banded_object_guid(HUNTER_TRAP_BAND, character_guid, 42).unwrap();
        assert_eq!(banded_local_id(HUNTER_TRAP_BAND, guid), Some(42));
        let ritual = banded_object_guid(RITUAL_BAND, character_guid, 42).unwrap();
        assert_eq!(banded_local_id(HUNTER_TRAP_BAND, ritual), None);
        assert_eq!(banded_local_id(HUNTER_TRAP_BAND, gameobject_guid(42)), None);
        let unit = lyracore_shared::guid::compose(lyracore_shared::guid::UNIT, HUNTER_TRAP_BAND);
        assert_eq!(banded_local_id(HUNTER_TRAP_BAND, unit), None);
    }
}
