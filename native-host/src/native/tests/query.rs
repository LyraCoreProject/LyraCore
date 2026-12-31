use super::*;
use crate::sql::execute::{SqlResult, run};
use spacetimedb_datastore::{db_metrics::DB_METRICS, execution_context::WorkloadType};
use spacetimedb_lib::ProductValue;
use spacetimedb_sats::product;

impl Shard {
    fn statement(&self, sql: &str, auth: AuthCtx, native: bool) -> Result<SqlResult> {
        let mut head = vec![];
        let result = self.runtime.block_on(run(
            self.db.clone(),
            sql.to_owned(),
            auth,
            native.then(|| self.host.subscriptions().clone()),
            native.then(|| self.host.clone()),
            &mut head,
        ))?;
        if let Some(row) = result.rows.first() {
            assert_eq!(head.len(), row.elements.len());
        }
        Ok(result)
    }

    pub(super) fn sql(&self, sql: &str) -> Result<SqlResult> {
        self.statement(sql, AuthCtx::for_current(Identity::ZERO), true)
    }

    fn rows(&self, sql: &str, native: bool) -> Result<Vec<ProductValue>> {
        let mut rows = self
            .statement(sql, AuthCtx::for_current(Identity::ZERO), native)?
            .rows;
        rows.sort();
        Ok(rows)
    }
}

#[test]
#[ignore = "requires native-module cdylib"]
fn sql_reads_reducer_writes_and_counts_work() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(42))?;
    let read = shard.sql("SELECT * FROM volatile_live WHERE id = 7")?;
    assert_eq!(read.rows, [product![7u64, 42u32]]);
    assert!(read.metrics.index_seeks > 0);
    assert!(read.metrics.rows_scanned > 0);
    assert!(read.metrics.bytes_scanned >= 12);
    assert_eq!(
        shard.sql("SELECT COUNT(*) AS n FROM volatile_live")?.rows,
        [product![1u64]]
    );
    assert!(
        shard
            .sql("SELECT * FROM volatile_live WHERE id > 7 AND id < 7")?
            .rows
            .is_empty()
    );
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn mixed_sql_matches_engine_tables() -> Result<()> {
    let native = Shard::new()?;
    let stock = Shard::new()?;
    for sql in [
        "INSERT INTO saved (id, value) VALUES (7, 21), (9, 44), (12, 55)",
        "INSERT INTO volatile_live (id, value) VALUES (7, 21), (9, 42), (15, 12)",
        "INSERT INTO volatile_live (id, value) VALUES (7, 21)",
        "SELECT * FROM volatile_live",
        "SELECT * FROM volatile_live WHERE value = 21 OR value = 42",
        "SELECT id FROM volatile_live WHERE id >= 7 AND id < 15",
        "SELECT COUNT(*) AS n FROM volatile_live WHERE value > 20",
        "SELECT COUNT(*) AS n FROM volatile_live",
        "SELECT * FROM volatile_live WHERE id = 9 LIMIT 1",
        "SELECT l.* FROM volatile_live AS l JOIN saved AS s ON l.id = s.id",
        "SELECT l.* FROM volatile_live AS l JOIN volatile_live AS r ON l.id = r.id",
        "SELECT s.* FROM saved AS s JOIN volatile_live AS l ON l.id = s.id WHERE l.value = 42",
        "SELECT s.* FROM saved AS s JOIN volatile_live AS l ON l.value = s.value",
        "UPDATE volatile_live SET id = 11 WHERE id = 9",
        "UPDATE saved SET value = 33 WHERE id = 12",
        "UPDATE volatile_live SET value = 43 WHERE value > 20",
        "DELETE FROM volatile_live WHERE id = 15",
        "DELETE FROM saved WHERE id = 7",
        "INSERT INTO volatile_live (id, value) VALUES (0, 5)",
        "SELECT * FROM volatile_live",
        "SELECT * FROM saved",
    ] {
        let expected = stock
            .rows(&sql.replace("volatile_live", "ordinary"), false)
            .map_err(|e| anyhow::anyhow!("{sql}: {e}"))?;
        assert_eq!(native.rows(sql, true)?, expected, "{sql}");
    }
    assert!(native.engine_rows("volatile_live").is_empty());
    assert_eq!(stock.engine_rows("ordinary").len(), 3);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_late_conflict_undoes_the_entire_statement() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(12))?;
    for table in ["saved", "volatile_live"] {
        assert!(
            shard
                .sql(&format!(
                    "INSERT INTO {table} (id, value) VALUES (9, 11), (7, 88)"
                ))
                .is_err()
        );
        shard.assert_state(12);
        let insert = shard.sql(&format!("INSERT INTO {table} (id, value) VALUES (9, 11)"))?;
        assert_eq!(insert.metrics.rows_inserted, 1);
        assert!(insert.metrics.bytes_written >= 12);
        assert!(shard.sql(&format!("UPDATE {table} SET id = 13")).is_err());
        let check = format!("SELECT * FROM {table}");
        assert_eq!(
            shard.rows(&check, true)?,
            [product![7u64, 12u32], product![9u64, 11u32]]
        );
        let delete = shard.sql(&format!("DELETE FROM {table} WHERE id = 9"))?;
        assert_eq!(delete.metrics.rows_deleted, 1);
        let update = shard.sql(&format!("UPDATE {table} SET value = 12 WHERE id = 7"))?;
        assert_eq!(update.metrics.rows_updated, 1);
        assert!(update.metrics.bytes_written >= 12);
        shard.assert_state(12);
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn external_edits_invalidate_remembered_rows() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(12))?;
    for table in ["saved", "volatile_live"] {
        shard.sql(&format!("UPDATE {table} SET value = 20 WHERE id = 7"))?;
        shard.call("forgot", None)?;
    }
    shard.call("verify", Some(20))?;
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn sql_keeps_permissions_special_tables_and_scan_limits() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(12))?;
    let guest = |sql: &str| shard.statement(sql, AuthCtx::new(Identity::ZERO, Identity::ONE), true);
    assert_eq!(
        guest("SELECT * FROM volatile_live")?.rows,
        [product![7u64, 12u32]]
    );
    assert!(guest("SELECT * FROM saved").is_err());
    for table in ["volatile_live", "saved"] {
        assert!(guest(&format!("DELETE FROM {table}")).is_err());
    }
    for (name, kind) in [("volatile_alarm", "scheduled"), ("outgoing", "outbox")] {
        let err = shard.sql(&format!("DELETE FROM {name}")).unwrap_err();
        assert!(err.to_string().contains(kind), "{err}");
    }
    shard.sql("INSERT INTO volatile_live (id, value) VALUES (2, 8)")?;
    shard.sql("SET row_limit = 1")?;
    let err = guest("SELECT * FROM volatile_live").unwrap_err();
    assert!(err.to_string().contains("exceeds limit"), "{err}");
    assert_eq!(
        guest("SELECT * FROM volatile_live WHERE id = 7")?
            .rows
            .len(),
        1
    );
    assert_eq!(shard.sql("SELECT * FROM volatile_live")?.rows.len(), 2);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn large_reads_subscriptions_and_deletes_cover_the_whole_table() -> Result<()> {
    use crate::host::module_host::SqlCommand;
    let shard = Shard::new()?;
    shard.call("many", None)?;
    assert_eq!(
        shard.sql("SELECT COUNT(*) AS n FROM volatile_live")?.rows,
        [product![50_000u64]]
    );
    shard.sql("INSERT INTO saved (id, value) VALUES (7, 9)")?;
    for (text, expected) in [
        ("SELECT * FROM volatile_live", 50_000),
        (
            "SELECT l.* FROM volatile_live l JOIN saved s ON l.value = s.value",
            1,
        ),
    ] {
        let mut samples = Vec::new();
        for _ in 0..11 {
            let cmd = SqlCommand {
                db: shard.db.clone(),
                sql_text: text.into(),
                auth: AuthCtx::for_current(Identity::ZERO),
                subs: Some(shard.host.subscriptions().clone()),
            };
            let (elapsed, result) = shard.runtime.block_on(shard.actor.run(move |writer| {
                let start = Instant::now();
                let result = writer.call_sql(cmd).result;
                (start.elapsed(), result)
            }))?;
            samples.push(elapsed);
            assert_eq!(result?.rows.len(), expected);
        }
        samples.sort();
        eprintln!(
            "{text}: writer median {:?}, max {:?}",
            samples[5], samples[10]
        );
    }
    assert_eq!(
        shard
            .sql("SELECT * FROM volatile_live WHERE id >= 1 LIMIT 3")?
            .rows
            .len(),
        3
    );
    assert_eq!(
        shard.sql("SELECT * FROM volatile_live LIMIT 3")?.rows.len(),
        3
    );
    let tail = shard.sql("SELECT * FROM volatile_live WHERE id >= 49998")?;
    assert_eq!(tail.rows.len(), 3);
    assert_eq!(tail.metrics.index_seeks, 1);
    assert_eq!(
        shard
            .sql("SELECT value FROM volatile_live LIMIT 3")?
            .rows
            .len(),
        3
    );
    assert_eq!(
        shard
            .sql("SELECT COUNT(*) AS n FROM volatile_live WHERE id > 49997 AND id <= 50000")?
            .rows,
        [product![3u64]]
    );
    super::subscription::subscribe_and_delete_all(&shard, 50_000)?;
    assert_eq!(
        shard.sql("SELECT COUNT(*) AS n FROM volatile_live")?.rows,
        [product![0u64]]
    );
    shard.call("put", Some(12))?;
    shard.call("verify", Some(12))
}

/// A database whose metrics a task of `runtime` records, as in a Host.
pub(super) fn recorded(
    runtime: &Runtime,
) -> Result<(Arc<RelationalDB>, spacetimedb_runtime::AbortHandle)> {
    let handle = spacetimedb_runtime::Handle::tokio(runtime.handle().clone());
    let (queue, task) = spacetimedb_engine::spawn_tx_metrics_recorder(&handle);
    let history = spacetimedb_durability::EmptyHistory::new();
    let db = TestDB::open_db(history, None, Some(queue), 0)?;
    Ok((Arc::new(db), task))
}

#[test]
#[ignore = "requires native-module cdylib"]
fn metrics_include_only_committed_live_rows() -> Result<()> {
    let runtime = Runtime::new()?;
    let (db, _task) = recorded(&runtime)?;
    let shard = Shard::open(db.clone(), true)?;
    let name = "volatile_live";
    let id = with_read_only(&db, |tx| db.table_id_from_name(tx, name).unwrap().unwrap());
    let rows =
        DB_METRICS
            .rdb_num_table_rows
            .with_label_values(&db.database_identity(), &id.0, name);
    let bytes = DB_METRICS
        .rdb_table_size
        .with_label_values(&db.database_identity(), &id.0, name);
    let wait = |expected| -> Result<()> {
        runtime.block_on(async {
            timeout(Duration::from_secs(5), async {
                while (rows.get(), bytes.get()) != expected {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
        })?;
        Ok(())
    };
    shard.call("put", Some(90))?;
    wait((1, 16))?;
    assert!(
        shard
            .sql("INSERT INTO volatile_live (id,value) VALUES (3,8),(7,55)")
            .is_err()
    );
    shard.sql("INSERT INTO volatile_live (id,value) VALUES (4,9)")?;
    wait((2, 32))?;
    shard.sql("DELETE FROM volatile_live")?;
    wait((0, 0))
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_call_counts_once_however_it_ends() -> Result<()> {
    use crate::worker_metrics::WORKER_METRICS;
    let runtime = Runtime::new()?;
    let (db, task) = recorded(&runtime)?;
    let shard = Shard::open(db.clone(), true)?;
    let identity = db.database_identity();
    drop(db);
    let calls = [
        ("put", 2, true),
        ("fail", 1, false),
        ("conflict", 1, false),
        ("bad_delta", 1, false),
        ("panic", 1, false),
    ];
    let queued = WORKER_METRICS
        .instance_queue_length_histogram
        .with_label_values(&identity);
    // Every test of this process counts for the same identity.
    let counts = || {
        let mut counts = vec![queued.get_sample_count()];
        for (name, _, committed) in calls {
            let wait = WORKER_METRICS
                .reducer_wait_time
                .with_label_values(&identity, name);
            let duration = WORKER_METRICS
                .reducer_plus_query_duration
                .with_label_values(&identity, name);
            let transactions = |committed| {
                DB_METRICS
                    .rdb_num_txns
                    .with_label_values(&WorkloadType::Reducer, &identity, name, &committed)
                    .get()
            };
            counts.extend([
                wait.get_sample_count(),
                duration.get_sample_count(),
                transactions(committed),
                transactions(!committed),
            ]);
        }
        counts
    };
    let mut expected = counts();
    // The subscription waits in the queue too.
    expected[0] += 7;
    for ((_, times, _), counts) in calls.iter().zip(expected[1..].chunks_mut(4)) {
        for count in &mut counts[..3] {
            *count += times;
        }
    }
    let mut rx = shard.subscribe()?;
    for (name, times, succeeds) in calls {
        for value in 0..times {
            let value = succeeds.then_some(value as u32);
            assert_eq!(shard.call(name, value).is_ok(), succeeds);
        }
    }
    for value in 0..2 {
        shard.event(&mut rx, value)?;
    }
    let waiting = WORKER_METRICS
        .instance_queue_length
        .with_label_values(&identity);
    assert_eq!(waiting.get(), 0);
    // A Host ends the recorder when it stops the Shard.
    task.abort();
    drop((shard, rx));
    runtime.block_on(async {
        let all = async {
            while counts() != expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let _ = timeout(Duration::from_secs(5), all).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    assert_eq!(counts(), expected);
    Ok(())
}
