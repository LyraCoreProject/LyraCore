use std::collections::BTreeSet;

use spacetimedb::{table, ReducerContext, Table};

use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::corpse::game_corpse;
use crate::quest::game_quest_template;
use crate::WorldEntity;
use crate::{game_corpse_loot_eligible, game_loot_roll, game_loot_roll_vote};
use crate::{
    game_creature_template, game_gameobject, game_item_instance, game_item_template,
    game_world_entity,
};
use lyracore_shared::loot_roll::event_kind as roll_event_kind;

pub(crate) mod rolls;

pub(crate) use rolls::{
    apply_group_loot_rules, apply_master_give, cast_vote_on, force_resolve_rolls_for_disband,
    forget_deleted_looter, master_loot_list, release_designated_rows, sweep_loot_rolls,
};

pub(crate) mod tag;
use tag::game_corpse_kill_group;
pub(crate) use tag::{
    corpse_access, corpse_eligible_for_access, corpse_eligible_recipients, death_entitlement,
};

mod take;
pub(crate) use take::{apply_take_loot, request_take_loot, take_item};

pub(crate) mod conditions;
pub(crate) use conditions::LootConditions;

pub(crate) mod wielded;
pub(crate) use wielded::{forget_wielded_loot, roll_wielded_loot};

mod item;
pub(crate) use item::{
    disenchant, disenchant_id, forget_item_loot, has_generated_loot, has_temporary_loot, open_item,
    open_picked_item, release_item, OpenItemRefusal, OpenedItem,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LootRefusal {
    LootTagIneligible,
    OutOfRange,
    NoLootSource,
    LooterUnavailable,
    LooterDead,
    NothingToLoot,
    ItemUnavailable,
    InventoryFull,
    UniqueItemHeld,
    /// Item storage refused for a reason other than space or a unique item limit.
    StorageRefused,
    RollUnavailable,
    NotMasterLooter,
    RecipientUnavailable,
    RecipientInventoryFull,
    RecipientItemNotFound,
}

impl LootRefusal {
    pub fn as_tag(self) -> &'static str {
        match self {
            Self::LootTagIneligible => "loot:loot_tag_ineligible",
            Self::OutOfRange => "loot:out_of_range",
            Self::NoLootSource => "loot:no_loot_source",
            Self::LooterUnavailable => "loot:looter_unavailable",
            Self::LooterDead => "loot:looter_dead",
            Self::NothingToLoot => "loot:nothing_to_loot",
            Self::ItemUnavailable => "loot:item_unavailable",
            Self::InventoryFull => "loot:inventory_full",
            Self::UniqueItemHeld => "loot:unique_item_held",
            Self::StorageRefused => "loot:storage_refused",
            Self::RollUnavailable => "loot:roll_unavailable",
            Self::NotMasterLooter => "loot:not_master_looter",
            Self::RecipientUnavailable => "loot:recipient_unavailable",
            Self::RecipientItemNotFound => "loot:recipient_item_not_found",
            Self::RecipientInventoryFull => "loot:recipient_inventory_full",
        }
    }
}

impl From<LootRefusal> for String {
    fn from(refusal: LootRefusal) -> Self {
        refusal.as_tag().to_string()
    }
}

impl From<LootRefusal> for ActionRefusal {
    fn from(refusal: LootRefusal) -> Self {
        let kind = match refusal {
            LootRefusal::LooterUnavailable => ActionRefusalKind::MissingActor,
            LootRefusal::LooterDead => ActionRefusalKind::DeadActor,
            LootRefusal::NoLootSource | LootRefusal::NothingToLoot => {
                ActionRefusalKind::MissingTarget
            }
            LootRefusal::OutOfRange => ActionRefusalKind::OutOfRange,
            LootRefusal::InventoryFull => ActionRefusalKind::InventoryFull,
            LootRefusal::UniqueItemHeld => ActionRefusalKind::DuplicateItem,
            LootRefusal::RecipientItemNotFound => ActionRefusalKind::MissingResource,
            LootRefusal::StorageRefused => ActionRefusalKind::Other,
            LootRefusal::LootTagIneligible
            | LootRefusal::ItemUnavailable
            | LootRefusal::RollUnavailable
            | LootRefusal::NotMasterLooter
            | LootRefusal::RecipientUnavailable
            | LootRefusal::RecipientInventoryFull => ActionRefusalKind::CannotAct,
        };
        ActionRefusal::new(kind, refusal.as_tag())
    }
}

#[table(accessor = game_corpse_loot, public, index(accessor = by_corpse, btree(columns = [corpse_guid])))]
pub struct CorpseLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub corpse_guid: u64,
    pub slot: u8,
    pub item_entry: u32,
    pub count: u32,
    #[default(false)]
    pub quest_only: bool,
    // Nonzero reserves the row for one Character, including a Loot Roll winner with full bags.
    #[default(0u64)]
    pub reserved_for: u64,
    #[default(0u64)]
    pub designated_looter_guid: u64,
    // Method at the kill. A creature's current permissions are evaluated again on open and take.
    #[default(false)]
    pub master_only: bool,
    // A withheld row belongs to a live Loot Roll.
    #[default(false)]
    pub withheld: bool,
    #[default(0)]
    pub random_property_id: u32,
    // Ordinary rows recheck at view and take. Quest claims recheck at collection.
    #[default(0)]
    pub condition_id: u32,
    // Loot::FillPlayerDependentLoot and Group::MasterLoot only ever set this mark.
    #[default(false)]
    pub under_threshold: bool,
    // A Loot Roll gave the row to `reserved_for`, who has not taken it.
    #[default(false)]
    pub won: bool,
}

// Loot::FillNonQuestNonFFAConditionalLoot counts a conditional shared drop once,
// when a viewer first qualifies. This is chest-local history, never part
// of the CorpseLoot payload carried by opened items on character transfer.
#[table(accessor = game_counted_chest_loot)]
pub struct CountedChestLoot {
    #[primary_key]
    pub loot_id: u64,
}

crate::outside_table_catalog!(game_counted_chest_loot);

fn count_chest_conditions(ctx: &ReducerContext, source: u64, viewer: u64) {
    for row in ctx.db.game_corpse_loot().by_corpse().filter(source) {
        if !row.quest_only
            && row.condition_id != 0
            && row.reserved_for == 0
            && !row.chest_counted(ctx)
            && row.listed_for(ctx, viewer).is_some()
        {
            ctx.db
                .game_counted_chest_loot()
                .insert(CountedChestLoot { loot_id: row.id });
        }
    }
}

// A projection lives as long as its drop. Ordinary loot needs no extra lookup.
#[table(accessor = game_loot_quest_slots)]
pub struct QuestSlots {
    #[primary_key]
    pub loot_id: u64,
    // A later chest opener still skips the original ordinary slots, including looted ones.
    pub ordinary: u8,
    pub viewers: Vec<QuestSlot>,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct QuestSlot {
    pub viewer: u64,
    pub slot: u8,
}

#[table(accessor = game_creature_loot, public, index(accessor = by_creature, btree(columns = [creature_entry])))]
pub struct CreatureLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    #[default(false)]
    pub quest_only: bool,
    #[default(0)]
    pub min_count: u32,
    // Retired: the import writes 0 and false; `condition_id` carries a Game Event condition.
    #[default(0)]
    pub event_entry: u32,
    #[default(false)]
    pub event_reversed: bool,
    // vmangos chance 0 in a group: an equal part of what the group's explicit chances leave.
    #[default(false)]
    pub equal_chance: bool,
    // 0, or the `game_gossip_condition` row the row drops under.
    #[default(0)]
    pub condition_id: u32,
}

// vmangos ItemPrototype.h: each looter gets their own copy of such an item.
const ITEM_FLAG_PARTY_LOOT: u32 = 0x800;

use lyracore_shared::loot_roll::independent_drop as loot_drops;

pub(crate) fn group_pick(member_bp: &[u32], roll_0_9999: u32) -> Option<usize> {
    let mut cum = 0u32;
    for (i, &bp) in member_bp.iter().enumerate() {
        cum = cum.saturating_add(bp);
        if roll_0_9999 < cum {
            return Some(i);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LootRow {
    pub(crate) item_entry: u32,
    // Basis points; a nonzero group_id uses it as a weight within the group.
    pub(crate) chance_bp: u32,
    // Zero keeps the stack fixed at `count`, as rows stored before stack rolls do.
    pub(crate) min_count: u32,
    pub(crate) count: u32,
    // Zero is independent; nonzero selects a pool with at most one drop.
    pub(crate) group_id: u32,
    pub(crate) quest_only: bool,
    pub(crate) equal_chance: bool,
    pub(crate) condition_id: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LootDrop {
    pub item_entry: u32,
    pub count: u32,
    pub quest_only: bool,
    pub condition_id: u32,
}

impl LootRow {
    fn stack_range(self) -> (u32, u32) {
        let maximum = self.count.max(1);
        match self.min_count {
            0 => (maximum, maximum),
            minimum => (minimum.min(maximum), maximum),
        }
    }

    // vmangos LootItem draws urand(mincountOrRef, maxcount) as the row drops.
    fn drop(self, ctx: &ReducerContext, source_guid: u64) -> LootDrop {
        let (minimum, maximum) = self.stack_range();
        let count = if minimum == maximum {
            minimum
        } else {
            minimum + source_draw(ctx, source_guid) % (maximum - minimum + 1)
        };
        LootDrop {
            item_entry: self.item_entry,
            count,
            quest_only: self.quest_only,
            condition_id: self.condition_id,
        }
    }
}

// All sources retain the same eligibility and group semantics after import.
macro_rules! loot_rows {
    ($($source:ty),+ $(,)?) => {$(
        impl From<$source> for LootRow {
            fn from(row: $source) -> Self {
                Self {
                    item_entry: row.item_entry,
                    chance_bp: row.chance_bp,
                    min_count: row.min_count,
                    count: row.count,
                    group_id: row.group_id,
                    quest_only: row.quest_only,
                    equal_chance: row.equal_chance,
                    condition_id: row.condition_id,
                }
            }
        }
    )+};
}

loot_rows!(
    crate::mail_reward::MailLoot,
    crate::battleground::tables::BattlegroundLoot,
    CreatureLoot,
    GamePickpocketLoot,
    GameObjectLoot,
    GameItemLoot,
    GameDisenchantLoot,
    GameSkinningLoot,
    GameFishingLoot,
);

fn source_draw(ctx: &ReducerContext, source_guid: u64) -> u32 {
    crate::conformance_rolls::draw(
        ctx,
        crate::conformance_rolls::RollStream::Target(source_guid),
    )
}

/// Draws on `source_guid`'s stream each ungrouped row's chance, then each group's pick; a winner
/// draws its stack next. Only a grouped row's condition is asked at the roll, as vmangos
/// `LootGroup::Roll`; docs/schema.md#conditions.
pub(crate) fn roll_loot_rows(
    ctx: &ReducerContext,
    source_guid: u64,
    rows: impl IntoIterator<Item = LootRow>,
    conditions: &mut LootConditions,
) -> Vec<LootDrop> {
    let mut winners = Vec::new();
    let mut grouped: std::collections::BTreeMap<u32, Vec<(LootRow, bool)>> =
        std::collections::BTreeMap::new();
    for row in rows {
        if row.group_id == 0 {
            if loot_drops(row.chance_bp, source_draw(ctx, source_guid)) {
                winners.push(row.drop(ctx, source_guid));
            }
        } else {
            let allowed = conditions.at_roll(&row);
            grouped
                .entry(row.group_id)
                .or_default()
                .push((row, allowed));
        }
    }
    for members in grouped.into_values() {
        let roll = source_draw(ctx, source_guid) % 10000;
        if let Some(i) = group_pick(&group_weights(&members), roll) {
            winners.push(members[i].0.drop(ctx, source_guid));
        }
    }
    winners
}

/// Each `(member, allowed)` weight in basis points: its stored chance while every member is
/// allowed. Otherwise, as vmangos `LootGroup::Roll`, a refused member weighs nothing and the allowed
/// equal-chance members share equally what the group holds beyond its allowed explicit chances.
fn group_weights(members: &[(LootRow, bool)]) -> Vec<u32> {
    if members.iter().all(|&(_, allowed)| allowed) {
        return members.iter().map(|(row, _)| row.chance_bp).collect();
    }
    let total = members
        .iter()
        .fold(0u32, |sum, (row, _)| sum.saturating_add(row.chance_bp));
    let explicit = members
        .iter()
        .filter(|&&(row, allowed)| allowed && !row.equal_chance)
        .fold(0u32, |sum, (row, _)| sum.saturating_add(row.chance_bp));
    let equal = members
        .iter()
        .filter(|&&(row, allowed)| allowed && row.equal_chance)
        .count() as u32;
    let pool = total.saturating_sub(explicit);
    let mut remainder = pool.checked_rem(equal).unwrap_or(0);
    members
        .iter()
        .map(|&(row, allowed)| match (allowed, row.equal_chance) {
            (false, _) => 0,
            (true, false) => row.chance_bp,
            (true, true) => {
                let extra = u32::from(remainder > 0);
                remainder -= extra;
                pool / equal + extra
            }
        })
        .collect()
}

/// How a Loot Window lists a row to one viewer; vmangos `LootView::WriteLoot` slot types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LootRowListing {
    Take,
    RollOngoing,
    MasterGive,
}

fn group_loot_listing(
    withheld: bool,
    reserved_for: u64,
    master_only: bool,
    designated_looter_guid: u64,
    viewer_guid: u64,
) -> Option<LootRowListing> {
    if reserved_for != 0 && reserved_for != viewer_guid {
        return None;
    }
    if withheld {
        return Some(LootRowListing::RollOngoing);
    }
    if master_only {
        return Some(LootRowListing::MasterGive);
    }
    (reserved_for != 0 || designated_looter_guid == 0 || designated_looter_guid == viewer_guid)
        .then_some(LootRowListing::Take)
}

impl CorpseLoot {
    pub(crate) fn chest_counted(&self, ctx: &ReducerContext) -> bool {
        ctx.db
            .game_counted_chest_loot()
            .loot_id()
            .find(self.id)
            .is_some()
    }

    fn remove(&self, ctx: &ReducerContext) -> bool {
        if self.quest_only {
            ctx.db.game_loot_quest_slots().loot_id().delete(self.id);
        } else if self.condition_id != 0 && lyracore_shared::guid::is_gameobject(self.corpse_guid) {
            ctx.db.game_counted_chest_loot().loot_id().delete(self.id);
        }
        ctx.db.game_corpse_loot().id().delete(self.id)
    }

    // A successful inventory grant can run callbacks. Only the original row
    // can establish a claim, never cleanup or removal of a replacement roll.
    fn finish_claim(&self, ctx: &ReducerContext) {
        if self.remove(ctx) && lyracore_shared::guid::is_gameobject(self.corpse_guid) {
            crate::gameobject::record_chest_claim(ctx, self.corpse_guid);
        }
    }

    /// LootItemInSlot and WriteLoot use the same position in the viewer's saved quest list.
    pub(crate) fn window_slot(&self, ctx: &ReducerContext, viewer: u64) -> Option<u8> {
        if self.quest_only {
            if self.reserved_for != 0 && self.reserved_for != viewer {
                return None;
            }
            if let Some(slots) = ctx.db.game_loot_quest_slots().loot_id().find(self.id) {
                return slots
                    .viewers
                    .iter()
                    .find(|claim| claim.viewer == viewer)
                    .map(|claim| claim.slot);
            }
            // Rows filled before the projection existed retain their original slot.
            if !conditions::holds_for(ctx, self.corpse_guid, viewer, self.condition_id)
                || (self.reserved_for == 0
                    && !killer_needs_item(ctx, Some(viewer), self.item_entry))
            {
                return None;
            }
        }
        (usize::from(self.slot) < MAX_LOOT_ITEMS).then_some(self.slot)
    }

    /// The row as `viewer_guid`'s Loot Window lists it; `None` hides it.
    pub(crate) fn listed_for(
        &self,
        ctx: &ReducerContext,
        viewer_guid: u64,
    ) -> Option<(u8, LootRowListing)> {
        let slot = self.window_slot(ctx, viewer_guid)?;
        if self.quest_only {
            return (self.designated_looter_guid == 0
                || self.designated_looter_guid == viewer_guid)
                .then_some((slot, LootRowListing::Take));
        }
        if self.condition_id != 0
            && !conditions::holds_for(ctx, self.corpse_guid, viewer_guid, self.condition_id)
        {
            return None;
        }
        use crate::group::loot_method;
        let item = ctx.db.game_item_template().entry().find(self.item_entry)?;
        // Player::SendLoot chooses permissions at open. Recheck on take too, since
        // the leader can change methods while the window is open.
        let (master_only, designated) = if item.item_flags & ITEM_FLAG_PARTY_LOOT == 0
            && lyracore_shared::guid::is_creature(self.corpse_guid)
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(self.corpse_guid)
                .is_some_and(|source| source.dead && !source.skinned)
        {
            match rolls::current_group(ctx, viewer_guid) {
                None => (false, 0),
                Some(group) => match group.loot_method {
                    loot_method::FFA => (false, 0),
                    loot_method::MASTER => (!self.under_threshold, 0),
                    _ => (false, self.designated_looter_guid),
                },
            }
        } else {
            (self.master_only, self.designated_looter_guid)
        };
        let listing = group_loot_listing(
            self.withheld,
            self.reserved_for,
            master_only,
            designated,
            viewer_guid,
        )?;
        allows_quest_starter(ctx, viewer_guid, &item).then_some((slot, listing))
    }

    /// vmangos `LootItem::AllowedForPlayer` asks for the quest again at the take.
    pub(crate) fn takeable_by(&self, ctx: &ReducerContext, taker_guid: u64) -> bool {
        if self.quest_only {
            // LootItemInSlot resolves a saved quest claim independently of the
            // round-robin display filter. The handler then checks AllowedForPlayer.
            return self.window_slot(ctx, taker_guid).is_some()
                && conditions::holds_for(ctx, self.corpse_guid, taker_guid, self.condition_id)
                && killer_needs_item(ctx, Some(taker_guid), self.item_entry);
        }
        matches!(
            self.listed_for(ctx, taker_guid),
            Some((_, LootRowListing::Take))
        )
    }
}

// Loot::FillFFALoot shares the roll, not the right to take it. Keep at most
// MAX_LOOT_ITEMS originals outside the claim table. Only assigned copies can
// appear in a window, be taken, or count against chest depletion.
#[table(accessor = game_chest_personal_drops)]
pub struct ChestPersonalDrops {
    #[primary_key]
    pub source: u64,
    pub drops: Vec<CorpseLoot>,
}

// Loot::FillNotNormalLootFor retries a list only if it has never been
// populated. The opener ID belongs to one roll. Exhausting a populated list
// must not turn it back into a pending one, even after a disconnect.
#[table(accessor = game_chest_pending_lists)]
pub struct ChestPendingLists {
    #[primary_key]
    pub opener_id: u64,
    pub quest: bool,
    pub personal: bool,
}

crate::outside_table_catalog!(game_chest_personal_drops, game_chest_pending_lists);

fn personal_list_pending(ctx: &ReducerContext, source: u64, viewer: u64) -> bool {
    let Some(roll) = ctx.db.game_chest_personal_drops().source().find(source) else {
        return false;
    };
    let mut assigned = false;
    for mut row in roll.drops {
        row.reserved_for = viewer;
        if row.takeable_by(ctx, viewer) {
            ctx.db.game_corpse_loot().insert(row);
            assigned = true;
        }
    }
    !assigned
}

pub(crate) fn fill_chest_lists(
    ctx: &ReducerContext,
    source: u64,
    viewer: u64,
    opener_id: u64,
    first: bool,
) {
    count_chest_conditions(ctx, source, viewer);
    let pending = ctx.db.game_chest_pending_lists();
    let (quest, personal) = if first {
        (true, true)
    } else if let Some(previous) = pending.opener_id().find(opener_id) {
        (previous.quest, previous.personal)
    } else {
        // Includes pre-publish openers with unknown claim history.
        return;
    };
    let next = ChestPendingLists {
        opener_id,
        quest: quest && fill_chest_quest_slots(ctx, source, viewer),
        personal: personal && personal_list_pending(ctx, source, viewer),
    };
    if first {
        if next.quest || next.personal {
            pending.insert(next);
        }
    } else if !next.quest && !next.personal {
        pending.opener_id().delete(opener_id);
    } else if (next.quest, next.personal) != (quest, personal) {
        pending.opener_id().update(next);
    }
}

/// Returns whether a future visit can still populate an empty quest list.
pub(crate) fn fill_chest_quest_slots(ctx: &ReducerContext, source: u64, viewer: u64) -> bool {
    let loot = ctx.db.game_corpse_loot();
    let mut rows: Vec<_> = loot
        .by_corpse()
        .filter(source)
        .filter(|row| row.quest_only && row.reserved_for == 0)
        .collect();
    if rows.is_empty() {
        return false;
    }
    rows.sort_by_key(|row| row.slot);
    let mut listed = 0;
    let projections = ctx.db.game_loot_quest_slots();
    for row in rows {
        let Some(mut slots) = projections.loot_id().find(row.id) else {
            continue;
        };
        let slot = slots.ordinary + listed;
        if usize::from(slot) >= MAX_LOOT_ITEMS {
            break;
        }
        if conditions::holds_for(ctx, source, viewer, row.condition_id)
            && killer_needs_item(ctx, Some(viewer), row.item_entry)
        {
            let claim = QuestSlot { viewer, slot };
            listed += 1;
            if ctx
                .db
                .game_item_template()
                .entry()
                .find(row.item_entry)
                .is_some_and(|item| item.item_flags & ITEM_FLAG_PARTY_LOOT != 0)
            {
                // Keep the original candidate for subsequent openers.
                let copy = loot.insert(CorpseLoot {
                    id: 0,
                    reserved_for: viewer,
                    ..row
                });
                projections.insert(QuestSlots {
                    loot_id: copy.id,
                    ordinary: slots.ordinary,
                    viewers: vec![claim],
                });
            } else {
                slots.viewers.push(claim);
                projections.loot_id().update(slots);
            }
        }
    }
    listed == 0
}

// LootItem::AllowedForPlayer checks ordinary quest starters even after the loot was filled.
fn allows_quest_starter(ctx: &ReducerContext, viewer: u64, item: &crate::ItemTemplate) -> bool {
    const ITEM_EXTRA_IGNORE_QUEST_STATUS: u32 = 0x02;
    let quest = item.start_quest;
    quest == 0
        || item.extra_flags & ITEM_EXTRA_IGNORE_QUEST_STATUS != 0
        || crate::quest::character_quest_row(ctx, viewer, quest).is_none()
        || ctx
            .db
            .game_quest_template()
            .entry()
            .find(quest)
            .is_none_or(|q| q.repeatable)
        || killer_needs_item(ctx, Some(viewer), item.entry)
}

pub(crate) fn killer_needs_item(ctx: &ReducerContext, killer: Option<u64>, item: u32) -> bool {
    let Some(killer_guid) = killer else {
        return false;
    };
    let in_raid = std::cell::LazyCell::new(|| crate::group::in_raid(ctx, killer_guid));
    crate::quest::deliveries_for_item(ctx, killer_guid, item).any(|(quest, objective)| {
        let held = quest
            .counts
            .get(usize::from(objective.obj_index))
            .copied()
            .unwrap_or(0);
        needs_quest_item(
            *in_raid,
            crate::quest::quest_type_of(ctx, quest.quest_entry),
            crate::quest::quest_flags(ctx, quest.quest_entry),
            objective.required_count,
            held,
        )
    }) || needs_source_item(ctx, killer_guid, item, || *in_raid)
}

fn source_limit(unique: u32, required: u32, stack: u32) -> u32 {
    unique.max(if required == 0 { stack } else { required })
}

fn needs_source_item(
    ctx: &ReducerContext,
    owner: u64,
    item: u32,
    in_raid: impl Fn() -> bool,
) -> bool {
    use crate::quest::game_quest_source_requirement;
    let mut owned = None;
    ctx.db
        .game_quest_source_requirement()
        .by_item()
        .filter(item)
        .any(|req| {
            if !crate::quest::quest_is_incomplete(ctx, owner, req.quest_entry)
                || !lyracore_shared::quest::quest_progresses_for_raid(
                    in_raid(),
                    crate::quest::quest_type_of(ctx, req.quest_entry),
                    crate::quest::quest_flags(ctx, req.quest_entry),
                )
            {
                return false;
            }
            let Some(template) = ctx.db.game_item_template().entry().find(item) else {
                return false;
            };
            // Player::HasQuestForItem includes banked copies, unlike delivery counters.
            let held = owned.get_or_insert_with(|| {
                ctx.db
                    .game_item_instance()
                    .by_owner_guid()
                    .filter(owner)
                    .filter(|row| row.entry == item)
                    .map(|row| u64::from(row.stack_count))
                    .sum::<u64>()
            });
            *held
                < u64::from(source_limit(
                    template.max_count,
                    req.required_count,
                    template.max_stack,
                ))
        })
}

fn needs_quest_item(
    in_raid: bool,
    quest_type: u32,
    quest_flags: u32,
    required: u32,
    held: u32,
) -> bool {
    held < required.max(1)
        && lyracore_shared::quest::quest_progresses_for_raid(in_raid, quest_type, quest_flags)
}

// Purge pickpocket residue before death loot reuses the same guid and slot numbers.
pub(crate) fn purge_corpse_residue(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_loot_money().source_guid().delete(guid);
    clear_drops(ctx, guid);
    let eligible = ctx.db.game_corpse_loot_eligible();
    let stale_eligible: Vec<u64> = eligible.by_corpse().filter(&guid).map(|e| e.id).collect();
    for id in stale_eligible {
        eligible.id().delete(id);
    }
    ctx.db.game_corpse_kill_group().corpse_guid().delete(guid);
}

fn clear_drops(ctx: &ReducerContext, source: u64) {
    let loot = ctx.db.game_corpse_loot();
    let rows: Vec<_> = loot.by_corpse().filter(source).collect();
    for row in rows {
        if row.won {
            rolls::mail_to_winner(ctx, &row);
        }
        row.remove(ctx);
    }
}

/// Removes a Loot Source's loot. Open Loot Rolls resolve first, as at their deadline.
pub(crate) fn reap_corpse_loot_family(ctx: &ReducerContext, corpse_guid: u64) {
    rolls::close_open_rolls(ctx, corpse_guid);
    ctx.db.game_loot_money().source_guid().delete(corpse_guid);
    clear_drops(ctx, corpse_guid);
    let eligible = ctx.db.game_corpse_loot_eligible();
    let stale: Vec<u64> = eligible
        .by_corpse()
        .filter(&corpse_guid)
        .map(|e| e.id)
        .collect();
    let object = lyracore_shared::guid::is_gameobject(corpse_guid);
    if object {
        ctx.db
            .game_chest_personal_drops()
            .source()
            .delete(corpse_guid);
    }
    for id in stale {
        if object {
            ctx.db.game_chest_pending_lists().opener_id().delete(id);
        }
        eligible.id().delete(id);
    }
    ctx.db
        .game_corpse_kill_group()
        .corpse_guid()
        .delete(corpse_guid);
    clear_rolls(ctx, corpse_guid);
}

/// Ends the loot of every unit, because a restart takes the units, and mails each won Item. Any
/// other Loot Source keeps its loot. An Item under an open Loot Roll is free for all, because the
/// votes are gone.
pub(crate) fn settle_at_restart(ctx: &ReducerContext) {
    let loot = ctx.db.game_corpse_loot();
    let openers = ctx.db.game_corpse_loot_eligible();
    let purses = ctx.db.game_loot_money();
    let units: BTreeSet<u64> = loot
        .iter()
        .map(|row| row.corpse_guid)
        .chain(openers.iter().map(|row| row.corpse_guid))
        .chain(purses.iter().map(|row| row.source_guid))
        .filter(|&source| lyracore_shared::guid::is_unit(source))
        .collect();
    for unit in units {
        reap_corpse_loot_family(ctx, unit);
    }
    for mut row in loot.iter().filter(|row| row.withheld).collect::<Vec<_>>() {
        row.withheld = false;
        loot.id().update(row);
    }
}

fn clear_rolls(ctx: &ReducerContext, corpse_guid: u64) {
    let rolls = ctx.db.game_loot_roll();
    let votes = ctx.db.game_loot_roll_vote();
    let stale_rolls: Vec<u64> = rolls
        .by_corpse()
        .filter(&corpse_guid)
        .map(|r| r.id)
        .collect();
    for roll_id in stale_rolls {
        let stale_votes: Vec<u64> = votes.by_roll().filter(&roll_id).map(|v| v.id).collect();
        for id in stale_votes {
            votes.id().delete(id);
        }
        rolls.id().delete(roll_id);
    }
}

/// What a fill does with a quest-only drop that no looter in `looters` needs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnneededQuestDrop {
    Drop,
    KeepShared,
    // Keep quest and personal candidates for later viewers of this roll.
    Chest,
}

// Loot::AddItem keeps separate lists before checking which quest drops a player needs.
pub(crate) const MAX_LOOT_ITEMS: usize = 16;
const MAX_QUEST_ITEMS: usize = 32;

fn loot_candidates(winners: Vec<LootDrop>) -> (Vec<LootDrop>, Vec<LootDrop>) {
    let (mut quests, mut ordinary): (Vec<_>, Vec<_>) =
        winners.into_iter().partition(|drop| drop.quest_only);
    ordinary.truncate(MAX_LOOT_ITEMS);
    quests.truncate(MAX_QUEST_ITEMS);
    (ordinary, quests)
}

// LootView numbers ordinary drops before filtering per-viewer claims.
// Even an invisible party drop occupies its index in Loot::items.
fn numbered_loot(winners: Vec<LootDrop>) -> (u8, impl Iterator<Item = (u8, LootDrop)>) {
    let (ordinary, quests) = loot_candidates(winners);
    (
        ordinary.len() as u8,
        (0u8..).zip(ordinary.into_iter().chain(quests)),
    )
}

/// One slot per drop. Party members have independent claims on the same slot, so even a
/// full raid can claim every party drop without exhausting the one-byte slot number.
pub(crate) fn insert_corpse_rows(
    ctx: &ReducerContext,
    corpse_guid: u64,
    winners: Vec<LootDrop>,
    looters: &[u64],
    unneeded: UnneededQuestDrop,
    conditions: &mut LootConditions,
) -> bool {
    let (ordinary_count, drops) = numbered_loot(winners);
    let mut personal = Vec::new();
    let mut next_slot = vec![ordinary_count; looters.len()];
    let mut inserted = false;
    for (slot, winner) in drops {
        let item_entry = winner.item_entry;
        let copies = reservations(ctx, winner, looters, unneeded, conditions, &mut next_slot);
        if copies.is_empty() {
            continue;
        }
        let random_property_id = match crate::items::select_loot_property(ctx, item_entry) {
            Ok(id) => id,
            Err(reason) => {
                spacetimedb::log::error!("loot item {item_entry}: {reason}");
                // A discarded candidate must not leave a hole in a viewer's quest list.
                for claim in copies.iter().flat_map(|(_, claims)| claims) {
                    if let Some(index) = looters.iter().position(|&guid| guid == claim.viewer) {
                        next_slot[index] = claim.slot;
                    }
                }
                continue;
            }
        };
        for (reserved_for, claims) in copies {
            let row = CorpseLoot {
                id: 0,
                corpse_guid,
                slot,
                item_entry,
                count: winner.count,
                quest_only: winner.quest_only,
                reserved_for,
                designated_looter_guid: 0,
                master_only: false,
                under_threshold: false,
                withheld: false,
                random_property_id,
                condition_id: winner.condition_id,
                won: false,
            };
            crate::native::query::discovery::mark(ctx, item_entry);
            if unneeded == UnneededQuestDrop::Chest
                && !winner.quest_only
                && ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(item_entry)
                    .is_some_and(|item| item.item_flags & ITEM_FLAG_PARTY_LOOT != 0)
            {
                personal.push(row);
                continue;
            }
            let row = ctx.db.game_corpse_loot().insert(row);
            if winner.quest_only {
                ctx.db.game_loot_quest_slots().insert(QuestSlots {
                    loot_id: row.id,
                    ordinary: ordinary_count,
                    viewers: claims,
                });
            }
        }
        inserted = true;
    }
    if !personal.is_empty() {
        ctx.db
            .game_chest_personal_drops()
            .insert(ChestPersonalDrops {
                source: corpse_guid,
                drops: personal,
            });
    }
    inserted
}

fn claim_viewers(
    quest: bool,
    personal: bool,
    snapshot: impl FnOnce() -> conditions::Viewers,
) -> Option<conditions::Viewers> {
    (quest || personal).then(snapshot)
}

// Loot::FillFFALoot gives each eligible looter a claim, even without a quest.
// Loot::FillQuestLoot spends only that looter's remaining slots on needed quest items.
fn reservations(
    ctx: &ReducerContext,
    winner: LootDrop,
    looters: &[u64],
    unneeded: UnneededQuestDrop,
    conditions: &mut LootConditions,
    next_slot: &mut [u8],
) -> Vec<(u64, Vec<QuestSlot>)> {
    if looters.is_empty() {
        return if !winner.quest_only || unneeded != UnneededQuestDrop::Drop {
            vec![(0, Vec::new())]
        } else {
            Vec::new()
        };
    }
    let Some(item) = ctx.db.game_item_template().entry().find(winner.item_entry) else {
        return Vec::new();
    };
    let personal = item.item_flags & ITEM_FLAG_PARTY_LOOT != 0;
    // Keep a shared drop even when nobody qualifies yet. Only personal and quest
    // claims need a snapshot of the eligible looters at fill.
    let viewers = match claim_viewers(winner.quest_only, personal, || {
        conditions.viewers(winner.condition_id)
    }) {
        None => return vec![(0, Vec::new())],
        Some(conditions::Viewers::Nobody) => return Vec::new(),
        Some(viewers) => viewers,
    };
    let mut copies = Vec::new();
    let mut shared = Vec::new();
    for (&viewer, slot) in looters.iter().zip(next_slot) {
        if matches!(&viewers, conditions::Viewers::Only(only) if !only.contains(&viewer)) {
            continue;
        }
        if winner.quest_only {
            if usize::from(*slot) >= MAX_LOOT_ITEMS
                || !killer_needs_item(ctx, Some(viewer), winner.item_entry)
            {
                continue;
            }
            let claim = QuestSlot {
                viewer,
                slot: *slot,
            };
            *slot += 1;
            if personal || looters.len() == 1 {
                copies.push((viewer, vec![claim]));
            } else {
                shared.push(claim);
            }
        } else if allows_quest_starter(ctx, viewer, &item) {
            copies.push((viewer, Vec::new()));
        }
    }
    if !shared.is_empty() {
        copies.push((0, shared));
    }
    copies
}

fn creature_loot_rows(
    ctx: &ReducerContext,
    creature_entry: u32,
) -> impl Iterator<Item = LootRow> + '_ {
    let mut rows: Vec<_> = ctx
        .db
        .game_creature_loot()
        .by_creature()
        .filter(creature_entry)
        .collect();
    rows.sort_unstable_by_key(|row| row.id);
    rows.into_iter().map(LootRow::from)
}

/// Fills `creature`'s corpse with its body loot: what it rolled as it took its equipment, if it
/// wields its loot, else a roll now.
pub(crate) fn roll_creature_loot(
    ctx: &ReducerContext,
    creature: &mut WorldEntity,
    looters: &[u64],
) -> bool {
    let corpse_guid = creature.guid;
    let mut conditions = LootConditions::for_body(ctx, corpse_guid, looters);
    let winners =
        if let Some(row) = wielded::take_wielded_loot(ctx, creature).filter(|row| !row.empty()) {
            creature.money = row.money;
            row.drops
        } else {
            creature.money = wielded::body_money(ctx, creature.entry);
            roll_loot_rows(
                ctx,
                corpse_guid,
                creature_loot_rows(ctx, creature.entry),
                &mut conditions,
            )
        };
    insert_corpse_rows(
        ctx,
        corpse_guid,
        winners,
        looters,
        UnneededQuestDrop::Drop,
        &mut conditions,
    )
}

// The importer resolves PickpocketLootId to creature_entry before storage.
#[table(accessor = game_pickpocket_loot, public, index(accessor = by_creature, btree(columns = [creature_entry])))]
pub struct GamePickpocketLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    #[default(0)]
    pub min_count: u32,
    // As on `CreatureLoot`.
    #[default(0)]
    pub condition_id: u32,
    #[default(false)]
    pub equal_chance: bool,
}

#[table(accessor = game_gameobject_loot, public, index(accessor = by_loot, btree(columns = [loot_id])))]
pub struct GameObjectLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub loot_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    #[default(0)]
    pub min_count: u32,
    // As on `CreatureLoot`.
    #[default(0)]
    pub condition_id: u32,
    #[default(false)]
    pub equal_chance: bool,
}

#[table(accessor = game_item_disenchant, public)]
pub struct GameItemDisenchant {
    #[primary_key]
    pub entry: u32,
    pub disenchant_id: u32,
}

#[table(accessor = game_disenchant_loot, public, index(accessor = by_disenchant, btree(columns = [disenchant_id])))]
pub struct GameDisenchantLoot {
    #[primary_key]
    pub id: u64,
    pub disenchant_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    pub min_count: u32,
    pub condition_id: u32,
    pub equal_chance: bool,
}

// vmangos item_loot_template: what opening a lootable item of `lootable_entry` can give.
#[table(accessor = game_item_loot, public, index(accessor = by_lootable, btree(columns = [lootable_entry])))]
pub struct GameItemLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub lootable_entry: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    #[default(0)]
    pub min_count: u32,
    // As on `CreatureLoot`.
    #[default(0)]
    pub condition_id: u32,
    #[default(false)]
    pub equal_chance: bool,
}

/// A Loot Source's remaining copper. An item's row marks its loot as rolled.
#[table(accessor = game_loot_money, index(accessor = by_owner, btree(columns = [owner_guid])))]
pub struct LootMoney {
    #[primary_key]
    pub source_guid: u64,
    // Only held items travel with the Character. World sources use zero.
    pub owner_guid: u64,
    pub money: u32,
    #[default(false)]
    pub disenchant: bool,
}

crate::outside_table_catalog!(game_loot_money);

crate::character_owned!(delete, fn sweep_delete_game_loot_money(ctx, character_guid) {
    let purses: Vec<u64> = ctx
        .db
        .game_loot_money()
        .by_owner()
        .filter(&character_guid)
        .map(|purse| purse.source_guid)
        .collect();
    for item_guid in purses {
        forget_item_loot(ctx, item_guid);
    }
});
// An opened item keeps its money across a Transfer, so the destination does not roll it again.
crate::character_owned!(transfer, fn sweep_transfer_game_loot_money(ctx, character_guid, io) {
    table = game_loot_money,
    by = by_owner,
    keep_key,
});

#[table(accessor = game_skinning_loot, public, index(accessor = by_skin, btree(columns = [skin_loot_id])))]
pub struct GameSkinningLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub skin_loot_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    #[default(0)]
    pub min_count: u32,
    // As on `CreatureLoot`.
    #[default(0)]
    pub condition_id: u32,
    #[default(false)]
    pub quest_only: bool,
    #[default(false)]
    pub equal_chance: bool,
}

#[table(accessor = game_fishing_loot, public, index(accessor = by_zone, btree(columns = [zone_id])))]
pub struct GameFishingLoot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub zone_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    #[default(0)]
    pub min_count: u32,
    // As on `CreatureLoot`.
    #[default(0)]
    pub event_entry: u32,
    #[default(false)]
    pub event_reversed: bool,
    #[default(false)]
    pub equal_chance: bool,
    // As on `CreatureLoot`.
    #[default(0)]
    pub condition_id: u32,
    #[default(false)]
    pub quest_only: bool,
}

fn pocket_copper(creature: u32, rogue: u32, mut draw: impl FnMut() -> u32) -> u32 {
    let a = draw() % (creature / 2 + 1);
    let b = draw() % (rogue / 2 + 1);
    (a + b).saturating_mul(10)
}

fn within_loot_distance(
    ctx: &ReducerContext,
    looter: &WorldEntity,
    target: &WorldEntity,
    distance_sq: f32,
) -> bool {
    use crate::combat::reach::{combat_reach, standing_reach_yd};
    let max = standing_reach_yd(combat_reach(ctx, looter), combat_reach(ctx, target));
    distance_sq < max * max
}

pub(crate) fn pick_pocket(ctx: &ReducerContext, guid: u64, source: u64) {
    let entities = ctx.db.game_world_entity();
    let (Some(rogue), Some(mut target)) =
        (entities.guid().find(guid), entities.guid().find(source))
    else {
        return;
    };
    if !rogue.is_player()
        || rogue.dead
        || target.is_player()
        || target.dead
        || (rogue.map_id, rogue.instance_id) != (target.map_id, target.instance_id)
        || crate::faction::is_friendly(ctx, rogue.faction_template, target.faction_template)
    {
        return;
    }
    let a = crate::world::position(ctx, &rogue);
    let b = crate::world::position(ctx, &target);
    let distance_sq = (a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2);
    if !within_loot_distance(ctx, &rogue, &target, distance_sq) {
        crate::native::loot::pocket_out_of_range(ctx, guid, source);
        return;
    }
    let first = !target.pickpocketed;
    let reopen = !first
        && corpse_eligible_recipients(ctx, source).contains(&guid)
        && !corpse_is_looted(ctx, source, purse(ctx, source));
    if !reopen {
        if first {
            forget_wielded_loot(ctx, source);
        } else {
            crate::native::loot::close_source(ctx, source);
            clear_drops(ctx, source);
        }
        let rows = ctx
            .db
            .game_pickpocket_loot()
            .by_creature()
            .filter(target.entry)
            .map(LootRow::from);
        let mut conditions = LootConditions::new(ctx, conditions::source_of(source), &[guid]);
        let mut winners = roll_loot_rows(ctx, source, rows, &mut conditions);
        // Player::SendLoot refills an empty or another Rogue's pocket with quest items only.
        let money = if first {
            target.pickpocketed = true;
            let level = target.level;
            target.update(ctx);
            pocket_copper(level, rogue.level, || source_draw(ctx, source))
        } else {
            winners.retain(|row| row.quest_only);
            0
        };
        stock_purse(ctx, source, 0, (money, money));
        tag::record_corpse_eligibility(ctx, source, &[guid]);
        insert_corpse_rows(
            ctx,
            source,
            winners,
            &[guid],
            UnneededQuestDrop::Drop,
            &mut conditions,
        );
    }
    crate::native::loot::show_private_window(ctx, guid, source);
}

pub(crate) fn corpse_is_looted(ctx: &ReducerContext, corpse_guid: u64, money: u32) -> bool {
    money == 0
        && ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(&corpse_guid)
            .next()
            .is_none()
}

pub(crate) fn refused(refusal: LootRefusal, detail: &str) -> String {
    refuse(refusal, detail).as_tag().to_string()
}

pub(crate) fn refuse(refusal: LootRefusal, detail: &str) -> LootRefusal {
    spacetimedb::log::info!("loot refused {}: {detail}", refusal.as_tag());
    refusal
}

pub(crate) enum LootSource {
    Corpse(Box<WorldEntity>),
    Pocket(Box<WorldEntity>),
    Bones,
    GameObject,
    Item,
}

/// A live looter within reach of a GameObject, of a corpse it holds Loot Tag access to, or holding
/// an opened item.
pub(crate) fn reach(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
) -> Result<(WorldEntity, LootSource), LootRefusal> {
    reach_through(ctx, looter_guid, source_guid, corpse_access)
}

fn reach_through(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
    corpse_gate: fn(&ReducerContext, u64, u64) -> Result<(), LootRefusal>,
) -> Result<(WorldEntity, LootSource), LootRefusal> {
    let entities = ctx.db.game_world_entity();
    let looter = entities
        .guid()
        .find(looter_guid)
        .ok_or_else(|| refuse(LootRefusal::LooterUnavailable, "looter not in world"))?;
    if looter.dead {
        return Err(refuse(
            LootRefusal::LooterDead,
            "dead Characters cannot loot",
        ));
    }
    if lyracore_shared::guid::is_item(source_guid) {
        let held = ctx
            .db
            .game_item_instance()
            .guid()
            .find(source_guid)
            .is_some_and(|item| item.owner_guid == looter_guid);
        if !held || !has_generated_loot(ctx, source_guid) {
            return Err(refuse(LootRefusal::NoLootSource, "no opened item held"));
        }
        return Ok((looter, LootSource::Item));
    }
    let (partition, at, source) = if let Some(corpse) = entities.guid().find(source_guid) {
        let at = crate::world::position(ctx, &corpse);
        let partition = (corpse.map_id, corpse.instance_id);
        let source = if !corpse.is_player() && corpse.dead {
            LootSource::Corpse(Box::new(corpse))
        } else if !corpse.is_player()
            && corpse.pickpocketed
            && looter.class() == 4
            && corpse_eligible_recipients(ctx, source_guid).contains(&looter_guid)
        {
            LootSource::Pocket(Box::new(corpse))
        } else {
            return Err(refuse(
                LootRefusal::NoLootSource,
                "no accessible creature loot",
            ));
        };
        (partition, [at.x, at.y, at.z], source)
    } else if let Some(bones) = ctx
        .db
        .game_corpse()
        .guid()
        .find(source_guid)
        .filter(|body| body.is_bones && body.insignia)
    {
        (
            (bones.map_id, bones.instance_id),
            [bones.x, bones.y, bones.z],
            LootSource::Bones,
        )
    } else if let Some(go) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(source_guid)
        .filter(|go| !go.despawned)
    {
        (
            (go.map_id, go.instance_id),
            [go.x, go.y, go.z],
            LootSource::GameObject,
        )
    } else {
        return Err(refuse(LootRefusal::NoLootSource, "no such Loot Source"));
    };
    if partition != (looter.map_id, looter.instance_id) {
        return Err(refuse(
            LootRefusal::OutOfRange,
            "Loot Source is on another map or instance",
        ));
    }
    let looter_at = crate::world::position(ctx, &looter);
    let [dx, dy, dz] = [
        at[0] - looter_at.x,
        at[1] - looter_at.y,
        at[2] - looter_at.z,
    ];
    let distance_sq = dx * dx + dy * dy + dz * dz;
    // vmangos reaches a corpse inside `Player::GetMaxLootDistance`, in 3D.
    let in_reach = match &source {
        LootSource::Corpse(corpse) | LootSource::Pocket(corpse) => {
            within_loot_distance(ctx, &looter, corpse, distance_sq)
        }
        LootSource::GameObject => {
            distance_sq <= crate::npc_interaction::INTERACTION_RANGE_SQ
                || crate::gameobject::fishing::remote_loot(ctx, looter_guid, source_guid)
        }
        LootSource::Item | LootSource::Bones => {
            distance_sq <= crate::npc_interaction::INTERACTION_RANGE_SQ
        }
    };
    if !in_reach {
        return Err(refuse(
            LootRefusal::OutOfRange,
            "Loot Source is out of reach",
        ));
    }
    if let LootSource::Corpse(_) = source {
        corpse_gate(ctx, looter_guid, source_guid).map_err(|refusal| {
            refuse(
                refusal,
                &format!("actor_guid={looter_guid} corpse_guid={source_guid}"),
            )
        })?;
    }
    Ok((looter, source))
}

pub(crate) fn reach_corpse(
    ctx: &ReducerContext,
    looter_guid: u64,
    corpse_guid: u64,
) -> Result<(WorldEntity, WorldEntity), LootRefusal> {
    corpse_reached(reach(ctx, looter_guid, corpse_guid)?)
}

// Creature::IsSkinnableBy checks the current tap until the five-second timer expires.
pub(crate) fn reach_corpse_to_skin(
    ctx: &ReducerContext,
    skinner_guid: u64,
    corpse_guid: u64,
) -> Result<(WorldEntity, WorldEntity), LootRefusal> {
    corpse_reached(reach_through(
        ctx,
        skinner_guid,
        corpse_guid,
        tag::skin_access,
    )?)
}

fn corpse_reached(
    reached: (WorldEntity, LootSource),
) -> Result<(WorldEntity, WorldEntity), LootRefusal> {
    match reached {
        (looter, LootSource::Corpse(corpse)) => Ok((looter, *corpse)),
        (
            _,
            LootSource::GameObject | LootSource::Item | LootSource::Bones | LootSource::Pocket(_),
        ) => Err(refuse(
            LootRefusal::NoLootSource,
            "Loot Source is not a creature corpse",
        )),
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn request_open_creature_corpse(
    ctx: &ReducerContext,
    actor_guid: u64,
    corpse_guid: u64,
) -> Result<(), ActionRefusal> {
    Ok(open_creature_corpse(ctx, actor_guid, corpse_guid)?)
}

pub(crate) fn open_creature_corpse(
    ctx: &ReducerContext,
    actor_guid: u64,
    corpse_guid: u64,
) -> Result<(), LootRefusal> {
    reach_corpse(ctx, actor_guid, corpse_guid)?;
    if let Some(group) = rolls::current_group(ctx, actor_guid)
        .filter(|group| group.loot_method == crate::group::loot_method::MASTER)
    {
        let loot = ctx.db.game_corpse_loot();
        for mut row in loot.by_corpse().filter(corpse_guid) {
            if !row.quest_only
                && !row.under_threshold
                && ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(row.item_entry)
                    .is_some_and(|item| item.quality < group.loot_threshold)
            {
                row.under_threshold = true;
                loot.id().update(row);
            }
        }
    }
    Ok(())
}

pub(crate) fn apply_loot_money(
    ctx: &ReducerContext,
    looter_guid: u64,
    target_guid: u64,
) -> Result<(), String> {
    Ok(claim_money(ctx, looter_guid, target_guid)?)
}

pub(crate) fn claim_money(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
) -> Result<(), LootRefusal> {
    let _recipients = crate::native::hold_recipients();
    let _reads = crate::pass::hold_reads();
    let (looter, source) = reach(ctx, looter_guid, source_guid)?;
    let (amount, recipients) = match source {
        LootSource::Corpse(corpse) => {
            let mut corpse = *corpse;
            if corpse.money == 0 {
                return Err(refuse(LootRefusal::NothingToLoot, "corpse purse is empty"));
            }
            let amount = std::mem::take(&mut corpse.money);
            corpse.update(ctx);
            (amount, nearby_group_members(ctx, &looter))
        }
        LootSource::GameObject | LootSource::Bones => (
            take_purse(ctx, source_guid)?,
            nearby_group_members(ctx, &looter),
        ),
        LootSource::Item | LootSource::Pocket(_) => (take_purse(ctx, source_guid)?, Vec::new()),
    };
    if lyracore_shared::guid::is_gameobject(source_guid) {
        crate::gameobject::record_chest_claim(ctx, source_guid);
    }
    // HandleLootMoneyOpcode clears every open window before sending any share.
    crate::native::loot::clear_money(ctx, source_guid);
    pay_money(ctx, looter, amount, &recipients);
    refresh_lootable(ctx, source_guid);
    Ok(())
}

// Player::LootMoney applies the recipient's restriction after division. Group notifications
// still carry the original quotient, even when the purse receives less.
pub(crate) fn credited_money(purse: u32, share: u32, flags: u32) -> u32 {
    use lyracore_shared::constants::player_flags;
    let payment = if flags & player_flags::PARTIAL_PLAY_TIME != 0 {
        share / 2
    } else {
        share
    };
    if flags & player_flags::NO_PLAY_TIME != 0 || payment == 0 {
        return purse;
    }
    crate::items::credit_money(purse, payment)
}

fn pay_money(ctx: &ReducerContext, mut looter: WorldEntity, amount: u32, recipients: &[u64]) {
    let looter_guid = looter.guid;
    let shares = split_money(amount, recipients, looter_guid);
    let entities = ctx.db.game_world_entity();
    // Credit the looter in this local copy to avoid overwriting a separately updated purse.
    for &(recipient_guid, share) in &shares {
        if recipient_guid == looter_guid {
            looter.money = credited_money(looter.money, share, looter.player_flags);
        } else if let Some(mut member) = entities.guid().find(recipient_guid) {
            member.money = credited_money(member.money, share, member.player_flags);
            member.update(ctx);
        }
    }
    looter.update(ctx);

    // vmangos HandleLootMoneyOpcode notifies every member of a looter's Group, of a share of 0 too.
    if money_is_grouped(recipients) {
        for &(recipient_guid, share) in &shares {
            crate::group::push_event(
                ctx,
                recipient_guid,
                roll_event_kind::MONEY_SHARE,
                0,
                lyracore_shared::loot_roll::encode_money_share(share),
            );
        }
    }
}

// vmangos HandleLootMoneyOpcode shares a corpse's or chest's money with the Group members that
// WorldObject::IsWithinLootXPDist accepts.
fn nearby_group_members(ctx: &ReducerContext, looter: &WorldEntity) -> Vec<u64> {
    let Some(member) = crate::group::active_group_of(ctx, looter.guid) else {
        return Vec::new();
    };
    let entities = ctx.db.game_world_entity();
    let looter_at = crate::world::position(ctx, looter);
    let radius = crate::creatures::presentation::model_extents(ctx, looter).bounding_radius;
    crate::group::members_of(ctx, member.group_id)
        .into_iter()
        .filter(|member| {
            entities
                .guid()
                .find(member.character_guid)
                .is_some_and(|e| {
                    shares_loot_money(
                        looter,
                        &looter_at,
                        &e,
                        &crate::world::position(ctx, &e),
                        radius
                            + crate::creatures::presentation::model_extents(ctx, &e)
                                .bounding_radius,
                    )
                })
        })
        .map(|member| member.character_guid)
        .collect()
}

const CORPSE_BOUNDING_RADIUS: f32 = 0.389;

// The looter's map instance: any distance on a raid map, elsewhere 74 yards in 2D beyond both
// players' bounding radii.
fn shares_loot_money(
    looter: &WorldEntity,
    looter_at: &crate::world::Position,
    member: &WorldEntity,
    member_at: &crate::world::Position,
    radii: f32,
) -> bool {
    if (member.map_id, member.instance_id) != (looter.map_id, looter.instance_id) {
        return false;
    }
    reaches_loot_reward(
        raid_map(looter.map_id),
        false,
        radii,
        looter_at.dist_2d_sq(member_at),
    )
}

/// vmangos `WorldObject::IsWithinLootXPDist` to one corpse, which it reads once for every member.
pub(crate) struct LootRewardReach {
    map_id: u32,
    instance_id: u64,
    instance_wide: bool,
    world_boss: bool,
    corpse_radius: f32,
    corpse_xy: (f32, f32),
}

impl LootRewardReach {
    pub(crate) fn of_gameobject(object: &crate::gameobject::GameObject) -> Self {
        Self {
            map_id: object.map_id,
            instance_id: object.instance_id,
            instance_wide: raid_map(object.map_id),
            world_boss: false,
            // GameObject::GetObjectBoundingRadius returns DEFAULT_WORLD_OBJECT_SIZE.
            corpse_radius: 0.389,
            corpse_xy: (object.x, object.y),
        }
    }

    pub(crate) fn of_corpse(ctx: &ReducerContext, corpse: &WorldEntity) -> Self {
        let at = crate::world::position(ctx, corpse);
        Self::of_creature_at(ctx, corpse, corpse.map_id, corpse.instance_id, at.x, at.y)
    }

    fn of_creature_at(
        ctx: &ReducerContext,
        creature: &WorldEntity,
        map_id: u32,
        instance_id: u64,
        x: f32,
        y: f32,
    ) -> Self {
        const CREATURE_ELITE_WORLDBOSS: u8 = 3;
        let raid = raid_map(map_id);
        let template = if raid || creature.is_player() {
            None
        } else {
            ctx.db.game_creature_template().entry().find(creature.entry)
        };
        let instance_wide = raid
            || template
                .as_ref()
                .is_some_and(|t| corpse_reaches_instance(map_id, t.traits));
        let corpse_radius = if instance_wide {
            0.0
        } else {
            crate::creatures::presentation::model_extents(ctx, creature).bounding_radius
        };
        Self {
            map_id,
            instance_id,
            instance_wide,
            world_boss: template.is_some_and(|t| t.rank == CREATURE_ELITE_WORLDBOSS),
            corpse_radius,
            corpse_xy: (x, y),
        }
    }

    pub(crate) fn includes(&self, ctx: &ReducerContext, member: &WorldEntity) -> bool {
        self.includes_at(
            (member.map_id, member.instance_id),
            crate::creatures::presentation::model_extents(ctx, member).bounding_radius,
            &crate::world::position(ctx, member),
        )
    }

    fn includes_remote_corpse(&self, ctx: &ReducerContext, guid: u64) -> bool {
        crate::native::realm_party::remote_reward_corpse(ctx, guid).is_some_and(|corpse| {
            self.includes_body((corpse.map, corpse.instance), corpse.x, corpse.y)
        })
    }

    fn includes_body(&self, partition: (u32, u64), x: f32, y: f32) -> bool {
        self.includes_at(
            partition,
            CORPSE_BOUNDING_RADIUS,
            &crate::world::Position {
                x,
                y,
                z: 0.0,
                orientation: 0.0,
            },
        )
    }

    pub(crate) fn includes_corpse_of(&self, ctx: &ReducerContext, character_guid: u64) -> bool {
        ctx.db
            .game_corpse()
            .guid()
            .find(crate::corpse::corpse_guid_for(character_guid))
            .filter(|corpse| !corpse.is_bones)
            .is_some_and(|corpse| {
                self.includes_body((corpse.map_id, corpse.instance_id), corpse.x, corpse.y)
            })
    }

    fn includes_at(&self, partition: (u32, u64), radius: f32, at: &crate::world::Position) -> bool {
        partition == (self.map_id, self.instance_id)
            && (self.instance_wide
                || reaches_loot_reward(
                    false,
                    self.world_boss,
                    radius + self.corpse_radius,
                    (at.x - self.corpse_xy.0).powi(2) + (at.y - self.corpse_xy.1).powi(2),
                ))
    }
}

// Any distance on a raid map, elsewhere 74 yards in 2D beyond both bounding radii, 150 more for a
// world boss.
fn reaches_loot_reward(raid_map: bool, world_boss: bool, radii: f32, distance_sq_2d: f32) -> bool {
    const WORLD_BOSS_EXTRA_REACH: f32 = 150.0;
    let extra = if world_boss {
        WORLD_BOSS_EXTRA_REACH
    } else {
        0.0
    };
    let reach = crate::group::GROUP_XP_RANGE + extra + radii;
    raid_map || distance_sq_2d < reach * reach
}

fn corpse_reaches_instance(map_id: u32, traits: u32) -> bool {
    traits & lyracore_shared::constants::creature_traits::CORPSE_RAID != 0
        && lyracore_shared::instance::has_instance_population(map_id)
}

fn raid_map(map_id: u32) -> bool {
    crate::instance::is_dungeon_map(map_id) && !crate::instance::is_non_raid_dungeon_map(map_id)
}

pub(crate) fn purse(ctx: &ReducerContext, source_guid: u64) -> u32 {
    ctx.db
        .game_loot_money()
        .source_guid()
        .find(source_guid)
        .map_or(0, |purse| purse.money)
}

fn take_purse(ctx: &ReducerContext, source_guid: u64) -> Result<u32, LootRefusal> {
    let purses = ctx.db.game_loot_money();
    let mut purse = purses
        .source_guid()
        .find(source_guid)
        .filter(|purse| purse.money != 0)
        .ok_or_else(|| refuse(LootRefusal::NothingToLoot, "Loot Source purse is empty"))?;
    let amount = std::mem::take(&mut purse.money);
    purses.source_guid().update(purse);
    Ok(amount)
}

// Player::SendLoot, HIGHGUID_CORPSE, at the default money drop rate.
fn insignia_copper(level: u32, roll: u32) -> u32 {
    (roll as f32 * 0.016 * (level as f32 / 5.76).powf(2.5)) as u32
}

pub(crate) fn stock_insignia(ctx: &ReducerContext, source: u64, level: u32, loot_id: u32) {
    use crate::battleground::tables::game_battleground_loot;
    let copper = insignia_copper(level, 50 + source_draw(ctx, source) % 101);
    stock_purse(ctx, source, 0, (copper, copper));
    if loot_id != 0 {
        let rows = ctx
            .db
            .game_battleground_loot()
            .by_loot()
            .filter(loot_id)
            .map(LootRow::from);
        // Everyone can loot the bones. Check quest eligibility when a viewer opens them.
        let mut conditions = LootConditions::new(ctx, None, &[]);
        let winners = roll_loot_rows(ctx, source, rows, &mut conditions);
        insert_corpse_rows(
            ctx,
            source,
            winners,
            &[],
            UnneededQuestDrop::KeepShared,
            &mut conditions,
        );
    }
}

/// Rolls a Loot Source's money and replaces whatever purse it held.
pub(crate) fn stock_purse(
    ctx: &ReducerContext,
    source_guid: u64,
    owner_guid: u64,
    (minimum, maximum): (u32, u32),
) {
    let money = money_in_range(minimum, maximum, || source_draw(ctx, source_guid));
    let purses = ctx.db.game_loot_money();
    purses.source_guid().delete(source_guid);
    purses.insert(LootMoney {
        source_guid,
        owner_guid,
        money,
        disenchant: false,
    });
}

// vmangos Loot::GenerateMoneyLoot at a drop rate of 1; a wide range rolls in steps of 256 copper.
fn money_in_range(minimum: u32, maximum: u32, draw: impl FnOnce() -> u32) -> u32 {
    if maximum == 0 {
        0
    } else if maximum <= minimum {
        maximum
    } else if maximum - minimum < 32_700 {
        minimum + draw() % (maximum - minimum + 1)
    } else {
        let (low, high) = (minimum >> 8, maximum >> 8);
        (low + draw() % (high - low + 1)) << 8
    }
}

// vmangos HandleLootMoneyOpcode pays each member the quotient; what does not divide is not paid.
pub(crate) fn split_money(total: u32, recipients: &[u64], looter_guid: u64) -> Vec<(u64, u32)> {
    if recipients.is_empty() {
        return vec![(looter_guid, total)];
    }
    let share = total / recipients.len() as u32;
    recipients.iter().map(|&guid| (guid, share)).collect()
}

/// A looter with a Group shares with at least itself; one without, or an Item source, passes none.
pub(crate) fn money_is_grouped(recipients: &[u64]) -> bool {
    !recipients.is_empty()
}

pub(crate) fn refresh_lootable(ctx: &ReducerContext, corpse_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(mut corpse) = entities.guid().find(corpse_guid) else {
        return;
    };
    let has_rows = ctx
        .db
        .game_corpse_loot()
        .by_corpse()
        .filter(&corpse_guid)
        .next()
        .is_some();
    let flag = lyracore_shared::constants::unit_dynamic_flags::LOOTABLE;
    let want = if has_rows || corpse.money > 0 {
        flag
    } else {
        0
    };
    if corpse.dynamic_flags & flag != want {
        if want == 0 && corpse.dead && !corpse.skinned {
            use crate::creatures::tick::game_creature_corpse_timer;
            let timers = ctx.db.game_creature_corpse_timer();
            if let Some(mut timer) = timers.creature_guid().find(corpse_guid) {
                timer.restart_skinning_timer(crate::time::now(ctx));
                timers.creature_guid().update(timer);
            }
        }
        corpse.dynamic_flags = (corpse.dynamic_flags & !flag) | want;
        corpse.update(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Position;

    #[test]
    fn shared_conditions_wait_for_the_viewer_but_personal_claims_snapshot_at_fill() {
        use conditions::Viewers;
        assert_eq!(
            claim_viewers(false, false, || panic!("early condition check")),
            None
        );
        for (quest, personal) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                claim_viewers(quest, personal, || Viewers::Nobody),
                Some(Viewers::Nobody)
            );
        }
    }

    #[test]
    fn a_transferred_ghost_counts_at_the_original_body_in_its_own_run() {
        let reach = LootRewardReach {
            map_id: 36,
            instance_id: 7,
            instance_wide: false,
            world_boss: false,
            corpse_radius: 0.5,
            corpse_xy: (1.0, 2.0),
        };
        assert!(reach.includes_body((36, 7), 75.5, 2.0));
        assert!(!reach.includes_body((36, 7), 76.0, 2.0));
        assert!(!reach.includes_body((36, 8), 1.0, 2.0));
    }

    #[test]
    fn a_raid_corpse_reaches_only_its_own_dungeon_instance() {
        use lyracore_shared::constants::creature_traits::CORPSE_RAID;
        let mut reach = LootRewardReach {
            map_id: 36,
            instance_id: 7,
            instance_wide: corpse_reaches_instance(36, CORPSE_RAID),
            world_boss: false,
            corpse_radius: 1.0,
            corpse_xy: (0.0, 0.0),
        };
        let far = Position {
            x: 500.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        assert!(reach.includes_at((36, 7), 1.0, &far));
        assert!(!reach.includes_at((36, 8), 1.0, &far));
        assert!(!reach.includes_at((33, 7), 1.0, &far));
        reach.instance_wide = corpse_reaches_instance(36, 0);
        assert!(!reach.includes_at((36, 7), 1.0, &far));
        assert!(!corpse_reaches_instance(0, CORPSE_RAID));
    }

    #[test]
    fn pockets_draw_up_to_half_each_level_in_silver_tenths() {
        assert_eq!(pocket_copper(1, 1, || 10), 0);
        let mut draws = [5, 30].into_iter();
        assert_eq!(pocket_copper(11, 60, || draws.next().unwrap()), 350);
    }

    #[test]
    fn loot_payments_clamp_at_the_normal_purse_limit() {
        assert_eq!(credited_money(2_147_483_650, 10, 0), 2_147_483_650);
        assert_eq!(credited_money(2_147_483_645, 10, 0), 2_147_483_646);
        assert_eq!(credited_money(100, 13, 0), 113);
    }

    #[test]
    fn play_time_restrictions_apply_to_each_share_after_division() {
        assert_eq!(credited_money(100, 13, 0x1000), 106);
        assert_eq!(credited_money(100, 13, 0x2000), 100);
        assert_eq!(credited_money(100, 13, 0x3000), 100);
    }

    #[test]
    fn ordinary_and_quest_candidates_have_independent_limits_in_drop_order() {
        let drops = (0..80)
            .map(|item_entry| LootDrop {
                item_entry,
                count: 1,
                quest_only: item_entry % 2 == 0,
                condition_id: 0,
            })
            .collect();
        let (ordinary, quests) = loot_candidates(drops);
        assert_eq!(ordinary.len(), 16);
        assert_eq!(ordinary[15].item_entry, 31);
        assert_eq!(quests.len(), 32);
        assert_eq!(quests[31].item_entry, 62);
    }

    #[test]
    fn hidden_party_drop_still_counts_toward_ordinary_and_quest_slots() {
        let drops = [1, 2, 3].map(|item_entry| LootDrop {
            item_entry,
            count: 1,
            quest_only: item_entry == 2,
            condition_id: u32::from(item_entry == 1),
        });
        let (quest_start, rows) = numbered_loot(drops.into());
        let visible: Vec<_> = rows
            .filter(|(_, drop)| drop.condition_id == 0)
            .map(|(slot, drop)| (slot, drop.item_entry))
            .collect();
        assert_eq!(quest_start, 2);
        assert_eq!(visible, [(1, 3), (2, 2)]);
    }

    #[test]
    fn group_pick_is_one_weighted_band() {
        let w = [2000u32, 3000, 1000];
        assert_eq!(group_pick(&w, 0), Some(0));
        assert_eq!(group_pick(&w, 1999), Some(0));
        assert_eq!(group_pick(&w, 2000), Some(1));
        assert_eq!(group_pick(&w, 4999), Some(1));
        assert_eq!(group_pick(&w, 5000), Some(2));
        assert_eq!(group_pick(&w, 5999), Some(2));
        assert_eq!(group_pick(&w, 6000), None);
        assert_eq!(group_pick(&w, 9999), None);
        let eq = [2500u32, 2500, 2500, 2500];
        assert!(group_pick(&eq, 9999).is_some());
        assert_eq!(group_pick(&eq, 2500), Some(1));
    }

    fn member(chance_bp: u32, equal_chance: bool, allowed: bool) -> (LootRow, bool) {
        let row = LootRow {
            item_entry: 25,
            chance_bp,
            min_count: 0,
            count: 1,
            group_id: 1,
            quest_only: false,
            equal_chance,
            condition_id: 0,
        };
        (row, allowed)
    }

    #[test]
    fn a_refused_explicit_member_leaves_its_chance_to_the_allowed_equal_chance_members() {
        // A fishing group: a 20.2% fish of a stopped event, a 30% fish and two equal-chance fish.
        let group = [
            member(2020, false, false),
            member(3000, false, true),
            member(2490, true, true),
            member(2490, true, true),
        ];
        assert_eq!(group_weights(&group), [0, 3000, 3500, 3500]);
        let mut running = group;
        running[0].1 = true;
        assert_eq!(group_weights(&running), [2020, 3000, 2490, 2490]);
    }

    #[test]
    fn a_refused_equal_chance_member_leaves_its_share_to_the_other_equal_chance_members() {
        // Reference loot 2073 at 2%: the Pumpkin Bag and two equal-chance neighbours.
        let group = [
            member(67, true, false),
            member(67, true, true),
            member(66, true, true),
        ];
        assert_eq!(group_weights(&group), [0, 100, 100]);
    }

    #[test]
    fn a_group_without_equal_chance_members_leaves_a_refused_chance_empty() {
        let group = [member(6000, false, false), member(3000, false, true)];
        assert_eq!(group_weights(&group), [0, 3000]);
    }

    #[test]
    fn a_stack_spans_the_row_minimum_to_its_count_and_zero_keeps_it_fixed() {
        let row = |min_count, count| LootRow {
            item_entry: 25,
            chance_bp: 10000,
            min_count,
            count,
            group_id: 0,
            quest_only: false,
            equal_chance: false,
            condition_id: 0,
        };
        assert_eq!(row(1, 3).stack_range(), (1, 3));
        assert_eq!(row(2, 2).stack_range(), (2, 2));
        assert_eq!(row(0, 3).stack_range(), (3, 3));
        assert_eq!(row(4, 3).stack_range(), (3, 3));
        assert_eq!(row(0, 0).stack_range(), (1, 1));
    }

    #[test]
    fn insignia_money_uses_the_victims_level_and_both_ends_of_the_roll() {
        assert_eq!(insignia_copper(10, 100), 6);
        assert_eq!(insignia_copper(60, 50), 280);
        assert_eq!(insignia_copper(60, 150), 840);
    }

    #[test]
    fn money_rolls_the_open_range_and_a_closed_range_gives_its_maximum() {
        assert_eq!(money_in_range(0, 0, || unreachable!()), 0);
        assert_eq!(money_in_range(50, 0, || unreachable!()), 0);
        assert_eq!(money_in_range(40, 40, || unreachable!()), 40);
        assert_eq!(money_in_range(90, 40, || unreachable!()), 40);
        assert_eq!(money_in_range(10, 20, || 0), 10);
        assert_eq!(money_in_range(10, 20, || 10), 20);
        assert_eq!(money_in_range(10, 20, || 11), 10);
    }

    #[test]
    fn a_range_of_32700_copper_or_more_rolls_whole_steps_of_256() {
        assert_eq!(money_in_range(0, 32_699, || 32_699), 32_699);
        assert_eq!(money_in_range(0, 32_700, || 0), 0);
        assert_eq!(money_in_range(0, 32_700, || 127), 127 * 256);
        assert_eq!(money_in_range(0, 32_700, || 128), 0);
        assert_eq!(money_in_range(1_000, 100_000, || 0), 768);
    }

    #[test]
    fn the_dull_iron_key_uses_a_source_count_and_unspecified_counts_use_stacks() {
        assert_eq!(source_limit(1, 1, 20), 1);
        assert_eq!(source_limit(0, 0, 20), 20);
        assert_eq!(source_limit(0, 3, 20), 3);
        assert_eq!(source_limit(5, 3, 20), 5);
    }

    #[test]
    fn collect_need_respects_raid_type_quantity_and_the_minimum_requirement() {
        let raid = lyracore_shared::quest::QUEST_FLAG_RAID;
        assert!(needs_quest_item(false, 0, 0, 10, 9));
        assert!(!needs_quest_item(false, 0, 0, 10, 10));
        assert!(!needs_quest_item(true, 0, 0, 10, 0));
        assert!(needs_quest_item(true, 62, 0, 10, 0));
        assert!(needs_quest_item(true, 0, raid, 10, 0));
        assert!(needs_quest_item(false, 0, 0, 0, 0));
        assert!(!needs_quest_item(false, 0, 0, 0, 1));
    }

    #[test]
    fn group_loot_listing_shows_rolls_and_master_rows_and_hides_others_rows() {
        use LootRowListing::*;
        assert_eq!(
            group_loot_listing(true, 0, false, 0, 7),
            Some(RollOngoing),
            "a live roll owns the row"
        );
        assert_eq!(
            group_loot_listing(true, 7, false, 0, 7),
            Some(RollOngoing),
            "even the future reservee waits for resolution"
        );
        assert_eq!(group_loot_listing(false, 0, false, 0, 7), Some(Take));
        assert_eq!(group_loot_listing(false, 7, false, 0, 7), Some(Take));
        assert_eq!(
            group_loot_listing(false, 7, false, 0, 8),
            None,
            "reserved for someone else"
        );
        assert_eq!(
            group_loot_listing(false, 7, true, 99, 8),
            None,
            "reserved wins over master_only/designated too"
        );
        assert_eq!(
            group_loot_listing(false, 7, true, 99, 7),
            Some(MasterGive),
            "a Need reservation does not bypass master loot"
        );
        assert_eq!(
            group_loot_listing(false, 0, true, 42, 42),
            Some(MasterGive),
            "master_only blocks even the master's own take"
        );
        assert_eq!(group_loot_listing(false, 0, true, 0, 8), Some(MasterGive));
        assert_eq!(group_loot_listing(false, 0, false, 42, 42), Some(Take));
        assert_eq!(
            group_loot_listing(false, 0, false, 42, 8),
            None,
            "not the designated looter"
        );
    }

    fn player_at(map_id: u32, instance_id: u64, x: f32, z: f32) -> (WorldEntity, Position) {
        let entity = WorldEntity::blank(1, map_id, instance_id, [x, 0.0, z, 0.0]);
        let at = Position::stored(&entity);
        (entity, at)
    }

    fn shares(looter: &(WorldEntity, Position), member: &(WorldEntity, Position)) -> bool {
        // Two default bounding radii.
        shares_loot_money(&looter.0, &looter.1, &member.0, &member.1, 0.778)
    }

    // vmangos WorldObject::IsWithinLootXPDist between two players of scale 1 and the default
    // bounding radius: 74 yards plus both radii, in 2D.
    #[test]
    fn loot_money_reaches_a_member_74_yards_beyond_both_bounding_radii() {
        let looter = player_at(0, 0, 0.0, 0.0);
        assert!(shares(&looter, &player_at(0, 0, 74.7, 0.0)));
        assert!(!shares(&looter, &player_at(0, 0, 74.8, 0.0)));
        assert!(
            shares(&looter, &player_at(0, 0, 74.7, 500.0)),
            "height counts for nothing"
        );
    }

    #[test]
    fn loot_money_reaches_the_looters_map_instance_only() {
        let looter = player_at(36, 7, 0.0, 0.0);
        assert!(shares(&looter, &player_at(36, 7, 10.0, 0.0)));
        assert!(!shares(&looter, &player_at(36, 8, 10.0, 0.0)));
        assert!(!shares(&looter, &player_at(1, 7, 10.0, 0.0)));
    }

    #[test]
    fn loot_money_reaches_a_dead_member_and_a_ghost_in_range() {
        let looter = player_at(0, 0, 0.0, 0.0);
        let mut dead = player_at(0, 0, 10.0, 0.0);
        dead.0.dead = true;
        assert!(shares(&looter, &dead));
        dead.0.player_flags |= lyracore_shared::constants::player_flags::GHOST;
        assert!(shares(&looter, &dead));
    }

    #[test]
    fn loot_money_reaches_any_distance_on_a_raid_map() {
        let looter = player_at(409, 3, 0.0, 0.0);
        assert!(shares(&looter, &player_at(409, 3, 5_000.0, 0.0)));
        assert!(!shares(&looter, &player_at(409, 4, 10.0, 0.0)));
    }

    #[test]
    fn the_master_loot_list_reaches_74_yards_beyond_both_radii_and_150_more_for_a_world_boss() {
        let square = |yards: f32| yards * yards;
        assert!(reaches_loot_reward(false, false, 1.0, square(74.9)));
        assert!(!reaches_loot_reward(false, false, 1.0, square(75.1)));
        assert!(reaches_loot_reward(false, true, 1.0, square(224.9)));
        assert!(!reaches_loot_reward(false, true, 1.0, square(225.1)));
        assert!(reaches_loot_reward(true, false, 1.0, square(5_000.0)));
    }

    // vmangos map_type 2 (MAP_RAID), including the zero-capacity Emerald Dream.
    #[test]
    fn the_raid_maps_are_vmangos_raid_maps() {
        assert_eq!(
            (0..1_000).filter(|map| raid_map(*map)).collect::<Vec<_>>(),
            [169, 249, 309, 409, 469, 509, 531, 533]
        );
    }

    #[test]
    fn split_money_solo_passthrough_credits_the_whole_amount_to_the_looter() {
        assert_eq!(split_money(137, &[], 7), vec![(7, 137)]);
        assert_eq!(split_money(0, &[], 7), vec![(7, 0)]);
        assert_eq!(split_money(u32::MAX, &[], 7), vec![(7, u32::MAX)]);
    }

    #[test]
    fn split_money_even_split_with_no_remainder() {
        assert_eq!(
            split_money(30, &[1, 2, 3], 1),
            vec![(1, 10), (2, 10), (3, 10)]
        );
        assert_eq!(
            split_money(100, &[10, 20, 30, 40], 10),
            vec![(10, 25), (20, 25), (30, 25), (40, 25)]
        );
    }

    #[test]
    fn split_money_drops_what_does_not_divide() {
        assert_eq!(
            split_money(100, &[1, 2, 3], 2),
            vec![(1, 33), (2, 33), (3, 33)]
        );
        assert_eq!(split_money(7, &[5, 9], 9), vec![(5, 3), (9, 3)]);
        assert_eq!(split_money(2, &[1, 2, 3], 1), vec![(1, 0), (2, 0), (3, 0)]);
    }
}
