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

/// A changed key that `peer` has not accepted yet. A report is built from keys in index order, so
/// a guild goes no later than its memberships.
#[table(
    accessor = game_peer_report_key,
    index(accessor = by_peer, btree(columns = [peer, kind, subject]))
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
}

crate::outside_table_catalog!(game_peer_report_key, game_peer_report_due);
crate::virtual_clock_exempt!(game_peer_report_due);

const FIRST_RESEND_MICROS: i64 = 1_000_000;
const LAST_RESEND_MICROS: i64 = 30_000_000;
// The host resends an undelivered message without telling the Module, so only a log shows a stall.
const STALLED_MICROS: i64 = 600_000_000;

fn at(ctx: &ReducerContext, micros: i64) -> ScheduleAt {
    (ctx.timestamp + TimeDuration::from_micros(micros)).into()
}

/// Marks `keys` changed for `peer`, whose next report carries their values as they stand then.
pub(crate) fn mark(ctx: &ReducerContext, peer: Identity, keys: &[ReportKey]) {
    let table = ctx.db.game_peer_report_key();
    for (kind, subject) in keys.iter().map(|key| key.stored()) {
        match table.by_peer().filter((peer, kind, subject)).next() {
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
    for key in keys.by_peer().filter(peer).collect::<Vec<_>>() {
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

pub(super) fn send(ctx: &ReducerContext, due: PeerReportDue) {
    let keys = ctx.db.game_peer_report_key();
    let mut pending = Vec::new();
    for key in keys.by_peer().filter(due.peer) {
        match ReportKey::of(key.kind, key.subject) {
            Some(value) => pending.push((key, value)),
            None => {
                spacetimedb::log::error!(
                    "Peer Report key kind {} for {} is unknown here; it is dropped",
                    key.kind,
                    due.peer
                );
                keys.id().delete(key.id);
            }
        }
    }
    let values: Vec<_> = pending.iter().map(|(_, value)| *value).collect();
    let dues = ctx.db.game_peer_report_due();
    let built = match realm_report::build(ctx, &values, due.accepted_event) {
        realm_report::Built::Nothing => {
            dues.id().delete(due.id);
            return;
        }
        realm_report::Built::Report(built) => built,
        realm_report::Built::Oversized(skipped) => {
            let due = match skipped {
                realm_report::Skipped::Key => {
                    spacetimedb::log::error!(
                        "Peer Report key {:?} for {} alone exceeds the report size; it is dropped",
                        values[0],
                        due.peer
                    );
                    keys.id().delete(pending[0].0.id);
                    due
                }
                realm_report::Skipped::Event(id) => {
                    spacetimedb::log::error!(
                        "Group event {id} for {} alone exceeds the report size; it is dropped",
                        due.peer
                    );
                    PeerReportDue {
                        accepted_event: id,
                        ..due
                    }
                }
            };
            dues.id().update(PeerReportDue {
                scheduled_at: at(ctx, 0),
                ..due
            });
            return;
        }
    };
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
        ..due
    });
}

fn covered(ctx: &ReducerContext, peer: Identity, report: u64) -> Vec<PeerReportKey> {
    ctx.db
        .game_peer_report_key()
        .by_peer()
        .filter(peer)
        .filter(|key| key.report == report)
        .collect()
}

// Never fails: a failed `on_result` loses the result, and the due row would wait forever.
pub(super) fn answered(ctx: &ReducerContext, peer: Identity, report: u64, outcome: Outcome) {
    let keys = ctx.db.game_peer_report_key();
    let dues = ctx.db.game_peer_report_due();
    let Some(due) = dues.peer().find(peer).filter(|due| due.report == report) else {
        let stale = covered(ctx, peer, report);
        if !stale.is_empty() && is_peer(ctx, peer) {
            expect(ctx, peer);
        }
        for key in stale {
            keys.id().update(PeerReportKey { report: 0, ..key });
        }
        return;
    };
    let reason = match outcome {
        Outcome::Accepted => {
            for key in covered(ctx, peer, report) {
                keys.id().delete(key.id);
            }
            let due = PeerReportDue {
                scheduled_at: at(ctx, 0),
                report: 0,
                attempt: 0,
                accepted_event: due.report_event,
                ..due
            };
            if keys.by_peer().filter(peer).next().is_some()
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
    for key in covered(ctx, peer, report) {
        keys.id().update(PeerReportKey { report: 0, ..key });
    }
    let wait = (FIRST_RESEND_MICROS << due.attempt.min(5)).min(LAST_RESEND_MICROS);
    dues.id().update(PeerReportDue {
        scheduled_at: at(ctx, wait),
        report: 0,
        attempt: due.attempt.saturating_add(1),
        ..due
    });
}
