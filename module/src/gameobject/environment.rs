//! GameObject::Update, GO_READY. Search from players so idle maps cost no trap scans.
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use super::wide::NEAR_RADIUS;
use super::*;
use crate::aoi::objects::{in_cell, Spot};
use crate::compact::special;
use crate::outside_writes::{Derived, Watched};
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};
use rustc_hash::FxHashMap;

const OBJECT_RADIUS: f32 = 0.388_888_9;

// GameObject::Update chooses the hostile-unit search only for charged
// traps with a unit owner in this map. A summon can be ownerless too.
fn environmental(has_owner: bool, charges: u32) -> bool {
    !has_owner || charges == 0
}

// Sapphiron and Dire Maul have dedicated searches. The repaired guard
// trap is a player-owned summon, so both search paths must defer to them.
fn dedicated(map: u32, entry: u32) -> bool {
    matches!((map, entry), (533, 181356) | (429, 179512))
}

fn in_range(delta: [f32; 3], radius: i32, padding: f32) -> bool {
    within_radius(delta, radius as f32, padding)
}

fn within_radius(delta: [f32; 3], radius: f32, padding: f32) -> bool {
    radius > 0.0 && delta.iter().map(|d| d * d).sum::<f32>() < (radius + padding).powi(2)
}

// GO_READY skips the entire cooldown second (time_t comparison >=).
// Direct GameObject::Use instead permits activation at the deadline.
fn cooling_down(ready_micros: i64, now_secs: u64) -> bool {
    ready_micros.max(0) as u64 / 1_000_000 >= now_secs
}

fn admits(name: &str, proximity: bool, carries: impl FnOnce(u32) -> bool) -> bool {
    match name {
        "go_arathi_cannon_fire" => false,
        "" => true,
        "go_transpolyporter" => carries(9173),
        // Named traps with special targeting are handled before this check.
        _ => !proximity,
    }
}

fn mine_layer(entry: u32) -> Option<u32> {
    match entry {
        179324 => Some(13357),
        179325 => Some(13356),
        _ => None,
    }
}

pub(super) fn alterac_mine(entry: u32) -> bool {
    mine_layer(entry).is_some()
}

pub(super) fn mine_delay(ctx: &ReducerContext, object: &GameObject) -> Option<u32> {
    use crate::game_creature_spawn;
    use spacetimedb::rand::Rng;

    let layer = mine_layer(object.template_entry)?;
    if object.map_id != 30 || object.instance_id == 0 || !object.despawned {
        return None;
    }
    let spawn = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((layer, 30u32))
        .find(|spawn| spawn.instance_id == object.instance_id)?;
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(spawn.guid)
        .is_some_and(|u| !u.dead)
    {
        return None;
    }
    let seconds = configured_delay(ctx, object, 180).max(2);
    Some(ctx.rng().gen_range(seconds / 2..=seconds))
}

// go_av_landmineAI::OnUse vetoes a friendly activation before spending the object.
fn mine_on_use(hostile: bool, despawn: impl FnOnce(), cast: impl FnOnce()) {
    if hostile {
        despawn();
        cast();
    }
}

pub(super) fn trigger_mine(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    guid: u64,
    faction: u32,
    activate: impl FnOnce(),
) {
    mine_on_use(
        crate::faction::is_hostile(ctx, faction, user.faction_template),
        || {
            if let Some(mine) = ctx.db.game_gameobject().guid().find(guid) {
                despawn_placement(ctx, mine);
            }
        },
        activate,
    );
}

pub(super) fn allowed(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    entry: u32,
    proximity: bool,
) -> bool {
    let settings = ctx.db.game_gameobject_script_start().entry().find(entry);
    admits(
        settings.as_ref().map_or("", |s| s.script_name.as_str()),
        proximity,
        |item| user.is_player() && crate::items::item_count(ctx, user.guid, item) > 0,
    )
}

fn owned_radius(entry: u32, radius: i32, charges: u32) -> Option<f32> {
    (charges != 0 && radius > 0).then(|| proximity_radius(entry, radius))
}

// GameObject::Update applies the radius overrides before choosing a
// player-only search or a charged owner's hostile-unit search.
fn proximity_radius(entry: u32, radius: i32) -> f32 {
    match entry {
        _ if radius <= 0 => 0.0,
        2561 | 164638 | 164639 | 164839 | 164872..=164877 | 164879 | 164880 => 2.5,
        _ => radius as f32,
    }
}

// GO_NOT_READY belongs to one loaded lifetime. No row means ready, including
// placements already resident at publish. Their existing timers stay intact.
#[table(
    accessor = game_trap_arming,
    index(accessor = by_scope_x, btree(columns = [map_id, instance_id, cell_x])),
    index(accessor = by_active, btree(columns = [active]))
)]
pub struct TrapArming {
    #[primary_key]
    pub go_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub cell_x: i32,
    pub cell_y: i32,
    pub delay_secs: u32,
    // Check for a static activation center on the next pass only.
    pub active: bool,
}
crate::outside_table_catalog!(game_trap_arming);

// Cell::CalculateCellArea uses GridDefines' 16 cells per ADT, not AOI buckets.
fn activation_cell(at: f32) -> i32 {
    use lyracore_shared::terrain::CELL_SIZE;
    (((f64::from(at) - f64::from(CELL_SIZE / 2.0)) / f64::from(CELL_SIZE) + 512.5) as i32)
        .clamp(0, 1023)
}

pub(super) fn active_spawn(object: &GameObject) -> bool {
    object.spawn_flags & lyracore_shared::constants::creature_spawn_flags::ACTIVE != 0
}

pub(super) fn placement_loaded(ctx: &ReducerContext, object: &GameObject) {
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    {
        loaded(ctx, object, template.type_id);
    }
}

pub(super) fn loaded(ctx: &ReducerContext, object: &GameObject, kind: u8) {
    // Map::Add registers active GameObjects too. Wake just the pending traps
    // in their update cells. Recheck presence on Update in case of removal.
    if active_spawn(object) {
        visit_pending(
            ctx,
            object.map_id,
            object.instance_id,
            object.x,
            object.y,
            |mut row| {
                if !row.active {
                    row.active = true;
                    ctx.db.game_trap_arming().go_guid().update(row);
                }
            },
        );
    }
    if kind != go_type::TRAP {
        return;
    }
    // Hunter traps already have an independent arming clock.
    if banded_local_id(HUNTER_TRAP_BAND, object.guid).is_some() {
        return;
    }
    let Some(delay) = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(object.template_entry)
        .and_then(|query| query.data.get(7).copied())
        .filter(|&delay| delay > 0)
    else {
        return;
    };
    let pending = ctx.db.game_trap_arming();
    if pending.go_guid().find(object.guid).is_some()
        || ctx
            .db
            .game_gameobject_trap_cooldown()
            .go_guid()
            .find(object.guid)
            .is_some()
    {
        return;
    }
    let mut row = TrapArming {
        go_guid: object.guid,
        map_id: object.map_id,
        instance_id: object.instance_id,
        cell_x: activation_cell(object.x),
        cell_y: activation_cell(object.y),
        delay_secs: delay as u32,
        active: active_spawn(object),
    };
    if !row.active {
        row.active = active_placement_near(ctx, &row, object);
    }
    pending.insert(row);
}

pub(super) fn cancel_arming(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_trap_arming().go_guid().delete(guid);
}

pub(super) fn forget_trap(ctx: &ReducerContext, object: &GameObject) {
    // Unload may follow removal of the template during a World refresh.
    cancel_arming(ctx, object.guid);
    ctx.db
        .game_gameobject_trap_cooldown()
        .go_guid()
        .delete(object.guid);
}

fn visit_pending(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    x: f32,
    y: f32,
    visit: impl Fn(TrapArming),
) {
    let radius = crate::combat::grid_activation_distance(map);
    let cells = |v: f32| activation_cell(v - radius)..=activation_cell(v + radius);
    let (xs, ys) = (cells(x), cells(y));
    if !any_pending(ctx, (map, instance), &xs, &ys) {
        return;
    }
    let pending = ctx.db.game_trap_arming();
    for row in pending.by_scope_x().filter((map, instance, xs)) {
        if ys.contains(&row.cell_y) {
            visit(row);
        }
    }
}

/// Every pass asks this around each player, and few traps wait. `true` where the table has no revision.
fn any_pending(
    ctx: &ReducerContext,
    (map, instance): (u32, u64),
    xs: &RangeInclusive<i32>,
    ys: &RangeInclusive<i32>,
) -> bool {
    type Cells = BTreeSet<(u32, u64, i32, i32)>;
    thread_local! {
        static HELD: RefCell<Derived<Option<Cells>>> = RefCell::default();
    }
    let pending = ctx.db.game_trap_arming();
    let Some(revision) = pending.revision() else {
        return true;
    };
    let cell = |row: TrapArming| (row.map_id, row.instance_id, row.cell_x, row.cell_y);
    let read = || pending.iter().map(cell).collect();
    HELD.with_borrow_mut(|held| {
        let cells = held.at(Some(revision)).get_or_insert_with(read);
        crate::pass::audit("the cells of pending traps", || cells.clone(), read);
        let at = |x: &i32, y: &i32| (map, instance, *x, *y);
        cells
            .range(at(xs.start(), ys.start())..=at(xs.end(), ys.end()))
            .any(|cell| ys.contains(&cell.3))
    })
}

fn arm(ctx: &ReducerContext, row: TrapArming) {
    if !ctx.db.game_trap_arming().go_guid().delete(row.go_guid) {
        return;
    }
    if let Some(object) = ctx.db.game_gameobject().guid().find(row.go_guid) {
        start_use_cooldown(ctx, &object, row.delay_secs);
    }
}

// A placement may predate the trap. Probe the existing AOI index once at
// load, not every tick. Allow one activation cell for boundary rounding.
fn active_placement_near(ctx: &ReducerContext, row: &TrapArming, trap: &GameObject) -> bool {
    let radius = crate::combat::grid_activation_distance(row.map_id);
    let cells = |v: f32| activation_cell(v - radius)..=activation_cell(v + radius);
    active_placement_in(
        ctx,
        row.map_id,
        row.instance_id,
        (trap.x, trap.y),
        radius + lyracore_shared::terrain::CELL_SIZE,
        |x, y| cells(x).contains(&row.cell_x) && cells(y).contains(&row.cell_y),
    )
}

// Map::ActiveObjectsNearGrid includes active GameObjects. Query only the
// scoped AOI strips and check residency live, including scripted unloads.
pub(crate) fn active_placement_in(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    center: (f32, f32),
    radius: f32,
    covers: impl Fn(f32, f32) -> bool,
) -> bool {
    let (x0, x1, y0, y1) = covering_cell_box(center.0, center.1, radius);
    let objects = ctx.db.game_gameobject();
    (x0..=x1).any(|x| {
        let strip = grid_cell_id(x, y0.max(0))..=grid_cell_id(x, y1.max(0));
        objects
            .by_cell()
            .filter((map, instance, strip))
            .any(|go| active_spawn(&go) && covers(go.x, go.y) && resident_placement(ctx, &go))
    })
}

// Map::UpdateCellsAroundObject visits the union of active cells. Consume
// each pending row once, even when the trap is not currently visible.
fn advance_arming(ctx: &ReducerContext) {
    use crate::game_creature_ai_state;
    let pending = ctx.db.game_trap_arming();
    if pending.count() == 0 {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let players = entities.by_entry().filter(0u32).filter(|e| e.is_player());
    let states = ctx.db.game_creature_ai_state();
    let active = states
        .by_active_object()
        .filter(&true)
        .filter_map(|state| entities.guid().find(state.creature_guid));
    for entity in players.chain(active) {
        let at = crate::world::position(ctx, &entity);
        visit_pending(ctx, entity.map_id, entity.instance_id, at.x, at.y, |row| {
            arm(ctx, row)
        });
    }
    for mut row in pending.by_active().filter(&true) {
        let Some(trap) = ctx.db.game_gameobject().guid().find(row.go_guid) else {
            cancel_arming(ctx, row.go_guid);
            continue;
        };
        if active_spawn(&trap) || active_placement_near(ctx, &row, &trap) {
            cancel_arming(ctx, row.go_guid);
            start_use_cooldown(ctx, &trap, row.delay_secs);
        } else {
            row.active = false;
            pending.go_guid().update(row);
        }
    }
}

pub(super) fn awaiting_update(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db.game_trap_arming().go_guid().find(guid).is_some()
}

fn ready(ctx: &ReducerContext, guid: u64, now_secs: u64) -> bool {
    !awaiting_update(ctx, guid)
        && !script::deactivating(ctx, guid)
        && !ctx
            .db
            .game_gameobject_trap_cooldown()
            .go_guid()
            .find(guid)
            .is_some_and(|timer| {
                cooling_down(timer.ready_at.to_micros_since_unix_epoch(), now_secs)
            })
}

fn mine_veto(name: &str, hostile: impl FnOnce() -> bool) -> Option<bool> {
    (name == "go_av_landmine").then(|| !hostile())
}

#[derive(Default)]
struct TrapSearch {
    visited: HashSet<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProximityTrap {
    settings: GameObjectTrap,
    radius: i32,
    charges: u32,
    faction: u32,
    custom_anim: bool,
}

/// The proximity traps of a cell in the order of the index.
type Traps = Rc<[Spot]>;

/// Held between calls.
#[derive(Default)]
struct CellTraps {
    watched: Watched,
    cells: Derived<FxHashMap<(u32, u64, i64), Traps>>,
}

thread_local! {
    static CELL_TRAPS: RefCell<CellTraps> = RefCell::default();
}

fn object_written(before: Option<&GameObject>, after: Option<&GameObject>) {
    CELL_TRAPS.with_borrow_mut(|held| {
        // An undone call names no row.
        if before.is_none() && after.is_none() {
            return held.cells = Derived::default();
        }
        for object in before.into_iter().chain(after) {
            let place = (object.map_id, object.instance_id, object.cell);
            held.cells.held().remove(&place);
        }
    });
}

/// `None` where the Module cannot know of every write.
fn traps_in(ctx: &ReducerContext, map: u32, instance: u64, cell: i64) -> Option<Traps> {
    let find = || -> Traps {
        in_cell(ctx, map, instance, cell)
            .filter(|spot| proximity_trap(ctx, spot.entry).is_some())
            .collect()
    };
    let db = &ctx.db;
    let revisions = [
        db.game_gameobject_template().revision(),
        db.game_gameobject_query().revision(),
        db.game_gameobject_trap().revision(),
    ];
    let held = CELL_TRAPS.with_borrow_mut(|held| {
        let objects = db.game_gameobject();
        if held.watched.register(|| objects.on_write(object_written)) {
            held.cells = Derived::default();
        }
        if !held.watched.holds() {
            return None;
        }
        let cells = held.cells.at(revisions.into_iter().sum());
        let traps = cells.entry((map, instance, cell)).or_insert_with(find);
        Some(traps.clone())
    })?;
    crate::pass::audit("the traps of a cell", || held.clone(), find);
    Some(held)
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    CELL_TRAPS.with_borrow_mut(|held| held.cells = Derived::default());
}

/// Whether the template is a trap, held between calls: every move asks it for the objects around.
fn is_trap(ctx: &ReducerContext, entry: u32) -> bool {
    thread_local! {
        static TRAPS: RefCell<Derived<FxHashMap<u32, bool>>> = RefCell::default();
    }
    let templates = ctx.db.game_gameobject_template();
    let load = || {
        let template = templates.entry().find_shared(entry);
        template.is_some_and(|template| template.type_id == go_type::TRAP)
    };
    let held = TRAPS.with_borrow_mut(|traps| {
        let traps = traps.at(templates.revision());
        *traps.entry(entry).or_insert_with(load)
    });
    crate::pass::audit("trap template", || held, load);
    held
}

fn proximity_trap(ctx: &ReducerContext, entry: u32) -> Option<ProximityTrap> {
    if !is_trap(ctx, entry) {
        return None;
    }
    let templates = ctx.db.game_gameobject_template();
    let template = templates.entry().find_shared(entry)?;
    let query = ctx.db.game_gameobject_query().entry().find(entry)?;
    let settings = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(entry)
        .or_else(|| trap_without_spell(&query))?;
    Some(ProximityTrap {
        settings,
        radius: *query.data.get(2)?,
        charges: query.data.get(4).copied().unwrap_or(0).max(0) as u32,
        faction: query.faction,
        custom_anim: template.data1 & go_activation::CUSTOM_ANIM != 0,
    })
}

fn activate(
    ctx: &ReducerContext,
    object: GameObject,
    data: &ProximityTrap,
    owner: Option<&crate::WorldEntity>,
    target: &crate::WorldEntity,
) {
    let trap = &data.settings;
    if alterac_mine(object.template_entry) && owner.is_none() {
        trigger_mine(ctx, target, object.guid, data.faction, || {
            start_use_cooldown(ctx, &object, trap_cooldown_secs(trap.cooldown_secs));
            if trap.spell_id != 0 {
                casting::trap(ctx, target, &object, trap.spell_id);
            }
        });
        return;
    }
    let settings = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(object.template_entry);
    let name = settings.as_ref().map_or("", |s| s.script_name.as_str());
    let mine = mine_veto(name, || match owner {
        Some(unit) => crate::combat::is_hostile_target(ctx, unit, target),
        None => crate::reputation::trap_is_hostile(ctx, data.faction, target),
    });
    if mine.unwrap_or_else(|| {
        !admits(name, true, |item| {
            target.is_player() && crate::items::item_count(ctx, target.guid, item) > 0
        })
    }) {
        return;
    }
    start_use_cooldown(ctx, &object, trap_cooldown_secs(trap.cooldown_secs));
    if object.map_id == 249 && object.template_entry == 176511 && trap.spell_id == 17647 {
        crate::spell::cast::object::hatch(ctx, &object, target.guid);
    } else if trap.spell_id != 0 && casting::trap(ctx, target, &object, trap.spell_id) {
        return;
    }
    // Proximity activation sends the same display animation as direct
    // use, after the cast and before charge exhaustion hides the trap.
    if data.custom_anim {
        crate::native::object::custom_anim(ctx, object.guid, 0);
    }
    if mine.is_some() || spend_use(ctx, object.guid, data.charges) {
        deactivate_from_script(ctx, object, 0);
    }
}

// A charged summon can spring on an NPC even when no player is nearby.
fn owned_traps(ctx: &ReducerContext, now_secs: u64, search: &mut TrapSearch) {
    use super::script::game_script_object;
    for row in ctx.db.game_script_object().iter() {
        if row.owner_guid == 0 || is_gameobject_guid(row.owner_guid) {
            continue;
        }
        let Some(object) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(row.guid)
            .filter(|o| !o.despawned && !dedicated(o.map_id, o.template_entry))
        else {
            continue;
        };
        let entry = object.template_entry;
        let Some(data) = proximity_trap(ctx, entry) else {
            continue;
        };
        let Some(radius) = owned_radius(entry, data.radius, data.charges) else {
            continue;
        };
        let Some(owner) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.owner_guid)
            .filter(|u| crate::helpers::in_same_partition(u, object.map_id, object.instance_id))
        else {
            continue;
        };
        search.visited.insert(object.guid);
        if ready(ctx, object.guid, now_secs) {
            if let Some(target) =
                crate::hunter_trap::nearest_enemy(ctx, &owner, &object, radius, false)
            {
                activate(ctx, object, &data, Some(&owner), &target);
            }
        }
    }
}

pub(super) fn advance(ctx: &ReducerContext) -> usize {
    advance_arming(ctx);
    crate::creatures::dire_maul_reactions::fixed_traps(ctx);
    let mut traps = TrapSearch::default();
    let now_secs = crate::time::now_secs(ctx);
    owned_traps(ctx, now_secs, &mut traps);
    // A trap takes the first player in its reach.
    let mut players: Vec<_> = ctx
        .db
        .game_native_player()
        .iter()
        .shared()
        .filter(|session| session.teleport.is_none())
        .map(|session| session.character_guid)
        .collect();
    players.sort_unstable();
    for guid in players {
        let Some(player) = crate::pass::unit(ctx, guid) else {
            continue;
        };
        if player.dead {
            continue;
        }
        // go_sapphiron_birth has its own encounter state and summon timer.
        crate::encounter::dungeons::naxxramas::frostwyrm_lair::approach(ctx, &player);
        search(ctx, &player, now_secs, &mut traps, false);
    }
    traps.visited.len()
}

// Keep only players near a ready trap on the fast clock. The normal
// environment pass still covers stationary players and expired cooldowns.
#[table(accessor = game_trap_approach, name = "volatile_game_trap_approach")]
pub struct TrapApproach {
    #[primary_key]
    pub guid: u64,
}
crate::outside_table_catalog!(game_trap_approach);

// A queued proximity check belongs to this map, even if the player transfers.
crate::character_owned!(delete, fn sweep_delete_game_trap_approach(ctx, character_guid) {
    ctx.db.game_trap_approach().guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_trap_approach());

pub(crate) fn approach(ctx: &ReducerContext, player: &crate::WorldEntity) -> bool {
    let pending = ctx.db.game_trap_approach();
    if pending.guid().find(player.guid).is_some() {
        return true;
    }
    let near = is_near_trap(ctx, player);
    if near {
        pending.insert(TrapApproach { guid: player.guid });
    }
    near
}

fn is_near_trap(ctx: &ReducerContext, player: &crate::WorldEntity) -> bool {
    let now_secs = crate::time::now_secs(ctx);
    search(ctx, player, now_secs, &mut TrapSearch::default(), true)
}

/// What [`approach`] would return, without its write.
pub(crate) fn approaches(ctx: &ReducerContext, player: &crate::WorldEntity) -> bool {
    let pending = special::ask(ctx, player.guid, special::TRAP, || {
        ctx.db.game_trap_approach().guid().find(player.guid)
    });
    pending.is_some() || is_near_trap(ctx, player)
}

pub(super) fn check_approaches(ctx: &ReducerContext) {
    let pending = ctx.db.game_trap_approach();
    let mut traps = TrapSearch::default();
    let mut players: Vec<_> = pending.iter().map(|row| row.guid).collect();
    players.sort_unstable();
    for guid in players {
        pending.guid().delete(guid);
        let Some(session) = crate::native::world_session(ctx, guid) else {
            continue;
        };
        let Ok(player) = crate::helpers::live_entity(ctx, guid) else {
            continue;
        };
        if !player.dead && session.teleport.is_none() {
            search(ctx, &player, crate::time::now_secs(ctx), &mut traps, false);
        }
    }
}

fn search(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    now_secs: u64,
    search: &mut TrapSearch,
    probing: bool,
) -> bool {
    let guid = player.guid;
    let at = crate::world::position(ctx, player);
    let padding = OBJECT_RADIUS + crate::combat::reach::bounding_radius(ctx, player);
    let (x0, x1, y0, y1) = covering_cell_box(at.x, at.y, NEAR_RADIUS as f32 + padding);
    let near = (x0..=x1)
        .flat_map(|x| (y0..=y1).map(move |y| grid_cell_id(x, y)))
        .flat_map(|cell| {
            // An activation may change other objects, so read each cell when its turn comes.
            let mut close: Vec<GameObject> = Vec::new();
            let (map, instance) = (player.map_id, player.instance_id);
            let consider = |spot: Spot| {
                let delta = [at.x - spot.x, at.y - spot.y, at.z - spot.z];
                if !spot.despawned
                    && in_range(delta, NEAR_RADIUS, padding)
                    && proximity_trap(ctx, spot.entry).is_some()
                {
                    close.extend(ctx.db.game_gameobject().guid().find(spot.guid));
                }
            };
            match traps_in(ctx, map, instance, cell) {
                Some(traps) => traps.iter().copied().for_each(consider),
                None => in_cell(ctx, map, instance, cell).for_each(consider),
            }
            close
        });
    let far = wide::candidates(ctx, player, at.x, at.y, padding);
    for (object, nearby) in near.map(|go| (go, true)).chain(far.map(|go| (go, false))) {
        if object.despawned
            || dedicated(object.map_id, object.template_entry)
            || banded_local_id(HUNTER_TRAP_BAND, object.guid).is_some()
            || search.visited.contains(&object.guid)
        {
            continue;
        }
        let delta = [at.x - object.x, at.y - object.y, at.z - object.z];
        // The two candidate sets overlap. A wide trap inside the ordinary
        // sphere is processed there, even when the script vetoes use.
        if in_range(delta, NEAR_RADIUS, padding) != nearby {
            continue;
        }
        let entry = object.template_entry;
        let Some(data) = proximity_trap(ctx, entry) else {
            continue;
        };
        let radius = proximity_radius(entry, data.radius);
        if !within_radius(delta, radius, padding) || !ready(ctx, object.guid, now_secs) {
            continue;
        }
        let creator = script::creator(ctx, object.guid);
        let owner = (creator != 0)
            .then(|| ctx.db.game_world_entity().guid().find(creator))
            .flatten()
            .filter(|u| crate::helpers::in_same_partition(u, object.map_id, object.instance_id));
        // Fast movement probes run independently of the owned-trap pass.
        if !environmental(owner.is_some(), data.charges) {
            continue;
        }
        if probing {
            return true;
        }
        // PlayerSearcher selects a player before AI::OnUse can veto the cast.
        search.visited.insert(object.guid);
        activate(ctx, object, &data, owner.as_ref(), player);
        // A teleport or lethal spell invalidates the original search position.
        if crate::native::is_world_porting(ctx, guid)
            || crate::helpers::live_entity(ctx, guid)
                .ok()
                .is_none_or(|unit| {
                    unit.dead
                        || unit.map_id != player.map_id
                        || unit.instance_id != player.instance_id
                        || crate::world::position(ctx, &unit).dist_sq(&at) > 0.0
                })
        {
            break;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alterac_mines_ignore_friends_and_despawn_before_casting_on_enemies() {
        assert_eq!(mine_layer(179324), Some(13357));
        assert_eq!(mine_layer(179325), Some(13356));
        assert!(!alterac_mine(179326));
        mine_on_use(
            false,
            || panic!("friendly despawn"),
            || panic!("friendly cast"),
        );
        let step = std::cell::Cell::new(0);
        mine_on_use(true, || step.set(1), || assert_eq!(step.replace(2), 1));
        assert_eq!(step.get(), 2);
    }

    #[test]
    fn charged_summons_search_units_and_only_hostile_players_spring_mines() {
        assert_eq!(owned_radius(164638, 3, 1), Some(2.5));
        assert_eq!(owned_radius(179324, 4, 1), Some(4.0));
        assert_eq!(owned_radius(179325, 4, 0), None);
        assert_eq!(mine_veto("go_av_landmine", || false), Some(true));
        assert_eq!(mine_veto("go_av_landmine", || true), Some(false));
        assert_eq!(mine_veto("", || unreachable!()), None);
    }
    #[test]
    fn only_charged_traps_with_an_owner_search_for_hostile_units() {
        assert!(environmental(false, 1));
        assert!(environmental(false, 0));
        assert!(environmental(true, 0));
        assert!(!environmental(true, 1));
        assert!(dedicated(429, 179512));
        assert!(dedicated(533, 181356));
        assert!(!dedicated(249, 176511));
    }

    #[test]
    fn proximity_waits_until_the_second_after_the_cooldown() {
        assert!(cooling_down(3_000_000, 3));
        assert!(cooling_down(3_999_999, 3));
        assert!(!cooling_down(3_999_999, 4));
    }

    #[test]
    fn environmental_traps_check_height_and_skip_zero_radius_links() {
        // Even the largest imported radius translates to one indexed range,
        // never an enumeration of the cells between its endpoints.
        let (x0, x1, y0, y1) = covering_cell_box(0., 0., i32::MAX as f32);
        assert!(x0 < 0 && x1 > 0 && y0 < 0 && y1 > 0);
        assert!(!in_range([20.75, 0., 0.], NEAR_RADIUS, 0.75));
        assert!(in_range([20.75, 0., 0.], i32::MAX, 0.75));
        assert_eq!(proximity_radius(2561, 3), 2.5);
        assert_eq!(proximity_radius(2561, 0), 0.);
        assert!(in_range([0., 0., 2.5], 2, 0.75));
        assert!(!in_range([0., 0., 2.75], 2, 0.75));
        assert!(!in_range([0., 0., 0.], 0, 0.75));
        assert!(!in_range([2., 2., 0.], 2, 0.75));
    }

    #[test]
    fn transpolyporters_require_the_item_and_arathi_cannon_fire_is_disabled() {
        assert!(admits("go_transpolyporter", true, |item| item == 9173));
        assert!(!admits("go_transpolyporter", true, |_| false));
        assert!(!admits("go_arathi_cannon_fire", true, |_| unreachable!()));

        assert!(admits("", true, |_| unreachable!()));
        assert!(!admits("go_transpolyporter", false, |_| false));
        assert!(!admits("go_arathi_cannon_fire", false, |_| unreachable!()));
    }
}
