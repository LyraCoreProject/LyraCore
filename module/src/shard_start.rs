//! What the Host runs before anything else when it opens a Shard.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use std::cell::Cell;
use std::collections::BTreeSet;

use spacetimedb::{reducer, ReducerContext, Table};

use crate::creatures::tick::{game_creature_tick_cursor, CreatureTickCursor};

type RowCount = fn(&ReducerContext) -> u64;

/// Every Volatile Table and its row count. The comment on an entry says how its rows come back.
const VOLATILE_TABLES: &[(&str, RowCount)] = &[
    // The Shard Start inserts the first tick.
    ("game_creature_tick_cursor", |ctx: &ReducerContext| {
        ctx.db.game_creature_tick_cursor().count()
    }),
];

const REFUSAL_INTERVAL_MICROS: i64 = 60_000_000;

/// The Host calls this as the database itself, before it ends stale connections, starts schedules
/// or admits a client. `volatile_tables` holds the stored name of each table it keeps in memory only.
#[reducer]
pub fn native_shard_start(
    ctx: &ReducerContext,
    volatile_tables: Vec<String>,
) -> Result<(), String> {
    require_host(ctx)?;
    require_listed(&volatile_tables)?;
    start(ctx)
}

/// The Host calls this on the new Module of a republish, before the migration. The database still has
/// the tables of the old Module, and a write would commit even if the migration then fails. So when
/// the Host is the caller, this must neither read nor write a table.
#[reducer]
pub fn native_shard_publish(
    ctx: &ReducerContext,
    volatile_tables: Vec<String>,
) -> Result<(), String> {
    require_host(ctx)?;
    require_listed(&volatile_tables)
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

/// The first tick shows that the Shard has started, because only [`start`] inserts it.
pub(crate) fn require_started(ctx: &ReducerContext) -> Result<(), String> {
    if ctx.db.game_creature_tick_cursor().id().find(0).is_some() {
        return Ok(());
    }
    Err(
        "this Shard has not started: the Host did not call `native_shard_start`; \
         open it with the Native Host of this release"
            .into(),
    )
}

/// [`require_started`] for a schedule that fires many times a second. The Host logs each refusal,
/// so this refuses once a minute and skips the other firings.
pub(crate) fn pass_may_run(ctx: &ReducerContext) -> Result<bool, String> {
    thread_local! {
        static REFUSED_MICROS: Cell<i64> = const { Cell::new(i64::MIN) };
    }
    let Err(reason) = require_started(ctx) else {
        return Ok(true);
    };
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    if now.saturating_sub(REFUSED_MICROS.get()) < REFUSAL_INTERVAL_MICROS {
        return Ok(false);
    }
    REFUSED_MICROS.set(now);
    Err(reason)
}

fn require_host(ctx: &ReducerContext) -> Result<(), String> {
    // A publisher can give the database its own identity, but calls over a connection.
    if ctx.sender() == ctx.database_identity() && ctx.connection_id().is_none() {
        return Ok(());
    }
    crate::helpers::require_operator(ctx)?;
    Err("only the Host may call this".into())
}

fn require_listed(volatile_tables: &[String]) -> Result<(), String> {
    let listed: Vec<_> = VOLATILE_TABLES.iter().map(|(table, _)| *table).collect();
    let differences = differences(volatile_tables, &listed);
    if differences.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the Volatile Tables of this Module are not the ones that `VOLATILE_TABLES` in \
         module/src/shard_start.rs lists: {}; see docs/danger-zones.md",
        differences.join(", ")
    ))
}

fn differences(volatile_tables: &[String], listed: &[&str]) -> Vec<String> {
    let kept: BTreeSet<&str> = volatile_tables.iter().map(String::as_str).collect();
    let listed: Vec<_> = listed
        .iter()
        .map(|table| format!("volatile_{table}"))
        .collect();
    let listed: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
    let unlisted = kept.difference(&listed);
    let durable = listed.difference(&kept);
    unlisted
        .map(|table| format!("`{table}` is volatile and not listed"))
        .chain(durable.map(|table| format!("`{table}` is listed and not volatile")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::differences;

    #[test]
    fn a_table_that_only_the_host_or_only_the_list_knows_is_named() {
        let listed = ["game_tick", "game_unit"];
        let found = |stored: &[&str]| {
            let stored: Vec<_> = stored.iter().map(|name| name.to_string()).collect();
            differences(&stored, &listed)
        };
        assert!(found(&["volatile_game_unit", "volatile_game_tick"]).is_empty());
        assert_eq!(
            found(&["volatile_game_unit", "volatile_rewards"]),
            [
                "`volatile_rewards` is volatile and not listed",
                "`volatile_game_tick` is listed and not volatile",
            ]
        );
    }
}
