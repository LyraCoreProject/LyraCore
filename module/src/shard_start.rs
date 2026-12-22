//! What the Host runs before anything else when it opens a Shard, and last before it stops one.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::log_stopwatch::LogStopwatch;
use spacetimedb::sys::{datastore_clear, table_id_from_name};
use spacetimedb::{log, reducer, ReducerContext, Table};

use crate::creatures::tick::{game_creature_tick_cursor, CreatureTickCursor};
use crate::restart_tables::EMPTIED;
use crate::{game_creature_spawn, game_world_entity};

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
    start(ctx)?;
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
pub(crate) fn start(ctx: &ReducerContext) -> Result<(), String> {
    let _all = LogStopwatch::new("shard start");
    let before = timed("compare before", || living(ctx));
    timed("sessions", || {
        // The saved Character is the only copy that a restart keeps, so no step may see a unit.
        clear("game_world_entity")?;
        crate::native::end_sessions_at_restart(ctx);
        Ok::<_, String>(())
    })?;
    let emptied = timed("empty", || empty(ctx))?;
    ctx.db
        .game_creature_tick_cursor()
        .insert(CreatureTickCursor { id: 0, tick: 0 });
    timed("loot, auras and duels", || {
        crate::loot::settle_at_restart(ctx);
        crate::spell::tables::forget_creatures(ctx);
        crate::duel::end_all(ctx);
    });
    timed("departures", || {
        crate::battleground::end_all(ctx);
        crate::character::depart_at_restart(ctx);
        // The departures were the last to ask what held an Aura or a unit.
        AURA_HOLDERS
            .iter()
            .try_for_each(|table| clear(table).map(drop))
    })?;
    timed("objects", || {
        crate::gameobject::script::remove_summoned(ctx);
        crate::gameobject::release_chests_at_restart(ctx);
        clear("game_hunter_trap")
    })?;
    let unloaded = timed("runs", || {
        let unloaded = crate::instance::unload_all(ctx);
        crate::encounter::sweep_encounter_state(ctx, 0);
        unloaded
    });
    timed("events", || crate::game_events::restart(ctx));
    let placed = timed("creatures", || crate::creatures::place_all(ctx));
    timed("services", || start_services(ctx));
    timed("packages", || {
        for settle in crate::GAME_HOOKS_ON_SHARD_START {
            settle(ctx, &crate::hooks::ShardStartPayload);
        }
    });
    log::info!(
        "shard start: {emptied} rows emptied, {unloaded} Instances unloaded, {placed} creatures placed"
    );
    timed("compare after", || compare(ctx, &before));
    Ok(())
}

/// What holds an Aura or a unit up. `character::depart_at_restart` reads these tables, and no row
/// has a meaning after it.
const AURA_HOLDERS: [&str; 4] = [
    "game_area_aura_copy",
    "game_area_aura_source",
    "game_charm",
    "game_ground_area_aura",
];

fn timed<T>(phase: &str, work: impl FnOnce() -> T) -> T {
    let _stopwatch = LogStopwatch::new(&format!("shard start: {phase}"));
    work()
}

/// Deletes every row of the table without reading one.
fn clear(table: &str) -> Result<u64, String> {
    table_id_from_name(table)
        .and_then(datastore_clear)
        .map_err(|error| format!("could not empty `{table}`: {error}"))
}

/// Returns how many rows it deleted. The Volatile Tables are among the tables, under another name.
fn empty(ctx: &ReducerContext) -> Result<u64, String> {
    let volatile = |name: &str| VOLATILE_TABLES.iter().find(|(table, _)| *table == name);
    EMPTIED
        .iter()
        .flat_map(|(_, tables)| *tables)
        .map(|table| match volatile(table) {
            Some((_, clear)) => Ok(clear(ctx)),
            None => clear(table),
        })
        .sum()
}

/// What vmangos builds anew in each world process.
fn start_services(ctx: &ReducerContext) {
    crate::native::logon::refresh_realms(ctx);
    crate::native::admission::reset_statistics(ctx);
    crate::native::ticket::restart(ctx);
    crate::guild::recover_ranks(ctx);
    crate::group::restart_leader_absences(ctx);
    crate::mail_timer::recover_on_startup(ctx);
    crate::pvp::silithyst::reset(ctx);
    crate::pvp::plaguelands::restart(ctx);
}

/// The living creatures of the open world that have a Creature Spawn, and their entries. Until the
/// units are volatile, a start can compare the ones it placed with the ones that stood there.
fn living(ctx: &ReducerContext) -> BTreeMap<u64, u32> {
    let units = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn().by_instance().filter(0u64);
    spawns
        .filter_map(|spawn| units.guid().find(spawn.guid))
        .filter(|unit| !unit.dead)
        .map(|unit| (unit.guid, unit.entry))
        .collect()
}

fn compare(ctx: &ReducerContext, before: &BTreeMap<u64, u32>) {
    let after = living(ctx);
    let mut entries: BTreeMap<u32, [u32; 2]> = BTreeMap::new();
    for (sides, column) in [((before, &after), 0), ((&after, before), 1)] {
        for (guid, entry) in sides.0 {
            if !sides.1.contains_key(guid) {
                entries.entry(*entry).or_default()[column] += 1;
            }
        }
    }
    log::info!(
        "shard start: {} creatures stood before and {} stand now",
        before.len(),
        after.len()
    );
    for (entry, [gone, new]) in entries {
        log::info!("shard start: creature {entry}: {gone} gone, {new} new");
    }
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
