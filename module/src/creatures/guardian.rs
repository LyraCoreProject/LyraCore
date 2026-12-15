use crate::game_creature_ai_summon_expiry;
use spacetimedb::{ReducerContext, Table};

use crate::spell::{CastGateRefusal, P_ENTRY, T_SELF};
use crate::{game_creature_template, game_world_entity, WorldEntity};
use crate::{Spell, SpellEffect};

pub(crate) fn is_guardian(ctx: &ReducerContext, guid: u64) -> bool {
    faction(ctx, guid).is_some()
}

pub(crate) fn faction(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(guid)
        .and_then(|expiry| expiry.guardian_faction)
}

pub(crate) fn check(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    effect: &SpellEffect,
) -> Result<(), CastGateRefusal> {
    if (caster.is_player()
        && (effect.spell_id, effect.p0) != (6251, 11199)
        && !super::guardian_scripts::tentacle(effect.spell_id, effect.p0 as u32)
        && effect.spell_id != 17166
        && lyracore_shared::spell::companion_entry(effect.spell_id) != Some(effect.p0 as u32)
        && super::target_dummy::summon_entry(effect.spell_id) != Some(effect.p0 as u32))
        || effect.p0_kind != P_ENTRY
        || effect.p0 <= 0
        || (effect.radius_yd != 0.0
            && !matches!((effect.spell_id, effect.p0), (6251, 11199) | (16865, 10697))
            && !(effect.spell_id == 20681
                && effect.p0 == 10955
                && effect.radius_yd.is_finite()
                && effect.radius_yd > 0.0))
        || effect.per_level != 0.0
        || (!(0..=1).contains(&effect.die_sides)
            && (caster.entry, effect.spell_id, effect.p0, effect.die_sides)
                != (super::solenor::ENTRY, 23589, 14761, 3))
        || effect.target != T_SELF
        || effect.p1 != 0
    {
        return Err("unsupported guardian summon definition".to_string().into());
    }
    if ctx
        .db
        .game_creature_template()
        .entry()
        .find(effect.p0 as u32)
        .is_none()
    {
        return Err(format!("guardian template {} is missing", effect.p0).into());
    }
    Ok(())
}

fn guardians_of(
    ctx: &ReducerContext,
    owner_guid: u64,
    entry: u32,
) -> impl Iterator<Item = WorldEntity> + '_ {
    ctx.db
        .game_world_entity()
        .by_owner_guid()
        .filter(owner_guid)
        .filter(move |entity| !crate::spell::charm::is_charmed(ctx, entity.guid))
        .chain({
            use crate::spell::charm::game_charm;
            ctx.db
                .game_charm()
                .iter()
                .filter(move |row| row.summoner_guid == owner_guid)
                .filter_map(move |row| ctx.db.game_world_entity().guid().find(row.charmed_guid))
                .collect::<Vec<_>>()
        })
        .filter(move |entity| entity.entry == entry && is_guardian(ctx, entity.guid))
}

/// vmangos `Unit::GetGuardianCountWithEntry`: whether the owner has a living guardian of `entry`.
pub(crate) fn has_guardian(ctx: &ReducerContext, owner_guid: u64, entry: u32) -> bool {
    guardians_of(ctx, owner_guid, entry).any(|guardian| !guardian.dead)
}

#[derive(Clone, Copy)]
pub(crate) struct GuardianCast {
    pub triggered: bool,
    pub item: Option<u64>,
}

// EffectSummonGuardian dismisses the player's existing guardians once per
// direct cast. Triggered spells may add guardians without dismissing any.
pub(crate) fn admit_player_cast(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    entry: u32,
    cast: GuardianCast,
) -> bool {
    if !caster.is_player() || cast.triggered {
        return true;
    }
    let old: Vec<_> = guardians_of(ctx, caster.guid, entry)
        .map(|g| g.guid)
        .collect();
    if old.is_empty() {
        return true;
    }
    for guid in old {
        super::despawn_creature_entity(ctx, guid);
    }
    spell.duration_ms != 0 && spell.category != 0
}

pub(crate) fn summon(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &Spell,
    effect: &SpellEffect,
    points: i32,
    dest: Option<(f32, f32, f32)>,
    cast: GuardianCast,
) -> Result<Vec<u64>, String> {
    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    check(ctx, &caster, effect)?;
    let entry = effect.p0 as u32;
    let dummy = super::target_dummy::summon_entry(spell.spell_id) == Some(entry);
    let placement = if dummy {
        Some(dest.ok_or("target dummy needs a destination")?)
    } else {
        None
    };
    if !admit_player_cast(ctx, &caster, spell, entry, cast) {
        return Ok(Vec::new());
    }
    if let Some((x, y, z)) = placement {
        let guid = super::eventai::mobility::place_spell_guardian(
            ctx,
            &caster,
            entry,
            super::SummonLocation {
                x,
                y,
                z,
                orientation: -crate::world::position(ctx, &caster).orientation,
                lifetime_ms: super::target_dummy::DEATH_MS,
                despawn: super::eventai::mobility::SummonDespawn::TimedDeath,
            },
            ctx.random(),
            spell.spell_id,
            cast.item,
        )?;
        return Ok(vec![guid]);
    }
    if !caster.is_player() && guardians_of(ctx, caster_guid, entry).count() > 15 {
        return Ok(Vec::new());
    }
    let summons = points.max(1) as usize;
    let level_roll = ctx.random();
    let at = crate::world::position(ctx, &caster);
    let raised = if matches!(spell.spell_id, 17475..=17480) && entry == 11197 {
        use crate::spell::tables::game_spell_target_position;
        Some(
            ctx.db
                .game_spell_target_position()
                .spell_id()
                .find(spell.spell_id)
                .filter(|p| p.map_id == caster.map_id)
                .ok_or("Raise Dead needs a position on the caster's map")?,
        )
    } else {
        None
    };
    let mut created = Vec::new();
    for index in 0..summons {
        let (x, y, z) = if let Some(pos) = &raised {
            (pos.x, pos.y, pos.z)
        } else if entry == 11199 || (entry == 10697 && index > 0) {
            use spacetimedb::rand::Rng;
            // TARGET_CASTER_FRONT places the cannon ahead of its owner. Only
            // the extra slimes scatter around the first summon's location.
            let (angle, radius) = if entry == 11199 {
                (at.orientation, effect.radius_yd)
            } else {
                (
                    ctx.rng().gen_range(0.0..std::f32::consts::TAU),
                    effect.radius_yd * ctx.rng().gen_range(0.0f32..1.).sqrt(),
                )
            };
            let x = at.x + angle.cos() * radius;
            let y = at.y + angle.sin() * radius;
            (
                x,
                y,
                crate::terrain::snap_z(ctx, caster.map_id, caster.instance_id, x, y, at.z),
            )
        } else if entry == 7527 {
            dest.unwrap_or((at.x, at.y, at.z))
        } else if entry == 10955 && index > 0 && effect.radius_yd > 0. {
            let angle = ctx.random::<f32>() * std::f32::consts::TAU;
            let radius = ctx.random::<f32>() * effect.radius_yd;
            let x = at.x + radius * angle.cos();
            let y = at.y + radius * angle.sin();
            let z = crate::vmap::floor_z(ctx, caster.map_id, caster.instance_id, x, y, at.z)
                .unwrap_or(at.z);
            (x, y, z)
        } else {
            (at.x, at.y, at.z)
        };
        let guid = super::eventai::mobility::place_spell_guardian(
            ctx,
            &caster,
            entry,
            super::SummonLocation {
                x,
                y,
                z,
                orientation: if entry == 11199 {
                    at.orientation
                } else if index == 0 {
                    -at.orientation
                } else {
                    at.orientation
                },
                lifetime_ms: if entry == 2675 { 0 } else { spell.duration_ms },
                despawn: super::eventai::mobility::SummonDespawn::TimedOrCorpse,
            },
            level_roll,
            spell.spell_id,
            cast.item,
        )?;
        created.push(guid);
        super::guardian_scripts::summoned(ctx, &caster, spell.spell_id, entry, guid);
    }
    Ok(created)
}

pub(crate) fn die(ctx: &ReducerContext, guid: u64) -> bool {
    let Some(mut entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    let expiries = ctx.db.game_creature_ai_summon_expiry();
    let Some(mut expiry) = expiries
        .creature_guid()
        .find(entity.guid)
        .filter(|row| row.guardian_faction.is_some())
    else {
        return false;
    };
    super::leg::stop(ctx, &mut entity);
    entity.health = 0;
    entity.dead = true;
    entity.dynamic_flags = 0;
    if super::target_dummy::is_dummy(entity.entry) {
        entity.unit_flags |= lyracore_shared::constants::unit_flags::STUNNED;
    }
    entity = entity.update(ctx);
    expiry.remaining_ms = if entity.entry == 2675 { 5000 } else { 15_000 };
    expiry.last_checked_ms = crate::time::now_ms(ctx);
    expiries.scheduled_id().update(expiry);
    crate::spell::break_channel(ctx, entity.guid);
    crate::spell::remove_auras_on_death(ctx, entity.guid);
    true
}
