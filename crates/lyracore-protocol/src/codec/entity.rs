use super::item::{build_set_proficiency_msgs, ItemInstanceView};
use super::update_mask::{self, idx, ObjectKind, UpdateMaskValues};
use super::update_object::{
    CreateFreshness, CreateMovement, ObjectCreate, SplineBlock, MOVEFLAG_SPLINE_ENABLED,
};
use super::values::{
    inventory_field, set_damage_bonuses, set_power_costs, set_sheet_stats, set_visible_item,
    skill_field, virtual_item_fields, visible_item_field, DamageBonusValues, PowerCostValues,
    SheetStatsValues, VirtualItemView,
};
use anyhow::{anyhow, Result};
use lyracore_shared::packing::unpack4;
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{
    Area, Class, DateTime, FactionFlag, FactionInitializer, Gender, InitialSpell, Map, Month,
    Power, Race, Skill, Vector3d, Weekday, SMSG_ACCOUNT_DATA_TIMES, SMSG_ACTION_BUTTONS,
    SMSG_BINDPOINTUPDATE, SMSG_DESTROY_OBJECT, SMSG_INITIALIZE_FACTIONS, SMSG_INITIAL_SPELLS,
    SMSG_LOGIN_SETTIMESPEED, SMSG_LOGIN_VERIFY_WORLD, SMSG_SET_REST_START, SMSG_TUTORIAL_FLAGS,
};
use wow_world_messages::Guid;

#[derive(Clone, Debug, Default)]
pub struct EntityView {
    pub guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub zone_id: u32,
    pub watched_faction_index: Option<i32>,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub last_move_ms: u32,
    pub movement_flags: u32,
    pub run_speed: f32,
    pub type_mask: u32,
    pub entry: u32,
    pub scale_x: f32,
    pub cast_speed: Option<f32>,
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub hidden_energy: u32,
    /// The pool a Form holds in reserve while `unit_bytes_0` shows another.
    pub reserve_pool: Option<PowerPoolView>,
    pub level: u32,
    pub faction_template: u32,
    pub target_guid: u64,
    pub channel: Option<ChannelView>,
    pub unit_bytes_0: u32,
    pub display_id: u32,
    pub native_display_id: u32,
    pub unit_flags: u32,
    pub aura_state: u32,
    pub mount_display_id: u32,
    pub base_attack_time_ms: u32,
    pub offhand_attack_time_ms: Option<u32>,
    pub dynamic_flags: u32,
    pub player_bytes: u32,
    pub player_bytes_2: u32,
    pub player_bytes_3: u32,
    pub player_flags: u32,
    pub xp: u32,
    pub rested_xp: u32,
    pub next_level_xp: u32,
    pub money: u32,
    pub unit_bytes_1: u32, // UNIT_FIELD_BYTES_1 byte 3 carries UNIT_VIS_FLAG_GHOST.
    /// UNIT_FIELD_BYTES_2 byte 0 is sheath state: 0 stowed, 1 melee, 2 ranged.
    pub unit_bytes_2: u32,
    pub strength: u32,
    pub agility: u32,
    pub stamina: u32,
    pub intellect: u32,
    pub spirit: u32,
    pub sheet_ap_base: i32,
    // Positive i16 in the low half, negative i16 in the high half.
    pub sheet_ap_modifiers: u32,
    pub sheet_ranged_ap_modifiers: u32,
    pub sheet_ap_multiplier: f32,
    pub sheet_ranged_ap_multiplier: f32,
    pub sheet_dmg_min: f32,
    pub sheet_dmg_max: f32,
    pub sheet_ranged_ap: i32,
    pub sheet_ranged_dmg_min: f32,
    pub sheet_ranged_dmg_max: f32,
    pub npc_flags: u32,
    /// A creature's UNIT_FIELD_SUMMONEDBY and UNIT_FIELD_CREATEDBY.
    pub owner_guid: u64,
    /// UNIT_FIELD_CHARM: the unit this one charms or possesses.
    pub charm_guid: u64,
    /// UNIT_FIELD_CHARMEDBY.
    pub charmer_guid: u64,
    pub home_map: u32,
    pub home_zone: u32,
    pub home_x: f32,
    pub home_y: f32,
    pub home_z: f32,
    pub guild_id: u32,
    pub guild_rank: u32,
    pub spline: Option<CreateSpline>,
    /// The Auras in the 48 client-visible slots, which vmangos `BuildValuesUpdate` writes into CREATE.
    pub auras: Vec<update_mask::AuraSlot>,
    /// A creature's main hand, off hand and ranged virtual items; a Character's stay unwritten.
    pub virtual_items: [VirtualItemView; 3],
    /// UNIT_NPC_EMOTESTATE for a held emote such as dance.
    pub emote_state: u32,
    /// The bounding radius and combat reach.
    pub model_extents: Option<ModelExtents>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelExtents {
    pub bounding_radius: f32,
    pub combat_reach: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelView {
    pub object: Option<u64>,
    pub spell_id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerPoolView {
    pub power_type: u8,
    pub current: u32,
    pub max: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreateSpline {
    pub nodes: Vec<Vector3d>,
    pub time_passed_ms: u32,
    pub duration_ms: u32,
    pub id: u32,
}

/// A Character's armor and the holy, fire, nature, frost, shadow and arcane resistances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DefenceView {
    pub armor: u32,
    pub magic_resistances: [u32; 6],
}

fn create_spline(entity: &EntityView) -> Result<Option<SplineBlock>> {
    let Some(spline) = &entity.spline else {
        return Ok(None);
    };
    anyhow::ensure!(
        spline.nodes.len() >= 4
            && spline.duration_ms > 0
            && spline.time_passed_ms < spline.duration_ms
            && spline
                .nodes
                .iter()
                .all(|node| node.x.is_finite() && node.y.is_finite() && node.z.is_finite()),
        "invalid CREATE spline"
    );
    let mut nodes = spline.nodes.clone();
    for (index, node) in nodes.iter_mut().enumerate().skip(1) {
        if spline.nodes[index] == spline.nodes[index - 1] {
            node.z += if index & 1 == 0 { 0.02 } else { 0.01 };
        }
    }
    Ok(Some(SplineBlock {
        time_passed_ms: spline.time_passed_ms,
        duration_ms: spline.duration_ms,
        id: spline.id,
        nodes,
        final_node: *spline.nodes.last().expect("validated spline has nodes"),
    }))
}

/// Skill descriptor slots must stay stable throughout the World Session.
pub fn class_static_skills(class_b: u8) -> &'static [(Skill, u16, u16)] {
    match class_b {
        1 => &[
            (Skill::Arms, 1, 1),
            // Fury and Protection arrive with their first learned spell.
            (Skill::Defense, 1, 5),
            (Skill::Unarmed, 1, 5),
            (Skill::Swords, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::Axes, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        8 => &[
            (Skill::Fire, 1, 1),
            (Skill::Frost, 1, 1),
            (Skill::Arcane, 1, 1),
            (Skill::Cloth, 1, 1),
            (Skill::Staves, 1, 5),
            (Skill::Daggers, 1, 5),
            (Skill::Wands, 1, 5),
            (Skill::Defense, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        5 => &[
            (Skill::Holy, 1, 1),
            (Skill::Discipline, 1, 1),
            // Shadow arrives with its first learned spell. Generic and Unarmed
            // are starting skills, even when a quest is the first trainer.
            (Skill::GenericDnd, 1, 1),
            (Skill::Unarmed, 1, 5),
            (Skill::Cloth, 1, 1),
            (Skill::Maces, 1, 5),
            (Skill::Staves, 1, 5),
            (Skill::Wands, 1, 5),
            (Skill::Defense, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        9 => &[
            (Skill::Affliction, 1, 1),
            (Skill::Demonology, 1, 1),
            (Skill::Destruction, 1, 1),
            (Skill::Cloth, 1, 1),
            (Skill::Daggers, 1, 5),
            (Skill::Swords, 1, 5),
            (Skill::Wands, 1, 5),
            (Skill::Defense, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        11 => &[
            (Skill::Balance, 1, 1),
            (Skill::FeralCombat, 1, 1),
            (Skill::Restoration, 1, 1),
            (Skill::Leather, 1, 1),
            (Skill::Staves, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::Unarmed, 1, 5),
            (Skill::Defense, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        2 => &[
            (Skill::Holy, 1, 1),
            (Skill::Protection, 1, 1),
            (Skill::Retribution, 1, 1),
            (Skill::Defense, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::Swords, 1, 5),
            (Skill::Mail, 1, 1),
            (Skill::LanguageCommon, 300, 300),
        ],
        3 => &[
            // Beast Mastery arrives with the first spell that teaches its skill line.
            (Skill::Marksmanship, 1, 1),
            (Skill::Survival, 1, 1),
            (Skill::Defense, 1, 5),
            (Skill::Bows, 1, 5),
            (Skill::Guns, 1, 5),
            (Skill::Daggers, 1, 5),
            (Skill::Axes, 1, 5),
            (Skill::Unarmed, 1, 5),
            (Skill::GenericDnd, 1, 1),
            (Skill::Leather, 1, 1),
            (Skill::Cloth, 1, 1),
            (Skill::LanguageCommon, 300, 300),
        ],
        4 => &[
            (Skill::Assassination, 1, 1),
            (Skill::Combat, 1, 1),
            (Skill::Subtlety, 1, 1),
            (Skill::Defense, 1, 5),
            (Skill::Daggers, 1, 5),
            (Skill::Swords, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
        7 => &[
            (Skill::ElementalCombat, 1, 1),
            (Skill::Enhancement, 1, 1),
            (Skill::Restoration, 1, 1),
            (Skill::Defense, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::Staves, 1, 5),
            (Skill::Mail, 1, 1),
            (Skill::LanguageCommon, 300, 300),
        ],
        _ => &[
            (Skill::Unarmed, 1, 5),
            (Skill::Swords, 1, 5),
            (Skill::Maces, 1, 5),
            (Skill::Axes, 1, 5),
            (Skill::Daggers, 1, 5),
            (Skill::Staves, 1, 5),
            (Skill::Defense, 1, 5),
            (Skill::LanguageCommon, 300, 300),
        ],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkillView {
    pub line: u32,
    pub current: u16,
    pub maximum: u16,
    pub temporary_bonus: i16,
    pub permanent_bonus: i16,
}

/// One Character skill slot as PLAYER_SKILL_INFO writes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillSlot {
    pub line: u16,
    pub current: u16,
    pub maximum: u16,
    pub temporary_bonus: i16,
    pub permanent_bonus: i16,
}

impl SkillSlot {
    /// The line, current and maximum, then the temporary bonus low and the permanent bonus high.
    pub(super) fn words(&self) -> [u32; 3] {
        [
            u32::from(self.line),
            u32::from(self.maximum) << 16 | u32::from(self.current),
            u32::from(self.permanent_bonus as u16) << 16 | u32::from(self.temporary_bonus as u16),
        ]
    }
}

pub fn skill_slot_layout(class_b: u8, learned: &[SkillView]) -> Vec<SkillSlot> {
    let mut lines: Vec<_> = class_static_skills(class_b)
        .iter()
        .map(|&(skill, current, maximum)| SkillSlot {
            line: skill.as_int(),
            current,
            maximum,
            ..Default::default()
        })
        .collect();
    // The 5875 Battle Shout purchase puts Fury in descriptor 13. Leave
    // unrepresented starting lines empty and fill holes before appending.
    const FURY_SLOT: usize = 13;
    for row in learned {
        let Ok(skill) = Skill::try_from(row.line) else {
            continue;
        };
        let slot = SkillSlot {
            line: skill.as_int(),
            current: row.current,
            maximum: row.maximum,
            temporary_bonus: row.temporary_bonus,
            permanent_bonus: row.permanent_bonus,
        };
        match lines.iter().position(|entry| entry.line == slot.line) {
            Some(index) => lines[index] = slot,
            None if class_b == 1 && skill == Skill::Fury && lines.len() <= FURY_SLOT => {
                lines.resize(FURY_SLOT, SkillSlot::default());
                lines.push(slot);
            }
            None => match lines.iter_mut().find(|entry| entry.line == 0) {
                Some(empty) => *empty = slot,
                None => lines.push(slot),
            },
        }
    }
    lines
}

pub(crate) fn client_player_bytes_2(bytes: u32) -> u32 {
    if bytes & 0x0000_ff00 == 0 {
        bytes | 0x0000_ee00
    } else {
        bytes
    }
}

/// A Character's UNIT_FIELD_BYTES_1 as its client reads it: with a mana or rage bar, byte 1 reads
/// 0xEE where none is stored.
pub fn client_unit_bytes_1(unit_bytes_1: u32, unit_bytes_0: u32) -> u32 {
    if matches!(unit_bytes_0 >> 24, 0 | 1) && unit_bytes_1 & 0x0000_ff00 == 0 {
        unit_bytes_1 | 0x0000_ee00
    } else {
        unit_bytes_1
    }
}

fn create_packed_bytes(entity: &EntityView) -> (u32, u32, u32) {
    let player_bytes_2 = client_player_bytes_2(entity.player_bytes_2);
    let unit_bytes_1 = client_unit_bytes_1(entity.unit_bytes_1, entity.unit_bytes_0);
    let unit_bytes_2 = if entity.unit_bytes_2 & 0x0000_ff00 == 0 {
        entity.unit_bytes_2 | 0x0000_2800
    } else {
        entity.unit_bytes_2
    };
    (player_bytes_2, unit_bytes_1, unit_bytes_2)
}

fn set_power_pool(fields: &mut UpdateMaskValues, pool: &PowerPoolView) {
    if pool.power_type < 5 {
        let offset = u16::from(pool.power_type);
        fields
            .set_u32(idx::UNIT_POWER1 + offset, pool.current)
            .set_u32(idx::UNIT_MAXPOWER1 + offset, pool.max);
    }
}

fn free_primary_professions(learned_skills: &[SkillView]) -> u32 {
    let held = learned_skills
        .iter()
        .filter(|skill| lyracore_shared::trainer::is_primary_profession_line(skill.line))
        .count();
    lyracore_shared::trainer::free_primary_profession_slots(held)
}

/// A unit's CREATE for any viewer but itself; a Character shows its equipment.
pub fn build_peer_create_object(
    entity: &EntityView,
    equipment: &[ItemInstanceView],
) -> Result<ObjectCreate> {
    build_unit_create_object(entity, false, equipment, &[])
}

fn build_unit_create_object(
    entity: &EntityView,
    is_self: bool,
    inventory: &[ItemInstanceView],
    learned_skills: &[SkillView],
) -> Result<ObjectCreate> {
    let is_player = entity.type_mask & lyracore_shared::constants::type_mask::PLAYER_BIT != 0;
    let (race_b, class_b, gender_b, power_b) = unpack4(entity.unit_bytes_0);
    // Creature templates can carry class and gender without a playable race.
    if is_player || race_b != 0 {
        Race::try_from(race_b).map_err(|_| anyhow!("invalid race {race_b}"))?;
    }
    Class::try_from(class_b).map_err(|_| anyhow!("invalid class {class_b}"))?;
    Gender::try_from(gender_b).map_err(|_| anyhow!("invalid gender {gender_b}"))?;
    Power::try_from(power_b).map_err(|_| anyhow!("invalid power {power_b}"))?;

    let mut fields = UpdateMaskValues::new();
    fields
        .set_f32(idx::OBJECT_SCALE_X, entity.scale_x)
        .set_u32(idx::UNIT_HEALTH, entity.health)
        .set_u32(idx::UNIT_MAXHEALTH, entity.max_health)
        .set_u32(idx::UNIT_LEVEL, entity.level)
        .set_u32(idx::UNIT_FACTIONTEMPLATE, entity.faction_template)
        .set_u64(idx::UNIT_TARGET, entity.target_guid)
        .set_u32(idx::UNIT_BYTES_0, entity.unit_bytes_0)
        .set_u32(idx::UNIT_DISPLAYID, entity.display_id)
        .set_u32(idx::UNIT_NATIVEDISPLAYID, entity.native_display_id)
        .set_u32(idx::UNIT_FLAGS, entity.unit_flags)
        .set_u32(idx::UNIT_BASEATTACKTIME, entity.base_attack_time_ms)
        .set_f32(idx::UNIT_MOD_CAST_SPEED, entity.cast_speed.unwrap_or(1.0));
    if entity.aura_state != 0 {
        fields.set_u32(idx::UNIT_AURASTATE, entity.aura_state);
    }
    if let Some(extents) = entity.model_extents {
        fields
            .set_f32(idx::UNIT_BOUNDINGRADIUS, extents.bounding_radius)
            .set_f32(idx::UNIT_COMBATREACH, extents.combat_reach);
    }
    if let Some(channel) = entity.channel {
        super::values::set_channel(&mut fields, channel.object, channel.spell_id);
    }
    if entity.charm_guid != 0 {
        fields.set_u64(idx::UNIT_CHARM, entity.charm_guid);
    }
    if entity.charmer_guid != 0 {
        fields.set_u64(idx::UNIT_CHARMEDBY, entity.charmer_guid);
    }
    if entity.mount_display_id != 0 {
        fields.set_u32(idx::UNIT_MOUNTDISPLAYID, entity.mount_display_id);
    }
    if entity.emote_state != 0 {
        fields.set_u32(idx::UNIT_NPC_EMOTESTATE, entity.emote_state);
    }
    let object_kind = if is_player {
        if entity.dynamic_flags != 0 {
            fields.set_u32(idx::UNIT_DYNAMIC_FLAGS, entity.dynamic_flags);
        }
        set_character_fields(&mut fields, entity, is_self, inventory, learned_skills);
        ObjectKind::Player
    } else {
        fields
            .set_u32(idx::OBJECT_ENTRY, entity.entry)
            .set_u32(idx::UNIT_BYTES_2, entity.unit_bytes_2)
            .set_u32(idx::UNIT_DYNAMIC_FLAGS, entity.dynamic_flags)
            .set_u32(idx::UNIT_NPC_FLAGS, entity.npc_flags);
        if entity.unit_bytes_1 != 0 {
            fields.set_u32(idx::UNIT_BYTES_1, entity.unit_bytes_1);
        }
        if entity.owner_guid != 0 {
            fields
                .set_u64(idx::UNIT_SUMMONEDBY, entity.owner_guid)
                .set_u64(idx::UNIT_CREATEDBY, entity.owner_guid);
        }
        for (index, value) in virtual_item_fields(&entity.virtual_items) {
            fields.set_u32(index, value);
        }
        let shown = PowerPoolView {
            power_type: (entity.unit_bytes_0 >> 24) as u8,
            current: entity.power,
            max: entity.max_power,
        };
        for pool in entity.reserve_pool.iter().chain([&shown]) {
            set_power_pool(&mut fields, pool);
        }
        ObjectKind::Unit
    };
    let offhand_attack_time_ms = if is_player {
        entity.offhand_attack_time_ms
    } else {
        Some(entity.base_attack_time_ms)
    };
    if let Some(delay) = offhand_attack_time_ms {
        fields.set_u32(idx::UNIT_OFFHANDATTACKTIME, delay);
    }
    update_mask::write_auras(&mut fields, &entity.auras);

    let spline = create_spline(entity)?;
    let spline_flag = if spline.is_some() {
        MOVEFLAG_SPLINE_ENABLED
    } else {
        0
    };
    let movement = CreateMovement::living(
        is_self,
        entity.movement_flags
            & (super::movement_info::SIMPLE_MOVE_MASK
                | lyracore_shared::movement_flags::FLYING
                | lyracore_shared::movement_flags::MOVED)
            | spline_flag,
        entity.last_move_ms,
        Vector3d {
            x: entity.x,
            y: entity.y,
            z: entity.z,
        },
        entity.orientation,
        entity.run_speed,
        spline,
    );
    let freshness = if is_self {
        CreateFreshness::New
    } else {
        CreateFreshness::Known
    };
    Ok(ObjectCreate::new(
        entity.guid,
        object_kind,
        freshness,
        movement,
        fields,
    ))
}

fn set_character_fields(
    fields: &mut UpdateMaskValues,
    entity: &EntityView,
    is_self: bool,
    inventory: &[ItemInstanceView],
    learned_skills: &[SkillView],
) {
    let power = (entity.unit_bytes_0 >> 24) as u8;
    let (player_bytes_2, unit_bytes_1, unit_bytes_2) = create_packed_bytes(entity);
    fields
        .set_u32(idx::UNIT_BYTES_1, unit_bytes_1)
        .set_u32(idx::UNIT_BYTES_2, unit_bytes_2)
        .set_u32(idx::PLAYER_BYTES, entity.player_bytes)
        .set_u32(idx::PLAYER_BYTES_2, player_bytes_2)
        .set_u32(idx::PLAYER_BYTES_3, entity.player_bytes_3)
        .set_u32(idx::PLAYER_FLAGS, entity.player_flags)
        .set_u32(idx::PLAYER_GUILDID, entity.guild_id)
        .set_u32(idx::PLAYER_GUILDRANK, entity.guild_rank);
    set_power_pool(
        fields,
        &PowerPoolView {
            power_type: lyracore_shared::packing::power_type::ENERGY,
            current: entity.hidden_energy,
            max: 100,
        },
    );
    let shown = PowerPoolView {
        power_type: power,
        current: entity.power,
        max: entity.max_power,
    };
    for pool in entity.reserve_pool.iter().chain([&shown]) {
        set_power_pool(fields, pool);
    }
    if is_self {
        fields
            .set_u32(idx::PLAYER_XP, entity.xp)
            .set_u32(idx::PLAYER_REST_STATE_EXPERIENCE, entity.rested_xp)
            .set_u32(idx::PLAYER_NEXT_LEVEL_XP, entity.next_level_xp)
            .set_u32(idx::PLAYER_FIELD_COINAGE, entity.money)
            .set_u32(
                idx::PLAYER_CHARACTER_POINTS2,
                free_primary_professions(learned_skills),
            )
            .set_u32(idx::UNIT_STAT0, entity.strength)
            .set_u32(idx::UNIT_STAT0 + 1, entity.agility)
            .set_u32(idx::UNIT_STAT0 + 2, entity.stamina)
            .set_u32(idx::UNIT_STAT0 + 3, entity.intellect)
            .set_u32(idx::UNIT_STAT0 + 4, entity.spirit)
            .set_u32(idx::UNIT_ATTACK_POWER, entity.sheet_ap_base as u32)
            .set_u32(idx::UNIT_ATTACK_POWER_MODS, entity.sheet_ap_modifiers)
            .set_f32(idx::UNIT_MINDAMAGE, entity.sheet_dmg_min)
            .set_f32(idx::UNIT_MAXDAMAGE, entity.sheet_dmg_max)
            .set_u32(idx::UNIT_RANGED_ATTACK_POWER, entity.sheet_ranged_ap as u32)
            .set_u32(
                idx::UNIT_RANGED_ATTACK_POWER_MODS,
                entity.sheet_ranged_ap_modifiers,
            )
            .set_f32(idx::UNIT_MINRANGEDDAMAGE, entity.sheet_ranged_dmg_min)
            .set_f32(idx::UNIT_MAXRANGEDDAMAGE, entity.sheet_ranged_dmg_max)
            // The paperdoll divides damage by this multiplier; zero produces infinities.
            .set_f32(idx::PLAYER_FIELD_MOD_DAMAGE_DONE_PCT, 1.0)
            .set_u32(
                idx::PLAYER_FIELD_WATCHED_FACTION_INDEX,
                entity.watched_faction_index.unwrap_or(-1) as u32,
            );
        // Attack power uses 1 + multiplier: unset reads 0, and 1.0 would double displayed AP.
        if entity.sheet_ap_multiplier != 0.0 {
            fields.set_f32(
                idx::UNIT_ATTACK_POWER_MULTIPLIER,
                entity.sheet_ap_multiplier,
            );
        }
        if entity.sheet_ranged_ap_multiplier != 0.0 {
            fields.set_f32(
                idx::UNIT_RANGED_ATTACK_POWER_MULTIPLIER,
                entity.sheet_ranged_ap_multiplier,
            );
        }
    }
    for item in inventory {
        if let Some(field) =
            inventory_field(item.slot).filter(|_| is_self && item.bank_position == 0)
        {
            fields.set_u64(field, item.guid);
        }
        if let Some(field) = visible_item_field(item.slot) {
            set_visible_item(fields, field, item);
        }
    }
}

/// The Character's own CREATE, with the fields only its owner sees.
pub fn build_self_create_object(
    entity: &EntityView,
    defence: &DefenceView,
    unspent_talent_points: u32,
    inventory: &[ItemInstanceView],
    learned_skills: &[SkillView],
    quests: &[update_mask::QuestLogSlot],
) -> Result<ObjectCreate> {
    let slots = skill_slot_layout((entity.unit_bytes_0 >> 8) as u8, learned_skills);
    build_self_create_with_slots(
        entity,
        defence,
        unspent_talent_points,
        inventory,
        learned_skills,
        &slots,
        quests,
    )
}

pub(super) fn build_self_create_with_slots(
    entity: &EntityView,
    defence: &DefenceView,
    unspent_talent_points: u32,
    inventory: &[ItemInstanceView],
    learned_skills: &[SkillView],
    slots: &[SkillSlot],
    quests: &[update_mask::QuestLogSlot],
) -> Result<ObjectCreate> {
    anyhow::ensure!(
        quests
            .iter()
            .all(|q| u16::from(q.slot) < idx::QUEST_LOG_SLOTS),
        "quest log slot outside the Character descriptor"
    );
    let mut create = build_unit_create_object(entity, true, inventory, learned_skills)?;
    let fields = create.fields_mut();
    if entity.type_mask & lyracore_shared::constants::type_mask::PLAYER_BIT != 0 {
        for (slot, skill) in (0..).zip(slots) {
            let Some(field) = skill_field(slot) else {
                break;
            };
            for (offset, word) in (0..).zip(skill.words()) {
                fields.set_u32(field + offset, word);
            }
        }
    }
    fields.set_u32(idx::PLAYER_CHARACTER_POINTS1, unspent_talent_points);
    fields.set_u32(idx::UNIT_RESISTANCES, defence.armor);
    for (offset, &resistance) in (1..).zip(&defence.magic_resistances) {
        fields.set_u32(idx::UNIT_RESISTANCES + offset, resistance);
    }
    for quest in quests {
        let field = update_mask::quest_log_field(u16::from(quest.slot), 0);
        create
            .fields_mut()
            .set_u32(field, quest.quest_id)
            .set_u32(
                field + 1,
                update_mask::pack_quest_counts(&quest.counts, quest.state),
            )
            .set_u32(field + 2, quest.timer);
    }
    Ok(create)
}

/// Build 5875 UF_FLAG_SPECIAL_INFO excludes the owner's buff breakdown.
pub fn empathy_fields(main: [f32; 2], off: [f32; 2], defence: &DefenceView) -> UpdateMaskValues {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_f32(idx::UNIT_MINDAMAGE, main[0])
        .set_f32(idx::UNIT_MAXDAMAGE, main[1])
        .set_f32(idx::UNIT_MINOFFHANDDAMAGE, off[0])
        .set_f32(idx::UNIT_MAXOFFHANDDAMAGE, off[1])
        .set_u32(idx::UNIT_RESISTANCES, defence.armor);
    for (offset, &resistance) in (1..).zip(&defence.magic_resistances) {
        fields.set_u32(idx::UNIT_RESISTANCES + offset, resistance);
    }
    fields
}

pub fn set_create_empathy(create: &mut ObjectCreate, fields: &UpdateMaskValues) {
    for (key, value) in fields.iter() {
        create.fields_mut().set_u32(key, value);
    }
}

pub fn set_summon_creator(create: &mut ObjectCreate, creator: u64, spell: u32) {
    if creator != 0 {
        create.fields_mut().set_u64(idx::UNIT_CREATEDBY, creator);
    }
    if spell != 0 {
        create
            .fields_mut()
            .set_u32(idx::UNIT_CREATED_BY_SPELL, spell);
    }
}

pub fn set_create_totem_stats(create: &mut ObjectCreate, stats: [u32; 5], base_health: u32) {
    let fields = create.fields_mut();
    for (index, value) in (idx::UNIT_STAT0..).zip(stats) {
        fields.set_u32(index, value);
    }
    fields.set_u32(idx::UNIT_BASE_HEALTH, base_health);
}

pub fn set_create_defence_details(
    create: &mut ObjectCreate,
    base_health: u32,
    resistances: &super::values::ResistanceValues,
) {
    create
        .fields_mut()
        .set_u32(idx::UNIT_BASE_HEALTH, base_health);
    super::values::set_resistance_buff_mods(create.fields_mut(), resistances);
}

pub fn set_create_sheet_stats(create: &mut ObjectCreate, stats: &SheetStatsValues) {
    set_sheet_stats(create.fields_mut(), stats);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldEntry {
    FreshLogin,
    WorldPort,
}

pub fn realm_datetime(secs_since_unix_epoch: u64) -> DateTime {
    let days = (secs_since_unix_epoch / 86_400) as i64;
    let secs_of_day = (secs_since_unix_epoch % 86_400) as u32;
    let hours = (secs_of_day / 3_600) as u8;
    let minutes = ((secs_of_day % 3_600) / 60) as u8;

    let (year, month, month_day) = lyracore_shared::calendar::civil_from_days(days);
    // Unix day zero was Thursday; vanilla numbers weekdays from Sunday, zero.
    let weekday = Weekday::try_from(((days + 4) % 7) as u32)
        .expect("(days + 4) % 7 is always 0..=6, a valid Weekday");

    DateTime::new(
        (year - 2000) as u8,
        Month::try_from(month - 1).expect("civil_from_days month is always 1..=12"),
        (month_day - 1) as u8,
        weekday,
        hours,
        minutes,
    )
}

/// Only fresh login sends LOGIN_VERIFY_WORLD, and it must precede TUTORIAL_FLAGS.
pub fn login_sequence_messages(
    entity: &EntityView,
    learned: &[u32],
    reputations: &[(i32, i32, u8)],
    player_actions: &[(u8, u32, u8)],
    entry: WorldEntry,
    unix_seconds: u64,
) -> Result<Vec<ServerOpcodeMessage>> {
    let map = Map::try_from(entity.map_id).map_err(|_| anyhow!("invalid map {}", entity.map_id))?;
    let area = Area::try_from(entity.zone_id).unwrap_or_default();
    let position = Vector3d {
        x: entity.x,
        y: entity.y,
        z: entity.z,
    };

    const ATTACK_SPELL: u32 = 6603;
    let mut known: Vec<u32> = vec![ATTACK_SPELL];
    for &id in learned {
        if !known.contains(&id) {
            known.push(id);
        }
    }
    let initial_spells: Vec<InitialSpell> = known
        .iter()
        .map(|&id| InitialSpell {
            spell_id: id as u16,
            unknown1: 0,
        })
        .collect();
    let mut action_buttons = [0u32; 120];
    for &(button, action, action_type) in player_actions {
        if (button as usize) < action_buttons.len() {
            action_buttons[button as usize] = action | ((action_type as u32) << 24);
        }
    }

    let mut msgs = Vec::new();
    if entry == WorldEntry::FreshLogin {
        msgs.push(ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(Box::new(
            SMSG_LOGIN_VERIFY_WORLD {
                map,
                position,
                orientation: entity.orientation,
            },
        )));
        msgs.push(ServerOpcodeMessage::SMSG_ACCOUNT_DATA_TIMES(Box::new(
            SMSG_ACCOUNT_DATA_TIMES { data: [0u32; 32] },
        )));
    }
    msgs.extend([
        ServerOpcodeMessage::SMSG_SET_REST_START(SMSG_SET_REST_START { unknown1: 0 }),
        ServerOpcodeMessage::SMSG_BINDPOINTUPDATE(Box::new(SMSG_BINDPOINTUPDATE {
            // Map 0 is Eastern Kingdoms, so home_map cannot use zero as an absent sentinel.
            position: Vector3d {
                x: entity.home_x,
                y: entity.home_y,
                z: entity.home_z,
            },
            map: Map::try_from(entity.home_map).unwrap_or(map),
            area: Area::try_from(entity.home_zone).unwrap_or(area),
        })),
        // The Module fills in the Account's dismissed hints.
        ServerOpcodeMessage::SMSG_TUTORIAL_FLAGS(Box::new(SMSG_TUTORIAL_FLAGS {
            tutorial_data: [0; 8],
        })),
        ServerOpcodeMessage::SMSG_INITIAL_SPELLS(Box::new(SMSG_INITIAL_SPELLS {
            unknown1: 0,
            initial_spells,
            cooldowns: vec![],
        })),
    ]);
    if entry == WorldEntry::FreshLogin {
        msgs.extend(build_set_proficiency_msgs(
            ((entity.unit_bytes_0 >> 8) & 0xFF) as u8,
            learned,
        ));
    }
    msgs.extend([
        ServerOpcodeMessage::SMSG_ACTION_BUTTONS(Box::new(SMSG_ACTION_BUTTONS {
            data: action_buttons,
        })),
        ServerOpcodeMessage::SMSG_INITIALIZE_FACTIONS(Box::new(SMSG_INITIALIZE_FACTIONS {
            // Reputation slots use Faction.dbc ReputationListID, never the faction id.
            factions: {
                let mut slots: Vec<FactionInitializer> = (0..64)
                    .map(|_| FactionInitializer {
                        flag: FactionFlag::empty(),
                        standing: 0,
                    })
                    .collect();
                for &(index, standing, flags) in reputations {
                    if let Some(slot) = usize::try_from(index).ok().and_then(|i| slots.get_mut(i)) {
                        slot.standing = standing as u32;
                        slot.flag = FactionFlag::new(flags);
                    }
                }
                slots
            },
        })),
        ServerOpcodeMessage::SMSG_LOGIN_SETTIMESPEED(SMSG_LOGIN_SETTIMESPEED {
            datetime: realm_datetime(unix_seconds),
            timescale: 0.016_666_668,
        }),
    ]);
    if entry == WorldEntry::FreshLogin {
        // vmangos sends the buttons again after its initial packets, at login only.
        msgs.push(ServerOpcodeMessage::SMSG_ACTION_BUTTONS(Box::new(
            SMSG_ACTION_BUTTONS {
                data: action_buttons,
            },
        )));
    }
    Ok(msgs)
}

pub fn build_destroy_object(guid: u64) -> SMSG_DESTROY_OBJECT {
    SMSG_DESTROY_OBJECT {
        guid: Guid::new(guid),
    }
}

// gtker writes a u16 faction slot, but build 5875 requires u32.
const SMSG_SET_FACTION_STANDING_OPCODE: u16 = 0x0124;

/// Takes `(reputation_index, standing)`: the client's 64 slots go by index, not faction id.
pub fn build_set_faction_standing_raw(standings: &[(u32, i32)]) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + standings.len() * 8);
    body.extend_from_slice(&(standings.len() as u32).to_le_bytes());
    for &(reputation_index, standing) in standings {
        body.extend_from_slice(&reputation_index.to_le_bytes());
        body.extend_from_slice(&standing.to_le_bytes());
    }
    (SMSG_SET_FACTION_STANDING_OPCODE, body)
}

pub fn set_create_damage_bonuses(create: &mut ObjectCreate, bonuses: &DamageBonusValues) {
    set_damage_bonuses(create.fields_mut(), bonuses);
}

pub fn set_create_power_costs(create: &mut ObjectCreate, costs: &PowerCostValues) {
    set_power_costs(create.fields_mut(), costs);
}

#[cfg(test)]
mod tests;
