use crate::StandaloneEnv;
use anyhow::{bail, ensure, Context, Result};
use spacetimedb::client::{ClientActorId, ClientConfig, ClientConnection, Protocol, WsVersion};
use spacetimedb::host::{FunctionArgs, NoSuchModule, ReducerCallError, ReducerCallResult};
use spacetimedb_auth::identity::ConnectionAuthCtx;
use spacetimedb_client_api::{ControlStateReadAccess, NodeDelegate};
use spacetimedb_client_api_messages::websocket::v1;
use spacetimedb_lib::{bsatn, identity::AuthCtx, ser::Serialize, ConnectionId, Identity};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{oneshot, watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use wow_srp::vanilla_header::ProofSeed;

#[path = "native_feed.rs"]
mod feed;
#[cfg(test)]
#[path = "native_http_door_tests.rs"]
mod http_door_tests;
#[path = "native_limits.rs"]
mod limits;
#[path = "native_motion.rs"]
mod motion;
#[path = "native_sockets.rs"]
mod sockets;
#[path = "native_stop.rs"]
mod stop;
#[path = "native_update_object.rs"]
mod update_object;
#[path = "native_wire.rs"]
mod wire;

/// How long a player waits at the door for a publish.
const PUBLISH_WAIT: Duration = Duration::from_secs(5);
const CMSG_PLAYER_LOGIN: u32 = 0x003d;
const SMSG_NEW_WORLD: u16 = 0x003e;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0x00dc;
const SMSG_AUTH_RESPONSE: u16 = 0x01ee;
const AUTH_WAIT_QUEUE: u8 = 0x1b;
/// How long a client may send nothing. Build 5875 sends CMSG_PING every 30 s.
const SILENCE_LIMIT: Duration = Duration::from_secs(90);
/// The same while the client loads a world, when it sends no ping, and for its first packet.
const LOADING_LIMIT: Duration = Duration::from_secs(300);
/// What the system may hold for a client that the Host slows down. The client then has to wait.
const UNREAD_BYTES: u32 = 64 * 1024;
/// Room for the packets that a playing client sends in one moment.
const CLIENT_BUFFER: usize = 512;
/// Keep room for ordinary traffic, but release large buffers after a login or a large request.
const RETAINED_BUFFER_BYTES: usize = 4 * 1024;
/// How long an entry waits for its turn. A Handoff waits 30 s for its adoption.
const ENTRY_TURN_LIMIT: Duration = Duration::from_secs(10);
const MOTION: &str = "native_world_motion";
/// How many moves of one player can wait for the writer at once.
const WAITING_MOVES: usize = 4;

static ACCOUNTS: LazyLock<limits::Accounts> = LazyLock::new(limits::Accounts::default);

/// How long the client may still send nothing. Output does not extend it: the system also takes
/// writes for a peer that is gone.
#[derive(Clone, Copy)]
enum Silence {
    /// In the Login Queue, where not every client pings. The queue position goes out every second.
    Queued,
    Until(tokio::time::Instant),
    /// The client can still ping between CMSG_PLAYER_LOGIN and its loading screen.
    LoggingIn(tokio::time::Instant),
    /// Until MSG_MOVE_WORLDPORT_ACK, which the client sends once it has loaded the world.
    Transferring(tokio::time::Instant),
}

impl Silence {
    fn deadline(self) -> Option<tokio::time::Instant> {
        match self {
            Self::Queued => None,
            Self::Until(end) | Self::LoggingIn(end) | Self::Transferring(end) => Some(end),
        }
    }

    fn heard(&mut self, opcode: u32, now: tokio::time::Instant) {
        *self = match *self {
            Self::Queued => Self::Queued,
            _ if opcode == CMSG_PLAYER_LOGIN => Self::LoggingIn(now + LOADING_LIMIT),
            Self::LoggingIn(end) => Self::LoggingIn(end.max(now + SILENCE_LIMIT)),
            Self::Transferring(end) if opcode != MSG_MOVE_WORLDPORT_ACK => Self::Transferring(end),
            _ => Self::Until(now + SILENCE_LIMIT),
        };
    }

    /// Returns whether the packet changed the limit. `changes_silence` names the opcodes.
    fn sent(&mut self, opcode: Option<u16>, body: &[u8], now: tokio::time::Instant) -> bool {
        *self = match (opcode, body) {
            (Some(SMSG_AUTH_RESPONSE), [AUTH_WAIT_QUEUE, ..]) => Self::Queued,
            (Some(SMSG_AUTH_RESPONSE), _) => Self::Until(now + LOADING_LIMIT),
            (Some(SMSG_NEW_WORLD), _) => Self::Transferring(now + LOADING_LIMIT),
            _ => return false,
        };
        true
    }
}

fn changes_silence(opcode: Option<u16>) -> bool {
    matches!(opcode, Some(SMSG_AUTH_RESPONSE | SMSG_NEW_WORLD))
}

#[derive(Clone, Copy, Debug)]
enum Listener {
    World,
    Logon,
}

/// The game ports, on which players can queue but not enter yet.
pub struct GamePorts {
    ports: Vec<GamePort>,
    stopping: stop::Stopping,
}

struct GamePort {
    kind: Listener,
    database: String,
    listener: TcpListener,
}

fn listen(address: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = match address {
        SocketAddr::V4(_) => TcpSocket::new_v4(),
        SocketAddr::V6(_) => TcpSocket::new_v6(),
    }?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    // Each accepted connection inherits it.
    socket.set_recv_buffer_size(UNREAD_BYTES)?;
    socket.bind(address)?;
    socket.listen(1024)
}

pub async fn start(ctx: Arc<StandaloneEnv>) -> Result<GamePorts> {
    let stopping = stop::on_signal(ctx).await?;
    let mut ports = Vec::new();
    for (kind, variable) in [
        (Listener::World, "LYRACORE_NATIVE_WORLD_ADDR"),
        (Listener::Logon, "LYRACORE_NATIVE_LOGON_ADDR"),
    ] {
        if let Ok(address) = std::env::var(variable) {
            let address: SocketAddr = address.parse()?;
            ports.push(GamePort {
                kind,
                database: std::env::var("LYRACORE_NATIVE_DATABASE")?,
                listener: listen(address)?,
            });
        }
    }
    Ok(GamePorts { ports, stopping })
}

impl GamePorts {
    /// Opens every Shard, then answers the players, by `docs/adr/0013-volatile-tables.md`.
    /// Shards call each other, so the HTTP port must be known by now.
    pub fn open_shards_and_serve(self, ctx: Arc<StandaloneEnv>, process_start: Instant) {
        let Self { ports, stopping } = self;
        tokio::spawn(async move {
            let serving = serve_ports(ctx, ports, stopping.clone(), process_start);
            // The stop drops the ports, which closes them.
            if let Err(error) = stop::unless_begun(&mut stopping.clone(), serving).await {
                log::error!("the game ports are closed: {error:#}");
            }
        });
    }
}

async fn serve_ports(
    ctx: Arc<StandaloneEnv>,
    ports: Vec<GamePort>,
    stopping: stop::Stopping,
    process_start: Instant,
) -> Result<()> {
    open_shards(&ctx).await?;
    // A request that waited for a Shard to open holds it for a moment afterwards.
    for (replica_id, _) in closed_shards(&ctx)? {
        ctx.host_controller.until_released(replica_id).await;
    }
    let closed: Vec<_> = closed_shards(&ctx)?
        .iter()
        .map(|&(replica_id, _)| stop::shard_name(&ctx, replica_id))
        .collect();
    if !closed.is_empty() {
        log::error!(
            "the game ports refuse every player until these Shards are open: {}",
            closed.join(", ")
        );
    }
    let world = sockets::World::start(stopping.clone())?;
    // Dropping the set ends the tasks and closes the ports.
    let mut accepting = JoinSet::new();
    for port in ports {
        if closed.is_empty() {
            log::info!(
                "the {:?} port {} accepts players {:?} after the start of the process",
                port.kind,
                port.listener.local_addr()?,
                process_start.elapsed()
            );
        }
        accepting.spawn(accept(ctx.clone(), port, stopping.clone(), world.clone()));
    }
    while accepting.join_next().await.is_some() {}
    Ok(())
}

/// The replicas of the Shards that answer no call now, and whether a publish holds them. One that opens
/// now counts as held.
fn closed_shards(ctx: &StandaloneEnv) -> Result<Vec<(u64, bool)>> {
    ctx.host_controller.closed(|| {
        let replicas = ctx.control_db.get_replicas()?.into_iter();
        let leaders = replicas.filter(|replica| replica.leader);
        Ok(leaders.map(|replica| replica.id).collect())
    })
}

/// Fails unless a player may enter now: only while every Shard is open, because what a player does on
/// one can need any other. Waits once if a publish is all that holds the player up.
async fn admit(ctx: &Arc<StandaloneEnv>) -> Result<()> {
    let mut closed = closed_shards(ctx)?;
    if !closed.is_empty() && closed.iter().all(|&(_, held)| held) {
        let released = async {
            for (replica_id, _) in closed {
                ctx.host_controller.until_released(replica_id).await;
            }
        };
        let _ = tokio::time::timeout(PUBLISH_WAIT, released).await;
        closed = closed_shards(ctx)?;
    }
    if closed.is_empty() {
        return Ok(());
    }
    // A Module that panicked is gone, and with the players shut out nobody else may ask for it.
    static OPENING: Semaphore = Semaphore::const_new(1);
    if let Ok(opening) = OPENING.try_acquire() {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _opening = opening;
            if let Err(error) = open_shards(&ctx).await {
                log::error!("cannot open the closed Shards: {error:#}");
            }
        });
    }
    bail!("a Shard is closed")
}

/// Opens the closed Shards side by side. It leaves one alone that failed to start, because only a
/// publish can help that.
async fn open_shards(ctx: &StandaloneEnv) -> Result<()> {
    let mut opening = JoinSet::new();
    for (replica_id, _) in closed_shards(ctx)? {
        let Some(replica) = ctx.control_db.get_replica_by_id(replica_id)? else {
            continue;
        };
        let Some(database) = ctx.control_db.get_database_by_id(replica.database_id)? else {
            continue;
        };
        let controller = ctx.host_controller.clone();
        opening.spawn(async move { (replica_id, controller.open(database, replica_id).await) });
    }
    while let Some(opened) = opening.join_next().await {
        let (replica_id, opened) = opened?;
        if let Err(error) = opened {
            log::error!(
                "Shard {} did not open: {error:#}",
                stop::shard_name(ctx, replica_id)
            );
        }
    }
    Ok(())
}

type Slots = (OwnedSemaphorePermit, Option<OwnedSemaphorePermit>);

async fn accept(
    ctx: Arc<StandaloneEnv>,
    port: GamePort,
    stopping: stop::Stopping,
    world: sockets::World,
) {
    let GamePort {
        kind,
        database,
        listener,
    } = port;
    let slots = Arc::new(Semaphore::new(4096));
    let mut addresses = limits::Addresses::default();
    let mut retry = Duration::from_millis(100);
    loop {
        let (socket, peer) = match listener.accept().await {
            Ok(pair) => {
                retry = Duration::from_millis(100);
                pair
            }
            Err(error) => {
                log::warn!("native {kind:?} accept: {error}; retrying in {retry:?}");
                tokio::time::sleep(retry).await;
                retry = (retry * 2).min(Duration::from_secs(2));
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let opening = addresses.open(peer.ip(), Instant::now());
        if opening.report {
            log::warn!(
                "address {} reached its connection limit on the {kind:?} port",
                peer.ip()
            );
        }
        let limits::Entry::Open(address_slot) = opening.entry else {
            continue;
        };
        let slot = (slot, address_slot);
        let world = world.clone();
        let (ctx, database, stopping) = (ctx.clone(), database.clone(), stopping.clone());
        tokio::spawn(async move {
            tokio::time::sleep(opening.wait).await;
            if let Err(error) = connect(ctx, socket, &database, kind, slot, stopping, world).await {
                log::debug!("native {kind:?} connection: {error:#}");
            }
        });
    }
}

fn config() -> ClientConfig {
    ClientConfig {
        protocol: Protocol::Binary,
        version: WsVersion::V2,
        compression: v1::Compression::None,
        tx_update_full: false,
        confirmed_reads: true,
    }
}

fn new_connection_id() -> ConnectionId {
    ConnectionId::from_le_byte_array(entropy())
}

fn entropy<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    for part in bytes.chunks_exact_mut(4) {
        part.copy_from_slice(&ProofSeed::new().seed().to_le_bytes());
    }
    bytes
}

// Core can abort a slow subscriber without polling its future to completion.
struct ClientLifetime(ClientConnection);

impl Drop for ClientLifetime {
    fn drop(&mut self) {
        let client = self.0.clone();
        tokio::spawn(async move { client.disconnect().await });
    }
}

/// A native connection's attachment to one Shard. Dropping it disconnects the client from that Shard.
struct Shard {
    client: ClientConnection,
    deliveries: feed::Deliveries,
    closed: oneshot::Receiver<()>,
    _stop: oneshot::Sender<()>,
    feed: Arc<feed::Registration>,
}

async fn attach(
    ctx: &Arc<StandaloneEnv>,
    database: Identity,
    connection_id: ConnectionId,
    world: &sockets::World,
) -> Result<Shard> {
    let db = ctx
        .get_database_by_identity(&database)
        .await?
        .context("native database missing")?;
    let feed = feed::shared(ctx.clone(), database, world.clone()).await?;
    let leader = ctx.leader(db.id).await?;
    let mut module_rx = leader.module_watcher().await?;
    let replica_id = leader.replica_id;
    let id = ClientActorId {
        identity: db.owner_identity,
        connection_id,
        name: ctx.client_actor_index().next_client_name(),
    };
    // Runs past a caller that gives up, so the Shard it makes drops and disconnects from Core.
    let connecting = async move {
        let (registration, deliveries) = feed.register(connection_id)?;
        let auth = ConnectionAuthCtx {
            identity: id.identity,
            jwt_payload: None,
        };
        let connected =
            ClientConnection::call_client_connected_maybe_reject(&mut module_rx, id, auth.clone())
                .await?;
        let (stop, stopped) = oneshot::channel::<()>();
        let (closing, closed) = oneshot::channel::<()>();
        let client = ClientConnection::spawn(
            id,
            auth,
            AuthCtx::new(id.identity, id.identity),
            config(),
            replica_id,
            module_rx,
            move |mut client, mut receiver| async move {
                let _closing = closing;
                let _lifetime = ClientLifetime(client.clone());
                let drain = async move {
                    let mut messages = Vec::with_capacity(32);
                    while receiver.recv_many(&mut messages, 32).await != 0 {
                        messages.clear();
                        tokio::task::yield_now().await;
                    }
                };
                tokio::select! {
                    _ = drain => {},
                    _ = stopped => {},
                    _ = client.watch_module_host() => {},
                }
            },
            connected,
        )
        .await;
        Ok::<_, anyhow::Error>(Shard {
            client,
            deliveries,
            closed,
            _stop: stop,
            feed: Arc::new(registration),
        })
    };
    tokio::spawn(connecting)
        .await
        .context("native Shard attach stopped")?
}

async fn connect(
    ctx: Arc<StandaloneEnv>,
    socket: TcpStream,
    database: &str,
    kind: Listener,
    slot: Slots,
    stopping: stop::Stopping,
    world: sockets::World,
) -> Result<()> {
    admit(&ctx).await?;
    socket.set_nodelay(true)?;
    let database = ctx
        .lookup_database_identity(database)
        .await?
        .context("native database missing")?;
    let connection_id = new_connection_id();
    // An attach its caller gave up on keeps its slots until its Core client disconnects.
    let attaching = tokio::spawn({
        let ctx = ctx.clone();
        let world = world.clone();
        async move { (attach(&ctx, database, connection_id, &world).await, slot) }
    });
    let (shard, slots) = tokio::time::timeout(Duration::from_secs(10), attaching)
        .await
        .context("native Shard attach timed out")?
        .context("native Shard attach stopped")?;
    let shard = shard?;
    let served = match kind {
        Listener::World => serve(&ctx, shard, connection_id, socket, stopping, world, slots).await,
        Listener::Logon => serve_logon(&ctx, shard, socket, stopping).await,
    };
    if let Err(error) = served {
        log::debug!("native {kind:?} transport: {error:#}");
    }
    Ok(())
}

async fn request(
    client: &ClientConnection,
    reducer: &str,
    arguments: &impl Serialize,
) -> Result<()> {
    let mut used = Duration::ZERO;
    metered_request(client, reducer, arguments, &mut used).await
}

/// Adds the time that the Module worked on the request to `used`, also when the request fails.
async fn metered_request(
    client: &ClientConnection,
    reducer: &str,
    arguments: &impl Serialize,
    used: &mut Duration,
) -> Result<()> {
    let result = call(client, reducer, encoded(arguments)?).await?;
    finish(client, reducer, result, used).await
}

/// Sends the packets of a refused request. The Module cannot write them, because it rolls back.
async fn finish(
    client: &ClientConnection,
    reducer: &str,
    result: ReducerCallResult,
    used: &mut Duration,
) -> Result<()> {
    *used += result.execution_duration;
    let Err(error) = result.outcome.into_result() else {
        return Ok(());
    };
    let reason = error.to_string();
    let Some(reply) = reason.strip_prefix("native_reply:") else {
        return Err(error);
    };
    let packets: Vec<(u16, Vec<u8>)> = serde_json::from_str(reply)?;
    ensure!(
        matches!(reducer, "native_world_receive" | MOTION),
        "native rollback reply outside a world request"
    );
    if packets.is_empty() {
        return Ok(());
    }
    let result = call(client, "native_world_reply", encoded(&(packets,))?).await?;
    *used += result.execution_duration;
    result.outcome.into_result()
}

// Arguments must match the reducer parameters' order and BSATN layout; trailing bytes go unchecked.
fn encoded(arguments: &impl Serialize) -> Result<FunctionArgs> {
    Ok(FunctionArgs::Bsatn(bsatn::to_vec(arguments)?.into()))
}

async fn call(
    client: &ClientConnection,
    reducer: &str,
    arguments: FunctionArgs,
) -> Result<ReducerCallResult> {
    let timer = Instant::now();
    let invoke = || {
        client.call_reducer(
            reducer,
            arguments.clone(),
            0,
            timer,
            v1::CallReducerFlags::NoSuccessNotify,
        )
    };
    let result = match invoke().await {
        // NoSuchModule means the replaced Module refused dispatch before the request could execute.
        Err(ReducerCallError::NoSuchModule(_)) => invoke().await,
        result => result,
    };
    Ok(result?)
}

type MoveAnswer = Result<ReducerCallResult, NoSuchModule>;
type MoveResult = Result<MoveAnswer, oneshot::error::RecvError>;

/// A move that a busy Shard has not run yet.
struct WaitingMove {
    client: ClientConnection,
    generation: u64,
    arguments: FunctionArgs,
    answer: oneshot::Receiver<MoveAnswer>,
}

impl WaitingMove {
    /// Returns None if the Shard is not busy. Then the move is a request like any other.
    fn enqueue(
        client: &ClientConnection,
        generation: u64,
        arguments: &impl Serialize,
    ) -> Result<Option<Self>> {
        let module = client.module();
        if !module.moves_wait() {
            return Ok(None);
        }
        let arguments = encoded(arguments)?;
        let id = client.id;
        let answer = module.enqueue_move(id.identity, id.connection_id, MOTION, arguments.clone());
        Ok(answer.and_then(Result::ok).map(|answer| Self {
            client: client.clone(),
            generation,
            arguments,
            answer,
        }))
    }

    /// Takes the first move once the Shard ran it. Another branch of a `select!` can win without a loss.
    async fn next(moves: &mut VecDeque<Self>) -> Option<(Self, MoveResult)> {
        let result = (&mut moves.front_mut()?.answer).await;
        Some((moves.pop_front()?, result))
    }

    async fn finish(self, result: MoveResult, used: &mut Duration) -> Result<()> {
        let result = match result.context("the writer ended during a move")? {
            Ok(result) => result,
            Err(NoSuchModule) => call(&self.client, MOTION, self.arguments).await?,
        };
        finish(&self.client, MOTION, result, used).await
    }
}

async fn serve(
    ctx: &Arc<StandaloneEnv>,
    mut shard: Shard,
    connection_id: ConnectionId,
    mut socket: TcpStream,
    mut stopping: stop::Stopping,
    world: sockets::World,
    slots: Slots,
) -> Result<()> {
    let peer = socket.peer_addr()?.ip().to_string();
    let seed = ProofSeed::new();
    let (client, deliveries, closed) = (&shard.client, &mut shard.deliveries, &mut shard.closed);
    let handshake = async {
        request(client, "native_world_open", &(seed.seed(),)).await?;
        request(client, "native_world_peer", &(peer.as_str(),)).await?;
        let challenge = deliveries
            .recv(&mut None)
            .await
            .context("native feed closed")?;
        wire::write_plain(&mut socket, challenge).await?;
        let mut body = Vec::new();
        let proof = wire::read_client(&mut socket, None, &mut body);
        let opcode = stop::unless_begun(&mut stopping, proof).await?;
        // The client can take its time, and a Shard may have closed since it connected.
        admit(ctx).await?;
        request(client, "native_world_receive", &(opcode, body)).await?;
        let reply = deliveries
            .recv(&mut None)
            .await
            .context("native feed closed")?;
        let Some(cipher) = reply.cipher else {
            wire::write_plain(&mut socket, reply).await?;
            bail!("Module did not authorize world encryption");
        };
        let username = wow_srp::normalized_string::NormalizedString::new(&cipher.username)?;
        let key = cipher
            .session_key
            .as_slice()
            .try_into()
            .context("invalid native cipher key")?;
        let proof = cipher
            .client_proof
            .as_slice()
            .try_into()
            .context("invalid native cipher proof")?;
        let crypto = seed
            .into_server_header_crypto(&username, key, proof, cipher.client_seed)
            .map_err(|_| anyhow::anyhow!("Module cipher does not match the connection proof"))?;
        let (mut encrypt, decrypt) = crypto.split();
        let now = tokio::time::Instant::now();
        let mut silence = Silence::Until(now + SILENCE_LIMIT);
        for packet in &reply.packets {
            silence.sent(packet.opcode, &packet.body, now);
        }
        wire::write_packets(&mut socket, Vec::new(), Some(&mut encrypt), reply.packets).await?;
        Ok::<_, anyhow::Error>((encrypt, decrypt, cipher, silence))
    };
    let (encrypt, mut decrypt, established, silence) = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(10), handshake) => result??,
        _ = closed => return Ok(()),
    };
    let ctx = ctx.clone();
    let handoffs = world.clone();
    world.enter(
        socket.into_std()?,
        silence,
        move |writer, clock| async move {
            let _slots = slots;
            let ctx = &ctx;
            let reader = writer.clone();
            let mut reader = tokio::io::BufReader::with_capacity(CLIENT_BUFFER, reader);
            let mut line = Some(wire::Line {
                socket: writer,
                cipher: encrypt,
            });
            let output_clock = clock.clone();
            // A request that was in flight to the Shard before a Handoff may fail once that Shard lets go.
            let (current, current_rx) =
                watch::channel((0u64, shard.client.clone(), shard.feed.clone()));
            let allowance = ACCOUNTS.allowance(&established.username, Instant::now());
            let username = established.username.clone();
            let input = async move {
                let mut mover = motion::Mover::default();
                let mut body = Vec::with_capacity(CLIENT_BUFFER);
                let mut budget = 0;
                let mut moves = VecDeque::new();
                let settle = |generation, used, result: Result<()>| {
                    allowance.lock().used_module(used, Instant::now());
                    match current_rx.borrow().0 == generation {
                        true => result,
                        false => Ok(()),
                    }
                };
                let finish = async |(done, result): (WaitingMove, MoveResult)| {
                    let (generation, mut used) = (done.generation, Duration::ZERO);
                    let result = done.finish(result, &mut used).await;
                    settle(generation, used, result)
                };
                loop {
                    let opcode = {
                        // During a stop the connection stays, because losing it would log the Character out.
                        let packet =
                            wire::read_client(&mut reader, Some((&mut decrypt, &clock)), &mut body);
                        let mut packet = std::pin::pin!(stop::unless_begun(&mut stopping, packet));
                        loop {
                            tokio::select! {
                                Some(done) = WaitingMove::next(&mut moves) => finish(done).await?,
                                opcode = &mut packet => break opcode?,
                            }
                        }
                    };
                    let now = Instant::now();
                    clock.heard(opcode, now.into());
                    let slowdown = allowance.lock().receive(motion::is_movement(opcode), now);
                    for limit in slowdown.report {
                        log::warn!(
                            "Account {username} reached its {limit}, so the Host slows it down"
                        );
                    }
                    if !slowdown.wait.is_zero() {
                        stop::unless_begun(&mut stopping, tokio::time::sleep(slowdown.wait)).await;
                    }
                    // The client can stay at the Character list for as long as it likes.
                    if opcode == CMSG_PLAYER_LOGIN {
                        admit(ctx).await?;
                    }
                    let (generation, client, feed) = current_rx.borrow().clone();
                    let _turn = match opcode {
                        CMSG_PLAYER_LOGIN => feed.entry_turn(ENTRY_TURN_LIMIT).await,
                        _ => None,
                    };
                    if opcode == motion::TIME_SKIPPED {
                        mover.skip_time(feed.permitted_mover(), &body);
                    }
                    let pose = motion::pose(opcode, &body).filter(|pose| mover.follows(pose));
                    let relayed = pose.is_some_and(|pose| feed.relay(pose.opcode(), &body));
                    let sampled = pose.is_some_and(|pose| mover.accept(pose, now));
                    if !relayed || sampled {
                        let arguments = (opcode, &body);
                        let waiting = match relayed && moves.len() < WAITING_MOVES {
                            true => WaitingMove::enqueue(&client, generation, &arguments)?,
                            false => None,
                        };
                        if let Some(waiting) = waiting {
                            moves.push_back(waiting);
                        } else {
                            // The moves before this request and the replies to them come first.
                            if let Some(last) = moves.back() {
                                last.client.module().run_waiting_moves();
                            }
                            while let Some(done) = WaitingMove::next(&mut moves).await {
                                finish(done).await?;
                            }
                            let reducer = match relayed {
                                true => MOTION,
                                false => "native_world_receive",
                            };
                            let mut used = Duration::ZERO;
                            let result =
                                metered_request(&client, reducer, &arguments, &mut used).await;
                            settle(generation, used, result)?;
                        }
                    }
                    if body.capacity() > RETAINED_BUFFER_BYTES {
                        body = Vec::with_capacity(CLIENT_BUFFER);
                    }
                    sockets::yield_after_burst(&mut budget).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), anyhow::Error>(())
            };
            let output = async move {
                let mut generation = 0;
                let mut adopting = false;
                loop {
                    let delivery = tokio::select! {
                        delivery = shard.deliveries.recv(&mut line) => delivery,
                        _ = &mut shard.closed => None,
                    };
                    let Some(delivery) = delivery else {
                        return Ok(());
                    };
                    // The target of a Handoff records the cipher it adopts; it must be the one in use.
                    if let Some(cipher) = delivery.cipher {
                        ensure!(
                            std::mem::take(&mut adopting) && cipher == established,
                            "native cipher changed after authentication"
                        );
                    }
                    let mut packets = delivery.packets;
                    let handoff = packets.iter().position(|packet| packet.handoff().is_some());
                    let target = handoff.and_then(|at| packets[at].handoff());
                    // Packets after the marker belong to the World Session this Shard no longer holds.
                    packets.truncate(handoff.unwrap_or(packets.len()));
                    // Before the write, so that the answer cannot come first.
                    let now = tokio::time::Instant::now();
                    for packet in &packets {
                        output_clock.sent(packet.opcode, &packet.body, now);
                    }
                    let line = line.as_mut().context("the Feed kept the socket")?;
                    line.send(delivery.unsent, packets).await?;
                    if let Some(database) = target {
                        let next = attach(ctx, database, connection_id, &handoffs).await?;
                        {
                            let _turn = next.feed.entry_turn(ENTRY_TURN_LIMIT).await;
                            request(&next.client, "native_world_adopt", &()).await?;
                        }
                        request(&next.client, "native_world_peer", &(peer.as_str(),)).await?;
                        generation += 1;
                        current.send_replace((generation, next.client.clone(), next.feed.clone()));
                        shard = next;
                        adopting = true;
                    }
                }
            };
            tokio::select! { result = input => result, result = output => result }
        },
    )
}

async fn serve_logon(
    ctx: &Arc<StandaloneEnv>,
    shard: Shard,
    mut socket: TcpStream,
    mut stopping: stop::Stopping,
) -> Result<()> {
    let Shard {
        client,
        mut deliveries,
        mut closed,
        _stop: _attached,
        feed: _registered,
    } = shard;
    request(
        &client,
        "native_logon_open",
        &(socket.peer_addr()?.ip().to_string(),),
    )
    .await?;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut authenticated = false;
    let mut allowance = limits::Allowance::logon(Instant::now());
    loop {
        if authenticated {
            deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        }
        let exchange = async {
            let frame = wire::read_logon(&mut socket);
            let frame = stop::unless_begun(&mut stopping, frame).await?;
            let wait = allowance.receive(false, Instant::now()).wait;
            stop::unless_begun(&mut stopping, tokio::time::sleep(wait)).await;
            if !authenticated {
                admit(ctx).await?;
            }
            request(&client, "native_logon_receive", &(frame, entropy::<32>())).await?;
            let delivery = deliveries
                .recv(&mut None)
                .await
                .context("native feed closed")?;
            wire::write_logon(&mut socket, delivery).await
        };
        authenticated |= tokio::select! {
            result = tokio::time::timeout_at(deadline, exchange) => result??,
            _ = &mut closed => return Ok(()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMSG_PING: u32 = 0x01dc;
    const AUTH_OK: u8 = 0x0c;

    fn clock() -> impl Fn(u64) -> tokio::time::Instant {
        let start = tokio::time::Instant::now();
        move |seconds| start + Duration::from_secs(seconds)
    }

    #[test]
    fn a_client_in_the_login_queue_has_no_limit_until_it_is_admitted() {
        let at = clock();
        let mut silence = Silence::Until(at(90));
        assert!(silence.sent(
            Some(SMSG_AUTH_RESPONSE),
            &[AUTH_WAIT_QUEUE, 2, 0, 0, 0],
            at(0)
        ));
        assert_eq!(silence.deadline(), None);
        silence.heard(CMSG_PING, at(30));
        assert_eq!(silence.deadline(), None);
        assert!(silence.sent(Some(SMSG_AUTH_RESPONSE), &[AUTH_OK], at(1000)));
        assert_eq!(silence.deadline(), Some(at(1300)));
        silence.heard(CMSG_PING, at(1010));
        assert_eq!(silence.deadline(), Some(at(1100)));
    }

    #[test]
    fn a_far_teleport_has_the_longer_limit_until_the_client_answers_it() {
        let at = clock();
        let mut silence = Silence::Until(at(90));
        assert!(silence.sent(Some(SMSG_NEW_WORLD), &[], at(0)));
        assert_eq!(silence.deadline(), Some(at(300)));
        silence.heard(CMSG_PING, at(250));
        assert_eq!(silence.deadline(), Some(at(300)));
        silence.heard(MSG_MOVE_WORLDPORT_ACK, at(260));
        assert_eq!(silence.deadline(), Some(at(350)));
    }

    #[test]
    fn a_ping_after_a_login_does_not_shorten_the_longer_limit() {
        let at = clock();
        let mut silence = Silence::Until(at(90));
        silence.heard(CMSG_PLAYER_LOGIN, at(10));
        silence.heard(CMSG_PING, at(40));
        assert_eq!(silence.deadline(), Some(at(310)));
        silence.heard(CMSG_PING, at(300));
        assert_eq!(silence.deadline(), Some(at(390)));
    }

    #[test]
    fn other_output_does_not_change_the_limit() {
        let at = clock();
        let mut silence = Silence::Until(at(90));
        assert!(!silence.sent(Some(0x00a9), &[1], at(80)));
        assert_eq!(silence.deadline(), Some(at(90)));
    }
}
