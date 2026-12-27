//! Deletes old records of auctions, mail and trades. See `docs/schema.md#old-records`.

use spacetimedb::{table, ReducerContext, Table, Timestamp};

use crate::auction::{game_auction_receipt_order, game_auction_sale};
use crate::mail::{game_mail_spam_log, game_mail_transaction};
use crate::trade::game_trade_transaction;

const WALK_IDS: u64 = 200;
const MICROS_PER_DAY: i64 = 86_400_000_000;

/// The id where the next walk over a table of records starts. No older row is left.
#[table(accessor = game_record_cleanup)]
pub struct RecordCleanup {
    #[primary_key]
    pub record: String,
    pub next_id: u64,
}
crate::outside_table_catalog!(game_record_cleanup);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Visit {
    Absent,
    Kept,
    /// The row at this id is gone. Its record may have a new row with a higher id.
    Removed,
}

/// Visits ids from `next` up, and returns where the next walk starts. `stored` counts the rows,
/// all at `next` or above, so a missing id is a gap only while some of them are still ahead.
fn walk(next: u64, stored: u64, mut visit: impl FnMut(u64) -> Visit) -> u64 {
    let mut ahead = stored;
    let mut id = next;
    while ahead > 0 && id - next < WALK_IDS {
        match visit(id) {
            Visit::Kept => break,
            Visit::Removed => ahead -= 1,
            Visit::Absent => {}
        }
        id += 1;
    }
    id
}

// Looks ids up one by one: the Host reads the whole range of an index scan, whatever `take` says.
fn clean(ctx: &ReducerContext, record: &str, stored: u64, visit: impl FnMut(u64) -> Visit) {
    let cursors = ctx.db.game_record_cleanup();
    let cursor = cursors.record().find(record.to_string());
    let next = cursor.as_ref().map_or(1, |cursor| cursor.next_id);
    let next_id = walk(next, stored, visit);
    if next_id == next {
        return;
    }
    let row = RecordCleanup {
        record: record.to_string(),
        next_id,
    };
    if cursor.is_some() {
        cursors.record().update(row);
    } else {
        cursors.insert(row);
    }
}

fn kept_days(value: &str) -> Option<u32> {
    value.trim().parse().ok().filter(|days| *days > 0)
}

/// The time before which a log row is too old, or `None` when the Operator set no age.
fn log_cutoff(ctx: &ReducerContext, package: &str, key: &str) -> Option<Timestamp> {
    let days = kept_days(&crate::package_config::config_row(ctx, package, key)?.value)?;
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    Some(Timestamp::from_micros_since_unix_epoch(now.saturating_sub(
        i64::from(days).saturating_mul(MICROS_PER_DAY),
    )))
}

macro_rules! clean_log {
    ($ctx:expr, $log:ident, $package:literal, $key:literal) => {
        if let Some(cutoff) = log_cutoff($ctx, $package, $key) {
            let log = $ctx.db.$log();
            clean($ctx, stringify!($log), log.count(), |id| {
                match log.id().find(id) {
                    None => Visit::Absent,
                    Some(row) if row.recorded_at >= cutoff => Visit::Kept,
                    Some(_) => {
                        log.id().delete(id);
                        Visit::Removed
                    }
                }
            });
        }
    };
}

/// Runs each second and walks one table in each of the first five seconds of a minute.
pub(crate) fn sweep(ctx: &ReducerContext) {
    match crate::time::now_secs(ctx) % 60 {
        0 => {
            let order = ctx.db.game_auction_receipt_order();
            clean(ctx, "game_auction_receipt_order", order.count(), |id| {
                crate::auction::visit_receipt(ctx, id)
            });
        }
        1 => clean_log!(
            ctx,
            game_auction_sale,
            "auction",
            "LogsDB.Transactions.KeepDays"
        ),
        2 => clean_log!(
            ctx,
            game_mail_transaction,
            "mail",
            "LogsDB.Transactions.KeepDays"
        ),
        3 => clean_log!(ctx, game_mail_spam_log, "mail", "MailSpam.KeepDays"),
        4 => clean_log!(
            ctx,
            game_trade_transaction,
            "trade",
            "LogsDB.Transactions.KeepDays"
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const OLD: bool = true;
    const YOUNG: bool = false;

    fn walk_over(rows: &mut BTreeMap<u64, bool>, next: u64) -> u64 {
        walk(next, rows.len() as u64, |id| match rows.get(&id) {
            None => Visit::Absent,
            Some(&YOUNG) => Visit::Kept,
            Some(_) => {
                rows.remove(&id);
                Visit::Removed
            }
        })
    }

    #[test]
    fn a_walk_removes_old_rows_and_waits_at_the_first_young_one() {
        let mut rows = BTreeMap::from([(1, OLD), (2, OLD), (3, YOUNG), (4, YOUNG)]);
        assert_eq!(walk_over(&mut rows, 1), 3);
        assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [3, 4]);
        assert_eq!(walk_over(&mut rows, 3), 3);
    }

    #[test]
    fn one_walk_visits_at_most_two_hundred_ids() {
        let mut rows: BTreeMap<_, _> = (1..=450).map(|id| (id, OLD)).collect();
        let next = walk_over(&mut rows, 1);
        assert_eq!((next, rows.len()), (201, 250));
        let next = walk_over(&mut rows, next);
        assert_eq!((next, rows.len()), (401, 50));
        let next = walk_over(&mut rows, next);
        assert_eq!((next, rows.len()), (451, 0));
    }

    #[test]
    fn a_walk_never_passes_an_id_that_the_next_record_can_get() {
        let mut rows = BTreeMap::from([(1, OLD), (2, OLD)]);
        let next = walk_over(&mut rows, 1);
        assert_eq!(next, 3);
        assert_eq!(walk_over(&mut rows, next), 3, "an empty table");
        rows.insert(3, OLD);
        assert_eq!(walk_over(&mut rows, next), 4);
        assert!(rows.is_empty());
    }

    #[test]
    fn a_walk_crosses_a_gap_wider_than_one_walk() {
        let mut rows = BTreeMap::from([(4_097, OLD), (4_098, YOUNG)]);
        let mut next = 1;
        for _ in 0..21 {
            next = walk_over(&mut rows, next);
        }
        assert_eq!(next, 4_098);
        assert_eq!(rows, BTreeMap::from([(4_098, YOUNG)]));
    }

    #[test]
    fn a_record_that_moves_to_the_end_is_not_visited_again_in_the_same_walk() {
        let mut rows = BTreeMap::from([(1, OLD), (2, OLD)]);
        let mut newest = 2;
        let mut visited = Vec::new();
        let next = walk(1, 2, |id| {
            visited.push(id);
            rows.remove(&id);
            newest += 1;
            rows.insert(newest, OLD);
            Visit::Removed
        });
        assert_eq!(visited, [1, 2]);
        assert_eq!(next, 3);
        assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [3, 4]);
    }

    #[test]
    fn a_missing_zero_or_unreadable_age_keeps_every_log_row() {
        assert_eq!(kept_days("90"), Some(90));
        for value in ["0", "", "-1", "forever"] {
            assert_eq!(kept_days(value), None, "{value:?}");
        }
    }
}
