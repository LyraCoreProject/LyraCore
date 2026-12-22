// Player::SaveToDB restarts the interval. The first deadline is spread
// across a full interval to keep simultaneous logins from saving together.
use super::{game_native_player, NativePlayer};
use spacetimedb::ReducerContext;

/// A crash costs a Character at most the position, health and power since its last save. The first
/// save of a World Session comes after half to one and a half intervals.
const DEFAULT_INTERVAL_MS: u32 = 60_000;

fn interval(ctx: &ReducerContext) -> i64 {
    let row = crate::package_config::config_row(ctx, "world", "PlayerSave.Interval");
    interval_of(row.map(|row| row.value))
}

fn interval_of(setting: Option<String>) -> i64 {
    let ms = setting
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(DEFAULT_INTERVAL_MS);
    i64::from(ms) * 1000
}

fn deadline(now: i64, interval: i64) -> i64 {
    if interval == 0 {
        i64::MAX
    } else {
        now.saturating_add(interval)
    }
}

pub(super) fn first(ctx: &ReducerContext) -> i64 {
    let period = interval(ctx);
    let millis = period / 1000;
    if millis == 0 {
        return i64::MAX;
    }
    let delay = millis / 2 + (ctx.random::<u64>() % (millis as u64 + 1)) as i64;
    crate::time::now(ctx)
        .to_micros_since_unix_epoch()
        .saturating_add(delay * 1000)
}

fn may_save(staff: bool, period: i64, remaining: i64) -> bool {
    staff || period == 0 || (period > 20_000_000 && remaining <= period - 20_000_000)
}

fn checkpoint(ctx: &ReducerContext, mut player: NativePlayer, now: i64, period: i64) {
    if let Some(entity) = crate::helpers::acting_entity_by_guid(ctx, player.character_guid) {
        crate::character::checkpoint_entity(ctx, &entity);
    }
    player.next_save_micros = deadline(now, period);
    ctx.db.game_native_player().connection_id().update(player);
}

pub(super) fn requested(ctx: &ReducerContext, guid: u64) {
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    let period = interval(ctx);
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    if may_save(
        crate::auth::gm_level(ctx, player.account_id) > 0,
        period,
        player.next_save_micros.saturating_sub(now),
    ) {
        checkpoint(ctx, player, now, period);
    }
}

pub(crate) fn due(ctx: &ReducerContext) {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let due: Vec<_> = ctx
        .db
        .game_native_player()
        .by_save()
        .filter(..=now)
        .take(100)
        .collect();
    if due.is_empty() {
        return;
    }
    let period = interval(ctx);
    for player in due {
        checkpoint(ctx, player, now, period);
    }
}

#[test]
fn player_save_observes_the_twenty_second_window_and_staff_bypass() {
    let period = interval_of(None);
    assert_eq!(period, 60_000_000);
    assert_eq!(interval_of(Some("900000".into())), 900_000_000);
    assert!(!may_save(false, period, 40_000_001));
    assert!(may_save(false, period, 40_000_000));
    assert!(!may_save(false, 20_000_000, 0));
    assert!(may_save(true, period, period));
    assert!(may_save(false, 0, 0));
    assert_eq!(deadline(100, 0), i64::MAX);
    assert_eq!(deadline(100, period), 60_000_100);
}
