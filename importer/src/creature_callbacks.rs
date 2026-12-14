//! Template bindings for callbacks dispatched outside the combat rotation.
//! Each group names its Module handlers. A binding records dispatch only.
//! Missing mechanics remain separate conformance gaps.

#[path = "av_callbacks.rs"]
mod av_callbacks;

pub(super) fn handles(entry: u64, script: &str) -> bool {
    let Ok(entry) = u32::try_from(entry) else {
        return false;
    };
    if av_callbacks::handles(entry, script) {
        return true;
    }
    if script == "npc_AQwar_collector" {
        return lyracore_shared::gossip::collector(entry).is_some();
    }
    let expected = match entry {
        // Native gossip, ordinary melee, Blackwing orb control and festival exclusions.
        13856 | 13857 => "npc_res_fixes",
        14022..=14025 => "npc_corrupted_whelp",
        14453 => "trigger_orb_of_command",
        15140 => "npc_pats_firework_guy",
        15183 => "npc_Geologist_Larksbane",
        15381 => "npc_anachronos_the_ancient",
        15740..=15742 => "npc_colossus",
        // battleground::battle::guide_gone and spirit_guide
        13116 | 13117 => "npc_spirit_guide",
        // spell::charm::possessed::create (spells 126 and 11403)
        4277 | 7863 => "npc_summon_possessed",
        // encounter::dungeons::naxxramas::gothik::anchor_hit
        16137 => "spell_anchor",
        // arathi_escorts, tervosh, u2_e::follow, venture_co, screecher_spirit and windsor
        2713 => "npc_kinelory",
        4967 => "npc_archmage_tervosh",
        5955 => "npc_tooga",
        7774 => "npc_shay_leafrunner",
        7288 | 7307 | 7308 | 7310 => "npc_mission_possible_but_not_probable",
        8612 => "npc_screecher_spirit",
        12580 => "npc_reginald_windsor",
        17804 => "npc_squire_rowe",
        // quest::accept and havenfire, didier, kwee, u2_e::peon, encounter::{foulweald, krug, sylvanas}
        14484 | 14485 => "npc_eris_havenfire_peasant",
        14494 => "npc_eris_havenfire",
        16226 => "npc_guard_didier",
        16232 => "npc_caravan_mule",
        16075 => "npc_kwee_peddlefeet",
        10556 => "LazyPeons",
        12921 => "npc_enraged_foulweald",
        15612 => "npc_Krug_SkullSplit",
        10181 => "npc_lady_sylvanas_windrunner",
        // eventai::spell_hit, guardian_scripts::cannons, scripted_text, clockwork
        5925 => "TotemGlebe",
        10980 => "npc_umi_yeti",
        11263 => "npc_spectral_projection",
        14529 | 14534 => "npc_klinfran",
        11199 => "npc_cannonball_runner",
        7168 => "npc_polly",
        15047 => "npc_jinxed_voodoo_pile",
        15073 => "npc_pats_hellfire_guy",
        15328 => "npc_steam_tonk",
        15368 => "npc_tonk_mine",
        // artorius and simone reveal and transformation callbacks
        14531 | 14535 => "npc_artorius",
        14536 => "npc_solenor",
        14527 => "npc_simone_the_inconspicuous",
        14533 => "npc_simone_seductress",
        14538 => "npc_precious_the_devourer",
        // festival::on_spawn and festival::spell_hit
        15872..=15877 | 15879..=15890 | 15911..=15916 | 15918 => "npc_pats_firework_guy",
        15467 => "boss_omen",
        // eventai::saurfang, u2_e::finster
        15634 => "npc_priestess",
        15853 => "npc_orgrimmar_infantry",
        15855 => "npc_orgrimmar_rifleman",
        15861 => "npc_ironforge_infantry",
        15878 => "npc_aqwar_ch_attack",
        14720 => "npc_aqwar_saurfang",
        // eventai::scourge, camp_events, spell_hit and native::gossip::emissary
        16136 | 16172 => "scourge_invasion_necrotic_shard",
        16143 | 16383 => "scourge_invasion_minion",
        16230 => "scourge_invasion_cultist_engineer",
        16306 | 16336 | 16338 => "scourge_invasion_minion_spawner",
        16382 | 16394 => "npc_pallid_horror",
        16386 => "scourge_invasion_necropolis_relay",
        16398 => "scourge_invasion_necropolis_proxy",
        16401 => "scourge_invasion_necropolis",
        16421 => "scourge_invasion_necropolis_health",
        16285 | 16359 => "npc_argent_emissary",
        // u2_e::spawned, spell_hit and damage_taken
        3640 | 5776..=5778 => "npc_evolving_ectoplasm",
        14761 => "npc_creeping_doom",
        // razorfen, gopher, scarlet_trainees, doan and uldaman::created
        4508 => "npc_willix_the_importer",
        4781 => "npc_snufflenose_gopher",
        8516 => "npc_belnistrasz",
        3975 => "boss_herod",
        6575 => "mob_scarlet_trainee",
        6487 => "boss_arcanist_doan",
        7076 | 7077 | 7309 => "mob_archaedas_minions",
        11073 => "mob_annora",
        // jail_break, blackrock_depths::{arena, bar}, blackrock_spire::urok
        9022 => "npc_dughal_stormwing",
        9023 => "npc_marshal_windsor",
        9679 => "npc_tobias_seecher",
        9682 => "npc_marshal_reginald_windsor",
        10096 => "npc_grimstone",
        9500 => "npc_mistress_nagmara",
        9503 => "npc_rocknot",
        10601 => "npc_urok_enforcer",
        10602 => "npc_urok_ogre_magus",
        // stratholme::residents, stratholme_named::anastari, maleki, dathrohan and scholomance
        10415 => "mobs_cristal_zuggurat",
        11122 => "mob_restless_soul",
        11136 => "mob_freed_soul",
        10436 => "boss_baroness_anastari",
        10438 => "boss_maleki_the_pallid",
        10812 => "boss_dathrohan_balnazzar",
        10480 => "npc_unstable_corpse",
        10481 => "npc_reanimated_corpse",
        // dire_maul_reactions and dire_maul::tribute
        14338 => "npc_knot_thimblejack",
        14353 => "npc_mizzle_the_crafty",
        // onyxia, molten_core::ragnaros, blackwing, nefarian, wing_buffet, vaelastrasz, brood_afflictions
        10184 => "boss_onyxia",
        11262 => "npc_onyxian_whelp",
        11502 => "boss_ragnaros",
        12018 => "boss_majordomo",
        10162 => "boss_victor_nefarius",
        11583 => "boss_nefarian",
        13996 => "npc_blackwing_technician",
        12435 => "boss_razorgore",
        12017 => "boss_broodlord",
        11983 => "boss_firemaw",
        11981 => "boss_flamegor",
        14601 => "boss_ebonroc",
        13020 => "boss_vaelastrasz",
        14020 => "boss_chromaggus",
        14662..=14664 | 14666 => "npc_corrupted_totem",
        // zulgurub::{creatures, jeklik}, venoxis, arlokk, mandokir, renataki
        // doctor_died summons the Voodoo Spirit. The doctor's combat casts
        // remain a separate gap.
        11831 => "npc_hakkari_doctor",
        14510 => "boss_marli",
        15009 => "npc_esprit_vaudou",
        15112 => "mob_brain_wash",
        14517 => "boss_jeklik",
        14965 => "mob_batrider",
        14507 => "boss_venoxis",
        14515 => "boss_arlokk",
        15101 => "mob_prowler",
        11382 => "boss_mandokir",
        14988 => "mob_ohgan",
        15117 => "mob_chained_spirit",
        15084 => "boss_renataki",
        // temple, aq_actors, anubisath, ahnqiraj, ruins, ouro, viscidus, maws
        15263 => "boss_skeram",
        15589 => "boss_eye_of_cthun",
        15727 => "boss_cthun",
        15962 => "creature_vekniss_hatchling",
        15769 => "npc_resonating_Crystal",
        15544 => "boss_vem",
        15726 => "mob_eye_tentacle",
        15334 => "mob_giant_eye_tentacle",
        15802 => "mob_giant_flesh_tentacle",
        15355 => "mob_anubisath_guardian",
        15264 => "mob_anubisath_sentinel",
        15428 => "mob_tornado_ossirian",
        15333 => "mob_silicate_feeder",
        15370 => "boss_buru",
        15514 => "mob_buru_egg",
        15555 => "mob_zara_larva",
        15517 => "boss_ouro",
        15712 => "npc_dirt_mound",
        15957 => "npc_ouro_spawner",
        15718 => "npc_ouro_scarab",
        15299 => "boss_viscidus",
        15667 => "mob_viscidus_glob",
        15922 => "mob_viscidus_trigger",
        15571 => "mob_maws",
        // u2_e::{naxx, web, widow, noth, marks}, naxx_hazards and eventai::edges
        15928 => "boss_thaddius",
        15929 => "boss_stalagg",
        16218 => "npc_tesla_coil",
        16061 => "boss_razuvious",
        16803 => "deathknight_understudy_ai",
        15952 => "boss_maexxna",
        16486 => "mob_webwrap",
        15953 => "boss_faerlina",
        15954 => "boss_noth",
        16062 | 16775 => "boss_highlord_mograine",
        16063 | 16777 => "boss_sir_zeliek",
        16064 | 16778 => "boss_thane_korthazz",
        16065 | 16776 => "boss_lady_blaumeux",
        16129 => "mob_shadow_fissure",
        16011 => "boss_loatheb",
        16243 | 16783..=16785 => "naxxramas_plague_slime_ai",
        16360 => "mob_zombie_chow",
        16400 => "toxic_tunnel_ai",
        16056 => "mob_diseased_maggot",
        16057 => "mob_rotting_maggot",
        16441 => "mob_guardian_icecrownAI",
        // encounter::dungeons::naxxramas and its encounter modules
        15936 => "boss_heigan",
        16427 => "soldier_frozen_wastes_ai",
        16429 => "soul_weaver_ai",
        15989 => "boss_sapphiron",
        16474 => "npc_sapphiron_blizzard",
        15990 => "boss_kelthuzad",
        16060 => "boss_gothik",
        16028 => "boss_patchwerk",
        _ => {
            let scripts = lyracore_shared::creature_scripts::COMBAT_SCRIPTS;
            let Ok(index) = scripts.binary_search_by_key(&entry, |&(id, _)| id) else {
                return false;
            };
            scripts[index].1
        }
    };
    expected == script
}

#[test]
fn only_exact_scene_and_service_bindings_are_handled() {
    for (entry, script) in [
        (13856, "npc_res_fixes"),
        (13857, "npc_res_fixes"),
        (14022, "npc_corrupted_whelp"),
        (14025, "npc_corrupted_whelp"),
        (14453, "trigger_orb_of_command"),
        (15140, "npc_pats_firework_guy"),
        (15183, "npc_Geologist_Larksbane"),
        (15381, "npc_anachronos_the_ancient"),
        (15740, "npc_colossus"),
        (15742, "npc_colossus"),
    ] {
        assert!(handles(entry, script));
        assert!(!handles(entry, "npc_other"));
        assert!(!handles(0, script));
    }
}
