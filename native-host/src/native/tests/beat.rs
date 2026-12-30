use super::super::live_commits;
use super::*;
use crate::host::{NoSuchModule, ReducerCallError, ReducerCallResult, ReducerOutcome};
use tokio::sync::oneshot::{Receiver, error::TryRecvError};

type Answer<R> = Receiver<Result<R, NoSuchModule>>;

fn busy_shard() -> Result<Shard> {
    let shard = Shard::new()?;
    shard.actor.keep_busy();
    Ok(shard)
}

impl Shard {
    fn note(&self, seen: &Arc<parking_lot::Mutex<Vec<usize>>>, value: usize) -> Answer<()> {
        let seen = seen.clone();
        self.actor.enqueue_move(Arc::new(|| {}), move |_| {
            seen.lock().push(value);
            Ok(())
        })
    }

    fn move_by(&self, reducer: &str) -> Result<Answer<ReducerCallResult>, ReducerCallError> {
        let (caller, connection) = (Identity::ZERO, spacetimedb_lib::ConnectionId::ZERO);
        let args = FunctionArgs::Nullary;
        let answer = self.host.enqueue_move(caller, connection, reducer, args);
        answer.expect("the module is native")
    }

    fn answer<R>(&self, answer: Answer<R>) -> Result<Result<R, NoSuchModule>> {
        let answer = async { timeout(Duration::from_secs(5), answer).await };
        Ok(self.runtime.block_on(answer)??)
    }
}

fn waits<R>(answer: &mut Answer<R>) -> bool {
    std::thread::sleep(Duration::from_millis(20));
    matches!(answer.try_recv(), Err(TryRecvError::Empty))
}

#[test]
#[ignore = "requires native-module cdylib"]
fn another_call_runs_the_moves_that_wait_before_it() -> Result<()> {
    let shard = busy_shard()?;
    let seen = Arc::default();
    let first = shard.note(&seen, 1);
    let mut second = shard.note(&seen, 2);
    assert!(waits(&mut second));
    let other = seen.clone();
    shard
        .runtime
        .block_on(shard.actor.run(move |_| other.lock().push(3)))?;
    shard.answer(first)??;
    shard.answer(second)??;
    assert_eq!(*seen.lock(), [1, 2, 3]);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_move_does_not_wait_while_few_come_or_the_beat_is_full() -> Result<()> {
    let seen = Arc::default();
    assert!(!Shard::new()?.host.moves_wait());
    let shard = busy_shard()?;
    assert!(shard.host.moves_wait());
    let answers: Vec<_> = (1..=32).map(|n| shard.note(&seen, n)).collect();
    for answer in answers {
        shard.answer(answer)??;
    }
    assert!(seen.lock().iter().copied().eq(1..=32));
    assert!(waits(&mut shard.note(&seen, 33)));
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn no_move_waits_for_a_writer_that_a_publish_pauses() -> Result<()> {
    let shard = busy_shard()?;
    let seen = Arc::default();
    let before = shard.note(&seen, 1);
    let paused = shard.runtime.block_on(shard.actor.pause())?;
    shard.answer(before)??;
    let during = shard.note(&seen, 2);
    drop(paused);
    shard.answer(during)??;
    let mut after = shard.note(&seen, 3);
    assert!(waits(&mut after));
    let retire = shard.runtime.block_on(shard.actor.pause())?;
    shard.answer(after)??;
    let late = shard.note(&seen, 4);
    retire.send(())?;
    assert!(shard.answer(late)?.is_err());
    assert_eq!(*seen.lock(), [1, 2, 3]);
    Ok(())
}

#[test]
#[ignore = "requires native-module cdylib"]
fn a_beat_commits_and_undoes_each_move_alone_and_sends_the_commits_in_one_piece() -> Result<()> {
    let shard = busy_shard()?;
    let (sender, mut commits) = live_commits();
    shard.host.read_live(&["volatile_notice"], sender)?;
    let answers = ["notice", "fail", "notice"].map(|name| shard.move_by(name));
    assert!(shard.host.run_waiting_moves());
    let mut committed = Vec::new();
    for answer in answers {
        let outcome = shard.answer(answer?)??.outcome;
        committed.push(matches!(outcome, ReducerOutcome::Committed));
    }
    assert_eq!(committed, [true, false, true]);
    let beat = commits.try_recv()?;
    assert_eq!(beat.caller, None);
    assert_eq!(beat.commits.len(), 2);
    shard.call("notice", None)?;
    assert_eq!(commits.try_recv()?.commits.len(), 1);
    assert!(!Shard::new()?.host.run_waiting_moves());
    Ok(())
}
