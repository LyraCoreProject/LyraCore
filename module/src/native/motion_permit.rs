use lyracore_protocol::codec::ObservedSpeed;
use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::movement_flags::ON_TRANSPORT;
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::NativePlayer;
use crate::spell::charm::Mover;
use crate::world::game_world_entity;

/// A World Session whose movement the Native Host relays to observers.
#[table(accessor = game_native_motion_permit)]
pub struct NativeMotionPermit {
    #[primary_key]
    pub connection_id: ConnectionId,
    /// The unit the session moves: its Character, or the unit that Character possesses.
    #[unique]
    pub character_guid: u64,
}

/// A missing row means the Character is the mover. Zero means no mover.
#[table(accessor = game_native_client_mover)]
pub struct NativeClientMover {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub mover_guid: u64,
}

/// The speeds a World Session's client was told to take and has not acknowledged.
#[table(accessor = game_native_speed_change)]
pub struct NativeSpeedChange {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub run: Option<f32>,
    pub run_back: Option<f32>,
    pub swim: Option<f32>,
}

impl NativeSpeedChange {
    fn pending(&mut self, kind: ObservedSpeed) -> &mut Option<f32> {
        match kind {
            ObservedSpeed::Run => &mut self.run,
            ObservedSpeed::RunBack => &mut self.run_back,
            ObservedSpeed::Swim => &mut self.swim,
        }
    }
}

crate::outside_table_catalog!(
    game_native_motion_permit,
    game_native_client_mover,
    game_native_speed_change
);

/// Records the speed the session's client is about to be told to take.
pub(super) fn speed_sent(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    kind: ObservedSpeed,
    speed: f32,
) {
    let changes = ctx.db.game_native_speed_change();
    let existing = changes.connection_id().find(connection_id);
    let insert = existing.is_none();
    let mut row = existing.unwrap_or(NativeSpeedChange {
        connection_id,
        run: None,
        run_back: None,
        swim: None,
    });
    *row.pending(kind) = Some(speed);
    if insert {
        changes.insert(row);
    } else {
        changes.connection_id().update(row);
    }
}

/// Consume a matching acknowledgement once.
pub(super) fn speed_acknowledged(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    kind: ObservedSpeed,
    speed: f32,
) -> bool {
    let changes = ctx.db.game_native_speed_change();
    let Some(mut row) = changes.connection_id().find(connection_id) else {
        return false;
    };
    let pending = row.pending(kind);
    if !pending.is_some_and(|sent| (sent - speed).abs() < 0.01) {
        return false;
    }
    *pending = None;
    changes.connection_id().update(row);
    true
}

crate::character_owned!(delete, fn sweep_delete_game_native_motion_permit(ctx, character_guid) {
    ctx.db
        .game_native_motion_permit()
        .character_guid()
        .delete(character_guid);
});

// A Motion Permit belongs to its native connection.
crate::character_owned!(not_transported, fn sweep_transfer_game_native_motion_permit());

/// Refreshes the Motion Permit of the Character's World Session, if it has one.
pub(crate) fn refresh_character(ctx: &ReducerContext, guid: u64) {
    if let Some(player) = super::world_session(ctx, guid) {
        let permit = ctx
            .db
            .game_native_motion_permit()
            .connection_id()
            .find(player.connection_id);
        refresh(ctx, &player, permit);
    }
}

/// The unit the session's movement packets move and whether a permit names it; `None` for no unit.
pub(super) fn mover(ctx: &ReducerContext, player: &NativePlayer) -> Option<(u64, bool)> {
    let permit = ctx
        .db
        .game_native_motion_permit()
        .connection_id()
        .find(player.connection_id);
    match permit {
        Some(permit) => Some((permit.character_guid, true)),
        None => confirmed_mover(ctx, player.connection_id, player.character_guid)
            .map(|mover_guid| (mover_guid, false)),
    }
}

/// A held permit is re-checked only when the Transport flag may change.
pub(super) fn moved(ctx: &ReducerContext, guid: u64, permitted: bool, boarding_may_change: bool) {
    if permitted && !boarding_may_change {
        return;
    }
    refresh_character(ctx, guid);
}

/// A fresh login has named no mover, so its movement is dropped until CMSG_SET_ACTIVE_MOVER.
pub(super) fn login(ctx: &ReducerContext, connection_id: ConnectionId) {
    set_client_mover(ctx, connection_id, 0);
}

fn set_client_mover(ctx: &ReducerContext, connection_id: ConnectionId, mover_guid: u64) {
    let movers = ctx.db.game_native_client_mover();
    let row = NativeClientMover {
        connection_id,
        mover_guid,
    };
    if movers.connection_id().find(connection_id).is_some() {
        movers.connection_id().update(row);
    } else {
        movers.insert(row);
    }
}

/// vmangos falls back to the server mover on a wrong nonzero guid.
pub(super) fn client_took_mover(ctx: &ReducerContext, player: &NativePlayer, named_guid: u64) {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    if named_guid == 0 {
        set_client_mover(ctx, connection_id, 0);
        refresh_character(ctx, guid);
        return;
    }
    let mover_guid = match crate::spell::charm::mover_of(ctx, guid) {
        Mover::Itself => guid,
        Mover::Unit(unit_guid) => unit_guid,
        Mover::Nothing => return,
    };
    if mover_guid == guid {
        let movers = ctx.db.game_native_client_mover();
        let Some(previous) = (movers.count() != 0)
            .then(|| movers.connection_id().find(connection_id))
            .flatten()
        else {
            return;
        };
        movers.connection_id().delete(connection_id);
        refresh_character(ctx, guid);
        // Only a client that names its own Character gives a possessed pet back.
        if named_guid == guid && previous.mover_guid != 0 {
            crate::spell::charm::mover_returned(ctx, guid, previous.mover_guid);
        }
        return;
    }
    set_client_mover(ctx, connection_id, mover_guid);
    refresh_character(ctx, guid);
    // vmangos roots a creature its client takes while the creature is held in place.
    if named_guid == mover_guid
        && lyracore_shared::guid::is_unit(mover_guid)
        && crate::spell::is_movement_blocked(ctx, mover_guid)
    {
        super::charm::rooted(ctx, guid, mover_guid, true);
    }
}

/// The client cannot release a unit the Character still possesses.
pub(super) fn client_released_mover(
    ctx: &ReducerContext,
    player: &NativePlayer,
    old_guid: u64,
) -> bool {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    if client_mover(ctx, connection_id, guid) != old_guid
        || (old_guid != guid && crate::spell::charm::mover_of(ctx, guid) == Mover::Unit(old_guid))
    {
        return false;
    }
    set_client_mover(ctx, connection_id, 0);
    refresh_character(ctx, guid);
    true
}

fn client_mover(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) -> u64 {
    let movers = ctx.db.game_native_client_mover();
    if movers.count() == 0 {
        return guid;
    }
    movers
        .connection_id()
        .find(connection_id)
        .map_or(guid, |row| row.mover_guid)
}

/// Whether `mover_guid` is the unit the Character's client confirmed it moves.
pub(super) fn is_confirmed_mover(ctx: &ReducerContext, guid: u64, mover_guid: u64) -> bool {
    super::world_session(ctx, guid)
        .and_then(|player| confirmed_mover(ctx, player.connection_id, guid))
        == Some(mover_guid)
}

/// The client can still move its own Character until it confirms a possessed unit.
fn confirmed_mover(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) -> Option<u64> {
    let mover_guid = match crate::spell::charm::mover_of(ctx, guid) {
        Mover::Itself => guid,
        Mover::Unit(unit_guid) => unit_guid,
        Mover::Nothing => return None,
    };
    let client_mover = client_mover(ctx, connection_id, guid);
    (client_mover == mover_guid || client_mover == guid).then_some(client_mover)
}

/// The confirmed mover, while it moves freely.
fn free_mover(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) -> Option<u64> {
    let mover_guid = confirmed_mover(ctx, connection_id, guid)?;
    let mover = ctx.db.game_world_entity().guid().find(mover_guid)?;
    let free = (!mover.dead || mover.player_flags & GHOST != 0)
        && mover.movement_flags & ON_TRANSPORT == 0
        && !crate::taxi::is_in_flight(ctx, guid)
        && !crate::spell::is_movement_blocked(ctx, mover_guid)
        && !crate::spell::charm::moves_on_its_own(ctx, &mover);
    free.then_some(mover_guid)
}

/// Holds the permit while the World Session's mover moves freely and withdraws it otherwise.
fn refresh(ctx: &ReducerContext, player: &NativePlayer, permit: Option<NativeMotionPermit>) {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    let mover = if player.teleport.is_some() {
        None
    } else {
        free_mover(ctx, connection_id, guid)
    };
    let permits = ctx.db.game_native_motion_permit();
    match (permit, mover) {
        (None, Some(character_guid)) => {
            permits.insert(NativeMotionPermit {
                connection_id,
                character_guid,
            });
        }
        (Some(permit), Some(character_guid)) if permit.character_guid != character_guid => {
            permits.connection_id().update(NativeMotionPermit {
                connection_id,
                character_guid,
            });
        }
        (Some(_), None) => {
            permits.connection_id().delete(connection_id);
        }
        _ => {}
    }
}

pub(super) fn withdraw(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_motion_permit()
        .connection_id()
        .delete(connection_id);
}

pub(super) fn session_ended(ctx: &ReducerContext, connection_id: ConnectionId) {
    withdraw(ctx, connection_id);
    let movers = ctx.db.game_native_client_mover();
    if movers.count() != 0 {
        movers.connection_id().delete(connection_id);
    }
    ctx.db
        .game_native_speed_change()
        .connection_id()
        .delete(connection_id);
}
