use lyracore_shared::spell::taxonomy::{
    A_MOD_POWER_COST_FLAT, A_MOD_POWER_COST_PCT, A_SPELLMOD_FLAT, A_SPELLMOD_PCT,
    SPELLMOD_OP_CASTING_TIME, SPELLMOD_OP_COST, SPELLMOD_OP_CRITICAL_CHANCE, SPELL_FAMILY_POTION,
};
use spacetimedb::{ReducerContext, Timestamp};

use super::cast::depth::TriggerLink;
use super::proc::{DAMAGE_CLASS_MAGIC, DAMAGE_CLASS_MELEE, DAMAGE_CLASS_RANGED};
use super::tables::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS;
use super::{apply_signed_spell_mod, auras_on, can_crit, shed_auras};
use crate::modifiers::AuraAmount;
use crate::{
    game_class_level_stats, game_skill_ability, game_spell, Aura, Spell, SpellEffect, WorldEntity,
};
use lyracore_protocol::codec::PowerCostValues;

// vmangos Player::ApplySpellMod leaves an instant cast-time modifier off a cast this long or longer.
const INSTANT_CAST_LIMIT_MS: u32 = 10_000;

fn is_spell_modifier(row: &Aura) -> bool {
    matches!(row.eff_kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT)
}

// vmangos SpellModifier::IsAffectedOnSpell; ApplySpellMod skips an IGNORE_CASTER_MODIFIERS spell.
fn affecting(ctx: &ReducerContext, caster_guid: u64, hdr: &Spell) -> Vec<Aura> {
    if hdr.family_name == 0
        || hdr.family_flags == 0
        || hdr.attributes_ex_3 & SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0
    {
        return Vec::new();
    }
    let spells = ctx.db.game_spell();
    auras_on(ctx, caster_guid)
        .filter(|row| {
            is_spell_modifier(row)
                && hdr.family_flags & row.modifier_mask() != 0
                && (row.proc_charges == 0
                    || TriggerLink::modifier_available(
                        ctx.timestamp,
                        row.id,
                        row.applied_at,
                        row.proc_charges,
                    ))
                && spells
                    .spell_id()
                    .find(row.spell_id)
                    .is_some_and(|source| source.family_name == hdr.family_name)
        })
        .collect()
}

fn sums(rows: &[Aura]) -> (i32, i32) {
    rows.iter().fold((0, 0), |(flat, pct), row| {
        let amount = AuraAmount::from(row).total();
        if row.eff_kind == A_SPELLMOD_FLAT {
            (flat + amount, pct)
        } else {
            (flat, pct + amount)
        }
    })
}

/// Unit::GetSpellModOwner delegates only pets and totems to their player owner.
pub(super) fn modifier_owner(ctx: &ReducerContext, caster: &WorldEntity) -> Option<u64> {
    use crate::game_world_entity;
    if caster.is_player() {
        return Some(caster.guid);
    }
    if caster.owner_guid == 0
        || !(crate::creatures::pet::is_pet_guid(caster.guid, caster.owner_guid)
            || crate::combat::is_totem(ctx, caster))
    {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(caster.owner_guid)
        .filter(|owner| owner.is_player())
        .map(|owner| owner.guid)
}

fn effect_operation(kind: u8, parameter: i32) -> Option<i32> {
    use lyracore_shared::spell::taxonomy::*;
    if kind == A_MOD_SPEED
        && [SPEED_MOVE, SPEED_MOVE_ALWAYS, SPEED_MOVE_NOT_STACK]
            .into_iter()
            .any(|speed| i32::from(speed) == parameter)
    {
        Some(12)
    } else if kind == A_MOD_SPEED
        && [
            SPEED_SWING,
            SPEED_CAST,
            SPEED_RANGED_SWING,
            SPEED_EVERY_SWING,
            SPEED_AMMO_SWING,
        ]
        .into_iter()
        .any(|speed| i32::from(speed) == parameter)
    {
        Some(23)
    } else if kind == A_MOD_COMBAT
        && [
            COMBAT_ATTACK_POWER,
            COMBAT_ATTACK_POWER_PCT,
            COMBAT_RANGED_ATTACK_POWER,
            COMBAT_RANGED_ATTACK_POWER_PCT,
        ]
        .into_iter()
        .any(|field| i32::from(field) == parameter)
    {
        Some(3)
    } else {
        None
    }
}

pub(super) fn effect_points(
    ctx: &ReducerContext,
    caster: u64,
    hdr: &Spell,
    e: &SpellEffect,
    points: i32,
) -> i32 {
    let mut value = i64::from(points);
    if let Some(owner) = owner_for_modifiers(ctx, caster, hdr) {
        value = signed_modified_value(ctx, owner, 8, hdr, value);
        if let Some(op) = effect_operation(e.kind, e.p0) {
            value = signed_modified_value(ctx, owner, op, hdr, value);
        }
    }
    let value = value.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    // Keep fractional school damage through bonuses and the final damage roll.
    if e.kind == super::E_DAMAGE {
        return value;
    }
    scaled_effect(ctx, caster, hdr, e, value as f32) as i32
}

// SpellCaster.cpp:1195–1225 keeps fractional points through SPELLMOD_ALL_EFFECTS.
pub(super) fn scripted_heal_value(
    ctx: &ReducerContext,
    caster: u64,
    hdr: &Spell,
    effect: &SpellEffect,
    points: f32,
) -> f32 {
    let modified = owner_for_modifiers(ctx, caster, hdr).map_or(points, |owner| {
        modified_float(points, spell_mod(ctx, owner, 8, hdr))
    });
    scaled_effect(ctx, caster, hdr, effect, modified)
}

pub(super) fn scaled_effect(
    ctx: &ReducerContext,
    caster: u64,
    hdr: &Spell,
    e: &SpellEffect,
    value: f32,
) -> f32 {
    use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, E_KNOCK_BACK};
    // SpellCaster.cpp:1215-1225. Weapon percentages live in p0, separate from points.
    if hdr.attributes & SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL != 0
        && hdr.spell_level != 0
        && e.kind != E_KNOCK_BACK
        && !(e.kind == A_MOD_SPEED && e.p1 == 33)
    {
        if let Some(unit) = crate::pass::unit(ctx, caster) {
            return scale_effect(value, unit.level, hdr.spell_level);
        }
    }
    value
}

fn scale_effect(value: f32, level: u32, spell_level: u8) -> f32 {
    // World 4641790 creature_classlevelstats.melee_damage for class 1, levels 1..63.
    // ObjectMgr.cpp:2303-2317 caps the lookup at the last row.
    const POWER: [f32; 63] = [
        1.57945, 2.31493, 3.25816, 4.50155, 6.0127, 8.00805, 10.3671, 12.0481, 13.8113, 15.2392,
        17.199, 19.6717, 21.4254, 23.6166, 25.7096, 27.1742, 29.1278, 30.5059, 32.3644, 34.2057,
        35.4908, 37.1973, 38.4533, 40.1049, 41.657, 42.9703, 44.696, 45.9923, 47.6437, 49.3875,
        50.6313, 52.1686, 53.4785, 55.0217, 56.5113, 57.8888, 59.7047, 61.252, 63.1787, 65.1712,
        68.2851, 72.5719, 77.4149, 83.8275, 87.9851, 89.791, 92.043, 93.8584, 96.0594, 98.4032,
        100.32, 102.77, 104.738, 107.125, 109.366, 111.526, 113.879, 116.063, 118.431, 120.906,
        123.205, 125.504, 127.722,
    ];
    let power = |level: u32| POWER[level.clamp(1, POWER.len() as u32) as usize - 1];
    value * (power(level) / power(u32::from(spell_level)))
}

fn owner_for_modifiers(ctx: &ReducerContext, caster: u64, hdr: &Spell) -> Option<u64> {
    use crate::game_world_entity;
    if hdr.family_name == 0 || hdr.family_flags == 0 {
        return None;
    }
    modifier_owner(ctx, &ctx.db.game_world_entity().guid().find(caster)?)
}

// SpellCaster::SpellCriticalDamageBonus modifies only the extra damage.
pub(crate) fn critical_damage(ctx: &ReducerContext, caster: u64, hdr: &Spell, damage: u32) -> u32 {
    let mods = owner_for_modifiers(ctx, caster, hdr)
        .map_or((0, 0), |owner| spell_mod(ctx, owner, 15, hdr));
    critical_damage_under(damage, hdr.damage_class, mods)
}

pub(crate) fn critical_damage_under(damage: u32, class: u8, (flat, pct): (i32, i32)) -> u32 {
    let bonus = if matches!(class, 2 | 3) {
        damage
    } else {
        damage / 2
    };
    let adjusted = apply_signed_spell_mod(i64::from(bonus), flat, if bonus == 0 { 0 } else { pct });
    (i64::from(damage) + adjusted).clamp(0, i64::from(u32::MAX)) as u32
}

// Aura::CalculatePeriodic leaves a zero timer on the map update cadence.
pub(super) fn activation_time(ctx: &ReducerContext, caster: u64, hdr: &Spell, base: u32) -> u32 {
    if base == 0 {
        return 0;
    }
    let interval = owner_for_modifiers(ctx, caster, hdr).map_or(base, |owner| {
        spell_modified_value(ctx, owner, 19, hdr, base)
    });
    if interval == 0 {
        100
    } else {
        interval
    }
}

pub(super) fn modified_float(base: f32, (flat, pct): (i32, i32)) -> f32 {
    if base == 0.0 {
        return flat as f32;
    }
    (base + flat as f32) * (1.0 + pct as f32 / 100.0)
}

pub(crate) fn modified_threat(ctx: &ReducerContext, caster: u64, hdr: &Spell, base: f32) -> f32 {
    if base == 0.0 {
        return 0.0;
    }
    owner_for_modifiers(ctx, caster, hdr).map_or(base, |owner| {
        modified_float(base, spell_mod(ctx, owner, 2, hdr))
    })
}

// Non-unit DmgMultiplier values for build 5875's chained enemy and friendly effects.
// Spell::InitializeDamageMultipliers starts at one, then compounds after each hit.
fn chain_factor(spell: u32, index: u8) -> f32 {
    if index != 0 {
        return 1.0;
    }
    match spell {
        421 | 930 | 2860 | 10605 | 12058 | 15305 | 16921 | 20831 | 21179 | 25021 => 0.7,
        1064 | 10622 | 10623 | 14900 | 15799 | 16367 => 0.5,
        16033 | 24680 | 28293 => 0.9,
        20691 => 0.66,
        23979 => 1.3,
        24819 => 1.2,
        26134 | 27286 | 32950 => 1.5,
        28883 => 2.0,
        _ => 1.0,
    }
}

pub(super) fn chain_step(ctx: &ReducerContext, caster: u64, hdr: &Spell, index: u8) -> f32 {
    let base = chain_factor(hdr.spell_id, index);
    owner_for_modifiers(ctx, caster, hdr).map_or(base, |owner| {
        modified_float(base, spell_mod(ctx, owner, 20, hdr))
    })
}

// Spell::SetTargetMap applies SPELLMOD_JUMP_TARGETS before gathering candidates.
pub(super) fn jump_targets(ctx: &ReducerContext, caster: u64, hdr: &Spell, base: u8) -> u8 {
    let Some(owner) = owner_for_modifiers(ctx, caster, hdr) else {
        return base;
    };
    let (flat, pct) = spell_mod(ctx, owner, 17, hdr);
    modified_jump_count(base, flat, pct)
}

fn modified_jump_count(base: u8, flat: i32, pct: i32) -> u8 {
    apply_signed_spell_mod(i64::from(base), flat, pct).clamp(0, u8::MAX.into()) as u8
}

pub(super) fn aura_duration(ctx: &ReducerContext, caster: u64, hdr: &Spell, ms: u32) -> u32 {
    if ms == 0 || ms == u32::MAX {
        return ms;
    }
    owner_for_modifiers(ctx, caster, hdr)
        .map_or(ms, |owner| spell_modified_value(ctx, owner, 1, hdr, ms))
}

/// The summed flat and percent `op` modifiers of the caster that affect `hdr`.
pub(crate) fn spell_mod(
    ctx: &ReducerContext,
    caster_guid: u64,
    op: i32,
    hdr: &Spell,
) -> (i32, i32) {
    let rows: Vec<Aura> = affecting(ctx, caster_guid, hdr)
        .into_iter()
        .filter(|row| row.eff_p0 == op)
        .collect();
    sums(&rows)
}

fn makes_instant(row: &Aura) -> bool {
    row.eff_p0 == SPELLMOD_OP_CASTING_TIME
        && row.eff_kind == A_SPELLMOD_PCT
        && AuraAmount::from(row).total() <= -100
}

// Read docs/schema.md#spell-modifiers for the base-value rules.
fn changes(row: &Aura, base: i64) -> bool {
    if row.eff_p0 == SPELLMOD_OP_CASTING_TIME && base == 0 {
        return false;
    }
    row.eff_kind == A_SPELLMOD_FLAT
        || (base != 0 && !(makes_instant(row) && base >= i64::from(INSTANT_CAST_LIMIT_MS)))
}

fn signed_modified_value(
    ctx: &ReducerContext,
    caster_guid: u64,
    op: i32,
    hdr: &Spell,
    base: i64,
) -> i64 {
    let rows: Vec<Aura> = affecting(ctx, caster_guid, hdr)
        .into_iter()
        .filter(|row| row.eff_p0 == op && changes(row, base))
        .collect();
    if rows.iter().any(makes_instant) {
        return 0;
    }
    let (flat, pct) = sums(&rows);
    apply_signed_spell_mod(base, flat, pct)
}

/// vmangos Player::ApplySpellMod: `base` under the caster's `op` modifiers that affect `hdr`.
pub(crate) fn spell_modified_value(
    ctx: &ReducerContext,
    caster_guid: u64,
    op: i32,
    hdr: &Spell,
    base: u32,
) -> u32 {
    let value = signed_modified_value(ctx, caster_guid, op, hdr, i64::from(base));
    value.clamp(0, i64::from(u32::MAX)) as u32
}

/// The summed flat and percent school power cost Auras of the unit, by school index.
fn school_cost_totals(ctx: &ReducerContext, guid: u64) -> [(i32, i32); 7] {
    let mut totals = [(0, 0); 7];
    for row in auras_on(ctx, guid)
        .filter(|row| matches!(row.eff_kind, A_MOD_POWER_COST_FLAT | A_MOD_POWER_COST_PCT))
    {
        let amount = AuraAmount::from(&row).total();
        for (school, (flat, pct)) in totals.iter_mut().enumerate() {
            if row.eff_p0 & (1 << school) == 0 {
                continue;
            }
            if row.eff_kind == A_MOD_POWER_COST_FLAT {
                *flat += amount;
            } else {
                *pct += amount;
            }
        }
    }
    totals
}

/// The flat and percent school power cost totals a spell of `school_mask` reads.
fn school_cost_modifiers(ctx: &ReducerContext, caster_guid: u64, school_mask: u8) -> (i32, i32) {
    // vmangos GetFirstSchoolInMask, which reads an empty mask as physical.
    let first_school = if school_mask == 0 {
        0
    } else {
        school_mask.trailing_zeros() as usize
    };
    school_cost_totals(ctx, caster_guid)[first_school]
}

/// The unit's power cost fields, as vmangos HandleModPowerCost and HandleModPowerCostPCT set them.
pub(crate) fn power_cost_fields(ctx: &ReducerContext, guid: u64) -> PowerCostValues {
    let mut fields = PowerCostValues::default();
    for (school, (flat, pct)) in school_cost_totals(ctx, guid).into_iter().enumerate() {
        fields.modifier[school] = flat;
        fields.multiplier[school] = pct as f32 / 100.0;
    }
    fields
}

/// `cost` under the school cost multiplier, which vmangos Spell::CalculatePowerCost applies last.
fn power_cost(cost: i64, school_pct: i32) -> u32 {
    let cost = if school_pct == 0 {
        cost
    } else {
        // vmangos int32(powerCost * (1.0f + multiplier)) in single precision.
        (cost as f32 * (1.0 + school_pct as f32 / 100.0)) as i64
    };
    cost.clamp(0, i64::from(u32::MAX)) as u32
}

const SPELL_ATTR_EX_USE_ALL_MANA: u32 = 0x2;
const SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL: u32 = 0x0008_0000;

// Player::GetSpellRank takes the first SkillLineAbility. Unit::GetSpellRank returns level.
fn cost_rank(ctx: &ReducerContext, caster: &WorldEntity, hdr: &Spell) -> u32 {
    if !caster.is_player() {
        return caster.level;
    }
    ctx.db
        .game_skill_ability()
        .by_spell()
        .filter(hdr.spell_id)
        .min_by_key(|ability| ability.id)
        .map_or(0, |ability| {
            crate::skill::skill_value(ctx, caster.guid, ability.skill_line, false)
        })
}

pub(super) fn percentage_pool(ctx: &ReducerContext, caster: &WorldEntity, power: u8) -> u32 {
    use lyracore_shared::packing::power_type::{HEALTH, MANA};

    if !matches!(power, HEALTH | MANA) {
        return caster.pool(power).map_or(0, |pool| pool.max);
    }
    let pool = |health, mana| if power == HEALTH { health } else { mana };
    if caster.is_player() {
        return ctx
            .db
            .game_class_level_stats()
            .class_level()
            .find(crate::stats::class_level_key(caster.class(), caster.level))
            .map_or_else(
                || pool(crate::xp::max_health_for_level(caster.level), 0),
                |stats| pool(stats.base_health, stats.base_mana),
            );
    }
    use crate::creatures::catalogue::{
        game_creature_level_stats, pet_level_stats, HUNTER_PET_STATS_ENTRY,
    };
    use crate::game_creature_template;
    if crate::creatures::pet_power::is_character_pet(caster) {
        let entry = if caster.power_type() == lyracore_shared::packing::power_type::FOCUS {
            HUNTER_PET_STATS_ENTRY
        } else {
            caster.entry
        };
        if let Some(stats) = pet_level_stats(ctx, entry, caster.level) {
            return pool(stats.health, stats.mana);
        }
    }
    let key = (u64::from(caster.entry) << 8) | u64::from(caster.level);
    if let Some(stats) = ctx
        .db
        .game_creature_level_stats()
        .id()
        .find(key)
        .filter(|stats| stats.level == caster.level && stats.base_health != 0)
    {
        return pool(stats.base_health, stats.base_mana);
    }
    // Authored creatures without a class curve start with the template's pools.
    ctx.db
        .game_creature_template()
        .entry()
        .find(caster.entry)
        .map_or(0, |template| pool(template.health, template.mana))
}

fn base_cost(hdr: &Spell, rank: u32, pool: u32) -> i64 {
    let mut level = rank / 5;
    if hdr.max_level != 0 {
        level = level.min(u32::from(hdr.max_level));
    }
    // CalculatePowerCost accumulates unsigned fields in an int32. Keep a negative
    // rank adjustment signed through the school and spell modifiers.
    let adjustment = hdr
        .cost_per_level
        .wrapping_mul(level.wrapping_sub(hdr.base_level));
    let percentage = hdr.cost_percentage.wrapping_mul(pool) / 100;
    i64::from(hdr.cost.wrapping_add(adjustment).wrapping_add(percentage) as i32)
}

fn unmodified_cost(ctx: &ReducerContext, caster: &WorldEntity, hdr: &Spell) -> i64 {
    let rank = if hdr.cost_per_level == 0 {
        0
    } else {
        cost_rank(ctx, caster, hdr)
    };
    let pool = if hdr.cost_percentage == 0 {
        0
    } else {
        percentage_pool(ctx, caster, hdr.power_type)
    };
    base_cost(hdr, rank, pool)
}

/// vmangos Spell::CalculatePowerCost drains the named pool before consulting any modifiers.
pub(crate) fn spell_cost(ctx: &ReducerContext, caster: &WorldEntity, hdr: &Spell) -> u32 {
    if hdr.attributes_ex & SPELL_ATTR_EX_USE_ALL_MANA != 0 {
        return if hdr.power_type == lyracore_shared::packing::power_type::HEALTH {
            caster.health
        } else {
            caster.spendable_power(hdr.power_type)
        };
    }
    let (school_flat, school_pct) = school_cost_modifiers(ctx, caster.guid, hdr.school_mask);
    let base = unmodified_cost(ctx, caster, hdr) + i64::from(school_flat);
    let modified = signed_modified_value(ctx, caster.guid, SPELLMOD_OP_COST, hdr, base);
    scaled_power_cost(hdr, caster.level, modified, school_pct)
}

fn scaled_power_cost(hdr: &Spell, caster_level: u32, modified: i64, school_pct: i32) -> u32 {
    // Truncate the level adjustment before the school multiplier.
    let scaled = if hdr.attributes & SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL != 0 {
        let scale = 1.117 * f32::from(hdr.spell_level) / caster_level as f32 - 0.1327;
        (modified as f32 / scale) as i64
    } else {
        modified
    };
    power_cost(scaled, school_pct)
}

/// vmangos Player::ApplySpellMod on a crit `chance` in percent; percent modifiers skip a 0 chance.
pub(crate) fn crit_chance_under(chance: f32, (flat, pct): (i32, i32)) -> f32 {
    let pct = if chance == 0.0 { 0 } else { pct };
    let diff = (chance + flat as f32) * pct as f32 / 100.0 + flat as f32;
    (chance + diff).max(0.0)
}

/// A spell or heal crit `chance` in percent under the caster's crit chance modifiers on `hdr`.
pub(crate) fn modified_crit_chance(
    ctx: &ReducerContext,
    caster_guid: u64,
    hdr: &Spell,
    chance: f32,
) -> f32 {
    crit_chance_under(
        chance,
        spell_mod(ctx, caster_guid, SPELLMOD_OP_CRITICAL_CHANCE, hdr),
    )
}

/// Whether vmangos Unit::GetSpellCritChance reaches the crit chance modifiers for `hdr`.
pub(crate) fn rolls_modified_crit(hdr: &Spell, effects: &[SpellEffect]) -> bool {
    can_crit(hdr, effects)
        && (hdr.family_name == SPELL_FAMILY_POTION
            || matches!(
                hdr.damage_class,
                DAMAGE_CLASS_MAGIC | DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED
            ))
}

// RollMeleeOutcomeAgainst checks miss and mechanic resist before crit, then dodge and parry.
// GetSpellCritChance returns 100 for a sitting Character before applying modifiers.
pub(crate) fn weapon_reads_crit(outcome: crate::combat::AttackOutcome, sitting: bool) -> bool {
    use crate::combat::AttackOutcome;
    !sitting
        && !matches!(
            outcome,
            AttackOutcome::Miss
                | AttackOutcome::Resist
                | AttackOutcome::Evade
                | AttackOutcome::Immune
        )
}

/// When a resolving cast fixed its cast time, whether it computes a power cost, and whether a
/// crit roll reads its crit chance modifiers.
#[derive(Clone, Copy)]
pub(crate) struct ModifiedCast {
    pub began_at: Timestamp,
    pub pays_cost: bool,
    pub rolls_crit: bool,
}

/// The charged spell modifier rows a resolving cast uses; [`Self::spend`] alone spends them.
pub(crate) struct ModifierCharges {
    carrier_guid: u64,
    used: Vec<Aura>,
}

impl ModifierCharges {
    pub(crate) fn used_by(
        ctx: &ReducerContext,
        caster: &WorldEntity,
        hdr: &Spell,
        cast: impl FnOnce() -> ModifiedCast,
    ) -> Self {
        let caster_guid = caster.guid;
        let spells = ctx.db.game_spell();
        // vmangos Aura::HandleAddModifier gives a stacking spell's modifier no charges.
        let chargeable: Vec<Aura> = affecting(ctx, caster_guid, hdr)
            .into_iter()
            .filter(|row| {
                spells
                    .spell_id()
                    .find(row.spell_id)
                    .is_some_and(|source| source.max_stacks <= 1)
            })
            .collect();
        if !chargeable.iter().any(|row| row.proc_charges > 0) {
            return Self {
                carrier_guid: caster_guid,
                used: Vec::new(),
            };
        }
        let (school_flat, _) = school_cost_modifiers(ctx, caster_guid, hdr.school_mask);
        let cost_base = unmodified_cost(ctx, caster, hdr) + i64::from(school_flat);
        Self {
            carrier_guid: caster_guid,
            used: used_rows(
                chargeable,
                hdr,
                cast(),
                cost_base,
                hdr.ranked_cast_time(ctx, caster),
            ),
        }
    }

    pub(super) fn reserve(&self, cast: &TriggerLink) {
        if !self.used.is_empty() {
            cast.reserve_modifiers(
                self.used
                    .iter()
                    .map(|row| (row.id, row.applied_at))
                    .collect(),
            );
        }
    }

    /// vmangos Player::RemoveSpellMods: each Aura Holder loses one charge, and its last removes it.
    pub(crate) fn spend(self, ctx: &ReducerContext) {
        crate::native::aura::relay_scope(ctx, || {
            let mut spent: Vec<(u32, u64)> = Vec::new();
            for used in &self.used {
                let holder = (used.spell_id, used.caster_guid);
                if spent.contains(&holder) {
                    continue;
                }
                spent.push(holder);
                let rows: Vec<Aura> = auras_on(ctx, self.carrier_guid)
                    .filter(|row| (row.spell_id, row.caster_guid) == holder)
                    .collect();
                // A Holder refreshed by the cast's own effects keeps its fresh charges.
                if rows.iter().any(|row| row.applied_at != used.applied_at) {
                    continue;
                }
                let charges = rows.iter().map(|row| row.proc_charges).max().unwrap_or(0);
                if charges <= 1 {
                    shed_auras(ctx, rows);
                } else {
                    for mut row in rows {
                        row.proc_charges = charges - 1;
                        row.update(ctx);
                    }
                }
            }
        });
    }
}

// Read docs/schema.md#spell-modifiers for the rows a cast uses and the cost base they read.
fn used_rows(
    rows: Vec<Aura>,
    hdr: &Spell,
    cast: ModifiedCast,
    cost_base: i64,
    cast_ms: u32,
) -> Vec<Aura> {
    let fixed_cast_time = |row: &Aura| row.applied_at <= cast.began_at;
    let instant = rows
        .iter()
        .any(|row| makes_instant(row) && fixed_cast_time(row));
    rows.into_iter()
        .filter(|row| {
            row.proc_charges > 0
                && match row.eff_p0 {
                    SPELLMOD_OP_CASTING_TIME => {
                        fixed_cast_time(row)
                            && changes(row, i64::from(cast_ms))
                            && !(instant && row.eff_kind == A_SPELLMOD_FLAT)
                    }
                    SPELLMOD_OP_COST => {
                        cast.pays_cost
                            && hdr.attributes_ex & SPELL_ATTR_EX_USE_ALL_MANA == 0
                            && changes(row, cost_base)
                    }
                    SPELLMOD_OP_CRITICAL_CHANCE => cast.rolls_crit,
                    _ => true,
                }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEGAN_MICROS: i64 = 1_000_000;

    fn modifier(kind: u8, op: i32, amount: i32, charges: u8) -> Aura {
        Aura {
            id: 0,
            target_guid: 1,
            caster_guid: 1,
            spell_id: 1,
            slot: 0,
            level: 60,
            flags: 0,
            applied_at: Timestamp::from_micros_since_unix_epoch(BEGAN_MICROS),
            expires_at: Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind: kind,
            amount,
            eff_p0: op,
            eff_p0_kind: 0,
            eff_p1: 0,
            period_ms: 0,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros: 0,
            channel_target: 0,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: charges,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn weapon_crit_modifiers_are_read_after_miss_and_before_active_defenses() {
        use crate::combat::AttackOutcome::*;
        for outcome in [Miss, Resist, Evade, Immune] {
            assert!(!weapon_reads_crit(outcome, false));
        }
        for outcome in [Normal, Crit, Dodge, Parry, Block] {
            assert!(weapon_reads_crit(outcome, false));
            assert!(!weapon_reads_crit(outcome, true));
        }
    }

    #[test]
    fn a_signed_low_word_never_extends_into_the_high_mask() {
        let mut row = modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_COST, 5, 1);
        row.eff_p1 = i32::MIN;
        assert_eq!(row.modifier_mask(), 1 << 31);
        row.modifier_mask_high = 0x8000_0001;
        assert_eq!(row.modifier_mask(), 0x8000_0001_8000_0000);
    }

    fn spell(cost: u32, cast_time_ms: u32) -> Spell {
        Spell {
            cost,
            cast_time_ms,
            ..Spell::blank(1, "Modified fixture")
        }
    }

    fn cast() -> ModifiedCast {
        ModifiedCast {
            began_at: Timestamp::from_micros_since_unix_epoch(BEGAN_MICROS),
            pays_cost: true,
            rolls_crit: true,
        }
    }

    fn uses(rows: Vec<Aura>, hdr: &Spell, cast: ModifiedCast) -> usize {
        used_rows(rows, hdr, cast, i64::from(hdr.cost), hdr.cast_time_ms).len()
    }

    #[test]
    fn a_crit_chance_modifier_adds_its_flat_percent_then_scales_by_its_percent() {
        assert_eq!(crit_chance_under(4.5, (100, 0)), 104.5);
        assert_eq!(crit_chance_under(10.0, (5, 50)), 22.5);
        assert_eq!(crit_chance_under(0.0, (5, 50)), 5.0);
        assert_eq!(crit_chance_under(3.0, (-10, 0)), 0.0);
    }

    #[test]
    fn a_crit_chance_modifier_is_used_only_by_a_cast_whose_crit_roll_reads_it() {
        let cold_blood = || {
            vec![modifier(
                A_SPELLMOD_FLAT,
                SPELLMOD_OP_CRITICAL_CHANCE,
                100,
                1,
            )]
        };
        assert_eq!(uses(cold_blood(), &spell(0, 0), cast()), 1);
        let no_crit_roll = ModifiedCast {
            rolls_crit: false,
            ..cast()
        };
        assert_eq!(uses(cold_blood(), &spell(0, 0), no_crit_roll), 0);
    }

    #[test]
    fn a_spell_rolls_a_modified_crit_when_it_can_crit_with_a_damage_class_or_as_a_potion() {
        use crate::spell::{E_HEAL, E_TRIGGER};
        let of_class = |damage_class| Spell {
            damage_class,
            ..Spell::blank(1, "Crit fixture")
        };
        let effect = |kind| SpellEffect {
            kind,
            ..SpellEffect::blank(1, 0)
        };
        let heal = [effect(E_HEAL)];
        assert!(rolls_modified_crit(&of_class(DAMAGE_CLASS_MAGIC), &heal));
        assert!(rolls_modified_crit(&of_class(DAMAGE_CLASS_MELEE), &heal));
        assert!(!rolls_modified_crit(&of_class(0), &heal));
        let potion = Spell {
            family_name: SPELL_FAMILY_POTION,
            ..of_class(0)
        };
        assert!(rolls_modified_crit(&potion, &heal));
        let dummy = [effect(E_TRIGGER)];
        assert!(!rolls_modified_crit(&of_class(DAMAGE_CLASS_MAGIC), &dummy));
    }

    #[test]
    fn a_percent_cost_modifier_is_kept_by_a_free_spell_and_used_by_a_costly_one() {
        let clearcasting = || vec![modifier(A_SPELLMOD_PCT, SPELLMOD_OP_COST, -100, 1)];
        assert_eq!(uses(clearcasting(), &spell(0, 0), cast()), 0);
        assert_eq!(uses(clearcasting(), &spell(10, 0), cast()), 1);
        let item_cast = ModifiedCast {
            pays_cost: false,
            ..cast()
        };
        assert_eq!(uses(clearcasting(), &spell(10, 0), item_cast), 0);
    }

    #[test]
    fn draining_the_whole_pool_preserves_cost_modifier_charges() {
        let mut drain = spell(10, 0);
        drain.attributes_ex = SPELL_ATTR_EX_USE_ALL_MANA;
        let discount = vec![modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_COST, -5, 1)];
        assert_eq!(uses(discount, &drain, cast()), 0);
    }

    #[test]
    fn a_percent_cost_modifier_is_kept_when_a_school_flat_cost_leaves_a_zero_base() {
        let clearcasting = || vec![modifier(A_SPELLMOD_PCT, SPELLMOD_OP_COST, -100, 1)];
        // Insight's -500 takes a 500 cost to 0 and a 100 cost to -400.
        let used =
            |cost_base| used_rows(clearcasting(), &spell(500, 0), cast(), cost_base, 0).len();
        assert_eq!(used(0), 0);
        assert_eq!(used(-400), 1);
    }

    #[test]
    fn an_uncharged_modifier_is_never_used() {
        let talent = vec![modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_COST, -5, 0)];
        assert_eq!(uses(talent, &spell(10, 0), cast()), 0);
    }

    #[test]
    fn a_cast_time_modifier_gained_after_the_cast_began_is_kept() {
        let mut natures_grace = modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_CASTING_TIME, -500, 1);
        natures_grace.applied_at = Timestamp::from_micros_since_unix_epoch(BEGAN_MICROS + 1);
        assert_eq!(uses(vec![natures_grace], &spell(0, 2000), cast()), 0);
    }

    #[test]
    fn a_cast_time_modifier_is_kept_by_a_spell_without_a_cast_time() {
        let natures_grace = vec![modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_CASTING_TIME, -500, 1)];
        assert_eq!(uses(natures_grace, &spell(0, 0), cast()), 0);
    }

    #[test]
    fn an_instant_cast_modifier_is_kept_by_a_cast_of_ten_seconds() {
        let presence_of_mind = || vec![modifier(A_SPELLMOD_PCT, SPELLMOD_OP_CASTING_TIME, -100, 1)];
        assert_eq!(uses(presence_of_mind(), &spell(0, 10_000), cast()), 0);
        assert_eq!(uses(presence_of_mind(), &spell(0, 9_999), cast()), 1);
    }

    #[test]
    fn natures_grace_is_kept_by_a_cast_natures_swiftness_made_instant() {
        let rows = vec![
            modifier(A_SPELLMOD_PCT, SPELLMOD_OP_CASTING_TIME, -100, 1),
            Aura {
                spell_id: 2,
                ..modifier(A_SPELLMOD_FLAT, SPELLMOD_OP_CASTING_TIME, -500, 1)
            },
        ];
        let used = used_rows(rows, &spell(0, 2000), cast(), 0, 2000);
        assert_eq!(used.iter().map(|row| row.spell_id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn chain_modifiers_add_jumps_before_scaling_and_never_wrap() {
        assert_eq!(modified_jump_count(3, 1, 50), 6);
        assert_eq!(modified_jump_count(2, -3, 0), 0);
        assert_eq!(modified_jump_count(254, 2, 0), 255);
    }

    #[test]
    fn critical_damage_modifies_only_the_bonus_after_halving_magic_damage() {
        assert_eq!(critical_damage_under(101, 1, (0, 100)), 201);
        assert_eq!(critical_damage_under(101, 2, (1, 50)), 254);
        assert_eq!(critical_damage_under(101, 3, (0, 0)), 202);
        assert_eq!(critical_damage_under(1, 1, (1, 100)), 2);
    }

    #[test]
    fn chain_and_threat_modifiers_preserve_fractional_bases() {
        assert_eq!(modified_float(2.5, (1, 50)), 5.25);
        assert_eq!(modified_float(chain_factor(1064, 0), (0, 50)), 0.75);
        assert_eq!(chain_factor(1064, 1), 1.0);
        assert_eq!(chain_factor(421, 0), 0.7);
        assert_eq!(chain_factor(28883, 0), 2.0);
    }

    #[test]
    fn relic_modifiers_separate_attack_power_movement_and_haste() {
        use lyracore_shared::spell::taxonomy::*;
        assert_eq!(effect_operation(A_MOD_SPEED, SPEED_MOVE.into()), Some(12));
        for kind in [
            SPEED_SWING,
            SPEED_CAST,
            SPEED_RANGED_SWING,
            SPEED_EVERY_SWING,
            SPEED_AMMO_SWING,
        ] {
            assert_eq!(effect_operation(A_MOD_SPEED, kind.into()), Some(23));
        }
        assert_eq!(effect_operation(A_MOD_SPEED, SPEED_SWIM.into()), None);
        assert_eq!(
            effect_operation(A_MOD_COMBAT, COMBAT_ATTACK_POWER.into()),
            Some(3)
        );
        assert_eq!(effect_operation(A_MOD_COMBAT, COMBAT_CRIT.into()), None);
    }

    #[test]
    fn spell_cost_caps_rank_and_keeps_the_signed_level_difference() {
        let mut hdr = spell(10, 0);
        hdr.base_level = 8;
        hdr.cost_per_level = 3;
        hdr.cost_percentage = 12;
        hdr.max_level = 10;
        // 12% of 109 truncates to 13. Rank 49 counts as level 9.
        assert_eq!(base_cost(&hdr, 49, 109), 26);
        assert_eq!(base_cost(&hdr, 80, 109), 29);
        assert_eq!(base_cost(&hdr, 0, 109), -1);
        hdr.max_level = 0;
        assert_eq!(base_cost(&hdr, 80, 109), 47);
    }

    #[test]
    fn level_scaling_truncates_before_the_school_multiplier() {
        let mut hdr = spell(10, 0);
        hdr.spell_level = 2;
        assert_eq!(scaled_power_cost(&hdr, 4, 10, 0), 10);
        hdr.attributes = SPELL_ATTR_SCALES_WITH_CREATURE_LEVEL;
        assert_eq!(scaled_power_cost(&hdr, 4, 10, 0), 23);
        // A creature can cast above its level. Truncate 4.76 before doubling.
        assert_eq!(scaled_power_cost(&hdr, 1, 10, 0), 4);
        assert_eq!(scaled_power_cost(&hdr, 1, 10, 100), 8);
    }

    #[test]
    fn the_school_cost_multiplier_scales_the_cost_and_truncates() {
        assert_eq!(power_cost(250, 0), 250);
        // Lucifron's Curse 19703: +100%.
        assert_eq!(power_cost(250, 100), 500);
        // Shadow Cost Reduction 23553: -15%; 333 * 0.85 = 283.05.
        assert_eq!(power_cost(333, -15), 283);
        // Spirit of Redemption 27792: -100%.
        assert_eq!(power_cost(500, -100), 0);
    }

    #[test]
    fn a_school_flat_cost_below_the_base_leaves_the_spell_free() {
        // Insight 18820 takes 500 from a 100 cost before a +50 cost modifier adds to it.
        assert_eq!(power_cost(apply_signed_spell_mod(100 - 500, 50, 0), 0), 0);
        assert_eq!(power_cost(apply_signed_spell_mod(100 - 500, 0, 0), 100), 0);
    }
}
