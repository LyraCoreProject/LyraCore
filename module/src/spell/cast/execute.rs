use lyracore_shared::packing::power_type::RAGE;
use spacetimedb::{log, ReducerContext};

use super::{CastRequest, LoadedSpell};
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{game_world_entity, SpellEffect};

const DAMAGE: u32 = 20647;

// Spell.dbc DmgMultiplier[0] per internal rage point (one tenth of displayed rage).
fn multiplier(spell_id: u32) -> Option<f32> {
    match spell_id {
        5308 => Some(0.3),
        20658 => Some(0.6),
        20660 => Some(0.9),
        20661 => Some(1.2),
        20662 => Some(1.5),
        _ => None,
    }
}

// Both the rank and 20647 require AURA_STATE_HEALTHLESS_20_PERCENT.
pub(super) fn check_target(
    ctx: &ReducerContext,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    if spell_id != DAMAGE && multiplier(spell_id).is_none() {
        return Ok(());
    }
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .is_some_and(|target| {
            target.health > 0 && (target.health as f32) < target.max_health as f32 * 0.20
        })
    {
        return Ok(());
    }
    Err(CastGateRefusal::other(
        CastRefusalReason::BadTargets,
        format!("Execute requires a target below 20% health (unit {target_guid})"),
    ))
}

// WarriorExecuteDummyScript::OnCast runs after TakePower, independently of the dummy's hit.
pub(super) fn on_cast(ctx: &ReducerContext, rank: &LoadedSpell, request: &CastRequest) {
    let Some(rate) = multiplier(rank.header.spell_id) else {
        return;
    };
    let Some(base) = rank.effects.iter().find(|e| e.effect_index == 0) else {
        return;
    };
    let Ok(caster) = crate::helpers::live_entity(ctx, request.caster_guid) else {
        return;
    };
    let Ok(mut damage) = LoadedSpell::load(ctx, DAMAGE) else {
        log::warn!("Execute damage spell {DAMAGE} is missing");
        return;
    };
    let Some(effect) = damage.effects.iter_mut().find(|e| e.effect_index == 0) else {
        return;
    };
    effect.base_points = damage_points(
        base.base_points,
        caster.spendable_power(RAGE),
        rate,
        ctx.random(),
    );
    if let Err(err) = damage.cast_triggered(ctx, caster.guid, request.level, request.target_guid) {
        log::info!("Execute damage spell {DAMAGE} refused: {err}");
    }
}

fn damage_points(base: i32, rage: u32, rate: f32, draw: f32) -> i32 {
    base + (rage as f32 * rate + draw).floor() as i32
}

// WarriorExecuteDamageScript::OnEffectExecute runs only after hit and immunity checks.
pub(super) fn on_damage(ctx: &ReducerContext, caster_guid: u64, effect: &SpellEffect) {
    if effect.spell_id != DAMAGE || effect.effect_index != 0 {
        return;
    }
    if let Ok(mut caster) = crate::helpers::live_entity(ctx, caster_guid) {
        let rage = caster.spendable_power(RAGE);
        if rage > 0 {
            caster.spend_power(RAGE, rage);
            caster.update(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execute_ranks_scale_remaining_rage_and_dither_fractional_damage() {
        for (rank, base, total) in [
            (5308, 125, 155),
            (20658, 200, 260),
            (20660, 325, 415),
            (20661, 450, 570),
            (20662, 600, 750),
        ] {
            let rate = multiplier(rank).unwrap();
            assert_eq!(damage_points(base, 0, rate, 0.5), base);
            assert_eq!(damage_points(base, 100, rate, 0.5), total);
        }
        assert_eq!(multiplier(DAMAGE), None);
        assert_eq!(damage_points(125, 1, 0.3, 0.69), 125);
        assert_eq!(damage_points(125, 1, 0.3, 0.70), 126);
    }
}
