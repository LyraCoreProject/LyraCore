use super::super::Writer;
use super::super::idle::tests::Work;
use super::*;
use crate::client::DurableOffsetSupply;
use crate::host::NoSuchModule;
use crate::subscription::row_list_builder_pool::BsatnRowListBuilderPool;
use spacetimedb_client_api_messages::websocket::common::RowListLen;
use spacetimedb_durability::{DurableOffset, TxOffset};
use std::sync::atomic::Ordering::Relaxed;
use tokio::sync::watch;

struct Disk(watch::Receiver<Option<TxOffset>>);

impl DurableOffsetSupply for Disk {
    fn durable_offset(&mut self) -> Result<Option<DurableOffset>, NoSuchModule> {
        Ok(Some(self.0.clone().into()))
    }
}

struct Reader<'a> {
    shard: &'a Shard,
    sender: Arc<ClientConnectionSender>,
    rx: ClientConnectionReceiver,
    disk: watch::Sender<Option<TxOffset>>,
}

impl<'a> Reader<'a> {
    fn new(shard: &'a Shard) -> Self {
        let _entered = shard.runtime.enter();
        let (disk, offset) = watch::channel(Some(u64::MAX));
        let config = ClientConfig {
            version: WsVersion::V2,
            confirmed_reads: true,
            ..ClientConfig::for_test()
        };
        let (sender, rx) = ClientConnectionSender::dummy_with_channel(
            ClientActorId::for_test(Identity::ZERO),
            config,
            Disk(offset),
        );
        Self {
            shard,
            sender: Arc::new(sender),
            rx,
            disk,
        }
    }

    fn next(&mut self) -> Result<v2::ServerMessage> {
        self.shard.runtime.block_on(async {
            let msg = timeout(Duration::from_secs(5), self.rx.recv()).await?;
            let Some(OutboundMessage::V2(msg)) = msg else {
                panic!("{msg:?}")
            };
            Ok(msg)
        })
    }

    fn subscribe(&mut self, sql: &str) -> Result<v2::QueryRows> {
        self.shard
            .runtime
            .block_on(self.shard.host.call_view_add_v2_subscription(
                self.sender.clone(),
                AuthCtx::for_current(Identity::ZERO),
                v2::Subscribe {
                    request_id: 1,
                    query_set_id: v2::QuerySetId::new(1),
                    query_strings: [sql.into()].into(),
                },
                Instant::now(),
            ))?;
        let msg = self.next()?;
        let v2::ServerMessage::SubscribeApplied(applied) = msg else {
            panic!("{msg:?}")
        };
        Ok(applied.rows)
    }

    fn unsubscribe(&mut self) -> Result<v2::QueryRows> {
        self.shard
            .runtime
            .block_on(self.shard.host.call_view_remove_v2_subscription(
                self.sender.clone(),
                AuthCtx::for_current(Identity::ZERO),
                v2::Unsubscribe {
                    request_id: 2,
                    query_set_id: v2::QuerySetId::new(1),
                    flags: v2::UnsubscribeFlags::SendDroppedRows,
                },
                Instant::now(),
            ))?;
        let msg = self.next()?;
        let v2::ServerMessage::UnsubscribeApplied(applied) = msg else {
            panic!("{msg:?}")
        };
        Ok(applied.rows.unwrap())
    }

    fn one_off(&mut self, sql: &str) -> Result<v2::QueryRows> {
        self.shard
            .runtime
            .block_on(self.shard.host.one_off_query_v2(
                AuthCtx::for_current(Identity::ZERO),
                sql.into(),
                self.sender.clone(),
                3,
                Instant::now(),
                BsatnRowListBuilderPool::new(),
            ))?;
        let msg = self.next()?;
        let v2::ServerMessage::OneOffQueryResult(answer) = msg else {
            panic!("{msg:?}")
        };
        Ok(answer.result.unwrap())
    }

    fn change(&mut self, table: &str, old: Option<u32>, new: Option<u32>) -> Result<()> {
        let msg = self.next()?;
        let v2::ServerMessage::TransactionUpdate(update) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(update.query_sets.len(), 1);
        let [changed] = &update.query_sets[0].tables[..] else {
            panic!("{update:?}")
        };
        assert_eq!(&changed.table_name[..], table);
        let [v2::TableUpdateRows::PersistentTable(rows)] = &changed.rows[..] else {
            panic!("{changed:?}")
        };
        for (actual, expected) in [(&rows.deletes, old), (&rows.inserts, new)] {
            assert_eq!(actual.get(0).map(|v| v.to_vec()), expected.map(encoded));
            assert!(actual.get(1).is_none());
        }
        Ok(())
    }
}

fn encoded(value: u32) -> Vec<u8> {
    bsatn::to_vec(&(7u64, value)).unwrap()
}

fn initial(rows: v2::QueryRows, table: &str, value: u32) {
    let [result] = &rows.tables[..] else {
        panic!("{rows:?}")
    };
    assert_eq!(&result.table[..], table);
    assert_eq!(result.rows.get(0).unwrap().as_ref(), encoded(value));
    assert!(result.rows.get(1).is_none());
}

#[test]
#[ignore = "requires native-module cdylib"]
fn subscriptions_follow_sql_and_reducer_commits() -> Result<()> {
    for (table, open) in [
        ("volatile_live", Shard::new as fn() -> _),
        ("saved", Shard::new),
        ("volatile_fact", Shard::with_home),
    ] {
        let shard = open()?;
        shard.call("put", Some(11))?;
        let mut reader = Reader::new(&shard);
        initial(
            reader.subscribe(&format!("SELECT * FROM {table}"))?,
            table,
            11,
        );
        shard.call("put", Some(15))?;
        reader.change(table, Some(11), Some(15))?;
        assert!(
            shard
                .sql(&format!(
                    "INSERT INTO {table} (id,value) VALUES (4,7),(7,12)"
                ))
                .is_err()
        );
        shard.sql(&format!("UPDATE {table} SET value = 16 WHERE id = 7"))?;
        reader.change(table, Some(15), Some(16))?;
        shard.sql(&format!("DELETE FROM {table} WHERE id = 7"))?;
        reader.change(table, Some(16), None)?;
        shard.sql(&format!("INSERT INTO {table} (id,value) VALUES (7, 22)"))?;
        reader.change(table, None, Some(22))?;
        initial(reader.unsubscribe()?, table, 22);
        shard.call("put", Some(25))?;
        shard.no_event(&mut reader.rx);
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn mixed_join_reads_both_bases_and_both_deltas() -> Result<()> {
    for (table, other, open) in [
        ("saved", "volatile_live", Shard::new as fn() -> _),
        ("volatile_live", "saved", Shard::new),
        ("saved", "volatile_fact", Shard::with_home),
        ("volatile_fact", "saved", Shard::with_home),
    ] {
        let shard = open()?;
        shard.call("put", Some(11))?;
        let mut reader = Reader::new(&shard);
        let sql =
            format!("SELECT a.* FROM {table} a JOIN {other} b ON a.id = b.id WHERE b.value = 11");
        initial(reader.subscribe(&sql)?, table, 11);
        shard.sql(&format!("UPDATE {table} SET value = 42 WHERE id = 7"))?;
        reader.change(table, Some(11), Some(42))?;
        shard.sql(&format!("DELETE FROM {other} WHERE id = 7"))?;
        reader.change(table, Some(42), None)?;
        shard.call("put", Some(11))?;
        reader.change(table, None, Some(11))?;
        assert!(shard.call("fail", None).is_err());
        shard.no_event(&mut reader.rx);
    }
    Ok(())
}

#[test]
#[ignore = "requires home cdylib"]
fn a_reader_hears_what_a_home_cleared_and_nothing_after_a_panic_in_it() -> Result<()> {
    let table = "volatile_fact";
    let shard = Shard::with_home()?;
    shard.call("put", Some(11))?;
    let mut reader = Reader::new(&shard);
    initial(reader.subscribe("SELECT * FROM volatile_fact")?, table, 11);
    shard.call("clear", None)?;
    reader.change(table, Some(11), None)?;
    shard.call("put", Some(12))?;
    reader.change(table, None, Some(12))?;
    // The home panics when it tells about this value.
    assert!(shard.call("put", Some(13)).is_err());
    assert_eq!(shard.engine_rows("saved"), [encoded(12)]);
    assert!(shard.call("put", Some(12)).is_err());
    shard.no_event(&mut reader.rx);
    Ok(())
}

#[test]
#[ignore = "requires home cdylib"]
fn sql_that_makes_a_home_panic_ends_the_writer() -> Result<()> {
    let shard = Shard::with_home()?;
    // The home panics when it shows this value as a row.
    shard.call("put", Some(14))?;
    assert!(shard.sql("SELECT * FROM volatile_fact").is_err());
    assert!(shard.call("put", Some(14)).is_err());
    Ok(())
}

pub(super) fn subscribe_and_delete_all(shard: &Shard, count: usize) -> Result<()> {
    let mut reader = Reader::new(shard);
    let rows = reader.subscribe("SELECT * FROM volatile_live")?;
    let [table] = &rows.tables[..] else {
        panic!("expected one table")
    };
    assert_eq!(table.rows.len(), count);
    let delete = shard.sql("DELETE FROM volatile_live")?;
    assert_eq!(delete.metrics.rows_deleted, count as u64);
    let v2::ServerMessage::TransactionUpdate(update) = reader.next()? else {
        panic!("expected a delete update")
    };
    let [v2::TableUpdateRows::PersistentTable(rows)] = &update.query_sets[0].tables[0].rows[..]
    else {
        panic!("expected persistent rows")
    };
    assert_eq!(rows.deletes.len(), count);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn one_off_queries_only_need_the_writer_for_live_rows() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(37))?;
    shard.sql("INSERT INTO ordinary (id, value) VALUES (7, 37)")?;
    let mut reader = Reader::new(&shard);
    let mut query = |sql: &str, table: &str| -> Result<()> {
        initial(reader.one_off(sql)?, table, 37);
        Ok(())
    };
    let (busy, decision) = std::sync::mpsc::channel();
    let writer = shard.actor.run_last(decision, |_| ());
    shard.runtime.block_on(writer)?;
    query("SELECT * FROM saved", "saved")?;
    query(
        "SELECT s.* FROM saved s JOIN ordinary volatile_live ON s.id = volatile_live.id",
        "saved",
    )?;
    drop(busy);
    query("SELECT * FROM volatile_live", "volatile_live")?;
    query(
        "SELECT s.* FROM saved s JOIN volatile_live l ON s.id = l.id",
        "saved",
    )
}

#[test]
#[ignore = "requires native-module cdylib"]
fn jobs_without_a_reducer_give_the_other_work_away_first() -> Result<()> {
    const LIVE: &str = "SELECT * FROM volatile_live";
    let shard = Shard::new()?;
    let mut reader = Reader::new(&shard);
    let work = Arc::new(Work::default());
    shard.host.share_writer(work.clone());
    let handed_over = || work.handed_over.swap(0, Relaxed);
    shard.sql(LIVE)?;
    assert_eq!(handed_over(), 1, "SQL");
    reader.one_off(LIVE)?;
    assert_eq!(handed_over(), 1, "a one-off query");
    reader.subscribe(LIVE)?;
    assert_eq!(handed_over(), 1, "a subscription");
    let timers = |writer: &mut Writer| writer.native_instance().live_timers().map(drop);
    shard.runtime.block_on(shard.actor.run(timers))??;
    assert_eq!(handed_over(), 1, "the timers of a start");
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn confirmed_events_wait_in_order_without_new_live_offsets() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(19))?;
    let mut reader = Reader::new(&shard);
    assert!(
        reader
            .subscribe("SELECT * FROM volatile_notice")?
            .tables
            .is_empty()
    );
    let offset = || -> Result<u64> {
        Ok(shard
            .runtime
            .block_on(shard.sql("SELECT COUNT(*) AS n FROM saved")?.tx_offset)?)
    };
    let before = offset()?;
    reader.disk.send(Some(before))?;
    shard.call("put", Some(20))?;
    let committed = offset()?;
    assert!(committed > before);
    assert!(shard.call("fail", None).is_err());
    shard.call("notices", None)?;
    assert_eq!(offset()?, committed);
    shard.no_event(&mut reader.rx);
    reader.disk.send(Some(committed))?;
    shard.event(&mut reader.rx, 20)?;
    let msg = reader.next()?;
    let v2::ServerMessage::TransactionUpdate(update) = msg else {
        panic!("{msg:?}")
    };
    let [v2::TableUpdateRows::EventTable(rows)] = &update.query_sets[0].tables[0].rows[..] else {
        panic!("{update:?}")
    };
    for (i, value) in [41u32, 7, 41, 12].into_iter().enumerate() {
        assert_eq!(rows.events.get(i).unwrap().as_ref(), value.to_le_bytes());
    }
    assert!(rows.events.get(4).is_none());
    shard.sql("INSERT INTO volatile_notice (value) VALUES (26)")?;
    assert_eq!(offset()?, committed);
    shard.event(&mut reader.rx, 26)?;
    shard.no_event(&mut reader.rx);
    Ok(())
}
