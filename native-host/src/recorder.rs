//! One task adds the numbers of calls and transactions to the metrics once per second. Whoever reads the
//! metrics adds them first.
//!
//! Each metric lies in several places of the memory. So a call only writes its numbers into one list.

use crate::metrics::ExecutionCounters;
use crate::relational_db::RelationalDB;
use enum_map::EnumMap;
use parking_lot::Mutex;
use prometheus::{Histogram, IntCounter};
use spacetimedb_data_structures::map::{Equivalent, HashMap};
use spacetimedb_datastore::execution_context::WorkloadType;
use spacetimedb_datastore::locking_tx_datastore::datastore::{TxCounters, TxMetrics};
use spacetimedb_datastore::traits::TxData;
use spacetimedb_runtime::sync::mpsc;
use spacetimedb_schema::reducer_name::ReducerName;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(1);

/// With this many transactions and changed rows the task does not wait for the interval. The list keeps the
/// rows in memory, and one pass handles all of it.
const FULL: usize = 10_000;

static RECORDERS: Mutex<Vec<Weak<Recorder>>> = Mutex::new(Vec::new());

/// The place of a metric in the books of its database. A reload does not change it.
#[derive(Clone, Copy, Debug)]
pub struct Late(u32);

/// The name of a metric and its label besides the database.
#[derive(PartialEq, Eq, Hash)]
struct Name<L>(&'static str, L);

impl Equivalent<Name<Box<str>>> for Name<&str> {
    fn equivalent(&self, name: &Name<Box<str>>) -> bool {
        (self.0, self.1) == (name.0, &*name.1)
    }
}

pub enum LateMetric {
    Histogram(Histogram),
    Counter(IntCounter),
}

impl From<Histogram> for LateMetric {
    fn from(histogram: Histogram) -> Self {
        Self::Histogram(histogram)
    }
}

impl From<IntCounter> for LateMetric {
    fn from(counter: IntCounter) -> Self {
        Self::Counter(counter)
    }
}

struct Transaction {
    metrics: TxMetrics,
    reducer: Option<ReducerName>,
    /// The changed rows of a writer.
    data: Option<Arc<TxData>>,
}

/// What the calls wrote since the last pass.
#[derive(Default)]
struct Batch {
    values: Vec<(Late, f64)>,
    transactions: Vec<Transaction>,
    /// The transactions and their changed rows.
    size: usize,
}

#[derive(Default)]
struct Books {
    metrics: Vec<LateMetric>,
    counters: TxCounters,
    /// The work of each kind of transaction. It comes with the database.
    work: Option<Arc<EnumMap<WorkloadType, ExecutionCounters>>>,
    /// The list of the last pass. Its memory serves the next one.
    batch: Batch,
}

#[derive(Default)]
struct Recorder {
    batch: Mutex<Batch>,
    places: Mutex<HashMap<Name<Box<str>>, Late>>,
    books: Mutex<Books>,
}

impl Recorder {
    fn record(&self) {
        let books = &mut *self.books.lock();
        std::mem::swap(&mut *self.batch.lock(), &mut books.batch);
        for (late, value) in books.batch.values.drain(..) {
            match &books.metrics[late.0 as usize] {
                LateMetric::Histogram(histogram) => histogram.observe(value),
                LateMetric::Counter(counter) => counter.inc_by(value as u64),
            }
        }
        books.batch.size = 0;
        for Transaction {
            metrics,
            reducer,
            data,
        } in books.batch.transactions.drain(..)
        {
            let work = books.work.as_ref().expect("a transaction has a database");
            let counters = &mut books.counters;
            metrics.report(
                data.as_deref(),
                reducer.as_ref(),
                |kind| &work[kind],
                counters,
            );
        }
    }
}

impl Drop for Recorder {
    /// The last numbers of a Shard that stops.
    fn drop(&mut self) {
        self.record();
    }
}

#[derive(Clone)]
pub struct MetricsRecorderQueue {
    recorder: Arc<Recorder>,
    wake: mpsc::Sender<()>,
    full: mpsc::Sender<()>,
}

impl MetricsRecorderQueue {
    fn add(&self, add: impl FnOnce(&mut Batch)) {
        let mut batch = self.recorder.batch.lock();
        let first = batch.values.is_empty() && batch.transactions.is_empty();
        let small = batch.size < FULL;
        add(&mut batch);
        let full = small && batch.size >= FULL;
        drop(batch);
        // An error means that a wake is on its way, or that the last numbers count at the stop.
        if first {
            let _ = self.wake.try_send(());
        }
        if full {
            let _ = self.full.try_send(());
        }
    }

    pub(crate) fn count_work_in(&self, work: Arc<EnumMap<WorkloadType, ExecutionCounters>>) {
        self.recorder.books.lock().work = Some(work);
    }

    /// A reducer and its subscriptions come together, as `writer` and `reader`.
    pub(crate) fn send_metrics(
        &self,
        reducer: Option<ReducerName>,
        writer: Option<TxMetrics>,
        reader: Option<TxMetrics>,
        data: Option<Arc<TxData>>,
    ) {
        let rows = data.iter().flat_map(|data| data.iter_table_entries());
        let rows: usize = rows
            .map(|(_, table)| table.inserts.len() + table.deletes.len())
            .sum();
        self.add(|batch| {
            batch.size += rows + 1;
            for (metrics, data) in [(writer, data), (reader, None)] {
                if let Some(metrics) = metrics {
                    batch.transactions.push(Transaction {
                        metrics,
                        reducer: reducer.clone(),
                        data,
                    });
                }
            }
        });
    }

    fn place<M: Into<LateMetric>>(
        &self,
        name: &'static str,
        label: &str,
        metric: impl FnOnce() -> M,
    ) -> Late {
        let mut places = self.recorder.places.lock();
        if let Some(late) = places.get(&Name(name, label)) {
            return *late;
        }
        let metrics = &mut self.recorder.books.lock().metrics;
        let late = Late(metrics.len() as u32);
        metrics.push(metric().into());
        places.insert(Name(name, label.into()), late);
        late
    }
}

/// Without a recorder nobody counts, as for the metrics of transactions.
impl RelationalDB {
    /// `name` and `label` stand for one metric. `metric` makes it at the first use.
    pub fn late<M: Into<LateMetric>>(
        &self,
        name: &'static str,
        label: &str,
        metric: impl FnOnce() -> M,
    ) -> Late {
        self.metrics_recorder_queue
            .as_ref()
            .map_or(Late(0), |queue| queue.place(name, label, metric))
    }

    pub fn count_late(&self, late: Late, value: f64) {
        if let Some(queue) = &self.metrics_recorder_queue {
            queue.add(|batch| batch.values.push((late, value)));
        }
    }

    pub fn late_timer(&self, late: Late, start: Instant) -> LateTimer<'_> {
        LateTimer {
            db: self,
            late,
            start,
        }
    }
}

/// Counts the seconds from `start` to its drop.
pub struct LateTimer<'a> {
    db: &'a RelationalDB,
    late: Late,
    start: Instant,
}

impl Drop for LateTimer<'_> {
    fn drop(&mut self) {
        self.db
            .count_late(self.late, self.start.elapsed().as_secs_f64());
    }
}

/// Adds the numbers of every open database, for a reader of the metrics.
pub fn record_now() {
    let recorders: Vec<_> = RECORDERS.lock().iter().filter_map(Weak::upgrade).collect();
    for recorder in recorders {
        recorder.record();
    }
}

pub fn spawn_tx_metrics_recorder(
    handle: &spacetimedb_runtime::Handle,
) -> (MetricsRecorderQueue, spacetimedb_runtime::AbortHandle) {
    let recorder = Arc::<Recorder>::default();
    {
        let mut recorders = RECORDERS.lock();
        recorders.retain(|recorder| recorder.strong_count() > 0);
        recorders.push(Arc::downgrade(&recorder));
    }
    // One wake says that the list is no longer empty.
    let (wake, mut woken) = mpsc::channel(1);
    let (full, mut filled) = mpsc::channel(1);
    let task = handle.spawn({
        let (recorder, handle) = (recorder.clone(), handle.clone());
        async move {
            while let Some(()) = woken.recv().await {
                recorder.record();
                let _ = handle.timeout(INTERVAL, filled.recv()).await;
            }
        }
    });
    let queue = MetricsRecorderQueue {
        recorder,
        wake,
        full,
    };
    (queue, task.abort_handle())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::DBError;
    use crate::relational_db::tests_utils::{insert, with_auto_commit, TestDB};
    use spacetimedb_datastore::db_metrics::DB_METRICS;
    use spacetimedb_sats::{product, AlgebraicType};

    /// `record_now` reaches the recorders of all tests, so a test that waits for a pass runs alone.
    static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn histogram() -> Histogram {
        Histogram::with_opts(prometheus::HistogramOpts::new("calls", "calls")).unwrap()
    }

    fn start() -> (MetricsRecorderQueue, spacetimedb_runtime::AbortHandle) {
        spawn_tx_metrics_recorder(&spacetimedb_runtime::Handle::tokio_current())
    }

    #[tokio::test(start_paused = true)]
    async fn the_recorder_wakes_after_a_quiet_time_and_ends_with_its_senders() {
        let recorders = || {
            tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks()
        };
        let calls = histogram();
        let (queue, _) = start();
        let late = queue.place("calls", "", || calls.clone());
        for pass in 1..3 {
            queue.add(|batch| batch.values.push((late, 0.5)));
            tokio::time::sleep(INTERVAL * 3).await;
            assert_eq!(calls.get_sample_count(), pass);
        }
        assert_eq!(recorders(), 1);
        drop(queue);
        tokio::time::sleep(INTERVAL).await;
        assert_eq!(recorders(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_loses_no_number_and_counts_none_twice() {
        for aborted in [false, true] {
            let _alone = ALONE.lock().await;
            let (calls, micros) = (histogram(), IntCounter::new("micros", "micros").unwrap());
            let (queue, task) = start();
            let calls_late = queue.place("calls", "", || calls.clone());
            let micros_late = queue.place("micros", "", || micros.clone());
            for call in 0..250 {
                queue.add(|batch| batch.values.push((calls_late, 0.5)));
                queue.add(|batch| batch.values.push((micros_late, 3.0)));
                if call == 100 {
                    tokio::time::sleep(INTERVAL / 2).await;
                }
            }
            if aborted {
                task.abort();
            }
            drop(queue);
            tokio::time::sleep(INTERVAL * 2).await;
            assert_eq!((calls.get_sample_count(), micros.get()), (250, 750));
            assert_eq!(calls.get_sample_sum(), 125.0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_metric_keeps_its_place_when_a_reload_asks_for_it_again() {
        let (first, second) = (histogram(), histogram());
        let (queue, _) = start();
        let old = queue.place("wait", "a", || first.clone());
        let other = queue.place("wait", "b", || second.clone());
        let new = queue.place("wait", "a", || -> Histogram { unreachable!() });
        for late in [old, other, new] {
            queue.add(|batch| batch.values.push((late, 1.0)));
        }
        drop(queue);
        tokio::time::sleep(INTERVAL * 2).await;
        assert_eq!(
            (first.get_sample_count(), second.get_sample_count()),
            (2, 1)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_database_adds_its_numbers_once_per_second() {
        let _alone = ALONE.lock().await;
        let calls = histogram();
        let (queue, _) = start();
        let late = queue.place("calls", "", || calls.clone());
        let (mut passes, mut seen) = (0, 0);
        for _ in 0..250 {
            queue.add(|batch| batch.values.push((late, 0.5)));
            tokio::time::sleep(INTERVAL / 100).await;
            let counted = calls.get_sample_count();
            passes += u32::from(counted != seen);
            seen = counted;
        }
        assert_eq!(passes, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_transaction_does_not_wait_for_the_interval() -> Result<(), DBError> {
        let _alone = ALONE.lock().await;
        let (queue, _) = start();
        let history = spacetimedb_durability::EmptyHistory::new();
        let db = TestDB::open_db(history, None, Some(queue), 0)?;
        let name = "large_transaction";
        let table = db.create_table_for_test(name, &[("id", AlgebraicType::U64)], &[])?;
        let inserted = DB_METRICS.rdb_num_rows_inserted.with_label_values(
            &WorkloadType::Internal,
            &db.database_identity(),
            "",
            &table.0,
            name,
        );
        tokio::time::sleep(INTERVAL / 2).await;
        let all = FULL as u64;
        for (rows, counted) in [(0..1, 0), (1..all, all)] {
            with_auto_commit(&db, |tx| {
                rows.map(|id| product![id])
                    .try_for_each(|row| insert(&db, tx, table, &row).map(drop))
            })?;
            tokio::time::sleep(INTERVAL / 100).await;
            assert_eq!(inserted.get(), counted);
        }
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_reader_of_the_metrics_gets_the_numbers_of_every_database_at_once() {
        let _alone = ALONE.lock().await;
        let calls = [histogram(), histogram()];
        let queues = [start().0, start().0];
        for (queue, calls) in queues.iter().zip(&calls) {
            let late = queue.place("calls", "", || calls.clone());
            queue.add(|batch| batch.values.push((late, 0.5)));
        }
        record_now();
        assert_eq!(calls.each_ref().map(Histogram::get_sample_count), [1, 1]);
        tokio::time::sleep(INTERVAL * 2).await;
        assert_eq!(calls.each_ref().map(Histogram::get_sample_count), [1, 1]);
    }

    #[tokio::test(start_paused = true)]
    async fn readers_count_each_number_of_a_closing_database_once() {
        let _alone = ALONE.lock().await;
        let calls = histogram();
        let (queue, task) = start();
        let late = queue.place("calls", "", || calls.clone());
        let read = || std::thread::spawn(|| (0..10_000).for_each(|_| record_now()));
        let readers = [read(), read()];
        for _ in 0..10_000 {
            queue.add(|batch| batch.values.push((late, 0.5)));
        }
        task.abort();
        drop(queue);
        tokio::time::sleep(INTERVAL).await;
        for reader in readers {
            reader.join().unwrap();
        }
        assert_eq!(calls.get_sample_count(), 10_000);
    }
}
