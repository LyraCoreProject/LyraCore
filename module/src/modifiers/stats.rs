use lyracore_shared::spell::taxonomy::{
    A_DISARM, A_FLAG, A_MOD_COMBAT, A_MOD_DAMAGE_DONE_FLAT, A_MOD_DAMAGE_DONE_PCT, A_MOD_STAT,
    A_MOD_STAT_PCT, COMBAT_ATTACK_POWER, COMBAT_ATTACK_POWER_PCT, COMBAT_CRIT,
    COMBAT_RANGED_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER_PCT, STAT_AGI, STAT_ALL, STAT_INT,
    STAT_SPI, STAT_STA, STAT_STR,
};
use spacetimedb::ReducerContext;

use super::{aura_amounts, AuraAmount};
use crate::items::EquipStat;
use crate::WorldEntity;

// The inputs `recompute_vitals` and `recompute_sheet` read; `moves_*` must match them.
pub(crate) const VITALS_STATS: [u8; 3] = [STAT_STA, STAT_INT, STAT_SPI];
pub(crate) const SHEET_STATS: [u8; 5] = [STAT_STR, STAT_AGI, STAT_STA, STAT_INT, STAT_SPI];
const SHEET_COMBAT_FIELDS: [u8; 9] = [
    crate::spell::COMBAT_DEFENSE,
    crate::spell::COMBAT_DODGE,
    crate::spell::COMBAT_PARRY,
    crate::spell::COMBAT_BLOCK,
    COMBAT_ATTACK_POWER,
    COMBAT_RANGED_ATTACK_POWER,
    COMBAT_ATTACK_POWER_PCT,
    COMBAT_RANGED_ATTACK_POWER_PCT,
    COMBAT_CRIT,
];

// Spell rows carry no icon id; vmangos matches the Predatory Strikes dummy Aura by icon 1563.
const PREDATORY_STRIKES_SPELLS: [u32; 5] = [16972, 16974, 16975, 16976, 16977];

pub(crate) fn is_predatory_strikes(spell_id: u32, kind: u8) -> bool {
    kind == A_FLAG && PREDATORY_STRIKES_SPELLS.contains(&spell_id)
}

/// Base value plus flat aura and gear bonuses, scaled by the stat's percent auras.
pub(crate) fn effective_stat(ctx: &ReducerContext, unit: &WorldEntity, stat: u8) -> u32 {
    stat_with_auras(ctx, unit, stat, aura_amounts(ctx, unit.guid))
}

pub(super) fn stat_with_auras(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    stat: u8,
    auras: impl IntoIterator<Item = AuraAmount>,
) -> u32 {
    stat_value(
        base_stat(ctx, unit, stat),
        crate::items::equipped_stat_bonus(ctx, unit.guid, gear_stat(stat)),
        auras,
        stat,
    )
}

/// `base` plus the unit's flat aura and gear bonuses, scaled by the stat's percent auras.
pub(crate) fn stat_from_base(ctx: &ReducerContext, unit_guid: u64, base: u32, stat: u8) -> u32 {
    stat_value(
        base,
        crate::items::equipped_stat_bonus(ctx, unit_guid, gear_stat(stat)),
        aura_amounts(ctx, unit_guid),
        stat,
    )
}

// A Character's stored spirit is effective, so its base comes from the level table.
fn base_stat(ctx: &ReducerContext, unit: &WorldEntity, stat: u8) -> u32 {
    match stat {
        STAT_STR => unit.strength,
        STAT_AGI => unit.agility,
        STAT_STA => unit.stamina,
        STAT_INT => unit.intellect,
        _ if unit.is_player() => {
            let (race, class, _, _) = lyracore_shared::packing::unpack4(unit.unit_bytes_0);
            crate::stats::base_attributes_for(ctx, race, class, unit.level).4
        }
        _ => unit.spirit,
    }
}

fn gear_stat(stat: u8) -> EquipStat {
    match stat {
        STAT_STR => EquipStat::Strength,
        STAT_AGI => EquipStat::Agility,
        STAT_STA => EquipStat::Stamina,
        STAT_INT => EquipStat::Intellect,
        _ => EquipStat::Spirit,
    }
}

fn names_stat(parameter: i32, stat: u8) -> bool {
    parameter == i32::from(stat) || parameter == i32::from(STAT_ALL)
}

fn moves_stat(kind: u8, parameter: i32, stat: u8) -> bool {
    matches!(kind, A_MOD_STAT | A_MOD_STAT_PCT) && names_stat(parameter, stat)
}

fn flat_and_percent(
    gear: i32,
    auras: impl IntoIterator<Item = AuraAmount>,
    stat: u8,
) -> (i128, f32) {
    let (mut flat, mut factor) = (i128::from(gear), 1.0_f32);
    let modifiers = auras.into_iter().filter(|a| names_stat(a.parameter, stat));
    for aura in super::applied_modifiers(modifiers, |a| *a) {
        match aura.kind {
            A_MOD_STAT => flat += i128::from(aura.total()),
            A_MOD_STAT_PCT => factor *= super::percent_factor(aura.total()),
            _ => {}
        }
    }
    (flat, factor)
}

// vmangos `Unit::GetTotalStatValue`: percent stat auras scale the base, gear and flat aura sum.
fn stat_value(base: u32, gear: i32, auras: impl IntoIterator<Item = AuraAmount>, stat: u8) -> u32 {
    let (flat, factor) = flat_and_percent(gear, auras, stat);
    let total = i128::from(base) + flat;
    if factor == 1.0 {
        return total.clamp(0, i128::from(u32::MAX)) as u32;
    }
    (total as f32 * factor.max(0.0)) as u32
}

// vmangos `ApplyStatPercentBuffMod`: the sheet's bonus field scales the flat bonus, not the base.
#[cfg(test)]
fn sheet_bonus(gear: i32, auras: impl IntoIterator<Item = AuraAmount>, stat: u8) -> i32 {
    let (flat, factor) = flat_and_percent(gear, auras, stat);
    if factor == 1.0 {
        return flat.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32;
    }
    (flat as f32 * factor) as i32
}

/// Player.h:1506-1510 keeps signed flat contributions in separate words.
/// Resolve competing modifiers before splitting by sign.
pub(crate) fn sheet_stat_bonuses(ctx: &ReducerContext, unit: &WorldEntity) -> ([i32; 5], [i32; 5]) {
    let mut negative = crate::items::stat_penalties(ctx, unit.guid, SHEET_STATS.map(gear_stat));
    let auras: Vec<_> = aura_amounts(ctx, unit.guid).collect();
    let mut net = [0; 5];
    for (i, stat) in SHEET_STATS.into_iter().enumerate() {
        let gear = crate::items::equipped_stat_bonus(ctx, unit.guid, gear_stat(stat));
        let mut positive = gear.saturating_sub(negative[i]);
        let mut factor = 1.0;
        for aura in super::applied_modifiers(
            auras
                .iter()
                .copied()
                .filter(|a| names_stat(a.parameter, stat)),
            |a| *a,
        ) {
            match aura.kind {
                A_MOD_STAT if aura.total() < 0 => {
                    negative[i] = negative[i].saturating_add(aura.total())
                }
                A_MOD_STAT => positive = positive.saturating_add(aura.total()),
                A_MOD_STAT_PCT => factor *= super::percent_factor(aura.total()),
                _ => {}
            }
        }
        if factor != 1.0 {
            positive = (positive as f32 * factor) as i32;
            negative[i] = (negative[i] as f32 * factor) as i32;
        }
        net[i] = positive.saturating_add(negative[i]);
    }
    (net, negative)
}

pub(super) fn moves_agility(kind: u8, parameter: i32) -> bool {
    moves_stat(kind, parameter, STAT_AGI)
}

pub(super) fn moves_intellect(kind: u8, parameter: i32) -> bool {
    moves_stat(kind, parameter, STAT_INT)
}

pub(crate) fn moves_vitals(kind: u8, parameter: i32) -> bool {
    VITALS_STATS
        .into_iter()
        .any(|stat| moves_stat(kind, parameter, stat))
}

pub(crate) fn moves_sheet(spell_id: u32, kind: u8, parameter: i32) -> bool {
    is_predatory_strikes(spell_id, kind)
        || SHEET_STATS
            .into_iter()
            .any(|stat| moves_stat(kind, parameter, stat))
        || (kind == A_MOD_COMBAT
            && SHEET_COMBAT_FIELDS
                .into_iter()
                .any(|field| parameter == i32::from(field)))
        || super::moves_swing_speed(kind, parameter)
        || matches!(
            kind,
            A_DISARM | A_MOD_DAMAGE_DONE_FLAT | A_MOD_DAMAGE_DONE_PCT
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aura(kind: u8, stat: u8, amount: i32) -> AuraAmount {
        AuraAmount {
            kind,
            parameter: i32::from(stat),
            amount,
            stacks: 1,
            p1: 0,
        }
    }

    #[test]
    fn unscaled_spirit_keeps_integer_precision_past_the_float_mantissa() {
        assert_eq!(stat_value(0, i32::MAX, [], STAT_SPI), i32::MAX as u32);
        assert_eq!(stat_value(2, i32::MAX, [], STAT_SPI), 2_147_483_649);
        assert_eq!(stat_value(u32::MAX, 1, [], STAT_SPI), u32::MAX);
        assert_eq!(sheet_bonus(16_777_217, [], STAT_SPI), 16_777_217);
    }

    #[test]
    fn flat_stat_sums_base_aura_and_gear_and_clamps_at_zero() {
        assert_eq!(stat_value(23, 0, [], STAT_STR), 23);
        assert_eq!(
            stat_value(23, 7, [aura(A_MOD_STAT, STAT_STR, 5)], STAT_STR),
            35
        );
        assert_eq!(
            stat_value(10, 3, [aura(A_MOD_STAT, STAT_STR, -25)], STAT_STR),
            0
        );
        assert_eq!(
            stat_value(10, 0, [aura(A_MOD_STAT, STAT_AGI, 9)], STAT_STR),
            10
        );
    }

    #[test]
    fn mongoose_suppresses_only_matching_agility_bonuses_until_it_ends() {
        let exclusive = |stat, amount| AuraAmount {
            p1: 1,
            ..aura(A_MOD_STAT, stat, amount)
        };
        let scroll = exclusive(STAT_AGI, 5);
        let mongoose = exclusive(STAT_AGI, 25);
        let others = [
            scroll,
            exclusive(STAT_ALL, 4),
            exclusive(STAT_AGI, -6),
            exclusive(STAT_AGI, -2),
            aura(A_MOD_STAT, STAT_AGI, 3),
            AuraAmount { p1: 2, ..scroll },
        ];
        let active = others.into_iter().chain([mongoose]);
        assert_eq!(sheet_bonus(0, active.clone(), STAT_AGI), 31);
        assert_eq!(stat_value(100, 0, active.rev(), STAT_AGI), 131);
        assert_eq!(sheet_bonus(0, others, STAT_AGI), 11);
    }

    #[test]
    fn blessing_of_kings_raises_every_stat_by_ten_percent() {
        let kings = [aura(A_MOD_STAT_PCT, STAT_ALL, 10)];
        for stat in SHEET_STATS {
            assert_eq!(stat_value(100, 0, kings, stat), 110);
        }
    }

    #[test]
    fn kings_multiplies_divine_strength_and_spirit_tap() {
        let kings = aura(A_MOD_STAT_PCT, STAT_ALL, 10);
        let strength = aura(A_MOD_STAT_PCT, STAT_STR, 10);
        let tap = aura(A_MOD_STAT_PCT, STAT_SPI, 100);
        assert_eq!(stat_value(100, 0, [kings, strength], STAT_STR), 121);
        assert_eq!(stat_value(60, 40, [kings, tap], STAT_SPI), 220);
        assert_eq!(sheet_bonus(40, [tap, kings], STAT_SPI), 88);
        assert_eq!(stat_value(100, 0, [kings, strength], STAT_SPI), 110);
    }

    #[test]
    fn spirit_and_stat_percent_auras_move_the_stored_vitals() {
        assert!(moves_vitals(A_MOD_STAT, i32::from(STAT_SPI)));
        assert!(moves_vitals(A_MOD_STAT_PCT, i32::from(STAT_ALL)));
        assert!(moves_sheet(0, A_MOD_STAT_PCT, i32::from(STAT_STR)));
    }

    #[test]
    fn attack_power_percent_auras_move_the_sheet() {
        for field in [COMBAT_ATTACK_POWER_PCT, COMBAT_RANGED_ATTACK_POWER_PCT] {
            assert!(moves_sheet(0, A_MOD_COMBAT, i32::from(field)));
        }
    }

    #[test]
    fn predatory_strikes_moves_the_sheet_in_every_rank_and_obsolete_copy() {
        for spell_id in [16972, 16974, 16975, 16976, 16977] {
            assert!(moves_sheet(spell_id, A_FLAG, 0), "spell {spell_id}");
        }
        assert!(!moves_sheet(16973, A_FLAG, 0));
        assert!(!moves_sheet(
            16975,
            lyracore_shared::spell::taxonomy::A_ABSORB,
            0
        ));
    }
}
