use super::*;
use spacetimedb_datastore::{
    execution_context::Workload,
    locking_tx_datastore::{MutTxId, datastore::Locking, state_view::StateView},
    system_tables::ST_SEQUENCE_ID,
    traits::{IsolationLevel, MutTx, MutTxDatastore, Tx, TxData},
};
use spacetimedb_lib::{ConnectionId, Identity};
use spacetimedb_primitives::TableId;
use spacetimedb_sats::bsatn::ToBsatn;
use spacetimedb_schema::{
    reducer_name::ReducerName,
    schema::{Schema, TableSchema},
};
use spacetimedb_table::page_pool::PagePool;

pub struct Database {
    pub db: Locking,
    pub tx: Option<MutTxId>,
    pub names: BTreeMap<String, TableId>,
}

impl Database {
    pub fn new() -> Result<Self> {
        Ok(Self {
            db: Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?,
            tx: None,
            names: BTreeMap::new(),
        })
    }

    pub fn start(&mut self) {
        self.tx = Some(self.db.begin_mut_tx(
            IsolationLevel::Serializable,
            Workload::reducer_no_args(
                ReducerName::for_test("replay"),
                Identity::ZERO,
                ConnectionId::ZERO,
            ),
        ));
    }

    pub fn finish(&mut self, commit: bool) -> Result<Option<TxData>> {
        let tx = self.tx.take().unwrap();
        if !commit {
            let _ = self.db.rollback_mut_tx(tx);
            return Ok(None);
        }
        let (changes, _, tx) = self.db.commit_mut_tx_downgrade(tx, Workload::Update);
        let _ = self.db.release_tx(tx);
        Ok(Some(changes))
    }

    pub fn install(&mut self, def: &ModuleDef) -> Result<()> {
        self.start();
        let mut tables: Vec<_> = def.tables().collect();
        tables.sort_by_key(|table| &table.accessor_name);
        for table in tables {
            let schema = TableSchema::from_module_def(def, table, (), TableId::SENTINEL);
            let id = self.tx.as_mut().unwrap().create_table(schema)?;
            self.names.insert(table.accessor_name.to_string(), id);
        }
        self.finish(true)?;
        Ok(())
    }

    pub fn rows(&self, id: TableId) -> Result<Rows> {
        self.db
            .iter_mut_tx(self.tx.as_ref().unwrap(), id)?
            .map(|row| Ok(row.to_bsatn_vec()?))
            .collect()
    }

    pub fn fixture(&mut self, input: &Input) -> Result<()> {
        match input {
            Input::Call(_) => unreachable!(),
            Input::Insert { table, row } => {
                let (cols, _, _) =
                    self.db
                        .insert_mut_tx(self.tx.as_mut().unwrap(), self.names[table], row)?;
                ensure!(cols.is_empty(), "fixture row needs an explicit id");
            }
            Input::Finish { table, row } => {
                let (tx, id) = (self.tx.as_mut().unwrap(), self.names[table]);
                let mut finished = None;
                for stored in self.db.iter_mut_tx(tx, id)? {
                    if stored.to_bsatn_vec()? == *row {
                        finished = Some(stored.pointer());
                    }
                }
                ensure!(self.db.delete_mut_tx(tx, id, finished) == 1, "missing row");
            }
            Input::Restart { tables } => {
                for name in tables {
                    self.tx.as_mut().unwrap().clear_table(self.names[name])?;
                }
            }
        }
        Ok(())
    }

    pub fn complete(&mut self, result: &mut Observed) -> Result<()> {
        if let Some(delta) = self.finish(result.error.is_none())? {
            observe(
                self.names.iter().map(|(name, &id)| (name, id)),
                &delta,
                result,
            )?;
        }
        Ok(())
    }

    pub fn snapshot(&mut self) -> Result<Tables> {
        self.start();
        let mut tables = Tables::new();
        for (name, &id) in &self.names {
            if self
                .tx
                .as_ref()
                .unwrap()
                .table_row_count(id)
                .context("unknown table")?
                > 0
            {
                tables.insert(name.clone(), self.rows(id)?);
            }
        }
        check_indexes(self.tx.as_ref().unwrap(), &mut tables)?;
        self.finish(false)?;
        Ok(tables)
    }
}

pub fn observe<'a>(
    tables: impl Iterator<Item = (&'a String, TableId)>,
    delta: &TxData,
    result: &mut Observed,
) -> Result<()> {
    for (name, table) in tables {
        for (map, rows) in [
            (&mut result.inserted, delta.inserts_for_table(table)),
            (&mut result.deleted, delta.deletes_for_table(table)),
        ] {
            if let Some(rows) = rows.filter(|r| !r.is_empty()) {
                map.insert(
                    name.clone(),
                    rows.iter()
                        .map(|r| Ok(r.to_bsatn_vec()?))
                        .collect::<Result<_>>()?,
                );
            }
        }
    }
    Ok(())
}

pub fn check_indexes(tx: &MutTxId, tables: &mut Tables) -> Result<()> {
    if let Some(characters) = tables.get("game_character") {
        let index = tx
            .index_id_from_name_or_alias("game_character_guid_idx_btree")?
            .context("missing Character index")?;
        let mut found = vec![];
        for row in characters {
            for entry in tx.index_scan_point(index, &row[..8])?.2 {
                found.push(entry.to_bsatn_vec()?);
            }
        }
        ensure!(
            found == *characters,
            "Character index does not match the table"
        );
        tables.insert("game_character.guid index".into(), found);
    }
    let sequences = tx
        .iter(ST_SEQUENCE_ID)?
        .map(|r| Ok(r.to_bsatn_vec()?))
        .collect::<Result<Rows>>()?;
    tables.insert("st_sequence".into(), sequences);
    Ok(())
}
