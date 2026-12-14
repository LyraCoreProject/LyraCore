use crate::game_creature_ai_summon_expiry;
use spacetimedb::ReducerContext;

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
        && !super::guardian_scripts::tentacle(effect.spell_id, effect.p0 as u32)
        && effect.spell_id != 17166
        && lyracore_shared::spell::companion_entry(effect.spell_id) != Some(effect.p0 as u32)
        && super::target_dummy::summon_entry(effect.spell_id) != Some(effect.p0 as u32))
        || effect.p0_kind != P_ENTRY
        || effect.p0 <= 0
        || effect.radius_yd != 0.0
        || effect.per_level != 0.0
        || !(0..=1).contains(&effect.die_sides)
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
        .filter(move |entity| entity.entry == entry && is_guardian(ctx, entity.guid))
}

/// vmangos `Unit::GetGuardianCountWithEntry`: whether the owner has a living guardian of `entry`.
pub(crate) fn has_guardian(ctx: &ReducerContext, owner_guid: u64, entry: u32) -> bool {
    guardians_of(ctx, owner_guid, entry).any(|guardian| !guardian.dead)
}

pub(crate) fn summon(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &Spell,
    effect: &SpellEffect,
    points: i32,
    dest: Option<(f32, f32, f32)>,
    triggered: bool,
) -> Result<(), String> {
    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    check(ctx, &caster, effect)?;
    let entry = effect.p0 as u32;
    let dummy = super::target_dummy::summon_entry(spell.spell_id) == Some(entry);
    let placement = if dummy {
        Some(dest.ok_or("target dummy needs a destination")?)
    } else {
        None
    };
    // The dummies, Common Kitten and Snufflenose have category zero. A second direct
    // cast dismisses all guardians still using the summoned entry.
    if caster.is_player() && !triggered {
        let old: Vec<_> = guardians_of(ctx, caster_guid, entry)
            .map(|g| g.guid)
            .collect();
        if !old.is_empty() {
            for guid in old {
                super::despawn_creature_entity(ctx, guid);
            }
            return Ok(());
        }
    }
    if let Some((x, y, z)) = placement {
        super::eventai::mobility::place_spell_guardian(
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
        )?;
        return Ok(());
    }
    if !caster.is_player() && guardians_of(ctx, caster_guid, entry).count() > 15 {
        return Ok(());
    }
    let summons = points.max(1) as usize;
    let level_roll = ctx.random();
    let at = crate::world::position(ctx, &caster);
    for index in 0..summons {
        let guid = super::eventai::mobility::place_spell_guardian(
            ctx,
            &caster,
            entry,
            super::SummonLocation {
                x: at.x,
                y: at.y,
                z: at.z,
                orientation: if index == 0 {
                    -at.orientation
                } else {
                    at.orientation
                },
                lifetime_ms: spell.duration_ms,
                despawn: super::eventai::mobility::SummonDespawn::TimedOrCorpse,
            },
            level_roll,
            spell.spell_id,
        )?;
        super::guardian_scripts::summoned(ctx, &caster, spell.spell_id, entry, guid);
    }
    Ok(())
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
    expiry.remaining_ms = 15_000;
    expiry.last_checked_ms = crate::time::now_ms(ctx);
    expiries.scheduled_id().update(expiry);
    crate::spell::break_channel(ctx, entity.guid);
    crate::spell::remove_auras_on_death(ctx, entity.guid);
    true
}
