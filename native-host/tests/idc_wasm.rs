mod remote;

use spacetimedb::{ReducerContext, Table, reducer, table};

#[table(accessor = received)]
struct Received {
    #[primary_key]
    #[auto_inc]
    id: u64,
    kind: u16,
}

#[table(accessor = echo, outbox(remote::idc_peer_call))]
struct Echo {
    #[primary_key]
    #[auto_inc]
    id: u64,
    #[target]
    target: remote::Identity,
    kind: u16,
    payload: Vec<u8>,
    attempt: u32,
}

#[reducer]
fn idc_peer_call(ctx: &ReducerContext, kind: u16, payload: Vec<u8>, attempt: u32) {
    ctx.db.received().insert(Received { id: 0, kind });
    ctx.db.echo().insert(Echo {
        id: 0,
        target: remote::Identity(ctx.sender()),
        kind: kind + 1,
        payload,
        attempt,
    });
}
