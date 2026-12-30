//! The creatures, objects and places with a script of their own. A script keeps what it waits for in
//! tables, which are empty nearly always.

use spacetimedb::{ReducerContext, Table};

use super::TickScope;

/// Runs each script that has a row in one of its tables. The list must name every table from which
/// the script can start.
macro_rules! scripts {
    ($ctx:expr, $scope:expr; $($($module:ident)::+: $run:ident [$($table:ident),+];)+) => {$({
        use $($module)::+::{$($table as _),+};
        let run = || $($module)::+::$run($ctx, $scope);
        if $($ctx.db.$table().count() > 0)||+ {
            run();
        } else {
            crate::creatures::herd::check_skipped(stringify!($($module)::+), run);
        }
    })+};
}

/// The order is part of the rules: a script can change what a later one reads.
pub(super) fn run(ctx: &ReducerContext, scope: &TickScope, proximity: bool) {
    scripts! { ctx, scope;
        crate::instance::molten_core::ragnaros: update [game_ragnaros_phase];
        crate::creatures::demetria: update [game_demetria];
    }
    crate::creatures::nightmare::update_fogs(ctx, scope);
    if proximity {
        crate::creatures::eventai::saurfang::update(ctx, scope);
        crate::creatures::andorhal::update(ctx, scope);
        crate::quest::named::fallen_sky_lords(ctx, scope);
    }
    scripts! { ctx, scope;
        crate::creatures::darkshore_follow: update [game_darkshore_follow];
        crate::creatures::darters: update [game_darter];
        crate::creatures::kernobee: update [game_kernobee];
        crate::creatures::obsidion: update [game_obsidion_event];
        crate::creatures::piznik: update [game_piznik_defense];
        crate::creatures::onyxia: update [game_onyxia];
        crate::creatures::viscidus: update [game_viscidus];
        crate::creatures::ruins: update [game_ruins_callback];
        crate::creatures::ouro: update [game_ouro_mound, game_ouro];
        crate::creatures::alterac_command: update [game_alterac_command];
        crate::creatures::alterac_troops: update [game_alterac_troops];
        crate::creatures::death_talon: update [game_death_talon];
        crate::creatures::naxx_hazards: update [game_naxx_hazard];
    }
    crate::encounter::dungeons::stratholme::check_ambush(ctx, scope);
    crate::creatures::guardian_scripts::cannons(ctx, scope);
    scripts! { ctx, scope;
        crate::creatures::blackwing: update [game_blackwing_victor, game_blackwing_wave, game_blackwing_technician];
        crate::creatures::brood_afflictions: update [game_corrupted_totem, game_brood_afflictions];
        crate::creatures::nefarian: update [game_nefarian_call];
        crate::creatures::doan: update [game_doan];
        crate::creatures::vekniss: update [game_vekniss];
        crate::creatures::aq_actors: update [game_aq_actor];
        crate::creatures::u2_e: update [game_creature_reaction];
        crate::creatures::scarlet_trainees: update [game_scarlet_trainee];
        crate::creatures::willey: update [game_willey];
    }
    crate::encounter::foulweald::update(ctx, scope);
    scripts! { ctx, scope;
        crate::creatures::silithus: update [game_romankhan_hits, game_saurfang_march, game_silithus_scene];
        crate::encounter::krug: update [game_krug];
        crate::encounter::sylvanas: update [game_sylvanas];
        crate::creatures::maleki: update [game_maleki];
        crate::creatures::bat_rider: update [game_bat_rider];
        crate::creatures::smite: update [game_smite];
        crate::creatures::dathrohan: update [game_dathrohan];
        crate::creatures::windsor: update [game_windsor];
        crate::creatures::simone: update [game_simone_demon, game_simone_reveal];
        crate::creatures::affray: update [game_affray];
        crate::creatures::artorius: update [game_artorius_reveal];
        crate::creatures::solenor: update [game_solenor];
        crate::creatures::cleaner: update [game_cleaner];
        crate::creatures::spirit_shade: update [game_spirit_shade];
        crate::creatures::battle_standards: update [game_pending_battle_standard];
        crate::creatures::clockwork: update [game_clockwork];
        crate::creatures::dark_touched: update [game_dark_touched];
        crate::creatures::maws: update [game_maws];
        crate::creatures::minion_casts: update [game_minion_casts];
        crate::creatures::training_dummy: update [game_training_dummy];
        crate::creatures::plugger: update [game_plugger];
        crate::creatures::wyrmthalak: update [game_wyrmthalak];
        crate::creatures::magrami: update [game_ghost_magnet];
        crate::creatures::shahram: update [game_shahram];
        crate::creatures::triage: update [game_triage];
        crate::creatures::havenfire: update [game_havenfire];
        crate::creatures::wing_buffet: update [game_wing_buffet];
        crate::creatures::regional_ai: update [game_regional_ai];
        crate::creatures::redpath: update [game_redpath_reunion];
        crate::creatures::renataki: update [game_renataki];
        crate::creatures::stratholme_named::anastari: update [game_anastari];
        crate::creatures::mandokir: update [game_mandokir, game_chained_spirit];
        crate::creatures::arlokk: update [game_arlokk, game_zulian_prowler];
        crate::creatures::venoxis: update [game_venoxis];
        crate::creatures::unbagwa: update [game_unbagwa_event];
        crate::creatures::quest_releases: update [game_quest_release];
        crate::creatures::u2_d: update [game_alzzin_patrol, game_salve_cure];
        crate::creatures::faulk: update [game_faulk];
        crate::creatures::vaelastrasz: update [game_vaelastrasz];
        super::critter: update [game_critter_escape];
        crate::creatures::totem: update [game_active_totem];
        crate::encounter::dungeons::blackrock_spire::stadium: update [game_stadium];
        crate::areatrigger::named::timed: update_murlocs [game_murloc_wave];
        crate::encounter::dungeons::temple: update [game_cthun_whispers, game_cthun_exit, game_temple_fight];
    }
    crate::encounter::dungeons::zulgurub::creatures::update(ctx, scope);
}
