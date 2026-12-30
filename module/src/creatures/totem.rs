//! vmangos Totem::Summon and TotemAI. Passive spells live on the Aura clock.
use lyracore_shared::constants::creature_traits;
use lyracore_shared::spell::taxonomy::{A_PERIODIC_SELF_TRIGGER, E_TRIGGER, KIND_AURA_BIT, T_SELF};
use spacetimedb::{table, ReducerContext, Table};

use super::{spawn::CreatureTemplate, TickScope};
use crate::spell::{CastRequest, CreatureSpellCasterAdmission, LoadedSpell};
use crate::{game_melee_attack, game_world_entity, SpellEffect, WorldEntity};

#[table(accessor = game_active_totem, name = "volatile_game_active_totem")]
pub struct ActiveTotem {
    #[primary_key]
    pub creature_guid: u64,
    pub spell_id: u32,
    pub victim: u64,
}

crate::outside_table_catalog!(game_active_totem);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_active_totem().creature_guid().delete(guid);
}

// The importer keeps the amplitude and child spell on E_TRIGGER. Only change the
// totem's copy, so other casters of instant triggers keep their usual dispatch.
fn prepare_pulses(effects: &mut [SpellEffect]) {
    for effect in effects {
        if effect.kind == E_TRIGGER && effect.target == T_SELF && effect.period_ms > 0 {
            effect.kind = A_PERIODIC_SELF_TRIGGER;
        }
    }
}

pub(super) fn activate(ctx: &ReducerContext, unit: &WorldEntity, template: &CreatureTemplate) {
    if super::battle_standards::on_spawn(ctx, unit, template.totem_spell_id) {
        return;
    }
    if crate::encounter::dungeons::zulfarrak::ward(ctx, unit) {
        return;
    }
    let summoned = super::eventai::mobility::totem_slot(ctx, unit.guid).is_some();
    if !summoned && template.traits & creature_traits::TOTEM_AI == 0 {
        return;
    }
    let spell_id = template.totem_spell_id;
    let Ok(mut spell) = LoadedSpell::load(ctx, spell_id) else {
        return;
    };
    if spell.header.cast_time_ms != 0 {
        ctx.db.game_active_totem().insert(ActiveTotem {
            creature_guid: unit.guid,
            spell_id,
            victim: 0,
        });
        return;
    }
    prepare_pulses(&mut spell.effects);
    // Ordinary creatures running TotemAI only cast a passive spell that applies an Aura.
    if summoned || spell.effects.iter().any(|e| e.kind & KIND_AURA_BIT != 0) {
        if let Err(error) = spell.cast_triggered(ctx, unit.guid, unit.level as u8, unit.guid) {
            spacetimedb::log::warn!("totem {} failed to cast {spell_id}: {error}", unit.guid);
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let active = ctx.db.game_active_totem();
    let slice = scope.slice();
    let mut due: Vec<_> = active
        .iter()
        .filter(|ai| slice.owns(ai.creature_guid))
        .collect();
    due.sort_unstable_by_key(|ai| ai.creature_guid);
    for ai in due {
        // Summoned totems already run on the owner's visibility check.
        if super::eventai::mobility::totem_slot(ctx, ai.creature_guid).is_none() {
            update_one(ctx, ai, Some(scope));
        }
    }
}

pub(super) fn update_summoned(ctx: &ReducerContext, guid: u64) {
    if let Some(ai) = ctx.db.game_active_totem().creature_guid().find(guid) {
        update_one(ctx, ai, None);
    }
}

fn update_one(ctx: &ReducerContext, mut ai: ActiveTotem, scope: Option<&TickScope>) {
    let active = ctx.db.game_active_totem();
    let entities = ctx.db.game_world_entity();
    let Some(mut unit) = entities.guid().find(ai.creature_guid) else {
        forget(ctx, ai.creature_guid);
        return;
    };
    if scope.is_some_and(|scope| !scope.covers(unit.instance_id))
        || unit.dead
        || crate::spell::charm::is_charmed(ctx, unit.guid)
        || crate::spell::is_non_melee_spell_casting(ctx, unit.guid)
    {
        return;
    }
    let owner = (unit.owner_guid != 0)
        .then(|| entities.guid().find(unit.owner_guid))
        .flatten();
    let Ok(spell) = LoadedSpell::load(ctx, ai.spell_id) else {
        return;
    };
    let target = victim(
        ctx,
        &unit,
        owner.as_ref(),
        ai.victim,
        spell.header.range_yd as f32,
    );
    let guid = target.as_ref().map_or(0, |t| t.guid);
    if ai.victim != guid {
        ai.victim = guid;
        active.creature_guid().update(ai);
    }
    let Some(target) = target else { return };
    let at = crate::world::position(ctx, &target);
    super::leg::stop_facing(ctx, &mut unit, (at.x, at.y));
    let request = CastRequest::new(unit.guid, spell.header.spell_id, unit.level as u8, guid);
    unit.update(ctx);
    // The usual cast gates and pending cast own cooldown, line of sight and completion.
    let _ = crate::spell::begin_loaded_cast(
        ctx,
        &request,
        &spell,
        CreatureSpellCasterAdmission::Living,
    );
}

// WorldObject::IsWithinVisibilityDistanceOf uses horizontal model edges, with
// no grey distance on the Totem::Update owner check.
fn owner_range(map: u32, instance: u64, flying: bool) -> f32 {
    if flying {
        return 100.0;
    }
    match map {
        30 | 489 | 529 => 533.0,
        _ if instance != 0 => 170.0,
        _ => 100.0,
    }
}

pub(super) fn owner_in_view(ctx: &ReducerContext, unit: &WorldEntity, owner: &WorldEntity) -> bool {
    if unit.dead
        || (owner.is_player() && owner.dead)
        || unit.map_id != owner.map_id
        || unit.instance_id != owner.instance_id
    {
        return false;
    }
    let flying = crate::taxi::is_in_flight(ctx, owner.guid);
    if !flying
        && crate::transport::passenger(ctx, unit.guid).is_some()
        && !crate::transport::different_transports(ctx, unit.guid, owner.guid)
    {
        return true;
    }
    let a = crate::world::position(ctx, unit);
    let b = crate::world::position(ctx, owner);
    let radii = crate::combat::reach::bounding_radius(ctx, unit)
        + crate::combat::reach::bounding_radius(ctx, owner);
    edge_distance(
        (a.x - b.x).powi(2) + (a.y - b.y).powi(2),
        radii,
        owner_range(unit.map_id, unit.instance_id, flying),
    )
    .is_some()
}

// CreatureCreatePos::SelectFinalPoint uses GetClosePoint with no searcher. The
// first candidate includes the new model radius, subsequent points omit it.
pub(super) fn position(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    unit: &WorldEntity,
    angle: f32,
) -> super::tick::CreaturePathPoint {
    use super::tick::{game_creature_spline, CreaturePathPoint};
    use crate::combat::reach::bounding_radius;
    use crate::game_gameobject;
    use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};

    let at = crate::world::position(ctx, owner);
    let size = bounding_radius(ctx, owner);
    let size = if size > 0.0 { size } else { 0.389 };
    let distance = 2.0 + bounding_radius(ctx, unit);
    let outer = distance + 2.0 * size;
    let mut used = Vec::new();
    let mut occupy = |x: f32, y: f32, radius: f32| {
        let (dx, dy) = (x - at.x, y - at.y);
        let d = dx.hypot(dy);
        if (distance..outer).contains(&d) {
            let offset = occupied_angle(dx, dy, angle);
            let half = (distance / (d + radius + size)).acos();
            used.push((offset, half));
        }
    };
    for other in
        crate::helpers::entities_near(ctx, unit.map_id, unit.instance_id, at.x, at.y, outer)
    {
        if other.guid == owner.guid
            || (!other.is_player()
                && !other.dead
                && ctx
                    .db
                    .game_creature_spline()
                    .guid()
                    .find(other.guid)
                    .is_some())
        {
            continue;
        }
        let pos = crate::world::position(ctx, &other);
        occupy(pos.x, pos.y, bounding_radius(ctx, &other));
    }
    let (x0, x1, y0, y1) = covering_cell_box(at.x, at.y, outer);
    for x in x0..=x1 {
        for y in y0..=y1 {
            for object in ctx.db.game_gameobject().by_cell().filter((
                unit.map_id,
                unit.instance_id,
                grid_cell_id(x, y),
            )) {
                if !object.despawned {
                    occupy(object.x, object.y, 0.389);
                }
            }
        }
    }
    let point = |offset: f32| {
        let r = size + if offset == 0.0 { distance } else { 2.0 };
        let (sin, cos) = (angle + offset).sin_cos();
        let (x, y) = (at.x + r * cos, at.y + r * sin);
        // CreatureCreatePos::SelectFinalPoint uses GetClosePoint without a
        // searcher. UpdateGroundPositionZ raises a valid surface by 0.05 yd
        // but leaves the owner height alone if no surface was found.
        let z = crate::terrain::ground_z(ctx, unit.map_id, x, y)
            .into_iter()
            .chain(crate::vmap::floor_z(
                ctx,
                unit.map_id,
                unit.instance_id,
                x,
                y,
                at.z,
            ))
            .reduce(f32::max)
            .map_or(at.z, |ground| ground + 0.05);
        CreaturePathPoint { x, y, z }
    };
    let step = (distance / outer).acos();
    let offset = free_angle(&mut used, step, |offset| {
        let p = point(offset);
        crate::vmap::static_los_clear(
            ctx,
            unit.map_id,
            [at.x, at.y, at.z + 1.0],
            [p.x, p.y, p.z + 1.0],
        )
    });
    let mut chosen = point(offset);
    chosen.z = totem_height(at.z, chosen.z);
    chosen
}

fn totem_height(owner: f32, ground: f32) -> f32 {
    if (owner - ground).abs() > 5.0 {
        owner
    } else {
        ground
    }
}

// NearUsedPosDo calls Geometry::GetAngle(center, other), which subtracts
// the second point from the first. NormalizeOrientation returns a positive
// angle, so CheckOriginal compares only the first positive-sector obstacle.
fn occupied_angle(dx: f32, dy: f32, angle: f32) -> f32 {
    ((-dy).atan2(-dx) - angle).rem_euclid(std::f32::consts::TAU)
}

// ObjectPosSelector checks the requested direction, prefers the empty side of
// a one-sided obstruction, then checks angular gaps and line of sight.
fn free_angle(used: &mut [(f32, f32)], step: f32, visible: impl Fn(f32) -> bool) -> f32 {
    use std::f32::consts::{PI, TAU};
    let clear = |offset: f32, used: &[(f32, f32)]| {
        used.iter().all(|&(center, half)| {
            let delta = (center - offset).abs();
            delta.min((TAU - delta).abs()) + f32::EPSILON >= half
        })
    };
    used.sort_by(|a, b| a.0.total_cmp(&b.0));
    let original_free = used.first().is_none_or(|&(center, half)| center >= half);
    if original_free && visible(0.0) {
        return 0.0;
    }
    if let Some(&(center, half)) = used.first() {
        let offset = center - half;
        if clear(offset, used) && visible(offset) {
            return offset;
        }
    }
    for &(center, half) in used.iter() {
        let offset = center + half;
        if offset.abs() <= PI && clear(offset, used) && visible(offset) {
            return offset;
        }
    }
    if step > 0.0 {
        for i in 1..=(PI / step) as u32 {
            let offset = i as f32 * step;
            for candidate in [offset, -offset] {
                if clear(candidate, used) && visible(candidate) {
                    return candidate;
                }
            }
        }
    }
    if original_free {
        for &(center, _) in used.iter() {
            if visible(center) {
                return center;
            }
        }
    }
    0.0
}

// IsWithinDist uses a strict comparison. GetDistance then clamps overlapping models
// to zero before the nearest-unit search uses that distance as its next limit.
fn edge_distance(distance_sq: f32, radii: f32, limit: f32) -> Option<f32> {
    (distance_sq < (radii + limit).powi(2)).then(|| (distance_sq.sqrt() - radii).max(0.0))
}

fn victim(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    owner: Option<&WorldEntity>,
    previous: u64,
    range: f32,
) -> Option<WorldEntity> {
    let entities = ctx.db.game_world_entity();
    let radius = crate::combat::reach::bounding_radius(ctx, unit);
    let distance = |target: &WorldEntity, limit| {
        edge_distance(
            crate::world::distance_sq(ctx, unit, target),
            radius + crate::combat::reach::bounding_radius(ctx, target),
            limit,
        )
    };
    let valid = |target: &WorldEntity| {
        target.guid != unit.guid
            && target.guid != unit.owner_guid
            && (unit.owner_guid == 0 || target.owner_guid != unit.owner_guid)
            && !target.dead
            && !target.godmode
            && unit.map_id == target.map_id
            && unit.instance_id == target.instance_id
            && crate::combat::flags_allow_harm(ctx, unit, target)
            && crate::combat::may_harm(ctx, unit, target)
            && !super::eventai::movement::returning_home(ctx, target.guid)
            && !crate::spell::hidden_without_detection(ctx, unit, target)
    };
    let preferred = entities.guid().find(previous).or_else(|| {
        let owner = owner?;
        let attacks = ctx.db.game_melee_attack();
        let guid = attacks
            .attacker_guid()
            .find(owner.guid)
            .map(|a| a.target_guid)
            .or_else(|| {
                attacks
                    .by_target()
                    .filter(owner.guid)
                    .map(|a| a.attacker_guid)
                    .min()
            })?;
        entities.guid().find(guid)
    });
    if let Some(target) =
        preferred.filter(|target| distance(target, range).is_some() && valid(target))
    {
        return Some(target);
    }
    let at = crate::world::position(ctx, unit);
    let by = owner.and_then(|o| crate::pvp::affecting_character(ctx, o));
    let mut nearest: Option<(f32, std::rc::Rc<WorldEntity>)> = None;
    for target in crate::helpers::entities_near(
        ctx,
        unit.map_id,
        unit.instance_id,
        at.x,
        at.y,
        range + radius,
    ) {
        let Some(gap) = distance(&target, range) else {
            continue;
        };
        if nearest
            .as_ref()
            .is_some_and(|(best, unit)| (gap, target.guid) >= (*best, unit.guid))
        {
            continue;
        }
        if !valid(&target) || !crate::combat::is_hostile_target(ctx, unit, &target) {
            continue;
        }
        // NearestAttackableUnitInObjectRangeCheck cannot opt the owner into PvP.
        if by
            .zip(crate::pvp::affecting_character(ctx, &target))
            .is_some_and(|(by, of)| {
                !by.flagged
                    && !by.both_ffa(of)
                    && !crate::duel::active_opponents(ctx, by.guid, of.guid)
            })
        {
            continue;
        }
        nearest = Some((gap, target));
    }
    nearest.map(|(_, unit)| std::rc::Rc::unwrap_or_clone(unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totems_avoid_occupied_or_occluded_points_and_correct_only_heights_over_five_yards() {
        // A creature three yards east does not displace Stoneclaw to the south.
        let east = super::occupied_angle(3.0, 0.0, -std::f32::consts::FRAC_PI_4);
        assert_eq!(free_angle(&mut [(east, 1.019)], 0.5, |_| true), 0.0);
        assert_eq!(free_angle(&mut [], 0.5, |_| true), 0.0);
        assert_eq!(free_angle(&mut [(0.0, 0.5)], 0.5, |_| true), -0.5);
        assert_eq!(free_angle(&mut [], 0.5, |a| a < 0.0), -0.5);
        assert_eq!(free_angle(&mut [], 0.5, |_| false), 0.0);
        assert_eq!(totem_height(30.0, 25.0), 25.0);
        assert_eq!(totem_height(30.0, 35.0), 35.0);
        assert_eq!(totem_height(30.0, 24.9), 30.0);
        assert_eq!(totem_height(30.0, 35.1), 30.0);
    }

    #[test]
    fn owner_visibility_uses_the_map_distance_unless_flying() {
        assert_eq!(owner_range(1, 0, false), 100.0);
        assert_eq!(owner_range(309, 15, false), 170.0);
        assert_eq!(owner_range(489, 1, false), 533.0);
        assert_eq!(owner_range(489, 1, true), 100.0);
    }

    #[test]
    fn totem_search_compares_model_edges_and_excludes_the_exact_boundary() {
        assert_eq!(edge_distance(22.0_f32.powi(2), 2.0, 20.0), None);
        let first = edge_distance(21.0_f32.powi(2), 2.0, 20.0).unwrap();
        assert_eq!(first, 19.0);
        assert_eq!(edge_distance(23.0_f32.powi(2), 5.0, first), Some(18.0));
        assert_eq!(edge_distance(1.0, 2.0, first), Some(0.0));
    }

    #[test]
    fn magma_pulses_on_its_amplitude_but_instant_triggers_stay_instant() {
        let mut effects = [SpellEffect::blank(8188, 0), SpellEffect::blank(8188, 1)];
        for effect in &mut effects {
            effect.kind = E_TRIGGER;
            effect.target = T_SELF;
            effect.trigger_spell = 8187;
        }
        effects[0].period_ms = 2000;
        prepare_pulses(&mut effects);
        assert_eq!(effects[0].kind, A_PERIODIC_SELF_TRIGGER);
        assert_eq!(effects[0].trigger_spell, 8187);
        assert_eq!(effects[0].period_ms, 2000);
        assert_eq!(effects[1].kind, E_TRIGGER);
    }
}
