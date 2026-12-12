//! What clients are told when a charm or a possession lands and when it lifts.

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{
    opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    SMSG_CLIENT_CONTROL_UPDATE, SMSG_SPELL_UPDATE_CHAIN_TARGETS, SMSG_SPLINE_MOVE_SET_RUN_MODE,
    SMSG_SPLINE_MOVE_SET_WALK_MODE,
};
use lyracore_protocol::messages::Guid;
use spacetimedb::{ReducerContext, Table};

use super::game_native_player;
use crate::spell::charm::{mover_of, Charm, Mover};
use crate::{game_spell, game_world_entity, WorldEntity};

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
    let (opcode, body) = codec::build_force_move_root_raw(unit_guid, rooted);
    super::send_raw_to_character(ctx, possessor_guid, opcode, body);
}

fn far_sight(ctx: &ReducerContext, character_guid: u64, viewed_guid: u64) {
    let (opcode, body) = codec::build_far_sight_values(character_guid, viewed_guid);
    super::send_raw_to_character(ctx, character_guid, opcode, body);
}

/// Whether the Module ignores `message`, as vmangos's handlers do for a client that moves another
/// unit (`IsSelfMover`): item, GameObject and pet Aura requests, and a cancelled cast or channel
/// while it moves a Character. A possessed Character's client cannot cancel an Aura. vmangos's
/// handlers check nothing else, so a charmed Character's client keeps every other request.
pub(super) fn ignores(
    ctx: &ReducerContext,
    character_guid: u64,
    message: &ClientOpcodeMessage,
) -> bool {
    use ClientOpcodeMessage as M;
    let not_self_mover = matches!(
        message,
        M::CMSG_USE_ITEM(_)
            | M::CMSG_OPEN_ITEM(_)
            | M::CMSG_GAMEOBJ_USE(_)
            | M::CMSG_PET_CANCEL_AURA(_)
    );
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

/// SpellVisual.dbc channel kits used by build-5875 channeled charm and possession spells.
/// vmangos Spell::SendChannelStart excludes the caster from the chain.
fn channel_target(ctx: &ReducerContext, charm: &Charm) {
    let Some(spell) = ctx.db.game_spell().spell_id().find(charm.spell_id) else {
        return;
    };
    if spell.attributes_ex & 4 == 0 || !matches!(spell.visual_id, 137 | 177 | 1423 | 5444 | 7330) {
        return;
    }
    let packet = super::bounded(ServerOpcodeMessage::SMSG_SPELL_UPDATE_CHAIN_TARGETS(
        Box::new(SMSG_SPELL_UPDATE_CHAIN_TARGETS {
            caster: Guid::new(charm.charmer_guid),
            spell: charm.spell_id,
            targets: vec![Guid::new(charm.charmed_guid)],
        }),
    ));
    super::visibility::broadcast(ctx, charm.charmer_guid, packet.opcode, packet.body, false);
}

fn movement_mode(ctx: &ReducerContext, charm: &Charm) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(charm.charmer_guid) else {
        return;
    };
    let guid = Guid::new(charm.charmed_guid);
    let packet = super::bounded(
        if caster.movement_flags & lyracore_shared::movement_flags::WALK_MODE == 0 {
            ServerOpcodeMessage::SMSG_SPLINE_MOVE_SET_RUN_MODE(SMSG_SPLINE_MOVE_SET_RUN_MODE {
                guid,
            })
        } else {
            ServerOpcodeMessage::SMSG_SPLINE_MOVE_SET_WALK_MODE(SMSG_SPLINE_MOVE_SET_WALK_MODE {
                guid,
            })
        },
    );
    super::visibility::broadcast(ctx, charm.charmed_guid, packet.opcode, packet.body, false);
}

/// vmangos `Unit::ModPossess` order: charm fields, far sight view, bar, mover.
pub(crate) fn landed(ctx: &ReducerContext, charm: &Charm, unit: &WorldEntity) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    channel_target(ctx, charm);
    let charmer_guid = charm.charmer_guid;
    let (opcode, body) = codec::build_charmed_values(
        unit.guid,
        charmer_guid,
        unit.faction_template,
        unit.unit_flags,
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
        far_sight(ctx, charmer_guid, unit.guid);
    }
    if !charm.holds_own_pet() {
        super::pet::charm_bar(ctx, charm, unit);
    }
    if charm.moves_the_unit() {
        let steers = !crate::spell::charm::moves_on_its_own(ctx, unit);
        client_control(ctx, charmer_guid, unit.guid, steers);
        if !unit.is_player() {
            movement_mode(ctx, charm);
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
    let (opcode, body) =
        codec::build_charmed_values(unit.guid, 0, unit.faction_template, unit.unit_flags);
    super::visibility::broadcast(ctx, unit.guid, opcode, body, false);
    if unit.is_player() {
        let steers = !crate::spell::is_fleeing_or_confused(ctx, unit.guid);
        client_control(ctx, unit.guid, unit.guid, steers);
    }
}
