use super::{eventai::mobility::SummonDespawn, SummonLocation};
use spacetimedb::ReducerContext;

use crate::spell::{CastGateRefusal, CastRefusalReason, P_ENTRY};
use crate::{
    game_creature_template, game_gameobject, game_gameobject_template, GameObject, WorldEntity,
};
use crate::{Spell, SpellEffect};

pub(crate) fn check_hostile_summon(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effect: &SpellEffect,
) -> Result<SummonLocation, CastGateRefusal> {
    if effect.p0_kind != P_ENTRY || effect.p0 <= 0 || spell.duration_ms == 0 {
        return Err("invalid hostile summon definition".to_string().into());
    }
    if ctx
        .db
        .game_creature_template()
        .entry()
        .find(effect.p0 as u32)
        .is_none()
    {
        return Err(format!("summon template {} is missing", effect.p0).into());
    }
    // Omen's Moonlight summons the spotlight at the corpse, without a launcher.
    let spotlight = (spell.spell_id, effect.p0, effect.p1) == (26392, 15902, 0);
    if effect.p1 <= 0 && !spotlight {
        return Err("invalid hostile summon focus".to_string().into());
    }
    // Inducing Vision has self range. Tribal Fire gates the cast, but target 18
    // and radius zero put the wild summon at the caster, facing the same way.
    if spell.spell_id == 4981 || spotlight {
        if !spotlight {
            if (effect.p0 as u32, effect.p1) != (super::plains_vision::ENTRY, 9) {
                return Err("invalid Inducing Vision definition".to_string().into());
            }
            crate::spell::send_event::focus_of(ctx, caster, effect)?;
        }
        let at = crate::world::position(ctx, caster);
        return Ok(SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: at.orientation,
            lifetime_ms: spell.duration_ms,
            despawn: SummonDespawn::TimedDeath,
        });
    }
    let focus = spell_focus_near(
        ctx,
        caster,
        effect.p1 as u32,
        spell.range_yd.min(100) as f32,
    )
    .ok_or_else(|| {
        CastGateRefusal::other(
            CastRefusalReason::OutOfRange,
            "required summoning circle is out of range",
        )
    })?;
    Ok(SummonLocation {
        x: focus.x,
        y: focus.y,
        z: focus.z,
        orientation: focus.orientation,
        lifetime_ms: spell.duration_ms,
        // Binding events 1131 and 1134 set dataint4 to 1, retaining the corpse.
        despawn: SummonDespawn::TimedOrDead,
    })
}

/// vmangos `GameObjectFocusCheck`: the nearest shown spell focus `focus_id` within `reach_yd`.
pub(crate) fn spell_focus_near(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    focus_id: u32,
    reach_yd: f32,
) -> Option<GameObject> {
    let at = crate::world::position(ctx, caster);
    let (gx0, gx1, gy0, gy1) = lyracore_shared::spatial::covering_cell_box(at.x, at.y, reach_yd);
    let mut nearest: Option<(f32, GameObject)> = None;
    for gx in gx0..=gx1 {
        for gy in gy0..=gy1 {
            let cell = lyracore_shared::spatial::grid_cell_id(gx, gy);
            for focus in
                ctx.db
                    .game_gameobject()
                    .by_cell()
                    .filter((caster.map_id, caster.instance_id, cell))
            {
                let Some(template) = ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(focus.template_entry)
                else {
                    continue;
                };
                if focus.despawned || template.type_id != 8 || template.data0 != focus_id {
                    continue;
                }
                let distance_sq =
                    (focus.x - at.x).powi(2) + (focus.y - at.y).powi(2) + (focus.z - at.z).powi(2);
                let allowed = reach_yd.min(template.data1 as f32);
                if distance_sq <= allowed * allowed
                    && nearest.as_ref().is_none_or(|(distance, previous)| {
                        (distance_sq, focus.guid) < (*distance, previous.guid)
                    })
                {
                    nearest = Some((distance_sq, focus));
                }
            }
        }
    }
    nearest.map(|(_, focus)| focus)
}

pub(crate) fn summon_hostile(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &Spell,
    effect: &SpellEffect,
) -> Result<u64, String> {
    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    let location = check_hostile_summon(ctx, &caster, spell, effect)?;
    // The two binding rituals arrive through EffectSendEvent. EffectSummonWild
    // instead records the spell and uses the caster's facing even at a launcher.
    if matches!(spell.spell_id, 7728 | 8674) {
        return super::place_temporary_summon(ctx, &caster, effect.p0 as u32, location);
    }
    super::eventai::mobility::place_wild_summon(
        ctx,
        &caster,
        effect.p0 as u32,
        SummonLocation {
            orientation: crate::world::position(ctx, &caster).orientation,
            despawn: SummonDespawn::TimedDeath,
            ..location
        },
        spell.spell_id,
    )
}
