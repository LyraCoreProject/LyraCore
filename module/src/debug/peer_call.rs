use spacetimedb::{reducer, table, ReducerContext, Table};

/// While a row exists, this Shard answers every Peer Call as Undelivered, as an older Module would.
#[table(accessor = game_debug_peer_call_outage)]
pub struct PeerCallOutage {
    #[primary_key]
    pub id: u8,
}

pub(crate) fn outage(ctx: &ReducerContext) -> bool {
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
