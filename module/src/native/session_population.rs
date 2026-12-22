//! Realm admissions include sessions handed to any World, without counting a transfer twice.
use spacetimedb::{reducer, table, Identity, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::{
    admission, directory, peer_call,
    realm_communication::{Message, PopulationCount},
};

const REFRESH_SEC: u64 = 30;

#[table(accessor = game_realm_population, name = "volatile_game_realm_population")]
pub struct Population {
    #[primary_key]
    pub realm: Identity,
    pub revision: u64,
    pub active: u32,
}

#[table(
    accessor = game_population_refresh,
    name = "volatile_game_population_refresh",
    scheduled(refresh_population),
)]
pub struct PopulationRefresh {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_realm_population, game_population_refresh);

fn fresh(now: u64, revision: u64) -> bool {
    now.saturating_sub(revision) < 3 * REFRESH_SEC * 1_000_000
}

pub(super) fn current(ctx: &ReducerContext) -> Option<usize> {
    let realm = crate::peer::realm_shard(ctx)?;
    let row = ctx.db.game_realm_population().realm().find(realm)?;
    fresh(crate::time::now_micros(ctx), row.revision).then_some(row.active as usize)
}

pub(super) fn receive(ctx: &ReducerContext, revision: u64, active: u32) -> Result<(), String> {
    crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx))?;
    let realm = ctx.sender();
    let rows = ctx.db.game_realm_population();
    if rows
        .realm()
        .find(realm)
        .is_none_or(|old| revision > old.revision)
    {
        rows.realm().delete(realm);
        rows.insert(Population {
            realm,
            revision,
            active,
        });
    }
    Ok(())
}

pub(super) fn changed(ctx: &ReducerContext) {
    if crate::peer::world_shard(ctx).is_some() {
        publish(ctx, admission::statistics(ctx).0, false);
    }
}

pub(super) fn publish(ctx: &ReducerContext, active: u32, force: bool) {
    if crate::peer::world_shard(ctx).is_none() {
        return;
    }
    let realm = ctx.database_identity();
    let rows = ctx.db.game_realm_population();
    let previous = rows.realm().find(realm);
    let ticks = ctx.db.game_population_refresh();
    if ticks.id().find(0).is_none() {
        ticks.insert(PopulationRefresh {
            id: 0,
            scheduled_at: crate::time::schedule_interval(
                ctx,
                TimeDuration::from_micros((REFRESH_SEC * 1_000_000) as i64),
            ),
        });
    }
    if !force && previous.as_ref().is_some_and(|row| row.active == active) {
        return;
    }
    let revision =
        crate::time::now_micros(ctx).max(previous.map_or(0, |old| old.revision.saturating_add(1)));
    rows.realm().delete(realm);
    rows.insert(Population {
        realm,
        revision,
        active,
    });
    for world in directory::worlds(ctx) {
        if crate::peer::is_peer(ctx, world) {
            peer_call::send(
                ctx,
                world,
                &Message::Population(PopulationCount { revision, active }),
            );
        }
    }
}

// Republish a full count, even unchanged, to repair dropped reports and reach newly attached Worlds.
#[reducer]
pub fn refresh_population(ctx: &ReducerContext, _tick: PopulationRefresh) {
    if crate::time::scheduler_authorized(ctx) {
        publish(ctx, admission::statistics(ctx).0, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_realm_population_expires_after_three_missed_refreshes() {
        assert!(fresh(90_000_009, 10));
        assert!(!fresh(90_000_010, 10));
        assert!(fresh(10, 11));
    }
}
