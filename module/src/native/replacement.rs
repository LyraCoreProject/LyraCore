//! A newer connection for an Account replaces the Account's World Session that is away on a World
//! Shard. See docs/architecture.md#host-listeners-and-admission for the wait, its bound and the
//! end that stays owed past it.

use spacetimedb::{
    reducer, table, ConnectionId, Identity, ReducerContext, ScheduleAt, Table, TimeDuration,
    Timestamp,
};

use super::directory;
use super::handoff::{self, game_native_handoff};
use super::preference_sync;
use super::realm_shard::{self, game_native_away, NativeAway};
use super::{game_native_world_connection, NativeActive, NativeWorldState};
use crate::peer::{is_peer, realm_shard as realm, require_sender, world_shard};
use crate::remote_bindings::peer as remote;
use crate::{game_account, game_session};

/// How long a newer ticket waits for the away World Session to end: two resends of a refused end.
const END_MICROS: i64 = 90_000_000;
/// An owed end goes out again after this, as a refused Transfer release does.
const RESEND_MICROS: i64 = 30_000_000;
/// How often the revocation check reads the Account and Session of each away World Session.
const REVOCATION_CHECK_MICROS: i64 = 5_000_000;

#[table(accessor = game_world_session_end, outbox(remote::idc_end_world_session))]
pub struct WorldSessionEnd {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub connection: u128,
    pub account_id: u64,
}

/// How long tickets of the Account wait for the away World Session `call` names; a newer ticket
/// keeps the time left. It fires at the deadline and gives up only while a ticket waits.
#[table(accessor = game_world_session_end_retry, scheduled(retry_world_session_end))]
pub struct WorldSessionEndRetry {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub account_id: u64,
    pub call: WorldSessionEnd,
    pub deadline: Timestamp,
}
crate::virtual_clock_exempt!(game_world_session_end_retry);

/// An end this Realm Shard owes `world` for one connection. Every 30 seconds it goes out again
/// unless an earlier send to `world` still waits for its answer. It lasts until `world` accepts
/// the send it counts, reports the World Session closed, or stops being a Peer Shard.
#[table(accessor = game_world_session_owed_end, scheduled(resend_world_session_end))]
pub struct WorldSessionOwedEnd {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection: u128,
    #[index(btree)]
    pub account_id: u64,
    pub world: Identity,
    /// The arrival on `world` this end is for, as `game_native_away.arrival` records it.
    #[default(0u64)]
    pub arrival: u64,
    /// The `game_world_session_end` id of the send to `world` whose answer counts; 0 for none.
    #[default(0u64)]
    pub sent: u64,
}
crate::virtual_clock_exempt!(game_world_session_owed_end);

/// The revocation check of away World Sessions; it runs only while a World Session is away. See
/// docs/architecture.md#host-listeners-and-admission for the revocations it ends and its bound.
#[table(
    accessor = game_away_revocation_check,
    name = "volatile_game_away_revocation_check",
    scheduled(check_away_revocations),
)]
pub struct AwayRevocationCheck {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
}
crate::virtual_clock_exempt!(game_away_revocation_check);

crate::outside_table_catalog!(
    game_world_session_end,
    game_world_session_end_retry,
    game_world_session_owed_end,
    game_away_revocation_check
);

#[derive(Debug, PartialEq, Eq)]
enum Replacement {
    /// Owe this World Shard the end of the away World Session and wait for it.
    Wait(Identity),
    /// No Peer World Shard can end it; stop waiting.
    GiveUp,
}

fn replacement(world: Option<Identity>, peer: impl Fn(Identity) -> bool) -> Replacement {
    match world {
        Some(world) if peer(world) => Replacement::Wait(world),
        _ => Replacement::GiveUp,
    }
}

/// Whether an earlier World Session of the Account is still away on a World Shard. The first call
/// for an away World Session owes that World Shard its end and starts the bound. A World Session
/// on its way back to this Shard is replaced at once.
pub(super) fn replacing(ctx: &ReducerContext, account_id: u64) -> bool {
    let waits = ctx.db.game_world_session_end_retry();
    let Some(away) = ctx.db.game_native_away().account_id().find(account_id) else {
        handoff::abandon_account(ctx, account_id);
        waits.account_id().delete(account_id);
        return false;
    };
    let world = match replacement(away.world.or_else(|| world_shard(ctx)), |world| {
        is_peer(ctx, world)
    }) {
        Replacement::Wait(world) => world,
        Replacement::GiveUp => {
            give_up(ctx, &away);
            return false;
        }
    };
    let connection = away.connection_id.to_u128();
    owe(ctx, world, connection, account_id, away.arrival);
    if waits
        .account_id()
        .find(account_id)
        .is_none_or(|wait| wait.call.connection != connection)
    {
        waits.account_id().delete(account_id);
        let deadline = ctx.timestamp + TimeDuration::from_micros(END_MICROS);
        waits.insert(WorldSessionEndRetry {
            scheduled_id: 0,
            scheduled_at: deadline.into(),
            account_id,
            call: WorldSessionEnd {
                id: 0,
                database: remote::Identity(world),
                connection,
                account_id,
            },
            deadline,
        });
    }
    true
}

/// Owes `world` the end of the away World Session, without a ticket that waits for it.
pub(super) fn end_away(ctx: &ReducerContext, world: Identity, away: &NativeAway) {
    owe(
        ctx,
        world,
        away.connection_id.to_u128(),
        away.account_id,
        away.arrival,
    );
}

/// Owes `world` the end of `connection` at `arrival` unless it is already owed there, and sends it
/// unless an earlier send to `world` still waits for its answer. An end owed elsewhere follows the
/// World Session to `world`. False when the end was already owed there.
fn owe(
    ctx: &ReducerContext,
    world: Identity,
    connection: u128,
    account_id: u64,
    arrival: u64,
) -> bool {
    let owed = ctx.db.game_world_session_owed_end();
    if owed
        .connection()
        .find(connection)
        .is_some_and(|end| end.world == world && end.arrival == arrival)
    {
        return false;
    }
    owed.connection().delete(connection);
    let sent = if waiting(ctx, connection, world) {
        0
    } else {
        send(ctx, world, connection, account_id)
    };
    owed.insert(WorldSessionOwedEnd {
        scheduled_id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(RESEND_MICROS)).into(),
        connection,
        account_id,
        world,
        arrival,
        sent,
    });
    true
}

/// Starts the revocation check unless it runs already or no World Session is away. Returns 1 when
/// it starts the check.
pub(crate) fn arm_revocation_check(ctx: &ReducerContext) -> u64 {
    let checks = ctx.db.game_away_revocation_check();
    if checks.id().find(0).is_some() || ctx.db.game_native_away().iter().next().is_none() {
        return 0;
    }
    checks.insert(AwayRevocationCheck {
        id: 0,
        scheduled_at: ScheduleAt::Interval(TimeDuration::from_micros(REVOCATION_CHECK_MICROS)),
    });
    1
}

/// Why the check ends a World Session of the Account: its Account is gone or banned, or its
/// Session is gone. It does not see a changed Session key, identity or Account name.
fn revocation(ctx: &ReducerContext, account_id: u64) -> Option<&'static str> {
    match ctx.db.game_account().id().find(account_id) {
        None => Some("its Account no longer exists"),
        Some(account) if account.banned => Some("its Account is banned"),
        Some(_)
            if ctx
                .db
                .game_session()
                .account_id()
                .find(account_id)
                .is_none() =>
        {
            Some("its Session no longer exists")
        }
        Some(_) => None,
    }
}

/// Owes the end of each away World Session whose Account is gone or banned or whose Session is
/// gone. One on a World Shard that is no longer a Peer Shard is given up, as a newer ticket does.
#[reducer]
pub fn check_away_revocations(
    ctx: &ReducerContext,
    check: AwayRevocationCheck,
) -> Result<(), String> {
    if !crate::helpers::called_by_host(ctx) {
        return Err("scheduler only".into());
    }
    let aways: Vec<NativeAway> = ctx.db.game_native_away().iter().collect();
    if aways.is_empty() {
        ctx.db.game_away_revocation_check().id().delete(check.id);
        return Ok(());
    }
    for away in aways {
        let Some(revocation) = revocation(ctx, away.account_id) else {
            continue;
        };
        let Replacement::Wait(world) =
            replacement(away.world.or_else(|| world_shard(ctx)), |world| {
                is_peer(ctx, world)
            })
        else {
            give_up(ctx, &away);
            continue;
        };
        if owe(
            ctx,
            world,
            away.connection_id.to_u128(),
            away.account_id,
            away.arrival,
        ) {
            spacetimedb::log::info!(
                "the away World Session of Account {} ends: {revocation}",
                away.account_id
            );
        }
    }
    Ok(())
}

/// Whether a send of the end of `connection` to `world` still waits for its answer.
fn waiting(ctx: &ReducerContext, connection: u128, world: Identity) -> bool {
    ctx.db
        .game_world_session_end()
        .iter()
        .any(|call| call.connection == connection && call.database.0 == world)
}

fn send(ctx: &ReducerContext, world: Identity, connection: u128, account_id: u64) -> u64 {
    crate::peer::queue(
        ctx.db.game_world_session_end(),
        WorldSessionEnd {
            id: 0,
            database: remote::Identity(world),
            connection,
            account_id,
        },
    )
    .expect("a World Session end has fixed-size fields")
    .id
}

/// A Character Transfer moved `connection` from `source` to `target`, where it arrives anew. The
/// away record and an end owed to the source name that arrival on the target; the end goes out at
/// its next send. The move arrives before the Transfer release, so the target would refuse an end
/// sent now.
pub(super) fn moved(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
    source: Identity,
    target: Identity,
) {
    let arrival = directory::revision(ctx);
    let owed = ctx.db.game_world_session_owed_end();
    if let Some(mut end) = owed
        .connection()
        .find(connection)
        .filter(|end| end.world == source)
    {
        end.world = target;
        end.arrival = arrival;
        end.sent = 0;
        owed.scheduled_id().update(end);
    }
    let aways = ctx.db.game_native_away();
    if let Some(mut away) = aways.account_id().find(account_id).filter(|away| {
        away.connection_id == ConnectionId::from_u128(connection)
            && away.world.or_else(|| world_shard(ctx)) == Some(source)
    }) {
        away.world = Some(target);
        away.arrival = arrival;
        aways.account_id().update(away);
    }
}

/// `world` reports that the World Session of `connection` closed. A World Shard reports only a
/// connection it held until it ended for good, so no later arrival can follow the report.
pub(super) fn closed(ctx: &ReducerContext, connection: u128, account_id: u64, world: Identity) {
    let owed = ctx.db.game_world_session_owed_end();
    if owed
        .connection()
        .find(connection)
        .is_some_and(|end| end.world == world)
    {
        owed.connection().delete(connection);
    }
    realm_shard::drop_away(ctx, account_id, connection, world, None);
}

/// Whether an answer to `call` ends `end`: only the send `end` counts does. Another send may have
/// been answered before the connection arrived on that World Shard again.
fn counts(end: &WorldSessionOwedEnd, call: &WorldSessionEnd) -> bool {
    end.sent != 0 && end.sent == call.id
}

/// The World Shard accepted `call`.
pub(super) fn accepted(ctx: &ReducerContext, call: &WorldSessionEnd) {
    let owed = ctx.db.game_world_session_owed_end();
    let Some(end) = owed
        .connection()
        .find(call.connection)
        .filter(|end| counts(end, call))
    else {
        return;
    };
    owed.connection().delete(call.connection);
    realm_shard::drop_away(
        ctx,
        end.account_id,
        end.connection,
        end.world,
        Some(end.arrival),
    );
}

/// The World Shards that this Realm Shard still owes the end of a World Session of the Account.
pub(super) fn owed_worlds(ctx: &ReducerContext, account_id: u64) -> Vec<Identity> {
    ctx.db
        .game_world_session_owed_end()
        .account_id()
        .filter(account_id)
        .map(|end| end.world)
        .collect()
}

/// Stops waiting for the away World Session; an end owed for it stays owed.
fn give_up(ctx: &ReducerContext, away: &NativeAway) {
    spacetimedb::log::warn!(
        "Account {} stops waiting for its away World Session to end",
        away.account_id
    );
    super::chat::end_whispers(ctx, away.character_guid);
    super::battleground::route::away_ended(ctx, away.character_guid, away.world);
    crate::meeting_stone::remove_solo_seeker(ctx, away.character_guid);
    ctx.db
        .game_native_away()
        .account_id()
        .delete(away.account_id);
    super::realm_guild::away_ended(ctx, away);
    ctx.db
        .game_world_session_end_retry()
        .account_id()
        .delete(away.account_id);
}

#[reducer(on_result(game_world_session_end))]
pub fn world_session_end_answered(
    ctx: &ReducerContext,
    call: WorldSessionEnd,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    match result {
        Ok(()) => accepted(ctx, &call),
        Err(error) => {
            spacetimedb::log::warn!("World Shard refused to end a World Session: {error}")
        }
    }
    Ok(())
}

#[reducer]
pub fn resend_world_session_end(
    ctx: &ReducerContext,
    end: WorldSessionOwedEnd,
) -> Result<(), String> {
    if !crate::helpers::called_by_host(ctx) {
        return Err("scheduler only".into());
    }
    let owed = ctx.db.game_world_session_owed_end();
    owed.scheduled_id().delete(end.scheduled_id);
    if !is_peer(ctx, end.world) {
        spacetimedb::log::warn!(
            "an end owed for Account {} stops: its World Shard is not a Peer Shard",
            end.account_id
        );
        return Ok(());
    }
    let sent = if waiting(ctx, end.connection, end.world) {
        end.sent
    } else {
        send(ctx, end.world, end.connection, end.account_id)
    };
    owed.insert(WorldSessionOwedEnd {
        scheduled_id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(RESEND_MICROS)).into(),
        sent,
        ..end
    });
    Ok(())
}

#[reducer]
pub fn retry_world_session_end(
    ctx: &ReducerContext,
    retry: WorldSessionEndRetry,
) -> Result<(), String> {
    if !crate::helpers::called_by_host(ctx) {
        return Err("scheduler only".into());
    }
    let waits = ctx.db.game_world_session_end_retry();
    waits.scheduled_id().delete(retry.scheduled_id);
    let Some(away) = ctx
        .db
        .game_native_away()
        .account_id()
        .find(retry.account_id)
        .filter(|away| {
            away.connection_id.to_u128() == retry.call.connection
                && super::admission::waiting(ctx, retry.account_id)
        })
    else {
        return Ok(());
    };
    if ctx.timestamp >= retry.deadline {
        give_up(ctx, &away);
    } else {
        // A row the previous Module wrote fires at its resend time and waits on to its deadline.
        waits.insert(WorldSessionEndRetry {
            scheduled_id: 0,
            scheduled_at: retry.deadline.into(),
            ..retry
        });
    }
    Ok(())
}

/// What a World Shard does with an end for one connection.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// End the open connection; `report` when its close does not report it already.
    Disconnect { report: bool },
    /// Abandon its Handoff, which reports it.
    Abandon,
    /// Refuse, and the Realm Shard resends: a Character Transfer still fences its Handoff, or its
    /// close waits for its last call to be answered and is reported then.
    Refuse,
    /// Nothing of it is here; accept, and the Realm Shard drops what it records for that send.
    Absent,
}

/// `open` is the state of the connection on this Shard, `handoff` the Account of its Handoff and
/// whether a Character Transfer fences it. `closing` is whether its close is still to be reported.
fn world_session_end(
    open: Option<&NativeWorldState>,
    handoff: Option<(u64, bool)>,
    closing: bool,
    account_id: u64,
) -> End {
    if let Some(state) = open.filter(|state| state.account_id() == Some(account_id)) {
        return End::Disconnect {
            report: !matches!(state, NativeWorldState::InWorld(NativeActive { .. })),
        };
    }
    match handoff {
        Some((handoff_account, true)) if handoff_account == account_id => End::Refuse,
        Some((handoff_account, false)) if handoff_account == account_id => End::Abandon,
        _ if closing => End::Refuse,
        _ => End::Absent,
    }
}

/// Ends this World Shard's World Session or Handoff of the connection, and nothing else of the
/// Account. A connection this Shard handed to another Shard is not here. Ok tells the Realm Shard
/// that nothing of it is left here.
#[reducer]
pub fn idc_end_world_session(
    ctx: &ReducerContext,
    connection: u128,
    account_id: u64,
) -> Result<(), String> {
    require_sender(ctx, realm(ctx))?;
    let connection_id = ConnectionId::from_u128(connection);
    let open = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .filter(|_| !handoff::handed_off(ctx, connection_id))
        .map(|connection| connection.state);
    let handoff = ctx
        .db
        .game_native_handoff()
        .connection_id()
        .find(connection_id)
        .map(|handoff| (handoff.account_id, handoff::fenced(ctx, &handoff)));
    let closing = preference_sync::close_deferred(ctx, connection_id);
    match world_session_end(open.as_ref(), handoff, closing, account_id) {
        End::Disconnect { report } => {
            super::disconnect(ctx, connection_id);
            if report {
                realm_shard::report_closed(ctx, connection_id, account_id);
            }
        }
        End::Abandon => handoff::abandon(ctx, connection_id),
        End::Refuse => {
            return Err(
                "a Character Transfer or an unanswered call holds this World Session".into(),
            )
        }
        End::Absent => {}
    }
    Ok(())
}

/// Owes this Realm Shard's World Shard the end of a connection at its recorded arrival, as a late
/// or refused end does.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_end_world_session(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let world = world_shard(ctx).ok_or("this Shard has no World Shard")?;
    let arrival = ctx
        .db
        .game_native_away()
        .account_id()
        .find(account_id)
        .filter(|away| away.connection_id == connection_id)
        .map_or(0, |away| away.arrival);
    owe(ctx, world, connection_id.to_u128(), account_id, arrival);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: u64 = 7;
    const CONNECTION: u128 = 5;

    fn world() -> Identity {
        Identity::from_byte_array([1; 32])
    }

    fn owed(sent: u64) -> WorldSessionOwedEnd {
        WorldSessionOwedEnd {
            scheduled_id: 1,
            scheduled_at: ScheduleAt::Time(Timestamp::UNIX_EPOCH),
            connection: CONNECTION,
            account_id: ACCOUNT,
            world: world(),
            arrival: 3,
            sent,
        }
    }

    fn call(id: u64) -> WorldSessionEnd {
        WorldSessionEnd {
            id,
            database: remote::Identity(world()),
            connection: CONNECTION,
            account_id: ACCOUNT,
        }
    }

    #[test]
    fn only_the_answer_to_the_counted_send_ends_an_owed_end() {
        assert!(counts(&owed(8), &call(8)));
        assert!(!counts(&owed(8), &call(7)));
    }

    #[test]
    fn after_a_move_no_answer_ends_an_owed_end_until_it_is_sent_again() {
        assert!(!counts(&owed(0), &call(0)));
        assert!(!counts(&owed(0), &call(8)));
    }

    #[test]
    fn a_ticket_stops_waiting_for_a_world_shard_that_is_not_a_peer() {
        assert_eq!(
            replacement(Some(world()), |_| true),
            Replacement::Wait(world())
        );
        assert_eq!(replacement(Some(world()), |_| false), Replacement::GiveUp);
        assert_eq!(replacement(None, |_| true), Replacement::GiveUp);
    }

    #[test]
    fn an_end_targets_only_its_own_connection() {
        let in_world = NativeWorldState::InWorld(NativeActive {
            account_id: ACCOUNT,
            character_guid: 9,
        });
        assert_eq!(
            world_session_end(Some(&in_world), None, false, ACCOUNT),
            End::Disconnect { report: false }
        );
        let other = NativeWorldState::InWorld(NativeActive {
            account_id: ACCOUNT + 1,
            character_guid: 9,
        });
        assert_eq!(
            world_session_end(Some(&other), Some((ACCOUNT + 1, false)), false, ACCOUNT),
            End::Absent
        );
    }

    #[test]
    fn an_end_reports_the_close_of_what_it_ends() {
        let selection = NativeWorldState::CharacterSelection {
            account_id: ACCOUNT,
        };
        assert_eq!(
            world_session_end(Some(&selection), None, false, ACCOUNT),
            End::Disconnect { report: true }
        );
        assert_eq!(
            world_session_end(None, Some((ACCOUNT, false)), false, ACCOUNT),
            End::Abandon
        );
    }

    #[test]
    fn an_end_waits_for_a_transfer_that_fences_the_handoff() {
        assert_eq!(
            world_session_end(None, Some((ACCOUNT, true)), false, ACCOUNT),
            End::Refuse
        );
    }

    #[test]
    fn an_end_waits_for_a_close_that_is_still_to_be_reported() {
        assert_eq!(world_session_end(None, None, true, ACCOUNT), End::Refuse);
        assert_eq!(world_session_end(None, None, false, ACCOUNT), End::Absent);
    }
}
