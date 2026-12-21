use crate::creatures::pet::{commanded, last_pet_guid, AttackRefusal};
use crate::creatures::pet_spell::{self, PetCastRefusal, PetCastRequest};
use crate::creatures::pet_training::{self, UntrainRefusal};
use crate::creatures::{PetSummonRefusal, PET_NAME_INVALID};
use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, BuyResult, PetFeedback, PetTalkReason, PetTameFailureReason,
        CMSG_PET_CAST_SPELL, CMSG_PET_SET_ACTION, SMSG_BUY_FAILED, SMSG_PET_ACTION_FEEDBACK,
        SMSG_PET_ACTION_SOUND, SMSG_PET_TAME_FAILURE,
    },
    world::Packet,
};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, NativeAoi, Rollback};
use crate::spell::charm::Charm;
use crate::{
    aoi::{game_aoi_grant, WORLD_ENTITY},
    creatures::PetRenameRefusal,
    game_class_level_stats, game_spell, game_world_entity,
};
use crate::{
    game_creature_template, game_hunter_pet_protocol, game_live_pet_kind, HunterPetProtocol,
};

fn demon_values(ctx: &ReducerContext, pet: &crate::WorldEntity) -> Option<(u16, Vec<u8>)> {
    let (number, _, timestamp) = pet_spell::demon_identity(ctx, pet)?;
    Some(codec::build_summoned_pet_identity(
        pet.guid, number, timestamp,
    ))
}

pub(crate) fn demon_built(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    if let Some((opcode, body)) = demon_values(ctx, pet) {
        super::visibility::broadcast(ctx, pet.guid, opcode, body, false);
    }
}

/// Hunter pet numbers are the low word of their saved id.
pub(super) fn queried_pet(kind: crate::creatures::PetKind, requested: u32) -> Option<u64> {
    match kind {
        crate::creatures::PetKind::Hunter { pet_id } if pet_id as u32 == requested => Some(pet_id),
        _ => None,
    }
}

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

pub(crate) fn bad_targets(ctx: &ReducerContext, owner: u64, spell: u32) {
    super::send_raw_to_character(
        ctx,
        owner,
        codec::SMSG_PET_CAST_FAILED_OPCODE,
        codec::build_pet_cast_failed(spell, codec::cast_failure::BAD_TARGETS),
    );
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
    let actor = super::actor(ctx, owner)?;
    if crate::creatures::pet::disabled_by_mount(ctx, &actor, pet) {
        return Ok(());
    }
    if pet_spell::holds_spell(data) {
        let spell = data & 0x00FF_FFFF;
        return pet_spell::cast_by_command(ctx, &actor, pet, spell, target, PetCastRequest::Button)
            .or_else(|refusal| refused(ctx, pet, spell, &refusal, false));
    }
    // vmangos `HandlePetAction` drops a command for a dead pet, and commands a charmed Character.
    let controlled = commanded(ctx, &actor, pet)
        .or_else(|| crate::spell::charm::charmed_character(ctx, owner, pet));
    if let Some(unit) = controlled {
        crate::creatures::pet::command(ctx, &actor, unit, data, target);
    }
    Ok(())
}

fn attack_feedback(reason: AttackRefusal) -> ServerOpcodeMessage {
    let feedback = match reason {
        AttackRefusal::Missing => PetFeedback::NothingToAttack,
        AttackRefusal::Invalid => PetFeedback::CantAttackTarget,
        AttackRefusal::NoPath => PetFeedback::NoPathTo,
    };
    ServerOpcodeMessage::SMSG_PET_ACTION_FEEDBACK(SMSG_PET_ACTION_FEEDBACK { feedback })
}

pub(crate) fn attack_failed(ctx: &ReducerContext, owner: u64, reason: AttackRefusal) {
    super::send_to_character(
        ctx,
        owner,
        attack_feedback(reason),
        super::EncodeFailure::Panic,
    );
}

fn pet_reaction(pet: u64, summon_roll: Option<u32>, reason: PetTalkReason) -> ServerOpcodeMessage {
    // Attack orders and direct casts roll urand(0, 100) only for a summoned pet.
    if summon_roll.is_some_and(|draw| draw % 101 < 10) {
        ServerOpcodeMessage::SMSG_PET_ACTION_SOUND(Box::new(SMSG_PET_ACTION_SOUND {
            guid: lyracore_protocol::messages::Guid::new(pet),
            reason,
        }))
    } else {
        ServerOpcodeMessage::SMSG_AI_REACTION(Box::new(codec::build_ai_reaction_hostile(pet)))
    }
}

/// ScriptCommand_Morph and Unit::Mount refresh walk before run.
pub(crate) fn display_speed_changed(ctx: &ReducerContext, guid: u64, walk: f32, run: f32) {
    for message in [
        codec::build_spline_walk_speed(guid, walk),
        codec::build_spline_speed(guid, codec::ObservedSpeed::Run, run),
    ] {
        let packet = super::bounded(message);
        super::visibility::broadcast(ctx, guid, packet.opcode, packet.body, false);
    }
}

/// The initial hunter pet CREATE carries the pet rate. Follow then inherits the owner's run speed.
pub(crate) fn start_following(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    use lyracore_shared::constants::speeds::RUN;
    let speed = crate::modifiers::effective_move_speed(ctx, pet.owner_guid, RUN);
    if speed != crate::creatures::pet::attack_run_speed(ctx, pet.guid) {
        let packet = super::bounded(codec::build_spline_speed(
            pet.guid,
            codec::ObservedSpeed::Run,
            speed,
        ));
        super::visibility::broadcast(ctx, pet.guid, packet.opcode, packet.body, false);
    }
}

/// vmangos FollowMovementGenerator::_updateSpeed order: run, walk, then swim.
pub(crate) fn speed_changed(ctx: &ReducerContext, pet: u64, run: f32, walk: f32, swim: f32) {
    use codec::ObservedSpeed::{Run, Swim};
    for message in [
        codec::build_spline_speed(pet, Run, run),
        codec::build_spline_walk_speed(pet, walk),
        codec::build_spline_speed(pet, Swim, swim),
    ] {
        let packet = super::bounded(message);
        super::visibility::broadcast(ctx, pet, packet.opcode, packet.body, false);
    }
}

pub(crate) fn attack_started(ctx: &ReducerContext, owner: u64, pet: u64, summoned: bool) {
    action_started(ctx, owner, pet, summoned, PetTalkReason::Attack);
}

/// PetAI.cpp:320–327 sends to the player target, then the player owner.
/// Both sends apply when the owner is also the target. Never grant visibility here.
pub(crate) fn turned_for_autocast(
    ctx: &ReducerContext,
    pet: &crate::WorldEntity,
    target: &crate::WorldEntity,
) {
    let recipients = [target.guid, pet.owner_guid]
        .into_iter()
        .filter_map(|viewer| {
            let session = super::world_session(ctx, viewer)?;
            ctx.db
                .game_aoi_grant()
                .by_viewer()
                .filter((viewer, WORLD_ENTITY, pet.guid))
                .next()?;
            Some((viewer, session.connection_id))
        });
    if let Err(error) = super::visibility::send_turn_creates(ctx, pet, recipients) {
        spacetimedb::log::error!("pet {} turn CREATE: {error}", pet.guid);
    }
}

pub(crate) fn spell_started(ctx: &ReducerContext, owner: u64, pet: u64, summoned: bool) {
    action_started(ctx, owner, pet, summoned, PetTalkReason::SpecialSpell);
}

fn action_started(
    ctx: &ReducerContext,
    owner: u64,
    pet: u64,
    summoned: bool,
    reason: PetTalkReason,
) {
    let reaction = pet_reaction(pet, summoned.then(|| ctx.random::<u32>()), reason);
    super::send_to_character(ctx, owner, reaction, super::EncodeFailure::Panic);
}

/// CMSG_PET_CAST_SPELL: an empty target mask aims at the pet, as vmangos `PrepareForSpellSystem`.
pub(super) fn cast_spell(
    ctx: &ReducerContext,
    owner: u64,
    request: &CMSG_PET_CAST_SPELL,
) -> Result<(), Rollback> {
    // HandlePetCastSpellOpcode checks even a disabled pet. Only bar buttons are blocked.
    let actor = super::actor(ctx, owner)?;
    let (pet, spell) = (request.guid.guid(), request.id);
    let flags = &request.targets.target_flags;
    let target = if flags.is_empty() {
        pet
    } else {
        flags.get_unit().map_or(0, |unit| unit.unit_target.guid())
    };
    pet_spell::cast_by_command(ctx, &actor, pet, spell, target, PetCastRequest::CastSpell)
        .or_else(|refusal| refused(ctx, pet, spell, &refusal, true))
}

/// CMSG_PET_SET_ACTION: one button change, or two that swap. vmangos sends no reply.
pub(super) fn set_action(
    ctx: &ReducerContext,
    owner: u64,
    request: &CMSG_PET_SET_ACTION,
) -> Result<(), Rollback> {
    let actor = super::actor(ctx, owner)?;
    if crate::creatures::pet::disabled_by_mount(ctx, &actor, request.guid.guid()) {
        return Ok(());
    }
    let mut changes = vec![(request.position1, request.data1)];
    if let Some(extra) = &request.extra {
        changes.push((extra.position2, extra.data2));
    }
    if let Some(pet) = commanded(ctx, &actor, request.guid.guid()) {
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
    let actor = super::actor(ctx, owner)?;
    if let Some(pet) = commanded(ctx, &actor, pet) {
        pet_spell::edit_bar(ctx, &pet, |ctx, bar| {
            pet_spell::is_autocastable(ctx, spell) && bar.set_autocast(spell, on)
        });
    }
    Ok(())
}

/// CMSG_PET_STOP_ATTACK: the living pet drops its victim and its attack order.
pub(super) fn stop_attack(ctx: &ReducerContext, owner: u64, pet: u64) -> Result<(), Rollback> {
    let actor = super::actor(ctx, owner)?;
    if commanded(ctx, &actor, pet)
        .or_else(|| crate::spell::charm::charmed_character(ctx, owner, pet))
        .is_some_and(|live| {
            !live.dead && live.map_id == actor.map_id && live.instance_id == actor.instance_id
        })
    {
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
    let actor = super::actor(ctx, owner)?;
    // HandlePetCancelAuraOpcode checks the spell before looking up the pet.
    if ctx.db.game_spell().spell_id().find(spell).is_none() {
        return Ok(());
    }
    // Orders require a live pet. Cancellation also addresses the current corpse.
    let Some(unit) = commanded(ctx, &actor, pet).or_else(|| {
        if pet != last_pet_guid(ctx, owner) {
            return None;
        }
        ctx.db.game_world_entity().guid().find(pet).filter(|body| {
            body.dead
                && body.owner_guid == owner
                && crate::helpers::in_same_partition(body, actor.map_id, actor.instance_id)
        })
    }) else {
        return Ok(());
    };
    if unit.dead {
        super::send_to_character(
            ctx,
            owner,
            ServerOpcodeMessage::SMSG_PET_ACTION_FEEDBACK(SMSG_PET_ACTION_FEEDBACK {
                feedback: PetFeedback::PetDead,
            }),
            super::EncodeFailure::Panic,
        );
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
}

fn pet_mode(ctx: &ReducerContext, pet: &crate::WorldEntity, enabled: bool) -> ServerOpcodeMessage {
    let (command, react, _) = crate::creatures::pet::orders(ctx, pet.owner_guid);
    ServerOpcodeMessage::SMSG_PET_MODE(Box::new(codec::build_pet_mode(
        pet.guid, react, command, enabled,
    )))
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
    codec::build_pet_sheet_values(&sheet_view(ctx, pet))
}

pub(super) fn sheet_view(ctx: &ReducerContext, pet: &crate::WorldEntity) -> codec::PetSheetView {
    let sheet = crate::creatures::pet_sheet(ctx, pet);
    codec::PetSheetView {
        pet_guid: pet.guid,
        training_points: pet_training::training_points_field(ctx, pet),
        stats: sheet.stats,
        armor: sheet.armor,
        attack_power: sheet.attack_power,
        attack_power_mods: sheet.attack_power_mods,
        attack_power_multiplier: sheet.attack_power_multiplier,
        damage: sheet.damage,
    }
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
    let (command, react, _) = crate::creatures::pet::orders(ctx, pet.owner_guid);
    let bar = pet_spell::bar_of(ctx, pet).unwrap_or_default();
    let charm = crate::spell::charm::is_character_charm(pet)
        .then(|| crate::spell::charm::held(ctx, pet.guid))
        .flatten();
    // A charmed creature is no vmangos `Pet`, so it learns no family passives.
    let bar = if charm.is_none() {
        crate::creatures::pet_training::visible_bar(ctx, pet, bar)
    } else {
        bar
    };
    let lists_spells = charm
        .as_ref()
        .is_none_or(|charm| charm_lists_spells(ctx, charm, pet));
    let (opcode, body) = codec::build_pet_spells_with_mode(
        &codec::PetSpellsView {
            pet_guid: pet.guid,
            duration_ms: charm.map_or(0, |charm| charm.time_left_ms(ctx)),
            react,
            // vmangos keeps an attack order out of the command state: the pet still follows or stays.
            command,
            buttons: bar.buttons,
            spells: if lists_spells { bar.spells } else { Vec::new() },
            cooldowns: pet_spell::cooldowns_left(ctx, pet.guid),
        },
        crate::creatures::pet::bar_enabled(ctx, pet),
    );
    Packet { opcode, body }
}

/// Pet::_LoadSpellCooldowns sends the owner a single packet after the pet's CREATE.
pub(crate) fn restored_cooldowns(ctx: &ReducerContext, pet: &crate::WorldEntity) {
    use lyracore_protocol::messages::vanilla::{SpellCooldownStatus, SMSG_SPELL_COOLDOWN};
    use lyracore_protocol::messages::Guid;

    if !owner_sees(ctx, pet) {
        return;
    }
    let cooldowns: Vec<_> = pet_spell::cooldowns_left(ctx, pet.guid)
        .into_iter()
        .filter(|cd| cd.spell_ms > 0)
        .map(|cd| SpellCooldownStatus {
            id: cd.spell,
            cooldown_time: std::time::Duration::from_millis(u64::from(cd.spell_ms)),
        })
        .collect();
    if !cooldowns.is_empty() {
        super::send_to_character(
            ctx,
            pet.owner_guid,
            ServerOpcodeMessage::SMSG_SPELL_COOLDOWN(Box::new(SMSG_SPELL_COOLDOWN {
                guid: Guid::new(pet.guid),
                cooldowns,
            })),
            super::EncodeFailure::Panic,
        );
    }
}

// Spell.cpp CooldownCheat::AppendBodyTo writes the full, unpacked GUID.
pub(crate) fn clear_all_cooldowns(ctx: &ReducerContext, owner: u64, pet: u64) {
    const SMSG_COOLDOWN_CHEAT: u16 = 0x01E1;
    super::send_raw_to_character(ctx, owner, SMSG_COOLDOWN_CHEAT, pet.to_le_bytes().to_vec());
}

/// Creature::AddCooldown sends the charmer a cooldown naming the creature.
pub(crate) fn charm_cooldown(ctx: &ReducerContext, charmer: u64, unit: u64, spell: u32, ms: u32) {
    super::send_to_character(
        ctx,
        charmer,
        ServerOpcodeMessage::SMSG_SPELL_COOLDOWN(Box::new(codec::build_spell_cooldown(
            unit, spell, ms,
        ))),
        super::EncodeFailure::Log,
    );
}

// UpdateFields_1_12_1.cpp marks only these parts of a Character's sheet
// UF_FLAG_OWNER_ONLY. In particular, crit and the stat bonus fields are private.
const UNIT_MINOFFHANDDAMAGE: u16 = 0x88;
const UNIT_MAXOFFHANDDAMAGE: u16 = 0x89;
const UNIT_BASE_MANA: u16 = 0xa2;
const UNIT_BASE_HEALTH: u16 = 0xa3;

fn owner_fields(
    sheet: &codec::update_mask::UpdateMaskValues,
) -> codec::update_mask::UpdateMaskValues {
    use codec::update_mask::{idx::*, UpdateMaskValues};
    let mut fields = UpdateMaskValues::new();
    for (index, value) in sheet.iter() {
        if value != 0
            && ((UNIT_MINDAMAGE..=UNIT_MAXOFFHANDDAMAGE).contains(&index)
                || (UNIT_STAT0..=UNIT_BASE_HEALTH).contains(&index)
                || (UNIT_ATTACK_POWER..=UNIT_POWER_COST_MULTIPLIER + 6).contains(&index))
        {
            fields.set_u32(index, value);
        }
    }
    fields
}

pub(super) fn character_owner_values(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
) -> Option<(u16, Vec<u8>)> {
    use codec::update_mask::idx::{UNIT_POWER_COST_MODIFIER, UNIT_POWER_COST_MULTIPLIER};
    let auras: Vec<_> = crate::spell::auras_on(ctx, unit.guid).collect();
    let mut sheet =
        codec::resistance_fields(&crate::modifiers::resistance_values(ctx, unit, &auras));
    codec::set_sheet_stats(&mut sheet, &super::view::sheet_stats(unit));
    if let Some(weapon) = crate::combat::equipped_offhand_weapon_damage(ctx, unit.guid) {
        let [min, max] = crate::combat::swing::offhand_damage(ctx, unit, weapon);
        sheet
            .set_f32(UNIT_MINOFFHANDDAMAGE, min)
            .set_f32(UNIT_MAXOFFHANDDAMAGE, max);
    }
    if let Some(base) = ctx
        .db
        .game_class_level_stats()
        .class_level()
        .find(crate::stats::class_level_key(unit.class(), unit.level))
    {
        sheet
            .set_u32(UNIT_BASE_MANA, base.base_mana)
            .set_u32(UNIT_BASE_HEALTH, base.base_health);
    }
    let costs = crate::spell::power_cost_fields(ctx, unit.guid);
    for (school, offset) in (0..7).zip(0u16..) {
        sheet
            .set_u32(
                UNIT_POWER_COST_MODIFIER + offset,
                costs.modifier[school] as u32,
            )
            .set_f32(
                UNIT_POWER_COST_MULTIPLIER + offset,
                costs.multiplier[school],
            );
    }
    let fields = owner_fields(&sheet);
    (!fields.is_empty()).then(|| codec::build_values_update_raw(unit.guid, &fields))
}

/// Sends the bar of the unit a Character just charmed or possessed; a Character offers no spell.
pub(super) fn charm_bar(ctx: &ReducerContext, charm: &Charm, unit: &crate::WorldEntity) {
    let bar = if unit.is_player() {
        let possessed = charm.moves_the_unit();
        let (command, react, _) = crate::creatures::pet::orders(ctx, charm.charmer_guid);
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

/// What a Character's pet or charm sends after its CREATE, to every viewer and to its owner.
pub(super) struct PetReplay {
    guid: u64,
    owner: u64,
    charmed: bool,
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
            protocol: None,
            identity: None,
        });
    }
    if entity.owner_guid == 0 {
        return None;
    }
    // Totems are PLAYER_CONTROLLED too, but never have a CharmInfo bar.
    if crate::spell::charm::is_character_charm(entity) {
        crate::spell::charm::held(ctx, entity.guid)?;
        return Some(PetReplay {
            guid: entity.guid,
            owner: entity.owner_guid,
            charmed: true,
            protocol: None,
            identity: None,
        });
    }
    if entity.guid != last_pet_guid(ctx, entity.owner_guid) {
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
        identity: protocol
            .as_ref()
            .map(|pet| values(pet, false))
            .or_else(|| demon_values(ctx, entity)),
        protocol,
    })
}

impl PetReplay {
    pub(super) fn apply_initial_fields(
        &self,
        ctx: &ReducerContext,
        create: &mut codec::ObjectCreate,
    ) {
        use crate::game_hunter_pet;
        if let Some(protocol) = &self.protocol {
            let health = ctx
                .db
                .game_live_pet_kind()
                .pet_guid()
                .find(self.guid)
                .map_or(0, |row| row.create_health);
            let spell = ctx
                .db
                .game_hunter_pet()
                .pet_id()
                .find(protocol.pet_id)
                .map_or(0, |row| row.tame_spell);
            codec::apply_hunter_pet_fields(create, &view(protocol), health, spell);
        }
    }

    pub(super) fn send(
        &self,
        ctx: &ReducerContext,
        connection: ConnectionId,
        viewer: u64,
        initial_sheet: bool,
    ) {
        if viewer != self.owner || self.protocol.is_none() {
            if let Some((opcode, body)) = &self.identity {
                super::send_raw(ctx, connection, *opcode, body.clone(), false);
            }
        }
        if viewer != self.owner {
            return;
        }
        if let Some(pet) = self.protocol.as_ref().filter(|_| !initial_sheet) {
            let (opcode, body) = values(pet, true);
            super::send_raw(ctx, connection, opcode, body, false);
        }
        let (opcode, body) = self.owner_values(ctx);
        super::send_raw(ctx, connection, opcode, body, false);
        let Some(pet) = ctx.db.game_world_entity().guid().find(self.guid) else {
            return;
        };
        if let Some(charm) = crate::spell::charm::held(ctx, pet.guid).filter(|_| pet.is_player()) {
            charm_bar(ctx, &charm, &pet);
            return;
        }
        // A charmed creature has no Hunter pet sheet and no mounted-owner mode.
        if crate::spell::charm::is_character_charm(&pet) {
            send_bar(ctx, connection, pet_spells(ctx, &pet));
            return;
        }
        // The initial CREATE carries the sheet. pet_built sends the finished bar after
        // checking the saved spells. Replays of existing pets still send both here.
        if initial_sheet
            || ctx
                .db
                .game_live_pet_kind()
                .pet_guid()
                .find(self.guid)
                .is_none()
        {
            return;
        }
        let (opcode, body) = sheet(ctx, &pet);
        super::send_raw(ctx, connection, opcode, body, false);
        send_bar(ctx, connection, pet_spells(ctx, &pet));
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
        if self.protocol.is_none() {
            sent.extend(self.identity.iter().cloned());
        }
        if !self.charmed {
            if let Some(pet) = ctx.db.game_world_entity().guid().find(self.guid) {
                sent.push(sheet(ctx, &pet));
            }
        }
        sent
    }

    /// The owner's link to the unit, which `send` sets on the owner. A pet's link also carries
    /// the owner's PLAYER_FIELD_BYTES with the controlling-pet bit, as vmangos `Unit::SetPet`.
    pub(super) fn owner_values(&self, ctx: &ReducerContext) -> (u16, Vec<u8>) {
        if self.charmed {
            codec::build_charm_values(self.owner, self.guid)
        } else if self.guid == last_pet_guid(ctx, self.owner) {
            let bytes = super::logout::held_player_field_bytes(ctx, self.owner);
            codec::build_owner_pet_values(self.owner, self.guid, bytes)
        } else {
            codec::build_owner_summon_values(self.owner, self.guid)
        }
    }
}

/// The link `PetReplay::send` gives `owner` to the unit it controls, once that unit is in view.
pub(super) fn owner_link(ctx: &ReducerContext, owner: u64) -> Option<(u16, Vec<u8>)> {
    let unit = crate::creatures::pet::controlled(ctx, owner)?;
    let replay = replay_of(ctx, &unit).filter(|replay| replay.owner == owner)?;
    ctx.db
        .game_aoi_grant()
        .by_viewer()
        .filter(owner)
        .any(|grant| grant.layer == WORLD_ENTITY && grant.entity_guid == unit.guid)
        .then(|| replay.owner_values(ctx))
}

pub(super) fn removed(ctx: &ReducerContext, connection: ConnectionId, viewer: u64, guid: u64) {
    if guid != last_pet_guid(ctx, viewer) {
        return;
    }
    let bytes = codec::PlayerFieldBytes {
        controlling_pet: false,
        ..super::logout::held_player_field_bytes(ctx, viewer)
    };
    let (opcode, body) = codec::build_owner_pet_values(viewer, 0, bytes);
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
    // The World Entity sends the rename flag separately from the name timestamp.
    if let Some(old) = previous.filter(|old| {
        old.live_pet_guid == row.live_pet_guid
            && old.pet_id == row.pet_id
            && old.owner_guid == row.owner_guid
            && old.creature_entry == row.creature_entry
            && old.level == row.level
            && old.pet_xp == row.pet_xp
            && old.next_level_xp == row.next_level_xp
            && old.happiness == row.happiness
            && old.loyalty_level == row.loyalty_level
    }) {
        if old.name_timestamp != row.name_timestamp {
            let (opcode, body) =
                codec::build_pet_name_timestamp(row.live_pet_guid, row.name_timestamp);
            super::visibility::broadcast_aoi(
                ctx,
                NativeAoi {
                    layer: WORLD_ENTITY,
                    entity_guid: row.live_pet_guid,
                    exclude_connection: None,
                },
                opcode,
                body,
            );
        }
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

pub(crate) fn broken(ctx: &ReducerContext, owner: u64) {
    super::send_to_character(
        ctx,
        owner,
        ServerOpcodeMessage::SMSG_PET_BROKEN,
        super::EncodeFailure::Log,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pet_queries_require_the_number_published_to_the_client() {
        use crate::creatures::PetKind::{Hunter, Summoned};
        let pet_id = 0x1_0000_002a;
        assert_eq!(queried_pet(Hunter { pet_id }, 42), Some(pet_id));
        assert_eq!(queried_pet(Hunter { pet_id }, 43), None);
        assert_eq!(queried_pet(Summoned, 42), None);
        assert_eq!(queried_pet(Summoned, 0), None);
    }

    #[test]
    fn charm_owner_values_exclude_private_public_and_empty_fields() {
        use codec::update_mask::{idx::*, UpdateMaskValues};
        let mut sheet = UpdateMaskValues::new();
        sheet
            .set_u32(UNIT_STAT0, 31)
            .set_u32(UNIT_ATTACK_POWER, 67)
            .set_u32(UNIT_MAXDAMAGE, 0)
            .set_u32(PLAYER_FIELD_POSSTAT0, 4)
            .set_u32(UNIT_RANGEDATTACKTIME, 1500)
            .set_f32(PLAYER_CRIT_PERCENTAGE, 8.0);
        assert_eq!(
            owner_fields(&sheet).iter().collect::<Vec<_>>(),
            [(UNIT_STAT0, 31), (UNIT_ATTACK_POWER, 67)]
        );
    }

    #[test]
    fn attack_feedback_distinguishes_a_missing_invalid_and_unreachable_target() {
        for (reason, code) in [
            (AttackRefusal::Missing, 2),
            (AttackRefusal::Invalid, 3),
            (AttackRefusal::NoPath, 4),
        ] {
            let packet = super::super::bounded(attack_feedback(reason));
            assert_eq!((packet.opcode, packet.body), (0x02C6, vec![code]));
        }
    }

    #[test]
    fn only_a_summoned_pet_plays_attack_or_spell_talk_on_ten_draws_of_101() {
        let pet = 0xf130_0000_0000_0031_u64;
        for draw in std::iter::once(None).chain((0..101).map(Some)) {
            for (reason, sound) in [
                (PetTalkReason::Attack, 1_u32),
                (PetTalkReason::SpecialSpell, 0),
            ] {
                let packet = super::super::bounded(pet_reaction(pet, draw, reason));
                let (opcode, code) = if matches!(draw, Some(0..=9)) {
                    (0x0324, sound)
                } else {
                    (0x013C, 2_u32)
                };
                let mut body = pet.to_le_bytes().to_vec();
                body.extend_from_slice(&code.to_le_bytes());
                assert_eq!((packet.opcode, packet.body), (opcode, body));
            }
        }
    }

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
