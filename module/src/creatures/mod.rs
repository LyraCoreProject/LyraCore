pub(crate) mod affray;
mod ahnqiraj;
mod ai;
mod ame;
pub(crate) mod andorhal;
pub(crate) mod anubisath;
pub(crate) mod aq_actors;
mod arathi_escorts;
pub(crate) mod argelmach;
pub(crate) mod artorius;
pub(crate) mod ashenvale_escorts;
pub(crate) mod assistance;
mod barrens_escorts;
mod bat_rider;
pub(crate) mod blackwing;
pub(crate) mod breen;
pub(crate) mod brood_afflictions;
pub(crate) mod catalogue;
pub(crate) mod current_summon;
pub(crate) mod cycle;
pub(crate) mod daphne;
pub(crate) mod darkshore_follow;
mod darters;
mod dathrohan;
mod demetria;
pub(crate) mod didier;
pub(crate) mod distraction;
pub(crate) mod doan;
mod doomgrip;
mod erland;
pub(crate) mod event_data;
pub(crate) mod eventai;
mod fairbanks;
pub(crate) mod felwood;
pub(crate) mod festival;
pub(crate) mod gizelton;
pub(crate) mod grark;
mod guard_posts;
pub(crate) mod guardian;
mod guardian_scripts;
mod habitat;
pub(crate) mod herd;
mod hostile_summon;
pub(crate) mod hunter_pet;
pub(crate) mod hunter_pet_aura;
pub(crate) mod ignatz;
pub(crate) mod jail_break;
pub(crate) mod kernobee;
mod kwee;
pub(crate) mod leg;
pub(crate) mod linking;
mod maleki;
pub(crate) mod malfurion;
pub(crate) mod mandokir;
mod melizza;
pub(crate) mod mini_pet;
pub(crate) mod miran;
pub(crate) mod nefarian;
mod nightmare;
pub(crate) mod obsidion;
pub(crate) mod omarion;
pub(crate) mod onyxia;
pub(crate) mod ouro;
pub(crate) mod patrol;
pub(crate) mod patrol_sleep;
pub(crate) mod pet;
pub(crate) mod pet_care;
pub(crate) mod pet_power;
mod pet_progression;
pub(crate) mod pet_spell;
mod pet_stats;
pub(crate) mod pet_training;
pub(crate) mod piznik;
pub(crate) mod plains_vision;
pub(crate) mod plucky;
pub(crate) mod population;
pub(crate) mod presentation;
pub(crate) mod quest_escorts;
mod quest_releases;
pub(crate) mod redpath;
pub(crate) mod regional_ai;
pub(crate) mod remtravel;
pub(crate) mod remulos;
pub(crate) mod renataki;
pub(crate) mod rest;
mod rinji;
pub(crate) mod ruins;
mod sarilus;
pub(crate) mod scarlet_trainees;
pub(crate) mod screecher_spirit;
mod scripted_text;
pub(crate) mod smite;
pub(crate) mod spawn;
pub(crate) mod spell_list;
pub(crate) mod stable;
pub(crate) mod stitches;
pub(crate) mod stormwind_duels;
pub(crate) mod students;
pub(crate) mod tapoke;
pub(crate) mod target_dummy;
mod thousand_needles;
pub(crate) mod twilight;
pub(crate) mod twins;
mod u2_b;
mod u2_c;
pub(crate) mod u2_e;
pub(crate) mod unbagwa;
mod venture_co;
pub(crate) mod volcor;
mod willey;
pub(crate) mod windsor;
mod wing_buffet;

pub(crate) mod alterac_command;
pub(crate) mod alterac_troops;
mod arlokk;
mod battle_standards;
mod cauldron;
pub(crate) mod chicken;
mod cleaner;
mod clockwork;
mod dark_touched;
pub(crate) mod death_talon;
mod dire_maul_brute;
pub(crate) mod dire_maul_reactions;
mod faulk;
pub(crate) mod gothik_adds;
pub(crate) mod jeevee;
pub(crate) mod magrami;
pub(crate) mod maws;
pub(crate) mod minion_casts;
pub(crate) mod naxx_hazards;
mod plugger;
pub(crate) mod riggle;
pub(crate) mod silithus;
pub(crate) mod silithus_summons;
pub(crate) mod training_dummy;

pub(crate) mod havenfire;
mod shahram;
pub(crate) mod simone;
mod solenor;
pub(crate) mod spirit_shade;
pub(crate) mod stratholme_named;
pub(crate) mod terenthis;
pub(crate) mod tervosh;
pub(crate) mod tick;
mod torek;
mod totem;
pub(crate) mod triage;
pub(crate) mod u2_d;
mod vaelastrasz;
pub(crate) mod vekniss;
mod venoxis;
pub(crate) mod viscidus;
mod wyrmthalak;

pub(crate) use ai::{
    aggro_radius, combat_active_radius, rout_close_ms, rout_window_open, spline_t,
    wounded_slow_factor, ROUT_SPENT_MS,
};
pub(crate) use ashenvale_escorts::feero_attacked;
pub(crate) use assistance::{
    call_assistance, call_for_help, sweep_delete_game_creature_assistance_call,
    sweep_transfer_game_creature_assistance_call,
};
pub(crate) use eventai::{
    begin_death_dispatch, cancel_relay_arrivals, cancel_relay_runs_for_instance,
    cancel_relay_runs_for_source, creature_ai_on_aggro, creature_ai_on_creature_death,
    creature_ai_on_creature_spawn, creature_ai_on_unit_death, current_definition_revision,
    drop_summon_expiry, eventai_arrived_home, eventai_on_evade, eventai_on_left_combat,
    eventai_on_reached_home, eventai_on_receive_emote, eventai_on_spell_hit, finish_death_dispatch,
    place_temporary_summon, react_state, reset_creature_lifecycle, reset_engagement,
    seed_on_aggro_fixtures, start_script, CreatureInstruction, CreatureReactState, SummonLocation,
};
#[cfg(feature = "debug_reducers")]
pub(crate) use eventai::{
    run_relay_arrival, stage_script_failure_policies_for_debug, start_imported_relay,
};
pub(crate) use havenfire::{sweep_delete_game_havenfire, sweep_transfer_game_havenfire};
pub(crate) use simone::{precious_aggro, precious_damaged};
pub(crate) use solenor::doom_damaged;
pub(crate) use spell_list::melee_enabled;
pub(crate) use tick::cadence::{
    sense_period_secs_for_interval, tick_secs_for_interval, IdleBeat, TickCadence, TickScope,
    TickSlice, GLOBAL_TICK_INSTANCE, MOVE_TICK_MICROS, SLICED_TICK_MICROS,
};
#[cfg(test)]
pub(crate) use tick::cadence::{MOVE_TICK_SECS, SENSE_EVERY_N_TICKS};

#[cfg(feature = "debug_reducers")]
pub(crate) use eventai::{
    mark_summon_origin_for_debug, remove_guardians, replace_definition_for_debug,
    replace_relay_catalogue_for_debug, replace_relays_for_debug, replace_scripts_for_debug,
    replace_single_relay_for_debug, verify_catalogue_reap_for_debug,
    verify_summon_expiry_boundaries_for_debug,
};
pub(crate) use hostile_summon::{check_hostile_summon, spell_focus_near, summon_hostile};
pub use hunter_pet::PetKind;

pub(crate) use hunter_pet::{
    abandon_pet, call_hunter_pet, check_pet_gates, clear_live_pet_kind, hunter_pet_for_owner,
    live_pet_kind, mark_summoned_pet, publish_hunter_pet_protocol, rename_hunter_pet,
    restore_hunter_pet, revive_hunter_pet, tame_effect, PetRenameRefusal, PetSummonRefusal,
    PET_NAME_INVALID,
};

pub(crate) use pet::{
    apply_pet_command, caster_pet, check_caster_pet, despawn_pets, despawn_pets_on_departure,
    dismiss_live_pet, out_of_range as pet_out_of_range, pet_chase_distance, pet_of,
    rekey_legacy_character_pets, save_pet, summon_pet,
};

#[cfg(test)]
pub(crate) use pet::pet_guid_for;
pub use pet_care::CARE_INTERVAL_MICROS;

pub(crate) use pet_care::{
    apply_item_target_spell, drain_pet_happiness, on_pet_death, scale_hunter_pet_swing,
};

pub(crate) use pet_stats::{
    agility_armor as pet_agility_armor, owner_levelled, pet_sheet, pet_swing_range,
    refold_pools as refold_pet_pools,
};

pub(crate) use pet_progression::{award_hunter_pet_kill_progression, pet_xp_to_next_level};

pub(crate) use rest::keeps_positive_auras_on_evade;
pub use spawn::{MOVEMENT_IDLE, MOVEMENT_RANDOM, MOVEMENT_WAYPOINT};

#[cfg(feature = "debug_reducers")]
pub(crate) use spawn::build_creature_from_template;
pub(crate) use spawn::{
    build_creature_entity, clear_gossip_menu_override, clear_gossip_menu_overrides_for_instance,
    creature_spawn_evidence, current_life_seq, insert_creature_entity, rolled_creature_stats,
    scale_health_for_rank, set_creature_gossip_menu, template_mana,
};

pub(crate) use tick::{
    arm_corpse, corpse_looted, corpse_remaining_ms, despawn_creature_entity, hide_spawn_for_events,
    place_all, remove_corpse, show_spawn_for_events, source_of,
};

pub(crate) use current_summon::{
    sweep_delete_game_current_summon, sweep_transfer_game_current_summon,
};

pub(crate) use hunter_pet::{
    sweep_delete_game_hunter_pet, sweep_delete_game_hunter_pet_protocol,
    sweep_transfer_game_hunter_pet, sweep_transfer_game_hunter_pet_protocol,
};

pub(crate) use hunter_pet_aura::{
    sweep_delete_game_hunter_pet_aura, sweep_transfer_game_hunter_pet_aura,
};

pub(crate) use pet::{
    sweep_delete_game_pet_command, sweep_delete_game_pet_world_guid,
    sweep_transfer_game_pet_command, sweep_transfer_game_pet_world_guid,
};

pub(crate) use pet_spell::{sweep_delete_game_pet_bar, sweep_transfer_game_pet_bar};

pub(crate) use pet_training::{
    owner_aura_changed, sweep_delete_game_pet_state, sweep_transfer_game_pet_state,
};

pub(crate) use stable::{sweep_delete_game_character_stable, sweep_transfer_game_character_stable};

pub(crate) use spawn::cast_condition;
