use core::fmt;

pub const SPELL_FAMILY: &str = "spell";

pub const ITEM_FAMILY: &str = "items";

pub const QUEST_FAMILY: &str = "quests";

pub const LOOT_FAMILY: &str = "loot";

pub const CAST_FAMILY: &str = "casts";

pub const TRAINER_FAMILY: &str = "trainers";

pub const GOSSIP_FAMILY: &str = "gossip";

pub const GLOBALS_FAMILY: &str = "globals";

pub const SPELLMETA_FAMILY: &str = "spellmeta";

pub const CREATURE_FAMILY: &str = "creatures";

pub const GAMEOBJECT_FAMILY: &str = "gameobjects";

pub const CREATURE_AI_FAMILY: &str = "creature-ai";

/// The family the importer stamps for its DBC catalogues.
pub const DBC_FAMILY: &str = "dbc";

/// The family the importer stamps for pet create spells and level stats; no Package claims it.
pub const PET_FAMILY: &str = "pets";

/// The family the importer stamps for Game Events and the spawns, pools, quests, vendor items,
/// creature data and mails they switch; no Package claims it.
pub const EVENT_FAMILY: &str = "events";

/// The family of the door and button collision models `--go-models` loads.
pub const GO_MODEL_FAMILY: &str = "go-models";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Table {
    Spell,
    SpellEffect,
    Item,
    Quest,
    QuestText,
    QuestObjective,
    QuestCastObjective,
    QuestRewardItem,
    QuestRewardChoice,
    QuestFlags,
    PickpocketLoot,
    GameobjectLoot,
    SkinningLoot,
    FishingLoot,
    CreatureCast,
    CreatureSpell,
    CreatureSpellList,
    CreatureSpellListSlot,
    TrainerSpell,
    GossipMenu,
    GossipMenuProfile,
    GossipMenuProfileOption,
    GossipOption,
    NpcText,
    NpcTextSlot,
    ClassLevelStats,
    LevelStats,
    StartPosition,
    GraveyardZone,
    AreatriggerTeleport,
    CreateinfoSpell,
    CreateinfoAction,
    SpellChain,
    SpellLearn,
    SpellProcEvent,
    CreatureTemplate,
    CreatureSpawn,
    GameobjectTemplate,
    GameobjectTrap,
    GameobjectSpawn,
    CreatureAiBroadcastText,
    CreatureAiSummon,
    QuestEventRequirement,
    Form,
    FormSpell,
    SpellForm,
    SpellFollowUp,
}

impl Table {
    pub const ALL: &'static [Self] = &[
        Self::Spell,
        Self::SpellEffect,
        Self::Item,
        Self::Quest,
        Self::QuestText,
        Self::QuestObjective,
        Self::QuestCastObjective,
        Self::QuestRewardItem,
        Self::QuestRewardChoice,
        Self::QuestFlags,
        Self::PickpocketLoot,
        Self::GameobjectLoot,
        Self::SkinningLoot,
        Self::FishingLoot,
        Self::CreatureCast,
        Self::CreatureSpell,
        Self::CreatureSpellList,
        Self::CreatureSpellListSlot,
        Self::TrainerSpell,
        Self::GossipMenu,
        Self::GossipMenuProfile,
        Self::GossipMenuProfileOption,
        Self::GossipOption,
        Self::NpcText,
        Self::NpcTextSlot,
        Self::ClassLevelStats,
        Self::LevelStats,
        Self::StartPosition,
        Self::GraveyardZone,
        Self::AreatriggerTeleport,
        Self::CreateinfoSpell,
        Self::CreateinfoAction,
        Self::SpellChain,
        Self::SpellLearn,
        Self::SpellProcEvent,
        Self::CreatureTemplate,
        Self::CreatureSpawn,
        Self::GameobjectTemplate,
        Self::GameobjectTrap,
        Self::GameobjectSpawn,
        Self::CreatureAiBroadcastText,
        Self::CreatureAiSummon,
        Self::QuestEventRequirement,
        Self::Form,
        Self::FormSpell,
        Self::SpellForm,
        Self::SpellFollowUp,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spell => "game_spell",
            Self::SpellEffect => "game_spell_effect",
            Self::Item => "game_item_template",
            Self::Quest => "game_quest_template",
            Self::QuestText => "game_quest_text",
            Self::QuestObjective => "game_quest_objective",
            Self::QuestCastObjective => "game_quest_cast_objective",
            Self::QuestRewardItem => "game_quest_reward_item",
            Self::QuestRewardChoice => "game_quest_reward_choice",
            Self::QuestFlags => "game_quest_flags",
            Self::PickpocketLoot => "game_pickpocket_loot",
            Self::GameobjectLoot => "game_gameobject_loot",
            Self::SkinningLoot => "game_skinning_loot",
            Self::FishingLoot => "game_fishing_loot",
            Self::CreatureCast => "game_creature_cast",
            Self::CreatureSpell => "game_creature_spell",
            Self::CreatureSpellList => "game_creature_spell_list",
            Self::CreatureSpellListSlot => "game_creature_spell_list_slot",
            Self::TrainerSpell => "game_trainer_spell",
            Self::GossipMenu => "game_gossip_menu",
            Self::GossipMenuProfile => "game_gossip_menu_profile",
            Self::GossipMenuProfileOption => "game_gossip_menu_profile_option",
            Self::GossipOption => "game_gossip_option",
            Self::NpcText => "game_npc_text",
            Self::NpcTextSlot => "game_npc_text_slot",
            Self::ClassLevelStats => "game_class_level_stats",
            Self::LevelStats => "game_level_stats",
            Self::StartPosition => "game_start_position",
            Self::GraveyardZone => "game_graveyard_zone",
            Self::AreatriggerTeleport => "game_areatrigger_teleport",
            Self::CreateinfoSpell => "game_createinfo_spell",
            Self::CreateinfoAction => "game_createinfo_action",
            Self::SpellChain => "game_spell_chain",
            Self::SpellLearn => "game_spell_learn",
            Self::SpellProcEvent => "game_spell_proc_event",
            Self::CreatureTemplate => "game_creature_template",
            Self::CreatureSpawn => "game_creature_spawn",
            Self::GameobjectTemplate => "game_gameobject_template",
            Self::GameobjectTrap => "game_gameobject_trap",
            Self::GameobjectSpawn => "game_gameobject",
            Self::CreatureAiBroadcastText => "game_creature_ai_broadcast_text",
            Self::CreatureAiSummon => "game_creature_ai_summon",
            Self::QuestEventRequirement => "game_quest_event_requirement",
            Self::Form => "game_form",
            Self::FormSpell => "game_form_spell",
            Self::SpellForm => "game_spell_form",
            Self::SpellFollowUp => "game_spell_follow_up",
        }
    }

    #[must_use]
    pub const fn family(self) -> &'static str {
        match self {
            Self::Spell
            | Self::SpellEffect
            | Self::Form
            | Self::FormSpell
            | Self::SpellForm
            | Self::SpellFollowUp => SPELL_FAMILY,
            Self::Item => ITEM_FAMILY,
            Self::Quest
            | Self::QuestText
            | Self::QuestObjective
            | Self::QuestCastObjective
            | Self::QuestRewardItem
            | Self::QuestRewardChoice
            | Self::QuestFlags => QUEST_FAMILY,
            Self::PickpocketLoot
            | Self::GameobjectLoot
            | Self::SkinningLoot
            | Self::FishingLoot => LOOT_FAMILY,
            Self::CreatureCast
            | Self::CreatureSpell
            | Self::CreatureSpellList
            | Self::CreatureSpellListSlot => CAST_FAMILY,
            Self::TrainerSpell => TRAINER_FAMILY,
            Self::GossipMenu
            | Self::GossipMenuProfile
            | Self::GossipMenuProfileOption
            | Self::GossipOption
            | Self::NpcText
            | Self::NpcTextSlot => GOSSIP_FAMILY,
            Self::ClassLevelStats
            | Self::LevelStats
            | Self::StartPosition
            | Self::GraveyardZone
            | Self::AreatriggerTeleport
            | Self::CreateinfoSpell
            | Self::CreateinfoAction => GLOBALS_FAMILY,
            Self::SpellChain | Self::SpellLearn | Self::SpellProcEvent => SPELLMETA_FAMILY,
            Self::CreatureTemplate | Self::CreatureSpawn => CREATURE_FAMILY,
            Self::GameobjectTemplate | Self::GameobjectTrap | Self::GameobjectSpawn => {
                GAMEOBJECT_FAMILY
            }
            Self::CreatureAiBroadcastText
            | Self::CreatureAiSummon
            | Self::QuestEventRequirement => CREATURE_AI_FAMILY,
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "game_spell" => Some(Self::Spell),
            "game_spell_effect" => Some(Self::SpellEffect),
            "game_item_template" => Some(Self::Item),
            "game_quest_template" => Some(Self::Quest),
            "game_quest_text" => Some(Self::QuestText),
            "game_quest_objective" => Some(Self::QuestObjective),
            "game_quest_cast_objective" => Some(Self::QuestCastObjective),
            "game_quest_reward_item" => Some(Self::QuestRewardItem),
            "game_quest_reward_choice" => Some(Self::QuestRewardChoice),
            "game_quest_flags" => Some(Self::QuestFlags),
            "game_pickpocket_loot" => Some(Self::PickpocketLoot),
            "game_gameobject_loot" => Some(Self::GameobjectLoot),
            "game_skinning_loot" => Some(Self::SkinningLoot),
            "game_fishing_loot" => Some(Self::FishingLoot),
            "game_creature_cast" => Some(Self::CreatureCast),
            "game_creature_spell" => Some(Self::CreatureSpell),
            "game_creature_spell_list" => Some(Self::CreatureSpellList),
            "game_creature_spell_list_slot" => Some(Self::CreatureSpellListSlot),
            "game_trainer_spell" => Some(Self::TrainerSpell),
            "game_gossip_menu" => Some(Self::GossipMenu),
            "game_gossip_menu_profile" => Some(Self::GossipMenuProfile),
            "game_gossip_menu_profile_option" => Some(Self::GossipMenuProfileOption),
            "game_gossip_option" => Some(Self::GossipOption),
            "game_npc_text" => Some(Self::NpcText),
            "game_npc_text_slot" => Some(Self::NpcTextSlot),
            "game_class_level_stats" => Some(Self::ClassLevelStats),
            "game_level_stats" => Some(Self::LevelStats),
            "game_start_position" => Some(Self::StartPosition),
            "game_graveyard_zone" => Some(Self::GraveyardZone),
            "game_areatrigger_teleport" => Some(Self::AreatriggerTeleport),
            "game_createinfo_spell" => Some(Self::CreateinfoSpell),
            "game_createinfo_action" => Some(Self::CreateinfoAction),
            "game_spell_chain" => Some(Self::SpellChain),
            "game_spell_learn" => Some(Self::SpellLearn),
            "game_spell_proc_event" => Some(Self::SpellProcEvent),
            "game_creature_template" => Some(Self::CreatureTemplate),
            "game_creature_spawn" => Some(Self::CreatureSpawn),
            "game_gameobject_template" => Some(Self::GameobjectTemplate),
            "game_gameobject_trap" => Some(Self::GameobjectTrap),
            "game_gameobject" => Some(Self::GameobjectSpawn),
            "game_creature_ai_broadcast_text" => Some(Self::CreatureAiBroadcastText),
            "game_creature_ai_summon" => Some(Self::CreatureAiSummon),
            "game_quest_event_requirement" => Some(Self::QuestEventRequirement),
            "game_form" => Some(Self::Form),
            "game_form_spell" => Some(Self::FormSpell),
            "game_spell_form" => Some(Self::SpellForm),
            "game_spell_follow_up" => Some(Self::SpellFollowUp),
            _ => None,
        }
    }

    /// The columns a Package may claim, in stored order: every non-key column of the row the
    /// Module reflects, less `unclaimable_columns`.
    #[must_use]
    pub const fn columns(self) -> &'static [Column] {
        crate::claim_columns::columns(self)
    }

    /// Non-key columns no Package may claim. docs/package-delta-format.md gives each reason.
    #[must_use]
    pub const fn unclaimable_columns(self) -> &'static [&'static str] {
        match self {
            Self::Spell => &["max_duration_ms"],
            Self::SpellEffect => &["points_per_combo"],
            // Source-specific metadata. Package grants are active and their proc
            // filter is shared across effects.
            Self::SpellLearn => &["inactive"],
            Self::SpellProcEvent => &["effect_masks", "mask_0", "mask_1", "mask_2"],
            Self::CreatureSpawn => &[
                "respawn_at",
                "despawn_at",
                "life_seq",
                "instance_id",
                "source_guid",
            ],
            Self::GameobjectSpawn => &[
                "created_at",
                "respawn_at_micros",
                "instance_id",
                "grid_x",
                "grid_y",
                "cell",
                "despawned",
                "spawn_flags",
            ],
            _ => &[],
        }
    }

    /// Whether `name` is a column the claim key carries, which a claim cannot name as a field.
    #[must_use]
    pub fn is_key_column(self, name: &str) -> bool {
        match self {
            Self::Spell | Self::SpellChain | Self::SpellProcEvent | Self::SpellFollowUp => {
                name == "spell_id"
            }
            Self::SpellEffect => matches!(name, "id" | "spell_id" | "effect_index"),
            Self::Item
            | Self::Quest
            | Self::GossipMenu
            | Self::CreatureTemplate
            | Self::GameobjectTemplate
            | Self::GameobjectTrap => name == "entry",
            Self::QuestText | Self::QuestFlags => name == "quest_entry",
            Self::QuestObjective | Self::QuestCastObjective => {
                matches!(name, "id" | "quest_entry" | "obj_index")
            }
            Self::QuestRewardItem => matches!(name, "id" | "quest_entry" | "item_entry"),
            Self::QuestRewardChoice => matches!(name, "id" | "quest_entry" | "choice_index"),
            Self::PickpocketLoot
            | Self::GameobjectLoot
            | Self::SkinningLoot
            | Self::FishingLoot
            | Self::CreatureSpell
            | Self::CreatureSpellListSlot
            | Self::TrainerSpell
            | Self::NpcTextSlot
            | Self::CreateinfoSpell
            | Self::SpellLearn
            | Self::CreatureAiBroadcastText
            | Self::CreatureAiSummon
            | Self::QuestEventRequirement => name == "id",
            Self::CreatureCast | Self::CreatureSpellList => name == "creature_entry",
            Self::GossipMenuProfile => name == "menu_id",
            Self::GossipMenuProfileOption
            | Self::GossipOption
            | Self::GraveyardZone
            | Self::CreateinfoAction => name == "row_id",
            Self::NpcText => name == "text_id",
            Self::ClassLevelStats => name == "class" || name == "level",
            Self::LevelStats => name == "race" || name == "class" || name == "level",
            Self::StartPosition => name == "race" || name == "class",
            Self::AreatriggerTeleport => name == "trigger_id",
            Self::CreatureSpawn => matches!(name, "guid" | "map_id" | "entry" | "spawn_id"),
            Self::GameobjectSpawn => matches!(name, "guid" | "map_id" | "spawn_id"),
            Self::Form => name == "form_id",
            Self::FormSpell | Self::SpellForm => matches!(name, "id" | "form_id" | "spell_id"),
        }
    }

    /// Whether a Package insert may omit `name`, which then takes its declared `#[default]`.
    #[must_use]
    pub fn column_has_default(self, name: &str) -> bool {
        self.columns()
            .iter()
            .any(|column| column.name == name && column.has_default)
    }

    #[must_use]
    pub fn column_type(self, name: &str) -> Option<FieldType> {
        self.columns()
            .iter()
            .find(|column| column.name == name)
            .map(|column| column.ty)
    }
}

impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    pub name: &'static str,
    pub ty: FieldType,
    pub has_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldType {
    U8,
    U16,
    U32,
    U64,
    I32,
    F32,
    Bool,
    Str,
}

impl FieldType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::I32 => "i32",
            Self::F32 => "f32",
            Self::Bool => "bool",
            Self::Str => "string",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "i32" => Some(Self::I32),
            "f32" => Some(Self::F32),
            "bool" => Some(Self::Bool),
            "string" => Some(Self::Str),
            _ => None,
        }
    }
}

impl fmt::Display for FieldType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I32(i32),
    F32(f32),
    Bool(bool),
    Str(String),
}

impl FieldValue {
    #[must_use]
    pub const fn field_type(&self) -> FieldType {
        match self {
            Self::U8(_) => FieldType::U8,
            Self::U16(_) => FieldType::U16,
            Self::U32(_) => FieldType::U32,
            Self::U64(_) => FieldType::U64,
            Self::I32(_) => FieldType::I32,
            Self::F32(_) => FieldType::F32,
            Self::Bool(_) => FieldType::Bool,
            Self::Str(_) => FieldType::Str,
        }
    }
}

impl fmt::Display for FieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::canonical::scalar_literal(self))
    }
}
