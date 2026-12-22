//! What the Host runs before anything else when it opens a Shard.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use spacetimedb::{reducer, ReducerContext, Table};

use crate::creatures::tick::game_creature_tick_cursor;

/// Every Volatile Table and its row count. The comment on an entry says how its rows come back.
pub(crate) const VOLATILE_TABLES: &[(&str, fn(&ReducerContext) -> u64)] = &[
    // The next sliced creature pass inserts the row again.
    ("game_creature_tick_cursor", |ctx: &ReducerContext| {
        ctx.db.game_creature_tick_cursor().count()
    }),
];

/// The Host calls this before it ends stale connections, starts schedules or admits a client.
#[reducer]
pub fn native_shard_start(ctx: &ReducerContext) -> Result<(), String> {
    if ctx.sender() != ctx.database_identity() {
        return Err("only the Host starts a Shard".into());
    }
    match VOLATILE_TABLES.iter().find(|(_, rows)| rows(ctx) != 0) {
        Some((table, _)) => Err(format!(
            "`{table}` holds rows from before this start, so a Host without Volatile Tables wrote \
             this database; start with a new one"
        )),
        None => Ok(()),
    }
}
