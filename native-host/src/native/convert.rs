//! Gives a stopped Shard new rules, also in place of the WASM Module of LyraCore 0.1.

use super::{damage, publish};
use crate::{
    db::{
        persistence::{self, LocalPersistenceProvider, Persistence, PersistenceProvider},
        relational_db::{self, MutTx, RelationalDB, Txdata},
        snapshot::{Compression, SnapshotWorker},
        update::{UpdateLogger, update_database},
    },
    host::host_controller::{HostRuntimeConfig, HostRuntimes, extract_schema_with_pools},
    messages::control_db::{Database, HostType},
    subscription::row_list_builder_pool::BsatnRowListBuilderPool,
    util::asyncify,
};
use anyhow::{Context, Result, ensure};
use spacetimedb_commitlog::{
    self as commitlog, DEFAULT_LOG_FORMAT_VERSION, Decoder, Options, Transaction, error::Traversal,
};
use spacetimedb_datastore::{
    execution_context::Workload,
    locking_tx_datastore::state_view::StateView,
    system_tables::ModuleKind,
    traits::{IsolationLevel, Program},
};
use spacetimedb_durability::{Close, Durability, DurableOffset, History, PreparedTx, TxOffset};
use spacetimedb_engine::retention::newest_readable_snapshot_size;
use spacetimedb_lib::{Hash, RawModuleDef, bsatn, identity::AuthCtx};
use spacetimedb_paths::server::{CommitLogDir, ServerDataDir};
use spacetimedb_runtime::{Handle, sync::watch};
use spacetimedb_schema::{
    auto_migrate::{AutoMigrateStep, MigratePlan, ponder_migrate},
    def::ModuleDef,
};
use spacetimedb_table::page_pool::PagePool;
use std::{collections::HashMap, io, sync::Arc};

const CLOSED: &str =
    "it does not open. If its files are damaged, go back to your copy of the data directory";

/// New rules for the stopped Shards of one data directory.
pub struct Conversion {
    data_dir: Arc<ServerDataDir>,
    /// These find the WASM Module that an earlier Host compiled in the data directory.
    runtimes: Arc<HostRuntimes>,
    program: Program,
    def: ModuleDef,
    /// By program. The Shards of a Realm have the same one.
    old_defs: HashMap<Hash, ModuleDef>,
}

impl Conversion {
    pub async fn new(data_dir: Arc<ServerDataDir>, digest: String) -> Result<Self> {
        let program =
            asyncify(move || publish::candidate(&digest, false).map(|(program, ..)| program))
                .await?;
        let runtimes = HostRuntimes::new(Some(&data_dir), HostRuntimeConfig::default());
        let def = extract_schema(&runtimes, &program).await?;
        Ok(Self {
            data_dir,
            runtimes,
            program,
            def,
            old_defs: HashMap::new(),
        })
    }

    /// What the log of a Shard has lost.
    pub async fn damage(&self, database: &Database, replica_id: u64) -> Result<Vec<String>> {
        let directory = self.data_dir.replica(replica_id);
        damage::find(directory, database.database_identity, replica_id)
            .await
            .context(CLOSED)
    }

    /// Makes the whole change in memory and saves nothing. Returns how many bytes a save writes, or nothing
    /// if the Shard already has these rules.
    pub async fn check(&mut self, database: &Database, replica_id: u64) -> Result<Option<u64>> {
        let db = self.read_only(database, replica_id).await.context(CLOSED)?;
        let Some((tx, rows)) = self.change(&db).await? else {
            return Ok(None);
        };
        let _ = db.rollback_mut_tx(tx);
        // The log records the old rules too, because a row of the database goes away with them.
        let old = db.program()?.context("it has no rules yet")?;
        let mut size = (old.bytes.len() + self.program.bytes.len()) as u64 + rows;
        // The engine starts a new file of the log then, and takes a snapshot.
        let directory = self.data_dir.replica(replica_id);
        if current_file_size(directory.commit_log())? + size >= Options::DEFAULT_MAX_SEGMENT_SIZE {
            let snapshots = relational_db::open_snapshot_repo(
                directory.snapshots(),
                database.database_identity,
                replica_id,
            )?;
            size += newest_readable_snapshot_size(&snapshots)?;
        }
        Ok(Some(size))
    }

    async fn read_only(&self, database: &Database, replica_id: u64) -> Result<RelationalDB> {
        let directory = self.data_dir.replica(replica_id);
        let runtime = Handle::tokio_current();
        let history = Whole {
            log: directory.commit_log(),
            history: relational_db::local_history(&directory, &runtime).await?,
        };
        let snapshots = relational_db::open_snapshot_repo(
            directory.snapshots(),
            database.database_identity,
            replica_id,
        )?;
        let saved = history.tx_range_hint().1;
        let persistence = Persistence::new(
            Discard(watch::Sender::new(saved)),
            || Ok(Default::default()),
            Some(SnapshotWorker::new(
                snapshots,
                Compression::Disabled,
                runtime.clone(),
            )),
            runtime,
        );
        open(database, history, persistence).await
    }

    /// Returns once the change is on disk.
    pub async fn save(&mut self, database: &Database, replica_id: u64) -> Result<()> {
        let runtime = Handle::tokio_current();
        let history =
            relational_db::local_history(&self.data_dir.replica(replica_id), &runtime).await?;
        let stored = persistence::Database {
            id: database.id,
            database_identity: database.database_identity,
            owner_identity: database.owner_identity,
        };
        let persistence = LocalPersistenceProvider::new(self.data_dir.clone())
            .persistence(&stored, replica_id)
            .await?;
        let db = open(database, history, persistence).await?;
        if let Some((tx, _)) = self.change(&db).await? {
            let (offset, ..) = db.commit_tx(tx)?.context("the change was not committed")?;
            let mut durable = db.durable_tx_offset().context("the Shard has no log")?;
            durable.wait_for(offset).await?;
        }
        db.shutdown().await;
        Ok(())
    }

    /// The change in one open transaction and the size of the rows that it writes again, or nothing if the
    /// Shard already has these rules.
    async fn change(&mut self, db: &RelationalDB) -> Result<Option<(MutTx, u64)>> {
        let old = db.program()?.context("it has no rules yet")?;
        if old.hash == self.program.hash {
            return Ok(None);
        }
        if !self.old_defs.contains_key(&old.hash) {
            let def = if old.kind == ModuleKind::NATIVE {
                let (_, raw): (String, RawModuleDef) = bsatn::from_slice(&old.bytes)?;
                raw.try_into()?
            } else {
                extract_schema(&self.runtimes, &old).await?
            };
            self.old_defs.insert(old.hash, def);
        }
        let old_def = &self.old_defs[&old.hash];
        ensure!(
            old_def.reducer("native_shard_start").is_some(),
            "it is not a Shard of LyraCore"
        );
        let plan = ponder_migrate(old_def, &self.def)?;
        let tx = db.begin_mut_tx(IsolationLevel::Serializable, Workload::Internal);
        let changed = db.with_auto_rollback(tx, |tx| {
            publish::check_plan(&plan, tx)?;
            let widened = widened(&plan);
            db.update_program(tx, self.program.clone())?;
            let owner = AuthCtx::for_current(db.owner_identity());
            // Nobody is connected to a stopped Shard.
            let _ = update_database(db, tx, owner, plan, &Quiet)?;
            let mut size = 0;
            for name in widened {
                let table = tx.table_id_from_name(&name)?.context("missing table")?;
                for row in tx.iter(table)? {
                    size += bsatn::to_len(&row)? as u64;
                }
            }
            anyhow::Ok(size)
        })?;
        Ok(Some(changed))
    }
}

/// The tables that get a new column. The engine makes them anew, so the log gets each of their rows again.
fn widened(plan: &MigratePlan<'_>) -> Vec<String> {
    let MigratePlan::Auto(plan) = plan else {
        return Vec::new();
    };
    let steps = plan.steps.iter();
    steps
        .filter_map(|step| match step {
            AutoMigrateStep::AddColumns((_, name)) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

/// The size of the log file with the last whole save. The Host goes on there, or in a new file.
fn current_file_size(log: CommitLogDir) -> io::Result<u64> {
    let meta = commitlog::committed_meta(log)?;
    Ok(meta.map_or(0, |meta| meta.metadata().size_in_bytes))
}

async fn open(
    database: &Database,
    history: impl History<TxData = Txdata> + Send + 'static,
    persistence: Persistence,
) -> Result<RelationalDB> {
    let (identity, owner) = (database.database_identity, database.owner_identity);
    let (db, _) = asyncify(move || {
        RelationalDB::open(
            identity,
            owner,
            history,
            Some(persistence),
            None,
            PagePool::new(None),
        )
    })
    .await?;
    Ok(db)
}

async fn extract_schema(runtimes: &Arc<HostRuntimes>, program: &Program) -> Result<ModuleDef> {
    let pages = PagePool::new(None);
    let rows = BsatnRowListBuilderPool::new();
    let host_type = HostType::from(program.kind);
    extract_schema_with_pools(pages, rows, runtimes, program.bytes.clone(), host_type).await
}

/// The log up to its last good commit. Without a writer, the engine itself fails on what a power cut can
/// leave after that commit, and it stops at some damaged commits before it as if the log ended there.
struct Whole<H> {
    log: CommitLogDir,
    history: H,
}

impl<H: History<TxData = Txdata>> History for Whole<H> {
    type TxData = Txdata;

    fn fold_transactions_from<D>(&self, offset: TxOffset, decoder: D) -> Result<(), D::Error>
    where
        D: Decoder,
        D::Error: From<Traversal> + From<io::Error>,
    {
        let end = self.tx_range_hint().1.map_or(0, |last| last + 1);
        let mut next = offset;
        let mut commits = commitlog::commits_from(self.log.clone(), offset)?;
        while next < end {
            let commit = commits
                .next()
                .ok_or_else(|| io::Error::other(format!("the log has no transaction {next}")))??;
            let records = &mut commit.records.as_slice();
            for tx in commit.tx_range() {
                if tx < offset {
                    decoder.skip_record(DEFAULT_LOG_FORMAT_VERSION, tx, records)?;
                } else {
                    decoder.consume_record(DEFAULT_LOG_FORMAT_VERSION, tx, records)?;
                }
            }
            next = commit.tx_range().end;
        }
        Ok(())
    }

    fn transactions_from<'a, D>(
        &'a self,
        offset: TxOffset,
        decoder: &'a D,
    ) -> impl Iterator<Item = Result<Transaction<Txdata>, D::Error>> + 'a
    where
        D: Decoder<Record = Txdata>,
        D::Error: From<Traversal> + From<io::Error>,
        Txdata: 'a,
    {
        self.history.transactions_from(offset, decoder)
    }

    fn tx_range_hint(&self) -> (TxOffset, Option<TxOffset>) {
        self.history.tx_range_hint()
    }
}

/// Takes the place of the log on disk, so that a check leaves the files of a Shard as they are.
struct Discard(watch::Sender<Option<TxOffset>>);

impl Durability for Discard {
    type TxData = Txdata;

    fn append_tx(&self, _: PreparedTx<Txdata>) {}

    fn durable_tx_offset(&self) -> DurableOffset {
        self.0.subscribe().into()
    }

    fn close(&self) -> Close {
        Box::pin(std::future::ready(*self.0.borrow()))
    }
}

struct Quiet;

impl UpdateLogger for Quiet {
    fn info(&self, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb_commitlog::Commitlog;
    use spacetimedb_paths::FromPathUnchecked;
    use std::fs;

    #[test]
    fn a_file_that_was_cut_is_not_the_current_one() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let log = CommitLogDir::from_path_unchecked(directory.path());
        let writer = Commitlog::<[u8; 1000]>::open(log.clone(), Options::default(), None)?;
        writer.commit([(0, [1; 1000])])?;
        writer.flush_and_sync()?;
        drop(writer);
        let whole = fs::read(log.segment(0))?;

        // The file header, and the number of the save with a part of the epoch.
        let cut = [&whole[..10], &1u64.to_le_bytes(), &[0; 4]].concat();
        fs::write(log.segment(1), cut)?;
        assert_eq!(current_file_size(log)?, whole.len() as u64);
        Ok(())
    }
}
