use std::collections::BTreeSet;

use lyracore_protocol::{
    codec,
    messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
};
use lyracore_shared::{faction::team_for_race, guild::event_kind};
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, ReducerContext, ScheduleAt, SpacetimeType, Table,
    TimeDuration,
};

use super::{
    directory,
    peer_call::{self, Answer as CallAnswer, Outcome},
    realm_party::{self, PartyCharacter},
    realm_shard::NativeAway,
    Rollback,
};
use crate::{
    guild::{
        self, game_guild, game_guild_event, game_guild_member, game_guild_rank, Guild, GuildMember,
        GuildRank,
    },
    native::peer_call::report::ReportKey,
    peer::{realm_shard, require_sender, world_shard},
    remote_bindings::peer as remote,
};

// In the outbox from before Peer Calls, opcode zero carries `.guild create` instead of client
// packet bytes.
const CREATE_FOR_LEADER: u32 = 0;

#[derive(SpacetimeType)]
pub struct Facts {
    pub(super) character: PartyCharacter,
    ignores: Vec<u64>,
    level: u8,
    zone: u32,
    logout_micros: i64,
}

#[table(accessor = game_guild_character)]
pub struct GuildCharacter {
    #[primary_key]
    pub guid: u64,
    pub facts: Facts,
    pub level: u8,
    pub zone: u32,
    pub logout_micros: i64,
}

#[table(
    accessor = game_guild_projection,
    index(accessor = replay_order, btree(columns = [guild_id, revision]))
)]
pub struct GuildProjection {
    #[primary_key]
    pub guild_id: u32,
    pub revision: u64,
}

#[table(
    accessor = game_guild_membership_projection,
    index(accessor = by_guild, btree(columns = [guild_id])),
    index(accessor = replay_order, btree(columns = [guid, revision]))
)]
pub struct GuildMembershipProjection {
    #[primary_key]
    pub guid: u64,
    pub revision: u64,
    pub guild_id: u32,
    pub member: Option<GuildMember>,
}

#[derive(SpacetimeType)]
pub struct Snapshot {
    guild_id: u32,
    guild: Option<Guild>,
    ranks: Vec<GuildRank>,
    members: Vec<GuildMember>,
}

#[derive(SpacetimeType)]
pub struct Update {
    revision: u64,
    guilds: Vec<Snapshot>,
    members: Vec<GuildMembershipProjection>,
}

pub(super) fn facts(ctx: &ReducerContext, character: PartyCharacter) -> Option<Facts> {
    use crate::chat::game_character_contact;
    use crate::package_account::game_package_account;
    let stored = crate::helpers::character_by_guid(ctx, character.guid)?;
    let stats = character
        .stats
        .as_ref()
        .map(|stats| stats.friend_online(character.class, 0));
    Some(Facts {
        level: stats.as_ref().map_or(stored.level, |stats| stats.level),
        zone: stats.as_ref().map_or(stored.zone_id, |stats| stats.zone_id),
        logout_micros: if !character.online
            && (character.connection != 0
                || ctx
                    .db
                    .game_package_account()
                    .account_id()
                    .find(character.account_id)
                    .is_some())
        {
            ctx.timestamp.to_micros_since_unix_epoch()
        } else {
            stored.last_logout_micros.min(i64::MAX as u64) as i64
        },
        ignores: ctx
            .db
            .game_character_contact()
            .by_owner()
            .filter(character.guid)
            .filter(|contact| contact.is_ignore)
            .map(|contact| contact.target_guid)
            .collect(),
        character,
    })
}

#[table(accessor = game_realm_guild_presence, outbox(remote::idc_realm_guild_presence))]
pub struct RealmGuildPresence {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub facts: Vec<u8>,
}

/// The guild part of a Character's facts: what `Facts` holds besides the Character.
#[derive(SpacetimeType, Clone)]
pub struct GuildFacts {
    ignores: Vec<u64>,
    level: u8,
    zone: u32,
    logout_micros: i64,
}

/// The guild facts of `character`, a Character this World Shard holds.
pub(super) fn guild_facts(ctx: &ReducerContext, character: &PartyCharacter) -> Option<GuildFacts> {
    let facts = facts(ctx, character.clone())?;
    Some(GuildFacts {
        ignores: facts.ignores,
        level: facts.level,
        zone: facts.zone,
        logout_micros: facts.logout_micros,
    })
}

#[cfg(feature = "package_test_fixture")]
pub(super) fn debug_guild_facts(level: u8) -> GuildFacts {
    GuildFacts {
        ignores: Vec::new(),
        level,
        zone: 0,
        logout_micros: 0,
    }
}

pub(super) fn with_character(character: PartyCharacter, guild: GuildFacts) -> Facts {
    Facts {
        character,
        ignores: guild.ignores,
        level: guild.level,
        zone: guild.zone,
        logout_micros: guild.logout_micros,
    }
}

/// The facts a guild command of Character `guid` carries, online or not.
pub(super) fn command_facts(ctx: &ReducerContext, guid: u64) -> Result<Facts, String> {
    let character = realm_party::facts(ctx, guid, true)
        .or_else(|| {
            let character = crate::helpers::character_by_guid(ctx, guid)?;
            Some(PartyCharacter {
                guid,
                account_id: character.account_id,
                connection: 0,
                world: ctx.database_identity(),
                name: character.name,
                race: character.race,
                class: character.class,
                chat_tag: 0,
                identity: crate::tables::RETIRED_OWNER_IDENTITY,
                online: false,
                stats: None,
                revision: directory::revision(ctx),
            })
        })
        .ok_or("Character is not owned here")?;
    facts(ctx, character).ok_or_else(|| "Character is not owned here".into())
}

// A command goes only to a Realm Shard that is a Peer Shard: one to another Shard could wait in
// the outbox, with a guild transaction's copper held, until that Shard came back.
pub(super) fn send(ctx: &ReducerContext, message: &Message) -> Result<(), String> {
    let realm = realm_shard(ctx)
        .filter(|realm| crate::peer::is_peer(ctx, *realm))
        .ok_or("World Shard has no Realm Shard")?;
    peer_call::try_send(ctx, realm, message)?;
    Ok(())
}

fn current(ctx: &ReducerContext, facts: &Facts) -> bool {
    facts.character.world == ctx.sender()
        && realm_party::current(ctx, &facts.character) == Some(ctx.sender())
}

/// Why a report can be stale after a Transfer: docs/architecture.md, "Groups across World Shards".
pub(super) fn counts_online(ctx: &ReducerContext, character: &PartyCharacter) -> bool {
    realm_party::counts_online(
        character.online,
        character.world,
        realm_party::current(ctx, character),
    )
}

fn store_character(ctx: &ReducerContext, facts: Facts) -> bool {
    let table = ctx.db.game_guild_character();
    let guid = facts.character.guid;
    let previous = table.guid().find(guid);
    if previous
        .as_ref()
        .is_some_and(|old| old.facts.character.revision >= facts.character.revision)
    {
        return false;
    }
    let changed = previous.as_ref().is_none_or(|old| {
        old.facts.character.online != facts.character.online
            || old.facts.character.connection != facts.character.connection
    });
    directory::observe_revision(ctx, facts.character.revision);
    table.guid().delete(guid);
    table.insert(GuildCharacter {
        guid,
        level: facts.level,
        zone: facts.zone,
        logout_micros: facts.logout_micros,
        facts,
    });
    changed
}

#[reducer]
pub fn idc_realm_guild_presence(ctx: &ReducerContext, facts: Vec<u8>) -> Result<(), String> {
    directory::require_world(ctx)?;
    let facts: Facts = bsatn::from_slice(&facts).map_err(|error| error.to_string())?;
    if admit_presence(ctx, &facts)? {
        record_presence(ctx, facts)?;
    }
    Ok(())
}

/// Refuses guild presence of a Character that the calling World Shard does not hold; false when an
/// old World Session's offline report must not sign off the Character's newer one.
pub(super) fn admit_presence(ctx: &ReducerContext, facts: &Facts) -> Result<bool, String> {
    use super::directory::game_character_directory;
    let character = &facts.character;
    let entry = ctx
        .db
        .game_character_directory()
        .guid()
        .find(character.guid)
        .ok_or("Character is not in the directory")?;
    if entry.world != ctx.sender()
        || character.world != ctx.sender()
        || entry.account_id != character.account_id
        || (character.online && !current(ctx, facts))
    {
        return Err("World Shard does not hold this Character".into());
    }
    if !character.online {
        use super::realm_shard::game_native_away;
        if ctx
            .db
            .game_native_away()
            .account_id()
            .find(character.account_id)
            .is_some_and(|away| {
                away.character_guid == character.guid
                    && away.connection_id.to_u128() != character.connection
            })
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Stores guild presence facts; true when they are the Character's first or change its online state
/// or World Session. Such facts sign a guild member on or off and republish its guild.
pub(super) fn record_presence(ctx: &ReducerContext, facts: Facts) -> Result<bool, String> {
    let character = &facts.character;
    let (guid, online, account, name) = (
        character.guid,
        character.online,
        character.account_id,
        character.name.clone(),
    );
    let changed = store_character(ctx, facts);
    let Some(member) = guild::member(ctx, guid) else {
        return Ok(changed);
    };
    if changed {
        let op = if online {
            guild::GuildOp::SignOn { actor_name: name }
        } else {
            guild::GuildOp::SignOff
        };
        guild::apply_op(ctx, guid, account, op).map_err(|error| error.as_tag().to_string())?;
        if online {
            if let Some(guild) = ctx.db.game_guild().guild_id().find(member.guild_id) {
                let packet = codec::build_guild_event_raw(event_kind::MOTD, &[guild.motd], 0);
                deliver(ctx, guid, vec![packet], None);
            }
        }
        publish(ctx, BTreeSet::from([member.guild_id]));
    }
    Ok(changed)
}

/// The World Shard whose guild facts of Character `guid` the Realm Shard last stored.
pub(super) fn reported_world(ctx: &ReducerContext, guid: u64) -> Option<spacetimedb::Identity> {
    let row = ctx.db.game_guild_character().guid().find(guid)?;
    Some(row.facts.character.world)
}

/// Signs a member off when its away World Session ends while its guild row still says online.
pub(super) fn away_ended(ctx: &ReducerContext, away: &NativeAway) {
    let Some(row) = ctx
        .db
        .game_guild_character()
        .guid()
        .find(away.character_guid)
    else {
        return;
    };
    let mut facts = row.facts;
    if !facts.character.online || facts.character.connection != away.connection_id.to_u128() {
        return;
    }
    facts.character.online = false;
    facts.character.stats = None;
    facts.character.revision = directory::revision(ctx);
    facts.logout_micros = ctx.timestamp.to_micros_since_unix_epoch();
    if let Err(error) = record_presence(ctx, facts) {
        spacetimedb::log::warn!("guild sign-off of {}: {error}", away.character_guid);
    }
}

#[table(accessor = game_realm_guild_command, outbox(remote::idc_realm_guild_command))]
pub struct RealmGuildCommand {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub facts: Vec<u8>,
    pub opcode: u32,
    pub body: Vec<u8>,
}

/// Peer Call kind 8: a guild or petition command, from a Character's World Shard to the Realm
/// Shard. Nothing is resent but a charter's Close and Reconcile; see
/// `docs/architecture.md#peer-calls`.
#[derive(SpacetimeType)]
pub(crate) enum Message {
    /// A client guild or petition packet.
    Command(CommandCall),
    /// The GM command `.guild create`.
    Create(CreateCall),
    /// One step of a guild transaction.
    Transaction(TransactionCall),
}

/// `body` holds the client packet's wire bytes after its opcode.
#[derive(SpacetimeType)]
pub(crate) struct CommandCall {
    pub facts: Facts,
    pub opcode: u32,
    pub body: Vec<u8>,
}

/// `leader` is the name the GM typed; without one, `target` is the GM's selection.
#[derive(SpacetimeType)]
pub(crate) struct CreateCall {
    pub facts: Facts,
    pub leader: Option<String>,
    pub target: u64,
    pub name: String,
}

/// `id` matches the World Shard's `game_guild_transaction` row; a Verify has none and carries 0.
#[derive(SpacetimeType)]
pub(crate) struct TransactionCall {
    pub facts: Facts,
    pub id: u64,
    pub operation: super::realm_petition::Operation,
}

impl Message {
    fn facts(&self) -> &Facts {
        match self {
            Self::Command(call) => &call.facts,
            Self::Create(call) => &call.facts,
            Self::Transaction(call) => &call.facts,
        }
    }
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Guild;

    fn subject(&self) -> String {
        let guid = self.facts().character.guid;
        match self {
            Self::Command(call) => format!("guild command {} of Character {guid}", call.opcode),
            Self::Create(_) => format!("guild creation by Character {guid}"),
            Self::Transaction(call) => {
                format!("guild transaction {} of Character {guid}", call.id)
            }
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    directory::require_world(ctx)?;
    match message {
        Message::Command(call) => run(ctx, call.facts, Work::Command(call.opcode, call.body)),
        Message::Create(call) => run(
            ctx,
            call.facts,
            Work::Create(call.leader, call.target, call.name),
        ),
        Message::Transaction(call) => run(ctx, call.facts, Work::Transaction(call.operation)),
    }
}

pub(super) fn answered(
    ctx: &ReducerContext,
    target: spacetimedb::Identity,
    message: Message,
    outcome: Outcome,
) -> CallAnswer {
    match message {
        Message::Transaction(call) => super::realm_petition::answered(ctx, target, call, outcome),
        Message::Command(CommandCall { facts, .. }) | Message::Create(CreateCall { facts, .. }) => {
            let error = match outcome {
                Outcome::Accepted => return CallAnswer::Settled,
                Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
                Outcome::Abandoned(abandonment) => abandonment.reason("not a Peer Shard"),
            };
            refused(ctx, &facts, &error);
            CallAnswer::Settled
        }
    }
}

fn refused(ctx: &ReducerContext, facts: &Facts, error: &str) {
    let connection = ConnectionId::from_u128(facts.character.connection);
    if super::rollback::connection_holds(ctx, connection, facts.character.guid) {
        super::rollback::replay_refusal(ctx, connection, error, unavailable());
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
    if has_local_guilds(ctx) {
        return Err(Rollback::reply(
            unavailable(),
            "this World Shard holds guilds from before its Shard role",
        ));
    }
    let character = realm_party::facts(ctx, guid, true).ok_or("Character is not in world")?;
    if character.connection != connection.to_u128() {
        return Err("World Session changed".into());
    }
    let (opcode, body) = realm_party::client_frame(message)?;
    send(
        ctx,
        &Message::Command(CommandCall {
            facts: facts(ctx, character).ok_or("Character is not owned here")?,
            opcode,
            body,
        }),
    )?;
    Ok(true)
}

fn invitee(ctx: &ReducerContext, actor: u64, name: &str) -> Option<super::guild::Invitee> {
    let characters = ctx.db.game_guild_character();
    let mut matches = characters.iter().filter(|row| {
        let character = &row.facts.character;
        character.name.eq_ignore_ascii_case(name) && counts_online(ctx, character)
    });
    let target = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    invitee_by_guid(ctx, actor, target.guid)
}

pub(super) fn invitee_by_guid(
    ctx: &ReducerContext,
    actor: u64,
    guid: u64,
) -> Option<super::guild::Invitee> {
    let target = ctx.db.game_guild_character().guid().find(guid)?;
    let character = &target.facts.character;
    if !counts_online(ctx, character) {
        return None;
    }
    Some(super::guild::Invitee {
        guid: target.guid,
        name: target.facts.character.name,
        team: team_for_race(target.facts.character.race),
        ignores_actor: target.facts.ignores.contains(&actor),
    })
}

enum Work {
    Command(u32, Vec<u8>),
    Create(Option<String>, u64, String),
    Transaction(super::realm_petition::Operation),
}

#[reducer]
pub fn idc_realm_guild_command(
    ctx: &ReducerContext,
    facts: Vec<u8>,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), String> {
    directory::require_world(ctx)?;
    let facts: Facts = peer_call::decode(&facts)?;
    let work = match opcode {
        super::realm_petition::TRANSACTION => Work::Transaction(peer_call::decode(&body)?),
        CREATE_FOR_LEADER => {
            let (leader, target, name) = peer_call::decode(&body)?;
            Work::Create(leader, target, name)
        }
        _ => Work::Command(opcode, body),
    };
    run(ctx, facts, work)
}

fn run(ctx: &ReducerContext, facts: Facts, work: Work) -> Result<(), String> {
    let background = matches!(&work, Work::Transaction(operation) if operation.background());
    if background {
        use directory::game_character_directory;
        if facts.character.world != ctx.sender()
            || ctx
                .db
                .game_character_directory()
                .guid()
                .find(facts.character.guid)
                .is_none_or(|entry| {
                    entry.world != ctx.sender() || entry.account_id != facts.character.account_id
                })
        {
            return Err("World Shard does not hold this Character".into());
        }
    } else if !current(ctx, &facts) || !facts.character.online {
        return Err("World Session changed".into());
    }
    let actor = super::guild::Actor {
        guid: facts.character.guid,
        account_id: facts.character.account_id,
        name: facts.character.name.clone(),
        team: team_for_race(facts.character.race),
    };
    if facts.character.online && current(ctx, &facts) {
        record_presence(ctx, facts)?;
    }
    let mut guilds: BTreeSet<_> = guild::member(ctx, actor.guid)
        .map(|member| member.guild_id)
        .into_iter()
        .collect();
    let mark = ctx
        .db
        .game_guild_event()
        .iter()
        .map(|event| event.id)
        .max()
        .unwrap_or(0);
    let reply = match work {
        Work::Transaction(operation) => super::realm_petition::apply(ctx, &actor, operation)
            .map_err(Rollback::into_reducer_error)?,
        Work::Create(leader, target, name) => {
            let leader =
                create(ctx, &actor, leader, target, name).map_err(Rollback::into_reducer_error)?;
            guilds.extend(guild::member(ctx, leader).map(|member| member.guild_id));
            None
        }
        Work::Command(opcode, body) => {
            let message = lyracore_protocol::world::decode(opcode, &body)
                .map_err(|error| error.to_string())?;
            if super::realm_petition::is_request(&message) {
                super::realm_petition::request(ctx, &actor, message)
                    .map_err(Rollback::into_reducer_error)?
            } else {
                let request = super::guild::GuildRequest::of(&message)
                    .ok_or("opcode is not a guild request")?;
                super::guild::request(
                    ctx,
                    &actor,
                    crate::auth::gm_level(ctx, actor.account_id),
                    request,
                    |name| invitee(ctx, actor.guid, name),
                )
                .map_err(Rollback::into_reducer_error)?
            }
        }
    };
    guilds.extend(guild::member(ctx, actor.guid).map(|member| member.guild_id));
    guilds.extend(
        ctx.db
            .game_guild_event()
            .iter()
            .filter(|event| event.id > mark)
            .map(|event| event.guild_id),
    );
    publish(ctx, guilds);
    if let Some(reply) = reply {
        let packet = lyracore_protocol::world::encode(&reply).map_err(|error| error.to_string())?;
        deliver(ctx, actor.guid, vec![(packet.opcode, packet.body)], None);
    }
    Ok(())
}

// Never fails on the stored call: a result reducer that fails loses it.
#[reducer(on_result(game_realm_guild_command))]
pub fn realm_guild_command_answered(
    ctx: &ReducerContext,
    call: RealmGuildCommand,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    realm_guild_command_result(ctx, call, result);
    Ok(())
}

fn realm_guild_command_result(
    ctx: &ReducerContext,
    call: RealmGuildCommand,
    result: Result<(), String>,
) {
    let facts: Facts = match peer_call::decode(&call.facts) {
        Ok(facts) => facts,
        Err(error) => {
            spacetimedb::log::error!("guild command {} is unreadable: {error}", call.id);
            return;
        }
    };
    if call.opcode == super::realm_petition::TRANSACTION {
        super::realm_petition::answered_before_calls(ctx, &call, facts, result);
        return;
    }
    if let Err(error) = result {
        refused(ctx, &facts, &error);
    }
}

pub(super) fn unavailable() -> ServerOpcodeMessage {
    super::rollback::unavailable("Guild")
}

#[table(accessor = game_world_guild_update, outbox(remote::idc_world_guild_update))]
pub struct WorldGuildUpdate {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub update: Vec<u8>,
}

/// The guild part of a Peer Report. Memberships travel as their own keys.
#[derive(SpacetimeType)]
pub struct GuildReport {
    guild_id: u32,
    guild: Option<Guild>,
    ranks: Vec<GuildRank>,
}

pub(super) fn publish(ctx: &ReducerContext, guilds: BTreeSet<u32>) {
    let guilds: Vec<_> = guilds.into_iter().filter(|id| *id != 0).collect();
    if guilds.is_empty() {
        return;
    }
    let revision = directory::revision(ctx);
    for guild_id in &guilds {
        let projections = ctx.db.game_guild_projection();
        projections.guild_id().delete(guild_id);
        projections.insert(GuildProjection {
            guild_id: *guild_id,
            revision,
        });
    }
    let keys: Vec<_> = guilds.into_iter().map(ReportKey::Guild).collect();
    super::realm_report::changed(ctx, &keys);
}

pub(super) fn reported_guilds(ctx: &ReducerContext, guilds: &[u32]) -> Vec<GuildReport> {
    guilds
        .iter()
        .map(|&guild_id| GuildReport {
            guild_id,
            guild: ctx.db.game_guild().guild_id().find(guild_id),
            ranks: guild::ranks(ctx, guild_id),
        })
        .collect()
}

pub(super) fn reported_memberships(
    ctx: &ReducerContext,
    guids: &[u64],
) -> Vec<GuildMembershipProjection> {
    let records = ctx.db.game_guild_membership_projection();
    guids
        .iter()
        .filter_map(|guid| records.guid().find(guid))
        .collect()
}

/// Projects a report's guilds and memberships. A guild whose id or name belongs to a guild from
/// before the Shard role is skipped and logged, as is a membership in or out of such a guild.
pub(super) fn project_report(
    ctx: &ReducerContext,
    revision: u64,
    guilds: Vec<GuildReport>,
    memberships: Vec<GuildMembershipProjection>,
) {
    for report in guilds {
        let guild_id = report.guild_id;
        let snapshot = Snapshot {
            guild_id,
            guild: report.guild,
            ranks: report.ranks,
            members: Vec::new(),
        };
        if let Err(error) = project(ctx, snapshot, revision) {
            spacetimedb::log::warn!("guild {guild_id} is not projected: {error}");
        }
    }
    for member in memberships {
        project_member(ctx, member);
    }
}

#[reducer]
pub fn idc_world_guild_update(ctx: &ReducerContext, update: Vec<u8>) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let update: Update = bsatn::from_slice(&update).map_err(|error| error.to_string())?;
    directory::observe_revision(ctx, update.revision);
    for snapshot in update.guilds {
        project(ctx, snapshot, update.revision)?;
    }
    for member in update.members {
        project_member(ctx, member);
    }
    Ok(())
}

fn project(ctx: &ReducerContext, snapshot: Snapshot, revision: u64) -> Result<(), String> {
    let projections = ctx.db.game_guild_projection();
    if projections
        .guild_id()
        .find(snapshot.guild_id)
        .is_some_and(|old| old.revision >= revision)
    {
        return Ok(());
    }
    if is_local(ctx, snapshot.guild_id) {
        return Err("projection conflicts with a guild from before the Shard role".into());
    }
    if let Some(holder) = (snapshot.guild.as_ref())
        .and_then(|guild| ctx.db.game_guild().name_key().find(&guild.name_key))
        .filter(|holder| holder.guild_id != snapshot.guild_id)
    {
        if is_local(ctx, holder.guild_id) {
            return Err("projection's name belongs to a guild from before the Shard role".into());
        }
        if projections
            .guild_id()
            .find(holder.guild_id)
            .is_some_and(|held| held.revision > revision)
        {
            // An older snapshot from before Peer Reports; the guild's newer state follows on the
            // report lane, so a refusal would only resend it every second.
            spacetimedb::log::warn!(
                "guild {} is not projected: its name belongs to the newer projection of guild {}",
                snapshot.guild_id,
                holder.guild_id
            );
            return Ok(());
        }
        // The holder's projection is not newer than this one, so the Realm Shard renamed or
        // disbanded the holder since it was projected; its own projection follows.
        ctx.db.game_guild().guild_id().delete(holder.guild_id);
    }
    ctx.db.game_guild().guild_id().delete(snapshot.guild_id);
    if let Some(guild) = snapshot.guild {
        ctx.db
            .game_guild()
            .try_insert(guild)
            .map_err(|error| error.to_string())?;
    }
    ctx.db
        .game_guild_rank()
        .by_guild()
        .delete(snapshot.guild_id);
    for rank in snapshot.ranks {
        ctx.db
            .game_guild_rank()
            .try_insert(GuildRank {
                id: (u64::from(rank.guild_id) << 32) | (u64::from(rank.rank_id) + 1),
                ..rank
            })
            .map_err(|error| error.to_string())?;
    }
    projections.guild_id().delete(snapshot.guild_id);
    projections.insert(GuildProjection {
        guild_id: snapshot.guild_id,
        revision,
    });
    Ok(())
}

pub(super) fn deliver(
    ctx: &ReducerContext,
    guid: u64,
    packets: Vec<(u16, Vec<u8>)>,
    ignore: Option<u64>,
) {
    if let Some(recipient) = online_participant(ctx, guid) {
        super::realm_communication::deliver(ctx, recipient, packets, ignore);
    }
}

fn online_participant(
    ctx: &ReducerContext,
    guid: u64,
) -> Option<super::realm_communication::Participant> {
    let character = ctx
        .db
        .game_guild_character()
        .guid()
        .find(guid)?
        .facts
        .character;
    counts_online(ctx, &character).then_some(super::realm_communication::Participant {
        account_id: character.account_id,
        connection: character.connection,
        guid,
    })
}

pub(super) fn event(ctx: &ReducerContext, event: &guild::GuildEvent) -> bool {
    if world_shard(ctx).is_none() {
        return false;
    }
    if event_kind::is_petition(event.kind) {
        if let Some(packet) = super::petition::event_packet(ctx, event) {
            let packet = super::bounded(packet);
            deliver(
                ctx,
                event.recipient_guid,
                vec![(packet.opcode, packet.body)],
                None,
            );
        }
        return true;
    }
    let recipients: Vec<_> = if event.recipient_guid != 0 {
        vec![event.recipient_guid]
    } else {
        ctx.db
            .game_guild_member()
            .by_guild()
            .filter(event.guild_id)
            .filter(|member| {
                event.kind != event_kind::SIGNED_ON || member.character_guid != event.subject_guid
            })
            .map(|member| member.character_guid)
            .collect()
    };
    if event.recipient_guid == 0
        && !matches!(
            event.kind,
            event_kind::ROSTER_REFRESH
                | event_kind::ROSTER_TO_ACTOR
                | event_kind::TABARD_CHANGED
                | event_kind::INVITE
                | event_kind::DECLINE
        )
    {
        let packet = codec::build_guild_event_raw(event.kind, &event.strings, event.subject_guid);
        let recipients = recipients
            .into_iter()
            .filter_map(|guid| online_participant(ctx, guid))
            .collect();
        super::realm_communication::fan_out(ctx, recipients, vec![packet], None, false);
        return true;
    }
    for guid in recipients {
        let mut packets = Vec::new();
        if matches!(
            event.kind,
            event_kind::ROSTER_REFRESH | event_kind::ROSTER_TO_ACTOR
        ) {
            if event.kind == event_kind::ROSTER_REFRESH && guid == event.subject_guid {
                if let Some(guild) = super::guild::view(ctx, event.guild_id) {
                    let packet = super::bounded(ServerOpcodeMessage::SMSG_GUILD_QUERY_RESPONSE(
                        Box::new(codec::build_guild_query_response(&guild)),
                    ));
                    packets.push((packet.opcode, packet.body));
                }
            }
            if let Some(member) =
                guild::member(ctx, guid).filter(|member| member.guild_id == event.guild_id)
            {
                if let Some(packet) = super::guild::roster(ctx, event.guild_id, member.rank_id) {
                    let packet = super::bounded(packet);
                    packets.push((packet.opcode, packet.body));
                }
            }
        } else if event.kind == event_kind::TABARD_CHANGED {
            if let Some(guild) = super::guild::view(ctx, event.guild_id) {
                let packet = super::bounded(ServerOpcodeMessage::SMSG_GUILD_QUERY_RESPONSE(
                    Box::new(codec::build_guild_query_response(&guild)),
                ));
                packets.push((packet.opcode, packet.body));
            }
        } else if event.kind == event_kind::INVITE {
            let packet = super::bounded(ServerOpcodeMessage::SMSG_GUILD_INVITE(Box::new(
                codec::build_guild_invite(
                    event.strings.first().cloned().unwrap_or_default(),
                    event.strings.get(1).cloned().unwrap_or_default(),
                ),
            )));
            packets.push((packet.opcode, packet.body));
        } else if event.kind == event_kind::DECLINE {
            packets.push(codec::build_guild_decline_raw(
                event.strings.first().map_or("", String::as_str),
            ));
        } else {
            packets.push(codec::build_guild_event_raw(
                event.kind,
                &event.strings,
                event.subject_guid,
            ));
        }
        let ignore = if event.kind == event_kind::INVITE {
            use crate::guild::membership::game_guild_invite;
            ctx.db
                .game_guild_invite()
                .target_guid()
                .find(guid)
                .map(|invite| invite.inviter_guid)
        } else {
            None
        };
        deliver(ctx, guid, packets, ignore);
    }
    true
}

pub(super) fn roster_line(ctx: &ReducerContext, line: &mut codec::GuildRosterLine) {
    let Some(row) = ctx.db.game_guild_character().guid().find(line.guid) else {
        return;
    };
    let character = row.facts.character;
    line.name = character.name.clone();
    line.level = row.level;
    line.zone_id = row.zone;
    line.class = character.class;
    line.days_offline = if counts_online(ctx, &character) {
        None
    } else {
        Some(if row.logout_micros == 0 {
            0.0
        } else {
            ctx.timestamp
                .to_micros_since_unix_epoch()
                .saturating_sub(row.logout_micros)
                .max(0) as f32
                / 86_400_000_000.0
        })
    };
}

pub(super) fn deleted(ctx: &ReducerContext, guid: u64) {
    let guilds = guild::member(ctx, guid)
        .map(|member| member.guild_id)
        .into_iter()
        .collect();
    guild::forget_deleted_character(ctx, guid);
    publish(ctx, guilds);
    ctx.db.game_guild_character().guid().delete(guid);
}

#[table(accessor = game_guild_projection_retry, scheduled(retry_guild_projection))]
pub struct GuildProjectionRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: WorldGuildUpdate,
}

crate::outside_table_catalog!(
    game_guild_character,
    game_guild_projection,
    game_guild_membership_projection,
    game_realm_guild_presence,
    game_realm_guild_command,
    game_world_guild_update,
    game_guild_projection_retry
);
crate::virtual_clock_exempt!(game_guild_projection_retry);

#[reducer(on_result(game_world_guild_update))]
pub fn world_guild_update_answered(
    ctx: &ReducerContext,
    call: WorldGuildUpdate,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    world_guild_update_result(ctx, call, result);
    Ok(())
}

fn world_guild_update_result(
    ctx: &ReducerContext,
    call: WorldGuildUpdate,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        spacetimedb::log::warn!("Guild projection to {} waits: {error}", call.database.0);
        ctx.db
            .game_guild_projection_retry()
            .insert(GuildProjectionRetry {
                id: 0,
                scheduled_at: (ctx.timestamp + TimeDuration::from_micros(1_000_000)).into(),
                call,
            });
    }
}

#[reducer]
pub fn retry_guild_projection(ctx: &ReducerContext, retry: GuildProjectionRetry) {
    if crate::time::scheduler_authorized(ctx) && crate::peer::is_peer(ctx, retry.call.database.0) {
        let row = WorldGuildUpdate {
            id: 0,
            ..retry.call
        };
        // A Peer Report carries the current guilds, so dropping this older snapshot loses nothing.
        if let Err(too_large) = crate::peer::queue(ctx.db.game_world_guild_update(), row) {
            spacetimedb::log::error!("guild snapshot not resent: {too_large}");
        }
    }
}

#[reducer]
pub fn operator_report_realm_guilds(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if world_shard(ctx).is_none() {
        return Err("guild replay requires a Realm Shard".into());
    }
    let mut ids: BTreeSet<_> = ctx
        .db
        .game_guild()
        .iter()
        .map(|guild| guild.guild_id)
        .collect();
    ids.extend(
        ctx.db
            .game_guild_projection()
            .iter()
            .map(|guild| guild.guild_id),
    );
    let keys: Vec<_> = (ids.iter().copied().map(ReportKey::Guild))
        .chain(
            (ctx.db.game_guild_membership_projection().iter())
                .map(|record| ReportKey::GuildMembership(record.guid)),
        )
        .collect();
    publish(ctx, ids);
    super::realm_report::changed_afresh(ctx, &keys);
    Ok(())
}

pub(crate) fn has_local_guilds(ctx: &ReducerContext) -> bool {
    ctx.db.game_guild().iter().any(|guild| {
        ctx.db
            .game_guild_projection()
            .guild_id()
            .find(guild.guild_id)
            .is_none()
    })
}

fn gm_refusal(cause: impl Into<String>) -> Rollback {
    let cause = cause.into();
    Rollback::reply(
        ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
            cause.clone(),
        ))),
        cause,
    )
}

pub(super) fn dot_command(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    text: &str,
) -> Result<(), Rollback> {
    if has_local_guilds(ctx) {
        return Err(gm_refusal(
            "this World Shard holds guilds from before its Shard role",
        ));
    }
    let (leader, name) = super::guild::parse_create(text)
        .ok_or_else(|| gm_refusal("usage: .guild create [<leader>] \"<name>\""))?;
    let character = realm_party::facts(ctx, actor.guid, true).ok_or("Character is not in world")?;
    send(
        ctx,
        &Message::Create(CreateCall {
            facts: facts(ctx, character).ok_or("Character is not owned here")?,
            leader: leader.map(str::to_owned),
            target: actor.target_guid,
            name: name.to_string(),
        }),
    )?;
    Ok(())
}

// The leader is the named Character, or without a name the GM's selection, or the GM with none, and
// must be online, as vmangos's `ExtractPlayerTarget` finds only an online player (a Package
// Character online by its Package counts).
fn create(
    ctx: &ReducerContext,
    actor: &super::guild::Actor,
    name: Option<String>,
    target: u64,
    guild_name: String,
) -> Result<u64, Rollback> {
    use super::directory::game_character_profile;
    let gm_level = crate::auth::gm_level(ctx, actor.account_id);
    if gm_level == 0 {
        return Err(gm_refusal("permission denied"));
    }
    let profiles = ctx.db.game_character_profile();
    let leader = if let Some(name) = name {
        let mut found = profiles
            .iter()
            .filter(|profile| !profile.deleted && profile.name.eq_ignore_ascii_case(&name));
        let leader = found
            .next()
            .filter(|leader| realm_party::online(ctx, leader.guid))
            .ok_or_else(|| gm_refusal(format!("no player named {name}")))?;
        if found.next().is_some() {
            return Err(gm_refusal("Character name is ambiguous"));
        }
        Some(super::guild::Actor {
            guid: leader.guid,
            account_id: leader.account_id,
            name: leader.name,
            team: team_for_race(leader.race),
        })
    } else if target == 0 || target == actor.guid {
        None
    } else {
        let leader = profiles
            .guid()
            .find(target)
            .filter(|profile| !profile.deleted && realm_party::online(ctx, profile.guid))
            .ok_or_else(|| gm_refusal("no player selected"))?;
        Some(super::guild::Actor {
            guid: leader.guid,
            account_id: leader.account_id,
            name: leader.name,
            team: team_for_race(leader.race),
        })
    };
    let leader = leader.as_ref().unwrap_or(actor);
    let guid = leader.guid;
    guild::apply_op(
        ctx,
        actor.guid,
        actor.account_id,
        guild::GuildOp::GmCreate(guild::GuildGmCreate {
            leader_guid: guid,
            leader_name: leader.name.clone(),
            leader_team: leader.team,
            leader_realm_account: leader.account_id,
            gm_level,
            name: guild_name,
        }),
    )
    .map_err(|refusal| gm_refusal(refusal.as_tag()))?;
    Ok(guid)
}

pub(crate) fn member_changed(ctx: &ReducerContext, guid: u64) {
    if world_shard(ctx).is_none() {
        return;
    }
    let records = ctx.db.game_guild_membership_projection();
    let member = guild::member(ctx, guid);
    let guild_id = member
        .as_ref()
        .map(|member| member.guild_id)
        .or_else(|| records.guid().find(guid).map(|record| record.guild_id))
        .unwrap_or(0);
    records.guid().delete(guid);
    records.insert(GuildMembershipProjection {
        guid,
        revision: directory::revision(ctx),
        guild_id,
        member,
    });
    super::realm_report::changed(ctx, &[ReportKey::GuildMembership(guid)]);
}

/// Whether `guild_id` names a guild this World Shard held before its Shard role.
fn is_local(ctx: &ReducerContext, guild_id: u32) -> bool {
    ctx.db.game_guild().guild_id().find(guild_id).is_some()
        && ctx
            .db
            .game_guild_projection()
            .guild_id()
            .find(guild_id)
            .is_none()
}

fn project_member(ctx: &ReducerContext, record: GuildMembershipProjection) {
    let guid = record.guid;
    if is_local(ctx, record.guild_id)
        || guild::member(ctx, guid).is_some_and(|member| is_local(ctx, member.guild_id))
    {
        spacetimedb::log::warn!(
            "membership of {guid} in guild {} is not projected: it involves a guild from before \
             the Shard role",
            record.guild_id
        );
        return;
    }
    let records = ctx.db.game_guild_membership_projection();
    if records
        .guid()
        .find(record.guid)
        .is_some_and(|old| old.revision >= record.revision)
    {
        return;
    }
    records.guid().delete(guid);
    records.insert(record);
    let record = records
        .guid()
        .find(guid)
        .expect("membership revision was inserted");
    match record.member {
        Some(member) if guild::member(ctx, guid).is_some() => {
            member.update(ctx);
        }
        Some(member) => {
            member.insert(ctx);
        }
        None => GuildMember::delete(ctx, guid),
    }
}
