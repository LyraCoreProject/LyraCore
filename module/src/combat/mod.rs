mod area_target;
mod attack_table;
pub(crate) mod damage;
pub(crate) mod damage_shield;
pub(crate) mod death;
pub(crate) mod energy;
pub(crate) mod engage;
pub(crate) mod regeneration;
pub(crate) use regeneration::{
    activate_character_regeneration, creature_mana_per_regeneration, enter_character_regeneration,
    regenerate_at_once, sweep_delete_game_character_regeneration,
    sweep_transfer_game_character_regeneration,
};
mod folds;
mod inactive_grid;
pub(crate) use inactive_grid::{
    grid_activation_distance, grid_active_at, grid_loaded_at, same_grid,
};
mod leash;
pub(crate) mod queued_strike;
pub(crate) mod reach;
pub(crate) mod swing;
pub(crate) mod swing_clock;
pub(crate) use swing_clock::{sweep_delete_game_swing_clock, sweep_transfer_game_swing_clock};
mod tables;
mod wear;

pub(crate) use attack_table::{
    attack_table_for, roll_attack, sheet_avoidance, target_faces, AttackOutcome, AttackType,
    DeliveredSpell,
};
#[cfg_attr(
    not(any(has_packages, feature = "debug_reducers")),
    allow(unused_imports)
)]
pub(crate) use damage::{apply_hit, final_damage, fold_incoming_damage};
pub(crate) use damage::{
    clear_lethal_damage_floor, clear_stale_lethal_damage_floor, commit_death_prevention,
    damage_result, damage_threshold, deal_damage, deal_environmental_damage, duel_finished_by,
    engage_hit_units, ground_area_enters_combat, immune_to_environmental_damage, is_killing_blow,
    resolve_damage, set_lethal_damage_floor, spell_hit_enters_combat, DamageResult,
    EnvironmentalHit, FrozenDamage, Hit, HitSource,
};
pub(crate) use death::{
    force_creature_death, kill_creature, kill_player, kill_player_by_hit, DRAIN_SOUL_SPELL_ID,
    RESPAWN_MICROS, SOUL_SHARD_ENTRY,
};
pub(crate) use leash::{expired as pursuit_expired, outside_threat_area, pursuit_deadline_ms};
#[cfg(test)]
pub(crate) use tables::PURSUIT_WINDOW_MS;

pub(crate) use area_target::{
    area_may_harm, area_may_help, faction_reaction, flags_allow_harm, flags_allow_help,
    immune_to_area, is_totem, object_may_help, reaction_to, spell_targetable, targetable_by,
    valid_attack_target,
};
pub use engage::AttackStart;
pub(crate) use engage::{
    answer_creature_assistance, answer_creature_help, apply_start_attack,
    apply_start_ranged_attack, arm_creature_engagement, break_own_attacks, disarm_changed,
    disengage, disengage_keeping_tag, engage_passive_creature, enter_combat, enter_combat_with,
    is_engaged, is_hostile_target, may_harm, may_help, refresh_leash, relation, request_attack,
    resume_creature_engagement, start_melee_attack, stop_attack_for, stop_combat_with_pets,
    stop_duel_combat, suspend_hostile_references, sweep_delete_game_combat_check_schedule,
    sweep_transfer_game_combat_check_schedule, validate_attack_target, weapon_changed,
    AttackRefusal, Relation, COMBAT_DROP_MS, SWING_ERROR_BAD_FACING, SWING_ERROR_NONE,
    SWING_ERROR_NOT_IN_RANGE,
};
pub(crate) use folds::defender_block_value;
pub(crate) use folds::{
    arm_react, attack_power_modifiers, attack_time, base_melee_attack_power, block_cast_spell,
    deal_blocked_spell_damage, default_ammo, effective_crit_percent, effective_ranged_crit_percent,
    effective_swing_time, equipped_offhand_weapon_damage, equipped_ranged_weapon, find_ammo,
    login_ranged_time, main_hand_sheet, melee_attack_power, melee_attack_power_multiplier,
    melee_swing_interval, ranged_attack_power_multiplier, ranged_projectile, ranged_swing_interval,
    ranged_values, react_window_active, roll_ranged_swing, roll_swing, seal_holy_on_swing,
    spend_ranged_ammo, swing_range_ctx, visible_ranged_swing_time, visible_swing_times,
    weapon_strike_spell_damage, ReactKind, WeaponStrike,
};

pub(crate) use energy::regenerate_energy;
pub(crate) use wear::wear_for_environmental_damage;

#[cfg(feature = "debug_reducers")]
pub(crate) use swing::offhand_swing_range;
pub(crate) use swing::{
    character_moved, drop_extra_attacks, grant_extra_attacks, has_extra_attacks,
    launch_ranged_strike,
};
pub use swing::{ranged_impact, tick_melee};
pub(crate) use tables::{
    armor_mitigated, base_melee_attack_power_for, is_rage_user, is_translating, is_wand_user,
    natural_swing_range_ap, player_swing_range_ap, rage_from_damage, ranged_sheet_values,
    regen_creature_mana, regen_entity_health, regen_entity_health_in_combat, regen_entity_power,
    scale_swing_for_rank, swing_time_with_auras, total_attack_power, weapon_swing_range_ap,
    CreatureManaRegen, RegenWindow, CLASS_DRUID, CREATURE_MELEE_MAX, CREATURE_MELEE_MIN, CRIT_MULT,
    MELEE_RANGE_SQ, RANGED_INITIAL_SHOT_MS, RANGED_RANGE_SQ,
};
#[cfg(feature = "debug_reducers")]
pub(crate) use tables::{regen_health_in_combat, swing_profile};

pub use tables::DEFAULT_ATTACK_TIME_MS;
