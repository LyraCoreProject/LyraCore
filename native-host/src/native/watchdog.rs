use super::Writer;
use crate::host::module_host::ModuleInfo;
use crate::{host::ReducerId, util::jobs::SingleThreadedExecutor};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use spacetimedb_engine::retention::data_disk_full;
use std::{
    collections::HashMap,
    env,
    io::{Read, Write, stderr},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    signal::unix::{SignalKind, signal},
    time::{sleep, timeout},
};

const CHILD: &str = "LYRACORE_WATCHDOG_CHILD";
const TICK: Duration = Duration::from_millis(500);
const MAX_CRASHES: u32 = 8;
/// A restart needs an Operator to correct the cause first.
pub const REFUSED: i32 = 78;
static WRITERS: Mutex<Vec<Weak<Probe>>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

pub(super) struct Probe {
    id: u64,
    shard: String,
    pub(super) info: parking_lot::RwLock<Arc<ModuleInfo>>,
    current: Arc<AtomicU32>,
    previous: Arc<AtomicBool>,
    executor: SingleThreadedExecutor<Writer>,
}

impl Probe {
    pub(super) fn register(
        shard: String,
        info: Arc<ModuleInfo>,
        current: Arc<AtomicU32>,
        executor: SingleThreadedExecutor<Writer>,
    ) -> Arc<Self> {
        let probe = Arc::new(Self {
            id: NEXT.fetch_add(1, Relaxed),
            shard,
            info: parking_lot::RwLock::new(info),
            current,
            executor,
            previous: Arc::new(AtomicBool::new(false)),
        });
        WRITERS.lock().push(Arc::downgrade(&probe));
        probe
    }
}

type Blocked = HashMap<u64, String>;

fn heartbeat() -> Blocked {
    let mut blocked = Blocked::new();
    WRITERS.lock().retain(|weak| {
        let Some(probe) = weak.upgrade() else {
            return false;
        };
        if probe.previous.swap(true, Relaxed) {
            let id = ReducerId(probe.current.load(Relaxed));
            let name = probe
                .info
                .read()
                .module_def
                .get_reducer_by_id(id)
                .map(|d| d.name.to_string())
                .unwrap_or_else(|| "writer job".into());
            blocked.insert(probe.id, format!("Shard {} blocked in {name}", probe.shard));
        } else {
            let pending = probe.previous.clone();
            probe
                .executor
                .enqueue_sync_job(move |_| pending.store(false, Relaxed));
        }
        true
    });
    blocked
}

fn respond(mut stream: UnixStream) -> Result<()> {
    loop {
        stream.read_exact(&mut [0])?;
        serde_json::to_writer(&stream, &heartbeat())?;
        stream.write_all(b"\n")?;
    }
}

async fn monitor(socket: UnixStream, limit: Duration) -> Result<()> {
    socket.set_nonblocking(true)?;
    let mut socket = BufReader::new(tokio::net::UnixStream::from_std(socket)?);
    let mut waiting = HashMap::new();
    let mut report = String::new();
    loop {
        report.clear();
        timeout(limit, async {
            socket.get_mut().write_all(b"?").await?;
            socket.read_line(&mut report).await
        })
        .await
        .context("Host stopped answering the watchdog")??;
        let blocked: Blocked = serde_json::from_str(&report)?;
        waiting.retain(|id, _| blocked.contains_key(id));
        for (id, label) in blocked {
            let since = waiting.entry(id).or_insert_with(|| Instant::now() - TICK);
            if since.elapsed() >= limit {
                bail!("{label} for at least {limit:?}");
            }
        }
        sleep(TICK).await;
    }
}

fn data_dir() -> Option<PathBuf> {
    let mut args = env::args_os();
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            return args.next().map(PathBuf::from);
        }
        if let Some(dir) = arg.to_str().and_then(|s| s.strip_prefix("--data-dir=")) {
            return Some(dir.into());
        }
    }
    None
}

async fn supervise(second: Duration) -> Result<()> {
    let limit = env::var("LYRACORE_WATCHDOG_SECONDS").map_or(Ok(120), |v| v.parse::<u64>())?;
    ensure!(limit > 0, "watchdog deadline must be positive");
    let limit = Duration::from_secs(limit);
    let mut stop = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    // The 0.1 service restarts the foreground command on every failure.
    let service_restarts = env::var_os("NOTIFY_SOCKET").is_some()
        && env::var("LYRACORE_RESTART").as_deref() != Ok("watchdog");
    let data_dir = data_dir();
    // A full disk can make eprintln! panic before the supervisor counts the crash.
    let mut log = stderr();
    let mut pause = 1;
    let mut crashes = 0;
    loop {
        let (parent, child) = UnixStream::pair()?;
        let mut process = Command::new(env::current_exe()?)
            .args(env::args_os().skip(1))
            .env(CHILD, "1")
            .stdin(Stdio::from(OwnedFd::from(child)))
            .kill_on_drop(true)
            .spawn()?;
        let pid = process.id().context("Host did not start")?;
        let started = Instant::now();
        let monitoring = monitor(parent, limit);
        tokio::pin!(monitoring);
        let status = tokio::select! {
            result = process.wait() => result?,
            error = &mut monitoring => {
                let _ = writeln!(log, "Native watchdog: Host {pid}: {:#}", error.unwrap_err());
                process.start_kill()?;
                process.wait().await?
            }
            _ = async { tokio::select! { _ = stop.recv() => (), _ = interrupt.recv() => () } } => {
                unsafe extern "C" { safe fn kill(pid: i32, sig: i32) -> i32; }
                kill(pid as i32, SignalKind::terminate().as_raw_value());
                let stopped = timeout(Duration::from_secs(12), process.wait()).await;
                // Before the Host handles signals nothing is open, and the signal itself ends it.
                let unopened = Some(SignalKind::terminate().as_raw_value());
                let saved = matches!(stopped, Ok(Ok(status))
                    if status.success() || status.signal() == unopened);
                // The Host has logged what failed. A log that nobody reads would block one more line.
                let _ = process.start_kill();
                std::process::exit(if saved { 0 } else { 1 });
            }
        };
        if status.success() {
            return Ok(());
        }
        if status.code() == Some(REFUSED) {
            std::process::exit(REFUSED);
        }
        if started.elapsed() > second * 300 {
            pause = 1;
            crashes = 0;
        }
        crashes += 1;
        if data_dir.as_deref().is_some_and(data_disk_full) {
            let _ = writeln!(log, "Native watchdog: The disk is full. Free some space.");
        }
        if service_restarts {
            let _ = writeln!(
                log,
                "Native watchdog: Host {pid} exited ({status}). The service controls restarts."
            );
            std::process::exit(1);
        }
        if crashes == MAX_CRASHES {
            let _ = writeln!(
                log,
                "Native watchdog: The Realm stopped after {crashes} crashes in a row. Host {pid} exited ({status}).\n\
                 Look above crash 1 of {crashes} in .lyracore/logs/spacetime.log. After another start, see spacetime.log.1 to spacetime.log.5.\n\
                 Run `lyracore logs --all` for the Host logs. Correct the cause, then run `lyracore start` or `systemctl --user start lyracore`."
            );
            std::process::exit(REFUSED);
        }
        let _ = writeln!(
            log,
            "Native watchdog: Host {pid} exited ({status}), restart in {pause}s (crash {crashes} of {MAX_CRASHES})"
        );
        tokio::select! {
            _ = stop.recv() => return Ok(()),
            _ = interrupt.recv() => return Ok(()),
            _ = sleep(second * pause) => {}
        }
        pause = (pause * 2).min(60);
    }
}

pub fn start() -> Result<bool> {
    if env::args_os().nth(1).as_deref() != Some("start".as_ref())
        || env::var_os("LYRACORE_RULES_DIR").is_none()
    {
        return Ok(false);
    }
    if env::var_os(CHILD).is_some() {
        let socket = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        std::thread::Builder::new()
            .name("watchdog".into())
            .spawn(move || {
                if respond(socket).is_err() {
                    // Do not leave an orphan Host running after the supervisor has gone.
                    std::process::exit(1);
                }
            })?;
        return Ok(false);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(supervise(Duration::from_secs(1)))?;
    Ok(true)
}

#[cfg(test)]
mod tests;
