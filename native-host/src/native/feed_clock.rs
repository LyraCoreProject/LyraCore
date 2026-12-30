//! Temporary diagnostic for a single synthetic World Shard. Never enable on a public Realm.
//! No packets, account names, authentication data or connection IDs are recorded.
//! The last World Session writes the records after the traffic has stopped.

use parking_lot::Mutex;
use spacetimedb_lib::ConnectionId;
use std::cell::Cell;
use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::io::{BufWriter, Write};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const LIMIT: usize = 3_000_000;
static ENABLED: AtomicBool = AtomicBool::new(false);
static PLAYERS: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
static LOG: LazyLock<Mutex<Log>> = LazyLock::new(|| Mutex::new(Log::default()));

#[derive(Default)]
struct Log {
    names: HashMap<u32, String>,
    events: Vec<(&'static str, u64, [u64; 6])>,
    dropped: u64,
}

pub fn active() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn ticket() -> u64 {
    if active() {
        NEXT.fetch_add(1, Ordering::Relaxed)
    } else {
        0
    }
}

pub fn tag(id: ConnectionId) -> u64 {
    let mut state = DefaultHasher::new();
    id.hash(&mut state);
    state.finish()
}

pub fn note(kind: &'static str, data: [u64; 6]) {
    if !active() {
        return;
    }
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let mut log = LOG.lock();
    if log.events.len() < LIMIT {
        log.events.push((kind, ns, data));
    } else {
        log.dropped += 1;
    }
}

pub struct Session;

pub fn connect(id: ConnectionId, port: u16) -> Option<Session> {
    if std::env::var("LYRACORE_FEED_CLOCK").as_deref() != Ok("1") {
        return None;
    }
    if PLAYERS.fetch_add(1, Ordering::SeqCst) == 0 {
        LOG.lock().events = Vec::with_capacity(LIMIT);
        let _ = spacetimedb_commitlog::FEED_CLOCK.set(note);
        ENABLED.store(true, Ordering::Release);
    }
    note("connect", [tag(id), port.into(), 0, 0, 0, 0]);
    Some(Session)
}

impl Drop for Session {
    fn drop(&mut self) {
        if PLAYERS.fetch_sub(1, Ordering::SeqCst) == 1 {
            ENABLED.store(false, Ordering::Release);
            let log = std::mem::take(&mut *LOG.lock());
            if let Err(error) = dump(log) {
                log::error!("writing Feed timings: {error}");
            }
        }
    }
}

fn dump(log: Log) -> std::io::Result<()> {
    let file = std::fs::File::create_new("feed-timing.part")?;
    let mut out = BufWriter::with_capacity(1024 * 1024, file);
    writeln!(out, "total\t{}\t{}", log.events.len(), log.dropped)?;
    for (id, name) in log.names {
        writeln!(out, "reducer\t{id}\t{name}")?;
    }
    for (kind, ns, [a, b, c, d, e, f]) in log.events {
        writeln!(out, "{kind}\t{ns}\t{a}\t{b}\t{c}\t{d}\t{e}\t{f}")?;
    }
    out.flush()?;
    std::fs::rename("feed-timing.part", "feed-timing.tsv")
}

// The native writer finishes a call and publishes its live changes on the same thread.
// Capture the saved writes before finish() combines the saved and live changes.
thread_local! {
    static CALL: Cell<u64> = const { Cell::new(0) };
}

pub(super) fn begin(id: u32, name: &str, caller: ConnectionId, opcode: u32) {
    if active() {
        let call = ticket();
        CALL.set(call);
        note("begin", [call, id.into(), tag(caller), opcode.into(), 0, 0]);
        LOG.lock()
            .names
            .entry(id)
            .or_insert_with(|| name.to_owned());
    }
}

pub(super) fn end() {
    note("end", [CALL.get(), 0, 0, 0, 0, 0]);
}

pub(super) fn saved(offset: Option<u64>, tables: usize, persistent: bool) {
    note(
        "saved",
        [
            CALL.get(),
            offset.unwrap_or(u64::MAX),
            tables as u64,
            u64::from(persistent),
            0,
            0,
        ],
    );
}

pub(super) fn commit(offset: u64, live: bool) -> u64 {
    let call = CALL.replace(0);
    note("commit", [call, offset, u64::from(live), 0, 0, 0]);
    call
}
