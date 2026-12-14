//! The stats a Character's pet takes from its level: vmangos `Pet::InitStatsForLevel` writes them
//! and the `Pet::Update*` folds read them.

use lyracore_shared::packing::power_type::{FOCUS, MANA};
use lyracore_shared::spell::taxonomy::{
    COMBAT_ATTACK_POWER, STAT_AGI, STAT_INT, STAT_SPI, STAT_STA, STAT_STR,
};
use spacetimedb::ReducerContext;

use super::catalogue::{pet_level_stats, PetLevelStats, HUNTER_PET_STATS_ENTRY};
use super::hunter_pet::{game_live_pet_kind, PetKind};
use crate::{game_creature_template, game_world_entity, WorldEntity};

/// vmangos `Pet::UpdateAttackPowerAndDamage` gives the Imp its Strength less 10.
const IMP_ENTRY: u32 = 416;

fn level_row(ctx: &ReducerContext, entry: u32, level: u32, hunter: bool) -> Option<PetLevelStats> {
    pet_level_stats(ctx, entry, level).or_else(|| if hunter { warrior_stats(level) } else { None })
}

// World Source 4641790, creature_classlevelstats class 1 in level order. A Shard without
// the pets import has no unscaled class rows. Hunter pets ignore the wild beast's multipliers.
fn warrior_stats(level: u32) -> Option<PetLevelStats> {
    const LEVELS: [[u32; 7]; 63] = [
        [42, 0, 22, 20, 22, 20, 20],
        [55, 0, 23, 21, 23, 20, 20],
        [71, 25, 24, 21, 24, 20, 21],
        [86, 60, 25, 22, 25, 21, 21],
        [102, 103, 26, 23, 25, 21, 21],
        [120, 156, 27, 24, 26, 21, 22],
        [137, 221, 28, 24, 27, 21, 22],
        [156, 297, 29, 25, 28, 22, 22],
        [176, 386, 30, 26, 29, 22, 23],
        [198, 492, 31, 26, 30, 22, 23],
        [222, 518, 32, 27, 34, 22, 24],
        [247, 552, 33, 28, 38, 23, 25],
        [273, 585, 34, 30, 42, 23, 25],
        [300, 619, 35, 31, 46, 23, 27],
        [328, 653, 37, 32, 51, 24, 28],
        [356, 688, 38, 33, 55, 25, 29],
        [386, 722, 40, 34, 59, 25, 30],
        [417, 755, 42, 36, 63, 25, 30],
        [449, 789, 44, 37, 67, 26, 32],
        [484, 822, 45, 39, 72, 27, 33],
        [521, 858, 47, 39, 76, 27, 34],
        [562, 892, 49, 40, 80, 27, 35],
        [605, 925, 50, 42, 84, 28, 36],
        [651, 959, 52, 43, 88, 28, 37],
        [699, 992, 53, 45, 94, 29, 39],
        [750, 1026, 55, 46, 98, 30, 39],
        [800, 1061, 56, 47, 102, 30, 40],
        [853, 1093, 58, 49, 106, 30, 41],
        [905, 1127, 60, 50, 110, 31, 42],
        [955, 1160, 61, 52, 115, 32, 44],
        [1006, 1194, 63, 53, 120, 32, 44],
        [1057, 1229, 64, 54, 124, 33, 46],
        [1110, 1261, 66, 56, 128, 33, 46],
        [1163, 1296, 67, 57, 132, 33, 48],
        [1220, 1328, 69, 59, 138, 35, 49],
        [1277, 1434, 70, 60, 142, 35, 50],
        [1336, 1546, 72, 61, 146, 35, 52],
        [1395, 1661, 74, 63, 151, 36, 52],
        [1459, 1785, 76, 64, 155, 36, 54],
        [1524, 1914, 78, 66, 160, 37, 55],
        [1585, 2049, 81, 68, 165, 38, 56],
        [1651, 2193, 86, 69, 169, 38, 57],
        [1716, 2343, 91, 71, 174, 39, 58],
        [1782, 2502, 97, 72, 178, 39, 59],
        [1848, 2668, 102, 74, 184, 40, 61],
        [1919, 2723, 104, 75, 188, 41, 62],
        [1990, 2776, 106, 77, 193, 41, 63],
        [2062, 2828, 108, 79, 197, 42, 64],
        [2138, 2883, 110, 80, 202, 42, 66],
        [2215, 2936, 113, 82, 207, 43, 67],
        [2292, 2988, 115, 84, 212, 44, 68],
        [2371, 3043, 117, 85, 216, 44, 69],
        [2453, 3096, 119, 87, 221, 45, 70],
        [2533, 3148, 122, 89, 226, 45, 72],
        [2614, 3201, 124, 91, 231, 47, 73],
        [2699, 3256, 127, 92, 236, 47, 74],
        [2784, 3308, 129, 94, 241, 48, 76],
        [2871, 3361, 131, 96, 245, 48, 77],
        [2961, 3414, 134, 98, 250, 49, 78],
        [3052, 3466, 136, 100, 256, 50, 80],
        [3144, 3521, 139, 101, 261, 50, 81],
        [3237, 3574, 141, 103, 266, 51, 82],
        [3331, 3625, 144, 106, 271, 51, 84],
    ];
    let &[health, armor, strength, agility, stamina, intellect, spirit] =
        LEVELS.get(level.checked_sub(1)? as usize)?;
    Some(PetLevelStats {
        id: (u64::from(HUNTER_PET_STATS_ENTRY) << 8) | u64::from(level),
        entry: HUNTER_PET_STATS_ENTRY,
        level,
        health,
        mana: 0,
        armor,
        strength,
        agility,
        stamina,
        intellect,
        spirit,
        damage_min: 0.0,
        damage_max: 0.0,
    })
}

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
    init_level(ctx, pet, kind, level).is_some()
}

/// Returns the create pools before the pet's stat bonuses.
fn init_level(
    ctx: &ReducerContext,
    pet: &mut WorldEntity,
    kind: PetKind,
    level: u32,
) -> Option<(u32, u32)> {
    let hunter = matches!(kind, PetKind::Hunter { .. });
    let entry = if hunter {
        HUNTER_PET_STATS_ENTRY
    } else {
        pet.entry
    };
    let (health, mana) = if let Some(stats) = level_row(ctx, entry, level, hunter) {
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
        (stats.health, stats.mana)
    } else if hunter {
        return None;
    } else {
        take_template_level(ctx, pet, level);
        (pet.max_health, pet.max_power)
    };
    if !hunter {
        pet.init_creature_power(mana);
    }
    let pools = pools(ctx, pet, health, mana, hunter);
    pet.max_health = pools.max_health;
    pet.health = pet.max_health;
    if !hunter || pet.power_type() == FOCUS {
        pet.max_power = pools.max_power;
        if !hunter && pet.power_type() == MANA {
            pet.power = pet.max_power;
        } else {
            pet.power = pet.power.min(pet.max_power);
        }
    }
    Some((health, mana))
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
        pet.agility = stats.agility;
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
    max_power: u32,
}

struct Pool {
    flat: f32,
    multiplier: f32,
}

impl Pool {
    fn new() -> Self {
        Self {
            flat: 0.0,
            multiplier: 1.0,
        }
    }

    fn maximum(&self, base: u32, stat_bonus: f32) -> u32 {
        ((base as f32 + (self.flat + stat_bonus)) * self.multiplier) as u32
    }
}

// Aura::HandleAuraModIncrease{Health,Energy} writes TOTAL_VALUE. The corresponding
// percent handlers multiply TOTAL_PCT, after the stamina or intellect adjustment.
fn pool_modifiers(
    power: u8,
    auras: impl Iterator<Item = crate::modifiers::AuraAmount>,
) -> (Pool, Pool) {
    let mut hp = Pool::new();
    let mut mp = Pool::new();
    for aura in auras.filter(|a| a.kind == lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER) {
        let amount = aura.total() as f32;
        match aura.p1 {
            34 => hp.flat += amount,
            133 => hp.multiplier *= (100.0 + amount) / 100.0,
            35 if aura.parameter == i32::from(power) => mp.flat += amount,
            132 if aura.parameter == i32::from(power) => mp.multiplier *= (100.0 + amount) / 100.0,
            _ => {}
        }
    }
    (hp, mp)
}

fn pools(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    health: u32,
    mana: u32,
    hunter: bool,
) -> PetPools {
    let power = if hunter { FOCUS } else { pet.power_type() };
    let (hp, mp) = pool_modifiers(power, crate::modifiers::aura_amounts(ctx, pet.guid));
    let stat = |stat| crate::modifiers::effective_stat(ctx, pet, stat) as f32;
    let stamina = stat(STAT_STA) - pet.stamina as f32;
    let (base, bonus) = match power {
        FOCUS => (super::pet_power::MAX_FOCUS, 0.0),
        MANA => (mana, (stat(STAT_INT) - pet.intellect as f32) * 15.0),
        _ => (crate::world::power_pool::physical_pool_max(power), 0.0),
    };
    PetPools {
        max_health: hp.maximum(health, stamina * 10.0).max(1),
        max_power: mp.maximum(base, bonus),
    }
}

/// Caps what the pet has at its refolded pools; `false` for no create stats or no change.
pub(crate) fn refold_pools(ctx: &ReducerContext, pet: &mut WorldEntity) -> bool {
    if pet.owner_guid == 0 || !super::pet::is_pet_guid(pet.guid, pet.owner_guid) {
        return false;
    }
    let live = ctx.db.game_live_pet_kind().pet_guid().find(pet.guid);
    let hunter = live.as_ref().is_some_and(|kind| kind.hunter_pet_id != 0);
    let entry = if hunter {
        HUNTER_PET_STATS_ENTRY
    } else {
        pet.entry
    };
    let Some((health, mana)) = level_row(ctx, entry, pet.level, hunter)
        .map(|row| (row.health, row.mana))
        .or_else(|| {
            live.filter(|kind| !hunter && kind.create_health != 0)
                .map(|kind| (kind.create_health, kind.create_mana))
        })
    else {
        return false;
    };
    let pools = pools(ctx, pet, health, mana, hunter);
    if (pools.max_health, pools.max_power) == (pet.max_health, pet.max_power) {
        return false;
    }
    pet.max_health = pools.max_health;
    pet.health = pet.health.min(pet.max_health);
    pet.max_power = pools.max_power;
    pet.power = pet.power.min(pools.max_power);
    true
}

/// vmangos `Pet::SynchronizeLevelWithOwner`: a summoned pet that is out takes its owner's new
/// level. A Hunter pet never passes its owner, so an owner's level-up leaves it alone.
pub(crate) fn owner_levelled(ctx: &ReducerContext, owner_guid: u64, level: u32) {
    let Some(mut pet) = super::pet_of(ctx, owner_guid).filter(|pet| !pet.dead) else {
        return;
    };
    let kind = super::live_pet_kind(ctx, pet.guid);
    if kind == PetKind::Summoned && pet.level != level {
        // A level outside the template range retains the previous create pools, without
        // double-counting any active buffs when the old maxima already include them.
        let table = ctx.db.game_live_pet_kind();
        let live = table.pet_guid().find(pet.guid);
        if let Some(base) = live.as_ref().filter(|row| row.create_health != 0) {
            pet.max_health = base.create_health;
            pet.max_power = base.create_mana;
        }
        let Some((health, mana)) = init_level(ctx, &mut pet, kind, level) else {
            return;
        };
        if let Some(mut live) = live {
            live.create_health = health;
            live.create_mana = mana;
            table.pet_guid().update(live);
        }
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
    // Pet::InitStatsForLevel evaluates the unsuffixed literals in double precision.
    let damage = |factor: f64| {
        (f64::from(level) * factor * 1.05 * f64::from(attack_time_ms) / 2_000.0) as f32
    };
    (damage(1.15), damage(1.45))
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
    // A creature-owned summon also uses its pet row. Other guardians can share
    // the owner's low GUID but have no live pet record.
    let is_pet = super::pet_power::is_character_pet(pet)
        || (pet.owner_guid != 0
            && super::pet::is_pet_guid(pet.guid, pet.owner_guid)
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
    fn only_hunter_pets_double_the_armor_from_agility() {
        use lyracore_shared::packing::{
            power_type::{ENERGY, MANA, RAGE},
            unit_bytes_0,
        };
        let mut unit = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        for (power, multiplier) in [(RAGE, 1), (ENERGY, 1), (MANA, 1), (FOCUS, 2)] {
            unit.unit_bytes_0 = unit_bytes_0(0, 1, 0, power);
            assert_eq!(agility_armor(&unit), multiplier);
        }
    }

    #[test]
    fn missing_hunter_rows_use_unscaled_warrior_stats_at_the_new_level() {
        assert!(warrior_stats(0).is_none());
        assert_eq!(warrior_stats(1).unwrap().health, 42);
        let level = warrior_stats(20).unwrap();
        assert_eq!((level.health, level.armor, level.stamina), (484, 822, 72));
        assert_eq!(warrior_stats(60).unwrap().health, 3052);
        assert!(warrior_stats(64).is_none());
    }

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
        let pool = Pool::new();
        assert_eq!(pool.maximum(457, 0.0), 457);
        assert_eq!(pool.maximum(457, 100.0), 557);
        assert_eq!(pool.maximum(643, -300.0), 343);
        assert_eq!(pool.maximum(100, -1050.0), 0);
    }

    #[test]
    fn pet_pool_percentages_scale_flat_and_stat_bonuses_only_for_the_named_power() {
        let aura = |p1, power: u8, amount, stacks| crate::modifiers::AuraAmount {
            kind: lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER,
            parameter: power.into(),
            p1,
            amount,
            stacks,
        };
        let auras = [
            aura(34, 0, 10, 2),
            aura(133, 0, 25, 1),
            aura(133, 0, -20, 1),
            aura(35, MANA, 30, 1),
            aura(132, MANA, 50, 1),
            aura(35, FOCUS, 10, 1),
        ];
        let (hp, mana) = pool_modifiers(MANA, auras.into_iter());
        assert_eq!(hp.maximum(100, -10.0), 110);
        assert_eq!(mana.maximum(100, 30.0), 240);
        let (_, focus) = pool_modifiers(FOCUS, auras.into_iter());
        assert_eq!(focus.maximum(100, 0.0), 110);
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
