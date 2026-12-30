pub(crate) mod package;

use std::collections::{BTreeMap, BTreeSet};

use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        PartyResult,
    },
};
use lyracore_shared::chat::{chat_kind, ChatRefusal};
use lyracore_shared::group::{event_kind, GroupRefusal, TargetIcon};
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType,
    Table, TimeDuration,
};

use super::directory::{
    game_character_directory, game_character_directory_version, CharacterDirectoryVersion,
};
use super::{directory, realm_shard::game_native_away, Rollback};
use crate::{
    group::{
        self, game_group, game_group_event, game_group_invite, game_group_member,
        game_group_target_icon, Group, GroupAction, GroupMember, Plane,
    },
    instance::JoinReset,
    native::peer_call::report::ReportKey,
    peer::{realm_shard, require_sender, world_shard},
    remote_bindings::peer as remote,
};

// In `game_realm_party_command`, opcode zero carries a Package Group command instead of client
// packet bytes.
const PACKAGE_COMMAND: u32 = 0;

#[table(
    accessor = game_party_character,
    index(accessor = replay_order, btree(columns = [guid, account_id]))
)]
#[derive(Clone)]
pub struct PartyCharacter {
    #[primary_key]
    pub guid: u64,
    pub account_id: u64,
    pub connection: u128,
    pub world: Identity,
    pub name: String,
    pub race: u8,
    pub class: u8,
    pub chat_tag: u8,
    pub identity: Identity,
    pub online: bool,
    pub stats: Option<super::member_stats::MemberEntity>,
    pub revision: u64,
}

#[table(accessor = game_party_membership, index(accessor = by_group, btree(columns = [group_id])))]
pub struct PartyMembership {
    #[primary_key]
    pub guid: u64,
    pub group_id: u64,
    pub raid_slot: u8,
    pub revision: u64,
    // Local to the map of death. The actual Corpse transfers with its owner.
    #[default(None::<RewardCorpse>)]
    pub reward_corpse: Option<RewardCorpse>,
}

#[derive(SpacetimeType)]
pub struct RewardCorpse {
    pub map: u32,
    pub instance: u64,
    pub x: f32,
    pub y: f32,
    expires: i64,
}

#[table(accessor = game_party_projection)]
pub struct PartyProjection {
    #[primary_key]
    pub group_id: u64,
    pub revision: u64,
}

/// A Group join projected while another Shard held the joiner; see docs/instance-lifecycle.md.
#[table(accessor = game_group_join_reset)]
pub struct GroupJoinReset {
    #[primary_key]
    pub character_guid: u64,
    pub revision: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_group_join_reset(ctx, character_guid) {
    ctx.db.game_group_join_reset().character_guid().delete(character_guid);
});
// The blob row carries the membership revision the source applied, not the source's marker;
// `settle_join_reset` reads it once every table has arrived.
crate::character_owned!(transfer, fn sweep_transfer_game_group_join_reset(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || {
            vec![GroupJoinReset {
                character_guid,
                revision: ctx
                    .db
                    .game_party_membership()
                    .guid()
                    .find(character_guid)
                    .map_or(0, |membership| membership.revision),
            }]
        },
        |_: &ReducerContext, _: GroupJoinReset| {},
    );
});

/// Resets an arriving joiner whose source had not applied its join; older blobs keep the marker.
pub(crate) fn settle_join_reset(
    ctx: &ReducerContext,
    guid: u64,
    payload: &[crate::transfer::TableRows],
) -> Result<(), String> {
    let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_group_join_reset")
    else {
        return Ok(());
    };
    let mut outcome = Ok(());
    let carried = crate::transfer::decode_rows::<GroupJoinReset>(&entry.rows, &mut outcome);
    outcome?;
    let Some(applied) = carried.iter().find(|row| row.character_guid == guid) else {
        return Ok(());
    };
    let markers = ctx.db.game_group_join_reset();
    let Some(marker) = markers.character_guid().find(guid) else {
        return Ok(());
    };
    markers.character_guid().delete(guid);
    if marker.revision > applied.revision {
        crate::instance::unbind_arrived_joiner(ctx, guid);
    }
    Ok(())
}

pub(crate) fn join_reset_of(ctx: &ReducerContext, guid: u64) -> Option<GroupJoinReset> {
    ctx.db.game_group_join_reset().character_guid().find(guid)
}

pub(crate) fn store_join_reset(ctx: &ReducerContext, marker: GroupJoinReset) {
    let markers = ctx.db.game_group_join_reset();
    markers.character_guid().delete(marker.character_guid);
    markers.insert(marker);
}

#[derive(SpacetimeType)]
pub struct Member {
    guid: u64,
    raid_slot: u8,
}

#[derive(SpacetimeType)]
pub struct Roster {
    group_id: u64,
    leader: u64,
    loot_method: u8,
    loot_threshold: u8,
    master: u64,
    kind: u8,
    members: Vec<Member>,
    icons: Vec<Icon>,
    disband: Option<PartyDisband>,
}

#[derive(SpacetimeType)]
pub struct Icon {
    icon: u8,
    target: u64,
}

#[derive(SpacetimeType)]
pub struct Event {
    recipient: u64,
    connection: u128,
    kind: u8,
    other: u64,
    payload: String,
}

#[derive(SpacetimeType)]
pub struct Update {
    revision: u64,
    characters: Vec<PartyCharacter>,
    rosters: Vec<Roster>,
    events: Vec<Event>,
    absent: Vec<u64>,
    events_expire_micros: i64,
}

fn encode<T: spacetimedb::Serialize>(value: &T) -> Vec<u8> {
    bsatn::to_vec(value).expect("party state encodes")
}

pub(crate) fn name(ctx: &ReducerContext, guid: u64) -> Option<String> {
    crate::helpers::character_by_guid(ctx, guid)
        .map(|character| character.name)
        .or_else(|| reported_name(ctx, guid))
}

pub(crate) fn names(ctx: &ReducerContext) -> impl Fn(u64) -> Option<String> + '_ {
    let local = crate::helpers::characters_by_guid(ctx);
    move |guid| {
        local(guid)
            .map(|character| character.name)
            .or_else(|| reported_name(ctx, guid))
    }
}

fn reported_name(ctx: &ReducerContext, guid: u64) -> Option<String> {
    ctx.db
        .game_party_character()
        .guid()
        .find(guid)
        .map(|character| character.name)
}

pub(super) fn current(ctx: &ReducerContext, character: &PartyCharacter) -> Option<Identity> {
    let entry = ctx
        .db
        .game_character_directory()
        .guid()
        .find(character.guid)?;
    if character.connection == 0 {
        return (entry.account_id == character.account_id
            && entry.world == character.world
            && super::package_actor::current(ctx, character))
        .then_some(entry.world);
    }
    directory::current_world(
        ctx,
        character.account_id,
        character.guid,
        character.connection,
    )
}

/// Why a report can be stale after a Transfer: docs/architecture.md, "Groups across World Shards".
pub(crate) fn online(ctx: &ReducerContext, guid: u64) -> bool {
    online_character(ctx, guid).is_some()
}

pub(super) fn online_character(ctx: &ReducerContext, guid: u64) -> Option<PartyCharacter> {
    ctx.db
        .game_party_character()
        .guid()
        .find(guid)
        .filter(|character| {
            if world_shard(ctx).is_none() {
                return character.online;
            }
            counts_online(character.online, character.world, current(ctx, character))
        })
}

pub(super) fn counts_online(
    reported_online: bool,
    reported_by: Identity,
    holder: Option<Identity>,
) -> bool {
    holder.is_some_and(|holder| reported_online || holder != reported_by)
}

/// The World Session of a stored report, as the Realm's away record sees it.
#[derive(Clone, Copy)]
enum ReportedSession {
    Held,
    /// A newer World Session of the Character, which sends its own report.
    Newer,
    Ended,
}

/// The copy of a Character that World Shards store.
fn projected(ctx: &ReducerContext, character: PartyCharacter) -> PartyCharacter {
    let version = ctx
        .db
        .game_character_directory_version()
        .guid()
        .find(character.guid);
    let session = if current(ctx, &character).is_some() {
        ReportedSession::Held
    } else if has_world_session_in_realm(ctx, character.guid) {
        ReportedSession::Newer
    } else {
        ReportedSession::Ended
    };
    world_copy(character, version.as_ref(), session)
}

fn world_copy(
    mut character: PartyCharacter,
    version: Option<&CharacterDirectoryVersion>,
    session: ReportedSession,
) -> PartyCharacter {
    let Some(version) =
        version.filter(|version| character.connection != 0 && version.world != character.world)
    else {
        return character;
    };
    let online = match session {
        ReportedSession::Held => true,
        ReportedSession::Newer => return character,
        ReportedSession::Ended => false,
    };
    character.online = online;
    if !online {
        character.stats = None;
    }
    // Revision order: docs/architecture.md, "Groups across World Shards".
    character.revision = version.revision + u64::from(!online);
    character
}

/// Republish a moved or loading Character at its new directory revision.
pub(super) fn moved(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_party_character()
        .guid()
        .find(guid)
        .is_some_and(|character| {
            character.connection != 0 && (!character.online || character.stats.is_none())
        })
    {
        publish(ctx, BTreeSet::new(), &[guid], event_mark(ctx));
    }
}

pub(super) fn named(ctx: &ReducerContext, name: &str) -> Option<u64> {
    let characters = ctx.db.game_party_character();
    let mut matches = characters.iter().filter(|character| {
        character.name.eq_ignore_ascii_case(name) && online(ctx, character.guid)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first.guid)
}

pub(super) fn facts(ctx: &ReducerContext, guid: u64, online: bool) -> Option<PartyCharacter> {
    let player = super::world_session(ctx, guid)?;
    let character = crate::helpers::character_by_guid(ctx, guid)?;
    Some(PartyCharacter {
        guid,
        account_id: player.account_id,
        connection: player.connection_id.to_u128(),
        world: ctx.database_identity(),
        name: character.name,
        race: character.race,
        class: character.class,
        chat_tag: super::available_entity(ctx, guid).map_or(0, |entity| entity.chat_tag()),
        identity: crate::tables::RETIRED_OWNER_IDENTITY,
        online,
        stats: online
            .then(|| super::member_stats::snapshot(ctx, guid))
            .flatten(),
        revision: directory::revision(ctx),
    })
}

#[table(accessor = game_party_presence, outbox(remote::idc_party_presence))]
pub struct PartyPresence {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub character: Vec<u8>,
}

pub(super) fn presence(ctx: &ReducerContext, guid: u64, online: bool) {
    if realm_shard(ctx).is_none() {
        if !online {
            group::leader_presence(ctx, guid, false);
            group::end_invitations(ctx, guid);
        }
    } else if let Some(character) = facts(ctx, guid, online) {
        super::fact_report::report_native(ctx, character, true);
    }
}

/// The same session is loading on another World. Its old Member Stats are no longer current.
pub(super) fn transferred(ctx: &ReducerContext, guid: u64) {
    if realm_shard(ctx).is_some() {
        if let Some(mut character) = facts(ctx, guid, false) {
            character.online = true;
            super::fact_report::report_native(ctx, character, false);
        }
    }
}

fn store_character(ctx: &ReducerContext, character: PartyCharacter) {
    let table = ctx.db.game_party_character();
    let previous = table.guid().find(character.guid);
    if previous
        .as_ref()
        .is_some_and(|old| old.revision >= character.revision)
    {
        return;
    }
    directory::observe_revision(ctx, character.revision);
    if realm_shard(ctx).is_some() {
        if character.stats.as_ref().is_some_and(|stats| stats.alive()) {
            clear_reward_corpse(ctx, character.guid);
        }
        super::social::projected_presence(ctx, previous.as_ref(), &character);
    }
    table.guid().delete(character.guid);
    table.insert(character);
}

pub(crate) fn event_mark(ctx: &ReducerContext) -> u64 {
    ctx.db
        .game_group_event()
        .iter()
        .map(|event| event.id)
        .max()
        .unwrap_or(0)
}

#[reducer]
pub fn idc_party_presence(ctx: &ReducerContext, character: Vec<u8>) -> Result<(), String> {
    directory::require_world(ctx)?;
    let character: PartyCharacter =
        bsatn::from_slice(&character).map_err(|error| error.to_string())?;
    admit_presence(ctx, &character)?;
    record_presence(ctx, character)
}

/// Refuses presence of a Character that the calling World Shard does not hold.
pub(super) fn admit_presence(
    ctx: &ReducerContext,
    character: &PartyCharacter,
) -> Result<(), String> {
    let entry = ctx
        .db
        .game_character_directory()
        .guid()
        .find(character.guid)
        .ok_or("Character is not in the directory")?;
    if entry.world != ctx.sender()
        || entry.account_id != character.account_id
        || (character.online && current(ctx, character) != Some(ctx.sender()))
    {
        return Err("World Shard does not hold this Character".into());
    }
    Ok(())
}

fn session_ended(previous: Option<&PartyCharacter>, current: &PartyCharacter) -> bool {
    !current.online || previous.is_some_and(|old| old.connection != current.connection)
}

// A transfer changes the reporting World while the same connection stays online.
// Publish the new stats, but do not replay login side effects on the destination.
fn presence_changed(previous: Option<&PartyCharacter>, current: &PartyCharacter) -> bool {
    previous.is_none_or(|old| {
        old.online != current.online
            || old.connection != current.connection
            || (current.connection == 0 && old.world != current.world)
    })
}

/// Stores admitted presence and reports what it changed, unless an equal or newer revision is
/// stored.
pub(super) fn record_presence(
    ctx: &ReducerContext,
    character: PartyCharacter,
) -> Result<(), String> {
    let previous = ctx.db.game_party_character().guid().find(character.guid);
    if previous
        .as_ref()
        .is_some_and(|old| old.revision >= character.revision)
    {
        return Ok(());
    }
    let presence_changed = presence_changed(previous.as_ref(), &character);
    if session_ended(previous.as_ref(), &character) {
        group::end_invitations(ctx, character.guid);
    }
    let guid = character.guid;
    let mark = event_mark(ctx);
    store_character(ctx, character);
    let groups = group::group_of(ctx, guid)
        .map(|member| member.group_id)
        .into_iter()
        .collect();
    if presence_changed {
        group::leader_presence(ctx, guid, online(ctx, guid));
        // Capture the old group above so a repaired disband reaches its mirrors.
        group::restore_membership(ctx, guid);
        if let Some(member) = group::group_of(ctx, guid) {
            group::push_list_to_all(ctx, member.group_id);
        }
    }
    if presence_changed && online(ctx, guid) {
        crate::meeting_stone::resume_seeker(ctx, guid)?;
    }
    publish(ctx, groups, &[guid], mark);
    Ok(())
}

/// Marks every Character of a World Session offline. This Realm Shard no longer knows which World
/// Sessions there were, and none outlasts a restart.
pub(super) fn restarted(ctx: &ReducerContext) {
    let characters = ctx.db.game_party_character();
    let online = characters
        .iter()
        .filter(|row| row.online && row.connection != 0);
    for mut character in online.collect::<Vec<_>>() {
        let guid = character.guid;
        character.online = false;
        character.stats = None;
        character.revision = directory::revision(ctx);
        if let Err(error) = record_presence(ctx, character) {
            spacetimedb::log::warn!("Group presence of {guid} at a restart: {error}");
        }
        crate::meeting_stone::remove_solo_seeker(ctx, guid);
    }
}

/// Peer Call kind 7: a Character's Group request, Realm chat line, Meeting Stone request, the
/// first leg of its Instance reset or a Package Group command, from its World Shard to the Realm
/// Shard. Nothing is resent, because a resent command could overtake a later one; see
/// `docs/architecture.md#peer-calls`.
#[derive(SpacetimeType)]
pub(crate) enum Message {
    /// A Group request.
    Command(CommandCall),
    /// A party, raid, raid leader, raid warning, guild or officer line.
    Chat(ChatCall),
    /// A Meeting Stone request.
    MeetingStone(StoneCall),
    /// The first leg of an Instance reset.
    Reset(ResetCall),
    /// A Package Group command.
    Package(package::PackageCall),
}

/// `body` holds the client packet's wire bytes after its opcode.
#[derive(SpacetimeType)]
pub(crate) struct CommandCall {
    pub character: PartyCharacter,
    pub opcode: u32,
    pub body: Vec<u8>,
}

/// The Realm Shard runs `realm_chat::line_text` on `message` and `language` again.
#[derive(SpacetimeType)]
pub(crate) struct ChatCall {
    pub character: PartyCharacter,
    pub kind: u8,
    pub language: u32,
    pub message: String,
}

#[derive(SpacetimeType)]
pub(crate) struct StoneCall {
    pub character: PartyCharacter,
    pub request: StoneRequest,
}

#[derive(SpacetimeType, Clone, Copy)]
pub(crate) enum StoneRequest {
    /// The admitted area.
    Join(u32),
    Leave,
    Info,
    JoinWithTree(StonePreference),
}

#[derive(SpacetimeType, Clone, Copy)]
pub(crate) struct StonePreference {
    pub area: u32,
    pub tree: u8,
}

#[derive(SpacetimeType)]
pub(crate) struct ResetCall {
    pub character: PartyCharacter,
    pub bindings: Vec<crate::instance::ResetBinding>,
    pub expires: i64,
}

impl Message {
    fn character(&self) -> &PartyCharacter {
        match self {
            Self::Command(call) => &call.character,
            Self::Chat(call) => &call.character,
            Self::MeetingStone(call) => &call.character,
            Self::Reset(call) => &call.character,
            Self::Package(call) => &call.character,
        }
    }

    /// The notice the World Session gets when the Realm Shard cannot run the call.
    fn unavailable(&self) -> ServerOpcodeMessage {
        match self {
            Self::Reset(_) => super::instance_reset::unavailable(),
            Self::MeetingStone(_) => super::rollback::unavailable("Meeting Stone"),
            Self::Chat(call) if matches!(call.kind, chat_kind::GUILD | chat_kind::OFFICER) => {
                super::rollback::unavailable("Guild")
            }
            _ => super::rollback::unavailable("Party"),
        }
    }
}

impl super::peer_call::Call for Message {
    const KIND: super::peer_call::CallKind = super::peer_call::CallKind::Party;

    fn subject(&self) -> String {
        let guid = self.character().guid;
        match self {
            Self::Command(call) => format!("Group request {} of Character {guid}", call.opcode),
            Self::Chat(call) => format!("Realm chat line ({}) of Character {guid}", call.kind),
            Self::MeetingStone(_) => format!("Meeting Stone request of Character {guid}"),
            Self::Reset(_) => format!("Instance reset of Character {guid}"),
            Self::Package(_) => format!("Package Group command of Character {guid}"),
        }
    }
}

pub(super) fn submit(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: &ClientOpcodeMessage,
) -> Result<bool, Rollback> {
    if realm_shard(ctx).is_none() {
        return Ok(false);
    }
    if let ClientOpcodeMessage::CMSG_MESSAGECHAT(chat) = message {
        let kind = super::chat::kind(&chat.chat_type)
            .filter(|kind| is_realm_chat(*kind))
            .ok_or("not a Realm chat request")?;
        let character = sender(ctx, connection, guid)?;
        // The Realm Shard would refuse this line, so it is refused here before it leaves. As in
        // vmangos, an empty line is dropped after the flood limit counted it, and a line in a
        // language the speaker does not know is refused before it counts (`ChatHandler.cpp:175`,
        // `:236` and `:46` at d9173eca).
        let (message, language) = match crate::realm_chat::line_text(
            kind,
            character.race,
            chat.language.as_int(),
            &chat.message,
        ) {
            Ok(line) => line,
            Err(ChatRefusal::EmptyMessage) => return Ok(true),
            Err(refusal) => {
                return Err(Rollback::replies(
                    super::chat::refusal_packet(guid, kind, String::new(), refusal)
                        .into_iter()
                        .collect(),
                    "Realm chat refused",
                ))
            }
        };
        let revision = character.revision;
        let sent = send(
            ctx,
            Message::Chat(ChatCall {
                character,
                kind,
                language,
                message,
            }),
        )?;
        super::preference_sync::hold_end(ctx, connection, revision);
        return Ok(sent);
    }
    let (opcode, body) = client_frame(message)?;
    let character = sender(ctx, connection, guid)?;
    send(
        ctx,
        Message::Command(CommandCall {
            character,
            opcode,
            body,
        }),
    )
}

/// Sends a Meeting Stone request; false on a Shard that holds the whole Realm.
pub(super) fn submit_stone(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    request: StoneRequest,
) -> Result<bool, Rollback> {
    if realm_shard(ctx).is_none() {
        return Ok(false);
    }
    let character = sender(ctx, connection, guid)?;
    let request = match request {
        StoneRequest::Join(area) => crate::meeting_stone::talent_tree(ctx, guid)
            .map_or(request, |tree| {
                StoneRequest::JoinWithTree(StonePreference { area, tree })
            }),
        other => other,
    };
    send(ctx, Message::MeetingStone(StoneCall { character, request }))
}

/// Sends the first leg of an Instance reset to the Realm Shard.
pub(super) fn submit_reset(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    bindings: Vec<crate::instance::ResetBinding>,
    expires: i64,
) -> Result<bool, Rollback> {
    if realm_shard(ctx).is_none() {
        return Ok(false);
    }
    let character = sender(ctx, connection, guid)?;
    send(
        ctx,
        Message::Reset(ResetCall {
            character,
            bindings,
            expires,
        }),
    )
}

fn sender(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
) -> Result<PartyCharacter, Rollback> {
    let character = facts(ctx, guid, true).ok_or("Character is not in world")?;
    if character.connection != connection.to_u128() {
        return Err("World Session changed".into());
    }
    Ok(character)
}

// A call goes only to a Realm Shard that is a Peer Shard: one that this World Shard no longer lists
// would change a Group whose Peer Reports, and whose chat lines, this World Shard then refuses.
fn send(ctx: &ReducerContext, message: Message) -> Result<bool, Rollback> {
    let Some(realm) = realm_shard(ctx).filter(|realm| crate::peer::is_peer(ctx, *realm)) else {
        return Err(Rollback::reply(
            message.unavailable(),
            "Realm Shard is not a Peer Shard",
        ));
    };
    super::peer_call::try_send(ctx, realm, &message)
        .map_err(|oversized| Rollback::reply(message.unavailable(), oversized.to_string()))?;
    Ok(true)
}

/// The opcode and body a client message has in its unencrypted world frame.
pub(super) fn client_frame(message: &ClientOpcodeMessage) -> Result<(u32, Vec<u8>), String> {
    let mut frame = Vec::new();
    message
        .write_unencrypted_client(&mut frame)
        .map_err(|error| error.to_string())?;
    let opcode = u32::from_le_bytes(frame[2..6].try_into().expect("encoded client header"));
    Ok((opcode, frame[6..].to_vec()))
}

/// The outbox from before Peer Calls. No production path writes it; its receiver and result
/// reducer stay until its rows drain (ADR 0010 decision 6).
#[table(accessor = game_realm_party_command, outbox(remote::idc_realm_party_command))]
pub struct RealmPartyCommand {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub character: Vec<u8>,
    pub opcode: u32,
    pub body: Vec<u8>,
}

impl RealmPartyCommand {
    /// The kind 7 message this row from before Peer Calls carries.
    fn message(&self) -> Result<Message, String> {
        let character: PartyCharacter = super::peer_call::decode(&self.character)?;
        Ok(match self.opcode {
            PACKAGE_COMMAND => Message::Package(package::PackageCall::before_calls(
                character,
                super::peer_call::decode(&self.body)?,
            )),
            codec::CMSG_RESET_INSTANCES_OPCODE => {
                let (bindings, expires) = super::peer_call::decode(&self.body)?;
                Message::Reset(ResetCall {
                    character,
                    bindings,
                    expires,
                })
            }
            codec::CMSG_MEETINGSTONE_JOIN_OPCODE => Message::MeetingStone(StoneCall {
                character,
                request: StoneRequest::Join(u32::from_le_bytes(
                    self.body
                        .as_slice()
                        .try_into()
                        .map_err(|_| "invalid admitted Meeting Stone area")?,
                )),
            }),
            codec::CMSG_MEETINGSTONE_LEAVE_OPCODE => Message::MeetingStone(StoneCall {
                character,
                request: StoneRequest::Leave,
            }),
            codec::CMSG_MEETINGSTONE_INFO_OPCODE => Message::MeetingStone(StoneCall {
                character,
                request: StoneRequest::Info,
            }),
            opcode => match lyracore_protocol::world::decode(opcode, &self.body) {
                Ok(ClientOpcodeMessage::CMSG_MESSAGECHAT(chat)) => Message::Chat(ChatCall {
                    character,
                    kind: super::chat::kind(&chat.chat_type)
                        .filter(|kind| is_realm_chat(*kind))
                        .ok_or("not a Realm chat request")?,
                    language: chat.language.as_int(),
                    message: chat.message,
                }),
                _ => Message::Command(CommandCall {
                    character,
                    opcode,
                    body: self.body.clone(),
                }),
            },
        })
    }
}

#[reducer]
pub fn idc_realm_party_command(
    ctx: &ReducerContext,
    character: Vec<u8>,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let row = RealmPartyCommand {
        id: 0,
        database: remote::Identity(ctx.sender()),
        character,
        opcode,
        body,
    };
    apply(ctx, row.message()?)
}

#[derive(SpacetimeType)]
pub(super) struct OfflineMaster {
    group_id: u64,
    previous: u64,
}

impl super::peer_call::Call for OfflineMaster {
    const KIND: super::peer_call::CallKind = super::peer_call::CallKind::OfflineMaster;

    fn subject(&self) -> String {
        format!(
            "offline master {} of Group {}",
            self.previous, self.group_id
        )
    }
}

pub(crate) fn report_offline_master(ctx: &ReducerContext, group_id: u64, previous: u64) {
    if let Some(realm) = realm_shard(ctx) {
        super::peer_call::send(ctx, realm, &OfflineMaster { group_id, previous });
    }
}

pub(super) fn apply_offline_master(
    ctx: &ReducerContext,
    report: OfflineMaster,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let Some(mut group) = ctx.db.game_group().group_id().find(report.group_id) else {
        return Ok(());
    };
    // A later leader decision or reconnect outranks the World Shard's projection.
    let mark = event_mark(ctx);
    if crate::loot::rolls::current_master(&group) == report.previous
        && crate::loot::rolls::replace_offline_master(ctx, &mut group)
    {
        ctx.db.game_group().group_id().update(group);
        group::push_list_to_all(ctx, report.group_id);
    }
    publish(ctx, BTreeSet::from([report.group_id]), &[], mark);
    Ok(())
}

pub(crate) fn remember_reward_corpse(ctx: &ReducerContext, guid: u64) {
    use crate::corpse::{corpse_expires_at, corpse_guid_for, game_corpse};
    let memberships = ctx.db.game_party_membership();
    let Some(mut member) = memberships.guid().find(guid) else {
        return;
    };
    member.reward_corpse = ctx
        .db
        .game_corpse()
        .guid()
        .find(corpse_guid_for(guid))
        .filter(|corpse| !corpse.is_bones)
        .map(|corpse| RewardCorpse {
            map: corpse.map_id,
            instance: corpse.instance_id,
            x: corpse.x,
            y: corpse.y,
            expires: corpse_expires_at(corpse.created_at),
        });
    memberships.guid().update(member);
}

fn clear_reward_corpse(ctx: &ReducerContext, guid: u64) {
    let memberships = ctx.db.game_party_membership();
    if let Some(mut member) = memberships
        .guid()
        .find(guid)
        .filter(|m| m.reward_corpse.is_some())
    {
        member.reward_corpse = None;
        memberships.guid().update(member);
    }
}

pub(crate) fn remote_reward_corpse(ctx: &ReducerContext, guid: u64) -> Option<RewardCorpse> {
    let member = crate::native::pvp::remote_kill::report(ctx, guid)?;
    if !member.online || member.stats.is_some_and(|stats| stats.alive()) {
        return None;
    }
    let corpse = ctx
        .db
        .game_party_membership()
        .guid()
        .find(guid)?
        .reward_corpse?;
    (corpse.expires > crate::time::now(ctx).to_micros_since_unix_epoch()).then_some(corpse)
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    directory::require_world(ctx)?;
    if let Message::Package(call) = message {
        return package::apply(ctx, call);
    }
    let actor = message.character().clone();
    if actor.connection == 0 || current(ctx, &actor) != Some(ctx.sender()) {
        return Err("World Session changed".into());
    }
    let guid = actor.guid;
    let class = actor.class;
    store_character(ctx, actor.clone());
    match message {
        Message::Package(_) => unreachable!("a Package command returned above"),
        Message::Reset(call) => {
            super::instance_reset::dispatch(ctx, call.character, call.bindings, call.expires)
        }
        Message::MeetingStone(call) => {
            let mark = event_mark(ctx);
            super::meeting_stone::apply_realm(ctx, guid, call.request)
                .map_err(Rollback::into_reducer_error)?;
            publish(ctx, BTreeSet::new(), &[guid], mark);
            Ok(())
        }
        Message::Chat(call) if !is_realm_chat(call.kind) => Err("not a Realm chat request".into()),
        Message::Chat(call) => crate::realm_chat::apply_chat(
            ctx,
            guid,
            crate::realm_chat::RealmChatRequest {
                kind: call.kind,
                language: call.language,
                channel_name: String::new(),
                target_guid: 0,
                message: call.message,
                speaker: crate::realm_chat::SpeakerFacts {
                    race: actor.race,
                    chat_tag: actor.chat_tag,
                },
            },
        )
        .map_err(|refusal| {
            Rollback::replies(
                super::chat::refusal_packet(guid, call.kind, String::new(), refusal)
                    .into_iter()
                    .collect(),
                "Realm chat refused",
            )
            .into_reducer_error()
        }),
        Message::Command(call) => group_command(ctx, &actor, guid, class, call.opcode, &call.body),
    }
}

fn required_target(ctx: &ReducerContext, guid: u64, action: GroupAction) -> Option<u64> {
    match action {
        GroupAction::Invite(target)
        | GroupAction::SetLeader(target)
        | GroupAction::SetAssistant { target, .. } => Some(target),
        // Existing invitations belong to the group even after the inviter logs out.
        GroupAction::Accept { .. } => ctx
            .db
            .game_group_invite()
            .by_target()
            .filter(guid)
            .find(|invite| invite.group_id == 0)
            .map(|invite| invite.inviter_guid),
        _ => None,
    }
}

fn group_command(
    ctx: &ReducerContext,
    actor: &PartyCharacter,
    guid: u64,
    class: u8,
    opcode: u32,
    body: &[u8],
) -> Result<(), String> {
    let message =
        lyracore_protocol::world::decode(opcode, body).map_err(|error| error.to_string())?;
    // The client reports a dropped whisper by GUID. Resolve the original speaker's
    // current session on the Realm, including after a transfer between Worlds.
    if let ClientOpcodeMessage::CMSG_CHAT_IGNORED(ignored) = &message {
        let _ = crate::realm_chat::apply_chat(
            ctx,
            guid,
            crate::realm_chat::RealmChatRequest {
                kind: chat_kind::IGNORED,
                language: lyracore_shared::chat::language::UNIVERSAL,
                channel_name: String::new(),
                target_guid: ignored.guid.guid(),
                message: actor.name.clone(),
                speaker: crate::realm_chat::SpeakerFacts {
                    race: actor.race,
                    chat_tag: actor.chat_tag,
                },
            },
        );
        return Ok(());
    }
    let request =
        super::party::PartyRequest::of(&message).ok_or("opcode is not a party or raid request")?;
    let Some((action, reply)) =
        super::party::command(ctx, guid, class, request).map_err(Rollback::into_reducer_error)?
    else {
        return Ok(());
    };
    let target = required_target(ctx, guid, action);
    if let Some(target) = target {
        let refusal = if !online(ctx, target) {
            Some(GroupRefusal::TargetOffline)
        } else if ctx
            .db
            .game_party_character()
            .guid()
            .find(target)
            .is_some_and(|target| !lyracore_shared::faction::same_team(actor.race, target.race))
        {
            Some(GroupRefusal::WrongFaction)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            return Err(reply.refused(refusal.into()).into_reducer_error());
        }
    }
    let mut groups = group::action_groups(ctx, guid, action);
    let mark = event_mark(ctx);
    super::party::apply_command(ctx, Plane::RealmShard, guid, action)
        .map_err(|error| reply.refused(error).into_reducer_error())?;
    groups.extend(group::action_groups(ctx, guid, action));
    let mut characters = vec![guid];
    characters.extend(target);
    let conversion = matches!(action, GroupAction::RaidConvert).then_some(guid);
    publish_change(ctx, groups, &characters, mark, conversion);
    Ok(())
}

pub(super) fn answered(
    ctx: &ReducerContext,
    _target: Identity,
    message: Message,
    outcome: super::peer_call::Outcome,
) -> super::peer_call::Answer {
    use super::peer_call::Outcome;
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::party_settled(
        ctx,
        message.character().guid,
        super::peer_call::Call::subject(&message),
        match &outcome {
            Outcome::Accepted => "accepted",
            Outcome::Refused(_) => "refused",
            Outcome::Undelivered(_) => "undelivered",
            Outcome::Abandoned(_) => "abandoned",
        },
    );
    let result = match outcome {
        Outcome::Accepted => Ok(()),
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => Err(reason),
        Outcome::Abandoned(abandonment) => Err(abandonment.reason("not a Peer Shard")),
    };
    let line = match &message {
        Message::Chat(ChatCall { character, .. }) => Some((
            ConnectionId::from_u128(character.connection),
            character.account_id,
            character.revision,
        )),
        _ => None,
    };
    settled(ctx, message, result);
    if let Some((connection, account_id, revision)) = line {
        super::preference_sync::settled(ctx, connection, account_id, revision);
    }
    super::peer_call::Answer::Settled
}

// Accepted sends the Success packet of an Invite. Raid conversion travels with its roster.
// A refused request replays the
// Refusal, or the kind's unavailable notice, to the connection that still holds the Character.
fn settled(ctx: &ReducerContext, message: Message, result: Result<(), String>) {
    if let Message::Package(call) = &message {
        if let Err(error) = result {
            spacetimedb::log::warn!(
                "Package Group request for {} was refused or not run, and is dropped: {error}",
                call.character.guid
            );
        }
        return;
    }
    let actor = message.character();
    let connection = ConnectionId::from_u128(actor.connection);
    if !super::rollback::connection_holds(ctx, connection, actor.guid) {
        return;
    }
    match result {
        Ok(()) => {
            let Message::Command(call) = &message else {
                return;
            };
            // Resolve the reply from the request, even if its named target moved meanwhile.
            let reply = match lyracore_protocol::world::decode(call.opcode, &call.body) {
                Ok(ClientOpcodeMessage::CMSG_GROUP_INVITE(request)) => {
                    super::party::CommandReply::Invite(
                        super::character::player_name(&request.name).unwrap_or(request.name),
                    )
                }
                _ => super::party::CommandReply::Silent,
            };
            if let Some(packet) = reply.packet(PartyResult::Success) {
                if let Err(error) = super::send(ctx, connection, packet, false) {
                    spacetimedb::log::error!("Group reply not sent: {error:?}");
                }
            }
        }
        Err(error) => {
            super::rollback::replay_refusal(ctx, connection, &error, message.unavailable());
        }
    }
}

// Never fails on the stored call: a result reducer that fails loses it.
#[reducer(on_result(game_realm_party_command))]
pub fn realm_party_command_answered(
    ctx: &ReducerContext,
    call: RealmPartyCommand,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    match call.message() {
        Ok(message) => settled(ctx, message, result),
        Err(error) => spacetimedb::log::error!("Group request {} is unreadable: {error}", call.id),
    }
    Ok(())
}

/// The connection and revision of each Realm Chat Line that this World Shard has no answer to yet.
pub(super) fn unsettled_lines(ctx: &ReducerContext) -> Vec<(u128, u64)> {
    super::peer_call::unsettled::<Message>(ctx)
        .into_iter()
        .filter_map(|(_, message)| match message {
            Message::Chat(call) => Some((call.character.connection, call.character.revision)),
            _ => None,
        })
        .collect()
}

/// Party work that removing `shard` would strand: kind 7 calls to it and rows from before them.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    super::peer_call::unsettled::<Message>(ctx)
        .into_iter()
        .filter(|(target, _)| *target == shard)
        .count()
        + ctx
            .db
            .game_realm_party_command()
            .iter()
            .filter(|row| row.database.0 == shard)
            .count()
}

#[table(accessor = game_world_party_update, outbox(remote::idc_world_party_update))]
pub struct WorldPartyUpdate {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub update: Vec<u8>,
}

fn roster(ctx: &ReducerContext, id: u64, guids: &mut BTreeSet<u64>) -> Roster {
    let group = ctx.db.game_group().group_id().find(id);
    let members = group::roster_members(ctx, id)
        .into_iter()
        .map(|member| {
            guids.insert(member.character_guid);
            Member {
                guid: member.character_guid,
                raid_slot: if group::group_of(ctx, member.character_guid)
                    .is_some_and(|primary| primary.id != member.id)
                {
                    member.raid_slot | group::SECONDARY_SLOT
                } else {
                    member.raid_slot
                },
            }
        })
        .collect();
    Roster {
        group_id: id,
        leader: group.as_ref().map_or(0, |g| g.leader_guid),
        loot_method: group.as_ref().map_or(0, |g| g.loot_method),
        loot_threshold: group.as_ref().map_or(0, |g| g.loot_threshold),
        master: group.as_ref().map_or(0, |g| g.master_looter_guid),
        kind: group.as_ref().map_or(0, |g| g.group_type),
        members,
        disband: ctx.db.game_party_disband().group_id().find(id),
        icons: group::target_icons_of(ctx, id)
            .into_iter()
            .map(|icon| Icon {
                icon: icon.icon,
                target: icon.target_guid,
            })
            .collect(),
    }
}

/// A Group event the Realm Shard keeps for its World Shards' Peer Reports until each has accepted it
/// or it expires.
#[table(accessor = game_peer_report_group_event)]
#[derive(Clone)]
pub struct ReportedGroupEvent {
    #[primary_key]
    pub id: u64,
    pub recipient: u64,
    pub connection: u128,
    pub kind: u8,
    pub other: u64,
    pub payload: String,
    pub expires_micros: i64,
    /// The directory revision of the change that raised it. A World Shard that held the
    /// recipient's Group membership at a newer revision before the report arrived drops it.
    pub revision: u64,
}

/// The Group part of a Peer Report: the projected Characters and rosters its keys name.
#[derive(SpacetimeType)]
pub struct GroupReport {
    characters: Vec<PartyCharacter>,
    rosters: Vec<Roster>,
    absent: Vec<u64>,
    events: Vec<ReportedGroupEvent>,
}

impl GroupReport {
    pub(super) fn accounts(&self) -> BTreeSet<u64> {
        self.characters
            .iter()
            .map(|character| character.account_id)
            .collect()
    }
    #[cfg(feature = "package_test_fixture")]
    pub(super) fn event_ids(&self) -> Vec<u64> {
        self.events.iter().map(|event| event.id).collect()
    }

    #[cfg(feature = "package_test_fixture")]
    pub(super) fn recipients(&self) -> impl Iterator<Item = u64> + '_ {
        self.events.iter().map(|event| event.recipient)
    }
}

/// Drops the events of `report` at or before `seen`; returns the newest event it keeps.
pub(super) fn drop_events_through(report: &mut GroupReport, seen: u64) -> Option<u64> {
    report.events.retain(|event| event.id > seen);
    report.events.iter().map(|event| event.id).max()
}

/// The kind, recipient and recipient's Group of stored Group event `id`.
pub(super) fn reported_event(ctx: &ReducerContext, id: u64) -> Option<(u8, u64, u64)> {
    let event = ctx.db.game_peer_report_group_event().id().find(id)?;
    let group = group::group_of(ctx, event.recipient).map_or(0, |member| member.group_id);
    Some((event.kind, event.recipient, group))
}

const EVENT_LIFETIME_MICROS: i64 = 15_000_000;

/// Reports the Groups and Characters a change touched, with the Group events after `mark`.
pub(crate) fn publish(
    ctx: &ReducerContext,
    groups: BTreeSet<u64>,
    extra_characters: &[u64],
    mark: u64,
) {
    publish_change(ctx, groups, extra_characters, mark, None);
}

// Only conversion lists travel as events. Their nonzero other GUID identifies
// the requester, who must receive success before every list, even on a repeat.
fn publish_change(
    ctx: &ReducerContext,
    mut groups: BTreeSet<u64>,
    extra_characters: &[u64],
    mark: u64,
    conversion: Option<u64>,
) {
    let mut guids: BTreeSet<u64> = extra_characters.iter().copied().collect();
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let revision = directory::revision(ctx);
    let events: Vec<_> = ctx
        .db
        .game_group_event()
        .iter()
        .filter(|event| event.id > mark)
        .filter_map(|event| {
            guids.insert(event.recipient_guid);
            if event.other_guid != 0 {
                guids.insert(event.other_guid);
            }
            let other = match event.kind {
                event_kind::LIST => conversion?,
                event_kind::DESTROYED => return None,
                _ => event.other_guid,
            };
            let recipient = ctx
                .db
                .game_party_character()
                .guid()
                .find(event.recipient_guid)?;
            current(ctx, &recipient)?;
            let package_invite = event.kind == event_kind::INVITE && recipient.connection == 0;
            Some(ReportedGroupEvent {
                id: event.id,
                recipient: event.recipient_guid,
                connection: recipient.connection,
                kind: event.kind,
                other,
                payload: if package_invite {
                    ctx.db
                        .game_group_invite()
                        .by_target()
                        .filter(event.recipient_guid)
                        .next()
                        .map_or_else(String::new, |invite| invite.id.to_string())
                } else {
                    event.payload
                },
                expires_micros: now
                    + if package_invite {
                        crate::INVITE_TTL_MICROS
                    } else {
                        EVENT_LIFETIME_MICROS
                    },
                revision,
            })
        })
        .collect();
    groups.extend(
        guids
            .iter()
            .flat_map(|guid| group::memberships(ctx, *guid).map(|member| member.group_id)),
    );
    let keys: Vec<_> = (groups.into_iter().map(ReportKey::Group))
        .chain(guids.into_iter().map(ReportKey::GroupCharacter))
        .collect();
    forget_reported_events(ctx, super::peer_call::report::oldest_accepted_event(ctx));
    if super::realm_report::changed(ctx, &keys) {
        let stored = ctx.db.game_peer_report_group_event();
        for event in events {
            stored.id().delete(event.id);
            stored.insert(event);
        }
    }
}

pub(super) fn group_report(
    ctx: &ReducerContext,
    mut groups: BTreeSet<u64>,
    mut guids: BTreeSet<u64>,
    events: Vec<ReportedGroupEvent>,
) -> GroupReport {
    groups.extend(
        guids
            .iter()
            .flat_map(|guid| group::memberships(ctx, *guid).map(|member| member.group_id)),
    );
    let rosters = groups
        .into_iter()
        .map(|id| roster(ctx, id, &mut guids))
        .collect();
    let absent = guids
        .iter()
        .copied()
        .filter(|guid| group::group_of(ctx, *guid).is_none())
        .collect();
    let characters = guids
        .into_iter()
        .filter_map(|guid| ctx.db.game_party_character().guid().find(guid))
        .map(|character| projected(ctx, character))
        .collect();
    GroupReport {
        characters,
        rosters,
        absent,
        events,
    }
}

/// The unexpired stored Group events after `accepted`, oldest first.
pub(super) fn reported_events_after(
    ctx: &ReducerContext,
    accepted: u64,
) -> Vec<ReportedGroupEvent> {
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let mut events: Vec<_> = ctx
        .db
        .game_peer_report_group_event()
        .iter()
        .filter(|event| event.id > accepted && event.expires_micros > now)
        .collect();
    events.sort_by_key(|event| event.id);
    events
}

pub(super) fn stored_event_mark(ctx: &ReducerContext) -> u64 {
    ctx.db
        .game_peer_report_group_event()
        .iter()
        .map(|event| event.id)
        .max()
        .unwrap_or(0)
}

/// Drops expired Group events and those every waiting World Shard accepted; with no World Shard
/// waiting (`None`), all of them.
pub(super) fn forget_reported_events(ctx: &ReducerContext, oldest_accepted: Option<u64>) {
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let stored = ctx.db.game_peer_report_group_event();
    let done: Vec<_> = stored
        .iter()
        .filter(|event| {
            event.expires_micros <= now
                || oldest_accepted.is_none_or(|accepted| event.id <= accepted)
        })
        .map(|event| event.id)
        .collect();
    for id in done {
        stored.id().delete(id);
    }
}

#[reducer]
pub fn idc_world_party_update(ctx: &ReducerContext, update: Vec<u8>) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    apply_snapshot(ctx, &update)
}

pub(super) fn apply_snapshot(ctx: &ReducerContext, update: &[u8]) -> Result<(), String> {
    let update: Update = super::peer_call::decode(update)?;
    let expires_micros = update.events_expire_micros;
    let events = update
        .events
        .into_iter()
        .map(|event| ReportedGroupEvent {
            id: 0,
            recipient: event.recipient,
            connection: event.connection,
            kind: event.kind,
            other: event.other,
            payload: event.payload,
            expires_micros,
            revision: update.revision,
        })
        .collect();
    let report = GroupReport {
        characters: update.characters,
        rosters: update.rosters,
        absent: update.absent,
        events,
    };
    apply_group(ctx, update.revision, report)
}

pub(super) fn apply_group(
    ctx: &ReducerContext,
    revision: u64,
    update: GroupReport,
) -> Result<(), String> {
    let mut affected: BTreeSet<_> = update.absent.iter().copied().collect();
    let mut groups = BTreeSet::new();
    for roster in &update.rosters {
        affected.extend(roster.members.iter().map(|member| member.guid));
        groups.insert(roster.group_id);
    }
    for character in &update.characters {
        if let Some(member) = group::group_of(ctx, character.guid) {
            groups.insert(member.group_id);
        }
    }
    for id in groups {
        affected.extend(
            group::members_of(ctx, id)
                .into_iter()
                .map(|member| member.character_guid),
        );
    }
    let _recipients = super::hold_recipients();
    let mut previous_roster = super::party::roster_states(ctx);
    let before: BTreeMap<_, _> = affected
        .into_iter()
        .filter(|guid| super::recipient(ctx, *guid).is_some())
        .map(|guid| (guid, previous_roster(guid)))
        .collect();
    let memberships_before: BTreeMap<_, _> = (update.events.iter())
        .filter_map(|event| {
            let membership = ctx
                .db
                .game_party_membership()
                .guid()
                .find(event.recipient)?;
            Some((event.recipient, membership.revision))
        })
        .collect();
    directory::observe_revision(ctx, revision);
    for character in update.characters {
        store_character(ctx, character);
    }
    for guid in update.absent {
        let memberships = ctx.db.game_party_membership();
        let previous = memberships.guid().find(guid);
        if previous.as_ref().is_none_or(|old| old.revision <= revision) {
            let reward_corpse = previous.and_then(|old| old.reward_corpse);
            memberships.guid().delete(guid);
            memberships.insert(PartyMembership {
                guid,
                reward_corpse,
                group_id: 0,
                raid_slot: 0,
                revision,
            });
            ctx.db.game_group_join_reset().character_guid().delete(guid);
            restore(ctx, guid);
            crate::instance::reconcile_instance_removal(ctx, guid);
        }
    }
    for roster in update.rosters {
        project(ctx, roster, revision);
    }
    let mut refreshed = BTreeSet::new();
    for event in update.events {
        if event.connection == 0 && event.kind == event_kind::INVITE {
            if let Ok(id) = event.payload.parse() {
                if let Err(error) = package::submit(
                    ctx,
                    event.recipient,
                    package::Action::Answer(package::Invitation {
                        id,
                        inviter: event.other,
                    }),
                ) {
                    spacetimedb::log::warn!(
                        "Package party answer to invite {id} for {} failed: {error}",
                        event.recipient
                    );
                }
            }
            continue;
        }
        if event.kind == event_kind::DESTROYED
            || (event.kind == event_kind::LIST && event.other == 0)
            || ctx.timestamp.to_micros_since_unix_epoch() >= event.expires_micros
        {
            continue;
        }

        // Reports can coalesce formation and disband. Never replay a solo list
        // after its party disappeared or when no final roster will follow it.
        if event.kind == event_kind::INITIAL_ROSTER
            && (!before.get(&event.recipient).is_some_and(Option::is_none)
                || group::group_of(ctx, event.recipient).is_none())
        {
            continue;
        }
        if memberships_before
            .get(&event.recipient)
            .is_some_and(|membership| *membership > event.revision)
        {
            continue;
        }
        #[cfg(feature = "package_test_fixture")]
        super::peer_call::fixture::event_played(ctx, event.id);
        if super::rollback::connection_holds(
            ctx,
            ConnectionId::from_u128(event.connection),
            event.recipient,
        ) {
            if event.kind == event_kind::LIST {
                if let Some(packet) = conversion_reply(event.recipient, event.other) {
                    super::send(
                        ctx,
                        ConnectionId::from_u128(event.connection),
                        packet,
                        false,
                    )?;
                }
                // Reports can combine a conversion with later changes. Never
                // restore a disbanded roster from the earlier event payload.
                if group::group_of(ctx, event.recipient).is_some() {
                    super::party::roster(ctx, event.recipient, false);
                    refreshed.insert(event.recipient);
                }
                continue;
            }
            super::party::group_event(
                ctx,
                event.recipient,
                event.kind,
                event.other,
                &event.payload,
            );
        }
    }
    let mut current_roster = super::party::roster_states(ctx);
    let mut comparisons = BTreeMap::new();
    let mut refresh = None;
    let mut health = |guid| refresh.get_or_insert_with(|| super::health::group_refresh(ctx))(guid);
    for (guid, previous) in before {
        let current = current_roster(guid);
        match (&previous, &current) {
            (None, None) => continue,
            (Some((from, old)), Some((to, new))) => {
                let (changed, same_members) = *comparisons
                    .entry((*from, *to))
                    .or_insert_with(|| (old != new, old.same_members(new)));
                if !changed {
                    continue;
                }
                if !same_members {
                    health(guid);
                } else if old.leads(guid) != new.leads(guid) {
                    super::visibility::refresh_player_flags(ctx, guid);
                }
            }
            _ => health(guid),
        }
        if let Some((group, state)) = current {
            if !refreshed.contains(&guid) {
                state.refresh(ctx, group, guid, false);
            }
        } else {
            super::party::group_event(ctx, guid, event_kind::DESTROYED, 0, "");
        }
    }
    Ok(())
}

fn conversion_reply(recipient: u64, leader: u64) -> Option<ServerOpcodeMessage> {
    if recipient != leader {
        return None;
    }
    super::party::CommandReply::Convert.packet(PartyResult::Success)
}

fn project(ctx: &ReducerContext, roster: Roster, revision: u64) {
    let projections = ctx.db.game_party_projection();
    if projections
        .group_id()
        .find(roster.group_id)
        .is_some_and(|old| old.revision > revision)
    {
        return;
    }
    let memberships = ctx.db.game_party_membership();
    // A second LFG slot is part of this roster, but must never replace the
    // active party in the Character projection, even on out-of-order reports.
    let slots = ctx.db.game_group_member();
    for old in slots
        .by_group()
        .filter(roster.group_id)
        .filter(|row| row.raid_slot & group::SECONDARY_SLOT != 0)
        .collect::<Vec<_>>()
    {
        slots.id().delete(old.id);
    }
    for member in roster
        .members
        .iter()
        .filter(|m| m.raid_slot & group::SECONDARY_SLOT != 0)
    {
        slots.insert(GroupMember {
            id: 0,
            character_guid: member.guid,
            group_id: roster.group_id,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            raid_slot: member.raid_slot,
        });
    }
    let mut affected: BTreeSet<_> = memberships
        .by_group()
        .filter(roster.group_id)
        .map(|member| member.guid)
        .collect();
    // Restore new rows in the Realm Shard's join order, then clear former members.
    for member in &roster.members {
        affected.remove(&member.guid);
    }
    if roster.leader != 0 {
        let groups = ctx.db.game_group();
        let previous = groups.group_id().find(roster.group_id);
        let rr_cursor = previous.as_ref().map_or(0, |group| group.rr_cursor);
        groups.group_id().delete(roster.group_id);
        groups.insert(Group {
            group_id: roster.group_id,
            leader_guid: roster.leader,
            loot_method: roster.loot_method,
            loot_threshold: roster.loot_threshold,
            master_looter_guid: roster.master,
            rr_cursor,
            group_type: roster.kind,
        });
        crate::instance::hand_runs_to_leader(
            ctx,
            roster.group_id,
            previous.map(|group| group.leader_guid),
        );
    } else {
        let survivor = roster.disband.as_ref().and_then(|disband| disband.survivor);
        if let Some(disband) = roster.disband {
            crate::loot::force_resolve_rolls_for_disband(
                ctx,
                &disband.members,
                disband.survivor,
                Some(roster.group_id),
            );
        }
        ctx.db.game_group().group_id().delete(roster.group_id);
        crate::raid_lockout::forget_group(ctx, roster.group_id);
        if let Some(survivor) = survivor {
            crate::instance::hand_run_to_survivor(ctx, roster.group_id, survivor);
        }
    }
    let icons = ctx.db.game_group_target_icon();
    for icon in icons.by_group().filter(roster.group_id).collect::<Vec<_>>() {
        icons.id().delete(icon.id);
    }
    for icon in roster.icons {
        group::write_target_icon(
            ctx,
            roster.group_id,
            TargetIcon {
                icon: icon.icon,
                target_guid: icon.target,
            },
        );
    }
    for guid in roster
        .members
        .iter()
        .filter(|m| m.raid_slot & group::SECONDARY_SLOT == 0)
        .map(|member| member.guid)
        .chain(affected)
    {
        let previous = memberships.guid().find(guid);
        if previous.as_ref().is_some_and(|old| old.revision > revision) {
            continue;
        }
        let member = roster.members.iter().find(|member| member.guid == guid);
        let joined = member.is_some()
            && previous
                .as_ref()
                .is_none_or(|old| old.group_id != roster.group_id);
        let reward_corpse = previous.and_then(|old| old.reward_corpse);
        memberships.guid().delete(guid);
        memberships.insert(PartyMembership {
            guid,
            reward_corpse,
            group_id: member.map_or(0, |_| roster.group_id),
            raid_slot: member.map_or(0, |member| member.raid_slot),
            revision,
        });
        restore(ctx, guid);
        package::membership_changed(ctx, guid);
        if member.is_none() {
            ctx.db.game_group_join_reset().character_guid().delete(guid);
        } else if joined
            && crate::instance::unbind_joining_member(ctx, guid) == JoinReset::AwaitsArrival
        {
            store_join_reset(
                ctx,
                GroupJoinReset {
                    character_guid: guid,
                    revision,
                },
            );
        }
        if member.is_none() && roster.leader != 0 {
            crate::instance::left_group_in_instance(ctx, guid);
        } else if joined || member.is_none() {
            crate::instance::reconcile_instance_removal(ctx, guid);
        } else {
            crate::instance::recheck_instance_removal(ctx, guid);
        }
    }
    projections.group_id().delete(roster.group_id);
    projections.insert(PartyProjection {
        group_id: roster.group_id,
        revision,
    });
}

pub(crate) fn restore(ctx: &ReducerContext, guid: u64) {
    let Some(membership) = ctx.db.game_party_membership().guid().find(guid) else {
        return;
    };
    let members = ctx.db.game_group_member();
    let previous: Vec<_> = members
        .by_character()
        .filter(guid)
        .filter(|m| m.raid_slot & group::SECONDARY_SLOT == 0)
        .collect();
    if previous.len() == 1
        && previous[0].group_id == membership.group_id
        && membership.group_id != 0
    {
        let mut member = previous.into_iter().next().expect("one member checked");
        member.raid_slot = membership.raid_slot;
        members.id().update(member);
        return;
    }
    for member in previous {
        if member.group_id != membership.group_id {
            crate::loot::tag::revoke_group_member(ctx, member.group_id, guid);
            crate::quest::share::forget_quest_shares(ctx, guid);
        }
        members.id().delete(member.id);
    }
    if membership.group_id != 0
        && ctx
            .db
            .game_group()
            .group_id()
            .find(membership.group_id)
            .is_some()
    {
        members.insert(GroupMember {
            id: 0,
            group_id: membership.group_id,
            character_guid: guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            raid_slot: membership.raid_slot,
        });
    }
}

pub(super) fn deleted(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::meeting_stone::remove_solo_seeker(ctx, guid);
    let mark = event_mark(ctx);
    let action = GroupAction::Leave {
        cause: lyracore_shared::group::leave_cause::CHARACTER_DELETED,
    };
    let groups = group::action_groups(ctx, guid, action);
    if group::group_of(ctx, guid).is_some() {
        group::apply_action(ctx, Plane::RealmShard, guid, action)
            .map_err(|error| error.to_string())?;
    }
    if let Some(mut character) = ctx.db.game_party_character().guid().find(guid) {
        character.online = false;
        character.stats = None;
        character.revision = directory::revision(ctx);
        store_character(ctx, character);
    }
    publish(ctx, groups, &[guid], mark);
    ctx.db.game_party_character().guid().delete(guid);
    Ok(())
}

/// A Group snapshot from before Peer Reports that says `guid` belongs to no Group at `revision`.
#[cfg(feature = "package_test_fixture")]
pub(super) fn absence_before_reports(guid: u64, revision: u64) -> Vec<u8> {
    encode(&Update {
        revision,
        characters: Vec::new(),
        rosters: Vec::new(),
        events: Vec::new(),
        absent: vec![guid],
        events_expire_micros: 0,
    })
}

/// Drops a deleted Character's Group copy on a World Shard; the Realm Shard reports no copy of it.
pub(super) fn forget_deleted(ctx: &ReducerContext, guid: u64) {
    clear_reward_corpse(ctx, guid);
    ctx.db.game_party_character().guid().delete(guid);
}

pub(super) fn is_realm_chat(kind: u8) -> bool {
    matches!(
        kind,
        chat_kind::PARTY
            | chat_kind::RAID
            | chat_kind::RAID_LEADER
            | chat_kind::RAID_WARNING
            | chat_kind::GUILD
            | chat_kind::OFFICER
    )
}

// The Realm has already assigned the connection before the World can report
// presence. Address that session so fan_out can park the line until adoption.
fn chat_recipient(
    entry: directory::CharacterDirectory,
    away: super::realm_shard::NativeAway,
) -> Option<super::realm_communication::Participant> {
    (entry.account_id == away.account_id
        && entry.guid == away.character_guid
        && away.world == Some(entry.world))
    .then_some(super::realm_communication::Participant {
        account_id: entry.account_id,
        connection: away.connection_id.to_u128(),
        guid: entry.guid,
    })
}

pub(crate) fn relay_chat(ctx: &ReducerContext, line: &crate::realm_chat::RealmChatLine) {
    if world_shard(ctx).is_none() || !(is_realm_chat(line.kind) || line.kind == chat_kind::IGNORED)
    {
        return;
    }
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::realm_chat_line(ctx, line);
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
    let Ok(packet) =
        lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(message)))
    else {
        return;
    };
    let recipients = line
        .recipients
        .iter()
        .filter_map(|&guid| {
            let entry = ctx.db.game_character_directory().guid().find(guid)?;
            let away = ctx
                .db
                .game_native_away()
                .account_id()
                .find(entry.account_id)?;
            chat_recipient(entry, away)
        })
        .collect();
    super::realm_communication::fan_out(
        ctx,
        recipients,
        vec![(packet.opcode, packet.body)],
        line.ignorable.then_some(line.speaker_guid),
        true,
    );
}

pub(super) fn snapshot(ctx: &ReducerContext, guid: u64) -> Vec<u8> {
    let mut guids = BTreeSet::from([guid]);
    let rosters = group::group_of(ctx, guid)
        .map(|member| roster(ctx, member.group_id, &mut guids))
        .into_iter()
        .collect();
    encode(&Update {
        revision: directory::revision(ctx),
        events_expire_micros: 0,
        rosters,
        characters: guids
            .into_iter()
            .filter_map(|guid| ctx.db.game_party_character().guid().find(guid))
            .map(|character| projected(ctx, character))
            .collect(),
        events: Vec::new(),
        absent: if group::group_of(ctx, guid).is_none() {
            vec![guid]
        } else {
            Vec::new()
        },
    })
}

#[table(accessor = game_party_disband)]
pub struct PartyDisband {
    #[primary_key]
    pub group_id: u64,
    pub members: Vec<u64>,
    pub survivor: Option<u64>,
}

pub(crate) fn disbanded(
    ctx: &ReducerContext,
    group_id: u64,
    members: &[u64],
    survivor: Option<u64>,
) {
    if world_shard(ctx).is_some() {
        super::instance_allocation::forget(ctx, group_id, true);
        ctx.db.game_party_disband().group_id().delete(group_id);
        ctx.db.game_party_disband().insert(PartyDisband {
            group_id,
            members: members.to_vec(),
            survivor,
        });
    }
}

#[table(accessor = game_party_projection_retry, scheduled(retry_party_projection))]
pub struct PartyProjectionRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: WorldPartyUpdate,
}

crate::outside_table_catalog!(
    game_peer_report_group_event,
    game_party_character,
    game_party_membership,
    game_party_projection,
    game_group_join_reset,
    game_party_presence,
    game_realm_party_command,
    game_world_party_update,
    game_party_disband,
    game_party_projection_retry
);
crate::virtual_clock_exempt!(game_party_projection_retry);

#[reducer(on_result(game_world_party_update))]
pub fn world_party_update_answered(
    ctx: &ReducerContext,
    call: WorldPartyUpdate,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    world_party_update_result(ctx, call, result);
    Ok(())
}

fn world_party_update_result(
    ctx: &ReducerContext,
    call: WorldPartyUpdate,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        spacetimedb::log::warn!("Group projection to {} waits: {error}", call.database.0);
        ctx.db
            .game_party_projection_retry()
            .insert(PartyProjectionRetry {
                id: 0,
                scheduled_at: (ctx.timestamp + TimeDuration::from_micros(1_000_000)).into(),
                call,
            });
    }
}

#[reducer]
pub fn retry_party_projection(ctx: &ReducerContext, retry: PartyProjectionRetry) {
    if crate::time::scheduler_authorized(ctx) && crate::peer::is_peer(ctx, retry.call.database.0) {
        let row = WorldPartyUpdate {
            id: 0,
            ..retry.call
        };
        // A Peer Report carries the current Groups, so dropping this older snapshot loses nothing.
        if let Err(too_large) = crate::peer::queue(ctx.db.game_world_party_update(), row) {
            spacetimedb::log::error!("Group snapshot not resent: {too_large}");
        }
    }
}

pub(crate) fn has_world_session_in_realm(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_character_directory()
        .guid()
        .find(guid)
        .and_then(|entry| {
            ctx.db
                .game_native_away()
                .account_id()
                .find(entry.account_id)
        })
        .is_some_and(|away| away.character_guid == guid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_conversion_report_replies_only_to_the_leader_with_empty_invite_success() {
        for _ in 0..2 {
            let reply = conversion_reply(7, 7).unwrap();
            let packet = lyracore_protocol::world::encode(&reply).unwrap();
            assert_eq!(packet.opcode, 0x007f);
            assert_eq!(packet.body, vec![0; 9]);
            assert!(conversion_reply(8, 7).is_none());
        }
    }

    fn shard(byte: u8) -> Identity {
        Identity::from_byte_array([byte; 32])
    }

    fn report(online: bool, world: Identity, connection: u128) -> PartyCharacter {
        PartyCharacter {
            guid: 7,
            account_id: 3,
            connection,
            world,
            name: "Mover".into(),
            race: 1,
            class: 1,
            chat_tag: 0,
            identity: shard(9),
            online,
            stats: None,
            revision: 100,
        }
    }

    fn moved_to(world: Identity) -> CharacterDirectoryVersion {
        CharacterDirectoryVersion {
            guid: 7,
            revision: 150,
            world,
        }
    }

    #[test]
    fn chat_during_login_targets_the_assigned_connection_before_presence_arrives() {
        let entry = || directory::CharacterDirectory {
            guid: 7,
            account_id: 3,
            world: shard(1),
        };
        let away = |guid, connection| super::super::realm_shard::NativeAway {
            account_id: 3,
            connection_id: ConnectionId::from_u128(connection),
            world: Some(shard(1)),
            character_guid: guid,
            arrival: 2,
        };
        for connection in [42, 43] {
            let recipient = chat_recipient(entry(), away(7, connection)).unwrap();
            assert_eq!((recipient.guid, recipient.connection), (7, connection));
        }
        assert!(chat_recipient(entry(), away(8, 43)).is_none());
    }

    #[test]
    fn a_new_world_on_the_same_connection_does_not_reannounce_the_roster_or_friend() {
        use super::super::social::friend_presence_changed;
        let old = report(true, shard(1), 42);
        let moved = report(true, shard(2), 42);
        assert!(!presence_changed(Some(&old), &moved));
        assert!(!friend_presence_changed(Some(&old), &moved));
        let logout = report(false, shard(2), 42);
        assert!(presence_changed(Some(&moved), &logout));
        assert!(friend_presence_changed(Some(&moved), &logout));
        assert!(presence_changed(Some(&old), &report(true, shard(2), 43)));
        assert!(presence_changed(None, &moved));
    }

    #[test]
    fn a_transfer_preserves_pending_invites_but_logout_or_relogin_cancels_them() {
        let old = report(true, shard(1), 42);
        assert!(!session_ended(Some(&old), &report(true, shard(2), 42)));
        assert!(session_ended(Some(&old), &report(false, shard(1), 42)));
        assert!(session_ended(Some(&old), &report(true, shard(1), 43)));
    }

    #[test]
    fn a_member_reported_offline_by_the_shard_it_left_counts_online() {
        assert!(counts_online(false, shard(1), Some(shard(2))));
    }

    #[test]
    fn a_member_reported_online_by_the_shard_it_left_counts_online() {
        assert!(counts_online(true, shard(1), Some(shard(2))));
    }

    #[test]
    fn a_member_reported_offline_by_the_shard_that_holds_it_counts_offline() {
        assert!(!counts_online(false, shard(1), Some(shard(1))));
    }

    #[test]
    fn a_member_without_a_world_session_counts_offline_even_when_reported_online() {
        assert!(!counts_online(true, shard(1), None));
    }

    #[test]
    fn world_shards_see_a_moved_character_online_at_the_move_revision() {
        let copy = world_copy(
            report(false, shard(1), 5),
            Some(&moved_to(shard(2))),
            ReportedSession::Held,
        );
        assert!(copy.online);
        assert_eq!(copy.revision, 150);
    }

    #[test]
    fn world_shards_see_a_moved_character_offline_after_its_world_session_ends() {
        let copy = world_copy(
            report(true, shard(1), 5),
            Some(&moved_to(shard(2))),
            ReportedSession::Ended,
        );
        assert!(!copy.online);
        assert_eq!(copy.revision, 151);
    }

    #[test]
    fn world_shards_wait_for_the_report_of_a_newer_world_session() {
        let copy = world_copy(
            report(false, shard(1), 5),
            Some(&moved_to(shard(2))),
            ReportedSession::Newer,
        );
        assert!(!copy.online);
        assert_eq!(copy.revision, 100);
    }

    #[test]
    fn world_shards_see_the_report_of_the_shard_that_holds_the_character() {
        let copy = world_copy(
            report(false, shard(2), 5),
            Some(&moved_to(shard(2))),
            ReportedSession::Held,
        );
        assert!(!copy.online);
        assert_eq!(copy.revision, 100);
    }

    #[test]
    fn world_shards_see_a_package_character_as_reported() {
        let copy = world_copy(
            report(false, shard(1), 0),
            Some(&moved_to(shard(2))),
            ReportedSession::Ended,
        );
        assert!(!copy.online);
        assert_eq!(copy.revision, 100);
    }
}

/// Sends kind 7 calls for fixture Characters without World Sessions: a fixture Character's World
/// Session is its guid, which `debug_seat_on_world` gives it on the Realm Shard.
#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture_parts {
    use super::*;

    fn character(ctx: &ReducerContext, guid: u64) -> Result<PartyCharacter, String> {
        let stored = crate::helpers::character_by_guid(ctx, guid).ok_or("no fixture Character")?;
        Ok(PartyCharacter {
            guid,
            account_id: stored.account_id,
            connection: u128::from(guid),
            world: ctx.database_identity(),
            name: stored.name,
            race: stored.race,
            class: stored.class,
            chat_tag: 0,
            identity: crate::tables::RETIRED_OWNER_IDENTITY,
            online: true,
            stats: None,
            revision: directory::revision(ctx),
        })
    }

    fn call(ctx: &ReducerContext, message: Message) -> Result<(), String> {
        let realm = realm_shard(ctx).ok_or("not a World Shard")?;
        super::super::peer_call::try_send(ctx, realm, &message)?;
        Ok(())
    }

    pub(in crate::native) fn command(
        ctx: &ReducerContext,
        guid: u64,
        opcode: u32,
        body: Vec<u8>,
    ) -> Result<(), String> {
        let character = character(ctx, guid)?;
        call(
            ctx,
            Message::Command(CommandCall {
                character,
                opcode,
                body,
            }),
        )
    }

    pub(in crate::native) fn chat(
        ctx: &ReducerContext,
        guid: u64,
        kind: u8,
        language: u32,
        message: String,
    ) -> Result<(), String> {
        let character = character(ctx, guid)?;
        match crate::realm_chat::line_text(kind, character.race, language, &message) {
            Ok((message, language)) => call(
                ctx,
                Message::Chat(ChatCall {
                    character,
                    kind,
                    language,
                    message,
                }),
            ),
            Err(refusal) => {
                super::super::peer_call::fixture::party_settled(
                    ctx,
                    guid,
                    format!("Realm chat line ({kind}) of Character {guid}"),
                    refusal.as_tag(),
                );
                Ok(())
            }
        }
    }

    pub(in crate::native) fn stone(
        ctx: &ReducerContext,
        guid: u64,
        request: u8,
        area: u32,
    ) -> Result<(), String> {
        let request = match request {
            0 => StoneRequest::Join(area),
            1 => StoneRequest::Leave,
            _ => StoneRequest::Info,
        };
        let character = character(ctx, guid)?;
        call(ctx, Message::MeetingStone(StoneCall { character, request }))
    }

    pub(in crate::native) fn package_invite(
        ctx: &ReducerContext,
        guid: u64,
        target: u64,
    ) -> Result<(), String> {
        let character = character(ctx, guid)?;
        call(
            ctx,
            Message::Package(package::PackageCall {
                character,
                authority: super::super::package_actor::PackagePartyAuthority {
                    guid,
                    world: ctx.database_identity(),
                    revision: 1,
                    active: true,
                },
                action: package::Action::Invite(target),
            }),
        )
    }

    pub(in crate::native) fn before_calls(
        ctx: &ReducerContext,
        guid: u64,
        opcode: u32,
        body: Vec<u8>,
    ) -> Result<(), String> {
        let realm = realm_shard(ctx).ok_or("not a World Shard")?;
        crate::peer::queue(
            ctx.db.game_realm_party_command(),
            RealmPartyCommand {
                id: 0,
                database: remote::Identity(realm),
                character: encode(&character(ctx, guid)?),
                opcode,
                body,
            },
        )?;
        Ok(())
    }
}
