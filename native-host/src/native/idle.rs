//! Other work for the thread of a Shard's writer, for the time in which no call waits.

use super::log_lines;
use crate::host::wasm_common::module_host_actor::ReducerOp;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

pub trait Idle: Send + Sync {
    /// Runs the calls, and the other work between them. Returns false if another writer took over.
    fn drive(self: Arc<Self>, calls: Pin<&mut dyn Future<Output = ()>>) -> bool;

    /// The next call can take long, so somebody else should do the other work.
    fn long_call(&self);
}

thread_local! {
    static IDLE: RefCell<Option<Arc<dyn Idle>>> = const { RefCell::new(None) };
    /// When the other work last stopped for calls.
    static STOPPED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(super) fn set(idle: Arc<dyn Idle>) {
    IDLE.set(Some(idle));
}

/// Runs the calls until their end. Returns false early if other work is there and no call waits.
pub(crate) async fn or_waits(mut calls: Pin<&mut dyn Future<Output = ()>>) -> bool {
    std::future::poll_fn(|cx| match calls.as_mut().poll(cx) {
        Poll::Ready(()) => Poll::Ready(true),
        Poll::Pending if IDLE.with_borrow(Option::is_some) => Poll::Ready(false),
        Poll::Pending => Poll::Pending,
    })
    .await
}

/// Returns whether the calls are at their end.
pub(crate) fn drive(mut calls: Pin<&mut dyn Future<Output = ()>>) -> bool {
    let Some(idle) = IDLE.with_borrow(Clone::clone) else {
        return false;
    };
    let calls = std::pin::pin!(std::future::poll_fn(move |cx| {
        STOPPED.set(Some(Instant::now()));
        log_lines::queue(false);
        let calls = calls.as_mut().poll(cx);
        log_lines::queue(true);
        calls
    }));
    // The other work logs too, and a log that blocks must not keep the calls waiting.
    log_lines::queue(true);
    let ended = idle.drive(calls);
    log_lines::queue(false);
    IDLE.set(None);
    ended
}

/// The mean time of each kind of call, to know a long one before it starts.
#[derive(Default)]
pub(super) struct Lengths(HashMap<(u32, u32), Duration>);

impl Lengths {
    pub(super) const LONG: Duration = Duration::from_millis(1);
    /// 1.12.1 has no opcode from here on. All of these are one kind, or a client could fill the table.
    const NO_OPCODE: u32 = 0x400;

    /// A message to the world counts by its opcode.
    pub(super) fn kind(op: &ReducerOp<'_>) -> (u32, u32) {
        let opcode = match op.args.get_bsatn().first_chunk() {
            Some(opcode) if &**op.name == "native_world_receive" => {
                u32::from_le_bytes(*opcode).min(Self::NO_OPCODE)
            }
            _ => 0,
        };
        (op.id.0, opcode)
    }

    /// One long call or many short ones in a row must not stop the other work.
    pub(super) fn starts(&self, kind: (u32, u32), now: Instant) {
        let mean = self.0.get(&kind).copied().unwrap_or(Duration::MAX);
        let stopped = STOPPED
            .get()
            .map(|then| now.saturating_duration_since(then));
        if mean.saturating_add(stopped.unwrap_or_default()) > Self::LONG {
            long_call();
        }
    }

    pub(super) fn ended(&mut self, kind: (u32, u32), took: Duration) {
        let mean = self.0.entry(kind).or_insert(took);
        *mean = (*mean * 7 + took) / 8;
    }
}

pub(crate) fn long_call() {
    IDLE.with_borrow(|idle| {
        if let Some(idle) = idle {
            idle.long_call();
        }
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::host::ArgsTuple;
    use spacetimedb_lib::{ConnectionId, Identity, Timestamp};
    use spacetimedb_primitives::ReducerId;
    use spacetimedb_sats::product;
    use spacetimedb_schema::reducer_name::ReducerName;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[derive(Default)]
    pub(in super::super) struct Work {
        pub(in super::super) handed_over: AtomicUsize,
    }

    impl Idle for Work {
        fn drive(self: Arc<Self>, mut calls: Pin<&mut dyn Future<Output = ()>>) -> bool {
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            while calls.as_mut().poll(&mut cx).is_pending() {}
            true
        }

        fn long_call(&self) {
            self.handed_over.fetch_add(1, Relaxed);
        }
    }

    /// How often the other work got its own thread, up to each of these calls in a row.
    fn hand_overs(lengths: Lengths, calls: &[(u32, u32)], took: Duration) -> Vec<usize> {
        let work = Arc::new(Work::default());
        set(work.clone());
        let mut seen = Vec::new();
        drive(std::pin::pin!(async {
            // The first turn of the other work.
            tokio::task::yield_now().await;
            for kind in calls {
                let start = Instant::now();
                lengths.starts(*kind, start);
                seen.push(work.handed_over.load(Relaxed));
                while start.elapsed() < took {}
            }
        }));
        seen
    }

    #[test]
    fn the_other_work_never_waits_for_a_long_call_or_for_many_short_ones() {
        const SHORT: (u32, u32) = (1, 0);
        const ROUND: (u32, u32) = (2, 0);
        const UNSEEN: (u32, u32) = (3, 0);
        let took = Duration::from_micros(100);
        let known = || {
            let mut lengths = Lengths::default();
            lengths.ended(SHORT, took);
            lengths.ended(ROUND, Duration::from_millis(7));
            lengths
        };
        assert_eq!(hand_overs(known(), &[ROUND], took), [1]);
        assert_eq!(hand_overs(known(), &[UNSEEN], took), [1]);
        // A busy computer can stop this thread between two calls.
        assert!((0..5).any(|_| hand_overs(known(), &[SHORT; 2], took) == [0, 0]));
        let row = hand_overs(known(), &[SHORT; 20], took);
        assert!(row[19] > 0, "{row:?}");
    }

    #[test]
    fn a_client_cannot_fill_the_table_with_opcodes() {
        let name = ReducerName::for_test("native_world_receive");
        let mut lengths = Lengths::default();
        for opcode in (0..0x10000).chain([u32::MAX - 1, u32::MAX]) {
            let args = ArgsTuple {
                tuple: product![opcode],
                bsatn: Default::default(),
                json: Default::default(),
            };
            let op = ReducerOp {
                id: ReducerId(7),
                name: &name,
                caller_identity: &Identity::ZERO,
                caller_connection_id: &ConnectionId::ZERO,
                timestamp: Timestamp::UNIX_EPOCH,
                args: &args,
            };
            lengths.ended(Lengths::kind(&op), Duration::from_micros(100));
        }
        assert_eq!(lengths.0.len(), 0x401);
    }
}
