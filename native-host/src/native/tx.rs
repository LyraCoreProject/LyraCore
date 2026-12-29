use super::{Image, Instance, callbacks};
use crate::host::{instance_env::InstanceEnv, scheduler::ArmedTimer};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_datastore::locking_tx_datastore::state_view::StateView;
use spacetimedb_datastore::traits::TxData;
use spacetimedb_lib::{ProductValue, ScheduleAt, hash_bytes};
use spacetimedb_primitives::{IndexId, TableId};
use spacetimedb_schema::{
    def::ModuleDef,
    schema::{Schema, TableSchema},
};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) struct Table {
    pub schema: Arc<TableSchema>,
    pub offsets: Option<Vec<u16>>,
    schedule_index: Option<IndexId>,
}

impl Table {
    fn live(&self) -> bool {
        self.schema.is_event || self.schema.is_volatile()
    }
}

pub(super) struct Tables(HashMap<TableId, Table>);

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
        let tx = env.tx.get()?;
        let mut tables = Tables(HashMap::new());
        for table in def.tables() {
            let id = tx
                .table_id_from_name(&table.name)?
                .context("missing native table")?;
            let schema = env.relational_db().schema_for_table_mut(&tx, id)?;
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
        let args = abi::Open {
            identity: env.database_identity().to_byte_array(),
            tables: names.as_slice().into(),
            indexes: indexes.as_slice().into(),
        };
        let rules = image.rules;
        let mut handle = std::ptr::null_mut();
        ensure!(
            unsafe { (rules.open)(&args, &mut handle) } == abi::OK && !handle.is_null(),
            "native open failed"
        );
        Ok(Self {
            rules,
            handle,
            tables,
        })
    }
}

#[derive(Default)]
struct Delta {
    added: Vec<ProductValue>,
    removed: Vec<ProductValue>,
}

struct Staging<'a> {
    tables: &'a Tables,
    env: &'a InstanceEnv,
    rows: HashMap<TableId, Delta>,
    timers: Vec<ArmedTimer>,
    failure: Option<abi::Status>,
}

impl Staging<'_> {
    fn stage(&mut self, id: TableId, kind: u32, bytes: &[u8]) -> Result<()> {
        let schema = &self.tables.live(id)?.schema;
        ensure!(schema.is_event == (kind == abi::EVENT), "wrong event kind");
        let mut input = bytes;
        let row = ProductValue::decode(&schema.row_type, &mut input)?;
        ensure!(input.is_empty(), "trailing live row bytes");
        let delta = self.rows.entry(id).or_default();
        if kind == abi::REMOVED {
            delta.removed.push(row);
            return Ok(());
        }
        ensure!(matches!(kind, abi::ADDED | abi::EVENT), "unknown delta");
        if let Some(schedule) = &schema.schedule {
            let key = schema.primary_key.context("schedule key")?;
            let at = schedule.at_column;
            let value = row.get_field(at.0 as usize, None)?.clone();
            let time =
                ScheduleAt::try_from(value).map_err(|_| anyhow::anyhow!("invalid schedule"))?;
            self.timers.push(self.env.scheduler.schedule(
                id,
                row.field_as_u64(key.0 as usize, None)?,
                time,
                key,
                at,
                Arc::from(&schedule.function_name[..]),
                hash_bytes(bytes),
                self.env.start_time,
            )?);
        }
        delta.added.push(row);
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
    changes: TxData,
    timers: Vec<ArmedTimer>,
}

impl Instance {
    pub(crate) fn prepare(&mut self) -> Result<Prepared> {
        ensure!(!self.fenced, "writer fenced");
        let world = self.world.as_ref().context("unopened native world")?;
        let mut stage = Staging {
            tables: &world.tables,
            env: &self.env,
            rows: HashMap::new(),
            timers: Vec::new(),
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
        for (id, delta) in stage.rows {
            let name = &world.tables.live(id)?.schema.table_name;
            changes.set_inserts_for_table(id, name, delta.added.into());
            changes.set_deletes_for_table(id, name, delta.removed.into());
        }
        // Only a known successful finish can reopen this writer after downgrade starts.
        self.fenced = true;
        Ok(Prepared {
            changes,
            timers: stage.timers,
        })
    }

    pub(crate) fn undo(&mut self) {
        if let Some(world) = &self.world {
            self.fenced |= unsafe { (world.rules.undo)(world.handle) } != abi::OK;
        }
        self.env.tx.clear_timers();
    }

    pub(crate) fn finish(&mut self, mut prepared: Prepared, saved: Arc<TxData>) -> Arc<TxData> {
        let world = self.world.as_ref().expect("prepared native world");
        if unsafe { (world.rules.finish)(world.handle) } != abi::OK {
            // The commit is final. Fence this writer and suppress unconfirmed live output.
            log::error!("native finish failed after commit, writer fenced");
            self.env.tx.clear_timers();
            return saved;
        }
        self.fenced = false;
        self.env.tx.send_timers();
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

impl Instance {
    pub(in crate::host) fn live_schedule(&self, id: TableId) -> bool {
        self.world
            .as_ref()
            .is_some_and(|w| w.tables.live(id).is_ok())
    }

    pub(in crate::host) fn schedule_row(
        &mut self,
        id: TableId,
        key: u64,
        hash: spacetimedb_lib::Hash,
    ) -> Result<Option<(Vec<u8>, ScheduleAt)>> {
        unsafe extern "C" fn take(
            ctx: abi::Handle,
            bytes: abi::Bytes,
            _: abi::Slice<u16>,
        ) -> abi::Status {
            callbacks::catch(|| {
                let out = unsafe { &mut *ctx.cast::<Option<Vec<u8>>>() };
                if out.is_some() {
                    return abi::FAILURE;
                }
                *out = Some(unsafe { bytes.get() }.to_vec());
                abi::OK
            })
        }
        let world = self.world.as_ref().context("missing world")?;
        let live = world.tables.live(id)?;
        let table = &live.schema;
        let index = live.schedule_index.context("missing schedule index")?;
        let at = table
            .schedule
            .as_ref()
            .context("missing schedule")?
            .at_column;
        let key = key.to_le_bytes();
        let mut row: Option<Vec<u8>> = None;
        let rows = abi::Rows {
            ctx: std::ptr::from_mut(&mut row).cast(),
            row: take,
        };
        let scan = abi::Scan {
            index: index.0,
            kind: abi::POINT,
            key: key.as_slice().into(),
            ..all(id)
        };
        let status = unsafe { (world.rules.scan)(world.handle, scan, rows) };
        self.fenced |= status == abi::PANIC;
        ensure!(status == abi::OK, "live schedule lookup failed");
        let Some(bytes) = row.filter(|row| hash_bytes(row) == hash) else {
            return Ok(None);
        };
        let value = ProductValue::decode(&table.row_type, &mut bytes.as_slice())?;
        let time = ScheduleAt::try_from(value.get_field(at.0 as usize, None)?.clone())
            .map_err(|_| anyhow::anyhow!("invalid scheduled_at"))?;
        Ok(Some((bytes, time)))
    }

    pub(in crate::host) fn remove_schedule(&mut self, id: TableId, row: &[u8]) -> Result<()> {
        let world = self.world.as_ref().context("missing world")?;
        let mut n = 0;
        let edit = abi::Edit {
            kind: abi::DELETE,
            scan: all(id),
            row: row.into(),
        };
        let status =
            unsafe { (world.rules.edit)(world.handle, edit, callbacks::output(&mut None), &mut n) };
        self.fenced |= status == abi::PANIC;
        ensure!(status == abi::OK && n == 1, "live schedule delete failed");
        Ok(())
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
