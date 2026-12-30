//! One loop owns the authenticated world sockets and the Shards' Feeds. `desk.rs` says who runs it.
//! Socket readiness comes from epoll. A writer reply can also make a connection ready.

use super::desk::{Desk, Runner};
use super::{stop, Silence, SILENCE_LIMIT};
use anyhow::{bail, Context, Result};
use mio::{unix::SourceFd, Events, Interest, Poll, Token};
use spacetimedb::host::ModuleHost;
use spacetimedb_lib::Identity;
use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::task::{Context as TaskContext, Poll as Step, Wake, Waker};
use std::thread::LocalKey;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

const NOTICE: Token = Token(0);
const SCAN: Duration = Duration::from_secs(1);
/// 0 leaves the loop to its own thread.
const WRITER_SOCKETS: &str = "LYRACORE_WRITER_SOCKETS";
const IO_BURST: usize = 128;

thread_local! {
    // The owner polls one connection at a time. A long read must still leave room for a reply.
    static READS_LEFT: Cell<usize> = const { Cell::new(IO_BURST) };
    static WRITES_LEFT: Cell<usize> = const { Cell::new(IO_BURST) };
    static RELAYS: Cell<u64> = const { Cell::new(0) };
    /// When the loop has to poll the current connection or Feed again without a wake.
    static ALARM: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The Feed queued so many relayed packets in this turn of the loop.
pub(super) fn count_relays(packets: u64) {
    RELAYS.set(RELAYS.get() + packets);
}

/// Like `tokio::time::sleep`, but only for work on the loop. The loop keeps the time itself, so no other
/// thread wakes for it.
pub(super) async fn pause(time: Duration) {
    let end = Instant::now() + time;
    std::future::poll_fn(|_| {
        if Instant::now() >= end {
            return Step::Ready(());
        }
        ALARM.set(Some(ALARM.get().map_or(end, |alarm| alarm.min(end))));
        Step::Pending
    })
    .await
}

#[derive(Clone)]
pub(super) struct World {
    arrivals: mpsc::Sender<Arrival>,
    desk: Arc<Desk>,
    /// The World Shard, if its writer may run the loop.
    shard: Option<Arc<OnceLock<Identity>>>,
}

struct Arrival {
    player: Option<(Socket, Activity)>,
    work: Pin<Box<dyn Future<Output = Result<()>> + Send>>,
}

impl World {
    pub(super) fn start(stopping: stop::Stopping) -> Result<Self> {
        let shares = match std::env::var_os(WRITER_SOCKETS) {
            None => true,
            Some(value) if value == "1" => true,
            Some(value) if value == "0" => false,
            Some(value) => bail!("{WRITER_SOCKETS} is {value:?}, but only 0 and 1 are possible"),
        };
        let poll = Poll::new()?;
        let desk = Arc::new(Desk::new(mio::Waker::new(poll.registry(), NOTICE)?));
        let (arrivals, incoming) = mpsc::channel();
        let owner = Owner {
            poll,
            desk: desk.clone(),
            events: Events::with_capacity(512),
            entries: HashMap::new(),
            alarms: HashMap::new(),
            incoming,
            stopping,
            next: 1,
            turn: Vec::new(),
            relays: 0,
            scan: Instant::now() + SCAN,
        };
        let runtime = tokio::runtime::Handle::current();
        let helper = desk.clone();
        std::thread::Builder::new()
            .name("world-sockets".into())
            .spawn(move || {
                // The existing Host runtime still serves the database, logins and the Shard timers.
                let _entered = runtime.enter();
                helper.help(owner);
            })?;
        Ok(Self {
            arrivals,
            desk,
            shard: shares.then(Arc::default),
        })
    }

    /// The writer of the first Shard that a player enters gets the loop. That is the World Shard, but on a
    /// split Realm it is the Realm Shard.
    pub(super) fn offer(&self, database: Identity, module: &ModuleHost) {
        let first = self
            .shard
            .as_ref()
            .map(|shard| *shard.get_or_init(|| database));
        if first == Some(database) {
            module.share_writer(self.desk.clone());
        }
    }

    pub(super) fn enter<F>(
        &self,
        stream: TcpStream,
        silence: Silence,
        begin: impl FnOnce(Socket, Activity) -> F,
    ) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        stream.set_nonblocking(true)?;
        let socket = Socket(Arc::new(stream));
        let activity = Activity(Arc::new(Mutex::new(Deadlines {
            silence,
            partial: None,
        })));
        let work = Box::pin(begin(socket.clone(), activity.clone()));
        self.add(Arrival {
            player: Some((socket, activity)),
            work,
        })
    }

    pub(super) fn feed(
        &self,
        work: impl Future<Output = Result<()>> + Send + 'static,
    ) -> Result<()> {
        self.add(Arrival {
            player: None,
            work: Box::pin(work),
        })
    }

    fn add(&self, arrival: Arrival) -> Result<()> {
        self.arrivals
            .send(arrival)
            .map_err(|_| anyhow::anyhow!("world sockets stopped"))?;
        self.desk.ring()?;
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Activity(Arc<Mutex<Deadlines>>);

struct Deadlines {
    silence: Silence,
    partial: Option<Instant>,
}

impl Activity {
    pub(super) fn first_byte(&self) {
        self.0.lock().unwrap().partial = Some(Instant::now() + SILENCE_LIMIT);
    }

    pub(super) fn heard(&self, opcode: u32, now: Instant) {
        let mut limits = self.0.lock().unwrap();
        limits.partial = None;
        limits.silence.heard(opcode, now);
    }

    pub(super) fn sent(&self, opcode: Option<u16>, body: &[u8], now: Instant) {
        self.0.lock().unwrap().silence.sent(opcode, body, now);
    }

    fn expired(&self, now: Instant) -> bool {
        let limits = self.0.lock().unwrap();
        limits.partial.is_some_and(|end| now >= end)
            || limits.silence.deadline().is_some_and(|end| now >= end)
    }
}

// Read and write share an epoll registration. The owner polls both halves on either edge.
#[derive(Clone)]
pub(super) struct Socket(Arc<TcpStream>);

impl Socket {
    pub(super) fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
        (&*self.0).write(bytes)
    }

    #[cfg(test)]
    pub(super) fn duplicate(&self) -> TcpStream {
        self.0.try_clone().unwrap()
    }

    #[cfg(test)]
    pub(super) fn new(stream: TcpStream) -> Self {
        Self(Arc::new(stream))
    }
}

fn attempt<T>(
    cx: &TaskContext<'_>,
    left: &'static LocalKey<Cell<usize>>,
    mut operation: impl FnMut() -> io::Result<T>,
) -> Step<io::Result<T>> {
    while let Some(remaining) = left.get().checked_sub(1) {
        left.set(remaining);
        match operation() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Step::Pending,
            result => return Step::Ready(result),
        }
    }
    // The socket may still be ready, so epoll need not report another edge.
    cx.waker().wake_by_ref();
    Step::Pending
}

impl AsyncRead for Socket {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Step<io::Result<()>> {
        let count = std::task::ready!(attempt(cx, &READS_LEFT, || (&*self.0)
            .read(buf.initialize_unfilled())))?;
        buf.advance(count);
        Step::Ready(Ok(()))
    }
}

impl AsyncWrite for Socket {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        bytes: &[u8],
    ) -> Step<io::Result<usize>> {
        attempt(cx, &WRITES_LEFT, || self.try_write(bytes))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Step<io::Result<()>> {
        Step::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Step<io::Result<()>> {
        Step::Ready(self.0.shutdown(std::net::Shutdown::Write))
    }
}

struct Signal {
    desk: Arc<Desk>,
    token: Token,
    queued: AtomicBool,
}

impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        self.desk.ready(self.token);
    }
}

struct Entry {
    arrival: Arrival,
    signal: Arc<Signal>,
    waker: Waker,
}

pub(super) struct Owner {
    poll: Poll,
    events: Events,
    desk: Arc<Desk>,
    entries: HashMap<Token, Entry>,
    alarms: HashMap<Token, Instant>,
    incoming: mpsc::Receiver<Arrival>,
    stopping: stop::Stopping,
    next: usize,
    turn: Vec<Token>,
    /// Since the last scan.
    relays: u64,
    scan: Instant,
}

impl Owner {
    /// Waits for work and does it. Returns false when no player can come any more.
    pub(super) fn turn(&mut self, desk: &Desk, runner: Runner) -> bool {
        self.step(desk, runner).unwrap_or_else(|error| {
            log::error!("world socket poll failed: {error:#}");
            // After a lost edge we cannot safely resume a stream. Keep the port for new logins.
            self.entries.clear();
            self.turn.clear();
            std::thread::sleep(Duration::from_millis(100));
            true
        })
    }

    fn step(&mut self, desk: &Desk, runner: Runner) -> Result<bool> {
        let next = self.alarms.values().copied().fold(self.scan, Instant::min);
        let wait = desk.wait(runner, next);
        let polled = self.poll.poll(&mut self.events, Some(wait));
        desk.begin(runner, !wait.is_zero(), &mut self.turn);
        match polled {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => self.events.clear(),
            result => result.context("polling world sockets")?,
        }
        for event in &self.events {
            let token = event.token();
            // A reset discards unread frames, even behind a request or throttle. A FIN alone keeps them.
            if event.is_error() && !*self.stopping.borrow() {
                if self.entries.remove(&token).is_some() {
                    log::debug!(
                        "world socket {} closed after a reset or socket error",
                        token.0
                    );
                }
                continue;
            }
            if let Some(entry) = self.entries.get(&token) {
                if !entry.signal.queued.swap(true, Ordering::AcqRel) {
                    self.turn.push(token);
                }
            }
        }
        loop {
            match self.incoming.try_recv() {
                Ok(arrival) => {
                    if let Err(error) = self.register(arrival) {
                        log::error!("registering world socket: {error:#}");
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(false),
            }
        }
        let now = Instant::now();
        if now >= self.scan {
            self.scan = now + SCAN;
            desk.weigh(runner, now, std::mem::take(&mut self.relays));
            if !*self.stopping.borrow() {
                self.entries.retain(|token, entry| {
                    let expired = entry
                        .arrival
                        .player
                        .as_ref()
                        .is_some_and(|(_, activity)| activity.expired(now));
                    if expired {
                        log::debug!(
                            "world socket {} closed because the client went silent",
                            token.0
                        );
                    }
                    !expired
                });
            }
        }
        for (token, _) in self.alarms.extract_if(|_, alarm| now >= *alarm) {
            // An alarm can outlive its pause or its Feed, which costs one empty turn.
            let entry = self.entries.get(&token);
            if entry.is_some_and(|entry| !entry.signal.queued.swap(true, Ordering::AcqRel)) {
                self.turn.push(token);
            }
        }
        for token in self.turn.drain(..) {
            // A late reply or edge may belong to a socket that has closed. Tokens never repeat.
            let Some(entry) = self.entries.get_mut(&token) else {
                continue;
            };
            entry.signal.queued.swap(false, Ordering::AcqRel);
            let mut cx = TaskContext::from_waker(&entry.waker);
            READS_LEFT.set(IO_BURST);
            WRITES_LEFT.set(IO_BURST);
            let step = entry.arrival.work.as_mut().poll(&mut cx);
            if let Some(alarm) = ALARM.take() {
                self.alarms.insert(token, alarm);
            }
            match step {
                Step::Pending => continue,
                Step::Ready(Ok(())) => {}
                Step::Ready(Err(error)) => log::debug!("native world transport: {error:#}"),
            }
            self.entries.remove(&token);
        }
        self.relays += RELAYS.take();
        Ok(true)
    }

    fn register(&mut self, arrival: Arrival) -> Result<()> {
        let token = Token(self.next);
        self.next = self
            .next
            .checked_add(1)
            .context("world socket tokens exhausted")?;
        if let Some((socket, _)) = &arrival.player {
            self.poll.registry().register(
                &mut SourceFd(&socket.0.as_raw_fd()),
                token,
                Interest::READABLE | Interest::WRITABLE,
            )?;
        }
        let signal = Arc::new(Signal {
            desk: self.desk.clone(),
            token,
            queued: AtomicBool::new(true),
        });
        let waker = Waker::from(signal.clone());
        self.entries.insert(
            token,
            Entry {
                arrival,
                signal,
                waker,
            },
        );
        self.turn.push(token);
        Ok(())
    }
}

/// Give the other sockets a turn even if every frame in a flood needs only a relay.
pub(super) async fn yield_after_burst(count: &mut usize) {
    *count += 1;
    if *count == 16 {
        *count = 0;
        tokio::task::yield_now().await;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::desk;
    use super::*;
    use spacetimedb::host::native::idle::Idle;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream as Peer};
    use tokio::sync::{oneshot, watch};
    use tokio::time::timeout;

    async fn pair(listener: &TcpListener) -> (TcpStream, Peer) {
        let client = Peer::connect(listener.local_addr().unwrap()).await.unwrap();
        let server = listener.accept().await.unwrap().0.into_std().unwrap();
        (server, client)
    }

    async fn echo(world: &World, listener: &TcpListener) -> Peer {
        let (socket, client) = pair(listener).await;
        world
            .enter(socket, Silence::Queued, |mut socket, _| async move {
                let mut count = 0;
                loop {
                    let byte = socket.read_u8().await?;
                    socket.write_u8(byte).await?;
                    yield_after_burst(&mut count).await;
                }
            })
            .unwrap();
        client
    }

    #[tokio::test]
    async fn one_frame_yields_between_bursts_of_reads_and_writes() {
        const BYTES: usize = 513;
        async fn peak(
            mut byte: impl FnMut(&mut TaskContext<'_>) -> Step<io::Result<()>>,
        ) -> io::Result<usize> {
            let mut done = 0;
            let mut most = 0;
            std::future::poll_fn(|cx| {
                let start = done;
                while done < BYTES {
                    std::task::ready!(byte(cx))?;
                    done += 1;
                    most = most.max(done - start);
                }
                Step::Ready(Ok(most))
            })
            .await
        }

        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socket, mut peer) = pair(&listener).await;
        peer.write_all(&[5; BYTES]).await.unwrap();
        let (report, counts) = oneshot::channel();
        world
            .enter(socket, Silence::Queued, move |mut socket, _| async move {
                let reads =
                    peak(|cx| std::pin::pin!(socket.read_u8()).poll(cx).map_ok(|_| ())).await?;
                let writes = peak(|cx| std::pin::pin!(socket.write_u8(7)).poll(cx)).await?;
                report.send((reads, writes)).unwrap();
                Ok(())
            })
            .unwrap();
        let (reads, writes) = timeout(SCAN * 3, counts).await.unwrap().unwrap();
        assert!(
            reads <= 128 && writes <= 128,
            "{reads} reads, {writes} writes"
        );
        let mut reply = [0; BYTES];
        peer.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [7; BYTES]);
    }

    #[tokio::test]
    async fn a_blocked_write_and_a_flood_leave_room_for_300_other_sockets() {
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socket, slow) = pair(&listener).await;
        let (blocked, waiting) = oneshot::channel();
        world
            .enter(socket, Silence::Queued, move |mut socket, _| async move {
                let bytes = [1u8; 16 * 1024];
                loop {
                    match socket.try_write(&bytes) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                        result => assert!(result? > 0),
                    }
                }
                blocked.send(()).unwrap();
                loop {
                    socket.write_all(&bytes).await?;
                }
            })
            .unwrap();
        timeout(Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
        let mut flood = echo(&world, &listener).await;
        let mut clients = Vec::new();
        // Each pair needs two descriptors. Leave room under a limit of 1,024.
        for _ in 0..300 {
            clients.push(echo(&world, &listener).await);
        }
        let sending =
            tokio::spawn(async move { while flood.write_all(&[9; 4096]).await.is_ok() {} });
        timeout(Duration::from_secs(20), async {
            for (i, client) in clients.iter_mut().enumerate() {
                client.write_u8(i as u8).await.unwrap();
            }
            for (i, client) in clients.iter_mut().enumerate() {
                assert_eq!(client.read_u8().await.unwrap(), i as u8);
            }
        })
        .await
        .unwrap();
        sending.abort();
        drop(slow);
    }

    #[tokio::test]
    async fn a_reset_ends_a_throttled_session_but_a_half_close_keeps_the_unread_frames() {
        let (stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (reset, stopping) in [(true, false), (false, false), (true, true)] {
            stop.send_replace(stopping);
            let (socket, mut peer) = pair(&listener).await;
            let (paused, waiting) = oneshot::channel();
            let (resume, throttle) = oneshot::channel();
            let (report, mut done) = oneshot::channel();
            world
                .enter(socket, Silence::Queued, move |mut socket, _| async move {
                    socket.read_u8().await?;
                    paused.send(()).unwrap();
                    throttle.await?;
                    let mut frames = Vec::new();
                    socket.read_to_end(&mut frames).await?;
                    report.send(frames).unwrap();
                    Ok(())
                })
                .unwrap();
            peer.write_all(&[1; 8192]).await.unwrap();
            timeout(SCAN * 2, waiting).await.unwrap().unwrap();
            if reset {
                peer.set_linger(Some(Duration::ZERO)).unwrap();
                drop(peer);
            } else {
                peer.shutdown().await.unwrap();
            }
            if stopping {
                assert!(timeout(Duration::from_millis(100), &mut done)
                    .await
                    .is_err());
            } else if reset {
                assert!(timeout(SCAN * 2, done).await.unwrap().is_err());
            } else {
                resume.send(()).unwrap();
                assert_eq!(timeout(SCAN * 2, done).await.unwrap().unwrap(), [1; 8191]);
            }
        }
    }

    #[tokio::test]
    async fn a_peer_that_closes_or_never_drains_ends_only_its_own_write() {
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for close in [true, false] {
            let (socket, peer) = pair(&listener).await;
            let (blocked, waiting) = oneshot::channel();
            let (failed, done) = oneshot::channel();
            world
                .enter(socket, Silence::Queued, move |mut socket, _| async move {
                    let chunk = vec![0; 64 * 1024];
                    loop {
                        match socket.try_write(&chunk) {
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                            result => assert!(result? > 0),
                        }
                    }
                    blocked.send(()).unwrap();
                    loop {
                        let write = super::super::wire::write_packets(
                            &mut socket,
                            chunk.clone(),
                            None,
                            Vec::new(),
                        );
                        if let Err(error) = write.await {
                            failed.send(error).unwrap();
                            return Ok(());
                        }
                    }
                })
                .unwrap();
            timeout(SCAN * 3, waiting).await.unwrap().unwrap();
            let mut peer = Some(peer);
            if close {
                drop(peer.take());
            }
            let result = timeout(SCAN * 6, done).await.unwrap();
            if close {
                // Either the owner saw the reset first or the pending write returned an error.
                if let Ok(error) = result {
                    assert!(error.is::<io::Error>());
                }
            } else {
                assert!(result.unwrap().is::<tokio::time::error::Elapsed>());
            }
        }
        let mut peer = echo(&world, &listener).await;
        peer.write_u8(3).await.unwrap();
        assert_eq!(timeout(SCAN * 2, peer.read_u8()).await.unwrap().unwrap(), 3);
    }

    #[tokio::test]
    async fn a_wake_after_disconnect_does_not_take_the_place_of_new_input() {
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socket, mut first) = pair(&listener).await;
        let (send, saved) = oneshot::channel();
        world
            .enter(socket, Silence::Queued, move |_, _| async move {
                let old = std::future::poll_fn(|cx| Step::Ready(cx.waker().clone())).await;
                send.send(old).unwrap();
                Ok(())
            })
            .unwrap();
        let late = saved.await.unwrap();
        assert!(timeout(SCAN * 2, first.read_u8()).await.unwrap().is_err());
        let mut second = echo(&world, &listener).await;
        late.wake();
        second.write_u8(9).await.unwrap();
        assert_eq!(
            timeout(SCAN * 2, second.read_u8()).await.unwrap().unwrap(),
            9
        );
    }

    #[tokio::test]
    async fn the_last_byte_of_a_partial_frame_never_arrives_and_the_slot_is_released() {
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (socket, mut peer) = pair(&listener).await;
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let (report, refused) = oneshot::channel();
        world
            .enter(socket, Silence::Queued, move |mut socket, _| async move {
                let _permit = permit;
                let mut body = Vec::new();
                let read = super::super::wire::read_client(&mut socket, None, &mut body).await;
                report.send(read.is_err()).unwrap();
                Ok(())
            })
            .unwrap();
        assert!(slots.clone().try_acquire_owned().is_err());
        peer.write_all(&[0, 6, 1, 0, 0, 0, 9]).await.unwrap();
        peer.shutdown().await.unwrap();
        let permit = timeout(Duration::from_secs(2), slots.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(permit);
        assert!(refused.await.unwrap());
        assert!(peer.read_u8().await.is_err());
    }

    #[tokio::test]
    async fn the_scan_expires_partial_frames_and_silent_players_but_stops_for_a_shard_stop() {
        let (stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let expired = Silence::Until(Instant::now() - SCAN);
        for silence in [Silence::Queued, expired] {
            let (socket, mut peer) = pair(&listener).await;
            world
                .enter(socket, silence, |_, clock| async move {
                    if matches!(silence, Silence::Queued) {
                        clock.first_byte();
                        clock.0.lock().unwrap().partial = Some(Instant::now() - SCAN);
                    }
                    std::future::pending().await
                })
                .unwrap();
            assert!(timeout(SCAN * 3, peer.read_u8()).await.unwrap().is_err());
        }
        stop.send_replace(true);
        let (socket, mut peer) = pair(&listener).await;
        world
            .enter(socket, expired, |_, _| std::future::pending())
            .unwrap();
        assert!(timeout(SCAN * 2, peer.read_u8()).await.is_err());
    }

    type Call = Box<dyn FnOnce() + Send>;
    pub(in super::super) type Calls = tokio::sync::mpsc::UnboundedSender<Call>;

    /// Stands in for the writer of the World Shard.
    pub(in super::super) fn writer(world: &World) -> (Calls, std::thread::JoinHandle<()>) {
        let desk = world.desk.clone();
        let runtime = tokio::runtime::Handle::current();
        let (calls, mut queue) = tokio::sync::mpsc::unbounded_channel::<Call>();
        let thread = std::thread::spawn(move || {
            let _entered = runtime.enter();
            let mut work = std::pin::pin!(async {
                while let Some(call) = queue.recv().await {
                    call();
                }
            });
            if !Idle::drive(desk, work.as_mut()) {
                runtime.block_on(work);
            }
        });
        (calls, thread)
    }

    #[tokio::test]
    async fn the_loop_wakes_for_the_end_of_a_pause_on_both_threads() {
        const PAUSE: Duration = Duration::from_millis(20);
        const ROUNDS: usize = 10;
        for split in [false, true] {
            let (_stop, stopping) = watch::channel(false);
            let world = World::start(stopping).unwrap();
            let (_calls, _writer) = writer(&world);
            world.desk.split(split);
            let (report, reported) = oneshot::channel();
            let work = async move {
                let mut late = 0;
                for _ in 0..ROUNDS {
                    let start = Instant::now();
                    let first = async {
                        pause(PAUSE).await;
                        start.elapsed()
                    };
                    let (took, ()) = tokio::join!(first, pause(PAUSE * 5));
                    assert!(took >= PAUSE, "{took:?}");
                    late += usize::from(took >= PAUSE * 5);
                }
                let thread = std::thread::current().name().map(str::to_owned);
                report.send((late, thread)).unwrap();
                Ok(())
            };
            world.feed(work).unwrap();
            let (late, thread) = timeout(SCAN * 10, reported).await.unwrap().unwrap();
            assert!(
                late < ROUNDS,
                "the shorter pause always ended with the longer one"
            );
            assert_eq!(thread.as_deref() == Some("world-sockets"), split);
        }
    }

    pub(in super::super) fn change_layout(world: &World) {
        world.desk.split(desk::chance(2) == 0);
    }

    /// Each byte is a call for the writer. Its answer goes back to the client.
    async fn ask(
        world: &World,
        listener: &TcpListener,
        writer: watch::Receiver<Calls>,
        call: impl Fn(&Desk, u8) + Clone + Send + 'static,
    ) -> Peer {
        let (socket, client) = pair(listener).await;
        let desk = world.desk.clone();
        world
            .enter(socket, Silence::Queued, move |mut socket, _| async move {
                loop {
                    let byte = socket.read_u8().await?;
                    let (done, answer) = oneshot::channel();
                    let (desk, call) = (desk.clone(), call.clone());
                    let _ = writer.borrow().send(Box::new(move || {
                        call(&desk, byte);
                        let _ = done.send(byte);
                    }));
                    socket.write_u8(answer.await?).await?;
                }
            })
            .unwrap();
        client
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_wake_is_lost_while_the_loop_changes_hands() {
        const ROUNDS: usize = 1_500;
        const SHORT: u8 = 0;
        const LONG: u8 = 1;
        const SURPRISE: u8 = 2;
        fn call(desk: &Desk, byte: u8) {
            match byte {
                LONG => {
                    desk.long_call();
                    std::thread::sleep(Duration::from_millis(3));
                }
                SURPRISE => std::thread::sleep(Duration::from_millis(70)),
                _ => {}
            }
        }
        for count in [1, 2, 6] {
            let (_stop, stopping) = watch::channel(false);
            let world = World::start(stopping).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (calls, first) = writer(&world);
            let mut threads = vec![first];
            let (publish, current) = watch::channel(calls);
            let mut clients = Vec::new();
            for _ in 0..count {
                clients.push(ask(&world, &listener, current.clone(), call).await);
            }
            drop(current);
            let (mut late, mut slowest) = (0, Duration::ZERO);
            for _ in 0..ROUNDS {
                let started = Instant::now();
                let surprise = desk::chance(150) == 0;
                let change = desk::chance(count * 2) as usize;
                let mut sent = Vec::new();
                for (index, client) in clients.iter_mut().enumerate() {
                    if index == change {
                        match desk::chance(6) {
                            0 => {
                                let (calls, thread) = writer(&world);
                                publish.send_replace(calls);
                                threads.push(thread);
                            }
                            chance => world.desk.split(chance % 2 == 0),
                        }
                    }
                    let byte = match desk::chance(10) {
                        _ if surprise => SURPRISE,
                        0 => LONG,
                        _ => SHORT,
                    };
                    client.write_u8(byte).await.unwrap();
                    sent.push(byte);
                }
                // A scheduled call does not come from a socket.
                let (done, scheduled) = oneshot::channel();
                if desk::chance(3) == 0 {
                    let call = Box::new(move || done.send(()).unwrap());
                    assert!(publish.borrow().send(call).is_ok());
                    scheduled.await.unwrap();
                }
                // The round ends in silence, so only the scan can make up for a lost wake.
                for (client, byte) in clients.iter_mut().zip(sent) {
                    assert_eq!(client.read_u8().await.unwrap(), byte);
                }
                // A replaced writer still has to run the calls that come to it.
                if desk::chance(10) == 0 {
                    let (calls, thread) = writer(&world);
                    let replaced = publish.send_replace(calls);
                    threads.push(thread);
                    std::thread::sleep(Duration::from_micros(desk::chance(300)));
                    let (done, answer) = oneshot::channel();
                    let call = Box::new(move || done.send(()).unwrap());
                    assert!(replaced.send(call).is_ok());
                    answer.await.unwrap();
                }
                if !surprise {
                    late += usize::from(started.elapsed() > Duration::from_millis(40));
                    slowest = slowest.max(started.elapsed());
                }
            }
            println!("{count} clients: {late} late rounds, the slowest took {slowest:?}");
            assert!(late < ROUNDS / 300, "{late} late rounds");
            assert!(
                slowest < SCAN * 2 / 5,
                "a round waited for the scan: {slowest:?}"
            );
            drop((publish, clients));
            for thread in threads {
                thread.join().unwrap();
            }
            let mut client = echo(&world, &listener).await;
            client.write_u8(7).await.unwrap();
            assert_eq!(client.read_u8().await.unwrap(), 7);
        }
    }

    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        safe fn gettid() -> i32;
        safe fn sched_getcpu() -> i32;
        safe fn sched_setaffinity(thread: i32, size: usize, processors: &[u64; 16]) -> i32;
        safe fn sched_setscheduler(thread: i32, policy: i32, priority: &i32) -> i32;
    }

    /// Until `done` a busy thread is on the one processor of this thread, which gets only what it leaves.
    #[cfg(target_os = "linux")]
    fn slow_down(thread: i32, processor: i32, done: Arc<AtomicBool>) {
        const SCHED_IDLE: i32 = 5;
        let mut processors = [0; 16];
        processors[processor as usize / 64] = 1 << (processor % 64);
        let size = std::mem::size_of_val(&processors);
        assert_eq!(sched_setaffinity(thread, size, &processors), 0);
        assert_eq!(sched_setscheduler(thread, SCHED_IDLE, &0), 0);
        let (busy, begun) = mpsc::channel();
        std::thread::spawn(move || {
            busy.send(sched_setaffinity(0, size, &processors)).unwrap();
            while !done.load(Ordering::Relaxed) {}
        });
        assert_eq!(begun.recv().unwrap(), 0);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_call_reaches_the_new_writer_while_the_old_one_is_slow_to_leave() {
        const ROUNDS: usize = 30;
        let (mut reached, mut slowest) = (0, Duration::ZERO);
        for _ in 0..ROUNDS {
            let (_stop, stopping) = watch::channel(false);
            let world = World::start(stopping).unwrap();
            let (old, _old) = writer(&world);
            // The helper gets the loop for a long call. After it the old writer waits for the loop.
            let desk = world.desk.clone();
            let (done, ended) = oneshot::channel();
            let long = Box::new(move || {
                desk.long_call();
                std::thread::sleep(Duration::from_millis(2));
                done.send((gettid(), sched_getcpu())).unwrap();
            });
            assert!(old.send(long).is_ok());
            let (thread, processor) = ended.await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            let left = Arc::new(AtomicBool::new(false));
            slow_down(thread, processor, left.clone());
            let started = Instant::now();
            let (new, _new) = writer(&world);
            while !world.desk.has_a_slow_writer() && started.elapsed() < Duration::from_millis(20) {
                std::thread::yield_now();
            }
            reached += usize::from(world.desk.has_a_slow_writer());
            let (done, answer) = oneshot::channel();
            let started = Instant::now();
            assert!(new.send(Box::new(move || done.send(()).unwrap())).is_ok());
            answer.await.unwrap();
            slowest = slowest.max(started.elapsed());
            left.store(true, Ordering::Relaxed);
        }
        println!("{reached} of {ROUNDS} old writers were slow, the slowest call took {slowest:?}");
        assert!(
            reached > 0,
            "no old writer was slow, so this test shows nothing"
        );
        assert!(
            slowest < SCAN * 2 / 5,
            "a call waited for the scan: {slowest:?}"
        );
    }

    #[tokio::test]
    async fn the_loop_can_end_on_the_writer_while_a_session_still_calls() {
        for _ in 0..50 {
            let (_stop, stopping) = watch::channel(false);
            let world = World::start(stopping).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (calls, thread) = writer(&world);
            let (publish, current) = watch::channel(calls);
            let mut client = ask(&world, &listener, current, |_, _| {}).await;
            // After some short calls the writer has the loop.
            for _ in 0..20 {
                client.write_u8(0).await.unwrap();
                client.read_u8().await.unwrap();
            }
            drop((world, publish));
            let ended = tokio::task::spawn_blocking(|| thread.join());
            timeout(SCAN * 5, ended).await.unwrap().unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn the_other_players_get_answers_while_a_call_takes_long() {
        for announced in [true, false] {
            let (_stop, stopping) = watch::channel(false);
            let world = World::start(stopping).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (calls, _thread) = writer(&world);
            let (_publish, current) = watch::channel(calls);
            let (begun, mut begins) = tokio::sync::mpsc::unbounded_channel();
            let (end, ends) = mpsc::channel();
            let ends = Arc::new(Mutex::new(ends));
            let call = move |desk: &Desk, takes_long: u8| {
                if takes_long == 1 {
                    if announced {
                        desk.long_call();
                    }
                    begun.send(()).unwrap();
                    ends.lock().unwrap().recv().unwrap();
                }
            };
            let mut waiting = ask(&world, &listener, current, call).await;
            let mut other = echo(&world, &listener).await;
            let mut best = Duration::MAX;
            for _ in 0..5 {
                // After some short calls the writer has the loop.
                for _ in 0..20 {
                    waiting.write_u8(0).await.unwrap();
                    waiting.read_u8().await.unwrap();
                }
                waiting.write_u8(1).await.unwrap();
                begins.recv().await.unwrap();
                let started = Instant::now();
                other.write_u8(7).await.unwrap();
                let answer = timeout(Duration::from_secs(5), other.read_u8()).await;
                assert_eq!(answer.expect("no answer").unwrap(), 7);
                best = best.min(started.elapsed());
                end.send(()).unwrap();
                waiting.read_u8().await.unwrap();
            }
            println!("announced: {announced}, the other player waited {best:?}");
            // Nobody expects the other call, so the helper has to find it.
            let limit = if announced { 40 } else { 500 };
            assert!(best < Duration::from_millis(limit), "{best:?}");
        }
    }

    #[tokio::test]
    async fn a_long_call_never_starts_with_the_loop_on_the_desk() {
        const ROUNDS: usize = 1_000;
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (calls, _thread) = writer(&world);
        let mut other = echo(&world, &listener).await;
        let mut unserved = 0;
        for _ in 0..ROUNDS {
            // The helper has the loop, and the writer wants it back when the call comes.
            world.desk.split(true);
            other.write_u8(7).await.unwrap();
            other.read_u8().await.unwrap();
            world.desk.split(false);
            assert!(calls.send(Box::new(|| {})).is_ok());
            other.write_u8(7).await.unwrap();
            std::thread::sleep(Duration::from_micros(desk::chance(100)));
            let desk = world.desk.clone();
            let (begun, begins) = oneshot::channel();
            let (end, ends) = mpsc::channel();
            let (done, gave_up) = oneshot::channel();
            let long = Box::new(move || {
                desk.long_call();
                begun.send(()).unwrap();
                let end = ends.recv_timeout(Duration::from_millis(40));
                done.send(end.is_err()).unwrap();
            });
            assert!(calls.send(long).is_ok());
            begins.await.unwrap();
            other.read_u8().await.unwrap();
            other.write_u8(7).await.unwrap();
            other.read_u8().await.unwrap();
            let _ = end.send(());
            unserved += usize::from(gave_up.await.unwrap());
        }
        println!("{unserved} long calls left the other player without a thread");
        assert!(unserved < ROUNDS / 100, "{unserved}");
    }
}
