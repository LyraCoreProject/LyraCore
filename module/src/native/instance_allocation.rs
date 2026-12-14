use spacetimedb::{reducer, table, Identity, ReducerContext, Table};

use super::directory::{self, game_map_owner};
use super::{instance_shard::Message, peer_call, realm_party};
use crate::group::game_group;
use crate::peer::{is_peer, role, ShardRole};

#[table(accessor = game_instance_host, index(accessor = by_map, btree(columns = [map_id])))]
pub struct InstanceHost {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub map_id: u32,
    pub world: Identity,
    pub accepting: bool,
    pub last_selected: u64,
}

#[table(accessor = game_instance_placement, index(accessor = by_owner, btree(columns = [owner])))]
pub struct InstancePlacement {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner: u64,
    pub grouped: bool,
    pub map_id: u32,
    pub world: Identity,
    /// A remote handover can supersede the binding still travelling with the holder.
    #[default(0u64)]
    pub inherited: u64,
    #[default(0u64)]
    pub revision: u64,
}

crate::outside_table_catalog!(game_instance_host, game_instance_placement);

#[reducer]
pub fn operator_set_instance_host(
    ctx: &ReducerContext,
    map_id: u32,
    world: Identity,
    accepting: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !crate::instance::is_dungeon_map(map_id)
        || ctx.db.game_map_owner().map_id().find(map_id).is_none()
    {
        return Err("Instance hosting requires a dungeon with a default map owner".into());
    }
    match role(ctx) {
        Some(ShardRole::Realm { .. }) if is_peer(ctx, world) => {}
        Some(ShardRole::World { .. })
            if world == ctx.database_identity() || is_peer(ctx, world) => {}
        _ => return Err("Instance host must be a World Shard of this Realm".into()),
    }
    let new_world =
        crate::peer::world_shard(ctx).is_some() && !directory::worlds(ctx).contains(&world);
    let hosts = ctx.db.game_instance_host();
    if let Some(mut host) = hosts
        .by_map()
        .filter(map_id)
        .find(|host| host.world == world)
    {
        host.accepting = accepting;
        hosts.id().update(host);
    } else {
        hosts.insert(InstanceHost {
            id: 0,
            map_id,
            world,
            accepting,
            last_selected: 0,
        });
    }
    if new_world {
        super::realm_report::report_everything(ctx, world);
    }
    if crate::peer::realm_shard(ctx).is_some() {
        directory::report_characters(ctx);
    }
    Ok(())
}

pub(crate) fn configured(ctx: &ReducerContext, map: u32) -> bool {
    ctx.db
        .game_instance_host()
        .by_map()
        .filter(map)
        .next()
        .is_some()
}

pub(crate) fn hosts(ctx: &ReducerContext, map: u32, world: Identity) -> bool {
    ctx.db
        .game_map_owner()
        .map_id()
        .find(map)
        .is_some_and(|owner| owner.world == world)
        || ctx
            .db
            .game_instance_host()
            .by_map()
            .filter(map)
            .any(|host| host.world == world)
}

pub(super) fn worlds(ctx: &ReducerContext) -> impl Iterator<Item = Identity> {
    ctx.db
        .game_instance_host()
        .iter()
        .map(|host| host.world)
        .collect::<Vec<_>>()
        .into_iter()
}

impl InstancePlacement {
    fn route(&self, binding: Option<(u64, Identity)>) -> (Identity, u64) {
        // A retained run wins over a stale travelling binding until the
        // Character carries the same host and run back to the Realm.
        if self.grouped || self.inherited != 0 {
            let caught_up = binding == Some((self.inherited, self.world));
            (self.world, if caught_up { 0 } else { self.inherited })
        } else {
            (binding.map_or(self.world, |(_, world)| world), 0)
        }
    }
}

pub(super) fn select(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    binding: Option<(u64, Identity)>,
) -> Result<Identity, String> {
    if !configured(ctx, map) {
        return ctx
            .db
            .game_map_owner()
            .map_id()
            .find(map)
            .map(|owner| owner.world)
            .filter(|world| is_peer(ctx, *world))
            .ok_or("dungeon has no World Shard".into());
    }
    let group = crate::group::group_of(ctx, guid);
    let grouped = group.is_some();
    let owner = group.map_or(guid, |member| member.group_id);
    let placements = ctx.db.game_instance_placement();
    if let Some(placement) = placements
        .by_owner()
        .filter(owner)
        .find(|placement| placement.map_id == map && placement.grouped == grouped)
    {
        let (world, inherited) = placement.route(binding);
        if !hosts(ctx, map, world) || !is_peer(ctx, world) {
            return Err("assigned Instance Shard is not configured as a Peer Shard".into());
        }
        if world != placement.world || inherited != placement.inherited {
            placements.id().update(InstancePlacement {
                world,
                inherited,
                ..placement
            });
        }
        return Ok(world);
    }
    // A member may reach the entrance before the host has applied the
    // formation projection. Start with the leader's host in that window.
    let leader_host = grouped
        .then(|| ctx.db.game_group().group_id().find(owner))
        .flatten()
        .and_then(|group| {
            placements
                .by_owner()
                .filter(group.leader_guid)
                .find(|p| !p.grouped && p.map_id == map)
                .map(|p| p.world)
        });
    let world = if let Some(world) = leader_host.or(binding.map(|(_, world)| world)) {
        if !hosts(ctx, map, world) || !is_peer(ctx, world) {
            return Err("bound Instance Shard is not configured".into());
        }
        world
    } else {
        let mut host = ctx
            .db
            .game_instance_host()
            .by_map()
            .filter(map)
            .filter(|host| host.accepting && is_peer(ctx, host.world))
            .min_by_key(|host| (host.last_selected, host.id))
            .ok_or("no Instance Shard accepts new placements")?;
        host.last_selected = directory::revision(ctx);
        let world = host.world;
        ctx.db.game_instance_host().id().update(host);
        world
    };
    placements.insert(InstancePlacement {
        id: 0,
        owner,
        grouped,
        map_id: map,
        world,
        inherited: 0,
        revision: 0,
    });
    Ok(world)
}

pub(super) fn forget(ctx: &ReducerContext, owner: u64, grouped: bool) {
    let placements = ctx.db.game_instance_placement();
    let ids: Vec<_> = placements
        .by_owner()
        .filter(owner)
        .filter(|placement| placement.grouped == grouped)
        .map(|placement| placement.id)
        .collect();
    for id in ids {
        placements.id().delete(id);
    }
}

/// Instance hosts report only actual handovers, not every admission. A
/// personal handover names the run retained by the former leader.
#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct PlacementChange {
    group: u64,
    leader: u64,
    previous: Option<u64>,
    map: u32,
    inherited: u64,
    revision: u64,
}

#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct Displaced {
    change: PlacementChange,
    party: Vec<u8>,
}

pub(crate) fn adopted(
    ctx: &ReducerContext,
    group: u64,
    leader: u64,
    previous: Option<u64>,
    map: u32,
) {
    report(
        ctx,
        group,
        leader,
        previous.filter(|old| *old != leader),
        map,
        0,
    );
}

pub(crate) fn retained(ctx: &ReducerContext, holder: u64, map: u32, run: u64) {
    report(ctx, 0, holder, None, map, run);
}

fn report(
    ctx: &ReducerContext,
    group: u64,
    leader: u64,
    previous: Option<u64>,
    map: u32,
    inherited: u64,
) {
    let Some(realm) = crate::peer::realm_shard(ctx).filter(|_| configured(ctx, map)) else {
        return;
    };
    let change = PlacementChange {
        group,
        leader,
        previous,
        map,
        inherited,
        revision: directory::revision(ctx),
    };
    peer_call::send(ctx, realm, &Message::Placement(change));
}

fn current_leader(ctx: &ReducerContext, group: u64) -> Option<u64> {
    ctx.db
        .game_group()
        .group_id()
        .find(group)
        .map(|g| g.leader_guid)
}

fn accepts_handover(leader: u64, current: Option<u64>, revision: u64, applied: u64) -> bool {
    current == Some(leader) && revision > applied
}

pub(super) fn place(ctx: &ReducerContext, change: PlacementChange) -> Result<(), String> {
    directory::require_world(ctx)?;
    let world = ctx.sender();
    let map = change.map;
    if !configured(ctx, map) || !hosts(ctx, map, world) {
        return Err("handover is not from an Instance host of this map".into());
    }
    let grouped = change.group != 0;
    let owner = if grouped { change.group } else { change.leader };
    let current = if grouped {
        current_leader(ctx, change.group)
    } else {
        Some(change.leader)
    };
    let placements = ctx.db.game_instance_placement();
    let existing = placements
        .by_owner()
        .filter(owner)
        .find(|p| p.grouped == grouped && p.map_id == map);
    if !accepts_handover(
        change.leader,
        current,
        change.revision,
        existing.as_ref().map_or(0, |p| p.revision),
    ) {
        return Ok(());
    }
    let old_world = existing.as_ref().map(|p| p.world);
    let row = InstancePlacement {
        id: existing.as_ref().map_or(0, |p| p.id),
        owner,
        grouped,
        map_id: map,
        world,
        inherited: change.inherited,
        revision: change.revision,
    };
    if existing.is_some() {
        placements.id().update(row);
    } else {
        placements.insert(row);
    }
    if let Some(old) = old_world.filter(|old| grouped && *old != world && is_peer(ctx, *old)) {
        let party = realm_party::snapshot(ctx, change.leader);
        peer_call::try_send(ctx, old, &Message::Displaced(Displaced { change, party }))?;
    }
    Ok(())
}

pub(super) fn displace(ctx: &ReducerContext, call: Displaced) -> Result<(), String> {
    crate::peer::require_sender(ctx, crate::peer::realm_shard(ctx))?;
    realm_party::apply_snapshot(ctx, &call.party)?;
    let change = call.change;
    if current_leader(ctx, change.group) == Some(change.leader) {
        crate::instance::displaced(ctx, change.group, change.map, change.previous);
    }
    Ok(())
}

#[test]
fn a_handover_follows_the_current_leader_and_ignores_replayed_placements() {
    let host = Identity::from_byte_array([1; 32]);
    let stale = Identity::from_byte_array([2; 32]);
    let mut placement = InstancePlacement {
        id: 1,
        owner: 8,
        grouped: false,
        map_id: 33,
        world: host,
        inherited: 9,
        revision: 15,
    };
    assert_eq!(placement.route(None), (host, 9));
    assert_eq!(placement.route(Some((9, stale))), (host, 9));
    assert_eq!(placement.route(Some((8, host))), (host, 9));
    assert_eq!(placement.route(Some((9, host))), (host, 0));
    placement.inherited = 0;
    assert_eq!(placement.route(Some((9, stale))), (stale, 0));
    placement.grouped = true;
    assert_eq!(placement.route(Some((9, stale))), (host, 0));
    assert!(accepts_handover(8, Some(8), 15, 12));
    assert!(!accepts_handover(7, Some(8), 16, 15));
    assert!(!accepts_handover(8, None, 16, 15));
    assert!(!accepts_handover(8, Some(8), 15, 15));
    assert!(!accepts_handover(8, Some(8), 14, 15));
}
