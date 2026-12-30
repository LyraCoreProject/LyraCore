use spacetimedb::{reducer, table, ConnectionId, Identity, ReducerContext, Table};

use super::{game_native_player, game_native_world_connection, NativeWorldState};
use crate::{game_account, game_world_entity};
mod projection;

#[table(accessor = game_native_conformance_connection)]
pub struct NativeConformanceConnection {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub account_id: u64,
    pub owner_identity: Identity,
}

#[table(accessor = game_native_conformance_create)]
pub struct NativeConformanceCreate {
    #[primary_key]
    pub packet_id: u64,
    pub newly_added: bool,
    pub layer: u8,
    pub gameobject_type: u8,
}

#[table(accessor = game_native_conformance_birth)]
pub struct NativeConformanceBirth {
    #[primary_key]
    pub guid: u64,
    pub viewers: Vec<u64>,
    pub added_at: spacetimedb::Timestamp,
}

crate::outside_table_catalog!(
    game_native_conformance_connection,
    game_native_conformance_create,
    game_native_conformance_birth
);

pub(crate) fn record_birth(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    instance_id: u64,
    cell: i64,
) {
    let entity = ctx.db.game_world_entity().guid().find(guid);
    let subject = entity.as_ref().map(crate::aoi::Subject::of);
    let viewers = crate::aoi::sight_viewers(ctx, map_id, instance_id, cell)
        .filter(|viewer| {
            super::world_session(ctx, viewer.guid).is_some()
                && subject
                    .as_ref()
                    .is_none_or(|subject| viewer.sees_entity(ctx, subject))
        })
        .map(|viewer| viewer.guid)
        .collect();
    record_birth_for(ctx, guid, viewers);
}

pub(crate) fn record_birth_for(ctx: &ReducerContext, guid: u64, mut viewers: Vec<u64>) {
    // Rows of a live table come in any order, and the native replay compares this list.
    viewers.sort_unstable();
    let births = ctx.db.game_native_conformance_birth();
    births.guid().delete(guid);
    births.insert(NativeConformanceBirth {
        guid,
        viewers,
        added_at: ctx.timestamp,
    });
}

pub(super) fn note_create(
    ctx: &ReducerContext,
    packet_id: u64,
    object_guid: u64,
    viewer_guid: u64,
    layer: u8,
    gameobject_type: u8,
) {
    let births = ctx.db.game_native_conformance_birth();
    let mut birth = births.guid().find(object_guid);
    let newly_added = birth.as_mut().is_some_and(|birth| {
        if birth.added_at != ctx.timestamp {
            return false;
        }
        if let Some(index) = birth
            .viewers
            .iter()
            .position(|viewer| *viewer == viewer_guid)
        {
            birth.viewers.remove(index);
            true
        } else {
            false
        }
    });
    if let Some(birth) = birth {
        births.guid().update(birth);
    }
    ctx.db
        .game_native_conformance_create()
        .insert(NativeConformanceCreate {
            packet_id,
            newly_added,
            layer,
            gameobject_type,
        });
}

pub(super) fn account(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account: &mut crate::Account,
) -> Result<bool, String> {
    let Some(fixture) = ctx
        .db
        .game_native_conformance_connection()
        .connection_id()
        .find(connection_id)
    else {
        return Ok(false);
    };
    if fixture.account_id != account.id || account.banned {
        return Err("conformance Account is no longer available".into());
    }
    // World entry refuses an Account with no Identity; this copy leaves the stored Account alone.
    account.identity = Some(fixture.owner_identity);
    Ok(true)
}

pub(super) fn close(ctx: &ReducerContext, connection_id: ConnectionId) {
    projection::close(ctx, connection_id);
    ctx.db
        .game_native_conformance_connection()
        .connection_id()
        .delete(connection_id);
}

/// World entry as a 1.12 client leaves it: logged in, with its Character named as its mover.
#[reducer]
pub fn debug_native_enter_world(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    debug_native_enter_world_unconfirmed(ctx, character_guid)?;
    let connection_id = super::connection_id(ctx)?;
    let player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection_id);
    if let Some(player) = player {
        super::motion_permit::client_took_mover(ctx, &player, character_guid);
    }
    Ok(())
}

/// World entry before CMSG_SET_ACTIVE_MOVER, for a conformance scenario that sends its own.
#[reducer]
pub fn debug_native_enter_world_unconfirmed(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let connection_id = super::connection_id(ctx)?;
    let connection = ctx
        .db
        .game_native_world_connection()
        .connection_id()
        .find(connection_id)
        .ok_or("native connection is not open")?;
    if !matches!(connection.state, NativeWorldState::AwaitingProof) {
        return Err("debug world entry requires an unauthenticated connection".into());
    }
    let character = crate::helpers::character_by_guid(ctx, character_guid)
        .ok_or("Character no longer exists")?;
    let account = ctx
        .db
        .game_account()
        .id()
        .find(character.account_id)
        .ok_or("Account no longer exists")?;
    if account.banned {
        return Err("Account is banned".into());
    }
    ctx.db
        .game_native_conformance_connection()
        .insert(NativeConformanceConnection {
            connection_id,
            account_id: account.id,
            owner_identity: account.identity.unwrap_or(ctx.sender()),
        });
    super::world::enter_character(
        ctx,
        connection,
        account.id,
        character_guid,
        crate::character::WorldEntry::Login,
        0,
        None,
    )
}

/// Moves the away World Session of `connection` off its World Shard and back, as a Character
/// Transfer there and back does.
#[reducer]
pub fn debug_native_away_round_trip(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use super::realm_shard::game_native_away;
    let world = ctx
        .db
        .game_native_away()
        .account_id()
        .find(account_id)
        .filter(|away| away.connection_id == ConnectionId::from_u128(connection))
        .and_then(|away| away.world.or_else(|| crate::peer::world_shard(ctx)))
        .ok_or("the Account has no away World Session for this connection")?;
    super::replacement::moved(ctx, account_id, connection, world, world);
    Ok(())
}

/// Delivers an Ok answer from this Realm Shard's World Shard to a send of the end of `connection`
/// that no owed end counts, as a late answer does.
#[reducer]
pub fn debug_late_world_session_end_answer(
    ctx: &ReducerContext,
    account_id: u64,
    connection: u128,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let world = crate::peer::world_shard(ctx).ok_or("this Shard has no World Shard")?;
    super::replacement::accepted(
        ctx,
        &super::replacement::WorldSessionEnd {
            id: u64::MAX,
            database: crate::remote_bindings::peer::Identity(world),
            connection,
            account_id,
        },
    );
    Ok(())
}
