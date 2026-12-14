//! vmangos `Spell::EffectSendEvent`: a cast starts an `event_scripts` script.

use lyracore_shared::eventai::ScriptTable;
use lyracore_shared::spell::taxonomy::{E_QUEST_COMPLETE, E_SEND_EVENT};
use spacetimedb::ReducerContext;

use super::{CastGateRefusal, CastRefusalReason};
use crate::{game_world_entity, GameObject, SpellEffect, WorldEntity};

/// vmangos MAX_GAMEOBJECT_FOCUS_DISTANCE in `Spell::CheckCast`.
const FOCUS_REACH_YD: f32 = 10.0;

/// The spell focus the effect's `p1` names, near the caster; `Ok(None)` when it names none.
pub(crate) fn focus_of(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    effect: &SpellEffect,
) -> Result<Option<GameObject>, CastGateRefusal> {
    let Ok(focus_id @ 1..) = u32::try_from(effect.p1) else {
        return Ok(None);
    };
    crate::creatures::spell_focus_near(ctx, caster, focus_id, FOCUS_REACH_YD)
        .map(Some)
        .ok_or_else(|| {
            CastGateRefusal::other(
                CastRefusalReason::OutOfRange,
                "required spell focus is out of range",
            )
        })
}

/// vmangos `Spell::CheckCast` RequiresSpellFocus: refuses a cast whose event or quest credit effect
/// names a spell focus out of reach.
pub(crate) fn check_focus(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    effects: &[SpellEffect],
) -> Result<(), CastGateRefusal> {
    if effects.iter().any(crate::quest::smokey::explosives)
        && crate::quest::smokey::mark(ctx, caster).is_none()
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::OutOfRange,
            "no Mark of Detonation in reach",
        ));
    }
    effects
        .iter()
        .filter(|effect| matches!(effect.kind, E_SEND_EVENT | E_QUEST_COMPLETE))
        .try_for_each(|effect| focus_of(ctx, caster, effect).map(|_| ()))
}

/// Starts script `p0` with the caster as its source and the spell focus, if any, as its target.
pub(crate) fn send(ctx: &ReducerContext, caster_guid: u64, effect: &SpellEffect) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
        return;
    };
    let Ok(event_id) = u32::try_from(effect.p0) else {
        return;
    };
    let focus = focus_of(ctx, &caster, effect).ok().flatten();
    if event_id == 5246 {
        return crate::creatures::u2_d::draw_water_sample(ctx, &caster);
    }
    if event_id == 8502 && caster.map_id == 109 {
        if focus.is_some() {
            crate::encounter::dungeons::sunken_temple::hakkar::start(ctx, &caster);
        }
        return;
    }
    if event_id == 9104 && caster.map_id == crate::encounter::dungeons::zulgurub::MAP {
        return crate::encounter::dungeons::zulgurub::fished(ctx, &caster);
    }
    crate::creatures::start_script(
        ctx,
        ScriptTable::Event,
        event_id,
        caster_guid,
        focus.map_or(0, |focus| focus.guid),
    );
}
