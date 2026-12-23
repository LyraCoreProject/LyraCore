#[path = "spell_groups.rs"]
mod groups;
#[cfg(test)]
#[path = "spell_player_paths.rs"]
mod player_paths;

use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
#[path = "spell_aura_test_support.rs"]
mod aura_test_support;
#[cfg(test)]
#[path = "spell_aura_tests.rs"]
mod aura_tests;
#[cfg(test)]
#[path = "spell_shield_tests.rs"]
mod shield_tests;

#[cfg(test)]
use crate::spell_dbc::read_spells;
use crate::spell_dbc::Spell;
use anyhow::{ensure, Context, Result};
use lyracore_package_delta::ids::{CURATED_TRAINER_ID_CEIL, CURATED_TRAINER_ID_FLOOR};
use wow_dbc::vanilla_tables::spell_cast_times::{SpellCastTimes, SpellCastTimesKey};
use wow_dbc::vanilla_tables::spell_duration::{SpellDuration, SpellDurationKey};
use wow_dbc::vanilla_tables::spell_radius::{SpellRadius, SpellRadiusKey};
use wow_dbc::vanilla_tables::spell_range::{SpellRange, SpellRangeKey};
use wow_dbc::vanilla_tables::spell_shapeshift_form::SpellShapeshiftForm;
use wow_dbc::vanilla_tables::spell_visual::{SpellVisual, SpellVisualKey};
use wow_dbc::{DbcTable, Indexable};
use wow_world_base::vanilla::AuraMod;

use crate::dbc::{open_chain, read_table};
use crate::load::{Row, TableLoad};
use crate::spell_snapshot::{
    write_snapshot, AiMetadataRow, GameSpell, GameSpellEffect, ReagentRow, SpellRows, TrainerRow,
};
use lyracore_importer::spell_kind::{
    aura_mod_to_kind, correct_script_effect_kind, effect_kind_by_misc_value, equip_aura_supported,
    instant_effect_to_kind, is_enemy_charge, resistance_layer,
};
use lyracore_importer::spell_overrides::{self, DataScript, NamedSpell};
use std::path::Path;

use lyracore_shared::packing::power_type;
use lyracore_shared::spell::taxonomy::{
    harms_units, A_ABSORB, A_CONTROL, A_DAMAGE_SHIELD, A_FLAG, A_FORM_ENTRY_CHANCE,
    A_FORM_POWER_RETAINED, A_IMMUNITY, A_INERT, A_MANA_REGEN_INTERRUPT, A_MOD_COMBAT,
    A_MOD_DAMAGE_DONE_FLAT, A_MOD_DAMAGE_DONE_PCT, A_MOD_DAMAGE_TAKEN, A_MOD_DAMAGE_TAKEN_FLAT,
    A_MOD_HEALING, A_MOD_HEALING_TAKEN, A_MOD_HEALTH_POWER, A_MOD_HEALTH_REGEN,
    A_MOD_HEALTH_REGEN_PCT, A_MOD_POWER_COST_FLAT, A_MOD_POWER_COST_PCT, A_MOD_POWER_REGEN,
    A_MOD_POWER_REGEN_PCT, A_MOD_REGEN, A_MOD_RESISTANCE, A_MOD_SCHOOL_CRIT, A_MOD_SKILL,
    A_MOD_SPEED, A_MOD_STAT, A_MOD_STAT_PCT, A_MOUNTED, A_PERIODIC_DAMAGE, A_PERIODIC_ENERGIZE,
    A_PERIODIC_HEAL, A_PERIODIC_SELF_TRIGGER, A_PERIODIC_TRIGGER, A_PROC_DAMAGE, A_PROC_TRIGGER,
    A_SEAL, A_SELF_RESURRECT, A_SHAPESHIFT, A_SPELLMOD_FLAT, A_SPELLMOD_PCT, A_SPLIT_DAMAGE_FLAT,
    A_TRANSFORM, CAST_FLAG_AREA_AURA, CAST_FLAG_CHANNELED, CAST_FLAG_CHANNEL_TARGETS,
    CAST_FLAG_COMBO_FINISHER, CAST_FLAG_ITEM_TARGET, CAST_FLAG_JUDGEMENT_OF_COMMAND,
    CAST_FLAG_LEVEL_SKILL, CAST_FLAG_LOCKS_FORM, CAST_FLAG_NO_AURA_CANCEL, CAST_FLAG_PET_AREA_AURA,
    CAST_FLAG_RANGED_AUTO_REPEAT, CAST_FLAG_RIGHTEOUSNESS, CAST_FLAG_WEAPON_PROCS,
    COMBAT_ATTACK_POWER, COMBAT_ATTACK_POWER_PCT, COMBAT_BLOCK, COMBAT_CRIT, COMBAT_DODGE,
    COMBAT_HIT, COMBAT_PARRY, COMBAT_RANGED_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER_PCT,
    COMBAT_SPELL_CRIT, COMBAT_TEMPORARY_THREAT, COMBAT_THREAT, E_ADD_COMBO, E_ADD_EXTRA_ATTACKS,
    E_ADD_HONOR, E_BLINK, E_CAST_FRIEND_OR_FOE, E_CHARGE, E_CONVERT_RESOURCE, E_CREATE_ITEM,
    E_DAMAGE, E_DISMISS_PET, E_DISPEL, E_DISTRACT, E_DRAIN_HAPPINESS, E_DRAIN_MANA, E_DUEL,
    E_ENCHANT_HELD_ITEM, E_ENCHANT_ITEM, E_ENCHANT_ITEM_TEMPORARY, E_ENERGIZE, E_FEED_PET,
    E_FINISHER_DAMAGE, E_FISH, E_HEAL, E_HEAL_MAX_HEALTH, E_INEBRIATE, E_INTERRUPT, E_JUDGEMENT,
    E_KNOCK_BACK, E_LEARN_SPELL, E_NEXT_SWING, E_OPEN_LOCK, E_PERSISTENT_AREA, E_PICKPOCKET,
    E_PLACE_TRAP, E_POWER_BURN, E_QUEST_COMPLETE, E_RECALL_HOME, E_REPUTATION, E_RESURRECT,
    E_REVIVE_PET, E_SCRIPTED, E_SELF_RESURRECT, E_SEND_EVENT, E_SET_STANCE, E_SKILL,
    E_SUMMON_CRITTER, E_SUMMON_GUARDIANS, E_SUMMON_HOSTILE, E_SUMMON_OBJECT, E_SUMMON_PET,
    E_SUMMON_PLAYER, E_SUMMON_TOTEM, E_TAME_CREATURE, E_TAUNT, E_TELEPORT_UNITS, E_THREAT,
    E_TRIGGER, E_WEAPON_STRIKE, M_CHARM, M_FEAR, M_POLY, M_ROOT, M_STUN, PERIODIC_PERCENT_OF_MAX,
    P_COMBAT_FIELD, P_COMBAT_PERCENT, P_ENCHANT_ID, P_ENTRY, P_FLAG, P_FLAT_MANA, P_FORM,
    P_GAMEOBJECT_ENTRY, P_ITEM_ENTRY, P_MANA_SHIELD_MASK, P_MECHANIC, P_NONE, P_POWER_TYPE, P_RAW,
    P_SCHOOL_MASK, P_SKILL_LINE, P_SPEED_KIND, P_SPELLMOD_OP, P_SPELL_ID, P_STAT_ID,
    SPEED_AMMO_SWING, SPEED_EVERY_SWING, SPEED_MOUNTED, SPEED_MOUNTED_ALWAYS,
    SPEED_MOUNTED_NOT_STACK, SPEED_MOVE, SPEED_MOVE_ALWAYS, SPEED_MOVE_NOT_STACK,
    SPEED_RANGED_SWING, SPEED_SWIM, SPEED_SWING, SPELL_ATTR_PASSIVE, SPELL_ATTR_USES_RANGED_SLOT,
    SPELL_FAMILY_DRUID, SPELL_FAMILY_ROGUE, STAT_ALL, T_AREA_ALLY, T_AREA_ENEMY,
    T_AREA_ENEMY_AT_CASTER, T_AREA_NOT_HOSTILE, T_CASTER_PET, T_CHAIN_ALLY, T_CHAIN_ENEMY,
    T_CONE_ENEMY, T_GROUND_AREA, T_GROUND_AREA_AT_CASTER, T_GROUND_AREA_AT_TARGET_POSITION,
    T_PARTY_AREA, T_RAID_AREA, T_SCRIPTED, T_SELF, T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY,
    T_TARGET_GROUP_CLASS, T_TARGET_SUBGROUP,
};

use lyracore_shared::spell::taxonomy::{
    A_MOD_ATTACK_DAMAGE_TAKEN, A_REFLECT_SCHOOL, E_ADD_FARSIGHT, E_INSTAKILL, E_SANCTUARY,
    E_SUMMON_POSSESSED, SPELLMOD_OP_RESIST_MISS_CHANCE, T_GAMEOBJECT,
};

// AttributesEx1 bits 0x04 and 0x40 both mark a channeled spell.
pub(crate) const ATTR_EX1_CHANNELED_MASK: u32 = 0x0000_0044;
const ATTR_EX1_EXCLUDE_CASTER: u32 = 0x0008_0000;
const ATTR_EX1_IMMUNITY_TO_HOSTILE_AND_FRIENDLY: u32 = 0x0001_0000;
const ATTR_EX1_NO_AURA_ICON: u32 = 0x1000_0000;
// AttributesEx1 0x0010_0000 and 0x0040_0000 mark a finishing move.
const ATTR_EX1_FINISHER_MASK: u32 = 0x0050_0000;
const ATTR_EX2_AUTOREPEAT: u32 = 0x0000_0020;
// Attributes 0x04 and 0x400 both mark an on-next-swing spell.
const ATTR_ON_NEXT_SWING_MASK: u32 = 0x0000_0404;

const SCHOOL_MASK_PHYSICAL: u8 = 1;
const EFFECT_INSTAKILL: i32 = 1;
const EFFECT_SCHOOL_DAMAGE: i32 = 2;
const EFFECT_HEALTH_LEECH: i32 = 9;
const EFFECT_LEARN_SPELL: i32 = 36;
const EFFECT_NORMALIZED_WEAPON_DAMAGE: i32 = 121;
const EFFECT_WEAPON_PERCENT_DAMAGE: i32 = 31;
const WEAPON_DAMAGE_FULL_PCT: i32 = 100;
// vmangos adds this to the cast time of every ranged-slot spell that does not auto-repeat.
const RANGED_SLOT_CAST_MS: i32 = 500;

const ITEM_CLASS_WEAPON: u32 = 2;
const SPELL_RANGE_IDX_COMBAT: u32 = 2;

// SpellInternal::IsSpellWithDelayableEffects, before the importer collapses effects
// into shared kinds. A zero here also rules out the legacy crowd-control fallback.
fn effect_delay(s: &Spell, channelled: bool) -> u8 {
    let special = (s.family_name == 10 && s.icon_id == 242)
        || s.id == 18788
        || (s.family_name == 4 && s.family_flags & (1 << 29) != 0);
    let ordinary = !channelled
        && s.attributes & (ATTR_ON_NEXT_SWING_MASK | 2) == 0
        && s.effect
            .iter()
            .zip(s.effect_aura)
            .all(|(&effect, aura)| match effect {
                0 | 2 | 9 | 10 | 17 | 31 | 58 | 67 | 75 | 114 | 117 | 121 => true,
                6 => matches!(aura, 5 | 7 | 11 | 12 | 25 | 26 | 33 | 39 | 118),
                _ => false,
            });
    if !special && !ordinary {
        0
    } else if s.effect.contains(&117) {
        2
    } else {
        1
    }
}

fn triggers_weapon_procs(s: &Spell) -> bool {
    (s.equipment[0] == ITEM_CLASS_WEAPON && s.range == SPELL_RANGE_IDX_COMBAT)
        || s.custom_flags & lyracore_shared::spell_custom::TRIGGER_WEAPON_PROCS != 0
}

// vmangos RollMeleeOutcomeAgainst rolls the weapon skill only for combat range or a weapon spell.
fn rolls_with_level_skill(s: &Spell) -> bool {
    matches!(s.damage_class, 2 | 3)
        && s.equipment[0] != ITEM_CLASS_WEAPON
        && s.range != SPELL_RANGE_IDX_COMBAT
}

fn excludes_ascendance(s: &Spell) -> bool {
    // SpellInternal::IsAreaEffectTarget reads both implicit targets of all slots.
    s.effect[0] == 77
        || s.implicit_target_a
            .iter()
            .chain(&s.implicit_target_b)
            .any(|&t| {
                matches!(
                    t,
                    7 | 8 | 15 | 16 | 20 | 24 | 28 | 30 | 31 | 33 | 34 | 37 | 52 | 56 | 61
                )
            })
}

// vmangos d9173eca Spell.cpp CheckCast, CheckPetCast, CheckRange.
fn admission_flags(s: &Spell) -> u32 {
    use lyracore_shared::spell::taxonomy::admission::*;
    let a = s.implicit_target_a;
    let mut bits = PET_TARGETS_KNOWN
        | match s.range {
            1 => SELF_RANGE,
            2 => COMBAT_RANGE,
            _ => 0,
        };
    if a.iter().any(|t| matches!(t, 6 | 21 | 57 | 25 | 35 | 53)) {
        bits |= PET_NEEDS_UNIT;
    }
    if crate::spell_polarity::is_explicitly_selected_unit_target(a[0]) {
        bits |= PET_EXPLICIT;
    }
    if a.iter().any(|t| matches!(t, 25 | 24 | 22)) {
        bits |= PET_SKIP_ATTACK;
    }
    if a[1] == 6 {
        bits |= SELECT_ENEMY;
    }
    if s.family_name == 5 && s.icon_id == 16 {
        bits |= FIRE_SHIELD;
    }
    if s.family_name == 3 && s.family_flags == 0x40800 {
        bits |= ARCANE_MISSILES;
    }
    if matches!(s.family_name, 6 | 7 | 10 | 11)
        && (s.family_name == 6 && s.family_flags & 0x400001 != 0
            || s.family_name == 10 && s.family_flags & 0xc0000000 != 0
            || (0..3).any(|i| {
                matches!(s.effect[i], 10 | 67 | 38)
                    || is_aura_effect(s.effect[i]) && s.effect_aura[i] == 8
            }))
    {
        bits |= CORRUPTED_MIND;
    }
    // SpellEntry.h IsAreaEffectTarget, including area targets on side B.
    let area = |t: i32| {
        matches!(
            t,
            7 | 8 | 15 | 16 | 20 | 24 | 28 | 30 | 31 | 33 | 34 | 37 | 52 | 56 | 61
        )
    };
    for (i, target) in a.into_iter().enumerate() {
        // Spell.cpp:233-238,274-280,3034-3077. A dummy in any slot
        // can add a caster destination to an otherwise unit-only cast.
        if s.effect[i] == 3 && matches!(target, 0 | 18) && matches!(s.implicit_target_b[i], 0 | 18)
        {
            bits |= DUMMY_CASTER_DEST;
        }
        if !is_aura_effect(s.effect[i]) {
            continue;
        }
        match s.effect_aura[i] {
            127 => bits |= NEEDS_UNIT | RANGED_BONUS,
            64 => {
                bits |= MANA_LEECH;
                if !area(target) && !area(s.implicit_target_b[i]) {
                    bits |= NEEDS_UNIT;
                }
            }
            68 => {
                bits |= NEEDS_UNIT;
                if target == 25 && !(s.family_name == 6 && s.family_flags & (1 << 26) != 0) {
                    bits |= STALK_ENEMY;
                }
            }
            _ => {}
        }
    }
    bits
}

fn roll_cast_flags(spell: &Spell) -> u32 {
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_ALWAYS_HIT, CAST_FLAG_BINARY, CAST_FLAG_CANNOT_CRIT,
        CAST_FLAG_DISCOUNT_POWER_ON_MISS, CAST_FLAG_IGNORE_RESISTANCES, CAST_FLAG_MAGIC_HIT,
    };
    let binary = spell.damage_class == 1
        && spell.school != 0
        && (spell_overrides::BINARY_SPELLS.contains(&spell.id)
            || (0..3).any(|index| match spell.effect[index] {
                68 | 98 => true,
                6 => matches!(
                    AuraMod::from_int(spell.effect_aura[index]),
                    Ok(AuraMod::ModFear
                        | AuraMod::ModStun
                        | AuraMod::ModDamageTaken
                        | AuraMod::ModResistance
                        | AuraMod::ModPacify
                        | AuraMod::ModRoot
                        | AuraMod::ModSilence
                        | AuraMod::ModDecreaseSpeed
                        | AuraMod::ModDisarm)
                ),
                _ => false,
            }));
    (u32::from(binary) * CAST_FLAG_BINARY)
        | (u32::from(spell.damage_class == 1) * CAST_FLAG_MAGIC_HIT)
        | (u32::from(spell.attributes_ex2 & 0x2000_0000 != 0) * CAST_FLAG_CANNOT_CRIT)
        | (u32::from(spell.attributes_ex3 & 0x0004_0000 != 0) * CAST_FLAG_ALWAYS_HIT)
        | (u32::from(spell.attributes_ex4 & 1 != 0) * CAST_FLAG_IGNORE_RESISTANCES)
        | (u32::from(spell.attributes_ex1 & 0x0800_0000 != 0) * CAST_FLAG_DISCOUNT_POWER_ON_MISS)
}

// Overpower carries the finisher bit for its dodge window; passive talents are never cast.
fn is_combo_finisher(s: &Spell) -> bool {
    s.attributes_ex1 & ATTR_EX1_FINISHER_MASK != 0
        && s.attributes & SPELL_ATTR_PASSIVE == 0
        && matches!(s.family_name as u8, SPELL_FAMILY_DRUID | SPELL_FAMILY_ROGUE)
}

// A queued strike is one physical weapon swing plus flat damage; any other spell stays instant.
// A knock back, as on Cleave 20666, does not keep the strike from waiting for the next swing.
fn queues_on_next_swing(attributes: u32, school_mask: u8, kinds: &[u8]) -> bool {
    attributes & ATTR_ON_NEXT_SWING_MASK != 0
        && school_mask == SCHOOL_MASK_PHYSICAL
        && kinds.contains(&E_WEAPON_STRIKE)
        && kinds
            .iter()
            .all(|&kind| matches!(kind, E_WEAPON_STRIKE | E_SCRIPTED | E_KNOCK_BACK))
}

struct WeaponStrikeRow {
    effect_index: usize,
    base_points: i32,
    die_sides: i32,
    per_level: f32,
    percent: i32,
    has_percent: bool,
    normalized: bool,
}

// vmangos EffectWeaponDmg folds every weapon effect into one strike at the last of them.
fn weapon_strike_row(s: &Spell, resolved: &[(usize, ResolvedEffect)]) -> Option<WeaponStrikeRow> {
    let mut row: Option<WeaponStrikeRow> = None;
    for (i, effect) in resolved {
        let effect_id = s.effect[*i];
        if !is_weapon_damage_effect(effect_id, effect.kind) {
            continue;
        }
        let strike = row.get_or_insert(WeaponStrikeRow {
            effect_index: *i,
            base_points: 0,
            die_sides: 0,
            per_level: 0.0,
            percent: WEAPON_DAMAGE_FULL_PCT,
            has_percent: false,
            normalized: false,
        });
        strike.effect_index = *i;
        if effect_id == EFFECT_WEAPON_PERCENT_DAMAGE {
            strike.percent = effect.base_points;
            strike.has_percent = true;
        } else {
            strike.base_points += effect.base_points;
            strike.die_sides = strike.die_sides.max(effect.die_sides);
            strike.per_level += effect.per_level;
            strike.normalized |= effect_id == EFFECT_NORMALIZED_WEAPON_DAMAGE;
        }
    }
    row
}

fn is_weapon_damage_effect(effect_id: i32, kind: u8) -> bool {
    kind == E_WEAPON_STRIKE || (kind == E_DAMAGE && effect_id == EFFECT_WEAPON_PERCENT_DAMAGE)
}

fn ranged_slot_cast_time(cast_time_ms: i32, attributes: u32, auto_repeat: bool) -> u32 {
    // SpellEntry::GetCastTime adds the ranged delay before clamping to zero.
    // Row 18 has a negative base *and* minimum, so it remains instant.
    let adjusted = if attributes & SPELL_ATTR_USES_RANGED_SLOT != 0 && !auto_repeat {
        cast_time_ms.saturating_add(RANGED_SLOT_CAST_MS)
    } else {
        cast_time_ms
    };
    adjusted.max(0) as u32
}

const EFFECT_APPLY_AURA: i32 = 6;
const EFFECT_PERSISTENT_AREA_AURA: i32 = 27;
const EFFECT_APPLY_AREA_AURA_PARTY: i32 = 35;
const EFFECT_APPLY_AREA_AURA_PET: i32 = 119;

/// vmangos centres these Ground Areas on the cast's ground point or target, on the spell's
/// `spell_target_position`, or on the caster.
fn ground_area_target(target_a: i32) -> u8 {
    const ENEMY_AOE_AT_DEST_LOC: i32 = 16;
    const LOCATION_DATABASE: i32 = 17;
    const ENEMY_IN_CONE: i32 = 24;
    const ENEMY_AOE_AT_DYNOBJ_LOC: i32 = 28;
    match target_a {
        ENEMY_AOE_AT_DEST_LOC | ENEMY_IN_CONE | ENEMY_AOE_AT_DYNOBJ_LOC => T_GROUND_AREA,
        LOCATION_DATABASE => T_GROUND_AREA_AT_TARGET_POSITION,
        _ => T_GROUND_AREA_AT_CASTER,
    }
}

/// Enemy areas in vmangos `IsPositiveTarget`, in either implicit target slot.
fn aims_ground_area_at_enemies(target_a: i32, target_b: i32) -> bool {
    const ENEMY_AREA_TARGETS: [i32; 4] = [15, 16, 24, 28];
    ENEMY_AREA_TARGETS.contains(&target_a) || ENEMY_AREA_TARGETS.contains(&target_b)
}

fn is_aura_effect(effect_id: i32) -> bool {
    matches!(
        effect_id,
        EFFECT_APPLY_AURA
            | EFFECT_PERSISTENT_AREA_AURA
            | EFFECT_APPLY_AREA_AURA_PARTY
            | EFFECT_APPLY_AREA_AURA_PET
    )
}

// EffectBasePoints stores the nominal integer amount minus one.
fn dbc_flat_amount(raw: i32) -> i32 {
    raw + 1
}

// Poisons, lures and imbues leave the duration at zero, which vmangos would apply as one second.
// Older mangos gives a rogue poison its 1.12 tooltip's 30 minutes and anything else an hour.
fn unset_temporary_enchantment_seconds(family_name: u8) -> i32 {
    if family_name == SPELL_FAMILY_ROGUE {
        1800
    } else {
        3600
    }
}

fn proc_header_fields(flags: u32, chance: u32, charges: u32) -> (u32, u8, u8) {
    (flags, chance.min(255) as u8, charges.min(255) as u8)
}

// In `game_spell.aura_interrupt` bit order; read docs/schema.md#aura-interrupt-bits before a change.
const AURA_INTERRUPT_FLAGS: [u32; 16] = [
    0x2, 0x8, 0x8000, 0x2_0000, 0x8_0000, 0x10_0000, 0x20_0000, 0x400, 0x4, 0x1, 0x1000, 0x1_0000,
    0x20, 0x4_0000, 0x800, 0x2000,
];

fn aura_interrupt_bits(raw: u32) -> u16 {
    AURA_INTERRUPT_FLAGS
        .iter()
        .enumerate()
        .fold(0, |bits, (bit, flag)| {
            bits | (u16::from(raw & flag != 0) << bit)
        })
}

// A lesson shares the ability's name. Only the ability gets its combat overrides.
fn named_overrides(spell: &Spell) -> Option<&'static NamedSpell> {
    if spell.effect.contains(&EFFECT_LEARN_SPELL) {
        return None;
    }
    spell_overrides::named(&spell.name)
}

// The parent carries both the child heal's modifier mask and its coefficient.
fn collapsed_child<'a>(overrides: Option<&NamedSpell>, spells: &'a [Spell]) -> Option<&'a Spell> {
    overrides
        .and_then(|spell| spell.collapsed_child)
        .and_then(|child| spells.iter().find(|spell| spell.id == child))
}

fn is_channeled(attributes_ex1: u32, overrides: Option<&NamedSpell>) -> bool {
    attributes_ex1 & ATTR_EX1_CHANNELED_MASK != 0 || overrides.is_some_and(|spell| spell.channeled)
}

fn excludes_eventai_caster(attributes_ex1: u32) -> bool {
    attributes_ex1 & ATTR_EX1_EXCLUDE_CASTER != 0
}

fn is_ranged_auto_repeat(attributes_ex2: u32, overrides: Option<&NamedSpell>) -> bool {
    attributes_ex2 & ATTR_EX2_AUTOREPEAT != 0
        || overrides.is_some_and(|spell| spell.ranged_auto_repeat)
}

fn blank_effect(spell_id: u32, effect_index: u8) -> GameSpellEffect {
    GameSpellEffect {
        spell_id,
        effect_index,
        kind: 0,
        base_points: 0,
        die_sides: 0,
        per_level: 0.0,
        period_ms: 0,
        target: T_SELF,
        radius_yd: 0.0,
        chain_targets: 0,
        trigger_spell: 0,
        effect_mechanic: 0,
        p0: 0,
        p0_kind: P_NONE,
        p1: 0,
        script_id: 0,
        enters_combat: false,
        points_per_combo: 0.0,
        bonus_coefficient: -1.0,
        equip_supported: false,
        modifier_mask_high: 0,
    }
}

/// vmangos `SpellEntry::CalculateSimpleValue`: the spell a Judgement of Command dummy casts.
fn base_points_spell(s: &Spell, i: usize, kind: u8) -> Option<u32> {
    (kind == E_TRIGGER && i == 0 && s.data_script == Some(DataScript::CastsBasePointsSpell))
        .then(|| s.effect_base_points[i].saturating_add(s.effect_base_dice[i] as i32))
        .and_then(|spell| u32::try_from(spell).ok())
}

const MANA_SHIELD_AURA: u32 = 97;

// Store EffectMultipleValue in hundredths: 0.5 becomes 50. A Mana Shield keeps its mana cost per
// absorbed point this way in p1; docs/schema.md#absorb-auras.
fn power_burn_ratio_bp(multiple: f32) -> i32 {
    (multiple * 100.0).round() as i32
}

// SPELL_AURA_PERIODIC_LEECH heals the caster for the damage times this; vmangos treats zero or less as 1.
fn leech_multiple_hundredths(multiple: f32) -> i32 {
    if multiple > 0.0 {
        ((multiple * 100.0).round() as i32).max(1)
    } else {
        100
    }
}

// Consume's leech: the Aura holder casts it with damage the Aura supplies.
const CONSUME_LEECH: u32 = 25373;

// `p1` of an `E_DAMAGE` row from SPELL_EFFECT_HEALTH_LEECH: vmangos `EffectHealthLeech` heals the
// caster by the damage times this multiple, in hundredths. Unlike the Aura, zero heals nothing.
fn health_leech_hundredths(multiple: f32) -> i32 {
    ((multiple * 100.0).round() as i32).max(0)
}

fn soulstone_option_spell(aura_spell_id: u32) -> Option<i32> {
    spell_overrides::SOULSTONE_OPTIONS
        .iter()
        .find(|(aura, _)| *aura == aura_spell_id)
        .map(|(_, option)| *option)
}

// Aura 43 takes its school from the proc spell header, not effect misc.
fn proc_damage_school_p0(kind: u8, p0: i32, p0_kind: u8, school_mask: u8) -> (i32, u8) {
    if kind == A_PROC_DAMAGE {
        (school_mask as i32, P_SCHOOL_MASK)
    } else {
        (p0, p0_kind)
    }
}

fn resolve_aura_params(kind: u8, aura: AuraMod, misc: u32) -> (i32, u8) {
    use AuraMod::*;
    match kind {
        A_MOD_HEALTH_POWER if matches!(aura, ModIncreaseEnergy | ModIncreaseEnergyPercent) => {
            (misc as i32, P_POWER_TYPE)
        }
        A_MOD_SKILL => (misc as i32, P_SKILL_LINE),
        A_MOD_STAT | A_MOD_STAT_PCT => {
            let p0 = if misc == u32::MAX {
                i32::from(STAT_ALL)
            } else {
                (misc & 0xFF) as i32
            };
            (p0, P_STAT_ID)
        }
        // SpellModOp, including 0 for damage and 10 for cast time.
        A_SPELLMOD_FLAT | A_SPELLMOD_PCT => (misc as i32, P_SPELLMOD_OP),
        A_MOD_DAMAGE_DONE_FLAT
        | A_MOD_DAMAGE_TAKEN_FLAT
        | A_MOD_SCHOOL_CRIT
        | A_MOD_DAMAGE_DONE_PCT
        | A_MOD_HEALING_TAKEN
        | A_MOD_POWER_COST_FLAT
        | A_MOD_POWER_COST_PCT
        | A_MOD_RESISTANCE
        | A_REFLECT_SCHOOL
        | A_SPLIT_DAMAGE_FLAT
        | A_MOD_HEALING => ((misc & 0x7F) as i32, P_SCHOOL_MASK),
        A_MOD_DAMAGE_TAKEN => ((misc & 0x7F) as i32, P_SCHOOL_MASK),
        A_MOD_ATTACK_DAMAGE_TAKEN => (
            i32::from(matches!(
                aura,
                ModRangedDamageTaken | ModRangedDamageTakenPct
            )),
            P_RAW,
        ),
        A_ABSORB => match aura {
            ManaShield => ((misc & 0x7F) as i32, P_MANA_SHIELD_MASK),
            _ => ((misc & 0x7F) as i32, P_SCHOOL_MASK),
        },
        A_MOD_COMBAT => {
            let field = match aura {
                ModCritPercent => i32::from(COMBAT_CRIT),
                ModSpellCritChance => i32::from(COMBAT_SPELL_CRIT),
                ModRangedAttackPower => i32::from(COMBAT_RANGED_ATTACK_POWER),
                ModAttackPowerPct => i32::from(COMBAT_ATTACK_POWER_PCT),
                ModRangedAttackPowerPct => i32::from(COMBAT_RANGED_ATTACK_POWER_PCT),
                ModHitChance => i32::from(COMBAT_HIT),
                ModParryPercent => i32::from(COMBAT_PARRY),
                ModDodgePercent => i32::from(COMBAT_DODGE),
                ModBlockPercent => i32::from(COMBAT_BLOCK),
                ModTotalThreat => i32::from(COMBAT_TEMPORARY_THREAT),
                ModThreat => i32::from(COMBAT_THREAT),
                _ => i32::from(COMBAT_ATTACK_POWER),
            };
            let parameter = if matches!(
                aura,
                ModCritPercent
                    | ModSpellCritChance
                    | ModHitChance
                    | ModParryPercent
                    | ModDodgePercent
                    | ModBlockPercent
            ) {
                P_COMBAT_PERCENT
            } else {
                P_COMBAT_FIELD
            };
            (field, parameter)
        }
        A_MOD_SPEED => {
            let kind_v = match aura {
                ModMeleeHaste => i32::from(SPEED_SWING),
                ModRangedHaste => i32::from(SPEED_RANGED_SWING),
                ModRangedAmmoHaste => i32::from(SPEED_AMMO_SWING),
                ModAttackspeed => i32::from(SPEED_EVERY_SWING),
                ModCastingSpeedNotStack => 2,
                ModIncreaseSwimSpeed => i32::from(SPEED_SWIM),
                ModSpeedAlways => i32::from(SPEED_MOVE_ALWAYS),
                ModSpeedNotStack => i32::from(SPEED_MOVE_NOT_STACK),
                ModIncreaseMountedSpeed => i32::from(SPEED_MOUNTED),
                ModMountedSpeedAlways => i32::from(SPEED_MOUNTED_ALWAYS),
                ModMountedSpeedNotStack => i32::from(SPEED_MOUNTED_NOT_STACK),
                _ => i32::from(SPEED_MOVE),
            };
            (kind_v, P_SPEED_KIND)
        }
        A_MOUNTED | A_TRANSFORM => (misc as i32, P_ENTRY),
        A_SHAPESHIFT => (misc as i32, P_FORM),
        A_FORM_POWER_RETAINED => (i32::from(power_type::RAGE), P_POWER_TYPE),
        A_PERIODIC_ENERGIZE | A_MOD_POWER_REGEN | A_MOD_POWER_REGEN_PCT => {
            ((misc & 0xFF) as i32, P_POWER_TYPE)
        }
        A_CONTROL => {
            let mech = match aura {
                ModStun => M_STUN,
                ModRoot => M_ROOT,
                ModFear => M_FEAR,
                ModCharm | ModPossess | ModPossessPet | AoeCharm => M_CHARM,
                _ => M_POLY,
            };
            (mech, P_MECHANIC)
        }
        A_IMMUNITY => match aura {
            SchoolImmunity | DamageImmunity => ((misc & 0x7F) as i32, P_SCHOOL_MASK),
            MechanicImmunity | MechanicImmunityMask => (misc as i32, P_MECHANIC),
            _ => (misc as i32, P_RAW),
        },
        A_FLAG if aura == ModTargetResistance => (misc as i32, P_SCHOOL_MASK),
        // Creature and family masks, faction and class script IDs need the full field.
        A_FLAG
            if matches!(
                aura,
                ModFactionReputationGain
                    | AddTargetTrigger
                    | OverrideClassScripts
                    | ModFlatSpellDamageVersus
                    | ModMeleeAttackPowerVersus
                    | ModRangedAttackPowerVersus
                    | ModDamageDoneCreature
                    | ModDamageDoneVersus
            ) =>
        {
            (misc as i32, P_RAW)
        }
        A_FLAG => ((misc & 0xFF) as i32, P_FLAG),
        E_TRIGGER => (0, P_RAW), // Trigger spell ids live in trigger_spell, outside p0.
        A_PROC_TRIGGER => (0, P_RAW),
        A_PROC_DAMAGE => (0, P_NONE),
        E_SCRIPTED => (0, P_RAW),
        _ => (0, P_NONE),
    }
}

fn is_reducing_modifier_aura(effect_id: i32, aura: AuraMod, base_points: i32) -> bool {
    is_aura_effect(effect_id)
        && base_points.saturating_add(1) < 0
        && (matches!(
            aura,
            AuraMod::ModDamageDone | AuraMod::ModSkill | AuraMod::ModHealingPct
        ) || matches!(
            aura_mod_to_kind(aura),
            A_MOD_STAT
                | A_MOD_RESISTANCE
                | A_MOD_COMBAT
                | A_MOD_HEALING
                | A_MOD_SCHOOL_CRIT
                | A_MOD_DAMAGE_DONE_PCT
        ))
}

fn resolve_instant_params(kind: u8, misc: u32, item_type: i32) -> (i32, u8) {
    match kind {
        E_ENERGIZE => ((misc & 0xFF) as i32, P_POWER_TYPE),
        E_DISPEL => (misc as i32, P_SCHOOL_MASK),
        E_CREATE_ITEM => (item_type, P_ITEM_ENTRY),
        E_SUMMON_PET | E_SUMMON_CRITTER | E_SUMMON_GUARDIANS | E_SUMMON_TOTEM
        | E_SUMMON_POSSESSED | E_SUMMON_HOSTILE => (misc as i32, P_ENTRY),
        E_DUEL | E_SUMMON_OBJECT | E_PLACE_TRAP => (misc as i32, P_GAMEOBJECT_ENTRY),
        E_SELF_RESURRECT => (misc as i32, P_FLAT_MANA),
        E_ENCHANT_HELD_ITEM | E_ENCHANT_ITEM | E_ENCHANT_ITEM_TEMPORARY => {
            (misc as i32, P_ENCHANT_ID)
        }
        lyracore_shared::spell::taxonomy::E_DISMOUNT
        | E_SEND_EVENT
        | E_KNOCK_BACK
        | E_QUEST_COMPLETE
        | E_REPUTATION => (misc as i32, P_RAW),
        // The LockType.dbc id of the locks it opens.
        E_OPEN_LOCK => (misc as i32, P_RAW),
        E_SKILL => (misc as i32, P_SKILL_LINE),
        _ => (0, P_NONE),
    }
}

fn resolve_target(target: i32, is_negative: bool) -> u8 {
    match target {
        0 => T_SCRIPTED,
        1 => T_SELF,
        TARGET_UNIT_CASTER_PET => T_CASTER_PET,
        6 => T_TARGET_ENEMY,
        23 => T_GAMEOBJECT,
        21 | 35 | 57 => T_TARGET_ALLY,
        37 => T_TARGET_SUBGROUP,
        45 => T_CHAIN_ALLY,
        61 => T_TARGET_GROUP_CLASS,
        25 => {
            if is_negative {
                T_TARGET_ENEMY
            } else {
                T_TARGET_ALLY
            }
        }
        15 | 16 | 28 => T_AREA_ENEMY,
        24 | 54 => T_CONE_ENEMY,
        36 => T_AREA_ENEMY_AT_CASTER,
        20 | 33 | 34 => T_PARTY_AREA,
        56 => T_RAID_AREA,
        29 | 31 => T_AREA_ALLY,
        30 => T_AREA_NOT_HOSTILE,
        7 | 8 => {
            if is_negative {
                T_AREA_ENEMY
            } else {
                T_AREA_NOT_HOSTILE
            }
        }
        _ => T_SCRIPTED,
    }
}

const TARGET_UNIT_CASTER_PET: i32 = 5;
const TARGET_UNIT_ENEMY: i32 = 6;

/// vmangos `SetTargetMap`: target 6 with an `EffectChainTarget` above 1 jumps to more enemies.
fn unit_selection_target(selection: i32, chain_targets: u32, is_negative: bool) -> u8 {
    if selection == TARGET_UNIT_ENEMY && chain_targets > 1 {
        T_CHAIN_ENEMY
    } else {
        resolve_target(selection, is_negative)
    }
}

fn teaches_caster_pet(effect_id: i32, target_a: i32) -> bool {
    effect_id == EFFECT_LEARN_SPELL && target_a == TARGET_UNIT_CASTER_PET
}

const LOCATION_TARGET_CODES: [i32; 19] = [
    9, 10, 17, 18, 22, 32, 39, 41, 42, 43, 44, 46, 47, 48, 49, 50, 53, 55, 63,
];

fn unit_selection_from_pair(target_a: i32, target_b: i32) -> i32 {
    if (target_a == 0 || LOCATION_TARGET_CODES.contains(&target_a)) && target_b != 0 {
        target_b
    } else {
        target_a
    }
}

const TARGET_FLAG_UNIT: u32 = 0x0002;
const TARGET_FLAG_UNIT_ENEMY: u32 = 0x0080;
const TARGET_FLAG_UNIT_ALLY: u32 = 0x0100;
const TARGET_FLAG_CORPSE_ENEMY: u32 = 0x0200;
const TARGET_FLAG_UNIT_DEAD: u32 = 0x0400;
const TARGET_FLAG_CORPSE_ALLY: u32 = 0x8000;

fn polarity_target(is_negative: bool) -> u8 {
    if is_negative {
        T_TARGET_ENEMY
    } else {
        T_TARGET_ALLY
    }
}

fn compatible_header_target(effect_id: i32, kind: u8, flags: u32, is_negative: bool) -> Option<u8> {
    if kind == E_SCRIPTED {
        return None;
    }
    let accepted = match effect_id {
        1 | 2 | 5 | 6 | 8 | 9 | 10 | 11 | 16 | 17 | 19 | 24 | 29 | 30 | 31 | 34 | 36 | 38 | 40
        | 43 | 45 | 46 | 47 | 55 | 57 | 58 | 61 | 62 | 63 | 67 | 68 | 69 | 70 | 71 | 75 | 79
        | 80 | 82 | 83 | 85 | 92 | 95 | 96 | 98 | 100 | 102 | 103 | 108 | 111 | 114 | 115 | 117
        | 120 | 121 | 123 | 124 | 125 | 126 => {
            flags
                & (TARGET_FLAG_UNIT
                    | TARGET_FLAG_UNIT_ENEMY
                    | TARGET_FLAG_UNIT_ALLY
                    | TARGET_FLAG_UNIT_DEAD)
        }
        18 | 113 | 116 => flags & (TARGET_FLAG_CORPSE_ENEMY | TARGET_FLAG_CORPSE_ALLY),
        _ => 0,
    };
    let enemy = accepted & (TARGET_FLAG_UNIT_ENEMY | TARGET_FLAG_CORPSE_ENEMY) != 0;
    let ally = accepted & (TARGET_FLAG_UNIT_ALLY | TARGET_FLAG_CORPSE_ALLY) != 0;
    match (enemy, ally) {
        (true, false) => Some(T_TARGET_ENEMY),
        (false, true) => Some(T_TARGET_ALLY),
        (true, true) => Some(T_TARGET_ANY),
        (false, false) if accepted != 0 => Some(polarity_target(is_negative)),
        (false, false) => None,
    }
}

fn supported_effect_default(effect_id: i32, kind: u8, is_negative: bool) -> u8 {
    if kind == E_SCRIPTED {
        return T_SCRIPTED;
    }
    let default = match effect_id {
        2 => 6,
        6 | 34 | 46 | 47 | 61 | 79 => 1,
        11 | 18 | 24 | 36 | 44 | 45 | 85 | 116 | 118 | 123 => 25,
        28 | 50 => 18,
        57 => 5,
        35 | 119 => return T_SELF,
        _ => 0,
    };
    resolve_target(default, is_negative)
}

#[derive(Default)]
pub(crate) struct Coverage {
    spells: usize,
    effects: usize,
    real: usize,
    scripted: usize,
    by_kind: BTreeMap<u8, usize>,
    unmapped_aura: BTreeMap<String, usize>,
    unmapped_effect: BTreeMap<i32, usize>,
}

#[cfg(test)]
fn build_spell_rows(
    data_dir: &Path,
    only: &[u32],
    trainers: &[(u32, Vec<u32>)],
) -> Result<(SpellRows, Coverage, Vec<String>)> {
    let path = std::env::var("LYRACORE_VMANGOS_SQLITE").context("set LYRACORE_VMANGOS_SQLITE")?;
    let source = crate::world_source::WorldSource::open(Path::new(&path))?;
    let (spells, _) = crate::vmangos_spell::read(&source)?;
    derive_spell_rows(&open_spell_tables(data_dir, spells)?, only, trainers)
}

pub(crate) fn derive_spell_rows(
    dbc: &SpellTables,
    only: &[u32],
    trainers: &[(u32, Vec<u32>)],
) -> Result<(SpellRows, Coverage, Vec<String>)> {
    let allow: std::collections::HashSet<u32> = only.iter().copied().collect();
    let mut acc = SpellAccumulator::default();

    for s in &dbc.spells {
        let spell_id = s.id;
        if spell_id == 0 {
            continue;
        }
        if !allow.is_empty() && !allow.contains(&spell_id) {
            continue;
        }

        if s.totem != [0, 0] {
            acc.tools.push((spell_id, s.totem));
        }
        for (slot, (&item, &count)) in s.reagent.iter().zip(s.reagent_count.iter()).enumerate() {
            if item <= 0 || count == 0 {
                continue;
            }
            let id = ((spell_id as u64) << 3) | slot as u64;
            acc.reagent_rows.push(ReagentRow {
                id,
                spell_id,
                item_entry: item as u32,
                count,
            });
        }

        let header = push_spell_header_row(s, dbc, &allow, &mut acc);
        push_spell_effect_rows(s, &header, dbc, &allow, &mut acc);
    }

    let trainer_rows = trainer_offering_rows(trainers, &acc.spell_levels, &acc.wrapper_to_rank)?;

    Ok((
        SpellRows {
            headers: acc.spell_rows,
            effects: acc.effect_rows,
            fishing: fishing_marker_rows(),
            tools: acc.tools,
            reagents: acc.reagent_rows,
            eventai_metadata: acc.eventai_metadata_rows,
            follow_ups: acc.follow_up_rows,
            area_modes: acc.area_modes,
            trainers: trainer_rows,
            forms: crate::spell_form::form_rows(&dbc.shapeshift_forms),
        },
        acc.cov,
        acc.samples,
    ))
}

pub(crate) struct SpellCatalogue {
    pub(crate) ids: std::collections::HashSet<u64>,
    pub(crate) proc_effects: std::collections::HashMap<u32, Vec<usize>>,
}

pub(crate) fn source_catalogue(source: &impl crate::dump::TableRows) -> Result<SpellCatalogue> {
    let columns = [
        "entry",
        "effect1",
        "effect2",
        "effect3",
        "effectApplyAuraName1",
        "effectApplyAuraName2",
        "effectApplyAuraName3",
    ];
    let rows = source.columns("spell_template", &columns)?;
    let spells = rows
        .iter()
        .map(|row| {
            Ok(Spell {
                id: row.number("entry")?,
                effect: [
                    row.number("effect1")?,
                    row.number("effect2")?,
                    row.number("effect3")?,
                ],
                effect_aura: [
                    row.number("effectApplyAuraName1")?,
                    row.number("effectApplyAuraName2")?,
                    row.number("effectApplyAuraName3")?,
                ],
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(catalogue(&spells))
}

fn catalogue(spells: &[Spell]) -> SpellCatalogue {
    let ids = spells.iter().map(|spell| u64::from(spell.id)).collect();
    let proc_effects = spells
        .iter()
        .map(|spell| {
            let effects = (0..3)
                .filter(|&index| {
                    is_aura_effect(spell.effect[index])
                        && matches!(
                            AuraMod::from_int(spell.effect_aura[index]),
                            Ok(AuraMod::ProcTriggerSpell | AuraMod::ProcTriggerDamage)
                        )
                })
                .collect();
            (spell.id, effects)
        })
        .collect();
    SpellCatalogue { ids, proc_effects }
}

pub(crate) struct SpellTables {
    pub(crate) spells: Vec<Spell>,
    pub(crate) shapeshift_forms: Vec<crate::spell_form::ShapeshiftFormEntry>,
    pub(crate) cast_times: SpellCastTimes,
    pub(crate) ranges: SpellRange,
    pub(crate) durations: SpellDuration,
    pub(crate) radii: SpellRadius,
    pub(crate) visuals: SpellVisual,
}

fn open_spell_tables(data_dir: &Path, spells: Vec<Spell>) -> Result<SpellTables> {
    let mut chain = open_chain(data_dir)?;
    eprintln!("spells: opened MPQ chain from {}", data_dir.display());

    let cast_times: SpellCastTimes = read_table(&mut chain)?;
    let ranges: SpellRange = read_table(&mut chain)?;
    let durations: SpellDuration = read_table(&mut chain)?;
    let radii: SpellRadius = read_table(&mut chain)?;
    let visuals: SpellVisual = read_table(&mut chain)?;
    let shapeshift_forms: SpellShapeshiftForm = read_table(&mut chain)?;
    eprintln!(
        "spells: parsed Spell({}) + SpellCastTimes({}) + SpellRange({}) + SpellDuration({}) + SpellRadius({}) + SpellVisual({})",
        spells.len(),
        cast_times.rows().len(),
        ranges.rows().len(),
        durations.rows().len(),
        radii.rows().len(),
        visuals.rows().len(),
    );

    Ok(SpellTables {
        spells,
        shapeshift_forms: shapeshift_forms
            .rows()
            .iter()
            .map(|row| crate::spell_form::ShapeshiftFormEntry {
                id: row.id.id,
                name: row.name.en_gb.clone(),
                flags: row.flags,
                creature_type: u8::try_from(row.creature_type).unwrap_or(0),
            })
            .collect(),
        cast_times,
        ranges,
        durations,
        radii,
        visuals,
    })
}

#[derive(Default)]
struct SpellAccumulator {
    cov: Coverage,
    spell_rows: Vec<GameSpell>,
    effect_rows: Vec<GameSpellEffect>,
    tools: Vec<(u32, [u32; 2])>,
    reagent_rows: Vec<ReagentRow>,
    eventai_metadata_rows: Vec<AiMetadataRow>,
    follow_up_rows: Vec<(u32, u32)>,
    area_modes: Vec<(u32, u8, u8)>,
    samples: Vec<String>,
    spell_levels: BTreeMap<u32, u8>,
    wrapper_to_rank: BTreeMap<u32, u32>,
}

struct SpellHeader {
    name: String,
    overrides: Option<&'static NamedSpell>,
    school_mask: u8,
    is_negative: bool,
    channeled: bool,
    duration_ms: u32,
}

struct ResolvedEffect {
    kind: u8,
    p0: i32,
    p0_kind: u8,
    base_points: i32,
    die_sides: i32,
    per_level: f32,
    period_ms: u32,
}

#[expect(
    clippy::too_many_lines,
    reason = "The header projection follows the spell column order"
)]
fn push_spell_header_row(
    s: &Spell,
    dbc: &SpellTables,
    allow: &std::collections::HashSet<u32>,
    acc: &mut SpellAccumulator,
) -> SpellHeader {
    let SpellAccumulator {
        cov,
        spell_rows,
        eventai_metadata_rows,
        follow_up_rows,
        samples,
        spell_levels,
        ..
    } = acc;
    let spell_id = s.id;
    let name = s.name.clone();
    let overrides = named_overrides(s);
    let power_type = s.power_type as u8;
    let cost = s.mana_cost;
    let auto_repeat = is_ranged_auto_repeat(s.attributes_ex2, overrides);
    let cast_time = dbc
        .cast_times
        .get(SpellCastTimesKey::new(s.casting_time_index));
    let cast_time_ms = cast_time.map_or(0, |r| {
        ranged_slot_cast_time(r.base, s.attributes, auto_repeat)
    });
    let cast_time_per_level_ms = cast_time.map_or(0, |r| r.per_level_increase);
    let min_cast_time_ms = cast_time.map_or(0, |r| {
        ranged_slot_cast_time(r.minimum, s.attributes, auto_repeat)
    });
    // Either spell or category recovery can carry the real cooldown.
    let cooldown_ms = s.recovery_time.max(s.category_recovery_time);
    let (min_range_yd, range_yd) = dbc
        .ranges
        .get(SpellRangeKey::new(s.range))
        .map(|r| (r.range_min.max(0.0), r.range_max.max(0.0) as u32))
        .unwrap_or_default();
    // DBC duration -1 means infinite; u32::MAX preserves that sentinel.
    let duration_row = dbc.durations.get(SpellDurationKey::new(s.duration));
    let duration_ms = duration_row
        .map(|r| dbc_duration_ms(r.duration))
        .unwrap_or(0);
    let max_duration_ms = duration_row
        .map(|r| dbc_duration_ms(r.max_duration))
        .unwrap_or(0);
    // Spell.dbc school is a Resistances.dbc index, not a mask.
    let school_mask = 1u8 << (s.school.min(6) as u8);
    let dispel_type = s.dispel_type as u8;
    let mechanic = s.mechanic as u8;
    let real_stack = s.stack_amount;
    let max_stacks = if real_stack <= 1 {
        0u8
    } else {
        real_stack.min(255) as u8
    };
    let aura_interrupt = aura_interrupt_bits(s.aura_interrupt_flags);
    let attributes = s.attributes;
    let gcd_ms = s.start_recovery_time;
    let channeled = is_channeled(s.attributes_ex1, overrides);
    if let Some(follow_up) = s.follow_up_spell {
        follow_up_rows.push((spell_id, follow_up));
    }
    let exclude_caster = excludes_eventai_caster(s.attributes_ex1);
    let effect_delay = effect_delay(s, channeled);
    let later_source = (1..3).any(|i| {
        s.effect[i] != 0
            && s.implicit_target_a[i] == 22
            && !matches!(s.implicit_target_b[i], 32 | 41..=44 | 47..=50)
    });
    if exclude_caster || s.effect_aura != [0; 3] || effect_delay != 0 || later_source {
        let [aura_1, aura_2, aura_3] = s.effect_aura;
        eventai_metadata_rows.push(AiMetadataRow {
            spell_id,
            exclude_caster,
            aura_1,
            aura_2,
            aura_3,
            effect_delay,
            later_source,
        });
    }
    let mut cast_flags = overrides.map_or(0, |spell| spell.cast_flags);
    if excludes_ascendance(s) {
        cast_flags |= lyracore_shared::spell::taxonomy::CAST_FLAG_EXCLUDES_ASCENDANCE;
    }
    if channeled {
        cast_flags |= CAST_FLAG_CHANNELED;
        // Spell::SendChannelStart requires IS_CHANNELED specifically. vmangos d9173eca
        // SpellVisualEntry::channelKit is column 5, named state_done_kit by wow_dbc.
        if s.attributes_ex1 & 0x04 != 0
            && dbc
                .visuals
                .get(SpellVisualKey::new(s.visual_id))
                .is_some_and(|visual| visual.state_done_kit.id != 0)
        {
            cast_flags |= CAST_FLAG_CHANNEL_TARGETS;
        }
    }
    if auto_repeat {
        cast_flags |= CAST_FLAG_RANGED_AUTO_REPEAT;
    }
    if is_combo_finisher(s) {
        cast_flags |= CAST_FLAG_COMBO_FINISHER;
    }
    if triggers_weapon_procs(s) {
        cast_flags |= CAST_FLAG_WEAPON_PROCS;
    }
    if rolls_with_level_skill(s) {
        cast_flags |= CAST_FLAG_LEVEL_SKILL;
    }
    cast_flags |= roll_cast_flags(s);
    // Spell::ShouldRemoveStealthAuras checks the icon even on spells with another name.
    cast_flags |= match s.icon_id {
        103 | 250 | 252 => lyracore_shared::spell::taxonomy::CAST_FLAG_STEALTH_SAFE,
        249 => lyracore_shared::spell::taxonomy::CAST_FLAG_SAP_ICON,
        _ => 0,
    };
    const MECHANIC_SNARE: u32 = 11;
    if s.icon_id == 15
        && s.dispel_type == 0
        && s.mechanic != MECHANIC_SNARE
        && !s.effect_mechanic.contains(&MECHANIC_SNARE)
    {
        cast_flags |= lyracore_shared::spell::taxonomy::CAST_FLAG_DAZE_SLOW;
    }
    if s.icon_id == 153 || s.effect.contains(&EFFECT_INSTAKILL) {
        cast_flags |= lyracore_shared::spell::taxonomy::CAST_FLAG_PET_COMBAT_BUFF;
    }
    if s.family_name == 10 && s.family_flags & 0x0800_0000 != 0 && s.icon_id == 25 {
        cast_flags |= CAST_FLAG_RIGHTEOUSNESS;
    }
    if s.data_script == Some(DataScript::JudgementOfCommandDamage) {
        cast_flags |= CAST_FLAG_JUDGEMENT_OF_COMMAND;
    }
    if s.targets & 0x10 != 0 {
        cast_flags |= CAST_FLAG_ITEM_TARGET;
    }
    cast_flags |= crate::spell_polarity::target_cast_flags(s, &dbc.spells);
    if s.effect
        .iter()
        .zip(s.effect_aura.iter())
        .any(|(effect, aura)| {
            matches!(
                *effect,
                EFFECT_APPLY_AREA_AURA_PARTY | EFFECT_APPLY_AREA_AURA_PET
            ) && *aura != 0
        })
    {
        cast_flags |= CAST_FLAG_AREA_AURA;
    }
    if s.effect
        .iter()
        .zip(s.effect_aura.iter())
        .any(|(effect, aura)| *effect == EFFECT_APPLY_AREA_AURA_PET && *aura != 0)
    {
        cast_flags |= CAST_FLAG_PET_AREA_AURA;
    }
    if crate::spell_form::locks_form(spell_id) {
        cast_flags |= CAST_FLAG_LOCKS_FORM;
    }
    // vmangos HandleCancelAuraOpcode: no aura icon and no active icon.
    if s.attributes_ex1 & ATTR_EX1_NO_AURA_ICON != 0 && s.active_icon_id == 0 {
        cast_flags |= CAST_FLAG_NO_AURA_CANCEL;
    }
    let spell_level = s.spell_level.min(255) as u8;
    spell_levels.insert(spell_id, spell_level);
    let max_level = s.max_level.min(255) as u8;
    let is_negative =
        lyracore_shared::spell_custom::is_negative(s.custom_flags, spell_is_negative(s));

    let family_name = s.family_name as u8;
    let family_flags = s.family_flags
        | collapsed_child(overrides, &dbc.spells).map_or(0, |child| child.family_flags);
    let (proc_flags, proc_chance, proc_charges) =
        proc_header_fields(s.proc_flags, s.proc_chance, s.proc_charges);
    spell_rows.push(GameSpell {
        spell_id,
        name: name.clone(),
        power_type,
        cost,
        cast_time_ms,
        gcd_ms,
        cooldown_ms,
        range_yd,
        duration_ms,
        school_mask,
        dispel_type,
        mechanic,
        max_stacks,
        aura_interrupt,
        attributes,
        spell_level,
        max_level,
        is_negative,
        cast_flags,
        stances: 0,
        family_name,
        family_flags,
        proc_flags,
        proc_chance,
        proc_charges,
        max_duration_ms,
        custom_flags: s.custom_flags
            | lyracore_shared::spell_custom::derived_flags(
                s.aura_interrupt_flags,
                if channeled
                    && s.custom_flags & lyracore_shared::spell_custom::SEND_CHANNEL_VISUAL != 0
                {
                    dbc.visuals
                        .get(SpellVisualKey::new(s.visual_id))
                        .map_or(0, |visual| visual.state_done_kit.id)
                } else {
                    0
                },
            ),
        min_target_level: s.min_target_level,
        single_target_key: s.single_target_key,
        form_mask: s.shapeshift_mask | crate::spell_form::form_entry_chance_mask(s.id),
        form_exclude: s.shapeshift_exclude,
        attributes_ex_2: s.attributes_ex2 | crate::spell_form::form_entry_chance_ex2(s.id),
        visual_id: s.visual_id,
        duration_index: s.duration,
        category: s.category,
        category_cooldown_ms: s.category_recovery_time,
        equipped_item_class: s.equipment[0] as i32,
        equipped_item_subclass_mask: s.equipment[1],
        equipped_item_inventory_mask: s.equipment[2],
        attributes_ex_3: s.attributes_ex3,
        attributes_ex_4: s.attributes_ex4,
        damage_class: s.damage_class as u8,
        gcd_category: s.start_recovery_category,
        interrupt_flags: s.interrupt_flags,
        channel_interrupt_flags: s.channel_interrupt_flags,
        prevention_type: s.prevention_type.min(255) as u8,
        max_affected_targets: s.max_affected_targets,
        speed_yps: s.speed,
        attributes_ex: s.attributes_ex1,
        cost_per_second: s.mana_per_second,
        base_level: s.base_level,
        cost_per_level: s.cost_per_level,
        cost_percentage: s.cost_percentage,
        cost_per_second_per_level: s.cost_per_second_per_level,
        recovery_ms: s.recovery_time,
        required_targets: s.targets,
        allowed_targets: allowed_targets(s),
        spell_focus: s.requires_spell_focus,
        target_creature_type: s.target_creature_type,
        caster_aura_state: s.caster_aura_state,
        target_aura_state: s.target_aura_state,
        max_target_level: s.max_target_level,
        first_unit_target: s.implicit_target_a[0] as u32,
        cast_time_per_level_ms,
        min_cast_time_ms,
        admission_flags: admission_flags(s),
        min_range_yd,
    });
    if spell_overrides::binding_summon(
        spell_id,
        s.effect[0],
        s.effect_misc_value[0],
        s.requires_spell_focus,
    )
    .is_some()
    {
        let row = spell_rows
            .last_mut()
            .expect("the spell header was just inserted");
        row.duration_ms = spell_overrides::BINDING_SUMMON_DURATION_MS;
        row.cooldown_ms = spell_overrides::BINDING_SUMMON_COOLDOWN_MS;
    }
    cov.spells += 1;

    if !allow.is_empty() {
        samples.push(format!(
                "spell {spell_id} '{title}': school_mask={school_mask} power_type={power_type} cost={cost} cast_ms={cast_time_ms} gcd_ms={gcd_ms} cd_ms={cooldown_ms} range={range_yd}yd dur_ms={duration_ms} spell_level={spell_level} max_stacks={max_stacks} negative={is_negative} attributes=0x{attributes:X} cast_flags=0x{cast_flags:X} aura_interrupt=0x{aura_interrupt:X} proc_flags=0x{proc_flags:X} proc_chance={proc_chance} proc_charges={proc_charges}",
                title = name.chars().take(40).collect::<String>(),
            ));
    }

    SpellHeader {
        name,
        overrides,
        school_mask,
        is_negative,
        channeled,
        duration_ms,
    }
}

fn dbc_duration_ms(raw: i32) -> u32 {
    if raw == -1 {
        u32::MAX
    } else {
        raw.max(0) as u32
    }
}

fn spell_is_negative(s: &Spell) -> bool {
    let mut is_negative = false;
    for i in 0..3 {
        let eff = s.effect[i];
        // SpellEntry::IsPositiveEffect treats bandage, shield, mount and
        // invulnerability lockouts as debuffs even on friendly targets.
        if is_aura_effect(eff)
            && s.effect_aura[i] == AuraMod::MechanicImmunity as u32
            && matches!(s.effect_misc_value[i], 16 | 19 | 21 | 25)
        {
            return true;
        }
        if eff == 0 || (s.implicit_target_a[i] == 1 && s.implicit_target_b[i] == 0) {
            continue;
        }
        let aura = AuraMod::from_int(s.effect_aura[i]).unwrap_or_default();
        if aura == AuraMod::ModDamageTaken {
            if s.effect_base_points[i].saturating_add(1) >= 0 {
                is_negative |= harms_units(resolve_target(s.implicit_target_a[i], false));
            }
            continue;
        }
        if matches!(eff, 2 | 17 | 58 | 121 | 31) {
            is_negative = true;
        }
        if (eff == EFFECT_PERSISTENT_AREA_AURA
            || (is_aura_effect(eff)
                && matches!(
                    aura,
                    AuraMod::ModPowerCostSchool | AuraMod::ModPowerCostSchoolPct
                )))
            && aims_ground_area_at_enemies(s.implicit_target_a[i], s.implicit_target_b[i])
        {
            is_negative = true;
        }
        if matches!(
            aura,
            AuraMod::PeriodicDamage
                | AuraMod::PeriodicLeech
                | AuraMod::PeriodicManaLeech
                | AuraMod::ModStun
                | AuraMod::ModRoot
                | AuraMod::ModFear
                | AuraMod::ModConfuse
                | AuraMod::ModDecreaseSpeed
                | AuraMod::ModSilence
        ) {
            is_negative = true;
        }
        if is_reducing_modifier_aura(eff, aura, s.effect_base_points[i]) {
            is_negative = true;
        }
    }
    is_negative
}

fn effect_trigger(s: &Spell, i: usize, kind: u8) -> u32 {
    let spell_id = s.id;
    let trigger_spell = match crate::spell_form::shapeshift_return_spell(spell_id) {
        Some(next) if kind == A_SHAPESHIFT => next,
        // Aura::TriggerSpell supplies missing children for these periodic effects.
        _ if s.effect_trigger_spell[i] == 0
            && matches!(kind, A_PERIODIC_TRIGGER | A_PERIODIC_SELF_TRIGGER) =>
        {
            match spell_id {
                9712 => 21029,
                23170 => 23171,
                24743 | 24832 => 24731,
                28522 => 28535,
                _ => 0,
            }
        }
        _ => spell_overrides::friend_or_foe_cast(spell_id)
            .filter(|_| kind == E_CAST_FRIEND_OR_FOE)
            .map_or(s.effect_trigger_spell[i], |cast| cast.friend),
    };
    let trigger_spell = base_points_spell(s, i, kind).unwrap_or(trigger_spell);
    spell_overrides::channel_target_cast(trigger_spell)
        .or(spell_overrides::taming_rod_cast(spell_id))
        .filter(|_| kind == A_PERIODIC_TRIGGER)
        .unwrap_or(trigger_spell)
}

// SpellAuras.cpp::_IsExclusiveSpellAura and Aura::ComputeExclusive. Zero keeps
// additive effects (including old imports) separate from item type zero.
fn modifier_exclusion_group(s: &Spell, i: usize) -> i32 {
    if s.attributes & SPELL_ATTR_PASSIVE != 0
        || !matches!(s.effect_aura[i], 13 | 29 | 99 | 124 | 166 | 167)
    {
        return 0;
    }
    let additive_family_mask = match s.family_name {
        4 | 11 => 1 << 16,          // Battle Shout, Strength of Earth
        5 => 1 << 23,               // Blood Pact
        9 => 1 << 20,               // Aspect of the Hawk
        10 => (1 << 1) | (1 << 28), // Blessings
        _ => 0,
    };
    let exclusive = match s.id {
        17538 => i == 0, // Elixir of the Mongoose
        10693 | 10691 | 10668 | 10671 | 10667 | 10670 | 10669 | 10672 | 10692 | 10690 | 24382
        | 25804 | 20875 | 25722 | 25037 | 22789 | 22790 | 6114 | 5020 | 5021 | 23179 | 20007
        | 20572 | 17038 | 16329 | 25891 | 18264 | 12022 | 22817 | 19506 | 20905 | 20906 | 18262
        | 24932 | 24907 | 22888 | 15366 | 22820 | 17628 | 22730 | 18141 | 18125 | 18192 | 18191
        | 25661 | 24427 | 17528 | 23697 | 27664 | 27665 | 27666 | 27669 | 27670 | 27671 => false,
        _ => s.attributes_ex2 & 0x8000_0000 == 0 && s.family_flags & additive_family_mask == 0,
    };
    if !exclusive || s.effect[i] == 132 {
        return 0;
    }
    i32::try_from(s.effect_item_type[i])
        .ok()
        .and_then(|item| item.checked_add(1))
        .unwrap_or(0)
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep effect translation beside the corresponding output columns"
)]
fn push_spell_effect_rows(
    s: &Spell,
    header: &SpellHeader,
    dbc: &SpellTables,
    allow: &std::collections::HashSet<u32>,
    acc: &mut SpellAccumulator,
) {
    let SpellAccumulator {
        cov,
        effect_rows,
        area_modes,
        samples,
        wrapper_to_rank,
        ..
    } = acc;
    let spell_id = s.id;
    let name = header.name.as_str();
    let resolved: Vec<(usize, ResolvedEffect)> = (0..3)
        .filter(|&i| s.effect[i] != 0)
        .map(|i| (i, resolve_effect_kind(s, i, header, cov)))
        .collect();
    let effect_kinds: Vec<u8> = resolved.iter().map(|(_, effect)| effect.kind).collect();
    let queued_strike = queues_on_next_swing(s.attributes, header.school_mask, &effect_kinds);
    let strike = if queued_strike {
        None
    } else {
        weapon_strike_row(s, &resolved)
    };
    for (i, effect) in resolved {
        let effect_id = s.effect[i];
        let effect_index = i as u8;
        let ResolvedEffect {
            kind,
            p0,
            p0_kind,
            base_points,
            die_sides,
            per_level,
            period_ms,
        } = effect;
        let strike_row = strike
            .as_ref()
            .filter(|_| is_weapon_damage_effect(effect_id, kind));
        if strike_row.is_some_and(|row| row.effect_index != i) {
            continue;
        }
        let (kind, base_points, die_sides, per_level, p0, p0_kind) = match strike_row {
            Some(strike) => (
                E_WEAPON_STRIKE,
                strike.base_points,
                strike.die_sides,
                strike.per_level,
                strike.percent,
                P_RAW,
            ),
            None if queued_strike && kind == E_WEAPON_STRIKE => {
                (E_NEXT_SWING, base_points, die_sides, per_level, p0, p0_kind)
            }
            None => (kind, base_points, die_sides, per_level, p0, p0_kind),
        };
        let binding_entry = spell_overrides::binding_summon(
            spell_id,
            effect_id,
            s.effect_misc_value[i],
            s.requires_spell_focus,
        );
        let (kind, p0, p0_kind) = match binding_entry {
            Some(entry) => (E_SUMMON_HOSTILE, entry, P_ENTRY),
            None => (kind, p0, p0_kind),
        };
        let target = resolve_effect_target(s, i, kind, header);
        let radius_yd = if matches!(spell_id, 14642 | 16602 | 17166 | 26391 | 16381)
            && kind == E_SUMMON_GUARDIANS
        {
            // A single guardian starts at the caster. Radius applies to additional summons.
            0.0
        } else if spell_id == 29310 {
            // HeiganManaBurnScript::OnSetTargetMap overrides SpellRadius.dbc row 20.
            28.0
        } else if s.effect_radius[i] > 0 {
            dbc.radii
                .get(SpellRadiusKey::new(s.effect_radius[i]))
                .map(|r| r.radius)
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let chain_targets = s.effect_chain_target[i].clamp(0, 255) as u8;
        let trigger_spell = effect_trigger(s, i, kind);
        let learn_kind = lyracore_shared::trainer::learn_kind(kind, target);
        if lyracore_shared::trainer::learn_target_trigger(learn_kind, trigger_spell).is_some() {
            wrapper_to_rank.entry(spell_id).or_insert(trigger_spell);
        }
        let effect_mechanic = s.effect_mechanic[i] as u8;
        let p0 = if kind == lyracore_shared::spell::taxonomy::A_MOD_DETECT_RANGE {
            s.max_target_level.min(i32::MAX as u32) as i32
        } else {
            p0
        };
        // AddTargetTrigger keeps the source aura number in p1. Its family mask uses
        // p0 and modifier_mask_high, leaving trigger_spell for the child.
        let (p0, mut modifier_mask_high) =
            if kind == A_FLAG && s.effect_aura[i] == AuraMod::AddTargetTrigger as u32 {
                let mask = s.effect_item_type[i];
                (mask as i32, (mask >> 32) as u32)
            } else {
                (p0, 0)
            };
        let p1 = if kind == E_DISPEL {
            // SpellInternal::IsNonPeriodicDispel inspects even slots we do not import.
            // Zero preserves the gate on existing single-target dispels.
            i32::from((0..3).any(|slot| {
                s.effect[slot] != 0 && (s.effect[slot] != 38 || s.effect_radius[slot] != 0)
            }))
        } else if kind == E_PLACE_TRAP {
            effect_id - 104
        } else if kind == E_SUMMON_TOTEM {
            // Effect 74 uses TOTEM_SLOT_NONE and never replaces an elemental totem.
            if effect_id == 74 {
                4
            } else {
                effect_id - 87
            }
        } else if (kind == E_OPEN_LOCK && effect_id == 59)
            || (kind == E_SCRIPTED
                && matches!(
                    effect_id,
                    5 | 7
                        | 28
                        | 29
                        | 34
                        | 41
                        | 42
                        | 43
                        | 46
                        | 47
                        | 50
                        | 75
                        | 76
                        | 77
                        | 84
                        | 86
                        | 91
                        | 95
                        | 104..=107 | 111 | 112 | 116 | 123 | 125
                ))
        {
            // Script dispatch and SpellLogExecute need the original DBC effect number.
            effect_id
        } else if matches!(kind, A_FLAG | A_CONTROL | A_MOD_HEALTH_POWER)
            // Minor Tremor names this source, not every kind of power tick.
            || (kind == A_PERIODIC_ENERGIZE
                && matches!(
                    AuraMod::from_int(s.effect_aura[i]),
                    Ok(AuraMod::PeriodicEnergize | AuraMod::ModPowerRegen)
                ))
            || (kind == A_MOD_SPEED && s.effect_aura[i] == AuraMod::ModDecreaseSpeed as u32)
        {
            // Vanish needs the source type too. A negative ModIncreaseSpeed (Tendon Slice)
            // and ModDecreaseSpeed both import as movement speed penalties.
            s.effect_aura[i] as i32
        } else if kind == A_IMMUNITY {
            // docs/schema.md#damage-shields gives this A_IMMUNITY p1 encoding.
            s.effect_aura[i] as i32
                | if s.attributes_ex1 & ATTR_EX1_IMMUNITY_TO_HOSTILE_AND_FRIENDLY != 0 {
                    0x100
                } else {
                    0
                }
        } else if kind == A_MOD_REGEN {
            if s.effect_amplitude[i] == 0 {
                5000
            } else {
                s.effect_amplitude[i] as i32
            }
        } else if kind == A_MOD_SKILL {
            i32::from(s.effect_aura[i] == 98)
        } else if kind == A_MOD_ATTACK_DAMAGE_TAKEN {
            // 1 marks a percent of the damage taken, as the taxonomy documents.
            i32::from(matches!(
                AuraMod::from_int(s.effect_aura[i]),
                Ok(AuraMod::ModMeleeDamageTakenPct | AuraMod::ModRangedDamageTakenPct)
            ))
        } else if kind == A_MOD_COMBAT && s.effect_aura[i] == AuraMod::ModThreat as u32 {
            (s.effect_misc_value[i] & 0x7f) as i32
        } else if matches!(kind, A_MOD_STAT | A_MOD_COMBAT | A_MOD_DAMAGE_DONE_FLAT) {
            modifier_exclusion_group(s, i)
        } else if kind == A_MOD_RESISTANCE {
            AuraMod::from_int(s.effect_aura[i]).map_or(0, resistance_layer)
        } else if matches!(kind, E_SUMMON_HOSTILE | E_SEND_EVENT | E_QUEST_COMPLETE) {
            s.requires_spell_focus as i32
        } else if matches!(kind, E_POWER_BURN | E_DRAIN_MANA)
            || (kind == A_ABSORB && s.effect_aura[i] == MANA_SHIELD_AURA)
        {
            power_burn_ratio_bp(s.effect_multiple_values[i])
        } else if kind == E_DAMAGE && effect_id == EFFECT_HEALTH_LEECH {
            health_leech_hundredths(s.effect_multiple_values[i])
        } else if kind == A_PERIODIC_DAMAGE
            && s.effect_aura[i] == AuraMod::PeriodicDamagePercent as u32
        {
            // Positive values here belong to leech multipliers.
            -1
        } else if kind == A_PERIODIC_DAMAGE
            && (s.effect_aura[i] == AuraMod::PeriodicLeech as u32
                || s.effect_aura[i] == AuraMod::PeriodicHealthFunnel as u32)
        {
            leech_multiple_hundredths(s.effect_multiple_values[i])
        } else if kind == A_PERIODIC_ENERGIZE && s.effect_aura[i] == AuraMod::PowerBurnMana as u32 {
            lyracore_shared::spell::taxonomy::PERIODIC_POWER_BURN
                .saturating_add(power_burn_ratio_bp(s.effect_multiple_values[i]).max(0))
        } else if kind == A_PERIODIC_ENERGIZE
            && s.effect_aura[i] == AuraMod::PeriodicManaLeech as u32
        {
            // Negative p1 distinguishes a drain even when the caster gains nothing (Mark of Kazzak).
            -1 - power_burn_ratio_bp(s.effect_multiple_values[i]).max(0)
        } else if matches!(kind, A_PERIODIC_HEAL | A_PERIODIC_ENERGIZE)
            && (s.effect_aura[i] == AuraMod::ObsModHealth as u32
                || s.effect_aura[i] == AuraMod::ObsModMana as u32)
        {
            PERIODIC_PERCENT_OF_MAX
        } else if matches!(kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT) {
            let mask = ward_modifier_mask(spell_id, i)
                .or_else(|| spell_overrides::modifier_mask(spell_id, i))
                .unwrap_or(s.effect_item_type[i]);
            modifier_mask_high = (mask >> 32) as u32;
            mask as i32
        } else if let Some(row) = strike_row {
            // An explicit 100% still gives an unarmed creature 100 flat damage.
            i32::from(row.normalized) | (i32::from(row.has_percent) << 1)
        } else {
            0
        };
        let script_id = 0u32;
        let enters_combat = header.overrides.is_some_and(|spell| spell.enters_combat);

        let mode = unit_selection_from_pair(s.implicit_target_a[i], s.implicit_target_b[i]);
        if kind == E_SCRIPTED
            && matches!(effect_id, 5 | 29 | 43)
            && matches!(s.implicit_target_b[i], 17 | 18 | 47 | 48)
        {
            area_modes.push((spell_id, effect_index, s.implicit_target_b[i] as u8));
        } else if kind == E_SCRIPTED && effect_id == 86 && mode == 52 {
            area_modes.push((spell_id, effect_index, 52));
        } else if kind == E_SUMMON_OBJECT && effect_id == 50 && mode == 0 {
            // FillTargetMap maps an empty implicit pair to CASTER_DEST.
            area_modes.push((spell_id, effect_index, 18));
        } else if matches!(mode, 32 | 41..=44 | 47..=50) && !(mode == 32 && kind == E_DUEL) {
            // Spell::SetTargetMap mutates one shared destination, even for
            // a later Send Event rather than the effect doing the summoning.
            area_modes.push((spell_id, effect_index, mode as u8));
        } else if ((kind == E_SCRIPTED && mode != 18 && matches!(effect_id, 28 | 41 | 42 | 76))
            || (kind == E_SUMMON_OBJECT && effect_id == 50))
            && matches!(mode, 17 | 18 | 46 | 53)
        {
            // A location selects the caster for dispatch but still directs placement.
            area_modes.push((spell_id, effect_index, mode as u8));
        } else if matches!(mode, 7 | 8 | 15 | 20 | 24 | 30) {
            area_modes.push((spell_id, effect_index, mode as u8));
        }
        effect_rows.push(GameSpellEffect {
            spell_id,
            effect_index,
            kind,
            base_points,
            die_sides,
            per_level,
            period_ms,
            target,
            radius_yd,
            chain_targets,
            trigger_spell,
            effect_mechanic,
            p0,
            p0_kind,
            p1,
            script_id,
            enters_combat,
            points_per_combo: s.effect_points_per_combo[i],
            bonus_coefficient: if effect_id == 77 && kind == E_HEAL {
                let heal = collapsed_child(header.overrides, &dbc.spells).unwrap_or(s);
                spell_bonus_coefficient(heal, dbc, i, kind)
            } else {
                spell_bonus_coefficient(s, dbc, i, kind)
            },
            modifier_mask_high,
            equip_supported: (effect_id == 6 || (effect_id == 35 && matches!(s.effect_aura[i], 4 | 13 | 29 | 57 | 85 | 135)))
                && s.implicit_target_a[i] == 1
                && s.implicit_target_b[i] == 0
                && (equip_aura_supported(s.effect_aura[i], s.effect_misc_value[i], s.equipment)
                    || (period_ms > 0 && matches!(s.effect_aura[i], 3 | 8 | 64 | 89))
                    // The holder exists even if no child fires or no family bit matches.
                    // Proc and periodic handlers also resolve script-supplied children.
                    || matches!(kind, A_PROC_TRIGGER | A_PROC_DAMAGE | A_PERIODIC_SELF_TRIGGER)
                    || (kind == A_FLAG && p1 == 112 && matches!(
                        (p0, s.family_name, s.effect_item_type[i]),
                        (4415, 7, 16) | (3736, 11, 128) | (4418, 11, 2_416_967_680)
                            | (4554, 11, 3) | (4555, 7, 2)
                    ))
                    || (kind == A_FLAG && p1 == 109)
                    // Aura::HandleAddModifier accepts operations below MAX_SPELLMOD.
                    || (matches!(kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT) && (0..29).contains(&p0))
                    // Preserve the audited dummy holders, including those tested by other spells.
                    || (matches!(s.id, 16372 | 17619 | 17670 | 22683 | 23701 | 24748 | 24782 | 27539 | 28847 | 28849 | 28851 | 28853) && s.effect_aura[i] == AuraMod::Dummy as u32)
                    || (kind==A_FLAG && matches!(p1,139|169|183))),
        });

        cov.effects += 1;
        *cov.by_kind.entry(kind).or_default() += 1;
        if matches!(kind, E_SCRIPTED | A_INERT) {
            cov.scripted += 1;
        } else {
            cov.real += 1;
        }

        if !allow.is_empty() {
            samples.push(format!(
                    "    eff{effect_index}: {kn} (0x{kind:02X}) base={base_points} die={die_sides} period_ms={period_ms} target={target} p0={p0} p0_kind={p0_kind} trigger={trigger_spell}",
                    kn = kind_name(kind),
                ));
        } else if kind != E_SCRIPTED && samples.len() < 8 {
            samples.push(format!(
                    "  spell {spell_id} '{}' eff{effect_index}: kind=0x{kind:02X} base={base_points} period_ms={period_ms} target={target} p0={p0} p0_kind={p0_kind}",
                    name.chars().take(28).collect::<String>(),
                ));
        }
    }
}

fn spell_bonus_coefficient(s: &Spell, dbc: &SpellTables, index: usize, kind: u8) -> f32 {
    let level_penalty = if (1..=20).contains(&s.spell_level) {
        1.0 - (20 - s.spell_level) as f32 * 0.0375
    } else {
        1.0
    };
    // HandleSchoolAbsorb selects these families independently of the DBC
    // coefficient. HandleManaShield adds no spell power in build 5875.
    if kind == A_ABSORB {
        let scales = match s.family_name {
            6 => s.family_flags & 1 != 0,
            3 => s.family_flags & (8 | 256) != 0,
            5 => s.icon_id == 207 && s.category == 56,
            _ => false,
        };
        return if s.effect_aura[index] == 69 && scales {
            0.1 * level_penalty
        } else {
            0.0
        };
    }
    let explicit = s
        .bonus_coefficient
        .map_or(-1.0, |coefficients| coefficients[index]);
    if explicit >= 0.0
        || !matches!(
            kind,
            E_DAMAGE | E_HEAL | A_PERIODIC_DAMAGE | A_PERIODIC_HEAL
        )
    {
        return explicit;
    }
    let periodic = matches!(kind, A_PERIODIC_DAMAGE | A_PERIODIC_HEAL);
    let channeled = is_channeled(s.attributes_ex1, named_overrides(s));
    let duration = dbc
        .durations
        .get(SpellDurationKey::new(s.duration))
        .map_or(0, |row| row.duration.unsigned_abs());
    let cast_time = dbc
        .cast_times
        .get(SpellCastTimesKey::new(s.casting_time_index))
        .map_or(0, |row| {
            ranged_slot_cast_time(row.base.max(row.minimum), s.attributes, false)
        });
    let mut bonus_time = if channeled { duration } else { cast_time }.clamp(1500, 7000);
    if periodic && !channeled {
        bonus_time = 3500;
    }
    let overtime = (0..3).any(|i| s.effect[i] == 6 && matches!(s.effect_aura[i], 3 | 8 | 53));
    let direct = s
        .effect
        .iter()
        .any(|effect| matches!(effect, 2 | 8 | 9 | 10 | 62 | 7));
    if overtime && duration > 0 && direct {
        let duration_ratio = duration as f32 / 15000.0;
        let portion =
            duration_ratio / (duration_ratio + cast_time.clamp(1500, 7000) as f32 / 3500.0);
        bonus_time = (bonus_time as f32 * if periodic { portion } else { 1.0 - portion }) as u32;
    }
    if s.implicit_target_a
        .iter()
        .chain(&s.implicit_target_b)
        .any(|target| {
            matches!(
                target,
                7 | 8 | 15 | 16 | 20 | 24 | 28 | 30 | 31 | 33 | 34 | 37 | 52 | 56 | 61
            )
        })
    {
        bonus_time /= 2;
    }
    if (0..3).any(|i| s.effect[i] == 9 || (s.effect[i] == 6 && s.effect_aura[i] == 53)) {
        bonus_time /= 2;
    }
    for i in 0..3 {
        if s.effect[i] == 6 {
            let penalties = match s.effect_aura[i] {
                4 | 33 => 1,
                5 | 12 | 26 => 2,
                _ => 0,
            };
            for _ in 0..penalties {
                bonus_time = (bonus_time as f32 * 0.95) as u32;
            }
        }
    }
    let ticks = if duration == 0 {
        1
    } else {
        (0..3)
            .find(|&i| s.effect[i] == 6 && matches!(s.effect_aura[i], 3 | 8 | 53))
            .map_or(6, |i| {
                duration
                    .min(30000)
                    .checked_div(s.effect_amplitude[i])
                    .unwrap_or(6)
            })
    };
    let dot_factor = if periodic {
        let factor = if channeled {
            1.0
        } else {
            duration as f32 / 15000.0
        };
        if ticks == 0 {
            factor
        } else {
            factor / ticks as f32
        }
    } else {
        1.0
    };
    bonus_time as f32 / 3500.0 * dot_factor * level_penalty
}

pub(crate) fn festival_focus(entry: u32) -> Option<u32> {
    match entry {
        15879..=15890 => Some(1351),
        15872..=15877 | 15911..=15916 | 15918 => Some(1352),
        _ => None,
    }
}

fn festival_summon(effect: i32, entry: u32, focus: u32) -> Option<u8> {
    match (effect, entry, focus) {
        (41, _, _) if festival_focus(entry) == Some(focus) => Some(E_SUMMON_HOSTILE),
        (76, 180851 | 180854..=180858 | 180860..=180865, 1351 | 1352) => Some(E_SUMMON_OBJECT),
        _ => None,
    }
}

fn ward_modifier_mask(spell: u32, index: usize) -> Option<u64> {
    match (spell, index) {
        (11094 | 13043, 0) => Some(0x8),
        (11189 | 28332, 1) => Some(0x100),
        _ => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "One dispatch table maps source effects to supported kinds"
)]
fn resolve_effect_kind(
    s: &Spell,
    i: usize,
    header: &SpellHeader,
    cov: &mut Coverage,
) -> ResolvedEffect {
    let effect_id = s.effect[i];
    let aura = AuraMod::from_int(s.effect_aura[i]).unwrap_or_default();
    let name = header.name.as_str();
    let school_mask = header.school_mask;
    let channeled = header.channeled;
    // vmangos ticks aura 85 rage every 3 s for 3/5 of its five-second amount.
    let rage_regen =
        aura == AuraMod::ModPowerRegen && s.effect_misc_value[i] == u32::from(power_type::RAGE);
    let (kind, (p0, p0_kind)) = if is_aura_effect(effect_id) || s.effect_aura[i] != 0 {
        // Aura::HandleDummy installs a flat modifier on the mage's ward family.
        let k = if matches!(s.effect_aura[i], 139 | 169 | 183)
            || (s.effect_aura[i] == 86 && s.effect_item_type[i] != 0)
        {
            A_FLAG
        } else if s.effect_aura[i] == 192 && s.effect_trigger_spell[i] != 0 {
            // vmangos adds AuraAuraSpell after the last client AuraMod.
            A_FLAG
        } else if aura == AuraMod::Dummy && ward_modifier_mask(s.id, i).is_some() {
            A_SPELLMOD_FLAT
        } else if aura == AuraMod::ModShapeshift
            && crate::spell_form::imports_shapeshift(s.effect_misc_value[i])
        {
            A_SHAPESHIFT
        } else if aura == AuraMod::OverrideClassScripts
            && crate::spell_form::retained_rage(s.effect_misc_value[i]).is_some()
        {
            A_FORM_POWER_RETAINED
        } else if aura == AuraMod::OverrideClassScripts
            && matches!(
                s.effect_misc_value[i],
                849 | 910..=913 | 2388..=2390 | 3736 | 4086 | 4087 | 4235 | 4327 | 4415 | 4418 | 4533 | 4537 | 4554 | 4555
            )
        {
            A_FLAG
        } else if aura == AuraMod::Dummy && crate::spell_form::grants_form_entry_chance(s.id) {
            A_FORM_ENTRY_CHANCE
        } else if rage_regen {
            A_PERIODIC_ENERGIZE
        } else if (aura == AuraMod::ModCritPercent
            && !matches!(s.equipment[0], u32::MAX | ITEM_CLASS_WEAPON))
            || (aura == AuraMod::ModPowerRegen
                && s.effect_misc_value[i] != u32::from(power_type::MANA))
        {
            A_INERT
        } else {
            aura_mod_to_kind(aura)
        };
        let k = if !is_aura_effect(effect_id)
            && matches!(
                k,
                A_MOD_DAMAGE_DONE_FLAT
                    | A_MOD_DAMAGE_TAKEN_FLAT
                    | A_MOD_SCHOOL_CRIT
                    | A_MOD_DAMAGE_DONE_PCT
                    | A_MOD_HEALING_TAKEN
            ) {
            A_INERT
        } else {
            k
        };
        if matches!(k, E_SCRIPTED | A_INERT) {
            *cov.unmapped_aura
                .entry(format!("{} ({aura:?})", s.effect_aura[i]))
                .or_default() += 1;
        }
        let params = if matches!(s.effect_aura[i], 139 | 169 | 183) {
            (s.effect_misc_value[i] as i32, P_RAW)
        } else if k == A_FLAG && s.effect_aura[i] == 86 {
            (s.effect_item_type[i] as i32, P_ITEM_ENTRY)
        } else if k == A_FLAG && s.effect_aura[i] == 192 {
            (s.effect_trigger_spell[i] as i32, P_SPELL_ID)
        } else if k == A_SPELLMOD_FLAT && aura == AuraMod::Dummy {
            (SPELLMOD_OP_RESIST_MISS_CHANCE, P_SPELLMOD_OP)
        } else {
            resolve_aura_params(k, aura, s.effect_misc_value[i])
        };
        (k, params)
    } else {
        let k = if (i == 0 && s.npc_guardian_entry.is_some())
            || (effect_id == 42
                && matches!(
                    (s.id, s.effect_misc_value[i]),
                    (6251, 11199)
                        | (16865, 10697)
                        | (17475..=17480, 11197)
                        | (26391, 15901)
                        | (16381, 10408)
                        | (17166, 1..)
                        | (23589, 14761)
                        | (20681, 10955)
                )) {
            E_SUMMON_GUARDIANS
        } else if is_enemy_charge(effect_id, s.implicit_target_a[i], s.implicit_target_b[i]) {
            E_CHARGE
        } else if effect_id == 74
            && lyracore_shared::spell::unslotted_totem(s.id) == Some(s.effect_misc_value[i])
        {
            E_SUMMON_TOTEM
        } else if effect_id == 124 && i == 0 && matches!(s.id, 28337 | 28434) {
            E_KNOCK_BACK
        } else if matches!(effect_id, 8 | 97 | 108) {
            // Preserve the creature entry or mechanic through parameter extraction.
            effect_kind_by_misc_value(effect_id, s.effect_misc_value[i]).unwrap_or(E_SCRIPTED)
        } else if matches!(
            (s.id, effect_id, s.effect_misc_value[i]),
            (29533, 76, 181597) | (19588, 76, 177746) | (26392, 76, 180876 | 180877)
        ) {
            E_SUMMON_OBJECT
        } else if (
            s.id,
            effect_id,
            s.effect_misc_value[i],
            s.requires_spell_focus,
            s.implicit_target_a[i],
        ) == (4981, 41, 2983, 9, 18)
            || (s.id, effect_id, s.effect_misc_value[i]) == (26392, 41, 15902)
        {
            E_SUMMON_HOSTILE
        } else if let Some(kind) =
            festival_summon(effect_id, s.effect_misc_value[i], s.requires_spell_focus)
        {
            kind
        } else if effect_id == 5 && (s.implicit_target_a[i] == 9 || s.implicit_target_b[i] == 9) {
            E_RECALL_HOME
        } else if effect_id == 5
            && (s.implicit_target_b[i] == 17
                || s.implicit_target_a[i] == 17 && matches!(s.implicit_target_b[i], 7 | 8))
        {
            E_TELEPORT_UNITS
        } else if teaches_caster_pet(effect_id, s.implicit_target_a[i]) {
            // `creatures::pet_training::teach` gives a grimoire's spell to the caster's pet.
            E_SCRIPTED
        } else if i == 0 && s.data_script == Some(DataScript::CastsBasePointsSpell) {
            E_TRIGGER
        } else if effect_id == EFFECT_HEALTH_LEECH && s.id == CONSUME_LEECH {
            // `periodic_child::consume` builds this damage at run time from its Aura.
            E_SCRIPTED
        } else {
            instant_effect_to_kind(effect_id)
        };
        if k == E_SCRIPTED && spell_overrides::friend_or_foe_cast(s.id).is_none() {
            *cov.unmapped_effect.entry(effect_id).or_default() += 1;
        }
        if effect_id == 34 {
            (k, (s.effect_item_type[i] as i32, P_ITEM_ENTRY))
        } else if k == E_SCRIPTED
            && matches!(effect_id, 28 | 41 | 42 | 76 | 112)
            && s.effect_misc_value[i] > 0
        {
            (
                k,
                (
                    s.effect_misc_value[i] as i32,
                    if effect_id == 76 {
                        P_GAMEOBJECT_ENTRY
                    } else {
                        P_ENTRY
                    },
                ),
            )
        } else if matches!(effect_id, 86 | 111 | 123) {
            // Negative slots address all equipment (-1) or inventory as well (-2).
            (k, (s.effect_misc_value[i] as i32, P_RAW))
        } else if (effect_id == 8 && k == E_SCRIPTED) || k == E_POWER_BURN {
            // Creature::TryToCast checks the target resource even for scripted drains.
            (k, (s.effect_misc_value[i] as i32, P_POWER_TYPE))
        } else if k == E_RESURRECT && effect_id == 113 {
            // EffectResurrectNew carries flat mana even when the amount is zero.
            (k, (s.effect_misc_value[i] as i32, P_FLAT_MANA))
        } else {
            (
                k,
                resolve_instant_params(k, s.effect_misc_value[i], s.effect_item_type[i] as i32),
            )
        }
    };
    let kind = header.overrides.map_or(kind, |rule| {
        correct_script_effect_kind(rule.name, kind, aura)
    });
    let friend_or_foe = spell_overrides::friend_or_foe_cast(s.id).filter(|_| kind == E_SCRIPTED);
    let kind = if friend_or_foe.is_some() {
        E_CAST_FRIEND_OR_FOE
    } else {
        kind
    };
    let kind = if kind == A_SEAL && s.family_name == 10 && s.icon_id == 25 && i != 0 {
        A_FLAG
    } else {
        kind
    };
    let kind = if effect_id == EFFECT_SCHOOL_DAMAGE
        && school_mask == SCHOOL_MASK_PHYSICAL
        && is_combo_finisher(s)
    {
        E_FINISHER_DAMAGE
    } else {
        kind
    };
    let p0 = match spell_overrides::by_id(s.id, name).and_then(|spell| spell.control_mechanic) {
        Some(mechanic) if kind == A_CONTROL => mechanic,
        _ => p0,
    };

    let kind = effect_kind_by_misc_value(effect_id, s.effect_misc_value[i]).unwrap_or(kind);

    let (p0, p0_kind) = proc_damage_school_p0(kind, p0, p0_kind, school_mask);

    let created_item = header.overrides.and_then(|spell| spell.created_item);
    let (p0, p0_kind) = match created_item {
        Some(entry) if kind == E_CREATE_ITEM => (entry, P_ITEM_ENTRY),
        _ => (p0, p0_kind),
    };

    let (p0, p0_kind) = match friend_or_foe {
        Some(cast) => (cast.foe as i32, P_SPELL_ID),
        None => (p0, p0_kind),
    };

    let (p0, p0_kind) = if kind == A_SELF_RESURRECT {
        (soulstone_option_spell(s.id).unwrap_or(0), P_SPELL_ID)
    } else {
        (p0, p0_kind)
    };

    let retained_rage = (kind == A_FORM_POWER_RETAINED)
        .then(|| crate::spell_form::retained_rage(s.effect_misc_value[i]))
        .flatten();
    let base_points = if let Some(rage) = retained_rage {
        rage
    } else if kind == E_ENCHANT_ITEM_TEMPORARY && s.effect_base_points[i] == 0 {
        unset_temporary_enchantment_seconds(s.family_name as u8)
    } else if kind == E_WEAPON_STRIKE && s.effect_die_sides[i] == 0 {
        // Unmodified weapon hits (e.g. Stormstrike) have no implicit +1.
        s.effect_base_points[i].saturating_add(s.effect_base_dice[i] as i32)
    } else if rage_regen {
        dbc_flat_amount(s.effect_base_points[i]) * 3 / 5
    } else {
        dbc_flat_amount(s.effect_base_points[i])
    };
    let die_sides = if retained_rage.is_some() {
        0
    } else {
        s.effect_die_sides[i]
    };
    let per_level = s.effect_real_points_per_level[i];
    let period_ms = s.effect_amplitude[i];
    let period_ms = if matches!(kind, A_MOD_REGEN | A_MOD_POWER_REGEN | A_MOD_HEALTH_REGEN) {
        0
    } else if period_ms == 0
        && aura == AuraMod::PeriodicTriggerSpell
        && effect_id == 6
        && (matches!(s.id, 21741 | 21922 | 21926 | 21928 | 26176 | 28756)
            || (s.implicit_target_a[i] == 1 && s.implicit_target_b[i] == 0))
    {
        // Aura::Update ticks a zero-amplitude periodic holder once per map update.
        100
    } else if rage_regen && period_ms == 0 {
        3000
    } else if aura == AuraMod::ObsModMana && period_ms == 0 {
        // vmangos `Aura::HandleAuraModTotalManaPercentRegen` ticks an unset period each second.
        1000
    } else {
        period_ms
    };
    // vmangos `Aura::TriggerSpell` casts a Ground Area's trigger from the unit inside, channel or not.
    let kind = match kind {
        E_TRIGGER if period_ms > 0 && effect_id == EFFECT_PERSISTENT_AREA_AURA => {
            A_PERIODIC_SELF_TRIGGER
        }
        // Aura::TriggerSpell uses the holder unless the caster is channeling.
        // An instant trigger (effect 64) can also have an amplitude.
        E_TRIGGER
            if !channeled
                && aura == AuraMod::PeriodicTriggerSpell
                && is_aura_effect(effect_id)
                && period_ms > 0 =>
        {
            A_PERIODIC_SELF_TRIGGER
        }
        E_TRIGGER if channeled && period_ms > 0 => A_PERIODIC_TRIGGER,
        _ => kind,
    };
    // A taming rod's Aura casts its credit spell once, at the end of its channel, as Tame Beast's.
    let (kind, period_ms, p0, p0_kind) = if aura == AuraMod::Dummy
        && is_aura_effect(effect_id)
        && spell_overrides::taming_rod_cast(s.id).is_some()
    {
        (A_PERIODIC_TRIGGER, header.duration_ms, 0, P_RAW)
    } else {
        (kind, period_ms, p0, p0_kind)
    };
    ResolvedEffect {
        kind,
        p0,
        p0_kind,
        base_points,
        die_sides,
        per_level,
        period_ms,
    }
}

fn resolve_effect_target(s: &Spell, i: usize, kind: u8, header: &SpellHeader) -> u8 {
    let is_negative = header.is_negative;
    let channeled = header.channeled;
    let target_a = s.implicit_target_a[i];
    let target_b = s.implicit_target_b[i];
    // CheckItems uses the caster as product recipient when implicit B names it.
    if kind == E_CREATE_ITEM && target_b == 1 {
        return T_SELF;
    }
    // The next segment must fire once even when the preceding area hit no units.
    if kind == E_TRIGGER
        && i == 1
        && (target_a, target_b) == (0, 0)
        && (s.implicit_target_a[0], s.implicit_target_b[0]) == (17, 16)
        && matches!(s.effect[0], 2 | 27)
    {
        return T_SELF;
    }
    if kind == E_ADD_FARSIGHT {
        return if target_a == 17 {
            T_GROUND_AREA_AT_TARGET_POSITION
        } else {
            T_GROUND_AREA
        };
    }
    if s.effect[i] == 46
        || (matches!(s.id, 12766 | 16031) && s.effect[i] == 41)
        || (s.id == 14814 && s.effect[i] == 76)
        || kind == E_SUMMON_POSSESSED
    {
        return T_SELF;
    }
    if s.id == 16598 && target_a == 27 {
        // Shahram supplies its owner as the explicit recipient of Will.
        return T_TARGET_ALLY;
    }
    if s.effect[i] == EFFECT_PERSISTENT_AREA_AURA {
        return ground_area_target(target_a);
    }
    let target = if target_a == 0 && target_b == 0 {
        compatible_header_target(s.effect[i], kind, s.targets, is_negative)
            .unwrap_or_else(|| supported_effect_default(s.effect[i], kind, is_negative))
    } else {
        let selection = unit_selection_from_pair(target_a, target_b);
        unit_selection_target(selection, s.effect_chain_target[i], is_negative)
    };
    let target = match kind {
        // vmangos `Spell::EffectThreat` runs at each enemy an area's implicit targets select.
        E_THREAT | E_INSTAKILL
            if target_a == 38 || target_b == 38 || (target_a, target_b) == (22, 7) =>
        {
            T_SCRIPTED
        }
        E_THREAT if matches!(target, T_AREA_ENEMY | T_AREA_NOT_HOSTILE) => target,
        E_CHARGE | E_JUDGEMENT | E_PICKPOCKET | E_INTERRUPT | E_NEXT_SWING | E_TAUNT | E_THREAT
        | E_TAME_CREATURE => T_TARGET_ENEMY,
        E_RESURRECT => T_TARGET_ALLY,
        // Spell::_handle_immediate_phase dispatches targetless events once.
        // Keep them distinct from an explicit TARGET_UNIT_CASTER event.
        E_SEND_EVENT if (target_a, target_b) == (0, 0) || target_a == 38 => T_SCRIPTED,
        E_BLINK
        | E_SUMMON_PET
        | E_SUMMON_CRITTER
        | E_REVIVE_PET
        | E_DISMISS_PET
        | E_SUMMON_HOSTILE
        | E_SUMMON_GUARDIANS
        | E_SUMMON_TOTEM
        | E_SELF_RESURRECT
        | E_RECALL_HOME
        | E_ENCHANT_ITEM
        | E_ENCHANT_ITEM_TEMPORARY
        | E_SUMMON_OBJECT
        | E_PLACE_TRAP
        | E_SEND_EVENT => T_SELF,
        // Weakened Soul is harmful but follows a shield onto a friendly unit.
        A_IMMUNITY
            if target_a == 25
                && s.effect_aura[i] == AuraMod::MechanicImmunity as u32
                && s.effect_misc_value[i] == 19 =>
        {
            T_TARGET_ANY
        }
        E_SCRIPTED if s.id == 3488 && matches!(s.effect[i], 41 | 1) => T_SELF,
        E_SCRIPTED if s.effect[i] == 34 => T_SELF,
        E_SCRIPTED if s.effect[i] == 95 => T_TARGET_ANY,
        E_SCRIPTED
            if s.effect[i] == 116 || (s.effect[i] == 86 && (target_a == 40 || target_b == 52)) =>
        {
            T_SELF
        }
        // The player places the explosives. The mark is resolved as a spell focus at cast time.
        E_SCRIPTED if s.id == 19250 && i == 0 && target_a == 38 => T_SELF,
        E_SCRIPTED
            if matches!(s.effect[i], 28 | 41 | 42 | 76 | 112)
                && matches!(target_a, 0 | 1 | 8 | 16..=18 | 22 | 32 | 36 | 38 | 41..=44 | 46..=50 | 53) =>
        {
            T_SELF
        }
        // Voodoo Charm checks Rageclaw's entry and death state in item_required_target.
        // TARGET_UNIT on the dummy effect imposes no friendly reaction requirement.
        E_SCRIPTED if matches!(s.id, 10617 | 19512 | 27662) && i == 0 && target_a == 25 => {
            T_TARGET_ANY
        }
        E_KNOCK_BACK if s.id == 28337 && target_a == 25 => T_TARGET_ANY,
        E_DISPEL if target_a == 25 => T_TARGET_ANY,
        E_DUEL | E_CAST_FRIEND_OR_FOE => T_TARGET_ANY,
        _ => target,
    };
    let overrides = header.overrides;
    let target =
        if target == T_TARGET_ALLY && overrides.is_some_and(|spell| spell.ally_target_as_enemy) {
            T_TARGET_ENEMY
        } else {
            target
        };
    let target = match overrides.and_then(|spell| spell.direct_damage_target) {
        Some(area) if kind == E_DAMAGE => area,
        _ => target,
    };
    if kind == A_FLAG && s.effect_aura[i] == 86 {
        if target_a == 38 {
            T_SCRIPTED
        } else {
            target
        }
    } else if channeled && kind == A_FLAG {
        T_SELF
    } else {
        target
    }
}

fn trainer_offering_rows(
    trainers: &[(u32, Vec<u32>)],
    spell_levels: &BTreeMap<u32, u8>,
    wrapper_to_rank: &BTreeMap<u32, u32>,
) -> Result<Vec<TrainerRow>> {
    let mut trainer_rows: Vec<TrainerRow> = Vec::new();
    let mut trainer_missing: Vec<u32> = Vec::new();
    for (entry, ids) in trainers {
        let offered_triggers: std::collections::HashSet<u32> = ids
            .iter()
            .filter_map(|id| wrapper_to_rank.get(id).copied())
            .collect();
        for &spell_id in ids {
            if offered_triggers.contains(&spell_id) {
                continue;
            }
            // LearnSpell wrappers have level zero; use the taught rank for price and level.
            let rank = wrapper_to_rank.get(&spell_id).copied().unwrap_or(spell_id);
            match spell_levels.get(&rank) {
                Some(&lvl) => {
                    let cost = trainer_cost(lvl);
                    let id = CURATED_TRAINER_ID_FLOOR + trainer_rows.len() as u64;
                    trainer_rows.push(TrainerRow {
                        id,
                        trainer_entry: *entry,
                        spell_id,
                        cost,
                        required_level: lvl,
                        learn_skill_line: 0,
                        learn_skill_cap: 75,
                        required_skill: 0,
                        required_skill_value: 0,
                    });
                }
                None => trainer_missing.push(spell_id),
            }
        }
    }
    if !trainer_missing.is_empty() {
        trainer_missing.sort_unstable();
        trainer_missing.dedup();
        eprintln!(
            "spells: WARNING — {} --trainer offering id(s) skipped (not offered): the RANK each resolves to has no imported header — either the offering itself is unimported, or its wrapper resolution points at an unimported trigger (add the missing id to --only, or drop the offering): {:?}",
            trainer_missing.len(),
            trainer_missing,
        );
    }
    let room = CURATED_TRAINER_ID_CEIL - CURATED_TRAINER_ID_FLOOR + 1;
    ensure!(
        trainer_rows.len() as u64 <= room,
        "--trainer offers {} spells, more than the {room} curated trainer offer ids \
         {CURATED_TRAINER_ID_FLOOR}..={CURATED_TRAINER_ID_CEIL} hold; offer fewer",
        trainer_rows.len()
    );
    Ok(trainer_rows)
}

fn fishing_marker_rows() -> Vec<GameSpellEffect> {
    spell_overrides::FISHING_MARKERS
        .iter()
        .map(|&spell_id| GameSpellEffect {
            kind: E_FISH,
            p0_kind: 255,
            ..blank_effect(spell_id, 0)
        })
        .collect()
}

/// The spell family's loads. A full import replaces every spell below `FIXTURE_SPELL_ID_FLOOR`;
/// an `--only` import replaces only the spells it names, and writes a fishing marker only for a
/// named spell. Forms and spell groups replace the ones they name.
fn spell_loads(rows: &SpellRows, only: &[u32], curated_trainers_requested: bool) -> Vec<TableLoad> {
    let family = lyracore_package_delta::SPELL_FAMILY;
    let load = |table, rows: Vec<Row>| {
        if only.is_empty() {
            TableLoad::new(family, table, rows)
        } else {
            TableLoad::scoped(family, table, rows, only.iter().copied().map(u64::from))
        }
    };
    let effects = rows
        .effects
        .iter()
        .chain(
            rows.fishing
                .iter()
                .filter(|row| only.is_empty() || only.contains(&row.spell_id)),
        )
        .map(GameSpellEffect::load_row)
        .collect();
    let forms = rows.headers.iter().flat_map(|header| {
        crate::spell_form::dbc_form_set(header.form_mask, header.form_exclude).map(
            move |(form_id, excluded)| {
                Row::new()
                    .with(
                        "id",
                        lyracore_package_delta::packed_spell_form_id(header.spell_id, form_id),
                    )
                    .with("spell_id", header.spell_id)
                    .with("form_id", form_id)
                    .with("excluded", excluded)
            },
        )
    });
    let mut loads = vec![
        load(
            "game_spell",
            rows.headers.iter().map(GameSpell::load_row).collect(),
        ),
        load("game_spell_effect", effects),
        load(
            "game_spell_reagent",
            rows.reagents.iter().map(ReagentRow::load_row).collect(),
        ),
        load(
            "game_spell_tool",
            rows.tools
                .iter()
                .map(|&(spell_id, [first, second])| {
                    Row::new()
                        .with("spell_id", spell_id)
                        .with("first_item", first)
                        .with("second_item", second)
                })
                .collect(),
        ),
        load(
            "game_creature_ai_spell_metadata",
            rows.eventai_metadata
                .iter()
                .map(AiMetadataRow::load_row)
                .collect(),
        ),
        load(
            "game_spell_follow_up",
            rows.follow_ups
                .iter()
                .map(|&(spell, follow_up)| {
                    Row::new()
                        .with("spell_id", spell)
                        .with("follow_up_spell_id", follow_up)
                })
                .collect(),
        ),
        load(
            "game_spell_area_mode",
            rows.area_modes
                .iter()
                .map(|&(spell_id, index, mode)| {
                    Row::new()
                        .with(
                            "id",
                            lyracore_package_delta::packed_spell_effect_id(spell_id, index),
                        )
                        .with("spell_id", spell_id)
                        .with("mode", mode)
                })
                .collect(),
        ),
        load("game_spell_form", forms.collect()),
        load("game_operator_spell_source", Vec::new()),
    ];
    loads.extend(crate::spell_form::form_loads(&rows.forms));
    if curated_trainers_requested {
        loads.push(TableLoad::new(
            family,
            "game_trainer_spell",
            rows.trainers.iter().map(TrainerRow::load_row).collect(),
        ));
    }
    loads
}

fn trainer_cost(required_level: u8) -> u32 {
    (required_level.max(1) as u32) * 50
}

fn kind_name(kind: u8) -> &'static str {
    match kind {
        E_DAMAGE => "E_DAMAGE",
        E_HEAL => "E_HEAL",
        E_ENERGIZE => "E_ENERGIZE",
        E_DISPEL => "E_DISPEL",
        E_TRIGGER => "E_TRIGGER",
        E_TAUNT => "E_TAUNT",
        E_CREATE_ITEM => "E_CREATE_ITEM",
        E_CHARGE => "E_CHARGE",
        E_BLINK => "E_BLINK",
        E_RECALL_HOME => "E_RECALL_HOME",
        E_TELEPORT_UNITS => "E_TELEPORT_UNITS",
        E_PERSISTENT_AREA => "E_PERSISTENT_AREA",
        E_OPEN_LOCK => "E_OPEN_LOCK",
        E_CONVERT_RESOURCE => "E_CONVERT_RESOURCE",
        E_JUDGEMENT => "E_JUDGEMENT",
        E_ADD_COMBO => "E_ADD_COMBO",
        E_FINISHER_DAMAGE => "E_FINISHER_DAMAGE",
        E_RESURRECT => "E_RESURRECT",
        E_PICKPOCKET => "E_PICKPOCKET",
        E_INTERRUPT => "E_INTERRUPT",
        E_THREAT => "E_THREAT",
        E_KNOCK_BACK => "E_KNOCK_BACK",
        E_REPUTATION => "E_REPUTATION",
        E_ADD_HONOR => "E_ADD_HONOR",
        E_SKILL => "E_SKILL",
        lyracore_shared::spell::taxonomy::E_PARRY => "E_PARRY",
        lyracore_shared::spell::taxonomy::E_BLOCK => "E_BLOCK",
        E_NEXT_SWING => "E_NEXT_SWING",
        E_WEAPON_STRIKE => "E_WEAPON_STRIKE",
        E_SET_STANCE => "E_SET_STANCE",
        E_SUMMON_PET => "E_SUMMON_PET",
        E_SUMMON_CRITTER => "E_SUMMON_CRITTER",
        E_SUMMON_GUARDIANS => "E_SUMMON_GUARDIANS",
        E_SUMMON_TOTEM => "E_SUMMON_TOTEM",
        E_ADD_EXTRA_ATTACKS => "E_ADD_EXTRA_ATTACKS",
        E_INSTAKILL => "E_INSTAKILL",
        E_SUMMON_POSSESSED => "E_SUMMON_POSSESSED",
        E_ADD_FARSIGHT => "E_ADD_FARSIGHT",
        E_ENCHANT_HELD_ITEM => "E_ENCHANT_HELD_ITEM",
        E_ENCHANT_ITEM => "E_ENCHANT_ITEM",
        E_ENCHANT_ITEM_TEMPORARY => "E_ENCHANT_ITEM_TEMPORARY",
        E_INEBRIATE => "E_INEBRIATE",
        E_LEARN_SPELL => "E_LEARN_SPELL",
        E_REVIVE_PET => "E_REVIVE_PET",
        E_DISMISS_PET => "E_DISMISS_PET",
        E_DRAIN_HAPPINESS => "E_DRAIN_HAPPINESS",
        E_DRAIN_MANA => "E_DRAIN_MANA",
        E_SEND_EVENT => "E_SEND_EVENT",
        E_QUEST_COMPLETE => "E_QUEST_COMPLETE",
        E_CAST_FRIEND_OR_FOE => "E_CAST_FRIEND_OR_FOE",
        E_SUMMON_HOSTILE => "E_SUMMON_HOSTILE",
        E_DISTRACT => "E_DISTRACT",
        E_HEAL_MAX_HEALTH => "E_HEAL_MAX_HEALTH",
        E_TAME_CREATURE => "E_TAME_CREATURE",
        E_FEED_PET => "E_FEED_PET",
        E_POWER_BURN => "E_POWER_BURN",
        E_DUEL => "E_DUEL",
        E_SUMMON_OBJECT => "E_SUMMON_OBJECT",
        E_PLACE_TRAP => "E_PLACE_TRAP",
        E_SUMMON_PLAYER => "E_SUMMON_PLAYER",
        E_SELF_RESURRECT => "E_SELF_RESURRECT",
        E_SCRIPTED => "E_SCRIPTED",
        A_PERIODIC_DAMAGE => "A_PERIODIC_DAMAGE",
        A_PERIODIC_HEAL => "A_PERIODIC_HEAL",
        A_PERIODIC_ENERGIZE => "A_PERIODIC_ENERGIZE",
        A_PERIODIC_TRIGGER => "A_PERIODIC_TRIGGER",
        A_PERIODIC_SELF_TRIGGER => "A_PERIODIC_SELF_TRIGGER",
        A_MOD_STAT => "A_MOD_STAT",
        A_MOD_RESISTANCE => "A_MOD_RESISTANCE",
        A_ABSORB => "A_ABSORB",
        A_SPLIT_DAMAGE_FLAT => "A_SPLIT_DAMAGE_FLAT",
        A_REFLECT_SCHOOL => "A_REFLECT_SCHOOL",
        A_MOD_COMBAT => "A_MOD_COMBAT",
        A_MOD_SPEED => "A_MOD_SPEED",
        A_MOD_HEALTH_POWER => "A_MOD_HEALTH_POWER",
        A_MOD_HEALING => "A_MOD_HEALING",
        A_INERT => "A_INERT",
        A_MOD_SKILL => "A_MOD_SKILL",
        A_MOD_DAMAGE_TAKEN => "A_MOD_DAMAGE_TAKEN",
        A_MOD_ATTACK_DAMAGE_TAKEN => "A_MOD_ATTACK_DAMAGE_TAKEN",
        E_SANCTUARY => "E_SANCTUARY",
        A_MOD_DAMAGE_DONE_FLAT => "A_MOD_DAMAGE_DONE_FLAT",
        A_MOD_DAMAGE_TAKEN_FLAT => "A_MOD_DAMAGE_TAKEN_FLAT",
        A_MOD_SCHOOL_CRIT => "A_MOD_SCHOOL_CRIT",
        A_MOD_DAMAGE_DONE_PCT => "A_MOD_DAMAGE_DONE_PCT",
        A_MOD_HEALING_TAKEN => "A_MOD_HEALING_TAKEN",
        A_MOD_POWER_COST_FLAT => "A_MOD_POWER_COST_FLAT",
        A_MOD_POWER_COST_PCT => "A_MOD_POWER_COST_PCT",
        A_SHAPESHIFT => "A_SHAPESHIFT",
        A_FORM_POWER_RETAINED => "A_FORM_POWER_RETAINED",
        A_FORM_ENTRY_CHANCE => "A_FORM_ENTRY_CHANCE",

        A_CONTROL => "A_CONTROL",
        A_IMMUNITY => "A_IMMUNITY",
        A_FLAG => "A_FLAG",
        A_PROC_TRIGGER => "A_PROC_TRIGGER",
        A_PROC_DAMAGE => "A_PROC_DAMAGE",
        A_SELF_RESURRECT => "A_SELF_RESURRECT",
        A_MOD_POWER_REGEN_PCT => "A_MOD_POWER_REGEN_PCT",
        A_DAMAGE_SHIELD => "A_DAMAGE_SHIELD",
        A_MOD_POWER_REGEN => "A_MOD_POWER_REGEN",
        A_MOD_HEALTH_REGEN => "A_MOD_HEALTH_REGEN",
        A_MOD_REGEN => "A_MOD_REGEN",
        A_MOD_HEALTH_REGEN_PCT => "A_MOD_HEALTH_REGEN_PCT",
        A_MANA_REGEN_INTERRUPT => "A_MANA_REGEN_INTERRUPT",
        _ => "?",
    }
}

pub(crate) fn run_vmangos_snapshot(source: &str, data_dir: &str, path: &str) -> Result<()> {
    let source = crate::world_source::WorldSource::open_report(Path::new(source))?;
    let (spells, manifest) = crate::vmangos_spell::read(&source)?;
    let (rows, cov, _) =
        derive_spell_rows(&open_spell_tables(Path::new(data_dir), spells)?, &[], &[])?;
    eprintln!(
        "World Source Compatibility Manifest\n{}",
        serde_json::to_string_pretty(&manifest)?
    );
    save_snapshot(&rows, &cov, path)
}

pub(crate) fn world_plan(
    source: &impl crate::dump::TableRows,
    data_dir: &str,
) -> Result<crate::world_import::DumpPlan> {
    selected_world_plan(source, data_dir, &[], &[])
}

fn class_lesson_targets(spell: &Spell) -> Option<Vec<u32>> {
    let mut targets = Vec::new();
    for (i, &kind) in spell.effect.iter().enumerate() {
        if kind == 0 {
            continue;
        }
        if kind != EFFECT_LEARN_SPELL || teaches_caster_pet(kind, spell.implicit_target_a[i]) {
            return None;
        }
        targets.push(spell.effect_trigger_spell[i]);
    }
    (!targets.is_empty()).then_some(targets)
}

fn selected_spell_rows(
    tables: &SpellTables,
    only: &mut Vec<u32>,
    trainers: &[(u32, Vec<u32>)],
    listed: &BTreeSet<u32>,
) -> Result<(SpellRows, Coverage, Vec<String>)> {
    if trainers.is_empty() {
        return derive_spell_rows(tables, only, trainers);
    }

    let mut lessons = BTreeMap::<u32, Vec<_>>::new();
    for spell in &tables.spells {
        if let Some(targets) = class_lesson_targets(spell) {
            lessons
                .entry(targets[0])
                .or_default()
                .push((spell.id, targets));
        }
    }

    let mut chosen = BTreeMap::new();
    let mut offers = Vec::new();
    for (entry, ranks) in trainers {
        let mut ids = Vec::new();
        for &rank in ranks {
            // Bear Form also teaches Growl and Maul. Never add an unrequested ability.
            let lesson = lessons.get(&rank).and_then(|candidates| {
                candidates
                    .iter()
                    .filter(|(_, targets)| targets.iter().all(|id| ranks.contains(id)))
                    .min_by_key(|(id, targets)| (targets.len(), !listed.contains(id), *id))
            });
            if let Some(&(id, _)) = lesson {
                chosen.insert(id, rank);
                ids.push(id);
            } else {
                ids.push(rank);
            }
        }
        offers.push((*entry, ids));
    }
    if !only.is_empty() {
        only.extend(chosen.keys().copied());
        only.sort_unstable();
        only.dedup();
    }
    let (rows, coverage, samples) = derive_spell_rows(tables, only, &offers)?;
    for (lesson, rank) in chosen {
        ensure!(
            rows.effects.iter().any(|effect| effect.spell_id == lesson
                && effect.kind == E_LEARN_SPELL
                && effect.trigger_spell == rank),
            "trainer lesson {lesson} did not import its learn effect for {rank}"
        );
    }
    let taught: BTreeSet<_> = lessons
        .values()
        .flatten()
        .flat_map(|(_, targets)| targets.iter().copied())
        .collect();
    let imported_lessons: BTreeSet<_> = rows
        .effects
        .iter()
        .filter(|effect| effect.kind == E_LEARN_SPELL && effect.trigger_spell != 0)
        .map(|effect| effect.spell_id)
        .collect();
    let direct_with_lesson = rows
        .trainers
        .iter()
        .filter(|row| !imported_lessons.contains(&row.spell_id) && taught.contains(&row.spell_id))
        .count();
    ensure!(
        direct_with_lesson == 0,
        "{direct_with_lesson} direct trainer offers still have a teaching spell"
    );
    Ok((rows, coverage, samples))
}

pub(crate) fn selected_world_plan(
    source: &impl crate::dump::TableRows,
    data_dir: &str,
    only: &[u32],
    trainers: &[(u32, Vec<u32>)],
) -> Result<crate::world_import::DumpPlan> {
    let (spells, manifest) = {
        let (spells, manifest) = crate::vmangos_spell::read(source)?;
        (spells, Some(serde_json::to_string_pretty(&manifest)?))
    };
    if let Some(spell) = spells
        .iter()
        .find(|s| lyracore_package_delta::ids::is_operator_spell_id(s.id))
    {
        anyhow::bail!(
            "spell_template entry {} belongs to the Operator Spell Range",
            spell.id
        );
    }
    let tables = open_spell_tables(Path::new(data_dir), spells)?;
    let mut only = only.to_vec();
    let mut listed = BTreeSet::new();
    if !trainers.is_empty() {
        for table in ["npc_trainer", "npc_trainer_template"] {
            for row in source.columns(table, &["spell"])?.iter() {
                listed.insert(row.number::<u32>("spell")?);
            }
        }
    }
    let (mut rows, cov, _) = selected_spell_rows(&tables, &mut only, trainers, &listed)?;
    let replaced: std::collections::HashSet<_> =
        rows.fishing.iter().map(GameSpellEffect::row_id).collect();
    rows.effects
        .retain(|effect| !replaced.contains(&effect.row_id()));
    let mut loads = spell_loads(&rows, &only, !trainers.is_empty());
    loads.extend(groups::loads(source, &tables.spells, &rows)?);

    Ok(crate::world_import::DumpPlan {
        loads,
        // A scoped supplement must preserve the last full catalogue's import stamp.
        stamps: if only.is_empty() {
            vec![(lyracore_package_delta::SPELL_FAMILY, cov.spells as u64)]
        } else {
            Vec::new()
        },
        world_source_manifest: manifest,
        ..Default::default()
    })
}

fn save_snapshot(rows: &SpellRows, cov: &Coverage, path: &str) -> Result<()> {
    let json = write_snapshot(rows);

    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
    }
    std::fs::write(path, json.as_bytes()).with_context(|| format!("write {path}"))?;

    eprintln!(
        "spells: wrote base snapshot to {path} — {} spells, {} effects, {} bytes. No database was touched.",
        cov.spells,
        cov.effects,
        json.len(),
    );
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_AIMS_AT_ENEMIES, CAST_FLAG_REFUSES_SELF_CAST,
    };

    /// One load of every table the spell family builds, each with rows but the cleared
    /// Operator spell sources: Fireball with a Form Set, a reagent, EventAI metadata, a follow-up
    /// and a curated trainer offer, Battle Stance, and spell group 1007.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let mut fireball = crate::spell_snapshot::tests::header(133, "Fireball");
        fireball.form_mask = 1 << (17 - 1);
        let rows = SpellRows {
            headers: vec![fireball],
            effects: vec![blank_effect(133, 0)],
            tools: vec![(133, [25, 0])],
            reagents: vec![ReagentRow {
                id: 133 << 3,
                spell_id: 133,
                item_entry: 25,
                count: 1,
            }],
            eventai_metadata: vec![AiMetadataRow {
                spell_id: 133,
                exclude_caster: true,
                aura_1: 0,
                aura_2: 0,
                aura_3: 0,
                effect_delay: 0,
                later_source: false,
            }],
            follow_ups: vec![(133, 116)],
            area_modes: vec![(133, 0, 15)],
            trainers: vec![TrainerRow {
                id: CURATED_TRAINER_ID_FLOOR,
                trainer_entry: 5_090_042,
                spell_id: 133,
                cost: 100,
                required_level: 1,
                learn_skill_line: 0,
                learn_skill_cap: 0,
                required_skill: 0,
                required_skill_value: 0,
            }],
            forms: crate::spell_form::form_rows(&crate::spell_form::tests::build_5875_rows()[1..2]),
            ..Default::default()
        };
        let mut loads = spell_loads(&rows, &[], true);
        let groups = crate::world_source::fixture_sql(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER); CREATE TABLE spell_group (group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER,
                 build_min INTEGER, build_max INTEGER, PRIMARY KEY (group_id, group_spell_id, spell_id));
             INSERT INTO spell_group VALUES (1007, 0, 20911, 0, 5875);
             CREATE TABLE spell_group_stack_rules (group_id INTEGER, build INTEGER, stack_rule INTEGER,
                 PRIMARY KEY (group_id, build));
             INSERT INTO spell_group_stack_rules VALUES (1007, 0, 1);",
        );
        let grouped = SpellRows {
            effects: vec![GameSpellEffect {
                kind: A_MOD_DAMAGE_TAKEN_FLAT,
                ..blank_effect(20911, 0)
            }],
            ..Default::default()
        };
        loads.extend(groups::loads(&groups, &[], &grouped).unwrap());
        loads
    }

    use lyracore_package_delta::ids::PACKAGE_FORM_ID_FLOOR;

    /// The spell loads as the SQL a Shard or SQLite fixture runs: each load's delete, as its
    /// first batch deletes, then its rows.
    pub(crate) fn spell_load_sql(loads: &[TableLoad]) -> Vec<String> {
        let mut sql = Vec::new();
        for load in loads {
            let scope_column = match load.table {
                "game_form" | "game_form_spell" => "form_id",
                "game_spell_group" | "game_spell_group_rule" => "group_id",
                _ => "spell_id",
            };
            match (&load.scope, load.table) {
                // A Package Form's Form Set row belongs to Package Deltas, as in the Module's arm.
                (Some(keys), "game_spell_form") => sql.extend(keys.iter().map(|key| {
                    format!(
                        "DELETE FROM game_spell_form WHERE spell_id = {key} AND form_id < {PACKAGE_FORM_ID_FLOOR}"
                    )
                })),
                (Some(keys), table) => sql.extend(
                    keys.iter()
                        .map(|key| format!("DELETE FROM {table} WHERE {scope_column} = {key}")),
                ),
                (None, "game_trainer_spell") => sql.push(format!(
                    "DELETE FROM game_trainer_spell WHERE id >= {CURATED_TRAINER_ID_FLOOR} AND id <= {CURATED_TRAINER_ID_CEIL}"
                )),
                (None, "game_spell_form") => sql.push(format!(
                    "DELETE FROM game_spell_form WHERE spell_id < 50000 AND form_id < {PACKAGE_FORM_ID_FLOOR}"
                )),
                (None, table) => sql.push(format!("DELETE FROM {table} WHERE spell_id < 50000")),
            }
            sql.extend(load.insert_sql());
        }
        sql
    }
    use lyracore_shared::spell::taxonomy::{A_STEALTH, E_DISMOUNT};

    fn source_spell_fixture() -> Vec<u8> {
        let mut bytes = b"WDBC".to_vec();
        for value in [1u32, 173, 692, 9] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.resize(712, 0);
        bytes.extend_from_slice(b"\0Fixture\0");
        for (column, value) in [
            (0, 509_0003),
            (1, 4),
            (4, 1),
            (5, 9),
            (6, 64),
            (7, 0x0008_0000),
            (8, 32),
            (11, 1 << 16),
            (13, TARGET_FLAG_UNIT_ALLY),
            (18, 1),
            (19, 1234),
            (20, 2345),
            (21, 99),
            (22, 2),
            (23, 88),
            (24, 40),
            (25, 75),
            (26, 3),
            (27, 60),
            (28, 4),
            (29, 7),
            (30, 1),
            (31, 0),
            (32, 33),
            (36, 1),
            (37, 20.0f32.to_bits()),
            (39, 5),
            (41, 987),
            (42, 111),
            (49, 888),
            (50, 2),
            (57, 9),
            (58, u32::MAX),
            (59, 31),
            (60, 1_048_608),
            (61, 6),
            (62, 6),
            (63, 64),
            (64, 1),
            (65, 2),
            (66, 3),
            (67, 1),
            (68, 2),
            (69, 3),
            (70, 0.25f32.to_bits()),
            (71, 0.5f32.to_bits()),
            (72, 0.75f32.to_bits()),
            (73, 1.5f32.to_bits()),
            (74, 2.5f32.to_bits()),
            (75, 3.5f32.to_bits()),
            (76, 6),
            (77, 14),
            (78, 20),
            (79, 1),
            (80, 2),
            (81, 3),
            (82, 6),
            (83, 1),
            (84, 6),
            (85, 21),
            (86, 22),
            (87, 23),
            (88, 1),
            (89, 2),
            (90, 0),
            (91, 29),
            (92, 8),
            (93, 0),
            (94, 1000),
            (95, 2000),
            (96, 3000),
            (97, 0.5f32.to_bits()),
            (98, 1.5f32.to_bits()),
            (99, 2.5f32.to_bits()),
            (100, 4),
            (101, 5),
            (102, 6),
            (103, 123),
            (104, 456),
            (105, 789),
            (106, 2),
            (107, 3),
            (108, 4),
            (109, 1011),
            (110, 1012),
            (111, 1013),
            (112, 4.5f32.to_bits()),
            (113, 5.5f32.to_bits()),
            (114, 6.5f32.to_bits()),
            (119, 999),
            (120, 1),
            (157, 133),
            (158, 1000),
            (160, 3),
            (161, 0x8000_0001),
            (162, 0x1234_5678),
            (163, 4),
            (165, 2),
        ] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    fn authored_table<T: DbcTable>(fields: u32, rows: &[&[u32]]) -> T {
        let mut bytes = b"WDBC".to_vec();
        for value in [rows.len() as u32, fields, fields * 4, 1] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for row in rows {
            for column in 0..fields as usize {
                bytes.extend_from_slice(&row.get(column).copied().unwrap_or(0).to_le_bytes());
            }
        }
        bytes.push(0);
        T::read(&mut std::io::Cursor::new(bytes)).unwrap()
    }

    fn reagent(row: &ReagentRow) -> (u64, u32, u32, u32) {
        (row.id, row.spell_id, row.item_entry, row.count)
    }

    fn load_effects(loads: &[TableLoad]) -> rusqlite::Connection {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE game_spell_effect (
                id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,
                radius_yd,chain_targets,trigger_spell,effect_mechanic,p_0,p_0_kind,p_1,script_id,
                enters_combat,points_per_combo,bonus_coefficient,equip_supported,modifier_mask_high
            )",
        )
        .unwrap();
        for sql in loads
            .iter()
            .filter(|load| load.table == "game_spell_effect")
            .flat_map(TableLoad::insert_sql)
        {
            db.execute_batch(&sql).unwrap();
        }
        db
    }

    fn fixture_tables() -> SpellTables {
        SpellTables {
            spells: read_spells(&source_spell_fixture()).unwrap(),
            shapeshift_forms: Vec::new(),
            cast_times: authored_table(4, &[&[1, 1500, 0, 1500]]),
            ranges: authored_table(22, &[&[1, 0, 35.0f32.to_bits()]]),
            durations: authored_table(4, &[&[1, 12000, 0, 12000]]),
            visuals: authored_table(16, &[]),
            radii: authored_table(4, &[&[1, 7.0f32.to_bits()], &[2, 9.0f32.to_bits()]]),
        }
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn world_source_skill_auras_follow_the_spell_sql_plan() {
        let source = crate::world_source::WorldSource::open(Path::new(
            &std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap(),
        ))
        .unwrap();
        let plan = world_plan(&source, &std::env::var("LYRACORE_TEST_DBC").unwrap()).unwrap();
        let db = load_effects(&plan.loads);
        for (spell, index, points, line, permanent) in [
            (7515, 0, 3, 95, 0),
            (20597, 0, 5, 43, 1),
            (20597, 1, 5, 55, 1),
            (20864, 0, 5, 54, 1),
            (20864, 1, 5, 160, 1),
            (20595, 0, 5, 46, 1),
            (27720, 0, 13, 95, 0),
            (7824, 0, 10, 164, 0),
            (26613, 1, -100, 95, 0),
            (7038, 0, -100, 43, 0),
        ] {
            let actual = db.query_row(
                "SELECT kind,base_points,p_0,p_0_kind,p_1,equip_supported FROM game_spell_effect WHERE spell_id = ?1 AND effect_index = ?2",
                [spell, index],
                |row| Ok((row.get::<_, u8>(0)?, row.get::<_, i32>(1)?, row.get::<_, i32>(2)?, row.get::<_, u8>(3)?, row.get::<_, i32>(4)?, row.get::<_, bool>(5)?)),
            ).unwrap();
            assert_eq!(
                actual,
                (189, points, line, 18, permanent, spell != 26613),
                "spell {spell} effect {index}"
            );
        }
        let path =
            std::env::temp_dir().join(format!("skill-spell-plan-{}.json", std::process::id()));
        let mut statements = spell_load_sql(&plan.loads);
        let client = std::env::var("LYRACORE_TEST_DBC").unwrap();
        let globals = crate::world_import::globals_loads(&source, Some(&client)).unwrap();
        let dbc = crate::dbc::replacement_plan(&source, &client)
            .unwrap()
            .loads;
        let catalogue = crate::dbc::catalogue_loads(&client, &source).unwrap();
        for load in globals.iter().chain(&dbc).chain(&catalogue) {
            if matches!(
                load.table,
                "game_createinfo_spell"
                    | "game_level_stats"
                    | "game_crit_per_agility"
                    | "game_dodge_per_agility"
                    | "game_skill_ability"
                    | "game_skill_availability"
            ) {
                statements.push(format!("DELETE FROM {}", load.table));
                statements.extend(load.insert_sql());
            }
        }
        std::fs::write(&path, serde_json::to_vec(&statements).unwrap()).unwrap();
        let output = std::process::Command::new("cargo")
            .current_dir(lyracore_test_support::core_root())
            .args([
                "test",
                "--locked",
                "-p",
                "lyracore-module",
                "--test",
                "native_conformance",
                "skills::",
                "--",
                "--ignored",
                "--test-threads=1",
            ])
            .env("LYRACORE_SKILL_SPELL_PLAN", &path)
            .output()
            .unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(
            output.status.success(),
            "full spell import through gameplay failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn equip_review_vmangos_spell_plans_execute_in_sqlite() {
        let path = std::env::temp_dir().join(format!("equip-spell-plan-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let tables = fixture_tables();
        let mut archive = wow_mpq::ArchiveBuilder::new();
        macro_rules! add {
            ($table:expr, $name:literal) => {{
                let mut bytes = Vec::new();
                $table.write(&mut bytes).unwrap();
                archive = archive.add_file_data(bytes, concat!("DBFilesClient\\", $name));
            }};
        }
        add!(tables.cast_times, "SpellCastTimes.dbc");
        add!(tables.ranges, "SpellRange.dbc");
        add!(tables.durations, "SpellDuration.dbc");
        add!(tables.radii, "SpellRadius.dbc");
        add!(tables.visuals, "SpellVisual.dbc");
        add!(
            SpellShapeshiftForm { rows: Vec::new() },
            "SpellShapeshiftForm.dbc"
        );
        archive.build(path.join("dbc.MPQ")).unwrap();
        let source = crate::vmangos_spell::fixture();
        let connection = source.fixture_connection();
        connection.execute_batch("CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER);
            CREATE TABLE spell_group(group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER, build_min INTEGER, build_max INTEGER);
            CREATE TABLE npc_trainer(entry INTEGER, spell INTEGER, build_min INTEGER, build_max INTEGER);
            CREATE TABLE npc_trainer_template(entry INTEGER, spell INTEGER, build_min INTEGER, build_max INTEGER);
            CREATE TABLE spell_group_stack_rules(group_id INTEGER, build INTEGER, stack_rule INTEGER);").unwrap();
        connection.execute_batch("DELETE FROM spell_template; INSERT INTO spell_template (entry,build,name,effect1,effectApplyAuraName1,effectBasePoints1,effectDieSides1,effectImplicitTargetA1,equippedItemClass) VALUES (7598,5875,'Critical fixture',6,52,1,1,1,-1),(15438,5875,'Thorns',6,15,2,1,1,-1),(18378,5875,'Mana regeneration fixture',6,85,7,1,1,-1); INSERT INTO spell_template (entry,build,name,effect3,effectApplyAuraName3,effectBasePoints3,effectDieSides3,effectImplicitTargetA3,equippedItemClass) VALUES (12956,5875,'Health regeneration fixture',6,161,2,1,1,-1)").unwrap();
        let plans = [
            world_plan(&source, path.to_str().unwrap()),
            selected_world_plan(
                &source,
                path.to_str().unwrap(),
                &[7598, 15438, 18378, 12956],
                &[],
            ),
        ];
        let supplement = selected_world_plan(
            &source,
            path.to_str().unwrap(),
            &[7598],
            &[(913, vec![7598])],
        );
        std::fs::remove_dir_all(path).unwrap();
        let [full, scoped] = plans.map(Result::unwrap);
        let supplement = supplement.unwrap();
        assert!(supplement.stamps.is_empty());
        assert!(supplement
            .loads
            .iter()
            .any(|load| load.table == "game_trainer_spell" && load.rows.len() == 1));
        assert_eq!(full.stamps, [(lyracore_package_delta::SPELL_FAMILY, 4)]);
        assert!(scoped.stamps.is_empty());
        for plan in [full, scoped] {
            let db = load_effects(&plan.loads);
            let supported: bool = db
                .query_row(
                    "SELECT equip_supported FROM game_spell_effect WHERE spell_id = 7598",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(supported);
            for (spell, index, kind, amount) in [
                (18378, 0, A_MOD_POWER_REGEN, 8),
                (12956, 2, A_MOD_HEALTH_REGEN, 3),
                (15438, 0, A_DAMAGE_SHIELD, 3),
            ] {
                let actual = db.query_row("SELECT kind,base_points,period_ms,equip_supported FROM game_spell_effect WHERE spell_id=?1 AND effect_index=?2",[spell,index],|row| Ok((row.get::<_,u8>(0)?,row.get::<_,i32>(1)?,row.get::<_,u32>(2)?,row.get::<_,bool>(3)?))).unwrap();
                assert_eq!(actual, (kind, amount, 0, true));
            }
        }
    }

    #[test]
    fn equip_review_1719_and_17538_ignore_equipment_masks_when_class_is_unrestricted() {
        for (spell, auras, points, misc) in [
            (1719, [52, 87, 77], [99, 19, -1], [0, 127, 5]),
            (17538, [29, 52, 0], [24, 1, 0], [1, 0, 0]),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: spell,
                equipment: [u32::MAX, u32::MAX, 0],
                effect: [6, 6, if spell == 1719 { 6 } else { 0 }],
                effect_aura: auras,
                effect_base_points: points,
                effect_die_sides: [1, 1, 1],
                effect_misc_value: misc,
                implicit_target_a: [1, 1, 1],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let crit = rows
                .effects
                .iter()
                .find(|effect| effect.kind == A_MOD_COMBAT && effect.p0 == i32::from(COMBAT_CRIT))
                .expect("unrestricted cast must retain its crit modifier");
            assert!(crit.equip_supported, "spell {spell}");
        }
    }

    #[test]
    fn equip_review_unsupported_cast_modifiers_retain_an_aura_kind() {
        for (spell, aura, points, mask) in [(14097, 102, 44, 0), (14097, 131, 44, 0)] {
            let effect = equip_review_effect(spell, aura, points, mask, (6, 1, 0));
            assert!(
                effect.kind & 0x80 != 0,
                "spell {spell}, aura {aura} lost its holder"
            );
            assert!(!effect.equip_supported);
        }
    }

    #[test]
    fn absorb_scaling_uses_the_family_and_the_low_level_penalty() {
        let dbc = fixture_tables();
        let coefficient = |family_name, family_flags, aura, spell_level| {
            let spell = Spell {
                family_name,
                family_flags,
                spell_level,
                effect_aura: [aura, 0, 0],
                icon_id: 207,
                category: 56,
                bonus_coefficient: Some([1.0; 3]),
                ..Default::default()
            };
            spell_bonus_coefficient(&spell, &dbc, 0, A_ABSORB)
        };
        assert!((coefficient(6, 1, 69, 6) - 0.0475).abs() < 1e-6);
        for (family, mask) in [(6, 1), (3, 8), (3, 524544), (5, 0)] {
            assert_eq!(coefficient(family, mask, 69, 60), 0.1);
        }
        assert_eq!(coefficient(3, 524288, 69, 60), 0.0);
        assert_eq!(coefficient(3, 32768, 97, 60), 0.0);
        assert_eq!(coefficient(0, 0, 69, 60), 0.0);
    }

    #[test]
    fn downranking_penalizes_only_default_coefficients_below_twenty() {
        // SpellCaster.cpp:1742-1752,1805-1811. Explicit coefficients already include the penalty.
        let dbc = fixture_tables();
        for (spell_level, penalty) in [
            (0, 1.0),
            (1, 0.2875),
            (10, 0.625),
            (19, 0.9625),
            (20, 1.0),
            (21, 1.0),
            (60, 1.0),
        ] {
            let mut spell = Spell {
                spell_level,
                casting_time_index: 1,
                effect: [2, 0, 0],
                ..Default::default()
            };
            let direct = spell_bonus_coefficient(&spell, &dbc, 0, E_DAMAGE);
            assert!((direct - 1500.0 / 3500.0 * penalty).abs() < 1e-6);

            spell.effect[0] = 6;
            spell.effect_aura[0] = 8;
            spell.duration = 1;
            spell.effect_amplitude[0] = 3000;
            let tick = spell_bonus_coefficient(&spell, &dbc, 0, A_PERIODIC_HEAL);
            assert!((tick - 0.2 * penalty).abs() < 1e-6);

            for explicit in [0.0, 0.5] {
                spell.bonus_coefficient = Some([explicit, -1.0, -1.0]);
                assert_eq!(
                    spell_bonus_coefficient(&spell, &dbc, 0, A_PERIODIC_HEAL),
                    explicit
                );
            }
        }
    }

    #[test]
    fn default_coefficient_penalises_stun_and_not_fear_effects() {
        let dbc = fixture_tables();
        let spell = |aura| Spell {
            id: 1,
            effect: [2, 6, 0],
            effect_aura: [0, aura, 0],
            implicit_target_a: [6, 6, 0],
            casting_time_index: 1,
            spell_level: 60,
            ..Default::default()
        };
        // vmangos GetCastTimeForBonus: 1500 ms, truncated after each -5%: 1425, then 1353.
        assert_eq!(
            spell_bonus_coefficient(&spell(12), &dbc, 0, E_DAMAGE),
            1353.0 / 3500.0
        );
        assert_eq!(
            spell_bonus_coefficient(&spell(7), &dbc, 0, E_DAMAGE),
            1500.0 / 3500.0
        );
    }

    #[test]
    fn immunity_preserves_the_named_source_among_shared_effect_kinds() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                id: 8127,
                effect: [91, 3, 0],
                implicit_target_a: [6, 6, 0],
                ..Default::default()
            },
            Spell {
                id: 90001,
                effect: [6, 6, 6],
                effect_aura: [24, 21, 64],
                implicit_target_a: [1, 1, 6],
                ..Default::default()
            },
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let sources = |id| {
            rows.effects
                .iter()
                .filter(|e| e.spell_id == id)
                .map(|e| (e.kind, e.p1))
                .collect::<Vec<_>>()
        };
        assert_eq!(sources(8127), [(E_SCRIPTED, 91), (E_SCRIPTED, 0)]);
        assert_eq!(
            sources(90001),
            [
                (A_PERIODIC_ENERGIZE, 24),
                (A_PERIODIC_ENERGIZE, PERIODIC_PERCENT_OF_MAX),
                (A_PERIODIC_ENERGIZE, -1), // Mana leech with no caster gain.
            ]
        );
    }

    #[test]
    fn insignias_import_three_mechanic_immunities_and_escape_artist_imports_none() {
        let mut dbc = fixture_tables();
        for (id, mechanics) in [
            (5579, [7, 11, 12]),
            (23273, [17, 5, 1]),
            (23274, [17, 5, 11]),
            (23276, [17, 5, 12]),
            (23277, [1, 5, 12]),
        ] {
            dbc.spells = vec![Spell {
                id,
                effect: [6; 3],
                effect_aura: [77; 3],
                effect_misc_value: mechanics,
                implicit_target_a: [1; 3],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.effects.len(), 3);
            for (e, mechanic) in rows.effects.iter().zip(mechanics) {
                assert_eq!(
                    (e.kind, e.target, e.p0, e.p1),
                    (A_IMMUNITY, T_SELF, mechanic as i32, 77)
                );
            }
        }
        // Escape Artist's effect 108 is a one-shot purge, never a lasting immunity.
        dbc.spells = vec![Spell {
            id: 20589,
            effect: [108, 108, 0],
            effect_misc_value: [7, 11, 0],
            implicit_target_a: [1, 1, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.effects.len(), 2);
        assert_eq!(
            rows.effects
                .iter()
                .map(|e| (e.kind, e.p0))
                .collect::<Vec<_>>(),
            [(E_DISMOUNT, 7), (E_DISMOUNT, 11)]
        );
    }

    #[test]
    fn stinger_charge_imports_movement_weapon_strike_and_knockback() {
        let mut dbc = fixture_tables();
        for id in [25190, 25191] {
            dbc.spells = vec![Spell {
                id,
                name: "Stinger Charge".into(),
                effect: [96, 58, 98],
                implicit_target_a: [6; 3],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let hits: Vec<_> = rows.effects.iter().map(|e| (e.kind, e.target)).collect();
            assert_eq!(
                hits,
                [
                    (E_CHARGE, T_TARGET_ENEMY),
                    (E_WEAPON_STRIKE, T_TARGET_ENEMY),
                    (E_KNOCK_BACK, T_TARGET_ENEMY)
                ]
            );
        }
    }

    #[test]
    fn lucifrons_curse_is_harmful_on_the_enemy_area_only() {
        let mut dbc = fixture_tables();
        for (target, negative) in [(15, true), (29, false)] {
            dbc.spells = vec![Spell {
                id: 19703,
                effect: [6, 0, 0],
                effect_aura: [72, 0, 0],
                effect_misc_value: [127, 0, 0],
                effect_base_points: [99, 0, 0],
                implicit_target_a: [22, 0, 0],
                implicit_target_b: [target, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.headers[0].is_negative, negative);
            assert_eq!(
                rows.effects[0].target,
                if negative { T_AREA_ENEMY } else { T_AREA_ALLY }
            );
        }
    }

    #[test]
    fn mechanic_lockouts_are_harmful_even_on_friendly_targets() {
        let mut dbc = fixture_tables();
        for mechanic in [16, 19, 21, 25, 5] {
            dbc.spells = vec![Spell {
                id: 90002,
                effect: [6, 0, 0],
                effect_aura: [77, 0, 0],
                effect_misc_value: [mechanic, 0, 0],
                implicit_target_a: [if mechanic == 19 { 25 } else { 21 }, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.headers[0].is_negative, mechanic != 5);
            assert_eq!(
                rows.effects[0].target,
                if mechanic == 19 {
                    T_TARGET_ANY
                } else {
                    T_TARGET_ALLY
                }
            );
        }
    }

    #[test]
    fn equip_review_inert_curse_of_weakness_keeps_its_debuff_polarity() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 702,
            name: "Curse of Weakness".into(),
            effect: [6, 0, 0],
            effect_aura: [13, 0, 0],
            effect_base_points: [-4, 0, 0],
            effect_die_sides: [1, 0, 0],
            effect_misc_value: [1, 0, 0],
            implicit_target_a: [6, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert!(rows.headers[0].is_negative);
    }

    #[test]
    fn equip_review_inert_dampen_and_amplify_magic_keep_their_buff_polarity() {
        for (spell, points) in [(604, [-11, -21, 0]), (1008, [14, 29, 0])] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: spell,
                effect: [6, 6, 0],
                effect_aura: [14, 115, 0],
                effect_base_points: points,
                effect_die_sides: [1, 1, 0],
                effect_misc_value: [126, 126, 0],
                implicit_target_a: [57, 57, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert!(!rows.headers[0].is_negative, "spell {spell}");
        }
    }

    #[test]
    fn vmangos_finishers_keep_combo_scaling_and_source_flags() {
        let source = crate::vmangos_spell::fixture();
        let connection = source.fixture_connection();
        connection.execute_batch("UPDATE spell_template SET school=0, attributesEx=1049088, spellFamilyName=8, effect2=0, effectPointsPerComboPoint1=5, customFlags=1024, minTargetLevel=7, effectBonusCoefficient1=0.5, startRecoveryCategory=133, startRecoveryTime=1000 WHERE build=5875").unwrap();
        let mut tables = fixture_tables();
        tables.spells = crate::vmangos_spell::read(&source).unwrap().0;
        tables.durations = authored_table(4, &[&[1, 6000, 0, 21000]]);
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        let header = &rows.headers[0];
        assert_ne!(header.cast_flags & CAST_FLAG_COMBO_FINISHER, 0);
        assert_eq!((header.gcd_ms, header.gcd_category), (1000, 133));
        assert_eq!((header.duration_ms, header.max_duration_ms), (6000, 21000));
        assert_eq!(
            (
                header.attributes_ex,
                header.custom_flags,
                header.min_target_level
            ),
            (1049088, 1024, 7)
        );
        let effect = &rows.effects[0];
        assert_eq!(effect.kind, E_FINISHER_DAMAGE);
        assert_eq!(
            (effect.points_per_combo, effect.bonus_coefficient),
            (5.0, 0.5)
        );
    }

    #[test]
    fn an_extra_attack_effect_grants_its_points_to_the_caster() {
        let source = crate::vmangos_spell::fixture();
        let connection = source.fixture_connection();
        // Hand of Justice 15601: one extra attack on the caster.
        connection.execute_batch("UPDATE spell_template SET effect1=19, effectApplyAuraName1=0, effectBasePoints1=0, effectBaseDice1=1, effectDieSides1=1, effectImplicitTargetA1=1, effectImplicitTargetB1=0, effect2=0 WHERE build=5875").unwrap();
        let mut tables = fixture_tables();
        tables.spells = crate::vmangos_spell::read(&source).unwrap().0;
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!(
            (
                effect.kind,
                effect.base_points,
                effect.die_sides,
                effect.target
            ),
            (E_ADD_EXTRA_ATTACKS, 1, 1, T_SELF)
        );
    }

    #[test]
    fn far_sight_places_a_focus_at_the_destination_or_database_position() {
        for (id, implicit, target) in [
            (6196, 0, T_GROUND_AREA),
            (6197, 0, T_GROUND_AREA),
            (21171, 17, T_GROUND_AREA_AT_TARGET_POSITION),
        ] {
            let effect = temporary_enchantment_effect(&format!("UPDATE spell_template SET entry={id},effect1=72,effectImplicitTargetA1={implicit},effect2=0"));
            assert_eq!((effect.kind, effect.target), (E_ADD_FARSIGHT, target));
        }
    }

    #[test]
    fn divine_intervention_kills_the_caster_even_when_the_spell_targets_an_ally() {
        let e = temporary_enchantment_effect("UPDATE spell_template SET entry=19752, effect1=0, effect2=0, effect3=1, effectImplicitTargetA3=1, targets=2");
        assert_eq!((e.kind, e.target), (E_INSTAKILL, T_SELF));
    }

    #[test]
    fn summoned_eyes_keep_the_creature_entry_and_possessing_caster() {
        for (id, entry) in [(126, 4277), (6272, 1352), (11403, 7863)] {
            let e = temporary_enchantment_effect(&format!("UPDATE spell_template SET entry={id}, effect1=73, effectMiscValue1={entry}, effectImplicitTargetA1=32, effect2=0"));
            assert_eq!(
                (e.kind, e.target, e.p0, e.p0_kind),
                (E_SUMMON_POSSESSED, T_SELF, entry, P_ENTRY)
            );
        }
    }

    #[test]
    fn scripted_threat_preserves_nearby_and_area_selection_on_either_side() {
        for (id, a, b) in [(23015, 38, 0), (21794, 25, 38), (24211, 22, 7)] {
            let e = temporary_enchantment_effect(&format!("UPDATE spell_template SET entry={id}, effect1=63, effectImplicitTargetA1={a},effectImplicitTargetB1={b},effect2=0"));
            assert_eq!((e.kind, e.target), (E_THREAT, T_SCRIPTED));
        }
    }

    #[test]
    fn create_item_uses_the_caster_when_target_b_names_it() {
        let e=temporary_enchantment_effect("UPDATE spell_template SET effect1=24,effectItemType1=5184,effectImplicitTargetA1=21,effectImplicitTargetB1=1,effect2=0");
        assert_eq!((e.kind, e.target), (E_CREATE_ITEM, T_SELF));
    }

    #[test]
    fn disarm_trap_keeps_the_gameobject_target_and_lock_type() {
        let e = temporary_enchantment_effect("UPDATE spell_template SET entry=1842, effect1=33, effectImplicitTargetA1=23,effectMiscValue1=4,effect2=0");
        assert_eq!((e.kind, e.target, e.p0), (E_OPEN_LOCK, T_GAMEOBJECT, 4));
    }

    #[test]
    fn permanent_enchant_passes_the_enchantment_id_to_the_item_route() {
        let effect = temporary_enchantment_effect("UPDATE spell_template SET effect1=53, effectApplyAuraName1=0, effectMiscValue1=1887, effectImplicitTargetA1=0, effect2=0 WHERE build=5875");
        assert_eq!(
            (effect.kind, effect.p0, effect.p0_kind, effect.target),
            (E_ENCHANT_ITEM, 1887, P_ENCHANT_ID, T_SELF)
        );
    }

    #[test]
    fn held_enchants_keep_the_party_or_self_recipient_and_enchantment() {
        for (id, implicit, enchant, target) in
            [(8514, 20, 1783, T_PARTY_AREA), (1054, 1, 1803, T_SELF)]
        {
            let e = temporary_enchantment_effect(&format!("UPDATE spell_template SET entry={id}, effect1=92, effectApplyAuraName1=0, effectMiscValue1={enchant}, effectImplicitTargetA1={implicit}, effectImplicitTargetB1=0, effectBasePoints1=-1, effect2=0"));
            assert_eq!(
                (e.kind, e.p0, e.p0_kind, e.base_points, e.target),
                (E_ENCHANT_HELD_ITEM, enchant, P_ENCHANT_ID, 0, target)
            );
        }
    }

    #[test]
    fn linked_auras_keep_the_child_and_split_damage_keeps_the_school_mask() {
        let child = temporary_enchantment_effect("UPDATE spell_template SET entry=22812,effect1=6,effectApplyAuraName1=192,effectTriggerSpell1=22839,effectImplicitTargetA1=1,effect2=0");
        assert_eq!((child.kind, child.p0, child.p1), (A_FLAG, 22839, 192));
        let split = equip_review_effect(25228, 81, 29, 127, (119, 1, 0));
        assert_eq!(
            (split.kind, split.p0, split.p1, split.base_points),
            (A_FLAG, 127, 81, 30)
        );
    }

    #[test]
    fn item_summons_keep_the_entry_and_select_the_caster_for_placement() {
        for (effect, entry, implicit, tag) in [
            (86, 4, 40, P_RAW),
            (28, 698, 32, P_ENTRY),
            (42, 8324, 46, P_ENTRY),
            (41, 15163, 49, P_ENTRY),
            (41, 14337, 0, P_ENTRY),
            (42, 2678, 18, P_ENTRY),
            (76, 181084, 18, P_GAMEOBJECT_ENTRY),
            (112, 11859, 18, P_ENTRY),
        ] {
            let row=temporary_enchantment_effect(&format!("UPDATE spell_template SET effect1={effect},effectApplyAuraName1=0,effectMiscValue1={entry},effectImplicitTargetA1={implicit},effectImplicitTargetB1=0,targets=0,spellFamilyName=0,effect2=0 WHERE build=5875"));
            assert_eq!(
                (row.kind, row.target, row.p0_kind, row.p0, row.p1),
                (E_SCRIPTED, T_SELF, tag, entry, effect)
            );
        }
    }

    fn temporary_enchantment_effect(update: &str) -> GameSpellEffect {
        let source = crate::vmangos_spell::fixture();
        let connection = source.fixture_connection();
        connection.execute_batch(update).unwrap();
        let mut tables = fixture_tables();
        tables.spells = crate::vmangos_spell::read(&source).unwrap().0;
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        rows.effects.into_iter().next().unwrap()
    }

    #[test]
    fn a_profession_spell_retains_its_skill_effect_and_line() {
        let effect = temporary_enchantment_effect("UPDATE spell_template SET effect1=0, effect2=118, effectApplyAuraName2=0, effectMiscValue2=186 WHERE build=5875");
        assert_eq!(
            (
                effect.effect_index,
                effect.kind,
                effect.p0_kind,
                effect.p0,
                effect.p1
            ),
            (1, E_SKILL, P_SKILL_LINE, 186, 0)
        );
    }

    #[test]
    fn class_supplements_import_the_lesson_but_price_the_ability() {
        let mut tables = fixture_tables();
        let rank = |id, spell_level| Spell {
            id,
            spell_level,
            ..Spell::default()
        };
        let lesson = |id, taught| Spell {
            id,
            effect: [36, 0, 0],
            effect_trigger_spell: [taught, 0, 0],
            ..Spell::default()
        };
        tables.spells = vec![
            rank(703, 14),
            rank(1766, 12),
            rank(331, 1),
            rank(5487, 10),
            rank(6795, 10),
            rank(6807, 10),
            Spell {
                id: 5488,
                effect: [36, 36, 36],
                effect_trigger_spell: [5487, 6795, 6807],
                ..Spell::default()
            },
            lesson(6796, 6795),
            lesson(6810, 6807),
            lesson(1395, 703),
            lesson(6737, 703),
            lesson(1771, 1766),
            Spell {
                implicit_target_a: [5, 0, 0],
                ..lesson(123, 331)
            },
        ];
        let mut only = vec![703, 1766, 331, 5487, 6795, 6807];
        let (rows, _, _) = selected_spell_rows(
            &tables,
            &mut only,
            &[
                (915, vec![703, 1766]),
                (3062, vec![331]),
                (3033, vec![5487, 6795, 6807]),
            ],
            &[6737].into(),
        )
        .unwrap();
        let offers: Vec<_> = rows
            .trainers
            .iter()
            .map(|row| {
                (
                    row.trainer_entry,
                    row.spell_id,
                    row.required_level,
                    row.cost,
                )
            })
            .collect();
        assert_eq!(
            offers,
            [
                (915, 6737, 14, 700),
                (915, 1771, 12, 600),
                (3062, 331, 1, 50),
                (3033, 5488, 10, 500),
                (3033, 6796, 10, 500),
                (3033, 6810, 10, 500),
            ]
        );
        for (lesson, rank) in [(6737, 703), (1771, 1766)] {
            assert!(only.contains(&lesson));
            assert!(rows.headers.iter().any(|row| row.spell_id == lesson));
            assert!(rows.effects.iter().any(|row| row.spell_id == lesson
                && row.kind == E_LEARN_SPELL
                && row.trigger_spell == rank));
        }
        assert!(!only.contains(&1395));
    }

    #[test]
    fn lessons_never_inherit_the_named_ability_overrides() {
        let mut tables = fixture_tables();
        tables.spells = spell_overrides::NAMED_SPELLS
            .iter()
            .enumerate()
            .map(|(i, rule)| Spell {
                id: 50_000 + i as u32,
                name: rule.name.into(),
                effect: [36, 0, 0],
                effect_trigger_spell: [53, 0, 0],
                targets: TARGET_FLAG_UNIT_ALLY,
                ..Spell::default()
            })
            .collect();
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        assert_eq!(rows.effects.len(), tables.spells.len());
        for (spell, effect) in rows.headers.iter().zip(&rows.effects) {
            assert_eq!(spell.cast_flags, 0, "{}", spell.name);
            assert_eq!(
                (effect.kind, effect.target, effect.trigger_spell),
                (E_LEARN_SPELL, T_TARGET_ALLY, 53),
                "{}",
                spell.name
            );
            assert!(!effect.enters_combat, "{}", spell.name);
        }

        let backstab = Spell {
            id: 53,
            name: "Backstab".into(),
            effect: [121, 31, 80],
            ..Spell::default()
        };
        tables.spells = vec![backstab];
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        use lyracore_shared::spell::taxonomy::{CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER};
        let gates = CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_DAGGER;
        assert_eq!(rows.headers[0].cast_flags & gates, gates);
    }

    #[test]
    fn a_learn_effect_teaches_its_target_and_a_grimoire_effect_is_aimed_at_the_caster_pet() {
        // vmangos spell 28285 of Tome of Polymorph: Pig 4142 teaches 28272 to its user.
        let tome = temporary_enchantment_effect("UPDATE spell_template SET effect1=36, effectApplyAuraName1=0, effectTriggerSpell1=28272, effectImplicitTargetA1=0, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!(
            (tome.kind, tome.target, tome.trigger_spell),
            (E_LEARN_SPELL, T_TARGET_ALLY, 28272)
        );
        // vmangos spell 20270 of Grimoire of Firebolt (Rank 2) 16302 teaches 7799 to the pet.
        let grimoire = temporary_enchantment_effect("UPDATE spell_template SET effect1=36, effectApplyAuraName1=0, effectTriggerSpell1=7799, effectImplicitTargetA1=5, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!((grimoire.kind, grimoire.target), (E_SCRIPTED, T_CASTER_PET));
    }

    #[test]
    fn boar_charge_training_teaches_the_pet_instead_of_charging_an_enemy() {
        let charge = temporary_enchantment_effect("UPDATE spell_template SET name='Charge', effect1=36, effectApplyAuraName1=0, effectTriggerSpell1=7371, effectImplicitTargetA1=5, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert!(lyracore_shared::trainer::teaches_pet(
            charge.kind,
            charge.target
        ));
        assert_eq!(charge.trigger_spell, 7371);
    }

    #[test]
    fn a_heal_aimed_at_the_caster_pet_imports_aimed_at_the_pet() {
        use lyracore_shared::spell::taxonomy::A_PERIODIC_HEAL;
        // vmangos Health Funnel (Rank 1) 755: effect 1 is SPELL_AURA_PERIODIC_HEAL at target 5.
        let funnel = temporary_enchantment_effect("UPDATE spell_template SET effect1=6, effectApplyAuraName1=8, effectImplicitTargetA1=5, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!(
            (funnel.kind, funnel.target),
            (A_PERIODIC_HEAL, T_CASTER_PET)
        );
    }

    #[test]
    fn a_drink_inebriates_its_drinker() {
        // vmangos Weak Alcohol 11007, the spell of Thunder Ale 2686 and Bottle of Pinot Noir 2723.
        let effect = temporary_enchantment_effect("UPDATE spell_template SET effect1=100, effectApplyAuraName1=0, effectBasePoints1=4, effectBaseDice1=1, effectDieSides1=1, effectMiscValue1=0, effectImplicitTargetA1=1, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!(
            (
                effect.kind,
                effect.base_points,
                effect.die_sides,
                effect.target
            ),
            (E_INEBRIATE, 5, 1, T_SELF)
        );
    }

    #[test]
    fn an_inebriate_effect_without_an_implicit_target_names_no_unit() {
        // vmangos Barleybrew Scalder 8553 effect 3 has targets 0 and 0, so vmangos picks no unit.
        let effect = temporary_enchantment_effect("UPDATE spell_template SET effect1=100, effectApplyAuraName1=0, effectBasePoints1=19, effectBaseDice1=1, effectDieSides1=1, effectMiscValue1=0, effectImplicitTargetA1=0, effectImplicitTargetB1=0, targets=0, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!((effect.kind, effect.target), (E_INEBRIATE, T_SCRIPTED));
    }

    #[test]
    fn a_temporary_enchantment_carries_its_enchantment_and_duration_in_seconds() {
        // Rockbiter Weapon 8017: enchantment 29 for 1799 + 1 seconds.
        let effect = temporary_enchantment_effect("UPDATE spell_template SET effect1=54, effectApplyAuraName1=0, effectBasePoints1=1799, effectBaseDice1=1, effectDieSides1=1, effectMiscValue1=29, effectImplicitTargetA1=0, effectImplicitTargetB1=0, spellFamilyName=11, effect2=0 WHERE build=5875");
        assert_eq!(
            (
                effect.kind,
                effect.base_points,
                effect.die_sides,
                effect.p0,
                effect.p0_kind,
                effect.target
            ),
            (E_ENCHANT_ITEM_TEMPORARY, 1800, 1, 29, P_ENCHANT_ID, T_SELF)
        );
    }

    #[test]
    fn a_rogue_poison_without_a_duration_lasts_thirty_minutes_and_other_items_an_hour() {
        // Instant Poison 8679 and Shiny Bauble 8087 leave effectBasePoints1 at zero.
        let poison = temporary_enchantment_effect("UPDATE spell_template SET effect1=54, effectApplyAuraName1=0, effectBasePoints1=0, effectBaseDice1=1, effectDieSides1=1, effectMiscValue1=323, spellFamilyName=8, effect2=0 WHERE build=5875");
        let lure = temporary_enchantment_effect("UPDATE spell_template SET effect1=54, effectApplyAuraName1=0, effectBasePoints1=0, effectBaseDice1=1, effectDieSides1=1, effectMiscValue1=263, spellFamilyName=0, effect2=0 WHERE build=5875");
        assert_eq!((poison.base_points, poison.p0), (1800, 323));
        assert_eq!((lure.base_points, lure.p0), (3600, 263));
    }

    #[test]
    fn standards_are_unslotted_and_require_the_matching_template() {
        for (id, entry) in [
            (8832, 6386),
            (12506, 8510),
            (15869, 10218),
            (23034, 14465),
            (23035, 14466),
            (23538, 14751),
            (23539, 14752),
        ] {
            let summon = |npc: u32| {
                temporary_enchantment_effect(&format!(
                    "UPDATE spell_template SET entry={id}, effect1=74, effectBasePoints1=1499,
                 effectBaseDice1=1, effectDieSides1=1, effectRealPointsPerLevel1=0,
                 effectMiscValue1={npc}, effectImplicitTargetA1=47, effect2=0"
                ))
            };
            let e = summon(entry);
            assert_eq!(
                (e.kind, e.p0, e.p1, e.target, e.base_points),
                (E_SUMMON_TOTEM, entry as i32, 4, T_SELF, 1500)
            );
            assert_ne!(summon(entry + 1).kind, E_SUMMON_TOTEM);
        }
    }

    #[test]
    fn creeping_doom_keeps_the_random_guardian_count() {
        let effect = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=23589, effect1=42, effectMiscValue1=14761,
            effectImplicitTargetA1=32,effectBaseDice1=1,effectDieSides1=3,effectBasePoints1=1,
            effectRealPointsPerLevel1=0,effectRadiusIndex1=0,script_name='',effect2=0",
        );
        assert_eq!(
            (effect.kind, effect.target, effect.p0, effect.die_sides),
            (E_SUMMON_GUARDIANS, T_SELF, 14761, 3)
        );
    }

    #[test]
    fn scripted_minions_require_their_own_entry_and_summon_shape() {
        for (id, entry, target, radius, multiplier) in [
            (6251, 11199, 47, 15, 0),
            (16865, 10697, 32, 8, 0),
            (17475, 11197, 17, 0, -2),
            (17480, 11197, 17, 0, -2),
            (8176, 10656, 32, 0, 0),
            (14642, 9556, 32, 8, 100_000_000),
            (13258, 8937, 18, 0, 0),
            (19802, 12473, 18, 0, 0),
            (19804, 12473, 18, 0, 0),
            (27602, 12473, 18, 0, 0),
        ] {
            let summon = |npc: i32| {
                temporary_enchantment_effect(&format!(
                "UPDATE spell_template SET entry={id}, effect1=42, effectMiscValue1={npc},
                 effectImplicitTargetA1={target}, effectRadiusIndex1={radius}, effectMultipleValue1={multiplier},
                 effectBaseDice1=1, effectDieSides1=1, effectRealPointsPerLevel1=0,
                 effectBasePoints1=0, script_name='', effect2=0"
            ))
            };
            let e = summon(entry);
            assert_eq!(
                (e.kind, e.target, e.p0, e.radius_yd),
                (E_SUMMON_GUARDIANS, T_SELF, entry, 0.0)
            );
            assert_ne!(summon(entry + 1).kind, E_SUMMON_GUARDIANS);
        }
    }

    #[test]
    fn ghost_magnet_cast_places_the_scripted_object() {
        let e=temporary_enchantment_effect("UPDATE spell_template SET entry=19588,effect1=76,effectMiscValue1=177746,effectImplicitTargetA1=47,effect2=0");
        assert_eq!((e.kind, e.target, e.p0), (E_SUMMON_OBJECT, T_SELF, 177746));
    }

    #[test]
    fn zumrah_places_a_five_health_ward_outside_the_four_elemental_slots() {
        let effect = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=11086, effect1=74, effectBasePoints1=4,
             effectBaseDice1=1, effectDieSides1=1, effectRealPointsPerLevel1=0,
             effectMiscValue1=7785, effectImplicitTargetA1=32, effect2=0",
        );
        assert_eq!(
            (
                effect.kind,
                effect.p0_kind,
                effect.p0,
                effect.p1,
                effect.target,
                effect.base_points
            ),
            (E_SUMMON_TOTEM, P_ENTRY, 7785, 4, T_SELF, 5)
        );
    }

    #[test]
    fn spawn_effect_preserves_its_landing_action_on_the_caster() {
        let effect = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=12980, effect1=46, effectApplyAuraName1=0,
             effectImplicitTargetA1=1, effectImplicitTargetB1=0, effect2=0",
        );
        assert_eq!(
            (effect.kind, effect.target, effect.p1),
            (E_SCRIPTED, T_SELF, 46)
        );
    }

    #[test]
    fn winter_veil_children_import_as_self_targeted_mini_pets() {
        for (spell, entry) in [
            (26533, 15698),
            (26536, 15705),
            (26045, 15710),
            (26529, 15706),
        ] {
            let summon = temporary_enchantment_effect(&format!(
                "UPDATE spell_template SET entry={spell}, effect1=97, effectMiscValue1={entry},
                 effectImplicitTargetA1=32, effectRadiusIndex1=7, effect2=0"
            ));
            assert_eq!(
                (summon.kind, summon.target, summon.p0_kind, summon.p0),
                (E_SUMMON_CRITTER, T_SELF, P_ENTRY, entry)
            );
        }
    }

    #[test]
    fn apply_salve_selects_the_hit_unit_even_when_it_is_neutral() {
        let salve = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=19512, effect1=3, effectImplicitTargetA1=25, effect2=0",
        );
        assert_eq!((salve.kind, salve.target), (E_SCRIPTED, T_TARGET_ANY));
    }

    #[test]
    fn cupids_dart_selects_the_hit_unit_and_peddlefeet_summons_on_self() {
        let dart = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=27662, effect1=3, effectImplicitTargetA1=25, effect2=0",
        );
        assert_eq!((dart.kind, dart.target), (E_SCRIPTED, T_TARGET_ANY));
        let summon = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=27570, effect1=97, effectMiscValue1=16085,
             effectImplicitTargetA1=32, effectRadiusIndex1=7, effect2=0",
        );
        assert_eq!(
            (summon.kind, summon.target, summon.p0_kind, summon.p0),
            (E_SUMMON_CRITTER, T_SELF, P_ENTRY, 16085)
        );
    }

    #[test]
    fn raze_attack_keeps_the_script_target_for_the_event() {
        let effect = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=12347, effect1=61, effectImplicitTargetA1=38,
             effectMiscValue1=3124, effect2=0, script_name=''",
        );
        assert_eq!(
            (effect.kind, effect.target, effect.p0),
            (E_SEND_EVENT, T_SCRIPTED, 3124)
        );
    }

    #[test]
    fn snufflenose_summons_a_guardian_and_commands_a_scripted_target() {
        let summon = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=6918, effect1=42, effectMiscValue1=4781,
             effectImplicitTargetA1=32, effectBaseDice1=1, effectDieSides1=1,
             effectRealPointsPerLevel1=0, effectBasePoints1=0, script_name='', effect2=0",
        );
        assert_eq!(
            (
                summon.kind,
                summon.target,
                summon.p0_kind,
                summon.p0,
                summon.base_points
            ),
            (E_SUMMON_GUARDIANS, T_SELF, P_ENTRY, 4781, 1)
        );
        let command = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=8283, effect1=3, effectImplicitTargetA1=38,
             effectMiscValue1=0, effect2=0, script_name=''",
        );
        assert_eq!((command.kind, command.target), (E_SCRIPTED, T_SCRIPTED));
    }

    #[test]
    fn shahram_uses_the_single_guardian_path_despite_the_scatter_radius() {
        let effect = temporary_enchantment_effect(
            "UPDATE spell_template SET entry=16602, effect1=42, effectMiscValue1=10718,
             effectImplicitTargetA1=32, effectRadiusIndex1=15, effectBaseDice1=1, effectDieSides1=1,
             effectRealPointsPerLevel1=0, effectBasePoints1=0, script_name='', effect2=0",
        );
        assert_eq!(
            (effect.kind, effect.target, effect.p0, effect.radius_yd),
            (E_SUMMON_GUARDIANS, T_SELF, 10718, 0.0)
        );
    }

    #[test]
    fn common_kitten_spells_summon_one_guardian_at_the_caster() {
        for (id, target) in [(15647, 32), (16502, 47)] {
            let effect = temporary_enchantment_effect(&format!(
                "UPDATE spell_template SET entry={id}, effect1=42, effectMiscValue1=9937,
                 effectImplicitTargetA1={target}, effectBaseDice1=1, effectDieSides1=1,
                 effectRealPointsPerLevel1=0, effectBasePoints1=0, script_name='', effect2=0"
            ));
            assert_eq!(
                (
                    effect.kind,
                    effect.target,
                    effect.p0_kind,
                    effect.p0,
                    effect.base_points
                ),
                (E_SUMMON_GUARDIANS, T_SELF, P_ENTRY, 9937, 1)
            );
        }
    }

    #[test]
    fn orphan_whistles_target_the_caster_and_keep_the_mini_pet_entry() {
        for (spell, entry) in [(23012, 14444), (23013, 14305), (30152, 17254)] {
            let effect = temporary_enchantment_effect(&format!(
                "UPDATE spell_template SET entry={spell}, effect1=97, effectApplyAuraName1=0,
                 effectMiscValue1={entry}, effectImplicitTargetA1=32, effectImplicitTargetB1=0,
                 effect2=0"
            ));
            assert_eq!(
                (effect.kind, effect.target, effect.p0_kind, effect.p0),
                (E_SUMMON_CRITTER, T_SELF, P_ENTRY, entry)
            );
        }
    }

    #[test]
    fn elemental_totems_keep_the_entry_slot_and_health_on_the_caster() {
        // Searing 3599, Stoneclaw 5730, Healing Stream 5394 and Windfury 8512.
        for (id, target, entry, health) in [
            (87, 44, 2523, 5),
            (88, 41, 3579, 50),
            (89, 42, 3527, 5),
            (90, 43, 6112, 5),
        ] {
            let effect = temporary_enchantment_effect(&format!(
                "UPDATE spell_template SET effect1={id}, effectApplyAuraName1=0,
                 effectBasePoints1={}, effectBaseDice1=1, effectDieSides1=1,
                 effectMiscValue1={entry}, effectImplicitTargetA1={target},
                 effectImplicitTargetB1=0, spellFamilyName=11, effect2=0 WHERE build=5875",
                health - 1
            ));
            assert_eq!(
                (
                    effect.kind,
                    effect.p0_kind,
                    effect.p0,
                    effect.p1,
                    effect.target,
                    effect.base_points
                ),
                (E_SUMMON_TOTEM, P_ENTRY, entry, id - 87, T_SELF, health)
            );
        }
        assert_eq!(instant_effect_to_kind(74), E_SCRIPTED);
    }

    #[test]
    fn vmangos_guardians_use_the_same_effect_in_catalogue_and_snapshot() {
        let mut tables = fixture_tables();
        tables.spells = crate::vmangos_spell::read(&crate::vmangos_spell::guardian_fixture())
            .unwrap()
            .0;
        let (rows, _, _) = derive_spell_rows(&tables, &[5200], &[]).unwrap();
        assert_eq!(rows.effects.len(), 1);
        let effect = &rows.effects[0];
        assert_eq!(
            (
                effect.kind,
                effect.base_points,
                effect.die_sides,
                effect.target,
                effect.p0,
                effect.p0_kind
            ),
            (E_SUMMON_GUARDIANS, 2, 1, T_SELF, 636, P_ENTRY)
        );
        let snapshot: serde_json::Value = serde_json::from_str(&write_snapshot(&rows)).unwrap();
        assert_eq!(snapshot["game_spell_effect"][0]["kind"], 39);
        assert_eq!(snapshot["game_spell_effect"][0]["p0"], 636);
        tables
            .spells
            .iter_mut()
            .for_each(|spell| spell.npc_guardian_entry = None);
        let (classic, _, _) = derive_spell_rows(&tables, &[5200], &[]).unwrap();
        assert_eq!(classic.effects[0].kind, E_SCRIPTED);
    }

    #[test]
    fn custom_spell_mods_reach_event_resistance_and_immunity_rows() {
        let source = crate::vmangos_spell::fixture();
        source
            .fixture_connection()
            .execute_batch(
                "
            INSERT INTO spell_template (entry,build,name) VALUES (33392,5875,'Last');
            INSERT INTO spell_mod (Id) VALUES (33000),(33007),(33020);
            INSERT INTO spell_effect_mod (Id,EffectIndex,Effect,EffectApplyAuraName,
                    EffectImplicitTargetA,EffectMiscValue,EffectBasePoints,EffectDieSides)
                VALUES (33000,0,6,117,1,5,49,1),(33000,1,6,117,1,10,24,1),
                       (33007,0,61,0,0,2489,0,0),(33020,0,6,39,1,64,0,0);
        ",
            )
            .unwrap();
        let mut tables = fixture_tables();
        tables.spells = crate::vmangos_spell::read(&source).unwrap().0;
        let (rows, _, _) = derive_spell_rows(&tables, &[33000, 33007, 33020], &[]).unwrap();
        let resistance: Vec<_> = rows
            .effects
            .iter()
            .filter(|e| e.spell_id == 33000)
            .map(|e| (e.kind, e.p0, e.p1, e.base_points))
            .collect();
        assert_eq!(resistance, [(A_FLAG, 5, 117, 50), (A_FLAG, 10, 117, 25)]);
        let event = first_effect(&rows, 33007);
        assert_eq!(
            (event.kind, event.p0, event.target),
            (E_SEND_EVENT, 2489, T_SCRIPTED)
        );
        let immunity = first_effect(&rows, 33020);
        assert_eq!(
            (immunity.kind, immunity.p0, immunity.p1),
            (A_IMMUNITY, 64, 39)
        );
    }

    #[test]
    fn vmangos_catalogue_and_snapshot_derive_the_same_selected_spell() {
        let (spells, _) = crate::vmangos_spell::read(&crate::vmangos_spell::fixture()).unwrap();
        let mut tables = fixture_tables();
        tables.spells = spells;
        let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(&write_snapshot(&rows)).unwrap();
        assert_eq!(snapshot["game_spell"][0]["name"], "Selected");
        assert_eq!(snapshot["game_spell"][0]["cast_time_ms"], 1500);
        assert_eq!(snapshot["game_spell_effect"][0]["base_points"], 20);
        assert_eq!(snapshot["game_spell_effect"][0]["per_level"], 1.25);
        let loads = spell_loads(&rows, &[], false);
        assert_eq!(
            crate::load::loaded_text(&loads, "game_spell")[0]
                .split(",name=")
                .nth(1)
                .map(|rest| rest.starts_with("'Selected'")),
            Some(true)
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_spell_tool"),
            ["spell_id=10,first_item=5060,second_item=5956"]
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_spell_reagent"),
            ["id=80,spell_id=10,item_entry=123,count=2"]
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_spell_effect")[0],
            rows.effects[0].load_row().text()
        );
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_spell_import_keeps_restored_effects_and_curated_rules() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let sqlite = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let world = crate::world_source::WorldSource::open(Path::new(&sqlite)).unwrap();
        let (spells, _) = crate::vmangos_spell::read(&world).unwrap();
        let source = open_spell_tables(Path::new(&dir), spells).unwrap();
        let new_location_companions = source
            .spells
            .iter()
            .flat_map(|spell| {
                (0..3).filter_map(move |slot| {
                    let target_a = spell.implicit_target_a[slot];
                    let target_b = spell.implicit_target_b[slot];
                    (spell.effect[slot] != 0
                        && LOCATION_TARGET_CODES.contains(&target_a)
                        && target_b != 0
                        && !matches!(target_a, 18 | 22))
                    .then_some((spell.id, slot, target_a, target_b))
                })
            })
            .collect::<Vec<_>>();
        let mut location_codes = new_location_companions
            .iter()
            .map(|(_, _, target_a, _)| *target_a)
            .collect::<Vec<_>>();
        location_codes.sort_unstable();
        location_codes.dedup();
        assert_eq!(new_location_companions.len(), 169);
        assert_eq!(location_codes, [17, 46, 53]);
        for spell_id in [1776, 1777, 8629, 11285, 11286] {
            let gouge = source
                .spells
                .iter()
                .find(|spell| spell.id == spell_id)
                .unwrap();
            assert_eq!(gouge.name, "Gouge");
            assert_eq!(gouge.effect[2], EFFECT_APPLY_AURA);
            assert_eq!(
                AuraMod::from_int(gouge.effect_aura[2]),
                Ok(AuraMod::ModStun)
            );
        }
        let (rows, _, _) = build_spell_rows(
            Path::new(&dir),
            &[
                17, 100, 139, 1459, 1776, 1777, 1784, 7728, 7747, 7748, 8629, 8674, 11285, 11286,
                12051, 17086, 17616, 18392, 20598, 21082,
            ],
            &[],
        )
        .unwrap();
        let effects = |id| {
            rows.effects
                .iter()
                .filter(|e| e.spell_id == id)
                .collect::<Vec<_>>()
        };
        for (id, entry) in [(7728, 5676), (8674, 5677)] {
            let summon = effects(id)
                .into_iter()
                .find(|e| e.kind == E_SUMMON_HOSTILE)
                .unwrap();
            assert_eq!(
                (summon.effect_index, summon.p0, summon.p1, summon.target),
                (0, entry, 83, T_SELF)
            );
            let header = rows.headers.iter().find(|s| s.spell_id == id).unwrap();
            assert_eq!((header.duration_ms, header.cooldown_ms), (180_000, 180_000));
        }
        let charge = effects(100);
        assert_eq!(charge.len(), 3);
        assert_eq!(
            (
                charge[2].effect_index,
                charge[2].kind,
                charge[2].trigger_spell,
                charge[2].target
            ),
            (2, E_TRIGGER, 7922, T_TARGET_ENEMY)
        );
        assert_eq!(effects(7748).len(), 1);
        assert_eq!(
            (effects(7748)[0].effect_index, effects(7748)[0].kind),
            (0, lyracore_shared::spell::taxonomy::E_ENCHANT_ITEM)
        );
        assert_eq!(
            (
                effects(7747)[0].effect_index,
                effects(7747)[0].kind,
                effects(7747)[0].base_points
            ),
            (0, A_MOD_HEALTH_POWER, 15)
        );
        for spell_id in [1776, 1777, 8629, 11285, 11286] {
            let gouge = effects(spell_id);
            assert_eq!(gouge.len(), 3);
            assert_eq!((gouge[2].kind, gouge[2].p0), (A_CONTROL, M_POLY));
        }
        for spell_id in [17086, 17616, 18392] {
            assert_eq!(effects(spell_id)[0].target, T_AREA_ENEMY);
        }
        let stealth = effects(1784);
        assert!(
            !rows
                .headers
                .iter()
                .find(|s| s.spell_id == 1784)
                .unwrap()
                .is_negative
        );
        assert_eq!(stealth.len(), 3);
        assert_eq!((stealth[0].kind, stealth[0].p0), (A_SHAPESHIFT, 30));
        assert_eq!(stealth.iter().filter(|e| e.kind == A_STEALTH).count(), 1);
        assert_eq!(
            (stealth[2].kind, stealth[2].base_points, stealth[2].p1),
            (A_MOD_SPEED, -50, 33)
        );
        assert_eq!(
            (
                effects(12051)[0].kind,
                effects(12051)[0].base_points,
                effects(12051)[0].period_ms
            ),
            (A_MOD_POWER_REGEN_PCT, 1500, 0)
        );
        assert_eq!(
            (
                effects(20598)[0].kind,
                effects(20598)[0].p0,
                effects(20598)[0].base_points
            ),
            (A_MOD_STAT_PCT, 4, 5)
        );
        assert_eq!(
            (effects(17)[0].target, effects(17)[0].p1),
            (T_TARGET_ALLY, 0)
        );
        assert_eq!(
            (
                effects(139)[0].target,
                effects(139)[0].base_points,
                effects(139)[0].period_ms
            ),
            (T_TARGET_ALLY, 9, 3000)
        );
        assert_eq!(
            (effects(1459)[0].target, effects(1459)[0].p0),
            (T_TARGET_ALLY, 3)
        );
        let seal = effects(21082);
        assert_eq!(seal.len(), 3);
        assert!(seal.iter().all(|effect| effect.kind != A_SEAL));
        assert_eq!(
            seal.iter()
                .find(|effect| effect.effect_index == 2)
                .map(|effect| effect.base_points),
            Some(21183),
            "Seal of the Crusader names Judgement of the Crusader rank 1"
        );
        let reagents: Vec<_> = rows.reagents.iter().map(reagent).collect();
        assert!(reagents.contains(&(61984, 7748, 10940, 2)));
        assert!(reagents.contains(&(61985, 7748, 10938, 2)));
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_target_none_uses_flags_defaults_and_scripted_fallback() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let (rows, _, _) =
            build_spell_rows(Path::new(&dir), &[16456, 18435, 21403, 28374], &[]).unwrap();
        let effects = |spell_id| {
            rows.effects
                .iter()
                .filter(|effect| effect.spell_id == spell_id)
                .collect::<Vec<_>>()
        };

        assert!(effects(16456)
            .iter()
            .all(|effect| effect.target == T_TARGET_ENEMY));
        assert!(effects(21403)
            .iter()
            .all(|effect| effect.target == T_TARGET_ALLY));
        assert_eq!(effects(18435)[1].target, T_SCRIPTED);
        assert_eq!(effects(28374)[2].target, T_SCRIPTED);
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_distract_imports_one_ground_area_effect_and_a_stealth_safe_header() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let (rows, _, _) = build_spell_rows(Path::new(&dir), &[1725], &[]).unwrap();
        let effects = rows
            .effects
            .iter()
            .filter(|effect| effect.spell_id == 1725)
            .map(|e| {
                (
                    e.effect_index,
                    e.kind,
                    e.target,
                    e.radius_yd,
                    e.base_points,
                    e.die_sides,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(effects, [(0, E_DISTRACT, T_AREA_ENEMY, 10.0, 10, 1)]);
        let header = rows.headers.iter().find(|s| s.spell_id == 1725).unwrap();
        assert_eq!(
            (
                header.range_yd,
                header.power_type,
                header.cost,
                header.cooldown_ms,
                header.cast_time_ms
            ),
            (30, 3, 30, 30_000, 0)
        );
        assert_ne!(header.attributes_ex & 0x20, 0);
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_script_follow_ups_bind_exactly_their_vmangos_spells() {
        const FORBEARANCE: u32 = 25771;
        const INVULNERABILITY: u8 = 25;
        let bubbles = [498, 642, 1020, 1022, 5573, 5599, 10278];
        let lay_on_hands = [633, 2800, 10310];
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let ids: Vec<u32> = bubbles
            .iter()
            .chain(&lay_on_hands)
            .chain(&[FORBEARANCE])
            .copied()
            .collect();
        let source = crate::world_source::WorldSource::open(Path::new(
            &std::env::var("LYRACORE_VMANGOS_SQLITE").expect("set LYRACORE_VMANGOS_SQLITE"),
        ))
        .unwrap();
        let (snapshot, _) = crate::vmangos_spell::read(&source).unwrap();
        let first_aid = [
            746, 1159, 3267, 3268, 7926, 7927, 10838, 10839, 18608, 18610, 20803, 23567, 23568,
            23569, 23696, 24412, 24413, 24414, 30020,
        ];
        let power_word_shield = [
            17, 592, 600, 3747, 6065, 6066, 10898, 10899, 10900, 10901, 27607,
        ];
        let expected: BTreeMap<u32, u32> = bubbles
            .iter()
            .map(|&id| (id, FORBEARANCE))
            .chain(first_aid.iter().map(|&id| (id, 11196)))
            .chain(power_word_shield.iter().map(|&id| (id, 6788)))
            .collect();
        assert_eq!(
            snapshot
                .iter()
                .filter(|spell| spell.follow_up_spell.is_some())
                .map(|spell| (spell.id, spell.follow_up_spell.unwrap()))
                .collect::<BTreeMap<_, _>>(),
            expected,
            "vmangos binds the bubble, First Aid and Power Word: Shield scripts to these spells only"
        );
        let (rows, _, _) = build_spell_rows(Path::new(&dir), &ids, &[]).unwrap();
        assert_eq!(
            rows.follow_ups.iter().copied().collect::<BTreeMap<_, _>>(),
            bubbles.iter().map(|&id| (id, FORBEARANCE)).collect()
        );
        let header = |id: u32| rows.headers.iter().find(|s| s.spell_id == id).unwrap();
        for id in bubbles {
            assert_eq!(
                (header(id).mechanic, header(id).is_negative),
                (INVULNERABILITY, false),
                "{id}"
            );
        }
        for id in lay_on_hands {
            assert_eq!(header(id).mechanic, 0, "{id}");
        }
        let immunity = rows
            .effects
            .iter()
            .filter(|e| e.spell_id == FORBEARANCE)
            .map(|e| (e.kind, e.p0, e.p0_kind, e.p1 & 0x100, e.target))
            .collect::<Vec<_>>();
        assert_eq!(
            immunity,
            [(
                A_IMMUNITY,
                i32::from(INVULNERABILITY),
                P_MECHANIC,
                0x100,
                T_TARGET_ALLY
            )],
            "AttributesEx 0x10000 makes Forbearance refuse helpful spells of mechanic 25 too"
        );
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_adrenaline_rush_doubles_energy_regeneration() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let (rows, _, _) = build_spell_rows(Path::new(&dir), &[13750], &[]).unwrap();
        let effects = rows
            .effects
            .iter()
            .filter(|effect| effect.spell_id == 13750)
            .map(|e| (e.kind, e.base_points, e.p0, e.p0_kind))
            .collect::<Vec<_>>();
        assert_eq!(effects, [(A_MOD_POWER_REGEN_PCT, 100, 3, P_POWER_TYPE)]);
        let header = rows.headers.iter().find(|s| s.spell_id == 13750).unwrap();
        assert_eq!((header.duration_ms, header.cooldown_ms), (15_000, 300_000));
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_regeneration_spell_plan_preserves_source_units() {
        let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let client = std::env::var("LYRACORE_TEST_DBC").unwrap();
        let source = crate::world_source::WorldSource::open(Path::new(&path)).unwrap();
        let plan = selected_world_plan(&source, &client, &[18378, 12956, 430], &[]).unwrap();
        let db = load_effects(&plan.loads);
        let effect = |spell, index| {
            db.query_row("SELECT kind,base_points,period_ms,equip_supported FROM game_spell_effect WHERE spell_id=?1 AND effect_index=?2", [spell,index], |row| Ok((row.get::<_,u8>(0)?,row.get::<_,i32>(1)?,row.get::<_,u32>(2)?,row.get::<_,bool>(3)?))).unwrap()
        };
        assert_eq!(effect(18378, 0), (0xc1, 8, 0, true));
        assert_eq!(effect(12956, 2), (0xc2, 3, 0, true));
        assert_eq!(effect(430, 0), (0xc1, 42, 0, true));
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_taming_rods_charm_the_beast_and_complete_their_quest_when_the_channel_ends() {
        let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let client = std::env::var("LYRACORE_TEST_DBC").unwrap();
        let source = crate::world_source::WorldSource::open(Path::new(&path)).unwrap();
        // vmangos SpellAuras.cpp's rod list, and the quest each credit spell's effect 16 names.
        let rods = [
            (19548, 19597, 6085),
            (19674, 19677, 6064),
            (19687, 19676, 6084),
            (19688, 19678, 6061),
            (19689, 19679, 6087),
            (19692, 19680, 6088),
            (19693, 19684, 6063),
            (19694, 19681, 6062),
            (19696, 19682, 6083),
            (19697, 19683, 6082),
            (19699, 19685, 6101),
            (19700, 19686, 6102),
        ];
        let ids: Vec<u32> = rods
            .iter()
            .flat_map(|&(rod, credit, _)| [rod, credit])
            .collect();
        let plan = selected_world_plan(&source, &client, &ids, &[]).unwrap();
        let db = load_effects(&plan.loads);
        let effect = |spell: u32, index: u32| {
            let sql = "SELECT kind, target, period_ms, trigger_spell, p_0, p_1 \
                FROM game_spell_effect WHERE spell_id = ?1 AND effect_index = ?2";
            db.query_row(sql, [spell, index], |row| {
                Ok((
                    row.get::<_, u8>(0)?,
                    row.get::<_, u8>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, i32>(4)?,
                    row.get::<_, i32>(5)?,
                ))
            })
            .unwrap()
        };
        for (rod, credit, quest) in rods {
            assert_eq!(
                effect(rod, 1),
                (A_PERIODIC_TRIGGER, T_TARGET_ENEMY, 20_000, credit, 0, 0),
                "rod {rod}"
            );
            assert_eq!(
                effect(credit, 0),
                (A_CONTROL, T_TARGET_ENEMY, 0, 0, M_CHARM, 6),
                "credit {credit}"
            );
            assert_eq!(
                effect(credit, 1),
                (E_QUEST_COMPLETE, T_SELF, 0, 0, quest, 0),
                "credit {credit}"
            );
            let (kind, target, period, child, _, _) = effect(credit, 2);
            assert_eq!(
                (kind, target, period, child),
                (A_PERIODIC_SELF_TRIGGER, T_TARGET_ENEMY, 600_000, 19614),
                "credit {credit}"
            );
        }
    }

    fn imported_spell_fixture(
        ids: &[u32],
        caster_power_type: u8,
    ) -> (crate::standalone_support::Standalone, String, String) {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let (rows, _, _) = build_spell_rows(Path::new(&dir), ids, &[]).unwrap();
        let mut shard = crate::standalone_support::Standalone::start("imported-spell-columns");
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        crate::load::load_into(&shard, &spell_loads(&rows, ids, false));
        shard.clear_schedule("game_creature_move_schedule");
        shard.clear_schedule("game_melee_schedule");
        shard.assert_call("debug_spawn_player_entity", &["1"]);
        shard.assert_call("debug_set_level", &["1", "10"]);
        let ally = ((0xf130u64 << 48) | (51001u64 << 24) | 1).to_string();
        let wolf = ((0xf130u64 << 48) | (51000u64 << 24) | 1).to_string();
        for guid in ["1", &ally, &wolf] {
            shard.assert_sql(&format!("UPDATE game_world_entity SET x = -8949.95, y = -132.493, z = 83.5312, health = 100, max_health = 1000, power = 1000, max_power = 1000 WHERE guid = {guid}"));
        }
        let bytes: u32 = shard
            .query_rows("SELECT unit_bytes_0 FROM game_world_entity WHERE guid = 1")[0]
            ["unit_bytes_0"]
            .parse()
            .unwrap();
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_bytes_0 = {} WHERE guid = 1",
            (bytes & 0x00FF_FFFF) | u32::from(caster_power_type) << 24
        ));
        (shard, ally, wolf)
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_imported_bubbles_leave_forbearance_and_refuse_a_second_bubble() {
        let (shard, _, _) = imported_spell_fixture(
            &[642, 1022, 25771],
            lyracore_shared::packing::power_type::MANA,
        );
        shard.assert_call("debug_set_level", &["1", "60"]);
        // Use a second Character for the blessing, not the profession trainer.
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call(
            "debug_create_package_character",
            &[r#""forbearance-test""#, r#""Ally""#, "1", "1"],
        );
        let ally = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Ally'")[0]
            ["guid"]
            .clone();
        shard.assert_call("debug_spawn_player_entity", &[&ally]);
        shard.assert_call("debug_set_level", &[&ally, "60"]);
        shard.assert_call("debug_start_virtual_clock", &["10000000"]);
        let forbearance_on = |guid: &str| {
            !shard
                .query_rows(&format!(
                    "SELECT id FROM game_aura WHERE spell_id = 25771 AND target_guid = {guid}"
                ))
                .is_empty()
        };
        let reset_timers = || {
            shard.assert_sql("DELETE FROM game_global_cooldown");
            shard.assert_sql("DELETE FROM game_spell_cd");
        };

        shard.assert_call("debug_cast_at", &["1", "642", "1"]);
        assert!(forbearance_on("1"), "Divine Shield leaves Forbearance");
        shard.assert_sql("DELETE FROM game_aura WHERE spell_id = 642");
        reset_timers();
        let output = shard.call("debug_begin_cast", &["1", "642", "1"]);
        let text = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && text.contains("is immune to its mechanic"),
            "{text}"
        );

        reset_timers();
        shard.assert_call("debug_cast_at", &["1", "1022", &ally]);
        shard.assert_call("debug_advance_roll_batch", &["8"]);
        assert!(
            forbearance_on(&ally),
            "Blessing of Protection leaves Forbearance on {ally}, got {:?}",
            shard.query_rows("SELECT spell_id,target_guid FROM game_aura")
        );
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_imported_bandage_and_shield_follow_up_and_refuse_the_next_one() {
        let (shard, ally, _) = imported_spell_fixture(
            &[746, 11196, 592, 6788],
            lyracore_shared::packing::power_type::MANA,
        );
        shard.assert_call("debug_set_level", &["1", "60"]);
        let aura_on = |spell: u32, guid: &str| {
            !shard
                .query_rows(&format!(
                    "SELECT id FROM game_aura WHERE spell_id = {spell} AND target_guid = {guid}"
                ))
                .is_empty()
        };
        let refused = |spell: &str, target: &str| {
            shard.assert_sql("DELETE FROM game_global_cooldown");
            shard.assert_sql("DELETE FROM game_spell_cd");
            let output = shard.call("debug_begin_cast", &["1", spell, target]);
            let text = String::from_utf8_lossy(&output.stderr).into_owned()
                + &String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success() && text.contains("is immune to its mechanic"),
                "{spell}: {text}"
            );
        };

        shard.assert_call("debug_cast_at", &["1", "746", &ally]);
        assert!(aura_on(11196, &ally), "First Aid leaves Recently Bandaged");
        shard.assert_sql("DELETE FROM game_aura WHERE spell_id = 746");
        refused("746", &ally);

        shard.assert_sql("DELETE FROM game_global_cooldown");
        shard.assert_call("debug_cast_at", &["1", "592", &ally]);
        assert!(
            aura_on(6788, &ally),
            "Power Word: Shield rank 2 leaves Weakened Soul"
        );
        shard.assert_sql("DELETE FROM game_aura WHERE spell_id = 592");
        refused("592", &ally);
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_reimport_replaces_a_package_follow_up_on_an_imported_spell() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let ids = [642, 25771];
        let (rows, _, _) = build_spell_rows(Path::new(&dir), &ids, &[]).unwrap();
        let mut shard = crate::standalone_support::Standalone::start("reimport-follow-up");
        shard.publish_module();
        shard.assert_sql(
            "INSERT INTO game_spell_follow_up (spell_id,follow_up_spell_id) VALUES (642,6000001)",
        );

        shard.assert_call("claim_operator", &[]);
        crate::load::load_into(&shard, &spell_loads(&rows, &ids, false));
        let follow_ups =
            shard.query_rows("SELECT * FROM game_spell_follow_up WHERE spell_id = 642");
        assert_eq!(follow_ups.len(), 1);
        assert_eq!(
            follow_ups[0]["follow_up_spell_id"], "25771",
            "the import owns every follow-up of an imported spell; Package reapply restores its own"
        );
    }

    #[test]
    #[ignore = "requires SpacetimeDB and a published Module Wasm"]
    fn same_snapshot_spell_reimport_invalidates_package_apply_and_a_reapply_restores_the_edit() {
        let mut shard = crate::standalone_support::Standalone::start("reimport-package-spell");
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);

        let loads = sample_loads();
        let load = loads
            .iter()
            .find(|load| load.table == "game_spell")
            .unwrap();
        let max_stacks = || {
            shard.query_rows("SELECT max_stacks FROM game_spell WHERE spell_id = 133")[0]
                ["max_stacks"]
                .clone()
        };
        let artifact_hash = || {
            shard.query_rows("SELECT artifact_hash FROM game_package_import WHERE family = 'spell'")
                [0]["artifact_hash"]
                .clone()
        };
        let load_base = || {
            crate::load::load_into(&shard, std::slice::from_ref(load));
            shard.assert_call(
                "stamp_import_meta",
                &[
                    r#""spell""#,
                    r#""0123456789012345678901234567890123456789""#,
                    r#""same-snapshot-file""#,
                    "1",
                ],
            );
        };
        let artifact = serde_json::json!({
            "version": 1,
            "package": "bolt",
            "source_hash": "a".repeat(64),
            "claims": [{
                "table": "game_spell", "key": {"spell_id": 133}, "operation": "update",
                "fields": {"max_stacks": {"type": "u8", "value": 7}},
            }],
        });
        let apply = || {
            shard.assert_call(
                "apply_package_deltas",
                &[
                    r#""spell""#,
                    &serde_json::to_string(&artifact.to_string()).unwrap(),
                ],
            )
        };

        load_base();
        let base_stacks = max_stacks();
        assert_ne!(base_stacks, "7");
        apply();
        assert_eq!(max_stacks(), "7");
        let applied = artifact_hash();
        assert!(!applied.is_empty());

        load_base();
        assert_eq!(max_stacks(), base_stacks);
        // Unchanged artifact and source SHA cannot certify the rows that the load replaced.
        assert_eq!(artifact_hash(), "");

        apply();
        assert_eq!(max_stacks(), "7");
        assert_eq!(artifact_hash(), applied);
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_imported_friendly_spells_affect_the_selected_ally() {
        use crate::standalone_support::poll_until;
        use std::time::Duration;
        let (shard, ally, _) =
            imported_spell_fixture(&[139, 1459], lyracore_shared::packing::power_type::MANA);
        shard.assert_call("debug_cast_at", &["1", "139", &ally]);
        let renew = shard.query_rows(
            "SELECT target_guid, effect_id, amount, period_ms FROM game_aura WHERE spell_id = 139",
        );
        assert_eq!(renew.len(), 1);
        assert_eq!(renew[0]["target_guid"], ally);
        assert_eq!(renew[0]["amount"], "9");
        assert_eq!(renew[0]["period_ms"], "3000");
        assert!(poll_until(Duration::from_secs(5), || shard.query_rows(
            &format!("SELECT health FROM game_world_entity WHERE guid = {ally}")
        )[0]["health"]
            .parse::<u32>()
            .unwrap()
            >= 109));
        shard.assert_sql("DELETE FROM game_global_cooldown");
        shard.assert_call("debug_cast_at", &["1", "1459", &ally]);
        let intellect = shard
            .query_rows("SELECT target_guid, amount, eff_p0 FROM game_aura WHERE spell_id = 1459");
        assert_eq!(intellect[0]["target_guid"], ally);
        assert_eq!(intellect[0]["amount"], "2");
        assert_eq!(intellect[0]["eff_p0"], "3");
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_imported_gouge_control_ends_on_damage() {
        let (shard, _, wolf) =
            imported_spell_fixture(&[1776], lyracore_shared::packing::power_type::ENERGY);
        shard.clear_schedule("game_aura_schedule");
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call("debug_equip_weapon", &["1", "25"]);
        shard.assert_call("debug_start_virtual_clock", &["10000000"]);
        shard.assert_sql(&format!(
            "INSERT INTO game_conformance_held_spell_draw (caster_guid,target_guid,draw) VALUES (1,{wolf},{})",
            0xfffc_270fu32
        ));
        shard.assert_call("debug_cast_at", &["1", "1776", &wolf]);
        // Gouge lands at the next 400 ms crowd-control batch.
        shard.assert_call("debug_advance_roll_batch", &["8"]);
        let control =
            shard.query_rows("SELECT effect_id, eff_p0 FROM game_aura WHERE spell_id = 1776");
        assert_eq!(control.len(), 1);
        assert_eq!(control[0]["effect_id"], "7106");
        assert_eq!(control[0]["eff_p0"], "4");
        let health = || {
            shard.query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {wolf}"
            ))[0]["health"]
                .parse::<u32>()
                .unwrap()
        };
        // Damage at the impact timestamp spares a newly applied aura.
        // The next hit must break it.
        shard.assert_call("debug_advance_roll_batch", &["1"]);
        let before = health();
        shard.assert_call("debug_apply_damage", &[&wolf, "10", "1"]);
        assert_eq!(health(), before - 10);
        assert!(shard
            .query_rows("SELECT id FROM game_aura WHERE spell_id = 1776")
            .is_empty());
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
    fn actual_imported_stealth_uses_its_third_source_effect() {
        let (shard, _, _) =
            imported_spell_fixture(&[1784], lyracore_shared::packing::power_type::ENERGY);
        shard.assert_call("debug_cast_at", &["1", "1784", "1"]);
        let slow = shard.query_rows(
            "SELECT effect_id, amount FROM game_aura WHERE spell_id = 1784 AND eff_kind = 164",
        );
        assert_eq!(slow.len(), 1);
        assert_eq!(slow[0]["effect_id"], "7138");
        assert_eq!(slow[0]["amount"], "-50");
    }

    #[test]
    fn source_columns_reach_all_three_derived_effect_rows() {
        let (rows, _, _) = derive_spell_rows(&fixture_tables(), &[], &[]).unwrap();
        assert_eq!(rows.effects.len(), 3);
        assert_eq!(
            rows.effects
                .iter()
                .map(|e| (
                    e.effect_index,
                    e.kind,
                    e.base_points,
                    e.die_sides,
                    e.per_level,
                    e.period_ms,
                    e.trigger_spell,
                    e.effect_mechanic
                ))
                .collect::<Vec<_>>(),
            vec![
                (0, A_MOD_STAT, 7, 1, 1.5, 1000, 1011, 1),
                (1, A_PERIODIC_HEAL, 15, 2, 2.5, 2000, 1012, 2),
                (2, E_TRIGGER, 21, 3, 3.5, 3000, 1013, 3),
            ]
        );
    }

    #[test]
    fn every_gouge_rank_imports_incapacitate_while_other_mod_stuns_remain_stuns() {
        let gouge = |id| Spell {
            id,
            name: "Gouge".into(),
            effect: [0, 0, EFFECT_APPLY_AURA],
            effect_aura: [0, 0, AuraMod::ModStun as u32],
            implicit_target_a: [0, 0, 6],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = [1776, 1777, 8629, 11285, 11286, 999_999]
            .into_iter()
            .map(gouge)
            .collect();

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for spell_id in [1776, 1777, 8629, 11285, 11286] {
            let control = rows
                .effects
                .iter()
                .find(|effect| effect.spell_id == spell_id)
                .unwrap();
            assert_eq!(
                (control.kind, control.p0, control.p1),
                (A_CONTROL, M_POLY, AuraMod::ModStun as i32)
            );
        }
        let unrelated = rows
            .effects
            .iter()
            .find(|effect| effect.spell_id == 999_999)
            .unwrap();
        assert_eq!((unrelated.kind, unrelated.p0), (A_CONTROL, M_STUN));
    }

    #[test]
    fn a_control_aura_keeps_its_source_aura_in_p1() {
        let auras = [
            AuraMod::ModConfuse,
            AuraMod::ModCharm,
            AuraMod::ModPossess,
            AuraMod::ModPacify,
            AuraMod::ModSilence,
            AuraMod::ModPacifySilence,
        ];
        let mut dbc = fixture_tables();
        dbc.spells = auras
            .iter()
            .zip(900_001..)
            .map(|(aura, id)| Spell {
                id,
                name: "Control fixture".into(),
                effect: [EFFECT_APPLY_AURA, 0, 0],
                effect_aura: [*aura as u32, 0, 0],
                implicit_target_a: [6, 0, 0],
                ..Default::default()
            })
            .collect();

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let imported: Vec<_> = rows
            .effects
            .iter()
            .map(|effect| (effect.kind, effect.p0, effect.p1))
            .collect();
        assert_eq!(
            imported,
            [
                (A_CONTROL, M_POLY, 5),
                (A_CONTROL, M_CHARM, 6),
                (A_CONTROL, M_CHARM, 2),
                (A_FLAG, 0, 25),
                (A_FLAG, 0, 27),
                (A_FLAG, 0, 60),
            ]
        );
    }

    #[test]
    fn source_header_reagents_and_references_reach_the_derived_rows() {
        let dbc = fixture_tables();
        let source = &dbc.spells[0];
        assert_eq!(source.targets, TARGET_FLAG_UNIT_ALLY);
        assert_eq!(source.equipment, [u32::MAX, 31, 1_048_608]);
        assert_eq!(source.implicit_target_b, [21, 22, 23]);
        assert_eq!(source.effect_base_dice, [1, 2, 3]);
        assert_eq!(source.effect_dice_per_level, [0.25, 0.5, 0.75]);
        assert_eq!(source.effect_points_per_combo, [4.5, 5.5, 6.5]);
        assert_eq!(source.effect_multiple_values, [0.5, 1.5, 2.5]);
        assert_eq!(source.effect_item_type, [123, 456, 789]);
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let header = &rows.headers[0];
        assert_eq!(header.name, "Fixture");
        assert_eq!(
            (header.school_mask, header.dispel_type, header.mechanic),
            (16, 1, 9)
        );
        assert_eq!(
            (
                header.attributes,
                header.gcd_ms,
                header.gcd_category,
                header.form_mask
            ),
            (64, 1000, 133, 1 << 16)
        );
        assert_eq!(
            header.cast_flags,
            CAST_FLAG_RANGED_AUTO_REPEAT | CAST_FLAG_REFUSES_SELF_CAST | CAST_FLAG_AIMS_AT_ENEMIES
        );
        assert_eq!(
            rows.eventai_metadata
                .iter()
                .map(|row| (row.spell_id, row.exclude_caster))
                .collect::<Vec<_>>(),
            [(5090003, true)]
        );
        assert_eq!(
            (header.power_type, header.cost, header.cast_time_ms),
            (0, 33, 1500)
        );
        assert_eq!(
            (header.cooldown_ms, header.range_yd, header.duration_ms),
            (2345, 35, 12000)
        );
        assert_eq!(
            (header.spell_level, header.max_level, header.max_stacks),
            (7, 60, 5)
        );
        assert_eq!(
            (header.proc_flags, header.proc_chance, header.proc_charges),
            (40, 75, 3)
        );
        assert_eq!(header.aura_interrupt, 1);
        assert_eq!(
            (
                header.interrupt_flags,
                header.channel_interrupt_flags,
                header.prevention_type
            ),
            (99, 88, 2)
        );
        assert_eq!(header.max_affected_targets, 4);
        assert_eq!(header.speed_yps, 20.0);
        assert_eq!(header.attributes_ex, 0x0008_0000);
        assert_eq!(
            (header.family_name, header.family_flags),
            (3, 0x1234_5678_8000_0001)
        );
        assert_eq!(
            rows.reagents.iter().map(reagent).collect::<Vec<_>>(),
            [(40720024, 5090003, 111, 2), (40720031, 5090003, 888, 9)]
        );
        assert_eq!(
            rows.effects
                .iter()
                .map(|e| (e.target, e.radius_yd, e.chain_targets))
                .collect::<Vec<_>>(),
            [
                (T_CHAIN_ENEMY, 7.0, 4),
                (T_SELF, 9.0, 5),
                (T_CHAIN_ENEMY, 0.0, 6)
            ]
        );
        assert_eq!(
            (rows.effects[0].p0, rows.effects[0].p0_kind),
            (2, P_STAT_ID)
        );
    }

    #[test]
    fn spell_range_keeps_both_bounds_and_defaults_a_missing_row_to_zero() {
        let mut dbc = fixture_tables();
        dbc.ranges = authored_table(22, &[&[114, 8.0f32.to_bits(), 35.0f32.to_bits()]]);
        for (index, expected) in [(114, (8.0, 35)), (0, (0.0, 0))] {
            dbc.spells[0].range = index;
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let header = &rows.headers[0];
            assert_eq!((header.min_range_yd, header.range_yd), expected);
        }
    }

    #[test]
    fn flagged_channels_keep_the_visual_kit_independently_of_chain_targets() {
        use lyracore_shared::spell_custom::*;
        let mut dbc = fixture_tables();
        dbc.visuals = authored_table(16, &[&[277, 0, 429, 0, 814, 430, 0]]);
        dbc.spells[0].attributes_ex1 = 0x40;
        dbc.spells[0].visual_id = 277;
        dbc.spells[0].custom_flags = SEND_CHANNEL_VISUAL;
        dbc.spells[0].aura_interrupt_flags = 0x180;
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let flags = rows.headers[0].custom_flags;
        assert_eq!(channel_kit(flags), 430);
        assert_eq!(
            flags & (BREAK_IN_WATER | BREAK_ON_LAND),
            BREAK_IN_WATER | BREAK_ON_LAND
        );
        assert_eq!(channel_kit(flags & !SEND_CHANNEL_VISUAL), 0);
    }

    #[test]
    fn chain_targets_require_the_channel_attribute_and_vmangos_channel_kit() {
        let mut dbc = fixture_tables();
        // Mind Flay visual 277 from build 5875, and a visual with only column 6 set.
        dbc.visuals = authored_table(
            16,
            &[&[277, 0, 429, 0, 814, 430, 0], &[1, 0, 0, 0, 0, 0, 430]],
        );
        for (attributes, visual, expected) in [
            (0x4004, 277, true),
            (0x40, 277, false),
            (0x04, 1, false),
            (0x04, 999, false),
        ] {
            dbc.spells[0].attributes_ex1 = attributes;
            dbc.spells[0].visual_id = visual;
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                rows.headers[0].cast_flags & CAST_FLAG_CHANNEL_TARGETS != 0,
                expected
            );
        }
    }

    #[test]
    fn shapeshift_daze_requires_icon_fifteen_no_dispel_and_no_snare_on_any_effect() {
        use lyracore_shared::spell::taxonomy::CAST_FLAG_DAZE_SLOW;
        for (icon, dispel, mechanic, effects, expected) in [
            (15, 0, 16, [0; 3], true),
            (14, 0, 16, [0; 3], false),
            (15, 1, 16, [0; 3], false),
            (15, 0, 11, [0; 3], false),
            (15, 0, 16, [0, 0, 11], false),
        ] {
            let mut dbc = fixture_tables();
            let spell = &mut dbc.spells[0];
            spell.icon_id = icon;
            spell.dispel_type = dispel;
            spell.mechanic = mechanic;
            spell.effect_mechanic = effects;
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                rows.headers[0].cast_flags & CAST_FLAG_DAZE_SLOW != 0,
                expected
            );
        }
    }

    #[test]
    fn stealth_exceptions_follow_the_icon_even_when_the_name_disagrees() {
        use lyracore_shared::spell::taxonomy::{CAST_FLAG_SAP_ICON, CAST_FLAG_STEALTH_SAFE};
        for (name, icon, expected) in [
            ("Sap", 249, CAST_FLAG_SAP_ICON),
            ("Stun Forever", 249, CAST_FLAG_SAP_ICON),
            ("Sap", 0, 0),
            ("Distract", 1478, 0),
            ("Pick Pocket", 227, 0),
            ("Shadowmeld", 103, CAST_FLAG_STEALTH_SAFE),
            ("Phasing Stealth", 250, CAST_FLAG_STEALTH_SAFE),
            ("Vanish", 252, CAST_FLAG_STEALTH_SAFE),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells[0].name = name.into();
            dbc.spells[0].icon_id = icon;
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                rows.headers[0].cast_flags & (CAST_FLAG_SAP_ICON | CAST_FLAG_STEALTH_SAFE),
                expected,
                "{name} ({icon})"
            );
        }
    }

    #[test]
    fn execute_logs_keep_lock_variants_scripted_summons_and_signed_durability_slots() {
        for effect in [33, 59, 41, 42, 76, 111, 112, 125] {
            let mut dbc = fixture_tables();
            dbc.spells[0].effect = [effect, 0, 0];
            dbc.spells[0].effect_aura = [0; 3];
            dbc.spells[0].effect_misc_value[0] = if effect == 111 { (-2i32) as u32 } else { 1 };
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let row = first_effect(&rows, dbc.spells[0].id);
            assert_eq!(row.p1, if effect == 33 { 0 } else { effect });
            if effect == 111 {
                assert_eq!(row.p0, -2);
            }
        }
    }

    #[test]
    fn instakill_and_spawn_keep_their_source_kind_for_spell_go_ordering() {
        for effect in [EFFECT_INSTAKILL, 46] {
            let mut dbc = fixture_tables();
            dbc.spells[0].effect = [effect, 0, 0];
            dbc.spells[0].effect_aura = [0; 3];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let row = first_effect(&rows, dbc.spells[0].id);
            if effect == EFFECT_INSTAKILL {
                assert_eq!(row.kind, E_INSTAKILL);
            } else {
                assert_eq!((row.kind, row.p1), (E_SCRIPTED, effect));
            }
        }
    }

    #[test]
    fn dispels_keep_the_distinction_between_unit_enemy_and_ally() {
        for (id, raw, target) in [
            (527, 25, T_TARGET_ANY),
            (19505, 25, T_TARGET_ANY),
            (370, 6, T_TARGET_ENEMY),
            (1152, 21, T_TARGET_ALLY),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id,
                name: "Dispel".into(),
                effect: [38, 0, 0],
                implicit_target_a: [raw, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(first_effect(&rows, id).target, target, "spell {id}");
        }
    }

    #[test]
    fn dispel_gate_keeps_unimported_effects_and_raw_radius_indices() {
        for (other, radius, bypass) in [(0, 0, 0), (38, 0, 0), (999, 0, 1), (0, 999, 1)] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: 19505,
                name: "Devour Magic".into(),
                effect: [38, 0, other],
                effect_radius: [radius, 0, 0],
                implicit_target_a: [6, 0, 6],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let dispel = first_effect(&rows, 19505);
            assert_eq!((dispel.kind, dispel.p1), (E_DISPEL, bypass));
        }
    }

    #[test]
    fn pet_combat_buffs_keep_their_icon_or_instakill_rule_on_the_header() {
        use lyracore_shared::spell::taxonomy::CAST_FLAG_PET_COMBAT_BUFF;
        for (icon, effect, expected) in [(0, 0, false), (153, 0, true), (0, EFFECT_INSTAKILL, true)]
        {
            let mut dbc = fixture_tables();
            dbc.spells[0].icon_id = icon;
            dbc.spells[0].effect[2] = effect;
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                rows.headers[0].cast_flags & CAST_FLAG_PET_COMBAT_BUFF != 0,
                expected
            );
        }
    }

    #[test]
    fn equip_form_and_aura_metadata_reaches_the_imported_header() {
        let mut dbc = fixture_tables();
        dbc.spells[0].shapeshift_mask = 145;
        dbc.spells[0].shapeshift_exclude = 671588450;
        dbc.spells[0].attributes_ex2 = 0x80000;
        dbc.spells[0].visual_id = 3580;
        dbc.spells[0].duration = 21;
        dbc.spells[0].category = 30;
        dbc.spells[0].recovery_time = 12000;
        dbc.spells[0].category_recovery_time = 60000;
        dbc.spells[0].mana_per_second = 52;
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let header = &rows.headers[0];
        assert_eq!((header.form_mask, header.form_exclude), (145, 671588450));
        assert_eq!(header.attributes_ex_2, 0x80000);
        assert_eq!(header.visual_id, 3580);
        assert_eq!(header.duration_index, 21);
        assert_eq!((header.category, header.category_cooldown_ms), (30, 60000));
        assert_eq!((header.cooldown_ms, header.recovery_ms), (60000, 12000));
        assert_eq!(header.cost_per_second, 52);
    }

    #[test]
    fn spell_headers_keep_both_level_costs_and_the_percentage_from_dbc() {
        let mut bytes = source_spell_fixture();
        for (column, value) in [(28, 6u32), (33, 3), (35, 2), (156, 14)] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut dbc = fixture_tables();
        dbc.spells = read_spells(&bytes).unwrap();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let header = &rows.headers[0];
        assert_eq!(header.base_level, 6);
        assert_eq!(header.cost_per_level, 3);
        assert_eq!(header.cost_per_second_per_level, 2);
        assert_eq!(header.cost_percentage, 14);
    }

    #[test]
    fn source_references_and_fractional_magnitudes_reach_effect_parameters() {
        let mut bytes = source_spell_fixture();
        for (column, value) in [(61, 62u32), (62, 24), (63, 6), (91, 0), (92, 0), (93, 107)] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut dbc = fixture_tables();
        dbc.spells = read_spells(&bytes).unwrap();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            (rows.effects[0].kind, rows.effects[0].p1),
            (E_POWER_BURN, 50)
        );
        assert_eq!(
            (
                rows.effects[1].kind,
                rows.effects[1].p0,
                rows.effects[1].p0_kind
            ),
            (E_CREATE_ITEM, 456, P_ITEM_ENTRY)
        );
        assert_eq!(
            (
                rows.effects[2].kind,
                rows.effects[2].p0,
                rows.effects[2].p0_kind,
                rows.effects[2].p1
            ),
            (A_SPELLMOD_FLAT, 4, P_SPELLMOD_OP, 789)
        );
    }

    #[test]
    fn a_mana_shield_keeps_its_school_mask_and_mana_multiple_and_a_school_absorb_no_multiple() {
        for (aura, multiple, p0_kind, expected) in [
            (97u32, 2.0f32, P_MANA_SHIELD_MASK, (1, 200)),
            (69, 2.0, P_SCHOOL_MASK, (1, 0)),
        ] {
            let mut bytes = source_spell_fixture();
            for (column, value) in [(61, 6u32), (91, aura), (97, multiple.to_bits()), (106, 1)] {
                bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
            }
            let mut dbc = fixture_tables();
            dbc.spells = read_spells(&bytes).unwrap();
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let effect = &rows.effects[0];
            assert_eq!(
                (effect.kind, effect.p0_kind, (effect.p0, effect.p1)),
                (A_ABSORB, p0_kind, expected),
                "aura {aura}"
            );
        }
    }

    #[test]
    fn a_flag_aura_keeps_its_source_aura_in_p1() {
        let mut bytes = source_spell_fixture();
        // Effect 0 applies SPELL_AURA_RESIST_PUSHBACK, as Concentration Aura does.
        for (column, value) in [(61, 6u32), (91, 149)] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut dbc = fixture_tables();
        dbc.spells = read_spells(&bytes).unwrap();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!((rows.effects[0].kind, rows.effects[0].p1), (A_FLAG, 149));
    }

    #[test]
    fn target_weapon_chances_keep_their_aura_type() {
        for aura in [184, 185, 187, 188] {
            let mut bytes = source_spell_fixture();
            for (column, value) in [(61, 6u32), (91, aura)] {
                bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
            }
            let mut dbc = fixture_tables();
            dbc.spells = read_spells(&bytes).unwrap();
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let effect = &rows.effects[0];
            assert_eq!((effect.kind, effect.p1), (A_FLAG, aura as i32));
        }
    }

    #[test]
    fn hunters_mark_attacker_bonus_imports_as_a_flag_aura_the_ranged_swing_reads() {
        let mut bytes = source_spell_fixture();
        // Effect 0 applies SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS, as Hunter's Mark does.
        for (column, value) in [(61, 6u32), (91, 127)] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut dbc = fixture_tables();
        dbc.spells = read_spells(&bytes).unwrap();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!((rows.effects[0].kind, rows.effects[0].p1), (A_FLAG, 127));
    }

    #[test]
    fn mechanic_resistance_keeps_the_mechanic_and_source_aura() {
        let mut bytes = source_spell_fixture();
        for (column, value) in [(61, 6u32), (91, 117), (106, 26)] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut dbc = fixture_tables();
        dbc.spells = read_spells(&bytes).unwrap();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!((effect.kind, effect.p0, effect.p1), (A_FLAG, 26, 117));
    }

    #[test]
    fn combat_competition_preserves_battle_shout_and_threat_masks() {
        let mut dbc = fixture_tables();
        let spell = &mut dbc.spells[0];
        spell.id = 24579;
        spell.attributes = 0;
        spell.attributes_ex2 = 0;
        spell.family_flags = 0;
        spell.effect = [6; 3];
        spell.effect_aura = [99, 124, 10];
        spell.effect_misc_value = [0, 0, 2];
        spell.effect_item_type = [0; 3];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            rows.effects.iter().map(|e| e.p1).collect::<Vec<_>>(),
            [1, 1, 2]
        );
        let spell = &mut dbc.spells[0];
        spell.id = 6673;
        spell.family_name = 4;
        spell.family_flags = 1 << 16;
        assert_eq!(modifier_exclusion_group(spell, 0), 0);
    }

    #[test]
    fn flat_stat_competition_exempts_passives_food_and_stacking_buffs() {
        let mut dbc = fixture_tables();
        let spell = &mut dbc.spells[0];
        spell.id = 17538;
        spell.attributes = 0;
        spell.effect = [6, 6, 0];
        spell.effect_aura = [29, 29, 0];
        spell.effect_item_type = [0, 7, 0];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!((rows.effects[0].p1, rows.effects[1].p1), (1, 0));
        let spell = &mut dbc.spells[0];
        spell.id = 8115;
        spell.attributes_ex2 = 0;
        spell.family_flags = 0;
        assert_eq!(modifier_exclusion_group(spell, 1), 8);
        spell.attributes = SPELL_ATTR_PASSIVE;
        assert_eq!(modifier_exclusion_group(spell, 0), 0);
        spell.attributes = 0;
        spell.attributes_ex2 = 0x8000_0000;
        assert_eq!(modifier_exclusion_group(spell, 0), 0);
        spell.attributes_ex2 = 0;
        spell.id = 10669;
        assert_eq!(modifier_exclusion_group(spell, 0), 0);
        spell.id = 8076;
        spell.family_name = 11;
        spell.family_flags = 1 << 16;
        assert_eq!(modifier_exclusion_group(spell, 0), 0);
    }

    #[test]
    fn resistance_auras_keep_their_unit_modifier_layer_in_p1() {
        let layers = |aura: u32| {
            let mut bytes = source_spell_fixture();
            for (column, value) in [(61, 6u32), (91, aura), (106, 1)] {
                bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
            }
            let mut dbc = fixture_tables();
            dbc.spells = read_spells(&bytes).unwrap();
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            (rows.effects[0].kind, rows.effects[0].p0, rows.effects[0].p1)
        };
        assert_eq!(layers(22), (A_MOD_RESISTANCE, 1, 0));
        assert_eq!(layers(83), (A_MOD_RESISTANCE, 1, 1));
        assert_eq!(layers(142), (A_MOD_RESISTANCE, 1, 2));
        assert_eq!(layers(101), (A_MOD_RESISTANCE, 1, 3));
        assert_eq!(layers(143), (A_MOD_RESISTANCE, 1, 4));
        assert_eq!(layers(182), (A_MOD_RESISTANCE, 1, 5));
    }

    #[test]
    fn cannon_fire_imports_a_flat_five_hundred_damage_at_the_database_destination() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell::default()];
        let spell = &mut dbc.spells[0];
        spell.school = 2;
        spell.id = 17278;
        spell.name = "Cannon Fire".into();
        spell.effect = [2, 0, 0];
        spell.effect_base_points[0] = 499;
        spell.effect_die_sides[0] = 1;
        spell.effect_base_dice[0] = 1;
        spell.implicit_target_a[0] = 17;
        spell.implicit_target_b[0] = 8;
        spell.effect_radius[0] = 10;
        dbc.radii = authored_table(4, &[&[10, 30.0f32.to_bits()]]);
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = first_effect(&rows, 17278);
        assert_eq!(
            (effect.kind, effect.base_points, effect.die_sides),
            (E_DAMAGE, 500, 1)
        );
        assert_eq!(effect.radius_yd, 30.0);
    }

    #[test]
    fn source_target_pairs_select_units_at_the_source_location() {
        let mut dbc = fixture_tables();
        dbc.spells[0].implicit_target_a = [21, 22, 57];
        dbc.spells[0].implicit_target_b = [0, 15, 0];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            rows.effects.iter().map(|e| e.target).collect::<Vec<_>>(),
            [T_TARGET_ALLY, T_AREA_ENEMY, T_TARGET_ALLY]
        );
    }

    #[test]
    fn every_pinned_location_target_uses_its_companion_unit_selection() {
        for target_a in [
            9, 10, 17, 18, 22, 32, 39, 41, 42, 43, 44, 46, 47, 48, 49, 50, 53, 55, 63,
        ] {
            assert_eq!(
                resolve_target(unit_selection_from_pair(target_a, 6), true),
                T_TARGET_ENEMY,
                "location target {target_a} did not use its enemy companion"
            );
        }
        assert_eq!(unit_selection_from_pair(0, 6), 6);
        assert_eq!(unit_selection_from_pair(45, 6), 45);
        assert_eq!(resolve_target(45, false), T_CHAIN_ALLY);
        assert_eq!(unit_selection_from_pair(26, 6), 26);
    }

    #[test]
    fn source_target_none_uses_compatible_flags_then_effect_defaults() {
        let mut dbc = fixture_tables();
        dbc.spells[0].implicit_target_a = [0; 3];
        dbc.spells[0].implicit_target_b = [0; 3];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            rows.effects
                .iter()
                .map(|effect| effect.target)
                .collect::<Vec<_>>(),
            [T_TARGET_ALLY, T_TARGET_ALLY, T_SCRIPTED]
        );

        dbc.spells[0].targets = 0;
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            rows.effects
                .iter()
                .map(|effect| effect.target)
                .collect::<Vec<_>>(),
            [T_SELF, T_SELF, T_SCRIPTED]
        );
    }

    #[test]
    fn evasion_and_fade_map_to_combat_fields() {
        use AuraMod::*;
        assert_eq!(aura_mod_to_kind(ModDodgePercent), A_MOD_COMBAT);
        assert_eq!(aura_mod_to_kind(ModTotalThreat), A_MOD_COMBAT);
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModDodgePercent, 0).0,
            i32::from(COMBAT_DODGE)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModTotalThreat, 0).0,
            i32::from(COMBAT_TEMPORARY_THREAT)
        );
        let mut dbc = fixture_tables();
        let spell = &mut dbc.spells[0];
        spell.id = 25780;
        spell.effect = [6, 0, 0];
        spell.effect_aura = [10, 0, 0];
        spell.effect_misc_value = [2, 0, 0];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!((effect.p0, effect.p1), (i32::from(COMBAT_THREAT), 2));
    }

    #[test]
    fn curated_correction_reclassifies_script_effects_by_name() {
        assert_eq!(
            correct_script_effect_kind("Holy Light", E_SCRIPTED, AuraMod::default()),
            E_HEAL
        );
        assert_eq!(
            correct_script_effect_kind("Life Tap", E_SCRIPTED, AuraMod::default()),
            E_CONVERT_RESOURCE
        );
        assert_eq!(
            correct_script_effect_kind("Feint", E_THREAT, AuraMod::default()),
            E_THREAT
        );
        assert_eq!(
            correct_script_effect_kind("Growl", E_TAUNT, AuraMod::default()),
            E_TAUNT
        );
        assert_eq!(
            correct_script_effect_kind("Garrote", E_SCRIPTED, AuraMod::default()),
            E_ADD_COMBO
        );
        assert_eq!(
            correct_script_effect_kind("Sinister Strike", E_SCRIPTED, AuraMod::default()),
            E_ADD_COMBO
        );
        assert_eq!(
            correct_script_effect_kind("Backstab", E_SCRIPTED, AuraMod::default()),
            E_ADD_COMBO
        );
        assert_eq!(
            correct_script_effect_kind("Gouge", E_SCRIPTED, AuraMod::default()),
            E_ADD_COMBO
        );
        assert_eq!(
            correct_script_effect_kind("Pick Pocket", E_SCRIPTED, AuraMod::default()),
            E_PICKPOCKET
        );
        assert_eq!(
            correct_script_effect_kind("Holy Light", E_HEAL, AuraMod::default()),
            E_HEAL
        );
        assert_eq!(
            correct_script_effect_kind("Frostbolt", E_DAMAGE, AuraMod::default()),
            E_DAMAGE
        );
        assert_eq!(
            correct_script_effect_kind("Some Other Spell", E_SCRIPTED, AuraMod::default()),
            E_SCRIPTED
        );
        assert_eq!(
            correct_script_effect_kind("Battle Stance", A_FLAG, AuraMod::default()),
            A_FLAG
        );
        assert_eq!(
            correct_script_effect_kind("Defensive Stance", A_FLAG, AuraMod::default()),
            A_FLAG
        );
        assert_eq!(
            correct_script_effect_kind("Berserker Stance", A_FLAG, AuraMod::default()),
            A_FLAG
        );
        assert_eq!(
            correct_script_effect_kind(
                "Create Healthstone (Minor)",
                E_SCRIPTED,
                AuraMod::default()
            ),
            E_CREATE_ITEM
        );
        assert_eq!(
            correct_script_effect_kind("Create Healthstone", E_SCRIPTED, AuraMod::default()),
            E_CREATE_ITEM
        );
        assert_eq!(
            correct_script_effect_kind(
                "Create Healthstone (Major)",
                E_SCRIPTED,
                AuraMod::default()
            ),
            E_CREATE_ITEM
        );
    }

    #[test]
    fn the_importer_stores_the_self_cast_decision_as_a_cast_flag() {
        let spell = |id, effect, aura, base, target_a| Spell {
            id,
            effect: [effect, 0, 0],
            effect_aura: [aura, 0, 0],
            effect_base_points: [base, 0, 0],
            implicit_target_a: [target_a, 0, 0],
            duration: 1,
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![spell(133, 2, 0, 0, 6), spell(1038, 6, 10, -31, 57)];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let flagged = |id| {
            rows.headers
                .iter()
                .find(|h| h.spell_id == id)
                .unwrap()
                .cast_flags
                & CAST_FLAG_REFUSES_SELF_CAST
                != 0
        };
        assert!(flagged(133));
        assert!(
            !flagged(1038),
            "Salvation is imported negative but positive for vmangos"
        );
    }

    #[test]
    fn weapon_procs_follow_a_melee_weapon_requirement_or_the_source_flag() {
        let spell = |id, name: &str, item_class, range, custom_flags| Spell {
            id,
            name: name.into(),
            equipment: [item_class, 0, 0],
            range,
            custom_flags,
            effect: [2, 0, 0],
            implicit_target_a: [6, 0, 0],
            duration: 1,
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        // Values from vmangos 4641790 spell_template; u32::MAX is equippedItemClass -1.
        dbc.spells = vec![
            spell(1715, "Hamstring", 2, 2, 0),
            spell(75, "Auto Shot", 2, 114, 0),
            spell(23881, "Bloodthirst", u32::MAX, 2, 0x2080),
            spell(133, "Fireball", u32::MAX, 4, 0),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let procs = |id| {
            rows.headers
                .iter()
                .find(|h| h.spell_id == id)
                .unwrap()
                .cast_flags
                & CAST_FLAG_WEAPON_PROCS
                != 0
        };
        assert!(procs(1715), "a melee weapon ability rolls weapon procs");
        assert!(!procs(75), "a ranged weapon spell does not");
        assert!(procs(23881), "the source flag grants weapon procs");
        assert!(!procs(133));
    }

    #[test]
    fn a_melee_or_ranged_spell_without_combat_range_or_a_weapon_rolls_the_level_skill() {
        let spell = |id, name: &str, item_class, range, damage_class| Spell {
            id,
            name: name.into(),
            equipment: [item_class, 0, 0],
            range,
            damage_class,
            effect: [2, 0, 0],
            implicit_target_a: [6, 0, 0],
            duration: 1,
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        // u32::MAX is equippedItemClass -1, and range index 2 is combat range.
        dbc.spells = vec![
            spell(24239, "Hammer of Wrath", u32::MAX, 5, 3),
            spell(23881, "Bloodthirst", u32::MAX, 2, 2),
            spell(3044, "Arcane Shot", 2, 114, 3),
            spell(133, "Fireball", u32::MAX, 4, 1),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let level_skill = |id| {
            rows.headers
                .iter()
                .find(|h| h.spell_id == id)
                .unwrap()
                .cast_flags
                & CAST_FLAG_LEVEL_SKILL
                != 0
        };
        assert!(level_skill(24239), "Hammer of Wrath is no weapon spell");
        assert!(
            !level_skill(23881),
            "a combat range ability rolls its weapon skill"
        );
        assert!(!level_skill(3044), "a weapon spell rolls its weapon skill");
        assert!(!level_skill(133), "a magic spell rolls no Attack Table");
    }

    #[test]
    fn flat_and_percent_modifiers_keep_both_words_of_their_own_mask() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 18271,
            name: "Modifier fixture".into(),
            effect: [6, 6, 6],
            effect_aura: [107, 108, 107],
            effect_item_type: [0x8000_0000_8000_0000, 4_295_492_618, 0xffff_ffff],
            implicit_target_a: [1; 3],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let db = load_effects(&spell_loads(&rows, &[], false));
        let sql = "SELECT kind,modifier_mask_high,p_1 FROM game_spell_effect
                   WHERE spell_id = 18271 ORDER BY effect_index";
        let masks = db
            .prepare(sql)
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, u8>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, i32>(2)? as u32,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            masks,
            [
                (A_SPELLMOD_FLAT, 0x8000_0000, 0x8000_0000),
                (A_SPELLMOD_PCT, 1, 525_322),
                (A_SPELLMOD_FLAT, 0, u32::MAX),
            ]
        );
    }

    #[test]
    fn divine_favor_and_improved_flash_of_light_cover_the_paladin_heals_vmangos_casts() {
        let paladin = |id, name: &str, family_flags, effect, effect_aura, misc, mask| Spell {
            id,
            name: name.into(),
            family_name: 10,
            family_flags,
            effect: [effect, 0, 0],
            effect_aura: [effect_aura, 0, 0],
            effect_misc_value: [misc, 0, 0],
            effect_item_type: [mask, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            paladin(635, "Holy Light", 0x8000_0000, 77, 0, 0, 0),
            paladin(19750, "Flash of Light", 0x4000_0000, 77, 0, 0, 0),
            paladin(19993, "Flash of Light", 0x2000, 10, 0, 0, 0),
            paladin(20216, "Divine Favor", 0, 6, 107, 7, 0x1_0020_6000),
            paladin(20249, "Improved Flash of Light", 0, 6, 107, 7, 0x2000),
        ];

        dbc.spells[1].bonus_coefficient = Some([0.0; 3]);
        dbc.spells[2].bonus_coefficient = Some([0.429, 0.0, 0.0]);
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let family_flags = |id| {
            rows.headers
                .iter()
                .find(|h| h.spell_id == id)
                .unwrap()
                .family_flags
        };
        let mask = |id| rows.effects.iter().find(|e| e.spell_id == id).unwrap().p1 as u32;
        assert_eq!(family_flags(635), 0x8000_0000);
        assert_eq!(family_flags(19750), 0x4000_2000);
        assert_eq!(first_effect(&rows, 19750).bonus_coefficient, 0.429);
        assert_eq!(mask(20216), 0x8020_2000);
        assert_eq!(first_effect(&rows, 20216).modifier_mask_high, 0);
        assert_eq!(mask(20249), 0x2000);
        for (modifier, heal) in [(20216, 635), (20216, 19750), (20249, 19750)] {
            assert_ne!(u64::from(mask(modifier)) & family_flags(heal), 0);
        }
        assert_eq!(u64::from(mask(20249)) & family_flags(635), 0);
    }

    #[test]
    fn finishers_come_from_the_finishing_move_attributes() {
        let finisher = |id, name: &str, attributes_ex1, family_name, family_flags, effect| Spell {
            id,
            name: name.into(),
            attributes_ex1,
            family_name,
            family_flags,
            effect,
            implicit_target_a: [6, 1, 0],
            duration: 1,
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.durations = authored_table(4, &[&[1, 6000, 0, 21000]]);
        dbc.spells = vec![
            Spell {
                effect_die_sides: [5, 0, 0],
                effect_points_per_combo: [5.0, 0.0, 0.0],
                ..finisher(2098, "Eviscerate", 0x0010_0200, 8, 0x0082_0000, [2, 3, 0])
            },
            finisher(
                31018,
                "Ferocious Bite",
                0x0010_0200,
                7,
                0x0080_0000,
                [2, 0, 0],
            ),
            finisher(
                5171,
                "Slice and Dice",
                0x0040_0400,
                8,
                0x0004_0000,
                [3, 6, 0],
            ),
            finisher(7384, "Overpower", 0x4810_0200, 4, 0x4, [121, 0, 0]),
            Spell {
                attributes: 0x1d0,
                ..finisher(14179, "Relentless Strikes", 0x0010_0000, 8, 0, [6, 0, 0])
            },
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let header = |id| rows.headers.iter().find(|h| h.spell_id == id).unwrap();
        let finishes = |id| header(id).cast_flags & CAST_FLAG_COMBO_FINISHER != 0;
        assert!(finishes(2098) && finishes(31018) && finishes(5171));
        assert!(
            !finishes(7384),
            "Overpower uses the bit for its dodge window"
        );
        assert!(!finishes(14179), "a passive talent is never cast");
        let eviscerate = first_effect(&rows, 2098);
        assert_eq!(
            (eviscerate.kind, eviscerate.points_per_combo),
            (E_FINISHER_DAMAGE, 5.0)
        );
        assert_eq!(first_effect(&rows, 31018).kind, E_FINISHER_DAMAGE);
        assert_eq!(
            (header(5171).duration_ms, header(5171).max_duration_ms),
            (6000, 21000)
        );
    }

    #[test]
    fn rez_name_rescue_covers_every_class_resurrect_and_guards_others() {
        assert_eq!(
            correct_script_effect_kind("Resurrection", E_SCRIPTED, AuraMod::default()),
            E_RESURRECT
        );
        assert_eq!(
            correct_script_effect_kind("Redemption", E_SCRIPTED, AuraMod::default()),
            E_RESURRECT
        );
        assert_eq!(
            correct_script_effect_kind("Rebirth", E_SCRIPTED, AuraMod::default()),
            E_RESURRECT
        );
        assert_eq!(
            correct_script_effect_kind("Ancestral Spirit", E_SCRIPTED, AuraMod::default()),
            E_RESURRECT
        );

        assert_eq!(
            correct_script_effect_kind("Reincarnation", E_SCRIPTED, AuraMod::default()),
            E_SCRIPTED
        );
    }

    const SOULSTONE_RANKS: [(u32, u32, i32, u32); 5] = [
        (20707, 3026, -401, 700),
        (20762, 20758, -751, 1200),
        (20763, 20759, -1101, 1700),
        (20764, 20760, -1601, 2200),
        (20765, 20761, -2201, 2800),
    ];

    fn soulstone_aura(id: u32) -> Spell {
        Spell {
            id,
            name: "Soulstone Resurrection".into(),
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [AuraMod::Dummy as u32, 0, 0],
            implicit_target_a: [21, 0, 0],
            ..Default::default()
        }
    }

    fn self_resurrect_spell(id: u32, raw_base: i32, misc: u32) -> Spell {
        Spell {
            id,
            name: "Use Soulstone".into(),
            effect: [94, 0, 0],
            effect_base_points: [raw_base, 0, 0],
            effect_die_sides: [1, 0, 0],
            effect_misc_value: [misc, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }
    }

    fn aura_spell(id: u32, name: &str, aura: u32, misc: u32) -> Spell {
        Spell {
            id,
            name: name.into(),
            effect: [6, 0, 0],
            effect_base_points: [-1, 0, 0],
            effect_die_sides: [1, 0, 0],
            effect_aura: [aura, 0, 0],
            effect_misc_value: [misc, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }
    }

    #[test]
    fn proximity_detection_keeps_level_limit_and_target_aura_types() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                max_target_level: 40,
                ..aura_spell(10001, "Soothe", 91, 0)
            },
            aura_spell(10002, "Detected", 152, 0),
            aura_spell(10003, "Stealth bonus", 154, 0),
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(first_effect(&rows, 10001).p0, 40);
        for (id, source) in [(10002, 152), (10003, 154)] {
            let effect = first_effect(&rows, id);
            assert_eq!((effect.kind, effect.p1), (A_FLAG, source));
        }
    }

    #[test]
    fn furor_is_an_entry_chance_for_the_feral_forms_that_stays_outside_them() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            effect_base_points: [99, 0, 0],
            ..aura_spell(17061, "Furor", AuraMod::Dummy as u32, 0)
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = first_effect(&rows, 17061);
        assert_eq!(
            (effect.kind, effect.base_points),
            (A_FORM_ENTRY_CHANCE, 100)
        );
        let header = rows
            .headers
            .iter()
            .find(|header| header.spell_id == 17061)
            .unwrap();
        assert_eq!(
            header.form_mask,
            1 | 1 << 4 | 1 << 7,
            "Cat, Bear and Dire Bear"
        );
        assert_ne!(
            header.attributes_ex_2 & 0x80000,
            0,
            "allowed while not shapeshifted"
        );
    }

    #[test]
    fn only_declared_forms_import_as_shapeshift_auras() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                attributes_ex1: 0x1000_0000,
                ..aura_spell(2457, "Battle Stance", 36, 17)
            },
            aura_spell(71, "Defensive Stance", 36, 18),
            aura_spell(2458, "Berserker Stance", 36, 19),
            aura_spell(5487, "Bear Form", 36, 5),
            aura_spell(9634, "Dire Bear Form", 36, 8),
            aura_spell(768, "Cat Form", 36, 1),
            aura_spell(783, "Travel Form", 36, 3),
            aura_spell(1066, "Aquatic Form", 36, 4),
            aura_spell(24858, "Moonkin Form", 36, 31),
            aura_spell(1784, "Stealth", 36, 30),
            aura_spell(2645, "Ghost Wolf", 36, 16),
            aura_spell(15473, "Shadowform", 36, 28),
            aura_spell(7090, "Bear Form", 36, 14),
            aura_spell(27827, "Spirit of Redemption", 36, 32),
            aura_spell(23397, "Berserk", 36, 19),
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for (spell, form) in [
            (2457, 17),
            (71, 18),
            (2458, 19),
            (5487, 5),
            (9634, 8),
            (768, 1),
            (783, 3),
            (1066, 4),
            (24858, 31),
            (1784, 30),
            (2645, 16),
            (15473, 28),
            (27827, 32),
        ] {
            let effect = first_effect(&rows, spell);
            assert_eq!(
                (effect.kind, effect.p0, effect.p0_kind),
                (A_SHAPESHIFT, form, P_FORM)
            );
        }
        let berserk = first_effect(&rows, 23397);
        assert_eq!(
            (berserk.kind, berserk.p0, berserk.trigger_spell),
            (A_SHAPESHIFT, 19, 2458),
            "Nefarian's Berserk ends into Berserker Stance"
        );
        assert_eq!(first_effect(&rows, 2458).trigger_spell, 0);
        let locks = |spell: u32| {
            rows.headers
                .iter()
                .find(|header| header.spell_id == spell)
                .unwrap()
                .cast_flags
                & CAST_FLAG_LOCKS_FORM
                != 0
        };
        assert!(
            locks(23397),
            "Berserk locks the warrior in Berserker Stance"
        );
        assert!(!locks(2458));
        assert_eq!(first_effect(&rows, 7090).kind, A_FLAG);
        let cancel = |spell: u32| {
            rows.headers
                .iter()
                .find(|header| header.spell_id == spell)
                .unwrap()
                .cast_flags
                & CAST_FLAG_NO_AURA_CANCEL
        };
        assert_ne!(cancel(2457), 0, "a stance has no aura icon to cancel");
        assert_eq!(cancel(5487), 0);
    }

    #[test]
    fn the_spell_plan_writes_each_spells_form_set_as_rows() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            shapeshift_mask: 0x0003_0000,
            shapeshift_exclude: 0x0004_0000,
            ..aura_spell(72, "Shield Bash", 0, 0)
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(
            crate::load::loaded_text(&spell_loads(&rows, &[], false), "game_spell_form"),
            [(17, false), (18, false), (19, true)].map(|(form, excluded)| format!(
                "id={},spell_id=72,form_id={form},excluded={excluded}",
                (72u64 << 32) | form
            ))
        );
    }

    #[test]
    fn a_reimport_leaves_every_row_of_a_package_form() {
        use lyracore_package_delta::{packed_form_spell_id, packed_spell_form_id};
        const PACKAGE_FORM: u32 = 18_000_001;
        const PACKAGE_SPELL: u32 = 6_000_001;
        let mut dbc = fixture_tables();
        dbc.shapeshift_forms = vec![crate::spell_form::ShapeshiftFormEntry {
            id: 17,
            name: "Battle Stance".into(),
            flags: 0x7,
            creature_type: 0,
        }];
        dbc.spells = vec![Spell {
            shapeshift_mask: 0x0001_0000,
            ..aura_spell(78, "Heroic Strike", 0, 0)
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let shard = rusqlite::Connection::open_in_memory().unwrap();
        shard
            .execute_batch(&format!(
                "CREATE TABLE game_form (form_id INTEGER PRIMARY KEY, name TEXT, spell_id INTEGER,
                     acts_as_shapeshifted BOOLEAN, power_type INTEGER, power_on_entry INTEGER,
                     default_for_class INTEGER, client_form INTEGER, natural_attack_ms INTEGER,
                     attack_power_from_agility BOOLEAN, clears_snares BOOLEAN,
                     entry_chance_spell INTEGER, blocks_mounting BOOLEAN,
                     alliance_display_id INTEGER, horde_display_id INTEGER, display_scale REAL, creature_type INTEGER);
                 CREATE TABLE game_form_spell (id INTEGER PRIMARY KEY, form_id INTEGER,
                     spell_id INTEGER, required_spell INTEGER, amount_spell INTEGER);
                 CREATE TABLE game_spell_form (id INTEGER PRIMARY KEY, spell_id INTEGER,
                     form_id INTEGER, excluded BOOLEAN);
                 INSERT INTO game_form VALUES (17,'Old Battle Stance',2457,true,1,0,1,17,0,false,false,0,false,0,0,1.0,0),
                     ({PACKAGE_FORM},'Kindled Aspect',{PACKAGE_SPELL},true,1,1,0,5,0,false,false,0,false,0,0,1.0,0);
                 INSERT INTO game_form_spell VALUES ({},{PACKAGE_FORM},{PACKAGE_SPELL},0,0);
                 INSERT INTO game_spell_form VALUES ({},78,18,false),({},78,40,false),
                     ({},78,{PACKAGE_FORM},false),({},{PACKAGE_SPELL},{PACKAGE_FORM},true);",
                packed_form_spell_id(PACKAGE_FORM, PACKAGE_SPELL),
                packed_spell_form_id(78, 18),
                packed_spell_form_id(78, 40),
                packed_spell_form_id(78, PACKAGE_FORM),
                packed_spell_form_id(PACKAGE_SPELL, PACKAGE_FORM),
            ))
            .unwrap();

        for sql in spell_load_sql(&spell_loads(&rows, &[], false)) {
            let table = sql.split_whitespace().nth(2).unwrap_or_default();
            if matches!(table, "game_form" | "game_form_spell" | "game_spell_form") {
                shard.execute_batch(&sql).unwrap();
            }
        }

        let ids = |sql: &str| -> Vec<(u32, u32)> {
            let mut statement = shard.prepare(sql).unwrap();
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert_eq!(
            ids("SELECT form_id, spell_id FROM game_form ORDER BY form_id"),
            [(17, 2457), (PACKAGE_FORM, PACKAGE_SPELL)]
        );
        assert_eq!(
            ids("SELECT form_id, spell_id FROM game_form_spell ORDER BY form_id, spell_id"),
            [(17, 21156), (PACKAGE_FORM, PACKAGE_SPELL)]
        );
        assert_eq!(
            ids("SELECT spell_id, form_id FROM game_spell_form ORDER BY spell_id, form_id"),
            [(78, 17), (78, PACKAGE_FORM), (PACKAGE_SPELL, PACKAGE_FORM)],
            "the import rewrites the imported Form Sets of its spells and leaves Package Forms alone"
        );
    }

    #[test]
    fn tactical_mastery_imports_the_rage_a_stance_keeps() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            aura_spell(12295, "Tactical Mastery", 112, 831),
            aura_spell(12679, "Tactical Mastery", 112, 835),
            aura_spell(9999, "Other class script", 112, 4),
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for (spell, rage) in [(12295, 50), (12679, 250)] {
            let effect = first_effect(&rows, spell);
            assert_eq!(
                (
                    effect.kind,
                    effect.base_points,
                    effect.die_sides,
                    effect.p0,
                    effect.p0_kind
                ),
                (
                    A_FORM_POWER_RETAINED,
                    rage,
                    0,
                    i32::from(power_type::RAGE),
                    P_POWER_TYPE
                )
            );
        }
        assert_eq!(first_effect(&rows, 9999).kind, A_INERT);
    }

    fn first_effect(rows: &SpellRows, spell_id: u32) -> &GameSpellEffect {
        rows.effects
            .iter()
            .find(|effect| effect.spell_id == spell_id)
            .unwrap()
    }

    #[test]
    fn combat_and_spell_bonuses_keep_their_source_and_mask() {
        for (aura, misc) in [
            (28, 0),
            (122, 0),
            (150, 0),
            (136, 126),
            (174, 126),
            (175, 0),
            (179, 16),
            (112, 913),
        ] {
            let e = equip_review_effect(11170, aura, 4, misc, (6, 1, 0));
            assert_eq!((e.kind, e.p0, e.p1), (A_FLAG, misc as i32, aura as i32));
        }
    }

    fn equip_review_effect(
        spell_id: u32,
        aura: u32,
        raw_points: i32,
        misc: u32,
        shape: (i32, i32, i32),
    ) -> GameSpellEffect {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: spell_id,
            name: format!("Equip review {spell_id}"),
            attributes: 192,
            duration: 21,
            equipment: [u32::MAX, 0, 0],
            effect: [shape.0, 0, 0],
            effect_aura: [aura, 0, 0],
            effect_base_points: [raw_points, 0, 0],
            effect_die_sides: [1, 0, 0],
            effect_misc_value: [misc, 0, 0],
            implicit_target_a: [shape.1, 0, 0],
            implicit_target_b: [shape.2, 0, 0],
            ..Default::default()
        }];
        let (mut rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        rows.effects.remove(0)
    }

    #[test]
    fn onyxia_breath_and_heated_ground_trigger_the_next_location_once() {
        for (id, kind, child) in [(17086, 2, 17087), (22191, 27, 22192)] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![
                Spell {
                    id,
                    effect: [kind, 64, 0],
                    effect_aura: [if kind == 27 { 3 } else { 0 }, 0, 0],
                    implicit_target_a: [17, 0, 0],
                    implicit_target_b: [16, 0, 0],
                    effect_trigger_spell: [0, child, 0],
                    ..Default::default()
                },
                Spell {
                    id: child,
                    ..Default::default()
                },
            ];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let link = rows
                .effects
                .iter()
                .find(|row| row.spell_id == id && row.effect_index == 1)
                .unwrap();
            assert_eq!(
                (link.kind, link.target, link.trigger_spell),
                (E_TRIGGER, T_SELF, child)
            );
        }
    }

    fn area_aura_effect(
        effect: i32,
        aura: u32,
        (target_a, target_b): (i32, i32),
        attributes_ex3: u32,
    ) -> GameSpellEffect {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 10,
            name: "Area aura fixture".to_string(),
            attributes_ex3,
            duration: 1,
            effect: [effect, 0, 0],
            effect_aura: [aura, 0, 0],
            effect_base_points: [24, 0, 0],
            effect_amplitude: [1000, 0, 0],
            implicit_target_a: [target_a, 0, 0],
            implicit_target_b: [target_b, 0, 0],
            ..Default::default()
        }];
        let (mut rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        rows.effects.remove(0)
    }

    #[test]
    fn a_persistent_area_aura_imports_as_its_aura_in_a_ground_area_at_its_destination() {
        // Blizzard, Rain of Fire, Volley, Hurricane and Flamestrike aim at TARGET 28.
        let effect = area_aura_effect(27, 3, (28, 0), 0);
        assert_eq!(
            (effect.kind, effect.target, effect.period_ms),
            (A_PERIODIC_DAMAGE, T_GROUND_AREA, 1000)
        );
    }

    #[test]
    fn a_persistent_area_aura_at_the_caster_imports_as_a_ground_area_on_the_caster() {
        // Consecration aims at TARGET 18 then 16.
        let effect = area_aura_effect(27, 3, (18, 16), 0);
        assert_eq!(
            (effect.kind, effect.target),
            (A_PERIODIC_DAMAGE, T_GROUND_AREA_AT_CASTER)
        );
    }

    #[test]
    fn a_persistent_area_aura_that_outlasts_leaving_imports_as_a_ground_area() {
        // Explosive Trap Effect sets SPELL_ATTR_EX3_NO_AVOIDANCE, which the Module reads.
        let effect = area_aura_effect(27, 3, (28, 0), 0x40);
        assert_eq!(
            (effect.kind, effect.target),
            (A_PERIODIC_DAMAGE, T_GROUND_AREA)
        );
    }

    #[test]
    fn a_persistent_area_aura_of_any_type_imports_as_a_ground_area() {
        // Hurricane's attack speed slow, Frost Trap Aura's snare and Manastorm's mana drain.
        for (aura, kind) in [
            (138, A_MOD_SPEED),
            (33, A_MOD_SPEED),
            (64, A_PERIODIC_ENERGIZE),
        ] {
            let effect = area_aura_effect(27, aura, (28, 0), 0);
            assert_eq!((effect.kind, effect.target), (kind, T_GROUND_AREA));
        }
    }

    #[test]
    fn a_persistent_area_periodic_trigger_imports_as_a_trigger_the_unit_inside_casts() {
        // Frost Trap Aura's Dummy Trigger and Air Bubbles' Water Breathing every 2 s.
        let effect = area_aura_effect(27, 23, (28, 0), 0);
        assert_eq!(
            (effect.kind, effect.target, effect.period_ms),
            (A_PERIODIC_SELF_TRIGGER, T_GROUND_AREA, 1000)
        );
    }

    #[test]
    fn consume_schedules_only_the_holder_and_leaves_the_hunters_cast_inert() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                id: 25371,
                duration: 1,
                effect: [5, 6, 6],
                effect_aura: [0, 12, 23],
                effect_amplitude: [0, 0, 1000],
                implicit_target_a: [6; 3],
                implicit_target_b: [48, 0, 0],
                ..Default::default()
            },
            Spell {
                id: 25373,
                effect: [9, 0, 0],
                implicit_target_a: [6, 0, 0],
                effect_multiple_values: [2.0, 0.0, 0.0],
                ..Default::default()
            },
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let tick = rows
            .effects
            .iter()
            .find(|e| e.spell_id == 25371 && e.effect_index == 2)
            .unwrap();
        assert_eq!(
            (tick.kind, tick.target, tick.period_ms, tick.trigger_spell),
            (A_PERIODIC_SELF_TRIGGER, T_TARGET_ENEMY, 1000, 0)
        );
        let child = rows.effects.iter().find(|e| e.spell_id == 25373).unwrap();
        assert_eq!(child.kind, E_SCRIPTED);
    }

    #[test]
    fn missing_periodic_children_preserve_channel_and_holder_casters() {
        for (id, index, channel, trigger) in [
            (9712, 0, true, 21029),
            (22842, 0, false, 0),
            (22895, 0, false, 0),
            (22896, 0, false, 0),
            (23493, 0, false, 0),
            (26009, 0, false, 0),
            (26136, 0, false, 0),
            (27746, 0, false, 0),
            (27747, 0, false, 0),
            (27819, 0, false, 0),
            (23170, 0, false, 23171),
            (24743, 2, false, 24731),
            (24832, 2, false, 24731),
            (24834, 0, false, 0), // The scheduler rotates the child on every tick.
            (28522, 2, false, 28535),
        ] {
            let mut dbc = fixture_tables();
            let mut spell = Spell {
                id,
                attributes_ex1: if channel { 4 } else { 0 },
                duration: 1,
                ..Default::default()
            };
            spell.effect[index] = 6;
            spell.effect_aura[index] = 23;
            spell.effect_amplitude[index] = 5000;
            spell.implicit_target_a[index] = 1;
            dbc.spells = vec![spell];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let effect = &rows.effects[0];
            let kind = if channel {
                A_PERIODIC_TRIGGER
            } else {
                A_PERIODIC_SELF_TRIGGER
            };
            assert_eq!(
                (effect.kind, effect.trigger_spell, effect.period_ms),
                (kind, trigger, 5000)
            );
        }
    }

    #[test]
    fn rest_triggers_keep_their_child_and_period_without_changing_instant_casts() {
        let mut dbc = fixture_tables();
        for (id, period, child) in [
            (3825, 3000, 3826),
            (6498, 3000, 6497),
            (6821, 3000, 6816),
            (8713, 3000, 8714),
            (11966, 3000, 11968),
            (16577, 3000, 12625),
            (19483, 2000, 20153),
            (22391, 30000, 22392),
            (29402, 10000, 29421),
        ] {
            dbc.spells = vec![Spell {
                id,
                duration: 1,
                effect: [6, 64, 0],
                effect_aura: [23, 0, 0],
                effect_amplitude: [period, period, 0],
                effect_trigger_spell: [child, child, 0],
                implicit_target_a: [1, 1, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let held = &rows.effects[0];
            assert_eq!(
                (held.kind, held.period_ms, held.trigger_spell),
                (A_PERIODIC_SELF_TRIGGER, period, child),
                "spell {id}"
            );
            assert_eq!(rows.effects[1].kind, E_TRIGGER);
        }
    }

    #[test]
    fn periodic_self_triggers_stay_on_the_aura_holder() {
        for (id, trigger, period, target) in [
            (25026, 42, 1000, 1),
            (25027, 42, 1000, 1),
            (4044, 4045, 3000, 1),
            (4048, 4049, 3000, 1),
            (19809, 19808, 3000, 1),
            (28820, 18350, 1000, 1),
            (28820, 0, 1000, 1),
            (16191, 42, 1000, 1),
            (28313, 28315, 10000, 15),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id,
                name: "Periodic trigger fixture".to_string(),
                duration: 1,
                effect: [6, 0, 0],
                effect_aura: [23, 0, 0],
                effect_amplitude: [period, 0, 0],
                effect_trigger_spell: [trigger, 0, 0],
                implicit_target_a: [target, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let effect = &rows.effects[0];
            assert_eq!(
                (effect.kind, effect.period_ms, effect.trigger_spell),
                (A_PERIODIC_SELF_TRIGGER, period, trigger)
            );
        }
    }

    #[test]
    fn a_channelled_persistent_area_periodic_trigger_is_still_cast_by_the_unit_inside() {
        // Summoning Portal (16136) channels a 5 s summon trigger in front of its caster.
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 10,
            name: "Summoning Portal fixture".to_string(),
            attributes_ex1: 0x4,
            duration: 1,
            effect: [27, 0, 0],
            effect_aura: [23, 0, 0],
            effect_amplitude: [5000, 0, 0],
            effect_trigger_spell: [15794, 0, 0],
            implicit_target_a: [47, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!(
            (effect.kind, effect.target, effect.trigger_spell),
            (A_PERIODIC_SELF_TRIGGER, T_GROUND_AREA_AT_CASTER, 15794)
        );
    }

    fn taming_rod_fixture(id: u32) -> Vec<GameSpellEffect> {
        let mut dbc = fixture_tables();
        // Tame Ice Claw Bear 19548: a channel of a threat effect and a Dummy Aura at the beast.
        dbc.spells = vec![Spell {
            id,
            name: "Taming rod fixture".to_string(),
            attributes_ex1: 0x4,
            duration: 1,
            effect: [63, 6, 0],
            effect_aura: [0, 4, 0],
            effect_base_points: [9, 0, 0],
            implicit_target_a: [6, 6, 0],
            ..Default::default()
        }];
        derive_spell_rows(&dbc, &[], &[]).unwrap().0.effects
    }

    #[test]
    fn a_taming_rods_aura_casts_its_credit_spell_at_the_beast_when_the_channel_ends() {
        let effects = taming_rod_fixture(19548);
        let aura = effects.iter().find(|e| e.effect_index == 1).unwrap();
        assert_eq!(
            (aura.kind, aura.target, aura.period_ms, aura.trigger_spell),
            (A_PERIODIC_TRIGGER, T_TARGET_ENEMY, 12_000, 19597)
        );
        let other = taming_rod_fixture(10);
        let dummy = other.iter().find(|e| e.effect_index == 1).unwrap();
        assert_eq!((dummy.kind, dummy.trigger_spell), (A_FLAG, 0));
    }

    #[test]
    fn smokeys_explosives_dispatch_the_first_dummy_to_the_player() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 19250,
            name: "Placing Smokey's Explosives".to_string(),
            effect: [3, 76, 3],
            requires_spell_focus: 983,
            implicit_target_a: [38, 1, 38],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!((effect.kind, effect.target), (E_SCRIPTED, T_SELF));
    }

    #[test]
    fn release_rageclaw_accepts_a_hostile_corpse_and_credits_the_caster() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 10617,
            name: "Release Rageclaw".to_string(),
            effect: [3, 16, 0],
            effect_misc_value: [0, 2561, 0],
            implicit_target_a: [25, 1, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let dummy = &rows.effects[0];
        let credit = &rows.effects[1];
        assert_eq!((dummy.kind, dummy.target), (E_SCRIPTED, T_TARGET_ANY));
        assert_eq!(
            (credit.kind, credit.target, credit.p0),
            (E_QUEST_COMPLETE, T_SELF, 2561)
        );
    }

    #[test]
    fn a_quest_complete_effect_imports_with_the_quest_it_completes_and_its_spell_focus() {
        let mut dbc = fixture_tables();
        // Place Toxic Fogger 6620's effect 2 completes quest 1086 at spell focus 15.
        dbc.spells = vec![Spell {
            id: 10,
            name: "Quest complete fixture".to_string(),
            duration: 1,
            effect: [16, 0, 0],
            effect_misc_value: [1086, 0, 0],
            implicit_target_a: [1, 0, 0],
            requires_spell_focus: 15,
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!(
            (
                effect.kind,
                effect.target,
                effect.p0,
                effect.p0_kind,
                effect.p1
            ),
            (E_QUEST_COMPLETE, T_SELF, 1086, P_RAW, 15)
        );
    }

    #[test]
    fn a_persistent_area_aura_at_the_database_location_imports_at_its_target_position() {
        // Heated Ground (22191 to 22202) aims at TARGET 17 then 16.
        let effect = area_aura_effect(27, 3, (17, 16), 0);
        assert_eq!(
            (effect.kind, effect.target),
            (A_PERIODIC_DAMAGE, T_GROUND_AREA_AT_TARGET_POSITION)
        );
    }

    #[test]
    fn a_persistent_area_aura_aimed_at_enemies_makes_its_spell_harmful() {
        let area = |aura: u32, targets: (i32, i32)| Spell {
            effect: [27, 0, 0],
            effect_aura: [aura, 0, 0],
            implicit_target_a: [targets.0, 0, 0],
            implicit_target_b: [targets.1, 0, 0],
            ..Default::default()
        };
        // Flare's dispel immunity at TARGET 28, and Consecration's TARGET 18 then 16.
        assert!(spell_is_negative(&area(41, (28, 0))));
        assert!(spell_is_negative(&area(4, (18, 16))));
        // Tower Buff's dummy at TARGET 18 then 29.
        assert!(!spell_is_negative(&area(4, (18, 29))));
    }

    #[test]
    fn periodic_damage_applied_to_units_in_an_area_stays_an_aura_on_each_unit() {
        let effect = area_aura_effect(6, 3, (28, 0), 0);
        assert_eq!(
            (effect.kind, effect.target),
            (A_PERIODIC_DAMAGE, T_AREA_ENEMY)
        );
    }

    #[test]
    fn equip_review_the_source_aura_census_enables_only_audited_consumers() {
        let cases = [
            (3, 19307, 99, 0, (6, 1, 0), false),
            (4, 16372, 0, 0, (6, 1, 0), true),
            (8, 5707, 9, 0, (6, 1, 0), false),
            (13, 7685, 3, 4, (6, 1, 0), true),
            (14, 5102, -2, 1, (6, 1, 0), true),
            (15, 15438, 2, 0, (6, 1, 0), true),
            (17, 12418, 17, 0, (6, 1, 0), true),
            (19, 17623, 999, 4, (6, 1, 0), true),
            (22, 12956, 9, 32, (6, 1, 0), true),
            (23, 758, -1, 0, (6, 1, 0), true),
            (29, 7363, 3, 4, (35, 1, 0), true),
            (30, 7515, 2, 95, (6, 1, 0), true),
            (31, 17625, 7, 0, (6, 1, 0), true),
            (42, 4070, 0, 0, (6, 1, 0), true),
            (43, 16550, 59, 0, (6, 1, 0), true),
            (45, 4152, 0, 7, (6, 1, 0), true),
            (47, 13665, 0, 0, (6, 1, 0), true),
            (49, 13669, 0, 0, (6, 1, 0), true),
            (51, 13674, 0, 0, (6, 1, 0), true),
            (52, 7597, 0, 0, (6, 1, 0), true),
            (54, 15464, 0, 0, (6, 1, 0), true),
            (55, 23727, 0, 0, (6, 1, 0), true),
            (56, 8299, 0, 10697, (6, 1, 0), true),
            (57, 23434, 49, 0, (6, 1, 0), true),
            (58, 8747, 14, 0, (6, 1, 0), true),
            (64, 19307, 99, 0, (6, 1, 0), false),
            (71, 18382, 1, 126, (6, 1, 0), true),
            (77, 7219, -1, 3, (6, 1, 0), true),
            (82, 11789, -1, 0, (6, 1, 0), true),
            (85, 18378, 7, 0, (6, 1, 0), true),
            (89, 28347, 9, 0, (6, 1, 0), false),
            (99, 9138, 5, 0, (6, 1, 0), true),
            (102, 14097, 44, 4, (6, 1, 0), true),
            (107, 18388, -2001, 11, (6, 1, 0), true),
            (108, 23043, 49, 9, (6, 1, 0), true),
            (109, 17768, 99, 0, (6, 1, 0), true),
            (112, 27853, 49, 4415, (6, 1, 0), false),
            (117, 18985, 4, 9, (6, 1, 0), true),
            (123, 25717, -301, 4, (6, 1, 0), true),
            (124, 9138, 5, 0, (6, 1, 0), true),
            (130, 13587, 2, 0, (6, 1, 0), true),
            (131, 14097, 44, 4, (6, 1, 0), true),
            (135, 7678, 8, 126, (6, 1, 0), true),
            (138, 18065, 9, 0, (6, 1, 0), true),
            (139, 28282, 0, 529, (6, 1, 0), true),
            (139, 19690, 3, 56, (6, 1, 0), true),
            (140, 23674, 149, 0, (6, 1, 0), true),
            (141, 14824, 9, 0, (6, 1, 0), true),
            (144, 23409, 1, 0, (6, 1, 0), true),
            (154, 17746, 4, 0, (6, 1, 0), true),
            (158, 22852, 22, 0, (6, 1, 0), true),
            (161, 12956, 2, 0, (6, 1, 0), true),
            (180, 22849, 34, 32, (6, 1, 0), true),
        ];
        for (aura, spell, points, misc, shape, supported) in cases {
            assert_eq!(
                equip_review_effect(spell, aura, points, misc, shape).equip_supported,
                supported,
                "{spell}: {aura}"
            );
        }
        assert!(equip_aura_supported(52, 0, [2, 0, 0]));
        assert!(!equip_aura_supported(52, 0, [4, 0, 0]));
        assert!(!equip_aura_supported(85, 3, [u32::MAX, 0, 0]));
    }

    #[test]
    fn ward_and_anubisath_reflection_preserve_each_school_and_talent_mask() {
        let mut dbc = fixture_tables();
        let pair = |id, auras, points, masks, target| Spell {
            id,
            name: format!("Reflection {id}"),
            effect: [6, 6, 0],
            effect_aura: auras,
            effect_base_points: points,
            effect_misc_value: masks,
            effect_die_sides: [1, 1, 0],
            implicit_target_a: [target, target, 0],
            ..Default::default()
        };
        dbc.spells = vec![
            pair(543, [69, 74, 0], [164, -1, 0], [4, 4, 0], 1),
            pair(6143, [69, 74, 0], [164, -1, 0], [16, 16, 0], 1),
            pair(13022, [74, 74, 0], [99, 99, 0], [4, 64, 0], 25),
            pair(19595, [74, 74, 0], [99, 99, 0], [32, 16, 0], 25),
            pair(11189, [108, 4, 0], [14, 9, 0], [8, 0, 0], 1),
            pair(28332, [108, 4, 0], [29, 19, 0], [8, 0, 0], 1),
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effects = |id| {
            rows.effects
                .iter()
                .filter(move |e| e.spell_id == id)
                .map(|e| (e.kind, e.base_points, e.p0, e.p0_kind))
                .collect::<Vec<_>>()
        };
        for (id, mask) in [(543, 4), (6143, 16)] {
            assert_eq!(
                effects(id),
                [
                    (A_ABSORB, 165, mask, P_SCHOOL_MASK),
                    (A_REFLECT_SCHOOL, 0, mask, P_SCHOOL_MASK)
                ]
            );
        }
        for (id, masks) in [(13022, [4, 64]), (19595, [32, 16])] {
            assert_eq!(
                effects(id),
                masks.map(|mask| (A_REFLECT_SCHOOL, 100, mask, P_SCHOOL_MASK))
            );
        }
        let check_talent = |row: &GameSpellEffect, amount, mask| {
            assert_eq!(
                (row.kind, row.base_points, row.p0, row.p0_kind, row.p1),
                (
                    A_SPELLMOD_FLAT,
                    amount,
                    SPELLMOD_OP_RESIST_MISS_CHANCE,
                    P_SPELLMOD_OP,
                    mask
                )
            );
        };
        for (id, amount) in [(11094, 10), (13043, 20)] {
            check_talent(
                &equip_review_effect(id, 4, amount - 1, 0, (6, 1, 0)),
                amount,
                8,
            );
        }
        for (id, amount) in [(11189, 10), (28332, 20)] {
            let talent = rows
                .effects
                .iter()
                .find(|e| e.spell_id == id && e.effect_index == 1)
                .unwrap();
            check_talent(talent, amount, 0x100);
        }
    }

    #[test]
    fn blessing_of_sacrifice_keeps_the_per_hit_amount_and_school_mask() {
        let row = equip_review_effect(6940, 153, 44, 0x7F, (6, 21, 0));
        assert_eq!(
            (row.kind, row.p0, row.p0_kind, row.base_points),
            (A_SPLIT_DAMAGE_FLAT, 0x7F, P_SCHOOL_MASK, 45)
        );
    }

    #[test]
    fn school_power_cost_auras_import_with_their_school_mask() {
        // Insight 18820 (aura 73) and Lucifron's Curse 19703 (aura 72).
        for (spell, aura, raw_points, misc, kind, amount) in [
            (18820, 73, -501, 0x7E, A_MOD_POWER_COST_FLAT, -500),
            (19703, 72, 99, 0x7F, A_MOD_POWER_COST_PCT, 100),
        ] {
            let row = equip_review_effect(spell, aura, raw_points, misc, (6, 1, 0));
            assert_eq!(
                (row.kind, row.p0, row.p0_kind, row.base_points),
                (kind, misc as i32, P_SCHOOL_MASK, amount)
            );
        }
    }

    #[test]
    fn creature_damage_auras_keep_the_full_target_mask_and_source_type() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 1,
            effect: [6, 6, 0],
            effect_aura: [59, 168, 0],
            effect_misc_value: [0x201, 0x100, 0],
            implicit_target_a: [1, 1, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effects: Vec<_> = rows.effects.iter().map(|e| (e.kind, e.p0, e.p1)).collect();
        assert_eq!(effects, [(A_FLAG, 0x201, 59), (A_FLAG, 0x100, 168)]);
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn every_imported_school_power_cost_aura_keeps_its_kind_and_school_mask() {
        let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let dbc = std::env::var("LYRACORE_TEST_DBC").unwrap();
        let source = crate::world_source::WorldSource::open(Path::new(&path)).unwrap();
        let (spells, _) = crate::vmangos_spell::read(&source).unwrap();
        let expected: Vec<(u32, u8, i32)> = spells
            .iter()
            .flat_map(|s| {
                (0..3).filter_map(move |i| {
                    let kind = match s.effect_aura[i] {
                        72 => A_MOD_POWER_COST_PCT,
                        73 => A_MOD_POWER_COST_FLAT,
                        _ => return None,
                    };
                    Some((s.id, kind, (s.effect_misc_value[i] & 0x7F) as i32))
                })
            })
            .collect();
        let (rows, _, _) = derive_spell_rows(
            &open_spell_tables(Path::new(&dbc), spells).unwrap(),
            &[],
            &[],
        )
        .unwrap();
        assert!(expected.iter().any(|(spell_id, ..)| *spell_id == 18820));
        for (spell_id, kind, mask) in expected {
            if rows
                .headers
                .iter()
                .all(|header| header.spell_id != spell_id)
            {
                continue;
            }
            assert!(
                rows.effects.iter().any(|effect| {
                    (effect.spell_id, effect.kind, effect.p0, effect.p0_kind)
                        == (spell_id, kind, mask, P_SCHOOL_MASK)
                }),
                "spell {spell_id}"
            );
        }
    }

    #[test]
    fn area_aura_effects_keep_their_school_damage_kinds() {
        // Sanctity Aura 20218 (35), Master Demonologist 23761 (119) and Soul Link 25228 (119).
        for effect in [27, 35, 119] {
            for (aura, kind) in [
                (13, A_MOD_DAMAGE_DONE_FLAT),
                (14, A_MOD_DAMAGE_TAKEN_FLAT),
                (71, A_MOD_SCHOOL_CRIT),
                (79, A_MOD_DAMAGE_DONE_PCT),
                (115, A_MOD_HEALING_TAKEN),
            ] {
                let row = equip_review_effect(20218, aura, 9, 2, (effect, 1, 0));
                assert_eq!((effect, aura, row.kind), (effect, aura, kind));
            }
        }
    }

    #[test]
    fn equip_party_auras_seed_the_wearer_and_resource_tracking_keeps_its_index() {
        for (spell, aura, misc) in [
            (7363, 29, 4),
            (28142, 57, 0),
            (28143, 13, 126),
            (28143, 135, 126),
            (28144, 135, 126),
            (28145, 85, 0),
        ] {
            assert!(equip_review_effect(spell, aura, 1, misc, (35, 1, 0)).equip_supported);
            assert!(!equip_review_effect(spell, aura, 1, misc, (35, 20, 0)).equip_supported);
        }
        let gems = equip_review_effect(4152, 45, 0, 7, (6, 1, 0));
        assert!(gems.equip_supported);
        assert_eq!((gems.kind, gems.p0, gems.p1), (A_FLAG, 7, 45));
        for invalid in [0, 33] {
            assert!(!equip_review_effect(4152, 45, 0, invalid, (6, 1, 0)).equip_supported);
        }
    }

    #[test]
    fn equip_relic_scripts_require_their_matching_family_and_mask() {
        for (id, script, family, mask, enabled) in [
            (27853, 4415, 7, 16, true),
            (27855, 3736, 11, 128, true),
            (28856, 3736, 11, 128, true),
            (23572, 3736, 11, 192, false),
            (27859, 4418, 11, 2_416_967_680, true),
            (28854, 4555, 7, 2, true),
            (28857, 4554, 11, 3, true),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id,
                effect: [6, 0, 0],
                effect_aura: [112, 0, 0],
                effect_misc_value: [script, 0, 0],
                implicit_target_a: [1, 0, 0],
                effect_item_type: [mask, 0, 0],
                family_name: family,
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = first_effect(&rows, id);
            assert_eq!(
                (e.kind, e.p0, e.p1, e.equip_supported),
                (A_FLAG, script as i32, 112, enabled)
            );
        }
    }

    #[test]
    fn equip_review_battle_shouts_area_target_stays_inert_on_equip() {
        assert!(!equip_review_effect(6673, 99, 14, 0, (6, 20, 0)).equip_supported);
    }

    #[test]
    fn area_aura_visibility_preserves_party_and_pet_effect_origins() {
        for (effect, aura, expected) in [
            (6, 137, 0),
            (35, 137, CAST_FLAG_AREA_AURA),
            (119, 137, CAST_FLAG_AREA_AURA | CAST_FLAG_PET_AREA_AURA),
            (35, 0, 0),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: 20598,
                attributes: SPELL_ATTR_PASSIVE,
                effect: [effect, 0, 0],
                effect_aura: [aura, 0, 0],
                effect_base_points: [4, 0, 0],
                effect_misc_value: [4, 0, 0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                rows.headers[0].cast_flags & (CAST_FLAG_AREA_AURA | CAST_FLAG_PET_AREA_AURA),
                expected
            );
        }
    }

    #[test]
    fn missile_crit_keeps_its_weapon_filter_on_equip() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 9132,
            attributes: 192,
            duration: 21,
            equipment: [2, 327692, 0],
            effect: [6, 0, 0],
            effect_aura: [52, 0, 0],
            effect_die_sides: [1, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.effects[0].kind, A_MOD_COMBAT);
        assert_eq!(rows.effects[0].p0, i32::from(COMBAT_CRIT));
        assert!(rows.effects[0].equip_supported);
        assert_eq!(rows.headers[0].equipped_item_subclass_mask, 327692);
    }

    #[test]
    fn shield_block_and_holy_shield_import_block_percentage_points() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                id: 2565,
                effect: [6, 0, 0],
                effect_aura: [51, 0, 0],
                effect_base_points: [74, 0, 0],
                effect_die_sides: [1, 0, 0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            },
            Spell {
                id: 20925,
                effect: [6, 6, 0],
                effect_aura: [43, 51, 0],
                effect_base_points: [64, 29, 0],
                effect_die_sides: [1, 1, 0],
                implicit_target_a: [1, 1, 0],
                ..Default::default()
            },
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(first_effect(&rows, 20925).kind, A_PROC_DAMAGE);
        for (spell, points) in [(2565, 75), (20925, 30)] {
            let block = rows
                .effects
                .iter()
                .find(|e| e.spell_id == spell && e.kind == A_MOD_COMBAT)
                .unwrap();
            assert_eq!(
                (block.p0, block.p0_kind, block.base_points),
                (i32::from(COMBAT_BLOCK), P_COMBAT_PERCENT, points)
            );
        }
    }

    #[test]
    fn equip_avoidance_bonuses_keep_percent_units_for_the_attack_table() {
        for (spell, aura, field) in [
            (13665, 47, COMBAT_PARRY),
            (13669, 49, COMBAT_DODGE),
            (13675, 51, COMBAT_BLOCK),
        ] {
            let e = equip_review_effect(spell, aura, 0, 0, (6, 1, 0));
            assert!(e.equip_supported);
            assert_eq!(
                (e.kind, e.p0, e.p0_kind, e.base_points),
                (A_MOD_COMBAT, i32::from(field), P_COMBAT_PERCENT, 1)
            );
        }
        assert!(!equip_aura_supported(47, 0, [2, 1, 0]));
    }

    #[test]
    fn spell_hit_and_school_penetration_keep_their_own_signed_units() {
        let hit = equip_review_effect(23727, 55, 0, 0, (6, 1, 0));
        let penetration = equip_review_effect(25717, 123, -301, 4, (6, 1, 0));
        assert!(hit.equip_supported && penetration.equip_supported);
        assert_eq!((hit.kind, hit.p1, hit.base_points), (A_FLAG, 55, 1));
        assert_eq!(
            (
                penetration.kind,
                penetration.p0,
                penetration.p1,
                penetration.base_points
            ),
            (A_FLAG, 4, 123, -300)
        );
        assert!(!equip_aura_supported(123, 128, [u32::MAX, 0, 0]));
    }

    #[test]
    fn undead_slaying_set_keeps_separate_melee_and_ranged_masks() {
        for aura in [102, 131] {
            let effect = equip_review_effect(20606, aura, 14, 32, (6, 1, 0));
            assert!(effect.equip_supported);
            assert_eq!(
                (effect.kind, effect.p0, effect.p1),
                (A_FLAG, 32, aura as i32)
            );
        }
    }

    #[test]
    fn periodic_equipment_keeps_damage_healing_and_mana_drain_on_the_clock() {
        for (id, aura, kind, p1) in [
            (19307, 3, A_PERIODIC_DAMAGE, 0),
            (5707, 8, A_PERIODIC_HEAL, 0),
            (19307, 64, A_PERIODIC_ENERGIZE, -101),
            (28347, 89, A_PERIODIC_DAMAGE, -1),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id,
                effect: [6, 0, 0],
                effect_aura: [aura, 0, 0],
                effect_amplitude: [2000, 0, 0],
                effect_multiple_values: [1.0, 0.0, 0.0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = first_effect(&rows, id);
            assert!(e.equip_supported);
            assert_eq!((e.kind, e.p1, e.period_ms), (kind, p1, 2000));
        }
    }

    #[test]
    fn equip_keeps_entryless_transforms_and_every_modifier_below_max_spellmod() {
        assert!(equip_review_effect(16739, 56, 0, 0, (6, 1, 0)).equip_supported);
        assert!(equip_review_effect(900001, 56, 0, 0, (6, 1, 0)).equip_supported);
        let mut dbc = fixture_tables();
        for op in 0..=29 {
            for mask in [0, 1u64 << 42] {
                dbc.spells = vec![Spell {
                    id: 900001,
                    family_name: 3,
                    effect: [6, 0, 0],
                    effect_aura: [107, 0, 0],
                    effect_item_type: [mask, 0, 0],
                    effect_misc_value: [op, 0, 0],
                    implicit_target_a: [1, 0, 0],
                    ..Default::default()
                }];
                let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
                let effect = first_effect(&rows, 900001);
                assert_eq!(effect.equip_supported, op < 29, "op {op}");
                assert_eq!(effect.modifier_mask_high, (mask >> 32) as u32);
            }
        }
    }

    #[test]
    fn equip_retains_unresolved_triggers_and_maskless_modifiers() {
        let mut dbc = fixture_tables();
        for (aura, child, op, mask, accepted) in [
            (42, 42, 0, 0, true),
            (42, 0, 0, 0, true),
            (109, 0, 0, 0, true),
            (23, 0, 0, 0, true),
            (107, 0, 11, 1_u64 << 40, true),
            (108, 0, 9, 0, true),
            (108, 0, 2, 1, true),
            (108, 0, 29, 1, false),
            (107, 0, 1, 64, true),
            (107, 0, 3, 512, true),
            (107, 0, 8, 32768, true),
            (107, 0, 12, 2048, true),
        ] {
            dbc.spells = vec![Spell {
                id: 900001,
                family_name: 3,
                effect: [6, 0, 0],
                effect_aura: [aura, 0, 0],
                effect_item_type: [mask, 0, 0],
                effect_misc_value: [op, 0, 0],
                effect_trigger_spell: [child, 0, 0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let effect = first_effect(&rows, 900001);
            assert_eq!(effect.equip_supported, accepted, "aura {aura}, op {op}");
            if aura == 23 {
                assert_eq!(
                    (effect.kind, effect.period_ms, effect.trigger_spell),
                    (A_PERIODIC_SELF_TRIGGER, 100, 0)
                );
            }
        }
    }

    #[test]
    fn set_target_triggers_preserve_the_full_family_mask_and_child() {
        let mut dbc = fixture_tables();
        for id in [17768, 22010, 23591, 28787, 28814, 28821, 28831] {
            dbc.spells = vec![Spell {
                id,
                effect: [6, 0, 0],
                family_name: 3,
                effect_aura: [109, 0, 0],
                effect_item_type: [0x8000_0000_8000_0001, 0, 0],
                effect_trigger_spell: [42, 0, 0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = first_effect(&rows, id);
            assert!(e.equip_supported);
            assert_eq!((e.kind, e.p1, e.trigger_spell), (A_FLAG, 109, 42));
            assert_eq!(
                (e.modifier_mask_high, e.p0 as u32),
                (0x8000_0000, 0x8000_0001)
            );
        }
    }

    #[test]
    fn set_periodic_triggers_remain_holders_with_their_child_and_cadence() {
        for id in [21741, 21922, 21926, 21928, 26176, 28756] {
            for (period, expected) in [(3000, 3000), (0, 100)] {
                let mut dbc = fixture_tables();
                dbc.spells = vec![Spell {
                    id,
                    attributes: 192,
                    duration: 21,
                    effect: [6, 0, 0],
                    effect_aura: [23, 0, 0],
                    effect_amplitude: [period, 0, 0],
                    effect_trigger_spell: [42, 0, 0],
                    implicit_target_a: [1, 0, 0],
                    ..Default::default()
                }];
                let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
                let e = first_effect(&rows, id);
                assert_eq!(
                    (e.kind, e.period_ms, e.trigger_spell),
                    (A_PERIODIC_SELF_TRIGGER, expected, 42)
                );
                assert!(e.equip_supported);
            }
        }
    }

    #[test]
    fn equip_review_unholy_aura_grants_ordinary_run_speed() {
        assert!(equip_review_effect(17625, 31, 7, 0, (6, 1, 0)).equip_supported);
    }

    #[test]
    fn equip_review_18052_preserves_flat_school_damage() {
        assert_eq!(
            equip_review_effect(18052, 13, 33, 126, (6, 1, 0)).kind,
            A_MOD_DAMAGE_DONE_FLAT
        );
    }

    #[test]
    fn equip_review_9329_ranged_attack_power_has_its_own_field() {
        let melee = equip_review_effect(9329, 99, 15, 0, (6, 1, 0));
        let ranged = equip_review_effect(9329, 124, 15, 0, (6, 1, 0));
        assert_eq!((melee.base_points, melee.p0), (16, 0));
        assert_eq!((ranged.base_points, ranged.p0), (16, 11));
    }

    #[test]
    fn equip_review_7598_and_15464_keep_percentage_units_until_the_aura_roll() {
        for (spell, aura, raw, points) in [(7598, 52, 1, 2), (15464, 54, 0, 1)] {
            let effect = equip_review_effect(spell, aura, raw, 0, (6, 1, 0));
            assert_eq!((effect.base_points, effect.p0_kind), (points, 17));
        }
    }

    #[test]
    fn equip_review_21142_damage_shields_reflect_instead_of_absorbing() {
        assert_eq!(
            equip_review_effect(21142, 15, 4, 0, (6, 1, 0)).kind,
            A_DAMAGE_SHIELD
        );
    }

    #[test]
    fn equip_review_7678_healing_does_not_increase_spell_damage() {
        let effect = equip_review_effect(7678, 135, 8, 126, (6, 1, 0));
        assert_eq!(
            (effect.kind, effect.base_points, effect.p0, effect.p0_kind),
            (0xb8, 9, 126, P_SCHOOL_MASK)
        );
    }

    #[test]
    fn drink_contributes_mana_per_five_to_the_two_second_consumer() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 430,
            name: "Drink".into(),
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [AuraMod::ModPowerRegen as u32, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let drink = first_effect(&rows, 430);
        assert_eq!(
            (drink.kind, drink.period_ms, drink.p0, drink.p0_kind),
            (A_MOD_POWER_REGEN, 0, 0, P_POWER_TYPE)
        );
    }

    #[test]
    fn anger_management_restores_three_fifths_of_its_rage_every_three_seconds() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 12296,
            name: "Anger Management".into(),
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [AuraMod::ModPowerRegen as u32, 0, 0],
            effect_base_points: [14, 0, 0],
            effect_die_sides: [1, 0, 0],
            effect_misc_value: [1, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let rage = first_effect(&rows, 12296);
        assert_eq!(rage.p1, AuraMod::ModPowerRegen as i32);
        assert_eq!(
            (
                rage.kind,
                rage.base_points,
                rage.period_ms,
                rage.p0,
                rage.p0_kind
            ),
            (A_PERIODIC_ENERGIZE, 9, 3000, 1, P_POWER_TYPE)
        );
    }

    #[test]
    fn a_bandage_follows_up_with_recently_bandaged_and_has_no_synthetic_trigger() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 746,
            name: "First Aid".into(),
            mechanic: 16,
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [AuraMod::PeriodicHeal as u32, 0, 0],
            implicit_target_a: [21, 0, 0],
            follow_up_spell: Some(11196),
            ..Default::default()
        }];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.follow_ups, [(746, 11196)]);
        assert_eq!(
            rows.effects
                .iter()
                .filter(|effect| effect.spell_id == 746)
                .map(|effect| effect.kind)
                .collect::<Vec<_>>(),
            [A_PERIODIC_HEAL]
        );
    }

    #[test]
    fn each_holy_shock_rank_casts_its_heal_at_a_friend_and_its_damage_spell_at_a_foe() {
        let mut dbc = fixture_tables();
        let holy_shock = |id| Spell {
            id,
            name: "Holy Shock".into(),
            family_name: 10,
            effect: [3, 0, 0],
            implicit_target_a: [25, 0, 0],
            ..Default::default()
        };
        dbc.spells = vec![holy_shock(20473), holy_shock(20929), holy_shock(20930)];

        let (rows, coverage, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert!(coverage.unmapped_effect.is_empty());
        for (spell_id, friend, foe) in [
            (20473, 25914, 25912),
            (20929, 25913, 25911),
            (20930, 25903, 25902),
        ] {
            let effect = first_effect(&rows, spell_id);
            assert_eq!(
                (
                    effect.kind,
                    effect.target,
                    effect.trigger_spell,
                    effect.p0,
                    effect.p0_kind
                ),
                (E_CAST_FRIEND_OR_FOE, T_TARGET_ANY, friend, foe, P_SPELL_ID),
                "rank spell {spell_id}"
            );
        }
    }

    #[test]
    fn a_judgement_of_command_dummy_casts_its_damage_spell_which_carries_the_command_flag() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                id: 20425,
                name: "Judgement of Command".into(),
                family_name: 10,
                effect: [3, 0, 0],
                effect_base_points: [20466, 0, 0],
                effect_base_dice: [1, 0, 0],
                implicit_target_a: [6, 0, 0],
                data_script: Some(DataScript::CastsBasePointsSpell),
                ..Default::default()
            },
            Spell {
                id: 20467,
                name: "Judgement of Command".into(),
                school: 1,
                damage_class: 2,
                effect: [2, 0, 0],
                effect_base_points: [92, 0, 0],
                effect_die_sides: [9, 0, 0],
                effect_base_dice: [1, 0, 0],
                implicit_target_a: [6, 0, 0],
                data_script: Some(DataScript::JudgementOfCommandDamage),
                ..Default::default()
            },
        ];

        let (rows, coverage, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert!(coverage.unmapped_effect.is_empty());
        let dummy = first_effect(&rows, 20425);
        assert_eq!(
            (dummy.kind, dummy.target, dummy.trigger_spell),
            (E_TRIGGER, T_TARGET_ENEMY, 20467)
        );
        let flags = |spell_id| {
            rows.headers
                .iter()
                .find(|header| header.spell_id == spell_id)
                .unwrap()
                .cast_flags
                & CAST_FLAG_JUDGEMENT_OF_COMMAND
        };
        assert_eq!(first_effect(&rows, 20467).kind, E_DAMAGE);
        assert_eq!(flags(20467), CAST_FLAG_JUDGEMENT_OF_COMMAND);
        assert_eq!(flags(20425), 0);
    }

    #[test]
    fn a_dummy_effect_of_another_spell_stays_scripted() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 20474,
            name: "Holy Shock".into(),
            effect: [3, 0, 0],
            implicit_target_a: [25, 0, 0],
            ..Default::default()
        }];

        let (rows, coverage, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(first_effect(&rows, 20474).kind, E_SCRIPTED);
        assert_eq!(coverage.unmapped_effect.get(&3), Some(&1));
    }

    #[test]
    fn source_dummy_holders_include_the_cloak_relics_and_party_disguises() {
        for id in [
            16372, 17619, 17670, 22683, 23701, 24748, 24782, 27539, 28847, 28849, 28851, 28853,
        ] {
            let origin = if matches!(id, 24748 | 24782) { 35 } else { 6 };
            let effect = equip_review_effect(id, 4, 0, 0, (origin, 1, 0));
            assert_eq!(
                (effect.kind, effect.equip_supported),
                (A_FLAG, true),
                "{id}"
            );
        }
    }

    #[test]
    fn twilight_accessories_grant_their_wind_stone_auras_on_equip() {
        for id in [24748, 24782] {
            let effect = equip_review_effect(id, AuraMod::Dummy as u32, 0, 0, (6, 1, 0));
            assert_eq!(effect.kind, A_FLAG);
            assert!(effect.equip_supported);
        }
    }

    #[test]
    fn twisting_nether_grants_its_dummy_aura_on_equip() {
        let dummy = AuraMod::Dummy as u32;
        let effect = equip_review_effect(23701, dummy, 0, 0, (6, 1, 0));
        assert_eq!(effect.kind, A_FLAG);
        assert!(effect.equip_supported);
        assert!(!equip_review_effect(999998, dummy, 0, 0, (6, 1, 0)).equip_supported);
    }

    #[test]
    fn every_soulstone_aura_rank_names_its_self_resurrect_spell() {
        let mut dbc = fixture_tables();
        dbc.spells = SOULSTONE_RANKS
            .iter()
            .map(|&(aura, ..)| soulstone_aura(aura))
            .chain([soulstone_aura(999_998)])
            .collect();

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for (aura, option, ..) in SOULSTONE_RANKS {
            let effect = first_effect(&rows, aura);
            assert_eq!(
                (effect.kind, effect.p0, effect.p0_kind),
                (A_SELF_RESURRECT, option as i32, P_SPELL_ID),
                "aura rank {aura}"
            );
        }
        let unknown = first_effect(&rows, 999_998);
        assert_eq!((unknown.kind, unknown.p0), (A_SELF_RESURRECT, 0));
    }

    #[test]
    fn only_resurrect_new_keeps_flat_mana_even_when_zero() {
        let mut dbc = fixture_tables();
        dbc.spells = [(900001, 18, 60), (900002, 113, 60), (900003, 113, 0)]
            .into_iter()
            .map(|(id, effect, mana)| Spell {
                id,
                name: "Resurrection".into(),
                effect: [effect, 0, 0],
                effect_base_points: [39, 0, 0],
                effect_misc_value: [mana, 0, 0],
                ..Default::default()
            })
            .collect();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for (id, mana, tag) in [
            (900001, 0, P_NONE),
            (900002, 60, P_FLAT_MANA),
            (900003, 0, P_FLAT_MANA),
        ] {
            let effect = first_effect(&rows, id);
            assert_eq!(
                (effect.kind, effect.base_points, effect.p0, effect.p0_kind),
                (E_RESURRECT, 40, mana, tag)
            );
        }
    }

    #[test]
    fn self_resurrect_effects_keep_the_vanilla_sign_rule() {
        let mut dbc = fixture_tables();
        dbc.spells = SOULSTONE_RANKS
            .iter()
            .map(|&(_, option, raw_base, mana)| self_resurrect_spell(option, raw_base, mana))
            .chain([self_resurrect_spell(21169, 19, 0)])
            .collect();

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let expected = [
            (3026, -400, 700),
            (20758, -750, 1200),
            (20759, -1100, 1700),
            (20760, -1600, 2200),
            (20761, -2200, 2800),
            (21169, 20, 0),
        ];
        for (spell_id, base_points, mana) in expected {
            let effect = first_effect(&rows, spell_id);
            assert_eq!(
                (
                    effect.kind,
                    effect.base_points,
                    effect.p0,
                    effect.p0_kind,
                    effect.target
                ),
                (E_SELF_RESURRECT, base_points, mana, P_FLAT_MANA, T_SELF),
                "spell {spell_id}"
            );
        }
    }

    #[test]
    fn ranged_auto_repeat_flagged_by_dbc_bit_or_name() {
        let named = spell_overrides::named;
        assert!(is_ranged_auto_repeat(
            ATTR_EX2_AUTOREPEAT,
            named("Whatever")
        ));
        assert!(is_ranged_auto_repeat(0, named("Auto Shot")));
        assert!(is_ranged_auto_repeat(0, named("Shoot")));
        assert!(!is_ranged_auto_repeat(0, named("Fireball")));
        assert!(!is_ranged_auto_repeat(0x1, named("Frostbolt")));
    }

    fn melee_ability(id: u32, name: &str, attributes: u32, effect: [i32; 3]) -> Spell {
        Spell {
            id,
            name: name.into(),
            attributes,
            effect,
            effect_aura: effect.map(|id| {
                if id == EFFECT_APPLY_AURA {
                    AuraMod::ModStun as u32
                } else {
                    0
                }
            }),
            implicit_target_a: [6, 6, 0],
            ..Default::default()
        }
    }

    #[test]
    fn the_on_next_swing_attribute_queues_every_weapon_strike() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            melee_ability(78, "Heroic Strike", 0x0005_0014, [17, 0, 0]),
            melee_ability(2973, "Raptor Strike", 0x0005_0404, [58, 0, 0]),
            melee_ability(6807, "Maul", 0x0000_0414, [58, 0, 0]),
            melee_ability(20666, "Cleave", 0x0004_0014, [58, 98, 0]),
            melee_ability(14112, "Flaying Vine", 0x0004_0410, [58, 0, 0]),
            melee_ability(3242, "Ravage", 0x0000_0014, [58, 6, 0]),
            melee_ability(678, "zzOLDHoly Strike", 0x0000_0404, [2, 0, 0]),
            Spell {
                school: 1,
                ..melee_ability(13953, "Holy Strike", 0x0005_0404, [58, 0, 0])
            },
            melee_ability(1752, "Sinister Strike", 0x0005_0010, [17, 0, 0]),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let kind = |id| first_effect(&rows, id).kind;
        for queued in [78, 2973, 6807, 20666, 14112] {
            assert_eq!(kind(queued), E_NEXT_SWING, "spell {queued}");
            assert_eq!(first_effect(&rows, queued).target, T_TARGET_ENEMY);
        }
        assert_eq!(
            kind(3242),
            E_WEAPON_STRIKE,
            "a strike with a live aura stays instant"
        );
        assert_eq!(kind(678), E_DAMAGE, "school damage is not a weapon swing");
        assert_eq!(
            kind(13953),
            E_WEAPON_STRIKE,
            "a holy weapon strike is not a physical swing"
        );
        assert_eq!(kind(1752), E_WEAPON_STRIKE, "no on-next-swing attribute");
    }

    #[test]
    fn every_weapon_effect_of_an_instant_spell_folds_into_one_strike() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            melee_ability(17364, "Stormstrike", 0x0005_0010, [58, 0, 0]),
            Spell {
                effect_base_points: [9, 149, 0],
                effect_die_sides: [1, 1, 1],
                ..melee_ability(53, "Backstab", 0x0005_0010, [121, 31, 80])
            },
            Spell {
                effect_base_points: [149, 0, 0],
                effect_die_sides: [1, 0, 0],
                ..melee_ability(14251, "Riposte", 0x0005_0010, [31, 6, 0])
            },
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let strikes = |id| {
            rows.effects
                .iter()
                .filter(|effect| effect.spell_id == id && effect.kind == E_WEAPON_STRIKE)
                .map(|effect| {
                    (
                        effect.effect_index,
                        effect.base_points,
                        effect.die_sides,
                        effect.p0,
                        effect.p1,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(strikes(17364)[0].1, 0);
        assert_eq!(strikes(53), [(1, 10, 1, 150, 3)]);
        assert!(rows
            .effects
            .iter()
            .any(|effect| effect.spell_id == 53 && effect.kind == E_ADD_COMBO));
        assert_eq!(strikes(14251), [(0, 0, 0, 150, 2)]);
    }

    #[test]
    fn a_ranged_slot_spell_casts_for_half_a_second_more_unless_it_repeats() {
        let mut dbc = fixture_tables();
        dbc.cast_times = authored_table(
            4,
            &[
                &[1, 0, 0, 0],
                &[18, (-1_000_000i32) as u32, 0, (-1_000_000i32) as u32],
            ],
        );
        dbc.spells = vec![
            // SpellEntry::GetCastTime floors row 18 at its minimum before adding 500 ms.
            Spell {
                id: 13554,
                name: "Serpent Sting".into(),
                casting_time_index: 18,
                attributes: 65538,
                attributes_ex2: 131072,
                effect: [6, 0, 0],
                effect_aura: [3, 0, 0],
                implicit_target_a: [6, 0, 0],
                ..Default::default()
            },
            Spell {
                casting_time_index: 1,
                ..melee_ability(2764, "Throw", 0x0041_0012, [58, 0, 0])
            },
            Spell {
                casting_time_index: 1,
                attributes_ex2: ATTR_EX2_AUTOREPEAT,
                ..melee_ability(75, "Auto Shot", 0x0005_0012, [58, 0, 0])
            },
            Spell {
                casting_time_index: 1,
                ..melee_ability(1752, "Sinister Strike", 0x0005_0010, [121, 0, 0])
            },
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let cast_ms = |id| {
            rows.headers
                .iter()
                .find(|header| header.spell_id == id)
                .unwrap()
                .cast_time_ms
        };
        assert_eq!(cast_ms(13554), 0);
        assert_eq!((cast_ms(2764), cast_ms(75), cast_ms(1752)), (500, 0, 0));
    }

    #[test]
    fn kick_interrupt_effect_maps_to_e_interrupt() {
        assert_eq!(instant_effect_to_kind(68), E_INTERRUPT);
        assert_eq!(instant_effect_to_kind(2), E_DAMAGE);
        assert_eq!(
            correct_script_effect_kind("Kick", E_INTERRUPT, AuraMod::default()),
            E_INTERRUPT
        );
    }

    #[test]
    fn summon_effect_maps_to_e_summon_pet_with_creature_entry_in_p0() {
        assert_eq!(instant_effect_to_kind(56), E_SUMMON_PET);
        assert_eq!(resolve_instant_params(E_SUMMON_PET, 416, 0), (416, P_ENTRY));
        assert_eq!(
            correct_script_effect_kind("Summon Imp", E_SUMMON_PET, AuraMod::default()),
            E_SUMMON_PET
        );
    }

    #[test]
    fn an_open_lock_effect_keeps_its_lock_type_in_p0() {
        assert_eq!(resolve_instant_params(E_OPEN_LOCK, 1, 0), (1, P_RAW));
    }

    #[test]
    fn tame_creature_effect_maps_to_enemy_target_without_params() {
        assert_eq!(instant_effect_to_kind(55), E_TAME_CREATURE);
        assert_eq!(
            resolve_instant_params(E_TAME_CREATURE, 123, 456),
            (0, P_NONE)
        );
    }

    #[test]
    fn distract_maps_natively_to_an_enemy_area_effect_that_keeps_stealth() {
        assert_eq!(instant_effect_to_kind(69), E_DISTRACT);
        assert_eq!(kind_name(E_DISTRACT), "E_DISTRACT");
        assert_eq!(
            resolve_target(unit_selection_from_pair(16, 0), true),
            T_AREA_ENEMY
        );
        assert_eq!(resolve_instant_params(E_DISTRACT, 0, 0), (0, P_NONE));
    }

    #[test]
    fn skin_player_corpse_keeps_the_insignia_dispatch_marker() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 22027,
            effect: [116, 0, 0],
            implicit_target_a: [25, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = first_effect(&rows, 22027);
        assert_eq!(
            (effect.kind, effect.p1, effect.target),
            (E_SCRIPTED, 116, T_SELF)
        );
    }

    #[test]
    fn only_script_effects_carry_the_spell_script_dispatch_marker() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 5784,
            effect: [3, 77, 0],
            implicit_target_a: [1, 1, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!((rows.effects[0].kind, rows.effects[0].p1), (E_SCRIPTED, 0));
        assert_eq!((rows.effects[1].kind, rows.effects[1].p1), (E_SCRIPTED, 77));
    }

    #[test]
    fn opening_timers_and_lock_variants_survive_import() {
        let mut dbc = fixture_tables();
        dbc.cast_times = authored_table(4, &[&[6, 5000, 0, 5000], &[28, 3200, 0, 3200]]);
        for (id, index, effect, target, lock, ms) in [
            (22810, 6, 33, 23, 13, 5000),
            (8517, 6, 59, 23, 0, 5000),
            (1804, 6, 33, 26, 1, 5000),
            (2366, 6, 33, 23, 2, 5000),
            (2575, 28, 33, 23, 3, 3200),
        ] {
            dbc.spells = vec![Spell {
                id,
                name: "Opening".into(),
                casting_time_index: index,
                interrupt_flags: 31,
                effect: [effect, 0, 0],
                implicit_target_a: [target, 0, 0],
                effect_misc_value: [lock, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = &rows.effects[0];
            assert_eq!(
                (
                    rows.headers[0].cast_time_ms,
                    rows.headers[0].interrupt_flags
                ),
                (ms, 31)
            );
            assert_eq!(
                (e.kind, e.p0, e.p1),
                (E_OPEN_LOCK, lock as i32, if effect == 59 { 59 } else { 0 })
            );
            assert_eq!(
                e.target,
                if target == 26 {
                    T_SCRIPTED
                } else {
                    T_GAMEOBJECT
                }
            );
        }
    }

    #[test]
    fn all_skinning_ranks_keep_their_cast_time_interrupts_and_corpse_target() {
        let mut dbc = fixture_tables();
        dbc.cast_times = authored_table(
            4,
            &[
                &[5, 3000, 0, 3000],
                &[20, 2000, 0, 2000],
                &[14, 1500, 0, 1500],
            ],
        );
        for (id, index, ms) in [
            (8613, 5, 3000),
            (8617, 20, 2000),
            (8618, 14, 1500),
            (10768, 14, 1500),
        ] {
            dbc.spells = vec![Spell {
                id,
                name: "Skinning".into(),
                casting_time_index: index,
                targets: 1026,
                interrupt_flags: 31,
                effect: [95, 0, 0],
                implicit_target_a: [25, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = &rows.effects[0];
            assert_eq!((e.kind, e.p1, e.target), (E_SCRIPTED, 95, T_TARGET_ANY));
            assert_eq!(
                (
                    rows.headers[0].cast_time_ms,
                    rows.headers[0].interrupt_flags
                ),
                (ms, 31)
            );
        }
    }

    #[test]
    fn home_bind_teleports_keep_the_cast_time_and_recall_once() {
        let mut dbc = fixture_tables();
        dbc.cast_times = authored_table(4, &[&[1, 10_000, 0, 10_000]]);
        dbc.spells = vec![Spell {
            id: 8690,
            name: "Hearthstone".into(),
            casting_time_index: 1,
            recovery_time: 3_600_000,
            effect: [5, 77, 0],
            implicit_target_a: [9, 1, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.headers[0].cast_time_ms, 10_000);
        assert_eq!(rows.headers[0].cooldown_ms, 3_600_000);
        assert_eq!(rows.effects[0].kind, E_RECALL_HOME);
        assert_eq!(rows.effects[0].target, T_SELF);
        assert_eq!(rows.effects[1].kind, E_SCRIPTED);

        dbc.spells[0].implicit_target_a[0] = 17;
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.effects[0].kind, E_SCRIPTED);
    }

    #[test]
    fn a_teleport_to_a_database_location_imports_as_teleport_units() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 3561,
            name: "Teleport: Stormwind".into(),
            effect: [5, 0, 0],
            implicit_target_a: [1, 0, 0],
            implicit_target_b: [17, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        assert_eq!(rows.effects[0].kind, E_TELEPORT_UNITS);
        assert_eq!(rows.effects[0].target, T_SELF);
    }

    #[test]
    fn cast_time_rows_preserve_the_signed_rank_step_and_floor() {
        let mut dbc = fixture_tables();
        dbc.cast_times = authored_table(4, &[&[33, 5125, (-125i32) as u32, 3000]]);
        dbc.spells = vec![Spell {
            id: 3947,
            casting_time_index: 33,
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let spell = &rows.headers[0];
        assert_eq!(
            (
                spell.cast_time_ms,
                spell.cast_time_per_level_ms,
                spell.min_cast_time_ms
            ),
            (5125, -125, 3000)
        );
    }

    #[test]
    fn transmitted_objects_keep_the_placement_mode_even_when_the_unit_is_self() {
        for (a, b, mode) in [(32, 0, 32), (22, 47, 47), (18, 0, 18), (46, 0, 46)] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: 818,
                effect: [50, 0, 0],
                effect_misc_value: [29784, 0, 0],
                implicit_target_a: [a, 0, 0],
                implicit_target_b: [b, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.area_modes, [(818, 0, mode)]);
            assert_eq!(rows.effects[0].kind, E_SUMMON_OBJECT);
        }
    }

    #[test]
    fn world_casts_keep_the_destination_separate_from_the_unit_target() {
        for (id, effect, a, b, target) in [
            (15734, 43, 6, 47, T_TARGET_ENEMY),
            (25371, 5, 6, 48, T_TARGET_ENEMY),
            (29207, 29, 1, 47, T_SELF),
            (17731, 86, 18, 52, T_SELF),
        ] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id,
                effect: [effect, 0, 0],
                implicit_target_a: [a, 0, 0],
                implicit_target_b: [b, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.area_modes, [(id, 0, b as u8)]);
            let row = &rows.effects[0];
            assert_eq!((row.kind, row.p1, row.target), (E_SCRIPTED, effect, target));
        }
    }

    #[test]
    fn database_teleports_with_script_area_targets_select_the_area() {
        for mode in [7, 8] {
            let mut dbc = fixture_tables();
            dbc.spells = vec![Spell {
                id: 1,
                effect: [5, 0, 0],
                implicit_target_a: [17, 0, 0],
                implicit_target_b: [mode, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(rows.area_modes, [(1, 0, mode as u8)]);
            assert_eq!(rows.effects[0].kind, E_TELEPORT_UNITS);
            assert_eq!(rows.effects[0].target, T_AREA_NOT_HOSTILE);
        }
    }

    #[test]
    fn global_cooldown_is_the_spells_start_recovery_time() {
        let mut dbc = fixture_tables();
        let spell = |id, attributes, start_recovery_time| Spell {
            id,
            attributes,
            start_recovery_time,
            effect: [6, 0, 0],
            ..Default::default()
        };
        dbc.spells = vec![
            spell(2457, 0x0902_0010, 0),
            spell(1752, 0x0004_ff10, 1000),
            spell(1459, 0x0001_0000, 1500),
            spell(27986, 0x40, 1500),
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let gcd_ms = |id| {
            rows.headers
                .iter()
                .find(|header| header.spell_id == id)
                .unwrap()
                .gcd_ms
        };
        assert_eq!(
            [gcd_ms(2457), gcd_ms(1752), gcd_ms(1459), gcd_ms(27986)],
            [0, 1000, 1500, 1500]
        );
    }

    #[test]
    fn feed_pet_effect_maps_without_a_spell_id_branch() {
        assert_eq!(instant_effect_to_kind(101), E_FEED_PET);
        assert_eq!(resolve_instant_params(E_FEED_PET, 123, 456), (0, P_NONE));
    }

    #[test]
    fn heal_max_health_effect_split_out_of_e_heal() {
        assert_eq!(instant_effect_to_kind(67), E_HEAL_MAX_HEALTH);
        assert_eq!(instant_effect_to_kind(10), E_HEAL);
        assert_eq!(
            correct_script_effect_kind("Lay on Hands", E_HEAL_MAX_HEALTH, AuraMod::default()),
            E_HEAL_MAX_HEALTH
        );
    }

    #[test]
    fn proc_auras_map_natively_no_name_involved() {
        assert_eq!(aura_mod_to_kind(AuraMod::ProcTriggerSpell), A_PROC_TRIGGER);
        assert_eq!(aura_mod_to_kind(AuraMod::ProcTriggerDamage), A_PROC_DAMAGE);
        assert_eq!(aura_mod_to_kind(AuraMod::PeriodicTriggerSpell), E_TRIGGER);
        assert_eq!(
            correct_script_effect_kind("Some Other Spell", A_PROC_TRIGGER, AuraMod::default()),
            A_PROC_TRIGGER
        );
        assert_eq!(
            correct_script_effect_kind("Some Other Spell", A_PROC_DAMAGE, AuraMod::default()),
            A_PROC_DAMAGE
        );
    }

    #[test]
    fn proc_damage_school_p0_reads_the_header_school_not_a_misc_value() {
        assert_eq!(
            proc_damage_school_p0(A_PROC_DAMAGE, 0, P_NONE, 0x10),
            (0x10, P_SCHOOL_MASK)
        );
        assert_eq!(
            proc_damage_school_p0(A_MOD_RESISTANCE, 5, P_SCHOOL_MASK, 0x10),
            (5, P_SCHOOL_MASK)
        );
    }

    #[test]
    fn proc_header_fields_preserve_masks_and_bound_byte_columns() {
        assert_eq!(proc_header_fields(40, 100, 0), (40, 100, 0));
        assert_eq!(proc_header_fields(139944, 100, 3), (139944, 100, 3));
        assert_eq!(proc_header_fields(1, 999, 999), (1, 255, 255));
        assert_eq!(proc_header_fields(1, 0, 0), (1, 0, 0));
    }

    #[test]
    fn instant_effects_map_to_real_kinds() {
        assert_eq!(instant_effect_to_kind(2), E_DAMAGE);
        assert_eq!(instant_effect_to_kind(17), E_WEAPON_STRIKE);
        assert_eq!(instant_effect_to_kind(58), E_WEAPON_STRIKE);
        assert_eq!(instant_effect_to_kind(121), E_WEAPON_STRIKE);
        assert_eq!(instant_effect_to_kind(10), E_HEAL);
        assert_eq!(instant_effect_to_kind(67), E_HEAL_MAX_HEALTH);
        assert_eq!(instant_effect_to_kind(30), E_ENERGIZE);
        assert_eq!(instant_effect_to_kind(38), E_DISPEL);
        assert_eq!(instant_effect_to_kind(64), E_TRIGGER);
        assert_eq!(instant_effect_to_kind(63), E_THREAT);
        // vmangos SpellEffects.cpp runs EffectUnused for SPELL_EFFECT_THREAT_ALL (91).
        assert_eq!(instant_effect_to_kind(91), E_SCRIPTED);
        assert_eq!(instant_effect_to_kind(24), E_CREATE_ITEM);
        assert_eq!(instant_effect_to_kind(62), E_POWER_BURN);
        assert_eq!(instant_effect_to_kind(33), E_OPEN_LOCK);
        assert_eq!(instant_effect_to_kind(59), E_OPEN_LOCK);
        assert_eq!(instant_effect_to_kind(36), E_LEARN_SPELL);
        assert_eq!(instant_effect_to_kind(16), E_QUEST_COMPLETE);
    }

    #[test]
    fn taunt_combo_resurrect_and_extra_attack_effect_ids_map_to_their_kinds() {
        assert_eq!(instant_effect_to_kind(114), E_TAUNT);
        assert_eq!(instant_effect_to_kind(80), E_ADD_COMBO);
        assert_eq!(instant_effect_to_kind(18), E_RESURRECT);
        assert_eq!(instant_effect_to_kind(113), E_RESURRECT);
        assert_eq!(instant_effect_to_kind(3), E_SCRIPTED);
        assert_eq!(instant_effect_to_kind(115), E_SCRIPTED);
        assert_eq!(instant_effect_to_kind(19), E_ADD_EXTRA_ATTACKS);
        assert_eq!(instant_effect_to_kind(54), E_ENCHANT_ITEM_TEMPORARY);
        assert_eq!(instant_effect_to_kind(100), E_INEBRIATE);
        assert_eq!(instant_effect_to_kind(112), E_SCRIPTED);
        assert_eq!(instant_effect_to_kind(109), E_REVIVE_PET);
        assert_eq!(instant_effect_to_kind(102), E_DISMISS_PET);
    }

    #[test]
    fn a_profession_rank_spell_keeps_its_skill_line_and_step() {
        // Mining 2575: open lock, then Spell.dbc effect 118 for Mining at step 1.
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 2575,
            effect: [33, 118, 0],
            effect_base_points: [-1, 0, 0],
            effect_misc_value: [3, 186, 0],
            implicit_target_a: [23, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let skill: Vec<_> = rows
            .effects
            .iter()
            .filter(|e| e.kind == E_SKILL)
            .map(|e| (e.spell_id, e.effect_index, e.p0, e.p0_kind, e.base_points))
            .collect();
        assert_eq!(skill, [(2575, 1, 186, P_SKILL_LINE, 1)]);
    }

    #[test]
    fn honor_points_use_the_unit_target_and_the_spell_amount() {
        // Honor Points +25 has no implicit targets. Spell::SetTargetMap uses the unit target.
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 31415,
            effect: [45, 0, 0],
            effect_base_points: [24, 0, 0],
            effect_base_dice: [1, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!(
            (effect.kind, effect.target, effect.base_points),
            (E_ADD_HONOR, T_TARGET_ALLY, 25)
        );
    }

    #[test]
    fn reputation_effects_and_the_faction_gain_aura_keep_their_faction() {
        // Reputation - Booty Bay +500 28393 and Cenarion Favor 30754.
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            Spell {
                id: 28393,
                effect: [103, 103, 0],
                effect_base_points: [499, -501, 0],
                effect_misc_value: [21, 87, 0],
                targets: 0x100,
                ..Default::default()
            },
            Spell {
                id: 30754,
                effect: [6, 0, 0],
                effect_aura: [190, 0, 0],
                effect_base_points: [24, 0, 0],
                effect_misc_value: [609, 0, 0],
                implicit_target_a: [25, 0, 0],
                ..Default::default()
            },
        ];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effects: Vec<_> = rows
            .effects
            .iter()
            .map(|e| (e.spell_id, e.kind, e.target, e.p0, e.p0_kind, e.p1))
            .collect();
        assert_eq!(
            effects,
            [
                (28393, E_REPUTATION, T_TARGET_ALLY, 21, P_RAW, 0),
                (28393, E_REPUTATION, T_TARGET_ALLY, 87, P_RAW, 0),
                (30754, A_FLAG, T_TARGET_ALLY, 609, P_RAW, 190),
            ]
        );
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_reputation_spells_import_their_faction_and_points() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let sqlite = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let world = crate::world_source::WorldSource::open(Path::new(&sqlite)).unwrap();
        let (spells, _) = crate::vmangos_spell::read(&world).unwrap();
        let source = open_spell_tables(Path::new(&dir), spells).unwrap();
        let (rows, _, _) = derive_spell_rows(&source, &[28393, 30754], &[]).unwrap();
        let effects: Vec<_> = rows
            .effects
            .iter()
            .map(|e| (e.spell_id, e.kind, e.target, e.p0, e.base_points, e.p1))
            .collect();
        assert_eq!(
            effects,
            [
                (28393, E_REPUTATION, T_TARGET_ALLY, 21, 500, 0),
                (28393, E_REPUTATION, T_TARGET_ALLY, 87, -500, 0),
                (30754, A_FLAG, T_TARGET_ALLY, 609, 25, 190),
            ]
        );
    }

    #[test]
    fn heigan_mana_burn_reaches_twenty_eight_yards() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 29310,
            effect: [62, 0, 0],
            effect_radius: [20, 0, 0],
            implicit_target_a: [22, 0, 0],
            implicit_target_b: [15, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let burn = rows.effects.iter().find(|e| e.spell_id == 29310).unwrap();
        assert_eq!((burn.target, burn.radius_yd), (T_AREA_ENEMY, 28.0));
    }

    #[test]
    fn a_threat_effect_reaches_the_area_its_implicit_targets_name() {
        // Stoneclaw Totem Effect 5729 and Distracting Shot 20736 carry Spell.dbc effect 63.
        let spell = |id, target_a, target_b| Spell {
            id,
            effect: [63, 0, 0],
            effect_base_points: [21, 0, 0],
            implicit_target_a: [target_a, 0, 0],
            implicit_target_b: [target_b, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![spell(5729, 22, 15), spell(20736, 6, 0), spell(8913, 22, 7)];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = |id| {
            let effect = rows.effects.iter().find(|e| e.spell_id == id).unwrap();
            (effect.kind, effect.target)
        };
        assert_eq!(effect(5729), (E_THREAT, T_AREA_ENEMY));
        assert_eq!(effect(20736), (E_THREAT, T_TARGET_ENEMY));
        // The scripted target keeps the source-area mode. Runtime resolves
        // this mode before considering a nearby target (38).
        assert_eq!(effect(8913), (E_THREAT, T_SCRIPTED));
        assert!(rows.area_modes.contains(&(8913, 0, 7)));
    }

    #[test]
    fn periodic_power_burn_retains_the_power_pool_and_damage_multiplier() {
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            effect_multiple_values: [0.5, 0.0, 0.0],
            ..aura_spell(10001, "Burn", AuraMod::PowerBurnMana as u32, 0)
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = first_effect(&rows, 10001);
        assert_eq!(
            (effect.kind, effect.p0, effect.p1),
            (
                A_PERIODIC_ENERGIZE,
                0,
                lyracore_shared::spell::taxonomy::PERIODIC_POWER_BURN + 50
            )
        );
    }

    #[test]
    fn enigma_blizzard_keeps_the_override_without_granting_pushback_resistance() {
        // Spell::DelayedChannel reads only spell mod 9 and aura 149. The pinned
        // core has no handler for script 4235, despite the tooltip on 26127.
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 26127,
            effect: [6, 0, 0],
            effect_aura: [112, 0, 0],
            effect_misc_value: [4235, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = &rows.effects[0];
        assert_eq!((effect.kind, effect.p0, effect.p1), (A_FLAG, 4235, 112));
    }

    #[test]
    fn healing_percent_and_scorpid_scripts_keep_their_complete_source_parameters() {
        let mut dbc = fixture_tables();
        for (id, aura, misc) in [
            (9035, 118, 0),
            (19491, 112, 2388),
            (19493, 112, 2389),
            (19494, 112, 2390),
            (19572, 112, 4086),
            (19573, 112, 4087),
            (28716, 112, 4533),
            (28744, 112, 4537),
        ] {
            dbc.spells = vec![Spell {
                id,
                effect: [6, 0, 0],
                effect_aura: [aura, 0, 0],
                effect_misc_value: [misc, 0, 0],
                implicit_target_a: [1, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = &rows.effects[0];
            assert_eq!((e.kind, e.p0, e.p1), (A_FLAG, misc as i32, aura as i32));
        }
    }
    #[test]
    fn ascendance_excludes_area_targets_in_any_slot_but_only_first_slot_scripts() {
        let mut spell = Spell {
            effect: [2, 77, 0],
            implicit_target_a: [6, 0, 0],
            ..Default::default()
        };
        assert!(!excludes_ascendance(&spell));
        spell.implicit_target_b[2] = 56;
        assert!(excludes_ascendance(&spell));
        spell.implicit_target_b[2] = 0;
        spell.effect[0] = 77;
        assert!(excludes_ascendance(&spell));
    }
    #[test]
    fn scripted_pulls_keep_their_unit_targets_and_horizontal_speed() {
        let mut dbc = fixture_tables();
        for (id, misc, target, kind) in [
            (28337, 300, 25, T_TARGET_ANY),
            (28434, 400, 6, T_TARGET_ENEMY),
        ] {
            dbc.spells = vec![Spell {
                id,
                effect: [124, 0, 0],
                effect_misc_value: [misc, 0, 0],
                implicit_target_a: [target, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            let e = &rows.effects[0];
            assert_eq!((e.kind, e.target, e.p0), (E_KNOCK_BACK, kind, misc as i32));
        }
    }
    #[test]
    fn a_knock_back_keeps_its_horizontal_speed_and_its_area() {
        // War Stomp 45: Spell.dbc effect 98 with misc value 75 at implicit targets (22, 15).
        assert_eq!(instant_effect_to_kind(98), E_KNOCK_BACK);
        assert_eq!(kind_name(E_KNOCK_BACK), "E_KNOCK_BACK");
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 45,
            effect: [98, 0, 0],
            effect_base_points: [56, 0, 0],
            effect_misc_value: [75, 0, 0],
            implicit_target_a: [22, 0, 0],
            implicit_target_b: [15, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = rows.effects.iter().find(|e| e.spell_id == 45).unwrap();
        assert_eq!(
            (effect.kind, effect.target, effect.p0, effect.p0_kind),
            (E_KNOCK_BACK, T_AREA_ENEMY, 75, P_RAW)
        );
    }

    #[test]
    fn battle_standards_have_a_separate_slot_and_transmitted_traps_have_none() {
        for (spell, effect, entry, kind, slot) in [
            (22996, 105, 179604, E_PLACE_TRAP, 1),
            (23005, 105, 179624, E_PLACE_TRAP, 1),
            (3823, 50, 12143, E_SUMMON_OBJECT, 0),
        ] {
            let e = temporary_enchantment_effect(&format!("UPDATE spell_template SET entry={spell},effect1={effect},effectImplicitTargetA1=47,effectMiscValue1={entry},effect2=0"));
            assert_eq!((e.kind, e.target, e.p0, e.p1), (kind, T_SELF, entry, slot));
        }
    }

    #[test]
    fn a_trap_spell_places_its_trap_object_from_the_caster() {
        // Frost Trap 13809: Spell.dbc effect 104 with misc value 164639 at implicit target 47.
        assert_eq!(instant_effect_to_kind(104), E_PLACE_TRAP);
        assert_eq!(kind_name(E_PLACE_TRAP), "E_PLACE_TRAP");
        let mut dbc = fixture_tables();
        dbc.spells = vec![Spell {
            id: 13809,
            effect: [104, 0, 0],
            effect_misc_value: [164_639, 0, 0],
            implicit_target_a: [47, 0, 0],
            ..Default::default()
        }];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = rows.effects.iter().find(|e| e.spell_id == 13809).unwrap();
        assert_eq!(
            (effect.kind, effect.target, effect.p0, effect.p0_kind),
            (E_PLACE_TRAP, T_SELF, 164_639, P_GAMEOBJECT_ENTRY)
        );
    }

    #[test]
    fn a_ritual_places_its_object_and_its_effect_summons_a_player() {
        assert_eq!(instant_effect_to_kind(50), E_SUMMON_OBJECT);
        assert_eq!(
            resolve_instant_params(E_SUMMON_OBJECT, 36727, 0),
            (36727, P_GAMEOBJECT_ENTRY)
        );
        assert_eq!(instant_effect_to_kind(85), E_SUMMON_PLAYER);
        assert_eq!(resolve_instant_params(E_SUMMON_PLAYER, 0, 0), (0, P_NONE));
    }

    #[test]
    fn power_burn_ratio_bp_converts_the_dbc_fraction_to_basis_points() {
        assert_eq!(power_burn_ratio_bp(0.5), 50);
        assert_eq!(power_burn_ratio_bp(1.0), 100);
        assert_eq!(power_burn_ratio_bp(0.0), 0);
    }

    #[test]
    fn a_leech_multiple_of_zero_or_less_heals_the_damage_dealt() {
        assert_eq!(leech_multiple_hundredths(1.2), 120);
        assert_eq!(leech_multiple_hundredths(0.0), 100);
        assert_eq!(leech_multiple_hundredths(-1.0), 100);
        assert_eq!(leech_multiple_hundredths(0.001), 1);
    }

    #[test]
    fn periodic_mana_drains_keep_zero_and_full_gain_distinct_from_energize() {
        let mut dbc = fixture_tables();
        dbc.spells = [(21056, 0.0), (5138, 1.0)]
            .map(|(id, multiple)| Spell {
                id,
                name: "Mana drain".into(),
                effect: [EFFECT_APPLY_AURA, 0, 0],
                effect_aura: [AuraMod::PeriodicManaLeech as u32, 0, 0],
                effect_multiple_values: [multiple, 0.0, 0.0],
                effect_amplitude: [1000, 0, 0],
                implicit_target_a: [6, 0, 0],
                ..Default::default()
            })
            .into();
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        for (id, p1) in [(21056, -1), (5138, -101)] {
            let e = rows.effects.iter().find(|e| e.spell_id == id).unwrap();
            assert_eq!(
                (e.kind, e.p0_kind, e.p0, e.p1, e.period_ms),
                (A_PERIODIC_ENERGIZE, P_POWER_TYPE, 0, p1, 1000)
            );
        }
    }

    #[test]
    fn a_health_leech_aura_imports_as_periodic_damage_carrying_its_multiple_in_p1() {
        let spell = |id, aura: AuraMod, multiple| Spell {
            id,
            name: "Leech fixture".into(),
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [aura as u32, 0, 0],
            effect_multiple_values: [multiple, 0.0, 0.0],
            implicit_target_a: [6, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            spell(900_001, AuraMod::PeriodicLeech, 1.5),
            spell(900_002, AuraMod::PeriodicDamage, 1.5),
            spell(900_003, AuraMod::PeriodicHealthFunnel, 0.0),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let p1 = |spell_id| {
            rows.effects
                .iter()
                .find(|effect| effect.spell_id == spell_id)
                .map(|effect| (effect.kind, effect.p1))
        };
        assert_eq!(p1(900_001), Some((A_PERIODIC_DAMAGE, 150)));
        assert_eq!(p1(900_002), Some((A_PERIODIC_DAMAGE, 0)));
        assert_eq!(p1(900_003), Some((A_PERIODIC_DAMAGE, 100)));
    }

    #[test]
    fn a_health_leech_effect_imports_as_damage_carrying_its_multiple_in_p1() {
        let spell = |id, effect, multiple| Spell {
            id,
            name: "Death Coil".into(),
            effect: [effect, 0, 0],
            effect_multiple_values: [multiple, 0.0, 0.0],
            implicit_target_a: [6, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            spell(6789, EFFECT_HEALTH_LEECH, 1.0),
            spell(11898, EFFECT_HEALTH_LEECH, 3.0),
            // Patch 10860 has no multiple, so vmangos heals its caster nothing.
            spell(10860, EFFECT_HEALTH_LEECH, 0.0),
            spell(900_004, EFFECT_SCHOOL_DAMAGE, 1.0),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let p1 = |spell_id| {
            rows.effects
                .iter()
                .find(|effect| effect.spell_id == spell_id)
                .map(|effect| (effect.kind, effect.p1))
        };
        assert_eq!(p1(6789), Some((E_DAMAGE, 100)));
        assert_eq!(p1(11898), Some((E_DAMAGE, 300)));
        assert_eq!(p1(10860), Some((E_DAMAGE, 0)));
        assert_eq!(p1(900_004), Some((E_DAMAGE, 0)));
    }

    #[test]
    fn attack_damage_taken_auras_carry_their_attack_type_and_percent_flag() {
        let spell = |id, effect, aura: AuraMod, base_points| Spell {
            id,
            name: "Attack taken fixture".into(),
            effect: [effect, 0, 0],
            effect_aura: [aura as u32, 0, 0],
            effect_base_points: [base_points, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            spell(10405, 35, AuraMod::ModMeleeDamageTaken, -29),
            spell(
                15473,
                EFFECT_APPLY_AURA,
                AuraMod::ModMeleeDamageTakenPct,
                -16,
            ),
            spell(19293, EFFECT_APPLY_AURA, AuraMod::ModRangedDamageTaken, -31),
            spell(
                900_005,
                EFFECT_APPLY_AURA,
                AuraMod::ModRangedDamageTakenPct,
                -11,
            ),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let params = |spell_id| {
            rows.effects
                .iter()
                .find(|effect| effect.spell_id == spell_id)
                .map(|effect| (effect.kind, effect.p0, effect.p1))
        };
        assert_eq!(params(10405), Some((A_MOD_ATTACK_DAMAGE_TAKEN, 0, 0)));
        assert_eq!(params(15473), Some((A_MOD_ATTACK_DAMAGE_TAKEN, 0, 1)));
        assert_eq!(params(19293), Some((A_MOD_ATTACK_DAMAGE_TAKEN, 1, 0)));
        assert_eq!(params(900_005), Some((A_MOD_ATTACK_DAMAGE_TAKEN, 1, 1)));
    }

    #[test]
    fn food_and_drink_auras_tick_a_percent_of_the_maximum() {
        let spell = |id, aura: AuraMod, amplitude| Spell {
            id,
            name: "Food fixture".into(),
            effect: [EFFECT_APPLY_AURA, 0, 0],
            effect_aura: [aura as u32, 0, 0],
            effect_amplitude: [amplitude, 0, 0],
            implicit_target_a: [1, 0, 0],
            ..Default::default()
        };
        let mut dbc = fixture_tables();
        dbc.spells = vec![
            spell(900_001, AuraMod::ObsModHealth, 3000),
            spell(900_002, AuraMod::ObsModMana, 0),
            spell(900_003, AuraMod::PeriodicHeal, 3000),
        ];

        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let effect = |spell_id| {
            rows.effects
                .iter()
                .find(|effect| effect.spell_id == spell_id)
                .map(|effect| (effect.kind, effect.p1, effect.period_ms, effect.p0))
        };
        assert_eq!(
            effect(900_001),
            Some((A_PERIODIC_HEAL, PERIODIC_PERCENT_OF_MAX, 3000, 0))
        );
        // vmangos `Aura::HandleAuraModTotalManaPercentRegen` gives an unset period one second.
        assert_eq!(
            effect(900_002),
            Some((A_PERIODIC_ENERGIZE, PERIODIC_PERCENT_OF_MAX, 1000, 0))
        );
        assert_eq!(effect(900_003), Some((A_PERIODIC_HEAL, 0, 3000, 0)));
    }

    #[test]
    fn apply_aura_effect_id_routes_to_aura_branch() {
        assert!(is_aura_effect(6));
        assert!(is_aura_effect(27));
        assert!(is_aura_effect(35));
        assert!(is_aura_effect(119));
        assert!(!is_aura_effect(2));
    }

    #[test]
    fn auras_map_to_real_kinds() {
        use AuraMod::*;
        assert_eq!(aura_mod_to_kind(PeriodicDamage), A_PERIODIC_DAMAGE);
        assert_eq!(aura_mod_to_kind(PeriodicHeal), A_PERIODIC_HEAL);
        assert_eq!(aura_mod_to_kind(ObsModHealth), A_PERIODIC_HEAL);
        assert_eq!(aura_mod_to_kind(ObsModMana), A_PERIODIC_ENERGIZE);
        assert_eq!(aura_mod_to_kind(PeriodicHealthFunnel), A_PERIODIC_DAMAGE);
        assert_eq!(aura_mod_to_kind(ModRegen), A_MOD_REGEN);
        assert_eq!(aura_mod_to_kind(ModPowerRegen), A_MOD_POWER_REGEN);
        assert_eq!(aura_mod_to_kind(PeriodicEnergize), A_PERIODIC_ENERGIZE);
        assert_eq!(
            aura_mod_to_kind(ModPowerRegenPercent),
            A_MOD_POWER_REGEN_PCT
        );
        assert_eq!(aura_mod_to_kind(ModStat), A_MOD_STAT);
        assert_eq!(aura_mod_to_kind(ModResistance), A_MOD_RESISTANCE);
        assert_eq!(aura_mod_to_kind(SchoolAbsorb), A_ABSORB);
        assert_eq!(aura_mod_to_kind(ModAttackPower), A_MOD_COMBAT);
        assert_eq!(aura_mod_to_kind(ModAttackPowerPct), A_MOD_COMBAT);
        assert_eq!(aura_mod_to_kind(ModRangedAttackPowerPct), A_MOD_COMBAT);
        assert_eq!(aura_mod_to_kind(ModStun), A_CONTROL);
        assert_eq!(aura_mod_to_kind(ModRoot), A_CONTROL);
        assert_eq!(aura_mod_to_kind(ModFear), A_CONTROL);
        assert_eq!(aura_mod_to_kind(SchoolImmunity), A_IMMUNITY);
        assert_eq!(aura_mod_to_kind(Dummy), A_FLAG);
        assert_eq!(aura_mod_to_kind(ModReputationGain), A_FLAG);
        assert_eq!(aura_mod_to_kind(ModDamagePercentTaken), A_MOD_DAMAGE_TAKEN);
        assert_eq!(aura_mod_to_kind(ModDamageTaken), A_MOD_DAMAGE_TAKEN_FLAT);
        assert_eq!(aura_mod_to_kind(AddFlatModifier), A_SPELLMOD_FLAT);
        assert_eq!(aura_mod_to_kind(AddPctModifier), A_SPELLMOD_PCT);
        assert_eq!(aura_mod_to_kind(ModRating), A_INERT);
        assert_eq!(aura_mod_to_kind(ModStealthLevel), A_FLAG);
        assert_eq!(aura_mod_to_kind(ModDetectedRange), A_FLAG);
    }

    #[test]
    fn control_params_pick_the_right_mechanic() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_CONTROL, ModStun, 0),
            (M_STUN, P_MECHANIC)
        );
        assert_eq!(
            resolve_aura_params(A_CONTROL, ModRoot, 0),
            (M_ROOT, P_MECHANIC)
        );
        assert_eq!(
            resolve_aura_params(A_CONTROL, ModFear, 0),
            (M_FEAR, P_MECHANIC)
        );
        assert_eq!(
            resolve_aura_params(A_CONTROL, ModConfuse, 0),
            (M_POLY, P_MECHANIC)
        );
        assert_eq!(
            resolve_aura_params(A_CONTROL, ModCharm, 0),
            (M_CHARM, P_MECHANIC)
        );
        for charm in [ModPossess, ModPossessPet, AoeCharm] {
            assert_eq!(aura_mod_to_kind(charm), A_CONTROL);
            assert_eq!(
                resolve_aura_params(A_CONTROL, charm, 0),
                (M_CHARM, P_MECHANIC)
            );
        }
    }

    #[test]
    fn combat_field_resolves_from_variant_not_misc() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModAttackPower, 99),
            (i32::from(COMBAT_ATTACK_POWER), P_COMBAT_FIELD)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModAttackPowerPct, 0),
            (i32::from(COMBAT_ATTACK_POWER_PCT), P_COMBAT_FIELD)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModRangedAttackPowerPct, 0),
            (i32::from(COMBAT_RANGED_ATTACK_POWER_PCT), P_COMBAT_FIELD)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModCritPercent, 0),
            (i32::from(COMBAT_CRIT), P_COMBAT_PERCENT)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_COMBAT, ModHitChance, 0),
            (i32::from(COMBAT_HIT), P_COMBAT_PERCENT)
        );
        assert_eq!(aura_mod_to_kind(ModDamageDone), A_MOD_DAMAGE_DONE_FLAT);
        assert_eq!(
            resolve_aura_params(A_MOD_HEALING, ModHealingDone, 126),
            (126, P_SCHOOL_MASK)
        );
    }

    #[test]
    fn speed_kind_resolves_run_swim_swing_cast_and_mount() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModIncreaseSpeed, 0),
            (0, P_SPEED_KIND)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModSpeedAlways, 0),
            (i32::from(SPEED_MOVE_ALWAYS), P_SPEED_KIND)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModSpeedNotStack, 0),
            (i32::from(SPEED_MOVE_NOT_STACK), P_SPEED_KIND)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModMeleeHaste, 0),
            (1, P_SPEED_KIND)
        );
        for (aura, kind) in [
            (ModRangedHaste, SPEED_RANGED_SWING),
            (ModRangedAmmoHaste, SPEED_AMMO_SWING),
            (ModAttackspeed, SPEED_EVERY_SWING),
        ] {
            assert_eq!(
                resolve_aura_params(A_MOD_SPEED, aura, 0),
                (i32::from(kind), P_SPEED_KIND)
            );
        }
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModCastingSpeedNotStack, 0),
            (2, P_SPEED_KIND)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModIncreaseMountedSpeed, 0),
            (3, P_SPEED_KIND)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_SPEED, ModIncreaseSwimSpeed, 0),
            (i32::from(SPEED_SWIM), P_SPEED_KIND)
        );
    }

    #[test]
    fn transform_import_retains_the_creature_entry() {
        assert_eq!(aura_mod_to_kind(AuraMod::Transform), A_TRANSFORM);
        assert_eq!(
            resolve_aura_params(A_TRANSFORM, AuraMod::Transform, 12861),
            (12861, P_ENTRY)
        );
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
    fn actual_ghost_and_wisp_import_keep_vanilla_speed_and_transform() {
        let dir = std::env::var("LYRACORE_TEST_DBC").expect("set LYRACORE_TEST_DBC");
        let (rows, _, _) = build_spell_rows(Path::new(&dir), &[8326, 20584], &[]).unwrap();
        assert_eq!(rows.headers.len(), 2);
        assert!(rows
            .headers
            .iter()
            .all(|header| header.duration_ms == u32::MAX));
        assert!(rows.effects.iter().all(|effect| effect.target == T_SELF));
        let effects = |spell_id| {
            rows.effects
                .iter()
                .filter(|effect| effect.spell_id == spell_id)
                .map(|effect| (effect.kind, effect.p0, effect.p0_kind, effect.base_points))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            effects(8326),
            vec![
                (A_FLAG, 0, P_FLAG, -20),
                (A_MOD_SPEED, i32::from(SPEED_MOVE), P_SPEED_KIND, 25),
                (A_MOD_SPEED, i32::from(SPEED_SWIM), P_SPEED_KIND, 25),
            ]
        );
        assert_eq!(
            effects(20584),
            vec![
                (A_MOD_SPEED, i32::from(SPEED_MOVE), P_SPEED_KIND, 50),
                (A_MOD_SPEED, i32::from(SPEED_SWIM), P_SPEED_KIND, 50),
                (A_TRANSFORM, 12861, P_ENTRY, 0),
            ]
        );
    }

    #[test]
    fn absorb_params_mark_a_mana_shield_and_keep_the_school_mask_of_both_absorb_auras() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_ABSORB, ManaShield, 0x01),
            (0x01, P_MANA_SHIELD_MASK)
        );
        assert_eq!(
            resolve_aura_params(A_ABSORB, SchoolAbsorb, 0x7F),
            (0x7F, P_SCHOOL_MASK)
        );
    }

    #[test]
    fn immunity_params_resolve_all_three_arms() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_IMMUNITY, SchoolImmunity, 0x7F),
            (0x7F, P_SCHOOL_MASK)
        );
        assert_eq!(
            resolve_aura_params(A_IMMUNITY, DamageImmunity, 0x7F),
            (0x7F, P_SCHOOL_MASK)
        );
        assert_eq!(
            resolve_aura_params(A_IMMUNITY, MechanicImmunity, 5),
            (5, P_MECHANIC)
        );
        assert_eq!(
            resolve_aura_params(A_IMMUNITY, MechanicImmunityMask, 5),
            (5, P_MECHANIC)
        );
        assert_eq!(resolve_aura_params(A_IMMUNITY, ModStun, 9), (9, P_RAW));
    }

    #[test]
    fn is_channeled_reads_the_attributes_ex1_bit_and_the_arcane_missiles_fallback() {
        let named = spell_overrides::named;
        assert!(is_channeled(0x44, named("Some Spell")));
        assert!(is_channeled(0x04, named("Some Spell")));
        assert!(is_channeled(0x40, named("Some Spell")));
        assert!(!is_channeled(0, named("Some Spell")));
        assert!(is_channeled(0, named("Arcane Missiles")));
    }

    #[test]
    fn stat_all_sentinel_and_school_mask() {
        use AuraMod::*;
        assert_eq!(
            resolve_aura_params(A_MOD_STAT, ModStat, u32::MAX),
            (i32::from(STAT_ALL), P_STAT_ID)
        );
        assert_eq!(resolve_aura_params(A_MOD_STAT, ModStat, 3), (3, P_STAT_ID));
        assert_eq!(aura_mod_to_kind(ModStat), A_MOD_STAT);
        assert_eq!(aura_mod_to_kind(ModTotalStatPercentage), A_MOD_STAT_PCT);
        assert_eq!(
            resolve_aura_params(A_MOD_STAT_PCT, ModTotalStatPercentage, 4),
            (4, P_STAT_ID)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_STAT_PCT, ModTotalStatPercentage, u32::MAX),
            (i32::from(STAT_ALL), P_STAT_ID)
        );
        assert_eq!(
            resolve_aura_params(A_MOD_RESISTANCE, ModResistance, 0x7F),
            (0x7F, P_SCHOOL_MASK)
        );
    }

    #[test]
    fn periodic_energize_decodes_power_type_from_misc() {
        assert_eq!(
            resolve_aura_params(A_PERIODIC_ENERGIZE, AuraMod::PeriodicEnergize, 1),
            (1, P_POWER_TYPE)
        );
        assert_eq!(
            resolve_aura_params(A_PERIODIC_ENERGIZE, AuraMod::PeriodicEnergize, 0),
            (0, P_POWER_TYPE)
        );
    }

    #[test]
    fn power_regen_percent_decodes_power_type_from_misc() {
        assert_eq!(
            resolve_aura_params(A_MOD_POWER_REGEN_PCT, AuraMod::ModPowerRegenPercent, 3),
            (3, P_POWER_TYPE)
        );
    }

    #[test]
    fn instant_param_decodes_power_and_dispel() {
        assert_eq!(resolve_instant_params(E_ENERGIZE, 1, 0), (1, P_POWER_TYPE));
        assert_eq!(resolve_instant_params(E_DISPEL, 1, 0), (1, P_SCHOOL_MASK));
        assert_eq!(
            resolve_instant_params(E_DISPEL, u32::MAX, 0),
            (-1, P_SCHOOL_MASK)
        );
        assert_eq!(resolve_instant_params(E_DAMAGE, 4, 0), (0, P_NONE));
        assert_eq!(instant_effect_to_kind(83), E_DUEL);
        assert_eq!(
            resolve_instant_params(E_DUEL, 21680, 0),
            (21680, P_GAMEOBJECT_ENTRY)
        );
        assert_eq!(
            resolve_instant_params(E_CREATE_ITEM, 99, 2070),
            (2070, P_ITEM_ENTRY)
        );
    }

    #[test]
    fn an_enemy_target_with_more_than_one_chain_target_is_an_enemy_chain() {
        assert_eq!(unit_selection_target(6, 0, true), T_TARGET_ENEMY);
        assert_eq!(unit_selection_target(6, 1, true), T_TARGET_ENEMY);
        assert_eq!(unit_selection_target(6, 2, true), T_CHAIN_ENEMY);
        assert_eq!(unit_selection_target(6, 3, false), T_CHAIN_ENEMY);
        assert_eq!(unit_selection_target(45, 3, false), T_CHAIN_ALLY);
        assert_eq!(unit_selection_target(25, 3, true), T_TARGET_ENEMY);
    }

    #[test]
    fn target_definitions_distinguish_enemy_ally_area_and_unsupported_selections() {
        assert_eq!(resolve_target(6, true), T_TARGET_ENEMY);
        assert_eq!(resolve_target(6, false), T_TARGET_ENEMY);
        assert_eq!(resolve_target(1, false), T_SELF);
        assert_eq!(resolve_target(5, false), T_CASTER_PET);
        assert_eq!(resolve_target(0, false), T_SCRIPTED);
        assert_eq!(resolve_target(20, false), T_PARTY_AREA);
        assert_eq!(resolve_target(34, false), T_PARTY_AREA);
        assert_eq!(resolve_target(56, false), T_RAID_AREA);
        assert_eq!(resolve_target(37, false), T_TARGET_SUBGROUP);
        assert_eq!(resolve_target(45, false), T_CHAIN_ALLY);
        assert_eq!(resolve_target(61, false), T_TARGET_GROUP_CLASS);
        assert_eq!(resolve_target(31, false), T_AREA_ALLY);
        assert_eq!(resolve_target(30, false), T_AREA_NOT_HOSTILE);
        assert_eq!(resolve_target(8, true), T_AREA_ENEMY);
        assert_eq!(resolve_target(8, false), T_AREA_NOT_HOSTILE);
        assert_eq!(resolve_target(24, true), T_CONE_ENEMY);
        assert_eq!(resolve_target(54, true), T_CONE_ENEMY);
        assert_eq!(resolve_target(36, true), T_AREA_ENEMY_AT_CASTER);
        assert_eq!(resolve_target(-5, true), T_SCRIPTED);
        assert_eq!(resolve_target(999, false), T_SCRIPTED);
    }

    #[test]
    fn reducing_modifier_aura_is_a_debuff() {
        use AuraMod::*;
        assert!(is_reducing_modifier_aura(6, ModResistance, -90));
        assert!(is_reducing_modifier_aura(6, ModAttackPower, -35));
        assert!(is_reducing_modifier_aura(6, ModStat, -10));
        assert!(is_reducing_modifier_aura(6, ModHealingDone, -25));
        assert!(!is_reducing_modifier_aura(6, ModAttackPower, 15));
        assert!(!is_reducing_modifier_aura(6, ModResistance, 2000));
        assert!(!is_reducing_modifier_aura(6, PeriodicDamage, -5));
        assert!(!is_reducing_modifier_aura(2, ModResistance, -90));
    }

    #[test]
    fn delayable_spells_check_every_source_effect_and_exempt_special_families() {
        let mut s = Spell {
            effect: [2, 6, 0],
            effect_aura: [0, 26, 0],
            ..Default::default()
        };
        assert_eq!(effect_delay(&s, false), 1);
        assert_eq!(effect_delay(&s, true), 0);
        s.effect_aura[1] = 3;
        assert_eq!(effect_delay(&s, false), 0);
        s.effect = [117, 0, 0];
        assert_eq!(effect_delay(&s, false), 2);
        s.effect = [3, 0, 0];
        for (family, icon, flags, id) in
            [(10, 242, 0, 19750), (4, 0, 1 << 29, 5308), (5, 0, 0, 18788)]
        {
            s.family_name = family;
            s.icon_id = icon;
            s.family_flags = flags;
            s.id = id;
            assert_eq!(effect_delay(&s, false), 1);
        }
    }

    #[test]
    fn intimidating_shout_keeps_its_source_and_fires_the_trigger_immediately() {
        let mut dbc = fixture_tables();
        let spell = &mut dbc.spells[0];
        spell.effect = [64, 6, 6];
        spell.effect_aura = [0, 7, 7];
        spell.implicit_target_a = [6, 22, 22];
        spell.implicit_target_b = [0, 15, 15];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let metadata = &rows.eventai_metadata[0];
        assert!(metadata.later_source);
        assert_eq!(metadata.effect_delay, 0);
    }

    #[test]
    fn eventai_keeps_all_source_aura_slots_even_without_exclude_caster() {
        let mut dbc = fixture_tables();
        dbc.spells[0].attributes_ex1 = 0;
        dbc.spells[0].effect_aura = [12, 0, 26];
        let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
        let metadata = &rows.eventai_metadata[0];
        assert!(!metadata.exclude_caster);
        assert_eq!(
            [metadata.aura_1, metadata.aura_2, metadata.aura_3],
            [12, 0, 26]
        );
    }

    #[test]
    fn eventai_exclude_caster_uses_the_spell_attribute_bit() {
        assert!(excludes_eventai_caster(0x0008_0000));
        assert!(excludes_eventai_caster(0x0008_0044));
        assert!(!excludes_eventai_caster(0x0000_0044));
    }

    #[test]
    fn a_full_spell_import_clears_and_an_only_import_is_scoped_to_its_spells() {
        let rows = SpellRows::default();
        let spell_tables = [
            "game_spell",
            "game_spell_effect",
            "game_spell_reagent",
            "game_spell_tool",
            "game_creature_ai_spell_metadata",
            "game_spell_follow_up",
            "game_spell_area_mode",
            "game_spell_form",
            "game_operator_spell_source",
        ];
        let scopes = |only: &[u32]| {
            spell_loads(&rows, only, false)
                .into_iter()
                .map(|load| (load.table, load.scope))
                .collect::<Vec<_>>()
        };
        assert_eq!(scopes(&[]), spell_tables.map(|table| (table, None)));
        assert_eq!(
            scopes(&[7386, 78, 78]),
            spell_tables.map(|table| (table, Some(vec![78, 7386]))),
            "two spells in every spell table, with the duplicate removed"
        );
    }

    #[test]
    fn an_only_import_writes_the_fishing_markers_of_its_listed_spells_only() {
        let rows = SpellRows {
            fishing: fishing_marker_rows(),
            ..SpellRows::default()
        };
        let markers = |only: &[u32]| {
            let loads = spell_loads(&rows, only, false);
            let effects = loads
                .iter()
                .find(|load| load.table == "game_spell_effect")
                .unwrap();
            effects
                .rows
                .iter()
                .map(|row| row.get("spell_id").cloned())
                .collect::<Vec<_>>()
        };
        let spell = |id: u32| Some(crate::load::Value::from(id));
        assert_eq!(
            markers(&[]),
            [spell(7620), spell(7731), spell(7732), spell(18248)]
        );
        assert_eq!(markers(&[7620]), [spell(7620)]);
        assert!(markers(&[133]).is_empty());
    }

    #[test]
    fn mounted_aura_keeps_the_mount_creature_entry() {
        assert_eq!(aura_mod_to_kind(AuraMod::Mounted), A_MOUNTED);
        assert_eq!(
            resolve_aura_params(A_MOUNTED, AuraMod::Mounted, 284),
            (284, P_ENTRY)
        );
    }

    #[test]
    fn power_drains_distinguish_mana_from_happiness() {
        assert_eq!(effect_kind_by_misc_value(8, 4), Some(E_DRAIN_HAPPINESS));
        assert_eq!(effect_kind_by_misc_value(8, 0), Some(E_DRAIN_MANA));
        let mut dbc = fixture_tables();
        for (id, multiple) in [(27526, 0.), (14, 0.5), (25671, 2.), (25755, 2.)] {
            dbc.spells = vec![Spell {
                id,
                effect: [8, 0, 0],
                effect_multiple_values: [multiple, 0., 0.],
                implicit_target_a: [6, 0, 0],
                ..Default::default()
            }];
            let (rows, _, _) = derive_spell_rows(&dbc, &[], &[]).unwrap();
            assert_eq!(
                (rows.effects[0].kind, rows.effects[0].p1),
                (E_DRAIN_MANA, power_burn_ratio_bp(multiple))
            );
        }
        assert_eq!(instant_effect_to_kind(8), E_SCRIPTED);
    }

    #[test]
    fn dispel_mechanic_keeps_every_valid_mechanic() {
        assert_eq!(effect_kind_by_misc_value(108, 21), Some(E_DISMOUNT));
        assert_eq!(effect_kind_by_misc_value(108, 1), Some(E_DISMOUNT));
        assert_eq!(effect_kind_by_misc_value(108, 0), None);
        assert_eq!(effect_kind_by_misc_value(2, 21), None);
        assert_eq!(instant_effect_to_kind(108), E_SCRIPTED);
    }

    #[test]
    fn mounted_speed_distinguishes_the_mount_from_equipment_modifiers() {
        use AuraMod::*;
        for (mounted, kind) in [
            (ModIncreaseMountedSpeed, SPEED_MOUNTED),
            (ModMountedSpeedAlways, SPEED_MOUNTED_ALWAYS),
            (ModMountedSpeedNotStack, SPEED_MOUNTED_NOT_STACK),
        ] {
            assert_eq!(
                resolve_aura_params(A_MOD_SPEED, mounted, 0),
                (i32::from(kind), P_SPEED_KIND)
            );
        }
    }

    #[test]
    fn aura_interrupt_keeps_the_flags_the_module_acts_on() {
        assert_eq!(aura_interrupt_bits(0x2), 1);
        assert_eq!(aura_interrupt_bits(0x8), 2);
        assert_eq!(aura_interrupt_bits(0xa), 3);
        assert_eq!(aura_interrupt_bits(0x8000), 4);
        assert_eq!(aura_interrupt_bits(0x400), 0x80);
        assert_eq!(aura_interrupt_bits(0x4), 0x100);
        assert_eq!(aura_interrupt_bits(0x2000), 0x8000);
        assert_eq!(aura_interrupt_bits(0x1), 0x200);
        assert_eq!(aura_interrupt_bits(0x1000), 0x400);
        assert_eq!(aura_interrupt_bits(0x1_0000), 0x800);
        assert_eq!(aura_interrupt_bits(0x20), 0x1000);
        assert_eq!(aura_interrupt_bits(0x4_0000), 0x2000);
        assert_eq!(aura_interrupt_bits(0x800), 0x4000);
        assert_eq!(aura_interrupt_bits(0x4_0028), 0x3002);
        assert_eq!(aura_interrupt_bits(0x2_8002), 0b1101);
        assert_eq!(aura_interrupt_bits(0x80), 0);
        assert_eq!(aura_interrupt_bits(0x40_0000), 0);
    }

    #[test]
    fn the_warsong_flag_ends_on_mount_leave_world_stealth_and_invulnerability() {
        assert_eq!(aura_interrupt_bits(0x3A_0000), 0b111_1000);
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;
    use wow_dbc::vanilla_tables::spell_cast_times::{SpellCastTimesKey, SpellCastTimesRow};
    use wow_dbc::vanilla_tables::spell_range::SpellRangeRow;

    fn source_spell(spell_id: u32, event: u32) -> Spell {
        let mut bytes = b"WDBC".to_vec();
        for value in [1u32, 173, 692, 1] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.resize(20 + 692 + 1, 0);
        for (column, value) in [
            (0, spell_id),
            (15, 83),
            (18, 7),
            (36, 7),
            (61, 61),
            (62, 86),
            (82, 0),
            (83, 40),
            (106, event),
            (107, 1),
        ] {
            bytes[20 + column * 4..24 + column * 4].copy_from_slice(&value.to_le_bytes());
        }
        read_spells(&bytes).unwrap().remove(0)
    }

    fn launcher_tables() -> SpellTables {
        SpellTables {
            spells: vec![],
            shapeshift_forms: Vec::new(),
            cast_times: SpellCastTimes {
                rows: vec![SpellCastTimesRow {
                    id: SpellCastTimesKey::new(7),
                    base: 10_000,
                    per_level_increase: 0,
                    minimum: 0,
                }],
            },
            ranges: SpellRange {
                rows: vec![SpellRangeRow {
                    id: SpellRangeKey::new(7),
                    range_min: 0.0,
                    range_max: 10.0,
                    flags: 0,
                    display_name: Default::default(),
                    display_name_short: Default::default(),
                }],
            },
            durations: SpellDuration { rows: vec![] },
            radii: SpellRadius { rows: vec![] },
            visuals: SpellVisual { rows: vec![] },
        }
    }

    #[test]
    fn silithyst_drop_imports_a_wild_mound_at_the_carrier() {
        let dbc = launcher_tables();
        let allow = std::collections::HashSet::new();
        let mut row = source_spell(29533, 0);
        row.effect = [76, 0, 0];
        row.effect_misc_value = [181597, 0, 0];
        row.implicit_target_a = [1, 0, 0];
        let mut acc = SpellAccumulator::default();
        let header = push_spell_header_row(&row, &dbc, &allow, &mut acc);
        push_spell_effect_rows(&row, &header, &dbc, &allow, &mut acc);
        let mound = &acc.effect_rows[0];
        assert_eq!(
            (mound.kind, mound.p0, mound.p0_kind, mound.target),
            (E_SUMMON_OBJECT, 181597, P_GAMEOBJECT_ENTRY, T_SELF)
        );
    }

    #[test]
    fn inducing_vision_keeps_the_tribal_fire_focus_on_a_self_cast() {
        use wow_dbc::vanilla_tables::spell_duration::SpellDurationRow;

        let mut dbc = launcher_tables();
        dbc.durations.rows.push(SpellDurationRow {
            id: SpellDurationKey::new(21),
            duration: -1,
            duration_per_level: 0,
            max_duration: -1,
        });
        let allow = std::collections::HashSet::new();
        for (id, effect, entry, focus, target, expected) in [
            (4981, 41, 2983, 9, 18, true),
            (4982, 41, 2983, 9, 18, false),
            (4981, 41, 2984, 9, 18, false),
            (4981, 41, 2983, 0, 18, false),
            (4981, 41, 2983, 9, 46, false),
            (4981, 42, 2983, 9, 18, false),
        ] {
            let mut row = source_spell(id, 0);
            row.effect = [effect, 0, 0];
            row.effect_misc_value = [entry, 0, 0];
            row.implicit_target_a = [target, 0, 0];
            row.requires_spell_focus = focus;
            row.range = 1;
            row.duration = 21;
            let mut acc = SpellAccumulator::default();
            let header = push_spell_header_row(&row, &dbc, &allow, &mut acc);
            push_spell_effect_rows(&row, &header, &dbc, &allow, &mut acc);
            if expected {
                assert_eq!(header.duration_ms, u32::MAX);
                assert_eq!(acc.effect_rows.len(), 1);
                let e = &acc.effect_rows[0];
                assert_eq!(
                    (e.kind, e.p0, e.p0_kind, e.p1, e.target),
                    (E_SUMMON_HOSTILE, 2983, P_ENTRY, 9, T_SELF)
                );
            } else {
                assert!(acc.effect_rows.iter().all(|e| e.kind != E_SUMMON_HOSTILE));
            }
        }
    }

    #[test]
    fn omens_moonlight_summons_the_spotlight_and_both_wild_traps() {
        let mut row = source_spell(26392, 0);
        row.effect = [41, 76, 76];
        row.implicit_target_a = [18; 3];
        row.effect_misc_value = [15902, 180876, 180877];
        row.requires_spell_focus = 0;
        let dbc = launcher_tables();
        let mut acc = SpellAccumulator::default();
        let allow = std::collections::HashSet::new();
        let header = push_spell_header_row(&row, &dbc, &allow, &mut acc);
        push_spell_effect_rows(&row, &header, &dbc, &allow, &mut acc);
        assert_eq!(
            acc.effect_rows
                .iter()
                .map(|e| (e.kind, e.p0, e.target))
                .collect::<Vec<_>>(),
            [
                (E_SUMMON_HOSTILE, 15902, T_SELF),
                (E_SUMMON_OBJECT, 180876, T_SELF),
                (E_SUMMON_OBJECT, 180877, T_SELF),
            ]
        );
    }

    #[test]
    fn festival_summons_require_the_correct_launcher_and_effect() {
        let mut count = 0;
        for entry in 15872..=15918 {
            let Some(focus) = festival_focus(entry) else {
                continue;
            };
            count += 1;
            assert_eq!(festival_summon(41, entry, focus), Some(E_SUMMON_HOSTILE));
            assert_eq!(festival_summon(41, entry, 2703 - focus), None);
            assert_eq!(festival_summon(76, entry, focus), None);
        }
        assert_eq!(count, 25);
        assert_eq!(festival_summon(76, 180851, 1352), Some(E_SUMMON_OBJECT));
        assert_eq!(festival_summon(76, 180859, 1352), None);
        assert_eq!(festival_summon(76, 180851, 0), None);

        let dbc = launcher_tables();
        let allow = std::collections::HashSet::new();
        for (id, first, effect, entry, kind, param, focus) in [
            (26521, 86, 41, 15918, E_SUMMON_HOSTILE, P_ENTRY, 1352),
            (26305, 0, 76, 180851, E_SUMMON_OBJECT, P_GAMEOBJECT_ENTRY, 0),
        ] {
            let mut row = source_spell(id, 0);
            row.effect = [first, effect, 0];
            row.implicit_target_a = [if first == 86 { 40 } else { 0 }, 46, 0];
            row.effect_misc_value = [if first == 86 { 3 } else { 0 }, entry, 0];
            row.requires_spell_focus = 1352;
            let mut acc = SpellAccumulator::default();
            let header = push_spell_header_row(&row, &dbc, &allow, &mut acc);
            push_spell_effect_rows(&row, &header, &dbc, &allow, &mut acc);
            let summon = acc.effect_rows.iter().find(|e| e.kind == kind).unwrap();
            assert_eq!(
                (summon.p0, summon.p0_kind, summon.p1, summon.target),
                (entry as i32, param, focus, T_SELF)
            );
        }
    }

    #[test]
    fn binding_source_events_import_one_hostile_summon_and_keep_the_focus() {
        for (spell_id, event, entry) in [(7728, 1131, 5676), (8674, 1134, 5677)] {
            let row = source_spell(spell_id, event);
            let dbc = launcher_tables();
            let mut acc = SpellAccumulator::default();
            let allow = std::collections::HashSet::new();
            let header = push_spell_header_row(&row, &dbc, &allow, &mut acc);
            push_spell_effect_rows(&row, &header, &dbc, &allow, &mut acc);
            let summons: Vec<_> = acc
                .effect_rows
                .iter()
                .filter(|e| e.kind == E_SUMMON_HOSTILE)
                .collect();
            assert_eq!(summons.len(), 1);
            assert_eq!(
                (
                    summons[0].p0,
                    summons[0].p0_kind,
                    summons[0].p1,
                    summons[0].target
                ),
                (entry, P_ENTRY, 83, T_SELF)
            );
            assert_eq!(acc.spell_rows[0].cast_time_ms, 10_000);
            assert_eq!(acc.spell_rows[0].range_yd, 10);
            assert_eq!(acc.spell_rows[0].duration_ms, 180_000);
            assert_eq!(acc.spell_rows[0].cooldown_ms, 180_000);
            assert_eq!(acc.effect_rows[1].kind, E_SCRIPTED);
        }
    }

    #[test]
    fn unrelated_events_and_owned_pet_effects_are_not_binding_summons() {
        for (spell, effect, event, focus) in [
            (688, 56, 416, 0),
            (7728, 61, 1134, 83),
            (8674, 61, 1134, 43),
            (999, 61, 1131, 83),
            (7728, 86, 1131, 83),
        ] {
            assert_eq!(
                spell_overrides::binding_summon(spell, effect, event, focus),
                None
            );
        }
        assert_eq!(instant_effect_to_kind(56), E_SUMMON_PET);
        assert_eq!(resolve_instant_params(E_SUMMON_PET, 416, 0), (416, P_ENTRY));
    }
}

#[cfg(test)]
mod roll_metadata_tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_ALWAYS_HIT, CAST_FLAG_BINARY, CAST_FLAG_CANNOT_CRIT,
        CAST_FLAG_DISCOUNT_POWER_ON_MISS, CAST_FLAG_IGNORE_RESISTANCES, CAST_FLAG_MAGIC_HIT,
    };

    #[test]
    fn binary_classification_reads_original_effects_before_aura_translation() {
        let mut spell = Spell {
            id: 116,
            school: 4,
            damage_class: 1,
            effect: [2, 6, 0],
            effect_aura: [0, 33, 0],
            ..Default::default()
        };
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, CAST_FLAG_BINARY);
        for aura in [7, 12, 14, 22, 25, 26, 27, 33, 67] {
            spell.effect_aura[1] = aura;
            assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, CAST_FLAG_BINARY);
        }
        for aura in [3, 5, 8, 101] {
            spell.effect_aura[1] = aura;
            assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, 0);
        }
        spell.effect = [2, 68, 0];
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, CAST_FLAG_BINARY);
        spell.effect[1] = 98;
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, CAST_FLAG_BINARY);
        spell.damage_class = 2;
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, 0);
        spell.damage_class = 1;
        spell.school = 0;
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, 0);
        spell.school = 2;
        spell.effect = [2, 0, 0];
        assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, 0);
        for id in [26143, 26478] {
            spell.id = id;
            assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_BINARY, CAST_FLAG_BINARY);
        }
    }

    #[test]
    fn magic_hit_classification_does_not_require_a_direct_damage_effect() {
        let mut spell = Spell {
            damage_class: 1,
            effect: [6, 0, 0],
            effect_aura: [3, 0, 0],
            ..Default::default()
        };
        assert_eq!(
            roll_cast_flags(&spell) & CAST_FLAG_MAGIC_HIT,
            CAST_FLAG_MAGIC_HIT
        );
        for class in [0, 2, 3] {
            spell.damage_class = class;
            assert_eq!(roll_cast_flags(&spell) & CAST_FLAG_MAGIC_HIT, 0);
        }
    }

    #[test]
    fn source_roll_attributes_survive_import() {
        let spell = Spell {
            attributes_ex1: 0x0800_0000,
            attributes_ex2: 0x2000_0000,
            attributes_ex3: 0x0004_0000,
            attributes_ex4: 1,
            ..Default::default()
        };
        assert_eq!(
            roll_cast_flags(&spell),
            CAST_FLAG_CANNOT_CRIT
                | CAST_FLAG_ALWAYS_HIT
                | CAST_FLAG_IGNORE_RESISTANCES
                | CAST_FLAG_DISCOUNT_POWER_ON_MISS
        );
    }
}

/// `conformance/breadth.py` reads the spell kinds the importer handles from
/// `conformance/breadth/spell-handled.json`; this keeps that table equal to the importer.
#[cfg(test)]
mod breadth_tests {
    use super::*;
    use lyracore_importer::spell_kind::{supported_effect, EffectSlot};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Handled {
        effects: Vec<i32>,
        auras: Vec<u32>,
        targets: Vec<i32>,
        named_spells: Vec<String>,
        // Module paths keyed by spell id, which no importer table shows.
        #[serde(rename = "spell_keyed")]
        _spell_keyed: serde_json::Value,
    }

    fn slot(effect: i32, aura: u32, target_b: i32, misc: i32) -> EffectSlot {
        EffectSlot {
            effect,
            aura,
            target_a: 0,
            target_b,
            misc,
        }
    }

    #[test]
    fn the_breadth_handled_table_matches_the_importer() {
        let table: Handled =
            serde_json::from_str(include_str!("../../conformance/breadth/spell-handled.json"))
                .unwrap();
        let effects: Vec<i32> = (1..256)
            .filter(|&effect| {
                is_aura_effect(effect)
                    || [(0, 0), (0, 9), (6, 0), (53, 0)]
                        .into_iter()
                        .any(|(target_a, target_b)| {
                            (0..256).any(|misc| {
                                supported_effect(
                                    "",
                                    &EffectSlot {
                                        target_a,
                                        ..slot(effect, 0, target_b, misc)
                                    },
                                )
                            })
                        })
            })
            .collect();
        let auras: Vec<u32> = (1..256)
            .filter(|&aura| {
                supported_effect("", &slot(EFFECT_APPLY_AURA, aura, 0, 0))
                    || aura == AuraMod::OverrideClassScripts as u32
            })
            .collect();
        let targets: Vec<i32> = (1..256)
            .filter(|&target| {
                resolve_target(target, false) != T_SCRIPTED
                    || resolve_target(target, true) != T_SCRIPTED
                    || LOCATION_TARGET_CODES.contains(&target)
            })
            .collect();
        let mut named: Vec<String> = spell_overrides::NAMED_SPELLS
            .iter()
            .filter(|spell| spell.script_kind.is_some())
            .map(|spell| spell.name.to_owned())
            .collect();
        named.sort();
        let hint = "update conformance/breadth/spell-handled.json, then run conformance/breadth.py";
        assert_eq!(table.effects, effects, "{hint}");
        assert_eq!(table.auras, auras, "{hint}");
        assert_eq!(table.targets, targets, "{hint}");
        assert_eq!(table.named_spells, named, "{hint}");
    }
}

// SpellEntry.h 419-458 and SpellMgr.cpp 3449-3476, before target normalization.
fn allowed_targets(s: &Spell) -> u32 {
    let mut mask = s.targets;
    for i in 0..3 {
        if s.effect[i] == 0 {
            continue;
        }
        for target in [s.implicit_target_a[i], s.implicit_target_b[i]] {
            mask |= match target {
                7 | 11 | 15 | 30 | 33 | 51 => 0x20,
                8 | 16 | 28 | 29 | 31 | 34 | 52 => 0x40,
                23 => 0x800,
                26 => 0x4810,
                6 | 53 => 0x82,
                21 | 45 => 0x102,
                35 => 10,
                57 | 61 => 6,
                25 | 63 => 2,
                _ => 0,
            };
        }
    }
    if mask & (0x1058c | 0x8200) != 0 {
        mask |= 2;
    }
    if mask & 0x4000 != 0 {
        mask |= 0x810;
    }
    if mask & 0x10 != 0 {
        mask |= 0x1000;
    }
    // Zero is reserved for old rows and synthetic fixtures with no mask metadata.
    if mask == 0 {
        u32::MAX
    } else {
        mask
    }
}

#[test]
fn both_implicit_targets_contribute_only_on_populated_effects() {
    let mut s = Spell {
        implicit_target_a: [26, 53, 51],
        implicit_target_b: [8, 0, 0],
        ..Spell::default()
    };
    assert_eq!(allowed_targets(&s), u32::MAX);
    s.effect[0] = 33;
    assert_eq!(allowed_targets(&s), 0x5850);
    s.effect[1] = 1;
    assert_eq!(allowed_targets(&s), 0x58d2);
}

#[test]
fn pet_checks_keep_minion_location_and_caster_source_distinct() {
    use lyracore_shared::spell::taxonomy::admission::*;
    for (a, expected) in [
        ([53, 0, 0], PET_NEEDS_UNIT | PET_EXPLICIT),
        ([6, 22, 0], PET_NEEDS_UNIT | PET_EXPLICIT | PET_SKIP_ATTACK),
        ([1, 21, 0], PET_NEEDS_UNIT),
        ([32, 0, 0], 0),
        ([45, 0, 0], PET_EXPLICIT),
    ] {
        let s = Spell {
            implicit_target_a: a,
            ..Default::default()
        };
        assert_eq!(
            admission_flags(&s) & (PET_EXPLICIT | PET_NEEDS_UNIT | PET_SKIP_ATTACK),
            expected
        );
    }
}

#[test]
fn corrupted_mind_only_restricts_healing_families_and_priest_exceptions() {
    use lyracore_shared::spell::taxonomy::admission::*;
    for (family_name, family_flags, effect, expected) in [
        (6, 1, 0, true),
        (6, 0x400000, 2, true),
        (7, 0, 10, true),
        (10, 0xc0000000, 0, true),
        (11, 0, 38, true),
        (3, 0, 38, false),
        (7, 1, 2, false),
    ] {
        let s = Spell {
            family_name,
            family_flags,
            effect: [effect, 0, 0],
            ..Default::default()
        };
        assert_eq!(admission_flags(&s) & CORRUPTED_MIND != 0, expected);
    }
}

#[test]
fn self_selection_distinguishes_the_second_enemy_slot_and_exact_family_masks() {
    use lyracore_shared::spell::taxonomy::admission::*;
    let mut s = Spell {
        family_name: 3,
        family_flags: 0x40800,
        implicit_target_a: [0, 6, 0],
        ..Default::default()
    };
    assert_eq!(
        admission_flags(&s) & (SELECT_ENEMY | ARCANE_MISSILES),
        SELECT_ENEMY | ARCANE_MISSILES
    );
    s.family_flags |= 1;
    assert_eq!(admission_flags(&s) & ARCANE_MISSILES, 0);
    s.family_name = 5;
    s.icon_id = 16;
    assert_ne!(admission_flags(&s) & FIRE_SHIELD, 0);
}

#[test]
fn aura_targets_keep_area_leech_and_mind_vision_exceptions() {
    use lyracore_shared::spell::taxonomy::admission::*;
    let mut s = Spell {
        effect: [6, 0, 0],
        effect_aura: [64, 0, 0],
        implicit_target_a: [25, 0, 0],
        ..Default::default()
    };
    assert_eq!(
        admission_flags(&s) & (MANA_LEECH | NEEDS_UNIT),
        MANA_LEECH | NEEDS_UNIT
    );
    s.implicit_target_b[0] = 16;
    assert_eq!(admission_flags(&s) & (MANA_LEECH | NEEDS_UNIT), MANA_LEECH);
    s.effect_aura[0] = 68;
    assert_ne!(admission_flags(&s) & STALK_ENEMY, 0);
    s.family_name = 6;
    s.family_flags = 1 << 26;
    assert_eq!(admission_flags(&s) & (STALK_ENEMY | NEEDS_UNIT), NEEDS_UNIT);
    s.effect_aura[0] = 127;
    assert_ne!(admission_flags(&s) & RANGED_BONUS, 0);
}
