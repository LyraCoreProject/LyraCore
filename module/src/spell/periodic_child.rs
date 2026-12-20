//! Aura::TriggerSpell children resolved after the scheduler commits pooled vitals.
use lyracore_shared::packing::power_type::{MANA, RAGE};
use spacetimedb::{log, ReducerContext};

use super::cast::resolve::{cast_triggered_with_origin, custom_cast, CastOrigin, CastRequest};
use super::{auras_on, bonuses, cast_triggered, shed_auras};
use crate::{Aura, WorldEntity};

/// Nitrous Boost and the Darkmoon Faire guns shut down before an unpaid pulse.
pub(super) fn pay_ten_mana(ctx: &ReducerContext, aura: &Aura, mut unit: WorldEntity) -> bool {
    if unit.spendable_power(MANA) < 10 {
        let rows = auras_on(ctx, unit.guid)
            .filter(|row| row.spell_id == aura.spell_id)
            .collect();
        shed_auras(ctx, rows);
        return false;
    }
    unit.spend_power(MANA, 10);
    unit.update(ctx);
    true
}

fn frost_blast(maximum: u32) -> i32 {
    (u64::from(maximum) * 26 / 100) as i32
}

fn tank_refill(mana: u32) -> u32 {
    100u32.saturating_sub(mana).min(10)
}

fn rotated(angle: f32, clockwise: bool) -> f32 {
    let step = std::f32::consts::PI / 40.0;
    (angle + if clockwise { -step } else { step }).rem_euclid(std::f32::consts::TAU)
}

// Only the Aura supplies damage. The Flesh Hunter also casts plain 25373 before
// its independent SetHealth in ruins_of_ahnqiraj.cpp. Never change that template.
fn consume_request(
    holder: u64,
    level: u8,
    caster: u64,
    maximum: u32,
    effect: &mut crate::SpellEffect,
) -> CastRequest {
    effect.kind = super::E_DAMAGE;
    effect.base_points = (maximum / 10) as i32;
    CastRequest {
        original_caster: Some(caster),
        ..CastRequest::new(holder, 25373, level, holder)
    }
}

fn consume(ctx: &ReducerContext, aura: &Aura, unit: &WorldEntity) -> Result<(), String> {
    let mut child = super::LoadedSpell::load(ctx, 25373)?;
    let [effect] = child.effects.as_mut_slice() else {
        return Err("Consume needs one leech effect".into());
    };
    let request = consume_request(
        unit.guid,
        unit.level as u8,
        aura.caster_guid,
        unit.max_health,
        effect,
    );
    let origin = CastOrigin::AuraTriggered {
        source_spell: aura.spell_id,
        raising_spell: 0,
        added_points: 0,
    };
    cast_triggered_with_origin(ctx, &request, &child, origin).map_err(String::from)
}

pub(super) fn missing_child(ctx: &ReducerContext, aura: &Aura, mut unit: WorldEntity) {
    let guid = unit.guid;
    let level = unit.level as u8;
    let (child, amount) = match aura.spell_id {
        22842 | 22895 | 22896 => {
            // Frenzied Regeneration consumes tenths of a rage point.
            let rage = unit.spendable_power(RAGE).min(100);
            unit.spend_power(RAGE, rage);
            unit.update(ctx);
            (
                22845,
                bonuses::round_damage(ctx, guid, rage as f32 * aura.amount as f32 / 10.0),
            )
        }
        23493 => {
            unit.health = unit
                .health
                .saturating_add(unit.max_health / 10)
                .min(unit.max_health);
            if let Some(mana) = unit.pool(MANA) {
                unit.gain_power(MANA, mana.max / 10);
            }
            unit.update(ctx);
            return;
        }
        25371 => {
            if aura.caster_guid != 0 {
                if let Err(err) = consume(ctx, aura, &unit) {
                    log::info!("Consume failed for {guid}: {err}");
                }
            }
            return;
        }
        26009 | 26136 => {
            let angle = rotated(
                crate::world::position(ctx, &unit).orientation,
                aura.spell_id == 26136,
            );
            if unit.is_player() {
                unit.turn(angle);
            } else {
                crate::creatures::leg::face(ctx, &mut unit, angle);
            }
            unit.update(ctx);
            if let Err(err) = cast_triggered(ctx, guid, 26029, level, guid) {
                log::info!("rotation trigger failed for {guid}: {err}");
            }
            return;
        }
        27746 => {
            pay_ten_mana(ctx, aura, unit);
            return;
        }
        27747 => {
            let gain = tank_refill(unit.spendable_power(MANA));
            if gain > 0 {
                unit.gain_power(MANA, gain);
                unit.update(ctx);
            }
            return;
        }
        27808 => (29879, frost_blast(unit.max_health)),
        27819 => {
            let burned = unit.spendable_power(MANA) / 2;
            unit.spend_power(MANA, burned);
            unit.update(ctx);
            (27820, burned as i32)
        }
        _ => return,
    };
    let mut request = CastRequest::new(guid, child, level, guid);
    if aura.spell_id == 27808 && aura.caster_guid != 0 {
        request.original_caster = Some(aura.caster_guid);
    }
    let origin = CastOrigin::AuraTriggered {
        source_spell: aura.spell_id,
        raising_spell: 0,
        added_points: 0,
    };
    if let Err(err) = custom_cast(ctx, request, origin, amount) {
        log::info!("periodic child {child} failed for {guid}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consume_holder_casts_on_itself_with_the_aura_casters_damage_credit() {
        let mut effect = crate::SpellEffect::blank(25373, 0);
        for (maximum, points) in [(109, 10), (200, 20), (9, 0)] {
            let cast = consume_request(7, 60, 42, maximum, &mut effect);
            assert_eq!(
                (cast.caster_guid, cast.target_guid, cast.spell_id),
                (7, 7, 25373)
            );
            assert_eq!(cast.original_caster, Some(42));
            assert_eq!(
                (effect.kind, effect.base_points),
                (crate::spell::E_DAMAGE, points)
            );
        }
    }

    #[test]
    fn frost_blast_rounds_down_after_scaling_maximum_health() {
        assert_eq!(frost_blast(199), 51);
        assert_eq!(frost_blast(u32::MAX), 1_116_691_496);
    }
    #[test]
    fn steam_tank_never_drains_or_refills_past_one_hundred() {
        for (mana, gain) in [(0, 10), (90, 10), (91, 9), (99, 1), (100, 0), (120, 0)] {
            assert_eq!(tank_refill(mana), gain);
        }
    }

    #[test]
    fn rotation_wraps_in_both_directions() {
        use std::f32::consts::{PI, TAU};
        let step = PI / 40.0;
        assert!((rotated(0.0, true) - (TAU - step)).abs() < 1e-6);
        assert!((rotated(TAU - step / 2.0, false) - step / 2.0).abs() < 1e-6);
    }
}
