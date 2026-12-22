use spacetimedb_lib::{error::ResultTest, Identity};
use spacetimedb_primitives::TableId;
use spacetimedb_sats::{AlgebraicType, ProductType};
use spacetimedb_schema::{schema::TableSchema, table_name::TableName};
use spacetimedb_table::page_pool::PagePool;

use super::datastore::{
    tests::{begin_mut_tx, commit},
    Locking,
};
use super::MutTxId;
use crate::traits::{MutTx as _, MutTxDatastore as _};

fn create_volatile_table(datastore: &Locking, tx: &mut MutTxId) -> ResultTest<TableId> {
    let columns = ProductType::from([("value", AlgebraicType::String)]);
    let mut schema = TableSchema::from_product_type(columns);
    schema.table_name = TableName::for_test("volatile_unit");
    Ok(datastore.create_table_mut_tx(tx, schema)?)
}

fn is_ephemeral(datastore: &Locking, table: TableId) -> bool {
    let state = datastore.committed_state.read();
    state.ephemeral_tables.contains(&table)
}

#[test]
fn a_dropped_volatile_table_leaves_the_ephemeral_set() -> ResultTest<()> {
    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    let table = create_volatile_table(&datastore, &mut tx)?;
    commit(&datastore, tx)?;
    assert!(is_ephemeral(&datastore, table));

    let mut tx = begin_mut_tx(&datastore);
    datastore.drop_table_mut_tx(&mut tx, table)?;
    commit(&datastore, tx)?;
    assert!(!is_ephemeral(&datastore, table));
    Ok(())
}

#[test]
fn a_rolled_back_volatile_table_leaves_the_ephemeral_set() -> ResultTest<()> {
    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    let table = create_volatile_table(&datastore, &mut tx)?;
    let state = &tx.committed_state_write_lock;
    assert!(state.ephemeral_tables.contains(&table));
    let _ = datastore.rollback_mut_tx(tx);
    assert!(!is_ephemeral(&datastore, table));
    Ok(())
}
