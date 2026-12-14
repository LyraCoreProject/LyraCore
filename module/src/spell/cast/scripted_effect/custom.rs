//! Spell::EffectDummy children whose base points depend on the units at impact.
use spacetimedb::{log, ReducerContext};

use crate::combat::swing_clock::{Hand, HandStamp, SwingClock};
use crate::combat::{self, reach::combat_reach};
use crate::spell::cast::LoadedSpell;
use crate::{game_melee_attack, MeleeAttack, WorldEntity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Effect {
    DeepWounds(u8),
    Enrage,
    Health(HealthBuff),
    BloodFury,
    Berserking,
    EggExplosion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HealthBuff {
    LastStand,
    GiftOfLife,
}

impl WorldEntity {
    pub(crate) fn enter_berserking(&mut self) -> bool {
        // Unit::ModifyAuraState numbers its bits from one. Build 5875
        // keeps this state after the haste aura ends.
        let before = self.aura_state;
        self.aura_state |= 1 << (3 - 1);
        before != self.aura_state
    }
}

impl HealthBuff {
    fn child(self, maximum: u32) -> (u32, i32) {
        // The two scripts multiply in different precisions before truncating.
        match self {
            Self::LastStand => (12976, (f64::from(maximum) * 0.3) as i32),
            Self::GiftOfLife => (23782, (maximum as f32 * 0.15) as i32),
        }
    }
}

impl Effect {
    pub(super) fn apply(self, ctx: &ReducerContext, caster: u64, target: u64, points: i32) {
        let Ok(mut unit) = crate::helpers::live_entity(ctx, caster) else {
            return;
        };
        let (id, recipient, amount) = match self {
            Self::DeepWounds(rank) => {
                let range = weapon_range(ctx, &unit);
                (12721, target, wound_tick(rank, range))
            }
            Self::Enrage => (25503, caster, points),
            Self::Health(buff) => {
                let (id, amount) = buff.child(unit.max_health);
                (id, caster, amount)
            }
            Self::BloodFury => {
                if !unit.is_player() {
                    return;
                }
                super::trigger_self(ctx, caster, 23230);
                // UNIT_FIELD_ATTACK_POWER is signed and excludes the modifier fields.
                let Some(amount) = blood_fury(points, unit.sheet_ap_base as i32) else {
                    return;
                };
                (23234, caster, amount)
            }
            Self::Berserking => {
                if unit.enter_berserking() {
                    unit = unit.update(ctx);
                }
                (26635, caster, berserking(unit.health, unit.max_health))
            }
            Self::EggExplosion => {
                let Ok(victim) = crate::helpers::live_entity(ctx, target) else {
                    return;
                };
                let amount = if victim.is_player() {
                    let distance = crate::world::distance_sq(ctx, &unit, &victim).sqrt()
                        - combat_reach(ctx, &unit)
                        - combat_reach(ctx, &victim);
                    crate::spell::bonuses::round_damage(ctx, target, egg_damage(distance))
                } else if victim.entry == 15370 {
                    if let Some(source_guid) = super::threat::victim(ctx, target) {
                        crate::threat::scale_selected_threat(
                            ctx,
                            crate::threat::ScaleSelectedThreat {
                                creature_guid: target,
                                source_guid,
                                percent: -100,
                            },
                        );
                    }
                    (u64::from(victim.health) * 15 / 100) as i32
                } else {
                    return;
                };
                (5255, target, amount)
            }
        };
        let Ok(mut child) = LoadedSpell::load(ctx, id) else {
            log::warn!("missing custom child spell {id}");
            return;
        };
        let dire_bear = self == Self::Enrage && crate::spell::has_aura(ctx, caster, 9634);
        for effect in &mut child.effects {
            if self == Self::Enrage {
                effect.base_points = super::super::druid::enrage_points(
                    dire_bear,
                    effect.effect_index,
                    effect.base_points,
                );
            } else if effect.effect_index == 0 || self == Self::Berserking {
                effect.base_points = amount;
            }
        }
        if let Err(err) = child.cast_triggered(ctx, caster, unit.level as u8, recipient) {
            log::info!("custom spell {id} by {caster} refused: {err}");
        }
    }
}

fn blood_fury(percent: i32, base_ap: i32) -> Option<i32> {
    let amount = i64::from(percent) * i64::from(base_ap) / 100;
    i32::try_from(amount).ok().filter(|&n| n > 0)
}

fn berserking(health: u32, maximum: u32) -> i32 {
    let percent = (health as f32 * 100.0 / maximum.max(1) as f32) as i32;
    10 + (100 - percent.clamp(40, 100)) / 3
}

fn egg_damage(distance: f32) -> f32 {
    100.0 + (25.0 - distance.clamp(0.0, 25.0)) / 25.0 * 400.0
}

fn wound_tick(rank: u8, (min, max): (u32, u32)) -> i32 {
    let average = (min as f32 + max as f32) / 2.0;
    (average * (f32::from(rank) * 0.2) / 4.0) as i32
}

fn wound_uses_offhand(
    clock: &SwingClock,
    now: u64,
    main: HandStamp,
    off: HandStamp,
    unit: &WorldEntity,
) -> bool {
    clock.wait_ms(Hand::Main, main, || unit.swing_time_ms, now)
        > clock.wait_ms(Hand::Off, off, || unit.off_hand_swing_time_ms, now)
}

fn weapon_range(ctx: &ReducerContext, unit: &WorldEntity) -> (u32, u32) {
    let main = || combat::swing_range_ctx(ctx, unit);
    let Some(off) = combat::equipped_offhand_weapon_damage(ctx, unit.guid) else {
        return main();
    };
    let melee = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)
        .filter(|attack| attack.ranged_spell_id == 0);
    if wound_uses_offhand(
        &SwingClock::of(ctx, unit.guid),
        crate::time::now_ms(ctx),
        melee
            .as_ref()
            .map(MeleeAttack::swing_stamp)
            .unwrap_or_default(),
        melee
            .as_ref()
            .map(MeleeAttack::offhand_stamp)
            .unwrap_or_default(),
        unit,
    ) {
        combat::swing::offhand_swing_range(ctx, unit, off)
    } else {
        main()
    }
}

#[cfg(test)]
#[path = "custom_tests.rs"]
mod tests;
