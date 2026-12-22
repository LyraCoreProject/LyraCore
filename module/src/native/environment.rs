use crate::config::{game_cinematic_waypoint, CinematicWaypoint};
use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, WeatherChangeType},
};
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::game_native_player;
use crate::{game_world_entity, BreathRelayEvent, WorldEntity, ZoneWeather};

fn weather_packet(
    weather: codec::ZoneWeatherView,
    change: WeatherChangeType,
) -> lyracore_protocol::world::Packet {
    super::bounded(ServerOpcodeMessage::SMSG_WEATHER(Box::new(
        codec::build_weather(weather, change),
    )))
}

/// vmangos `Player::SendCinematicStart`.
pub(crate) fn trigger_cinematic(ctx: &ReducerContext, guid: u64, sequence: u32) {
    if let Some(mut player) = super::world_session(ctx, guid) {
        player.cinematic_active = sequence != 0;
        let connection = player.connection_id;
        ctx.db.game_native_player().connection_id().update(player);
        start_camera(ctx, connection, guid, sequence);
        let (opcode, body) = codec::build_trigger_cinematic(sequence);
        super::send_raw(ctx, connection, opcode, body, false);
    }
}

pub(super) fn enter_zone(ctx: &ReducerContext, connection: ConnectionId, entity: &WorldEntity) {
    let (map, zone) = (entity.map_id, entity.zone_id);
    let invasion = crate::game_events::scourge::initial(ctx);
    let mut zone_states = crate::battleground::initial_world_states(ctx, map, entity.instance_id);
    crate::pvp::plaguelands::initial(ctx, entity, &mut zone_states);
    crate::pvp::silithyst::initial(ctx, entity, &mut zone_states);
    crate::game_events::war_effort::append(ctx, &mut zone_states);
    let (opcode, body) = codec::build_initial_world_states(map, zone, &invasion, &zone_states);
    super::send_raw(ctx, connection, opcode, body, false);
    let state = crate::weather::on_arrival(ctx, entity);
    let packet = weather_packet(
        codec::ZoneWeatherView {
            weather_type: state.weather_type,
            intensity: state.intensity,
        },
        WeatherChangeType::Smooth,
    );
    super::send_raw(ctx, connection, packet.opcode, packet.body, false);
}

pub(crate) fn broadcast_world_states(ctx: &ReducerContext, states: &[(u32, i32)]) {
    let packets: Vec<_> = states
        .iter()
        .map(|&(id, value)| codec::build_update_world_state(id, value))
        .collect();
    for player in ctx.db.game_native_player().iter() {
        for (opcode, body) in &packets {
            super::send_raw(ctx, player.connection_id, *opcode, body.clone(), false);
        }
    }
}

pub(super) fn zone_changed(ctx: &ReducerContext, entity: &WorldEntity) {
    if let Some(mut owner) = super::world_session(ctx, entity.guid) {
        crate::pvp::plaguelands::leave(ctx, entity, owner.zone_id, false);
        crate::pvp::silithyst::leave(ctx, entity.guid, owner.zone_id);
        owner.zone_id = entity.zone_id;
        let connection = owner.connection_id;
        ctx.db.game_native_player().connection_id().update(owner);
        enter_zone(ctx, connection, entity);
        crate::pvp::plaguelands::enter(ctx, entity);
        crate::pvp::silithyst::enter(ctx, entity);
    }
}

pub(crate) fn weather_changed(ctx: &ReducerContext, row: &ZoneWeather, scope: Option<u128>) {
    let packet = weather_packet(
        codec::ZoneWeatherView {
            weather_type: row.weather_type,
            intensity: row.intensity,
        },
        WeatherChangeType::Smooth,
    );
    for owner in ctx.db.game_native_player().by_zone().filter(row.zone_id) {
        if let Some(key) = scope {
            if !ctx
                .db
                .game_world_entity()
                .guid()
                .find(owner.character_guid)
                .is_some_and(|entity| crate::weather::scope(&entity) == key)
            {
                continue;
            }
        }
        super::send_raw(
            ctx,
            owner.connection_id,
            packet.opcode,
            packet.body.clone(),
            false,
        );
    }
}

pub(crate) fn breath_event(ctx: &ReducerContext, row: &BreathRelayEvent) {
    let mut message = match row.kind {
        crate::breath_relay::KIND_START | crate::breath_relay::KIND_BREATH_RECOVER => {
            codec::build_breath_timer_start(
                row.kind == crate::breath_relay::KIND_START,
                row.time_remaining_ms,
                row.duration_ms,
            )
        }
        crate::breath_relay::KIND_STOP => codec::build_breath_timer_stop(),
        crate::breath_relay::KIND_DROWNING_DAMAGE => {
            codec::build_drowning_damage_log(row.character_guid, row.damage)
        }
        crate::breath_relay::KIND_FATIGUE_DRAIN => {
            codec::build_fatigue_timer_start(true, row.time_remaining_ms, row.duration_ms)
        }
        crate::breath_relay::KIND_FATIGUE_RECOVER => {
            codec::build_fatigue_timer_start(false, row.time_remaining_ms, row.duration_ms)
        }
        crate::breath_relay::KIND_FATIGUE_STOP => codec::build_fatigue_timer_stop(),
        crate::breath_relay::KIND_EXHAUSTION_DAMAGE => {
            codec::build_exhaustion_damage_log(row.character_guid, row.damage)
        }
        _ => return,
    };
    if let ServerOpcodeMessage::SMSG_START_MIRROR_TIMER(timer) = &mut message {
        // Player::SendMirrorTimers resends the full timer on a freeze change.
        timer.is_frozen = matches!(
            row.kind,
            crate::breath_relay::KIND_START | crate::breath_relay::KIND_FATIGUE_DRAIN
        ) && crate::gm::in_mode(ctx, row.character_guid);
    }
    if matches!(
        message,
        ServerOpcodeMessage::SMSG_ENVIRONMENTAL_DAMAGE_LOG(_)
    ) {
        let packet = super::bounded(message);
        super::visibility::broadcast(ctx, row.character_guid, packet.opcode, packet.body, false);
        return;
    }
    super::send_to_character(
        ctx,
        row.character_guid,
        message,
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn fall_damage(ctx: &ReducerContext, guid: u64, damage: u32) {
    if damage == 0 {
        return;
    }
    damage_log(
        ctx,
        guid,
        lyracore_protocol::messages::vanilla::EnvironmentalDamageType::Fall,
        damage,
        0,
        0,
    );
}

pub(crate) fn damage_log(
    ctx: &ReducerContext,
    guid: u64,
    damage_type: lyracore_protocol::messages::vanilla::EnvironmentalDamageType,
    damage: u32,
    absorb: u32,
    resist: u32,
) {
    let packet = super::bounded(ServerOpcodeMessage::SMSG_ENVIRONMENTAL_DAMAGE_LOG(
        Box::new(
            lyracore_protocol::messages::vanilla::SMSG_ENVIRONMENTAL_DAMAGE_LOG {
                guid: lyracore_protocol::messages::Guid::new(guid),
                damage_type,
                damage,
                absorb,
                resist,
            },
        ),
    ));
    super::visibility::broadcast(ctx, guid, packet.opcode, packet.body, false);
}

#[table(
    accessor = game_cinematic_camera,
    name = "volatile_game_cinematic_camera",
    scheduled(tick_cinematic),
)]
pub struct CinematicCamera {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection_id: ConnectionId,
    pub sequence: u32,
    pub started_ms: u64,
    pub start_x: f32,
    pub start_y: f32,
}
crate::outside_table_catalog!(game_cinematic_camera);

pub(super) fn clear_cinematic(ctx: &ReducerContext, connection: ConnectionId) {
    ctx.db
        .game_cinematic_camera()
        .connection_id()
        .delete(connection);
}

pub(super) fn start_camera(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    sequence: u32,
) {
    clear_cinematic(ctx, connection_id);
    if sequence == 0 {
        crate::aoi::cinematic_view(ctx, guid, None);
        return;
    }
    if ctx
        .db
        .game_cinematic_waypoint()
        .by_sequence()
        .filter(sequence)
        .next()
        .is_none()
    {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let start = crate::world::position(ctx, &unit);
    ctx.db.game_cinematic_camera().insert(CinematicCamera {
        id: 0,
        scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(1_000_000)),
        connection_id,
        sequence,
        started_ms: crate::time::now_ms(ctx),
        start_x: start.x,
        start_y: start.y,
    });
}

// ObjectMgr::GetCinematicPosition chooses a strictly earlier marker, falling back to timer zero.
// The camera's vertical offset has no effect on the two-dimensional interest grid.
fn cinematic_cell(
    path: impl Iterator<Item = CinematicWaypoint>,
    elapsed_ms: u64,
    start_x: f32,
    start_y: f32,
) -> Option<i64> {
    let point = path
        .filter(|p| p.timer == 0 || u64::from(p.timer) < elapsed_ms)
        .max_by_key(|p| p.timer)?;
    let (dx, dy) = (start_x - point.x, start_y - point.y);
    (dx * dx > 20.0 && dy * dy > 20.0)
        .then(|| lyracore_shared::spatial::cell_id_at(point.x, point.y))
}

#[reducer]
pub fn tick_cinematic(ctx: &ReducerContext, camera: CinematicCamera) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let Some(viewer) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(camera.connection_id)
        .filter(|v| v.cinematic_active)
    else {
        clear_cinematic(ctx, camera.connection_id);
        return;
    };
    let elapsed = crate::time::now_ms(ctx).saturating_sub(camera.started_ms) + 1;
    let cell = cinematic_cell(
        ctx.db
            .game_cinematic_waypoint()
            .by_sequence()
            .filter(camera.sequence),
        elapsed,
        camera.start_x,
        camera.start_y,
    );
    crate::aoi::cinematic_view(ctx, viewer.character_guid, cell);
}

#[test]
fn cinematic_uses_the_last_earlier_marker_and_resets_near_either_start_axis() {
    let point = |timer, x, y| CinematicWaypoint {
        key: timer as u64,
        sequence: 81,
        timer,
        x,
        y,
        z: 50.0,
    };
    let path = || {
        [
            point(1000, 4.0, 500.0),
            point(0, 250.0, 800.0),
            point(2000, 500.0, 4.0),
        ]
        .into_iter()
    };
    assert_eq!(
        cinematic_cell(path(), 1000, 0.0, 0.0),
        Some(lyracore_shared::spatial::cell_id_at(250.0, 800.0))
    );
    assert_eq!(cinematic_cell(path(), 1001, 0.0, 0.0), None);
    assert_eq!(cinematic_cell(path(), 2001, 0.0, 0.0), None);
}
