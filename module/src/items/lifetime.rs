use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::{game_item_instance, game_item_template, game_world_entity, ItemInstance};

const REAL_DURATION: u32 = 0x0001_0000;
const SECOND: i64 = 1_000_000;

/// Keep the remaining duration through logout and transfer. Only the local wakeup is disposable.
#[table(accessor = game_item_lifetime, index(accessor = by_owner, btree(columns = [owner_guid])))]
pub struct ItemLifetime {
    #[primary_key]
    pub item_guid: u64,
    pub owner_guid: u64,
    pub remaining_micros: i64,
    pub measured_at: i64,
    pub paused: bool,
}

#[table(accessor = game_item_expiry, scheduled(expire_item))]
pub struct ItemExpiry {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub item_guid: u64,
}

crate::outside_table_catalog!(game_item_lifetime, game_item_expiry);

crate::character_owned!(delete, fn sweep_delete_game_item_lifetime(ctx, character_guid) {
    for row in ctx.db.game_item_lifetime().by_owner().filter(character_guid).collect::<Vec<_>>() {
        forget(ctx, row.item_guid);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_item_lifetime(ctx, character_guid, io) {
    table = game_item_lifetime,
    by = by_owner,
    keep_key,
});

impl ItemLifetime {
    fn remaining(&self, now: i64, flags: u32) -> i64 {
        let elapsed = if self.paused && flags & REAL_DURATION == 0 {
            0
        } else {
            now.saturating_sub(self.measured_at).max(0)
        };
        self.remaining_micros.saturating_sub(elapsed).max(0)
    }

    fn seconds(&self, now: i64) -> u32 {
        let micros = self.remaining(now, 0);
        u32::try_from((micros as u64).div_ceil(1_000_000)).unwrap_or(u32::MAX)
    }
}

pub(crate) fn seconds(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    let row = ctx.db.game_item_lifetime().item_guid().find(guid)?;
    let seconds = row.seconds(crate::time::now(ctx).to_micros_since_unix_epoch());
    (seconds != 0).then_some(seconds)
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_item_expiry().item_guid().delete(guid);
    ctx.db.game_item_lifetime().item_guid().delete(guid);
}

/// Wake on the next change of the displayed whole seconds.
fn wake(ctx: &ReducerContext, row: &ItemLifetime, now: i64) {
    let until_change = (row.remaining(now, 0) - 1).rem_euclid(SECOND) + 1;
    ctx.db.game_item_expiry().item_guid().delete(row.item_guid);
    ctx.db.game_item_expiry().insert(ItemExpiry {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch(now.saturating_add(until_change)),
        ),
        item_guid: row.item_guid,
    });
}

fn save(ctx: &ReducerContext, row: ItemLifetime) {
    forget(ctx, row.item_guid);
    if !row.paused {
        wake(ctx, &row, row.measured_at);
    }
    ctx.db.game_item_lifetime().insert(row);
}

fn duration_template(ctx: &ReducerContext, item: &ItemInstance) -> Option<crate::ItemTemplate> {
    // Gift wrapping changes the visible entry but keeps the original duration.
    let entry = super::dynflags::of(ctx, item.guid)
        .filter(|flags| flags.wrapped_entry != 0)
        .map_or(item.entry, |flags| flags.wrapped_entry);
    ctx.db.game_item_template().entry().find(entry)
}

pub(crate) fn carried(ctx: &ReducerContext, guid: u64) -> Option<ItemLifetime> {
    ctx.db.game_item_lifetime().item_guid().find(guid)
}

/// The receiving stack reads this budget before sending its create and time update.
pub(crate) fn restore_trade(ctx: &ReducerContext, mut row: ItemLifetime, owner: u64) {
    row.owner_guid = owner;
    ctx.db.game_item_lifetime().insert(row);
}

pub(super) fn inserted(ctx: &ReducerContext, item: &ItemInstance, source: u64) {
    let Some(template) = duration_template(ctx, item).filter(|t| t.duration_secs != 0) else {
        return;
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let remaining_micros = ctx
        .db
        .game_item_lifetime()
        .item_guid()
        .find(source)
        .map_or(i64::from(template.duration_secs) * 1_000_000, |row| {
            row.remaining(now, 0)
        });
    save(
        ctx,
        ItemLifetime {
            item_guid: item.guid,
            owner_guid: item.owner_guid,
            remaining_micros,
            measured_at: now,
            paused: ctx
                .db
                .game_world_entity()
                .guid()
                .find(item.owner_guid)
                .is_none(),
        },
    );
}

pub(super) fn changed(ctx: &ReducerContext, old: &ItemInstance, item: &ItemInstance) {
    if old.owner_guid != item.owner_guid {
        let rows = ctx.db.game_item_lifetime();
        if let Some(mut row) = rows.item_guid().find(item.guid) {
            row.owner_guid = item.owner_guid;
            rows.item_guid().update(row);
        }
    }
}

/// Stops the countdown of `source` as it stood at `at`, or when it was last measured if that is
/// later.
pub(super) fn pause(ctx: &ReducerContext, guid: u64, source: u64, at: i64) {
    let Some(mut row) = ctx.db.game_item_lifetime().item_guid().find(source) else {
        return;
    };
    if row.paused {
        return;
    }
    let at = at.max(row.measured_at);
    row.item_guid = guid;
    row.remaining_micros = row.remaining(at, 0);
    row.measured_at = at;
    row.paused = true;
    save(ctx, row);
}

pub(crate) fn pause_owner(ctx: &ReducerContext, owner: u64, at: i64) {
    let rows = ctx
        .db
        .game_item_lifetime()
        .by_owner()
        .filter(owner)
        .collect::<Vec<_>>();
    for row in rows {
        pause(ctx, row.item_guid, row.item_guid, at);
    }
}

fn destroy(ctx: &ReducerContext, item: &ItemInstance) {
    ItemInstance::delete(ctx, item.guid);
    crate::mail_text::drop_letter_text(ctx, item.item_text_id);
}

/// Older saves only have creation time. For a play-only item the first known budget is
/// the template duration. For a real-time item its age is already known.
pub(crate) fn resume(ctx: &ReducerContext, owner: u64) -> (bool, Vec<(u64, u32)>) {
    let mut loaded = Vec::new();
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let mut removed = false;
    for item in ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(owner)
        .collect::<Vec<_>>()
    {
        let Some(template) = duration_template(ctx, &item) else {
            continue;
        };
        let saved = ctx.db.game_item_lifetime().item_guid().find(item.guid);
        if template.duration_secs == 0 {
            if saved.is_some() {
                forget(ctx, item.guid);
            }
            continue;
        }
        let mut row = saved.unwrap_or(ItemLifetime {
            item_guid: item.guid,
            owner_guid: owner,
            remaining_micros: i64::from(template.duration_secs) * 1_000_000,
            measured_at: item.created_at.to_micros_since_unix_epoch(),
            paused: true,
        });
        // Player::_LoadInventory registers durations before UpdateItemDuration
        // charges offline time. CharacterHandler loads rows by bag GUID and slot.
        let seconds = row.seconds(now);
        if seconds != 0 {
            let position = item
                .address()
                .container()
                .map_or((0, item.slot), |(slot, pos)| {
                    let bag =
                        crate::items::item_in_slot(ctx, owner, slot).map_or(0, |bag| bag.guid);
                    (bag, pos)
                });
            loaded.push((position, (item.guid, seconds)));
        }
        row.remaining_micros = row.remaining(now, template.item_flags);
        if row.remaining_micros == 0 {
            destroy(ctx, &item);
            removed = true;
        } else {
            row.measured_at = now;
            row.paused = false;
            save(ctx, row);
        }
    }
    loaded.sort_unstable_by_key(|&(position, _)| position);
    (removed, loaded.into_iter().map(|(_, item)| item).collect())
}

#[reducer]
pub(crate) fn expire_item(ctx: &ReducerContext, expiry: ItemExpiry) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let Some(row) = ctx
        .db
        .game_item_lifetime()
        .item_guid()
        .find(expiry.item_guid)
    else {
        return;
    };
    if row.paused {
        return;
    }
    let Some(item) = ctx.db.game_item_instance().guid().find(expiry.item_guid) else {
        forget(ctx, expiry.item_guid);
        return;
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    if row.remaining(now, 0) == 0 {
        destroy(ctx, &item);
    } else {
        // The row keeps its last measure: only a departure or an arrival settles the time.
        crate::native::inventory::duration_changed(ctx, &item, row.seconds(now));
        wake(ctx, &row, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer() -> ItemLifetime {
        ItemLifetime {
            item_guid: 1,
            owner_guid: 2,
            remaining_micros: 10_000_000,
            measured_at: 2_000_000,
            paused: false,
        }
    }

    #[test]
    fn only_real_duration_spends_the_offline_interval_and_expires_at_zero() {
        let mut row = timer();
        row.remaining_micros = row.remaining(5_000_000, 0);
        row.measured_at = 5_000_000;
        row.paused = true;
        assert_eq!(row.remaining(12_000_000, 0), 7_000_000);
        assert_eq!(row.remaining(11_000_000, REAL_DURATION), 1_000_000);
        assert_eq!(row.remaining(12_000_000, REAL_DURATION), 0);
        assert_eq!(row.remaining(i64::MAX, REAL_DURATION), 0);
    }

    #[test]
    fn login_replays_the_saved_play_time_then_counts_down_whole_seconds() {
        let mut row = timer();
        row.remaining_micros = 4_000_001;
        row.paused = true;
        assert_eq!(row.seconds(900_000_000), 5);
        row.measured_at = 900_000_000;
        row.paused = false;
        assert_eq!(row.seconds(900_000_001), 4);
        assert_eq!(row.seconds(904_000_001), 0);
    }

    #[test]
    fn real_duration_counts_whole_seconds_and_stops_at_zero() {
        let row = timer();
        assert_eq!(row.seconds(1_000_000), 10);
        assert_eq!(row.seconds(5_999_999), 7);
        assert_eq!(row.seconds(12_000_000), 0);
        assert_eq!(row.seconds(i64::MAX), 0);
    }
}
