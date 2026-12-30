use spacetimedb::{table, Identity, ReducerContext, Table};

use super::LootRefusal;
use crate::game_corpse_loot;
use crate::game_gameobject;
use crate::game_group;
use crate::game_item_template;
use crate::game_world_entity;
use crate::group::{loot_method, Group};
use lyracore_shared::loot_roll::{event_kind as roll_event_kind, vote_kind};
use lyracore_shared::mail::MailSender;

use super::refused;
use crate::CorpseLoot;

// Corpse lifetime owns these rows; they are not Character-owned state.
#[table(accessor = game_corpse_loot_eligible, index(accessor = by_corpse, btree(columns = [corpse_guid])))]
pub struct CorpseLootEligible {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub corpse_guid: u64,
    pub eligible_guid: u64,
}

#[derive(Clone)]
#[table(
    accessor = game_loot_roll,
    name = "volatile_game_loot_roll",
    index(accessor = by_corpse, btree(columns = [corpse_guid])),
)]
pub struct LootRoll {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub corpse_guid: u64,
    pub slot: u8,
    pub item_entry: u32,
    pub deadline_micros: i64,
    pub resolved: bool,
    #[default(0)]
    pub random_property_id: u32,
    #[default(Identity::ZERO)]
    pub promotion_source: Identity,
    #[default(0u64)]
    pub group_id: u64,
}

#[derive(Clone)]
#[table(
    accessor = game_loot_roll_vote,
    name = "volatile_game_loot_roll_vote",
    index(accessor = by_roll, btree(columns = [roll_id])),
)]
pub struct LootRollVote {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub roll_id: u64,
    pub voter_guid: u64,
    pub voted: bool,
    pub vote: u8,   // Meaningful only when voted is true.
    pub rolled: u8, // Legacy field. Dice are drawn only at resolution.
}

pub(crate) const ROLL_WINDOW_MICROS: i64 = 60_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupLootDecision {
    Ffa,
    Designate,
    Roll,
    Master,
}

pub(crate) fn group_loot_decision_for_row(
    method: u8,
    quality: u8,
    threshold: u8,
) -> GroupLootDecision {
    use crate::group::loot_method::*;
    match method {
        FFA => GroupLootDecision::Ffa,
        ROUND_ROBIN => GroupLootDecision::Designate,
        MASTER => {
            if quality >= threshold {
                GroupLootDecision::Master
            } else {
                GroupLootDecision::Ffa
            }
        }
        GROUP | NEED_BEFORE_GREED => {
            if quality >= threshold {
                GroupLootDecision::Roll
            } else {
                GroupLootDecision::Designate
            }
        }
        _ => GroupLootDecision::Ffa,
    }
}

pub(crate) fn advance_rr_cursor(online: &[bool], cursor: u32) -> Option<(usize, u32)> {
    let n = online.len();
    if n == 0 {
        return None;
    }
    let start = (cursor as usize) % n;
    for step in 0..n {
        let idx = (start + step) % n;
        if online[idx] {
            return Some((idx, (idx as u32 + 1) % n as u32));
        }
    }
    None
}

// Unit::Kill calls UpdateLooterGuid twice. Keep both turns in roster coordinates,
// even when some members are absent from this corpse's sorted eligibility list.
fn corpse_turn(roster: &[u64], eligible: &[u64], cursor: u32) -> Option<(u64, u32)> {
    let nearby: Vec<_> = roster
        .iter()
        .map(|guid| eligible.binary_search(guid).is_ok())
        .collect();
    let (current, after) = advance_rr_cursor(&nearby, cursor)?;
    let (next, _) = advance_rr_cursor(&nearby, after)?;
    Some((roster[current], next as u32))
}

pub(crate) fn contending_tier(votes: &[u8]) -> Vec<usize> {
    let need: Vec<usize> = votes
        .iter()
        .enumerate()
        .filter(|(_, &v)| v == vote_kind::NEED)
        .map(|(i, _)| i)
        .collect();
    if !need.is_empty() {
        return need;
    }
    votes
        .iter()
        .enumerate()
        .filter(|(_, &v)| v == vote_kind::GREED)
        .map(|(i, _)| i)
        .collect()
}

pub(crate) fn pick_roll_winner(rolls: &[u8]) -> Option<usize> {
    let highest = rolls.iter().max()?;
    rolls.iter().position(|roll| roll == highest)
}

// Group::StartLootRoll uses the prototype overload of Player::CanUseItem. It checks
// neither life nor reputation. The ammo check has the same requirements apart from
// life and proficiency, so ignore death on this local snapshot only.
fn can_roll_need_before_greed(ctx: &ReducerContext, guid: u64, item: &crate::ItemTemplate) -> bool {
    use lyracore_shared::item::{item_class, weapon_subclass};
    let Some(mut user) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    user.dead = false;
    if crate::items::check_can_use_ammo(ctx, &user, item).is_err() {
        return false;
    }
    // ItemPrototype::GetProficiencySkill and Player::CanUseItem.
    let skill = match (item.class, item.subclass) {
        (item_class::ARMOR, subclass) => {
            let Some(line) = crate::skill::armor_skill(subclass) else {
                return true;
            };
            line
        }
        (item_class::WEAPON, weapon_subclass::FISHING_POLE) => crate::skill::skill_line::FISHING,
        (item_class::WEAPON, 17) => 253, // Assassination
        (item_class::WEAPON, 0..=8 | 10 | 13 | 15 | 16 | 18 | 19) => {
            crate::skill::weapon_subclass_to_skill_line(item.subclass)
        }
        _ => return true,
    };
    crate::skill::skill_value(ctx, guid, skill, false) > 0
}

// Unit::Kill visits leaders and assistants in join order, including those on other maps.
pub(crate) fn replace_offline_master(ctx: &ReducerContext, group: &mut Group) -> bool {
    let online = |guid| {
        if crate::peer::world_shard(ctx).is_some() {
            crate::native::realm_party::online(ctx, guid)
        } else {
            crate::online::is_online(ctx, guid, crate::online::Online::SessionOrBody)
                || crate::native::pvp::remote_kill::report(ctx, guid)
                    .is_some_and(|p| p.online && p.world != ctx.database_identity())
        }
    };
    if group.loot_method != loot_method::MASTER || online(current_master(group)) {
        return false;
    }
    let replacement = crate::group::roster_members(ctx, group.group_id)
        .into_iter()
        .filter(|member| crate::group::manages_raid(group, member))
        .map(|member| member.character_guid)
        .find(|&guid| online(guid));
    set_replacement(group, replacement);
    true
}

fn set_replacement(group: &mut Group, replacement: Option<u64>) {
    if let Some(guid) = replacement {
        group.master_looter_guid = guid;
    } else {
        group.master_looter_guid = 0;
        group.loot_method = loot_method::GROUP;
        group.loot_threshold = 2;
    }
}

pub(crate) fn apply_group_loot_rules(
    ctx: &ReducerContext,
    corpse_guid: u64,
    group_id: u64,
    members: &[u64],
) {
    let Some(mut group) = ctx.db.game_group().group_id().find(group_id) else {
        return;
    };

    let previous = current_master(&group);
    let replace_master = replace_offline_master(ctx, &mut group);
    if replace_master {
        crate::native::realm_party::report_offline_master(ctx, group_id, previous);
    }

    let mut rr_cursor_dirty = false;
    let designee = if matches!(group.loot_method, loot_method::MASTER | loot_method::FFA) {
        None
    } else {
        let roster: Vec<_> = crate::group::roster_members(ctx, group_id)
            .into_iter()
            .map(|member| member.character_guid)
            .collect();
        corpse_turn(&roster, members, group.rr_cursor).map(|(guid, next)| {
            rr_cursor_dirty = group.rr_cursor != next;
            group.rr_cursor = next;
            guid
        })
    };
    let looter = if group.loot_method == loot_method::MASTER {
        Some(current_master(&group))
    } else {
        designee
    };
    if let Some(looter) = looter {
        super::tag::name_kill_looter(ctx, corpse_guid, looter);
    }
    let templates = ctx.db.game_item_template();
    let rows: Vec<CorpseLoot> = ctx
        .db
        .game_corpse_loot()
        .by_corpse()
        .filter(&corpse_guid)
        .collect();
    // WriteLoot checks whether the designee has a quest list, even when the
    // particular shared candidate is absent from that list.
    let quest_designee = looter.filter(|&guid| {
        rows.iter()
            .any(|row| row.quest_only && row.window_slot(ctx, guid).is_some())
    });
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    for mut row in rows {
        if row.reserved_for != 0 {
            continue;
        }
        if row.quest_only {
            if let Some(guid) = quest_designee {
                row.designated_looter_guid = guid;
                ctx.db.game_corpse_loot().id().update(row);
            }
            continue;
        }
        let condition_id = row.condition_id;
        let Some(item) = templates.entry().find(row.item_entry) else {
            continue;
        };
        row.under_threshold |= item.quality < group.loot_threshold;
        let allowed = |guid: &u64| {
            super::conditions::holds_for(ctx, corpse_guid, *guid, condition_id)
                && super::allows_quest_starter(ctx, *guid, &item)
        };
        match group_loot_decision_for_row(group.loot_method, item.quality, group.loot_threshold) {
            GroupLootDecision::Ffa => {
                if row.under_threshold {
                    ctx.db.game_corpse_loot().id().update(row);
                }
            }
            GroupLootDecision::Designate => {
                if let Some(guid) = designee.filter(allowed) {
                    row.designated_looter_guid = guid;
                }
                ctx.db.game_corpse_loot().id().update(row);
            }
            GroupLootDecision::Master => {
                row.master_only = true;
                ctx.db.game_corpse_loot().id().update(row);
            }
            GroupLootDecision::Roll => {
                let rollers: Vec<u64> = members
                    .iter()
                    .copied()
                    .filter(allowed)
                    .filter(|&guid| {
                        group.loot_method != loot_method::NEED_BEFORE_GREED
                            || can_roll_need_before_greed(ctx, guid, &item)
                    })
                    .collect();
                match rollers.as_slice() {
                    [] => continue,
                    [winner] => award_single_roller(ctx, row, *winner),
                    _ => {
                        start_roll(
                            ctx,
                            corpse_guid,
                            row.slot,
                            row.item_entry,
                            &rollers,
                            now,
                            row.random_property_id,
                        );
                        row.withheld = true;
                        ctx.db.game_corpse_loot().id().update(row);
                    }
                }
            }
        }
    }
    if rr_cursor_dirty || replace_master {
        ctx.db.game_group().group_id().update(group);
    }
    if replace_master {
        crate::group::push_list_to_all(ctx, group_id);
    }
}

// Group::CountSingleLooterRoll awards the item before anyone can open a window.
fn award_single_roller(ctx: &ReducerContext, mut row: CorpseLoot, winner: u64) {
    let payload = lyracore_shared::loot_roll::encode_won(
        row.corpse_guid,
        row.slot,
        row.item_entry,
        100,
        vote_kind::NEED,
        row.random_property_id,
    );
    crate::group::push_event(ctx, winner, roll_event_kind::ROLL_WON, winner, payload);
    let loot = ctx.db.game_corpse_loot();
    if grant_roll_item(ctx, winner, &row) {
        row.finish_claim(ctx);
    } else {
        row.reserved_for = winner;
        row.won = true;
        loot.id().update(row);
    }
}

fn grant_roll_item(ctx: &ReducerContext, winner: u64, row: &CorpseLoot) -> bool {
    match crate::items::request_grant_item(
        ctx,
        winner,
        row.item_entry,
        row.count.max(1),
        Some(row.random_property_id),
    ) {
        Ok(()) => true,
        Err(cause) => {
            crate::native::loot::roll_storage_failure(ctx, winner, cause.kind);
            false
        }
    }
}

fn insert_roll_rows(
    ctx: &ReducerContext,
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    recipients: &[u64],
    deadline_micros: i64,
    random_property_id: u32,
) -> u64 {
    let rolls = ctx.db.game_loot_roll();
    if let Some(existing) = rolls
        .by_corpse()
        .filter(&corpse_guid)
        .find(|r| r.slot == slot)
    {
        return existing.id;
    }
    let roll = rolls.insert(LootRoll {
        id: 0,
        corpse_guid,
        slot,
        item_entry,
        deadline_micros,
        resolved: false,
        random_property_id,
        promotion_source: ctx.database_identity(),
        group_id: recipients
            .first()
            .and_then(|guid| crate::group::active_group_of(ctx, *guid))
            .map_or(0, |member| member.group_id),
    });
    let votes = ctx.db.game_loot_roll_vote();
    for &guid in recipients {
        votes.insert(LootRollVote {
            id: 0,
            roll_id: roll.id,
            voter_guid: guid,
            voted: false,
            vote: 0,
            rolled: 0,
        });
    }
    roll.id
}

fn remaining_roll_ms(deadline: i64, now: i64) -> Option<u32> {
    u32::try_from(deadline.saturating_sub(now) / 1000)
        .ok()
        .filter(|&ms| ms > 0)
}

pub(crate) fn reconnect(ctx: &ReducerContext, guid: u64) {
    if !crate::package_config::enabled(ctx, "loot", "SendLootRollUponReconnect") {
        return;
    }
    let Some(group) = current_group(ctx, guid) else {
        return;
    };
    let entities = ctx.db.game_world_entity();
    let Some(player) = entities.guid().find(guid) else {
        return;
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    for roll in ctx
        .db
        .game_loot_roll()
        .iter()
        .filter(|roll| !roll.resolved && roll.group_id == group.group_id)
    {
        let Some(ms) = remaining_roll_ms(roll.deadline_micros, now) else {
            continue;
        };
        if !entities
            .guid()
            .find(roll.corpse_guid)
            .is_some_and(|corpse| {
                corpse.dead
                    && (corpse.map_id, corpse.instance_id) == (player.map_id, player.instance_id)
            })
            || !ctx
                .db
                .game_loot_roll_vote()
                .by_roll()
                .filter(roll.id)
                .any(|vote| vote.voter_guid == guid && !vote.voted)
        {
            continue;
        }
        let payload = lyracore_shared::loot_roll::encode_start(
            roll.corpse_guid,
            roll.slot,
            roll.item_entry,
            ms,
            roll.random_property_id,
        );
        crate::group::push_event(ctx, guid, roll_event_kind::ROLL_START, 0, payload);
    }
}

fn start_roll(
    ctx: &ReducerContext,
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    recipients: &[u64],
    now_micros: i64,
    random_property_id: u32,
) {
    insert_roll_rows(
        ctx,
        corpse_guid,
        slot,
        item_entry,
        recipients,
        now_micros + ROLL_WINDOW_MICROS,
        random_property_id,
    );
    let payload = lyracore_shared::loot_roll::encode_start(
        corpse_guid,
        slot,
        item_entry,
        (ROLL_WINDOW_MICROS / 1000) as u32,
        random_property_id,
    );
    for &guid in recipients {
        crate::group::push_event(ctx, guid, roll_event_kind::ROLL_START, 0, payload.clone());
    }
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_stage_loot_roll_fixture(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    start_roll(
        ctx,
        5_090_001,
        0,
        5_090_002,
        &[5_090_003, 5_090_004, 5_090_005],
        crate::time::now(ctx).to_micros_since_unix_epoch(),
        117,
    );
    Ok(())
}

impl LootRollVote {
    fn cast(&mut self, vote: u8, now: i64, deadline: i64) -> Result<(), &'static str> {
        if now >= deadline {
            return Err("roll expired");
        }
        if self.voted {
            return Err("already voted");
        }
        self.voted = true;
        self.vote = vote;
        Ok(())
    }
}

fn effective_vote(flags: u32, vote: u8) -> (u8, bool) {
    if flags & lyracore_shared::constants::player_flags::NO_PLAY_TIME != 0 {
        (vote_kind::PASS, true)
    } else {
        (vote, false)
    }
}

pub(crate) fn cast_vote_on(
    ctx: &ReducerContext,
    corpse_guid: u64,
    slot: u8,
    voter: &crate::WorldEntity,
    vote: u8,
) -> Result<(), crate::Refusal> {
    if !matches!(vote, vote_kind::PASS | vote_kind::NEED | vote_kind::GREED) {
        return Err(refused(LootRefusal::RollUnavailable, "invalid vote").into());
    }
    let voter_guid = voter.guid;
    let roll = ctx
        .db
        .game_loot_roll()
        .by_corpse()
        .filter(&corpse_guid)
        .find(|r| r.slot == slot && !r.resolved)
        .ok_or_else(|| refused(LootRefusal::RollUnavailable, "no roll open on that item"))?;
    let votes = ctx.db.game_loot_roll_vote();
    let mut my_vote = votes
        .by_roll()
        .filter(&roll.id)
        .find(|v| v.voter_guid == voter_guid)
        .ok_or_else(|| refused(LootRefusal::RollUnavailable, "voter is not on this roll"))?;
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let (vote, restricted) = effective_vote(voter.player_flags, vote);
    my_vote
        .cast(vote, now, roll.deadline_micros)
        .map_err(|detail| refused(LootRefusal::RollUnavailable, detail))?;
    votes.id().update(my_vote);
    if restricted {
        if let Some(session) = crate::native::world_session(ctx, voter_guid) {
            crate::native::play_time::warn_exhausted(ctx, session.connection_id);
        }
    }

    let all = by_voter(votes.by_roll().filter(&roll.id));
    let recipients: Vec<u64> = all.iter().map(|v| v.voter_guid).collect();
    announce_vote(ctx, &roll, &recipients, voter_guid, vote, 0);
    if all.iter().all(|v| v.voted) {
        resolve_roll(ctx, &roll, &all, &recipients);
    }
    Ok(())
}

// The dice are cast in this order, and the first of equal highest dice wins.
fn by_voter(votes: impl Iterator<Item = LootRollVote>) -> Vec<LootRollVote> {
    let mut votes: Vec<_> = votes.collect();
    votes.sort_unstable_by_key(|vote| vote.voter_guid);
    votes
}

// A zero die announces the choice. Only contenders get a second event with a real die.
fn announce_vote(
    ctx: &ReducerContext,
    roll: &LootRoll,
    recipients: &[u64],
    voter_guid: u64,
    vote: u8,
    die: u8,
) {
    let payload = lyracore_shared::loot_roll::encode_vote(
        roll.corpse_guid,
        roll.slot,
        roll.item_entry,
        die,
        vote,
        false,
        roll.random_property_id,
    );
    for &guid in recipients {
        crate::group::push_event(
            ctx,
            guid,
            roll_event_kind::ROLL_VOTE,
            voter_guid,
            payload.clone(),
        );
    }
}

/// Gives a Loot Roll's item to its winner. vmangos `Group::CountTheRoll`: a winner who cannot store
/// it keeps it reserved after Need and frees it to every looter after Greed.
pub(crate) fn settle_roll_grant(
    ctx: &ReducerContext,
    corpse_guid: u64,
    slot: u8,
    winner_guid: u64,
    winning_vote: u8,
) {
    let loot = ctx.db.game_corpse_loot();
    let Some(mut row) = loot
        .by_corpse()
        .filter(&corpse_guid)
        .find(|l| l.slot == slot)
    else {
        spacetimedb::log::info!(
            "settle_roll_grant: corpse {corpse_guid} slot {slot} — no loot row; the corpse was \
             reaped before the roll settled and the winner got nothing"
        );
        return;
    };
    if !row.withheld {
        spacetimedb::log::info!(
            "settle_roll_grant: corpse {corpse_guid} slot {slot} — row is not withheld, so no roll \
             is open on it here; nothing granted"
        );
        return;
    }
    let in_world = ctx
        .db
        .game_world_entity()
        .guid()
        .find(winner_guid)
        .is_some();
    if in_world && grant_roll_item(ctx, winner_guid, &row) {
        row.finish_claim(ctx);
        super::refresh_lootable(ctx, corpse_guid);
        crate::native::loot::remove_from_windows(ctx, corpse_guid, slot);
        return;
    }
    row.withheld = false;
    row.designated_looter_guid = 0;
    row.master_only = false;
    row.reserved_for = unstored_roll_item_reservee(in_world, winning_vote, winner_guid);
    row.won = row.reserved_for != 0;
    loot.id().update(row);
}

/// Leaves what a Character won and has not taken to the other looters, with its open votes. A
/// letter could not reach it any more. Call before its deletion.
pub(crate) fn forget_deleted_looter(ctx: &ReducerContext, guid: u64) {
    let votes = ctx.db.game_loot_roll_vote();
    let cast: Vec<_> = votes
        .iter()
        .filter(|vote| vote.voter_guid == guid)
        .collect();
    for vote in cast {
        votes.id().delete(vote.id);
    }
    let loot = ctx.db.game_corpse_loot();
    let won: Vec<_> = loot
        .iter()
        .filter(|row| row.won && row.reserved_for == guid)
        .collect();
    for mut row in won {
        row.reserved_for = 0;
        row.won = false;
        loot.id().update(row);
    }
}

/// Mails a won Item whose Loot Source goes before its winner took it.
pub(super) fn mail_to_winner(ctx: &ReducerContext, row: &CorpseLoot) {
    let sender = if lyracore_shared::guid::is_gameobject(row.corpse_guid) {
        let object = ctx.db.game_gameobject().guid().find(row.corpse_guid);
        MailSender::Gameobject(object.map_or(0, |object| object.template_entry))
    } else {
        // A restart takes the unit first.
        let creature = ctx.db.game_world_entity().guid().find(row.corpse_guid);
        MailSender::Creature(creature.map_or_else(
            || lyracore_shared::guid::creature_entry(row.corpse_guid),
            |unit| unit.entry,
        ))
    };
    crate::mail::send_item(
        ctx,
        sender,
        row.reserved_for,
        row.item_entry,
        row.count.max(1),
        row.random_property_id,
    );
}

// A winner out of the world keeps the item; vmangos leaves it blocked to every looter.
fn unstored_roll_item_reservee(winner_in_world: bool, winning_vote: u8, winner_guid: u64) -> u64 {
    if winner_in_world && winning_vote == vote_kind::GREED {
        0
    } else {
        winner_guid
    }
}

fn resolve_roll(ctx: &ReducerContext, roll: &LootRoll, votes: &[LootRollVote], recipients: &[u64]) {
    if roll.resolved {
        return;
    }
    ctx.db.game_loot_roll().id().update(LootRoll {
        resolved: true,
        ..roll.clone()
    });

    let kinds: Vec<u8> = votes.iter().map(|v| v.vote).collect();
    let tier = contending_tier(&kinds);
    if tier.is_empty() {
        unlock_row_ffa(ctx, roll.corpse_guid, roll.slot);
        let payload = lyracore_shared::loot_roll::encode_all_passed(
            roll.corpse_guid,
            roll.slot,
            roll.item_entry,
            roll.random_property_id,
        );
        for &guid in recipients {
            crate::group::push_event(ctx, guid, roll_event_kind::ALL_PASSED, 0, payload.clone());
        }
        cleanup_roll(ctx, roll.id);
        return;
    }
    let mut rolls = Vec::with_capacity(tier.len());
    for &i in &tier {
        let voter = &votes[i];
        let die = (ctx.random::<u32>() % 100 + 1) as u8;
        announce_vote(ctx, roll, recipients, voter.voter_guid, voter.vote, die);
        rolls.push(die);
    }
    let w = pick_roll_winner(&rolls).expect("the contending tier is nonempty");
    let winning_roll = rolls[w];
    let winner_guid = votes[tier[w]].voter_guid;
    let winning_vote = votes[tier[w]].vote;

    let payload = lyracore_shared::loot_roll::encode_won(
        roll.corpse_guid,
        roll.slot,
        roll.item_entry,
        winning_roll,
        winning_vote,
        roll.random_property_id,
    );
    for &guid in recipients {
        crate::group::push_event(
            ctx,
            guid,
            roll_event_kind::ROLL_WON,
            winner_guid,
            payload.clone(),
        );
    }
    settle_roll_grant(ctx, roll.corpse_guid, roll.slot, winner_guid, winning_vote);
    cleanup_roll(ctx, roll.id);
}

fn unlock_row_ffa(ctx: &ReducerContext, corpse_guid: u64, slot: u8) {
    let loot = ctx.db.game_corpse_loot();
    if let Some(mut row) = loot
        .by_corpse()
        .filter(&corpse_guid)
        .find(|l| l.slot == slot)
    {
        row.withheld = false;
        loot.id().update(row);
    }
}

fn cleanup_roll(ctx: &ReducerContext, roll_id: u64) {
    let votes = ctx.db.game_loot_roll_vote();
    let stale: Vec<u64> = votes.by_roll().filter(&roll_id).map(|v| v.id).collect();
    for id in stale {
        votes.id().delete(id);
    }
    ctx.db.game_loot_roll().id().delete(roll_id);
}

pub(crate) fn sweep_loot_rolls(ctx: &ReducerContext) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let mut due: Vec<LootRoll> = ctx
        .db
        .game_loot_roll()
        .iter()
        .filter(|r| !r.resolved && r.deadline_micros <= now)
        .collect();
    due.sort_unstable_by_key(|roll| roll.id);
    for roll in due {
        close_roll(ctx, &roll);
    }
}

/// Resolves every open Loot Roll on `corpse_guid` now, as if its deadline had passed.
pub(crate) fn close_open_rolls(ctx: &ReducerContext, corpse_guid: u64) {
    let mut open: Vec<LootRoll> = ctx
        .db
        .game_loot_roll()
        .by_corpse()
        .filter(&corpse_guid)
        .filter(|r| !r.resolved)
        .collect();
    open.sort_unstable_by_key(|roll| roll.id);
    for roll in open {
        close_roll(ctx, &roll);
    }
}

fn close_roll(ctx: &ReducerContext, roll: &LootRoll) {
    let votes_tab = ctx.db.game_loot_roll_vote();
    let mut all = by_voter(votes_tab.by_roll().filter(&roll.id));
    for v in all.iter_mut() {
        if !v.voted {
            v.voted = true;
            v.vote = vote_kind::PASS;
            v.rolled = 0;
            votes_tab.id().update(v.clone());
        }
    }
    let recipients: Vec<u64> = all.iter().map(|v| v.voter_guid).collect();
    resolve_roll(ctx, roll, &all, &recipients);
}

pub(crate) fn force_resolve_rolls_for_disband(
    ctx: &ReducerContext,
    member_guids: &[u64],
    survivor: Option<u64>,
    group_id: Option<u64>,
) {
    let mut rolls: Vec<LootRoll> = ctx
        .db
        .game_loot_roll()
        .iter()
        .filter(|r| !r.resolved && group_id.is_none_or(|group_id| r.group_id == group_id))
        .collect();
    rolls.sort_unstable_by_key(|roll| roll.id);
    for roll in rolls {
        let votes_tab = ctx.db.game_loot_roll_vote();
        let all: Vec<LootRollVote> = votes_tab.by_roll().filter(&roll.id).collect();
        if all.is_empty() || !all.iter().all(|v| member_guids.contains(&v.voter_guid)) {
            continue;
        }
        ctx.db.game_loot_roll().id().update(LootRoll {
            resolved: true,
            ..roll.clone()
        });
        match survivor.filter(|s| all.iter().any(|v| v.voter_guid == *s)) {
            Some(winner_guid) => {
                // Forced disband has no contest; Need is the label sent for the sole survivor.
                let payload = lyracore_shared::loot_roll::encode_won(
                    roll.corpse_guid,
                    roll.slot,
                    roll.item_entry,
                    0,
                    vote_kind::NEED,
                    roll.random_property_id,
                );
                crate::group::push_event(
                    ctx,
                    winner_guid,
                    roll_event_kind::ROLL_WON,
                    winner_guid,
                    payload,
                );
                settle_roll_grant(
                    ctx,
                    roll.corpse_guid,
                    roll.slot,
                    winner_guid,
                    vote_kind::NEED,
                );
            }
            None => unlock_row_ffa(ctx, roll.corpse_guid, roll.slot),
        }
        cleanup_roll(ctx, roll.id);
    }
}

/// vmangos `Group::RemoveMember`: a member who leaves a Group that stays loses its vote on the
/// Group's open Loot Rolls; a leave that disbands the Group leaves the votes to the disband.
pub(crate) fn drop_departed_votes(ctx: &ReducerContext, group_id: u64, character_guid: u64) {
    let staying = crate::group::members_of(ctx, group_id)
        .into_iter()
        .filter(|member| member.character_guid != character_guid)
        .count();
    if staying < 2 && crate::battleground::raid::members(ctx, group_id).is_empty() {
        return;
    }
    let open: Vec<u64> = ctx
        .db
        .game_loot_roll()
        .iter()
        .filter(|roll| !roll.resolved && roll.group_id == group_id)
        .map(|roll| roll.id)
        .collect();
    let votes = ctx.db.game_loot_roll_vote();
    for roll_id in open {
        let departed: Vec<u64> = votes
            .by_roll()
            .filter(&roll_id)
            .filter(|vote| vote.voter_guid == character_guid)
            .map(|vote| vote.id)
            .collect();
        for id in departed {
            votes.id().delete(id);
        }
    }
}

/// vmangos `DoLootRelease`: the round-robin designee's Loot Release frees its designated rows on
/// `corpse_guid` to every looter, unless the designee's Group now uses master loot.
pub(crate) fn release_designated_rows(ctx: &ReducerContext, looter_guid: u64, corpse_guid: u64) {
    let loot = ctx.db.game_corpse_loot();
    let designated: Vec<CorpseLoot> = loot
        .by_corpse()
        .filter(&corpse_guid)
        .filter(|row| row.designated_looter_guid == looter_guid)
        .collect();
    if designated.is_empty() || !designee_release_frees_rows(current_loot_method(ctx, looter_guid))
    {
        return;
    }
    for mut row in designated {
        row.designated_looter_guid = 0;
        loot.id().update(row);
    }
}

fn designee_release_frees_rows(releaser_loot_method: Option<u8>) -> bool {
    releaser_loot_method != Some(loot_method::MASTER)
}

pub(super) fn current_group(ctx: &ReducerContext, character_guid: u64) -> Option<Group> {
    let member = crate::group::active_group_of(ctx, character_guid)?;
    ctx.db.game_group().group_id().find(member.group_id)
}

fn current_loot_method(ctx: &ReducerContext, character_guid: u64) -> Option<u8> {
    current_group(ctx, character_guid).map(|group| group.loot_method)
}

/// vmangos `Group::GetLooterGuid` under master loot: the chosen master, else the leader.
pub(crate) fn current_master(group: &Group) -> u64 {
    if group.master_looter_guid != 0 {
        group.master_looter_guid
    } else {
        group.leader_guid
    }
}

/// vmangos `Group::MasterLoot`: when `opener_guid`'s Group uses master loot, the list its client
/// gets on opening `corpse_guid`, of the members in the world, eligible and within loot reward reach.
pub(crate) fn master_loot_list(
    ctx: &ReducerContext,
    opener_guid: u64,
    corpse_guid: u64,
) -> Option<Vec<u64>> {
    let group =
        current_group(ctx, opener_guid).filter(|group| group.loot_method == loot_method::MASTER)?;
    let corpse = ctx
        .db
        .game_world_entity()
        .guid()
        .find(corpse_guid)
        .filter(|corpse| !corpse.skinned)?;
    let recipients = super::tag::corpse_eligible_recipients(ctx, corpse_guid);
    let reach = super::LootRewardReach::of_corpse(ctx, &corpse);
    let entities = ctx.db.game_world_entity();
    Some(
        crate::group::members_of(ctx, group.group_id)
            .into_iter()
            .map(|member| member.character_guid)
            .filter(|guid| super::corpse_eligible_for_access(&recipients, *guid))
            .filter(|guid| {
                entities
                    .guid()
                    .find(guid)
                    .is_some_and(|member| reach.includes(ctx, &member))
            })
            .collect(),
    )
}

/// HandleLootMasterGiveOpcode checks the giver's window and reward distance. The recipient
/// must be an eligible corpse looter or chest opener, even if a condition hides the item.
pub(crate) fn apply_master_give(
    ctx: &ReducerContext,
    master_guid: u64,
    corpse_guid: u64,
    loot_slot: u8,
    target_guid: u64,
) -> Result<(), LootRefusal> {
    use crate::actor::ActionRefusalKind;
    const PLAYER_FLAGS_NO_PLAY_TIME: u32 = 0x0000_2000;

    let group = current_group(ctx, master_guid)
        .filter(|group| group.loot_method == loot_method::MASTER)
        .filter(|group| current_master(group) == master_guid)
        .ok_or(LootRefusal::NotMasterLooter)?;
    let entities = ctx.db.game_world_entity();
    let master = entities
        .guid()
        .find(master_guid)
        .ok_or(LootRefusal::LooterUnavailable)?;
    let target = entities
        .guid()
        .find(target_guid)
        .filter(|target| target.is_player())
        .ok_or(LootRefusal::RecipientUnavailable)?;
    if crate::group::active_group_of(ctx, target_guid)
        .is_none_or(|member| member.group_id != group.group_id)
        || (target.map_id, target.instance_id) != (master.map_id, master.instance_id)
        || target.player_flags & PLAYER_FLAGS_NO_PLAY_TIME != 0
    {
        return Err(LootRefusal::LootTagIneligible);
    }
    // Operator requests without a native session still have to pass the corpse access gate.
    let is_object = lyracore_shared::guid::is_gameobject(corpse_guid);
    let open = crate::native::loot::open_source(ctx, master_guid);
    if open.is_some_and(|source| source != corpse_guid) || (open.is_none() && is_object) {
        return Err(LootRefusal::NoLootSource);
    }
    let reach = if is_object {
        let object = ctx
            .db
            .game_gameobject()
            .guid()
            .find(corpse_guid)
            .filter(|object| {
                !object.despawned
                    && (object.map_id, object.instance_id) == (master.map_id, master.instance_id)
            })
            .ok_or(LootRefusal::NoLootSource)?;
        super::LootRewardReach::of_gameobject(&object)
    } else {
        let corpse = entities
            .guid()
            .find(corpse_guid)
            .filter(|source| source.dead && !source.skinned && !source.is_player())
            .filter(|source| {
                (source.map_id, source.instance_id) == (master.map_id, master.instance_id)
            })
            .ok_or(LootRefusal::NoLootSource)?;
        super::corpse_access(ctx, master_guid, corpse_guid)
            .map_err(|_| LootRefusal::NoLootSource)?;
        super::LootRewardReach::of_corpse(ctx, &corpse)
    };
    if !(reach.includes(ctx, &master) || master.dead && reach.includes_corpse_of(ctx, master_guid))
    {
        return Err(LootRefusal::OutOfRange);
    }
    let loot = ctx.db.game_corpse_loot();
    let row = loot
        .by_corpse()
        .filter(&corpse_guid)
        .find(|row| {
            row.slot == loot_slot
                && !row.quest_only
                && (row.reserved_for == 0
                    || (row.reserved_for == target_guid
                        && ctx
                            .db
                            .game_item_template()
                            .entry()
                            .find(row.item_entry)
                            .is_some_and(|item| {
                                item.item_flags & super::ITEM_FLAG_PARTY_LOOT == 0
                            })))
        })
        .ok_or(LootRefusal::NothingToLoot)?;
    super::tag::corpse_eligibility(ctx, target_guid, corpse_guid)?;
    // Never redirect a pending roll or a personal claim through a stale give request.
    if row.withheld || row.count == 0 {
        return Err(LootRefusal::ItemUnavailable);
    }
    crate::items::request_grant_item(
        ctx,
        target_guid,
        row.item_entry,
        row.count,
        Some(row.random_property_id),
    )
    .map_err(|cause| match cause.kind {
        ActionRefusalKind::MissingResource => LootRefusal::RecipientItemNotFound,
        ActionRefusalKind::InventoryFull => LootRefusal::RecipientInventoryFull,
        ActionRefusalKind::DuplicateItem => LootRefusal::UniqueItemHeld,
        _ => LootRefusal::StorageRefused,
    })?;
    row.finish_claim(ctx);
    if !is_object {
        super::refresh_lootable(ctx, corpse_guid);
    }
    crate::native::loot::remove_from_windows(ctx, corpse_guid, loot_slot);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unstored_roll_item_stays_with_a_need_winner_or_one_out_of_the_world() {
        use vote_kind::*;
        assert_eq!(unstored_roll_item_reservee(true, NEED, 7), 7);
        assert_eq!(
            unstored_roll_item_reservee(true, GREED, 7),
            0,
            "a Greed winner with full bags frees the item"
        );
        assert_eq!(unstored_roll_item_reservee(false, NEED, 7), 7);
        assert_eq!(unstored_roll_item_reservee(false, GREED, 7), 7);
    }

    #[test]
    fn a_designee_release_frees_its_rows_unless_its_group_uses_master_loot() {
        use crate::group::loot_method::*;
        assert!(designee_release_frees_rows(None));
        for method in [FFA, ROUND_ROBIN, GROUP, NEED_BEFORE_GREED] {
            assert!(designee_release_frees_rows(Some(method)));
        }
        assert!(!designee_release_frees_rows(Some(MASTER)));
    }

    fn group_mastered_by(leader_guid: u64, master_looter_guid: u64) -> Group {
        Group {
            group_id: 1,
            leader_guid,
            loot_method: crate::group::loot_method::MASTER,
            loot_threshold: 2,
            rr_cursor: 0,
            master_looter_guid,
            group_type: 0,
        }
    }

    #[test]
    fn replacing_a_master_preserves_the_threshold_unless_no_manager_is_online() {
        let mut group = group_mastered_by(1, 2);
        group.loot_threshold = 4;
        set_replacement(&mut group, Some(3));
        assert_eq!(current_master(&group), 3);
        assert_eq!(
            (group.loot_method, group.loot_threshold),
            (loot_method::MASTER, 4)
        );
        set_replacement(&mut group, None);
        assert_eq!(group.master_looter_guid, 0);
        assert_eq!(
            (group.loot_method, group.loot_threshold),
            (loot_method::GROUP, 2)
        );
    }

    #[test]
    fn exhausted_voters_pass_and_receive_a_warning() {
        use lyracore_shared::constants::player_flags::{NO_PLAY_TIME, PARTIAL_PLAY_TIME};
        for vote in [vote_kind::NEED, vote_kind::GREED, vote_kind::PASS] {
            assert_eq!(effective_vote(0, vote), (vote, false));
            assert_eq!(effective_vote(PARTIAL_PLAY_TIME, vote), (vote, false));
            assert_eq!(effective_vote(NO_PLAY_TIME, vote), (vote_kind::PASS, true));
        }
    }

    #[test]
    fn a_late_need_cannot_beat_greed_while_the_roll_awaits_cleanup() {
        let mut ballot = LootRollVote {
            id: 1,
            roll_id: 2,
            voter_guid: 3,
            voted: false,
            vote: vote_kind::PASS,
            rolled: 0,
        };
        let mut on_time = ballot.clone();
        assert!(on_time.cast(vote_kind::GREED, 999, 1_000).is_ok());
        assert!(on_time.cast(vote_kind::NEED, 999, 1_000).is_err());
        assert_eq!(on_time.vote, vote_kind::GREED);
        assert!(ballot.cast(vote_kind::NEED, 1_000, 1_000).is_err());
        assert!(ballot.cast(vote_kind::NEED, 1_001, 1_000).is_err());
        assert!(!ballot.voted);
        assert_eq!(contending_tier(&[on_time.vote, ballot.vote]), vec![0]);
    }

    #[test]
    fn reconnect_uses_remaining_whole_milliseconds_and_skips_expired_rolls() {
        assert_eq!(remaining_roll_ms(60_000_000, 12_345_678), Some(47_654));
        assert_eq!(remaining_roll_ms(1_000, 0), Some(1));
        assert_eq!(remaining_roll_ms(999, 0), None);
        assert_eq!(remaining_roll_ms(0, 10_000), None);
    }

    #[test]
    fn the_giving_master_is_the_chosen_master_else_the_leader() {
        assert_eq!(current_master(&group_mastered_by(1, 2)), 2);
        assert_eq!(current_master(&group_mastered_by(1, 0)), 1);
    }

    #[test]
    fn group_loot_decision_matches_the_threshold_split_matrix() {
        use crate::group::loot_method::*;
        use GroupLootDecision::*;

        assert_eq!(group_loot_decision_for_row(FFA, 0, 2), Ffa);
        assert_eq!(group_loot_decision_for_row(FFA, 6, 2), Ffa);

        assert_eq!(group_loot_decision_for_row(ROUND_ROBIN, 0, 2), Designate);
        assert_eq!(group_loot_decision_for_row(ROUND_ROBIN, 6, 2), Designate);

        assert_eq!(
            group_loot_decision_for_row(GROUP, 1, 2),
            Designate,
            "Poor/Normal (1) is below Uncommon (2)"
        );
        assert_eq!(
            group_loot_decision_for_row(GROUP, 2, 2),
            Roll,
            "exactly at the threshold rolls (inclusive)"
        );
        assert_eq!(
            group_loot_decision_for_row(GROUP, 4, 2),
            Roll,
            "well above the threshold rolls"
        );

        assert_eq!(
            group_loot_decision_for_row(NEED_BEFORE_GREED, 0, 2),
            Designate
        );
        assert_eq!(group_loot_decision_for_row(NEED_BEFORE_GREED, 6, 6), Roll);

        assert_eq!(
            group_loot_decision_for_row(MASTER, 1, 2),
            Ffa,
            "master loot leaves a row below the threshold to every looter"
        );
        assert_eq!(group_loot_decision_for_row(MASTER, 2, 2), Master);
        assert_eq!(group_loot_decision_for_row(MASTER, 6, 2), Master);

        assert_eq!(group_loot_decision_for_row(255, 6, 2), Ffa);
    }

    #[test]
    fn corpse_turns_follow_join_order_and_keep_the_next_nearby_member() {
        let roster = [90, 10, 50];
        let (first, next) = corpse_turn(&roster, &[50, 90], 0).unwrap();
        assert_eq!((first, next), (90, 2));
        // The second member returning cannot take the third member's saved turn.
        assert_eq!(corpse_turn(&roster, &[10, 50, 90], next), Some((50, 0)));
        assert_eq!(corpse_turn(&roster, &[10], next), Some((10, 1)));
        assert_eq!(corpse_turn(&roster, &[], next), None);
    }

    #[test]
    fn advance_rr_cursor_skips_offline_members_and_wraps() {
        assert_eq!(advance_rr_cursor(&[true, true, true], 0), Some((0, 1)));
        assert_eq!(advance_rr_cursor(&[true, true, true], 1), Some((1, 2)));
        assert_eq!(advance_rr_cursor(&[true, true, true], 2), Some((2, 0)));
        assert_eq!(
            advance_rr_cursor(&[true, false, true], 1),
            Some((2, 0)),
            "index 1 is offline, skip to 2"
        );
        assert_eq!(
            advance_rr_cursor(&[true, false, false], 2),
            Some((0, 1)),
            "wraps around to the only online member"
        );
        assert_eq!(advance_rr_cursor(&[false, false], 0), None);
        assert_eq!(
            advance_rr_cursor(&[], 0),
            None,
            "an empty roster never panics"
        );
    }

    #[test]
    fn equal_highest_dice_go_to_the_lowest_voter_guid_in_any_vote_order() {
        let ballot = |id, voter_guid| LootRollVote {
            id,
            roll_id: 2,
            voter_guid,
            voted: true,
            vote: vote_kind::NEED,
            rolled: 0,
        };
        let winner = |cast: [LootRollVote; 3]| {
            let votes = by_voter(cast.into_iter());
            pick_roll_winner(&[50, 50, 50]).map(|first| votes[first].voter_guid)
        };
        assert_eq!(winner([ballot(1, 7), ballot(2, 9), ballot(3, 8)]), Some(7));
        assert_eq!(winner([ballot(3, 8), ballot(2, 9), ballot(1, 7)]), Some(7));
    }

    #[test]
    fn contending_tier_need_beats_greed_and_empty_means_all_passed() {
        use vote_kind::*;
        assert_eq!(contending_tier(&[PASS, GREED, NEED, GREED]), vec![2]);
        assert_eq!(contending_tier(&[NEED, PASS, NEED]), vec![0, 2]);
        assert_eq!(contending_tier(&[PASS, GREED, GREED]), vec![1, 2]);
        assert!(contending_tier(&[PASS, PASS, PASS]).is_empty());
        assert!(contending_tier(&[]).is_empty());
    }

    #[test]
    fn the_first_highest_roll_wins_without_rerolling_lower_votes() {
        assert_eq!(pick_roll_winner(&[50, 99, 12]), Some(1));
        assert_eq!(pick_roll_winner(&[1]), Some(0));
        assert_eq!(pick_roll_winner(&[100, 100]), Some(0));
        assert_eq!(pick_roll_winner(&[50, 90, 90, 10]), Some(1));
        assert!(pick_roll_winner(&[]).is_none());
    }
}
