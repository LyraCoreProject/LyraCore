use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_MOD_SPEED, A_MOUNTED, M_POLY, M_ROOT, M_STUN, SPEED_AMMO_SWING, SPEED_EVERY_SWING,
    SPEED_MOUNTED, SPEED_MOVE, SPEED_MOVE_ALWAYS, SPEED_MOVE_NOT_STACK, SPEED_RANGED_SWING,
    SPEED_SWIM, SPEED_SWING,
};
use spacetimedb::ReducerContext;

use super::{aura_amounts, AuraAmount};

pub(crate) fn cast_speed_percents(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = i32> {
    use lyracore_shared::spell::taxonomy::SPEED_CAST;
    aura_amounts(ctx, guid)
        .filter(|a| a.kind == A_MOD_SPEED && a.parameter == i32::from(SPEED_CAST))
        .map(AuraAmount::total)
}

/// vmangos `Unit::UpdateCastSpeed` multiplies the active casting speed factors.
pub(crate) fn cast_speed_multiplier(haste: impl Iterator<Item = i32>) -> f32 {
    haste.fold(1.0_f32, |speed, amount| {
        let pct = amount as f32;
        speed
            * if pct > 0.0 {
                100.0 / (100.0 + pct)
            } else {
                (100.0 - pct) / 100.0
            }
    })
}

/// The percent of each melee swing speed Aura, haste positive and slow negative.
pub(crate) fn swing_speed_percents(ctx: &ReducerContext, unit_guid: u64) -> Vec<i32> {
    speed_percents(
        aura_amounts(ctx, unit_guid),
        &[SPEED_SWING, SPEED_EVERY_SWING],
    )
}

/// The percent of each ranged swing speed Aura, haste positive and slow negative.
pub(crate) fn ranged_swing_speed_percents(ctx: &ReducerContext, unit_guid: u64) -> Vec<i32> {
    // vmangos `Aura::HandleRangedAmmoHaste`: only a Character whose ranged weapon takes ammo.
    let takes_ammo =
        crate::combat::equipped_ranged_weapon(ctx, unit_guid).is_some_and(|(.., subclass)| {
            use lyracore_shared::item::weapon_subclass::{BOW, CROSSBOW, GUN};
            matches!(subclass, BOW | CROSSBOW | GUN)
        });
    let mut kinds = vec![SPEED_RANGED_SWING, SPEED_EVERY_SWING];
    if takes_ammo {
        kinds.push(SPEED_AMMO_SWING);
    }
    speed_percents(aura_amounts(ctx, unit_guid), &kinds)
}

fn speed_percents(auras: impl IntoIterator<Item = AuraAmount>, speed_kinds: &[u8]) -> Vec<i32> {
    auras
        .into_iter()
        .filter(|a| {
            a.kind == A_MOD_SPEED
                && speed_kinds
                    .iter()
                    .any(|&kind| a.parameter == i32::from(kind))
        })
        .map(AuraAmount::total)
        .collect()
}

pub(crate) fn base_run_speed(ctx: &ReducerContext, guid: u64) -> f32 {
    use crate::game_world_entity;
    if lyracore_shared::guid::is_unit(guid) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            return creature_run_speed(ctx, &unit);
        }
    }
    lyracore_shared::constants::speeds::RUN
}

// Creature::GetBaseRunSpeedRate. A display addon wins even when its rate is zero.
fn creature_run_rate(
    mount: u32,
    display: u32,
    native: u32,
    template: f32,
    lookup: impl Fn(u32) -> Option<f32>,
) -> f32 {
    if mount != 0 {
        if let Some(rate) = lookup(mount) {
            return rate;
        }
    }
    if display != native {
        if let Some(rate) = lookup(display) {
            return rate;
        }
    }
    if template != 0.0 {
        return template;
    }
    lookup(native).unwrap_or(1.14286)
}

pub(crate) fn creature_run_speed(ctx: &ReducerContext, unit: &crate::WorldEntity) -> f32 {
    use crate::game_creature_template;
    use lyracore_shared::constants::{creature_traits::NO_WOUNDED_SLOWDOWN, speeds};

    const WORLD_BOSS: u8 = 3;
    let template = ctx.db.game_creature_template().entry().find(unit.entry);
    use crate::creatures::catalogue::game_display_combat_reach;
    let speed = speeds::RUN
        * creature_run_rate(
            unit.mount_display_id,
            unit.display_id,
            unit.native_display_id,
            template.as_ref().map_or(1.0, |t| t.run_speed_rate),
            |id| {
                ctx.db
                    .game_display_combat_reach()
                    .display_id()
                    .find(id)
                    .map(|row| row.run_speed_rate)
                    .filter(|rate| *rate >= 0.0)
            },
        );
    let factor = crate::creatures::wounded_slow_factor(unit.health, unit.max_health);
    if factor == 1.0
        || template.is_some_and(|t| t.rank == WORLD_BOSS || t.traits & NO_WOUNDED_SLOWDOWN != 0)
        || crate::creatures::pet_power::is_character_pet(unit)
        || crate::creatures::guardian::is_guardian(ctx, unit.guid)
    {
        speed
    } else {
        speed * factor
    }
}

pub(crate) fn effective_move_speed(ctx: &ReducerContext, guid: u64, base: f32) -> f32 {
    use crate::game_world_entity;
    // Scripted mounts have a display without a mounted aura. Creatures also
    // use mounted speed bonuses instead of ordinary run bonuses in that state.
    if lyracore_shared::guid::is_unit(guid) {
        return fold_run_speed(base, aura_amounts(ctx, guid), || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .map(|unit| unit.mount_display_id != 0)
        });
    }
    if let Some(run) = crate::native::movement_orders::confirmed(
        ctx,
        guid,
        lyracore_protocol::codec::ObservedSpeed::Run,
    ) {
        return base * (run / lyracore_shared::constants::speeds::RUN);
    }
    run_speed(base, aura_amounts(ctx, guid))
}

pub(crate) fn move_speed_with_pct(base: f32, pct: i32) -> f32 {
    base * (100 + pct).max(10) as f32 / 100.0
}

pub(crate) fn run_speed(base: f32, auras: impl IntoIterator<Item = AuraAmount>) -> f32 {
    fold_run_speed(base, auras, || None)
}

fn fold_run_speed(
    base: f32,
    auras: impl IntoIterator<Item = AuraAmount>,
    mounted_display: impl FnOnce() -> Option<bool>,
) -> f32 {
    let (mut movement, mut slow, mut mount, mut mounted) = (0, 0, 0, false);
    let (mut always, mut not_stack) = (1.0_f32, 1.0_f32);
    for aura in auras {
        mounted |= aura.kind == A_MOUNTED;
        if aura.kind == A_MOD_SPEED {
            if aura.parameter == i32::from(SPEED_MOVE) {
                let amount = aura.total();
                if amount > 0 {
                    movement = movement.max(amount);
                } else {
                    slow += amount;
                }
            } else if aura.parameter == i32::from(SPEED_MOUNTED) {
                mount += aura.total();
            } else if aura.parameter == i32::from(SPEED_MOVE_ALWAYS) {
                always *= (100 + aura.total()) as f32 / 100.0;
            } else if aura.parameter == i32::from(SPEED_MOVE_NOT_STACK) {
                not_stack = not_stack.max((100 + aura.total()) as f32 / 100.0);
            }
        }
    }
    if movement != 0 || mount != 0 || always != 1.0 || not_stack != 1.0 {
        match mounted_display() {
            Some(true) => return move_speed_with_pct(base, slow + mount),
            Some(false) => mounted = false,
            None => {}
        }
    }
    let bonus = if mounted { 1.0 } else { always.max(not_stack) };
    move_speed_with_pct(base, mounted_move_pct(movement + slow, mount, mounted)) * bonus
}

/// Stun, root and polymorph hold a unit in place. Fear moves it, so it is absent here.
pub(crate) fn holds_in_place(kind: u8, parameter: i32) -> bool {
    kind == A_CONTROL && matches!(parameter, M_STUN | M_ROOT | M_POLY)
}

pub(crate) fn moves_swing_speed(kind: u8, parameter: i32) -> bool {
    kind == A_MOD_SPEED
        && [
            SPEED_SWING,
            SPEED_RANGED_SWING,
            SPEED_EVERY_SWING,
            SPEED_AMMO_SWING,
        ]
        .into_iter()
        .any(|speed| parameter == i32::from(speed))
}

pub(crate) fn moves_run_speed(kind: u8, parameter: i32) -> bool {
    kind == A_MOD_SPEED
        && [SPEED_MOVE, SPEED_MOVE_ALWAYS, SPEED_MOVE_NOT_STACK]
            .into_iter()
            .any(|speed| parameter == i32::from(speed))
}

/// vmangos `Unit::UpdateSpeed(MOVE_SWIM)`: a run slow (SPELL_AURA_MOD_DECREASE_SPEED) slows swimming
/// too.
pub(crate) fn swim_speed(base: f32, auras: impl IntoIterator<Item = AuraAmount>) -> f32 {
    let (mut bonus, mut slow) = (0, 0);
    for aura in auras {
        if aura.kind != A_MOD_SPEED {
            continue;
        }
        let amount = aura.total();
        if aura.parameter == i32::from(SPEED_SWIM) {
            if amount > 0 {
                bonus = bonus.max(amount);
            } else {
                slow += amount;
            }
        } else if aura.parameter == i32::from(SPEED_MOVE) && amount < 0 {
            slow += amount;
        }
    }
    move_speed_with_pct(base, bonus + slow)
}

fn mounted_move_pct(movement: i32, mount: i32, mounted: bool) -> i32 {
    movement + if mounted { mount } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::SPEED_CAST;

    #[test]
    fn creature_speed_prefers_mount_then_changed_display_then_template_then_native() {
        let lookup = |id| match id {
            1 => Some(1.2),
            2 => Some(1.4),
            3 => Some(1.6),
            4 => Some(0.0),
            _ => None,
        };
        assert_eq!(creature_run_rate(3, 2, 1, 1.1, lookup), 1.6);
        assert_eq!(creature_run_rate(9, 2, 1, 1.1, lookup), 1.4);
        assert_eq!(creature_run_rate(0, 1, 1, 1.1, lookup), 1.1);
        assert_eq!(creature_run_rate(0, 9, 1, 0.0, lookup), 1.2);
        assert_eq!(creature_run_rate(0, 9, 9, 0.0, lookup), 1.14286);
        assert_eq!(creature_run_rate(4, 2, 1, 1.1, lookup), 0.0);
    }

    #[test]
    fn a_run_slow_slows_swimming_too() {
        let mind_flay = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOVE),
            amount: -50,
            stacks: 1,
            p1: 0,
        };
        assert_eq!(run_speed(7.0 * 1.14286, [mind_flay]), 4.00001);
        assert_eq!(swim_speed(4.722_222, [mind_flay]), 4.722_222 * 0.5);
    }

    #[test]
    fn stacked_snare_reaches_the_movement_floor() {
        let auras = [
            AuraAmount {
                kind: A_MOD_SPEED,
                parameter: i32::from(SPEED_MOVE),
                amount: -30,
                stacks: 4,
                p1: 0,
            },
            AuraAmount {
                kind: A_MOD_SPEED,
                parameter: i32::from(SPEED_MOVE),
                amount: 10,
                stacks: 0,
                p1: 0,
            },
            AuraAmount {
                kind: A_MOD_SPEED,
                parameter: i32::from(SPEED_SWING),
                amount: 50,
                stacks: 1,
                p1: 0,
            },
        ];
        assert_eq!(speed_percents(auras, &[SPEED_MOVE]), [-120, 10]);
        assert!(
            (move_speed_with_pct(7.0, speed_percents(auras, &[SPEED_MOVE]).iter().sum()) - 0.7)
                .abs()
                < 0.0001
        );
    }

    #[test]
    fn move_speed_pct_floors_at_ten_percent() {
        assert_eq!(move_speed_with_pct(7.0, 0), 7.0);
        assert!((move_speed_with_pct(7.0, -40) - 4.2).abs() < 1e-4);
        assert!(move_speed_with_pct(7.0, 50) > 7.0);
        assert!((move_speed_with_pct(7.0, -95) - 0.7).abs() < 1e-4);
        assert!((move_speed_with_pct(7.0, -200) - 0.7).abs() < 1e-4);
    }

    #[test]
    fn mounted_speed_folds_only_while_mounted() {
        assert_eq!(mounted_move_pct(0, 60, true), 60);
        assert_eq!(mounted_move_pct(0, 100, true), 100);
        assert_eq!(mounted_move_pct(0, 60, false), 0);
        assert_eq!(mounted_move_pct(-20, 60, true), 40);
    }

    #[test]
    fn dismounting_keeps_an_ordinary_move_speed_buff_instead_of_forcing_bare_base() {
        assert_eq!(mounted_move_pct(20, 0, false), 20);
        assert_eq!(mounted_move_pct(20, 60, false), 20);
    }

    #[test]
    fn nominal_60_and_100_percent_mount_tiers_yield_the_exact_run_speed() {
        assert!((move_speed_with_pct(7.0, mounted_move_pct(0, 60, true)) - 11.2).abs() < 1e-4);
        assert!((move_speed_with_pct(7.0, mounted_move_pct(0, 100, true)) - 14.0).abs() < 1e-4);
    }

    #[test]
    fn running_applies_mount_speed_only_while_mounted() {
        let movement = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOVE),
            amount: -30,
            stacks: 1,
            p1: 0,
        };
        let mount = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOUNTED),
            amount: 60,
            stacks: 1,
            p1: 0,
        };
        let mounted = AuraAmount {
            kind: A_MOUNTED,
            parameter: 1147,
            amount: 0,
            stacks: 1,
            p1: 0,
        };
        assert_eq!(run_speed(7.0, [movement, mount, mounted]), 9.1);
        assert_eq!(run_speed(7.0, [mount, mounted]), 11.2);
        assert_eq!(run_speed(7.0, [movement, mount]), 4.9);
        assert_eq!(fold_run_speed(7.0, [mount], || Some(true)), 11.2);
        assert_eq!(
            fold_run_speed(
                7.0,
                [AuraAmount {
                    amount: 25,
                    ..movement
                }],
                || Some(true)
            ),
            7.0
        );
    }

    #[test]
    fn ghost_speed_uses_the_strongest_positive_aura() {
        let ghost = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOVE),
            amount: 25,
            stacks: 1,
            p1: 0,
        };
        let wisp = AuraAmount {
            amount: 50,
            ..ghost
        };
        assert_eq!(run_speed(7.0, [ghost]), 8.75);
        assert_eq!(run_speed(7.0, [ghost, wisp]), 10.5);
        assert_eq!(run_speed(7.0, [wisp, ghost]), 10.5);
    }

    #[test]
    fn running_multiplies_always_bonuses_with_the_strongest_move_bonus() {
        let movement = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOVE),
            amount: 50,
            stacks: 1,
            p1: 0,
        };
        let always = AuraAmount {
            parameter: i32::from(SPEED_MOVE_ALWAYS),
            amount: 10,
            ..movement
        };
        let weaker = AuraAmount {
            amount: 25,
            ..movement
        };
        assert!((run_speed(7.0, [movement, weaker, always, always]) - 12.705).abs() < 0.00001);
    }

    #[test]
    fn running_chooses_between_always_product_and_strongest_not_stack_bonus() {
        let always = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_MOVE_ALWAYS),
            amount: 10,
            stacks: 1,
            p1: 0,
        };
        let not_stack = AuraAmount {
            parameter: i32::from(SPEED_MOVE_NOT_STACK),
            amount: 20,
            ..always
        };
        let stronger = AuraAmount {
            amount: 30,
            ..not_stack
        };
        assert!((run_speed(7.0, [always, always, not_stack]) - 8.47).abs() < 0.00001);
        assert!((run_speed(7.0, [always, always, not_stack, stronger]) - 9.1).abs() < 0.00001);
    }

    #[test]
    fn swimming_uses_its_own_strongest_bonus_and_speed_floor() {
        let ghost = AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(SPEED_SWIM),
            amount: 25,
            stacks: 1,
            p1: 0,
        };
        let wisp = AuraAmount {
            amount: 50,
            ..ghost
        };
        let run = AuraAmount {
            parameter: i32::from(SPEED_MOVE),
            amount: 100,
            ..ghost
        };
        let cast = AuraAmount {
            parameter: i32::from(SPEED_CAST),
            amount: 100,
            ..ghost
        };
        assert_eq!(swim_speed(4.0, [ghost]), 5.0);
        assert_eq!(swim_speed(4.0, [ghost, wisp, run, cast]), 6.0);
        assert_eq!(swim_speed(4.0, [run, cast]), 4.0);
        let snare = AuraAmount {
            amount: -30,
            stacks: 5,
            ..ghost
        };
        assert_eq!(swim_speed(4.0, [wisp, snare]), 0.4);
    }
}
