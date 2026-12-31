//! The connections that walk their own Character, held between calls. Each move asks this first.

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::motion_permit::{game_native_motion_permit, NativeMotionPermit};
use super::recipient::Recipient;
use super::{game_native_player, game_native_world_connection, NativePlayer, NativeWorldState};
use crate::outside_writes::Watched;
use crate::{game_account, game_session};

/// A World Session with a Motion Permit for its own Character, which no teleport holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Walker {
    pub(super) guid: u64,
    pub(super) recipient: Recipient,
}

impl Walker {
    fn new(guid: u64, player: &NativePlayer, permit: &NativeMotionPermit) -> Option<Self> {
        let walks = (player.character_guid, permit.character_guid) == (guid, guid);
        (walks && player.teleport.is_none()).then(|| Self {
            guid,
            recipient: player.recipient(),
        })
    }
}

thread_local! {
    static HELD: RefCell<FxHashMap<ConnectionId, Option<Walker>>> = RefCell::default();
    static WATCHED: Watched = Watched::default();
}

/// `None`: the session has to be read. A message of a Walker passes every check of a session.
pub(super) fn of(ctx: &ReducerContext, connection_id: ConnectionId) -> Option<Walker> {
    if WATCHED.with(|watched| watched.register(|| watch(ctx))) {
        HELD.take();
    }
    if !WATCHED.with(Watched::holds) {
        return None;
    }
    let held = HELD.with_borrow(|held| held.get(&connection_id).copied());
    let walker = held.unwrap_or_else(|| {
        let walker = read(ctx, connection_id);
        HELD.with_borrow_mut(|held| held.insert(connection_id, walker));
        walker
    });
    crate::pass::audit("walker", || walker, || read(ctx, connection_id));
    walker
}

fn read(ctx: &ReducerContext, connection_id: ConnectionId) -> Option<Walker> {
    let db = &ctx.db;
    let connections = db.game_native_world_connection().connection_id();
    let connection = connections.find(connection_id)?;
    let NativeWorldState::InWorld(active) = &connection.state else {
        return None;
    };
    super::check_proof(ctx, &connection, active.account_id).ok()?;
    let player = db
        .game_native_player()
        .connection_id()
        .find(connection_id)?;
    let permits = db.game_native_motion_permit().connection_id();
    let permit = permits.find(connection_id)?;
    Walker::new(active.character_guid, &player, &permit)
}

fn watch(ctx: &ReducerContext) -> bool {
    let db = &ctx.db;
    [
        db.game_native_world_connection()
            .on_change(|row| written(row.map(|row| row.connection_id))),
        db.game_native_player()
            .on_change(|row| written(row.map(|row| row.connection_id))),
        db.game_native_motion_permit()
            .on_change(|row| written(row.map(|row| row.connection_id))),
        // These rows name no connection.
        db.game_account().on_change(|_| written(None)),
        db.game_session().on_change(|_| written(None)),
    ]
    .into_iter()
    .all(|named| named)
}

/// `None`: any connection can be meant.
fn written(connection_id: Option<ConnectionId>) {
    HELD.with_borrow_mut(|held| match connection_id {
        Some(connection_id) => {
            held.remove(&connection_id);
        }
        None => held.clear(),
    });
}

#[cfg(any(test, feature = "conformance_test_fixture"))]
fn zeros<R: spacetimedb::DeserializeOwned>() -> R {
    spacetimedb::sats::bsatn::from_reader(&mut &[0; 1024][..]).expect("a row of zeros")
}

/// Proves that a write to each watched table ends the held connection that its row names.
#[cfg(feature = "conformance_test_fixture")]
mod probe {
    use super::*;

    const CONNECTION: ConnectionId = ConnectionId::from_u128(1);

    fn is_heard<T: Table>(table: T, name: impl FnOnce(&mut T::Row)) -> bool {
        let hold = || HELD.with_borrow_mut(|held| held.insert(CONNECTION, None));
        let ended = || HELD.with_borrow(|held| !held.contains_key(&CONNECTION));
        let mut row = zeros();
        name(&mut row);
        hold();
        let row = table.insert(row);
        let inserted = ended();
        hold();
        table.delete(row) && inserted && ended()
    }

    #[spacetimedb::reducer]
    pub fn debug_probe_walker(ctx: &ReducerContext) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        of(ctx, CONNECTION);
        let db = &ctx.db;
        let connections = db.game_native_world_connection();
        let players = db.game_native_player();
        let permits = db.game_native_motion_permit();
        let heard = [
            is_heard(connections, |row| row.connection_id = CONNECTION),
            is_heard(players, |row| row.connection_id = CONNECTION),
            is_heard(permits, |row| row.connection_id = CONNECTION),
            is_heard(db.game_account(), |_| ()),
            is_heard(db.game_session(), |_| ()),
        ];
        if heard == [true; 5] {
            return Ok(());
        }
        Err(format!(
            "ended by connection, player, permit, Account, Session: {heard:?}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::teleport::NativeTeleport;

    #[test]
    fn a_session_walks_only_its_own_character_and_not_in_a_teleport() {
        let (mut player, mut permit): (NativePlayer, NativeMotionPermit) = (zeros(), zeros());
        (player.character_guid, permit.character_guid) = (7, 7);
        player.teleport = None;
        assert!(Walker::new(7, &player, &permit).is_some());
        permit.character_guid = 8;
        assert!(Walker::new(7, &player, &permit).is_none());
        permit.character_guid = 7;
        player.teleport = Some(NativeTeleport::WorldPort);
        assert!(Walker::new(7, &player, &permit).is_none());
    }
}
