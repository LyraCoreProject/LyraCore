use spacetimedb::{reducer, table, Identity, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::{game_peer_report, remote, CallKind, Outcome, PeerReport};
use crate::{native::realm_report, peer::is_peer};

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
            _ => return None,
        })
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
    /// How many keys the next report may carry: half the keys of a failed report, twice the cap
    /// after an accepted one.
    pub key_cap: u32,
    /// How many events the next report may carry, halved and doubled as `key_cap` is.
    pub event_cap: u32,
    pub carried_keys: u32,
    pub carried_events: u32,
    /// A key whose report of that key and the pending events failed. The next report carries only
    /// the events; the key is blamed when that report is accepted.
    pub probe: u64,
    /// Set when a report of events alone failed: reports carry only events until one is accepted.
    pub events_only: bool,
    /// Failed reports that carried only the oldest pending event.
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
                table.id().update(PeerReportKey { report: 0, ..key });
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

/// Schedules a report to `peer` unless one is due already. A new due row starts after every Group
/// event stored so far, which every earlier due row of `peer` accepted before it was deleted.
pub(crate) fn expect(ctx: &ReducerContext, peer: Identity) {
    let dues = ctx.db.game_peer_report_due();
    if dues.peer().find(peer).is_none() {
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
        match realm_report::build(ctx, &values, due.accepted_event, due.event_cap as usize) {
            realm_report::Built::Nothing => {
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
            realm_report::Built::Report(built) => break (pending, built),
            realm_report::Built::Oversized(realm_report::Skipped::Key) => {
                let (key, value) = (pending.into_iter().next())
                    .expect("only a report of one key is oversized by its key");
                spacetimedb::log::error!(
                    "Peer Report key {value:?} for {} alone exceeds the report size; it is held",
                    due.peer
                );
                hold(ctx, key);
            }
            realm_report::Built::Oversized(realm_report::Skipped::Event(id)) => {
                spacetimedb::log::error!(
                    "Group event {id} for {} alone exceeds the report size; it is dropped",
                    due.peer
                );
                due.accepted_event = id;
            }
        }
    };
    let (pending, built) = built;
    let report = ctx.db.game_peer_report().insert(PeerReport {
        id: 0,
        database: remote::Identity(due.peer),
        kind: CallKind::RealmReport as u16,
        payload: built.payload,
    });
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
        Outcome::Accepted | Outcome::Abandoned => false,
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
        Outcome::Abandoned => "abandoned".into(),
    };
    spacetimedb::log::warn!("Peer Report {report} to {peer} waits: {reason}");
    if due.carried_keys > 0 {
        due.key_cap = (due.carried_keys / 2).max(1);
        if let [key] = covered.as_slice() {
            if blamed && due.carried_events == 0 {
                failed_alone(ctx, key.clone());
            } else if blamed {
                due.probe = key.id;
            }
        }
    } else {
        due.event_cap = (due.carried_events / 2).max(1);
        due.events_only = true;
        due.probe = 0;
        if blamed && due.carried_events == 1 {
            due.event_failures += 1;
            if due.event_failures >= FAILURES_BEFORE_HOLD {
                realm_report::log_dropped_event(ctx, peer, due.report_event);
                due.accepted_event = due.report_event;
                due.event_failures = 0;
            }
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
    let wait = (FIRST_RESEND_MICROS << due.attempt.min(5)).min(LAST_RESEND_MICROS);
    dues.id().update(PeerReportDue {
        scheduled_at: at(ctx, wait),
        report: 0,
        attempt: due.attempt.saturating_add(1),
        carried_keys: 0,
        carried_events: 0,
        ..due
    });
}
