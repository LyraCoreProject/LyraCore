#![cfg(feature = "package_test_fixture")]

use spacetimedb::{reducer, table, Identity, ReducerContext, Table};

use super::report::ReportKey;

use super::{
    game_peer_call, package_creation, package_guild, package_relocation, remote, CallKind, PeerCall,
};

/// While a row exists, this Shard answers every Peer Call as Undelivered, as an older Module would.
#[table(accessor = game_debug_peer_call_outage)]
pub struct PeerCallOutage {
    #[primary_key]
    pub id: u8,
}

crate::outside_table_catalog!(game_debug_peer_call_outage);

pub(in crate::native) fn outage(ctx: &ReducerContext) -> bool {
    ctx.db.game_debug_peer_call_outage().id().find(0).is_some()
}

/// A Peer Call kind this Shard answers as unknown, as a Shard on a Module without it does.
#[table(accessor = game_debug_unknown_peer_call_kind)]
pub struct UnknownPeerCallKind {
    #[primary_key]
    pub kind: u16,
}

crate::outside_table_catalog!(game_debug_unknown_peer_call_kind);

pub(super) fn unknown(ctx: &ReducerContext, kind: u16) -> bool {
    ctx.db
        .game_debug_unknown_peer_call_kind()
        .kind()
        .find(kind)
        .is_some()
}

#[reducer]
pub fn debug_set_unknown_peer_call_kind(
    ctx: &ReducerContext,
    kind: u16,
    unknown: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let kinds = ctx.db.game_debug_unknown_peer_call_kind();
    kinds.kind().delete(kind);
    if unknown {
        kinds.insert(UnknownPeerCallKind { kind });
    }
    Ok(())
}

#[reducer]
pub fn debug_set_peer_call_outage(ctx: &ReducerContext, outage: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let outages = ctx.db.game_debug_peer_call_outage();
    outages.id().delete(0);
    if outage {
        outages.insert(PeerCallOutage { id: 0 });
    }
    Ok(())
}

/// Queues a call of any kind number with raw payload bytes, which a test makes undeliverable.
#[reducer]
pub fn debug_queue_peer_call(
    ctx: &ReducerContext,
    target: Identity,
    kind: u16,
    payload: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.game_peer_call().insert(PeerCall {
        id: 0,
        database: remote::Identity(target),
        kind,
        payload,
        attempt: 0,
    });
    Ok(())
}

fn check_batch(first: u64, count: u32, bytes_per_row: usize) -> Result<(), String> {
    // Oversized-message fixtures need more than one Peer Message Ceiling.
    if count > 16_384
        || first.checked_add(u64::from(count)).is_none()
        || bytes_per_row.saturating_mul(count as usize) > 2 * crate::peer::MESSAGE_CEILING_BYTES
    {
        return Err("fixture batch exceeds the row, guid or byte limit".into());
    }
    Ok(())
}

/// Queues `count` copies of one call in one transaction, a backlog ahead of what is sent next.
#[reducer]
pub fn debug_queue_peer_calls(
    ctx: &ReducerContext,
    target: Identity,
    kind: u16,
    payload: Vec<u8>,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(0, count, payload.len())?;
    for _ in 0..count {
        ctx.db.game_peer_call().insert(PeerCall {
            id: 0,
            database: remote::Identity(target),
            kind,
            payload: payload.clone(),
            attempt: 0,
        });
    }
    Ok(())
}

/// Queues `payload` in `kind`'s own outbox from before the channel, or in its own retry table when
/// `retry`, as a Shard did before publish A.
#[reducer]
pub fn debug_queue_peer_call_before_channel(
    ctx: &ReducerContext,
    target: Identity,
    kind: u16,
    payload: Vec<u8>,
    retry: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use package_creation::{
        game_package_creation_delivery, game_package_creation_retry, PackageCreationDelivery,
        PackageCreationRetry,
    };
    use package_guild::{
        game_package_guild_delivery, game_package_guild_retry, PackageGuildDelivery,
        PackageGuildRetry,
    };
    use package_relocation::{
        game_package_relocation_delivery, game_package_relocation_retry, RelocationDelivery,
        RelocationRetry,
    };

    let (database, message, scheduled_at) =
        (remote::Identity(target), payload, ctx.timestamp.into());
    match (CallKind::of(kind).ok_or("unknown Peer Call kind")?, retry) {
        (CallKind::PackageCreation, false) => {
            let call = PackageCreationDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_creation_delivery().insert(call);
        }
        (CallKind::PackageCreation, true) => {
            let call = PackageCreationDelivery {
                id: 0,
                database,
                message,
            };
            let retry = PackageCreationRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_creation_retry().insert(retry);
        }
        (CallKind::PackageGuild, false) => {
            let call = PackageGuildDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_guild_delivery().insert(call);
        }
        (CallKind::PackageGuild, true) => {
            let call = PackageGuildDelivery {
                id: 0,
                database,
                message,
            };
            let retry = PackageGuildRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_guild_retry().insert(retry);
        }
        (CallKind::PackageRelocation, false) => {
            let call = RelocationDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_relocation_delivery().insert(call);
        }
        (CallKind::PackageRelocation, true) => {
            let call = RelocationDelivery {
                id: 0,
                database,
                message,
            };
            let retry = RelocationRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_relocation_retry().insert(retry);
        }
        (
            CallKind::RealmReport
            | CallKind::RankedRealmReport
            | CallKind::WhoQuery
            | CallKind::TicketNotice
            | CallKind::CharacterFacts
            | CallKind::Transfer
            | CallKind::Preferences
            | CallKind::Battleground
            | CallKind::GameEvent
            | CallKind::Honor
            | CallKind::TransferResolve
            | CallKind::AreaAlert
            | CallKind::GroupReputation
            | CallKind::KillLog
            | CallKind::TicketQueue
            | CallKind::QuestShare
            | CallKind::OfflineMaster
            | CallKind::SoloKill,
            _,
        ) => return Err("this kind had no outbox before the channel".into()),
        (CallKind::CharacterProfiles, _) => {
            return Err("profile changes went in game_character_profiles before".into())
        }
        (CallKind::Party, _) => {
            return Err(
                "Group requests went in game_realm_party_command before; use \
                        debug_party_before_calls"
                    .into(),
            )
        }
        (CallKind::Guild, _) => {
            return Err("guild commands went in game_realm_guild_command before".into())
        }
        (CallKind::Communication, _) => {
            return Err(
                "Realm communication had three outboxes before; queue them with \
                        debug_queue_communication_before_calls"
                    .into(),
            )
        }
        (CallKind::Auction, _) => {
            return Err(
                "auction calls had two outboxes before; queue them with the \
                        debug_*_before_calls auction fixtures"
                    .into(),
            )
        }
        (CallKind::Instance, _) => {
            return Err(
                "Instance calls had five outboxes before; queue them with the \
                        debug_*_before_calls Instance fixtures"
                    .into(),
            )
        }
        (CallKind::Mail, _) => {
            return Err(
                "Mail went in game_mail_forward before; use debug_queue_mail_before_calls".into(),
            )
        }
    }
    Ok(())
}

/// One Peer Report this Shard applied, by how many profiles, Group events and Character facts it
/// carried.
#[table(accessor = game_debug_peer_report_received)]
pub struct PeerReportReceived {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub profiles: u32,
    pub events: u32,
    #[default(0u32)]
    pub facts: u32,
}

/// One Group event that passed the revision fence of an applied Peer Report.
#[table(accessor = game_debug_peer_report_played)]
pub struct PeerReportPlayed {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub event: u64,
}

crate::outside_table_catalog!(game_debug_peer_report_played);

pub(in crate::native) fn event_played(ctx: &ReducerContext, event: u64) {
    ctx.db
        .game_debug_peer_report_played()
        .insert(PeerReportPlayed { id: 0, event });
}

/// One Group event that an applied Peer Report carried.
#[table(accessor = game_debug_peer_report_event)]
pub struct PeerReportEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub event: u64,
}

crate::outside_table_catalog!(
    game_debug_peer_report_received,
    game_debug_peer_report_event
);

pub(in crate::native) fn report_received(
    ctx: &ReducerContext,
    profiles: usize,
    group: &crate::native::realm_party::GroupReport,
) {
    ctx.db
        .game_debug_peer_report_received()
        .insert(PeerReportReceived {
            id: 0,
            profiles: profiles as u32,
            events: group.event_ids().len() as u32,
            facts: 0,
        });
    for event in group.event_ids() {
        ctx.db
            .game_debug_peer_report_event()
            .insert(PeerReportEvent { id: 0, event });
    }
}

fn report_profile(ctx: &ReducerContext, guid: u64, name: &str, deleted: bool) {
    use crate::native::directory::{self, game_character_profile, CharacterProfile};
    let profiles = ctx.db.game_character_profile();
    profiles.guid().delete(guid);
    profiles.insert(CharacterProfile {
        guid,
        account_id: 1,
        world: ctx.database_identity(),
        revision: directory::revision(ctx),
        name: name.into(),
        race: 1,
        class: 1,
        gender: 0,
        deleted,
    });
    crate::native::realm_report::changed(ctx, &[ReportKey::Profile(guid)]);
}

/// Sets `count` profiles from guid `first` to `name` and reports them, as a Realm Shard does when
/// its World Shards report Characters.
#[reducer]
pub fn debug_report_profiles(
    ctx: &ReducerContext,
    first: u64,
    count: u32,
    name: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, name.len())?;
    for guid in first..first + u64::from(count) {
        report_profile(ctx, guid, &name, false);
    }
    Ok(())
}

/// Reports `guid` deleted, as the Realm Shard does when its World Shard deletes the Character.
#[reducer]
pub fn debug_report_profile_deleted(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    report_profile(ctx, guid, "", true);
    Ok(())
}

fn idle_due(ctx: &ReducerContext, peer: Identity) -> Result<super::report::PeerReportDue, String> {
    use super::report::game_peer_report_due;
    (ctx.db.game_peer_report_due().peer().find(peer))
        .filter(|due| due.report == 0)
        .ok_or_else(|| "a Peer Report to this peer is already in flight".into())
}

/// Reports `guid` as `before`, sends the report to `peer` at once, then changes `guid` to `after`
/// while that report is in flight.
#[reducer]
pub fn debug_change_profile_in_flight(
    ctx: &ReducerContext,
    peer: Identity,
    guid: u64,
    before: String,
    after: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    report_profile(ctx, guid, &before, false);
    super::report::send(ctx, idle_due(ctx, peer)?);
    report_profile(ctx, guid, &after, false);
    Ok(())
}

/// Reports `guid` as `name`, sends the report to `peer` at once, then removes `peer` from the
/// Peer Shards and lists it again while that report is in flight.
#[reducer]
pub fn debug_list_peer_again_in_flight(
    ctx: &ReducerContext,
    peer: Identity,
    guid: u64,
    name: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    report_profile(ctx, guid, &name, false);
    super::report::send(ctx, idle_due(ctx, peer)?);
    use crate::peer::game_peer_shard;
    let listed = (ctx.db.game_peer_shard().database().find(peer))
        .ok_or("not a Peer Shard")?
        .name;
    crate::peer::operator_remove_peer_shard(ctx, peer)?;
    crate::peer::operator_add_peer_shard(ctx, peer, listed)
}

/// Stores `events` Group events, sends the next report to `peer` at once and queues a copy of it,
/// as the Realm Shard resends a report whose result was lost after the peer applied it.
#[reducer]
pub fn debug_send_report_twice(
    ctx: &ReducerContext,
    peer: Identity,
    events: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use super::{game_peer_report, PeerReport};
    check_batch(0, events, 0)?;
    store_group_events(ctx, events, 0, 0);
    super::report::send(ctx, idle_due(ctx, peer)?);
    let sent = (ctx.db.game_peer_report().iter())
        .filter(|report| report.database.0 == peer)
        .max_by_key(|report| report.id)
        .ok_or("no report was built")?;
    ctx.db.game_peer_report().insert(PeerReport {
        id: 0,
        database: remote::Identity(peer),
        kind: sent.kind,
        payload: sent.payload,
    });
    Ok(())
}

/// Stores `count` Group events for `recipient`, with ids from `game_group_event`, for every World
/// Shard's next Peer Report, as Group commands do. They carry `revision`, or the current directory
/// revision when it is 0.
#[reducer]
pub fn debug_store_group_events(
    ctx: &ReducerContext,
    count: u32,
    recipient: u64,
    revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(0, count, 0)?;
    store_group_events(ctx, count, recipient, revision);
    Ok(())
}

fn store_group_events(ctx: &ReducerContext, count: u32, recipient: u64, revision: u64) {
    use crate::native::realm_party::{
        event_mark, game_peer_report_group_event, ReportedGroupEvent,
    };
    for world in crate::native::directory::worlds(ctx) {
        super::report::expect(ctx, world);
    }
    let kind = lyracore_shared::group::event_kind::DECLINE;
    let revision = match revision {
        0 => crate::native::directory::revision(ctx),
        revision => revision,
    };
    for _ in 0..count {
        crate::group::push_event(ctx, recipient, kind, 0, String::new());
        ctx.db
            .game_peer_report_group_event()
            .insert(ReportedGroupEvent {
                id: event_mark(ctx),
                recipient,
                connection: 0,
                kind,
                other: 0,
                payload: String::new(),
                expires_micros: ctx.timestamp.to_micros_since_unix_epoch() + 60_000_000,
                revision,
            });
    }
}

/// Marks Group keys `first..first + count`, which name no Group, for every World Shard.
#[reducer]
pub fn debug_mark_groups(ctx: &ReducerContext, first: u64, count: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    let keys: Vec<_> = (first..first + u64::from(count))
        .map(ReportKey::Group)
        .collect();
    crate::native::realm_report::changed(ctx, &keys);
    Ok(())
}

/// Creates guild `guild_id` named `name` with `member`, or replaces it, and reports both.
#[reducer]
pub fn debug_report_guild(
    ctx: &ReducerContext,
    guild_id: u32,
    name: String,
    member: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::guild::{game_guild, Guild, GuildMember};
    ctx.db.game_guild().guild_id().delete(guild_id);
    ctx.db.game_guild().insert(Guild {
        guild_id,
        name_key: name.to_lowercase(),
        name: name.clone(),
        leader_guid: member,
        team: 469,
        motd: String::new(),
        info: String::new(),
        emblem_style: 0,
        emblem_color: 0,
        border_style: 0,
        border_color: 0,
        background_color: 0,
        created_micros: 0,
    });
    GuildMember::delete(ctx, member);
    GuildMember {
        character_guid: member,
        guild_id,
        rank_id: 0,
        name: "Member".into(),
        public_note: String::new(),
        officer_note: String::new(),
        realm_account_id: 1,
        joined_micros: 0,
    }
    .insert(ctx);
    crate::native::realm_guild::publish(ctx, [guild_id].into());
    Ok(())
}

/// Disbands guild `guild_id`, removing its members, and reports it.
#[reducer]
pub fn debug_disband_guild(ctx: &ReducerContext, guild_id: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::guild::{game_guild, game_guild_member, GuildMember};
    let members: Vec<_> = (ctx.db.game_guild_member().by_guild().filter(guild_id))
        .map(|member| member.character_guid)
        .collect();
    for guid in members {
        GuildMember::delete(ctx, guid);
    }
    ctx.db.game_guild().guild_id().delete(guild_id);
    crate::native::realm_guild::publish(ctx, [guild_id].into());
    Ok(())
}

/// Creates Group `group_id` led by the first of `members`, with a Group copy of each, and reports
/// it; with no members, disbands it.
#[reducer]
pub fn debug_report_group(
    ctx: &ReducerContext,
    group_id: u64,
    members: Vec<u64>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::group::{game_group, game_group_member, Group, GroupMember};
    use crate::native::realm_party::{game_party_character, PartyCharacter};
    let mark = crate::native::realm_party::event_mark(ctx);
    let previous: Vec<_> = ctx
        .db
        .game_group_member()
        .by_group()
        .filter(group_id)
        .collect();
    let mut guids: Vec<_> = previous
        .iter()
        .map(|member| member.character_guid)
        .collect();
    for member in previous {
        ctx.db.game_group_member().id().delete(member.id);
    }
    ctx.db.game_group().group_id().delete(group_id);
    if let Some(&leader) = members.first() {
        ctx.db.game_group().insert(Group {
            group_id,
            leader_guid: leader,
            loot_method: 0,
            loot_threshold: 2,
            master_looter_guid: 0,
            rr_cursor: 0,
            group_type: 0,
        });
    }
    for &guid in &members {
        ctx.db.game_group_member().insert(GroupMember {
            id: 0,
            group_id,
            character_guid: guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            raid_slot: 0,
        });
        ctx.db.game_party_character().guid().delete(guid);
        ctx.db.game_party_character().insert(PartyCharacter {
            guid,
            account_id: 1,
            connection: 0,
            world: ctx.database_identity(),
            name: format!("Member{guid}"),
            race: 1,
            class: 1,
            chat_tag: 0,
            identity: crate::tables::RETIRED_OWNER_IDENTITY,
            online: false,
            stats: None,
            revision: crate::native::directory::revision(ctx),
        });
        guids.push(guid);
    }
    crate::native::realm_party::publish(ctx, [group_id].into(), &guids, mark);
    Ok(())
}

/// Sets or clears the guild invitation of Package Character `guid` and reports it to `world`.
#[reducer]
pub fn debug_report_package_invitation(
    ctx: &ReducerContext,
    world: Identity,
    guid: u64,
    guild_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::guild::membership::{game_guild_invite, GuildInvite};
    ctx.db.game_guild_invite().target_guid().delete(guid);
    if guild_id != 0 {
        ctx.db.game_guild_invite().insert(GuildInvite {
            target_guid: guid,
            guild_id,
            inviter_guid: 1,
            created_at: ctx.timestamp,
        });
    }
    super::report::mark(ctx, world, &[ReportKey::PackageGuildInvitation(guid)]);
    Ok(())
}

/// Queues, in the outboxes from before Peer Reports, `guid`'s profile as `name` and a Group snapshot
/// without `guid`'s Group, both at `revision`, as a Realm Shard did before publish A.
#[reducer]
pub fn debug_queue_snapshots_before_reports(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
    name: String,
    revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::directory::{game_character_profiles, CharacterProfile, CharacterProfiles};
    use crate::native::realm_party::{game_world_party_update, WorldPartyUpdate};
    let profile = CharacterProfile {
        guid,
        account_id: 1,
        world: ctx.database_identity(),
        revision,
        name,
        race: 1,
        class: 1,
        gender: 0,
        deleted: false,
    };
    ctx.db.game_character_profiles().insert(CharacterProfiles {
        id: 0,
        database: remote::Identity(target),
        profiles: spacetimedb::sats::bsatn::to_vec(&vec![profile]).map_err(|e| e.to_string())?,
    });
    ctx.db.game_world_party_update().insert(WorldPartyUpdate {
        id: 0,
        database: remote::Identity(target),
        update: crate::native::realm_party::absence_before_reports(guid, revision),
    });
    Ok(())
}

/// While a row exists, a Peer Report that carries the profile of Character `subject`, or a Group
/// event for it, panics on this Shard.
#[table(accessor = game_debug_peer_report_poison)]
pub struct PeerReportPoison {
    #[primary_key]
    pub subject: u64,
}

crate::outside_table_catalog!(game_debug_peer_report_poison);

#[reducer]
pub fn debug_poison_peer_report(
    ctx: &ReducerContext,
    guid: u64,
    poisoned: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db
        .game_debug_peer_report_poison()
        .subject()
        .delete(guid);
    if poisoned {
        ctx.db
            .game_debug_peer_report_poison()
            .insert(PeerReportPoison { subject: guid });
    }
    Ok(())
}

pub(in crate::native) fn poisoned(ctx: &ReducerContext, guids: impl Iterator<Item = u64>) -> bool {
    let poison = ctx.db.game_debug_peer_report_poison();
    guids
        .into_iter()
        .any(|guid| poison.subject().find(guid).is_some())
}

/// While a row exists, a Peer Report that carries the guild facts of Character `subject` panics on
/// this Shard; its presence still applies.
#[table(accessor = game_debug_guild_facts_poison)]
pub struct GuildFactsPoison {
    #[primary_key]
    pub subject: u64,
}

crate::outside_table_catalog!(game_debug_guild_facts_poison);

#[reducer]
pub fn debug_poison_guild_facts(
    ctx: &ReducerContext,
    guid: u64,
    poisoned: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db
        .game_debug_guild_facts_poison()
        .subject()
        .delete(guid);
    if poisoned {
        ctx.db
            .game_debug_guild_facts_poison()
            .insert(GuildFactsPoison { subject: guid });
    }
    Ok(())
}

pub(in crate::native) fn guild_facts_poisoned(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_debug_guild_facts_poison()
        .subject()
        .find(guid)
        .is_some()
}

pub(in crate::native) fn facts_received(ctx: &ReducerContext, facts: usize) {
    ctx.db
        .game_debug_peer_report_received()
        .insert(PeerReportReceived {
            id: 0,
            profiles: 0,
            events: 0,
            facts: facts as u32,
        });
}

fn debug_character(
    ctx: &ReducerContext,
    guid: u64,
    name: &str,
    connection: u128,
) -> crate::native::realm_party::PartyCharacter {
    crate::native::realm_party::PartyCharacter {
        guid,
        account_id: 1,
        connection,
        world: ctx.database_identity(),
        name: name.into(),
        race: 1,
        class: 1,
        chat_tag: 0,
        identity: crate::tables::RETIRED_OWNER_IDENTITY,
        online: connection != 0,
        stats: None,
        revision: crate::native::directory::revision(ctx),
    }
}

/// Reports the presence of Characters `first..first + count` of Account 1, named `name`, online on
/// World Session `connection` or offline when it is 0, and their guild facts at `level` when it is
/// not 0, as a World Shard does for the Characters it holds.
#[reducer]
pub fn debug_report_character_facts(
    ctx: &ReducerContext,
    first: u64,
    count: u32,
    name: String,
    level: u8,
    connection: u128,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::fact_report::{self, CharacterFacts};
    check_batch(first, count, name.len())?;
    for guid in first..first + u64::from(count) {
        let character = debug_character(ctx, guid, &name, connection);
        if level != 0 {
            let guild = crate::native::realm_guild::debug_guild_facts(level);
            fact_report::report_guild_facts(
                ctx,
                CharacterFacts {
                    character: character.clone(),
                    guild: Some(guild),
                    package: None,
                },
            );
        }
        fact_report::report_presence(
            ctx,
            CharacterFacts {
                character,
                guild: None,
                package: None,
            },
        );
    }
    Ok(())
}

/// Reports the offline presence of Package Character `guid` of Account 1 under an inactive
/// authority at `authority_revision`, as a World Shard does for the Package Characters it holds.
#[reducer]
pub fn debug_report_package_facts(
    ctx: &ReducerContext,
    guid: u64,
    name: String,
    authority_revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::{fact_report, package_actor::PackagePartyAuthority};
    let character = debug_character(ctx, guid, &name, 0);
    let authority = PackagePartyAuthority {
        guid,
        world: ctx.database_identity(),
        revision: authority_revision,
        active: false,
    };
    fact_report::report_package_presence(ctx, character, authority);
    Ok(())
}

/// Reports the offline guild facts at `level` of Package Character `guid` of Account 1 under an
/// inactive authority at `authority_revision`.
#[reducer]
pub fn debug_report_package_guild_facts(
    ctx: &ReducerContext,
    guid: u64,
    level: u8,
    authority_revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::{
        fact_report::{self, CharacterFacts},
        package_actor::PackagePartyAuthority,
    };
    let authority = PackagePartyAuthority {
        guid,
        world: ctx.database_identity(),
        revision: authority_revision,
        active: false,
    };
    fact_report::report_guild_facts(
        ctx,
        CharacterFacts {
            character: debug_character(ctx, guid, "Bot", 0),
            guild: Some(crate::native::realm_guild::debug_guild_facts(level)),
            package: Some(authority),
        },
    );
    Ok(())
}

/// Reports `count` profiles from guid `first` as `before`, sends the report to `peer` at once, then
/// reports them all again as `after` while that report is in flight.
#[reducer]
pub fn debug_change_profiles_in_flight(
    ctx: &ReducerContext,
    peer: Identity,
    first: u64,
    count: u32,
    before: String,
    after: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, before.len().saturating_add(after.len()))?;
    for guid in first..first + u64::from(count) {
        report_profile(ctx, guid, &before, false);
    }
    super::report::send(ctx, idle_due(ctx, peer)?);
    for guid in first..first + u64::from(count) {
        report_profile(ctx, guid, &after, false);
    }
    Ok(())
}

/// Queues Group presence of Character `guid` at `revision` in the outbox from before Peer Reports,
/// as a World Shard did before publish A.
#[reducer]
pub fn debug_queue_presence_before_reports(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
    name: String,
    revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_party::{game_party_presence, PartyPresence};
    let character = crate::native::realm_party::PartyCharacter {
        revision,
        ..debug_character(ctx, guid, &name, 0)
    };
    let row = PartyPresence {
        id: 0,
        database: remote::Identity(target),
        character: spacetimedb::sats::bsatn::to_vec(&character).map_err(|e| e.to_string())?,
    };
    crate::peer::queue(ctx.db.game_party_presence(), row)?;
    Ok(())
}

/// Makes Account `account_id` a Package's Account on this Shard.
#[reducer]
pub fn debug_set_package_account(ctx: &ReducerContext, account_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::package_account::{game_package_account, PackageAccount};
    let accounts = ctx.db.game_package_account();
    accounts.account_id().delete(account_id);
    accounts.insert(PackageAccount {
        account_id,
        package_name: "debug".into(),
    });
    Ok(())
}

/// Records World Session `connection` of Character `guid` of Account 1 as away on `world`.
#[reducer]
pub fn debug_set_away(
    ctx: &ReducerContext,
    guid: u64,
    connection: u128,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_shard::{game_native_away, NativeAway};
    let aways = ctx.db.game_native_away();
    aways.account_id().delete(1);
    aways.insert(NativeAway {
        account_id: 1,
        connection_id: spacetimedb::ConnectionId::from_u128(connection),
        world: Some(world),
        character_guid: guid,
        arrival: 1,
    });
    Ok(())
}

/// Records Characters `first..first + count` of Account 1 in the Character directory as held by
/// `world`.
#[reducer]
pub fn debug_set_directory_entries(
    ctx: &ReducerContext,
    first: u64,
    count: u32,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::directory::{game_character_directory, CharacterDirectory};
    check_batch(first, count, 0)?;
    let directory = ctx.db.game_character_directory();
    for guid in first..first + u64::from(count) {
        directory.guid().delete(guid);
        directory.insert(CharacterDirectory {
            guid,
            account_id: 1,
            world,
        });
    }
    Ok(())
}

/// Reports Character `guid` of Account 1 deleted, as a World Shard does when it deletes one.
#[reducer]
pub fn debug_report_character_deleted(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::directory::changed(ctx, 1, guid, false);
    Ok(())
}

/// Queues Character `guid`'s profile as `name` at `revision` as a bare list in the outbox from before
/// profile changes were Peer Calls, as a World Shard did before publish A.
#[reducer]
pub fn debug_queue_profile_before_calls(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
    name: String,
    revision: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::directory::{game_character_profiles, CharacterProfile, CharacterProfiles};
    let profile = CharacterProfile {
        guid,
        account_id: 1,
        world: ctx.database_identity(),
        revision,
        name,
        race: 1,
        class: 1,
        gender: 0,
        deleted: false,
    };
    let row = CharacterProfiles {
        id: 0,
        database: remote::Identity(target),
        profiles: spacetimedb::sats::bsatn::to_vec(&vec![profile]).map_err(|e| e.to_string())?,
    };
    crate::peer::queue(ctx.db.game_character_profiles(), row)?;
    Ok(())
}

/// Queues a resend in `game_character_profiles_retry`, due in an hour, that reports Character
/// `guid` deleted to `target`: a stuck resend from before profile changes were Peer Calls.
#[reducer]
pub fn debug_queue_stuck_profiles_retry(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::directory::{
        game_character_profiles_retry, CharacterProfile, CharacterProfiles, CharacterProfilesRetry,
    };
    let profile = CharacterProfile {
        guid,
        account_id: 1,
        world: ctx.database_identity(),
        revision: 1,
        name: String::new(),
        race: 0,
        class: 0,
        gender: 0,
        deleted: true,
    };
    let call = CharacterProfiles {
        id: 0,
        database: remote::Identity(target),
        profiles: spacetimedb::sats::bsatn::to_vec(&vec![profile]).map_err(|e| e.to_string())?,
    };
    let due = ctx.timestamp + spacetimedb::TimeDuration::from_micros(3_600_000_000);
    ctx.db
        .game_character_profiles_retry()
        .insert(CharacterProfilesRetry {
            id: 0,
            scheduled_at: due.into(),
            call,
        });
    Ok(())
}

fn fixture_mail(
    ctx: &ReducerContext,
    recipient: u64,
    money: u32,
    subject: String,
) -> crate::mail::Mail {
    crate::mail::Mail {
        id: 0,
        recipient_guid: recipient,
        sender_guid: 9_000_001,
        subject,
        body: String::new(),
        item_entry: 0,
        item_stack_count: 0,
        item_durability: 0,
        item_enchant_id: 0,
        item_soulbound: false,
        money,
        cod: 0,
        was_read: false,
        created_at: ctx.timestamp,
        random_property_id: 0,
        sender_kind: 0,
        sender_entry: 0,
        check_flags: 0,
        mail_template_id: 0,
        deliver_micros: 0,
        item_text_id: 0,
    }
}

/// Sends a Mail with `money` copper to Character `recipient` from this Shard, as a player's letter.
#[reducer]
pub fn debug_send_mail_parcel(
    ctx: &ReducerContext,
    recipient: u64,
    money: u32,
    subject: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::mail::game_mail;
    let mail = ctx
        .db
        .game_mail()
        .insert(fixture_mail(ctx, recipient, money, subject));
    crate::mail::deliver_or_route(ctx, &mail);
    Ok(())
}

/// Queues a Mail to `recipient` in the outbox from before Peer Calls, as a Shard did before
/// publish A.
#[reducer]
pub fn debug_queue_mail_before_calls(
    ctx: &ReducerContext,
    target: Identity,
    recipient: u64,
    money: u32,
    subject: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_mail::{game_mail_forward, MailForward, MailParcel};
    let parcel = MailParcel {
        mail: fixture_mail(ctx, recipient, money, subject),
        text: None,
    };
    crate::peer::queue(
        ctx.db.game_mail_forward(),
        MailForward {
            id: 0,
            database: remote::Identity(target),
            parcel: spacetimedb::sats::bsatn::to_vec(&parcel).map_err(|e| e.to_string())?,
        },
    )?;
    Ok(())
}

/// Puts a parcel to `recipient` in `game_mail_forward_retry`, due in 2 s: with `money` copper and
/// `text_bytes` of Letter Copy text when `readable`, else bytes no Module can read.
#[reducer]
pub fn debug_queue_mail_retry(
    ctx: &ReducerContext,
    recipient: u64,
    money: u32,
    text_bytes: u32,
    readable: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_mail::{game_mail_forward_retry, MailForwardRetry, MailParcel};
    check_batch(0, 1, text_bytes as usize)?;
    let parcel = if readable {
        let mut mail = fixture_mail(ctx, recipient, money, "stuck".into());
        mail.item_text_id = u32::from(text_bytes > 0);
        let text = (text_bytes > 0).then(|| "x".repeat(text_bytes as usize));
        spacetimedb::sats::bsatn::to_vec(&MailParcel { mail, text }).map_err(|e| e.to_string())?
    } else {
        vec![0xff; 8]
    };
    ctx.db.game_mail_forward_retry().insert(MailForwardRetry {
        id: 0,
        scheduled_at: (ctx.timestamp + spacetimedb::TimeDuration::from_micros(2_000_000)).into(),
        parcel,
    });
    Ok(())
}

/// While a row exists, this World Shard's part of every Who also lists Characters
/// `first..first + count`, as if they were online here.
#[table(accessor = game_debug_who_crowd)]
pub struct WhoCrowd {
    #[primary_key]
    pub id: u8,
    pub first: u64,
    pub count: u32,
}

/// What each Who or whisper the Realm Shard settled replied to its player; for a Who, the counts
/// and names read from the reply it built.
#[table(accessor = game_debug_query_settled)]
pub struct QuerySettled {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub query_id: u64,
    pub actor: u64,
    pub outcome: String,
    pub listed: u32,
    pub matched: u32,
    pub names: String,
}

/// Each World Shard answer the Realm Shard folded into a query, as it arrived.
#[table(accessor = game_debug_query_answer)]
pub struct QueryAnswerFolded {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub query_id: u64,
    pub listed: u32,
    pub matched: u32,
}

/// While a row exists, this World Shard runs its part of every query and answers nothing.
#[table(accessor = game_debug_withheld_answers)]
pub struct WithheldAnswers {
    #[primary_key]
    pub id: u8,
}

crate::outside_table_catalog!(
    game_debug_who_crowd,
    game_debug_query_settled,
    game_debug_query_answer,
    game_debug_withheld_answers
);

#[reducer]
pub fn debug_set_who_crowd(ctx: &ReducerContext, first: u64, count: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    ctx.db.game_debug_who_crowd().id().delete(0);
    ctx.db.game_debug_who_crowd().insert(WhoCrowd {
        id: 0,
        first,
        count,
    });
    Ok(())
}

pub(in crate::native) fn who_crowd(
    ctx: &ReducerContext,
) -> Vec<crate::native::realm_communication::OnlineCharacter> {
    let Some(crowd) = ctx.db.game_debug_who_crowd().id().find(0) else {
        return Vec::new();
    };
    (crowd.first..crowd.first + u64::from(crowd.count))
        .map(crate::native::realm_communication::fixture_parts::crowd)
        .collect()
}

pub(in crate::native) fn query_settled(
    ctx: &ReducerContext,
    query_id: u64,
    actor: u64,
    outcome: &str,
    listed: u32,
    matched: u32,
) {
    ctx.db.game_debug_query_settled().insert(QuerySettled {
        id: 0,
        query_id,
        actor,
        outcome: outcome.into(),
        listed,
        matched,
        names: String::new(),
    });
}

/// Records a Who reply from the body that goes to the player: its two counts and listed names.
pub(in crate::native) fn who_settled(ctx: &ReducerContext, query_id: u64, actor: u64, body: &[u8]) {
    let count = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().expect("four bytes"));
    let (listed, matched) = (count(0), count(4));
    let mut names = Vec::new();
    let mut rest = &body[8..];
    for _ in 0..listed {
        let cstr = |bytes: &[u8]| {
            bytes
                .iter()
                .position(|byte| *byte == 0)
                .expect("a C string")
        };
        let name_end = cstr(rest);
        names.push(String::from_utf8_lossy(&rest[..name_end]).into_owned());
        let guild_end = name_end + 1 + cstr(&rest[name_end + 1..]);
        rest = &rest[guild_end + 1 + 16..];
    }
    ctx.db.game_debug_query_settled().insert(QuerySettled {
        id: 0,
        query_id,
        actor,
        outcome: "who".into(),
        listed,
        matched,
        names: names.join(","),
    });
}

pub(in crate::native) fn answer_folded(
    ctx: &ReducerContext,
    query_id: u64,
    listed: u32,
    matched: u32,
) {
    ctx.db.game_debug_query_answer().insert(QueryAnswerFolded {
        id: 0,
        query_id,
        listed,
        matched,
    });
}

pub(in crate::native) fn answers_withheld(ctx: &ReducerContext) -> bool {
    ctx.db.game_debug_withheld_answers().id().find(0).is_some()
}

#[reducer]
pub fn debug_withhold_answers(ctx: &ReducerContext, withheld: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.game_debug_withheld_answers().id().delete(0);
    if withheld {
        ctx.db
            .game_debug_withheld_answers()
            .insert(WithheldAnswers { id: 0 });
    }
    Ok(())
}

/// Answers Realm query `query_id` from this World Shard with no Characters and `matched` counted,
/// whenever it is called, as an answer that arrives late.
#[reducer]
pub fn debug_answer_late(ctx: &ReducerContext, query_id: u64, matched: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{Message, WorldAnswerCall};
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    let answer = WorldAnswerCall {
        query_id,
        characters: Vec::new(),
        matched,
    };
    super::try_send(ctx, realm, &Message::Answer(answer))?;
    Ok(())
}

/// On the Realm Shard, names fixture Character `guid` `name`, as a created Character's name.
#[reducer]
pub fn debug_name_character(ctx: &ReducerContext, guid: u64, name: String) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::character_names::{game_character_name, CharacterName};
    let world = crate::peer::world_shard(ctx).ok_or("not the Realm Shard")?;
    let name = name.to_lowercase();
    ctx.db.game_character_name().name().delete(&name);
    ctx.db.game_character_name().insert(CharacterName {
        rename_guid: 0,
        name,
        race: 1,
        account_id: guid,
        world,
        selection_id: 0,
        guid,
    });
    Ok(())
}

/// On the Realm Shard, gives fixture Characters `first..first + count` an away World Session on
/// `world`, each on its own Account, as Characters online there.
#[reducer]
pub fn debug_seat_on_world(
    ctx: &ReducerContext,
    first: u64,
    count: u32,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::directory::{game_character_directory, CharacterDirectory};
    use crate::native::realm_shard::{game_native_away, NativeAway};
    check_batch(first, count, 0)?;
    for guid in first..first + u64::from(count) {
        crate::native::chat::begin_whispers(ctx, guid, crate::auth::gm_level(ctx, guid));
        ctx.db.game_character_directory().guid().delete(guid);
        ctx.db
            .game_character_directory()
            .insert(CharacterDirectory {
                guid,
                account_id: guid,
                world,
            });
        ctx.db.game_native_away().account_id().delete(guid);
        ctx.db.game_native_away().insert(NativeAway {
            account_id: guid,
            connection_id: spacetimedb::ConnectionId::from_u128(u128::from(guid)),
            world: Some(world),
            character_guid: guid,
            arrival: 1,
        });
    }
    Ok(())
}

/// Sends a Who of fixture Character `actor` to the Realm Shard, through the outbox from before
/// Peer Calls when `before_calls`.
#[reducer]
pub fn debug_submit_who(
    ctx: &ReducerContext,
    actor: u64,
    before_calls: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{
        fixture_parts, game_realm_communication_request, Message, RealmCommunicationRequest,
    };
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    let request = fixture_parts::who(actor);
    if before_calls {
        crate::peer::queue(
            ctx.db.game_realm_communication_request(),
            RealmCommunicationRequest {
                id: 0,
                database: remote::Identity(realm),
                request: spacetimedb::sats::bsatn::to_vec(&request).map_err(|e| e.to_string())?,
            },
        )?;
    } else {
        super::try_send(ctx, realm, &Message::Request(request))?;
    }
    Ok(())
}

#[reducer]
pub fn debug_staff_whispers(ctx: &ReducerContext, actor: u64, enabled: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{fixture_parts, Message, StaffWhispers};
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    super::try_send(
        ctx,
        realm,
        &Message::StaffWhispers(StaffWhispers {
            actor: fixture_parts::participant(actor),
            change: Some(enabled),
        }),
    )?;
    Ok(())
}

/// Sends a whisper of fixture Character `actor` to `target_name` to the Realm Shard.
#[reducer]
pub fn debug_submit_whisper(
    ctx: &ReducerContext,
    actor: u64,
    target_name: String,
    mute_seconds: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::fixture_parts;
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    let mute = (mute_seconds > 0).then_some(mute_seconds);
    super::try_send(
        ctx,
        realm,
        &fixture_parts::whisper(actor, target_name, mute),
    )?;
    Ok(())
}

#[reducer]
pub fn debug_answer_whisper(
    ctx: &ReducerContext,
    query_id: u64,
    target: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{fixture_parts, Message, WorldAnswerCall};
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    super::try_send(
        ctx,
        realm,
        &Message::Answer(WorldAnswerCall {
            query_id,
            characters: vec![fixture_parts::crowd(target)],
            matched: 1,
        }),
    )?;
    Ok(())
}

/// On the Realm Shard, opens a Who of fixture Character `actor` that waits for `world` alone and
/// asks it nothing, or asks it through the outbox from before Peer Calls when `ask_before_calls`.
#[reducer]
pub fn debug_open_who(
    ctx: &ReducerContext,
    actor: u64,
    world: Identity,
    ask_before_calls: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{
        fixture_parts, game_realm_query, game_world_query, RealmQuery, WorldQuery,
    };
    let request = fixture_parts::who(actor);
    let bytes = spacetimedb::sats::bsatn::to_vec(&request).map_err(|e| e.to_string())?;
    let query = ctx.db.game_realm_query().insert(RealmQuery {
        id: 0,
        scheduled_at: (ctx.timestamp + spacetimedb::TimeDuration::from_micros(15_000_000)).into(),
        request,
        remaining: vec![world],
        answers: Vec::new(),
    });
    if ask_before_calls {
        crate::peer::queue(
            ctx.db.game_world_query(),
            WorldQuery {
                id: 0,
                database: remote::Identity(world),
                query_id: query.id,
                request: bytes,
            },
        )?;
    }
    Ok(())
}

/// Answers Realm query `query_id` with no Characters through the outbox from before Peer Calls.
#[reducer]
pub fn debug_answer_before_calls(ctx: &ReducerContext, query_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::realm_communication::{
        game_world_query_answer, OnlineCharacter, WorldQueryAnswer,
    };
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    let none: Vec<OnlineCharacter> = Vec::new();
    crate::peer::queue(
        ctx.db.game_world_query_answer(),
        WorldQueryAnswer {
            id: 0,
            database: remote::Identity(realm),
            query_id,
            characters: spacetimedb::sats::bsatn::to_vec(&none).map_err(|e| e.to_string())?,
        },
    )?;
    Ok(())
}

/// On the Realm Shard, marks `world`'s Character names reported or not.
#[reducer]
pub fn debug_set_names_ready(
    ctx: &ReducerContext,
    world: Identity,
    ready: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::character_names::{game_character_names_ready, CharacterNamesReady};
    ctx.db.game_character_names_ready().world().delete(world);
    if ready {
        ctx.db
            .game_character_names_ready()
            .insert(CharacterNamesReady { world });
    }
    Ok(())
}

/// What each Instance entry or Instance reset settled for its Character.
#[table(accessor = game_debug_instance_settled)]
pub struct InstanceSettled {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub actor: u64,
    pub outcome: String,
}

/// While a row exists, the Realm Shard pads every admission's Group snapshot by `bytes`.
#[table(accessor = game_debug_admission_padding)]
pub struct AdmissionPadding {
    #[primary_key]
    pub id: u8,
    pub bytes: u32,
}

crate::outside_table_catalog!(game_debug_instance_settled, game_debug_admission_padding);

pub(in crate::native) fn instance_settled(ctx: &ReducerContext, guid: u64, outcome: &str) {
    ctx.db
        .game_debug_instance_settled()
        .insert(InstanceSettled {
            id: 0,
            actor: guid,
            outcome: outcome.into(),
        });
}

pub(in crate::native) fn admission_padding(ctx: &ReducerContext) -> Vec<u8> {
    ctx.db
        .game_debug_admission_padding()
        .id()
        .find(0)
        .map_or_else(Vec::new, |padding| vec![0; padding.bytes as usize])
}

#[reducer]
pub fn debug_set_admission_padding(ctx: &ReducerContext, bytes: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(0, 1, bytes as usize)?;
    ctx.db.game_debug_admission_padding().id().delete(0);
    ctx.db
        .game_debug_admission_padding()
        .insert(AdmissionPadding { id: 0, bytes });
    Ok(())
}

/// On a World Shard, starts entry `id` of fixture Character `guid` to dungeon `map`, which expires
/// after `lifetime_seconds`, through the outbox from before Peer Calls when `before_calls`, and as
/// a Package Character's when `package`.
#[reducer]
pub fn debug_queue_instance_entry(
    ctx: &ReducerContext,
    id: u64,
    guid: u64,
    map: u32,
    before_calls: bool,
    lifetime_seconds: u32,
    package: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_shard::{
        fixture_parts, game_realm_instance_entry, RealmInstanceEntry,
    };
    let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
    let expires =
        ctx.timestamp.to_micros_since_unix_epoch() + i64::from(lifetime_seconds) * 1_000_000;
    let request =
        fixture_parts::admission(id, guid, ctx.database_identity(), map, expires, package);
    fixture_parts::hold(ctx, id, guid, request.clone(), expires);
    if before_calls {
        crate::peer::queue(
            ctx.db.game_realm_instance_entry(),
            RealmInstanceEntry {
                id: 0,
                database: remote::Identity(realm),
                request,
            },
        )?;
    } else {
        super::try_send(ctx, realm, &fixture_parts::entry(request))?;
    }
    Ok(())
}

/// On a World Shard, holds entry `id` of fixture Character `guid` as pending without sending it.
#[reducer]
pub fn debug_hold_instance_entry(
    ctx: &ReducerContext,
    id: u64,
    guid: u64,
    map: u32,
    expires: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_shard::fixture_parts;
    let request = fixture_parts::admission(id, guid, ctx.database_identity(), map, expires, false);
    fixture_parts::hold(ctx, id, guid, request, expires);
    Ok(())
}

/// On the Realm Shard, admits entry `id` of `source`'s fixture Character `guid` to `host` through
/// the outbox from before Peer Calls.
#[reducer]
pub fn debug_admit_before_calls(
    ctx: &ReducerContext,
    source: Identity,
    host: Identity,
    id: u64,
    guid: u64,
    map: u32,
    expires: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_shard::{
        fixture_parts, game_world_instance_entry, WorldInstanceEntry,
    };
    crate::peer::queue(
        ctx.db.game_world_instance_entry(),
        WorldInstanceEntry {
            id: 0,
            database: remote::Identity(host),
            source: remote::Identity(source),
            request: fixture_parts::admission(id, guid, source, map, expires, false),
            party: fixture_parts::party(ctx, guid),
        },
    )?;
    Ok(())
}

/// On the Realm Shard, answers entry `id` of `source`'s fixture Character `guid` refused through
/// the outbox from before Peer Calls.
#[reducer]
pub fn debug_refuse_entry_before_calls(
    ctx: &ReducerContext,
    source: Identity,
    id: u64,
    guid: u64,
    map: u32,
    expires: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_shard::{
        fixture_parts, game_instance_entry_answer, InstanceEntryAnswer,
    };
    crate::peer::queue(
        ctx.db.game_instance_entry_answer(),
        InstanceEntryAnswer {
            id: 0,
            database: remote::Identity(source),
            request: fixture_parts::admission(id, guid, source, map, expires, false),
            instance_id: 0,
            error: "fixture refusal".into(),
        },
    )?;
    Ok(())
}

/// On the Realm Shard, resets fixture Character `actor` of `world`'s Instances of `first_map` on
/// `first` and `second_map` on `second`, as its Instance reset would.
#[reducer]
pub fn debug_reset_instances(
    ctx: &ReducerContext,
    actor: u64,
    world: Identity,
    first: Identity,
    first_map: u32,
    second: Identity,
    second_map: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_shard::fixture_parts;
    let expires = ctx.timestamp.to_micros_since_unix_epoch() + 60_000_000;
    let bindings = vec![
        crate::instance::ResetBinding {
            map: first_map,
            instance: 0,
            world: Some(first),
        },
        crate::instance::ResetBinding {
            map: second_map,
            instance: 0,
            world: Some(second),
        },
    ];
    crate::native::instance_reset::dispatch(
        ctx,
        fixture_parts::actor(actor, world),
        bindings,
        expires,
    )
}

/// On the Realm Shard, sends a reset of fixture Character `actor` of `world` to `target`, or its
/// result `None` to `world` when `result`, through the outboxes from before Peer Calls.
#[reducer]
pub fn debug_reset_before_calls(
    ctx: &ReducerContext,
    actor: u64,
    world: Identity,
    target: Identity,
    map: u32,
    result: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::instance::ResetOutcome;
    use crate::native::instance_reset::{
        fixture_reset, game_instance_reset_result, game_world_instance_reset, InstanceResetResult,
        WorldInstanceReset,
    };
    use crate::native::instance_shard::fixture_parts;
    let expires = ctx.timestamp.to_micros_since_unix_epoch() + 60_000_000;
    let request = fixture_reset(
        fixture_parts::actor(actor, world),
        &[(map, target)],
        expires,
    );
    if result {
        let none: Option<Vec<ResetOutcome>> = None;
        crate::peer::queue(
            ctx.db.game_instance_reset_result(),
            InstanceResetResult {
                id: 0,
                database: remote::Identity(world),
                request,
                result: spacetimedb::sats::bsatn::to_vec(&none).map_err(|e| e.to_string())?,
            },
        )?;
    } else {
        crate::peer::queue(
            ctx.db.game_world_instance_reset(),
            WorldInstanceReset {
                id: 0,
                database: remote::Identity(target),
                request,
                party: crate::native::realm_party::snapshot(ctx, actor),
            },
        )?;
    }
    Ok(())
}

/// On the Realm Shard, sends a reset of fixture Character `actor` of `world` to `target` that has
/// already expired, through the outbox from before Peer Calls, so `target` refuses it.
#[reducer]
pub fn debug_expired_reset_before_calls(
    ctx: &ReducerContext,
    actor: u64,
    world: Identity,
    target: Identity,
    map: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::native::instance_reset::{
        fixture_reset, game_world_instance_reset, WorldInstanceReset,
    };
    use crate::native::instance_shard::fixture_parts;
    let expired = ctx.timestamp.to_micros_since_unix_epoch() - 1;
    crate::peer::queue(
        ctx.db.game_world_instance_reset(),
        WorldInstanceReset {
            id: 0,
            database: remote::Identity(target),
            request: fixture_reset(
                fixture_parts::actor(actor, world),
                &[(map, target)],
                expired,
            ),
            party: crate::native::realm_party::snapshot(ctx, actor),
        },
    )?;
    Ok(())
}

/// On a World Shard, lists Item `entry` of fixture Character `seller` for `deposit` copper, through
/// the outbox from before Peer Calls when `before_calls`.
#[reducer]
pub fn debug_auction_list(
    ctx: &ReducerContext,
    seller: u64,
    entry: u32,
    start_bid: u32,
    buyout: u32,
    deposit: u32,
    before_calls: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::list(
        ctx,
        seller,
        entry,
        start_bid,
        buyout,
        deposit,
        before_calls,
    )?;
    Ok(())
}

/// On a World Shard, bids `offer` copper of fixture Character `bidder` on Listing `id`.
#[reducer]
pub fn debug_auction_bid(
    ctx: &ReducerContext,
    bidder: u64,
    id: u32,
    offer: u32,
    before_calls: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::bid(ctx, bidder, id, offer, before_calls)?;
    Ok(())
}

/// On the Realm Shard, answers auction `operation` of `guid` on `world` complete with `spent`.
#[reducer]
pub fn debug_auction_answer(
    ctx: &ReducerContext,
    world: Identity,
    operation: u64,
    guid: u64,
    spent: u32,
    before_calls: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::answer(
        ctx,
        world,
        operation,
        guid,
        spent,
        before_calls,
    )
}

/// On a World Shard, lists Item `item_guid` from the bags of in-world `seller`.
#[reducer]
pub fn debug_auction_list_from_bags(
    ctx: &ReducerContext,
    seller: u64,
    item_guid: u64,
    start_bid: u32,
    buyout: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::list_from_bags(
        ctx, seller, item_guid, start_bid, buyout,
    )?;
    Ok(())
}

/// On a World Shard, cancels Listing `id` of in-world `seller`.
#[reducer]
pub fn debug_auction_cancel(ctx: &ReducerContext, seller: u64, id: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::cancel(ctx, seller, id)?;
    Ok(())
}

/// On a World Shard, asks for list page `kind` for in-world `guid`, whose connection is its guid.
#[reducer]
pub fn debug_auction_query(
    ctx: &ReducerContext,
    guid: u64,
    kind: u8,
    body: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::query(ctx, guid, kind, body)
}

/// On the Realm Shard, answers list request `operation` of `guid` on `world` with an empty page.
#[reducer]
pub fn debug_auction_page(
    ctx: &ReducerContext,
    world: Identity,
    operation: u64,
    guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_auction::fixture_parts::page(ctx, world, operation, guid)
}

/// Deletes `database` from this Shard's Peer Shards without waiting for its work, as a Shard that
/// no longer lists another would.
#[reducer]
pub fn debug_forget_peer_shard(ctx: &ReducerContext, database: Identity) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::peer::game_peer_shard;
    ctx.db.game_peer_shard().database().delete(database);
    Ok(())
}

/// On a World Shard, closes `charter` of `guid` as a guild transaction from before Peer Calls:
/// queued in their outbox, or refused and waiting to go again when `refused`.
#[reducer]
pub fn debug_close_charter_before_calls(
    ctx: &ReducerContext,
    guid: u64,
    charter: u64,
    refused: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_petition::fixture_parts::close_before_calls(ctx, guid, charter, refused)
}

/// What each kind 7 call of a fixture Character settled as on its World Shard.
#[table(accessor = game_debug_party_settled)]
pub struct PartySettled {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub actor: u64,
    pub call: String,
    pub outcome: String,
}

crate::outside_table_catalog!(game_debug_party_settled);

/// Each Realm chat line the Realm Shard relayed; unlike `game_realm_chat_event`, nothing reaps it.
#[table(accessor = game_debug_realm_chat_line)]
pub struct RealmChatLineSeen {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub speaker: u64,
    pub message: String,
    pub recipients: Vec<u64>,
}

crate::outside_table_catalog!(game_debug_realm_chat_line);

pub(in crate::native) fn realm_chat_line(
    ctx: &ReducerContext,
    line: &crate::realm_chat::RealmChatLine,
) {
    ctx.db
        .game_debug_realm_chat_line()
        .insert(RealmChatLineSeen {
            id: 0,
            speaker: line.speaker_guid,
            message: line.message.clone(),
            recipients: line.recipients.clone(),
        });
}

pub(in crate::native) fn party_settled(
    ctx: &ReducerContext,
    actor: u64,
    call: String,
    outcome: &str,
) {
    ctx.db.game_debug_party_settled().insert(PartySettled {
        id: 0,
        actor,
        call,
        outcome: outcome.into(),
    });
}

/// On a World Shard, sends client packet `opcode` with `body` as a Group request of fixture
/// Character `guid`, whose World Session is its guid.
#[reducer]
pub fn debug_party_command(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_party::fixture_parts::command(ctx, guid, opcode, body)
}

/// On a World Shard, sends a Realm chat line of fixture Character `guid`, or records the Refusal
/// that stops it here.
#[reducer]
pub fn debug_party_chat(
    ctx: &ReducerContext,
    guid: u64,
    kind: u8,
    language: u32,
    message: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_party::fixture_parts::chat(ctx, guid, kind, language, message)
}

/// On a World Shard, sends Meeting Stone request `request` (0 join `area`, 1 leave, 2 info) of
/// fixture Character `guid`.
#[reducer]
pub fn debug_meeting_stone(
    ctx: &ReducerContext,
    guid: u64,
    request: u8,
    area: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_party::fixture_parts::stone(ctx, guid, request, area)
}

/// On a World Shard, sends a Package Group invite of `guid` to `target` under an authority the
/// Realm Shard never admitted.
#[reducer]
pub fn debug_package_party_invite(
    ctx: &ReducerContext,
    guid: u64,
    target: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_party::fixture_parts::package_invite(ctx, guid, target)
}

/// On a World Shard, queues client packet `opcode` with `body` of fixture Character `guid` in the
/// outbox from before Peer Calls.
#[reducer]
pub fn debug_party_before_calls(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u32,
    body: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_party::fixture_parts::before_calls(ctx, guid, opcode, body)
}

/// Counts by lane: on the Realm Shard, the deliveries it queued (`delivery`, one per recipient) and
/// the Fan-outs (`fan_out`, one per World Shard); on a World Shard, the World Sessions its Fan-outs
/// reached (`reached`).
#[table(accessor = game_debug_outbox_count)]
pub struct OutboxCount {
    #[primary_key]
    pub lane: String,
    pub rows: u64,
}

crate::outside_table_catalog!(game_debug_outbox_count);

pub(in crate::native) fn count_outbox(ctx: &ReducerContext, lane: &str) {
    count_outbox_by(ctx, lane, 1);
}

pub(in crate::native) fn count_outbox_by(ctx: &ReducerContext, lane: &str, by: u64) {
    let counts = ctx.db.game_debug_outbox_count();
    let rows = counts
        .lane()
        .find(lane.to_string())
        .map_or(0, |row| row.rows);
    counts.lane().delete(lane.to_string());
    counts.insert(OutboxCount {
        lane: lane.into(),
        rows: rows + by,
    });
}

/// On the Realm Shard, seats fixture Characters `first..first + count` online on `world` as
/// members of guild `guild_id` at rank 0, with the facts a World Shard would report.
#[reducer]
pub fn debug_seat_guild_members(
    ctx: &ReducerContext,
    guild_id: u32,
    first: u64,
    count: u32,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::guild::GuildMember;
    use crate::native::realm_party::{game_party_character, PartyCharacter};
    debug_seat_on_world(ctx, first, count, world)?;
    for guid in first..first + u64::from(count) {
        ctx.db.game_party_character().guid().delete(guid);
        ctx.db.game_party_character().insert(PartyCharacter {
            guid,
            account_id: guid,
            connection: u128::from(guid),
            world,
            name: format!("Member{guid}"),
            race: 1,
            class: 1,
            chat_tag: 0,
            identity: crate::tables::RETIRED_OWNER_IDENTITY,
            online: true,
            stats: None,
            revision: crate::native::directory::revision(ctx),
        });
        GuildMember::delete(ctx, guid);
        GuildMember {
            character_guid: guid,
            guild_id,
            rank_id: 0,
            name: format!("Member{guid}"),
            public_note: String::new(),
            officer_note: String::new(),
            realm_account_id: guid,
            joined_micros: 0,
        }
        .insert(ctx);
    }
    Ok(())
}

/// On a World Shard, gives fixture Characters `first..first + count` an Account and a World
/// Session in the world, on connection `guid`, as the conformance fixture admits them.
#[cfg(feature = "conformance_test_fixture")]
#[reducer]
pub fn debug_world_sessions(ctx: &ReducerContext, first: u64, count: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    crate::native::realm_communication::fixture_parts::world_sessions(ctx, first, count);
    Ok(())
}

/// On a World Shard, sends one guild line of `speaker` to `first..first + count` here, as a
/// Fan-out from the Realm Shard does, and records how many it reached as lane "reached".
#[reducer]
pub fn debug_fan_out(
    ctx: &ReducerContext,
    speaker: u64,
    first: u64,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    let reached =
        crate::native::realm_communication::fixture_parts::fan_out(ctx, speaker, first, count);
    count_outbox_by(ctx, "reached", reached as u64);
    Ok(())
}

/// On a World Shard, hands the line of Realm Fan-out `fan_out_id` back for fixture Character `guid`.
#[reducer]
pub fn debug_hand_back(ctx: &ReducerContext, fan_out_id: u64, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_communication::fixture_parts::hand_back(ctx, fan_out_id, guid);
    Ok(())
}

/// Whether the Realm Shard's once-a-second look at kept hand-backs is off, so only a directory move
/// or the end of a World Session moves them.
#[table(accessor = game_debug_handed_back_recheck)]
pub struct HandedBackRecheck {
    #[primary_key]
    pub id: u8,
}

crate::outside_table_catalog!(game_debug_handed_back_recheck);

pub(in crate::native) fn recheck_off(ctx: &ReducerContext) -> bool {
    ctx.db
        .game_debug_handed_back_recheck()
        .id()
        .find(0)
        .is_some()
}

#[reducer]
pub fn debug_set_handed_back_recheck(ctx: &ReducerContext, on: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let off = ctx.db.game_debug_handed_back_recheck();
    off.id().delete(0);
    if !on {
        off.insert(HandedBackRecheck { id: 0 });
    }
    Ok(())
}

/// On a World Shard, records that a Transfer released fixture Character `guid`'s connection.
#[reducer]
pub fn debug_released(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_communication::fixture_parts::released(ctx, guid);
    Ok(())
}

/// On a World Shard, adopts fixture Character `guid`'s Handoff as a reaped Instance does.
#[reducer]
pub fn debug_depart_at_adoption(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_communication::fixture_parts::depart_at_adoption(ctx, guid);
    Ok(())
}

/// On the Realm Shard, sends one line to fixture Character `guid` as a Fan-out.
#[reducer]
pub fn debug_fan_out_line(ctx: &ReducerContext, guid: u64, parkable: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_communication::fixture_parts::line(ctx, guid, parkable);
    Ok(())
}

/// On the Realm Shard, sends fixture Characters `first..first + count` one Realm Chat Line that
/// never expires.
#[reducer]
pub fn debug_lasting_fan_out_line(
    ctx: &ReducerContext,
    first: u64,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    crate::native::realm_communication::fixture_parts::lasting_line(ctx, first, count);
    Ok(())
}

/// On a World Shard, gives fixture Characters `first..first + count` a Handoff that waits for
/// adoption, so a Fan-out to them parks its line.
#[reducer]
pub fn debug_await_adoption(ctx: &ReducerContext, first: u64, count: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(first, count, 0)?;
    crate::native::realm_communication::fixture_parts::await_adoption(ctx, first, count);
    Ok(())
}

/// On the Realm Shard, has seated fixture Character `speaker` say `count` guild lines in one
/// reducer, as `count` kind 7 Chat calls would, so they queue at once.
#[reducer]
pub fn debug_guild_lines(ctx: &ReducerContext, speaker: u64, count: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::realm_chat::{RealmChatRequest, SpeakerFacts};
    check_batch(0, count, 0)?;
    for line in 0..count {
        crate::realm_chat::apply_chat(
            ctx,
            speaker,
            RealmChatRequest {
                kind: lyracore_shared::chat::chat_kind::GUILD,
                language: lyracore_shared::chat::language::COMMON,
                channel_name: String::new(),
                target_guid: 0,
                message: format!("line {line}"),
                speaker: SpeakerFacts {
                    race: 1,
                    chat_tag: 0,
                },
            },
        )
        .map_err(|refusal| refusal.as_tag().to_string())?;
    }
    Ok(())
}

/// On the Realm Shard, sends `world` a guild line Fan-out for fixture Character `recipient` that
/// has already expired.
#[reducer]
pub fn debug_fan_out_expired(
    ctx: &ReducerContext,
    world: Identity,
    recipient: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::native::realm_communication::fixture_parts::expired(ctx, world, recipient)
}
