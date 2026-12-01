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
pub struct PeerReportKey {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub peer: Identity,
    pub kind: u8,
    pub subject: u64,
    /// The Peer Report in flight that carries this key, or 0 while none does.
    pub report: u64,
    /// Failed reports that carried this key alone and that the peer blamed on the report. At
    /// `SKIP_AFTER` the key is skipped: it stays for the Operator to see and sends again once it
    /// changes again.
    pub failures: u32,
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
    /// How many keys and how many events the next report may carry. A failure halves what the
    /// failed report carried, and an accepted report doubles it, so one bad key ends up alone.
    pub cap: u32,
    /// How many keys and events together the report in flight carries.
    pub carried: u32,
}

crate::outside_table_catalog!(game_peer_report_key, game_peer_report_due);
crate::virtual_clock_exempt!(game_peer_report_due);

const MAX_REPORT_ITEMS: u32 = 256;
const SKIP_AFTER: u32 = 3;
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

fn skipped(key: &PeerReportKey) -> bool {
    key.failures >= SKIP_AFTER
}

/// Marks `keys` changed for `peer`, whose next report carries their values as they stand then. A
/// pending key keeps its place; a skipped key goes to the back with one failure left.
pub(crate) fn mark(ctx: &ReducerContext, peer: Identity, keys: &[ReportKey]) {
    let table = ctx.db.game_peer_report_key();
    for (kind, subject) in keys.iter().map(|key| key.stored()) {
        let existing = table.by_peer().filter((peer, kind, subject)).next();
        let failures = match existing {
            Some(key) if skipped(&key) => {
                table.id().delete(key.id);
                SKIP_AFTER - 1
            }
            Some(key) if key.report == 0 => continue,
            Some(key) => {
                table.id().update(PeerReportKey { report: 0, ..key });
                continue;
            }
            None => 0,
        };
        table.insert(PeerReportKey {
            id: 0,
            peer,
            kind,
            subject,
            report: 0,
            failures,
        });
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
            cap: MAX_REPORT_ITEMS,
            carried: 0,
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

/// The keys the next report to `due.peer` may carry: the oldest keys that never failed alone, up to
/// the cap, or else the oldest key that did, alone.
fn select(ctx: &ReducerContext, due: &PeerReportDue) -> Vec<(PeerReportKey, ReportKey)> {
    let keys = ctx.db.game_peer_report_key();
    let (mut selected, mut suspect, mut unknown) = (Vec::new(), None, Vec::new());
    for key in keys.by_age().filter(due.peer) {
        if selected.len() >= due.cap as usize {
            break;
        }
        if skipped(&key) {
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
        if key.failures == 0 {
            selected.push((key, value));
        } else if suspect.is_none() {
            suspect = Some((key, value));
        }
    }
    for id in unknown {
        keys.id().delete(id);
    }
    if selected.is_empty() {
        selected.extend(suspect);
    }
    selected
}

pub(super) fn send(ctx: &ReducerContext, mut due: PeerReportDue) {
    let dues = ctx.db.game_peer_report_due();
    let keys = ctx.db.game_peer_report_key();
    let built = loop {
        let pending = select(ctx, &due);
        let values: Vec<_> = pending.iter().map(|(_, value)| *value).collect();
        match realm_report::build(ctx, &values, due.accepted_event, due.cap as usize) {
            realm_report::Built::Nothing => {
                dues.id().delete(due.id);
                return;
            }
            realm_report::Built::Report(built) => break (pending, built),
            realm_report::Built::Oversized(realm_report::Skipped::Key) => {
                let (key, value) = (pending.into_iter().next())
                    .expect("only a report of one key is oversized by its key");
                spacetimedb::log::error!(
                    "Peer Report key {value:?} for {} alone exceeds the report size; it is \
                     skipped until it changes again",
                    due.peer
                );
                keys.id().update(PeerReportKey {
                    failures: SKIP_AFTER,
                    ..key
                });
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
        carried: (built.keys + built.events) as u32,
        ..due
    });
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
    let Some(due) = dues.peer().find(peer).filter(|due| due.report == report) else {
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
            let due = PeerReportDue {
                scheduled_at: at(ctx, 0),
                report: 0,
                attempt: 0,
                accepted_event: due.report_event,
                cap: due.cap.saturating_mul(2).min(MAX_REPORT_ITEMS),
                carried: 0,
                ..due
            };
            if keys.by_age().filter(peer).any(|key| !skipped(&key))
                || realm_report::has_event_after(ctx, due.accepted_event)
            {
                dues.id().update(due);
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
    let alone = covered.len() == 1 && due.carried == 1;
    for key in covered {
        let failures = key.failures + u32::from(blamed && alone);
        if failures >= SKIP_AFTER {
            spacetimedb::log::error!(
                "Peer Report key kind {} subject {} for {peer} failed alone {failures} times; it \
                 is skipped until it changes again",
                key.kind,
                key.subject
            );
        }
        keys.id().update(PeerReportKey {
            report: 0,
            failures,
            ..key
        });
    }
    let wait = (FIRST_RESEND_MICROS << due.attempt.min(5)).min(LAST_RESEND_MICROS);
    dues.id().update(PeerReportDue {
        scheduled_at: at(ctx, wait),
        report: 0,
        attempt: due.attempt.saturating_add(1),
        cap: (due.carried / 2).max(1),
        carried: 0,
        ..due
    });
}
