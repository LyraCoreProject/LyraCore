use spacetimedb::ReducerContext;

use super::{charm_of, held, Hold};
use crate::creatures::PetSummonRefusal;
use crate::spell::{CastGateRefusal, CastRefusalReason, E_SUMMON_PET, E_TAME_CREATURE};
use crate::{game_world_entity, Spell, SpellEffect, WorldEntity};

const SPELL_ATTR_EX_DISMISS_PET_FIRST: u32 = 0x0000_0001;
// vmangos `SPELL_ATTR_EX2_NO_ACTIVE_PETS`, which Tame Beast carries.
const SPELL_ATTR_EX2_NO_ACTIVE_PETS: u32 = 0x0001_0000;

fn refusal(reason: CastRefusalReason, cause: &str) -> CastGateRefusal {
    CastGateRefusal::other(reason, cause)
}

fn dismisses_first(spell: &Spell) -> bool {
    spell.attributes_ex & SPELL_ATTR_EX_DISMISS_PET_FIRST != 0
}

/// vmangos `Spell::CheckCast` for a charm or possess effect, and for a pet summon or a tame by a
/// caster that holds a charm.
pub(in crate::spell) fn check(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effects: &[SpellEffect],
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    let Some((hold, effect)) = effects
        .iter()
        .find_map(|effect| Hold::of_effect(effect).map(|hold| (hold, effect)))
    else {
        return check_pet_taking(ctx, caster, spell, effects);
    };
    let caster_is_charmed = || held(ctx, caster.guid).is_some();
    if hold == Hold::PetPossession {
        if !caster.is_player() {
            return Err(refusal(
                CastRefusalReason::BadTargets,
                "only a Character possesses",
            ));
        }
        if caster_is_charmed() {
            return Err(refusal(CastRefusalReason::Charmed, "the caster is charmed"));
        }
        let Some(pet) = crate::creatures::caster_pet(ctx, caster) else {
            return Err(refusal(CastRefusalReason::NoPet, "the caster has no pet"));
        };
        if charm_of(ctx, caster.guid).is_some_and(|charm| charm.charmed_guid != pet.guid) {
            return Err(refusal(
                CastRefusalReason::AlreadyHaveCharm,
                "the caster holds a charm",
            ));
        }
        if held(ctx, pet.guid).is_some_and(|charm| charm.charmer_guid != caster.guid) {
            return Err(refusal(CastRefusalReason::Charmed, "the pet is charmed"));
        }
        return Ok(());
    }
    if hold == Hold::Possession && !caster.is_player() {
        return Err(refusal(
            CastRefusalReason::BadTargets,
            "only a Character possesses",
        ));
    }
    // vmangos `Aura::HandleAuraAoeCharm` has no check of its own.
    if !super::is_charm_effect(effect) {
        return Ok(());
    }
    if let Some(target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|target| target.guid != caster.guid)
    {
        if held(ctx, target.guid).is_some() {
            return Err(refusal(CastRefusalReason::Charmed, "the target is charmed"));
        }
        // The charmer takes the owner field, so an owned creature cannot be charmed; see charm.toml.
        if !target.is_player() && target.owner_guid != 0 {
            return Err(refusal(
                CastRefusalReason::CantBeCharmed,
                "the target answers to another unit",
            ));
        }
        let level_cap = crate::spell::effect_amount(
            effect.base_points,
            effect.die_sides,
            effect.per_level,
            caster.level,
            spell.spell_level,
            spell.max_level,
            0,
        );
        if i64::from(target.level) > i64::from(level_cap) {
            return Err(refusal(
                CastRefusalReason::TargetLevelTooHigh,
                "the target's level is above the charm's",
            ));
        }
    }
    let dismisses = dismisses_first(spell);
    if !dismisses && crate::creatures::pet_of(ctx, caster.guid).is_some() {
        return Err(refusal(
            CastRefusalReason::AlreadyHaveSummon,
            "the caster has a pet",
        ));
    }
    if !dismisses && charm_of(ctx, caster.guid).is_some() {
        return Err(refusal(
            CastRefusalReason::AlreadyHaveCharm,
            "the caster holds a charm",
        ));
    }
    if caster_is_charmed() {
        return Err(refusal(CastRefusalReason::Charmed, "the caster is charmed"));
    }
    Ok(())
}

/// vmangos refuses a pet summon to a caster that holds a charm unless the spell dismisses first,
/// and a tame with SMSG_PET_TAME_FAILURE as it would for a pet.
fn check_pet_taking(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effects: &[SpellEffect],
) -> Result<(), CastGateRefusal> {
    if !caster.is_player() || charm_of(ctx, caster.guid).is_none() {
        return Ok(());
    }
    let has = |kind| effects.iter().any(|effect| effect.kind == kind);
    if has(E_TAME_CREATURE) || spell.attributes_ex_2 & SPELL_ATTR_EX2_NO_ACTIVE_PETS != 0 {
        return Err(PetSummonRefusal::AnotherPetOut.into());
    }
    if has(E_SUMMON_PET) && !dismisses_first(spell) {
        return Err(refusal(
            CastRefusalReason::AlreadyHaveCharm,
            "the caster holds a charm",
        ));
    }
    Ok(())
}

/// vmangos `Spell::CheckCast`: a charm or a pet summon with SPELL_ATTR_EX_DISMISS_PET_FIRST, as
/// Enslave Demon and the Warlock summons have, frees the caster's charm, and a charm also
/// dismisses its pet.
pub(in crate::spell) fn dismiss_before_cast(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effects: &[SpellEffect],
) {
    if !dismisses_first(spell) {
        return;
    }
    let charms = effects.iter().any(super::is_charm_effect);
    if charms {
        crate::creatures::dismiss_live_pet(ctx, caster.guid);
    }
    if charms || effects.iter().any(|effect| effect.kind == E_SUMMON_PET) {
        super::uncharm(ctx, caster.guid);
    }
}
