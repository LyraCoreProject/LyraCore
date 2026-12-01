use lyracore_shared::packing::power_type::FOCUS;
use spacetimedb::ReducerContext;

use crate::WorldEntity;

/// vmangos `Unit::GetCreatePowers(POWER_FOCUS)` for a Hunter pet.
const MAX_FOCUS: u32 = 100;
/// vmangos `Pet::RegenerateFocus`: 25 focus on each tick of its 4 s focus timer.
const FOCUS_PER_REGENERATION: u32 = 25;
pub(crate) const FOCUS_REGEN_MS: u64 = 4_000;

/// Whether `entity` is a Character's pet: not its guardian, totem or any other owned unit.
pub(crate) fn is_character_pet(entity: &WorldEntity) -> bool {
    entity.has_character_owner() && entity.guid == super::pet_guid_for(entity.owner_guid)
}

/// vmangos `Pet::LoadPetFromDB` and `CreateBaseAtCreature`: a Hunter pet shows a full focus pool.
pub(super) fn give_focus(pet: &mut WorldEntity) {
    pet.unit_bytes_0 = (pet.unit_bytes_0 & 0x00FF_FFFF) | u32::from(FOCUS) << 24;
    pet.max_power = MAX_FOCUS;
    pet.power = MAX_FOCUS;
}

/// A summoned pet with a stats row for its owner's level takes that level and the row's stats.
pub(super) fn take_owner_level(ctx: &ReducerContext, pet: &mut WorldEntity, owner_level: u32) {
    let Some(stats) = super::catalogue::pet_level_stats(ctx, pet.entry, owner_level) else {
        return;
    };
    pet.level = owner_level;
    pet.health = stats.health.max(1);
    pet.max_health = pet.health;
    pet.armor = stats.armor;
    pet.power = stats.mana;
    pet.max_power = stats.mana;
}

/// A Hunter pet's focus after `regenerations` focus ticks; `regen_rate` scales each tick.
pub(crate) fn regenerated_focus(pet: &WorldEntity, regenerations: u32, regen_rate: f64) -> u32 {
    if pet.power_type() != FOCUS {
        return pet.power;
    }
    let per_regeneration = (f64::from(FOCUS_PER_REGENERATION) * regen_rate).max(0.0) as u32;
    pet.power
        .saturating_add(per_regeneration.saturating_mul(regenerations))
        .min(pet.max_power)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::packing::power_type::MANA;

    fn hunter_pet(focus: u32) -> WorldEntity {
        let mut pet = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        pet.unit_bytes_0 = 0x0101;
        give_focus(&mut pet);
        pet.power = focus;
        pet
    }

    #[test]
    fn a_hunter_pet_shows_a_full_focus_pool_and_keeps_its_class_byte() {
        let pet = hunter_pet(MAX_FOCUS);
        assert_eq!(
            (pet.power_type(), pet.power, pet.max_power, pet.class()),
            (FOCUS, 100, 100, 1)
        );
    }

    #[test]
    fn focus_returns_25_a_tick_scaled_by_the_regeneration_rate_and_stops_at_its_max() {
        assert_eq!(regenerated_focus(&hunter_pet(0), 1, 1.0), 25);
        assert_eq!(regenerated_focus(&hunter_pet(40), 2, 1.0), 90);
        assert_eq!(regenerated_focus(&hunter_pet(90), 1, 1.0), 100);
        // Bestial Discipline rank 2 doubles it: 25 * (100 + 100) / 100.
        assert_eq!(regenerated_focus(&hunter_pet(0), 1, 2.0), 50);
        assert_eq!(regenerated_focus(&hunter_pet(10), 0, 1.0), 10);
    }

    #[test]
    fn a_pool_that_is_not_focus_keeps_its_value() {
        let mut demon = hunter_pet(10);
        demon.unit_bytes_0 = u32::from(MANA) << 24;
        assert_eq!(regenerated_focus(&demon, 3, 1.0), 10);
    }
}
