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
    }
    Ok(())
}
