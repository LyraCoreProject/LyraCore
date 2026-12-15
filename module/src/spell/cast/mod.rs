pub(crate) mod cooldown;
pub(crate) use cooldown::script_cooldown;
pub(super) mod depth;
#[cfg(test)]
pub(crate) use druid::enrage_points;
mod druid;
mod encounter;
mod execute;
mod friend_or_foe;
mod impact;
mod judgement;
pub(crate) mod object;
pub(crate) mod resolve;
pub(crate) mod rules;
mod scripted_effect;
mod targeting;

pub(crate) use impact::land_spell_impact;
pub(crate) use judgement::{is_seal, refresh_on_melee_damage};
pub(crate) use resolve::resolve_cast;
pub(crate) use resolve::{
    apply_item_auras, apply_spell_auras, apply_spell_auras_with_amount, begin_cast,
    begin_loaded_cast, cast_aura_triggered, cast_from_trap, cast_judgement_reward,
    cast_periodic_trigger, cast_triggered, cast_unseen_on_self, charge_spell_cost,
    check_cast_start_gates, check_list_cast_gates, clear_dead_callback_cast_admission,
    complete_cast, global_cooldown_end, is_area_effect, is_area_spell, record_spell_cooldown,
    refund_avoided_cost, start_creature_spell, start_list_spell, start_spell_cooldown, CastRequest,
    CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode, CreatureSpellTarget,
    LoadedSpell,
};
pub(super) use scripted_effect::start_self;
#[cfg(feature = "debug_reducers")]
pub(crate) use targeting::blink_forward;
pub(super) use targeting::roll_spell_damage;
pub(crate) use targeting::{
    apply_direct_heal, apply_effect, apply_set_effect, aura_apply, aura_flags,
    aura_has_visible_slot, aura_points, displaces_other_rank, faction_target_violation,
    first_tick_micros, frozen_eff_p1, gain_recipe_skill, helps_units, place_aura,
    queued_strike_chain, recipe_reagents, resurrection_percent, select_targets, spell_misses,
    AuraPlacement, ItemGrantOutcome, Selection,
};
