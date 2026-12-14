mod info;
mod recovery;
use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        CMSG_MESSAGECHAT_ChatType, Emote, PartyOperation, PartyResult, TextEmote,
        SMSG_CHAT_PLAYER_NOT_FOUND, SMSG_NOTIFICATION,
    },
};
use lyracore_shared::chat::{broadcast_chat, chat_kind, language, ChatRefusal};
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::{bounded as packet, game_native_player, NativeWorldConnection, Rollback, Unhandled};
use crate::creatures::eventai::SoundPlayback;
use crate::{
    aoi::game_aoi_viewer,
    away::game_character_away,
    chat::{
        game_character_contact, game_system_message_event, ChatEvent, EmoteEvent,
        SystemMessageEvent,
    },
    game_creature_template, game_world_entity,
    realm_chat::{
        RealmChatLine, RealmChatRequest, SpeakerFacts, WhisperRanks, WhisperRequest,
        WhisperTargetFacts,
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

#[derive(Debug, PartialEq, Eq)]
enum CommandRoute {
    Player,
    // Only the original dot-in-SAY path may invoke privileged or alpha test tools.
    DotSay,
}

fn command_route(chat: &CMSG_MESSAGECHAT_ChatType, lang: u32, text: &str) -> Option<CommandRoute> {
    use CMSG_MESSAGECHAT_ChatType as Chat;
    if lang == language::ADDON || matches!(chat, Chat::Afk | Chat::Dnd) {
        return None;
    }
    let [prefix @ (b'.' | b'!'), second, ..] = text.as_bytes() else {
        return None;
    };
    if prefix == second {
        return None;
    }
    if *prefix == b'.' && matches!(chat, Chat::Say) {
        Some(CommandRoute::DotSay)
    } else {
        Some(CommandRoute::Player)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PlayerCommand {
    PersonalXpRate(Option<String>),
    Account,
    ClearAccountData,
    Save,
    Start,
    Unstuck,
    Dismount,
    Commands,
    Help,
    HelpTopic(&'static str),
    ServerMotd,
    ServerInfo,
    GmInGame,
    WhisperRestriction(Option<bool>),
    InvalidWhisperRestriction,
}

// ShowHelpForSubCommands lists SEC_PLAYER entries in table order, including
// commands whose handlers are still missing here and the unnamed account leaf.
const COMMANDS: &str = "Commands available to you:
    account ...
    gm ...
    server ...
    commands
    dismount
    help
    save
    start
    unstuck
    wr";
const NO_HELP: &str = "There is no help for that command";
const NO_COMMAND: &str = "There is no such command";

fn command_parts(body: &str) -> (&str, &str) {
    let (name, args) = body.split_once(' ').unwrap_or((body, ""));
    (name, args.trim_start_matches(' '))
}

fn abbreviation(name: &str, full: &str, min: usize) -> bool {
    name.len() >= min
        && full
            .get(..name.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
}

// The stock command table supplies no help text for player leaves.
fn player_help(topic: &str) -> &'static str {
    let (name, args) = command_parts(topic);
    let (sub, _) = command_parts(args);
    if abbreviation(name, "account", 1) {
        if abbreviation(sub, "cleardata", 2)
            || abbreviation(sub, "lock", 1)
            || abbreviation(sub, "password", 1)
        {
            return NO_HELP;
        }
        return "Command account have subcommands:\n    cleardata\n    lock\n    password\n    ";
    }
    if abbreviation(name, "gm", 1) {
        return if abbreviation(sub, "ingame", 1) {
            NO_HELP
        } else {
            "Command gm have subcommands:\n    ingame"
        };
    }
    if abbreviation(name, "server", 1) {
        return if abbreviation(sub, "info", 2) || abbreviation(sub, "motd", 1) {
            NO_HELP
        } else {
            "Command server have subcommands:\n    info\n    motd"
        };
    }
    if abbreviation(name, "modify", 1) {
        return if abbreviation(sub, "xprate", 1) {
            NO_HELP
        } else {
            "Command modify have subcommands:\n    xprate"
        };
    }
    if abbreviation(name, "commands", 2)
        || abbreviation(name, "dismount", 3)
        || abbreviation(name, "help", 2)
        || abbreviation(name, "save", 2)
        || abbreviation(name, "start", 2)
        || abbreviation(name, "unstuck", 3)
        || abbreviation(name, "wr", 2)
    {
        NO_HELP
    } else {
        NO_COMMAND
    }
}

fn patch_name(patch: u32) -> &'static str {
    match patch {
        0 => "Patch 1.2: Mysteries of Maraudon",
        1 => "Patch 1.3: Ruins of the Dire Maul",
        2 => "Patch 1.4: The Call to War",
        3 => "Patch 1.5: Battlegrounds",
        4 => "Patch 1.6: Assault on Blackwing Lair",
        5 => "Patch 1.7: Rise of the Blood God",
        6 => "Patch 1.8: Dragons of Nightmare",
        7 => "Patch 1.9: The Gates of Ahn'Qiraj",
        8 => "Patch 1.10: Storms of Azeroth",
        9 => "Patch 1.11: Shadow of the Necropolis",
        // World::LoadConfigSettings caps WowPatch at MAX_CONTENT_PATCH.
        _ => "Patch 1.12: Drums of War",
    }
}

fn server_motd(ctx: &ReducerContext, guid: u64) -> String {
    use crate::package_config::game_package_config;
    let welcome = ctx
        .db
        .game_package_config()
        .by_package_key()
        .filter(("chat", "Motd"))
        .next()
        .map_or_else(
            || "Welcome to World of Warcraft!".to_owned(),
            |row| row.value,
        );
    let patch = patch_name(crate::realm_chat::level_setting(ctx, "WowPatch", 10));
    let mut template = "Current Message of the day: \n%s".to_owned();
    super::locale::apply(
        ctx,
        super::locale::viewer(ctx, guid),
        lyracore_shared::constants::localized_text::SYSTEM,
        56,
        &mut template,
    );
    let mut reply = template.replacen("%s", &format!("{welcome}\n{patch} is now live!"), 1);
    // PSendSysMessage formats into a 2048-byte buffer including the terminator.
    reply.truncate(reply.floor_char_boundary(2047));
    reply
}

// "w" selects wchange. Keep staff preferences out of the player command tree.
fn is_staff_whispers(body: &str) -> bool {
    abbreviation(command_parts(body).0, "whispers", 2)
}

const INVALID_ON_OFF: &str = "Incorrect value, use on or off";

fn on_off(arg: &str) -> Result<Option<bool>, ()> {
    match arg {
        "" => Ok(None),
        "on" | "ON" => Ok(Some(true)),
        "off" | "OFF" => Ok(Some(false)),
        _ => Err(()),
    }
}

fn check_personal_rate(raw: &str, min: f32, max: f32, gm: bool) -> Result<f32, String> {
    let rate = raw
        .parse::<f32>()
        .ok()
        .filter(|rate| rate.is_finite())
        .ok_or_else(|| NO_HELP.to_string())?;
    if rate < min {
        return Err(format!("You can't set XP rate below {min}!"));
    }
    if !gm && rate > max {
        return Err(format!("You can't set XP rate above {max}!"));
    }
    Ok(rate)
}

fn modify_xp(ctx: &ReducerContext, guid: u64, raw: Option<String>) -> String {
    let bound = |key| {
        crate::package_config::config_row(ctx, "world", key)
            .and_then(|row| row.value.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(1.0)
    };
    let gm = crate::helpers::account_rank(ctx, guid) >= 3;
    let rate = match check_personal_rate(
        raw.as_deref().unwrap_or(""),
        bound("Rate.XP.Personal.Min"),
        bound("Rate.XP.Personal.Max"),
        gm,
    ) {
        Ok(rate) => rate,
        Err(message) => return message,
    };
    let target = if gm {
        super::available_entity(ctx, guid)
            .ok()
            .map_or(0, |actor| actor.target_guid)
    } else {
        0
    };
    let (target, whose) = if target == 0 || target == guid {
        (guid, "your".to_string())
    } else {
        let Some(character) = crate::helpers::character_by_guid(ctx, target)
            .filter(|_| super::has_world_session(ctx, target))
        else {
            return "No character selected.".into();
        };
        (target, format!("{}'s", character.name))
    };
    crate::xp::set_personal_rate(ctx, target, rate);
    format!("You have changed {whose} XP rate to {rate} times normal experience gain.")
}

// FindCommand takes the first prefix in table order, before checking availability.
// "s" belongs to server, "d" to debug and "di" to die. Never expand tool names.
fn player_command(body: &str) -> Option<PlayerCommand> {
    let (name, args) = command_parts(body);
    let (subcommand, _) = command_parts(args);
    if abbreviation(name, "account", 1) {
        // "c" selects characters before cleardata in the account table.
        if subcommand.is_empty() {
            Some(PlayerCommand::Account)
        } else if abbreviation(subcommand, "cleardata", 2) {
            Some(PlayerCommand::ClearAccountData)
        } else {
            None
        }
    } else if abbreviation(name, "modify", 1) && abbreviation(subcommand, "xprate", 1) {
        let (_, rest) = command_parts(args);
        let (value, _) = command_parts(rest);
        Some(PlayerCommand::PersonalXpRate(
            (!value.is_empty()).then(|| value.to_owned()),
        ))
    } else if name.eq_ignore_ascii_case("wr") {
        Some(match on_off(subcommand) {
            Ok(change) => PlayerCommand::WhisperRestriction(change),
            Err(_) => PlayerCommand::InvalidWhisperRestriction,
        })
    } else if abbreviation(name, "start", 2) {
        Some(PlayerCommand::Start)
    } else if abbreviation(name, "unstuck", 3) {
        Some(PlayerCommand::Unstuck)
    } else if abbreviation(name, "save", 2) {
        Some(PlayerCommand::Save)
    } else if abbreviation(name, "dismount", 3) {
        Some(PlayerCommand::Dismount)
    } else if abbreviation(name, "commands", 2) {
        Some(PlayerCommand::Commands)
    } else if abbreviation(name, "help", 2) {
        Some(if args.is_empty() {
            PlayerCommand::Help
        } else {
            PlayerCommand::HelpTopic(player_help(args))
        })
    } else if abbreviation(name, "gm", 1) && abbreviation(subcommand, "ingame", 1) {
        Some(PlayerCommand::GmInGame)
    } else if abbreviation(name, "server", 1) && abbreviation(subcommand, "info", 2) {
        Some(PlayerCommand::ServerInfo)
    } else if abbreviation(name, "server", 1) && abbreviation(subcommand, "motd", 1) {
        Some(PlayerCommand::ServerMotd)
    } else {
        None
    }
}

mod links;

// WorldSession::SanitizeChatMessage and ChatHandler::isValidChatMessage.
// Severity two checks pipe commands in order, without requiring a final reset.
fn sanitize(text: &mut String, collapse_spaces: bool, severity: u32) -> bool {
    if text.is_empty() {
        return false;
    }
    if collapse_spaces {
        let mut space = false;
        text.retain(|c| {
            let previous = space;
            space = matches!(c, ' ' | '\t' | '\x07' | '\n');
            !space || !previous
        });
        if text.contains(['\t', '\x07', '\n']) {
            *text = text.replace(['\t', '\x07', '\n'], " ");
        }
    }
    if severity == 0 {
        return true;
    }
    if text.len() > 255 {
        return false;
    }
    let mut bytes = text.bytes();
    let mut sequence = b"cHhhr".iter().copied().cycle();
    while bytes.any(|b| b == b'|') {
        match bytes.next() {
            Some(b'|') => (),
            Some(c @ (b'c' | b'H' | b'h' | b'r'))
                if severity == 1 || sequence.next() == Some(c) =>
            {
                ()
            }
            _ => return false,
        }
    }
    true
}

fn enabled_by_default(ctx: &ReducerContext, key: &str) -> bool {
    use crate::package_config::game_package_config;
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("chat", key))
        .next()
        .is_none_or(|row| row.value != "0" && !row.value.eq_ignore_ascii_case("false"))
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    mut message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let id = connection.connection_id;
    use CMSG_MESSAGECHAT_ChatType as Chat;
    match &message {
        ClientOpcodeMessage::CMSG_MESSAGECHAT(chat)
            if chat.language.as_int() == language::UNIVERSAL
                && !matches!(chat.chat_type, Chat::Afk | Chat::Dnd)
                || chat.language.as_int() == language::ADDON
                    && !enabled_by_default(ctx, "AddonChannel") =>
        {
            return Ok(())
        }
        ClientOpcodeMessage::CMSG_MESSAGECHAT(_)
        | ClientOpcodeMessage::CMSG_TEXT_EMOTE(_)
        | ClientOpcodeMessage::CMSG_CHAT_IGNORED(_)
        | ClientOpcodeMessage::CMSG_EMOTE(_) => (),
        _ => return Err(Unhandled::Declined(message)),
    }
    let Some(Admission {
        actor,
        speaker,
        mute_seconds,
    }) = admit(ctx, connection, guid, &message)?
    else {
        return Ok(());
    };
    // Sanitize after flood accounting, before commands or forwarding to the Realm Shard.
    if let ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) = &mut message {
        let severity = crate::realm_chat::level_setting(ctx, "ChatStrictLinkChecking.Severity", 2);
        if chat.language.as_int() != language::ADDON
            && !matches!(chat.chat_type, Chat::Afk | Chat::Dnd)
            && (!sanitize(
                &mut chat.message,
                enabled_by_default(ctx, "ChatFakeMessagePreventing"),
                severity,
            ) || (severity > 2 && !links::valid(ctx, &chat.message)))
        {
            if !chat.message.is_empty()
                && crate::realm_chat::level_setting(ctx, "ChatStrictLinkChecking.Kick", 0) != 0
            {
                super::disconnect(ctx, connection.connection_id);
            }
            return Ok(());
        }
    }
    match &message {
        ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) => {
            if let Some(route) =
                command_route(&chat.chat_type, chat.language.as_int(), &chat.message)
            {
                let command = player_command(&chat.message[1..]);
                // Keep the flight gate on tools. Player commands can answer a rider privately.
                if command.is_none()
                    && matches!(chat.chat_type, Chat::Say | Chat::Yell | Chat::Emote)
                    && crate::taxi::is_in_flight(ctx, guid)
                {
                    return Ok(());
                }
                // Commands are local even when the Realm Shard owns the chat audience.
                let (verb, args) = command_parts(&chat.message[1..]);
                let reply = match command {
                    None if route == CommandRoute::DotSay
                        && verb.eq_ignore_ascii_case("goname") =>
                    {
                        if let Some(player) = super::world_session(ctx, guid) {
                            super::goname::run(ctx, &player, args);
                        }
                        return Ok(());
                    }
                    None if route == CommandRoute::DotSay
                        && verb.eq_ignore_ascii_case("ticket") =>
                    {
                        let Some(account) = connection.state.account_id() else {
                            return Ok(());
                        };
                        Some(super::ticket::review::command(
                            ctx,
                            guid,
                            crate::auth::gm_level(ctx, account),
                            args,
                        ))
                    }
                    None if route == CommandRoute::DotSay
                        && is_staff_whispers(&chat.message[1..]) =>
                    {
                        let Some(reply) =
                            staff_whisper_reply(ctx, connection, guid, &chat.message[1..])?
                        else {
                            return Ok(());
                        };
                        Some(reply.into())
                    }
                    Some(PlayerCommand::Account) => {
                        let Some(account_id) = connection.state.account_id() else {
                            return Ok(());
                        };
                        let level = crate::auth::gm_level(ctx, account_id);
                        Some(format!("Your account level is: {level}"))
                    }
                    Some(PlayerCommand::ClearAccountData) => {
                        let Some(account_id) = connection.state.account_id() else {
                            return Ok(());
                        };
                        super::preferences::clear_account_data(ctx, account_id, guid);
                        Some("Saved account data cleared.".into())
                    }
                    Some(PlayerCommand::PersonalXpRate(raw)) => Some(modify_xp(ctx, guid, raw)),
                    Some(PlayerCommand::Save) => {
                        super::save::requested(ctx, guid);
                        Some("Player saved.".into())
                    }
                    Some(PlayerCommand::Start) => Some(recovery::run(ctx, guid, false)),
                    Some(PlayerCommand::Unstuck) => Some(recovery::run(ctx, guid, true)),
                    Some(PlayerCommand::Dismount) => {
                        if crate::taxi::is_in_flight(ctx, guid) {
                            Some("Cannot do that while flying.".into())
                        } else if crate::mount::active_mount_spell(ctx, guid).is_none() {
                            Some("You are not mounted so you can't dismount.".into())
                        } else {
                            crate::mount::dismount(ctx, guid);
                            return Ok(());
                        }
                    }
                    Some(PlayerCommand::Commands) => Some(COMMANDS.into()),
                    Some(PlayerCommand::Help) => Some(format!("{NO_HELP}\n{COMMANDS}")),
                    Some(PlayerCommand::HelpTopic(text)) => Some(text.into()),
                    Some(PlayerCommand::GmInGame) => Some(info::staff(ctx, guid)),
                    Some(PlayerCommand::ServerInfo) => Some(info::server(ctx, guid)),
                    Some(PlayerCommand::ServerMotd) => Some(server_motd(ctx, guid)),
                    Some(PlayerCommand::InvalidWhisperRestriction) => Some(INVALID_ON_OFF.into()),
                    Some(PlayerCommand::WhisperRestriction(change)) => {
                        let on = crate::realm_chat::whisper_preference(ctx, guid, change);
                        let state = if on { "ON" } else { "OFF" };
                        // HandleWhisperRestrictionCommand returns false after setting the
                        // flag, so ExecuteCommand also sends LANG_CMD_SYNTAX.
                        let suffix = if change.is_some() {
                            "\nIncorrect syntax."
                        } else {
                            ""
                        };
                        Some(format!("Whisper restriction is {state}{suffix}"))
                    }
                    None if route == CommandRoute::Player => Some(NO_COMMAND.into()),
                    None => None,
                };
                if let Some(reply) = reply {
                    // SendSysMessage tokenizes on newlines, retaining indentation.
                    for line in reply.split('\n').filter(|line| !line.is_empty()) {
                        super::send(
                            ctx,
                            id,
                            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
                                codec::build_gm_system_message(line.into()),
                            )),
                            false,
                        )?;
                    }
                    return Ok(());
                }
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
            if kind(&chat.chat_type).is_some_and(super::realm_party::is_realm_chat)
                && super::realm_party::submit(ctx, id, guid, &message)?
            {
                return Ok(());
            }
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
                    super::realm_communication::Whisper {
                        speaker,
                        language: chat.language.as_int(),
                        message: chat.message.clone(),
                        target_name: target_player.clone(),
                    },
                    mute_seconds,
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
            crate::chat::apply_send_emote(
                ctx,
                actor,
                emote.text_emote.as_int(),
                emote.emote,
                emote.target.guid(),
            )?;
        }
        ClientOpcodeMessage::CMSG_CHAT_IGNORED(ignored) => {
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
        ClientOpcodeMessage::CMSG_EMOTE(request) => {
            crate::chat::apply_send_emote(ctx, actor, 0, request.emote.as_int(), 0)?;
        }
        _ => return Err(Unhandled::Declined(message)),
    }
    Ok(())
}

struct Admission {
    actor: WorldEntity,
    speaker: SpeakerFacts,
    mute_seconds: Option<i64>,
}

/// The Gates every chat request passes first; `None` when one of them ended the request.
fn admit(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: &ClientOpcodeMessage,
) -> Result<Option<Admission>, Rollback> {
    let actor = super::available_entity(ctx, guid)?;
    if (actor.dead || actor.unit_flags & crate::world::UNIT_FLAG_PREVENT_ANIM != 0)
        && matches!(
            message,
            ClientOpcodeMessage::CMSG_TEXT_EMOTE(_) | ClientOpcodeMessage::CMSG_EMOTE(_)
        )
    {
        return Ok(None);
    }
    // Check the supplied language before guild, officer and away routes convert
    // it to Universal, and before any message counts toward a mute.
    if let ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) = message {
        let lang = chat.language.as_int();
        if lang != language::ADDON
            && lyracore_shared::chat::speakable_language(chat_kind::SAY, actor.race(), lang)
                .is_err()
        {
            refused(
                ctx,
                connection.connection_id,
                guid,
                chat_kind::SAY,
                String::new(),
                ChatRefusal::UnknownLanguage,
            )?;
            return Ok(None);
        }
    }
    let mut mute_seconds = None;
    if let Some(seconds) = super::chat_flood::judge(ctx, connection.clone(), &actor, message) {
        if matches!(message, ClientOpcodeMessage::CMSG_MESSAGECHAT(chat)
            if matches!(chat.chat_type, CMSG_MESSAGECHAT_ChatType::Whisper { .. }))
        {
            mute_seconds = Some(seconds);
        } else {
            super::send(
                ctx,
                connection.connection_id,
                super::chat_flood::wait_notice(seconds),
                false,
            )?;
            return Ok(None);
        }
    }
    let speaker = SpeakerFacts {
        race: actor.race(),
        chat_tag: actor.chat_tag(),
    };
    Ok(Some(Admission {
        actor,
        speaker,
        mute_seconds,
    }))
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
        ChatRefusal::FriendsOnly => {
            ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
                notification: "You may only whisper to players who have you on their friend list."
                    .into(),
            }))
        }
        ChatRefusal::PublicChannelRestricted => {
            ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
                notification: "You may only send messages in private chat channels.".into(),
            }))
        }
        ChatRefusal::UnknownLanguage => {
            ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
                notification: "You don't know that language".into(),
            }))
        }
        ChatRefusal::WhisperLevel | ChatRefusal::ChannelLevel => {
            let text = if refusal == ChatRefusal::WhisperLevel {
                "You cannot whisper yet."
            } else {
                "You cannot use this channel yet."
            };
            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
                text.into(),
            )))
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

pub(super) fn ignores(ctx: &ReducerContext, listener: u64, speaker: u64) -> bool {
    ctx.db
        .game_character_contact()
        .by_owner()
        .filter(listener)
        .any(|contact| contact.is_ignore && contact.target_guid == speaker)
}

fn player_not_found(
    ctx: &ReducerContext,
    connection: ConnectionId,
    name: String,
) -> Result<(), Rollback> {
    Ok(super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_CHAT_PLAYER_NOT_FOUND(Box::new(SMSG_CHAT_PLAYER_NOT_FOUND {
            name,
        })),
        false,
    )?)
}

// The Realm owns staff reply permissions for the lifetime of the World Session.
// A transfer keeps them, logout and replacement clear them.
#[table(accessor = game_staff_whisper_reply,
    index(accessor = by_staff, btree(columns = [staff]))
)]
pub struct StaffWhisperReply {
    #[primary_key]
    pub pair: u128,
    pub staff: u64,
}
crate::outside_table_catalog!(game_staff_whisper_reply);

fn reply_key(staff: u64, player: u64) -> u128 {
    (u128::from(staff) << 64) | u128::from(player)
}

pub(super) fn end_whispers(ctx: &ReducerContext, staff: u64) {
    ctx.db.game_staff_whisper_reply().by_staff().delete(staff);
}

// The Realm saves the effective flag immediately. A fresh login can override
// it, while a World transfer keeps both this flag and the session reply list.
#[table(accessor = game_staff_accept_whispers)]
pub struct StaffAcceptWhispers {
    #[primary_key]
    pub staff: u64,
}
crate::outside_table_catalog!(game_staff_accept_whispers);

pub(crate) fn forget_whispers(ctx: &ReducerContext, staff: u64) {
    end_whispers(ctx, staff);
    ctx.db.game_staff_accept_whispers().staff().delete(staff);
}

pub(super) fn begin_whispers(ctx: &ReducerContext, guid: u64, rank: u8) {
    if rank > 0 {
        match crate::realm_chat::level_setting(ctx, "GM.WhisperingTo", 2) {
            2 => {}
            1 => {
                staff_whispers(ctx, guid, Some(true));
            }
            _ => forget_whispers(ctx, guid),
        }
    }
}

fn accepts_whispers(ctx: &ReducerContext, staff: u64) -> bool {
    ctx.db
        .game_staff_accept_whispers()
        .staff()
        .find(staff)
        .is_some()
}

fn staff_whisper_reply(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    body: &str,
) -> Result<Option<&'static str>, Rollback> {
    let Some(account) = connection.state.account_id() else {
        return Ok(None);
    };
    if crate::auth::gm_level(ctx, account) == 0 {
        return Ok(Some("This command is not available to you."));
    }
    let (_, args) = command_parts(body);
    let Ok(change) = on_off(command_parts(args).0) else {
        return Ok(Some(INVALID_ON_OFF));
    };
    if super::realm_communication::staff_whispers(ctx, connection.connection_id, change)? {
        return Ok(None);
    }
    Ok(Some(staff_whispers(ctx, guid, change)))
}

pub(super) fn staff_whispers(
    ctx: &ReducerContext,
    staff: u64,
    change: Option<bool>,
) -> &'static str {
    match change {
        Some(true) => {
            if !accepts_whispers(ctx, staff) {
                ctx.db
                    .game_staff_accept_whispers()
                    .insert(StaffAcceptWhispers { staff });
            }
            "Accepting Whisper: ON"
        }
        Some(false) => {
            forget_whispers(ctx, staff);
            "Accepting Whisper: OFF"
        }
        None if accepts_whispers(ctx, staff) => "Accepting Whisper: on",
        None => "Accepting Whisper: off",
    }
}

impl WhisperRanks {
    pub(super) fn remember_whisper(
        self,
        ctx: &ReducerContext,
        speaker: u64,
        target: u64,
        lines: &[RealmChatLine],
    ) {
        if !lines.is_empty() && self.speaker > 0 && !accepts_whispers(ctx, speaker) {
            let replies = ctx.db.game_staff_whisper_reply();
            let pair = reply_key(speaker, target);
            if replies.pair().find(pair).is_none() {
                replies.insert(StaffWhisperReply {
                    pair,
                    staff: speaker,
                });
            }
        }
    }

    pub(super) fn whisper_access(
        self,
        ctx: &ReducerContext,
        speaker: u64,
        target: u64,
        mute: Option<i64>,
    ) -> WhisperAccess {
        if self.target == 0 {
            return mute.map_or(WhisperAccess::Allowed, WhisperAccess::Muted);
        }
        if self.speaker > 0
            || accepts_whispers(ctx, target)
            || ctx
                .db
                .game_staff_whisper_reply()
                .pair()
                .find(reply_key(target, speaker))
                .is_some()
        {
            WhisperAccess::Allowed
        } else {
            WhisperAccess::Hidden
        }
    }
}

pub(super) enum WhisperAccess {
    Hidden,
    Muted(i64),
    Allowed,
}

fn whisper(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    mut request: super::realm_communication::Whisper,
    mute: Option<i64>,
) -> Result<(), Rollback> {
    // A whisper the Realm Shard would refuse never leaves this Shard.
    if let Err(refusal) =
        crate::realm_chat::whisper_text(&request.message, request.speaker.race, request.language)
    {
        return refused(
            ctx,
            connection,
            guid,
            chat_kind::WHISPER,
            String::new(),
            refusal,
        );
    }
    let Some(target_name) = super::character::player_name(&request.target_name) else {
        return player_not_found(ctx, connection, request.target_name);
    };
    request.target_name = target_name;
    if super::realm_communication::whisper(ctx, connection, request.clone(), mute)? {
        return Ok(());
    }
    let target = crate::helpers::character_by_name(ctx, &request.target_name)
        .filter(|target| super::has_world_session(ctx, target.guid));
    let Some(target) = target else {
        return player_not_found(ctx, connection, request.target_name);
    };
    let ranks = WhisperRanks {
        speaker: crate::helpers::account_rank(ctx, guid),
        target: crate::auth::gm_level(ctx, target.account_id),
        trial: crate::auth::trial_restricted(ctx, guid),
    };
    match ranks.whisper_access(ctx, guid, target.guid, mute) {
        WhisperAccess::Hidden => return player_not_found(ctx, connection, request.target_name),
        WhisperAccess::Muted(seconds) => {
            return Ok(super::send(
                ctx,
                connection,
                super::chat_flood::wait_notice(seconds),
                false,
            )?)
        }
        WhisperAccess::Allowed => {}
    }
    let away = ctx
        .db
        .game_character_away()
        .character_guid()
        .find(target.guid);
    let request = WhisperRequest {
        language: request.language,
        message: request.message,
        speaker: request.speaker,
        target: WhisperTargetFacts {
            guid: target.guid,
            race: target.race,
            name: target.name,
            away_kind: away.as_ref().map_or(0, |away| away.kind),
            away_message: away.map_or_else(String::new, |away| away.message),
        },
    };
    let restricted = crate::realm_chat::restricts_stranger(ctx, target.guid, guid, ranks.trial);
    match crate::realm_chat::routed_whisper_lines(ctx, guid, request, restricted, ranks) {
        Ok(lines) => {
            ranks.remember_whisper(ctx, guid, target.guid, &lines);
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
        line.speaker_rank,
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

/// ListenRange and YellRange from the reference realm's mangosd.conf.dist.in.
struct ListenRanges {
    say: f32,
    yell: f32,
    emote: f32,
    linear: u32,
    quadratic: u32,
    minimum: u32,
}

impl Default for ListenRanges {
    fn default() -> Self {
        Self {
            say: 40.0,
            yell: 300.0,
            emote: broadcast_chat::TEXT_EMOTE_RANGE_YD,
            linear: 0,
            quadratic: 0,
            minimum: 0,
        }
    }
}

impl ListenRanges {
    fn load(ctx: &ReducerContext) -> Self {
        use crate::package_config::game_package_config;
        let mut ranges = Self::default();
        for row in ctx.db.game_package_config().by_package_key().filter("chat") {
            ranges.set(&row.key, &row.value);
        }
        ranges
    }

    fn set(&mut self, key: &str, value: &str) {
        let range = || {
            value
                .parse::<f32>()
                .ok()
                .filter(|r| r.is_finite() && *r >= 0.0)
        };
        match key {
            "ListenRange.Say" => self.say = range().unwrap_or(self.say),
            "ListenRange.Yell" => self.yell = range().unwrap_or(self.yell),
            "ListenRange.TextEmote" => self.emote = range().unwrap_or(self.emote),
            "YellRange.LinearScale.MaxLevel" => self.linear = value.parse().unwrap_or(self.linear),
            "YellRange.QuadraticScale.MaxLevel" => {
                self.quadratic = value.parse().unwrap_or(self.quadratic)
            }
            "YellRange.Min" => self.minimum = value.parse().unwrap_or(self.minimum),
            _ => {}
        }
    }

    // Player::GetYellRange applies both factors before the minimum. MonsterYell
    // and boss emotes use the unscaled range.
    fn speech(&self, kind: u8, player_level: Option<u32>) -> f32 {
        let mut yell = self.yell;
        if let Some(level) = player_level {
            if level < self.linear {
                yell *= level as f32 / self.linear as f32;
            }
            if level < self.quadratic {
                yell *= (level as f32).powi(2) / (self.quadratic as f32).powi(2);
            }
            yell = yell.max(self.minimum as f32);
        }
        match kind {
            broadcast_chat::SAY if player_level.is_some() => self.say.min(yell),
            broadcast_chat::SAY => self.say,
            broadcast_chat::YELL => yell,
            broadcast_chat::CREATURE_BOSS_EMOTE => self.yell,
            _ => self.emote,
        }
    }
}

fn hears(distance_sq: f32, range: f32, speaker_radius: f32, listener_radius: f32) -> bool {
    let limit = range + (speaker_radius + listener_radius);
    distance_sq < limit * limit
}

// Cell::Visit adds the speaker radius before computing the visited cell box.
// These are the reference grid's 16 cells per ADT, independent of AOI indexing.
fn visited_axis(origin: f32, radius: f32, listener: f32) -> bool {
    let cell = |coord: f32| {
        let size = f64::from(lyracore_shared::terrain::ADT_SIZE / 16.0);
        (f64::from(coord) / size + 512.0) as i32
    };
    (cell(origin - radius)..=cell(origin + radius)).contains(&cell(listener))
}

enum Delivery {
    Speech,
    TextEmote,
}

struct ChatOrigin {
    map_id: u32,
    instance_id: u64,
    at: crate::world::Position,
    radius: f32,
}

impl ChatOrigin {
    fn unit(ctx: &ReducerContext, speaker: &WorldEntity) -> Self {
        Self {
            map_id: speaker.map_id,
            instance_id: speaker.instance_id,
            at: crate::world::position(ctx, speaker),
            radius: crate::combat::reach::bounding_radius(ctx, speaker),
        }
    }
}

fn nearby(
    ctx: &ReducerContext,
    speaker: &ChatOrigin,
    range: f32,
    delivery: Delivery,
) -> Vec<WorldEntity> {
    use crate::combat::reach::bounding_radius;
    use lyracore_shared::spatial::{
        covering_cell_box, grid_cell_id, AOI_HYSTERESIS_YD, GRID_CELL_SIZE,
    };
    let at = speaker.at;
    let radius = speaker.radius;
    let mut listeners = Vec::new();
    let mut consider = |viewer: crate::aoi::AoiViewer| {
        let Some(listener) = ctx.db.game_world_entity().guid().find(viewer.guid) else {
            return;
        };
        if !crate::helpers::in_same_partition(&listener, speaker.map_id, speaker.instance_id) {
            return;
        }
        let position = crate::world::position(ctx, &listener);
        if range == 0.0 {
            if !visited_axis(at.x, radius, position.x) || !visited_axis(at.y, radius, position.y) {
                return;
            }
            // MessageDistDeliverer skips the distance test at zero. The
            // CameraDistWorker for CMSG_TEXT_EMOTE still tests both radii.
            if matches!(delivery, Delivery::Speech) {
                listeners.push(listener);
                return;
            }
        }
        let d2 = at.dist_sq(&position);
        // Listeners within the base range need no model lookup.
        if d2 < range * range || hears(d2, range, radius, bounding_radius(ctx, &listener)) {
            listeners.push(listener);
        }
    };
    let viewers = ctx.db.game_aoi_viewer();
    let partition = (speaker.map_id, speaker.instance_id);
    // Include an extra cell for listener size, plus the margin a viewer can move
    // before changing cells. Large custom ranges use one partition index read.
    let search = range + radius + GRID_CELL_SIZE + AOI_HYSTERESIS_YD;
    if search > 8.0 * GRID_CELL_SIZE {
        viewers.by_cell().filter(partition).for_each(consider);
    } else {
        let (gx0, gx1, gy0, gy1) = covering_cell_box(at.x, at.y, search);
        for gx in gx0..=gx1 {
            for gy in gy0..=gy1 {
                let cell = grid_cell_id(gx, gy);
                viewers
                    .by_cell()
                    .filter((speaker.map_id, speaker.instance_id, cell))
                    .for_each(&mut consider);
            }
        }
    }
    listeners
}

pub(crate) fn speech(
    ctx: &ReducerContext,
    speaker: &WorldEntity,
    event: &ChatEvent,
    broadcast_id: Option<u32>,
) {
    let name = if speaker.is_player() {
        None
    } else {
        let Some(template) = ctx.db.game_creature_template().entry().find(speaker.entry) else {
            return;
        };
        Some(template.name)
    };
    let gender = crate::creatures::catalogue::display_gender(ctx, speaker.display_id);
    deliver_speech(
        ctx,
        &ChatOrigin::unit(ctx, speaker),
        event,
        broadcast_id,
        Speaker {
            guid: speaker.guid,
            name,
            gender,
            zone_id: speaker.zone_id,
            player: speaker.is_player().then_some(speaker),
        },
    );
}

pub(crate) fn object_speech(
    ctx: &ReducerContext,
    object: &crate::gameobject::GameObject,
    name: String,
    event: &ChatEvent,
    broadcast_id: u32,
) {
    let origin = ChatOrigin {
        map_id: object.map_id,
        instance_id: object.instance_id,
        radius: 0.389,
        at: crate::world::Position {
            x: object.x,
            y: object.y,
            z: object.z,
            orientation: object.orientation,
        },
    };
    let zone_id = if broadcast_chat::is_zone_wide(event.chat_type) {
        crate::terrain::zone_id_at(ctx, object.map_id, object.x, object.y).unwrap_or(0)
    } else {
        0
    };
    deliver_speech(
        ctx,
        &origin,
        event,
        Some(broadcast_id),
        Speaker {
            guid: super::object::client_id(ctx, object.guid),
            name: Some(name),
            gender: 0,
            zone_id,
            player: None,
        },
    );
}

struct Speaker<'a> {
    guid: u64,
    name: Option<String>,
    gender: u8,
    zone_id: u32,
    player: Option<&'a WorldEntity>,
}

fn deliver_speech(
    ctx: &ReducerContext,
    speaker: &ChatOrigin,
    event: &ChatEvent,
    broadcast_id: Option<u32>,
    Speaker {
        guid: speaker_guid,
        name,
        gender,
        zone_id,
        player,
    }: Speaker<'_>,
) {
    let build = |text| {
        packet(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
            codec::build_chat_message_to(
                speaker_guid,
                name.clone(),
                event.target_guid,
                event.chat_type,
                event.language,
                text,
                player.map_or(0, |unit| unit.chat_tag()),
            ),
        )))
    };
    let message = build(event.message.clone());
    let deliver = |guid| {
        use crate::game_creature_ai_broadcast_text;
        let translated = broadcast_id.and_then(|id| {
            let locale = super::world_session(ctx, guid)?.locale;
            let key = lyracore_shared::chat::localized_broadcast_id(id, locale)?;
            let row = ctx.db.game_creature_ai_broadcast_text().id().find(key)?;
            crate::chat::normalized_message(row.text_for_gender(gender)).map(&build)
        });
        let packet = translated.as_ref().unwrap_or(&message);
        super::send_raw_to_character(ctx, guid, packet.opcode, packet.body.clone());
    };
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
            deliver(event.target_guid);
        }
    } else if broadcast_chat::is_zone_wide(event.chat_type) {
        if zone_id == 0 {
            return;
        }
        for owner in ctx.db.game_native_player().by_zone().filter(zone_id) {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(owner.character_guid)
                .is_some_and(|target| {
                    crate::helpers::in_same_partition(&target, speaker.map_id, speaker.instance_id)
                })
            {
                deliver(owner.character_guid);
            }
        }
    } else {
        let range = ListenRanges::load(ctx).speech(event.chat_type, player.map(|unit| unit.level));
        let team_only = event.chat_type == broadcast_chat::EMOTE
            && !crate::package_config::enabled(ctx, "chat", "AllowTwoSide.Interaction.Chat");
        for listener in nearby(ctx, speaker, range, Delivery::Speech) {
            if !team_only
                || lyracore_shared::faction::same_team(
                    player.map_or(0, WorldEntity::race),
                    listener.race(),
                )
            {
                deliver(listener.guid);
            }
        }
    }
}

// Build 5875 EmotesText.dbc, column 2. The request's emoteNum only selects text.
pub(crate) fn text_animation(text: TextEmote) -> Option<Emote> {
    use TextEmote::*;
    Some(match text {
        Talk | Thank | Welcome | Oom | Follow | Wait | HealMe | Joke => Emote::OneshotTalk,
        Bow | Curtsey => Emote::OneshotBow,
        Bye | Greet | Hail | Hello | Wave => Emote::OneshotWave,
        Cheer | Victory => Emote::OneshotCheer,
        Congratulate | Gasp | TalkEx => Emote::OneshotExclamation,
        Confused | Curious | Shrug | TalkQ | Boggle | Lost | Ponder | Puzzle => {
            Emote::OneshotQuestion
        }
        Drink | Eat => Emote::OneshotEat,
        Dance => Emote::StateDance,
        Cackle | Chuckle | Giggle | Gloat | Guffaw | Laugh | Rofl => Emote::OneshotLaugh,
        Angry | Rude | Insult | Rasp => Emote::OneshotRude,
        Roar | Growl | AttackMyTarget => Emote::OneshotRoar,
        Pray => Emote::OneshotKneel,
        Kiss => Emote::OneshotKiss,
        Cry | Mourn | Violin => Emote::OneshotCry,
        Chicken | Taunt => Emote::OneshotChicken,
        Beg | Grovel | Plead | Surrender => Emote::OneshotBeg,
        Applaud | Clap | Commend | GolfClap => Emote::OneshotApplaud,
        Shout | Helpme | Incoming | Flee => Emote::OneshotShout,
        Flex => Emote::OneshotFlex,
        Bashful | Blush | Shy | Flirt => Emote::OneshotShy,
        Point | Charge | OpenFire => Emote::OneshotPoint,
        Stand => Emote::StateStand,
        Salute => Emote::OneshotSalute,
        Nod => Emote::OneshotYes,
        No => Emote::OneshotNo,
        Train => Emote::OneshotTrain,
        // Sleep, sit and kneel are stand requests. Their text alone plays no animation.
        _ => return None,
    })
}

fn animate(ctx: &ReducerContext, guid: u64, animation: u32) {
    if let Some(message) = codec::build_emote_anim(guid, animation) {
        let animation = packet(ServerOpcodeMessage::SMSG_EMOTE(Box::new(message)));
        super::visibility::broadcast(ctx, guid, animation.opcode, animation.body, false);
    }
}

pub(crate) fn text_emote(
    ctx: &ReducerContext,
    mut speaker: WorldEntity,
    event: &EmoteEvent,
    animation: Option<Emote>,
) {
    // Direct commands and scripted animations have no text, including command zero.
    if event.text_emote == 0 {
        return animate(ctx, speaker.guid, event.emote_anim);
    }
    let target = ctx
        .db
        .game_world_entity()
        .guid()
        .find(event.target_guid)
        .filter(|unit| {
            crate::helpers::in_same_partition(unit, speaker.map_id, speaker.instance_id)
        });
    let name = target.as_ref().and_then(|unit| {
        if unit.is_player() {
            crate::helpers::character_by_guid(ctx, unit.guid)
                .filter(|character| character.online)
                .map(|character| character.name)
        } else {
            ctx.db
                .game_creature_template()
                .entry()
                .find(unit.entry)
                .map(|c| c.name)
        }
    });
    let Some(message) = codec::build_text_emote(
        speaker.guid,
        event.text_emote,
        event.emote_anim,
        name.clone(),
    ) else {
        return;
    };
    if let Some(animation) = animation {
        if lyracore_shared::constants::emote::is_state(animation.as_int()) {
            if speaker.emote_state != animation.as_int() {
                speaker.emote_state = animation.as_int();
                speaker = speaker.update(ctx);
            }
        } else {
            animate(ctx, speaker.guid, animation.as_int());
        }
    }

    let text = packet(ServerOpcodeMessage::SMSG_TEXT_EMOTE(Box::new(message)));
    let mut localized = std::collections::BTreeMap::new();
    let creature = target.as_ref().filter(|unit| !unit.is_player());
    for listener in nearby(
        ctx,
        &ChatOrigin::unit(ctx, &speaker),
        ListenRanges::load(ctx).emote,
        Delivery::TextEmote,
    ) {
        let recipient = creature.and_then(|unit| {
            let locale = super::world_session(ctx, listener.guid)?.locale;
            (locale != 0).then_some((unit.entry, locale))
        });
        let translated = if let Some((entry, locale)) = recipient {
            localized
                .entry(locale)
                .or_insert_with(|| {
                    let mut label = name.clone();
                    if let Some(name) = &mut label {
                        super::locale::apply(
                            ctx,
                            locale,
                            lyracore_shared::constants::localized_text::CREATURE,
                            entry,
                            name,
                        );
                    }
                    codec::build_text_emote(speaker.guid, event.text_emote, event.emote_anim, label)
                        .map(|m| packet(ServerOpcodeMessage::SMSG_TEXT_EMOTE(Box::new(m))))
                })
                .as_ref()
                .unwrap_or(&text)
        } else {
            &text
        };
        super::send_raw_to_character(
            ctx,
            listener.guid,
            translated.opcode,
            translated.body.clone(),
        );
    }
    if speaker.is_player() && target.is_some_and(|unit| !unit.is_player()) {
        crate::creatures::eventai_on_receive_emote(
            ctx,
            event.target_guid,
            speaker.guid,
            event.text_emote,
        );
    }
}

fn sound_packet(sound_id: u32, source: Option<u64>) -> super::Packet {
    use lyracore_protocol::messages::{
        vanilla::{SMSG_PLAY_OBJECT_SOUND, SMSG_PLAY_SOUND},
        Guid,
    };
    packet(match source {
        Some(guid) => {
            ServerOpcodeMessage::SMSG_PLAY_OBJECT_SOUND(Box::new(SMSG_PLAY_OBJECT_SOUND {
                sound_id,
                guid: Guid::new(guid),
            }))
        }
        None => ServerOpcodeMessage::SMSG_PLAY_SOUND(SMSG_PLAY_SOUND { sound_id }),
    })
}

pub(crate) fn script_sound(
    ctx: &ReducerContext,
    source_guid: u64,
    sound_id: u32,
    playback: SoundPlayback,
) -> bool {
    let unit = ctx.db.game_world_entity().guid().find(source_guid);
    let (layer, map, instance, x, y) = if let Some(source) = unit {
        let at = crate::world::position(ctx, &source);
        (
            crate::aoi::WORLD_ENTITY,
            source.map_id,
            source.instance_id,
            at.x,
            at.y,
        )
    } else {
        use crate::game_gameobject;
        let Some(object) = ctx.db.game_gameobject().guid().find(source_guid) else {
            return false;
        };
        (
            crate::aoi::GAME_OBJECT,
            object.map_id,
            object.instance_id,
            object.x,
            object.y,
        )
    };
    let (packet, target) = match playback {
        SoundPlayback::Distance(target) => (
            sound_packet(sound_id, Some(super::object::client_id(ctx, source_guid))),
            target,
        ),
        // Direct sound reaches nearby listeners even when the source is hidden.
        SoundPlayback::Direct(None) => {
            let packet = sound_packet(sound_id, None);
            let cell = lyracore_shared::spatial::cell_id_at(x, y);
            for listener in crate::aoi::nearby_viewers(ctx, map, instance, cell) {
                super::send_raw_to_character(
                    ctx,
                    listener.guid,
                    packet.opcode,
                    packet.body.clone(),
                );
            }
            return true;
        }
        SoundPlayback::Direct(target) => (sound_packet(sound_id, None), target),
        SoundPlayback::Zone => {
            let zone = if matches!(map, 0 | 1) {
                let Some(zone) = crate::terrain::zone_id_at(ctx, map, x, y) else {
                    return false;
                };
                (zone != 0).then_some(zone)
            } else {
                None
            };
            zone_sound(ctx, map, instance, zone, sound_packet(sound_id, None));
            return true;
        }
    };
    if let Some(guid) = target {
        super::send_raw_to_character(ctx, guid, packet.opcode, packet.body);
    } else if ctx.db.game_native_player().count() != 0 {
        super::visibility::broadcast_aoi(
            ctx,
            super::NativeAoi {
                layer,
                entity_guid: source_guid,
                exclude_connection: None,
            },
            packet.opcode,
            packet.body,
        );
    }
    true
}

pub(crate) fn creature_sound(ctx: &ReducerContext, source_guid: u64, sound_id: u32, chat_type: u8) {
    if sound_id == 0 {
        return;
    }
    let packet = sound_packet(sound_id, None);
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
    zone_sound(ctx, source.map_id, source.instance_id, zone, packet);
}

fn zone_sound(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    zone: Option<u32>,
    packet: super::Packet,
) {
    for owner in ctx.db.game_native_player().iter() {
        if zone.is_some_and(|zone| zone != owner.zone_id) {
            continue;
        }
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(owner.character_guid)
            .is_some_and(|target| crate::helpers::in_same_partition(&target, map, instance))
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
    use super::*;

    #[test]
    fn ordinary_chat_collapses_only_reference_invisible_characters_before_length_checks() {
        let mut text = format!("a\t \n\x07b{}c\r\u{a0}", " ".repeat(300));
        assert!(sanitize(&mut text, true, 2));
        assert_eq!(text, "a b c\r\u{a0}");
        assert!(sanitize(&mut "é".repeat(127), true, 2));
        assert!(!sanitize(&mut "é".repeat(128), true, 2));
        let mut raw = "x\t   y".to_owned();
        assert!(sanitize(&mut raw, false, 2));
        assert_eq!(raw, "x\t   y");
    }

    #[test]
    fn link_checks_accept_escaped_pipes_and_distinguish_command_order() {
        for text in ["||", "|cffa335ee|Hitem:812|h[Staff]||ok|h|r", "|c"] {
            assert!(sanitize(&mut text.to_owned(), true, 2));
        }
        for text in ["|x", "bad|", "|Hquest", "|c|r"] {
            assert!(!sanitize(&mut text.to_owned(), true, 2));
        }
        assert!(sanitize(&mut "|Hquest".to_owned(), true, 1));
        assert!(!sanitize(&mut "|x".to_owned(), true, 1));
        assert!(sanitize(&mut "|x".to_owned(), true, 0));
    }

    #[test]
    fn distance_sound_appends_the_unpacked_source_guid() {
        let direct = sound_packet(5780, None);
        assert_eq!(direct.opcode, 0x2d2);
        assert_eq!(direct.body, 5780_u32.to_le_bytes());
        let guid = 0xf130_0000_0000_1234_u64;
        let distance = sound_packet(5780, Some(guid));
        assert_eq!(distance.opcode, 632);
        assert_eq!(&distance.body[..4], &direct.body);
        assert_eq!(distance.body[4..], guid.to_le_bytes());
    }

    #[test]
    fn commands_are_private_across_chat_routes_without_extending_tool_access() {
        use CMSG_MESSAGECHAT_ChatType as Chat;
        for chat in [
            Chat::Yell,
            Chat::Emote,
            Chat::Party,
            Chat::Raid,
            Chat::RaidLeader,
            Chat::RaidWarning,
            Chat::Guild,
            Chat::Officer,
            Chat::Channel {
                channel: "General".into(),
            },
            Chat::Whisper {
                target_player: "Peer".into(),
            },
            Chat::Battleground,
            Chat::BattlegroundLeader,
        ] {
            for text in [".help", "!help", ".!mixed", "!.", ".god on"] {
                assert_eq!(
                    command_route(&chat, language::COMMON, text),
                    Some(CommandRoute::Player)
                );
            }
        }
        assert_eq!(
            command_route(&Chat::Say, language::COMMON, "!god on"),
            Some(CommandRoute::Player)
        );
        assert_eq!(
            command_route(&Chat::Say, language::COMMON, ".god on"),
            Some(CommandRoute::DotSay)
        );
    }

    #[test]
    fn personal_xp_rates_obey_both_bounds_and_leave_the_world_command_alone() {
        assert_eq!(
            player_command("modify xprate 1.5"),
            Some(PlayerCommand::PersonalXpRate(Some("1.5".into())))
        );
        assert_eq!(player_command("xprate 2"), None);
        assert_eq!(check_personal_rate("1.5", 0.0, 2.0, false), Ok(1.5));
        assert!(check_personal_rate("0", 1.0, 2.0, true).is_err());
        assert!(check_personal_rate("3", 1.0, 2.0, false).is_err());
        assert_eq!(check_personal_rate("3", 1.0, 2.0, true), Ok(3.0));
        assert!(check_personal_rate("NaN", 0.0, 2.0, true).is_err());
    }

    #[test]
    fn player_commands_only_claim_cleardata_among_account_subcommands() {
        assert_eq!(player_command("ACCOUNT  "), Some(PlayerCommand::Account));
        assert_eq!(player_command("save now"), Some(PlayerCommand::Save));
        assert_eq!(player_command("DisMount"), Some(PlayerCommand::Dismount));
        for body in ["account cleardata", "a  CL", "acc clear Other"] {
            assert_eq!(player_command(body), Some(PlayerCommand::ClearAccountData));
        }
        for body in [
            "account c",
            "account characters",
            "account cleardataX",
            "account set",
            "saveall",
            "speed 2",
            "god on",
        ] {
            assert_eq!(player_command(body), None);
        }
    }

    #[test]
    fn player_help_resolves_topics_without_executing_them() {
        for topic in ["a cl", "sa", "dis", "gm i", "m xp", "s mo", "ser in", "wr"] {
            assert_eq!(player_help(topic), NO_HELP);
        }
        assert_eq!(
            player_help("a"),
            "Command account have subcommands:\n    cleardata\n    lock\n    password\n    "
        );
        assert_eq!(player_help("g"), "Command gm have subcommands:\n    ingame");
        assert_eq!(player_help("badcommand"), NO_COMMAND);
        assert_eq!(
            player_command("He   S   M"),
            Some(PlayerCommand::HelpTopic(NO_HELP))
        );
    }

    #[test]
    fn whispers_is_a_staff_only_prefix_distinct_from_whisper_restriction() {
        for body in ["wh", "WHISPER on", "Whispers OFF"] {
            assert!(is_staff_whispers(body));
            assert_eq!(player_command(body), None);
        }
        for body in ["w", "wr", "whispersx", "whispering"] {
            assert!(!is_staff_whispers(body));
        }
    }

    #[test]
    fn whisper_restriction_uses_the_first_literal_on_or_off_argument() {
        use PlayerCommand::{InvalidWhisperRestriction, WhisperRestriction};
        assert_eq!(player_command("w"), None);
        assert_eq!(player_command("WR"), Some(WhisperRestriction(None)));
        assert_eq!(
            player_command("Wr ON extra"),
            Some(WhisperRestriction(Some(true)))
        );
        assert_eq!(
            player_command("wr off"),
            Some(WhisperRestriction(Some(false)))
        );
        for body in ["wr On", "wr 1", "wr offline"] {
            assert_eq!(player_command(body), Some(InvalidWhisperRestriction));
        }
    }

    #[test]
    fn motd_announces_the_configured_patch_up_to_drums_of_war() {
        assert_eq!(patch_name(0), "Patch 1.2: Mysteries of Maraudon");
        assert_eq!(patch_name(7), "Patch 1.9: The Gates of Ahn'Qiraj");
        assert_eq!(patch_name(10), "Patch 1.12: Drums of War");
        assert_eq!(patch_name(11), patch_name(10));
    }

    #[test]
    fn server_motd_only_claims_the_player_leaf() {
        for body in ["s m", "SeRvEr  MoTd", "ser mot ignored"] {
            assert_eq!(player_command(body), Some(PlayerCommand::ServerMotd));
        }
        for body in ["s", "server set motd", "server motdx", "service m", "motd"] {
            assert_eq!(player_command(body), None);
        }
    }

    #[test]
    fn player_abbreviations_stop_at_the_first_command_in_table_order() {
        for (word, short, command) in [
            ("account", 1, PlayerCommand::Account),
            ("commands", 2, PlayerCommand::Commands),
            ("help", 2, PlayerCommand::Help),
            ("save", 2, PlayerCommand::Save),
            ("dismount", 3, PlayerCommand::Dismount),
        ] {
            for n in 1..=word.len() {
                let prefix = word[..n].to_ascii_uppercase();
                assert_eq!(
                    player_command(&prefix).as_ref(),
                    (n >= short).then_some(&command)
                );
            }
        }
        for other in [
            "",
            " a",
            "a set",
            "acc password",
            "saVeall",
            "dié",
            "disTance",
        ] {
            assert_eq!(player_command(other), None);
        }
    }

    #[test]
    fn literal_prefixes_away_text_and_addon_payloads_are_not_commands() {
        use CMSG_MESSAGECHAT_ChatType as Chat;
        for text in [
            "", ".", "!", "..", "!!", "..help", "!!help", " .help", "hi!",
        ] {
            assert_eq!(command_route(&Chat::Say, language::COMMON, text), None);
        }
        for text in [".help", "!help"] {
            assert_eq!(command_route(&Chat::Afk, language::UNIVERSAL, text), None);
            assert_eq!(command_route(&Chat::Dnd, language::COMMON, text), None);
            assert_eq!(command_route(&Chat::Party, language::ADDON, text), None);
        }
    }

    #[test]
    fn player_yell_scales_twice_before_the_floor_and_caps_only_player_say() {
        use broadcast_chat::{CREATURE_BOSS_EMOTE, CREATURE_TEXT_EMOTE, EMOTE, SAY, YELL};
        let mut ranges = ListenRanges::default();
        assert_eq!(ranges.speech(SAY, Some(1)), 40.0);
        assert_eq!(ranges.speech(YELL, Some(1)), 300.0);
        ranges.set("ListenRange.Say", "60");
        ranges.set("ListenRange.TextEmote", "33");
        ranges.set("ListenRange.Yell", "320");
        ranges.set("YellRange.LinearScale.MaxLevel", "20");
        ranges.set("YellRange.QuadraticScale.MaxLevel", "10");
        ranges.set("YellRange.Min", "8");
        for (level, expected) in [
            (1, 8.0_f32),
            (5, 20.0),
            (10, 160.0),
            (20, 320.0),
            (60, 320.0),
        ] {
            assert_eq!(ranges.speech(YELL, Some(level)), expected);
            assert_eq!(ranges.speech(SAY, Some(level)), expected.min(60.0));
            assert_eq!(ranges.speech(EMOTE, Some(level)), 33.0);
        }
        assert_eq!(ranges.speech(CREATURE_TEXT_EMOTE, None), 33.0);
        assert_eq!(ranges.speech(CREATURE_BOSS_EMOTE, None), 320.0);
        assert_eq!(ranges.speech(YELL, None), 320.0);
        assert_eq!(ranges.speech(SAY, None), 60.0);
    }

    #[test]
    fn zero_listen_range_visits_only_cells_touched_by_the_speaker() {
        let mut ranges = ListenRanges::default();
        ranges.set("ListenRange.Yell", "0");
        ranges.set("ListenRange.TextEmote", "0");
        for kind in [
            broadcast_chat::SAY,
            broadcast_chat::YELL,
            broadcast_chat::EMOTE,
        ] {
            assert_eq!(ranges.speech(kind, Some(20)), 0.0);
        }
        assert!(visited_axis(1.0, 0.5, 33.0));
        assert!(!visited_axis(1.0, 0.5, 34.0));
        assert!(!visited_axis(1.0, 0.5, -0.1));
        assert!(visited_axis(0.25, 0.5, -32.0));
        assert!(!hears(2.0, 0.0, 0.5, 0.5));
    }

    #[test]
    fn invalid_listen_ranges_do_not_replace_the_reference_defaults() {
        let mut ranges = ListenRanges::default();
        for bad in ["-5", "NaN", "inf", "not a range"] {
            ranges.set("ListenRange.Say", bad);
            ranges.set("YellRange.LinearScale.MaxLevel", bad);
        }
        assert_eq!(ranges.speech(broadcast_chat::SAY, Some(1)), 40.0);
        assert_eq!(ranges.speech(broadcast_chat::YELL, Some(1)), 300.0);
    }

    #[test]
    fn text_emote_range_includes_both_radii_and_excludes_the_boundary() {
        assert!(hears(40.75_f32.powi(2), 40.0, 0.5, 0.5));
        assert!(!hears(41.0_f32.powi(2), 40.0, 0.5, 0.5));
    }
}
