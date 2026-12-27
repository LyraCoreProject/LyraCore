use spacetimedb::{
    reducer, sats::bsatn, table, Deserialize, Identity, ReducerContext, ScheduleAt, Serialize,
    SpacetimeType, Table, TimeDuration,
};

use super::realm_events;
use super::ticket::queue::Message as TicketQueue;
use super::{
    directory, fact_report, instance_shard, package_creation, package_guild, package_relocation,
    realm_auction, realm_communication, realm_guild, realm_mail, realm_party, realm_report,
    transfer_call, transfer_resolve,
};
use crate::{peer::is_peer, remote_bindings::peer as remote};

#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture;
pub(crate) mod report;

/// What a Peer Call carries. A kind number is never reused: a changed payload layout takes a new
/// kind, and the old kind stays until its rows drain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
#[allow(clippy::enum_variant_names, reason = "a kind names its feature")]
pub(crate) enum CallKind {
    PackageCreation = 1,
    PackageGuild = 2,
    /// Package relocation before kind 13 (ADR 0010 step 4.2): rows queued before it drain, and a
    /// Shard not yet on step 4.2 still sends it.
    PackageRelocation = 3,
    /// A Peer Report from the Realm Shard to a World Shard, in `game_peer_report`.
    RealmReport = 4,
    /// A Peer Report from a World Shard to its Realm Shard, in `game_peer_report`.
    CharacterFacts = 5,
    /// A World Shard's Character profile changes to its Realm Shard.
    CharacterProfiles = 6,
    /// A Group request, Realm chat line, Meeting Stone request, Instance reset or Package Group
    /// command, from a World Shard to the Realm Shard.
    Party = 7,
    /// A guild or petition command, from a World Shard to the Realm Shard.
    Guild = 8,
    /// A Who or a whisper: the request, the Realm Shard's query of each World Shard, and its answer.
    Communication = 9,
    /// An auction request and the Realm Shard's answer to it.
    Auction = 10,
    /// Instance entry and Instance reset: the request, the Instance host's part and the answer.
    Instance = 11,
    /// A Mail on its way to its recipient: to the Realm Shard, which routes it on, or from the Realm
    /// Shard to the World Shard that holds the recipient.
    Mail = 12,
    /// A Character Transfer's Import, Moved and Release; see `transfer_call`.
    Transfer = 13,
    /// A source's question to a Transfer's target, and its answer.
    TransferResolve = 14,
    /// A Realm report with account ranks for the Party Characters it carries.
    RankedRealmReport = 15,
    /// A Who query with the requester's authoritative Realm rank and locale.
    WhoQuery = 16,
    TicketNotice = 18,
    /// A guard death asks the Realm Shard for the area cooldown and receives an announcement.
    AreaAlert = 60,
    /// The World Shard that holds a solo tagger pays a kill on another map.
    SoloKill = 61,
    GameEvent = 62,
    Honor = 63,
    Battleground = 68,
    Preferences = 69,
    /// A kill on a World Shard found the Group's master offline.
    OfflineMaster = 70,
    GroupReputation = 71,
    QuestShare = 72,
    TicketQueue = 73,
    KillLog = 74,
}

impl CallKind {
    const ALL: [Self; 28] = [
        Self::PackageCreation,
        Self::PackageGuild,
        Self::PackageRelocation,
        Self::RealmReport,
        Self::CharacterFacts,
        Self::CharacterProfiles,
        Self::Party,
        Self::Guild,
        Self::Communication,
        Self::Auction,
        Self::Instance,
        Self::Mail,
        Self::Transfer,
        Self::TransferResolve,
        Self::RankedRealmReport,
        Self::WhoQuery,
        Self::TicketNotice,
        Self::GameEvent,
        Self::Honor,
        Self::Battleground,
        Self::Preferences,
        Self::AreaAlert,
        Self::SoloKill,
        Self::OfflineMaster,
        Self::GroupReputation,
        Self::QuestShare,
        Self::TicketQueue,
        Self::KillLog,
    ];

    fn of(kind: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|known| *known as u16 == kind)
    }
}

/// A payload type that travels as one Peer Call kind.
pub(super) trait Call: SpacetimeType + Serialize + for<'de> Deserialize<'de> {
    const KIND: CallKind;

    /// What the Operator reads in the log to find the call's request or Character.
    fn subject(&self) -> String;
}

/// What became of a Peer Call, as its kind's `answered` sees it.
pub(super) enum Outcome {
    Accepted,
    /// A Gate of the kind refused the call; the reason may be a `native_reply:` envelope.
    Refused(String),
    /// The target committed nothing: an older Module, a panic or an exhausted budget.
    Undelivered(String),
    /// The sender gave the call up before it ran.
    Abandoned(Abandonment),
}

/// Why a sender gave a Peer Call up.
pub(super) enum Abandonment {
    /// A resend fell due after the Operator removed its target from the Peer Shards, or the
    /// Operator abandoned it.
    NeverRan,
    /// It exceeded the Message Ceiling, so it was never queued.
    TooLarge(crate::peer::OversizedMessage),
}

impl Abandonment {
    /// The reason a kind records; `never_ran` words it for that kind.
    pub(super) fn reason(&self, never_ran: &str) -> String {
        match self {
            Self::NeverRan => never_ran.into(),
            Self::TooLarge(too_large) => too_large.to_string(),
        }
    }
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

crate::outside_table_catalog!(game_peer_call, game_peer_call_retry, game_peer_report);
crate::virtual_clock_exempt!(game_peer_call_retry);

const REFUSAL: &str = "peer_refusal:";
const FIRST_RESEND_MICROS: i64 = 1_000_000;
const LAST_RESEND_MICROS: i64 = 30_000_000;

pub(super) fn send<C: Call>(ctx: &ReducerContext, target: Identity, call: &C) {
    queue(ctx, first_send(target, call));
}

/// Sends `call`, or returns the size of a call over the Message Ceiling without settling it, for a
/// kind whose sender keeps what the call carries when it cannot go.
pub(super) fn try_send<C: Call>(
    ctx: &ReducerContext,
    target: Identity,
    call: &C,
) -> Result<(), crate::peer::OversizedMessage> {
    crate::peer::queue(ctx.db.game_peer_call(), first_send(target, call))?;
    Ok(())
}

/// Whether `call` fits the Message Ceiling, for a sender that must undo its own work first.
pub(super) fn check<C: Call>(
    ctx: &ReducerContext,
    target: Identity,
    call: &C,
) -> Result<(), crate::peer::OversizedMessage> {
    crate::peer::check(&ctx.db.game_peer_call(), &first_send(target, call))
}

fn first_send<C: Call>(target: Identity, call: &C) -> PeerCall {
    PeerCall {
        id: 0,
        database: remote::Identity(target),
        kind: C::KIND as u16,
        payload: bsatn::to_vec(call).expect("a Peer Call payload encodes"),
        attempt: 0,
    }
}

// A call over the Message Ceiling would wedge its target's lane, so it is never queued and its kind
// settles it as Abandoned.
fn queue(ctx: &ReducerContext, call: PeerCall) {
    if let Err(too_large) = crate::peer::check(&ctx.db.game_peer_call(), &call) {
        spacetimedb::log::warn!(
            "Peer Call kind {} ({}) to {} abandoned: {too_large}",
            call.kind,
            subject(&call),
            call.database.0
        );
        if answered(
            ctx,
            &call,
            Outcome::Abandoned(Abandonment::TooLarge(too_large)),
        ) == Answer::Resend
        {
            spacetimedb::log::error!(
                "Peer Call kind {} ({}) cannot be sent and resends until it lands; nothing resends it",
                call.kind,
                subject(&call)
            );
        }
        return;
    }
    crate::peer::queue(ctx.db.game_peer_call(), call).expect("a checked Peer Call fits");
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
    #[cfg(feature = "package_test_fixture")]
    if fixture::unknown(ctx, kind) {
        return Err(format!("unknown Peer Call kind {kind}"));
    }
    let kind = CallKind::of(kind).ok_or_else(|| format!("unknown Peer Call kind {kind}"))?;
    match kind {
        CallKind::PackageCreation => package_creation::apply(ctx, decode(payload)?),
        CallKind::PackageGuild => package_guild::apply(ctx, decode(payload)?),
        CallKind::PackageRelocation => package_relocation::apply(ctx, decode(payload)?),
        CallKind::RankedRealmReport => realm_report::apply_ranked(ctx, decode(payload)?),
        CallKind::WhoQuery => realm_communication::answer_who(ctx, decode(payload)?),
        CallKind::RealmReport => realm_report::apply(ctx, decode(payload)?),
        CallKind::CharacterFacts => fact_report::apply(ctx, decode(payload)?),
        CallKind::CharacterProfiles => directory::apply_profiles(ctx, decode(payload)?),
        CallKind::Party => realm_party::apply(ctx, decode(payload)?),
        CallKind::Guild => realm_guild::apply(ctx, decode(payload)?),
        CallKind::Communication => realm_communication::apply(ctx, decode(payload)?),
        CallKind::Auction => realm_auction::apply(ctx, decode(payload)?),
        CallKind::Instance => instance_shard::apply(ctx, decode(payload)?),
        CallKind::Mail => realm_mail::apply(ctx, decode(payload)?),
        CallKind::Transfer => transfer_call::apply(ctx, decode(payload)?),
        CallKind::Honor => super::realm_honor::apply(ctx, decode(payload)?),
        CallKind::Preferences => super::preference_sync::apply(ctx, decode(payload)?),
        CallKind::Battleground => super::battleground::route::apply(ctx, decode(payload)?),
        CallKind::GameEvent => realm_events::apply(ctx, decode(payload)?),
        CallKind::TransferResolve => transfer_resolve::apply(ctx, decode(payload)?),
        CallKind::TicketNotice => decode::<super::ticket::TicketNotice>(payload)?.apply(ctx),
        CallKind::AreaAlert => super::pvp::apply_alert(ctx, decode(payload)?),
        CallKind::TicketQueue => decode::<TicketQueue>(payload)?.apply(ctx),
        CallKind::QuestShare => decode::<super::quest::remote::Message>(payload)?.apply(ctx),
        CallKind::OfflineMaster => realm_party::apply_offline_master(ctx, decode(payload)?),
        CallKind::GroupReputation => {
            super::pvp::remote_kill::apply_reputation(ctx, decode(payload)?)
        }
        CallKind::KillLog => super::pvp::remote_kill::apply_log(ctx, decode(payload)?),
        CallKind::SoloKill => super::pvp::remote_kill::apply(ctx, decode(payload)?),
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
    if !is_peer(ctx, ctx.sender()) {
        return Err(format!("{REFUSAL}caller is not a Peer Shard"));
    }
    // The sender's resend count; the receiver applies every attempt alike.
    let _ = attempt;
    #[cfg(feature = "package_test_fixture")]
    if fixture::outage(ctx) {
        return Err("this Shard runs no Peer Calls during a debug outage".into());
    }
    apply(ctx, kind, &payload)
}

/// The lane of Peer Reports. At most one is in flight to each Peer Shard, and a large one never
/// waits ahead of a Peer Call (ADR 0010 decision 3).
#[table(accessor = game_peer_report, outbox(remote::idc_peer_report))]
pub struct PeerReport {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub kind: u16,
    pub payload: Vec<u8>,
}

/// An upper bound on the BSATN bytes of a `game_peer_report` row besides its payload's bytes.
pub(super) const PEER_REPORT_ROW_OVERHEAD_BYTES: usize = 64;

#[reducer]
pub fn idc_peer_report(ctx: &ReducerContext, kind: u16, payload: Vec<u8>) -> Result<(), String> {
    if !is_peer(ctx, ctx.sender()) {
        return Err(format!("{REFUSAL}caller is not a Peer Shard"));
    }
    #[cfg(feature = "package_test_fixture")]
    if fixture::outage(ctx) {
        return Err("this Shard runs no Peer Reports during a debug outage".into());
    }
    apply(ctx, kind, &payload)
}

#[reducer(on_result(game_peer_report))]
pub fn peer_report_answered(ctx: &ReducerContext, report: PeerReport, result: Result<(), String>) {
    if crate::peer::require_host_result(ctx).is_err() {
        return;
    }
    let outcome = classify(result);
    report::answered(ctx, report.database.0, report.id, outcome);
}

fn classify(result: Result<(), String>) -> Outcome {
    match result {
        Ok(()) => Outcome::Accepted,
        Err(error) => match error.strip_prefix(REFUSAL) {
            Some(reason) => Outcome::Refused(reason.into()),
            None => Outcome::Undelivered(error),
        },
    }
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
        Some(CallKind::CharacterProfiles) => match decode(&call.payload) {
            Ok(report) => return directory::answered(ctx, target, report, outcome),
            Err(error) => error,
        },
        Some(CallKind::Party) => match decode(&call.payload) {
            Ok(message) => return realm_party::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Guild) => match decode(&call.payload) {
            Ok(message) => return realm_guild::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::WhoQuery) => match decode::<realm_communication::WhoQuery>(&call.payload) {
            Ok(query) => {
                return realm_communication::answered(
                    ctx,
                    target,
                    realm_communication::Message::Query(query.call),
                    outcome,
                )
            }
            Err(error) => error,
        },
        Some(CallKind::Communication) => match decode(&call.payload) {
            Ok(message) => return realm_communication::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Transfer) => match decode(&call.payload) {
            Ok(message) => return transfer_call::answered(ctx, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Auction) => match decode(&call.payload) {
            Ok(message) => return realm_auction::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Instance) => match decode(&call.payload) {
            Ok(message) => return instance_shard::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Mail) => match decode(&call.payload) {
            Ok(message) => return realm_mail::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::GameEvent) => match decode(&call.payload) {
            Ok(message) => return realm_events::answered(ctx, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::Honor) => return super::realm_honor::answered(outcome),
        Some(CallKind::Preferences) => match decode(&call.payload) {
            Ok(update) => return super::preference_sync::answered(ctx, update),
            Err(error) => error,
        },
        Some(CallKind::Battleground) => match decode(&call.payload) {
            Ok(message) => {
                return super::battleground::route::answered(ctx, target, message, outcome)
            }
            Err(error) => error,
        },
        Some(CallKind::TicketQueue) => match decode::<TicketQueue>(&call.payload) {
            Ok(message) => return message.answered(ctx, outcome),
            Err(error) => error,
        },
        Some(CallKind::OfflineMaster | CallKind::QuestShare) => {
            return match outcome {
                Outcome::Undelivered(_) => Answer::Resend,
                _ => Answer::Settled,
            }
        }
        Some(CallKind::SoloKill | CallKind::GroupReputation | CallKind::KillLog) => {
            return super::pvp::remote_kill::answered(outcome)
        }
        Some(CallKind::TicketNotice) => {
            match decode::<super::ticket::TicketNotice>(&call.payload) {
                Ok(message) => return message.answered(ctx, outcome),
                Err(error) => error,
            }
        }
        Some(CallKind::AreaAlert) => match decode(&call.payload) {
            Ok(message) => return super::pvp::alert_answered(ctx, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::TransferResolve) => match decode(&call.payload) {
            Ok(message) => return transfer_resolve::answered(ctx, target, message, outcome),
            Err(error) => error,
        },
        Some(CallKind::RealmReport | CallKind::RankedRealmReport | CallKind::CharacterFacts) => {
            "a Peer Report kind on the Peer Call lane".into()
        }
        None => format!("unknown kind {}", call.kind),
    };
    let answer = match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Accepted | Outcome::Refused(_) | Outcome::Abandoned(_) => Answer::Settled,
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

fn subject(call: &PeerCall) -> String {
    let subject = match CallKind::of(call.kind) {
        Some(CallKind::PackageCreation) => {
            decode::<package_creation::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::PackageGuild) => {
            decode::<package_guild::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::PackageRelocation) => {
            decode::<package_relocation::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::CharacterProfiles) => {
            decode::<directory::ProfileReport>(&call.payload).map(|report| report.subject())
        }
        Some(CallKind::Party) => {
            decode::<realm_party::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Guild) => {
            decode::<realm_guild::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::WhoQuery) => {
            decode::<realm_communication::WhoQuery>(&call.payload).map(|query| query.subject())
        }
        Some(CallKind::Communication) => {
            decode::<realm_communication::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Transfer) => {
            decode::<transfer_call::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Auction) => {
            decode::<realm_auction::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Instance) => {
            decode::<instance_shard::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Mail) => {
            decode::<realm_mail::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Honor) => {
            decode::<super::realm_honor::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::GameEvent) => {
            decode::<realm_events::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::Preferences) => {
            decode::<super::preference_sync::Update>(&call.payload).map(|update| update.subject())
        }
        Some(CallKind::Battleground) => {
            decode::<super::battleground::route::Message>(&call.payload)
                .map(|message| message.subject())
        }
        Some(CallKind::TicketQueue) => {
            decode::<TicketQueue>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::QuestShare) => {
            decode::<super::quest::remote::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::OfflineMaster) => {
            decode::<realm_party::OfflineMaster>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::KillLog) => decode::<super::pvp::remote_kill::KillLog>(&call.payload)
            .map(|message| message.subject()),
        Some(CallKind::GroupReputation) => {
            decode::<super::pvp::remote_kill::GroupReputation>(&call.payload)
                .map(|message| message.subject())
        }
        Some(CallKind::SoloKill) => decode::<super::pvp::remote_kill::SoloKill>(&call.payload)
            .map(|message| message.subject()),
        Some(CallKind::TicketNotice) => {
            decode::<super::ticket::TicketNotice>(&call.payload).map(|notice| notice.subject())
        }
        Some(CallKind::AreaAlert) => {
            decode::<super::pvp::AlertCall>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::TransferResolve) => {
            decode::<transfer_resolve::Message>(&call.payload).map(|message| message.subject())
        }
        Some(CallKind::RealmReport | CallKind::RankedRealmReport | CallKind::CharacterFacts)
        | None => Err(String::new()),
    };
    subject.unwrap_or_else(|_| "unreadable".into())
}

fn settle(ctx: &ReducerContext, call: PeerCall, outcome: Outcome) {
    let (target, kind) = (call.database.0, call.kind);
    match &outcome {
        Outcome::Refused(reason) => spacetimedb::log::warn!(
            "Peer Call kind {kind} ({}) to {target} refused: {reason}",
            subject(&call)
        ),
        Outcome::Undelivered(error) => spacetimedb::log::warn!(
            "Peer Call kind {kind} ({}) to {target} undelivered: {error}",
            subject(&call)
        ),
        Outcome::Accepted | Outcome::Abandoned(_) => {}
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
pub fn peer_call_answered(
    ctx: &ReducerContext,
    call: PeerCall,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    settle(ctx, call, classify(result));
    Ok(())
}

fn resend(ctx: &ReducerContext, call: PeerCall) {
    if !is_peer(ctx, call.database.0)
        && answered(ctx, &call, Outcome::Abandoned(Abandonment::NeverRan)) == Answer::Settled
    {
        spacetimedb::log::warn!(
            "Peer Call kind {} ({}) to {} dropped: not a Peer Shard",
            call.kind,
            subject(&call),
            call.database.0
        );
        return;
    }
    queue(
        ctx,
        PeerCall {
            id: 0,
            attempt: call.attempt.saturating_add(1),
            ..call
        },
    );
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
    if answered(ctx, &retry.call, Outcome::Abandoned(Abandonment::NeverRan)) == Answer::Resend {
        return Err(format!(
            "Peer Call kind {} cannot be abandoned: it resends until it lands",
            retry.call.kind
        ));
    }
    spacetimedb::log::warn!(
        "Operator abandoned Peer Call kind {} ({}) to {}",
        retry.call.kind,
        subject(&retry.call),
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

#[cfg(test)]
mod tests {
    use spacetimedb::sats::{typespace::TypespaceBuilder, AlgebraicType};

    use super::*;

    #[test]
    fn a_report_at_its_payload_cap_fits_the_message_ceiling() {
        let report = PeerReport {
            id: u64::MAX,
            database: remote::Identity(Identity::ZERO),
            kind: u16::MAX,
            payload: Vec::new(),
        };
        let overhead = bsatn::to_len(&report).unwrap();
        assert!(overhead <= PEER_REPORT_ROW_OVERHEAD_BYTES, "{overhead}");
        let row = overhead + report::MAX_REPORT_BYTES;
        assert!(row <= crate::peer::MESSAGE_CEILING_BYTES, "{row}");
    }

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

    fn named(name: Option<impl std::fmt::Display>, ty: &AlgebraicType) -> String {
        let name = name.map(|name| name.to_string()).unwrap_or_default();
        format!("{name}:{}", shape(ty))
    }

    fn shape(ty: &AlgebraicType) -> String {
        match ty {
            AlgebraicType::Product(product) => {
                let elements: Vec<_> = (product.elements.iter())
                    .map(|element| named(element.name(), &element.algebraic_type))
                    .collect();
                format!("({})", elements.join(","))
            }
            AlgebraicType::Sum(sum) => {
                let variants: Vec<_> = (sum.variants.iter())
                    .map(|variant| named(variant.name(), &variant.algebraic_type))
                    .collect();
                format!("<{}>", variants.join("|"))
            }
            AlgebraicType::Array(array) => format!("[{}]", shape(&array.elem_ty)),
            primitive => format!("{primitive:?}"),
        }
    }

    fn layout<T: SpacetimeType>() -> String {
        shape(&T::make_type(&mut Inline))
    }

    #[test]
    fn each_kind_keeps_the_payload_layout_its_number_names() {
        let mut unpinned = CallKind::ALL.to_vec();
        for (kind, layout, pinned) in [
            (
                CallKind::PackageCreation,
                layout::<package_creation::Message>(),
                "<Request:(id:U64,package:String,name:String,race:U8,class:U8)|Grant:(request:(id:U64,package:String,name:String,race:U8,class:U8),account:[U8])|Created:(request:(id:U64,package:String,name:String,race:U8,class:U8),profile:(guid:U64,account_id:U64,world:(__identity__:U256),revision:U64,name:String,race:U8,class:U8,gender:U8,deleted:Bool))|Complete:(id:U64,result:<Pending:()|Created:U64|Refused:String>)>",
            ),
            (
                CallKind::PackageGuild,
                layout::<package_guild::Message>(),
                "<Request:(facts:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),ignores:[U64],level:U8,zone:U32,logout_micros:I64),authority:(guid:U64,world:(__identity__:U256),revision:U64,active:Bool),action:<some:<Invite:U64|Accept:(guild_id:U32,inviter_guid:U64,created_micros:I64)|Decline:(guild_id:U32,inviter_guid:U64,created_micros:I64)|Leave:()>|none:()>)|Invitation:(guid:U64,revision:U64,invitation:<some:(guild_id:U32,inviter_guid:U64,created_micros:I64)|none:()>)>",
            ),
            (
                CallKind::PackageRelocation,
                layout::<package_relocation::Message>(),
                "<Import:(crossing:(id:U64,guid:U64,account_id:U64,package:String,realm:(__identity__:U256),target:(__identity__:U256),revision:U64),account:[U8],blob:[U8])|Moved:(id:U64,guid:U64,account_id:U64,package:String,realm:(__identity__:U256),target:(__identity__:U256),revision:U64)|Release:(id:U64,guid:U64,account_id:U64,package:String,realm:(__identity__:U256),target:(__identity__:U256),revision:U64)>",
            ),
            (
                CallKind::Transfer,
                layout::<transfer_call::Message>(),
                "<Import:(crossing:(id:U64,guid:U64,account_id:U64,realm:(__identity__:U256),target:(__identity__:U256),revision:U64),traveller:<Package:String|WorldSession:(connection:U128,connected:Bool,adoption:<some:(server_seed:U32,client_seed:U32,client_proof:[U8],session:[U8],teleport_counter:U32,world_port:Bool)|none:()>)>,account:[U8],blob:[U8])|Moved:(crossing:(id:U64,guid:U64,account_id:U64,realm:(__identity__:U256),target:(__identity__:U256),revision:U64),traveller:<Package:String|WorldSession:(connection:U128,connected:Bool,adoption:<some:(server_seed:U32,client_seed:U32,client_proof:[U8],session:[U8],teleport_counter:U32,world_port:Bool)|none:()>)>)|Release:(crossing:(id:U64,guid:U64,account_id:U64,realm:(__identity__:U256),target:(__identity__:U256),revision:U64),traveller:<Package:String|WorldSession:(connection:U128,connected:Bool,adoption:<some:(server_seed:U32,client_seed:U32,client_proof:[U8],session:[U8],teleport_counter:U32,world_port:Bool)|none:()>)>)>",
            ),
            (
                CallKind::Honor,
                layout::<crate::native::realm_honor::Message>(),
                "<Start:(day:U32,config:(id:U8,maintenance_day:U8,timezone_hours:I8,minimum_kills:U8,decay:F32,pool_size_per_faction:U32,city_protector:Bool),force:Bool)|Prepare:(round:U64,day:U32,start:U32,force:Bool)|Ready:U64|Collect:U64|Scores:(round:U64,index:U32,total:U32,scores:[(contender:(character_guid:U64,team:U32,level:U32,honorable_kills:U32,honor:U32,rank_points:F32),race:U8,previous_place:U32,missed:U32)])|Awards:(round:U64,index:U32,awards:[(guid:U64,previous_points:F32,outcome:(standing:U32,rank_points:F32),missed:U32,decay:F32)],titles:<some:[(race:U8,guid:U64)]|none:()>)|Paid:U64>",
            ),
            (
                CallKind::Preferences,
                layout::<crate::native::preference_sync::Update>(),
                "(account:U64,guid:U64,connection:U128,revision:U64,change:<Tutorials:[U32]|Global:(data_type:U8,data:[U8])|Clear:()>)",
            ),
            (
                CallKind::Battleground,
                layout::<crate::native::battleground::route::Message>(),
                "<Request:(actor:(guid:U64,race:U8,level:U8,deserter:Bool),account:U64,connection:U128,source:(__identity__:U256),action:<List:(map:U32,npc:U64)|Join:(map:U32,wanted:U32,party:Bool,exit:U32,x:F32,y:F32,z:F32,o:F32)|Port:(map:U32,enter:Bool)|Status:()|Login:()|Level:U8>)|Execute:(request:(actor:(guid:U64,race:U8,level:U8,deserter:Bool),account:U64,connection:U128,source:(__identity__:U256),action:<List:(map:U32,npc:U64)|Join:(map:U32,wanted:U32,party:Bool,exit:U32,x:F32,y:F32,z:F32,o:F32)|Port:(map:U32,enter:Bool)|Status:()|Login:()|Level:U8>),roster:<some:[<some:(guid:U64,race:U8,level:U8,deserter:Bool)|none:()>]|none:()>)|Reply:(guid:U64,opcode:U16,body:[U8])|Deliver:(guid:U64,connection:U128,opcode:U16,body:[U8])|Admit:(guid:U64,connection:U128,map:U32,instance:U64,expires:I64,x:F32,y:F32,z:F32,o:F32,status:[U8])|Announce:String|Broadcast:String|Offline:U64>",
            ),
            (
                CallKind::GameEvent,
                layout::<realm_events::Message>(),
                "<Hold:(event_entry:U32,revision:U64,origin:(__identity__:U256),running:<some:Bool|none:()>,scripted:Bool)|StartMail:(id:U64,event_entry:U32,race_mask:U32,quest_entry:U32,mail_template_id:U32,sender_entry:U32)|Letter:(mail:(id:U64,event_entry:U32,race_mask:U32,quest_entry:U32,mail_template_id:U32,sender_entry:U32),recipient:U64)>",
            ),
            (
                CallKind::OfflineMaster,
                layout::<realm_party::OfflineMaster>(),
                "(group_id:U64,previous:U64)",
            ),
            (
                CallKind::KillLog,
                layout::<crate::native::pvp::remote_kill::KillLog>(),
                "(guid:U64,connection:U128,tap:U64,victim:U64)",
            ),
            (
                CallKind::GroupReputation,
                layout::<crate::native::pvp::remote_kill::GroupReputation>(),
                "(guid:U64,connection:U128,reward:<Kill:(entry:U32,level:U32)|Rajaxx:(base:I32,helper:I32,survivors:U32)>)",
            ),
            (
                CallKind::SoloKill,
                layout::<crate::native::pvp::remote_kill::SoloKill>(),
                "(tagger:U64,connection:U128,victim:U64,entry:U32,level:U32,map_id:U32,instance_id:U64,traits:U32,no_kill_reward:Bool,share:F32,honorless:Bool)",
            ),
            (
                CallKind::TicketNotice,
                layout::<crate::native::ticket::TicketNotice>(),
                "(name:String,category:U8,number:U64,event:<Created:()|Edited:()|Abandoned:()>,sent_secs:U64)",
            ),
            (
                CallKind::AreaAlert,
                layout::<crate::native::pvp::AlertCall>(),
                "<Request:(area_id:U32,map_id:U32,instance_id:U64,tap_race:U8,sent_seconds:U64)|Announce:(area_id:U32,map_id:U32,instance_id:U64,tap_race:U8,sent_seconds:U64)>",
            ),
            (
                CallKind::TransferResolve,
                layout::<transfer_resolve::Message>(),
                "<Ask:(transfer_id:U64,guid:U64)|Answer:(transfer_id:U64,held:Bool)>",
            ),
            (
                CallKind::CharacterFacts,
                layout::<fact_report::FactReport>(),
                "(presence:[(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),guild:<some:(ignores:[U64],level:U8,zone:U32,logout_micros:I64)|none:()>,package:<some:(guid:U64,world:(__identity__:U256),revision:U64,active:Bool)|none:()>)],guild:[(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),guild:<some:(ignores:[U64],level:U8,zone:U32,logout_micros:I64)|none:()>,package:<some:(guid:U64,world:(__identity__:U256),revision:U64,active:Bool)|none:()>)])",
            ),
            (
                CallKind::CharacterProfiles,
                layout::<directory::ProfileReport>(),
                "(profiles:[(guid:U64,account_id:U64,world:(__identity__:U256),revision:U64,name:String,race:U8,class:U8,gender:U8,deleted:Bool)],snapshot:<some:(revision:U64,index:U32,total:U32)|none:()>)",
            ),
            (
                CallKind::Party,
                layout::<realm_party::Message>(),
                "<Command:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),opcode:U32,body:[U8])|Chat:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),kind:U8,language:U32,message:String)|MeetingStone:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),request:<Join:U32|Leave:()|Info:()|JoinWithTree:(area:U32,tree:U8)>)|Reset:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),bindings:[(map:U32,instance:U64,world:<some:(__identity__:U256)|none:()>)],expires:I64)|Package:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),authority:(guid:U64,world:(__identity__:U256),revision:U64,active:Bool),action:<Presence:()|Invite:U64|Accept:()|Answer:(id:U64,inviter:U64)|Leave:()>)>",
            ),
            (
                CallKind::Guild,
                layout::<realm_guild::Message>(),
                "<Command:(facts:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),ignores:[U64],level:U8,zone:U32,logout_micros:I64),opcode:U32,body:[U8])|Create:(facts:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),ignores:[U64],level:U8,zone:U32,logout_micros:I64),leader:<some:String|none:()>,target:U64,name:String)|Transaction:(facts:(character:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),ignores:[U64],level:U8,zone:U32,logout_micros:I64),id:U64,operation:<Payment:<Emblem:(emblem_style:U32,emblem_color:U32,border_style:U32,border_color:U32,background_color:U32)|Charter:(charter_item_guid:U64,name:String,payer_name:String,payer_team:U32)>|TurnIn:U64|Close:U64|Verify:U64|Import:(petition:(petition_id:U32,charter_item_guid:U64,owner_guid:U64,owner_name:String,team:U32,name:String,created_micros:I64),signatures:[(signature_key:U64,petition_id:U32,signer_guid:U64,signer_name:String,signer_realm_account:U64,signed_micros:I64)])|Reconcile:[U64]>)>",
            ),
            (
                CallKind::Communication,
                layout::<realm_communication::Message>(),
                "<Request:(actor:(account_id:U64,connection:U128,guid:U64),command:<Who:(team:U32,min_level:U8,max_level:U8,name:String,guild:String,races:U32,classes:U32,zones:[U32],search:[String])|Whisper:(speaker:(race:U8,chat_tag:U8),language:U32,message:String,target_name:String)>)|Query:(query_id:U64,request:(actor:(account_id:U64,connection:U128,guid:U64),command:<Who:(team:U32,min_level:U8,max_level:U8,name:String,guild:String,races:U32,classes:U32,zones:[U32],search:[String])|Whisper:(speaker:(race:U8,chat_tag:U8),language:U32,message:String,target_name:String)>))|Answer:(query_id:U64,characters:[(participant:(account_id:U64,connection:U128,guid:U64),name:String,guild:String,race:U8,class:U8,level:U8,zone:U32,ignores_speaker:Bool,away_kind:U8,away_message:String)],matched:U32)|HandBack:(fan_out_id:U64,recipient:(account_id:U64,connection:U128,guid:U64))|MutedWhisper:(actor:(account_id:U64,connection:U128,guid:U64),request:(speaker:(race:U8,chat_tag:U8),language:U32,message:String,target_name:String),seconds:I64)|StaffWhispers:(actor:(account_id:U64,connection:U128,guid:U64),change:<some:Bool|none:()>)|RedemptionRequest:()|RedemptionLine:()|Population:(revision:U64,active:U32)>",
            ),
            // Kind 11 carries these as bytes inside its messages, decoded as strictly.
            (
                CallKind::Instance,
                layout::<instance_shard::Admission>(),
                "(request:(id:U64,actor:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),map:U32,binding:U64,trigger:U32,x:F32,y:F32,z:F32,o:F32,expires:I64),binding_world:<some:(__identity__:U256)|none:()>,queued_group:<some:U64|none:()>)",
            ),
            (
                CallKind::Instance,
                layout::<instance_shard::AdmissionParty>(),
                "(group:U64,snapshot:[U8])",
            ),
            (
                CallKind::Instance,
                layout::<crate::native::instance_reset::Reset>(),
                "(actor:(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64),bindings:[(map:U32,instance:U64,world:<some:(__identity__:U256)|none:()>)],group_id:U64,offline:Bool,expires:I64)",
            ),
            (
                CallKind::Instance,
                layout::<crate::native::realm_party::Update>(),
                "(revision:U64,characters:[(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64)],rosters:[(group_id:U64,leader:U64,loot_method:U8,loot_threshold:U8,master:U64,kind:U8,members:[(guid:U64,raid_slot:U8)],icons:[(icon:U8,target:U64)],disband:<some:(group_id:U64,members:[U64],survivor:<some:U64|none:()>)|none:()>)],events:[(recipient:U64,connection:U128,kind:U8,other:U64,payload:String)],absent:[U64],events_expire_micros:I64)",
            ),
            (
                CallKind::Auction,
                layout::<realm_auction::Message>(),
                "<Request:(operation:U64,guid:U64,connection:U128,request:[U8])|Answer:(operation:U64,guid:U64,connection:U128,answer:[U8])>",
            ),
            // Kind 10 carries these as bytes inside its messages, decoded as strictly.
            (
                CallKind::Auction,
                layout::<realm_auction::Request>(),
                "<Query:(viewer:(guid:U64,level:U32,class:U8,learned:[U32]),house:U32,kind:U8,body:[U8])|List:(receipt:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),text:<some:String|none:()>)|RepeatListing:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32)|Bid:(house:U32,id:U32,offer:U32)|Quote:(house:U32,id:U32)|Cancel:(house:U32,id:U32,paid:U32)|Import:(listing:(id:U32,listing_operation_id:U64,house:U32,owner_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,highest_bidder_guid:U64,highest_bid:U32,deposit:U32,created_at:(__timestamp_micros_since_unix_epoch__:I64),expires_at:(__timestamp_micros_since_unix_epoch__:I64),revision:U64,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),receipt:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),text:<some:String|none:()>)|ListFlagged:(listing:(receipt:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),text:<some:String|none:()>),dynflags:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64))|ListSigned:(listing:(receipt:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),text:<some:String|none:()>),dynflags:<some:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64)|none:()>,creator_guid:U64)|UnfundedBid:(house:U32,id:U32,offer:U32)|UsableQuery:(query:(viewer:(guid:U64,level:U32,class:U8,learned:[U32]),house:U32,kind:U8,body:[U8]),eligibility:(race:U8,dead:Bool,highest_rank:U8,skills:[(line:U32,value:U16)],standings:[(faction:U32,standing:I32)]))|ListItem:(listing:(receipt:(operation_id:U64,auction_id:U32,actor_guid:U64,item_guid:U64,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,start_bid:U32,buyout:U32,duration_minutes:U32,deposit:U32,created_micros:I64,expires_micros:I64,house:U32,deposit_rate:U32,consignment_rate:U32,random_property_id:U32,item_text_id:U32),text:<some:String|none:()>),dynflags:<some:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64,crafter_guid:U64)|none:()>,creator_guid:U64,original:<some:(item_guid:U64,item:(guid:U64,entry:U32,owner_identity:(__identity__:U256),owner_guid:U64,slot:U8,stack_count:U32,durability:U32,created_at:(__timestamp_micros_since_unix_epoch__:I64),enchant_id:U32,soulbound:Bool,random_property_id:U32,item_text_id:U32),temporary_enchantment:<some:(enchant_id:U32,remaining_micros:I64,charges:U32)|none:()>)|none:()>)>",
            ),
            (
                CallKind::Auction,
                layout::<realm_auction::Answer>(),
                "<Query:[(opcode:U16,body:[U8])]|Quote:U32|Complete:(spent:U32,packets:[(opcode:U16,body:[U8])])|Listed:U32>",
            ),
            (
                CallKind::Instance,
                layout::<instance_shard::Message>(),
                "<Entry:(request:[U8])|Admit:(source:(__identity__:U256),request:[U8],party:[U8])|Answer:(request:[U8],admitted:<Instance:U64|Refused:String>)|Reset:(request:[U8],party:[U8])|ResetResult:(request:[U8],result:<some:[(map:U32,failure:<some:<Occupied:()|Offline:()>|none:()>)]|none:()>)|EntryAs:(call:(request:[U8]),facts:(gm:Bool,locked:Bool))|AdmitAs:(call:(source:(__identity__:U256),request:[U8],party:[U8]),facts:(gm:Bool,locked:Bool))|Placement:(group:U64,leader:U64,previous:<some:U64|none:()>,map:U32,inherited:U64,revision:U64)|Displaced:(change:(group:U64,leader:U64,previous:<some:U64|none:()>,map:U32,inherited:U64,revision:U64),party:[U8])>",
            ),
            (
                CallKind::Mail,
                layout::<realm_mail::Message>(),
                "<Parcel:(mail:(id:U64,recipient_guid:U64,sender_guid:U64,subject:String,body:String,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,money:U32,cod:U32,was_read:Bool,created_at:(__timestamp_micros_since_unix_epoch__:I64),random_property_id:U32,sender_kind:U8,sender_entry:U32,check_flags:U32,mail_template_id:U32,deliver_micros:I64,item_text_id:U32),text:<some:String|none:()>)|FlaggedParcel:(parcel:(mail:(id:U64,recipient_guid:U64,sender_guid:U64,subject:String,body:String,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,money:U32,cod:U32,was_read:Bool,created_at:(__timestamp_micros_since_unix_epoch__:I64),random_property_id:U32,sender_kind:U8,sender_entry:U32,check_flags:U32,mail_template_id:U32,deliver_micros:I64,item_text_id:U32),text:<some:String|none:()>),dynflags:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64))|IdentifiedParcel:(parcel:(mail:(id:U64,recipient_guid:U64,sender_guid:U64,subject:String,body:String,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,money:U32,cod:U32,was_read:Bool,created_at:(__timestamp_micros_since_unix_epoch__:I64),random_property_id:U32,sender_kind:U8,sender_entry:U32,check_flags:U32,mail_template_id:U32,deliver_micros:I64,item_text_id:U32),text:<some:String|none:()>),item_guid:U64,dynflags:<some:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64)|none:()>)|SignedParcel:(item:(parcel:(mail:(id:U64,recipient_guid:U64,sender_guid:U64,subject:String,body:String,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,money:U32,cod:U32,was_read:Bool,created_at:(__timestamp_micros_since_unix_epoch__:I64),random_property_id:U32,sender_kind:U8,sender_entry:U32,check_flags:U32,mail_template_id:U32,deliver_micros:I64,item_text_id:U32),text:<some:String|none:()>),item_guid:U64,dynflags:<some:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64)|none:()>),creator_guid:U64)|Control:<Staff:String|Submit:(actor:(guid:U64,ownership:<some:(account_id:U64,generation:U64,request_nonce:U128)|none:()>),connection:<some:U128|none:()>,letter:(recipient_guid:U64,subject:String,body:String,money:U32,cod:U32,item_guid:U64),policy:(threshold:U32,expiry:U32,limit:U32),initial:<Send:()|Full:()|Missing:()|OtherTeam:()|Invalid:()|Trial:()|Suppress:()>)|Check:(id:U64,account:U64,recipient:<some:U64|none:()>)|Facts:(id:U64,level:U8,mailbox:<some:U32|none:()>)|Reply:(submission:(actor:(guid:U64,ownership:<some:(account_id:U64,generation:U64,request_nonce:U128)|none:()>),connection:<some:U128|none:()>,letter:(recipient_guid:U64,subject:String,body:String,money:U32,cod:U32,item_guid:U64),policy:(threshold:U32,expiry:U32,limit:U32),initial:<Send:()|Full:()|Missing:()|OtherTeam:()|Invalid:()|Trial:()|Suppress:()>),decision:<Send:()|Full:()|Missing:()|OtherTeam:()|Invalid:()|Trial:()|Suppress:()>)>|ItemParcel:(signed:(item:(parcel:(mail:(id:U64,recipient_guid:U64,sender_guid:U64,subject:String,body:String,item_entry:U32,item_stack_count:U32,item_durability:U32,item_enchant_id:U32,item_soulbound:Bool,money:U32,cod:U32,was_read:Bool,created_at:(__timestamp_micros_since_unix_epoch__:I64),random_property_id:U32,sender_kind:U8,sender_entry:U32,check_flags:U32,mail_template_id:U32,deliver_micros:I64,item_text_id:U32),text:<some:String|none:()>),item_guid:U64,dynflags:<some:(unlocked:Bool,wrapped_entry:U32,wrapped_unlocked:Bool,gift_creator_guid:U64)|none:()>),creator_guid:U64),original:(item_guid:U64,item:(guid:U64,entry:U32,owner_identity:(__identity__:U256),owner_guid:U64,slot:U8,stack_count:U32,durability:U32,created_at:(__timestamp_micros_since_unix_epoch__:I64),enchant_id:U32,soulbound:Bool,random_property_id:U32,item_text_id:U32),temporary_enchantment:<some:(enchant_id:U32,remaining_micros:I64,charges:U32)|none:()>))>",
            ),
            (
                CallKind::RealmReport,
                layout::<realm_report::RealmReport>(),
                "(revision:U64,profiles:[(guid:U64,account_id:U64,world:(__identity__:U256),revision:U64,name:String,race:U8,class:U8,gender:U8,deleted:Bool)],guilds:[(guild_id:U32,guild:<some:(guild_id:U32,name_key:String,name:String,leader_guid:U64,team:U32,motd:String,info:String,emblem_style:U32,emblem_color:U32,border_style:U32,border_color:U32,background_color:U32,created_micros:I64)|none:()>,ranks:[(id:U64,guild_id:U32,rank_id:U32,name:String,rights:U32)])],memberships:[(guid:U64,revision:U64,guild_id:U32,member:<some:(character_guid:U64,guild_id:U32,rank_id:U32,name:String,public_note:String,officer_note:String,realm_account_id:U64,joined_micros:I64)|none:()>)],group:(characters:[(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64)],rosters:[(group_id:U64,leader:U64,loot_method:U8,loot_threshold:U8,master:U64,kind:U8,members:[(guid:U64,raid_slot:U8)],icons:[(icon:U8,target:U64)],disband:<some:(group_id:U64,members:[U64],survivor:<some:U64|none:()>)|none:()>)],absent:[U64],events:[(id:U64,recipient:U64,connection:U128,kind:U8,other:U64,payload:String,expires_micros:I64,revision:U64)]),invitations:[(guid:U64,revision:U64,invitation:<some:(guild_id:U32,inviter_guid:U64,created_micros:I64)|none:()>)])",
            ),
            (
                CallKind::RankedRealmReport,
                layout::<realm_report::RankedRealmReport>(),
                "(report:(revision:U64,profiles:[(guid:U64,account_id:U64,world:(__identity__:U256),revision:U64,name:String,race:U8,class:U8,gender:U8,deleted:Bool)],guilds:[(guild_id:U32,guild:<some:(guild_id:U32,name_key:String,name:String,leader_guid:U64,team:U32,motd:String,info:String,emblem_style:U32,emblem_color:U32,border_style:U32,border_color:U32,background_color:U32,created_micros:I64)|none:()>,ranks:[(id:U64,guild_id:U32,rank_id:U32,name:String,rights:U32)])],memberships:[(guid:U64,revision:U64,guild_id:U32,member:<some:(character_guid:U64,guild_id:U32,rank_id:U32,name:String,public_note:String,officer_note:String,realm_account_id:U64,joined_micros:I64)|none:()>)],group:(characters:[(guid:U64,account_id:U64,connection:U128,world:(__identity__:U256),name:String,race:U8,class:U8,chat_tag:U8,identity:(__identity__:U256),online:Bool,stats:<some:(health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,level:U32,zone_id:U32,x:F32,y:F32,dead:Bool,player_flags:U32,auras:[(slot:U8,spell_id:U32)],pet:<some:(guid:U64,name:String,display_id:U32,health:U32,max_health:U32,power:U32,max_power:U32,unit_bytes_0:U32,auras:[(slot:U8,spell_id:U32)])|none:()>)|none:()>,revision:U64)],rosters:[(group_id:U64,leader:U64,loot_method:U8,loot_threshold:U8,master:U64,kind:U8,members:[(guid:U64,raid_slot:U8)],icons:[(icon:U8,target:U64)],disband:<some:(group_id:U64,members:[U64],survivor:<some:U64|none:()>)|none:()>)],absent:[U64],events:[(id:U64,recipient:U64,connection:U128,kind:U8,other:U64,payload:String,expires_micros:I64,revision:U64)]),invitations:[(guid:U64,revision:U64,invitation:<some:(guild_id:U32,inviter_guid:U64,created_micros:I64)|none:()>)]),ranks:[(account_id:U64,security:U8)])",
            ),
            (
                CallKind::WhoQuery,
                layout::<realm_communication::WhoQuery>(),
                "(call:(query_id:U64,request:(actor:(account_id:U64,connection:U128,guid:U64),command:<Who:(team:U32,min_level:U8,max_level:U8,name:String,guild:String,races:U32,classes:U32,zones:[U32],search:[String])|Whisper:(speaker:(race:U8,chat_tag:U8),language:U32,message:String,target_name:String)>)),security:U8,locale:U8)",
            ),
            (
                CallKind::QuestShare,
                layout::<crate::native::quest::remote::Message>(),
                "(starter:U64,starter_session:U128,receiver:U64,receiver_session:U128,quest:U32,offered:U64,action:<Verify:()|Decision:Bool|Answer:U8>)",
            ),
            (
                CallKind::TicketQueue,
                layout::<TicketQueue>(),
                "<Report:(source:(__identity__:U256),revision:U64,ages:(first:<some:(created:U64,modified:U64)|none:()>,changed:U64))|Policy:(id:U8,revision:U64,origin:(__identity__:U256),enabled:Bool,min_level:U32)|Resolve:(guid:U64,name:String,operator:(__identity__:U256),issued:U64,answer:<some:String|none:()>)>",
            ),
        ] {
            assert_eq!(
                layout, pinned,
                "the payload layout of Peer Call kind {kind:?} changed. A variant appended to its \
                 message enum, or a pure rename, is harmless on the wire: pin the new layout. Any \
                 other change needs a new kind number (ADR 0010 decision 4). Kind 12 carries a \
                 `game_mail` row, which waiting Mail parcels store too: drain them first, as \
                 docs/danger-zones.md#mail-layout-changes says."
            );
            unpinned.retain(|other| *other != kind);
        }
        assert!(unpinned.is_empty(), "no layout is pinned for {unpinned:?}");
    }

    #[test]
    fn the_transfer_kind_pins_each_layer_it_decodes() {
        for (name, layout, pinned, required) in [
            (
                "Account",
                layout::<crate::auth::Account>(),
                "(id:U64,username:String,salt:[U8],verifier:[U8],identity:<some:(__identity__:U256)|none:()>,banned:Bool,alpha_test_tools:Bool,gm_level:U8)",
                "an older target refuses the Import and the Character turns back, so update every \
                 World Shard before Transfers resume (docs/character-transfer.md#manifest-discipline)",
            ),
            (
                "Session",
                layout::<crate::auth::Session>(),
                "(account_id:U64,session_key:[U8],identity:<some:(__identity__:U256)|none:()>,created_at:(__timestamp_micros_since_unix_epoch__:I64),expires_at:(__timestamp_micros_since_unix_epoch__:I64))",
                "an older target refuses the Import and the Character turns back, so update every \
                 World Shard before Transfers resume (docs/character-transfer.md#manifest-discipline)",
            ),
            (
                "ExportBlob",
                layout::<crate::transfer::ExportBlob>(),
                "(transfer_id:U64,character_guid:U64,money:U32,manifest:[(table:String,hot:Bool)],dest_map_id:U32,dest_instance_id:U64,dest_x:F32,dest_y:F32,dest_z:F32,dest_o:F32,character_row:[U8],payload:[(table:String,rows:[U8])])",
                "give the Transfer a new kind number (ADR 0010 decision 4)",
            ),
        ] {
            assert_eq!(
                layout, pinned,
                "the {name} layout inside Peer Call kind 13 changed: {required}"
            );
        }
    }

    #[test]
    fn the_receiver_keeps_the_signature_older_shards_call() {
        use spacetimedb::rt::FnInfo;
        let _: fn(&ReducerContext, u16, Vec<u8>, u32) -> Result<(), String> = idc_peer_call;
        assert_eq!(
            <idc_peer_call as FnInfo>::ARG_NAMES[1..],
            [Some("kind"), Some("payload"), Some("attempt")],
            "every Shard calls idc_peer_call by its signature hash, which covers parameter names, \
             types and return types: a change breaks each call between Module versions"
        );
    }

    #[test]
    fn the_report_receiver_keeps_the_signature_older_shards_call() {
        use spacetimedb::rt::FnInfo;
        let _: fn(&ReducerContext, u16, Vec<u8>) -> Result<(), String> = idc_peer_report;
        assert_eq!(
            <idc_peer_report as FnInfo>::ARG_NAMES[1..],
            [Some("kind"), Some("payload")],
            "every Shard calls idc_peer_report by its signature hash, which covers parameter \
             names, types and return types: a change breaks each report between Module versions"
        );
    }
}
