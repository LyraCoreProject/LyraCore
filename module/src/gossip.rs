use lyracore_shared::constants::{gossip_option, npc_flags, MIN_TALENT_LEVEL};
use lyracore_shared::eventai::{gossip_script_scope, ScriptTable};
use spacetimedb::{table, ReducerContext};

use crate::{game_item_template, game_npc_vendor};

pub(crate) const DEFAULT_GOSSIP_MESSAGE: u32 = 0xff_ffff;

#[table(accessor = game_gossip_menu, public)]
pub struct GossipMenu {
    #[primary_key]
    pub entry: u32,
    pub text_id: u32,
}

#[table(
    accessor = game_gossip_greeting,
    public,
    index(accessor = by_entry, btree(columns = [entry]))
)]
pub struct GossipGreeting {
    #[primary_key]
    pub row_id: u32,
    pub entry: u32,
    pub text_id: u32,
    pub condition_id: u32,
}

#[table(
    accessor = game_gossip_menu_profile_greeting,
    public,
    index(accessor = by_menu, btree(columns = [menu_id]))
)]
pub struct GossipMenuProfileGreeting {
    #[primary_key]
    pub row_id: u32,
    pub menu_id: u32,
    pub text_id: u32,
    pub condition_id: u32,
}

#[table(accessor = game_gossip_menu_profile, public)]
pub struct GossipMenuProfile {
    #[primary_key]
    pub menu_id: u32,
    pub text_id: u32,
}

#[table(
    accessor = game_gossip_menu_profile_option,
    public,
    index(accessor = by_menu, btree(columns = [menu_id]))
)]
pub struct GossipMenuProfileOption {
    #[primary_key]
    pub row_id: u32,
    pub menu_id: u32,
    pub option_index: u32,
    pub icon: u32,
    pub text: String,
    pub action: u32,
    pub action_menu_id: u32,
    pub cond_type: u32,
    pub cond_value1: u32,
    pub cond_value2: u32,
}

#[table(
    accessor = game_creature_gossip_menu_override,
    public,
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct CreatureGossipMenuOverride {
    #[primary_key]
    pub creature_guid: u64,
    pub menu_id: u32,
    pub map_id: u32,
    pub instance_id: u64,
}

#[table(accessor = game_npc_text, public)]
pub struct NpcText {
    #[primary_key]
    pub text_id: u32,
    pub text: String,
}

#[table(accessor = game_npc_text_slot, public, index(accessor = by_text_id, btree(columns = [text_id])))]
pub struct NpcTextSlot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub text_id: u32,
    pub slot_index: u8,
    pub text_male: String,
    pub text_female: String,
    pub probability: f32,
    #[default(0u32)]
    pub language_id: u32,
    #[default(0u32)]
    pub emote_delay_1: u32,
    #[default(0u32)]
    pub emote_id_1: u32,
    #[default(0u32)]
    pub emote_delay_2: u32,
    #[default(0u32)]
    pub emote_id_2: u32,
    #[default(0u32)]
    pub emote_delay_3: u32,
    #[default(0u32)]
    pub emote_id_3: u32,
    #[default(0u32)]
    pub broadcast_id: u32,
}

#[table(accessor = game_gossip_option, public, index(accessor = by_entry, btree(columns = [entry])))]
pub struct GossipOption {
    #[primary_key]
    pub row_id: u32,
    pub entry: u32,
    pub option_index: u32,
    pub icon: u32,
    pub text: String,
    pub action: u32,
    pub action_menu_id: u32,
    pub cond_type: u32,
    pub cond_value1: u32,
    pub cond_value2: u32,
}

#[table(accessor = game_gossip_condition, public)]
pub struct GossipCondition {
    #[primary_key]
    pub condition_id: u32,
    pub kind: i32,
    pub value1: u32,
    pub value2: u32,
    pub value3: u32,
    pub value4: u32,
    pub flags: u8,
}

/// The script the import kept for a gossip option or greeting; `scope` is a `gossip_script_scope`.
#[table(
    accessor = game_gossip_script,
    index(accessor = by_owner, btree(columns = [scope, owner]))
)]
pub struct GossipScript {
    #[primary_key]
    pub id: u32,
    pub scope: u8,
    pub owner: u32,
    // The greeting that starts the script; 0 on an option's row.
    pub text_id: u32,
    pub script_id: u32,
}

#[table(accessor = game_gossip_spawn_greeting)]
pub struct GossipSpawnGreeting {
    #[primary_key]
    pub guid: u64,
    pub text_id: u32,
}

#[table(accessor = game_point_of_interest)]
pub struct PointOfInterest {
    #[primary_key]
    pub entry: u32,
    pub x: f32,
    pub y: f32,
    pub icon: u32,
    pub flags: u32,
    pub data: u32,
    pub name: String,
}

/// What an option has beyond its row; `scope` is one of the option kinds of `gossip_script_scope`.
#[table(
    accessor = game_gossip_option_detail,
    index(accessor = by_owner, btree(columns = [scope, owner]))
)]
pub struct GossipOptionDetail {
    #[primary_key]
    pub id: u32,
    pub scope: u8,
    pub owner: u32,
    // 0 marks no point.
    pub poi_id: u32,
    // Only translate an unchanged imported label. Older rows may omit the base text.
    pub male_text: String,
    pub female_text: String,
    // Checked when preparing the menu. Older rows may omit the source mask.
    #[default(0u32)]
    pub npc_flags: u32,
    #[default(false)]
    pub coded: bool,
    // Original broadcast or menu/slot key, independent of the filtered option index.
    #[default(0u64)]
    pub label_key: u64,
}

crate::outside_table_catalog!(
    game_gossip_script,
    game_gossip_spawn_greeting,
    game_point_of_interest,
    game_gossip_option_detail
);

fn option_scope(guid: u64, menu_id: u32) -> u8 {
    if menu_id == 0 && !lyracore_shared::guid::is_gameobject(guid) {
        gossip_script_scope::ENTRY_OPTION
    } else {
        gossip_script_scope::PROFILE_OPTION
    }
}

/// `menu_id` is 0 for the creature entry menu, as in `Selection`.
pub(crate) fn option_detail(
    ctx: &ReducerContext,
    guid: u64,
    menu_id: u32,
    row_id: u32,
) -> Option<GossipOptionDetail> {
    ctx.db
        .game_gossip_option_detail()
        .by_owner()
        .filter((option_scope(guid, menu_id), row_id))
        .next()
}

pub(crate) fn option_point_of_interest(
    ctx: &ReducerContext,
    guid: u64,
    menu_id: u32,
    row_id: u32,
) -> Option<PointOfInterest> {
    let detail = option_detail(ctx, guid, menu_id, row_id)?;
    ctx.db.game_point_of_interest().entry().find(detail.poi_id)
}

pub(crate) fn start_script(
    ctx: &ReducerContext,
    (scope, owner, text_id): (u8, u32, u32),
    source_guid: u64,
    target_guid: u64,
) {
    let Some(script) = ctx
        .db
        .game_gossip_script()
        .by_owner()
        .filter((scope, owner))
        .find(|script| script.text_id == text_id)
    else {
        return;
    };
    crate::creatures::start_script(
        ctx,
        ScriptTable::Gossip,
        script.script_id,
        source_guid,
        target_guid,
    );
}

/// The caller supplies trusted menu ids; 0 denotes the creature entry menu.
pub(crate) struct Selection {
    pub option_id: u32,
    pub row_id: u32,
    pub menu_id: u32,
    pub root_menu_id: u32,
    pub action: u32,
}

pub(crate) fn interaction(
    ctx: &ReducerContext,
    character_guid: u64,
    npc_guid: u64,
    action: u32,
) -> Result<(crate::WorldEntity, crate::WorldEntity), String> {
    if action == gossip_option::SPIRITHEALER {
        Ok(crate::ghost::spirit_healer_gate(
            ctx,
            character_guid,
            npc_guid,
        )?)
    } else {
        use crate::npc_interaction::NpcService;
        let service = match action {
            gossip_option::QUESTGIVER => NpcService::QuestGiver,
            gossip_option::ARMORER => NpcService::Repair,
            gossip_option::PETITIONER => NpcService::PetitionList,
            gossip_option::TABARDDESIGNER => NpcService::GuildEmblem,
            _ => NpcService::Gossip,
        };
        Ok(crate::npc_interaction::gate(
            ctx,
            character_guid,
            npc_guid,
            service,
        )?)
    }
}

/// Native clicks address an option the server already offered. Direct selections
/// have no prepared menu and must evaluate its visibility first.
pub(crate) enum OptionSource {
    Unchecked,
    Displayed,
}

pub(crate) fn select_gate(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
    selection: &Selection,
    source: OptionSource,
) -> Result<(u32, Visibility), String> {
    let Selection {
        row_id: option_row_id,
        menu_id: source_menu_id,
        root_menu_id,
        action: selected_action,
        ..
    } = *selection;
    let active_menu = active_menu(ctx, npc);
    if root_menu_id != active_menu.as_ref().map_or(0, |menu| menu.menu_id) {
        return Err("gossip menu has changed".into());
    }
    if !service_available(ctx, actor, npc, selected_action) {
        return Err("gossip service is no longer available".into());
    }
    // u32::MAX denotes a synthesized service line without an imported row.
    if option_row_id == u32::MAX {
        if !synthesized_service_matches(
            ctx,
            npc,
            (source_menu_id != 0).then_some(source_menu_id),
            selected_action,
        ) {
            return Err("gossip service is no longer available".into());
        }
        return Ok((0, Visibility::Normal));
    }
    let (action, target_menu, kind, value1, value2) = if source_menu_id != 0 {
        ctx.db
            .game_gossip_menu_profile_option()
            .row_id()
            .find(option_row_id)
            .filter(|option| option.menu_id == profile_key(source_menu_id))
            .map(|option| {
                (
                    option.action,
                    option.action_menu_id,
                    option.cond_type,
                    option.cond_value1,
                    option.cond_value2,
                )
            })
    } else {
        ctx.db
            .game_gossip_option()
            .row_id()
            .find(option_row_id)
            .filter(|option| option.entry == npc.entry)
            .map(|option| {
                (
                    option.action,
                    option.action_menu_id,
                    option.cond_type,
                    option.cond_value1,
                    option.cond_value2,
                )
            })
    }
    .ok_or_else(|| "gossip option does not belong to this creature's active menu".to_string())?;
    if action != selected_action {
        return Err("gossip option action has changed".into());
    }
    if matches!(source, OptionSource::Unchecked)
        && option_detail(ctx, npc.guid, source_menu_id, option_row_id)
            .is_some_and(|detail| detail.npc_flags != 0 && detail.npc_flags & npc.npc_flags == 0)
    {
        return Err("gossip option requires different NPC flags".into());
    }
    // Player::OnGossipSelect uses the prepared item. Keep the explicit import
    // lock and Doom'rel's encounter guard even for an already displayed line.
    let visibility = if matches!(source, OptionSource::Unchecked)
        || kind == lyracore_shared::constants::gossip_condition::NEVER
        || npc.entry == 9500
        || npc.entry == crate::encounter::blackrock_depths::DOOMREL
    {
        condition_gate(ctx, actor, npc, (kind, value1, value2))?
    } else {
        Visibility::Normal
    };
    Ok((target_menu, visibility))
}

/// Aura::HandlePeriodicTriggerSpell restores the template, even after a scripted menu change.
pub(crate) fn amorous_changed(ctx: &ReducerContext, guid: u64, applied: bool) {
    use crate::{game_creature_template, game_world_entity};

    let Some(mut npc) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|npc| !npc.is_player())
    else {
        return;
    };
    let Some(menus) = lyracore_shared::gossip::amorous_menus(npc.entry) else {
        return;
    };
    let before = npc.npc_flags;
    if applied {
        let gender = crate::creatures::catalogue::display_gender(ctx, npc.native_display_id);
        let menu = menus[usize::from(gender != 0)];
        if let Err(error) = crate::creatures::set_creature_gossip_menu(ctx, guid, menu) {
            spacetimedb::log::warn!("Amorous: {error}");
            return;
        }
        npc.npc_flags |= npc_flags::GOSSIP;
    } else {
        if crate::spell::has_aura(ctx, guid, AMOROUS) {
            return;
        }
        crate::creatures::clear_gossip_menu_override(ctx, guid);
        if ctx
            .db
            .game_creature_template()
            .entry()
            .find(npc.entry)
            .is_some_and(|template| template.npc_flags & npc_flags::GOSSIP == 0)
        {
            npc.npc_flags &= !npc_flags::GOSSIP;
        }
    }
    if before != npc.npc_flags {
        npc.update(ctx);
    }
}

pub(crate) const AMOROUS: u32 = 26869;

// Selection reserves zero for a template menu. Keep an explicit command 84
// assignment distinct so stale template selections fail after a switch.
const GENERIC_ROOT: u32 = u32::MAX;
pub(crate) fn profile_key(root: u32) -> u32 {
    if root == GENERIC_ROOT {
        0
    } else {
        root
    }
}

#[test]
fn explicit_generic_gossip_uses_profile_zero_without_restoring_the_entry_menu() {
    assert_eq!(profile_key(GENERIC_ROOT), 0);
    assert_eq!(profile_key(6931), 6931);
    assert_eq!(
        option_scope(1, GENERIC_ROOT),
        gossip_script_scope::PROFILE_OPTION
    );
    assert_eq!(option_scope(1, 0), gossip_script_scope::ENTRY_OPTION);
}

pub(crate) fn active_menu(
    ctx: &ReducerContext,
    npc: &crate::WorldEntity,
) -> Option<GossipMenuProfile> {
    ctx.db
        .game_creature_gossip_menu_override()
        .creature_guid()
        .find(npc.guid)
        .filter(|menu| menu.map_id == npc.map_id && menu.instance_id == npc.instance_id)
        .and_then(|menu| {
            if menu.menu_id == 0 {
                return Some(GossipMenuProfile {
                    menu_id: GENERIC_ROOT,
                    text_id: DEFAULT_GOSSIP_MESSAGE,
                });
            }
            ctx.db
                .game_gossip_menu_profile()
                .menu_id()
                .find(menu.menu_id)
        })
}

/// vmangos `PrepareGossipMenu`: the Character is the target and the NPC the source.
fn condition_check<'a>(
    ctx: &'a ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
) -> crate::condition::Check<'a> {
    crate::condition::Check::for_character(ctx, actor.guid)
        .source(crate::condition::Party::Unit(npc.guid))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Visibility {
    Normal,
    GameMaster,
}

impl Visibility {
    pub(crate) const MARKER: &'static str = " (GM mode is ON)";

    pub(crate) fn mark(self, text: &mut String) {
        if self == Self::GameMaster {
            // LANG_GM_ON (332), default session language.
            text.push_str(Self::MARKER);
        }
    }
}

pub(crate) fn option_visibility(
    kind: u32,
    result: Result<bool, lyracore_shared::condition::Unavailable>,
    game_master: impl FnOnce() -> bool,
) -> Result<Visibility, String> {
    use lyracore_shared::constants::gossip_condition::NEVER;
    match result {
        Ok(true) => Ok(Visibility::Normal),
        Ok(false) if kind != NEVER && game_master() => Ok(Visibility::GameMaster),
        Ok(false) => Err("gossip option is no longer available".into()),
        Err(reason) => Err(format!(
            "gossip option condition is unavailable: {reason:?}"
        )),
    }
}

#[test]
fn only_failed_evaluable_conditions_get_the_gm_marker() {
    use lyracore_shared::constants::gossip_condition::{NEVER, REFERENCE};
    let mut text = String::from("Enter");
    option_visibility(REFERENCE, Ok(true), || true)
        .unwrap()
        .mark(&mut text);
    assert_eq!(text, "Enter");
    option_visibility(REFERENCE, Ok(false), || true)
        .unwrap()
        .mark(&mut text);
    assert_eq!(text, "Enter (GM mode is ON)");
    assert!(option_visibility(REFERENCE, Ok(false), || false).is_err());
    assert!(option_visibility(NEVER, Ok(false), || true).is_err());
    let unavailable = lyracore_shared::condition::Unavailable::Fact(34);
    assert!(option_visibility(REFERENCE, Err(unavailable), || true).is_err());
}

pub(crate) fn condition_gate(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
    option: (u32, u32, u32),
) -> Result<Visibility, String> {
    if npc.entry == 9500 && !crate::encounter::blackrock_depths::bar::rewarded(ctx, actor.guid) {
        return Err("The Love Potion has not been rewarded".into());
    }
    // Check the imported operands as well as the id before using the instance script.
    if npc.entry == crate::encounter::blackrock_depths::DOOMREL
        && option
            == (
                lyracore_shared::constants::gossip_condition::REFERENCE,
                1947,
                0,
            )
        && matches!(
            ctx.db.game_gossip_condition().condition_id().find(1947),
            Some(GossipCondition {
                kind: 34,
                value1: 3,
                value2: 0,
                value3: 0,
                value4: 0,
                flags: 0,
                ..
            })
        )
    {
        return crate::encounter::blackrock_depths::challenge_available(ctx, npc)
            .then_some(Visibility::Normal)
            .ok_or_else(|| "Doom'rel is unavailable for a challenge".into());
    }
    use lyracore_shared::constants::gossip_condition::GAMEOBJECT;
    option_visibility(
        option.0,
        condition_check(ctx, actor, npc).evaluate_option(option),
        || option.0 != GAMEOBJECT && crate::auth::is_game_master(ctx, actor.guid),
    )
}

/// vmangos `Player::GetGossipTextId`: highest satisfied condition id wins, the earlier row on a tie.
fn winning_greeting(
    mut check: crate::condition::Check<'_>,
    fallback: u32,
    rows: impl Iterator<Item = (u32, u32, u32)>,
) -> u32 {
    rows.filter(|&(_, _, condition_id)| check.evaluate(condition_id) == Ok(true))
        .min_by_key(|&(row_id, _, condition_id)| (std::cmp::Reverse(condition_id), row_id))
        .map_or(fallback, |(_, text_id, _)| text_id)
}

fn entry_greeting(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
) -> u32 {
    // Player::SendPreparedGossip replaces the spawn text whenever a menu is assigned.
    use crate::game_creature_spawn;
    let fallback = ctx
        .db
        .game_gossip_menu()
        .entry()
        .find(npc.entry)
        .map(|menu| menu.text_id)
        .or_else(|| {
            let spawn = ctx.db.game_creature_spawn().guid().find(npc.guid)?;
            ctx.db
                .game_gossip_spawn_greeting()
                .guid()
                .find(crate::creatures::source_of(&spawn))
                .map(|row| row.text_id)
        })
        .unwrap_or(DEFAULT_GOSSIP_MESSAGE);
    let rows = ctx.db.game_gossip_greeting().by_entry().filter(&npc.entry);
    winning_greeting(
        condition_check(ctx, actor, npc),
        fallback,
        rows.map(|row| (row.row_id, row.text_id, row.condition_id)),
    )
}

/// The greeting `npc` opens its entry menu with for `actor`; starts that greeting's script.
pub(crate) fn open_entry_greeting(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
) -> u32 {
    if npc.entry == 9500 {
        return crate::encounter::blackrock_depths::bar::greeting(ctx, actor.guid);
    }
    let text_id = entry_greeting(ctx, actor, npc);
    start_script(
        ctx,
        (gossip_script_scope::ENTRY_GREETING, npc.entry, text_id),
        npc.guid,
        actor.guid,
    );
    text_id
}

pub(crate) fn open_menu_greeting(
    ctx: &ReducerContext,
    character: u64,
    source: u64,
    menu: &GossipMenuProfile,
) -> u32 {
    if menu.menu_id == 2076 {
        return crate::encounter::blackrock_depths::bar::greeting(ctx, character);
    }
    use crate::condition::Party;
    let party = if lyracore_shared::guid::is_gameobject(source) {
        Party::Object(source)
    } else {
        Party::Unit(source)
    };
    let rows = ctx
        .db
        .game_gossip_menu_profile_greeting()
        .by_menu()
        .filter(profile_key(menu.menu_id));
    let text_id = winning_greeting(
        crate::condition::Check::for_character(ctx, character).source(party),
        menu.text_id,
        rows.map(|row| (row.row_id, row.text_id, row.condition_id)),
    );
    start_script(
        ctx,
        (
            gossip_script_scope::PROFILE_GREETING,
            profile_key(menu.menu_id),
            text_id,
        ),
        source,
        character,
    );
    text_id
}

fn synthesized_service_matches(
    ctx: &ReducerContext,
    npc: &crate::WorldEntity,
    menu_id: Option<u32>,
    selected_action: u32,
) -> bool {
    if !matches!(
        selected_action,
        gossip_option::VENDOR | gossip_option::INNKEEPER
    ) {
        return false;
    }
    let has_authored_service = if let Some(menu_id) = menu_id {
        ctx.db
            .game_gossip_menu_profile_option()
            .by_menu()
            .filter(profile_key(menu_id))
            .any(|option| option.action == selected_action)
    } else {
        ctx.db
            .game_gossip_option()
            .by_entry()
            .filter(&npc.entry)
            .any(|option| option.action == selected_action)
    };
    !has_authored_service
}

fn service_available(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
    selected_action: u32,
) -> bool {
    match selected_action {
        gossip_option::VENDOR => {
            npc.npc_flags & npc_flags::VENDOR != 0
                && ctx
                    .db
                    .game_npc_vendor()
                    .by_vendor()
                    .filter(&npc.entry)
                    .any(|stock| {
                        ctx.db
                            .game_item_template()
                            .entry()
                            .find(stock.item_entry)
                            .is_some()
                    })
        }
        gossip_option::INNKEEPER => npc.npc_flags & npc_flags::INNKEEPER != 0,
        gossip_option::TRAINER => {
            crate::trainer::validate_trainer_interaction(ctx, actor, npc.guid).is_ok()
        }
        gossip_option::UNLEARNTALENTS => {
            actor.level >= u32::from(MIN_TALENT_LEVEL)
                && crate::helpers::character_by_guid(ctx, actor.guid).is_some_and(|character| {
                    use crate::game_creature_template;
                    ctx.db
                        .game_creature_template()
                        .entry()
                        .find(npc.entry)
                        .is_some_and(|trainer| {
                            trainer.trainer_type == lyracore_shared::trainer::trainer_type::CLASS
                                && trainer.trainer_class == character.class
                        })
                })
                // CanTrainAndResetTalentsOf does not require a nonempty trainer list.
                && crate::npc_interaction::serving_npc(
                    ctx,
                    actor,
                    npc.guid,
                    crate::npc_interaction::NpcService::Trainer,
                )
                .is_ok()
        }
        // vmangos `Player::PrepareGossipMenu`: a Hunter's pet trainer, for a pet with spells.
        gossip_option::UNLEARNPETSKILLS => {
            use crate::game_creature_template;
            npc.npc_flags & npc_flags::TRAINER != 0
                && ctx
                    .db
                    .game_creature_template()
                    .entry()
                    .find(npc.entry)
                    .is_some_and(|trainer| {
                        trainer.trainer_type == lyracore_shared::trainer::trainer_type::PETS
                            && trainer.trainer_class == crate::creatures::hunter_pet::CLASS_HUNTER
                    })
                && crate::creatures::pet_training::untrain_offer(ctx, actor.guid).is_some()
        }
        gossip_option::QUESTGIVER => npc.npc_flags & npc_flags::QUESTGIVER != 0,
        gossip_option::ARMORER => npc.npc_flags & npc_flags::REPAIR != 0,
        gossip_option::SPIRITGUIDE => {
            npc.npc_flags & npc_flags::SPIRITGUIDE != 0
                && actor.player_flags & lyracore_shared::constants::player_flags::GHOST != 0
                && crate::battleground::player(ctx, actor.guid).is_some()
        }
        gossip_option::AUCTIONEER => npc.npc_flags & npc_flags::AUCTIONEER != 0,
        gossip_option::STABLEPET => {
            npc.npc_flags & npc_flags::STABLEMASTER != 0
                && actor.class() == crate::creatures::hunter_pet::CLASS_HUNTER
        }
        gossip_option::BATTLEFIELD => {
            use crate::battleground;
            npc.npc_flags & npc_flags::BATTLEMASTER != 0
                && battleground::offered(ctx)
                && battleground::battlemaster_kind(ctx, npc.entry)
                    .and_then(lyracore_shared::battleground::map_of)
                    .and_then(|map| battleground::playable_on(ctx, map))
                    .is_some_and(|template| {
                        crate::helpers::character_by_guid(ctx, actor.guid).is_some_and(
                            |character| battleground::level_admits(&template, character.level),
                        )
                    })
        }
        gossip_option::TAXI => npc.npc_flags & npc_flags::TAXI != 0,
        gossip_option::BANKER => npc.npc_flags & npc_flags::BANKER != 0,
        gossip_option::PETITIONER => npc.npc_flags & npc_flags::PETITIONER != 0,
        gossip_option::TABARDDESIGNER => npc.npc_flags & npc_flags::TABARDDESIGNER != 0,
        _ => true,
    }
}

pub(crate) fn apply_gossip_select(
    ctx: &ReducerContext,
    character_guid: u64,
    npc_guid: u64,
    selection: Selection,
) -> Result<u32, String> {
    let (actor, npc) = interaction(ctx, character_guid, npc_guid, selection.action)?;
    apply_selection(
        ctx,
        &actor,
        &npc,
        selection,
        OptionSource::Unchecked,
        String::new(),
    )
}

pub(crate) fn apply_selection(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
    selection: Selection,
    source: OptionSource,
    code: String,
) -> Result<u32, String> {
    let (target_menu, _) = select_gate(ctx, actor, npc, &selection, source)?;
    let character_guid = actor.guid;
    let npc_guid = npc.guid;
    if npc.entry == 9500 && selection.action == gossip_option::GOSSIP {
        crate::encounter::blackrock_depths::bar::reward(ctx, 9500, npc_guid, character_guid, 4201);
    }
    if npc.entry == crate::encounter::dungeons::grubbis::EMI
        && selection.menu_id == 0
        && selection.action == gossip_option::GOSSIP
    {
        crate::encounter::dungeons::grubbis::start(ctx, npc, character_guid);
    }
    crate::hooks::fire_on_gossip_select(
        ctx,
        &crate::hooks::GossipSelectPayload {
            character_guid,
            npc_guid,
            option_id: selection.option_id,
            option_row_id: selection.row_id,
            code,
        },
    );
    // u32::MAX denotes a synthesized service line, which has no source option.
    if selection.row_id != u32::MAX {
        let scope = option_scope(npc_guid, selection.menu_id);
        start_script(ctx, (scope, selection.row_id, 0), npc_guid, character_guid);
    }
    Ok(target_menu)
}
