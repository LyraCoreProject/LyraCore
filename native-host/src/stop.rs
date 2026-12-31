//! The Shard Stop: what the Host does on SIGTERM and SIGINT.
//! `docs/adr/0013-volatile-tables.md` gives the rules.

use crate::StandaloneEnv;
use anyhow::{anyhow, Context, Result};
use std::io::Write as _;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::signal::unix::{signal, Signal, SignalKind};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{timeout_at, Instant};

/// How long after the Host handles the signal it ends the process by force. `lyracore stop` waits
/// 15 seconds.
const LIMIT: Duration = Duration::from_secs(10);
/// How long the Shards have together. The rest is for the report of one that did not stop.
const SHARD_LIMIT: Duration = Duration::from_millis(9500);
/// This file lies in the data directory while the Host runs, and only a stop that saved every Shard
/// removes it. `lyracore stop` looks for it, because it cannot read the exit status of the Host.
const UNSAVED: &str = "unsaved";

unsafe extern "C" {
    /// Ends the process at once. `std::process::exit` first runs exit handlers, which can block.
    safe fn _exit(status: std::ffi::c_int) -> !;
}

/// Becomes true when the Host begins to stop.
pub(super) type Stopping = watch::Receiver<bool>;

pub(super) async fn begun(stopping: &mut Stopping) {
    // Only the end of the process drops the sender.
    let _ = stopping.wait_for(|begun| *begun).await;
}

/// The result of `action`, or nothing ever again once the Host begins to stop.
pub(super) async fn unless_begun<T>(stopping: &mut Stopping, action: impl Future<Output = T>) -> T {
    tokio::select! {
        biased;
        _ = begun(stopping) => std::future::pending().await,
        done = action => done,
    }
}

/// Returns once the Host handles both signals. Later signals change nothing, because the first one
/// already ends the process within [`LIMIT`].
pub(super) async fn on_signal(ctx: Arc<StandaloneEnv>) -> Result<Stopping> {
    let (stopping, receiver) = watch::channel(false);
    let (installed, ready) = oneshot::channel();
    let (end_at, limit) = mpsc::channel::<std::time::Instant>();
    // Until it ends the process, this thread waits for the channel and the clock and nothing else:
    // no log, no file and no lock that another part of the Host holds.
    std::thread::Builder::new()
        .name("stop-limit".into())
        .spawn(move || {
            if let Ok(end) = limit.recv() {
                std::thread::sleep(end.saturating_duration_since(std::time::Instant::now()));
                _exit(1);
            }
        })?;
    // A thread and a runtime of its own, so that nothing which blocks the Host's workers delays a stop.
    std::thread::Builder::new()
        .name("shard-stop".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let runtime = match runtime {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = installed.send(Err(error));
                    return;
                }
            };
            runtime.block_on(async move {
                let unsaved = ctx.data_dir().0.join(UNSAVED);
                // Not before the handlers: until then a signal ends the Host, and nothing is open.
                let prepared = signals().and_then(|signals| {
                    std::fs::write(&unsaved, "")?;
                    Ok(signals)
                });
                let (mut terminate, mut interrupt) = match prepared {
                    Ok(signals) => signals,
                    Err(error) => {
                        let _ = installed.send(Err(error));
                        return;
                    }
                };
                let _ = installed.send(Ok(()));
                let name = tokio::select! {
                    _ = terminate.recv() => "SIGTERM",
                    _ = interrupt.recv() => "SIGINT",
                };
                let handled = std::time::Instant::now();
                let _ = end_at.send(handled + LIMIT);
                stopping.send_replace(true);
                let (reports, reported) = mpsc::channel();
                // A log can block for ever, so only this thread writes to it. If it does, the
                // Shards still save, and the limit ends the process.
                let reporter = std::thread::Builder::new()
                    .name("stop-report".into())
                    .spawn({
                        let ctx = ctx.clone();
                        move || report(&ctx, name, reported)
                    });
                let deadline = Instant::from_std(handled + SHARD_LIMIT);
                let saved = stop_shards(&ctx, deadline, reports).await;
                if let Ok(reporter) = reporter {
                    let _ = reporter.join();
                }
                let saved = saved && std::fs::remove_file(&unsaved).is_ok();
                // Returning would wait for every thread, and a Shard that hangs never gives its
                // thread back. The databases stay open: another task that still commits to a closed
                // one ends the process before the other Shards have saved.
                std::process::exit(if saved { 0 } else { 1 });
            })
        })?;
    ready
        .await
        .context("the Shard Stop thread ended")?
        .context("cannot prepare the Shard Stop")?;
    Ok(receiver)
}

fn signals() -> std::io::Result<(Signal, Signal)> {
    Ok((
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    ))
}

/// What `HostController::stop_replica` returned for a replica.
type Stopped = (u64, Result<Option<String>>);

/// Whether every Shard saved. Each has the same time, so one that hangs takes none from the others.
async fn stop_shards(
    ctx: &StandaloneEnv,
    deadline: Instant,
    reports: mpsc::Sender<Stopped>,
) -> bool {
    let mut stops = JoinSet::new();
    for replica_id in ctx.host_controller.begin_stop() {
        let controller = ctx.host_controller.clone();
        stops.spawn(async move {
            let stopped = timeout_at(deadline, controller.stop_replica(replica_id))
                .await
                .unwrap_or_else(|_| Err(anyhow!("it took longer than {SHARD_LIMIT:?}")));
            (replica_id, stopped)
        });
    }
    let mut saved = true;
    while let Some(stopped) = stops.join_next().await {
        // Without a result the task panicked, which already ends the process.
        let Ok(stopped) = stopped else {
            saved = false;
            continue;
        };
        saved &= stopped.1.is_ok();
        let _ = reports.send(stopped);
    }
    saved
}

fn report(ctx: &StandaloneEnv, signal: &str, reported: mpsc::Receiver<Stopped>) {
    // The log of a Release goes to another folder, and `lyracore` looks for this line in the console log.
    if std::env::var_os("LYRACORE_RELEASE_LOG_DIR").is_some() {
        let _ = writeln!(
            std::io::stdout(),
            "{signal}: stopping every Shard within {LIMIT:?}"
        );
    }
    log::info!("{signal}: stopping every Shard within {LIMIT:?}");
    for (replica_id, stopped) in reported {
        match stopped {
            Ok(None) => {}
            Ok(Some(saved)) => log::info!("{saved}"),
            Err(reason) => log::error!(
                "Shard {} did not stop, so its Characters return to their last save: {reason:#}",
                shard_name(ctx, replica_id)
            ),
        }
    }
}

pub(super) fn shard_name(ctx: &StandaloneEnv, replica_id: u64) -> String {
    let name = || -> Result<String> {
        let replica = ctx
            .control_db
            .get_replica_by_id(replica_id)?
            .context("no replica")?;
        let database = ctx
            .control_db
            .get_database_by_id(replica.database_id)?
            .context("no database")?;
        let identity = database.database_identity;
        let names = ctx.control_db.spacetime_reverse_dns(&identity)?;
        Ok(match names.first() {
            Some(name) => format!("{name} ({identity})"),
            None => identity.to_string(),
        })
    };
    name().unwrap_or_else(|_| format!("with replica id {replica_id}"))
}
