use super::Instance;
use crate::host::native::{callbacks, tx::all};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::bsatn;

impl Instance {
    pub(in crate::host::native) fn transfer(&mut self, old: &Self) -> Result<()> {
        let target = self.world.as_ref().context("unopened candidate")?;
        for (&id, table) in &target.tables.0 {
            if table.live() && !table.schema.is_event {
                ensure!(
                    self.live_count(id)? == 0,
                    "nonempty new table {}",
                    table.schema.table_name
                );
            }
        }
        let Some(source) = &old.world else {
            return Ok(());
        };
        let image = self.image.as_ref().context("missing candidate")?;
        let mut bytes = Vec::new();
        let mut ends = Vec::new();
        let (mut shown, mut shown_ends) = (Vec::new(), Vec::new());
        for (&id, table) in &source.tables.0 {
            if !table.live() || table.schema.is_event {
                continue;
            }
            let name = &table.schema.table_name;
            // AddColumns recreates the engine table. All other bindings retain their IDs.
            let next = target
                .tables
                .0
                .get(&id)
                .filter(|t| t.schema.table_name == *name)
                .or_else(|| {
                    target
                        .tables
                        .0
                        .values()
                        .find(|t| t.schema.table_name == *name)
                })
                .with_context(|| format!("missing table {name}"))?;
            let next_id = next.schema.table_id;
            let mut suffix = Vec::new();
            if next_id != id {
                let def = self
                    .def
                    .table(&name[..])
                    .context("missing new definition")?;
                for column in &def.columns[table.schema.columns.len()..] {
                    let value = column
                        .default_value
                        .as_ref()
                        .context("missing column default")?;
                    bsatn::to_writer(&mut suffix, value)?;
                }
            }
            bytes.clear();
            ends.clear();
            let count = old.live_count(id)?;
            ends.try_reserve(count.try_into()?)?;
            old.scan_live(id, |row| {
                bytes.extend_from_slice(row);
                bytes.extend_from_slice(&suffix);
                ends.push(bytes.len());
            })
            .with_context(|| format!("exporting {name}"))?;
            ensure!(ends.len() as u64 == count, "live count mismatch for {name}");
            if count == 0 {
                continue;
            }
            let import = image
                .import
                .with_context(|| format!("missing lyracore_import_v1 for {name}"))?;
            let status = unsafe {
                import(
                    target.handle,
                    next_id.0,
                    bytes.as_slice().into(),
                    ends.as_slice().into(),
                )
            };
            ensure!(status == abi::OK, "import of {name} failed ({status})");

            shown.clear();
            shown_ends.clear();
            self.scan_live(next_id, |row| {
                shown.extend_from_slice(row);
                shown_ends.push(shown.len());
            })
            .with_context(|| format!("reading {name} again"))?;
            // A home may give the rows of an ordinary table in another order.
            ensure!(
                self.live_count(next_id)? == count
                    && ((&bytes, &ends) == (&shown, &shown_ends)
                        || sorted(&bytes, &ends) == sorted(&shown, &shown_ends)),
                "live rows changed in {name}"
            );
        }
        Ok(())
    }
}

fn sorted<'a>(bytes: &'a [u8], ends: &[usize]) -> Vec<&'a [u8]> {
    let mut start = 0;
    let mut rows: Vec<_> = ends
        .iter()
        .map(|&end| &bytes[std::mem::replace(&mut start, end)..end])
        .collect();
    rows.sort_unstable();
    rows
}

impl Instance {
    fn live_count(&self, id: TableId) -> Result<u64> {
        let world = self.world.as_ref().context("unopened native world")?;
        let mut count = 0;
        self.check_read(unsafe { (world.rules.count)(world.handle, id.0, &mut count) })?;
        Ok(count)
    }

    fn scan_live<F: FnMut(&[u8])>(&self, id: TableId, mut each: F) -> Result<()> {
        unsafe extern "C" fn row<F: FnMut(&[u8])>(
            each: abi::Handle,
            bytes: abi::Bytes,
            _: abi::Slice<u16>,
        ) -> abi::Status {
            callbacks::catch(|| {
                unsafe { (*each.cast::<F>())(bytes.get()) };
                abi::OK
            })
        }
        let world = self.world.as_ref().context("unopened native world")?;
        let rows = abi::Rows {
            ctx: std::ptr::from_mut(&mut each).cast(),
            row: row::<F>,
        };
        self.check_read(unsafe { (world.rules.scan)(world.handle, all(id), rows) })
    }

    /// After a panic no call may use the rules again.
    fn check_read(&self, status: abi::Status) -> Result<()> {
        if status == abi::PANIC {
            self.query_panic.set(true);
        }
        ensure!(status == abi::OK, "cannot read a live table ({status})");
        Ok(())
    }
}
