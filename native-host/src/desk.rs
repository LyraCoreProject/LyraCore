//! Where the world socket loop lies while nobody runs it. The World Shard's writer runs it between
//! two calls. The thread `world-sockets` takes it for a long call, under load and in a crowd.

use super::sockets::Owner;
use mio::Token;
use spacetimedb::host::native::idle::Idle;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Wake, Waker};
use std::time::Duration;
use tokio::time::Instant;

/// A call that ran this long unexpectedly gives up the loop, one to two times this late.
const LOOK: Duration = Duration::from_millis(50);
/// Percent of one core for calls and sockets together. Above it each gets its own thread.
const SPLIT_ABOVE: u128 = 50;
const JOIN_BELOW: u128 = 40;
/// Relayed packets per second. In a crowd a call would wait milliseconds for one pass of the relays.
const CROWD_ABOVE: u128 = 60_000;
const CROWD_BELOW: u128 = 20_000;
const CALM_SECONDS: u32 = 5;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Runner {
    Writer(u64),
    Helper,
}

pub(super) struct Desk {
    bell: mio::Waker,
    state: Mutex<State>,
    writer: Condvar,
    helper: Condvar,
    /// A trial changes the layout after each such time, whatever the load.
    trial: Option<Duration>,
}

struct State {
    ready: Vec<Token>,
    /// Who waits in epoll. Only then does a wake need the bell.
    asleep: Option<Runner>,
    owner: Option<Owner>,
    /// The newest writer of the World Shard. An older one never takes the loop again.
    claim: Option<u64>,
    claims: u64,
    call_waits: bool,
    parked_writers: u32,
    wanted: bool,
    lent: bool,
    split: bool,
    /// How often the writer put the loop down.
    turns: u64,
    load: Load,
}

struct Load {
    awake_since: [Instant; 2],
    busy: Duration,
    measured: Instant,
    began: Instant,
    calm: u32,
}

impl Load {
    fn slot(&mut self, runner: Runner) -> &mut Instant {
        &mut self.awake_since[usize::from(runner == Runner::Helper)]
    }

    fn pause(&mut self, runner: Runner, now: Instant) {
        let since = std::mem::replace(self.slot(runner), now);
        self.busy += now.saturating_duration_since(since);
    }

    /// Do calls and sockets get a thread each for the next second?
    fn splits(&mut self, split: bool, percent: u128, relays: u128) -> bool {
        let calm = percent < JOIN_BELOW && relays < CROWD_BELOW;
        self.calm = if calm { self.calm + 1 } else { 0 };
        if split {
            self.calm < CALM_SECONDS
        } else {
            percent > SPLIT_ABOVE || relays > CROWD_ABOVE
        }
    }
}

impl State {
    fn may_run(&self, writer: u64) -> bool {
        self.claim == Some(writer) && !self.split
    }

    fn keeps(&self, runner: Runner) -> bool {
        match runner {
            Runner::Writer(writer) => self.may_run(writer) && !self.call_waits,
            Runner::Helper => self.split || !self.wanted,
        }
    }
}

impl Desk {
    pub(super) fn new(bell: mio::Waker, trial: Option<Duration>) -> Self {
        let now = Instant::now();
        Self {
            bell,
            state: Mutex::new(State {
                ready: Vec::new(),
                asleep: None,
                owner: None,
                claim: None,
                claims: 0,
                call_waits: false,
                parked_writers: 0,
                wanted: false,
                lent: false,
                split: false,
                turns: 0,
                load: Load {
                    awake_since: [now; 2],
                    busy: Duration::ZERO,
                    measured: now,
                    began: now,
                    calm: 0,
                },
            }),
            writer: Condvar::new(),
            helper: Condvar::new(),
            trial,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        #[cfg(test)]
        if chance(8) == 0 {
            std::thread::sleep(Duration::from_micros(chance(50)));
        }
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn ring(&self) -> std::io::Result<()> {
        self.bell.wake()
    }

    fn rouse(&self, mut state: MutexGuard<'_, State>) {
        state.asleep = None;
        drop(state);
        let _ = self.bell.wake();
    }

    /// This connection has something to do in the next turn of the loop.
    pub(super) fn ready(&self, token: Token) {
        let mut state = self.state();
        state.ready.push(token);
        if state.asleep.is_some() {
            self.rouse(state);
        }
    }

    /// How long the loop may wait in epoll.
    pub(super) fn wait(&self, runner: Runner, scan: Instant) -> Duration {
        let mut state = self.state();
        if !state.ready.is_empty() || !state.keeps(runner) {
            return Duration::ZERO;
        }
        let now = Instant::now();
        state.asleep = Some(runner);
        state.load.pause(runner, now);
        scan.saturating_duration_since(now)
    }

    /// After epoll. `turn` must be empty and gets the connections of this turn.
    pub(super) fn begin(&self, runner: Runner, slept: bool, turn: &mut Vec<Token>) {
        let mut state = self.state();
        state.asleep = None;
        if slept {
            *state.load.slot(runner) = Instant::now();
        }
        std::mem::swap(&mut state.ready, turn);
    }

    /// Once a second: too much for one core or a crowd, or little enough again?
    pub(super) fn weigh(&self, runner: Runner, now: Instant, relays: u64) {
        let mut locked = self.state();
        if locked.claim.is_none() {
            return;
        }
        let state = &mut *locked;
        state.load.pause(runner, now);
        let load = &mut state.load;
        let elapsed = now.saturating_duration_since(load.measured).as_micros();
        let percent = load.busy.as_micros() * 100 / elapsed.max(1);
        let relays = u128::from(relays) * 1_000_000 / elapsed.max(1);
        load.measured = now;
        load.busy = Duration::ZERO;
        let split = match self.trial {
            Some(period) => {
                let rounds = load.began.elapsed().as_micros() / period.as_micros().max(1);
                rounds.is_multiple_of(2) || relays > CROWD_ABOVE
            }
            None => load.splits(state.split, percent, relays),
        };
        let changed = std::mem::replace(&mut state.split, split) != split;
        // A log can block for ever, and each call needs the lock.
        drop(locked);
        if changed {
            log::info!(
                "calls and world sockets take {percent} % of a core and run on {}, {relays} relays per second",
                if split { "two threads" } else { "one thread" }
            );
        }
    }

    #[cfg(test)]
    pub(super) fn split(&self, split: bool) {
        self.state().split = split;
    }

    /// Does a writer sleep in epoll while another one still has to leave?
    #[cfg(test)]
    pub(super) fn has_a_slow_writer(&self) -> bool {
        let state = self.state();
        state.parked_writers > 0 && matches!(state.asleep, Some(Runner::Writer(_)))
    }

    /// The thread `world-sockets`. It ends when the last player and the ports are gone.
    pub(super) fn help(&self, owner: Owner) {
        let mut owner = owner;
        loop {
            if !owner.turn(self, Runner::Helper) {
                return;
            }
            let mut state = self.state();
            if state.keeps(Runner::Helper) {
                continue;
            }
            state.wanted = false;
            state.load.pause(Runner::Helper, Instant::now());
            self.put_down(&mut state, owner);
            owner = self.await_loop(state);
        }
    }

    fn await_loop(&self, mut state: MutexGuard<'_, State>) -> Owner {
        let mut seen = state.turns;
        loop {
            let (next, look) = self
                .helper
                .wait_timeout_while(state, LOOK, |state| !state.lent)
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
            // Whoever wakes takes the loop if it lies here, even if the reason is gone by now.
            state.lent = false;
            let same_call = std::mem::replace(&mut seen, state.turns) == state.turns;
            if !look.timed_out() || same_call {
                if let Some(owner) = state.owner.take() {
                    *state.load.slot(Runner::Helper) = Instant::now();
                    return owner;
                }
            }
        }
    }

    /// Something changed for a writer that waits for the loop.
    fn announce(&self, state: &State) {
        if state.parked_writers > 0 {
            self.writer.notify_all();
        }
    }

    /// The runner of this turn can have been replaced meanwhile, so the next one must hear of it.
    fn put_down(&self, state: &mut State, owner: Owner) {
        state.owner = Some(owner);
        if state.split {
            self.lend(state);
        } else {
            self.announce(state);
        }
    }

    fn lend(&self, state: &mut State) {
        if state.owner.is_some() && !std::mem::replace(&mut state.lent, true) {
            self.helper.notify_one();
        }
    }

    fn call_waits(&self, writer: u64) {
        let mut state = self.state();
        if state.claim != Some(writer) {
            return;
        }
        state.call_waits = true;
        // Another writer can still be on its way out, so `parked_writers` alone says nothing about this one.
        if state.asleep == Some(Runner::Writer(writer)) {
            self.rouse(state);
        } else {
            self.announce(&state);
        }
    }

    /// Runs the loop until a call waits. Returns false if another writer took over.
    fn until_call(&self, me: u64) -> bool {
        let mut state = self.state();
        loop {
            if state.claim != Some(me) {
                return false;
            }
            if std::mem::take(&mut state.call_waits) {
                // The helper must not put the loop down while a call runs.
                state.wanted = false;
                return true;
            }
            if state.split {
                self.lend(&mut state);
            } else if let Some(mut owner) = state.owner.take() {
                drop(state);
                // A session that ends can wake a call, so an ended loop goes away without the lock.
                let owner = owner.turn(self, Runner::Writer(me)).then_some(owner);
                state = self.state();
                state.turns += 1;
                if let Some(owner) = owner {
                    self.put_down(&mut state, owner);
                }
                continue;
            } else {
                // The helper puts the loop down after its next turn.
                state.wanted = true;
            }
            state.load.pause(Runner::Writer(me), Instant::now());
            state.parked_writers += 1;
            // Each wake starts again above, because the layout can change before this thread runs.
            state = self
                .writer
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.parked_writers -= 1;
            *state.load.slot(Runner::Writer(me)) = Instant::now();
        }
    }
}

struct Call {
    desk: Arc<Desk>,
    writer: u64,
}

impl Wake for Call {
    fn wake(self: Arc<Self>) {
        self.desk.call_waits(self.writer);
    }
}

impl Idle for Desk {
    fn drive(self: Arc<Self>, mut calls: Pin<&mut dyn Future<Output = ()>>) -> bool {
        let writer = {
            let mut state = self.state();
            state.claims += 1;
            state.claim = Some(state.claims);
            state.call_waits = false;
            *state.load.slot(Runner::Writer(0)) = Instant::now();
            let writer = state.claims;
            // The replaced writer must leave now, because it hears of no more calls.
            self.writer.notify_all();
            if state.asleep.is_some() {
                self.rouse(state);
            }
            writer
        };
        let waker = Waker::from(Arc::new(Call {
            desk: self.clone(),
            writer,
        }));
        let mut cx = Context::from_waker(&waker);
        log::info!("the writer of the World Shard runs the world sockets between its calls");
        loop {
            if calls.as_mut().poll(&mut cx).is_ready() {
                let mut state = self.state();
                if state.claim == Some(writer) {
                    // The helper finds the loop at its next look.
                    state.claim = None;
                    state.wanted = false;
                }
                return true;
            }
            if !self.until_call(writer) {
                return false;
            }
        }
    }

    fn long_call(&self) {
        self.lend(&mut self.state());
    }
}

/// A random number below `end`.
#[cfg(test)]
pub(super) fn chance(end: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish() % end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crowd_splits_calls_from_sockets_and_they_join_only_after_calm_seconds() {
        /// The seconds of the changes.
        fn changes(seconds: impl IntoIterator<Item = (u128, u128)>) -> Vec<usize> {
            let now = Instant::now();
            let mut load = Load {
                awake_since: [now; 2],
                busy: Duration::ZERO,
                measured: now,
                began: now,
                calm: 0,
            };
            let mut split = false;
            let mut changes = Vec::new();
            for (second, (percent, relays)) in seconds.into_iter().enumerate() {
                let next = load.splits(split, percent, relays);
                if std::mem::replace(&mut split, next) != next {
                    changes.push(second);
                }
            }
            changes
        }
        let relays = |relays: &[u128]| changes(relays.iter().map(|relays| (20, *relays)));

        // Spread out players never split them, a crowd does at once.
        assert!(relays(&[3_600, 59_999, 60_000, 0]).is_empty());
        assert_eq!(relays(&[3_600, 176_000]), [1]);
        // Around either limit nothing changes any more.
        let near = [61_000, 59_000, 59_000, 59_000, 59_000, 59_000, 59_000];
        assert_eq!(relays(&near.repeat(9)), [0]);
        assert_eq!(
            relays(&[61_000, 19_000, 19_000, 19_000, 21_000].repeat(9)),
            [0]
        );
        // A crowd that comes and goes changes the layout at most twice in six seconds.
        assert_eq!(relays(&[176_000, 0].repeat(30)), [0]);
        let waves = [176_000, 0, 0, 0, 0, 0].repeat(3);
        assert_eq!(relays(&waves), [0, 5, 6, 11, 12, 17]);
        // Neither a crowd nor much work alone lets them join.
        assert_eq!(changes([(20, 176_000), (45, 0)].repeat(30)), [0]);
        assert_eq!(changes([(60, 0), (20, 30_000)].repeat(30)), [0]);
    }
}
