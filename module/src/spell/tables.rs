use spacetimedb::{table, Identity, ReducerContext, ScheduleAt, Table, Timestamp};

use super::CastRequest;
use super::{fire_pending_cast, fire_spell_impact, tick_auras, tick_ground_areas};
use crate::WorldEntity;
use lyracore_shared::form::DBC_MASK_FORMS;

pub(crate) const SPELL_ATTR_DO_NOT_DISPLAY: u32 = 0x80;
pub(crate) const SPELL_ATTR_ONLY_INDOORS: u32 = 0x4000;
pub(crate) const SPELL_ATTR_ONLY_OUTDOORS: u32 = 0x8000;
const SPELL_ATTR_NOT_SHAPESHIFT: u32 = 0x10000;
pub(crate) const SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL: u32 = 0x1000_0000;
pub(crate) const SPELL_ATTR_EX_NO_THREAT: u32 = 0x0000_0400;
pub(crate) const SPELL_ATTR_EX_FAILURE_BREAKS_STEALTH: u32 = 0x0000_1000;
const SPELL_ATTR_EX_THREAT_ONLY_ON_MISS: u32 = 0x0020_0000;
pub(crate) const SPELL_ATTR_EX2_NO_INITIAL_THREAT: u32 = 0x0040_0000;
const SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED: u32 = 0x80000;
pub(crate) const SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT: u32 = 0x4;
pub(crate) const SPELL_ATTR_EX3_ONLY_ON_PLAYER: u32 = 0x100;
pub(crate) const SPELL_ATTR_EX3_NOT_A_PROC: u32 = 0x200;
pub(crate) const SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS: u32 = 0x2000_0000;
// SPELLCATEGORY_GLOBAL: the StartRecoveryCategory of most spells with a global cooldown.
pub(crate) const GCD_CATEGORY_GLOBAL: u32 = 133;
// vmangos SpellDefines.h SpellInterruptFlags, AuraInterruptFlags and SpellPreventionType.
const INTERRUPT_FLAG_MOVEMENT: u32 = 0x01;
const INTERRUPT_FLAG_DAMAGE_PUSHBACK: u32 = 0x02;
const INTERRUPT_FLAG_DAMAGE_CANCELS: u32 = 0x10;
const CHANNEL_INTERRUPT_DAMAGE_CANCELS: u32 = 0x02;
const CHANNEL_INTERRUPT_ACTION_CANCELS: u32 = 0x04;
const CHANNEL_INTERRUPT_MOVING_CANCELS: u32 = 0x08;
const CHANNEL_INTERRUPT_TURNING_CANCELS: u32 = 0x10;
const CHANNEL_INTERRUPT_ANIM_CANCELS: u32 = 0x20;
const CHANNEL_INTERRUPT_SHEATHING_CANCELS: u32 = 0x200;
const CHANNEL_INTERRUPT_INTERACTING_CANCELS: u32 = 0x400;
const CHANNEL_INTERRUPT_DAMAGE_DELAYS: u32 = 0x4000;
const PREVENTION_TYPE_SILENCE: u8 = 1;

/// What a direct hit on its caster does to a cast in progress or a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DamageResponse {
    Unaffected,
    Delayed,
    Cancelled,
}

#[table(accessor = game_spell, public)]
#[derive(Clone)]
pub struct Spell {
    #[primary_key]
    pub spell_id: u32,
    pub name: String,
    pub power_type: u8,
    pub cost: u32,
    pub cast_time_ms: u32,
    pub gcd_ms: u32,
    pub cooldown_ms: u32,
    pub range_yd: u32,
    pub duration_ms: u32,
    pub school_mask: u8,
    pub dispel_type: u8,
    pub mechanic: u8,
    pub max_stacks: u8,      // Zero and one both mean non-stacking.
    pub aura_interrupt: u16, // Packed bits in docs/schema.md#aura-interrupt-bits.
    pub attributes: u32,
    pub spell_level: u8,
    pub max_level: u8,
    pub is_negative: bool,
    // Internal cast flags use a separate mask because Spell.dbc Attributes bits are occupied.
    #[default(0)]
    pub cast_flags: u32,
    // Unread; game_spell_form holds the Forms a spell requires or excludes.
    #[default(0)]
    pub stances: u8,
    #[default(0)]
    pub family_name: u8,
    #[default(0u64)]
    pub family_flags: u64,
    // Spell.dbc procFlags is stored verbatim.
    #[default(0u32)]
    pub proc_flags: u32,
    #[default(0u8)]
    pub proc_chance: u8,
    // Zero means unlimited charges.
    #[default(0u8)]
    pub proc_charges: u8,
    // A finisher's duration grows from duration_ms toward this at five combo points.
    #[default(0u32)]
    pub max_duration_ms: u32,
    #[default(0u32)]
    pub custom_flags: u32,
    #[default(0u32)]
    pub min_target_level: u32,
    #[default(0u64)]
    pub single_target_key: u64,
    // The verbatim Spell.dbc Stances mask; write_dbc_form_set turns it into game_spell_form rows.
    #[default(0u32)]
    pub form_mask: u32,
    #[default(0u32)]
    pub form_exclude: u32,
    #[default(0u32)]
    pub attributes_ex_2: u32,
    #[default(0u32)]
    pub visual_id: u32,
    #[default(0u32)]
    pub duration_index: u32,
    #[default(0u32)]
    pub category: u32,
    #[default(0u32)]
    pub category_cooldown_ms: u32,
    #[default(-1i32)]
    pub equipped_item_class: i32,
    #[default(0u32)]
    pub equipped_item_subclass_mask: u32,
    #[default(0u32)]
    pub equipped_item_inventory_mask: u32,
    #[default(0u32)]
    pub attributes_ex_3: u32,
    #[default(0u32)]
    pub attributes_ex_4: u32,
    #[default(0u8)]
    pub damage_class: u8,
    // Spell.dbc StartRecoveryCategory: the global cooldown this spell starts and waits on.
    #[default(0u32)]
    pub gcd_category: u32,
    // Spell.dbc interrupt fields; docs/schema.md#interrupt-flags gives the defaults' meaning.
    #[default(0x2u32)]
    pub interrupt_flags: u32,
    #[default(0x4u32)]
    pub channel_interrupt_flags: u32,
    #[default(1u8)]
    pub prevention_type: u8,
    // Spell.dbc MaxAffectedTargets; 0 means no cap (docs/schema.md#area-target-cap).
    #[default(0u32)]
    pub max_affected_targets: u32,
    // Spell.dbc Speed in yd/s; 0 means no travel (docs/schema.md#spell-travel).
    #[default(0.0f32)]
    pub speed_yps: f32,
    // Spell.dbc AttributesEx, kept verbatim.
    #[default(0u32)]
    pub attributes_ex: u32,
    // Spell.dbc manaPerSecond, in the spell's power type (docs/schema.md#channel-per-second-cost).
    #[default(0u32)]
    pub cost_per_second: u32,
    // SpellRange.dbc RangeMin. Existing rows have no minimum until spell reimport.
    #[default(0.0f32)]
    pub min_range_yd: f32,
    #[default(0u32)]
    pub base_level: u32,
    #[default(0u32)]
    pub cost_per_level: u32,
    #[default(0u32)]
    pub cost_percentage: u32,
    #[default(0u32)]
    pub cost_per_second_per_level: u32,
    #[default(0u32)]
    pub recovery_ms: u32,
    #[default(0u32)]
    pub required_targets: u32,
    #[default(0u32)]
    pub allowed_targets: u32,
    #[default(0u32)]
    pub spell_focus: u32,
    #[default(0u32)]
    pub target_creature_type: u32,
    #[default(0u32)]
    pub caster_aura_state: u32,
    #[default(0u32)]
    pub target_aura_state: u32,
    #[default(0u32)]
    pub max_target_level: u32,
    #[default(0u32)]
    pub first_unit_target: u32,
    #[default(0i32)]
    pub cast_time_per_level_ms: i32,
    #[default(0u32)]
    pub min_cast_time_ms: u32,
    #[default(0u32)]
    pub admission_flags: u32,
}

impl Spell {
    // SpellEntry::IsExplicitlySelectedUnitTarget uses EffectImplicitTargetA[0],
    // before the importer resolves area and secondary selectors.
    pub(crate) fn selects_unit(&self) -> bool {
        matches!(self.first_unit_target, 6 | 21 | 25 | 35 | 45 | 53 | 57 | 61)
    }

    pub(crate) fn blank(spell_id: u32, name: &str) -> Self {
        Self {
            name: name.to_string(),
            gcd_ms: 1500,
            gcd_category: GCD_CATEGORY_GLOBAL,
            ..crate::world_rows::defaulted(spell_id)
        }
    }

    // SpellEntry::GetCastTime uses the first SkillLineAbility for a player,
    // the unit level for a creature, and zero for a game object.
    pub(crate) fn ranked_cast_time(&self, ctx: &ReducerContext, caster: &WorldEntity) -> u32 {
        use crate::skilldata::game_skill_ability;
        if self.cast_time_per_level_ms == 0 {
            return self.cast_time_ms.max(self.min_cast_time_ms);
        }
        let rank = if caster.is_player() {
            ctx.db
                .game_skill_ability()
                .by_spell()
                .filter(self.spell_id)
                .min_by_key(|ability| ability.id)
                .map_or(0, |ability| {
                    crate::skill::skill_value(ctx, caster.guid, ability.skill_line, false)
                })
        } else {
            caster.level
        };
        self.cast_time_at_rank(rank)
    }

    pub(crate) fn cast_time_at_rank(&self, rank: u32) -> u32 {
        let level = if self.max_level == 0 {
            rank / 5
        } else {
            (rank / 5).min(u32::from(self.max_level))
        };
        let delta = i64::from(level) - i64::from(self.base_level);
        (i64::from(self.cast_time_ms) + delta * i64::from(self.cast_time_per_level_ms))
            .clamp(i64::from(self.min_cast_time_ms), i64::from(u32::MAX)) as u32
    }

    /// The importer keeps max(RecoveryTime, CategoryRecoveryTime) for reset eligibility.
    /// Only a category that masks RecoveryTime needs the separate source value.
    pub(crate) fn spell_recovery_ms(&self) -> u32 {
        if self.category_cooldown_ms != 0 && self.cooldown_ms == self.category_cooldown_ms {
            self.recovery_ms
        } else {
            self.cooldown_ms
        }
    }

    pub(crate) fn negative(&self) -> bool {
        lyracore_shared::spell_custom::is_negative(self.custom_flags, self.is_negative)
    }

    /// vmangos DoSpellHitOnUnit checks these before the initial hostile reference.
    /// Damage and explicit threat effects have their own rules.
    pub(crate) fn allows_initial_threat(&self) -> bool {
        self.attributes_ex & (SPELL_ATTR_EX_NO_THREAT | SPELL_ATTR_EX_THREAT_ONLY_ON_MISS) == 0
            && self.attributes_ex_2 & SPELL_ATTR_EX2_NO_INITIAL_THREAT == 0
    }

    pub(crate) fn channelled(&self) -> bool {
        self.cast_flags & super::CAST_FLAG_CHANNELED != 0
    }

    pub(crate) fn announces_chain_at_launch(&self) -> bool {
        self.channelled()
            && self.duration_ms != 0
            && self.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_CHANNEL_TARGETS != 0
    }

    /// vmangos `SpellCaster::IsNoMovementSpellCasted`: moving interrupts the spell's cast.
    pub(crate) fn cast_ends_on_movement(&self) -> bool {
        self.interrupt_flags & INTERRUPT_FLAG_MOVEMENT != 0
    }

    /// vmangos `SpellCaster::IsNoMovementSpellCasted`: moving interrupts the spell's channel.
    pub(crate) fn channel_ends_on_movement(&self) -> bool {
        self.cast_ends_on_movement()
            || self.channel_interrupt_flags & CHANNEL_INTERRUPT_MOVING_CANCELS != 0
    }

    pub(crate) fn channel_ends_on_teleport(&self) -> bool {
        self.channel_interrupt_flags
            & (CHANNEL_INTERRUPT_MOVING_CANCELS | CHANNEL_INTERRUPT_TURNING_CANCELS)
            != 0
    }

    pub(crate) fn channel_ends_on_animation(&self) -> bool {
        self.channel_interrupt_flags & CHANNEL_INTERRUPT_ANIM_CANCELS != 0
    }

    /// vmangos `InterruptSpellsWithChannelFlags(AURA_INTERRUPT_SHEATHING_CANCELS)`.
    pub(crate) fn channel_ends_on_sheathing(&self) -> bool {
        self.channel_interrupt_flags & CHANNEL_INTERRUPT_SHEATHING_CANCELS != 0
    }

    /// vmangos `InterruptSpellsWithChannelFlags(AURA_INTERRUPT_INTERACTING_CANCELS)`.
    pub(crate) fn channel_ends_on_npc_interaction(&self) -> bool {
        self.channel_interrupt_flags & CHANNEL_INTERRUPT_INTERACTING_CANCELS != 0
    }

    /// vmangos `Unit::DealDamage` on a cast in progress; a channelled spell's cast is unaffected.
    pub(crate) fn cast_damage_response(&self) -> DamageResponse {
        if self.channelled() {
            DamageResponse::Unaffected
        } else if self.interrupt_flags & INTERRUPT_FLAG_DAMAGE_CANCELS != 0 {
            DamageResponse::Cancelled
        } else if self.interrupt_flags & INTERRUPT_FLAG_DAMAGE_PUSHBACK != 0 {
            DamageResponse::Delayed
        } else {
            DamageResponse::Unaffected
        }
    }

    /// vmangos `SpellCaster::InterruptSpellsWithInterruptFlags(SPELL_INTERRUPT_FLAG_DAMAGE_CANCELS)`,
    /// which a hit absorbed whole calls for a cast or channel alike.
    pub(crate) fn cancelled_by_absorbed_damage(&self) -> bool {
        self.interrupt_flags & INTERRUPT_FLAG_DAMAGE_CANCELS != 0
    }

    /// vmangos `Unit::DealDamage` on a channel.
    pub(crate) fn channel_damage_response(&self) -> DamageResponse {
        if self.channel_interrupt_flags & CHANNEL_INTERRUPT_DAMAGE_DELAYS != 0 {
            DamageResponse::Delayed
        } else if self.channel_interrupt_flags & CHANNEL_INTERRUPT_DAMAGE_CANCELS != 0 {
            DamageResponse::Cancelled
        } else {
            DamageResponse::Unaffected
        }
    }

    pub(crate) fn silenceable(&self) -> bool {
        self.prevention_type == PREVENTION_TYPE_SILENCE
    }

    // SpellEffects.cpp:3582. A channel with a cast time still occupies the
    // generic slot while preparing, so use its cast flags until launch.
    pub(crate) fn interruptible_preparation(&self) -> bool {
        self.silenceable() && self.interrupt_flags & INTERRUPT_FLAG_DAMAGE_PUSHBACK != 0
    }

    /// vmangos `Spell::EffectInterruptCast`: whether an interrupt effect stops this cast or channel.
    pub(crate) fn yields_to_interrupt_effect(&self) -> bool {
        if self.channelled() {
            self.silenceable()
                && self.channel_interrupt_flags & CHANNEL_INTERRUPT_ACTION_CANCELS != 0
        } else {
            self.interruptible_preparation()
        }
    }

    /// vmangos `SpellEntry::IsNonCombatSpell`.
    pub(crate) fn non_combat(&self) -> bool {
        self.attributes & SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL != 0
    }

    pub(crate) fn equip_passive(&self) -> bool {
        self.attributes & super::SPELL_ATTR_PASSIVE != 0
            || (self.attributes == SPELL_ATTR_DO_NOT_DISPLAY && self.duration_index == 21)
    }

    /// vmangos `SpellEntry::GetErrorAtShapeshiftedCast`, without its talent-learning exception. A
    /// passive held in any Form ignores its required Forms.
    pub(crate) fn form_refusal(
        &self,
        requirement: FormRequirement,
        form: Option<ShapeshiftState>,
    ) -> Option<FormRefusal> {
        if requirement.excludes_this {
            return Some(FormRefusal::NotShapeshift);
        }
        if requirement.requires_this {
            return None;
        }
        if form.is_some_and(|form| form.acts_as_shapeshifted) {
            if self.attributes & SPELL_ATTR_NOT_SHAPESHIFT != 0 {
                Some(FormRefusal::NotShapeshift)
            } else if requirement.requires_any && !self.held_in_any_form() {
                Some(FormRefusal::OnlyShapeshift)
            } else {
                None
            }
        } else if requirement.requires_any && !self.allowed_unshifted() {
            Some(FormRefusal::OnlyShapeshift)
        } else {
            None
        }
    }

    /// vmangos `SpellEntry::IsRemovedOnShapeLostSpell` with WarriorSweepingStrikesAuraScript.
    pub(crate) fn removed_on_shape_lost(&self, requirement: FormRequirement) -> bool {
        self.spell_id != 12292
            && requirement.requires_any
            && !self.allowed_unshifted()
            && self.attributes & SPELL_ATTR_NOT_SHAPESHIFT == 0
    }

    /// vmangos SpellEntry::IsNeedCastSpellAtOutdoor.
    pub(crate) fn outdoor_passive(&self) -> bool {
        self.attributes & SPELL_ATTR_ONLY_OUTDOORS != 0
            && self.attributes & super::SPELL_ATTR_PASSIVE != 0
    }

    /// A passive that only the Forms of its Form Set bring.
    pub(crate) fn binds_to_forms(&self, requirement: FormRequirement) -> bool {
        self.attributes & (super::SPELL_ATTR_PASSIVE | SPELL_ATTR_DO_NOT_DISPLAY) != 0
            && requirement.requires_any
            && !self.allowed_unshifted()
    }

    /// vmangos `SpellEntry::IsNeedCastSpellAtFormApply`: a known passive the Form brings with it.
    pub(crate) fn applies_on_form_entry(&self, requirement: FormRequirement) -> bool {
        self.binds_to_forms(requirement) && requirement.requires_this
    }

    /// A passive allowed while not shapeshifted, as the importer writes Furor: its Form Set scopes
    /// what it does, not where it can be held.
    fn held_in_any_form(&self) -> bool {
        self.attributes & super::SPELL_ATTR_PASSIVE != 0 && self.allowed_unshifted()
    }

    pub(crate) fn allowed_unshifted(&self) -> bool {
        self.attributes_ex_2 & SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED != 0
    }
}

/// The Form a unit is in, as the cast and equip Gates read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShapeshiftState {
    pub(crate) form_id: u32,
    pub(crate) acts_as_shapeshifted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormRefusal {
    NotShapeshift,
    OnlyShapeshift,
}

/// A Form a spell requires, or excludes when `excluded`. See docs/schema.md "Forms".
#[table(
    accessor = game_spell_form,
    public,
    index(accessor = by_spell, btree(columns = [spell_id]))
)]
pub struct SpellForm {
    /// `lyracore_package_delta::packed_spell_form_id(spell_id, form_id)`.
    #[primary_key]
    pub id: u64,
    pub spell_id: u32,
    pub form_id: u32,
    pub excluded: bool,
}

/// What a spell's Form Set says about one Form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FormRequirement {
    pub(crate) requires_any: bool,
    pub(crate) requires_this: bool,
    pub(crate) excludes_this: bool,
}

impl FormRequirement {
    pub(crate) fn of(ctx: &ReducerContext, spell_id: u32, form_id: Option<u32>) -> Self {
        crate::combat::reads::value(
            (spell_id, form_id),
            |c| &mut c.spell_forms,
            || Self::read(ctx, spell_id, form_id),
        )
    }

    fn read(ctx: &ReducerContext, spell_id: u32, form_id: Option<u32>) -> Self {
        let mut requirement = Self::default();
        for row in ctx.db.game_spell_form().by_spell().filter(spell_id) {
            let this = Some(row.form_id) == form_id;
            if row.excluded {
                requirement.excludes_this |= this;
            } else {
                requirement.requires_any = true;
                requirement.requires_this |= this;
            }
        }
        requirement
    }
}

/// Replaces the Forms 1-32 of a spell's Form Set with those its DBC masks name. A Form in both
/// masks is excluded, our rule: vmangos reads the masks differently, and no 1.12 row sets both.
/// Rows for higher Form ids stay.
pub(crate) fn write_dbc_form_set(
    ctx: &ReducerContext,
    spell_id: u32,
    required: u32,
    excluded: u32,
) {
    let rows = ctx.db.game_spell_form();
    let stale: Vec<u64> = rows
        .by_spell()
        .filter(spell_id)
        .filter(|row| DBC_MASK_FORMS.contains(&row.form_id))
        .map(|row| row.id)
        .collect();
    for id in stale {
        rows.id().delete(id);
    }
    for form_id in DBC_MASK_FORMS {
        let bit = 1u32 << (form_id - 1);
        if (required | excluded) & bit != 0 {
            rows.insert(SpellForm {
                id: lyracore_package_delta::packed_spell_form_id(spell_id, form_id),
                spell_id,
                form_id,
                excluded: excluded & bit != 0,
            });
        }
    }
}

/// Removes every row of a deleted spell's Form Set.
pub(crate) fn delete_form_set(ctx: &ReducerContext, spell_id: u32) {
    let rows = ctx.db.game_spell_form();
    let ids: Vec<u64> = rows.by_spell().filter(spell_id).map(|row| row.id).collect();
    for id in ids {
        rows.id().delete(id);
    }
}

/// Publish repair: a spell whose DBC masks name Forms but which has no Form Set rows gets them.
pub(crate) fn backfill_dbc_form_sets(ctx: &ReducerContext) -> u64 {
    let pending: Vec<(u32, u32, u32)> = ctx
        .db
        .game_spell()
        .iter()
        .filter(|spell| spell.form_mask | spell.form_exclude != 0)
        .filter(|spell| {
            ctx.db
                .game_spell_form()
                .by_spell()
                .filter(spell.spell_id)
                .next()
                .is_none()
        })
        .map(|spell| (spell.spell_id, spell.form_mask, spell.form_exclude))
        .collect();
    for &(spell_id, required, excluded) in &pending {
        write_dbc_form_set(ctx, spell_id, required, excluded);
    }
    pending.len() as u64
}

#[table(
    accessor = game_spell_effect,
    public,
    index(accessor = by_spell, btree(columns = [spell_id])),
    index(accessor = by_kind, btree(columns = [kind])),
    index(accessor = by_trigger_spell, btree(columns = [trigger_spell]))
)]
#[derive(Clone)]
pub struct SpellEffect {
    #[primary_key]
    pub id: u64, // Deterministic id = (spell_id << 2) | effect_index.
    pub spell_id: u32,
    pub effect_index: u8,
    pub kind: u8,
    pub base_points: i32, // The importer already added the Spell.dbc base-point offset of one.
    pub die_sides: i32,
    pub per_level: f32,
    pub period_ms: u32,
    pub target: u8,
    pub radius_yd: f32,
    pub chain_targets: u8,
    pub trigger_spell: u32,
    pub effect_mechanic: u8, // Zero inherits the spell header mechanic.
    pub p0: i32,
    pub p0_kind: u8,
    pub p1: i32,
    pub script_id: u32,
    #[default(false)]
    pub enters_combat: bool,
    #[default(0.0f32)]
    pub points_per_combo: f32,
    #[default({ -1.0f32 })]
    pub bonus_coefficient: f32,
    // Reimport spell before enabling derived equip effects; see docs/danger-zones.md.
    #[default(false)]
    pub equip_supported: bool,
    #[default(0u32)]
    pub modifier_mask_high: u32,
}

impl SpellEffect {
    pub(crate) fn applies_stun(&self) -> bool {
        self.kind == lyracore_shared::spell::taxonomy::A_CONTROL
            && (super::control::is_stun_effect(self.p1)
                || (self.p1 == 0 && self.p0 == lyracore_shared::spell::taxonomy::M_STUN))
    }

    pub(crate) fn blank(spell_id: u32, effect_index: u8) -> Self {
        Self {
            spell_id,
            effect_index,
            ..crate::world_rows::defaulted(lyracore_package_delta::packed_spell_effect_id(
                spell_id,
                effect_index,
            ))
        }
    }
}

/// Spell.dbc Totem items are required in the carried inventory but never spent.
#[table(accessor = game_spell_tool)]
pub struct SpellTool {
    #[primary_key]
    pub spell_id: u32,
    pub first_item: u32,
    pub second_item: u32,
}

#[table(accessor = game_spell_reagent, index(accessor = by_spell, btree(columns = [spell_id])))]
pub struct SpellReagent {
    #[primary_key]
    pub id: u64, // Deterministic id = (spell_id << 3) | reagent_slot.
    pub spell_id: u32,
    pub item_entry: u32,
    pub count: u32,
}

/// The spell a caster casts as a Follow-up Cast at each unit its spell hits.
#[table(accessor = game_spell_follow_up)]
pub struct SpellFollowUp {
    #[primary_key]
    pub spell_id: u32,
    pub follow_up_spell_id: u32,
}

// vmangos `spell_threat`, which every rank without its own row takes from its first rank.
#[table(accessor = game_spell_threat)]
pub struct SpellThreat {
    #[primary_key]
    pub spell_id: u32,
    pub threat: u16,
    // Scales the spell's damage and heal threat.
    pub multiplier: f32,
    // Effect indexes that do not carry the flat threat to their target.
    pub inverse_effect_mask: u8,
}

#[table(accessor = game_spell_script_target, index(accessor = by_spell, btree(columns = [spell_id])))]
pub struct SpellScriptTarget {
    #[primary_key]
    pub id: u64,
    pub spell_id: u32,
    pub target_type: u8,
    pub target_entry: u32,
    pub inverse_effect_mask: u32,
    #[default(0)]
    pub condition_id: u32,
}

// Implicit targets that share a target kind but use a distinct centre or player leeway.
#[table(accessor = game_spell_area_mode)]
pub struct SpellAreaMode {
    #[primary_key]
    pub id: u64,
    pub spell_id: u32,
    pub mode: u8,
}

// vmangos `spell_target_position`: where a spell aimed at TARGET_LOCATION_DATABASE (17) goes.
#[table(accessor = game_spell_target_position)]
pub struct SpellTargetPosition {
    #[primary_key]
    pub spell_id: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    #[default(0.0f32)]
    pub orientation: f32,
}

#[table(accessor = game_spell_area, index(accessor = by_spell, btree(columns = [spell_id])))]
pub struct SpellArea {
    #[primary_key]
    pub id: u64,
    pub spell_id: u32,
    pub area_id: u32,
    pub aura_spell: i32,
    pub autocast: bool,
}

// vmangos `spell_cone`: a cone spell's width in degrees; a negative width is the cone behind.
#[table(accessor = game_spell_cone)]
pub struct SpellCone {
    #[primary_key]
    pub spell_id: u32,
    pub cone_degrees: i16,
    // Counterclockwise from the caster's facing; only Shadow Bolt Whirl turns.
    pub turn_degrees: i16,
}

// vmangos SkillLineAbility `forward_spellid`: the spell that takes `spell_id`'s place in the book.
#[table(
    accessor = game_spell_book_successor,
    index(accessor = by_successor, btree(columns = [successor_spell_id]))
)]
pub struct SpellBookSuccessor {
    #[primary_key]
    pub spell_id: u32,
    pub successor_spell_id: u32,
}

#[table(accessor = game_spell_proc_event)]
pub struct SpellProcEvent {
    #[primary_key]
    pub spell_id: u32,
    pub proc_flags: u32,
    pub proc_ex: u32,
    pub school_mask: u8,
    pub family_name: u8,
    pub family_flags: u64,
    pub ppm_rate: f32,
    pub custom_chance: u8,
    pub icd_ms: u32,
    #[default(false)]
    pub effect_masks: bool,
    #[default(0u64)]
    pub mask_0: u64,
    #[default(0u64)]
    pub mask_1: u64,
    #[default(0u64)]
    pub mask_2: u64,
}

#[derive(Clone)]
#[table(
    accessor = game_aura,
    public,
    index(accessor = by_target, btree(columns = [target_guid])),
    index(accessor = by_caster, btree(columns = [caster_guid])),
    index(accessor = by_expiry, btree(columns = [expires_at])),
    index(accessor = by_kind_param, btree(columns = [eff_kind, eff_p0])),
    index(accessor = by_next_tick, btree(columns = [next_tick_micros]))
)]
pub struct Aura {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub target_guid: u64,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub slot: u8,
    pub level: u8,
    pub flags: u8,
    pub applied_at: Timestamp,
    pub expires_at: Timestamp,
    #[default(0u64)]
    pub effect_id: u64,
    #[default(0)]
    pub eff_kind: u8,
    #[default(0)]
    pub amount: i32,
    #[default(0)]
    pub eff_p0: i32,
    #[default(0)]
    pub eff_p0_kind: u8,
    #[default(0)]
    pub eff_p1: i32,
    #[default(0)]
    pub period_ms: u32,
    // Absorb points on a shield or ticks left on Curse of Agony and Starshards.
    #[default(0)]
    pub amount_remaining: i32,
    #[default(0)]
    pub stacks: u8,
    // Unix microseconds; zero means no pending tick. Negative: held at this time in a sleeping
    // cell, docs/schema.md#sleeping-auras.
    #[default(0i64)]
    pub next_tick_micros: i64,
    // Cast target for channels; missile target for periodic triggers.
    #[default(0u64)]
    pub channel_target: u64,
    #[default(false)]
    pub enters_combat: bool,
    #[default(0u32)]
    pub proc_flags: u32,
    #[default(0u8)]
    pub proc_chance: u8,
    #[default(0.0f32)]
    pub proc_ppm: f32,
    #[default(0u32)]
    pub proc_ex: u32,
    #[default(0u8)]
    pub proc_school_mask: u8,
    #[default(0u8)]
    pub proc_family_name: u8,
    #[default(0u64)]
    pub proc_family_flags: u64,
    // Zero means unlimited charges.
    #[default(0u8)]
    pub proc_charges: u8,
    #[default(0u32)]
    pub proc_icd_ms: u32,
    #[default(0i64)]
    pub proc_ready_micros: i64,
    #[default(0u32)]
    pub modifier_mask_high: u32,
}

// Pre-mask BSATN rows can still arrive in Character Transfers or saved Hunter pet Auras.
#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct LegacyAura {
    id: u64,
    target_guid: u64,
    caster_guid: u64,
    spell_id: u32,
    slot: u8,
    level: u8,
    flags: u8,
    applied_at: Timestamp,
    expires_at: Timestamp,
    effect_id: u64,
    eff_kind: u8,
    amount: i32,
    eff_p0: i32,
    eff_p0_kind: u8,
    eff_p1: i32,
    period_ms: u32,
    amount_remaining: i32,
    stacks: u8,
    next_tick_micros: i64,
    channel_target: u64,
    enters_combat: bool,
    proc_flags: u32,
    proc_chance: u8,
    proc_ppm: f32,
    proc_ex: u32,
    proc_school_mask: u8,
    proc_family_name: u8,
    proc_family_flags: u64,
    proc_charges: u8,
    proc_icd_ms: u32,
    proc_ready_micros: i64,
}

impl From<LegacyAura> for Aura {
    fn from(row: LegacyAura) -> Self {
        Self {
            id: row.id,
            target_guid: row.target_guid,
            caster_guid: row.caster_guid,
            spell_id: row.spell_id,
            slot: row.slot,
            level: row.level,
            flags: row.flags,
            applied_at: row.applied_at,
            expires_at: row.expires_at,
            effect_id: row.effect_id,
            eff_kind: row.eff_kind,
            amount: row.amount,
            eff_p0: row.eff_p0,
            eff_p0_kind: row.eff_p0_kind,
            eff_p1: row.eff_p1,
            period_ms: row.period_ms,
            amount_remaining: row.amount_remaining,
            stacks: row.stacks,
            next_tick_micros: row.next_tick_micros,
            channel_target: row.channel_target,
            enters_combat: row.enters_combat,
            proc_flags: row.proc_flags,
            proc_chance: row.proc_chance,
            proc_ppm: row.proc_ppm,
            proc_ex: row.proc_ex,
            proc_school_mask: row.proc_school_mask,
            proc_family_name: row.proc_family_name,
            proc_family_flags: row.proc_family_flags,
            proc_charges: row.proc_charges,
            proc_icd_ms: row.proc_icd_ms,
            proc_ready_micros: row.proc_ready_micros,
            modifier_mask_high: 0,
        }
    }
}

#[table(accessor = game_item_aura)]
struct ItemAura {
    #[primary_key]
    aura_id: u64,
    item_guid: u64,
    definition: Vec<u8>,
}

#[table(accessor = game_item_aura_expiry, scheduled(expire_item_aura))]
pub struct ItemAuraExpiry {
    #[primary_key]
    pub aura_id: u64,
    pub scheduled_at: ScheduleAt,
}

// While a Character is logged out keep saved holders out of both deadline
// indexes. The Aura owns this row, like its item provenance, until removal.
#[table(accessor = game_paused_aura)]
pub struct PausedAura {
    #[primary_key]
    pub aura_id: u64,
    pub paused_at: Timestamp,
    pub expires_at: Timestamp,
    pub next_tick_micros: i64,
}

impl PausedAura {
    pub(super) fn pause(aura: &mut Aura, now: Timestamp) -> Option<Self> {
        if aura.expires_at <= now
            || (aura.expires_at.to_micros_since_unix_epoch() == i64::MAX
                && aura.next_tick_micros == 0)
        {
            return None;
        }
        let saved = Self {
            aura_id: aura.id,
            paused_at: now,
            expires_at: aura.expires_at,
            next_tick_micros: aura.next_tick_micros,
        };
        aura.expires_at = Timestamp::from_micros_since_unix_epoch(i64::MAX);
        aura.next_tick_micros = 0;
        Some(saved)
    }

    // Player::LoadAura subtracts the difference of two time_t values. Aura::SetLoadedState
    // restores the period and tick count, leaving the constructor's first tick in place.
    pub(super) fn resume(&self, aura: &mut Aura, now: Timestamp, attributes_ex_4: u32) -> bool {
        const AURA_EXPIRES_OFFLINE: u32 = 0x0000_0004;
        let login = now.to_micros_since_unix_epoch();
        let logout = self.paused_at.to_micros_since_unix_epoch();
        let mut shift = login.saturating_sub(logout).max(0);
        let expiry = self.expires_at.to_micros_since_unix_epoch();
        if expiry != i64::MAX && attributes_ex_4 & AURA_EXPIRES_OFFLINE != 0 {
            let seconds = (login.div_euclid(1_000_000) - logout.div_euclid(1_000_000)).max(0);
            shift = shift.saturating_sub(seconds.saturating_mul(1_000_000));
        }
        let shifted = |at: i64| Timestamp::from_micros_since_unix_epoch(at.saturating_add(shift));
        aura.expires_at = shifted(expiry);
        aura.applied_at = shifted(aura.applied_at.to_micros_since_unix_epoch());
        if self.next_tick_micros > 0 {
            aura.next_tick_micros = super::cast::first_tick_micros(
                aura.spell_id,
                aura.eff_kind,
                aura.eff_p1,
                login,
                aura.period_ms,
            );
        }
        aura.expires_at > now
    }

    fn load(&self, ctx: &ReducerContext, aura: &mut Aura) -> bool {
        ctx.db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .is_some_and(|spell| self.resume(aura, crate::time::now(ctx), spell.attributes_ex_4))
    }
}

/// Stops the Character's Auras as they stood at `at`, or when they were applied if that is later.
pub(crate) fn pause_saved_auras(ctx: &ReducerContext, guid: u64, at: Timestamp) {
    for mut aura in auras_on(ctx, guid).collect::<Vec<_>>() {
        if super::area_aura::is_copy(ctx, aura.id) || super::ground_area::gave(ctx, aura.id) {
            continue;
        }
        let Some(spell) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
            continue;
        };
        if !spell.channelled() {
            let at = at.max(aura.applied_at);
            if let Some(saved) = PausedAura::pause(&mut aura, at) {
                ctx.db.game_paused_aura().insert(saved);
                aura.update(ctx);
            }
        }
    }
}

pub(crate) fn resume_saved_auras(ctx: &ReducerContext, guid: u64) {
    let paused = ctx.db.game_paused_aura();
    for mut aura in auras_on(ctx, guid).collect::<Vec<_>>() {
        super::delayed_script::watch_heartbeat(ctx, &aura, false);
        if let Some(saved) = paused.aura_id().find(aura.id) {
            paused.aura_id().delete(aura.id);
            if saved.load(ctx, &mut aura) {
                aura.update(ctx);
            } else {
                Aura::delete_row(ctx, aura.id);
            }
        }
    }
}

/// Only triggered debuffs need an origin marker for visible-slot eviction.
#[table(accessor = game_triggered_debuff)]
pub struct TriggeredDebuff {
    #[primary_key]
    pub aura_id: u64,
}

crate::outside_table_catalog!(
    game_triggered_debuff,
    game_paused_aura,
    game_item_aura,
    game_item_aura_expiry,
    game_spell_book_successor,
    game_spell_area,
    game_spell_area_mode,
    game_spell_cone,
    game_spell_form,
    game_spell_script_target,
    game_spell_target_position,
    game_spell_threat
);

#[spacetimedb::reducer]
pub(crate) fn expire_item_aura(ctx: &ReducerContext, expiry: ItemAuraExpiry) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if let Some(aura) = ctx.db.game_aura().id().find(expiry.aura_id) {
        if aura.expires_at <= crate::time::now(ctx) {
            expire_auras(ctx, vec![aura]);
        }
    }
}

impl Aura {
    pub(crate) fn modifier_mask(&self) -> u64 {
        (u64::from(self.modifier_mask_high) << 32) | u64::from(self.eff_p1 as u32)
    }

    fn item_definition(ctx: &ReducerContext, spell: u32, effect: u64) -> Option<Vec<u8>> {
        let spell = ctx.db.game_spell().spell_id().find(spell)?;
        let effect = ctx.db.game_spell_effect().id().find(effect)?;
        spacetimedb::sats::bsatn::to_vec(&(spell, effect)).ok()
    }

    pub(crate) fn item_definition_matches(&self, ctx: &ReducerContext) -> bool {
        ctx.db
            .game_item_aura()
            .aura_id()
            .find(self.id)
            .is_some_and(|source| {
                Self::item_definition(ctx, self.spell_id, self.effect_id)
                    .is_some_and(|definition| definition == source.definition)
            })
    }

    fn arm_item_expiry(&self, ctx: &ReducerContext) {
        ctx.db.game_item_aura_expiry().aura_id().delete(self.id);
        if self.item_guid(ctx) != 0 && self.expires_at.to_micros_since_unix_epoch() != i64::MAX {
            ctx.db.game_item_aura_expiry().insert(ItemAuraExpiry {
                aura_id: self.id,
                scheduled_at: crate::time::schedule_time(ctx, self.expires_at),
            });
        }
    }

    pub(crate) fn item_guid(&self, ctx: &ReducerContext) -> u64 {
        ctx.db
            .game_item_aura()
            .aura_id()
            .find(self.id)
            .map_or(0, |source| source.item_guid)
    }

    pub(crate) fn insert(self, ctx: &ReducerContext) -> Self {
        self.insert_from_item(ctx, 0)
    }

    pub(crate) fn insert_from_item(self, ctx: &ReducerContext, item_guid: u64) -> Self {
        let aura = ctx.db.game_aura().insert(self);
        crate::pass::forget_auras(aura.target_guid);
        crate::aoi::held::touched(ctx, aura.target_guid, None);
        crate::compact::aura_written(&aura);
        crate::encounter::blackrock_depths::exploding_heart::applied(ctx, &aura);
        super::periodic_tick::arm_for(ctx, &aura);
        super::delayed_script::watch_heartbeat(ctx, &aura, true);
        if item_guid != 0 {
            ctx.db.game_item_aura().insert(ItemAura {
                aura_id: aura.id,
                item_guid,
                definition: Self::item_definition(ctx, aura.spell_id, aura.effect_id)
                    .unwrap_or_default(),
            });
            aura.arm_item_expiry(ctx);
        }
        aura.refresh_sight(ctx, None);
        if aura.spell_id == crate::pvp::silithyst::CARRY && aura.effect_id & 3 == 1 {
            crate::pvp::silithyst::flag_changed(ctx, aura.target_guid, true);
        }
        if aura.spell_id == crate::gossip::AMOROUS {
            crate::gossip::amorous_changed(ctx, aura.target_guid, true);
        }
        super::control::flag_effect_changed(ctx, &aura, true);
        crate::reputation::ashbringer::changed(ctx, &aura);
        aura.update_animation_flag(ctx, true);
        crate::hunter_trap::aura_changed(ctx, &aura);
        crate::breath::aura_changed(ctx, None, Some(&aura));
        crate::skill::aura_changed(ctx, None, Some(&aura));
        crate::combat::disarm_changed(ctx, None, Some(&aura));
        crate::native::aura::changed(ctx, None, Some(&aura));
        crate::threat::aura_changed(ctx, None, Some(&aura));
        crate::creatures::owner_aura_changed(ctx, &aura, true);
        super::area_aura::record_source(ctx, &aura);
        if aura.releases_loot(ctx) {
            crate::native::loot::close_window(ctx, aura.target_guid);
        }
        aura
    }

    fn prevents_animation(&self, ctx: &ReducerContext) -> bool {
        const SPELL_ATTR_EX_PREVENTS_ANIM: u32 = 0x0004_0000;
        crate::combat::reads::spell(ctx, self.spell_id)
            .is_some_and(|spell| spell.attributes_ex & SPELL_ATTR_EX_PREVENTS_ANIM != 0)
    }

    // Each effect has its own row. Only the last blocking effect releases the unit.
    fn update_animation_flag(&self, ctx: &ReducerContext, applied: bool) {
        use crate::world::UNIT_FLAG_PREVENT_ANIM;
        if !self.prevents_animation(ctx)
            || (!applied && auras_on(ctx, self.target_guid).any(|a| a.prevents_animation(ctx)))
        {
            return;
        }
        let Ok(mut unit) = crate::helpers::live_entity(ctx, self.target_guid) else {
            return;
        };
        if (unit.unit_flags & UNIT_FLAG_PREVENT_ANIM != 0) != applied {
            unit.unit_flags ^= UNIT_FLAG_PREVENT_ANIM;
            unit.update(ctx);
        }
    }

    fn changes_sight(&self) -> bool {
        // Hunter's Mark and stealth level.
        self.veils()
            || matches!(
                super::control::source_aura(self.eff_kind, self.eff_p1),
                Some(68 | 154)
            )
    }

    fn changes_detection(&self) -> bool {
        use lyracore_shared::spell::taxonomy::{A_CONTROL, M_STUN};
        // Stealth detection, shared invisibility and invisibility detection.
        matches!(
            super::control::source_aura(self.eff_kind, self.eff_p1),
            Some(17..=19)
        ) || (self.eff_kind == A_CONTROL && self.control_state_mechanic() == M_STUN)
    }

    fn refresh_sight(&self, ctx: &ReducerContext, old: Option<&Self>) {
        if self.changes_sight()
            || old.is_some_and(|a| a.changes_sight() || a.eff_kind != self.eff_kind)
        {
            crate::aoi::refresh_entity(ctx, self.target_guid);
        }
        if self.changes_detection() || old.is_some_and(Self::changes_detection) {
            crate::aoi::refresh_detection(ctx, self.target_guid);
        }
    }

    /// vmangos releases loot on a stun, fear, confuse, charm or possess Aura and on spell 28410.
    /// A fear on a unit that prevents fleeing (Aura 92) holds nothing, so it leaves loot open.
    fn releases_loot(&self, ctx: &ReducerContext) -> bool {
        use lyracore_shared::spell::taxonomy::{A_CONTROL, M_FEAR, M_STUN};
        const AURA_MOD_POSSESS: i32 = 2;
        const AURA_MOD_CONFUSE: i32 = 5;
        const AURA_MOD_CHARM: i32 = 6;
        const AURA_MOD_STUN: i32 = 12;
        const AURA_AOE_CHARM: i32 = 177;
        const CHAINS_OF_KELTHUZAD: u32 = 28410;
        self.eff_kind == A_CONTROL
            && (self.eff_p0 == M_STUN
                || (self.eff_p0 == M_FEAR && !super::prevents_fleeing(ctx, self.target_guid))
                || matches!(
                    self.eff_p1,
                    AURA_MOD_POSSESS | AURA_MOD_CONFUSE | AURA_MOD_CHARM | AURA_MOD_STUN
                )
                || (self.eff_p1 == AURA_AOE_CHARM && self.spell_id == CHAINS_OF_KELTHUZAD))
    }

    /// No caller moves an Aura to another unit today; if one does, both units' held rows drop.
    pub(crate) fn update(self, ctx: &ReducerContext) -> Self {
        let previous = crate::pass::current_aura(ctx, &self);
        let aura = ctx.db.game_aura().id().update(self);
        if let Some(old) = &previous {
            crate::pass::forget_auras(old.target_guid);
            crate::aoi::held::touched(ctx, old.target_guid, None);
            crate::compact::aura_written(old);
        }
        crate::pass::forget_auras(aura.target_guid);
        crate::aoi::held::touched(ctx, aura.target_guid, None);
        crate::compact::aura_written(&aura);
        if previous.as_ref().is_none_or(|old| {
            old.next_tick_micros != aura.next_tick_micros || old.expires_at != aura.expires_at
        }) {
            super::periodic_tick::arm_for(ctx, &aura);
        }
        if previous
            .as_ref()
            .is_some_and(|old| old.expires_at != aura.expires_at)
        {
            aura.arm_item_expiry(ctx);
        }
        aura.refresh_sight(ctx, previous.as_ref());
        crate::breath::aura_changed(ctx, previous.as_ref(), Some(&aura));
        crate::skill::aura_changed(ctx, previous.as_ref(), Some(&aura));
        crate::combat::disarm_changed(ctx, previous.as_ref(), Some(&aura));
        crate::native::aura::changed(ctx, previous.as_ref(), Some(&aura));
        crate::threat::aura_changed(ctx, previous.as_ref(), Some(&aura));
        aura
    }

    /// Removes one Aura and refreshes what it derived; `shed_auras` removes a batch.
    #[cfg_attr(not(has_packages), allow(dead_code))]
    pub(crate) fn delete(ctx: &ReducerContext, id: u64) -> bool {
        let previous = ctx.db.game_aura().id().find(id);
        let removed = previous.is_some();
        match previous {
            Some(aura) => shed_auras(ctx, vec![aura]),
            None => {
                Self::delete_row(ctx, id);
            }
        }
        removed
    }

    fn delete_row(ctx: &ReducerContext, id: u64) -> Option<Aura> {
        let auras = ctx.db.game_aura();
        let previous = auras.id().find(id);
        auras.id().delete(id);
        if let Some(aura) = &previous {
            crate::encounter::blackrock_depths::exploding_heart::removed(ctx, aura);
            crate::pass::forget_auras(aura.target_guid);
            crate::aoi::held::touched(ctx, aura.target_guid, None);
            crate::compact::aura_written(aura);
        }
        super::stacking::dr_window_on_removal(ctx, id);
        ctx.db.game_paused_aura().aura_id().delete(id);
        ctx.db.game_triggered_debuff().aura_id().delete(id);
        ctx.db.game_item_aura().aura_id().delete(id);
        ctx.db.game_item_aura_expiry().aura_id().delete(id);
        if let Some(aura) = &previous {
            aura.refresh_sight(ctx, None);
            if aura.spell_id == crate::pvp::silithyst::CARRY && aura.effect_id & 3 == 1 {
                crate::pvp::silithyst::flag_changed(ctx, aura.target_guid, false);
            }
            if aura.spell_id == crate::gossip::AMOROUS {
                crate::gossip::amorous_changed(ctx, aura.target_guid, false);
            }
            aura.update_animation_flag(ctx, false);
            crate::hunter_trap::aura_changed(ctx, aura);
            crate::breath::aura_changed(ctx, Some(aura), None);
            crate::skill::aura_changed(ctx, Some(aura), None);
            crate::combat::disarm_changed(ctx, Some(aura), None);
            crate::native::aura::changed(ctx, Some(aura), None);
            crate::threat::aura_changed(ctx, Some(aura), None);
            crate::creatures::owner_aura_changed(ctx, aura, false);
            super::area_aura::deleted(ctx, aura);
            super::ground_area::aura_deleted(ctx, aura);
            super::cast::cooldown::aura_removed(ctx, aura);
            super::control::flag_effect_changed(ctx, aura, false);
            crate::reputation::ashbringer::changed(ctx, aura);
            if aura.spell_id == lyracore_shared::battleground::WAITING_TO_RESURRECT_SPELL {
                crate::battleground::resurrection_declined(ctx, aura.target_guid);
            }
            // vmangos Aura::HandlePreventFleeing gives a held fear back, which releases loot.
            if super::prevents_fleeing_aura(aura)
                && super::control::is_feared(ctx, aura.target_guid)
            {
                crate::native::loot::close_window(ctx, aura.target_guid);
            }
        }
        previous
    }
}

/// Deletes the Auras and the cooldowns of every unit that is not a Character. A restart takes those
/// units.
pub(crate) fn forget_creatures(ctx: &ReducerContext) {
    let is_character = |guid| lyracore_shared::guid::high(guid) == 0;
    let auras = ctx.db.game_aura();
    let auras: Vec<u64> = auras
        .iter()
        .filter(|aura| !is_character(aura.target_guid))
        .map(|aura| aura.id)
        .collect();
    for id in auras {
        Aura::delete_row(ctx, id);
    }
    let cooldowns = ctx.db.game_spell_cd();
    let rows = cooldowns
        .iter()
        .filter(|row| !is_character(row.caster_guid));
    for row in rows.collect::<Vec<_>>() {
        cooldowns.id().delete(row.id);
    }
}

/// The unit columns an Aura's effect feeds, which must be recomputed when it changes.
#[derive(Clone, Copy, Default)]
pub(crate) struct AuraProjections {
    vitals: bool,
    pub(super) bear_health_delta: i32,
    pub(super) power_delta: i32,
    pub(super) health_percent: bool,
    pub(super) power_percent: bool,
    pub(super) power_flat: bool,
    sheet: bool,
    mount: bool,
    display: bool,
    form: bool,
    charm: bool,
}

impl AuraProjections {
    pub(crate) fn of(spell_id: u32, kind: u8, parameter: i32) -> Self {
        Self {
            vitals: crate::modifiers::moves_vitals(kind, parameter)
                || kind == lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER,
            bear_health_delta: 0,
            power_delta: 0,
            health_percent: crate::stats::is_endurance(spell_id, kind),
            power_percent: false,
            power_flat: false,
            sheet: crate::modifiers::moves_sheet(spell_id, kind, parameter),
            mount: crate::mount::mount_aura_moves_mount(kind, parameter),
            display: kind == lyracore_shared::spell::taxonomy::A_TRANSFORM,
            form: kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT,
            charm: super::charm::projects(kind, parameter),
        }
    }

    pub(crate) fn for_effect(spell: u32, kind: u8, parameter: i32, source: i32) -> Self {
        let mut changes = Self::of(spell, kind, parameter);
        if kind == super::A_FLAG && matches!(source, 44 | 45) {
            changes.sheet = true;
        }
        if kind == lyracore_shared::spell::taxonomy::A_MOD_HEALTH_POWER {
            changes.health_percent |= source == 133;
            changes.power_percent = source == 132;
            changes.power_flat = source == 35;
        }
        changes
    }

    // The flat health contribution of bear forms rounds up at the old
    // health fraction. Flat power moves current power by the raw aura amount,
    // even when a multiplier changes the maximum by a different amount.
    pub(super) fn with_delta(mut self, spell: u32, source: i32, delta: i32) -> Self {
        if self.vitals && source == 34 && matches!(spell, 1178 | 9635) {
            self.bear_health_delta = delta;
        }
        if self.power_flat {
            self.power_delta = delta;
        }
        self
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            vitals: self.vitals || other.vitals,
            bear_health_delta: self
                .bear_health_delta
                .saturating_add(other.bear_health_delta),
            power_delta: self.power_delta.saturating_add(other.power_delta),
            health_percent: self.health_percent || other.health_percent,
            power_percent: self.power_percent || other.power_percent,
            power_flat: self.power_flat || other.power_flat,
            sheet: self.sheet || other.sheet,
            mount: self.mount || other.mount,
            display: self.display || other.display,
            form: self.form || other.form,
            charm: self.charm || other.charm,
        }
    }

    pub(crate) fn refresh(self, ctx: &ReducerContext, unit_guid: u64) {
        if self.vitals || self.health_percent {
            super::effects::pool_changed(ctx, unit_guid, self);
        }
        if self.sheet {
            super::recompute_sheet(ctx, unit_guid);
        }
        if self.mount {
            crate::mount::recompute_mount(ctx, unit_guid);
        }
        if self.display {
            super::presentation::project_transform(ctx, unit_guid);
        }
        if self.form {
            crate::form::project_form(ctx, unit_guid);
        }
        if self.charm {
            super::charm::project(ctx, unit_guid);
        }
    }
}

/// Removes every Aura in `auras`, opens the diminishing-returns window of each control category
/// that no longer holds the unit, refreshes each touched unit's derived columns once and ends each
/// single-target channel that lost an Aura other than an area Aura copy.
pub(crate) fn shed_auras(ctx: &ReducerContext, auras: Vec<Aura>) {
    shed(ctx, auras, Shed::Removal);
}

/// As `shed_auras`, for a caller that projects the Form itself afterwards.
pub(crate) fn shed_auras_before_projection(ctx: &ReducerContext, auras: Vec<Aura>) {
    shed(ctx, auras, Shed::BeforeProjection);
}

/// As `shed_auras`, for the channel-end functions, which end the channel themselves.
pub(super) fn shed_auras_of_ending_channel(ctx: &ReducerContext, auras: Vec<Aura>) {
    shed(ctx, auras, Shed::EndingChannel);
}

/// Only the expiry pass can finish a channel. A cancellation may also find overdue Auras.
pub(super) fn expire_auras(ctx: &ReducerContext, auras: Vec<Aura>) {
    shed(ctx, auras, Shed::Expiry);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shed {
    Removal,
    Cancel,
    Dispel,
    Death,
    BeforeProjection,
    ReplacingTracker,
    EndingChannel,
    Expiry,
}

pub(super) fn shed(ctx: &ReducerContext, auras: Vec<Aura>, cause: Shed) {
    crate::native::aura::relay_scope(ctx, || {
        shed_in_scope(ctx, auras, cause);
    });
}

fn shed_in_scope(ctx: &ReducerContext, auras: Vec<Aura>, cause: Shed) {
    let now = crate::time::now(ctx);
    let mut touched = std::collections::BTreeMap::<u64, AuraProjections>::new();
    let mut exited = Vec::new();
    let mut tonks = Vec::new();
    let mut shed_spells =
        std::collections::BTreeMap::<(u64, u32), super::control::ChannelAuraLoss>::new();
    for aura in auras {
        // Deliberate Deviation `an_area_aura_copy_never_ends_the_channel`.
        let copy = super::area_aura::is_copy(ctx, aura.id);
        // delete_row also drops the source item link.
        let cast_item = (aura.spell_id == 11826 && cause == Shed::Expiry)
            .then(|| aura.item_guid(ctx))
            .filter(|&id| id != 0);
        let Some(aura) = Aura::delete_row(ctx, aura.id) else {
            continue;
        };
        super::source_behavior::wyvern_sting_removed(ctx, &aura);
        super::death_triggers::removed(ctx, &aura, cause);
        super::scripted_aura::removed(ctx, &aura, cause, cast_item);
        if let Some(control) = super::tonk::Control::removed(
            aura.spell_id,
            aura.effect_id,
            aura.caster_guid,
            aura.target_guid,
        ) {
            tonks.push(control);
        }
        if cause == Shed::Expiry {
            crate::combo::retain_aura_expired(ctx, &aura);
        }
        if aura.spell_id == crate::pvp::silithyst::CARRY
            && aura.effect_id & 3 == 1
            && matches!(cause, Shed::Cancel | Shed::Death | Shed::Dispel)
        {
            crate::pvp::silithyst::drop_resource(ctx, aura.target_guid);
        }
        if !copy && cause != Shed::EndingChannel {
            let loss = shed_spells
                .entry((aura.caster_guid, aura.spell_id))
                .or_default();
            if aura.expires_at > now {
                loss.removed = true;
            } else {
                loss.record_expiry(ctx, &aura);
            }
        }
        let projections = touched.entry(aura.target_guid).or_default();
        *projections = projections.union(
            AuraProjections::for_effect(aura.spell_id, aura.eff_kind, aura.eff_p0, aura.eff_p1)
                .with_delta(
                    aura.spell_id,
                    aura.eff_p1,
                    crate::modifiers::stacked_amount(aura.amount, aura.stacks).saturating_neg(),
                ),
        );
        if aura.eff_kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT {
            exited.push(aura);
        }
    }
    for aura in exited {
        crate::form::exited(ctx, &aura);
    }
    for (unit_guid, mut projections) in touched {
        projections.form &= cause != Shed::BeforeProjection;
        projections.sheet &= cause != Shed::ReplacingTracker;
        projections.refresh(ctx, unit_guid);
    }
    // OnAfterApply runs after ModPossess has returned control to the player.
    for control in tonks {
        control.end(ctx);
    }
    for ((caster_guid, spell_id), loss) in shed_spells {
        super::control::end_channel_that_lost_an_aura(ctx, caster_guid, spell_id, loss);
    }
}

pub(crate) fn auras_on(ctx: &ReducerContext, unit_guid: u64) -> impl Iterator<Item = Aura> {
    crate::pass::auras_on(ctx, unit_guid)
}

pub(crate) fn is_stealthed(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|a| a.grants_stealth())
}

/// Ends every Aura of each spell that stealths the unit, as vmangos removes the whole holder, so
/// Stealth's Form and slow end with it.
pub(crate) fn break_stealth(ctx: &ReducerContext, unit_guid: u64) {
    shed_auras(ctx, stealth_spell_auras(ctx, unit_guid, 0));
}

/// The unit's Auras of each spell, other than `except_spell`, that grants stealth.
pub(crate) fn stealth_spell_auras(
    ctx: &ReducerContext,
    unit_guid: u64,
    except_spell: u32,
) -> Vec<Aura> {
    let spells: std::collections::BTreeSet<u32> = auras_on(ctx, unit_guid)
        .filter(|a| a.grants_stealth() && a.spell_id != except_spell)
        .map(|a| a.spell_id)
        .collect();
    if spells.is_empty() {
        return Vec::new();
    }
    auras_on(ctx, unit_guid)
        .filter(|a| spells.contains(&a.spell_id))
        .collect()
}

crate::character_owned!(delete, fn sweep_delete_game_aura(ctx, character_guid) {
    let auras = ctx.db.game_aura();
    let ids: Vec<u64> = auras.by_target().filter(&character_guid).map(|a| a.id).collect();
    crate::native::aura::relay_scope(ctx, || {
        for id in ids {
            Aura::delete_row(ctx, id);
        }
    });
});
crate::character_owned!(transfer, fn sweep_transfer_game_aura(ctx, character_guid, io) {
    crate::native::aura::relay_scope(ctx, || crate::transfer::move_rows(
        ctx, io,
        || ctx.db.game_aura().by_target().filter(character_guid)
            .filter(|aura| {
                aura.item_guid(ctx) == 0
                    && !super::area_aura::is_copy(ctx, aura.id)
                    && !super::ground_area::gave(ctx, aura.id)
            })
            .filter_map(|mut aura| {
                if let Some(saved) = ctx.db.game_paused_aura().aura_id().find(aura.id) {
                    if !saved.load(ctx, &mut aura) {
                        return None;
                    }
                }
                Some(aura)
            })
            .collect(),
        |ctx, mut aura: Aura| { aura.id = 0; aura.insert(ctx); },
    ));
});

pub const CAST_FAIL_NONE: u8 = 0;
pub const CAST_FAIL_NO_POWER: u8 = super::CastRefusalReason::NoPower.failure_code();
pub const CAST_FAIL_INTERRUPTED: u8 = super::CastRefusalReason::Interrupted.failure_code();

// Codes are append-only for rolling Module updates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum SpellCastEventKind {
    Start = 1,
    Go = 2,
    Interrupt = 3,
    Pushback = 4,
    ProcLog = 5,
    PeriodicLog = 6,
    LeechLog = 7,
    LeechHealLog = 8,
    // A PeriodicLog of a tick that restores a percent of the maximum: Spell.dbc aura 20 or 21.
    PercentPeriodicLog = 9,
}

#[table(
    accessor = game_spell_cast_event_live,
    name = "volatile_game_spell_cast_event_live",
    public,
    event,
)]
pub struct SpellCastEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub created_at: Timestamp,
    #[default(0u64)]
    pub target_guid: u64,
    #[default(0u32)]
    pub cast_time_ms: u32,
    // Timed completions and queued strike GO events must not emit a second START.
    #[default(false)]
    pub is_completion: bool,
    #[default(0u32)]
    pub damage: u32,
    // SpellSchool index 0..=6, rather than a school bitmask.
    #[default(0u8)]
    pub school: u8,
    #[default(false)]
    pub is_crit: bool,
    #[default(0u32)]
    pub resisted: u32,
    #[default(0u32)]
    pub absorbed: u32,
    #[default(false)]
    pub is_interrupted: bool,
    // Zero-duration SMSG_SPELL_COOLDOWN leaves the 1.12 client action button stuck.
    #[default(0u32)]
    pub cooldown_ms: u32,
    #[default(0u32)]
    pub delay_ms: u32,
    // Combat log amount before clipping to the target’s missing health.
    #[default(0u32)]
    pub healed: u32,
    #[default(false)]
    pub is_proc_log: bool,
    #[default(0u8)]
    pub swing_hit_info: u8,
    // From the caster's CMSG_CAST_SPELL; its handler sends an instant cast's START and CAST_RESULT.
    #[default(false)]
    pub client_initiated: bool,
    // SpacetimeDB encodes an untyped zero as u32; u64 defaults must be typed.
    #[default(0u32)]
    pub map_id: u32,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
    // A `CastRefusalReason` code; its failed SMSG_CAST_RESULT releases the queued melee ability.
    #[default(0u8)]
    pub failure_reason: u8,
    // Zero selects legacy field decoding; new rows use nonzero codes.
    #[default(0u8)]
    pub kind: u8,
    // `CAST_MISS_*` for the primary target on a GO row.
    #[default(0u8)]
    pub miss_info: u8,
    // Power given to the primary target; `power_type` is the target's power byte.
    #[default(0u32)]
    pub energized: u32,
    #[default(0u8)]
    pub power_type: u8,
    // Damage a partial block took.
    #[default(0u32)]
    pub blocked_amount: u32,
    // A `StrikeSwingReport` code; a queued strike's GO row also reports its swing.
    #[default(0u8)]
    pub strike_swing_report: u8,
}

/// How a GO row reports a queued strike's swing (vmangos Spell::SendMeleeAttackingStateUpdate).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum StrikeSwingReport {
    None = 0,
    WithDamage = 1,
    /// SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE: the swing's damage fields stay zero.
    WithoutDamage = 2,
}

impl StrikeSwingReport {
    pub(crate) fn from_code(code: u8) -> Self {
        match code {
            1 => Self::WithDamage,
            2 => Self::WithoutDamage,
            _ => Self::None,
        }
    }
}

pub const CAST_MISS_NONE: u8 = 0;
pub const CAST_MISS_MISS: u8 = 1;
/// Vanilla reports a magic spell's failed hit roll as a full resist.
pub const CAST_MISS_RESIST: u8 = 2;
pub const CAST_MISS_DODGE: u8 = 3;
pub const CAST_MISS_PARRY: u8 = 4;
pub const CAST_MISS_BLOCK: u8 = 5;
pub const CAST_MISS_EVADE: u8 = 6;
pub const CAST_MISS_IMMUNE: u8 = 7;
pub const CAST_MISS_IMMUNE2: u8 = 8;
pub const CAST_MISS_REFLECT: u8 = 11;

impl SpellImpactEvent {
    fn publish(ctx: &ReducerContext, row: Self) -> Self {
        let event = ctx.db.game_spell_impact_event_live().insert(row);
        #[cfg(feature = "debug_reducers")]
        for observe in crate::GAME_HOOKS_ON_FIXTURE_SPELL_IMPACT {
            observe(ctx, &event);
        }
        event
    }

    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        crate::native::spell::spell_impact(ctx, &row, None);
        Self::publish(ctx, row)
    }

    pub(crate) fn insert_split(ctx: &ReducerContext, periodic: bool, row: Self) -> Self {
        crate::native::spell::spell_impact(ctx, &row, Some(periodic));
        Self::publish(ctx, row)
    }
}

impl SpellCastEvent {
    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        Self::insert_at(ctx, row, crate::native::spell::GoDelivery::Pending)
    }

    /// Inserts a row; `delivery` says whether its GO packets went out already.
    pub(crate) fn insert_at(
        ctx: &ReducerContext,
        row: Self,
        delivery: crate::native::spell::GoDelivery,
    ) -> Self {
        crate::native::spell::cast_event(ctx, &row, delivery);
        let event = ctx.db.game_spell_cast_event_live().insert(row);
        #[cfg(feature = "debug_reducers")]
        for observe in crate::GAME_HOOKS_ON_FIXTURE_SPELL_CAST {
            observe(ctx, &event);
        }
        event
    }

    pub(crate) fn signal(
        ctx: &ReducerContext,
        caster_guid: u64,
        spell_id: u32,
        kind: SpellCastEventKind,
    ) -> Self {
        Self::signal_addr(
            ctx,
            caster_guid,
            spell_id,
            crate::helpers::grid_of(ctx, caster_guid),
            kind,
        )
    }

    pub(crate) fn signal_at(
        ctx: &ReducerContext,
        caster: &WorldEntity,
        spell_id: u32,
        kind: SpellCastEventKind,
    ) -> Self {
        Self::signal_addr(
            ctx,
            caster.guid,
            spell_id,
            crate::helpers::entity_addr(caster),
            kind,
        )
    }

    /// Addressed at `unit`, since the caster may be far away or gone.
    pub(crate) fn tick_log(
        ctx: &ReducerContext,
        caster_guid: u64,
        spell_id: u32,
        unit: &WorldEntity,
        kind: SpellCastEventKind,
    ) -> Self {
        Self {
            target_guid: unit.guid,
            ..Self::signal_addr(
                ctx,
                caster_guid,
                spell_id,
                crate::helpers::entity_addr(unit),
                kind,
            )
        }
    }

    fn signal_addr(
        ctx: &ReducerContext,
        caster_guid: u64,
        spell_id: u32,
        address: (u32, u64, i32, i32),
        kind: SpellCastEventKind,
    ) -> Self {
        let (map_id, instance_id, grid_x, grid_y) = address;
        Self {
            id: 0,
            caster_guid,
            spell_id,
            created_at: crate::time::now(ctx),
            target_guid: 0,
            cast_time_ms: 0,
            is_completion: false,
            damage: 0,
            school: 0,
            is_crit: false,
            resisted: 0,
            absorbed: 0,
            is_interrupted: false,
            cooldown_ms: 0,
            delay_ms: 0,
            healed: 0,
            is_proc_log: false,
            swing_hit_info: 0,
            client_initiated: false,
            map_id,
            instance_id,
            grid_x,
            grid_y,
            failure_reason: CAST_FAIL_NONE,
            kind: kind as u8,
            miss_info: CAST_MISS_NONE,
            energized: 0,
            power_type: 0,
            blocked_amount: 0,
            strike_swing_report: 0,
        }
    }
}

#[table(
    accessor = game_global_cooldown,
    name = "volatile_game_global_cooldown",
    public,
    index(accessor = by_caster_category, btree(columns = [caster_guid, category]))
)]
pub struct GlobalCooldown {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub caster_guid: u64,
    pub category: u32,
    pub ready_at: Timestamp,
    /// Only a preparing NPC or pet strike may cancel this deadline.
    #[default(0u32)]
    pub queued_melee_spell: u32,
    /// Shard-local preparation that started this deadline. Zero has no owner.
    #[default(0u64)]
    pub pending_cast_id: u64,
}

// Keep the original four-field BSATN shape for in-flight character ports.
// Neither queued strikes nor local scheduled cast IDs travel with a character.
#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct TransferredGlobalCooldown {
    pub id: u64,
    pub caster_guid: u64,
    pub category: u32,
    pub ready_at: Timestamp,
}

crate::character_owned!(delete, fn sweep_delete_game_global_cooldown(ctx, character_guid) {
    ctx.db.game_global_cooldown().by_caster_category().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_global_cooldown(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || ctx.db.game_global_cooldown().by_caster_category().filter(&character_guid)
            .map(|row| TransferredGlobalCooldown {
                id: row.id,
                caster_guid: row.caster_guid,
                category: row.category,
                ready_at: row.ready_at,
            }).collect(),
        |ctx, row| {
            ctx.db.game_global_cooldown().insert(GlobalCooldown {
                id: 0,
                caster_guid: row.caster_guid,
                category: row.category,
                ready_at: row.ready_at,
                queued_melee_spell: 0,
                pending_cast_id: 0,
            });
        },
    );
});

#[table(accessor = game_spell_cd, public, index(accessor = by_caster, btree(columns = [caster_guid])))]
pub struct SpellCd {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub ready_at: Timestamp,
    #[default(0u32)]
    pub category: u32,
    #[default(0i64)]
    pub category_ready_micros: i64,
    #[default(0u32)]
    pub item_id: u32,
    // SpellCaster.h retains the individual deadline beneath a permanent category hold.
    #[default(0i64)]
    pub held_spell_ready_micros: i64,
}

impl SpellCd {
    pub(crate) fn held(&self) -> bool {
        self.ready_at.to_micros_since_unix_epoch() == i64::MAX
    }
}

crate::character_owned!(delete, fn sweep_delete_game_spell_cd(ctx, character_guid) {
    let cooldowns = ctx.db.game_spell_cd();
    for cooldown in cooldowns.by_caster().filter(character_guid).collect::<Vec<_>>() {
        cooldowns.id().delete(cooldown.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_spell_cd(ctx, character_guid, io) {
    table = game_spell_cd,
    by = by_caster,
    remint = id,
});

#[table(
    accessor = game_school_lockout,
    name = "volatile_game_school_lockout",
    public,
    index(accessor = by_caster, btree(columns = [caster_guid])),
)]
pub struct SchoolLockout {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub caster_guid: u64,
    pub school: u8,
    pub until: Timestamp,
}

crate::character_owned!(delete, fn sweep_delete_game_school_lockout(ctx, character_guid) {
    ctx.db.game_school_lockout().by_caster().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_school_lockout(ctx, character_guid, io) {
    table = game_school_lockout,
    by = by_caster,
    remint = id,
});

#[table(accessor = game_aura_schedule, scheduled(tick_auras))]
pub struct AuraSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

// docs/schema.md#ground-areas gives the rule; `spell/ground_area.rs` holds the pass.
#[table(
    accessor = game_ground_area,
    name = "volatile_game_ground_area",
    index(accessor = by_caster, btree(columns = [caster_guid])),
)]
#[derive(Clone)]
pub struct GroundArea {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub spell_id: u32,
    pub caster_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius_yd: f32,
    // Level-scaled points before each entering unit rolls its die and takes caster bonuses.
    pub amount: i32,
    // Unread: the area's Aura holds its school, period and next tick.
    pub school_mask: u8,
    pub period_ms: u32,
    pub next_tick_micros: i64,
    pub expires_at: Timestamp,
    #[default(0)]
    pub effect_id: u64,
    #[default(false)]
    pub farsight: bool,
    #[default(false)]
    pub viewing: bool,
}

// Client build 5875 draws the ground effect from a DynamicObject CREATE.
#[table(
    accessor = game_dynamic_object,
    name = "volatile_game_dynamic_object",
    public,
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell])),
)]
pub struct DynamicObject {
    #[primary_key]
    pub guid: u64,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius_yd: f32,
    #[default(0i64)]
    pub cell: i64,
}

impl DynamicObject {
    pub(crate) fn position_cell(&self) -> i64 {
        lyracore_shared::spatial::cell_id_at(self.x, self.y)
    }

    pub(crate) fn insert(mut self, ctx: &ReducerContext) {
        self.cell = self.position_cell();
        let object = ctx.db.game_dynamic_object().insert(self);
        #[cfg(feature = "conformance_test_fixture")]
        crate::native::debug::record_birth(
            ctx,
            object.guid,
            object.map_id,
            object.instance_id,
            object.cell,
        );
        crate::aoi::dynamic_object_changed(ctx, &object, true);
    }

    pub(crate) fn repair_cell(mut self, ctx: &ReducerContext) {
        self.cell = self.position_cell();
        let object = ctx.db.game_dynamic_object().guid().update(self);
        crate::aoi::dynamic_object_changed(ctx, &object, false);
    }

    pub(crate) fn delete(ctx: &ReducerContext, guid: u64) {
        ctx.db.game_dynamic_object().guid().delete(guid);
        crate::aoi::remove_subject(ctx, crate::aoi::DYNAMIC_OBJECT, guid);
    }
}

#[table(accessor = game_ground_area_schedule, scheduled(tick_ground_areas))]
pub struct GroundAreaSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[table(
    accessor = game_pending_cast,
    name = "volatile_game_pending_cast",
    scheduled(fire_pending_cast),
    index(accessor = by_caster, btree(columns = [caster_guid])),
    index(accessor = by_target, btree(columns = [target_guid]))
)]
pub struct PendingCast {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub caster_guid: u64,
    pub spell_id: u32,
    pub level: u8,
    pub target_guid: u64,
    #[default(0)]
    pub pushback_count: u8,
    // has_dest distinguishes an absent destination from the valid point 0,0,0.
    #[default(false)]
    pub has_dest: bool,
    #[default(0.0)]
    pub dest_x: f32,
    #[default(0.0)]
    pub dest_y: f32,
    #[default(0.0)]
    pub dest_z: f32,
    // Zero is no item target; item guids start above zero.
    #[default(0u64)]
    pub item_target_guid: u64,
    #[default(None::<u32>)]
    pub cooldown_category: Option<u32>,
    // Zero is no cast item; item guids start above zero.
    #[default(0u64)]
    pub cast_item_guid: u64,
    // The full cast time that caps a pushback; zero for a cast in flight when the column was added.
    #[default(0u32)]
    pub cast_time_ms: u32,
    // Unix microseconds the cast began; zero for a cast in flight when the column was added.
    #[default(0i64)]
    pub began_at_micros: i64,
    #[default(false)]
    pub explicit_self: bool,
    #[default(None::<crate::native::spell::CastExtras>)]
    pub extras: Option<crate::native::spell::CastExtras>,
}

impl PendingCast {
    pub(crate) fn scheduled(
        request: &CastRequest,
        scheduled_at: ScheduleAt,
        cast_time_ms: u32,
        began_at: Timestamp,
    ) -> Self {
        let (has_dest, (dest_x, dest_y, dest_z)) = match request.dest {
            Some(point) => (true, point),
            None => (false, (0.0, 0.0, 0.0)),
        };
        Self {
            scheduled_id: 0,
            scheduled_at,
            caster_guid: request.caster_guid,
            spell_id: request.spell_id,
            level: request.level,
            target_guid: request.target_guid,
            pushback_count: 0,
            has_dest,
            dest_x,
            dest_y,
            dest_z,
            item_target_guid: request.item_target.unwrap_or(0),
            cooldown_category: request.cooldown_category,
            cast_item_guid: request.cast_item.unwrap_or(0),
            cast_time_ms,
            began_at_micros: began_at.to_micros_since_unix_epoch(),
            explicit_self: request.explicit_self,
            extras: request.extras.clone(),
        }
    }

    pub(crate) fn began_at(&self) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(self.began_at_micros)
    }

    /// The stored request. The row keeps no client initiation, so a completion reports none.
    pub(crate) fn request(&self) -> CastRequest {
        CastRequest {
            caster_guid: self.caster_guid,
            spell_id: self.spell_id,
            level: self.level,
            target_guid: self.target_guid,
            explicit_self: self.explicit_self,
            extras: self.extras.clone(),
            client_initiated: false,
            dest: self
                .has_dest
                .then_some((self.dest_x, self.dest_y, self.dest_z)),
            battleground_object: None,
            item_target: (self.item_target_guid != 0).then_some(self.item_target_guid),
            cast_item: (self.cast_item_guid != 0).then_some(self.cast_item_guid),
            cooldown_category: self.cooldown_category,
            list_pass_ms: None,
            original_caster: None,
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct ImpactThreatTarget {
    pub unit: u64,
    pub mask: u8,
}

#[table(
    accessor = game_pending_spell_impact,
    name = "volatile_game_pending_spell_impact",
    scheduled(fire_spell_impact),
    index(accessor = by_caster, btree(columns = [caster_guid]))
)]
pub struct PendingSpellImpact {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub caster_guid: u64,
    pub target_guid: u64,
    pub spell_id: u32,
    pub school_index: u8,
    pub is_crit: bool,
    pub resisted: u32,
    pub after_resist: i32, // Rolled at cast time, after crit, block and resist but before absorb.
    // Preserve triggered origin across travel time so a proc missile cannot trigger more procs.
    #[default(false)]
    pub triggered: bool,
    #[default(0u32)]
    pub blocked: u32,
    // Read docs/schema.md#spell-travel for what an impact lands and what each column defaults to.
    #[default(true)]
    pub carries_damage: bool,
    #[default(0u8)]
    pub effect_mask: u8, // Bit `1 << effect_index` for each effect other than damage.
    #[default(0u8)]
    pub level: u8,
    #[default(0u64)]
    pub cast_target_guid: u64,
    #[default(0i32)]
    pub effect_0_points: i32,
    #[default(0i32)]
    pub effect_1_points: i32,
    #[default(0i32)]
    pub effect_2_points: i32,
    // Only a triggering aura splits the stun and root groups.
    #[default(false)]
    pub aura_triggered: bool,
    // The launch origin and target order decide refusal and control procs independently of damage.
    #[default(false)]
    pub can_trigger: bool,
    #[default(false)]
    pub secondary_target: bool,
    // The proc stack is gone by the time a missile lands.
    #[default(0u32)]
    pub raising_spell: u32,
    #[default(false)]
    pub raised_by_proc: bool,
    // A cast-end holder already observed this healing roll at launch.
    #[default(None::<bool>)]
    pub heal_crit: Option<bool>,
    // Older flights already fired their follow-up on launch.
    #[default(true)]
    pub suppress_follow_up: bool,
    // Power Burn joins this amount before the launch block and partial resist are applied.
    #[default(0u32)]
    pub launch_damage: u32,
    #[default(0u32)]
    pub block_value: u32,
    #[default(0i8)]
    pub resist_quarters: i8,
    #[default(0u32)]
    pub resist_dither: u32,
    #[default(0u8)]
    pub launch_miss: u8,
    #[default(0u8)]
    pub targeted_mask: u8,
    #[default(false)]
    pub weapon_procs: bool,
    // Harmful threat travels per target. Helpful threat travels with the first arrival.
    #[default(None::<Vec<ImpactThreatTarget>>)]
    pub threat_targets: Option<Vec<ImpactThreatTarget>>,
}

#[table(
    accessor = game_spell_impact_event_live,
    name = "volatile_game_spell_impact_event_live",
    public,
    event,
)]
pub struct SpellImpactEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub caster_guid: u64,
    pub target_guid: u64,
    pub spell_id: u32,
    pub created_at: Timestamp,
    pub damage: u32,
    pub school: u8,
    pub is_crit: bool,
    pub resisted: u32,
    pub absorbed: u32,
    #[default(0u32)]
    pub map_id: u32,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
    #[default(0u32)]
    pub blocked: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct ResurrectionSite {
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

#[table(accessor = game_resurrect_request, name = "volatile_game_resurrect_request", public)]
pub struct ResurrectRequest {
    #[primary_key]
    pub target_guid: u64,
    pub target_identity: Identity,
    pub caster_guid: u64,
    pub caster_name: String,
    pub points: i32,
    pub created_at: Timestamp,
    // Zero health identifies offers made before the amounts were stored.
    #[default(0u32)]
    pub health: u32,
    #[default(0u32)]
    pub mana: u32,
    // Creature casts and offers from before placement was recorded revive in place.
    #[default(None::<ResurrectionSite>)]
    pub site: Option<ResurrectionSite>,
}

crate::character_owned!(delete, fn sweep_delete_game_resurrect_request(ctx, character_guid) {
    ResurrectRequest::delete(ctx, character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_resurrect_request(ctx, character_guid, io) {
    table = game_resurrect_request,
    primary_key = target_guid,
});

impl ResurrectRequest {
    pub(crate) fn insert(self, ctx: &ReducerContext) -> bool {
        let requests = ctx.db.game_resurrect_request();
        if requests.target_guid().find(self.target_guid).is_some()
            || crate::ghost::death(ctx, self.target_guid).is_some_and(|row| row.accepted.is_some())
        {
            return false;
        }
        let row = requests.insert(self);
        crate::native::death::resurrect_offered(ctx, &row);
        true
    }

    pub(crate) fn delete(ctx: &ReducerContext, guid: u64) {
        ctx.db.game_resurrect_request().target_guid().delete(guid);
    }
}

#[table(accessor = game_self_resurrect_option, public)]
pub struct SelfResurrectOption {
    #[primary_key]
    pub character_guid: u64,
    pub spell_id: u32,
}

impl SelfResurrectOption {
    pub(crate) fn set(ctx: &ReducerContext, guid: u64, spell_id: Option<u32>) {
        let options = ctx.db.game_self_resurrect_option();
        if options.character_guid().find(guid).map(|row| row.spell_id) == spell_id {
            return;
        }
        options.character_guid().delete(guid);
        if let Some(spell_id) = spell_id {
            options.insert(SelfResurrectOption {
                character_guid: guid,
                spell_id,
            });
        }
        crate::native::death::self_resurrection_changed(ctx, guid, spell_id.unwrap_or(0));
    }
}

#[cfg(test)]
mod pending_cast_tests {
    use super::*;

    fn round_trip(request: CastRequest) -> CastRequest {
        let began_at = Timestamp::from_micros_since_unix_epoch(1_000_000);
        PendingCast::scheduled(&request, ScheduleAt::Time(began_at), 1500, began_at).request()
    }

    #[test]
    fn cast_time_uses_whole_skill_steps_signed_base_level_and_a_rank_cap() {
        let mut spell = super::Spell::blank(3947, "Craft");
        spell.cast_time_ms = 5125;
        spell.cast_time_per_level_ms = -125;
        spell.min_cast_time_ms = 3000;
        assert_eq!(spell.cast_time_at_rank(4), 5125);
        assert_eq!(spell.cast_time_at_rank(5), 5000);
        assert_eq!(spell.cast_time_at_rank(300), 3000);
        spell.base_level = 2;
        spell.max_level = 12;
        assert_eq!(spell.cast_time_at_rank(0), 5375);
        assert_eq!(spell.cast_time_at_rank(300), 3875);
    }

    #[test]
    fn a_pending_cast_keeps_its_ground_point_items_and_cooldown_category() {
        let request = CastRequest {
            dest: Some((0.0, 0.0, 0.0)),
            item_target: Some(7),
            extras: Some(crate::native::spell::CastExtras {
                corpse: 5,
                text: Some("saved".into()),
                requested_spell: Some(42),
                ..Default::default()
            }),
            cast_item: Some(9),
            cooldown_category: Some(11),
            ..CastRequest::new(1, 2, 3, 4)
        };
        assert_eq!(round_trip(request.clone()), request);
        assert_eq!(
            round_trip(CastRequest::new(1, 2, 3, 1)),
            CastRequest::new(1, 2, 3, 1)
        );
    }

    #[test]
    fn a_pending_cast_does_not_keep_client_initiation() {
        let request = CastRequest {
            client_initiated: true,
            ..CastRequest::new(1, 2, 3, 4)
        };
        assert_eq!(round_trip(request), CastRequest::new(1, 2, 3, 4));
    }
}

#[cfg(test)]
mod interrupt_flag_tests {
    use super::{DamageResponse, Spell};

    fn spell(interrupt_flags: u32, channel_interrupt_flags: u32, prevention_type: u8) -> Spell {
        Spell {
            interrupt_flags,
            channel_interrupt_flags,
            prevention_type,
            ..Spell::blank(1, "Interrupt fixture")
        }
    }

    fn channel(interrupt_flags: u32, channel_interrupt_flags: u32, prevention_type: u8) -> Spell {
        Spell {
            cast_flags: crate::spell::CAST_FLAG_CHANNELED,
            ..spell(interrupt_flags, channel_interrupt_flags, prevention_type)
        }
    }

    #[test]
    fn teleport_interrupts_only_channels_cancelled_by_movement_or_turning() {
        assert!(channel(0, 0x08, 0).channel_ends_on_teleport());
        assert!(channel(0, 0x10, 0).channel_ends_on_teleport());
        assert!(!channel(0x01, 0x20, 0).channel_ends_on_teleport());
    }

    #[test]
    fn damage_pushes_back_fireball_cancels_hearthstone_and_leaves_a_cast_without_either_flag() {
        let fireball = spell(0x0F, 0, 1);
        let hearthstone = spell(0x1F, 0, 0);
        let without_pushback = spell(0x09, 0, 1);
        assert_eq!(fireball.cast_damage_response(), DamageResponse::Delayed);
        assert_eq!(
            hearthstone.cast_damage_response(),
            DamageResponse::Cancelled
        );
        assert_eq!(
            without_pushback.cast_damage_response(),
            DamageResponse::Unaffected
        );
    }

    #[test]
    fn a_hit_absorbed_whole_cancels_hearthstone_but_not_fireball_or_drain_life() {
        assert!(spell(0x1F, 0, 0).cancelled_by_absorbed_damage());
        assert!(!spell(0x0F, 0, 1).cancelled_by_absorbed_damage());
        assert!(!channel(0x0F, 0x7C0C, 1).cancelled_by_absorbed_damage());
    }

    #[test]
    fn damage_delays_drain_life_and_cancels_first_aid_but_not_a_channelled_spells_cast() {
        let drain_life = channel(0x0F, 0x7C0C, 1);
        let first_aid = channel(0, 0x3C0E, 0);
        let without_damage_flags = channel(0x09, 0x3C1C, 1);
        assert_eq!(
            drain_life.channel_damage_response(),
            DamageResponse::Delayed
        );
        assert_eq!(
            first_aid.channel_damage_response(),
            DamageResponse::Cancelled
        );
        assert_eq!(
            without_damage_flags.channel_damage_response(),
            DamageResponse::Unaffected
        );
        assert_eq!(
            drain_life.cast_damage_response(),
            DamageResponse::Unaffected
        );
    }

    #[test]
    fn an_interrupt_effect_stops_only_a_silenceable_cast_or_channel() {
        let fireball = spell(0x0F, 0, 1);
        let drain_life = channel(0x0F, 0x7C0C, 1);
        let hurricane = channel(0x01, 0x7C0C, 1);
        let first_aid = channel(0, 0x3C0E, 0);
        let volley = channel(0x09, 0x7C0C, 2);
        let cast_without_pushback = spell(0x09, 0, 1);
        assert!(fireball.yields_to_interrupt_effect());
        assert!(drain_life.yields_to_interrupt_effect());
        assert!(hurricane.yields_to_interrupt_effect());
        assert!(!first_aid.yields_to_interrupt_effect());
        assert!(!volley.yields_to_interrupt_effect());
        assert!(!cast_without_pushback.yields_to_interrupt_effect());
    }

    #[test]
    fn a_spell_without_imported_interrupt_fields_keeps_the_behaviour_from_before_them() {
        let cast = Spell::blank(1, "Interrupt fixture");
        let channel = Spell {
            cast_flags: crate::spell::CAST_FLAG_CHANNELED,
            ..Spell::blank(2, "Interrupt fixture")
        };
        assert_eq!(cast.cast_damage_response(), DamageResponse::Delayed);
        assert_eq!(
            channel.channel_damage_response(),
            DamageResponse::Unaffected
        );
        assert!(cast.yields_to_interrupt_effect());
        assert!(channel.yields_to_interrupt_effect());
    }
}
