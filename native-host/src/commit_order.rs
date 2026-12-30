use parking_lot::Mutex;
use spacetimedb_lib::ConnectionId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// One counter per output stream. Two commits can share a disk offset and still have different packets.
#[derive(Debug, Default)]
pub struct CommitOrder(Mutex<Stream>);

#[derive(Debug, Default)]
struct Stream {
    sent: u64,
    callers: HashMap<ConnectionId, Arc<AtomicU64>>,
}

impl CommitOrder {
    pub fn register(&self, connection: ConnectionId) -> Arc<AtomicU64> {
        let latest = Arc::new(AtomicU64::new(0));
        self.0.lock().callers.insert(connection, latest.clone());
        latest
    }

    pub fn remove(&self, connection: ConnectionId) {
        self.0.lock().callers.remove(&connection);
    }

    /// Once per update in the stream, before the reducer returns to its caller.
    pub fn publish(&self, caller: Option<ConnectionId>) {
        let mut stream = self.0.lock();
        stream.sent += 1;
        if let Some(latest) = caller.and_then(|id| stream.callers.get(&id)) {
            latest.store(stream.sent, Ordering::Release);
        }
    }
}
