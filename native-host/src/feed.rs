use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use spacetimedb::client::{ClientActorId, ClientConnection, OutboundMessage};
use spacetimedb::subscription::commit_order::CommitOrder;
use spacetimedb_auth::identity::ConnectionAuthCtx;
use spacetimedb_client_api::{ControlStateReadAccess, NodeDelegate};
use spacetimedb_client_api_messages::websocket::v2;
use spacetimedb_lib::{bsatn, identity::AuthCtx, ConnectionId, Identity, SpacetimeType};

use crate::StandaloneEnv;

const WORLD_ENTITY: u8 = 0;

#[derive(SpacetimeType, PartialEq)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Cipher {
    connection_id: ConnectionId,
    pub username: String,
    pub session_key: Vec<u8>,
    pub client_seed: u32,
    pub client_proof: Vec<u8>,
}

#[derive(SpacetimeType, Clone, Copy)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
enum Audience {
    Connection(ConnectionId),
    Aoi(Aoi),
    Grant(Recipient),
    Revoke(Recipient),
    Clear(ConnectionId),
    Handoff(Handoff),
}

#[derive(SpacetimeType, Clone, Copy)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Handoff {
    connection_id: ConnectionId,
    database: Identity,
}

#[derive(SpacetimeType, Clone, Copy)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Aoi {
    layer: u8,
    entity_guid: u64,
    exclude_connection: Option<ConnectionId>,
}

#[derive(SpacetimeType, Clone, Copy)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Recipient {
    connection_id: ConnectionId,
    layer: u8,
    entity_guid: u64,
}

#[derive(SpacetimeType)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct MotionPermit {
    connection_id: ConnectionId,
    character_guid: u64,
}

#[derive(SpacetimeType)]
#[sats(crate = spacetimedb_lib)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct Packet {
    id: u64,
    audience: Audience,
    pub opcode: Option<u16>,
    pub body: Vec<u8>,
    pub close_after: bool,
    pub not_before_micros: i64,
    pub authentication_complete: bool,
}

impl Cipher {
    fn size(&self) -> usize {
        std::mem::size_of::<Cipher>()
            + self.username.capacity()
            + self.session_key.capacity()
            + self.client_proof.capacity()
    }
}

impl Packet {
    // Arc stores its strong and weak reference counts beside the Packet.
    fn size(&self) -> usize {
        std::mem::size_of::<Packet>() + 2 * std::mem::size_of::<usize>() + self.body.capacity()
    }

    /// The mover whose Coalescible Motion this packet relays through AOI.
    fn motion_mover(&self) -> Option<u64> {
        match self.audience {
            Audience::Aoi(Aoi {
                layer: WORLD_ENTITY,
                entity_guid,
                ..
            }) if self.opcode.is_some_and(super::motion::coalescible) => Some(entity_guid),
            _ => None,
        }
    }

    /// The Shard that this connection moves to, when this packet is a Handoff marker.
    pub(super) fn handoff(&self) -> Option<Identity> {
        match self.audience {
            Audience::Handoff(handoff) => Some(handoff.database),
            _ => None,
        }
    }
}

const OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const RELAY_FLUSH: Duration = Duration::from_millis(20);
const SLOT_BYTES: usize = std::mem::size_of::<Option<Arc<Packet>>>();

#[derive(Default)]
pub(super) struct Delivery {
    pub cipher: Option<Cipher>,
    pub packets: Vec<Arc<Packet>>,
}

/// Output one connection has not taken yet; superseded Coalescible Motion leaves an empty slot.
#[derive(Default)]
struct Queue {
    cipher: Option<Cipher>,
    slots: VecDeque<Option<Arc<Packet>>>,
    motion: HashMap<u64, usize>,
    bytes: usize,
    closed: bool,
}

impl Queue {
    /// Queues one transaction's packets; returns false when the connection exceeds its byte limit
    /// or already holds a queued cipher.
    fn push(&mut self, cipher: Option<Cipher>, packets: Vec<Arc<Packet>>) -> bool {
        if let Some(cipher) = cipher {
            if self.cipher.is_some() {
                return false;
            }
            self.bytes += cipher.size();
            self.cipher = Some(cipher);
        }
        for packet in packets {
            if let Some(mover) = packet.motion_mover() {
                if let Some(previous) = self.motion.insert(mover, self.slots.len()) {
                    if let Some(superseded) = self.slots[previous].take() {
                        self.bytes -= superseded.size();
                    }
                }
            }
            self.bytes += SLOT_BYTES + packet.size();
            self.slots.push_back(Some(packet));
        }
        self.bytes <= OUTPUT_BYTES
    }

    fn take(&mut self) -> Option<Delivery> {
        if self.cipher.is_none() && self.slots.is_empty() {
            return None;
        }
        self.motion.clear();
        self.bytes = 0;
        Some(Delivery {
            cipher: self.cipher.take(),
            packets: self.slots.drain(..).flatten().collect(),
        })
    }
}

#[derive(Default)]
struct Outbox {
    queue: Mutex<Queue>,
    ready: tokio::sync::Notify,
}

impl Outbox {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_one();
    }
}

/// One connection's output; queued transactions arrive together as one Delivery.
pub(super) struct Deliveries(Arc<Outbox>);

impl Deliveries {
    /// The next Delivery, or None once the connection's output has closed and drained.
    pub(super) async fn recv(&mut self) -> Option<Delivery> {
        loop {
            {
                let mut queue = self.0.lock();
                if let Some(delivery) = queue.take() {
                    return Some(delivery);
                }
                if queue.closed {
                    return None;
                }
            }
            self.0.ready.notified().await;
        }
    }
}

struct Client(Arc<Outbox>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[derive(Default)]
struct State {
    closed: bool,
    clients: HashMap<ConnectionId, Client>,
    router: Router,
    permits: HashMap<ConnectionId, u64>,
    // One entry per commit that still has relays waiting for its packets.
    waiting: BTreeMap<u64, Vec<Relay>>,
    routed: u64,
    relays: Vec<Relay>,
    // Each connection's last queued relay; newer Coalescible Motion replaces it there.
    last_relay: HashMap<ConnectionId, usize>,
}

struct Relay {
    connection: ConnectionId,
    packet: Arc<Packet>,
}

impl Relay {
    fn supersedes(&self, previous: &Self) -> bool {
        self.packet.motion_mover().is_some() && previous.packet.motion_mover().is_some()
    }
}

impl State {
    fn enqueue(&mut self, relay: Relay, ready: &tokio::sync::Notify) {
        if let Some(&index) = self.last_relay.get(&relay.connection) {
            if relay.supersedes(&self.relays[index]) {
                self.relays[index] = relay;
                return;
            }
        }
        if self.relays.is_empty() {
            ready.notify_one();
        }
        self.last_relay.insert(relay.connection, self.relays.len());
        self.relays.push(relay);
    }

    fn commit_routed(&mut self, ready: &tokio::sync::Notify) {
        self.routed += 1;
        if let Some(relays) = self.waiting.remove(&self.routed) {
            for relay in relays {
                self.enqueue(relay, ready);
            }
        }
    }

    // Drain in commit order before the withdrawal, even if another connection caused it.
    fn release_before_withdrawal(&mut self, connection: ConnectionId) {
        self.waiting.retain(|_, held| {
            if held[0].connection != connection {
                return true;
            }
            self.relays.append(held);
            false
        });
    }

    fn remove(&mut self, connection: ConnectionId) {
        self.clients.remove(&connection);
        self.router.clear(connection);
    }

    fn flush_relays(&mut self) {
        self.last_relay.clear();
        let mut deliveries = HashMap::<ConnectionId, Delivery>::new();
        for relay in std::mem::take(&mut self.relays) {
            let Audience::Aoi(aoi) = relay.packet.audience else {
                continue;
            };
            if self.permits.get(&relay.connection) != Some(&aoi.entity_guid) {
                continue;
            }
            let Some(viewers) = self.router.recipients.get(&(aoi.layer, aoi.entity_guid)) else {
                continue;
            };
            for &viewer in viewers {
                if Some(viewer) == aoi.exclude_connection {
                    continue;
                }
                deliveries
                    .entry(viewer)
                    .or_default()
                    .packets
                    .push(relay.packet.clone());
            }
        }
        self.deliver(deliveries);
    }

    fn deliver(&mut self, deliveries: impl IntoIterator<Item = (ConnectionId, Delivery)>) {
        for (connection, delivery) in deliveries {
            let Some(Client(outbox)) = self.clients.get(&connection) else {
                continue;
            };
            if outbox.lock().push(delivery.cipher, delivery.packets) {
                outbox.ready.notify_one();
            } else {
                self.remove(connection);
                log::warn!("native output byte limit reached for connection {connection}");
            }
        }
    }
}

#[derive(Default)]
struct Router {
    recipients: HashMap<(u8, u64), HashSet<ConnectionId>>,
    subjects: HashMap<ConnectionId, HashSet<(u8, u64)>>,
}

impl Router {
    // Applies one transaction's packets in id order; returns each connection's packets in id order.
    fn route(
        &mut self,
        mut packets: Vec<Arc<Packet>>,
        registered: impl Fn(&ConnectionId) -> bool,
    ) -> HashMap<ConnectionId, Vec<Arc<Packet>>> {
        let mut deliveries = HashMap::<ConnectionId, Vec<Arc<Packet>>>::new();
        // Host relays carry id 0 and keep their arrival order.
        packets.sort_by_key(|packet| packet.id);
        for packet in packets {
            match packet.audience {
                Audience::Clear(connection) => self.clear(connection),
                Audience::Connection(connection)
                | Audience::Handoff(Handoff {
                    connection_id: connection,
                    ..
                }) => {
                    deliveries.entry(connection).or_default().push(packet);
                }
                Audience::Aoi(Aoi {
                    layer,
                    entity_guid,
                    exclude_connection,
                }) => {
                    if let Some(viewers) = self.recipients.get(&(layer, entity_guid)) {
                        for connection in viewers {
                            if Some(*connection) != exclude_connection {
                                deliveries
                                    .entry(*connection)
                                    .or_default()
                                    .push(packet.clone());
                            }
                        }
                    }
                }
                Audience::Grant(recipient) => {
                    let connection = recipient.connection_id;
                    if !registered(&connection) {
                        continue;
                    }
                    let subject = (recipient.layer, recipient.entity_guid);
                    self.recipients
                        .entry(subject)
                        .or_default()
                        .insert(connection);
                    self.subjects.entry(connection).or_default().insert(subject);
                    deliveries.entry(connection).or_default().push(packet);
                }
                Audience::Revoke(recipient) => {
                    let connection = recipient.connection_id;
                    let subject = (recipient.layer, recipient.entity_guid);
                    if let Some(recipients) = self.recipients.get_mut(&subject) {
                        recipients.remove(&connection);
                        if recipients.is_empty() {
                            self.recipients.remove(&subject);
                        }
                    }
                    if let Some(subjects) = self.subjects.get_mut(&connection) {
                        subjects.remove(&subject);
                    }
                    deliveries.entry(connection).or_default().push(packet);
                }
            }
        }
        deliveries
    }

    fn clear(&mut self, connection: ConnectionId) {
        if let Some(subjects) = self.subjects.remove(&connection) {
            for subject in subjects {
                if let Some(recipients) = self.recipients.get_mut(&subject) {
                    recipients.remove(&connection);
                    if recipients.is_empty() {
                        self.recipients.remove(&subject);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Feed(
    Mutex<State>,
    tokio::sync::Mutex<()>,
    /// Wakes `send_relays`: the first relay is queued, or the `Feed` closed.
    tokio::sync::Notify,
    Arc<CommitOrder>,
);

pub(super) struct Registration {
    last_commit: Arc<AtomicU64>,
    feed: Arc<Feed>,
    connection_id: ConnectionId,
}

impl Registration {
    /// Hold it while a Character enters the Shard's world. The Shard runs other requests in between.
    /// After `limit` the Character enters without a turn.
    pub(super) async fn entry_turn(
        &self,
        limit: Duration,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        tokio::time::timeout(limit, self.feed.1.lock()).await.ok()
    }

    pub(super) fn permitted_mover(&self) -> Option<u64> {
        self.feed
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .permits
            .get(&self.connection_id)
            .copied()
    }

    /// Relays movement to every AOI recipient while the connection holds a Motion Permit.
    pub(super) fn relay(&self, opcode: u16, movement_info: &[u8]) -> bool {
        let mut state = self
            .feed
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(&mover) = state.permits.get(&self.connection_id) else {
            return false;
        };
        let mut body = Vec::with_capacity(9 + movement_info.len());
        packed_guid(&mut body, mover);
        let offset = body.len();
        body.extend_from_slice(movement_info);
        super::motion::correct_body(&mut body[offset..]);
        let packet = Arc::new(Packet {
            id: 0,
            audience: Audience::Aoi(Aoi {
                layer: WORLD_ENTITY,
                entity_guid: mover,
                exclude_connection: Some(self.connection_id),
            }),
            opcode: Some(opcode),
            body,
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        });
        let relay = Relay {
            connection: self.connection_id,
            packet,
        };
        let after = self.last_commit.load(Ordering::Acquire);
        if after > state.routed {
            // A commit has one caller. Only that caller can queue behind it.
            let waiting = state.waiting.entry(after).or_default();
            if let Some(last) = waiting.last_mut().filter(|last| relay.supersedes(last)) {
                *last = relay;
            } else {
                waiting.push(relay);
            }
        } else {
            state.enqueue(relay, &self.feed.2);
        }
        true
    }
}

fn packed_guid(body: &mut Vec<u8>, guid: u64) {
    let bytes = guid.to_le_bytes();
    let mask = bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte != 0)
        .fold(0u8, |mask, (index, _)| mask | 1 << index);
    body.push(mask);
    body.extend(bytes.iter().filter(|byte| **byte != 0));
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.feed.3.remove(self.connection_id);
        self.feed
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(self.connection_id);
    }
}

struct FeedLifetime(Arc<Feed>);

impl Drop for FeedLifetime {
    fn drop(&mut self) {
        let mut state = self
            .0
             .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.closed = true;
        state.clients.clear();
        self.0 .2.notify_one();
    }
}

/// Sends a relay at once, or `RELAY_FLUSH` after the last ones, so one write carries many movers.
async fn send_relays(feed: Arc<Feed>) {
    while !feed.closed() {
        feed.2.notified().await;
        feed.flush_relays();
        tokio::time::sleep(RELAY_FLUSH).await;
    }
}

impl Feed {
    fn flush_relays(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .flush_relays();
    }

    fn closed(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed
    }

    pub(super) fn register(
        self: &Arc<Self>,
        connection_id: ConnectionId,
    ) -> Result<(Registration, Deliveries)> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ensure!(!state.closed, "native output subscription stopped");
        ensure!(
            !state.clients.contains_key(&connection_id),
            "native connection id collision"
        );
        let outbox = Arc::new(Outbox::default());
        state.clients.insert(connection_id, Client(outbox.clone()));
        Ok((
            Registration {
                last_commit: self.3.register(connection_id),
                feed: self.clone(),
                connection_id,
            },
            Deliveries(outbox),
        ))
    }

    fn apply(&self, message: OutboundMessage) -> Result<bool> {
        let OutboundMessage::V2(message) = message else {
            bail!("native feed requires protocol v2")
        };
        let mut deliveries = HashMap::<ConnectionId, Delivery>::new();
        let mut packets = Vec::<Arc<Packet>>::new();
        let mut permits = Vec::<(MotionPermit, bool)>::new();
        let mut row = |table: &str, bytes: &[u8], insert: bool| -> Result<()> {
            match table {
                "volatile_game_native_motion_permit" => {
                    permits.push((bsatn::from_slice(bytes)?, insert))
                }
                "volatile_game_native_cipher" => {
                    if insert {
                        let cipher: Cipher = bsatn::from_slice(bytes)?;
                        let delivery = deliveries.entry(cipher.connection_id).or_default();
                        ensure!(delivery.cipher.is_none(), "multiple native cipher records");
                        delivery.cipher = Some(cipher);
                    }
                }
                "volatile_game_native_packet" => {
                    if insert {
                        packets.push(Arc::new(bsatn::from_slice(bytes)?));
                    }
                }
                _ => bail!("unexpected native table {table}"),
            }
            Ok(())
        };
        let commit = matches!(&message, v2::ServerMessage::TransactionUpdate(_));
        let initial = matches!(&message, v2::ServerMessage::SubscribeApplied(_));
        match message {
            v2::ServerMessage::SubscribeApplied(applied) => {
                for table in &applied.rows.tables {
                    for bytes in &table.rows {
                        row(table.table.as_ref(), &bytes, true)?;
                    }
                }
            }
            v2::ServerMessage::TransactionUpdate(update) => {
                for query in &update.query_sets {
                    for table in &query.tables {
                        for rows in &table.rows {
                            match rows {
                                v2::TableUpdateRows::PersistentTable(rows) => {
                                    for bytes in &rows.deletes {
                                        row(table.table_name.as_ref(), &bytes, false)?;
                                    }
                                    for bytes in &rows.inserts {
                                        row(table.table_name.as_ref(), &bytes, true)?;
                                    }
                                }
                                v2::TableUpdateRows::EventTable(rows) => {
                                    for bytes in &rows.events {
                                        row(table.table_name.as_ref(), &bytes, true)?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            v2::ServerMessage::SubscriptionError(_) => bail!("native output subscription failed"),
            _ => {}
        }
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = &mut *state;
        for (permit, insert) in &permits {
            let Some(&current) = state.permits.get(&permit.connection_id) else {
                continue;
            };
            let withdrawn = match insert {
                true => permit.character_guid != current,
                false => permit.character_guid == current,
            };
            if withdrawn {
                state.release_before_withdrawal(permit.connection_id);
            }
        }
        // A long fall can send the next movement through the Module while the permit still holds.
        let follows_relay = !state.last_relay.is_empty()
            && packets.iter().any(|packet| {
                let Audience::Aoi(aoi) = packet.audience else {
                    return false;
                };
                aoi.layer == WORLD_ENTITY
                    && aoi
                        .exclude_connection
                        .is_some_and(|id| state.last_relay.contains_key(&id))
                    && packet
                        .opcode
                        .is_some_and(|opcode| super::motion::is_movement(opcode.into()))
            });
        if !permits.is_empty() || follows_relay {
            state.flush_relays();
        }
        for (permit, insert) in permits {
            if insert {
                state
                    .permits
                    .insert(permit.connection_id, permit.character_guid);
            } else if state.permits.get(&permit.connection_id) == Some(&permit.character_guid) {
                state.permits.remove(&permit.connection_id);
            }
        }
        let routed = state
            .router
            .route(packets, |connection| state.clients.contains_key(connection));
        for (connection, packets) in routed {
            deliveries.entry(connection).or_default().packets = packets;
        }
        state.deliver(deliveries);
        if commit {
            state.commit_routed(&self.2);
        }
        Ok(initial)
    }
}

type FeedSlot = Arc<tokio::sync::Mutex<Option<Arc<Feed>>>>;

/// Each Shard's `Feed`; while one Shard's output subscription is created, only its attaches wait.
#[derive(Default)]
struct Feeds(Mutex<BTreeMap<Identity, FeedSlot>>);

impl Feeds {
    /// The Shard's open `Feed`; a miss runs `create` in a task that a cancelled open leaves running.
    async fn open<F>(&self, database: Identity, create: impl FnOnce() -> F) -> Result<Arc<Feed>>
    where
        F: std::future::Future<Output = Result<Arc<Feed>>> + Send + 'static,
    {
        let slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(database)
            .or_default()
            .clone();
        let mut current = slot.lock_owned().await;
        if let Some(feed) = current.as_ref().filter(|feed| !feed.closed()) {
            return Ok(feed.clone());
        }
        let creation = create();
        tokio::spawn(async move {
            let feed = creation.await?;
            *current = Some(feed.clone());
            Ok::<_, anyhow::Error>(feed)
        })
        .await
        .context("native output subscription creation stopped")?
    }
}

pub(super) async fn shared(
    ctx: Arc<StandaloneEnv>,
    database: Identity,
    owner: Identity,
) -> Result<Arc<Feed>> {
    static FEEDS: Feeds = Feeds(Mutex::new(BTreeMap::new()));
    FEEDS
        .open(database, move || async move {
            tokio::time::timeout(Duration::from_secs(10), create(ctx, database, owner))
                .await
                .context("native output subscription timed out")?
        })
        .await
}

async fn create(ctx: Arc<StandaloneEnv>, database: Identity, owner: Identity) -> Result<Arc<Feed>> {
    let db = ctx
        .get_database_by_identity(&database)
        .await?
        .context("native database missing")?;
    let leader = ctx.leader(db.id).await?;
    let mut module_rx = leader.module_watcher().await?;
    let id = ClientActorId {
        identity: owner,
        connection_id: super::new_connection_id(),
        name: ctx.client_actor_index().next_client_name(),
    };
    let auth = ConnectionAuthCtx {
        identity: owner,
        jwt_payload: None,
    };
    let connected =
        ClientConnection::call_client_connected_maybe_reject(&mut module_rx, id, auth.clone())
            .await?;
    let feed = Arc::new(Feed::default());
    let actor_feed = feed.clone();
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (keep, kept) = tokio::sync::oneshot::channel::<()>();
    let client = ClientConnection::spawn(
        id,
        auth,
        AuthCtx::new(owner, owner),
        super::config(),
        leader.replica_id,
        module_rx,
        move |mut client, mut receiver| async move {
            let _client_lifetime = super::ClientLifetime(client.clone());
            let _feed_lifetime = FeedLifetime(actor_feed.clone());
            let process = async move {
                let mut ready = Some(ready_tx);
                let mut messages = Vec::with_capacity(32);
                while receiver.recv_many(&mut messages, 32).await != 0 {
                    for message in messages.drain(..) {
                        match actor_feed.apply(message) {
                            Ok(true) => {
                                if let Some(tx) = ready.take() {
                                    let _ = tx.send(());
                                }
                            }
                            Ok(false) => {}
                            Err(error) => {
                                log::error!("native output subscription: {error:#}");
                                return;
                            }
                        }
                    }
                    tokio::task::yield_now().await;
                }
            };
            tokio::select! {
                _ = process => {},
                // `create` drops `keep` unsent when it does not hand back this `Feed`.
                Err(_) = kept => {},
                _ = client.watch_module_host() => {},
            }
        },
        connected,
    )
    .await;
    client
        .module()
        .subscriptions()
        .track_commits(id, feed.3.clone());
    client
        .subscribe_v2(
            v2::Subscribe {
                request_id: 1,
                query_set_id: v2::QuerySetId::new(1),
                query_strings: vec![
                    "SELECT * FROM game_native_cipher".into(),
                    "SELECT * FROM game_native_packet".into(),
                    "SELECT * FROM game_native_motion_permit".into(),
                ]
                .into_boxed_slice(),
            },
            Instant::now(),
        )
        .await?;
    ready_rx.await?;
    ensure!(keep.send(()).is_ok(), "native output subscription stopped");
    tokio::spawn(send_relays(feed.clone()));
    Ok(feed)
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("native_delivery_rows.rs");

    const CONNECTION: ConnectionId = ConnectionId::from_u128(7);
    const VIEWER: ConnectionId = ConnectionId::from_u128(1);
    const OTHER_VIEWER: ConnectionId = ConnectionId::from_u128(2);
    const EXCLUDED_VIEWER: ConnectionId = ConnectionId::from_u128(3);
    const GAME_OBJECT: u8 = 1;
    const SUBJECT: u64 = 100;
    const OTHER_SUBJECT: u64 = 200;

    fn row(id: u64, audience: Audience, opcode: Option<u16>, body: Vec<u8>) -> Packet {
        Packet {
            id,
            audience,
            opcode,
            body,
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        }
    }

    fn packet(id: u64, audience: Audience) -> Arc<Packet> {
        Arc::new(row(id, audience, None, Vec::new()))
    }

    fn grant(id: u64, connection_id: ConnectionId, entity_guid: u64) -> Arc<Packet> {
        packet(
            id,
            Audience::Grant(Recipient {
                connection_id,
                layer: WORLD_ENTITY,
                entity_guid,
            }),
        )
    }

    fn revoke(id: u64, connection_id: ConnectionId, entity_guid: u64) -> Arc<Packet> {
        packet(
            id,
            Audience::Revoke(Recipient {
                connection_id,
                layer: WORLD_ENTITY,
                entity_guid,
            }),
        )
    }

    fn aoi(id: u64, entity_guid: u64) -> Arc<Packet> {
        packet(
            id,
            Audience::Aoi(Aoi {
                layer: WORLD_ENTITY,
                entity_guid,
                exclude_connection: None,
            }),
        )
    }

    fn route(router: &mut Router, packets: Vec<Arc<Packet>>) -> HashMap<ConnectionId, Vec<u64>> {
        router
            .route(packets, |_| true)
            .into_iter()
            .map(|(connection, packets)| {
                (connection, packets.iter().map(|packet| packet.id).collect())
            })
            .collect()
    }

    fn granted(connections: &[ConnectionId], entity_guid: u64) -> Router {
        let mut router = Router::default();
        let grants = connections
            .iter()
            .zip(1..)
            .map(|(connection, id)| grant(id, *connection, entity_guid))
            .collect();
        route(&mut router, grants);
        router
    }

    fn packet_table(packet: Packet) -> v2::TableUpdate {
        let bytes = bsatn::to_vec(&packet).unwrap();
        let events = v2::BsatnRowList::new(
            spacetimedb_client_api_messages::websocket::v1::RowSizeHint::FixedSize(
                bytes.len().try_into().unwrap(),
            ),
            bytes.into(),
        );
        v2::TableUpdate {
            table_name: "volatile_game_native_packet".into(),
            rows: vec![v2::TableUpdateRows::EventTable(v2::EventTableRows {
                events,
            })]
            .into(),
        }
    }

    fn transaction(packet: Packet) -> OutboundMessage {
        OutboundMessage::V2(v2::ServerMessage::TransactionUpdate(
            v2::TransactionUpdate {
                query_sets: vec![v2::QuerySetUpdate {
                    query_set_id: v2::QuerySetId::new(1),
                    tables: vec![packet_table(packet)].into(),
                }]
                .into(),
            },
        ))
    }

    fn take(deliveries: &Deliveries) -> Option<Delivery> {
        deliveries.0.lock().take()
    }

    fn closed(deliveries: &Deliveries) -> bool {
        deliveries.0.lock().closed
    }

    fn ids(delivery: Delivery) -> Vec<u64> {
        delivery.packets.iter().map(|packet| packet.id).collect()
    }

    fn movement(id: u64, mover: u64, opcode: u16) -> Packet {
        row(
            id,
            Audience::Aoi(Aoi {
                layer: WORLD_ENTITY,
                entity_guid: mover,
                exclude_connection: None,
            }),
            Some(opcode),
            vec![0; 60],
        )
    }

    fn granted_feed(movers: &[u64]) -> (Arc<Feed>, Registration, Deliveries) {
        let feed = Arc::new(Feed::default());
        let (registration, deliveries) = feed.register(VIEWER).unwrap();
        for (id, mover) in (1..).zip(movers) {
            let recipient = Recipient {
                connection_id: VIEWER,
                layer: WORLD_ENTITY,
                entity_guid: *mover,
            };
            feed.3.publish(None);
            feed.apply(transaction(row(
                id,
                Audience::Grant(recipient),
                None,
                Vec::new(),
            )))
            .unwrap();
        }
        take(&deliveries).unwrap();
        (feed, registration, deliveries)
    }

    fn permit(feed: &Feed, connection_id: ConnectionId, character_guid: u64, insert: bool) {
        change_permit(feed, connection_id, character_guid, insert, None);
    }

    fn change_permit(
        feed: &Feed,
        connection_id: ConnectionId,
        character_guid: u64,
        insert: bool,
        packet: Option<Packet>,
    ) {
        let bytes = bsatn::to_vec(&MotionPermit {
            connection_id,
            character_guid,
        })
        .unwrap();
        let rows = |present: bool| {
            let bytes = if present { bytes.clone() } else { Vec::new() };
            v2::BsatnRowList::new(
                spacetimedb_client_api_messages::websocket::v1::RowSizeHint::FixedSize(24),
                bytes.into(),
            )
        };
        let update = v2::TableUpdate {
            table_name: "volatile_game_native_motion_permit".into(),
            rows: vec![v2::TableUpdateRows::PersistentTable(
                v2::PersistentTableRows {
                    inserts: rows(insert),
                    deletes: rows(!insert),
                },
            )]
            .into(),
        };
        let mut tables = vec![update];
        tables.extend(packet.map(packet_table));
        feed.apply(OutboundMessage::V2(v2::ServerMessage::TransactionUpdate(
            v2::TransactionUpdate {
                query_sets: vec![v2::QuerySetUpdate {
                    query_set_id: v2::QuerySetId::new(1),
                    tables: tables.into(),
                }]
                .into(),
            },
        )))
        .unwrap();
    }

    fn relayed(opcode: u16, time: u8) -> Packet {
        let mut packet = movement(2, SUBJECT, opcode);
        if let Audience::Aoi(aoi) = &mut packet.audience {
            aoi.exclude_connection = Some(CONNECTION);
        }
        let mut info = [0; 28];
        info[0] = 1;
        info[4] = time;
        packet.body = [vec![1, SUBJECT as u8], info.to_vec()].concat();
        packet
    }

    fn observed(deliveries: &Deliveries) -> Vec<(u16, u8)> {
        take(deliveries)
            .unwrap()
            .packets
            .iter()
            .map(|packet| (packet.opcode.unwrap(), packet.body[6]))
            .collect()
    }

    #[test]
    fn a_turn_cannot_pass_a_start_stop_jump_or_landing_after_a_permit() {
        for opcode in [0xb5, 0xb7, 0xbb, 0xc9] {
            let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
            let (mover, _receiver) = feed.register(CONNECTION).unwrap();

            // SET_ACTIVE_MOVER committed, but the Feed has not applied the permit yet.
            feed.3.publish(Some(CONNECTION));
            let step = relayed(opcode, 42);
            assert!(!mover.relay(opcode, &step.body[2..]));
            feed.3.publish(Some(CONNECTION));
            permit(&feed, CONNECTION, SUBJECT, true);

            // A relay pass between the two commits used to deliver 43 before 42.
            assert!(mover.relay(0xda, &relayed(0xda, 43).body[2..]));
            feed.flush_relays();
            feed.apply(transaction(step)).unwrap();
            feed.flush_relays();
            assert_eq!(observed(&deliveries), [(opcode, 42), (0xda, 43)]);
        }
    }

    #[test]
    fn a_teleport_acknowledgement_precedes_the_next_turn() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _receiver) = feed.register(CONNECTION).unwrap();
        feed.3.publish(Some(CONNECTION));
        permit(&feed, CONNECTION, SUBJECT, true);

        // The client sees the teleport only after the Feed withdraws its permit.
        feed.3.publish(None);
        permit(&feed, CONNECTION, SUBJECT, false);
        assert!(!super::super::motion::is_movement(0xc7));
        feed.3.publish(Some(CONNECTION));
        assert!(!mover.relay(0xda, &relayed(0xda, 43).body[2..]));
        feed.apply(transaction(relayed(0xc5, 42))).unwrap();
        feed.3.publish(Some(CONNECTION));
        feed.apply(transaction(relayed(0xda, 43))).unwrap();
        assert_eq!(observed(&deliveries), [(0xc5, 42), (0xda, 43)]);
    }

    #[test]
    fn another_callers_teleport_or_logout_ends_the_old_movers_relays() {
        for logout in [false, true] {
            let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
            let (mover, _receiver) = feed.register(CONNECTION).unwrap();
            feed.3.publish(Some(CONNECTION));
            permit(&feed, CONNECTION, SUBJECT, true);

            // The withdrawal and a later answer to the mover have both committed.
            feed.3.publish(Some(OTHER_VIEWER));
            feed.3.publish(Some(CONNECTION));
            assert!(mover.relay(0xda, &relayed(0xda, 43).body[2..]));
            let opcode = if logout { 0xaa } else { 0xc5 };
            let mut end = relayed(opcode, 44);
            if logout {
                drop(mover);
                end.audience = revoke(1, VIEWER, SUBJECT).audience;
            }
            change_permit(&feed, CONNECTION, SUBJECT, false, Some(end));
            assert_eq!(observed(&deliveries), [(0xda, 43), (opcode, 44)]);

            // The same GUID can receive a fresh permit before the next relay pass.
            let answer = row(3, Audience::Connection(CONNECTION), Some(0x1dd), Vec::new());
            if logout {
                feed.apply(transaction(answer)).unwrap();
            } else {
                change_permit(&feed, CONNECTION, SUBJECT, true, Some(answer));
            }
            {
                let state = feed.0.lock().unwrap();
                assert!(state.waiting.is_empty());
                assert!(state.last_relay.is_empty());
                assert!(state.relays.is_empty());
            }
            feed.flush_relays();
            assert!(take(&deliveries).is_none());
        }
    }

    #[test]
    fn a_new_viewer_gets_its_create_then_the_latest_waiting_turn() {
        let feed = Arc::new(Feed::default());
        let (_viewer, deliveries) = feed.register(VIEWER).unwrap();
        let (mover, _receiver) = feed.register(CONNECTION).unwrap();
        feed.3.publish(Some(CONNECTION));
        permit(&feed, CONNECTION, SUBJECT, true);
        feed.3.publish(Some(CONNECTION));
        for time in 42..=44 {
            assert!(mover.relay(0xda, &relayed(0xda, time).body[2..]));
        }
        feed.flush_relays();
        assert!(take(&deliveries).is_none());
        let mut create = relayed(0xa9, 41);
        create.audience = grant(1, VIEWER, SUBJECT).audience;
        feed.apply(transaction(create)).unwrap();
        feed.flush_relays();
        assert_eq!(observed(&deliveries), [(0xa9, 41), (0xda, 44)]);
    }

    #[test]
    fn a_busy_mover_does_not_hold_another_movers_turn() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT, OTHER_SUBJECT]);
        let (busy, _receiver) = feed.register(CONNECTION).unwrap();
        let (free, _other) = feed.register(OTHER_VIEWER).unwrap();
        feed.3.publish(Some(CONNECTION));
        permit(&feed, CONNECTION, SUBJECT, true);
        feed.3.publish(Some(OTHER_VIEWER));
        permit(&feed, OTHER_VIEWER, OTHER_SUBJECT, true);
        feed.3.publish(Some(CONNECTION));
        assert!(busy.relay(0xda, &relayed(0xda, 43).body[2..]));
        assert!(free.relay(0xda, &relayed(0xda, 99).body[2..]));
        feed.flush_relays();
        assert_eq!(observed(&deliveries), [(0xda, 99)]);
        feed.apply(transaction(relayed(0xb5, 42))).unwrap();
        feed.flush_relays();
        assert_eq!(observed(&deliveries), [(0xb5, 42), (0xda, 43)]);
    }

    #[test]
    fn a_module_landing_cannot_pass_a_host_jump() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _receiver) = feed.register(CONNECTION).unwrap();
        feed.3.publish(Some(CONNECTION));
        permit(&feed, CONNECTION, SUBJECT, true);
        assert!(mover.relay(0xbb, &relayed(0xbb, 42).body[2..]));
        feed.3.publish(Some(CONNECTION));
        feed.apply(transaction(relayed(0xc9, 43))).unwrap();
        feed.flush_relays();
        assert_eq!(observed(&deliveries), [(0xbb, 42), (0xc9, 43)]);
    }

    #[test]
    fn relay_cancels_opposing_turns_and_preserves_the_pose() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _receiver) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let mut info = [0; 28];
        info[0] = 0x31; // Forward and both turns.
        info[4] = 42;
        assert!(mover.relay(0x0ee, &info));
        feed.flush_relays();
        let relayed = take(&deliveries).unwrap().packets;
        info[0] = 1;
        assert_eq!(&relayed[0].body[2..], &info);
    }

    #[test]
    fn permitted_movement_reaches_its_movers_aoi_recipients_only() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        let info = [1, 2, 3];
        assert!(!mover.relay(0x0ee, &info));
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        assert!(mover.relay(0x0ee, &info));
        feed.flush_relays();
        let relayed = take(&deliveries).unwrap().packets;
        assert_eq!(relayed.len(), 1);
        assert_eq!(relayed[0].opcode, Some(0x0ee));
        assert_eq!(relayed[0].body, [0b1, 100, 1, 2, 3]);
        assert!(take(&mover_deliveries).is_none());
        permit(&feed, OTHER_VIEWER, SUBJECT, false);
        assert!(!mover.relay(0x0ee, &info));
    }

    #[test]
    fn a_movers_queued_relays_keep_its_transitions_and_go_out_before_its_permit_changes() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        for (opcode, info) in [(0x0ee, 1), (0x0ee, 2), (0x0bb, 3), (0x0da, 4), (0x0ee, 5)] {
            assert!(mover.relay(opcode, &[info]));
        }
        let relays = |packets: &mut dyn Iterator<Item = &Arc<Packet>>| -> Vec<_> {
            packets
                .map(|packet| (packet.opcode, packet.body[2]))
                .collect()
        };
        assert_eq!(
            relays(
                &mut feed
                    .0
                    .lock()
                    .unwrap()
                    .relays
                    .iter()
                    .map(|relay| &relay.packet)
            ),
            [(Some(0x0ee), 2), (Some(0x0bb), 3), (Some(0x0ee), 5)]
        );
        permit(&feed, OTHER_VIEWER, SUBJECT, false);
        assert_eq!(
            relays(&mut take(&deliveries).unwrap().packets.iter()),
            [(Some(0x0bb), 3), (Some(0x0ee), 5)]
        );
    }

    #[test]
    fn all_observers_receive_every_queued_heartbeat() {
        let feed = Arc::new(Feed::default());
        let (near, near_deliveries) = feed.register(VIEWER).unwrap();
        let (far, far_deliveries) = feed.register(CONNECTION).unwrap();
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        for (id, viewer) in [(1, VIEWER), (2, CONNECTION)] {
            let recipient = Recipient {
                connection_id: viewer,
                layer: WORLD_ENTITY,
                entity_guid: SUBJECT,
            };
            feed.apply(transaction(row(
                id,
                Audience::Grant(recipient),
                None,
                Vec::new(),
            )))
            .unwrap();
        }
        take(&near_deliveries);
        take(&far_deliveries);
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        permit(&feed, VIEWER, 300, true);
        permit(&feed, CONNECTION, 400, true);
        assert!(near.relay(0x0b5, &[0]));
        assert!(far.relay(0x0b5, &[0]));
        let received = |opcodes: &[u16]| {
            for &opcode in opcodes {
                assert!(mover.relay(opcode, &[0]));
            }
            feed.flush_relays();
            [&near_deliveries, &far_deliveries]
                .map(|deliveries| take(deliveries).map_or(0, |delivery| delivery.packets.len()))
        };
        let heartbeats = (0..8).fold([0, 0], |[near, far], _| {
            let [a, b] = received(&[0x0ee]);
            [near + a, far + b]
        });
        assert_eq!(heartbeats, [8, 8]);
        assert_eq!(received(&[0x0da]), [1, 1]);
        assert_eq!(received(&[0x0da, 0x0ee]), [1, 1]);
        let paired = (0..4).fold([0, 0], |[near, far], _| {
            let [a, b] = received(&[0x0ee, 0x0ee]);
            [near + a, far + b]
        });
        assert_eq!(paired, [4, 4]);
        let facing = |orientation: f32| {
            let mut info = vec![0; 28];
            info[20..24].copy_from_slice(&orientation.to_le_bytes());
            info
        };
        let heartbeat = |orientation: f32| {
            assert!(mover.relay(0x0ee, &facing(orientation)));
            feed.flush_relays();
            [&near_deliveries, &far_deliveries]
                .map(|deliveries| take(deliveries).map_or(0, |delivery| delivery.packets.len()))
        };
        assert_eq!(heartbeat(0.0), [1, 1]);
        assert_eq!(heartbeat(0.1), [1, 1]);
        assert_eq!(heartbeat(0.5), [1, 1]);
    }

    #[tokio::test]
    async fn a_relay_goes_out_at_once_and_the_next_one_waits_for_the_interval() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let lifetime = FeedLifetime(feed.clone());
        let sending = tokio::spawn(send_relays(feed.clone()));
        assert!(mover.relay(0x0ee, &[1]));
        tokio::task::yield_now().await;
        assert_eq!(take(&deliveries).unwrap().packets.len(), 1);
        assert!(mover.relay(0x0ee, &[2]));
        tokio::task::yield_now().await;
        assert!(take(&deliveries).is_none());
        // Then `send_relays` has nothing to do, so only the end of the feed can wake it.
        tokio::time::sleep(RELAY_FLUSH * 4).await;
        assert_eq!(take(&deliveries).unwrap().packets[0].body[2], 2);
        drop(lifetime);
        tokio::time::timeout(Duration::from_secs(5), sending)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_relay_goes_out_after_a_permit_change_sent_the_queued_ones() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let sending = tokio::spawn(send_relays(feed.clone()));
        assert!(mover.relay(0x0ee, &[1]));
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        assert_eq!(take(&deliveries).unwrap().packets[0].body[2], 1);
        // `send_relays` wakes for the first relay and finds an empty queue.
        tokio::time::sleep(RELAY_FLUSH * 4).await;
        assert!(take(&deliveries).is_none());
        assert!(mover.relay(0x0ee, &[2]));
        tokio::task::yield_now().await;
        assert_eq!(take(&deliveries).unwrap().packets[0].body[2], 2);
        sending.abort();
    }

    #[test]
    fn queued_transactions_arrive_together_in_id_order() {
        let feed = Arc::new(Feed::default());
        let (_registration, deliveries) = feed.register(CONNECTION).unwrap();
        for _ in 0..2 {
            for sequence in 0u32..256 {
                feed.apply(transaction(row(
                    u64::from(sequence),
                    Audience::Connection(CONNECTION),
                    Some(0x1dd),
                    sequence.to_le_bytes().to_vec(),
                )))
                .unwrap();
            }
            let bodies: Vec<_> = take(&deliveries)
                .unwrap()
                .packets
                .iter()
                .map(|packet| packet.body.clone())
                .collect();
            let sent: Vec<_> = (0u32..256)
                .map(|sequence| sequence.to_le_bytes().to_vec())
                .collect();
            assert_eq!(bodies, sent);
            assert!(take(&deliveries).is_none());
        }
    }

    #[test]
    fn output_budget_closes_only_the_slow_reader() {
        for (messages, opcode, body_size) in [(40, Some(0x180), 60_000), (32_768, None, 0)] {
            let feed = Arc::new(Feed::default());
            let (_slow_registration, slow) = feed.register(VIEWER).unwrap();
            let (_fast_registration, fast) = feed.register(OTHER_VIEWER).unwrap();
            for id in 0..messages {
                for connection in [VIEWER, OTHER_VIEWER] {
                    feed.apply(transaction(row(
                        id,
                        Audience::Connection(connection),
                        opcode,
                        vec![0; body_size],
                    )))
                    .unwrap();
                }
                assert_eq!(ids(take(&fast).unwrap()), [id]);
            }
            assert!(take(&slow).is_some());
            assert!(closed(&slow));
            assert!(!closed(&fast));
            assert!(take(&fast).is_none());
        }
    }

    #[test]
    fn queued_motion_gives_way_to_its_movers_newer_motion() {
        let (feed, _registration, deliveries) = granted_feed(&[SUBJECT, OTHER_SUBJECT]);
        for packet in [
            movement(3, SUBJECT, 0x0ee),
            movement(4, OTHER_SUBJECT, 0x0ee),
            movement(5, SUBJECT, 0x0b7),
            movement(6, SUBJECT, 0x0ee),
            movement(7, SUBJECT, 0x0da),
        ] {
            feed.apply(transaction(packet)).unwrap();
        }
        assert_eq!(ids(take(&deliveries).unwrap()), [4, 5, 7]);
    }

    #[test]
    fn slow_reader_of_motion_alone_stays_connected_and_gets_the_latest() {
        let (feed, _registration, deliveries) = granted_feed(&[SUBJECT]);
        let heartbeats = 50_000;
        for id in 2..2 + heartbeats {
            feed.apply(transaction(movement(id, SUBJECT, 0x0ee)))
                .unwrap();
        }
        assert!(!closed(&deliveries));
        assert_eq!(ids(take(&deliveries).unwrap()), [heartbeats + 1]);
    }

    #[test]
    fn packets_reach_their_connection_in_id_order() {
        let mut router = Router::default();
        let routed = route(
            &mut router,
            vec![
                packet(5, Audience::Connection(VIEWER)),
                packet(2, Audience::Connection(VIEWER)),
                packet(9, Audience::Connection(VIEWER)),
            ],
        );
        assert_eq!(routed, HashMap::from([(VIEWER, vec![2, 5, 9])]));
    }

    #[test]
    fn grant_delivers_its_create_before_packets_through_it() {
        let mut router = Router::default();
        let routed = route(
            &mut router,
            vec![aoi(2, SUBJECT), grant(1, VIEWER, SUBJECT)],
        );
        assert_eq!(routed, HashMap::from([(VIEWER, vec![1, 2])]));
        let later = route(&mut router, vec![aoi(3, SUBJECT)]);
        assert_eq!(later, HashMap::from([(VIEWER, vec![3])]));
    }

    #[test]
    fn packet_before_a_grant_in_id_order_does_not_use_it() {
        let mut router = Router::default();
        let routed = route(
            &mut router,
            vec![grant(2, VIEWER, SUBJECT), aoi(1, SUBJECT)],
        );
        assert_eq!(routed, HashMap::from([(VIEWER, vec![2])]));
    }

    #[test]
    fn grant_for_an_unregistered_connection_is_dropped() {
        let mut router = Router::default();
        let routed = router.route(vec![grant(1, VIEWER, SUBJECT)], |_| false);
        assert!(routed.is_empty());
        assert!(route(&mut router, vec![aoi(2, SUBJECT)]).is_empty());
    }

    #[test]
    fn grant_covers_only_its_layer() {
        let mut router = granted(&[VIEWER], SUBJECT);
        let other_layer = packet(
            10,
            Audience::Aoi(Aoi {
                layer: GAME_OBJECT,
                entity_guid: SUBJECT,
                exclude_connection: None,
            }),
        );
        assert!(route(&mut router, vec![other_layer]).is_empty());
    }

    #[test]
    fn revoke_removes_its_recipient_before_later_packets() {
        let mut router = granted(&[VIEWER], SUBJECT);
        let routed = route(
            &mut router,
            vec![
                aoi(12, SUBJECT),
                revoke(11, VIEWER, SUBJECT),
                aoi(10, SUBJECT),
            ],
        );
        assert_eq!(routed, HashMap::from([(VIEWER, vec![10, 11])]));
        assert!(route(&mut router, vec![aoi(13, SUBJECT)]).is_empty());
    }

    #[test]
    fn revoke_keeps_other_recipients_and_subjects() {
        let mut router = granted(&[VIEWER, OTHER_VIEWER], SUBJECT);
        route(&mut router, vec![grant(10, VIEWER, OTHER_SUBJECT)]);
        route(&mut router, vec![revoke(11, VIEWER, SUBJECT)]);
        let routed = route(&mut router, vec![aoi(12, SUBJECT), aoi(13, OTHER_SUBJECT)]);
        assert_eq!(
            routed,
            HashMap::from([(VIEWER, vec![13]), (OTHER_VIEWER, vec![12])])
        );
    }

    #[test]
    fn clear_removes_every_grant_of_its_connection() {
        let mut router = granted(&[VIEWER, OTHER_VIEWER], SUBJECT);
        route(&mut router, vec![grant(10, VIEWER, OTHER_SUBJECT)]);
        let routed = route(
            &mut router,
            vec![
                aoi(12, SUBJECT),
                packet(11, Audience::Clear(VIEWER)),
                aoi(13, OTHER_SUBJECT),
                packet(14, Audience::Connection(VIEWER)),
            ],
        );
        assert_eq!(
            routed,
            HashMap::from([(VIEWER, vec![14]), (OTHER_VIEWER, vec![12])])
        );
    }

    #[test]
    fn aoi_packet_reaches_every_recipient_except_the_excluded_connection() {
        let mut router = granted(&[EXCLUDED_VIEWER, VIEWER, OTHER_VIEWER], SUBJECT);
        let excluding = packet(
            10,
            Audience::Aoi(Aoi {
                layer: WORLD_ENTITY,
                entity_guid: SUBJECT,
                exclude_connection: Some(EXCLUDED_VIEWER),
            }),
        );
        let routed = route(&mut router, vec![excluding]);
        assert_eq!(
            routed,
            HashMap::from([(VIEWER, vec![10]), (OTHER_VIEWER, vec![10])])
        );
    }

    #[test]
    fn handoff_reaches_its_connection_in_id_order() {
        let mut router = Router::default();
        let handoff = packet(
            6,
            Audience::Handoff(Handoff {
                connection_id: VIEWER,
                database: Identity::from_byte_array([9; 32]),
            }),
        );
        let routed = route(
            &mut router,
            vec![
                packet(7, Audience::Connection(VIEWER)),
                handoff,
                packet(5, Audience::Connection(VIEWER)),
            ],
        );
        assert_eq!(routed, HashMap::from([(VIEWER, vec![5, 6, 7])]));
    }

    #[test]
    fn aoi_packet_without_recipients_reaches_nobody() {
        let mut router = granted(&[VIEWER], SUBJECT);
        assert!(route(&mut router, vec![aoi(10, OTHER_SUBJECT)]).is_empty());
    }

    #[test]
    fn module_cipher_row_decodes() {
        let cipher = Cipher {
            connection_id: CONNECTION,
            username: "AB".into(),
            session_key: vec![1, 2],
            client_seed: 9,
            client_proof: vec![3],
        };
        assert_eq!(bsatn::from_slice::<Cipher>(CIPHER).unwrap(), cipher);
        assert_eq!(bsatn::to_vec(&cipher).unwrap(), CIPHER);
    }

    #[test]
    fn module_motion_permit_row_decodes() {
        let permit = MotionPermit {
            connection_id: CONNECTION,
            character_guid: 8,
        };
        assert_eq!(
            bsatn::from_slice::<MotionPermit>(MOTION_PERMIT).unwrap(),
            permit
        );
    }

    #[test]
    fn module_packet_rows_decode() {
        let recipient = Recipient {
            connection_id: CONNECTION,
            layer: 2,
            entity_guid: 8,
        };
        let rows = [
            (
                Packet {
                    close_after: true,
                    not_before_micros: 6,
                    ..row(1, Audience::Connection(CONNECTION), Some(0x1dd), vec![42])
                },
                CONNECTION_PACKET,
            ),
            (
                Packet {
                    authentication_complete: true,
                    ..row(
                        2,
                        Audience::Aoi(Aoi {
                            layer: 1,
                            entity_guid: 8,
                            exclude_connection: Some(CONNECTION),
                        }),
                        Some(0xb5),
                        vec![43, 44],
                    )
                },
                AOI_PACKET,
            ),
            (
                row(3, Audience::Grant(recipient), None, Vec::new()),
                GRANT_PACKET,
            ),
            (
                row(4, Audience::Revoke(recipient), Some(0xaa), vec![8]),
                REVOKE_PACKET,
            ),
            (
                row(5, Audience::Clear(CONNECTION), None, Vec::new()),
                CLEAR_PACKET,
            ),
            (
                row(
                    6,
                    Audience::Handoff(Handoff {
                        connection_id: CONNECTION,
                        database: Identity::from_byte_array([9; 32]),
                    }),
                    None,
                    Vec::new(),
                ),
                HANDOFF_PACKET,
            ),
        ];
        for (expected, fixture) in rows {
            assert_eq!(bsatn::from_slice::<Packet>(fixture).unwrap(), expected);
            assert_eq!(bsatn::to_vec(&expected).unwrap(), fixture);
        }
    }

    #[tokio::test]
    async fn world_entries_run_one_at_a_time_and_one_that_gives_up_holds_up_nobody() {
        const LIMIT: Duration = Duration::from_secs(60);
        async fn waits(entry: std::pin::Pin<&mut impl std::future::Future>) -> bool {
            tokio::select! {
                biased;
                _ = entry => false,
                _ = std::future::ready(()) => true,
            }
        }
        let feed = Arc::new(Feed::default());
        let [first, second, third, fourth] =
            [1, 2, 3, 4].map(|id| feed.register(ConnectionId::from_u128(id)).unwrap().0);
        let entering = first.entry_turn(LIMIT).await;
        let mut gave_up = Box::pin(second.entry_turn(LIMIT));
        let mut next = Box::pin(third.entry_turn(LIMIT));
        let mut last = Box::pin(fourth.entry_turn(LIMIT));
        assert!(waits(gave_up.as_mut()).await);
        assert!(waits(next.as_mut()).await);
        assert!(waits(last.as_mut()).await);
        drop(gave_up);
        drop(entering);
        assert!(waits(last.as_mut()).await);
        let entering = next.await;
        assert!(waits(last.as_mut()).await);
        drop(entering);
        assert!(!waits(last.as_mut()).await);
    }

    #[tokio::test]
    async fn a_world_entry_that_never_ends_holds_up_the_next_one_only_for_the_limit() {
        let feed = Arc::new(Feed::default());
        let [first, second] =
            [1, 2].map(|id| feed.register(ConnectionId::from_u128(id)).unwrap().0);
        let _entering = first.entry_turn(Duration::from_secs(60)).await.unwrap();
        assert!(second.entry_turn(Duration::from_millis(1)).await.is_none());
    }

    fn shard(byte: u8) -> Identity {
        Identity::from_byte_array([byte; 32])
    }

    fn created() -> Result<Arc<Feed>> {
        Ok(Arc::new(Feed::default()))
    }

    fn not_created() -> Result<Arc<Feed>> {
        bail!("the Shard's output subscription was created again")
    }

    fn panicked() -> Result<Arc<Feed>> {
        panic!("the Shard's output subscription creation panicked")
    }

    #[tokio::test]
    async fn attaches_to_one_shard_wait_for_its_feed_and_share_it() {
        let feeds = Feeds::default();
        let (started, creating) = tokio::sync::oneshot::channel();
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        let mut first = std::pin::pin!(feeds.open(shard(1), || async move {
            started.send(()).unwrap();
            finished.await.unwrap();
            created()
        }));
        tokio::select! {
            _ = &mut first => panic!("the first attach did not wait for its creation"),
            started = creating => started.unwrap(),
        }
        let mut second = std::pin::pin!(feeds.open(shard(1), || async { not_created() }));
        tokio::select! {
            biased;
            _ = &mut second => panic!("the second attach did not wait for the creation"),
            _ = std::future::ready(()) => {}
        }
        finish.send(()).unwrap();
        let (first, second) = tokio::join!(first, second);
        assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()));
    }

    #[tokio::test]
    async fn an_attach_that_stops_waiting_leaves_the_creation_to_finish_for_the_next() {
        let feeds = Feeds::default();
        let (started, creating) = tokio::sync::oneshot::channel();
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        let feed = Arc::new(Feed::default());
        let gave_up = feeds.open(shard(1), {
            let feed = feed.clone();
            || async move {
                started.send(()).unwrap();
                finished.await.unwrap();
                Ok::<_, anyhow::Error>(feed)
            }
        });
        tokio::select! {
            _ = gave_up => panic!("the attach did not wait for its creation"),
            started = creating => started.unwrap(),
        }
        finish.send(()).unwrap();
        let opened = feeds
            .open(shard(1), || async { not_created() })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&opened, &feed));
    }

    #[tokio::test]
    async fn a_shard_creating_its_feed_does_not_delay_attaches_to_another() {
        let feeds = Arc::new(Feeds::default());
        let (started, creating) = tokio::sync::oneshot::channel();
        let slow = tokio::spawn({
            let feeds = feeds.clone();
            async move {
                feeds
                    .open(shard(1), || async move {
                        started.send(()).unwrap();
                        std::future::pending::<Result<Arc<Feed>>>().await
                    })
                    .await
            }
        });
        creating.await.unwrap();
        let other = tokio::time::timeout(
            Duration::from_secs(5),
            feeds.open(shard(2), || async { created() }),
        )
        .await;
        assert!(other.is_ok_and(|feed| feed.is_ok()));
        slow.abort();
    }

    #[tokio::test]
    async fn a_failed_or_panicked_creation_leaves_the_next_attach_to_create() {
        let feeds = Feeds::default();
        let failed = feeds.open(shard(1), || async { not_created() }).await;
        assert!(failed.is_err());
        let panicked = feeds.open(shard(1), || async { panicked() }).await;
        assert!(panicked.is_err());
        let feed = Arc::new(Feed::default());
        let opened = feeds
            .open(shard(1), {
                let feed = feed.clone();
                || async move { Ok::<_, anyhow::Error>(feed) }
            })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&opened, &feed));
    }

    #[tokio::test]
    async fn a_closed_feed_is_replaced_once() {
        let feeds = Feeds::default();
        let stopped = feeds.open(shard(1), || async { created() }).await.unwrap();
        drop(FeedLifetime(stopped.clone()));
        let replaced = feeds.open(shard(1), || async { created() }).await.unwrap();
        assert!(!Arc::ptr_eq(&stopped, &replaced));
        let kept = feeds
            .open(shard(1), || async { not_created() })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&replaced, &kept));
    }
}
