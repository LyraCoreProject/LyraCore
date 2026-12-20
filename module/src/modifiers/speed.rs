use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_MOD_SPEED, A_MOUNTED, M_POLY, M_ROOT, M_STUN, SPEED_AMMO_SWING, SPEED_EVERY_SWING,
    SPEED_MOUNTED, SPEED_MOUNTED_ALWAYS, SPEED_MOUNTED_NOT_STACK, SPEED_MOVE, SPEED_MOVE_ALWAYS,
    SPEED_MOVE_NOT_STACK, SPEED_RANGED_SWING, SPEED_SWIM, SPEED_SWING,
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
pub(crate) fn ranged_swing_speed_percents(
    ctx: &ReducerContext,
    unit_guid: u64,
    before_equip_spells: bool,
) -> Vec<i32> {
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
    let auras = crate::spell::auras_on(ctx, unit_guid)
        .filter(|a| a.eff_kind == A_MOD_SPEED && (!before_equip_spells || a.item_guid(ctx) == 0))
        .map(|a| AuraAmount::from(&a));
    speed_percents(auras, &kinds)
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

// Creature.cpp:1237–1280. Walk and run share display precedence, but have separate defaults.
fn creature_speed_rate(
    mount: u32,
    display: u32,
    native: u32,
    template: f32,
    default: f32,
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
    lookup(native).unwrap_or(default)
}

pub(crate) fn creature_walk_speed(ctx: &ReducerContext, unit: &crate::WorldEntity) -> f32 {
    use crate::game_creature_template;
    let template = ctx.db.game_creature_template().entry().find(unit.entry);
    walk_speed(ctx, unit, template.as_ref())
}

fn walk_speed(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    template: Option<&crate::CreatureTemplate>,
) -> f32 {
    use crate::creatures::{
        catalogue::game_display_combat_reach, dire_maul_reactions, pet, pet_power, plains_vision,
    };
    use lyracore_shared::constants::speeds::WALK;
    if pet_power::is_character_pet(unit) {
        let following = pet::pet_command_state(ctx, unit.owner_guid).0 == pet::CMD_FOLLOW
            && !crate::combat::is_engaged(ctx, unit.guid);
        return pet::walk_speed(following);
    }
    if let Some(rate) = dire_maul_reactions::walk_rate(ctx, unit) {
        return WALK * rate;
    }
    // Sparse fixtures predate the template rate. Plains Vision's legacy
    // point speed is a fallback, never a multiplier on the imported 2.0.
    let rate = template.map_or(0., |t| t.walk_speed_rate);
    let rate = if rate == 0. && unit.entry == plains_vision::ENTRY {
        2.
    } else {
        rate
    };
    WALK * creature_speed_rate(
        unit.mount_display_id,
        unit.display_id,
        unit.native_display_id,
        rate,
        1.0,
        |id| {
            ctx.db
                .game_display_combat_reach()
                .display_id()
                .find(id)
                .map(|row| row.walk_speed_rate)
                .filter(|rate| *rate > 0.)
        },
    )
}

pub(crate) fn creature_speeds(ctx: &ReducerContext, unit: &crate::WorldEntity) -> (f32, f32) {
    use crate::game_creature_template;
    let template = ctx.db.game_creature_template().entry().find(unit.entry);
    (
        walk_speed(ctx, unit, template.as_ref()),
        base_creature_run_speed(ctx, unit, template.as_ref()),
    )
}

pub(crate) fn creature_run_speed(ctx: &ReducerContext, unit: &crate::WorldEntity) -> f32 {
    use crate::game_creature_template;
    let template = ctx.db.game_creature_template().entry().find(unit.entry);
    base_creature_run_speed(ctx, unit, template.as_ref())
}

fn base_creature_run_speed(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    template: Option<&crate::CreatureTemplate>,
) -> f32 {
    use crate::creatures::catalogue::game_display_combat_reach;
    use lyracore_shared::constants::{creature_traits::NO_WOUNDED_SLOWDOWN, speeds};
    const WORLD_BOSS: u8 = 3;
    let speed = speeds::RUN
        * creature_speed_rate(
            unit.mount_display_id,
            unit.display_id,
            unit.native_display_id,
            template.map_or(1.0, |t| t.run_speed_rate),
            1.14286,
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
    if pct == 0 {
        return base;
    }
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
    // Unit::UpdateSpeed picks either the mounted or the ordinary group and then
    // multiplies by the strongest slow. Equipment may supply both kinds at once.
    let mut main = [0; 2];
    let mut always = [1.0_f32; 2];
    let mut exclusive = [1.0_f32; 2];
    let mut mounted = false;
    let mut slow = 0;
    for aura in auras {
        mounted |= aura.kind == A_MOUNTED;
        if aura.kind != A_MOD_SPEED {
            continue;
        }
        let amount = aura.total();
        let Ok(kind) = u8::try_from(aura.parameter) else {
            continue;
        };
        let group = usize::from(matches!(
            kind,
            SPEED_MOUNTED | SPEED_MOUNTED_ALWAYS | SPEED_MOUNTED_NOT_STACK
        ));
        match kind {
            SPEED_MOVE if amount < 0 => slow = slow.min(amount),
            SPEED_MOVE | SPEED_MOUNTED => main[group] = main[group].max(amount),
            SPEED_MOVE_ALWAYS | SPEED_MOUNTED_ALWAYS => {
                always[group] *= (100 + amount) as f32 / 100.0
            }
            SPEED_MOVE_NOT_STACK | SPEED_MOUNTED_NOT_STACK => {
                exclusive[group] = exclusive[group].max((100 + amount) as f32 / 100.0)
            }
            _ => {}
        }
    }
    if main[0] != main[1] || always[0] != always[1] || exclusive[0] != exclusive[1] {
        mounted = mounted_display().unwrap_or(mounted);
    }
    let group = usize::from(mounted);
    let bonus = always[group].max(exclusive[group]);
    let speed = move_speed_with_pct(base, main[group]) * bonus;
    (speed * ((100 + slow) as f32 / 100.0)).max(base * 0.1)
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
        && [
            SPEED_MOVE,
            SPEED_MOVE_ALWAYS,
            SPEED_MOVE_NOT_STACK,
            SPEED_MOUNTED_ALWAYS,
            SPEED_MOUNTED_NOT_STACK,
        ]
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
                slow = slow.min(amount);
            }
        } else if aura.parameter == i32::from(SPEED_MOVE) && amount < 0 {
            slow = slow.min(amount);
        }
    }
    (move_speed_with_pct(base, bonus) * ((100 + slow) as f32 / 100.0)).max(base * 0.1)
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
        assert_eq!(creature_speed_rate(0, 9, 9, 0.0, 1.0, lookup), 1.0);
        assert_eq!(creature_speed_rate(0, 1, 1, 1.6, 1.0, lookup), 1.6);
        assert_eq!(creature_speed_rate(3, 2, 1, 1.1, 1.14286, lookup), 1.6);
        assert_eq!(creature_speed_rate(9, 2, 1, 1.1, 1.14286, lookup), 1.4);
        assert_eq!(creature_speed_rate(0, 1, 1, 1.1, 1.14286, lookup), 1.1);
        assert_eq!(creature_speed_rate(0, 9, 1, 0.0, 1.14286, lookup), 1.2);
        assert_eq!(creature_speed_rate(0, 9, 9, 0.0, 1.14286, lookup), 1.14286);
        assert_eq!(creature_speed_rate(4, 2, 1, 1.1, 1.14286, lookup), 0.0);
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
    fn mounted_equipment_multiplies_mount_speed_and_only_the_strongest_slow_applies() {
        let speed = |kind: u8, amount| AuraAmount {
            kind: A_MOD_SPEED,
            parameter: i32::from(kind),
            amount,
            stacks: 1,
            p1: 0,
        };
        let auras = [
            speed(SPEED_MOVE, 8),
            speed(SPEED_MOUNTED, 60),
            speed(SPEED_MOUNTED_ALWAYS, 3),
            speed(SPEED_MOVE, -20),
            speed(SPEED_MOVE, -50),
        ];
        assert!((fold_run_speed(7.0, auras, || Some(true)) - 5.768).abs() < 0.00001);
        assert!((fold_run_speed(7.0, auras, || Some(false)) - 3.78).abs() < 0.00001);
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
        assert!((run_speed(7.0, [movement, mount, mounted]) - 7.84).abs() < 0.00001);
        assert_eq!(run_speed(7.0, [mount, mounted]), 11.2);
        assert_eq!(run_speed(7.0, [movement, mount]), 4.9);
        assert_eq!(fold_run_speed(7.0, [mount], || Some(true)), 11.2);
        let epic = AuraAmount {
            amount: 100,
            ..mount
        };
        let ordinary = AuraAmount {
            amount: 20,
            ..movement
        };
        assert_eq!(run_speed(7.0, [ordinary, epic, mounted]), 14.0);
        assert_eq!(run_speed(7.0, [ordinary, epic]), 8.4);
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
