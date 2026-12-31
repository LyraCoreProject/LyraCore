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
    // ObjectGuid::IsUnit includes nonempty player GUIDs as well as creatures and pets.
    if target == 0
        || (lyracore_shared::guid::high(target) != 0 && !lyracore_shared::guid::is_unit(target))
    {
        return Ok(());
    }
    // vmangos Unit::Attack returns false for the current melee victim, and
    // HandleAttackSwingOpcode then sends nothing.
    crate::combat::start_melee_attack(ctx, guid, target)
        .map_err(|refusal| attack_rollback(refusal, guid, target))?;
    Ok(())
}

/// vmangos HandleAttackSwingOpcode stops the client's attack with SMSG_ATTACKSTOP for a missing,
/// friendly, unselectable or dead target. The swing errors come only from a swing.
fn attack_rollback(refusal: AttackRefusal, guid: u64, target: u64) -> Rollback {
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
        AttackRefusal::FriendlyTarget => stop(target, false, "target is friendly"),
        AttackRefusal::UnselectableTarget => stop(target, false, "target is not selectable"),
        // HandleAttackSwingOpcode ignores Unit::Attack's return value.
        AttackRefusal::Evading => Rollback::silent("target is evading"),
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

fn victim_error(dead: bool) -> ServerOpcodeMessage {
    if dead {
        ServerOpcodeMessage::SMSG_ATTACKSWING_DEADTARGET
    } else {
        ServerOpcodeMessage::SMSG_ATTACKSWING_CANT_ATTACK
    }
}

pub(crate) fn invalid_melee_victim(ctx: &ReducerContext, attacker: u64, dead: bool) {
    emit(ctx, attacker, victim_error(dead), true);
}

fn feign_resist_replies() -> [ServerOpcodeMessage; 2] {
    [
        ServerOpcodeMessage::SMSG_FEIGN_DEATH_RESISTED,
        ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
    ]
}

pub(crate) fn feign_resisted(ctx: &ReducerContext, character_guid: u64) {
    for reply in feign_resist_replies() {
        emit(ctx, character_guid, reply, true);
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

fn proc_resist_packet(caster: u64, target: u64, spell: u32) -> ServerOpcodeMessage {
    use lyracore_protocol::messages::vanilla::SMSG_PROCRESIST;
    ServerOpcodeMessage::SMSG_PROCRESIST(Box::new(SMSG_PROCRESIST {
        caster: Guid::new(caster),
        target: Guid::new(target),
        id: spell,
        log_format: Default::default(),
    }))
}

pub(crate) fn proc_resist(ctx: &ReducerContext, caster: u64, target: u64, spell: u32) {
    emit(
        ctx,
        caster,
        proc_resist_packet(caster, target, spell),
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

fn wound_emote(
    target: u64,
    outcome: u8,
    damage: u32,
    suppressed: impl FnOnce() -> bool,
) -> Option<ServerOpcodeMessage> {
    if outcome != crate::combat::AttackOutcome::Crit.wire() || damage == 0 || suppressed() {
        return None;
    }
    codec::build_emote_anim(target, 34)
        .map(|emote| ServerOpcodeMessage::SMSG_EMOTE(Box::new(emote)))
}

#[test]
fn critical_wound_animates_the_victim_unless_suppressed() {
    let packet = super::bounded(wound_emote(5, 1, 2, || false).unwrap());
    assert_eq!(packet.opcode, 259);
    assert_eq!(
        packet.body,
        [34u32.to_le_bytes().as_slice(), &5u64.to_le_bytes()].concat()
    );
    assert!(wound_emote(5, 1, 2, || true).is_none());
    assert!(wound_emote(5, 1, 0, || false).is_none());
    assert!(wound_emote(5, 0, 2, || false).is_none());
}

pub(crate) fn combat_event(ctx: &ReducerContext, event: &CombatEvent, swing: codec::WhiteSwing) {
    if event.ranged_spell_id != 0 {
        // A repeat shot may already have consumed the last projectile.
        let ammo = (event.ammo_display_id != 0)
            .then_some((event.ammo_display_id, 24))
            .or_else(|| {
                super::spell::cast_projectile(ctx, event.attacker_guid, event.ranged_spell_id)
            });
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
            codec::WhiteSwing {
                school: event.school,
                resisted: event.resisted,
                ..swing
            },
        );
        super::visibility::broadcast(ctx, event.attacker_guid, packet.opcode, packet.body, false);
        // Unit::DealMeleeDamage sends the critical wound after the attacker state.
        let total = event
            .damage
            .saturating_add(swing.absorbed)
            .saturating_add(event.resisted)
            .saturating_add(event.blocked_amount);
        if let Some(message) = wound_emote(event.target_guid, event.hit_info, total, || {
            use crate::game_creature_template;
            lyracore_shared::guid::is_unit(event.target_guid)
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(event.target_guid)
                    .and_then(|unit| ctx.db.game_creature_template().entry().find(unit.entry))
                    .is_some_and(|template| template.type_flags & 8 != 0)
        }) {
            emit(ctx, event.target_guid, message, false);
        }
    }
}

// Unit::Kill sends this to the tap holder even when solo. Group broadcast
// excludes that player and follows the tap's subgroup without an XP range gate.
pub(crate) fn party_kill(ctx: &ReducerContext, tap: u64, victim: u64, group: Option<u64>) {
    if tap == victim || tap == 0 {
        return;
    }
    let send = |guid| {
        if !kill_log(ctx, guid, tap, victim) {
            super::pvp::remote_kill::send_log(ctx, guid, tap, victim);
        }
    };
    if let Some(id) = group {
        let members = crate::group::members_of(ctx, id);
        let subgroup = members
            .iter()
            .find(|m| m.character_guid == tap)
            .map(|m| crate::group::raid_slot_of(m).subgroup());
        for member in &members {
            if member.character_guid != tap
                && subgroup.is_none_or(|slot| crate::group::raid_slot_of(member).subgroup() == slot)
            {
                send(member.character_guid);
            }
        }
    }
    send(tap);
}

pub(in crate::native) fn kill_log(ctx: &ReducerContext, guid: u64, tap: u64, victim: u64) -> bool {
    let packet = super::bounded(ServerOpcodeMessage::SMSG_PARTYKILLLOG(Box::new(
        SMSG_PARTYKILLLOG {
            player_with_killing_blow: Guid::new(tap),
            victim: Guid::new(victim),
        },
    )));
    super::send_raw_to_character(ctx, guid, packet.opcode, packet.body)
}

// Keep the selected unit independent of the victim displayed during melee.
pub(super) fn player_target(selection: u64, attack: Option<&MeleeAttack>) -> u64 {
    attack
        .filter(|attack| attack.ranged_spell_id == 0)
        .map_or(selection, |attack| attack.target_guid)
}

pub(crate) fn attack_stopped(ctx: &ReducerContext, attacker: u64, victim: u64) {
    let mut stop = codec::build_attack_stop(attacker, victim);
    // Unit::SendMeleeAttackStop reports the attacker's health, unlike a swing refusal.
    stop.unknown1 = u32::from(
        ctx.db
            .game_world_entity()
            .guid()
            .find(attacker)
            .is_some_and(|unit| unit.health == 0),
    );
    emit(
        ctx,
        attacker,
        ServerOpcodeMessage::SMSG_ATTACKSTOP(Box::new(stop)),
        false,
    );
}

pub(crate) fn engagement_changed(
    ctx: &ReducerContext,
    old: Option<&MeleeAttack>,
    row: Option<&MeleeAttack>,
) {
    let stance = |row: &MeleeAttack| (row.target_guid, row.ranged_spell_id);
    if old.map(stance) != row.map(stance) {
        for attack in old.into_iter().chain(row) {
            if lyracore_shared::guid::is_unit(attack.attacker_guid)
                && attack.target_guid != 0
                && lyracore_shared::guid::high(attack.target_guid) == 0
            {
                super::motion_permit::refresh_character(ctx, attack.target_guid);
            }
        }
        if let Some(attacker) = row
            .or(old)
            .filter(|attack| !lyracore_shared::guid::is_unit(attack.attacker_guid))
            .and_then(|attack| ctx.db.game_world_entity().guid().find(attack.attacker_guid))
        {
            let target = if crate::spell::holds_stun_aura(ctx, attacker.guid)
                && attacker.unit_flags & lyracore_shared::constants::unit_flags::TAXI_FLIGHT == 0
            {
                0
            } else {
                player_target(attacker.target_guid, row)
            };
            if player_target(attacker.target_guid, old) != target {
                let (opcode, body) = codec::build_target_values(attacker.guid, target);
                super::visibility::broadcast(ctx, attacker.guid, opcode, body, false);
            }
        }
        if let Some(old) = old {
            if old.ranged_spell_id != 0 {
                emit(
                    ctx,
                    old.attacker_guid,
                    ServerOpcodeMessage::SMSG_CANCEL_AUTO_REPEAT,
                    true,
                );
            } else {
                attack_stopped(ctx, old.attacker_guid, old.target_guid);
            }
        }
        if let Some(row) = row.filter(|row| row.ranged_spell_id == 0) {
            // Unit::Attack (Unit.cpp:4510–4555) reacts after stopping the old
            // victim and before melee starts. A posture change keeps the victim.
            // A commanded pet also sends separate owner feedback after AttackStart.
            if row.target_guid != 0
                && old.is_none_or(|previous| previous.target_guid != row.target_guid)
                && lyracore_shared::guid::is_unit(row.attacker_guid)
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

/// vmangos `CreatureAI::SetMeleeAttack`: a creature with a melee victim shows its viewers its
/// swings stopping or resuming.
pub(crate) fn melee_toggled(ctx: &ReducerContext, attacker_guid: u64, enabled: bool) {
    let Some(row) = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(attacker_guid)
        .filter(|row| row.ranged_spell_id == 0 && row.target_guid != 0)
    else {
        return;
    };
    if !enabled {
        attack_stopped(ctx, attacker_guid, row.target_guid);
    } else if sends_attack_start(ctx, attacker_guid) {
        emit(
            ctx,
            attacker_guid,
            ServerOpcodeMessage::SMSG_ATTACKSTART(Box::new(codec::build_attack_start(
                attacker_guid,
                row.target_guid,
            ))),
            false,
        );
    }
}

/// vmangos `Attack(victim, meleeAttack = false)` sends no SMSG_ATTACKSTART.
fn sends_attack_start(ctx: &ReducerContext, attacker_guid: u64) -> bool {
    if !lyracore_shared::guid::is_unit(attacker_guid) {
        return true;
    }
    // CreatureAI.cpp:250–268 changes melee state without dropping the
    // victim. Object.cpp:328,357 also checks this state for late viewers.
    crate::pass::unit(ctx, attacker_guid)
        .is_some_and(|unit| crate::creatures::melee_enabled(ctx, &unit))
}

/// A melee attacker's SMSG_ATTACKSTART, which every viewer but its victim receives after the
/// attacker's CREATE.
pub(super) struct AttackReplay {
    pub(super) target_guid: u64,
    packet: lyracore_protocol::world::Packet,
}

pub(super) fn replay_of(ctx: &ReducerContext, guid: u64) -> Option<AttackReplay> {
    let row = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .filter(|row| row.ranged_spell_id == 0 && row.target_guid != 0)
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
    let bytes = codec::PlayerFieldBytes {
        combo_points: points.min(crate::combo::MAX_COMBO) as u8,
        ..super::logout::held_player_field_bytes(ctx, guid)
    };
    let (opcode, body) = codec::build_combo_points_values(guid, target_guid, bytes);
    super::send_raw(ctx, connection, opcode, body, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_melee_victims_report_dead_or_cannot_attack() {
        for (dead, opcode) in [(true, 0x0148), (false, 0x0149)] {
            let packet = super::super::bounded(victim_error(dead));
            assert_eq!(packet.opcode, opcode);
            assert!(packet.body.is_empty());
        }
    }

    #[test]
    fn feign_resist_precedes_cancel_combat_and_both_have_empty_bodies() {
        let packets =
            feign_resist_replies().map(|reply| lyracore_protocol::world::encode(&reply).unwrap());
        assert_eq!(
            packets.each_ref().map(|packet| packet.opcode),
            [0x2b4, 0x14e]
        );
        assert!(packets.iter().all(|packet| packet.body.is_empty()));
    }

    #[test]
    fn resisted_damage_proc_reports_both_full_guids_and_default_log_format() {
        let caster = 0xf130_0000_0000_0001u64;
        let target = 0x0102u64;
        let packet =
            lyracore_protocol::world::encode(&proc_resist_packet(caster, target, 324)).unwrap();
        assert_eq!(packet.opcode, 0x260);
        let mut expected = caster.to_le_bytes().to_vec();
        expected.extend(target.to_le_bytes());
        expected.extend(324u32.to_le_bytes());
        expected.push(0);
        assert_eq!(packet.body, expected);
    }

    /// A second panic here would abort the test run.
    #[test]
    fn a_panic_inside_a_hit_sends_no_held_packet() {
        let ctx = ReducerContext::__dummy();
        let packet = super::super::NativePacket {
            id: 0,
            audience: super::super::NativeAudience::Clear(ConnectionId::ZERO),
            opcode: None,
            body: Vec::new(),
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        };
        let hit = std::panic::AssertUnwindSafe(|| {
            let _log = damage_log(&ctx);
            during_death(|| deliver(&ctx, packet));
            panic!("stopped");
        });
        assert!(std::panic::catch_unwind(hit).is_err());
        assert!(DELIVERY.with_borrow(Vec::is_empty));
    }

    #[test]
    fn an_attack_on_a_returning_creature_is_silent() {
        let Rollback::Refusal { replies, .. } = attack_rollback(AttackRefusal::Evading, 1, 2)
        else {
            panic!("an evading target is a refusal, not a failure");
        };
        assert!(replies.is_empty());
    }
}

// Spell effects aggregate their damage across effect slots before writing the
// combat log. Apply death immediately (later effects must see the corpse), but
// hold its notifications until the enclosing hit has written that log.
#[derive(Default)]
struct Delivery {
    holding: bool,
    packets: Vec<super::NativePacket>,
}
thread_local! {
    static DELIVERY: std::cell::RefCell<Vec<Delivery>> = const { std::cell::RefCell::new(Vec::new()) };
}
pub(crate) struct DamageLog<'a>(&'a ReducerContext);

pub(crate) fn damage_log(ctx: &ReducerContext) -> DamageLog<'_> {
    DELIVERY.with_borrow_mut(|stack| stack.push(Delivery::default()));
    DamageLog(ctx)
}

pub(crate) fn during_death(f: impl FnOnce()) {
    let previous = DELIVERY.with_borrow_mut(|stack| {
        stack
            .last_mut()
            .map(|frame| std::mem::replace(&mut frame.holding, true))
    });
    f();
    if let Some(previous) = previous {
        DELIVERY.with_borrow_mut(|stack| stack.last_mut().unwrap().holding = previous);
    }
}

pub(super) fn deliver(ctx: &ReducerContext, packet: super::NativePacket) {
    use super::game_native_packet;
    let immediate = DELIVERY.with_borrow_mut(|stack| {
        if let Some(frame) = stack.iter_mut().rev().find(|frame| frame.holding) {
            frame.packets.push(packet);
            None
        } else {
            Some(packet)
        }
    });
    if let Some(packet) = immediate {
        ctx.db.game_native_packet().insert_shared(packet);
    }
}

impl Drop for DamageLog<'_> {
    fn drop(&mut self) {
        let frame = DELIVERY.with_borrow_mut(|stack| stack.pop().unwrap());
        // A write that fails here would be a second panic, which ends the Host.
        if std::thread::panicking() {
            return;
        }
        for packet in frame.packets {
            deliver(self.0, packet);
        }
    }
}
