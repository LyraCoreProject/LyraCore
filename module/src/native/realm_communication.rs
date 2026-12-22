use std::collections::BTreeMap;

use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, SMSG_CHAT_PLAYER_NOT_FOUND, SMSG_NOTIFICATION,
    },
    world::Packet,
};
use lyracore_shared::chat::chat_kind;
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType,
    Table, TimeDuration,
};

use super::handoff::game_native_handoff;
use super::peer_call::{self, Answer, Outcome};
use super::realm_shard::game_native_away;
use super::{
    directory, game_native_player, game_native_world_connection, who::WhoFilter, NativeActive,
    NativeWorldState, Rollback,
};
use crate::{
    away::game_character_away,
    peer::{realm_shard, require_sender},
    realm_chat::{SpeakerFacts, WhisperRequest, WhisperTargetFacts},
    remote_bindings::peer as remote,
};

const REQUEST_LIFETIME_MICROS: i64 = 15_000_000;
const DELIVERY_RETRY_MICROS: i64 = 250_000;

#[derive(SpacetimeType, Clone, PartialEq, Eq)]
pub struct Participant {
    pub(super) account_id: u64,
    pub(super) connection: u128,
    pub(super) guid: u64,
}

#[derive(SpacetimeType, Clone)]
pub struct Whisper {
    pub speaker: SpeakerFacts,
    pub language: u32,
    pub message: String,
    pub target_name: String,
}

#[derive(SpacetimeType, Clone)]
pub struct Who {
    team: u32,
    min_level: u8,
    max_level: u8,
    name: String,
    guild: String,
    races: u32,
    classes: u32,
    zones: Vec<u32>,
    search: Vec<String>,
}

impl Who {
    fn filter(&self) -> WhoFilter<'_> {
        WhoFilter {
            requester_team: self.team,
            min_level: self.min_level,
            max_level: self.max_level,
            name: &self.name,
            guild_name: &self.guild,
            race_mask: self.races,
            class_mask: self.classes,
            zones: &self.zones,
            search_strings: &self.search,
        }
    }
}

#[derive(SpacetimeType, Clone)]
pub enum Command {
    Who(Who),
    Whisper(Whisper),
}

#[derive(SpacetimeType, Clone)]
pub struct Request {
    actor: Participant,
    command: Command,
}

#[derive(SpacetimeType, Clone)]
pub struct OnlineCharacter {
    participant: Participant,
    name: String,
    guild: String,
    race: u8,
    class: u8,
    level: u8,
    zone: u32,
    /// Legacy field name is pinned. Reports .wr for a non-friend, never client ignore.
    ignores_speaker: bool,
    away_kind: u8,
    away_message: String,
}

fn encode<T: spacetimedb::Serialize>(value: &T) -> Vec<u8> {
    bsatn::to_vec(value).expect("Realm communication data encodes")
}

fn local_participant(ctx: &ReducerContext, connection: ConnectionId) -> Option<Participant> {
    ctx.db
        .game_native_player()
        .connection_id()
        .find(connection)
        .map(|player| Participant {
            account_id: player.account_id,
            connection: connection.to_u128(),
            guid: player.character_guid,
        })
}

fn current_world(ctx: &ReducerContext, participant: &Participant) -> Option<Identity> {
    directory::current_world(
        ctx,
        participant.account_id,
        participant.guid,
        participant.connection,
    )
}

pub(super) fn who(
    ctx: &ReducerContext,
    connection: ConnectionId,
    filter: &WhoFilter<'_>,
) -> Result<bool, Rollback> {
    submit(ctx, connection, |actor| {
        Message::Request(Request {
            actor,
            command: Command::Who(Who {
                team: filter.requester_team,
                min_level: filter.min_level,
                max_level: filter.max_level,
                name: filter.name.to_string(),
                guild: filter.guild_name.to_string(),
                races: filter.race_mask,
                classes: filter.class_mask,
                zones: filter.zones.to_vec(),
                search: filter.search_strings.to_vec(),
            }),
        })
    })
}

pub(super) fn whisper(
    ctx: &ReducerContext,
    connection: ConnectionId,
    request: Whisper,
    mute: Option<i64>,
) -> Result<bool, Rollback> {
    submit(ctx, connection, |actor| {
        whisper_message(actor, request, mute)
    })
}

pub(super) fn staff_whispers(
    ctx: &ReducerContext,
    connection: ConnectionId,
    change: Option<bool>,
) -> Result<bool, Rollback> {
    submit(ctx, connection, |actor| {
        Message::StaffWhispers(StaffWhispers { actor, change })
    })
}

fn whisper_message(actor: Participant, request: Whisper, mute: Option<i64>) -> Message {
    match mute {
        Some(seconds) => Message::MutedWhisper(MutedWhisper {
            actor,
            request,
            seconds,
        }),
        None => Message::Request(Request {
            actor,
            command: Command::Whisper(request),
        }),
    }
}

fn submit(
    ctx: &ReducerContext,
    connection: ConnectionId,
    message: impl FnOnce(Participant) -> Message,
) -> Result<bool, Rollback> {
    let Some(realm) = realm_shard(ctx) else {
        return Ok(false);
    };
    let actor = local_participant(ctx, connection).ok_or("Character is not in the world")?;
    peer_call::try_send(ctx, realm, &message(actor)).map_err(String::from)?;
    Ok(true)
}

/// Peer Call kind 9. No message is resent: a failed request tells its World Session at once, and a
/// failed query part or hand-back is lost.
#[derive(SpacetimeType)]
pub enum Message {
    /// A Who or a whisper from a World Session, from its World Shard to the Realm Shard.
    Request(Request),
    /// The Realm Shard asks one World Shard for its part of a Who or a whisper.
    Query(WorldQueryCall),
    /// One World Shard's part, back to the Realm Shard.
    Answer(WorldAnswerCall),
    /// A Fan-out line its World Shard could not send to one recipient in transit, by the Fan-out's
    /// row id; the Realm Shard sends its own copy on.
    HandBack(HandBackCall),
    // Appended so queued kind 9 requests and queries retain their wire layout.
    MutedWhisper(MutedWhisper),
    StaffWhispers(StaffWhispers),
    // The source delivers locally. The Realm forwards to every other World.
    RedemptionRequest,
    RedemptionLine,
    Population(PopulationCount),
}

#[derive(SpacetimeType)]
pub struct PopulationCount {
    pub revision: u64,
    pub active: u32,
}

#[derive(SpacetimeType)]
pub struct StaffWhispers {
    pub(super) actor: Participant,
    pub(super) change: Option<bool>,
}

#[derive(SpacetimeType)]
pub struct MutedWhisper {
    actor: Participant,
    request: Whisper,
    seconds: i64,
}

#[derive(SpacetimeType)]
pub struct HandBackCall {
    pub fan_out_id: u64,
    pub recipient: Participant,
}

#[derive(SpacetimeType)]
pub struct WorldQueryCall {
    pub query_id: u64,
    pub request: Request,
}

#[derive(SpacetimeType)]
pub struct WorldAnswerCall {
    pub query_id: u64,
    /// At most one Who reply's worth of matches.
    pub characters: Vec<OnlineCharacter>,
    /// Every match on the World Shard, listed or not.
    pub matched: u32,
}

#[derive(SpacetimeType)]
pub(super) struct WhoQuery {
    pub(super) call: WorldQueryCall,
    security: u8,
    locale: u8,
}

impl peer_call::Call for WhoQuery {
    const KIND: peer_call::CallKind = peer_call::CallKind::WhoQuery;
    fn subject(&self) -> String {
        format!("Who query {}", self.call.query_id)
    }
}

pub(super) fn answer_who(ctx: &ReducerContext, query: WhoQuery) -> Result<(), String> {
    if !matches!(&query.call.request.command, Command::Who(_)) {
        return Err("expected a Who query".into());
    }
    answer_query_for(
        ctx,
        query.call.query_id,
        query.call.request,
        Some((query.security, query.locale)),
    )
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Communication;

    fn subject(&self) -> String {
        match self {
            Self::Population(_) => "Realm population".into(),
            Self::RedemptionRequest | Self::RedemptionLine => "Eranikus redemption".into(),
            Self::Request(request) => format!("request of Character {}", request.actor.guid),
            Self::StaffWhispers(call) => {
                format!("whisper preference of Character {}", call.actor.guid)
            }
            Self::MutedWhisper(call) => format!("muted whisper of Character {}", call.actor.guid),
            Self::Query(call) => format!("query {}", call.query_id),
            Self::Answer(call) => format!("answer to query {}", call.query_id),
            Self::HandBack(call) => {
                format!("line handed back for Character {}", call.recipient.guid)
            }
        }
    }
}

/// The outbox of requests from before Peer Calls. Nothing writes it; its receiver and result
/// reducer stay until its rows drain (ADR 0010 decision 6), as for `game_world_query` and
/// `game_world_query_answer`.
#[table(accessor = game_realm_communication_request, outbox(remote::idc_realm_communication))]
pub struct RealmCommunicationRequest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub request: Vec<u8>,
}

#[table(
    accessor = game_realm_query,
    name = "volatile_game_realm_query",
    scheduled(expire_realm_query),
)]
pub struct RealmQuery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub request: Request,
    pub remaining: Vec<Identity>,
    pub answers: Vec<WorldAnswer>,
}
crate::virtual_clock_exempt!(game_realm_query);

/// How many World Shards answered query `query_id`, and the matches they counted but did not list.
/// It is a table of its own: `docs/danger-zones.md#realm-communication-outbox-removal`.
#[table(accessor = game_realm_query_tally, name = "volatile_game_realm_query_tally")]
pub struct RealmQueryTally {
    #[primary_key]
    pub query_id: u64,
    pub answered: u32,
    pub unlisted: u32,
    #[default(0)]
    pub mute_seconds: i64,
}

#[derive(SpacetimeType, Clone)]
pub struct WorldAnswer {
    world: Identity,
    character: OnlineCharacter,
}

#[table(accessor = game_world_query, outbox(remote::idc_world_query))]
pub struct WorldQuery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub query_id: u64,
    pub request: Vec<u8>,
}

#[table(accessor = game_world_query_answer, outbox(remote::idc_world_query_answer))]
pub struct WorldQueryAnswer {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub query_id: u64,
    pub characters: Vec<u8>,
}

pub(crate) fn announce_redemption(ctx: &ReducerContext) {
    redemption_line(ctx);
    if let Some(realm) = realm_shard(ctx) {
        peer_call::send(ctx, realm, &Message::RedemptionRequest);
    }
}

fn redemption_line(ctx: &ReducerContext) {
    use crate::game_creature_ai_broadcast_text;
    let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(11313u32) else {
        return;
    };
    for player in super::world_session_characters(ctx) {
        super::battleground::chat(
            ctx,
            player,
            codec::BattlegroundChat::SystemNeutral,
            0,
            &line.male_text,
        );
    }
}

fn redemption_peers(
    origin: Identity,
    worlds: impl IntoIterator<Item = Identity>,
    peer: impl Fn(Identity) -> bool,
) -> Vec<Identity> {
    worlds
        .into_iter()
        .filter(|w| *w != origin && peer(*w))
        .collect()
}

#[test]
fn redemption_reaches_other_connected_worlds_without_echoing_to_the_source() {
    let [origin, other, offline] = [1, 2, 3].map(|n| Identity::from_byte_array([n; 32]));
    assert_eq!(
        redemption_peers(origin, [origin, other, offline], |id| id != offline),
        [other]
    );
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Population(PopulationCount { revision, active }) => {
            super::session_population::receive(ctx, revision, active)
        }
        Message::RedemptionRequest => {
            directory::require_world(ctx)?;
            for world in redemption_peers(ctx.sender(), directory::worlds(ctx), |id| {
                crate::peer::is_peer(ctx, id)
            }) {
                peer_call::send(ctx, world, &Message::RedemptionLine);
            }
            Ok(())
        }
        Message::RedemptionLine => {
            require_sender(ctx, realm_shard(ctx))?;
            redemption_line(ctx);
            Ok(())
        }
        Message::Request(request) => start_query(ctx, request, 0),
        Message::StaffWhispers(StaffWhispers { actor, change }) => {
            require_session(ctx, &actor)?;
            if crate::auth::gm_level(ctx, actor.account_id) == 0 {
                return Err("Whisper acceptance requires staff rank".into());
            }
            let reply = super::chat::staff_whispers(ctx, actor.guid, change);
            deliver_message(
                ctx,
                actor,
                ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
                    reply.into(),
                ))),
            );
            Ok(())
        }
        Message::MutedWhisper(call) => {
            if call.seconds <= 0 {
                return Err("invalid whisper mute".into());
            }
            start_query(
                ctx,
                Request {
                    actor: call.actor,
                    command: Command::Whisper(call.request),
                },
                call.seconds,
            )
        }
        Message::Query(call) => answer_query(ctx, call.query_id, call.request),
        Message::Answer(call) => fold_answer(ctx, call.query_id, call.characters, call.matched),
        Message::HandBack(call) => handed_back(ctx, call),
    }
}

pub(super) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    message: Message,
    outcome: Outcome,
) -> Answer {
    // `peer_call::settle` logs a failed call.
    if matches!(outcome, Outcome::Accepted) {
        return Answer::Settled;
    }
    match message {
        Message::Population(_) | Message::RedemptionRequest | Message::RedemptionLine => {}
        Message::Request(request) => tell_unavailable(ctx, &request.actor),
        Message::StaffWhispers(call) => tell_unavailable(ctx, &call.actor),
        Message::MutedWhisper(call) => tell_unavailable(ctx, &call.actor),
        Message::Query(call) => shard_failed(ctx, call.query_id, target),
        // The Realm Shard's deadline settles the query without this part.
        Message::Answer(_) => {}
        // The line is lost for that one recipient.
        Message::HandBack(_) => {}
    }
    Answer::Settled
}

fn require_session(ctx: &ReducerContext, actor: &Participant) -> Result<(), String> {
    directory::require_world(ctx)?;
    if current_world(ctx, actor) != Some(ctx.sender()) {
        return Err("World Shard no longer holds this Character's World Session".into());
    }
    Ok(())
}

fn start_query(ctx: &ReducerContext, request: Request, mute_seconds: i64) -> Result<(), String> {
    require_session(ctx, &request.actor)?;
    // A query goes only to Peer Shards: a call to another Shard could wait in the outbox for ever.
    let every_world = || {
        directory::worlds(ctx)
            .into_iter()
            .filter(|world| crate::peer::is_peer(ctx, *world))
            .collect::<Vec<_>>()
    };
    let remaining = match &request.command {
        Command::Who(_) => {
            if ctx.db.game_realm_query().iter().any(|pending| {
                pending.request.actor == request.actor
                    && matches!(pending.request.command, Command::Who(_))
            }) {
                return Ok(());
            }
            every_world()
        }
        Command::Whisper(whisper) => match whereabouts(ctx, &whisper.target_name) {
            Whereabouts::On(world) => vec![world],
            Whereabouts::Nowhere => {
                not_found(ctx, 0, request.actor, whisper.target_name.clone());
                return Ok(());
            }
            Whereabouts::Unknown => every_world(),
        },
    };
    let query = ctx.db.game_realm_query().insert(RealmQuery {
        id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(REQUEST_LIFETIME_MICROS)).into(),
        request,
        remaining,
        answers: Vec::new(),
    });
    if mute_seconds > 0 {
        ctx.db.game_realm_query_tally().insert(RealmQueryTally {
            query_id: query.id,
            answered: 0,
            unlisted: 0,
            mute_seconds,
        });
    }
    if query.remaining.is_empty() {
        settle(ctx, query);
        return Ok(());
    }
    let viewer = matches!(&query.request.command, Command::Who(_)).then(|| {
        let account = query.request.actor.account_id;
        (
            crate::auth::gm_level(ctx, account),
            crate::auth::account_locale(ctx, account),
        )
    });
    for world in &query.remaining {
        let call = WorldQueryCall {
            query_id: query.id,
            request: query.request.clone(),
        };
        if let Some((security, locale)) = viewer {
            peer_call::try_send(
                ctx,
                *world,
                &WhoQuery {
                    call,
                    security,
                    locale,
                },
            )?;
        } else {
            peer_call::try_send(ctx, *world, &Message::Query(call))?;
        }
    }
    Ok(())
}

enum Whereabouts {
    /// Online on this World Shard, which is a Peer Shard.
    On(Identity),
    /// Not online anywhere the Realm Shard can reach, or no such Character.
    Nowhere,
    /// The Realm Shard does not know the name yet: some World Shard has not reported its names.
    Unknown,
}

/// Where the Character named `name` is online, from the Realm Shard's Character names and World
/// Sessions, so a whisper asks one World Shard instead of all of them.
fn whereabouts(ctx: &ReducerContext, name: &str) -> Whereabouts {
    use super::character_names::{game_character_name, game_character_names_ready};
    let Some(entry) = ctx
        .db
        .game_character_name()
        .name()
        .find(name.to_lowercase())
    else {
        let complete = directory::worlds(ctx).iter().all(|world| {
            ctx.db
                .game_character_names_ready()
                .world()
                .find(*world)
                .is_some()
        });
        return if complete {
            Whereabouts::Nowhere
        } else {
            Whereabouts::Unknown
        };
    };
    ctx.db
        .game_native_away()
        .account_id()
        .find(entry.account_id)
        .filter(|away| away.character_guid == entry.guid && entry.guid != 0)
        .and_then(|away| {
            directory::current_world(
                ctx,
                entry.account_id,
                entry.guid,
                away.connection_id.to_u128(),
            )
        })
        .filter(|world| crate::peer::is_peer(ctx, *world))
        .map_or(Whereabouts::Nowhere, Whereabouts::On)
}

fn candidate(
    ctx: &ReducerContext,
    guid: u64,
    view: codec::WhoPlayerView,
) -> Option<OnlineCharacter> {
    let player = super::world_session(ctx, guid)?;
    if super::transfer::pending(ctx, player.connection_id) {
        return None;
    }
    Some(OnlineCharacter {
        participant: Participant {
            account_id: player.account_id,
            connection: player.connection_id.to_u128(),
            guid,
        },
        name: view.name,
        guild: view.guild,
        race: view.race,
        class: view.class,
        level: view.level,
        zone: view.zone_id,
        ignores_speaker: false,
        away_kind: 0,
        away_message: String::new(),
    })
}

fn answer_query(ctx: &ReducerContext, query_id: u64, request: Request) -> Result<(), String> {
    answer_query_for(ctx, query_id, request, None)
}

fn answer_query_for(
    ctx: &ReducerContext,
    query_id: u64,
    request: Request,
    viewer: Option<(u8, u8)>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let mut characters = match request.command {
        Command::Who(query) => {
            let matches = super::social::who_matches(
                ctx,
                request.actor.guid,
                request.actor.account_id,
                &query.filter(),
                viewer,
            )
            .into_iter()
            .filter_map(|(guid, view)| candidate(ctx, guid, view));
            #[cfg(feature = "package_test_fixture")]
            let matches = matches.chain(super::peer_call::fixture::who_crowd(ctx));
            matches.collect::<Vec<_>>()
        }
        Command::Whisper(query) => crate::helpers::character_by_name(ctx, &query.target_name)
            .and_then(|character| {
                let mut target = candidate(
                    ctx,
                    character.guid,
                    codec::WhoPlayerView {
                        name: character.name,
                        guild: String::new(),
                        race: character.race,
                        class: character.class,
                        level: character.level,
                        zone_id: character.zone_id,
                    },
                )?;
                if let Some(away) = ctx
                    .db
                    .game_character_away()
                    .character_guid()
                    .find(character.guid)
                {
                    target.away_kind = away.kind;
                    target.away_message = away.message;
                }
                target.ignores_speaker = crate::realm_chat::restricts_stranger(
                    ctx,
                    character.guid,
                    request.actor.guid,
                    crate::auth::trial_account(ctx, request.actor.account_id),
                );
                Some(target)
            })
            .into_iter()
            .collect(),
    };
    #[cfg(feature = "package_test_fixture")]
    if super::peer_call::fixture::answers_withheld(ctx) {
        return Ok(());
    }
    let matched = u32::try_from(characters.len()).unwrap_or(u32::MAX);
    // One Who reply's worth keeps an answer far under the Message Ceiling.
    characters.truncate(codec::WHO_LISTED);
    let answer = WorldAnswerCall {
        query_id,
        characters,
        matched,
    };
    peer_call::try_send(ctx, ctx.sender(), &Message::Answer(answer))?;
    Ok(())
}

fn fold_answer(
    ctx: &ReducerContext,
    query_id: u64,
    characters: Vec<OnlineCharacter>,
    matched: u32,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let Some(mut query) = ctx.db.game_realm_query().id().find(query_id) else {
        return Ok(());
    };
    if !query.remaining.contains(&ctx.sender()) {
        return Ok(());
    }
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::answer_folded(ctx, query_id, characters.len() as u32, matched);
    let mut tally = tally(ctx, query_id);
    tally.answered += 1;
    tally.unlisted = tally
        .unlisted
        .saturating_add(matched.saturating_sub(characters.len() as u32));
    ctx.db.game_realm_query_tally().query_id().delete(query_id);
    ctx.db.game_realm_query_tally().insert(tally);
    query
        .answers
        .extend(characters.into_iter().map(|character| WorldAnswer {
            world: ctx.sender(),
            character,
        }));
    query.remaining.retain(|world| *world != ctx.sender());
    settle_if_complete(ctx, query);
    Ok(())
}

fn tally(ctx: &ReducerContext, query_id: u64) -> RealmQueryTally {
    ctx.db
        .game_realm_query_tally()
        .query_id()
        .find(query_id)
        .unwrap_or(RealmQueryTally {
            query_id,
            answered: 0,
            unlisted: 0,
            mute_seconds: 0,
        })
}

fn shard_failed(ctx: &ReducerContext, query_id: u64, world: Identity) {
    let Some(mut query) = ctx.db.game_realm_query().id().find(query_id) else {
        return;
    };
    if !query.remaining.contains(&world) {
        return;
    }
    query.remaining.retain(|remaining| *remaining != world);
    settle_if_complete(ctx, query);
}

fn settle_if_complete(ctx: &ReducerContext, query: RealmQuery) {
    if query.remaining.is_empty() {
        settle(ctx, query);
    } else {
        ctx.db.game_realm_query().id().update(query);
    }
}

// The reply rules: docs/architecture.md#world-sessions-and-communication.
fn settle(ctx: &ReducerContext, query: RealmQuery) {
    ctx.db.game_realm_query().id().delete(query.id);
    let tally = tally(ctx, query.id);
    ctx.db.game_realm_query_tally().query_id().delete(query.id);
    if tally.answered == 0 {
        fail_query(ctx, query);
    } else {
        finish(ctx, query, tally);
    }
}

fn finish(ctx: &ReducerContext, query: RealmQuery, tally: RealmQueryTally) {
    let query_id = query.id;
    let actor = query.request.actor;
    if current_world(ctx, &actor).is_none() {
        return;
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut by_world: BTreeMap<Identity, Vec<OnlineCharacter>> = BTreeMap::new();
    for WorldAnswer { world, character } in query.answers {
        if current_world(ctx, &character.participant) == Some(world)
            && seen.insert(character.participant.guid)
        {
            by_world.entry(world).or_default().push(character);
        }
    }
    match query.request.command {
        Command::Who(_) => {
            let views = fair_list(by_world)
                .into_iter()
                .map(|character| codec::WhoPlayerView {
                    name: character.name,
                    guild: character.guild,
                    race: character.race,
                    class: character.class,
                    level: character.level,
                    zone_id: character.zone,
                })
                .collect::<Vec<_>>();
            // The Realm has one away record per World Session, including players
            // excluded by the filters and players on a World that did not answer.
            let matched = super::social::who_total(ctx.db.game_native_away().count(), views.len());
            let (opcode, body) = codec::build_who_response_counted(&views, matched);
            #[cfg(feature = "package_test_fixture")]
            super::peer_call::fixture::who_settled(ctx, query_id, actor.guid, &body);
            deliver(ctx, actor, vec![(opcode, body)], None);
        }
        Command::Whisper(request) => {
            let mut characters: Vec<_> = by_world.into_values().flatten().collect();
            if characters.len() != 1 {
                if characters.is_empty() {
                    not_found(ctx, query_id, actor, request.target_name);
                } else {
                    record(ctx, query_id, actor.guid, "unavailable");
                    deliver_message(ctx, actor, unavailable());
                }
                return;
            }
            let target = characters.pop().expect("one whisper target");
            let mute = (tally.mute_seconds > 0).then_some(tally.mute_seconds);
            // current_world verified both account ids against the Realm directory
            // and away sessions. Profiles may still be in flight.
            let ranks = crate::realm_chat::WhisperRanks {
                speaker: crate::auth::gm_level(ctx, actor.account_id),
                target: crate::auth::gm_level(ctx, target.participant.account_id),
                trial: crate::auth::trial_account(ctx, actor.account_id),
            };
            match ranks.whisper_access(ctx, actor.guid, target.participant.guid, mute) {
                super::chat::WhisperAccess::Hidden => {
                    return not_found(ctx, query_id, actor, request.target_name)
                }
                super::chat::WhisperAccess::Muted(seconds) => {
                    record(ctx, query_id, actor.guid, "muted");
                    return deliver_message(ctx, actor, super::chat_flood::wait_notice(seconds));
                }
                super::chat::WhisperAccess::Allowed => {}
            }
            let lines = crate::realm_chat::routed_whisper_lines(
                ctx,
                actor.guid,
                WhisperRequest {
                    language: request.language,
                    message: request.message,
                    speaker: request.speaker,
                    target: WhisperTargetFacts {
                        guid: target.participant.guid,
                        race: target.race,
                        name: target.name,
                        away_kind: target.away_kind,
                        away_message: target.away_message,
                    },
                },
                target.ignores_speaker,
                ranks,
            );
            record(
                ctx,
                query_id,
                actor.guid,
                if lines.is_ok() { "whisper" } else { "refused" },
            );
            match lines {
                Ok(lines) => {
                    ranks.remember_whisper(ctx, actor.guid, target.participant.guid, &lines);
                    let mut replies = Vec::new();
                    for line in lines {
                        if let Some(message) = codec::build_realm_chat_line(
                            line.kind,
                            line.speaker_guid,
                            line.language,
                            line.chat_tag,
                            line.channel_name.clone(),
                            line.message.clone(),
                            line.speaker_rank,
                        ) {
                            let packet =
                                packet(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(message)));
                            if line.kind == chat_kind::WHISPER {
                                deliver(ctx, target.participant.clone(), vec![packet], None);
                            } else {
                                replies.push(packet);
                            }
                        }
                        crate::realm_chat::emit(ctx, line);
                    }
                    deliver(ctx, actor, replies, None);
                }
                Err(refusal) => {
                    if let Some(Packet { opcode, body }) = super::chat::refusal_packet(
                        actor.guid,
                        chat_kind::WHISPER,
                        String::new(),
                        refusal,
                    ) {
                        deliver(ctx, actor, vec![(opcode, body)], None);
                    }
                }
            }
        }
    }
}

// Takes the World Shards in turn, so a capped `/who` shows every Shard that answered.
fn fair_list(by_world: BTreeMap<Identity, Vec<OnlineCharacter>>) -> Vec<OnlineCharacter> {
    let mut lists: Vec<_> = by_world
        .into_values()
        .map(|mut characters| {
            characters.sort_by(|a, b| a.name.cmp(&b.name));
            characters.into_iter()
        })
        .collect();
    let mut fair = Vec::new();
    loop {
        let before = fair.len();
        for list in &mut lists {
            fair.extend(list.next());
        }
        if fair.len() == before {
            return fair;
        }
    }
}

fn not_found(ctx: &ReducerContext, query_id: u64, actor: Participant, name: String) {
    record(ctx, query_id, actor.guid, "not found");
    let message =
        ServerOpcodeMessage::SMSG_CHAT_PLAYER_NOT_FOUND(Box::new(SMSG_CHAT_PLAYER_NOT_FOUND {
            name,
        }));
    deliver_message(ctx, actor, message);
}

fn unavailable() -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
        notification: "Unable to complete that request. Please try again.".into(),
    }))
}

fn packet(message: ServerOpcodeMessage) -> (u16, Vec<u8>) {
    let packet = super::bounded(message);
    (packet.opcode, packet.body)
}

fn deliver_message(ctx: &ReducerContext, actor: Participant, message: ServerOpcodeMessage) {
    deliver(ctx, actor, vec![packet(message)], None);
}

fn fail_query(ctx: &ReducerContext, query: RealmQuery) {
    ctx.db.game_realm_query().id().delete(query.id);
    ctx.db.game_realm_query_tally().query_id().delete(query.id);
    record(ctx, query.id, query.request.actor.guid, "unavailable");
    deliver_message(ctx, query.request.actor, unavailable());
}

#[cfg(feature = "package_test_fixture")]
fn record(ctx: &ReducerContext, query_id: u64, actor: u64, outcome: &str) {
    super::peer_call::fixture::query_settled(ctx, query_id, actor, outcome, 0, 0);
}

#[cfg(not(feature = "package_test_fixture"))]
fn record(_: &ReducerContext, _: u64, _: u64, _: &str) {}

fn tell_unavailable(ctx: &ReducerContext, actor: &Participant) {
    let connection = ConnectionId::from_u128(actor.connection);
    if super::rollback::connection_holds(ctx, connection, actor.guid) {
        if let Err(error) = super::send(ctx, connection, unavailable(), false) {
            spacetimedb::log::warn!("Realm communication refusal not sent: {error}");
        }
    }
}

/// Settles a query at its deadline from the World Shards that answered, or fails it when none did.
#[reducer]
pub fn expire_realm_query(ctx: &ReducerContext, query: RealmQuery) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    settle(ctx, query);
    Ok(())
}

#[reducer]
pub fn idc_realm_communication(ctx: &ReducerContext, request: Vec<u8>) -> Result<(), String> {
    directory::require_world(ctx)?;
    start_query(
        ctx,
        bsatn::from_slice(&request).map_err(|error| error.to_string())?,
        0,
    )
}

#[reducer]
pub fn idc_world_query(
    ctx: &ReducerContext,
    query_id: u64,
    request: Vec<u8>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    answer_query(
        ctx,
        query_id,
        bsatn::from_slice(&request).map_err(|error| error.to_string())?,
    )
}

#[reducer]
pub fn idc_world_query_answer(
    ctx: &ReducerContext,
    query_id: u64,
    characters: Vec<u8>,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let characters: Vec<OnlineCharacter> =
        bsatn::from_slice(&characters).map_err(|error| error.to_string())?;
    // A World Shard on an older Module listed every match.
    let matched = u32::try_from(characters.len()).unwrap_or(u32::MAX);
    fold_answer(ctx, query_id, characters, matched)
}

#[reducer(on_result(game_world_query))]
pub fn world_query_answered(
    ctx: &ReducerContext,
    call: WorldQuery,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    world_query_result(ctx, call, result);
    Ok(())
}

fn world_query_result(ctx: &ReducerContext, call: WorldQuery, result: Result<(), String>) {
    if result.is_err() {
        shard_failed(ctx, call.query_id, call.database.0);
    }
}

#[reducer(on_result(game_realm_communication_request))]
pub fn realm_communication_answered(
    ctx: &ReducerContext,
    call: RealmCommunicationRequest,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    realm_communication_result(ctx, call, result);
    Ok(())
}

fn realm_communication_result(
    ctx: &ReducerContext,
    call: RealmCommunicationRequest,
    result: Result<(), String>,
) {
    if result.is_err() {
        match bsatn::from_slice::<Request>(&call.request) {
            Ok(request) => tell_unavailable(ctx, &request.actor),
            Err(error) => {
                spacetimedb::log::warn!("a Realm communication request is unreadable: {error}")
            }
        }
    }
}

#[derive(SpacetimeType, Clone)]
pub struct ReplyPacket {
    opcode: u16,
    body: Vec<u8>,
}

#[derive(SpacetimeType, Clone)]
pub struct Delivery {
    recipient: Participant,
    packets: Vec<ReplyPacket>,
    ignores: Option<u64>,
    expires_micros: i64,
}

#[table(accessor = game_realm_delivery, scheduled(expire_realm_delivery))]
pub struct RealmDelivery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub delivery: Delivery,
}
crate::virtual_clock_exempt!(game_realm_delivery);

#[table(accessor = game_world_delivery, outbox(remote::idc_world_delivery))]
pub struct WorldDelivery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub delivery_id: u64,
    pub delivery: Vec<u8>,
}

#[table(accessor = game_realm_delivery_retry, scheduled(retry_realm_delivery))]
pub struct RealmDeliveryRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub delivery_id: u64,
}

/// A Fan-out: one packet list for the recipients that one World Shard holds, a Realm Chat Line or a
/// Guild Event every member gets alike. That World Shard sends it to each of them in one reducer.
#[derive(SpacetimeType, Clone)]
pub struct FanOut {
    recipients: Vec<Participant>,
    packets: Vec<ReplyPacket>,
    ignores: Option<u64>,
    expires_micros: i64,
    /// Orders the lines parked for one recipient; later lines have higher numbers.
    sequence: u64,
    /// Whether a recipient in transit gets the line later: a Realm Chat Line, not a Guild Event.
    parkable: bool,
}

#[table(
    accessor = game_realm_fan_out,
    index(accessor = by_expiry, btree(columns = [expires]))
)]
pub struct RealmFanOut {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub world: Identity,
    pub fan_out: FanOut,
    /// When `fan_out` expires, for the reaper.
    pub expires: i64,
    /// The directory revision when it was sent: an arrival stamped later is newer than the line.
    pub sent: u64,
    /// Its World Shard ran it. A parkable one stays until it expires, for a hand-back to name.
    pub answered: bool,
}

/// Runs once a second while any Fan-out row exists, and deletes the expired ones.
#[table(accessor = game_realm_fan_out_reaper, scheduled(reap_realm_fan_outs))]
pub struct RealmFanOutReaper {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
}
crate::virtual_clock_exempt!(game_realm_fan_out_reaper);

#[table(accessor = game_world_fan_out, outbox(remote::idc_world_fan_out))]
pub struct WorldFanOut {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub fan_out_id: u64,
    pub fan_out: Vec<u8>,
}

#[table(accessor = game_realm_fan_out_retry, scheduled(retry_realm_fan_out))]
pub struct RealmFanOutRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub fan_out_id: u64,
}

/// The Fan-outs queued to one World Shard that have no result yet, the lines dropped because that
/// many waited, and the bytes of answered Fan-outs kept for hand-backs.
#[table(accessor = game_realm_fan_out_lane)]
pub struct RealmFanOutLane {
    #[primary_key]
    pub world: Identity,
    pub queued: u32,
    pub dropped: u64,
    pub kept: u64,
}

// About the most bytes of answered Fan-outs kept for one World Shard's hand-backs.
const KEPT_BYTES: u64 = 8 * 1024 * 1024;

fn kept_bytes(fan_out: &FanOut) -> u64 {
    let packets: usize = fan_out
        .packets
        .iter()
        .map(|packet| packet.body.len() + 2)
        .sum();
    (packets + 32 * fan_out.recipients.len()) as u64
}

fn insert_fan_out(ctx: &ReducerContext, row: RealmFanOut) -> RealmFanOut {
    let reapers = ctx.db.game_realm_fan_out_reaper();
    if reapers.id().find(0).is_none() {
        reapers.insert(RealmFanOutReaper {
            id: 0,
            scheduled_at: ScheduleAt::Interval(TimeDuration::from_micros(1_000_000)),
        });
    }
    ctx.db.game_realm_fan_out().insert(row)
}

// Bounds one Fan-out's recipient list to about 32 KB and the World Shard reducer that sends it; a
// larger audience on one World Shard goes as several Fan-outs.
const FAN_OUT_RECIPIENTS: usize = 1_000;

// The most Fan-outs that wait for one World Shard's results. A World Shard that is down holds its
// lane's head row, so the host keeps every later row; past this many, the Realm Shard drops new
// lines to that World Shard instead of queuing rows that would expire there unread.
const FAN_OUT_BACKLOG: u32 = 1_000;

crate::outside_table_catalog!(
    game_realm_fan_out_reaper,
    game_world_released_connection,
    game_realm_communication_request,
    game_realm_query,
    game_realm_query_tally,
    game_world_query,
    game_world_query_answer,
    game_realm_delivery,
    game_world_delivery,
    game_realm_delivery_retry,
    game_realm_fan_out,
    game_world_fan_out,
    game_realm_fan_out_retry,
    game_realm_fan_out_lane,
    game_realm_handed_back,
    game_world_parked_line
);
crate::virtual_clock_exempt!(game_realm_delivery_retry);
crate::virtual_clock_exempt!(game_realm_fan_out_retry);

pub(super) fn deliver(
    ctx: &ReducerContext,
    recipient: Participant,
    packets: Vec<(u16, Vec<u8>)>,
    ignores: Option<u64>,
) {
    if packets.is_empty() || current_world(ctx, &recipient).is_none() {
        return;
    }
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::count_outbox(ctx, "delivery");
    let pending = ctx.db.game_realm_delivery().insert(RealmDelivery {
        id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(REQUEST_LIFETIME_MICROS)).into(),
        delivery: Delivery {
            recipient,
            packets: packets
                .into_iter()
                .map(|(opcode, body)| ReplyPacket { opcode, body })
                .collect(),
            ignores,
            expires_micros: ctx.timestamp.to_micros_since_unix_epoch() + REQUEST_LIFETIME_MICROS,
        },
    });
    send_delivery(ctx, pending);
}

/// Sends `packets` to `recipients` as one Fan-out per World Shard that holds any of them.
pub(super) fn fan_out(
    ctx: &ReducerContext,
    recipients: Vec<Participant>,
    packets: Vec<(u16, Vec<u8>)>,
    ignores: Option<u64>,
    parkable: bool,
) {
    let expires_micros = ctx.timestamp.to_micros_since_unix_epoch() + REQUEST_LIFETIME_MICROS;
    fan_out_until(ctx, recipients, packets, ignores, parkable, expires_micros);
}

fn fan_out_until(
    ctx: &ReducerContext,
    recipients: Vec<Participant>,
    packets: Vec<(u16, Vec<u8>)>,
    ignores: Option<u64>,
    parkable: bool,
    expires_micros: i64,
) {
    if packets.is_empty() {
        return;
    }
    let mut by_world: BTreeMap<Identity, Vec<Participant>> = BTreeMap::new();
    for recipient in recipients {
        if let Some(world) = current_world(ctx, &recipient) {
            by_world.entry(world).or_default().push(recipient);
        }
    }
    let packets: Vec<_> = packets
        .into_iter()
        .map(|(opcode, body)| ReplyPacket { opcode, body })
        .collect();
    for (world, recipients) in by_world {
        for recipients in recipients.chunks(FAN_OUT_RECIPIENTS) {
            #[cfg(feature = "package_test_fixture")]
            super::peer_call::fixture::count_outbox(ctx, "fan_out");
            let mut pending = insert_fan_out(
                ctx,
                RealmFanOut {
                    id: 0,
                    world,
                    fan_out: FanOut {
                        recipients: recipients.to_vec(),
                        packets: packets.clone(),
                        ignores,
                        expires_micros,
                        sequence: 0,
                        parkable,
                    },
                    expires: expires_micros,
                    sent: directory::latest_revision(ctx),
                    answered: false,
                },
            );
            // Row ids only grow, so a line sent later has a higher number.
            pending.fan_out.sequence = pending.id;
            let pending = ctx.db.game_realm_fan_out().id().update(pending);
            send_fan_out(ctx, pending);
        }
    }
}

// A refused Fan-out goes again whole: docs/architecture.md#world-sessions-and-communication.
fn send_fan_out(ctx: &ReducerContext, pending: RealmFanOut) {
    let lanes = ctx.db.game_realm_fan_out_lane();
    let mut lane = lanes
        .world()
        .find(pending.world)
        .unwrap_or(RealmFanOutLane {
            world: pending.world,
            queued: 0,
            dropped: 0,
            kept: 0,
        });
    if ctx.timestamp.to_micros_since_unix_epoch() < pending.fan_out.expires_micros {
        if lane.queued >= FAN_OUT_BACKLOG {
            if lane.dropped == 0 {
                spacetimedb::log::warn!(
                    "World Shard {} has {} Fan-outs without a result; new lines to it are dropped",
                    pending.world,
                    lane.queued
                );
            }
            lane.dropped += 1;
        } else {
            let call = WorldFanOut {
                id: 0,
                database: remote::Identity(pending.world),
                fan_out_id: pending.id,
                fan_out: encode(&pending.fan_out),
            };
            match crate::peer::queue(ctx.db.game_world_fan_out(), call) {
                Ok(_) => {
                    lane.queued += 1;
                    lanes.world().delete(pending.world);
                    lanes.insert(lane);
                    return;
                }
                Err(oversized) => {
                    spacetimedb::log::error!("a Realm Fan-out is dropped: {oversized}")
                }
            }
        }
        lanes.world().delete(pending.world);
        lanes.insert(lane);
    }
    ctx.db.game_realm_fan_out().id().delete(pending.id);
}

#[reducer]
pub fn idc_world_fan_out(
    ctx: &ReducerContext,
    fan_out_id: u64,
    fan_out: Vec<u8>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    #[cfg(feature = "package_test_fixture")]
    if super::peer_call::fixture::outage(ctx) {
        return Err("this Shard runs no Fan-outs during a debug outage".into());
    }
    let fan_out: FanOut = peer_call::decode(&fan_out)?;
    if ctx.timestamp.to_micros_since_unix_epoch() < fan_out.expires_micros {
        let reached = reach(ctx, fan_out_id, &fan_out);
        #[cfg(feature = "package_test_fixture")]
        super::peer_call::fixture::count_outbox_by(ctx, "reached", reached as u64);
        let _ = reached;
    }
    Ok(())
}

/// Sends a Fan-out to each of its recipients whose World Session is in the world on this World
/// Shard and who does not ignore its speaker, and returns how many it reached.
pub(super) fn reach(ctx: &ReducerContext, fan_out_id: u64, fan_out: &FanOut) -> usize {
    let mut reached = 0;
    for recipient in &fan_out.recipients {
        let Ok(connection_id) = ready(ctx, recipient) else {
            if fan_out.parkable {
                in_transit(ctx, fan_out_id, recipient, fan_out);
            }
            continue;
        };
        if fan_out
            .ignores
            .is_some_and(|speaker| super::chat::ignores(ctx, recipient.guid, speaker))
        {
            continue;
        }
        for ReplyPacket { opcode, body } in &fan_out.packets {
            super::send_raw(ctx, connection_id, *opcode, body.clone(), false);
        }
        reached += 1;
    }
    reached
}

// Why a line is handed back or parked: docs/architecture.md#world-sessions-and-communication.
fn in_transit(ctx: &ReducerContext, fan_out_id: u64, recipient: &Participant, fan_out: &FanOut) {
    let connection_id = ConnectionId::from_u128(recipient.connection);
    if super::transfer::pending(ctx, connection_id) {
        hand_back(ctx, fan_out_id, recipient.clone());
    } else if ctx
        .db
        .game_native_handoff()
        .connection_id()
        .find(connection_id)
        .is_some_and(|handoff| {
            handoff.account_id == recipient.account_id
                && handoff.character_guid == Some(recipient.guid)
        })
    {
        park(ctx, fan_out_id, recipient, fan_out);
    } else if ctx
        .db
        .game_world_released_connection()
        .connection()
        .find(recipient.connection)
        .is_some()
    {
        hand_back(ctx, fan_out_id, recipient.clone());
    }
}

/// A connection this World Shard released to a Transfer target lately: a Fan-out still on its way
/// here for that connection is handed back, not dropped.
#[table(
    accessor = game_world_released_connection,
    name = "volatile_game_world_released_connection",
    scheduled(forget_released_connection),
)]
pub struct ReleasedConnection {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection: u128,
}
crate::virtual_clock_exempt!(game_world_released_connection);

/// Records that a Transfer released `connection_id` from this World Shard, for as long as a line
/// sent before the release can still arrive.
pub(super) fn released(ctx: &ReducerContext, connection_id: ConnectionId) {
    let released = ctx.db.game_world_released_connection();
    released.connection().delete(connection_id.to_u128());
    released.insert(ReleasedConnection {
        id: 0,
        connection: connection_id.to_u128(),
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(REQUEST_LIFETIME_MICROS)).into(),
    });
}

#[reducer]
pub fn forget_released_connection(
    ctx: &ReducerContext,
    released: ReleasedConnection,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    ctx.db
        .game_world_released_connection()
        .id()
        .delete(released.id);
    Ok(())
}

fn hand_back(ctx: &ReducerContext, fan_out_id: u64, recipient: Participant) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::count_outbox(ctx, "hand_back");
    let guid = recipient.guid;
    let call = Message::HandBack(HandBackCall {
        fan_out_id,
        recipient,
    });
    if let Err(oversized) = peer_call::try_send(ctx, realm, &call) {
        spacetimedb::log::error!("a line for Character {guid} is lost: {oversized}");
    }
}

/// A Parked Line: a Realm Chat Line for a Character whose Handoff waits for adoption here.
#[table(
    accessor = game_world_parked_line,
    name = "volatile_game_world_parked_line",
    scheduled(expire_parked_line),
    index(accessor = by_recipient, btree(columns = [recipient]))
)]
pub struct ParkedLine {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub recipient: u64,
    pub account_id: u64,
    pub connection: u128,
    pub sequence: u64,
    pub fan_out_id: u64,
    pub packets: Vec<ReplyPacket>,
    pub ignores: Option<u64>,
    pub bytes: u32,
}
crate::virtual_clock_exempt!(game_world_parked_line);

const PARKED_LINES: usize = 32;
const PARKED_BYTES: u32 = 32 * 1024;

fn park(ctx: &ReducerContext, fan_out_id: u64, recipient: &Participant, fan_out: &FanOut) {
    let lines = ctx.db.game_world_parked_line();
    let bytes = fan_out
        .packets
        .iter()
        .map(|packet| packet.body.len() as u32 + 2)
        .sum::<u32>();
    let parked: Vec<(u64, u64, u32)> = lines
        .by_recipient()
        .filter(recipient.guid)
        .map(|line| (line.sequence, line.id, line.bytes))
        .collect();
    let Some(dropped) = make_room(parked, fan_out.sequence, bytes) else {
        return;
    };
    for id in dropped {
        lines.id().delete(id);
    }
    lines.insert(ParkedLine {
        id: 0,
        // A line lives as long as a Handoff waits for adoption.
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(super::handoff::ADOPTION_MICROS))
            .into(),
        recipient: recipient.guid,
        account_id: recipient.account_id,
        connection: recipient.connection,
        sequence: fan_out.sequence,
        fan_out_id,
        packets: fan_out.packets.clone(),
        ignores: fan_out.ignores,
        bytes,
    });
}

/// Ids of `parked` (sequence, id, bytes) to drop, lowest first, to fit a line; None drops it.
fn make_room(mut parked: Vec<(u64, u64, u32)>, sequence: u64, bytes: u32) -> Option<Vec<u64>> {
    parked.sort_unstable();
    let mut count = parked.len() + 1;
    let mut total = parked.iter().map(|(_, _, bytes)| bytes).sum::<u32>() + bytes;
    let mut dropped = Vec::new();
    let mut oldest = parked.into_iter().peekable();
    while count > PARKED_LINES || total > PARKED_BYTES {
        match oldest.next_if(|(older, _, _)| *older < sequence) {
            Some((_, id, line_bytes)) => {
                dropped.push(id);
                count -= 1;
                total -= line_bytes;
            }
            None => return None,
        }
    }
    Some(dropped)
}

/// Sends Character `guid`'s Parked Lines in Fan-out order, or hands them back if it departs.
pub(super) fn adopted(ctx: &ReducerContext, guid: u64, connection_id: ConnectionId) {
    let entered = local_participant(ctx, connection_id).is_some_and(|actor| actor.guid == guid);
    let departing = !entered && super::transfer::pending(ctx, connection_id);
    let lines = ctx.db.game_world_parked_line();
    let mut parked: Vec<ParkedLine> = lines.by_recipient().filter(guid).collect();
    parked.sort_by_key(|line| (line.sequence, line.id));
    for line in parked {
        lines.id().delete(line.id);
        if line.connection != connection_id.to_u128() {
            continue;
        }
        if departing {
            hand_back(
                ctx,
                line.fan_out_id,
                Participant {
                    account_id: line.account_id,
                    connection: line.connection,
                    guid,
                },
            );
            continue;
        }
        if !entered
            || line
                .ignores
                .is_some_and(|speaker| super::chat::ignores(ctx, guid, speaker))
        {
            continue;
        }
        for ReplyPacket { opcode, body } in line.packets {
            super::send_raw(ctx, connection_id, opcode, body, false);
        }
    }
}

/// Drops the lines parked for Character `guid` on `connection_id`, whose Handoff ended unadopted.
pub(super) fn drop_parked(ctx: &ReducerContext, guid: u64, connection_id: ConnectionId) {
    let lines = ctx.db.game_world_parked_line();
    for line in lines.by_recipient().filter(guid) {
        if line.connection == connection_id.to_u128() {
            lines.id().delete(line.id);
        }
    }
}

#[reducer]
pub fn expire_parked_line(ctx: &ReducerContext, line: ParkedLine) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    ctx.db.game_world_parked_line().id().delete(line.id);
    Ok(())
}

/// A handed-back line kept until its recipient arrives somewhere after the line was sent.
#[table(
    accessor = game_realm_handed_back,
    scheduled(recheck_handed_back),
    index(accessor = by_character, btree(columns = [character]))
)]
pub struct HandedBack {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub character: u64,
    pub fan_out_id: u64,
    pub recipient: Participant,
}
crate::virtual_clock_exempt!(game_realm_handed_back);

// A directory move sends kept lines on at once; this catches any other new arrival.
const HANDED_BACK_RECHECK_MICROS: i64 = 1_000_000;

// Sends on only a line sent to the handing World Shard for that recipient; repeats are not checked.
fn handed_back(ctx: &ReducerContext, call: HandBackCall) -> Result<(), String> {
    directory::require_world(ctx)?;
    if !ctx
        .db
        .game_realm_fan_out()
        .id()
        .find(call.fan_out_id)
        .is_some_and(|row| {
            row.world == ctx.sender()
                && row.fan_out.parkable
                && row.fan_out.recipients.contains(&call.recipient)
        })
    {
        return Err("no Fan-out to this World Shard named that recipient".into());
    }
    hand_on(ctx, call.fan_out_id, call.recipient);
    Ok(())
}

// Sends `recipient` its copy once it arrived after the line was sent; keeps it until then.
fn hand_on(ctx: &ReducerContext, fan_out_id: u64, recipient: Participant) {
    let Some(row) = ctx.db.game_realm_fan_out().id().find(fan_out_id) else {
        return;
    };
    if ctx.timestamp.to_micros_since_unix_epoch() >= row.fan_out.expires_micros {
        return;
    }
    let Some(world) = current_world(ctx, &recipient) else {
        return;
    };
    let arrival = ctx
        .db
        .game_native_away()
        .account_id()
        .find(recipient.account_id)
        .map_or(0, |away| away.arrival);
    if arrival <= row.sent {
        ctx.db.game_realm_handed_back().insert(HandedBack {
            id: 0,
            scheduled_at: (ctx.timestamp + TimeDuration::from_micros(recheck_micros(ctx))).into(),
            character: recipient.guid,
            fan_out_id,
            recipient,
        });
        return;
    }
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::count_outbox(ctx, "fan_out");
    let pending = insert_fan_out(
        ctx,
        RealmFanOut {
            id: 0,
            world,
            expires: row.expires,
            sent: directory::latest_revision(ctx),
            answered: false,
            fan_out: FanOut {
                recipients: vec![recipient],
                ..row.fan_out
            },
        },
    );
    send_fan_out(ctx, pending);
}

fn recheck_micros(_ctx: &ReducerContext) -> i64 {
    #[cfg(feature = "package_test_fixture")]
    if super::peer_call::fixture::recheck_off(_ctx) {
        return REQUEST_LIFETIME_MICROS;
    }
    HANDED_BACK_RECHECK_MICROS
}

#[reducer]
pub fn recheck_handed_back(ctx: &ReducerContext, line: HandedBack) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    // Deleted here, so a directory move in the meantime cannot send this line on a second time.
    ctx.db.game_realm_handed_back().id().delete(line.id);
    hand_on(ctx, line.fan_out_id, line.recipient);
    Ok(())
}

/// Sends the lines kept for Character `guid` on in Fan-out order, now that its directory moved.
pub(super) fn moved(ctx: &ReducerContext, guid: u64) {
    let kept = ctx.db.game_realm_handed_back();
    let fan_outs = ctx.db.game_realm_fan_out();
    let mut lines: Vec<(u64, HandedBack)> = kept
        .by_character()
        .filter(guid)
        .map(|line| {
            let sequence = fan_outs
                .id()
                .find(line.fan_out_id)
                .map_or(u64::MAX, |row| row.fan_out.sequence);
            (sequence, line)
        })
        .collect();
    lines.sort_by_key(|(sequence, line)| (*sequence, line.id));
    for (_, line) in lines {
        kept.id().delete(line.id);
        hand_on(ctx, line.fan_out_id, line.recipient);
    }
}

/// Drops the lines kept for Character `guid`, whose World Session ended.
pub(super) fn away_ended(ctx: &ReducerContext, guid: u64) {
    let kept = ctx.db.game_realm_handed_back();
    let ids: Vec<u64> = kept
        .by_character()
        .filter(guid)
        .map(|line| line.id)
        .collect();
    for id in ids {
        kept.id().delete(id);
    }
}

// The World Session of `recipient` on this World Shard, if it is in the world and current.
fn ready(ctx: &ReducerContext, recipient: &Participant) -> Result<ConnectionId, String> {
    let connection_id = ConnectionId::from_u128(recipient.connection);
    let connection = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .ok_or("recipient World Session is not on this World Shard")?;
    if !matches!(connection.state, NativeWorldState::InWorld(NativeActive { account_id, character_guid })
        if account_id == recipient.account_id && character_guid == recipient.guid)
        || super::transfer::pending(ctx, connection_id)
        || !local_participant(ctx, connection_id).is_some_and(|actor| actor.guid == recipient.guid)
    {
        return Err("recipient World Session is not ready".into());
    }
    super::current_account(ctx, &connection, recipient.account_id)?;
    Ok(connection_id)
}

#[reducer(on_result(game_world_fan_out))]
pub fn world_fan_out_answered(
    ctx: &ReducerContext,
    call: WorldFanOut,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    let lanes = ctx.db.game_realm_fan_out_lane();
    if let Some(mut lane) = lanes.world().find(call.database.0) {
        lane.queued = lane.queued.saturating_sub(1);
        if lane.queued == 0 {
            lane.dropped = 0;
        }
        lanes.world().update(lane);
    }
    let pending = ctx.db.game_realm_fan_out();
    if result.is_ok() {
        let lane = lanes.world().find(call.database.0);
        match (pending.id().find(call.fan_out_id), lane) {
            (Some(mut row), Some(mut lane))
                if row.fan_out.parkable && lane.kept + kept_bytes(&row.fan_out) <= KEPT_BYTES =>
            {
                lane.kept += kept_bytes(&row.fan_out);
                lanes.world().update(lane);
                row.answered = true;
                pending.id().update(row);
            }
            _ => {
                pending.id().delete(call.fan_out_id);
            }
        }
    } else if pending.id().find(call.fan_out_id).is_some() {
        // A refused Fan-out sent nothing, so it goes again whole.
        ctx.db.game_realm_fan_out_retry().insert(RealmFanOutRetry {
            id: 0,
            scheduled_at: (ctx.timestamp + TimeDuration::from_micros(DELIVERY_RETRY_MICROS)).into(),
            fan_out_id: call.fan_out_id,
        });
    }
    Ok(())
}

#[reducer]
pub fn retry_realm_fan_out(ctx: &ReducerContext, retry: RealmFanOutRetry) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    if let Some(pending) = ctx
        .db
        .game_realm_fan_out()
        .id()
        .find(retry.fan_out_id)
        .filter(|row| !row.answered)
    {
        send_fan_out(ctx, pending);
    }
    Ok(())
}

#[reducer]
pub fn reap_realm_fan_outs(ctx: &ReducerContext, reaper: RealmFanOutReaper) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    let rows = ctx.db.game_realm_fan_out();
    let lanes = ctx.db.game_realm_fan_out_lane();
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let expired: Vec<RealmFanOut> = rows.by_expiry().filter(i64::MIN..=now).collect();
    for row in expired {
        if row.answered {
            if let Some(mut lane) = lanes.world().find(row.world) {
                lane.kept = lane.kept.saturating_sub(kept_bytes(&row.fan_out));
                lanes.world().update(lane);
            }
        }
        rows.id().delete(row.id);
    }
    if rows.iter().next().is_none() {
        ctx.db.game_realm_fan_out_reaper().id().delete(reaper.id);
    }
    Ok(())
}

fn send_delivery(ctx: &ReducerContext, pending: RealmDelivery) {
    let world = current_world(ctx, &pending.delivery.recipient);
    if let Some(world) = world
        .filter(|_| ctx.timestamp.to_micros_since_unix_epoch() < pending.delivery.expires_micros)
    {
        let delivery = WorldDelivery {
            id: 0,
            database: remote::Identity(world),
            delivery_id: pending.id,
            delivery: encode(&pending.delivery),
        };
        match crate::peer::queue(ctx.db.game_world_delivery(), delivery) {
            Ok(_) => return,
            Err(oversized) => spacetimedb::log::error!("a Realm delivery is dropped: {oversized}"),
        }
    }
    ctx.db.game_realm_delivery().id().delete(pending.id);
}

#[reducer]
pub fn idc_world_delivery(
    ctx: &ReducerContext,
    delivery_id: u64,
    delivery: Vec<u8>,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let _ = delivery_id;
    let delivery: Delivery = bsatn::from_slice(&delivery).map_err(|error| error.to_string())?;
    if ctx.timestamp.to_micros_since_unix_epoch() >= delivery.expires_micros {
        return Ok(());
    }
    let recipient = delivery.recipient;
    let connection_id = ready(ctx, &recipient)?;
    if delivery
        .ignores
        .is_some_and(|speaker| super::chat::ignores(ctx, recipient.guid, speaker))
    {
        return Ok(());
    }
    for ReplyPacket { opcode, body } in delivery.packets {
        super::send_raw(ctx, connection_id, opcode, body, false);
    }
    Ok(())
}

#[reducer(on_result(game_world_delivery))]
pub fn world_delivery_answered(
    ctx: &ReducerContext,
    call: WorldDelivery,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    let pending = ctx.db.game_realm_delivery();
    if result.is_ok() {
        pending.id().delete(call.delivery_id);
    } else if pending.id().find(call.delivery_id).is_some() {
        // Retry only a refused call; an in-flight IDC may already have delivered its packets.
        ctx.db
            .game_realm_delivery_retry()
            .insert(RealmDeliveryRetry {
                id: 0,
                scheduled_at: (ctx.timestamp + TimeDuration::from_micros(DELIVERY_RETRY_MICROS))
                    .into(),
                delivery_id: call.delivery_id,
            });
    }
    Ok(())
}

#[reducer]
pub fn retry_realm_delivery(ctx: &ReducerContext, retry: RealmDeliveryRetry) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    if let Some(pending) = ctx.db.game_realm_delivery().id().find(retry.delivery_id) {
        send_delivery(ctx, pending);
    }
    Ok(())
}

#[reducer]
pub fn expire_realm_delivery(ctx: &ReducerContext, pending: RealmDelivery) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    ctx.db.game_realm_delivery().id().delete(pending.id);
    Ok(())
}

/// Builds the requests and Characters that `peer_call::fixture` uses to drive Realm communication
/// without World Sessions; a fixture Character `guid` has Account `guid` and connection `guid`.
#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture_parts {
    use super::{
        game_native_handoff, game_world_fan_out, reach as send_here, Command, FanOut,
        OnlineCharacter, Participant, ReplyPacket, Request, Whisper, Who, WorldFanOut,
    };
    use spacetimedb::{ReducerContext, Table};

    /// Sends one guild line of `speaker` to `first..first + count` on this World Shard.
    pub(in crate::native) fn fan_out(
        ctx: &ReducerContext,
        speaker: u64,
        first: u64,
        count: u32,
    ) -> usize {
        let line = lyracore_protocol::codec::build_realm_chat_line(
            lyracore_shared::chat::chat_kind::GUILD,
            speaker,
            0,
            0,
            String::new(),
            "x".repeat(255),
            0,
        )
        .expect("a guild line builds");
        let packet = lyracore_protocol::world::encode(
            &lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage::SMSG_MESSAGECHAT(
                Box::new(line),
            ),
        )
        .expect("a guild line encodes");
        send_here(
            ctx,
            0,
            &FanOut {
                recipients: (first..first + u64::from(count)).map(participant).collect(),
                packets: vec![ReplyPacket {
                    opcode: packet.opcode,
                    body: packet.body,
                }],
                ignores: Some(speaker),
                expires_micros: i64::MAX,
                sequence: 0,
                parkable: true,
            },
        )
    }

    /// Hands back the line of Fan-out `fan_out_id` for fixture Character `guid`.
    pub(in crate::native) fn hand_back(ctx: &ReducerContext, fan_out_id: u64, guid: u64) {
        super::hand_back(ctx, fan_out_id, participant(guid));
    }

    /// Records that a Transfer released fixture Character `guid`'s connection from here.
    pub(in crate::native) fn released(ctx: &ReducerContext, guid: u64) {
        super::released(
            ctx,
            spacetimedb::ConnectionId::from_u128(participant(guid).connection),
        );
    }

    /// Adopts fixture Character `guid`'s Handoff as a reaped Instance does, sending it on.
    pub(in crate::native) fn depart_at_adoption(ctx: &ReducerContext, guid: u64) {
        use crate::native::transfer::{game_native_transfer_pending, NativeTransferPending};
        let connection_id = spacetimedb::ConnectionId::from_u128(participant(guid).connection);
        ctx.db
            .game_native_transfer_pending()
            .insert(NativeTransferPending { connection_id });
        ctx.db
            .game_native_handoff()
            .connection_id()
            .delete(connection_id);
        super::adopted(ctx, guid, connection_id);
    }

    /// On the Realm Shard, sends one Realm Chat Line or Guild Event to fixture Character `guid`.
    pub(in crate::native) fn line(ctx: &ReducerContext, guid: u64, parkable: bool) {
        super::fan_out(
            ctx,
            vec![participant(guid)],
            vec![(0x96, b"fixture line".to_vec())],
            None,
            parkable,
        );
    }

    /// On the Realm Shard, sends one Realm Chat Line that never expires to `first..first + count`.
    pub(in crate::native) fn lasting_line(ctx: &ReducerContext, first: u64, count: u32) {
        super::fan_out_until(
            ctx,
            (first..first + u64::from(count)).map(participant).collect(),
            vec![(0x96, b"fixture line".to_vec())],
            None,
            true,
            i64::MAX,
        );
    }

    /// Gives fixture Characters `first..first + count` a Handoff that waits for adoption here.
    pub(in crate::native) fn await_adoption(ctx: &ReducerContext, first: u64, count: u32) {
        for guid in first..first + u64::from(count) {
            ctx.db
                .game_native_handoff()
                .insert(crate::native::handoff::NativeHandoff {
                    connection_id: spacetimedb::ConnectionId::from_u128(u128::from(guid)),
                    server_seed: 0,
                    account_id: guid,
                    client_seed: 0,
                    client_proof: Vec::new(),
                    character_guid: Some(guid),
                    world_port: false,
                    teleport_counter: 0,
                    transfer_id: 0,
                    transfer_source: None,
                });
        }
    }

    /// Queues a guild line Fan-out for `recipient` on `world` that expired a second ago.
    pub(in crate::native) fn expired(
        ctx: &ReducerContext,
        world: spacetimedb::Identity,
        recipient: u64,
    ) -> Result<(), String> {
        let fan_out = FanOut {
            recipients: vec![participant(recipient)],
            packets: vec![ReplyPacket {
                opcode: 0x96,
                body: b"expired".to_vec(),
            }],
            ignores: None,
            expires_micros: ctx.timestamp.to_micros_since_unix_epoch() - 1_000_000,
            sequence: 0,
            parkable: false,
        };
        crate::peer::queue(
            ctx.db.game_world_fan_out(),
            WorldFanOut {
                id: 0,
                database: crate::remote_bindings::peer::Identity(world),
                fan_out_id: 0,
                fan_out: super::encode(&fan_out),
            },
        )?;
        Ok(())
    }

    /// Gives fixture Characters an Account and a World Session in the world here.
    #[cfg(feature = "conformance_test_fixture")]
    pub(in crate::native) fn world_sessions(ctx: &ReducerContext, first: u64, count: u32) {
        use crate::native::debug::{
            game_native_conformance_connection, NativeConformanceConnection,
        };
        use crate::native::{
            game_native_player, game_native_world_connection, NativeActive, NativePlayer,
            NativeWorldConnection, NativeWorldState,
        };
        use crate::{game_account, Account};
        use spacetimedb::{ConnectionId, Table};
        for guid in first..first + u64::from(count) {
            let connection_id = ConnectionId::from_u128(u128::from(guid));
            ctx.db.game_account().insert(Account {
                id: guid,
                username: format!("FANOUT{guid}"),
                salt: Vec::new(),
                verifier: Vec::new(),
                identity: None,
                banned: false,
                alpha_test_tools: false,
                gm_level: 0,
            });
            ctx.db
                .game_native_world_connection()
                .insert(NativeWorldConnection {
                    connection_id,
                    server_seed: 0,
                    state: NativeWorldState::InWorld(NativeActive {
                        account_id: guid,
                        character_guid: guid,
                    }),
                    unavailable_notices: 0,
                    chat_flood: None,
                    who_until_micros: 0,
                    group_broadcasts: None,
                    addon_limit: None,
                    proven: None,
                });
            ctx.db.game_native_player().insert(NativePlayer {
                locale: 0,
                connection_id,
                character_guid: guid,
                account_id: guid,
                open_loot: 0,
                gossip_menu: None,
                teleport: None,
                teleport_counter: 0,
                zone_id: 0,
                gossip_root_menu_id: 0,
                teleport_started_micros: 0,
                teleport_origin: None,
                movement_orders: None,
                pending_spline: None,
                confirmed_speeds: None,
                movement_tail: None,
                current_banker_guid: 0,
                release_timer: false,
                next_save_micros: i64::MAX,
                cinematic_active: false,
                invisibility_rank: None,
                ack_due_micros: u64::MAX,
                latency_ms: 0,
            });
            ctx.db
                .game_native_conformance_connection()
                .insert(NativeConformanceConnection {
                    connection_id,
                    account_id: guid,
                    owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                });
        }
    }

    pub(in crate::native) fn participant(guid: u64) -> Participant {
        Participant {
            account_id: guid,
            connection: u128::from(guid),
            guid,
        }
    }

    pub(in crate::native) fn who(actor: u64) -> Request {
        Request {
            actor: participant(actor),
            command: Command::Who(Who {
                team: 0,
                min_level: 0,
                max_level: u8::MAX,
                name: String::new(),
                guild: String::new(),
                races: u32::MAX,
                classes: u32::MAX,
                zones: Vec::new(),
                search: Vec::new(),
            }),
        }
    }

    pub(in crate::native) fn whisper(
        actor: u64,
        target_name: String,
        mute: Option<i64>,
    ) -> super::Message {
        super::whisper_message(
            participant(actor),
            Whisper {
                speaker: crate::realm_chat::SpeakerFacts {
                    race: 1,
                    chat_tag: 0,
                },
                language: 7,
                message: "hello".into(),
                target_name,
            },
            mute,
        )
    }

    pub(in crate::native) fn crowd(guid: u64) -> OnlineCharacter {
        OnlineCharacter {
            participant: participant(guid),
            name: format!("Crowd{guid}"),
            guild: String::new(),
            race: 1,
            class: 1,
            level: 10,
            zone: 12,
            ignores_speaker: false,
            away_kind: 0,
            away_message: String::new(),
        }
    }
}

#[cfg(test)]
mod parked_line_tests {
    use super::{make_room, PARKED_BYTES, PARKED_LINES};

    // (sequence, id, bytes), with the id ten times the sequence.
    fn lines(sequences: impl IntoIterator<Item = u64>, bytes: u32) -> Vec<(u64, u64, u32)> {
        sequences
            .into_iter()
            .map(|sequence| (sequence, sequence * 10, bytes))
            .collect()
    }

    #[test]
    fn a_33rd_line_drops_the_lowest_sequence() {
        let full = lines(10..10 + PARKED_LINES as u64, 300);
        assert_eq!(make_room(full.clone(), 50, 300), Some(vec![100]));
        assert_eq!(make_room(full[..31].to_vec(), 50, 300), Some(vec![]));
        // A late line that ranks among the parked ones still drops the lowest.
        assert_eq!(make_room(full, 20, 300), Some(vec![100]));
    }

    #[test]
    fn a_late_line_older_than_every_parked_line_is_not_parked_and_drops_nothing() {
        let full = lines(10..10 + PARKED_LINES as u64, 300);
        assert_eq!(make_room(full, 5, 300), None);
    }

    #[test]
    fn past_32_kb_the_lowest_sequences_go_until_the_new_line_fits() {
        let parked = vec![(1, 10, 16 * 1024), (2, 20, 10 * 1024), (3, 30, 4 * 1024)];
        assert_eq!(make_room(parked.clone(), 9, 2 * 1024), Some(vec![]));
        assert_eq!(make_room(parked.clone(), 9, 2 * 1024 + 1), Some(vec![10]));
        assert_eq!(make_room(parked.clone(), 9, 20 * 1024), Some(vec![10, 20]));
        assert_eq!(make_room(parked, 0, 3 * 1024), None);
    }

    #[test]
    fn a_line_over_32_kb_alone_is_not_parked_and_drops_nothing() {
        assert_eq!(make_room(vec![(1, 10, 100)], 9, PARKED_BYTES + 1), None);
        assert_eq!(make_room(Vec::new(), 9, PARKED_BYTES), Some(vec![]));
    }
}

#[test]
fn a_world_query_carries_the_realm_viewers_rank_and_zone_language() {
    let actor = Participant {
        account_id: 11,
        connection: 7,
        guid: 19,
    };
    let command = Command::Who(Who {
        team: 0,
        min_level: 1,
        max_level: 60,
        name: String::new(),
        guild: String::new(),
        races: u32::MAX,
        classes: u32::MAX,
        zones: vec![12],
        search: vec!["Wald".into()],
    });
    let query = WhoQuery {
        call: WorldQueryCall {
            query_id: 5,
            request: Request { actor, command },
        },
        security: 3,
        locale: 3,
    };
    let bytes = bsatn::to_vec(&query).unwrap();
    let decoded: WhoQuery = peer_call::decode(&bytes).unwrap();
    assert_eq!(
        (
            decoded.call.request.actor.account_id,
            decoded.security,
            decoded.locale
        ),
        (11, 3, 3)
    );
    assert!(peer_call::decode::<WorldQueryCall>(&bytes).is_err());
}
