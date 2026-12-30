//! A call that saves nothing ends without a commit. Its readers must not notice.
use super::query::recorded;
use super::*;
use crate::host::native::{LiveCommit, live_commits};
use spacetimedb_datastore::{db_metrics::DB_METRICS, execution_context::WorkloadType};
use std::sync::atomic::Ordering::Acquire;
use tokio::sync::mpsc::Receiver;

/// The offset of the next commit and its one event.
fn heard(commits: &mut Receiver<LiveCommit>) -> Result<(u64, u32)> {
    let commit = commits.try_recv()?;
    let [notices] = &commit.tables[..] else {
        panic!("{} tables", commit.tables.len())
    };
    let rows: Vec<_> = notices.added.iter().collect();
    Ok((
        commit.offset,
        u32::from_le_bytes(rows.concat()[..].try_into()?),
    ))
}

impl Shard {
    /// The offset that the caller waits for before it sends the answer.
    fn answer(&self, name: &str) -> Result<u64> {
        let call = self.host.call_reducer_with_offset(
            Identity::from_byte_array([9; 32]),
            None,
            None,
            None,
            None,
            name,
            FunctionArgs::Nullary,
        );
        self.runtime
            .block_on(async { Ok(call.await?.tx_offset.await?) })
    }
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_call_that_saves_nothing_keeps_its_place_and_waits_for_no_later_commit() -> Result<()> {
    let runtime = Runtime::new()?;
    let (db, _task) = recorded(&runtime)?;
    let shard = Shard::open(db.clone(), true)?;
    let (sender, mut commits) = live_commits();
    shard.host.read_live(&["volatile_notice"], sender)?;
    // Only a commit evaluates subscriptions.
    let identity = db.database_identity();
    let commits_of = |name| {
        std::thread::sleep(Duration::from_millis(300));
        DB_METRICS
            .rdb_num_txns
            .with_label_values(&WorkloadType::Update, &identity, name, &true)
            .get()
    };
    let before = commits_of("notice");
    shard.call("put", Some(1))?;
    shard.call("notice", None)?;
    assert!(shard.call("fail", None).is_err());
    let answer = shard.answer("notice")?;
    shard.call("put", Some(2))?;
    let (first, value) = heard(&mut commits)?;
    assert_eq!((value, answer), (1, first));
    assert_eq!(heard(&mut commits)?, (first, 63));
    assert_eq!(heard(&mut commits)?, (first, 63));
    assert_eq!(heard(&mut commits)?, (first + 1, 2));
    assert!(commits.try_recv().is_err());
    shard.assert_state(2);
    assert_eq!(commits_of("notice"), before);
    // A subscription needs the commit, and the reader still hears the call once.
    let mut rx = shard.subscribe()?;
    shard.call("notice", None)?;
    shard.event(&mut rx, 63)?;
    assert_eq!(heard(&mut commits)?, (first + 1, 63));
    assert!(commits.try_recv().is_err());
    assert_eq!(commits_of("notice"), before + 1);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn the_caller_of_a_call_that_saves_nothing_still_learns_its_place() -> Result<()> {
    let shard = Shard::new()?;
    let (sender, _commits) = live_commits();
    let caller = ConnectionId::from_u128(5);
    let order = shard.host.read_live(&["volatile_notice"], sender)?;
    let last = order.register(caller);
    for place in [1, 2] {
        let call = shard.host.call_reducer(
            Identity::ZERO,
            Some(caller),
            None,
            None,
            None,
            "notice",
            FunctionArgs::Nullary,
        );
        shard.runtime.block_on(call)?.outcome.into_result()?;
        assert_eq!(last.load(Acquire), place);
    }
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_client_gets_the_answer_of_a_call_that_saves_nothing() -> Result<()> {
    let shard = Shard::new()?;
    let (client, mut rx) = shard.client();
    let answer = shard.runtime.block_on(async {
        let call = shard.host.call_reducer(
            Identity::ZERO,
            Some(client.id.connection_id),
            Some(client),
            Some(1),
            None,
            "notice",
            FunctionArgs::Nullary,
        );
        call.await?.outcome.into_result()?;
        anyhow::Ok(timeout(Duration::from_secs(5), rx.recv()).await?)
    })?;
    let Some(OutboundMessage::V2(v2::ServerMessage::ReducerResult(answer))) = answer else {
        panic!("{answer:?}")
    };
    assert_eq!(answer.request_id, 1);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_call_that_takes_its_saved_rows_back_still_saves_the_ids() -> Result<()> {
    let shard = Shard::new()?;
    let first = shard.answer("exercise")?;
    assert!(shard.engine_rows("saved").is_empty());
    assert_eq!(shard.answer("exercise")?, first + 1);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn timers_live_rows_and_undo_work_after_a_call_that_saves_nothing() -> Result<()> {
    let shard = Shard::new()?;
    shard.call("put", Some(40))?;
    shard.call("notice", None)?;
    shard.call("arm", None)?;
    let fired = Some(bsatn::to_vec(&(7u64, 41u32))?);
    let start = Instant::now();
    while shard.live_row("volatile_live") != fired && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    shard.call("notice", None)?;
    assert!(shard.call("fail", None).is_err());
    shard.call("notice", None)?;
    shard.assert_state(41);
    assert_eq!(shard.live_row("volatile_alarm"), None);
    shard.call("verify", Some(41))
}

#[test]
#[ignore = "requires home cdylib"]
fn a_home_without_a_reader_keeps_what_such_a_call_changed() -> Result<()> {
    let shard = Shard::with_home()?;
    shard.call("put", Some(11))?;
    shard.call("clear", None)?;
    assert_eq!(shard.live_row("volatile_fact"), None);
    assert!(shard.call("fail", None).is_err());
    assert_eq!(shard.live_row("volatile_fact"), None);
    assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, 11u32))?]);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn saved_rows_reopen_after_calls_that_save_nothing() -> Result<()> {
    let mut db = TestDB::durable()?;
    for value in [53, 54] {
        let shard = Shard::open(db.db.clone(), value == 53)?;
        shard.call("notice", None)?;
        shard.call("put", Some(value))?;
        let last = shard.answer("notice")?;
        drop(shard);
        db = db.reopen()?;
        assert_eq!(with_read_only(&db.db, |tx| tx.last_tx_offset()), last);
    }
    let shard = Shard::open(db.db.clone(), false)?;
    assert_eq!(shard.engine_rows("saved"), [bsatn::to_vec(&(7u64, 54u32))?]);
    Ok(())
}
