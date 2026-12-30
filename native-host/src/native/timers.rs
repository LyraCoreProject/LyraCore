use super::{Instance, callbacks, tx::all};
use crate::host::{instance_env::InstanceEnv, scheduler::ArmedTimer};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_datastore::traits::TxData;
use spacetimedb_lib::{ProductValue, ScheduleAt, Timestamp, hash_bytes};
use spacetimedb_primitives::TableId;
use spacetimedb_schema::schema::TableSchema;
use std::{collections::HashSet, sync::Arc};

pub(super) fn arm(
    env: &InstanceEnv,
    schema: &TableSchema,
    row: &ProductValue,
    bytes: &[u8],
    start: Timestamp,
) -> Result<ArmedTimer> {
    let schedule = schema.schedule.as_ref().context("missing schedule")?;
    let key = schema.primary_key.context("schedule key")?;
    let at = schedule.at_column;
    let value = row.get_field(at.0 as usize, None)?.clone();
    let time = ScheduleAt::try_from(value).map_err(|_| anyhow::anyhow!("invalid schedule"))?;
    Ok(env.scheduler.schedule(
        schema.table_id,
        row.field_as_u64(key.0 as usize, None)?,
        time,
        key,
        at,
        Arc::from(&schedule.function_name[..]),
        hash_bytes(bytes),
        start,
    )?)
}

impl Instance {
    pub(super) fn commit_timers(&self, saved: &TxData, live: &TxData) {
        let tables = &self.world.as_ref().expect("prepared native world").tables.0;
        for (id, rows) in saved.deletes().chain(live.deletes()) {
            let Some(table) = tables.get(&id) else {
                continue;
            };
            let Some(schedule) = &table.schema.schedule else {
                continue;
            };
            let key = table.schema.primary_key.expect("validated schedule");
            for row in rows.iter() {
                let value = row
                    .field_as_u64(key.0 as usize, None)
                    .expect("validated schedule");
                self.env
                    .scheduler
                    .cancel(id, value, key, schedule.at_column);
            }
        }
        // Saved writes stage each edit, including inserts deleted again in the same call.
        let timers = self.env.tx.take_timers();
        if timers.is_empty() {
            return;
        }
        let mut inserted = HashSet::new();
        for (id, rows) in saved.inserts() {
            let Some(table) = tables.get(&id) else {
                continue;
            };
            if table.schema.schedule.is_some() {
                let key = table.schema.primary_key.expect("validated schedule");
                for row in rows.iter() {
                    inserted.insert((
                        id,
                        row.field_as_u64(key.0 as usize, None)
                            .expect("validated schedule"),
                    ));
                }
            }
        }
        for timer in timers.into_iter().rev() {
            if inserted.remove(&timer.key()) {
                timer.send();
            }
        }
    }

    pub(in crate::host) fn live_timers(&mut self) -> Result<Vec<ArmedTimer>> {
        unsafe extern "C" fn collect(
            ctx: abi::Handle,
            bytes: abi::Bytes,
            _: abi::Slice<u16>,
        ) -> abi::Status {
            callbacks::catch(|| {
                let rows = unsafe { &mut *ctx.cast::<Vec<Vec<u8>>>() };
                rows.push(unsafe { bytes.get() }.to_vec());
                abi::OK
            })
        }
        super::idle::long_call();
        let mut timers = Vec::new();
        let Some(world) = &self.world else {
            return Ok(timers);
        };
        let now = Timestamp::now();
        for (&id, table) in &world.tables.0 {
            if !table.live() || table.schema.schedule.is_none() {
                continue;
            }
            let mut rows: Vec<Vec<u8>> = Vec::new();
            let sink = abi::Rows {
                ctx: std::ptr::from_mut(&mut rows).cast(),
                row: collect,
            };
            let status = unsafe { (world.rules.scan)(world.handle, all(id), sink) };
            self.fenced |= status == abi::PANIC;
            ensure!(status == abi::OK, "cannot scan live schedule {id}");
            for bytes in rows {
                let row = ProductValue::decode(&table.schema.row_type, &mut bytes.as_slice())?;
                timers.push(arm(&self.env, &table.schema, &row, &bytes, now)?);
            }
        }
        Ok(timers)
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
