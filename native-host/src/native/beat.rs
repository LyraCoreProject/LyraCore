//! Moves of a busy Shard wait for each other and run back to back, in a beat.
//! `docs/adr/0006-relay-motion-in-the-native-host.md` gives the rules.
use super::Writer;
use crate::util::jobs::SingleThreadedExecutor;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// With fewer moves a second a beat has one move or two, so waiting would gain nothing.
const BUSY_MOVES: u32 = 100;
/// More moves than this gain little more, and hold up the calls behind them.
const FULL_BEAT: usize = 32;

/// Tells the caller of a move its result, after the last move of the beat.
pub(super) type Answer = Box<dyn FnOnce() + Send>;
pub(super) type Move = Box<dyn FnOnce(&mut Writer) -> Answer + Send>;

/// The way to the writer. Whatever goes there first sends the moves that wait, so the order stays.
#[cfg_attr(test, derive(Clone))]
pub(super) struct Jobs {
    executor: SingleThreadedExecutor<Writer>,
    waiting: Arc<Mutex<Waiting>>,
}

struct Waiting {
    moves: Vec<Move>,
    /// None if this Host runs no Beats.
    pace: Option<Pace>,
    paused: bool,
}

impl Jobs {
    pub(super) fn new(executor: SingleThreadedExecutor<Writer>) -> Self {
        let on = std::env::var_os("LYRACORE_BEAT").is_some_and(|value| value == "1");
        let waiting = Waiting {
            moves: Vec::new(),
            pace: on.then(|| Pace::new(Instant::now())),
            paused: false,
        };
        Self {
            executor,
            waiting: Arc::new(Mutex::new(waiting)),
        }
    }

    pub(super) fn executor(&self) -> &SingleThreadedExecutor<Writer> {
        self.run_waiting();
        &self.executor
    }

    /// Returns whether moves wait on this Shard now.
    pub(super) fn run_waiting(&self) -> bool {
        let mut waiting = self.waiting.lock();
        waiting.run(&self.executor);
        waiting.busy(0)
    }

    /// Counts a move. Returns whether it has to wait.
    pub(super) fn moves_wait(&self) -> bool {
        self.waiting.lock().busy(1)
    }

    pub(super) fn add(&self, next: Move) {
        let mut waiting = self.waiting.lock();
        waiting.moves.push(next);
        if waiting.paused || waiting.moves.len() == FULL_BEAT {
            waiting.run(&self.executor);
        }
    }

    /// No move waits from now on, until the caller uses the result.
    pub(super) fn pause(&self) -> impl FnOnce() + Send + use<> {
        let mut waiting = self.waiting.lock();
        waiting.run(&self.executor);
        waiting.paused = true;
        let waiting = self.waiting.clone();
        move || waiting.lock().paused = false
    }

    #[cfg(test)]
    pub(super) fn keep_busy(&self) {
        let mut waiting = self.waiting.lock();
        waiting.pace = Some(Pace {
            since: Instant::now() + Duration::from_secs(3600),
            moves: 0,
            busy: true,
        });
    }
}

impl Waiting {
    fn busy(&mut self, moves: u32) -> bool {
        let now = Instant::now();
        let busy = self.pace.as_mut().is_some_and(|pace| pace.busy(now, moves));
        busy && !self.paused
    }

    fn run(&mut self, executor: &SingleThreadedExecutor<Writer>) {
        if self.moves.is_empty() {
            return;
        }
        let moves = std::mem::take(&mut self.moves);
        executor.enqueue_sync_job(move |writer| {
            let mut answers = Vec::with_capacity(moves.len());
            let info = writer.native_info();
            info.subscriptions.join_live(|| {
                answers.extend(moves.into_iter().map(|run| run(writer)));
            });
            answers.into_iter().for_each(|answer| answer());
        });
    }
}

/// Counts the moves of each second.
struct Pace {
    since: Instant,
    moves: u32,
    busy: bool,
}

impl Pace {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            moves: 0,
            busy: false,
        }
    }

    /// Counts new moves. Returns whether the last full second had `BUSY_MOVES`.
    fn busy(&mut self, now: Instant, moves: u32) -> bool {
        let passed = now.duration_since(self.since);
        if passed >= Duration::from_secs(1) {
            self.busy = f64::from(self.moves) >= f64::from(BUSY_MOVES) * passed.as_secs_f64();
            (self.since, self.moves) = (now, 0);
        }
        self.moves += moves;
        self.busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy_at_the_end(moves: impl IntoIterator<Item = u64>) -> bool {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let count = |ms| pace.busy(start + Duration::from_millis(ms), 1);
        moves.into_iter().map(count).last().unwrap()
    }

    #[test]
    fn moves_wait_only_after_a_second_with_a_hundred_of_them() {
        assert!(!busy_at_the_end((0..1000).step_by(5)));
        assert!(busy_at_the_end((0..=1000).step_by(5)));
        assert!(!busy_at_the_end((0..=1000).step_by(20)));
    }

    #[test]
    fn moves_stop_waiting_once_few_come() {
        let few = (1005..=2100).step_by(50);
        assert!(!busy_at_the_end((0..=1000).step_by(5).chain(few)));
        let nobody = std::iter::once(60_000);
        assert!(!busy_at_the_end((0..=900).step_by(5).chain(nobody)));
    }

    #[test]
    fn a_crowd_that_stands_still_is_not_busy() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        let mut busy = |ms, moves| pace.busy(start + Duration::from_millis(ms), moves);
        assert!(!busy(500, 100));
        assert!(busy(1000, 0));
        assert!(!busy(2000, 0));
    }
}
