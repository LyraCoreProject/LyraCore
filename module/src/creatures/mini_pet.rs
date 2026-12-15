//! A Character's mini-pet occupies its own world entity key, independent of pet commands and saves.
use crate::{game_creature_template, game_world_entity, SpellEffect, WorldEntity};
use lyracore_shared::guid;
use spacetimedb::ReducerContext;

// Bit 47 marks Character pets. Bit 46 separates the mini-pet from the combat pet.
fn slot(owner: u64) -> Option<u64> {
    const MINI: u64 = 1 << 46;
    (owner != 0 && owner < MINI).then(|| guid::character_pet(owner) | MINI)
}

pub(crate) fn is_mini_pet(guid: u64, owner: u64) -> bool {
    slot(owner) == Some(guid)
}

pub(crate) fn current(ctx: &ReducerContext, owner: &WorldEntity) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(slot(owner.guid)?)
        .filter(|pet| {
            pet.owner_guid == owner.guid
                && !pet.dead
                && crate::helpers::in_same_partition(pet, owner.map_id, owner.instance_id)
        })
}

pub(crate) fn remove(ctx: &ReducerContext, owner: u64) {
    let Some(guid) = slot(owner) else { return };
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|pet| pet.owner_guid == owner)
    {
        super::despawn_creature_entity(ctx, guid);
    }
}

/// Spell::EffectSummonCritter checks the template before dismissing the previous occupant.
pub(crate) fn summon(
    ctx: &ReducerContext,
    caster: u64,
    effect: &SpellEffect,
    destination: bool,
) -> Option<u64> {
    let guid = slot(caster)?;
    if effect.p0_kind != crate::spell::P_ENTRY || effect.p0 <= 0 {
        return None;
    }
    let entities = ctx.db.game_world_entity();
    let owner = entities
        .guid()
        .find(caster)
        .filter(|owner| owner.is_player() && !owner.dead)?;
    let template = ctx
        .db
        .game_creature_template()
        .entry()
        .find(effect.p0 as u32)
        .or_else(|| {
            spacetimedb::log::warn!(
                "mini-pet spell {} missing creature template {}",
                effect.spell_id,
                effect.p0
            );
            None
        })?;
    if let Some(old) = entities.guid().find(guid) {
        if old.owner_guid != caster {
            return None;
        }
        super::despawn_creature_entity(ctx, guid);
        if old.entry == template.entry {
            return None;
        }
    }
    let pose = crate::world::position(ctx, &owner).pose();
    let mut pet = super::pet::build_owned_pet(ctx, &owner, &template, guid, pose);
    if destination {
        super::pet::place_beside(ctx, &owner, &mut pet, std::f32::consts::FRAC_PI_4);
    }
    pet.unit_bytes_2 |= 0x3800;
    // Pet::Create makes mini-pets immune to both players and NPCs.
    pet.unit_flags |= 0x100 | 0x200;
    let level = pet.level as u8;
    super::mark_summoned_pet(
        ctx,
        &pet,
        effect.spell_id,
        super::pet_stats::template_pools(&pet),
    );
    super::spawn::insert_creature_entity(ctx, pet);
    if let Some(mut live) = entities.guid().find(guid) {
        let at = crate::world::position(ctx, &live);
        let facing = (pose[1] - at.y)
            .atan2(pose[0] - at.x)
            .rem_euclid(std::f32::consts::TAU);
        super::leg::face(ctx, &mut live, facing);
        super::pet::begin_follow(ctx, &live);
        live.update(ctx);
    }
    if template.entry == 15429 {
        let _ = crate::spell::cast_triggered(ctx, guid, 25163, level, guid);
    }
    Some(guid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owners_mini_pet_occupies_the_slot() {
        let owner = u64::from(u32::MAX);
        let pet = slot(owner).unwrap();
        assert_eq!(guid::high(pet), guid::PET);
        assert!(is_mini_pet(pet, owner));
        assert!(!is_mini_pet(pet, owner - 1));
        assert!(!is_mini_pet(guid::character_pet(owner), owner));
        assert!(!is_mini_pet(guid::creature(14305, 1), owner));
        assert_eq!(slot(pet), None);
    }
}
