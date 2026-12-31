//! One thread for the small jobs of all Shards: the log of changes, the schedule, the metrics and the
//! clock of WASM calls.
//!
//! When a worker of a Tokio runtime finds a task, the runtime wakes another worker to look for more. For
//! these jobs there never was more, and that was almost half of all wakes. This runtime has one worker.
//!
//! Each job hands its long work on: the disk to the pool of this runtime, and a call to the writer of its
//! Shard. So one thread serves every Shard.

use spacetimedb_runtime::{TokioHandle, TokioRuntimeBuilder};
use std::future::pending;
use std::io::Result;
use std::sync::OnceLock;
use std::thread;

static JOBS: OnceLock<TokioHandle> = OnceLock::new();

/// Starts the thread once. It runs until the process ends, so a Shard that stops can still save.
/// `on_start` runs first on this thread, and on each one that waits for the disk for it.
pub fn start(on_start: fn()) -> Result<()> {
    if JOBS.get().is_none() {
        let _ = JOBS.set(new_thread(on_start)?);
    }
    Ok(())
}

/// The runtime of the thread, or nothing in a program that never started it, such as a test.
pub fn started() -> Option<TokioHandle> {
    JOBS.get().cloned()
}

/// The runtime of the thread, or else the current one.
pub fn runtime() -> TokioHandle {
    started().unwrap_or_else(TokioHandle::current)
}

fn new_thread(on_start: fn()) -> Result<TokioHandle> {
    let runtime = TokioRuntimeBuilder::new_current_thread()
        .enable_time()
        .thread_name("jobs-disk")
        .on_thread_start(on_start)
        .build()?;
    let handle = runtime.handle().clone();
    thread::Builder::new().name("jobs".into()).spawn(move || {
        on_start();
        runtime.block_on(pending::<()>())
    })?;
    Ok(handle)
}
