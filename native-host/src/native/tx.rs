use super::{
    Image, Instance, callbacks,
    subscription::{LiveDelta, LiveReports},
};
use crate::host::{instance_env::InstanceEnv, scheduler::ArmedTimer};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_data_structures::map::{HashCollectionExt, IntMap};
use spacetimedb_datastore::locking_tx_datastore::{datastore::TableReport, state_view::StateView};
use spacetimedb_datastore::traits::TxData;
use spacetimedb_lib::ProductValue;
use spacetimedb_primitives::{IndexId, TableId};
use spacetimedb_sats::layout::RowTypeLayout;
use spacetimedb_schema::{
    def::ModuleDef,
    schema::{Schema, TableSchema},
};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Table {
    pub schema: Arc<TableSchema>,
    pub offsets: Option<Vec<u16>>,
    pub(super) schedule_index: Option<IndexId>,
    /// The bytes of a row in the engine, without the content of strings and lists.
    row_size: usize,
}

impl Table {
    pub(super) fn live(&self) -> bool {
        self.schema.is_event || self.schema.is_volatile()
    }
}

#[derive(Clone, Default)]
pub(super) struct Tables(pub(super) IntMap<TableId, Table>);

impl Tables {
    pub fn saved(&mut self, id: TableId) -> Result<&mut Table> {
        self.0
            .get_mut(&id)
            .filter(|t| !t.live())
            .context("unknown saved table")
    }

    pub fn live(&self, id: TableId) -> Result<&Table> {
        self.0
            .get(&id)
            .filter(|t| t.live())
            .context("unknown live table")
    }
}

pub(super) struct World {
    pub rules: &'static abi::Rules,
    pub handle: abi::Handle,
    pub tables: Tables,
}

// Only the unopened instance moves to the executor. The handle is born and dropped there.
unsafe impl Send for World {}

impl Drop for World {
    fn drop(&mut self) {
        if unsafe { (self.rules.close)(self.handle) } != abi::OK {
            log::error!("native world close failed");
        }
    }
}

impl World {
    pub fn open(image: &Image, env: &InstanceEnv, def: &ModuleDef) -> Result<Self> {
        Self::from_tx(image, env, def, &*env.tx.get()?)
    }

    pub(super) fn from_tx(
        image: &Image,
        env: &InstanceEnv,
        def: &ModuleDef,
        tx: &spacetimedb_datastore::locking_tx_datastore::MutTxId,
    ) -> Result<Self> {
        let mut tables = Tables(IntMap::new());
        for table in def.tables() {
            let id = tx
                .table_id_from_name(&table.name)?
                .context("missing native table")?;
            let schema = env.relational_db().schema_for_table_mut(tx, id)?;
            schema.check_compatible(def, table)?;
            ensure!(schema.is_event == table.is_event, "event flag mismatch");
            let schedule_index = if schema.schedule.is_some() {
                let key = schema.primary_key.context("schedule key")?;
                let index = schema
                    .indexes
                    .iter()
                    .find(|i| i.index_algorithm.columns().iter().eq([key]))
                    .context("missing schedule index")?;
                Some(index.index_id)
            } else {
                None
            };
            let bound = Table {
                row_size: RowTypeLayout::from(schema.row_type.clone()).size().len(),
                schema,
                offsets: None,
                schedule_index,
            };
            if bound.live() {
                ensure!(
                    tx.iter(id)?.next().is_none(),
                    "live table {id} has engine rows"
                );
            }
            ensure!(tables.0.insert(id, bound).is_none(), "duplicate table");
        }
        Self::from_tables(image, env, tables)
    }

    pub(super) fn from_tables(image: &Image, env: &InstanceEnv, tables: Tables) -> Result<Self> {
        let mut names = Vec::new();
        let mut indexes = Vec::new();
        for table in tables.0.values() {
            let schema = &table.schema;
            names.push(abi::Binding {
                name: schema.table_name.as_bytes().into(),
                id: schema.table_id.0,
            });
            for index in &schema.indexes {
                indexes.push(abi::Binding {
                    name: index.index_name.as_bytes().into(),
                    id: index.index_id.0,
                });
            }
        }
        Self::bind(
            image,
            tables,
            env.database_identity().to_byte_array(),
            &names,
            &indexes,
        )
    }

    pub(super) fn bind(
        image: &Image,
        tables: Tables,
        identity: [u8; 32],
        names: &[abi::Binding],
        indexes: &[abi::Binding],
    ) -> Result<Self> {
        let args = abi::Open {
            identity,
            tables: names.into(),
            indexes: indexes.into(),
        };
        let rules = image.rules;
        let mut handle = std::ptr::null_mut();
        let status = unsafe { (rules.open)(&args, &mut handle) };
        ensure!(status != abi::PANIC, "native open panicked");
        ensure!(
            status == abi::OK && !handle.is_null(),
            "native open failed ({status})"
        );
        Ok(Self {
            rules,
            handle,
            tables,
        })
    }
}

struct Staging<'a> {
    tables: &'a Tables,
    env: &'a InstanceEnv,
    reports: LiveReports,
    rows: Vec<LiveDelta>,
    timers: Vec<ArmedTimer>,
    failure: Option<abi::Status>,
}

impl Staging<'_> {
    /// Whether a timer, a subscription or the reader of this process needs the rows.
    fn table(&mut self, changed: abi::Changed) -> Result<bool> {
        let id = TableId(changed.table);
        let table = self.tables.live(id)?;
        let schema = &table.schema;
        // A home does not count its rows.
        if changed.added + changed.removed > 0 {
            self.reports.tables.push(TableReport {
                table_id: id,
                table_name: schema.table_name.clone(),
                row_count: changed.rows,
                bytes: changed.rows as usize * table.row_size,
                num_indices: schema.indexes.len(),
                inserted: changed.added,
                deleted: changed.removed,
            });
            self.reports.written += changed.added as usize * table.row_size;
        }
        let decoded = schema.schedule.is_some()
            || self.env.replica_ctx.subscriptions.queries_read_table(id);
        let read = decoded || self.env.replica_ctx.subscriptions.reads_table(id);
        if read {
            self.rows.push(LiveDelta::new(schema.clone(), decoded));
        }
        Ok(read)
    }

    fn stage(&mut self, id: TableId, kind: u32, bytes: &[u8]) -> Result<()> {
        let delta = self.rows.last_mut();
        let delta = delta
            .filter(|delta| delta.schema.table_id == id)
            .context("rows of a table that nobody reads")?;
        let schema = &delta.schema;
        ensure!(schema.is_event == (kind == abi::EVENT), "wrong event kind");
        ensure!(
            matches!(kind, abi::ADDED | abi::EVENT | abi::REMOVED),
            "unknown delta"
        );
        let added = kind != abi::REMOVED;
        if added {
            delta.added.push(bytes);
        } else {
            delta.removed.push(bytes);
        }
        let Some([inserts, deletes]) = &mut delta.decoded else {
            return Ok(());
        };
        let mut input = bytes;
        let row = ProductValue::decode(&schema.row_type, &mut input)?;
        ensure!(input.is_empty(), "trailing live row bytes");
        if !added {
            deletes.push(row);
            return Ok(());
        }
        if schema.schedule.is_some() {
            self.timers.push(super::timers::arm(
                self.env,
                schema,
                &row,
                bytes,
                self.env.start_time,
            )?);
        }
        inserts.push(row);
        Ok(())
    }
}

/// After a failure the rules get the same status for everything else that they send.
fn staged(ctx: abi::Handle, f: impl FnOnce(&mut Staging<'_>) -> Result<()>) -> abi::Status {
    let stage = unsafe { &mut *ctx.cast::<Staging<'_>>() };
    if let Some(err) = stage.failure {
        return err;
    }
    let status = callbacks::catch(|| match f(stage) {
        Ok(()) => abi::OK,
        Err(e) => {
            log::error!("native delta: {e:#}");
            abi::FAILURE
        }
    });
    if status != abi::OK {
        stage.failure = Some(status);
    }
    status
}

unsafe extern "C" fn table(
    ctx: abi::Handle,
    changed: abi::Changed,
    read: *mut bool,
) -> abi::Status {
    staged(ctx, |stage| {
        unsafe { read.write(stage.table(changed)?) };
        Ok(())
    })
}

unsafe extern "C" fn emit(ctx: abi::Handle, id: u32, kind: u32, row: abi::Bytes) -> abi::Status {
    staged(ctx, |stage| {
        stage.stage(TableId(id), kind, unsafe { row.get() })
    })
}

pub(crate) struct Prepared {
    /// The live rows that a subscription or a timer reads.
    changes: TxData,
    reports: LiveReports,
    rows: Vec<LiveDelta>,
    timers: Vec<ArmedTimer>,
}

impl Prepared {
    /// Whether no subscription and no timer needs the rows.
    pub(crate) fn only_for_the_reader(&self) -> bool {
        self.changes.num_tables_affected() == 0 && self.timers.is_empty()
    }
}

impl Instance {
    pub(crate) fn prepare(&mut self) -> Result<Prepared> {
        ensure!(!self.fenced, "writer fenced");
        let world = self.world.as_ref().context("unopened native world")?;
        let mut stage = Staging {
            tables: &world.tables,
            env: &self.env,
            reports: LiveReports::default(),
            rows: Vec::new(),
            timers: Vec::new(),
            failure: None,
        };
        let sink = abi::Changes {
            ctx: std::ptr::from_mut(&mut stage).cast(),
            table,
            emit,
        };
        let status = unsafe { (world.rules.prepare)(world.handle, sink) };
        self.fenced = status == abi::PANIC || stage.failure == Some(abi::PANIC);
        let status = stage.failure.unwrap_or(status);
        ensure!(status == abi::OK, "live prepare failed ({status})");
        // A home that a rule asked for a change may have changed no row.
        stage.rows.retain(|delta| !delta.is_empty());
        let mut changes = TxData::default();
        for delta in &mut stage.rows {
            if let Some([inserts, deletes]) = delta.decoded.take() {
                let (id, name) = (delta.schema.table_id, &delta.schema.table_name);
                changes.set_inserts_for_table(id, name, inserts.into());
                changes.set_deletes_for_table(id, name, deletes.into());
            }
        }
        // Only a known successful finish can reopen this writer after downgrade starts.
        self.fenced = true;
        Ok(Prepared {
            changes,
            reports: stage.reports,
            rows: stage.rows,
            timers: stage.timers,
        })
    }

    pub(crate) fn undo(&mut self) {
        self.turns.keep();
        if let Some(world) = &self.world {
            self.fenced |= unsafe { (world.rules.undo)(world.handle) } != abi::OK;
        }
        self.env.tx.clear_timers();
    }

    /// Ends the live rows of a call. Returns those that a subscription or a timer reads.
    fn finish_live(&mut self, prepared: Prepared, saved: &TxData) -> Option<TxData> {
        self.turns.end();
        let world = self.world.as_ref().expect("prepared native world");
        if unsafe { (world.rules.finish)(world.handle) } != abi::OK {
            // The commit is final. Fence this writer and suppress unconfirmed live output.
            log::error!("native finish failed after commit, writer fenced");
            self.env.tx.clear_timers();
            return None;
        }
        self.fenced = false;
        self.live_reports = prepared.reports;
        self.committed_live = prepared.rows;
        self.commit_timers(saved, &prepared.changes);
        for timer in prepared.timers {
            timer.send();
        }
        Some(prepared.changes)
    }

    /// Ends the live rows of a call that saved nothing. No subscription and no timer reads them.
    pub(crate) fn finish_unsaved(&mut self, prepared: Prepared) {
        self.finish_live(prepared, &TxData::default());
    }

    pub(crate) fn finish(&mut self, prepared: Prepared, saved: Arc<TxData>) -> Arc<TxData> {
        let Some(mut combined) = self.finish_live(prepared, &saved) else {
            return saved;
        };
        if combined.num_tables_affected() == 0 {
            return saved;
        }
        for (id, entry) in saved.iter_table_entries() {
            combined.set_inserts_for_table(id, &entry.table_name, entry.inserts.clone());
            combined.set_deletes_for_table(id, &entry.table_name, entry.deletes.clone());
        }
        combined.set_truncates(
            saved
                .iter_table_entries()
                .filter_map(|(id, e)| e.truncated.then_some(id)),
        );
        if let Some(offset) = saved.tx_offset() {
            combined.set_tx_offset(offset);
        }
        Arc::new(combined)
    }
}

pub(super) fn all(id: TableId) -> abi::Scan {
    let empty = [].as_slice().into();
    abi::Scan {
        table: id.0,
        index: 0,
        kind: abi::ALL,
        page: 0,
        prefix_len: 0,
        key: empty,
        lower: empty,
        upper: empty,
    }
}
