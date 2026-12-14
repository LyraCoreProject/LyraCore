use std::collections::BTreeSet;

use spacetimedb::{
    reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration, Timestamp,
};

use lyracore_shared::constants::go_type;
use lyracore_shared::faction::team_for_race;
use lyracore_shared::group::{GroupKind, GROUP_MAX_MEMBERS};
use lyracore_shared::meeting_stone::{
    encode_queue, event_kind, queue_status, realm_op, MeetingStoneRefusal,
};

mod matching;

use matching::{formation, next_stone_add, open_party_roles};

use crate::game_group;
use crate::group::{GroupAction, JoinPlan, JoinTarget};
use crate::online::{is_online, Online};

const REMINDER_INTERVAL_MICROS: i64 = 5 * 60 * 1_000_000;

const REMINDER_TICK_MICROS: i64 = 5_000_000;

#[table(accessor = game_meeting_stone)]
pub struct MeetingStone {
    #[primary_key]
    pub entry: u32,
    pub min_level: u32,
    pub max_level: u32,
    pub area_id: u32,
}

#[table(
    accessor = game_meeting_stone_seeker,
    index(accessor = by_bucket, btree(columns = [area_id, team])),
    index(accessor = by_group, btree(columns = [group_id]))
)]
pub struct MeetingStoneSeeker {
    #[primary_key]
    pub character_guid: u64,
    pub area_id: u32,
    pub team: u32,
    pub class: u8,
    pub group_id: u64,
    pub queued_at: Timestamp,
    /// 0..=2 until the matchmaking timeout, then class roles.
    #[default(255u8)]
    pub talent_tree: u8,
}

#[table(
    accessor = game_meeting_stone_party,
    index(accessor = by_bucket, btree(columns = [area_id, team])),
    index(accessor = by_reminder, btree(columns = [next_reminder_at]))
)]
pub struct MeetingStoneParty {
    #[primary_key]
    pub group_id: u64,
    pub area_id: u32,
    pub team: u32,
    pub queued_at: Timestamp,
    pub next_reminder_at: Timestamp,
    #[default(0u32)]
    pub original_area: u32,
    #[default(0u32)]
    pub original_team: u32,
}

#[table(accessor = game_meeting_stone_reminder_schedule, scheduled(remind_queued_parties))]
pub struct MeetingStoneReminderSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bucket {
    area_id: u32,
    team: u32,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeekerFacts {
    pub character_guid: u64,
    pub race: u8,
    pub class: u8,
}

fn refused(refusal: MeetingStoneRefusal, detail: &str) -> String {
    let tag = refusal.as_tag();
    spacetimedb::log::info!("meeting stone refused {tag}: {detail}");
    tag.to_string()
}

#[reducer]
pub fn gw_admit_meeting_stone(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    go_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let actor_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    let outcome = if request_actor.ownership.is_none() {
        Err(MeetingStoneRefusal::ActorUnavailable)
    } else {
        admit(ctx, actor_guid, go_guid).map(|_| ())
    };
    outcome.map_err(|refusal| {
        refused(
            refusal,
            &format!("admission of {actor_guid} at gameobject {go_guid}"),
        )
    })
}

pub(crate) fn admit(
    ctx: &ReducerContext,
    actor_guid: u64,
    go_guid: u64,
) -> Result<u32, MeetingStoneRefusal> {
    if crate::taxi::is_in_flight(ctx, actor_guid) {
        return Err(MeetingStoneRefusal::ActorUnavailable);
    }
    let (_, template) = crate::gameobject::usable_go(ctx, actor_guid, go_guid)
        .map_err(|refusal| gate_refusal(refusal.kind))?;
    if template.type_id != go_type::MEETINGSTONE {
        return Err(MeetingStoneRefusal::NotAMeetingStone);
    }
    let stone = ctx
        .db
        .game_meeting_stone()
        .entry()
        .find(template.entry)
        .ok_or(MeetingStoneRefusal::NotAMeetingStone)?;
    Ok(stone.area_id)
}

fn gate_refusal(kind: crate::actor::ActionRefusalKind) -> MeetingStoneRefusal {
    use crate::actor::ActionRefusalKind;
    match kind {
        ActionRefusalKind::MissingTarget => MeetingStoneRefusal::NotAMeetingStone,
        ActionRefusalKind::OtherPartition => MeetingStoneRefusal::OtherPartition,
        ActionRefusalKind::OutOfRange => MeetingStoneRefusal::OutOfRange,
        _ => MeetingStoneRefusal::ActorUnavailable,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Membership {
    leads: bool,
    kind: GroupKind,
    members: usize,
}

fn party_join_gate(membership: Membership) -> Result<(), MeetingStoneRefusal> {
    if !membership.leads {
        return Err(MeetingStoneRefusal::NotLeader);
    }
    if membership.kind == GroupKind::Raid {
        return Err(MeetingStoneRefusal::RaidGroup);
    }
    if membership.members >= GROUP_MAX_MEMBERS {
        return Err(MeetingStoneRefusal::PartyFull);
    }
    Ok(())
}

pub(crate) enum StoneOpError {
    Refused(MeetingStoneRefusal),
    Invalid(String),
}

impl From<MeetingStoneRefusal> for StoneOpError {
    fn from(refusal: MeetingStoneRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<crate::group::GroupOpError> for StoneOpError {
    fn from(error: crate::group::GroupOpError) -> Self {
        Self::Invalid(format!("{error:?}"))
    }
}

#[reducer]
pub fn realm_meeting_stone_op(
    ctx: &ReducerContext,
    op: u8,
    request_actor: crate::account_ownership::SessionActor,
    area_id: u32,
    seekers: Vec<SeekerFacts>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let actor_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    if seekers.len() > GROUP_MAX_MEMBERS {
        return Err(format!(
            "meeting stone op carries {} seeker facts, more than a party holds",
            seekers.len()
        ));
    }
    let outcome = if request_actor.ownership.is_none() {
        Err(MeetingStoneRefusal::ActorUnavailable.into())
    } else {
        match op {
            realm_op::JOIN => join(ctx, actor_guid, area_id, &seekers),
            realm_op::LEAVE => leave(ctx, actor_guid),
            other => return Err(format!("unknown meeting stone op {other}")),
        }
    };
    outcome.map_err(|error| match error {
        StoneOpError::Refused(refusal) => refused(
            refusal,
            &format!("op {op} for {actor_guid}, area {area_id}"),
        ),
        StoneOpError::Invalid(reason) => {
            spacetimedb::log::error!("meeting stone op {op} for {actor_guid} failed: {reason}");
            reason
        }
    })
}

pub(crate) fn talent_tree(ctx: &ReducerContext, guid: u64) -> Option<u8> {
    use crate::talent::{game_character_talent, game_talent, game_talent_tab};
    let player = crate::helpers::character_by_guid(ctx, guid)?;
    let mut points = [0u32; 3];
    for row in ctx.db.game_character_talent().by_character().filter(guid) {
        let Some(talent) = ctx.db.game_talent().talent_id().find(row.talent_id) else {
            continue;
        };
        let Some(tab) = ctx.db.game_talent_tab().tab_id().find(talent.tab_id) else {
            continue;
        };
        if let Some(total) = points.get_mut(usize::from(tab.order_index)) {
            *total += u32::from(row.rank);
        }
    }
    Some(matching::preferred_tree(player.class, player.level, points))
}

fn match_delay(ctx: &ReducerContext) -> i64 {
    crate::package_config::config_row(ctx, "lfg", "LFG.MatchmakingTimer")
        .and_then(|row| row.value.parse::<u32>().ok())
        .map_or(600, i64::from)
        * 1_000_000
}

pub(crate) fn join(
    ctx: &ReducerContext,
    actor_guid: u64,
    area_id: u32,
    seekers: &[SeekerFacts],
) -> Result<(), StoneOpError> {
    join_with_tree(ctx, actor_guid, area_id, seekers, None)
}

pub(crate) fn join_with_tree(
    ctx: &ReducerContext,
    actor_guid: u64,
    area_id: u32,
    seekers: &[SeekerFacts],
    tree: Option<u8>,
) -> Result<(), StoneOpError> {
    if area_id == 0 {
        return Err(MeetingStoneRefusal::UnknownArea.into());
    }
    let actor = seekers
        .iter()
        .find(|facts| facts.character_guid == actor_guid)
        .ok_or_else(|| {
            StoneOpError::Invalid(format!("seeker facts omit the actor {actor_guid}"))
        })?;
    let bucket = Bucket {
        area_id,
        team: team_for_race(actor.race),
    };
    if let Some((group, members)) = crate::group::group_with_members(ctx, actor_guid)? {
        party_join_gate(Membership {
            leads: group.leader_guid == actor_guid,
            kind: crate::group::group_kind_of(&group),
            members: members.len(),
        })?;
        let class_of = |guid: u64| {
            seekers
                .iter()
                .find(|facts| facts.character_guid == guid)
                .map_or(0, |facts| facts.class)
        };
        let members: Vec<(u64, u8)> = members
            .iter()
            .map(|member| (member.character_guid, class_of(member.character_guid)))
            .collect();
        let next_reminder_at = first_reminder_at(ctx).map_err(StoneOpError::Invalid)?;
        queue_party(ctx, group.group_id, bucket, &members, next_reminder_at);
    } else {
        upsert_seeker(ctx, actor_guid, bucket, actor.class, 0);
        if crate::package_config::enabled(ctx, "lfg", "LFG.Matchmaking") && match_delay(ctx) > 0 {
            if let Some(tree) = tree.or_else(|| talent_tree(ctx, actor_guid)) {
                let seekers = ctx.db.game_meeting_stone_seeker();
                if let Some(mut seeker) = seekers.character_guid().find(actor_guid) {
                    seeker.talent_tree = tree;
                    seekers.character_guid().update(seeker);
                }
            }
        }
        push_queue(ctx, actor_guid, area_id, queue_status::JOINED_QUEUE);
    }
    match_bucket(ctx, bucket).map_err(StoneOpError::Invalid)
}

fn first_reminder_at(ctx: &ReducerContext) -> Result<Timestamp, String> {
    crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(REMINDER_INTERVAL_MICROS))
        .ok_or_else(|| "reminder time overflow".to_string())
}

fn queue_party(
    ctx: &ReducerContext,
    group_id: u64,
    bucket: Bucket,
    members: &[(u64, u8)],
    next_reminder_at: Timestamp,
) {
    let row = MeetingStoneParty {
        group_id,
        area_id: bucket.area_id,
        team: bucket.team,
        queued_at: crate::time::now(ctx),
        next_reminder_at,
        original_area: bucket.area_id,
        original_team: bucket.team,
    };
    let parties = ctx.db.game_meeting_stone_party();
    if parties.group_id().find(group_id).is_some() {
        parties.group_id().update(row);
    } else {
        parties.insert(row);
    }
    let seeker_rows = ctx.db.game_meeting_stone_seeker();
    let departed: Vec<u64> = seeker_rows
        .by_group()
        .filter(group_id)
        .map(|seeker| seeker.character_guid)
        .filter(|guid| !members.iter().any(|(member, _)| member == guid))
        .collect();
    for guid in departed {
        seeker_rows.character_guid().delete(guid);
    }
    for &(guid, class) in members {
        upsert_seeker(ctx, guid, bucket, class, group_id);
    }
    for &(guid, _) in members {
        push_queue(ctx, guid, bucket.area_id, queue_status::JOINED_QUEUE);
    }
}

// LFGQueue keeps independent player and group maps. A party can queue
// even when every member already has a solo reservation in another area.
fn keep_solo(existing_group: Option<u64>, joining_group: u64) -> bool {
    joining_group != 0 && existing_group == Some(0)
}

fn upsert_seeker(
    ctx: &ReducerContext,
    character_guid: u64,
    bucket: Bucket,
    class: u8,
    group_id: u64,
) {
    let row = MeetingStoneSeeker {
        talent_tree: u8::MAX,
        character_guid,
        area_id: bucket.area_id,
        team: bucket.team,
        class,
        group_id,
        queued_at: crate::time::now(ctx),
    };
    let seekers = ctx.db.game_meeting_stone_seeker();
    let existing = seekers.character_guid().find(character_guid);
    if keep_solo(existing.as_ref().map(|row| row.group_id), group_id) {
        return;
    }
    if existing.is_some() {
        seekers.character_guid().update(row);
    } else {
        seekers.insert(row);
    }
}

fn push_queue(ctx: &ReducerContext, recipient_guid: u64, area_id: u32, status: u8) {
    crate::group::push_event(
        ctx,
        recipient_guid,
        event_kind::QUEUE,
        0,
        encode_queue(area_id, status),
    );
}

fn push_to_each(ctx: &ReducerContext, recipients: &[u64], kind: u8, other_guid: u64) {
    for &recipient in recipients {
        crate::group::push_event(ctx, recipient, kind, other_guid, String::new());
    }
}

fn member_guids(ctx: &ReducerContext, group_id: u64) -> Vec<u64> {
    let mut members = crate::group::members_of(ctx, group_id);
    members.sort_unstable_by_key(|member| member.id);
    members
        .into_iter()
        .map(|member| member.character_guid)
        .collect()
}

pub(crate) fn leave(ctx: &ReducerContext, actor_guid: u64) -> Result<(), StoneOpError> {
    let Some((group, _)) = crate::group::group_with_members(ctx, actor_guid)? else {
        let seekers = ctx.db.game_meeting_stone_seeker();
        if seekers.character_guid().find(actor_guid).is_some() {
            seekers.character_guid().delete(actor_guid);
            push_queue(ctx, actor_guid, 0, queue_status::LEAVE_QUEUE);
        }
        return Ok(());
    };
    let queued = ctx
        .db
        .game_meeting_stone_party()
        .group_id()
        .find(group.group_id)
        .is_some();
    if group.leader_guid == actor_guid && queued {
        dequeue_party(ctx, group.group_id, queue_status::LEAVE_QUEUE);
    } else {
        push_queue(ctx, actor_guid, 0, queue_status::NONE);
    }
    Ok(())
}

fn dequeue_party(ctx: &ReducerContext, group_id: u64, status: u8) {
    if ctx
        .db
        .game_meeting_stone_party()
        .group_id()
        .find(group_id)
        .is_none()
    {
        return;
    }
    for guid in member_guids(ctx, group_id) {
        push_queue(ctx, guid, 0, status);
    }
    dequeue_party_rows(ctx, group_id);
}

fn dequeue_party_rows(ctx: &ReducerContext, group_id: u64) {
    ctx.db
        .game_meeting_stone_party()
        .group_id()
        .delete(group_id);
    let seekers = ctx.db.game_meeting_stone_seeker();
    let guids: Vec<u64> = seekers
        .by_group()
        .filter(group_id)
        .map(|seeker| seeker.character_guid)
        .collect();
    for guid in guids {
        seekers.character_guid().delete(guid);
    }
}

fn complete_party(ctx: &ReducerContext, group_id: u64) {
    let members = member_guids(ctx, group_id);
    push_to_each(ctx, &members, event_kind::COMPLETE, 0);
    for &guid in &members {
        push_queue(ctx, guid, 0, queue_status::NONE);
    }
    dequeue_party_rows(ctx, group_id);
}

fn match_bucket(ctx: &ReducerContext, bucket: Bucket) -> Result<(), String> {
    loop {
        let (mut solos, parties) = read_bucket(ctx, bucket);
        for party in &parties {
            fill_party(ctx, party, &mut solos)?;
        }
        let Some((leader, member)) = formation(&solos) else {
            return Ok(());
        };
        // LFGQueue::Update only lets the first solo in the Realm start a group.
        // Existing parties can still fill from their own area and team.
        if ctx
            .db
            .game_meeting_stone_seeker()
            .by_group()
            .filter(0u64)
            .any(|other| other.character_guid < leader.character_guid)
        {
            return Ok(());
        }
        form_party(ctx, bucket, leader, member)?;
    }
}

fn read_bucket(
    ctx: &ReducerContext,
    bucket: Bucket,
) -> (Vec<MeetingStoneSeeker>, Vec<MeetingStoneParty>) {
    let seekers = ctx.db.game_meeting_stone_seeker();
    let rows: Vec<MeetingStoneSeeker> = seekers
        .by_bucket()
        .filter((bucket.area_id, bucket.team))
        .collect();
    let mut solos = Vec::new();
    for seeker in rows {
        if seeker.group_id != 0 {
            continue;
        } else if is_online(ctx, seeker.character_guid, Online::SessionOrClaim) {
            solos.push(seeker);
        } else if crate::peer::world_shard(ctx).is_none()
            || !crate::native::realm_party::has_world_session_in_realm(ctx, seeker.character_guid)
        {
            seekers.character_guid().delete(seeker.character_guid);
        }
    }
    let mut parties: Vec<MeetingStoneParty> = ctx
        .db
        .game_meeting_stone_party()
        .by_bucket()
        .filter((bucket.area_id, bucket.team))
        .filter(|party| {
            // Raid admission is checked at JOIN. Conversion keeps the queued group.
            if ctx
                .db
                .game_group()
                .group_id()
                .find(party.group_id)
                .is_some()
            {
                return true;
            }
            dequeue_party_rows(ctx, party.group_id);
            false
        })
        .collect();
    parties.sort_unstable_by_key(|party| party.group_id);
    (solos, parties)
}

fn fill_party(
    ctx: &ReducerContext,
    party: &MeetingStoneParty,
    solos: &mut Vec<MeetingStoneSeeker>,
) -> Result<(), String> {
    let bucket = Bucket {
        area_id: party.area_id,
        team: party.team,
    };
    loop {
        let members = member_guids(ctx, party.group_id);
        if members.len() >= GROUP_MAX_MEMBERS {
            complete_party(ctx, party.group_id);
            return Ok(());
        }
        let specialized = crate::package_config::enabled(ctx, "lfg", "LFG.Matchmaking");
        let classes: Vec<_> = members
            .iter()
            .map(|&guid| {
                let tree = if specialized && is_online(ctx, guid, Online::SessionOrClaim) {
                    if crate::peer::world_shard(ctx).is_some() {
                        crate::native::member_stats::party_tree(ctx, guid)
                    } else {
                        talent_tree(ctx, guid)
                    }
                } else {
                    None
                };
                (
                    party_class(ctx, guid, party.group_id),
                    tree.unwrap_or(u8::MAX),
                )
            })
            .collect();
        let Some(pick) = next_stone_add(open_party_roles(&classes), solos) else {
            return Ok(());
        };
        let joiner = solos.remove(pick);
        // FindRoleToGroup consumes the reservation even if the subsequent
        // AddMember sees an existing member and declines the duplicate.
        if members.contains(&joiner.character_guid) {
            ctx.db
                .game_meeting_stone_seeker()
                .character_guid()
                .delete(joiner.character_guid);
            upsert_seeker(
                ctx,
                joiner.character_guid,
                bucket,
                joiner.class,
                party.group_id,
            );
            continue;
        }
        let plan = plan_stone_add(ctx, &joiner, JoinTarget::Group(party.group_id))?;
        push_to_each(
            ctx,
            &members,
            event_kind::MEMBER_ADDED,
            joiner.character_guid,
        );
        stone_add(ctx, &joiner, plan)?;
        upsert_seeker(
            ctx,
            joiner.character_guid,
            bucket,
            joiner.class,
            party.group_id,
        );
    }
}

fn party_class(ctx: &ReducerContext, guid: u64, group_id: u64) -> u8 {
    ctx.db
        .game_meeting_stone_seeker()
        .character_guid()
        .find(guid)
        .filter(|seeker| seeker.group_id == group_id || seeker.group_id == 0)
        .map_or_else(
            || {
                use crate::native::realm_party::game_party_character;
                ctx.db
                    .game_party_character()
                    .guid()
                    .find(guid)
                    .map(|member| member.class)
                    .or_else(|| {
                        crate::helpers::character_by_guid(ctx, guid).map(|member| member.class)
                    })
                    .unwrap_or(0)
            },
            |seeker| seeker.class,
        )
}

fn form_party(
    ctx: &ReducerContext,
    bucket: Bucket,
    leader: &MeetingStoneSeeker,
    member: &MeetingStoneSeeker,
) -> Result<(), String> {
    let plan = plan_stone_add(
        ctx,
        member,
        JoinTarget::NewParty {
            leader_guid: leader.character_guid,
        },
    )?;
    let next_reminder_at = first_reminder_at(ctx)?;
    crate::group::push_event(
        ctx,
        leader.character_guid,
        event_kind::MEMBER_ADDED,
        member.character_guid,
        String::new(),
    );
    ctx.db
        .game_meeting_stone_seeker()
        .character_guid()
        .delete(leader.character_guid);
    let group_id = stone_add(ctx, member, plan)?;
    // LFGMgr::AddToQueue consults the leader's active party after creation.
    let active = crate::group::group_of(ctx, leader.character_guid);
    if let Some(active) = active.filter(|row| row.group_id != group_id) {
        if ctx
            .db
            .game_group()
            .group_id()
            .find(active.group_id)
            .is_some_and(|group| group.leader_guid == leader.character_guid)
        {
            let members = member_guids(ctx, active.group_id)
                .into_iter()
                .map(|guid| {
                    let class = if guid == leader.character_guid {
                        leader.class
                    } else {
                        party_class(ctx, guid, active.group_id)
                    };
                    (guid, class)
                })
                .collect::<Vec<_>>();
            queue_party(ctx, active.group_id, bucket, &members, next_reminder_at);
        }
        return Ok(());
    }
    queue_party(
        ctx,
        group_id,
        bucket,
        &[
            (leader.character_guid, leader.class),
            (member.character_guid, member.class),
        ],
        next_reminder_at,
    );
    Ok(())
}

fn plan_stone_add(
    ctx: &ReducerContext,
    joiner: &MeetingStoneSeeker,
    target: JoinTarget,
) -> Result<JoinPlan, String> {
    crate::group::plan_stone_join(ctx, joiner.character_guid, target).map_err(|error| {
        format!(
            "stone add of {} to {target:?} failed: {error:?}",
            joiner.character_guid
        )
    })
}

fn stone_add(
    ctx: &ReducerContext,
    joiner: &MeetingStoneSeeker,
    plan: JoinPlan,
) -> Result<u64, String> {
    ctx.db
        .game_meeting_stone_seeker()
        .character_guid()
        .delete(joiner.character_guid);
    let plane = if crate::peer::world_shard(ctx).is_some() {
        crate::group::Plane::RealmShard
    } else {
        crate::group::Plane::Shard
    };
    crate::group::apply_action(
        ctx,
        plane,
        joiner.character_guid,
        GroupAction::StoneAdd(plan),
    )
    .map_err(|error| error.to_string())?;
    let added = crate::group::memberships(ctx, joiner.character_guid).max_by_key(|row| row.id);
    if added.as_ref().map(|row| row.id)
        == crate::group::group_of(ctx, joiner.character_guid).map(|row| row.id)
    {
        crate::native::party::roster(ctx, joiner.character_guid, true);
    }
    added
        .map(|member| member.group_id)
        .ok_or_else(|| format!("stone add left {} outside a group", joiner.character_guid))
}

// vMaNGOS LFGMgr::UpdateGroup replaces the matching entry with default area,
// team and timer, even for a manual fifth member (playerCount defaults to zero).
// Keep the original area for status packets even if all members queued solo.
fn original_bucket(ctx: &ReducerContext, party: &MeetingStoneParty) -> Option<Bucket> {
    if party.original_area != 0 {
        return Some(Bucket {
            area_id: party.original_area,
            team: party.original_team,
        });
    }
    // Parties queued before the original area was stored have member rows.
    let member = ctx
        .db
        .game_meeting_stone_seeker()
        .by_group()
        .filter(party.group_id)
        .next()?;
    Some(Bucket {
        area_id: member.area_id,
        team: member.team,
    })
}

fn queued_party(ctx: &ReducerContext, guid: u64) -> Option<(u64, Bucket)> {
    let group = crate::group::group_of(ctx, guid)?;
    let party = ctx
        .db
        .game_meeting_stone_party()
        .group_id()
        .find(group.group_id)?;
    Some((group.group_id, original_bucket(ctx, &party)?))
}

pub(crate) fn party_area(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    queued_party(ctx, guid).map(|(_, bucket)| bucket.area_id)
}

fn reset_party_matching(ctx: &ReducerContext, group_id: u64) -> Option<Bucket> {
    let parties = ctx.db.game_meeting_stone_party();
    let party = parties.group_id().find(group_id)?;
    let bucket = original_bucket(ctx, &party)?;
    parties.group_id().update(MeetingStoneParty {
        area_id: 0,
        team: 0,
        original_area: bucket.area_id,
        original_team: bucket.team,
        next_reminder_at: crate::time::now(ctx),
        ..party
    });
    Some(bucket)
}

pub(crate) fn party_joined(ctx: &ReducerContext, group_id: u64, character_guid: u64, class: u8) {
    if let Some(bucket) = reset_party_matching(ctx, group_id) {
        upsert_seeker(ctx, character_guid, bucket, class, group_id);
    }
}

pub(crate) fn party_left(ctx: &ReducerContext, group_id: u64, guid: u64, leader_changed: bool) {
    // Both uninvite handlers call Player::RemoveFromGroup with GROUP_LEAVE.
    let Some(bucket) = reset_party_matching(ctx, group_id) else {
        return;
    };
    let seekers = ctx.db.game_meeting_stone_seeker();
    if seekers
        .character_guid()
        .find(guid)
        .is_some_and(|row| row.group_id == group_id)
    {
        seekers.character_guid().delete(guid);
    }
    let online = is_online(ctx, guid, Online::SessionOrClaim);
    if online {
        push_queue(ctx, guid, 0, queue_status::NONE);
    }
    if leader_changed {
        dequeue_party(ctx, group_id, queue_status::LEAVE_QUEUE);
    } else if online {
        for rest in member_guids(ctx, group_id) {
            push_queue(
                ctx,
                rest,
                bucket.area_id,
                queue_status::PARTY_MEMBER_LEFT_LFG,
            );
        }
    }
}

pub(crate) fn party_disbanded(ctx: &ReducerContext, group_id: u64, former_members: &[u64]) {
    if ctx
        .db
        .game_meeting_stone_party()
        .group_id()
        .find(group_id)
        .is_none()
    {
        return;
    }
    for &guid in former_members {
        push_queue(ctx, guid, 0, queue_status::NONE);
    }
    dequeue_party_rows(ctx, group_id);
}

// Leaving, disconnecting or moving to a party can unblock a different area.
// Retry on the Realm's existing tick, outside the departing player's transaction.
// Restrict both reads to indexed queue entries. Never rely on index iteration order.
fn ready_bucket(ctx: &ReducerContext) -> Option<Bucket> {
    let seekers = ctx.db.game_meeting_stone_seeker();
    if seekers.count() < GROUP_MAX_MEMBERS as u64 {
        return None;
    }
    let leader = seekers
        .by_group()
        .filter(0u64)
        .min_by_key(|row| row.character_guid)?;
    let bucket = Bucket {
        area_id: leader.area_id,
        team: leader.team,
    };
    seekers
        .by_bucket()
        .filter((bucket.area_id, bucket.team))
        .filter(|row| row.group_id == 0)
        .nth(GROUP_MAX_MEMBERS - 1)
        .map(|_| bucket)
}

#[reducer]
pub fn remind_queued_parties(
    ctx: &ReducerContext,
    _schedule: MeetingStoneReminderSchedule,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) || crate::peer::realm_shard(ctx).is_some() {
        return Ok(());
    }
    let now = crate::time::now(ctx);
    let parties = ctx.db.game_meeting_stone_party();
    let due: Vec<_> = parties.by_reminder().filter(..=now).collect();
    let ready = ready_bucket(ctx);
    let mut expanded = BTreeSet::new();
    let seekers = ctx.db.game_meeting_stone_seeker();
    let delay = match_delay(ctx);
    for mut seeker in seekers.by_group().filter(0u64) {
        if seeker.talent_tree <= 2
            && now
                .to_micros_since_unix_epoch()
                .saturating_sub(seeker.queued_at.to_micros_since_unix_epoch())
                >= delay
        {
            seeker.talent_tree = u8::MAX;
            expanded.insert((seeker.area_id, seeker.team));
            seekers.character_guid().update(seeker);
        }
    }
    if due.is_empty() && ready.is_none() && expanded.is_empty() {
        return Ok(());
    }
    let Some(next_reminder_at) =
        now.checked_add(TimeDuration::from_micros(REMINDER_INTERVAL_MICROS))
    else {
        spacetimedb::log::error!("meeting stone reminder time overflow");
        return Ok(());
    };
    let mark = crate::peer::world_shard(ctx).map(|_| crate::native::realm_party::event_mark(ctx));
    for party in due {
        let members = member_guids(ctx, party.group_id);
        push_to_each(ctx, &members, event_kind::IN_PROGRESS, 0);
        parties.group_id().update(MeetingStoneParty {
            next_reminder_at,
            ..party
        });
    }
    if let Some(bucket) = ready {
        expanded.insert((bucket.area_id, bucket.team));
    }
    for (area_id, team) in expanded {
        match_bucket(ctx, Bucket { area_id, team })?;
    }
    if let Some(mark) = mark {
        crate::native::realm_party::publish(ctx, BTreeSet::new(), &[], mark);
    }
    Ok(())
}

pub(crate) fn rearm_reminder_schedule(ctx: &ReducerContext) {
    let schedule = ctx.db.game_meeting_stone_reminder_schedule();
    let stale: Vec<u64> = schedule.iter().map(|row| row.scheduled_id).collect();
    for scheduled_id in stale {
        schedule.scheduled_id().delete(scheduled_id);
    }
    schedule.insert(MeetingStoneReminderSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(
            ctx,
            TimeDuration::from_micros(REMINDER_TICK_MICROS),
        ),
    });
}

pub(crate) fn resume_seeker(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    if let Some(seeker) = ctx
        .db
        .game_meeting_stone_seeker()
        .character_guid()
        .find(guid)
    {
        match_bucket(
            ctx,
            Bucket {
                area_id: seeker.area_id,
                team: seeker.team,
            },
        )?;
    }
    Ok(())
}

pub(crate) fn remove_solo_seeker(ctx: &ReducerContext, character_guid: u64) {
    let seekers = ctx.db.game_meeting_stone_seeker();
    let Some(solo) = seekers
        .character_guid()
        .find(character_guid)
        .filter(|row| row.group_id == 0)
    else {
        return;
    };
    seekers.character_guid().delete(character_guid);
    // The session ended, but an offline premade member still fills a class role.
    if let Some((group_id, bucket)) = queued_party(ctx, character_guid) {
        upsert_seeker(ctx, character_guid, bucket, solo.class, group_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn party(leads: bool, kind: GroupKind, members: usize) -> Membership {
        Membership {
            leads,
            kind,
            members,
        }
    }

    #[test]
    fn explicitly_requeuing_a_party_preserves_its_members_solo_reservations() {
        assert!(keep_solo(Some(0), 17));
        assert!(!keep_solo(Some(0), 0));
        assert!(!keep_solo(Some(17), 17));
        assert!(!keep_solo(None, 17));
    }

    #[test]
    fn a_party_leader_with_room_queues_the_party() {
        for members in 2..GROUP_MAX_MEMBERS {
            assert_eq!(
                party_join_gate(party(true, GroupKind::Party, members)),
                Ok(())
            );
        }
    }

    #[test]
    fn the_join_gate_checks_leader_then_raid_then_size() {
        use MeetingStoneRefusal::*;
        assert_eq!(
            party_join_gate(party(false, GroupKind::Raid, 40)),
            Err(NotLeader)
        );
        assert_eq!(
            party_join_gate(party(false, GroupKind::Party, 2)),
            Err(NotLeader)
        );
        assert_eq!(
            party_join_gate(party(true, GroupKind::Raid, 40)),
            Err(RaidGroup)
        );
        assert_eq!(
            party_join_gate(party(true, GroupKind::Raid, 2)),
            Err(RaidGroup)
        );
        assert_eq!(
            party_join_gate(party(true, GroupKind::Party, 5)),
            Err(PartyFull)
        );
    }
}
