use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::movement_flags::ON_TRANSPORT;
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::NativePlayer;
use crate::spell::charm::Mover;
use crate::world::game_world_entity;

/// A World Session whose movement the Native Host relays to observers.
#[table(accessor = game_native_motion_permit, name = "volatile_game_native_motion_permit")]
#[derive(PartialEq)]
pub struct NativeMotionPermit {
    #[primary_key]
    pub connection_id: ConnectionId,
    /// The unit the session moves: its Character, or the unit that Character possesses.
    #[unique]
    pub character_guid: u64,
    /// A turn may wait in the Host for the next call. False while a turn can show a hidden unit.
    #[default(false)]
    pub turns_wait: bool,
}

/// A missing row means the Character is the mover. Zero means no mover.
#[table(accessor = game_native_client_mover, name = "volatile_game_native_client_mover")]
pub struct NativeClientMover {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub mover_guid: u64,
}

crate::outside_table_catalog!(game_native_motion_permit, game_native_client_mover);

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

/// The unit the session's movement packets move and the permit that names it; `None` for no unit.
pub(super) fn mover(
    ctx: &ReducerContext,
    player: &NativePlayer,
) -> Option<(u64, Option<NativeMotionPermit>)> {
    let permit = ctx
        .db
        .game_native_motion_permit()
        .connection_id()
        .find(player.connection_id);
    match permit {
        Some(permit) => Some((permit.character_guid, Some(permit))),
        None => confirmed_mover(ctx, player.connection_id, player.character_guid)
            .map(|mover_guid| (mover_guid, None)),
    }
}

/// Movement itself can change a held permit only on boarding or leaving a Transport, or if it leads
/// away from the last hidden unit.
pub(super) fn moved(
    ctx: &ReducerContext,
    guid: u64,
    permit: Option<NativeMotionPermit>,
    boarding_may_change: bool,
) {
    let settled = |permit: NativeMotionPermit| permit.turns_wait || permit.character_guid != guid;
    if permit.is_some_and(settled) && !boarding_may_change {
        return;
    }
    refresh_character(ctx, guid);
}

/// A hidden unit is so near that a turn of the Character can show it.
pub(crate) fn turns_matter(ctx: &ReducerContext, guid: u64) {
    let permits = ctx.db.game_native_motion_permit();
    let permit = permits.character_guid().find(guid);
    if let Some(permit) = permit.filter(|permit| permit.turns_wait) {
        permits.connection_id().update(NativeMotionPermit {
            turns_wait: false,
            ..permit
        });
    }
}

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

/// vmangos HandleSetActiveMoverOpcode corrects a wrong nonempty guid to the server's mover,
/// skipping the root acknowledgement and pet dismissal. An empty guid confirms no mover.
pub(super) fn client_took_mover(ctx: &ReducerContext, player: &NativePlayer, requested: u64) {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    let server = match crate::spell::charm::mover_of(ctx, guid) {
        Mover::Unit(unit) => unit,
        Mover::Itself | Mover::Nothing => guid,
    };
    let mover_guid = if requested == 0 { 0 } else { server };
    let movers = ctx.db.game_native_client_mover();
    let previous = movers.connection_id().find(connection_id);
    if mover_guid == guid {
        if previous.is_none() {
            return;
        }
        movers.connection_id().delete(connection_id);
    } else {
        let row = NativeClientMover {
            connection_id,
            mover_guid,
        };
        if previous.is_some() {
            movers.connection_id().update(row);
        } else {
            movers.insert(row);
        }
    }
    refresh_character(ctx, guid);
    if requested != server {
        return;
    }
    if lyracore_shared::guid::is_unit(server) && crate::spell::is_movement_blocked(ctx, server) {
        super::charm::rooted(ctx, guid, server, true);
    }
    if let Some(previous) = previous.filter(|row| row.mover_guid != 0 && row.mover_guid != server) {
        crate::spell::charm::mover_returned(ctx, guid, previous.mover_guid);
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

fn may_sample_heartbeats(mut attackers: impl Iterator<Item = u64>) -> bool {
    !attackers.any(lyracore_shared::guid::is_unit)
}

#[test]
fn a_chased_character_sends_every_heartbeat_until_the_last_creature_stops() {
    let wolf = lyracore_shared::guid::creature(299, 1);
    let kobold = lyracore_shared::guid::creature(6, 2);
    assert!(!may_sample_heartbeats([wolf, kobold].into_iter()));
    assert!(!may_sample_heartbeats([2, kobold].into_iter()));
    assert!(may_sample_heartbeats([2].into_iter()));
    assert!(may_sample_heartbeats(std::iter::empty()));
}

fn can_relay(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_melee_attack;

    // A skipped half-second heartbeat can hide 3.5 yd of separation from a swing.
    may_sample_heartbeats(
        ctx.db
            .game_melee_attack()
            .by_target()
            .filter(guid)
            .map(|row| row.attacker_guid),
    )
}

/// The confirmed mover, while it moves freely.
fn free_mover(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) -> Option<u64> {
    let mover_guid = confirmed_mover(ctx, connection_id, guid)?;
    let mover = ctx.db.game_world_entity().guid().find(mover_guid)?;
    let free = (!mover.dead || mover.player_flags & GHOST != 0)
        && (mover.instance_id == 0 || !crate::battleground::match_ended(ctx, mover_guid))
        && mover.movement_flags & ON_TRANSPORT == 0
        && !crate::taxi::is_in_flight(ctx, guid)
        && !crate::spell::is_movement_blocked(ctx, mover_guid)
        && !crate::spell::charm::moves_on_its_own(ctx, &mover)
        && (mover_guid != guid || can_relay(ctx, guid));
    free.then_some(mover_guid)
}

/// Recheck all permit conditions when any one of them changes.
fn refresh(ctx: &ReducerContext, player: &NativePlayer, permit: Option<NativeMotionPermit>) {
    let (connection_id, guid) = (player.connection_id, player.character_guid);
    let mover = if player.teleport.is_some() {
        None
    } else {
        free_mover(ctx, connection_id, guid)
    };
    let next = mover.map(|character_guid| NativeMotionPermit {
        connection_id,
        character_guid,
        turns_wait: character_guid == guid && !crate::aoi::turn_can_show(ctx, guid),
    });
    let permits = ctx.db.game_native_motion_permit();
    match (permit, next) {
        (None, Some(next)) => {
            permits.insert(next);
        }
        (Some(permit), Some(next)) if permit != next => {
            permits.connection_id().update(next);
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
}
