use super::{Instance, World};
use crate::host::native::{callbacks, tx::all};
use anyhow::{Context, Result, ensure};
use lyracore_rules_abi as abi;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::{bsatn, size_of::SizeOf};

impl Instance {
    pub(super) fn transfer(&mut self, old: &Self) -> Result<()> {
        let target = self.world.as_ref().context("unopened candidate")?;
        for (&id, table) in &target.tables.0 {
            if table.live() && !table.schema.is_event {
                ensure!(
                    target.count(id)? == 0,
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
        self.live_sizes = old.live_sizes.clone();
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
                let mut added = 0;
                for column in &def.columns[table.schema.columns.len()..] {
                    let value = column
                        .default_value
                        .as_ref()
                        .context("missing column default")?;
                    bsatn::to_writer(&mut suffix, value)?;
                    added += value.size_of();
                }
                self.live_sizes.add_columns(id, next_id, added);
            }
            bytes.clear();
            ends.clear();
            let count = source.count(id)?;
            ends.try_reserve(count.try_into()?)?;
            source
                .scan_rows(id, |row| {
                    bytes.extend_from_slice(row);
                    bytes.extend_from_slice(&suffix);
                    ends.push(bytes.len());
                    abi::OK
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

            // Compare the complete ordered stream while the table buffer is still available.
            let mut start = 0;
            let mut expected = ends.iter();
            let actual = target
                .scan_rows(next_id, |row| {
                    let Some(&end) = expected.next() else {
                        return abi::FAILURE;
                    };
                    if bytes[start..end] != *row {
                        return abi::FAILURE;
                    }
                    start = end;
                    abi::OK
                })
                .with_context(|| format!("live rows changed in {name}"))?;
            ensure!(
                actual == count && target.count(next_id)? == count,
                "live rows changed in {name}"
            );
        }
        Ok(())
    }
}

impl World {
    fn count(&self, id: TableId) -> Result<u64> {
        let mut count = 0;
        let status = unsafe { (self.rules.count)(self.handle, id.0, &mut count) };
        ensure!(status == abi::OK, "cannot count live table {id} ({status})");
        Ok(count)
    }

    fn scan_rows(&self, id: TableId, f: impl FnMut(&[u8]) -> abi::Status) -> Result<u64> {
        struct Scan<F> {
            visit: F,
            count: u64,
            status: abi::Status,
        }
        unsafe extern "C" fn visit<F: FnMut(&[u8]) -> abi::Status>(
            ctx: abi::Handle,
            bytes: abi::Bytes,
            _: abi::Slice<u16>,
        ) -> abi::Status {
            let scan = unsafe { &mut *ctx.cast::<Scan<F>>() };
            if scan.status == abi::OK {
                scan.count += 1;
                scan.status = callbacks::catch(|| (scan.visit)(unsafe { bytes.get() }));
            }
            scan.status
        }
        fn rows<F: FnMut(&[u8]) -> abi::Status>(scan: &mut Scan<F>) -> abi::Rows {
            abi::Rows {
                ctx: std::ptr::from_mut(scan).cast(),
                row: visit::<F>,
            }
        }
        let mut scan = Scan {
            visit: f,
            count: 0,
            status: abi::OK,
        };
        let status = unsafe { (self.rules.scan)(self.handle, all(id), rows(&mut scan)) };
        ensure!(
            status == abi::OK && scan.status == abi::OK,
            "live scan {id} failed ({status}, {})",
            scan.status
        );
        Ok(scan.count)
    }
}
