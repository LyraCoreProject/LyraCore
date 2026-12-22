use std::collections::HashSet;

use spacetimedb::{
    reducer, table, ConnectionId, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp,
};

use super::{game_native_world_connection, NativeWorldState};

#[table(accessor = game_native_admission_limits)]
pub struct NativeAdmissionLimits {
    #[primary_key]
    pub id: u64,
    pub max_sessions: u32,
    pub max_entering: u32,
    pub admissions_per_second: u32,
    pub window_started: Timestamp,
    pub admitted_in_window: u32,
    #[default(0u64)]
    pub started_secs: u64,
    #[default(0u32)]
    pub peak_active: u32,
    #[default(0u32)]
    pub peak_queued: u32,
}

#[table(accessor = game_native_admission, name = "volatile_game_native_admission",
    index(accessor = by_queue, btree(columns = [admitted, ticket])),
    index(accessor = by_entering, btree(columns = [entering_until_micros]))
)]
pub struct NativeAdmission {
    #[primary_key]
    #[auto_inc]
    pub ticket: u64,
    #[unique]
    pub connection_id: ConnectionId,
    #[unique]
    pub account_id: u64,
    pub admitted: bool,
    pub entering_until_micros: i64,
}

#[table(
    accessor = game_native_admission_tick,
    name = "volatile_game_native_admission_tick",
    scheduled(native_admission_tick),
)]
pub struct NativeAdmissionTick {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(
    game_native_admission_limits,
    game_native_admission,
    game_native_admission_tick
);

fn limits(ctx: &ReducerContext) -> NativeAdmissionLimits {
    ctx.db
        .game_native_admission_limits()
        .id()
        .find(0)
        .unwrap_or(NativeAdmissionLimits {
            id: 0,
            max_sessions: 0,
            max_entering: 0,
            admissions_per_second: 0,
            window_started: crate::time::now(ctx),
            admitted_in_window: 0,
            started_secs: 0,
            peak_active: 0,
            peak_queued: 0,
        })
}

fn save(ctx: &ReducerContext, limits: NativeAdmissionLimits) {
    if ctx.db.game_native_admission_limits().id().find(0).is_some() {
        ctx.db.game_native_admission_limits().id().update(limits);
    } else {
        ctx.db.game_native_admission_limits().insert(limits);
    }
}

/// Zero disables a limit; reductions affect new admissions without evicting current World Sessions.
#[reducer]
pub fn native_set_admission_limits(
    ctx: &ReducerContext,
    max_sessions: u32,
    max_entering: u32,
    admissions_per_second: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut limits = limits(ctx);
    limits.max_sessions = max_sessions;
    limits.max_entering = max_entering;
    limits.admissions_per_second = admissions_per_second;
    save(ctx, limits);
    drain(ctx, None)
}

pub(super) fn request(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account_id: u64,
) -> Result<(), String> {
    if let Some(previous) = ctx.db.game_native_admission().account_id().find(account_id) {
        super::disconnect(ctx, previous.connection_id);
    }
    super::play_time::session_started(ctx, account_id);
    ctx.db.game_native_admission().insert(NativeAdmission {
        ticket: 0,
        connection_id,
        account_id,
        admitted: false,
        entering_until_micros: i64::MIN,
    });
    drain(ctx, Some(connection_id))
}

pub(super) fn remove(ctx: &ReducerContext, connection_id: ConnectionId) {
    if ctx
        .db
        .game_native_admission()
        .connection_id()
        .delete(connection_id)
    {
        super::session_population::changed(ctx);
    }
}

/// Whether a ticket of the Account waits in the Login Queue.
pub(super) fn waiting(ctx: &ReducerContext, account_id: u64) -> bool {
    ctx.db
        .game_native_admission()
        .account_id()
        .find(account_id)
        .is_some_and(|admission| !admission.admitted)
}

/// Gives a World Session that returns from a World Shard the capacity slot its away record held,
/// without queueing. False means a newer connection for the Account replaces it.
pub(super) fn returned(ctx: &ReducerContext, connection_id: ConnectionId, account_id: u64) -> bool {
    let admissions = ctx.db.game_native_admission();
    if let Some(admission) = admissions.account_id().find(account_id) {
        return admission.connection_id == connection_id;
    }
    admissions.insert(NativeAdmission {
        ticket: 0,
        connection_id,
        account_id,
        admitted: true,
        entering_until_micros: i64::MIN,
    });
    true
}

pub(super) fn entered(ctx: &ReducerContext, connection_id: ConnectionId) {
    if let Some(mut admission) = ctx
        .db
        .game_native_admission()
        .connection_id()
        .find(connection_id)
    {
        admission.entering_until_micros = i64::MIN;
        ctx.db.game_native_admission().ticket().update(admission);
    }
}

#[reducer]
pub fn native_admission_tick(
    ctx: &ReducerContext,
    _tick: NativeAdmissionTick,
) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    drain(ctx, None)
}

// World::AddQueuedSession sends billing data only on the first reply.
// SendAuthWaitQue(0) then admits a queued player with just AUTH_OK.
fn admission_body(position: u32, initial_trial: Option<bool>) -> Vec<u8> {
    const AUTH_OK: u8 = 12;
    const AUTH_WAIT_QUEUE: u8 = 27;
    const TRIAL_RESTRICTED: u8 = 0x04 | 0x40;
    let mut body = vec![if position == 0 {
        AUTH_OK
    } else {
        AUTH_WAIT_QUEUE
    }];
    if let Some(trial) = initial_trial {
        body.extend(0u32.to_le_bytes());
        body.push(if trial { TRIAL_RESTRICTED } else { 0 });
        body.extend(0u32.to_le_bytes());
    }
    if position != 0 {
        body.extend(position.to_le_bytes());
    }
    body
}

#[test]
fn only_the_first_admission_response_includes_billing() {
    assert_eq!(
        admission_body(0, Some(false)),
        [12, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(admission_body(0, Some(true))[5], 0x44);
    assert_eq!(
        admission_body(257, Some(true)),
        [27, 0, 0, 0, 0, 0x44, 0, 0, 0, 0, 1, 1, 0, 0]
    );
    assert_eq!(
        admission_body(2, Some(false)),
        [27, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]
    );
    assert_eq!(admission_body(1, None), [27, 1, 0, 0, 0]);
    assert_eq!(admission_body(0, None), [12]);
}

// Both tables are unique by Account. Only a Handoff can overlap them:
// the Realm has written the marker but the host has yet to detach.
fn active_sessions(ctx: &ReducerContext, queued: usize) -> u32 {
    use super::{handoff::game_native_handed_off, realm_shard::game_native_away};
    let admissions = ctx.db.game_native_admission();
    let away = ctx.db.game_native_away();
    let admitted = |account| {
        admissions
            .account_id()
            .find(account)
            .is_some_and(|row| row.admitted)
    };
    let overlaps = ctx
        .db
        .game_native_handed_off()
        .iter()
        .filter_map(|marker| admissions.connection_id().find(marker.connection_id))
        .filter(|row| row.admitted && away.account_id().find(row.account_id).is_some())
        .count();
    let returning = super::handoff::waiting_accounts(ctx)
        .into_iter()
        .filter(|&account| !admitted(account) && away.account_id().find(account).is_none())
        .collect::<HashSet<_>>();
    held_sessions(
        admissions.count() - queued as u64,
        away.count(),
        overlaps,
        returning.len(),
    )
}

fn held_sessions(admitted: u64, away: u64, overlaps: usize, returning: usize) -> u32 {
    u32::try_from(admitted + away - overlaps as u64 + returning as u64).unwrap_or(u32::MAX)
}

/// Whether a waiting ticket is admitted. A ticket whose Account still holds an earlier World
/// Session on a World Shard waits until that World Session ends.
fn admits(limits: &NativeAdmissionLimits, active: u32, entering: u32, replacing: bool) -> bool {
    !replacing
        && (limits.max_sessions == 0 || active < limits.max_sessions)
        && (limits.max_entering == 0 || entering < limits.max_entering)
        && (limits.admissions_per_second == 0
            || limits.admitted_in_window < limits.admissions_per_second)
}

pub(crate) fn reset_statistics(ctx: &ReducerContext) {
    let mut state = limits(ctx);
    super::session_population::changed(ctx);
    state.started_secs = crate::time::now_secs(ctx);
    state.peak_active = 0;
    state.peak_queued = 0;
    save(ctx, state);
}

/// When this Shard last started, in seconds of the Realm Clock; 0 on one that no Host opened.
pub(crate) fn started_secs(ctx: &ReducerContext) -> u64 {
    limits(ctx).started_secs
}

pub(super) fn statistics(ctx: &ReducerContext) -> (u32, u32, u32, u32, u64) {
    let state = limits(ctx);
    let queued = ctx
        .db
        .game_native_admission()
        .by_queue()
        .filter(false)
        .count();
    let active = active_sessions(ctx, queued);
    let queued = u32::try_from(queued).unwrap_or(u32::MAX);
    let uptime = if state.started_secs == 0 {
        0
    } else {
        crate::time::now_secs(ctx).saturating_sub(state.started_secs)
    };
    (
        active,
        queued,
        state.peak_active.max(active),
        state.peak_queued.max(queued),
        uptime,
    )
}

fn drain(ctx: &ReducerContext, new_connection: Option<ConnectionId>) -> Result<(), String> {
    let now = crate::time::now(ctx);
    let mut limits = limits(ctx);
    if now
        .duration_since(limits.window_started)
        .is_some_and(|elapsed| elapsed.as_micros() >= 1_000_000)
    {
        limits.window_started = now;
        limits.admitted_in_window = 0;
    }
    if limits.started_secs == 0 {
        limits.started_secs = crate::time::now_secs(ctx);
    }
    let admissions = ctx.db.game_native_admission();
    let mut waiting: Vec<_> = admissions.by_queue().filter(false).collect();
    // The index iterator can return this transaction's insert before older tickets.
    waiting.sort_unstable_by_key(|row| row.ticket);
    let mut active = active_sessions(ctx, waiting.len());
    let mut entering = if limits.max_entering == 0 {
        0
    } else {
        let now = now.to_micros_since_unix_epoch();
        admissions
            .by_entering()
            .filter(now..)
            .filter(|a| a.entering_until_micros > now)
            .count() as u32
    };
    let mut position = 0;
    for mut admission in waiting {
        let Some(mut connection) = ctx
            .db
            .game_native_world_connection()
            .connection_id()
            .find(admission.connection_id)
        else {
            remove(ctx, admission.connection_id);
            continue;
        };
        if super::current_account(ctx, &connection, admission.account_id).is_err() {
            super::disconnect(ctx, admission.connection_id);
            continue;
        }
        let replacing = super::replacement::replacing(ctx, admission.account_id);
        if admits(&limits, active, entering, replacing) {
            active += 1;
            entering += 1;
            limits.admitted_in_window = limits.admitted_in_window.saturating_add(1);
            admission.admitted = true;
            admission.entering_until_micros =
                now.to_micros_since_unix_epoch().saturating_add(20_000_000);
            connection.state = NativeWorldState::CharacterSelection {
                account_id: admission.account_id,
            };
            ctx.db
                .game_native_world_connection()
                .connection_id()
                .update(connection);
        } else {
            position += 1;
            if new_connection.is_some_and(|id| id != admission.connection_id) {
                continue;
            }
        }
        let trial = (new_connection == Some(admission.connection_id))
            .then(|| crate::auth::trial_account(ctx, admission.account_id));
        let body = admission_body(if admission.admitted { 0 } else { position }, trial);
        const SMSG_AUTH_RESPONSE: u16 = 0x01ee;
        super::send_raw(
            ctx,
            admission.connection_id,
            SMSG_AUTH_RESPONSE,
            body,
            false,
        );
        if admission.admitted {
            ctx.db.game_native_admission().ticket().update(admission);
        }
    }
    super::session_population::publish(ctx, active, false);
    limits.peak_active = limits.peak_active.max(active);
    limits.peak_queued = limits.peak_queued.max(position);
    save(ctx, limits);
    let ticks = ctx.db.game_native_admission_tick();
    if position == 0 {
        ticks.id().delete(0);
    } else if ticks.id().find(0).is_none() {
        ticks.insert(NativeAdmissionTick {
            id: 0,
            scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(1_000_000)),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_limit(max_sessions: u32) -> NativeAdmissionLimits {
        NativeAdmissionLimits {
            id: 0,
            max_sessions,
            max_entering: 0,
            admissions_per_second: 0,
            window_started: Timestamp::from_micros_since_unix_epoch(0),
            admitted_in_window: 0,
            started_secs: 0,
            peak_active: 0,
            peak_queued: 0,
        }
    }

    #[test]
    fn a_world_session_away_on_a_world_shard_holds_a_capacity_slot() {
        let active = held_sessions(1, 1, 0, 0);
        assert_eq!(active, 2);
        assert!(!admits(&session_limit(2), active, 0, false));
        assert!(admits(&session_limit(3), active, 0, false));
    }

    #[test]
    fn an_account_admitted_and_away_holds_one_slot() {
        assert_eq!(held_sessions(1, 1, 1, 0), 1);
        assert_eq!(held_sessions(0, 1, 0, 1), 2);
        assert_eq!(held_sessions(1, 0, 0, 0), 1);
    }

    #[test]
    fn a_ticket_waits_while_its_account_is_away_even_with_free_capacity() {
        assert!(!admits(&session_limit(0), 0, 0, true));
        assert!(admits(&session_limit(0), 0, 0, false));
    }
}
