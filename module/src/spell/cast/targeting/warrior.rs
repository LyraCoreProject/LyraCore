//! WarriorBloodthirstScript and WarriorShieldSlamScript change damage before mitigation.
use super::{game_creature_template, game_world_entity, ReducerContext};
use crate::modifiers::stacked_amount;

pub(super) fn damage(
    ctx: &ReducerContext,
    spell: u32,
    index: u8,
    caster: u64,
    target: u64,
    points: i32,
) -> i32 {
    match (spell, index) {
        (23881 | 23892 | 23893 | 23894, 0) => {
            let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
                return points;
            };
            let power = crate::combat::melee_attack_power(ctx, &unit);
            let mask = target_mask(ctx, target);
            let bonus: i32 = crate::spell::auras_on(ctx, caster)
                .filter(|a| a.effect_id & 3 == 0 && versus_mask(a.spell_id) & mask != 0)
                .map(|a| stacked_amount(a.amount, a.stacks))
                .sum();
            bloodthirst(points, power, bonus)
        }
        (23922..=23925, 1) => {
            let Some(unit) = ctx.db.game_world_entity().guid().find(caster) else {
                return points;
            };
            shield_slam(points, crate::combat::defender_block_value(ctx, &unit))
        }
        _ => points,
    }
}

fn shield_slam(points: i32, block: u32) -> i32 {
    points.saturating_add_unsigned(block)
}

fn bloodthirst(percent: i32, attack_power: f32, versus: i32) -> i32 {
    (percent as f32 * (attack_power + versus as f32) / 100.0) as i32
}

fn target_mask(ctx: &ReducerContext, guid: u64) -> u32 {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return 0;
    };
    if unit.is_player() {
        // Cat, travel, aquatic, bear, dire bear and Ghost Wolf count as beasts.
        return match crate::form::active_form(ctx, guid).map(|f| f.client_form) {
            Some(1 | 3 | 4 | 5 | 8 | 16) => 1,
            _ => 0,
        };
    }
    ctx.db
        .game_creature_template()
        .entry()
        .find(unit.entry)
        .and_then(|t| t.creature_type.checked_sub(1))
        .and_then(|bit| 1u32.checked_shl(u32::from(bit)))
        .unwrap_or(0)
}

// Build 5875 spell_template, EffectApplyAuraName1 = 102. A_INERT drops EffectMiscValue1.
fn versus_mask(spell: u32) -> u32 {
    match spell {
        13492 | 14198 | 14565 | 15688 | 15689 | 17324 | 17482 | 18067 | 18076 | 18080 | 18109
        | 18201 | 18207 | 19380 | 19691 | 20731 | 20877 => 1,
        21966 | 24291 | 24292 => 2,
        11406 | 12822 | 12823 | 14097 | 14098 | 18079 | 18087 | 18212 | 20858 | 22988 => 4,
        22836 => 8,
        21937 => 16,
        1052 | 5601 | 5602 | 10280 | 10281 | 12981 | 17319 | 17352 | 17457 | 17508 | 18074
        | 18098 | 18198 | 20606 | 23930 | 24833 | 28870 | 28888 | 28893 => 32,
        29112 => 36,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shield_slam_adds_the_casters_block_to_the_damage_roll() {
        assert_eq!(shield_slam(225, 0), 225);
        assert_eq!(shield_slam(342, 56), 398);
    }

    #[test]
    fn bloodthirst_includes_matching_slaying_power_before_truncation() {
        assert_eq!(bloodthirst(45, 1001.0, 45), 470);
        assert_eq!(versus_mask(11406), 4);
        assert_eq!(versus_mask(29112) & 32, 32);
        assert_eq!(versus_mask(29112) & 4, 4);
        assert_eq!(versus_mask(29112) & 1, 0);
        assert_eq!(versus_mask(23881), 0);
    }
}
