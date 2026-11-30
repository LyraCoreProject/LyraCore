use crate::creatures::{pet_guid_for, PetSummonRefusal, PET_NAME_INVALID};
use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, PetTameFailureReason, SMSG_PET_TAME_FAILURE,
    },
};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, NativeAoi, Rollback};
use crate::{
    aoi::{game_aoi_grant, WORLD_ENTITY},
    creatures::PetRenameRefusal,
    game_creature_cast,
};
use crate::{game_hunter_pet_protocol, HunterPetProtocol};

pub(super) fn rename(
    ctx: &ReducerContext,
    owner: u64,
    pet: u64,
    name: &str,
) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    crate::creatures::rename_hunter_pet(ctx, owner, pet, name).map_err(|refusal| match refusal {
        PetRenameRefusal::InvalidName => {
            Rollback::reply(ServerOpcodeMessage::SMSG_PET_NAME_INVALID, PET_NAME_INVALID)
        }
        PetRenameRefusal::Refused(refusal) => refusal.into(),
    })
}

// vmangos `WorldSession::HandlePetAbandon` sends no reply; the removal clears the pet bar.
pub(super) fn abandon(ctx: &ReducerContext, owner: u64, pet: u64) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    Ok(crate::creatures::abandon_pet(ctx, owner, pet)?)
}

fn tame_failure(refusal: PetSummonRefusal) -> ServerOpcodeMessage {
    let reason = match refusal {
        PetSummonRefusal::AnotherPetOut => PetTameFailureReason::AnotherSummonActive,
        PetSummonRefusal::NoPet => PetTameFailureReason::NoPetAvailable,
        PetSummonRefusal::Dead => PetTameFailureReason::Dead,
        PetSummonRefusal::NotDead => PetTameFailureReason::NotDead,
        PetSummonRefusal::UnitsCantTame => PetTameFailureReason::UnitsCantTame,
        PetSummonRefusal::InvalidCreature => PetTameFailureReason::InvalidCreature,
        PetSummonRefusal::CreatureAlreadyOwned => PetTameFailureReason::CreatureAlreadyOwned,
        PetSummonRefusal::TooHighLevel => PetTameFailureReason::TooHighLevel,
        PetSummonRefusal::NotTameable => PetTameFailureReason::NotTameable,
    };
    ServerOpcodeMessage::SMSG_PET_TAME_FAILURE(SMSG_PET_TAME_FAILURE { reason })
}

pub(super) fn tame_failure_packet(refusal: PetSummonRefusal) -> lyracore_protocol::world::Packet {
    super::bounded(tame_failure(refusal))
}

pub(crate) fn pet_refused(ctx: &ReducerContext, owner: u64, refusal: PetSummonRefusal) {
    super::send_to_character(
        ctx,
        owner,
        tame_failure(refusal),
        super::EncodeFailure::Panic,
    );
}

fn values(row: &HunterPetProtocol, owner: bool) -> (u16, Vec<u8>) {
    let pet = codec::HunterPetProtocolView {
        pet_id: row.pet_id,
        owner_guid: row.owner_guid,
        live_pet_guid: row.live_pet_guid,
        creature_entry: row.creature_entry,
        name: row.name.clone(),
        name_timestamp: row.name_timestamp,
        level: row.level,
        pet_xp: row.pet_xp,
        next_level_xp: row.next_level_xp,
        happiness: row.happiness,
        loyalty_level: row.loyalty_level,
    };
    if owner {
        codec::build_hunter_pet_values(&pet)
    } else {
        codec::build_hunter_pet_identity_values(&pet)
    }
}

/// What a Character's pet sends after its CREATE: its identity to every viewer, and its owner's
/// fields and spells to its owner.
pub(super) struct PetReplay {
    guid: u64,
    owner: u64,
    entry: u32,
    protocol: Option<HunterPetProtocol>,
    identity: Option<(u16, Vec<u8>)>,
}

/// `None` when `entity` is not a Character's pet.
pub(super) fn replay_of(ctx: &ReducerContext, entity: &crate::WorldEntity) -> Option<PetReplay> {
    if entity.owner_guid == 0 || entity.guid != pet_guid_for(entity.owner_guid) {
        return None;
    }
    let protocol = ctx
        .db
        .game_hunter_pet_protocol()
        .by_owner()
        .filter(entity.owner_guid)
        .find(|pet| pet.live_pet_guid == entity.guid);
    Some(PetReplay {
        guid: entity.guid,
        owner: entity.owner_guid,
        entry: entity.entry,
        identity: protocol.as_ref().map(|pet| values(pet, false)),
        protocol,
    })
}

impl PetReplay {
    pub(super) fn send(
        &self,
        ctx: &ReducerContext,
        connection: ConnectionId,
        viewer: u64,
    ) -> Result<(), String> {
        if viewer != self.owner {
            if let Some((opcode, body)) = &self.identity {
                super::send_raw(ctx, connection, *opcode, body.clone(), false);
            }
            return Ok(());
        }
        if let Some(pet) = &self.protocol {
            let (opcode, body) = values(pet, true);
            super::send_raw(ctx, connection, opcode, body, false);
        }
        let (opcode, body) = codec::build_owner_summon_values(viewer, self.guid);
        super::send_raw(ctx, connection, opcode, body, false);
        let spells: Vec<_> = ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(self.entry)
            .into_iter()
            .map(|cast| cast.spell_id)
            .collect();
        super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_PET_SPELLS(Box::new(codec::build_pet_spells(
                self.guid, &spells,
            ))),
            false,
        )
    }
}

pub(super) fn removed(ctx: &ReducerContext, connection: ConnectionId, viewer: u64, guid: u64) {
    if guid != pet_guid_for(viewer) {
        return;
    }
    let (opcode, body) = codec::build_owner_summon_values(viewer, 0);
    super::send_raw(ctx, connection, opcode, body, false);
    let packet = super::bounded(ServerOpcodeMessage::SMSG_PET_SPELLS(Box::new(
        codec::build_pet_spells_clear(),
    )));
    super::send_raw(ctx, connection, packet.opcode, packet.body, false);
}

pub(crate) fn changed(
    ctx: &ReducerContext,
    previous: Option<&HunterPetProtocol>,
    row: &HunterPetProtocol,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let owner = super::world_session(ctx, row.owner_guid);
    if owner.is_some()
        && ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter(row.owner_guid)
            .any(|grant| grant.layer == WORLD_ENTITY && grant.entity_guid == row.live_pet_guid)
    {
        let (opcode, body) = values(row, true);
        super::send_raw_to_character(ctx, row.owner_guid, opcode, body);
    }
    if previous.is_none_or(|old| {
        old.pet_id != row.pet_id
            || old.live_pet_guid != row.live_pet_guid
            || old.name_timestamp != row.name_timestamp
    }) {
        let (opcode, body) = values(row, false);
        super::visibility::broadcast_aoi(
            ctx,
            NativeAoi {
                layer: WORLD_ENTITY,
                entity_guid: row.live_pet_guid,
                exclude_connection: owner.map(|owner| owner.connection_id),
            },
            opcode,
            body,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pet_refusals_send_the_1_12_1_tame_failure_reason() {
        for (refusal, body) in [
            (PetSummonRefusal::AnotherPetOut, 0x05),
            (PetSummonRefusal::NoPet, 0x07),
            (PetSummonRefusal::Dead, 0x0A),
            (PetSummonRefusal::NotDead, 0x0B),
            (PetSummonRefusal::UnitsCantTame, 0x06),
            (PetSummonRefusal::InvalidCreature, 0x01),
            (PetSummonRefusal::CreatureAlreadyOwned, 0x03),
            (PetSummonRefusal::TooHighLevel, 0x09),
            (PetSummonRefusal::NotTameable, 0x04),
        ] {
            let packet = tame_failure_packet(refusal);
            assert_eq!((packet.opcode, packet.body), (0x0173, vec![body]));
        }
    }
}
