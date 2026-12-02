use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        CMSG_MESSAGECHAT_ChatType, PartyOperation, PartyResult, SMSG_CHAT_PLAYER_NOT_FOUND,
        SMSG_NOTIFICATION,
    },
};
use lyracore_shared::chat::{broadcast_chat, chat_kind, chat_tag_for, language, ChatRefusal};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{bounded as packet, game_native_player, NativeWorldConnection, Rollback, Unhandled};
use crate::{
    aoi::game_aoi_viewer,
    away::game_character_away,
    chat::{
        game_character_contact, game_system_message_event, ChatEvent, EmoteEvent,
        SystemMessageEvent,
    },
    game_creature_template, game_world_entity,
    realm_chat::{
        RealmChatLine, RealmChatRequest, SpeakerFacts, WhisperRequest, WhisperTargetFacts,
    },
    WorldEntity,
};

pub(super) fn kind(chat: &CMSG_MESSAGECHAT_ChatType) -> Option<u8> {
    Some(match chat {
        CMSG_MESSAGECHAT_ChatType::Say => chat_kind::SAY,
        CMSG_MESSAGECHAT_ChatType::Yell => chat_kind::YELL,
        CMSG_MESSAGECHAT_ChatType::Emote => chat_kind::EMOTE,
        CMSG_MESSAGECHAT_ChatType::Party => chat_kind::PARTY,
        CMSG_MESSAGECHAT_ChatType::Raid => chat_kind::RAID,
        CMSG_MESSAGECHAT_ChatType::RaidLeader => chat_kind::RAID_LEADER,
        CMSG_MESSAGECHAT_ChatType::RaidWarning => chat_kind::RAID_WARNING,
        CMSG_MESSAGECHAT_ChatType::Guild => chat_kind::GUILD,
        CMSG_MESSAGECHAT_ChatType::Officer => chat_kind::OFFICER,
        CMSG_MESSAGECHAT_ChatType::Channel { .. } => chat_kind::CHANNEL,
        CMSG_MESSAGECHAT_ChatType::Whisper { .. } => chat_kind::WHISPER,
        CMSG_MESSAGECHAT_ChatType::Afk => chat_kind::AFK,
        CMSG_MESSAGECHAT_ChatType::Dnd => chat_kind::DND,
        _ => return None,
    })
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let id = connection.connection_id;
    match &message {
        ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) => {
            let Some((actor, speaker)) = admit(ctx, connection, guid, &message)? else {
                return Ok(());
            };
            if let Some(as_leader) = super::battleground::chat_kind(&chat.chat_type) {
                super::battleground::team_chat(
                    ctx,
                    guid,
                    as_leader,
                    chat.language.as_int(),
                    &chat.message,
                    speaker.chat_tag,
                );
                return Ok(());
            }
            let Some(kind) = kind(&chat.chat_type) else {
                return Ok(());
            };
            if kind == chat_kind::SAY && chat.message.starts_with('.') {
                if super::guild::is_dot_command(&chat.message) {
                    return Ok(super::guild::dot_command(ctx, &actor, &chat.message)?);
                }
                let applied = crate::gm::apply_gm_command(ctx, actor, chat.message.clone())
                    .map_err(|cause| {
                        Rollback::reply(
                            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
                                codec::build_gm_system_message(cause.clone()),
                            )),
                            cause,
                        )
                    });
                return Ok(applied?);
            }
            if matches!(kind, chat_kind::AFK | chat_kind::DND) {
                return Ok(crate::away::apply_set_away(
                    ctx,
                    actor,
                    kind,
                    chat.message.clone(),
                )?);
            }
            if let CMSG_MESSAGECHAT_ChatType::Whisper { target_player } = &chat.chat_type {
                return Ok(whisper(
                    ctx,
                    id,
                    guid,
                    speaker,
                    chat.language.as_int(),
                    chat.message.clone(),
                    target_player.clone(),
                )?);
            }
            if matches!(kind, chat_kind::SAY | chat_kind::YELL | chat_kind::EMOTE) {
                let broadcast = match kind {
                    chat_kind::YELL => broadcast_chat::YELL,
                    chat_kind::EMOTE => broadcast_chat::EMOTE,
                    _ => broadcast_chat::SAY,
                };
                use crate::chat::SpeechRefusal;
                return match crate::chat::speak(
                    ctx,
                    actor,
                    broadcast,
                    chat.language.as_int(),
                    chat.message.clone(),
                ) {
                    Err(SpeechRefusal::Language(refusal)) => {
                        Ok(refused(ctx, id, guid, kind, String::new(), refusal)?)
                    }
                    // The client gets no reply for a dead speaker or an empty line.
                    Ok(())
                    | Err(
                        SpeechRefusal::DeadSpeaker
                        | SpeechRefusal::EmptyMessage
                        | SpeechRefusal::UnsupportedChatType(_),
                    ) => Ok(()),
                };
            }
            let channel_name = match &chat.chat_type {
                CMSG_MESSAGECHAT_ChatType::Channel { channel } => channel.clone(),
                _ => String::new(),
            };
            if let Err(refusal) = crate::realm_chat::apply_chat(
                ctx,
                guid,
                RealmChatRequest {
                    kind,
                    language: chat.language.as_int(),
                    channel_name: channel_name.clone(),
                    target_guid: 0,
                    message: chat.message.clone(),
                    speaker,
                },
            ) {
                return Ok(refused(ctx, id, guid, kind, channel_name, refusal)?);
            }
        }
        ClientOpcodeMessage::CMSG_TEXT_EMOTE(emote) => {
            let Some((actor, _)) = admit(ctx, connection, guid, &message)? else {
                return Ok(());
            };
            if !actor.dead {
                crate::chat::apply_send_emote(
                    ctx,
                    actor,
                    emote.text_emote.as_int(),
                    emote.emote,
                    emote.target.guid(),
                )?;
            }
        }
        ClientOpcodeMessage::CMSG_CHAT_IGNORED(ignored) => {
            let Some((_, speaker)) = admit(ctx, connection, guid, &message)? else {
                return Ok(());
            };
            if let Some(character) = crate::helpers::character_by_guid(ctx, guid) {
                let _ = crate::realm_chat::apply_chat(
                    ctx,
                    guid,
                    RealmChatRequest {
                        kind: chat_kind::IGNORED,
                        language: language::UNIVERSAL,
                        channel_name: String::new(),
                        target_guid: ignored.guid.guid(),
                        message: character.name,
                        speaker,
                    },
                );
            }
        }
        ClientOpcodeMessage::CMSG_EMOTE(_) => {
            admit(ctx, connection, guid, &message)?;
        }
        _ => return Err(Unhandled::Declined(message)),
    }
    Ok(())
}

/// The Gates every chat request passes first; `None` when one of them ended the request.
fn admit(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: &ClientOpcodeMessage,
) -> Result<Option<(crate::WorldEntity, SpeakerFacts)>, Rollback> {
    let actor = super::available_entity(ctx, guid)?;
    let id = connection.connection_id;
    if let Some(notice) = super::chat_flood::judge(ctx, connection.clone(), &actor, message) {
        super::send(ctx, id, notice, false)?;
        return Ok(None);
    }
    if matches!(message, ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) if kind(&chat.chat_type).is_some_and(super::realm_party::is_realm_chat))
        && super::realm_party::submit(ctx, id, guid, message)?
    {
        return Ok(None);
    }
    let needs_ground_actor = match message {
        ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) => matches!(
            chat.chat_type,
            CMSG_MESSAGECHAT_ChatType::Say
                | CMSG_MESSAGECHAT_ChatType::Yell
                | CMSG_MESSAGECHAT_ChatType::Emote
                | CMSG_MESSAGECHAT_ChatType::Afk
                | CMSG_MESSAGECHAT_ChatType::Dnd
        ),
        ClientOpcodeMessage::CMSG_TEXT_EMOTE(_) => true,
        _ => false,
    };
    if needs_ground_actor && crate::taxi::reject_action_while_in_flight(ctx, guid).is_err() {
        return Ok(None);
    }
    let speaker = SpeakerFacts {
        race: actor.race(),
        chat_tag: chat_tag_for(actor.player_flags),
    };
    Ok(Some((actor, speaker)))
}

fn refused(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    kind: u8,
    channel: String,
    refusal: ChatRefusal,
) -> Result<(), Rollback> {
    if let Some(packet) = refusal_packet(guid, kind, channel, refusal) {
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    }
    Ok(())
}

pub(super) fn refusal_packet(
    guid: u64,
    kind: u8,
    channel: String,
    refusal: ChatRefusal,
) -> Option<lyracore_protocol::world::Packet> {
    let response = match refusal {
        ChatRefusal::UnknownLanguage => {
            ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
                notification: "You don't know that language".into(),
            }))
        }
        ChatRefusal::WrongFaction => ServerOpcodeMessage::SMSG_CHAT_WRONG_FACTION,
        ChatRefusal::NotInGroup if kind == chat_kind::PARTY => {
            ServerOpcodeMessage::SMSG_PARTY_COMMAND_RESULT(Box::new(
                codec::build_party_command_result(
                    PartyOperation::Leave,
                    String::new(),
                    PartyResult::NotInGroup,
                ),
            ))
        }
        ChatRefusal::Channel(refusal) => {
            let (opcode, body) = codec::channel::notify(&codec::channel::ChannelNoticeView {
                notice: refusal.notice(),
                channel_name: channel,
                subject_guid: guid,
                ..Default::default()
            });
            return Some(lyracore_protocol::world::Packet { opcode, body });
        }
        _ => return None,
    };
    Some(packet(response))
}

fn whisper_refusal(message: &str, race: u8, language: u32) -> Option<ChatRefusal> {
    crate::chat::normalized_message(message)
        .ok_or(ChatRefusal::EmptyMessage)
        .and_then(|_| lyracore_shared::chat::speakable_language(chat_kind::WHISPER, race, language))
        .err()
}

pub(super) fn ignores(ctx: &ReducerContext, listener: u64, speaker: u64) -> bool {
    ctx.db
        .game_character_contact()
        .by_owner()
        .filter(listener)
        .any(|contact| contact.is_ignore && contact.target_guid == speaker)
}

fn whisper(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    speaker: SpeakerFacts,
    language: u32,
    message: String,
    target_name: String,
) -> Result<(), Rollback> {
    // A whisper the Realm Shard would refuse never leaves this Shard.
    if let Some(refusal) = whisper_refusal(&message, speaker.race, language) {
        return refused(
            ctx,
            connection,
            guid,
            chat_kind::WHISPER,
            String::new(),
            refusal,
        );
    }
    if super::realm_communication::whisper(
        ctx,
        connection,
        super::realm_communication::Whisper {
            speaker,
            language,
            message: message.clone(),
            target_name: target_name.clone(),
        },
    )? {
        return Ok(());
    }
    let target = crate::helpers::character_by_name(ctx, &target_name)
        .filter(|target| super::has_world_session(ctx, target.guid));
    let Some(target) = target else {
        return Ok(super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_CHAT_PLAYER_NOT_FOUND(Box::new(SMSG_CHAT_PLAYER_NOT_FOUND {
                name: target_name,
            })),
            false,
        )?);
    };
    let away = ctx
        .db
        .game_character_away()
        .character_guid()
        .find(target.guid);
    let request = WhisperRequest {
        language,
        message,
        speaker,
        target: WhisperTargetFacts {
            guid: target.guid,
            race: target.race,
            name: target.name,
            ignores_speaker: ignores(ctx, target.guid, guid),
            away_kind: away.as_ref().map_or(0, |away| away.kind),
            away_message: away.map_or_else(String::new, |away| away.message),
        },
    };
    match crate::realm_chat::whisper_lines(guid, request) {
        Ok(lines) => {
            for line in lines {
                crate::realm_chat::emit(ctx, line);
            }
            Ok(())
        }
        Err(refusal) => refused(
            ctx,
            connection,
            guid,
            chat_kind::WHISPER,
            String::new(),
            refusal,
        ),
    }
}

pub(crate) fn realm_chat_line(ctx: &ReducerContext, line: &RealmChatLine) {
    let Some(message) = codec::build_realm_chat_line(
        line.kind,
        line.speaker_guid,
        line.language,
        line.chat_tag,
        line.channel_name.clone(),
        line.message.clone(),
    ) else {
        return;
    };
    let packet = packet(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(message)));
    for &recipient in &line.recipients {
        if !line.ignorable || !ignores(ctx, recipient, line.speaker_guid) {
            super::send_raw_to_character(ctx, recipient, packet.opcode, packet.body.clone());
        }
    }
}

pub(super) fn replay_system_messages(ctx: &ReducerContext, guid: u64) {
    if crate::helpers::character_by_guid(ctx, guid).is_none() {
        return;
    }
    let mut pending = ctx
        .db
        .game_system_message_event()
        .by_recipient()
        .filter(guid)
        .collect::<Vec<_>>();
    pending.sort_unstable_by_key(|event| event.id);
    for event in pending {
        system_message(ctx, &event);
    }
}

pub(crate) fn system_message(ctx: &ReducerContext, event: &SystemMessageEvent) {
    let packet = packet(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(event.message.clone()),
    )));
    super::send_raw_to_character(ctx, event.recipient_guid, packet.opcode, packet.body);
}

fn nearby(ctx: &ReducerContext, speaker: &WorldEntity, radius: f32) -> Vec<WorldEntity> {
    // A viewer's cell can lag its position by the AOI hysteresis margin.
    let speaker_at = crate::world::position(ctx, speaker);
    let (gx0, gx1, gy0, gy1) = lyracore_shared::spatial::covering_cell_box(
        speaker_at.x,
        speaker_at.y,
        radius + lyracore_shared::spatial::AOI_HYSTERESIS_YD,
    );
    let mut listeners = Vec::new();
    for gx in gx0..=gx1 {
        for gy in gy0..=gy1 {
            let cell = lyracore_shared::spatial::grid_cell_id(gx, gy);
            for viewer in ctx.db.game_aoi_viewer().by_cell().filter((
                speaker.map_id,
                speaker.instance_id,
                cell,
            )) {
                if let Some(listener) = ctx.db.game_world_entity().guid().find(viewer.guid) {
                    if in_range(ctx, speaker, speaker_at, &listener, radius) {
                        listeners.push(listener);
                    }
                }
            }
        }
    }
    listeners
}

fn in_range(
    ctx: &ReducerContext,
    speaker: &WorldEntity,
    speaker_at: crate::world::Position,
    listener: &WorldEntity,
    radius: f32,
) -> bool {
    crate::helpers::in_same_partition(listener, speaker.map_id, speaker.instance_id)
        && crate::world::position(ctx, listener).dist_2d_sq(&speaker_at) <= radius * radius
}

pub(crate) fn speech(ctx: &ReducerContext, speaker: &WorldEntity, event: &ChatEvent) {
    let name = if speaker.is_player() {
        None
    } else {
        let Some(template) = ctx.db.game_creature_template().entry().find(speaker.entry) else {
            return;
        };
        Some(template.name)
    };
    let message = packet(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_chat_message_to(
            speaker.guid,
            name,
            event.target_guid,
            event.chat_type,
            event.language,
            event.message.clone(),
            if speaker.is_player() {
                chat_tag_for(speaker.player_flags)
            } else {
                0
            },
        ),
    )));
    if event.chat_type == broadcast_chat::CREATURE_WHISPER {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(event.target_guid)
            .is_some_and(|target| {
                crate::helpers::in_same_partition(&target, speaker.map_id, speaker.instance_id)
            })
        {
            super::send_raw_to_character(
                ctx,
                event.target_guid,
                message.opcode,
                message.body.clone(),
            );
        }
    } else if broadcast_chat::is_zone_wide(event.chat_type) {
        if speaker.zone_id == 0 {
            return;
        }
        for owner in ctx
            .db
            .game_native_player()
            .by_zone()
            .filter(speaker.zone_id)
        {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(owner.character_guid)
                .is_some_and(|target| {
                    crate::helpers::in_same_partition(&target, speaker.map_id, speaker.instance_id)
                })
            {
                super::send_raw_to_character(
                    ctx,
                    owner.character_guid,
                    message.opcode,
                    message.body.clone(),
                );
            }
        }
    } else {
        let radius = if matches!(
            event.chat_type,
            broadcast_chat::YELL | broadcast_chat::CREATURE_BOSS_EMOTE
        ) {
            300.0
        } else {
            25.0
        };
        for listener in nearby(ctx, speaker, radius) {
            if event.chat_type != broadcast_chat::EMOTE
                || lyracore_shared::faction::same_team(speaker.race(), listener.race())
            {
                super::send_raw_to_character(
                    ctx,
                    listener.guid,
                    message.opcode,
                    message.body.clone(),
                );
            }
        }
    }
}

pub(crate) fn text_emote(ctx: &ReducerContext, speaker: &WorldEntity, event: &EmoteEvent) {
    let target_name = crate::helpers::character_by_guid(ctx, event.target_guid)
        .map(|c| c.name)
        .or_else(|| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(event.target_guid)
                .and_then(|e| ctx.db.game_creature_template().entry().find(e.entry))
                .map(|c| c.name)
        });
    let text = codec::build_text_emote(
        speaker.guid,
        event.text_emote,
        event.emote_anim,
        target_name,
    )
    .map(|message| packet(ServerOpcodeMessage::SMSG_TEXT_EMOTE(Box::new(message))));
    let animation = codec::build_emote_anim(speaker.guid, event.emote_anim)
        .map(|message| packet(ServerOpcodeMessage::SMSG_EMOTE(Box::new(message))));
    for listener in nearby(ctx, speaker, broadcast_chat::TEXT_EMOTE_RANGE_YD) {
        if let Some(text) = &text {
            super::send_raw_to_character(ctx, listener.guid, text.opcode, text.body.clone());
        }
        if let Some(animation) = &animation {
            super::send_raw_to_character(
                ctx,
                listener.guid,
                animation.opcode,
                animation.body.clone(),
            );
        }
    }
}

pub(crate) fn creature_sound(ctx: &ReducerContext, source_guid: u64, sound_id: u32, chat_type: u8) {
    if sound_id == 0 {
        return;
    }
    let packet = packet(ServerOpcodeMessage::SMSG_PLAY_SOUND(
        lyracore_protocol::messages::vanilla::SMSG_PLAY_SOUND { sound_id },
    ));
    if !broadcast_chat::is_zone_wide(chat_type) {
        return super::visibility::broadcast(ctx, source_guid, packet.opcode, packet.body, false);
    }
    let Some(source) = ctx.db.game_world_entity().guid().find(source_guid) else {
        return;
    };
    let zone = if matches!(source.map_id, 0 | 1) {
        let at = crate::world::position(ctx, &source);
        let Some(zone) =
            crate::terrain::zone_id_at(ctx, source.map_id, at.x, at.y).filter(|zone| *zone != 0)
        else {
            return;
        };
        Some(zone)
    } else {
        None
    };
    for owner in ctx.db.game_native_player().iter() {
        if zone.is_some_and(|zone| zone != owner.zone_id) {
            continue;
        }
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(owner.character_guid)
            .is_some_and(|target| {
                crate::helpers::in_same_partition(&target, source.map_id, source.instance_id)
            })
        {
            super::send_raw_to_character(
                ctx,
                owner.character_guid,
                packet.opcode,
                packet.body.clone(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::whisper_refusal;
    use lyracore_shared::chat::{language, ChatRefusal};

    #[test]
    fn a_whisper_the_realm_shard_would_refuse_is_refused_before_it_leaves() {
        assert_eq!(
            whisper_refusal("hi", 1, language::ADDON),
            Some(ChatRefusal::UnsupportedKind)
        );
        assert_eq!(
            whisper_refusal("   ", 1, language::COMMON),
            Some(ChatRefusal::EmptyMessage)
        );
        // A whisper reaches its target in Universal whatever language its speaker chose.
        assert_eq!(whisper_refusal("hi", 1, language::ORCISH), None);
        assert_eq!(whisper_refusal("hi", 1, language::COMMON), None);
    }
}
