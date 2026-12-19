//! Warlock spell scripts from vmangos spell_warlock.cpp.
use spacetimedb::ReducerContext;

use super::cast::resolve::{custom_cast, CastOrigin, CastRequest, LoadedSpell};
use super::{
    auras_on, cast_triggered, shed_auras, CastGateRefusal, CastRefusalReason, A_PERIODIC_DAMAGE,
};
use crate::{game_spell, game_world_entity, Spell, SpellEffect, WorldEntity};
use lyracore_shared::spell::taxonomy::{A_MOD_STAT, SPELLMOD_OP_COST, STAT_INT, STAT_SPI};

// WarlockCreateHealthstoneScript executes DoCreateItem directly, bypassing EffectCreateItem's log.
pub(super) fn scripted_healthstone(spell: u32) -> bool {
    matches!(spell, 6201 | 6202 | 5699 | 11729 | 11730)
}

pub(super) fn product(ctx: &ReducerContext, caster: u64, e: &crate::SpellEffect) -> u32 {
    let base = e.p0.max(0) as u32;
    if !scripted_healthstone(e.spell_id) {
        return base;
    }
    let talent = auras_on(ctx, caster)
        .find(|a| matches!(a.spell_id, 18692 | 18693))
        .map(|a| a.spell_id);
    healthstone(base, talent)
}

fn healthstone(base: u32, talent: Option<u32>) -> u32 {
    let rank_one = match base {
        5512 => 19004,
        5511 => 19006,
        5509 => 19008,
        5510 => 19010,
        9421 => 19012,
        _ => return base,
    };
    match talent {
        Some(18692) => rank_one,
        Some(18693) => rank_one + 1,
        _ => base,
    }
}

pub(super) fn conflagrate(spell: u32) -> bool {
    matches!(spell, 17962 | 18930..=18932)
}

fn immolate(spell: &Spell) -> bool {
    spell.family_name == 5 && spell.family_flags & (1 << 2) != 0
}

fn own_immolate(ctx: &ReducerContext, caster: u64, target: u64) -> Option<u32> {
    auras_on(ctx, target)
        .filter(|a| a.caster_guid == caster && a.eff_kind == A_PERIODIC_DAMAGE)
        .map(|a| a.spell_id)
        .find(|&id| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(id)
                .is_some_and(|s| immolate(&s))
        })
}

pub(super) fn check_conflagrate(
    ctx: &ReducerContext,
    caster: u64,
    target: Option<u64>,
) -> Result<(), CastGateRefusal> {
    let Some(target) = target else {
        return Err(CastGateRefusal::other(
            CastRefusalReason::BadImplicitTargets,
            "Conflagrate needs a unit target",
        ));
    };
    if own_immolate(ctx, caster, target).is_none() {
        return Err(CastGateRefusal::other(
            CastRefusalReason::TargetAuraState,
            "Conflagrate needs the caster's Immolate",
        ));
    }
    Ok(())
}

pub(super) fn consume_immolate(ctx: &ReducerContext, caster: u64, target: u64) {
    if let Some(id) = own_immolate(ctx, caster, target) {
        shed_auras(
            ctx,
            auras_on(ctx, target)
                .filter(|a| a.caster_guid == caster && a.spell_id == id)
                .collect(),
        );
    }
}

fn trigger(ctx: &ReducerContext, caster: u64, level: u8, spell: u32) {
    if let Err(err) = cast_triggered(ctx, caster, spell, level, caster) {
        spacetimedb::log::info!("warlock spell {spell} on {caster} did not resolve: {err}");
    }
}

const SACRIFICES: [(u32, u32); 4] = [(416, 18789), (417, 18792), (1860, 18790), (1863, 18791)];

pub(super) fn sacrifice(ctx: &ReducerContext, caster: u64, target: u64, level: u8) {
    let Some(pet) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|pet| pet.owner_guid == caster && !pet.dead)
    else {
        return;
    };
    if let Some((_, buff)) = SACRIFICES.iter().find(|(entry, _)| *entry == pet.entry) {
        trigger(ctx, caster, level, *buff);
    }
    // EffectInstaKill still executes when the script doesn't recognize the demon.
    crate::native::spell::instant_kill(ctx, caster, target, 18788);
    // EffectInstaKill supplies final physical damage, bypassing armor and absorbs.
    let damage = crate::combat::final_damage(ctx, target, pet.health);
    let hit = crate::combat::Hit::spell(crate::combat::HitSource::Spell, 18788, false);
    crate::combat::apply_hit(ctx, caster, target, damage, hit);
}

pub(crate) fn clear_sacrifice(ctx: &ReducerContext, owner: u64) {
    // Spell::EffectSummonPet removes the four buffs carrying override class script 2228.
    shed_auras(
        ctx,
        auras_on(ctx, owner)
            .filter(|a| SACRIFICES.iter().any(|&(_, id)| id == a.spell_id))
            .collect(),
    );
}

fn tap_cost(
    ctx: &ReducerContext,
    caster: u64,
    spell: &Spell,
    effect: &SpellEffect,
    points: i32,
) -> f32 {
    let (flat, pct) = super::spell_mod(ctx, caster, SPELLMOD_OP_COST, spell);
    let cost = super::apply_signed_spell_mod(i64::from(points), flat, pct).max(0);
    let done = super::bonuses::spell_damage_done_float(
        ctx,
        spell,
        effect,
        caster,
        caster,
        cost as f32,
        false,
    );
    super::bonuses::spell_damage_taken(ctx, spell, effect, caster, caster, done, 1)
}

fn can_pay(health: u32, cost: f32) -> bool {
    health > cost.ceil() as u32
}

pub(super) fn is_life_tap(spell: u32) -> bool {
    matches!(spell, 1454..=1456 | 11687..=11689)
}

pub(super) fn check_life_tap(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &LoadedSpell,
) -> Result<(), CastGateRefusal> {
    if !is_life_tap(spell.header.spell_id) {
        return Ok(());
    }
    if let Some(e) = spell.effects.iter().find(|e| e.effect_index == 0) {
        let cost = tap_cost(ctx, caster.guid, &spell.header, e, e.base_points);
        if !can_pay(caster.health, cost) {
            return Err(CastGateRefusal::other(
                CastRefusalReason::Fizzle,
                "Life Tap would be lethal",
            ));
        }
    }
    Ok(())
}

fn tap_mana(paid: i32, bonuses: impl Iterator<Item = i32>) -> i32 {
    bonuses.fold(paid, |mana, bonus| mana * (100 + bonus) / 100)
}

pub(super) fn life_tap(
    ctx: &ReducerContext,
    caster: u64,
    spell: &Spell,
    effect: &SpellEffect,
    points: i32,
) {
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let cost = tap_cost(ctx, caster, spell, effect, points);
    let paid = super::bonuses::round_damage(ctx, caster, cost);
    if unit.health <= paid as u32 {
        crate::native::spell::fizzle(ctx, caster, spell.spell_id);
        return;
    }
    let level = unit.level as u8;
    // spell_warlock.cpp:145–159 pays before casting 31818. Its energize
    // log precedes the map's health update, even when mana is already full.
    unit.health -= paid as u32;
    crate::pass::defer_health_updates(|| unit.update(ctx));
    // Improved Life Tap ranks carry the Warlock dummy aura with icon 208.
    let bonuses = auras_on(ctx, caster)
        .filter(|a| matches!(a.spell_id, 18182 | 18183))
        .map(|a| a.amount);
    let request = CastRequest::new(caster, 31818, level, caster);
    if let Err(err) = custom_cast(ctx, request, CastOrigin::Triggered, tap_mana(paid, bonuses)) {
        spacetimedb::log::info!("Life Tap mana grant on {caster} failed: {err}");
    }
}

fn idiocy_tick(caster: u64, target: u64, stats: impl Iterator<Item = (i32, i32)>) -> bool {
    if caster == target {
        return false;
    }
    let (mut intellect, mut spirit) = (0, 0);
    for (stat, amount) in stats {
        if stat == i32::from(STAT_INT) {
            intellect += amount;
        } else if stat == i32::from(STAT_SPI) {
            spirit += amount;
        }
    }
    intellect > -90 || spirit > -90
}

pub(super) fn reapply_idiocy(ctx: &ReducerContext, caster: u64, target: u64) -> bool {
    let stats = auras_on(ctx, target)
        .filter(|a| a.spell_id == 1010 && a.eff_kind == A_MOD_STAT)
        .map(|a| {
            (
                a.eff_p0,
                crate::modifiers::stacked_amount(a.amount, a.stacks),
            )
        });
    idiocy_tick(caster, target, stats)
}

fn inferno_casts(caster: u64, demon: u64) -> [(u64, u32, u64); 3] {
    [
        (caster, 20882, demon),
        (demon, 22707, demon),
        (demon, 22703, demon),
    ]
}

pub(super) fn inferno(ctx: &ReducerContext, caster: u64, demon: u64, level: u8) {
    for (source, spell, target) in inferno_casts(caster, demon) {
        if let Err(err) = cast_triggered(ctx, source, spell, level, target) {
            spacetimedb::log::info!("Inferno child {spell} on {target} failed: {err}");
        }
    }
}

fn devour_heal(spell: u32) -> Option<u32> {
    match spell {
        19505 => Some(19658),
        19731 => Some(19732),
        19734 => Some(19733),
        19736 => Some(19735),
        _ => None,
    }
}

pub(super) fn successful_dispel(ctx: &ReducerContext, caster: u64, level: u8, spell: u32) {
    if let Some(heal) = devour_heal(spell) {
        trigger(ctx, caster, level, heal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflagrate_matches_the_immolate_family_bit_only_for_warlocks() {
        for rank in [17962, 18930, 18931, 18932] {
            assert!(conflagrate(rank));
        }
        assert!(!conflagrate(18933));
        let mut spell = Spell::blank(348, "Immolate");
        spell.family_flags = 0x84;
        assert!(!immolate(&spell));
        spell.family_name = 5;
        assert!(immolate(&spell));
        spell.family_flags = 0x80;
        assert!(!immolate(&spell));
    }

    #[test]
    fn improved_healthstone_selects_the_product_for_each_spell_and_talent_rank() {
        for (i, base) in [5512, 5511, 5509, 5510, 9421].into_iter().enumerate() {
            assert_eq!(healthstone(base, None), base);
            assert_eq!(healthstone(base, Some(18692)), 19004 + 2 * i as u32);
            assert_eq!(healthstone(base, Some(18693)), 19005 + 2 * i as u32);
        }
    }
    #[test]
    fn life_tap_requires_survival_after_rounding_and_scales_only_the_mana() {
        assert!(!can_pay(101, 100.1));
        assert!(can_pay(102, 100.1));
        assert_eq!(tap_mana(101, [].into_iter()), 101);
        assert_eq!(tap_mana(101, [10].into_iter()), 111);
        assert_eq!(tap_mana(101, [20].into_iter()), 121);
    }

    #[test]
    fn idiocy_stops_on_self_casts_or_when_both_stat_losses_reach_ninety() {
        let int = i32::from(STAT_INT);
        let spi = i32::from(STAT_SPI);
        assert!(!idiocy_tick(1, 1, [].into_iter()));
        assert!(idiocy_tick(1, 2, [(int, -90), (spi, -89)].into_iter()));
        assert!(idiocy_tick(1, 2, [(int, -89), (spi, -90)].into_iter()));
        assert!(!idiocy_tick(
            1,
            2,
            [(int, -60), (int, -30), (spi, -95)].into_iter()
        ));
    }

    #[test]
    fn inferno_enslaves_before_the_infernal_roots_and_blasts() {
        assert_eq!(
            inferno_casts(7, 42),
            [(7, 20882, 42), (42, 22707, 42), (42, 22703, 42)]
        );
    }

    #[test]
    fn devour_magic_uses_the_heal_of_its_rank() {
        assert_eq!(
            [19505, 19731, 19734, 19736, 527].map(devour_heal),
            [Some(19658), Some(19732), Some(19733), Some(19735), None]
        );
    }
}
