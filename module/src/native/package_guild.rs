use std::collections::BTreeSet;

use lyracore_shared::faction::team_for_race;
use spacetimedb::{
    reducer, sats::bsatn, table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table,
};

use super::{
    directory, package_actor,
    peer_call::{self, Answer, Outcome},
    realm_guild,
    realm_party::PartyCharacter,
};
use crate::{
    guild::{self, membership::game_guild_invite, GuildAcceptRequest, GuildInviteRequest, GuildOp},
    package_account::game_package_account,
    peer::{realm_shard, require_sender, world_shard},
    remote_bindings::peer as remote,
};

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct GuildInvitation {
    pub guild_id: u32,
    pub inviter_guid: u64,
    pub created_micros: i64,
}

#[table(accessor = game_package_guild_invitation)]
pub struct PackageGuildInvitation {
    #[primary_key]
    pub guid: u64,
    pub revision: u64,
    pub invitation: Option<GuildInvitation>,
}

#[derive(SpacetimeType)]
pub(super) enum Action {
    Invite(u64),
    Accept(GuildInvitation),
    Decline(GuildInvitation),
    Leave,
}

#[derive(SpacetimeType)]
pub(super) struct Request {
    facts: realm_guild::Facts,
    authority: package_actor::PackagePartyAuthority,
    action: Option<Action>,
}

#[derive(SpacetimeType)]
pub(super) enum Message {
    Request(Box<Request>),
    Invitation(PackageGuildInvitation),
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::PackageGuild;

    fn subject(&self) -> String {
        match self {
            Self::Request(request) => {
                format!(
                    "guild request for Character {}",
                    request.facts.character.guid
                )
            }
            Self::Invitation(invitation) => {
                format!("guild invitation for Character {}", invitation.guid)
            }
        }
    }
}

#[table(accessor = game_package_guild_delivery, outbox(remote::idc_package_guild))]
pub struct PackageGuildDelivery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub message: Vec<u8>,
}

#[table(accessor = game_package_guild_retry, scheduled(retry_package_guild))]
pub struct PackageGuildRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: PackageGuildDelivery,
}

crate::outside_table_catalog!(
    game_package_guild_invitation,
    game_package_guild_delivery,
    game_package_guild_retry
);
crate::virtual_clock_exempt!(game_package_guild_retry);

fn send(ctx: &ReducerContext, database: Identity, message: Message) {
    peer_call::send(ctx, database, &message);
}

fn pending(ctx: &ReducerContext, guid: u64) -> Option<GuildInvitation> {
    ctx.db
        .game_guild_invite()
        .target_guid()
        .find(guid)
        .map(|invite| GuildInvitation {
            guild_id: invite.guild_id,
            inviter_guid: invite.inviter_guid,
            created_micros: invite.created_at.to_micros_since_unix_epoch(),
        })
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn guild_invitation(ctx: &ReducerContext, guid: u64) -> Option<GuildInvitation> {
    let character = crate::helpers::character_by_guid(ctx, guid)?;
    ctx.db
        .game_package_account()
        .account_id()
        .find(character.account_id)?;
    if guild::member(ctx, guid).is_some() {
        return None;
    }
    if realm_shard(ctx).is_some() {
        ctx.db
            .game_package_guild_invitation()
            .guid()
            .find(guid)?
            .invitation
    } else {
        pending(ctx, guid)
    }
}

pub(crate) fn invitation_changed(ctx: &ReducerContext, guid: u64) {
    if world_shard(ctx).is_none() {
        return;
    }
    use directory::game_character_directory;
    let Some(entry) = ctx.db.game_character_directory().guid().find(guid) else {
        return;
    };
    if ctx
        .db
        .game_package_account()
        .account_id()
        .find(entry.account_id)
        .is_none()
    {
        return;
    }
    peer_call::report::mark(
        ctx,
        entry.world,
        &[peer_call::report::ReportKey::PackageGuildInvitation(guid)],
    );
}

pub(super) fn reported_invitations(
    ctx: &ReducerContext,
    guids: &[u64],
    revision: u64,
) -> Vec<PackageGuildInvitation> {
    guids
        .iter()
        .map(|&guid| PackageGuildInvitation {
            guid,
            revision,
            invitation: pending(ctx, guid),
        })
        .collect()
}

pub(super) fn project_invitations(
    ctx: &ReducerContext,
    invitations: impl IntoIterator<Item = PackageGuildInvitation>,
) {
    let stored = ctx.db.game_package_guild_invitation();
    for invitation in invitations {
        if stored
            .guid()
            .find(invitation.guid)
            .is_none_or(|old| old.revision < invitation.revision)
        {
            directory::observe_revision(ctx, invitation.revision);
            stored.guid().delete(invitation.guid);
            stored.insert(invitation);
        }
    }
}

pub(crate) fn details_changed(ctx: &ReducerContext, guid: u64) {
    if realm_shard(ctx).is_some() {
        if let Ok((character, authority)) = package_actor::local(ctx, guid) {
            super::fact_report::report_package_guild(ctx, &character, authority);
        }
    }
}

/// Records the guild presence of an admitted Package Character. Recording runs no guild action, so
/// its invitation is reported again only when its presence changed or it reports from another World
/// Shard, which a Package relocation moves it to without changing its online state.
pub(super) fn record_presence(
    ctx: &ReducerContext,
    facts: realm_guild::Facts,
) -> Result<(), String> {
    let guid = facts.character.guid;
    let moved = realm_guild::reported_world(ctx, guid) != Some(facts.character.world);
    if realm_guild::record_presence(ctx, facts)? || moved {
        invitation_changed(ctx, guid);
    }
    Ok(())
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn invite_to_guild(ctx: &ReducerContext, guid: u64, target: u64) -> Result<(), String> {
    submit(ctx, guid, Action::Invite(target))
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn accept_guild_invite(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let invitation = guild_invitation(ctx, guid).ok_or("no pending guild invitation")?;
    submit(ctx, guid, Action::Accept(invitation))
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn decline_guild_invite(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let invitation = guild_invitation(ctx, guid).ok_or("no pending guild invitation")?;
    submit(ctx, guid, Action::Decline(invitation))
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn leave_guild(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    submit(ctx, guid, Action::Leave)
}

fn submit(ctx: &ReducerContext, guid: u64, action: Action) -> Result<(), String> {
    if world_shard(ctx).is_some() {
        return Err("request Package guild actions on their World Shard".into());
    }
    crate::sessionless::group_action_gate(ctx, guid)
        .map_err(|refusal| refusal.as_tag().to_string())?;
    if let Some(realm) = realm_shard(ctx) {
        if realm_guild::has_local_guilds(ctx) {
            return Err("this World Shard holds guilds from before its Shard role".into());
        }
        let (character, authority) = package_actor::local(ctx, guid)?;
        let facts = realm_guild::facts(ctx, character).ok_or("Package Character is unavailable")?;
        send(
            ctx,
            realm,
            Message::Request(Box::new(Request {
                facts,
                authority,
                action: Some(action),
            })),
        );
        Ok(())
    } else {
        let character =
            package_actor::facts(ctx, guid, true).ok_or("Character is not owned by a Package")?;
        apply_action(ctx, &character, action)
    }
}

fn apply_action(
    ctx: &ReducerContext,
    character: &PartyCharacter,
    action: Action,
) -> Result<(), String> {
    let guid = character.guid;
    let op = match action {
        Action::Invite(target) => {
            let invitee = if world_shard(ctx).is_some() {
                realm_guild::invitee_by_guid(ctx, guid, target)
            } else {
                crate::helpers::character_by_guid(ctx, target)
                    .and_then(|target| super::guild::invitee(ctx, guid, &target.name))
            }
            .ok_or("guild target is unavailable")?;
            GuildOp::Invite(GuildInviteRequest {
                target_guid: invitee.guid,
                actor_team: team_for_race(character.race),
                target_team: invitee.team,
                target_ignores_actor: invitee.ignores_actor,
            })
        }
        Action::Accept(expected) => {
            if pending(ctx, guid) != Some(expected) {
                return Err("guild invitation changed".into());
            }
            GuildOp::Accept(GuildAcceptRequest {
                actor_name: character.name.clone(),
                actor_team: team_for_race(character.race),
            })
        }
        Action::Decline(expected) => {
            if pending(ctx, guid) != Some(expected) {
                return Err("guild invitation changed".into());
            }
            GuildOp::Decline {
                actor_name: character.name.clone(),
            }
        }
        Action::Leave => GuildOp::Leave,
    };
    guild::apply_op(ctx, guid, character.account_id, op)
        .map_err(|refusal| refusal.as_tag().to_string())
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Request(request) => {
            let request = *request;
            directory::require_world(ctx)?;
            let character = &request.facts.character;
            package_actor::admit(ctx, character, request.authority)?;
            let guid = character.guid;
            let mut guilds: BTreeSet<_> = guild::member(ctx, guid)
                .map(|member| member.guild_id)
                .into_iter()
                .collect();
            if let Some(action) = request.action {
                if !character.online {
                    return Err("Package Character is not active".into());
                }
                apply_action(ctx, character, action)?;
            }
            realm_guild::record_presence(ctx, request.facts)?;
            guilds.extend(guild::member(ctx, guid).map(|member| member.guild_id));
            realm_guild::publish(ctx, guilds);
            invitation_changed(ctx, guid);
        }
        Message::Invitation(invitation) => {
            require_sender(ctx, realm_shard(ctx))?;
            project_invitations(ctx, [invitation]);
        }
    }
    Ok(())
}

#[reducer]
pub fn idc_package_guild(ctx: &ReducerContext, message: Vec<u8>) -> Result<(), String> {
    if !crate::peer::is_peer(ctx, ctx.sender()) {
        return Err("caller is not a Peer Shard".into());
    }
    apply(
        ctx,
        bsatn::from_slice(&message).map_err(|error| error.to_string())?,
    )
}

// A Request is a guild command: resending one could overtake the Character's later command.
// A later invitation change sends the Character's state again, so a removed Shard's copy drops.
pub(super) fn answered(
    _ctx: &ReducerContext,
    target: Identity,
    message: Message,
    outcome: Outcome,
) -> Answer {
    match (message, outcome) {
        (_, Outcome::Accepted) | (Message::Invitation(_), Outcome::Abandoned(_)) => Answer::Settled,
        (Message::Invitation(_), Outcome::Refused(_) | Outcome::Undelivered(_)) => Answer::Resend,
        (Message::Request(request), _) => {
            spacetimedb::log::warn!(
                "Package guild request for {} to {target} dropped",
                request.facts.character.guid
            );
            Answer::Settled
        }
    }
}

#[reducer(on_result(game_package_guild_delivery))]
pub fn package_guild_answered(
    ctx: &ReducerContext,
    call: PackageGuildDelivery,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    package_guild_result(ctx, call, result);
    Ok(())
}

fn package_guild_result(
    ctx: &ReducerContext,
    call: PackageGuildDelivery,
    result: Result<(), String>,
) {
    peer_call::answered_before_channel::<Message>(ctx, call.database.0, call.message, result);
}

#[reducer]
pub fn retry_package_guild(ctx: &ReducerContext, retry: PackageGuildRetry) {
    if crate::time::scheduler_authorized(ctx) {
        peer_call::resend_before_channel::<Message>(ctx, retry.call.database.0, retry.call.message);
    }
}

/// Queues an invitation that clears `guid`'s invitation on `target`, which a test makes refuse it.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_package_guild_invitation(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
    revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    send(
        ctx,
        target,
        Message::Invitation(PackageGuildInvitation {
            guid,
            revision,
            invitation: None,
        }),
    );
    Ok(())
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_package_guild_action(
    ctx: &ReducerContext,
    guid: u64,
    action: String,
    target: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    match action.as_str() {
        "invite" => crate::actor::invite_to_guild(ctx, guid, target),
        "accept" => crate::actor::accept_guild_invite(ctx, guid),
        "decline" => crate::actor::decline_guild_invite(ctx, guid),
        "leave" => crate::actor::leave_guild(ctx, guid),
        _ => Err("unknown Package guild action".into()),
    }
}
