use super::Instance;
use spacetimedb_datastore::locking_tx_datastore::datastore::TxMetrics;
use spacetimedb_datastore::traits::TxData;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::size_of::SizeOf;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub(super) struct LiveSizes(HashMap<TableId, (u64, usize)>);

impl LiveSizes {
    pub(super) fn add_columns(&mut self, old: TableId, new: TableId, added: usize) {
        if let Some((rows, bytes)) = self.0.remove(&old) {
            self.0.insert(new, (rows, bytes + added * rows as usize));
        }
    }
}

impl Instance {
    pub(crate) fn report_live(&mut self, changes: &TxData, metrics: &mut TxMetrics) {
        let Some(world) = &self.world else { return };
        for (id, delta) in changes.iter_table_entries() {
            let Ok(table) = world.tables.live(id) else {
                continue;
            };
            let inserted = delta.inserts.size_of();
            let (rows, bytes) = self.live_sizes.0.entry(id).or_default();
            if !table.schema.is_event {
                *rows =
                    (*rows + delta.inserts.len() as u64).saturating_sub(delta.deletes.len() as u64);
                *bytes = (*bytes + inserted).saturating_sub(delta.deletes.size_of());
            }
            metrics.add_live_table(
                id,
                *rows,
                *bytes,
                table.schema.indexes.len(),
                delta,
                inserted,
            );
        }
    }
}
