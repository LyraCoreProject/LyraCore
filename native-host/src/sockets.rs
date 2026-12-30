//! One thread owns the authenticated world sockets and the Shards' Feeds.
//! Socket readiness comes from epoll. A writer reply can also make a connection ready.

use super::{stop, Silence, SILENCE_LIMIT};
use anyhow::{Context, Result};
use mio::{unix::SourceFd, Events, Interest, Poll, Token};
use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::task::{Context as TaskContext, Poll as Step, Wake, Waker};
use std::thread::LocalKey;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

const NOTICE: Token = Token(0);
const SCAN: Duration = Duration::from_secs(1);
const IO_BURST: usize = 128;

thread_local! {
    // The owner polls one connection at a time. A long read must still leave room for a reply.
    static READS_LEFT: Cell<usize> = const { Cell::new(IO_BURST) };
    static WRITES_LEFT: Cell<usize> = const { Cell::new(IO_BURST) };
}

#[derive(Clone)]
pub(super) struct World {
    arrivals: mpsc::Sender<Arrival>,
    ready: Arc<Ready>,
}

struct Arrival {
    player: Option<(Socket, Activity)>,
    work: Pin<Box<dyn Future<Output = Result<()>> + Send>>,
}

impl World {
    pub(super) fn start(stopping: stop::Stopping) -> Result<Self> {
        let poll = Poll::new()?;
        let ready = Arc::new(Ready {
            bell: mio::Waker::new(poll.registry(), NOTICE)?,
            pending: Mutex::default(),
        });
        let (arrivals, incoming) = mpsc::channel();
        let mut owner = Owner {
            poll,
            ready: ready.clone(),
            events: Events::with_capacity(512),
            entries: HashMap::new(),
            incoming,
            stopping,
            next: 1,
            turn: Vec::new(),
            scan: Instant::now() + SCAN,
        };
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("world-sockets".into())
            .spawn(move || {
                // The existing Host runtime still serves the database, logins and the Shard timers.
                let _entered = runtime.enter();
                owner.run();
            })?;
        Ok(Self { arrivals, ready })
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
        self.ready.bell.wake()?;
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

struct Ready {
    bell: mio::Waker,
    pending: Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    sleeping: bool,
    tokens: Vec<Token>,
}

struct Signal {
    ready: Arc<Ready>,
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
        let mut pending = self
            .ready
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.tokens.push(self.token);
        if std::mem::take(&mut pending.sleeping) {
            drop(pending);
            let _ = self.ready.bell.wake();
        }
    }
}

struct Entry {
    arrival: Arrival,
    signal: Arc<Signal>,
    waker: Waker,
}

struct Owner {
    poll: Poll,
    events: Events,
    ready: Arc<Ready>,
    entries: HashMap<Token, Entry>,
    incoming: mpsc::Receiver<Arrival>,
    stopping: stop::Stopping,
    next: usize,
    turn: Vec<Token>,
    scan: Instant,
}

impl Owner {
    fn run(&mut self) {
        loop {
            match self.step() {
                Ok(true) => continue,
                Ok(false) => return,
                Err(error) => log::error!("world socket poll failed: {error:#}"),
            }
            // After a lost edge we cannot safely resume a stream. Keep the port for new logins.
            self.entries.clear();
            self.turn.clear();
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn step(&mut self) -> Result<bool> {
        let wait = {
            let mut pending = self
                .ready
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.sleeping = pending.tokens.is_empty();
            if pending.sleeping {
                self.scan.saturating_duration_since(Instant::now())
            } else {
                Duration::ZERO
            }
        };
        match self.poll.poll(&mut self.events, Some(wait)) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(true),
            result => result.context("polling world sockets")?,
        }
        {
            let mut pending = self
                .ready
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.sleeping = false;
            std::mem::swap(&mut pending.tokens, &mut self.turn);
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
        for token in self.turn.drain(..) {
            // A late reply or edge may belong to a socket that has closed. Tokens never repeat.
            let Some(entry) = self.entries.get_mut(&token) else {
                continue;
            };
            entry.signal.queued.swap(false, Ordering::AcqRel);
            let mut cx = TaskContext::from_waker(&entry.waker);
            READS_LEFT.set(IO_BURST);
            WRITES_LEFT.set(IO_BURST);
            match entry.arrival.work.as_mut().poll(&mut cx) {
                Step::Pending => continue,
                Step::Ready(Ok(())) => {}
                Step::Ready(Err(error)) => log::debug!("native world transport: {error:#}"),
            }
            self.entries.remove(&token);
        }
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
            ready: self.ready.clone(),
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
mod tests {
    use super::*;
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
}
