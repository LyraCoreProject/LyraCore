use std::collections::HashMap;

use spacetimedb::ReducerContext;

use super::{healed_value, spell_mod, A_PERIODIC_DAMAGE};
use crate::{game_spell, Aura, WorldEntity};

// vmangos SpellModOp SPELLMOD_MULTIPLE_VALUE.
const SPELLMOD_OP_MULTIPLE_VALUE: i32 = 27;

// A leech Aura holds its multiple value in hundredths in `eff_p1`; docs/schema.md#health-leech-auras.
pub(super) fn is_leech(aura: &Aura) -> bool {
    aura.eff_p1 > 0
}

fn heal_for_damage(dealt: u32, multiplier: f32) -> u32 {
    (dealt as f32 * multiplier) as u32
}

fn multiplier(ctx: &ReducerContext, aura: &Aura, base: f32) -> f32 {
    effect_multiple(ctx, aura.spell_id, aura.caster_guid, base)
}

/// The spell's EffectMultipleValue after the caster's SPELLMOD_MULTIPLE_VALUE modifiers.
pub(crate) fn effect_multiple(ctx: &ReducerContext, spell_id: u32, caster: u64, base: f32) -> f32 {
    let (flat, percent) = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .map_or((0, 0), |header| {
            spell_mod(ctx, caster, SPELLMOD_OP_MULTIPLE_VALUE, &header)
        });
    (base + flat as f32) * (100 + percent) as f32 / 100.0
}

/// vmangos `Aura::PeriodicTick` leech branch: heals the caster by `dealt` times the multiple and
/// adds the heal threat. Returns the amount healed before the health cap.
pub(super) fn heal_caster(
    ctx: &ReducerContext,
    aura: &Aura,
    caster: &WorldEntity,
    dealt: u32,
    health: &mut HashMap<u64, u32>,
) -> u32 {
    let heal = heal_for_damage(dealt, multiplier(ctx, aura, aura.eff_p1 as f32 / 100.0));
    let current = health.get(&caster.guid).copied().unwrap_or(caster.health);
    let healed = healed_value(
        current,
        caster.max_health,
        i32::try_from(heal).unwrap_or(i32::MAX),
    );
    health.insert(caster.guid, healed);
    crate::threat::add_spell_heal_threat(
        ctx,
        caster.guid,
        caster.guid,
        healed.saturating_sub(current),
        aura.spell_id,
        crate::threat::HealDelivery::Periodic,
    );
    heal
}

fn drain(current: &mut u32, amount: i32) -> u32 {
    let drained = (*current).min(amount.max(0) as u32);
    *current -= drained;
    drained
}

/// vmangos Aura::PeriodicTick drains the shown pool, but can pay the caster's reserve.
pub(super) fn drain_power(
    ctx: &ReducerContext,
    aura: &Aura,
    caster: &WorldEntity,
    target: &WorldEntity,
    shown: &mut HashMap<u64, u32>,
    reserve: &mut HashMap<u64, u32>,
) -> u32 {
    let power = target.power_type();
    let current = shown.entry(target.guid).or_insert(target.power);
    let drained = drain(current, aura.amount);
    let mut multiple = 0.0;
    if let Some(pool) = caster.pool(power).filter(|pool| pool.max > 0) {
        // A_PERIODIC_ENERGIZE p1 is -1 minus the gain multiplier in hundredths.
        multiple = multiplier(ctx, aura, (-1 - aura.eff_p1) as f32 / 100.0);
        let batch = if caster.power_type() == power {
            shown
        } else {
            reserve
        };
        let balance = batch.entry(caster.guid).or_insert(pool.current);
        let gain = ((drained as f32 * multiple) as u32).min(pool.max.saturating_sub(*balance));
        *balance += gain;
        if gain > 0 && !target.is_player() && caster.guid != target.guid {
            crate::threat::add_threat(
                ctx,
                target.guid,
                caster.guid,
                crate::threat::threat_from_damage(ctx, caster.guid, aura.spell_id, gain) / 2,
            );
        }
    }
    crate::native::spell::mana_leech(ctx, aura, power, drained, multiple);
    drained
}

/// The talent supplies the damage spell and effect, while the drain owns the tick and its log.
pub(super) fn improved_drain(
    aura: &Aura,
    drained: u32,
    talents: impl Iterator<Item = Aura>,
) -> Option<Aura> {
    let talent = talents
        .filter(|t| matches!(t.spell_id, 17864 | 18393) && t.effect_id & 3 == 0)
        .max_by_key(|t| t.spell_id)?;
    let fraction = if talent.spell_id == 18393 { 0.30 } else { 0.15 };
    Some(Aura {
        spell_id: talent.spell_id,
        effect_id: talent.effect_id,
        eff_kind: A_PERIODIC_DAMAGE,
        eff_p1: 0,
        amount: (drained as f32 * fraction) as i32,
        stacks: 1,
        ..aura.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::{drain, heal_for_damage};

    #[test]
    fn a_drain_uses_only_the_power_left_by_earlier_ticks() {
        let mut power = 50;
        assert_eq!(drain(&mut power, -10), 0);
        assert_eq!(drain(&mut power, 42), 42);
        assert_eq!(drain(&mut power, 42), 8);
        assert_eq!(drain(&mut power, 42), 0);
        assert_eq!(power, 0);
    }

    #[test]
    fn a_multiple_of_one_heals_the_damage_dealt() {
        assert_eq!(heal_for_damage(30, 1.0), 30);
    }

    #[test]
    fn the_heal_truncates_a_fractional_result() {
        assert_eq!(heal_for_damage(7, 0.5), 3);
        assert_eq!(heal_for_damage(30, 1.5), 45);
    }

    #[test]
    fn no_damage_dealt_heals_nothing() {
        assert_eq!(heal_for_damage(0, 25.0), 0);
    }
}
