//! vmangos spell_warlock.cpp. The scripted children are ordinary triggered self casts.
use spacetimedb::ReducerContext;

use super::{
    auras_on, cast_triggered, shed_auras, CastGateRefusal, CastRefusalReason, A_PERIODIC_DAMAGE,
};
use crate::{game_spell, game_world_entity, Spell};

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
    crate::combat::kill_creature(ctx, target, Some(caster));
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
    fn devour_magic_uses_the_heal_of_its_rank() {
        assert_eq!(
            [19505, 19731, 19734, 19736, 527].map(devour_heal),
            [Some(19658), Some(19732), Some(19733), Some(19735), None]
        );
    }
}
