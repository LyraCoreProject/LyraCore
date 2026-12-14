//! Script bindings used by the importer compatibility report and gameplay callbacks.
// Each ported instance script owns the callbacks for its source map.
// Rows written before script names were imported retain the legacy dispatch.
pub fn bound(map: u32, name: &str) -> bool {
    let expected = match map {
        33 => "instance_shadowfang_keep",
        36 => "instance_deadmines",
        43 => "instance_wailing_caverns",
        47 => "instance_razorfen_kraul",
        48 => "instance_blackfathom_deeps",
        70 => "instance_uldaman",
        90 => "instance_gnomeregan",
        109 => "instance_sunken_temple",
        129 => "instance_razorfen_downs",
        189 => "instance_scarlet_monastery",
        209 => "instance_zulfarrak",
        229 => "instance_blackrock_spire",
        230 => "instance_blackrock_depths",
        249 => "instance_onyxia_lair",
        289 => "instance_scholomance",
        309 => "instance_zulgurub",
        329 => "instance_stratholme",
        349 => "instance_maraudon",
        409 => "instance_molten_core",
        429 => "instance_dire_maul",
        469 => "instance_blackwing_lair",
        509 => "instance_ruins_of_ahnqiraj",
        531 => "instance_temple_of_ahnqiraj",
        533 => "instance_naxxramas",
        _ => return name.is_empty() || name == "<legacy>",
    };
    name == "<legacy>" || name == expected
}

/// A shared script may select different actions by volume. Zero has no handler.
pub fn trigger_handler(name: &str, id: u32) -> u32 {
    match name {
        "<legacy>" => id,
        "at_antusul" => 1447,
        "at_blackrock_spire" if matches!(id, 2026 | 2046) => id,
        "at_cathedral_entrance" => 4089,
        "at_childrens_week_spot" if matches!(id, 3546..=3550 | 3552) => id,
        "at_dmf_chest_dm" => 3746,
        "at_dmf_chest_wc" => 3766,
        "at_enter_vael_room" => 3626,
        "at_huldar_miran" => 171,
        "at_irontree_wood" => 3587,
        "at_murloc_camp" => 1966,
        "at_naxxramas" if matches!(id, 4112 | 4113 | 4115 | 4117 | 4156) => id,
        "at_orb_of_command" => 3847,
        "at_ravenholdt" => 3066,
        "at_ring_of_law" => 1526,
        "at_scent_larkorwi" => 1726,
        "at_sentry_point" => 1667,
        "at_shade_of_eranikus" => 4016,
        "at_shadowforge_bridge" => 1786,
        "at_stormwind_gates" => 2786,
        "at_temple_ahnqiraj" if matches!(id, 4033 | 4034 | 4036 | 4047 | 4052) => id,
        "at_twiggy_flathead" => 522,
        "at_twilight_grove" => 4017,
        "at_ubrs_the_beast" => 2066,
        "at_zumrah" => 962,
        _ => 0,
    }
}
