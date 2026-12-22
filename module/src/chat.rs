use spacetimedb::{table, Identity, ReducerContext, Table, Timestamp};

use crate::game_world_entity;
use lyracore_protocol::messages::vanilla::{Emote, TextEmote};
use lyracore_shared::chat::ChatRefusal;

pub const CHAT_SAY: u8 = lyracore_shared::chat::broadcast_chat::SAY;
pub const CHAT_YELL: u8 = lyracore_shared::chat::broadcast_chat::YELL;
pub const CHAT_TEXT_EMOTE: u8 = lyracore_shared::chat::broadcast_chat::CREATURE_TEXT_EMOTE;
pub const CHAT_EMOTE: u8 = lyracore_shared::chat::broadcast_chat::EMOTE;

pub(crate) const MAX_CHAT_LEN: usize = 255;

#[table(accessor = game_chat_event_live, name = "volatile_game_chat_event_live", public, event)]
pub struct ChatEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub sender_guid: u64,
    pub chat_type: u8,
    pub language: u8,
    pub message: String,
    pub created_at: Timestamp,
    #[default(0u64)]
    pub target_guid: u64,
}

pub(crate) fn is_supported_chat_type(chat_type: u8) -> bool {
    use lyracore_shared::chat::broadcast_chat::{
        CREATURE_BOSS_EMOTE, CREATURE_BOSS_WHISPER, CREATURE_WHISPER, CREATURE_ZONE_EMOTE,
        CREATURE_ZONE_YELL,
    };
    matches!(
        chat_type,
        CHAT_SAY
            | CHAT_YELL
            | CHAT_TEXT_EMOTE
            | CREATURE_BOSS_EMOTE
            | CREATURE_BOSS_WHISPER
            | CREATURE_WHISPER
            | CREATURE_ZONE_YELL
            | CREATURE_ZONE_EMOTE
    )
}

pub(crate) fn normalized_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_CHAT_LEN).collect())
}

// Addons frame their own bytes; trimming would alter the payload in transit.
pub(crate) fn addon_payload(raw: &str) -> Option<String> {
    (!raw.is_empty()).then(|| raw.chars().take(MAX_CHAT_LEN).collect())
}

#[derive(Debug)]
pub(crate) enum SpeechRefusal {
    UnsupportedChatType(u8),
    Language(ChatRefusal),
    DeadSpeaker,
    EmptyMessage,
}

impl std::fmt::Display for SpeechRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedChatType(chat_type) => write!(f, "unsupported chat type {chat_type}"),
            Self::Language(refusal) => f.write_str(refusal.as_tag()),
            Self::DeadSpeaker => f.write_str("dead players cannot speak"),
            Self::EmptyMessage => f.write_str("empty message"),
        }
    }
}

pub(crate) fn apply_send_chat(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    chat_type: u8,
    language: u8,
    message: String,
) -> Result<(), String> {
    speak(ctx, sender, chat_type, u32::from(language), message).map_err(|r| r.to_string())
}

// A player's say, yell or emote line; every Gate runs before the event or any entity change.
pub(crate) fn speak(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    chat_type: u8,
    language: u32,
    message: String,
) -> Result<(), SpeechRefusal> {
    admit_player_line(chat_type, sender.race(), language)?;
    write_chat_event(ctx, sender, 0, chat_type, language as u8, message, None)
}

fn admit_player_line(chat_type: u8, race: u8, language: u32) -> Result<(), SpeechRefusal> {
    use lyracore_shared::chat::chat_kind;
    let kind = match chat_type {
        CHAT_SAY => chat_kind::SAY,
        CHAT_YELL => chat_kind::YELL,
        CHAT_EMOTE => chat_kind::EMOTE,
        _ => return Err(SpeechRefusal::UnsupportedChatType(chat_type)),
    };
    lyracore_shared::chat::speakable_language(kind, race, language)
        .map(drop)
        .map_err(SpeechRefusal::Language)
}

pub(crate) fn apply_send_chat_to(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    target_guid: u64,
    chat_type: u8,
    language: u8,
    message: String,
) -> Result<(), String> {
    apply_broadcast_to(ctx, sender, target_guid, chat_type, language, message, None)
}

pub(crate) fn apply_broadcast_to(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    target_guid: u64,
    chat_type: u8,
    language: u8,
    message: String,
    broadcast_id: Option<u32>,
) -> Result<(), String> {
    validate_broadcast(ctx, target_guid, chat_type)?;
    write_chat_event(
        ctx,
        sender,
        target_guid,
        chat_type,
        language,
        message,
        broadcast_id,
    )
    .map_err(|refusal| refusal.to_string())
}

fn validate_broadcast(ctx: &ReducerContext, target_guid: u64, chat_type: u8) -> Result<(), String> {
    if !is_supported_chat_type(chat_type) {
        return Err(format!("unsupported chat type {chat_type}"));
    }
    if lyracore_shared::chat::broadcast_chat::is_whisper(chat_type)
        && !ctx
            .db
            .game_world_entity()
            .guid()
            .find(target_guid)
            .is_some_and(|target| target.is_player())
    {
        return Err("creature whisper requires a Character recipient".to_string());
    }
    Ok(())
}

// d9173eca Map::ScriptCommand_Talk accepts any WorldObject. The four Scourge
// Cauldrons speak broadcast 6553 without an associated creature spawn.
pub(crate) fn object_broadcast(
    ctx: &ReducerContext,
    object: &crate::gameobject::GameObject,
    target_guid: u64,
    chat_type: u8,
    line: &crate::CreatureAiBroadcastText,
) -> Result<(), String> {
    use crate::gameobject::game_gameobject_template;
    validate_broadcast(ctx, target_guid, chat_type)?;
    let template = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .ok_or("missing object speaker")?;
    let message = normalized_message(line.text_for_gender(0)).ok_or("empty object speech")?;
    let event = ctx.db.game_chat_event_live().insert(ChatEvent {
        id: 0,
        sender_guid: object.guid,
        chat_type,
        language: line.language_id,
        message,
        created_at: crate::time::now(ctx),
        target_guid,
    });
    crate::native::chat::object_speech(ctx, object, template.name, &event, line.id);
    Ok(())
}

fn write_chat_event(
    ctx: &ReducerContext,
    mut sender: crate::WorldEntity,
    target_guid: u64,
    chat_type: u8,
    language: u8,
    message: String,
    broadcast_id: Option<u32>,
) -> Result<(), SpeechRefusal> {
    if sender.dead && sender.is_player() {
        return Err(SpeechRefusal::DeadSpeaker);
    }
    let text = normalized_message(&message).ok_or(SpeechRefusal::EmptyMessage)?;
    let language = if chat_type == CHAT_EMOTE {
        lyracore_shared::chat::language::UNIVERSAL as u8
    } else {
        language
    };
    if lyracore_shared::chat::broadcast_chat::is_zone_wide(chat_type) {
        let at = crate::world::position(ctx, &sender);
        sender.zone_id =
            crate::terrain::zone_id_at_height(ctx, sender.map_id, at.x, at.y, at.z).unwrap_or(0);
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(sender.guid)
            .is_some()
        {
            sender = sender.update(ctx);
        }
    }
    let event = ctx.db.game_chat_event_live().insert(ChatEvent {
        id: 0,
        sender_guid: sender.guid,
        chat_type,
        language,
        message: text,
        created_at: crate::time::now(ctx),
        target_guid,
    });
    crate::native::chat::speech(ctx, &sender, &event, broadcast_id);
    Ok(())
}

#[table(accessor = game_emote_event_live, name = "volatile_game_emote_event_live", public, event)]
pub struct EmoteEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub sender_guid: u64,
    pub text_emote: u32,
    pub emote_anim: u32,
    pub created_at: Timestamp,
    #[default(0u64)]
    pub target_guid: u64,
    #[default(0u32)]
    pub map_id: u32,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
}

pub(crate) fn apply_send_emote(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    text_emote: u32,
    emote_anim: u32,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    if sender.unit_flags & crate::world::UNIT_FLAG_PREVENT_ANIM != 0 {
        return Ok(());
    }
    let animation = if text_emote == 0 {
        let Ok(command @ (Emote::OneshotNone | Emote::OneshotWave)) = Emote::try_from(emote_anim)
        else {
            return Ok(());
        };
        Some(command)
    } else {
        let Ok(text) = TextEmote::try_from(text_emote) else {
            return Ok(());
        };
        crate::native::chat::text_animation(text)
    };
    let sender = if !sender.dead && animation.is_some() {
        crate::spell::interrupt_on_animation(ctx, sender.guid);
        // A channel or Aura ending can change the unit that will hold the emote state.
        crate::helpers::live_entity(ctx, sender.guid)?
    } else {
        sender
    };
    emit_emote(ctx, sender, text_emote, emote_anim, target_guid, animation)
}

// Scripted commands bypass player input restrictions and never cancel a channel.
pub(crate) fn emit_emote(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    text_emote: u32,
    emote_anim: u32,
    target_guid: u64,
    animation: Option<Emote>,
) -> Result<(), crate::Refusal> {
    if sender.dead {
        return Err("dead players cannot emote".into());
    }
    let (map_id, instance_id, grid_x, grid_y) = crate::helpers::entity_addr(&sender);
    let event = ctx.db.game_emote_event_live().insert(EmoteEvent {
        id: 0,
        sender_guid: sender.guid,
        text_emote,
        emote_anim,
        created_at: crate::time::now(ctx),
        target_guid,
        map_id,
        instance_id,
        grid_x,
        grid_y,
    });
    crate::native::chat::text_emote(ctx, sender, &event, animation);
    Ok(())
}

#[table(
    accessor = game_system_message_event,
    name = "volatile_game_system_message_event",
    public,
    index(accessor = by_recipient, btree(columns = [recipient_guid])),
)]
pub struct SystemMessageEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_identity: Identity,
    pub recipient_guid: u64,
    pub message: String,
    pub created_at: Timestamp,
}

pub(crate) fn emit_system_message(
    ctx: &ReducerContext,
    character_guid: u64,
    message: String,
) -> Result<(), String> {
    let online = crate::helpers::character_by_guid(ctx, character_guid).map(|c| c.online);
    let event = prepare_system_message(character_guid, online, &message, crate::time::now(ctx))?;
    let event = ctx.db.game_system_message_event().insert(event);
    crate::native::chat::system_message(ctx, &event);
    Ok(())
}

fn prepare_system_message(
    character_guid: u64,
    online: Option<bool>,
    message: &str,
    created_at: Timestamp,
) -> Result<SystemMessageEvent, String> {
    let Some(online) = online else {
        return Err(format!(
            "system message recipient {character_guid} is not present on this Shard"
        ));
    };
    if !online {
        return Err(format!(
            "system message recipient {character_guid} is offline"
        ));
    }
    let message = normalized_message(message).ok_or_else(|| "empty system message".to_string())?;
    Ok(SystemMessageEvent {
        id: 0,
        recipient_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        recipient_guid: character_guid,
        message,
        created_at,
    })
}

pub const MAX_FRIENDS: usize = 50;
pub const MAX_IGNORED: usize = 25;

#[table(accessor = game_character_contact, public,
    index(accessor = by_owner, btree(columns = [owner_guid])),
    index(accessor = by_target, btree(columns = [target_guid]))
)]
pub struct ContactEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner_guid: u64,
    pub owner_identity: Identity,
    pub target_guid: u64,
    pub is_ignore: bool,
}

crate::character_owned!(delete, fn sweep_delete_game_character_contact(ctx, character_guid) {
    let contacts = ctx.db.game_character_contact();
    for r in contacts.by_owner().filter(&character_guid).collect::<Vec<_>>() {
        contacts.id().delete(r.id);
    }
    for r in contacts.by_target().filter(character_guid).collect::<Vec<_>>() {
        contacts.id().delete(r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_contact(ctx, character_guid, io) {
    table = game_character_contact,
    by = by_owner,
    remint = id,
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContactRefusal {
    AddSelf,
    AlreadyOnList,
    ListFull,
    NotOnList,
    Enemy,
}

impl ContactRefusal {
    pub(crate) fn as_tag(self) -> &'static str {
        match self {
            Self::AddSelf => "social:add_self",
            Self::AlreadyOnList => "social:already_on_list",
            Self::ListFull => "social:list_full",
            Self::NotOnList => "social:not_on_list",
            Self::Enemy => "social:enemy",
        }
    }
}

pub(crate) fn refused_contact(refusal: ContactRefusal, detail: &str) -> ContactRefusal {
    spacetimedb::log::info!("contact refused {}: {detail}", refusal.as_tag());
    refusal
}

pub(crate) fn add_contact(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    target_guid: u64,
    is_ignore: bool,
    target_race: Option<u8>,
) -> Result<(), ContactRefusal> {
    let owner = ContactOwner {
        guid: sender.guid,
        race: sender.race(),
    };
    let owner_guid = owner.guid;
    insert_contact(ctx, owner, target_guid, is_ignore, target_race).map_err(|refusal| {
        refused_contact(
            refusal,
            &format!("{owner_guid} could not add {target_guid}"),
        )
    })
}

#[derive(Clone, Copy)]
pub(crate) struct ContactOwner {
    pub(crate) guid: u64,
    pub(crate) race: u8,
}

// Adding a contact and seeing their presence are separate Realm policies.
fn allows_cross_faction_friend(ctx: &ReducerContext, guid: u64) -> bool {
    crate::auth::is_game_master(ctx, guid)
        || crate::package_config::enabled(ctx, "social", "AllowTwoSide.AddFriend")
}

pub(crate) fn insert_contact(
    ctx: &ReducerContext,
    owner: ContactOwner,
    target_guid: u64,
    is_ignore: bool,
    target_race: Option<u8>,
) -> Result<(), ContactRefusal> {
    if target_guid == owner.guid {
        return Err(ContactRefusal::AddSelf);
    }
    let refuses_enemy = !is_ignore
        && target_race.is_some_and(|race| !lyracore_shared::faction::same_team(owner.race, race));
    if refuses_enemy && !allows_cross_faction_friend(ctx, owner.guid) {
        return Err(ContactRefusal::Enemy);
    }
    let contacts = ctx.db.game_character_contact();
    let existing: Vec<_> = contacts.by_owner().filter(&owner.guid).collect();
    if existing
        .iter()
        .any(|c| c.target_guid == target_guid && c.is_ignore == is_ignore)
    {
        return Err(ContactRefusal::AlreadyOnList);
    }
    let cap = if is_ignore { MAX_IGNORED } else { MAX_FRIENDS };
    if existing.iter().filter(|c| c.is_ignore == is_ignore).count() >= cap {
        return Err(ContactRefusal::ListFull);
    }
    contacts.insert(ContactEntry {
        id: 0,
        owner_guid: owner.guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        target_guid,
        is_ignore,
    });
    Ok(())
}

pub(crate) fn remove_contact(
    ctx: &ReducerContext,
    sender: crate::WorldEntity,
    target_guid: u64,
    is_ignore: bool,
) -> Result<(), ContactRefusal> {
    let contacts = ctx.db.game_character_contact();
    let Some(row) = contacts
        .by_owner()
        .filter(&sender.guid)
        .find(|c| c.target_guid == target_guid && c.is_ignore == is_ignore)
    else {
        return Err(refused_contact(
            ContactRefusal::NotOnList,
            &format!("{} does not hold {target_guid}", sender.guid),
        ));
    };
    contacts.id().delete(row.id);
    Ok(())
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_system_message_event, crate::EVENT_TTL_MICROS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_creature_broadcast_types_are_supported() {
        assert!(is_supported_chat_type(CHAT_SAY));
        assert!(is_supported_chat_type(CHAT_YELL));
        assert!(is_supported_chat_type(CHAT_TEXT_EMOTE));
        assert!(!is_supported_chat_type(CHAT_EMOTE));
        assert!(!is_supported_chat_type(255));
    }

    #[test]
    fn a_player_line_needs_a_language_the_speakers_race_knows() {
        const HUMAN: u8 = 1;
        const ORC: u8 = 2;
        for chat_type in [CHAT_SAY, CHAT_YELL, CHAT_EMOTE] {
            assert_eq!(
                admit_player_line(chat_type, HUMAN, 1).map_err(|r| r.to_string()),
                Err("chat:unknown_language".to_string()),
                "a Human in Orcish, chat type {chat_type}"
            );
            assert_eq!(
                admit_player_line(chat_type, HUMAN, 7).map_err(|r| r.to_string()),
                Ok(())
            );
            assert_eq!(
                admit_player_line(chat_type, ORC, 1).map_err(|r| r.to_string()),
                Ok(())
            );
            assert_eq!(
                admit_player_line(chat_type, HUMAN, 0).map_err(|r| r.to_string()),
                Ok(())
            );
        }
    }

    #[test]
    fn a_player_cannot_submit_the_creature_text_emote() {
        assert_eq!(
            admit_player_line(CHAT_TEXT_EMOTE, 1, 0).map_err(|r| r.to_string()),
            Err("unsupported chat type 2".to_string())
        );
    }

    #[test]
    fn an_addon_payload_keeps_its_whitespace() {
        assert_eq!(
            addon_payload("LCTEST\t ping ").as_deref(),
            Some("LCTEST\t ping ")
        );
        assert_eq!(addon_payload(" "), Some(" ".to_string()));
        assert_eq!(addon_payload(""), None);
        assert_eq!(
            addon_payload(&"a".repeat(1000)).unwrap().chars().count(),
            MAX_CHAT_LEN
        );
    }

    #[test]
    fn message_is_trimmed_capped_and_empty_rejected() {
        assert_eq!(normalized_message("  hello  ").as_deref(), Some("hello"));
        assert_eq!(normalized_message(""), None);
        assert_eq!(normalized_message("   \t  "), None);
        let long: String = "a".repeat(1000);
        assert_eq!(
            normalized_message(&long).unwrap().chars().count(),
            MAX_CHAT_LEN
        );
        let unicode = "🦀".repeat(300);
        assert_eq!(
            normalized_message(&unicode).as_deref(),
            Some("🦀".repeat(MAX_CHAT_LEN).as_str())
        );
    }

    #[test]
    fn an_online_recipient_produces_one_bounded_system_message_event() {
        let created_at = Timestamp::from_micros_since_unix_epoch(42);
        let event = prepare_system_message(
            9001,
            Some(true),
            &format!("  {}  ", "🦀".repeat(300)),
            created_at,
        )
        .expect("an online Character accepts one System Message");

        assert_eq!(event.id, 0);
        assert_eq!(event.recipient_guid, 9001);
        assert_eq!(event.message, "🦀".repeat(MAX_CHAT_LEN));
        assert_eq!(event.created_at, created_at);
    }

    #[test]
    fn a_missing_or_offline_recipient_produces_no_system_message_event() {
        let now = Timestamp::UNIX_EPOCH;

        assert_eq!(
            prepare_system_message(9001, None, "hello", now)
                .err()
                .as_deref(),
            Some("system message recipient 9001 is not present on this Shard")
        );
        assert_eq!(
            prepare_system_message(9001, Some(false), "hello", now)
                .err()
                .as_deref(),
            Some("system message recipient 9001 is offline")
        );
    }

    #[test]
    fn an_empty_system_message_produces_no_event() {
        assert_eq!(
            prepare_system_message(9001, Some(true), "  \t ", Timestamp::UNIX_EPOCH)
                .err()
                .as_deref(),
            Some("empty system message")
        );
    }
}
