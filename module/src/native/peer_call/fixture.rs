#![cfg(feature = "package_test_fixture")]

use spacetimedb::{reducer, table, Identity, ReducerContext, Table};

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

pub(super) fn outage(ctx: &ReducerContext) -> bool {
    ctx.db.game_debug_peer_call_outage().id().find(0).is_some()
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

    crate::helpers::require_operator(ctx)?;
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
        (CallKind::RealmReport, _) => return Err("Peer Reports had no outbox before".into()),
    }
    Ok(())
}

/// One Peer Report this Shard applied, by how many profiles it carried.
#[table(accessor = game_debug_peer_report_received)]
pub struct PeerReportReceived {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub profiles: u32,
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
        });
    for event in group.event_ids() {
        ctx.db
            .game_debug_peer_report_event()
            .insert(PeerReportEvent { id: 0, event });
    }
}

fn report_profile(ctx: &ReducerContext, guid: u64, name: &str) {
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
        deleted: false,
    });
    crate::native::realm_report::changed(ctx, &[super::report::ReportKey::Profile(guid)]);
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
    for guid in first..first + u64::from(count) {
        report_profile(ctx, guid, &name);
    }
    Ok(())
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
    use super::report::game_peer_report_due;
    crate::helpers::require_operator(ctx)?;
    report_profile(ctx, guid, &before);
    let due = (ctx.db.game_peer_report_due().peer().find(peer))
        .filter(|due| due.report == 0)
        .ok_or("a Peer Report to this peer is already in flight")?;
    super::report::send(ctx, due);
    report_profile(ctx, guid, &after);
    Ok(())
}

/// Stores `count` Group events for every World Shard's next Peer Report, as Group commands do.
#[reducer]
pub fn debug_store_group_events(ctx: &ReducerContext, count: u32) -> Result<(), String> {
    use crate::native::realm_party::{game_peer_report_group_event, ReportedGroupEvent};
    crate::helpers::require_operator(ctx)?;
    for world in crate::native::directory::worlds(ctx) {
        super::report::expect(ctx, world);
    }
    // Group event ids are never reused, and directory revisions only grow.
    for _ in 0..count {
        ctx.db
            .game_peer_report_group_event()
            .insert(ReportedGroupEvent {
                id: crate::native::directory::revision(ctx),
                recipient: 0,
                connection: 0,
                kind: lyracore_shared::group::event_kind::DECLINE,
                other: 0,
                payload: String::new(),
                expires_micros: ctx.timestamp.to_micros_since_unix_epoch() + 60_000_000,
            });
    }
    Ok(())
}
