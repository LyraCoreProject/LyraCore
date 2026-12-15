use crate::form::CombatProfile;
use crate::WorldEntity;

pub(crate) const MELEE_RANGE_SQ: f32 = 25.0;
pub(crate) const RANGED_RANGE_SQ: f32 = 1225.0;
pub(crate) const RANGED_INITIAL_SHOT_MS: u32 = 500;
pub(crate) const fn is_translating(movement_flags: u32) -> bool {
    movement_flags & lyracore_shared::movement_flags::MOVING != 0
}
pub(crate) const PURSUIT_WINDOW_MS: u32 = 12_000;
pub const DEFAULT_ATTACK_TIME_MS: u32 = 2000;

pub(crate) const CREATURE_MELEE_MIN: u32 = 1;
pub(crate) const CREATURE_MELEE_MAX: u32 = 3;
pub(crate) const CRIT_MULT: u32 = 2;

pub(super) const PARRY_BP: u32 = 500;
pub(super) const BLOCK_BP: u32 = 500;
const UNARMED_BASE_MIN: u32 = 1;
const UNARMED_BASE_MAX: u32 = 3;
const AP_PER_DPS: u32 = 14;

fn agility_offset_bp(class: u8) -> i32 {
    match class {
        2 => 70,
        5 => 300,
        7 => 170,
        8 => 320,
        9 => 200,
        11 => 90,
        _ => 0,
    }
}

// Player::UpdateDodgePercentage adds defense and aura modifiers before truncating to basis points.
pub(super) fn dodge_percent(
    agility: u32,
    class: u8,
    rate: Option<f32>,
    defense_delta: i64,
    bonus: i32,
) -> f32 {
    let base = match rate {
        Some(rate) => agility_offset_bp(class) as f32 / 100.0 + agility as f32 / rate,
        None => (500 + i64::from(agility) * 5).min(3000) as f32 / 100.0,
    };
    (base + defense_delta as f32 * 0.04 + bonus as f32 / 100.0).max(0.0)
}

pub(super) fn dodge_chance_bp(
    agility: u32,
    class: u8,
    rate: Option<f32>,
    defense_delta: i64,
    bonus: i32,
) -> u32 {
    let Some(rate) = rate else {
        // Preserve the old base on shards without imported globals.
        let base = (500 + i64::from(agility) * 5).min(3000);
        return (base + defense_delta * 4 + i64::from(bonus)).clamp(0, 10_000) as u32;
    };
    let percent = dodge_percent(agility, class, Some(rate), defense_delta, bonus);
    (percent * 100.0).clamp(0.0, 10_000.0) as u32
}

pub(super) fn crushing_chance_bp(maximum: i32, defense: i32, defense_maximum: i32) -> u32 {
    let difference = maximum - defense.min(defense_maximum);
    if difference < 15 {
        return 0;
    }
    (difference * 200 - 1500) as u32
}

/// Unit::GetGlancingBlowDamageMultiplier uses uncapped weapon skill for damage.
pub(super) fn glancing_multiplier(difference: i32, wand_user: bool, draw: u32) -> f32 {
    let mut low = 1.3 - 0.05 * difference as f32;
    let mut high = 1.2 - 0.03 * difference as f32;
    if wand_user {
        low -= 0.7;
        high -= 0.3;
    }
    let low = low.clamp(0.01, if wand_user { 0.6 } else { 0.91 });
    let high = high.clamp(0.2, 0.99);
    low + (high - low) * (draw as f32 / u32::MAX as f32)
}

pub(super) fn sheet_crit_percent(
    agility: u32,
    class: u8,
    level: u32,
    rate: Option<f32>,
    weapon: i32,
    maximum: i32,
    bonus: i32,
) -> f32 {
    let Some(rate) = rate.filter(|rate| rate.is_finite() && *rate > 0.0) else {
        let agility_bp = i64::from(agility) * 100 / (i64::from(level) + 4);
        return (1000 + agility_bp + i64::from(bonus)).clamp(0, 10_000) as f32 / 100.0;
    };
    let base = agility as f32 / rate + bonus as f32 / 100.0;
    let offset = agility_offset_bp(class) as f32 / 100.0;
    // Player::UpdateCritPercentage only floors the displayed chance. A guaranteed
    // crit aura still exposes the character's skill and agility contribution.
    (base + offset + (weapon - maximum) as f32 * 0.04).max(0.0)
}

fn warrior_attack_power(strength: u32, level: u32) -> i32 {
    (level * 3 + strength * 2) as i32 - 20
}

const CLASS_WARRIOR: u8 = 1;
const CLASS_PALADIN: u8 = 2;
const CLASS_HUNTER: u8 = 3;
const CLASS_ROGUE: u8 = 4;
pub(crate) const CLASS_PRIEST: u8 = 5;
const CLASS_SHAMAN: u8 = 7;
pub(crate) const CLASS_MAGE: u8 = 8;
pub(crate) const CLASS_WARLOCK: u8 = 9;

pub(crate) const CLASS_DRUID: u8 = 11;

/// vmangos `CLASSMASK_WAND_USERS`: their Auras leave ranged attack power alone.
pub(crate) const fn is_wand_user(class: u8) -> bool {
    matches!(class, CLASS_PRIEST | CLASS_MAGE | CLASS_WARLOCK)
}

/// vmangos base melee AP before modifiers, which can be negative; `profile` is the unit's Form's.
pub(crate) fn base_melee_attack_power_for(
    class: u8,
    profile: CombatProfile,
    strength: u32,
    agility: u32,
    level: u32,
    predatory_strikes_pct: u32,
) -> i32 {
    let predatory_strikes = (level * predatory_strikes_pct / 100) as i32;
    match class {
        CLASS_WARRIOR | CLASS_PALADIN => warrior_attack_power(strength, level),
        CLASS_ROGUE | CLASS_HUNTER => (level * 2 + strength + agility) as i32 - 20,
        CLASS_SHAMAN => (level * 2 + strength * 2) as i32 - 20,
        CLASS_MAGE | CLASS_PRIEST | CLASS_WARLOCK => strength as i32 - 10,
        CLASS_DRUID => match profile {
            CombatProfile::Natural {
                attack_power_from_agility: true,
                ..
            } => predatory_strikes + (strength * 2 + agility) as i32 - 20,
            CombatProfile::Natural { .. } => predatory_strikes + (strength * 2) as i32 - 20,
            CombatProfile::Weapon => (strength * 2) as i32 - 20,
        },
        _ => 0,
    }
}

/// vmangos `GetTotalAttackPowerValue`: `base + bonus` clamped at 0, times `1 + multiplier`.
pub(crate) fn total_attack_power(base: i32, bonus: i32, multiplier: f32) -> f32 {
    base.saturating_add(bonus).max(0) as f32 * (1.0 + multiplier)
}

fn attack_power_damage(ap: f32, delay_ms: u32) -> u32 {
    (f64::from(ap) * f64::from(delay_ms) / f64::from(AP_PER_DPS * 1000)) as u32
}

/// vmangos Player::CalculateMinMaxDamage: natural attacks deal level-based damage at their own speed.
pub(crate) fn natural_swing_range_ap(ap: f32, level: u32, attack_time_ms: u32) -> (u32, u32) {
    let [min, max] = natural_sheet_range(ap, level, attack_time_ms);
    (min as u32, max as u32)
}

pub(super) fn natural_sheet_range(ap: f32, level: u32, attack_time_ms: u32) -> [f32; 2] {
    let speed = attack_time_ms as f32 / 1000.0;
    let level = level.min(60) as f32;
    let bonus = ap / AP_PER_DPS as f32 * speed;
    [level * 0.85 * speed + bonus, level * 1.25 * speed + bonus]
}

/// Player::CalculateMinMaxDamage keeps the fractional AP contribution on the character sheet.
pub(super) fn weapon_sheet_range(
    ap: f32,
    weapon: Option<(u32, u32, u32)>,
    unarmed_ms: u32,
) -> [f32; 2] {
    let (min, max, delay) = weapon.unwrap_or((1, 2, unarmed_ms));
    let bonus = ap / AP_PER_DPS as f32 * (delay as f32 / 1000.0);
    [min as f32 + bonus, max as f32 + bonus]
}

#[test]
fn strength_elixir_keeps_the_fractional_main_hand_damage() {
    let range = weapon_sheet_range(37.0, Some((1, 3, 1900)), 2000);
    assert_eq!(range.map(f32::to_bits), [1086369675, 1090541510]);
}

fn ranged_attack_power_for(class: u8, profile: CombatProfile, agility: u32, level: u32) -> i32 {
    if class == CLASS_DRUID && profile.is_natural() {
        return 0;
    }
    let raw = match class {
        CLASS_WARRIOR | CLASS_ROGUE => level + agility,
        CLASS_HUNTER => level * 2 + agility * 2,
        _ => agility,
    };
    raw as i32 - 10
}

/// The signed ranged attack power base of any Character, and the ranged weapon's damage with the
/// attack power and `ammunition` damage over its delay.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ranged_sheet_values(
    class: u8,
    profile: CombatProfile,
    agility: u32,
    level: u32,
    weapon: Option<(u32, u32, u32, u8)>,
    bonus: i32,
    multiplier: f32,
    ammunition: f32,
) -> (i32, f32, f32) {
    use crate::items::weapon_subclass as ws;

    let base = ranged_attack_power_for(class, profile, agility, level);
    let Some((dmg_min, dmg_max, delay_ms, subclass)) = weapon else {
        // Unit initializes every attack to 1..2 over two seconds, including ranged.
        let [min, max] =
            weapon_sheet_range(total_attack_power(base, bonus, multiplier), None, 2000);
        return (base, min, max);
    };
    if matches!(subclass, ws::BOW | ws::GUN | ws::CROSSBOW | ws::THROWN) {
        let attack_power = total_attack_power(base, bonus, multiplier);
        let bonus = attack_power / AP_PER_DPS as f32 * (delay_ms as f32 / 1000.0);
        // vmangos adds the ammunition to the weapon's damage first; in f32 the order is visible.
        (
            base,
            dmg_min as f32 + ammunition + bonus,
            dmg_max as f32 + ammunition + bonus,
        )
    } else {
        (base, dmg_min as f32, dmg_max as f32)
    }
}

/// vmangos CalculateMinMaxDamage: average projectile damage for each second of weapon delay.
pub(super) fn ammunition_damage(damage_min: f32, damage_max: f32, delay_ms: u32) -> f32 {
    (damage_min + damage_max) / 2.0 * (delay_ms as f32 / 1000.0)
}

pub(crate) fn player_swing_range_ap(ap: f32, attack_time_ms: u32) -> (u32, u32) {
    let bonus = attack_power_damage(ap, attack_time_ms);
    (UNARMED_BASE_MIN + bonus, UNARMED_BASE_MAX + bonus)
}

pub(crate) fn weapon_swing_range_ap(
    ap: f32,
    dmg_min: u32,
    dmg_max: u32,
    delay_ms: u32,
) -> (u32, u32) {
    let bonus = attack_power_damage(ap, delay_ms);
    (dmg_min + bonus, dmg_max + bonus)
}

// vmangos d9173eca Unit.cpp:127 and StatSystem.cpp:372-454. TOTAL_PCT
// halves the result after the weapon, AP contribution and damage modifiers.
pub(super) fn offhand_range(
    weapon: (u32, u32, u32),
    power: f32,
    apply: impl Fn(f32) -> f32,
) -> [f32; 2] {
    weapon_sheet_range(power, Some(weapon), 0).map(|base| apply(base) * 0.5)
}

#[test]
fn offhand_sheet_retains_fractional_attack_power_before_halving() {
    assert_eq!(
        offhand_range((3, 6, 1900), 29.0, |base| base).map(f32::to_bits),
        [1079898463, 1084160176]
    );
}

/// vmangos Unit::ApplyAttackTimePercentMod folds each Aura's percent into the f32 attack time in
/// turn: haste divides by 1 + percent, a slow multiplies by 1 + its size.
pub(crate) fn swing_time_with_auras(base_ms: u32, percents: &[i32]) -> u32 {
    percents.iter().fold(base_ms as f32, |time, &percent| {
        if percent > 0 {
            time * (100.0 / (100.0 + percent as f32))
        } else {
            time * ((100.0 - percent as f32) / 100.0)
        }
    }) as u32
}

pub(crate) fn rank_damage_multiplier_permille(rank: u8) -> u32 {
    match rank {
        0 => 1000,
        1 => 1400,
        2 => 1800,
        3 => 2500,
        4 => 1500,
        _ => 1000,
    }
}

pub(crate) fn scale_swing_for_rank(min: u32, max: u32, rank: u8) -> (u32, u32) {
    let permille = rank_damage_multiplier_permille(rank);
    let scale = |d: u32| ((d as u64 * permille as u64) / 1000) as u32;
    (scale(min), scale(max))
}

/// vmangos `Creature::UpdateAttackPowerAndDamage` counts only stat changes above or below
/// the class-level values already represented in database attack power.
pub(super) fn creature_stat_attack_power(
    class: u8,
    ranged: bool,
    strength: u32,
    agility: u32,
) -> i32 {
    if ranged {
        ranged_attack_power_for(class, CombatProfile::Weapon, agility, 0)
    } else {
        base_melee_attack_power_for(class, CombatProfile::Weapon, strength, agility, 0, 0)
    }
}

pub(super) fn creature_attack_power_range(
    (min, max): (u32, u32),
    database: u32,
    bonus: i32,
    multiplier: f32,
) -> (u32, u32) {
    if database == 0 {
        return scale_swing_for_attack_power_multiplier((min, max), multiplier);
    }
    let now = total_attack_power(database as i32, bonus, multiplier);
    let scale = 0.7 + 0.3 * now / database as f32;
    ((min as f32 * scale) as u32, (max as f32 * scale) as u32)
}

/// Authored templates and old imports without class-level AP can only apply percent Auras.
pub(crate) fn scale_swing_for_attack_power_multiplier(
    (min, max): (u32, u32),
    multiplier: f32,
) -> (u32, u32) {
    let scale = 1.0 + 0.3 * f64::from(multiplier);
    let apply = |damage: u32| (f64::from(damage) * scale) as u32;
    (apply(min), apply(max))
}

/// SpellCaster::CalcArmorReducedDamage keeps the fractional rate through subtraction.
pub(super) fn armor_reduction(armor: u32, attacker_level: u32) -> f32 {
    let ratio = 0.1 * armor as f32 / (8.5 * attacker_level as f32 + 40.0);
    (ratio / (1.0 + ratio)).min(0.75)
}

pub(super) fn after_armor(damage: u32, reduction: f32) -> u32 {
    if damage == 0 || reduction == 0.0 {
        return damage;
    }
    let damage = damage as f32;
    ((damage - damage * reduction) as u32).max(1)
}

pub(crate) fn armor_mitigated(damage: u32, armor: u32, attacker_level: u32) -> u32 {
    after_armor(damage, armor_reduction(armor, attacker_level))
}

#[cfg(feature = "debug_reducers")]
pub struct SwingProfile {
    pub base_min: u32,
    pub base_max: u32,
    pub mitigation_pct: u32,
    pub final_min: u32,
    pub final_max: u32,
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn swing_profile(
    base_min: u32,
    base_max: u32,
    target_armor: u32,
    attacker_level: u32,
) -> SwingProfile {
    let reduction = armor_reduction(target_armor, attacker_level);
    SwingProfile {
        base_min,
        base_max,
        mitigation_pct: (reduction * 100.0) as u32,
        final_min: after_armor(base_min, reduction),
        final_max: after_armor(base_max, reduction),
    }
}

pub(crate) fn is_rage_user(e: &WorldEntity) -> bool {
    ((e.unit_bytes_0 >> 24) & 0xFF) as u8 == lyracore_shared::packing::power_type::RAGE
}

// Player::RewardRage converts damage to tenths, truncating only after the bonus.
pub(crate) fn rage_from_damage(level: u32, damage: u32, dealt: bool, berserker: bool) -> u32 {
    let level = f64::from(level);
    let conversion = (0.0091107836 * level * level + 3.225598133 * level) as f32 + 4.265291_f32;
    let mut rage = damage as f32 / conversion * if dealt { 7.5 } else { 2.5 };
    if !dealt && berserker {
        rage *= 1.3;
    }
    (rage * 10.0) as u32
}

// Vanilla credits 20 energy every 2 s, in and out of combat (cmangos `Player::Regenerate`).
const ENERGY_TICK_MS: u64 = 2_000;
const ENERGY_PER_TICK: u32 = 20;

const CREATURE_RAGE_DECAY_PER_TICK: u32 = 50;

// vmangos REGEN_TIME_CREATURE_FULL.
const CREATURE_REGEN_MS: u64 = 5_000;

fn health_regen_per_tick(spirit: u32, level: u32) -> u32 {
    spirit + level + 1
}

fn scale_regen(base: u32, regen_rate: f64) -> u32 {
    (f64::from(base) * regen_rate) as u32
}

/// A creature's shown rage after one regeneration: it decays out of combat. Every other pool holds;
/// creature mana regenerates through `regen_creature_mana`.
pub(crate) fn regen_entity_power(e: &WorldEntity, in_combat: bool, regen_rate: f64) -> u32 {
    if e.max_power == 0 || in_combat || e.power_type() != lyracore_shared::packing::power_type::RAGE
    {
        return e.power;
    }
    e.power
        .saturating_sub(scale_regen(CREATURE_RAGE_DECAY_PER_TICK, regen_rate))
}

/// How a creature's mana comes back, as vmangos `Creature::RegenerateMana` chooses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CreatureManaRegen {
    /// Out of combat and owned by no Character: a third of its max mana each regeneration.
    Resting,
    /// In combat or owned by a Character: `per_regeneration` each regeneration, and none within
    /// five seconds of paying mana. `roll`, in [0, 1), rounds the fraction up by chance.
    Fighting { per_regeneration: f32, roll: f32 },
}

/// The creature's mana after the regenerations that fall in `window`.
pub(crate) fn regen_creature_mana(
    e: &WorldEntity,
    regen: CreatureManaRegen,
    window: RegenWindow,
) -> u32 {
    let regenerations = window.creature_regenerations();
    let gain = match regen {
        _ if regenerations == 0 => 0,
        CreatureManaRegen::Resting => (e.max_power / 3).saturating_mul(regenerations),
        CreatureManaRegen::Fighting { .. } if window.now_ms < e.mana_regen_paused_until_ms => 0,
        CreatureManaRegen::Fighting {
            per_regeneration,
            roll,
        } => {
            let total = (per_regeneration * regenerations as f32).max(0.0);
            total.floor() as u32 + u32::from(roll < total - total.floor())
        }
    };
    e.power.saturating_add(gain).min(e.max_power)
}

fn regen_health_with_flat(
    current: u32,
    max: u32,
    spirit: u32,
    level: u32,
    health_flat_tick: i32,
) -> u32 {
    if max == 0 {
        return current;
    }
    apply_regen(
        current,
        max,
        health_regen_per_tick(spirit, level),
        health_flat_tick,
    )
}

#[derive(Clone, Copy)]
pub(crate) struct RegenWindow {
    now_ms: u64,
    elapsed_ms: u64,
}

impl RegenWindow {
    pub(crate) fn new(now_ms: u64, elapsed_ms: u64) -> Self {
        Self { now_ms, elapsed_ms }
    }

    /// The creature regenerations in the window, one on each 5 s step of the world clock.
    pub(crate) fn creature_regenerations(self) -> u32 {
        self.steps_of(CREATURE_REGEN_MS)
    }

    /// The steps of `period_ms` on the world clock that fall in the window.
    pub(crate) fn steps_of(self, period_ms: u64) -> u32 {
        let previous_ms = self.now_ms.saturating_sub(self.elapsed_ms);
        (self.now_ms / period_ms).saturating_sub(previous_ms / period_ms) as u32
    }
}

fn per_five_in_window(per_five: i32, window: RegenWindow) -> i32 {
    let previous_ms = window.now_ms.saturating_sub(window.elapsed_ms);
    let accrued = |at_ms: u64| (i128::from(per_five) * i128::from(at_ms)).div_euclid(5_000);
    let points = accrued(window.now_ms) - accrued(previous_ms);
    points.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

fn apply_regen(current: u32, max: u32, base_tick: u32, flat_tick: i32) -> u32 {
    let tick =
        (i128::from(base_tick) + i128::from(flat_tick)).clamp(0, i128::from(u32::MAX)) as u32;
    current.saturating_add(tick).min(max)
}

pub(crate) fn regen_entity_health(
    e: &WorldEntity,
    health_per_five: i32,
    window: RegenWindow,
) -> u32 {
    regen_health_with_flat(
        e.health,
        e.max_health,
        e.spirit,
        e.level,
        per_five_in_window(health_per_five, window),
    )
}

// Energy ticks fall on a fixed 2 s grid, so a late or early firing neither drops nor repeats one.
pub(crate) fn energy_ticks_between(credited_through_ms: u64, now_ms: u64) -> u64 {
    (now_ms / ENERGY_TICK_MS).saturating_sub(credited_through_ms / ENERGY_TICK_MS)
}

pub(crate) fn regen_energy(current: u32, max: u32, ticks: u64, regen_rate: f64) -> u32 {
    let gained = ticks.saturating_mul(u64::from(scale_regen(ENERGY_PER_TICK, regen_rate)));
    u64::from(current)
        .saturating_add(gained)
        .min(u64::from(max)) as u32
}

fn regen_health_in_combat_with_flat(
    current: u32,
    max: u32,
    spirit: u32,
    level: u32,
    combat_regen_pct: u32,
    health_flat_tick: i32,
) -> u32 {
    let partial = (i128::from(health_regen_per_tick(spirit, level)) * i128::from(combat_regen_pct)
        / 100)
        .clamp(0, i128::from(u32::MAX)) as u32;
    apply_regen(current, max, partial, health_flat_tick)
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn regen_health_in_combat(
    current: u32,
    max: u32,
    spirit: u32,
    level: u32,
    combat_regen_pct: u32,
) -> u32 {
    regen_health_in_combat_with_flat(current, max, spirit, level, combat_regen_pct, 0)
}

pub(crate) fn regen_entity_health_in_combat(
    e: &WorldEntity,
    combat_regen_pct: u32,
    health_per_five: i32,
    window: RegenWindow,
) -> u32 {
    regen_health_in_combat_with_flat(
        e.health,
        e.max_health,
        e.spirit,
        e.level,
        combat_regen_pct,
        per_five_in_window(health_per_five, window),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warrior_ap(strength: u32, level: u32) -> f32 {
        total_attack_power(
            base_melee_attack_power_for(CLASS_WARRIOR, WEAPON, strength, 0, level, 0),
            0,
            0.0,
        )
    }

    #[test]
    fn a_warriors_attack_power_follows_strength_and_level() {
        assert_eq!(warrior_ap(23, 1), 29.0);
        assert_eq!(warrior_ap(40, 10), 90.0);
        assert!(warrior_ap(40, 10) > warrior_ap(23, 1));
        assert_eq!(warrior_ap(0, 1), 0.0);
    }

    #[test]
    fn modifiers_apply_before_the_total_clamps_at_zero() {
        // vmangos: a Mage with Strength 5 has base -5; +232 flat AP totals 227, not 232.
        let mage = base_melee_attack_power_for(CLASS_MAGE, WEAPON, 5, 0, 1, 0);
        assert_eq!(mage, -5);
        assert_eq!(total_attack_power(mage, 232, 0.0), 227.0);
        assert_eq!(total_attack_power(mage, 0, 0.0), 0.0);
        assert_eq!(total_attack_power(mage, -30, 0.0), 0.0);
    }

    #[test]
    fn attack_power_damage_does_not_lose_a_point_to_rounding() {
        // Each case is a whole number of damage that f32 division can undershoot.
        for (ap, delay_ms, expected) in [
            (120.0, 2800, 24),
            (15.0, 2800, 3),
            (60.0, 2100, 9),
            (35.0, 2800, 7),
            (70.0, 1400, 7),
            (100.0, 3500, 25),
            (21.0, 2000, 3),
        ] {
            assert_eq!(
                weapon_swing_range_ap(ap, 0, 0, delay_ms),
                (expected, expected),
                "{ap} AP over {delay_ms} ms"
            );
            assert_eq!(
                player_swing_range_ap(ap, delay_ms),
                (UNARMED_BASE_MIN + expected, UNARMED_BASE_MAX + expected),
                "{ap} AP over {delay_ms} ms unarmed"
            );
        }
        assert_eq!(weapon_swing_range_ap(408.6, 0, 0, 2000), (58, 58));
    }

    #[test]
    fn the_percent_multiplier_scales_the_clamped_total() {
        // vmangos GetTotalAttackPowerValue: (base + flat) * (1 + multiplier), 0 below zero.
        assert_eq!(total_attack_power(100, 20, 0.5), 180.0);
        assert_eq!(total_attack_power(-5, 0, 0.5), 0.0);
        assert_eq!(total_attack_power(-5, 105, 1.0), 200.0);
    }

    #[test]
    fn feral_forms_swing_level_damage_at_their_own_speed() {
        // Level 60: Cat 51-75 per 1.0 s and Bear 127.5-187.5 per 2.5 s, plus AP / 14 per second.
        assert_eq!(natural_swing_range_ap(0.0, 60, 1000), (51, 75));
        assert_eq!(natural_swing_range_ap(280.0, 60, 1000), (71, 95));
        assert_eq!(natural_swing_range_ap(140.0, 60, 2500), (152, 212));
        assert_eq!(
            natural_swing_range_ap(0.0, 63, 1000),
            (51, 75),
            "the level caps at 60"
        );
    }

    const CAT: CombatProfile = CombatProfile::Natural {
        attack_ms: 1000,
        attack_power_from_agility: true,
    };
    const BEAR: CombatProfile = CombatProfile::Natural {
        attack_ms: 2500,
        attack_power_from_agility: false,
    };
    const WEAPON: CombatProfile = CombatProfile::Weapon;

    #[test]
    fn druid_attack_power_adds_agility_only_in_cat_form() {
        // vmangos: Cat Form 2 * strength + agility - 20; other forms 2 * strength - 20.
        assert_eq!(base_melee_attack_power_for(11, CAT, 50, 40, 60, 0), 120);
        assert_eq!(base_melee_attack_power_for(11, BEAR, 50, 40, 60, 0), 80);
        assert_eq!(base_melee_attack_power_for(11, WEAPON, 50, 40, 60, 0), 80);
    }

    #[test]
    fn predatory_strikes_adds_a_share_of_level_only_in_feral_forms() {
        for (profile, expected) in [(CAT, 120 + 90), (BEAR, 80 + 90), (WEAPON, 80)] {
            assert_eq!(
                base_melee_attack_power_for(CLASS_DRUID, profile, 50, 40, 60, 150),
                expected
            );
        }
        assert_eq!(
            base_melee_attack_power_for(CLASS_DRUID, CAT, 50, 40, 61, 50),
            120 + 30,
            "the share rounds down"
        );
    }

    #[test]
    fn melee_attack_power_uses_each_class_formula() {
        // Level 60, strength 100, agility 80.
        for (class, expected) in [
            (CLASS_WARRIOR, 360),
            (CLASS_PALADIN, 360),
            (CLASS_HUNTER, 280),
            (CLASS_ROGUE, 280),
            (CLASS_PRIEST, 90),
            (CLASS_SHAMAN, 300),
            (CLASS_MAGE, 90),
            (CLASS_WARLOCK, 90),
            (CLASS_DRUID, 180),
        ] {
            assert_eq!(
                base_melee_attack_power_for(class, WEAPON, 100, 80, 60, 0),
                expected,
                "class {class}"
            );
        }
    }

    #[test]
    fn rogue_melee_ap_folds_in_agility() {
        let lo_agi = base_melee_attack_power_for(CLASS_ROGUE, WEAPON, 20, 20, 5, 0);
        let hi_agi = base_melee_attack_power_for(CLASS_ROGUE, WEAPON, 20, 40, 5, 0);
        assert_eq!(lo_agi, 30);
        assert!(
            hi_agi > lo_agi,
            "more Agility → strictly higher Rogue AP (Str/level held constant)"
        );
        assert_eq!(
            base_melee_attack_power_for(CLASS_HUNTER, WEAPON, 20, 40, 5, 0),
            50
        );
    }

    #[test]
    fn ranged_attack_power_uses_each_class_formula() {
        for (class, expected) in [
            (CLASS_WARRIOR, 180),
            (CLASS_ROGUE, 180),
            (CLASS_HUNTER, 370),
            (CLASS_PALADIN, 120),
            (CLASS_SHAMAN, 120),
            (CLASS_DRUID, 120),
        ] {
            assert_eq!(ranged_attack_power_for(class, WEAPON, 130, 60), expected);
        }
        assert_eq!(ranged_attack_power_for(CLASS_WARRIOR, WEAPON, 0, 1), -9);
    }

    #[test]
    fn a_druid_in_a_feral_form_has_no_ranged_attack_power() {
        for profile in [CAT, BEAR] {
            assert_eq!(ranged_attack_power_for(CLASS_DRUID, profile, 130, 60), 0);
        }
        assert_eq!(ranged_attack_power_for(CLASS_DRUID, WEAPON, 130, 60), 120);
        assert_eq!(ranged_attack_power_for(CLASS_WARRIOR, WEAPON, 130, 60), 180);
    }

    #[test]
    fn ranged_sheet_launcher_uses_attack_power_and_weapon_speed() {
        assert_eq!(
            ranged_sheet_values(
                3,
                WEAPON,
                20,
                10,
                Some((8, 12, 2800, crate::items::weapon_subclass::BOW)),
                0,
                0.0,
                0.0
            ),
            (50, 18.0, 22.0)
        );
    }

    #[test]
    fn ammunition_adds_its_average_damage_for_each_second_of_the_weapon_delay() {
        // Rough Arrow (1 to 2) and Thorium Headed Arrow (17 to 18) on a 2.8 s bow.
        assert!((ammunition_damage(1.0, 2.0, 2800) - 4.2).abs() < 0.0001);
        assert!((ammunition_damage(17.0, 18.0, 2800) - 49.0).abs() < 0.0001);
        assert!((ammunition_damage(17.0, 18.0, 2000) - 35.0).abs() < 0.0001);
    }

    #[test]
    fn a_character_without_a_launcher_still_has_a_ranged_attack_power_base() {
        // vmangos UpdateAttackPowerAndDamage(true) checks no weapon: a Mage's base is Agility - 10.
        let none =
            |agility| ranged_sheet_values(CLASS_MAGE, WEAPON, agility, 10, None, 0, 0.0, 0.0);
        assert_eq!(none(25), (15, 1.0 + 15.0 / 7.0, 2.0 + 15.0 / 7.0));
        assert_eq!(none(5), (-5, 1.0, 2.0));
    }

    #[test]
    fn the_ranged_multiplier_scales_launcher_damage() {
        // Hunter base 50 * 1.5 = 75 AP over the 2.8 s bow adds 15.
        let bow = Some((8, 12, 2800, crate::items::weapon_subclass::BOW));
        let (ap, min, max) = ranged_sheet_values(3, WEAPON, 20, 10, bow, 0, 0.5, 0.0);
        assert_eq!(ap, 50);
        assert!((min - 23.0).abs() < 0.0001 && (max - 27.0).abs() < 0.0001);
    }

    #[test]
    fn spell_9329_adds_ranged_attack_power_to_thrown_damage_without_changing_its_base() {
        assert_eq!(
            ranged_sheet_values(
                4,
                WEAPON,
                0,
                1,
                Some((10, 10, 14000, crate::items::weapon_subclass::THROWN)),
                16,
                0.0,
                0.0
            ),
            (-9, 17.0, 17.0),
            "base -9 plus 16 AP is 7 AP over the 14 s throw"
        );
    }

    #[test]
    fn spell_9329_with_wicked_throwing_dagger_uses_rogue_agility() {
        for class in [1, 4, 3] {
            let (ap, min, max) = ranged_sheet_values(
                class,
                WEAPON,
                130,
                60,
                Some((23, 43, 1800, crate::items::weapon_subclass::THROWN)),
                16,
                0.0,
                0.0,
            );
            let (expected_ap, expected_min, expected_max) = if class == 3 {
                (370, 72.62857, 92.62857)
            } else {
                (180, 48.2, 68.2)
            };
            assert_eq!(ap, expected_ap);
            assert!((min - expected_min).abs() < 0.0001);
            assert!((max - expected_max).abs() < 0.0001);
        }
    }

    #[test]
    fn ranged_sheet_wand_keeps_flat_weapon_damage() {
        assert_eq!(
            ranged_sheet_values(
                5,
                WEAPON,
                130,
                60,
                Some((8, 12, 2800, crate::items::weapon_subclass::WAND)),
                16,
                0.0,
                0.0
            ),
            (120, 8.0, 12.0)
        );
    }

    #[test]
    fn player_swing_range_scales_with_stats_and_stays_sane() {
        let unarmed =
            |str: u32, level: u32, t: u32| player_swing_range_ap(warrior_ap(str, level), t);
        assert_eq!(unarmed(23, 1, 2000), (5, 7));
        let (lo, hi) = unarmed(23, 1, 2000);
        assert_eq!(hi - lo, UNARMED_BASE_MAX - UNARMED_BASE_MIN);
        let (slo, shi) = unarmed(60, 20, 2000);
        assert!(slo > lo && shi > hi);
        let (flo, _) = unarmed(23, 1, 1000);
        assert!(flo <= lo);
        assert!(unarmed(0, 1, 2000).0 >= UNARMED_BASE_MIN);
    }

    #[test]
    fn ap_explicit_cores_take_stat_derived_ap_and_scale_with_ap() {
        assert_eq!(player_swing_range_ap(warrior_ap(23, 1), 2000), (5, 7));
        assert_eq!(weapon_swing_range_ap(warrior_ap(23, 1), 1, 3, 1900), (4, 6));
        let base_ap = warrior_ap(23, 1);
        let (lo, hi) = player_swing_range_ap(base_ap, 2000);
        let (blo, bhi) = player_swing_range_ap(base_ap + 30.0, 2000);
        assert!(blo > lo && bhi > hi);
        let (wlo, _) = weapon_swing_range_ap(base_ap, 8, 12, 1900);
        let (wblo, _) = weapon_swing_range_ap(base_ap + 30.0, 8, 12, 1900);
        assert!(wblo > wlo);
    }

    #[test]
    fn weapon_swing_range_uses_weapon_base_plus_ap_bonus() {
        let weapon = |str: u32, level: u32, dmin: u32, dmax: u32, delay: u32| {
            weapon_swing_range_ap(warrior_ap(str, level), dmin, dmax, delay)
        };
        assert_eq!(weapon(23, 1, 1, 3, 1900), (4, 6));
        let (wlo, whi) = weapon(23, 1, 8, 12, 1900);
        assert!(wlo > 4 && whi > 6);
        assert_eq!(whi - wlo, 12 - 8);
        let (slow_lo, _) = weapon(23, 1, 8, 12, 2600);
        let (fast_lo, _) = weapon(23, 1, 8, 12, 1300);
        assert!(slow_lo > fast_lo);
    }

    #[test]
    fn felstriker_preserves_weapon_skill_on_the_sheet_above_one_hundred_percent() {
        assert_eq!(
            (sheet_crit_percent(20, 1, 1, Some(4.0), 6, 5, 10_000) * 100.0) as u32,
            10504
        );
        assert_eq!(
            (sheet_crit_percent(20, 1, 1, Some(4.0), 0, 5, 10_000) * 100.0) as u32,
            10480
        );
    }

    #[test]
    fn crit_uses_class_rates_offsets_and_actual_weapon_skill() {
        assert_eq!(
            (sheet_crit_percent(100, 1, 60, Some(20.0), 300, 300, 0) * 100.0) as u32,
            500
        );
        assert_eq!(
            (sheet_crit_percent(20, 1, 1, Some(4.0), 5, 5, 0) * 100.0) as u32,
            500
        );
        assert_eq!(
            (sheet_crit_percent(100, 4, 60, Some(28.9855), 300, 300, 0) * 100.0) as u32,
            345
        );
        assert_eq!(
            (sheet_crit_percent(100, 8, 60, Some(19.4553), 300, 300, 0) * 100.0) as u32,
            833
        );
        assert_eq!(
            (sheet_crit_percent(100, 1, 60, Some(20.0), 295, 300, 0) * 100.0) as u32,
            480
        );
        assert_eq!(
            (sheet_crit_percent(100, 1, 60, Some(20.0), 305, 300, 0) * 100.0) as u32,
            520
        );
    }

    #[test]
    fn missing_crit_rate_preserves_the_previous_formula() {
        assert_eq!(
            (sheet_crit_percent(100, 8, 60, None, 300, 300, 0) * 100.0) as u32,
            1156
        );
        assert_eq!(
            (sheet_crit_percent(100, 8, 60, None, 295, 300, 200) * 100.0) as u32,
            1356
        );
        assert_eq!(
            (sheet_crit_percent(20, 4, 1, None, 5, 5, 0) * 100.0) as u32,
            1400
        );
        assert_eq!(
            (sheet_crit_percent(100, 8, 60, None, 300, 300, -1500) * 100.0) as u32,
            0
        );
        assert_eq!(
            (sheet_crit_percent(100, 8, 60, None, 300, 300, 10_000) * 100.0) as u32,
            10_000
        );
    }

    #[test]
    fn sheet_dodge_preserves_the_fraction_lost_by_attack_rolls() {
        let pct = dodge_percent(1, 1, Some(3.0), -2, 100);
        assert!((pct - 1.2533333).abs() < 0.00001);
        assert_eq!(dodge_chance_bp(1, 1, Some(3.0), -2, 100), 125);
    }

    #[test]
    fn dodge_uses_class_rate_and_defense_before_truncation() {
        assert_eq!(dodge_chance_bp(100, 1, Some(20.0), 0, 0), 500);
        assert_eq!(dodge_chance_bp(100, 8, Some(10.0), -5, 100), 1400);
        assert_eq!(dodge_chance_bp(160, 1, Some(4.0), 0, 0), 4000);
        assert_eq!(dodge_chance_bp(1, 1, Some(3.0), -10, 0), 0);
        assert_eq!(dodge_chance_bp(20, 1, None, 0, 0), 600);
    }

    #[test]
    fn swing_time_haste_shortens_interval_and_is_baseline_safe_at_zero() {
        assert_eq!(swing_time_with_auras(2000, &[]), 2000);
        assert_eq!(swing_time_with_auras(2000, &[0]), 2000);
        assert_eq!(swing_time_with_auras(2000, &[50]), 1333);
        assert_eq!(swing_time_with_auras(2000, &[100]), 1000);
        assert_eq!(swing_time_with_auras(3700, &[30]), 2846);
        assert_eq!(swing_time_with_auras(2000, &[30]), 1538);
    }

    // vmangos Unit::ApplyAttackTimePercentMod: a slow of N percent multiplies by 1 + N / 100.
    #[test]
    fn swing_time_slow_stretches_interval_by_its_size() {
        assert_eq!(swing_time_with_auras(2000, &[-10]), 2200);
        assert_eq!(swing_time_with_auras(2000, &[-50]), 3000);
        assert_eq!(swing_time_with_auras(2000, &[-100]), 4000);
    }

    #[test]
    fn stacked_swing_speed_auras_fold_one_after_another() {
        assert_eq!(swing_time_with_auras(2600, &[20, 30]), 1666);
        assert_eq!(swing_time_with_auras(2600, &[30, 20]), 1666);
        assert_eq!(swing_time_with_auras(2000, &[30, -10]), 1692);
    }

    #[test]
    fn rank_damage_multiplier_scales_swing_range_and_rank0_is_identity() {
        assert_eq!(rank_damage_multiplier_permille(0), 1000);
        assert_eq!(rank_damage_multiplier_permille(1), 1400);
        assert_eq!(rank_damage_multiplier_permille(2), 1800);
        assert_eq!(rank_damage_multiplier_permille(3), 2500);
        assert_eq!(rank_damage_multiplier_permille(4), 1500);
        assert_eq!(rank_damage_multiplier_permille(7), 1000);

        assert_eq!(
            scale_swing_for_rank(CREATURE_MELEE_MIN, CREATURE_MELEE_MAX, 0),
            (CREATURE_MELEE_MIN, CREATURE_MELEE_MAX)
        );
        assert_eq!(scale_swing_for_rank(1, 3, 1), (1, 4));
        assert_eq!(scale_swing_for_rank(10, 20, 3), (25, 50));
    }

    #[test]
    fn creature_damage_counts_flat_attack_power_and_only_the_change_from_create_stats() {
        let delta = |class, ranged| {
            creature_stat_attack_power(class, ranged, 40, 30)
                - creature_stat_attack_power(class, ranged, 30, 15)
        };
        assert_eq!(delta(CLASS_WARRIOR, false), 20);
        assert_eq!(delta(CLASS_ROGUE, false), 25);
        assert_eq!(delta(CLASS_ROGUE, true), 15);
        assert_eq!(delta(CLASS_MAGE, false), 10);
        let swing = |bonus, pct| creature_attack_power_range((100, 200), 100, bonus, pct);
        assert_eq!(swing(delta(CLASS_WARRIOR, false) - 70, 0.0), (85, 170));
        assert_eq!(swing(-200, 0.0), (70, 140));
        assert_eq!(swing(-50, 1.0), (100, 200));
        assert_eq!(
            creature_attack_power_range((100, 200), 0, -50, 0.0),
            (100, 200)
        );
    }

    #[test]
    fn a_percent_attack_power_aura_scales_creature_damage_by_three_tenths_of_the_multiplier() {
        // vmangos: +100% attack power doubles the ratio, so 0.7 + 0.3 * 2 = 1.3.
        assert_eq!(
            scale_swing_for_attack_power_multiplier((100, 200), 1.0),
            (130, 260)
        );
        assert_eq!(
            scale_swing_for_attack_power_multiplier((100, 200), 3.0),
            (190, 380)
        );
        assert_eq!(
            scale_swing_for_attack_power_multiplier((100, 200), -0.5),
            (85, 170)
        );
        assert_eq!(
            scale_swing_for_attack_power_multiplier((100, 200), 0.0),
            (100, 200)
        );
    }

    #[test]
    fn crushing_uses_defense_capped_at_the_victims_level() {
        assert_eq!(crushing_chance_bp(300, 286, 300), 0);
        assert_eq!(crushing_chance_bp(300, 285, 300), 1500);
        assert_eq!(crushing_chance_bp(315, 310, 300), 1500);
        assert_eq!(crushing_chance_bp(320, 300, 300), 2500);
        assert_eq!(crushing_chance_bp(335, 300, 300), 5500);
    }

    #[test]
    fn glancing_damage_bounds_follow_skill_and_wand_class() {
        for (difference, wand, low, high) in [
            (0, false, 0.91, 0.99),
            (0, true, 0.60, 0.90),
            (15, false, 0.55, 0.75),
            (15, true, 0.01, 0.45),
            (50, false, 0.01, 0.20),
        ] {
            assert!((glancing_multiplier(difference, wand, 0) - low).abs() < 1e-6);
            assert!((glancing_multiplier(difference, wand, u32::MAX) - high).abs() < 1e-6);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn entity_for_regen(
        unit_bytes_0: u32,
        health: u32,
        max_health: u32,
        power: u32,
        max_power: u32,
        spirit: u32,
        level: u32,
        mana_regen_paused_until_ms: u64,
    ) -> WorldEntity {
        WorldEntity {
            health,
            max_health,
            power,
            max_power,
            level,
            unit_bytes_0,
            spirit,
            mana_regen_paused_until_ms,
            ..WorldEntity::blank(1, 0, 0, [0.0; 4])
        }
    }

    #[test]
    fn is_rage_user_reads_the_power_type_byte_from_unit_bytes_0() {
        use lyracore_shared::packing::{power_type, unit_bytes_0};
        let warrior = entity_for_regen(
            unit_bytes_0(1, 1, 0, power_type::RAGE),
            100,
            100,
            0,
            0,
            0,
            1,
            0,
        );
        let mage = entity_for_regen(
            unit_bytes_0(1, 8, 0, power_type::MANA),
            100,
            100,
            100,
            100,
            0,
            1,
            0,
        );
        let rogue = entity_for_regen(
            unit_bytes_0(1, 4, 0, power_type::ENERGY),
            100,
            100,
            100,
            100,
            0,
            1,
            0,
        );
        let creature = entity_for_regen(0x0101, 42, 42, 0, 0, 0, 1, 0);
        assert!(is_rage_user(&warrior));
        assert!(!is_rage_user(&mage));
        assert!(!is_rage_user(&rogue));
        assert!(!is_rage_user(&creature));
    }

    #[test]
    fn rage_scales_with_level_and_berserker_only_boosts_damage_taken() {
        assert_eq!(rage_from_damage(1, 10, true, false), 100);
        assert_eq!(rage_from_damage(1, 10, false, false), 33);
        assert_eq!(rage_from_damage(60, 100, true, false), 32);
        assert_eq!(rage_from_damage(60, 100, true, true), 32);
        assert_eq!(rage_from_damage(60, 100, false, false), 10);
        assert_eq!(rage_from_damage(60, 100, false, true), 14);
        assert_eq!(rage_from_damage(60, 0, false, true), 0);
    }

    fn caster_creature(power: u32, max_power: u32, mana_regen_paused_until_ms: u64) -> WorldEntity {
        entity_for_regen(
            0x0101,
            100,
            100,
            power,
            max_power,
            0,
            10,
            mana_regen_paused_until_ms,
        )
    }

    #[test]
    fn a_resting_creature_regains_a_third_of_its_max_mana_on_each_five_second_step() {
        let caster = caster_creature(100, 900, 0);
        let rest = |now_ms| {
            regen_creature_mana(
                &caster,
                CreatureManaRegen::Resting,
                RegenWindow::new(now_ms, 4_000),
            )
        };
        assert_eq!(rest(4_999), 100, "no step in (999, 4999]");
        assert_eq!(rest(5_000), 400);
        assert_eq!(rest(9_000), 100, "no step in (5000, 9000]");
        assert_eq!(rest(10_000), 400);
        assert_eq!(
            regen_creature_mana(
                &caster_creature(800, 900, 0),
                CreatureManaRegen::Resting,
                RegenWindow::new(5_000, 4_000)
            ),
            900
        );
    }

    #[test]
    fn a_resting_creature_regains_mana_within_five_seconds_of_paying_it() {
        let caster = caster_creature(100, 900, 6_000);
        assert_eq!(
            regen_creature_mana(
                &caster,
                CreatureManaRegen::Resting,
                RegenWindow::new(5_000, 4_000)
            ),
            400
        );
    }

    #[test]
    fn a_fighting_creature_regains_its_rate_after_the_five_second_rule() {
        let fight = |paused_until_ms, roll| {
            regen_creature_mana(
                &caster_creature(100, 900, paused_until_ms),
                CreatureManaRegen::Fighting {
                    per_regeneration: 62.5,
                    roll,
                },
                RegenWindow::new(5_000, 4_000),
            )
        };
        assert_eq!(fight(5_001, 0.0), 100, "within five seconds of paying mana");
        assert_eq!(
            fight(5_000, 0.9),
            162,
            "a roll above the fraction rounds down"
        );
        assert_eq!(fight(0, 0.1), 163, "a roll below the fraction rounds up");
    }

    #[test]
    fn rage_decays_out_of_combat_and_holds_in_combat() {
        use lyracore_shared::packing::{power_type, unit_bytes_0};
        let warrior = entity_for_regen(
            unit_bytes_0(1, 1, 0, power_type::RAGE),
            1,
            1,
            1000,
            1000,
            0,
            10,
            0,
        );
        assert_eq!(regen_entity_power(&warrior, false, 1.0), 1000 - 50);
        assert_eq!(regen_entity_power(&warrior, true, 1.0), 1000);
        assert_eq!(regen_entity_power(&warrior, false, 2.0), 1000 - 100);
        let low = |rage| WorldEntity {
            power: rage,
            ..entity_for_regen(warrior.unit_bytes_0, 1, 1, 0, 1000, 0, 10, 0)
        };
        assert_eq!(regen_entity_power(&low(30), false, 1.0), 0);
        assert_eq!(regen_entity_power(&low(80), false, 1.0), 30);
    }

    #[test]
    fn regen_entity_health_wrapper_reads_spirit_and_level_off_the_row() {
        let e = entity_for_regen(0, 100, 1000, 0, 0, 30, 10, 0);
        assert_eq!(
            regen_entity_health(&e, 0, RegenWindow::new(4_000, 4_000)),
            100 + (30 + 10 + 1)
        );
    }

    #[test]
    fn health_per_five_is_converted_to_the_four_second_regen_tick() {
        use lyracore_shared::packing::{power_type, unit_bytes_0};

        let mage = entity_for_regen(
            unit_bytes_0(1, 8, 0, power_type::MANA),
            100,
            1000,
            100,
            1000,
            40,
            10,
            0,
        );
        let window = RegenWindow::new(8_000, 4_000);
        assert_eq!(regen_entity_health(&mage, 15, window), 163);
        assert_eq!(regen_entity_health(&mage, -100, window), 100);

        let low_rate_total: i32 = (4_000..=20_000)
            .step_by(4_000)
            .map(|now_ms| per_five_in_window(1, RegenWindow::new(now_ms, 4_000)))
            .sum();
        assert_eq!(low_rate_total, 4);
    }

    #[test]
    fn regen_entity_power_leaves_mana_energy_focus_and_happiness_unchanged() {
        use lyracore_shared::packing::{power_type as pt, unit_bytes_0};
        for power_type in [pt::MANA, pt::ENERGY, pt::FOCUS, pt::HAPPINESS] {
            let unit =
                entity_for_regen(unit_bytes_0(1, 1, 0, power_type), 1, 1, 50, 100, 40, 10, 0);
            assert_eq!(regen_entity_power(&unit, false, 1.0), 50, "{power_type}");
        }
    }

    #[test]
    fn energy_ticks_count_each_two_second_boundary_once() {
        assert_eq!(energy_ticks_between(10_000, 11_999), 0);
        assert_eq!(energy_ticks_between(10_000, 12_000), 1);
        assert_eq!(energy_ticks_between(11_999, 12_001), 1);
        assert_eq!(
            energy_ticks_between(10_500, 14_600),
            2,
            "a late firing keeps both ticks"
        );
        assert_eq!(
            energy_ticks_between(12_000, 12_400),
            0,
            "an early firing adds none"
        );
    }

    #[test]
    fn energy_regen_is_twenty_per_tick_and_adrenaline_rush_doubles_it() {
        assert_eq!(regen_energy(0, 100, 1, 1.0), 20);
        assert_eq!(regen_energy(0, 100, 2, 1.0), 40);
        assert_eq!(regen_energy(0, 100, 1, 2.0), 40);
        assert_eq!(regen_energy(90, 100, 1, 1.0), 100);
        assert_eq!(regen_energy(0, 100, u64::MAX, 2.0), 100);
    }

    #[test]
    fn health_regen_is_spirit_and_level_scaled_and_clamped() {
        assert_eq!(regen_health_with_flat(100, 1000, 30, 10, 0), 141);
        assert_eq!(regen_health_with_flat(0, 100_000, 10, 10, 0), 21);
        assert_eq!(regen_health_with_flat(0, 100_000, 100, 10, 0), 111);
        assert_eq!(regen_health_with_flat(995, 1000, 30, 10, 0), 1000);
        assert_eq!(regen_health_with_flat(0, 1000, 0, 9, 0), 10);
        assert_eq!(regen_health_with_flat(0, 1000, 0, 1, 0), 2);
        assert_eq!(regen_health_with_flat(0, 0, 30, 10, 0), 0);
    }

    #[test]
    fn combat_regen_is_partial_fraction_of_normal_tick() {
        assert_eq!(
            regen_health_in_combat_with_flat(100, 1000, 30, 10, 0, 0),
            100
        );
        assert_eq!(
            regen_health_in_combat_with_flat(100, 1000, 30, 10, 100, 0),
            141
        );
        assert_eq!(
            regen_health_in_combat_with_flat(100, 1000, 0, 5, 10, 0),
            100
        );
        assert_eq!(
            regen_health_in_combat_with_flat(100, 1000, 50, 20, 10, 0),
            107
        );
        assert_eq!(
            regen_health_in_combat_with_flat(100, 1000, 50, 20, 40, 0),
            128
        );
        assert_eq!(
            regen_health_in_combat_with_flat(0, 10000, 50, 20, 50, 0),
            35
        );
        assert_eq!(
            regen_health_in_combat_with_flat(0, 10000, 300, 60, 50, 0),
            180
        );
        assert_eq!(
            regen_health_in_combat_with_flat(995, 1000, 50, 20, 100, 0),
            1000
        );
        assert_eq!(regen_health_in_combat_with_flat(0, 0, 30, 10, 10, 0), 0);
    }

    #[test]
    fn flat_health_regen_continues_in_combat_without_a_percentage_aura() {
        let e = entity_for_regen(0, 100, 1000, 0, 0, 30, 10, 0);
        assert_eq!(
            regen_entity_health_in_combat(&e, 0, 15, RegenWindow::new(8_000, 4_000)),
            112
        );
    }

    #[test]
    fn armor_keeps_fractional_reduction_until_damage_is_truncated() {
        // SpellCaster.cpp:1121-1145. At level 60 the cap starts at 16,500 armor.
        for (level, armor, damage, expected) in [
            (1, 0, 7, 7),
            (1, 42, 100, 92),
            (60, 42, 100, 99),
            (60, 5500, 100, 50),
            (60, 16_499, 100_000, 25_001),
            (60, 16_500, 100_000, 25_000),
            (60, 16_501, 100_000, 25_000),
            (60, 16_501, 1, 1),
        ] {
            assert_eq!(armor_mitigated(damage, armor, level), expected);
        }
    }

    #[test]
    fn offhand_damage_halves_weapon_power_and_bonuses_together() {
        // 21 AP over 1.5 s contributes 2.25 before the flat and percent modifiers.
        assert_eq!(
            offhand_range((3, 9, 1500), 21.0, |base| (base + 1.0) * 1.5),
            [4.6875, 9.1875]
        );
        assert_eq!(offhand_range((1, 3, 1500), 0.0, |base| base), [0.5, 1.5]);
        assert_eq!(offhand_range((10, 20, 1500), 0.0, |base| base), [5.0, 10.0]);
    }
}

#[cfg(test)]
mod zero_damage_tests {
    #[test]
    fn a_flat_reduction_can_remove_all_physical_damage_before_armor() {
        assert_eq!(super::after_armor(0, 0.5), 0);
    }
}
