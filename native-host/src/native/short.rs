//! A call that saves no row ends without the commit of a transaction.
//!
//! The transaction is open from the start, so that no other writer changes a saved row during the call. Whether the
//! call saved something is known at its end. If it did, the same transaction goes through the full commit.

use super::{Instance, subscription::LiveDelta, tx::Prepared};
use crate::host::host_controller::ReducerCallResultWithTxOffset;
use crate::host::module_host::{CallReducerParams, ModuleInfo};
use crate::host::wasm_common::module_host_actor::{ExecutionError, ReducerOp};
use crate::host::{ReducerCallResult, ReducerOutcome};
use crate::subscription::module_subscription_manager::from_tx_offset;
use crate::worker_metrics::WORKER_METRICS;
use bytes::Bytes;
use spacetimedb_client_api_messages::energy::FunctionBudget;
use spacetimedb_datastore::db_metrics::DB_METRICS;
use spacetimedb_datastore::execution_context::Workload;
use spacetimedb_datastore::locking_tx_datastore::MutTxId;
use spacetimedb_datastore::locking_tx_datastore::datastore::{TableReport, TxMetrics};
use spacetimedb_datastore::traits::IsolationLevel;
use spacetimedb_lib::ConnectionId;
use spacetimedb_lib::metrics::ExecutionMetrics;
use spacetimedb_primitives::ReducerId;
use spacetimedb_schema::reducer_name::ReducerName;
use std::time::{Duration, Instant};

/// SHORT=0 turns the short path off, so that one build measures both.
pub(super) fn on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("SHORT").as_deref() != Ok("0"));
    *ON
}

pub(crate) fn short_path(params: &CallReducerParams) -> bool {
    on() && params.client.is_none()
}

/// Calls whose metrics wait for a report.
const TOGETHER: usize = 64;

/// The metrics of short calls of one reducer. The totals are the same as with one report for each call.
#[derive(Default)]
pub(crate) struct Unreported {
    reducer: Option<(ReducerId, ReducerName)>,
    /// Elapsed time and lock wait.
    calls: Vec<[Duration; 2]>,
    /// The time in the rules, in whole microseconds for each call.
    micros: u64,
    work: ExecutionMetrics,
    tables: Vec<TableReport>,
}

/// A call that needs the full commit: its transaction, its result, its time and the live rows, if it came that far.
pub(crate) type Late = (
    MutTxId,
    Result<Option<Bytes>, ExecutionError>,
    Duration,
    Option<anyhow::Result<Prepared>>,
);

impl Instance {
    pub(crate) fn call_unsaved(
        &mut self,
        op: ReducerOp<'_>,
        lifecycle: bool,
        info: &ModuleInfo,
    ) -> Result<ReducerCallResultWithTxOffset, Late> {
        let (id, name) = (op.id, op.name);
        let caller = Some(*op.caller_connection_id).filter(|id| *id != ConnectionId::ZERO);
        let tx = self
            .env
            .relational_db()
            .begin_mut_tx_untraced(IsolationLevel::Serializable, Workload::Internal);
        let start = Instant::now();
        let mut slot = self.env.tx.clone();
        slot.clear_timers();
        let (tx, result) = slot.set(tx, || self.run(op));
        let duration = start.elapsed();
        if lifecycle || !matches!(result, Ok(None)) || !tx.saves_nothing() {
            self.report_unsaved();
            return Err((tx, result, duration, None));
        }
        let prepared = match self.prepare() {
            Ok(prepared) if prepared.unread() => prepared,
            other => {
                self.report_unsaved();
                return Err((tx, result, duration, Some(other)));
            }
        };
        let offset = tx.last_tx_offset();
        info.subscriptions.finish_unsaved(caller, offset, || {
            let live = self.finish_unsaved(prepared);
            self.count_unsaved(id, name, &live);
            live
        });
        let since = tx.timer;
        let (work, waited) = tx.end_unsaved();
        let calls = &mut self.unreported;
        calls.calls.push([since.elapsed(), waited]);
        calls.micros += duration.as_micros() as u64;
        calls.work.merge(work);
        if calls.calls.len() >= TOGETHER {
            self.report_unsaved();
        }
        Ok(ReducerCallResultWithTxOffset {
            result: ReducerCallResult {
                outcome: ReducerOutcome::Committed,
                execution_budget_used: FunctionBudget::ZERO,
                execution_duration: duration,
            },
            tx_offset: from_tx_offset(offset),
        })
    }

    /// Adds the live rows of the call to its metrics.
    fn count_unsaved(&mut self, id: ReducerId, name: &ReducerName, live: &[LiveDelta]) {
        if self.unreported.reducer.as_ref().is_none_or(|(last, _)| *last != id) {
            self.report_unsaved();
            self.unreported.reducer = Some((id, name.clone()));
        }
        let Unreported { work, tables, .. } = &mut self.unreported;
        self.live_sizes.count(live, |table, bytes| {
            work.rows_inserted += table.inserted;
            work.rows_deleted += table.deleted;
            work.bytes_written += bytes;
            match tables.iter_mut().find(|t| t.table_id == table.table_id) {
                Some(sum) => {
                    (sum.row_count, sum.bytes) = (table.row_count, table.bytes);
                    sum.inserted += table.inserted;
                    sum.deleted += table.deleted;
                }
                None => tables.push(table),
            }
        });
    }

    fn report_unsaved(&mut self) {
        let calls = std::mem::take(&mut self.unreported);
        let Some((_, name)) = calls.reducer.clone() else { return };
        let db = self.env.relational_db();
        let identity = *self.env.database_identity();
        let whole = WORKER_METRICS.reducer_plus_query_duration.with_label_values(&identity, &name);
        for [elapsed, _] in &calls.calls {
            whole.observe(elapsed.as_secs_f64());
        }
        DB_METRICS
            .reducer_duration_usec
            .with_label_values(&identity, &name)
            .inc_by(calls.micros);
        let metrics = TxMetrics::of_unsaved(identity, calls.calls, calls.work, calls.tables);
        db.report_tx_metrics(Some(name), None, metrics, None);
    }
}
