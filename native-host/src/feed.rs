use std::collections::{BTreeMap, VecDeque};
use std::future::{poll_fn, Future};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use spacetimedb::host::native::{live_commits, CommitOrder, LiveCommit, Turns};
use spacetimedb::host::ModuleHost;
use spacetimedb_client_api::{ControlStateReadAccess, NodeDelegate};
use spacetimedb_data_structures::map::{HashMap, HashSet};
use spacetimedb_lib::{bsatn, ConnectionId, Identity, SpacetimeType};
use tokio::sync::{mpsc::Receiver, watch};

use super::sockets::{count_relays, pause, World};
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
    turns_wait: bool,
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
const SLOT_BYTES: usize = std::mem::size_of::<Option<Arc<Packet>>>();

#[derive(Default)]
pub(super) struct Delivery {
    /// The end of an earlier write, which the socket did not take yet.
    pub unsent: Vec<u8>,
    pub cipher: Option<Cipher>,
    pub packets: Vec<Arc<Packet>>,
}

/// Output one connection has not taken yet; superseded Coalescible Motion leaves an empty slot.
#[derive(Default)]
struct Queue {
    /// The Feed borrows the line while the World Session waits for output.
    line: Option<Line>,
    needs_session: bool,
    scheduled: bool,
    unsent: Vec<u8>,
    cipher: Option<Cipher>,
    slots: VecDeque<Option<Arc<Packet>>>,
    motion: HashMap<u64, usize>,
    bytes: usize,
    closed: bool,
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
        !self.needs_session && self.slots.is_empty() && (self.unsent.is_empty() || self.scheduled)
    }

    /// Append to earlier frames from the same turn, never to a blocked write.
    fn push_relays<'a>(&mut self, relays: impl Iterator<Item = &'a Arc<Packet>>) -> bool {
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
        queue.scheduled = false;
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
    permits: HashMap<ConnectionId, MotionPermit>,
    // One entry per commit that still has relays waiting for its packets.
    waiting: BTreeMap<u64, Vec<Relay>>,
    routed: u64,
    relays: Vec<Relay>,
    newest_motion: HashMap<u64, usize>,
    viewers: Vec<ConnectionId>,
    ready: Vec<Arc<Outbox>>,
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

    /// The unit that a Motion Permit names.
    fn mover(&self, connection: ConnectionId) -> Option<u64> {
        let permit = self.permits.get(&connection)?;
        Some(permit.character_guid)
    }

    fn remove(&mut self, connection: ConnectionId) {
        self.clients.remove(&connection);
        self.router.clear(connection);
    }

    /// Keep each viewer's scratch space from one relay pass for the next.
    fn queue_relays(&mut self) -> usize {
        self.last_relay.clear();
        let mut relays = std::mem::take(&mut self.relays);
        relays.retain(|relay| self.mover(relay.connection) == Some(relay.mover));
        self.newest_motion.clear();
        for (index, relay) in relays.iter().enumerate() {
            if let Some(mover) = relay.packet.motion_mover() {
                self.newest_motion.insert(mover, index);
            }
        }
        let mut packets = 0;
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
                    packets += 1;
                }
            }
        }
        count_relays(packets);
        let mut viewers = std::mem::take(&mut self.viewers);
        let count = viewers.len();
        for viewer in viewers.drain(..) {
            self.queue(viewer, |queue, indices| {
                queue.push_relays(indices.drain(..).map(|index| &relays[index].packet))
            });
        }
        self.viewers = viewers;
        relays.clear();
        self.relays = relays;
        count
    }

    /// Each connection writes once at the end of this turn, including earlier unsent bytes.
    fn queue(
        &mut self,
        connection: ConnectionId,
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
        Self::schedule_write(&mut self.ready, outbox, &mut queue);
    }

    /// Every ready viewer writes this turn. In particular, a reply never waits for the relay clock.
    fn schedule_write(ready: &mut Vec<Arc<Outbox>>, outbox: &Arc<Outbox>, queue: &mut Queue) {
        if !queue.scheduled {
            queue.scheduled = true;
            ready.push(outbox.clone());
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
    /// Wakes `send_relays`: the first relay is queued, or the `Feed` closed.
    tokio::sync::Notify,
    Arc<CommitOrder>,
    Arc<Turns>,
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
            .mover(self.connection_id)
    }

    /// The facing of a turn reaches the rules inside the next call.
    pub(super) fn wait(&self, movement_info: &[u8]) {
        self.feed.4.wait(self.connection_id, movement_info);
    }

    /// The next request of this player goes by the place of its last turn too.
    pub(super) fn ask(&self, movement_info: &[u8], sample: (f32, f32)) {
        self.feed.4.ask(self.connection_id, movement_info, sample);
    }

    /// Relays movement to every AOI recipient while the connection holds a Motion Permit, and returns
    /// whether that permit lets turns wait.
    pub(super) fn relay(&self, opcode: u16, movement_info: &[u8]) -> Option<bool> {
        let mut state = self
            .feed
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let permit = state.permits.get(&self.connection_id)?;
        let mover = permit.character_guid;
        let turns_wait = permit.turns_wait;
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
            let waiting = state.waiting.entry(after).or_default();
            if let Some(last) = waiting.last_mut().filter(|last| relay.supersedes(last)) {
                *last = relay;
            } else {
                waiting.push(relay);
            }
        } else {
            state.enqueue(relay, &self.feed.2);
        }
        Some(turns_wait)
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
/// many movers.
async fn send_relays(feed: Arc<Feed>) {
    while !feed.closed() {
        feed.2.notified().await;
        pause(relay_pause(feed.flush_relays())).await;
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
        let count = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queue_relays();
        self.flush_ready();
        count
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
        self.queue_commit(commit)?;
        self.flush_ready();
        Ok(())
    }

    /// Keeps the packets of each commit in order until the end of the turn.
    fn queue_commit(&self, commit: LiveCommit) -> Result<()> {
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
            let Some(current) = state.mover(permit.connection_id) else {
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
                state.permits.insert(permit.connection_id, permit);
            } else if state.mover(permit.connection_id) == Some(permit.character_guid) {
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
            state.queue(connection, |queue, _| queue.push(cipher, packets));
        }
        state.commit_routed(&self.2);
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
    let (sender, commits) = live_commits();
    world.offer(database, &module);
    let order = spacetimedb::util::asyncify(move || module.read_live(&TABLES, sender)).await?;
    let feed = Arc::new(Feed(
        Default::default(),
        Default::default(),
        Default::default(),
        order,
        Turns::of(database),
    ));
    let lifetime = FeedLifetime(feed.clone());
    world.feed(async move {
        let feed = &lifetime.0;
        let module_gone = async {
            let mut module_rx = module_rx.clone();
            while module_rx.changed().await.is_ok() {}
        };
        tokio::select! {
            result = deliver(feed, read_commits(feed, commits, &module_rx)) => {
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

/// Polls both before writing. A ready relay pass takes the commits of this turn along.
async fn deliver(feed: &Arc<Feed>, commits: impl Future<Output = Result<()>>) -> Result<()> {
    let mut commits = std::pin::pin!(commits);
    let mut relays = std::pin::pin!(send_relays(feed.clone()));
    poll_fn(|cx| {
        let result = commits.as_mut().poll(cx);
        if result.is_pending() && relays.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Ok(()));
        }
        feed.flush_ready();
        result
    })
    .await
}

async fn read_commits(
    feed: &Feed,
    mut commits: Receiver<LiveCommit>,
    module: &watch::Receiver<ModuleHost>,
) -> Result<()> {
    let mut batch = Vec::with_capacity(32);
    while commits.recv_many(&mut batch, 32).await != 0 {
        // A player sees only what is saved.
        let durable = module.borrow().durable_tx_offset();
        if let (Some(mut durable), Some(last)) = (durable, batch.last()) {
            durable.wait_for(last.offset).await?;
        }
        for commit in batch.drain(..) {
            feed.queue_commit(commit)?;
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::desk::chance;
    use super::super::sockets::tests::{change_layout, writer, Calls};
    use super::super::sockets::Socket;
    use super::super::Silence;
    use super::*;
    use spacetimedb::host::native::{EncodedRows, LiveRows};
    use std::collections::HashMap;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use wow_srp::vanilla_header::HeaderCrypto;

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
            turns_wait: true,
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
            assert!(mover.relay(opcode, &step.body[2..]).is_none());
            feed.3.publish(Some(CONNECTION));
            permit(&feed, CONNECTION, SUBJECT, true);

            // A relay pass between the two commits used to deliver 43 before 42.
            assert!(mover.relay(0xda, &relayed(0xda, 43).body[2..]).is_some());
            feed.flush_relays();
            feed.apply(transaction(step)).unwrap();
            feed.flush_relays();
            assert_eq!(observed(&deliveries), [(opcode, 42), (0xda, 43)]);
        }
    }

    #[test]
    fn a_turn_may_wait_only_while_the_newest_permit_says_so() {
        let feed = Arc::new(Feed::default());
        let (mover, _receiver) = feed.register(CONNECTION).unwrap();
        let change = |added: Option<bool>, removed: Option<bool>| {
            let row = |turns_wait| {
                let permit = MotionPermit {
                    connection_id: CONNECTION,
                    character_guid: SUBJECT,
                    turns_wait,
                };
                bsatn::to_vec(&permit).unwrap()
            };
            let (added, removed) = (rows(added.map(row)), rows(removed.map(row)));
            feed.apply(commit(PERMITS, added, removed)).unwrap();
            mover.relay(0xda, &relayed(0xda, 43).body[2..])
        };
        assert_eq!(change(Some(true), None), Some(true));
        assert_eq!(change(Some(false), Some(true)), Some(false));
        assert_eq!(change(Some(true), Some(false)), Some(true));
        assert_eq!(change(None, Some(true)), None);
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
        assert!(mover.relay(0xda, &relayed(0xda, 43).body[2..]).is_none());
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
            assert!(mover.relay(0xda, &relayed(0xda, 43).body[2..]).is_some());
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
            assert!(mover.relay(0xda, &relayed(0xda, time).body[2..]).is_some());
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
        assert!(busy.relay(0xda, &relayed(0xda, 43).body[2..]).is_some());
        assert!(free.relay(0xda, &relayed(0xda, 99).body[2..]).is_some());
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
        assert!(mover.relay(0xbb, &relayed(0xbb, 42).body[2..]).is_some());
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
        assert!(mover.relay(0x0ee, &info).is_some());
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
        assert!(mover.relay(0x0ee, &info).is_none());
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        assert!(mover.relay(0x0ee, &info).is_some());
        feed.flush_relays();
        let relayed = take(&deliveries).unwrap().packets;
        assert_eq!(relayed.len(), 1);
        assert_eq!(relayed[0].opcode, Some(0x0ee));
        assert_eq!(relayed[0].body, [0b1, 100, 1, 2, 3]);
        assert!(take(&mover_deliveries).is_none());
        permit(&feed, OTHER_VIEWER, SUBJECT, false);
        assert!(mover.relay(0x0ee, &info).is_none());
    }

    #[test]
    fn a_movers_queued_relays_keep_its_transitions_and_go_out_before_its_permit_changes() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        for (opcode, info) in [(0x0ee, 1), (0x0ee, 2), (0x0bb, 3), (0x0da, 4), (0x0ee, 5)] {
            assert!(mover.relay(opcode, &[info]).is_some());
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
        assert!(near.relay(0x0b5, &[0]).is_some());
        assert!(far.relay(0x0b5, &[0]).is_some());
        let received = |opcodes: &[u16]| {
            for &opcode in opcodes {
                assert!(mover.relay(opcode, &[0]).is_some());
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
            assert!(mover.relay(0x0ee, &facing(orientation)).is_some());
            feed.flush_relays();
            [&near_deliveries, &far_deliveries]
                .map(|deliveries| take(deliveries).map_or(0, |delivery| delivery.packets.len()))
        };
        assert_eq!(heartbeat(0.0), [1, 1]);
        assert_eq!(heartbeat(0.1), [1, 1]);
        assert_eq!(heartbeat(0.5), [1, 1]);
    }

    /// Stands in for the socket loop, which polls its work again at the end of a `pause`.
    async fn on_time(work: impl Future<Output = ()>) {
        let mut work = std::pin::pin!(work);
        while tokio::time::timeout(Duration::from_millis(1), &mut work)
            .await
            .is_err()
        {}
    }

    #[tokio::test]
    async fn a_relay_goes_out_at_once_and_the_next_one_waits_for_the_interval() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let lifetime = FeedLifetime(feed.clone());
        let sending = tokio::spawn(on_time(send_relays(feed.clone())));
        assert!(mover.relay(0x0ee, &[1]).is_some());
        tokio::task::yield_now().await;
        assert_eq!(take(&deliveries).unwrap().packets.len(), 1);
        assert!(mover.relay(0x0ee, &[2]).is_some());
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
        let sending = tokio::spawn(on_time(send_relays(feed.clone())));
        assert!(mover.relay(0x0ee, &[1]).is_some());
        tokio::task::yield_now().await;
        assert_eq!(ids(take(&deliveries).unwrap()), [0]);
        assert!(mover.relay(0x0ee, &[2]).is_some());
        let answer = row(7, Audience::Connection(VIEWER), Some(0x1dd), Vec::new());
        feed.apply(transaction(answer)).unwrap();
        assert_eq!(ids(take(&deliveries).unwrap()), [7]);
        tokio::time::sleep(CROWD_FLUSH * 4).await;
        assert_eq!(ids(take(&deliveries).unwrap()), [0]);
        sending.abort();
    }

    #[tokio::test]
    async fn a_relay_goes_out_after_a_permit_change_sent_the_queued_ones() {
        let (feed, _viewer, deliveries) = granted_feed(&[SUBJECT]);
        let (mover, _mover_deliveries) = feed.register(OTHER_VIEWER).unwrap();
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        let sending = tokio::spawn(on_time(send_relays(feed.clone())));
        assert!(mover.relay(0x0ee, &[1]).is_some());
        permit(&feed, OTHER_VIEWER, SUBJECT, true);
        assert_eq!(take(&deliveries).unwrap().packets[0].body[2], 1);
        // `send_relays` wakes for the first relay and finds an empty queue.
        tokio::time::sleep(RELAY_FLUSH * 4).await;
        assert!(take(&deliveries).is_none());
        assert!(mover.relay(0x0ee, &[2]).is_some());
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
    async fn line() -> (Line, TcpStream, HeaderCrypto) {
        use wow_srp::vanilla_header::ProofSeed;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).await.unwrap();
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
        socket: &mut (impl AsyncRead + Unpin),
        crypto: &mut HeaderCrypto,
    ) -> (u16, Vec<u8>) {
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

    /// A Shard for the tests, with a writer and players that see the characters `1..=WALKERS`.
    #[derive(Clone)]
    struct Shard {
        feed: Arc<Feed>,
        calls: Calls,
        commits: tokio::sync::mpsc::UnboundedSender<LiveCommit>,
        /// How many steps came in on the writer and on the thread `world-sockets`.
        steps: Arc<[AtomicU64; 2]>,
    }

    const WALKERS: u64 = 8;
    const STEP: u16 = 0x0bc;

    impl Shard {
        /// The writer publishes a commit before the caller hears of it.
        async fn call(&self, caller: ConnectionId, change: LiveCommit) -> Result<()> {
            let (feed, commits) = (self.feed.clone(), self.commits.clone());
            let (done, answer) = tokio::sync::oneshot::channel();
            let _ = self.calls.send(Box::new(move || {
                feed.3.publish(Some(caller));
                let _ = commits.send(change);
                let _ = done.send(());
            }));
            Ok(answer.await?)
        }

        async fn enter(&self, world: &World, player: u64) -> (TcpStream, HeaderCrypto) {
            let caller = ConnectionId::from_u128(player.into());
            let (line, client, crypto) = line().await;
            let (registration, deliveries) = self.feed.register(caller).unwrap();
            let permit = MotionPermit {
                connection_id: caller,
                character_guid: player,
                turns_wait: true,
            };
            let permit = rows(Some(bsatn::to_vec(&permit).unwrap()));
            let mut login = commit(PERMITS, permit, rows(None));
            for walker in (1..=WALKERS).filter(|walker| *walker != player) {
                let recipient = Recipient {
                    connection_id: caller,
                    layer: WORLD_ENTITY,
                    entity_guid: walker,
                };
                let grant = row(walker, Audience::Grant(recipient), None, Vec::new());
                login.tables.extend(transaction(grant).tables);
            }
            self.call(caller, login).await.unwrap();
            let shard = self.clone();
            world
                .enter(
                    line.socket.duplicate(),
                    Silence::Queued,
                    move |socket, _| shard.serve(socket, line, player, registration, deliveries),
                )
                .unwrap();
            (client, crypto)
        }

        /// Each byte of the client is a step of `player`, and everybody else sees its number.
        async fn serve(
            self,
            mut socket: Socket,
            line: Line,
            player: u64,
            registration: Registration,
            mut deliveries: Deliveries,
        ) -> Result<()> {
            let caller = registration.connection_id;
            let input = async {
                for number in 1u32.. {
                    socket.read_u8().await?;
                    let helper = std::thread::current().name() == Some("world-sockets");
                    self.steps[usize::from(helper)].fetch_add(1, Ordering::Relaxed);
                    let mut info = [0; 28];
                    info[4..8].copy_from_slice(&number.to_le_bytes());
                    // As in a long fall, some steps go through the Module.
                    if number % 5 != 0 && registration.relay(STEP, &info).is_some() {
                        continue;
                    }
                    let to = Audience::Aoi(Aoi {
                        layer: WORLD_ENTITY,
                        entity_guid: player,
                        exclude_connection: Some(caller),
                    });
                    let body = [&[1, player as u8][..], &info].concat();
                    let step = row(100, to, Some(STEP), body);
                    self.call(caller, transaction(step)).await?;
                }
                Ok(())
            };
            let mut line = Some(line);
            let output = async {
                while let Some(delivery) = deliveries.recv(&mut line).await {
                    let line = line.as_mut().unwrap();
                    line.send(delivery.unsent, delivery.packets).await?;
                }
                Ok(())
            };
            tokio::select! { result = input => result, result = output => result }
        }
    }

    /// Reads one step. For each walker the numbers must have neither gaps nor repeats.
    async fn see_step(
        socket: &mut (impl AsyncRead + Unpin),
        crypto: &mut HeaderCrypto,
        last: &mut HashMap<u8, u32>,
    ) {
        let (opcode, body) = read(socket, crypto).await;
        assert_eq!((opcode, body.len()), (STEP, 30));
        let number = u32::from_le_bytes(body[6..10].try_into().unwrap());
        if let Some(previous) = last.insert(body[1], number) {
            assert_eq!(number, previous + 1, "step of {}", body[1]);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_step_arrives_once_and_in_order_while_the_layout_changes() {
        const STEPS: u32 = 3_000;
        let (_stop, stopping) = watch::channel(false);
        let world = World::start(stopping).unwrap();
        let (calls, _writer) = writer(&world);
        let (commits, mut committed) = tokio::sync::mpsc::unbounded_channel();
        let shard = Shard {
            feed: Default::default(),
            calls,
            commits,
            steps: Default::default(),
        };
        let feed = shard.feed.clone();
        let output = async move {
            let commits = async {
                while let Some(commit) = committed.recv().await {
                    feed.queue_commit(commit)?;
                }
                Ok(())
            };
            deliver(&feed, commits).await
        };
        world.feed(output).unwrap();
        let mut walkers = Vec::new();
        for walker in 1..=WALKERS {
            walkers.push(shard.enter(&world, walker).await);
        }
        while shard.feed.0.lock().unwrap().routed < WALKERS {
            tokio::task::yield_now().await;
        }
        let mut walks = tokio::task::JoinSet::new();
        for (client, mut crypto) in walkers {
            let (mut input, mut output) = client.into_split();
            walks.spawn(async move {
                let walk = async {
                    for _ in 0..STEPS {
                        output.write_u8(0).await.unwrap();
                        if chance(4) == 0 {
                            tokio::time::sleep(Duration::from_micros(chance(1_000))).await;
                        }
                    }
                };
                let see = async {
                    let mut last = HashMap::new();
                    for _ in 0..u64::from(STEPS) * (WALKERS - 1) {
                        see_step(&mut input, &mut crypto, &mut last).await;
                    }
                    assert!(last.values().all(|last| *last == STEPS), "{last:?}");
                };
                tokio::join!(walk, see);
            });
        }
        let walk = async {
            while let Some(walk) = walks.join_next().await {
                walk.unwrap();
            }
        };
        let mut visitors = 0;
        let visit = async {
            loop {
                visitors += 1;
                let (mut client, mut crypto) = shard.enter(&world, 100 + visitors).await;
                let mut last = HashMap::new();
                for _ in 0..chance(300) {
                    see_step(&mut client, &mut crypto, &mut last).await;
                }
            }
        };
        let change = async {
            loop {
                change_layout(&world);
                tokio::time::sleep(Duration::from_micros(chance(3_000))).await;
            }
        };
        tokio::select! {
            () = walk => {}
            () = visit => {}
            () = change => {}
            () = tokio::time::sleep(Duration::from_secs(20)) => panic!("some steps never came"),
        }
        let steps = [0, 1].map(|thread| shard.steps[thread].load(Ordering::Relaxed));
        println!("{steps:?} steps on the writer and on world-sockets, {visitors} visitors");
        assert!(steps.iter().all(|steps| *steps > 1_000), "{steps:?}");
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
            feed.queue_commit(transaction(packet)).unwrap();
        }
        assert!(mover.relay(0x0ee, &[3]).is_some());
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
        feed.queue_commit(transaction(packet(1, 1))).unwrap();
        let large = (2..40).map(|id| Arc::new(packet(id, 60_000))).collect();
        feed.0
            .lock()
            .unwrap()
            .queue(VIEWER, |queue, _| queue.push(None, large));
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
            assert!(mover.relay(opcode, &[info]).is_some());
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
            turns_wait: true,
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
