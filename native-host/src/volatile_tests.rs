use std::sync::Arc;

use spacetimedb_datastore::traits::TxData;
use spacetimedb_lib::error::ResultTest;
use spacetimedb_primitives::TableId;
use spacetimedb_sats::{product, AlgebraicType, ProductType, ProductValue};
use spacetimedb_schema::schema::{ColumnSchema, TableSchema};
use spacetimedb_schema::table_name::TableName;
use spacetimedb_snapshot::SnapshotRepository;
use spacetimedb_table::{blob_store::BlobStore, page_pool::PagePool};

use crate::relational_db::tests_utils::{begin_mut_tx, begin_tx, insert, TestDB};

fn create_tables(stdb: &TestDB) -> ResultTest<(TableId, TableId)> {
    let schema = |name| {
        let columns = ProductType::from([("value", AlgebraicType::String)]);
        let mut schema = TableSchema::from_product_type(columns);
        schema.table_name = TableName::for_test(name);
        schema
    };
    let mut tx = begin_mut_tx(stdb);
    let volatile = stdb.create_table(&mut tx, schema("volatile_unit"))?;
    let durable = stdb.create_table(&mut tx, schema("character"))?;
    stdb.commit_tx(tx)?;
    Ok((volatile, durable))
}

fn commit(stdb: &TestDB, new_rows: &[(TableId, &str)]) -> ResultTest<Arc<TxData>> {
    let mut tx = begin_mut_tx(stdb);
    for (table, value) in new_rows {
        insert(stdb, &mut tx, *table, &product![*value])?;
    }
    let (_, tx_data, ..) = stdb.commit_tx(tx)?.expect("the transaction should commit");
    Ok(tx_data)
}

fn rows(stdb: &TestDB, table: TableId) -> Vec<ProductValue> {
    let tx = begin_tx(stdb);
    let mut rows: Vec<_> = stdb
        .iter(&tx, table)
        .expect("the table should exist")
        .map(|row| row.to_product_value())
        .collect();
    rows.sort();
    rows
}

#[test]
fn a_volatile_row_stays_out_of_the_log() -> ResultTest<()> {
    let stdb = TestDB::durable_without_snapshot_repo()?;
    let (volatile, durable) = create_tables(&stdb)?;

    let both = commit(&stdb, &[(volatile, "wolf"), (durable, "gold")])?;
    assert!(both.tx_offset().is_some());
    let logged: Vec<_> = both.persistent_inserts().map(|(table, _)| table).collect();
    assert_eq!(logged, [durable]);
    let alone = commit(&stdb, &[(volatile, "bear")])?;
    assert_eq!(alone.tx_offset(), None);
    assert_eq!(rows(&stdb, volatile), [product!["bear"], product!["wolf"]]);

    let stdb = stdb.reopen()?;
    assert!(rows(&stdb, volatile).is_empty());
    assert_eq!(rows(&stdb, durable), [product!["gold"]]);
    let replayed = commit(&stdb, &[(volatile, "boar")])?;
    assert_eq!(replayed.tx_offset(), None);
    assert_eq!(rows(&stdb, volatile), [product!["boar"]]);
    Ok(())
}

#[test]
fn a_volatile_row_and_its_blobs_stay_out_of_a_snapshot() -> ResultTest<()> {
    let stdb = TestDB::durable()?;
    let (volatile, durable) = create_tables(&stdb)?;
    // Values this long live in the blob store, which every table shares.
    let [shared, owned, lost] = ["shared", "owned", "lost"].map(|word| word.repeat(1024));
    commit(
        &stdb,
        &[
            (durable, shared.as_str()),
            (durable, owned.as_str()),
            (volatile, shared.as_str()),
            (volatile, lost.as_str()),
        ],
    )?;

    let path = stdb.path().expect("the database is on disk").snapshots();
    let repo = SnapshotRepository::open(path, stdb.database_identity(), 0)?;
    let offset = stdb
        .take_snapshot(&repo)?
        .expect("the snapshot should succeed");
    let snapshot = repo.read_snapshot(offset, &PagePool::new_for_test())?;
    assert!(snapshot.tables.contains_key(&durable));
    assert!(!snapshot.tables.contains_key(&volatile));
    let references = |value: &str| {
        snapshot
            .blob_store
            .iter_blobs()
            .find(|(_, _, bytes)| *bytes == value.as_bytes())
            .map(|(_, uses, _)| uses)
    };
    assert_eq!(references(&shared), Some(1));
    assert_eq!(references(&owned), Some(1));
    assert_eq!(references(&lost), None);

    let stdb = stdb.reopen()?;
    assert!(rows(&stdb, volatile).is_empty());
    assert_eq!(
        rows(&stdb, durable),
        [product![owned.as_str()], product![shared.as_str()]]
    );
    Ok(())
}

#[test]
fn a_schema_change_leaves_a_volatile_table_volatile() -> ResultTest<()> {
    let stdb = TestDB::durable_without_snapshot_repo()?;
    let (volatile, _) = create_tables(&stdb)?;
    commit(&stdb, &[(volatile, "wolf")])?;

    let mut tx = begin_mut_tx(&stdb);
    stdb.drop_table(&mut tx, volatile)?;
    let _ = stdb.rollback_mut_tx(tx);
    let restored = commit(&stdb, &[(volatile, "bear")])?;
    assert_eq!(restored.tx_offset(), None);

    // Adding a column copies the rows into a new table with a new id.
    let mut tx = begin_mut_tx(&stdb);
    let mut columns = stdb.schema_for_table_mut(&tx, volatile)?.columns().to_vec();
    columns.push(ColumnSchema::for_test(1, "level", AlgebraicType::U8));
    let widened = stdb.add_columns_to_table(&mut tx, volatile, columns, vec![1u8.into()])?;
    let (_, tx_data, ..) = stdb.commit_tx(tx)?.expect("the transaction should commit");
    assert!(tx_data.tx_offset().is_some());
    assert!(tx_data
        .persistent_inserts()
        .all(|(table, _)| table != widened));
    assert_eq!(
        rows(&stdb, widened),
        [product!["bear", 1u8], product!["wolf", 1u8]]
    );

    let stdb = stdb.reopen()?;
    assert!(rows(&stdb, widened).is_empty());
    Ok(())
}
