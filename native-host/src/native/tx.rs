use super::{Image, Instance, callbacks, subscription::LiveDelta};
use crate::host::{instance_env::InstanceEnv, scheduler::ArmedTimer};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_data_structures::map::{HashCollectionExt, IntMap};
use spacetimedb_datastore::locking_tx_datastore::state_view::StateView;
use spacetimedb_datastore::traits::TxData;
use spacetimedb_lib::ProductValue;
use spacetimedb_primitives::{IndexId, TableId};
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
    rows: Vec<LiveDelta>,
    timers: Vec<ArmedTimer>,
    /// Whether a subscription or a timer reads one of the rows.
    read: bool,
    failure: Option<abi::Status>,
}

impl Staging<'_> {
    fn stage(&mut self, id: TableId, kind: u32, bytes: &[u8]) -> Result<()> {
        // The rules send the rows of one table together.
        let at = match self.rows.iter().rposition(|d| d.schema.table_id == id) {
            Some(at) => at,
            None => {
                let schema = self.tables.live(id)?.schema.clone();
                let read = schema.schedule.is_some()
                    || self.env.replica_ctx.subscriptions.queries_read_table(id);
                self.read |= read;
                self.rows.push(LiveDelta::new(schema, read));
                self.rows.len() - 1
            }
        };
        let delta = &mut self.rows[at];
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

unsafe extern "C" fn emit(ctx: abi::Handle, id: u32, kind: u32, row: abi::Bytes) -> abi::Status {
    let stage = unsafe { &mut *ctx.cast::<Staging<'_>>() };
    if let Some(err) = stage.failure {
        return err;
    }
    let status = callbacks::catch(
        || match stage.stage(TableId(id), kind, unsafe { row.get() }) {
            Ok(()) => abi::OK,
            Err(e) => {
                log::error!("native delta: {e:#}");
                abi::FAILURE
            }
        },
    );
    if status != abi::OK {
        stage.failure = Some(status);
    }
    status
}

pub(crate) struct Prepared {
    /// The live rows that a subscription or a timer reads.
    changes: TxData,
    rows: Vec<LiveDelta>,
    timers: Vec<ArmedTimer>,
    read: bool,
}

impl Prepared {
    /// Whether no subscription and no timer reads a row of this call.
    pub(crate) fn unread(&self) -> bool {
        !self.read
    }
}

impl Instance {
    pub(crate) fn prepare(&mut self) -> Result<Prepared> {
        ensure!(!self.fenced, "writer fenced");
        let world = self.world.as_ref().context("unopened native world")?;
        let mut stage = Staging {
            tables: &world.tables,
            env: &self.env,
            rows: Vec::new(),
            timers: Vec::new(),
            read: false,
            failure: None,
        };
        let sink = abi::Changes {
            ctx: std::ptr::from_mut(&mut stage).cast(),
            emit,
        };
        let status = unsafe { (world.rules.prepare)(world.handle, sink) };
        self.fenced = status == abi::PANIC || stage.failure == Some(abi::PANIC);
        let status = stage.failure.unwrap_or(status);
        ensure!(status == abi::OK, "live prepare failed ({status})");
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
            rows: stage.rows,
            timers: stage.timers,
            read: stage.read,
        })
    }

    pub(crate) fn undo(&mut self) {
        if let Some(world) = &self.world {
            self.fenced |= unsafe { (world.rules.undo)(world.handle) } != abi::OK;
        }
        self.env.tx.clear_timers();
    }

    /// Ends the call for the rules.
    fn finish_rules(&mut self) -> bool {
        let world = self.world.as_ref().expect("prepared native world");
        self.fenced = unsafe { (world.rules.finish)(world.handle) } != abi::OK;
        if self.fenced {
            // The commit is final. Fence this writer and suppress unconfirmed live output.
            log::error!("native finish failed after commit, writer fenced");
        }
        !self.fenced
    }

    /// [`Self::finish`] for a call that saved nothing and whose live rows only a reader takes.
    pub(crate) fn finish_unsaved(&mut self, prepared: Prepared) -> Vec<LiveDelta> {
        if self.finish_rules() { prepared.rows } else { Vec::new() }
    }

    pub(crate) fn finish(&mut self, mut prepared: Prepared, saved: Arc<TxData>) -> Arc<TxData> {
        if !self.finish_rules() {
            self.env.tx.clear_timers();
            return saved;
        }
        self.committed_live = prepared.rows;
        self.commit_timers(&saved, &prepared.changes);
        for timer in prepared.timers {
            timer.send();
        }
        let combined = &mut prepared.changes;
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
        Arc::new(prepared.changes)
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
