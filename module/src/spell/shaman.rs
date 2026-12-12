use lyracore_package_delta::packed_spell_effect_id;
use spacetimedb::{log, ReducerContext};

use super::cast::resolve::{cast_triggered_with_origin, CastOrigin, CastRequest};
use super::{auras_on, bonuses, shed_auras, spell_power, LoadedSpell};
use crate::{
    game_item_instance, game_item_template, game_spell, game_world_entity, Aura, Spell,
    SpellEffect, WorldEntity,
};

pub(super) const SHAMAN: u8 = 11;
const EARTHSHATTERER: u32 = 28820;
const WATER_WALKING: u32 = 546;

fn displaced_effect(spell: &Spell) -> Option<u64> {
    (spell.spell_id == 2645 && spell.family_name == SHAMAN)
        .then(|| packed_spell_effect_id(WATER_WALKING, 0))
}

pub(super) fn on_apply(ctx: &ReducerContext, spell: &Spell, caster: u64) {
    if let Some(water) = displaced_effect(spell) {
        if let Some(aura) = auras_on(ctx, caster).find(|a| a.effect_id == water) {
            shed_auras(ctx, vec![aura]);
        }
    }
}

fn lightning_shield(spell: &Spell) -> bool {
    spell.family_name == SHAMAN && spell.family_flags & (1 << 10) != 0
}

fn check_shield(ctx: &ReducerContext, target: u64) {
    let spells = ctx.db.game_spell();
    if !auras_on(ctx, target).any(|a| {
        spells
            .spell_id()
            .find(a.spell_id)
            .as_ref()
            .is_some_and(lightning_shield)
    }) {
        shed_auras(
            ctx,
            auras_on(ctx, target)
                .filter(|a| a.spell_id == EARTHSHATTERER)
                .collect(),
        );
    }
}

// Aura::TriggerSpell also checks the shield when the trigger has no spell definition.
pub(super) fn missing_trigger(
    ctx: &ReducerContext,
    source: u32,
    trigger: u32,
    target: u64,
) -> bool {
    if source == EARTHSHATTERER
        && (trigger == 0 || ctx.db.game_spell().spell_id().find(trigger).is_none())
    {
        check_shield(ctx, target);
        return true;
    }
    false
}

fn flametongue_damage(points: i32, power: i32, delay_ms: u32) -> f32 {
    let speed = 0.001 * delay_ms as f32;
    (points as f32 + 3.85 * power as f32) * 0.01 * speed
}

fn rockbiter_threat(points: i32, attack_ms: u32) -> i64 {
    i64::from(points) * i64::from(attack_ms) / 1000
}

fn flametongue(
    ctx: &ReducerContext,
    request: &CastRequest,
    target: u64,
    school: u8,
    points: i32,
) -> Result<(), String> {
    let Some(weapon) = request
        .cast_item
        .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
        .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
    else {
        return Ok(());
    };
    let power = spell_power(ctx, request.caster_guid, school);
    let amount = bonuses::round_damage(
        ctx,
        target,
        flametongue_damage(points, power, weapon.delay_ms),
    );
    let mut child = CastRequest::new(request.caster_guid, 10444, request.level, target);
    child.cast_item = request.cast_item;
    custom_cast(ctx, child, CastOrigin::Triggered, amount)
}

fn custom_cast(
    ctx: &ReducerContext,
    request: CastRequest,
    origin: CastOrigin,
    amount: i32,
) -> Result<(), String> {
    let mut spell = LoadedSpell::load(ctx, request.spell_id)?;
    let first = spell
        .effects
        .iter_mut()
        .find(|e| e.effect_index == 0)
        .ok_or("custom cast lacks effect zero")?;
    first.base_points = amount;
    cast_triggered_with_origin(ctx, &request, &spell, origin).map_err(String::from)
}

// ShamanManaTideAuraScript replaces the default trigger with a self cast for the aura amount.
pub(super) fn mana_tide(ctx: &ReducerContext, aura: &Aura, unit: &WorldEntity, level: u8) -> bool {
    if aura.spell_id != 16191 {
        return false;
    }
    if unit.guid == aura.caster_guid && crate::combat::is_totem(ctx, unit) {
        return true;
    }
    let request = CastRequest::new(unit.guid, aura.eff_p1 as u32, level, unit.guid);
    let origin = CastOrigin::AuraTriggered {
        source_spell: aura.spell_id,
        periodic: true,
        raising_spell: 0,
        added_points: 0,
    };
    if let Err(error) = custom_cast(ctx, request, origin, aura.amount) {
        log::info!("Mana Tide trigger failed: {error}");
    }
    true
}

pub(super) fn scripted_effect(
    ctx: &ReducerContext,
    request: &CastRequest,
    origin: CastOrigin,
    spell: &Spell,
    effect: &SpellEffect,
    target: u64,
    points: i32,
) {
    let caster = request.caster_guid;
    match spell.spell_id {
        18350
            if matches!(
                origin,
                CastOrigin::AuraTriggered {
                    source_spell: EARTHSHATTERER,
                    ..
                }
            ) =>
        {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .is_some_and(|unit| unit.is_player())
            {
                check_shield(ctx, target);
            }
        }
        20865..=20868 | 20870 | 20871 if spell.family_name == SHAMAN => {
            if crate::threat::threat_of(ctx, target, caster) > 0 {
                if let Some(unit) = ctx.db.game_world_entity().guid().find(caster) {
                    let delay =
                        crate::combat::attack_time(ctx, &unit, crate::combat::HitSource::MainHand);
                    crate::threat::add_threat(ctx, target, caster, rockbiter_threat(points, delay));
                }
            }
        }
        8026 | 8028 | 8029 | 8248 | 8253 | 10445 | 10523 | 16343 | 16344 | 16389
            if effect.effect_index == 0 =>
        {
            if let Err(error) = flametongue(ctx, request, target, spell.school_mask, points) {
                log::info!("Flametongue Attack failed: {error}");
            }
        }
        _ => {}
    }
}

pub(super) fn heal_proc(row: &Aura) -> bool {
    match row.eff_kind {
        super::A_FLAG => matches!(row.spell_id, 28823 | 28849),
        super::A_PROC_TRIGGER => matches!(row.spell_id, 23551 | 23572),
        _ => false,
    }
}

fn totemic_power(class: u8) -> Option<u32> {
    match class {
        2 | 5 | 7 | 11 => Some(28824),
        8 | 9 => Some(28825),
        3 | 4 => Some(28826),
        1 => Some(28827),
        _ => None,
    }
}

fn shield_trigger(spell: u32) -> Option<u32> {
    match spell {
        324 => Some(26364),
        325 => Some(26365),
        905 => Some(26366),
        945 => Some(26367),
        8134 => Some(26369),
        10431 => Some(26370),
        10432 => Some(26363),
        _ => None,
    }
}

// UnitAuraProcHandler.cpp overrides the DBC trigger and target for these Shaman auras.
pub(super) fn proc_cast(
    ctx: &ReducerContext,
    row: &Aura,
    other: u64,
    raising: u32,
    flags: u64,
    visual: u32,
) -> Option<bool> {
    let owner = row.target_guid;
    let (trigger, target) = match (row.eff_kind, row.spell_id) {
        (super::A_FLAG, 28823) => {
            let Some(buff) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(other)
                .and_then(|unit| totemic_power(unit.class()))
            else {
                return Some(false);
            };
            (buff, other)
        }
        (super::A_FLAG, 28849) => (28850, owner),
        (super::A_PROC_TRIGGER, id) if flags & (1 << 10) != 0 && visual == 37 => {
            let Some(trigger) = shield_trigger(id) else {
                return Some(false);
            };
            (trigger, other)
        }
        (super::A_PROC_TRIGGER, 23551) => (23552, other),
        (super::A_PROC_TRIGGER, 23552) => (27635, other),
        (super::A_PROC_TRIGGER, 23572) => {
            let Some(spell) = ctx.db.game_spell().spell_id().find(raising) else {
                return Some(false);
            };
            let refund = (u64::from(spell.cost) * 35 / 100) as i32;
            if refund > 0 {
                let request = CastRequest::new(owner, 23571, row.level, owner);
                let origin = CastOrigin::AuraTriggered {
                    source_spell: row.spell_id,
                    periodic: false,
                    raising_spell: raising,
                    added_points: 0,
                };
                return Some(custom_cast(ctx, request, origin, refund).is_ok());
            }
            (23571, owner)
        }
        _ => return None,
    };
    Some(
        super::cast_aura_triggered(
            ctx,
            row.spell_id,
            owner,
            trigger,
            row.level,
            target,
            raising,
        )
        .is_ok(),
    )
}

pub(super) fn healing_way(ctx: &ReducerContext, spell: &Spell, target: u64) -> f32 {
    if spell.family_name != SHAMAN || spell.family_flags & 0x40 == 0 {
        return 1.0;
    }
    auras_on(ctx, target)
        .filter(|a| a.spell_id == 29203 && a.eff_kind == super::A_FLAG)
        .map(|a| 1.0 + crate::modifiers::stacked_amount(a.amount, a.stacks) as f32 / 100.0)
        .product()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_wolf_displaces_water_walking_effect_zero_only() {
        let mut spell = Spell::blank(2645, "Ghost Wolf");
        assert_eq!(displaced_effect(&spell), None);
        spell.family_name = 11;
        assert_eq!(
            displaced_effect(&spell),
            Some(SpellEffect::blank(546, 0).id)
        );
        spell.spell_id = 546;
        assert_eq!(displaced_effect(&spell), None);
    }

    #[test]
    fn earthshatterer_accepts_any_lightning_shield_rank_only_in_the_shaman_family() {
        let mut spell = Spell::blank(324, "Lightning Shield");
        spell.family_flags = 0x401;
        assert!(!lightning_shield(&spell));
        spell.family_name = 11;
        assert!(lightning_shield(&spell));
        spell.family_flags = 0x800;
        assert!(!lightning_shield(&spell));
    }

    #[test]
    fn totemic_power_uses_the_healed_units_class() {
        for (class, buff) in [
            (1, 28827),
            (2, 28824),
            (3, 28826),
            (4, 28826),
            (5, 28824),
            (7, 28824),
            (8, 28825),
            (9, 28825),
            (11, 28824),
        ] {
            assert_eq!(totemic_power(class), Some(buff));
        }
        assert_eq!(totemic_power(0), None);
    }

    #[test]
    fn lightning_shield_uses_the_nonsequential_rank_triggers() {
        assert_eq!(
            [324, 325, 905, 945, 8134, 10431, 10432].map(shield_trigger),
            [26364, 26365, 26366, 26367, 26369, 26370, 26363].map(Some)
        );
        assert_eq!(shield_trigger(23552), None);
    }

    #[test]
    fn weapon_procs_scale_before_rounding() {
        assert_eq!(rockbiter_threat(19, 2750), 52);
        assert!((flametongue_damage(1000, 100, 2500) - 34.625).abs() < 0.0001);
    }
}
