//! Read docs/danger-zones.md#vendor-stock-migration before changing restock.

use spacetimedb::{rand::Rng, reducer, ReducerContext, Table};

use super::tables::{
    game_vendor_stock, game_vendor_stock_runtime, VendorStock, VendorStockRuntime,
};
use crate::{ItemTemplate, NpcVendor};

#[reducer]
pub fn native_vendor_stock_runtime(ctx: &ReducerContext, runtime_id: u128) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let runtime = ctx.db.game_vendor_stock_runtime();
    if runtime
        .id()
        .find(0)
        .is_some_and(|row| row.runtime_id == runtime_id)
    {
        return Ok(());
    }
    let stock = ctx.db.game_vendor_stock();
    for row in stock.iter().collect::<Vec<_>>() {
        stock.key().delete(row.key);
    }
    let watches = ctx.db.game_vendor_grid_watch();
    for row in watches.iter().collect::<Vec<_>>() {
        watches.id().delete(row.id);
    }
    let restarting = runtime.id().delete(0);
    runtime.insert(VendorStockRuntime { id: 0, runtime_id });
    // Native Host supplies the same runtime token on every Shard attachment. Only a new
    // process starts a fresh queue clock, as in the reference TicketMgr constructor.
    crate::creatures::eventai::mobility::clear_on_restart(ctx);
    crate::native::logon::refresh_realms(ctx);
    crate::native::admission::reset_statistics(ctx);
    crate::instance::blackwing_lair::restart(ctx);
    crate::instance::molten_core::restart(ctx);
    if restarting {
        crate::game_events::restart(ctx);
    }
    crate::combat::death::clear_alerts(ctx);
    crate::native::ticket::record_change(ctx);
    crate::guild::recover_ranks(ctx);
    crate::mail_timer::recover_on_startup(ctx);
    crate::pvp::silithyst::reset(ctx);
    crate::pvp::plaguelands::reset(ctx);
    Ok(())
}

// A vendor's stock belongs to the lifetime of its grid, not to a respawn of the vendor.
// Only vendors with depleted stock need a watcher. The initial probe follows the first sale.
#[spacetimedb::table(accessor = game_vendor_grid_watch, scheduled(check_vendor_grid))]
pub struct VendorGridWatch {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: spacetimedb::ScheduleAt,
    #[unique]
    pub stock_owner: u64,
    pub actor: u64,
    pub inactive_since: Option<u64>,
}

crate::outside_table_catalog!(game_vendor_grid_watch);

const PROBE_SECS: u64 = 30;
const UNLOAD_SECS: u64 = 300;

fn watch(ctx: &ReducerContext, actor: u64, stock_owner: u64, inactive_since: Option<u64>) {
    let watches = ctx.db.game_vendor_grid_watch();
    if let Some(current) = watches.stock_owner().find(stock_owner) {
        if current.actor == actor && current.inactive_since == inactive_since {
            return;
        }
        watches.id().delete(current.id);
    }
    let next = crate::time::now(ctx)
        + spacetimedb::TimeDuration::from_micros((PROBE_SECS * 1_000_000) as i64);
    watches.insert(VendorGridWatch {
        id: 0,
        scheduled_at: crate::time::schedule_time(ctx, next),
        actor,
        stock_owner,
        inactive_since,
    });
}

fn idle_since(now: u64, previous: Option<u64>, active: bool) -> Option<u64> {
    (!active).then_some(previous.unwrap_or(now))
}

fn unloaded(now: u64, idle: Option<u64>) -> bool {
    idle.is_some_and(|start| now.saturating_sub(start) >= UNLOAD_SECS)
}

#[reducer]
pub fn check_vendor_grid(ctx: &ReducerContext, row: VendorGridWatch) {
    use crate::{game_creature_spawn, game_world_entity};
    if !crate::time::scheduler_authorized(ctx)
        || !ctx.db.game_vendor_grid_watch().id().delete(row.id)
        || ctx
            .db
            .game_vendor_stock()
            .by_vendor()
            .filter(row.stock_owner)
            .next()
            .is_none()
    {
        return;
    }
    let position = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .map(|unit| {
            let at = crate::world::position(ctx, &unit);
            (unit.map_id, unit.instance_id, at.x, at.y)
        })
        .or_else(|| {
            ctx.db
                .game_creature_spawn()
                .guid()
                .find(row.actor)
                .map(|spawn| (spawn.map_id, spawn.instance_id, spawn.x, spawn.y))
        });
    let Some((map, instance, x, y)) = position else {
        return;
    };
    if lyracore_shared::instance::BATTLEGROUND_MAPS.contains(&map) {
        return;
    }
    let now = crate::time::now_secs(ctx);
    let idle = idle_since(
        now,
        row.inactive_since,
        crate::combat::grid_active_at(ctx, map, instance, x, y),
    );
    if unloaded(now, idle) {
        clear_stock(ctx, row.stock_owner);
    } else {
        watch(ctx, row.actor, row.stock_owner, idle);
    }
}

fn spawn_guid(ctx: &ReducerContext, vendor: u64) -> u64 {
    use crate::game_creature_spawn;
    ctx.db
        .game_creature_spawn()
        .guid()
        .find(vendor)
        .filter(|spawn| spawn.instance_id == 0 && spawn.source_guid != 0)
        .map_or(vendor, |spawn| spawn.source_guid)
}

fn key(vendor: u64, item: u32) -> u128 {
    (u128::from(vendor) << 32) | u128::from(item)
}

pub(crate) fn available(
    ctx: &ReducerContext,
    vendor: u64,
    offer: &NpcVendor,
    item: &ItemTemplate,
) -> u32 {
    if offer.max_count == 0 {
        return u32::MAX;
    }
    if offer.restock_seconds == 0 {
        return offer.max_count;
    }
    let vendor = spawn_guid(ctx, vendor);
    let stock = ctx.db.game_vendor_stock();
    let Some(mut row) = stock.key().find(key(vendor, item.entry)) else {
        return offer.max_count;
    };
    let now = crate::time::now_secs(ctx) as i64;
    let elapsed = now.saturating_sub(row.last_increment_seconds).max(0) as u64;
    let increments = elapsed / u64::from(row.restock_seconds.max(1));
    if increments != 0 {
        let count = u64::from(row.count)
            .saturating_add(increments.saturating_mul(u64::from(item.buy_count.max(1))));
        if count >= u64::from(offer.max_count) {
            stock.key().delete(row.key);
            return offer.max_count;
        }
        row.count = count as u32;
        row.last_increment_seconds = now;
        let count = row.count;
        stock.key().update(row);
        return count;
    }
    row.count
}

fn restock_delay(seconds: u32, flags: u32, random_percent: u32, population: usize) -> u32 {
    let mut delay = seconds;
    if flags & 1 != 0 {
        delay = (delay as f32 * (random_percent as f32 / 100.0)) as u32;
    }
    if flags & 2 != 0 && population > 2500 {
        delay = (delay as f32 * (2500.0 / population as f32)) as u32;
    }
    delay.max(1)
}

pub(crate) fn purchase(ctx: &ReducerContext, vendor: u64, offer: &NpcVendor, remaining_count: u32) {
    if offer.max_count == 0 || offer.restock_seconds == 0 {
        return;
    }
    let actor = vendor;
    let vendor = spawn_guid(ctx, vendor);
    watch(ctx, actor, vendor, None);
    let population = if offer.stock_flags & 2 != 0 {
        crate::native::vendor_session_population(ctx)
    } else {
        0
    };
    let random_percent = if offer.stock_flags & 1 != 0 {
        ctx.rng().gen_range(80..=120)
    } else {
        100
    };
    let row = VendorStock {
        key: key(vendor, offer.item_entry),
        vendor_guid: vendor,
        count: remaining_count,
        last_increment_seconds: crate::time::now_secs(ctx) as i64,
        restock_seconds: restock_delay(
            offer.restock_seconds,
            offer.stock_flags,
            random_percent,
            population,
        ),
    };
    let stock = ctx.db.game_vendor_stock();
    stock.key().delete(row.key);
    stock.insert(row);
}

pub(crate) fn forget(ctx: &ReducerContext, vendor: u64) {
    let vendor = spawn_guid(ctx, vendor);
    ctx.db.game_vendor_grid_watch().stock_owner().delete(vendor);
    clear_stock(ctx, vendor);
}

fn clear_stock(ctx: &ReducerContext, vendor: u64) {
    let stock = ctx.db.game_vendor_stock();
    for row in stock.by_vendor().filter(vendor).collect::<Vec<_>>() {
        stock.key().delete(row.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_to_the_grid_cancels_the_vendor_stock_unload() {
        let idle = idle_since(30, None, false);
        assert_eq!(idle_since(300, idle, false), Some(30));
        assert_eq!(idle_since(300, idle, true), None);
        assert_eq!(idle_since(330, None, false), Some(330));
        assert!(unloaded(330, idle));
        assert!(!unloaded(329, idle));
        assert!(!unloaded(330, None));
    }

    #[test]
    fn a_dynamic_offer_uses_the_whole_realm_even_on_a_half_full_world() {
        assert_eq!(restock_delay(600, 2, 100, 2500), 600);
        assert_eq!(restock_delay(600, 2, 100, 5000), 300);
    }

    #[test]
    fn stock_flags_choose_an_integer_delay_at_each_purchase() {
        assert_eq!(restock_delay(101, 0, 80, 5000), 101);
        assert_eq!(restock_delay(101, 1, 80, 5000), 80);
        assert_eq!(restock_delay(101, 1, 120, 5000), 121);
        assert_eq!(restock_delay(101, 2, 80, 2500), 101);
        assert_eq!(restock_delay(101, 2, 80, 5000), 50);
        assert_eq!(restock_delay(101, 3, 120, 5000), 60);
        assert_eq!(restock_delay(1, 1, 80, 0), 1);
        assert_eq!(restock_delay(1, 2, 100, 5000), 1);
    }
}
