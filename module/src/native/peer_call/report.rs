use spacetimedb::{reducer, table, Identity, ReducerContext, ScheduleAt, Table, TimeDuration};

use spacetimedb::{sats::bsatn, Serialize};

use super::{game_peer_report, remote, CallKind, Outcome, PeerReport};
use crate::{
    native::{fact_report, realm_report},
    peer::is_peer,
};

/// A value that a Peer Report carries as it stands when the report is built. The stored number of
/// each variant is never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReportKey {
    Group(u64),
    GroupCharacter(u64),
    Guild(u32),
    GuildMembership(u64),
    Profile(u64),
    PackageGuildInvitation(u64),
    /// The presence a World Shard holds for a Character in `game_character_fact_report`.
    CharacterFacts(u64),
    /// The guild facts a World Shard holds for a Character in `game_character_guild_fact_report`.
    CharacterGuildFacts(u64),
}

impl ReportKey {
    fn stored(self) -> (u8, u64) {
        match self {
            Self::Group(id) => (1, id),
            Self::GroupCharacter(guid) => (2, guid),
            Self::Guild(id) => (3, id.into()),
            Self::GuildMembership(guid) => (4, guid),
            Self::Profile(guid) => (5, guid),
            Self::PackageGuildInvitation(guid) => (6, guid),
            Self::CharacterFacts(guid) => (7, guid),
            Self::CharacterGuildFacts(guid) => (8, guid),
        }
    }

    fn of(kind: u8, subject: u64) -> Option<Self> {
        Some(match kind {
            1 => Self::Group(subject),
            2 => Self::GroupCharacter(subject),
            3 => Self::Guild(u32::try_from(subject).ok()?),
            4 => Self::GuildMembership(subject),
            5 => Self::Profile(subject),
            6 => Self::PackageGuildInvitation(subject),
            7 => Self::CharacterFacts(subject),
            8 => Self::CharacterGuildFacts(subject),
            _ => return None,
        })
    }
}

/// The most payload bytes a report holds: the Message Ceiling less the other columns of its
/// `game_peer_report` row, so `peer::queue` never refuses a report the builder accepted.
pub(crate) const MAX_REPORT_BYTES: usize =
    crate::peer::MESSAGE_CEILING_BYTES - super::PEER_REPORT_ROW_OVERHEAD_BYTES;

pub(crate) struct Report {
    pub(crate) payload: Vec<u8>,
    pub(crate) kind: CallKind,
    /// How many of the keys, in order, the report carries.
    pub(crate) keys: usize,
    /// How many Group events the report carries.
    pub(crate) events: usize,
    /// The newest Group event the report carries, or 0.
    pub(crate) last_event: u64,
}

/// What alone exceeds the report size, which the sender holds or drops instead of blocking its
/// lane.
pub(crate) enum Skipped {
    Key,
    Event(u64),
}

pub(crate) enum Built {
    Nothing,
    Report(Report),
    Oversized(Skipped),
}

/// Encodes the largest report that fits: `assemble(key_count, event_count)` builds one of the first
/// `key_count` of `key_total` keys and the first `event_count` of `event_ids` (the events that fit
/// the cap, oldest first, of `pending_events` in all). Keys go only with every pending event, and
/// keys halve before events.
pub(crate) fn fit<T: Serialize>(
    kind: CallKind,
    key_total: usize,
    event_ids: &[u64],
    pending_events: usize,
    mut assemble: impl FnMut(usize, usize) -> T,
) -> Built {
    let (mut key_count, mut event_count) = (key_total, event_ids.len());
    if key_count == 0 && event_count == 0 {
        return Built::Nothing;
    }
    loop {
        if event_count < pending_events {
            key_count = 0;
        }
        let payload = match bsatn::to_vec(&assemble(key_count, event_count)) {
            Ok(payload) => payload,
            Err(error) => {
                spacetimedb::log::error!("a Peer Report does not encode: {error}");
                return Built::Nothing;
            }
        };
        if payload.len() <= MAX_REPORT_BYTES {
            return Built::Report(Report {
                payload,
                kind,
                keys: key_count,
                events: event_count,
                last_event: event_ids[..event_count].last().copied().unwrap_or(0),
            });
        }
        match (key_count, event_count) {
            (1, 0) => return Built::Oversized(Skipped::Key),
            (0, 1) => return Built::Oversized(Skipped::Event(event_ids[0])),
            (0, _) => event_count /= 2,
            _ => key_count /= 2,
        }
    }
}

/// Builds the next report to `peer`: a World Shard reports its Characters' facts to its Realm Shard,
/// and a Realm Shard reports its state to any other peer.
fn build(
    ctx: &ReducerContext,
    peer: Identity,
    keys: &[ReportKey],
    accepted_event: u64,
    event_cap: usize,
) -> Built {
    if crate::peer::realm_shard(ctx) == Some(peer) {
        fact_report::build(ctx, keys)
    } else {
        realm_report::build(ctx, keys, accepted_event, event_cap)
    }
}

/// A changed key that `peer` has not accepted yet. Reports take keys oldest first, by `id`.
#[table(
    accessor = game_peer_report_key,
    index(accessor = by_peer, btree(columns = [peer, kind, subject])),
    index(accessor = by_age, btree(columns = [peer, id])),
    index(accessor = by_report, btree(columns = [report]))
)]
#[derive(Clone)]
pub struct PeerReportKey {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub peer: Identity,
    pub kind: u8,
    pub subject: u64,
    /// The Peer Report in flight that carries this key, or 0 while none does.
    pub report: u64,
    /// Reports that failed on this key alone since it was last held.
    pub failures: u32,
    /// How many times this key has been held; each hold lasts twice the one before.
    pub holds: u32,
    /// Until when the key waits after its last hold, in microseconds since the Unix epoch; 0 if it
    /// was never held. The Operator finds keys that have been held with `held_until > 0`.
    pub held_until: i64,
}

/// Exists while `peer` has keys or Group events to receive or a report in flight.
#[table(accessor = game_peer_report_due, scheduled(send_peer_report))]
pub struct PeerReportDue {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub peer: Identity,
    /// The Peer Report in flight, or 0.
    pub report: u64,
    /// Failed sends since the last accepted report; it sets the next wait.
    pub attempt: u32,
    /// The newest Group event the peer accepted.
    pub accepted_event: u64,
    /// The newest Group event the report in flight carries.
    pub report_event: u64,
    /// How many keys the next report may carry: half the keys of a failed report that carried
    /// keys, twice the cap after an accepted report other than an accepted probe.
    pub key_cap: u32,
    /// How many events the next report may carry: half the events of a failed report that carried
    /// no keys, twice the cap after any accepted report.
    pub event_cap: u32,
    pub carried_keys: u32,
    pub carried_events: u32,
    /// A key whose report of that key and the pending events failed. The next report carries only
    /// the events; the key is blamed when that report is accepted.
    pub probe: u64,
    /// Set when a report of events alone failed: reports carry only events until one is accepted.
    pub events_only: bool,
    /// The event that the last report of one event and no keys carried, and how many such reports
    /// of it failed with blame.
    pub failing_event: u64,
    pub event_failures: u32,
}

crate::outside_table_catalog!(game_peer_report_key, game_peer_report_due);
crate::virtual_clock_exempt!(game_peer_report_due);

const MAX_REPORT_ITEMS: u32 = 256;
const FAILURES_BEFORE_HOLD: u32 = 3;
const FIRST_HOLD_MICROS: i64 = 10_000_000;
const LAST_HOLD_MICROS: i64 = 600_000_000;
const FIRST_RESEND_MICROS: i64 = 1_000_000;
const LAST_RESEND_MICROS: i64 = 30_000_000;
// The host resends an undelivered message without telling the Module, so only a log shows a stall.
const STALLED_MICROS: i64 = 600_000_000;
// SpacetimeDB 2.14.0's texts for a panic and an exhausted budget (`module_host_actor.rs`).
const PANIC: &str = "The instance encountered a fatal error.";
const BUDGET: &str = "Module energy budget exhausted.";
const NOT_A_PEER: &str = "caller is not a Peer Shard";

fn at(ctx: &ReducerContext, micros: i64) -> ScheduleAt {
    (ctx.timestamp + TimeDuration::from_micros(micros)).into()
}

fn now(ctx: &ReducerContext) -> i64 {
    ctx.timestamp.to_micros_since_unix_epoch()
}

/// Marks `keys` changed for `peer`, whose next report carries their values as they stand then. A
/// pending or held key keeps its place and its failures.
pub(crate) fn mark(ctx: &ReducerContext, peer: Identity, keys: &[ReportKey]) {
    mark_keys(ctx, peer, keys, false);
}

/// Marks `keys` as `mark` does, and forgets their failures and holds.
pub(crate) fn mark_afresh(ctx: &ReducerContext, peer: Identity, keys: &[ReportKey]) {
    mark_keys(ctx, peer, keys, true);
}

fn mark_keys(ctx: &ReducerContext, peer: Identity, keys: &[ReportKey], afresh: bool) {
    let table = ctx.db.game_peer_report_key();
    for (kind, subject) in keys.iter().map(|key| key.stored()) {
        match table.by_peer().filter((peer, kind, subject)).next() {
            Some(key) if afresh => {
                table.id().update(PeerReportKey {
                    report: 0,
                    failures: 0,
                    holds: 0,
                    held_until: 0,
                    ..key
                });
            }
            Some(key) if key.report == 0 => {}
            Some(key) => {
                // Marked again during its flight: it goes to the back, so a key that changes every
                // round trip cannot hold the front of the lane.
                table.id().delete(key.id);
                table.insert(PeerReportKey {
                    id: 0,
                    report: 0,
                    ..key
                });
            }
            None => {
                table.insert(PeerReportKey {
                    id: 0,
                    peer,
                    kind,
                    subject,
                    report: 0,
                    failures: 0,
                    holds: 0,
                    held_until: 0,
                });
            }
        }
    }
    expect(ctx, peer);
}

/// Schedules a report to `peer`. A row parked until a held key's release, or waiting out a failure,
/// moves forward to when its backoff allows, so a new key or event does not wait for the release.
/// A new due row starts after every Group event stored so far, which every earlier due row of
/// `peer` accepted before it was deleted.
pub(crate) fn expect(ctx: &ReducerContext, peer: Identity) {
    let dues = ctx.db.game_peer_report_due();
    if let Some(due) = dues.peer().find(peer) {
        let wait = resend_wait(due.attempt);
        let later = match due.scheduled_at {
            ScheduleAt::Time(time) => time.to_micros_since_unix_epoch() > now(ctx) + wait,
            ScheduleAt::Interval(_) => true,
        };
        if due.report == 0 && later {
            dues.id().update(PeerReportDue {
                scheduled_at: at(ctx, wait),
                ..due
            });
        }
    } else {
        dues.insert(PeerReportDue {
            id: 0,
            scheduled_at: at(ctx, 0),
            peer,
            report: 0,
            attempt: 0,
            accepted_event: realm_report::stored_event_mark(ctx),
            report_event: 0,
            key_cap: MAX_REPORT_ITEMS,
            event_cap: MAX_REPORT_ITEMS,
            carried_keys: 0,
            carried_events: 0,
            probe: 0,
            events_only: false,
            failing_event: 0,
            event_failures: 0,
        });
    }
}

/// The lowest accepted Group event among Peer Shards with a due row, or `None` when none has one.
pub(crate) fn oldest_accepted_event(ctx: &ReducerContext) -> Option<u64> {
    ctx.db
        .game_peer_report_due()
        .iter()
        .map(|due| due.accepted_event)
        .min()
}

/// Drops what `peer` was to receive; its in-flight report settles with no effect.
pub(crate) fn forget(ctx: &ReducerContext, peer: Identity) {
    let keys = ctx.db.game_peer_report_key();
    for key in keys.by_age().filter(peer).collect::<Vec<_>>() {
        keys.id().delete(key.id);
    }
    ctx.db.game_peer_report_due().peer().delete(peer);
    realm_report::forget_replay(ctx, peer);
    fact_report::forget(ctx, peer);
}

// A scheduled row whose reducer leaves it unchanged is deleted, so every path rewrites or deletes it.
#[reducer]
pub fn send_peer_report(ctx: &ReducerContext, due: PeerReportDue) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let dues = ctx.db.game_peer_report_due();
    let Some(due) = dues.id().find(due.id) else {
        return;
    };
    if due.report != 0 {
        if ctx.db.game_peer_report().id().find(due.report).is_none() {
            // The host deletes the outbox row without effect when `peer_report_answered` fails.
            spacetimedb::log::error!(
                "Peer Report {} to {} lost its result; it counts as Undelivered",
                due.report,
                due.peer
            );
            answered(
                ctx,
                due.peer,
                due.report,
                Outcome::Undelivered("its result was lost".into()),
            );
            return;
        }
        spacetimedb::log::warn!(
            "Peer Report {} to {} has no result after ten minutes; the host still resends it",
            due.report,
            due.peer
        );
        dues.id().update(PeerReportDue {
            scheduled_at: at(ctx, STALLED_MICROS),
            ..due
        });
        return;
    }
    if !is_peer(ctx, due.peer) {
        forget(ctx, due.peer);
        return;
    }
    send(ctx, due);
}

/// The keys the next report to `due.peer` may carry: the oldest keys that are not held, up to the
/// key cap, stopping before a key that failed alone unless that key is the oldest, which then goes
/// alone.
fn select(ctx: &ReducerContext, due: &PeerReportDue) -> Vec<(PeerReportKey, ReportKey)> {
    let keys = ctx.db.game_peer_report_key();
    let now = now(ctx);
    let (mut selected, mut unknown) = (Vec::new(), Vec::new());
    for key in keys.by_age().filter(due.peer) {
        if selected.len() >= due.key_cap as usize {
            break;
        }
        if key.held_until > now {
            continue;
        }
        let Some(value) = ReportKey::of(key.kind, key.subject) else {
            spacetimedb::log::error!(
                "Peer Report key kind {} for {} is unknown here; it is dropped",
                key.kind,
                due.peer
            );
            unknown.push(key.id);
            continue;
        };
        let suspect = key.failures > 0 || key.holds > 0;
        if suspect && !selected.is_empty() {
            break;
        }
        selected.push((key, value));
        if suspect {
            break;
        }
    }
    for id in unknown {
        keys.id().delete(id);
    }
    selected
}

/// When the next held key of `peer` may be tried again.
fn next_release(ctx: &ReducerContext, peer: Identity) -> Option<i64> {
    let now = now(ctx);
    (ctx.db.game_peer_report_key().by_age().filter(peer))
        .map(|key| key.held_until)
        .filter(|until| *until > now)
        .min()
}

pub(super) fn send(ctx: &ReducerContext, mut due: PeerReportDue) {
    let dues = ctx.db.game_peer_report_due();
    let keys = ctx.db.game_peer_report_key();
    let built = loop {
        let events_pending = realm_report::has_event_after(ctx, due.accepted_event);
        due.events_only &= events_pending;
        if due.probe != 0 && !events_pending {
            // The probe has no events left to blame instead of its key.
            if let Some(key) = keys.id().find(due.probe) {
                failed_alone(ctx, key);
            }
            due.probe = 0;
        }
        let pending = if due.probe != 0 || due.events_only {
            Vec::new()
        } else {
            select(ctx, &due)
        };
        let values: Vec<_> = pending.iter().map(|(_, value)| *value).collect();
        match build(
            ctx,
            due.peer,
            &values,
            due.accepted_event,
            due.event_cap as usize,
        ) {
            Built::Nothing => {
                match next_release(ctx, due.peer) {
                    Some(release) => {
                        let wait = release - now(ctx);
                        dues.id().update(PeerReportDue {
                            scheduled_at: at(ctx, wait),
                            events_only: false,
                            ..due
                        });
                    }
                    None => {
                        dues.id().delete(due.id);
                    }
                }
                return;
            }
            Built::Report(built) => break (pending, built),
            Built::Oversized(Skipped::Key) => {
                let (key, value) = (pending.into_iter().next())
                    .expect("only a report of one key is oversized by its key");
                spacetimedb::log::error!(
                    "Peer Report key {value:?} for {} alone exceeds the report size; it is held",
                    due.peer
                );
                hold(ctx, key);
            }
            Built::Oversized(Skipped::Event(id)) => {
                spacetimedb::log::error!(
                    "Group event {id} for {} alone exceeds the report size; it is dropped",
                    due.peer
                );
                due.accepted_event = id;
            }
        }
    };
    let (pending, built) = built;
    let row = PeerReport {
        id: 0,
        database: remote::Identity(due.peer),
        kind: built.kind as u16,
        payload: built.payload,
    };
    // The builder caps a report below the ceiling, so this refusal is a backstop that never fires.
    let report = match crate::peer::queue(ctx.db.game_peer_report(), row) {
        Ok(report) => report,
        Err(too_large) => {
            spacetimedb::log::error!("Peer Report for {} not queued: {too_large}", due.peer);
            dues.id().update(PeerReportDue {
                scheduled_at: at(ctx, STALLED_MICROS),
                ..due
            });
            return;
        }
    };
    for (key, _) in pending.into_iter().take(built.keys) {
        keys.id().update(PeerReportKey {
            report: report.id,
            ..key
        });
    }
    dues.id().update(PeerReportDue {
        scheduled_at: at(ctx, STALLED_MICROS),
        report: report.id,
        report_event: built.last_event.max(due.accepted_event),
        carried_keys: built.keys as u32,
        carried_events: built.events as u32,
        ..due
    });
}

/// Holds `key` for twice as long as its previous hold, from ten seconds up to ten minutes.
fn hold(ctx: &ReducerContext, key: PeerReportKey) {
    let holds = key.holds.saturating_add(1);
    let wait = (FIRST_HOLD_MICROS << (holds - 1).min(6)).min(LAST_HOLD_MICROS);
    spacetimedb::log::error!(
        "Peer Report key kind {} subject {} for {} failed alone; it waits {} s before it is sent \
         again",
        key.kind,
        key.subject,
        key.peer,
        wait / 1_000_000
    );
    ctx.db.game_peer_report_key().id().update(PeerReportKey {
        report: 0,
        failures: 0,
        holds,
        held_until: now(ctx) + wait,
        ..key
    });
}

/// Counts a failure of a report that `key` alone is to blame for. A key fails alone three times
/// before its first hold, and once before each later one.
fn failed_alone(ctx: &ReducerContext, key: PeerReportKey) {
    let failures = key.failures + 1;
    if failures >= FAILURES_BEFORE_HOLD || key.holds > 0 {
        hold(ctx, key);
    } else {
        ctx.db.game_peer_report_key().id().update(PeerReportKey {
            report: 0,
            failures,
            ..key
        });
    }
}

fn covered(ctx: &ReducerContext, peer: Identity, report: u64) -> Vec<PeerReportKey> {
    ctx.db
        .game_peer_report_key()
        .by_report()
        .filter(report)
        .filter(|key| key.peer == peer)
        .collect()
}

/// Whether the peer ran the report and failed on what it carried, rather than refusing the lane.
fn blames_report(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Refused(reason) => reason != NOT_A_PEER,
        Outcome::Undelivered(error) => error == PANIC || error == BUDGET,
        Outcome::Accepted | Outcome::Abandoned(_) => false,
    }
}

// Never fails: a failed `on_result` loses the result; `send_peer_report` then finds the outbox row
// gone and counts the report as Undelivered.
pub(super) fn answered(ctx: &ReducerContext, peer: Identity, report: u64, outcome: Outcome) {
    let keys = ctx.db.game_peer_report_key();
    let dues = ctx.db.game_peer_report_due();
    let covered = covered(ctx, peer, report);
    let Some(mut due) = dues.peer().find(peer).filter(|due| due.report == report) else {
        if !covered.is_empty() && is_peer(ctx, peer) {
            expect(ctx, peer);
        }
        for key in covered {
            keys.id().update(PeerReportKey { report: 0, ..key });
        }
        return;
    };
    let blamed = blames_report(&outcome);
    let reason = match outcome {
        Outcome::Accepted => {
            for key in covered {
                keys.id().delete(key.id);
                if let Some(value) = ReportKey::of(key.kind, key.subject) {
                    fact_report::delivered(ctx, value);
                }
            }
            let probed = due.probe != 0 && due.carried_keys == 0;
            if probed {
                if let Some(key) = keys.id().find(due.probe) {
                    failed_alone(ctx, key);
                }
            } else {
                due.key_cap = due.key_cap.saturating_mul(2).min(MAX_REPORT_ITEMS);
            }
            let due = PeerReportDue {
                scheduled_at: at(ctx, 0),
                report: 0,
                attempt: 0,
                accepted_event: due.report_event,
                event_cap: due.event_cap.saturating_mul(2).min(MAX_REPORT_ITEMS),
                carried_keys: 0,
                carried_events: 0,
                probe: 0,
                events_only: false,
                failing_event: 0,
                event_failures: 0,
                ..due
            };
            let now = now(ctx);
            if keys.by_age().filter(peer).any(|key| key.held_until <= now)
                || realm_report::has_event_after(ctx, due.accepted_event)
            {
                dues.id().update(due);
            } else if let Some(release) = next_release(ctx, peer) {
                dues.id().update(PeerReportDue {
                    scheduled_at: at(ctx, release - now),
                    ..due
                });
            } else {
                dues.id().delete(due.id);
            }
            realm_report::forget_accepted_events(ctx);
            return;
        }
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
        Outcome::Abandoned(_) => "abandoned".into(),
    };
    spacetimedb::log::warn!("Peer Report {report} to {peer} waits: {reason}");
    if due.carried_keys > 0 {
        due.key_cap = (due.carried_keys / 2).max(1);
        if let [key] = covered.as_slice() {
            match blame(blamed, due.carried_keys, due.carried_events) {
                Blame::Key => failed_alone(ctx, key.clone()),
                Blame::Probe => due.probe = key.id,
                Blame::Nothing => {}
            }
        }
    } else {
        due.event_cap = (due.carried_events / 2).max(1);
        due.events_only = true;
        due.probe = 0;
        if blamed
            && due.carried_events == 1
            && lone_event_failed(
                &mut due.failing_event,
                &mut due.event_failures,
                due.report_event,
            )
        {
            realm_report::log_dropped_event(ctx, peer, due.report_event);
            due.accepted_event = due.report_event;
        }
    }
    for key in covered {
        if keys
            .id()
            .find(key.id)
            .is_some_and(|stored| stored.report == report)
        {
            keys.id().update(PeerReportKey { report: 0, ..key });
        }
    }
    // A blamed failure shows that the peer runs reports, so it resends after 1 s; others back off.
    let attempt = if blamed {
        due.attempt
    } else {
        due.attempt.saturating_add(1)
    };
    dues.id().update(PeerReportDue {
        scheduled_at: at(ctx, resend_wait(attempt.max(1))),
        report: 0,
        attempt,
        carried_keys: 0,
        carried_events: 0,
        ..due
    });
}

/// The wait before the next report after `attempt` failed sends: none before the first, then 1 s
/// doubling to 30 s.
fn resend_wait(attempt: u32) -> i64 {
    match attempt {
        0 => 0,
        attempt => (FIRST_RESEND_MICROS << (attempt - 1).min(5)).min(LAST_RESEND_MICROS),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Blame {
    Nothing,
    /// The report's one key failed alone.
    Key,
    /// The pending events go alone next; the key is blamed if they are accepted.
    Probe,
}

/// Whom a blamed failure of a report blames, given what it carried. Only a report that carried one
/// key blames a key: a key marked again during the flight leaves the covered keys, so one covered
/// key of a larger report may be innocent.
fn blame(blamed: bool, carried_keys: u32, carried_events: u32) -> Blame {
    match (blamed, carried_keys, carried_events) {
        (true, 1, 0) => Blame::Key,
        (true, 1, _) => Blame::Probe,
        _ => Blame::Nothing,
    }
}

/// Counts a blamed failure of a report that carried `event` alone; true when it is to be dropped.
/// The count restarts when the lone event differs from the last one, which may have expired.
fn lone_event_failed(failing_event: &mut u64, failures: &mut u32, event: u64) -> bool {
    if *failing_event != event {
        (*failing_event, *failures) = (event, 0);
    }
    *failures += 1;
    if *failures < FAILURES_BEFORE_HOLD {
        return false;
    }
    (*failing_event, *failures) = (0, 0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_report_of_several_keys_blames_none_of_them() {
        assert_eq!(blame(true, 2, 0), Blame::Nothing);
    }

    #[test]
    fn a_failed_report_of_one_key_blames_it_or_probes_its_events() {
        assert_eq!(blame(true, 1, 0), Blame::Key);
        assert_eq!(blame(true, 1, 3), Blame::Probe);
        assert_eq!(blame(false, 1, 0), Blame::Nothing);
    }

    #[test]
    fn an_event_that_expired_after_two_failures_leaves_no_count_for_the_next() {
        let (mut event, mut failures) = (0, 0);
        assert!(!lone_event_failed(&mut event, &mut failures, 7));
        assert!(!lone_event_failed(&mut event, &mut failures, 7));
        assert!(!lone_event_failed(&mut event, &mut failures, 9));
        assert!(!lone_event_failed(&mut event, &mut failures, 9));
        assert!(lone_event_failed(&mut event, &mut failures, 9));
    }

    #[test]
    fn a_resend_waits_nothing_first_then_one_second_doubling_to_thirty() {
        let waits: Vec<_> = (0..8).map(resend_wait).collect();
        assert_eq!(
            waits,
            [0, 1_000_000, 2_000_000, 4_000_000, 8_000_000, 16_000_000, 30_000_000, 30_000_000]
        );
    }
}
