use spacetimedb::{
    reducer, sats::bsatn, table, Deserialize, Identity, ReducerContext, ScheduleAt, Serialize,
    Table, TimeDuration,
};

use super::{package_creation, package_guild, package_relocation};
use crate::{peer::is_peer, remote_bindings::peer as remote};

/// What a Peer Call carries. A kind number is never reused: a changed payload layout takes a new
/// kind, and the old kind stays until its rows drain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
#[allow(clippy::enum_variant_names, reason = "a kind names its feature")]
pub(crate) enum CallKind {
    PackageCreation = 1,
    PackageGuild = 2,
    PackageRelocation = 3,
}

impl CallKind {
    const ALL: [Self; 3] = [
        Self::PackageCreation,
        Self::PackageGuild,
        Self::PackageRelocation,
    ];

    fn of(kind: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|known| *known as u16 == kind)
    }
}

/// A payload type that travels as one Peer Call kind.
pub(super) trait Call: Serialize + for<'de> Deserialize<'de> {
    const KIND: CallKind;
}

/// What became of a Peer Call, as its kind's `answered` sees it.
pub(super) enum Outcome {
    Accepted,
    /// A Gate of the kind refused the call; the reason may be a `native_reply:` envelope.
    Refused(String),
    /// The target committed nothing: an older Module, a panic or an exhausted budget.
    Undelivered(String),
    /// A resend fell due after the Operator removed its target from the Peer Shards.
    TargetRemoved,
}

#[derive(PartialEq, Eq)]
pub(super) enum Answer {
    Settled,
    Resend,
}

#[table(accessor = game_peer_call, outbox(remote::idc_peer_call))]
pub struct PeerCall {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub kind: u16,
    pub payload: Vec<u8>,
    /// How many earlier sends of this call failed; it sets the next resend's wait.
    pub attempt: u32,
}

#[table(accessor = game_peer_call_retry, scheduled(retry_peer_call))]
pub struct PeerCallRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: PeerCall,
}

crate::outside_table_catalog!(game_peer_call, game_peer_call_retry);
crate::virtual_clock_exempt!(game_peer_call_retry);

const REFUSAL: &str = "peer_refusal:";
const FIRST_RESEND_MICROS: i64 = 1_000_000;
const LAST_RESEND_MICROS: i64 = 30_000_000;

pub(super) fn send<C: Call>(ctx: &ReducerContext, target: Identity, call: &C) {
    ctx.db.game_peer_call().insert(PeerCall {
        id: 0,
        database: remote::Identity(target),
        kind: C::KIND as u16,
        payload: bsatn::to_vec(call).expect("a Peer Call payload encodes"),
        attempt: 0,
    });
}

/// Decodes a whole payload; trailing bytes mean a layout this Module does not know.
pub(super) fn decode<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> Result<T, String> {
    let mut rest = payload;
    let value = bsatn::from_reader(&mut rest).map_err(|error| error.to_string())?;
    if !rest.is_empty() {
        return Err(format!("{} bytes follow the payload", rest.len()));
    }
    Ok(value)
}

// A Refusal starts with `REFUSAL`; any other error leaves the call Undelivered.
fn apply(ctx: &ReducerContext, kind: u16, payload: &[u8]) -> Result<(), String> {
    let refused = |reason: String| format!("{REFUSAL}{reason}");
    if !is_peer(ctx, ctx.sender()) {
        return Err(refused("caller is not a Peer Shard".into()));
    }
    let kind = CallKind::of(kind).ok_or_else(|| format!("unknown Peer Call kind {kind}"))?;
    match kind {
        CallKind::PackageCreation => package_creation::apply(ctx, decode(payload)?),
        CallKind::PackageGuild => package_guild::apply(ctx, decode(payload)?),
        CallKind::PackageRelocation => package_relocation::apply(ctx, decode(payload)?),
    }
    .map_err(refused)
}

#[reducer]
pub fn idc_peer_call(
    ctx: &ReducerContext,
    kind: u16,
    payload: Vec<u8>,
    attempt: u32,
) -> Result<(), String> {
    // The sender's resend count; the receiver applies every attempt alike.
    let _ = attempt;
    apply(ctx, kind, &payload)
}

fn answered(ctx: &ReducerContext, call: &PeerCall, outcome: Outcome) -> Result<Answer, String> {
    let target = call.database.0;
    match CallKind::of(call.kind) {
        Some(CallKind::PackageCreation) => {
            if let Ok(message) = decode(&call.payload) {
                return package_creation::answered(ctx, target, message, outcome);
            }
        }
        Some(CallKind::PackageGuild) => {
            if let Ok(message) = decode(&call.payload) {
                return package_guild::answered(ctx, target, message, outcome);
            }
        }
        Some(CallKind::PackageRelocation) => {
            if let Ok(message) = decode(&call.payload) {
                return package_relocation::answered(ctx, message, outcome);
            }
        }
        None => {}
    }
    // Only a test queues a call this Module cannot read; it resends only while Undelivered.
    Ok(match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        _ => Answer::Settled,
    })
}

fn settle(ctx: &ReducerContext, call: PeerCall, outcome: Outcome) -> Result<(), String> {
    let (target, kind) = (call.database.0, call.kind);
    match &outcome {
        Outcome::Refused(reason) => {
            spacetimedb::log::warn!("Peer Call kind {kind} to {target} refused: {reason}");
        }
        Outcome::Undelivered(error) => {
            spacetimedb::log::warn!("Peer Call kind {kind} to {target} undelivered: {error}");
        }
        Outcome::Accepted | Outcome::TargetRemoved => {}
    }
    if answered(ctx, &call, outcome)? == Answer::Resend {
        let wait = (FIRST_RESEND_MICROS << call.attempt.min(5)).min(LAST_RESEND_MICROS);
        ctx.db.game_peer_call_retry().insert(PeerCallRetry {
            id: 0,
            scheduled_at: (ctx.timestamp + TimeDuration::from_micros(wait)).into(),
            call,
        });
    }
    Ok(())
}

#[reducer(on_result(game_peer_call))]
pub fn peer_call_answered(
    ctx: &ReducerContext,
    call: PeerCall,
    result: Result<(), String>,
) -> Result<(), String> {
    let outcome = match result {
        Ok(()) => Outcome::Accepted,
        Err(error) => match error.strip_prefix(REFUSAL) {
            Some(reason) => Outcome::Refused(reason.into()),
            None => Outcome::Undelivered(error),
        },
    };
    settle(ctx, call, outcome)
}

fn resend(ctx: &ReducerContext, call: PeerCall) -> Result<(), String> {
    if !is_peer(ctx, call.database.0)
        && answered(ctx, &call, Outcome::TargetRemoved)? == Answer::Settled
    {
        spacetimedb::log::warn!(
            "Peer Call kind {} to {} dropped: not a Peer Shard",
            call.kind,
            call.database.0
        );
        return Ok(());
    }
    ctx.db.game_peer_call().insert(PeerCall {
        id: 0,
        attempt: call.attempt.saturating_add(1),
        ..call
    });
    Ok(())
}

#[reducer]
pub fn retry_peer_call(ctx: &ReducerContext, retry: PeerCallRetry) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Ok(());
    }
    resend(ctx, retry.call)
}

fn call_before_channel<C: Call>(target: Identity, payload: Vec<u8>) -> PeerCall {
    PeerCall {
        id: 0,
        database: remote::Identity(target),
        kind: C::KIND as u16,
        payload,
        attempt: 0,
    }
}

/// Settles a result from a kind's own outbox, from before the channel: every error there was a
/// Refusal. Remove with those outboxes (ADR 0010 decision 6).
pub(super) fn answered_before_channel<C: Call>(
    ctx: &ReducerContext,
    target: Identity,
    payload: Vec<u8>,
    result: Result<(), String>,
) -> Result<(), String> {
    let outcome = result.map_or_else(Outcome::Refused, |()| Outcome::Accepted);
    settle(ctx, call_before_channel::<C>(target, payload), outcome)
}

/// Resends a retry row of a kind's own retry table through the channel. Remove with that table.
pub(super) fn resend_before_channel<C: Call>(
    ctx: &ReducerContext,
    target: Identity,
    payload: Vec<u8>,
) -> Result<(), String> {
    resend(ctx, call_before_channel::<C>(target, payload))
}

/// The Peer Calls of `C`'s kind that this Shard has not settled, with their targets: queued in
/// the outbox or waiting to resend.
pub(super) fn unsettled<C: Call>(ctx: &ReducerContext) -> Vec<(Identity, C)> {
    ctx.db
        .game_peer_call()
        .iter()
        .chain(ctx.db.game_peer_call_retry().iter().map(|retry| retry.call))
        .filter(|call| call.kind == C::KIND as u16)
        .filter_map(|call| Some((call.database.0, decode(&call.payload).ok()?)))
        .collect()
}

/// Queues a call of any kind number with raw payload bytes, which a test makes undeliverable.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_peer_call(
    ctx: &ReducerContext,
    target: Identity,
    kind: u16,
    payload: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.game_peer_call().insert(PeerCall {
        id: 0,
        database: remote::Identity(target),
        kind,
        payload,
        attempt: 0,
    });
    Ok(())
}
