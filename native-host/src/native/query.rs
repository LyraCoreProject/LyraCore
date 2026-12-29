mod ranges;

use super::{
    Instance, callbacks,
    tx::{World, all},
};
use crate::host::module_host::{EventStatus, ModuleEvent, RefInstance, WasmInstance};
use crate::subscription::{module_subscription_actor::CommitAndBroadcastEventSuccess, tx::DeltaTx};
use anyhow::{Result, bail, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_datastore::locking_tx_datastore::{MutTxId, NumDistinctValues};
use spacetimedb_execution::{Datastore, Row, dml::MutDatastore};
use spacetimedb_expr::statement::DML;
use spacetimedb_lib::{
    AlgebraicValue, ProductType, ProductValue, bsatn, identity::AuthCtx, metrics::ExecutionMetrics,
};
use spacetimedb_primitives::{ColList, IndexId, TableId};
use spacetimedb_sats::{i256, u256};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::ops::{Bound, Deref, RangeBounds};
use std::time::{Duration, Instant};

const SQL_TIME: Duration = Duration::from_millis(2);

#[derive(Default)]
pub(crate) struct Live<'a> {
    writer: Option<&'a Instance>,
    deadline: Option<Instant>,
    work: Cell<usize>,
}

impl<'a> Live<'a> {
    pub(crate) fn from_instance<I: WasmInstance>(
        instance: Option<&'a mut RefInstance<'_, I>>,
    ) -> Self {
        Self::read(instance.and_then(|i| i.instance.native()).map(|w| &*w))
    }

    pub(crate) fn read(writer: Option<&'a Instance>) -> Self {
        Self {
            writer,
            deadline: writer.map(|_| Instant::now() + SQL_TIME),
            work: Cell::new(0),
        }
    }

    pub(crate) fn committed(writer: Option<&'a Instance>) -> Self {
        Self {
            writer,
            ..Default::default()
        }
    }

    fn world(&self, id: TableId) -> Option<&World> {
        self.writer?
            .world
            .as_ref()
            .filter(|w| w.tables.live(id).is_ok())
    }

    fn check(&self, status: abi::Status) -> Result<()> {
        if status == abi::PANIC {
            self.writer.unwrap().query_panic.set(true);
        }
        if status == abi::UNIQUE {
            bail!("Unique constraint violation on live table");
        }
        ensure!(status == abi::OK, "live table operation failed ({status})");
        Ok(())
    }

    fn checkpoint(&self) -> Result<()> {
        if let Some(end) = self.deadline {
            let n = self.work.get().wrapping_add(1);
            self.work.set(n);
            if n.is_multiple_of(64) && Instant::now() >= end {
                bail!(
                    "SQL exceeded the Shard writer time limit. Use an indexed filter or a smaller range"
                );
            }
        }
        Ok(())
    }

    fn count(&self, world: &World, id: TableId) -> Result<u64> {
        let mut n = 0;
        self.check(unsafe { (world.rules.count)(world.handle, id.0, &mut n) })?;
        Ok(n)
    }

    fn scan(
        &self,
        world: &World,
        scan: abi::Scan,
        limit: Option<u64>,
    ) -> Result<Vec<ProductValue>> {
        struct Output<'a> {
            live: &'a Live<'a>,
            ty: &'a ProductType,
            rows: Vec<ProductValue>,
            limit: Option<u64>,
            error: Option<anyhow::Error>,
        }

        unsafe extern "C" fn visit(
            ctx: abi::Handle,
            bytes: abi::Bytes,
            _: abi::Slice<u16>,
        ) -> abi::Status {
            let out = unsafe { &mut *ctx.cast::<Output<'_>>() };
            let status = callbacks::catch(|| {
                if out.limit == Some(out.rows.len() as u64) {
                    return abi::MISSING;
                }
                let mut input = unsafe { bytes.get() };
                let mut decode = || -> Result<ProductValue> {
                    out.live.checkpoint()?;
                    let row = ProductValue::decode(out.ty, &mut input)?;
                    ensure!(input.is_empty(), "trailing live row bytes");
                    Ok(row)
                };
                match decode() {
                    Ok(row) => {
                        out.rows.push(row);
                        abi::OK
                    }
                    Err(e) => {
                        out.error = Some(e);
                        abi::FAILURE
                    }
                }
            });
            if status == abi::PANIC {
                out.live.writer.unwrap().query_panic.set(true);
                out.error = Some(anyhow::anyhow!("panic decoding a live row"));
            }
            status
        }

        let mut out = Output {
            live: self,
            ty: &world.tables.live(TableId(scan.table))?.schema.row_type,
            rows: Vec::new(),
            limit,
            error: None,
        };
        let sink = abi::Rows {
            ctx: std::ptr::from_mut(&mut out).cast(),
            row: visit,
        };
        let status = unsafe { (world.rules.scan)(world.handle, scan, sink) };
        if status != abi::PANIC
            && let Some(e) = out.error
        {
            return Err(e);
        }
        if status != abi::MISSING || limit != Some(out.rows.len() as u64) {
            self.check(status)?;
        }
        Ok(out.rows)
    }
}

type Rows<'a> = Box<dyn Iterator<Item = Row<'a>> + 'a>;

fn owned<'a>(rows: Vec<ProductValue>) -> Rows<'a> {
    Box::new(rows.into_iter().map(|row| Row::Ref(Cow::Owned(row))))
}

impl<T: Deref<Target: Datastore>> Datastore for DeltaTx<'_, T> {
    type TableIter<'a>
        = Rows<'a>
    where
        Self: 'a;
    type PointIndexIter<'a>
        = Rows<'a>
    where
        Self: 'a;
    type RangeIndexIter<'a>
        = Rows<'a>
    where
        Self: 'a;

    fn checkpoint(&self) -> Result<()> {
        self.live.checkpoint()
    }

    fn row_count(&self, id: TableId) -> u64 {
        self.try_row_count(id).unwrap_or(u64::MAX)
    }

    fn try_row_count(&self, id: TableId) -> Result<u64> {
        match self.live.world(id) {
            Some(w) => self.live.count(w, id),
            None => self.tx.try_row_count(id),
        }
    }

    fn table_scan(&self, id: TableId) -> Result<Rows<'_>> {
        self.limited_scan(id, None)
    }

    fn limited_scan(&self, id: TableId, limit: Option<u64>) -> Result<Rows<'_>> {
        match self.live.world(id) {
            Some(w) => Ok(owned(self.live.scan(w, all(id), limit)?)),
            None => Ok(Box::new(self.tx.table_scan(id)?.map(Into::into))),
        }
    }

    fn index_scan_point(
        &self,
        id: TableId,
        index: IndexId,
        point: &AlgebraicValue,
    ) -> Result<Rows<'_>> {
        self.limited_point(id, index, point, None)
    }

    fn limited_point(
        &self,
        id: TableId,
        index: IndexId,
        point: &AlgebraicValue,
        limit: Option<u64>,
    ) -> Result<Rows<'_>> {
        let Some(w) = self.live.world(id) else {
            return Ok(Box::new(
                self.tx.index_scan_point(id, index, point)?.map(Into::into),
            ));
        };
        let key = bsatn::to_vec(point)?;
        let scan = abi::Scan {
            kind: abi::POINT,
            index: index.0,
            key: key.as_slice().into(),
            ..all(id)
        };
        Ok(owned(self.live.scan(w, scan, limit)?))
    }

    fn index_scan_range(
        &self,
        id: TableId,
        index: IndexId,
        range: &impl RangeBounds<AlgebraicValue>,
    ) -> Result<Rows<'_>> {
        self.limited_range(id, index, range, None)
    }

    fn limited_range(
        &self,
        id: TableId,
        index: IndexId,
        range: &impl RangeBounds<AlgebraicValue>,
        limit: Option<u64>,
    ) -> Result<Rows<'_>> {
        let Some(w) = self.live.world(id) else {
            return Ok(Box::new(
                self.tx.index_scan_range(id, index, range)?.map(Into::into),
            ));
        };
        let empty = match (range.start_bound(), range.end_bound()) {
            (Bound::Unbounded, _) | (_, Bound::Unbounded) => false,
            (Bound::Included(a), Bound::Included(b)) => a > b,
            (Bound::Included(a) | Bound::Excluded(a), Bound::Included(b) | Bound::Excluded(b)) => {
                a >= b
            }
        };
        if empty {
            return Ok(Box::new(std::iter::empty()));
        }
        let columns = w.tables.live(id)?.schema.col_list_for_index_id(index);
        if columns.len() > 1 {
            // SQL bounds cover whole tuples. The ABI ranges over one column after a fixed prefix.
            let mut matches = Vec::new();
            for row in self.live.scan(w, all(id), None)? {
                self.checkpoint()?;
                let key = row.project(&columns)?;
                if range.contains(&key) {
                    matches.push((key, row));
                }
            }
            matches.sort_by(|a, b| a.0.cmp(&b.0));
            return Ok(owned(matches.into_iter().map(|(_, row)| row).collect()));
        }
        let lower = bsatn::to_vec(&range.start_bound())?;
        let upper = bsatn::to_vec(&range.end_bound())?;
        let scan = abi::Scan {
            kind: abi::RANGE,
            index: index.0,
            lower: lower.as_slice().into(),
            upper: upper.as_slice().into(),
            ..all(id)
        };
        Ok(owned(self.live.scan(w, scan, limit)?))
    }
}

impl DeltaTx<'_> {
    pub(crate) fn table_row_count(&self, id: TableId) -> Option<u64> {
        Some(self.row_count(id))
    }

    pub(crate) fn num_distinct_values(&self, id: TableId, cols: &ColList) -> NumDistinctValues {
        let Some(world) = self.live.world(id) else {
            return self.tx.num_distinct_values(id, cols);
        };
        let distinct = || -> Result<u64> {
            if world.tables.live(id)?.schema.is_unique(cols) {
                return self.try_row_count(id);
            }
            let mut keys = HashSet::new();
            for row in self.live.scan(world, all(id), None)? {
                self.checkpoint()?;
                keys.insert(row.project(cols)?);
            }
            Ok(keys.len() as u64)
        };
        match distinct() {
            Ok(0) => NumDistinctValues::Zero,
            Ok(n) => NumDistinctValues::NonZero(NonZeroU64::new(n).unwrap()),
            Err(_) => NumDistinctValues::Error,
        }
    }
}

impl MutDatastore for DeltaTx<'_, &mut MutTxId> {
    fn insert_product_value(&mut self, id: TableId, row: &ProductValue) -> Result<bool> {
        self.checkpoint()?;
        let Some(world) = self.live.world(id) else {
            return self.tx.insert_product_value(id, row);
        };
        let schema = &world.tables.live(id)?.schema;
        let mut row = Cow::Borrowed(row);
        for seq in &schema.sequences {
            let i = seq.col_pos.idx();
            if row.elements[i].is_numeric_zero() {
                let next = self.tx.get_next_sequence_value(seq.sequence_id)?;
                row.to_mut().elements[i] = generated(&row.elements[i], next)?;
            }
        }
        let before = self.live.count(world, id)?;
        self.edit(world, id, abi::INSERT, &row)?;
        Ok(schema.is_event || self.live.count(world, id)? > before)
    }

    fn delete_product_value(&mut self, id: TableId, row: &ProductValue) -> Result<bool> {
        self.checkpoint()?;
        let Some(world) = self.live.world(id) else {
            return self.tx.delete_product_value(id, row);
        };
        Ok(self.edit(world, id, abi::DELETE, row)? != 0)
    }
}

impl DeltaTx<'_, &mut MutTxId> {
    fn edit(&self, world: &World, id: TableId, kind: u32, row: &ProductValue) -> Result<u64> {
        let bytes = bsatn::to_vec(row)?;
        let edit = abi::Edit {
            kind,
            scan: all(id),
            row: bytes.as_slice().into(),
        };
        let mut count = 0;
        self.live.check(unsafe {
            (world.rules.edit)(world.handle, edit, callbacks::output(&mut None), &mut count)
        })?;
        Ok(count)
    }
}

// Match Locking's truncation when a sequence crosses the column width.
fn generated(value: &AlgebraicValue, n: i128) -> Result<AlgebraicValue> {
    use AlgebraicValue::*;
    Ok(match value {
        I8(_) => (n as i8).into(),
        U8(_) => (n as u8).into(),
        I16(_) => (n as i16).into(),
        U16(_) => (n as u16).into(),
        I32(_) => (n as i32).into(),
        U32(_) => (n as u32).into(),
        I64(_) => (n as i64).into(),
        U64(_) => (n as u64).into(),
        I128(_) => n.into(),
        U128(_) => (n as u128).into(),
        I256(_) => i256::from(n).into(),
        U256(_) => u256::from(n as u128).into(),
        _ => bail!("invalid sequence column"),
    })
}

impl Instance {
    pub(crate) fn open_for_sql(&mut self, tx: MutTxId) -> Result<MutTxId> {
        if self.world.is_some() {
            return Ok(tx);
        }
        let (tx, result) = self.env.tx.clone().set(tx, || self.open());
        self.env
            .relational_db()
            .rollback_on_err(tx, result)
            .map(|(tx, ())| tx)
    }

    pub(crate) fn execute_dml(
        &mut self,
        mut tx: MutTxId,
        auth: &AuthCtx,
        stmt: DML,
        metrics: &mut ExecutionMetrics,
    ) -> Result<MutTxId> {
        let mut query = DeltaTx::query(&mut tx, Live::read(Some(self)));
        let result = spacetimedb_query::execute_dml_stmt(auth, stmt, &mut query, metrics);
        if let Err(e) = result {
            let db = self.env.relational_db();
            let (_, metrics, reducer) = db.rollback_mut_tx(tx);
            db.report_mut_tx_metrics(reducer, metrics, None);
            self.undo();
            return Err(e);
        }
        Ok(tx)
    }

    pub(crate) fn commit_sql(
        &mut self,
        tx: MutTxId,
        event: ModuleEvent,
    ) -> Result<CommitAndBroadcastEventSuccess> {
        let subs = self.env.replica_ctx.subscriptions.clone();
        let outcome = subs
            .commit_with_live(None, event, tx, Some(self))?
            .map_err(|_| anyhow::anyhow!("SQL commit conflict"))?;
        if let EventStatus::FailedInternal(reason) = &outcome.event.status {
            bail!("{reason}");
        }
        ensure!(!self.fenced, "SQL commit outcome uncertain, writer fenced");
        Ok(outcome)
    }
}
