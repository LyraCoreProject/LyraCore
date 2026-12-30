//! The connections that walk their own Character, held between calls. Each move asks this first.

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::motion_permit::{game_native_motion_permit, NativeMotionPermit};
use super::recipient::Recipient;
use super::{
    game_native_player, game_native_world_connection, NativePlayer, NativeWorldConnection,
    NativeWorldState,
};
use crate::outside_writes::Watched;
use crate::{game_account, game_session};

/// A World Session with a Motion Permit for its own Character, which no teleport holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Walker {
    pub(super) guid: u64,
    pub(super) recipient: Recipient,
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
    let guid = active.character_guid;
    let walks = (player.character_guid, permit.character_guid) == (guid, guid);
    (walks && player.teleport.is_none()).then(|| Walker {
        guid,
        recipient: player.recipient(),
    })
}

fn watch(ctx: &ReducerContext) -> bool {
    let db = &ctx.db;
    db.game_native_world_connection().on_write(|before, after| {
        let of = |row: &NativeWorldConnection| row.connection_id;
        written(before.map(of), after.map(of));
    }) && db.game_native_player().on_write(|before, after| {
        let of = |row: &NativePlayer| row.connection_id;
        written(before.map(of), after.map(of));
    }) && db.game_native_motion_permit().on_write(|before, after| {
        let of = |row: &NativeMotionPermit| row.connection_id;
        written(before.map(of), after.map(of));
    }) && db.game_account().on_write(|_, _| written(None, None))
        && db.game_session().on_write(|_, _| written(None, None))
}

/// Without a connection, any can be meant.
fn written(before: Option<ConnectionId>, after: Option<ConnectionId>) {
    HELD.with_borrow_mut(|held| {
        if before.is_none() && after.is_none() {
            held.clear();
        }
        for connection_id in before.into_iter().chain(after) {
            held.remove(&connection_id);
        }
    });
}
