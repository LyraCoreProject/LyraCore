use lyracore_protocol::{
    codec::channel::{self as codec, ChannelNoticeView},
    messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
};
use lyracore_shared::{
    channel::{notice, ChannelRefusal},
    chat::chat_tag_for,
    faction::team_for_race,
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{Rollback, Unhandled};
use crate::{
    channel::{ChannelOp, ChannelRequest, ChatChannelNoticeEvent},
    realm_chat::SpeakerFacts,
};

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let (op, channel_name, password, target_name) = match message {
        ClientOpcodeMessage::CMSG_JOIN_CHANNEL(c) => {
            (ChannelOp::Join, c.channel_name, c.channel_password, None)
        }
        ClientOpcodeMessage::CMSG_LEAVE_CHANNEL(c) => {
            (ChannelOp::Leave, c.channel_name, String::new(), None)
        }
        ClientOpcodeMessage::CMSG_CHANNEL_PASSWORD(c) => (
            ChannelOp::Password,
            c.channel_name,
            c.channel_password,
            None,
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_SET_OWNER(c) => (
            ChannelOp::SetOwner,
            c.channel_name,
            String::new(),
            Some(c.new_owner),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_MODERATOR(c) => (
            ChannelOp::Moderator,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_UNMODERATOR(c) => (
            ChannelOp::Unmoderator,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_MUTE(c) => (
            ChannelOp::Mute,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_UNMUTE(c) => (
            ChannelOp::Unmute,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_KICK(c) => (
            ChannelOp::Kick,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_BAN(c) => (
            ChannelOp::Ban,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_UNBAN(c) => (
            ChannelOp::Unban,
            c.channel_name,
            String::new(),
            Some(c.player_name),
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_INVITE(c) => {
            let Some(name) = invite_name(&c.player_name) else {
                return Ok(());
            };
            (ChannelOp::Invite, c.channel_name, String::new(), Some(name))
        }
        ClientOpcodeMessage::CMSG_CHANNEL_ANNOUNCEMENTS(c) => (
            ChannelOp::Announcements,
            c.channel_name,
            String::new(),
            None,
        ),
        ClientOpcodeMessage::CMSG_CHANNEL_MODERATE(c) => {
            (ChannelOp::Moderate, c.channel_name, String::new(), None)
        }
        ClientOpcodeMessage::CMSG_CHANNEL_LIST(c) => {
            let actor = super::available_entity(ctx, guid)?;
            return Ok(roster(ctx, connection, &actor, c.channel_name, false)?);
        }
        ClientOpcodeMessage::CMSG_CHANNEL_OWNER(c) => {
            let actor = super::available_entity(ctx, guid)?;
            return Ok(roster(ctx, connection, &actor, c.channel_name, true)?);
        }
        other => return Err(Unhandled::Declined(other)),
    };
    let actor = super::available_entity(ctx, guid)?;
    if op == ChannelOp::Leave && channel_name.is_empty() {
        return Ok(());
    }
    if op == ChannelOp::Invite && actor.level < lyracore_shared::channel::INVITE_MIN_LEVEL {
        return Ok(());
    }
    let targeted = target_name.is_some();
    let target = target_name
        .as_deref()
        .and_then(|name| crate::helpers::character_by_name(ctx, name))
        .filter(|target| super::has_world_session(ctx, target.guid));
    let target_guid = target.as_ref().map_or(0, |target| target.guid);
    let target_race = target.as_ref().map_or(0, |target| target.race);
    let target_name = target.map_or_else(|| target_name.unwrap_or_default(), |target| target.name);
    super::world_session(ctx, guid).ok_or("native World Session is no longer current")?;
    let request = ChannelRequest {
        channel_name: channel_name.clone(),
        password,
        target_guid,
        target_race,
        target_name: target_name.clone(),
        target_ignores_actor: op == ChannelOp::Invite
            && super::chat::ignores(ctx, target_guid, guid),
        speaker: SpeakerFacts {
            race: actor.race(),
            chat_tag: chat_tag_for(actor.player_flags),
        },
    };
    crate::channel::apply_op(ctx, guid, op, request).map_err(|refusal| {
        refusal_reply(
            refusal,
            channel_name,
            if targeted { target_guid } else { guid },
            target_name,
        )
    })?;
    Ok(())
}

fn invite_name(raw: &str) -> Option<String> {
    const MAX_INTERNAL_PLAYER_NAME: usize = 15;
    if raw.chars().count() > MAX_INTERNAL_PLAYER_NAME {
        return None;
    }
    crate::channel::display_name(raw)
}

fn refusal_reply(
    refusal: ChannelRefusal,
    channel_name: String,
    subject_guid: u64,
    text: String,
) -> Rollback {
    let (opcode, body) = codec::notify(&ChannelNoticeView {
        notice: refusal.notice(),
        channel_name,
        subject_guid,
        text,
        ..Default::default()
    });
    Rollback::replies(
        vec![lyracore_protocol::world::Packet { opcode, body }],
        refusal.as_tag(),
    )
}

fn roster(
    ctx: &ReducerContext,
    connection: ConnectionId,
    actor: &crate::WorldEntity,
    channel_name: String,
    owner_only: bool,
) -> Result<(), Rollback> {
    let (channel, _) =
        crate::channel::membership(ctx, team_for_race(actor.race()), &channel_name, actor.guid)
            .map_err(|refusal| {
                refusal_reply(refusal, channel_name.clone(), actor.guid, String::new())
            })?;
    if owner_only {
        let text = if channel.owner_guid == 0 {
            "Nobody".into()
        } else {
            crate::helpers::character_by_guid(ctx, channel.owner_guid)
                .map_or_else(|| "PLAYER_NOT_FOUND".into(), |owner| owner.name)
        };
        let (opcode, body) = codec::notify(&ChannelNoticeView {
            notice: notice::CHANNEL_OWNER,
            channel_name: channel.name,
            text,
            ..Default::default()
        });
        super::send_raw(ctx, connection, opcode, body, false);
        Ok(())
    } else {
        let viewer = crate::helpers::account_rank(ctx, actor.guid);
        let limit = crate::config::server_config(ctx).gm_level_in_who_list;
        let mut members = crate::channel::members_in_join_order(ctx, channel.channel_id)
            .into_iter()
            .filter(|member| {
                super::social::Listing::for_character(
                    ctx,
                    member.character_guid,
                    crate::helpers::account_rank(ctx, member.character_guid),
                    limit,
                )
                .listed_for(viewer)
            })
            .map(|member| (member.character_guid, member.member_flags))
            .collect::<Vec<_>>();
        // vmangos keeps a Channel's members in a map keyed by GUID.
        members.sort_unstable();
        Ok(super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_CHANNEL_LIST(Box::new(codec::build_channel_list(
                channel.name,
                channel.flags,
                &members,
            ))),
            false,
        )?)
    }
}

pub(crate) fn notice(ctx: &ReducerContext, event: &ChatChannelNoticeEvent) {
    let (opcode, body) = codec::notify(&ChannelNoticeView {
        notice: event.notice,
        channel_name: event.channel_name.clone(),
        subject_guid: event.subject_guid,
        actor_guid: event.actor_guid,
        old_flags: event.old_flags,
        new_flags: event.new_flags,
        channel_flags: event.channel_flags,
        text: event.text.clone(),
    });
    for &guid in &event.recipients {
        super::send_raw_to_character(ctx, guid, opcode, body.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_join_name_reports_the_invalid_channel_notice() {
        let refusal = lyracore_shared::channel::channel_name("").unwrap_err();
        let Rollback::Refusal { replies, .. } =
            refusal_reply(refusal, String::new(), 1, String::new())
        else {
            panic!("expected a channel refusal");
        };
        assert_eq!(replies[0].body.as_slice(), b"\x1b\0");
    }

    #[test]
    fn offline_invite_reports_the_normalized_player_name() {
        let name = invite_name("mIsSiNg").unwrap();
        let Rollback::Refusal { replies, .. } =
            refusal_reply(ChannelRefusal::PlayerNotFound, "Raiders".into(), 0, name)
        else {
            panic!("expected a channel refusal");
        };
        assert_eq!(replies[0].body.as_slice(), b"\x09Raiders\0Missing\0");
    }

    #[test]
    fn invite_names_follow_the_internal_length_and_case_rules() {
        assert_eq!(invite_name(""), None);
        assert_eq!(invite_name(&"É".repeat(16)), None);
        assert_eq!(
            invite_name(&"É".repeat(15)),
            Some(format!("É{}", "é".repeat(14)))
        );
        assert_eq!(invite_name("ßЁĀΩ").as_deref(), Some("ẞёāΩ"));
    }
}
