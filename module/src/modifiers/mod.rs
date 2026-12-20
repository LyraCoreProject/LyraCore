pub(crate) mod pools;
mod resistance;
mod speed;
mod stats;

use lyracore_shared::spell::taxonomy::{
    A_COMBAT_HEALTH_REGEN_PCT, A_FLAG, A_MOD_COMBAT, A_MOD_DETECT_RANGE, A_MOD_POWER_REGEN_PCT,
    A_STEALTH,
};
use spacetimedb::ReducerContext;

use crate::spell::auras_on;
use crate::Aura;

pub(crate) use resistance::{
    effective_armor, effective_resistance, moves_armor, resistance_bonus, resistance_values,
    ResistanceItem,
};
pub(crate) use speed::{
    base_run_speed, cast_speed_multiplier, cast_speed_percents, creature_run_speed,
    creature_speeds, creature_walk_speed, effective_move_speed, holds_in_place,
    move_speed_with_pct, moves_run_speed, moves_swing_speed, ranged_swing_speed_percents,
    run_speed, swim_speed, swing_speed_percents,
};
pub(crate) use stats::{
    effective_stat, is_predatory_strikes, moves_sheet, moves_vitals, sheet_stat_bonuses,
    stat_from_base, VITALS_STATS,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct AuraAmount {
    pub(crate) kind: u8,
    pub(crate) parameter: i32,
    pub(crate) amount: i32,
    pub(crate) stacks: u8,
    pub(crate) p1: i32,
}

impl AuraAmount {
    pub(crate) fn total(self) -> i32 {
        stacked_amount(self.amount, self.stacks)
    }
}

impl From<&Aura> for AuraAmount {
    fn from(aura: &Aura) -> Self {
        Self {
            kind: aura.eff_kind,
            parameter: aura.eff_p0,
            amount: aura.amount,
            stacks: aura.stacks,
            p1: aura.eff_p1,
        }
    }
}

// Legacy zero-stack rows contribute once.
pub(crate) fn stacked_amount(amount: i32, stacks: u8) -> i32 {
    amount * i32::from(stacks.max(1))
}

pub(crate) fn aura_amounts(
    ctx: &ReducerContext,
    unit_guid: u64,
) -> impl Iterator<Item = AuraAmount> {
    auras_on(ctx, unit_guid).map(|aura| AuraAmount::from(&aura))
}

pub(crate) fn aura_total(
    ctx: &ReducerContext,
    unit_guid: u64,
    pred: impl Fn(&Aura) -> bool,
) -> i32 {
    auras_on(ctx, unit_guid)
        .filter(|aura| pred(aura))
        .map(|aura| AuraAmount::from(&aura).total())
        .sum()
}

// Aura::CheckExclusiveWith compares misc value, item type and sign within
// one aura type. Keep all holders so removal exposes the next strongest.
pub(crate) fn applied_modifiers<T>(
    auras: impl Iterator<Item = T>,
    describe: impl Fn(&T) -> AuraAmount,
) -> impl Iterator<Item = T> {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_DAMAGE_DONE_FLAT, A_MOD_STAT, COMBAT_ATTACK_POWER, COMBAT_ATTACK_POWER_PCT,
        COMBAT_RANGED_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER_PCT,
    };
    let mut winners = std::collections::BTreeMap::new();
    let mut auras = auras.fuse();
    std::iter::from_fn(move || {
        for holder in auras.by_ref() {
            let aura = describe(&holder);
            // Other aura types use p1 for unrelated values such as a school mask.
            let competes = match aura.kind {
                A_MOD_STAT | A_MOD_DAMAGE_DONE_FLAT => true,
                A_MOD_COMBAT => [
                    COMBAT_ATTACK_POWER,
                    COMBAT_RANGED_ATTACK_POWER,
                    COMBAT_ATTACK_POWER_PCT,
                    COMBAT_RANGED_ATTACK_POWER_PCT,
                ]
                .into_iter()
                .any(|field| i32::from(field) == aura.parameter),
                _ => false,
            };
            if aura.p1 == 0 || !competes {
                return Some(holder);
            }
            let amount = aura.total();
            let key = (aura.kind, aura.parameter, aura.p1, amount > 0);
            if winners
                .get(&key)
                .is_none_or(|(best, _)| amount.unsigned_abs() > *best)
            {
                winners.insert(key, (amount.unsigned_abs(), holder));
            }
        }
        winners.pop_first().map(|(_, (_, holder))| holder)
    })
}

pub(crate) fn combat_amounts(
    ctx: &ReducerContext,
    unit_guid: u64,
    field: u8,
) -> impl Iterator<Item = i32> {
    let modifiers = aura_amounts(ctx, unit_guid)
        .filter(move |a| a.kind == A_MOD_COMBAT && a.parameter == i32::from(field));
    applied_modifiers(modifiers, |a| *a).map(AuraAmount::total)
}

pub(crate) fn combat_field_bonus(ctx: &ReducerContext, unit_guid: u64, field: u8) -> i32 {
    combat_amounts(ctx, unit_guid, field).sum()
}

/// vmangos AP_MOD_PCT minus 1: percent Auras multiply, as `power_regen_rate` compounds.
pub(crate) fn attack_power_multiplier(ctx: &ReducerContext, unit_guid: u64, field: u8) -> f32 {
    compound_regen_rate(combat_amounts(ctx, unit_guid, field)) as f32 - 1.0
}

pub(crate) fn combat_health_regen_pct(ctx: &ReducerContext, unit_guid: u64) -> i32 {
    aura_total(ctx, unit_guid, |a| a.eff_kind == A_COMBAT_HEALTH_REGEN_PCT)
}

// A_FLAG retains the Spell.dbc aura type in p1.
const STEALTH: i32 = 16;
const STEALTH_DETECT: i32 = 17;
const DETECTED_RANGE: i32 = 152;
const STEALTH_LEVEL: i32 = 154;

pub(crate) fn detection(auras: impl Iterator<Item = AuraAmount>, level: u32) -> (f32, i32) {
    let mut range = 0;
    let mut skill = 0;
    for aura in auras {
        match (aura.kind, aura.p1) {
            (A_MOD_DETECT_RANGE, _) if aura.parameter >= level as i32 => range += aura.total(),
            (A_FLAG, STEALTH_DETECT) if aura.parameter == 0 => skill += aura.total(),
            _ => {}
        }
    }
    (range as f32, skill)
}

pub(crate) fn concealment(auras: impl Iterator<Item = AuraAmount>) -> (f32, Option<i32>) {
    let mut range = 0;
    let mut skill = None;
    let mut bonus = 0;
    for aura in auras {
        match (aura.kind, aura.p1) {
            (A_STEALTH, _) | (A_FLAG, STEALTH) => *skill.get_or_insert(0) += aura.total(),
            (A_FLAG, STEALTH_LEVEL) => bonus += aura.total(),
            (A_FLAG, DETECTED_RANGE) => range += aura.total(),
            _ => {}
        }
    }
    (range as f32, skill.map(|value| value + bonus))
}

// 1.0 leaves the base regeneration unchanged.
pub(crate) fn power_regen_rate(ctx: &ReducerContext, unit_guid: u64, power_type: u8) -> f64 {
    compound_regen_rate(
        auras_on(ctx, unit_guid)
            .filter(|a| {
                a.eff_kind == A_MOD_POWER_REGEN_PCT
                    && a.eff_p0 == i32::from(power_type)
                    && !crate::spell::is_due_for_expiry(
                        a.eff_kind,
                        a.expires_at,
                        crate::time::now(ctx),
                    )
            })
            .map(|a| AuraAmount::from(&a).total()),
    )
}

fn percent_factor(percent: i32) -> f32 {
    // vmangos ApplyPercentModFloatVar keeps a -100 percent modifier from zeroing the unit modifier.
    let percent = if percent == -100 {
        -99.99
    } else {
        percent as f32
    };
    (100.0 + percent) / 100.0
}

// Each aura multiplies the rate, as cmangos `GetTotalAuraMultiplierByMiscValue` does.
fn compound_regen_rate(amounts: impl Iterator<Item = i32>) -> f64 {
    amounts.fold(1.0, |rate, amount| {
        rate * (100.0 + f64::from(amount)).max(0.0) / 100.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_modifiers_compete_by_mask_item_type_and_sign_after_stacking() {
        use lyracore_shared::spell::taxonomy::{A_MOD_DAMAGE_DONE_FLAT, COMBAT_ATTACK_POWER_PCT};
        let damage = |parameter, p1, amount, stacks| AuraAmount {
            kind: A_MOD_DAMAGE_DONE_FLAT,
            parameter,
            amount,
            stacks,
            p1,
        };
        let modifiers = [
            damage(1, 1, -20, 1), // Hex of Weakness
            damage(1, 1, -31, 1), // Curse of Weakness
            damage(1, 1, 15, 3),
            damage(1, 1, 40, 1),
            damage(1, 0, 3, 1),
            damage(1, 2, 2, 1),
            damage(127, 1, 8, 1),
        ];
        let sum = |rows: &[AuraAmount]| {
            applied_modifiers(rows.iter().copied(), |a| *a)
                .map(AuraAmount::total)
                .sum::<i32>()
        };
        assert_eq!(sum(&modifiers), -31 + 45 + 3 + 2 + 8);
        assert_eq!(sum(&modifiers[..1]), -20);
        let percent = |amount, p1| AuraAmount {
            kind: A_MOD_COMBAT,
            parameter: COMBAT_ATTACK_POWER_PCT.into(),
            amount,
            stacks: 1,
            p1,
        };
        let bonuses = [percent(10, 1), percent(25, 1), percent(20, 0)];
        assert_eq!(
            compound_regen_rate(
                applied_modifiers(bonuses.into_iter(), |a| *a).map(AuraAmount::total)
            ),
            1.5
        );
    }

    #[test]
    fn concealment_needs_a_stealth_aura_and_counts_stacked_skill_bonuses() {
        let bonus = AuraAmount {
            kind: A_FLAG,
            parameter: 0,
            amount: 3,
            stacks: 2,
            p1: STEALTH_LEVEL,
        };
        let range = AuraAmount {
            p1: DETECTED_RANGE,
            amount: -2,
            ..bonus
        };
        assert_eq!(concealment([bonus, range].into_iter()), (-4.0, None));
        for (kind, p1) in [(A_FLAG, STEALTH), (A_STEALTH, 0)] {
            let stealth = AuraAmount {
                kind,
                p1,
                amount: 50,
                stacks: 1,
                ..bonus
            };
            assert_eq!(concealment([bonus, stealth].into_iter()), (0.0, Some(56)));
        }
    }

    #[test]
    fn detection_respects_the_spell_level_limit_and_stealth_type() {
        let soothe = AuraAmount {
            kind: A_MOD_DETECT_RANGE,
            parameter: 40,
            amount: -10,
            stacks: 1,
            p1: 0,
        };
        let detect = AuraAmount {
            kind: A_FLAG,
            parameter: 0,
            amount: 5,
            stacks: 1,
            p1: STEALTH_DETECT,
        };
        let other = AuraAmount {
            parameter: 1,
            ..detect
        };
        assert_eq!(
            detection([soothe, detect, other].into_iter(), 40),
            (-10.0, 5)
        );
        assert_eq!(detection([soothe, other].into_iter(), 41), (0.0, 0));
    }

    #[test]
    fn power_regen_auras_multiply_in_any_order_and_floor_at_zero() {
        assert_eq!(compound_regen_rate([].into_iter()), 1.0);
        assert_eq!(compound_regen_rate([100].into_iter()), 2.0);
        assert_eq!(compound_regen_rate([100, 50].into_iter()), 3.0);
        assert_eq!(compound_regen_rate([-150].into_iter()), 0.0);
        let energy = |amounts: [i32; 3]| (20.0 * compound_regen_rate(amounts.into_iter())) as u32;
        assert_eq!(energy([-25, -10, 100]), 27);
        assert_eq!(energy([100, -25, -10]), 27);
        assert_eq!(energy([-10, 100, -25]), 27);
    }

    #[test]
    fn stacked_amount_compounds_with_stacks() {
        assert_eq!(stacked_amount(-90, 5), -450);
        assert_eq!(stacked_amount(-90, 1), -90);
        assert_eq!(stacked_amount(50, 1), 50);
        assert_eq!(stacked_amount(50, 0), 50);
    }
}
