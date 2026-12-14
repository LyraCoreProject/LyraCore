//! The stats a Character's pet takes from its level: vmangos `Pet::InitStatsForLevel` writes them
//! and the `Pet::Update*` folds read them.

use lyracore_shared::packing::power_type::FOCUS;
use lyracore_shared::spell::taxonomy::{
    COMBAT_ATTACK_POWER, STAT_AGI, STAT_INT, STAT_SPI, STAT_STA, STAT_STR,
};
use spacetimedb::ReducerContext;

use super::catalogue::{pet_level_stats, PetLevelStats, HUNTER_PET_STATS_ENTRY};
use super::hunter_pet::PetKind;
use crate::{game_creature_template, game_world_entity, WorldEntity};

/// vmangos `Pet::UpdateAttackPowerAndDamage` gives the Imp its Strength less 10.
const IMP_ENTRY: u32 = 416;

/// vmangos `Pet::InitStatsForLevel`: the pet takes `level` and that level's create stats at full
/// health, a Hunter pet from the row every Hunter pet shares and a summoned pet from its own
/// entry's. A summoned pet whose entry has no row at `level` still takes it. `false` for a Hunter
/// pet whose level has no row; the pet is then left as it was.
pub(super) fn take_level(
    ctx: &ReducerContext,
    pet: &mut WorldEntity,
    kind: PetKind,
    level: u32,
) -> bool {
    let hunter = matches!(kind, PetKind::Hunter { .. });
    let entry = if hunter {
        HUNTER_PET_STATS_ENTRY
    } else {
        pet.entry
    };
    let Some(stats) = pet_level_stats(ctx, entry, level) else {
        if !hunter {
            take_template_level(ctx, pet, level);
        }
        return !hunter;
    };
    pet.level = level;
    // A summoned pet's row with no armor leaves the template's.
    if hunter || stats.armor != 0 {
        pet.armor = stats.armor;
    }
    pet.strength = stats.strength;
    pet.agility = stats.agility;
    pet.stamina = stats.stamina;
    pet.intellect = stats.intellect;
    pet.spirit = stats.spirit;
    let pools = pools(ctx, pet, &stats, hunter);
    pet.max_health = pools.max_health;
    pet.health = pet.max_health;
    if let Some(mana) = pools.max_mana {
        pet.init_creature_power(mana);
    }
    true
}

/// vmangos `Pet::InitStatsForLevel` without a pet level stats row, from the template's range.
fn take_template_level(ctx: &ReducerContext, pet: &mut WorldEntity, level: u32) {
    pet.level = level;
    let stats = ctx
        .db
        .game_creature_template()
        .entry()
        .find(pet.entry)
        .and_then(|template| super::catalogue::level_stats(ctx, &template, level));
    if let Some(stats) = stats {
        pet.max_health = stats.health.max(1);
        pet.armor = stats.armor;
        pet.init_creature_power(stats.mana);
    }
    pet.health = pet.max_health;
}

/// vmangos `Pet::LoadPetFromDB`: health, and mana if `fill_mana`, settle after the pet Auras.
pub(super) fn settle_vitals(
    ctx: &ReducerContext,
    pet_guid: u64,
    health: impl FnOnce(u32) -> u32,
    fill_mana: bool,
) {
    let Some(mut pet) = ctx.db.game_world_entity().guid().find(pet_guid) else {
        return;
    };
    let health = health(pet.max_health);
    let power = if fill_mana { pet.max_power } else { pet.power };
    if (health, power) != (pet.health, pet.power) {
        pet.health = health;
        pet.power = power;
        pet.update(ctx);
    }
}

struct PetPools {
    max_health: u32,
    /// `None` for a Hunter pet, whose pool is focus.
    max_mana: Option<u32>,
}

/// vmangos `Creature::UpdateMaxHealth` and `Creature::UpdateMaxPower` for a pet.
fn pools(ctx: &ReducerContext, pet: &WorldEntity, row: &PetLevelStats, hunter: bool) -> PetPools {
    let stat = |stat| crate::modifiers::effective_stat(ctx, pet, stat);
    PetPools {
        max_health: pool_from_stat(row.health, pet.stamina, stat(STAT_STA), 10).max(1),
        max_mana: (!hunter).then(|| pool_from_stat(row.mana, pet.intellect, stat(STAT_INT), 15)),
    }
}

fn pool_from_stat(create_pool: u32, create_stat: u32, stat: u32, per_point: i64) -> u32 {
    let gained = i64::from(stat) - i64::from(create_stat);
    (i64::from(create_pool) + gained * per_point).clamp(0, i64::from(u32::MAX)) as u32
}

/// Caps what the pet has at its refolded pools; `false` for no pet with a level row, or no change.
pub(crate) fn refold_pools(ctx: &ReducerContext, pet: &mut WorldEntity) -> bool {
    if pet.owner_guid == 0 || pet.guid != super::pet_guid_for(pet.owner_guid) {
        return false;
    }
    let hunter = matches!(super::live_pet_kind(ctx, pet.guid), PetKind::Hunter { .. });
    let entry = if hunter {
        HUNTER_PET_STATS_ENTRY
    } else {
        pet.entry
    };
    let Some(row) = pet_level_stats(ctx, entry, pet.level) else {
        return false;
    };
    let pools = pools(ctx, pet, &row, hunter);
    let max_mana = pools
        .max_mana
        .filter(|_| pet.power_type() == lyracore_shared::packing::power_type::MANA)
        .unwrap_or(pet.max_power);
    if (pools.max_health, max_mana) == (pet.max_health, pet.max_power) {
        return false;
    }
    pet.max_health = pools.max_health;
    pet.health = pet.health.min(pet.max_health);
    pet.max_power = max_mana;
    pet.power = pet.power.min(max_mana);
    true
}

/// vmangos `Pet::SynchronizeLevelWithOwner`: a summoned pet that is out takes its owner's new
/// level. A Hunter pet never passes its owner, so an owner's level-up leaves it alone.
pub(crate) fn owner_levelled(ctx: &ReducerContext, owner_guid: u64, level: u32) {
    let Some(mut pet) = super::pet_of(ctx, owner_guid).filter(|pet| !pet.dead) else {
        return;
    };
    let kind = super::live_pet_kind(ctx, pet.guid);
    if kind == PetKind::Summoned && pet.level != level && take_level(ctx, &mut pet, kind, level) {
        let pet = pet.update(ctx);
        crate::native::pet::sheet_changed(ctx, &pet);
    }
}

/// vmangos `Pet::UpdateArmor`: the armor each point of the pet's Agility adds.
pub(crate) fn agility_armor(pet: &WorldEntity) -> u32 {
    if pet.power_type() == FOCUS {
        2
    } else {
        1
    }
}

/// vmangos `Pet::InitStatsForLevel`: a Hunter pet's swing from its level and attack time alone.
fn hunter_pet_base_swing(level: u32, attack_time_ms: u32) -> (f32, f32) {
    let scale = level as f32 * 1.05 * attack_time_ms as f32 / 2_000.0;
    (scale * 1.15, scale * 1.45)
}

/// vmangos `Pet::UpdateAttackPowerAndDamage`: a pet's attack power before its Auras.
fn base_attack_power(entry: u32, strength: u32) -> i32 {
    let strength = i32::try_from(strength).unwrap_or(i32::MAX);
    if entry == IMP_ENTRY {
        strength.saturating_sub(10)
    } else {
        strength.saturating_mul(2).saturating_sub(20)
    }
}

/// vmangos `Pet::UpdateDamagePhysical`: attack power moves 30 percent of a pet's swing.
fn scale_for_attack_power(range: (f32, f32), create: f32, now: f32) -> (f32, f32) {
    let scale = if create > 0.0 {
        0.7 + 0.3 * now / create
    } else {
        1.0
    };
    (range.0 * scale, range.1 * scale)
}

fn attack_power_now(ctx: &ReducerContext, pet: &WorldEntity) -> (i32, f32) {
    let base = base_attack_power(
        pet.entry,
        crate::modifiers::effective_stat(ctx, pet, STAT_STR),
    );
    let bonus = crate::modifiers::combat_field_bonus(ctx, pet.guid, COMBAT_ATTACK_POWER);
    let multiplier = crate::combat::melee_attack_power_multiplier(ctx, pet.guid);
    (
        base,
        base.saturating_add(bonus).max(0) as f32 * (1.0 + multiplier),
    )
}

fn swing_range(ctx: &ReducerContext, pet: &WorldEntity) -> Option<(f32, f32)> {
    let (base, now) = attack_power_now(ctx, pet);
    match super::live_pet_kind(ctx, pet.guid) {
        // A Hunter pet's create attack power comes from its level row's Strength.
        PetKind::Hunter { .. } => Some(scale_for_attack_power(
            hunter_pet_base_swing(pet.level, pet.base_attack_time_ms),
            base_attack_power(pet.entry, pet.strength) as f32,
            now,
        )),
        PetKind::Summoned => pet_level_stats(ctx, pet.entry, pet.level)
            .filter(|stats| stats.damage_min > 0.0 && stats.damage_max > 0.0)
            .map(|stats| {
                scale_for_attack_power((stats.damage_min, stats.damage_max), base as f32, now)
            }),
    }
}

/// The swing range of a pet before happiness and disarm. `None` for any other unit,
/// and for a summoned pet whose level row names no damage, which swings as its template does.
pub(crate) fn pet_swing_range(ctx: &ReducerContext, pet: &WorldEntity) -> Option<(u32, u32)> {
    use crate::game_live_pet_kind;

    // A creature-owned summon also uses its pet row. Other guardians can share
    // the owner's low GUID but have no live pet record.
    let is_pet = super::pet_power::is_character_pet(pet)
        || (pet.owner_guid != 0
            && pet.guid == super::pet_guid_for(pet.owner_guid)
            && ctx
                .db
                .game_live_pet_kind()
                .pet_guid()
                .find(pet.guid)
                .is_some());
    is_pet
        .then(|| swing_range(ctx, pet))
        .flatten()
        .map(|(min, max)| (min as u32, max as u32))
}

/// What the pet tab of the owner's client shows and no stored row holds.
pub(crate) struct PetSheet {
    /// Strength, Agility, Stamina, Intellect and Spirit.
    pub(crate) stats: [u32; 5],
    pub(crate) armor: u32,
    pub(crate) attack_power: i32,
    /// UNIT_FIELD_ATTACK_POWER_MODS: the positive mods low, the negative mods high.
    pub(crate) attack_power_mods: u32,
    pub(crate) attack_power_multiplier: f32,
    pub(crate) damage: Option<(f32, f32)>,
}

pub(crate) fn pet_sheet(ctx: &ReducerContext, pet: &WorldEntity) -> PetSheet {
    let stat = |stat| crate::modifiers::effective_stat(ctx, pet, stat);
    PetSheet {
        stats: [STAT_STR, STAT_AGI, STAT_STA, STAT_INT, STAT_SPI].map(stat),
        armor: crate::modifiers::effective_armor(ctx, pet),
        attack_power: attack_power_now(ctx, pet).0,
        attack_power_mods: crate::combat::attack_power_modifiers(
            ctx,
            pet.guid,
            COMBAT_ATTACK_POWER,
        ),
        attack_power_multiplier: crate::combat::melee_attack_power_multiplier(ctx, pet.guid),
        // vmangos `Pet::UpdateDamagePhysical` keeps the fractions the pet tab shows.
        damage: super::pet_power::is_character_pet(pet)
            .then(|| swing_range(ctx, pet))
            .flatten()
            .map(|(min, max)| {
                let scale = super::pet_care::swing_happiness_scale(ctx, pet.guid);
                (min * scale, max * scale)
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hunter_pets_swing_follows_its_level_and_attack_time() {
        // vmangos: level * 1.15 * 1.05 * attack time / 2000, and 1.45 for the upper bound.
        let (min, max) = hunter_pet_base_swing(60, 2_000);
        assert!((min - 72.45).abs() < 0.01 && (max - 91.35).abs() < 0.01);
        let (min, max) = hunter_pet_base_swing(10, 1_500);
        assert!((min - 9.056).abs() < 0.01 && (max - 11.418).abs() < 0.01);
    }

    #[test]
    fn each_point_of_a_stat_above_or_below_the_create_stat_moves_the_pool() {
        assert_eq!(pool_from_stat(457, 60, 60, 10), 457);
        assert_eq!(pool_from_stat(457, 60, 70, 10), 557);
        assert_eq!(pool_from_stat(643, 70, 50, 15), 343);
        assert_eq!(pool_from_stat(100, 70, 0, 15), 0);
    }

    #[test]
    fn attack_power_is_twice_strength_less_20_and_the_imps_strength_less_10() {
        assert_eq!(base_attack_power(1_860, 100), 180);
        assert_eq!(base_attack_power(IMP_ENTRY, 100), 90);
        assert_eq!(base_attack_power(1_860, 0), -20);
    }

    #[test]
    fn attack_power_moves_30_percent_of_the_swing_and_none_without_create_attack_power() {
        assert_eq!(
            scale_for_attack_power((100.0, 200.0), 180.0, 180.0),
            (100.0, 200.0)
        );
        let (min, max) = scale_for_attack_power((100.0, 200.0), 180.0, 360.0);
        assert!((min - 130.0).abs() < 0.01 && (max - 260.0).abs() < 0.01);
        let (min, _) = scale_for_attack_power((100.0, 200.0), 180.0, 0.0);
        assert!((min - 70.0).abs() < 0.01);
        assert_eq!(
            scale_for_attack_power((100.0, 200.0), -20.0, 50.0),
            (100.0, 200.0)
        );
    }
}
