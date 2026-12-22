use lyracore_shared::quest::{
    allowed_in_raid, share_event_kind, share_result, ShareCandidate, QUEST_FLAG_PARTY_ACCEPT,
};
use spacetimedb::{table, ReducerContext, Table};

use super::{
    accept_deadline, accept_gates, acceptance_gate, apply_accept_effects, character_quest_row,
    game_quest_flags, game_quest_script, game_quest_template, log_full, quest_flags,
    quest_is_complete, AcceptQuestRefusal, QuestTemplate,
};
use crate::game_world_entity;
use crate::online::{is_online, Online};

/// vmangos `QUEST_SHARE_DISTANCE`, in yards between positions, with no bounding radii.
const QUEST_SHARE_DISTANCE: f32 = 14.0;

/// One Quest Share per receiving Character.
#[table(
    accessor = game_quest_share,
    name = "volatile_game_quest_share",
    index(accessor = by_sharer, btree(columns = [sharer_guid]))
)]
pub struct QuestShare {
    #[primary_key]
    pub receiver_guid: u64,
    pub sharer_guid: u64,
    pub quest_entry: u32,
    #[default(0u128)]
    pub connection: u128,
    #[default(0u64)]
    pub offered: u64,
}

crate::outside_table_catalog!(game_quest_share);

crate::character_owned!(delete, fn sweep_delete_game_quest_share(ctx, character_guid) {
    forget_quest_shares(ctx, character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_quest_share(ctx, character_guid, io) {
    table = game_quest_share,
    primary_key = receiver_guid,
});

// Other members own their prompts. The source's deletion sweep must only
// remove the travelling Character's own row, which the payload carries.
pub(crate) fn detach_offers(ctx: &ReducerContext, starter: u64) -> Vec<QuestShare> {
    let shares = ctx.db.game_quest_share();
    let offers: Vec<_> = shares.by_sharer().filter(starter).collect();
    for offer in &offers {
        shares.receiver_guid().delete(offer.receiver_guid);
    }
    offers
}

pub(crate) fn restore_offers(ctx: &ReducerContext, offers: Vec<QuestShare>) {
    for offer in offers {
        ctx.db.game_quest_share().insert(offer);
    }
}

/// vmangos `WorldSession::HandlePushQuestToParty`; unlike it, refuses an unshareable quest.
pub(crate) fn apply_push_quest_to_party(
    ctx: &ReducerContext,
    sender_guid: u64,
    quest_entry: u32,
) -> Result<(), crate::Refusal> {
    if !character_quest_row(ctx, sender_guid, quest_entry).is_some_and(|q| q.is_active()) {
        return Err("you are not on that quest".into());
    }
    if !quest_shareable(ctx, quest_entry) {
        return Err("that quest cannot be shared".into());
    }
    let sender_entity = crate::helpers::live_entity(ctx, sender_guid)
        .map_err(|_| "player not in world".to_string())?;
    let m = crate::group::active_group_of(ctx, sender_guid)
        .ok_or_else(|| "not in a group".to_string())?;
    let tmpl = ctx
        .db
        .game_quest_template()
        .entry()
        .find(quest_entry)
        .ok_or_else(|| format!("no such quest {quest_entry}"))?;
    for member in crate::group::members_of(ctx, m.group_id) {
        let receiver_guid = member.character_guid;
        if receiver_guid == sender_guid {
            continue;
        }
        let receiver = ctx.db.game_world_entity().guid().find(receiver_guid);
        if receiver.is_none() && !is_online(ctx, receiver_guid, Online::SessionOrClaim) {
            continue;
        }
        push_result(ctx, sender_guid, receiver_guid, share_result::SHARING_QUEST);
        let Some(receiver) = receiver else {
            push_result(ctx, sender_guid, receiver_guid, share_result::TOO_FAR);
            continue;
        };
        let result = evaluate_share(ctx, &sender_entity, &tmpl, &receiver);
        if result != share_result::SHARING_QUEST {
            push_result(ctx, sender_guid, receiver_guid, result);
            continue;
        }
        hold_share(
            ctx,
            receiver_guid,
            sender_guid,
            quest_entry,
            share_event_kind::QUEST_SHARE,
        );
    }
    Ok(())
}

/// vmangos `QUEST_FLAGS_PARTY_ACCEPT`: asks the Group on the starter's map; no range applies.
pub(super) fn offer_to_party(ctx: &ReducerContext, starter_guid: u64, tmpl: &QuestTemplate) {
    if quest_flags(ctx, tmpl.entry) & QUEST_FLAG_PARTY_ACCEPT == 0 {
        return;
    }
    let Some(membership) = crate::group::active_group_of(ctx, starter_guid) else {
        return;
    };
    let entities = ctx.db.game_world_entity();
    let Some(starter) = entities.guid().find(starter_guid) else {
        return;
    };
    for member in crate::group::members_of(ctx, membership.group_id) {
        let Some(receiver) = entities
            .guid()
            .find(member.character_guid)
            .filter(|receiver| receiver.guid != starter_guid && same_partition(receiver, &starter))
        else {
            continue;
        };
        match acceptance_gate(ctx, &receiver, tmpl) {
            Err(refusal) => crate::native::quest::take_refused(ctx, receiver.guid, refusal),
            Ok(_) if crate::game_events::quest_offered(ctx, tmpl.entry) => hold_share(
                ctx,
                receiver.guid,
                starter_guid,
                tmpl.entry,
                share_event_kind::QUEST_CONFIRM_ACCEPT,
            ),
            Ok(_) => {}
        }
    }
}

/// An `Err` is the receiver's notice and leaves its quest log and bags unchanged: commit it.
pub(crate) fn confirm_party_accept(
    ctx: &ReducerContext,
    receiver_guid: u64,
    quest_entry: u32,
    verified: Option<(u64, u128, u64)>,
) -> Result<(), AcceptQuestRefusal> {
    let flags = quest_flags(ctx, quest_entry);
    if flags & QUEST_FLAG_PARTY_ACCEPT == 0 {
        return Ok(());
    }
    let Some(share) =
        held_share(ctx, receiver_guid).filter(|share| share.quest_entry == quest_entry)
    else {
        return Ok(());
    };
    let remote = if let Some(proof) = verified {
        if !share.matches_proof(proof) {
            return Ok(());
        }
        true
    } else if ctx
        .db
        .game_world_entity()
        .guid()
        .find(share.sharer_guid)
        .is_none()
    {
        if !crate::native::quest::remote::verify(ctx, &share) {
            take(ctx, receiver_guid);
        }
        return Ok(());
    } else {
        false
    };
    let Some(tmpl) = ctx.db.game_quest_template().entry().find(quest_entry) else {
        return Ok(());
    };
    let subgroup = |guid| {
        crate::group::active_group_of(ctx, guid)
            .map(|member| crate::group::raid_slot_of(&member).subgroup())
    };
    let same_subgroup = subgroup(receiver_guid) == subgroup(share.sharer_guid);
    if !(same_subgroup || allowed_in_raid(tmpl.quest_type, flags))
        || (!remote
            && lyracore_shared::quest::shareable(flags)
            && !super::quest_is_taken(ctx, share.sharer_guid, quest_entry))
    {
        return Ok(());
    }
    let Some(receiver) = ctx.db.game_world_entity().guid().find(receiver_guid) else {
        return Ok(());
    };
    let existing = acceptance_gate(ctx, &receiver, &tmpl).map_err(|refusal| {
        AcceptQuestRefusal::Acceptance {
            refusal,
            min_level: tmpl.min_level,
        }
    })?;
    if !crate::game_events::quest_offered(ctx, quest_entry) {
        return Ok(());
    }
    take(ctx, receiver_guid);
    if log_full(ctx, receiver_guid, existing.as_ref()) {
        return Err(AcceptQuestRefusal::LogFull);
    }
    let deadline_micros = accept_deadline(ctx, &tmpl);
    // vmangos `HandleQuestConfirmAccept` runs no giver script and no start spell.
    apply_accept_effects(
        ctx,
        receiver_guid,
        quest_entry,
        &tmpl,
        existing,
        deadline_micros,
        None,
    )?;
    Ok(())
}

fn evaluate_share(
    ctx: &ReducerContext,
    sender: &crate::WorldEntity,
    tmpl: &QuestTemplate,
    member: &crate::WorldEntity,
) -> u8 {
    let existing = character_quest_row(ctx, member.guid, tmpl.entry);
    let on_quest = existing.as_ref().is_some_and(|q| q.is_active());
    lyracore_shared::quest::share_result(ShareCandidate {
        same_partition: same_partition(member, sender),
        in_range: within_share_distance(ctx, member, sender),
        on_quest,
        finished: existing.as_ref().is_some_and(|q| {
            (q.rewarded && !tmpl.repeatable) || (q.is_active() && quest_is_complete(ctx, q))
        }),
        log_full: log_full(ctx, member.guid, None),
        gates_ok: accept_gates(ctx, member, tmpl).is_ok(),
        holds_quest_share: held_share(ctx, member.guid).is_some(),
    })
}

fn same_partition(a: &crate::WorldEntity, b: &crate::WorldEntity) -> bool {
    a.map_id == b.map_id && a.instance_id == b.instance_id
}

fn within_share_distance(
    ctx: &ReducerContext,
    a: &crate::WorldEntity,
    b: &crate::WorldEntity,
) -> bool {
    crate::world::distance_sq(ctx, a, b) < QUEST_SHARE_DISTANCE * QUEST_SHARE_DISTANCE
}

/// vmangos `Player::AddQuest` copies only whole seconds from a player giver.
/// Less than a second means due now, since a zero deadline would disable expiry.
pub(super) fn inherited_deadline(now: i64, sharer_deadline: i64) -> i64 {
    let seconds = sharer_deadline.saturating_sub(now).max(0) / 1_000_000;
    now + seconds * 1_000_000
}

/// vmangos `Player::CanShareQuest`: a shareable quest the sharer is on.
pub(super) fn can_share(ctx: &ReducerContext, sharer_guid: u64, quest_entry: u32) -> bool {
    quest_shareable(ctx, quest_entry)
        && character_quest_row(ctx, sharer_guid, quest_entry).is_some_and(|q| q.is_active())
}

/// The script test is Deliberate Deviation `share_starts_no_acceptance_script`, quest_sharing.toml.
fn quest_shareable(ctx: &ReducerContext, quest_entry: u32) -> bool {
    ctx.db
        .game_quest_flags()
        .quest_entry()
        .find(quest_entry)
        .is_some_and(|quest| lyracore_shared::quest::shareable(quest.flags))
        && !ctx
            .db
            .game_quest_script()
            .quest_entry()
            .find(quest_entry)
            .is_some_and(|scripts| scripts.start_script_credits)
}

pub(super) fn require_quest_share(
    ctx: &ReducerContext,
    receiver_guid: u64,
    sharer_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    held_share(ctx, receiver_guid)
        .filter(|share| share.names(sharer_guid, quest_entry))
        .map(|_| ())
        .ok_or_else(|| "no party member shared that quest".to_string())
}

/// vmangos accept step for a Quest Share of this quest, whoever the giver is. Sends the sharer
/// ACCEPT_QUEST, or TOO_FAR and refuses at 14 yards or more; refuses sending nothing when the
/// sharer is not on the receiver's map. Leaves the share held.
pub(super) fn reach_sharer(
    ctx: &ReducerContext,
    receiver: &crate::WorldEntity,
    quest_entry: u32,
) -> Result<(), String> {
    let Some(share) =
        held_share(ctx, receiver.guid).filter(|share| share.quest_entry == quest_entry)
    else {
        return Ok(());
    };
    let sharer = ctx
        .db
        .game_world_entity()
        .guid()
        .find(share.sharer_guid)
        .filter(|sharer| same_partition(receiver, sharer))
        .ok_or("the party member who shared that quest is not here")?;
    if !within_share_distance(ctx, receiver, &sharer) {
        push_result(ctx, share.sharer_guid, receiver.guid, share_result::TOO_FAR);
        return Err("the party member who shared that quest is too far away".to_string());
    }
    push_result(
        ctx,
        share.sharer_guid,
        receiver.guid,
        share_result::ACCEPT_QUEST,
    );
    Ok(())
}

/// Ends the receiver's Quest Share after an accept.
pub(super) fn settle_on_accept(ctx: &ReducerContext, receiver_guid: u64) {
    take(ctx, receiver_guid);
}

/// Ends a Quest Share after a refused accept that changed no quest log or bags; true: commit.
pub(crate) fn end_after_refused_accept(ctx: &ReducerContext, receiver_guid: u64) -> bool {
    take(ctx, receiver_guid).is_some()
}

/// vmangos `WorldSession::HandleQuestPushResult`: relays the receiver's answer to its sharer.
pub(crate) fn answer_quest_share(ctx: &ReducerContext, receiver_guid: u64, answer: u8) {
    if let Some(share) = take(ctx, receiver_guid) {
        if !crate::native::quest::remote::answer(ctx, &share, answer) {
            push_result(ctx, share.sharer_guid, receiver_guid, answer);
        }
    }
}

/// Ends every Quest Share the Character holds or gave.
pub(crate) fn forget_quest_shares(ctx: &ReducerContext, character_guid: u64) {
    let shares = ctx.db.game_quest_share();
    shares.receiver_guid().delete(character_guid);
    for share in shares
        .by_sharer()
        .filter(character_guid)
        .collect::<Vec<_>>()
    {
        shares.receiver_guid().delete(share.receiver_guid);
    }
}

impl QuestShare {
    pub(crate) fn matches_proof(&self, proof: (u64, u128, u64)) -> bool {
        self.connection != 0 && (self.sharer_guid, self.connection, self.offered) == proof
    }

    fn names(&self, sharer_guid: u64, quest_entry: u32) -> bool {
        self.sharer_guid == sharer_guid && self.quest_entry == quest_entry
    }
}

/// The receiver's Quest Share while its sharer is still in the receiver's group.
fn held_share(ctx: &ReducerContext, receiver_guid: u64) -> Option<QuestShare> {
    let share = ctx
        .db
        .game_quest_share()
        .receiver_guid()
        .find(receiver_guid)?;
    let group_of = |guid| crate::group::active_group_of(ctx, guid).map(|member| member.group_id);
    let grouped = group_of(receiver_guid).is_some_and(|id| group_of(share.sharer_guid) == Some(id));
    grouped.then_some(share)
}

pub(crate) fn discard_remote(
    ctx: &ReducerContext,
    receiver: u64,
    quest: u32,
    proof: (u64, u128, u64),
) {
    if held_share(ctx, receiver)
        .is_some_and(|share| share.quest_entry == quest && share.matches_proof(proof))
    {
        take(ctx, receiver);
    }
}

fn take(ctx: &ReducerContext, receiver_guid: u64) -> Option<QuestShare> {
    let shares = ctx.db.game_quest_share();
    let share = shares.receiver_guid().find(receiver_guid)?;
    shares.receiver_guid().delete(receiver_guid);
    Some(share)
}

/// Replaces the receiver's Quest Share and sends it the window `kind` names.
fn hold_share(
    ctx: &ReducerContext,
    receiver_guid: u64,
    sharer_guid: u64,
    quest_entry: u32,
    kind: u8,
) {
    let shares = ctx.db.game_quest_share();
    shares.receiver_guid().delete(receiver_guid);
    shares.insert(QuestShare {
        receiver_guid,
        sharer_guid,
        quest_entry,
        connection: crate::native::world_session(ctx, sharer_guid)
            .map_or(0, |s| s.connection_id.to_u128()),
        offered: crate::time::now_micros(ctx),
    });
    crate::group::push_event(
        ctx,
        receiver_guid,
        kind,
        sharer_guid,
        quest_entry.to_string(),
    );
}

fn push_result(ctx: &ReducerContext, sharer_guid: u64, receiver_guid: u64, result: u8) {
    crate::group::push_event(
        ctx,
        sharer_guid,
        share_event_kind::QUEST_PUSH_RESULT,
        receiver_guid,
        result.to_string(),
    );
}

#[cfg(test)]
mod tests {
    use super::{inherited_deadline, QuestShare};

    #[test]
    fn a_shared_timer_with_less_than_a_second_left_is_due_now() {
        let now = 10_250_000;
        assert_eq!(inherited_deadline(now, now + 1_000_000), now + 1_000_000);
        assert_eq!(inherited_deadline(now, now + 999_999), now);
        assert_eq!(inherited_deadline(now, now), now);
        assert_eq!(inherited_deadline(now, now - 1), now);
    }

    #[test]
    fn a_quest_share_admits_only_its_sharer_and_quest() {
        let share = QuestShare {
            receiver_guid: 2,
            sharer_guid: 1,
            quest_entry: 100,
            connection: 42,
            offered: 15,
        };
        assert!(share.matches_proof((1, 42, 15)));
        assert!(!share.matches_proof((2, 42, 15)));
        assert!(!share.matches_proof((1, 43, 15)));
        assert!(!share.matches_proof((1, 42, 14)));
        assert!(share.names(1, 100));
        assert!(!share.names(1, 101));
        assert!(!share.names(3, 100));
    }
}
