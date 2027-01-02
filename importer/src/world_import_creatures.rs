use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lyracore_shared::constants::{
    creature_extra, creature_immunity, creature_spawn_flags, creature_traits,
};

use super::*;
use crate::world_source::Row;

#[path = "creature_callbacks.rs"]
mod creature_callbacks;

type Findings = BTreeMap<&'static str, BTreeSet<String>>;

fn finding(findings: &mut Findings, code: &'static str, key: impl ToString) {
    findings.entry(code).or_default().insert(key.to_string());
}

/// One `creature_classlevelstats` row: the base stats of a unit class at one level.
struct ClassLevelStats {
    health: f32,
    melee_damage: f32,
    armor: f32,
    mana: f32,
    intellect: f32,
    spirit: f32,
    agility: f32,
    base_health: f32,
    base_mana: f32,
    strength: f32,
    attack_power: f32,
    ranged_attack_power: f32,
    stamina: f32,
}

impl ClassLevelStats {
    // vmangos `LoadCreatureClassLevelStats` takes a negative mana as positive and raises an
    // intellect or spirit below 1 to 1.
    fn read(base: &Row) -> Result<Self> {
        // A source without attack power keeps the legacy percent-only damage calculation.
        let positive_stat = |column: &str| -> Result<f32> {
            if base.has_column(column) {
                Ok(base.number::<f32>(column)?.max(1.0))
            } else {
                Ok(0.0)
            }
        };
        Ok(Self {
            stamina: positive_stat("stamina")?,
            strength: positive_stat("strength")?,
            attack_power: positive_stat("attack_power")?,
            ranged_attack_power: positive_stat("ranged_attack_power")?,
            health: base.number("health")?,
            melee_damage: base.number("melee_damage")?,
            armor: base.number("armor")?,
            mana: base.number::<f32>("mana")?.abs(),
            intellect: base.number::<f32>("intellect")?.max(1.0),
            spirit: base.number::<f32>("spirit")?.max(1.0),
            agility: base.number::<f32>("agility")?.max(1.0),
            // Older World Sources have only the unscaled class pools.
            base_health: base
                .number::<f32>(if base.has_column("base_health") {
                    "base_health"
                } else {
                    "health"
                })?
                .max(1.0),
            base_mana: base
                .number::<f32>(if base.has_column("base_mana") {
                    "base_mana"
                } else {
                    "mana"
                })?
                .abs(),
        })
    }
}

/// A template's stats at one level, as `game_creature_level_stats` holds them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LevelStats {
    health: u32,
    damage_min: u32,
    damage_max: u32,
    armor: u32,
    mana: u32,
    intellect: u32,
    spirit: u32,
    agility: u32,
    base_health: u32,
    base_mana: u32,
    strength: u32,
    attack_power: u32,
    ranged_attack_power: u32,
    stamina: u32,
}

fn derived_stats(template: &Row, base: &Row) -> Result<LevelStats> {
    scaled_stats(template, &ClassLevelStats::read(base)?)
}

fn scaled_stats(template: &Row, base: &ClassLevelStats) -> Result<LevelStats> {
    let health_multiplier: f32 = template.number("health_multiplier")?;
    let damage_multiplier: f32 = template.number("damage_multiplier")?;
    let armor_multiplier: f32 = template.number("armor_multiplier")?;
    let mana_multiplier: f32 = template.number("mana_multiplier")?;
    let variance: f32 = template.number("damage_variance")?;
    anyhow::ensure!(
        [
            base.health,
            base.melee_damage,
            base.armor,
            base.mana,
            base.intellect,
            base.spirit,
            health_multiplier,
            damage_multiplier,
            armor_multiplier,
            mana_multiplier,
            variance
        ]
        .iter()
        .all(|n| n.is_finite() && *n >= 0.0)
            && variance <= 1.0,
        "creature_template {}: invalid stat multiplier",
        template.number::<u32>("entry")?
    );
    let average = base.melee_damage * damage_multiplier;
    let result = [
        base.health * health_multiplier,
        average * (1.0 - variance),
        average * (1.0 + variance),
        base.armor * armor_multiplier,
        base.mana * mana_multiplier,
        base.intellect,
        base.spirit,
        base.agility,
        base.base_health,
        base.base_mana,
        base.strength,
        base.attack_power,
        base.ranged_attack_power,
        base.stamina,
    ];
    anyhow::ensure!(
        result.iter().all(|n| n.is_finite() && *n < u32::MAX as f32),
        "creature stats exceed u32"
    );
    Ok(LevelStats {
        health: result[0].round().max(1.0) as u32,
        damage_min: result[1].round() as u32,
        damage_max: result[2].round() as u32,
        armor: result[3] as u32,
        mana: result[4].round() as u32,
        intellect: result[5] as u32,
        spirit: result[6] as u32,
        agility: result[7] as u32,
        base_health: (result[8] as u32).max(1),
        base_mana: result[9] as u32,
        strength: result[10] as u32,
        attack_power: result[11] as u32,
        ranged_attack_power: result[12] as u32,
        stamina: result[13] as u32,
    })
}

fn extrapolated_stat(start: f32, end: f32, level: u32, last_level: u32, armor: bool) -> f32 {
    let (start, end) = if armor {
        (start.max(1.0), end.max(1.0))
    } else {
        (start, end)
    };
    start + (level - 1) as f32 / (last_level - 1) as f32 * (end - start)
}

fn flags(row: &Row) -> Result<(u32, u32)> {
    let static1: u32 = row.number("static_flags1")?;
    let static2: u32 = row.number("static_flags2")?;
    let mut unit = (static1 & 0x60) << 3;
    for (source, target) in [
        (0x200, 0x0200_0000),
        (0x1000_0000, 0x8000),
        (0x0040_0000, 0x1000),
    ] {
        if static1 & source != 0 {
            unit |= target;
        }
    }
    if row.number::<u32>("rank")? > 0 {
        unit |= 0x40;
    }
    let mut kind = 0;
    for (source, target) in [
        (0x10, 1),
        (0x0020_0000, 2),
        (0x0001_0000, 4),
        (0x0080_0000, 8),
        (0x0100_0000, 16),
        (0x4000_0000, 32),
    ] {
        if static1 & source != 0 {
            kind |= target;
        }
    }
    if static2 & 8 != 0 {
        kind |= 64;
    }
    Ok((unit, kind))
}

#[derive(Debug)]
struct ModelAttributes {
    gender: u8,
    alternate: u32,
    bounding_radius: f32,
    combat_reach: f32,
    speed_run: f32,
    speed_walk: f32,
}

fn model_attributes(dump: &impl TableRows) -> Result<BTreeMap<u32, ModelAttributes>> {
    let models = dump.columns(
        "creature_display_info_addon",
        &[
            "display_id",
            "gender",
            "display_id_other_gender",
            "bounding_radius",
            "combat_reach",
            "speed_run",
            "speed_walk",
        ],
    )?;
    models
        .iter()
        .map(|row| {
            let gender: u8 = row.number("gender")?;
            anyhow::ensure!(gender <= 2, "creature model has invalid gender {gender}");
            let radius: f32 = row.number("bounding_radius")?;
            anyhow::ensure!(
                radius.is_finite() && radius >= 0.0,
                "creature model has invalid radius {radius}"
            );
            let reach: f32 = row.number("combat_reach")?;
            anyhow::ensure!(
                reach.is_finite() && reach >= 0.0,
                "creature model has invalid combat reach {reach}"
            );
            Ok((
                row.number::<u32>("display_id")?,
                ModelAttributes {
                    gender,
                    alternate: row.number::<u32>("display_id_other_gender")?,
                    bounding_radius: radius,
                    combat_reach: reach,
                    speed_run: row.number("speed_run")?,
                    speed_walk: row.number("speed_walk")?,
                },
            ))
        })
        .collect()
}

// vmangos `Unit::UpdateModelData` falls back to the default reach for a model without a radius.
fn display_reaches(
    models: &BTreeMap<u32, ModelAttributes>,
    scales: &HashMap<u32, f32>,
    heights: &HashMap<u32, f32>,
) -> Vec<crate::load::Row> {
    models
        .iter()
        .map(|(display, model)| {
            // Even an addon without dimensions authorizes Creature::InitEntry.
            let (reach, radius) = if model.bounding_radius > 0.0 {
                (model.combat_reach, model.bounding_radius)
            } else {
                (1.5, 1.5)
            };
            let scale = scales
                .get(display)
                .copied()
                .filter(|s| *s > 0.0)
                .unwrap_or(1.0);
            crate::load::Row::new()
                .with("display_id", *display)
                .with("combat_reach", reach)
                .with("display_scale", scale)
                .with("bounding_radius", radius)
                .with(
                    "collision_height",
                    heights.get(display).copied().unwrap_or(2.0),
                )
                .with("run_speed_rate", model.speed_run)
                // ObjectMgr.cpp:1876–1879 replaces invalid display rates.
                .with(
                    "walk_speed_rate",
                    if model.speed_walk.is_finite() && model.speed_walk > 0.0 {
                        model.speed_walk
                    } else {
                        1.0
                    },
                )
        })
        .collect()
}

// vmangos `ObjectMgr::LoadEquipmentTemplates` keeps items of these inventory types: weapons,
// shields, held off-hand items, ranged and thrown weapons and relics.
const HAND_INVENTORY_TYPES: [u32; 10] = [13, 14, 15, 17, 21, 22, 23, 25, 26, 28];
// vmangos `CreatureImmunityFlags`: area spells pass over the creature.
const CREATURE_IMMUNITY_AOE: u32 = 0x01;

/// One `creature_equip_template` row: its probability and main hand, off hand and ranged items.
#[derive(Debug)]
struct EquipmentChoice {
    probability: u32,
    items: [u32; 3],
}

/// `creature_equip_template` choices by equipment entry, in source order.
type EquipmentChoices = BTreeMap<u32, Vec<EquipmentChoice>>;

/// An item the World Source lacks or no hand holds becomes no item.
fn equipment_choices(dump: &impl TableRows) -> Result<EquipmentChoices> {
    let mut hand_items = HashSet::new();
    for row in dump
        .columns("item_template", &["entry", "inventory_type"])?
        .iter()
    {
        if HAND_INVENTORY_TYPES.contains(&row.number("inventory_type")?) {
            hand_items.insert(row.number::<u32>("entry")?);
        }
    }
    let held = |item: u32| if hand_items.contains(&item) { item } else { 0 };
    let mut choices = EquipmentChoices::new();
    for row in dump.rows("creature_equip_template")?.iter() {
        choices
            .entry(row.number("entry")?)
            .or_default()
            .push(EquipmentChoice {
                probability: row.number("probability")?,
                items: [
                    held(row.number("item1")?),
                    held(row.number("item2")?),
                    held(row.number("item3")?),
                ],
            });
    }
    Ok(choices)
}

/// A template's `game_creature_equipment` rows, one for each choice. A choice of probability 0
/// stays, so a template whose choices all weigh 0 keeps a creature's current slots.
fn equipment_rows(entry: u64, choices: &[EquipmentChoice]) -> Result<Vec<crate::load::Row>> {
    choices
        .iter()
        .zip(0u64..)
        .map(|(choice, index)| {
            anyhow::ensure!(
                index < 256,
                "creature {entry}: more than 256 equipment choices"
            );
            let [main_hand, off_hand, ranged] = choice.items;
            Ok(crate::load::Row::new()
                .with("id", (entry << 8) | index)
                .with("entry", entry)
                .with("weight", choice.probability)
                .with("main_hand", main_hand)
                .with("off_hand", off_hand)
                .with("ranged", ranged))
        })
        .collect()
}

/// The template's stats at each level of `levels`, from its class-level stats and multipliers; a
/// level above the class's last one extrapolates from level one, as vmangos does.
fn level_stats(
    row: &Row,
    base: &BTreeMap<(u32, u32), &Row>,
    entry: u64,
    class: u32,
    levels: std::ops::RangeInclusive<u32>,
) -> Result<Vec<LevelStats>> {
    levels
        .map(|level| {
            if let Some(base) = base.get(&(class, level)) {
                return derived_stats(row, base);
            }
            let (last_level, last) = base
                .iter()
                .filter(|((c, _), _)| *c == class)
                .map(|((_, level), row)| (*level, *row))
                .next_back()
                .context("missing creature class stats")?;
            anyhow::ensure!(
                level > last_level && last_level > 1,
                "creature {entry}: missing class {class}, level {level} stats"
            );
            let first = base
                .get(&(class, 1))
                .context("missing level-one creature stats")?;
            let (first, last) = (ClassLevelStats::read(first)?, ClassLevelStats::read(last)?);
            // vmangos interpolates in float and stores integral stats truncated.
            let extrapolate = |stat: fn(&ClassLevelStats) -> f32, integral: bool, armor: bool| {
                let value = extrapolated_stat(stat(&first), stat(&last), level, last_level, armor);
                if integral {
                    value.trunc()
                } else {
                    value
                }
            };
            scaled_stats(
                row,
                &ClassLevelStats {
                    health: extrapolate(|s| s.health, true, false),
                    melee_damage: extrapolate(|s| s.melee_damage, false, false),
                    armor: extrapolate(|s| s.armor, true, true),
                    mana: extrapolate(|s| s.mana, true, false),
                    intellect: extrapolate(|s| s.intellect, true, false),
                    spirit: extrapolate(|s| s.spirit, true, false),
                    agility: extrapolate(|s| s.agility, true, false),
                    base_health: extrapolate(|s| s.base_health, true, false),
                    base_mana: extrapolate(|s| s.base_mana, true, false),
                    stamina: extrapolate(|s| s.stamina, true, false),
                    strength: extrapolate(|s| s.strength, true, false),
                    attack_power: extrapolate(|s| s.attack_power, true, false),
                    ranged_attack_power: extrapolate(|s| s.ranged_attack_power, true, false),
                },
            )
        })
        .collect()
}

/// vmangos `CreatureStaticFlags` bits and the `constants::creature_traits` bit each imports as.
const STATIC_FLAGS_1_TRAITS: [(u32, u32); 11] = [
    (0x0400_0000, creature_traits::PVP_PROXIMITY_ONLY),
    (0x2000_0000, creature_traits::FLOATING),
    (0x0000_0002, creature_traits::NO_KILL_XP),
    (STATIC_FLAG_UNKILLABLE, creature_traits::UNKILLABLE),
    (0x0000_0080, creature_traits::WIELDS_LOOT),
    (0x0000_0100, creature_traits::SESSILE),
    (
        STATIC_FLAG_NO_AUTOMATIC_REGEN,
        creature_traits::NO_REGENERATION,
    ),
    (0x0000_0800, creature_traits::DESPAWNS_INSTANTLY),
    (0x0000_1000, creature_traits::CORPSE_RAID),
    (0x0010_0000, creature_traits::NO_MELEE),
    // InitializeReactState starts passive. A later script can still enable sight aggro.
    (STATIC_FLAG_IGNORE_COMBAT, creature_traits::PASSIVE),
];
const STATIC_FLAGS_2_TRAITS: [(u32, u32); 3] = [
    (0x0000_0004, creature_traits::LOCKS_RAID),
    (0x0000_0010, creature_traits::NO_CRUSHING_BLOWS),
    (0x0000_0040, creature_traits::NO_WOUNDED_SLOWDOWN),
];
/// vmangos `CreatureFlagsExtra` bits and their imported traits.
const EXTRA_FLAGS_TRAITS: [(u32, u32); 15] = [
    (0x0004_0000, creature_traits::FRIENDLY_ONLY),
    (0x0000_0001, creature_traits::NO_LEASH_EVADE),
    (0x0000_0002, creature_traits::NO_PROXIMITY),
    (0x0000_0040, creature_traits::ALWAYS_RUN),
    (0x0000_0080, creature_traits::INVISIBLE),
    (0x0000_0080, creature_traits::PASSIVE),
    (0x0000_0400, creature_traits::GUARD),
    (0x0000_0800, creature_traits::NO_THREAT_LIST),
    (0x0000_1000, creature_traits::KEEPS_POSITIVE_AURAS),
    (0x0000_2000, creature_traits::ALWAYS_CRUSH),
    (0x0000_4000, creature_traits::APPEARS_DEAD),
    (0x0000_8000, creature_traits::NO_BACKING),
    (0x0001_0000, creature_traits::NO_ASSIST),
    (creature_extra::NO_TARGET, creature_traits::IGNORES_SIGHT),
    (creature_extra::NO_TARGET, creature_traits::PASSIVE),
];
const STATIC_FLAG_UNKILLABLE: u32 = 0x0000_0008;
const STATIC_FLAG_NO_AUTOMATIC_REGEN: u32 = 0x0000_0400;
const STATIC_FLAG_IGNORE_COMBAT: u32 = 0x0200_0000;

fn mapped_traits(flags: u32, map: &[(u32, u32)]) -> u32 {
    map.iter()
        .filter(|(flag, _)| flags & flag != 0)
        .fold(0, |traits, (_, bit)| traits | bit)
}

const fn mapped_flags(map: &[(u32, u32)]) -> u32 {
    let (mut flags, mut at) = (0, 0);
    while at < map.len() {
        flags |= map[at].0;
        at += 1;
    }
    flags
}

const STATIC_FLAG_CREATOR_LOOT: u32 = 0x2000;
const STATIC_FLAG_2_NO_OWNER_THREAT: u32 = 0x20;

// Creature::CanWalk and CanSwim use inhabit_type even where the static labels disagree.
const STATIC_FLAGS_1_READ: u32 = 0x0800_0000
    | 0xd1e3_c270
    | 0x1
    | 0x4
    | STATIC_FLAG_CREATOR_LOOT
    | 0x000c_0000 // AQUATIC and AMPHIBIOUS
    | mapped_flags(&STATIC_FLAGS_1_TRAITS);
const _: () = assert!(STATIC_FLAGS_1_READ == u32::MAX);
const STATIC_FLAGS_2_READ: u32 =
    STATIC_FLAG_2_NO_OWNER_THREAT | 0x8 | 0x2 | 0x1 | mapped_flags(&STATIC_FLAGS_2_TRAITS);
const EXTRA_FLAGS_READ: u32 = creature_extra::MASK | 0x314 | mapped_flags(&EXTRA_FLAGS_TRAITS);
const IMMUNITY_FLAGS_READ: u32 = CREATURE_IMMUNITY_AOE
    | creature_immunity::TAUNT
    | creature_immunity::MOD_STAT
    | creature_immunity::MOD_CAST_SPEED
    | creature_immunity::DISEASE
    | creature_immunity::POISON
    | creature_immunity::CURSE;

fn template_findings(row: &Row, entry: u64, findings: &mut Findings) -> Result<()> {
    let extra = row.number::<u32>("flags_extra")?;
    let script = row.optional_text("script_name")?.unwrap_or_default();
    let dummy = script == "npc_target_dummy" && matches!(entry, 2673 | 2674 | 12426 | 16111);
    let zulfarrak = matches!(
        (entry, script),
        (7604, "npc_sergeant_bly") | (7607, "npc_weegli_blastfuse") | (7785, "ward_zumrah")
    );
    let maraudon = matches!(
        (entry, script),
        (12225, "celebras_the_cursed") | (13282, "boss_noxxion") | (13716, "celebras_spirit")
    );
    let quest_script = matches!(
        (entry, script),
        (268, "npc_sirra_vonindi")
            | (771, "commander_felstrom")
            | (4490, "npc_grenka_bloodscreech")
            | (4968, "npc_lady_jaina_proudmoore")
            | (10936, "npc_joseph_redpath")
            | (11831, "npc_hakkari_doctor")
            | (16052, "npc_malgen_longspear")
            | (412, "npc_stitches")
            | (1000, "watcher_blomberg")
            | (1100, "watcher_selkin")
            | (1978, "npc_deathstalker_erland")
            | (1379, "npc_miran")
            | (2983, "npc_plains_vision")
            | (3439, "npc_wizzlecranks_shredder")
            | (3465, "npc_gilthares")
            | (3678, "npc_disciple_of_naralex")
            | (7998, "npc_blastmaster_emi_shortfuse")
            | (11625, "npc_cork_gizelton")
            | (11626, "npc_rigger_gizelton")
            | (4276, "npc_piznik")
            | (4880, "npc_stinky_ignatz")
            | (6626, "npc_plucky_johnson")
            | (2610, "npc_shakes_o_breen")
            | (2768, "npc_professor_phizzlethorpe")
            | (14026..=14031, "npc_av_trigger_for_quest")
            | (7780, "npc_rinji")
            | (620, "npc_chicken_cluck")
            | (14503, "npc_the_cleaner")
            | (14500, "npc_j_eevee")
            | (14465 | 14466 | 14751 | 14752, "npc_etendard")
            | (_, "custom_npc_training_dummy")
            | (2675, "npc_explosive_sheep")
            | (7527, "npc_goblin_land_mine")
            | (8776, "npc_emerald_dragon_whelp")
            | (8836, "npc_gnomish_battle_chicken")
            | (10290, "mob_captured_felwood_ooze")
            | (14878 | 15429, "npc_oozeling_jubjub")
            | (9556 | 10656, "npc_felhound_minion")
            | (12473, "npc_arcanite_dragonling")
            | (16121, "npc_tonk_mortar")
            | (8937, "npc_goblin_bomb_dispenser")
            | (16156, "dark_touched_warriorAI")
            | (11560, "npc_magrami_spetre")
            | (16995, "scourge_invasion_mouth")
            | (10718, "npc_shahram")
            | (15224, "npc_dream_fog")
            | (15625, "npc_twilight_corrupter")
            | (15634, "npc_priestess")
            | (15261, "npc_spirit_shade")
            | (12920 | 12939, "npc_doctor")
            | (12923..=12925 | 12936..=12938, "npc_injured_patient")
            | (3693, "npc_terenthis")
            | (12858, "npc_torek")
            | (6177, "npc_narm_faulk")
            | (6172, "npc_henze_faulk")
            | (15077, "npc_riggle_bassbait")
            | (11152, "npc_the_scourge_cauldron")
            | (5391, "npc_galen_goodward")
            | (3584, "npc_therylune")
            | (5644, "npc_dalinda_malem")
            | (2917, "npc_prospector_remtravel")
            | (3692, "npc_volcor")
            | (6182, "npc_daphne_stilwell")
            | (4962, "npc_tapoke_slim_jahn")
            | (4963, "npc_mikhail")
            | (12818, "npc_ruul_snowhoof")
            | (4484, "npc_feero_ironhand")
            | (15362, "npc_malfurion_stormrage")
            | (10902..=10905, "npc_andorhal_tower")
            | (1449, "npc_witch_doctor_unbagwa")
            | (2530, "mob_yenniku")
            | (11460, "npc_alzzins_minion")
            | (11492, "boss_alzzin_the_wildshaper")
            | (12296 | 12298, "npc_sickly_critter")
            | (2164, "npc_rabid_thistle_bear")
            | (11836, "npc_rabid_thistle_bear")
            | (6090, "npc_bartleby")
            | (4961, "npc_dashel_stonefist")
            | (12277, "npc_melizza_brimbuzzle")
            | (6248, "npc_twiggy_flathead")
            | (7956, "npc_kindal_moonweaver")
            | (7997, "npc_captured_sprite_darter")
            | (8579, "npc_yehkinya")
            | (9999, "npc_ringo")
            | (14530, "npc_solenor")
            | (14536, "npc_solenor")
            | (14761, "npc_creeping_doom")
            | (11218, "npc_kerlonian")
            | (6669, "npc_threshwackonator")
            | (10997, "boss_cannon_master_willey")
            | (16365, "mob_craftsman_omarion")
            | (10475, "npc_scholomance_student")
            | (14750, "npc_guru_bat_rider")
            | (646, "boss_mr_smite")
            | (9033, "boss_general_angerforge")
            | (9520, "npc_grark_lorkrub")
            | (7850, "npc_kernobee")
            | (8400, "npc_obsidion")
            | (8417, "npc_dying_archaeologist")
            | (9598, "npc_arei")
            | (9623, "npc_ame01")
            | (10427, "npc_paoka_swiftmountain")
            | (10646, "npc_lakota_windsong")
            | (11016, "npc_captured_arkonarin")
            | (11832, "npc_keeper_remulos")
            | (15491, "boss_eranikus")
            | (14887..=14890, "boss_dragon_of_nightmare")
    );
    if !script.is_empty()
        && !dummy
        && !zulfarrak
        && !maraudon
        && !quest_script
        && !creature_callbacks::handles(entry, script)
    {
        finding(findings, "creatures.script", entry);
    }
    if row.number::<u32>("static_flags2")? & !STATIC_FLAGS_2_READ != 0 {
        finding(findings, "creatures.static-behavior", entry);
    }
    if extra & !EXTRA_FLAGS_READ != 0
        || row.number::<u32>("immunity_flags")? & !IMMUNITY_FLAGS_READ != 0
    {
        finding(findings, "creatures.template-behavior", entry);
    }
    Ok(())
}

/// The spells of a World Source `auras` list, and whether all of it fits the four columns.
fn rest_auras(text: &str) -> ([u32; 4], bool) {
    let mut auras = [0; 4];
    let mut whole = true;
    for (at, token) in text.split_whitespace().enumerate() {
        match (auras.get_mut(at), token.parse::<u32>()) {
            (Some(slot), Ok(spell)) => *slot = spell,
            _ => whole = false,
        }
    }
    (auras, whole)
}

// Creature::UpdateEntry checks LARGE before GIGANTIC and INFINITE.
fn template_visibility(static_flags: u32, extra: u32) -> f32 {
    if static_flags & 0x8000_0000 != 0 {
        200.
    } else if extra & 0x100 != 0 {
        400.
    } else if extra & 0x200 != 0 {
        lyracore_shared::terrain::ADT_SIZE
    } else {
        0.
    }
}

fn with_template_behavior(
    row: &Row,
    entry: u64,
    loaded: crate::load::Row,
    findings: &mut Findings,
) -> Result<crate::load::Row> {
    let (auras, whole) = rest_auras(row.optional_text("auras")?.unwrap_or_default());
    if !whole {
        finding(
            findings,
            "creatures.auras",
            format!("creature_template:{entry}"),
        );
    }
    let mut damage_school: u8 = row.number("damage_school")?;
    if damage_school > 6 {
        damage_school = 0;
    }
    let rate = row.number::<f32>("speed_run")?;
    let walk = row.number::<f32>("speed_walk")?;
    let mut traits = template_traits(row)?;
    let inhabit = row.number::<u32>("inhabit_type")?;
    let inhabit = if (1..=7).contains(&inhabit) {
        inhabit as u8
    } else {
        7
    };
    if inhabit & 4 != 0 {
        traits |= creature_traits::CAN_FLY;
    }
    let static_flags = row.number::<u32>("static_flags1")?;
    let mut loaded = loaded;
    if row.has_column("movement_type") {
        let movement = row.number::<u8>("movement_type")?;
        if (1..=3).contains(&movement) {
            loaded = loaded.with("movement_type", movement);
        }
    }
    let leash = row.number::<f32>("leash_range")?;
    if leash.is_finite() && leash > 0. {
        loaded = loaded.with("leash_range", leash);
    }
    if inhabit != 3 {
        loaded = loaded.with("inhabit_type", inhabit);
    }
    if static_flags & STATIC_FLAG_CREATOR_LOOT != 0 {
        loaded = loaded.with("creator_loot", true);
    }
    if row.number::<u32>("static_flags2")? & STATIC_FLAG_2_NO_OWNER_THREAT != 0 {
        loaded = loaded.with("no_owner_threat", true);
    }
    let extra = row.number::<u32>("flags_extra")? & creature_extra::MASK;
    if extra != 0 {
        loaded = loaded.with("extra_flags", extra);
    }
    if static_flags & 0x0800_0000 != 0 {
        loaded = loaded.with("calls_guards", true);
    }
    if row.optional_text("script_name")? == Some("custom_npc_training_dummy") {
        loaded = loaded.with("training_dummy", true);
    }
    if static_flags & 0x0002_0000 != 0 {
        loaded = loaded.with("combat_ping", true);
    }
    if row.number::<u32>("static_flags2")? & 2 != 0 {
        loaded = loaded.with("force_raid_combat", true);
    }
    let visibility = template_visibility(static_flags, row.number("flags_extra")?);
    let loaded = if visibility > 0. {
        loaded.with("visibility_mod", visibility)
    } else {
        loaded
    };
    let detection = row.number::<f32>("detection_range")?;
    let range = if !detection.is_finite() || detection < 0.0 {
        20
    } else if detection < 1.0 {
        traits |= creature_traits::NO_PROXIMITY;
        0
    } else {
        detection.ceil() as u32
    };
    // Keep the indexed integer upper bound for active-cell searches.
    let loaded = if detection.is_finite() && detection >= 1. && detection.fract() != 0. {
        loaded.with("aggro_shortfall", detection.ceil() - detection)
    } else {
        loaded
    };
    Ok(loaded
        .with("aggro_range", range)
        .with("mount_display_id", row.number::<u32>("mount_display_id")?)
        .with("aura_1", auras[0])
        .with("aura_2", auras[1])
        .with("aura_3", auras[2])
        .with("aura_4", auras[3])
        .with("damage_school", damage_school)
        .with(
            "immunity_flags",
            row.number::<u32>("immunity_flags")? & !CREATURE_IMMUNITY_AOE,
        )
        .with("spawn_spell_id", row.number::<u32>("spawn_spell_id")?)
        .with("traits", traits)
        .with("xp_multiplier", row.number::<f32>("xp_multiplier")?)
        .with(
            "run_speed_rate",
            if rate.is_finite() && rate >= 0.0 {
                rate
            } else {
                1.14286f32
            },
        )
        .with(
            "walk_speed_rate",
            if walk.is_finite() && walk >= 0.0 {
                walk
            } else {
                1.0
            },
        )
        .with("totem_spell_id", row.number::<u32>("totem_spell_id")?))
}

fn template_traits(row: &Row) -> Result<u32> {
    let mut traits = mapped_traits(row.number("static_flags1")?, &STATIC_FLAGS_1_TRAITS)
        | mapped_traits(row.number("static_flags2")?, &STATIC_FLAGS_2_TRAITS)
        | mapped_traits(row.number("flags_extra")?, &EXTRA_FLAGS_TRAITS);
    let script = row.optional_text("script_name")?.unwrap_or_default();
    let scripted = !script.is_empty();
    if script == "custom_npc_training_dummy" {
        traits |= creature_traits::SESSILE
            | creature_traits::NO_MELEE
            | creature_traits::PASSIVE
            | creature_traits::IGNORES_SIGHT;
    }
    // CreatureAISelector gives scripts priority over the named AI and guard fallback.
    let ai = row.optional_text("ai_name")?.unwrap_or_default();
    if !scripted
        && (ai == "TotemAI"
            || (ai.is_empty()
                && row.number::<u8>("type")? == lyracore_shared::spell::taxonomy::TOTEM_TYPE))
    {
        traits |= creature_traits::TOTEM_AI
            | creature_traits::SESSILE
            | creature_traits::NO_MELEE
            | creature_traits::IGNORES_SIGHT;
    }
    // Creature registrations at d9173eca with quest, gossip or other hooks but no GetAI.
    // CreatureAISelector continues to the named AI or guard fallback for these.
    let supplies_ai = scripted
        && !matches!(
            script,
            "custom_enchant_npc"
                | "custom_premade_gear_npc"
                | "custom_premade_spec_npc"
                | "custom_professions_npc"
                | "custom_teleport_npc"
                | "mob_craftsman_omarion"
                | "npc_argent_emissary"
                | "npc_dying_archaeologist"
                | "npc_mikhail"
                | "npc_ram_wolf_master"
                | "npc_res_fixes"
                | "npc_rigger_gizelton"
                | "npc_screecher_spirit"
                | "npc_terenthis"
        );
    if !supplies_ai
        && (matches!(ai, "GuardAI" | "GuardEventAI")
            || (traits & creature_traits::GUARD != 0 && matches!(ai, "" | "EventAI")))
    {
        traits |= creature_traits::GUARD_AI;
    }
    if row.number::<f32>("xp_multiplier")? == 0.0 {
        traits |= creature_traits::ZERO_XP_MULTIPLIER;
    }
    Ok(traits)
}

/// What a spawn carries beyond its place: its own `creature` columns and its `creature_addon` row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SpawnRest {
    has_addon: bool,
    pub(crate) wander_distance: f32,
    pub(crate) visibility_mod: f32,
    pub(crate) respawn_max_secs: u32,
    pub(crate) spawn_flags: u32,
    pub(crate) health_percent: u8,
    pub(crate) mana_percent: u8,
    pub(crate) stand_state: u8,
    pub(crate) sheath_state: u8,
    pub(crate) emote_state: u32,
    pub(crate) mount_display_id: i32,
    pub(crate) auras: [u32; 4],
    display_id: u32,
    equipment_id: Option<u32>,
}

impl Default for SpawnRest {
    fn default() -> Self {
        Self {
            has_addon: false,
            wander_distance: 0.0,
            visibility_mod: 0.0,
            respawn_max_secs: 0,
            spawn_flags: 0,
            health_percent: 100,
            mana_percent: 100,
            stand_state: 0,
            sheath_state: 1,
            emote_state: 0,
            mount_display_id: -1,
            auras: [0; 4],
            display_id: 0,
            equipment_id: None,
        }
    }
}

impl SpawnRest {
    /// Names each column that differs from its published default on `loaded`.
    pub(crate) fn name_on(&self, mut loaded: crate::load::Row) -> crate::load::Row {
        let plain = Self::default();
        if self.has_addon {
            loaded = loaded.with("has_addon", true);
        }
        if self.visibility_mod != 0. {
            loaded = loaded.with("visibility_mod", self.visibility_mod);
        }
        if self.wander_distance != plain.wander_distance {
            loaded = loaded.with("wander_distance", self.wander_distance);
        }
        if self.respawn_max_secs != plain.respawn_max_secs {
            loaded = loaded.with("respawn_max_secs", self.respawn_max_secs);
        }
        if self.spawn_flags != plain.spawn_flags {
            loaded = loaded.with("spawn_flags", self.spawn_flags);
        }
        if self.health_percent != plain.health_percent {
            loaded = loaded.with("health_percent", self.health_percent);
        }
        if self.mana_percent != plain.mana_percent {
            loaded = loaded.with("mana_percent", self.mana_percent);
        }
        if self.stand_state != plain.stand_state {
            loaded = loaded.with("stand_state", self.stand_state);
        }
        if self.sheath_state != plain.sheath_state {
            loaded = loaded.with("sheath_state", self.sheath_state);
        }
        if self.emote_state != plain.emote_state {
            loaded = loaded.with("emote_state", self.emote_state);
        }
        if self.mount_display_id != plain.mount_display_id {
            loaded = loaded.with("mount_display_id", self.mount_display_id);
        }
        for (column, spell) in ["aura_1", "aura_2", "aura_3", "aura_4"]
            .into_iter()
            .zip(self.auras)
        {
            if spell != 0 {
                loaded = loaded.with(column, spell);
            }
        }
        loaded
    }
}

fn whole_percent(percent: f32) -> u8 {
    percent.clamp(0.0, 100.0).round() as u8
}

/// Each retained spawn's rest that differs from a plain one, by source guid.
fn spawn_rests(
    dump: &impl TableRows,
    retained: &HashSet<u64>,
    findings: &mut Findings,
) -> Result<HashMap<u64, SpawnRest>> {
    let mut rests = HashMap::new();
    let mut unhealing = HashMap::new();
    for row in dump.rows("creature_template")?.iter() {
        if row.number::<u32>("static_flags1")? & STATIC_FLAG_NO_AUTOMATIC_REGEN != 0 {
            unhealing.insert(
                row.number::<u64>("entry")?,
                row.number::<u32>("unit_class")?,
            );
        }
    }
    for row in dump.rows("creature")?.iter() {
        let guid: u64 = row.number("guid")?;
        let entry: u64 = row.number("id")?;
        if entry == 0 {
            finding(findings, "creatures.spawn-entry-zero", guid);
        }
        if !retained.contains(&guid) {
            continue;
        }
        let mut rest = SpawnRest {
            spawn_flags: row.number("spawn_flags")?,
            ..SpawnRest::default()
        };
        if rest.spawn_flags
            & !(creature_spawn_flags::DISABLED
                | creature_spawn_flags::ACTIVE
                | creature_spawn_flags::RANDOM_RESPAWN_TIME
                | creature_spawn_flags::DYNAMIC_RESPAWN_TIME
                // DynamicRespawn.Range = -1 in the reference configuration, so
                // the elite exemption does not activate a nearby-player reduction.
                | creature_spawn_flags::FORCE_DYNAMIC_ELITE
                | creature_spawn_flags::EVADE_OUT_HOME_AREA
                | creature_spawn_flags::DEAD
                | creature_spawn_flags::NOT_VISIBLE)
            != 0
        {
            finding(findings, "creatures.spawn-flags", guid);
        }
        let (min, max): (i64, i64) = (
            row.number("spawntimesecsmin")?,
            row.number("spawntimesecsmax")?,
        );
        match u32::try_from(max) {
            Ok(max) if i64::from(max) > min && min >= 0 => rest.respawn_max_secs = max,
            _ if max != min => finding(findings, "creatures.respawn-range", guid),
            _ => {}
        }
        // vmangos `ObjectMgr::LoadCreatures` refills a spawn whose template regenerates.
        if let Some(&unit_class) = unhealing.get(&entry) {
            let health: f32 = row.number("health_percent")?;
            // vmangos loads a spawn at 0 percent health dead.
            if health <= 0.0 {
                finding(findings, "creatures.spawn-resources", guid);
            } else {
                rest.health_percent = whole_percent(health);
            }
            // A warrior holds no mana to start short of.
            if unit_class != 1 {
                rest.mana_percent = whole_percent(row.number("mana_percent")?);
            }
        }
        let wander: f32 = row.number("wander_distance")?;
        // vmangos `LoadCreatures` drops the wander distance of a spawn that does not wander.
        if row.number::<u8>("movement_type")? == 1 && wander.is_finite() && wander > 0.0 {
            rest.wander_distance = wander;
        }
        let visibility = row.number::<f32>("visibility_mod")?;
        if visibility.is_finite() && visibility >= 0. {
            rest.visibility_mod = visibility;
        } else {
            finding(findings, "creatures.spawn-distance", guid);
        }
        if rest != SpawnRest::default() {
            rests.insert(guid, rest);
        }
    }
    for row in dump.rows("creature_addon")?.iter() {
        let guid: u64 = row.number("guid")?;
        if !retained.contains(&guid) {
            continue;
        }
        let rest: &mut SpawnRest = rests.entry(guid).or_default();
        let (stand, sheath): (u8, u8) = (row.number("stand_state")?, row.number("sheath_state")?);
        // vmangos `MAX_UNIT_STAND_STATE` is 9 and `MAX_SHEATH_STATE` 3.
        if stand < 9 && sheath < 3 {
            rest.stand_state = stand;
            rest.sheath_state = sheath;
        } else {
            finding(findings, "creatures.addon-state", guid);
        }
        rest.emote_state = row.number("emote_state")?;
        rest.mount_display_id = row.number::<i32>("mount_display_id")?.max(-1);
        let (auras, whole) = rest_auras(row.optional_text("auras")?.unwrap_or_default());
        rest.auras = auras;
        if !whole {
            finding(
                findings,
                "creatures.auras",
                format!("creature_addon:{guid}"),
            );
        }
        rest.display_id = row.number("display_id")?;
        rest.equipment_id = u32::try_from(row.number::<i32>("equipment_id")?).ok();
        rest.has_addon = true;
    }
    Ok(rests)
}

/// The rest spells that cost a creature nothing: those that hold an Aura, and Dual Wield.
/// A periodic trigger needs a nonzero tick interval to leave an Aura.
fn complete_rest_spells(dump: &impl TableRows) -> Result<HashSet<u32>> {
    // vmangos SPELL_EFFECT_APPLY_AURA and its area forms, and SPELL_AURA_PERIODIC_TRIGGER_SPELL.
    const AURA_EFFECTS: [u32; 5] = [6, 35, 119, 128, 129];
    const PERIODIC_TRIGGER_SPELL: u32 = 23;
    // vmangos `Spell::EffectDualWield` acts on a player alone.
    const DUAL_WIELD_EFFECT: u32 = 40;
    let columns = [
        "entry",
        "effectAmplitude1",
        "effectAmplitude2",
        "effectAmplitude3",
        "effect1",
        "effect2",
        "effect3",
        "effectApplyAuraName1",
        "effectApplyAuraName2",
        "effectApplyAuraName3",
    ];
    let mut complete = HashSet::new();
    for row in dump.columns("spell_template", &columns)?.iter() {
        for slot in 1..=3 {
            let effect: u32 = row.number(&format!("effect{slot}"))?;
            let aura: u32 = row.number(&format!("effectApplyAuraName{slot}"))?;
            let holds = AURA_EFFECTS.contains(&effect)
                && (aura != PERIODIC_TRIGGER_SPELL
                    || row.number::<u32>(&format!("effectAmplitude{slot}"))? != 0);
            if holds || effect == DUAL_WIELD_EFFECT {
                complete.insert(row.number::<u32>("entry")?);
            }
        }
    }
    Ok(complete)
}

/// Reports each kept template and retained addon row that names a rest spell holding no Aura.
fn unheld_rest_aura_findings(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    retained: &HashSet<u64>,
    findings: &mut Findings,
) -> Result<()> {
    let mut named = Vec::new();
    for (table, key, kept) in [
        ("creature_template", "entry", entries),
        ("creature_addon", "guid", retained),
    ] {
        for row in dump.rows(table)?.iter() {
            let id: u64 = row.number(key)?;
            let (auras, _) = rest_auras(row.optional_text("auras")?.unwrap_or_default());
            if kept.contains(&id) && auras != [0; 4] {
                named.push((format!("{table}:{id}"), auras));
            }
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    let complete = complete_rest_spells(dump)?;
    for (key, auras) in named {
        if auras
            .iter()
            .any(|spell| *spell != 0 && !complete.contains(spell))
        {
            finding(findings, "creatures.auras", key);
        }
    }
    Ok(())
}

/// The template's `game_creature_display` rows, including alternate genders, and the
/// first filled slot's model and scale for the template row.
fn template_displays(
    row: &Row,
    entry: u64,
    models: &BTreeMap<u32, ModelAttributes>,
    scales: &HashMap<u32, f32>,
    findings: &mut Findings,
) -> Result<(u32, f32, Vec<crate::load::Row>)> {
    let mut display = 0;
    let mut scale = 1.0;
    let mut display_rows = Vec::new();
    let total: u32 = row.number("display_total_probability")?;
    let mut weight_sum = 0_u64;
    // ObjectMgr::GetCreatureDisplayInfoRandomGender halves the chosen
    // model's probability. Scale other weights only for mixed tables.
    let mut paired = false;
    for slot in 1..=4 {
        let id = row.number::<u32>(&format!("display_id{slot}"))?;
        paired |= models
            .get(&id)
            .is_some_and(|m| m.alternate != 0 && models.contains_key(&m.alternate));
    }
    let mut contiguous = true;
    for slot in 1..=4 {
        let model: u32 = row.number(&format!("display_id{slot}"))?;
        let weight: u32 = row.number(&format!("display_probability{slot}"))?;
        let model_scale: f32 = row.number(&format!("display_scale{slot}"))?;
        anyhow::ensure!(
            model_scale.is_finite() && model_scale >= 0.0,
            "creature {entry}: invalid display scale"
        );
        if model == 0 {
            contiguous = false;
            continue;
        }
        let model_scale = if model_scale > 0.0 {
            model_scale
        } else {
            scales
                .get(&model)
                .copied()
                .filter(|n| *n > 0.0)
                .unwrap_or(1.0)
        };
        if display == 0 {
            display = model;
            scale = model_scale;
        }
        let weight = if total == 0 {
            u32::from(contiguous)
        } else {
            weight
        };
        weight_sum += u64::from(weight);
        // Stay within the eight ids reserved for each imported entry.
        let id = (entry << 3) | if paired { (slot - 1) * 2 } else { slot };
        let (gender, alternate, radius) = models.get(&model).map_or((0, 0, 0.389), |m| {
            (m.gender, m.alternate, m.bounding_radius)
        });
        if !models.contains_key(&model) {
            finding(findings, "creatures.missing-model-gender", entry);
        }
        let other = models.get(&alternate).filter(|_| alternate != 0);
        let primary_weight = if paired && other.is_none() {
            weight
                .checked_mul(2)
                .context("alternate display weight overflow")?
        } else {
            weight
        };
        let display_row = |id: u64, display: u32, weight: u32, gender: u8, radius: f32| {
            crate::load::Row::new()
                .with("id", id)
                .with("entry", entry)
                .with("display_id", display)
                .with("scale", model_scale)
                .with("weight", weight)
                .with("gender", gender)
                .with("bounding_radius", radius)
        };
        display_rows.push(display_row(id, model, primary_weight, gender, radius));
        if let Some(other) = other {
            display_rows.push(display_row(
                id + 1,
                alternate,
                weight,
                other.gender,
                other.bounding_radius,
            ));
        } else if alternate != 0 {
            finding(findings, "creatures.alternate-gender-model", entry);
        }
    }
    anyhow::ensure!(
        total == 0 || weight_sum == u64::from(total),
        "creature {entry}: display probability total differs from slots"
    );
    Ok((display, scale, display_rows))
}

#[derive(Debug)]
struct SpawnAppearance {
    choices: EquipmentChoices,
    models: BTreeMap<u32, ModelAttributes>,
    scales: HashMap<u32, f32>,
}

#[expect(
    clippy::too_many_lines,
    reason = "The template projection emits related level, defense and display rows together"
)]
fn templates(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    spawned: &HashSet<u64>,
    client: Option<&str>,
    loads: &mut Vec<TableLoad>,
    findings: &mut Findings,
) -> Result<SpawnAppearance> {
    let dbc::DisplayGeometry { scales, heights } = client
        .map(dbc::load_display_geometry)
        .transpose()?
        .unwrap_or_default();
    let models = model_attributes(dump)?;
    let base_rows = dump.rows("creature_classlevelstats")?;
    let base = base_rows
        .iter()
        .map(|r| Ok(((r.number::<u32>("class")?, r.number::<u32>("level")?), r)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut templates = Vec::new();
    let mut levels = Vec::new();
    let mut displays = Vec::new();
    let mut pet_spell_lists = Vec::new();
    let mut defenses = Vec::new();
    let mut equipment = Vec::new();
    let choices = equipment_choices(dump)?;
    for row in dump.rows("creature_template")?.iter() {
        let entry: u64 = row.number("entry")?;
        if u32::try_from(entry).is_ok_and(lyracore_package_delta::ids::is_operator_template_id) {
            bail!("creature_template entry {entry} belongs to the Operator Template Range");
        }
        if !entries.contains(&entry) {
            continue;
        }
        let class = row.number::<u32>("unit_class")?;
        let unit_class = u8::try_from(class)
            .with_context(|| format!("creature {entry}: invalid unit class {class}"))?;
        let min = row.number::<u32>("level_min")?;
        let max = row.number::<u32>("level_max")?;
        if min == 0 {
            anyhow::ensure!(
                !spawned.contains(&entry),
                "creature {entry}: spawned template has level zero"
            );
            anyhow::ensure!(max == 0, "creature {entry}: mixed zero and positive levels");
        }
        anyhow::ensure!(
            min <= max && max <= 255,
            "creature {entry}: invalid level range"
        );
        // GetCreatureClassLevelStats indexes level - 1. Keep unplaced zero-level
        // records for catalogue queries without fabricating a class stat row.
        let stats = level_stats(row, &base, entry, class, min.max(1)..=max)?;
        for (offset, level_stats) in stats.iter().enumerate() {
            let level = min + offset as u32;
            let id = (entry << 8) | u64::from(level);
            let LevelStats {
                health,
                damage_min,
                damage_max,
                armor,
                mana,
                intellect,
                spirit,
                agility,
                base_health,
                base_mana,
                strength,
                attack_power,
                ranged_attack_power,
                stamina,
            } = level_stats;
            levels.push(
                crate::load::Row::new()
                    .with("id", id)
                    .with("entry", entry)
                    .with("level", level)
                    .with("health", *health)
                    .with("damage_min", *damage_min)
                    .with("damage_max", *damage_max)
                    .with("armor", *armor)
                    .with("mana", *mana)
                    .with("intellect", *intellect)
                    .with("spirit", *spirit)
                    .with("agility", *agility)
                    .with("base_health", *base_health)
                    .with("base_mana", *base_mana)
                    .with("strength", *strength)
                    .with("attack_power", *attack_power)
                    .with("ranged_attack_power", *ranged_attack_power)
                    .with("stamina", *stamina),
            );
        }
        let first = stats.first().copied().unwrap_or_default();
        let (health, low, high, armor) = (
            first.health,
            first.damage_min,
            first.damage_max,
            first.armor,
        );
        let last = stats.last().unwrap_or(&first);
        let (max_health, max_level_mana) = (last.health, last.mana);
        let (unit, kind) = flags(row)?;
        let extra = row.number::<u32>("flags_extra")?;
        let no_parry = extra & 4 != 0;
        let no_block = extra & 16 != 0;
        let static_flags = row.number::<u32>("static_flags1")?;
        let no_defense = static_flags & 0x4000 != 0;
        let no_spell_defense = static_flags & 0x8000 != 0;
        let immune_to_area = row.number::<u32>("immunity_flags")? & CREATURE_IMMUNITY_AOE != 0;
        defenses.push(
            crate::load::Row::new()
                .with("entry", entry)
                .with("no_parry", no_parry)
                .with("no_block", no_block)
                .with("no_defense", no_defense)
                .with("immune_to_area", immune_to_area)
                .with("no_spell_defense", no_spell_defense)
                .with("fire_res", row.number::<i32>("fire_res")?)
                .with("nature_res", row.number::<i32>("nature_res")?)
                .with("frost_res", row.number::<i32>("frost_res")?)
                .with("shadow_res", row.number::<i32>("shadow_res")?)
                .with("arcane_res", row.number::<i32>("arcane_res")?),
        );
        let (display, scale, display_rows) =
            template_displays(row, entry, &models, &scales, findings)?;
        displays.extend(display_rows);
        if let Some(choices) = choices.get(&row.number("equipment_id")?) {
            equipment.extend(equipment_rows(entry, choices)?);
        }
        let fields = [
            "faction",
            "npc_flags",
            "type",
            "pet_family",
            "rank",
            "base_attack_time",
            "gold_min",
            "gold_max",
            "pickpocket_loot_id",
            "skinning_loot_id",
            "trainer_type",
            "trainer_class",
            "mechanic_immune_mask",
            "school_immune_mask",
        ]
        .iter()
        .map(|c| row.number::<u32>(c))
        .collect::<Result<Vec<_>>>()?;
        let mut call_for_help_range: f32 = row.number("call_for_help_range")?;
        if !(call_for_help_range.is_finite() && call_for_help_range >= 0.0) {
            finding(findings, "creatures.negative-call-for-help-range", entry);
            call_for_help_range = 5.0;
        }
        let civilian = row.number::<u32>("civilian")? != 0;
        let list_id: u32 = row.number("pet_spell_list_id")?;
        if list_id != 0 {
            pet_spell_lists.push(
                crate::load::Row::new()
                    .with("entry", entry)
                    .with("list_id", list_id),
            );
        }
        let racial_leader = row.number::<u32>("racial_leader")? != 0;
        let [faction, npc_flags, creature_type, creature_family, rank, base_attack_time, gold_min, gold_max, pickpocket, skin, trainer_type, trainer_class, mechanic_immune, school_immune] =
            fields[..]
        else {
            unreachable!("fields names 14 columns")
        };
        let npc_flags = if entry == 620 {
            npc_flags & !lyracore_shared::constants::npc_flags::QUESTGIVER
        } else {
            npc_flags
        };
        let template = crate::load::Row::new()
            .with("entry", entry)
            .with("name", row.text("name")?)
            .with("subname", row.optional_text("subname")?.unwrap_or_default())
            .with("display_id", display)
            .with("level", min)
            .with("health", health)
            .with("faction_template", faction)
            .with("npc_flags", npc_flags)
            .with("unit_flags", unit)
            .with("creature_type", creature_type)
            .with("creature_family", creature_family)
            .with("type_flags", kind)
            .with("rank", rank)
            .with("scale", scale)
            .with("base_attack_time_ms", base_attack_time)
            .with("money_min", gold_min)
            .with("money_max", gold_max)
            .with("max_level", max)
            .with("max_level_health", max_health)
            .with("damage_min", low)
            .with("damage_max", high)
            .with("armor", armor)
            .with("pickpocket_loot_id", pickpocket)
            .with("skin_loot_id", skin)
            .with("trainer_type", trainer_type)
            .with("trainer_class", trainer_class)
            .with("mechanic_immune_mask", mechanic_immune)
            .with("call_for_help_range", call_for_help_range)
            .with("school_immune_mask", school_immune)
            .with("mana", first.mana)
            .with("max_level_mana", max_level_mana)
            .with("unit_class", unit_class)
            .with("civilian", civilian)
            .with("racial_leader", racial_leader);
        templates.push(with_template_behavior(row, entry, template, findings)?);
        template_findings(row, entry, findings)?;
    }
    let load = |table, rows| TableLoad::new(lyracore_package_delta::CREATURE_FAMILY, table, rows);
    loads.extend([
        load("game_creature_template", templates),
        load("game_creature_pet_spell_list", pet_spell_lists),
        load("game_creature_defense", defenses),
        load("game_creature_level_stats", levels),
        load("game_creature_display", displays),
        load("game_creature_equipment", equipment),
        load(
            "game_display_combat_reach",
            display_reaches(&models, &scales, &heights),
        ),
    ]);
    Ok(SpawnAppearance {
        choices,
        models,
        scales,
    })
}

/// One vmangos `WaypointNode`: where the point is and what a patrol does on arriving there.
#[derive(Clone, Copy)]
struct WaypointNode {
    at: (f32, f32, f32),
    orientation: f32,
    wait_ms: u32,
    wander_yd: f32,
    script_id: u32,
    special_path: u32,
}

fn waypoint_node(row: &Row, owner: impl std::fmt::Display) -> Result<WaypointNode> {
    let node = WaypointNode {
        at: (
            row.number("position_x")?,
            row.number("position_y")?,
            row.number("position_z")?,
        ),
        orientation: row.number("orientation")?,
        wait_ms: row.number("waittime")?,
        wander_yd: row.number("wander_distance")?,
        script_id: row.number("script_id")?,
        special_path: row.number("path_id")?,
    };
    anyhow::ensure!(
        [
            node.at.0,
            node.at.1,
            node.at.2,
            node.orientation,
            node.wander_yd
        ]
        .iter()
        .all(|n| n.is_finite()),
        "{owner}: invalid waypoint"
    );
    Ok(node)
}

/// The rows of `table` keyed by `key`, each owner's points in point order, as vmangos
/// `WaypointManager::Load` keeps them: a point whose script is missing is left out.
fn waypoint_paths(
    dump: &impl TableRows,
    table: &str,
    key: &str,
    movement_scripts: &HashSet<u32>,
) -> Result<BTreeMap<u64, BTreeMap<u32, WaypointNode>>> {
    let rejected = dump.skipped_ids("creature_movement_scripts")?;
    let mut paths = BTreeMap::<u64, BTreeMap<u32, WaypointNode>>::new();
    for row in dump.rows(table)?.iter() {
        let owner: u64 = row.number(key)?;
        let point: u32 = row.number("point")?;
        let mut node = waypoint_node(row, format_args!("{table} {owner} point {point}"))?;
        if rejected.contains(&node.script_id) {
            // Keep the route, but never start a previous import's relay.
            node.script_id = 0;
        } else if node.script_id != 0 && !movement_scripts.contains(&node.script_id) {
            continue;
        }
        anyhow::ensure!(
            paths
                .entry(owner)
                .or_default()
                .insert(point, node)
                .is_none(),
            "{table} {owner}: duplicate point {point}"
        );
    }
    Ok(paths)
}

/// ScriptMgr::LoadScriptWaypoints uses a separate namespace from command 60.
/// One-shot patrols set their home at the final included waypoint.
fn escort_waypoints(
    dump: &impl TableRows,
    spawns: &[CreatureSpawnRow],
    special: &BTreeMap<u64, BTreeMap<u32, WaypointNode>>,
    scripted: &mut Vec<crate::load::Row>,
) -> Result<()> {
    let escorts = [7998u32, 11625].map(|entry| {
        spawns
            .iter()
            .any(|spawn| spawn.1 == u64::from(entry))
            .then_some(entry)
    });
    // The troop leaders and bosses are summoned, so have no spawn of their own.
    let alterac = spawns.iter().any(|spawn| {
        matches!(
            spawn.1,
            12096 | 12097 | 13179..=13181 | 13236 | 13437..=13439 | 13441 | 13442 | 13577
        )
    });
    if alterac || escorts.iter().any(Option::is_some) {
        let rows = dump.rows("script_waypoint")?;
        let mut ordered = BTreeMap::new();
        for row in rows.iter() {
            let entry = row.number::<u32>("entry")?;
            let last = match entry {
                13179 => 74,
                13180 => 84,
                13181 => 97,
                13438 => 66,
                13439 => 76,
                13437 => 92,
                13441 => 81,
                13577 => 92,
                13446 => 48,
                13449 => 53,
                13442 => 49,
                13236 => 43,
                13419 => 21,
                13256 => 31,
                _ if escorts.contains(&Some(entry)) => u32::MAX,
                _ => continue,
            };
            let point = row.number::<u32>("pointid")?;
            if point > last || (!alterac && last != u32::MAX) {
                continue;
            }
            ordered.insert(
                (entry, point),
                (
                    row.number::<f32>("location_x")?,
                    row.number::<f32>("location_y")?,
                    row.number::<f32>("location_z")?,
                    row.number::<u32>("waittime")?,
                ),
            );
        }
        if escorts.contains(&Some(7998)) && !ordered.contains_key(&(7998, 1)) {
            // Emi's special path has the same stops. The native escort runs the cave-ins.
            if let Some(path) = special.get(&799801) {
                for (&point, node) in path {
                    let (x, y, z) = node.at;
                    ordered.insert((7998, point), (x, y, z, node.wait_ms));
                }
            }
        }
        for ((entry, point), (x, y, z, wait)) in ordered {
            let wait = if matches!((entry, point), (13446 | 13449 | 13441, 2) | (13577, 5)) {
                6000
            } else {
                wait
            };
            scripted.push(
                crate::load::Row::new()
                    .with("id", scripted.len() + 1)
                    .with("origin", 4u8)
                    .with("owner", entry)
                    .with("point", point)
                    .with("x", x)
                    .with("y", y)
                    .with("z", z)
                    .with("wait_ms", wait)
                    .with("orientation", 100.0f32)
                    .with("wander_yd", 0.0f32)
                    .with("script_id", 0u32)
                    .with("special_path", 0u32),
            );
        }
    }
    Ok(())
}

/// The waypoints of every spawn with waypoint movement: its own path, else its template's, as
/// vmangos `WaypointManager::GetDefaultPath`. A point reached by a special path walks that path's
/// points first, as `WaypointMovementGenerator::StartMove` moves by it.
fn waypoints(
    dump: &impl TableRows,
    spawns: &[CreatureSpawnRow],
    loads: &mut Vec<TableLoad>,
) -> Result<()> {
    let movement_scripts = dump
        .columns("creature_movement_scripts", &["id"])?
        .iter()
        .map(|row| row.number::<u32>("id"))
        .collect::<Result<HashSet<_>>>()?;
    let own = waypoint_paths(dump, "creature_movement", "id", &movement_scripts)?;
    let template = waypoint_paths(
        dump,
        "creature_movement_template",
        "entry",
        &movement_scripts,
    )?;
    let special = waypoint_paths(dump, "creature_movement_special", "id", &movement_scripts)?;
    // Command 60 can borrow a route from a different creature or start one on a summon.
    // Keep the three namespaces separate from paths which start automatically at spawn.
    let mut scripted = Vec::new();
    for (origin, paths) in [(1u8, &own), (2, &template), (3, &special)] {
        for (&owner, path) in paths {
            for (&point, node) in path {
                let (x, y, z) = node.at;
                scripted.push(
                    crate::load::Row::new()
                        .with("id", scripted.len() + 1)
                        .with("origin", origin)
                        .with("owner", u32::try_from(owner)?)
                        .with("point", point)
                        .with("x", x)
                        .with("y", y)
                        .with("z", z)
                        .with("wait_ms", node.wait_ms)
                        .with("orientation", node.orientation)
                        .with("wander_yd", node.wander_yd)
                        .with("script_id", node.script_id)
                        .with("special_path", node.special_path),
                );
            }
        }
    }
    escort_waypoints(dump, spawns, &special, &mut scripted)?;
    loads.push(TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_script_waypoint",
        scripted,
    ));
    let mut rows = Vec::new();
    for &(guid, entry, _, _, _, _, movement, _, _) in spawns {
        if !matches!(movement, 2 | 3) {
            continue;
        }
        let Some(path) = own.get(&guid).or_else(|| template.get(&entry)) else {
            continue;
        };
        let creature_guid = world_guid(entry, guid);
        let mut push = |point: u32, node: &WaypointNode| {
            let (x, y, z) = node.at;
            rows.push(
                crate::load::Row::new()
                    .with("id", rows.len() + 1)
                    .with("creature_guid", creature_guid)
                    .with("x", x)
                    .with("y", y)
                    .with("z", z)
                    .with("wait_ms", node.wait_ms)
                    .with("orientation", node.orientation)
                    .with("wander_yd", node.wander_yd)
                    .with("script_id", node.script_id)
                    .with("source_point", point),
            );
        };
        // CyclicMovementGenerator launches the position list as one loop. Waypoint
        // actions and special approach paths belong only to ordinary waypoints.
        if movement == 3 {
            if path.len() >= 2 {
                for (&point, node) in path {
                    push(
                        point,
                        &WaypointNode {
                            at: node.at,
                            wait_ms: 0,
                            orientation: 0.0,
                            wander_yd: 0.0,
                            script_id: 0,
                            special_path: 0,
                        },
                    );
                }
            }
            continue;
        }
        for (&point, node) in path {
            // The special path ends at the point, which the point's own row then stands for.
            // vmangos `MoveSplineInit::Launch` puts the creature's position in place of its first
            // point.
            let walked = special.get(&u64::from(node.special_path));
            for step in walked
                .into_iter()
                .flat_map(|path| path.values().skip(1).take(path.len().saturating_sub(2)))
            {
                push(
                    0,
                    &WaypointNode {
                        wait_ms: 0,
                        wander_yd: 0.0,
                        script_id: 0,
                        ..*step
                    },
                );
            }
            push(point, node);
        }
    }
    loads.push(TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_waypoint",
        rows,
    ));
    Ok(())
}

// Read only the target catalogues the selected lists use. Type 11 names only a database
// guid. Store its primary entry in the unused second parameter for indexed spawn lookups.
fn slot_target_param(
    dump: &(impl TableRows + ?Sized),
) -> impl FnMut(u8, u32, u32) -> Result<Option<u32>> + '_ {
    let mut spawns = None;
    let mut templates = None;
    move |kind, first, second| match kind {
        10 | 28 => {
            if templates.is_none() {
                templates = Some(
                    dump.columns("creature_template", &["entry"])?
                        .iter()
                        .map(|row| row.number::<u32>("entry"))
                        .collect::<Result<HashSet<_>>>()?,
                );
            }
            Ok(
                (second != 0 && templates.as_ref().is_some_and(|set| set.contains(&first)))
                    .then_some(second),
            )
        }
        11 => {
            if spawns.is_none() {
                spawns = Some(
                    dump.columns("creature", &["guid", "id"])?
                        .iter()
                        .map(|row| Ok((row.number::<u32>("guid")?, row.number::<u32>("id")?)))
                        .collect::<Result<HashMap<_, _>>>()?,
                );
            }
            let valid = 1..=lyracore_shared::guid::CREATURE_COMPONENT_MASK;
            Ok(spawns
                .as_ref()
                .and_then(|map| map.get(&first).copied())
                .filter(|entry| valid.contains(entry) && valid.contains(&first)))
        }
        22..=24 if first == 0 => Ok(None),
        24 if second == 0 => Ok(None),
        _ => Ok(Some(second)),
    }
}

/// The slot's `game_creature_spell_list_slot` row; `None` for a slot vmangos skips at load.
fn spell_list_slot(
    list: u32,
    slot: u8,
    spell: u32,
    range_index: u32,
    source: &Row,
    target_param: &mut impl FnMut(u8, u32, u32) -> Result<Option<u32>>,
    findings: &mut Findings,
) -> Result<Option<crate::load::Row>> {
    use lyracore_shared::creature_spell_list::{loaded_probability, select_flag, SlotTarget};

    let field = |name: &str| source.number::<u32>(&format!("{name}_{slot}"));
    let millis = |name: &str| {
        field(name)?
            .checked_mul(1000)
            .with_context(|| format!("creature_spells {list}: {name}_{slot} overflows"))
    };
    let cast_target = u8::try_from(field("castTarget")?)
        .with_context(|| format!("creature_spells {list}: castTarget_{slot}"))?;
    let cast_flags = u16::try_from(field("castFlags")?)
        .with_context(|| format!("creature_spells {list}: castFlags_{slot}"))?;
    let (param_1, param_2) = (field("targetParam1")?, field("targetParam2")?);
    let initial = (millis("delayInitialMin")?, millis("delayInitialMax")?);
    let repeat = (millis("delayRepeatMin")?, millis("delayRepeatMax")?);
    // vmangos `ScriptMgr::CheckScriptTargets` refuses a threat-list target with unknown flags.
    let unknown_select_flags = matches!(cast_target, 2..=7) && param_1 & !select_flag::ALL != 0;
    if unknown_select_flags || initial.0 > initial.1 || repeat.0 > repeat.1 {
        return Ok(None);
    }
    let Some(param_2) = target_param(cast_target, param_1, param_2)? else {
        return Ok(None);
    };
    if SlotTarget::of(cast_target, param_1, param_2) == SlotTarget::Unsupported {
        finding(
            findings,
            "creatures.spell-slot-target",
            format!("{list}:{slot}:{cast_target}"),
        );
    }
    let script: u32 = field("scriptId")?;
    // The EventAI compiler reports refused creature_spells_scripts by id.
    Ok(Some(
        crate::load::Row::new()
            .with("id", u64::from(list) * 8 + u64::from(slot) - 1)
            .with("list_id", list)
            .with("slot", slot)
            .with("spell_id", spell)
            .with("probability", loaded_probability(field("probability")?))
            .with("cast_target", cast_target)
            .with("target_param_1", param_1)
            .with("target_param_2", param_2)
            .with("cast_flags", cast_flags)
            .with("initial_min_ms", initial.0)
            .with("initial_max_ms", initial.1)
            .with("repeat_min_ms", repeat.0)
            .with("repeat_max_ms", repeat.1)
            .with("script_id", script)
            .with("range_index", range_index),
    ))
}

fn list_slots(
    list: u32,
    spells: &Row,
    ranges: &HashMap<u32, u32>,
    owner: &str,
    target_param: &mut impl FnMut(u8, u32, u32) -> Result<Option<u32>>,
    findings: &mut Findings,
) -> Result<Vec<crate::load::Row>> {
    let mut list_slots = Vec::new();
    for slot in 1..=lyracore_shared::creature_spell_list::SLOTS_PER_LIST {
        let spell: u32 = spells.number(&format!("spellId_{slot}"))?;
        if spell == 0 {
            continue;
        }
        let Some(&range_index) = ranges.get(&spell) else {
            finding(
                findings,
                "creatures.missing-spell",
                format!("{owner}:{spell}"),
            );
            continue;
        };
        list_slots.extend(spell_list_slot(
            list,
            slot,
            spell,
            range_index,
            spells,
            target_param,
            findings,
        )?);
    }
    Ok(list_slots)
}

/// Command 55 can name a list that no selected template starts with.
pub(crate) fn scripted_spell_lists(
    dump: &(impl TableRows + ?Sized),
    rows: &[Row],
    wanted: &BTreeSet<u32>,
    ranges: &HashMap<u32, u32>,
    findings: &mut Findings,
) -> Result<BTreeMap<u32, Vec<crate::load::Row>>> {
    let mut lists = BTreeMap::new();
    let mut target_param = slot_target_param(dump);
    for row in rows {
        let list = row.number::<u32>("entry")?;
        if list != 0 && wanted.contains(&list) {
            let slots = list_slots(
                list,
                row,
                ranges,
                &format!("list-{list}"),
                &mut target_param,
                findings,
            )?;
            if !slots.is_empty() {
                lists.insert(list, slots);
            }
        }
    }
    Ok(lists)
}

// Both Flat Cast tables are cleared and left empty: a row there outranks the entry's Spell List.
fn casts(
    dump: &impl TableRows,
    entries: &HashSet<u64>,
    plan: &mut DumpPlan,
    findings: &mut Findings,
) -> Result<()> {
    let ranges = dump
        .columns("spell_template", &["entry", "rangeIndex"])?
        .iter()
        .map(|r| Ok((r.number::<u32>("entry")?, r.number::<u32>("rangeIndex")?)))
        .collect::<Result<HashMap<_, _>>>()?;
    let mut wanted = BTreeSet::new();
    let columns = ["command", "datalong", "datalong2", "datalong3", "datalong4"];
    for table in std::iter::once("creature_ai_scripts")
        .chain(ScriptTable::ALL.map(ScriptTable::source_table))
    {
        for row in dump.columns(table, &columns)?.iter() {
            if row.number::<u32>("command")? == 55 {
                for name in &columns[1..] {
                    wanted.insert(row.number::<u32>(name)?);
                }
            }
        }
    }
    let lists = dump.rows("creature_spells")?;
    let mut slots = scripted_spell_lists(dump, &lists, &wanted, &ranges, findings)?;
    let mut target_param = slot_target_param(dump);
    let lists = lists
        .iter()
        .map(|r| Ok((r.number::<u32>("entry")?, r)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut links = Vec::new();
    for row in dump
        .columns("creature_template", &["entry", "spell_list_id"])?
        .iter()
    {
        let entry: u64 = row.number("entry")?;
        let list: u32 = row.number("spell_list_id")?;
        // The native escort already times Sleep and pauses it during the ritual.
        if !entries.contains(&entry) || list == 0 || (entry, list) == (3678, 36780) {
            continue;
        }
        let spells = lists
            .get(&list)
            .with_context(|| format!("creature {entry}: missing spell list {list}"))?;
        let list_slots = list_slots(
            list,
            spells,
            &ranges,
            &entry.to_string(),
            &mut target_param,
            findings,
        )?;
        if !list_slots.is_empty() {
            links.push(
                crate::load::Row::new()
                    .with("creature_entry", entry)
                    .with("list_id", list),
            );
            slots.insert(list, list_slots);
        }
    }
    let load = |table, rows| TableLoad::new(lyracore_package_delta::CAST_FAMILY, table, rows);
    plan.loads.extend([
        load("game_creature_cast", Vec::new()),
        load("game_creature_spell", Vec::new()),
        load("game_creature_spell_list", links),
        load(
            "game_creature_spell_list_slot",
            slots.into_values().flatten().collect(),
        ),
    ]);
    Ok(())
}

/// Refuse before the first write and name Operator creatures whose display IDs overlap the import.
pub(super) fn require_kept_display_ids_clear(
    loads: &[TableLoad],
    kept: impl FnOnce() -> Result<Vec<(u64, u32)>>,
) -> Result<()> {
    let Some(imported) = loads.iter().find(|load| {
        load.family == lyracore_package_delta::CREATURE_FAMILY
            && load.table == "game_creature_display"
    }) else {
        return Ok(());
    };
    let imported: HashSet<i128> = imported
        .rows
        .iter()
        .filter_map(|row| match row.get("id") {
            Some(crate::load::Value::Int(id)) => Some(*id),
            _ => None,
        })
        .collect();
    let creatures: BTreeSet<u32> = kept()?
        .into_iter()
        .filter(|(id, _)| imported.contains(&i128::from(*id)))
        .map(|(_, entry)| entry)
        .collect();
    anyhow::ensure!(
        creatures.is_empty(),
        "creatures reimport: display rows of Operator creatures {creatures:?} share ids with display rows this import writes. Set each creature's displays to an empty list with setCreatureDisplays, run this import, then set its displays again: the Operator Content API now numbers them above every imported id"
    );
    Ok(())
}

/// CreatureLinkingMgr resolves a GUID link before any template link, even if
/// the GUID link only controls combat. Only map-wide links use respawn state.
fn spawn_links(
    dump: &impl TableRows,
    spawns: &[CreatureSpawnRow],
    findings: &mut Findings,
) -> Result<TableLoad> {
    const IF_DEAD: u16 = 0x0400;
    const IF_ALIVE: u16 = 0x0800;
    let retained: HashMap<_, _> = spawns.iter().map(|s| (s.0, (s.1, s.8))).collect();
    let mut links = HashMap::new();
    for row in dump.rows("creature_linking")?.iter() {
        let guid = row.number::<u64>("guid")?;
        let master = row.number::<u64>("master_guid")?;
        let flags = row.number::<u16>("flag")?;
        let (Some(&(_, map)), Some(&(_, master_map))) =
            (retained.get(&guid), retained.get(&master))
        else {
            continue;
        };
        if map == master_map && guid != master && (1..0x8000).contains(&flags) {
            links.entry(guid).or_insert((master, flags));
        }
    }
    for row in dump.rows("creature_linking_template")?.iter() {
        let flags = row.number::<u16>("flag")?;
        if flags >= 0x8000 || flags & (IF_DEAD | IF_ALIVE) == 0 {
            continue;
        }
        let map = row.number::<i64>("map")?;
        let entry = row.number::<u64>("entry")?;
        let master_entry = row.number::<u64>("master_entry")?;
        if row.number::<u16>("search_range")? != 0 {
            finding(findings, "creatures.local-spawn-link", entry);
            continue;
        }
        let mut masters = spawns.iter().filter(|s| s.8 == map && s.1 == master_entry);
        let Some(master) = masters.next() else {
            continue;
        };
        if masters.next().is_some() {
            finding(findings, "creatures.ambiguous-spawn-master", master_entry);
            continue;
        }
        for spawn in spawns
            .iter()
            .filter(|s| s.8 == map && s.1 == entry && s.0 != master.0)
        {
            links.entry(spawn.0).or_insert((master.0, flags));
        }
    }
    let rows = spawns
        .iter()
        .filter_map(|spawn| {
            let &(master, flags) = links.get(&spawn.0)?;
            (flags & (IF_DEAD | IF_ALIVE) != 0).then(|| {
                crate::load::Row::new()
                    .with("source_guid", world_guid(spawn.1, spawn.0))
                    .with("master_guid", world_guid(retained[&master].0, master))
                    // CanSpawn tests IF_DEAD first when both bits are set.
                    .with("requires_ready", flags & IF_DEAD != 0)
            })
        })
        .collect();
    Ok(TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_spawn_link",
        rows,
    ))
}

/// The aggro bits of creature_linking: vmangos `DoCreatureLinkingEvent(LINKING_EVENT_AGGRO)`
/// sends a follower after its master's enemy (FLAG_AGGRO_ON_AGGRO) and a master after its
/// follower's (FLAG_TO_AGGRO_ON_AGGRO). Template links reach these only through a search range,
/// which the Module does not hold, so only GUID links are read.
fn aggro_links(dump: &impl TableRows, spawns: &[CreatureSpawnRow]) -> Result<TableLoad> {
    const AGGRO_ON_AGGRO: u16 = 0x0001;
    const TO_AGGRO_ON_AGGRO: u16 = 0x0002;
    let retained: HashMap<_, _> = spawns.iter().map(|s| (s.0, (s.1, s.8))).collect();
    let mut links = BTreeMap::new();
    for row in dump.rows("creature_linking")?.iter() {
        let guid = row.number::<u64>("guid")?;
        let master = row.number::<u64>("master_guid")?;
        let flags = row.number::<u16>("flag")?;
        let (Some(&(entry, map)), Some(&(master_entry, master_map))) =
            (retained.get(&guid), retained.get(&master))
        else {
            continue;
        };
        if map == master_map && guid != master && (1..0x8000).contains(&flags) {
            links
                .entry(guid)
                .or_insert((entry, master, master_entry, flags));
        }
    }
    let rows = links
        .into_iter()
        .filter(|(_, (_, _, _, flags))| flags & (AGGRO_ON_AGGRO | TO_AGGRO_ON_AGGRO) != 0)
        .map(|(guid, (entry, master, master_entry, flags))| {
            crate::load::Row::new()
                .with("source_guid", world_guid(entry, guid))
                .with("master_guid", world_guid(master_entry, master))
                .with("on_master_aggro", flags & AGGRO_ON_AGGRO != 0)
                .with("to_master_on_aggro", flags & TO_AGGRO_ON_AGGRO != 0)
        })
        .collect();
    Ok(TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_aggro_link",
        rows,
    ))
}

fn formations(
    dump: &impl TableRows,
    spawns: &[CreatureSpawnRow],
    findings: &mut Findings,
) -> Result<TableLoad> {
    // ALL_CREATURE_GROUP_OPTIONS, including the three group respawn triggers.
    const GROUP_OPTIONS: u32 = 0xff;
    const FORMATION_MOVE: u32 = 1;
    let retained: HashMap<_, _> = spawns.iter().map(|s| (s.0, (s.1, s.8))).collect();
    let mut options = HashMap::<u64, u32>::new();
    let mut members = BTreeMap::new();
    for row in dump.rows("creature_groups")?.iter() {
        let member = row.number::<u64>("member_guid")?;
        let leader = row.number::<u64>("leader_guid")?;
        let (Some(&(entry, map)), Some(&(leader_entry, leader_map))) =
            (retained.get(&member), retained.get(&leader))
        else {
            continue;
        };
        if map != leader_map {
            continue;
        }
        let leader_guid = world_guid(leader_entry, leader);
        // A leader belongs to its group even without an explicit self row.
        // LoadCreatureGroup takes the first group in leader GUID order. Spawns
        // 88473 and 88474 name each other as leader in the World Source.
        let mut register = |source, distance, angle, moves| {
            let slot = members
                .entry(source)
                .or_insert((leader_guid, distance, angle, moves));
            if leader_guid < slot.0 {
                *slot = (leader_guid, distance, angle, moves);
            }
        };
        register(leader_guid, 0.0, 0.0, false);
        if member == leader {
            continue;
        }
        let distance = row.number::<f32>("dist")?;
        let angle = row.number::<f32>("angle")?;
        if !distance.is_finite() || distance < 0.0 || !angle.is_finite() {
            finding(findings, "creatures.invalid-formation-offset", member);
            continue;
        }
        // CreatureGroup::AddMember accumulates options across the whole group.
        let flags = row.number::<u32>("flags")?;
        *options.entry(leader_guid).or_default() |= flags & GROUP_OPTIONS;
        register(
            world_guid(entry, member),
            distance,
            angle,
            flags & FORMATION_MOVE != 0,
        );
    }
    let rows = members
        .into_iter()
        .map(|(source, (leader, distance, angle, moves))| {
            crate::load::Row::new()
                .with("source_guid", source)
                .with("leader_guid", leader)
                .with("distance", distance)
                .with("angle", angle)
                .with("options", options.get(&leader).copied().unwrap_or_default())
                .with("respawn_in_formation", moves)
        })
        .collect();
    Ok(TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_formation",
        rows,
    ))
}

/// Creature templates and EventAI broadcasts must agree about scripted speakers.
/// These summons have no local placement to bring them into a scoped import.
pub(super) fn include_summoned_speakers(entries: &mut HashSet<u64>) {
    if entries.contains(&6248) {
        entries.extend([6240, 6238]);
    }
    if entries.contains(&14536) {
        entries.insert(14530);
    }
    if entries.contains(&14530) {
        entries.insert(14761);
    }
    u2_b_creatures::include_route_summons(entries);
    if entries.contains(&16421) || entries.contains(&16995) {
        entries.extend([16382, 16394, 16383, 16379]);
    }
    if entries.contains(&14502) {
        entries.extend([14504, 14506]);
    }
    if entries.contains(&14494) {
        entries.extend([14484, 14485, 14486, 14489]);
    }
    if entries.contains(&10440) {
        entries.extend([10387, 10516, 10439, 10394, 11030, 11197, 10697]);
    }
    if entries.contains(&16164) || entries.contains(&16449) {
        entries.extend([16420, 16419]);
    }
    for (leader, summon) in [
        (13179, 14943),
        (13180, 14944),
        (13181, 14945),
        (13438, 14946),
        (13437, 14947),
        (13439, 14948),
        (13236, 13256),
        (13442, 13419),
        (12096, 13446),
        (12097, 13449),
    ] {
        if entries.contains(&leader) {
            entries.insert(summon);
        }
    }
    if entries.contains(&12096) {
        entries.extend(13524..=13527);
    }
    if entries.contains(&12097) {
        entries.extend(13528..=13531);
    }
    if entries.contains(&13441) {
        entries.insert(13440);
    }
    if entries.contains(&13577) {
        entries.insert(13576);
    }
    for (guard, first) in [
        (13089, 13534),
        (13097, 13537),
        (13099, 13540),
        (13081, 13543),
        (13096, 13546),
        (13087, 13549),
        (13080, 13552),
        (13098, 13555),
    ] {
        if entries.contains(&guard) {
            entries.extend(first..first + 3);
        }
    }
    // The invisible trigger is the sole permanent actor at the Crystalline Tear.
    if entries.contains(&15454) || entries.contains(&15381) {
        entries.extend([
            15378, 15379, 15380, 15381, 15382, 15414, 15421, 15422, 15423, 15424,
        ]);
    }
    if entries.contains(&11625) {
        entries.extend([11626, 11564, 4677, 4684, 4676, 12977, 12976]);
    }
    if entries.contains(&10812) {
        entries.extend([10813, 10390, 10391]);
    }
    if entries.contains(&10162) {
        entries.insert(11583); // Victor Nefarius summons Nefarian.
    }
    if [
        14494, 14527, 14529, 14530, 14531, 14533, 14534, 14535, 14536,
    ]
    .iter()
    .any(|entry| entries.contains(entry))
    {
        entries.insert(14503);
    }
    if entries.contains(&3975) {
        entries.extend([6575]);
    }
    if entries.contains(&4962) {
        entries.insert(4971);
    }
    if entries.contains(&3692) {
        entries.insert(3695);
    }
    if entries.contains(&9023) {
        entries.insert(9682); // Jail Break! changes escorts in the supply room.
    }
    if entries.contains(&12920) {
        entries.extend([12923, 12924, 12925]);
    }
    if entries.contains(&12939) {
        entries.extend([12936, 12937, 12938]);
    }
}

/// Include summoned creatures even when they have no world spawn in the slice.
fn include_scripted_summons(entries: &mut HashSet<u64>) {
    if entries.contains(&10363) {
        entries.extend([10601, 10602, 10584]); // Challenge to Urok.
        entries.extend([10258, 10683, 10264]); // Father Flame waves and Solakar.
    }
    if entries.contains(&11492) {
        entries.insert(11460);
    }
    if entries.contains(&11583) {
        entries.insert(14668); // Nefarian's Warlock class call casts Summon Infernals twice.
    }
    if entries.contains(&15878) {
        entries.extend([15743, 15744]);
    }
    if entries.contains(&15370) || entries.contains(&15514) {
        entries.insert(15521);
    }
    // The Naxxramas bosses create these creatures directly, without spawn rows.
    if entries.contains(&15990) {
        entries.extend([16427, 16428, 16429, 16441]);
    }
    if entries.contains(&15928) {
        entries.extend([15929, 15930, 16218]);
    }
    if entries.contains(&16061) {
        entries.insert(16803);
    }
    if entries.contains(&15952) {
        entries.insert(16486);
    }
    // Outdoor necropolis health helpers need a summoned Mouth even outside the capitals.
    if entries.contains(&16421) {
        entries.insert(16995);
    }
    if entries.contains(&13282) {
        entries.insert(13456);
    }
    if entries.contains(&12225) {
        entries.insert(13743);
    }
    if entries.contains(&4832) {
        entries.extend([4825, 4978, 4815, 4977]);
    }
    if entries.contains(&10646) {
        entries.insert(10758);
    }
    if entries.contains(&10427) {
        entries.insert(4107);
    }
    if entries.contains(&9520) {
        entries.extend([9522, 9605, 7042, 7046, 9538, 9539]);
    }
    if entries.contains(&9598) {
        entries.extend([7138, 7139]);
    }
    if entries.contains(&11016) {
        entries.extend([9862, 11018, 11141]);
    }
    if entries.contains(&1379) {
        entries.insert(2149);
    }
    if entries.contains(&3439) {
        entries.extend([3282, 3451]);
    }
    if entries.contains(&2610) {
        entries.extend([2595, 2596]);
    }
    if entries.contains(&2768) {
        entries.insert(2776);
    }
    if entries.contains(&7780) {
        entries.extend([2691, 2694]);
    }
    if entries.contains(&3693) {
        entries.extend([3694]);
    }
    if entries.contains(&2917) {
        entries.extend([2158, 2159, 2160]);
    }
    if entries.contains(&3692) {
        entries.extend([2170, 2171, 2237]);
    }
    if entries.contains(&6182) {
        entries.extend([6180]);
    }
    if entries.contains(&12818) {
        entries.extend([3921, 3922, 3926]);
    }
    if entries.contains(&4484) {
        entries.extend([3879, 3893, 3898, 3899, 3900]);
    }
    if entries.contains(&1449) {
        entries.extend([1511, 1514, 1516]);
    }
    if entries.contains(&12296) || entries.contains(&12298) {
        // The caster's team determines the cured entry, regardless of species.
        entries.extend([12297, 12299]);
    }
    if entries.contains(&2164) {
        entries.extend([11836]);
    }
    if entries.contains(&4961) {
        entries.extend([4969]);
    }
    if entries.contains(&15931) {
        entries.extend([16363]);
    }
    if entries.contains(&12277) {
        entries.extend([4659, 4660, 4655]);
    }
    if entries.contains(&12858) {
        entries.extend([12860, 12896, 12897]);
    }
    if entries.contains(&11152) {
        entries.extend([11075, 11076, 11077, 11078]);
    }
    if entries.contains(&14507) {
        entries.extend([14877, 14884]);
    }
    if entries.contains(&9033) {
        entries.extend([8901, 8894]);
    }
    if entries.contains(&8400) {
        entries.extend([8421, 8391]);
    }
    if entries.contains(&4276) {
        entries.extend([3998, 4001, 4003]);
    }
    if entries.contains(&268) {
        entries.insert(412);
    }
    if entries.contains(&412) {
        entries.extend([1001, 1000, 1100, 1099, 1098, 1101, 1203, 1204]);
    }
    if entries.contains(&7998) {
        entries.extend([6206, 6207, 7361, 6215]);
    }
    if entries.contains(&3678) {
        entries.extend([3636, 5755, 5762, 5763, 3654]);
    }
    if entries.contains(&4508) {
        entries.insert(4514);
    }
    if entries.contains(&11832) {
        entries.extend([15362, 15491, 15629, 15633, 15634]);
    }
    if entries.contains(&8516) {
        entries.extend([8611, 7333, 7329, 7335, 7356]);
    }
    if (14887..=14890).any(|entry| entries.contains(&entry)) {
        entries.insert(15224);
    }
    for (dragon, summon) in [(14887, 15260), (14888, 15261), (14890, 15302)] {
        if entries.contains(&dragon) {
            entries.insert(summon);
        }
    }
    if entries.contains(&7607) {
        entries.extend([7789, 7787, 8876, 7788, 8877, 7275, 7796]);
    }
    if entries.contains(&8127) {
        entries.extend([8138, 8156]);
    }
    if entries.contains(&7271) || entries.contains(&7785) {
        entries.extend([7785, 7786]);
    }
}

fn include_summon_templates(dump: &impl TableRows, entries: &mut HashSet<u64>) -> Result<()> {
    include_scripted_summons(entries);
    let columns = [
        "effect1",
        "effect2",
        "effect3",
        "effectMiscValue1",
        "effectMiscValue2",
        "effectMiscValue3",
        "entry",
    ];
    for row in dump.columns("spell_template", &columns)?.iter() {
        for (effect, misc) in columns[..3].iter().zip(&columns[3..6]) {
            let kind = row.number::<u32>(effect)?;
            if matches!(kind, 41 | 42 | 73 | 74 | 76 | 87..=90 | 97) {
                if let Ok(entry @ 1..) = u32::try_from(row.number::<i64>(misc)?) {
                    if kind == 76 {
                        if (row.number::<u32>("entry")?, entry) == (19588, 177746) {
                            entries.insert(11560);
                        }
                        continue;
                    }
                    // The dependency walk reads the base table before spell_effect_mod.
                    if kind == 74
                        && (row.number::<u32>("entry")?, entry) != (13166, 8836)
                        && lyracore_shared::spell::unslotted_totem(row.number("entry")?)
                            != Some(entry)
                    {
                        continue;
                    }
                    if kind == 97
                        && lyracore_importer::spell_kind::effect_kind_by_misc_value(97, entry)
                            .is_none()
                    {
                        continue;
                    }
                    if kind == 41
                        && crate::spell::festival_focus(entry).is_none()
                        && !matches!(
                            (row.number::<u32>("entry")?, entry),
                            (4981, 2983) | (25003, 16121) | (16031, 10290)
                        )
                    {
                        continue;
                    }
                    if kind == 42 {
                        let spell = row.number("entry")?;
                        if crate::vmangos_spell::dummy_entry(spell) != Some(entry)
                            && lyracore_shared::spell::companion_entry(spell) != Some(entry)
                            && !matches!((spell, entry), (6251, 11199) | (15092..=15094, 8996))
                        {
                            continue;
                        }
                    }
                    if entry == 10290 {
                        entries.extend([6557, 9621]);
                    }
                    entries.insert(u64::from(entry));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let mut findings = Findings::new();
    let mut entries = vmangos_creature_entries(dump, args)?;
    let mut plan = DumpPlan::default();
    if args.family.as_deref() == Some("casts") {
        casts(dump, &entries, &mut plan, &mut findings)?;
    } else {
        if !args
            .world_profile
            .is_some_and(WorldImportProfile::imports_all_templates)
        {
            // GuardMgr summons without an authored spawn or summon spell.
            let posts = lyracore_shared::guard_posts::GUARD_POSTS;
            let guards: HashSet<u64> = posts
                .iter()
                .flat_map(|&(_, a, h)| [a, h])
                .filter(|&id| id != 0)
                .map(u64::from)
                .collect();
            let mut callers = false;
            let mut available = Vec::new();
            for row in dump
                .columns("creature_template", &["entry", "static_flags1"])?
                .iter()
            {
                let id = row.number::<u64>("entry")?;
                if entries.contains(&id) && row.number::<u32>("static_flags1")? & 0x0800_0000 != 0 {
                    callers = true;
                }
                if guards.contains(&id) {
                    available.push(id);
                }
            }
            if callers {
                entries.extend(available);
            }
            include_summon_templates(dump, &mut entries)?;
        }
        let loads = creature_population::script_loads(dump)?;
        let population = creature_population::collect_with_loads(dump, &args.scope, &loads)?;
        entries.extend(
            population
                .spawns
                .iter()
                .filter(|row| loads.contains(&row.0))
                .map(|row| row.1),
        );
        let appearance = templates(
            dump,
            &entries,
            &population.referenced_entries,
            args.dbc.as_deref(),
            &mut plan.loads,
            &mut findings,
        )?;
        waypoints(dump, &population.spawns, &mut plan.loads)?;
        plan.loads.extend(population.loads());
        plan.loads
            .push(spawn_links(dump, &population.spawns, &mut findings)?);
        plan.loads.push(aggro_links(dump, &population.spawns)?);
        let retained = population
            .spawns
            .iter()
            .map(|s| s.0)
            .collect::<HashSet<_>>();
        let rests = spawn_rests(dump, &retained, &mut findings)?;
        spawn_appearance::apply(
            &population.spawns,
            &rests,
            &appearance,
            &mut plan.loads,
            &mut findings,
        );
        unheld_rest_aura_findings(dump, &entries, &retained, &mut findings)?;
        plan.spawns = Some(spawn_load(&population.spawns, &rests));
        plan.loads
            .push(formations(dump, &population.spawns, &mut findings)?);
        for table in [
            "pool_template",
            "pool_creature",
            "pool_creature_template",
            "pool_pool",
        ] {
            for row in dump.rows(table)?.iter() {
                if row.number::<u32>("flags")? != 0 {
                    finding(
                        &mut findings,
                        "creatures.pool-flags",
                        format!(
                            "{table}:{}",
                            row.raw(if table == "pool_template" {
                                "entry"
                            } else if table == "pool_pool" {
                                "pool_id"
                            } else if table == "pool_creature" {
                                "guid"
                            } else {
                                "id"
                            })?
                        ),
                    );
                }
            }
        }
    }
    let family = if args.family.as_deref() == Some("casts") {
        "casts"
    } else {
        "creatures"
    };
    plan.stamps = vec![(
        family,
        crate::load::row_count(plan.spawns.as_slice()) + crate::load::row_count(&plan.loads),
    )];
    plan.world_source_manifest = Some(serde_json::to_string_pretty(&serde_json::json!({
        "format_version": 1, "source": "vmangos", "family": family, "patch": 10, "client_build": 5875,
        "findings": findings.into_iter().map(|(code, keys)| serde_json::json!({"code": code, "classification": "unsupported", "occurrences": keys.len(), "source_ids": keys})).collect::<Vec<_>>()
    }))?);
    Ok(plan)
}

#[path = "spawn_appearance.rs"]
mod spawn_appearance;
#[path = "u2_b_creatures.rs"]
mod u2_b_creatures;

#[cfg(test)]
#[path = "u2_c.rs"]
mod u2_c;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_source::{Cell, TableBuilder};

    fn numbers(table: &str, fields: &[(&str, &str)]) -> Row {
        let mut builder = TableBuilder::new(table, fields.iter().map(|(name, _)| name.to_string()));
        builder
            .push(
                fields
                    .iter()
                    .map(|(_, value)| Cell::Number((*value).into()))
                    .collect(),
            )
            .unwrap();
        builder.finish().remove(0)
    }

    pub(super) fn template_source() -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let fields = "entry patch unit_class level_min level_max health_multiplier damage_multiplier armor_multiplier mana_multiplier damage_variance static_flags1 static_flags2 display_total_probability display_id1 display_probability1 display_scale1 display_id2 display_probability2 display_scale2 display_id3 display_probability3 display_scale3 display_id4 display_probability4 display_scale4 faction npc_flags type pet_family rank base_attack_time gold_min gold_max pickpocket_loot_id skinning_loot_id trainer_type trainer_class spawn_spell_id totem_spell_id immunity_flags mechanic_immune_mask school_immune_mask flags_extra call_for_help_range equipment_id civilian racial_leader pet_spell_list_id mount_display_id damage_school fire_res nature_res frost_res shadow_res arcane_res";
        let columns = fields
            .split_whitespace()
            .map(|name| format!("{name} INTEGER DEFAULT 0"))
            .collect::<Vec<_>>()
            .join(",");
        connection.execute_batch(&format!("CREATE TABLE creature_template ({columns}, speed_run REAL DEFAULT 1.14286, speed_walk REAL DEFAULT 1, detection_range REAL DEFAULT 20, inhabit_type INTEGER DEFAULT 3, name TEXT DEFAULT '', subname TEXT DEFAULT '', script_name TEXT DEFAULT '', ai_name TEXT DEFAULT '', auras TEXT DEFAULT '', xp_multiplier REAL DEFAULT 1, leash_range REAL DEFAULT 0, PRIMARY KEY (entry,patch));
            INSERT INTO creature_template (entry,patch,unit_class,level_min,level_max,health_multiplier,damage_multiplier,armor_multiplier,display_id1,faction,rank,base_attack_time) VALUES (5090042,10,1,10,10,1,1,1,100,35,3,2000);
            CREATE TABLE creature_ai_events (creature_id INTEGER,action1_script INTEGER,action2_script INTEGER,action3_script INTEGER);
            CREATE TABLE creature_ai_scripts (id INTEGER,command INTEGER,datalong INTEGER,datalong2 INTEGER);
            CREATE TABLE creature_display_info_addon (display_id INTEGER, build INTEGER, gender INTEGER, display_id_other_gender INTEGER, bounding_radius REAL DEFAULT 0.389, combat_reach REAL DEFAULT 1.5, speed_run REAL DEFAULT 1.14286, speed_walk REAL DEFAULT 1, PRIMARY KEY(display_id,build));
            CREATE TABLE creature_classlevelstats (class INTEGER, level INTEGER, health REAL, melee_damage REAL, armor REAL, mana INTEGER DEFAULT 0, intellect INTEGER DEFAULT 1, spirit INTEGER DEFAULT 1, agility INTEGER DEFAULT 1);
            INSERT INTO creature_classlevelstats (class,level,health,melee_damage,armor) VALUES (1,10,100,20,50);
            CREATE TABLE creature_equip_template (entry INTEGER, probability INTEGER DEFAULT 1, item1 INTEGER DEFAULT 0, item2 INTEGER DEFAULT 0, item3 INTEGER DEFAULT 0, patch_min INTEGER DEFAULT 0, patch_max INTEGER DEFAULT 10, PRIMARY KEY (entry,item1,item2,item3));
            CREATE TABLE item_template (entry INTEGER, patch INTEGER DEFAULT 0, inventory_type INTEGER, PRIMARY KEY (entry,patch));")).unwrap();
        WorldSource::fixture(connection)
    }

    #[test]
    fn scoped_creatures_include_totems_from_all_three_spell_effects() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));
             INSERT INTO spell_template VALUES (1,5875,87,88,89,2523,3579,3527),
             (2,5875,90,74,0,6112,22,33), (4071,5875,42,0,0,2673,0,0), (5200,5875,42,0,0,636,0,0),
             (15092,5875,42,64,64,8996,0,0), (23012,5875,97,0,0,14444,0,0),
             (23013,5875,97,0,0,14305,0,0), (27570,5875,97,0,0,16085,0,0), (30152,5875,97,0,0,17254,0,0);",
        );
        let mut entries = HashSet::from([416, 16421]);
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(
            entries,
            HashSet::from([
                416, 2523, 3579, 3527, 6112, 2673, 8996, 14444, 14305, 16085, 16421, 16995, 17254
            ])
        );
    }

    #[test]
    fn grark_imports_three_ambushes_and_both_outro_speakers() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        let mut entries = HashSet::from([9520]);
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(
            entries,
            HashSet::from([9520, 9522, 9605, 7042, 7046, 9538, 9539])
        );
    }

    #[test]
    fn thousand_needles_escorts_import_only_their_own_ambushers() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        for (escort, attacker) in [(10646, 10758), (10427, 4107)] {
            let mut entries = HashSet::from([escort]);
            include_summon_templates(&source, &mut entries).unwrap();
            assert_eq!(entries, HashSet::from([escort, attacker]));
        }
    }

    #[test]
    fn felwood_escorts_include_only_their_own_ambushes_and_transformations() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        let mut arei = HashSet::from([9598]);
        include_summon_templates(&source, &mut arei).unwrap();
        assert_eq!(arei, HashSet::from([9598, 7138, 7139]));
        let mut rescue = HashSet::from([11016]);
        include_summon_templates(&source, &mut rescue).unwrap();
        assert_eq!(rescue, HashSet::from([11016, 9862, 11018, 11141]));
    }

    #[test]
    fn scoped_inducing_vision_includes_only_its_wild_summon() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));
             INSERT INTO spell_template VALUES (4981,4222,41,41,0,2983,2984,0),
             (4982,4222,41,0,0,2985,0,0);",
        );
        let mut entries = HashSet::new();
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(entries, HashSet::from([2983]));
    }

    #[test]
    fn a_scoped_piznik_import_includes_all_three_windshear_templates() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        let mut entries = HashSet::from([4276]);
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(entries, HashSet::from([4276, 3998, 4001, 4003]));
    }

    #[test]
    fn alterac_includes_summoned_speakers_and_all_three_guard_upgrades() {
        let mut entries = HashSet::from([13179, 13438, 13236, 13442, 13089]);
        include_summoned_speakers(&mut entries);
        for entry in [14943, 14946, 13256, 13419, 13534, 13535, 13536] {
            assert!(entries.contains(&entry));
        }
        assert!(!entries.contains(&13537));
    }

    #[test]
    fn naxxramas_summons_follow_their_own_boss() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        for (boss, expected) in [
            (15990, HashSet::from([15990, 16427, 16428, 16429, 16441])),
            (15928, HashSet::from([15928, 15929, 15930, 16218])),
            (16061, HashSet::from([16061, 16803])),
            (15952, HashSet::from([15952, 16486])),
        ] {
            let mut entries = HashSet::from([boss]);
            include_summon_templates(&source, &mut entries).unwrap();
            assert_eq!(entries, expected);
        }
    }

    #[test]
    fn maraudon_imports_only_the_present_boss_summons() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        for (boss, add) in [(13282, 13456), (12225, 13743)] {
            let mut entries = HashSet::from([boss]);
            include_summon_templates(&source, &mut entries).unwrap();
            assert_eq!(entries, HashSet::from([boss, add]));
        }
    }

    #[test]
    fn scoped_nightmare_dragons_include_their_own_combat_summons() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        for (dragon, summon) in [
            (14887, 15260),
            (14888, 15261),
            (14889, 15224),
            (14890, 15302),
        ] {
            let mut entries = HashSet::from([dragon]);
            include_summon_templates(&source, &mut entries).unwrap();
            assert_eq!(entries, HashSet::from([dragon, summon, 15224]));
        }
    }

    #[test]
    fn summoned_speakers_follow_only_their_own_encounters() {
        for (entry, expected) in [
            (
                15454,
                HashSet::from([
                    15454, 15378, 15379, 15380, 15381, 15382, 15414, 15421, 15422, 15423, 15424,
                ]),
            ),
            (3975, HashSet::from([3975, 6575])),
            (9023, HashSet::from([9023, 9682])),
            (4962, HashSet::from([4962, 4971])),
            (3692, HashSet::from([3692, 3695])),
            (12920, HashSet::from([12920, 12923, 12924, 12925])),
            (12939, HashSet::from([12939, 12936, 12937, 12938])),
            (10812, HashSet::from([10812, 10813, 10390, 10391])),
            (10162, HashSet::from([10162, 11583])),
            (
                14494,
                HashSet::from([14494, 14484, 14485, 14486, 14489, 14503]),
            ),
            (16449, HashSet::from([16449, 16420, 16419])),
            (
                10440,
                HashSet::from([10440, 10387, 10516, 10439, 10394, 11030, 11197, 10697]),
            ),
            (6248, HashSet::from([6248, 6240, 6238])),
            (14536, HashSet::from([14536, 14530, 14761, 14503])),
            (14531, HashSet::from([14531, 14503])),
            (14532, HashSet::from([14532])),
        ] {
            let mut entries = HashSet::from([entry]);
            include_summoned_speakers(&mut entries);
            assert_eq!(entries, expected);
        }
    }

    #[test]
    fn escort_summons_stay_in_their_own_scope() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        for (escort, expected) in [
            (
                268,
                HashSet::from([268, 412, 1001, 1000, 1100, 1099, 1098, 1101, 1203, 1204]),
            ),
            (
                412,
                HashSet::from([412, 1001, 1000, 1100, 1099, 1098, 1101, 1203, 1204]),
            ),
            (1379, HashSet::from([1379, 2149])),
            (3439, HashSet::from([3439, 3282, 3451])),
            (8400, HashSet::from([8400, 8421, 8391])),
            (3693, HashSet::from([3693, 3694])),
            (2917, HashSet::from([2917, 2158, 2159, 2160])),
            (3692, HashSet::from([3692, 2170, 2171, 2237])),
            (6182, HashSet::from([6182, 6180])),
            (12818, HashSet::from([12818, 3921, 3922, 3926])),
            (4484, HashSet::from([4484, 3879, 3893, 3898, 3899, 3900])),
            (1449, HashSet::from([1449, 1511, 1514, 1516])),
            (11492, HashSet::from([11492, 11460])),
            (11583, HashSet::from([11583, 14668])),
            (12296, HashSet::from([12296, 12297, 12299])),
            (12298, HashSet::from([12298, 12297, 12299])),
            (2164, HashSet::from([2164, 11836])),
            (4961, HashSet::from([4961, 4969])),
            (15931, HashSet::from([15931, 16363])),
            (12277, HashSet::from([12277, 4659, 4660, 4655])),
            (12858, HashSet::from([12858, 12860, 12896, 12897])),
            (11152, HashSet::from([11152, 11075, 11076, 11077, 11078])),
            (14507, HashSet::from([14507, 14877, 14884])),
            (9033, HashSet::from([9033, 8901, 8894])),
            (3465, HashSet::from([3465])),
            (2610, HashSet::from([2610, 2595, 2596])),
            (2768, HashSet::from([2768, 2776])),
            (7780, HashSet::from([7780, 2691, 2694])),
            (
                11832,
                HashSet::from([11832, 15362, 15491, 15629, 15633, 15634]),
            ),
            (3678, HashSet::from([3678, 3636, 5755, 5762, 5763, 3654])),
            (4508, HashSet::from([4508, 4514])),
            (8516, HashSet::from([8516, 8611, 7333, 7329, 7335, 7356])),
        ] {
            let mut entries = HashSet::from([escort]);
            include_summon_templates(&source, &mut entries).unwrap();
            assert_eq!(entries, expected);
        }
    }

    #[test]
    fn kelris_imports_all_four_shrine_waves_without_static_spawns() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        let mut entries = HashSet::from([4832]);
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(entries, HashSet::from([4832, 4825, 4978, 4815, 4977]));
    }

    #[test]
    fn zulfarrak_scoped_templates_include_all_three_waves_broodlings_and_ward_children() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_template (entry INTEGER, build INTEGER, effect1 INTEGER,
             effect2 INTEGER, effect3 INTEGER, effectMiscValue1 INTEGER, effectMiscValue2 INTEGER,
             effectMiscValue3 INTEGER, PRIMARY KEY(entry, build));",
        );
        let mut entries = HashSet::from([7607, 8127, 7271]);
        include_summon_templates(&source, &mut entries).unwrap();
        assert_eq!(
            entries,
            HashSet::from([
                7607, 8127, 7271, 7787, 7788, 7789, 8876, 8877, 7275, 7796, 8138, 8156, 7785, 7786
            ])
        );
    }

    fn script_template_source() -> WorldSource {
        let source = template_source();
        let connection = source.fixture_connection();
        for table in ScriptTable::ALL {
            connection
                .execute_batch(&format!(
                    "CREATE TABLE {} (command INTEGER,datalong INTEGER,datalong2 INTEGER);",
                    table.source_table()
                ))
                .unwrap();
        }
        source
    }

    #[test]
    fn dungeon_chests_include_their_summons_without_static_spawns() {
        let source = script_template_source();
        source
            .fixture_connection()
            .execute_batch(
                "CREATE TABLE creature (guid INTEGER, patch_min INTEGER, patch_max INTEGER);",
            )
            .unwrap();
        for map in ["48", "429", "349"] {
            let args = crate::cli::world_import_args(["--dump", "fixture.sqlite", "--map", map]);
            let entries = vmangos_creature_entries(&source, &args).unwrap();
            assert_eq!(entries.contains(&12876), map == "48");
            assert_eq!(entries.contains(&14351), map == "429");
        }
    }

    #[test]
    fn vmangos_spawn_choices_and_dependencies_stop_at_the_first_zero() {
        let source = script_template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("CREATE TABLE creature (guid INTEGER, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, spawn_flags INTEGER, map INTEGER, position_x REAL, position_y REAL, position_z REAL, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (1,5090042,0,5090043,0,0,0,0,1,2,3,0,10),(2,0,5090044,0,0,0,0,0,1,2,3,0,10);").unwrap();
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--map",
            "1",
            "--include-map",
            "0",
        ]);
        let entries = vmangos_creature_entries(&source, &args).unwrap();
        assert!(entries.contains(&9937));
        assert!(entries.contains(&5090042));
        assert!(!entries.contains(&5090043));
        assert!(!entries.contains(&5090044));
    }

    #[test]
    fn torek_has_three_raiders_but_the_warsong_outrider_has_no_follower() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER, dist REAL, angle REAL, flags INTEGER);
             INSERT INTO creature_groups VALUES (32373,32378,3,3.14,15),(32373,32379,3,3.927,15),
             (32373,32380,3,2.356,15),(52348,52348,150.335,6.11221,1);"
        );
        let spawns = [
            (32373, 12858),
            (32378, 12859),
            (32379, 12859),
            (32380, 12859),
            (52348, 12864),
        ]
        .map(|(guid, entry)| (guid, entry, 0.0, 0.0, 0.0, 0.0, 2, 120, 1));
        let load = formations(&source, &spawns, &mut Findings::new()).unwrap();
        assert_eq!(load.rows.len(), 5);
        for (guid, entry, ..) in spawns {
            let source = i128::from(world_guid(entry, guid));
            let row = load
                .rows
                .iter()
                .find(|r| int(r, "source_guid") == source)
                .unwrap();
            let solo = entry == 12864;
            assert_eq!(
                int(row, "leader_guid"),
                if solo {
                    source
                } else {
                    i128::from(world_guid(12858, 32373))
                }
            );
            assert_eq!(int(row, "options"), if solo { 0 } else { 15 });
            assert_eq!(
                row.get("respawn_in_formation"),
                Some(&crate::load::Value::Bool(entry == 12859))
            );
        }
    }

    #[test]
    fn formation_options_apply_to_retained_members_on_the_leaders_map() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER, dist REAL, angle REAL, flags INTEGER);
             INSERT INTO creature_groups VALUES (1,2,3,-1.25,2),(1,3,5,0,11),(1,1,0,0,1),
               (1,4,2,0,1),(1,99,2,0,1),(5,6,1,0,80),(5,7,1,0,160),(99,7,1,0,1),(8,9,1,0,6);"
        );
        let spawns: Vec<_> = (1..=9)
            .map(|guid| {
                (
                    guid,
                    100 + guid,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0,
                    60,
                    i64::from(guid == 4),
                )
            })
            .collect();
        let load = formations(&source, &spawns, &mut Findings::new()).unwrap();
        assert_eq!(load.rows.len(), 8);
        for (row, guid) in load.rows.iter().zip([1, 2, 3, 5, 6, 7, 8, 9]) {
            let leader = if guid < 5 {
                1
            } else if guid < 8 {
                5
            } else {
                8
            };
            assert_eq!(
                int(row, "source_guid"),
                i128::from(world_guid(100 + guid, guid))
            );
            assert_eq!(
                int(row, "leader_guid"),
                i128::from(world_guid(100 + leader, leader))
            );
            assert_eq!(
                row.get("respawn_in_formation"),
                Some(&crate::load::Value::Bool(guid == 3))
            );
            assert_eq!(
                int(row, "options"),
                match leader {
                    1 => 11,
                    5 => 0xf0,
                    _ => 6,
                }
            );
        }
        assert_eq!(
            load.rows[1].get("angle"),
            Some(&crate::load::Value::Float(-1.25))
        );
        assert_eq!(
            load.rows[1].get("distance"),
            Some(&crate::load::Value::Float(3.0))
        );
    }

    #[test]
    fn spawn_links_use_packed_same_map_sources_and_guid_precedence() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE creature_linking (guid INTEGER, master_guid INTEGER, flag INTEGER);
             INSERT INTO creature_linking VALUES (88079,88100,1025),(2,88100,3),(3,88100,2048),
                 (4,88100,1024),(5,999,1024);
             CREATE TABLE creature_linking_template (entry INTEGER, map INTEGER, master_entry INTEGER, flag INTEGER, search_range INTEGER);
             INSERT INTO creature_linking_template VALUES (16056,533,15954,3072,0);"
        );
        let spawn = |guid, entry, map| (guid, entry, 0.0, 0.0, 0.0, 0.0, 0, 60, map);
        let spawns = [
            spawn(88079, 16243, 533),
            spawn(88100, 15954, 533),
            spawn(2, 16056, 533),
            spawn(3, 16056, 533),
            spawn(4, 16243, 1),
            spawn(5, 16243, 533),
            spawn(6, 16056, 533),
        ];
        let load = spawn_links(&source, &spawns, &mut Findings::new()).unwrap();
        assert_eq!(load.rows.len(), 3);
        for (row, (guid, entry, ready)) in
            load.rows
                .iter()
                .zip([(88079, 16243, true), (3, 16056, false), (6, 16056, true)])
        {
            assert_eq!(int(row, "source_guid"), i128::from(world_guid(entry, guid)));
            assert_eq!(
                int(row, "master_guid"),
                i128::from(world_guid(15954, 88100))
            );
            assert_eq!(row.get("requires_ready"), Some(&Value::Bool(ready)));
        }
    }

    #[test]
    fn aggro_links_carry_both_directions_of_same_map_guid_links() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE creature_linking (guid INTEGER, master_guid INTEGER, flag INTEGER);
             INSERT INTO creature_linking VALUES (16239,16238,3),(45955,45954,1031),
                 (88079,88100,1024),(4,16238,1),(5,999,1),(6,16238,32769);",
        );
        let spawn = |guid, entry, map| (guid, entry, 0.0, 0.0, 0.0, 0.0, 0, 60, map);
        let spawns = [
            spawn(16238, 3866, 33),
            spawn(16239, 3866, 33),
            spawn(45954, 1, 0),
            spawn(45955, 2, 0),
            spawn(88079, 16243, 533),
            spawn(88100, 15954, 533),
            spawn(4, 3866, 1),
            spawn(5, 3866, 33),
            spawn(6, 3866, 33),
        ];
        let load = aggro_links(&source, &spawns).unwrap();
        assert_eq!(load.table, "game_creature_aggro_link");
        let read: Vec<_> = load
            .rows
            .iter()
            .map(|row| {
                (
                    int(row, "source_guid"),
                    int(row, "master_guid"),
                    row.get("on_master_aggro").cloned(),
                    row.get("to_master_on_aggro").cloned(),
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                (
                    i128::from(world_guid(3866, 16239)),
                    i128::from(world_guid(3866, 16238)),
                    Some(Value::Bool(true)),
                    Some(Value::Bool(true)),
                ),
                (
                    i128::from(world_guid(2, 45955)),
                    i128::from(world_guid(1, 45954)),
                    Some(Value::Bool(true)),
                    Some(Value::Bool(true)),
                ),
            ]
        );
    }

    #[test]
    fn zero_primary_entry_skips_the_spawn_and_reports_its_guid() {
        let source = script_template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("ALTER TABLE creature_movement_scripts ADD COLUMN id INTEGER;
            CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER);
            CREATE TABLE creature (guid INTEGER, id INTEGER, id2 INTEGER, id3 INTEGER, id4 INTEGER, id5 INTEGER, spawn_flags INTEGER, map INTEGER, patch_min INTEGER, patch_max INTEGER);
            INSERT INTO creature VALUES (42,0,5090042,0,0,0,0,0,0,10);").unwrap();
        connection
            .execute_batch(&format!("CREATE TABLE creature_addon ({ADDON_COLUMNS})"))
            .unwrap();
        for table in [
            "game_event_creature",
            "pool_template",
            "pool_creature",
            "pool_creature_template",
            "pool_pool",
            "pool_gameobject",
            "pool_gameobject_template",
            "creature_movement",
            "creature_movement_template",
            "creature_movement_special",
            "creature_groups_entry_limit",
            "creature_linking",
            "creature_linking_template",
        ] {
            connection
                .execute_batch(&format!(
                    "CREATE TABLE {table} (id INTEGER, patch_min INTEGER, patch_max INTEGER)"
                ))
                .unwrap();
        }
        let args = crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            "creatures",
            "--world-profile",
            "full-world",
        ]);
        let imported = plan(&source, &args).unwrap();
        assert_eq!(crate::load::row_count(imported.spawns.as_slice()), 0);
        let manifest: serde_json::Value =
            serde_json::from_str(imported.world_source_manifest.as_ref().unwrap()).unwrap();
        assert!(manifest["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["code"] == "creatures.spawn-entry-zero"
                && finding["source_ids"] == serde_json::json!(["42"])));
    }

    const ADDON_COLUMNS: &str =
        "guid INTEGER, patch INTEGER DEFAULT 0, display_id INTEGER DEFAULT 0, \
        mount_display_id INTEGER DEFAULT -1, equipment_id INTEGER DEFAULT -1, \
        stand_state INTEGER DEFAULT 0, sheath_state INTEGER DEFAULT 1, \
        emote_state INTEGER DEFAULT 0, auras TEXT, PRIMARY KEY (guid, patch)";

    #[test]
    fn a_template_carries_its_rest_and_behaviour_columns() {
        let source = template_source();
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET auras = '11966 3616', mount_display_id = 2404, speed_walk = 1.6, \
                 damage_school = 2, pet_spell_list_id = 5800, immunity_flags = 115, spawn_spell_id = 12980, totem_spell_id = 8188, \
                 flags_extra = 28694, static_flags1 = 33554439",
                [],
            )
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        let named = |column| template_value(&loads, column);
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_pet_spell_list"),
            ["entry=5090042,list_id=5800"]
        );
        assert_eq!(named("mount_display_id"), Value::Int(2404));
        assert_eq!(
            ["aura_1", "aura_2", "aura_3", "aura_4"].map(named),
            [11_966, 3_616, 0, 0].map(Value::Int)
        );
        assert_eq!(named("damage_school"), Value::Int(2));
        assert_eq!(
            named("immunity_flags"),
            Value::Int(114),
            "the area bit stays on the defense row"
        );
        assert_eq!(named("spawn_spell_id"), Value::Int(12_980));
        assert_eq!(named("totem_spell_id"), Value::Int(8188));
        assert_eq!(named("walk_speed_rate"), Value::Float(f64::from(1.6f32)));
        assert_eq!(named("run_speed_rate"), Value::Float(f64::from(1.14286f32)));
        let traits = creature_traits::NO_KILL_XP
            | creature_traits::PASSIVE
            | creature_traits::NO_PROXIMITY
            | creature_traits::KEEPS_POSITIVE_AURAS
            | creature_traits::ALWAYS_CRUSH
            | creature_traits::APPEARS_DEAD;
        assert_eq!(
            named("traits"),
            Value::Int(i128::from(traits)),
            "NO_XP, IGNORE_COMBAT and the read extra flags, without MOUNTABLE, NO_LOOT and \
             NO_PET_SCALING"
        );
        assert!(!findings.contains_key("creatures.static-behavior"));
        assert!(
            !findings.contains_key("creatures.template-behavior")
                && !findings.contains_key("creatures.auras"),
            "the read flags, the carried Auras and the spawn spell are no findings"
        );
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET static_flags1 = 7", [])
            .unwrap();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut Vec::new(),
            &mut findings,
        )
        .unwrap();
        assert!(
            !findings.contains_key("creatures.static-behavior"),
            "vmangos reads neither MOUNTABLE nor NO_LOOT, and NO_XP is carried"
        );
    }

    #[test]
    fn only_matching_escort_templates_claim_their_scripts() {
        for (entry, script, unsupported) in [
            (8929, "boss_moira_bronzebeard", false),
            (10076, "boss_moira_bronzebeard", false),
            (8929, "boss_emperor_dagran_thaurissan", true),
            (14770, "npc_WarMaster", false),
            (14770, "npc_warmaster", true),
            (14778, "npc_WarMaster", true),
            (16359, "npc_argent_emissary", false),
            (16360, "npc_argent_emissary", true),
            (15383, "npc_AQwar_collector", false),
            (15384, "npc_AQwar_collector", true),
            (15877, "npc_pats_firework_guy", false),
            (15878, "npc_pats_firework_guy", true),
            (15140, "npc_pats_firework_guy", false),
            (13178, "av_warrider", false),
            (14943, "av_warrider", false),
            (15613, "npc_Shai", true),
            (1379, "npc_miran", false),
            (1380, "npc_miran", true),
            (1379, "npc_other", true),
            (2983u32, "npc_plains_vision", false),
            (2984, "npc_plains_vision", true),
            (2983, "npc_other", true),
            (7780, "npc_rinji", false),
            (7781, "npc_rinji", true),
            (7780, "npc_other", true),
            (620, "npc_chicken_cluck", false),
            (14503, "npc_the_cleaner", false),
            (14500, "npc_j_eevee", false),
            (14465, "npc_etendard", false),
            (14466, "npc_etendard", false),
            (14751, "npc_etendard", false),
            (14752, "npc_etendard", false),
            (9556, "npc_felhound_minion", false),
            (10656, "npc_felhound_minion", false),
            (12473, "npc_arcanite_dragonling", false),
            (16121, "npc_tonk_mortar", false),
            (8937, "npc_goblin_bomb_dispenser", false),
            (16156, "dark_touched_warriorAI", false),
            (11560, "npc_magrami_spetre", false),
            (16995, "scourge_invasion_mouth", false),
            (10718, "npc_shahram", false),
            (15224, "npc_dream_fog", false),
            (15625, "npc_twilight_corrupter", false),
            (15634, "npc_priestess", false),
            (15261, "npc_spirit_shade", false),
            (12920, "npc_doctor", false),
            (12923, "npc_injured_patient", false),
            (3693, "npc_terenthis", false),
            (12858, "npc_torek", false),
            (6177, "npc_narm_faulk", false),
            (6172, "npc_henze_faulk", false),
            (15077, "npc_riggle_bassbait", false),
            (11152, "npc_the_scourge_cauldron", false),
            (5391, "npc_galen_goodward", false),
            (3584, "npc_therylune", false),
            (5644, "npc_dalinda_malem", false),
            (2917, "npc_prospector_remtravel", false),
            (3692, "npc_volcor", false),
            (6182, "npc_daphne_stilwell", false),
            (4962, "npc_tapoke_slim_jahn", false),
            (4963, "npc_mikhail", false),
            (12818, "npc_ruul_snowhoof", false),
            (4484, "npc_feero_ironhand", false),
            (15362, "npc_malfurion_stormrage", false),
            (10902, "npc_andorhal_tower", false),
            (10905, "npc_andorhal_tower", false),
            (10906, "npc_andorhal_tower", true),
            (1449, "npc_witch_doctor_unbagwa", false),
            (2530, "mob_yenniku", false),
            (11460, "npc_alzzins_minion", false),
            (11492, "boss_alzzin_the_wildshaper", false),
            (12296, "npc_sickly_critter", false),
            (12298, "npc_sickly_critter", false),
            (2164, "npc_rabid_thistle_bear", false),
            (11836, "npc_rabid_thistle_bear", false),
            (6090, "npc_bartleby", false),
            (4961, "npc_dashel_stonefist", false),
            (12277, "npc_melizza_brimbuzzle", false),
            (6248, "npc_twiggy_flathead", false),
            (7956, "npc_kindal_moonweaver", false),
            (7997, "npc_captured_sprite_darter", false),
            (8579, "npc_yehkinya", false),
            (9999, "npc_ringo", false),
            (14530, "npc_solenor", false),
            (14536, "npc_solenor", false),
            (14761, "npc_creeping_doom", false),
            (11218, "npc_kerlonian", false),
            (6669, "npc_threshwackonator", false),
            (10997, "boss_cannon_master_willey", false),
            (16365, "mob_craftsman_omarion", false),
            (10475, "npc_scholomance_student", false),
            (14750, "npc_guru_bat_rider", false),
            (646, "boss_mr_smite", false),
            (9033, "boss_general_angerforge", false),
            (9034, "boss_general_angerforge", true),
            (14887, "boss_dragon_of_nightmare", false),
            (14890, "boss_dragon_of_nightmare", false),
            (14891, "boss_dragon_of_nightmare", true),
            (9520, "npc_grark_lorkrub", false),
            (9522, "npc_grark_lorkrub", true),
            (9520, "npc_other", true),
            (7850, "npc_kernobee", false),
            (7897, "npc_kernobee", true),
            (7850, "npc_other", true),
            (9623, "npc_ame01", false),
            (9618, "npc_ame01", true),
            (9623, "npc_other", true),
        ] {
            let source = template_source();
            source
                .fixture_connection()
                .execute(
                    "UPDATE creature_template SET entry = ?1, script_name = ?2",
                    rusqlite::params![entry, script],
                )
                .unwrap();
            let mut findings = Findings::new();
            for row in source.rows("creature_template").unwrap().iter() {
                template_findings(row, u64::from(entry), &mut findings).unwrap();
            }
            assert_eq!(
                findings.contains_key("creatures.script"),
                unsupported,
                "{entry} {script}"
            );
        }
    }

    #[test]
    fn guard_selection_and_death_alerts_are_independent() {
        use creature_traits::{GUARD, GUARD_AI, IGNORES_SIGHT, NO_MELEE, SESSILE, TOTEM_AI};
        for (extra, ai, script, expected) in [
            (
                0,
                "TotemAI",
                "",
                TOTEM_AI | SESSILE | NO_MELEE | IGNORES_SIGHT,
            ),
            (0, "TotemAI", "ward_zumrah", 0),
            (0, "GuardAI", "", GUARD_AI),
            (0, "GuardEventAI", "", GUARD_AI),
            (1024, "", "", GUARD | GUARD_AI),
            (1024, "EventAI", "", GUARD | GUARD_AI),
            (1024, "NullAI", "", GUARD),
            (2048, "", "", creature_traits::NO_THREAT_LIST),
            (32768, "", "", creature_traits::NO_BACKING),
            (65536, "", "", creature_traits::NO_ASSIST),
            (1024, "", "npc_custom", GUARD),
            (1024, "", "npc_mikhail", GUARD | GUARD_AI),
            (0, "GuardAI", "npc_terenthis", GUARD_AI),
            (1024, "", "npc_doctor", GUARD),
        ] {
            let source = template_source();
            source
                .fixture_connection()
                .execute(
                    "UPDATE creature_template SET flags_extra = ?1, ai_name = ?2, script_name = ?3",
                    rusqlite::params![extra, ai, script],
                )
                .unwrap();
            let mut findings = Findings::new();
            let mut loads = Vec::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut findings,
            )
            .unwrap();
            assert_eq!(
                template_value(&loads, "traits"),
                Value::Int(i128::from(expected))
            );
            assert!(!findings.contains_key("creatures.template-behavior"));
        }
    }

    #[test]
    fn a_raid_boss_template_carries_its_lockout_trait() {
        let source = template_source();
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET static_flags2 = 70, static_flags1 = 131072",
                [],
            )
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "traits"),
            Value::Int(i128::from(
                creature_traits::LOCKS_RAID | creature_traits::NO_WOUNDED_SLOWDOWN
            ))
        );
        assert_eq!(template_value(&loads, "combat_ping"), Value::Bool(true));
        assert_eq!(
            template_value(&loads, "force_raid_combat"),
            Value::Bool(true)
        );
        assert!(!findings.contains_key("creatures.static-behavior"));
    }

    #[test]
    fn corpse_raid_maps_to_a_template_trait() {
        assert_eq!(
            mapped_traits(0x1000, &STATIC_FLAGS_1_TRAITS),
            creature_traits::CORPSE_RAID
        );
        assert_eq!(mapped_traits(0x2000, &STATIC_FLAGS_1_TRAITS), 0);
        assert_ne!(STATIC_FLAGS_1_READ & 0x1000, 0);
    }

    #[test]
    fn a_template_that_wields_its_loot_carries_its_trait() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET static_flags1 = 128", [])
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "traits"),
            Value::Int(i128::from(creature_traits::WIELDS_LOOT))
        );
        assert!(
            !findings.contains_key("creatures.static-behavior"),
            "CAN_WIELD_LOOT is read"
        );
    }

    /// The loads and findings of the fixture template flagged `UNKILLABLE`, with `script_name` and
    /// the `events` statement run on its source.
    pub(crate) fn unkillable_template(
        script_name: &str,
        events: &str,
    ) -> (Vec<TableLoad>, Findings) {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute(
                "UPDATE creature_template SET static_flags1 = 8, script_name = ?1",
                [script_name],
            )
            .unwrap();
        connection.execute_batch(events).unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        (loads, findings)
    }

    #[test]
    fn scripted_templates_start_with_their_unkillable_floor() {
        for (script, events) in [
            ("", ""),
            ("boss_jeklik", ""),
            (
                "",
                "INSERT INTO creature_ai_events (creature_id) VALUES (5090042)",
            ),
        ] {
            let (loads, findings) = unkillable_template(script, events);
            assert_eq!(
                template_value(&loads, "traits"),
                Value::Int(creature_traits::UNKILLABLE.into())
            );
            assert!(!findings.contains_key("creatures.unkillable-script"));
        }
    }

    #[test]
    fn only_a_zero_xp_multiplier_marks_a_template() {
        for (multiplier, traits) in [
            (0.0, creature_traits::ZERO_XP_MULTIPLIER),
            (0.5, 0),
            (7.0, 0),
        ] {
            let source = template_source();
            source
                .fixture_connection()
                .execute(
                    "UPDATE creature_template SET xp_multiplier = ?1",
                    [multiplier],
                )
                .unwrap();
            let mut loads = Vec::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut Findings::new(),
            )
            .unwrap();
            assert_eq!(
                template_value(&loads, "traits"),
                Value::Int(i128::from(traits)),
                "{multiplier}"
            );
            assert_eq!(
                template_value(&loads, "xp_multiplier"),
                Value::Float(multiplier)
            );
        }
    }

    #[test]
    fn no_leash_evade_always_run_and_invisible_extra_flags_import_as_unit_traits() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET flags_extra = 193", [])
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        let traits = creature_traits::NO_LEASH_EVADE
            | creature_traits::ALWAYS_RUN
            | creature_traits::INVISIBLE
            | creature_traits::PASSIVE;
        assert_eq!(
            template_value(&loads, "traits"),
            Value::Int(i128::from(traits))
        );
        assert_eq!(traits & creature_traits::ON_UNIT, traits);
        assert!(!findings.contains_key("creatures.template-behavior"));
    }

    #[test]
    fn extra_flags_keep_the_four_independent_template_controls() {
        for flag in [8, 32, 131072, 524288] {
            let source = template_source();
            source
                .fixture_connection()
                .execute("UPDATE creature_template SET flags_extra = ?1", [flag])
                .unwrap();
            let mut loads = Vec::new();
            let mut findings = Findings::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut findings,
            )
            .unwrap();
            assert_eq!(
                template_value(&loads, "extra_flags"),
                Value::Int(i128::from(flag))
            );
            let passive = creature_traits::PASSIVE | creature_traits::IGNORES_SIGHT;
            assert_eq!(
                template_value(&loads, "traits"),
                Value::Int(if flag == 131072 {
                    i128::from(passive)
                } else {
                    0
                })
            );
            assert!(!findings.contains_key("creatures.template-behavior"));
        }
    }

    #[test]
    fn an_immunity_or_extra_flag_the_module_does_not_read_stays_a_finding() {
        for unread in ["immunity_flags = 128", "flags_extra = 1048576"] {
            let source = template_source();
            source
                .fixture_connection()
                .execute(&format!("UPDATE creature_template SET {unread}"), [])
                .unwrap();
            let mut findings = Findings::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut Vec::new(),
                &mut findings,
            )
            .unwrap();
            assert!(
                findings.contains_key("creatures.template-behavior"),
                "{unread}"
            );
        }
    }

    #[test]
    fn an_aura_list_fills_four_columns_and_reports_what_does_not_fit() {
        assert_eq!(rest_auras(""), ([0; 4], true));
        assert_eq!(rest_auras(" 11966  3616 "), ([11_966, 3_616, 0, 0], true));
        assert_eq!(rest_auras("1 2 3 4"), ([1, 2, 3, 4], true));
        assert_eq!(rest_auras("1 2 3 4 5"), ([1, 2, 3, 4], false));
        assert_eq!(rest_auras("1 x 3"), ([1, 0, 3, 0], false));
    }

    pub(super) fn spawn_source(spawns: &str, addons: &str) -> WorldSource {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(&format!(
                "CREATE TABLE creature (guid INTEGER, id INTEGER, spawn_flags INTEGER DEFAULT 0, \
                 spawntimesecsmin INTEGER DEFAULT 300, spawntimesecsmax INTEGER DEFAULT 300, \
                 wander_distance REAL DEFAULT 0, health_percent REAL DEFAULT 100, \
                 mana_percent REAL DEFAULT 100, movement_type INTEGER DEFAULT 0, \
                 visibility_mod REAL DEFAULT 0, patch_min INTEGER DEFAULT 0, \
                 patch_max INTEGER DEFAULT 10);
                 CREATE TABLE creature_addon ({ADDON_COLUMNS});
                 {spawns}
                 {addons}"
            ))
            .unwrap();
        source
    }

    #[test]
    fn a_spawn_carries_its_wander_distance_respawn_range_and_addon() {
        let source = spawn_source(
            "INSERT INTO creature (guid, id, spawn_flags, spawntimesecsmax, wander_distance, \
             movement_type) VALUES (1, 5090042, 5, 600, 20, 1), (2, 5090042, 0, 300, 9, 0), \
             (3, 5090042, 0, 300, 0, 0), (4, 5090042, 0, 300, 0, 0);",
            "INSERT INTO creature_addon (guid, mount_display_id, stand_state, sheath_state, \
             emote_state, auras) VALUES (2, 0, 3, 0, 233, '11966'), (3, -1, 0, 1, 0, NULL), \
             (9, 0, 8, 1, 0, '1');",
        );
        let mut findings = Findings::new();
        let rests = spawn_rests(&source, &HashSet::from([1, 2, 3, 4]), &mut findings).unwrap();
        assert_eq!(
            rests[&1],
            SpawnRest {
                wander_distance: 20.0,
                respawn_max_secs: 600,
                spawn_flags: 5,
                ..SpawnRest::default()
            }
        );
        assert_eq!(
            rests[&2],
            SpawnRest {
                has_addon: true,
                stand_state: 3,
                sheath_state: 0,
                emote_state: 233,
                mount_display_id: 0,
                auras: [11_966, 0, 0, 0],
                ..SpawnRest::default()
            },
            "a spawn that does not wander drops its wander distance, as vmangos does at load"
        );
        assert_eq!(
            rests.keys().copied().collect::<BTreeSet<_>>(),
            BTreeSet::from([1, 2, 3]),
            "a plain addon still belongs to its retained spawn"
        );
        assert!(findings.is_empty());
        let plain = spawn_load(&[(3, 5090042, 0.0, 0.0, 0.0, 0.0, 0, 300, 0)], &rests);
        assert_eq!(plain.rows[0].get("has_addon"), Some(&Value::Bool(true)));
        let active = spawn_load(&[(1, 5090042, 0.0, 0.0, 0.0, 0.0, 1, 300, 0)], &rests);
        assert_eq!(active.rows[0].get("spawn_flags"), Some(&Value::Int(5)));
        let loaded = spawn_load(&[(2, 5090042, 0.0, 0.0, 0.0, 0.0, 0, 300, 0)], &rests);
        let row = &loaded.rows[0];
        assert_eq!(row.get("stand_state"), Some(&Value::Int(3)));
        assert_eq!(row.get("sheath_state"), Some(&Value::Int(0)));
        assert_eq!(row.get("mount_display_id"), Some(&Value::Int(0)));
        assert_eq!(row.get("aura_1"), Some(&Value::Int(11_966)));
        assert_eq!(
            row.get("wander_distance"),
            None,
            "a default is left to the table"
        );
    }

    #[test]
    fn spawn_flags_preserve_elite_eligibility_home_area_and_dead_defaults() {
        let source = spawn_source(
            "INSERT INTO creature (guid, id, spawn_flags) VALUES
             (1, 5090042, 64), (2, 5090042, 8), (3, 5090042, 24), (4,5090042,33),(5,5090042,128);",
            "",
        );
        let mut findings = Findings::new();
        let rests = spawn_rests(&source, &HashSet::from([1, 2, 3, 4, 5]), &mut findings).unwrap();
        assert_eq!(rests[&1].spawn_flags, 64);
        assert_eq!(rests[&2].spawn_flags, 8);
        assert_eq!(rests[&3].spawn_flags, 24);
        assert_eq!(rests[&4].spawn_flags, 33);
        assert_eq!(rests[&5].spawn_flags, 128);
        assert!(findings.is_empty());
    }

    #[test]
    fn rajaxx_keeps_his_spawn_distance_and_template_flags_use_source_precedence() {
        let source = spawn_source(
            "INSERT INTO creature (guid,id,visibility_mod) VALUES(112998,15341,100);",
            "",
        );
        let mut findings = Findings::new();
        let rests = spawn_rests(&source, &HashSet::from([112998]), &mut findings).unwrap();
        let load = spawn_load(&[(112998, 15341, 0., 0., 0., 0., 0, 300, 509)], &rests);
        assert_eq!(
            load.rows[0].get("visibility_mod"),
            Some(&Value::Float(100.))
        );
        assert!(findings.is_empty());
        assert_eq!(template_visibility(0x8000_0000, 0x300), 200.);
        assert_eq!(template_visibility(0, 0x300), 400.);
        assert_eq!(
            template_visibility(0, 0x200),
            lyracore_shared::terrain::ADT_SIZE
        );
        assert_eq!(
            mapped_traits(0x2000_0000, &STATIC_FLAGS_1_TRAITS),
            creature_traits::FLOATING
        );
        assert_eq!(
            mapped_traits(0x40000, &EXTRA_FLAGS_TRAITS),
            creature_traits::FRIENDLY_ONLY
        );
    }

    #[test]
    fn a_spawn_value_the_row_cannot_hold_is_a_finding() {
        let source = spawn_source(
            "INSERT INTO creature (guid, id, spawn_flags, spawntimesecsmin, spawntimesecsmax, \
             health_percent, mana_percent, visibility_mod) VALUES \
             (1, 5090042, 257, 300, 300, 100, 0, 0), (2, 5090042, 0, 300, 120, 100, 100, 0), \
             (3, 5090042, 0, 300, 300, 60, 100, -1);",
            "INSERT INTO creature_addon (guid, display_id, equipment_id, stand_state, auras) \
             VALUES (1, 4449, 0, 9, '1 2 3 4 5');",
        );
        let mut findings = Findings::new();
        spawn_rests(&source, &HashSet::from([1, 2, 3]), &mut findings).unwrap();
        let reported = |code: &str| {
            findings
                .get(code)
                .map(|guids| guids.iter().map(String::as_str).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        assert_eq!(reported("creatures.spawn-flags"), ["1"]);
        assert_eq!(reported("creatures.respawn-range"), ["2"]);
        assert_eq!(reported("creatures.spawn-distance"), ["3"]);
        assert_eq!(reported("creatures.addon-state"), ["1"]);

        assert_eq!(reported("creatures.auras"), ["creature_addon:1"]);
        assert_eq!(reported("creatures.spawn-resources"), Vec::<&str>::new());
    }

    #[test]
    fn a_rest_spell_that_holds_no_aura_is_a_finding() {
        let source = spawn_source(
            "",
            "INSERT INTO creature_addon (guid, auras) VALUES (1, '1 3 5'), (2, '4'), (3, '4');",
        );
        let columns = "effectAmplitude1 effectAmplitude2 effectAmplitude3 effect1 effect2 effect3 effectApplyAuraName1 \
                       effectApplyAuraName2 effectApplyAuraName3"
            .split_whitespace()
            .map(|name| format!("{name} INTEGER DEFAULT 0"))
            .collect::<Vec<_>>()
            .join(",");
        source
            .fixture_connection()
            .execute_batch(&format!(
                "CREATE TABLE spell_template (entry INTEGER, build INTEGER DEFAULT 5875, \
                 {columns}, PRIMARY KEY (entry,build));
                 INSERT INTO spell_template (entry, effectAmplitude1, effect1, effectApplyAuraName1) \
                 VALUES (1, 0, 6, 4), (2, 0, 6, 23), (3, 3000, 6, 23), (4, 0, 3, 0), (5, 0, 40, 0);
                 UPDATE creature_template SET auras = '2';"
            ))
            .unwrap();
        let mut findings = Findings::new();
        unheld_rest_aura_findings(
            &source,
            &HashSet::from([5_090_042]),
            &HashSet::from([1, 2]),
            &mut findings,
        )
        .unwrap();

        assert_eq!(
            findings["creatures.auras"],
            BTreeSet::from([
                "creature_addon:2".to_string(),
                "creature_template:5090042".to_string()
            ]),
            "spell 1 and periodic spell 3 hold an Aura, and Dual Wield 5 gives a creature nothing"
        );
    }

    #[test]
    fn a_spawn_starts_short_only_when_its_template_does_not_regenerate() {
        let source = spawn_source(
            "INSERT INTO creature (guid, id, health_percent, mana_percent) VALUES \
             (1, 5090042, 29, 0), (2, 5090042, 0, 100);",
            "",
        );
        let read = |findings: &mut Findings| {
            spawn_rests(&source, &HashSet::from([1, 2]), findings).unwrap()
        };
        let mut findings = Findings::new();
        assert_eq!(
            read(&mut findings),
            HashMap::new(),
            "vmangos refills a spawn whose template regenerates"
        );
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET static_flags1 = 1024, unit_class = 2",
                [],
            )
            .unwrap();
        let rests = read(&mut findings);
        assert_eq!((rests[&1].health_percent, rests[&1].mana_percent), (29, 0));
        assert_eq!(
            findings["creatures.spawn-resources"],
            BTreeSet::from(["2".to_string()]),
            "a spawn at no health loads dead, which a spawn row cannot say"
        );
    }

    #[test]
    fn creature_defense_flags_and_signed_school_resistances_survive_import() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute(
                "UPDATE creature_template SET flags_extra = 20, static_flags1 = 49152, \
                 fire_res = -51, nature_res = 51, frost_res = 40, shadow_res = 17, arcane_res = 1000",
                [],
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_defense"),
            ["entry=5090042,no_parry=true,no_block=true,no_defense=true,immune_to_area=false,no_spell_defense=true,fire_res=-51,nature_res=51,frost_res=40,shadow_res=17,arcane_res=1000"]
        );
    }

    #[test]
    fn area_immunity_reaches_the_defense_row_and_is_no_finding() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute("UPDATE creature_template SET immunity_flags = 1", [])
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_defense"),
            ["entry=5090042,no_parry=false,no_block=false,no_defense=false,immune_to_area=true,no_spell_defense=false,fire_res=0,nature_res=0,frost_res=0,shadow_res=0,arcane_res=0"]
        );
        assert!(!findings.contains_key("creatures.template-behavior"));
    }

    #[test]
    fn mechanic_immune_mask_reaches_the_template_and_is_no_finding() {
        let source = template_source();
        let stun_and_fear = (1u32 << (12 - 1)) | (1 << (5 - 1));
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET mechanic_immune_mask = ?1",
                [stun_and_fear],
            )
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "mechanic_immune_mask"),
            Value::from(stun_and_fear)
        );
        assert!(
            !findings.contains_key("creatures.template-behavior"),
            "{findings:?}"
        );
    }

    #[test]
    fn school_immune_mask_reaches_the_template_and_is_no_finding() {
        let source = template_source();
        let fire_and_frost = (1u32 << 2) | (1 << 4);
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET school_immune_mask = ?1",
                [fire_and_frost],
            )
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "school_immune_mask"),
            Value::from(fire_and_frost)
        );
        assert!(
            !findings.contains_key("creatures.template-behavior"),
            "{findings:?}"
        );
    }

    #[test]
    fn template_equipment_keeps_every_source_choice_with_hand_items_only() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_template SET equipment_id = 7;
                INSERT INTO item_template (entry,inventory_type) VALUES (2488,13),(2129,14),(6256,2);
                INSERT INTO creature_equip_template (entry,probability,item1,item2,item3) VALUES
                    (7,3,2488,2129,0),(7,0,2488,0,0),(7,1,6256,0,9999),(8,1,2488,0,0);",
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let first = 5090042u64 << 8;
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_equipment"),
            [
                format!("id={first},entry=5090042,weight=3,main_hand=2488,off_hand=2129,ranged=0"),
                format!(
                    "id={},entry=5090042,weight=0,main_hand=2488,off_hand=0,ranged=0",
                    first + 1
                ),
                format!(
                    "id={},entry=5090042,weight=1,main_hand=0,off_hand=0,ranged=0",
                    first + 2
                ),
            ]
        );
    }

    #[test]
    fn fractional_sight_keeps_an_indexed_upper_bound_and_exact_distance() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch("UPDATE creature_template SET detection_range=17.25")
            .unwrap();
        let mut loads = vec![];
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        assert_eq!(template_value(&loads, "aggro_range"), Value::Int(18));
        assert_eq!(
            template_value(&loads, "aggro_shortfall"),
            Value::Float(0.75)
        );
    }

    #[test]
    fn static_summon_flags_and_authored_habitats_reach_the_template() {
        for (label, inhabit, expected) in [(0x40000, 2, 2), (0x80000, 1, 1), (0, 0, 7)] {
            let source = template_source();
            source.fixture_connection().execute(
                "UPDATE creature_template SET static_flags1 = ?1, static_flags2 = 32, inhabit_type = ?2",
                [label | 0x2000, inhabit],
            ).unwrap();
            let mut loads = Vec::new();
            let mut findings = Findings::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut findings,
            )
            .unwrap();
            assert_eq!(template_value(&loads, "inhabit_type"), Value::Int(expected));
            assert_eq!(template_value(&loads, "creator_loot"), Value::Bool(true));
            assert_eq!(template_value(&loads, "no_owner_threat"), Value::Bool(true));
            assert!(!findings.contains_key("creatures.static-behavior"));
        }
    }

    #[test]
    fn ignore_combat_sets_initial_reaction_without_permanently_disabling_sight() {
        assert_eq!(
            mapped_traits(STATIC_FLAG_IGNORE_COMBAT, &STATIC_FLAGS_1_TRAITS),
            creature_traits::PASSIVE
        );
    }

    #[test]
    fn imported_sight_distinguishes_air_creatures_and_disabled_range() {
        for (range, inhabit, expected, traits) in [
            (7, 4, 7, creature_traits::CAN_FLY),
            (0, 3, 0, creature_traits::NO_PROXIMITY),
            (-1, 3, 20, 0),
        ] {
            let source = template_source();
            source
                .fixture_connection()
                .execute(
                    "UPDATE creature_template SET detection_range = ?1, inhabit_type = ?2",
                    [range, inhabit],
                )
                .unwrap();
            let mut loads = Vec::new();
            templates(
                &source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut Findings::new(),
            )
            .unwrap();
            assert_eq!(template_value(&loads, "aggro_range"), Value::Int(expected));
            assert_eq!(
                template_value(&loads, "traits"),
                Value::Int(i128::from(traits))
            );
        }
    }

    #[test]
    fn the_combat_leash_is_independent_of_the_call_for_help_range() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch("UPDATE creature_template SET leash_range = 40, call_for_help_range = 5")
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        assert_eq!(template_value(&loads, "leash_range"), Value::from(40f32));
        assert_eq!(
            template_value(&loads, "call_for_help_range"),
            Value::from(5f32)
        );
    }

    #[test]
    fn call_for_help_range_reaches_the_template() {
        let source = template_source();
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET call_for_help_range = 12.5",
                [],
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "call_for_help_range"),
            Value::from(12.5f32)
        );
    }

    #[test]
    fn a_negative_call_for_help_range_is_a_finding_and_becomes_five_yards() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET call_for_help_range = -1", [])
            .unwrap();
        let mut loads = Vec::new();
        let mut findings = Findings::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut findings,
        )
        .unwrap();
        assert_eq!(
            template_value(&loads, "call_for_help_range"),
            Value::from(5.0f32)
        );
        assert_eq!(
            findings.get("creatures.negative-call-for-help-range"),
            Some(&BTreeSet::from(["5090042".to_string()]))
        );
    }

    #[test]
    fn a_civilian_and_a_racial_leader_reach_the_template() {
        let source = template_source();
        source
            .fixture_connection()
            .execute("UPDATE creature_template SET civilian = 1", [])
            .unwrap();
        let import = |source: &WorldSource| {
            let mut loads = Vec::new();
            templates(
                source,
                &HashSet::from([5090042]),
                &HashSet::new(),
                None,
                &mut loads,
                &mut Findings::new(),
            )
            .unwrap();
            (
                template_value(&loads, "civilian"),
                template_value(&loads, "racial_leader"),
            )
        };
        assert_eq!(import(&source), (Value::Bool(true), Value::Bool(false)));
        source
            .fixture_connection()
            .execute(
                "UPDATE creature_template SET civilian = 0, racial_leader = 1",
                [],
            )
            .unwrap();
        assert_eq!(import(&source), (Value::Bool(false), Value::Bool(true)));
    }

    #[test]
    fn class_level_stats_apply_multipliers_variance_and_source_rounding() {
        let base = numbers(
            "creature_classlevelstats",
            &[
                ("strength", "10"),
                ("attack_power", "11"),
                ("ranged_attack_power", "12"),
                ("stamina", "110"),
                ("health", "101"),
                ("melee_damage", "12.5"),
                ("armor", "101"),
                ("mana", "101"),
                ("intellect", "40"),
                ("spirit", "35"),
                ("agility", "24"),
            ],
        );
        let template = numbers(
            "creature_template",
            &[
                ("entry", "10"),
                ("health_multiplier", "1.5"),
                ("damage_multiplier", "2"),
                ("armor_multiplier", "0.5"),
                ("mana_multiplier", "1.5"),
                ("damage_variance", "0.2"),
            ],
        );
        assert_eq!(
            derived_stats(&template, &base).unwrap(),
            LevelStats {
                health: 152,
                damage_min: 20,
                damage_max: 30,
                armor: 50,
                mana: 152,
                intellect: 40,
                spirit: 35,
                agility: 24,
                base_health: 101,
                base_mana: 101,
                strength: 10,
                attack_power: 11,
                ranged_attack_power: 12,
                stamina: 110,
            }
        );
        let zero = numbers(
            "creature_classlevelstats",
            &[
                ("health", "0"),
                ("melee_damage", "0"),
                ("armor", "0"),
                ("mana", "0"),
                ("intellect", "0"),
                ("spirit", "0"),
                ("agility", "0"),
            ],
        );
        let zero = derived_stats(&template, &zero).unwrap();
        assert_eq!(
            (
                zero.health,
                zero.mana,
                zero.intellect,
                zero.spirit,
                zero.agility
            ),
            (1, 0, 1, 1, 1)
        );
        let negative_mana = numbers(
            "creature_classlevelstats",
            &[
                ("health", "1"),
                ("melee_damage", "1"),
                ("armor", "0"),
                ("mana", "-100"),
                ("intellect", "1"),
                ("spirit", "1"),
                ("agility", "1"),
            ],
        );
        assert_eq!(derived_stats(&template, &negative_mana).unwrap().mana, 150);
    }

    #[test]
    fn a_caster_template_reaches_the_template_and_level_stats_with_its_mana() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_template SET unit_class = 8, level_max = 11, mana_multiplier = 2;
                INSERT INTO creature_classlevelstats VALUES (8,10,90,15,40,300,70,60,24),(8,11,99,16,44,330,74,63,26);",
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        for (column, value) in [("mana", 600u32), ("max_level_mana", 660), ("unit_class", 8)] {
            assert_eq!(
                template_value(&loads, column),
                Value::from(value),
                "{column}"
            );
        }
        let levels: Vec<_> = loads
            .iter()
            .find(|load| load.table == "game_creature_level_stats")
            .unwrap()
            .rows
            .iter()
            .map(|row| ["mana", "intellect", "spirit"].map(|column| row.get(column).cloned()))
            .collect();
        let int = |value: u32| Some(Value::from(value));
        assert_eq!(
            levels,
            [[int(600), int(70), int(60)], [int(660), int(74), int(63)]]
        );
    }

    #[test]
    fn percentage_cost_pools_ignore_creature_template_multipliers() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "ALTER TABLE creature_classlevelstats ADD COLUMN base_health INTEGER DEFAULT 67;
             ALTER TABLE creature_classlevelstats ADD COLUMN base_mana INTEGER DEFAULT 19;
             UPDATE creature_classlevelstats SET mana=90;
             UPDATE creature_template SET health_multiplier=3, mana_multiplier=2;",
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let row = &loads
            .iter()
            .find(|load| load.table == "game_creature_level_stats")
            .unwrap()
            .rows[0];
        for (key, value) in [
            ("health", 300u32),
            ("mana", 180),
            ("base_health", 67),
            ("base_mana", 19),
        ] {
            assert_eq!(row.get(key), Some(&Value::from(value)));
        }
    }

    #[test]
    fn creature_agility_is_independent_of_the_template_armor_multiplier() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_classlevelstats SET agility=37;
             UPDATE creature_template SET armor_multiplier=2;",
            )
            .unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let row = &loads
            .iter()
            .find(|load| load.table == "game_creature_level_stats")
            .unwrap()
            .rows[0];
        assert_eq!(row.get("armor"), Some(&Value::from(100u32)));
        assert_eq!(row.get("agility"), Some(&Value::from(37u32)));
    }

    #[test]
    fn extrapolated_armor_uses_nonzero_endpoints() {
        assert_eq!(extrapolated_stat(0.0, 0.0, 3, 2, true), 1.0);
        assert_eq!(extrapolated_stat(0.0, 5.0, 3, 2, true), 9.0);
        assert_eq!(extrapolated_stat(0.0, 5.0, 3, 2, false), 10.0);
    }

    #[test]
    fn emi_uses_the_escort_route_without_running_the_special_path_scripts() {
        for legacy in [false, true] {
            let source = crate::world_source::fixture_sql(&format!(
                "CREATE TABLE script_waypoint (entry INTEGER, pointid INTEGER, location_x REAL, location_y REAL, location_z REAL, waittime INTEGER);
                 INSERT INTO script_waypoint SELECT 7998,1,1,2,3,400 WHERE {legacy};
                 CREATE TABLE creature_movement_scripts (id INTEGER);
                 INSERT INTO creature_movement_scripts VALUES (42);
                 CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
                 CREATE TABLE creature_movement_template (entry INTEGER);
                 CREATE TABLE creature_movement_special AS SELECT * FROM creature_movement;
                 INSERT INTO creature_movement_special SELECT 799801,1,0,1,2,3,42,400,0,100 WHERE NOT {legacy};"
            ));
            let mut loads = Vec::new();
            waypoints(&source, &[(10, 7998, 0., 0., 0., 0., 0, 60, 0)], &mut loads).unwrap();
            let paths = crate::load::loaded_text(&loads, "game_creature_script_waypoint");
            let escort = paths
                .iter()
                .filter(|row| row.contains("origin=4,owner=7998,"))
                .collect::<Vec<_>>();
            assert_eq!(escort.len(), 1);
            assert!(escort[0].contains(
                "point=1,x=1,y=2,z=3,wait_ms=400,orientation=100,wander_yd=0,script_id=0"
            ));
        }
    }

    #[test]
    fn alterac_summoned_leaders_stop_at_their_scripted_endpoints_and_pause_to_muster() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "CREATE TABLE script_waypoint (entry INTEGER, pointid INTEGER, location_x REAL, location_y REAL, location_z REAL, waittime INTEGER);
             INSERT INTO script_waypoint VALUES
                (13446,49,1,2,3,0),(13446,48,1,2,3,0),(13446,2,1,2,3,0),
                (13449,54,1,2,3,0),(13449,53,1,2,3,0),(13449,2,1,2,3,0),
                (13577,5,1,2,3,0),(13441,2,1,2,3,0),(13442,49,1,2,3,500);"
        ).unwrap();
        let source = crate::world_source::WorldSource::fixture(connection);
        let mut rows = Vec::new();
        escort_waypoints(
            &source,
            &[(1, 12096, 0., 0., 0., 0., 0, 60, 0)],
            &BTreeMap::new(),
            &mut rows,
        )
        .unwrap();
        let actual: Vec<_> = rows
            .iter()
            .map(|row| {
                ["owner", "point", "wait_ms"].map(|key| match row.get(key) {
                    Some(crate::load::Value::Int(n)) => *n,
                    other => panic!("expected an integer for {key}, got {other:?}"),
                })
            })
            .collect();
        assert_eq!(
            actual,
            [
                [13441, 2, 6000],
                [13442, 49, 500],
                [13446, 2, 6000],
                [13446, 48, 0],
                [13449, 2, 6000],
                [13449, 53, 0],
                [13577, 5, 6000],
            ]
        );
    }

    const PASSED: &str = "wait_ms=0,orientation=0,wander_yd=0,script_id=0";

    #[test]
    fn snapshot_drift_keeps_waypoints_without_stale_relays_on_creatures_only_import() {
        let source = crate::world_source::script_fixture("creature_movement_scripts",
            "INSERT INTO creature_movement_scripts(id,command) VALUES (11,0),(11,999);
             CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
             INSERT INTO creature_movement VALUES (190197,1,0,1,2,3,11,1000,0,100);
             CREATE TABLE creature_movement_template (entry INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
             CREATE TABLE creature_movement_special AS SELECT * FROM creature_movement WHERE 0;");
        let mut loads = Vec::new();
        waypoints(
            &source,
            &[(190197, 10, 0.0, 0.0, 0.0, 0.0, 2, 60, 0)],
            &mut loads,
        )
        .unwrap();
        for table in ["game_creature_waypoint", "game_creature_script_waypoint"] {
            let points = crate::load::loaded_text(&loads, table);
            assert_eq!(points.len(), 1);
            assert!(points[0].contains("wait_ms=1000,orientation=100,wander_yd=0,script_id=0"));
        }
    }

    #[test]
    fn a_waypoint_keeps_its_wait_facing_wander_and_script_and_walks_its_special_path_first() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement VALUES (1,2,0,10,20,30,7,5000,3,1.5);
            INSERT INTO creature_movement VALUES (1,1,0,1,2,3,0,0,0,100);
            INSERT INTO creature_movement VALUES (1,3,90,50,60,70,0,0,0,0);
            INSERT INTO creature_movement VALUES (1,4,0,80,90,100,8,0,0,0);
            CREATE TABLE creature_movement_template (entry INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            CREATE TABLE creature_movement_special (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement_special VALUES (90,0,0,7,7,7,0,0,0,0);
            INSERT INTO creature_movement_special VALUES (90,1,0,40,41,42,0,9000,0,0);
            INSERT INTO creature_movement_special VALUES (90,2,0,50,60,70,0,0,0,0);
            CREATE TABLE creature_movement_scripts (id INTEGER);
            INSERT INTO creature_movement_scripts VALUES (7);").unwrap();
        let source = crate::world_source::WorldSource::fixture(connection);
        let mut loads = Vec::new();
        waypoints(
            &source,
            &[(1, 10, 0.0, 0.0, 0.0, 0.0, 2, 60, 0)],
            &mut loads,
        )
        .unwrap();
        let scripted = crate::load::loaded_text(&loads, "game_creature_script_waypoint");
        assert_eq!(scripted.len(), 6);
        assert!(scripted[2].contains("special_path=90"));
        assert!(scripted[1].contains("origin=1,owner=1,point=2,x=10,y=20,z=30,wait_ms=5000,orientation=1.5,wander_yd=3,script_id=7"));
        assert!(scripted[3].contains("origin=3,owner=90,point=0,"));
        let guid = world_guid(10, 1);
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_waypoint"),
            [
                format!("id=1,creature_guid={guid},x=1,y=2,z=3,wait_ms=0,orientation=100,wander_yd=0,script_id=0,source_point=1"),
                format!("id=2,creature_guid={guid},x=10,y=20,z=30,wait_ms=5000,orientation=1.5,wander_yd=3,script_id=7,source_point=2"),
                format!("id=3,creature_guid={guid},x=40,y=41,z=42,{PASSED},source_point=0"),
                format!("id=4,creature_guid={guid},x=50,y=60,z=70,{PASSED},source_point=3"),
            ],
            "point 4 names a script vmangos does not have and is left out"
        );
    }

    #[test]
    fn cyclic_patrol_uses_ordered_positions_without_waypoint_actions() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
        INSERT INTO creature_movement VALUES (3343,2,0,4,5,6,7,1000,1,2),(3343,1,0,1,2,3,0,0,0,0);
        CREATE TABLE creature_movement_template (entry INTEGER);
        CREATE TABLE creature_movement_special (id INTEGER);
        CREATE TABLE creature_movement_scripts (id INTEGER);
        INSERT INTO creature_movement_scripts VALUES (7);").unwrap();
        let mut loads = Vec::new();
        waypoints(
            &crate::world_source::WorldSource::fixture(connection),
            &[(3343, 8964, 0., 0., 0., 0., 3, 60, 0)],
            &mut loads,
        )
        .unwrap();
        let guid = world_guid(8964, 3343);
        assert_eq!(
            crate::load::loaded_text(&loads, "game_creature_waypoint"),
            [
                format!("id=1,creature_guid={guid},x=1,y=2,z=3,{PASSED},source_point=1"),
                format!("id=2,creature_guid={guid},x=4,y=5,z=6,{PASSED},source_point=2"),
            ]
        );
    }

    #[test]
    fn only_waypoint_movement_emits_source_paths() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement VALUES (1,1,0,10,20,30,0,0,0,0);
            CREATE TABLE creature_movement_template (entry INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            CREATE TABLE creature_movement_special (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            CREATE TABLE creature_movement_scripts (id INTEGER);
            INSERT INTO creature_movement_template VALUES (10,1,0,40,50,60,0,0,0,0);").unwrap();
        let source = crate::world_source::WorldSource::fixture(connection);
        for movement in [0, 1, 2, 3] {
            let spawns = [
                (1, 10, 0.0, 0.0, 0.0, 0.0, movement, 60, 0),
                (2, 10, 0.0, 0.0, 0.0, 0.0, movement, 60, 0),
            ];
            let mut loads = Vec::new();
            waypoints(&source, &spawns, &mut loads).unwrap();
            let rows = crate::load::loaded_text(&loads, "game_creature_waypoint");
            if movement == 2 {
                assert_eq!(
                    rows,
                    [
                        format!(
                            "id=1,creature_guid={},x=10,y=20,z=30,{PASSED},source_point=1",
                            world_guid(10, 1)
                        ),
                        format!(
                            "id=2,creature_guid={},x=40,y=50,z=60,{PASSED},source_point=1",
                            world_guid(10, 2)
                        ),
                    ]
                );
            } else {
                assert!(rows.is_empty());
            }
        }
    }

    #[test]
    fn both_immunities_survive_alongside_rank_flags() {
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "96"),
                ("static_flags2", "0"),
                ("rank", "3"),
            ],
        );
        assert_eq!(flags(&row).unwrap().0, 0x340);
    }

    #[test]
    fn invalid_stats_fail_before_sql_generation() {
        let base = numbers(
            "creature_classlevelstats",
            &[
                ("health", "101"),
                ("melee_damage", "12.5"),
                ("armor", "101"),
                ("mana", "0"),
                ("intellect", "1"),
                ("spirit", "1"),
                ("agility", "1"),
            ],
        );
        for (variance, mana_multiplier) in [("-1", "1"), ("1.1", "1"), ("NaN", "1"), ("0", "-1")] {
            let template = numbers(
                "creature_template",
                &[
                    ("entry", "10"),
                    ("health_multiplier", "1"),
                    ("damage_multiplier", "1"),
                    ("armor_multiplier", "1"),
                    ("mana_multiplier", mana_multiplier),
                    ("damage_variance", variance),
                ],
            );
            assert_eq!(
                derived_stats(&template, &base).unwrap_err().to_string(),
                "creature_template 10: invalid stat multiplier"
            );
        }
    }

    #[test]
    fn source_static_flags_supply_unit_and_client_type_flags() {
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "4294967295"),
                ("static_flags2", "8"),
                ("rank", "1"),
            ],
        );
        assert_eq!(flags(&row).unwrap(), (0x0200_9340, 0x7f));
        let row = numbers(
            "creature_template",
            &[
                ("static_flags1", "0"),
                ("static_flags2", "0"),
                ("rank", "0"),
            ],
        );
        assert_eq!(flags(&row).unwrap(), (0, 0));
    }

    #[test]
    fn player_and_creature_immunity_are_independent_at_spawn() {
        for (bits, expected) in [("32", 0x100), ("64", 0x200), ("96", 0x300)] {
            let row = numbers(
                "creature_template",
                &[
                    ("static_flags1", bits),
                    ("static_flags2", "0"),
                    ("rank", "0"),
                ],
            );
            assert_eq!(flags(&row).unwrap().0, expected);
        }
    }
    #[test]
    fn level_zero_keeps_catalogue_data_without_a_class_stat_lookup() {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch("UPDATE creature_template SET level_min=0, level_max=0")
            .unwrap();
        let mut loads = vec![];
        let entries = HashSet::from([5090042]);
        templates(
            &source,
            &entries,
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        assert_eq!(template_value(&loads, "level"), Value::Int(0));
        assert!(crate::load::loaded_text(&loads, "game_creature_level_stats").is_empty());
        assert!(templates(
            &source,
            &entries,
            &entries,
            None,
            &mut vec![],
            &mut Findings::new()
        )
        .is_err());
    }

    #[test]
    fn imported_creatures_cannot_use_the_operator_template_range() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection
            .execute_batch("UPDATE creature_template SET entry = 5200500")
            .unwrap();
        let refusal = templates(
            &source,
            &HashSet::from([5200500]),
            &HashSet::new(),
            None,
            &mut Vec::new(),
            &mut Findings::new(),
        )
        .unwrap_err();
        assert!(
            refusal.to_string().contains("Operator Template Range"),
            "{refusal}"
        );
    }

    #[test]
    fn alternate_gender_splits_only_its_own_display_weight() {
        let source = template_source();
        source.fixture_connection().execute_batch("UPDATE creature_template SET display_id2=102,display_scale1=2,display_total_probability=5,display_probability1=3,display_probability2=2;
        INSERT INTO creature_display_info_addon (display_id,build,gender,display_id_other_gender,bounding_radius,combat_reach) VALUES (100,5875,0,101,0.5,1.5),(101,5875,1,100,0.75,1.5),(102,5875,2,0,1,1.5);").unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let rows = crate::load::loaded_text(&loads, "game_creature_display");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].contains("display_id=100,scale=2,weight=3,gender=0"));
        assert!(rows[1].contains("display_id=101,scale=2,weight=3,gender=1,bounding_radius=0.75"));
        assert!(rows[2].contains("display_id=102,scale=1,weight=4,gender=2"));
    }

    #[test]
    fn selected_model_gender_follows_the_display_and_build() {
        let source = template_source();
        let connection = source.fixture_connection();
        connection.execute_batch("INSERT INTO creature_display_info_addon (display_id,build,gender,display_id_other_gender,bounding_radius,combat_reach) VALUES (100,4222,0,0,0.5,1.5),(100,5875,1,0,0.75,4.05),(100,6000,2,0,1.0,1.5);").unwrap();
        let mut loads = Vec::new();
        templates(
            &source,
            &HashSet::from([5090042]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let displays = crate::load::loaded_text(&loads, "game_creature_display");
        assert!(
            displays.last().unwrap().ends_with(
                ",entry=5090042,display_id=100,scale=1,weight=1,gender=1,bounding_radius=0.75"
            ),
            "{displays:?}"
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_display_combat_reach"),
            ["display_id=100,combat_reach=4.05,display_scale=1,bounding_radius=0.75,collision_height=2,run_speed_rate=1.14286,walk_speed_rate=1"]
        );
    }

    #[test]
    fn display_rates_survive_a_missing_radius_and_reaches_carry_dbc_scale() {
        let model = |bounding_radius, combat_reach| ModelAttributes {
            gender: 0,
            alternate: 0,
            bounding_radius,
            combat_reach,
            speed_run: 1.25,
            speed_walk: 0.875,
        };
        // vmangos tauren male display 59 and a model with no radius.
        let models = BTreeMap::from([(59, model(0.9747, 4.05)), (60, model(0.0, 3.75))]);
        let scales = HashMap::from([(59, 1.35)]);
        assert_eq!(
            crate::load::texts(&display_reaches(&models, &scales, &HashMap::from([(59, 2.4)]))),
            ["display_id=59,combat_reach=4.05,display_scale=1.35,bounding_radius=0.9747,collision_height=2.4,run_speed_rate=1.25,walk_speed_rate=0.875", "display_id=60,combat_reach=1.5,display_scale=1,bounding_radius=1.5,collision_height=2,run_speed_rate=1.25,walk_speed_rate=0.875"]
        );
    }

    const SLOT_COLUMNS: [&str; 11] = [
        "spellId",
        "probability",
        "castTarget",
        "targetParam1",
        "targetParam2",
        "castFlags",
        "delayInitialMin",
        "delayInitialMax",
        "delayRepeatMin",
        "delayRepeatMax",
        "scriptId",
    ];

    /// A World Source whose templates 100 and 101 share list 1000; `slots` sets its columns.
    fn spell_list_source(slots: &str) -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let columns = (1..=8)
            .flat_map(|slot| {
                SLOT_COLUMNS
                    .iter()
                    .map(move |name| format!("{name}_{slot} INTEGER DEFAULT 0"))
            })
            .collect::<Vec<_>>()
            .join(",");
        connection
            .execute_batch(&format!(
                "CREATE TABLE spell_template (entry INTEGER, build INTEGER DEFAULT 5875, rangeIndex INTEGER DEFAULT 54, PRIMARY KEY(entry,build));
                 INSERT INTO spell_template (entry) VALUES (116),(133),(2136);
                 CREATE TABLE creature_template (entry INTEGER, patch INTEGER DEFAULT 0, spell_list_id INTEGER DEFAULT 0, PRIMARY KEY(entry,patch));
                 INSERT INTO creature_template (entry,spell_list_id) VALUES (100,1000),(101,1000),(102,0),(103,1001);
                 CREATE TABLE creature (guid INTEGER PRIMARY KEY, id INTEGER, patch_min INTEGER, patch_max INTEGER);
                 INSERT INTO creature VALUES (77, 101, 0, 10);
                 CREATE TABLE creature_spells (entry INTEGER PRIMARY KEY, {columns});
                 INSERT INTO creature_spells (entry) VALUES (1000),(1001);
                 UPDATE creature_spells SET spellId_1 = 133 WHERE entry = 1001;
                 UPDATE creature_spells SET {slots} WHERE entry = 1000;"
            ))
            .unwrap();
        for table in std::iter::once("creature_ai_scripts").chain(
            lyracore_shared::eventai::ScriptTable::ALL
                .map(lyracore_shared::eventai::ScriptTable::source_table),
        ) {
            connection
                .execute_batch(&format!(
                    "CREATE TABLE {table} (command INTEGER, datalong INTEGER, datalong2 INTEGER,
                 datalong3 INTEGER, datalong4 INTEGER);"
                ))
                .unwrap();
        }
        WorldSource::fixture(connection)
    }

    #[test]
    fn only_the_native_escort_schedules_the_disciples_sleep() {
        let source = spell_list_source("spellId_1 = 116");
        source
            .fixture_connection()
            .execute_batch(
                "INSERT INTO spell_template (entry) VALUES (1090);
                 INSERT INTO creature_spells (entry,spellId_1) VALUES (36780,1090);
                 INSERT INTO creature_template (entry,spell_list_id) VALUES (3678,36780),(10000,36780);",
            )
            .unwrap();
        let mut plan = DumpPlan::default();
        casts(
            &source,
            &HashSet::from([3678, 10000]),
            &mut plan,
            &mut Findings::new(),
        )
        .unwrap();
        let links = loaded(&plan, "game_creature_spell_list");
        assert_eq!(links.len(), 1);
        assert_eq!(int(&links[0], "creature_entry"), 10000);
        assert_eq!(int(&links[0], "list_id"), 36780);
    }

    #[test]
    fn a_script_only_list_loads_slots_without_a_template_link() {
        let source = spell_list_source("spellId_1 = 116");
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE spell_template SET rangeIndex = 7 WHERE entry = 133;
                 INSERT INTO generic_scripts VALUES (55,0,0,0,1001);
                 INSERT INTO creature_ai_scripts VALUES (55,1001,0,0,0);",
            )
            .unwrap();
        let (plan, _) = planned_casts(&source);
        assert_eq!(
            loaded(&plan, "game_creature_spell_list_slot")
                .iter()
                .map(|row| (int(row, "list_id"), int(row, "range_index")))
                .collect::<Vec<_>>(),
            [(1000, 54), (1001, 7)]
        );
        assert!(loaded(&plan, "game_creature_spell_list")
            .iter()
            .all(|row| int(row, "list_id") == 1000));
    }

    fn planned_casts(source: &WorldSource) -> (DumpPlan, Findings) {
        let mut plan = DumpPlan::default();
        let mut findings = Findings::new();
        casts(
            source,
            &HashSet::from([100, 101, 102]),
            &mut plan,
            &mut findings,
        )
        .unwrap();
        (plan, findings)
    }

    /// The value of `column` in the creature template `templates` loads.
    fn template_value(loads: &[TableLoad], column: &str) -> Value {
        let load = loads
            .iter()
            .find(|load| load.table == "game_creature_template")
            .unwrap();
        load.rows[0].get(column).unwrap().clone()
    }

    fn loaded<'a>(plan: &'a DumpPlan, table: &str) -> &'a [crate::load::Row] {
        let load = plan
            .loads
            .iter()
            .find(|load| load.table == table)
            .unwrap_or_else(|| panic!("the plan loads {table}"));
        assert_eq!(load.family, "casts");
        &load.rows
    }

    fn int(row: &crate::load::Row, column: &str) -> i128 {
        match row.get(column) {
            Some(crate::load::Value::Int(value)) => *value,
            other => panic!("{column} is {other:?}"),
        }
    }

    #[test]
    fn relay_roots_include_every_occupied_spell_slot_once() {
        let source = spell_list_source(
            "spellId_1=116, scriptId_1=7621, scriptId_2=12, spellId_5=133, \
             scriptId_5=7621, spellId_8=2136, scriptId_8=12540",
        );
        assert_eq!(
            creature_spell_roots(&source).unwrap(),
            BTreeSet::from([
                (ScriptTable::CreatureSpell, 7621),
                (ScriptTable::CreatureSpell, 12540)
            ])
        );
    }

    #[test]
    fn a_spell_list_slot_loads_with_its_target_flags_delays_and_script() {
        let source = spell_list_source(
            "spellId_2 = 116, probability_2 = 75, castTarget_2 = 17, targetParam1_2 = 40, \
             targetParam2_2 = 20, castFlags_2 = 33, delayInitialMin_2 = 5, delayInitialMax_2 = 8, \
             delayRepeatMin_2 = 10, delayRepeatMax_2 = 15, scriptId_2 = 7621",
        );

        let (plan, findings) = planned_casts(&source);

        let slots = loaded(&plan, "game_creature_spell_list_slot");
        assert_eq!(slots.len(), 1, "templates 100 and 101 share one list");
        let expected = [
            ("id", 1000 * 8 + 1),
            ("list_id", 1000),
            ("slot", 2),
            ("spell_id", 116),
            ("probability", 75),
            ("cast_target", 17),
            ("target_param_1", 40),
            ("target_param_2", 20),
            ("cast_flags", 33),
            ("initial_min_ms", 5_000),
            ("initial_max_ms", 8_000),
            ("repeat_min_ms", 10_000),
            ("repeat_max_ms", 15_000),
            ("script_id", 7621),
            ("range_index", 54),
        ];
        for (column, value) in expected {
            assert_eq!(int(&slots[0], column), value, "{column}");
        }
        let mut links: Vec<_> = loaded(&plan, "game_creature_spell_list")
            .iter()
            .map(|link| (int(link, "creature_entry"), int(link, "list_id")))
            .collect();
        links.sort_unstable();
        assert_eq!(links, [(100, 1000), (101, 1000)]);
        assert!(!findings.contains_key("creatures.spell-slot-script"));
        assert!(!findings.contains_key("creatures.spell-slot-detail"));
    }

    #[test]
    fn a_spell_list_probability_of_zero_or_above_100_loads_as_100() {
        let source = spell_list_source(
            "spellId_1 = 133, probability_1 = 0, spellId_2 = 116, probability_2 = 150",
        );

        let (plan, _) = planned_casts(&source);

        let probabilities: Vec<_> = loaded(&plan, "game_creature_spell_list_slot")
            .iter()
            .map(|slot| int(slot, "probability"))
            .collect();
        assert_eq!(probabilities, [100, 100]);
    }

    #[test]
    fn spell_slots_resolve_spawn_entries_and_skip_invalid_search_parameters() {
        let source = spell_list_source(
            "spellId_1 = 116, castTarget_1 = 11, targetParam1_1 = 77, targetParam2_1 = 999,
             spellId_2 = 116, castTarget_2 = 11, targetParam1_2 = 78,
             spellId_3 = 116, castTarget_3 = 10, targetParam1_3 = 101,
             spellId_4 = 116, castTarget_4 = 28, targetParam1_4 = 101, targetParam2_4 = 10,
             spellId_5 = 116, castTarget_5 = 22,
             spellId_6 = 116, castTarget_6 = 24, targetParam1_6 = 42,
             spellId_7 = 116, castTarget_7 = 24, targetParam1_7 = 42, targetParam2_7 = 101,
             spellId_8 = 116, castTarget_8 = 26",
        );
        let (plan, findings) = planned_casts(&source);
        let slots: Vec<_> = loaded(&plan, "game_creature_spell_list_slot")
            .iter()
            .map(|slot| {
                (
                    int(slot, "cast_target"),
                    int(slot, "target_param_1"),
                    int(slot, "target_param_2"),
                )
            })
            .collect();
        assert_eq!(
            slots,
            [(11, 77, 101), (28, 101, 10), (24, 42, 101), (26, 0, 0)]
        );
        assert!(!findings.contains_key("creatures.spell-slot-target"));
    }

    #[test]
    fn slots_vmangos_skips_do_not_load_and_an_unresolved_target_is_a_finding() {
        let source = spell_list_source(
            "spellId_1 = 999, \
             spellId_2 = 133, delayInitialMin_2 = 9, delayInitialMax_2 = 3, \
             spellId_3 = 133, delayRepeatMin_3 = 9, delayRepeatMax_3 = 3, \
             spellId_4 = 133, castTarget_4 = 4, targetParam1_4 = 16384, \
             spellId_5 = 116, castTarget_5 = 12, targetParam1_5 = 11, \
             spellId_6 = 2136, castTarget_6 = 15, \
             spellId_7 = 116, castTarget_7 = 30",
        );

        let (plan, findings) = planned_casts(&source);

        let slots: Vec<_> = loaded(&plan, "game_creature_spell_list_slot")
            .iter()
            .map(|slot| (int(slot, "slot"), int(slot, "spell_id")))
            .collect();
        assert_eq!(
            slots,
            [(5, 116), (6, 2136), (7, 116)],
            "a missing spell, reversed delays and unknown select flags are skipped"
        );
        assert_eq!(
            findings["creatures.missing-spell"],
            BTreeSet::from(["100:999".to_owned(), "101:999".to_owned()])
        );
        assert_eq!(
            findings["creatures.spell-slot-target"],
            BTreeSet::from(["1000:7:30".to_owned()]),
            "only the unknown type is a finding"
        );
    }

    #[test]
    fn a_list_template_gets_no_flat_cast_row_and_both_flat_cast_tables_are_cleared() {
        let source = spell_list_source("spellId_3 = 133, spellId_5 = 116");

        let (plan, _) = planned_casts(&source);

        for cleared in ["game_creature_cast", "game_creature_spell"] {
            let load = plan
                .loads
                .iter()
                .find(|load| load.table == cleared)
                .unwrap();
            assert_eq!((load.family, load.rows.len()), ("casts", 0), "{cleared}");
        }
        assert!(
            loaded(&plan, "game_creature_spell_list_slot")
                .iter()
                .all(|slot| int(slot, "list_id") == 1000),
            "list 1001 belongs to template 103, which this import does not select"
        );
    }

    /// One load of every table the `casts` family builds: the Spell Lists, and the Flat Cast
    /// clears, which carry no rows.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        planned_casts(&spell_list_source("spellId_3 = 133"))
            .0
            .loads
            .into_iter()
            .filter(|load| load.family == lyracore_package_delta::CAST_FAMILY)
            .collect()
    }

    /// One load of every table the `creatures` family builds, each with rows but the cleared
    /// population selections.
    pub(crate) fn creature_sample_loads() -> Vec<TableLoad> {
        let source = template_source();
        source
            .fixture_connection()
            .execute_batch(
                "UPDATE creature_template SET equipment_id = 7, pet_spell_list_id = 5800;
                INSERT INTO item_template (entry,inventory_type) VALUES (2488,13);
                INSERT INTO creature_equip_template (entry,probability,item1,item2,item3) VALUES (7,1,2488,0,0);
                INSERT INTO creature_display_info_addon (display_id,build,gender,display_id_other_gender,bounding_radius,combat_reach) VALUES (100,4222,0,0,0.5,1.5);
                CREATE TEMP TABLE population_template AS
                    SELECT * FROM creature_template WHERE entry = 5090042;
                UPDATE population_template SET entry = 10;
                INSERT INTO creature_template SELECT * FROM population_template;
                UPDATE population_template SET entry = 20;
                INSERT INTO creature_template SELECT * FROM population_template;",
            )
            .unwrap();
        let mut loads = Vec::new();
        // The population sample's members name entries 10 and 20.
        templates(
            &source,
            &HashSet::from([5090042, 10, 20]),
            &HashSet::new(),
            None,
            &mut loads,
            &mut Findings::new(),
        )
        .unwrap();
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE creature_movement (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            INSERT INTO creature_movement VALUES (1,1,0,10,20,30,0,0,0,0);
            CREATE TABLE creature_movement_template (entry INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            CREATE TABLE creature_movement_special (id INTEGER, point INTEGER, path_id INTEGER, position_x REAL, position_y REAL, position_z REAL, script_id INTEGER, waittime INTEGER, wander_distance REAL, orientation REAL);
            CREATE TABLE creature_movement_scripts (id INTEGER);").unwrap();
        let paths = crate::world_source::WorldSource::fixture(connection);
        paths.fixture_connection().execute_batch(
            "CREATE TABLE creature_linking (guid INTEGER, master_guid INTEGER, flag INTEGER);
             INSERT INTO creature_linking VALUES (1,2,1027);
             CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER, dist REAL, angle REAL, flags INTEGER);
             INSERT INTO creature_groups VALUES (1,2,3,1.25,1);
             CREATE TABLE creature_linking_template (entry INTEGER, map INTEGER, master_entry INTEGER, flag INTEGER, search_range INTEGER);"
        ).unwrap();
        let spawns = [
            (1, 5090042, 0.0, 0.0, 0.0, 0.0, 2, 60, 0),
            (2, 5090042, 0.0, 0.0, 0.0, 0.0, 0, 60, 0),
        ];
        loads.push(formations(&paths, &spawns, &mut Findings::new()).unwrap());
        loads.push(spawn_links(&paths, &spawns, &mut Findings::new()).unwrap());
        loads.push(aggro_links(&paths, &spawns).unwrap());
        waypoints(&paths, &spawns, &mut loads).unwrap();
        loads.extend(crate::creature_population::tests::sample_loads());
        loads.push(spawn_load(&spawns, &HashMap::new()));
        loads
    }

    #[test]
    fn a_kept_operator_display_that_shares_an_imported_id_names_its_creature_and_the_way_out() {
        let loads = creature_sample_loads();
        let imported = 5090042u64 << 3;
        assert!(
            require_kept_display_ids_clear(&loads, || Ok(vec![(41_604_000, 5_200_501)])).is_ok()
        );

        let refusal = require_kept_display_ids_clear(&loads, || {
            Ok(vec![(imported | 1, 5_200_501), (41_604_000, 5_200_502)])
        })
        .unwrap_err()
        .to_string();

        assert!(
            refusal.starts_with(
                "creatures reimport: display rows of Operator creatures {5200501} share ids"
            ),
            "{refusal}"
        );
        for step in [
            "displays to an empty list with setCreatureDisplays",
            "run this import",
            "then set its displays again",
        ] {
            assert!(refusal.contains(step), "{step}: {refusal}");
        }
    }
}
