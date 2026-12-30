use crate::{game_character, game_creature_spawn, game_world_entity, WorldEntity};
use spacetimedb::{reducer, ReducerContext, Table};

#[reducer]
pub fn bench_operator(ctx: &ReducerContext) -> Result<(), String> {
    use crate::{game_operator, Operator};
    if !crate::helpers::called_by_host(ctx) {
        return Err("offline only".into());
    }
    ctx.db.game_operator().id().delete(0);
    ctx.db.game_operator().insert(Operator {
        id: 0,
        identity: ctx.sender(),
    });
    Ok(())
}

fn pack(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    skip: usize,
    size: usize,
) -> Result<Vec<WorldEntity>, String> {
    let mut spawns: Vec<_> = ctx
        .db
        .game_creature_spawn()
        .by_map_instance()
        .filter((map, instance))
        .filter(|s| s.movement_type == 0)
        .collect();
    spawns.sort_unstable_by_key(|s| (s.source_guid, s.guid));
    let mut choices = Vec::new();
    for spawn in spawns {
        let Some(unit) = ctx.db.game_world_entity().guid().find(spawn.guid) else {
            continue;
        };
        if !unit.dead
            && unit.npc_flags == 0
            && unit.level >= 10
            && unit.max_health >= 150
            && unit.unit_flags & (2 | 0x2000000 | 0x100 | 0x80) == 0
        {
            choices.push(unit);
        }
        if choices.len() > 2400 {
            break;
        }
    }
    for a in choices.iter().skip(skip) {
        let group: Vec<_> = std::iter::once(a)
            .chain(choices.iter().filter(|b| {
                b.guid != a.guid
                    && (a.x - b.x).abs() < 35.
                    && (a.y - b.y).abs() < 35.
                    && (a.z - b.z).abs() < 5.
            }))
            .take(size)
            .cloned()
            .collect();
        if group.len() == size {
            return Ok(group);
        }
    }
    Err(format!(
        "no pack of {size} among {} candidates",
        choices.len()
    ))
}

#[reducer]
pub fn bench_party(
    ctx: &ReducerContext,
    members: Vec<u64>,
    map: u32,
    skip: u32,
    size: u32,
    live: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !live && !crate::helpers::called_by_host(ctx) {
        return Err("offline only".into());
    }
    let party = crate::group::group_of(ctx, members[0])
        .ok_or("missing party")?
        .group_id;
    let instance = if map <= 1 {
        0
    } else {
        crate::instance::create_instance(ctx, 0, map, party)?
    };
    let mut targets = pack(ctx, map, instance, skip as usize, size.max(1) as usize)?;
    let (x, y, z) = (targets[0].x, targets[0].y, targets[0].z);
    if size > 0 {
        for (i, target) in targets.iter_mut().enumerate() {
            target
                .place(
                    x + 1.5,
                    y + i as f32 * 0.25,
                    z,
                    crate::world::MoveClock::Unchanged,
                )
                .unexplored();
            target.health = 2_000_000;
            target.max_health = target.health;
            target.faction_template = 14;
            *target = target.clone().update(ctx);
        }
    }
    for (i, &id) in members.iter().enumerate() {
        let pose = [
            x - 0.5,
            y + (i % 5) as f32 * 0.25,
            z + if size == 0 { 45. } else { 0. },
            0.,
        ];
        if instance != 0 {
            crate::instance::bind_character(ctx, id, instance, map, ctx.database_identity());
        }
        let mut c = ctx
            .db
            .game_character()
            .guid()
            .find(id)
            .ok_or("missing Character")?;
        if live && c.online {
            return Err("stage before login".into());
        }
        c.online = !live;
        c.pending_godmode = size == 0;
        c.level = 60;
        if instance == 0 {
            c.class = 8;
        }
        c.map_id = map;
        c.pending_instance_id = instance;
        [c.x, c.y, c.z, c.orientation] = pose;
        let c = ctx.db.game_character().guid().update(c);
        if !live {
            connect(ctx, id, c.zone_id)?;
            crate::world::build_player_entity(ctx, &c).insert(ctx);
            crate::aoi::enter_viewer(ctx, id)?;
        }
    }
    if live {
        return Ok(());
    }
    engage(ctx, members, targets, size, instance)
}

#[reducer]
pub fn bench_ready(ctx: &ReducerContext, members: Vec<u64>, size: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let instance = ctx
        .db
        .game_world_entity()
        .guid()
        .find(members[0])
        .ok_or("missing entrant")?
        .instance_id;
    if instance == 0 {
        return Err("no Instance".into());
    }
    let mut targets: Vec<_> = ctx
        .db
        .game_creature_spawn()
        .by_instance()
        .filter(instance)
        .filter_map(|s| ctx.db.game_world_entity().guid().find(s.guid))
        .filter(|unit| unit.max_health == 2_000_000 && !unit.dead)
        .collect();
    targets.sort_by_key(|u| u.guid);
    if targets.len() != size as usize {
        return Err("wrong pack".into());
    }
    engage(ctx, members, targets, size, instance)
}

fn engage(
    ctx: &ReducerContext,
    members: Vec<u64>,
    targets: Vec<WorldEntity>,
    size: u32,
    instance: u64,
) -> Result<(), String> {
    for &id in &members {
        let mut unit = ctx
            .db
            .game_world_entity()
            .guid()
            .find(id)
            .ok_or("missing body")?;
        if unit.instance_id != instance || unit.dead {
            return Err("entry failed".into());
        }
        unit.max_health = 2_000_000;
        unit.health = 1_000_000;
        unit.godmode = size == 0;
        if instance == 0 {
            unit.max_power = 1_000_000;
            unit.power = unit.max_power;
            for spell in [1449, 589, 139, 2061] {
                crate::spell::learn_spell(ctx, id, spell);
            }
        }
        unit.update(ctx);
    }
    if size > 0 {
        for (i, target) in targets.iter().enumerate() {
            crate::combat::arm_creature_engagement(
                ctx,
                target.guid,
                members[i % members.len()],
                false,
            );
        }
        if instance != 0 {
            for (i, &id) in members.iter().enumerate() {
                crate::combat::request_attack(ctx, id, targets[i % targets.len()].guid)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}


fn connect(ctx: &ReducerContext, id: u64, zone_id: u32) -> Result<(), String> {
    use super::{
        game_native_player, game_native_world_connection, NativeActive, NativePlayer,
        NativeWorldConnection, NativeWorldState,
    };
    use spacetimedb::ConnectionId;
    let connection_id = ConnectionId::from(u128::from(id));
    ctx.db
        .game_native_world_connection()
        .insert(NativeWorldConnection {
            connection_id,
            server_seed: 0,
            state: NativeWorldState::InWorld(NativeActive {
                account_id: id,
                character_guid: id,
            }),
            unavailable_notices: 0,
            chat_flood: None,
            who_until_micros: 0,
            group_broadcasts: None,
            addon_limit: None,
            proven: None,
        });
    ctx.db.game_native_player().insert(NativePlayer {
        connection_id,
        character_guid: id,
        account_id: id,
        open_loot: 0,
        gossip_menu: None,
        teleport: None,
        teleport_counter: 0,
        zone_id,
        gossip_root_menu_id: 0,
        teleport_started_micros: 0,
        teleport_origin: None,
        movement_orders: None,
        current_banker_guid: 0,
        release_timer: false,
        cinematic_active: false,
        locale: 0,
        pending_spline: None,
        confirmed_speeds: None,
        movement_tail: None,
        next_save_micros: i64::MAX,
        invisibility_rank: None,
        ack_due_micros: u64::MAX,
        latency_ms: 0,
    });
    Ok(())
}

/// Adds players at `xyz` as copies of players already in the world, `first` of them there now.
#[reducer]
pub fn bench_extend(ctx: &ReducerContext, first: u64, xyz: Vec<f32>) -> Result<(), String> {
    use super::{game_native_player, game_native_world_connection, NativeActive, NativeWorldState};
    use crate::{game_account, game_session};
    use spacetimedb::ConnectionId;
    const FIRST: u64 = 200_000_001;
    for (i, at) in xyz.chunks_exact(3).enumerate() {
        let (from, id) = (FIRST + i as u64 % first, FIRST + first + i as u64);
        let connection_id = ConnectionId::from(u128::from(id));
        let mut account = ctx.db.game_account().id().find(from).ok_or("account")?;
        account.id = id;
        account.username = format!("F{id}");
        let username = account.username.clone();
        ctx.db.game_account().insert(account);
        let mut session = ctx.db.game_session().account_id().find(from).ok_or("session")?;
        session.account_id = id;
        let blob = spacetimedb::sats::bsatn::to_vec(&(username, session.session_key.clone()))
            .map_err(|e| e.to_string())?;
        ctx.db.game_session().insert(session);
        let connections = ctx.db.game_native_world_connection();
        let mut connection = connections
            .connection_id()
            .find(ConnectionId::from(u128::from(from)))
            .ok_or("connection")?;
        connection.connection_id = connection_id;
        connection.state = NativeWorldState::InWorld(NativeActive {
            account_id: id,
            character_guid: id,
        });
        connection.proven =
            Some(spacetimedb::sats::bsatn::from_slice(&blob).map_err(|e| e.to_string())?);
        connections.insert(connection);
        let mut c = ctx.db.game_character().guid().find(from).ok_or("character")?;
        c.guid = id;
        c.account_id = id;
        c.name = format!("Test{id}");
        [c.x, c.y, c.z] = [at[0], at[1], at[2]];
        let c = ctx.db.game_character().insert(c);
        crate::spell::spellbook::grant_createinfo_spells(
            ctx,
            id,
            c.race,
            c.class,
            crate::skill::SkillStart::Starting,
        );
        let mut unit = crate::world::build_player_entity(ctx, &c);
        unit.health = 1_000_000;
        unit.max_health = unit.health;
        unit.godmode = true;
        unit.insert(ctx);
        crate::aoi::enter_viewer(ctx, id)?;
        let players = ctx.db.game_native_player();
        let mut player = players.character_guid().find(from).ok_or("player")?;
        player.connection_id = connection_id;
        player.character_guid = id;
        player.account_id = id;
        player.zone_id = c.zone_id;
        player.movement_tail = None;
        let player = players.insert(player);
        super::motion_permit::client_took_mover(ctx, &player, id);
        super::motion_permit::refresh_character(ctx, id);
    }
    Ok(())
}

/// Reports the awake creatures of each slice through its error.
#[reducer]
pub fn bench_awake(ctx: &ReducerContext) -> Result<(), String> {
    crate::ladder::flush();
    Err(format!("awake {:?}", crate::creatures::tick::bench_sweep(ctx)))
}

/// Reports where the extra players of the spread scene can stand, through its error.
#[reducer]
pub fn bench_npcs(ctx: &ReducerContext) -> Result<(), String> {
    let mut at: Vec<_> = ctx
        .db
        .game_world_entity()
        .iter()
        .filter(|u| u.map_id == 0 && u.instance_id == 0 && u.npc_flags != 0 && !u.dead)
        .map(|u| [u.x, u.y, u.z])
        .filter(|&[x, y, _]| {
            (-11100. < x && x < -8300. && -3000. < y && y < 1800.)
                || (-6000. < x && x < -4600. && -3600. < y && y < 1200.)
        })
        .collect();
    at.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    Err(at
        .iter()
        .flatten()
        .map(|v| format!("{:08x}", v.to_bits()))
        .collect())
}
