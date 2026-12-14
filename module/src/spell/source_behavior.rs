use lyracore_shared::spell_custom as custom;
use spacetimedb::ReducerContext;

use super::{
    bonuses, shed_auras, CastGateRefusal, CastRefusalKind, CastRefusalReason, A_FLAG,
    A_PERIODIC_DAMAGE, A_PERIODIC_HEAL, A_PERIODIC_TRIGGER, CAST_FLAG_CHANNELED, RESIST_ARMOR,
};
use crate::game_world_entity;
use crate::{game_aura, game_spell, game_spell_effect, Aura, Spell};

pub(crate) fn bonus_magnitude(points: i32, power: i32, coefficient: f32, flags: u32) -> i32 {
    if flags & custom::FIXED_DAMAGE != 0 {
        points
    } else if coefficient >= 0.0 {
        points.saturating_add((power as f32 * coefficient) as i32)
    } else {
        points
    }
}

/// Snapshot the roll, since EffectPowerBurn can increase the amount after launch.
#[derive(Clone, Copy, Default)]
pub(crate) struct MitigationRoll {
    pub(crate) block_value: u32,
    pub(crate) quarters: i8,
    pub(crate) dither: u32,
}

impl MitigationRoll {
    pub(crate) fn apply(self, damage: u32) -> SpellMitigation {
        let blocked = self.block_value.min(damage);
        let before_resist = damage.saturating_sub(blocked).min(i32::MAX as u32) as i32;
        let after_resist =
            super::rolls::damage_after_resistance(before_resist, self.quarters, self.dither);
        SpellMitigation {
            after_resist,
            resisted: before_resist.saturating_sub(after_resist).max(0) as u32,
            blocked,
        }
    }
}

/// A direct spell hit after armor, the partial block and the resist, before absorb.
pub(crate) struct SpellMitigation {
    pub(crate) after_resist: i32,
    pub(crate) resisted: u32,
    pub(crate) blocked: u32,
}

// vmangos CalculateSpellDamage applies armor; CalculateAbsorbResistBlock blocks before the resist.
pub(crate) fn mitigate_spell(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster: u64,
    target: u64,
    mut damage: f32,
) -> (u32, MitigationRoll) {
    let entities = ctx.db.game_world_entity();
    let units = entities
        .guid()
        .find(caster)
        .zip(entities.guid().find(target));
    if hdr.school_mask & RESIST_ARMOR != 0
        && hdr.custom_flags & custom::IGNORE_ARMOR == 0
        && damage > 0.0
    {
        if let Some((caster, target)) = &units {
            let percent = crate::combat::armor_mitigation_pct(
                super::armor_against(ctx, caster.guid, target),
                caster.level,
            );
            // vmangos CalcArmorReducedDamage truncates before and after armor and floors at 1.
            damage = crate::combat::armor_mitigated((damage as u32).max(1), percent) as f32;
        }
    }
    let before_block = bonuses::round_damage(ctx, target, damage).max(0) as u32;
    // vmangos rolls every spell's partial block with the main-hand weapon skill (BASE_ATTACK).
    let level = units.as_ref().map_or(0, |(caster, _)| caster.level);
    let blocks = units.filter(|_| caster != target);
    // Keep the entire block value even if the launch damage alone would cap it.
    let block_value = blocks.map_or(0, |(caster, target)| {
        crate::combat::block_cast_spell(
            ctx,
            &caster,
            &target,
            hdr,
            crate::combat::AttackType::Melee,
            u32::MAX,
        )
        .1
    });
    // A burn can exceed the shield even when it blocks the entire launch amount.
    let (quarters, dither) = if before_block > block_value
        || (before_block > 0
            && hdr.speed_yps > 0.0
            && ctx
                .db
                .game_spell_effect()
                .by_spell()
                .filter(&hdr.spell_id)
                .any(|effect| effect.kind == super::E_POWER_BURN))
    {
        super::resist::resistance_roll(
            ctx,
            target,
            hdr.school_mask,
            (caster, level),
            hdr.spell_id,
            false,
        )
    } else {
        (0, 0)
    };
    (
        before_block,
        MitigationRoll {
            block_value,
            quarters,
            dither,
        },
    )
}

pub(crate) fn aura_casters_coexist(hdr: &Spell, kind: u8) -> bool {
    hdr.custom_flags & custom::ALLOW_STACK_BETWEEN_CASTER == 0
        && (hdr.custom_flags & custom::SEPARATE_AURA_PER_CASTER != 0
            || hdr.cast_flags & CAST_FLAG_CHANNELED != 0
            || matches!(kind, A_PERIODIC_DAMAGE | A_PERIODIC_HEAL | A_FLAG))
}

/// Whether casters share one stacking Aura of the spell on a unit.
pub(crate) fn stacks_across_casters(hdr: &Spell) -> bool {
    hdr.custom_flags & custom::ALLOW_STACK_BETWEEN_CASTER != 0 && hdr.max_stacks > 0
}

pub(crate) fn finish_aura_apply(ctx: &ReducerContext, hdr: &Spell, caster: u64, target: u64) {
    super::shaman::on_apply(ctx, hdr, caster);
    if hdr.custom_flags & custom::SINGLE_TARGET_AURA != 0 {
        let spells = ctx.db.game_spell();
        let displaced = ctx
            .db
            .game_aura()
            .by_caster()
            .filter(&caster)
            .filter(|aura| {
                aura.target_guid != target
                    && spells.spell_id().find(aura.spell_id).is_some_and(|old| {
                        old.custom_flags & custom::SINGLE_TARGET_AURA != 0
                            && custom::single_target_conflicts(
                                hdr.single_target_key,
                                old.single_target_key,
                            )
                    })
            })
            .collect();
        shed_auras(ctx, displaced);
    }
    if hdr.custom_flags & custom::AURA_APPLY_BREAKS_STEALTH != 0 {
        shed_auras(
            ctx,
            super::tables::stealth_spell_auras(ctx, target, hdr.spell_id),
        );
    }
}

/// The single-target Auras the unit cast on other units and those other units cast on it.
pub(crate) fn single_target_auras_across(ctx: &ReducerContext, unit: u64) -> Vec<Aura> {
    let spells = ctx.db.game_spell();
    let auras = ctx.db.game_aura();
    let cast_on_others = auras
        .by_caster()
        .filter(&unit)
        .filter(|a| a.target_guid != unit);
    let held_from_others = auras
        .by_target()
        .filter(&unit)
        .filter(|a| a.caster_guid != unit);
    cast_on_others
        .chain(held_from_others)
        .filter(|a| {
            spells
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|s| s.custom_flags & custom::SINGLE_TARGET_AURA != 0)
        })
        .collect()
}

/// vmangos HunterWyvernStingScript::OnAfterApply runs on every removal of effect zero.
pub(super) fn wyvern_sting_removed(ctx: &ReducerContext, aura: &Aura) {
    let damage = match aura.spell_id {
        19386 => 24131,
        24132 => 24134,
        24133 => 24135,
        _ => return,
    };
    if aura.effect_id != lyracore_package_delta::packed_spell_effect_id(aura.spell_id, 0) {
        return;
    }
    let Some(caster) = ctx.db.game_world_entity().guid().find(aura.caster_guid) else {
        return;
    };
    if !caster.is_player() {
        return;
    }
    if let Err(err) = super::cast_aura_triggered(
        ctx,
        aura.spell_id,
        caster.guid,
        damage,
        caster.level as u8,
        aura.target_guid,
        0,
    ) {
        spacetimedb::log::info!(
            "Wyvern Sting: failed to cast {damage} on {}: {err}",
            aura.target_guid
        );
    }
}

/// vmangos `RemoveAurasAtReset`; a template may keep its positive Auras.
pub(crate) fn remove_auras_on_evade(ctx: &ReducerContext, unit: u64) {
    let spells = ctx.db.game_spell();
    let keeps_positive = crate::creatures::keeps_positive_auras_on_evade(ctx, unit);
    let shed = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&unit)
        .filter(|a| {
            let spell = spells.spell_id().find(a.spell_id);
            if keeps_positive {
                return spell.is_some_and(|s| s.negative());
            }
            let player_buff = a.slot < 32
                && a.expires_at.to_micros_since_unix_epoch() != i64::MAX
                && crate::helpers::character_by_guid(ctx, a.caster_guid).is_some();
            !player_buff && spell.is_none_or(|s| s.custom_flags & custom::NOT_REMOVED_ON_EVADE == 0)
        })
        .collect();
    shed_auras(ctx, shed);
}

pub(crate) fn channel_target_in_range(
    ctx: &ReducerContext,
    aura: &Aura,
    spell: Option<&Spell>,
) -> bool {
    let Some(hdr) = spell else {
        // Frozen effects remain valid after their catalogue row is removed.
        return true;
    };
    if hdr.cast_flags & CAST_FLAG_CHANNELED == 0 {
        return true;
    }
    channel_range_target(aura)
        .is_none_or(|target| channel_in_range(ctx, hdr, aura.caster_guid, target))
}

// Only the channel target counts. A periodic trigger can carry it on the caster.
pub(super) fn channel_range_target(aura: &Aura) -> Option<u64> {
    if aura.channel_target == 0 {
        Some(aura.target_guid)
    } else if aura.target_guid == aura.channel_target || aura.eff_kind == A_PERIODIC_TRIGGER {
        Some(aura.channel_target)
    } else {
        None
    }
}

fn channel_in_range(ctx: &ReducerContext, hdr: &Spell, caster: u64, target: u64) -> bool {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (entities.guid().find(caster), entities.guid().find(target))
    else {
        return false;
    };
    if caster.dead
        || target.dead
        || caster.map_id != target.map_id
        || caster.instance_id != target.instance_id
    {
        return false;
    }
    if hdr.custom_flags & custom::CHAN_NO_DIST_LIMIT != 0 || caster.guid == target.guid {
        return true;
    }
    let limit =
        if crate::combat::relation(ctx, &target, &caster) == crate::combat::Relation::Hostile {
            hdr.range_yd as f32 * 1.33
        } else {
            hdr.range_yd as f32 + 1.25
        };
    let limit = modified_range(ctx, &caster, hdr, limit);
    let reach = crate::combat::reach::combat_reach(ctx, &caster)
        + crate::combat::reach::combat_reach(ctx, &target);
    (crate::world::distance_sq(ctx, &caster, &target).sqrt() - reach).max(0.0) <= limit
}

/// Spell::CheckRange modifies the base range. SpellAuraHolder::Update modifies
/// the channel limit including its leeway. Both keep fractional yards.
pub(super) fn modified_range(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    hdr: &Spell,
    base: f32,
) -> f32 {
    const SPELLMOD_RANGE: i32 = 5;
    let owner = if caster.is_player() {
        caster.guid
    } else if caster.has_character_owner()
        && (crate::creatures::pet::is_pet_guid(caster.guid, caster.owner_guid)
            || crate::combat::is_totem(ctx, caster))
    {
        caster.owner_guid
    } else {
        return base;
    };
    let (flat, pct) = super::spell_mod(ctx, owner, SPELLMOD_RANGE, hdr);
    range_with_modifiers(base, flat, pct)
}

fn range_with_modifiers(base: f32, flat: i32, pct: i32) -> f32 {
    let flat = flat as f32;
    let diff = (base + flat) * pct as f32 / 100.0 + flat;
    base + diff
}

pub(crate) fn check_target_level(minimum: u32, actual: u32) -> Result<(), CastGateRefusal> {
    if actual < minimum {
        Err(CastGateRefusal::new(
            CastRefusalKind::TargetLevelTooLow,
            CastRefusalReason::TargetLevelTooLow,
            format!("target requires level {minimum}, has {actual}"),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spell::A_MOD_STAT;

    #[test]
    fn range_keeps_fractional_yards_and_scales_flat_bonuses() {
        assert_eq!(range_with_modifiers(30.0, 5, 15), 40.25);
        assert_eq!(range_with_modifiers(21.25, 0, 20), 25.5);
        assert_eq!(range_with_modifiers(30.0, -5, -10), 22.5);
    }

    #[test]
    fn explicit_coefficients_scale_the_bonus_and_zero_or_negative_add_none() {
        assert_eq!(bonus_magnitude(10, 100, 0.5, 0), 60);
        assert_eq!(bonus_magnitude(10, 100, 0.0, 0), 10);
        assert_eq!(bonus_magnitude(10, 100, -1.0, 0), 10);
    }

    #[test]
    fn fixed_damage_and_healing_ignore_explicit_and_fallback_bonuses() {
        for coefficient in [-1.0, 0.75] {
            assert_eq!(
                bonus_magnitude(25, 1000, coefficient, custom::FIXED_DAMAGE),
                25
            );
        }
    }

    #[test]
    fn minimum_target_level_returns_a_typed_refusal_at_the_boundary() {
        assert!(check_target_level(0, 1).is_ok());
        assert!(check_target_level(10, 10).is_ok());
        assert_eq!(
            check_target_level(10, 9).unwrap_err().refusal.kind,
            CastRefusalKind::TargetLevelTooLow
        );
    }

    #[test]
    fn cross_caster_stacks_override_separate_slots_but_ordinary_dots_coexist() {
        let mut hdr = crate::Spell::blank(1, "test");
        assert!(aura_casters_coexist(&hdr, A_PERIODIC_DAMAGE));
        assert!(!aura_casters_coexist(&hdr, A_MOD_STAT));
        hdr.custom_flags = custom::SEPARATE_AURA_PER_CASTER;
        assert!(aura_casters_coexist(&hdr, A_MOD_STAT));
        hdr.custom_flags |= custom::ALLOW_STACK_BETWEEN_CASTER;
        assert!(!aura_casters_coexist(&hdr, A_MOD_STAT));
        assert!(!aura_casters_coexist(&hdr, A_PERIODIC_DAMAGE));
    }
}
