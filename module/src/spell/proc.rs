mod set_bonus;

use spacetimedb::{log, ReducerContext};

use crate::items::equip_slot;
use lyracore_shared::item::item_class;

use crate::combat::{AttackOutcome, Hit, HitSource};
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_IMMUNITY, A_INERT, A_MOD_DAMAGE_DONE_FLAT, A_MOD_POWER_COST_FLAT,
    A_MOD_POWER_COST_PCT, A_MOD_RESISTANCE, A_MOD_SPEED, A_PROC_DAMAGE, A_PROC_TRIGGER,
    A_RETALIATE, A_SPELLMOD_FLAT, A_SPELLMOD_PCT, E_SCRIPTED, P_MECHANIC, SPEED_CAST, SPEED_SWING,
};

use super::cast::resolve::{cast_triggered_with_origin, CastOrigin, CastRequest, LoadedSpell};
use super::control::is_mechanic_immunity_mask;
use super::*;
use crate::{
    game_aura, game_item_template, game_melee_attack, game_spell, game_spell_effect,
    game_spell_proc_event, game_world_entity, Aura, Spell, SpellCastEvent, SpellEffect,
    SpellProcEvent, WorldEntity,
};

// vmangos SpellDefines.h SpellModOp and SpellAttributesEx3.
const SPELLMOD_OP_CHARGES: i32 = 4;
pub(super) const SPELLMOD_OP_CHANCE_OF_SUCCESS: i32 = 18;
const NO_PROC_EQUIP_REQUIREMENT: u32 = 0x0000_0002;
const ONLY_PROC_OUTDOORS: u32 = 0x0020_0000;
const ONLY_PROC_ON_CASTER: u32 = 0x0800_0000;
const REQUIRES_OFFHAND_WEAPON: u32 = 0x0100_0000;
const PROC_COOLDOWN_ON_FAILURE: u32 = 0x0080_0000;
const SUPPRESS_CASTER_PROCS: u32 = 0x0001_0000;
const SUPPRESS_TARGET_PROCS: u32 = 0x0002_0000;

// Bit values match procFlags and procEx in vmangos SpellDefines.h.

pub(super) const PROC_FLAG_HEARTBEAT: u32 = 1;
const PROC_FLAG_KILL: u32 = 2;

// Vanilla off-hand hits set this shared melee bit as well as the off-hand bit.
pub(crate) const PROC_FLAG_SUCCESSFUL_MELEE_HIT: u32 = 0x0000_0004;
pub(crate) const PROC_FLAG_TAKEN_MELEE_HIT: u32 = 0x0000_0008;
pub(crate) const PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT: u32 = 0x0000_0010;
pub(crate) const PROC_FLAG_TAKEN_MELEE_SPELL_HIT: u32 = 0x0000_0020;
pub(crate) const PROC_FLAG_SUCCESSFUL_RANGED_HIT: u32 = 0x0000_0040;
pub(crate) const PROC_FLAG_TAKEN_RANGED_HIT: u32 = 0x0000_0080;
const PROC_FLAG_DEAL_RANGED_ABILITY: u32 = 0x0000_0100;
const PROC_FLAG_TAKE_RANGED_ABILITY: u32 = 0x0000_0200;
const PROC_FLAG_DEAL_HELPFUL_ABILITY: u32 = 0x0000_0400;
const PROC_FLAG_TAKE_HELPFUL_ABILITY: u32 = 0x0000_0800;
const PROC_FLAG_DEAL_HELPFUL_SPELL: u32 = 0x0000_4000;
const PROC_FLAG_TAKE_HELPFUL_SPELL: u32 = 0x0000_8000;
const PROC_FLAG_DEAL_HARMFUL_ABILITY: u32 = 0x0000_1000;
const PROC_FLAG_TAKE_HARMFUL_ABILITY: u32 = 0x0000_2000;
pub(crate) const PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT: u32 = 0x0001_0000;
pub(crate) const PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT: u32 = 0x0002_0000;
pub(crate) const PROC_FLAG_DEAL_HARMFUL_PERIODIC: u32 = 0x0004_0000;
pub(crate) const PROC_FLAG_TAKE_HARMFUL_PERIODIC: u32 = 0x0008_0000;
pub(crate) const PROC_FLAG_TAKEN_ANY_DAMAGE: u32 = 0x0010_0000;
pub(crate) const PROC_FLAG_ON_TRAP_ACTIVATION: u32 = 0x0020_0000;
const PROC_FLAG_MAIN_HAND_WEAPON_SWING: u32 = 0x0040_0000;
pub(crate) const PROC_FLAG_SUCCESSFUL_OFFHAND_HIT: u32 = 0x0080_0000;

pub(crate) const PROC_EX_NORMAL_HIT: u32 = 0x0000_0001;
pub(crate) const PROC_EX_CRITICAL_HIT: u32 = 0x0000_0002;
pub(crate) const PROC_EX_MISS: u32 = 0x0000_0004;
pub(crate) const PROC_EX_RESIST: u32 = 0x0000_0008;
pub(crate) const PROC_EX_DODGE: u32 = 0x0000_0010;
pub(crate) const PROC_EX_PARRY: u32 = 0x0000_0020;
pub(crate) const PROC_EX_BLOCK: u32 = 0x0000_0040;
pub(crate) const PROC_EX_EVADE: u32 = 0x0000_0080;
pub(crate) const PROC_EX_IMMUNE: u32 = 0x0000_0100;
pub(crate) const PROC_EX_ABSORB: u32 = 0x0000_0400;
const PROC_EX_REFLECT: u32 = 0x0000_0800;
const PROC_EX_PERIODIC_POSITIVE: u32 = 0x0004_0000;
const PROC_EX_NO_PERIODIC: u32 = 0x0002_0000;
const PROC_EX_CAST_END: u32 = 0x0008_0000;
pub(crate) const PROC_EX_TRIGGER_ALWAYS: u32 = 0x0001_0000;
// vmangos PROX_EX_NO_DAMAGE_MASK: every result from PROC_EX_MISS to PROC_EX_REFLECT.
const PROC_EX_NO_DAMAGE: u32 = 0x0000_0FFC;

pub(crate) const BASIS_POINTS: u32 = 10_000;

// Vanilla chance_pct = ppm * attack_time_ms / 600.
pub(super) const PPM_DIVISOR_PCT: f32 = 600.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProcSide {
    Dealer,
    Victim,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ProcProfile {
    pub flags: u32,
    // Percent.
    pub chance: u8,
    pub ppm: f32,
    pub chance_mod: (i32, i32),
    pub proc_ex: u32,
    pub school_mask: u8,
    pub family_name: u8,
    pub family_flags: u64,
    // Zero means unlimited charges.
    pub charges: u8,
    pub icd_ms: u32,
    pub ready_micros: i64,
}

impl ProcProfile {
    pub(crate) fn of(a: &Aura) -> Self {
        Self {
            flags: a.proc_flags,
            chance: a.proc_chance,
            ppm: a.proc_ppm,
            chance_mod: (0, 0),
            proc_ex: a.proc_ex,
            school_mask: a.proc_school_mask,
            family_name: a.proc_family_name,
            family_flags: a.proc_family_flags,
            charges: a.proc_charges,
            icd_ms: a.proc_icd_ms,
            ready_micros: a.proc_ready_micros,
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TriggeringSpell {
    pub spell_id: u32,
    pub school_mask: u8,
    pub family_name: u8,
    pub family_flags: u64,
    pub mechanic: u8,
    pub cast_time_ms: u32,
    pub has_cost: bool,
    pub damage_class: u8,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProcHit {
    pub dealer_bits: u32,
    pub victim_bits: u32,
    pub spell: Option<TriggeringSpell>,
    /// The PROC_EX_* result bits of the hit.
    pub result: u32,
    /// A tick records the crossing before the batch commits later hits and heals.
    tick_crossing: Option<bool>,
    /// Damage after absorbs. Other events use 1 for a successful effect and 0 for none.
    pub amount: u32,
    /// Damage before block, resist and absorb when the source records it.
    pub original_spell_damage: u32,
    pub attack_slot: u8,
    pub attack_time_ms: u32,
}

impl ProcHit {
    fn bits(&self, side: ProcSide) -> u32 {
        match side {
            ProcSide::Dealer => self.dealer_bits,
            ProcSide::Victim => self.victim_bits,
        }
    }

    fn crit(&self) -> bool {
        self.result & PROC_EX_CRITICAL_HIT != 0
    }
}

fn landed_result(hit: &Hit, absorbed: u32) -> u32 {
    let quality = if hit.crit {
        PROC_EX_CRITICAL_HIT
    } else {
        PROC_EX_NORMAL_HIT
    };
    let block = if hit.blocked { PROC_EX_BLOCK } else { 0 };
    let absorb = if absorbed > 0 { PROC_EX_ABSORB } else { 0 };
    quality | block | absorb
}

// vmangos Unit::CalculateMeleeDamage raises PROC_EX_BLOCK alone for a full block; a ranged hit is
// a Spell and keeps its quality (CreateProcExtendMask), even when a block, an absorb or a resist
// takes all of it, as does any other Spell a block takes whole. An absorb that takes the rest keeps
// the hit's quality and adds PROC_EX_ABSORB. A Spell's table block is SPELL_MISS_BLOCK: block alone.
fn unlanded_result(outcome: AttackOutcome, hit: &Hit, dealt: u32, absorbed: u32) -> Option<u32> {
    match outcome {
        AttackOutcome::Miss => Some(PROC_EX_MISS),
        AttackOutcome::Dodge => Some(PROC_EX_DODGE),
        AttackOutcome::Parry => Some(PROC_EX_PARRY),
        AttackOutcome::Immune => Some(PROC_EX_IMMUNE),
        AttackOutcome::Resist => Some(PROC_EX_RESIST),
        AttackOutcome::Evade => Some(PROC_EX_EVADE),
        AttackOutcome::Block if hit.spell_id != 0 => Some(PROC_EX_BLOCK),
        AttackOutcome::Normal
        | AttackOutcome::Crit
        | AttackOutcome::Glancing
        | AttackOutcome::Crushing
        | AttackOutcome::Block => match (dealt, absorbed, hit.blocked) {
            (0, _, _) if hit.source == HitSource::Ranged => Some(landed_result(hit, absorbed)),
            (0, _, true) if hit.spell_id != 0 => Some(landed_result(hit, absorbed)),
            (0, 0, true) => Some(PROC_EX_BLOCK),
            (0, 1.., _) => Some(landed_result(hit, absorbed)),
            _ => None,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ProcFire {
    charges_left: u8,
    remove_buff: bool,
}

pub(crate) fn is_proc_kind(kind: u8) -> bool {
    kind == A_PROC_TRIGGER || kind == A_PROC_DAMAGE
}

pub(crate) fn hit_bits(hit: &Hit) -> (u32, u32) {
    match hit.source {
        HitSource::MainHand if hit.is_queued_strike() => (
            PROC_FLAG_SUCCESSFUL_MELEE_HIT
                | PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT
                | PROC_FLAG_MAIN_HAND_WEAPON_SWING,
            PROC_FLAG_TAKEN_MELEE_HIT | PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
        ),
        HitSource::MainHand => (
            PROC_FLAG_SUCCESSFUL_MELEE_HIT | PROC_FLAG_MAIN_HAND_WEAPON_SWING,
            PROC_FLAG_TAKEN_MELEE_HIT,
        ),
        HitSource::OffHand => (
            PROC_FLAG_SUCCESSFUL_MELEE_HIT | PROC_FLAG_SUCCESSFUL_OFFHAND_HIT,
            PROC_FLAG_TAKEN_MELEE_HIT,
        ),
        HitSource::Ranged => (PROC_FLAG_SUCCESSFUL_RANGED_HIT, PROC_FLAG_TAKEN_RANGED_HIT),
        // Execute casts its damage child directly, outside an Aura proc.
        HitSource::Triggered if hit.spell_id == 20647 => (
            PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT | PROC_FLAG_MAIN_HAND_WEAPON_SWING,
            PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
        ),
        HitSource::MeleeSpell => (
            PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT | PROC_FLAG_MAIN_HAND_WEAPON_SWING,
            PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
        ),
        HitSource::Spell if hit.periodic => (
            PROC_FLAG_DEAL_HARMFUL_PERIODIC,
            PROC_FLAG_TAKE_HARMFUL_PERIODIC,
        ),
        HitSource::Spell => (
            PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT,
            PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
        ),
        HitSource::Triggered | HitSource::DamageShield | HitSource::SplitDamage => (0, 0),
    }
}

// Weapon rolls, instant damage and projectiles can report the same ability through
// different HitSources. Spell::prepareDataForTriggerSystem uses the spell's class.
fn spell_hit_bits(hit: &Hit, spell: &Spell) -> (u32, u32) {
    const AUTO_REPEAT: u32 = 0x20;
    const TREAT_AS_PERIODIC: u32 = 0x0200_0000;
    if hit.periodic
        || !matches!(
            hit.source,
            HitSource::Ranged | HitSource::Spell | HitSource::MeleeSpell
        )
    {
        return hit_bits(hit);
    }
    if spell.damage_class == DAMAGE_CLASS_MELEE {
        let hand = if spell.attributes_ex_3 & REQUIRES_OFFHAND_WEAPON != 0 {
            PROC_FLAG_SUCCESSFUL_OFFHAND_HIT
        } else {
            PROC_FLAG_MAIN_HAND_WEAPON_SWING
        };
        return (
            PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT | hand,
            PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
        );
    }
    if spell.attributes_ex_2 & AUTO_REPEAT != 0 {
        return (PROC_FLAG_SUCCESSFUL_RANGED_HIT, PROC_FLAG_TAKEN_RANGED_HIT);
    }
    if spell.damage_class == DAMAGE_CLASS_RANGED {
        return match spell.spell_id {
            2094 | 23577 => (0, 0), // Blind and Expose Weakness
            _ => (PROC_FLAG_DEAL_RANGED_ABILITY, PROC_FLAG_TAKE_RANGED_ABILITY),
        };
    }
    // Some melee abilities such as Judgement of Righteousness override their class.
    if hit.source == HitSource::MeleeSpell {
        return hit_bits(hit);
    }
    let (dealer, victim) = if spell.attributes_ex_3 & TREAT_AS_PERIODIC != 0 {
        (
            PROC_FLAG_DEAL_HARMFUL_PERIODIC,
            PROC_FLAG_TAKE_HARMFUL_PERIODIC,
        )
    } else if spell.damage_class == DAMAGE_CLASS_MAGIC {
        (
            PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT,
            PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
        )
    } else {
        (
            PROC_FLAG_DEAL_HARMFUL_ABILITY,
            PROC_FLAG_TAKE_HARMFUL_ABILITY,
        )
    };
    (
        dealer | trap_activation_bits(&TriggeringSpell::of(spell)),
        victim,
    )
}

/// vmangos `Spell::DoAllEffectOnTarget`: past the first unit, a melee ability hit gives its
/// attacker a harmful spell hit instead; the victim keeps its bits.
fn secondary_target_dealer_bits(hit: &Hit, dealer_bits: u32) -> u32 {
    if hit.secondary_target && dealer_bits & PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT != 0 {
        (dealer_bits & !PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT)
            | PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT
    } else {
        dealer_bits
    }
}

const SPELL_FAMILY_HUNTER: u8 = 9;
// vmangos SpellClassMask.h CF_HUNTER_FIRE_TRAP_EFFECTS, CF_HUNTER_FREEZING_TRAP_EFFECT and
// CF_HUNTER_FROST_TRAP_AURA.
const HUNTER_FIRE_TRAP_EFFECTS: u64 = 0x4;
const HUNTER_FREEZING_TRAP_EFFECT: u64 = 0x8;
const HUNTER_FROST_TRAP_AURA: u64 = 0x10;
const HUNTER_TRAP_EFFECTS: u64 =
    HUNTER_FIRE_TRAP_EFFECTS | HUNTER_FREEZING_TRAP_EFFECT | HUNTER_FROST_TRAP_AURA;

fn hunter_trap_effect(family_name: u8, family_flags: u64, damage_class: u8) -> bool {
    family_name == SPELL_FAMILY_HUNTER
        && family_flags & HUNTER_TRAP_EFFECTS != 0
        && !matches!(damage_class, DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED)
}

/// vmangos `Spell::prepareDataForTriggerSystem` adds PROC_FLAG_ON_TRAP_ACTIVATION to every hit of
/// a hunter trap effect that is neither a melee nor a ranged Spell.
fn trap_activation_bits(spell: &TriggeringSpell) -> u32 {
    if hunter_trap_effect(spell.family_name, spell.family_flags, spell.damage_class) {
        PROC_FLAG_ON_TRAP_ACTIVATION
    } else {
        0
    }
}

pub(crate) fn is_hunter_trap_effect(spell: &crate::Spell) -> bool {
    hunter_trap_effect(spell.family_name, spell.family_flags, spell.damage_class)
}

/// vmangos `Spell::prepareDataForTriggerSystem`: a spell a GameObject casts triggers nothing, but
/// for Explosive and Immolation Trap Effect and Frost Trap Aura.
pub(crate) fn trap_cast_can_trigger(spell: &crate::Spell) -> bool {
    spell.family_name == SPELL_FAMILY_HUNTER
        && spell.family_flags & (HUNTER_FIRE_TRAP_EFFECTS | HUNTER_FROST_TRAP_AURA) != 0
}

// Unit::CalculateMeleeDamage checks damage before absorbs, Aura::PeriodicTick after.
// A direct spell also counts a landed hit whose block or resist removed all damage.
fn taken_damage_bits(hit: &Hit, victim_bits: u32, (result, amount): (u32, u32)) -> u32 {
    if result & PROC_EX_PERIODIC_POSITIVE != 0 {
        return victim_bits;
    }
    let landed = result & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) != 0;
    let damage = amount > 0
        || (!hit.periodic
            && landed
            && (result & PROC_EX_ABSORB != 0
                || hit.spell_id != 0
                || hit.source == HitSource::Ranged));
    if victim_bits != 0 && damage {
        victim_bits | PROC_FLAG_TAKEN_ANY_DAMAGE
    } else {
        victim_bits
    }
}

fn damage_breaks_control(row: &Aura) -> bool {
    row.eff_kind == A_CONTROL && matches!(row.eff_p0, M_ROOT | M_FEAR)
}

fn damage_break_threshold(level: u32) -> u32 {
    if level > 8 {
        25 * level - 150
    } else {
        50
    }
}

fn break_control_on_proc(ctx: &ReducerContext, row: &Aura, hit: &ProcHit) -> AuraProc {
    if hit.result & PROC_EX_PERIODIC_POSITIVE != 0 {
        return AuraProc::Ineligible;
    }
    let Some(target) = crate::pass::unit(ctx, row.target_guid) else {
        return AuraProc::Failed;
    };
    let chance = if row.eff_p0 == M_ROOT {
        hit.amount as f32 / damage_break_threshold(target.level) as f32
    } else {
        let mechanic = triggering_spell(ctx, row.spell_id).map_or(0, |spell| spell.mechanic);
        fear_break_chance(mechanic, target.level, target.is_player(), hit)
    };
    if chance <= 0.0 || (chance < 1.0 && ctx.random::<f32>() >= chance) {
        return AuraProc::Failed;
    }
    let holder = auras_on(ctx, row.target_guid)
        .filter(|aura| aura.spell_id == row.spell_id && aura.caster_guid == row.caster_guid)
        .collect();
    shed_auras(ctx, holder);
    AuraProc::Fired
}

// Unit::HandleRemoveFearByDamageChanceProc uses the damage before mitigation.
fn fear_break_chance(mechanic: u8, level: u32, player: bool, hit: &ProcHit) -> f32 {
    const MECHANIC_TURN: u8 = 23;
    let original = if hit.original_spell_damage == 0 {
        hit.amount
    } else {
        hit.original_spell_damage
    };
    if !matches!(mechanic, MECHANIC_FEAR | MECHANIC_TURN) || original == 0 {
        return 0.0;
    }
    let mut threshold = damage_break_threshold(level);
    if player {
        threshold = (threshold as f32 * 0.333) as u32;
    }
    if hit.victim_bits & PROC_FLAG_TAKE_HARMFUL_PERIODIC != 0 {
        threshold *= 3;
    }
    original as f32 / threshold as f32
}

pub(crate) fn proc_chance_bp(profile: &ProcProfile, side: ProcSide, attack_time_ms: u32) -> u32 {
    let base = if profile.ppm > 0.0 && side == ProcSide::Dealer {
        profile.ppm * attack_time_ms as f32 / PPM_DIVISOR_PCT
    } else {
        f32::from(profile.chance)
    };
    modified_chance_bp(base, profile.chance_mod)
}

pub(super) fn modified_chance_bp(base: f32, (flat, pct): (i32, i32)) -> u32 {
    let chance = base + flat as f32;
    let adjusted = if base == 0.0 {
        chance
    } else {
        chance + chance * pct as f32 / 100.0
    };
    ((adjusted * 100.0) as u32).min(BASIS_POINTS)
}

// SpellMgr::IsSpellProcEventCanTriggeredBy checks the holder before individual effects.
fn event_matches(profile: &ProcProfile, side: ProcSide, hit: &ProcHit) -> bool {
    let bits = hit.bits(side);
    if profile.flags & bits == 0 || (profile.proc_ex ^ hit.result) & PROC_EX_CAST_END != 0 {
        return false;
    }
    if bits & (PROC_FLAG_HEARTBEAT | PROC_FLAG_KILL | PROC_FLAG_ON_TRAP_ACTIVATION) != 0 {
        return true;
    }
    let school = hit
        .spell
        .map_or(SCHOOL_MASK_PHYSICAL, |spell| spell.school_mask);
    if profile.school_mask != 0 && profile.school_mask & school == 0 {
        return false;
    }
    if profile.family_name != 0
        && hit
            .spell
            .is_some_and(|spell| spell.family_name != profile.family_name)
    {
        return false;
    }
    if profile.proc_ex == 0 {
        let periodic_heal =
            bits & (PROC_FLAG_DEAL_HARMFUL_PERIODIC | PROC_FLAG_TAKE_HARMFUL_PERIODIC) != 0
                && hit.result & PROC_EX_PERIODIC_POSITIVE != 0;
        return !periodic_heal && hit.result & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) != 0;
    }
    if profile.proc_ex & PROC_EX_TRIGGER_ALWAYS != 0 {
        return true;
    }
    if profile.proc_ex & PROC_EX_NO_PERIODIC != 0
        && profile.flags & (PROC_FLAG_DEAL_HARMFUL_PERIODIC | PROC_FLAG_TAKE_HARMFUL_PERIODIC) != 0
    {
        return false;
    }
    profile.proc_ex & hit.result != 0
}

// An explicit effect mask replaces CanProcFrom's active-hit requirement.
fn effect_matches(profile: &ProcProfile, hit: &ProcHit) -> bool {
    let ranged_auto_repeat = hit.dealer_bits & PROC_FLAG_SUCCESSFUL_RANGED_HIT != 0
        || hit.victim_bits & PROC_FLAG_TAKEN_RANGED_HIT != 0;
    if let Some(spell) = hit.spell {
        if profile.family_flags != 0 {
            return profile.family_flags & spell.family_flags != 0;
        }
    } else if !ranged_auto_repeat {
        return true;
    }
    if profile.proc_ex & PROC_EX_TRIGGER_ALWAYS != 0 {
        return true;
    }
    if profile.proc_ex == 0 {
        return hit.amount > 0 && hit.result & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) != 0;
    }
    hit.amount > 0
        || profile.proc_ex & (PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT) & hit.result == 0
        || profile.proc_ex & PROC_EX_NO_DAMAGE & hit.result != 0
}

#[cfg(test)]
fn decide(
    profile: &ProcProfile,
    side: ProcSide,
    hit: &ProcHit,
    now_micros: i64,
    roll_bp: u32,
) -> Option<ProcFire> {
    (event_matches(profile, side, hit)
        && effect_matches(profile, hit)
        && profile.ready_micros <= now_micros
        && roll_bp < proc_chance_bp(profile, side, hit.attack_time_ms))
    .then(|| fire_of(profile))
}

fn fire_of(profile: &ProcProfile) -> ProcFire {
    let limited = profile.charges > 0;
    let charges_left = if limited { profile.charges - 1 } else { 0 };
    ProcFire {
        charges_left,
        remove_buff: limited && charges_left == 0,
    }
}

const FEAR_WARD: u32 = 6346;
// vmangos SharedDefines.h MECHANIC_FEAR.
const MECHANIC_FEAR: u8 = 5;

// vmangos IsTriggeredAtSpellProcEvent decides Fear Ward before its proc event: it fires on a
// spell of mechanic fear taken, with no roll and whatever the result, and on nothing else.
fn fear_ward_decide(profile: &ProcProfile, hit: &ProcHit) -> Option<ProcFire> {
    hit.spell
        .is_some_and(|spell| spell.mechanic == MECHANIC_FEAR)
        .then(|| fire_of(profile))
}

// vmangos Aura::HandleAddModifier gives Shadow Trance and Netherwind Focus one charge.
const ONE_CHARGE_MODIFIERS: [u32; 2] = [17941, 22008];

/// Every Aura Holder carries its spell's profile and base charges (vmangos SpellAuraHolder).
pub(crate) fn frozen_profile(hdr: &Spell, overlay: Option<&SpellProcEvent>) -> ProcProfile {
    let base = ProcProfile {
        flags: hdr.proc_flags,
        chance: hdr.proc_chance,
        charges: if hdr.spell_id == 28200 {
            // Aura::HandleAuraProcTriggerSpell initializes Talisman of Ascendance on apply.
            6
        } else if ONE_CHARGE_MODIFIERS.contains(&hdr.spell_id) {
            1
        } else {
            hdr.proc_charges
        },
        ..ProcProfile::default()
    };
    let Some(o) = overlay else {
        return base;
    };
    ProcProfile {
        flags: if o.proc_flags != 0 {
            o.proc_flags
        } else {
            base.flags
        },
        chance: if o.custom_chance != 0 {
            o.custom_chance
        } else {
            base.chance
        },
        ppm: o.ppm_rate,
        proc_ex: o.proc_ex,
        school_mask: o.school_mask,
        family_name: o.family_name,
        family_flags: o.family_flags,
        icd_ms: o.icd_ms,
        ..base
    }
}

// SpellMgr::LoadSpellChains also reads Talent.dbc. These talents lack spell_chain links.
fn talent_first_rank(id: u32) -> Option<u32> {
    match id {
        15362 | 15363 => Some(14892), // Inspiration
        16235 | 16240 => Some(16176), // Ancestral Healing
        20212..=20215 => Some(20210), // Illumination
        27815 | 27816 => Some(27811), // Blessed Recovery
        29075 | 29076 => Some(29074), // Master of Elements
        29444..=29447 => Some(29441), // Magic Absorption
        25988 => Some(9799),          // Eye for an Eye
        20235 => Some(20234),         // Improved Lay on Hands
        18073 => Some(18096),
        18095 => Some(18094),
        12487 | 12488 => Some(11185),
        _ => ignite_fraction(id).map(|_| IGNITE_RANK_ONE),
    }
}

// vmangos keys a proc event on the first rank and gives it to every higher rank without its own.
// The caster's SPELLMOD_CHARGES modifiers add to the charges, as SpellAuraHolder's constructor does.
pub(crate) fn freeze_profile(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster_guid: u64,
    effect_index: u8,
) -> ProcProfile {
    let events = ctx.db.game_spell_proc_event();
    let overlay = events.spell_id().find(hdr.spell_id).or_else(|| {
        let first =
            talent_first_rank(hdr.spell_id).unwrap_or_else(|| super::first_rank(ctx, hdr.spell_id));
        events.spell_id().find(first)
    });
    let mut profile = frozen_profile(hdr, overlay.as_ref());
    if let Some(event) = overlay.filter(|event| event.effect_masks) {
        profile.family_flags = match effect_index {
            0 => event.mask_0,
            1 => event.mask_1,
            2 => event.mask_2,
            _ => event.family_flags,
        };
    }
    if hdr.spell_id == 28200 {
        return profile;
    }
    let (flat, pct) = super::spell_mod(ctx, caster_guid, SPELLMOD_OP_CHARGES, hdr);
    ProcProfile {
        charges: super::apply_spell_mod(u32::from(profile.charges), flat, pct)
            .min(u32::from(u8::MAX)) as u8,
        ..profile
    }
}

pub(crate) fn run_proc_pass(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    hit: &Hit,
    target_survived: bool,
    (dealt, absorbed): (u32, u32),
) {
    let mut hit = *hit;
    if hit.spell_id == 0 {
        hit.original_spell_damage = dealt.saturating_add(absorbed);
    }
    fire_aura_procs(
        ctx,
        attacker_guid,
        target_guid,
        &hit,
        (landed_result(&hit, absorbed), dealt),
        Victim::direct(target_survived),
    );
}

// Unit::ProcSkillsAndReactives uses the attack type and the spell's equipment requirement.
fn practice_hand(hit: &Hit, header: Option<&Spell>) -> Option<HitSource> {
    if hit.periodic {
        return None;
    }
    if hit.spell_id == 0 {
        return hit.source.is_weapon().then_some(hit.source);
    }
    let header = header?;
    if header.equipped_item_class != i32::from(item_class::WEAPON) {
        return None;
    }
    let (dealer, _) = spell_hit_bits(hit, header);
    let dealer = secondary_target_dealer_bits(hit, dealer);
    if dealer & (PROC_FLAG_SUCCESSFUL_RANGED_HIT | PROC_FLAG_DEAL_RANGED_ABILITY) != 0 {
        Some(HitSource::Ranged)
    } else if dealer & (PROC_FLAG_SUCCESSFUL_MELEE_HIT | PROC_FLAG_SUCCESSFUL_MELEE_SPELL_HIT) != 0
    {
        Some(if hit.source == HitSource::OffHand {
            HitSource::OffHand
        } else {
            HitSource::MainHand
        })
    } else {
        None
    }
}

pub(crate) fn practice_attack(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    hit: &Hit,
) {
    if !attacker.is_player() && !target.is_player() {
        return;
    }
    let header = triggering_spell(ctx, hit.spell_id);
    let Some(hand) = practice_hand(hit, header.as_ref()) else {
        return;
    };
    if attacker.is_player() && crate::loot::tag::controlling_character(ctx, target.guid).is_none() {
        crate::skill::gain_weapon_skill(ctx, attacker, hand);
    } else if target.is_player()
        && crate::loot::tag::controlling_character(ctx, attacker.guid).is_none()
    {
        crate::skill::gain_defense_skill(ctx, target, attacker);
    }
}

// Damage and absorbs practice in apply_hit. A cast also reports its initial
// weapon roll here, before its damage lands, so a normal roll alone is insufficient.
fn practices_without_damage(result: u32, dealt: u32, absorbed: u32) -> bool {
    dealt == 0
        && absorbed == 0
        && result & (PROC_EX_MISS | PROC_EX_DODGE | PROC_EX_PARRY | PROC_EX_RESIST | PROC_EX_BLOCK)
            != 0
}

/// The proc pass of a weapon swing or ability that dealt no damage: missed, resisted, dodged, parried,
/// fully blocked or fully absorbed. `dealt` is the damage that landed and `absorbed` the damage
/// absorbs took; a landed hit has had its pass already.
pub(crate) fn run_unlanded_proc_pass(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    hit: &Hit,
    outcome: AttackOutcome,
    (dealt, absorbed): (u32, u32),
) {
    if let Some(result) = unlanded_result(outcome, hit, dealt, absorbed) {
        let mut hit = *hit;
        if hit.original_spell_damage == 0 {
            hit.original_spell_damage = absorbed;
        }
        if practices_without_damage(result, dealt, absorbed) {
            let units = ctx.db.game_world_entity();
            if let (Some(attacker), Some(target)) = (
                units.guid().find(attacker_guid),
                units.guid().find(target_guid),
            ) {
                practice_attack(ctx, &attacker, &target, &hit);
            }
        }
        fire_aura_procs(
            ctx,
            attacker_guid,
            target_guid,
            &hit,
            (result, 0),
            Victim::Alive,
        );
    }
}

// Spell::prepareDataForTriggerSystem retries these families even for aura, item and object casts.
pub(super) fn trigger_exception(spell: &Spell) -> bool {
    match spell.family_name {
        3 => spell.family_flags & 0x0020_0080 != 0, // Arcane Missiles, Blizzard
        5 => spell.family_flags & 0x60 != 0,        // Rain of Fire, Hellfire
        SPELL_FAMILY_PRIEST => spell.family_flags & 0x0208_0000 != 0, // Touch of Weakness, Devouring Plague
        SPELL_FAMILY_HUNTER => trap_cast_can_trigger(spell),
        10 => {
            // Seal of Command, Eye for an Eye, Holy Shock. The header omits SpellIconID,
            // so use the build 5875 paladin rows with icon 25 and no family flags.
            matches!(spell.spell_id, 20424 | 25997)
                || spell.family_flags & 0x0020_0000 != 0
                || (spell.family_flags == 0
                    && matches!(spell.spell_id, 20224 | 20225 | 20330..=20332 | 25713 | 25735..=25742))
        }
        _ => false,
    }
}

pub(super) fn cast_can_trigger(
    origin: CastOrigin,
    item: bool,
    spell: &Spell,
    harmful: bool,
) -> bool {
    let allowed = if item || matches!(origin, CastOrigin::ChanceOnHit) {
        harmful
    } else {
        match origin {
            CastOrigin::Trap => false,
            CastOrigin::AuraTriggered { .. } => {
                spell.attributes_ex_3 & super::tables::SPELL_ATTR_EX3_NOT_A_PROC != 0
            }
            _ => true,
        }
    };
    allowed || trigger_exception(spell)
}

fn is_dispel(spell: &LoadedSpell) -> bool {
    spell
        .effects
        .iter()
        .any(|e| e.kind == lyracore_shared::spell::taxonomy::E_DISPEL)
}

fn no_damage_bits(hit: &Hit, spell: &LoadedSpell, harmful: bool) -> (u32, u32) {
    use lyracore_shared::spell::taxonomy::PERIODIC_PERCENT_OF_MAX;
    let hdr = &spell.header;
    let (dealer, victim) = if harmful && is_dispel(spell) {
        (
            PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT,
            PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
        )
    } else if harmful || matches!(hdr.damage_class, DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED) {
        spell_hit_bits(hit, hdr)
    } else {
        // SpellInternal::IsHealSpell includes Holy Light and Flash of Light by family.
        let heal = (hdr.family_name == 10 && hdr.family_flags & 0xc000_0000 != 0)
            || spell.effects.iter().any(|e| {
                matches!(e.kind, E_HEAL | E_HEAL_MAX_HEALTH)
                    || (e.kind == A_PERIODIC_HEAL && e.p1 != PERIODIC_PERCENT_OF_MAX)
            });
        if heal {
            (PROC_FLAG_DEAL_HELPFUL_SPELL, PROC_FLAG_TAKE_HELPFUL_SPELL)
        } else {
            (
                PROC_FLAG_DEAL_HELPFUL_ABILITY,
                PROC_FLAG_TAKE_HELPFUL_ABILITY,
            )
        }
    };
    suppress_cast_procs(hdr, (secondary_target_dealer_bits(hit, dealer), victim))
}

fn suppress_cast_procs(spell: &Spell, (dealer, victim): (u32, u32)) -> (u32, u32) {
    (
        if spell.attributes_ex_3 & SUPPRESS_CASTER_PROCS != 0 {
            0
        } else {
            dealer
        },
        if spell.attributes_ex_3 & SUPPRESS_TARGET_PROCS != 0 {
            0
        } else {
            victim
        },
    )
}

pub(super) enum CastHit {
    Refused(u32),
    Landed(u8),
}

// Spell::DoAllEffectOnTarget passes one point to CanProcFrom for certain active
// casts. It never deals that point or sets TAKE_ANY_DAMAGE. Direct hits and heals
// already have a pass of their own. Hunter traps have a separate activation pass.
fn landed_proc_amount(spell: &LoadedSpell, landed: u8) -> Option<u32> {
    use lyracore_shared::spell::taxonomy::{E_DISPEL, P_MANA_SHIELD_MASK};
    if landed == 0 || is_hunter_trap_effect(&spell.header) {
        return None;
    }
    let mut active = spell.header.family_name == 3 && spell.header.family_flags == 0x40800;
    for e in &spell.effects {
        if landed & (1 << e.effect_index) == 0 {
            continue;
        }
        match e.kind {
            E_DAMAGE | E_WEAPON_STRIKE | E_FINISHER_DAMAGE | E_POWER_BURN | E_HEAL
            | E_HEAL_MAX_HEALTH => return None,
            E_SCRIPTED if e.p1 == 75 => return None, // Heal Mechanical
            A_PERIODIC_DAMAGE | A_PERIODIC_HEAL | E_DISPEL => active = true,
            A_ABSORB if e.p0_kind != P_MANA_SHIELD_MASK => active = true,
            _ => {}
        }
    }
    Some(u32::from(active))
}

// Unit::DealDamage credits procs to the fatal blow, independently of the loot tag.
// Player::IsHonorOrXPTarget excludes grey opponents, pets, totems and no-reward creatures.
pub(crate) fn killing_blow(
    ctx: &ReducerContext,
    killer: u64,
    victim: &WorldEntity,
    eligible: bool,
) {
    if killer == 0 || killer == victim.guid {
        return;
    }
    let Some(unit) = crate::pass::unit(ctx, killer) else {
        return;
    };
    let earns_kill = !unit.is_player()
        || (eligible
            && !crate::creatures::pet::is_pet_guid(victim.guid, victim.owner_guid)
            && !crate::combat::is_totem(ctx, victim)
            && !crate::xp::is_grey_kill(unit.level, victim.level));
    fire_procs_for_bits(
        ctx,
        (killer, victim.guid),
        &Hit::weapon(HitSource::MainHand, false),
        None,
        (
            if earns_kill { PROC_FLAG_KILL } else { 0 },
            PROC_FLAG_HEARTBEAT,
        ),
        (0, 0),
        Victim::Alive,
    );
}

pub(super) fn heartbeat(ctx: &ReducerContext, guid: u64) {
    fire_procs_for_bits(
        ctx,
        (guid, guid),
        &Hit::weapon(HitSource::MainHand, false),
        None,
        (0, PROC_FLAG_HEARTBEAT),
        (0, 0),
        Victim::Alive,
    );
}

fn cast_end_result(miss: Option<u8>, crit: bool) -> u32 {
    let result = match miss {
        Some(CAST_MISS_NONE) if crit => PROC_EX_CRITICAL_HIT,
        Some(CAST_MISS_NONE) => PROC_EX_NORMAL_HIT,
        Some(CAST_MISS_MISS) => PROC_EX_MISS,
        Some(CAST_MISS_RESIST) => PROC_EX_RESIST,
        Some(CAST_MISS_DODGE) => PROC_EX_DODGE,
        Some(CAST_MISS_PARRY) => PROC_EX_PARRY,
        Some(CAST_MISS_BLOCK) => PROC_EX_BLOCK,
        Some(CAST_MISS_EVADE) => PROC_EX_EVADE,
        Some(CAST_MISS_IMMUNE | CAST_MISS_IMMUNE2) => PROC_EX_IMMUNE,
        Some(CAST_MISS_REFLECT) => PROC_EX_REFLECT,
        _ => 0,
    };
    PROC_EX_CAST_END | result
}

/// Spell::cast raises a caster-only event before effects, even without a unit target.
/// Request a crit roll only if a holder needs this phase and reuse it for the hit.
pub(super) fn cast_end(
    ctx: &ReducerContext,
    units: (u64, u64),
    spell: &LoadedSpell,
    harmful: bool,
    miss: Option<u8>,
    roll_crit: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    let mut hit = Hit::spell(HitSource::Spell, spell.header.spell_id, false);
    hit.original_spell_damage = 1;
    let dealer = no_damage_bits(&hit, spell, harmful).0;
    if dealer == 0
        || !auras_on(ctx, units.0)
            .any(|a| a.proc_flags & dealer != 0 && a.proc_ex & PROC_EX_CAST_END != 0)
    {
        return None;
    }
    let crit = if miss == Some(CAST_MISS_NONE) {
        roll_crit()
    } else {
        None
    };
    fire_procs_for_bits(
        ctx,
        units,
        &hit,
        Some(TriggeringSpell::of(&spell.header)),
        (dealer, 0),
        (cast_end_result(miss, crit.unwrap_or(false)), 1),
        Victim::Alive,
    );
    crit
}

/// A refusal or a spell landing without direct damage needs its own proc pass. A normal
/// result here must leave TAKE_ANY_DAMAGE clear.
pub(super) fn run_no_damage_cast_pass(
    ctx: &ReducerContext,
    units: (u64, u64),
    spell: &LoadedSpell,
    harmful: bool,
    secondary: bool,
    event: CastHit,
) {
    let (result, amount) = match event {
        CastHit::Refused(result) => (result, 0),
        CastHit::Landed(mask) => {
            let Some(amount) = landed_proc_amount(spell, mask) else {
                return;
            };
            (PROC_EX_NORMAL_HIT, amount)
        }
    };
    let mut hit = Hit::spell(HitSource::Spell, spell.header.spell_id, false);
    if secondary {
        hit = hit.as_secondary_target();
    }
    let harmful = if is_dispel(spell) {
        crate::pass::unit(ctx, units.0)
            .zip(crate::pass::unit(ctx, units.1))
            .is_some_and(|(caster, target)| {
                matches!(
                    crate::combat::relation(ctx, &caster, &target),
                    crate::combat::Relation::Hostile
                )
            })
    } else {
        harmful
    };
    let bits = no_damage_bits(&hit, spell, harmful);
    if bits != (0, 0) {
        fire_procs_for_bits(
            ctx,
            units,
            &hit,
            Some(TriggeringSpell::of(&spell.header)),
            bits,
            (result, amount),
            Victim::Alive,
        );
    }
}

// SpellCaster::SpellHitResult raises an active victim proc when a spell reflects.
pub(super) fn reflected_spell(ctx: &ReducerContext, caster: u64, target: u64, spell: &Spell) {
    let mut hit = Hit::spell(HitSource::Spell, spell.spell_id, false);
    hit.original_spell_damage = 1;
    fire_procs_for_bits(
        ctx,
        (caster, target),
        &hit,
        Some(TriggeringSpell::of(spell)),
        (0, PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT),
        (PROC_EX_REFLECT, 1),
        Victim::Alive,
    );
}

/// vmangos `HunterFrostTrapAuraScript::OnPeriodicTrigger`: each periodic trigger of the area's
/// Aura raises PROC_FLAG_ON_TRAP_ACTIVATION, as a normal hit of the Aura's Spell, for the area's
/// caster against the unit inside.
pub(crate) fn run_trap_activation_proc_pass(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
    spell_id: u32,
) {
    fire_procs_for_bits(
        ctx,
        (caster_guid, unit_guid),
        &Hit::spell(HitSource::Spell, spell_id, false),
        triggering_spell(ctx, spell_id)
            .as_ref()
            .map(TriggeringSpell::of),
        (PROC_FLAG_ON_TRAP_ACTIVATION, 0),
        (PROC_EX_NORMAL_HIT, 1),
        Victim::Alive,
    );
}

/// The periodic ticks of one Aura pass, whose procs fire once the pass has dealt them all.
pub(crate) struct PeriodicHits(Vec<PeriodicHit>);

enum Victim {
    Dead,
    Alive,
    Tick { crossing: bool },
}
impl Victim {
    fn direct(alive: bool) -> Self {
        if alive {
            Self::Alive
        } else {
            Self::Dead
        }
    }
}

struct PeriodicHit {
    caster_guid: u64,
    target_guid: u64,
    hit: Hit,
    damage: u32,
    result: u32,
    crossing: bool,
}

impl PeriodicHits {
    pub(crate) fn new() -> Self {
        Self(Vec::new())
    }

    /// Sample health at this tick, before any other tick acts on the same unit.
    pub(crate) fn note(
        &mut self,
        caster_guid: u64,
        target_guid: u64,
        hit: Hit,
        damage: u32,
        health: u32,
        maximum: u32,
    ) {
        self.0.push(PeriodicHit {
            caster_guid,
            target_guid,
            hit,
            damage,
            result: PROC_EX_NORMAL_HIT,
            crossing: crosses_fifth(health.saturating_sub(damage), maximum, damage.min(health)),
        });
    }

    pub(super) fn note_heal(&mut self, aura: &Aura, hit: Hit, effective: u32, full: bool) {
        self.0.push(PeriodicHit {
            caster_guid: aura.caster_guid,
            target_guid: aura.target_guid,
            hit,
            damage: if full { 1 } else { effective },
            result: PROC_EX_NORMAL_HIT | PROC_EX_PERIODIC_POSITIVE,
            crossing: false,
        });
    }

    pub(super) fn note_burn(
        &mut self,
        aura: &Aura,
        hit: Hit,
        damage: u32,
        absorbed: u32,
        health: u32,
        maximum: u32,
    ) {
        self.0.push(PeriodicHit {
            caster_guid: aura.caster_guid,
            target_guid: aura.target_guid,
            hit,
            damage,
            result: landed_result(&hit, absorbed),
            crossing: crosses_fifth(health.saturating_sub(damage), maximum, damage.min(health)),
        });
    }

    /// Each unit's Auras are read once a pass to skip a tick no proc Aura can match.
    pub(crate) fn fire(self, ctx: &ReducerContext, killed: impl Fn(u64) -> bool) {
        let mut carried_flags: std::collections::HashMap<u64, u32> =
            std::collections::HashMap::new();
        let mut proc_flags_on = |guid: u64| {
            *carried_flags
                .entry(guid)
                .or_insert_with(|| auras_on(ctx, guid).fold(0, |bits, a| bits | a.proc_flags))
        };
        for tick in self.0 {
            let (dealer_bits, victim_bits) = hit_bits(&tick.hit);
            let outcome = (tick.result, tick.damage);
            let victim_bits = taken_damage_bits(&tick.hit, victim_bits, outcome);
            if proc_flags_on(tick.caster_guid) & dealer_bits == 0
                && proc_flags_on(tick.target_guid) & victim_bits == 0
            {
                continue;
            }
            fire_aura_procs(
                ctx,
                tick.caster_guid,
                tick.target_guid,
                &tick.hit,
                outcome,
                if killed(tick.target_guid) {
                    Victim::Dead
                } else {
                    Victim::Tick {
                        crossing: tick.crossing,
                    }
                },
            );
        }
    }
}

pub(crate) const DAMAGE_CLASS_MAGIC: u8 = 1;

pub(crate) const DAMAGE_CLASS_MELEE: u8 = 2;

pub(crate) const DAMAGE_CLASS_RANGED: u8 = 3;

/// vmangos rolls a PPM proc with the attack type of the hit, and a ranged spell's is RANGED.
fn proc_attack(source: HitSource, damage_class: Option<u8>) -> HitSource {
    if damage_class == Some(DAMAGE_CLASS_RANGED) {
        HitSource::Ranged
    } else {
        source
    }
}

fn fire_aura_procs(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    hit: &Hit,
    outcome: (u32, u32),
    victim: Victim,
) {
    let base = hit_bits(hit);
    if base == (0, 0) {
        return;
    }
    let spell = triggering_spell(ctx, hit.spell_id);
    let (dealer_bits, victim_bits) = spell.as_ref().map_or(base, |s| spell_hit_bits(hit, s));
    let dealer_bits = secondary_target_dealer_bits(hit, dealer_bits);
    let victim_bits = taken_damage_bits(hit, victim_bits, outcome);
    let bits = if let Some(spell) = spell.as_ref().filter(|_| !hit.periodic) {
        suppress_cast_procs(spell, (dealer_bits, victim_bits))
    } else {
        (dealer_bits, victim_bits)
    };
    fire_procs_for_bits(
        ctx,
        (attacker_guid, target_guid),
        hit,
        spell.as_ref().map(TriggeringSpell::of),
        bits,
        outcome,
        victim,
    );
}

/// SpellCaster::UpdatePendingProcs keeps the hit, not the victim or its aura rows.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingVictimProc {
    hit: ProcHit,
    hit_micros: i64,
    life: u64,
    map: u32,
    instance: u64,
}

fn defer_victim(victim: &Victim, bits: u32) -> bool {
    !matches!(victim, Victim::Dead) && bits & PROC_FLAG_TAKEN_ANY_DAMAGE != 0
}

impl PendingVictimProc {
    pub(super) fn fire(self, ctx: &ReducerContext, caster: &WorldEntity, guid: u64) {
        if caster.world_entry_micros > self.hit_micros
            || !crate::helpers::in_same_partition(caster, self.map, self.instance)
            || crate::creatures::current_life_seq(ctx, guid) != self.life
            || !ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|unit| {
                    !unit.dead
                        && unit.world_entry_micros <= self.hit_micros
                        && crate::helpers::in_same_partition(&unit, self.map, self.instance)
                })
        {
            return;
        }
        let holders = proc_holders_at(ctx, guid, self.hit.victim_bits, |a| {
            a.caster_guid != caster.guid
                || a.applied_at.to_micros_since_unix_epoch() < self.hit_micros
        });
        let now = crate::time::now(ctx).to_micros_since_unix_epoch();
        crate::native::aura::relay_scope(ctx, || {
            for holder in holders {
                fire_holder(ctx, &holder, ProcSide::Victim, caster.guid, &self.hit, now);
            }
        });
    }
}

#[test]
fn damage_victim_checks_share_the_next_proc_update_and_skip_kills() {
    use super::delayed_script::{next_unit_update, PROC_INTERVAL};
    assert_eq!(next_unit_update(30_000, 830_000, PROC_INTERVAL), 800_000);
    assert_eq!(next_unit_update(30_000, 830_001, PROC_INTERVAL), 799_999);
    assert_eq!(next_unit_update(30_000, 1_629_999, PROC_INTERVAL), 1);
    assert!(defer_victim(&Victim::Alive, PROC_FLAG_TAKEN_ANY_DAMAGE));
    assert!(defer_victim(
        &Victim::Tick { crossing: true },
        PROC_FLAG_TAKEN_ANY_DAMAGE
    ));
    assert!(!defer_victim(&Victim::Dead, PROC_FLAG_TAKEN_ANY_DAMAGE));
    assert!(!defer_victim(&Victim::Alive, PROC_FLAG_HEARTBEAT));
}

fn fire_procs_for_bits(
    ctx: &ReducerContext,
    (attacker_guid, target_guid): (u64, u64),
    hit: &Hit,
    spell: Option<TriggeringSpell>,
    (dealer_bits, victim_bits): (u32, u32),
    (result, amount): (u32, u32),
    victim: Victim,
) {
    // Triggered Casts can change aura rows, so snapshot all candidates before firing any.
    let mut candidates: Vec<(Vec<Aura>, ProcSide, u64)> = Vec::new();
    // Guid zero targets the Carrier, so a missing Counterparty must not trigger a cast.
    if in_world(ctx, target_guid) {
        for holder in proc_holders(ctx, attacker_guid, dealer_bits) {
            candidates.push((holder, ProcSide::Dealer, target_guid));
        }
    }
    let delayed = defer_victim(&victim, victim_bits);
    if !delayed && !matches!(victim, Victim::Dead) && in_world(ctx, attacker_guid) {
        for holder in proc_holders(ctx, target_guid, victim_bits) {
            candidates.push((holder, ProcSide::Victim, attacker_guid));
        }
    }
    if !delayed && candidates.is_empty() {
        return;
    }
    let attack = if dealer_bits & PROC_FLAG_SUCCESSFUL_OFFHAND_HIT != 0 {
        HitSource::OffHand
    } else if (dealer_bits & (PROC_FLAG_SUCCESSFUL_RANGED_HIT | PROC_FLAG_DEAL_RANGED_ABILITY)) != 0
        || victim_bits & (PROC_FLAG_TAKEN_RANGED_HIT | PROC_FLAG_TAKE_RANGED_ABILITY) != 0
    {
        HitSource::Ranged
    } else {
        proc_attack(hit.source, spell.map(|spell| spell.damage_class))
    };
    let attacker = crate::pass::unit(ctx, attacker_guid);
    let proc_hit = ProcHit {
        dealer_bits,
        victim_bits,
        spell,
        result,
        amount,
        tick_crossing: None,
        original_spell_damage: hit.original_spell_damage,
        attack_slot: match attack {
            HitSource::OffHand => equip_slot::OFFHAND,
            HitSource::Ranged => equip_slot::RANGED,
            _ => equip_slot::MAINHAND,
        },
        attack_time_ms: attacker
            .as_ref()
            .map_or(0, |a| crate::combat::attack_time(ctx, a, attack)),
    };
    let victim_hit = ProcHit {
        tick_crossing: match victim {
            Victim::Tick { crossing } => Some(crossing),
            _ => None,
        },
        result: victim_result(hit, result),
        ..proc_hit
    };
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    if delayed {
        if let Some(unit) = attacker {
            super::delayed_script::SpellAction::VictimProc(PendingVictimProc {
                hit: victim_hit,
                hit_micros: now_micros,
                life: crate::creatures::current_life_seq(ctx, target_guid),
                map: unit.map_id,
                instance: unit.instance_id,
            })
            .queue(ctx, attacker_guid, target_guid);
        }
    }
    crate::native::aura::relay_scope(ctx, || {
        for (holder, side, counterparty_guid) in candidates {
            let side_hit = match side {
                ProcSide::Dealer => &proc_hit,
                ProcSide::Victim => &victim_hit,
            };
            fire_holder(ctx, &holder, side, counterparty_guid, side_hit, now_micros);
        }
    });
}

// vmangos ProcDamageAndSpellFor: a Character that sat to force a white swing's crit gains no
// crit proc from it; the attacker's procs, queued strikes and Spells keep the crit.
fn victim_result(hit: &Hit, result: u32) -> u32 {
    if hit.seated_victim && hit.spell_id == 0 {
        result & !PROC_EX_CRITICAL_HIT
    } else {
        result
    }
}

/// vmangos SpellAuraProcResult: whether one effect of a triggered Aura Holder fired.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AuraProc {
    Ineligible,
    Fired,
    Failed,
}

/// The carried spell's fields that the aura-type handlers read.
#[derive(Clone, Copy, Debug, Default)]
struct HolderSpell {
    family_name: u8,
    family_flags: u64,
    attributes: u32,
    visual_id: u32,
}

impl From<&Spell> for HolderSpell {
    fn from(hdr: &Spell) -> Self {
        Self {
            family_name: hdr.family_name,
            family_flags: hdr.family_flags,
            attributes: hdr.attributes,
            visual_id: hdr.visual_id,
        }
    }
}

fn holder_allows(row: &Aura, attributes_ex_3: u32, hit: &ProcHit) -> bool {
    // UnitAuraProcHandler rejects Improved Sap. Its chance is handled at cast time.
    if super::control::improved_sap_chance(row.spell_id).is_some() {
        return false;
    }
    if attributes_ex_3 & ONLY_PROC_ON_CASTER != 0 && row.target_guid != row.caster_guid {
        return false;
    }
    // Unit::ProcDamageAndSpellFor skips same-spell holders before the proc-event predicate.
    hit.spell.is_none_or(|spell| spell.spell_id != row.spell_id)
}

fn required_slot(hdr: &Spell, attack_slot: u8) -> Option<u8> {
    if hdr.attributes_ex_3 & NO_PROC_EQUIP_REQUIREMENT != 0 {
        return None;
    }
    match u8::try_from(hdr.equipped_item_class).ok()? {
        item_class::WEAPON => Some(attack_slot),
        item_class::ARMOR => Some(equip_slot::OFFHAND),
        _ => None,
    }
}

fn equipment_allows(ctx: &ReducerContext, guid: u64, hdr: &Spell, attack_slot: u8) -> bool {
    let Some(slot) = required_slot(hdr, attack_slot) else {
        return true;
    };
    // Unit::CanUseEquippedWeapon checks disarm only for BASE_ATTACK.
    if hdr.equipped_item_class == i32::from(item_class::WEAPON)
        && !super::chance_on_hit::holds_weapon(crate::form::combat_profile(ctx, guid), slot, || {
            super::is_disarmed(ctx, guid)
        })
    {
        return false;
    }
    let Some(item) = crate::items::item_in_slot(ctx, guid, slot) else {
        return false;
    };
    let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
        return false;
    };
    !crate::items::item_is_broken(&template, &item)
        && i32::from(template.class) == hdr.equipped_item_class
        && hdr.equipped_item_subclass_mask
            & 1u32.checked_shl(u32::from(template.subclass)).unwrap_or(0)
            != 0
}

fn modifier_owner(ctx: &ReducerContext, unit: &crate::WorldEntity) -> Option<u64> {
    if unit.is_player() {
        return Some(unit.guid);
    }
    (unit.has_character_owner()
        && (crate::creatures::pet::is_pet_guid(unit.guid, unit.owner_guid)
            || crate::combat::is_totem(ctx, unit)))
    .then_some(unit.owner_guid)
}

// SpellInternal::IsSpellAppliesPeriodicAura excludes mixed direct and periodic spells.
fn periodic_only(effects: impl Iterator<Item = SpellEffect>) -> bool {
    let mut periodic = false;
    for effect in effects {
        match effect.kind {
            E_TRIGGER if effect.period_ms != 0 => periodic = true,
            E_DAMAGE
            | E_POWER_BURN
            | E_HEAL
            | lyracore_shared::spell::taxonomy::E_DRAIN_HAPPINESS => return false,
            A_PERIODIC_DAMAGE
            | A_PERIODIC_HEAL
            | A_PERIODIC_ENERGIZE
            | A_PERIODIC_TRIGGER
            | A_PERIODIC_SELF_TRIGGER => periodic = true,
            _ => {}
        }
    }
    periodic
}

// vmangos Unit::IsTriggeredAtSpellProcEvent, called from ProcDamageAndSpellFor, rolls each
// Aura Holder once; Unit::HandleTriggers then runs every effect and spends at most one charge.
fn fire_holder(
    ctx: &ReducerContext,
    holder: &[Aura],
    side: ProcSide,
    counterparty_guid: u64,
    hit: &ProcHit,
    now_micros: i64,
) {
    use super::cast::depth::ActiveHolder;

    let row = &holder[0];
    // Reserve the holder across synchronous child casts while its charge result is pending.
    if ActiveHolder::contains(
        ctx.timestamp,
        row.target_guid,
        row.caster_guid,
        row.spell_id,
    ) {
        return;
    }
    let header = ctx.db.game_spell().spell_id().find(row.spell_id);
    if !holder_allows(
        row,
        header.as_ref().map_or(0, |hdr| hdr.attributes_ex_3),
        hit,
    ) {
        return;
    }
    let mut profile = holder_profile(holder);
    if (profile.proc_ex ^ hit.result) & PROC_EX_CAST_END != 0 {
        return;
    }
    let cooldown_on_failure = header
        .as_ref()
        .is_some_and(|spell| spell.attributes_ex_2 & PROC_COOLDOWN_ON_FAILURE != 0);
    if cooldown_on_failure
        && !crate::items::equip::spell_ready(
            ctx,
            row.target_guid,
            row.spell_id,
            header.as_ref().map_or(0, |spell| spell.category),
        )
    {
        return;
    }
    let fear_ward = row.spell_id == FEAR_WARD && side == ProcSide::Victim;
    let decision = if fear_ward {
        fear_ward_decide(&profile, hit)
    } else {
        if profile.proc_ex & (PROC_EX_NO_PERIODIC | PROC_EX_TRIGGER_ALWAYS) == PROC_EX_NO_PERIODIC
            && hit.bits(side)
                & (PROC_FLAG_ON_TRAP_ACTIVATION | PROC_FLAG_HEARTBEAT | PROC_FLAG_KILL)
                == 0
            && hit.spell.is_some_and(|spell| {
                periodic_only(
                    ctx.db
                        .game_spell_effect()
                        .by_spell()
                        .filter(&spell.spell_id),
                )
            })
        {
            return;
        }
        if let Some(hdr) = header.as_ref() {
            // IsTriggeredAtSpellProcEvent checks before rolling, including the last extra swing.
            if holder.iter().any(|effect| is_flurry(effect, hdr.visual_id))
                && crate::combat::has_extra_attacks(ctx, row.target_guid)
            {
                return;
            }
            let Some(unit) = ctx.db.game_world_entity().guid().find(row.target_guid) else {
                return;
            };
            if hdr.attributes_ex_3 & ONLY_PROC_OUTDOORS != 0
                && crate::mount::indoors_for_passive(ctx, unit.guid)
            {
                return;
            }
            if side == ProcSide::Dealer
                && unit.is_player()
                && !equipment_allows(ctx, unit.guid, hdr, hit.attack_slot)
            {
                return;
            }
            if let Some(owner) = modifier_owner(ctx, &unit) {
                profile.chance_mod =
                    super::spell_mod(ctx, owner, SPELLMOD_OP_CHANCE_OF_SUCCESS, hdr);
            }
        }
        if !event_matches(&profile, side, hit) || profile.ready_micros > now_micros {
            return;
        }
        let fire = fire_of(&profile);
        if ctx.random::<u32>() % BASIS_POINTS >= proc_chance_bp(&profile, side, hit.attack_time_ms)
        {
            if cooldown_on_failure {
                super::cast::cooldown::start_spell_cooldown(
                    ctx,
                    row.target_guid,
                    row.spell_id,
                    profile.icd_ms,
                );
            }
            return;
        }
        Some(fire)
    };
    let Some(fire) = decision else {
        return;
    };
    let spell = header.as_ref().map(HolderSpell::from).unwrap_or_default();
    let _holder = ActiveHolder::enter(
        ctx.timestamp,
        row.target_guid,
        row.caster_guid,
        row.spell_id,
    );
    let results: Vec<AuraProc> = holder
        .iter()
        .map(|row| {
            if !fear_ward && !effect_matches(&ProcProfile::of(row), hit) {
                return AuraProc::Ineligible;
            }
            aura_proc(ctx, row, &spell, profile.charges, counterparty_guid, hit)
        })
        .collect();
    if profile.charges == 0 || !spends_charge(spell.attributes, &results) {
        return;
    }
    let fresh: Vec<Aura> = holder
        .iter()
        .filter_map(|row| ctx.db.game_aura().id().find(row.id))
        .collect();
    // A refresh in this invocation refills charges and wins over the pre-refresh count.
    if fresh
        .iter()
        .any(|row| row.applied_at == crate::time::now(ctx))
    {
        return;
    }
    if fire.remove_buff {
        shed_auras(ctx, fresh);
    } else {
        for mut row in fresh {
            row.proc_charges = fire.charges_left;
            row.update(ctx);
        }
    }
}

const SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE: u32 = 0x1;

// vmangos HandleTriggers: an Aura Holder with PROC_FAILURE_BURNS_CHARGE spends only when every
// effect failed, and any other only when none did.
fn spends_charge(attributes: u32, results: &[AuraProc]) -> bool {
    let burns_on_failure = attributes & SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE != 0;
    let mut eligible = results
        .iter()
        .filter(|result| **result != AuraProc::Ineligible)
        .peekable();
    eligible.peek().is_some()
        && eligible.all(|result| (*result == AuraProc::Failed) == burns_on_failure)
}

fn holder_profile(holder: &[Aura]) -> ProcProfile {
    let mut profile = ProcProfile::of(&holder[0]);
    for row in &holder[1..] {
        profile.charges = profile.charges.max(row.proc_charges);
        profile.ready_micros = profile.ready_micros.max(row.proc_ready_micros);
    }
    profile
}

// vmangos AuraProcHandler by aura type, and the spell's AuraScript where LyraCore has one.
fn aura_proc(
    ctx: &ReducerContext,
    row: &Aura,
    spell: &HolderSpell,
    charges: u8,
    counterparty_guid: u64,
    hit: &ProcHit,
) -> AuraProc {
    let raising_spell = hit.spell.map_or(0, |spell| spell.spell_id);
    if set_bonus::handles(row) {
        return set_bonus::fire(ctx, row, spell.family_name, counterparty_guid, hit);
    }
    if spell.family_name == super::shaman::SHAMAN {
        if let Some(fired) = super::shaman::proc_cast(
            ctx,
            row,
            counterparty_guid,
            raising_spell,
            spell.family_flags,
            spell.visual_id,
        ) {
            return if fired {
                AuraProc::Fired
            } else {
                AuraProc::Failed
            };
        }
    }
    if let Some(script) = periodic_class_script(row) {
        let Some(raising) = hit.spell else {
            return AuraProc::Failed;
        };
        let Some(recipient) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(counterparty_guid)
            .filter(|unit| !unit.dead)
        else {
            return AuraProc::Failed;
        };
        let Some(child) = periodic_child(
            script,
            row.amount,
            raising.family_name,
            raising.family_flags,
            recipient.power_type(),
            || ctx.random::<u32>() % 100,
        ) else {
            return AuraProc::Failed;
        };
        return if cast_proc(ctx, row, child, recipient.guid, raising_spell) {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    if let Some(script) = class_script(row) {
        let visual = || triggering_spell(ctx, raising_spell).map(|s| s.visual_id);
        let Some((trigger, target)) = script.cast(row.target_guid, counterparty_guid, visual)
        else {
            return AuraProc::Failed;
        };
        return if living(ctx, counterparty_guid)
            && cast_proc(ctx, row, trigger, target, raising_spell)
        {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    match row.eff_kind {
        A_PROC_TRIGGER | A_PROC_DAMAGE => {
            if !refuses_extra_attacks(ctx, row) && fire_proc(ctx, row, counterparty_guid, hit) {
                AuraProc::Fired
            } else {
                AuraProc::Failed
            }
        }
        A_FLAG if matches!(row.spell_id, 24658 | 24661) => {
            super::dispel::consume_stack(ctx, row.target_guid, row.spell_id + 1);
            AuraProc::Fired
        }
        A_MOD_DAMAGE_DONE_FLAT if row.spell_id == 24659 => {
            let Some(cast) = hit.spell else {
                return AuraProc::Failed;
            };
            if row.eff_p0 & i32::from(cast.school_mask) == 0 || !uses_unstable_power(ctx, cast) {
                return AuraProc::Failed;
            }
            super::dispel::consume_stack(ctx, row.target_guid, row.spell_id);
            AuraProc::Fired
        }
        A_FLAG if SWEEPING_STRIKES.contains(&row.spell_id) || row.spell_id == 13877 => {
            sweeping_strikes(ctx, row, counterparty_guid, raising_spell, hit.amount)
        }
        A_FLAG => dummy_proc(ctx, row, charges, counterparty_guid, hit),
        A_RETALIATE => retaliation_proc(ctx, row, counterparty_guid),
        A_CONTROL if damage_breaks_control(row) => break_control_on_proc(ctx, row, hit),
        _ => effect_proc(row, spell, charges, hit),
    }
}

// Unit::HandleModDamageAuraProc. The four totem visual/icon pairs expand to
// these build-5875 spells. Other summons and utility casts retain the stack.
fn uses_unstable_power(ctx: &ReducerContext, cast: TriggeringSpell) -> bool {
    use lyracore_shared::spell::taxonomy::{E_INSTAKILL, PERIODIC_PERCENT_OF_MAX};
    (cast.family_name == 10 && cast.family_flags & 0xc000_0000 != 0)
        || matches!(cast.spell_id, 1535 | 3599 | 5394 | 6363..=6365 | 6375 | 6377 | 8190
            | 8498 | 8499 | 10437 | 10438 | 10462 | 10463 | 10585..=10587 | 11314 | 11315
            | 15038 | 15787 | 15867 | 22047 | 23419 | 23422 | 27623)
        || ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&cast.spell_id)
            .any(|effect| match effect.kind {
                E_INSTAKILL | E_DAMAGE | E_WEAPON_STRIKE | E_FINISHER_DAMAGE | E_POWER_BURN
                | E_HEAL | E_HEAL_MAX_HEALTH => true,
                A_PERIODIC_DAMAGE => effect.p1 >= 0, // Percent-of-health damage carries -1
                A_PERIODIC_HEAL => effect.p1 != PERIODIC_PERCENT_OF_MAX,
                E_SCRIPTED => effect.p1 == 7, // Environmental damage
                _ => false,
            })
}

const SPELL_FAMILY_PRIEST: u8 = 6;
// vmangos SpellClassMask.h CF_PRIEST_INNER_FIRE.
const FAMILY_FLAG_PRIEST_INNER_FIRE: u64 = 0x2;
// vmangos Unit::HandleHasteAuraProc names Flurry by SpellIconID 108 and SpellVisual 2759.
const FLURRY_VISUAL: u32 = 2759;

// The spell header retains the visual but not the icon. Match the swing haste effect too.
fn is_flurry(row: &Aura, visual_id: u32) -> bool {
    visual_id == FLURRY_VISUAL
        && row.eff_kind == A_MOD_SPEED
        && row.eff_p0 == i32::from(SPEED_SWING)
}

/// The vmangos aura-type handler of a non-Proc effect; `Failed` keeps the charge.
fn effect_proc(row: &Aura, spell: &HolderSpell, charges: u8, hit: &ProcHit) -> AuraProc {
    let school_mask = hit
        .spell
        .map_or(SCHOOL_MASK_PHYSICAL, |spell| spell.school_mask);
    let admitted = match row.eff_kind {
        lyracore_shared::spell::taxonomy::A_REFLECT_SCHOOL => hit
            .spell
            .is_some_and(|spell| row.eff_p0 & i32::from(spell.school_mask) != 0),
        // HandleModDamageAuraProc.
        A_MOD_DAMAGE_DONE_FLAT => row.eff_p0 & i32::from(school_mask) != 0,
        // HandleModResistanceAuraProc: Inner Fire counts only a hit that dealt damage.
        A_MOD_RESISTANCE
            if spell.family_name == SPELL_FAMILY_PRIEST
                && spell.family_flags & FAMILY_FLAG_PRIEST_INNER_FIRE != 0 =>
        {
            hit.amount > 0
        }
        // HandleHasteAuraProc: Flurry's talent applies it again on a crit, so the last charge stays.
        A_MOD_SPEED if is_flurry(row, spell.visual_id) => !(charges <= 1 && hit.crit()),
        // HandleModCastingSpeedNotStackAuraProc: only a spell with a cast time.
        A_MOD_SPEED if row.eff_p0 == i32::from(SPEED_CAST) => {
            hit.spell.is_some_and(|spell| spell.cast_time_ms > 0)
        }
        // HandleMechanicImmuneResistanceAuraProc: only a spell of the immune mechanic. Aura 147
        // has HandleNULLProc, which always fires.
        A_IMMUNITY if row.eff_p0_kind == P_MECHANIC && !is_mechanic_immunity_mask(row.eff_p1) => {
            hit.spell
                .is_some_and(|spell| i32::from(spell.mechanic) == row.eff_p0)
        }
        // HandleModPowerCostSchoolAuraProc: only a spell of the Aura's schools that costs power.
        A_MOD_POWER_COST_FLAT | A_MOD_POWER_COST_PCT => hit
            .spell
            .is_some_and(|spell| spell.has_cost && i32::from(spell.school_mask) & row.eff_p0 != 0),
        _ => true,
    };
    if admitted {
        AuraProc::Fired
    } else {
        AuraProc::Failed
    }
}

const SWEEPING_STRIKES: [u32; 2] = [12292, 18765];
const COMBUSTION: u32 = 11129;
const COMBUSTION_CRIT_BUFF: u32 = 28682;

// MageCombustionBuffScript only links the two removals on explicit cancellation.
pub(super) fn cancel_combustion(ctx: &ReducerContext, owner: u64, cancelled: &mut Vec<Aura>) {
    let buff = lyracore_package_delta::packed_spell_effect_id(COMBUSTION_CRIT_BUFF, 0);
    if cancelled.iter().any(|a| a.effect_id == buff) {
        cancelled.extend(auras_on(ctx, owner).filter(|a| a.spell_id == COMBUSTION));
    }
}

const IGNITE_RANK_ONE: u32 = 11119;
pub(super) const IGNITE: u32 = 12654;

fn ignite_fraction(talent: u32) -> Option<f32> {
    match talent {
        IGNITE_RANK_ONE => Some(0.04),
        11120 => Some(0.08),
        12846 => Some(0.12),
        12847 => Some(0.16),
        12848 => Some(0.20),
        _ => None,
    }
}

// MageIgniteScript shares one burn across mages. Each contribution is truncated
// separately and the original caster keeps credit, including at the stack cap.
fn refresh_ignite(burn: &mut Aura, contribution: i32, now: spacetimedb::Timestamp) {
    if burn.stacks < 5 {
        burn.amount = burn.amount.saturating_add(contribution);
        burn.stacks += 1;
    }
    let period = i64::from(burn.period_ms) * 1000;
    burn.applied_at = now;
    burn.next_tick_micros = now.to_micros_since_unix_epoch().saturating_add(period);
    burn.expires_at = now
        .checked_add(spacetimedb::TimeDuration::from_micros(2 * period))
        .unwrap_or(now);
}

fn ignite(
    ctx: &ReducerContext,
    talent: &Aura,
    victim: u64,
    hit: &ProcHit,
    fraction: f32,
) -> AuraProc {
    let contribution = (fraction * hit.original_spell_damage as f32) as i32;
    if let Some(mut burn) = auras_on(ctx, victim).find(|a| a.spell_id == IGNITE) {
        if super::scheduler::owes_last_tick(&burn) {
            refresh_ignite(&mut burn, contribution, crate::time::now(ctx));
            burn.update(ctx);
            return AuraProc::Fired;
        }
        shed_auras(ctx, vec![burn]);
    }
    let request = CastRequest::new(talent.target_guid, IGNITE, talent.level, victim);
    let origin = CastOrigin::AuraTriggered {
        source_spell: talent.spell_id,
        raising_spell: hit.spell.map_or(0, |s| s.spell_id),
        added_points: 0,
    };
    if super::cast::resolve::custom_cast(ctx, request, origin, contribution).is_ok() {
        AuraProc::Fired
    } else {
        AuraProc::Failed
    }
}

// vmangos HandleDummyAuraProc and the spell's AuraScript, where LyraCore has one.
fn armor_resistance(school_mask: u8) -> Option<u32> {
    match school_mask.trailing_zeros() {
        1 => Some(27536),
        2 => Some(27533),
        3 => Some(27538),
        4 => Some(27534),
        5 => Some(27535),
        6 => Some(27540),
        _ => None,
    }
}

// Dummy effects whose successful custom cast starts the holder cooldown.
fn dummy_trigger(row: &Aura) -> bool {
    row.eff_kind == A_FLAG
        && matches!(
            talent_first_rank(row.spell_id).unwrap_or(row.spell_id),
            27539 | 28847 | 13877 | 9799 | 29074 | 29441
        )
}

fn custom_proc(
    ctx: &ReducerContext,
    row: &Aura,
    hit: &ProcHit,
    child: u32,
    target: u64,
    points: u32,
) -> bool {
    // TriggerProccedSpell uses the ordinary spell base points when all overrides are zero.
    let raising_spell = hit.spell.map_or(0, |spell| spell.spell_id);
    if points == 0 {
        return cast_proc(ctx, row, child, target, raising_spell);
    }
    let request = CastRequest::new(row.target_guid, child, row.level, target);
    let origin = CastOrigin::AuraTriggered {
        source_spell: row.spell_id,
        raising_spell,
        added_points: 0,
    };
    trigger_procced_spell(ctx, row, child, target, || {
        super::cast::resolve::custom_cast(ctx, request, origin, points as i32).is_ok()
    })
}

fn percent(value: u32, amount: i32) -> u32 {
    (u64::from(value) * amount.max(0) as u64 / 100).min(i32::MAX as u64) as u32
}

fn dummy_proc(
    ctx: &ReducerContext,
    row: &Aura,
    charges: u8,
    victim: u64,
    hit: &ProcHit,
) -> AuraProc {
    let talent = talent_first_rank(row.spell_id).unwrap_or(row.spell_id);
    if matches!(talent, 9799 | 29074 | 29441) {
        let Some(owner) = ctx.db.game_world_entity().guid().find(row.target_guid) else {
            return AuraProc::Failed;
        };
        // Unit::HandleDummyAuraProc uses original damage, original mana cost,
        // and maximum mana respectively, before applying the talent percentage.
        let (child, target, points) = match talent {
            9799 => {
                if !hit.crit()
                    || !hit
                        .spell
                        .is_some_and(|s| s.damage_class == DAMAGE_CLASS_MAGIC)
                {
                    return AuraProc::Failed;
                }
                (
                    25997,
                    victim,
                    percent(hit.original_spell_damage, row.amount).min(owner.max_health / 2),
                )
            }
            29074 => {
                let Some(spell) = hit.spell.and_then(|s| triggering_spell(ctx, s.spell_id)) else {
                    return AuraProc::Failed;
                };
                let mut cost = spell.cost;
                if spell.cost_percentage != 0 {
                    let base = super::spell_modifier::percentage_pool(
                        ctx,
                        &owner,
                        lyracore_shared::packing::power_type::MANA,
                    );
                    cost = cost.saturating_add(percent(base, spell.cost_percentage as i32));
                }
                let refund = percent(cost, row.amount);
                if refund == 0 {
                    return AuraProc::Failed;
                }
                (29077, owner.guid, refund)
            }
            _ => {
                if owner.power_type() != lyracore_shared::packing::power_type::MANA {
                    return AuraProc::Failed;
                }
                (29442, owner.guid, percent(owner.max_power, row.amount))
            }
        };
        return if custom_proc(ctx, row, hit, child, target, points) {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    if matches!(row.spell_id, 27539 | 28847) {
        let Some(source) = hit.spell else {
            return AuraProc::Failed;
        };
        let child = if row.spell_id == 27539 {
            let Some(resistance) = armor_resistance(source.school_mask) else {
                return AuraProc::Failed;
            };
            resistance
        } else {
            28848
        };
        return if cast_proc(ctx, row, child, row.target_guid, source.spell_id) {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    if row.spell_id == 15286 {
        if row.caster_guid != victim || !living(ctx, victim) {
            return AuraProc::Failed;
        }
        let healing =
            bonuses::round_damage(ctx, victim, row.amount as f32 * hit.amount as f32 / 100.0)
                .max(1);
        let request = CastRequest::new(victim, 15290, row.level, victim);
        let origin = CastOrigin::AuraTriggered {
            source_spell: row.spell_id,
            raising_spell: hit.spell.map_or(0, |spell| spell.spell_id),
            added_points: 0,
        };
        return if super::cast::resolve::custom_cast(ctx, request, origin, healing).is_ok() {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    if row.spell_id == crate::creatures::viscidus::FREEZE {
        let source = hit.spell.map(|spell| (spell.spell_id, spell.school_mask));
        return if crate::creatures::viscidus::frozen_hit(ctx, row, source) {
            AuraProc::Fired
        } else {
            AuraProc::Failed
        };
    }
    if let Some(fraction) = ignite_fraction(row.spell_id) {
        return ignite(ctx, row, victim, hit, fraction);
    }
    if row.spell_id != COMBUSTION {
        return AuraProc::Fired;
    }
    // vmangos spell_mage.cpp MageCombustionProcScript.
    let owner = row.target_guid;
    if !auras_on(ctx, owner).any(|a| a.spell_id == COMBUSTION_CRIT_BUFF) {
        remove_carrier_buff(ctx, owner, COMBUSTION);
        return AuraProc::Failed;
    }
    if charges <= 1 && hit.crit() {
        remove_carrier_buff(ctx, owner, COMBUSTION_CRIT_BUFF);
        return AuraProc::Fired;
    }
    if let Err(err) = crate::spell::cast_aura_triggered(
        ctx,
        row.spell_id,
        owner,
        COMBUSTION_CRIT_BUFF,
        row.level,
        owner,
        0,
    ) {
        log::info!("proc: Combustion on {owner} could not stack its crit buff: {err}");
    }
    if hit.crit() {
        AuraProc::Fired
    } else {
        AuraProc::Failed
    }
}

// Unit::SelectRandomUnfriendlyTarget measures from the warrior, excluding the first victim.
fn sweep_target(
    ctx: &ReducerContext,
    attacker: &crate::WorldEntity,
    first: u64,
    radius: f32,
) -> Option<crate::WorldEntity> {
    let at = crate::world::position(ctx, attacker);
    let reach = radius + crate::combat::reach::bounding_radius(ctx, attacker);
    // CanAttackWithoutEnablingPvP also protects flagged players from an unflagged sweep.
    let unflagged = crate::pvp::affecting_character(ctx, attacker).filter(|by| !by.flagged);
    let mut targets: Vec<_> = crate::helpers::area_candidates(
        ctx,
        attacker.map_id,
        attacker.instance_id,
        at.x,
        at.y,
        reach,
    )
    .into_iter()
    .filter(|unit| !unit.dead && unit.guid != first && unit.guid != attacker.guid)
    .filter(|unit| {
        let other = crate::world::position(ctx, unit);
        at.dist_sq(&other) <= (reach + crate::combat::reach::bounding_radius(ctx, unit)).powi(2)
            && crate::combat::flags_allow_harm(ctx, attacker, unit)
            && crate::combat::may_harm(ctx, attacker, unit)
            && unflagged.is_none_or(|by| {
                crate::pvp::affecting_character(ctx, unit).is_none_or(|other| {
                    by.both_ffa(other) || crate::duel::active_opponents(ctx, by.guid, other.guid)
                })
            })
            && crate::nav::unit_los(ctx, attacker, at.point(), unit.guid, other.point())
    })
    .collect();
    let last = targets.len().checked_sub(1)?;
    targets.sort_unstable_by_key(|unit| unit.guid);
    let pick = super::rolls::integer_roll(ctx, attacker.guid, last as u32);
    Some(targets.swap_remove(pick as usize))
}

// Unit::HandleDummyAuraProc cases 12292, 18765 and 13877. Undo the first target's armor before
// the triggered spell applies the second target's armor.
fn sweeping_strikes(
    ctx: &ReducerContext,
    row: &Aura,
    victim: u64,
    raising_spell: u32,
    amount: u32,
) -> AuraProc {
    let blade_flurry = row.spell_id == 13877;
    let recursive = if blade_flurry {
        raising_spell == 22482
    } else {
        matches!(raising_spell, 12723 | 26654)
    };
    if recursive || (!blade_flurry && amount <= 1) {
        return AuraProc::Failed;
    }
    let units = ctx.db.game_world_entity();
    let (Some(attacker), Some(first)) = (
        units.guid().find(row.target_guid),
        units.guid().find(victim),
    ) else {
        return AuraProc::Failed;
    };
    let radius = if !blade_flurry && raising_spell == 1680 {
        8.0
    } else {
        5.0
    };
    let Some(second) = sweep_target(ctx, &attacker, victim, radius) else {
        return AuraProc::Failed;
    };
    // Execute copies a normal weapon swing against a second victim above 20% health.
    let weapon = !blade_flurry
        && raising_spell == 20647
        && first.health <= first.max_health / 5
        && second.health > second.max_health / 5;
    let strike = if blade_flurry {
        22482
    } else if weapon {
        26654
    } else {
        12723
    };
    let Ok(mut spell) = super::cast::LoadedSpell::load(ctx, strike) else {
        return AuraProc::Failed;
    };
    if !weapon {
        let Some(effect) = spell.effects.iter_mut().find(|e| e.effect_index == 0) else {
            return AuraProc::Failed;
        };
        let reduced = crate::combat::armor_mitigated(
            100,
            super::armor_against(ctx, attacker.guid, &first),
            attacker.level,
        );
        effect.base_points =
            (u64::from(amount) * 100 / u64::from(reduced)).min(i32::MAX as u64) as i32;
    }
    let request = CastRequest::new(attacker.guid, strike, row.level, second.guid);
    let origin = CastOrigin::AuraTriggered {
        source_spell: row.spell_id,
        raising_spell,
        added_points: 0,
    };
    if let Err(err) = cast_triggered_with_origin(ctx, &request, &spell, origin) {
        log::info!(
            "Cleave spell {strike} could not strike {}: {err}",
            second.guid
        );
    }
    AuraProc::Fired
}

const RETALIATION_STRIKE: u32 = 22858;

// vmangos HandleDummyAuraProc case 20230 fails, without spending, for an attacker outside the
// warrior's arc or a warrior that cannot react; TriggerProccedSpell fails it for a dead attacker
// or a missing strike spell, and otherwise spends whatever the cast result.
fn retaliation_proc(ctx: &ReducerContext, row: &Aura, attacker_guid: u64) -> AuraProc {
    let entities = ctx.db.game_world_entity();
    let (Some(warrior), Some(attacker)) = (
        entities.guid().find(row.target_guid),
        entities.guid().find(attacker_guid),
    ) else {
        return AuraProc::Failed;
    };
    let (warrior_at, attacker_at) = (
        crate::world::position(ctx, &warrior),
        crate::world::position(ctx, &attacker),
    );
    if attacker.dead
        || !crate::geometry::is_facing(
            warrior_at.x,
            warrior_at.y,
            warrior_at.orientation,
            attacker_at.x,
            attacker_at.y,
        )
        || super::control::cannot_react(ctx, warrior.guid)
        || ctx
            .db
            .game_spell()
            .spell_id()
            .find(RETALIATION_STRIKE)
            .is_none()
    {
        return AuraProc::Failed;
    }
    if let Err(err) = crate::spell::cast_aura_triggered(
        ctx,
        row.spell_id,
        warrior.guid,
        RETALIATION_STRIKE,
        row.level,
        attacker_guid,
        0,
    ) {
        log::info!(
            "proc: Retaliation on {} could not strike {attacker_guid}: {err}",
            warrior.guid
        );
    }
    AuraProc::Fired
}

// vmangos fails, without spending, a Proc granting Extra Attacks while the Carrier holds some.
fn refuses_extra_attacks(ctx: &ReducerContext, row: &Aura) -> bool {
    row.eff_kind == A_PROC_TRIGGER
        && super::chance_on_hit::grants_extra_attacks(ctx, row.eff_p1.max(0) as u32)
        && crate::combat::has_extra_attacks(ctx, row.target_guid)
}

fn in_world(ctx: &ReducerContext, guid: u64) -> bool {
    guid != 0 && ctx.db.game_world_entity().guid().find(guid).is_some()
}

// Skip new auras so a proc cannot fire another proc in the same invocation.
fn proc_holders(ctx: &ReducerContext, carrier_guid: u64, bits: u32) -> Vec<Vec<Aura>> {
    proc_holders_at(ctx, carrier_guid, bits, |a| {
        a.applied_at != crate::time::now(ctx)
    })
}

fn proc_holders_at(
    ctx: &ReducerContext,
    carrier_guid: u64,
    bits: u32,
    eligible: impl Fn(&Aura) -> bool,
) -> Vec<Vec<Aura>> {
    if bits == 0 {
        return Vec::new();
    }
    let rows = auras_on(ctx, carrier_guid)
        .filter(|a| a.proc_flags & bits != 0 && eligible(a))
        .map(|a| {
            let item_guid = a.item_guid(ctx);
            (a, item_guid)
        });
    let mut holders = group_holders(rows);
    holders.retain(|holder| takes_part(holder));
    holders
}

// An Aura Holder is one caster's spell on one unit, and each equipped item applies its own.
fn group_holders(rows: impl IntoIterator<Item = (Aura, u64)>) -> Vec<Vec<Aura>> {
    let mut holders: Vec<((u32, u64, u64), Vec<Aura>)> = Vec::new();
    for (row, item_guid) in rows {
        let key = (row.spell_id, row.caster_guid, item_guid);
        match holders.iter_mut().find(|(holder_key, rows)| {
            *holder_key == key
                && (item_guid != 0 || !rows.iter().any(|other| other.effect_id == row.effect_id))
        }) {
            Some((_, holder)) => holder.push(row),
            None => holders.push((key, vec![row])),
        }
    }
    holders.into_iter().map(|(_, holder)| holder).collect()
}

// vmangos skips an Aura Holder whose spell modifier carries charges; the modified spell spends them.
fn takes_part(holder: &[Aura]) -> bool {
    let charged = holder.iter().any(|row| row.proc_charges > 0);
    let spell_modifier = holder
        .iter()
        .any(|row| matches!(row.eff_kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT));
    if charged {
        !spell_modifier
    } else {
        holder.iter().any(|row| {
            is_proc_kind(row.eff_kind)
                || class_script(row).is_some()
                || periodic_class_script(row).is_some()
                || damage_breaks_control(row)
                || dummy_trigger(row)
                || (row.eff_kind == A_FLAG && matches!(row.spell_id, 15286 | 24658 | 24661))
                || (row.eff_kind == A_MOD_DAMAGE_DONE_FLAT && row.spell_id == 24659)
                || set_bonus::handles(row)
                || super::shaman::heal_proc(row)
                || (row.eff_kind == A_FLAG
                    && (row.spell_id == crate::creatures::viscidus::FREEZE
                        || ignite_fraction(row.spell_id).is_some()))
        })
    }
}

// Direct heals run before overheal is capped. The generic trigger goes through
// its frozen proc event, including the school, family mask and critical result.
fn direct_heal_proc(row: &Aura, family: u8) -> bool {
    (family == 7 && row.eff_kind == A_FLAG && row.spell_id == 28847)
        || set_bonus::on_heal(row)
        || (family == super::shaman::SHAMAN && super::shaman::heal_proc(row))
        || (row.eff_kind == A_PROC_TRIGGER && !super::shaman::heal_proc(row))
        || class_script(row) == Some(ClassScript::CorruptedHealing)
}

pub(super) fn direct_heal(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    spell: &Spell,
    crit: bool,
    amount: i32,
) {
    if spell.negative() {
        return;
    }
    let (dealer_bits, victim_bits) = suppress_cast_procs(
        spell,
        (PROC_FLAG_DEAL_HELPFUL_SPELL, PROC_FLAG_TAKE_HELPFUL_SPELL),
    );
    let hit = ProcHit {
        dealer_bits,
        victim_bits,
        spell: Some(TriggeringSpell::of(spell)),
        result: if crit {
            PROC_EX_CRITICAL_HIT
        } else {
            PROC_EX_NORMAL_HIT
        },
        amount: amount.max(0) as u32,
        tick_crossing: None,
        original_spell_damage: 0,
        attack_slot: equip_slot::MAINHAND,
        attack_time_ms: crate::pass::unit(ctx, caster).as_ref().map_or(0, |unit| {
            crate::combat::attack_time(ctx, unit, HitSource::MainHand)
        }),
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let recipients = proc_holders(ctx, target, victim_bits);
    for holder in proc_holders(ctx, caster, dealer_bits) {
        if holder
            .iter()
            .any(|row| direct_heal_proc(row, spell.family_name))
        {
            fire_holder(ctx, &holder, ProcSide::Dealer, target, &hit, now);
        }
    }
    for holder in recipients {
        fire_holder(ctx, &holder, ProcSide::Victim, caster, &hit, now);
    }
}

fn triggering_spell(ctx: &ReducerContext, spell_id: u32) -> Option<Spell> {
    if spell_id == 0 {
        return None;
    }
    ctx.db.game_spell().spell_id().find(spell_id)
}

impl TriggeringSpell {
    fn of(s: &Spell) -> Self {
        Self {
            spell_id: s.spell_id,
            school_mask: s.school_mask,
            family_name: s.family_name,
            family_flags: s.family_flags,
            mechanic: s.mechanic,
            cast_time_ms: s.cast_time_ms,
            has_cost: s.cost != 0 || s.cost_percentage != 0,
            damage_class: s.damage_class,
        }
    }
}

// Rogue Setup awards its combo point only against the current victim.
fn trigger_target_allows(trigger: u32, target: u64, victim: impl FnOnce() -> Option<u64>) -> bool {
    trigger != 15250 || victim() == Some(target)
}

fn living(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| !unit.dead)
}

// The importer keeps these single-effect OverrideClassScripts auras as A_INERT.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClassScript {
    Nightfall,
    Blizzard(u32),
    CorruptedHealing,
}

// HandleOverrideClassScriptAuraProc, scripts on Improved Mend Pet and Dreamwalker Raiment.
fn periodic_class_script(row: &Aura) -> Option<i32> {
    (row.eff_kind == A_FLAG && row.eff_p1 == 112 && matches!(row.eff_p0, 4086 | 4087 | 4533 | 4537))
        .then_some(row.eff_p0)
}

fn periodic_child(
    script: i32,
    chance: i32,
    family: u8,
    flags: u64,
    power: u8,
    roll: impl FnOnce() -> u32,
) -> Option<u32> {
    use lyracore_shared::{packing::power_type, spell::taxonomy::SPELL_FAMILY_DRUID};
    match script {
        4086 | 4087 => (roll() < chance.max(0) as u32).then_some(24406),
        4533 if family == SPELL_FAMILY_DRUID && flags & 0x10 != 0 => match power {
            power_type::MANA => Some(28722),
            power_type::RAGE => Some(28723),
            power_type::ENERGY => Some(28724),
            _ => None,
        },
        4537 if family == SPELL_FAMILY_DRUID && flags & 0x40 != 0 => Some(28750),
        _ => None,
    }
}

fn class_script(row: &Aura) -> Option<ClassScript> {
    if row.eff_kind != A_INERT {
        return None;
    }
    match row.spell_id {
        18094 | 18095 => Some(ClassScript::Nightfall),
        11185 => Some(ClassScript::Blizzard(12484)),
        12487 => Some(ClassScript::Blizzard(12485)),
        12488 => Some(ClassScript::Blizzard(12486)),
        23401 => Some(ClassScript::CorruptedHealing),
        _ => None,
    }
}

impl ClassScript {
    fn cast(
        self,
        owner: u64,
        target: u64,
        visual: impl FnOnce() -> Option<u32>,
    ) -> Option<(u32, u64)> {
        match self {
            Self::Nightfall => Some((17941, owner)),
            Self::Blizzard(chill) => (visual() == Some(259)).then_some((chill, target)),
            Self::CorruptedHealing => Some((23402, target)),
        }
    }
}

// Soul Fire shares Hellfire's family bit. Check its two build-5875 ranks first.
// Compare in units of a whole channel so the 15-tick chance isn't truncated.
fn pyroclasm(talent: u32, spell: TriggeringSpell, roll: u32) -> bool {
    let chance = match talent {
        18096 => 1300,
        18073 => 2600,
        _ => return false,
    };
    let ticks = if matches!(spell.spell_id, 6353 | 17924) {
        1
    } else if spell.family_flags & 0x40 != 0 {
        15
    } else if spell.family_flags & 0x20 != 0 {
        4
    } else {
        return false;
    };
    roll * ticks < chance
}

fn crosses_fifth(remaining: u32, maximum: u32, damage: u32) -> bool {
    let threshold = maximum / 5;
    remaining < threshold && remaining.saturating_add(damage) >= threshold
}

// Mana Drain Trigger grants mana even when the victim died or has no mana to drain.
fn mana_drain(
    owner: u64,
    victim: u64,
    alive: impl Fn(u64) -> bool,
    mut cast: impl FnMut(u32, u64),
) {
    if alive(owner) {
        cast(29471, owner);
    }
    if alive(victim) {
        cast(27526, victim);
    }
}

fn shield_points(amount: u32) -> i32 {
    (u64::from(amount) * 15 / 100) as i32
}

fn trigger_hit_allowed(spell: u32, amount: u32, self_hit: bool) -> bool {
    match spell {
        // A non-damaging spell can report one point to CanProcFrom.
        5118 | 13159 => amount > 1,
        // Aftermath must not daze the Warlock casting Hellfire.
        18119..=18123 => !self_hit,
        _ => true,
    }
}

fn fire_proc(ctx: &ReducerContext, row: &Aura, counterparty_guid: u64, hit: &ProcHit) -> bool {
    let raising_spell = hit.spell.map_or(0, |spell| spell.spell_id);
    let owner = row.target_guid;
    match row.eff_kind {
        A_PROC_TRIGGER => {
            if !trigger_hit_allowed(row.spell_id, hit.amount, owner == counterparty_guid) {
                return false;
            }
            let trigger_spell = match row.spell_id {
                // Unit::HandleProcTriggerSpellAuraProc replaces the DBC placeholders.
                18137 => 28377,
                19308..=19312 => 28378 + (row.spell_id - 19308),
                27811 | 27815 | 27816 => {
                    let child = if row.spell_id == 27811 {
                        27813
                    } else {
                        row.spell_id + 2
                    };
                    return custom_proc(
                        ctx,
                        row,
                        hit,
                        child,
                        owner,
                        percent(hit.amount, row.amount) / 3,
                    );
                }
                20210 | 20212..=20215 => {
                    let original = match raising_spell {
                        25914 => 20473,
                        25913 => 20929,
                        25903 => 20930,
                        id => id,
                    };
                    return ctx
                        .db
                        .game_world_entity()
                        .guid()
                        .find(owner)
                        .is_some_and(|unit| unit.is_player())
                        && triggering_spell(ctx, original).is_some_and(|spell| {
                            custom_proc(ctx, row, hit, 20272, owner, spell.cost)
                        });
                }
                // Deadly Swiftness has no trigger in the template. The reference
                // selects the carrier without testing the victim's health.
                31255 => return cast_proc(ctx, row, 22588, owner, raising_spell),
                27522 => {
                    mana_drain(
                        owner,
                        counterparty_guid,
                        |guid| living(ctx, guid),
                        |trigger, target| {
                            cast_proc(ctx, row, trigger, target, raising_spell);
                        },
                    );
                    return true;
                }
                26467 => {
                    let origin = CastOrigin::AuraTriggered {
                        source_spell: row.spell_id,
                        raising_spell,
                        added_points: 0,
                    };
                    let request = CastRequest::new(owner, 26470, row.level, counterparty_guid);
                    return trigger_procced_spell(ctx, row, 26470, counterparty_guid, || {
                        super::cast::resolve::custom_cast(
                            ctx,
                            request,
                            origin,
                            shield_points(hit.amount),
                        )
                        .is_ok()
                    });
                }
                18096 | 18073 => {
                    if owner == counterparty_guid
                        || !living(ctx, counterparty_guid)
                        || !hit.spell.is_some_and(|spell| {
                            pyroclasm(row.spell_id, spell, ctx.random::<u32>() % BASIS_POINTS)
                        })
                    {
                        return false;
                    }
                    18093
                }
                28200
                    if triggering_spell(ctx, raising_spell).is_some_and(|s| {
                        s.cast_flags
                            & lyracore_shared::spell::taxonomy::CAST_FLAG_EXCLUDES_ASCENDANCE
                            != 0
                    }) =>
                {
                    return false
                }
                28845 => {
                    // Direct damage has already been committed when victim procs run.
                    if !hit.tick_crossing.unwrap_or_else(|| {
                        ctx.db
                            .game_world_entity()
                            .guid()
                            .find(owner)
                            .is_some_and(|unit| {
                                crosses_fifth(unit.health, unit.max_health, hit.amount)
                            })
                    }) {
                        return false;
                    }
                    row.eff_p1.max(0) as u32
                }
                _ => row.eff_p1.max(0) as u32,
            };
            if !trigger_target_allows(trigger_spell, counterparty_guid, || {
                ctx.db
                    .game_melee_attack()
                    .attacker_guid()
                    .find(row.target_guid)
                    .map(|attack| attack.target_guid)
            }) {
                return false;
            }
            if trigger_spell == 0 {
                log::info!(
                    "proc: spell {} on {} has no trigger spell — nothing fired",
                    row.spell_id,
                    row.target_guid
                );
                return false;
            }
            if let Some(reward) = judgement_reward(row.spell_id) {
                reward_attacker(ctx, row, reward, counterparty_guid, raising_spell);
                return true;
            }
            if does_nothing(ctx, trigger_spell) {
                log::info!(
                    "proc: spell {} on {} skips {trigger_spell}, which does nothing",
                    row.spell_id,
                    row.target_guid
                );
                return true;
            }
            // A beneficial kill reward belongs to the dealer even before the victim dies.
            let target = if hit.dealer_bits & PROC_FLAG_KILL != 0
                && triggering_spell(ctx, trigger_spell).is_some_and(|s| !s.negative())
            {
                owner
            } else {
                counterparty_guid
            };
            cast_proc(ctx, row, trigger_spell, target, raising_spell)
        }
        A_PROC_DAMAGE => fire_proc_damage(ctx, row, counterparty_guid),
        _ => false,
    }
}

pub(super) fn trigger_procced_spell(
    ctx: &ReducerContext,
    row: &Aura,
    child: u32,
    target: u64,
    cast: impl FnOnce() -> bool,
) -> bool {
    if target != row.target_guid && !living(ctx, target) {
        return false;
    }
    let Some(spell) = triggering_spell(ctx, child) else {
        return false;
    };
    if !crate::items::equip::spell_ready(ctx, row.target_guid, child, spell.category) || !cast() {
        return false;
    }
    super::cast::cooldown::start_spell_cooldown(ctx, row.target_guid, child, row.proc_icd_ms);
    true
}

fn cast_proc(
    ctx: &ReducerContext,
    row: &Aura,
    trigger_spell: u32,
    counterparty_guid: u64,
    raising_spell: u32,
) -> bool {
    trigger_procced_spell(ctx, row, trigger_spell, counterparty_guid, || {
        // Source target 25 allows either faction. Importing this harmful DoT as
        // enemy-only would reject the priest's friendly heal recipient.
        if trigger_spell == 23402 {
            let Ok(mut spell) = LoadedSpell::load(ctx, trigger_spell) else {
                return false;
            };
            for effect in &mut spell.effects {
                effect.target = T_TARGET_ANY;
            }
            let request =
                CastRequest::new(row.target_guid, trigger_spell, row.level, counterparty_guid);
            let origin = CastOrigin::AuraTriggered {
                source_spell: row.spell_id,
                raising_spell,
                added_points: 0,
            };
            return cast_triggered_with_origin(ctx, &request, &spell, origin).is_ok();
        }
        let mut request =
            CastRequest::new(row.target_guid, trigger_spell, row.level, counterparty_guid);
        let item = row.item_guid(ctx);
        request.cast_item = (item != 0).then_some(item);
        match super::cast::resolve::cast_aura_trigger(
            ctx,
            &request,
            CastOrigin::AuraTriggered {
                source_spell: row.spell_id,
                raising_spell,
                added_points: 0,
            },
        ) {
            Ok(()) => true,
            Err(err) => {
                log::info!(
                    "proc: spell {} could not trigger {trigger_spell}: {err}",
                    row.spell_id
                );
                // vmangos TriggerProccedSpell ignores the cast result, so a reagent refusal still fires.
                err.reason == crate::spell::CastRefusalReason::MissingReagent
            }
        }
    })
}

// vmangos HandleProcTriggerSpell, CF_PALADIN_JUDGEMENT_OF_WISDOM_LIGHT: Judgement of Light's
// ranks heal and Judgement of Wisdom's restore mana. The World Source names the rank-less dummy
// 5373 or 1826 as every rank's trigger, so the rank is keyed by the Judgement's spell.
const JUDGEMENT_REWARDS: [(u32, u32); 7] = [
    (20185, 20267),
    (20344, 20341),
    (20345, 20342),
    (20346, 20343),
    (20186, 20268),
    (20354, 20352),
    (20355, 20353),
];

fn judgement_reward(judgement: u32) -> Option<u32> {
    JUDGEMENT_REWARDS
        .iter()
        .find(|(spell_id, _)| *spell_id == judgement)
        .map(|(_, reward)| *reward)
}

/// vmangos has the attacker cast the reward on itself and fires the Proc whatever the cast does.
fn reward_attacker(
    ctx: &ReducerContext,
    row: &Aura,
    reward: u32,
    attacker_guid: u64,
    raising_spell: u32,
) {
    let level = ctx
        .db
        .game_world_entity()
        .guid()
        .find(attacker_guid)
        .map_or(row.level, |attacker| {
            u8::try_from(attacker.level).unwrap_or(u8::MAX)
        });
    if let Err(err) =
        crate::spell::cast_judgement_reward(ctx, row, attacker_guid, reward, level, raising_spell)
    {
        log::info!(
            "proc: Judgement {} could not give {attacker_guid} its {reward}: {err}",
            row.spell_id
        );
    }
}

/// Whether casting the spell would show and do nothing: it has no visual and every effect is a
/// script effect with no script, as Dummy Trigger 18350. vmangos never casts such a placeholder,
/// as each Proc naming it has a handler that casts another spell in its place (Pyroclasm's casts
/// 18093). With that handler not modelled, the Proc fires and casts nothing. A spell with a visual
/// is cast, as vmangos sends its SMSG_SPELL_GO even where LyraCore models none of its effects.
fn does_nothing(ctx: &ReducerContext, spell_id: u32) -> bool {
    let effects: Vec<SpellEffect> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .collect();
    placeholder(&effects, || {
        ctx.db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .map_or(0, |spell| spell.visual_id)
    })
}

/// Whether the spell has effects, each a script effect LyraCore runs nothing for, and no visual;
/// the visual is read only for such a spell.
fn placeholder(effects: &[SpellEffect], visual_id: impl FnOnce() -> u32) -> bool {
    !effects.is_empty()
        && effects.iter().all(|e| {
            e.kind == E_SCRIPTED
                && e.p1 == 0
                && e.script_id == 0
                && !super::priest::touch_dummy(e)
                && e.trigger_spell == 0
                && !lyracore_shared::trainer::teaches_pet(e.kind, e.target)
        })
        && visual_id() == 0
}

// Unit::HandleProcTriggerDamageAuraProc calculates the effect for each hit,
// using the aura holder as the caster after the hit check succeeds.
fn proc_damage_roll(
    spell: &Spell,
    effect: &SpellEffect,
    level: u32,
    draw: impl FnOnce() -> u32,
) -> i32 {
    effect_amount(
        effect.base_points,
        effect.die_sides,
        effect.per_level,
        spell.effect_level_delta(level),
        if effect.die_sides > 1 { draw() } else { 0 },
    )
}

fn fire_proc_damage(ctx: &ReducerContext, row: &Aura, counterparty_guid: u64) -> bool {
    let _delivery = crate::native::combat::damage_log(ctx);
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target), Ok(spell)) = (
        entities.guid().find(row.target_guid),
        entities
            .guid()
            .find(counterparty_guid)
            .filter(|unit| !unit.dead && unit.health != 0),
        LoadedSpell::load(ctx, row.spell_id),
    ) else {
        return false;
    };
    if super::cast::resolve::damage_proc_refused(ctx, &caster, &target, &spell) {
        crate::native::combat::proc_resist(ctx, caster.guid, target.guid, row.spell_id);
        // A resisted proc still spends its charge.
        return true;
    }
    let school_mask = spell.header.school_mask;
    let points = spell
        .effects
        .iter()
        .find(|effect| effect.id == row.effect_id)
        .map_or(row.amount, |effect| {
            let points = proc_damage_roll(&spell.header, effect, caster.level, || {
                crate::conformance_rolls::draw(
                    ctx,
                    crate::conformance_rolls::RollStream::Caster(caster.guid),
                )
            });
            let points = super::spell_modifier::effect_points(
                ctx,
                caster.guid,
                &spell.header,
                effect,
                points,
            );
            let damage = super::bonuses::spell_damage_done_float(
                ctx,
                &spell.header,
                effect,
                caster.guid,
                target.guid,
                points as f32,
                false,
            );
            let damage = super::bonuses::spell_damage_taken(
                ctx,
                &spell.header,
                effect,
                caster.guid,
                target.guid,
                damage,
                1,
            );
            super::bonuses::round_damage(ctx, target.guid, damage)
        });
    let after_resist = apply_resistance(
        ctx,
        counterparty_guid,
        row.target_guid,
        school_mask,
        points,
        row.spell_id,
    );
    let (dealt, absorbed) = crate::combat::deal_damage(
        ctx,
        row.target_guid,
        counterparty_guid,
        after_resist,
        crate::spell::damage_school_mask(school_mask),
        Hit::spell(HitSource::Triggered, row.spell_id, false),
    );
    if dealt > 0 || absorbed > 0 || points > after_resist {
        crate::SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                target_guid: counterparty_guid,
                damage: dealt,
                school: school_index(school_mask),
                resisted: (points.max(0) as u32).saturating_sub(after_resist.max(0) as u32),
                absorbed,
                is_proc_log: true,
                ..SpellCastEvent::signal(
                    ctx,
                    row.target_guid,
                    row.spell_id,
                    SpellCastEventKind::ProcLog,
                )
            },
        );
    }
    true
}

// The client represents every effect row of a spell as one buff.
fn remove_carrier_buff(ctx: &ReducerContext, carrier_guid: u64, spell_id: u32) {
    let spent: Vec<Aura> = auras_on(ctx, carrier_guid)
        .filter(|a| a.spell_id == spell_id)
        .collect();
    shed_auras(ctx, spent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspects_need_damage_above_one_and_aftermath_excludes_the_caster() {
        for spell in [5118, 13159] {
            assert_eq!(
                [0, 1, 2].map(|amount| trigger_hit_allowed(spell, amount, false)),
                [false, false, true]
            );
        }
        for spell in 18119..=18123 {
            assert!(!trigger_hit_allowed(spell, 100, true));
            assert!(trigger_hit_allowed(spell, 100, false));
        }
        assert!(trigger_hit_allowed(324, 1, false));
    }

    #[test]
    fn thorium_shield_spike_rolls_again_on_each_block() {
        let spell = Spell::blank(16624, "Thorium Shield Spike");
        let mut effect = SpellEffect::blank(16624, 0);
        effect.base_points = 20;
        effect.die_sides = 11;
        let hits = [0, 10, 4].map(|draw| proc_damage_roll(&spell, &effect, 60, || draw));
        assert_eq!(hits, [20, 30, 24]);
        effect.die_sides = 1;
        assert_eq!(proc_damage_roll(&spell, &effect, 60, || panic!()), 20);
    }

    fn swing(source: HitSource) -> Hit {
        Hit::weapon(source, false)
    }

    #[test]
    fn avoided_attacks_practice_the_rolled_weapon_but_immunity_and_landed_hits_do_not() {
        for result in [PROC_EX_MISS, PROC_EX_DODGE, PROC_EX_PARRY, PROC_EX_RESIST] {
            assert!(practices_without_damage(result, 0, 0));
        }
        for result in [PROC_EX_IMMUNE, PROC_EX_NORMAL_HIT, PROC_EX_CRITICAL_HIT] {
            assert!(!practices_without_damage(result, 0, 0));
        }
        for hand in [HitSource::MainHand, HitSource::OffHand, HitSource::Ranged] {
            assert!(practice_hand(&swing(hand), None) == Some(hand));
        }
    }

    #[test]
    fn landed_weapon_abilities_practice_their_attack_type_only_with_a_weapon_requirement() {
        let mut hdr = proc_header();
        let hit = Hit::spell(HitSource::MeleeSpell, 123, false);
        hdr.equipped_item_class = -1;
        assert!(practice_hand(&hit, Some(&hdr)).is_none());
        hdr.equipped_item_class = i32::from(item_class::WEAPON);
        hdr.damage_class = DAMAGE_CLASS_MELEE;
        assert!(practice_hand(&hit, Some(&hdr)) == Some(HitSource::MainHand));
        assert!(practice_hand(&hit.as_secondary_target(), Some(&hdr)).is_none());
        hdr.damage_class = DAMAGE_CLASS_RANGED;
        assert!(practice_hand(&hit, Some(&hdr)) == Some(HitSource::Ranged));
    }

    #[test]
    fn full_blocks_practice_once_and_absorbs_use_the_damage_path() {
        let hit = swing(HitSource::MainHand).with_block(5);
        let block = unlanded_result(AttackOutcome::Block, &hit, 0, 0).unwrap();
        assert!(practices_without_damage(block, 0, 0));
        assert!(!practices_without_damage(block, 1, 0));
        let absorb = unlanded_result(AttackOutcome::Block, &hit, 0, 2).unwrap();
        assert!(!practices_without_damage(absorb, 0, 2));
        assert!(practice_hand(&hit, None) == Some(HitSource::MainHand));
    }

    #[test]
    fn a_ranged_spells_proc_rolls_with_the_ranged_weapon() {
        assert!(matches!(
            proc_attack(HitSource::MeleeSpell, Some(DAMAGE_CLASS_RANGED)),
            HitSource::Ranged
        ));
        assert!(matches!(
            proc_attack(HitSource::MeleeSpell, Some(2)),
            HitSource::MeleeSpell
        ));
        assert!(matches!(
            proc_attack(HitSource::OffHand, None),
            HitSource::OffHand
        ));
    }

    fn spell_facts() -> TriggeringSpell {
        TriggeringSpell {
            spell_id: 0,
            school_mask: 0,
            family_name: 0,
            family_flags: 0,
            mechanic: 0,
            cast_time_ms: 0,
            has_cost: false,
            damage_class: DAMAGE_CLASS_MAGIC,
        }
    }

    #[test]
    fn a_weapon_spell_reports_resist_and_evade_as_distinct_results() {
        for source in [HitSource::MeleeSpell, HitSource::Ranged] {
            let hit = Hit::spell(source, 123, false);
            assert_eq!(
                unlanded_result(AttackOutcome::Resist, &hit, 0, 0),
                Some(0x8)
            );
            assert_eq!(
                unlanded_result(AttackOutcome::Evade, &hit, 0, 0),
                Some(PROC_EX_EVADE)
            );
        }
    }

    #[test]
    fn no_periodic_excludes_periodic_applications_but_keeps_mixed_spells() {
        let effect = |kind| SpellEffect {
            kind,
            ..SpellEffect::blank(1, 0)
        };
        for kind in [
            A_PERIODIC_DAMAGE,
            A_PERIODIC_HEAL,
            A_PERIODIC_ENERGIZE,
            A_PERIODIC_TRIGGER,
            A_PERIODIC_SELF_TRIGGER,
        ] {
            assert!(periodic_only(
                [effect(kind), effect(A_MOD_STAT)].into_iter()
            ));
            for direct in [E_DAMAGE, E_HEAL, E_POWER_BURN] {
                assert!(!periodic_only([effect(kind), effect(direct)].into_iter()));
                assert!(!periodic_only([effect(direct), effect(kind)].into_iter()));
            }
        }
        let mut trigger = effect(E_TRIGGER);
        trigger.period_ms = 1000;
        assert!(periodic_only([trigger].into_iter()));
        assert!(periodic_only(
            [effect(E_WEAPON_STRIKE), effect(A_PERIODIC_DAMAGE)].into_iter()
        ));
        assert!(!periodic_only([effect(A_MOD_STAT)].into_iter()));
    }

    #[test]
    fn nightfall_rewards_the_caster_and_blizzard_chills_only_on_visual_259() {
        for id in [18094, 18095] {
            let row = aura(id, A_INERT, 0);
            assert!(takes_part(std::slice::from_ref(&row)));
            assert_eq!(
                class_script(&row).unwrap().cast(1, 2, || None),
                Some((17941, 1))
            );
        }
        assert_eq!(talent_first_rank(18095), Some(18094));
        for (id, trigger) in [(11185, 12484), (12487, 12485), (12488, 12486)] {
            let row = aura(id, A_INERT, 0);
            assert!(takes_part(std::slice::from_ref(&row)));
            let script = class_script(&row).unwrap();
            assert_eq!(script.cast(1, 2, || Some(259)), Some((trigger, 2)));
            assert_eq!(script.cast(1, 2, || Some(258)), None);
            assert_eq!(talent_first_rank(id).unwrap_or(id), 11185);
        }
        assert!(!takes_part(&[aura(18096, A_INERT, 0)]));
    }

    #[test]
    fn pyroclasm_divides_each_rank_by_the_channel_ticks_but_not_soul_fire() {
        assert_eq!(talent_first_rank(18073), Some(18096));
        for (spell_id, family_flags, first_miss) in [
            (6353, 64, 1300),
            (17924, 64, 1300),
            (5740, 32, 325),
            (1949, 64, 87),
        ] {
            let spell = TriggeringSpell {
                spell_id,
                family_flags,
                ..spell_facts()
            };
            assert!(pyroclasm(18096, spell, first_miss - 1));
            assert!(!pyroclasm(18096, spell, first_miss));
            let second = if spell_id == 1949 {
                174
            } else {
                first_miss * 2
            };
            assert!(pyroclasm(18073, spell, second - 1));
            assert!(!pyroclasm(18073, spell, second));
        }
        assert!(!pyroclasm(18073, spell_facts(), 0));
    }

    #[test]
    fn cheat_death_keeps_the_crossing_tick_when_later_damage_changes_health() {
        let mut hits = PeriodicHits::new();
        for (health, damage) in [(35, 0), (35, 19), (16, 2)] {
            hits.note(
                1,
                2,
                Hit::spell(HitSource::Spell, 42, false),
                damage,
                health,
                100,
            );
        }
        assert_eq!(
            hits.0
                .iter()
                .map(|t| (t.damage, t.crossing))
                .collect::<Vec<_>>(),
            [(0, false), (19, true), (2, false)]
        );
    }

    #[test]
    fn cheat_death_requires_crossing_below_one_fifth() {
        assert!(crosses_fifth(19, 104, 1));
        assert!(crosses_fifth(2, 100, 80));
        assert!(!crosses_fifth(20, 104, 1));
        assert!(!crosses_fifth(18, 100, 1));
        assert!(!crosses_fifth(19, 100, 0));
    }

    #[test]
    fn mana_drain_checks_each_recipient_independently() {
        for (living, expected) in [
            (vec![1, 2], vec![(29471, 1), (27526, 2)]),
            (vec![1], vec![(29471, 1)]),
            (vec![2], vec![(27526, 2)]),
            (vec![], vec![]),
        ] {
            let mut casts = Vec::new();
            mana_drain(
                1,
                2,
                |unit| living.contains(&unit),
                |child, target| casts.push((child, target)),
            );
            assert_eq!(casts, expected);
        }
    }

    #[test]
    fn direct_heals_trigger_corruption_and_shield_the_recipient() {
        let corruption = aura(23401, A_INERT, 0);
        assert!(takes_part(std::slice::from_ref(&corruption)));
        assert!(direct_heal_proc(&corruption, SPELL_FAMILY_PRIEST));
        assert_eq!(
            class_script(&corruption).unwrap().cast(1, 2, || None),
            Some((23402, 2))
        );
        assert!(direct_heal_proc(
            &aura(26467, A_PROC_TRIGGER, 0),
            SPELL_FAMILY_PRIEST
        ));
        assert!(!direct_heal_proc(
            &aura(23551, A_PROC_TRIGGER, 0),
            SPELL_FAMILY_PRIEST
        ));
        assert!(!direct_heal_proc(
            &aura(18094, A_INERT, 0),
            SPELL_FAMILY_PRIEST
        ));
        assert_eq!(shield_points(119), 17);
        assert_eq!(shield_points(120), 18);
        assert_eq!(shield_points(u32::MAX), 644245094);
    }

    #[test]
    fn a_hunter_trap_effect_raises_trap_activation_and_its_neighbours_do_not() {
        let trap = |family_flags, damage_class| TriggeringSpell {
            family_name: SPELL_FAMILY_HUNTER,
            family_flags,
            damage_class,
            ..spell_facts()
        };
        // Explosive Trap Effect, Freezing Trap Effect and Frost Trap Aura.
        for family_flags in [0x4, 0x8, 0x10] {
            assert_eq!(
                trap_activation_bits(&trap(family_flags, DAMAGE_CLASS_MAGIC)),
                PROC_FLAG_ON_TRAP_ACTIVATION
            );
        }
        // Freezing Trap, the placing spell, and a melee or ranged hunter Spell of a trap flag.
        assert_eq!(trap_activation_bits(&trap(0x80, DAMAGE_CLASS_MAGIC)), 0);
        assert_eq!(trap_activation_bits(&trap(0x4, DAMAGE_CLASS_MELEE)), 0);
        assert_eq!(trap_activation_bits(&trap(0x4, DAMAGE_CLASS_RANGED)), 0);
        let mage = TriggeringSpell {
            family_name: 3,
            family_flags: 0x4,
            ..spell_facts()
        };
        assert_eq!(trap_activation_bits(&mage), 0);
    }

    #[test]
    fn a_trap_triggers_only_with_a_fire_trap_effect_or_frost_trap_aura() {
        let trap_spell = |spell_id, name, family_flags| crate::Spell {
            family_name: SPELL_FAMILY_HUNTER,
            family_flags,
            ..crate::Spell::blank(spell_id, name)
        };
        let immolation = trap_spell(13_797, "Immolation Trap Effect", 0x4);
        let frost_aura = trap_spell(13_810, "Frost Trap Aura", 0x10);
        let freezing = trap_spell(3_355, "Freezing Trap Effect", 0x8);
        assert!(trap_cast_can_trigger(&immolation) && trap_cast_can_trigger(&frost_aura));
        assert!(!trap_cast_can_trigger(&freezing));
        assert!(is_hunter_trap_effect(&freezing));
        assert!(!is_hunter_trap_effect(&trap_spell(
            1_499,
            "Freezing Trap",
            0x80
        )));
    }

    fn always() -> ProcProfile {
        ProcProfile {
            flags: PROC_FLAG_TAKEN_MELEE_HIT,
            chance: 100,
            ..ProcProfile::default()
        }
    }

    pub(super) fn melee_hit() -> ProcHit {
        ProcHit {
            dealer_bits: PROC_FLAG_SUCCESSFUL_MELEE_HIT,
            victim_bits: PROC_FLAG_TAKEN_MELEE_HIT,
            spell: None,
            result: PROC_EX_NORMAL_HIT,
            amount: 1,
            tick_crossing: None,
            original_spell_damage: 0,
            attack_slot: equip_slot::MAINHAND,
            attack_time_ms: 2000,
        }
    }

    #[test]
    fn a_main_hand_swing_raises_the_melee_hit_event_on_both_sides() {
        assert_eq!(hit_bits(&swing(HitSource::MainHand)), (0x0040_0004, 0x8));
    }

    fn periodic_tick() -> Hit {
        Hit {
            periodic: true,
            ..Hit::spell(HitSource::Spell, 172, false)
        }
    }

    #[test]
    fn fear_uses_periodic_damage_before_resist_and_absorb() {
        let hit = ProcHit {
            victim_bits: PROC_FLAG_TAKE_HARMFUL_PERIODIC,
            original_spell_damage: 1347,
            amount: 1,
            ..melee_hit()
        };
        assert_eq!(fear_break_chance(MECHANIC_FEAR, 60, true, &hit), 1.0);
    }

    #[test]
    fn fear_break_chance_uses_the_mechanic_and_the_targets_damage_threshold() {
        let melee = |amount| ProcHit {
            original_spell_damage: amount,
            amount: 0,
            ..melee_hit()
        };
        assert_eq!(fear_break_chance(5, 60, true, &melee(449)), 1.0);
        assert_eq!(fear_break_chance(23, 60, false, &melee(675)), 0.5);
        assert_eq!(fear_break_chance(5, 8, false, &melee(25)), 0.5);
        assert_eq!(fear_break_chance(5, 60, true, &melee(0)), 0.0);
        assert_eq!(fear_break_chance(7, 60, true, &melee(5000)), 0.0);
    }

    #[test]
    fn a_fully_absorbed_spell_does_not_match_an_unmasked_fears_default_proc() {
        let hit = ProcHit {
            victim_bits: PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
            amount: 0,
            result: PROC_EX_NORMAL_HIT | PROC_EX_ABSORB,
            spell: Some(spell_facts()),
            ..melee_hit()
        };
        let profile = ProcProfile {
            flags: PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
            ..always()
        };
        assert!(event_matches(&profile, ProcSide::Victim, &hit));
        assert!(decide(&profile, ProcSide::Victim, &hit, 0, 0).is_none());
    }

    #[test]
    fn periodic_damage_from_entangling_roots_cannot_break_its_own_holder() {
        let mut roots = aura(339, A_CONTROL, 0);
        roots.eff_p0 = M_ROOT;
        roots.proc_flags = PROC_FLAG_TAKE_HARMFUL_PERIODIC;
        let mut hit = spell_hit(
            TriggeringSpell {
                spell_id: 339,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        assert!(!holder_allows(&roots, 0, &hit));
        hit.spell.as_mut().unwrap().spell_id = 172;
        assert!(holder_allows(&roots, 0, &hit));
    }

    #[test]
    fn an_inactive_wand_hit_only_spends_a_charge_if_the_proc_allows_it() {
        let hit = ProcHit {
            dealer_bits: PROC_FLAG_SUCCESSFUL_RANGED_HIT,
            victim_bits: PROC_FLAG_TAKEN_RANGED_HIT,
            amount: 0,
            ..melee_hit()
        };
        let mut profile = ProcProfile {
            flags: PROC_FLAG_TAKEN_RANGED_HIT,
            ..always()
        };
        assert!(decide(&profile, ProcSide::Victim, &hit, 0, 0).is_none());
        profile.proc_ex = PROC_EX_TRIGGER_ALWAYS;
        assert!(decide(&profile, ProcSide::Victim, &hit, 0, 0).is_some());
    }

    #[test]
    fn periodic_heals_raise_positive_events_and_choose_the_recipients_power_bonus() {
        use lyracore_shared::{packing::power_type, spell::taxonomy::SPELL_FAMILY_DRUID};
        let mut ticks = PeriodicHits::new();
        let aura = aura(774, A_PERIODIC_HEAL, 0);
        ticks.note_heal(&aura, periodic_tick(), 0, true);
        let tick = &ticks.0[0];
        assert_eq!(tick.damage, 1);
        assert_eq!(tick.result, PROC_EX_NORMAL_HIT | PROC_EX_PERIODIC_POSITIVE);
        assert_eq!(
            taken_damage_bits(
                &tick.hit,
                PROC_FLAG_TAKE_HARMFUL_PERIODIC,
                (tick.result, tick.damage)
            ),
            PROC_FLAG_TAKE_HARMFUL_PERIODIC
        );
        for (pool, spell) in [
            (power_type::MANA, 28722),
            (power_type::RAGE, 28723),
            (power_type::ENERGY, 28724),
        ] {
            assert_eq!(
                periodic_child(4533, 0, SPELL_FAMILY_DRUID, 0x10, pool, || panic!()),
                Some(spell)
            );
        }
        assert_eq!(
            periodic_child(4537, 0, SPELL_FAMILY_DRUID, 0x40, 0, || panic!()),
            Some(28750)
        );
        assert_eq!(periodic_child(4086, 15, 9, 0, 0, || 14), Some(24406));
        assert_eq!(periodic_child(4087, 50, 9, 0, 0, || 50), None);
    }

    #[test]
    fn a_periodic_tick_raises_the_periodic_events_on_both_sides() {
        assert_eq!(hit_bits(&periodic_tick()), (0x4_0000, 0x8_0000));
    }

    #[test]
    fn direct_hits_count_damage_before_absorbs_and_periodic_ticks_after() {
        let any = PROC_FLAG_TAKEN_ANY_DAMAGE;
        let swing = swing(HitSource::MainHand);
        let absorbed = (PROC_EX_NORMAL_HIT | PROC_EX_ABSORB, 0);
        assert_eq!(
            taken_damage_bits(&swing, 8, (PROC_EX_NORMAL_HIT, 1)),
            8 | any
        );
        assert_eq!(taken_damage_bits(&swing, 8, absorbed), 8 | any);
        assert_eq!(taken_damage_bits(&swing, 8, (PROC_EX_BLOCK, 0)), 8);
        let spell = Hit::spell(HitSource::Spell, 686, false);
        assert_eq!(
            taken_damage_bits(&spell, 0x2_0000, absorbed),
            0x2_0000 | any
        );
        assert_eq!(
            taken_damage_bits(&spell, 0x2_0000, (PROC_EX_IMMUNE, 0)),
            0x2_0000
        );
        for amount in [0, 1] {
            assert_eq!(
                taken_damage_bits(&periodic_tick(), 0x8_0000, (PROC_EX_NORMAL_HIT, amount)),
                if amount == 0 { 0x8_0000 } else { 0x18_0000 }
            );
        }
    }

    #[test]
    fn avoided_auto_shots_match_the_result_and_hunter_family_mask() {
        let mut shot = Spell::blank(75, "Auto Shot");
        shot.damage_class = DAMAGE_CLASS_RANGED;
        shot.attributes_ex_2 = 0x20;
        shot.family_name = SPELL_FAMILY_HUNTER;
        shot.family_flags = 1;
        let hit = Hit::spell(HitSource::Ranged, shot.spell_id, false);
        let (dealer_bits, victim_bits) = spell_hit_bits(&hit, &shot);
        for (roll, result) in [
            (AttackOutcome::Miss, PROC_EX_MISS),
            (AttackOutcome::Dodge, PROC_EX_DODGE),
        ] {
            let event = ProcHit {
                dealer_bits,
                victim_bits,
                amount: 0,
                result: unlanded_result(roll, &hit, 0, 0).unwrap(),
                spell: Some(TriggeringSpell::of(&shot)),
                ..melee_hit()
            };
            for proc_ex in [result, PROC_EX_TRIGGER_ALWAYS] {
                let mut profile = ProcProfile {
                    flags: PROC_FLAG_SUCCESSFUL_RANGED_HIT,
                    proc_ex,
                    family_flags: 1,
                    ..always()
                };
                assert!(decide(&profile, ProcSide::Dealer, &event, 0, 0).is_some());
                profile.family_flags = 2;
                assert!(decide(&profile, ProcSide::Dealer, &event, 0, 0).is_none());
            }
        }
    }

    #[test]
    fn a_refused_heal_and_buff_have_distinct_events_and_independent_suppression() {
        let mut spell = LoadedSpell {
            header: Spell::blank(2061, "Flash Heal"),
            effects: vec![SpellEffect {
                kind: E_HEAL,
                ..SpellEffect::blank(2061, 0)
            }],
        };
        spell.header.damage_class = DAMAGE_CLASS_MAGIC;
        let hit = Hit::spell(HitSource::Spell, 2061, false);
        assert_eq!(no_damage_bits(&hit, &spell, false), (0x4000, 0x8000));
        spell.effects[0].kind = A_PERIODIC_HEAL;
        assert_eq!(no_damage_bits(&hit, &spell, false), (0x4000, 0x8000));
        spell.effects[0].kind = A_MOD_STAT;
        for (attr, expected) in [
            (0, (0x400, 0x800)),
            (0x10000, (0, 0x800)),
            (0x20000, (0x400, 0)),
            (0x30000, (0, 0)),
        ] {
            spell.header.attributes_ex_3 = attr;
            assert_eq!(no_damage_bits(&hit, &spell, false), expected);
        }
    }

    #[test]
    fn refused_casts_check_item_polarity_and_aura_exceptions() {
        let aura = CastOrigin::AuraTriggered {
            source_spell: 1,
            raising_spell: 0,
            added_points: 0,
        };
        let mut spell = Spell::blank(1, "Trigger");
        assert!(!cast_can_trigger(
            CastOrigin::Triggered,
            true,
            &spell,
            false
        ));
        assert!(cast_can_trigger(CastOrigin::Triggered, true, &spell, true));
        assert!(!cast_can_trigger(aura, false, &spell, true));
        spell.attributes_ex_3 = 0x200;
        assert!(cast_can_trigger(aura, false, &spell, true));
        spell.attributes_ex_3 = 0;
        for (family, flags) in [(3, 0x80), (5, 0x20), (6, 0x80000), (9, 4), (10, 0x200000)] {
            spell.family_name = family;
            spell.family_flags = flags;
            assert!(cast_can_trigger(aura, false, &spell, true));
            spell.family_flags = 1;
            assert!(!cast_can_trigger(aura, false, &spell, true));
        }
    }

    #[test]
    fn an_immune_projectile_keeps_trigger_eligibility_and_masks_each_side() {
        let mut spell = LoadedSpell {
            header: Spell {
                speed_yps: 14.0,
                damage_class: DAMAGE_CLASS_MAGIC,
                ..Spell::blank(1, "Projectile")
            },
            effects: vec![SpellEffect {
                kind: E_HEAL,
                ..SpellEffect::blank(1, 0)
            }],
        };
        let hit = Hit::spell(HitSource::Spell, 1, false).as_secondary_target();
        assert!(cast_can_trigger(
            CastOrigin::Triggered,
            false,
            &spell.header,
            false
        ));
        spell.header.attributes_ex_3 = 0x10000;
        assert_eq!(
            no_damage_bits(&hit, &spell, false),
            (0, PROC_FLAG_TAKE_HELPFUL_SPELL)
        );
        spell.header.damage_class = DAMAGE_CLASS_MELEE;
        spell.header.attributes_ex_3 = 0x20000;
        assert_eq!(
            no_damage_bits(&hit, &spell, true),
            (
                PROC_FLAG_SUCCESSFUL_NEGATIVE_SPELL_HIT | PROC_FLAG_MAIN_HAND_WEAPON_SWING,
                0
            )
        );
    }

    #[test]
    fn active_casts_do_not_double_direct_damage_or_count_mana_shields() {
        use lyracore_shared::spell::taxonomy::{E_DISPEL, P_MANA_SHIELD_MASK};
        let mut spell = LoadedSpell {
            header: Spell::blank(17, "Shield"),
            effects: vec![SpellEffect::blank(17, 0), SpellEffect::blank(17, 1)],
        };
        for kind in [A_PERIODIC_DAMAGE, A_PERIODIC_HEAL, A_ABSORB, E_DISPEL] {
            spell.effects[0].kind = kind;
            assert_eq!(landed_proc_amount(&spell, 1), Some(1));
            for direct in [E_HEAL, E_DAMAGE, E_POWER_BURN, E_WEAPON_STRIKE] {
                spell.effects[1].kind = direct;
                assert_eq!(landed_proc_amount(&spell, 3), None);
            }
        }
        let hit = Hit::spell(HitSource::Spell, 17, false);
        assert_eq!(no_damage_bits(&hit, &spell, true), (0x10000, 0x20000));
        assert_eq!(no_damage_bits(&hit, &spell, false), (0x400, 0x800));
        spell.effects[0].kind = A_ABSORB;
        spell.effects[0].p0_kind = P_MANA_SHIELD_MASK;
        assert_eq!(landed_proc_amount(&spell, 1), Some(0));
        spell.effects[0].kind = E_TRIGGER;
        spell.header.family_name = 3;
        spell.header.family_flags = 0x40800;
        assert_eq!(landed_proc_amount(&spell, 1), Some(1));
        spell.header.family_flags = 0x7fffffff;
        assert_eq!(landed_proc_amount(&spell, 1), Some(0));
    }

    #[test]
    fn flash_bomb_requires_a_landed_effect_to_raise_a_fear_hit() {
        for id in [5134, 29419] {
            let spell = LoadedSpell {
                header: Spell {
                    mechanic: MECHANIC_FEAR,
                    speed_yps: 14.0,
                    damage_class: DAMAGE_CLASS_MAGIC,
                    ..Spell::blank(id, "Flash Bomb")
                },
                effects: vec![SpellEffect {
                    kind: A_CONTROL,
                    ..SpellEffect::blank(id, 0)
                }],
            };
            assert!(cast_can_trigger(
                CastOrigin::Triggered,
                true,
                &spell.header,
                true
            ));
            assert_eq!(landed_proc_amount(&spell, 0), None);
            assert_eq!(landed_proc_amount(&spell, 1), Some(0));
            let hit = Hit::spell(HitSource::Spell, id, false);
            assert_eq!(
                no_damage_bits(&hit, &spell, true).1,
                PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT
            );
        }
    }

    #[test]
    fn a_landed_fear_spends_the_ward_without_counting_as_damage() {
        let spell = LoadedSpell {
            header: Spell {
                mechanic: MECHANIC_FEAR,
                damage_class: DAMAGE_CLASS_MAGIC,
                ..Spell::blank(5782, "Fear")
            },
            effects: vec![
                SpellEffect {
                    kind: A_CONTROL,
                    ..SpellEffect::blank(5782, 0)
                },
                SpellEffect {
                    kind: E_DAMAGE,
                    ..SpellEffect::blank(5782, 1)
                },
            ],
        };
        assert_eq!(landed_proc_amount(&spell, 1), Some(0));
        assert_eq!(landed_proc_amount(&spell, 3), None);
        let hit = Hit::spell(HitSource::Spell, 5782, false);
        let (dealer_bits, victim_bits) = no_damage_bits(&hit, &spell, true);
        assert_eq!(victim_bits, PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT);
        let event = ProcHit {
            dealer_bits,
            victim_bits,
            amount: 0,
            ..spell_hit(TriggeringSpell::of(&spell.header), PROC_EX_NORMAL_HIT)
        };
        let ward = ProcProfile {
            charges: 1,
            flags: victim_bits,
            ..always()
        };
        assert!(fear_ward_decide(&ward, &event).unwrap().remove_buff);
        assert!(decide(&ward, ProcSide::Victim, &event, 0, 0).is_none());
    }

    #[test]
    fn ranged_abilities_and_auto_attacks_raise_distinct_events_on_both_sides() {
        let mut spell = Spell::blank(3044, "Arcane Shot");
        spell.damage_class = DAMAGE_CLASS_RANGED;
        let bits = |source, spell: &Spell| {
            spell_hit_bits(&Hit::spell(source, spell.spell_id, false), spell)
        };
        for source in [HitSource::Spell, HitSource::Ranged, HitSource::MeleeSpell] {
            assert_eq!(bits(source, &spell), (0x100, 0x200));
        }
        for id in [2094, 23577] {
            spell.spell_id = id;
            assert_eq!(bits(HitSource::Ranged, &spell), (0, 0));
        }
        spell.spell_id = 75;
        spell.attributes_ex_2 = 0x20;
        assert_eq!(bits(HitSource::Ranged, &spell), (0x40, 0x80));
        spell.damage_class = DAMAGE_CLASS_MAGIC;
        assert_eq!(bits(HitSource::Spell, &spell), (0x40, 0x80));
    }

    #[test]
    fn class_zero_damage_uses_ability_events_unless_periodic() {
        let mut spell = Spell::blank(1, "Damage");
        let hit = Hit::spell(HitSource::Spell, 1, false);
        spell.damage_class = 0;
        assert_eq!(spell_hit_bits(&hit, &spell), (0x1000, 0x2000));
        assert_eq!(
            spell_hit_bits(&periodic_tick(), &spell),
            (0x4_0000, 0x8_0000)
        );
        spell.damage_class = DAMAGE_CLASS_MAGIC;
        assert_eq!(spell_hit_bits(&hit, &spell), (0x1_0000, 0x2_0000));
        spell.attributes_ex_3 = 0x0200_0000;
        assert_eq!(spell_hit_bits(&hit, &spell), (0x4_0000, 0x8_0000));
    }

    #[test]
    fn ascendance_starts_with_six_charges_even_with_a_proc_overlay() {
        let spell = Spell::blank(28200, "Ascendance");
        assert_eq!(frozen_profile(&spell, None).charges, 6);
        assert_eq!(frozen_profile(&spell, Some(&overlay())).charges, 6);
    }

    #[test]
    fn a_periodic_proc_fires_on_a_tick_an_absorb_took_whole_only_by_family_or_always() {
        let plain = ProcProfile {
            flags: PROC_FLAG_TAKE_HARMFUL_PERIODIC,
            chance: 100,
            ..ProcProfile::default()
        };
        let absorbed_tick = ProcHit {
            dealer_bits: PROC_FLAG_DEAL_HARMFUL_PERIODIC,
            victim_bits: PROC_FLAG_TAKE_HARMFUL_PERIODIC,
            spell: Some(spell_facts()),
            result: PROC_EX_NORMAL_HIT,
            amount: 0,
            tick_crossing: None,
            original_spell_damage: 0,
            attack_slot: equip_slot::MAINHAND,
            attack_time_ms: 2000,
        };
        let damaging_tick = ProcHit {
            amount: 1,
            ..absorbed_tick
        };
        assert!(decide(&plain, ProcSide::Victim, &damaging_tick, 0, 9_999).is_some());
        assert!(decide(&plain, ProcSide::Dealer, &damaging_tick, 0, 0).is_none());
        assert!(decide(&plain, ProcSide::Victim, &absorbed_tick, 0, 0).is_none());
        let on_hit = ProcProfile {
            proc_ex: PROC_EX_NORMAL_HIT,
            ..plain
        };
        assert!(decide(&on_hit, ProcSide::Victim, &absorbed_tick, 0, 0).is_none());

        let family = ProcProfile {
            family_flags: 0x2,
            ..plain
        };
        let tick_in_family = ProcHit {
            spell: Some(TriggeringSpell {
                family_flags: 0x2,
                ..spell_facts()
            }),
            ..absorbed_tick
        };
        assert!(decide(&family, ProcSide::Victim, &tick_in_family, 0, 0).is_some());
        let always = ProcProfile {
            proc_ex: PROC_EX_TRIGGER_ALWAYS,
            ..plain
        };
        assert!(decide(&always, ProcSide::Victim, &absorbed_tick, 0, 0).is_some());
    }

    #[test]
    fn a_proc_casts_a_scripted_trigger_spell_unless_it_is_an_unscripted_one_with_no_visual() {
        let effect = |effect_index: u8, script_id: u32| SpellEffect {
            kind: E_SCRIPTED,
            script_id,
            ..SpellEffect::blank(18350, effect_index)
        };
        assert!(placeholder(&[effect(0, 0)], || 0));
        let script_effect = SpellEffect {
            p1: 77,
            ..effect(0, 0)
        };
        assert!(!placeholder(&[script_effect], || 0));
        let touch = SpellEffect {
            spell_id: 28598,
            ..effect(0, 0)
        };
        assert!(!placeholder(&[touch], || 0));
        // Flame Attack Visual Effect (15651) has visual 2519: vmangos sends its SMSG_SPELL_GO.
        assert!(!placeholder(&[effect(0, 0)], || 2519));
        assert!(!placeholder(&[effect(0, 0), effect(1, 1)], || 0));
        assert!(!placeholder(&[], || 0));
    }

    #[test]
    fn a_queued_strike_raises_the_swing_and_the_melee_ability_events_on_both_sides() {
        assert_eq!(
            hit_bits(&Hit::spell(HitSource::MainHand, 78, false)),
            (0x0040_0000 | 0x4 | 0x10, 0x8 | 0x20)
        );
    }

    #[test]
    fn an_off_hand_swing_raises_both_dealer_bits_and_the_ordinary_taken_bit() {
        let (dealer, victim) = hit_bits(&swing(HitSource::OffHand));
        assert_eq!(dealer, 0x4 | 0x0080_0000);
        assert_eq!(victim, 0x8);
    }

    #[test]
    fn each_remaining_source_raises_its_own_event_pair() {
        assert_eq!(hit_bits(&swing(HitSource::Ranged)), (0x40, 0x80));
        assert_eq!(
            hit_bits(&Hit::spell(HitSource::MeleeSpell, 1234, false)),
            (0x0040_0010, 0x20)
        );
        assert_eq!(
            hit_bits(&Hit::spell(HitSource::Spell, 1234, false)),
            (0x1_0000, 0x2_0000)
        );
    }

    #[test]
    fn a_secondary_target_gives_its_attacker_a_harmful_spell_hit_for_a_melee_ability() {
        let first = Hit::spell(HitSource::MeleeSpell, 845, false);
        let secondary = first.as_secondary_target();
        assert_eq!(secondary_target_dealer_bits(&first, 0x4 | 0x10), 0x4 | 0x10);
        assert_eq!(
            secondary_target_dealer_bits(&secondary, 0x4 | 0x10),
            0x4 | 0x1_0000,
            "vmangos keeps the main-hand swing bit and swaps 0x10 for 0x10000"
        );
        assert_eq!(
            secondary_target_dealer_bits(&secondary, 0x40),
            0x40,
            "a hit without the melee ability bit keeps its bits"
        );
    }

    #[test]
    fn execute_damage_raises_a_melee_ability_event_even_as_a_triggered_cast() {
        assert_eq!(
            hit_bits(&Hit::spell(HitSource::Triggered, 20647, false)),
            hit_bits(&Hit::spell(HitSource::MeleeSpell, 20647, false))
        );
    }

    #[test]
    fn a_triggered_hit_raises_no_event() {
        assert_eq!(
            hit_bits(&Hit::spell(HitSource::Triggered, 6136, true)),
            (0, 0)
        );
    }

    #[test]
    fn one_proc_per_minute_off_a_two_second_weapon_is_three_and_a_third_percent() {
        let profile = ProcProfile {
            ppm: 1.0,
            ..ProcProfile::default()
        };
        assert_eq!(proc_chance_bp(&profile, ProcSide::Dealer, 2000), 333);
    }

    #[test]
    fn a_slower_weapon_procs_more_per_swing_at_the_same_rate_per_minute() {
        let profile = ProcProfile {
            ppm: 1.0,
            ..ProcProfile::default()
        };
        assert_eq!(proc_chance_bp(&profile, ProcSide::Dealer, 4000), 666);
        assert_eq!(proc_chance_bp(&profile, ProcSide::Dealer, 1000), 166);
    }

    #[test]
    fn a_rate_above_certainty_is_capped_at_certainty() {
        let profile = ProcProfile {
            ppm: 30.0,
            ..ProcProfile::default()
        };
        assert_eq!(
            proc_chance_bp(&profile, ProcSide::Dealer, 2000),
            BASIS_POINTS
        );
        let faster = ProcProfile {
            ppm: 60.0,
            ..ProcProfile::default()
        };
        assert_eq!(
            proc_chance_bp(&faster, ProcSide::Dealer, 2000),
            BASIS_POINTS
        );
    }

    #[test]
    fn the_victim_side_ignores_the_rate_and_uses_the_flat_chance() {
        let profile = ProcProfile {
            ppm: 1.0,
            chance: 50,
            ..ProcProfile::default()
        };
        assert_eq!(proc_chance_bp(&profile, ProcSide::Victim, 2000), 5_000);
        assert_eq!(proc_chance_bp(&profile, ProcSide::Dealer, 2000), 333);
    }

    #[test]
    fn a_flat_chance_at_or_above_certainty_always_passes() {
        for chance in [100u8, 101, 255] {
            let profile = ProcProfile {
                chance,
                ..ProcProfile::default()
            };
            assert_eq!(
                proc_chance_bp(&profile, ProcSide::Victim, 0),
                BASIS_POINTS,
                "chance {chance}"
            );
        }
    }

    #[test]
    fn a_proc_fires_only_on_the_side_its_mask_names() {
        let profile = always();
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 0, 0).is_some());
        assert!(decide(&profile, ProcSide::Dealer, &melee_hit(), 0, 0).is_none());
    }

    #[test]
    fn the_internal_cooldown_blocks_a_fire_before_the_roll() {
        let profile = ProcProfile {
            icd_ms: 5_000,
            ready_micros: 10_000_000,
            ..always()
        };
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 9_999_999, 0).is_none());
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 10_000_000, 0).is_some());
    }

    #[test]
    fn the_roll_passes_strictly_below_the_chance() {
        let profile = ProcProfile {
            chance: 50,
            ..always()
        };
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 0, 4_999).is_some());
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 0, 5_000).is_none());
    }

    #[test]
    fn three_charges_are_spent_one_fire_at_a_time_and_the_last_removes_the_buff() {
        let mut charges = 3u8;
        for expected in [2u8, 1, 0] {
            let profile = ProcProfile {
                charges,
                ..always()
            };
            let fire = decide(&profile, ProcSide::Victim, &melee_hit(), 0, 0).expect("fires");
            assert_eq!(fire.charges_left, expected);
            assert_eq!(fire.remove_buff, expected == 0);
            charges = fire.charges_left;
        }
    }

    #[test]
    fn a_failed_roll_leaves_the_charge_alone() {
        let profile = ProcProfile {
            chance: 50,
            charges: 3,
            ..always()
        };
        assert!(decide(&profile, ProcSide::Victim, &melee_hit(), 0, 9_999).is_none());
    }

    #[test]
    fn an_unlimited_proc_never_removes_its_buff() {
        let fire = decide(&always(), ProcSide::Victim, &melee_hit(), 0, 0).expect("fires");
        assert_eq!(fire.charges_left, 0);
        assert!(!fire.remove_buff);
    }

    #[test]
    fn setup_only_rewards_the_current_victim() {
        assert!(trigger_target_allows(15250, 7, || Some(7)));
        assert!(!trigger_target_allows(15250, 7, || Some(8)));
        assert!(!trigger_target_allows(15250, 7, || None));
        assert!(trigger_target_allows(123, 7, || None));
    }

    #[test]
    fn improved_sap_never_fires_its_trigger_spell_on_a_hit() {
        for rank in [14076, 14094, 14095] {
            assert!(!holder_allows(
                &aura(rank, A_PROC_TRIGGER, 0),
                0,
                &melee_hit()
            ));
        }
    }

    #[test]
    fn a_holder_checks_its_recipient_and_rejects_its_own_spell_even_for_taken_ticks() {
        let mut row = aura(42, A_PROC_TRIGGER, 1);
        let mut hit = spell_hit(
            TriggeringSpell {
                spell_id: 42,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        assert!(!holder_allows(&row, 0, &hit));
        row.proc_flags |= PROC_FLAG_DEAL_HARMFUL_PERIODIC;
        assert!(!holder_allows(&row, 0, &hit));
        row.proc_flags |= PROC_FLAG_TAKE_HARMFUL_PERIODIC;
        hit.victim_bits = PROC_FLAG_TAKE_HARMFUL_PERIODIC;
        assert!(!holder_allows(&row, ONLY_PROC_ON_CASTER, &hit));
        hit.spell.as_mut().unwrap().spell_id = 172;
        assert!(holder_allows(&row, ONLY_PROC_ON_CASTER, &hit));
        assert!(event_matches(
            &ProcProfile::of(&row),
            ProcSide::Victim,
            &hit
        ));
        row.caster_guid += 1;
        assert!(!holder_allows(&row, ONLY_PROC_ON_CASTER, &melee_hit()));
        assert!(holder_allows(&row, 0, &melee_hit()));
    }

    #[test]
    fn weapon_procs_check_the_attacking_hand_and_armor_procs_check_the_offhand() {
        let mut hdr = proc_header();
        hdr.equipped_item_class = i32::from(item_class::WEAPON);
        for slot in [
            equip_slot::MAINHAND,
            equip_slot::OFFHAND,
            equip_slot::RANGED,
        ] {
            assert_eq!(required_slot(&hdr, slot), Some(slot));
        }
        hdr.equipped_item_class = i32::from(item_class::ARMOR);
        assert_eq!(
            required_slot(&hdr, equip_slot::RANGED),
            Some(equip_slot::OFFHAND)
        );
        hdr.attributes_ex_3 |= NO_PROC_EQUIP_REQUIREMENT;
        assert_eq!(required_slot(&hdr, equip_slot::MAINHAND), None);
    }

    #[test]
    fn chance_modifiers_follow_rate_selection_and_precede_the_cap() {
        let profile = ProcProfile {
            chance: 20,
            ppm: 3.0,
            chance_mod: (2, 50),
            ..always()
        };
        assert_eq!(proc_chance_bp(&profile, ProcSide::Dealer, 2000), 1800);
        assert_eq!(proc_chance_bp(&profile, ProcSide::Victim, 2000), 3300);
        let reduced = ProcProfile {
            chance: 110,
            chance_mod: (-20, 0),
            ..profile
        };
        assert_eq!(proc_chance_bp(&reduced, ProcSide::Victim, 2000), 9000);
    }

    #[test]
    fn a_zero_damage_spell_needs_a_matching_exception_but_a_white_swing_does_not() {
        let hit = ProcHit {
            amount: 0,
            ..spell_hit(spell_facts(), PROC_EX_NORMAL_HIT | PROC_EX_BLOCK)
        };
        for (proc_ex, fires) in [
            (0, false),
            (PROC_EX_NORMAL_HIT, false),
            (PROC_EX_NORMAL_HIT | PROC_EX_ABSORB, false),
            (PROC_EX_NORMAL_HIT | PROC_EX_BLOCK, true),
            (PROC_EX_TRIGGER_ALWAYS, true),
        ] {
            let profile = ProcProfile {
                proc_ex,
                ..always()
            };
            assert_eq!(
                decide(&profile, ProcSide::Victim, &hit, 0, 0).is_some(),
                fires
            );
        }
        let swing = ProcHit { spell: None, ..hit };
        assert!(decide(&always(), ProcSide::Victim, &swing, 0, 0).is_some());
    }

    #[test]
    fn heartbeat_runs_only_the_holders_victim_pass_without_a_spell_or_damage() {
        let hit = ProcHit {
            dealer_bits: 0,
            victim_bits: PROC_FLAG_HEARTBEAT,
            result: 0,
            amount: 0,
            ..melee_hit()
        };
        let mut profile = ProcProfile {
            flags: PROC_FLAG_HEARTBEAT,
            school_mask: 4,
            ..always()
        };
        assert!(decide(&profile, ProcSide::Victim, &hit, 0, 0).is_some());
        assert!(decide(&profile, ProcSide::Dealer, &hit, 0, 0).is_none());
        profile.proc_ex = PROC_EX_CAST_END;
        assert!(!event_matches(&profile, ProcSide::Victim, &hit));
    }

    #[test]
    fn cast_end_is_caster_only_and_preserves_the_selected_targets_result() {
        let profile = ProcProfile {
            flags: PROC_FLAG_SUCCESSFUL_MELEE_HIT,
            proc_ex: PROC_EX_CAST_END,
            ..always()
        };
        for (miss, quality) in [
            (None, 0),
            (Some(CAST_MISS_NONE), PROC_EX_CRITICAL_HIT),
            (Some(CAST_MISS_RESIST), PROC_EX_RESIST),
        ] {
            let result = cast_end_result(miss, true);
            assert_eq!(result, PROC_EX_CAST_END | quality);
            let hit = spell_hit(spell_facts(), result);
            assert!(event_matches(&profile, ProcSide::Dealer, &hit));
            assert!(!event_matches(&profile, ProcSide::Victim, &hit));
        }
        assert!(!event_matches(&profile, ProcSide::Dealer, &melee_hit()));
    }

    #[test]
    fn trap_activation_bypasses_school_and_result_but_keeps_phase_and_effect_mask() {
        let hit = ProcHit {
            dealer_bits: PROC_FLAG_ON_TRAP_ACTIVATION,
            ..spell_hit(spell_facts(), PROC_EX_NORMAL_HIT)
        };
        let trap = ProcProfile {
            flags: PROC_FLAG_ON_TRAP_ACTIVATION,
            school_mask: 4,
            proc_ex: PROC_EX_CRITICAL_HIT,
            ..always()
        };
        assert!(event_matches(&trap, ProcSide::Dealer, &hit));
        let cast = ProcProfile {
            proc_ex: PROC_EX_CAST_END | PROC_EX_TRIGGER_ALWAYS,
            ..trap
        };
        assert!(!event_matches(&cast, ProcSide::Dealer, &hit));
        let masked = ProcProfile {
            family_flags: 1,
            ..trap
        };
        assert!(event_matches(&masked, ProcSide::Dealer, &hit));
        assert!(!effect_matches(&masked, &hit));
        let sibling = ProcProfile {
            family_flags: hit.spell.unwrap().family_flags,
            ..masked
        };
        assert!(effect_matches(&sibling, &hit));
    }

    #[test]
    fn no_periodic_rejects_ticks_even_when_the_hit_quality_matches() {
        let profile = ProcProfile {
            flags: PROC_FLAG_TAKE_HARMFUL_PERIODIC,
            proc_ex: PROC_EX_NORMAL_HIT | PROC_EX_NO_PERIODIC,
            ..always()
        };
        let tick = ProcHit {
            victim_bits: PROC_FLAG_TAKE_HARMFUL_PERIODIC,
            ..melee_hit()
        };
        assert!(!event_matches(&profile, ProcSide::Victim, &tick));
        let unconditional = ProcProfile {
            proc_ex: PROC_EX_TRIGGER_ALWAYS | PROC_EX_NO_PERIODIC,
            ..profile
        };
        assert!(event_matches(&unconditional, ProcSide::Victim, &tick));
    }

    #[test]
    fn proc_ex_selects_the_hit_quality() {
        let crit_hit = ProcHit {
            result: PROC_EX_CRITICAL_HIT,
            ..melee_hit()
        };
        let crit_only = ProcProfile {
            proc_ex: PROC_EX_CRITICAL_HIT,
            ..always()
        };
        assert!(decide(&crit_only, ProcSide::Victim, &crit_hit, 0, 0).is_some());
        assert!(decide(&crit_only, ProcSide::Victim, &melee_hit(), 0, 0).is_none());

        let normal_only = ProcProfile {
            proc_ex: PROC_EX_NORMAL_HIT,
            ..always()
        };
        assert!(decide(&normal_only, ProcSide::Victim, &melee_hit(), 0, 0).is_some());
        assert!(decide(&normal_only, ProcSide::Victim, &crit_hit, 0, 0).is_none());

        for proc_ex in [0, PROC_EX_NORMAL_HIT | PROC_EX_CRITICAL_HIT] {
            let any = ProcProfile {
                proc_ex,
                ..always()
            };
            assert!(decide(&any, ProcSide::Victim, &melee_hit(), 0, 0).is_some());
            assert!(decide(&any, ProcSide::Victim, &crit_hit, 0, 0).is_some());
        }
    }

    #[test]
    fn a_proc_that_triggers_always_fires_on_an_avoided_swing_and_any_other_does_not() {
        let missed = ProcHit {
            result: PROC_EX_MISS,
            ..melee_hit()
        };
        let flurry = ProcProfile {
            proc_ex: PROC_EX_TRIGGER_ALWAYS,
            charges: 3,
            ..always()
        };
        assert!(decide(&flurry, ProcSide::Victim, &missed, 0, 0).is_some());
        assert!(decide(&always(), ProcSide::Victim, &missed, 0, 0).is_none());
    }

    #[test]
    fn a_proc_that_names_a_result_fires_only_on_that_result() {
        let on_block = ProcProfile {
            proc_ex: PROC_EX_BLOCK,
            ..always()
        };
        let blocked = ProcHit {
            result: PROC_EX_NORMAL_HIT | PROC_EX_BLOCK,
            ..melee_hit()
        };
        assert!(decide(&on_block, ProcSide::Victim, &blocked, 0, 0).is_some());
        assert!(decide(&on_block, ProcSide::Victim, &melee_hit(), 0, 0).is_none());

        let on_dodge = ProcProfile {
            proc_ex: PROC_EX_DODGE,
            ..always()
        };
        let dodged = ProcHit {
            result: PROC_EX_DODGE,
            ..melee_hit()
        };
        assert!(decide(&on_dodge, ProcSide::Victim, &dodged, 0, 0).is_some());
        assert!(decide(&on_dodge, ProcSide::Victim, &melee_hit(), 0, 0).is_none());
    }

    #[test]
    fn a_blocked_hit_still_fires_a_proc_on_hits() {
        let blocked = ProcHit {
            result: PROC_EX_NORMAL_HIT | PROC_EX_BLOCK,
            ..melee_hit()
        };
        assert!(decide(&always(), ProcSide::Victim, &blocked, 0, 0).is_some());
    }

    fn aura(spell_id: u32, eff_kind: u8, proc_charges: u8) -> Aura {
        Aura {
            id: 0,
            target_guid: 1,
            caster_guid: 1,
            spell_id,
            slot: 0,
            level: 60,
            flags: 0,
            applied_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind,
            amount: 0,
            eff_p0: 0,
            eff_p0_kind: 0,
            eff_p1: 0,
            period_ms: 0,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros: 0,
            channel_target: 0,
            enters_combat: false,
            proc_flags: PROC_FLAG_TAKEN_MELEE_HIT,
            proc_chance: 100,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn obsidian_armor_uses_the_first_magic_school_and_healing_touch_refunds_only_druids() {
        assert_eq!(
            [1, 2, 4, 8, 16, 32, 64, 6, 0].map(armor_resistance),
            [
                None,
                Some(27536),
                Some(27533),
                Some(27538),
                Some(27534),
                Some(27535),
                Some(27540),
                Some(27536),
                None
            ]
        );
        let armor = [aura(27539, A_FLAG, 0)];
        assert!(takes_part(&armor));
        let refund = aura(28847, A_FLAG, 0);
        assert!(direct_heal_proc(&refund, 7));
        assert!(!direct_heal_proc(&refund, 11));
    }

    #[test]
    fn viscidus_freeze_counts_uncharged_dummy_procs() {
        assert!(takes_part(&[aura(25937, A_FLAG, 0)]));
        assert!(!takes_part(&[aura(25937, A_MOD_STAT, 0)]));
    }

    #[test]
    fn a_charged_aura_takes_part_in_the_proc_pass_whatever_its_effect() {
        assert!(takes_part(&[aura(588, A_MOD_RESISTANCE, 20)]));
        assert!(takes_part(&[aura(324, A_PROC_DAMAGE, 0)]));
        assert!(!takes_part(&[aura(1243, A_MOD_STAT, 0)]));
    }

    #[test]
    fn ignite_ranks_add_truncated_ticks_and_refresh_the_first_mages_burn_at_five() {
        let mut burn = aura(
            IGNITE,
            lyracore_shared::spell::taxonomy::A_PERIODIC_DAMAGE,
            0,
        );
        burn.period_ms = 2000;
        burn.caster_guid = 42;
        let start = spacetimedb::Timestamp::UNIX_EPOCH;
        for (rank, talent) in [11119, 11120, 12846, 12847, 12848].into_iter().enumerate() {
            assert!(takes_part(&[aura(talent, A_FLAG, 0)]));
            let contribution = (ignite_fraction(talent).unwrap() * 109.0) as i32;
            assert_eq!(contribution, [4, 8, 13, 17, 21][rank]);
            if rank == 0 {
                burn.amount = contribution;
            } else {
                refresh_ignite(&mut burn, contribution, start);
            }
        }
        assert_eq!((burn.stacks, burn.amount), (5, 63));
        let later = spacetimedb::Timestamp::from_micros_since_unix_epoch(1_000_000);
        refresh_ignite(&mut burn, 100, later);
        assert_eq!((burn.stacks, burn.amount, burn.caster_guid), (5, 63, 42));
        assert_eq!(burn.next_tick_micros, 3_000_000);
        assert_eq!(burn.expires_at.to_micros_since_unix_epoch(), 5_000_000);
    }

    #[test]
    fn set_bonus_holders_roll_without_charges() {
        for (id, family) in [
            (23582, 8),
            (26169, 6),
            (28719, 7),
            (28764, 0),
            (28789, 10),
            (28809, 6),
        ] {
            let holder = [aura(id, A_FLAG, 0)];
            assert!(takes_part(&holder));
            assert_eq!(
                direct_heal_proc(&holder[0], family),
                matches!(id, 26169 | 28719 | 28789 | 28809)
            );
            assert!(!takes_part(&[aura(id, A_MOD_STAT, 0)]));
        }
        assert!(!takes_part(&[aura(24746, A_FLAG, 0)]));
    }

    #[test]
    fn shaman_dummy_procs_participate_without_charges() {
        for id in [28823, 28849] {
            let holder = [aura(id, A_FLAG, 0)];
            assert!(takes_part(&holder));
        }
        assert!(!takes_part(&[aura(29203, A_FLAG, 0)]));
    }

    #[test]
    fn a_charged_spell_modifier_is_left_to_the_spell_that_uses_it() {
        assert!(!takes_part(&[aura(16870, A_SPELLMOD_PCT, 1)]));
        assert!(!takes_part(&[
            aura(16166, A_SPELLMOD_FLAT, 1),
            aura(16166, A_SPELLMOD_PCT, 1)
        ]));
    }

    fn spell_hit(spell: TriggeringSpell, result: u32) -> ProcHit {
        ProcHit {
            spell: Some(spell),
            result,
            ..melee_hit()
        }
    }

    #[test]
    fn inner_fire_spends_only_on_a_hit_that_dealt_damage() {
        let inner_fire = HolderSpell {
            family_name: SPELL_FAMILY_PRIEST,
            family_flags: FAMILY_FLAG_PRIEST_INNER_FIRE,
            ..HolderSpell::default()
        };
        let row = aura(588, A_MOD_RESISTANCE, 20);
        let absorbed = ProcHit {
            result: PROC_EX_NORMAL_HIT | PROC_EX_ABSORB,
            amount: 0,
            ..melee_hit()
        };
        assert_eq!(
            effect_proc(&row, &inner_fire, 20, &melee_hit()),
            AuraProc::Fired
        );
        assert_eq!(
            effect_proc(&row, &inner_fire, 20, &absorbed),
            AuraProc::Failed
        );
    }

    #[test]
    fn flurry_keeps_its_last_charge_on_a_crit() {
        let flurry = HolderSpell {
            visual_id: FLURRY_VISUAL,
            ..HolderSpell::default()
        };
        let mut row = aura(12970, A_MOD_SPEED, 1);
        row.eff_p0 = i32::from(SPEED_SWING);
        let crit = ProcHit {
            result: PROC_EX_CRITICAL_HIT,
            ..melee_hit()
        };
        assert_eq!(effect_proc(&row, &flurry, 1, &crit), AuraProc::Failed);
        assert_eq!(effect_proc(&row, &flurry, 2, &crit), AuraProc::Fired);
        assert_eq!(effect_proc(&row, &flurry, 1, &melee_hit()), AuraProc::Fired);
        assert_eq!(
            effect_proc(&row, &HolderSpell::default(), 1, &crit),
            AuraProc::Fired,
            "another melee haste Aura has no such rule"
        );
    }

    #[test]
    fn a_cast_speed_charge_is_spent_only_by_a_spell_with_a_cast_time() {
        let mut focus = aura(18803, A_MOD_SPEED, 1);
        focus.eff_p0 = i32::from(SPEED_CAST);
        let spell = HolderSpell::default();
        let cast = spell_hit(
            TriggeringSpell {
                cast_time_ms: 1500,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        let instant = spell_hit(spell_facts(), PROC_EX_NORMAL_HIT);
        assert_eq!(effect_proc(&focus, &spell, 1, &cast), AuraProc::Fired);
        assert_eq!(effect_proc(&focus, &spell, 1, &instant), AuraProc::Failed);
        assert_eq!(
            effect_proc(&focus, &spell, 1, &melee_hit()),
            AuraProc::Failed
        );
    }

    #[test]
    fn fear_ward_fires_on_a_fear_whatever_its_result_and_on_no_other_spell() {
        let profile = ProcProfile {
            flags: PROC_FLAG_TAKEN_NEGATIVE_SPELL_HIT,
            chance: 100,
            proc_ex: PROC_EX_NORMAL_HIT,
            charges: 1,
            ..ProcProfile::default()
        };
        let fear = TriggeringSpell {
            mechanic: MECHANIC_FEAR,
            ..spell_facts()
        };
        let refused_fear = spell_hit(fear, PROC_EX_IMMUNE);
        let fire = fear_ward_decide(&profile, &refused_fear).expect("a refused fear fires");
        assert!(fire.remove_buff);
        assert_eq!(
            decide(&profile, ProcSide::Victim, &refused_fear, 0, 0),
            None,
            "its proc event names a normal hit, which a refused fear is not"
        );
        assert_eq!(
            fear_ward_decide(&profile, &spell_hit(spell_facts(), PROC_EX_NORMAL_HIT)),
            None
        );
    }

    #[test]
    fn a_mechanic_immunity_charge_is_spent_only_by_a_spell_of_that_mechanic() {
        let mut fear_ward = aura(6346, A_IMMUNITY, 1);
        fear_ward.eff_p0 = i32::from(MECHANIC_FEAR);
        fear_ward.eff_p0_kind = P_MECHANIC;
        let spell = HolderSpell::default();
        let fear = spell_hit(
            TriggeringSpell {
                mechanic: MECHANIC_FEAR,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        let frostbolt = spell_hit(spell_facts(), PROC_EX_NORMAL_HIT);
        assert_eq!(effect_proc(&fear_ward, &spell, 1, &fear), AuraProc::Fired);
        assert_eq!(
            effect_proc(&fear_ward, &spell, 1, &frostbolt),
            AuraProc::Failed
        );
        let mut mask = fear_ward;
        mask.eff_p1 = 147;
        mask.eff_p0 = 817;
        assert_eq!(
            effect_proc(&mask, &spell, 1, &frostbolt),
            AuraProc::Fired,
            "aura 147 has HandleNULLProc, which fires on any spell"
        );
    }

    #[test]
    fn a_school_power_cost_charge_is_spent_only_by_a_costly_spell_of_its_schools() {
        let mut header = Spell::blank(1, "Cost fixture");
        header.cost_per_level = 1;
        assert!(!TriggeringSpell::of(&header).has_cost);
        header.cost_percentage = 1;
        assert!(TriggeringSpell::of(&header).has_cost);

        // Insight 18820: aura 73 with every school but physical.
        let mut insight = aura(18820, A_MOD_POWER_COST_FLAT, 1);
        insight.eff_p0 = 0x7E;
        let mut holy_only = aura(1, A_MOD_POWER_COST_PCT, 1);
        holy_only.eff_p0 = 0x2;
        let spell = HolderSpell::default();
        let costly = |school_mask| {
            spell_hit(
                TriggeringSpell {
                    school_mask,
                    has_cost: true,
                    ..spell_facts()
                },
                PROC_EX_NORMAL_HIT,
            )
        };
        let free = spell_hit(
            TriggeringSpell {
                school_mask: 0x4,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        assert_eq!(
            effect_proc(&insight, &spell, 1, &costly(0x4)),
            AuraProc::Fired
        );
        assert_eq!(
            effect_proc(&insight, &spell, 1, &costly(SCHOOL_MASK_PHYSICAL)),
            AuraProc::Failed
        );
        assert_eq!(effect_proc(&insight, &spell, 1, &free), AuraProc::Failed);
        assert_eq!(
            effect_proc(&holy_only, &spell, 1, &costly(0x4)),
            AuraProc::Failed
        );
    }

    #[test]
    fn reflection_charges_require_a_matching_spell_school() {
        let mut row = aura(1, lyracore_shared::spell::taxonomy::A_REFLECT_SCHOOL, 1);
        row.eff_p0 = 4;
        let spell = HolderSpell::default();
        let reflected = |school_mask| {
            spell_hit(
                TriggeringSpell {
                    school_mask,
                    ..spell_facts()
                },
                PROC_EX_REFLECT,
            )
        };
        assert_eq!(effect_proc(&row, &spell, 1, &reflected(4)), AuraProc::Fired);
        assert_eq!(
            effect_proc(&row, &spell, 1, &reflected(8)),
            AuraProc::Failed
        );
        assert_eq!(effect_proc(&row, &spell, 1, &melee_hit()), AuraProc::Failed);
    }

    #[test]
    fn a_flat_damage_charge_is_spent_only_by_a_hit_of_its_school() {
        let mut row = aura(24389, A_MOD_DAMAGE_DONE_FLAT, 1);
        row.eff_p0 = 0x4;
        let spell = HolderSpell::default();
        let fire = spell_hit(
            TriggeringSpell {
                school_mask: 0x4,
                ..spell_facts()
            },
            PROC_EX_NORMAL_HIT,
        );
        assert_eq!(effect_proc(&row, &spell, 1, &fire), AuraProc::Fired);
        assert_eq!(effect_proc(&row, &spell, 1, &melee_hit()), AuraProc::Failed);
    }

    #[test]
    fn a_spell_that_burns_charges_on_failure_spends_only_when_every_effect_failed() {
        let burns = SPELL_ATTR_PROC_FAILURE_BURNS_CHARGE;
        assert!(!spends_charge(burns, &[AuraProc::Fired]));
        assert!(spends_charge(burns, &[AuraProc::Failed]));
        assert!(spends_charge(0, &[AuraProc::Fired]));
        assert!(!spends_charge(0, &[AuraProc::Fired, AuraProc::Failed]));
        assert!(spends_charge(0, &[AuraProc::Fired, AuraProc::Ineligible]));
        assert!(!spends_charge(burns, &[AuraProc::Ineligible]));
    }

    #[test]
    fn repeated_set_effects_roll_as_separate_holders_with_their_own_siblings() {
        let effects = [1, 1, 2, 2].into_iter().map(|effect_id| {
            let mut row = aura(7597, A_PROC_TRIGGER, 0);
            row.effect_id = effect_id;
            (row, 0)
        });
        let holders = group_holders(effects);
        assert_eq!(holders.len(), 2);
        for holder in holders {
            assert_eq!(
                holder.iter().map(|row| row.effect_id).collect::<Vec<_>>(),
                [1, 2]
            );
        }
    }

    #[test]
    fn each_equipped_item_of_one_spell_is_its_own_holder() {
        let mut first = aura(16511, A_MOD_STAT, 3);
        first.id = 1;
        let mut second = aura(16511, A_MOD_STAT, 3);
        second.id = 2;
        let mut sibling = aura(16511, A_MOD_RESISTANCE, 3);
        sibling.id = 3;
        let holders = group_holders([(first, 10), (second, 11), (sibling, 10)]);
        let ids: Vec<Vec<u64>> = holders
            .iter()
            .map(|holder| holder.iter().map(|row| row.id).collect())
            .collect();
        assert_eq!(ids, [vec![1, 3], vec![2]]);
    }

    #[test]
    fn an_absorbed_swing_keeps_its_quality_and_adds_the_absorb() {
        let swing = Hit::weapon(HitSource::MainHand, false);
        let blocked = swing.with_block(10);
        let crit = Hit::weapon(HitSource::MainHand, true);
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &swing, 0, 40),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_ABSORB)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Crit, &crit, 0, 40),
            Some(PROC_EX_CRITICAL_HIT | PROC_EX_ABSORB)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Block, &blocked, 0, 30),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_BLOCK | PROC_EX_ABSORB)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Block, &blocked, 0, 0),
            Some(PROC_EX_BLOCK),
            "a full block raises the block alone"
        );
        assert_eq!(unlanded_result(AttackOutcome::Normal, &swing, 5, 40), None);
    }

    #[test]
    fn a_landed_hit_an_absorb_took_part_of_adds_the_absorb() {
        let swing = Hit::weapon(HitSource::MainHand, false);
        let crit = Hit::spell(HitSource::Spell, 133, true);
        let blocked = swing.with_block(10);
        assert_eq!(landed_result(&swing, 0), PROC_EX_NORMAL_HIT);
        assert_eq!(
            landed_result(&swing, 7),
            PROC_EX_NORMAL_HIT | PROC_EX_ABSORB
        );
        assert_eq!(
            landed_result(&crit, 7),
            PROC_EX_CRITICAL_HIT | PROC_EX_ABSORB
        );
        assert_eq!(
            landed_result(&blocked, 7),
            PROC_EX_NORMAL_HIT | PROC_EX_BLOCK | PROC_EX_ABSORB
        );
    }

    #[test]
    fn a_fully_blocked_ranged_hit_keeps_its_quality_beside_the_block() {
        let shot = Hit::weapon(HitSource::Ranged, false).with_block(10);
        let crit = Hit::spell(HitSource::Ranged, 2643, true).with_block(10);
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &shot, 0, 0),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_BLOCK)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Crit, &crit, 0, 0),
            Some(PROC_EX_CRITICAL_HIT | PROC_EX_BLOCK)
        );
    }

    #[test]
    fn a_fully_blocked_cast_spell_keeps_its_quality_beside_the_block() {
        let strike = Hit::spell(HitSource::MeleeSpell, 12294, false).with_block(10);
        let crit = Hit::spell(HitSource::MeleeSpell, 12294, true).with_block(10);
        let bloodthirst = Hit::spell(HitSource::Spell, 23881, false).with_block(10);
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &strike, 0, 0),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_BLOCK)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &bloodthirst, 0, 0),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_BLOCK)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Crit, &crit, 0, 0),
            Some(PROC_EX_CRITICAL_HIT | PROC_EX_BLOCK)
        );
        let landed = Hit::spell(HitSource::MeleeSpell, 12294, false);
        assert_eq!(unlanded_result(AttackOutcome::Normal, &landed, 0, 0), None);
    }

    #[test]
    fn a_seated_victim_gains_no_crit_proc_from_a_white_swing_but_does_from_a_queued_strike() {
        let crit = PROC_EX_CRITICAL_HIT | PROC_EX_BLOCK;
        let white = Hit::weapon(HitSource::MainHand, true).on_seated_victim(true);
        assert_eq!(victim_result(&white, crit), PROC_EX_BLOCK);
        let off_hand = Hit::weapon(HitSource::OffHand, true).on_seated_victim(true);
        assert_eq!(victim_result(&off_hand, crit), PROC_EX_BLOCK);
        let strike = Hit::spell(HitSource::MainHand, 78, true).on_seated_victim(true);
        assert_eq!(victim_result(&strike, crit), crit);
        let standing = Hit::weapon(HitSource::MainHand, true);
        assert_eq!(victim_result(&standing, crit), crit);
    }

    #[test]
    fn a_spell_its_table_blocks_whole_raises_the_block_alone() {
        let kick = Hit::spell(HitSource::MeleeSpell, 1766, false);
        assert_eq!(
            unlanded_result(AttackOutcome::Block, &kick, 0, 0),
            Some(PROC_EX_BLOCK)
        );
    }

    #[test]
    fn a_fully_blocked_queued_strike_keeps_its_quality_beside_the_block() {
        let strike = Hit::spell(HitSource::MainHand, 78, false).with_block(10);
        let crit = Hit::spell(HitSource::MainHand, 78, true).with_block(10);
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &strike, 0, 0),
            Some(PROC_EX_NORMAL_HIT | PROC_EX_BLOCK)
        );
        assert_eq!(
            unlanded_result(AttackOutcome::Crit, &crit, 0, 0),
            Some(PROC_EX_CRITICAL_HIT | PROC_EX_BLOCK)
        );
        let white = Hit::weapon(HitSource::MainHand, false).with_block(10);
        assert_eq!(
            unlanded_result(AttackOutcome::Block, &white, 0, 0),
            Some(PROC_EX_BLOCK)
        );
    }

    #[test]
    fn a_fully_resisted_ranged_hit_still_raises_a_normal_hit() {
        let shot = Hit::weapon(HitSource::Ranged, false);
        assert_eq!(
            unlanded_result(AttackOutcome::Normal, &shot, 0, 0),
            Some(PROC_EX_NORMAL_HIT)
        );
        assert_eq!(unlanded_result(AttackOutcome::Normal, &shot, 4, 0), None);
    }

    #[test]
    fn a_holder_rolls_with_the_most_charges_and_the_latest_cooldown_of_its_effects() {
        let mut first = aura(20925, A_PROC_DAMAGE, 4);
        first.proc_ready_micros = 5;
        let mut second = aura(20925, A_MOD_COMBAT, 0);
        second.proc_ready_micros = 9;
        let profile = holder_profile(&[first, second]);
        assert_eq!((profile.charges, profile.ready_micros), (4, 9));
    }

    #[test]
    fn the_school_filter_admits_only_a_spell_of_the_named_school() {
        let fire_only = ProcProfile {
            flags: PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
            school_mask: 0x4,
            ..always()
        };
        let spell_hit = |school_mask| ProcHit {
            victim_bits: PROC_FLAG_TAKEN_MELEE_SPELL_HIT,
            spell: Some(TriggeringSpell {
                school_mask,
                family_name: 0,
                family_flags: 0,
                ..spell_facts()
            }),
            ..melee_hit()
        };
        assert!(decide(&fire_only, ProcSide::Victim, &spell_hit(0x4), 0, 0).is_some());
        assert!(decide(&fire_only, ProcSide::Victim, &spell_hit(0x10), 0, 0).is_none());
    }

    #[test]
    fn a_swing_is_judged_as_physical_by_a_school_filter_and_not_at_all_by_a_family_one() {
        let swing = melee_hit();
        assert!(swing.spell.is_none(), "a swing carries no spell");

        let fire_only = ProcProfile {
            school_mask: 0x4,
            ..always()
        };
        assert!(decide(&fire_only, ProcSide::Victim, &swing, 0, 0).is_none());

        let physical_only = ProcProfile {
            school_mask: SCHOOL_MASK_PHYSICAL,
            ..always()
        };
        assert!(decide(&physical_only, ProcSide::Victim, &swing, 0, 0).is_some());

        let mage_frost = ProcProfile {
            family_name: 3,
            family_flags: 0x20,
            ..always()
        };
        assert!(decide(&mage_frost, ProcSide::Victim, &swing, 0, 0).is_some());
    }

    #[test]
    fn the_family_filter_matches_the_name_then_the_flags() {
        let mage_frost = ProcProfile {
            family_name: 3,
            family_flags: 0x20,
            ..always()
        };
        let spell = |family_name, family_flags| ProcHit {
            spell: Some(TriggeringSpell {
                school_mask: 0,
                family_name,
                family_flags,
                ..spell_facts()
            }),
            ..melee_hit()
        };
        assert!(decide(&mage_frost, ProcSide::Victim, &spell(3, 0x20), 0, 0).is_some());
        assert!(decide(&mage_frost, ProcSide::Victim, &spell(3, 0x40), 0, 0).is_none());
        assert!(decide(&mage_frost, ProcSide::Victim, &spell(4, 0x20), 0, 0).is_none());

        let any_mage = ProcProfile {
            family_name: 3,
            family_flags: 0,
            ..always()
        };
        assert!(decide(&any_mage, ProcSide::Victim, &spell(3, 0x40), 0, 0).is_some());
    }

    #[test]
    fn shadow_trance_and_netherwind_focus_freeze_one_charge() {
        for spell_id in ONE_CHARGE_MODIFIERS {
            let hdr = crate::Spell::blank(spell_id, "Charged modifier");
            assert_eq!(frozen_profile(&hdr, None).charges, 1);
        }
    }

    fn proc_header() -> Spell {
        let mut hdr = crate::Spell::blank(168, "Frost Armor");
        hdr.proc_flags = 0x28;
        hdr.proc_chance = 100;
        hdr.proc_charges = 3;
        hdr
    }

    fn overlay() -> SpellProcEvent {
        SpellProcEvent {
            spell_id: 168,
            proc_flags: 0,
            proc_ex: 0,
            school_mask: 0,
            family_name: 0,
            family_flags: 0,
            effect_masks: false,
            mask_0: 0,
            mask_1: 0,
            mask_2: 0,
            ppm_rate: 0.0,
            custom_chance: 0,
            icd_ms: 0,
        }
    }

    #[test]
    fn an_aura_freezes_its_spells_header() {
        let hdr = proc_header();
        let frozen = frozen_profile(&hdr, None);
        assert_eq!(frozen.flags, 0x28);
        assert_eq!(frozen.chance, 100);
        assert_eq!(frozen.charges, 3);
        assert_eq!(frozen.ppm, 0.0);
        assert_eq!(frozen.icd_ms, 0);
        assert_eq!(frozen.proc_ex, 0);
        assert_eq!(frozen.school_mask, 0);
        assert_eq!(frozen.family_name, 0);
    }

    #[test]
    fn the_overlay_supplies_the_rate_cooldown_hit_rule_and_filter() {
        let frozen = frozen_profile(
            &proc_header(),
            Some(&SpellProcEvent {
                proc_ex: PROC_EX_CRITICAL_HIT,
                school_mask: 0x4,
                family_name: 3,
                family_flags: 0x20,
                ppm_rate: 2.0,
                icd_ms: 45_000,
                ..overlay()
            }),
        );
        assert_eq!(frozen.proc_ex, PROC_EX_CRITICAL_HIT);
        assert_eq!(frozen.school_mask, 0x4);
        assert_eq!(frozen.family_name, 3);
        assert_eq!(frozen.family_flags, 0x20);
        assert_eq!(frozen.ppm, 2.0);
        assert_eq!(frozen.icd_ms, 45_000);
        assert_eq!(frozen.charges, 3, "charges only ever come from the header");
    }

    #[test]
    fn a_non_zero_flag_override_replaces_the_header_mask_and_zero_keeps_it() {
        let overridden = frozen_profile(
            &proc_header(),
            Some(&SpellProcEvent {
                proc_flags: PROC_FLAG_SUCCESSFUL_MELEE_HIT,
                ..overlay()
            }),
        );
        assert_eq!(overridden.flags, PROC_FLAG_SUCCESSFUL_MELEE_HIT);

        let kept = frozen_profile(&proc_header(), Some(&overlay()));
        assert_eq!(kept.flags, 0x28);
    }

    #[test]
    fn a_custom_chance_replaces_the_header_chance_and_zero_keeps_it() {
        let custom = frozen_profile(
            &proc_header(),
            Some(&SpellProcEvent {
                custom_chance: 15,
                ..overlay()
            }),
        );
        assert_eq!(custom.chance, 15);

        let kept = frozen_profile(&proc_header(), Some(&overlay()));
        assert_eq!(kept.chance, 100);
    }

    #[test]
    fn the_rate_beats_the_custom_chance_on_the_dealer_side_only() {
        let frozen = frozen_profile(
            &proc_header(),
            Some(&SpellProcEvent {
                custom_chance: 15,
                ppm_rate: 1.0,
                ..overlay()
            }),
        );
        assert_eq!(proc_chance_bp(&frozen, ProcSide::Dealer, 2000), 333);
        assert_eq!(proc_chance_bp(&frozen, ProcSide::Victim, 2000), 1_500);
    }
}
