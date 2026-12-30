use std::collections::{BTreeMap, VecDeque};
use std::future::{poll_fn, Future};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use spacetimedb::host::native::{live_commits, CommitOrder, LiveCommit, LiveCommits};
use spacetimedb::host::ModuleHost;
use spacetimedb_client_api::{ControlStateReadAccess, NodeDelegate};
use spacetimedb_data_structures::map::{HashMap, HashSet};
use spacetimedb_lib::{bsatn, ConnectionId, Identity, SpacetimeType};
use tokio::sync::{mpsc::Receiver, watch};

use super::sockets::World;
use super::wire::Line;
use crate::StandaloneEnv;

const WORLD_ENTITY: u8 = 0;

const TABLES: [&str; 3] = [
    "volatile_game_native_motion_permit",
    "volatile_game_native_cipher",
    "volatile_game_native_packet",
];
const PERMITS: usize = 0;
const CIPHERS: usize = 1;
const PACKETS: usize = 2;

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

    /// Whether more than the write follows from this packet.
    fn needs_session(&self) -> bool {
        self.close_after || self.handoff().is_some() || super::changes_silence(self.opcode)
    }
}

const OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const RELAY_FLUSH: Duration = Duration::from_millis(20);
/// After relays went to `CROWD` connections. A crowd gives each write enough movers, and writes cost most.
const CROWD_FLUSH: Duration = Duration::from_millis(28);
const CROWD: usize = 150;
/// On a busy Shard, a connection whose last write carried this many relays sees a crowd. It then sits out
/// `CROWD_PAUSES` times that relays go out: a write costs more than its bytes, and a crowd fills the later
/// one with more movers.
const CROWD_RELAYS: usize = 5;
const CROWD_PAUSES: u8 = 1;
const SLOT_BYTES: usize = std::mem::size_of::<Option<Arc<Packet>>>();

#[derive(Default)]
pub(super) struct Delivery {
    /// The end of an earlier write, which the socket did not take yet.
    pub unsent: Vec<u8>,
    pub cipher: Option<Cipher>,
    pub packets: Vec<Arc<Packet>>,
}

/// When a connection's queued output goes out.
#[derive(Clone, Copy, PartialEq)]
enum Due {
    ThisTurn,
    /// With the connection's next relays.
    NextRelays,
}

/// Output one connection has not taken yet; superseded Coalescible Motion leaves an empty slot.
#[derive(Default)]
struct Queue {
    /// The Feed borrows the line while the World Session waits for output.
    line: Option<Line>,
    needs_session: bool,
    /// The list of `State` that has this connection, if one does.
    due: Option<Due>,
    unsent: Vec<u8>,
    cipher: Option<Cipher>,
    slots: VecDeque<Option<Arc<Packet>>>,
    motion: HashMap<u64, usize>,
    bytes: usize,
    closed: bool,
    /// How many relays the next write carries.
    relays: usize,
    sits_out: u8,
}

impl Queue {
    /// A rejected transaction closes the connection. Earlier queued frames can still drain.
    fn push(&mut self, cipher: Option<Cipher>, packets: Vec<Arc<Packet>>) -> bool {
        if let Some(cipher) = cipher {
            if self.cipher.is_some() || self.bytes + cipher.size() > OUTPUT_BYTES {
                return false;
            }
            self.bytes += cipher.size();
            self.cipher = Some(cipher);
            self.needs_session = true;
        }
        // Keep each commit's framing. A later commit in this turn may share the write.
        if self.can_frame() && packets.iter().all(|packet| !packet.needs_session()) {
            if let Some(line) = &mut self.line {
                if let Err(error) = line.frame(&mut self.unsent, packets) {
                    self.unsent.truncate(self.bytes);
                    log::debug!("native world output: {error:#}");
                    return false;
                }
                return self.accept_frames();
            }
        }
        for packet in packets {
            if let Some(mover) = packet.motion_mover() {
                if let Some(previous) = self.motion.insert(mover, self.slots.len()) {
                    if let Some(superseded) = self.slots[previous].take() {
                        self.bytes -= superseded.size();
                    }
                }
            }
            let bytes = self.bytes + SLOT_BYTES + packet.size();
            if bytes > OUTPUT_BYTES {
                return false;
            }
            self.needs_session |= packet.needs_session();
            self.bytes = bytes;
            self.slots.push_back(Some(packet));
        }
        true
    }

    fn accept_frames(&mut self) -> bool {
        if self.unsent.len() > OUTPUT_BYTES {
            // A previous commit may already have scheduled this write.
            self.unsent.truncate(self.bytes);
            return false;
        }
        self.bytes = self.unsent.len();
        true
    }

    fn can_frame(&self) -> bool {
        !self.needs_session
            && self.slots.is_empty()
            && (self.unsent.is_empty() || self.due.is_some())
    }

    /// Append to earlier frames that are due, never to a blocked write.
    fn push_relays<'a>(&mut self, relays: impl ExactSizeIterator<Item = &'a Arc<Packet>>) -> bool {
        self.relays += relays.len();
        let direct = self.can_frame();
        match &mut self.line {
            Some(line) if direct => {
                line.encode(&mut self.unsent, relays);
                self.accept_frames()
            }
            _ => self.push(None, relays.cloned().collect()),
        }
    }

    fn take(&mut self) -> Option<Delivery> {
        if self.cipher.is_none() && self.slots.is_empty() && self.unsent.is_empty() {
            return None;
        }
        self.motion.clear();
        self.bytes = 0;
        self.needs_session = false;
        let crowd = std::mem::take(&mut self.relays) >= CROWD_RELAYS;
        self.sits_out = if crowd { CROWD_PAUSES } else { 0 };
        Some(Delivery {
            unsent: std::mem::take(&mut self.unsent),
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

    /// Only the World Session can handle control packets and wait for a blocked socket.
    fn flush(&self) {
        let mut queue = self.lock();
        queue.due = None;
        if queue.line.is_some() && !queue.needs_session {
            let Delivery {
                unsent, packets, ..
            } = queue.take().unwrap_or_default();
            let line = queue.line.as_mut().expect("nobody else takes the line");
            match line.try_send(unsent, packets) {
                Ok(unsent) if unsent.is_empty() => {
                    if unsent.capacity() <= super::RETAINED_BUFFER_BYTES {
                        queue.unsent = unsent;
                    }
                    return;
                }
                Ok(unsent) => {
                    queue.bytes = unsent.len();
                    queue.unsent = unsent;
                }
                Err(error) => {
                    log::debug!("native world output: {error:#}");
                    queue.closed = true;
                }
            }
        }
        drop(queue);
        self.ready.notify_one();
    }
}

/// One connection's output; queued transactions arrive together as one Delivery.
pub(super) struct Deliveries(Arc<Outbox>);

impl Deliveries {
    /// The next Delivery, or None once the connection's output has closed and drained. While it waits,
    /// the Feed can send ordinary packets directly.
    pub(super) async fn recv(&mut self, line: &mut Option<Line>) -> Option<Delivery> {
        loop {
            {
                let mut queue = self.0.lock();
                if queue.line.is_some() {
                    *line = queue.line.take();
                }
                if let Some(delivery) = queue.take() {
                    return Some(delivery);
                }
                if queue.closed {
                    return None;
                }
                queue.line = line.take();
            }
            self.0.ready.notified().await;
        }
    }
}

struct Client(Arc<Outbox>, Vec<usize>);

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
    held: BTreeMap<u64, Vec<Relay>>,
    routed: u64,
    relays: Vec<Relay>,
    newest_motion: HashMap<u64, usize>,
    viewers: Vec<ConnectionId>,
    /// Who gets a write in this turn, and who gets one with its next relays.
    ready: Vec<Arc<Outbox>>,
    waiting: Vec<Arc<Outbox>>,
    /// Whether output waits for the next relays, so that one write carries both.
    busy: bool,
    // Each connection's last queued relay; newer Coalescible Motion replaces it there.
    last_relay: HashMap<ConnectionId, usize>,
}

struct Relay {
    connection: ConnectionId,
    mover: u64,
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
        if let Some(relays) = self.held.remove(&self.routed) {
            for relay in relays {
                self.enqueue(relay, ready);
            }
        }
    }

    // Drain in commit order before the withdrawal, even if another connection caused it.
    fn release_before_withdrawal(&mut self, connection: ConnectionId) {
        self.held.retain(|_, held| {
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

    /// Keep each viewer's scratch space from one relay pass for the next.
    fn queue_relays(&mut self) -> usize {
        self.last_relay.clear();
        let mut relays = std::mem::take(&mut self.relays);
        relays.retain(|relay| self.permits.get(&relay.connection) == Some(&relay.mover));
        self.newest_motion.clear();
        for (index, relay) in relays.iter().enumerate() {
            if let Some(mover) = relay.packet.motion_mover() {
                self.newest_motion.insert(mover, index);
            }
        }
        for (index, relay) in relays.iter().enumerate() {
            if relay
                .packet
                .motion_mover()
                .is_some_and(|mover| self.newest_motion[&mover] != index)
            {
                continue;
            }
            let viewers = self.router.recipients.get(&(WORLD_ENTITY, relay.mover));
            for &viewer in viewers.into_iter().flatten() {
                if viewer == relay.connection {
                    continue;
                }
                if let Some(client) = self.clients.get_mut(&viewer) {
                    if client.1.is_empty() {
                        self.viewers.push(viewer);
                    }
                    client.1.push(index);
                }
            }
        }
        let mut viewers = std::mem::take(&mut self.viewers);
        let count = viewers.len();
        for viewer in viewers.drain(..) {
            let due = self.due();
            self.queue(viewer, due, |queue, indices| {
                queue.push_relays(indices.drain(..).map(|index| &relays[index].packet))
            });
        }
        self.viewers = viewers;
        relays.clear();
        self.relays = relays;
        count
    }

    /// When output goes out that nobody asked for.
    fn due(&self) -> Due {
        match self.busy {
            true => Due::NextRelays,
            false => Due::ThisTurn,
        }
    }

    /// One write takes all that is due, including earlier unsent bytes. What the World Session has to handle
    /// never waits.
    fn queue(
        &mut self,
        connection: ConnectionId,
        due: Due,
        push: impl FnOnce(&mut Queue, &mut Vec<usize>) -> bool,
    ) {
        let Some(Client(outbox, indices)) = self.clients.get_mut(&connection) else {
            return;
        };
        let mut queue = outbox.lock();
        if !push(&mut queue, indices) {
            drop(queue);
            self.remove(connection);
            log::warn!("could not queue native output for connection {connection}");
            return;
        }
        if queue.due == Some(Due::ThisTurn) {
            return;
        }
        if due == Due::ThisTurn || queue.needs_session {
            if queue.due.replace(Due::ThisTurn).is_some() {
                self.waiting.retain(|waiting| !Arc::ptr_eq(waiting, outbox));
            }
            self.ready.push(outbox.clone());
        } else if queue.due.replace(Due::NextRelays).is_none() {
            self.waiting.push(outbox.clone());
        }
    }

    /// Who does not sit out gets a write in this turn.
    fn relays_are_due(&mut self) {
        let Self {
            waiting,
            ready,
            busy,
            ..
        } = self;
        waiting.retain(|outbox| {
            let mut queue = outbox.lock();
            let sits_out = *busy && queue.sits_out > 0;
            queue.sits_out = queue.sits_out.saturating_sub(1);
            if !sits_out {
                queue.due = Some(Due::ThisTurn);
                ready.push(outbox.clone());
            }
            sits_out
        });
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
        let mut deliveries = HashMap::<ConnectionId, Vec<Arc<Packet>>>::default();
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
    /// Wakes `send_relays`: the first relay or other output waits for it, or the `Feed` closed.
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
            mover,
            packet,
        };
        let after = self.last_commit.load(Ordering::Acquire);
        if after > state.routed {
            // A commit has one caller. Only that caller can queue behind it.
            let waiting = state.held.entry(after).or_default();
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

/// Sends a relay at once, or `RELAY_FLUSH` or `CROWD_FLUSH` after the last ones, so one write carries
/// many movers. On a busy Shard, other output comes along, and the pause is always `RELAY_FLUSH`. In the
/// middle of it a Beat starts, so that the next write carries its output.
/// `run_moves` returns whether the Shard is busy.
async fn send_relays(feed: Arc<Feed>, run_moves: impl Fn() -> bool) {
    while !feed.closed() {
        feed.2.notified().await;
        let connections = feed.flush_relays();
        let busy = feed.lock().busy;
        tokio::time::sleep(match busy {
            true => RELAY_FLUSH / 2,
            false => relay_pause(connections),
        })
        .await;
        feed.lock().busy = run_moves();
        if busy {
            tokio::time::sleep(RELAY_FLUSH / 2).await;
        }
    }
}

fn relay_pause(connections: usize) -> Duration {
    if connections < CROWD {
        RELAY_FLUSH
    } else {
        CROWD_FLUSH
    }
}

impl Feed {
    /// Returns how many connections the relays went to.
    fn flush_relays(&self) -> usize {
        let mut state = self.lock();
        let count = state.queue_relays();
        state.relays_are_due();
        if !state.waiting.is_empty() {
            self.2.notify_one();
        }
        drop(state);
        self.flush_ready();
        count
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn flush_ready(&self) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.ready.is_empty() {
            return;
        }
        let mut ready = std::mem::take(&mut state.ready);
        drop(state);
        for outbox in ready.drain(..) {
            outbox.flush();
        }
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ready = ready;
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
        ensure!(!state.closed, "native output stopped");
        ensure!(
            !state.clients.contains_key(&connection_id),
            "native connection id collision"
        );
        let outbox = Arc::new(Outbox::default());
        state
            .clients
            .insert(connection_id, Client(outbox.clone(), Vec::new()));
        Ok((
            Registration {
                last_commit: self.3.register(connection_id),
                feed: self.clone(),
                connection_id,
            },
            Deliveries(outbox),
        ))
    }

    #[cfg(test)]
    fn apply(&self, commit: LiveCommit) -> Result<()> {
        self.queue_commit(commit, None)?;
        self.flush_ready();
        Ok(())
    }

    /// Keeps the packets of each commit in order until they are due. On a busy Shard only the answers to the
    /// caller go out in this turn.
    fn queue_commit(&self, commit: LiveCommit, caller: Option<ConnectionId>) -> Result<()> {
        let mut deliveries = HashMap::<ConnectionId, Delivery>::default();
        let mut packets = Vec::<Arc<Packet>>::new();
        let mut permits = Vec::<(MotionPermit, bool)>::new();
        for rows in &commit.tables {
            match rows.table {
                PERMITS => {
                    for (rows, insert) in [(&rows.removed, false), (&rows.added, true)] {
                        for row in rows.iter() {
                            permits.push((bsatn::from_slice(row)?, insert));
                        }
                    }
                }
                CIPHERS => {
                    for row in rows.added.iter() {
                        let cipher: Cipher = bsatn::from_slice(row)?;
                        let delivery = deliveries.entry(cipher.connection_id).or_default();
                        ensure!(delivery.cipher.is_none(), "multiple native cipher records");
                        delivery.cipher = Some(cipher);
                    }
                }
                PACKETS => {
                    for row in rows.added.iter() {
                        packets.push(Arc::new(bsatn::from_slice(row)?));
                    }
                }
                table => bail!("unexpected native table {table}"),
            }
        }
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            state.queue_relays();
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
        let State {
            clients, router, ..
        } = &mut *state;
        let routed = router.route(packets, |connection| clients.contains_key(connection));
        for (connection, packets) in routed {
            deliveries.entry(connection).or_default().packets = packets;
        }
        for (
            connection,
            Delivery {
                cipher, packets, ..
            },
        ) in deliveries
        {
            let due = match Some(connection) == caller {
                true => Due::ThisTurn,
                false => state.due(),
            };
            state.queue(connection, due, |queue, _| queue.push(cipher, packets));
        }
        state.commit_routed(&self.2);
        if !state.waiting.is_empty() {
            self.2.notify_one();
        }
        Ok(())
    }
}

type FeedSlot = Arc<tokio::sync::Mutex<Option<Arc<Feed>>>>;

/// Each Shard's `Feed`; while one Shard's output is created, only its attaches wait.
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
        .context("native output creation stopped")?
    }
}

pub(super) async fn shared(
    ctx: Arc<StandaloneEnv>,
    database: Identity,
    world: World,
) -> Result<Arc<Feed>> {
    static FEEDS: Feeds = Feeds(Mutex::new(BTreeMap::new()));
    FEEDS
        .open(database, move || async move {
            tokio::time::timeout(Duration::from_secs(10), create(ctx, database, world))
                .await
                .context("native output timed out")?
        })
        .await
}

async fn create(ctx: Arc<StandaloneEnv>, database: Identity, world: World) -> Result<Arc<Feed>> {
    let db = ctx
        .get_database_by_identity(&database)
        .await?
        .context("native database missing")?;
    let leader = ctx.leader(db.id).await?;
    let mut module_rx = leader.module_watcher().await?;
    let module = module_rx.borrow_and_update().clone();
    let relay_module = module_rx.clone();
    let (sender, commits) = live_commits();
    let order = spacetimedb::util::asyncify(move || module.read_live(&TABLES, sender)).await?;
    let feed = Arc::new(Feed(
        Default::default(),
        Default::default(),
        Default::default(),
        order,
    ));
    let lifetime = FeedLifetime(feed.clone());
    world.feed(async move {
        let feed = &lifetime.0;
        let module_gone = async {
            let mut module_rx = module_rx.clone();
            while module_rx.changed().await.is_ok() {}
        };
        let mut input = std::pin::pin!(read_commits(feed, commits, &module_rx));
        let run_moves = || relay_module.borrow().run_waiting_moves();
        let mut relays = std::pin::pin!(send_relays(feed.clone(), run_moves));
        // Poll both before writing. A ready relay pass takes the commits of this turn along.
        let deliver = poll_fn(|cx| {
            let result = input.as_mut().poll(cx);
            if result.is_pending() && relays.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(Ok(()));
            }
            feed.flush_ready();
            result
        });
        tokio::select! {
            result = deliver => {
                if let Err(error) = result {
                    log::error!("native output: {error:#}");
                }
            }
            _ = module_gone => {}
        }
        Ok(())
    })?;
    Ok(feed)
}

async fn read_commits(
    feed: &Feed,
    mut commits: Receiver<LiveCommits>,
    module: &watch::Receiver<ModuleHost>,
) -> Result<()> {
    let mut batch = Vec::with_capacity(32);
    while commits.recv_many(&mut batch, 32).await != 0 {
        // A player sees only what is saved.
        let durable = module.borrow().durable_tx_offset();
        let last = batch.last().and_then(|commits| commits.commits.last());
        if let (Some(mut durable), Some(last)) = (durable, last) {
            durable.wait_for(last.offset).await?;
        }
        for LiveCommits { commits, caller } in batch.drain(..) {
            for commit in commits {
                feed.queue_commit(commit, caller)?;
            }
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetimedb::host::native::{EncodedRows, LiveRows};
    use std::collections::HashMap;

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

    fn rows(encoded: Option<Vec<u8>>) -> EncodedRows {
        let mut rows = EncodedRows::default();
        encoded.iter().for_each(|row| rows.push(row));
        rows
    }

    fn commit(table: usize, added: EncodedRows, removed: EncodedRows) -> LiveCommit {
        LiveCommit {
            offset: 0,
            tables: vec![LiveRows {
                table,
                added,
                removed,
            }],
        }
    }

    fn transaction(packet: Packet) -> LiveCommit {
        let packet = rows(Some(bsatn::to_vec(&packet).unwrap()));
        commit(PACKETS, packet, rows(None))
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
        let permit = bsatn::to_vec(&MotionPermit {
            connection_id,
            character_guid,
        });
        let changed = rows(Some(permit.unwrap()));
        let (added, removed) = match insert {
            true => (changed, rows(None)),
            false => (rows(None), changed),
        };
        let mut change = commit(PERMITS, added, removed);
        if let Some(packet) = packet {
            change.tables.extend(transaction(packet).tables);
        }
        feed.apply(change).unwrap();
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
                assert!(state.held.is_empty());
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

    #[tokio::test]
    async fn on_a_busy_shard_only_an_answer_goes_out_before_the_next_relays() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let commit = |id, caller| {
            let packet = row(id, Audience::Connection(VIEWER), Some(1), Vec::new());
            feed.queue_commit(transaction(packet), caller).unwrap();
            feed.flush_ready();
        };
        let sending = tokio::spawn(send_relays(feed.clone(), || true));
        feed.lock().busy = true;
        // The clock stands still, so the first output does not wait for it.
        commit(1, None);
        tokio::task::yield_now().await;
        assert_eq!(ids(take(&deliveries).unwrap()), [1]);
        let mut line = None;
        let mut deliveries = deliveries;
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        commit(2, Some(OTHER_VIEWER));
        assert!(still_waits(next.as_mut()).await);
        commit(3, Some(VIEWER));
        assert_eq!(ids(next.await.unwrap()), [2, 3]);
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        commit(4, None);
        assert!(still_waits(next.as_mut()).await);
        assert_eq!(ids(next.await.unwrap()), [4]);
        sending.abort();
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
        let sending = tokio::spawn(send_relays(feed.clone(), || false));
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
    async fn in_a_crowd_relays_wait_longer_and_an_answer_does_not_wait() {
        assert_eq!(relay_pause(CROWD - 1), RELAY_FLUSH);
        assert_eq!(relay_pause(CROWD), CROWD_FLUSH);
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let mut crowd = Vec::new();
        for viewer in 0..CROWD as u128 {
            let recipient = Recipient {
                connection_id: ConnectionId::from_u128(100 + viewer),
                layer: WORLD_ENTITY,
                entity_guid: SUBJECT,
            };
            crowd.push(feed.register(recipient.connection_id).unwrap());
            let grant = row(1, Audience::Grant(recipient), None, Vec::new());
            feed.apply(transaction(grant)).unwrap();
        }
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let sending = tokio::spawn(send_relays(feed.clone(), || false));
        assert!(mover.relay(0x0ee, &[1]));
        tokio::task::yield_now().await;
        assert_eq!(ids(take(&deliveries).unwrap()), [0]);
        assert!(mover.relay(0x0ee, &[2]));
        let answer = row(7, Audience::Connection(VIEWER), Some(0x1dd), Vec::new());
        feed.apply(transaction(answer)).unwrap();
        assert_eq!(ids(take(&deliveries).unwrap()), [7]);
        tokio::time::sleep(CROWD_FLUSH * 4).await;
        assert_eq!(ids(take(&deliveries).unwrap()), [0]);
        sending.abort();
    }

    #[tokio::test]
    async fn on_a_busy_shard_who_sees_a_crowd_sits_out_the_next_relays_but_not_an_answer() {
        let crowd: Vec<_> = (0..CROWD_RELAYS as u64).map(|n| SUBJECT + n).collect();
        let (feed, _viewer, mut deliveries) = granted_feed(&crowd);
        let movers: Vec<_> = crowd
            .iter()
            .map(|&guid| {
                let connection = ConnectionId::from_u128(100 + u128::from(guid));
                let mover = feed.register(connection).unwrap();
                permit(&feed, connection, guid, true);
                mover
            })
            .collect();
        feed.lock().busy = true;
        let relays_from = |count| {
            for (mover, _) in &movers[..count] {
                assert!(mover.relay(0x0ee, &[1]));
            }
            feed.flush_relays();
        };
        let mut line = None;
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        relays_from(CROWD_RELAYS);
        assert_eq!(next.await.unwrap().packets.len(), CROWD_RELAYS);
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        relays_from(1);
        assert!(still_waits(next.as_mut()).await);
        relays_from(0);
        assert_eq!(next.await.unwrap().packets.len(), 1);
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        relays_from(CROWD_RELAYS);
        assert_eq!(next.await.unwrap().packets.len(), CROWD_RELAYS);
        let mut next = Box::pin(deliveries.recv(&mut line));
        assert!(still_waits(next.as_mut()).await);
        let answer = row(7, Audience::Connection(VIEWER), Some(0x1dd), Vec::new());
        feed.queue_commit(transaction(answer), Some(VIEWER))
            .unwrap();
        feed.flush_ready();
        assert_eq!(ids(next.await.unwrap()), [7]);
        feed.lock().busy = false;
        for count in [CROWD_RELAYS, 1] {
            let mut next = Box::pin(deliveries.recv(&mut line));
            assert!(still_waits(next.as_mut()).await);
            relays_from(count);
            assert_eq!(next.await.unwrap().packets.len(), count);
        }
    }

    #[tokio::test]
    async fn a_relay_goes_out_after_a_permit_change_sent_the_queued_ones() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let sending = tokio::spawn(send_relays(feed.clone(), || false));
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

    /// A world socket after its handshake: the Host's half and the client's.
    async fn line() -> (
        Line,
        tokio::net::TcpStream,
        wow_srp::vanilla_header::HeaderCrypto,
    ) {
        use wow_srp::vanilla_header::ProofSeed;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let socket = super::super::sockets::Socket::new(
            listener.accept().await.unwrap().0.into_std().unwrap(),
        );
        let name = wow_srp::normalized_string::NormalizedString::new("A").unwrap();
        let (client_seed, server_seed) = (ProofSeed::new(), ProofSeed::new());
        let (seed, server) = (client_seed.seed(), server_seed.seed());
        let (proof, decrypt) = client_seed.into_client_header_crypto(&name, [7; 40], server);
        let crypto = server_seed.into_server_header_crypto(&name, [7; 40], proof, seed);
        let (cipher, _) = crypto.unwrap().split();
        (Line { socket, cipher }, client, decrypt)
    }

    async fn read(
        socket: &mut tokio::net::TcpStream,
        crypto: &mut wow_srp::vanilla_header::HeaderCrypto,
    ) -> (u16, Vec<u8>) {
        use tokio::io::AsyncReadExt;
        let mut header = [0; 4];
        socket.read_exact(&mut header).await.unwrap();
        let header = crypto.decrypt_server_header(header);
        let mut body = vec![0; usize::from(header.size) - 2];
        socket.read_exact(&mut body).await.unwrap();
        (header.opcode, body)
    }

    #[tokio::test]
    async fn a_failed_direct_write_ends_the_session_without_another_read() {
        let feed = Arc::new(Feed::default());
        let (_registration, mut deliveries) = feed.register(VIEWER).unwrap();
        let (line, _peer, _) = line().await;
        line.socket
            .duplicate()
            .shutdown(std::net::Shutdown::Write)
            .unwrap();
        let mut line = Some(line);
        let mut waiting = std::pin::pin!(deliveries.recv(&mut line));
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("nothing was sent"),
            _ = std::future::ready(()) => {}
        }
        let packet = row(1, Audience::Connection(VIEWER), Some(0x1dd), vec![0; 4]);
        feed.apply(transaction(packet)).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn the_world_session_sends_what_the_socket_refused_in_order() {
        const LARGE: usize = 50_000;
        let feed = Arc::new(Feed::default());
        let (_registration, mut deliveries) = feed.register(VIEWER).unwrap();
        let (line, mut client, mut crypto) = line().await;
        let mut line = Some(line);
        let send = |id: u64, size: usize| {
            let body = [&id.to_le_bytes()[..], &vec![1; size]].concat();
            let to = Audience::Connection(VIEWER);
            feed.apply(transaction(row(id, to, Some(0x1dd), body)))
                .unwrap();
        };
        let mut sent = 0;
        let delivery = {
            let mut waiting = std::pin::pin!(deliveries.recv(&mut line));
            tokio::select! {
                biased;
                _ = &mut waiting => panic!("nothing was sent"),
                _ = std::future::ready(()) => {}
            }
            send(0, 0);
            assert_eq!(read(&mut client, &mut crypto).await, (0x1dd, vec![0; 8]));
            let accepted = || {
                let state = feed.0.lock().unwrap();
                let queue = state.clients[&VIEWER].0.lock();
                queue.unsent.is_empty()
            };
            while accepted() {
                sent += 1;
                send(sent, LARGE);
            }
            send(sent + 1, 0);
            waiting.await.unwrap()
        };
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let (sent_all, done) = tokio::sync::oneshot::channel();
        let mut line = line.unwrap();
        let stream = line.socket.duplicate();
        world
            .enter(
                stream,
                super::super::Silence::Queued,
                move |_, _| async move {
                    line.send(delivery.unsent, delivery.packets).await?;
                    sent_all.send(()).unwrap();
                    Ok(())
                },
            )
            .unwrap();
        for id in 1..=sent + 1 {
            let (_, body) = read(&mut client, &mut crypto).await;
            assert_eq!(body[..8], id.to_le_bytes());
        }
        done.await.unwrap();
    }

    #[tokio::test]
    async fn two_commits_and_a_due_relay_share_one_write_in_order() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let (line, mut client, mut crypto) = line().await;
        deliveries.0.lock().line = Some(line);
        for id in 1..=2 {
            let packet = row(
                id,
                Audience::Connection(VIEWER),
                Some(0x1dd),
                vec![id as u8],
            );
            feed.queue_commit(transaction(packet), None).unwrap();
        }
        assert!(mover.relay(0x0ee, &[3]));
        {
            let mut state = feed.0.lock().unwrap();
            assert_eq!(state.queue_relays(), 1);
            assert_eq!(state.ready.len(), 1);
        }
        assert_eq!(
            client.try_read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        feed.flush_ready();
        for id in 1..=2 {
            assert_eq!(read(&mut client, &mut crypto).await, (0x1dd, vec![id]));
        }
        assert_eq!(
            read(&mut client, &mut crypto).await,
            (0x0ee, vec![1, 100, 3])
        );
        assert!(deliveries.0.lock().unsent.is_empty());
    }

    #[tokio::test]
    async fn an_oversized_commit_cannot_leave_with_an_already_scheduled_write() {
        let feed = Arc::new(Feed::default());
        let (_registration, deliveries) = feed.register(VIEWER).unwrap();
        let (line, mut client, mut crypto) = line().await;
        deliveries.0.lock().line = Some(line);
        let packet = |id, bytes| {
            row(
                id,
                Audience::Connection(VIEWER),
                Some(0x1dd),
                vec![7; bytes],
            )
        };
        feed.queue_commit(transaction(packet(1, 1)), None).unwrap();
        let large = (2..40).map(|id| Arc::new(packet(id, 60_000))).collect();
        feed.0
            .lock()
            .unwrap()
            .queue(VIEWER, Due::ThisTurn, |queue, _| queue.push(None, large));
        assert!(closed(&deliveries));
        assert_eq!(deliveries.0.lock().unsent.len(), 5);
        feed.flush_ready();
        assert_eq!(read(&mut client, &mut crypto).await, (0x1dd, vec![7]));
        assert!(deliveries.0.lock().unsent.is_empty());
    }

    #[tokio::test]
    async fn what_the_socket_refused_counts_toward_the_byte_limit() {
        const LARGE: usize = 60_000;
        let feed = Arc::new(Feed::default());
        let (_registration, deliveries) = feed.register(VIEWER).unwrap();
        let (line, _client, _) = line().await;
        while line.socket.try_write(&[0; LARGE]).is_ok() {}
        deliveries.0.lock().line = Some(line);
        for id in 0..200 {
            let to = Audience::Connection(VIEWER);
            feed.apply(transaction(row(id, to, Some(0x1dd), vec![0; LARGE])))
                .unwrap();
            assert!(deliveries.0.lock().unsent.len() <= OUTPUT_BYTES);
        }
        assert!(closed(&deliveries));
    }

    #[tokio::test]
    async fn relays_and_commits_reach_a_waiting_connection_in_their_order() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let (line, mut client, mut crypto) = line().await;
        deliveries.0.lock().line = Some(line);
        let commit = || {
            let to = Audience::Connection(VIEWER);
            feed.apply(transaction(row(1, to, Some(0x1dd), Vec::new())))
                .unwrap();
        };
        // The second heartbeat replaces the first; the turn between them stays.
        for (opcode, info) in [(0x0ee, 1), (0x0bc, 2), (0x0ee, 3)] {
            assert!(mover.relay(opcode, &[info]));
        }
        commit();
        feed.flush_relays();
        commit();
        for sent in [None, Some((0x0bc, 2)), Some((0x0ee, 3)), None] {
            let (opcode, body) = read(&mut client, &mut crypto).await;
            assert_eq!(
                sent.unwrap_or((0x1dd, 100)),
                (opcode, *body.last().unwrap_or(&100))
            );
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

    async fn still_waits(future: std::pin::Pin<&mut impl std::future::Future>) -> bool {
        tokio::select! {
            biased;
            _ = future => false,
            _ = std::future::ready(()) => true,
        }
    }

    #[tokio::test]
    async fn world_entries_run_one_at_a_time_and_one_that_gives_up_holds_up_nobody() {
        const LIMIT: Duration = Duration::from_secs(60);
        let feed = Arc::new(Feed::default());
        let [first, second, third, fourth] =
            [1, 2, 3, 4].map(|id| feed.register(ConnectionId::from_u128(id)).unwrap().0);
        let entering = first.entry_turn(LIMIT).await;
        let mut gave_up = Box::pin(second.entry_turn(LIMIT));
        let mut next = Box::pin(third.entry_turn(LIMIT));
        let mut last = Box::pin(fourth.entry_turn(LIMIT));
        assert!(still_waits(gave_up.as_mut()).await);
        assert!(still_waits(next.as_mut()).await);
        assert!(still_waits(last.as_mut()).await);
        drop(gave_up);
        drop(entering);
        assert!(still_waits(last.as_mut()).await);
        let entering = next.await;
        assert!(still_waits(last.as_mut()).await);
        drop(entering);
        assert!(!still_waits(last.as_mut()).await);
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
        bail!("the Shard's output was created again")
    }

    fn panicked() -> Result<Arc<Feed>> {
        panic!("the Shard's output creation panicked")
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
