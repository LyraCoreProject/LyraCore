pub(crate) mod channel;
pub(crate) mod named;
pub(crate) mod replacements;
pub(crate) mod smokey;

use crate::actor::{ActionRefusal, ActionRefusalKind};
use lyracore_shared::condition::Unavailable;
use lyracore_shared::eventai::ScriptTable;
use lyracore_shared::quest::AcceptanceRefusal;
use std::collections::BTreeSet;

use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::game_gameobject;
use crate::game_item_instance;
use crate::game_item_template;
use crate::game_world_entity;
use crate::native::object::QuestChests;

pub use lyracore_shared::quest::{objective_kind, quest_role};

pub(crate) use lyracore_shared::quest::allowed_in_raid;

pub(crate) fn quest_type_of(ctx: &ReducerContext, quest_entry: u32) -> u32 {
    ctx.db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .map_or(0, |quest| quest.quest_type)
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuestCreditRecipientPolicy {
    SelectedCharacter,
    InvokerBeneficiary,
    TapGroup,
    EligibleGroup,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuestEvent {
    pub quest_entry: u32,
    pub recipient_policy: QuestCreditRecipientPolicy,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct CastCredit {
    pub creature_entry: u32,
    pub spell_id: u32,
    pub recipient_policy: QuestCreditRecipientPolicy,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct KillCredit {
    pub creature_entry: u32,
    pub recipient_policy: QuestCreditRecipientPolicy,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventAiQuestCredit {
    QuestEvent(QuestEvent),
    CastCredit(CastCredit),
    KillCredit(KillCredit),
    ScriptEvent(ScriptQuestEvent),
    FailQuest(u32),
    TalkCredit,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptQuestEvent {
    pub quest_entry: u32,
    pub distance_yd: u32,
    pub group: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct EventAiQuestCreditContext {
    pub source_creature_guid: u64,
    pub source_x: f32,
    pub source_y: f32,
    pub source_map_id: u32,
    pub source_instance_id: u64,
    pub selected_character: Option<u64>,
    pub invoker_beneficiary: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QuestCreditOutcome {
    Applied,
    Refused,
}

pub(crate) const MAX_QUEST_LOG_SIZE: usize = 20;
pub(crate) const QUEST_REWARD_CHOICES_COUNT: u32 = 6;

#[derive(Debug, PartialEq, Eq)]
struct QuestPayout {
    money: u32,
    xp: Option<u32>,
}

fn quest_payout(
    level: u32,
    quest_level: u32,
    reward_xp: u32,
    reward_money_max_level: u32,
    rated_xp: impl FnOnce(u32) -> u32,
) -> QuestPayout {
    if level >= crate::xp::LEVEL_CAP {
        QuestPayout {
            money: reward_money_max_level,
            xp: None,
        }
    } else {
        let xp = lyracore_shared::quest::quest_xp_for_level(reward_xp, quest_level, level);
        QuestPayout {
            money: 0,
            xp: Some(rated_xp(xp)),
        }
    }
}

#[table(
    accessor = game_quest_template,
    public,
    index(accessor = by_next_quest, btree(columns = [next_quest_id]))
)]
pub struct QuestTemplate {
    #[primary_key]
    pub entry: u32,
    pub min_level: u32,
    pub quest_level: u32,
    pub title: String,
    pub reward_money: u32,
    pub reward_xp: u32,
    #[default(0)]
    pub prev_quest_id: u32,
    #[default(0)]
    pub required_races: u32,
    #[default(0)]
    pub required_classes: u32,
    #[default(0)]
    pub zone_or_sort: i32,
    #[default(0)]
    pub rew_rep_faction_1: u32,
    #[default(0)]
    pub rew_rep_value_1: i32,
    #[default(0)]
    pub rew_rep_faction_2: u32,
    #[default(0)]
    pub rew_rep_value_2: i32,
    #[default(0)]
    pub src_item: u32,
    #[default(0)]
    pub src_item_count: u32,
    #[default(false)]
    pub repeatable: bool,
    #[default(0)]
    pub next_quest_id: u32,
    #[default(0)]
    pub limit_time: u32,
    #[default(0)]
    pub reward_money_max_level: u32,
    #[default(0)]
    pub quest_type: u32,
    #[default(0)]
    pub required_skill: u32,
    #[default(0)]
    pub required_skill_value: u32,
    #[default(0)]
    pub required_min_rep_faction: u32,
    #[default(0)]
    pub required_min_rep_value: i32,
    #[default(0)]
    pub required_max_rep_faction: u32,
    #[default(0)]
    pub required_max_rep_value: i32,
    #[default(0)]
    pub required_money: u32,
    #[default(0)]
    pub rew_rep_faction_3: u32,
    #[default(0)]
    pub rew_rep_value_3: i32,
    #[default(0)]
    pub rew_rep_faction_4: u32,
    #[default(0)]
    pub rew_rep_value_4: i32,
    #[default(0)]
    pub rew_rep_faction_5: u32,
    #[default(0)]
    pub rew_rep_value_5: i32,
    /// `RewSpell`: shown in the quest windows; cast at turn-in when `reward_spell_cast` is 0.
    #[default(0)]
    pub reward_spell: u32,
    #[default(0)]
    pub reward_spell_cast: u32,
    /// vmangos `RequiredCondition`, a `game_gossip_condition` entry; 0 for none.
    #[default(0)]
    pub condition_id: u32,
}

#[table(accessor = game_quest_flags)]
pub struct QuestFlags {
    #[primary_key]
    pub quest_entry: u32,
    pub flags: u32,
}

#[table(accessor = game_quest_greeting)]
pub struct QuestGreeting {
    #[primary_key]
    pub id: u64,
    pub title: String,
    pub emote_delay: u32,
    pub emote: u32,
}

#[table(accessor = game_quest_emote)]
pub struct QuestEmote {
    #[primary_key]
    pub quest_entry: u32,
    pub incomplete_emote: u32,
    pub complete_emote: u32,
    pub offer_reward_emote_1: u32,
    pub offer_reward_emote_2: u32,
    pub offer_reward_emote_3: u32,
    pub offer_reward_emote_4: u32,
    pub offer_reward_delay_1: u32,
    pub offer_reward_delay_2: u32,
    pub offer_reward_delay_3: u32,
    pub offer_reward_delay_4: u32,
}

#[table(
    accessor = game_quest_availability,
    index(accessor = by_exclusive_group, btree(columns = [exclusive_group]))
)]
pub struct QuestAvailability {
    #[primary_key]
    pub quest_entry: u32,
    pub exclusive_group: i32,
    pub max_level: u32,
}

/// vmangos `Method`, `SrcSpell` and `BreadcrumbForQuestId`; a quest with none of them has no row.
#[table(
    accessor = game_quest_acceptance,
    index(accessor = by_breadcrumb_for, btree(columns = [breadcrumb_for]))
)]
pub struct QuestAcceptance {
    #[primary_key]
    pub quest_entry: u32,
    /// `Method` 0: the giver marks the quest as complete before it is taken.
    pub auto_complete: bool,
    /// Cast on the Character at acceptance; 0 for none.
    pub start_spell: u32,
    /// The quest this one is a breadcrumb for; 0 for none.
    pub breadcrumb_for: u32,
    /// An odd `Method` disables acceptance but leaves item details available.
    #[default(false)]
    pub disabled: bool,
}

/// vmangos `RewRepSpilloverMask`; a quest with a zero mask has no row.
#[table(accessor = game_quest_no_spillover)]
pub struct QuestNoSpillover {
    #[primary_key]
    pub quest_entry: u32,
    /// Bit `n` set: the reputation reward `n + 1` changes no other faction.
    pub reward_mask: u8,
}

/// Predecessors beyond `prev_quest_id`: a negative `PrevQuestId` and each source `NextQuestId`.
#[table(
    accessor = game_quest_prerequisite,
    index(accessor = by_quest, btree(columns = [quest_entry]))
)]
pub struct QuestPrerequisite {
    #[primary_key]
    pub id: u64,
    pub quest_entry: u32,
    pub prev_quest_entry: u32,
    pub must_be_active: bool,
}

/// The scripts the import kept for a quest; docs/data-ingestion.md#script-tables has the rules.
#[table(accessor = game_quest_script)]
pub struct QuestScript {
    #[primary_key]
    pub quest_entry: u32,
    pub start_script: u32,
    pub complete_script: u32,
    /// The acceptance script gives this quest's event credit, so the quest cannot be shared.
    pub start_script_credits: bool,
}

#[table(accessor = game_quest_presentation)]
pub struct QuestPresentation {
    #[primary_key]
    pub quest_entry: u32,
    pub point_map_id: u32,
    pub point_x: f32,
    pub point_y: f32,
    pub point_opt: u32,
    pub end_text: String,
    pub objective_text_1: String,
    pub objective_text_2: String,
    pub objective_text_3: String,
    pub objective_text_4: String,
    pub emote_1: u32,
    pub emote_delay_1: u32,
    pub emote_2: u32,
    pub emote_delay_2: u32,
    pub emote_3: u32,
    pub emote_delay_3: u32,
    pub emote_4: u32,
    pub emote_delay_4: u32,
}
#[table(accessor = game_quest_text, public)]
pub struct QuestText {
    #[primary_key]
    pub quest_entry: u32,
    pub details: String,
    pub objectives: String,
    pub offer_reward_text: String,
    pub request_items_text: String,
}

#[table(accessor = game_quest_source_requirement, index(accessor = by_item, btree(columns = [item_entry])))]
pub struct QuestSourceRequirement {
    #[primary_key]
    pub id: u64,
    pub quest_entry: u32,
    pub item_entry: u32,
    pub required_count: u32,
}

#[table(accessor = game_quest_objective, public,
    index(accessor = by_quest, btree(columns = [quest_entry])),
    index(accessor = by_target, btree(columns = [kind, target_entry]))
)]
pub struct QuestObjective {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub quest_entry: u32,
    pub obj_index: u8,
    pub kind: u8,
    pub target_entry: u32,
    pub required_count: u32,
}

#[table(
    accessor = game_quest_event_requirement,
    index(accessor = by_quest, btree(columns = [quest_entry]))
)]
pub struct QuestEventRequirement {
    #[primary_key]
    pub id: u64,
    pub quest_entry: u32,
}

#[table(
    accessor = game_quest_cast_objective,
    index(accessor = by_spell, btree(columns = [spell_id])),
    index(accessor = by_quest, btree(columns = [quest_entry]))
)]
pub struct QuestCastObjective {
    #[primary_key]
    pub id: u64,
    pub quest_entry: u32,
    pub obj_index: u8,
    pub spell_id: u32,
}

#[table(accessor = game_quest_reward_item, public, index(accessor = by_quest, btree(columns = [quest_entry])))]
pub struct QuestRewardItem {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub quest_entry: u32,
    pub item_entry: u32,
    pub count: u32,
}

#[table(accessor = game_quest_reward_choice, public, index(accessor = by_quest, btree(columns = [quest_entry])))]
pub struct QuestRewardChoice {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub quest_entry: u32,
    pub choice_index: u8,
    pub item_entry: u32,
    pub count: u32,
}

#[table(accessor = game_creature_quest, public, index(accessor = by_creature, btree(columns = [creature_entry])))]
pub struct CreatureQuest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub quest_entry: u32,
    pub role: u8,
}

#[table(accessor = game_gameobject_quest, public, index(accessor = by_gameobject, btree(columns = [go_entry])))]
pub struct GameObjectQuest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub go_entry: u32,
    pub quest_entry: u32,
    pub role: u8,
}

#[table(
    accessor = game_character_quest,
    public,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(
        accessor = by_character_quest,
        btree(columns = [character_guid, quest_entry])
    ),
    index(
        accessor = by_character_active,
        btree(columns = [character_guid, rewarded, failed])
    ),
    index(
        accessor = by_active_deadline,
        btree(columns = [rewarded, failed, deadline_micros])
    )
)]
pub struct CharacterQuest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub quest_entry: u32,
    pub counts: Vec<u32>,
    pub rewarded: bool,
    #[default(0i64)]
    pub deadline_micros: i64,
    #[default(false)]
    pub failed: bool,
}

#[table(
    accessor = game_character_quest_event_credit,
    index(accessor = by_character, btree(columns = [character_guid]))
)]
pub struct CharacterQuestEventCredit {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub quest_entry: u32,
}

/// A repeatable quest's reward record while the Character is on that quest again.
#[table(
    accessor = game_character_quest_retake,
    index(accessor = by_character, btree(columns = [character_guid]))
)]
pub struct CharacterQuestRetake {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub quest_entry: u32,
}

#[table(accessor = game_character_quest_log)]
pub struct CharacterQuestLog {
    #[primary_key]
    pub character_guid: u64,
    pub entries: Vec<u32>,
}

crate::outside_table_catalog!(
    game_quest_presentation,
    game_quest_source_requirement,
    game_quest_flags,
    game_quest_emote,
    game_quest_greeting,
    game_quest_acceptance,
    game_quest_no_spillover,
    game_quest_availability,
    game_quest_prerequisite,
    game_quest_script,
    game_character_quest_delivery,
    game_character_quest_log,
    game_character_quest_retake
);

impl CharacterQuest {
    pub(crate) fn is_active(&self) -> bool {
        !self.rewarded && !self.failed
    }

    /// Whether this attempt or an earlier one of the quest was rewarded.
    pub(crate) fn reward_recorded(&self, ctx: &ReducerContext) -> bool {
        self.rewarded || CharacterQuestRetake::held(ctx, self.character_guid, self.quest_entry)
    }

    pub(crate) fn insert(ctx: &ReducerContext, mut row: Self) -> Self {
        if row.is_active() {
            recount_deliveries(ctx, row.character_guid, row.quest_entry, &mut row.counts);
        }
        let slot = set_quest_log_entry(ctx, row.character_guid, row.quest_entry, !row.rewarded);
        let row = ctx.db.game_character_quest().insert(row);
        crate::pass::with_open(|pass| {
            pass.missing_quests
                .remove(&(row.character_guid, row.quest_entry))
        });
        crate::native::quest::changed(ctx, None, Some(&row), slot, 0, &mut QuestChests::default());
        row
    }
    pub(crate) fn update(self, ctx: &ReducerContext) -> Self {
        self.update_with_target(ctx, 0, &mut QuestChests::default())
    }

    fn update_with_target(
        self,
        ctx: &ReducerContext,
        target_guid: u64,
        chests: &mut QuestChests,
    ) -> Self {
        let slot = set_quest_log_entry(ctx, self.character_guid, self.quest_entry, !self.rewarded);
        let table = ctx.db.game_character_quest();
        let old = table.id().find(self.id);
        let row = table.id().update(self);
        crate::pass::with_open(|pass| {
            pass.missing_quests
                .remove(&(row.character_guid, row.quest_entry))
        });
        crate::native::quest::changed(ctx, old.as_ref(), Some(&row), slot, target_guid, chests);
        if !row.is_active() {
            QuestDelivery::clear(ctx, &row);
        }
        row
    }
    pub(crate) fn delete(ctx: &ReducerContext, id: u64) -> bool {
        let table = ctx.db.game_character_quest();
        let old = table.id().find(id);
        let slot = old
            .as_ref()
            .map(|row| set_quest_log_entry(ctx, row.character_guid, row.quest_entry, false))
            .unwrap_or(255);
        let removed = table.id().delete(id);
        if let Some(row) = old {
            CharacterQuestRetake::clear(ctx, row.character_guid, row.quest_entry);
            crate::native::quest::changed(
                ctx,
                Some(&row),
                None,
                slot,
                0,
                &mut QuestChests::default(),
            );
            QuestDelivery::clear(ctx, &row);
        }
        removed
    }
}

impl CharacterQuestRetake {
    fn held(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) -> bool {
        ctx.db
            .game_character_quest_retake()
            .by_character()
            .filter(character_guid)
            .any(|row| row.quest_entry == quest_entry)
    }

    pub(crate) fn record(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) {
        if !Self::held(ctx, character_guid, quest_entry) {
            ctx.db.game_character_quest_retake().insert(Self {
                id: 0,
                character_guid,
                quest_entry,
            });
        }
    }

    /// Returns whether a retake held a reward record.
    fn clear(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) -> bool {
        let table = ctx.db.game_character_quest_retake();
        let held: Vec<_> = table
            .by_character()
            .filter(character_guid)
            .filter(|row| row.quest_entry == quest_entry)
            .map(|row| row.id)
            .collect();
        for id in &held {
            table.id().delete(id);
        }
        !held.is_empty()
    }
}

crate::character_owned!(delete, fn sweep_delete_game_character_quest_retake(ctx, character_guid) {
    let retakes = ctx.db.game_character_quest_retake();
    for row in retakes.by_character().filter(&character_guid).collect::<Vec<_>>() {
        retakes.id().delete(row.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_quest_retake(ctx, character_guid, io) {
    table = game_character_quest_retake,
    by = by_character,
    remint = id,
});

pub(crate) fn quest_log_entries(ctx: &ReducerContext, guid: u64) -> Vec<u32> {
    let entries = ctx
        .db
        .game_character_quest_log()
        .character_guid()
        .find(guid)
        .map(|log| log.entries);
    current_log(ctx, guid, entries.unwrap_or_default())
}

fn current_log(ctx: &ReducerContext, guid: u64, entries: Vec<u32>) -> Vec<u32> {
    let quests: Vec<_> = ctx
        .db
        .game_character_quest()
        .by_character_active()
        .filter((guid, false))
        .map(|quest| quest.quest_entry)
        .collect();
    // An absent companion row preserves the legacy quest-id order until the first mutation.
    reconcile_log(entries, quests)
}

// A saved position belongs to exactly one attempt. Preserve holes from swaps
// and abandonment, and place missing rows in the first free slots.
fn reconcile_log(mut entries: Vec<u32>, mut quests: Vec<u32>) -> Vec<u32> {
    entries.resize(MAX_QUEST_LOG_SIZE, 0);
    quests.sort_unstable();
    for slot in 0..entries.len() {
        let id = entries[slot];
        if id != 0 && (!quests.contains(&id) || entries[..slot].contains(&id)) {
            entries[slot] = 0;
        }
    }
    for quest in quests {
        if !entries.contains(&quest) {
            if let Some(entry) = entries.iter_mut().find(|entry| **entry == 0) {
                *entry = quest;
            }
        }
    }
    entries
}

pub(crate) fn edit_quest_log<T>(
    ctx: &ReducerContext,
    guid: u64,
    edit: impl FnOnce(&mut [u32]) -> T,
) -> T {
    let table = ctx.db.game_character_quest_log();
    let saved = table.character_guid().find(guid);
    let mut entries = current_log(
        ctx,
        guid,
        saved
            .as_ref()
            .map(|log| log.entries.clone())
            .unwrap_or_default(),
    );
    let result = edit(&mut entries);
    if entries.iter().all(|entry| *entry == 0) {
        table.character_guid().delete(guid);
        return result;
    }
    let log = CharacterQuestLog {
        character_guid: guid,
        entries,
    };
    match saved {
        Some(saved) if saved.entries == log.entries => {}
        Some(_) => {
            table.character_guid().update(log);
        }
        None => {
            table.insert(log);
        }
    }
    result
}

fn set_quest_log_entry(ctx: &ReducerContext, guid: u64, quest: u32, present: bool) -> u8 {
    edit_quest_log(ctx, guid, |entries| {
        let slot = entries
            .iter()
            .position(|entry| *entry == quest)
            .or_else(|| {
                present
                    .then(|| entries.iter().position(|entry| *entry == 0))
                    .flatten()
            });
        if let Some(slot) = slot {
            entries[slot] = if present { quest } else { 0 };
        }
        slot.map(|slot| slot as u8).unwrap_or(255)
    })
}

crate::character_owned!(delete, fn sweep_delete_game_character_quest_log(ctx, character_guid) {
    ctx.db.game_character_quest_log().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_quest_log(ctx, character_guid, io) {
    table = game_character_quest_log,
    primary_key = character_guid,
});

impl CharacterQuestEventCredit {
    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        let row = ctx.db.game_character_quest_event_credit().insert(row);
        crate::native::quest::event_credit(ctx, &row, true);
        row
    }
    fn delete(ctx: &ReducerContext, id: u64) -> bool {
        let table = ctx.db.game_character_quest_event_credit();
        let old = table.id().find(id);
        let removed = table.id().delete(id);
        if let Some(row) = old {
            crate::native::quest::event_credit(ctx, &row, false);
        }
        removed
    }
}

crate::character_owned!(delete, fn sweep_delete_game_character_quest(ctx, character_guid) {
    let quests = ctx.db.game_character_quest();
    for r in quests.by_character().filter(&character_guid).collect::<Vec<_>>() {
        crate::quest::CharacterQuest::delete(ctx, r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_quest(ctx, character_guid, io) {
    table = game_character_quest,
    by = by_character,
    remint = id,
});

crate::character_owned!(delete, fn sweep_delete_game_character_quest_event_credit(ctx, character_guid) {
    let credits = ctx.db.game_character_quest_event_credit();
    for row in credits.by_character().filter(&character_guid).collect::<Vec<_>>() {
        CharacterQuestEventCredit::delete(ctx, row.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_quest_event_credit(ctx, character_guid, io) {
    table = game_character_quest_event_credit,
    by = by_character,
    remint = id,
});

pub const MAX_OBJECTIVES: usize = 4;

pub(crate) fn required_money(ctx: &ReducerContext, quest_entry: u32) -> u32 {
    ctx.db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .map_or(0, |tmpl| tmpl.required_money)
}

fn holds_required_money(ctx: &ReducerContext, cq: &CharacterQuest) -> bool {
    has_money(ctx, cq, required_money(ctx, cq.quest_entry))
}

fn has_money(ctx: &ReducerContext, cq: &CharacterQuest, required: u32) -> bool {
    required == 0
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(cq.character_guid)
            .is_some_and(|entity| entity.money >= required)
}

fn quest_collects(ctx: &ReducerContext, quest_entry: u32, entry: u32) -> bool {
    ctx.db
        .game_quest_objective()
        .by_quest()
        .filter(&quest_entry)
        .any(|o| o.kind == objective_kind::COLLECT_ITEM && o.target_entry == entry)
}

/// Player::AdjustQuestReqItemCount includes bank storage in delivery progress.
fn delivery_count(ctx: &ReducerContext, guid: u64, entry: u32) -> u32 {
    ctx.db
        .game_item_instance()
        .by_owner_guid()
        .filter(guid)
        .filter(|item| {
            item.entry == entry
                && (crate::items::is_carried_slot(item.slot)
                    || crate::items::is_bank_slot(item.slot))
        })
        .map(|item| item.stack_count)
        .fold(0, u32::saturating_add)
}

// AdjustQuestReqItemCount runs on accept and login. Between recounts, bank
// transfers leave each quest's own delivery counter alone.
fn recount_deliveries(ctx: &ReducerContext, guid: u64, quest: u32, counts: &mut Vec<u32>) -> bool {
    let mut changed = false;
    for objective in ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(quest)
        .filter(|o| o.kind == objective_kind::COLLECT_ITEM)
    {
        let index = usize::from(objective.obj_index);
        if index >= counts.len() {
            counts.resize(index + 1, 0);
            changed = true;
        }
        let count = delivery_count(ctx, guid, objective.target_entry).min(objective.required_count);
        changed |= counts[index] != count;
        counts[index] = count;
    }
    changed
}

// The saved completion status and the counters in the client's quest log are
// independent of AdjustQuestReqItemCount's carried-and-banked objective totals.
#[table(accessor = game_character_quest_delivery,
    index(accessor = by_attempt, btree(columns = [character_guid, quest_entry])))]
pub struct QuestDelivery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub quest_entry: u32,
    pub incomplete: bool,
    pub displayed: Vec<u32>,
    // IncompleteQuest clears the log bit but keeps m_explored for completion and login.
    #[default(false)]
    pub exploration_hidden: bool,
}
crate::character_owned!(delete, fn sweep_delete_game_character_quest_delivery(ctx, character_guid) {
    ctx.db.game_character_quest_delivery().by_attempt().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_quest_delivery(ctx, character_guid, io) {
    table = game_character_quest_delivery,
    by = by_attempt,
    remint = id,
});

impl QuestDelivery {
    pub(crate) fn read(ctx: &ReducerContext, quest: &CharacterQuest) -> Self {
        Self::for_attempt(ctx, quest.character_guid, quest.quest_entry)
    }

    fn for_attempt(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) -> Self {
        ctx.db
            .game_character_quest_delivery()
            .by_attempt()
            .filter((character_guid, quest_entry))
            .next()
            .unwrap_or(Self {
                id: 0,
                character_guid,
                quest_entry,
                incomplete: false,
                displayed: Vec::new(),
                exploration_hidden: false,
            })
    }

    fn clear(ctx: &ReducerContext, quest: &CharacterQuest) {
        ctx.db
            .game_character_quest_delivery()
            .by_attempt()
            .delete((quest.character_guid, quest.quest_entry));
    }

    fn save(self, ctx: &ReducerContext) {
        let rows = ctx.db.game_character_quest_delivery();
        if !self.incomplete && !self.exploration_hidden && self.displayed.is_empty() {
            if self.id != 0 {
                rows.id().delete(self.id);
            }
        } else if self.id == 0 {
            rows.insert(self);
        } else {
            rows.id().update(self);
        }
    }

    fn login(&mut self, previously_complete: bool, now_satisfied: bool) {
        self.displayed.clear();
        self.exploration_hidden = false;
        self.incomplete = !previously_complete && now_satisfied;
    }

    fn recheck_completion(&mut self, satisfied: bool) -> bool {
        if !self.incomplete || !satisfied {
            return false;
        }
        self.incomplete = false;
        true
    }

    fn credit(&mut self, index: usize, previous: u32, next: u32, explored: bool) {
        self.incomplete = false;
        if next < previous && explored {
            self.exploration_hidden = true;
        }
        if next > previous {
            if self.displayed.len() <= index {
                self.displayed.resize(index + 1, 0);
            }
            // SendQuestUpdateAddItem reuses the original count for every batch.
            // SetQuestSlotCounter clears six bits, then ORs the full byte into the word.
            // All full batches write the same byte, so one full batch and the tail suffice.
            let gain = next - previous;
            let last = previous + (gain - 1) % 63 + 1;
            self.displayed[index] = last & 63;
            let full = if gain > 63 { previous + 63 } else { 0 };
            let spill = ((full | last) & 0xc0) >> 6;
            if spill != 0 && index + 1 < MAX_OBJECTIVES {
                if self.displayed.len() <= index + 1 {
                    self.displayed.resize(index + 2, 0);
                }
                self.displayed[index + 1] |= spill;
            }
        }
    }
}

// Player::_SaveQuestStatus stores game seconds plus whole remaining seconds.
// _LoadQuestStatus restarts that many seconds from login. Keep overdue deadlines
// visible until the first timer pass can notify the returning player.
fn restored_deadline(deadline: i64, logout: u64, now: i64) -> i64 {
    const SECOND: i64 = 1_000_000;
    if deadline <= 0 || logout == 0 {
        return deadline;
    }
    let logout = i64::try_from(logout).unwrap_or(i64::MAX);
    let remaining = deadline.saturating_sub(logout).max(0) / SECOND;
    let saved = (logout / SECOND + remaining) * SECOND;
    if saved <= now {
        saved.max(1)
    } else {
        saved.saturating_add(now.rem_euclid(SECOND))
    }
}

pub(crate) fn restore_at_login(ctx: &ReducerContext, guid: u64, logout: u64) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let quests = ctx.db.game_character_quest();
    for mut quest in quests.by_character_active().filter((guid, false, false)) {
        let deadline = restored_deadline(quest.deadline_micros, logout, now);
        let mut state = QuestDelivery::read(ctx, &quest);
        let mut counts = quest.counts.clone();
        let recounted = recount_deliveries(ctx, guid, quest.quest_entry, &mut counts);
        if recounted {
            let objectives = QuestObjectives::read(ctx, &quest);
            let was_complete = !state.incomplete && objectives.requirements_met(ctx, &quest);
            quest.counts = counts;
            state.login(was_complete, objectives.requirements_met(ctx, &quest));
        }
        if recounted || deadline != quest.deadline_micros {
            quest.deadline_micros = deadline;
            quests.id().update(quest);
        }
        if recounted || state.exploration_hidden || !state.displayed.is_empty() {
            if !recounted {
                state.displayed.clear();
                state.exploration_hidden = false;
            }
            state.save(ctx);
        }
    }
}

/// Moves the deadlines of a Character that was in the world until `saved`, so that each quest has
/// the time left that it had then. From the start on they run in real time, as for any Character
/// offline.
pub(crate) fn restart_deadlines(ctx: &ReducerContext, guid: u64, saved: i64) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let quests = ctx.db.game_character_quest();
    for mut quest in quests.by_character_active().filter((guid, false, false)) {
        let deadline = deadline_after_restart(quest.deadline_micros, saved, now);
        if deadline != quest.deadline_micros {
            quest.deadline_micros = deadline;
            quests.id().update(quest);
        }
    }
}

/// Counts whole seconds from `saved`, as [`restored_deadline`] does at the login after it.
fn deadline_after_restart(deadline: i64, saved: i64, now: i64) -> i64 {
    const SECOND: i64 = 1_000_000;
    if deadline <= saved || now <= saved {
        return deadline;
    }
    let left = (deadline - saved) / SECOND;
    let down = now / SECOND - saved / SECOND;
    saved.saturating_add((down + left) * SECOND)
}

// Player::ItemAddedQuestCheck, KilledMonsterCredit, CastedCreatureOrGO and
// TalkedToCreature visit log slots, even when the player has swapped them.
// Only consult the saved layout when more than one quest is affected.
fn in_log_order<T>(ctx: &ReducerContext, guid: u64, rows: &mut [T], entry: impl Fn(&T) -> u32) {
    if rows.len() > 1 {
        let log = quest_log_entries(ctx, guid);
        rows.sort_by_key(|row| {
            log.iter()
                .position(|id| *id == entry(row))
                .unwrap_or(MAX_QUEST_LOG_SIZE)
        });
    }
}

pub(crate) fn deliveries_for_item(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> impl Iterator<Item = (CharacterQuest, QuestObjective)> + '_ {
    ctx.db
        .game_character_quest()
        .by_character_active()
        .filter((guid, false, false))
        .filter_map(move |quest| {
            let objective = ctx
                .db
                .game_quest_objective()
                .by_quest()
                .filter(quest.quest_entry)
                .filter(|o| o.kind == objective_kind::COLLECT_ITEM && o.target_entry == entry)
                .min_by_key(|o| o.obj_index)?;
            Some((quest, objective))
        })
}

pub(crate) fn ordered_deliveries(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> Vec<(CharacterQuest, QuestObjective)> {
    let mut deliveries: Vec<_> = deliveries_for_item(ctx, guid, entry).collect();
    in_log_order(ctx, guid, &mut deliveries, |(q, _)| q.quest_entry);
    deliveries
}

pub(crate) enum DeliveryChange {
    Added(u32),
    Removed(u32),
    // HandleSellItemOpcode shrinks a partial stack before ItemRemovedQuestCheck.
    PartialSale(u32),
}

impl DeliveryChange {
    fn apply(
        &self,
        previous: u32,
        required: u32,
        carried_after: impl FnOnce() -> u32,
        banked: bool,
    ) -> u32 {
        match *self {
            Self::Added(count) => previous.saturating_add(count),
            Self::Removed(count) | Self::PartialSale(count) if previous < required => {
                previous.saturating_sub(count)
            }
            Self::Removed(count) if banked => carried_after().saturating_sub(count),
            Self::PartialSale(count) => carried_after().saturating_sub(count),
            Self::Removed(_) => carried_after(),
        }
        .min(required)
    }
}

pub(crate) fn delivery_changed(
    ctx: &ReducerContext,
    item: &crate::ItemInstance,
    change: DeliveryChange,
) {
    // The stack write has landed. A full counter uses the remaining carried
    // quantity directly unless the debit was from the bank or a partial sale.
    let mut carried = None;
    for (quest, objective) in ordered_deliveries(ctx, item.owner_guid, item.entry) {
        let Some(count) = quest.counts.get(usize::from(objective.obj_index)) else {
            continue;
        };
        let next = change.apply(
            *count,
            objective.required_count,
            || {
                *carried.get_or_insert_with(|| {
                    crate::items::item_count(ctx, item.owner_guid, item.entry)
                })
            },
            crate::items::is_bank_slot(item.slot),
        );
        let previous = *count;
        let mut state = QuestDelivery::read(ctx, &quest);
        if previous == next && !(state.incomplete && matches!(change, DeliveryChange::Added(_))) {
            continue;
        }
        let index = usize::from(objective.obj_index);
        let slot = set_quest_log_entry(ctx, quest.character_guid, quest.quest_entry, true);
        crate::native::quest::delivery_update(ctx, quest, slot, 0, |mut current| {
            let explored = next < previous && QuestObjectives::read(ctx, &current).explored;
            // Player::ItemAddedQuestCheck skips SendQuestUpdateAddItem
            // for the source item, including its packed counter write.
            if next > previous && source_item(ctx, current.quest_entry) == item.entry {
                state.incomplete = false;
            } else {
                state.credit(index, previous, next, explored);
            }
            state.save(ctx);
            current.counts[index] = next;
            ctx.db.game_character_quest().id().update(current)
        });
    }
}

// Player::AreaExploredOrEventHappens stores one explored flag per attempt.
// World represents alternative entrances as separate trigger objectives.
#[derive(Clone, Default)]
struct QuestObjectives {
    requires_event: bool,
    explored: bool,
    counted: Vec<lyracore_shared::quest::Objective>,
}

impl QuestObjectives {
    fn event(ctx: &ReducerContext, quest: &CharacterQuest) -> Self {
        Self {
            requires_event: quest.quest_entry == crate::creatures::windsor::MASQUERADE
                || crate::areatrigger::requires_trigger_event(quest.quest_entry)
                || ctx
                    .db
                    .game_quest_event_requirement()
                    .by_quest()
                    .filter(quest.quest_entry)
                    .next()
                    .is_some(),
            explored: ctx
                .db
                .game_character_quest_event_credit()
                .by_character()
                .filter(quest.character_guid)
                .any(|credit| credit.quest_entry == quest.quest_entry),
            counted: Vec::new(),
        }
    }

    fn read(ctx: &ReducerContext, quest: &CharacterQuest) -> Self {
        let mut objectives = Self::event(ctx, quest);
        for objective in ctx
            .db
            .game_quest_objective()
            .by_quest()
            .filter(quest.quest_entry)
        {
            objectives.include(&objective, &quest.counts);
        }
        objectives
    }

    fn include(&mut self, objective: &QuestObjective, counts: &[u32]) {
        if objective.kind == objective_kind::EXPLORE_AREATRIGGER {
            self.requires_event = true;
            self.explored |= counts
                .get(usize::from(objective.obj_index))
                .copied()
                .unwrap_or(0)
                >= objective.required_count;
        } else {
            self.counted.push(lyracore_shared::quest::Objective {
                kind: objective.kind,
                index: objective.obj_index,
                target_entry: objective.target_entry,
                required_count: objective.required_count,
            });
        }
    }

    fn satisfied(&self, counts: &[u32], reputation: impl FnMut(u32) -> i32) -> bool {
        lyracore_shared::quest::objectives_complete(
            self.counted.iter().copied(),
            counts,
            reputation,
            self.requires_event,
            self.explored,
        )
    }

    fn requirements_met(&self, ctx: &ReducerContext, quest: &CharacterQuest) -> bool {
        self.can_complete(ctx, quest, required_money(ctx, quest.quest_entry))
    }

    fn can_complete(&self, ctx: &ReducerContext, quest: &CharacterQuest, required: u32) -> bool {
        has_money(ctx, quest, required)
            && self.satisfied(&quest.counts, |faction| {
                crate::reputation::reputation(ctx, quest.character_guid, faction).unwrap_or(0)
            })
    }

    // AreaExploredOrEventHappens sets the log bit even before turn-in is available.
    fn log_state(
        &self,
        delivery: &QuestDelivery,
        failed: bool,
        complete: impl FnOnce() -> bool,
    ) -> u8 {
        let explored = self.explored && !delivery.exploration_hidden;
        u8::from(explored || (!failed && !delivery.incomplete && complete()))
            | (u8::from(failed) << 1)
    }
}

// Player::MoneyChanged and ReputationChanged call IncompleteQuest only
// when losing a requirement of a completed quest. Evaluate the other
// requirements on the qualifying side of the crossing, before or after
// the write. An explored but still incomplete quest keeps its log bit.
pub(crate) fn quest_threshold_changed(
    ctx: &ReducerContext,
    quest: &CharacterQuest,
    gained: bool,
    qualifying_standing: Option<(u32, i32)>,
) -> bool {
    if gained && !timer_allows_completion(ctx, quest) {
        return false;
    }
    if qualifying_standing.is_some() && !holds_required_money(ctx, quest) {
        return false;
    }
    let objectives = QuestObjectives::read(ctx, quest);
    if !objectives.satisfied(&quest.counts, |faction| {
        if let Some((_, value)) = qualifying_standing.filter(|&(changed, _)| changed == faction) {
            return value;
        }
        crate::reputation::reputation(ctx, quest.character_guid, faction).unwrap_or(0)
    }) {
        return false;
    }

    let mut delivery = QuestDelivery::read(ctx, quest);
    if !gained && delivery.incomplete {
        return false;
    }
    let hide = !gained && objectives.explored;
    if delivery.incomplete || delivery.exploration_hidden != hide {
        delivery.incomplete = false;
        delivery.exploration_hidden = hide;
        delivery.save(ctx);
    }
    true
}

/// Both sides of a counter update see the same delivery, event credit and quest definition.
pub(crate) struct QuestLogView {
    pub(crate) objectives: Vec<QuestObjective>,
    pub(crate) delivery: QuestDelivery,
    pub(crate) source_item: u32,
    required_money: u32,
    event: QuestObjectives,
}

impl QuestLogView {
    pub(crate) fn read(ctx: &ReducerContext, quest: &CharacterQuest) -> Self {
        let template = ctx.db.game_quest_template().entry().find(quest.quest_entry);
        Self {
            objectives: ctx
                .db
                .game_quest_objective()
                .by_quest()
                .filter(quest.quest_entry)
                .collect(),
            delivery: QuestDelivery::read(ctx, quest),
            source_item: template.as_ref().map_or(0, |t| t.src_item),
            required_money: template.map_or(0, |t| t.required_money),
            event: QuestObjectives::event(ctx, quest),
        }
    }

    pub(crate) fn state(&self, ctx: &ReducerContext, quest: &CharacterQuest) -> u8 {
        let mut objectives = self.event.clone();
        for objective in &self.objectives {
            objectives.include(objective, &quest.counts);
        }
        // Expiration prevents turn-in immediately, but does not clear a log bit until FailQuest.
        objectives.log_state(&self.delivery, quest.failed, || {
            objectives.can_complete(ctx, quest, self.required_money)
        })
    }
}

pub(crate) fn quest_is_complete(ctx: &ReducerContext, cq: &CharacterQuest) -> bool {
    objectives_satisfied(ctx, cq) && !QuestDelivery::read(ctx, cq).incomplete
}

fn objectives_satisfied(ctx: &ReducerContext, cq: &CharacterQuest) -> bool {
    timer_allows_completion(ctx, cq) && QuestObjectives::read(ctx, cq).requirements_met(ctx, cq)
}

fn timer_allows_completion(ctx: &ReducerContext, cq: &CharacterQuest) -> bool {
    cq.deadline_micros <= 0
        || cq.deadline_micros > crate::time::now(ctx).to_micros_since_unix_epoch()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QuestRelation {
    pub(crate) quest_entry: u32,
    pub(crate) role: u8,
}

fn creature_relations(ctx: &ReducerContext, creature_entry: u32) -> Vec<QuestRelation> {
    ctx.db
        .game_creature_quest()
        .by_creature()
        .filter(&creature_entry)
        .map(|r| QuestRelation {
            quest_entry: r.quest_entry,
            role: r.role,
        })
        .collect()
}

// GameObject::ActivateToQuest considers both available starts and outstanding turn-ins.
pub(crate) fn object_offers_quest(ctx: &ReducerContext, viewer: u64, entry: u32) -> bool {
    let Some(actor) = ctx.db.game_world_entity().guid().find(viewer) else {
        return false;
    };
    gameobject_relations(ctx, entry)
        .into_iter()
        .any(|r| match r.role {
            quest_role::START => {
                crate::game_events::quest_offered(ctx, r.quest_entry)
                    && ctx
                        .db
                        .game_quest_template()
                        .entry()
                        .find(r.quest_entry)
                        .is_some_and(|q| start_offer(ctx, &actor, &q).startable)
            }
            quest_role::END => {
                character_quest_row(ctx, viewer, r.quest_entry).is_some_and(|q| q.is_active())
            }
            _ => false,
        })
}

fn gameobject_relations(ctx: &ReducerContext, go_entry: u32) -> Vec<QuestRelation> {
    ctx.db
        .game_gameobject_quest()
        .by_gameobject()
        .filter(&go_entry)
        .map(|r| QuestRelation {
            quest_entry: r.quest_entry,
            role: r.role,
        })
        .collect()
}

/// Map lookup for quest queries. A resolved giver with no relations still gets a status reply.
pub(crate) fn giver_relations(
    ctx: &ReducerContext,
    giver_guid: u64,
    actor: &crate::WorldEntity,
) -> Option<Vec<QuestRelation>> {
    if let Some(entity) = ctx.db.game_world_entity().guid().find(giver_guid) {
        if entity.is_player() {
            // Player::GetObjectByTypeMask always resolves the querying player.
            return (giver_guid == actor.guid).then(Vec::new);
        }
        return crate::helpers::in_same_partition(&entity, actor.map_id, actor.instance_id)
            .then(|| creature_relations(ctx, entity.entry));
    }
    let object = ctx.db.game_gameobject().guid().find(giver_guid)?;
    crate::helpers::in_same_partition(actor, object.map_id, object.instance_id)
        .then(|| gameobject_relations(ctx, object.template_entry))
}

pub(crate) fn character_quest_row(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Option<CharacterQuest> {
    let key = (character_guid, quest_entry);
    let find = || {
        ctx.db
            .game_character_quest()
            .by_character_quest()
            .filter(key)
            .next()
    };
    if crate::pass::with_open(|pass| pass.missing_quests.contains(&key)) == Some(true) {
        crate::pass::audit("an absent quest attempt", || true, || find().is_none());
        return None;
    }
    let row = find();
    if row.is_none() {
        crate::pass::with_open(|pass| pass.missing_quests.insert(key));
    }
    row
}

pub(crate) fn quest_is_taken(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) -> bool {
    character_quest_row(ctx, character_guid, quest_entry).is_some_and(|quest| quest.is_active())
}

/// vmangos `Player::AreaExploredOrEventHappens`: a taken quest's event objective is met.
pub(crate) fn event_happened(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) {
    if let Some(quest) = character_quest_row(ctx, character_guid, quest_entry) {
        if !quest.is_active() {
            return;
        }
        credit_event(ctx, quest);
    }
    // AreaExploredOrEventHappens checks completion outside the log-slot guard.
    reward_flag_quest(ctx, character_guid, quest_entry);
}

fn credit_event(ctx: &ReducerContext, quest: CharacterQuest) {
    if QuestObjectives::read(ctx, &quest).explored {
        recheck_recounted_quest(ctx, quest, 0);
        return;
    }
    CharacterQuestEventCredit::insert(
        ctx,
        CharacterQuestEventCredit {
            id: 0,
            character_guid: quest.character_guid,
            quest_entry: quest.quest_entry,
        },
    );
}

/// Player::HasQuestForGO runs before the template quest-id check.
pub(crate) fn needs_gameobject(ctx: &ReducerContext, viewer: u64, entry: u32) -> Option<bool> {
    let mut objectives = ctx
        .db
        .game_quest_objective()
        .by_target()
        .filter((objective_kind::USE_GAMEOBJECT, entry))
        .peekable();
    objectives.peek()?;
    Some(objectives.any(|obj| {
        character_quest_row(ctx, viewer, obj.quest_entry).is_some_and(|quest| {
            quest.is_active()
                && quest
                    .counts
                    .get(usize::from(obj.obj_index))
                    .copied()
                    .unwrap_or(0)
                    < obj.required_count
                && (!crate::group::in_raid(ctx, viewer)
                    || allowed_in_raid(
                        quest_type_of(ctx, obj.quest_entry),
                        quest_flags(ctx, obj.quest_entry),
                    ))
        })
    }))
}

/// vmangos QUEST_STATUS_INCOMPLETE: taken, not failed, and its objectives not yet met.
pub(crate) fn quest_is_incomplete(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> bool {
    character_quest_row(ctx, character_guid, quest_entry)
        .is_some_and(|quest| quest.is_active() && !quest_is_complete(ctx, &quest))
}

enum GiverKind {
    Automatic,
    Creature(u32),
    GameObject(u32),
    Item { entry: u32, text_id: u32 },
    Party(u64),
}

fn dead_actor() -> ActionRefusal {
    ActionRefusal::new(
        ActionRefusalKind::DeadActor,
        "dead players cannot use that quest giver",
    )
}

// GetItemByGuid and DestroyItemCount with check_bank visit bank bag
// contents but skip mounted bank bags. GetItemCount includes both.
fn quest_item_position(item: &crate::ItemInstance) -> bool {
    crate::items::is_carried_slot(item.slot)
        || (crate::items::is_bank_slot(item.slot) && !item.address().bank_socket())
}

pub(crate) fn quest_giver_item(
    ctx: &ReducerContext,
    owner: u64,
    giver: u64,
) -> Option<crate::ItemInstance> {
    ctx.db
        .game_item_instance()
        .guid()
        .find(giver)
        .filter(|item| item.owner_guid == owner && quest_item_position(item))
}

fn quest_object_available(kind: u8, blocked: bool) -> bool {
    kind == lyracore_shared::constants::go_type::QUESTGIVER && !blocked
}

fn validate_giver(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    giver_guid: u64,
) -> Result<GiverKind, ActionRefusal> {
    if let Some(giver) = ctx.db.game_world_entity().guid().find(giver_guid) {
        if giver.is_player() {
            return validate_party_giver(ctx, player, giver_guid, &giver);
        }
        let giver = crate::npc_interaction::serving_npc(
            ctx,
            player,
            giver_guid,
            crate::npc_interaction::NpcService::QuestGiver,
        )?;
        return Ok(GiverKind::Creature(giver.entry));
    }
    // vmangos `CanInteractWithQuestGiver`: no GameObject or item serves a dead Character.
    if player.dead {
        return Err(dead_actor());
    }
    if crate::gameobject::is_gameobject_guid(giver_guid) {
        let (go, template) = crate::gameobject::usable_go(ctx, player.guid, giver_guid)?;
        if !quest_object_available(
            template.type_id,
            crate::npc_interaction::player_blocked(ctx, player.guid),
        ) {
            return Err(ActionRefusal::new(
                ActionRefusalKind::CannotAct,
                "cannot interact with quest object",
            ));
        }
        return Ok(GiverKind::GameObject(go.template_entry));
    }
    quest_giver_item(ctx, player.guid, giver_guid)
        .map(|i| GiverKind::Item {
            entry: i.entry,
            text_id: i.item_text_id,
        })
        .ok_or_else(|| ActionRefusal::new(ActionRefusalKind::MissingTarget, "no such quest giver"))
}

pub(crate) fn resolve_reward_player(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest: u32,
    serves_dead: fn(&ReducerContext, &crate::WorldEntity) -> bool,
) -> Option<crate::WorldEntity> {
    let player = ctx.db.game_world_entity().guid().find(player_guid)?;
    reward_ender(ctx, &player, giver_guid, quest, serves_dead)?;
    Some(player)
}

// Reward opcodes resolve an ender on the current map without repeating the hello gates.
// RequestReward and ChooseReward use different visibility rules for dead characters.
fn reward_ender(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    guid: u64,
    quest: u32,
    serves_dead: fn(&ReducerContext, &crate::WorldEntity) -> bool,
) -> Option<GiverKind> {
    use lyracore_shared::constants::type_mask;
    let giver = if let Some(npc) = ctx.db.game_world_entity().guid().find(guid) {
        if npc.is_player()
            || npc.type_mask & type_mask::CREATURE != type_mask::CREATURE
            || !crate::helpers::in_same_partition(&npc, player.map_id, player.instance_id)
            || crate::creatures::unbagwa::blocked(ctx, &npc, quest)
            || (npc.entry == crate::creatures::riggle::ENTRY
                && quest == crate::creatures::riggle::QUEST
                && !crate::creatures::riggle::open(ctx))
            || (player.dead && !serves_dead(ctx, &npc))
        {
            return None;
        }
        GiverKind::Creature(npc.entry)
    } else {
        let go = ctx.db.game_gameobject().guid().find(guid)?;
        if player.dead
            || go.despawned
            || go.map_id != player.map_id
            || go.instance_id != player.instance_id
        {
            return None;
        }
        GiverKind::GameObject(go.template_entry)
    };
    giver_has_quest_role(ctx, &giver, quest, quest_role::END).then_some(giver)
}

pub(crate) fn quest_ender(
    ctx: &ReducerContext,
    giver_guid: u64,
) -> Option<lyracore_shared::mail::QuestGiver> {
    use lyracore_shared::mail::QuestGiver;
    if let Some(giver) = ctx.db.game_world_entity().guid().find(giver_guid) {
        return (!giver.is_player()).then_some(QuestGiver::Creature(giver.entry));
    }
    ctx.db
        .game_gameobject()
        .guid()
        .find(giver_guid)
        .map(|go| QuestGiver::Gameobject(go.template_entry))
}

fn validate_party_giver(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    giver_guid: u64,
    giver: &crate::WorldEntity,
) -> Result<GiverKind, ActionRefusal> {
    let same_group = match (
        crate::group::active_group_of(ctx, player.guid),
        crate::group::active_group_of(ctx, giver_guid),
    ) {
        (Some(a), Some(b)) => a.group_id == b.group_id,
        _ => false,
    };
    if !same_group {
        return Err("target is not a quest giver".to_string().into());
    }
    if player.dead {
        return Err(dead_actor());
    }
    if giver.dead {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "quest giver is dead",
        ));
    }
    Ok(GiverKind::Party(giver_guid))
}

fn giver_has_quest_role(
    ctx: &ReducerContext,
    giver: &GiverKind,
    quest_entry: u32,
    role: u8,
) -> bool {
    match *giver {
        GiverKind::Automatic => false,
        GiverKind::Creature(entry) => {
            creature_relations(ctx, entry).contains(&QuestRelation { quest_entry, role })
        }
        GiverKind::GameObject(entry) => {
            gameobject_relations(ctx, entry).contains(&QuestRelation { quest_entry, role })
        }
        GiverKind::Item { entry, .. } => {
            role == quest_role::START
                && ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(entry)
                    .is_some_and(|t| t.start_quest == quest_entry)
        }
        GiverKind::Party(sharer_guid) => {
            role == quest_role::START && share::can_share(ctx, sharer_guid, quest_entry)
        }
    }
}

const QUEST_NOT_OFFERED: &str = "that quest giver does not offer this quest";

pub(crate) fn accept_gates(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
) -> Result<Option<CharacterQuest>, String> {
    let existing =
        acceptance_gate(ctx, player, tmpl).map_err(|refusal| refusal.text(tmpl.min_level))?;
    if !crate::game_events::quest_offered(ctx, tmpl.entry) {
        return Err(QUEST_NOT_OFFERED.to_string());
    }
    Ok(existing)
}

/// Breadcrumbs and CONDITION_QUESTAVAILABLE can lead back into each other. Share the
/// breadcrumb depth bound and limit branching across nested condition evaluations.
const QUEST_DEPTH: usize = 4;

#[derive(Default)]
struct QuestBudget {
    visits: std::cell::Cell<usize>,
    // QuestHistory returns bool. Keep errors separate so reversing a condition cannot admit them.
    error: std::cell::Cell<Option<Unavailable>>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct QuestSearch<'a> {
    path: [u32; QUEST_DEPTH],
    depth: usize,
    budget: Option<&'a QuestBudget>,
}

impl QuestSearch<'_> {
    fn refuse(self, error: Unavailable) -> bool {
        if let Some(budget) = self.budget {
            budget.error.set(Some(error));
        }
        false
    }

    pub(crate) fn available(
        self,
        ctx: &ReducerContext,
        player: &crate::WorldEntity,
        entry: u32,
    ) -> Result<bool, Unavailable> {
        let target = ctx
            .db
            .game_quest_template()
            .entry()
            .find(entry)
            .ok_or(Unavailable::MissingQuest(entry))?;
        let budget = QuestBudget::default();
        let budget = self.budget.unwrap_or(&budget);
        let search = QuestSearch {
            budget: Some(budget),
            ..self
        };
        let met = search.takeable(ctx, player.guid, applicant(player), &target);
        budget.error.get().map_or(Ok(met), Err)
    }

    fn takeable(
        mut self,
        ctx: &ReducerContext,
        character_guid: u64,
        applicant: lyracore_shared::quest::Applicant,
        target: &QuestTemplate,
    ) -> bool {
        if self.path[..self.depth].contains(&target.entry) {
            return self.refuse(Unavailable::QuestCycle(target.entry));
        }
        if self.depth == QUEST_DEPTH {
            return self.refuse(Unavailable::Limit);
        }
        if let Some(budget) = self.budget {
            if budget.visits.get() >= 32 {
                return self.refuse(Unavailable::Limit);
            }
            budget.visits.set(budget.visits.get() + 1);
        }
        self.path[self.depth] = target.entry;
        self.depth += 1;
        let inputs = acceptance_inputs_at(ctx, character_guid, applicant, target, self);
        inputs.acceptance().is_ok() && crate::game_events::quest_offered(ctx, target.entry)
    }
}

struct CharacterQuestHistory<'a> {
    ctx: &'a ReducerContext,
    character_guid: u64,
    applicant: lyracore_shared::quest::Applicant,
    search: QuestSearch<'a>,
    /// The last breadcrumb target asked about, so a Gate and a mark evaluate it once.
    target: std::cell::Cell<Option<(u32, bool)>>,
    /// The quest's condition answer, so an offer's Gate and mark evaluate it once.
    condition: std::cell::Cell<Option<(u32, bool)>>,
}

impl lyracore_shared::quest::QuestHistory for CharacterQuestHistory<'_> {
    fn standing(&self, quest_entry: u32) -> lyracore_shared::quest::QuestStanding {
        let Some(row) = character_quest_row(self.ctx, self.character_guid, quest_entry) else {
            return lyracore_shared::quest::QuestStanding::default();
        };
        lyracore_shared::quest::QuestStanding {
            active: row.is_active(),
            failed: row.failed,
            rewarded: row.reward_recorded(self.ctx),
            repeatable: self
                .ctx
                .db
                .game_quest_template()
                .entry()
                .find(quest_entry)
                .is_some_and(|quest| quest.repeatable),
        }
    }

    fn exclusive_group(&self, quest_entry: u32) -> i32 {
        self.ctx
            .db
            .game_quest_availability()
            .quest_entry()
            .find(quest_entry)
            .map_or(0, |availability| availability.exclusive_group)
    }

    fn exclusive_group_members(&self, group: i32) -> Vec<u32> {
        self.ctx
            .db
            .game_quest_availability()
            .by_exclusive_group()
            .filter(group)
            .map(|availability| availability.quest_entry)
            .collect()
    }

    fn reputation(&self, faction_id: u32) -> i32 {
        crate::reputation::reputation(self.ctx, self.character_guid, faction_id).unwrap_or(0)
    }

    fn skill_value(&self, skill_line: u32) -> u32 {
        crate::skill::skill_value(self.ctx, self.character_guid, skill_line, false)
    }

    fn condition_met(&self, condition_id: u32) -> bool {
        if let Some((_, met)) = self.condition.get().filter(|&(id, _)| id == condition_id) {
            return met;
        }
        let mut check = crate::condition::Check::for_character(self.ctx, self.character_guid);
        check.quest_search = self.search;
        let met = check
            .evaluate(condition_id)
            .unwrap_or_else(|error| self.search.refuse(error));
        self.condition.set(Some((condition_id, met)));
        met
    }

    fn on_timed_quest(&self) -> bool {
        self.ctx
            .db
            .game_character_quest()
            .by_character_active()
            .filter((self.character_guid, false, false))
            .any(|row| row.deadline_micros != 0)
    }

    fn can_take(&self, quest_entry: u32) -> bool {
        if let Some((_, takeable)) = self.target.get().filter(|&(entry, _)| entry == quest_entry) {
            return takeable;
        }
        let takeable = self.target_takeable(quest_entry);
        self.target.set(Some((quest_entry, takeable)));
        takeable
    }
}

impl CharacterQuestHistory<'_> {
    fn target_takeable(&self, quest_entry: u32) -> bool {
        let Some(target) = self.ctx.db.game_quest_template().entry().find(quest_entry) else {
            return self.search.refuse(Unavailable::MissingQuest(quest_entry));
        };
        self.search
            .takeable(self.ctx, self.character_guid, self.applicant, &target)
    }
}

struct AcceptanceInputs<'a> {
    requirements: lyracore_shared::quest::AcceptanceRequirements,
    applicant: lyracore_shared::quest::Applicant,
    existing: Option<CharacterQuest>,
    history: CharacterQuestHistory<'a>,
}

impl AcceptanceInputs<'_> {
    fn acceptance(&self) -> Result<(), AcceptanceRefusal> {
        lyracore_shared::quest::acceptance(
            &self.requirements,
            self.applicant,
            self.attempt(),
            &self.history,
        )
    }

    fn attempt(&self) -> Option<lyracore_shared::quest::Attempt> {
        self.existing
            .as_ref()
            .map(|row| lyracore_shared::quest::Attempt {
                rewarded: row.rewarded,
                failed: row.failed,
            })
    }
}

fn prev_chain(ctx: &ReducerContext, quest_entry: u32) -> Vec<u32> {
    ctx.db
        .game_quest_template()
        .by_next_quest()
        .filter(quest_entry)
        .map(|earlier| earlier.entry)
        .collect()
}

pub(crate) fn quest_flags(ctx: &ReducerContext, quest_entry: u32) -> u32 {
    ctx.db
        .game_quest_flags()
        .quest_entry()
        .find(quest_entry)
        .map_or(0, |row| row.flags)
}

fn acceptance_inputs<'a>(
    ctx: &'a ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
) -> AcceptanceInputs<'a> {
    acceptance_inputs_at(
        ctx,
        player.guid,
        applicant(player),
        tmpl,
        QuestSearch::default(),
    )
}

fn applicant(player: &crate::WorldEntity) -> lyracore_shared::quest::Applicant {
    lyracore_shared::quest::Applicant {
        level: player.level,
        race: player.race(),
        class: player.class(),
    }
}

/// vmangos `DependentBreadcrumbQuests`: every breadcrumb that leads to `quest_entry`.
fn dependent_breadcrumbs(ctx: &ReducerContext, quest_entry: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut targets = vec![quest_entry];
    while let Some(target) = targets.pop() {
        for row in ctx
            .db
            .game_quest_acceptance()
            .by_breadcrumb_for()
            .filter(target)
        {
            if row.quest_entry != quest_entry && !found.contains(&row.quest_entry) {
                found.push(row.quest_entry);
                targets.push(row.quest_entry);
            }
        }
    }
    found
}

// Imports run outside gameplay passes. History and conditions stay live for each applicant.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct QuestRules {
    max_level: u32,
    exclusive_group: i32,
    prev_chain: Vec<u32>,
    quest_flags: u32,
    prerequisites: Vec<lyracore_shared::quest::Prerequisite>,
    breadcrumb_for: u32,
    dependent_breadcrumbs: Vec<u32>,
    auto_complete: bool,
}

fn quest_rules(ctx: &ReducerContext, entry: u32) -> QuestRules {
    let load = || {
        let acceptance = ctx.db.game_quest_acceptance().quest_entry().find(entry);
        let availability = ctx.db.game_quest_availability().quest_entry().find(entry);
        let mut imported: Vec<_> = ctx
            .db
            .game_quest_prerequisite()
            .by_quest()
            .filter(entry)
            .collect();
        imported.sort_unstable_by_key(|row| row.id);
        QuestRules {
            max_level: availability.as_ref().map_or(0, |row| row.max_level),
            exclusive_group: availability.as_ref().map_or(0, |row| row.exclusive_group),
            prev_chain: prev_chain(ctx, entry),
            quest_flags: quest_flags(ctx, entry),
            prerequisites: imported
                .into_iter()
                .map(|row| lyracore_shared::quest::Prerequisite {
                    quest_entry: row.prev_quest_entry,
                    must_be_active: row.must_be_active,
                })
                .collect(),
            breadcrumb_for: acceptance.as_ref().map_or(0, |row| row.breadcrumb_for),
            dependent_breadcrumbs: dependent_breadcrumbs(ctx, entry),
            auto_complete: acceptance.is_some_and(|row| row.auto_complete),
        }
    };
    let Some(rules) =
        crate::pass::with_open(|pass| pass.quest_rules.entry(entry).or_insert_with(load).clone())
    else {
        return load();
    };
    crate::pass::audit("quest acceptance rules", || rules.clone(), load);
    rules
}

fn acceptance_inputs_at<'a>(
    ctx: &'a ReducerContext,
    character_guid: u64,
    applicant: lyracore_shared::quest::Applicant,
    tmpl: &QuestTemplate,
    search: QuestSearch<'a>,
) -> AcceptanceInputs<'a> {
    use lyracore_shared::quest::{
        AcceptanceRequirements, Prerequisite, ReputationRequirement, SkillRequirement,
    };
    let reputation = |faction_id, value| {
        (faction_id != 0).then_some(ReputationRequirement { faction_id, value })
    };
    let rules = quest_rules(ctx, tmpl.entry);
    let mut prerequisites = rules.prerequisites;
    if tmpl.prev_quest_id != 0 {
        prerequisites.insert(
            0,
            Prerequisite {
                quest_entry: tmpl.prev_quest_id,
                must_be_active: false,
            },
        );
    }
    AcceptanceInputs {
        requirements: AcceptanceRequirements {
            quest_entry: tmpl.entry,
            min_level: tmpl.min_level,
            max_level: rules.max_level,
            quest_level: tmpl.quest_level,
            required_races: tmpl.required_races,
            required_classes: tmpl.required_classes,
            repeatable: tmpl.repeatable,
            exclusive_group: rules.exclusive_group,
            next_in_chain: tmpl.next_quest_id,
            prev_chain: rules.prev_chain,
            quest_flags: rules.quest_flags,
            prerequisites,
            required_skill: (tmpl.required_skill != 0).then_some(SkillRequirement {
                skill_line: tmpl.required_skill,
                value: tmpl.required_skill_value,
            }),
            min_reputation: reputation(tmpl.required_min_rep_faction, tmpl.required_min_rep_value),
            max_reputation: reputation(tmpl.required_max_rep_faction, tmpl.required_max_rep_value),
            condition_id: tmpl.condition_id,
            breadcrumb_for: rules.breadcrumb_for,
            dependent_breadcrumbs: rules.dependent_breadcrumbs,
            auto_complete: rules.auto_complete,
            timed: tmpl.limit_time != 0,
        },
        applicant,
        existing: character_quest_row(ctx, character_guid, tmpl.entry),
        history: CharacterQuestHistory {
            ctx,
            character_guid,
            applicant,
            search,
            target: std::cell::Cell::new(None),
            condition: std::cell::Cell::new(None),
        },
    }
}

fn acceptance_gate(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
) -> Result<Option<CharacterQuest>, AcceptanceRefusal> {
    let inputs = acceptance_inputs(ctx, player, tmpl);
    inputs.acceptance()?;
    Ok(inputs.existing)
}

/// What a giver shows of a quest the Character can start.
pub(crate) struct StartOffer {
    /// Whether the accept Gate passes.
    pub startable: bool,
    /// The giver's overhead mark for the quest.
    pub sighting: lyracore_shared::quest::StartSighting,
    pub auto_complete: bool,
}

pub(crate) fn start_offer(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
) -> StartOffer {
    let inputs = acceptance_inputs(ctx, player, tmpl);
    let attempt = inputs.attempt();
    StartOffer {
        startable: lyracore_shared::quest::acceptance(
            &inputs.requirements,
            inputs.applicant,
            attempt,
            &inputs.history,
        )
        .is_ok(),
        sighting: lyracore_shared::quest::start_sighting(
            &inputs.requirements,
            inputs.applicant,
            attempt,
            &inputs.history,
        ),
        auto_complete: inputs.requirements.auto_complete,
    }
}

/// vmangos `Quest::IsAutoComplete`.
pub(crate) fn is_auto_complete(ctx: &ReducerContext, quest_entry: u32) -> bool {
    ctx.db
        .game_quest_acceptance()
        .quest_entry()
        .find(quest_entry)
        .is_some_and(|row| row.auto_complete)
}

pub(crate) enum AcceptQuestRefusal {
    Acceptance {
        refusal: AcceptanceRefusal,
        min_level: u32,
    },
    LogFull,
    Refused(ActionRefusal),
}

impl From<ActionRefusal> for AcceptQuestRefusal {
    fn from(refusal: ActionRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<String> for AcceptQuestRefusal {
    fn from(detail: String) -> Self {
        Self::Refused(detail.into())
    }
}

impl From<AcceptQuestRefusal> for ActionRefusal {
    fn from(refusal: AcceptQuestRefusal) -> Self {
        match refusal {
            AcceptQuestRefusal::Acceptance { refusal, min_level } => refusal.text(min_level).into(),
            AcceptQuestRefusal::LogFull => lyracore_shared::quest::QUEST_LOG_FULL_TEXT
                .to_string()
                .into(),
            AcceptQuestRefusal::Refused(refusal) => refusal,
        }
    }
}

pub(crate) fn apply_accept_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    request_accept_quest(ctx, player_guid, giver_guid, quest_entry).map_err(Into::into)
}

pub(crate) fn request_accept_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
) -> Result<(), ActionRefusal> {
    accept_offered_quest(ctx, player_guid, giver_guid, quest_entry).map_err(ActionRefusal::from)?;
    cast_start_spell(ctx, player_guid, quest_entry);
    Ok(())
}

pub(crate) fn accept_offered_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
) -> Result<(), AcceptQuestRefusal> {
    let _recipients = crate::native::hold_recipients();
    let _reads = crate::pass::hold_reads();
    let player = crate::helpers::live_entity(ctx, player_guid)
        .map_err(|_| ActionRefusal::new(ActionRefusalKind::MissingActor, "player not in world"))?;
    let giver = validate_giver(ctx, &player, giver_guid)?;
    if !giver_has_quest_role(ctx, &giver, quest_entry, quest_role::START) {
        return Err(QUEST_NOT_OFFERED.to_string().into());
    }
    if let GiverKind::Party(sharer_guid) = giver {
        share::require_quest_share(ctx, player_guid, sharer_guid, quest_entry)?;
    }
    let tmpl = ctx
        .db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .ok_or_else(|| format!("no such quest {quest_entry}"))?;
    let existing =
        acceptance_gate(ctx, &player, &tmpl).map_err(|refusal| AcceptQuestRefusal::Acceptance {
            refusal,
            min_level: tmpl.min_level,
        })?;
    // vmangos `Player::CanTakeQuest` checks `Quest::IsActive` after every requirement.
    if !crate::game_events::quest_offered(ctx, quest_entry) {
        return Err(QUEST_NOT_OFFERED.to_string().into());
    }
    share::reach_sharer(ctx, &player, quest_entry)?;
    if log_full(ctx, player_guid, existing.as_ref()) {
        return Err(AcceptQuestRefusal::LogFull);
    }
    let deadline_micros = match giver {
        GiverKind::Party(sharer_guid) if tmpl.limit_time != 0 => {
            let sharer = character_quest_row(ctx, sharer_guid, quest_entry)
                .ok_or_else(|| QUEST_NOT_OFFERED.to_string())?;
            share::inherited_deadline(
                crate::time::now(ctx).to_micros_since_unix_epoch(),
                sharer.deadline_micros,
            )
        }
        _ => accept_deadline(ctx, &tmpl),
    };
    // Darkshore's QuestAcceptGO_beached_sea tries a fresh copy before the normal
    // source-item top-up. A full bag is fine if the character already owns one.
    if let GiverKind::GameObject(entry) = giver {
        let item = match (entry, quest_entry) {
            (176190, 4722) | (176196, 4727) | (176191, 4732) => 12289,
            (176197, 4725) | (176198, 4731) => 12292,
            (175233, 4723) | (175226, 4728) | (175227, 4730) | (175230, 4733) => 12242,
            _ => 0,
        };
        if item != 0 && tmpl.src_item == item && tmpl.src_item_count <= 1 {
            let _ = crate::items::request_grant_item(ctx, player_guid, item, 1, None);
        }
    }
    let starter = match giver {
        GiverKind::Item { entry, text_id }
            if entry != tmpl.src_item && !quest_collects(ctx, quest_entry, entry) =>
        {
            Some((giver_guid, text_id))
        }
        _ => None,
    };
    apply_accept_effects(
        ctx,
        player_guid,
        quest_entry,
        &tmpl,
        existing,
        deadline_micros,
        starter,
    )?;
    if quest_entry == 7622 && matches!(giver, GiverKind::Creature(14494)) {
        crate::creatures::havenfire::accept(ctx, giver_guid, player_guid);
    }
    if quest_entry == 8519 && matches!(giver, GiverKind::GameObject(180633)) {
        crate::creatures::silithus::accept(ctx, giver_guid, player_guid);
    }
    if quest_entry == 8730 && matches!(giver, GiverKind::Creature(13020)) {
        crate::encounter::dungeons::notifications::accept_scepter(ctx, player_guid);
    }
    if quest_entry == 7046 && matches!(giver, GiverKind::Creature(13716)) {
        crate::encounter::dungeons::maraudon::accept(ctx, giver_guid, player_guid);
    }
    share::settle_on_accept(ctx, player_guid);
    start_giver_script(
        ctx,
        &giver,
        giver_guid,
        player_guid,
        quest_entry,
        ScriptTable::QuestStart,
    );
    if let GiverKind::Creature(entry) = giver {
        crate::creatures::windsor::accept(ctx, giver_guid, player_guid, entry, quest_entry);
        crate::creatures::stormwind_duels::accept(ctx, giver_guid, player_guid, entry, quest_entry);
        crate::creatures::gizelton::accept(ctx, giver_guid, player_guid, entry, quest_entry);
        crate::creatures::ignatz::accept(ctx, giver_guid, player_guid, entry, quest_entry);
        crate::creatures::darkshore_follow::accept(ctx, giver_guid, player_guid, quest_entry);
        crate::creatures::u2_e::follow::accept(ctx, giver_guid, player_guid, entry, quest_entry);
    }
    if let GiverKind::Creature(crate::creatures::tapoke::MIKHAIL) = giver {
        crate::creatures::tapoke::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if let GiverKind::Creature(crate::creatures::remulos::ENTRY) = giver {
        crate::creatures::remulos::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if let GiverKind::Creature(12920 | 12939) = giver {
        crate::creatures::triage::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if let GiverKind::Creature(crate::creatures::kernobee::ENTRY) = giver {
        crate::creatures::kernobee::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if quest_entry == crate::creatures::obsidion::QUEST
        && matches!(
            giver,
            GiverKind::Creature(crate::creatures::obsidion::ARCHAEOLOGIST)
        )
    {
        crate::creatures::obsidion::accept(ctx, giver_guid, player_guid);
    }
    if let GiverKind::Creature(crate::creatures::piznik::PIZNIK) = giver {
        crate::creatures::piznik::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if let GiverKind::Creature(4508 | 8516) = giver {
        crate::encounter::dungeons::razorfen::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    if let GiverKind::Creature(9598 | 11016) = giver {
        crate::creatures::felwood::accept(ctx, giver_guid, player_guid, quest_entry);
    }
    share::offer_to_party(ctx, player_guid, &tmpl);
    reward_flag_quest(ctx, player_guid, quest_entry);
    Ok(())
}

/// Whether taking the quest needs a log slot the Character does not have.
fn log_full(ctx: &ReducerContext, character_guid: u64, existing: Option<&CharacterQuest>) -> bool {
    existing.is_none_or(|row| row.rewarded)
        && quest_slots_used(ctx, character_guid) >= MAX_QUEST_LOG_SIZE
}

/// The item the Character receives on acceptance, or zero for none.
pub(crate) fn source_item(ctx: &ReducerContext, quest_entry: u32) -> u32 {
    ctx.db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .map_or(0, |tmpl| tmpl.src_item)
}

/// When an attempt accepted now fails; 0 for an untimed quest.
fn accept_deadline(ctx: &ReducerContext, tmpl: &QuestTemplate) -> i64 {
    if tmpl.limit_time == 0 {
        return 0;
    }
    crate::time::now(ctx).to_micros_since_unix_epoch() + i64::from(tmpl.limit_time) * 1_000_000
}

/// vmangos `HandleQuestgiverAcceptQuestOpcode` casts `SrcSpell` on the Character, triggered.
pub(crate) fn cast_start_spell(ctx: &ReducerContext, character_guid: u64, quest_entry: u32) {
    let Some(spell_id) = ctx
        .db
        .game_quest_acceptance()
        .quest_entry()
        .find(quest_entry)
        .map(|row| row.start_spell)
        .filter(|&spell_id| spell_id != 0)
    else {
        return;
    };
    let Some(character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    if let Err(reason) = crate::spell::cast_triggered(
        ctx,
        character_guid,
        spell_id,
        character.level as u8,
        character_guid,
    ) {
        spacetimedb::log::info!(
            "quest {quest_entry} start spell {spell_id} on {character_guid} refused: {reason}"
        );
    }
}

/// vmangos `AddQuest` and `RewardQuest`: a creature or GameObject giver is the source, the Character the target.
fn start_giver_script(
    ctx: &ReducerContext,
    giver: &GiverKind,
    giver_guid: u64,
    character_guid: u64,
    quest_entry: u32,
    table: ScriptTable,
) {
    if !matches!(
        giver,
        GiverKind::Creature(_) | GiverKind::GameObject(_) | GiverKind::Automatic
    ) {
        return;
    }
    if table == ScriptTable::QuestStart && matches!(giver, GiverKind::GameObject(_)) {
        crate::gameobject::pawn::accept(ctx, giver_guid, character_guid, quest_entry);
    }
    // Sirra suppresses the database end script if the summon fails. Reward spells still run.
    if table == ScriptTable::QuestEnd
        && quest_entry == 401
        && matches!(giver, GiverKind::Creature(268))
        && !crate::creatures::stitches::summon(ctx, giver_guid)
    {
        return;
    }
    let Some(scripts) = ctx.db.game_quest_script().quest_entry().find(quest_entry) else {
        return;
    };
    let script_id = if table == ScriptTable::QuestStart {
        scripts.start_script
    } else {
        scripts.complete_script
    };
    crate::creatures::start_script(ctx, table, script_id, giver_guid, character_guid);
}

/// An attempt the table does not hold yet.
fn new_attempt(
    character_guid: u64,
    quest_entry: u32,
    counts: Vec<u32>,
    deadline_micros: i64,
) -> CharacterQuest {
    CharacterQuest {
        id: 0,
        character_guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        quest_entry,
        counts,
        rewarded: false,
        deadline_micros,
        failed: false,
    }
}

fn apply_accept_effects(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
    tmpl: &QuestTemplate,
    existing: Option<CharacterQuest>,
    deadline_micros: i64,
    starter: Option<(u64, u32)>,
) -> Result<(), ActionRefusal> {
    if let Some((guid, text_id)) = starter {
        let mut plan = crate::items::ItemStoragePlan::read(ctx, character_guid);
        let missing = if tmpl.src_item == 0 {
            0
        } else {
            tmpl.src_item_count
                .max(1)
                .saturating_sub(plan.owned_count(tmpl.src_item))
        };
        // Player::CanAddQuest checks the original bags. Player::AddQuest then
        // destroys the starter before choosing the actual delivery position.
        let source = if missing > 0 {
            let template = ctx
                .db
                .game_item_template()
                .entry()
                .find(tmpl.src_item)
                .ok_or_else(|| {
                    ActionRefusal::new(
                        ActionRefusalKind::MissingResource,
                        format!("no such item {}", tmpl.src_item),
                    )
                })?;
            crate::items::ItemStoragePlan::read(ctx, character_guid)
                .positions_for_new(ctx, &template, missing)?;
            Some(template)
        } else {
            None
        };
        plan.remove_starter(guid)?;
        if let Some(template) = source {
            plan.grant(ctx, &template, missing, false, None)?;
        }
        plan.commit_with_source(ctx, crate::items::ItemPush::FROM_NPC)?;
        crate::mail_text::drop_letter_text(ctx, text_id);
    } else if tmpl.src_item != 0 {
        // vmangos reads a source item count of 0 as 1, and pushes it as received from the NPC.
        crate::items::request_missing_items(
            ctx,
            character_guid,
            tmpl.src_item,
            tmpl.src_item_count.max(1),
            crate::items::ItemPush::FROM_NPC,
        )?;
    }
    let objectives = ctx.db.game_quest_objective().by_quest().filter(quest_entry);
    let num_objectives = objectives
        .inspect(|objective| {
            if objective.kind == objective_kind::REPUTATION {
                crate::reputation::reveal(ctx, character_guid, objective.target_entry);
            }
        })
        .count()
        .min(MAX_OBJECTIVES);
    let mut counts = vec![0u32; num_objectives];
    let event_credits = ctx.db.game_character_quest_event_credit();
    for credit in event_credits
        .by_character()
        .filter(&character_guid)
        .filter(|credit| credit.quest_entry == quest_entry)
        .collect::<Vec<_>>()
    {
        CharacterQuestEventCredit::delete(ctx, credit.id);
    }
    // Player::AddQuest inherits whole seconds. A share with less than one
    // second left starts with no timer credit, even for an empty quest.
    if deadline_micros > 0 && deadline_micros <= crate::time::now(ctx).to_micros_since_unix_epoch()
    {
        let mut state = QuestDelivery::for_attempt(ctx, character_guid, quest_entry);
        state.incomplete = true;
        state.save(ctx);
    }
    match existing {
        Some(mut row) => {
            if row.rewarded {
                CharacterQuestRetake::record(ctx, character_guid, quest_entry);
            }
            recount_deliveries(ctx, character_guid, quest_entry, &mut counts);
            row.counts = counts;
            row.rewarded = false;
            row.failed = false;
            row.deadline_micros = deadline_micros;
            row.update(ctx);
        }
        None => {
            CharacterQuest::insert(
                ctx,
                new_attempt(character_guid, quest_entry, counts, deadline_micros),
            );
        }
    }
    const QUEST_TYPE_PVP: u32 = 41;
    if tmpl.quest_type == QUEST_TYPE_PVP {
        crate::pvp::accepted_pvp_quest(ctx, character_guid);
    }
    crate::hooks::fire_on_quest_accept(
        ctx,
        &crate::hooks::QuestAcceptPayload {
            character_guid,
            quest_entry,
        },
    );
    if deadline_micros != 0 {
        // A restart gives a timed quest the time that it had left at the last save.
        if let Some(unit) = ctx.db.game_world_entity().guid().find(character_guid) {
            crate::character::checkpoint_entity(ctx, &unit);
        }
    }
    Ok(())
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn grant_quest_unchecked(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    let tmpl = ctx
        .db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .ok_or_else(|| format!("no such quest {quest_entry}"))?;
    if character_quest_row(ctx, character_guid, quest_entry).is_some() {
        return Err("already on or completed that quest".to_string());
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .ok_or_else(|| format!("character {character_guid} not in world"))?;
    let deadline_micros = accept_deadline(ctx, &tmpl);
    apply_accept_effects(
        ctx,
        character_guid,
        quest_entry,
        &tmpl,
        None,
        deadline_micros,
        None,
    )
    .map_err(Into::into)
}

// The importer assigns increasing IDs in RewItemId1..4 order. Use that
// order for both the offer and the actual grants, even after row replacement.
pub(crate) fn fixed_reward_items(ctx: &ReducerContext, quest: u32) -> Vec<QuestRewardItem> {
    let mut rows: Vec<_> = ctx
        .db
        .game_quest_reward_item()
        .by_quest()
        .filter(quest)
        .collect();
    rows.sort_by_key(|row| row.id);
    rows
}

fn pick_choice_reward(
    choices: &[(u8, u32, u32)],
    reward_index: u32,
    quest_entry: u32,
) -> Result<Option<(u32, u32)>, String> {
    if choices.is_empty() {
        return Ok(None);
    }
    choices
        .iter()
        .find(|(idx, _, _)| *idx as u32 == reward_index)
        .map(|&(_, item, count)| Some((item, count)))
        .ok_or_else(|| format!("invalid reward choice {reward_index} for quest {quest_entry}"))
}

pub(crate) fn apply_turn_in_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
    reward_index: u32,
) -> Result<(), String> {
    request_turn_in_quest(ctx, player_guid, giver_guid, quest_entry, reward_index)
        .map_err(Into::into)
}

pub(crate) fn request_turn_in_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
    reward_index: u32,
) -> Result<(), ActionRefusal> {
    turn_in_offered_quest(ctx, player_guid, giver_guid, quest_entry, reward_index)?.run(ctx);
    Ok(())
}

/// A refused turn-in; vmangos `Player::CanRewardQuest` sends its own notice for the named ones.
pub(crate) enum TurnInRefusal {
    /// The Character does not carry all required delivery items.
    MissingItems,
    /// An auto-complete quest whose cost the Character cannot pay.
    MissingMoney,
    /// Each reward fits the bags alone, but there are not enough empty slots for all of them.
    RewardSlots,
    Refused(ActionRefusal),
}

impl From<ActionRefusal> for TurnInRefusal {
    fn from(refusal: ActionRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<String> for TurnInRefusal {
    fn from(detail: String) -> Self {
        Self::Refused(detail.into())
    }
}

impl From<TurnInRefusal> for ActionRefusal {
    fn from(refusal: TurnInRefusal) -> Self {
        match refusal {
            TurnInRefusal::MissingItems => "missing quest items".to_string().into(),
            TurnInRefusal::MissingMoney => "not enough money for the quest".to_string().into(),
            TurnInRefusal::RewardSlots => Self::new(
                ActionRefusalKind::InventoryFull,
                lyracore_shared::mail::INVENTORY_FULL,
            ),
            TurnInRefusal::Refused(refusal) => refusal,
        }
    }
}

/// What vmangos `Player::RewardQuest` does after it sends the completion; the caller runs it.
#[must_use]
pub(crate) struct RewardAftermath {
    /// The original quest XP below the cap. At the cap the popup shows bonus money instead.
    pub(crate) completion_xp: Option<u32>,
    giver: GiverKind,
    giver_guid: u64,
    character_guid: u64,
    tmpl: QuestTemplate,
}

impl RewardAftermath {
    pub(crate) fn run(self, ctx: &ReducerContext) {
        crate::hooks::fire_on_quest_turnin(
            ctx,
            &crate::hooks::QuestTurninPayload {
                character_guid: self.character_guid,
                quest_entry: self.tmpl.entry,
            },
        );
        let handled = match &self.giver {
            GiverKind::GameObject(_) if self.tmpl.entry == 8743 => {
                crate::gameobject::scarab::reward(ctx, self.giver_guid, self.character_guid)
            }
            GiverKind::Creature(14338) if matches!(self.tmpl.entry, 5525 | 7429) => {
                crate::creatures::dire_maul_reactions::free_knot(ctx, self.giver_guid)
            }
            GiverKind::Creature(15183) if self.tmpl.entry == 8315 => {
                crate::creatures::silithus::calling(ctx, self.giver_guid);
                true
            }
            GiverKind::GameObject(1728) if self.tmpl.entry == 524 => {
                crate::gameobject::lifecycle::dusty_rug::start(ctx, self.giver_guid);
                true
            }
            GiverKind::GameObject(1767) if self.tmpl.entry == 553 => {
                named::grave(ctx, self.giver_guid);
                true
            }
            GiverKind::GameObject(_) => {
                replacements::reward(ctx, self.giver_guid, self.character_guid, self.tmpl.entry)
            }
            GiverKind::Creature(entry) => {
                crate::battleground::reward_quest(
                    ctx,
                    self.character_guid,
                    self.giver_guid,
                    self.tmpl.entry,
                );
                if (*entry, self.tmpl.entry) == (8579, 8181) {
                    crate::creatures::ignatz::accept(
                        ctx,
                        self.giver_guid,
                        self.character_guid,
                        *entry,
                        self.tmpl.entry,
                    );
                }
                crate::creatures::alterac_troops::reward(
                    ctx,
                    self.giver_guid,
                    *entry,
                    self.tmpl.entry,
                );
                crate::encounter::blackrock_depths::bar::reward(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.character_guid,
                    self.tmpl.entry,
                ) || crate::battleground::reward_tamed_mount(
                    ctx,
                    *entry,
                    self.character_guid,
                    self.tmpl.entry,
                ) || crate::game_events::war_effort::reward_collector(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.character_guid,
                    self.tmpl.entry,
                ) || crate::creatures::terenthis::suppress_end_script(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.tmpl.entry,
                ) || crate::creatures::unbagwa::reward(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.tmpl.entry,
                ) || crate::creatures::riggle::reward(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.character_guid,
                    self.tmpl.entry,
                ) || crate::creatures::tervosh::reward(
                    ctx,
                    *entry,
                    self.giver_guid,
                    self.character_guid,
                    self.tmpl.entry,
                )
            }
            _ => false,
        };
        if !handled {
            start_giver_script(
                ctx,
                &self.giver,
                self.giver_guid,
                self.character_guid,
                self.tmpl.entry,
                ScriptTable::QuestEnd,
            );
        }
        reward_spell::grant(
            ctx,
            &self.tmpl,
            self.character_guid,
            self.giver_guid,
            &self.giver,
        );
    }
}

// Player::AreaExploredOrEventHappens, KilledMonsterCredit, CastedCreatureOrGO
// and TalkedToCreature recheck completion even when no counter advances.
// A login recount can satisfy the last delivery without changing quest status.
fn recheck_recounted_quest(
    ctx: &ReducerContext,
    attempt: CharacterQuest,
    target_guid: u64,
) -> bool {
    let satisfied = objectives_satisfied(ctx, &attempt);
    let mut delivery = QuestDelivery::read(ctx, &attempt);
    if !delivery.recheck_completion(satisfied) {
        return satisfied;
    }
    let slot = set_quest_log_entry(ctx, attempt.character_guid, attempt.quest_entry, true);
    crate::native::quest::delivery_update(ctx, attempt, slot, target_guid, |current| {
        delivery.save(ctx);
        current
    });
    true
}

/// RequestReward refreshes completion status. An eligible untaken auto-complete quest
/// can show its offer before the player brings the delivery items and money.
pub(crate) fn prepare_reward_offer(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    quest: u32,
) -> bool {
    let Some(tmpl) = ctx.db.game_quest_template().entry().find(quest) else {
        return false;
    };
    if let Some(attempt) = character_quest_row(ctx, player.guid, quest) {
        // RewardQuest keeps non-repeatable quests at QUEST_STATUS_COMPLETE.
        if attempt.rewarded && !tmpl.repeatable {
            return true;
        }
        if attempt.is_active() {
            // HandleQuestgiverRequestRewardOpcode calls CanCompleteQuest again. Login
            // may have recounted enough items without changing the saved status.
            return recheck_recounted_quest(ctx, attempt, 0);
        }
        if attempt.failed {
            return false;
        }
    }
    is_auto_complete(ctx, quest) && accept_gates(ctx, player, &tmpl).is_ok()
}

/// vmangos `Player::CanRewardQuest`: the attempt a turn-in would reward, with id 0 when untaken.
pub(crate) fn rewardable_attempt(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
) -> Result<CharacterQuest, TurnInRefusal> {
    let existing = character_quest_row(ctx, player.guid, tmpl.entry);
    if is_auto_complete(ctx, tmpl.entry) {
        return rewardable_auto_complete(ctx, player, tmpl, existing);
    }
    let cq = existing.ok_or_else(|| "you are not on that quest".to_string())?;
    if cq.rewarded {
        return Err("quest already turned in".to_string().into());
    }
    if cq.failed {
        return Err("quest has expired".to_string().into());
    }
    if !quest_is_complete(ctx, &cq) {
        return Err("quest objectives not complete".to_string().into());
    }
    require_carried_items(ctx, player.guid, tmpl.entry)?;
    Ok(cq)
}

// Player::CanRewardQuest checks carried copies even when the log is complete.
fn require_carried_items(ctx: &ReducerContext, guid: u64, quest: u32) -> Result<(), TurnInRefusal> {
    let carries_items = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(&quest)
        .filter(|objective| objective.kind == objective_kind::COLLECT_ITEM)
        .all(|objective| {
            crate::items::item_count(ctx, guid, objective.target_entry) >= objective.required_count
        });
    if !carries_items {
        return Err(TurnInRefusal::MissingItems);
    }
    Ok(())
}

// An auto-complete quest needs no accept: only its requirements, its items and its cost.
fn rewardable_auto_complete(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    tmpl: &QuestTemplate,
    existing: Option<CharacterQuest>,
) -> Result<CharacterQuest, TurnInRefusal> {
    if existing.as_ref().is_some_and(|cq| cq.rewarded) && !tmpl.repeatable {
        return Err("quest already turned in".to_string().into());
    }
    let inputs = acceptance_inputs(ctx, player, tmpl);
    // No attempt: vmangos `CanTakeQuest` with `skipStatusCheck`.
    lyracore_shared::quest::acceptance(
        &inputs.requirements,
        inputs.applicant,
        None,
        &inputs.history,
    )
    .map_err(|refusal| refusal.text(tmpl.min_level))?;
    if !crate::game_events::quest_offered(ctx, tmpl.entry) {
        return Err(QUEST_NOT_OFFERED.to_string().into());
    }
    let cq = existing.unwrap_or_else(|| new_attempt(player.guid, tmpl.entry, Vec::new(), 0));
    require_carried_items(ctx, player.guid, tmpl.entry)?;
    if player.money < tmpl.required_money {
        return Err(TurnInRefusal::MissingMoney);
    }
    Ok(cq)
}

/// vmangos `CanRewardQuest`: the rewards must fit the bags before the hand-in frees a slot.
fn reward_storage_gate(
    ctx: &ReducerContext,
    character_guid: u64,
    has_choices: bool,
    choice: Option<(u32, u32)>,
    fixed: &[(u32, u32)],
) -> Result<(), TurnInRefusal> {
    if !has_choices && fixed.is_empty() {
        return Ok(());
    }
    let positions = |(entry, count): (u32, u32)| -> Result<usize, ActionRefusal> {
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .ok_or_else(|| format!("no such item {entry}"))?;
        crate::items::ItemStoragePlan::read(ctx, character_guid).positions_for_new(
            ctx,
            &template,
            count.max(1),
        )
    };
    let mut needed = usize::from(has_choices);
    if let Some(choice) = choice {
        positions(choice)?;
    }
    for &reward in fixed {
        needed += positions(reward)?;
    }
    if crate::items::ItemStoragePlan::read(ctx, character_guid).free_ordinary_slots(ctx) < needed {
        return Err(TurnInRefusal::RewardSlots);
    }
    Ok(())
}

/// Rewards the quest. The caller announces the completion and then runs the returned aftermath.
pub(crate) fn turn_in_offered_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
    reward_index: u32,
) -> Result<RewardAftermath, TurnInRefusal> {
    let _recipients = crate::native::hold_recipients();
    let _reads = crate::pass::hold_reads();
    let entities = ctx.db.game_world_entity();
    let player = entities.guid().find(player_guid).ok_or_else(|| {
        ActionRefusal::new(ActionRefusalKind::MissingActor, "player not in world")
    })?;
    let giver = reward_ender(
        ctx,
        &player,
        giver_guid,
        quest_entry,
        crate::npc_interaction::visible_to_dead,
    )
    .ok_or_else(|| "that quest giver does not complete this quest".to_string())?;
    let tmpl = ctx
        .db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .ok_or_else(|| format!("no such quest {quest_entry}"))?;
    let cq = rewardable_attempt(ctx, &player, &tmpl)?;
    grant_reward(ctx, &player, giver_guid, giver, tmpl, cq, reward_index)
}

// Player::CanCompleteQuest uses only these five requirements for flag
// quests. CompleteQuest rewards choice zero with the player as ender and
// no turn-in popup. This is independent of Method=0 auto-complete quests.
fn reward_flag_quest(ctx: &ReducerContext, guid: u64, entry: u32) {
    const AUTO_REWARDED: u32 = 0x400;
    if quest_flags(ctx, entry) & AUTO_REWARDED == 0 {
        return;
    }
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.is_player())
    else {
        return;
    };
    let Some(tmpl) = ctx.db.game_quest_template().entry().find(entry) else {
        return;
    };
    let inputs = acceptance_inputs(ctx, &player, &tmpl);
    if inputs.existing.as_ref().is_some_and(|q| !q.is_active()) {
        return;
    }
    let requirements = lyracore_shared::quest::AcceptanceRequirements {
        min_level: tmpl.min_level,
        required_races: tmpl.required_races,
        required_classes: tmpl.required_classes,
        prerequisites: inputs.requirements.prerequisites,
        required_skill: inputs.requirements.required_skill,
        ..Default::default()
    };
    if lyracore_shared::quest::acceptance(&requirements, inputs.applicant, None, &inputs.history)
        .is_err()
    {
        return;
    }
    let attempt = inputs
        .existing
        .unwrap_or_else(|| new_attempt(guid, entry, Vec::new(), 0));
    match grant_reward(ctx, &player, guid, GiverKind::Automatic, tmpl, attempt, 0) {
        Ok(after) => after.run(ctx),
        Err(reason) => spacetimedb::log::warn!(
            "Cannot reward flag quest {entry}: {}",
            String::from(ActionRefusal::from(reason))
        ),
    }
}

fn grant_reward(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    giver_guid: u64,
    giver: GiverKind,
    tmpl: QuestTemplate,
    mut cq: CharacterQuest,
    reward_index: u32,
) -> Result<RewardAftermath, TurnInRefusal> {
    let player_guid = player.guid;
    let quest_entry = tmpl.entry;
    let mut objectives: Vec<_> = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(&quest_entry)
        .filter(|o| o.kind == objective_kind::COLLECT_ITEM)
        .collect();
    objectives.sort_by_key(|o| o.obj_index);
    let collect: Vec<_> = objectives
        .into_iter()
        .map(|o| (o.target_entry, o.required_count))
        .collect();
    let mut rewards: Vec<(u32, u32)> = fixed_reward_items(ctx, quest_entry)
        .into_iter()
        .map(|reward| (reward.item_entry, reward.count))
        .collect();
    let choices: Vec<(u8, u32, u32)> = ctx
        .db
        .game_quest_reward_choice()
        .by_quest()
        .filter(&quest_entry)
        .map(|c| (c.choice_index, c.item_entry, c.count))
        .collect();
    let choice = pick_choice_reward(&choices, reward_index, quest_entry)?;
    reward_storage_gate(ctx, player_guid, !choices.is_empty(), choice, &rewards)?;
    if let Some(reward) = choice {
        rewards.insert(0, reward);
    }
    let payout = quest_payout(
        player.level,
        tmpl.quest_level,
        tmpl.reward_xp,
        tmpl.reward_money_max_level,
        |xp| crate::xp::rated_xp(ctx, xp),
    );
    // Packages can catch a Refusal; resolve every item Gate before the infallible quest effects.
    crate::items::exchange_items(
        ctx,
        player_guid,
        &collect,
        &rewards,
        crate::items::ItemPush::QUEST_REWARD,
        || {
            // All storage checks passed. Clear the slot once before consuming
            // objectives, leaving delivery credit for other quests intact.
            cq.rewarded = true;
            cq.failed = false;
            cq.deadline_micros = 0;
            if cq.id == 0 {
                CharacterQuest::insert(ctx, cq);
            } else {
                cq.update(ctx);
            }
            CharacterQuestRetake::clear(ctx, player_guid, quest_entry);
        },
    )?;
    grant_reputation_rewards(ctx, player_guid, &tmpl);
    // Consuming worn items updated the Character row, so read it again before paying.
    let mut player = ctx
        .db
        .game_world_entity()
        .guid()
        .find(player_guid)
        .expect("the exchange kept the Character in the world");
    // vmangos `GiveXP` gives a dead Character none.
    if let Some(xp) = payout.xp.filter(|&xp| xp > 0 && !player.dead) {
        crate::xp::grant_xp_with_notice(ctx, &mut player, xp, |granted| {
            crate::xp::XpEvent::send(
                ctx,
                player_guid,
                crate::xp::XpEvent {
                    killed_guid: 0,
                    total_exp: granted,
                    is_kill: false,
                    rested_bonus: 0,
                },
            );
        });
    }
    // Player::RewardQuest caps the level bonus before applying the quest reward or cost.
    player.money = crate::items::credit_money(player.money, payout.money);
    player.money = player.money.saturating_sub(tmpl.required_money);
    player.money = crate::items::credit_money(player.money, tmpl.reward_money);
    // SendQuestReward checks the level after GiveXP, even when this reward reached the cap.
    let completion_xp = payout.xp.filter(|_| player.level < crate::xp::LEVEL_CAP);
    player.update(ctx);
    Ok(RewardAftermath {
        completion_xp,
        giver,
        giver_guid,
        character_guid: player_guid,
        tmpl,
    })
}

fn grant_reputation_rewards(ctx: &ReducerContext, character_guid: u64, tmpl: &QuestTemplate) {
    let gains = [
        (tmpl.rew_rep_faction_1, tmpl.rew_rep_value_1),
        (tmpl.rew_rep_faction_2, tmpl.rew_rep_value_2),
        (tmpl.rew_rep_faction_3, tmpl.rew_rep_value_3),
        (tmpl.rew_rep_faction_4, tmpl.rew_rep_value_4),
        (tmpl.rew_rep_faction_5, tmpl.rew_rep_value_5),
    ];
    let source = crate::reputation::ReputationSource::Quest {
        quest_level: tmpl.quest_level,
        no_spillover_mask: ctx
            .db
            .game_quest_no_spillover()
            .quest_entry()
            .find(tmpl.entry)
            .map_or(0, |row| row.reward_mask),
    };
    crate::reputation::gain_reputation(ctx, character_guid, source, &gains);
}

/// Player::_LoadQuestStatus replays only RewSpellCast, never the display spell fallback.
pub(crate) fn recover_reward_spells(ctx: &ReducerContext, guid: u64, level: u8) {
    use crate::spell::{knows_spell, LoadedSpell, E_LEARN_SPELL};

    let quests = ctx.db.game_quest_template();
    let casting = reward_casts::quests(ctx);
    for row in ctx.db.game_character_quest().by_character().filter(guid) {
        if !casting.contains(&row.quest_entry) || !row.reward_recorded(ctx) {
            continue;
        }
        let Some(quest) = quests.entry().find(row.quest_entry) else {
            continue;
        };
        let id = quest.reward_spell_cast;
        // A reward that is still owed is cast by `reward_spell::cast_what_is_owed`.
        if id == 0 || reward_spell::is_owed(ctx, guid, id) {
            continue;
        }
        let Ok(teacher) = LoadedSpell::load(ctx, id) else {
            continue;
        };
        if !teacher.effects.iter().any(|e| {
            e.kind == E_LEARN_SPELL
                && e.trigger_spell != 0
                && !knows_spell(ctx, guid, e.trigger_spell)
        }) {
            continue;
        }
        // Any missing lesson triggers the cast, but only slot zero gates the whole reward.
        if let Some(first) = teacher.effects.iter().find(|e| e.effect_index == 0) {
            if !reward_rank_allowed(ctx, guid, first.trigger_spell) {
                continue;
            }
        }
        if let Err(reason) = teacher.cast_triggered(ctx, guid, level, guid) {
            spacetimedb::log::info!(
                "quest {} login spell {id} for {guid} refused: {reason}",
                row.quest_entry
            );
        }
    }
}

fn reward_rank_allowed(ctx: &ReducerContext, guid: u64, taught: u32) -> bool {
    use crate::spell::knows_spell;
    use crate::{game_player_spell, game_spell, game_spell_chain};

    let chains = ctx.db.game_spell_chain();
    let Some(rank) = chains.spell_id().find(taught) else {
        return true;
    };
    if rank.rank <= 1 || knows_spell(ctx, guid, taught) {
        return true;
    }
    if !knows_spell(ctx, guid, rank.first_spell)
        || ctx.db.game_spell().spell_id().find(taught).is_none()
    {
        return false;
    }

    // The importer folds TRADE_SKILL into E_SCRIPTED. These are the build 5875 ranked
    // specializations (spell_template effect1 = 47, effect2 = 0 joined to spell_chain).
    let specialization = |id| {
        matches!(
            id,
            9787 | 9788 | 10656 | 10658 | 10660 | 17039..=17041 | 20219 | 20222
        )
    };
    if !specialization(taught) {
        return true;
    }
    // SpellMgr::IsHighRankOfSpell requires ancestry, not just a larger rank number.
    for held in ctx.db.game_player_spell().by_character().filter(guid) {
        if ctx.db.game_spell().spell_id().find(held.spell_id).is_none() {
            return false;
        }
        if !specialization(held.spell_id) {
            continue;
        }
        let Some(known) = chains.spell_id().find(held.spell_id) else {
            continue;
        };
        if known.first_spell != rank.first_spell {
            continue;
        }
        if known.rank == 0 || known.rank >= rank.rank {
            return false;
        }
        let mut previous = rank.prev_spell;
        for _ in 1..rank.rank {
            if previous == known.spell_id {
                break;
            }
            let Some(parent) = chains.spell_id().find(previous) else {
                return false;
            };
            previous = parent.prev_spell;
        }
        if previous != known.spell_id {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy)]
struct ObjectiveCredit {
    kind: u8,
    target_entry: u32,
    target_guid: u64,
    spell_id: u32,
}

impl ObjectiveCredit {
    fn creature(target_entry: u32, target_guid: u64, spell_id: u32) -> Self {
        Self {
            kind: objective_kind::KILL_CREATURE,
            target_entry,
            target_guid,
            spell_id,
        }
    }
}

#[derive(PartialEq)]
enum CreditSource {
    Direct,
    Talk,
    GroupCast,
}

pub(crate) fn on_creature_talk(
    ctx: &ReducerContext,
    character_guid: u64,
    target: &crate::WorldEntity,
) {
    script_talk(ctx, character_guid, target.entry, target.guid);
}

// Player::TalkedToCreature compares positive objective entries even for a GameObject speaker.
pub(crate) fn script_talk(ctx: &ReducerContext, character_guid: u64, entry: u32, guid: u64) {
    advance_objectives(
        ctx,
        character_guid,
        ObjectiveCredit::creature(entry, guid, 0),
        CreditSource::Talk,
    );
}

impl QuestObjective {
    fn advance(&self, counts: &mut Vec<u32>) -> bool {
        let index = usize::from(self.obj_index);
        // Exploration is not a visible counter. Extra entrances can follow all four slots.
        if self.kind == objective_kind::EXPLORE_AREATRIGGER && index >= counts.len() {
            counts.resize(index + 1, 0);
        }
        let Some(have) = counts.get_mut(index) else {
            return false;
        };
        if *have >= self.required_count {
            return false;
        }
        *have += 1;
        true
    }
}

fn advance_objectives(
    ctx: &ReducerContext,
    character_guid: u64,
    credit: ObjectiveCredit,
    source: CreditSource,
) {
    advance_with_chests(
        ctx,
        character_guid,
        credit,
        source,
        &mut QuestChests::default(),
    );
}

fn advance_with_chests(
    ctx: &ReducerContext,
    character_guid: u64,
    credit: ObjectiveCredit,
    source: CreditSource,
    chests: &mut QuestChests,
) {
    let ObjectiveCredit {
        kind,
        target_entry,
        target_guid,
        spell_id,
    } = credit;
    let talk = source == CreditSource::Talk;
    // Player::KilledMonsterCredit checks raid eligibility. CastedCreatureOrGO also
    // handles ordinary GameObject use (spell zero) and has no such check.
    let is_kill = !talk && kind == objective_kind::KILL_CREATURE && spell_id == 0;
    let in_raid =
        std::cell::LazyCell::new(|| is_kill && crate::group::in_raid(ctx, character_guid));
    let is_cast = spell_id != 0 || kind == objective_kind::USE_GAMEOBJECT;
    // vmangos credits only an incomplete quest, so a failed one in the log takes none.
    let active: Vec<CharacterQuest> = ctx
        .db
        .game_character_quest()
        .by_character_active()
        .filter((character_guid, false, false))
        .collect();
    let mut credited = Vec::new();
    for mut cq in active {
        if source == CreditSource::GroupCast
            && !lyracore_shared::quest::shareable(quest_flags(ctx, cq.quest_entry))
        {
            continue;
        }
        let entry = cq.quest_entry;
        let mut matches = ctx
            .db
            .game_quest_objective()
            .by_quest()
            .filter(&entry)
            .filter(|obj| {
                obj.kind == kind
                    && obj.target_entry == target_entry
                    && objective_matches_spell(ctx, entry, obj.obj_index, spell_id)
            })
            .peekable();
        if matches.peek().is_none() {
            continue;
        }
        if *in_raid
            && !allowed_in_raid(
                quest_type_of(ctx, cq.quest_entry),
                quest_flags(ctx, cq.quest_entry),
            )
        {
            continue;
        }
        // TalkedToCreature skips event quests even when they also require this NPC.
        if talk || kind == objective_kind::EXPLORE_AREATRIGGER {
            let objectives = QuestObjectives::read(ctx, &cq);
            if talk && objectives.requires_event {
                continue;
            }
            if !talk && objectives.explored {
                credited.push((cq, false));
                continue;
            }
        }
        // CastedCreatureOrGO stops at the first matching slot, even if it is full.
        let mut changed = false;
        if is_cast {
            if let Some(first) = matches.min_by_key(|obj| obj.obj_index) {
                changed = first.advance(&mut cq.counts);
            }
        } else {
            for objective in matches {
                changed |= objective.advance(&mut cq.counts);
            }
        }
        credited.push((cq, changed));
    }
    // A full counter can still complete a recounted delivery. Keep those
    // changes in the same log order and dirty-field boundary as new counts.
    let mut apply = |(quest, advanced): (CharacterQuest, bool)| {
        if advanced {
            quest.update_with_target(ctx, target_guid, chests);
        } else {
            recheck_recounted_quest(ctx, quest, target_guid);
        }
    };
    if credited.len() <= 1 {
        if let Some(change) = credited.pop() {
            apply(change);
        }
        return;
    }
    in_log_order(ctx, character_guid, &mut credited, |(q, _)| q.quest_entry);
    crate::native::quest::during_script(ctx, || {
        for change in credited {
            apply(change);
        }
    });
}

fn objective_matches_spell(
    ctx: &ReducerContext,
    quest_entry: u32,
    obj_index: u8,
    spell_id: u32,
) -> bool {
    ctx.db
        .game_quest_cast_objective()
        .by_quest()
        .filter(&quest_entry)
        .find(|objective| objective.obj_index == obj_index)
        .map_or(spell_id == 0, |objective| objective.spell_id == spell_id)
}

pub(crate) fn fail_incomplete(ctx: &ReducerContext, guid: u64, entry: u32) {
    if let Some(quest) = character_quest_row(ctx, guid, entry)
        .filter(|quest| quest.is_active() && !quest_is_complete(ctx, quest))
    {
        fail_quest(ctx, quest);
    }
}

pub(crate) fn fail_script_group(
    ctx: &ReducerContext,
    player: u64,
    entry: u32,
) -> QuestCreditOutcome {
    // GroupEventFailHappens includes distant members, even if the player is done.
    let Some(recipients) = script_group(ctx, player) else {
        return QuestCreditOutcome::Refused;
    };
    for guid in recipients {
        if ctx.db.game_world_entity().guid().find(guid).is_none() {
            continue;
        }
        fail_incomplete(ctx, guid, entry);
    }
    QuestCreditOutcome::Applied
}

pub(crate) fn apply_eventai_credit(
    ctx: &ReducerContext,
    request: EventAiQuestCredit,
    credit_context: &EventAiQuestCreditContext,
) -> QuestCreditOutcome {
    let source = credit_context.source_creature_guid;
    let target = credit_context.selected_character;
    let policy = match request {
        EventAiQuestCredit::FailQuest(entry) => {
            let Some(player) = script_player(ctx, source, target) else {
                return QuestCreditOutcome::Refused;
            };
            return fail_script_group(ctx, player.guid, entry);
        }
        EventAiQuestCredit::TalkCredit => {
            let Some(player) = script_player(ctx, source, target) else {
                return QuestCreditOutcome::Refused;
            };
            let other = if player.guid == source {
                target
            } else {
                Some(source)
            };
            let Some(creature) = other
                .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
                .filter(|unit| !unit.is_player())
            else {
                return QuestCreditOutcome::Refused;
            };
            on_creature_talk(ctx, player.guid, &creature);
            return QuestCreditOutcome::Applied;
        }
        EventAiQuestCredit::QuestEvent(request) => request.recipient_policy,
        EventAiQuestCredit::CastCredit(request) => request.recipient_policy,
        EventAiQuestCredit::KillCredit(request)
            if matches!(
                request.recipient_policy,
                QuestCreditRecipientPolicy::SelectedCharacter
                    | QuestCreditRecipientPolicy::EligibleGroup
            ) =>
        {
            return script_kill_credit(
                ctx,
                request.creature_entry,
                request.recipient_policy == QuestCreditRecipientPolicy::EligibleGroup,
                source,
                target,
            );
        }
        EventAiQuestCredit::KillCredit(request) => request.recipient_policy,
        EventAiQuestCredit::ScriptEvent(request) => {
            return apply_script_event(ctx, request, source, target)
        }
    };
    let Ok(recipients) = eventai_credit_recipients(ctx, policy, credit_context) else {
        return QuestCreditOutcome::Refused;
    };

    match request {
        EventAiQuestCredit::FailQuest(_)
        | EventAiQuestCredit::TalkCredit
        | EventAiQuestCredit::ScriptEvent(_) => {
            unreachable!("script credit returned before recipient selection")
        }
        EventAiQuestCredit::QuestEvent(request) => {
            if ctx
                .db
                .game_quest_template()
                .entry()
                .find(request.quest_entry)
                .is_none()
            {
                return QuestCreditOutcome::Refused;
            }
            for character_guid in recipients {
                event_happened(ctx, character_guid, request.quest_entry);
            }
        }
        EventAiQuestCredit::CastCredit(request) => {
            if request.creature_entry == 0 || request.spell_id == 0 {
                return QuestCreditOutcome::Refused;
            }
            for character_guid in recipients {
                advance_objectives(
                    ctx,
                    character_guid,
                    ObjectiveCredit::creature(
                        request.creature_entry,
                        credit_context.source_creature_guid,
                        request.spell_id,
                    ),
                    CreditSource::Direct,
                );
            }
        }
        EventAiQuestCredit::KillCredit(request) => {
            if request.creature_entry == 0 {
                return QuestCreditOutcome::Refused;
            }
            for character_guid in recipients {
                on_creature_killed(ctx, character_guid, request.creature_entry);
            }
        }
    }
    QuestCreditOutcome::Applied
}

// ScriptCommands.cpp: commands 7, 8, 70 and 83 prefer the player target.
fn script_player(
    ctx: &ReducerContext,
    source: u64,
    target: Option<u64>,
) -> Option<crate::WorldEntity> {
    let entities = ctx.db.game_world_entity();
    target
        .into_iter()
        .chain([source])
        .filter_map(|guid| entities.guid().find(guid))
        .find(crate::WorldEntity::is_player)
}

// RewardPlayerAndGroupAtEvent measures distance from that player.
pub(crate) fn script_kill_credit(
    ctx: &ReducerContext,
    entry: u32,
    group: bool,
    source: u64,
    target: Option<u64>,
) -> QuestCreditOutcome {
    let Some(player) = script_player(ctx, source, target) else {
        return QuestCreditOutcome::Refused;
    };
    if entry == 0 {
        return QuestCreditOutcome::Refused;
    }
    if !group {
        on_creature_killed(ctx, player.guid, entry);
        return QuestCreditOutcome::Applied;
    }
    reward_group(
        ctx,
        player.guid,
        || crate::loot::LootRewardReach::of_corpse(ctx, &player),
        |guid| on_creature_killed(ctx, guid, entry),
    )
}

// RewardPlayerAndGroupAtCast and RewardPlayerAndGroupAtEvent both include
// unreleased bodies in range. A solo player receives credit without a distance test.
fn reward_group(
    ctx: &ReducerContext,
    player_guid: u64,
    reach: impl FnOnce() -> crate::loot::LootRewardReach,
    award: impl Fn(u64),
) -> QuestCreditOutcome {
    match crate::group::active_membership(ctx, player_guid) {
        Err(_) => return QuestCreditOutcome::Refused,
        Ok(None) => award(player_guid),
        Ok(Some((_, group))) => {
            let members = crate::group::members_of(ctx, group.group_id);
            let reach = reach();
            let entities = ctx.db.game_world_entity();
            for member in members {
                let Some(character) = entities.guid().find(member.character_guid) else {
                    continue;
                };
                if character.is_player()
                    && (!character.dead
                        || character.player_flags & lyracore_shared::constants::player_flags::GHOST
                            == 0)
                    && (reach.includes(ctx, &character)
                        || character.dead && reach.includes_corpse_of(ctx, character.guid))
                {
                    award(character.guid);
                }
            }
        }
    }
    QuestCreditOutcome::Applied
}

pub(crate) fn group_event_happened(
    ctx: &ReducerContext,
    player: u64,
    source: &crate::WorldEntity,
    quest: u32,
) {
    reward_group(
        ctx,
        player,
        || crate::loot::LootRewardReach::of_corpse(ctx, source),
        |guid| event_happened(ctx, guid, quest),
    );
}

pub(crate) fn script_group(ctx: &ReducerContext, player: u64) -> Option<Vec<u64>> {
    Some(match crate::group::active_membership(ctx, player).ok()? {
        Some((_, group)) => crate::group::members_of(ctx, group.group_id)
            .into_iter()
            .map(|member| member.character_guid)
            .collect(),
        None => vec![player],
    })
}

pub(crate) fn apply_script_event(
    ctx: &ReducerContext,
    request: ScriptQuestEvent,
    source_guid: u64,
    target: Option<u64>,
) -> QuestCreditOutcome {
    let entities = ctx.db.game_world_entity();
    let Some(selected) = script_player(ctx, source_guid, target) else {
        return QuestCreditOutcome::Refused;
    };
    // ScriptCommand_QuestExplored measures from the non-player participant.
    // With only players (or no second participant) there is no distance gate.
    let other = if selected.guid == source_guid {
        target
    } else {
        Some(source_guid)
    };
    let source = other.filter(|_| request.distance_yd != 0).and_then(|guid| {
        if crate::gameobject::is_gameobject_guid(guid) {
            let go = ctx.db.game_gameobject().guid().find(guid)?;
            return Some((
                go.map_id,
                go.instance_id,
                crate::world::Position {
                    x: go.x,
                    y: go.y,
                    z: go.z,
                    orientation: go.orientation,
                },
                // GameObject::GetObjectBoundingRadius returns DEFAULT_WORLD_OBJECT_SIZE.
                0.388_888_9,
            ));
        }
        let unit = crate::creatures::eventai::script_unit(ctx, guid)?;
        (!unit.is_player()).then(|| {
            (
                unit.map_id,
                unit.instance_id,
                crate::world::position(ctx, &unit),
                script_credit_radius(ctx, &unit),
            )
        })
    });
    let recipients = if request.group {
        let Some(members) = script_group(ctx, selected.guid) else {
            return QuestCreditOutcome::Refused;
        };
        members
    } else {
        vec![selected.guid]
    };
    for guid in recipients {
        let Some(recipient) = entities.guid().find(guid) else {
            continue;
        };
        let in_range = source.is_none_or(|(map, instance, position, radius)| {
            crate::helpers::in_same_partition(&recipient, map, instance)
                && position.dist_sq(&crate::world::position(ctx, &recipient))
                    < (request.distance_yd as f32 + radius + script_credit_radius(ctx, &recipient))
                        .powi(2)
        });
        if in_range {
            event_happened(ctx, guid, request.quest_entry);
        } else if let Some(quest) =
            character_quest_row(ctx, guid, request.quest_entry).filter(|q| q.is_active())
        {
            fail_quest(ctx, quest);
        }
    }
    QuestCreditOutcome::Applied
}

fn script_credit_radius(ctx: &ReducerContext, entity: &crate::WorldEntity) -> f32 {
    use crate::creatures::catalogue::game_creature_display;
    if entity.is_player() {
        return crate::creatures::presentation::model_extents(ctx, entity).bounding_radius;
    }
    ctx.db
        .game_creature_display()
        .by_display()
        .filter(entity.display_id)
        .next()
        .map_or(0.389, |display| display.bounding_radius)
        * entity.scale_x
}

fn eventai_credit_recipients(
    ctx: &ReducerContext,
    policy: QuestCreditRecipientPolicy,
    credit_context: &EventAiQuestCreditContext,
) -> Result<Vec<u64>, ()> {
    if policy == QuestCreditRecipientPolicy::TapGroup {
        return tap_credit_recipients(ctx, credit_context);
    }
    eventai_credit_recipient_set(
        policy,
        credit_context,
        |guid| live_character(ctx, guid),
        |root| {
            crate::group::kill_reward_recipients(
                ctx,
                root,
                credit_context.source_x,
                credit_context.source_y,
                credit_context.source_map_id,
                credit_context.source_instance_id,
            )
        },
    )
}

fn tap_credit_recipients(
    ctx: &ReducerContext,
    credit_context: &EventAiQuestCreditContext,
) -> Result<Vec<u64>, ()> {
    if let Some(entitlement) = crate::loot::tag::death_entitlement(
        ctx,
        credit_context.source_creature_guid,
        credit_context.source_x,
        credit_context.source_y,
        credit_context.source_map_id,
        credit_context.source_instance_id,
    ) {
        return (!entitlement.recipients.is_empty())
            .then_some(entitlement.recipients)
            .ok_or(());
    }

    let beneficiary = credit_context
        .invoker_beneficiary
        .filter(|guid| live_character(ctx, *guid))
        .ok_or(())?;
    let recipients = crate::group::kill_reward_recipients(
        ctx,
        beneficiary,
        credit_context.source_x,
        credit_context.source_y,
        credit_context.source_map_id,
        credit_context.source_instance_id,
    );
    (!recipients.is_empty()).then_some(recipients).ok_or(())
}

fn eventai_credit_recipient_set(
    policy: QuestCreditRecipientPolicy,
    credit_context: &EventAiQuestCreditContext,
    mut live_character: impl FnMut(u64) -> bool,
    mut eligible_group: impl FnMut(u64) -> Vec<u64>,
) -> Result<Vec<u64>, ()> {
    let selected = credit_context
        .selected_character
        .filter(|guid| live_character(*guid));
    let beneficiary = credit_context
        .invoker_beneficiary
        .filter(|guid| live_character(*guid));
    let recipients = match policy {
        QuestCreditRecipientPolicy::SelectedCharacter => vec![selected.ok_or(())?],
        QuestCreditRecipientPolicy::InvokerBeneficiary => vec![beneficiary.ok_or(())?],
        QuestCreditRecipientPolicy::TapGroup => return Err(()),
        QuestCreditRecipientPolicy::EligibleGroup => eligible_group(selected.ok_or(())?),
    };
    let recipients: BTreeSet<u64> = recipients.into_iter().collect();
    if recipients.is_empty() || !recipients.iter().copied().all(&mut live_character) {
        return Err(());
    }
    Ok(recipients.into_iter().collect())
}

fn live_character(ctx: &ReducerContext, character_guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|character| character.is_player() && !character.dead)
}

/// Scripted kill credit can name a template without a corresponding spawn.
pub(crate) fn on_creature_killed(ctx: &ReducerContext, killer_guid: u64, creature_entry: u32) {
    credit_kill(ctx, killer_guid, creature_entry, 0);
}

pub(crate) fn credit_kills(
    ctx: &ReducerContext,
    recipients: Vec<u64>,
    entry: u32,
    target_guid: u64,
) {
    if recipients.len() > 1
        && ctx
            .db
            .game_quest_objective()
            .by_target()
            .filter((objective_kind::KILL_CREATURE, entry))
            .next()
            .is_none()
    {
        return;
    }
    let mut chests = QuestChests::default();
    let credit = ObjectiveCredit::creature(entry, target_guid, 0);
    for recipient in recipients {
        advance_with_chests(ctx, recipient, credit, CreditSource::Direct, &mut chests);
    }
}

pub(crate) fn credit_kill(ctx: &ReducerContext, killer_guid: u64, entry: u32, target_guid: u64) {
    advance_objectives(
        ctx,
        killer_guid,
        ObjectiveCredit::creature(entry, target_guid, 0),
        CreditSource::Direct,
    );
}

/// Player::RewardPlayerAndGroupAtCast measures from the target, even for the caster.
fn reward_cast(
    ctx: &ReducerContext,
    caster: u64,
    credit: ObjectiveCredit,
    reach: impl FnOnce() -> crate::loot::LootRewardReach,
) {
    reward_group(ctx, caster, reach, |guid| {
        let source = if guid == caster {
            CreditSource::Direct
        } else {
            CreditSource::GroupCast
        };
        advance_objectives(ctx, guid, credit, source);
    });
}

pub(crate) fn on_creature_spell_hit(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    spell_id: u32,
) {
    // Most spell hits cannot advance any quest. Avoid walking the caster's log for them.
    if ctx
        .db
        .game_quest_cast_objective()
        .by_spell()
        .filter(spell_id)
        .next()
        .is_none()
    {
        return;
    }
    let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    if target.is_player() || crate::creatures::pet_power::is_character_pet(&target) {
        return;
    }
    if let Some(character) = crate::loot::tag::controlling_character(ctx, caster_guid) {
        reward_cast(
            ctx,
            character,
            ObjectiveCredit::creature(target.entry, target.guid, spell_id),
            || crate::loot::LootRewardReach::of_corpse(ctx, &target),
        );
    }
}

pub(crate) fn on_gameobject_cast(
    ctx: &ReducerContext,
    player_guid: u64,
    object: &crate::gameobject::GameObject,
    spell_id: u32,
) {
    reward_cast(
        ctx,
        player_guid,
        ObjectiveCredit {
            kind: objective_kind::USE_GAMEOBJECT,
            target_entry: object.template_entry,
            target_guid: object.guid,
            spell_id,
        },
        || crate::loot::LootRewardReach::of_gameobject(object),
    );
}

pub(crate) fn on_areatrigger_entered(ctx: &ReducerContext, player_guid: u64, trigger_id: u32) {
    advance_objectives(
        ctx,
        player_guid,
        ObjectiveCredit {
            kind: objective_kind::EXPLORE_AREATRIGGER,
            target_entry: trigger_id,
            target_guid: 0,
            spell_id: 0,
        },
        CreditSource::Direct,
    );
}

crate::game_tick_pass!(fn quest_timer_pass(ctx) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    // Keep an offline deadline until world entry so the failure reaches the returning player.
    let entities = ctx.db.game_world_entity();
    let expired: Vec<CharacterQuest> = ctx
        .db
        .game_character_quest()
        .by_active_deadline()
        .filter((false, false, 1i64..=now))
        .filter(|q| entities.guid().find(q.character_guid).is_some())
        .filter(|q| !crate::transfer::is_in_transit(ctx, q.character_guid))
        .collect();
    for cq in expired {
        fail_quest(ctx, cq);
    }
});

/// Every un-rewarded row, failed ones included, because the client log shows them.
fn quest_slots_used(ctx: &ReducerContext, character_guid: u64) -> usize {
    ctx.db
        .game_character_quest()
        .by_character_active()
        .filter((character_guid, false))
        .count()
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn debug_force_expire(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    let cq = character_quest_row(ctx, character_guid, quest_entry)
        .ok_or_else(|| "you are not on that quest".to_string())?;
    if !cq.is_active() {
        return Err("quest is already terminal".to_string());
    }
    fail_quest(ctx, cq);
    Ok(())
}

/// Player::FailQuest sends a failure notice even for an untimed repeatable quest,
/// which leaves the log without ever getting a failed slot.
fn fail_quest(ctx: &ReducerContext, mut cq: CharacterQuest) {
    let Some(template) = ctx.db.game_quest_template().entry().find(cq.quest_entry) else {
        return;
    };
    let timed = template.limit_time != 0;
    crate::native::quest::failed(ctx, &cq, timed);
    if template.repeatable && !timed {
        // FailQuest returns after RemoveQuestAtSlot, even if a worn item
        // prevented removal. Do not mark the retained attempt failed.
        let owner = cq.character_guid;
        if let Err(reason) = remove_quest_at_slot(ctx, cq) {
            crate::native::inventory::item_refused(ctx, owner, reason);
        }
        return;
    }
    cq.failed = true;
    cq.deadline_micros = 0;
    cq.update(ctx);
}

pub(crate) fn apply_abandon_quest(
    ctx: &ReducerContext,
    player_guid: u64,
    quest_entry: u32,
) -> Result<(), crate::Refusal> {
    let cq = character_quest_row(ctx, player_guid, quest_entry)
        .ok_or_else(|| "you are not on that quest".to_string())?;
    if cq.rewarded {
        return Err("cannot abandon a completed quest".into());
    }
    remove_quest_at_slot(ctx, cq).map_err(|reason| crate::items::refused(reason).into())
}

pub(crate) fn remove_quest_at_slot(
    ctx: &ReducerContext,
    cq: CharacterQuest,
) -> Result<(), lyracore_shared::item::ItemRefusal> {
    take_source_item(ctx, cq.character_guid, cq.quest_entry, true)?;
    remove_from_log(ctx, cq);
    Ok(())
}

// vmangos Player::RemoveQuestAtSlot (1.12.1): leaving the log destroys quest-bonded required items.
fn destroy_quest_bonded_required_items(ctx: &ReducerContext, player_guid: u64, quest_entry: u32) {
    let quest_bonded: Vec<_> = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(&quest_entry)
        .filter(|o| o.kind == objective_kind::COLLECT_ITEM)
        .filter(|o| {
            ctx.db
                .game_item_template()
                .entry()
                .find(o.target_entry)
                .is_some_and(|tmpl| crate::items::is_quest_bonded(tmpl.bonding))
        })
        .map(|o| (o.obj_index, o.target_entry))
        .collect();
    if quest_bonded.is_empty() {
        return;
    }
    let mut copies: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(player_guid)
        .filter(quest_item_position)
        .filter_map(|item| {
            let index = quest_bonded
                .iter()
                .filter(|(_, entry)| *entry == item.entry)
                .map(|&(index, _)| index)
                .min()?;
            // DestroyItemCount(check_bank) visits the bank after equipment,
            // then each bank bag in socket and position order.
            let order = if crate::items::is_bank_slot(item.slot) {
                (4, item.slot, item.bank_position)
            } else {
                crate::items::consumption_order(item.slot)
            };
            Some((index, order, item.guid))
        })
        .collect();
    copies.sort_unstable();
    for (_, _, guid) in copies {
        crate::ItemInstance::delete(ctx, guid);
    }
}

fn take_source_item(
    ctx: &ReducerContext,
    player_guid: u64,
    quest_entry: u32,
    restore_starter: bool,
) -> Result<(), lyracore_shared::item::ItemRefusal> {
    let Some(quest) = ctx.db.game_quest_template().entry().find(quest_entry) else {
        return Ok(());
    };
    let entry = quest.src_item;
    if entry == 0 {
        return Ok(());
    }
    let Some(item) = ctx.db.game_item_template().entry().find(entry) else {
        return Ok(());
    };
    // Player::RemoveQuestAtSlot keeps a matching starter. Losing a skill does not.
    if restore_starter && item.start_quest == quest_entry {
        return Ok(());
    }
    let required = quest.src_item_count.max(1);
    if crate::items::take_quest_source(ctx, player_guid, entry, required)? && restore_starter {
        replace_quest_starter(ctx, player_guid, quest_entry, required);
    }
    Ok(())
}

fn replace_quest_starter(ctx: &ReducerContext, player_guid: u64, quest_entry: u32, count: u32) {
    // ObjectMgr reports duplicate starters as bad data. Resolve ties deterministically.
    let Some(starter) = ctx
        .db
        .game_item_template()
        .by_start_quest()
        .filter(quest_entry)
        .map(|item| item.entry)
        .min()
    else {
        return;
    };
    // Player::AddItem failure does not undo the abandonment.
    if crate::items::grant_item_as(
        ctx,
        player_guid,
        starter,
        count,
        None,
        crate::items::ItemPush::FROM_NPC,
    )
    .is_err()
    {
        let _ = crate::chat::emit_system_message(
            ctx,
            player_guid,
            "You don't have any space in your bags.".to_string(),
        );
    }
}

/// vmangos `Player::SetSkill` on a lost skill: every quest of the Character that requires the
/// skill, rewarded or not, leaves the log and reads as not started. A quest still in the log gives
/// up its source item.
pub(crate) fn forget_quests_requiring_skill(ctx: &ReducerContext, guid: u64, skill_line: u32) {
    let requiring: Vec<CharacterQuest> = ctx
        .db
        .game_character_quest()
        .by_character()
        .filter(guid)
        .filter(|row| {
            ctx.db
                .game_quest_template()
                .entry()
                .find(row.quest_entry)
                .is_some_and(|tmpl| tmpl.required_skill == skill_line)
        })
        .collect();
    for row in requiring {
        if !row.rewarded {
            if let Err(refusal) = take_source_item(ctx, guid, row.quest_entry, false) {
                spacetimedb::log::warn!(
                    "quest {} kept its source item for character {guid}: {refusal:?}",
                    row.quest_entry
                );
            }
        }
        CharacterQuest::delete(ctx, row.id);
    }
}

fn remove_from_log(ctx: &ReducerContext, mut cq: CharacterQuest) {
    let (player_guid, quest_entry) = (cq.character_guid, cq.quest_entry);
    destroy_quest_bonded_required_items(ctx, player_guid, quest_entry);
    if CharacterQuestRetake::clear(ctx, player_guid, quest_entry) {
        cq.rewarded = true;
        cq.failed = false;
        cq.deadline_micros = 0;
        cq.update(ctx);
    } else {
        CharacterQuest::delete(ctx, cq.id);
    }
}

#[cfg(feature = "debug_reducers")]
mod fixtures;
pub(crate) mod reward_casts;
pub(crate) mod reward_spell;
pub(crate) mod share;

pub(crate) use reward_spell::{
    sweep_delete_game_quest_reward_spell, sweep_transfer_game_quest_reward_spell,
};
pub(crate) use share::{
    apply_push_quest_to_party, sweep_delete_game_quest_share, sweep_transfer_game_quest_share,
};

#[cfg(test)]
mod tests {
    use super::{
        eventai_credit_recipient_set, pick_choice_reward, quest_payout, EventAiQuestCreditContext,
        QuestCreditRecipientPolicy, QuestDelivery, QuestPayout,
    };

    #[test]
    fn quest_slots_preserve_swaps_and_fill_only_free_positions() {
        let saved = vec![40, 0, 10, 20];
        let kept = super::reconcile_log(saved, vec![10, 40, 20]);
        assert_eq!(&kept[..4], &[40, 0, 10, 20]);
        let retaken = super::reconcile_log(kept, vec![10, 20, 30, 40]);
        assert_eq!(&retaken[..4], &[40, 30, 10, 20]);
        let repaired = super::reconcile_log(vec![40, 40, 99, 10], vec![10, 20, 40]);
        assert_eq!(&repaired[..4], &[40, 20, 0, 10]);
        assert_eq!(repaired.len(), super::MAX_QUEST_LOG_SIZE);
    }

    fn objective(
        quest_entry: u32,
        obj_index: u8,
        kind: u8,
        target_entry: u32,
        required_count: u32,
    ) -> super::QuestObjective {
        super::QuestObjective {
            id: 0,
            quest_entry,
            obj_index,
            kind,
            target_entry,
            required_count,
        }
    }

    #[test]
    fn either_fargodeep_entrance_satisfies_the_same_exploration_event() {
        use super::objective_kind::EXPLORE_AREATRIGGER;
        for (counts, explored) in [
            ([0, 0], false),
            ([1, 0], true),
            ([0, 1], true),
            ([1, 1], true),
        ] {
            let mut quest = super::QuestObjectives::default();
            quest.include(&objective(62, 0, EXPLORE_AREATRIGGER, 88, 1), &counts);
            quest.include(&objective(62, 1, EXPLORE_AREATRIGGER, 197, 1), &counts);
            assert_eq!(quest.explored, explored);
            assert_eq!(quest.satisfied(&counts, |_| 0), explored);
        }
    }

    #[test]
    fn a_fifth_exploration_objective_can_credit_the_quest_without_a_visible_counter() {
        use super::objective_kind::EXPLORE_AREATRIGGER;
        for (entry, trigger) in [(5156, 2208), (9260, 4096)] {
            let entrance = objective(entry, 4, EXPLORE_AREATRIGGER, trigger, 1);
            let mut counts = vec![2, 2, 0, 0];
            assert!(entrance.advance(&mut counts));
            assert!(!entrance.advance(&mut counts));
            let mut quest = super::QuestObjectives::default();
            quest.include(&entrance, &counts);
            assert!(quest.explored);
            assert_eq!(&counts[..4], &[2, 2, 0, 0]);
        }
    }

    #[test]
    fn exploring_frostmane_hold_sets_the_log_bit_before_the_fifth_kill() {
        use super::objective_kind::{EXPLORE_AREATRIGGER, KILL_CREATURE};
        let mut quest = super::QuestObjectives::default();
        let counts = [4, 1];
        quest.include(&objective(287, 0, KILL_CREATURE, 1123, 5), &counts);
        quest.include(&objective(287, 1, EXPLORE_AREATRIGGER, 97, 1), &counts);
        assert!(!quest.satisfied(&counts, |_| 0));
        let delivery = delivery_state(287);
        assert_eq!(quest.log_state(&delivery, false, || false), 1);
        assert_eq!(quest.log_state(&delivery, true, || false), 3);
        assert!(quest.satisfied(&[5, 1], |_| 0));
    }

    fn delivery_state(quest_entry: u32) -> QuestDelivery {
        QuestDelivery {
            id: 1,
            character_guid: 2,
            quest_entry,
            incomplete: false,
            displayed: vec![],
            exploration_hidden: false,
        }
    }

    #[test]
    fn a_fair_trade_displays_the_last_batch_of_a_large_shell_delivery() {
        let mut state = delivery_state(7341);
        state.credit(0, 0, 200, false);
        assert_eq!(state.displayed, [11]);
        state.credit(0, 0, 126, false);
        assert_eq!(state.displayed, [63]);
        state.credit(0, 2, 130, false);
        assert_eq!(state.displayed, [4, 1]);
    }

    #[test]
    fn darkmoon_ticket_counter_writes_keep_the_high_bits_of_each_batch() {
        use lyracore_protocol::codec::update_mask::pack_quest_counts;
        let mut state = delivery_state(7940);
        state.credit(0, 63, 64, false);
        assert_eq!(pack_quest_counts(&state.displayed, 0), 64);
        state.credit(0, 64, 264, false);
        assert_eq!(pack_quest_counts(&state.displayed, 0), 75);
        state.credit(0, 264, 265, false);
        assert_eq!(pack_quest_counts(&state.displayed, 0), 73);
    }

    #[test]
    fn losing_the_dead_fields_delivery_clears_only_the_live_exploration_bit() {
        let quest = super::QuestObjectives {
            explored: true,
            requires_event: true,
            ..Default::default()
        };
        let mut state = delivery_state(437);
        state.credit(0, 1, 0, quest.explored);
        assert_eq!(quest.log_state(&state, false, || false), 0);
        assert_eq!(quest.log_state(&state, false, || true), 1);
        state.login(false, false);
        assert_eq!(quest.log_state(&state, false, || false), 1);
    }

    #[test]
    fn requesting_a_reward_rechecks_a_delivery_recounted_at_login() {
        let mut state = delivery_state(11);
        state.login(false, true);
        assert!(!state.recheck_completion(false));
        assert!(state.incomplete);
        assert!(state.recheck_completion(true));
        assert!(!state.recheck_completion(true));
        assert!(!state.incomplete);
        assert!(state.displayed.is_empty());
    }

    #[test]
    fn accepting_from_an_object_rechecks_control_and_giver_type() {
        use lyracore_shared::constants::go_type;
        assert!(super::quest_object_available(go_type::QUESTGIVER, false));
        assert!(!super::quest_object_available(go_type::QUESTGIVER, true));
        assert!(!super::quest_object_available(go_type::CHEST, false));
    }

    #[test]
    fn a_timed_quest_reloads_only_whole_seconds_left_at_logout() {
        use super::restored_deadline;
        let logout = 10_800_000;
        let now = 11_300_000;
        assert_eq!(restored_deadline(0, logout, now), 0);
        assert_eq!(restored_deadline(11_700_000, 0, now), 11_700_000);
        assert_eq!(restored_deadline(11_700_000, logout, now), 10_000_000);
        assert_eq!(restored_deadline(12_800_000, logout, now), 12_300_000);
        assert_eq!(
            restored_deadline(12_800_000, logout, 13_000_000),
            12_000_000
        );
    }

    #[test]
    fn a_timed_quest_has_the_time_left_after_a_restart_that_it_had_at_the_save() {
        use super::{deadline_after_restart, restored_deadline};
        let (saved, start) = (10_800_000, 100_100_000);
        let at_start = |deadline| deadline_after_restart(deadline, saved, start);
        let at_login = |deadline| restored_deadline(at_start(deadline), saved as u64, start);
        assert_eq!(at_start(0), 0);
        // Whole seconds count, as at a logout. One is not lost to the fractions of the two times.
        assert_eq!(at_login(11_800_000), start + 1_000_000);
        assert_eq!(at_login(12_700_000), start + 1_000_000);
        assert_eq!(at_login(20_800_000), start + 10_000_000);
        // One that ran out before the save stays overdue.
        assert_eq!(at_start(9_900_000), 9_900_000);
    }

    #[test]
    fn quest_101_consuming_three_stacks_clears_completion_without_rewriting_item_fields() {
        use lyracore_protocol::codec::update_mask::{pack_quest_counts, quest_log_field};
        assert_eq!(quest_log_field(0, 1), 199);
        for live in [false, true] {
            let mut state = delivery_state(101);
            let amounts = [10, 5, 10];
            if live {
                for (index, count) in amounts.into_iter().enumerate() {
                    state.credit(index, 0, count, false);
                }
            }
            let mut word = pack_quest_counts(&state.displayed, 1);
            let mut writes = Vec::new();
            for (index, count) in amounts.into_iter().enumerate() {
                state.credit(index, count, 0, false);
                let next = pack_quest_counts(&state.displayed, 0);
                if word != next {
                    writes.push(next);
                }
                word = next;
            }
            assert_eq!(writes, [if live { 10 | (5 << 6) | (10 << 12) } else { 0 }]);
        }
    }

    #[test]
    fn bank_recounts_do_not_recomplete_a_reopened_quest_or_replay_item_counts() {
        let mut state = delivery_state(11);
        state.credit(0, 0, 8, false);
        state.credit(0, 8, 2, false);
        assert_eq!(state.displayed, [8]);
        state.login(false, true);
        assert!(state.incomplete);
        assert!(state.displayed.is_empty());
        state.credit(0, 8, 8, false);
        assert!(!state.incomplete);
        assert!(state.displayed.is_empty());
        state.login(true, true);
        assert!(!state.incomplete);
    }

    #[test]
    fn full_delivery_removals_recount_carried_items_and_partial_ones_keep_their_credit() {
        use super::DeliveryChange::{Added, PartialSale, Removed};

        assert_eq!(Removed(1).apply(5, 5, || 7, false), 5);
        assert_eq!(Removed(1).apply(5, 5, || 2, false), 2);
        assert_eq!(
            Removed(1).apply(4, 5, || panic!("partial counter"), false),
            3
        );
        assert_eq!(Removed(4).apply(3, 5, || 7, false), 0);
        assert_eq!(Added(2).apply(2, 5, || 7, false), 4);
        assert_eq!(PartialSale(1).apply(5, 5, || 4, false), 3);
        assert_eq!(Removed(2).apply(5, 5, || 4, true), 2);
    }

    fn quest_credit_context() -> EventAiQuestCreditContext {
        EventAiQuestCreditContext {
            source_creature_guid: 1,
            source_x: 0.0,
            source_y: 0.0,
            source_map_id: 0,
            source_instance_id: 0,
            selected_character: Some(10),
            invoker_beneficiary: Some(20),
        }
    }

    #[test]
    fn eventai_credit_recipient_policies_keep_only_authority_eligible_characters() {
        let context = quest_credit_context();
        let selected = eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::SelectedCharacter,
            &context,
            |_| true,
            |_| unreachable!("selected credit does not resolve a group"),
        )
        .unwrap();
        assert_eq!(selected, vec![10]);

        let beneficiary = eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::InvokerBeneficiary,
            &context,
            |_| true,
            |_| unreachable!("beneficiary credit does not resolve a group"),
        )
        .unwrap();
        assert_eq!(beneficiary, vec![20]);

        let eligible_group = eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::EligibleGroup,
            &context,
            |_| true,
            |root| {
                assert_eq!(root, 10);
                vec![10, 30, 30]
            },
        )
        .unwrap();
        assert_eq!(eligible_group, vec![10, 30]);

        assert!(eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::TapGroup,
            &context,
            |_| true,
            |_| unreachable!("tap credit resolves its durable snapshot"),
        )
        .is_err());
    }

    #[test]
    fn eventai_credit_recipient_loss_refuses_without_a_substitute() {
        let mut context = quest_credit_context();
        context.selected_character = None;
        assert!(eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::SelectedCharacter,
            &context,
            |_| true,
            |_| unreachable!("a missing selected Character cannot resolve a group"),
        )
        .is_err());

        context.selected_character = Some(10);
        assert!(eventai_credit_recipient_set(
            QuestCreditRecipientPolicy::EligibleGroup,
            &context,
            |guid| guid != 30,
            |_| vec![10, 30],
        )
        .is_err());
    }

    #[test]
    fn pick_choice_reward_grants_the_chosen_index() {
        let choices = [(0u8, 100u32, 1u32), (1, 200, 1), (2, 300, 5)];
        assert_eq!(pick_choice_reward(&choices, 0, 7).unwrap(), Some((100, 1)));
        assert_eq!(pick_choice_reward(&choices, 1, 7).unwrap(), Some((200, 1)));
        assert_eq!(pick_choice_reward(&choices, 2, 7).unwrap(), Some((300, 5)));
        let got = pick_choice_reward(&choices, 1, 7).unwrap();
        assert_ne!(got, Some((100, 1)));
        assert_ne!(got, Some((300, 5)));
    }

    #[test]
    fn pick_choice_reward_no_choices_is_noop() {
        assert_eq!(pick_choice_reward(&[], 0, 7).unwrap(), None);
        assert_eq!(pick_choice_reward(&[], 99, 7).unwrap(), None);
    }

    #[test]
    fn pick_choice_reward_out_of_range_is_rejected() {
        let choices = [(0u8, 100u32, 1u32), (1, 200, 1)];
        let err = pick_choice_reward(&choices, 2, 42).unwrap_err();
        assert!(err.contains("invalid reward choice 2"), "err was: {err}");
        assert!(err.contains("quest 42"), "err names the quest: {err}");
        assert!(pick_choice_reward(&choices, u32::MAX, 42).is_err());
    }

    #[test]
    fn a_level_59_turn_in_grants_the_quest_xp() {
        assert_eq!(
            quest_payout(59, 60, 1_450, 870, |xp| xp),
            QuestPayout {
                money: 0,
                xp: Some(1_450)
            }
        );
    }

    #[test]
    fn a_turn_in_scales_the_quest_xp_by_level_before_the_rate() {
        assert_eq!(
            quest_payout(59, 50, 1_450, 870, |xp| xp * 2),
            QuestPayout {
                money: 0,
                xp: Some(580)
            }
        );
    }

    #[test]
    fn a_level_60_turn_in_pays_the_max_level_money_and_no_xp() {
        assert_eq!(
            quest_payout(60, 60, 1_450, 870, |_| unreachable!("no XP at the cap")),
            QuestPayout {
                money: 870,
                xp: None
            }
        );
    }
}
