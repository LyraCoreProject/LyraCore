use super::*;
use database::Database;
use spacetimedb_datastore::{
    error::{DatastoreError, IndexError},
    locking_tx_datastore::{IndexScanPointOrRange, state_view::StateView},
    traits::MutTxDatastore,
};
use spacetimedb_sats::bsatn::ToBsatn;

mod abi {
    include!("../prototype/abi.rs");
}
use abi::*;

use std::sync::Arc;

pub struct Host(Arc<libloading::Library>);

impl Host {
    pub fn load() -> Result<Self> {
        // Only load the image built from the current checkout by scripts/native-replay.
        Ok(Self(Arc::new(unsafe {
            libloading::Library::new("target/debug/liblyracore_module.so")?
        })))
    }
}

pub struct Native {
    _library: Arc<libloading::Library>,
    dispatch: Dispatch,
    forget: unsafe extern "C" fn(),
    database: Database,
    reducers: BTreeSet<String>,
    tables: BTreeSet<String>,
    result: Observed,
    buffer: Vec<u8>,
    failure: Option<anyhow::Error>,
}

impl Native {
    pub fn open(host: &Host, def: &ModuleDef) -> Result<Self> {
        // The locally built prototype exports both functions and lives for the entire run.
        let (dispatch, forget) = unsafe {
            (
                *host.0.get::<Dispatch>(b"lyracore_live_v1")?,
                *host.0.get::<unsafe extern "C" fn()>(b"lyracore_forget")?,
            )
        };
        let mut database = Database::new()?;
        database.install(def)?;
        let mut native = Self {
            _library: host.0.clone(),
            dispatch,
            forget,
            database,
            reducers: BTreeSet::new(),
            tables: BTreeSet::new(),
            result: Observed::default(),
            buffer: vec![],
            failure: None,
        };
        native.request(OPEN, &[])?;
        // Reset the Module's caches before the first call on a new writer.
        unsafe { (native.forget)() };
        let expected = def
            .reducers()
            .map(|r| r.name.to_string())
            .collect::<BTreeSet<_>>();
        ensure!(
            native.reducers == expected,
            "different reducers {:?}",
            native.reducers.symmetric_difference(&expected)
        );
        ensure!(
            native.tables.iter().eq(native.database.names.keys()),
            "different table registry"
        );
        Ok(native)
    }

    fn receive(&mut self, op: u32, data: &[u8]) -> Result<Vec<u8>> {
        match op {
            REDUCER => ensure!(self.reducers.insert(bsatn::from_slice(data)?)),
            TABLE => ensure!(self.tables.insert(bsatn::from_slice(data)?)),
            TRACE => self.result.effects = bsatn::from_slice(&bsatn::from_slice::<Vec<u8>>(data)?)?,
            ERROR => self.result.error = Some(bsatn::from_slice(data)?),
            _ => return self.access(op, data),
        }
        Ok(vec![])
    }

    fn access(&mut self, op: u32, data: &[u8]) -> Result<Vec<u8>> {
        let s = &mut self.database;
        let tx = s.tx.as_mut().context("operation outside a transaction")?;
        match op {
            COUNT | CLEAR | ALL => {
                let name: String = bsatn::from_slice(data)?;
                let table = s
                    .names
                    .get(&name)
                    .with_context(|| format!("unknown table {name}"))?;
                match op {
                    COUNT => Ok(bsatn::to_vec(
                        &tx.table_row_count(*table).context("missing table")?,
                    )?),
                    CLEAR => Ok(bsatn::to_vec(&tx.clear_table(*table)?)?),
                    _ => Ok(bsatn::to_vec(&s.rows(*table)?)?),
                }
            }
            PUT => {
                let (name, index, bytes): (String, Option<String>, Vec<u8>) =
                    bsatn::from_slice(data)?;
                let table = s.names[&name];
                let (cols, row) = if let Some(index) = index {
                    let id = tx
                        .index_id_from_name_or_alias(&index)?
                        .context("missing index")?;
                    let (cols, row, _) = s.db.update_mut_tx(tx, table, id, &bytes)?;
                    (cols, row)
                } else {
                    match s.db.insert_mut_tx(tx, table, &bytes) {
                        Ok((cols, row, _)) => (cols, row),
                        Err(DatastoreError::Index(IndexError::UniqueConstraintViolation(_))) => {
                            return Ok(bsatn::to_vec(&None::<Vec<u8>>)?);
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                let values = row.project_product(&cols)?.to_bsatn_vec()?;
                if !values.is_empty() {
                    ensure!(
                        cols.len() == 1 && values.len() <= 8,
                        "unexpected generated columns"
                    );
                    let mut bytes = [0; 8];
                    bytes[..values.len()].copy_from_slice(&values);
                    self.result.ids.push((name, u64::from_le_bytes(bytes)));
                }
                Ok(bsatn::to_vec(&Some(row.to_bsatn_vec()?))?)
            }
            DELETE => {
                let (name, row): (String, Vec<u8>) = bsatn::from_slice(data)?;
                let table = s.names[&name];
                let ids =
                    s.db.iter_mut_tx(tx, table)?
                        .filter(|r| r.to_bsatn_vec().unwrap() == row)
                        .map(|r| r.pointer())
                        .collect::<Vec<_>>();
                Ok(bsatn::to_vec(&(s.db.delete_mut_tx(tx, table, ids) != 0))?)
            }
            SCAN | REMOVE => {
                type Query = (String, Vec<u8>, Option<(u16, Vec<u8>, Vec<u8>)>);
                let (index, key, bounds): Query = bsatn::from_slice(data)?;
                let id = tx
                    .index_id_from_name_or_alias(&index)?
                    .context("missing index")?;
                let (table, scan) = match &bounds {
                    Some((n, lo, hi)) => tx.index_scan_range(id, &key, (*n).into(), lo, hi)?,
                    None => {
                        let (table, unique, rows) = tx.index_scan_point(id, &key)?;
                        (table, IndexScanPointOrRange::Point(unique, rows))
                    }
                };
                let mut ids = vec![];
                let mut rows = vec![];
                let mut visit = |row: spacetimedb_table::table::RowRef<'_>| {
                    if op == REMOVE {
                        ids.push(row.pointer());
                    } else {
                        rows.push(row.to_bsatn_vec().unwrap());
                    }
                };
                match scan {
                    IndexScanPointOrRange::Point(_, r) => r.for_each(&mut visit),
                    IndexScanPointOrRange::Range(r) => r.for_each(&mut visit),
                }
                if op == REMOVE {
                    Ok(bsatn::to_vec(&u64::from(
                        s.db.delete_mut_tx(tx, table, ids),
                    ))?)
                } else {
                    Ok(bsatn::to_vec(&rows)?)
                }
            }
            _ => bail!("unknown native operation {op}"),
        }
    }

    fn request(&mut self, op: u32, data: &[u8]) -> Result<()> {
        extern "C" fn receive(context: *mut (), op: u32, input: Bytes, output: *mut Bytes) -> bool {
            // Dispatch lends the driver and the two buffers exclusively during this call.
            let (driver, bytes) = unsafe {
                (
                    &mut *context.cast::<Native>(),
                    std::slice::from_raw_parts(input.ptr, input.len),
                )
            };
            match driver.receive(op, bytes) {
                Ok(buffer) => {
                    driver.buffer = buffer;
                    // The library decodes this before it makes another request.
                    unsafe {
                        *output = Bytes {
                            ptr: driver.buffer.as_ptr(),
                            len: driver.buffer.len(),
                        };
                    }
                    true
                }
                Err(e) => {
                    driver.failure = Some(e);
                    false
                }
            }
        }
        let input = Bytes {
            ptr: data.as_ptr(),
            len: data.len(),
        };
        // Both buffers remain valid for the entire synchronous call.
        let status =
            unsafe { (self.dispatch)(op, input, receive, std::ptr::from_mut(self).cast()) };
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        ensure!(status == 0, "prototype panicked");
        Ok(())
    }

    pub fn step(&mut self, input: &Input) -> Result<Observed> {
        self.database.start();
        match input {
            Input::Call(call) => {
                let [a, b, c, d] = call.sender;
                let args = bsatn::to_vec(&(
                    a,
                    b,
                    c,
                    d,
                    call.connection,
                    call.clock_micros,
                    &call.reducer,
                    &call.args,
                ))?;
                self.request(CALL, &args)?;
            }
            _ => self.database.fixture(input)?,
        }
        let mut result = std::mem::take(&mut self.result);
        self.database.complete(&mut result)?;
        if result.error.is_some() || !matches!(input, Input::Call(_)) {
            // The loaded Module and writer outlive this reset.
            unsafe { (self.forget)() };
        }
        Ok(result)
    }

    pub fn snapshot(&mut self) -> Result<Tables> {
        self.database.snapshot()
    }
}
