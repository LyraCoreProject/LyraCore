pub(crate) mod area_aura;
mod cannibalize;
pub(crate) mod cast;
pub(crate) mod chance_on_hit;
mod channel_cost;
pub(crate) mod charm;
mod outcome;
mod periodic_child;
pub(crate) mod periodic_tick;
mod presentation;
mod priest;
mod raid_scripts;
mod repair;
pub(crate) use repair::{repair_cast_auras, shed_absent_unit_auras, shed_stealth_remnants};
mod rolls;
mod sanctuary;
pub(crate) use outcome::{
    cast_readiness, pending_cast, request_cast, CastFinish, CastGateRefusal, CastHandle,
    CastRefusal, CastRefusalKind, CastRefusalReason, CastStart,
};
pub(crate) use presentation::{native_character_scale, recompute_display};
pub(crate) use sanctuary::interrupt_casts_on_life_change;
pub(crate) mod bonuses;
mod control;
mod death_ray;
mod death_triggers;
pub(crate) mod delayed_script;
mod dispel;
mod effects;
mod formulas;
mod grobbulus;
pub(crate) mod ground_area;
mod immunity_purge;
pub(crate) mod knock_back;
mod leech;
pub(crate) mod movement;
mod power;
pub(crate) mod proc;
mod resist;
pub(crate) mod scheduler;
mod school_immunity;
mod scripted_aura;
pub(crate) use scripted_aura::temporary_health;
mod self_resurrect;
pub(crate) mod send_event;
mod shaman;
mod sleep;
pub(crate) use sleep::resume_area_auras;
pub(crate) mod source_behavior;
mod spell_modifier;
pub(crate) mod spellbook;
pub(crate) mod stacking;
pub(crate) mod tables;
mod taxonomy;
mod tonk;
pub(crate) mod warlock;
mod winter_veil;

#[cfg(test)]
mod tests;

#[cfg(feature = "debug_reducers")]
pub(crate) use cast::blink_forward;
pub(crate) use cast::resolve_cast;
pub(crate) use cast::{
    apply_direct_heal, apply_effect, apply_item_auras, apply_spell_auras,
    apply_spell_auras_with_amount, aura_apply, begin_cast, begin_loaded_cast, cast_aura_triggered,
    cast_from_trap, cast_judgement_reward, cast_periodic_trigger, cast_triggered,
    cast_unseen_on_self, charge_spell_cost, check_cast_start_gates, check_list_cast_gates,
    clear_dead_callback_cast_admission, complete_cast, faction_target_violation,
    global_cooldown_end, helps_units, queued_strike_chain, recipe_reagents, record_spell_cooldown,
    refund_avoided_cost, resurrection_percent, select_targets, start_creature_spell,
    start_list_spell, start_spell_cooldown, CastRequest, CreatureSpellCasterAdmission,
    CreatureSpellStart, CreatureSpellStartMode, CreatureSpellTarget, ItemGrantOutcome, LoadedSpell,
    Selection,
};
#[cfg(test)]
pub(crate) use control::cc_blocks;
pub(crate) use control::{
    aura_prevention_flags, aura_survives_death, break_auras_on_absorbed_hit,
    break_auras_on_aura_landed, break_auras_on_damage, break_auras_on_gameobject_use,
    break_auras_on_item_use, break_auras_on_leaving, break_auras_on_melee_swing,
    break_auras_on_move, break_auras_on_standing, break_auras_on_take_off, break_channel,
    buff_status, cancel_cast_attempt, cannot_react, carries_flag, casting_ms,
    casting_physical_spell, channel_auras, channel_cancelled, channel_spell_ids, control_status,
    effect_is_harmful, expire_cast_attempt, fear_source, feign_timer, feigns_death,
    fleeing_or_confused_by, flees_or_confuses, has_aura, interrupt_cast, interrupt_cast_and_lock,
    interrupt_for_water, interrupt_on_absorbed_hit, interrupt_on_animation,
    interrupt_on_npc_interaction, interrupt_on_script_mount, interrupt_on_sheathing,
    interrupt_on_teleport, interrupt_scripted, is_action_blocked, is_casting_a_spell_movement_ends,
    is_disarmed, is_fleeing_or_confused, is_immune_to_effect, is_immune_to_spell,
    is_movement_blocked, is_non_melee_spell_casting, is_rooted, is_self_movement_suppressed,
    is_stunned, mechanic_resistance_bp, prevents_fleeing, prevents_fleeing_aura,
    prevents_fleeing_effect, pushback_on_damage, record_channel_origin, refuses_helpful_spell,
    release_generic_launch, remove_auras_on_death, remove_feign_death, reveal_on_spell_hit,
    spell_control, spell_is_harmful, successful_feign,
};
pub(crate) use control::{
    blocks_creature_assistance, breaks_on_damage, breaks_on_shapeshift,
    cannot_react_or_lost_control, holds_stun_aura, is_taunt_aura, reveal_flag_user,
};
pub(crate) use control::{game_channel_delay, game_triggered_channel};
pub(crate) use control::{hidden_by_auras, hidden_without_detection};
pub use control::{BuffStatus, BuffUnavailableReason, ControlReadError, UnitControl};
pub(crate) use dispel::{check_dispel_target, dispel_target};
pub(crate) use effects::{
    absorb_incoming, arm_spell_retaliation, recompute_sheet, recompute_sheet_once, recompute_vitals,
};
#[cfg(test)]
pub(crate) use formulas::absorb_draw;
pub(crate) use formulas::{
    add_flat_pool_bonus, apply_damage_pct, apply_signed_spell_mod, apply_spell_crit,
    apply_spell_mod, cost_gate_blocks, cost_refusal_reason, damaged_value, drain_shields,
    effect_amount, energized_value, healed_value, level_gate_blocks, rederive_pool, school_index,
    DISPEL_MAGIC, DISPEL_POISON,
};
#[cfg(feature = "debug_reducers")]
pub(crate) use power::spell_crit_bp;
pub(crate) use power::{healing_power, seal_amount_and_spell, spell_crit_chance, spell_power};
pub(crate) use resist::{apply_resistance, armor_against, resist_magic_damage};
#[cfg(feature = "debug_reducers")]
pub(crate) use rolls::magic_miss_bp;
pub(crate) use rolls::{can_crit, has_crit_effect, integer_roll};
pub(crate) use scheduler::is_due_for_expiry;
pub(crate) use scheduler::{
    apply_cast_spell_at, aura_pass, do_cancel_aura, do_cancel_cast, do_cast_spell,
    do_resurrect_response, fire_pending_cast, interrupt_non_melee_spells,
};
pub use scheduler::{fire_spell_impact, tick_auras, tick_ground_areas};
pub(crate) use school_immunity::{
    aura_refuses_damage, damage_school_mask, immune_to_school, isolated, school_refuses_spell,
    spell_school_mask, template_immune_to_school, totally_immune, SCHOOL_MASK_PHYSICAL,
};
pub(crate) use self_resurrect::{
    clear_resurrect_request_and_option, do_self_resurrect, record_self_resurrect_option,
};
pub(crate) use spell_modifier::{
    crit_chance_under, critical_damage, critical_damage_under, modified_crit_chance,
    modified_threat, power_cost_fields, rolls_modified_crit, spell_cost, spell_mod,
    spell_modified_value, weapon_reads_crit, ModifiedCast, ModifierCharges,
};
pub(crate) use spellbook::{
    active_spells, apply_known_passives, first_rank, forget_spell, knows_active_spell, knows_spell,
    learn_from_effect, learn_spell, learn_spell_with_dependents, strip_spell_auras,
    upgrade_action_buttons,
};

pub(crate) use tables::{
    auras_on, break_stealth, is_stealthed, shed_auras, AuraProjections, FormRefusal,
    FormRequirement, ShapeshiftState,
};
pub use tables::{
    CAST_FAIL_INTERRUPTED, CAST_FAIL_NO_POWER, CAST_MISS_BLOCK, CAST_MISS_DODGE, CAST_MISS_EVADE,
    CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2, CAST_MISS_MISS, CAST_MISS_NONE, CAST_MISS_PARRY,
    CAST_MISS_REFLECT, CAST_MISS_RESIST,
};

#[cfg(feature = "conformance_test_fixture")]
pub(crate) use lyracore_shared::spell::taxonomy::CAST_FLAG_DISCOUNT_POWER_ON_MISS;
#[cfg(test)]
pub(crate) use lyracore_shared::spell::taxonomy::T_SCRIPTED;
pub(crate) use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_CONTROL, A_DISARM, A_FLAG, A_IMMUNITY, A_MOD_COMBAT, A_MOD_RESISTANCE, A_MOD_SPEED,
    A_MOD_STAT, A_MOD_STAT_PCT, A_MOUNTED, A_PERIODIC_DAMAGE, A_PERIODIC_ENERGIZE, A_PERIODIC_HEAL,
    A_PERIODIC_SELF_TRIGGER, A_PERIODIC_TRIGGER, A_PROC_DAMAGE, A_PROC_TRIGGER, A_SEAL,
    A_SELF_RESURRECT, A_STEALTH, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_BINARY, CAST_FLAG_CANNOT_CRIT,
    CAST_FLAG_CHANNELED, CAST_FLAG_COMBO_FINISHER, CAST_FLAG_IGNORE_RESISTANCES,
    CAST_FLAG_INCAP_OPENER, CAST_FLAG_LEVEL_SKILL, CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER,
    CAST_FLAG_REQ_OVERPOWER, CAST_FLAG_REQ_REVENGE, CAST_FLAG_REQ_STEALTH, CAST_FLAG_STEALTH_SAFE,
    CAST_FLAG_WEAPON_PROCS, COMBAT_ATTACK_POWER, COMBAT_BLOCK, COMBAT_CRIT, COMBAT_DEFENSE,
    COMBAT_DMG_DONE, COMBAT_DODGE, COMBAT_HIT, COMBAT_PARRY, COMBAT_THREAT, CRITTER_TYPE,
    E_ADD_COMBO, E_BLINK, E_CHARGE, E_CONVERT_RESOURCE, E_CREATE_ITEM, E_DAMAGE, E_DISMOUNT,
    E_DISTRACT, E_DUEL, E_ENCHANT_ITEM_TEMPORARY, E_ENERGIZE, E_FEED_PET, E_FINISHER_DAMAGE,
    E_HEAL, E_HEAL_MAX_HEALTH, E_INTERRUPT, E_JUDGEMENT, E_LEARN_SPELL, E_NEXT_SWING, E_PICKPOCKET,
    E_POWER_BURN, E_RECALL_HOME, E_RESURRECT, E_SCRIPTED, E_SELF_RESURRECT, E_SUMMON_GUARDIANS,
    E_SUMMON_HOSTILE, E_SUMMON_OBJECT, E_SUMMON_PET, E_SUMMON_PLAYER, E_TAME_CREATURE, E_TAUNT,
    E_TRIGGER, E_WEAPON_STRIKE, HUMANOID_TYPE, KIND_AURA_BIT, M_FEAR, M_POLY, M_ROOT, M_STUN,
    P_DISPLAY_ID, P_ENTRY, P_GAMEOBJECT_ENTRY, P_MECHANIC, P_PCT_MAX_POWER, P_POWER_TYPE,
    P_SPEED_KIND, RESIST_ARMOR, SPEED_CAST, SPEED_MOUNTED, SPEED_MOVE, SPELLMOD_OP_CASTING_TIME,
    SPELLMOD_OP_DAMAGE, SPELL_ATTR_PASSIVE, SPELL_ATTR_USES_RANGED_SLOT, STAT_AGI, STAT_STR,
    T_AREA_ALLY, T_AREA_ENEMY, T_AREA_NOT_HOSTILE, T_CASTER_PET, T_CHAIN_ALLY, T_CHAIN_ENEMY,
    T_GROUND_AREA, T_GROUND_AREA_AT_CASTER, T_GROUND_AREA_AT_TARGET_POSITION, T_PARTY_AREA,
    T_RAID_AREA, T_SELF, T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY, T_TARGET_GROUP_CLASS,
    T_TARGET_SUBGROUP,
};
pub(crate) use tables::{
    backfill_dbc_form_sets, delete_form_set, shed_auras_before_projection, write_dbc_form_set,
};
pub(crate) use tables::{SpellCastEventKind, StrikeSwingReport};
pub(crate) use taxonomy::DISARM_SWING_RETAINED_PCT;

pub(crate) use charm::{sweep_delete_game_charm, sweep_transfer_game_charm};
pub(crate) use delayed_script::{
    sweep_delete_game_delayed_spell_action, sweep_transfer_game_delayed_spell_action,
};
pub(crate) use knock_back::{
    sweep_delete_game_knock_back_flight, sweep_transfer_game_knock_back_flight,
};
pub(crate) use tables::{
    sweep_delete_game_aura, sweep_delete_game_global_cooldown, sweep_delete_game_resurrect_request,
    sweep_delete_game_school_lockout, sweep_delete_game_spell_cd, sweep_transfer_game_aura,
    sweep_transfer_game_global_cooldown, sweep_transfer_game_resurrect_request,
    sweep_transfer_game_school_lockout, sweep_transfer_game_spell_cd,
};

pub(crate) use spellbook::{sweep_delete_game_player_spell, sweep_transfer_game_player_spell};
