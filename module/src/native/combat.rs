use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, Guid, SMSG_PARTYKILLLOG},
};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, Rollback};
use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::combat::AttackRefusal;
use crate::{game_melee_attack, game_world_entity, CombatEvent, MeleeAttack};

pub(super) fn attack(ctx: &ReducerContext, guid: u64, target: u64) -> Result<(), Rollback> {
    super::actor(ctx, guid)?;
    let has_victim = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .is_some();
    // vmangos Unit::Attack returns false for the current melee victim, and
    // HandleAttackSwingOpcode then sends nothing.
    crate::combat::start_melee_attack(ctx, guid, target).map_err(|refusal| {
        let target_dead = || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(target)
                .is_some_and(|entity| entity.dead)
        };
        attack_rollback(refusal, guid, target, has_victim, target_dead)
    })?;
    Ok(())
}

/// vmangos HandleAttackSwingOpcode stops the client's attack with SMSG_ATTACKSTOP for a missing,
/// friendly or dead target. SMSG_ATTACKSWING_DEADTARGET and _CANT_ATTACK come only from a swing.
/// `target_dead` reads whether a friendly target is dead, which the stop reports.
fn attack_rollback(
    refusal: AttackRefusal,
    guid: u64,
    target: u64,
    has_victim: bool,
    target_dead: impl FnOnce() -> bool,
) -> Rollback {
    let stop = |victim: u64, dead: bool, reason: &'static str| {
        let mut message = codec::build_attack_stop(guid, victim);
        message.unknown1 = u32::from(dead);
        Rollback::reply(
            ServerOpcodeMessage::SMSG_ATTACKSTOP(Box::new(message)),
            reason,
        )
    };
    match refusal {
        AttackRefusal::DeadTarget => stop(target, true, "target is dead"),
        AttackRefusal::FriendlyTarget => stop(target, target_dead(), "target is friendly"),
        // vmangos HandleAttackSwingOpcode stops the client's attack only when there is no victim.
        AttackRefusal::Evading if has_victim => Rollback::silent("target is evading"),
        AttackRefusal::Evading => stop(target, false, "target is evading"),
        // vmangos finds no unit on the Character's map and stops the attack with no victim.
        AttackRefusal::Refused(ActionRefusal {
            kind: ActionRefusalKind::MissingTarget | ActionRefusalKind::OtherPartition,
            ..
        }) => stop(0, false, "no such target"),
        AttackRefusal::Refused(refusal) => Rollback::silent(refusal),
    }
}

pub(super) fn stop(ctx: &ReducerContext, guid: u64) -> Result<(), Rollback> {
    super::actor(ctx, guid)?;
    if ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .is_some_and(|row| row.ranged_spell_id != 0)
    {
        return Ok(());
    }
    Ok(crate::actor::stop_attack(ctx, guid)?)
}

pub(crate) fn stealth_alert(ctx: &ReducerContext, creature_guid: u64) {
    emit(
        ctx,
        creature_guid,
        ServerOpcodeMessage::SMSG_AI_REACTION(Box::new(codec::build_ai_reaction_alert(
            creature_guid,
        ))),
        false,
    );
}

fn emit(ctx: &ReducerContext, source: u64, message: ServerOpcodeMessage, source_only: bool) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let packet = super::bounded(message);
    if source_only {
        super::send_raw_to_character(ctx, source, packet.opcode, packet.body);
    } else {
        super::visibility::broadcast(ctx, source, packet.opcode, packet.body, false);
    }
}

/// vmangos `Player::SendAttackSwingCancelAttack`: the client stops its melee and ranged attack.
pub(crate) fn cancel_combat(ctx: &ReducerContext, character_guid: u64) {
    emit(
        ctx,
        character_guid,
        ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
        true,
    );
}

pub(crate) fn damage_shield(
    ctx: &ReducerContext,
    bearer: u64,
    attacker: u64,
    damage: u32,
    school: u8,
) {
    use lyracore_protocol::messages::vanilla::SMSG_SPELLDAMAGESHIELD;
    emit(
        ctx,
        bearer,
        ServerOpcodeMessage::SMSG_SPELLDAMAGESHIELD(Box::new(SMSG_SPELLDAMAGESHIELD {
            victim: Guid::new(bearer),
            caster: Guid::new(attacker),
            damage,
            school: school.try_into().unwrap_or_default(),
        })),
        false,
    );
}

pub(crate) fn spell_log_miss(ctx: &ReducerContext, caster: u64, target: u64, spell: u32, miss: u8) {
    super::visibility::broadcast(
        ctx,
        caster,
        codec::SMSG_SPELLLOGMISS_OPCODE,
        codec::build_spell_log_miss(caster, spell, target, miss),
        false,
    );
}

pub(crate) fn spell_or_damage_immune(ctx: &ReducerContext, caster: u64, target: u64, spell: u32) {
    use lyracore_protocol::messages::vanilla::SMSG_SPELLORDAMAGE_IMMUNE;
    emit(
        ctx,
        caster,
        ServerOpcodeMessage::SMSG_SPELLORDAMAGE_IMMUNE(Box::new(SMSG_SPELLORDAMAGE_IMMUNE {
            caster: Guid::new(caster),
            target: Guid::new(target),
            id: spell,
            debug_log_format: false,
        })),
        false,
    );
}

pub(crate) fn combat_event(ctx: &ReducerContext, event: &CombatEvent) {
    if event.ranged_spell_id != 0 {
        let ammo = (event.ammo_display_id != 0).then_some((event.ammo_display_id, 24));
        emit(
            ctx,
            event.attacker_guid,
            ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(codec::build_spell_go_outcome(
                event.attacker_guid,
                event.ranged_spell_id,
                event.target_guid,
                ammo,
                super::spell::swing_miss_info(event.hit_info),
            ))),
            false,
        );
    } else if !event.spell_swing && ctx.db.game_native_player().count() != 0 {
        // A queued strike's swing follows its SMSG_SPELL_GO, so native/spell.rs sends it.
        let packet = codec::build_attacker_state_update(
            event.attacker_guid,
            event.target_guid,
            event.damage,
            event.hit_info,
            event.blocked_amount,
            0,
            (event.school, event.resisted),
        );
        super::visibility::broadcast(ctx, event.attacker_guid, packet.opcode, packet.body, false);
    }
    if event.killing_blow && event.ranged_spell_id == 0 {
        emit(
            ctx,
            event.attacker_guid,
            ServerOpcodeMessage::SMSG_ATTACKSTOP(Box::new(codec::build_attack_stop(
                event.attacker_guid,
                event.target_guid,
            ))),
            false,
        );
    }
    if event.killing_blow && !lyracore_shared::guid::is_unit(event.attacker_guid) {
        emit(
            ctx,
            event.attacker_guid,
            ServerOpcodeMessage::SMSG_PARTYKILLLOG(Box::new(SMSG_PARTYKILLLOG {
                player_with_killing_blow: Guid::new(event.attacker_guid),
                victim: Guid::new(event.target_guid),
            })),
            true,
        );
    }
}

pub(crate) fn engagement_changed(
    ctx: &ReducerContext,
    old: Option<&MeleeAttack>,
    row: Option<&MeleeAttack>,
) {
    let stance = |row: &MeleeAttack| (row.target_guid, row.ranged_spell_id);
    if old.map(stance) != row.map(stance) {
        if let Some(old) = old {
            if old.ranged_spell_id != 0 {
                emit(
                    ctx,
                    old.attacker_guid,
                    ServerOpcodeMessage::SMSG_CANCEL_AUTO_REPEAT,
                    true,
                );
            } else {
                emit(
                    ctx,
                    old.attacker_guid,
                    ServerOpcodeMessage::SMSG_ATTACKSTOP(Box::new(codec::build_attack_stop(
                        old.attacker_guid,
                        old.target_guid,
                    ))),
                    false,
                );
            }
        }
        if let Some(row) = row.filter(|row| row.ranged_spell_id == 0) {
            // A commanded attack has its own owner-only reaction or sound.
            if old.is_none()
                && lyracore_shared::guid::is_unit(row.attacker_guid)
                && !ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(row.attacker_guid)
                    .is_some_and(|unit| {
                        unit.owner_guid != 0
                            && crate::creatures::pet::pet_command_state(ctx, unit.owner_guid).2
                                == row.target_guid
                    })
            {
                emit(
                    ctx,
                    row.attacker_guid,
                    ServerOpcodeMessage::SMSG_AI_REACTION(Box::new(
                        codec::build_ai_reaction_hostile(row.attacker_guid),
                    )),
                    false,
                );
            }
            if sends_attack_start(ctx, row.attacker_guid) {
                emit(
                    ctx,
                    row.attacker_guid,
                    ServerOpcodeMessage::SMSG_ATTACKSTART(Box::new(codec::build_attack_start(
                        row.attacker_guid,
                        row.target_guid,
                    ))),
                    false,
                );
            }
        }
    }
    if let Some(row) = row.filter(|row| old.is_none_or(|old| old.swing_error != row.swing_error)) {
        let message = match row.swing_error {
            crate::combat::SWING_ERROR_NOT_IN_RANGE => {
                ServerOpcodeMessage::SMSG_ATTACKSWING_NOTINRANGE
            }
            crate::combat::SWING_ERROR_BAD_FACING => {
                ServerOpcodeMessage::SMSG_ATTACKSWING_BADFACING
            }
            _ => return,
        };
        emit(ctx, row.attacker_guid, message, true);
    }
}

/// vmangos `Attack(victim, meleeAttack = false)` sends no SMSG_ATTACKSTART.
fn sends_attack_start(ctx: &ReducerContext, attacker_guid: u64) -> bool {
    !lyracore_shared::guid::is_unit(attacker_guid)
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(attacker_guid)
            .is_some_and(|attacker| {
                attacker.has_trait(lyracore_shared::constants::creature_traits::NO_MELEE)
                    && !crate::spell::charm::runs_pet_ai(ctx, &attacker)
            })
}

/// A melee attacker's SMSG_ATTACKSTART, which every viewer but its victim receives after the
/// attacker's CREATE.
pub(super) struct AttackReplay {
    target_guid: u64,
    packet: lyracore_protocol::world::Packet,
}

pub(super) fn replay_of(ctx: &ReducerContext, guid: u64) -> Option<AttackReplay> {
    let row = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .filter(|row| row.ranged_spell_id == 0)
        .filter(|_| sends_attack_start(ctx, guid))?;
    Some(AttackReplay {
        target_guid: row.target_guid,
        packet: super::bounded(ServerOpcodeMessage::SMSG_ATTACKSTART(Box::new(
            codec::build_attack_start(row.attacker_guid, row.target_guid),
        ))),
    })
}

impl AttackReplay {
    pub(super) fn send(&self, ctx: &ReducerContext, connection: ConnectionId, viewer: u64) {
        if self.target_guid != viewer {
            let packet = &self.packet;
            super::send_raw(ctx, connection, packet.opcode, packet.body.clone(), false);
        }
    }
}

pub(crate) fn combo_points_changed(
    ctx: &ReducerContext,
    owner_guid: u64,
    target_guid: u64,
    points: u32,
) {
    if let Some(owner) = super::world_session(ctx, owner_guid) {
        send_combo_points(ctx, owner.connection_id, owner_guid, target_guid, points);
    }
}

pub(super) fn replay_combo_points(ctx: &ReducerContext, connection: ConnectionId, guid: u64) {
    if let Some(held) = crate::combo::held(ctx, guid) {
        send_combo_points(ctx, connection, guid, held.target_guid, held.points);
    }
}

fn send_combo_points(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    target_guid: u64,
    points: u32,
) {
    let points = points.min(crate::combo::MAX_COMBO) as u8;
    let highest_honor_rank = crate::honor::highest_rank(ctx, guid);
    let action_bars = crate::client_state::action_bars(ctx, guid);
    let (opcode, body) = codec::build_combo_points_values(
        guid,
        target_guid,
        points,
        action_bars,
        highest_honor_rank,
    );
    super::send_raw(ctx, connection, opcode, body, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attack_on_a_returning_creature_is_answered_with_an_attack_stop() {
        let Rollback::Refusal { replies, .. } =
            attack_rollback(AttackRefusal::Evading, 1, 2, false, || false)
        else {
            panic!("an evading target is a refusal, not a failure");
        };
        let stop = lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_ATTACKSTOP(
            Box::new(codec::build_attack_stop(1, 2)),
        ))
        .unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(
            (replies[0].opcode, &replies[0].body),
            (stop.opcode, &stop.body)
        );
    }

    #[test]
    fn an_attack_on_a_returning_creature_keeps_the_current_victim_without_a_stop() {
        let Rollback::Refusal { replies, .. } =
            attack_rollback(AttackRefusal::Evading, 1, 2, true, || false)
        else {
            panic!("an evading target is a refusal, not a failure");
        };
        assert!(replies.is_empty());
    }
}
