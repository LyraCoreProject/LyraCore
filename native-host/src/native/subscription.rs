use super::{CommitOrder, Instance};
use crate::error::DBError;
use anyhow::Context;
use parking_lot::Mutex;
use spacetimedb_datastore::locking_tx_datastore::datastore::{TableReport, TxMetrics};
use spacetimedb_datastore::traits::TxData;
use spacetimedb_durability::TxOffset;
use spacetimedb_lib::{ConnectionId, ProductValue, bsatn};
use spacetimedb_primitives::TableId;
use spacetimedb_schema::schema::TableSchema;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;

/// BSATN rows, one after the other.
#[derive(Debug, Default)]
pub struct EncodedRows {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl EncodedRows {
    pub fn push(&mut self, row: &[u8]) {
        self.bytes.extend_from_slice(row);
        self.ends.push(self.bytes.len());
    }

    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        let mut start = 0;
        self.ends
            .iter()
            .map(move |&end| &self.bytes[std::mem::replace(&mut start, end)..end])
    }

    fn encode(rows: &[ProductValue]) -> Self {
        let mut encoded = Self::default();
        for row in rows {
            bsatn::to_writer(&mut encoded.bytes, row).expect("a stored row is valid");
            encoded.ends.push(encoded.bytes.len());
        }
        encoded
    }
}

/// What one transaction did to a live table.
pub(crate) struct LiveDelta {
    pub schema: Arc<TableSchema>,
    pub added: EncodedRows,
    pub removed: EncodedRows,
    /// The added and removed rows, if a timer or a subscription uses them. Without one, a row with
    /// wrong bytes commits, and a later subscription or query that reads it gets an error.
    pub decoded: Option<[Vec<ProductValue>; 2]>,
}

impl LiveDelta {
    pub(super) fn new(schema: Arc<TableSchema>, decoded: bool) -> Self {
        Self {
            schema,
            added: Default::default(),
            removed: Default::default(),
            decoded: decoded.then(Default::default),
        }
    }
}

/// A commit's changes of the tables that a reader chose.
#[derive(Debug)]
pub struct LiveCommit {
    /// The reader waits until this offset is durable, as a subscription with confirmed reads does.
    pub offset: TxOffset,
    pub tables: Vec<LiveRows>,
}

/// Commits that a reader gets in one piece, so that it wakes once for them.
pub struct LiveCommits {
    pub commits: Vec<LiveCommit>,
    /// Whose request they answer. Nobody waits for the answer to a move of a beat.
    pub caller: Option<ConnectionId>,
}

#[derive(Debug)]
pub struct LiveRows {
    /// The place of the table in the reader's list.
    pub table: usize,
    pub added: EncodedRows,
    pub removed: EncodedRows,
}

/// A reader that is this far behind ends, as a subscription does.
const WAITING_COMMITS: usize = 16 * 1024;

pub fn live_commits() -> (mpsc::Sender<LiveCommits>, mpsc::Receiver<LiveCommits>) {
    mpsc::channel(WAITING_COMMITS)
}

/// The end of a reader's channel, until the reader ends.
#[derive(Debug)]
struct Output {
    commits: Option<mpsc::Sender<LiveCommits>>,
    /// The commits of the beat that runs now.
    beat: Option<Vec<LiveCommit>>,
}

impl Output {
    fn send(&mut self, commits: Vec<LiveCommit>, caller: Option<ConnectionId>) {
        if let Some(waiting) = &self.commits
            && waiting.try_send(LiveCommits { commits, caller }).is_err()
        {
            self.commits = None;
        }
    }
}

/// Sends the changes of a few tables to a reader in this process, without SQL.
#[derive(Debug)]
pub(crate) struct LiveReader {
    order: Arc<CommitOrder>,
    names: &'static [&'static str],
    ids: Vec<TableId>,
    output: Mutex<Output>,
}

impl LiveReader {
    pub(crate) fn new(
        names: &'static [&'static str],
        commits: mpsc::Sender<LiveCommits>,
        id: impl Fn(&str) -> Result<Option<TableId>, DBError>,
    ) -> Result<Self, DBError> {
        let ids = names
            .iter()
            .map(|name| Ok(id(name)?.with_context(|| format!("no table {name}"))?));
        let ids = ids.collect::<Result<_, DBError>>()?;
        Ok(Self {
            order: Arc::default(),
            names,
            ids,
            output: Mutex::new(Output {
                commits: Some(commits),
                beat: None,
            }),
        })
    }

    /// Replaces `current`, unless nobody waits for this reader any more.
    pub(crate) fn install(mut self, current: &mut Option<Self>) -> Arc<CommitOrder> {
        let order = self.order.clone();
        let commits = &self.output.get_mut().commits;
        if commits.as_ref().is_some_and(|commits| !commits.is_closed()) {
            *current = Some(self);
        }
        order
    }

    pub(crate) fn reads(&self, id: TableId) -> bool {
        self.ids.contains(&id)
    }

    /// `live` holds the changes of native rules. A WASM module writes all its rows to the datastore.
    pub(crate) fn send(
        &self,
        offset: TxOffset,
        caller: Option<ConnectionId>,
        saved: &TxData,
        mut live: Vec<LiveDelta>,
    ) {
        let mut tables = Vec::new();
        // By name, because a publish that adds a column gives the table a new ID.
        for (table, name) in self.names.iter().enumerate() {
            if let Some(delta) = live
                .iter_mut()
                .find(|delta| delta.schema.table_name[..] == **name)
            {
                tables.push(LiveRows {
                    table,
                    added: std::mem::take(&mut delta.added),
                    removed: std::mem::take(&mut delta.removed),
                });
            } else if let Some((_, entry)) = saved
                .iter_table_entries()
                .find(|(_, entry)| entry.table_name[..] == **name)
            {
                tables.push(LiveRows {
                    table,
                    added: EncodedRows::encode(&entry.inserts),
                    removed: EncodedRows::encode(&entry.deletes),
                });
            }
        }
        if tables.is_empty() {
            return;
        }
        let mut output = self.output.lock();
        // A Beat sends one envelope, but the Feed routes every commit in it separately.
        self.order.publish(caller);
        let commit = LiveCommit { offset, tables };
        match &mut output.beat {
            Some(commits) => commits.push(commit),
            None => output.send(vec![commit], caller),
        }
    }

    /// Keeps the next commits until `end_beat`.
    pub(crate) fn begin_beat(&self) {
        self.output.lock().beat = Some(Vec::new());
    }

    pub(crate) fn end_beat(&self) {
        let mut output = self.output.lock();
        if let Some(commits) = output.beat.take().filter(|commits| !commits.is_empty()) {
            output.send(commits, None);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct LiveSizes(HashMap<TableId, (u64, usize)>);

impl LiveSizes {
    pub(super) fn add_columns(&mut self, old: TableId, new: TableId, added: usize) {
        if let Some((rows, bytes)) = self.0.remove(&old) {
            self.0.insert(new, (rows, bytes + added * rows as usize));
        }
    }
}

impl Instance {
    /// Takes the live rows of the last commit and adds them to its metrics.
    pub(crate) fn report_live(&mut self, metrics: &mut TxMetrics) -> Vec<LiveDelta> {
        let deltas = std::mem::take(&mut self.committed_live);
        for delta in &deltas {
            let schema = &delta.schema;
            let (inserted, deleted) = (delta.added.ends.len(), delta.removed.ends.len());
            let (rows, bytes) = self.live_sizes.0.entry(schema.table_id).or_default();
            if !schema.is_event {
                *rows = (*rows + inserted as u64).saturating_sub(deleted as u64);
                *bytes =
                    (*bytes + delta.added.bytes.len()).saturating_sub(delta.removed.bytes.len());
            }
            let report = TableReport {
                table_id: schema.table_id,
                table_name: schema.table_name.clone(),
                row_count: *rows,
                bytes: *bytes,
                num_indices: schema.indexes.len(),
                inserted: inserted as u64,
                deleted: deleted as u64,
            };
            metrics.add_live_table(report, delta.added.bytes.len());
        }
        deltas
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb_schema::table_name::TableName;

    #[test]
    fn only_published_updates_advance_their_callers_order_even_at_one_disk_offset() {
        use std::sync::atomic::Ordering;

        let table = TableId(1);
        let (sender, mut commits) = live_commits();
        let reader = LiveReader::new(&["packets"], sender, |_| Ok(Some(table))).unwrap();
        let caller = ConnectionId::from_u128(1);
        let last = reader.order.register(caller);
        let mut saved = TxData::default();
        reader.send(7, Some(caller), &saved, Vec::new());
        assert_eq!(last.load(Ordering::Acquire), 0);
        reader.begin_beat();
        saved.set_inserts_for_table(table, &TableName::for_test("packets"), [].into());
        reader.send(7, Some(caller), &saved, Vec::new());
        reader.send(7, None, &saved, Vec::new());
        assert_eq!(last.load(Ordering::Acquire), 1);
        reader.send(7, Some(caller), &saved, Vec::new());
        assert_eq!(last.load(Ordering::Acquire), 3);
        reader.end_beat();
        let batch = commits.try_recv().unwrap();
        assert_eq!(batch.commits.len(), 3);
        assert!(batch.commits.iter().all(|commit| commit.offset == 7));
        assert!(commits.try_recv().is_err());
    }

    #[test]
    fn a_reader_that_is_too_far_behind_gets_what_waits_and_then_ends() {
        let table = TableId(1);
        let (sender, mut commits) = live_commits();
        let reader = LiveReader::new(&["packets"], sender, |_| Ok(Some(table))).unwrap();
        let mut saved = TxData::default();
        saved.set_inserts_for_table(table, &TableName::for_test("packets"), [].into());
        for offset in 0..=WAITING_COMMITS as u64 {
            reader.send(offset, None, &saved, Vec::new());
        }
        for offset in 0..WAITING_COMMITS as u64 {
            assert_eq!(commits.blocking_recv().unwrap().commits[0].offset, offset);
        }
        assert!(commits.blocking_recv().is_none());
    }

    #[test]
    fn a_reader_that_nobody_waits_for_does_not_replace_the_current_one() {
        let new =
            |commits| LiveReader::new(&["packets"], commits, |_| Ok(Some(TableId(1)))).unwrap();
        let (late, _) = live_commits();
        let mut current = None;
        let (first, mut first_commits) = live_commits();
        new(first).install(&mut current);
        new(late).install(&mut current);
        assert_eq!(
            first_commits.try_recv().err(),
            Some(mpsc::error::TryRecvError::Empty)
        );
        let (second, _second_commits) = live_commits();
        new(second).install(&mut current);
        assert_eq!(
            first_commits.try_recv().err(),
            Some(mpsc::error::TryRecvError::Disconnected)
        );
    }
}
