use std::collections::BTreeSet;

use spacetimedb::{table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table};

use super::{
    directory::{self, CharacterProfile},
    package_guild::{self, PackageGuildInvitation},
    peer_call::{
        self,
        report::{self, Built, ReportKey},
        CallKind,
    },
    realm_guild::{self, GuildMembershipProjection},
    realm_party::{self, ReportedGroupEvent},
};
use crate::peer::{realm_shard, require_sender};

/// The Realm Shard's Peer Report to one World Shard: the current state of every key it carries,
/// and the Group events after the last one that World Shard accepted.
#[derive(SpacetimeType)]
pub struct RealmReport {
    revision: u64,
    profiles: Vec<CharacterProfile>,
    guilds: Vec<realm_guild::GuildReport>,
    memberships: Vec<GuildMembershipProjection>,
    group: realm_party::GroupReport,
    invitations: Vec<PackageGuildInvitation>,
}

/// Marks `keys` changed for every World Shard and forgets their failures and holds, so an Operator
/// replay after a World Shard was repaired sends them at once.
pub(super) fn changed_afresh(ctx: &ReducerContext, keys: &[ReportKey]) {
    for world in directory::worlds(ctx) {
        peer_call::report::mark_afresh(ctx, world, keys);
    }
}

/// Marks `keys` changed for every World Shard; false when this Shard has none.
pub(super) fn changed(ctx: &ReducerContext, keys: &[ReportKey]) -> bool {
    let worlds = directory::worlds(ctx);
    for world in &worlds {
        peer_call::report::mark(ctx, *world, keys);
    }
    !worlds.is_empty()
}

/// A replay of every key to one World Shard, marked in batches so that no reducer call scales with
/// the Realm's size. `stage` is the table it walks; `after` the last subject it marked there.
#[table(accessor = game_peer_report_replay, scheduled(replay_peer_report))]
pub struct PeerReportReplay {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub peer: Identity,
    pub stage: u8,
    pub after: u64,
}

/// The newest Group event a World Shard applied from each Realm Shard's Peer Reports, so a report
/// sent again after its result was lost plays no event twice.
#[table(accessor = game_peer_report_seen_event)]
pub struct SeenEvent {
    #[primary_key]
    pub realm: Identity,
    pub event: u64,
}

crate::outside_table_catalog!(game_peer_report_replay, game_peer_report_seen_event);
crate::virtual_clock_exempt!(game_peer_report_replay);

const REPLAY_BATCH: usize = 512;

/// Marks every key for `world` from the start, so a World Shard that just became a World Shard of
/// this Realm, or became one again, receives the Realm Shard's whole state. A Group goes with the
/// Group Characters of its members.
pub(crate) fn report_everything(ctx: &ReducerContext, world: Identity) {
    super::realm_events::replay(ctx, world);
    super::ticket::queue::replay(ctx, world);
    super::session_population::changed(ctx);
    let replays = ctx.db.game_peer_report_replay();
    replays.peer().delete(world);
    replays.insert(PeerReportReplay {
        id: 0,
        scheduled_at: ctx.timestamp.into(),
        peer: world,
        stage: 0,
        after: 0,
    });
}

pub(super) fn forget_replay(ctx: &ReducerContext, world: Identity) {
    ctx.db.game_peer_report_replay().peer().delete(world);
}

// A scheduled row whose reducer leaves it unchanged is deleted, so each batch rewrites or deletes it.
#[spacetimedb::reducer]
pub fn replay_peer_report(ctx: &ReducerContext, replay: PeerReportReplay) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let replays = ctx.db.game_peer_report_replay();
    let Some(replay) = replays.id().find(replay.id) else {
        return;
    };
    if !crate::peer::is_peer(ctx, replay.peer) {
        replays.id().delete(replay.id);
        return;
    }
    let (keys, next) = replay_batch(ctx, replay.peer, replay.stage, replay.after);
    peer_call::report::mark_afresh(ctx, replay.peer, &keys);
    match next {
        Some((stage, after)) => {
            replays.id().update(PeerReportReplay {
                scheduled_at: ctx.timestamp.into(),
                stage,
                after,
                ..replay
            });
        }
        None => {
            replays.id().delete(replay.id);
        }
    }
}

/// The keys of at most `REPLAY_BATCH` rows of `stage` after subject `after`, and where the next
/// batch starts, or `None` after the last stage. Each table's two-column `replay_order` index gives
/// the range scan; SpacetimeDB 2.14.0 merges a one-column index on a primary key into the key's
/// unique index, which has none.
fn replay_batch(
    ctx: &ReducerContext,
    world: Identity,
    stage: u8,
    after: u64,
) -> (Vec<ReportKey>, Option<(u8, u64)>) {
    use super::{
        directory::{game_character_directory, game_character_profile},
        realm_guild::{game_guild_membership_projection, game_guild_projection},
        realm_party::game_party_character,
    };
    use crate::package_account::game_package_account;
    let from = after.saturating_add(1);
    let guild_from = from.min(u32::MAX.into()) as u32;
    let db = &ctx.db;
    if stage == 1 {
        return (Vec::new(), Some(project_local_guilds(ctx, guild_from)));
    }
    let rows: Vec<(u64, Option<ReportKey>)> = match stage {
        0 => (db.game_party_character().replay_order().filter(from..))
            .take(REPLAY_BATCH)
            .map(|row| (row.guid, Some(ReportKey::GroupCharacter(row.guid))))
            .collect(),
        2 => (db
            .game_guild_projection()
            .replay_order()
            .filter(guild_from..))
        .take(REPLAY_BATCH)
        .map(|row| (row.guild_id.into(), Some(ReportKey::Guild(row.guild_id))))
        .collect(),
        3 => (db
            .game_guild_membership_projection()
            .replay_order()
            .filter(from..))
        .take(REPLAY_BATCH)
        .map(|row| (row.guid, Some(ReportKey::GuildMembership(row.guid))))
        .collect(),
        4 => (db.game_character_profile().replay_order().filter(from..))
            .take(REPLAY_BATCH)
            .map(|row| (row.guid, Some(ReportKey::Profile(row.guid))))
            .collect(),
        5 => (db.game_character_directory().replay_order().filter(from..))
            .take(REPLAY_BATCH)
            .map(|entry| {
                let package = entry.world == world
                    && (db.game_package_account().account_id())
                        .find(entry.account_id)
                        .is_some();
                let key = package.then_some(ReportKey::PackageGuildInvitation(entry.guid));
                (entry.guid, key)
            })
            .collect(),
        _ => return (Vec::new(), None),
    };
    let next = match rows.last() {
        Some((last, _)) if rows.len() == REPLAY_BATCH => Some((stage, *last)),
        _ => Some((stage + 1, 0)),
    };
    (rows.into_iter().filter_map(|(_, key)| key).collect(), next)
}

/// Projects the Realm Shard's guilds from before its Shard role, from guild `from` on, with a
/// membership record for each member, until about `REPLAY_BATCH` guilds and members are done; the
/// next stages then report them. Returns where the replay goes on.
fn project_local_guilds(ctx: &ReducerContext, from: u32) -> (u8, u64) {
    use super::realm_guild::game_guild_projection;
    use crate::guild::{game_guild, game_guild_member};
    let guilds: Vec<u32> = (ctx.db.game_guild().replay_order().filter(from..))
        .take(REPLAY_BATCH)
        .map(|guild| guild.guild_id)
        .collect();
    let mut done = 0;
    for &guild_id in &guilds {
        if done >= REPLAY_BATCH {
            return (1, u64::from(guild_id) - 1);
        }
        done += 1;
        if ctx
            .db
            .game_guild_projection()
            .guild_id()
            .find(guild_id)
            .is_some()
        {
            continue;
        }
        let members: Vec<_> = (ctx.db.game_guild_member().by_guild().filter(guild_id))
            .map(|member| member.character_guid)
            .collect();
        done += members.len();
        for guid in members {
            realm_guild::member_changed(ctx, guid);
        }
        realm_guild::publish(ctx, BTreeSet::from([guild_id]));
    }
    match guilds.last() {
        Some(&last) if guilds.len() == REPLAY_BATCH => (1, last.into()),
        _ => (2, 0),
    }
}

/// Builds the next report from the first of `keys` and at most `event_cap` Group events after
/// `accepted_event`. Events go first: a report carries keys only with every pending event, so no key
/// built after an event reaches the World Shard before it.
pub(super) fn build(
    ctx: &ReducerContext,
    keys: &[ReportKey],
    accepted_event: u64,
    event_cap: usize,
) -> Built {
    let events = realm_party::reported_events_after(ctx, accepted_event);
    let event_ids: Vec<_> = events
        .iter()
        .take(event_cap)
        .map(|event| event.id)
        .collect();
    if keys.is_empty() && event_ids.is_empty() {
        return Built::Nothing;
    }
    let revision = directory::revision(ctx);
    report::fit(
        CallKind::RankedRealmReport,
        keys.len(),
        &event_ids,
        events.len(),
        |key_count, event_count| {
            let report = assemble(
                ctx,
                revision,
                &keys[..key_count],
                events[..event_count].to_vec(),
            );
            let ranks = report
                .group
                .accounts()
                .into_iter()
                .map(|account_id| AccountRank {
                    account_id,
                    security: crate::auth::gm_level(ctx, account_id),
                })
                .collect();
            RankedRealmReport { report, ranks }
        },
    )
}

fn assemble(
    ctx: &ReducerContext,
    revision: u64,
    keys: &[ReportKey],
    events: Vec<ReportedGroupEvent>,
) -> RealmReport {
    let (mut groups, mut characters) = (BTreeSet::new(), BTreeSet::new());
    let (mut guilds, mut memberships, mut profiles, mut invitations) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for key in keys {
        match *key {
            ReportKey::Group(id) => {
                groups.insert(id);
            }
            ReportKey::GroupCharacter(guid) => {
                characters.insert(guid);
            }
            ReportKey::Guild(id) => guilds.push(id),
            ReportKey::GuildMembership(guid) => memberships.push(guid),
            ReportKey::Profile(guid) => profiles.push(guid),
            ReportKey::PackageGuildInvitation(guid) => invitations.push(guid),
            ReportKey::CharacterFacts(_) | ReportKey::CharacterGuildFacts(_) => {}
        }
    }
    let memberships = realm_guild::reported_memberships(ctx, &memberships);
    // A membership goes with its guild, so a World Shard never holds a member of a guild it has not
    // projected, even when the guild's own key waits behind it.
    let guilds: BTreeSet<_> = (guilds.into_iter())
        .chain(memberships.iter().map(|record| record.guild_id))
        .filter(|guild_id| *guild_id != 0)
        .collect();
    let guilds: Vec<_> = guilds.into_iter().collect();
    RealmReport {
        revision,
        profiles: directory::reported_profiles(ctx, &profiles),
        guilds: realm_guild::reported_guilds(ctx, &guilds),
        memberships,
        group: realm_party::group_report(ctx, groups, characters, events),
        invitations: package_guild::reported_invitations(ctx, &invitations, revision),
    }
}

#[derive(SpacetimeType)]
struct AccountRank {
    account_id: u64,
    security: u8,
}

#[derive(SpacetimeType)]
pub(super) struct RankedRealmReport {
    report: RealmReport,
    ranks: Vec<AccountRank>,
}

// Social visibility only. Remote ranks must never grant local operator permissions.
#[table(accessor=game_remote_social_rank)]
pub struct RemoteSocialRank {
    #[primary_key]
    pub account_id: u64,
    pub security: u8,
    pub revision: u64,
}
crate::outside_table_catalog!(game_remote_social_rank);

pub(super) fn apply_ranked(ctx: &ReducerContext, ranked: RankedRealmReport) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let table = ctx.db.game_remote_social_rank();
    let revision = ranked.report.revision;
    for AccountRank {
        account_id,
        security,
    } in ranked.ranks
    {
        if table
            .account_id()
            .find(account_id)
            .is_some_and(|old| old.revision > revision)
        {
            continue;
        }
        table.account_id().delete(account_id);
        table.insert(RemoteSocialRank {
            account_id,
            security,
            revision,
        });
    }
    apply(ctx, ranked.report)
}

pub(super) fn apply(ctx: &ReducerContext, mut report: RealmReport) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let seen = ctx.db.game_peer_report_seen_event();
    let realm = ctx.sender();
    let last = seen.realm().find(realm).map_or(0, |row| row.event);
    if let Some(newest) = realm_party::drop_events_through(&mut report.group, last) {
        seen.realm().delete(realm);
        seen.insert(SeenEvent {
            realm,
            event: newest,
        });
    }
    #[cfg(feature = "package_test_fixture")]
    {
        let guids = report.profiles.iter().map(|profile| profile.guid);
        if peer_call::fixture::poisoned(ctx, guids.chain(report.group.recipients())) {
            spacetimedb::trap("a debug poison subject is in this Peer Report");
        }
        peer_call::fixture::report_received(ctx, report.profiles.len(), &report.group);
    }
    directory::observe_revision(ctx, report.revision);
    realm_guild::project_report(ctx, report.revision, report.guilds, report.memberships);
    realm_party::apply_group(ctx, report.revision, report.group)?;
    // A profile tombstone drops the Group copy, so it applies after the Group part.
    directory::project_profiles(ctx, report.profiles);
    package_guild::project_invitations(ctx, report.invitations);
    Ok(())
}

pub(super) fn stored_event_mark(ctx: &ReducerContext) -> u64 {
    realm_party::stored_event_mark(ctx)
}

pub(super) fn has_event_after(ctx: &ReducerContext, accepted_event: u64) -> bool {
    !realm_party::reported_events_after(ctx, accepted_event).is_empty()
}

/// Logs the Group event that `world` failed to apply alone, which its reports then skip.
pub(super) fn log_dropped_event(ctx: &ReducerContext, world: Identity, event: u64) {
    match realm_party::reported_event(ctx, event) {
        Some((kind, recipient, group)) => spacetimedb::log::error!(
            "Group event {event} of kind {kind} for Character {recipient} in Group {group} failed \
             alone on {world} three times; it is dropped"
        ),
        None => spacetimedb::log::error!(
            "Group event {event} failed alone on {world} three times; it is dropped"
        ),
    }
}

pub(super) fn forget_accepted_events(ctx: &ReducerContext) {
    realm_party::forget_reported_events(ctx, peer_call::report::oldest_accepted_event(ctx));
}
