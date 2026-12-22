//! What the Host runs before anything else when it opens a Shard.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use spacetimedb::{reducer, ReducerContext, Table};

use crate::creatures::tick::{game_creature_tick_cursor, CreatureTickCursor};

type RowCount = fn(&ReducerContext) -> u64;

/// Every Volatile Table and its row count. The comment on an entry says how its rows come back.
pub(crate) const VOLATILE_TABLES: &[(&str, RowCount)] = &[
    // The Shard Start inserts the first tick, and nothing else inserts the row.
    ("game_creature_tick_cursor", |ctx: &ReducerContext| {
        ctx.db.game_creature_tick_cursor().count()
    }),
];

/// The Host calls this as the database itself, before it ends stale connections, starts schedules
/// or admits a client.
#[reducer]
pub fn native_shard_start(ctx: &ReducerContext) -> Result<(), String> {
    if ctx.sender() != ctx.database_identity() {
        crate::helpers::require_operator(ctx)?;
        return Err("only the Host starts a Shard".into());
    }
    start(ctx)
}

pub(crate) fn start(ctx: &ReducerContext) -> Result<(), String> {
    if let Some((table, _)) = VOLATILE_TABLES.iter().find(|(_, rows)| rows(ctx) != 0) {
        return Err(format!(
            "`{table}` holds rows from before this start, so a Host without Volatile Tables wrote \
             this database; start with a new one"
        ));
    }
    ctx.db
        .game_creature_tick_cursor()
        .insert(CreatureTickCursor { id: 0, tick: 0 });
    Ok(())
}
