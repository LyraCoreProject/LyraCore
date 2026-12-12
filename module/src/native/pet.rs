use crate::creatures::pet::PetSpeeds;
use crate::creatures::pet_spell::{self, PetCastRefusal, PetCastRequest};
use crate::creatures::pet_training::{self, UntrainRefusal};
use crate::creatures::{pet_guid_for, PetSummonRefusal, PET_NAME_INVALID};
use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, BuyResult, PetTameFailureReason, CMSG_PET_CAST_SPELL,
        CMSG_PET_SET_ACTION, SMSG_BUY_FAILED, SMSG_PET_TAME_FAILURE,
    },
    world::Packet,
};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, NativeAoi, Rollback};
use crate::spell::charm::Charm;
use crate::{
    aoi::{game_aoi_grant, WORLD_ENTITY},
    creatures::PetRenameRefusal,
    game_world_entity,
};
use crate::{
    game_creature_template, game_hunter_pet_protocol, game_live_pet_kind, HunterPetProtocol,
};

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

/// SMSG_PET_CAST_FAILED for a refused pet cast; none for a request vmangos drops unanswered.
fn cast_failed(spell: u32, refusal: &PetCastRefusal) -> Option<Packet> {
    use codec::cast_failure as code;
    let result = match refusal {
        PetCastRefusal::Ignored(_) => return None,
        PetCastRefusal::NotKnown => code::NOT_KNOWN,
        PetCastRefusal::BadImplicitTargets => code::BAD_IMPLICIT_TARGETS,
        PetCastRefusal::SpellInProgress => code::SPELL_IN_PROGRESS,
        PetCastRefusal::Gate(refusal) => super::cast::cast_result(refusal.reason),
    };
    Some(Packet {
        opcode: codec::SMSG_PET_CAST_FAILED_OPCODE,
        body: codec::build_pet_cast_failed(spell, result),
    })
}

/// Answers a refused pet cast; `clears_cooldown` for a request whose cooldown the client started.
fn refused(
    ctx: &ReducerContext,
    pet: u64,
    spell: u32,
    refusal: &PetCastRefusal,
    clears_cooldown: bool,
) -> Result<(), Rollback> {
    let Some(failed) = cast_failed(spell, refusal) else {
        return Ok(());
    };
    let mut replies = vec![failed];
    if clears_cooldown && pet_spell::spell_is_ready(ctx, pet, spell) {
        replies.push(super::bounded(ServerOpcodeMessage::SMSG_CLEAR_COOLDOWN(
            Box::new(codec::build_clear_cooldown(spell, pet)),
        )));
    }
    Err(Rollback::replies(replies, refusal.to_string()))
}

/// The Character's pet or charm that a request names; vmangos drops a request for another unit.
fn own_pet(ctx: &ReducerContext, owner: u64, pet: u64) -> Option<crate::WorldEntity> {
    crate::creatures::pet::commanded(ctx, owner, pet)
}

/// CMSG_PET_UNLEARN: untrains the Hunter pet. vmangos `HandlePetUnlearnOpcode` answers only a
/// Hunter short of the cost, with a buy failure.
pub(super) fn unlearn(ctx: &ReducerContext, owner: u64, pet: u64) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    if pet_training::untrain(ctx, owner, pet) == Err(UntrainRefusal::NotEnoughMoney) {
        super::send_to_character(
            ctx,
            owner,
            ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(SMSG_BUY_FAILED {
                guid: lyracore_protocol::messages::Guid::new(0),
                item: 0,
                result: BuyResult::NotEnoughMoney,
            })),
            super::EncodeFailure::Panic,
        );
    }
    Ok(())
}

/// vmangos `Player::SendPetSkillWipeConfirm`: the pet a pet trainer untrains and what it costs.
pub(super) fn untrain_confirm(
    ctx: &ReducerContext,
    connection: ConnectionId,
    owner: u64,
) -> Result<(), String> {
    match pet_training::untrain_offer(ctx, owner) {
        Some((pet, cost)) => super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_PET_UNLEARN_CONFIRM(Box::new(
                codec::build_pet_unlearn_confirm(pet, cost),
            )),
            false,
        ),
        None => Ok(()),
    }
}

/// CMSG_PET_ACTION: a spell button casts the spell; a command or reaction button sets the state.
/// vmangos `HandlePetAction` drops every request while the bar is disabled.
pub(super) fn action(
    ctx: &ReducerContext,
    owner: u64,
    pet: u64,
    data: u32,
    target: u64,
) -> Result<(), Rollback> {
    if crate::creatures::pet::disabled_by_mount(ctx, &super::actor(ctx, owner)?, pet) {
        return Ok(());
    }
    if pet_spell::holds_spell(data) {
        let spell = data & 0x00FF_FFFF;
        return pet_spell::cast_by_command(ctx, owner, pet, spell, target, PetCastRequest::Button)
            .or_else(|refusal| refused(ctx, pet, spell, &refusal, false));
    }
    // vmangos `HandlePetAction` drops a command for a dead pet, and commands a charmed Character.
    let commanded = own_pet(ctx, owner, pet)
        .or_else(|| crate::spell::charm::charmed_character(ctx, owner, pet));
    let Some(unit) = commanded.filter(|live| !live.dead) else {
        return Ok(());
    };
    use crate::creatures::pet::CMD_ATTACK;
    use lyracore_protocol::messages::vanilla::{PetFeedback, SMSG_PET_ACTION_FEEDBACK};
    if data == (u32::from(pet_spell::ACT_COMMAND) << 24) | u32::from(CMD_ATTACK)
        && !unit.is_player()
    {
        let feedback = match ctx.db.game_world_entity().guid().find(target) {
            None => Some(PetFeedback::NothingToAttack),
            Some(victim)
                if victim.map_id != unit.map_id || victim.instance_id != unit.instance_id =>
            {
                Some(PetFeedback::NothingToAttack)
            }
            Some(_) if !crate::creatures::pet::may_attack(ctx, owner, pet, target) => {
                Some(PetFeedback::CantAttackTarget)
            }
            Some(_)
                if crate::transport::passenger(ctx, owner).map(|p| p.transport_entry)
                    != crate::transport::passenger(ctx, target).map(|p| p.transport_entry) =>
            {
                Some(PetFeedback::NoPathTo)
            }
            Some(_) => None,
        };
        if let Some(feedback) = feedback {
            super::send_to_character(
                ctx,
                owner,
                ServerOpcodeMessage::SMSG_PET_ACTION_FEEDBACK(SMSG_PET_ACTION_FEEDBACK {
                    feedback,
                }),
                super::EncodeFailure::Panic,
            );
            return Ok(());
        }
    }
    Ok(crate::creatures::apply_pet_command(
        ctx, owner, data, target,
    )?)
}

pub(crate) fn reaction(ctx: &ReducerContext, pet: &crate::WorldEntity, attack: bool) {
    use lyracore_protocol::messages::vanilla::{PetTalkReason, SMSG_PET_ACTION_SOUND};
    let message = if crate::creatures::pet_power::is_character_pet(pet)
        && crate::creatures::live_pet_kind(ctx, pet.guid) == crate::creatures::PetKind::Summoned
        && ctx.random::<u32>() % 101 < 10
    {
        let reason = if attack {
            PetTalkReason::Attack
        } else {
            PetTalkReason::SpecialSpell
        };
        ServerOpcodeMessage::SMSG_PET_ACTION_SOUND(Box::new(SMSG_PET_ACTION_SOUND {
            guid: lyracore_protocol::messages::Guid::new(pet.guid),
            reason,
        }))
    } else {
        ServerOpcodeMessage::SMSG_AI_REACTION(Box::new(codec::build_ai_reaction_hostile(pet.guid)))
    };
    super::send_to_character(ctx, pet.owner_guid, message, super::EncodeFailure::Panic);
}

/// CMSG_PET_CAST_SPELL: an empty target mask aims at the pet, as vmangos `PrepareForSpellSystem`.
pub(super) fn cast_spell(
    ctx: &ReducerContext,
    owner: u64,
    request: &CMSG_PET_CAST_SPELL,
) -> Result<(), Rollback> {
    // vmangos `HandlePetCastSpell` drops the request while the bar is disabled.
    let (pet, spell) = (request.guid.guid(), request.id);
    if crate::creatures::pet::disabled_by_mount(ctx, &super::actor(ctx, owner)?, pet) {
        return Ok(());
    }
    let flags = &request.targets.target_flags;
    let target = if flags.is_empty() {
        pet
    } else {
        flags.get_unit().map_or(0, |unit| unit.unit_target.guid())
    };
    pet_spell::cast_by_command(ctx, owner, pet, spell, target, PetCastRequest::CastSpell)
        .or_else(|refusal| refused(ctx, pet, spell, &refusal, true))
}

/// CMSG_PET_SET_ACTION: one button change, or two that swap. vmangos sends no reply.
pub(super) fn set_action(
    ctx: &ReducerContext,
    owner: u64,
    request: &CMSG_PET_SET_ACTION,
) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    let mut changes = vec![(request.position1, request.data1)];
    if let Some(extra) = &request.extra {
        changes.push((extra.position2, extra.data2));
    }
    if let Some(pet) = own_pet(ctx, owner, request.guid.guid()) {
        pet_spell::edit_bar(ctx, &pet, |_, bar| bar.set_actions(&changes));
    }
    Ok(())
}

/// CMSG_PET_SPELL_AUTOCAST for a spell the pet knows and may autocast. vmangos sends no reply.
pub(super) fn autocast(
    ctx: &ReducerContext,
    owner: u64,
    pet: u64,
    spell: u32,
    on: bool,
) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    if let Some(pet) = own_pet(ctx, owner, pet) {
        pet_spell::edit_bar(ctx, &pet, |ctx, bar| {
            pet_spell::is_autocastable(ctx, spell) && bar.set_autocast(spell, on)
        });
    }
    Ok(())
}

/// CMSG_PET_STOP_ATTACK: the living pet drops its victim and its attack order.
pub(super) fn stop_attack(ctx: &ReducerContext, owner: u64, pet: u64) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    if own_pet(ctx, owner, pet).is_some_and(|live| !live.dead) {
        crate::creatures::pet::cancel_attack_order(ctx, owner);
        crate::combat::break_own_attacks(ctx, pet);
    }
    Ok(())
}

/// CMSG_PET_CANCEL_AURA: only an Aura a Character may cancel; pet_commands.toml has the deviation.
pub(super) fn cancel_aura(
    ctx: &ReducerContext,
    owner: u64,
    pet: u64,
    spell: u32,
) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    if own_pet(ctx, owner, pet).is_none_or(|live| live.dead) {
        return Ok(());
    }
    // An Aura that cannot be cancelled is an expected Refusal, and vmangos sends no reply.
    let _ = crate::spell::do_cancel_aura(ctx, pet, spell);
    Ok(())
}

/// CMSG_REQUEST_PET_INFO: vmangos `HandleRequestPetInfoOpcode` sends the pet's bar again.
pub(super) fn info(
    ctx: &ReducerContext,
    connection: ConnectionId,
    owner: u64,
) -> Result<(), Rollback> {
    super::actor(ctx, owner)?;
    if let Some(pet) = crate::creatures::pet::controlled(ctx, owner) {
        send_bar(ctx, connection, pet_spells(ctx, &pet));
        if let Some(mode) = disabled_mode(ctx, &pet) {
            super::send(ctx, connection, mode, false)?;
        }
        return Ok(());
    }
    if let Some(body) = crate::spell::charm::commanded_character(ctx, owner) {
        if let Some(charm) = crate::spell::charm::held(ctx, body.guid) {
            charm_bar(ctx, &charm, &body);
        }
    }
    Ok(())
}

/// Whether the pet's owner has a World Session that was sent the pet.
fn owner_sees(ctx: &ReducerContext, pet: &crate::WorldEntity) -> bool {
    ctx.db.game_native_player().count() != 0
        && ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter(pet.owner_guid)
            .any(|grant| grant.layer == WORLD_ENTITY && grant.entity_guid == pet.guid)
}

/// Sends the owner its pet's bar again after the bar or the pet's spells changed.
pub(crate) fn bar_changed(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    if !owner_sees(ctx, pet) {
        return;
    }
    let bar = pet_spells(ctx, pet);
    super::send_raw_to_character(ctx, pet.owner_guid, bar.opcode, bar.body);
    if let Some(mode) = disabled_mode(ctx, pet) {
        super::send_to_character(ctx, pet.owner_guid, mode, super::EncodeFailure::Log);
    }
}

fn pet_mode(ctx: &ReducerContext, pet: &crate::WorldEntity, enabled: bool) -> ServerOpcodeMessage {
    use crate::creatures::pet::{pet_command_state, CMD_FOLLOW, CMD_STAY};
    let (command, react, _) = pet_command_state(ctx, pet.owner_guid);
    let command = if command == CMD_STAY {
        CMD_STAY
    } else {
        CMD_FOLLOW
    };
    ServerOpcodeMessage::SMSG_PET_MODE(Box::new(codec::build_pet_mode(
        pet.guid, react, command, enabled,
    )))
}

/// SMSG_PET_MODE for a bar its owner's mount disables; SMSG_PET_SPELLS always shows it enabled.
fn disabled_mode(ctx: &ReducerContext, pet: &crate::WorldEntity) -> Option<ServerOpcodeMessage> {
    (!crate::creatures::pet::bar_enabled(ctx, pet)).then(|| pet_mode(ctx, pet, false))
}

/// vmangos `Pet::SetEnabled`: tells the owner its pet's bar was disabled or enabled again.
pub(crate) fn mode_changed(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    if owner_sees(ctx, pet) {
        let enabled = crate::creatures::pet::bar_enabled(ctx, pet);
        super::send_to_character(
            ctx,
            pet.owner_guid,
            pet_mode(ctx, pet, enabled),
            super::EncodeFailure::Log,
        );
    }
}

fn sheet(ctx: &ReducerContext, pet: &crate::WorldEntity) -> (u16, Vec<u8>) {
    let sheet = crate::creatures::pet_sheet(ctx, pet);
    codec::build_pet_sheet_values(&codec::PetSheetView {
        pet_guid: pet.guid,
        training_points: pet_training::training_points_field(ctx, pet),
        stats: sheet.stats,
        armor: sheet.armor,
        attack_power: sheet.attack_power,
        attack_power_mods: sheet.attack_power_mods,
        attack_power_multiplier: sheet.attack_power_multiplier,
        damage: sheet.damage,
    })
}

/// Sends the owner the pet tab fields no stored row holds: its pet's training points, stats,
/// armor, attack power and swing range.
pub(crate) fn sheet_changed(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    if owner_sees(ctx, pet) {
        let (opcode, body) = sheet(ctx, pet);
        super::send_raw_to_character(ctx, pet.owner_guid, opcode, body);
    }
}

/// vmangos `Pet::GetHappinessState`: a third of the happiness range is one state.
const HAPPINESS_STATE_SIZE: u32 = 333_000;

/// Whether the pet tab's training points or swing range moved with the stored pet row.
fn moves_sheet(old: &HunterPetProtocol, new: &HunterPetProtocol) -> bool {
    old.level != new.level
        || old.loyalty_level != new.loyalty_level
        || old.happiness / HAPPINESS_STATE_SIZE != new.happiness / HAPPINESS_STATE_SIZE
}

/// vmangos `Player::CharmSpellInitialize` lists a charm's spells only for a Warlock's demon.
fn charm_lists_spells(ctx: &ReducerContext, charm: &Charm, unit: &crate::WorldEntity) -> bool {
    const CREATURE_TYPE_DEMON: u8 = 3;
    const CLASS_WARLOCK: u8 = 9;
    !charm.moves_the_unit()
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(charm.charmer_guid)
            .is_some_and(|charmer| charmer.class() == CLASS_WARLOCK)
        && ctx
            .db
            .game_creature_template()
            .entry()
            .find(unit.entry)
            .is_some_and(|template| template.creature_type == CREATURE_TYPE_DEMON)
}

fn send_bar(ctx: &ReducerContext, connection: ConnectionId, bar: Packet) {
    super::send_raw(ctx, connection, bar.opcode, bar.body, false);
}

fn pet_spells(ctx: &ReducerContext, pet: &crate::WorldEntity) -> Packet {
    use crate::creatures::pet::{pet_command_state, CMD_FOLLOW, CMD_STAY};
    let (command, react, _) = pet_command_state(ctx, pet.owner_guid);
    let bar = pet_spell::bar_of(ctx, pet).unwrap_or_default();
    let charm = crate::spell::charm::is_character_charm(pet)
        .then(|| crate::spell::charm::held(ctx, pet.guid))
        .flatten();
    // A charmed creature is no vmangos `Pet`, so it learns no family passives.
    let bar = if charm.is_none() {
        bar.with_passives(crate::creatures::pet_training::family_passives(ctx, pet))
    } else {
        bar
    };
    let lists_spells = charm
        .as_ref()
        .is_none_or(|charm| charm_lists_spells(ctx, charm, pet));
    let (opcode, body) = codec::build_pet_spells(&codec::PetSpellsView {
        pet_guid: pet.guid,
        duration_ms: charm.map_or(0, |charm| charm.time_left_ms(ctx)),
        react,
        // vmangos keeps an attack order out of the command state: the pet still follows or stays.
        command: if command == CMD_STAY {
            CMD_STAY
        } else {
            CMD_FOLLOW
        },
        buttons: bar.buttons,
        spells: if lists_spells { bar.spells } else { Vec::new() },
        cooldowns: pet_spell::cooldowns_left(ctx, pet.guid),
    });
    Packet { opcode, body }
}

/// Sends the bar of the unit a Character just charmed or possessed; a Character offers no spell.
pub(super) fn charm_bar(ctx: &ReducerContext, charm: &Charm, unit: &crate::WorldEntity) {
    use crate::creatures::pet::{CMD_FOLLOW, CMD_STAY, REACT_DEFENSIVE, REACT_PASSIVE};
    let bar = if unit.is_player() {
        let possessed = charm.moves_the_unit();
        let (command, react) = if possessed {
            (CMD_STAY, REACT_PASSIVE)
        } else {
            (CMD_FOLLOW, REACT_DEFENSIVE)
        };
        let (opcode, body) = codec::build_pet_spells(&codec::PetSpellsView {
            pet_guid: unit.guid,
            duration_ms: charm.time_left_ms(ctx),
            react,
            command,
            buttons: pet_spell::character_bar(possessed),
            spells: Vec::new(),
            cooldowns: Vec::new(),
        });
        Packet { opcode, body }
    } else {
        pet_spells(ctx, unit)
    };
    super::send_raw_to_character(ctx, charm.charmer_guid, bar.opcode, bar.body);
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

fn view(row: &HunterPetProtocol) -> codec::HunterPetProtocolView {
    codec::HunterPetProtocolView {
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
    }
}

fn values(row: &HunterPetProtocol, owner: bool) -> (u16, Vec<u8>) {
    if owner {
        codec::build_hunter_pet_values(&view(row))
    } else {
        codec::build_hunter_pet_identity_values(&view(row))
    }
}

/// Every field of a pet the viewer has not seen in this live pet, else only the changed ones.
fn changed_values(
    previous: Option<&HunterPetProtocol>,
    row: &HunterPetProtocol,
    owner: bool,
) -> Option<(u16, Vec<u8>)> {
    match previous.filter(|old| old.pet_id == row.pet_id && old.live_pet_guid == row.live_pet_guid)
    {
        Some(old) => codec::build_hunter_pet_changed_values(&view(old), &view(row), owner),
        None => Some(values(row, owner)),
    }
}

pub(crate) fn speeds_changed(ctx: &ReducerContext, pet: &crate::WorldEntity, old: PetSpeeds) {
    use codec::ObservedSpeed::{Run, Swim, Walk};
    let new = PetSpeeds::current(ctx, pet);
    for (kind, before, after) in [
        (Run, old.run, new.run),
        (Walk, old.walk, new.walk),
        (Swim, old.swim, new.swim),
    ] {
        if before != after {
            let packet = super::bounded(codec::build_spline_speed(pet.guid, kind, after));
            super::visibility::broadcast(ctx, pet.guid, packet.opcode, packet.body, false);
        }
    }
}

/// What a Character's pet or charm sends after its CREATE, to every viewer and to its owner.
pub(super) struct PetReplay {
    guid: u64,
    owner: u64,
    charmed: bool,
    speeds: Option<PetSpeeds>,
    protocol: Option<HunterPetProtocol>,
    identity: Option<(u16, Vec<u8>)>,
}

/// `None` when `entity` is neither a Character's pet nor a unit under charm.
pub(super) fn replay_of(ctx: &ReducerContext, entity: &crate::WorldEntity) -> Option<PetReplay> {
    if entity.is_player() {
        let charm = crate::spell::charm::held(ctx, entity.guid)?;
        return Some(PetReplay {
            guid: entity.guid,
            owner: charm.charmer_guid,
            charmed: true,
            speeds: None,
            protocol: None,
            identity: None,
        });
    }
    if entity.owner_guid == 0 {
        return None;
    }
    if crate::spell::charm::is_character_charm(entity) {
        return Some(PetReplay {
            guid: entity.guid,
            owner: entity.owner_guid,
            charmed: true,
            speeds: None,
            protocol: None,
            identity: None,
        });
    }
    if entity.guid != pet_guid_for(entity.owner_guid) {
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
        charmed: false,
        speeds: ctx
            .db
            .game_live_pet_kind()
            .pet_guid()
            .find(entity.guid)
            .map(|_| PetSpeeds::current(ctx, entity)),
        identity: protocol.as_ref().map(|pet| values(pet, false)),
        protocol,
    })
}

impl PetReplay {
    pub(super) fn set_speeds(&self, create: &mut codec::ObjectCreate) {
        if !self.charmed {
            let speeds = self.speeds.unwrap_or(PetSpeeds::INITIAL);
            create.set_pet_speeds(speeds.run, speeds.walk, speeds.swim);
        }
    }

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
        let (opcode, body) = self.owner_values(ctx);
        super::send_raw(ctx, connection, opcode, body, false);
        let Some(pet) = ctx.db.game_world_entity().guid().find(self.guid) else {
            return Ok(());
        };
        if let Some(charm) = crate::spell::charm::held(ctx, pet.guid).filter(|_| pet.is_player()) {
            charm_bar(ctx, &charm, &pet);
            return Ok(());
        }
        // A charmed creature has no Hunter pet sheet and no mounted-owner mode.
        if crate::spell::charm::is_character_charm(&pet) {
            send_bar(ctx, connection, pet_spells(ctx, &pet));
            return Ok(());
        }
        // During insertion pet_built will send the completed sheet and bar.
        if self.speeds.is_none() {
            return Ok(());
        }
        let (opcode, body) = sheet(ctx, &pet);
        super::send_raw(ctx, connection, opcode, body, false);
        send_bar(ctx, connection, pet_spells(ctx, &pet));
        match disabled_mode(ctx, &pet) {
            Some(mode) => super::send(ctx, connection, mode, false),
            None => Ok(()),
        }
    }
}

impl PetReplay {
    /// The VALUES `send` gives `viewer` about the unit itself; the bar and mode messages are not
    /// fields.
    pub(super) fn unit_values(&self, ctx: &ReducerContext, viewer: u64) -> Vec<(u16, Vec<u8>)> {
        if viewer != self.owner {
            return self.identity.iter().cloned().collect();
        }
        let mut sent: Vec<_> = self.protocol.iter().map(|pet| values(pet, true)).collect();
        if !self.charmed {
            if let Some(pet) = ctx.db.game_world_entity().guid().find(self.guid) {
                sent.push(sheet(ctx, &pet));
            }
        }
        sent
    }

    /// The owner's link to the unit, which `send` sets on the owner.
    pub(super) fn owner_values(&self, ctx: &ReducerContext) -> (u16, Vec<u8>) {
        if self.charmed {
            codec::build_charm_values(self.owner, self.guid)
        } else {
            let bytes = super::logout::held_player_field_bytes(ctx, self.owner);
            let bytes = codec::PlayerFieldBytes {
                flags: bytes.flags | codec::player_field_flags::CONTROLLING_PET,
                ..bytes
            };
            codec::build_owner_summon_values(self.owner, self.guid, &bytes)
        }
    }
}

/// The link `PetReplay::send` gives `owner` to the unit it controls, once that unit is in view.
pub(super) fn owner_link(ctx: &ReducerContext, owner: u64) -> Option<(u16, Vec<u8>)> {
    let unit = crate::creatures::pet::controlled(ctx, owner)?;
    let replay = replay_of(ctx, &unit).filter(|replay| replay.owner == owner)?;
    in_view(ctx, owner, unit.guid).then(|| replay.owner_values(ctx))
}

/// Whether `owner`'s client holds its pet, so vmangos `Unit::SetPet` has set CONTROLLING_PET.
pub(super) fn controlling_pet(ctx: &ReducerContext, owner: u64) -> bool {
    crate::creatures::pet::pet_of(ctx, owner).is_some_and(|pet| in_view(ctx, owner, pet.guid))
}

fn in_view(ctx: &ReducerContext, viewer: u64, guid: u64) -> bool {
    ctx.db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, WORLD_ENTITY, guid))
        .next()
        .is_some()
}

pub(super) fn removed(ctx: &ReducerContext, connection: ConnectionId, viewer: u64, guid: u64) {
    if guid != pet_guid_for(viewer) {
        return;
    }
    let bytes = super::logout::held_player_field_bytes(ctx, viewer);
    let bytes = codec::PlayerFieldBytes {
        flags: bytes.flags & !codec::player_field_flags::CONTROLLING_PET,
        ..bytes
    };
    let (opcode, body) = codec::build_owner_summon_values(viewer, 0, &bytes);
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
        if let Some((opcode, body)) = changed_values(previous, row, true) {
            super::send_raw_to_character(ctx, row.owner_guid, opcode, body);
        }
        if previous.is_some_and(|old| moves_sheet(old, row)) {
            if let Some(pet) = ctx.db.game_world_entity().guid().find(row.live_pet_guid) {
                let (opcode, body) = sheet(ctx, &pet);
                super::send_raw_to_character(ctx, row.owner_guid, opcode, body);
            }
        }
    }
    if let Some((opcode, body)) = changed_values(previous, row, false) {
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
