//! Before adding Actor verbs or changing their Gates, read docs/package-api.md (Actor verbs).

use crate::import_meta::game_import_meta;
use spacetimedb::ReducerContext;

pub(crate) mod movement;

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) struct ImportRevision {
    pub source_sha: String,
    pub file_hash: String,
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn import_revision(ctx: &ReducerContext, family: &str) -> Option<ImportRevision> {
    ctx.db
        .game_import_meta()
        .family()
        .find(family.to_string())
        .map(|meta| ImportRevision {
            source_sha: meta.source_sha,
            file_hash: meta.file_hash,
        })
}

/// The units whose grid cells lie within `radius`. A Package gets copies that it may keep or change.
#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn entities_near(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    radius: f32,
) -> Vec<crate::WorldEntity> {
    crate::helpers::entities_near(ctx, map_id, instance_id, x, y, radius)
        .into_iter()
        .map(std::rc::Rc::unwrap_or_clone)
        .collect()
}

macro_rules! debug_only {
    ($(pub(crate) use $path:path as $verb:ident;)+) => {
        $(
            #[cfg_attr(not(feature = "debug_reducers"), allow(unused_imports))]
            pub(crate) use $path as $verb;
        )+
    };
}

macro_rules! package_only {
    ($(pub(crate) use $path:path as $verb:ident;)+) => {
        $(
            #[allow(unused_imports, reason = "Packages select the Actor operations they need")]
            pub(crate) use $path as $verb;
        )+
    };
}

package_only! { pub(crate) use crate::combat::apply_start_attack as attack; }
package_only! { pub(crate) use crate::combat::request_attack as request_attack; }
package_only! { pub(crate) use crate::spell::request_cast as request_cast; }
package_only! { pub(crate) use crate::spell::cast_readiness as cast_readiness; }
debug_only! { pub(crate) use crate::combat::apply_start_ranged_attack as ranged_attack; }

pub(crate) fn stop_attack(ctx: &ReducerContext, actor_guid: u64) -> Result<(), String> {
    crate::combat::stop_attack_for(ctx, actor_guid);
    Ok(())
}

pub(crate) fn cast_at(
    ctx: &ReducerContext,
    actor_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::spell::request_cast(ctx, actor_guid, spell_id, target_guid)
        .map(|_| ())
        .map_err(Into::into)
}

package_only! {
    pub(crate) use crate::quest::apply_accept_quest as accept_quest;
    pub(crate) use crate::quest::request_accept_quest as request_accept_quest;
    pub(crate) use crate::quest::apply_turn_in_quest as turn_in_quest;
    pub(crate) use crate::quest::request_turn_in_quest as request_turn_in_quest;
}

package_only! {
    pub(crate) use crate::quest::accept_gates as quest_acceptance;
    pub(crate) use crate::quest::quest_is_complete as quest_complete;
    pub(crate) use crate::quest::character_quest_row as character_quest;
    pub(crate) use crate::quest::objective_kind as objective_kind;
    pub(crate) use crate::quest::quest_role as quest_role;
    pub(crate) use crate::quest::MAX_QUEST_LOG_SIZE as MAX_QUEST_LOG_SIZE;
    pub(crate) use crate::areatrigger::AreaTriggerRoute as AreaTriggerRoute;
    pub(crate) use crate::creatures::creature_spawn_evidence as creature_spawn_evidence;
    pub(crate) use crate::gameobject::gameobject_destination_evidence as gameobject_destination_evidence;
}

#[cfg(all(has_packages, feature = "debug_reducers"))]
pub(crate) use crate::bridge::party_command_fixture_drive as fixture_command_drive;
debug_only! { pub(crate) use crate::quest::grant_quest_unchecked as stage_quest; }

pub(crate) use crate::loot::open_creature_corpse as open_creature_loot;
package_only! {
    pub(crate) use crate::items::apply_item_use as use_item;
    pub(crate) use crate::loot::request_open_creature_corpse as request_open_creature_loot;
    pub(crate) use crate::loot::apply_take_loot as take_loot;
    pub(crate) use crate::items::request_profile_item as reconcile_profile_item;
    pub(crate) use crate::items::apply_equip_profile_upgrade as equip_profile_upgrade;
    pub(crate) use crate::loot::request_take_loot as request_take_loot;
    pub(crate) use crate::loot::apply_loot_money as loot_money;
}
pub(crate) use crate::creatures::apply_item_target_spell as cast_item_target;
debug_only! {
    pub(crate) use crate::items::apply_buy_item as buy_item;
    pub(crate) use crate::items::apply_equip_item as equip_item;
    pub(crate) use crate::items::apply_item_sell as sell_item;
}
package_only! {
    pub(crate) use crate::trainer::reconcile_profile_spell as reconcile_profile_spell;
    pub(crate) use crate::skill::reconcile_profile_skill as reconcile_profile_skill;
    pub(crate) use crate::talent::reconcile_profile_talent as learn_profile_talent;
    pub(crate) use crate::talent::select_profile_talent as select_profile_talent;
    pub(crate) use crate::seed::reconcile_curated_starter_role_levels as reconcile_starter_role_spell_levels;
}

package_only! {
    pub(crate) use crate::world::position as position;
    pub(crate) use crate::world::Position as Position;
}

package_only! {
    pub(crate) use crate::helpers::live_entity as live_entity;
    pub(crate) use crate::helpers::character_by_guid as character_by_guid;
    pub(crate) use crate::helpers::character_by_name as character_by_name;
    pub(crate) use crate::helpers::in_same_partition as in_same_partition;
    pub(crate) use crate::faction::is_friendly as is_friendly;
    pub(crate) use crate::combat::validate_attack_target as attack_target_gate;
    pub(crate) use crate::combat::AttackStart as AttackStart;
    pub(crate) use crate::items::has_free_slot as has_free_slot;
    pub(crate) use crate::items::item_count as item_count;
    pub(crate) use crate::xp::xp_for_kill as xp_for_kill;
    pub(crate) use crate::xp::rank_xp_multiplier as rank_xp_multiplier;
    pub(crate) use lyracore_shared::constants::go_type as go_type;
}

package_only! {
    pub(crate) use crate::loot::corpse_access as corpse_access;
    pub(crate) use crate::loot::corpse_eligible_for_access as corpse_eligible_for_access;
    pub(crate) use crate::loot::corpse_eligible_recipients as corpse_eligible_recipients;
    pub(crate) use crate::loot::death_entitlement as death_entitlement;
    pub(crate) use crate::loot::tag::live_loot_tag_eligibility as live_loot_tag_eligibility;
    pub(crate) use crate::loot::tag::LiveLootTagEligibility as LiveLootTagEligibility;
}

package_only! {
    pub(crate) use crate::spell::pending_cast as pending_cast;
    pub(crate) use crate::spell::cancel_cast_attempt as cancel_cast_attempt;
    pub(crate) use crate::spell::expire_cast_attempt as expire_cast_attempt;
    pub(crate) use crate::spell::buff_status as buff_status;
    pub(crate) use crate::spell::control_status as control_status;
    pub(crate) use crate::spell::has_aura as has_aura;
    pub(crate) use crate::spell::knows_spell as knows_spell;
    pub(crate) use crate::spell::CastHandle as CastHandle;
    pub(crate) use crate::spell::CastStart as CastStart;
    pub(crate) use crate::spell::CastFinish as CastFinish;
    pub(crate) use crate::spell::CastRefusal as CastRefusal;
    pub(crate) use crate::spell::CastRefusalKind as CastRefusalKind;
    pub(crate) use crate::spell::BuffStatus as BuffStatus;
    pub(crate) use crate::spell::BuffUnavailableReason as BuffUnavailableReason;
    pub(crate) use crate::spell::ControlReadError as ControlReadError;
    pub(crate) use crate::spell::A_CONTROL as A_CONTROL;
    pub(crate) use crate::spell::CAST_FLAG_CHANNELED as SPELL_ATTR_CHANNELED;
    pub(crate) use crate::spell::A_PERIODIC_HEAL as A_PERIODIC_HEAL;
    pub(crate) use crate::spell::A_PERIODIC_TRIGGER as A_PERIODIC_TRIGGER;
    pub(crate) use crate::spell::A_PROC_TRIGGER as A_PROC_TRIGGER;
    pub(crate) use crate::spell::E_HEAL as E_HEAL;
    pub(crate) use crate::spell::E_HEAL_MAX_HEALTH as E_HEAL_MAX_HEALTH;
    pub(crate) use crate::spell::E_NEXT_SWING as E_NEXT_SWING;
    pub(crate) use crate::spell::E_SCRIPTED as E_SCRIPTED;
    pub(crate) use crate::spell::T_TARGET_ALLY as T_TARGET_ALLY;
    pub(crate) use crate::spell::T_TARGET_ENEMY as T_TARGET_ENEMY;
}

package_only! {
    pub(crate) use crate::group::party_facts as party_facts;
    pub(crate) use crate::group::group_of as group_of;
    pub(crate) use crate::group::emit_bot_invite_intent as emit_bot_invite_intent;
    pub(crate) use crate::group::emit_bot_leave_intent as emit_bot_leave_intent;
    pub(crate) use crate::group::leave_group_for as leave_group_for;
    pub(crate) use crate::group::PartyEnemyFacts as PartyEnemyFacts;
    pub(crate) use crate::group::PartyFactsUnavailable as PartyFactsUnavailable;
    pub(crate) use crate::group::PartyFactsUnavailableReason as PartyFactsUnavailableReason;
    pub(crate) use crate::group::PartyMemberFacts as PartyMemberFacts;
    pub(crate) use crate::group::PartyPartitionFacts as PartyPartitionFacts;
    pub(crate) use crate::group::PartyPartitionState as PartyPartitionState;
    pub(crate) use crate::group::PartyUnitFacts as PartyUnitFacts;
}

package_only! {
    pub(crate) use crate::native::package_guild::guild_invitation as guild_invitation;
    pub(crate) use crate::native::package_guild::invite_to_guild as invite_to_guild;
    pub(crate) use crate::native::package_guild::accept_guild_invite as accept_guild_invite;
    pub(crate) use crate::native::package_guild::decline_guild_invite as decline_guild_invite;
    pub(crate) use crate::native::package_guild::leave_guild as leave_guild;
    pub(crate) use crate::native::package_guild::GuildInvitation as GuildInvitation;
    pub(crate) use crate::guild::member as guild_membership;
}

package_only! {
    pub(crate) use crate::gameobject::apply_use_gameobject as use_gameobject;
    pub(crate) use crate::gameobject::request_use_gameobject as request_use_gameobject;
}
debug_only! { pub(crate) use crate::trainer::apply_trainer_buy as trainer_buy; }
package_only! {
    pub(crate) use crate::spell::do_resurrect_response as respond_resurrect;
    pub(crate) use crate::ghost::do_repop as repop;
    pub(crate) use crate::ghost::do_spirit_healer_res as spirit_res;
    pub(crate) use crate::spell::do_self_resurrect as self_resurrect;
}

package_only! {
    pub(crate) use crate::chat::emit_system_message as system_message;
    pub(crate) use crate::chat::apply_send_chat as send_chat;
    pub(crate) use crate::group::accept_invite_for as accept_group_invite;
    pub(crate) use crate::sessionless::set_sessionless_action_consent as set_sessionless_action_consent;
    pub(crate) use crate::sessionless::action_gate as sessionless_action_gate;
    pub(crate) use crate::sessionless::movement_gate as sessionless_movement_gate;
    pub(crate) use crate::group::companion_target_facts as companion_target_facts;
    pub(crate) use crate::bridge::AdmittedClientCommand as AdmittedClientCommand;
    pub(crate) use crate::bridge::CommandOutcome as CommandOutcome;
    pub(crate) use crate::bridge::ParsedClientCommand as ParsedClientCommand;
    pub(crate) use crate::bridge::RECEIPT_CAPACITY as COMMAND_RECEIPT_CAPACITY;
    pub(crate) use crate::areatrigger::area_trigger_route as area_trigger_route;
    pub(crate) use crate::areatrigger::enter_sessionless_areatrigger as enter_sessionless_areatrigger;
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct ActionRefusal {
    pub kind: ActionRefusalKind,
    pub detail: String,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionRefusalKind {
    MissingActor,
    MissingTarget,
    DeadActor,
    DeadTarget,
    CannotAct,
    OtherPartition,
    OutOfRange,
    InventoryFull,
    Other,
    MissingResource,
    Class,
    Level,
    Prerequisite,
    ProfileLimit,
    TransferPending,
    DuplicateItem,
}

impl ActionRefusal {
    pub(crate) fn new(kind: ActionRefusalKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}
impl From<String> for ActionRefusal {
    fn from(detail: String) -> Self {
        Self::new(ActionRefusalKind::Other, detail)
    }
}
impl From<ActionRefusal> for String {
    fn from(reason: ActionRefusal) -> Self {
        reason.detail
    }
}
impl std::fmt::Display for ActionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.detail.fmt(f)
    }
}

pub(crate) fn restore_sessionless_body(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Option<crate::tables::WorldEntity> {
    use crate::game_character;
    use crate::tables::game_world_entity;

    if let Ok(entity) = crate::helpers::live_entity(ctx, character_guid) {
        return Some(entity);
    }
    let left_at = crate::helpers::character_by_guid(ctx, character_guid)?.last_logout_micros;
    crate::spell::tables::resume_saved_auras(ctx, character_guid);
    crate::items::temporary_enchantment::restore_on_entry(ctx, character_guid, left_at);
    crate::items::lifetime::resume(ctx, character_guid);
    let mut character = crate::helpers::character_by_guid(ctx, character_guid)?;
    character.last_logout_micros = 0;
    if character.resting {
        character.rested_since_micros = crate::time::now_micros(ctx);
    }
    let character = ctx.db.game_character().guid().update(character);
    let mut entity = crate::world::build_player_entity(ctx, &character);
    if character.pending_ghost {
        let (dead, health, player_flags, unit_bytes_1) =
            crate::ghost::ghost_restored_fields(entity.player_flags, entity.unit_bytes_1);
        entity.dead = dead;
        entity.health = health;
        entity.player_flags = player_flags;
        entity.unit_bytes_1 = unit_bytes_1;
    } else {
        crate::ghost::restore_body(ctx, &mut entity, left_at);
    }
    let resume_paused = crate::pvp::countdown_paused(ctx, character_guid);
    crate::pvp::enter_world(ctx, &character, &mut entity, resume_paused);
    if entity.instance_id != 0 {
        if let Err(reason) = crate::instance::load_run(ctx, entity.map_id, entity.instance_id) {
            spacetimedb::log::warn!("Character {character_guid} returns to an empty run: {reason}");
        }
    }
    entity.insert(ctx);
    crate::quest::restore_at_login(ctx, character_guid, left_at);
    crate::world::restore_vitals(ctx, &character);
    crate::creatures::restore_hunter_pet(ctx, character_guid);
    crate::creatures::current_summon::restore(ctx, character_guid);
    crate::CreatureSpline::remove(ctx, character_guid);
    crate::pvp::landed(ctx, character_guid);
    let entity = ctx.db.game_world_entity().guid().find(character_guid)?;
    // The clocks above run from now on, so a restart must count from here.
    crate::character::checkpoint_entity(ctx, &entity);
    Some(entity)
}

pub(crate) fn stop_movement(ctx: &ReducerContext, actor_guid: u64) {
    use crate::tables::{game_creature_spline, game_world_entity};

    if ctx
        .db
        .game_creature_spline()
        .guid()
        .find(actor_guid)
        .is_none()
    {
        return;
    }
    if let Some(mut entity) = ctx.db.game_world_entity().guid().find(actor_guid) {
        crate::creatures::leg::stop(ctx, &mut entity);
        entity.update(ctx);
    } else {
        crate::CreatureSpline::remove(ctx, actor_guid);
    }
}

package_only! { pub(crate) use lyracore_shared::spell::taxonomy::EffectKind as EffectKind; }
