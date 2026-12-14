//! WarriorBloodthirstScript and WarriorShieldSlamScript change damage before mitigation.
use super::{game_world_entity, ReducerContext};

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
            let bonus = crate::spell::bonuses::slaying_power(ctx, caster, target, false);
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
    }
}
