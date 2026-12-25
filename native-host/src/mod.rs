use crate::StandaloneEnv;
use anyhow::{bail, ensure, Context, Result};
use spacetimedb::client::{ClientActorId, ClientConfig, ClientConnection, Protocol, WsVersion};
use spacetimedb::host::{FunctionArgs, ReducerCallError, ReducerOutcome};
use spacetimedb_auth::identity::ConnectionAuthCtx;
use spacetimedb_client_api::{ControlStateReadAccess, NodeDelegate};
use spacetimedb_client_api_messages::websocket::v1;
use spacetimedb_lib::{bsatn, identity::AuthCtx, ser::Serialize, ConnectionId, Identity};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::task::JoinSet;
use wow_srp::vanilla_header::ProofSeed;

#[path = "native_feed.rs"]
mod feed;
#[path = "native_motion.rs"]
mod motion;
#[path = "native_stop.rs"]
mod stop;
#[path = "native_wire.rs"]
mod wire;

/// How long a player waits at the door for a publish.
const PUBLISH_WAIT: Duration = Duration::from_secs(5);
const CMSG_PLAYER_LOGIN: u32 = 0x003d;
const SMSG_NEW_WORLD: u16 = 0x003e;
const MSG_MOVE_WORLDPORT_ACK: u32 = 0x00dc;
/// How long a client may send nothing. Build 5875 sends CMSG_PING every 30 s, in the Login Queue too.
const SILENCE_LIMIT: Duration = Duration::from_secs(90);
/// The same at a login or a far teleport, because a client that loads the world sends no ping.
const LOADING_LIMIT: Duration = Duration::from_secs(300);

/// When a World Session ends, unless its client sends something. Output cannot move the deadline: the
/// system also takes writes for a peer that is gone.
struct Silence {
    until: tokio::time::Instant,
    /// The client has yet to answer SMSG_NEW_WORLD. Until then its other packets do not count.
    transferring: bool,
}

impl Silence {
    fn new(now: tokio::time::Instant) -> Self {
        Self {
            until: now + SILENCE_LIMIT,
            transferring: false,
        }
    }

    fn heard(&mut self, opcode: u32, now: tokio::time::Instant) {
        self.transferring &= !matches!(opcode, CMSG_PLAYER_LOGIN | MSG_MOVE_WORLDPORT_ACK);
        if opcode == CMSG_PLAYER_LOGIN {
            self.until = now + LOADING_LIMIT;
        } else if !self.transferring {
            self.until = now + SILENCE_LIMIT;
        }
    }

    fn transfer(&mut self, now: tokio::time::Instant) {
        self.until = now + LOADING_LIMIT;
        self.transferring = true;
    }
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
                listener: TcpListener::bind(address).await?,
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
        accepting.spawn(accept(ctx.clone(), port, stopping.clone()));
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

async fn accept(ctx: Arc<StandaloneEnv>, port: GamePort, stopping: stop::Stopping) {
    let GamePort {
        kind,
        database,
        listener,
    } = port;
    let slots = Arc::new(Semaphore::new(4096));
    let mut retry = Duration::from_millis(100);
    loop {
        let (socket, _) = match listener.accept().await {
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
        let (ctx, database, stopping) = (ctx.clone(), database.clone(), stopping.clone());
        tokio::spawn(async move {
            if let Err(error) = connect(ctx, socket, &database, kind, slot, stopping).await {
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
) -> Result<Shard> {
    let db = ctx
        .get_database_by_identity(&database)
        .await?
        .context("native database missing")?;
    let feed = feed::shared(ctx.clone(), database, db.owner_identity).await?;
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
    slot: tokio::sync::OwnedSemaphorePermit,
    stopping: stop::Stopping,
) -> Result<()> {
    admit(&ctx).await?;
    socket.set_nodelay(true)?;
    let database = ctx
        .lookup_database_identity(database)
        .await?
        .context("native database missing")?;
    let connection_id = new_connection_id();
    // An attach its caller gave up on keeps the listener slot until its Core client disconnects.
    let attaching = tokio::spawn({
        let ctx = ctx.clone();
        async move { (attach(&ctx, database, connection_id).await, slot) }
    });
    let (shard, _slot) = tokio::time::timeout(Duration::from_secs(10), attaching)
        .await
        .context("native Shard attach timed out")?
        .context("native Shard attach stopped")?;
    let shard = shard?;
    let served = match kind {
        Listener::World => serve(&ctx, shard, connection_id, socket, stopping).await,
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
    let Err(error) = call(client, reducer, arguments).await?.into_result() else {
        return Ok(());
    };
    let reason = error.to_string();
    let Some(reply) = reason.strip_prefix("native_reply:") else {
        return Err(error);
    };
    let packets: Vec<(u16, Vec<u8>)> = serde_json::from_str(reply)?;
    ensure!(
        matches!(reducer, "native_world_receive" | "native_world_motion"),
        "native rollback reply outside a world request"
    );
    if packets.is_empty() {
        return Ok(());
    }
    call(client, "native_world_reply", &(packets,))
        .await?
        .into_result()
}

// Arguments must match the reducer parameters' order and BSATN layout; trailing bytes go unchecked.
async fn call(
    client: &ClientConnection,
    reducer: &str,
    arguments: &impl Serialize,
) -> Result<ReducerOutcome> {
    let arguments = FunctionArgs::Bsatn(bsatn::to_vec(arguments)?.into());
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
    Ok(result?.outcome)
}

async fn serve(
    ctx: &Arc<StandaloneEnv>,
    mut shard: Shard,
    connection_id: ConnectionId,
    mut socket: TcpStream,
    mut stopping: stop::Stopping,
) -> Result<()> {
    let peer = socket.peer_addr()?.ip().to_string();
    let seed = ProofSeed::new();
    let (client, deliveries, closed) = (&shard.client, &mut shard.deliveries, &mut shard.closed);
    let handshake = async {
        request(client, "native_world_open", &(seed.seed(),)).await?;
        request(client, "native_world_peer", &(peer.as_str(),)).await?;
        let challenge = deliveries.recv().await.context("native feed closed")?;
        wire::write_plain(&mut socket, challenge).await?;
        let proof = wire::read_client(&mut socket, None);
        let (opcode, body) = stop::unless_begun(&mut stopping, proof).await?;
        // The client can take its time, and a Shard may have closed since it connected.
        admit(ctx).await?;
        request(client, "native_world_receive", &(opcode, body)).await?;
        let reply = deliveries.recv().await.context("native feed closed")?;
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
        wire::write_encrypted(&mut socket, &mut encrypt, reply.packets).await?;
        Ok::<_, anyhow::Error>((encrypt, decrypt, cipher))
    };
    let (mut encrypt, mut decrypt, established) = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(10), handshake) => result??,
        _ = closed => return Ok(()),
    };
    let (mut reader, mut writer) = socket.into_split();
    let (silence, mut silence_rx) = watch::channel(Silence::new(tokio::time::Instant::now()));
    let transfers = silence.clone();
    // A request that was in flight to the Shard before a Handoff may fail once that Shard lets go.
    let (current, current_rx) = watch::channel((0u64, shard.client.clone(), shard.feed.clone()));
    let mut idle_stopping = stopping.clone();
    let input = async move {
        let mut mover = motion::Mover::default();
        loop {
            // During a stop the connection stays, because losing it would log the Character out.
            let packet = wire::read_client(&mut reader, Some(&mut decrypt));
            let (opcode, body) = stop::unless_begun(&mut stopping, packet).await?;
            let now = std::time::Instant::now();
            silence.send_modify(|silence| silence.heard(opcode, now.into()));
            // The client can stay at the Character list for as long as it likes.
            if opcode == CMSG_PLAYER_LOGIN {
                admit(ctx).await?;
            }
            let (generation, client, feed) = current_rx.borrow().clone();
            let _turn = match opcode {
                CMSG_PLAYER_LOGIN => Some(feed.entry_turn().await),
                _ => None,
            };
            if opcode == motion::TIME_SKIPPED {
                mover.skip_time(feed.permitted_mover(), &body);
            }
            let pose = motion::pose(opcode, &body).filter(|pose| mover.follows(pose));
            let result = match pose {
                Some(pose) if feed.relay(pose.opcode(), &body) => {
                    if mover.accept(pose, now) {
                        request(&client, "native_world_motion", &(opcode, body)).await
                    } else {
                        Ok(())
                    }
                }
                _ => {
                    if let Some(pose) = pose {
                        mover.accept(pose, now);
                    }
                    request(&client, "native_world_receive", &(opcode, body)).await
                }
            };
            if result.is_err() && current_rx.borrow().0 == generation {
                return result;
            }
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let output = async move {
        let mut generation = 0;
        let mut adopting = false;
        loop {
            let delivery = tokio::select! {
                delivery = shard.deliveries.recv() => delivery,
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
            if packets
                .iter()
                .any(|packet| packet.opcode == Some(SMSG_NEW_WORLD))
            {
                transfers.send_modify(|silence| silence.transfer(tokio::time::Instant::now()));
            }
            wire::write_encrypted(&mut writer, &mut encrypt, packets).await?;
            if let Some(database) = target {
                let next = attach(ctx, database, connection_id).await?;
                {
                    let _turn = next.feed.entry_turn().await;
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
    let idle = async move {
        loop {
            let deadline = silence_rx.borrow_and_update().until;
            let heard = tokio::time::timeout_at(deadline, silence_rx.changed());
            stop::unless_begun(&mut idle_stopping, heard)
                .await
                .context("the client went silent")??;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! { result = input => result, result = output => result, result = idle => result }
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
    loop {
        if authenticated {
            deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        }
        let exchange = async {
            let frame = wire::read_logon(&mut socket);
            let frame = stop::unless_begun(&mut stopping, frame).await?;
            if !authenticated {
                admit(ctx).await?;
            }
            request(&client, "native_logon_receive", &(frame, entropy::<32>())).await?;
            let delivery = deliveries.recv().await.context("native feed closed")?;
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

    #[test]
    fn a_far_teleport_has_the_longer_limit_until_the_client_answers_it() {
        let sent = tokio::time::Instant::now();
        let later = |seconds| sent + Duration::from_secs(seconds);
        let mut silence = Silence::new(sent);
        silence.transfer(sent);
        assert_eq!(silence.until, later(300));
        silence.heard(CMSG_PING, later(20));
        assert_eq!(silence.until, later(300));
        silence.heard(MSG_MOVE_WORLDPORT_ACK, later(100));
        assert_eq!(silence.until, later(190));
        silence.heard(CMSG_PING, later(130));
        assert_eq!(silence.until, later(220));
    }

    #[test]
    fn a_login_has_the_longer_limit_until_the_next_packet() {
        let sent = tokio::time::Instant::now();
        let later = |seconds| sent + Duration::from_secs(seconds);
        let mut silence = Silence::new(sent);
        silence.transfer(sent);
        silence.heard(CMSG_PLAYER_LOGIN, later(10));
        assert_eq!(silence.until, later(310));
        silence.heard(CMSG_PING, later(40));
        assert_eq!(silence.until, later(130));
    }
}
