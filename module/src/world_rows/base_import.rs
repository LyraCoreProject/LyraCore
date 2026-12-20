use std::fmt::Display;

use lyracore_package_delta::ids::{
    CREATEINFO_START_ITEM_ID_FLOOR, CURATED_RESERVED_ID_FLOOR, CURATED_TRAINER_ID_CEIL,
    CURATED_TRAINER_ID_FLOOR, FIXTURE_SPELL_ID_FLOOR, OPERATOR_TEMPLATE_ID_FLOOR,
    PACKAGE_FORM_ID_FLOOR,
};
use lyracore_package_delta::{
    CAST_FAMILY, CREATURE_AI_FAMILY, CREATURE_FAMILY, DBC_FAMILY, EVENT_FAMILY, GAMEOBJECT_FAMILY,
    GLOBALS_FAMILY, GOSSIP_FAMILY, GO_MODEL_FAMILY, ITEM_FAMILY, LOOT_FAMILY, PET_FAMILY,
    QUEST_FAMILY, SPELLMETA_FAMILY, SPELL_FAMILY, TRAINER_FAMILY,
};
use lyracore_shared::battleground::IMPORT_FAMILY as BATTLEGROUND_FAMILY;
use spacetimedb::table::TableInternal;
use spacetimedb::{DeserializeOwned, Local, ReducerContext, Table};

use super::{decode_rows, LoadMode};
use crate::areatrigger::game_areatrigger_locale;
use crate::auction::bot::game_auction_house_bot;
use crate::battleground::tables::{
    game_battleground_entrance, game_battleground_loot, game_battleground_spawn,
    game_battleground_template, game_battleground_text, game_battlemaster,
};
use crate::config::game_cinematic_waypoint;
use crate::creatures::catalogue::{
    game_creature_charm_spell, game_creature_defense, game_creature_display,
    game_creature_equipment, game_creature_level_stats, game_creature_pet_spell_list,
    game_display_combat_reach, game_pet_create_spell, game_pet_level_stats, game_pet_name_part,
    game_pet_owner_aura, game_pet_teach_spell,
};
use crate::creatures::eventai::tables::game_creature_ai_spell_metadata;
use crate::creatures::linking::{game_creature_aggro_link, game_creature_spawn_link};
use crate::creatures::patrol::{game_creature_formation, game_creature_script_waypoint};
use crate::creatures::population::{
    game_creature_population, game_creature_population_member, game_creature_population_selection,
};
use crate::faction::{
    game_creature_onkill_reputation, game_reputation_reward_rate, game_reputation_spillover,
};
use crate::form::tables::{game_form, game_form_spell};
use crate::game_events::mail::game_event_mail;
use crate::game_events::{
    game_event, game_event_creature_data, game_event_link, game_event_pool, game_event_quest,
    game_event_status,
};
use crate::gameobject::{
    game_gameobject_capture_point, game_gameobject_pool, game_gameobject_pool_link,
    game_gameobject_pool_member, game_gameobject_query, game_gameobject_requirement,
    game_gameobject_ritual, game_gameobject_script_start, game_gameobject_sight,
    game_gameobject_summoned_spawn, game_gameobject_template, game_gameobject_trap,
    game_gameobject_visibility,
};
use crate::gossip::{
    game_gossip_option_detail, game_gossip_script, game_gossip_spawn_greeting,
    game_point_of_interest,
};
use crate::items::tables::{
    game_durability_cost, game_durability_quality, game_item_query, game_item_required_target,
    game_item_set_bonus, game_item_set_item, game_item_wrapper, game_page_text, game_vendor_stock,
};
use crate::items::temporary_enchantment::game_spell_enchant_charges;
use crate::meeting_stone::game_meeting_stone;
use crate::mount::game_mountable_display;
use crate::operator_content::spells::game_operator_spell_source;
use crate::quest::{
    game_quest_acceptance, game_quest_availability, game_quest_emote, game_quest_flags,
    game_quest_greeting, game_quest_no_spillover, game_quest_prerequisite, game_quest_presentation,
    game_quest_script, game_quest_source_requirement,
};
use crate::spell::chance_on_hit::game_enchant_proc_rate;
use crate::spell::stacking::{game_spell_group, game_spell_group_rule};
use crate::spell::tables::{
    game_spell, game_spell_effect, game_spell_follow_up, game_spell_form, game_spell_reagent,
    game_spell_tool,
};
use crate::spell::tables::{
    game_spell_area, game_spell_area_mode, game_spell_book_successor, game_spell_cone,
    game_spell_script_target, game_spell_target_position, game_spell_threat,
};
use crate::stats::{game_crit_per_agility, game_dodge_per_agility};
use crate::trainer::{game_trainer_greeting, game_trainer_prerequisite, game_trainer_race};
use crate::transport::{game_transport, game_transport_animation};
use crate::{
    game_area, game_area_trigger, game_areatrigger_teleport, game_auction_house,
    game_char_base_info, game_class_level_stats, game_createinfo_action, game_createinfo_spell,
    game_creature_family, game_creature_loot, game_creature_spell_list,
    game_creature_spell_list_slot, game_faction, game_faction_template, game_graveyard,
    game_graveyard_zone, game_item_enchantment, game_item_property_weight,
    game_item_random_property, game_item_template, game_level_stats, game_lock, game_mail_template,
    game_map, game_npc_vendor, game_race_info, game_skill_ability, game_skill_availability,
    game_skill_line, game_start_item, game_start_position, game_talent, game_talent_tab,
    game_tavern_area_trigger, game_taxi_node, game_taxi_path, game_taxi_path_node,
    game_taxi_path_transition,
};
use crate::{
    game_creature_ai_broadcast_text, game_creature_ai_summon, game_creature_cast,
    game_creature_quest, game_creature_spell, game_fishing_loot, game_gameobject_loot,
    game_gameobject_quest, game_gossip_condition, game_gossip_greeting, game_gossip_menu,
    game_gossip_menu_profile, game_gossip_menu_profile_greeting, game_gossip_menu_profile_option,
    game_gossip_option, game_item_loot, game_mail_loot, game_npc_text, game_npc_text_slot,
    game_pickpocket_loot, game_quest_cast_objective, game_quest_event_requirement,
    game_quest_objective, game_quest_reward_choice, game_quest_reward_item, game_quest_reward_mail,
    game_quest_template, game_quest_text, game_skinning_loot, game_spell_chain, game_spell_learn,
    game_spell_proc_event, game_trainer_spell,
};
use crate::{game_creature_template, game_creature_waypoint};
use crate::{game_disenchant_loot, game_item_disenchant};
/// One arm: `$table` keyed by `$key`, owning the stored rows `$owned` admits.
macro_rules! keyed {
    ($db:ident, $mode:ident, $rows:ident, $table:ident . $key:ident, |$row:pat_param| $owned:expr) => {
        write(
            $db.$table(),
            $mode,
            $rows,
            |$row| $owned,
            |row| row.$key,
            |key| $db.$table().$key().delete(key),
        )
    };
}

/// `keyed!` for a table whose `Scoped` loads list `$scope` keys.
macro_rules! scoped {
    ($db:ident, $mode:ident, $rows:ident, $table:ident . $key:ident, |$row:pat_param| $owned:expr, |$scoped:pat_param| $scope:expr) => {
        write_scoped(
            $db.$table(),
            $mode,
            $rows,
            |$row| $owned,
            Some(&|$scoped| $scope),
            |row| row.$key,
            (|key| $db.$table().$key().delete(key), |_| {}),
        )
    };
}

/// Each arm names the stored rows a base import of `family` owns in `table`: a `Clear` deletes
/// only those, and a batch row outside them is refused. `docs/data-ingestion.md` lists, per family,
/// what a reimport keeps, replaces and clears.
pub(super) fn load(
    ctx: &ReducerContext,
    family: &str,
    table: &str,
    mode: LoadMode,
    rows: &[u8],
) -> Result<(), String> {
    let db = &ctx.db;
    match (family, table) {
        (ITEM_FAMILY, "game_auction_house_bot") => {
            keyed!(db, mode, rows, game_auction_house_bot.id, |row| row.id > 0)
        }
        (ITEM_FAMILY, "game_item_template") => write(
            db.game_item_template(),
            mode,
            rows,
            |row| row.entry > 0 && row.entry < OPERATOR_TEMPLATE_ID_FLOOR,
            |row| row.entry,
            |entry| db.game_item_template().entry().delete(entry),
        ),
        (ITEM_FAMILY, "game_creature_loot") => write(
            db.game_creature_loot(),
            mode,
            rows,
            |row| names_only_base_templates(row.creature_entry, row.item_entry),
            |row| row.id,
            |id| db.game_creature_loot().id().delete(id),
        ),
        (ITEM_FAMILY, "game_npc_vendor") => {
            if mode == LoadMode::Clear {
                clear_vendor_stock(db);
            }
            write(
                db.game_npc_vendor(),
                mode,
                rows,
                |row| names_only_base_templates(row.creature_entry, row.item_entry),
                |row| row.id,
                |id| db.game_npc_vendor().id().delete(id),
            )
        }
        (ITEM_FAMILY, "game_item_property_weight") => write(
            db.game_item_property_weight(),
            mode,
            rows,
            |row| row.id > 0,
            |row| row.id,
            |id| db.game_item_property_weight().id().delete(id),
        ),
        (ITEM_FAMILY, "game_item_required_target") => {
            keyed!(db, mode, rows, game_item_required_target.id, |row| {
                names_only_base_templates(row.creature_entry, row.item_entry)
            })
        }
        (ITEM_FAMILY, "game_item_query") => {
            keyed!(db, mode, rows, game_item_query.entry, |row| row.entry > 0
                && row.entry < OPERATOR_TEMPLATE_ID_FLOOR)
        }
        (ITEM_FAMILY, "game_item_set_item") => {
            keyed!(db, mode, rows, game_item_set_item.entry, |row| row.entry
                > 0)
        }
        (ITEM_FAMILY, "game_item_wrapper") => {
            keyed!(db, mode, rows, game_item_wrapper.entry, |row| row.entry > 0)
        }
        (ITEM_FAMILY, "game_page_text") => {
            keyed!(db, mode, rows, game_page_text.page_id, |row| row.page_id
                > 0)
        }
        (QUEST_FAMILY, "game_quest_script") => write(
            db.game_quest_script(),
            mode,
            rows,
            |row| row.quest_entry > 0,
            |row| row.quest_entry,
            |entry| db.game_quest_script().quest_entry().delete(entry),
        ),
        (GOSSIP_FAMILY, "game_gossip_script") => write(
            db.game_gossip_script(),
            mode,
            rows,
            |row| row.id > 0,
            |row| row.id,
            |id| db.game_gossip_script().id().delete(id),
        ),
        (CAST_FAMILY, "game_creature_spell_list") => write(
            db.game_creature_spell_list(),
            mode,
            rows,
            |_| true,
            |row| row.creature_entry,
            |entry| db.game_creature_spell_list().creature_entry().delete(entry),
        ),
        (CAST_FAMILY, "game_creature_spell_list_slot") => write(
            db.game_creature_spell_list_slot(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_creature_spell_list_slot().id().delete(id),
        ),
        (BATTLEGROUND_FAMILY, table) => battleground_table(db, table, mode, rows),
        (DBC_FAMILY, "game_start_item") => keyed!(db, mode, rows, game_start_item.id, |row| {
            row.id < CREATEINFO_START_ITEM_ID_FLOOR
        }),
        (GLOBALS_FAMILY, "game_start_item") => {
            keyed!(db, mode, rows, game_start_item.id, |row| {
                row.id >= CREATEINFO_START_ITEM_ID_FLOOR
            })
        }
        (DBC_FAMILY, "game_item_random_property") => {
            keyed!(
                db,
                mode,
                rows,
                game_item_random_property.property_id,
                |row| { row.property_id > 0 }
            )
        }
        (DBC_FAMILY, "game_item_enchantment") => {
            keyed!(db, mode, rows, game_item_enchantment.id, |row| row.id > 0)
        }
        (GAMEOBJECT_FAMILY, "game_transport") => {
            keyed!(db, mode, rows, game_transport.entry, |_| true)
        }
        (DBC_FAMILY, table) => whole_dbc_table(db, table, mode, rows),
        (LOOT_FAMILY, table) => loot_table(db, table, mode, rows),
        (GOSSIP_FAMILY, table) => gossip_table(db, table, mode, rows),
        (QUEST_FAMILY, table) => quest_table(db, table, mode, rows),
        (CREATURE_AI_FAMILY, table) => creature_ai_table(db, table, mode, rows),
        (SPELLMETA_FAMILY, table) => spellmeta_table(db, table, mode, rows),
        (TRAINER_FAMILY, "game_trainer_greeting") => {
            keyed!(db, mode, rows, game_trainer_greeting.trainer_entry, |_| {
                true
            })
        }
        (TRAINER_FAMILY, "game_trainer_race") => {
            keyed!(db, mode, rows, game_trainer_race.trainer_entry, |row| row
                .trainer_entry
                > 0)
        }
        (TRAINER_FAMILY, "game_trainer_prerequisite") => {
            keyed!(
                db,
                mode,
                rows,
                game_trainer_prerequisite.trainer_entry,
                |row| row.trainer_entry > 0
            )
        }
        (TRAINER_FAMILY, "game_trainer_spell") => {
            keyed!(db, mode, rows, game_trainer_spell.id, |row| row.id > 0)
        }
        (CAST_FAMILY, "game_creature_cast") => {
            keyed!(db, mode, rows, game_creature_cast.creature_entry, |row| {
                row.creature_entry > 0 && row.creature_entry < OPERATOR_TEMPLATE_ID_FLOOR
            })
        }
        (CAST_FAMILY, "game_creature_spell") => {
            keyed!(db, mode, rows, game_creature_spell.id, |row| {
                row.id > 0 && row.creature_entry < OPERATOR_TEMPLATE_ID_FLOOR
            })
        }
        (PET_FAMILY, "game_creature_charm_spell") => {
            keyed!(db, mode, rows, game_creature_charm_spell.id, |row| row.id
                > 0)
        }
        (PET_FAMILY, "game_pet_create_spell") => keyed!(
            db,
            mode,
            rows,
            game_pet_create_spell.creature_entry,
            |row| { row.creature_entry > 0 }
        ),
        (PET_FAMILY, "game_pet_level_stats") => {
            keyed!(db, mode, rows, game_pet_level_stats.id, |row| row.id > 0)
        }
        (PET_FAMILY, "game_pet_name_part") => {
            keyed!(db, mode, rows, game_pet_name_part.id, |row| row.id > 0)
        }
        (PET_FAMILY, "game_pet_owner_aura") => {
            keyed!(db, mode, rows, game_pet_owner_aura.id, |row| row.id > 0)
        }
        (PET_FAMILY, "game_pet_teach_spell") => {
            keyed!(db, mode, rows, game_pet_teach_spell.id, |row| row.id > 0)
        }
        (GLOBALS_FAMILY, table) => whole_globals_table(db, table, mode, rows),
        (CREATURE_FAMILY, "game_creature_spawn") => {
            crate::creatures::spawn::load_spawns(ctx, mode, rows)
        }
        (GAMEOBJECT_FAMILY, "game_gameobject") => {
            crate::gameobject::load_placements(ctx, mode, rows)
        }
        (GO_MODEL_FAMILY, "game_go_model") => crate::go_model::load_models(ctx, mode, rows),
        (CREATURE_FAMILY, table) => creature_table(db, table, mode, rows),
        (GAMEOBJECT_FAMILY, table) => gameobject_table(ctx, table, mode, rows),
        (EVENT_FAMILY, table) => event_table(db, table, mode, rows),
        (SPELL_FAMILY, table) => spell_table(db, table, mode, rows),
        _ => Err(format!(
            "`{table}` is not a table the `{family}` Import Family loads"
        )),
    }
}

fn refused(family: &str, table: &str) -> Result<(), String> {
    Err(format!(
        "`{table}` is not a table the `{family}` Import Family loads"
    ))
}

fn battleground_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_battleground_template" => write(
            db.game_battleground_template(),
            mode,
            rows,
            |_| true,
            |row| row.kind,
            |kind| db.game_battleground_template().kind().delete(kind),
        ),
        "game_battleground_loot" => write(
            db.game_battleground_loot(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_battleground_loot().id().delete(id),
        ),
        "game_battlemaster" => write(
            db.game_battlemaster(),
            mode,
            rows,
            |_| true,
            |row| row.creature_entry,
            |entry| db.game_battlemaster().creature_entry().delete(entry),
        ),
        "game_battleground_spawn" => write(
            db.game_battleground_spawn(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_battleground_spawn().id().delete(id),
        ),
        "game_battleground_entrance" => write(
            db.game_battleground_entrance(),
            mode,
            rows,
            |_| true,
            |row| row.trigger_id,
            |id| db.game_battleground_entrance().trigger_id().delete(id),
        ),
        "game_battleground_text" => write(
            db.game_battleground_text(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_battleground_text().id().delete(id),
        ),
        _ => refused(BATTLEGROUND_FAMILY, table),
    }
}

fn loot_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_pickpocket_loot" => keyed!(db, mode, rows, game_pickpocket_loot.id, |row| {
            row.id > 0 && names_only_base_templates(row.creature_entry, row.item_entry)
        }),
        "game_skinning_loot" => keyed!(db, mode, rows, game_skinning_loot.id, |row| row.id > 0),
        "game_gameobject_loot" => keyed!(db, mode, rows, game_gameobject_loot.id, |row| row.id > 0),
        "game_fishing_loot" => keyed!(db, mode, rows, game_fishing_loot.id, |row| row.id > 0),
        "game_item_disenchant" => keyed!(db, mode, rows, game_item_disenchant.entry, |row| {
            row.entry > 0
        }),
        "game_disenchant_loot" => keyed!(db, mode, rows, game_disenchant_loot.id, |row| row.id > 0),
        "game_item_loot" => keyed!(db, mode, rows, game_item_loot.id, |row| row.id > 0),
        _ => refused(LOOT_FAMILY, table),
    }
}

/// Gossip menus, npc texts, text slots and options from `CURATED_RESERVED_ID_FLOOR` up survive a
/// gossip reimport: the Fixture-Reserved band and the Package Gossip Range lie there.
fn gossip_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_gossip_condition" => {
            keyed!(db, mode, rows, game_gossip_condition.condition_id, |row| {
                row.condition_id > 0
            })
        }
        "game_gossip_menu" => keyed!(db, mode, rows, game_gossip_menu.entry, |row| {
            row.entry > 0 && row.entry < CURATED_RESERVED_ID_FLOOR
        }),
        "game_gossip_greeting" => keyed!(db, mode, rows, game_gossip_greeting.row_id, |row| {
            row.row_id > 0
        }),
        "game_npc_text" => keyed!(db, mode, rows, game_npc_text.text_id, |row| {
            row.text_id > 0 && row.text_id < CURATED_RESERVED_ID_FLOOR
        }),
        "game_npc_text_slot" => keyed!(db, mode, rows, game_npc_text_slot.id, |row| {
            row.id < u64::from(CURATED_RESERVED_ID_FLOOR)
        }),
        "game_gossip_option" => keyed!(db, mode, rows, game_gossip_option.row_id, |row| {
            row.row_id < CURATED_RESERVED_ID_FLOOR
        }),
        "game_gossip_menu_profile" => {
            keyed!(db, mode, rows, game_gossip_menu_profile.menu_id, |row| {
                row.menu_id > 0
            })
        }
        "game_gossip_menu_profile_greeting" => {
            keyed!(
                db,
                mode,
                rows,
                game_gossip_menu_profile_greeting.row_id,
                |row| { row.row_id > 0 }
            )
        }
        "game_gossip_menu_profile_option" => {
            keyed!(
                db,
                mode,
                rows,
                game_gossip_menu_profile_option.row_id,
                |row| { row.row_id > 0 }
            )
        }
        "game_gossip_spawn_greeting" => {
            keyed!(db, mode, rows, game_gossip_spawn_greeting.guid, |row| row
                .guid
                > 0)
        }
        "game_gossip_option_detail" => {
            keyed!(db, mode, rows, game_gossip_option_detail.id, |row| row.id
                > 0)
        }
        "game_point_of_interest" => {
            keyed!(db, mode, rows, game_point_of_interest.entry, |row| {
                row.entry > 0
            })
        }
        _ => refused(GOSSIP_FAMILY, table),
    }
}

fn quest_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_quest_template" => keyed!(db, mode, rows, game_quest_template.entry, |row| row.entry
            > 0),
        "game_quest_presentation" => keyed!(
            db,
            mode,
            rows,
            game_quest_presentation.quest_entry,
            |row| row.quest_entry > 0
        ),
        "game_quest_text" => keyed!(db, mode, rows, game_quest_text.quest_entry, |row| {
            row.quest_entry > 0
        }),
        "game_quest_greeting" => keyed!(db, mode, rows, game_quest_greeting.id, |row| row.id > 1),
        "game_quest_flags" => keyed!(db, mode, rows, game_quest_flags.quest_entry, |row| {
            row.quest_entry > 0
        }),
        "game_quest_emote" => keyed!(db, mode, rows, game_quest_emote.quest_entry, |row| {
            row.quest_entry > 0
        }),
        "game_quest_source_requirement" => {
            keyed!(db, mode, rows, game_quest_source_requirement.id, |row| row
                .quest_entry
                > 0
                && row.item_entry > 0)
        }
        "game_quest_objective" => keyed!(db, mode, rows, game_quest_objective.id, |row| row.id > 0),
        "game_quest_cast_objective" => {
            keyed!(db, mode, rows, game_quest_cast_objective.id, |row| row.id
                > 0)
        }
        "game_quest_reward_item" => {
            keyed!(db, mode, rows, game_quest_reward_item.id, |row| row.id > 0)
        }
        "game_quest_reward_choice" => {
            keyed!(db, mode, rows, game_quest_reward_choice.id, |row| row.id
                > 0)
        }
        "game_quest_acceptance" => {
            keyed!(db, mode, rows, game_quest_acceptance.quest_entry, |row| {
                row.quest_entry > 0
            })
        }
        "game_quest_availability" => {
            keyed!(db, mode, rows, game_quest_availability.quest_entry, |row| {
                row.quest_entry > 0
            })
        }
        "game_quest_no_spillover" => {
            keyed!(db, mode, rows, game_quest_no_spillover.quest_entry, |row| {
                row.quest_entry > 0
            })
        }
        "game_quest_prerequisite" => {
            keyed!(db, mode, rows, game_quest_prerequisite.id, |row| row.id > 0)
        }
        "game_creature_quest" => keyed!(db, mode, rows, game_creature_quest.id, |row| row.id > 0),
        "game_gameobject_quest" => {
            keyed!(db, mode, rows, game_gameobject_quest.id, |row| row.id > 0)
        }
        "game_quest_reward_mail" => {
            keyed!(db, mode, rows, game_quest_reward_mail.quest_entry, |row| {
                row.quest_entry > 0
            })
        }
        "game_mail_loot" => keyed!(db, mode, rows, game_mail_loot.id, |row| { row.id > 0 }),
        _ => refused(QUEST_FAMILY, table),
    }
}

fn creature_ai_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_creature_ai_broadcast_text" => {
            keyed!(
                db,
                mode,
                rows,
                game_creature_ai_broadcast_text.id,
                |row| row.id > 0
            )
        }
        "game_creature_ai_summon" => {
            keyed!(db, mode, rows, game_creature_ai_summon.id, |row| row.id > 0)
        }
        "game_quest_event_requirement" => {
            keyed!(db, mode, rows, game_quest_event_requirement.id, |row| row
                .id
                > 0)
        }
        _ => refused(CREATURE_AI_FAMILY, table),
    }
}

/// Proc events of fixture, Operator and Package spells, all from `FIXTURE_SPELL_ID_FLOOR` up,
/// survive a spellmeta reimport.
fn spellmeta_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_spell_chain" => keyed!(db, mode, rows, game_spell_chain.spell_id, |row| row
            .spell_id
            > 0),
        "game_spell_learn" => keyed!(db, mode, rows, game_spell_learn.id, |row| row.id > 0),
        "game_spell_proc_event" => keyed!(db, mode, rows, game_spell_proc_event.spell_id, |row| {
            row.spell_id < FIXTURE_SPELL_ID_FLOOR
        }),
        "game_enchant_proc_rate" => {
            keyed!(db, mode, rows, game_enchant_proc_rate.spell_id, |row| {
                row.spell_id > 0
            })
        }
        "game_spell_enchant_charges" => {
            keyed!(db, mode, rows, game_spell_enchant_charges.spell_id, |row| {
                row.spell_id > 0
            })
        }
        "game_spell_book_successor" => {
            keyed!(db, mode, rows, game_spell_book_successor.spell_id, |row| {
                row.spell_id > 0
            })
        }
        "game_spell_area" => keyed!(db, mode, rows, game_spell_area.id, |row| row.id > 0
            && row.spell_id > 0
            && row.area_id > 0),
        "game_spell_cone" => keyed!(db, mode, rows, game_spell_cone.spell_id, |row| row.spell_id
            > 0),
        "game_spell_threat" => keyed!(db, mode, rows, game_spell_threat.spell_id, |row| row
            .spell_id
            > 0),
        "game_spell_script_target" => {
            keyed!(db, mode, rows, game_spell_script_target.id, |row| row.id
                > 0
                && row.spell_id > 0
                && row.target_type <= 3)
        }
        "game_spell_target_position" => {
            keyed!(db, mode, rows, game_spell_target_position.spell_id, |row| {
                row.spell_id > 0
            })
        }
        _ => refused(SPELLMETA_FAMILY, table),
    }
}

/// A `dbc` table the family owns whole: a reload replaces every stored row.
fn whole_dbc_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_area" => keyed!(db, mode, rows, game_area.id, |_| true),
        "game_area_trigger" => keyed!(db, mode, rows, game_area_trigger.id, |_| true),
        "game_auction_house" => keyed!(db, mode, rows, game_auction_house.id, |_| true),
        "game_char_base_info" => keyed!(db, mode, rows, game_char_base_info.race_class, |_| true),
        "game_creature_family" => keyed!(db, mode, rows, game_creature_family.family_id, |_| true),
        "game_durability_cost" => keyed!(db, mode, rows, game_durability_cost.id, |_| true),
        "game_durability_quality" => keyed!(db, mode, rows, game_durability_quality.id, |_| true),
        "game_faction" => keyed!(db, mode, rows, game_faction.faction_id, |_| true),
        "game_faction_template" => keyed!(db, mode, rows, game_faction_template.id, |_| true),
        "game_graveyard" => keyed!(db, mode, rows, game_graveyard.id, |_| true),
        "game_item_set_bonus" => keyed!(db, mode, rows, game_item_set_bonus.id, |_| true),
        "game_lock" => keyed!(db, mode, rows, game_lock.id, |_| true),
        "game_mail_template" => keyed!(db, mode, rows, game_mail_template.id, |_| true),
        "game_map" => keyed!(db, mode, rows, game_map.id, |_| true),
        "game_mountable_display" => {
            keyed!(db, mode, rows, game_mountable_display.display_id, |_| true)
        }
        "game_race_info" => keyed!(db, mode, rows, game_race_info.race, |_| true),
        "game_skill_ability" => keyed!(db, mode, rows, game_skill_ability.id, |_| true),
        "game_skill_availability" => keyed!(db, mode, rows, game_skill_availability.id, |_| true),
        "game_skill_line" => keyed!(db, mode, rows, game_skill_line.skill_line, |_| true),
        "game_talent" => keyed!(db, mode, rows, game_talent.talent_id, |_| true),
        "game_talent_tab" => keyed!(db, mode, rows, game_talent_tab.tab_id, |_| true),
        "game_taxi_node" => keyed!(db, mode, rows, game_taxi_node.id, |_| true),
        "game_taxi_path" => keyed!(db, mode, rows, game_taxi_path.id, |_| true),
        "game_taxi_path_node" => keyed!(db, mode, rows, game_taxi_path_node.id, |_| true),
        "game_taxi_path_transition" => {
            keyed!(db, mode, rows, game_taxi_path_transition.id, |_| true)
        }
        "game_transport_animation" => {
            keyed!(db, mode, rows, game_transport_animation.key, |_| true)
        }
        "game_transport" => keyed!(db, mode, rows, game_transport.entry, |_| true),
        _ => Err(format!(
            "`{table}` is not a table the `{DBC_FAMILY}` Import Family loads"
        )),
    }
}

/// A `globals` table the family owns whole: a reload replaces every stored row.
fn whole_globals_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_areatrigger_locale" => keyed!(db, mode, rows, game_areatrigger_locale.key, |_| true),
        "game_areatrigger_teleport" => {
            keyed!(db, mode, rows, game_areatrigger_teleport.trigger_id, |_| {
                true
            })
        }
        "game_class_level_stats" => {
            keyed!(db, mode, rows, game_class_level_stats.class_level, |_| true)
        }
        "game_createinfo_action" => keyed!(db, mode, rows, game_createinfo_action.row_id, |_| true),
        "game_createinfo_spell" => keyed!(db, mode, rows, game_createinfo_spell.id, |_| true),
        "game_creature_onkill_reputation" => keyed!(
            db,
            mode,
            rows,
            game_creature_onkill_reputation.creature_entry,
            |_| true
        ),
        "game_crit_per_agility" => {
            keyed!(db, mode, rows, game_crit_per_agility.class_level, |_| true)
        }
        "game_localized_text" => {
            use crate::native::locale::game_localized_text;
            keyed!(db, mode, rows, game_localized_text.id, |_| true)
        }
        "game_dodge_per_agility" => {
            keyed!(db, mode, rows, game_dodge_per_agility.class_level, |_| true)
        }
        "game_graveyard_zone" => keyed!(db, mode, rows, game_graveyard_zone.row_id, |_| true),
        "game_level_stats" => keyed!(db, mode, rows, game_level_stats.race_class_level, |_| true),
        "game_reputation_reward_rate" => {
            keyed!(db, mode, rows, game_reputation_reward_rate.faction, |_| {
                true
            })
        }
        "game_reputation_spillover" => {
            keyed!(db, mode, rows, game_reputation_spillover.faction, |_| true)
        }
        "game_start_position" => keyed!(db, mode, rows, game_start_position.race_class, |_| true),
        "game_cinematic_waypoint" => keyed!(db, mode, rows, game_cinematic_waypoint.key, |_| true),
        "game_tavern_area_trigger" => {
            keyed!(db, mode, rows, game_tavern_area_trigger.trigger_id, |_| {
                true
            })
        }
        _ => Err(format!(
            "`{table}` is not a table the `{GLOBALS_FAMILY}` Import Family loads"
        )),
    }
}

/// Creature templates from `OPERATOR_TEMPLATE_ID_FLOOR` up, the Operator's and the Packages', and
/// every row that names their entry survive a creatures reimport.
fn creature_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_creature_template" => keyed!(db, mode, rows, game_creature_template.entry, |row| {
            base_creature(row.entry)
        }),
        "game_creature_pet_spell_list" => {
            keyed!(db, mode, rows, game_creature_pet_spell_list.entry, |row| {
                base_creature(row.entry)
            })
        }
        "game_creature_defense" => keyed!(db, mode, rows, game_creature_defense.entry, |row| {
            base_creature(row.entry)
        }),
        "game_creature_level_stats" => {
            keyed!(db, mode, rows, game_creature_level_stats.id, |row| {
                row.id > 0 && base_creature(row.entry)
            })
        }
        "game_creature_display" => keyed!(db, mode, rows, game_creature_display.id, |row| {
            row.id > 0 && base_creature(row.entry)
        }),
        "game_creature_equipment" => keyed!(db, mode, rows, game_creature_equipment.id, |row| {
            row.id > 0 && base_creature(row.entry)
        }),
        "game_display_combat_reach" => {
            keyed!(
                db,
                mode,
                rows,
                game_display_combat_reach.display_id,
                |row| { row.display_id > 0 }
            )
        }
        "game_creature_script_waypoint" => {
            keyed!(db, mode, rows, game_creature_script_waypoint.id, |row| {
                row.id > 0
            })
        }
        "game_creature_waypoint" => {
            keyed!(db, mode, rows, game_creature_waypoint.id, |row| row.id > 0)
        }
        "game_creature_population" => {
            keyed!(
                db,
                mode,
                rows,
                game_creature_population.population_id,
                |row| { row.population_id > 0 }
            )
        }
        "game_creature_formation" => keyed!(
            db,
            mode,
            rows,
            game_creature_formation.source_guid,
            |row| row.source_guid > 0
        ),
        "game_creature_spawn_link" => keyed!(
            db,
            mode,
            rows,
            game_creature_spawn_link.source_guid,
            |row| row.source_guid > 0
        ),
        "game_creature_aggro_link" => keyed!(
            db,
            mode,
            rows,
            game_creature_aggro_link.source_guid,
            |row| row.source_guid > 0
        ),
        "game_creature_population_member" => {
            keyed!(
                db,
                mode,
                rows,
                game_creature_population_member.source_guid,
                |row| { row.source_guid > 0 }
            )
        }
        "game_creature_population_selection" => write(
            db.game_creature_population_selection(),
            mode,
            rows,
            |row| row.population_id > 0,
            |row| row.id.clone(),
            |key| db.game_creature_population_selection().id().delete(key),
        ),
        _ => refused(CREATURE_FAMILY, table),
    }
}

fn base_creature(entry: u32) -> bool {
    entry > 0 && entry < OPERATOR_TEMPLATE_ID_FLOOR
}

fn gameobject_table(
    ctx: &ReducerContext,
    table: &str,
    mode: LoadMode,
    rows: &[u8],
) -> Result<(), String> {
    let db = &ctx.db;
    // Metadata can also arrive after its placements, outside a full import.
    // Clear invalidates the sparse index even if no replacement rows follow.
    if matches!(&mode, LoadMode::Clear)
        && matches!(table, "game_gameobject_template" | "game_gameobject_query")
    {
        crate::gameobject::clear_wide_traps(ctx);
    }
    match table {
        "game_gameobject_template" => write_scoped(
            db.game_gameobject_template(),
            mode,
            rows,
            |row| row.entry > 0,
            None,
            |row| row.entry,
            (
                |key| db.game_gameobject_template().entry().delete(key),
                |row| {
                    if row.type_id == lyracore_shared::constants::go_type::TRAP {
                        crate::gameobject::refresh_wide_traps(ctx, row.entry);
                    }
                },
            ),
        ),
        "game_gameobject_trap" => keyed!(db, mode, rows, game_gameobject_trap.entry, |row| row
            .entry
            > 0),
        "game_meeting_stone" => keyed!(db, mode, rows, game_meeting_stone.entry, |row| row.entry
            > 0),
        "game_gameobject_capture_point" => {
            keyed!(
                db,
                mode,
                rows,
                game_gameobject_capture_point.entry,
                |row| row.entry > 0
            )
        }
        "game_gameobject_visibility" => {
            keyed!(db, mode, rows, game_gameobject_visibility.entry, |_| true)
        }
        "game_gameobject_requirement" => {
            keyed!(db, mode, rows, game_gameobject_requirement.go_guid, |_| {
                true
            })
        }
        "game_gameobject_sight" => keyed!(db, mode, rows, game_gameobject_sight.go_guid, |_| true),
        "game_gameobject_query" => write_scoped(
            db.game_gameobject_query(),
            mode,
            rows,
            |row| row.entry > 0,
            None,
            |row| row.entry,
            (
                |key| db.game_gameobject_query().entry().delete(key),
                |row| {
                    if crate::gameobject::wide_radius(row).is_some() {
                        crate::gameobject::refresh_wide_traps(ctx, row.entry);
                    }
                },
            ),
        ),
        "game_gameobject_ritual" => {
            keyed!(db, mode, rows, game_gameobject_ritual.entry, |row| row
                .entry
                > 0)
        }
        "game_gameobject_script_start" => {
            keyed!(db, mode, rows, game_gameobject_script_start.entry, |_| true)
        }
        "game_gameobject_summoned_spawn" => {
            keyed!(db, mode, rows, game_gameobject_summoned_spawn.guid, |_| {
                true
            })
        }
        "game_gameobject_pool" => {
            if mode == LoadMode::Clear {
                clear_pool_members_and_links(db);
            }
            keyed!(db, mode, rows, game_gameobject_pool.pool_id, |_| true)
        }
        "game_gameobject_pool_member" => {
            keyed!(db, mode, rows, game_gameobject_pool_member.point_id, |_| {
                true
            })
        }
        "game_gameobject_pool_link" => {
            keyed!(db, mode, rows, game_gameobject_pool_link.pool_id, |_| true)
        }
        _ => refused(GAMEOBJECT_FAMILY, table),
    }
}

/// The `events` family owns every Game Event row and loads no status. Statuses are cleared with
/// the definitions and again last, so an event pass that runs while the links reload finds no
/// status to keep, and the next pass brings every link to its state again.
fn event_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_event" => {
            if mode == LoadMode::Clear {
                clear_event_statuses(db);
            }
            keyed!(db, mode, rows, game_event.event_entry, |_| true)
        }
        "game_event_status" => keyed!(db, mode, rows, game_event_status.event_entry, |_| true),
        "game_event_link" => keyed!(db, mode, rows, game_event_link.link_id, |_| true),
        "game_event_pool" => keyed!(db, mode, rows, game_event_pool.pool_id, |_| true),
        "game_event_quest" => keyed!(db, mode, rows, game_event_quest.quest_entry, |_| true),
        "game_event_creature_data" => {
            keyed!(db, mode, rows, game_event_creature_data.data_id, |_| true)
        }
        "game_event_mail" => keyed!(db, mode, rows, game_event_mail.id, |_| true),
        _ => refused(EVENT_FAMILY, table),
    }
}

/// What a spell import replaces and keeps, Package Forms among the kept: `docs/data-ingestion.md`.
fn spell_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    let source_spell = |spell_id: u32| spell_id < FIXTURE_SPELL_ID_FLOOR;
    let spell = |spell_id: u32| u64::from(spell_id);
    let names_its_scopes = matches!(
        table,
        "game_form" | "game_form_spell" | "game_spell_group" | "game_spell_group_rule"
    );
    if names_its_scopes && mode == LoadMode::Clear {
        return Err(format!(
            "`{table}` takes no clear: a spell import replaces only the Forms and spell groups it lists"
        ));
    }
    match table {
        "game_spell" => scoped!(
            db,
            mode,
            rows,
            game_spell.spell_id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_effect" => scoped!(
            db,
            mode,
            rows,
            game_spell_effect.id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_reagent" => scoped!(
            db,
            mode,
            rows,
            game_spell_reagent.id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_creature_ai_spell_metadata" => scoped!(
            db,
            mode,
            rows,
            game_creature_ai_spell_metadata.spell_id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_tool" => scoped!(
            db,
            mode,
            rows,
            game_spell_tool.spell_id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_follow_up" => scoped!(
            db,
            mode,
            rows,
            game_spell_follow_up.spell_id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_area_mode" => scoped!(
            db,
            mode,
            rows,
            game_spell_area_mode.id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_spell_form" => scoped!(
            db,
            mode,
            rows,
            game_spell_form.id,
            |row| source_spell(row.spell_id) && row.form_id < PACKAGE_FORM_ID_FLOOR,
            |row| spell(row.spell_id)
        ),
        "game_operator_spell_source" => scoped!(
            db,
            mode,
            rows,
            game_operator_spell_source.spell_id,
            |row| source_spell(row.spell_id),
            |row| spell(row.spell_id)
        ),
        "game_form" => scoped!(
            db,
            mode,
            rows,
            game_form.form_id,
            |row| row.form_id < PACKAGE_FORM_ID_FLOOR,
            |row| u64::from(row.form_id)
        ),
        "game_form_spell" => scoped!(
            db,
            mode,
            rows,
            game_form_spell.id,
            |row| row.form_id < PACKAGE_FORM_ID_FLOOR,
            |row| u64::from(row.form_id)
        ),
        "game_spell_group" => scoped!(db, mode, rows, game_spell_group.id, |_| true, |row| {
            u64::from(row.group_id)
        }),
        "game_spell_group_rule" => scoped!(
            db,
            mode,
            rows,
            game_spell_group_rule.group_id,
            |_| true,
            |row| u64::from(row.group_id)
        ),
        "game_trainer_spell" => keyed!(db, mode, rows, game_trainer_spell.id, |row| {
            (CURATED_TRAINER_ID_FLOOR..=CURATED_TRAINER_ID_CEIL).contains(&row.id)
        }),
        _ => refused(SPELL_FAMILY, table),
    }
}

/// A pool reload starts with no members or links, so a pool roll between its transactions finds
/// no root, as it found no pool when every pool table was deleted first.
fn clear_pool_members_and_links(db: &Local) {
    let members = db.game_gameobject_pool_member();
    for point in members.iter().map(|row| row.point_id).collect::<Vec<_>>() {
        members.point_id().delete(point);
    }
    let links = db.game_gameobject_pool_link();
    for pool in links.iter().map(|row| row.pool_id).collect::<Vec<_>>() {
        links.pool_id().delete(pool);
    }
}

fn clear_event_statuses(db: &Local) {
    let statuses = db.game_event_status();
    for event in statuses
        .iter()
        .map(|row| row.event_entry)
        .collect::<Vec<_>>()
    {
        statuses.event_entry().delete(event);
    }
}

fn names_only_base_templates(creature_entry: u32, item_entry: u32) -> bool {
    creature_entry < OPERATOR_TEMPLATE_ID_FLOOR && item_entry < OPERATOR_TEMPLATE_ID_FLOOR
}

/// Stock belongs to the offers a reimport replaces, so every vendor's stock restarts, an Operator
/// NPC's included.
fn clear_vendor_stock(db: &Local) {
    let stock = db.game_vendor_stock();
    let keys: Vec<u128> = stock
        .iter()
        .map(|row| row.key)
        .filter(|&key| key > 0)
        .collect();
    for key in keys {
        stock.key().delete(key);
    }
}

fn write<T: Table, K: Display>(
    table: T,
    mode: LoadMode,
    bytes: &[u8],
    owned: impl Fn(&T::Row) -> bool,
    key: impl Fn(&T::Row) -> K,
    delete: impl Fn(K) -> bool,
) -> Result<(), String>
where
    T::Row: DeserializeOwned,
{
    write_scoped(table, mode, bytes, owned, None, key, (delete, |_| {}))
}

/// The scope key a table's arm reads from a row.
type ScopeKey<'a, R> = &'a dyn Fn(&R) -> u64;

/// Whether a load deletes a stored row.
type Deleted<'a, R> = Box<dyn Fn(&R) -> bool + 'a>;

/// `write` for a table whose arm names a scope key, so a `Scoped` load replaces only the listed
/// scopes of the rows the family owns.
fn write_scoped<T: Table, K: Display>(
    table: T,
    mode: LoadMode,
    bytes: &[u8],
    owned: impl Fn(&T::Row) -> bool,
    scope: Option<ScopeKey<'_, T::Row>>,
    key: impl Fn(&T::Row) -> K,
    (delete, inserted): (impl Fn(K) -> bool, impl Fn(&T::Row)),
) -> Result<(), String>
where
    T::Row: DeserializeOwned,
{
    let name = <T as TableInternal>::TABLE_NAME;
    let rows: Vec<T::Row> = decode_rows(bytes).map_err(|e| format!("`{name}`: {e}"))?;
    if let Some(row) = rows.iter().find(|row| !owned(row)) {
        return Err(format!(
            "`{name}` row {}: lies outside the rows a base import owns",
            key(row)
        ));
    }
    let deleted: Deleted<'_, T::Row> = match mode {
        LoadMode::Clear => Box::new(&owned),
        LoadMode::Insert => Box::new(|_| false),
        LoadMode::Scoped(keys) => {
            let scope = scope.ok_or_else(|| format!("`{name}` takes no scoped load"))?;
            let keys: std::collections::BTreeSet<u64> = keys.into_iter().collect();
            if let Some(row) = rows.iter().find(|row| !keys.contains(&scope(row))) {
                return Err(format!(
                    "`{name}` row {}: lies outside the scopes its load lists",
                    key(row)
                ));
            }
            Box::new(move |row| owned(row) && keys.contains(&scope(row)))
        }
    };
    let stored: Vec<K> = table
        .iter()
        .filter(|row| deleted(row))
        .map(|row| key(&row))
        .collect();
    for stored in stored {
        delete(stored);
    }
    for row in rows {
        let at = key(&row);
        let stored = table
            .try_insert(row)
            .map_err(|e| format!("`{name}` row {at}: {e}"))?;
        inserted(&stored);
    }
    Ok(())
}
