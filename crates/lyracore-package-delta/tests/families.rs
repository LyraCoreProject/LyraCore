use lyracore_package_delta::{
    Table, CAST_FAMILY, CREATURE_AI_FAMILY, CREATURE_FAMILY, GAMEOBJECT_FAMILY, GLOBALS_FAMILY,
    GOSSIP_FAMILY, ITEM_FAMILY, LOOT_FAMILY, QUEST_FAMILY, SPELLMETA_FAMILY, SPELL_FAMILY,
    TRAINER_FAMILY,
};

#[test]
fn every_table_in_the_catalogue_parses_back_to_itself() {
    for table in Table::ALL {
        let name = match table {
            Table::Spell => "game_spell",
            Table::SpellEffect => "game_spell_effect",
            Table::Item => "game_item_template",
            Table::Quest => "game_quest_template",
            Table::QuestText => "game_quest_text",
            Table::QuestObjective => "game_quest_objective",
            Table::QuestCastObjective => "game_quest_cast_objective",
            Table::QuestRewardItem => "game_quest_reward_item",
            Table::QuestRewardChoice => "game_quest_reward_choice",
            Table::QuestFlags => "game_quest_flags",
            Table::PickpocketLoot => "game_pickpocket_loot",
            Table::GameobjectLoot => "game_gameobject_loot",
            Table::SkinningLoot => "game_skinning_loot",
            Table::FishingLoot => "game_fishing_loot",
            Table::CreatureCast => "game_creature_cast",
            Table::CreatureSpell => "game_creature_spell",
            Table::CreatureSpellList => "game_creature_spell_list",
            Table::CreatureSpellListSlot => "game_creature_spell_list_slot",
            Table::TrainerSpell => "game_trainer_spell",
            Table::GossipMenu => "game_gossip_menu",
            Table::GossipMenuProfile => "game_gossip_menu_profile",
            Table::GossipMenuProfileOption => "game_gossip_menu_profile_option",
            Table::GossipOption => "game_gossip_option",
            Table::NpcText => "game_npc_text",
            Table::NpcTextSlot => "game_npc_text_slot",
            Table::ClassLevelStats => "game_class_level_stats",
            Table::LevelStats => "game_level_stats",
            Table::StartPosition => "game_start_position",
            Table::GraveyardZone => "game_graveyard_zone",
            Table::AreatriggerTeleport => "game_areatrigger_teleport",
            Table::CreateinfoSpell => "game_createinfo_spell",
            Table::CreateinfoAction => "game_createinfo_action",
            Table::SpellChain => "game_spell_chain",
            Table::SpellLearn => "game_spell_learn",
            Table::SpellProcEvent => "game_spell_proc_event",
            Table::CreatureTemplate => "game_creature_template",
            Table::CreatureSpawn => "game_creature_spawn",
            Table::GameobjectTemplate => "game_gameobject_template",
            Table::GameobjectTrap => "game_gameobject_trap",
            Table::GameobjectSpawn => "game_gameobject",
            Table::CreatureAiBroadcastText => "game_creature_ai_broadcast_text",
            Table::CreatureAiSummon => "game_creature_ai_summon",
            Table::QuestEventRequirement => "game_quest_event_requirement",
            Table::Form => "game_form",
            Table::FormSpell => "game_form_spell",
            Table::SpellForm => "game_spell_form",
            Table::SpellFollowUp => "game_spell_follow_up",
        };

        assert_eq!(table.as_str(), name);
        assert_eq!(Table::parse(name), Some(*table));
    }

    assert_eq!(
        Table::ALL.len(),
        47,
        "a table reached the enum without reaching `Table::ALL`"
    );
}

#[test]
fn the_spell_tables_belong_to_the_spell_import_family() {
    for table in [
        Table::Spell,
        Table::SpellEffect,
        Table::Form,
        Table::FormSpell,
        Table::SpellForm,
        Table::SpellFollowUp,
    ] {
        assert_eq!(table.family(), SPELL_FAMILY, "{table}");
    }
    assert_eq!(SPELL_FAMILY, "spell");
}

#[test]
fn the_item_table_belongs_to_the_items_import_family() {
    assert_eq!(Table::Item.family(), ITEM_FAMILY);
    assert_eq!(ITEM_FAMILY, "items");
}

#[test]
fn the_quest_tables_belong_to_the_quests_import_family() {
    for table in [
        Table::Quest,
        Table::QuestText,
        Table::QuestObjective,
        Table::QuestCastObjective,
        Table::QuestRewardItem,
        Table::QuestRewardChoice,
        Table::QuestFlags,
    ] {
        assert_eq!(table.family(), QUEST_FAMILY, "{table}");
    }
    assert_eq!(QUEST_FAMILY, "quests");
}

#[test]
fn the_loot_tables_belong_to_the_loot_import_family() {
    for table in [
        Table::PickpocketLoot,
        Table::GameobjectLoot,
        Table::SkinningLoot,
        Table::FishingLoot,
    ] {
        assert_eq!(table.family(), LOOT_FAMILY, "{table}");
    }
    assert_eq!(LOOT_FAMILY, "loot");
}

#[test]
fn the_cast_tables_belong_to_the_casts_import_family() {
    for table in [
        Table::CreatureCast,
        Table::CreatureSpell,
        Table::CreatureSpellList,
        Table::CreatureSpellListSlot,
    ] {
        assert_eq!(table.family(), CAST_FAMILY, "{table}");
    }
    assert_eq!(CAST_FAMILY, "casts");
}

#[test]
fn the_trainer_table_belongs_to_the_trainers_import_family() {
    assert_eq!(Table::TrainerSpell.family(), TRAINER_FAMILY);
    assert_eq!(TRAINER_FAMILY, "trainers");
}

#[test]
fn the_gossip_tables_belong_to_the_gossip_import_family() {
    for table in [
        Table::GossipMenu,
        Table::GossipMenuProfile,
        Table::GossipMenuProfileOption,
        Table::GossipOption,
        Table::NpcText,
        Table::NpcTextSlot,
    ] {
        assert_eq!(table.family(), GOSSIP_FAMILY, "{table}");
    }
    assert_eq!(GOSSIP_FAMILY, "gossip");
}

#[test]
fn the_globals_tables_belong_to_the_globals_import_family() {
    for table in [
        Table::ClassLevelStats,
        Table::LevelStats,
        Table::StartPosition,
        Table::GraveyardZone,
        Table::AreatriggerTeleport,
        Table::CreateinfoSpell,
        Table::CreateinfoAction,
    ] {
        assert_eq!(table.family(), GLOBALS_FAMILY, "{table}");
    }
    assert_eq!(GLOBALS_FAMILY, "globals");
}

#[test]
fn the_spell_metadata_tables_belong_to_the_spellmeta_import_family() {
    for table in [Table::SpellChain, Table::SpellLearn, Table::SpellProcEvent] {
        assert_eq!(table.family(), SPELLMETA_FAMILY, "{table}");
    }
    assert_eq!(SPELLMETA_FAMILY, "spellmeta");
    assert_ne!(Table::SpellChain.family(), Table::Spell.family());
}

#[test]
fn the_creature_tables_belong_to_the_creatures_import_family() {
    for table in [Table::CreatureTemplate, Table::CreatureSpawn] {
        assert_eq!(table.family(), CREATURE_FAMILY, "{table}");
    }
    assert_eq!(CREATURE_FAMILY, "creatures");
}

#[test]
fn the_gameobject_tables_belong_to_the_gameobjects_import_family() {
    for table in [
        Table::GameobjectTemplate,
        Table::GameobjectTrap,
        Table::GameobjectSpawn,
    ] {
        assert_eq!(table.family(), GAMEOBJECT_FAMILY, "{table}");
    }
    assert_eq!(GAMEOBJECT_FAMILY, "gameobjects");
}

#[test]
fn the_gameobject_loot_table_stays_with_the_loot_family() {
    assert_eq!(Table::GameobjectLoot.family(), LOOT_FAMILY);
    assert_ne!(Table::GameobjectLoot.family(), GAMEOBJECT_FAMILY);
}

#[test]
fn the_eventai_catalogue_tables_belong_to_the_creature_ai_import_family() {
    for table in [
        Table::CreatureAiBroadcastText,
        Table::CreatureAiSummon,
        Table::QuestEventRequirement,
    ] {
        assert_eq!(table.family(), CREATURE_AI_FAMILY, "{table}");
    }
    assert_eq!(CREATURE_AI_FAMILY, "creature-ai");
}

#[test]
fn the_quest_event_requirement_table_stays_with_the_creature_ai_family() {
    assert_eq!(Table::QuestEventRequirement.family(), CREATURE_AI_FAMILY);
    assert_ne!(Table::QuestEventRequirement.family(), QUEST_FAMILY);
}

#[test]
fn no_eventai_definition_table_is_claimable() {
    for name in [
        "game_creature_ai_definition",
        "game_creature_ai_relay_definition",
        "game_creature_ai_state",
        "game_creature_ai_rule_state",
        "game_creature_ai_spell_metadata",
    ] {
        assert!(Table::parse(name).is_none(), "{name}");
    }
}

#[test]
fn every_family_name_is_a_lowercase_import_family_name() {
    for table in Table::ALL {
        let family = table.family();

        assert!(!family.is_empty(), "`{table}` names no family");
        assert!(
            family.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
            "`{table}` names family `{family}`"
        );
    }
}

#[test]
fn every_table_has_claimable_columns() {
    for table in Table::ALL {
        assert!(
            !table.columns().is_empty(),
            "`{table}` has no claimable column"
        );
    }
}
