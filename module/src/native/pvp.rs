use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
use spacetimedb::ReducerContext;

use super::Unhandled;

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        ClientOpcodeMessage::CMSG_TOGGLE_PVP(request) => {
            super::available_entity(ctx, guid)?;
            crate::pvp::toggle(ctx, guid, request.set.map(|set| set.enable_pvp));
            Ok(())
        }
        ClientOpcodeMessage::MSG_INSPECT_HONOR_STATS(request) => {
            let inspector = super::available_entity(ctx, guid)?;
            inspect_honor(ctx, inspector, request.guid.guid());
            Ok(())
        }
        message => Err(Unhandled::Declined(message)),
    }
}

/// As vmangos `HandleInspectHonorStatsOpcode`, a refused inspect gets no answer.
fn inspect_honor(ctx: &ReducerContext, inspector: crate::WorldEntity, target_guid: u64) {
    let inspector_guid = inspector.guid;
    if crate::inspect::apply_inspect(ctx, inspector, target_guid).is_err() {
        return;
    }
    let (opcode, body) =
        codec::build_inspect_honor_stats(target_guid, &crate::honor::view(ctx, target_guid));
    super::send_raw_to_character(ctx, inspector_guid, opcode, body);
}

/// Sends a Character with a World Session its Honor tab; `honor` is not read without one.
pub(crate) fn honor_changed(
    ctx: &ReducerContext,
    guid: u64,
    honor: impl FnOnce() -> codec::HonorView,
) {
    let Some(owner) = super::world_session(ctx, guid) else {
        return;
    };
    // PLAYER_FIELD_BYTES holds the combo points beside the highest rank, so they go along.
    let bytes = super::logout::held_player_field_bytes(ctx, guid);
    let honor = codec::HonorView {
        action_bars: bytes.action_bars,
        ..honor()
    };
    let (opcode, body) = codec::build_honor_values(guid, &honor, bytes);
    super::send_raw(ctx, owner.connection_id, opcode, body, false);
}

/// SMSG_PVP_CREDIT: the combat log line of one kill's honor.
pub(crate) fn credit(ctx: &ReducerContext, guid: u64, honor: i32, victim_guid: u64, rank: u8) {
    let (opcode, body) = codec::build_pvp_credit(honor, victim_guid, u32::from(rank));
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// World::SendZoneText sends system chat to both factions in the named zone.
pub(crate) fn zone_text(ctx: &ReducerContext, zone: u32, text: &str) {
    use super::game_native_player;
    use crate::game_world_entity;
    use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
    let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(text.into()),
    )));
    for session in ctx.db.game_native_player().by_zone().filter(zone) {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(session.character_guid)
            .is_some_and(|player| player.zone_id == zone)
        {
            super::send_raw(
                ctx,
                session.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
    }
}

/// Map::SendToPlayers filters by the opposing team across the whole map instance.
pub(crate) fn zone_under_attack(
    ctx: &ReducerContext,
    victim: &crate::WorldEntity,
    tap_race: u8,
    area_id: u32,
) {
    use crate::game_world_entity;
    for player in ctx.db.game_world_entity().by_entry().filter(0u32) {
        if receives_alert(victim, tap_race, &player) {
            // SMSG_ZONE_UNDER_ATTACK carries the raw AreaTable ID, including subzones.
            super::send_raw_to_character(ctx, player.guid, 0x0254, area_id.to_le_bytes().to_vec());
        }
    }
}

fn receives_alert(victim: &crate::WorldEntity, tap_race: u8, player: &crate::WorldEntity) -> bool {
    use lyracore_shared::faction::team_for_race;
    player.is_player()
        && player.map_id == victim.map_id
        && player.instance_id == victim.instance_id
        && team_for_race(player.race()) != team_for_race(tap_race)
}

#[cfg(test)]
mod tests {
    use super::receives_alert;
    use crate::WorldEntity;

    #[test]
    fn the_opposing_team_receives_the_alert_across_the_same_map_instance() {
        let guard = WorldEntity::blank(1, 1, 42, [0.0; 4]);
        let mut player = WorldEntity::blank(2, 1, 42, [3000.0, 0.0, 0.0, 0.0]);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        player.unit_bytes_0 = 2; // Orc
        assert!(receives_alert(&guard, 1, &player));
        assert!(!receives_alert(&guard, 6, &player));
        player.instance_id = 43;
        assert!(!receives_alert(&guard, 1, &player));
        player.instance_id = 42;
        player.map_id = 0;
        assert!(!receives_alert(&guard, 1, &player));
    }
}
