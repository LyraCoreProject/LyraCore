use spacetimedb::{reducer, table, ReducerContext, SpacetimeType, Table, Timestamp};

use lyracore_shared::channel::{
    builtin_by_id, channel_flag, channel_name, channel_op, check_password, classify_localized,
    member_flag, notice, BuiltinChannel, ChannelName, ChannelRefusal, GUILD_RECRUITMENT_ID,
};
use lyracore_shared::chat::ChatRefusal;
use lyracore_shared::faction::team_for_race;

use crate::package_config::game_package_config;
use crate::realm_chat::{ChatAudience, RealmChatRequest, SpeakerFacts};

#[table(
    accessor = game_chat_channel,
    index(accessor = by_name, btree(columns = [team, name_key]))
)]
pub struct ChatChannel {
    #[primary_key]
    #[auto_inc]
    pub channel_id: u64,
    pub team: u32,
    pub name_key: String,
    pub name: String,
    pub builtin_id: u32,
    pub flags: u8,
    pub password: String,
    pub owner_guid: u64,
    pub announcements: bool,
    pub moderated: bool,
}

#[table(
    accessor = game_chat_channel_member,
    index(accessor = by_channel, btree(columns = [channel_id])),
    index(accessor = by_character, btree(columns = [character_guid]))
)]
pub struct ChatChannelMember {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub channel_id: u64,
    pub character_guid: u64,
    pub member_flags: u8,
    pub account_id: u64,
    pub claim_generation: u64,
}

#[table(
    accessor = game_chat_channel_ban,
    index(accessor = by_channel, btree(columns = [channel_id]))
)]
pub struct ChatChannelBan {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub channel_id: u64,
    pub character_guid: u64,
}

#[table(
    accessor = game_chat_channel_notice_event,
    name = "volatile_game_chat_channel_notice_event",
)]
pub struct ChatChannelNoticeEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub notice: u8,
    pub channel_name: String,
    pub subject_guid: u64,
    pub actor_guid: u64,
    pub old_flags: u8,
    pub new_flags: u8,
    pub channel_flags: u32,
    pub text: String,
    pub recipients: Vec<u64>,
    pub created_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct ChannelRequest {
    pub channel_name: String,
    pub password: String,
    pub target_guid: u64,
    pub target_name: String,
    pub target_race: u8,
    pub target_ignores_actor: bool,
    pub speaker: SpeakerFacts,
}

#[reducer]
pub fn realm_channel_op(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    op: u8,
    request: ChannelRequest,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let actor_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    let op = match op {
        channel_op::JOIN => ChannelOp::Join,
        channel_op::LEAVE => ChannelOp::Leave,
        channel_op::PASSWORD => ChannelOp::Password,
        channel_op::SET_OWNER => ChannelOp::SetOwner,
        channel_op::MODERATOR => ChannelOp::Moderator,
        channel_op::UNMODERATOR => ChannelOp::Unmoderator,
        channel_op::MUTE => ChannelOp::Mute,
        channel_op::UNMUTE => ChannelOp::Unmute,
        channel_op::KICK => ChannelOp::Kick,
        channel_op::BAN => ChannelOp::Ban,
        channel_op::UNBAN => ChannelOp::Unban,
        channel_op::INVITE => ChannelOp::Invite,
        channel_op::ANNOUNCEMENTS => ChannelOp::Announcements,
        channel_op::MODERATE => ChannelOp::Moderate,
        other => return Err(format!("unknown channel op {other}")),
    };
    apply_op(ctx, actor_guid, op, request).map_err(|refusal| refusal.as_tag().into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelOp {
    Join,
    Leave,
    Password,
    SetOwner,
    Moderator,
    Unmoderator,
    Mute,
    Unmute,
    Kick,
    Ban,
    Unban,
    Invite,
    Announcements,
    Moderate,
}

pub(crate) fn apply_op(
    ctx: &ReducerContext,
    actor_guid: u64,
    op: ChannelOp,
    request: ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let team = team_for_race(request.speaker.race);
    if matches!(op, ChannelOp::Join | ChannelOp::Leave)
        && crate::package_config::enabled(ctx, "channels", "GM.JoinOppositeFactionChannels")
        && !crate::package_config::enabled(ctx, "chat", "AllowTwoSide.Interaction.Chat")
        && crate::helpers::account_rank(ctx, actor_guid) > 0
    {
        use lyracore_shared::faction::{TEAM_ALLIANCE, TEAM_HORDE};
        let other = if team == TEAM_ALLIANCE {
            TEAM_HORDE
        } else {
            TEAM_ALLIANCE
        };
        let name = channel_name(&request.channel_name)?;
        let apply = |team| match op {
            ChannelOp::Join => join(ctx, team, actor_guid, &request),
            _ => leave(ctx, team, actor_guid, &request.channel_name),
        };
        let own = apply(team);
        if minimum_rank(&name.key) == 0 {
            // The two channels can have different passwords, bans and memberships.
            let opposite = apply(other);
            return own.or(opposite);
        }
        return own;
    }
    match op {
        ChannelOp::Join => join(ctx, team, actor_guid, &request),
        ChannelOp::Leave => leave(ctx, team, actor_guid, &request.channel_name),
        ChannelOp::Password => set_password(ctx, team, actor_guid, &request),
        ChannelOp::SetOwner => set_owner(ctx, team, actor_guid, &request),
        ChannelOp::Moderator => set_mode_flag(
            ctx,
            team,
            actor_guid,
            &request,
            member_flag::MODERATOR,
            true,
        ),
        ChannelOp::Unmoderator => set_mode_flag(
            ctx,
            team,
            actor_guid,
            &request,
            member_flag::MODERATOR,
            false,
        ),
        ChannelOp::Mute => set_mode_flag(ctx, team, actor_guid, &request, member_flag::MUTED, true),
        ChannelOp::Unmute => {
            set_mode_flag(ctx, team, actor_guid, &request, member_flag::MUTED, false)
        }
        ChannelOp::Kick => kick_or_ban(ctx, team, actor_guid, &request, false),
        ChannelOp::Ban => kick_or_ban(ctx, team, actor_guid, &request, true),
        ChannelOp::Unban => unban(ctx, team, actor_guid, &request),
        ChannelOp::Invite => invite(ctx, team, actor_guid, &request),
        ChannelOp::Announcements => toggle(ctx, team, actor_guid, &request, Toggle::Announcements),
        ChannelOp::Moderate => toggle(ctx, team, actor_guid, &request, Toggle::Moderate),
    }
    .inspect_err(|refusal| {
        spacetimedb::log::info!(
            "channel op {op:?} refused {}: actor {actor_guid}",
            refusal.as_tag()
        );
    })
}

fn channel_gm(ctx: &ReducerContext, guid: u64) -> bool {
    crate::helpers::account_rank(ctx, guid) >= 3
}

fn can_moderate(ctx: &ReducerContext, member: &ChatChannelMember) -> bool {
    member.member_flags & member_flag::MODERATOR != 0 || channel_gm(ctx, member.character_guid)
}

fn silent_gm(ctx: &ReducerContext, guid: u64) -> bool {
    // Channel.SilentlyGMJoin defaults to false. SEC_GAMEMASTER starts at 3.
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("channels", "Channel.SilentlyGMJoin"))
        .next()
        .is_some_and(|row| row.value == "1" || row.value.eq_ignore_ascii_case("true"))
        && channel_gm(ctx, guid)
}

fn minimum_rank(key: &str) -> u8 {
    match key {
        "warden" | "anticrash" | "antiflood" | "itemscheck" | "golddupe" | "sac" | "mailsac"
        | "botsdetector" | "lowlevelbots" => 3,
        "chatspam" => 1,
        _ => 0,
    }
}

fn join(
    ctx: &ReducerContext,
    team: u32,
    joiner: u64,
    request: &ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let name = channel_name(&request.channel_name)?;
    check_password(&request.password)?;
    let existing = find(ctx, team, &name.key);
    let builtin = match &existing {
        Some(channel) => builtin_by_id(channel.builtin_id),
        // One additional ChatChannels.dbc pattern per line, across loaded locales.
        None => classify_localized(&name.display, |id| {
            crate::package_config::config_row(ctx, "channels", &format!("ChatChannels.{id}"))
                .map(|row| row.value)
        }),
    };
    if builtin.is_some_and(|builtin| builtin.id == GUILD_RECRUITMENT_ID)
        && crate::guild::member(ctx, joiner).is_some()
    {
        return Ok(());
    }
    let channel = existing.unwrap_or_else(|| create(ctx, team, name, builtin));
    if member_of(ctx, channel.channel_id, joiner).is_some() {
        return if channel.builtin_id != 0 {
            Ok(())
        } else {
            Err(ChannelRefusal::PlayerAlreadyMember)
        };
    }
    if is_banned(ctx, channel.channel_id, joiner) {
        return Err(ChannelRefusal::Banned);
    }
    if !channel.password.is_empty() && channel.password != request.password {
        return Err(ChannelRefusal::WrongPassword);
    }
    let minimum_rank = minimum_rank(&channel.name_key);
    if minimum_rank > 0 && crate::helpers::account_rank(ctx, joiner) < minimum_rank {
        return Err(ChannelRefusal::WrongPassword);
    }
    let takes_ownership = channel.flags & channel_flag::CUSTOM != 0 && channel.owner_guid == 0;
    if channel.announcements && !silent_gm(ctx, joiner) {
        notify(
            ctx,
            &channel,
            Notice::about(notice::JOINED, joiner),
            guids(&members_in_join_order(ctx, channel.channel_id)),
        );
    }
    let member = ctx.db.game_chat_channel_member().insert(ChatChannelMember {
        id: 0,
        channel_id: channel.channel_id,
        character_guid: joiner,
        member_flags: 0,
        account_id: 0,
        claim_generation: 0,
    });
    notify(
        ctx,
        &channel,
        Notice {
            notice: notice::YOU_JOINED,
            channel_flags: u32::from(channel.flags),
            ..Notice::default()
        },
        vec![joiner],
    );
    if takes_ownership {
        hand_ownership(ctx, channel, member, Ownership::Join);
    }
    Ok(())
}

fn leave(
    ctx: &ReducerContext,
    team: u32,
    leaver: u64,
    raw_name: &str,
) -> Result<(), ChannelRefusal> {
    let (channel, member) = membership(ctx, team, raw_name, leaver)?;
    notify(
        ctx,
        &channel,
        Notice::about(notice::YOU_LEFT, 0),
        vec![leaver],
    );
    depart(ctx, channel, member, Departure::Leave);
    Ok(())
}

fn set_password(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let (mut channel, member) = membership(ctx, team, &request.channel_name, actor)?;
    if !can_moderate(ctx, &member) {
        return Err(ChannelRefusal::NotModerator);
    }
    check_password(&request.password)?;
    channel.password = request.password.clone();
    let channel = ctx.db.game_chat_channel().channel_id().update(channel);
    notify(
        ctx,
        &channel,
        Notice {
            notice: notice::PASSWORD_CHANGED,
            actor_guid: actor,
            ..Notice::default()
        },
        guids(&members_in_join_order(ctx, channel.channel_id)),
    );
    Ok(())
}

fn set_owner(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let (channel, _) = membership(ctx, team, &request.channel_name, actor)?;
    if actor != channel.owner_guid && !channel_gm(ctx, actor) {
        return Err(ChannelRefusal::NotOwner);
    }
    let target = member_of(ctx, channel.channel_id, request.target_guid)
        .ok_or(ChannelRefusal::PlayerNotFound)?;
    if channel.flags & channel_flag::GENERAL != 0 && !channel_gm(ctx, target.character_guid) {
        return Ok(());
    }
    if channel.owner_guid != target.character_guid {
        if let Some(mut owner) = member_of(ctx, channel.channel_id, channel.owner_guid) {
            owner.member_flags &= !member_flag::OWNER;
            ctx.db.game_chat_channel_member().id().update(owner);
        }
    }
    hand_ownership(ctx, channel, target, Ownership::Assignment);
    Ok(())
}

fn set_mode_flag(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
    flag: u8,
    set: bool,
) -> Result<(), ChannelRefusal> {
    let (channel, actor_member) = membership(ctx, team, &request.channel_name, actor)?;
    if !can_moderate(ctx, &actor_member) {
        return Err(ChannelRefusal::NotModerator);
    }
    let target = request.target_guid;
    if member_of(ctx, channel.channel_id, target).is_none() {
        return Err(ChannelRefusal::PlayerNotFound);
    }
    if target == channel.owner_guid {
        if actor != channel.owner_guid {
            return Err(ChannelRefusal::NotOwner);
        }
        if flag == member_flag::MODERATOR {
            return Ok(());
        }
    }
    if flag == member_flag::MODERATOR
        && channel.flags & channel_flag::GENERAL != 0
        && !channel_gm(ctx, target)
    {
        return Ok(());
    }
    change_member_flags(ctx, &channel, target, |flags| {
        if set {
            flags | flag
        } else {
            flags & !flag
        }
    });
    Ok(())
}

fn kick_or_ban(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
    ban: bool,
) -> Result<(), ChannelRefusal> {
    let (channel, actor_member) = membership(ctx, team, &request.channel_name, actor)?;
    if !can_moderate(ctx, &actor_member) {
        return Err(ChannelRefusal::NotModerator);
    }
    let target = request.target_guid;
    let Some(target_member) = member_of(ctx, channel.channel_id, target) else {
        return Err(ChannelRefusal::PlayerNotFound);
    };
    if channel.owner_guid == target && actor != channel.owner_guid && !channel_gm(ctx, actor) {
        return Err(ChannelRefusal::NotOwner);
    }
    let fresh_ban = ban && !is_banned(ctx, channel.channel_id, target);
    if fresh_ban {
        ctx.db.game_chat_channel_ban().insert(ChatChannelBan {
            id: 0,
            channel_id: channel.channel_id,
            character_guid: target,
        });
    }
    notify(
        ctx,
        &channel,
        Notice {
            notice: if fresh_ban {
                notice::PLAYER_BANNED
            } else {
                notice::PLAYER_KICKED
            },
            subject_guid: target,
            actor_guid: actor,
            ..Notice::default()
        },
        guids(&members_in_join_order(ctx, channel.channel_id)),
    );
    depart(ctx, channel, target_member, Departure::Removal(actor));
    Ok(())
}

fn unban(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let (channel, actor_member) = membership(ctx, team, &request.channel_name, actor)?;
    if !can_moderate(ctx, &actor_member) {
        return Err(ChannelRefusal::NotModerator);
    }
    let target = request.target_guid;
    if target == 0 {
        return Err(ChannelRefusal::PlayerNotFound);
    }
    let ban_id = ctx
        .db
        .game_chat_channel_ban()
        .by_channel()
        .filter(channel.channel_id)
        .find(|ban| ban.character_guid == target)
        .map(|ban| ban.id);
    let Some(ban_id) = ban_id else {
        return Err(ChannelRefusal::PlayerNotBanned);
    };
    ctx.db.game_chat_channel_ban().id().delete(ban_id);
    notify(
        ctx,
        &channel,
        Notice {
            notice: notice::PLAYER_UNBANNED,
            subject_guid: target,
            actor_guid: actor,
            ..Notice::default()
        },
        guids(&members_in_join_order(ctx, channel.channel_id)),
    );
    Ok(())
}

fn invite(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
) -> Result<(), ChannelRefusal> {
    let (channel, _) = membership(ctx, team, &request.channel_name, actor)?;
    let target = request.target_guid;
    if target == 0 {
        return Err(ChannelRefusal::PlayerNotFound);
    }
    if member_of(ctx, channel.channel_id, target).is_some() {
        return Err(ChannelRefusal::PlayerAlreadyMember);
    }
    if is_banned(ctx, channel.channel_id, target) {
        return Err(ChannelRefusal::PlayerInviteBanned);
    }
    if team_for_race(request.target_race) != team
        && !crate::package_config::enabled(ctx, "channels", "AllowTwoSide.Interaction.Channel")
    {
        return Err(ChannelRefusal::InviteWrongFaction);
    }
    if !request.target_ignores_actor {
        notify(
            ctx,
            &channel,
            Notice::about(notice::INVITE, actor),
            vec![target],
        );
    }
    notify(
        ctx,
        &channel,
        Notice {
            notice: notice::PLAYER_INVITED,
            text: request.target_name.clone(),
            ..Notice::default()
        },
        vec![actor],
    );
    Ok(())
}

enum Toggle {
    Announcements,
    Moderate,
}

fn toggle(
    ctx: &ReducerContext,
    team: u32,
    actor: u64,
    request: &ChannelRequest,
    which: Toggle,
) -> Result<(), ChannelRefusal> {
    let (mut channel, member) = membership(ctx, team, &request.channel_name, actor)?;
    if !can_moderate(ctx, &member) {
        return Err(ChannelRefusal::NotModerator);
    }
    let (on, notice_on, notice_off) = match which {
        Toggle::Announcements => {
            channel.announcements = !channel.announcements;
            (
                channel.announcements,
                notice::ANNOUNCEMENTS_ON,
                notice::ANNOUNCEMENTS_OFF,
            )
        }
        Toggle::Moderate => {
            channel.moderated = !channel.moderated;
            (
                channel.moderated,
                notice::MODERATION_ON,
                notice::MODERATION_OFF,
            )
        }
    };
    let channel = ctx.db.game_chat_channel().channel_id().update(channel);
    notify(
        ctx,
        &channel,
        Notice {
            notice: if on { notice_on } else { notice_off },
            actor_guid: actor,
            ..Notice::default()
        },
        guids(&members_in_join_order(ctx, channel.channel_id)),
    );
    Ok(())
}

pub(crate) fn leave_all(ctx: &ReducerContext, character_guid: u64) {
    let memberships: Vec<ChatChannelMember> = ctx
        .db
        .game_chat_channel_member()
        .by_character()
        .filter(character_guid)
        .collect();
    for member in memberships {
        if let Some(channel) = ctx
            .db
            .game_chat_channel()
            .channel_id()
            .find(member.channel_id)
        {
            depart(ctx, channel, member, Departure::Leave);
        }
    }
}

enum Departure {
    Leave,
    Removal(u64),
}

fn depart(
    ctx: &ReducerContext,
    channel: ChatChannel,
    member: ChatChannelMember,
    departure: Departure,
) {
    let notify_left = matches!(departure, Departure::Leave) && channel.announcements;
    ctx.db.game_chat_channel_member().id().delete(member.id);
    let empty = ctx
        .db
        .game_chat_channel_member()
        .by_channel()
        .filter(channel.channel_id)
        .next()
        .is_none();
    if empty {
        // ChannelMgr::LeftChannel runs on leave and logout, never on kick or ban.
        if matches!(departure, Departure::Leave)
            && channel.builtin_id == 0
            && minimum_rank(&channel.name_key) == 0
        {
            delete_channel(ctx, channel.channel_id);
        }
        return;
    }
    let hands_over = channel.owner_guid == member.character_guid && channel.builtin_id == 0;
    let notify_left = notify_left && !silent_gm(ctx, member.character_guid);
    if !notify_left && !hands_over {
        return;
    }
    let rest = members_in_join_order(ctx, channel.channel_id);
    if notify_left {
        notify(
            ctx,
            &channel,
            Notice::about(notice::LEFT, member.character_guid),
            guids(&rest),
        );
    }
    if hands_over {
        match departure {
            Departure::Leave => {
                if let Some(next) = successor(rest) {
                    hand_ownership(ctx, channel, next, Ownership::Succession);
                }
            }
            Departure::Removal(actor) if actor != member.character_guid => {
                if let Some(next) = rest.into_iter().find(|m| m.character_guid == actor) {
                    hand_ownership(ctx, channel, next, Ownership::Succession);
                }
            }
            Departure::Removal(_) => {
                // Channel::SetOwner indexes the erased actor in the nonempty
                // player map. Keep its session binding but reset the member flags.
                let actor = ctx.db.game_chat_channel_member().insert(ChatChannelMember {
                    member_flags: 0,
                    ..member
                });
                hand_ownership(ctx, channel, actor, Ownership::Succession);
            }
        }
    }
}

fn successor(members: Vec<ChatChannelMember>) -> Option<ChatChannelMember> {
    members
        .into_iter()
        .min_by_key(|member| member.character_guid)
}

enum Ownership {
    Join,
    Assignment,
    Succession,
}

fn hand_ownership(
    ctx: &ReducerContext,
    mut channel: ChatChannel,
    mut member: ChatChannelMember,
    reason: Ownership,
) {
    let new_owner = member.character_guid;
    channel.owner_guid = new_owner;
    let channel = ctx.db.game_chat_channel().channel_id().update(channel);
    let recipients = guids(&members_in_join_order(ctx, channel.channel_id));
    // Assignment promotes before the notice. The first join promotes silently afterwards.
    let mut old_flags = member.member_flags & !member_flag::OWNER;
    if matches!(reason, Ownership::Assignment) {
        old_flags |= member_flag::MODERATOR;
    }
    let new_flags = old_flags | member_flag::OWNER;
    member.member_flags = new_flags;
    if matches!(reason, Ownership::Join) {
        member.member_flags |= member_flag::MODERATOR;
    }
    ctx.db.game_chat_channel_member().id().update(member);
    notify(
        ctx,
        &channel,
        Notice::mode(new_owner, old_flags, new_flags),
        recipients.clone(),
    );
    if recipients.len() > 1 || !matches!(reason, Ownership::Join) {
        notify(
            ctx,
            &channel,
            Notice::about(notice::OWNER_CHANGED, new_owner),
            recipients,
        );
    }
}

fn change_member_flags(
    ctx: &ReducerContext,
    channel: &ChatChannel,
    character_guid: u64,
    change: impl FnOnce(u8) -> u8,
) {
    let members = members_in_join_order(ctx, channel.channel_id);
    let recipients = guids(&members);
    let Some(mut member) = members
        .into_iter()
        .find(|member| member.character_guid == character_guid)
    else {
        return;
    };
    let old_flags = member.member_flags;
    let new_flags = change(old_flags);
    if new_flags == old_flags {
        return;
    }
    member.member_flags = new_flags;
    ctx.db.game_chat_channel_member().id().update(member);
    notify(
        ctx,
        channel,
        Notice::mode(character_guid, old_flags, new_flags),
        recipients,
    );
}

fn below_channel_level(ctx: &ReducerContext, guid: u64, channel: &ChatChannel) -> bool {
    use crate::{
        game_character,
        realm_chat::{level_setting, speaker_level},
    };
    // Channel::Channel exempts ordinary custom channels.
    if channel.builtin_id == 0 && !matches!(channel.name_key.as_str(), "world" | "china" | "中国")
    {
        return false;
    }
    let minimum = level_setting(ctx, "WorldChan.MinLevel", 0);
    if minimum == 0 {
        return false;
    }
    let level = speaker_level(ctx, guid);
    if level >= minimum {
        return false;
    }
    let bypass = level_setting(ctx, "PublicChansMute.BypassLevel", 61);
    level < bypass
        && !crate::helpers::character_by_guid(ctx, guid).is_some_and(|speaker| {
            ctx.db
                .game_character()
                .by_account()
                .filter(speaker.account_id)
                .any(|character| u32::from(character.level) >= bypass)
        })
}

pub(crate) fn chat_audience(
    ctx: &ReducerContext,
    speaker_guid: u64,
    request: &RealmChatRequest,
) -> Result<ChatAudience, ChatRefusal> {
    let team = team_for_race(request.speaker.race);
    let (channel, speaker) =
        membership(ctx, team, &request.channel_name, speaker_guid).map_err(ChatRefusal::Channel)?;
    if below_channel_level(ctx, speaker_guid, &channel) {
        return Err(ChatRefusal::ChannelLevel);
    }
    if channel.flags & channel_flag::CUSTOM == 0
        && (crate::auth::trial_restricted(ctx, speaker_guid)
            || (crate::helpers::account_rank(ctx, speaker_guid) > 0
                && !crate::package_config::enabled(ctx, "chat", "GM.AllowPublicChannels")))
    {
        return Err(ChatRefusal::PublicChannelRestricted);
    }
    let read_only = builtin_by_id(channel.builtin_id).is_some_and(|builtin| {
        !builtin.players_may_speak(crate::honor::current_rank(ctx, speaker_guid))
    });
    if speaker.member_flags & member_flag::MUTED != 0 || read_only {
        return Err(ChatRefusal::Channel(ChannelRefusal::Muted));
    }
    let moderator = speaker.member_flags & member_flag::MODERATOR != 0;
    if channel.moderated && !can_moderate(ctx, &speaker) {
        return Err(ChatRefusal::Channel(ChannelRefusal::NotModerator));
    }
    Ok(ChatAudience {
        recipients: guids(&members_in_join_order(ctx, channel.channel_id)),
        ignorable: !moderator,
        channel_name: channel.name,
    })
}

pub(crate) fn membership(
    ctx: &ReducerContext,
    team: u32,
    raw_name: &str,
    character_guid: u64,
) -> Result<(ChatChannel, ChatChannelMember), ChannelRefusal> {
    let key = ChannelName::normalize(raw_name).key;
    let channel = find(ctx, team, &key).ok_or(ChannelRefusal::NotMember)?;
    let member =
        member_of(ctx, channel.channel_id, character_guid).ok_or(ChannelRefusal::NotMember)?;
    Ok((channel, member))
}

fn member_of(
    ctx: &ReducerContext,
    channel_id: u64,
    character_guid: u64,
) -> Option<ChatChannelMember> {
    ctx.db
        .game_chat_channel_member()
        .by_character()
        .filter(character_guid)
        .find(|member| member.channel_id == channel_id)
}

fn find(ctx: &ReducerContext, team: u32, key: &str) -> Option<ChatChannel> {
    ctx.db
        .game_chat_channel()
        .by_name()
        .filter((team, key))
        .next()
}

// ObjectMgr.cpp normalizePlayerName uses the limited case mappings in shared/Util.h.
pub(crate) fn display_name(raw: &str) -> Option<String> {
    let mut chars = raw.chars();
    let first = chars.next()?;
    let initial = match first {
        'ß' => 'ẞ',
        'a'..='z' | 'à'..='ö' | 'ø'..='þ' | 'ā'..='į' | 'а'..='я' | 'ё' => {
            first.to_uppercase().next()?
        }
        _ => first,
    };
    let mut name = String::with_capacity(raw.len());
    name.push(initial);
    name.extend(chars.map(|c| match c {
        'A'..='Z' | 'À'..='Ö' | 'Ø'..='Þ' | 'Ā'..='Į' | 'А'..='Я' | 'Ё' | 'ẞ' => {
            c.to_lowercase().next().unwrap_or(c)
        }
        _ => c,
    }));
    Some(name)
}

fn create(
    ctx: &ReducerContext,
    team: u32,
    mut name: ChannelName,
    builtin: Option<BuiltinChannel>,
) -> ChatChannel {
    let (flags, announcements) = if let Some(builtin) = builtin {
        (builtin.wire_flags(), false)
    } else {
        name.display = display_name(&name.display).expect("validated channel name");
        match name.key.as_str() {
            "world" => (channel_flag::GENERAL, false),
            "china" | "中国" => (channel_flag::CUSTOM, false),
            _ => (channel_flag::CUSTOM, minimum_rank(&name.key) == 0),
        }
    };
    ctx.db.game_chat_channel().insert(ChatChannel {
        channel_id: 0,
        team,
        name_key: name.key,
        name: name.display,
        builtin_id: builtin.map_or(0, |builtin| builtin.id),
        flags,
        password: String::new(),
        owner_guid: 0,
        announcements,
        moderated: false,
    })
}

fn delete_channel(ctx: &ReducerContext, channel_id: u64) {
    let bans: Vec<u64> = ctx
        .db
        .game_chat_channel_ban()
        .by_channel()
        .filter(channel_id)
        .map(|ban| ban.id)
        .collect();
    for id in bans {
        ctx.db.game_chat_channel_ban().id().delete(id);
    }
    ctx.db.game_chat_channel().channel_id().delete(channel_id);
}

pub(crate) fn is_banned(ctx: &ReducerContext, channel_id: u64, character_guid: u64) -> bool {
    ctx.db
        .game_chat_channel_ban()
        .by_channel()
        .filter(channel_id)
        .any(|ban| ban.character_guid == character_guid)
}

pub(crate) fn members_in_join_order(
    ctx: &ReducerContext,
    channel_id: u64,
) -> Vec<ChatChannelMember> {
    let mut members: Vec<ChatChannelMember> = ctx
        .db
        .game_chat_channel_member()
        .by_channel()
        .filter(channel_id)
        .collect();
    members.sort_unstable_by_key(|member| member.id);
    members
}

pub(crate) fn guids(members: &[ChatChannelMember]) -> Vec<u64> {
    members.iter().map(|member| member.character_guid).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Notice {
    pub(crate) notice: u8,
    pub(crate) subject_guid: u64,
    pub(crate) actor_guid: u64,
    pub(crate) old_flags: u8,
    pub(crate) new_flags: u8,
    pub(crate) channel_flags: u32,
    pub(crate) text: String,
}

impl Notice {
    fn mode(subject_guid: u64, old_flags: u8, new_flags: u8) -> Self {
        Self {
            notice: notice::MODE_CHANGE,
            subject_guid,
            old_flags,
            new_flags,
            ..Self::default()
        }
    }

    pub(crate) fn about(notice: u8, subject_guid: u64) -> Self {
        Self {
            notice,
            subject_guid,
            ..Self::default()
        }
    }
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    channel: &ChatChannel,
    notice: Notice,
    recipients: Vec<u64>,
) {
    if recipients.is_empty() {
        return;
    }
    let event = ctx
        .db
        .game_chat_channel_notice_event()
        .insert(ChatChannelNoticeEvent {
            id: 0,
            notice: notice.notice,
            channel_name: channel.name.clone(),
            subject_guid: notice.subject_guid,
            actor_guid: notice.actor_guid,
            old_flags: notice.old_flags,
            new_flags: notice.new_flags,
            channel_flags: notice.channel_flags,
            text: notice.text,
            recipients,
            created_at: crate::time::now(ctx),
        });
    crate::native::channel::notice(ctx, &event);
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_chat_channel_notice_event, crate::EVENT_TTL_MICROS);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: u64, character_guid: u64, member_flags: u8) -> ChatChannelMember {
        ChatChannelMember {
            id,
            channel_id: 1,
            character_guid,
            member_flags,
            account_id: 0,
            claim_generation: 0,
        }
    }

    #[test]
    fn the_lowest_guid_succeeds_regardless_of_join_order_or_moderator_status() {
        let members = vec![
            member(3, 70, 0),
            member(5, 50, member_flag::MODERATOR),
            member(7, 30, 0),
        ];
        assert_eq!(successor(members).unwrap().character_guid, 30);
    }
}
