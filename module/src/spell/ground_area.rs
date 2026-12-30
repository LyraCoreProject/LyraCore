//! vmangos `DynamicObject` and `PersistentAreaAura`: see docs/schema.md#ground-areas.

use lyracore_shared::spell::taxonomy::{
    places_ground_area, A_PERIODIC_DAMAGE, A_PERIODIC_ENERGIZE, A_PERIODIC_HEAL,
    A_PERIODIC_SELF_TRIGGER, A_PERIODIC_TRIGGER, E_PERSISTENT_AREA, KIND_AURA_BIT, T_GROUND_AREA,
    T_GROUND_AREA_AT_CASTER, T_GROUND_AREA_AT_TARGET_POSITION, T_SELF,
};
use spacetimedb::{table, ReducerContext, Table, TimeDuration, Timestamp};

use crate::spell::cast::{aura_points, displaces_other_rank, place_aura, AuraPlacement};
use crate::spell::scheduler::owes_last_tick;
use crate::spell::stacking::rank_of;
use crate::spell::tables::game_spell_target_position;
use crate::{
    game_aura, game_ground_area, game_spell, game_spell_effect, game_world_entity, Aura,
    GroundArea, Spell, SpellEffect, WorldEntity,
};

/// The interval of the Ground Area pass: vmangos updates a DynamicObject on its 100 ms map tick.
pub(crate) const PASS_MICROS: i64 = 100_000;
// vmangos `DynamicObject::NeedsRefresh` enters a unit inside into combat again after 2 s.
const COMBAT_REFRESH_MICROS: i64 = 2_000_000;
// vmangos SPELL_ATTR_EX3_NO_AVOIDANCE, kept in `attributes_ex_3`: Explosive Trap Effect.
const SPELL_ATTR_EX3_NO_AVOIDANCE: u32 = 0x40;

#[table(
    accessor = game_ground_area_aura,
    index(accessor = by_area, btree(columns = [area_id]))
)]
pub struct GroundAreaAura {
    #[primary_key]
    pub aura_id: u64,
    pub area_id: u64,
}

/// vmangos `DynamicObject::m_affected`: when the area last visited a unit inside. The area visits
/// it again only after 2 s, until the unit loses the area's Aura.
#[table(
    accessor = game_ground_area_visit,
    name = "volatile_game_ground_area_visit",
    index(accessor = by_area, btree(columns = [area_id])),
    index(accessor = by_area_unit, btree(columns = [area_id, unit_guid]))
)]
pub struct GroundAreaVisit {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub area_id: u64,
    pub unit_guid: u64,
    pub at_micros: i64,
}

/// The Realm Clock time of the last pass, while a Ground Area exists.
#[table(accessor = game_ground_area_pass, name = "volatile_game_ground_area_pass")]
pub struct GroundAreaPass {
    #[primary_key]
    pub id: u8,
    pub at_micros: i64,
}

crate::outside_table_catalog!(
    game_ground_area_aura,
    game_ground_area_visit,
    game_ground_area_pass
);

/// Whether a Ground Area gave the Aura and still holds it; the area's pass ticks and ends it.
pub(crate) fn gave(ctx: &ReducerContext, aura_id: u64) -> bool {
    ctx.db
        .game_ground_area_aura()
        .aura_id()
        .find(aura_id)
        .is_some()
}

/// Forgets a deleted Aura, and its area's visit of the unit, as vmangos
/// `SpellAuraHolder::_RemoveSpellAuraHolder` calls `RemoveAffected`; the Aura delete path calls it.
pub(crate) fn aura_deleted(ctx: &ReducerContext, aura: &Aura) {
    let held = ctx.db.game_ground_area_aura();
    if let Some(link) = held.aura_id().find(aura.id) {
        held.aura_id().delete(aura.id);
        forget_visit(ctx, link.area_id, aura.target_guid);
    }
}

fn forget_visit(ctx: &ReducerContext, area_id: u64, unit_guid: u64) {
    let visits = ctx.db.game_ground_area_visit();
    let ids: Vec<u64> = visits
        .by_area_unit()
        .filter((area_id, unit_guid))
        .map(|visit| visit.id)
        .collect();
    for id in ids {
        visits.id().delete(id);
    }
}

/// Records the area's visit of the unit now, as vmangos `DynamicObject::AddAffected` does.
fn record_visit(ctx: &ReducerContext, area_id: u64, unit_guid: u64, at_micros: i64) {
    forget_visit(ctx, area_id, unit_guid);
    ctx.db.game_ground_area_visit().insert(GroundAreaVisit {
        id: 0,
        area_id,
        unit_guid,
        at_micros,
    });
}

pub(crate) fn count(ctx: &ReducerContext) -> u64 {
    crate::pass::Count::GroundAreas.read(|| ctx.db.game_ground_area().count())
}

pub(crate) fn any_placed(ctx: &ReducerContext) -> bool {
    count(ctx) > 0
}

/// A channelled Ground Area lasts only as long as its caster's channel (vmangos `Spell::cancel`).
pub(crate) fn is_channelled(ctx: &ReducerContext, area: &GroundArea) -> bool {
    ctx.db
        .game_spell()
        .spell_id()
        .find(area.spell_id)
        .is_some_and(|spell| spell.channelled())
}

pub(crate) fn holds_channelled_area(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) -> bool {
    ctx.db
        .game_ground_area()
        .by_caster()
        .filter(caster_guid)
        .any(|area| area.spell_id == spell_id && is_channelled(ctx, &area))
}

fn dynamic_object_guid(area_id: u64) -> u64 {
    lyracore_shared::guid::compose(lyracore_shared::guid::DYNAMIC_OBJECT, area_id)
}

/// The Aura kinds an area gives: every one but a channel's periodic trigger, which casts from its
/// caster.
fn gives_aura(kind: u8) -> bool {
    kind & KIND_AURA_BIT != 0 && kind != A_PERIODIC_TRIGGER
}

fn ticks(kind: u8) -> bool {
    matches!(
        kind,
        A_PERIODIC_DAMAGE | A_PERIODIC_HEAL | A_PERIODIC_ENERGIZE | A_PERIODIC_SELF_TRIGGER
    )
}

/// Places the effect's Ground Area and gives its Aura to the units already inside.
pub(crate) fn place(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    cast_target_guid: u64,
    points: i32,
    dest: Option<(f32, f32, f32)>,
) {
    let entities = ctx.db.game_world_entity();
    let stored = ctx.db.game_spell_effect().id().find(e.id);
    let (Some(caster), Some(e)) = (
        entities.guid().find(caster_guid),
        stored.map(as_ground_area_effect),
    ) else {
        return;
    };
    let e = &e;
    let farsight = e.kind == lyracore_shared::spell::taxonomy::E_ADD_FARSIGHT;
    if farsight && !caster.is_player() {
        return;
    }
    let radius_yd = if farsight {
        0.0
    } else {
        super::area_aura::cast_radius(ctx, &caster, hdr, e.radius_yd)
    };
    let dest = if e.target == T_GROUND_AREA_AT_TARGET_POSITION {
        target_position(ctx, e.spell_id, caster.map_id).or(dest)
    } else {
        dest
    };
    let (map_id, instance_id, x, y, z) = match dest {
        Some((x, y, z)) => (caster.map_id, caster.instance_id, x, y, z),
        None => {
            let anchor = if e.target == T_GROUND_AREA_AT_CASTER || cast_target_guid == 0 {
                Some(caster)
            } else {
                entities.guid().find(cast_target_guid)
            };
            let Some(anchor) = anchor else {
                return;
            };
            let at = crate::world::position(ctx, &anchor);
            (anchor.map_id, anchor.instance_id, at.x, at.y, at.z)
        }
    };
    if hdr.duration_ms == 0 || hdr.duration_ms == u32::MAX {
        return;
    }
    let now = crate::time::now(ctx);
    let Some(expires_at) =
        now.checked_add(TimeDuration::from_micros(i64::from(hdr.duration_ms) * 1000))
    else {
        return;
    };
    let channel_running = holds_channel(ctx, caster_guid, e.spell_id);
    crate::spell::scheduler::arm_ground_area_tick(ctx);
    let area = ctx.db.game_ground_area().insert(GroundArea {
        id: 0,
        spell_id: e.spell_id,
        caster_guid,
        map_id,
        instance_id,
        x,
        y,
        z,
        radius_yd,
        amount: points,
        school_mask: 0,
        period_ms: 0,
        next_tick_micros: 0,
        expires_at,
        effect_id: e.id,
        farsight,
        viewing: farsight,
    });
    crate::pass::Count::GroundAreas.changed();
    crate::DynamicObject {
        guid: dynamic_object_guid(area.id),
        caster_guid,
        spell_id: e.spell_id,
        map_id,
        instance_id,
        x,
        y,
        z,
        radius_yd,
        cell: 0,
    }
    .insert(ctx);
    // An earlier effect of the spell has already started the channel bar.
    if hdr.channelled() && !channel_running && !hdr.announces_chain_at_launch() {
        crate::native::aura::channel_started(ctx, caster_guid, e.spell_id, hdr.duration_ms);
    }
    if farsight {
        refresh_camera(ctx, caster_guid);
    } else if let Some(caster) = entities.guid().find(caster_guid) {
        Reach::of(ctx, &area, caster).give(ctx, now, true);
    }
}

pub(crate) fn focus(ctx: &ReducerContext, guid: u64) -> Option<GroundArea> {
    newest_focus(count(ctx), || {
        ctx.db.game_ground_area().by_caster().filter(guid)
    })
}

fn newest_focus<I: Iterator<Item = GroundArea>>(
    count: u64,
    by_caster: impl FnOnce() -> I,
) -> Option<GroundArea> {
    if count == 0 {
        return None;
    }
    by_caster()
        .filter(|area| area.farsight)
        .max_by_key(|area| area.id)
}

pub(crate) fn focus_position(ctx: &ReducerContext, unit: &WorldEntity) -> Option<(f32, f32, f32)> {
    focus(ctx, unit.guid)
        .filter(|area| {
            area.viewing && area.map_id == unit.map_id && area.instance_id == unit.instance_id
        })
        .map(|area| (area.x, area.y, area.z))
}

pub(crate) fn view_focus(ctx: &ReducerContext, guid: u64, viewing: bool) {
    if let Some(mut area) = focus(ctx, guid).filter(|area| area.viewing != viewing) {
        area.viewing = viewing;
        // HandleFarSightOpcode uses ResetView(false) / SetView(..., false).
        // The client switches its view without changing PLAYER_FARSIGHT.
        ctx.db.game_ground_area().id().update(area);
    }
}

fn refresh_camera(ctx: &ReducerContext, guid: u64) {
    let target = focus(ctx, guid)
        .filter(|area| area.viewing)
        .map_or(0, |area| dynamic_object_guid(area.id));
    // Create the focus before naming it and reset the camera before revoking it.
    if target == 0 {
        crate::native::charm::far_sight(ctx, guid, 0);
    }
    crate::aoi::refresh_camera(ctx, guid);
    if target != 0 {
        crate::native::charm::far_sight(ctx, guid, target);
    }
}

/// vmangos `SetTargetMap` TARGET_LOCATION_DATABASE: the spell's position, on the caster's map only.
pub(crate) fn target_position(
    ctx: &ReducerContext,
    spell_id: u32,
    map_id: u32,
) -> Option<(f32, f32, f32)> {
    ctx.db
        .game_spell_target_position()
        .spell_id()
        .find(spell_id)
        .filter(|position| position.map_id == map_id)
        .map(|position| (position.x, position.y, position.z))
}

fn holds_channel(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) -> bool {
    holds_channelled_area(ctx, caster_guid, spell_id)
        || ctx
            .db
            .game_aura()
            .by_caster()
            .filter(caster_guid)
            .any(|aura| aura.spell_id == spell_id)
}

/// Removes the area, its DynamicObject and the Auras it holds, and ends its caster's channel bar.
pub(crate) fn end(ctx: &ReducerContext, area: &GroundArea) {
    let spell = ctx.db.game_spell().spell_id().find(area.spell_id);
    // The Auras go while the area still holds the channel bar, so the bar ends once, below.
    let held = auras_of(ctx, area.id);
    if !spell.as_ref().is_some_and(outlasts_leaving) {
        super::tables::shed_auras_of_ending_channel(ctx, held);
    }
    ctx.db.game_ground_area_aura().by_area().delete(area.id);
    ctx.db.game_ground_area_visit().by_area().delete(area.id);
    ctx.db.game_ground_area().id().delete(area.id);
    crate::pass::Count::GroundAreas.changed();
    if area.farsight {
        refresh_camera(ctx, area.caster_guid);
    }
    crate::DynamicObject::delete(ctx, dynamic_object_guid(area.id));
    if spell.is_some_and(|spell| spell.channelled())
        && !holds_channelled_area(ctx, area.caster_guid, area.spell_id)
    {
        // Ground channels have no UNIT_CHANNEL_SPELL projection.
        crate::native::aura::finish_channel(ctx, area.caster_guid, 0, None, area.expires_at);
    }
}

fn outlasts_leaving(spell: &Spell) -> bool {
    spell.attributes_ex_3 & SPELL_ATTR_EX3_NO_AVOIDANCE != 0
}

fn auras_of(ctx: &ReducerContext, area_id: u64) -> Vec<Aura> {
    let auras = ctx.db.game_aura();
    ctx.db
        .game_ground_area_aura()
        .by_area()
        .filter(area_id)
        .filter_map(|held| auras.id().find(held.aura_id))
        .collect()
}

// A late entrant sees the full Aura duration, but the DynamicObject stops its ticks.
fn tick_before_end(aura: &Aura, end: Timestamp) -> bool {
    owes_last_tick(aura) && aura.next_tick_micros <= end.to_micros_since_unix_epoch()
}

fn aura_end(now: Timestamp, area_end: Timestamp, duration_ms: u32, channelled: bool) -> Timestamp {
    if channelled {
        area_end
    } else {
        now.checked_add(TimeDuration::from_micros(i64::from(duration_ms) * 1000))
            .unwrap_or(area_end)
    }
}

/// One vmangos `DynamicObject::Update` for every area: leavers, newcomers, due ticks, ended areas.
pub(crate) fn run_pass(ctx: &ReducerContext) {
    if !any_placed(ctx) && ctx.db.game_ground_area_aura().count() == 0 {
        ctx.db.game_ground_area_pass().id().delete(0);
        return;
    }
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let refreshes = crosses_refresh(last_pass_micros(ctx, now_micros), now_micros);
    if refreshes {
        shed_auras_without_area(ctx);
    }
    let mut areas: Vec<GroundArea> = ctx.db.game_ground_area().iter().collect();
    areas.sort_unstable_by_key(|area| area.id);
    for area in &areas {
        let Some(caster) = ctx.db.game_world_entity().guid().find(area.caster_guid) else {
            end(ctx, area);
            continue;
        };
        if area.farsight {
            continue;
        }
        let reach = Reach::of(ctx, area, caster);
        reach.take_from_leavers(ctx);
        reach.give(ctx, now, false);
    }

    let due: Vec<Aura> = areas
        .iter()
        .flat_map(|area| {
            auras_of(ctx, area.id)
                .into_iter()
                .filter(move |aura| tick_before_end(aura, area.expires_at))
        })
        .filter(|aura| aura.next_tick_micros <= now_micros)
        .collect();
    if !due.is_empty() {
        super::scheduler::tick_due(ctx, due).apply(ctx);
    }

    for area in areas {
        let live = ctx.db.game_ground_area().id().find(area.id);
        if let Some(area) = live.filter(|area| area.expires_at <= now) {
            if !auras_of(ctx, area.id)
                .iter()
                .any(|aura| tick_before_end(aura, area.expires_at))
            {
                end(ctx, &area);
            }
        }
    }
    if !any_placed(ctx) {
        ctx.db.game_ground_area_pass().id().delete(0);
    }
}

/// Records this pass and returns the time of the one before; a first pass counts one interval.
fn last_pass_micros(ctx: &ReducerContext, now_micros: i64) -> i64 {
    let passes = ctx.db.game_ground_area_pass();
    let pass = GroundAreaPass {
        id: 0,
        at_micros: now_micros,
    };
    match passes.id().find(0) {
        Some(last) => {
            passes.id().update(pass);
            last.at_micros
        }
        None => {
            passes.insert(pass);
            now_micros - PASS_MICROS
        }
    }
}

// An area removed without `end`, as by an Operator's SQL, leaves Auras; the 2 s refresh sheds them.
fn shed_auras_without_area(ctx: &ReducerContext) {
    let areas = ctx.db.game_ground_area();
    let auras = ctx.db.game_aura();
    let orphaned: Vec<GroundAreaAura> = ctx
        .db
        .game_ground_area_aura()
        .iter()
        .filter(|held| areas.id().find(held.area_id).is_none())
        .collect();
    let mut shed = Vec::new();
    for held in orphaned {
        match auras.id().find(held.aura_id) {
            Some(aura) => shed.push(aura),
            // The area went with its visits, so only the link is left to forget.
            None => {
                ctx.db
                    .game_ground_area_aura()
                    .aura_id()
                    .delete(held.aura_id);
            }
        }
    }
    super::tables::shed_auras_of_ending_channel(ctx, shed);
}

/// One area with the rows its pass reads: who it reaches, and what it gives them.
struct Reach {
    area: GroundArea,
    caster: WorldEntity,
    spell: Option<Spell>,
    effect: Option<SpellEffect>,
}

impl Reach {
    fn of(ctx: &ReducerContext, area: &GroundArea, caster: WorldEntity) -> Self {
        let effects = ctx.db.game_spell_effect();
        Self {
            caster,
            spell: ctx.db.game_spell().spell_id().find(area.spell_id),
            effect: effects.id().find(area.effect_id).map(as_ground_area_effect),
            area: area.clone(),
        }
    }

    fn within(&self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        let area = &self.area;
        if !crate::helpers::in_same_partition(unit, area.map_id, area.instance_id) {
            return false;
        }
        let at = crate::world::position(ctx, unit);
        let (dx, dy, dz) = (at.x - area.x, at.y - area.y, at.z - area.z);
        let radius = area.radius_yd + crate::combat::reach::bounding_radius(ctx, unit);
        dx * dx + dy * dy + dz * dz < radius * radius
    }

    /// vmangos `PersistentAreaAura::Update`: a unit outside the radius loses the area's Aura.
    fn take_from_leavers(&self, ctx: &ReducerContext) {
        if self.spell.as_ref().is_some_and(outlasts_leaving) {
            return;
        }
        let entities = ctx.db.game_world_entity();
        let left: Vec<Aura> = auras_of(ctx, self.area.id)
            .into_iter()
            .filter(|aura| {
                entities
                    .guid()
                    .find(aura.target_guid)
                    .is_none_or(|unit| !self.within(ctx, &unit))
            })
            .collect();
        super::tables::shed_auras_of_ending_channel(ctx, left);
    }

    /// vmangos `DynamicObjectUpdater::VisitHelper` for each unit; `placing` is the cast's pass.
    fn give(&self, ctx: &ReducerContext, now: Timestamp, placing: bool) {
        let (Some(spell), Some(effect)) = (&self.spell, &self.effect) else {
            return;
        };
        let caster = &self.caster;
        let area = &self.area;
        if area.radius_yd <= 0.0 || (outlasts_leaving(spell) && !placing) {
            return;
        }
        let helpful = !spell.negative();
        let now_micros = now.to_micros_since_unix_epoch();
        // vmangos `NeedsRefresh`: a unit the area visited is visited again only after 2 s.
        let visited: std::collections::BTreeMap<u64, i64> = ctx
            .db
            .game_ground_area_visit()
            .by_area()
            .filter(area.id)
            .map(|visit| (visit.unit_guid, visit.at_micros))
            .collect();
        let holders: std::collections::BTreeSet<u64> = ctx
            .db
            .game_aura()
            .by_caster()
            .filter(area.caster_guid)
            .filter(|aura| aura.effect_id == effect.id)
            .map(|aura| aura.target_guid)
            .collect();
        let mut candidates = crate::helpers::area_candidates(
            ctx,
            area.map_id,
            area.instance_id,
            area.x,
            area.y,
            area.radius_yd + lyracore_shared::spatial::GRID_CELL_SIZE,
        );
        candidates.sort_unstable_by_key(|unit| unit.guid);
        for unit in candidates {
            let due = visited
                .get(&unit.guid)
                .is_none_or(|&at| now_micros - at > COMBAT_REFRESH_MICROS);
            if !due
                || unit.dead
                || (!helpful && unit.guid == area.caster_guid)
                || !self.within(ctx, &unit)
                || !admits(ctx, caster, &unit, helpful)
            {
                continue;
            }
            // The ray comes last, so a unit the pass leaves as it is costs none.
            if caster.is_player() && !sees(ctx, area, &unit) {
                continue;
            }
            // vmangos enters combat before its immunity check, and again after each 2 s.
            let (caster_guid, spell_id) = (area.caster_guid, area.spell_id);
            if !helpful
                && crate::combat::ground_area_enters_combat(ctx, caster_guid, unit.guid, spell_id)
            {
                crate::combat::engage_hit_units(ctx, caster_guid, unit.guid);
            }
            if immune(ctx, area, spell, effect, &unit, helpful) {
                continue;
            }
            if !holders.contains(&unit.guid) {
                if self.grants(ctx, spell, effect, &unit) {
                    self.give_to(ctx, caster, spell, effect, &unit, now);
                }
            } else if !spell.channelled() {
                self.lengthen_held(ctx, effect, &unit);
            }
            record_visit(ctx, area.id, unit.guid, now_micros);
        }
    }

    /// vmangos `DynamicObjectUpdater::VisitHelper`: two areas of one caster and effect share the
    /// unit's Aura, which takes the visiting area's remaining time when that is longer.
    fn lengthen_held(&self, ctx: &ReducerContext, effect: &SpellEffect, unit: &WorldEntity) {
        let area = &self.area;
        let held = ctx
            .db
            .game_aura()
            .by_target()
            .filter(unit.guid)
            .find(|aura| aura.caster_guid == area.caster_guid && aura.effect_id == effect.id);
        if let Some(mut aura) = held.filter(|aura| aura.expires_at < area.expires_at) {
            aura.expires_at = area.expires_at;
            aura.update(ctx);
        }
    }

    /// Whether a unit the target rules admit, not immune and lacking the Aura, gets it.
    fn grants(
        &self,
        ctx: &ReducerContext,
        spell: &Spell,
        effect: &SpellEffect,
        unit: &WorldEntity,
    ) -> bool {
        let held: Vec<Aura> = ctx.db.game_aura().by_target().filter(unit.guid).collect();
        // Casters share one stacking Aura, which another caster's area must not stack each pass.
        let shares_stack = crate::spell::source_behavior::stacks_across_casters(spell)
            && held.iter().any(|aura| aura.effect_id == effect.id);
        gives_aura(effect.kind) && !shares_stack && !yields(ctx, spell, effect, &self.area, &held)
    }

    fn give_to(
        &self,
        ctx: &ReducerContext,
        caster: &WorldEntity,
        spell: &Spell,
        effect: &SpellEffect,
        unit: &WorldEntity,
        now: Timestamp,
    ) {
        let area = &self.area;
        // A channelled Aura aimed at its caster skips the channel range check; the pass checks.
        let cast_target_guid = if spell.channelled() {
            area.caster_guid
        } else {
            unit.guid
        };
        let roll = if effect.die_sides > 1 {
            super::rolls::integer_roll(ctx, unit.guid, (effect.die_sides - 1) as u32) as i32
        } else {
            0
        };
        // PersistentAreaAura calculates the effect for each entrant (SpellAuras.cpp:283,465).
        let amount = super::spell_modifier::effect_points(
            ctx,
            caster.guid,
            spell,
            effect,
            area.amount.saturating_add(roll),
        );
        let points = aura_points(ctx, effect, spell, caster.guid, unit.guid, amount);
        let placed = place_aura(
            ctx,
            effect,
            spell,
            &AuraPlacement {
                caster_guid: area.caster_guid,
                target_guid: unit.guid,
                cast_target_guid,
                level: caster.level.min(u32::from(u8::MAX)) as u8,
                points,
                source_item: 0,
                expires: aura_end(now, area.expires_at, spell.duration_ms, spell.channelled()),
                relays_overflow: false,
                triggered: false,
                aura_triggered: false,
            },
        );
        let given = ctx
            .db
            .game_aura()
            .by_target()
            .filter(unit.guid)
            .find(|aura| aura.caster_guid == area.caster_guid && aura.effect_id == effect.id);
        let Some(mut aura) = given.filter(|_| placed) else {
            return;
        };
        let held = ctx.db.game_ground_area_aura();
        if held.aura_id().find(aura.id).is_none() {
            held.insert(GroundAreaAura {
                aura_id: aura.id,
                area_id: area.id,
            });
        }
        if spell.channelled() && ticks(aura.eff_kind) && aura.period_ms > 0 {
            let now_micros = now.to_micros_since_unix_epoch();
            aura.next_tick_micros = super::control::realigned_next_tick(
                now_micros,
                area.expires_at.to_micros_since_unix_epoch() - now_micros,
                i64::from(aura.period_ms) * 1000,
            );
            aura.update(ctx);
        }
    }
}

/// vmangos `IsImmuneToSpell` and `IsImmuneToSpellEffect`: an immune unit gets no Aura.
fn immune(
    ctx: &ReducerContext,
    area: &GroundArea,
    spell: &Spell,
    effect: &SpellEffect,
    unit: &WorldEntity,
    helpful: bool,
) -> bool {
    let caster_guid = area.caster_guid;
    crate::spell::school_refuses_spell(ctx, caster_guid, unit, spell, !helpful)
        || crate::spell::is_immune_to_spell(
            ctx,
            caster_guid,
            unit.guid,
            spell,
            std::slice::from_ref(effect),
        )
        || crate::spell::is_immune_to_effect(ctx, caster_guid, unit, spell, effect)
}

/// Whether a 2 s combat refresh boundary lies in `(from_micros, to_micros]`.
fn crosses_refresh(from_micros: i64, to_micros: i64) -> bool {
    from_micros.div_euclid(COMBAT_REFRESH_MICROS) != to_micros.div_euclid(COMBAT_REFRESH_MICROS)
}

/// vmangos `DynamicObjectUpdater::VisitHelper` before its sight check, with the Duel totem exception.
fn admits(ctx: &ReducerContext, caster: &WorldEntity, unit: &WorldEntity, helpful: bool) -> bool {
    if !unit.is_player()
        && ((helpful && crate::combat::immune_to_area(ctx, unit))
            || crate::creatures::eventai::movement::evading(ctx, unit.guid))
    {
        return false;
    }
    let owner_guid = if caster.owner_guid != 0 {
        caster.owner_guid
    } else {
        caster.guid
    };
    if unit.guid != owner_guid
        && unit.is_player()
        && (unit.player_flags & lyracore_shared::constants::player_flags::GM != 0
            || unit.gm_invisible)
    {
        return false;
    }
    if helpful {
        crate::combat::area_may_help(ctx, caster, unit)
    } else {
        crate::combat::area_may_harm(ctx, caster, unit)
    }
}

/// vmangos checks the line from the DynamicObject to the unit for a Character's area only.
fn sees(ctx: &ReducerContext, area: &GroundArea, unit: &WorldEntity) -> bool {
    crate::nav::object_to_unit_los(
        ctx,
        area.map_id,
        area.instance_id,
        (area.x, area.y, area.z),
        crate::world::position(ctx, unit).point(),
    )
}

/// Whether giving the Aura would remove another area's Aura of the same or a higher rank.
fn yields(
    ctx: &ReducerContext,
    spell: &Spell,
    effect: &SpellEffect,
    area: &GroundArea,
    held: &[Aura],
) -> bool {
    let shares = crate::spell::source_behavior::aura_casters_coexist(spell, effect.kind)
        || crate::spell::source_behavior::stacks_across_casters(spell);
    let rank = rank_of(ctx, spell.spell_id);
    held.iter().filter(|aura| gave(ctx, aura.id)).any(|aura| {
        (aura.effect_id == effect.id && aura.caster_guid != area.caster_guid && !shares)
            || (displaces_other_rank(ctx, spell, area.caster_guid, aura)
                && rank_of(ctx, aura.spell_id) >= rank)
    })
}

/// Publish repair: rewrites each `E_PERSISTENT_AREA` effect as a Ground Area Aura effect.
pub(crate) fn repair_persistent_area_effects(ctx: &ReducerContext) -> u64 {
    let effects = ctx.db.game_spell_effect();
    let legacy: Vec<SpellEffect> = effects
        .iter()
        .filter(|effect| effect.kind == E_PERSISTENT_AREA)
        .collect();
    let rewritten = legacy.len() as u64;
    for effect in legacy {
        effects.id().update(as_ground_area_effect(effect));
    }
    rewritten
}

/// An `E_PERSISTENT_AREA` row, from before the repair, read as the periodic damage Aura it places.
fn as_ground_area_effect(mut effect: SpellEffect) -> SpellEffect {
    if effect.kind == E_PERSISTENT_AREA {
        effect.kind = A_PERIODIC_DAMAGE;
        effect.target = legacy_target(effect.target);
    }
    effect
}

fn legacy_target(target: u8) -> u8 {
    if target == T_SELF {
        T_GROUND_AREA_AT_CASTER
    } else {
        T_GROUND_AREA
    }
}

/// Whether the effect places a Ground Area in place of reaching units as the cast lands.
pub(crate) fn places_area(effect: &SpellEffect) -> bool {
    places_ground_area(effect.target) || effect.kind == E_PERSISTENT_AREA
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ground_area_can_move_the_camera_of_a_standing_character_in_the_same_pass() {
        use crate::pass::Count::GroundAreas;

        let _pass = crate::pass::hold_reads();
        let mut player = crate::helpers::tests::entity(4, 0, 0, 0, 0);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        let body = crate::world::Position::stored(&player);
        let camera_x = |areas: &[GroundArea]| {
            let n = GroundAreas.read(|| areas.len() as u64);
            newest_focus(n, || {
                assert!(!areas.is_empty());
                areas
                    .iter()
                    .filter(|a| a.caster_guid == player.guid)
                    .cloned()
            })
            .map_or(body.x, |area| area.x)
        };
        assert_eq!(camera_x(&[]), body.x);
        let area = GroundArea {
            id: 1,
            spell_id: 1,
            caster_guid: player.guid,
            map_id: player.map_id,
            instance_id: player.instance_id,
            x: body.x + 5.,
            y: body.y,
            z: body.z,
            radius_yd: 1.,
            amount: 0,
            school_mask: 0,
            period_ms: 0,
            next_tick_micros: 0,
            expires_at: Timestamp::UNIX_EPOCH,
            effect_id: 1,
            farsight: true,
            viewing: true,
        };
        GroundAreas.changed();
        assert_eq!(camera_x(&[area]), body.x + 5.);
        GroundAreas.changed();
        assert_eq!(camera_x(&[]), body.x);
    }

    #[test]
    fn an_area_gives_every_aura_kind_but_a_channels_periodic_trigger() {
        use lyracore_shared::spell::taxonomy::{A_INERT, A_MOD_SPEED, E_SCRIPTED, E_TRIGGER};
        for kind in [
            A_PERIODIC_DAMAGE,
            A_MOD_SPEED,
            A_PERIODIC_ENERGIZE,
            A_INERT,
            A_PERIODIC_SELF_TRIGGER,
        ] {
            assert!(gives_aura(kind), "kind {kind:#x}");
        }
        for kind in [A_PERIODIC_TRIGGER, E_TRIGGER, E_SCRIPTED, E_PERSISTENT_AREA] {
            assert!(!gives_aura(kind), "kind {kind:#x}");
        }
    }

    #[test]
    fn late_ground_area_entrants_receive_full_duration_except_during_channels() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let now = at(3_000_000);
        let end = at(8_000_000);
        assert_eq!(aura_end(now, end, 8000, false), at(11_000_000));
        assert_eq!(aura_end(now, end, 8000, true), end);
        assert_eq!(
            super::super::area_aura::modified_radius(10.0, (2, 25)),
            15.0
        );
    }

    #[test]
    fn combat_refreshes_once_in_each_two_seconds_of_passes() {
        let passes = (1..=45).map(|pass| pass * PASS_MICROS);
        let refreshed: Vec<i64> = passes
            .filter(|&now| crosses_refresh(now - PASS_MICROS, now))
            .collect();
        assert_eq!(refreshed, [2_000_000, 4_000_000]);
    }

    #[test]
    fn a_late_pass_that_skips_the_two_second_boundary_still_refreshes() {
        assert!(crosses_refresh(1_950_000, 2_250_000));
        assert!(!crosses_refresh(2_250_000, 2_350_000));
    }

    #[test]
    fn a_row_from_before_the_repair_places_a_periodic_damage_area() {
        use lyracore_shared::spell::taxonomy::T_AREA_ENEMY;
        let mut legacy = SpellEffect::blank(1, 0);
        legacy.kind = E_PERSISTENT_AREA;
        legacy.target = T_AREA_ENEMY;
        assert!(places_area(&legacy));
        let read = as_ground_area_effect(legacy);
        assert_eq!((read.kind, read.target), (A_PERIODIC_DAMAGE, T_GROUND_AREA));
        assert!(places_area(&read));
    }

    #[test]
    fn a_legacy_effect_keeps_its_placement() {
        use lyracore_shared::spell::taxonomy::T_AREA_ENEMY;
        assert_eq!(legacy_target(T_SELF), T_GROUND_AREA_AT_CASTER);
        assert_eq!(legacy_target(T_AREA_ENEMY), T_GROUND_AREA);
    }
}
