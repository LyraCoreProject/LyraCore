use spacetimedb_lib::{error::ResultTest, Identity};
use spacetimedb_primitives::{TableId, ViewId};
use spacetimedb_sats::{bsatn, product, AlgebraicType, ProductType};
use spacetimedb_schema::{
    schema::{TableSchema, ViewDefInfo},
    table_name::TableName,
};
use spacetimedb_table::page_pool::PagePool;

use super::datastore::{
    tests::{begin_mut_tx, commit},
    Locking,
};
use super::MutTxId;
use crate::traits::{MutTx as _, MutTxDatastore as _};

fn schema(name: &str) -> TableSchema {
    let columns = ProductType::from([("value", AlgebraicType::String)]);
    let mut schema = TableSchema::from_product_type(columns);
    schema.table_name = TableName::for_test(name);
    schema
}

fn volatile_schema() -> TableSchema {
    schema("volatile_unit")
}

fn create_volatile_table(datastore: &Locking, tx: &mut MutTxId) -> ResultTest<TableId> {
    Ok(datastore.create_table_mut_tx(tx, volatile_schema())?)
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

#[test]
fn a_view_is_not_a_volatile_table() {
    let mut schema = volatile_schema();
    assert!(schema.is_volatile());
    schema.view_info = Some(ViewDefInfo {
        view_id: ViewId(1),
        is_anonymous: true,
        params: ProductType::unit(),
    });
    assert!(!schema.is_volatile());
}

#[test]
fn a_reserved_volatile_id_rolls_back_and_needs_no_new_log_offset() -> ResultTest<()> {
    use spacetimedb_primitives::SequenceId;
    use spacetimedb_schema::schema::SequenceSchema;

    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    let mut table = TableSchema::from_product_type(ProductType::from([("id", AlgebraicType::U64)]));
    table.table_name = TableName::for_test("volatile_unit");
    let table_id = datastore.create_table_mut_tx(&mut tx, table)?;
    let sequence = datastore.create_sequence_mut_tx(
        &mut tx,
        SequenceSchema {
            sequence_id: SequenceId::SENTINEL,
            table_id,
            col_pos: 0.into(),
            sequence_name: "unit_id".into(),
            start: 1,
        },
    )?;
    commit(&datastore, tx)?;

    let mut tx = begin_mut_tx(&datastore);
    let first = tx.get_next_sequence_value(sequence)?;
    let reservation = commit(&datastore, tx)?;
    assert!(reservation.tx_offset().is_some());

    let mut tx = begin_mut_tx(&datastore);
    let second = tx.get_next_sequence_value(sequence)?;
    assert!(second > first);
    let _ = datastore.rollback_mut_tx(tx);

    let mut tx = begin_mut_tx(&datastore);
    assert_eq!(tx.get_next_sequence_value(sequence)?, second);
    let within_reservation = commit(&datastore, tx)?;
    assert!(within_reservation.tx_offset().is_none());

    // A transaction that saves nothing else can end without a commit.
    let mut tx = begin_mut_tx(&datastore);
    let third = tx.get_next_sequence_value(sequence)?;
    assert!(third > second && tx.saves_nothing());
    let (last, _) = tx.commit_nothing(|_, _| ());
    assert_eq!(Some(last), reservation.tx_offset());
    let mut tx = begin_mut_tx(&datastore);
    assert!(tx.get_next_sequence_value(sequence)? > third);
    Ok(())
}

#[test]
fn a_saved_row_that_goes_again_still_needs_a_commit() -> ResultTest<()> {
    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    let table = datastore.create_table_mut_tx(&mut tx, schema("saved"))?;
    commit(&datastore, tx)?;
    let row = bsatn::to_vec(&product!["row"])?;
    let mut tx = begin_mut_tx(&datastore);
    assert!(tx.saves_nothing());
    datastore.insert_mut_tx(&mut tx, table, &row)?;
    assert_eq!(tx.clear_table(table)?, 1);
    assert!(!tx.saves_nothing());
    Ok(())
}

#[test]
fn a_call_that_only_deletes_a_saved_row_needs_a_commit() -> ResultTest<()> {
    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    let table = datastore.create_table_mut_tx(&mut tx, schema("saved"))?;
    datastore.insert_mut_tx(&mut tx, table, &bsatn::to_vec(&product!["row"])?)?;
    commit(&datastore, tx)?;
    let mut tx = begin_mut_tx(&datastore);
    let row = datastore.iter_mut_tx(&tx, table)?.next().unwrap().pointer();
    assert_eq!(datastore.delete_mut_tx(&mut tx, table, [row]), 1);
    assert!(!tx.saves_nothing());
    Ok(())
}

#[test]
fn a_commit_marks_each_volatile_table_that_it_touched() -> ResultTest<()> {
    let datastore = Locking::bootstrap(Identity::ZERO, PagePool::new_for_test())?;
    let mut tx = begin_mut_tx(&datastore);
    // More tables than `TxData` keeps in a list.
    let mut tables = Vec::new();
    for n in 0..12 {
        let volatile = n % 3 != 0;
        let name = format!("{}_{n}", if volatile { "volatile" } else { "saved" });
        let table = datastore.create_table_mut_tx(&mut tx, schema(&name))?;
        tables.push((table, volatile));
    }
    commit(&datastore, tx)?;

    let row = bsatn::to_vec(&product!["row"])?;
    let mut undone = begin_mut_tx(&datastore);
    for &(table, _) in &tables {
        datastore.insert_mut_tx(&mut undone, table, &row)?;
    }
    let _ = datastore.rollback_mut_tx(undone);

    let no_table: &[(TableId, bool)] = &[];
    for touched in [no_table, &tables[1..2], &tables[..2], &tables] {
        let saved = touched.iter().filter(|(_, volatile)| !volatile).count();
        for clear in [false, true] {
            let mut tx = begin_mut_tx(&datastore);
            for &(table, _) in touched {
                if clear {
                    tx.clear_table(table)?;
                } else {
                    datastore.insert_mut_tx(&mut tx, table, &row)?;
                }
            }
            let data = commit(&datastore, tx)?;
            let mut marks: Vec<_> = data
                .iter_table_entries()
                .map(|(table, entry)| (table, entry.ephemeral))
                .collect();
            marks.sort();
            assert_eq!(marks, touched);
            assert_eq!(data.tx_offset().is_some(), saved > 0);
            assert_eq!(
                data.persistent_inserts().count(),
                if clear { 0 } else { saved }
            );
            assert_eq!(
                data.persistent_truncates().count(),
                if clear { saved } else { 0 }
            );
        }
    }
    Ok(())
}
