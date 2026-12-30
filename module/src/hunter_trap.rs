//! vmangos `Spell::EffectSummonObject` and `GameObject::Update` for a Hunter Trap: see
//! docs/schema.md#hunter-traps.

use std::cell::RefCell;

use lyracore_shared::constants::go_type;
use lyracore_shared::constants::player_flags::FFA_PVP;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{A_FLAG, T_TARGET_ENEMY};
use rustc_hash::FxHashMap;
use spacetimedb::{
    log, reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp,
};

use crate::gameobject::{
    game_gameobject, game_gameobject_query, game_gameobject_template, game_gameobject_trap,
    game_gameobject_visibility, GameObject, GameObjectVisibility, HUNTER_TRAP_BAND,
};
use crate::outside_writes::Remembered;
use crate::spell::CastRequest;
use crate::{game_spell, game_spell_effect, game_world_entity, Aura, WorldEntity};

// vmangos runs `GameObject::Update` on its 100 ms map tick.
const PASS_MICROS: i64 = 100_000;
// vmangos `GameObject::Update` overrides the trap radius of every Hunter Trap template to 2.5 yd.
const REACH_YD: f32 = 2.5;
// vmangos DEFAULT_WORLD_OBJECT_SIZE, the trap's bounding radius in `IsWithinDist`.
const OBJECT_SIZE_YD: f32 = 0.388_888_9;
// Module GameObject state 0 is the client's GO_STATE_READY.
const TRAP_READY: u8 = 0;
// vmangos SPELL_AURA_MOD_INVISIBILITY_DETECTION and its Detect Trap misc value 3, an A_FLAG
// effect's p1 and p0: docs/schema.md#flag-auras.
const AURA_MOD_INVISIBILITY_DETECTION: i32 = 19;
const DETECT_TRAP: i32 = 3;

/// The trap a Hunter placed; vmangos `Unit::m_ObjectSlot[0]` holds one per caster.
#[table(accessor = game_hunter_trap, index(accessor = by_owner, btree(columns = [owner_guid])))]
pub struct HunterTrap {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner_guid: u64,
    pub go_guid: u64,
    pub expires_at: Timestamp,
    #[default(0u32)]
    pub creating_spell: u32,
    // 0 is a Hunter trap, 1 a standard, and 255 an unslotted transmitted object.
    #[default(0)]
    pub slot: u8,
    #[default(0u64)]
    pub cooldown_until: u64,
    #[default(0)]
    pub uses: u32,
    #[default(0u32)]
    pub caster_level: u32,
}

#[table(
    accessor = game_hunter_trap_schedule,
    name = "volatile_game_hunter_trap_schedule",
    scheduled(spring_hunter_traps),
)]
pub struct HunterTrapSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_hunter_trap, game_hunter_trap_schedule);

pub(crate) fn is_trap(ctx: &ReducerContext, entry: u32) -> bool {
    ctx.db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .is_some_and(|template| template.type_id == go_type::TRAP)
}

pub(crate) fn place(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &crate::Spell,
    effect: &crate::SpellEffect,
    dest: Option<(f32, f32, f32)>,
    slot: Option<u8>,
) -> Option<u64> {
    use crate::gameobject::game_gameobject_query;
    let spell_id = spell.spell_id;
    let entry = effect.p0 as u32;
    let caster = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .filter(|_| is_trap(ctx, entry))?;
    if let Some(slot) = slot {
        if let Some(earlier) = ctx
            .db
            .game_hunter_trap()
            .by_owner()
            .filter(caster_guid)
            .find(|row| row.slot == slot)
        {
            remove(ctx, &earlier);
        }
    }
    let delay = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(entry)
        .and_then(|row| row.data.get(7).copied())
        .unwrap_or(0)
        .max(0) as u64;
    let traps = ctx.db.game_hunter_trap();
    let mut trap = traps.insert(HunterTrap {
        id: 0,
        owner_guid: caster_guid,
        go_guid: 0,
        expires_at: expiry(ctx, spell_id),
        creating_spell: spell_id,
        caster_level: caster.level,
        slot: slot.unwrap_or(u8::MAX),
        cooldown_until: if delay == 0 {
            0
        } else {
            crate::time::now_secs(ctx) + delay
        },
        uses: 0,
    });
    let Some(go_guid) = crate::gameobject::banded_object_guid(
        HUNTER_TRAP_BAND,
        if caster.is_player() { caster_guid } else { 0 },
        trap.id,
    ) else {
        log::warn!("Hunter Trap {} has no free object guid", trap.id);
        traps.id().delete(trap.id);
        return None;
    };
    let [x, y, z, orientation] = if let Some((x, y, z)) = dest {
        [x, y, z, crate::world::position(ctx, &caster).orientation]
    } else if slot.is_none() && (effect.radius_yd == 0.0 || spell.speed_yps != 0.0) {
        let min = spell.min_range_yd;
        let max = (spell.range_yd as f32).max(min);
        let draw = || ctx.random::<u32>() as f32 / u32::MAX as f32;
        let angle = (max - min)
            / (max + crate::combat::reach::bounding_radius(ctx, &caster)).max(0.01)
            * (draw() - 0.5);
        in_front(ctx, &caster, min + draw() * (max - min), angle)
    } else {
        in_front(ctx, &caster, effect.radius_yd, 0.0)
    };
    let object = GameObject {
        guid: go_guid,
        template_entry: entry,
        map_id: caster.map_id,
        x,
        y,
        z,
        orientation,
        state: TRAP_READY,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: caster.instance_id,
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
    };
    if let Err(error) = object.try_insert(ctx) {
        log::warn!("Hunter Trap {} object did not insert: {error}", trap.id);
        traps.id().delete(trap.id);
        return None;
    }
    trap.go_guid = go_guid;
    traps.id().update(trap);
    if slot.is_some() {
        crate::native::object::spawn_anim(ctx, go_guid);
    }
    arm_pass(ctx);
    Some(go_guid)
}

/// vmangos sets the trap's respawn time to the spell's duration; none leaves it until it fires.
fn expiry(ctx: &ReducerContext, spell_id: u32) -> Timestamp {
    let duration_ms = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .map_or(0, |spell| spell.duration_ms);
    let now = crate::time::now(ctx);
    // DBC duration -1 imports as u32::MAX.
    if duration_ms == 0 || duration_ms == u32::MAX {
        return crate::time::timer_never(ctx);
    }
    now.checked_add(TimeDuration::from_micros(i64::from(duration_ms) * 1_000))
        .unwrap_or(now)
}

/// vmangos `GetFirstCollisionPosition`: `yd` ahead of the caster, short of the first wall, facing
/// the caster's way.
fn in_front(ctx: &ReducerContext, caster: &WorldEntity, yd: f32, angle: f32) -> [f32; 4] {
    let from = crate::world::position(ctx, caster);
    // Unit::UpdateModelData uses two yards when model collision data is absent.
    let height = 2.0 * crate::combat::reach::unit_reach_and_scale(ctx, caster).1;
    let mut result = trap_destination(
        [from.x, from.y, from.z, from.orientation + angle],
        yd,
        height,
        |x, y, z| crate::terrain::walking_z(ctx, caster.map_id, caster.instance_id, x, y, z, z),
        |a, b| crate::vmap::collision_ray(ctx, caster.map_id, caster.instance_id, a, b),
    );
    result[3] = from.orientation;
    result
}

// WorldObject::MovePositionToFirstCollision keeps a continuous slope, but backs
// up in tenths of the requested distance when the destination is across a drop.
fn trap_destination(
    [sx, sy, sz, angle]: [f32; 4],
    mut distance: f32,
    height: f32,
    floor: impl Fn(f32, f32, f32) -> f32,
    hit: impl Fn([f32; 3], [f32; 3]) -> Option<[f32; 3]>,
) -> [f32; 4] {
    let (sin, cos) = angle.sin_cos();
    let mut x = sx + distance * cos;
    let mut y = sy + distance * sin;
    let mut z = floor(x, y, sz);
    if let Some([hx, hy, hz]) = hit([sx, sy, sz + height], [x, y, z + height]) {
        let dz = hz - height - sz;
        let length = (hx - sx).hypot(hy - sy).hypot(dz);
        let scale = (length - 1.0).max(0.0) / length.max(1.0);
        x = sx + (hx - sx) * scale;
        y = sy + (hy - sy) * scale;
        z = sz + dz * scale;
        distance = (x - sx).hypot(y - sy);
    }
    if let Some([_, _, hz]) = hit([x, y, z + height], [x, y, z]) {
        z = (hz + 0.5).min(z + height);
    }
    let destination = [x, y, z];
    let mut safe = [sx, sy, sz];
    let mut continuous = true;
    for _ in 0..10 {
        if (sz - z).abs() <= 5.0 {
            safe = [x, y, z];
            break;
        }
        x -= distance / 10.0 * cos;
        y -= distance / 10.0 * sin;
        let previous = z;
        z = floor(x, y, z);
        continuous &= (previous - z).abs() <= 2.5;
    }
    let [x, y, z] = if continuous { destination } else { safe };
    [x, y, floor(x, y, z), angle]
}

fn arm_pass(ctx: &ReducerContext) {
    let schedules = ctx.db.game_hunter_trap_schedule();
    if schedules.count() > 0 {
        return;
    }
    schedules.insert(HunterTrapSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(PASS_MICROS)),
    });
}

/// One vmangos `GameObject::Update` for every placed trap; the schedule ends with the last trap.
#[reducer]
pub fn spring_hunter_traps(ctx: &ReducerContext, _schedule: HunterTrapSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| {
            crate::native::aura::relay_scope(ctx, || run_pass(ctx));
        });
    });
    if ctx.db.game_hunter_trap().count() == 0 {
        let schedules = ctx.db.game_hunter_trap_schedule();
        let ids: Vec<u64> = schedules.iter().map(|row| row.scheduled_id).collect();
        for id in ids {
            schedules.scheduled_id().delete(id);
        }
    }
}

fn run_pass(ctx: &ReducerContext) {
    let now = crate::time::now(ctx);
    let mut traps: Vec<HunterTrap> = ctx.db.game_hunter_trap().iter().collect();
    traps.sort_unstable_by_key(|trap| trap.id);
    for mut trap in traps {
        let Some((owner, object)) = standing(ctx, &trap, now) else {
            remove(ctx, &trap);
            continue;
        };
        let now_secs = crate::time::now_secs(ctx);
        if trap.cooldown_until != 0 && trap.cooldown_until >= now_secs {
            continue;
        }
        use crate::gameobject::game_gameobject_query;
        let data = ctx
            .db
            .game_gameobject_query()
            .entry()
            .find(object.template_entry);
        let field = |i: usize| {
            data.as_ref()
                .and_then(|row| row.data.get(i))
                .copied()
                .unwrap_or(0)
                .max(0) as u32
        };
        let (radius, charges) = if trap.slot == 0 {
            (
                trap_radius(
                    object.template_entry,
                    &query_words(ctx, object.template_entry),
                ),
                1,
            )
        } else {
            (field(2) as f32, field(4))
        };
        if radius <= 0.0 {
            continue;
        }
        let Some(unit) = nearest_enemy(ctx, &owner, &object, radius, charges == 0) else {
            continue;
        };
        spring(ctx, &owner, &object, unit.guid);
        trap.uses = trap.uses.saturating_add(1);
        if charges != 0 && trap.uses >= charges {
            remove(ctx, &trap);
        } else if ctx.db.game_hunter_trap().id().find(trap.id).is_some() {
            trap.cooldown_until = now_secs
                + u64::from(match field(5) {
                    0 => 4,
                    seconds => seconds,
                });
            ctx.db.game_hunter_trap().id().update(trap);
        }
    }
}

/// The trap's owner and object while it stands; vmangos removes it at its respawn time and when
/// the owner leaves the world, and a trap on another map or Instance can never reach its owner.
fn standing(
    ctx: &ReducerContext,
    trap: &HunterTrap,
    now: Timestamp,
) -> Option<(WorldEntity, GameObject)> {
    if trap.expires_at <= now {
        return None;
    }
    let object = ctx.db.game_gameobject().guid().find(trap.go_guid)?;
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(trap.owner_guid)
        .filter(|owner| {
            crate::helpers::in_same_partition(owner, object.map_id, object.instance_id)
        })?;
    Some((owner, object))
}

// GameObject::Update overrides the integer template radius only for the Hunter's traps.
// A Realm without query words keeps the legacy Hunter trap defaults.
fn trap_radius(entry: u32, data: &[i32]) -> f32 {
    match entry {
        2561 | 164638 | 164639 | 164839 | 164872..=164877 | 164879 | 164880 => REACH_YD,
        _ => data.get(2).map_or(REACH_YD, |&radius| radius.max(0) as f32),
    }
}

fn stealthed(data: &[i32]) -> bool {
    data.get(9).is_none_or(|&flag| flag != 0)
}

fn query_words(ctx: &ReducerContext, entry: u32) -> Vec<i32> {
    ctx.db
        .game_gameobject_query()
        .entry()
        .find(entry)
        .map_or_else(Vec::new, |query| query.data)
}

/// vmangos `UnitLastSearcher` with `HunterTrapTargetSelectorCheck`: the nearest unit that may
/// spring the trap.
pub(crate) fn nearest_enemy(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    object: &GameObject,
    radius: f32,
    environmental: bool,
) -> Option<WorldEntity> {
    if radius == 0.0 {
        return None;
    }
    let owner_combatant = crate::pvp::affecting_character(ctx, owner);
    crate::helpers::area_candidates(
        ctx,
        object.map_id,
        object.instance_id,
        object.x,
        object.y,
        // A large model in a neighbouring cell may overlap the trigger radius.
        radius + OBJECT_SIZE_YD + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter_map(|unit| {
        let gap = gap_to(ctx, object, &unit);
        // vmangos `HunterTrapTargetSelectorCheck` gives a totem a third of the trap's reach.
        let reach = if crate::combat::is_totem(ctx, &unit) {
            radius / 3.0
        } else {
            radius
        };
        (gap < reach).then_some((gap, unit))
    })
    .filter(|(_, unit)| {
        if environmental {
            unit.is_player() && !unit.dead
        } else {
            springs_on(ctx, owner, owner_combatant, unit)
        }
    })
    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)))
    .map(|(_, unit)| std::rc::Rc::unwrap_or_clone(unit))
}

/// vmangos `GetDistance`: the 3D gap between the trap's bounding radius and the unit's.
fn gap_to(ctx: &ReducerContext, object: &GameObject, unit: &WorldEntity) -> f32 {
    let at = crate::world::position(ctx, unit);
    let (dx, dy, dz) = (at.x - object.x, at.y - object.y, at.z - object.z);
    let unit_radius = crate::creatures::presentation::model_extents(ctx, unit).bounding_radius;
    (dx * dx + dy * dy + dz * dz).sqrt() - OBJECT_SIZE_YD - unit_radius
}

/// vmangos `HunterTrapTargetSelectorCheck`; a stealthed or invisible unit springs it, as its
/// `CanSeeInWorld` compares only world masks.
fn springs_on(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    owner_combatant: Option<crate::pvp::Combatant>,
    unit: &WorldEntity,
) -> bool {
    if unit.dead || unit.guid == owner.guid || (unit.is_player() && unit.godmode) {
        return false;
    }
    // A Character's trap springs on a Character's unit only while the owner may fight it.
    if let (Some(by), Some(of)) = (owner_combatant, crate::pvp::affecting_character(ctx, unit)) {
        if !by.flagged && !by.both_ffa(of) && !crate::duel::active_opponents(ctx, by.guid, of.guid)
        {
            return false;
        }
    }
    crate::combat::flags_allow_harm(ctx, owner, unit)
        && crate::combat::may_harm(ctx, owner, unit)
        && (unit.unit_flags & IN_COMBAT != 0 || crate::combat::is_hostile_target(ctx, owner, unit))
}

/// vmangos `owner->CastSpell(target, trapSpell, true, nullptr, nullptr, GetObjectGuid())`.
pub(crate) fn spring(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    object: &GameObject,
    unit_guid: u64,
) {
    let Some(spell_id) = ctx
        .db
        .game_gameobject_trap()
        .entry()
        .find(object.template_entry)
        .map(|trap| trap.spell_id)
        .filter(|&spell_id| spell_id != 0)
    else {
        log::info!("Hunter Trap {} has no spell to cast", object.template_entry);
        return;
    };
    let mut request = CastRequest::new(owner.guid, spell_id, owner.level as u8, unit_guid);
    // An area of the trap's spell centres on the trap, vmangos `GetCastingObject`.
    let has_area = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .any(|effect| effect.target != T_TARGET_ENEMY);
    if has_area {
        request.dest = Some((object.x, object.y, object.z));
    }
    if let Err(refusal) = crate::spell::cast_from_trap(ctx, &request) {
        log::info!("Hunter Trap {} spell {spell_id}: {refusal}", object.guid);
    }
}

pub(crate) fn disarm(ctx: &ReducerContext, caster: &crate::WorldEntity, object: GameObject) {
    crate::pvp::disarmed_trap(
        ctx,
        caster,
        crate::gameobject::script::creator(ctx, object.guid),
    );
    if let Some(trap) = crate::gameobject::banded_local_id(HUNTER_TRAP_BAND, object.guid)
        .and_then(|id| ctx.db.game_hunter_trap().id().find(id))
        .filter(|row| row.go_guid == object.guid)
    {
        remove(ctx, &trap);
    } else if u32::try_from(lyracore_shared::guid::low(
        crate::gameobject::spawn_guid_of(ctx, &object),
    ))
    .is_ok()
    {
        // Spell::SendLoot marks a placed trap GO_JUST_DEACTIVATED. It stops
        // detecting immediately, but GameObject::Update handles the despawn.
        crate::gameobject::script::queue_deactivation(ctx, object.guid, 0);
    } else {
        crate::gameobject::deactivate_from_script(ctx, object, 0);
    }
}

fn remove(ctx: &ReducerContext, trap: &HunterTrap) {
    ctx.db.game_hunter_trap().id().delete(trap.id);
    GameObject::delete(ctx, trap.go_guid);
    if let Some(spell) = ctx.db.game_spell().spell_id().find(trap.creating_spell) {
        crate::spell::cast::cooldown::activate(ctx, trap.owner_guid, &spell);
    }
}

thread_local! {
    static VISIBILITY: RefCell<Remembered<FxHashMap<u32, GameObjectVisibility>>> = RefCell::default();
}

pub(crate) fn forget_visibility(now: Timestamp) {
    VISIBILITY.with_borrow_mut(|rows| rows.forget(now));
}

pub(crate) fn start_over() {
    VISIBILITY.take();
}

fn rule(
    now: Timestamp,
    entry: u32,
    all: impl FnOnce() -> FxHashMap<u32, GameObjectVisibility>,
) -> Option<GameObjectVisibility> {
    VISIBILITY.with_borrow_mut(|rows| rows.read(now, all).get(&entry).copied())
}

fn visibility(ctx: &ReducerContext, entry: u32) -> Option<GameObjectVisibility> {
    let rules = ctx.db.game_gameobject_visibility();
    let find = || rules.entry().find(entry);
    if !VISIBILITY.with_borrow(|rows| rows.can_hold(ctx.timestamp)) {
        return find();
    }
    let row = rule(ctx.timestamp, entry, || {
        rules.iter().map(|row| (row.entry, row)).collect()
    });
    crate::pass::audit("GameObject visibility", || row, find);
    row
}

/// Whether [`shows_to`] can hide the object from anyone.
pub(crate) fn may_hide(ctx: &ReducerContext, guid: u64, entry: u32) -> bool {
    crate::gameobject::banded_local_id(HUNTER_TRAP_BAND, guid).is_some()
        || visibility(ctx, entry).is_some()
}

/// Imported stealthed traps use the same detection aura as placed Hunter Traps.
/// The latter also exist in fixtures without imported template restrictions.
pub(crate) fn shows_to(
    ctx: &ReducerContext,
    object: &crate::aoi::objects::Spot,
    viewer_guid: u64,
) -> bool {
    if object.open {
        return true;
    }
    let trap_id = crate::gameobject::banded_local_id(HUNTER_TRAP_BAND, object.guid);
    let rule = visibility(ctx, object.entry);
    let entities = ctx.db.game_world_entity();
    let Some(viewer) = entities.guid().find(viewer_guid) else {
        return false;
    };
    if viewer.godmode {
        return true;
    }
    if rule.as_ref().is_some_and(|r| r.server_only) {
        return false;
    }
    let owner = if let Some(id) = trap_id {
        if !stealthed(&query_words(ctx, object.entry)) {
            return true;
        }
        let Some(trap) = ctx.db.game_hunter_trap().id().find(id) else {
            return false;
        };
        if trap.slot != 0 && rule.is_none() {
            return true;
        }
        let Some(owner) = entities.guid().find(trap.owner_guid) else {
            return false;
        };
        Some(owner)
    } else {
        let guid = crate::gameobject::script::creator(ctx, object.guid);
        (guid != 0).then(|| entities.guid().find(guid)).flatten()
    };
    let hostile = match owner {
        Some(owner) => {
            crate::combat::relation(ctx, &owner, &viewer) == crate::combat::Relation::Hostile
        }
        None => rule.is_some_and(|r| crate::reputation::trap_is_hostile(ctx, r.faction, &viewer)),
    };
    !hostile || crate::spell::auras_on(ctx, viewer_guid).any(|aura| detects_traps(&aura))
}

fn detects_traps(aura: &Aura) -> bool {
    aura.eff_kind == A_FLAG
        && aura.eff_p1 == AURA_MOD_INVISIBILITY_DETECTION
        && aura.eff_p0 == DETECT_TRAP
}

/// An AOI viewer that gains or loses Detect Traps sees each placed trap anew.
pub(crate) fn aura_changed(ctx: &ReducerContext, aura: &Aura) {
    if detects_traps(aura) {
        crate::aoi::object_reaction_changed(ctx, aura.target_guid);
    }
}

/// A Character write that changes what [`shows_to`] reads of it: godmode, faction or FFA PvP.
pub(crate) fn character_changed(ctx: &ReducerContext, old: &WorldEntity, new: &WorldEntity) {
    if old.godmode != new.godmode
        || old.faction_template != new.faction_template
        || (old.player_flags ^ new.player_flags) & FFA_PVP != 0
    {
        reaction_changed(ctx, new.guid);
    }
}

/// Recheck nearby traps for this viewer and the audience of its own trap.
pub(crate) fn reaction_changed(ctx: &ReducerContext, character_guid: u64) {
    use crate::gameobject::script::game_script_object;

    crate::aoi::object_reaction_changed(ctx, character_guid);
    for summon in ctx
        .db
        .game_script_object()
        .by_owner()
        .filter(character_guid)
    {
        if let Some(object) = ctx.db.game_gameobject().guid().find(summon.guid) {
            if visibility(ctx, object.template_entry).is_some_and(|r| !r.server_only) {
                crate::aoi::gameobject_changed(ctx, &object, false);
            }
        }
    }
    for object in ctx
        .db
        .game_hunter_trap()
        .by_owner()
        .filter(character_guid)
        .filter_map(|trap| ctx.db.game_gameobject().guid().find(trap.go_guid))
    {
        crate::aoi::gameobject_changed(ctx, &object, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_can_hide_an_existing_template_and_its_rollback_restores_it() {
        let ctx = ReducerContext::__dummy();
        crate::outside_writes::lyracore_forget();
        let server_only = GameObjectVisibility {
            entry: 4,
            server_only: true,
            faction: 0,
        };
        assert_eq!(rule(ctx.timestamp, 4, FxHashMap::default), None);
        crate::aoi::held::forget(&ctx);
        assert_eq!(
            rule(ctx.timestamp, 4, || FxHashMap::from_iter([(
                4,
                server_only
            )])),
            Some(server_only)
        );
        assert_eq!(rule(ctx.timestamp, 4, FxHashMap::default), None);
    }

    #[test]
    fn an_sql_edit_can_change_a_stealthed_trap_to_server_only() {
        let now = Timestamp::UNIX_EPOCH;
        let trap = GameObjectVisibility {
            entry: 4,
            server_only: false,
            faction: 7,
        };
        let hidden = GameObjectVisibility {
            server_only: true,
            ..trap
        };
        crate::outside_writes::lyracore_forget();
        assert_eq!(
            rule(now, 4, || FxHashMap::from_iter([(4, trap)])),
            Some(trap)
        );
        assert_eq!(rule(now, 5, || unreachable!()), None);
        crate::outside_writes::lyracore_forget();
        assert_eq!(
            rule(now, 4, || FxHashMap::from_iter([(4, hidden)])),
            Some(hidden)
        );
    }

    #[test]
    fn the_old_freezing_trap_uses_its_visible_five_yard_template() {
        let mut data = [0; 10];
        data[2] = 5;
        assert_eq!(trap_radius(178744, &data), 5.0);
        assert!(!stealthed(&data));
        data[9] = 1;
        assert!(stealthed(&data));
        for entry in [
            2561, 164638, 164639, 164839, 164872, 164873, 164874, 164875, 164876, 164877, 164879,
            164880,
        ] {
            assert_eq!(trap_radius(entry, &data), 2.5);
        }
        assert_eq!(trap_radius(164878, &data), 5.0);
        assert_eq!(trap_radius(1, &[]), 2.5);
        assert!(stealthed(&[]));
    }

    #[test]
    fn traps_follow_slopes_but_stop_before_walls_and_cliffs() {
        let from = [0.0; 4];
        let slope = trap_destination(from, 10.0, 2.0, |x, _, _| x, |_, _| None);
        assert_eq!(slope, [10.0, 0.0, 10.0, 0.0]);
        let cliff = trap_destination(
            from,
            10.0,
            2.0,
            |x, _, _| if x >= 6.0 { -8.0 } else { 0.0 },
            |_, _| None,
        );
        assert_eq!(cliff, [5.0, 0.0, 0.0, 0.0]);
        let wall = trap_destination(
            from,
            10.0,
            2.0,
            |_, _, _| 0.0,
            |a, b| {
                if a[0] == b[0] {
                    return None;
                }
                assert_eq!(a[2], 2.0);
                assert_eq!(b[2], 2.0);
                Some([6.0, 0.0, 2.0])
            },
        );
        assert_eq!(wall, [5.0, 0.0, 0.0, 0.0]);
    }
}
