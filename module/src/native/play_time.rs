//! The Realm tracks the full connection, including character selection. World Shards
//! inherit the same elapsed time for WorldSession::CheckPlayedTimeLimit warnings.
use super::{game_native_player, NativePlayer};
use crate::{game_character, game_world_entity};
use lyracore_shared::constants::player_flags::{NO_PLAY_TIME, PARTIAL_PLAY_TIME};
use spacetimedb::{reducer, table, ReducerContext, Table};

const PARTIAL: u64 = 3 * 3600;
const FULL: u64 = 5 * 3600;
const WARNING: u64 = 1800;
const SMSG_PLAY_TIME_WARNING: u16 = 757;

// CMSG_PLAYED_TIME reads the counters as of the last player update. Record
// the crossed second once per shard instead of rewriting every Character.
#[table(accessor = game_player_update_clock, name = "volatile_game_player_update_clock")]
pub struct PlayerUpdateClock {
    #[primary_key]
    pub id: u8,
    pub seconds: u64,
}

pub(super) fn last_update(ctx: &ReducerContext) -> u64 {
    ctx.db
        .game_player_update_clock()
        .id()
        .find(0)
        .map_or(0, |row| row.seconds)
}

fn player_update(ctx: &ReducerContext, now: u64) {
    let clocks = ctx.db.game_player_update_clock();
    match clocks.id().find(0) {
        Some(clock) if clock.seconds == now => {}
        Some(_) => {
            clocks.id().update(PlayerUpdateClock {
                id: 0,
                seconds: now,
            });
        }
        None => {
            clocks.insert(PlayerUpdateClock {
                id: 0,
                seconds: now,
            });
        }
    }
}

#[table(accessor = game_account_play_time, index(accessor = by_warning, btree(columns = [next_secs])))]
pub struct AccountPlayTime {
    #[primary_key]
    pub account_id: u64,
    pub played_secs: u64,
    pub since_secs: u64,
    pub online: bool,
    pub next_secs: u64,
}

impl AccountPlayTime {
    fn elapsed(&self, now: u64) -> u64 {
        let delta = now.saturating_sub(self.since_secs);
        if self.online {
            self.played_secs.saturating_add(delta)
        } else if delta < FULL {
            self.played_secs
        } else {
            0
        }
    }
}

fn stage(elapsed: u64) -> (u32, Option<(u32, u32)>, Option<u64>) {
    if elapsed >= FULL {
        (NO_PLAY_TIME, Some((0x8000_0000, 0)), None)
    } else if elapsed >= PARTIAL {
        let next = if elapsed < FULL - WARNING {
            FULL - WARNING
        } else {
            FULL
        };
        (
            PARTIAL_PLAY_TIME,
            Some((0x2000, (FULL - elapsed) as u32)),
            Some(next),
        )
    } else if elapsed >= PARTIAL - WARNING {
        (0, Some((0x1000, (PARTIAL - elapsed) as u32)), Some(PARTIAL))
    } else {
        (0, None, Some(PARTIAL - WARNING))
    }
}

fn set_flags(ctx: &ReducerContext, player: &NativePlayer, flags: u32) {
    if let Some(mut entity) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(player.character_guid)
    {
        let next = (entity.player_flags & !(PARTIAL_PLAY_TIME | NO_PLAY_TIME)) | flags;
        if entity.player_flags != next {
            entity.player_flags = next;
            entity.update(ctx);
        }
    }
}

pub(crate) fn warn_exhausted(ctx: &ReducerContext, connection: spacetimedb::ConnectionId) {
    warn(ctx, connection, 0x8000_0000, 0);
}

fn warn(ctx: &ReducerContext, connection: spacetimedb::ConnectionId, kind: u32, left: u32) {
    let mut packet = kind.to_le_bytes().to_vec();
    packet.extend(left.to_le_bytes());
    super::send_raw(ctx, connection, SMSG_PLAY_TIME_WARNING, packet, false);
}

fn advance(ctx: &ReducerContext, player: &NativePlayer, elapsed: u64, now: u64) {
    let (flags, warning, next) = stage(elapsed);
    if let Some((kind, left)) = warning {
        warn(ctx, player.connection_id, kind, left);
    }
    set_flags(ctx, player, flags);
    ctx.db.game_account_play_time().insert(AccountPlayTime {
        account_id: player.account_id,
        played_secs: elapsed,
        since_secs: now,
        online: true,
        next_secs: next.map_or(u64::MAX, |when| now.saturating_add(when - elapsed)),
    });
}

pub(super) fn session_started(ctx: &ReducerContext, account_id: u64) {
    if !crate::config::server_config(ctx).limit_play_time {
        return;
    }
    let now = crate::time::now_secs(ctx);
    let elapsed = ctx
        .db
        .game_account_play_time()
        .account_id()
        .find(account_id)
        .map_or(0, |history| history.elapsed(now));
    inherit(ctx, account_id, elapsed, now);
}

pub(super) fn inherit(ctx: &ReducerContext, account_id: u64, played_secs: u64, since_secs: u64) {
    let rows = ctx.db.game_account_play_time();
    rows.account_id().delete(account_id);
    rows.insert(AccountPlayTime {
        account_id,
        played_secs,
        since_secs,
        online: true,
        next_secs: u64::MAX,
    });
}

pub(super) fn history(ctx: &ReducerContext, account_id: u64) -> Option<(u64, u64)> {
    let history = ctx
        .db
        .game_account_play_time()
        .account_id()
        .find(account_id)?;
    history
        .online
        .then_some((history.played_secs, history.since_secs))
}

pub(super) fn enter(ctx: &ReducerContext, account_id: u64) {
    if !crate::config::server_config(ctx).limit_play_time {
        return;
    }
    if let Some(player) = ctx.db.game_native_player().account_id().find(account_id) {
        let now = crate::time::now_secs(ctx);
        let rows = ctx.db.game_account_play_time();
        let elapsed = rows
            .account_id()
            .find(account_id)
            .map_or(0, |history| history.elapsed(now));
        rows.account_id().delete(account_id);
        advance(ctx, &player, elapsed, now);
    }
}

pub(super) fn leave(ctx: &ReducerContext, account_id: u64) {
    let rows = ctx.db.game_account_play_time();
    // The rest of an Account that has left goes on.
    if let Some(row) = rows.account_id().find(account_id).filter(|row| row.online) {
        leave_at(ctx, row, crate::time::now_secs(ctx));
    }
}

fn leave_at(ctx: &ReducerContext, mut row: AccountPlayTime, at: u64) {
    row.played_secs = row.elapsed(at);
    row.since_secs = at;
    row.online = false;
    row.next_secs = at.saturating_add(FULL);
    ctx.db.game_account_play_time().account_id().update(row);
}

/// Every Account leaves at a Shard Start, as of the last save of its Characters. Nothing else tells
/// play from downtime.
pub(super) fn restarted(ctx: &ReducerContext) {
    let characters = ctx.db.game_character();
    let rows = ctx.db.game_account_play_time();
    for row in rows.iter().filter(|row| row.online).collect::<Vec<_>>() {
        let saved = characters.by_account().filter(row.account_id);
        let last = saved.map(|character| character.saved_at_micros / 1_000_000);
        let at = last.fold(row.since_secs, u64::max);
        leave_at(ctx, row, at);
    }
}

pub(crate) fn due(ctx: &ReducerContext) -> usize {
    let now = crate::time::now_secs(ctx);
    player_update(ctx, now);
    let rows = ctx.db.game_account_play_time();
    let due: Vec<_> = rows.by_warning().filter(..=now).collect();
    let count = due.len();
    for mut row in due {
        rows.account_id().delete(row.account_id);
        if row.online {
            if let Some(player) = ctx
                .db
                .game_native_player()
                .account_id()
                .find(row.account_id)
            {
                advance(ctx, &player, row.elapsed(now), now);
            } else {
                // Character selection consumes time but has no player to warn.
                row.next_secs = u64::MAX;
                rows.insert(row);
            }
        }
    }
    count
}

#[reducer]
pub fn set_limit_play_time(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut config = crate::config::server_config(ctx);
    if config.limit_play_time == enabled {
        return Ok(());
    }
    config.limit_play_time = enabled;
    crate::config::save_server_config(ctx, config);
    if !enabled {
        let rows = ctx.db.game_account_play_time();
        for row in rows.iter().collect::<Vec<_>>() {
            rows.account_id().delete(row.account_id);
        }
    }
    for player in ctx.db.game_native_player().iter().collect::<Vec<_>>() {
        if enabled {
            enter(ctx, player.account_id);
        } else {
            set_flags(ctx, &player, 0);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_world_handoff_count_toward_the_same_warning() {
        let mut history = AccountPlayTime {
            account_id: 1,
            played_secs: 8980,
            since_secs: 100,
            online: true,
            next_secs: u64::MAX,
        };
        let transferred = history.elapsed(115);
        history.played_secs = transferred;
        history.since_secs = 115;
        assert_eq!(stage(history.elapsed(120)).1, Some((0x1000, 1800)));
    }

    #[test]
    fn warnings_advance_to_the_next_boundary_and_five_hours_offline_resets_play() {
        assert_eq!(stage(8999), (0, None, Some(9000)));
        assert_eq!(stage(9000), (0, Some((0x1000, 1800)), Some(10800)));
        assert_eq!(
            stage(10800),
            (PARTIAL_PLAY_TIME, Some((0x2000, 7200)), Some(16200))
        );
        assert_eq!(
            stage(16201),
            (PARTIAL_PLAY_TIME, Some((0x2000, 1799)), Some(18000))
        );
        assert_eq!(stage(18000), (NO_PLAY_TIME, Some((0x8000_0000, 0)), None));
        let history = AccountPlayTime {
            account_id: 1,
            played_secs: PARTIAL,
            since_secs: 100,
            online: false,
            next_secs: 18100,
        };
        assert_eq!(history.elapsed(18099), PARTIAL);
        assert_eq!(history.elapsed(18100), 0);
    }
}
