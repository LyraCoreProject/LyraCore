//! What the Host runs before anything else when it opens a Shard, and last before it stops one.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use std::cell::Cell;
use std::collections::BTreeSet;

use spacetimedb::{reducer, ReducerContext, Table};

use crate::creatures::tick::{game_creature_tick_cursor, CreatureTickCursor};
use crate::{game_world_entity, WorldEntity};

/// Empties a table and returns how many rows it held.
type Clear = fn(&ReducerContext) -> u64;

/// Every Volatile Table and how to empty it. The comment on an entry says how its rows come back.
const VOLATILE_TABLES: &[(&str, Clear)] = &[
    // The Shard Start inserts the first tick.
    ("game_creature_tick_cursor", |ctx: &ReducerContext| {
        ctx.db.game_creature_tick_cursor().clear()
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
    start(ctx);
    #[cfg(feature = "debug_reducers")]
    crate::debug::break_shard_start(ctx)?;
    Ok(())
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

/// The Host calls this as the database itself when it stops on purpose, and lets nothing else run
/// on the Shard afterwards. A crash skips it, so no other code may depend on it.
#[reducer]
pub fn native_shard_stop(ctx: &ReducerContext) -> Result<(), String> {
    require_host(ctx)?;
    #[cfg(feature = "debug_reducers")]
    crate::debug::fail_broken_shard_stop()?;
    // Every player body, that of a lost connection and one without a World Session included.
    let bodies = ctx.db.game_world_entity().by_entry().filter(0u32);
    for body in bodies.filter(|body| body.is_player()) {
        if crate::transfer::is_in_transit(ctx, body.guid) {
            continue;
        }
        crate::character::checkpoint_entity(ctx, &body);
    }
    Ok(())
}

/// Can run again on its own result. The Volatile Tables hold rows if the last start committed but the
/// Shard stayed closed, and a publish then repaired it.
pub(crate) fn start(ctx: &ReducerContext) {
    for (_, clear) in VOLATILE_TABLES {
        clear(ctx);
    }
    ctx.db
        .game_creature_tick_cursor()
        .insert(CreatureTickCursor { id: 0, tick: 0 });
    end_stays(ctx);
    end_last_run(ctx);
    for settle in crate::GAME_HOOKS_ON_SHARD_START {
        settle(ctx, &crate::hooks::ShardStartPayload);
    }
}

/// Ends what vmangos holds in the memory of its world process and builds anew in the next.
fn end_last_run(ctx: &ReducerContext) {
    crate::items::vendor_stock::clear(ctx);
    crate::creatures::eventai::mobility::clear_on_restart(ctx);
    crate::native::logon::refresh_realms(ctx);
    crate::native::admission::reset_statistics(ctx);
    crate::instance::blackwing_lair::restart(ctx);
    crate::instance::molten_core::restart(ctx);
    crate::game_events::restart(ctx);
    crate::combat::death::clear_alerts(ctx);
    crate::native::ticket::restart(ctx);
    crate::guild::recover_ranks(ctx);
    crate::mail_timer::recover_on_startup(ctx);
    crate::pvp::silithyst::reset(ctx);
    crate::pvp::plaguelands::reset(ctx);
}

/// Ends whatever kept a Character in the world before this start. The units of Characters go first,
/// because the saved Character is the only copy that a restart keeps.
fn end_stays(ctx: &ReducerContext) {
    let units: Vec<u64> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(WorldEntity::is_player)
        .map(|unit| unit.guid)
        .collect();
    for guid in units {
        WorldEntity::delete(ctx, guid);
    }
    crate::native::end_sessions_at_restart(ctx);
    crate::battleground::end_all(ctx);
    crate::character::depart_at_restart(ctx);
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
    if crate::helpers::called_by_host(ctx) {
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
