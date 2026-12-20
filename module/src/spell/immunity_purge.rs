//! vmangos `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`: an immunity Aura that lands removes the Auras
//! it makes its unit immune to. See docs/schema.md#immunity-purge.

use std::collections::HashSet;

use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_IMMUNITY, M_FEAR, M_POLY, M_STUN, P_MECHANIC, P_RAW, P_SCHOOL_MASK,
};
use spacetimedb::ReducerContext;

use super::control::{
    is_feared, is_mechanic_immunity_mask, source_aura, SOURCE_AURA_MASK, SOURCE_STATE_IMMUNITY,
    SPELL_ATTR_NO_IMMUNITIES,
};
use super::formulas::dispel_mask;
use super::school_immunity::SOURCE_SCHOOL_IMMUNITY;
use super::{auras_on, shed_auras, CastRefusalReason as Reason};
use crate::{game_spell, game_spell_effect, Aura, Spell, SpellEffect};

pub(super) const SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT: u32 = 0x8000;
const SOURCE_DISPEL_IMMUNITY: i32 = 41;

enum Purge {
    Mechanics(u32),
    AuraType(i32),
    DispelTypes(u32),
    Schools(u8),
}

impl Purge {
    // A school immunity purges only from a helpful Spell.
    fn of(spell: &Spell, effect: &SpellEffect) -> Option<Self> {
        Self::from_effect(effect)
            .filter(|purge| !matches!(purge, Self::Schools(_)) || !spell.negative())
    }

    fn from_effect(effect: &SpellEffect) -> Option<Self> {
        match (effect.kind, effect.p0_kind, effect.p1 & SOURCE_AURA_MASK) {
            (A_IMMUNITY, P_MECHANIC, _) if is_mechanic_immunity_mask(effect.p1) => {
                Some(Self::Mechanics(effect.p0 as u32))
            }
            (A_IMMUNITY, P_MECHANIC, _) => Some(Self::Mechanics(mechanic_bit(effect.p0))),
            (A_IMMUNITY, P_RAW, SOURCE_STATE_IMMUNITY) => Some(Self::AuraType(effect.p0)),
            (A_IMMUNITY, P_SCHOOL_MASK, SOURCE_SCHOOL_IMMUNITY) => {
                Some(Self::Schools(effect.p0 as u8))
            }
            (A_FLAG, _, SOURCE_DISPEL_IMMUNITY) => dispel_mask(effect.p0).map(|mask| {
                Self::DispelTypes(if effect.spell_id == 20594 {
                    mask | (1 << 3)
                } else {
                    mask
                })
            }),
            _ => None,
        }
    }

    fn takes(&self, ctx: &ReducerContext, aura: &Aura, spell: &Spell) -> bool {
        let unaffected = spell.attributes & SPELL_ATTR_NO_IMMUNITIES != 0;
        match *self {
            Self::Mechanics(mask) => !unaffected && mechanics_of(ctx, aura, spell) & mask != 0,
            Self::Schools(mask) => !unaffected && spell.school_mask & mask != 0 && spell.negative(),
            Self::AuraType(aura_type) => source_aura(aura.eff_kind, aura.eff_p1) == Some(aura_type),
            Self::DispelTypes(mask) => dispel_in(mask, spell),
        }
    }
}

fn dispel_in(mask: u32, spell: &Spell) -> bool {
    1u32.checked_shl(u32::from(spell.dispel_type)).unwrap_or(0) & mask != 0
}

fn mechanic_bit(mechanic: i32) -> u32 {
    if (1..=32).contains(&mechanic) {
        1 << (mechanic - 1)
    } else {
        0
    }
}

// vmangos `SpellAuraHolder::HasMechanicMask`: the Spell's mechanic or the Aura effect's own.
fn mechanics_of(ctx: &ReducerContext, aura: &Aura, spell: &Spell) -> u32 {
    let effect_mechanic = ctx
        .db
        .game_spell_effect()
        .id()
        .find(aura.effect_id)
        .map_or(0, |effect| effect.effect_mechanic);
    mechanic_bit(i32::from(spell.mechanic)) | mechanic_bit(i32::from(effect_mechanic))
}

// EffectDispelMechanic tests active effects and removes every holder of the
// matching spell, even those immune to an immunity Aura's ordinary purge.
pub(super) fn dispel_mechanic(ctx: &ReducerContext, target: u64, mechanic: i32) {
    let bit = mechanic_bit(mechanic);
    let held: Vec<_> = auras_on(ctx, target).collect();
    let ids: HashSet<_> = held
        .iter()
        .filter(|a| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|s| mechanics_of(ctx, a, &s) & bit != 0)
        })
        .map(|a| a.spell_id)
        .collect();
    shed_auras(
        ctx,
        held.into_iter()
            .filter(|a| ids.contains(&a.spell_id))
            .collect(),
    );
}

/// Removes the Auras that the immunity Aura of `effect` covers, with every Aura of their Spells.
/// The immunity's own Spell stays.
pub(crate) fn purge_on_land(
    ctx: &ReducerContext,
    spell: &Spell,
    effect: &SpellEffect,
    target_guid: u64,
) {
    if spell.attributes_ex & SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT == 0 {
        return;
    }
    let Some(purge) = Purge::of(spell, effect) else {
        return;
    };
    let spells = ctx.db.game_spell();
    let held: Vec<Aura> = auras_on(ctx, target_guid)
        .filter(|aura| aura.spell_id != spell.spell_id)
        .collect();
    let mut purged = HashSet::new();
    for aura in &held {
        if !purged.contains(&aura.spell_id)
            && spells
                .spell_id()
                .find(aura.spell_id)
                .is_some_and(|held_spell| purge.takes(ctx, aura, &held_spell))
        {
            purged.insert(aura.spell_id);
        }
    }
    shed_auras(
        ctx,
        held.into_iter()
            .filter(|aura| purged.contains(&aura.spell_id))
            .collect(),
    );
}

// vmangos CONFUSED_MECHANIC_MASK: disoriented and polymorph.
const CONFUSED_MECHANIC_MASK: u32 = (1 << 1) | (1 << 16);
const MECHANIC_FEAR_BIT: u32 = 1 << 4;
const MECHANIC_STUN_BIT: u32 = 1 << 11;

/// What a purging Spell makes its caster immune to, for `caster_control_reason`.
#[derive(Default)]
struct Covered {
    schools: u8,
    mechanics: u32,
    dispel_types: u32,
}

impl Covered {
    fn of(spell: &Spell, effects: &[SpellEffect]) -> Self {
        let mut covered = Self::default();
        if spell.attributes_ex & SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT == 0 {
            return covered;
        }
        for purge in effects.iter().filter_map(Purge::from_effect) {
            match purge {
                Purge::Mechanics(mask) => covered.mechanics |= mask,
                Purge::Schools(mask) => covered.schools |= mask,
                Purge::DispelTypes(mask) => covered.dispel_types |= mask,
                Purge::AuraType(_) => {}
            }
        }
        covered
    }

    fn is_empty(&self) -> bool {
        self.schools == 0 && self.mechanics == 0 && self.dispel_types == 0
    }

    fn covers(&self, ctx: &ReducerContext, aura: &Aura, held: &Spell) -> bool {
        let state_mechanics = if aura.eff_kind == A_CONTROL {
            match aura.control_state_mechanic() {
                M_STUN => MECHANIC_STUN_BIT,
                M_FEAR => MECHANIC_FEAR_BIT,
                M_POLY => CONFUSED_MECHANIC_MASK,
                _ => 0,
            }
        } else {
            0
        };
        held.school_mask & self.schools != 0
            || dispel_in(self.dispel_types, held)
            || (mechanics_of(ctx, aura, held) | state_mechanics) & self.mechanics != 0
    }
}

const CONFUSED: u32 = 0x0040_0000;
const FLEEING: u32 = 0x0080_0000;
const PREVENTION_TYPE_PACIFY: u8 = 2;
const IGNORE_RESTRICTIONS: u32 = 0x0080_0000;
use lyracore_shared::constants::unit_flags::{PACIFIED, SILENCED, STUNNED};

fn prevention(flags: u32, spell: &Spell, immunity: u32, timed_completion: bool) -> Option<Reason> {
    const INTERRUPT_STUN: u32 = 4;
    if flags & STUNNED != 0
        && immunity & MECHANIC_STUN_BIT == 0
        && (!timed_completion || spell.interrupt_flags & INTERRUPT_STUN != 0)
    {
        Some(Reason::Stunned)
    } else if flags & CONFUSED != 0 && immunity & CONFUSED_MECHANIC_MASK == 0 {
        Some(Reason::Confused)
    } else if flags & FLEEING != 0 && immunity & MECHANIC_FEAR_BIT == 0 {
        Some(Reason::Fleeing)
    } else if flags & (SILENCED | STUNNED) == SILENCED && spell.silenceable() {
        Some(Reason::Silenced)
    } else if flags & PACIFIED != 0 && spell.prevention_type == PREVENTION_TYPE_PACIFY {
        Some(Reason::Pacified)
    } else {
        None
    }
}

fn ignores_control(spell: &Spell) -> bool {
    spell.attributes_ex & IGNORE_RESTRICTIONS != 0
        || spell.attributes_ex_3 & super::control::SPELL_ATTR_EX3_IGNORE_RESTRICTIONS != 0
}

fn holder_control(kind: u8, mechanic: i32, source: i32, spell: &Spell) -> Option<Reason> {
    match (kind, mechanic) {
        (A_CONTROL, M_STUN) => Some(Reason::Stunned),
        (A_CONTROL, M_POLY) => Some(Reason::Confused),
        (A_CONTROL, M_FEAR) => Some(Reason::Fleeing),
        // MOD_PACIFY, MOD_SILENCE and MOD_PACIFY_SILENCE share the second-pass check.
        _ if matches!(source_aura(kind, source), Some(25 | 27 | 60)) => {
            if spell.silenceable() {
                Some(Reason::Silenced)
            } else if spell.prevention_type == PREVENTION_TYPE_PACIFY {
                Some(Reason::Pacified)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Spell::CheckCasterAuras first uses unit state, then rechecks surviving holders for a purge.
pub(super) fn caster_control_reason(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    spell: &Spell,
    effects: &[SpellEffect],
    timed_completion: bool,
    locked: impl FnOnce() -> bool,
) -> Option<Reason> {
    if ignores_control(spell) {
        return None;
    }
    let covered = Covered::of(spell, effects);
    let mut flags = caster.unit_flags;
    for aura in auras_on(ctx, caster.guid).filter(|a| a.eff_kind == A_CONTROL) {
        flags |= match aura.control_state_mechanic() {
            M_STUN => STUNNED,
            M_POLY => CONFUSED,
            M_FEAR if is_feared(ctx, caster.guid) => FLEEING,
            _ => 0,
        };
    }
    if spell.silenceable() && flags & STUNNED == 0 && locked() {
        flags |= SILENCED;
    }
    let reason = prevention(flags, spell, covered.mechanics, timed_completion)?;
    if covered.is_empty() {
        return Some(reason);
    }
    let spells = ctx.db.game_spell();
    auras_on(ctx, caster.guid).find_map(|aura| {
        let reason = holder_control(
            aura.eff_kind,
            aura.control_state_mechanic(),
            aura.eff_p1,
            spell,
        )?;
        if spells
            .spell_id()
            .find(aura.spell_id)
            .is_some_and(|held| covered.covers(ctx, &aura, &held))
        {
            None
        } else {
            Some(reason)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pacification_blocks(flags: u32, spell: &Spell, effects: &[SpellEffect]) -> bool {
        !ignores_control(spell)
            && Covered::of(spell, effects).is_empty()
            && prevention(flags, spell, 0, false) == Some(Reason::Pacified)
    }

    #[test]
    fn stun_interrupts_instant_casts_and_only_flagged_timed_casts() {
        let mut spell = Spell::blank(1, "Stun");
        assert_eq!(prevention(STUNNED, &spell, 0, false), Some(Reason::Stunned));
        spell.cast_time_ms = 500;
        assert_eq!(prevention(STUNNED, &spell, 0, false), Some(Reason::Stunned));
        assert_eq!(prevention(STUNNED, &spell, 0, true), None);
        spell.interrupt_flags = 4;
        assert_eq!(prevention(STUNNED, &spell, 0, true), Some(Reason::Stunned));
    }

    #[test]
    fn confusion_and_fear_precede_silence_unless_covered() {
        let mut spell = Spell::blank(1, "Control");
        spell.prevention_type = 1;
        let flags = CONFUSED | FLEEING | SILENCED | PACIFIED;
        assert_eq!(
            prevention(flags | STUNNED, &spell, 0, false),
            Some(Reason::Stunned)
        );
        spell.prevention_type = PREVENTION_TYPE_PACIFY;
        assert_eq!(
            prevention(FLEEING | PACIFIED, &spell, 0, false),
            Some(Reason::Fleeing)
        );
        assert_eq!(
            prevention(PACIFIED | SILENCED, &spell, 0, false),
            Some(Reason::Pacified)
        );
        spell.prevention_type = 1;
        assert_eq!(prevention(flags, &spell, 0, false), Some(Reason::Confused));
        assert_eq!(
            prevention(flags, &spell, CONFUSED_MECHANIC_MASK, false),
            Some(Reason::Fleeing)
        );
        assert_eq!(
            prevention(
                flags,
                &spell,
                CONFUSED_MECHANIC_MASK | MECHANIC_FEAR_BIT,
                false
            ),
            Some(Reason::Silenced)
        );
        assert_eq!(
            prevention(STUNNED | SILENCED, &spell, MECHANIC_STUN_BIT, false),
            None
        );
        spell.attributes_ex = IGNORE_RESTRICTIONS;
        assert!(ignores_control(&spell));
    }

    #[test]
    fn surviving_pacify_and_silence_holders_use_the_cast_prevention_type() {
        let mut spell = Spell::blank(1, "Silence");
        for source in [25, 27, 60] {
            spell.prevention_type = 1;
            assert_eq!(
                holder_control(A_FLAG, 0, source, &spell),
                Some(Reason::Silenced)
            );
            spell.prevention_type = 2;
            assert_eq!(
                holder_control(A_FLAG, 0, source, &spell),
                Some(Reason::Pacified)
            );
        }
    }

    #[test]
    fn stoneform_purges_disease_and_poison_but_other_poison_immunities_do_not() {
        let mut e = SpellEffect::blank(20594, 1);
        e.kind = A_FLAG;
        e.p0 = 4;
        e.p1 = SOURCE_DISPEL_IMMUNITY;
        assert!(matches!(
            Purge::from_effect(&e),
            Some(Purge::DispelTypes(24))
        ));
        e.spell_id = 1;
        assert!(matches!(
            Purge::from_effect(&e),
            Some(Purge::DispelTypes(16))
        ));
    }
    #[test]
    fn pacification_only_stops_spells_with_pacify_prevention() {
        let mut spell = Spell::blank(1, "Pacification");
        for prevention in [0, 1, 2] {
            spell.prevention_type = prevention;
            assert_eq!(pacification_blocks(PACIFIED, &spell, &[]), prevention == 2);
        }
        assert!(!pacification_blocks(0, &spell, &[]));
        let immunity = SpellEffect {
            kind: A_IMMUNITY,
            p0_kind: P_SCHOOL_MASK,
            p0: 1,
            p1: SOURCE_SCHOOL_IMMUNITY,
            ..SpellEffect::blank(1, 0)
        };
        spell.attributes_ex = SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT;
        assert!(!pacification_blocks(PACIFIED, &spell, &[immunity]));
        spell.attributes_ex = 0;
        spell.attributes_ex_3 = crate::spell::control::SPELL_ATTR_EX3_IGNORE_RESTRICTIONS;
        assert!(!pacification_blocks(PACIFIED, &spell, &[]));
    }
}
