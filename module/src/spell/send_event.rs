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

/// Raze Attack is the one scripted SEND_EVENT with a unit in build 5875.
/// Other scripted events have empty target lists and run once on the ground.
pub(crate) fn targetless(effect: &SpellEffect) -> bool {
    effect.kind == E_SEND_EVENT
        && effect.target == lyracore_shared::spell::taxonomy::T_SCRIPTED
        && effect.spell_id != 12347
}

// vMaNGOS d9173eca Spell::EffectSendEvent chooses the focus before the
// GameObject and then the unit. A targetless event also runs (Spell::_handle_immediate_phase).
fn event_target(focus: Option<u64>, cast: u64, unit: u64) -> u64 {
    focus.unwrap_or_else(|| {
        if crate::gameobject::is_gameobject_guid(cast) {
            cast
        } else {
            unit
        }
    })
}

pub(crate) fn send(
    ctx: &ReducerContext,
    caster_guid: u64,
    cast: u64,
    target: u64,
    effect: &SpellEffect,
) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
        return;
    };
    let Ok(event_id) = u32::try_from(effect.p0) else {
        return;
    };
    let focus = focus_of(ctx, &caster, effect).ok().flatten();
    if event_id == 4777 && caster.map_id == 229 {
        return crate::encounter::dungeons::blackrock_spire::urok::destroyed(ctx, caster_guid);
    }
    if matches!(event_id, 8420 | 8428) && caster.map_id == 429 {
        if let Some(focus) = focus {
            crate::encounter::dungeons::dire_maul::ritual::start(ctx, &caster, &focus, event_id);
        }
        return;
    }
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
    let unit = if targetless(effect) { 0 } else { target };
    dispatch(
        ctx,
        &caster,
        event_id,
        event_target(focus.map(|focus| focus.guid), cast, unit),
    );
}

#[derive(Debug, PartialEq, Eq)]
enum Handler {
    Dreadsteed,
    DreadsteedFinale,
    DestroySpear,
    Foulweald,
    Endurance,
    WaterSample,
    Hakkar,
    Fishing,
    Database,
}

fn handler(event: u32, map: u32) -> Handler {
    match (event, map) {
        (8420, _) => Handler::Dreadsteed,
        (8428, _) => Handler::DreadsteedFinale,
        (4777, _) => Handler::DestroySpear,
        (747, _) => Handler::Endurance,
        (6721, _) => Handler::Foulweald,
        (5246, _) => Handler::WaterSample,
        (8502, 109) => Handler::Hakkar,
        (9104, crate::encounter::dungeons::zulgurub::MAP) => Handler::Fishing,
        _ => Handler::Database,
    }
}

/// GameObject::Use and EffectSendEvent offer the event to OnProcessEvent first.
pub(crate) fn dispatch(ctx: &ReducerContext, caster: &WorldEntity, event: u32, target: u64) {
    match handler(event, caster.map_id) {
        Handler::Dreadsteed => crate::gameobject::dreadsteed::start(ctx, caster.guid, target),
        Handler::DreadsteedFinale => crate::gameobject::dreadsteed::summon(ctx, target),
        Handler::DestroySpear => crate::gameobject::urok::destroy(ctx, caster, target),
        Handler::Endurance => crate::gameobject::endurance::start(ctx, caster, target),
        Handler::Foulweald => crate::gameobject::foulweald::start(ctx, target),
        Handler::WaterSample => crate::creatures::u2_d::draw_water_sample(ctx, caster),
        Handler::Hakkar => {
            if target != 0 {
                crate::encounter::dungeons::sunken_temple::hakkar::start(ctx, caster);
            }
        }
        Handler::Fishing => crate::encounter::dungeons::zulgurub::fished(ctx, caster),
        Handler::Database => {
            crate::creatures::start_script(ctx, ScriptTable::Event, event, caster.guid, target)
        }
    }
}

#[test]
fn object_events_offer_each_slot_to_named_handlers_before_database_fallback() {
    use Handler::*;
    assert_eq!(handler(6721, 1), Foulweald);
    assert_eq!(
        [5246, 8502, 9104, 5246, 123].map(|event| handler(event, 109)),
        [WaterSample, Hakkar, Database, WaterSample, Database]
    );
    assert_eq!(
        handler(9104, crate::encounter::dungeons::zulgurub::MAP),
        Fishing
    );
    assert_eq!(handler(8502, 0), Database);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_event_prefers_focus_then_object_then_effect_unit() {
        let mut effect = SpellEffect::blank(33007, 0);
        effect.kind = E_SEND_EVENT;
        effect.target = lyracore_shared::spell::taxonomy::T_SCRIPTED;
        assert!(targetless(&effect));
        effect.spell_id = 12347;
        assert!(!targetless(&effect));
        let object = crate::gameobject::gameobject_guid(1);
        assert_eq!(event_target(Some(7), object, 8), 7);
        assert_eq!(event_target(None, object, 8), object);
        assert_eq!(event_target(None, 42, 8), 8);
        assert_eq!(event_target(None, 0, 0), 0);
    }
}
