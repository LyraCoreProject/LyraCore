use lyracore_shared::packing::power_type::ENERGY;
use lyracore_shared::spell::taxonomy::SPELL_FAMILY_DRUID;
use spacetimedb::ReducerContext;

use crate::spell::{auras_on, shed_auras, CastGateRefusal, CastRefusalReason, A_PERIODIC_HEAL};
use crate::{game_spell, Aura, SpellEffect};

// CastCustomSpell receives bp0 only. Older templates put the armor aura
// in slot one, where its imported points must survive both forms.
pub(crate) fn enrage_points(dire_bear: bool, index: u8, imported: i32) -> i32 {
    match (index, dire_bear) {
        (0, true) => -16,
        (0, false) => -27,
        _ => imported,
    }
}

const SWIFTMEND: u32 = 18562;
const REJUVENATION: u64 = 0x10;
const REGROWTH: u64 = 0x40;

// Build 5875 DmgMultiplier[0]. The combo and attack power shares are already in points.
fn bite_multiplier(rank: u32) -> Option<f32> {
    match rank {
        22568 => Some(1.0),
        22827 => Some(1.5),
        22828 => Some(2.0),
        22829 => Some(2.5),
        31018 => Some(2.7),
        _ => None,
    }
}

// Ferocious Bite spends the energy left after the ordinary cost only on a landed hit.
pub(super) fn bite_points(
    ctx: &ReducerContext,
    caster_guid: u64,
    effect: &SpellEffect,
    points: i32,
) -> i32 {
    let Some(rate) = bite_multiplier(effect.spell_id) else {
        return points;
    };
    let Ok(mut caster) = crate::helpers::live_entity(ctx, caster_guid) else {
        return points;
    };
    if effect.effect_index != 0 || !caster.is_player() {
        return points;
    }
    let energy = caster.spendable_power(ENERGY);
    if energy > 0 {
        caster.spend_power(ENERGY, energy);
        caster.update(ctx);
    }
    points.saturating_add((energy as f32 * rate) as i32)
}

// Swiftmend may consume another Druid's heal. Its full tick count applies even near expiry.
fn shortest_heal(ctx: &ReducerContext, target: u64) -> Option<(Aura, i32)> {
    auras_on(ctx, target)
        .filter(|a| a.eff_kind == A_PERIODIC_HEAL)
        .filter_map(|a| {
            let spell = ctx.db.game_spell().spell_id().find(a.spell_id)?;
            if spell.family_name != SPELL_FAMILY_DRUID {
                return None;
            }
            let ticks = if spell.family_flags & REJUVENATION != 0 {
                4
            } else if spell.family_flags & REGROWTH != 0 {
                6
            } else {
                return None;
            };
            Some((a, ticks))
        })
        .min_by_key(|(a, _)| (a.expires_at.to_micros_since_unix_epoch(), a.id))
}

pub(super) fn check_target(
    ctx: &ReducerContext,
    spell_id: u32,
    target: u64,
) -> Result<(), CastGateRefusal> {
    if spell_id == SWIFTMEND && shortest_heal(ctx, target).is_none() {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetAuraState,
            format!("Swiftmend requires Regrowth or Rejuvenation on unit {target}"),
        ));
    }
    Ok(())
}

pub(super) fn heal_points(
    ctx: &ReducerContext,
    target: u64,
    effect: &SpellEffect,
    points: i32,
) -> Option<i32> {
    if effect.spell_id != SWIFTMEND || effect.effect_index != 0 {
        return Some(points);
    }
    let (heal, ticks) = shortest_heal(ctx, target)?;
    shed_auras(
        ctx,
        auras_on(ctx, target)
            .filter(|a| a.spell_id == heal.spell_id)
            .collect(),
    );
    Some(points.saturating_add(heal.amount.saturating_mul(ticks)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ferocious_bite_uses_the_multiplier_of_each_rank() {
        assert_eq!(
            [22568, 22827, 22828, 22829, 31018, 1079].map(bite_multiplier),
            [Some(1.0), Some(1.5), Some(2.0), Some(2.5), Some(2.7), None]
        );
    }
}
