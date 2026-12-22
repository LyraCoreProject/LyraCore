use spacetimedb::{reducer, table, ReducerContext, SpacetimeType, Table, Timestamp};

use lyracore_shared::chat::{chat_kind, chat_tag, language, speakable_language, ChatRefusal};

#[table(accessor = game_realm_chat_event, name = "volatile_game_realm_chat_event")]
pub struct RealmChatEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub kind: u8,
    pub speaker_guid: u64,
    pub language: u32,
    pub chat_tag: u8,
    pub channel_name: String,
    pub message: String,
    pub recipients: Vec<u64>,
    pub ignorable: bool,
    pub created_at: Timestamp,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeakerFacts {
    pub race: u8,
    pub chat_tag: u8,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct RealmChatRequest {
    pub kind: u8,
    pub language: u32,
    pub channel_name: String,
    pub target_guid: u64,
    pub message: String,
    pub speaker: SpeakerFacts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatAudience {
    pub(crate) recipients: Vec<u64>,
    pub(crate) ignorable: bool,
    pub(crate) channel_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RealmChatLine {
    pub(crate) kind: u8,
    pub(crate) speaker_guid: u64,
    pub(crate) language: u32,
    pub(crate) chat_tag: u8,
    pub(crate) channel_name: String,
    pub(crate) message: String,
    pub(crate) recipients: Vec<u64>,
    pub(crate) ignorable: bool,
    /// The speaker's Honor Rank, which only a channel line shows.
    pub(crate) speaker_rank: u8,
}

#[reducer]
pub fn realm_chat(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    request: RealmChatRequest,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let speaker_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    apply_chat(ctx, speaker_guid, request).map_err(|refusal| refused_chat(refusal, speaker_guid))
}

pub(crate) fn apply_chat(
    ctx: &ReducerContext,
    speaker_guid: u64,
    request: RealmChatRequest,
) -> Result<(), ChatRefusal> {
    let mut line = compose(speaker_guid, request, |request| {
        audience(ctx, speaker_guid, request)
    })?;
    if line.kind == chat_kind::CHANNEL {
        line.speaker_rank = crate::honor::current_rank(ctx, speaker_guid);
    }
    emit(ctx, line);
    Ok(())
}

fn compose(
    speaker_guid: u64,
    request: RealmChatRequest,
    audience: impl FnOnce(&RealmChatRequest) -> Result<ChatAudience, ChatRefusal>,
) -> Result<RealmChatLine, ChatRefusal> {
    let (message, language) = line_text(
        request.kind,
        request.speaker.race,
        request.language,
        &request.message,
    )?;
    let audience = audience(&request)?;
    let chat_tag = if request.kind == chat_kind::IGNORED {
        chat_tag::NONE
    } else {
        request.speaker.chat_tag
    };
    Ok(RealmChatLine {
        kind: request.kind,
        speaker_guid,
        language,
        chat_tag,
        channel_name: audience.channel_name,
        message,
        recipients: audience.recipients,
        ignorable: audience.ignorable,
        speaker_rank: 0,
    })
}

/// A chat line's text and the language it is heard in, or the Refusal its speaker gets. The World
/// Shard runs it before a Realm chat line leaves, and the Realm Shard again.
pub(crate) fn line_text(
    kind: u8,
    race: u8,
    language: u32,
    message: &str,
) -> Result<(String, u32), ChatRefusal> {
    let message = if language == language::ADDON {
        crate::chat::addon_payload(message)
    } else {
        crate::chat::normalized_message(message)
    }
    .ok_or(ChatRefusal::EmptyMessage)?;
    Ok((message, speakable_language(kind, race, language)?))
}

fn audience(
    ctx: &ReducerContext,
    speaker_guid: u64,
    request: &RealmChatRequest,
) -> Result<ChatAudience, ChatRefusal> {
    use crate::group::RaidChatKind;
    match request.kind {
        chat_kind::PARTY => crate::group::party_chat_audience(ctx, speaker_guid),
        chat_kind::CHANNEL => crate::channel::chat_audience(ctx, speaker_guid, request),
        chat_kind::GUILD | chat_kind::OFFICER => {
            crate::guild::chat::guild_chat_audience(ctx, speaker_guid, request)
        }
        chat_kind::RAID => crate::group::raid_chat_audience(ctx, speaker_guid, RaidChatKind::Raid),
        chat_kind::RAID_LEADER => {
            crate::group::raid_chat_audience(ctx, speaker_guid, RaidChatKind::RaidLeader)
        }
        chat_kind::RAID_WARNING => {
            crate::group::raid_chat_audience(ctx, speaker_guid, RaidChatKind::RaidWarning)
        }
        chat_kind::IGNORED => ignored_audience(request),
        _ => Err(ChatRefusal::UnsupportedKind),
    }
}

fn ignored_audience(request: &RealmChatRequest) -> Result<ChatAudience, ChatRefusal> {
    if request.target_guid == 0 {
        return Err(ChatRefusal::UnsupportedKind);
    }
    Ok(ChatAudience {
        recipients: vec![request.target_guid],
        ignorable: false,
        channel_name: String::new(),
    })
}

// Only opted-in Characters have a row. The preference survives a disabled Realm setting.
#[table(accessor = game_character_whisper_restriction)]
pub struct WhisperRestriction {
    #[primary_key]
    pub character_guid: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_character_whisper_restriction(ctx, character_guid) {
    ctx.db.game_character_whisper_restriction().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_whisper_restriction(ctx, character_guid, io) {
    table = game_character_whisper_restriction,
    primary_key = character_guid,
});

pub(crate) fn whisper_preference(
    ctx: &ReducerContext,
    character_guid: u64,
    change: Option<bool>,
) -> bool {
    let rows = ctx.db.game_character_whisper_restriction();
    let current = rows.character_guid().find(character_guid).is_some();
    match change {
        Some(true) if !current => {
            rows.insert(WhisperRestriction { character_guid });
        }
        Some(false) if current => {
            rows.character_guid().delete(character_guid);
        }
        _ => {}
    }
    change.unwrap_or(current)
}

// The recipient's World owns the preference and the directed friend list.
pub(crate) fn restricts_stranger(
    ctx: &ReducerContext,
    target: u64,
    speaker: u64,
    trial: bool,
) -> bool {
    use crate::chat::game_character_contact;
    target != speaker
        && (whisper_preference(ctx, target, None)
            || (crate::helpers::account_rank(ctx, target) == 0 && trial))
        && !ctx
            .db
            .game_character_contact()
            .by_owner()
            .filter(target)
            .any(|contact| !contact.is_ignore && contact.target_guid == speaker)
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct WhisperTargetFacts {
    pub guid: u64,
    pub race: u8,
    pub name: String,
    pub away_kind: u8,
    pub away_message: String,
}

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct WhisperRequest {
    pub language: u32,
    pub message: String,
    pub speaker: SpeakerFacts,
    pub target: WhisperTargetFacts,
}

#[reducer]
pub fn realm_whisper(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    request: WhisperRequest,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let speaker_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    let lines = whisper_lines(ctx, speaker_guid, request)
        .map_err(|refusal| refused_chat(refusal, speaker_guid))?;
    for line in lines {
        emit(ctx, line);
    }
    Ok(())
}

/// A whisper's text and the language it reaches its target in, or the Refusal its speaker gets.
pub(crate) fn whisper_text(
    message: &str,
    race: u8,
    language: u32,
) -> Result<(String, u32), ChatRefusal> {
    let language = speakable_language(chat_kind::WHISPER, race, language)?;
    let message = crate::chat::normalized_message(message).ok_or(ChatRefusal::EmptyMessage)?;
    Ok((message, language))
}

pub(crate) fn level_setting(ctx: &ReducerContext, key: &str, default: u32) -> u32 {
    use crate::package_config::game_package_config;
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("chat", key))
        .next()
        .and_then(|row| row.value.parse().ok())
        .unwrap_or(default)
}

pub(crate) fn speaker_level(ctx: &ReducerContext, guid: u64) -> u32 {
    use crate::native::realm_guild::game_guild_character;
    // Local speech sees level-ups before logout. On a split Realm use the
    // level reported with Character presence, including non-guild members.
    crate::helpers::acting_entity_by_guid(ctx, guid)
        .map(|entity| entity.level)
        .or_else(|| crate::helpers::character_by_guid(ctx, guid).map(|c| u32::from(c.level)))
        .or_else(|| {
            ctx.db
                .game_guild_character()
                .guid()
                .find(guid)
                .map(|row| u32::from(row.level))
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy)]
pub(crate) struct WhisperRanks {
    pub speaker: u8,
    pub target: u8,
    pub trial: bool,
}

fn whisper_lines(
    ctx: &ReducerContext,
    speaker_guid: u64,
    request: WhisperRequest,
) -> Result<Vec<RealmChatLine>, ChatRefusal> {
    let ranks = WhisperRanks {
        speaker: crate::helpers::account_rank(ctx, speaker_guid),
        target: crate::helpers::account_rank(ctx, request.target.guid),
        trial: crate::auth::trial_restricted(ctx, speaker_guid),
    };
    let restricted = restricts_stranger(ctx, request.target.guid, speaker_guid, ranks.trial);
    routed_whisper_lines(ctx, speaker_guid, request, restricted, ranks)
}

pub(crate) fn routed_whisper_lines(
    ctx: &ReducerContext,
    speaker_guid: u64,
    request: WhisperRequest,
    restricted: bool,
    ranks: WhisperRanks,
) -> Result<Vec<RealmChatLine>, ChatRefusal> {
    let target = request.target.guid;
    let lines = compose_whisper(speaker_guid, request, |same_team| {
        if ranks.speaker > 0 || ranks.target > 0 {
            return Ok(());
        }
        let minimum = level_setting(ctx, "WhisperDiffZone.MinLevel", 0);
        let wrong_faction = !same_team
            && !crate::package_config::enabled(ctx, "chat", "AllowTwoSide.Interaction.Chat");
        if !wrong_faction && minimum == 0 {
            return Ok(());
        }
        if wrong_faction {
            return Err(ChatRefusal::WrongFaction);
        }
        if speaker_level(ctx, speaker_guid) < minimum {
            return Err(ChatRefusal::WhisperLevel);
        }
        Ok(())
    })?;
    // Friends and self were checked by the recipient's World. Group and guild
    // membership live on the Realm. Trial restrictions precede the optional preference.
    if restricted
        && !crate::group::same_group(ctx, target, speaker_guid)
        && !crate::guild::member(ctx, target).is_some_and(|recipient| {
            crate::guild::member(ctx, speaker_guid)
                .is_some_and(|sender| sender.guild_id == recipient.guild_id)
        })
    {
        if ranks.target == 0 && ranks.trial {
            return Err(ChatRefusal::FriendsOnly);
        }
        if crate::package_config::enabled(ctx, "chat", "WhisperRestriction")
            && !(level_setting(ctx, "GM.LoginState", 2) == 1 && ranks.speaker > 0)
        {
            return Ok(Vec::new());
        }
    }
    Ok(lines)
}

fn compose_whisper(
    speaker_guid: u64,
    request: WhisperRequest,
    admit: impl FnOnce(bool) -> Result<(), ChatRefusal>,
) -> Result<Vec<RealmChatLine>, ChatRefusal> {
    let (message, universal) =
        whisper_text(&request.message, request.speaker.race, request.language)?;
    let target = request.target;
    admit(lyracore_shared::faction::same_team(
        request.speaker.race,
        target.race,
    ))?;
    let to = |recipient: u64, kind: u8, named: u64, tag: u8, text: String| RealmChatLine {
        kind,
        speaker_guid: named,
        language: universal,
        chat_tag: tag,
        channel_name: String::new(),
        message: text,
        recipients: vec![recipient],
        ignorable: false,
        speaker_rank: 0,
    };
    // vmangos delivers a whisper to a Character that ignores the speaker; its client drops it and
    // answers CMSG_CHAT_IGNORED.
    let mut lines = Vec::with_capacity(3);
    lines.push(to(
        target.guid,
        chat_kind::WHISPER,
        speaker_guid,
        request.speaker.chat_tag,
        message.clone(),
    ));
    lines.push(to(
        speaker_guid,
        chat_kind::WHISPER_INFORM,
        target.guid,
        match target.away_kind {
            chat_kind::AFK => chat_tag::AFK,
            chat_kind::DND => chat_tag::DND,
            _ => chat_tag::NONE,
        },
        message,
    ));
    if matches!(target.away_kind, chat_kind::AFK | chat_kind::DND) {
        lines.push(to(
            speaker_guid,
            target.away_kind,
            target.guid,
            chat_tag::NONE,
            target.away_message,
        ));
    }
    Ok(lines)
}

pub(crate) fn emit(ctx: &ReducerContext, line: RealmChatLine) {
    crate::native::chat::realm_chat_line(ctx, &line);
    crate::native::realm_party::relay_chat(ctx, &line);
    ctx.db.game_realm_chat_event().insert(RealmChatEvent {
        id: 0,
        kind: line.kind,
        speaker_guid: line.speaker_guid,
        language: line.language,
        chat_tag: line.chat_tag,
        channel_name: line.channel_name,
        message: line.message,
        recipients: line.recipients,
        ignorable: line.ignorable,
        created_at: crate::time::now(ctx),
    });
}

fn refused_chat(refusal: ChatRefusal, speaker_guid: u64) -> String {
    let tag = refusal.as_tag();
    spacetimedb::log::info!("chat refused {tag}: speaker {speaker_guid}");
    tag.to_string()
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_realm_chat_event, crate::EVENT_TTL_MICROS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whisper_is_refused_empty_or_in_the_addon_language_and_reaches_its_target_in_universal() {
        use lyracore_shared::chat::language;
        assert_eq!(
            whisper_text("hi", 1, language::ADDON),
            Err(ChatRefusal::UnsupportedKind)
        );
        assert_eq!(
            whisper_text("   ", 1, language::COMMON),
            Err(ChatRefusal::EmptyMessage)
        );
        assert_eq!(
            whisper_text(" hi ", 1, language::ORCISH),
            Err(ChatRefusal::UnknownLanguage)
        );
        assert_eq!(
            whisper_text(" hi ", 3, language::DWARVISH),
            Ok(("hi".to_string(), language::UNIVERSAL))
        );
    }
    use lyracore_shared::chat::chat_tag;

    fn request(kind: u8, race: u8, language: u32, message: &str) -> RealmChatRequest {
        RealmChatRequest {
            kind,
            language,
            channel_name: String::new(),
            target_guid: 0,
            message: message.to_string(),
            speaker: SpeakerFacts {
                race,
                chat_tag: chat_tag::DND,
            },
        }
    }

    fn party(recipients: &[u64]) -> Result<ChatAudience, ChatRefusal> {
        Ok(ChatAudience {
            recipients: recipients.to_vec(),
            ignorable: false,
            channel_name: String::new(),
        })
    }

    #[test]
    fn a_party_line_carries_the_audience_language_and_speaker_tag() {
        let line = compose(
            10,
            request(chat_kind::PARTY, 1, language::COMMON, "  form up  "),
            |_| party(&[10, 20]),
        )
        .unwrap();
        assert_eq!(
            line,
            RealmChatLine {
                kind: chat_kind::PARTY,
                speaker_guid: 10,
                language: language::COMMON,
                chat_tag: chat_tag::DND,
                channel_name: String::new(),
                message: "form up".to_string(),
                recipients: vec![10, 20],
                ignorable: false,
                speaker_rank: 0,
            }
        );
    }

    #[test]
    fn an_addon_line_keeps_its_payload_untrimmed() {
        let line = compose(
            10,
            request(chat_kind::GUILD, 1, language::ADDON, "LCTEST\t ping "),
            |_| party(&[10, 20]),
        )
        .unwrap();
        assert_eq!(line.message, "LCTEST\t ping ");
        assert_eq!(line.language, 0xFFFF_FFFF);
    }

    #[test]
    fn an_empty_line_is_refused_before_any_other_gate() {
        let asked = std::cell::Cell::new(false);
        let refusal = compose(
            10,
            request(chat_kind::PARTY, 1, language::ORCISH, " \t "),
            |_| {
                asked.set(true);
                party(&[10])
            },
        );
        assert_eq!(refusal, Err(ChatRefusal::EmptyMessage));
        assert!(!asked.get(), "no audience is read for an empty line");
    }

    #[test]
    fn an_unknown_language_is_refused_before_the_audience_is_read() {
        let refusal = compose(
            10,
            request(chat_kind::PARTY, 1, language::ORCISH, "zug"),
            |_| Err(ChatRefusal::NotInGroup),
        );
        assert_eq!(refusal, Err(ChatRefusal::UnknownLanguage));
    }

    #[test]
    fn the_audience_refusal_is_the_answer_once_language_passes() {
        let refusal = compose(
            10,
            request(chat_kind::PARTY, 1, language::COMMON, "hi"),
            |_| Err(ChatRefusal::NotInGroup),
        );
        assert_eq!(refusal, Err(ChatRefusal::NotInGroup));
    }

    fn ignored(target_guid: u64) -> RealmChatRequest {
        RealmChatRequest {
            target_guid,
            ..request(chat_kind::IGNORED, 1, language::UNIVERSAL, "Ignorer")
        }
    }

    #[test]
    fn an_ignored_notice_goes_to_the_dropped_speaker_alone() {
        let line = compose(30, ignored(10), ignored_audience).unwrap();
        assert_eq!(
            line,
            RealmChatLine {
                kind: 0x16,
                speaker_guid: 30,
                language: 0,
                chat_tag: 0,
                channel_name: String::new(),
                message: "Ignorer".to_string(),
                recipients: vec![10],
                ignorable: false,
                speaker_rank: 0,
            }
        );
    }

    #[test]
    fn an_ignored_notice_without_a_target_is_refused() {
        assert_eq!(
            compose(30, ignored(0), ignored_audience),
            Err(ChatRefusal::UnsupportedKind)
        );
    }

    fn ordinary_whisper(
        speaker: u64,
        request: WhisperRequest,
    ) -> Result<Vec<RealmChatLine>, ChatRefusal> {
        compose_whisper(speaker, request, |same_team| {
            same_team.then_some(()).ok_or(ChatRefusal::WrongFaction)
        })
    }

    const SPEAKER: u64 = 10;
    const TARGET: u64 = 20;

    fn whisper(target_race: u8, away_kind: u8, away_message: &str) -> WhisperRequest {
        WhisperRequest {
            language: 7,
            message: " meet me at the gate ".to_string(),
            speaker: SpeakerFacts {
                race: 1,
                chat_tag: chat_tag::DND,
            },
            target: WhisperTargetFacts {
                guid: TARGET,
                race: target_race,
                name: "Target".to_string(),
                away_kind,
                away_message: away_message.to_string(),
            },
        }
    }

    fn line(kind: u8, named: u64, tag: u8, message: &str, recipient: u64) -> RealmChatLine {
        RealmChatLine {
            kind,
            speaker_guid: named,
            language: 0,
            chat_tag: tag,
            channel_name: String::new(),
            message: message.to_string(),
            recipients: vec![recipient],
            ignorable: false,
            speaker_rank: 0,
        }
    }

    #[test]
    fn a_whisper_is_the_incoming_line_then_the_echo() {
        assert_eq!(
            ordinary_whisper(SPEAKER, whisper(3, 0, "")),
            Ok(vec![
                line(0x06, SPEAKER, 2, "meet me at the gate", TARGET),
                line(0x07, TARGET, 0, "meet me at the gate", SPEAKER),
            ])
        );
    }

    #[test]
    fn an_afk_target_adds_its_auto_reply_after_the_echo() {
        assert_eq!(
            ordinary_whisper(SPEAKER, whisper(1, 0x14, "brb food")),
            Ok(vec![
                line(0x06, SPEAKER, 2, "meet me at the gate", TARGET),
                line(0x07, TARGET, 1, "meet me at the gate", SPEAKER),
                line(0x14, TARGET, 0, "brb food", SPEAKER),
            ])
        );
    }

    #[test]
    fn an_away_target_without_text_sends_an_empty_reply() {
        let lines = ordinary_whisper(SPEAKER, whisper(1, 0x14, "")).unwrap();
        assert_eq!(lines[2], line(0x14, TARGET, 0, "", SPEAKER));
        let lines = ordinary_whisper(SPEAKER, whisper(1, 0x15, "")).unwrap();
        assert_eq!(lines[2], line(0x15, TARGET, 0, "", SPEAKER));
    }

    #[test]
    fn a_whisper_to_the_other_team_is_refused() {
        assert_eq!(
            ordinary_whisper(SPEAKER, whisper(2, 0, "")),
            Err(ChatRefusal::WrongFaction)
        );
    }

    #[test]
    fn an_empty_whisper_is_refused_before_the_team() {
        let mut request = whisper(2, 0, "");
        request.message = "   ".to_string();
        assert_eq!(
            ordinary_whisper(SPEAKER, request),
            Err(ChatRefusal::EmptyMessage)
        );
    }

    #[test]
    fn an_addon_whisper_is_refused() {
        let mut request = whisper(1, 0, "");
        request.language = 0xFFFF_FFFF;
        assert_eq!(
            ordinary_whisper(SPEAKER, request),
            Err(ChatRefusal::UnsupportedKind)
        );
    }

    #[test]
    fn a_self_whisper_is_the_incoming_line_and_the_echo() {
        let mut request = whisper(1, 0, "");
        request.target.guid = SPEAKER;
        assert_eq!(
            ordinary_whisper(SPEAKER, request),
            Ok(vec![
                line(0x06, SPEAKER, 2, "meet me at the gate", SPEAKER),
                line(0x07, SPEAKER, 0, "meet me at the gate", SPEAKER),
            ])
        );
    }
}
