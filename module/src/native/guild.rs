use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        GuildCommand, GuildCommandResult,
    },
};
use lyracore_shared::{
    faction::team_for_race,
    guild::{event_kind, has_right, rights, GuildRefusal},
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{character::player_name, NativeWorldConnection, Rollback, Unhandled};
use crate::{
    chat::game_character_contact,
    game_world_entity,
    guild::{
        self, game_guild, game_guild_member, GuildAcceptRequest, GuildEvent, GuildGmCreate,
        GuildInviteRequest, GuildNoteEdit, GuildOp, GuildRankEdit,
    },
    Character,
};

#[derive(Clone, Copy)]
enum Reply {
    Silent,
    Membership,
    Motd,
    Info,
    Note,
    Rank,
}

pub(super) struct Actor {
    pub guid: u64,
    pub account_id: u64,
    pub name: String,
    pub team: u32,
}

impl From<&Character> for Actor {
    fn from(character: &Character) -> Self {
        Self {
            guid: character.guid,
            account_id: character.account_id,
            name: character.name.clone(),
            team: team_for_race(character.race),
        }
    }
}

pub(super) struct Invitee {
    pub guid: u64,
    pub team: u32,
    pub ignores_actor: bool,
}

pub(super) enum GuildRequest {
    Query {
        guild_id: u32,
    },
    Roster,
    Info,
    Invite {
        name: String,
    },
    Accept,
    Decline,
    Leave,
    Remove {
        name: String,
    },
    Promote {
        name: String,
    },
    Demote {
        name: String,
    },
    Leader {
        name: String,
    },
    Disband,
    Motd {
        text: String,
    },
    InfoText {
        text: String,
    },
    PublicNote {
        name: String,
        note: String,
    },
    OfficerNote {
        name: String,
        note: String,
    },
    Rank {
        rank_id: u32,
        rights: u32,
        name: String,
    },
    AddRank {
        name: String,
    },
    DeleteRank,
}

impl GuildRequest {
    pub(super) fn of(message: &ClientOpcodeMessage) -> Option<Self> {
        use ClientOpcodeMessage as C;
        Some(match message {
            C::CMSG_GUILD_QUERY(request) => Self::Query {
                guild_id: request.guild_id,
            },
            C::CMSG_GUILD_ROSTER => Self::Roster,
            C::CMSG_GUILD_INFO => Self::Info,
            C::CMSG_GUILD_INVITE(request) => Self::Invite {
                name: request.invited_player.clone(),
            },
            C::CMSG_GUILD_ACCEPT => Self::Accept,
            C::CMSG_GUILD_DECLINE => Self::Decline,
            C::CMSG_GUILD_LEAVE => Self::Leave,
            C::CMSG_GUILD_REMOVE(request) => Self::Remove {
                name: request.player_name.clone(),
            },
            C::CMSG_GUILD_PROMOTE(request) => Self::Promote {
                name: request.player_name.clone(),
            },
            C::CMSG_GUILD_DEMOTE(request) => Self::Demote {
                name: request.player_name.clone(),
            },
            C::CMSG_GUILD_LEADER(request) => Self::Leader {
                name: request.new_guild_leader_name.clone(),
            },
            C::CMSG_GUILD_DISBAND => Self::Disband,
            C::CMSG_GUILD_MOTD(request) => Self::Motd {
                text: request.message_of_the_day.clone(),
            },
            C::CMSG_GUILD_INFO_TEXT(request) => Self::InfoText {
                text: request.guild_info.clone(),
            },
            C::CMSG_GUILD_SET_PUBLIC_NOTE(request) => Self::PublicNote {
                name: request.player_name.clone(),
                note: request.note.clone(),
            },
            C::CMSG_GUILD_SET_OFFICER_NOTE(request) => Self::OfficerNote {
                name: request.player_name.clone(),
                note: request.note.clone(),
            },
            C::CMSG_GUILD_RANK(request) => Self::Rank {
                rank_id: request.rank_id,
                rights: request.rights,
                name: request.rank_name.clone(),
            },
            C::CMSG_GUILD_ADD_RANK(request) => Self::AddRank {
                name: request.rank_name.clone(),
            },
            C::CMSG_GUILD_DEL_RANK => Self::DeleteRank,
            _ => return None,
        })
    }
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    // STATUS_NEVER, including for GMs. The .guild create command is separate.
    if matches!(message, ClientOpcodeMessage::CMSG_GUILD_CREATE(_)) {
        return Ok(());
    }
    let Some(guild_request) = GuildRequest::of(&message) else {
        return Err(Unhandled::Declined(message));
    };
    let character = super::available_character(ctx, guid)?;
    if super::realm_guild::submit(ctx, connection.connection_id, guid, &message)? {
        return Ok(());
    }
    let actor = Actor::from(&character);
    let reply = request(ctx, &actor, guild_request, |name| invitee(ctx, guid, name))?;
    if let Some(packet) = reply {
        super::send_raw(
            ctx,
            connection.connection_id,
            packet.opcode,
            packet.body,
            false,
        );
    }
    Ok(())
}

pub(super) fn invitee(ctx: &ReducerContext, actor: u64, name: &str) -> Option<Invitee> {
    let target = crate::helpers::character_by_name(ctx, name)?;
    ctx.db.game_world_entity().guid().find(target.guid)?;
    let ignores_actor = ctx
        .db
        .game_character_contact()
        .by_owner()
        .filter(target.guid)
        .any(|contact| contact.is_ignore && contact.target_guid == actor);
    Some(Invitee {
        guid: target.guid,
        team: team_for_race(target.race),
        ignores_actor,
    })
}

// The caller owns authentication, invitee Gates and rollback on error.
pub(super) fn request(
    ctx: &ReducerContext,
    actor: &Actor,
    request: GuildRequest,
    resolve_invitee: impl FnOnce(&str) -> Option<Invitee>,
) -> Result<Option<super::Packet>, Rollback> {
    let guid = actor.guid;
    use GuildRequest as G;
    let mut target_name = String::new();
    let mut success = None;
    let encode = |message: ServerOpcodeMessage| {
        lyracore_protocol::world::encode(&message)
            .map_err(|error| Rollback::from(error.to_string()))
    };
    let (op, reply) = match request {
        G::Query { guild_id } => return encode(query(ctx, guild_id)).map(Some),
        G::Roster => {
            return Ok(guild::member(ctx, guid)
                .and_then(|member| roster(ctx, member.guild_id, Some(member.rank_id))));
        }
        G::Info => {
            let packet = own_guild(ctx, guid).map_or_else(not_in_guild, |guild| {
                let members: Vec<_> = ctx
                    .db
                    .game_guild_member()
                    .by_guild()
                    .filter(guild.guild_id)
                    .collect();
                let accounts: std::collections::BTreeSet<_> = members
                    .iter()
                    .map(|member| member.realm_account_id)
                    .filter(|id| *id != 0)
                    .collect();
                let unknown = members
                    .iter()
                    .filter(|member| member.realm_account_id == 0)
                    .count();
                ServerOpcodeMessage::SMSG_GUILD_INFO(Box::new(codec::build_guild_info(
                    &guild,
                    members.len() as u32,
                    (accounts.len() + unknown) as u32,
                )))
            });
            return encode(packet).map(Some);
        }
        G::Invite { name } => {
            let normalized = player_name(&name);
            let target = normalized.as_deref().and_then(resolve_invitee);
            target_name = normalized.unwrap_or(name);
            let Some(target) = target else {
                return encode(command(
                    GuildCommand::Invite,
                    target_name,
                    GuildCommandResult::GuildPlayerNotFoundS,
                ))
                .map(Some);
            };
            (
                GuildOp::Invite(GuildInviteRequest {
                    target_guid: target.guid,
                    actor_team: actor.team,
                    target_team: target.team,
                    target_ignores_actor: target.ignores_actor,
                }),
                Reply::Membership,
            )
        }
        G::Accept => (
            GuildOp::Accept(GuildAcceptRequest {
                actor_name: actor.name.clone(),
                actor_team: actor.team,
            }),
            Reply::Silent,
        ),
        G::Decline => (
            GuildOp::Decline {
                actor_name: actor.name.clone(),
            },
            Reply::Silent,
        ),
        G::Leave => {
            let Some(guild) = own_guild(ctx, guid) else {
                return encode(not_in_guild()).map(Some);
            };
            if guild.leader_guid != guid {
                success = Some(command(
                    GuildCommand::Quit,
                    guild.name,
                    GuildCommandResult::PlayerNoMoreInGuild,
                ));
            }
            (GuildOp::Leave, Reply::Membership)
        }
        G::Remove { name } => {
            let Some(name) = player_name(&name) else {
                return Ok(None);
            };
            target_name = name;
            (
                GuildOp::Remove {
                    target_guid: named_member(ctx, guid, &target_name),
                },
                Reply::Membership,
            )
        }
        G::Promote { name } => {
            let Some(name) = player_name(&name) else {
                return Ok(None);
            };
            target_name = name;
            (
                GuildOp::Promote {
                    target_guid: named_member(ctx, guid, &target_name),
                },
                Reply::Membership,
            )
        }
        G::Demote { name } => {
            let Some(name) = player_name(&name) else {
                return Ok(None);
            };
            target_name = name;
            (
                GuildOp::Demote {
                    target_guid: named_member(ctx, guid, &target_name),
                },
                Reply::Membership,
            )
        }
        G::Leader { name } => {
            let Some(successor) = player_name(&name) else {
                return Ok(None);
            };
            target_name = successor;
            (
                GuildOp::SetLeader {
                    target_guid: find_member(ctx, guid, |name| name == target_name),
                },
                Reply::Membership,
            )
        }
        G::Disband => (GuildOp::Disband, Reply::Membership),
        G::Motd { text } => (GuildOp::SetMotd { text }, Reply::Motd),
        G::InfoText { text } => (GuildOp::SetInfo { text }, Reply::Info),
        G::PublicNote { name, note } => {
            let Some(name) = player_name(&name) else {
                return Ok(None);
            };
            target_name = name;
            (
                GuildOp::SetPublicNote(GuildNoteEdit {
                    target_guid: named_member(ctx, guid, &target_name),
                    text: note,
                }),
                Reply::Note,
            )
        }
        G::OfficerNote { name, note } => {
            let Some(name) = player_name(&name) else {
                return Ok(None);
            };
            target_name = name;
            (
                GuildOp::SetOfficerNote(GuildNoteEdit {
                    target_guid: named_member(ctx, guid, &target_name),
                    text: note,
                }),
                Reply::Note,
            )
        }
        G::Rank {
            rank_id,
            rights,
            name,
        } => (
            GuildOp::EditRank(GuildRankEdit {
                rank_id,
                rights,
                name,
            }),
            Reply::Rank,
        ),
        G::AddRank { name } => (GuildOp::AddRank { name }, Reply::Rank),
        G::DeleteRank => (GuildOp::DeleteRank, Reply::Rank),
    };
    if let Err(refusal) = guild::apply_op(ctx, guid, actor.account_id, op.clone()) {
        if refusal == GuildRefusal::IgnoringYou {
            let (opcode, body) = codec::build_guild_ignored_raw(&target_name);
            return Err(Rollback::replies(
                vec![super::Packet { opcode, body }],
                refusal.as_tag(),
            ));
        }
        let packet = refused(reply, &op, refusal, &target_name);
        let cause = refusal.as_tag().to_string();
        return Err(match packet {
            Some(packet) => Rollback::reply(packet, cause),
            None => Rollback::silent(cause),
        });
    }
    success.map(encode).transpose()
}

fn command(command: GuildCommand, name: String, result: GuildCommandResult) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_GUILD_COMMAND_RESULT(Box::new(codec::build_guild_command_result(
        command, name, result,
    )))
}

fn not_in_guild() -> ServerOpcodeMessage {
    command(
        GuildCommand::Create,
        String::new(),
        GuildCommandResult::GuildPlayerNotInGuild,
    )
}

fn refused(
    reply: Reply,
    op: &GuildOp,
    refusal: GuildRefusal,
    target: &str,
) -> Option<ServerOpcodeMessage> {
    use GuildCommandResult as R;
    use GuildRefusal as F;
    let mut cmd = GuildCommand::Invite;
    let mut name = String::new();
    let result = match (reply, refusal) {
        (Reply::Silent, _) => return None,
        (_, F::NotInGuild) => return Some(not_in_guild()),
        (Reply::Membership, F::NoPermission | F::NotLeader) => R::GuildPermissionsOrLeader,
        (Reply::Membership, cause) => match (op, cause) {
            (GuildOp::Invite(_), F::NotAllied) => {
                name = target.into();
                R::GuildNotAllied
            }
            (GuildOp::Invite(_), F::AlreadyInGuild) => {
                name = target.into();
                R::AlreadyInGuildS
            }
            (GuildOp::Invite(_), F::AlreadyInvited) => {
                name = target.into();
                R::AlreadyInvitedToGuildS
            }
            (_, F::TargetNotInGuild) => {
                name = target.into();
                R::GuildPlayerNotInGuildS
            }
            (GuildOp::Remove { .. } | GuildOp::Leave, F::LeaderCannotLeave) => {
                cmd = GuildCommand::Quit;
                R::GuildPermissionsOrLeader
            }
            (GuildOp::Remove { .. }, F::RankTooHigh) => {
                cmd = GuildCommand::Quit;
                name = target.into();
                R::GuildRankTooHighS
            }
            (_, F::RankTooHigh) => {
                name = target.into();
                R::GuildRankTooHighS
            }
            (_, F::RankTooLow) => {
                name = target.into();
                R::GuildRankTooLowS
            }
            (_, F::TargetIsSelf) => R::GuildNameInvalid,
            _ => R::GuildPermissionsOrLeader,
        },
        (Reply::Motd | Reply::Note, F::NoPermission) | (Reply::Rank, F::NotLeader) => {
            R::GuildPermissionsOrLeader
        }
        (Reply::Info, F::NoPermission) => {
            cmd = GuildCommand::Create;
            R::GuildPermissionsOrLeader
        }
        (Reply::Note, F::TargetNotInGuild) => {
            name = target.into();
            R::GuildPlayerNotInGuildS
        }
        _ => return None,
    };
    Some(command(cmd, name, result))
}

fn named_member(ctx: &ReducerContext, actor: u64, name: &str) -> u64 {
    let key = name.to_lowercase();
    find_member(ctx, actor, |candidate| candidate.to_lowercase() == key)
}

fn find_member(ctx: &ReducerContext, actor: u64, matches: impl Fn(&str) -> bool) -> u64 {
    let Some(member) = guild::member(ctx, actor) else {
        return 0;
    };
    let mut found = ctx
        .db
        .game_guild_member()
        .by_guild()
        .filter(member.guild_id)
        .filter(|member| matches(&member.name));
    match (found.next(), found.next()) {
        (Some(member), None) => member.character_guid,
        _ => 0,
    }
}

pub(super) fn query(ctx: &ReducerContext, guild_id: u32) -> ServerOpcodeMessage {
    view(ctx, guild_id).map_or_else(not_in_guild, |guild| {
        ServerOpcodeMessage::SMSG_GUILD_QUERY_RESPONSE(Box::new(codec::build_guild_query_response(
            &guild,
        )))
    })
}

fn own_guild(ctx: &ReducerContext, guid: u64) -> Option<codec::GuildView> {
    view(ctx, guild::member(ctx, guid)?.guild_id)
}

pub(super) fn view(ctx: &ReducerContext, id: u32) -> Option<codec::GuildView> {
    let guild = ctx.db.game_guild().guild_id().find(id)?;
    Some(codec::GuildView {
        guild_id: id,
        name: guild.name,
        leader_guid: guild.leader_guid,
        team: guild.team,
        motd: guild.motd,
        info: guild.info,
        emblem_style: guild.emblem_style,
        emblem_color: guild.emblem_color,
        border_style: guild.border_style,
        border_color: guild.border_color,
        background_color: guild.background_color,
        created_micros: guild.created_micros,
        ranks: guild::ranks(ctx, id)
            .into_iter()
            .map(|rank| codec::GuildRankView {
                rank_id: rank.rank_id,
                name: rank.name,
                rights: rank.rights,
            })
            .collect(),
    })
}

fn order_roster(members: &mut [guild::GuildMember]) {
    // The reference's unordered_map visits the founding cohort newest first.
    // Charter members share a timestamp, so break ties by character GUID.
    members.sort_unstable_by_key(|member| {
        std::cmp::Reverse((member.joined_micros, member.character_guid))
    });
}

fn roster_lines(ctx: &ReducerContext, id: u32) -> Vec<codec::GuildRosterLine> {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch().max(0) as u64;
    let mut members: Vec<_> = ctx.db.game_guild_member().by_guild().filter(id).collect();
    order_roster(&mut members);
    members
        .into_iter()
        .map(|member| {
            let mut line = codec::GuildRosterLine {
                guid: member.character_guid,
                name: member.name,
                rank_id: member.rank_id,
                days_offline: Some(0.0),
                public_note: member.public_note,
                officer_note: member.officer_note,
                ..Default::default()
            };
            if let Some(character) = crate::helpers::character_by_guid(ctx, member.character_guid) {
                let entity = ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(member.character_guid);
                line.name = character.name;
                line.chat_tag = entity.as_ref().map_or(0, |entity| entity.chat_tag());
                line.level = entity
                    .as_ref()
                    .map_or(character.level, |entity| entity.level.min(255) as u8);
                line.class = character.class;
                line.zone_id = entity
                    .as_ref()
                    .map_or(character.zone_id, |entity| entity.zone_id);
                line.days_offline = if entity.is_some()
                    || super::has_world_session(ctx, member.character_guid)
                {
                    None
                } else {
                    Some(if character.last_logout_micros == 0 {
                        0.0
                    } else {
                        now.saturating_sub(character.last_logout_micros) as f32 / 86_400_000_000.0
                    })
                };
            }
            if crate::peer::world_shard(ctx).is_some() {
                super::realm_guild::roster_line(ctx, &mut line);
            }
            line
        })
        .collect()
}

fn roster(ctx: &ReducerContext, guild_id: u32, viewer_rank: Option<u32>) -> Option<super::Packet> {
    let guild = view(ctx, guild_id)?;
    Some(roster_message(
        &guild,
        roster_lines(ctx, guild_id),
        viewer_rank,
    ))
}

fn roster_message(
    guild: &codec::GuildView,
    mut lines: Vec<codec::GuildRosterLine>,
    viewer_rank: Option<u32>,
) -> super::Packet {
    // SendGuildRoster has no viewing session for a rank broadcast.
    if !viewer_rank.is_some_and(|rank| has_right(guild.rank_rights(rank), rights::VIEWOFFNOTE)) {
        for line in &mut lines {
            line.officer_note.clear();
        }
    }
    codec::build_guild_roster(guild, lines)
}

pub(super) fn event_roster(ctx: &ReducerContext, event: &GuildEvent) -> Option<super::Packet> {
    let viewer_rank = match event.kind {
        event_kind::ROSTER_REFRESH => None,
        event_kind::ROSTER_TO_ACTOR => {
            let member = guild::member(ctx, event.recipient_guid)?;
            if member.guild_id != event.guild_id {
                return None;
            }
            Some(member.rank_id)
        }
        _ => return None,
    };
    roster(ctx, event.guild_id, viewer_rank)
}

pub(crate) fn membership_changed(
    ctx: &ReducerContext,
    previous: Option<&guild::GuildMember>,
    current: Option<&guild::GuildMember>,
) {
    let fields = |member: &guild::GuildMember| (member.guild_id, member.rank_id);
    let old = previous.map(fields).unwrap_or_default();
    let new = current.map(fields).unwrap_or_default();
    if old == new {
        return;
    }
    let guid = current
        .or(previous)
        .expect("membership changed")
        .character_guid;
    let (opcode, body) = codec::build_changed_guild_values(
        guid,
        (old.0 != new.0).then_some(new.0),
        (old.1 != new.1).then_some(new.1),
    );
    super::visibility::broadcast(ctx, guid, opcode, body, false);
}

pub(super) fn rank_query(
    ctx: &ReducerContext,
    event: &GuildEvent,
    viewer: u64,
) -> Option<super::Packet> {
    if event.kind != event_kind::ROSTER_REFRESH || viewer != event.subject_guid {
        return None;
    }
    let guild = view(ctx, event.guild_id)?;
    Some(super::bounded(
        ServerOpcodeMessage::SMSG_GUILD_QUERY_RESPONSE(Box::new(
            codec::build_guild_query_response(&guild),
        )),
    ))
}

pub(crate) fn event(ctx: &ReducerContext, event: &GuildEvent) {
    if super::realm_guild::event(ctx, event) {
        return;
    }
    if event_kind::is_petition(event.kind) {
        super::petition::event(ctx, event);
        return;
    }
    let recipients: Vec<_> = if event.recipient_guid != 0 {
        super::world_session(ctx, event.recipient_guid)
            .into_iter()
            .collect()
    } else {
        ctx.db
            .game_guild_member()
            .by_guild()
            .filter(event.guild_id)
            .filter(|member| {
                event.kind != event_kind::SIGNED_ON || member.character_guid != event.subject_guid
            })
            .filter_map(|member| super::world_session(ctx, member.character_guid))
            .collect()
    };
    if recipients.is_empty() {
        return;
    }
    if matches!(
        event.kind,
        event_kind::ROSTER_TO_ACTOR | event_kind::ROSTER_REFRESH
    ) {
        let Some(packet) = event_roster(ctx, event) else {
            return;
        };
        for player in recipients {
            if let Some(query) = rank_query(ctx, event, player.character_guid) {
                super::send_raw(ctx, player.connection_id, query.opcode, query.body, false);
            }
            super::send_raw(
                ctx,
                player.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
        return;
    }
    let (opcode, body) = match event.kind {
        event_kind::INVITE => {
            let packet = super::bounded(ServerOpcodeMessage::SMSG_GUILD_INVITE(Box::new(
                codec::build_guild_invite(
                    event.strings.first().cloned().unwrap_or_default(),
                    event.strings.get(1).cloned().unwrap_or_default(),
                ),
            )));
            (packet.opcode, packet.body)
        }
        event_kind::DECLINE => {
            codec::build_guild_decline_raw(event.strings.first().map_or("", String::as_str))
        }
        _ => codec::build_guild_event_raw(event.kind, &event.strings, event.subject_guid),
    };
    for player in recipients {
        super::send_raw(ctx, player.connection_id, opcode, body.clone(), false);
    }
}

pub(super) fn presence(ctx: &ReducerContext, guid: u64, login: Option<ConnectionId>) {
    if crate::peer::realm_shard(ctx).is_some() {
        return;
    }
    // A fresh login also discards invitations left by an interrupted session.
    guild::membership::GuildInvite::delete(ctx, guid);
    if guild::member(ctx, guid).is_none() {
        return;
    }
    let Some(character) = crate::helpers::character_by_guid(ctx, guid) else {
        return;
    };
    let op = if let Some(connection) = login {
        if let Some(guild) = own_guild(ctx, guid) {
            let (opcode, body) = codec::build_guild_event_raw(event_kind::MOTD, &[guild.motd], 0);
            super::send_raw(ctx, connection, opcode, body, false);
        }
        GuildOp::SignOn {
            actor_name: character.name,
        }
    } else {
        GuildOp::SignOff
    };
    if let Err(refusal) = guild::apply_op(ctx, guid, character.account_id, op) {
        spacetimedb::log::warn!("guild presence of {guid}: {}", refusal.as_tag());
    }
}

fn create(leader: &Actor, gm_level: u8, name: String) -> GuildOp {
    GuildOp::GmCreate(GuildGmCreate {
        leader_guid: leader.guid,
        leader_name: leader.name.clone(),
        leader_team: leader.team,
        leader_realm_account: leader.account_id,
        gm_level,
        name,
    })
}

pub(super) fn is_dot_command(text: &str) -> bool {
    text.strip_prefix(".guild")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

pub(super) fn dot_command(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    text: &str,
) -> Result<(), Rollback> {
    let character =
        crate::helpers::character_by_guid(ctx, actor.guid).ok_or("Character is not available")?;
    if crate::peer::realm_shard(ctx).is_some() {
        return super::realm_guild::dot_command(ctx, actor, text);
    }
    let result = (|| {
        let gm_level = crate::auth::gm_level(ctx, character.account_id);
        if gm_level == 0 {
            return Err("permission denied".to_string());
        }
        let (leader_name, name) =
            parse_create(text).ok_or("usage: .guild create [<leader>] \"<name>\"")?;
        let account_id = character.account_id;
        let leader = match leader_name {
            // The named Character, or the selection, or the GM with none, and online, as
            // vmangos's `ExtractPlayerTarget` finds only an online player.
            Some(name) => crate::helpers::character_by_name(ctx, name)
                .filter(|leader| super::has_world_session(ctx, leader.guid))
                .ok_or_else(|| format!("no player named {name}"))?,
            None if actor.target_guid == 0 => character,
            None => crate::helpers::character_by_guid(ctx, actor.target_guid)
                .filter(|leader| super::has_world_session(ctx, leader.guid))
                .ok_or("no player selected")?,
        };
        guild::apply_op(
            ctx,
            actor.guid,
            account_id,
            create(&Actor::from(&leader), gm_level, name.into()),
        )
        .map_err(|refusal| match refusal {
            GuildRefusal::NotGameMaster => "permission denied".into(),
            GuildRefusal::AlreadyInGuild => format!("{} is already in a guild", leader.name),
            _ => "guild not created".into(),
        })
    })();
    result.map_err(|cause| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
                cause.clone(),
            ))),
            cause,
        )
    })
}

pub(super) fn parse_create(text: &str) -> Option<(Option<&str>, &str)> {
    let rest = text.strip_prefix(".guild")?.trim_start();
    let (subcommand, rest) = rest.split_once(char::is_whitespace)?;
    if !subcommand.eq_ignore_ascii_case("create") {
        return None;
    }
    let rest = rest.trim();
    let (leader, quoted) = if rest.starts_with('"') {
        (None, rest)
    } else {
        let (leader, quoted) = rest.split_once(char::is_whitespace)?;
        (Some(leader), quoted.trim_start())
    };
    let name = quoted.strip_prefix('"')?.strip_suffix('"')?;
    (!name.is_empty() && !name.contains('"')).then_some((leader, name))
}

#[cfg(test)]
mod tests {
    use super::{codec, guild, order_roster, player_name, rights, roster_message};

    #[test]
    fn founding_roster_matches_the_ten_member_trace() {
        let mut members =
            [104, 105, 103, 108, 110, 109, 111, 102, 106, 107].map(|guid| guild::GuildMember {
                character_guid: guid,
                guild_id: 1,
                rank_id: if guid == 102 { 0 } else { 4 },
                name: guid.to_string(),
                public_note: String::new(),
                officer_note: String::new(),
                realm_account_id: guid,
                joined_micros: 1,
            });
        order_roster(&mut members);
        assert_eq!(
            members.map(|member| member.character_guid),
            [111, 110, 109, 108, 107, 106, 105, 104, 103, 102]
        );
    }

    #[test]
    fn only_a_direct_roster_with_permission_includes_officer_notes() {
        let guild = codec::GuildView {
            ranks: vec![codec::GuildRankView {
                rank_id: 1,
                rights: rights::VIEWOFFNOTE,
                ..Default::default()
            }],
            ..Default::default()
        };
        let body = |rank| {
            let line = codec::GuildRosterLine {
                public_note: "public".into(),
                officer_note: "private".into(),
                ..Default::default()
            };
            roster_message(&guild, vec![line], rank).body
        };
        assert!(body(Some(1)).ends_with(b"public\0private\0"));
        assert!(body(Some(4)).ends_with(b"public\0\0"));
        assert!(body(None).ends_with(b"public\0\0"));
    }

    #[test]
    fn guild_requests_normalize_names_before_lookup_and_refusal() {
        assert_eq!(player_name("bOB").as_deref(), Some("Bob"));
        assert_eq!(player_name("ßÉTA").as_deref(), Some("ẞéta"));
        assert_eq!(player_name("ёЖ").as_deref(), Some("Ёж"));
        assert_eq!(player_name("Ken").as_deref(), Some("Ken"));
        assert_eq!(player_name(""), None);
        assert!(player_name(&"é".repeat(15)).is_some());
        assert_eq!(player_name(&"é".repeat(16)), None);
    }
}
