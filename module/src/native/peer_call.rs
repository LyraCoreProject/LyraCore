use spacetimedb::{
    reducer, sats::bsatn, table, Deserialize, Identity, ReducerContext, ScheduleAt, Serialize,
    SpacetimeType, Table, TimeDuration,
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
pub(super) trait Call: SpacetimeType + Serialize + for<'de> Deserialize<'de> {
    const KIND: CallKind;
}

/// What became of a Peer Call, as its kind's `answered` sees it.
pub(super) enum Outcome {
    Accepted,
    /// A Gate of the kind refused the call; the reason may be a `native_reply:` envelope.
    Refused(String),
    /// The target committed nothing: an older Module, a panic or an exhausted budget.
    Undelivered(String),
    /// The sender gave the call up before it ran: a resend fell due after the Operator removed its
    /// target from the Peer Shards, or the Operator abandoned it.
    Abandoned,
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
    #[cfg(feature = "debug_reducers")]
    if crate::debug::peer_call::outage(ctx) {
        return Err("this Shard runs no Peer Calls during a debug outage".into());
    }
    apply(ctx, kind, &payload)
}

// Never fails: a failed `on_result` or retry reducer loses its call.
fn answered(ctx: &ReducerContext, call: &PeerCall, outcome: Outcome) -> Answer {
    let target = call.database.0;
    let unreadable = match CallKind::of(call.kind) {
        Some(CallKind::PackageCreation) => match decode(&call.payload) {
            Ok(message) => return package_creation::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::PackageGuild) => match decode(&call.payload) {
            Ok(message) => return package_guild::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::PackageRelocation) => match decode(&call.payload) {
            Ok(message) => return package_relocation::answered(ctx, message, outcome),
            Err(error) => error,
        },
        None => format!("unknown kind {}", call.kind),
    };
    let answer = match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Accepted | Outcome::Refused(_) | Outcome::Abandoned => Answer::Settled,
    };
    spacetimedb::log::error!(
        "Peer Call kind {} to {target} cannot be read here ({unreadable}); {}",
        call.kind,
        match answer {
            Answer::Resend => "it resends while Undelivered",
            Answer::Settled => "it settles with no effect",
        }
    );
    answer
}

fn settle(ctx: &ReducerContext, call: PeerCall, outcome: Outcome) {
    let (target, kind) = (call.database.0, call.kind);
    match &outcome {
        Outcome::Refused(reason) => {
            spacetimedb::log::warn!("Peer Call kind {kind} to {target} refused: {reason}");
        }
        Outcome::Undelivered(error) => {
            spacetimedb::log::warn!("Peer Call kind {kind} to {target} undelivered: {error}");
        }
        Outcome::Accepted | Outcome::Abandoned => {}
    }
    if answered(ctx, &call, outcome) == Answer::Resend {
        let wait = (FIRST_RESEND_MICROS << call.attempt.min(5)).min(LAST_RESEND_MICROS);
        ctx.db.game_peer_call_retry().insert(PeerCallRetry {
            id: 0,
            scheduled_at: (ctx.timestamp + TimeDuration::from_micros(wait)).into(),
            call,
        });
    }
}

#[reducer(on_result(game_peer_call))]
pub fn peer_call_answered(ctx: &ReducerContext, call: PeerCall, result: Result<(), String>) {
    let outcome = match result {
        Ok(()) => Outcome::Accepted,
        Err(error) => match error.strip_prefix(REFUSAL) {
            Some(reason) => Outcome::Refused(reason.into()),
            None => Outcome::Undelivered(error),
        },
    };
    settle(ctx, call, outcome);
}

fn resend(ctx: &ReducerContext, call: PeerCall) {
    if !is_peer(ctx, call.database.0) && answered(ctx, &call, Outcome::Abandoned) == Answer::Settled
    {
        spacetimedb::log::warn!(
            "Peer Call kind {} to {} dropped: not a Peer Shard",
            call.kind,
            call.database.0
        );
        return;
    }
    ctx.db.game_peer_call().insert(PeerCall {
        id: 0,
        attempt: call.attempt.saturating_add(1),
        ..call
    });
}

#[reducer]
pub fn retry_peer_call(ctx: &ReducerContext, retry: PeerCallRetry) {
    if crate::time::scheduler_authorized(ctx) {
        resend(ctx, retry.call);
    }
}

/// Gives up a call waiting in `game_peer_call_retry`; read
/// `docs/character-transfer.md#abandoning-a-peer-call` before calling it.
#[reducer]
pub fn operator_abandon_peer_call(ctx: &ReducerContext, retry_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let retries = ctx.db.game_peer_call_retry();
    let retry = retries
        .id()
        .find(retry_id)
        .ok_or("no Peer Call waits to resend with this id")?;
    retries.id().delete(retry_id);
    if answered(ctx, &retry.call, Outcome::Abandoned) == Answer::Resend {
        return Err(format!(
            "Peer Call kind {} cannot be abandoned: it resends until it lands",
            retry.call.kind
        ));
    }
    spacetimedb::log::warn!(
        "Operator abandoned Peer Call kind {} to {}",
        retry.call.kind,
        retry.call.database.0
    );
    Ok(())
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
) {
    let outcome = result.map_or_else(Outcome::Refused, |()| Outcome::Accepted);
    settle(ctx, call_before_channel::<C>(target, payload), outcome);
}

/// Resends a retry row of a kind's own retry table through the channel. Remove with that table.
pub(super) fn resend_before_channel<C: Call>(
    ctx: &ReducerContext,
    target: Identity,
    payload: Vec<u8>,
) {
    resend(ctx, call_before_channel::<C>(target, payload));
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

/// Queues `payload` in `kind`'s own outbox from before the channel, or in its own retry table when
/// `retry`, as a Shard did before publish A.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_peer_call_before_channel(
    ctx: &ReducerContext,
    target: Identity,
    kind: u16,
    payload: Vec<u8>,
    retry: bool,
) -> Result<(), String> {
    use package_creation::{
        game_package_creation_delivery, game_package_creation_retry, PackageCreationDelivery,
        PackageCreationRetry,
    };
    use package_guild::{
        game_package_guild_delivery, game_package_guild_retry, PackageGuildDelivery,
        PackageGuildRetry,
    };
    use package_relocation::{
        game_package_relocation_delivery, game_package_relocation_retry, RelocationDelivery,
        RelocationRetry,
    };

    crate::helpers::require_operator(ctx)?;
    let (database, message, scheduled_at) =
        (remote::Identity(target), payload, ctx.timestamp.into());
    match (CallKind::of(kind).ok_or("unknown Peer Call kind")?, retry) {
        (CallKind::PackageCreation, false) => {
            let call = PackageCreationDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_creation_delivery().insert(call);
        }
        (CallKind::PackageCreation, true) => {
            let call = PackageCreationDelivery {
                id: 0,
                database,
                message,
            };
            let retry = PackageCreationRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_creation_retry().insert(retry);
        }
        (CallKind::PackageGuild, false) => {
            let call = PackageGuildDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_guild_delivery().insert(call);
        }
        (CallKind::PackageGuild, true) => {
            let call = PackageGuildDelivery {
                id: 0,
                database,
                message,
            };
            let retry = PackageGuildRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_guild_retry().insert(retry);
        }
        (CallKind::PackageRelocation, false) => {
            let call = RelocationDelivery {
                id: 0,
                database,
                message,
            };
            ctx.db.game_package_relocation_delivery().insert(call);
        }
        (CallKind::PackageRelocation, true) => {
            let call = RelocationDelivery {
                id: 0,
                database,
                message,
            };
            let retry = RelocationRetry {
                id: 0,
                scheduled_at,
                call,
            };
            ctx.db.game_package_relocation_retry().insert(retry);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use spacetimedb::sats::{typespace::TypespaceBuilder, AlgebraicType};

    use super::*;

    struct Inline;

    impl TypespaceBuilder for Inline {
        fn add(
            &mut self,
            _: std::any::TypeId,
            _: Option<&'static str>,
            make_ty: impl FnOnce(&mut Self) -> AlgebraicType,
        ) -> AlgebraicType {
            make_ty(self)
        }
    }

    fn shape(ty: &AlgebraicType) -> String {
        let list = |types: Vec<&AlgebraicType>| types.into_iter().map(shape).collect::<Vec<_>>();
        match ty {
            AlgebraicType::Product(product) => {
                format!(
                    "({})",
                    list(product.elements.iter().map(|e| &e.algebraic_type).collect()).join(",")
                )
            }
            AlgebraicType::Sum(sum) => {
                format!(
                    "<{}>",
                    list(sum.variants.iter().map(|v| &v.algebraic_type).collect()).join("|")
                )
            }
            AlgebraicType::Array(array) => format!("[{}]", shape(&array.elem_ty)),
            primitive => format!("{primitive:?}"),
        }
    }

    fn layout<C: Call>() -> String {
        shape(&C::make_type(&mut Inline))
    }

    #[test]
    fn each_kind_keeps_the_payload_layout_its_number_names() {
        for (kind, layout, pinned) in [
            (
                CallKind::PackageCreation,
                layout::<package_creation::Message>(),
                "<(U64,String,String,U8,U8)|((U64,String,String,U8,U8),[U8])|((U64,String,String,U8,U8),(U64,U64,(U256),U64,String,U8,U8,U8,Bool))|(U64,<()|U64|String>)>",
            ),
            (
                CallKind::PackageGuild,
                layout::<package_guild::Message>(),
                "<(((U64,U64,U128,(U256),String,U8,U8,U8,(U256),Bool,<(U32,U32,U32,U32,U32,U32,U32,F32,F32,Bool,U32,[(U8,U32)],<(U64,String,U32,U32,U32,U32,U32,U32,[(U8,U32)])|()>)|()>,U64),[U64],U8,U32,I64),(U64,(U256),U64,Bool),<<U64|(U32,U64,I64)|(U32,U64,I64)|()>|()>)|(U64,U64,<(U32,U64,I64)|()>)>",
            ),
            (
                CallKind::PackageRelocation,
                layout::<package_relocation::Message>(),
                "<((U64,U64,U64,String,(U256),(U256),U64),[U8],[U8])|(U64,U64,U64,String,(U256),(U256),U64)|(U64,U64,U64,String,(U256),(U256),U64)>",
            ),
        ] {
            assert_eq!(
                layout, pinned,
                "the payload layout of Peer Call kind {kind:?} changed. A variant appended to its \
                 message enum is safe: pin the new layout. Any other change needs a new kind \
                 number (ADR 0010 decision 4)."
            );
        }
    }

    #[test]
    fn the_receiver_keeps_the_signature_older_shards_call() {
        use spacetimedb::rt::FnInfo;
        let _: fn(&ReducerContext, u16, Vec<u8>, u32) -> Result<(), String> = idc_peer_call;
        assert_eq!(
            <idc_peer_call as FnInfo>::ARG_NAMES,
            [Some("ctx"), Some("kind"), Some("payload"), Some("attempt")],
            "every Shard calls idc_peer_call by its signature hash, which covers parameter names, \
             types and return types: a change breaks each call between Module versions"
        );
    }
}
