use std::collections::BTreeSet;

use spacetimedb::{sats::bsatn, ReducerContext, SpacetimeType};

use super::{
    directory::{self, CharacterProfile},
    package_guild::{self, PackageGuildInvitation},
    peer_call::{self, report::ReportKey},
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

// The host refuses an IDC message over axum's 2 MiB body limit and resends it forever without a
// result, so a report stays well below it.
const MAX_REPORT_BYTES: usize = 1 << 20;
const MAX_REPORT_KEYS: usize = 256;
const MAX_REPORT_EVENTS: usize = 256;

pub(super) struct Report {
    pub(super) payload: Vec<u8>,
    /// How many of the keys, in order, the report carries.
    pub(super) keys: usize,
    /// The newest Group event the report carries, or 0.
    pub(super) last_event: u64,
}

/// What alone exceeds the report size, which the sender drops instead of blocking its lane.
pub(super) enum Skipped {
    Key,
    Event(u64),
}

pub(super) enum Built {
    Nothing,
    Report(Report),
    Oversized(Skipped),
}

/// Marks `keys` changed for every World Shard; false when this Shard has none.
pub(super) fn changed(ctx: &ReducerContext, keys: &[ReportKey]) -> bool {
    let worlds = directory::worlds(ctx);
    for world in &worlds {
        peer_call::report::mark(ctx, *world, keys);
    }
    !worlds.is_empty()
}

/// Builds the next report from the first of `keys` and the Group events after `accepted_event`.
pub(super) fn build(ctx: &ReducerContext, keys: &[ReportKey], accepted_event: u64) -> Built {
    let events = realm_party::reported_events_after(ctx, accepted_event);
    if keys.is_empty() && events.is_empty() {
        return Built::Nothing;
    }
    let revision = directory::revision(ctx);
    let (mut key_count, mut event_count) = (
        keys.len().min(MAX_REPORT_KEYS),
        events.len().min(MAX_REPORT_EVENTS),
    );
    loop {
        let report = assemble(
            ctx,
            revision,
            &keys[..key_count],
            events[..event_count].to_vec(),
        );
        let payload = bsatn::to_vec(&report).expect("a Peer Report encodes");
        if payload.len() <= MAX_REPORT_BYTES {
            return Built::Report(Report {
                payload,
                keys: key_count,
                last_event: events[..event_count].last().map_or(0, |event| event.id),
            });
        }
        (key_count, event_count) = match (key_count, event_count) {
            (1, 0) => return Built::Oversized(Skipped::Key),
            (0, 1) => return Built::Oversized(Skipped::Event(events[0].id)),
            (1, 1) => (1, 0),
            (keys, events) => (halve(keys), halve(events)),
        };
    }
}

fn halve(count: usize) -> usize {
    if count > 1 {
        count / 2
    } else {
        count
    }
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
        }
    }
    RealmReport {
        revision,
        profiles: directory::reported_profiles(ctx, &profiles),
        guilds: realm_guild::reported_guilds(ctx, &guilds),
        memberships: realm_guild::reported_memberships(ctx, &memberships),
        group: realm_party::group_report(ctx, groups, characters, events),
        invitations: package_guild::reported_invitations(ctx, &invitations, revision),
    }
}

pub(super) fn apply(ctx: &ReducerContext, report: RealmReport) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    #[cfg(feature = "package_test_fixture")]
    peer_call::fixture::report_received(ctx, report.profiles.len(), &report.group);
    directory::observe_revision(ctx, report.revision);
    directory::project_profiles(ctx, report.profiles);
    realm_guild::project_report(ctx, report.revision, report.guilds, report.memberships);
    realm_party::apply_group(ctx, report.revision, report.group)?;
    package_guild::project_invitations(ctx, report.invitations);
    Ok(())
}

pub(super) fn stored_event_mark(ctx: &ReducerContext) -> u64 {
    realm_party::stored_event_mark(ctx)
}

pub(super) fn has_event_after(ctx: &ReducerContext, accepted_event: u64) -> bool {
    !realm_party::reported_events_after(ctx, accepted_event).is_empty()
}

pub(super) fn forget_accepted_events(ctx: &ReducerContext) {
    realm_party::forget_reported_events(ctx, peer_call::report::oldest_accepted_event(ctx));
}
