//! What clients are told when a charm or a possession lands and when it lifts.

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{
    opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    SMSG_CLIENT_CONTROL_UPDATE, SMSG_SPLINE_MOVE_SET_RUN_MODE, SMSG_SPLINE_MOVE_SET_WALK_MODE,
};
use lyracore_protocol::messages::Guid;
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::game_native_player;
use crate::compact::special;
use crate::spell::charm::{mover_of, Charm, Mover};
use crate::{game_world_entity, WorldEntity};

fn is_character(guid: u64) -> bool {
    lyracore_shared::guid::high(guid) == 0
}

/// vmangos `Player::SetClientControl`: whether the Character's client moves `unit_guid`.
pub(crate) fn client_control(
    ctx: &ReducerContext,
    character_guid: u64,
    unit_guid: u64,
    allow_movement: bool,
) {
    super::send_to_character(
        ctx,
        character_guid,
        ServerOpcodeMessage::SMSG_CLIENT_CONTROL_UPDATE(Box::new(SMSG_CLIENT_CONTROL_UPDATE {
            guid: Guid::new(unit_guid),
            allow_movement,
        })),
        super::EncodeFailure::Log,
    );
}

/// SMSG_FORCE_MOVE_ROOT or UNROOT for the unit a Character's client moves, as vmangos
/// `MovementPacketSender::AddMovementFlagChangeToController` sends its controller.
pub(crate) fn rooted(ctx: &ReducerContext, possessor_guid: u64, unit_guid: u64, rooted: bool) {
    let (opcode, body) = super::movement_orders::force_root(ctx, possessor_guid, unit_guid, rooted);
    super::send_raw_to_character(ctx, possessor_guid, opcode, body);
}

fn gait_packet(unit: u64, walking: bool) -> lyracore_protocol::world::Packet {
    let guid = Guid::new(unit);
    super::bounded(if walking {
        ServerOpcodeMessage::SMSG_SPLINE_MOVE_SET_WALK_MODE(SMSG_SPLINE_MOVE_SET_WALK_MODE { guid })
    } else {
        ServerOpcodeMessage::SMSG_SPLINE_MOVE_SET_RUN_MODE(SMSG_SPLINE_MOVE_SET_RUN_MODE { guid })
    })
}

/// MovementPacketSender::SendToggleRunWalkToAll includes the controller.
pub(crate) fn walk_mode(ctx: &ReducerContext, unit: u64, walking: bool) {
    if ctx.db.game_native_player().count() != 0 {
        let packet = gait_packet(unit, walking);
        super::visibility::broadcast(ctx, unit, packet.opcode, packet.body, false);
    }
}

#[table(
    accessor = game_native_camera,
    name = "volatile_game_native_camera",
    scheduled(apply_camera),
)]
pub struct NativeCamera {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection_id: ConnectionId,
    pub viewed_guid: u64,
}

crate::outside_table_catalog!(game_native_camera);

pub(super) fn clear_camera(ctx: &ReducerContext, connection: ConnectionId) {
    ctx.db
        .game_native_camera()
        .connection_id()
        .delete(connection);
}

// Player::ScheduleCameraUpdate sends an unopposed reset immediately.
fn camera_delay(pending: u64, next: u64) -> Option<TimeDuration> {
    (pending != 0 || next != 0).then(|| TimeDuration::from_micros(400_000))
}

fn camera_cell(reset: bool, viewer: (u32, u64), target: (u32, u64), cell: i64) -> Option<i64> {
    (!reset && viewer == target).then_some(cell)
}

pub(crate) fn possession_focus(ctx: &ReducerContext, viewer: &WorldEntity) -> Option<WorldEntity> {
    let charm = special::ask(ctx, viewer.guid, special::CHARM, || {
        crate::spell::charm::charm_of(ctx, viewer.guid)
    });
    let charm = charm.filter(Charm::moves_the_unit)?;
    let target = ctx.db.game_world_entity().guid().find(charm.charmed_guid)?;
    camera_cell(
        charm.camera_reset,
        (viewer.map_id, viewer.instance_id),
        (target.map_id, target.instance_id),
        target.cell,
    )
    .map(|_| target)
}

pub(super) fn view_possession(ctx: &ReducerContext, guid: u64, viewing: bool) -> bool {
    use crate::spell::charm::{charm_of, game_charm};
    let Some(mut charm) = charm_of(ctx, guid).filter(Charm::moves_the_unit) else {
        return false;
    };
    if charm.camera_reset == viewing {
        charm.camera_reset = !viewing;
        ctx.db.game_charm().charmed_guid().update(charm);
        crate::aoi::refresh_camera(ctx, guid);
    }
    true
}

pub(crate) fn far_sight(ctx: &ReducerContext, character_guid: u64, viewed_guid: u64) {
    if !crate::aoi::set_camera(ctx, character_guid, viewed_guid) {
        return;
    }
    let Some(player) = super::world_session(ctx, character_guid) else {
        return;
    };
    let connection_id = player.connection_id;
    let timers = ctx.db.game_native_camera();
    let pending = timers
        .connection_id()
        .find(connection_id)
        .map_or(0, |row| row.viewed_guid);
    clear_camera(ctx, connection_id);
    if let Some(delay) = camera_delay(pending, viewed_guid) {
        timers.insert(NativeCamera {
            id: 0,
            scheduled_at: crate::time::schedule_time(ctx, crate::time::now(ctx) + delay),
            connection_id,
            viewed_guid,
        });
    } else {
        send_camera(ctx, character_guid, viewed_guid);
    }
}

#[reducer]
pub fn apply_camera(ctx: &ReducerContext, row: NativeCamera) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db.game_native_camera().id().delete(row.id);
    if let Some(player) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(row.connection_id)
    {
        send_camera(ctx, player.character_guid, row.viewed_guid);
    }
}

fn send_camera(ctx: &ReducerContext, character_guid: u64, viewed_guid: u64) {
    let (opcode, body) = codec::build_far_sight_values(character_guid, viewed_guid);
    super::send_raw_to_character(ctx, character_guid, opcode, body);
}

fn requires_self_mover(message: &ClientOpcodeMessage) -> bool {
    use ClientOpcodeMessage as M;
    matches!(
        message,
        M::CMSG_USE_ITEM(_)
            | M::CMSG_OPEN_ITEM(_)
            | M::CMSG_GAMEOBJ_USE(_)
            | M::CMSG_MEETINGSTONE_JOIN(_)
            | M::CMSG_PET_CANCEL_AURA(_)
    )
}

/// A client moving another unit cannot use items, interact with GameObjects, join a
/// Meeting Stone queue or cancel pet Auras. Moving another Character also blocks cast
/// and channel cancellation. A possessed Character's own client cannot cancel an Aura.
pub(super) fn ignores(
    ctx: &ReducerContext,
    character_guid: u64,
    message: &ClientOpcodeMessage,
) -> bool {
    use ClientOpcodeMessage as M;
    let not_self_mover = requires_self_mover(message);
    let remote_player = matches!(
        message,
        M::CMSG_CANCEL_CAST(_) | M::CMSG_CANCEL_CHANNELLING(_)
    );
    let cancels_an_aura = matches!(message, M::CMSG_CANCEL_AURA(_));
    if !not_self_mover && !remote_player && !cancels_an_aura {
        return false;
    }
    match mover_of(ctx, character_guid) {
        Mover::Itself => false,
        Mover::Unit(unit_guid) => {
            not_self_mover || (remote_player && lyracore_shared::guid::high(unit_guid) == 0)
        }
        Mover::Nothing => {
            cancels_an_aura
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(character_guid)
                    .is_some_and(|body| {
                        body.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED != 0
                    })
        }
    }
}

/// vmangos `Unit::ModPossess` order: charm fields, far sight view, bar, mover.
pub(crate) fn landed(ctx: &ReducerContext, charm: &Charm, unit: &WorldEntity) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let charmer_guid = charm.charmer_guid;
    let (opcode, body) = codec::build_charmed_values(
        unit.guid,
        charmer_guid,
        unit.faction_template,
        unit.unit_flags | super::aura::fields::held(ctx, unit).flags,
    );
    super::visibility::broadcast(ctx, unit.guid, opcode, body, false);
    let (opcode, body) = codec::build_charm_values(charmer_guid, unit.guid);
    super::visibility::broadcast(ctx, charmer_guid, opcode, body, false);
    if unit.is_player() {
        client_control(ctx, unit.guid, unit.guid, false);
    }
    if !is_character(charmer_guid) {
        return;
    }
    if charm.moves_the_unit() {
        crate::aoi::refresh_camera(ctx, charmer_guid);
        far_sight(ctx, charmer_guid, unit.guid);
    } else {
        // HandleModCharm calls UpdateControl before CharmSpellInitialize.
        // This announces the target's state without granting possession.
        client_control(
            ctx,
            charmer_guid,
            unit.guid,
            !crate::spell::is_fleeing_or_confused(ctx, unit.guid),
        );
    }
    if !charm.holds_own_pet() {
        super::pet::charm_bar(ctx, charm, unit);
    }
    if charm.moves_the_unit() {
        let steers = !crate::spell::charm::moves_on_its_own(ctx, unit);
        client_control(ctx, charmer_guid, unit.guid, steers);
    }
    // HandleModPossess and HandleModCharm send owner fields once, on application.
    if unit.is_player() {
        if let Some((opcode, body)) = super::pet::character_owner_values(ctx, unit) {
            super::send_raw_to_character(ctx, charmer_guid, opcode, body);
        }
    }
    // vmangos `Player::ModPossessPet` roots a pet held in place for its controller; `ModPossess`
    // leaves that to `HandleSetActiveMoverOpcode`.
    if charm.holds_own_pet() && crate::spell::is_movement_blocked(ctx, unit.guid) {
        rooted(ctx, charmer_guid, unit.guid, true);
    }
}

/// `unit` is `None` when the charmed unit has left the world.
pub(crate) fn lifted(ctx: &ReducerContext, charm: &Charm, unit: Option<&WorldEntity>) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let charmer_guid = charm.charmer_guid;
    if is_character(charmer_guid) {
        // vmangos `ModPossess` unapply: `UpdateControl` gives the possessor its own body back
        // unless it flees or is confused, then takes the unit; `ModPossessPet` sends neither.
        if charm.moves_the_unit() && !charm.holds_own_pet() {
            let steers = !crate::spell::is_fleeing_or_confused(ctx, charmer_guid);
            client_control(ctx, charmer_guid, charmer_guid, steers);
            client_control(ctx, charmer_guid, charm.charmed_guid, false);
        }
        if charm.moves_the_unit() {
            far_sight(ctx, charmer_guid, 0);
            crate::aoi::refresh_camera(ctx, charmer_guid);
        }
        if !charm.holds_own_pet() {
            super::send_to_character(
                ctx,
                charmer_guid,
                ServerOpcodeMessage::SMSG_PET_SPELLS(Box::new(codec::build_pet_spells_clear())),
                super::EncodeFailure::Log,
            );
        }
    }
    let (opcode, body) = codec::build_charm_values(charmer_guid, 0);
    super::visibility::broadcast(ctx, charmer_guid, opcode, body, false);
    let Some(unit) = unit else {
        return;
    };
    let (opcode, body) = codec::build_charmed_values(
        unit.guid,
        0,
        unit.faction_template,
        unit.unit_flags | super::aura::fields::held(ctx, unit).flags,
    );
    super::visibility::broadcast(ctx, unit.guid, opcode, body, false);
    if unit.is_player() {
        let steers = !crate::spell::is_fleeing_or_confused(ctx, unit.guid);
        client_control(ctx, unit.guid, unit.guid, steers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_meeting_stone_join_requires_control_of_your_own_body() {
        let join = lyracore_protocol::world::decode(
            codec::CMSG_MEETINGSTONE_JOIN_OPCODE,
            &1u64.to_le_bytes(),
        )
        .unwrap();
        assert!(requires_self_mover(&join));
        assert!(!requires_self_mover(
            &ClientOpcodeMessage::CMSG_MEETINGSTONE_INFO
        ));
        assert!(!requires_self_mover(
            &ClientOpcodeMessage::CMSG_MEETINGSTONE_LEAVE
        ));
    }

    #[test]
    fn possession_camera_follows_the_mover_until_reset_or_map_change() {
        let view = |reset, map| camera_cell(reset, (1, 2), map, 42);
        assert_eq!(view(false, (1, 2)), Some(42));
        assert_eq!(view(true, (1, 2)), None);
        assert_eq!(view(false, (1, 3)), None);
        assert_eq!(view(false, (0, 2)), None);
    }

    #[test]
    fn possession_release_replaces_a_pending_camera_switch_for_one_batch() {
        let batch = Some(TimeDuration::from_micros(400_000));
        assert_eq!(camera_delay(0, 42), batch);
        assert_eq!(camera_delay(42, 0), batch);
        assert_eq!(camera_delay(0, 0), None);
    }

    #[test]
    fn possession_gait_packets_pack_the_movers_guid() {
        for (walking, opcode) in [(false, 0x030d), (true, 0x030e)] {
            let packet = gait_packet(0xf100_0000_0000_002a, walking);
            assert_eq!(packet.opcode, opcode);
            assert_eq!(packet.body, [0x81, 0x2a, 0xf1]);
        }
    }
}
