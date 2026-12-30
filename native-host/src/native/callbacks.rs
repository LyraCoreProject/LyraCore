use super::tx::Tables;
use crate::error::{DBError, DatastoreError, IndexError, NodesError};
use crate::host::instance_env::InstanceEnv;
use anyhow::{Context as _, Result, bail, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_datastore::locking_tx_datastore::{IndexScanPointOrRange, state_view::StateView};
use spacetimedb_primitives::{ColId, IndexId, TableId};
use spacetimedb_sats::bsatn::ToBsatn;
use spacetimedb_table::table::RowRef;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! { static CALLBACK: Cell<bool> = const { Cell::new(false) }; }

pub fn in_callback() -> bool {
    CALLBACK.get()
}

pub(super) fn catch(f: impl FnOnce() -> abi::Status) -> abi::Status {
    let previous = CALLBACK.replace(true);
    scopeguard::defer! { CALLBACK.set(previous); }
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        std::mem::forget(payload);
        abi::PANIC
    })
}

pub(super) fn output(slot: &mut Option<Vec<u8>>) -> abi::Sink {
    unsafe extern "C" fn write(ctx: abi::Handle, bytes: abi::Bytes) -> abi::Status {
        catch(|| {
            let slot = unsafe { &mut *ctx.cast::<Option<Vec<u8>>>() };
            if slot.is_some() {
                return abi::FAILURE;
            }
            *slot = Some(unsafe { bytes.get() }.to_owned());
            abi::OK
        })
    }
    abi::Sink {
        ctx: std::ptr::from_mut(slot).cast(),
        write,
    }
}

pub(super) struct Context<'a> {
    env: &'a InstanceEnv,
    tables: &'a mut Tables,
    sender: [u8; 32],
    row: Vec<u8>,
    pub failure: Option<abi::Status>,
}

impl<'a> Context<'a> {
    pub fn new(env: &'a InstanceEnv, tables: &'a mut Tables, sender: [u8; 32]) -> Self {
        Self {
            env,
            tables,
            sender,
            row: Vec::new(),
            failure: None,
        }
    }

    pub fn host(&mut self) -> abi::Host {
        abi::Host {
            ctx: std::ptr::from_mut(self).cast(),
            scan,
            edit,
            count,
            sequence,
            time,
            sender,
            log,
        }
    }
}

fn run(ctx: abi::Handle, f: impl FnOnce(&mut Context<'_>) -> Result<abi::Status>) -> abi::Status {
    // The rules borrow one exclusive context for this synchronous call.
    let ctx = unsafe { &mut *ctx.cast::<Context<'_>>() };
    if let Some(status) = ctx.failure {
        return status;
    }
    let status = catch(|| match f(ctx) {
        Ok(status) => status,
        Err(err) => {
            log::error!("native callback: {err:#}");
            abi::FAILURE
        }
    });
    if !matches!(status, abi::OK | abi::UNIQUE | abi::MISSING) {
        ctx.failure = Some(status);
    }
    status
}

unsafe extern "C" fn time(ctx: abi::Handle, out: *mut i64) -> abi::Status {
    run(ctx, |c| {
        unsafe { out.write(c.env.start_time.to_micros_since_unix_epoch()) };
        Ok(abi::OK)
    })
}

unsafe extern "C" fn sender(ctx: abi::Handle, out: *mut [u8; 32]) -> abi::Status {
    run(ctx, |c| {
        unsafe { out.write(c.sender) };
        Ok(abi::OK)
    })
}

unsafe extern "C" fn log(ctx: abi::Handle, level: u8, msg: abi::Bytes) -> abi::Status {
    run(ctx, |c| {
        let text = std::str::from_utf8(unsafe { msg.get() })?;
        c.env
            .console_log_simple_message(level.into(), c.env.log_record_function(), text);
        Ok(abi::OK)
    })
}

unsafe extern "C" fn sequence(
    ctx: abi::Handle,
    table: u32,
    col: u16,
    out: *mut [u8; 16],
) -> abi::Status {
    run(ctx, |c| {
        let seq = c
            .tables
            .live(TableId(table))?
            .schema
            .sequences
            .iter()
            .find(|s| s.col_pos == ColId(col))
            .context("missing live sequence")?;
        let next = c.env.tx.get()?.get_next_sequence_value(seq.sequence_id)?;
        unsafe { out.write(next.to_le_bytes()) };
        Ok(abi::OK)
    })
}

unsafe extern "C" fn count(ctx: abi::Handle, table: u32, out: *mut u64) -> abi::Status {
    run(ctx, |c| {
        c.tables.saved(TableId(table))?;
        unsafe { out.write(c.env.datastore_table_row_count(TableId(table))?) };
        Ok(abi::OK)
    })
}

unsafe extern "C" fn scan(ctx: abi::Handle, scan: abi::Scan, visitor: abi::Rows) -> abi::Status {
    run(ctx, |c| {
        let table = TableId(scan.table);
        let saved = c.tables.saved(table)?;
        let tx = c.env.tx.get()?;
        let buffer = &mut c.row;
        let mut visit = |row: RowRef<'_>| -> Result<abi::Status> {
            let (bytes, offsets) = if scan.page == 1 {
                let offsets = saved.offsets.get_or_insert_with(|| {
                    row.row_layout()
                        .elements
                        .iter()
                        .map(|c| c.offset)
                        .collect::<Vec<_>>()
                });
                let (page, start) = row.page_and_offset();
                (
                    page.get_row_data(start, row.row_layout().size()),
                    offsets.as_slice(),
                )
            } else {
                buffer.clear();
                row.to_bsatn_extend(buffer)?;
                (buffer.as_slice(), &[][..])
            };
            Ok(unsafe { (visitor.row)(visitor.ctx, bytes.into(), offsets.into()) })
        };
        macro_rules! rows {
            ($rows:expr) => {{
                for row in $rows {
                    let status = visit(row)?;
                    if status != abi::OK {
                        return Ok(status);
                    }
                }
                Ok(abi::OK)
            }};
        }
        let index = IndexId(scan.index);
        let key = unsafe { scan.key.get() };
        match scan.kind {
            abi::ALL => rows!(tx.iter(table)?),
            abi::POINT => {
                let (target, _, rows) = tx.index_scan_point(index, key)?;
                ensure!(target == table, "wrong index");
                rows!(rows)
            }
            abi::RANGE => {
                let (target, rows) = tx.index_scan_range(
                    index,
                    key,
                    ColId(scan.prefix_len),
                    unsafe { scan.lower.get() },
                    unsafe { scan.upper.get() },
                )?;
                ensure!(target == table, "wrong index");
                match rows {
                    IndexScanPointOrRange::Point(_, iter) => rows!(iter),
                    IndexScanPointOrRange::Range(iter) => rows!(iter),
                }
            }
            _ => bail!("unknown scan"),
        }
    })
}

unsafe extern "C" fn edit(
    ctx: abi::Handle,
    edit: abi::Edit,
    generated: abi::Sink,
    out: *mut u64,
) -> abi::Status {
    run(ctx, |c| {
        let env = c.env;
        let scan = edit.scan;
        let id = TableId(scan.table);
        let table = c.tables.saved(id)?;
        table.check_outbox_edit(edit.kind)?;
        let index = IndexId(scan.index);
        if matches!(edit.kind, abi::UPDATE | abi::DELETE_SCAN) && scan.kind != abi::ALL {
            ensure!(
                table.schema.indexes.iter().any(|i| i.index_id == index),
                "wrong index"
            );
        }
        let bytes = unsafe { edit.row.get() };
        let deleted = match edit.kind {
            abi::INSERT | abi::UPDATE => {
                let mut row = bytes.to_vec();
                let result = if edit.kind == abi::INSERT {
                    env.insert(id, &mut row)
                } else {
                    ensure!(scan.kind == abi::POINT, "expected unique index");
                    env.update(id, index, &mut row)
                };
                let len = match result {
                    Ok(len) => len,
                    Err(NodesError::IndexRowNotFound) => return Ok(abi::MISSING),
                    Err(NodesError::Internal(err))
                        if matches!(
                            *err,
                            DBError::Datastore(DatastoreError::Index(
                                IndexError::UniqueConstraintViolation(_)
                            ))
                        ) =>
                    {
                        return Ok(abi::UNIQUE);
                    }
                    Err(err) => return Err(err.into()),
                };
                unsafe { out.write(0) };
                return Ok(unsafe { (generated.write)(generated.ctx, row[..len].into()) });
            }
            abi::CLEAR => env.clear(id)?,
            abi::DELETE => {
                let mut relation = 1_u32.to_le_bytes().to_vec();
                relation.extend_from_slice(bytes);
                env.datastore_delete_all_by_eq_bsatn(id, &relation)?.into()
            }
            abi::DELETE_SCAN => match scan.kind {
                abi::ALL => env.clear(id)?,
                abi::POINT => env
                    .datastore_delete_by_index_scan_point_bsatn(index, unsafe { scan.key.get() })?
                    .into(),
                abi::RANGE => env
                    .datastore_delete_by_index_scan_range_bsatn(
                        index,
                        unsafe { scan.key.get() },
                        ColId(scan.prefix_len),
                        unsafe { scan.lower.get() },
                        unsafe { scan.upper.get() },
                    )?
                    .into(),
                _ => bail!("unknown scan"),
            },
            _ => bail!("unknown edit"),
        };
        unsafe { out.write(deleted) };
        Ok(abi::OK)
    })
}
