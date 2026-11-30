//! vmangos `DynamicObject` and `PersistentAreaAura`: see docs/schema.md#ground-areas.

use lyracore_shared::spell::taxonomy::{
    places_ground_area, A_PERIODIC_DAMAGE, A_PERIODIC_ENERGIZE, A_PERIODIC_HEAL,
    A_PERIODIC_TRIGGER, E_PERSISTENT_AREA, KIND_AURA_BIT, T_GROUND_AREA, T_GROUND_AREA_AT_CASTER,
    T_SELF,
};
use spacetimedb::{table, ReducerContext, Table, TimeDuration, Timestamp};

use crate::spell::cast::{aura_points, displaces_other_rank, place_aura, AuraPlacement};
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

crate::outside_table_catalog!(game_ground_area_aura);

/// Whether a Ground Area gave the Aura and still holds it; the area's pass ticks and ends it.
pub(crate) fn gave(ctx: &ReducerContext, aura_id: u64) -> bool {
    ctx.db
        .game_ground_area_aura()
        .aura_id()
        .find(aura_id)
        .is_some()
}

/// Forgets a deleted Aura; the Aura delete path calls it.
pub(crate) fn aura_deleted(ctx: &ReducerContext, aura_id: u64) {
    ctx.db.game_ground_area_aura().aura_id().delete(aura_id);
}

pub(crate) fn any_placed(ctx: &ReducerContext) -> bool {
    ctx.db.game_ground_area().count() > 0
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

/// The Aura kinds an area gives; docs/schema.md#ground-areas names the periodic trigger gap.
fn gives_aura(kind: u8) -> bool {
    kind & KIND_AURA_BIT != 0 && kind != A_PERIODIC_TRIGGER
}

fn ticks(kind: u8) -> bool {
    matches!(
        kind,
        A_PERIODIC_DAMAGE | A_PERIODIC_HEAL | A_PERIODIC_ENERGIZE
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
    let Some(caster) = entities.guid().find(caster_guid) else {
        return;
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
    let amount = if gives_aura(e.kind) {
        aura_points(ctx, e, hdr, caster_guid, points)
    } else {
        points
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
        radius_yd: e.radius_yd,
        amount,
        school_mask: 0,
        period_ms: 0,
        next_tick_micros: 0,
        expires_at,
        effect_id: e.id,
    });
    crate::DynamicObject {
        guid: dynamic_object_guid(area.id),
        caster_guid,
        spell_id: e.spell_id,
        map_id,
        instance_id,
        x,
        y,
        z,
        radius_yd: e.radius_yd,
        cell: 0,
    }
    .insert(ctx);
    // An earlier effect of the spell has already started the channel bar.
    if hdr.channelled() && !channel_running {
        crate::native::aura::channel_started(ctx, caster_guid, e.spell_id, hdr.duration_ms);
    }
    Reach::of(ctx, &area, now).give(ctx, now, true);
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
    ctx.db.game_ground_area().id().delete(area.id);
    crate::DynamicObject::delete(ctx, dynamic_object_guid(area.id));
    if spell.is_some_and(|spell| spell.channelled())
        && !holds_channelled_area(ctx, area.caster_guid, area.spell_id)
    {
        crate::native::aura::channel_ended(ctx, area.caster_guid);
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

/// One vmangos `DynamicObject::Update` for every area: leavers, newcomers, due ticks, ended areas.
pub(crate) fn run_pass(ctx: &ReducerContext) {
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let mut areas: Vec<GroundArea> = ctx.db.game_ground_area().iter().collect();
    areas.sort_unstable_by_key(|area| area.id);
    shed_auras_without_area(ctx);
    for area in &areas {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(area.caster_guid)
            .is_none()
        {
            end(ctx, area);
            continue;
        }
        let reach = Reach::of(ctx, area, now);
        reach.take_from_leavers(ctx);
        reach.give(ctx, now, false);
    }

    let auras = ctx.db.game_aura();
    let due: Vec<Aura> = ctx
        .db
        .game_ground_area_aura()
        .iter()
        .filter_map(|held| auras.id().find(held.aura_id))
        .filter(|aura| owes_tick(aura) && aura.next_tick_micros <= now_micros)
        .collect();
    if !due.is_empty() {
        super::scheduler::tick_due(ctx, due).apply(ctx);
    }

    for area in areas {
        let live = ctx.db.game_ground_area().id().find(area.id);
        if let Some(area) = live.filter(|area| area.expires_at <= now) {
            if !auras_of(ctx, area.id).iter().any(owes_tick) {
                end(ctx, &area);
            }
        }
    }
}

// An area removed without `end`, as by an Operator's SQL, leaves the Auras it held.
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
            None => aura_deleted(ctx, held.aura_id),
        }
    }
    super::tables::shed_auras_of_ending_channel(ctx, shed);
}

/// Whether the Aura has a tick at or before its end that no pass has dealt.
fn owes_tick(aura: &Aura) -> bool {
    tick_owed(
        aura.eff_kind,
        aura.period_ms,
        aura.next_tick_micros,
        aura.expires_at.to_micros_since_unix_epoch(),
    )
}

fn tick_owed(kind: u8, period_ms: u32, next_tick_micros: i64, expires_micros: i64) -> bool {
    ticks(kind) && period_ms > 0 && next_tick_micros != 0 && next_tick_micros <= expires_micros
}

/// One area with the rows its pass reads: who it reaches, and what it gives them.
struct Reach {
    area: GroundArea,
    caster: Option<WorldEntity>,
    spell: Option<Spell>,
    effect: Option<SpellEffect>,
    refreshes_combat: bool,
}

impl Reach {
    fn of(ctx: &ReducerContext, area: &GroundArea, now: Timestamp) -> Self {
        let now_micros = now.to_micros_since_unix_epoch();
        Self {
            caster: ctx.db.game_world_entity().guid().find(area.caster_guid),
            spell: ctx.db.game_spell().spell_id().find(area.spell_id),
            effect: ctx.db.game_spell_effect().id().find(area.effect_id),
            refreshes_combat: crosses_refresh(now_micros - PASS_MICROS, now_micros),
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
        dx * dx + dy * dy + dz * dz <= area.radius_yd * area.radius_yd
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
        let (Some(caster), Some(spell), Some(effect)) = (&self.caster, &self.spell, &self.effect)
        else {
            return;
        };
        let area = &self.area;
        if area.radius_yd <= 0.0 || (outlasts_leaving(spell) && !placing) {
            return;
        }
        let helpful = !spell.negative();
        let units: Vec<WorldEntity> = crate::helpers::area_candidates(
            ctx,
            area.map_id,
            area.instance_id,
            area.x,
            area.y,
            area.radius_yd,
        )
        .into_iter()
        .filter(|unit| !unit.dead && self.within(ctx, unit))
        .filter(|unit| admits(ctx, area, caster, unit, helpful))
        .collect();
        for unit in units {
            let held: Vec<Aura> = ctx.db.game_aura().by_target().filter(unit.guid).collect();
            let holds = held
                .iter()
                .any(|aura| aura.effect_id == effect.id && aura.caster_guid == area.caster_guid);
            let refused = !holds
                && (!gives_aura(effect.kind)
                    || yields(ctx, spell, effect, area, &held)
                    || immune(ctx, area, spell, effect, &unit, helpful));
            // vmangos enters combat before its immunity check, and again after each 2 s.
            let gets_aura = !holds && !refused;
            if !helpful
                && (gets_aura || placing || self.refreshes_combat)
                && crate::combat::ground_area_enters_combat(
                    ctx,
                    area.caster_guid,
                    unit.guid,
                    area.spell_id,
                )
            {
                crate::combat::engage_hit_units(ctx, area.caster_guid, unit.guid);
            }
            if !gets_aura {
                continue;
            }
            self.give_to(ctx, caster, spell, effect, &unit, now);
        }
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
        let placed = place_aura(
            ctx,
            effect,
            spell,
            &AuraPlacement {
                caster_guid: area.caster_guid,
                target_guid: unit.guid,
                cast_target_guid,
                level: caster.level.min(u32::from(u8::MAX)) as u8,
                points: area.amount,
                source_item: 0,
                expires: area.expires_at,
                relays_overflow: false,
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
        || crate::spell::is_immune_to_effect(ctx, caster_guid, unit.guid, spell, effect)
}

/// Whether a 2 s combat refresh boundary lies in `(from_micros, to_micros]`.
fn crosses_refresh(from_micros: i64, to_micros: i64) -> bool {
    from_micros.div_euclid(COMBAT_REFRESH_MICROS) != to_micros.div_euclid(COMBAT_REFRESH_MICROS)
}

/// The target rules of vmangos `DynamicObjectUpdater::VisitHelper`, before combat and immunity.
fn admits(
    ctx: &ReducerContext,
    area: &GroundArea,
    caster: &WorldEntity,
    unit: &WorldEntity,
    helpful: bool,
) -> bool {
    let owner_guid = if caster.owner_guid != 0 {
        caster.owner_guid
    } else {
        caster.guid
    };
    if unit.is_player() {
        if unit.godmode && unit.guid != owner_guid {
            return false;
        }
    } else if crate::combat::immune_to_area(ctx, unit)
        || crate::creatures::eventai::movement::returning_home(ctx, unit.guid)
    {
        return false;
    }
    let reaction = if helpful {
        crate::combat::area_may_help(ctx, caster, unit)
    } else {
        crate::combat::area_may_harm(ctx, caster, unit)
    };
    reaction && (!caster.is_player() || sees(ctx, area, unit))
}

/// vmangos checks the line from the DynamicObject to the unit for a Character's area only.
fn sees(ctx: &ReducerContext, area: &GroundArea, unit: &WorldEntity) -> bool {
    crate::nav::has_los(
        ctx,
        area.map_id,
        area.instance_id,
        (area.x, area.y, area.z),
        crate::world::position(ctx, unit).point(),
    )
}

/// Whether giving the area's Aura would remove an Aura that another area gave.
fn yields(
    ctx: &ReducerContext,
    spell: &Spell,
    effect: &SpellEffect,
    area: &GroundArea,
    held: &[Aura],
) -> bool {
    let shares = crate::spell::source_behavior::aura_casters_coexist(spell, effect.kind)
        || crate::spell::source_behavior::stacks_across_casters(spell);
    held.iter().filter(|aura| gave(ctx, aura.id)).any(|aura| {
        (aura.effect_id == effect.id && aura.caster_guid != area.caster_guid && !shares)
            || displaces_other_rank(ctx, spell, area.caster_guid, aura)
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
    for mut effect in legacy {
        effect.kind = A_PERIODIC_DAMAGE;
        effect.target = legacy_target(effect.target);
        effects.id().update(effect);
    }
    rewritten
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
    places_ground_area(effect.target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_gives_every_aura_kind_but_a_periodic_trigger() {
        use lyracore_shared::spell::taxonomy::{A_INERT, A_MOD_SPEED, E_SCRIPTED, E_TRIGGER};
        for kind in [A_PERIODIC_DAMAGE, A_MOD_SPEED, A_PERIODIC_ENERGIZE, A_INERT] {
            assert!(gives_aura(kind), "kind {kind:#x}");
        }
        for kind in [A_PERIODIC_TRIGGER, E_TRIGGER, E_SCRIPTED, E_PERSISTENT_AREA] {
            assert!(!gives_aura(kind), "kind {kind:#x}");
        }
    }

    #[test]
    fn an_aura_owes_each_tick_up_to_its_end_and_none_after() {
        assert!(tick_owed(A_PERIODIC_DAMAGE, 1000, 8_000_000, 8_000_000));
        assert!(!tick_owed(A_PERIODIC_DAMAGE, 1000, 9_000_000, 8_000_000));
    }

    #[test]
    fn a_channelled_slow_owes_no_tick_for_its_range_check_cadence() {
        use lyracore_shared::spell::taxonomy::A_MOD_SPEED;
        assert!(!tick_owed(A_MOD_SPEED, 100, 100_000, 8_000_000));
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
    fn a_legacy_effect_keeps_its_placement() {
        use lyracore_shared::spell::taxonomy::T_AREA_ENEMY;
        assert_eq!(legacy_target(T_SELF), T_GROUND_AREA_AT_CASTER);
        assert_eq!(legacy_target(T_AREA_ENEMY), T_GROUND_AREA);
    }
}
