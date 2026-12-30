use spacetimedb::{log, table, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use lyracore_shared::spell::taxonomy::{
    A_TRANSFORM, ELEMENTAL_TYPE, E_THREAT, MECHANICAL_TYPE, P_RAW, P_SCHOOL_MASK,
};

use super::movement::MovementSpell;
use super::tables::DamageResponse;
use super::*;
use crate::{
    game_aura, game_global_cooldown, game_ground_area, game_pending_cast,
    game_pending_spell_impact, game_school_lockout, game_spell, game_spell_effect,
    game_world_entity, Aura, GroundArea, PendingCast, SchoolLockout, SpellCastEvent,
};

/// The delays damage has made to a caster's channel, as vmangos `Spell::m_delayAtDamageCount`.
#[table(accessor = game_channel_delay, name = "volatile_game_channel_delay")]
pub struct ChannelDelay {
    #[primary_key]
    pub caster_guid: u64,
    pub spell_id: u32,
    // A channel that no longer ends at this time starts again from no delays.
    pub ends_at: Timestamp,
    pub delays: u8,
}

/// Only the current channel needs its origin after the cast has resolved. The same
/// spell can be cast directly or triggered (e.g. a ritual owner and a helper).
#[table(accessor = game_triggered_channel, name = "volatile_game_triggered_channel")]
pub struct TriggeredChannel {
    #[primary_key]
    pub(crate) caster_guid: u64,
    spell_id: u32,
}

/// The impacts still due from a caster's last non-triggered travelling spell. vmangos keeps that
/// spell in `CURRENT_GENERIC_SPELL` as `SPELL_STATE_DELAYED` until another generic cast takes the
/// slot, so only `InterruptNonMeleeSpells(withDelayed = true)` can still cancel it.
#[table(accessor = game_generic_launch, name = "volatile_game_generic_launch")]
pub struct GenericLaunch {
    #[primary_key]
    caster_guid: u64,
    spell_id: u32,
    impacts: Vec<u64>,
}

crate::outside_table_catalog!(
    game_channel_delay,
    game_triggered_channel,
    game_generic_launch
);

/// A non-triggered cast took the generic slot: it holds the impacts this launch scheduled, if any.
pub(crate) fn hold_generic_launch(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    impacts: Vec<u64>,
) {
    let launches = ctx.db.game_generic_launch();
    launches.caster_guid().delete(caster_guid);
    if !impacts.is_empty() {
        launches.insert(GenericLaunch {
            caster_guid,
            spell_id,
            impacts,
        });
    }
}

/// Another cast took the generic slot, or the caster's impacts were dropped.
pub(crate) fn release_generic_launch(ctx: &ReducerContext, caster_guid: u64) {
    ctx.db
        .game_generic_launch()
        .caster_guid()
        .delete(caster_guid);
}

/// The spell finishes once its last target is reached and no longer counts as delayed.
pub(crate) fn generic_impact_landed(ctx: &ReducerContext, caster_guid: u64, scheduled_id: u64) {
    let launches = ctx.db.game_generic_launch();
    let Some(mut launch) = launches.caster_guid().find(caster_guid) else {
        return;
    };
    let before = launch.impacts.len();
    launch.impacts.retain(|id| *id != scheduled_id);
    if launch.impacts.is_empty() {
        launches.caster_guid().delete(caster_guid);
    } else if launch.impacts.len() != before {
        launches.caster_guid().update(launch);
    }
}

/// vmangos `Spell::cancel` on a `SPELL_STATE_DELAYED` spell: the targets it has not reached are
/// never hit, and `SendInterrupted` reports it. Older missiles of the same spell keep flying.
fn cancel_generic_launch(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
    let launches = ctx.db.game_generic_launch();
    let Some(launch) = launches
        .caster_guid()
        .find(caster_guid)
        .filter(|launch| spell_id == 0 || launch.spell_id == spell_id)
    else {
        return;
    };
    launches.caster_guid().delete(caster_guid);
    let impacts = ctx.db.game_pending_spell_impact();
    let mut cancelled = false;
    for id in launch.impacts {
        cancelled |= impacts.scheduled_id().delete(id);
    }
    if cancelled {
        channel_cancelled(ctx, caster_guid, launch.spell_id, None);
    }
}

/// vmangos `SpellCaster::InterruptNonMeleeSpells(withDelayed, spell_id)` as script command 5 and
/// EventAI call it. `with_delayed` also cancels a travelling spell that still holds the generic slot.
pub(crate) fn interrupt_scripted(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
    with_delayed: bool,
) {
    if with_delayed {
        cancel_generic_launch(ctx, guid, spell_id);
    }
    super::interrupt_non_melee_spells(ctx, guid, spell_id);
}

pub(crate) fn record_channel_origin(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    triggered: bool,
) {
    let channels = ctx.db.game_triggered_channel();
    channels.caster_guid().delete(caster_guid);
    if triggered {
        channels.insert(TriggeredChannel {
            caster_guid,
            spell_id,
        });
    }
}

pub(super) fn triggered_channel(ctx: &ReducerContext, caster_guid: u64) -> Option<u32> {
    ctx.db
        .game_triggered_channel()
        .caster_guid()
        .find(caster_guid)
        .map(|row| row.spell_id)
}

fn has_control_mechanic(ctx: &ReducerContext, unit_guid: u64, mechanic: i32) -> bool {
    auras_on(ctx, unit_guid)
        .any(|a| a.eff_kind == A_CONTROL && a.control_state_mechanic() == mechanic)
}

pub(crate) fn has_aura(ctx: &ReducerContext, unit_guid: u64, spell_id: u32) -> bool {
    auras_on(ctx, unit_guid).any(|a| a.spell_id == spell_id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuffStatus {
    Missing,
    Satisfied,
    Unavailable(BuffUnavailableReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuffUnavailableReason {
    AuraLimit,
    Family,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitControl {
    Incapacitated,
    Feared,
    Rooted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlReadError {
    AuraLimit,
    EffectLimit,
}

pub(crate) fn control_status(
    ctx: &ReducerContext,
    unit_guid: u64,
    limit: usize,
) -> Result<Option<UnitControl>, ControlReadError> {
    let auras: Vec<_> = auras_on(ctx, unit_guid)
        .take(limit.saturating_add(1))
        .collect();
    if auras.len() > limit {
        return Err(ControlReadError::AuraLimit);
    }
    let has = |mechanic| {
        auras
            .iter()
            .any(|aura| aura.eff_kind == A_CONTROL && aura.control_state_mechanic() == mechanic)
    };
    Ok(if has(M_STUN) || has(M_POLY) {
        Some(UnitControl::Incapacitated)
    } else if has(M_FEAR) && !auras.iter().any(prevents_fleeing_aura) {
        Some(UnitControl::Feared)
    } else if has(M_ROOT) || stoned(ctx, unit_guid) {
        Some(UnitControl::Rooted)
    } else {
        None
    })
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn spell_control(
    ctx: &ReducerContext,
    spell_id: u32,
) -> Result<Option<UnitControl>, ControlReadError> {
    let effects: Vec<_> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .take(4)
        .collect();
    if effects.len() > 3 {
        return Err(ControlReadError::EffectLimit);
    }
    let has = |mechanic| {
        effects.iter().any(|effect| {
            effect.kind == A_CONTROL && effect.p0_kind == P_MECHANIC && effect.p0 == mechanic
        })
    };
    Ok(if has(M_STUN) || has(M_POLY) {
        Some(UnitControl::Incapacitated)
    } else if has(M_FEAR) {
        Some(UnitControl::Feared)
    } else if has(M_ROOT) {
        Some(UnitControl::Rooted)
    } else {
        None
    })
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn buff_status(
    ctx: &ReducerContext,
    target_guid: u64,
    spell_id: u32,
    caster_level: u8,
) -> BuffStatus {
    const AURA_LIMIT: usize = 64;
    const FAMILY_LIMIT: usize = 64;
    let auras: Vec<_> = auras_on(ctx, target_guid).take(AURA_LIMIT + 1).collect();
    if auras.len() > AURA_LIMIT {
        return BuffStatus::Unavailable(BuffUnavailableReason::AuraLimit);
    }
    if auras.iter().any(|aura| aura.spell_id == spell_id) {
        return BuffStatus::Satisfied;
    }
    match super::stacking::buff_group_status(ctx, spell_id, caster_level, &auras, FAMILY_LIMIT) {
        super::stacking::BuffGroupStatus::NoGroup | super::stacking::BuffGroupStatus::Missing => {
            BuffStatus::Missing
        }
        super::stacking::BuffGroupStatus::Satisfied => BuffStatus::Satisfied,
        super::stacking::BuffGroupStatus::Unavailable => {
            BuffStatus::Unavailable(BuffUnavailableReason::Family)
        }
    }
}

pub(crate) fn is_channel_aura(ctx: &ReducerContext, aura: &Aura) -> bool {
    let flags = MovementSpell::get(ctx, aura.spell_id).cast_flags;
    lyracore_shared::spell::is_channel_aura(aura.eff_kind, flags)
}

// A current physical cast or channel suppresses the white dual-wield penalty.
pub(crate) fn casting_physical_spell(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_pending_cast()
        .by_caster()
        .filter(guid)
        .map(|cast| cast.spell_id)
        .chain(channel_auras(ctx, guid).map(|aura| aura.spell_id))
        .chain(channelled_areas(ctx, guid).map(|area| area.spell_id))
        .chain(crate::quest::channel::active(ctx, guid))
        .any(|id| spell_school_mask(ctx, id) & SCHOOL_MASK_PHYSICAL != 0)
}

pub(crate) fn is_non_melee_spell_casting(ctx: &ReducerContext, unit_guid: u64) -> bool {
    ctx.db
        .game_pending_cast()
        .by_caster()
        .filter(&unit_guid)
        .next()
        .is_some()
        || channel_auras(ctx, unit_guid).next().is_some()
        || channelled_areas(ctx, unit_guid).next().is_some()
        || crate::quest::channel::active(ctx, unit_guid).is_some()
}

/// vmangos `SpellCaster::IsNoMovementSpellCasted`: a cast or channel that moving would interrupt.
pub(crate) fn is_casting_a_spell_movement_ends(ctx: &ReducerContext, unit_guid: u64) -> bool {
    let spell = |spell_id: u32| ctx.db.game_spell().spell_id().find(spell_id);
    ctx.db
        .game_pending_cast()
        .by_caster()
        .filter(&unit_guid)
        .any(|cast| spell(cast.spell_id).is_some_and(|spell| spell.cast_ends_on_movement()))
        || channel_auras(ctx, unit_guid)
            .map(|aura| aura.spell_id)
            .chain(channelled_areas(ctx, unit_guid).map(|area| area.spell_id))
            .chain(crate::quest::channel::active(ctx, unit_guid))
            .any(|id| spell(id).is_some_and(|spell| spell.channel_ends_on_movement()))
}

/// How long the unit's cast in progress lasts in all, or its channel; 0 when it casts nothing.
pub(crate) fn casting_ms(ctx: &ReducerContext, unit_guid: u64) -> u32 {
    let cast = ctx.db.game_pending_cast().by_caster().filter(&unit_guid);
    let channel = || {
        channel_auras(ctx, unit_guid)
            .map(|aura| aura.spell_id)
            .chain(channelled_areas(ctx, unit_guid).map(|area| area.spell_id))
            .chain(crate::quest::channel::active(ctx, unit_guid))
            .filter_map(|spell_id| ctx.db.game_spell().spell_id().find(spell_id))
            .map(|spell| spell.duration_ms)
            .max()
    };
    cast.map(|cast| cast.cast_time_ms)
        .max()
        .or_else(channel)
        .unwrap_or(0)
}

impl Aura {
    /// SpellAuras.cpp:3561 and Spell.cpp:6607,6652. The stun state
    /// comes from the aura type. Leave the actual dispel mechanic intact.
    pub(crate) fn control_state_mechanic(&self) -> i32 {
        if self.eff_kind == A_CONTROL
            && is_stun_effect(self.eff_p1)
            && lyracore_shared::guid::is_unit(self.target_guid)
        {
            M_STUN
        } else {
            self.eff_p0
        }
    }
}

pub(crate) fn is_stunned(ctx: &ReducerContext, unit_guid: u64) -> bool {
    has_control_mechanic(ctx, unit_guid, M_STUN)
}

pub(crate) fn is_disarmed(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|a| a.eff_kind == A_DISARM)
}

// vmangos source auras, which A_CONTROL keeps in p1.
const AURA_MOD_CONFUSE: i32 = 5;
const AURA_MOD_STUN: i32 = 12;

/// Creature::CanBeTargetedByCallForHelp checks stun state and the invisibility mask.
pub(crate) fn blocks_creature_assistance(aura: &Aura) -> bool {
    match source_aura(aura.eff_kind, aura.eff_p1) {
        Some(AURA_MOD_STUN) => true,
        Some(AURA_MOD_INVISIBILITY) => (0..32).contains(&aura.eff_p0),
        _ => false,
    }
}

pub(super) fn is_stun_effect(p1: i32) -> bool {
    p1 & SOURCE_AURA_MASK == AURA_MOD_STUN
}

/// vmangos `UNIT_STATE_STUNNED`: a stun Aura of any mechanic, Gouge's among them.
pub(crate) fn holds_stun_aura(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|a| a.eff_kind == A_CONTROL && is_stun_effect(a.eff_p1))
}

/// vmangos UNIT_STATE_CAN_NOT_REACT: stunned, confused or fleeing. LyraCore keeps no feigned state.
/// Pacify shares Polymorph's mechanic but leaves a unit able to react, as charm and possession do.
pub(crate) fn cannot_react(ctx: &ReducerContext, unit_guid: u64) -> bool {
    is_stunned(ctx, unit_guid) || is_fleeing_or_confused(ctx, unit_guid)
}

/// Whether the Aura effect fears or confuses its unit: vmangos UNIT_STATE_FLEEING or
/// UNIT_STATE_CONFUSED, unless the unit prevents fleeing ([`fleeing_or_confused_by`]).
pub(crate) fn flees_or_confuses(kind: u8, mechanic: i32, source: i32) -> bool {
    kind == A_CONTROL && (mechanic == M_FEAR || confuses(mechanic, source))
}

fn confuses(mechanic: i32, source: i32) -> bool {
    mechanic == M_POLY && source & SOURCE_AURA_MASK == AURA_MOD_CONFUSE
}

// vmangos SPELL_AURA_PREVENTS_FLEEING, kept in an A_FLAG effect's p1.
const AURA_PREVENTS_FLEEING: i32 = 92;

/// SPELL_AURA_PREVENTS_FLEEING, as Judgement of Justice and Curse of Recklessness carry it.
pub(crate) fn prevents_fleeing_aura(aura: &Aura) -> bool {
    prevents_fleeing_effect(aura.eff_kind, aura.eff_p1)
}

pub(crate) fn prevents_fleeing_effect(kind: u8, p1: i32) -> bool {
    kind == A_FLAG && p1 & SOURCE_AURA_MASK == AURA_PREVENTS_FLEEING
}

/// vmangos `Creature::DoFlee`, `DoFleeToGetAssistance`, `Unit::SetFleeing` and `SetFeared` move
/// no unit that holds SPELL_AURA_PREVENTS_FLEEING.
pub(crate) fn prevents_fleeing(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|a| prevents_fleeing_aura(&a))
}

/// vmangos UNIT_STATE_FLEEING or UNIT_STATE_CONFUSED from the unit's Auras: a fear neither moves
/// nor holds a unit that prevents fleeing (`Unit::SetFeared`).
pub(crate) fn fleeing_or_confused_by<I>(auras: I) -> bool
where
    I: IntoIterator,
    I::Item: std::borrow::Borrow<Aura>,
{
    let (mut feared, mut prevented) = (false, false);
    for item in auras {
        let aura: &Aura = std::borrow::Borrow::borrow(&item);
        if aura.eff_kind == A_CONTROL && confuses(aura.eff_p0, aura.eff_p1) {
            return true;
        }
        feared |= aura.eff_kind == A_CONTROL && aura.eff_p0 == M_FEAR;
        prevented |= prevents_fleeing_aura(aura);
    }
    feared && !prevented
}

pub(crate) fn is_fleeing_or_confused(ctx: &ReducerContext, unit_guid: u64) -> bool {
    fleeing_or_confused_by(auras_on(ctx, unit_guid))
}

// Stoned belongs to the creature that cast the dummy Aura, even when held by another unit.
fn stoned(ctx: &ReducerContext, guid: u64) -> bool {
    lyracore_shared::guid::is_unit(guid)
        && crate::pass::unit(ctx, guid).is_some_and(|unit| {
            unit.unit_flags & lyracore_shared::constants::unit_flags::NOT_SELECTABLE != 0
        })
        && ctx
            .db
            .game_aura()
            .by_caster()
            .filter(guid)
            .any(|a| a.spell_id == 10255 && a.eff_kind == A_FLAG)
}

pub(crate) fn is_rooted(ctx: &ReducerContext, unit_guid: u64) -> bool {
    has_control_mechanic(ctx, unit_guid, M_ROOT) || stoned(ctx, unit_guid)
}

pub(crate) fn is_feared(ctx: &ReducerContext, unit_guid: u64) -> bool {
    fear_source(ctx, unit_guid).is_some()
}

/// The caster of the fear that moves the unit; none while the unit prevents fleeing.
pub(crate) fn fear_source(ctx: &ReducerContext, unit_guid: u64) -> Option<u64> {
    auras_on(ctx, unit_guid)
        .find(|a| a.eff_kind == A_CONTROL && a.eff_p0 == M_FEAR)
        .filter(|_| !prevents_fleeing(ctx, unit_guid))
        .map(|a| a.caster_guid)
}

pub(crate) fn cc_blocks(
    stunned: bool,
    rooted: bool,
    feared: bool,
    poly: bool,
) -> (bool, bool, bool) {
    let incapacitated = stunned || poly;
    let action_blocked = incapacitated || feared;
    let movement_blocked = incapacitated || rooted;
    let self_movement_suppressed = movement_blocked || feared;
    (action_blocked, movement_blocked, self_movement_suppressed)
}

pub(crate) fn is_action_blocked(ctx: &ReducerContext, unit_guid: u64) -> bool {
    cc_blocks(
        is_stunned(ctx, unit_guid),
        is_rooted(ctx, unit_guid),
        is_feared(ctx, unit_guid),
        has_control_mechanic(ctx, unit_guid, M_POLY),
    )
    .0
}

pub(crate) fn is_movement_blocked(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|a| crate::spell::charm::roots(&a)) || stoned(ctx, unit_guid)
}

pub(crate) fn is_self_movement_suppressed(ctx: &ReducerContext, unit_guid: u64) -> bool {
    let (mut mechanics, mut prevented) = (Vec::new(), false);
    for a in auras_on(ctx, unit_guid) {
        if a.eff_kind == A_CONTROL {
            mechanics.push(a.control_state_mechanic());
        }
        prevented |= prevents_fleeing_aura(&a);
    }
    let held = |mechanic| mechanics.contains(&mechanic);
    let feared = held(M_FEAR) && !prevented;
    cc_blocks(held(M_STUN), held(M_ROOT), feared, held(M_POLY)).2 || stoned(ctx, unit_guid)
}

pub(crate) fn breaks_on_damage(aura_interrupt: u16) -> bool {
    const BREAK_ON_DAMAGE: u16 = 0x1;
    aura_interrupt & BREAK_ON_DAMAGE != 0
}

pub(crate) fn breaks_on_move(aura_interrupt: u16) -> bool {
    const BREAK_ON_MOVE: u16 = 0x2; // game_spell.aura_interrupt bit 1
    aura_interrupt & BREAK_ON_MOVE != 0
}

pub(crate) fn breaks_on_shapeshift(aura_interrupt: u16) -> bool {
    const BREAK_ON_SHAPESHIFT: u16 = 0x4; // game_spell.aura_interrupt bit 2
    aura_interrupt & BREAK_ON_SHAPESHIFT != 0
}

/// Auras applied in this Durable Request survive its interruption effects, and so do Auras of
/// `except_spell`; vmangos spares the damaging Spell's own Aura. Zero spares no Spell.
fn break_flagged_auras(
    ctx: &ReducerContext,
    target_guid: u64,
    except_spell: u32,
    breaks: impl Fn(&crate::Spell) -> bool,
) {
    break_matching_auras(
        ctx,
        auras_on(ctx, target_guid).filter(|aura| aura.applied_at != crate::time::now(ctx)),
        except_spell,
        breaks,
    );
}

fn break_matching_auras(
    ctx: &ReducerContext,
    auras: impl Iterator<Item = Aura>,
    except_spell: u32,
    breaks: impl Fn(&crate::Spell) -> bool,
) {
    let to_break: Vec<_> = auras
        .filter(|a| {
            a.spell_id != except_spell
                && crate::combat::reads::spell(ctx, a.spell_id).is_some_and(|s| breaks(&s))
        })
        .collect();
    shed_auras(ctx, to_break);
}

pub(crate) fn break_auras_on_move(ctx: &ReducerContext, mover_guid: u64) {
    let now = crate::time::now(ctx);
    let ended = auras_on(ctx, mover_guid)
        .filter(|aura| aura.applied_at != now && aura.spell_id != 0)
        .filter(|aura| MovementSpell::get(ctx, aura.spell_id).breaks_on_move)
        .collect();
    shed_auras(ctx, ended);
}

// `game_spell.aura_interrupt` bits 3 to 7: docs/schema.md#aura-interrupt-bits.
pub(super) const BREAK_ON_MOUNT: u16 = 0x8;
const BREAK_ON_LEAVE_WORLD: u16 = 0x10;
const BREAK_ON_STEALTH: u16 = 0x20;
const BREAK_ON_INVULNERABILITY: u16 = 0x40;
const BREAK_ON_NPC_INTERACTION: u16 = 0x80;
// `game_spell.aura_interrupt` bit 8, vmangos AURA_INTERRUPT_ACTION_CANCELS.
const BREAK_ON_ACTION: u16 = 0x100;
// `game_spell.aura_interrupt` bit 9, vmangos AURA_INTERRUPT_HOSTILE_ACTION_RECEIVED_CANCELS.
const BREAK_ON_HOSTILE_ACTION: u16 = 0x200;
const BREAK_ON_ATTACKING: u16 = 0x400;
const BREAK_ON_ACTION_LATE: u16 = 0x800;
const BREAK_ON_ANIMATION: u16 = 0x1000;
pub(super) const BREAK_ON_STANDING: u16 = 0x2000;
// Spell.dbc Dispel values.
const DISPEL_STEALTH: u8 = 5;
const DISPEL_INVISIBILITY: u8 = 6;

/// vmangos `Spell::HandleDelayedSpellLaunch` and `Spell::DoSpellHitOnUnit`: a travelling spell
/// launched at the unit, hit or miss, and a spell hit that deals damage end the unit's Auras that
/// name AURA_INTERRUPT_HOSTILE_ACTION_RECEIVED_CANCELS when the caster is not friendly to it.
pub(crate) fn break_auras_on_hostile_action(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
) {
    if caster_guid == unit_guid || !is_unfriendly(ctx, caster_guid, unit_guid) {
        return;
    }
    break_matching_auras(ctx, auras_on(ctx, unit_guid), 0, |held| {
        held.aura_interrupt & BREAK_ON_HOSTILE_ACTION != 0
    });
}

// Immediate effects run in slot order. Spare the auras this hit has already
// applied, as DoSpellHitOnUnit checks hostile action before HandleEffects.
pub(super) fn break_auras_on_direct_damage(ctx: &ReducerContext, caster_guid: u64, unit_guid: u64) {
    if caster_guid != unit_guid && is_unfriendly(ctx, caster_guid, unit_guid) {
        break_flagged_auras(ctx, unit_guid, 0, |held| {
            held.aura_interrupt & BREAK_ON_HOSTILE_ACTION != 0
        });
    }
}

/// vmangos `Unit::AttackerStateUpdate` ends these Auras even when a melee swing misses.
pub(crate) fn break_auras_on_melee_swing(ctx: &ReducerContext, attacker_guid: u64) {
    break_flagged_auras(ctx, attacker_guid, 0, |held| {
        held.aura_interrupt & BREAK_ON_ATTACKING != 0
    });
}

/// vmangos `Spell::prepare`: a cast that is not triggered ends the caster's Auras that name
/// AURA_INTERRUPT_ACTION_CANCELS, but the cast spell's own. A stealth-safe spell spares stealth
/// Auras and one with SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE spares invisibility Auras.
pub(crate) fn break_auras_on_action(ctx: &ReducerContext, caster_guid: u64, spell: &crate::Spell) {
    break_auras_on_cast(ctx, caster_guid, spell, BREAK_ON_ACTION);
}

/// vmangos `Spell::cast`: a cast that is not triggered ends, when it completes, the caster's Auras
/// that name AURA_INTERRUPT_ACTION_CANCELS_LATE, and those that name ATTACKING_CANCELS when its
/// first effect aims at enemies, with the stealth and invisibility exceptions of an action.
pub(crate) fn break_auras_on_cast_completion(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &crate::Spell,
) {
    let mut bits = BREAK_ON_ACTION_LATE;
    if spell.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_AIMS_AT_ENEMIES != 0 {
        bits |= BREAK_ON_ATTACKING;
    }
    break_auras_on_cast(ctx, caster_guid, spell, bits);
}

pub(super) fn improved_sap_chance(spell_id: u32) -> Option<u32> {
    match spell_id {
        14076 => Some(30),
        14094 => Some(60),
        14095 => Some(90),
        _ => None,
    }
}

// Spell::ShouldRemoveStealthAuras checks ranks lowest first and rolls independently
// at preparation and completion. Each roll covers all stealth holders in that phase.
fn improved_sap_keeps_stealth(
    auras: impl Iterator<Item = u32>,
    roll: impl FnOnce() -> u32,
) -> bool {
    auras
        .filter_map(improved_sap_chance)
        .min()
        .is_some_and(|chance| roll() < chance)
}

fn break_auras_on_cast(ctx: &ReducerContext, caster_guid: u64, spell: &crate::Spell, bits: u16) {
    let keeps_stealth = spell.attributes_ex & SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED != 0
        || spell.cast_flags & CAST_FLAG_STEALTH_SAFE != 0
        || (spell.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_SAP_ICON != 0
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster_guid)
                .is_some_and(|unit| unit.is_player())
            && improved_sap_keeps_stealth(
                auras_on(ctx, caster_guid).map(|aura| aura.spell_id),
                || ctx.random::<u32>() % 100,
            ));
    let keeps_invisibility = spell.attributes_ex_2 & SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE != 0;
    // Both cast checks precede the effects, so an existing Aura can break even
    // when it landed at the same timestamp as this cast.
    break_matching_auras(ctx, auras_on(ctx, caster_guid), spell.spell_id, |held| {
        held.aura_interrupt & bits != 0
            && !(keeps_stealth && held.dispel_type == DISPEL_STEALTH)
            && !(keeps_invisibility && held.dispel_type == DISPEL_INVISIBILITY)
    });
}

/// HandleGameObjectUseOpcode removes Auras before GameObject::Use without ending channels.
pub(crate) fn break_auras_on_gameobject_use(ctx: &ReducerContext, guid: u64) {
    const BREAK_ON_LOOTING: u16 = 1 << 14;
    break_matching_auras(ctx, auras_on(ctx, guid), 0, |spell| {
        spell.aura_interrupt & BREAK_ON_LOOTING != 0
    });
}

/// Player::CastItemUseSpell runs RemoveAurasWithInterruptFlags(AURA_INTERRUPT_ITEM_USE_CANCELS)
/// before each on-use slot, whether or not that slot's cast then succeeds. A spell with
/// SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED spares the Auras of dispel type stealth.
/// Returns whether an Aura ended.
pub(crate) fn break_auras_on_item_use(
    ctx: &ReducerContext,
    guid: u64,
    spell: &crate::Spell,
) -> bool {
    const BREAK_ON_ITEM_USE: u16 = 1 << 15;
    let keeps_stealth = spell.attributes_ex & SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED != 0;
    let to_break: Vec<_> = auras_on(ctx, guid)
        .filter(|aura| {
            crate::combat::reads::spell(ctx, aura.spell_id).is_some_and(|held| {
                held.aura_interrupt & BREAK_ON_ITEM_USE != 0
                    && !(keeps_stealth && held.dispel_type == DISPEL_STEALTH)
            })
        })
        .collect();
    let broke = !to_break.is_empty();
    shed_auras(ctx, to_break);
    broke
}

/// vmangos `AURA_INTERRUPT_INTERACTING_CANCELS`: using an NPC ends the unit's channel and the Auras
/// that name the flag. A cast in progress runs on.
pub(crate) fn interrupt_on_npc_interaction(ctx: &ReducerContext, unit_guid: u64) {
    interrupt_channel_and_auras(
        ctx,
        unit_guid,
        crate::Spell::channel_ends_on_npc_interaction,
        BREAK_ON_NPC_INTERACTION,
    );
}

pub(crate) fn interrupt_on_script_mount(ctx: &ReducerContext, guid: u64, mounting: bool) {
    if mounting {
        if has_aura(ctx, guid, crate::pvp::silithyst::CARRY) {
            crate::pvp::silithyst::drop_resource(ctx, guid);
        }
        interrupt_channels(ctx, guid, |spell| {
            spell.channel_interrupt_flags & 0x20000 != 0
        });
    } else {
        interrupt_channels(ctx, guid, |spell| spell.channel_interrupt_flags & 0x40 != 0);
    }
    break_matching_auras(ctx, auras_on(ctx, guid), 0, |spell| {
        if mounting {
            spell.aura_interrupt & BREAK_ON_MOUNT != 0
        } else {
            spell.custom_flags & lyracore_shared::spell_custom::BREAK_ON_DISMOUNT != 0
        }
    });
}

pub(crate) fn interrupt_for_water(ctx: &ReducerContext, guid: u64, swimming_depth: bool) {
    use lyracore_shared::spell_custom::{BREAK_IN_WATER, BREAK_ON_LAND};
    let (channel, aura) = if swimming_depth {
        (0x80, BREAK_IN_WATER)
    } else {
        (0x100, BREAK_ON_LAND)
    };
    interrupt_channels(ctx, guid, |spell| {
        spell.channel_interrupt_flags & channel != 0
    });
    let ended = auras_on(ctx, guid)
        .filter(|held| {
            held.spell_id != 0 && MovementSpell::get(ctx, held.spell_id).custom_flags & aura != 0
        })
        .collect();
    shed_auras(ctx, ended);
}

pub(crate) fn interrupt_on_animation(ctx: &ReducerContext, unit_guid: u64) {
    interrupt_channel_and_auras(
        ctx,
        unit_guid,
        crate::Spell::channel_ends_on_animation,
        BREAK_ON_ANIMATION,
    );
}

fn interrupt_channel_and_auras(
    ctx: &ReducerContext,
    unit_guid: u64,
    ends_channel: fn(&crate::Spell) -> bool,
    aura_bit: u16,
) {
    interrupt_channels(ctx, unit_guid, ends_channel);
    // Unit::RemoveAurasWithInterruptFlags checks every matching holder.
    // An earlier request can share this timestamp even on a separate interaction.
    break_matching_auras(ctx, auras_on(ctx, unit_guid), 0, |spell| {
        spell.aura_interrupt & aura_bit != 0
    });
}

/// vmangos `HandleSetSheathedOpcode` ends the channel and the Auras that name
/// `AURA_INTERRUPT_SHEATHING_CANCELS`. No Aura names it at build 5875, so `aura_interrupt` keeps
/// no bit for it.
pub(crate) fn interrupt_on_sheathing(ctx: &ReducerContext, unit_guid: u64) {
    interrupt_channels(ctx, unit_guid, crate::Spell::channel_ends_on_sheathing);
}

pub(crate) fn interrupt_on_teleport(ctx: &ReducerContext, unit_guid: u64) {
    interrupt_channels(ctx, unit_guid, crate::Spell::channel_ends_on_teleport);
}

fn interrupt_channels(
    ctx: &ReducerContext,
    unit_guid: u64,
    ends_channel: impl Fn(&crate::Spell) -> bool,
) {
    for spell_id in channel_spell_ids(ctx, unit_guid) {
        let spell = ctx.db.game_spell().spell_id().find(spell_id);
        if spell.as_ref().is_some_and(&ends_channel) {
            end_channel(ctx, unit_guid, spell_id);
        }
    }
}

pub(crate) fn break_auras_on_standing(ctx: &ReducerContext, unit_guid: u64) {
    break_flagged_auras(ctx, unit_guid, 0, |spell| {
        spell.aura_interrupt & BREAK_ON_STANDING != 0
    });
}

fn breaks_on_departure(flags: u16, world_port: bool) -> bool {
    flags & BREAK_ON_LEAVE_WORLD != 0 || (world_port && breaks_on_move(flags))
}

/// Player::TeleportTo counts a far port as movement. Logging out does not.
pub(crate) fn break_auras_on_leaving(ctx: &ReducerContext, unit_guid: u64, world_port: bool) {
    break_matching_auras(ctx, auras_on(ctx, unit_guid), 0, |spell| {
        breaks_on_departure(spell.aura_interrupt, world_port)
    });
}

/// Aura::HandleFeignDeath checks the creatures that have the target on their threat lists.
/// A single resist spares every Aura that successful Feign Death would interrupt.
fn feign_death_resisted(ctx: &ReducerContext, target_guid: u64, spell: &crate::Spell) -> bool {
    use crate::combat::reach::bounding_radius;
    use crate::game_threat;
    use crate::modifiers::{aura_amounts, concealment, detection};

    let entities = ctx.db.game_world_entity();
    let Some(target) = entities.guid().find(target_guid) else {
        return false;
    };
    let (detected, _) = concealment(aura_amounts(ctx, target_guid));
    let target_radius = bounding_radius(ctx, &target);
    ctx.db
        .game_threat()
        .by_source()
        .filter(target_guid)
        .any(|threat| {
            let Some(creature) = entities.guid().find(threat.creature_guid) else {
                return false;
            };
            if creature.is_player()
                || creature.has_character_owner()
                || !crate::helpers::in_same_partition(&creature, target.map_id, target.instance_id)
            {
                return false;
            }
            let tuned = crate::combat::reads::creature(ctx, creature.entry)
                .map_or(0., |template| template.detection_range());
            let (detect, _) = detection(aura_amounts(ctx, creature.guid), creature.level);
            let range = crate::creatures::aggro_radius(
                creature.level,
                target.level,
                tuned,
                detect + detected,
            ) + (bounding_radius(ctx, &creature) + target_radius);
            crate::world::distance_sq(ctx, &creature, &target) < range * range
                && super::cast::spell_misses(
                    ctx,
                    target.guid,
                    target.level.min(255) as u8,
                    creature.guid,
                    spell,
                )
        })
}

/// Aura::HandleAuraModEffectImmunity checks possession separately from ordinary charm.
fn flag_effect(ctx: &ReducerContext, aura: &Aura) -> bool {
    aura.eff_kind == A_IMMUNITY
        && aura.eff_p1 & SOURCE_AURA_MASK == SOURCE_EFFECT_IMMUNITY
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .is_some_and(|spell| spell.aura_interrupt & BREAK_ON_INVULNERABILITY != 0)
}

fn possessed(ctx: &ReducerContext, guid: u64) -> bool {
    const MOD_POSSESS: i32 = 2;
    auras_on(ctx, guid)
        .any(|a| a.eff_kind == A_CONTROL && a.eff_p1 & SOURCE_AURA_MASK == MOD_POSSESS)
}

/// Player::CanInteractWithNPC and CanUseBattleGroundObject check UNIT_STATE_CAN_NOT_REACT_OR_LOST_CONTROL.
pub(crate) fn cannot_react_or_lost_control(ctx: &ReducerContext, guid: u64) -> bool {
    holds_stun_aura(ctx, guid)
        || is_fleeing_or_confused(ctx, guid)
        || feigns_death(ctx, guid)
        || possessed(ctx, guid)
}

/// GameObject::Use (stand) and Spell::EffectDummy (23383/23384) remove both kinds of concealment.
pub(crate) fn reveal_flag_user(ctx: &ReducerContext, guid: u64) {
    let hidden = auras_of_spells_holding(ctx, guid, |aura| {
        matches!(
            source_aura(aura.eff_kind, aura.eff_p1),
            Some(AURA_MOD_STEALTH | AURA_MOD_INVISIBILITY)
        )
    });
    shed_auras(ctx, hidden);
}

/// A flag may predate the PvP timer, including on arrival after a Transfer.
pub(crate) fn carries_flag(ctx: &ReducerContext, guid: u64) -> bool {
    auras_on(ctx, guid).any(|a| flag_effect(ctx, &a)) && !possessed(ctx, guid)
}

fn prevention_flags(source: i32) -> u32 {
    use lyracore_shared::constants::unit_flags::{PACIFIED, SILENCED};
    match source {
        25 => PACIFIED,
        27 => SILENCED,
        60 => PACIFIED | SILENCED,
        _ => 0,
    }
}

pub(crate) fn aura_prevention_flags(ctx: &ReducerContext, guid: u64) -> u32 {
    auras_on(ctx, guid).fold(0, |bits, a| {
        bits | match a.eff_kind {
            A_FLAG => prevention_flags(a.eff_p1 & SOURCE_AURA_MASK),
            A_DISARM => lyracore_shared::constants::unit_flags::DISARMED,
            _ => 0,
        }
    })
}

// HandleAuraModPacify changes only the flag. HandleAuraModSilence interrupts
// by prevention type, without the interrupt effect's pushback check or lockout.
fn prevention_changed(ctx: &ReducerContext, guid: u64, mask: u32, applied: bool) {
    use lyracore_shared::constants::unit_flags::SILENCED;
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let flags = if applied {
        unit.unit_flags | mask
    } else {
        let mut held = aura_prevention_flags(ctx, guid);
        if !unit.is_player() {
            held |= crate::creatures::presentation::base_prevention_flags(ctx, &unit);
        }
        unit.unit_flags & !(mask & !held)
    };
    if flags != unit.unit_flags {
        unit.unit_flags = flags;
        unit = unit.update(ctx);
    }
    if applied && mask & SILENCED != 0 {
        use crate::game_melee_attack;
        let silenced = |id| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(id)
                .is_some_and(|s| s.silenceable())
        };
        // SpellAuras.cpp:3868–3875 starts at CURRENT_MELEE_SPELL.
        // Stun, by contrast, only interrupts the non-melee slots.
        if lyracore_shared::guid::is_unit(guid)
            && unit.next_swing_spell != 0
            && silenced(unit.next_swing_spell)
        {
            crate::combat::queued_strike::interrupt(ctx, &unit);
        }
        let current = ctx
            .db
            .game_pending_cast()
            .by_caster()
            .filter(&guid)
            .map(|cast| cast.spell_id);
        let repeat = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .map(|attack| attack.ranged_spell_id)
            .filter(|&id| id != 0);
        let spells: std::collections::BTreeSet<_> = current
            .chain(repeat)
            .chain(channel_spell_ids(ctx, guid))
            .filter(|&id| silenced(id))
            .collect();
        for id in spells {
            super::interrupt_non_melee_spells(ctx, guid, id);
        }
    }
}

pub(super) fn flag_effect_changed(ctx: &ReducerContext, aura: &Aura, applied: bool) {
    // HandleAuraModStun (SpellAuras.cpp:3548–3573) runs on a real
    // application, not an attempted placement or a duration refresh.
    if applied
        && aura.eff_kind == A_CONTROL
        && is_stun_effect(aura.eff_p1)
        && aura.caster_guid != aura.target_guid
        && lyracore_shared::guid::is_unit(aura.target_guid)
    {
        super::interrupt_non_melee_spells(ctx, aura.target_guid, 0);
    }
    if aura.grants_stealth() {
        use lyracore_shared::constants::unit_vis_flags::CREEP;
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(aura.target_guid) {
            let stealth = applied || super::is_stealthed(ctx, unit.guid);
            if (unit.unit_bytes_1 & CREEP != 0) != stealth {
                unit.unit_bytes_1 ^= CREEP;
                unit = unit.update(ctx);
            }
            if applied {
                super::sanctuary::stealth_entered(ctx, &unit);
            }
        }
    } else if aura.eff_kind == A_DISARM {
        prevention_changed(
            ctx,
            aura.target_guid,
            lyracore_shared::constants::unit_flags::DISARMED,
            applied,
        );
    } else if aura.eff_kind == A_FLAG {
        match aura.eff_p1 & SOURCE_AURA_MASK {
            // Channelled flags are held on the caster and retain the selected unit separately.
            1 => {
                let target = if aura.channel_target != 0 {
                    aura.channel_target
                } else {
                    aura.target_guid
                };
                crate::aoi::bind_sight(ctx, aura.caster_guid, target, applied);
            }
            source @ (25 | 27 | 60) => {
                prevention_changed(ctx, aura.target_guid, prevention_flags(source), applied)
            }
            76 => crate::aoi::long_sight(ctx, aura.caster_guid, aura.spell_id, applied),
            _ => {}
        }
    }
    let guid = aura.target_guid;
    if !flag_effect(ctx, aura)
        || possessed(ctx, guid)
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.is_player())
    {
        return;
    }
    crate::pvp::carrier_changed(ctx, guid, applied);
    if !applied {
        crate::battleground::flag_removed(ctx, guid);
    }
}

/// A landing Aura ends the Auras whose interrupt bit names it: docs/schema.md#aura-interrupt-bits.
pub(crate) fn break_auras_on_aura_landed(
    ctx: &ReducerContext,
    spell: &crate::Spell,
    effect: &crate::SpellEffect,
    target_guid: u64,
    aura_id: u64,
) {
    let breaks: fn(&crate::Spell) -> bool =
        match (effect.kind, effect.p0_kind, effect.p1 & SOURCE_AURA_MASK) {
            (A_MOUNTED, ..) => |held| held.aura_interrupt & BREAK_ON_MOUNT != 0,
            (A_FLAG, _, AURA_FEIGN_DEATH) if feign_death_resisted(ctx, target_guid, spell) => {
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(target_guid)
                    .is_some_and(|unit| unit.is_player())
                {
                    crate::native::combat::feign_resisted(ctx, target_guid);
                }
                // The Aura remains removable, but it never grants UNIT_STATE_FEIGN_DEATH.
                if let Some(mut aura) = ctx.db.game_aura().id().find(aura_id) {
                    aura.eff_p1 |= FEIGN_RESISTED;
                    aura.update(ctx);
                }
                return;
            }
            (A_STEALTH, ..)
            | (A_FLAG, _, AURA_MOD_STEALTH | AURA_MOD_INVISIBILITY | AURA_FEIGN_DEATH) => {
                |held| held.aura_interrupt & BREAK_ON_STEALTH != 0
            }
            (A_FLAG, _, AURA_MOD_UNATTACKABLE) => {
                |held| held.aura_interrupt & BREAK_ON_INVULNERABILITY != 0
            }
            (A_IMMUNITY, P_SCHOOL_MASK, super::school_immunity::SOURCE_SCHOOL_IMMUNITY)
                if !spell.negative()
                    && ctx
                        .db
                        .game_world_entity()
                        .guid()
                        .find(target_guid)
                        .is_some_and(|unit| unit.is_player())
                    && !super::charm::is_charmed(ctx, target_guid) =>
            {
                |held| held.aura_interrupt & BREAK_ON_INVULNERABILITY != 0
            }
            _ => return,
        };
    if (effect.kind == A_MOUNTED || source_aura(effect.kind, effect.p1) == Some(AURA_MOD_STEALTH))
        && has_aura(ctx, target_guid, crate::pvp::silithyst::CARRY)
    {
        crate::pvp::silithyst::drop_resource(ctx, target_guid);
    }
    // A flag picked up earlier in the same clock tick is already interruptible.
    break_matching_auras(ctx, auras_on(ctx, target_guid), spell.spell_id, breaks);
}

/// An authorized self-bank request can bypass the creature interaction check.
pub(crate) fn remove_feign_death(ctx: &ReducerContext, unit_guid: u64) {
    let feigned = auras_of_spells_holding(ctx, unit_guid, |aura| {
        source_aura(aura.eff_kind, aura.eff_p1) == Some(AURA_FEIGN_DEATH)
    });
    shed_auras(ctx, feigned);
}

/// vmangos take-off ends stealth, Feign Death and the Auras that mounting ends.
pub(crate) fn break_auras_on_take_off(ctx: &ReducerContext, unit_guid: u64) {
    let grounded = auras_of_spells_holding(ctx, unit_guid, |aura| {
        matches!(
            source_aura(aura.eff_kind, aura.eff_p1),
            Some(AURA_MOD_STEALTH | AURA_FEIGN_DEATH)
        )
    });
    shed_auras(ctx, grounded);
    break_matching_auras(ctx, auras_on(ctx, unit_guid), 0, |spell| {
        spell.aura_interrupt & BREAK_ON_MOUNT != 0
    });
}

/// Every Aura on the unit of each spell that holds an Aura `holds` picks, as vmangos
/// `RemoveSpellsCausingAura` ends the whole holder.
fn auras_of_spells_holding(
    ctx: &ReducerContext,
    unit_guid: u64,
    holds: impl Fn(&Aura) -> bool,
) -> Vec<Aura> {
    let auras: Vec<Aura> = auras_on(ctx, unit_guid).collect();
    let spells: std::collections::BTreeSet<u32> = auras
        .iter()
        .filter(|&aura| holds(aura))
        .map(|aura| aura.spell_id)
        .collect();
    auras
        .into_iter()
        .filter(|aura| spells.contains(&aura.spell_id))
        .collect()
}

/// RogueVanishScript removes entire spells, including the other effects of Hunter's Mark.
pub(super) fn purge_for_vanish(ctx: &ReducerContext, target: u64) {
    const MOD_ROOT: i32 = 26;
    const MOD_DECREASE_SPEED: i32 = 33;
    let purged = auras_of_spells_holding(ctx, target, |aura| {
        matches!(
            (aura.eff_kind, aura.eff_p1),
            (A_CONTROL, MOD_ROOT) | (A_MOD_SPEED, MOD_DECREASE_SPEED) | (A_FLAG, MOD_STALKED)
        )
    });
    shed_auras(ctx, purged);
}

impl Aura {
    pub(super) fn grants_stealth(&self) -> bool {
        source_aura(self.eff_kind, self.eff_p1) == Some(AURA_MOD_STEALTH)
    }

    /// Whether the Aura can hide its unit from a viewer in range.
    pub(crate) fn veils(&self) -> bool {
        matches!(
            source_aura(self.eff_kind, self.eff_p1),
            Some(AURA_MOD_STEALTH | AURA_MOD_INVISIBILITY)
        ) || self.spell_id == crate::npc_interaction::CREATURE_GHOST_AURA
    }

    /// Every Aura that a question with [`crate::compact::special::AURA`] can depend on.
    pub(crate) fn answers_moves(&self, ctx: &ReducerContext) -> bool {
        self.can_stop_or_hide_its_unit() || MovementSpell::get(ctx, self.spell_id).answers_moves()
    }

    fn can_stop_or_hide_its_unit(&self) -> bool {
        matches!(self.eff_kind, A_CONTROL | A_MOUNTED)
            || crate::modifiers::concealment(std::iter::once(self.into()))
                .1
                .is_some()
    }
}

// vmangos SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED, kept in `attributes_ex`.
const SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED: u32 = 0x20;
// vmangos SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE and NOT_AN_ACTION, kept in `attributes_ex_2`.
const SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE: u32 = 0x4000;
const SPELL_ATTR_EX2_NOT_AN_ACTION: u32 = 0x1000_0000;

/// vmangos `Spell::DoSpellHitOnUnit`: a spell that lands on a unit its caster is not friendly to
/// ends the unit's stealth and non-passive invisibility, unless the spell's attributes allow them.
/// A Hunter Trap's spell counts as its owner's.
pub(crate) fn reveal_on_spell_hit(
    ctx: &ReducerContext,
    spell: &crate::Spell,
    caster_guid: u64,
    unit_guid: u64,
) {
    if caster_guid == unit_guid || spell.attributes_ex_2 & SPELL_ATTR_EX2_NOT_AN_ACTION != 0 {
        return;
    }
    let ends_stealth = spell.attributes_ex & SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED == 0;
    let ends_invisibility = spell.attributes_ex_2 & SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE == 0;
    let revealed = auras_of_spells_holding(ctx, unit_guid, |aura| {
        match source_aura(aura.eff_kind, aura.eff_p1) {
            Some(AURA_MOD_STEALTH) => ends_stealth,
            Some(AURA_MOD_INVISIBILITY) => ends_invisibility && !is_passive(ctx, aura.spell_id),
            _ => false,
        }
    });
    if revealed.is_empty() || !is_unfriendly(ctx, caster_guid, unit_guid) {
        return;
    }
    shed_auras(ctx, revealed);
}

/// IsVisibleForOrDetect with detection disabled, as used by both TotemAI and spell impacts.
pub(crate) fn hidden_without_detection(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    target: &crate::WorldEntity,
) -> bool {
    use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
    if !caster.is_player() && (caster.dead || target.dead) {
        // A dead creature's missile still reaches a living Character.
        return !target.is_player() || target.dead;
    }
    if target.owner_guid == caster.guid {
        return false;
    }
    if !caster.dead
        && !target.dead
        && crate::npc_interaction::invisible_to_living(ctx, caster)
            != crate::npc_interaction::invisible_to_living(ctx, target)
    {
        return true;
    }
    hidden_by_auras(ctx, caster, target, || {
        caster.is_player()
            && ctx
                .db
                .game_aoi_grant()
                .by_viewer()
                .filter((caster.guid, WORLD_ENTITY, target.guid))
                .next()
                .is_some()
    })
}

// Spell impacts use the existing grant. The visibility pass must decide whether
// to create that grant, so it supplies the active stealth check instead.
pub(crate) fn hidden_by_auras(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    target: &crate::WorldEntity,
    detects_stealth: impl FnOnce() -> bool,
) -> bool {
    let mut stealth = false;
    let mut invisible = [None::<i32>; 32];
    for aura in auras_on(ctx, target.guid) {
        match source_aura(aura.eff_kind, aura.eff_p1) {
            Some(MOD_STALKED) if aura.caster_guid == caster.guid => return false,
            Some(AURA_MOD_STEALTH) => stealth = true,
            Some(AURA_MOD_INVISIBILITY) => {
                if let Some(level) = invisible.get_mut(aura.eff_p0 as usize) {
                    *level = Some(level.unwrap_or(0).max(aura.amount));
                }
            }
            _ => {}
        }
    }
    let has_invisibility = invisible.iter().any(Option::is_some);
    if (stealth || has_invisibility)
        && caster.is_player()
        && target.is_player()
        && crate::combat::relation(ctx, caster, target) != crate::combat::Relation::Hostile
        && crate::group::same_group(ctx, caster.guid, target.guid)
    {
        return false;
    }
    if stealth && !detects_stealth() {
        return true;
    }
    if !has_invisibility {
        return false;
    }
    const WORLD_BOSS: u8 = 3;
    if !caster.is_player()
        && crate::combat::reads::creature(ctx, caster.entry).is_some_and(|t| t.rank == WORLD_BOSS)
    {
        return false;
    }
    !detects_invisibility(
        invisible,
        auras_on(ctx, caster.guid),
        caster
            .is_player()
            .then(|| crate::drunk::drunk_value(caster)),
    )
}

fn detects_invisibility(
    invisible: [Option<i32>; 32],
    auras: impl Iterator<Item = crate::Aura>,
    drunk: Option<u16>,
) -> bool {
    let mut detection = [0; 32];
    for aura in auras {
        let Some(level) = detection.get_mut(aura.eff_p0 as usize) else {
            continue;
        };
        match source_aura(aura.eff_kind, aura.eff_p1) {
            Some(AURA_MOD_INVISIBILITY) => *level = i32::MAX,
            Some(MOD_INVISIBILITY_DETECTION) => *level = (*level).max(aura.amount),
            _ => {}
        }
    }
    if let Some(value) = drunk.filter(|_| detection[6] != i32::MAX) {
        detection[6] = i32::from(value);
    }
    invisible
        .into_iter()
        .zip(detection)
        .any(|(level, seen)| level.is_some_and(|level| level <= seen))
}

pub(crate) fn is_passive(ctx: &ReducerContext, spell_id: u32) -> bool {
    crate::combat::reads::spell(ctx, spell_id)
        .is_some_and(|spell| spell.attributes & SPELL_ATTR_PASSIVE != 0)
}

/// vmangos `!IsFriendlyTo`: the caster is neutral or hostile to the unit.
fn is_unfriendly(ctx: &ReducerContext, caster_guid: u64, unit_guid: u64) -> bool {
    let (Some(caster), Some(unit)) = (
        crate::pass::unit(ctx, caster_guid),
        crate::pass::unit(ctx, unit_guid),
    ) else {
        return false;
    };
    matches!(
        crate::combat::relation(ctx, &caster, &unit),
        crate::combat::Relation::Neutral | crate::combat::Relation::Hostile
    )
}

/// vmangos `IsImmuneToSpell`: a flag carrier takes no school immunity that is aimed at an ally.
fn carried_flag_refuses(
    ctx: &ReducerContext,
    unit_guid: u64,
    effects: &[crate::SpellEffect],
) -> bool {
    // Arcane Protection uses DBC target 25. The import folds it into T_TARGET_ALLY,
    // but Spells::IsExplicitPositiveTarget excludes it.
    const ARCANE_PROTECTION: u32 = 21892;
    effects.iter().any(|effect| {
        effect.effect_index == 0
            && effect.spell_id != ARCANE_PROTECTION
            && matches!(
                effect.target,
                T_TARGET_ALLY | T_CHAIN_ALLY | T_TARGET_GROUP_CLASS
            )
    }) && effects.iter().any(|effect| {
        effect.kind == A_IMMUNITY
            && effect.p0_kind == P_SCHOOL_MASK
            && effect.p1 & SOURCE_AURA_MASK == super::school_immunity::SOURCE_SCHOOL_IMMUNITY
    }) && auras_on(ctx, unit_guid).any(|aura| {
        ctx.db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .is_some_and(|held| held.aura_interrupt & BREAK_ON_INVULNERABILITY != 0)
    })
}

/// `damaging_spell` is the Spell whose own Auras the hit spares, zero for none; `attacker_guid`
/// is zero for direct spells and periodic damage.
pub(crate) fn break_auras_on_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    attacker_guid: u64,
    periodic: bool,
    damaging_spell: u32,
) {
    react_to_damage(
        ctx,
        target_guid,
        attacker_guid,
        periodic,
        damaging_spell,
        |spell| breaks_on_damage(spell.aura_interrupt),
    );
}

/// For a hit absorbed whole; vmangos checkProcFlags keeps an Aura whose spell has proc flags.
pub(crate) fn break_auras_on_absorbed_hit(
    ctx: &ReducerContext,
    target_guid: u64,
    attacker_guid: u64,
    periodic: bool,
    damaging_spell: u32,
) {
    react_to_damage(
        ctx,
        target_guid,
        attacker_guid,
        periodic,
        damaging_spell,
        |spell| breaks_on_damage(spell.aura_interrupt) && spell.proc_flags == 0,
    );
}

fn react_to_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    attacker_guid: u64,
    periodic: bool,
    damaging_spell: u32,
    breaks: fn(&crate::Spell) -> bool,
) {
    // Hooks must observe damage before its crowd-control break effects.
    crate::hooks::fire_on_damage_taken(
        ctx,
        &crate::hooks::DamageTakenPayload {
            target_guid,
            attacker_guid,
            periodic,
        },
    );
    crate::world::stand_up_on_damage(ctx, target_guid);
    break_flagged_auras(ctx, target_guid, damaging_spell, breaks);
    super::break_stealth(ctx, target_guid);
}

// vmangos SharedDefines.h MECHANIC_SILENCE.
const MECHANIC_SILENCE: u8 = 9;
const SOURCE_MECHANIC_IMMUNITY_MASK: i32 = 147;
pub(super) const SOURCE_AURA_MASK: i32 = 0xff;
pub(super) const IMMUNE_TO_HOSTILE_AND_FRIENDLY: i32 = 0x100;
// vmangos SPELL_ATTR_NO_IMMUNITIES, kept in `attributes`.
pub(super) const SPELL_ATTR_NO_IMMUNITIES: u32 = 0x2000_0000;
// vmangos SPELL_ATTR_EX3_IGNORE_CASTER_AND_TARGET_RESTRICTIONS, kept in `attributes_ex_3`.
pub(super) const SPELL_ATTR_EX3_IGNORE_RESTRICTIONS: u32 = 0x1000_0000;

pub(crate) fn is_mechanic_immunity_mask(p1: i32) -> bool {
    p1 & SOURCE_AURA_MASK == SOURCE_MECHANIC_IMMUNITY_MASK
}

fn immunity_names_mechanic(source_aura: i32, p0: i32, mechanic: u8) -> bool {
    if source_aura == SOURCE_MECHANIC_IMMUNITY_MASK {
        (1..=32).contains(&mechanic) && p0 & (1 << (mechanic - 1)) != 0
    } else {
        p0 == i32::from(mechanic)
    }
}

fn aims_at_enemy(effect: &crate::SpellEffect) -> bool {
    lyracore_shared::spell::taxonomy::harms_units(effect.target)
}

fn is_custom_positive(spell: &crate::Spell) -> bool {
    spell.custom_flags & lyracore_shared::spell_custom::POSITIVE != 0
}

// Approximates vmangos IsPositiveSpell, without SPELL_ATTR_AURA_IS_DEBUFF: docs/schema.md#mechanic-numbering.
pub(crate) fn spell_is_harmful(spell: &crate::Spell, effects: &[crate::SpellEffect]) -> bool {
    spell.negative() || (!is_custom_positive(spell) && effects.iter().any(aims_at_enemy))
}

pub(crate) fn effect_is_harmful(spell: &crate::Spell, effect: &crate::SpellEffect) -> bool {
    spell.negative() || (!is_custom_positive(spell) && aims_at_enemy(effect))
}

fn is_immune_to_mechanic(
    ctx: &ReducerContext,
    unit_guid: u64,
    mechanic: u8,
    harmful: bool,
) -> bool {
    mechanic != 0
        && auras_on(ctx, unit_guid)
            .any(|aura| mechanic_immunity_refuses(ctx, &aura, mechanic, harmful))
}

fn mechanic_immunity_refuses(
    ctx: &ReducerContext,
    aura: &crate::Aura,
    mechanic: u8,
    harmful: bool,
) -> bool {
    if mechanic == 0
        || aura.eff_kind != A_IMMUNITY
        || aura.eff_p0_kind != P_MECHANIC
        || !immunity_names_mechanic(aura.eff_p1 & SOURCE_AURA_MASK, aura.eff_p0, mechanic)
    {
        return false;
    }
    let source = ctx.db.game_spell().spell_id().find(aura.spell_id);
    aura.eff_p1 & IMMUNE_TO_HOSTILE_AND_FRIENDLY != 0
        || match source.map(|source| !source.negative()) {
            Some(helpful) => helpful == harmful,
            None => !is_mechanic_immunity_mask(aura.eff_p1) || !harmful,
        }
}

// vmangos AuraType SPELL_AURA_DISPEL_IMMUNITY, kept in an A_FLAG effect's p1.
const AURA_DISPEL_IMMUNITY: i32 = 41;
// vmangos SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS, kept in `attributes_ex`.
const SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY: u32 = 0x0001_0000;

/// vmangos `IsImmuneToSpell` dispel list: a dispel immunity Aura, such as Flare's or Faerie Fire's,
/// refuses a spell of its dispel type when one spell is helpful and the other harmful, or always
/// when the immunity's Spell carries SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS.
fn dispel_immunity_refuses(
    ctx: &ReducerContext,
    aura: &crate::Aura,
    dispel_type: u8,
    harmful: bool,
) -> bool {
    dispel_type != 0
        && aura.eff_kind == A_FLAG
        && aura.eff_p1 & SOURCE_AURA_MASK == AURA_DISPEL_IMMUNITY
        && (aura.eff_p0 == i32::from(dispel_type) || (aura.spell_id == 20594 && dispel_type == 3))
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .is_none_or(|source| {
                source.negative() != harmful
                    || source.attributes_ex & SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY != 0
            })
}

/// The unit's immunity Auras, read once: one refuses the spell's header mechanic or, unless the
/// spell is passive, its dispel type.
fn held_immunity_refuses(
    ctx: &ReducerContext,
    unit_guid: u64,
    spell: &crate::Spell,
    effects: &[crate::SpellEffect],
) -> bool {
    let dispel_type = if spell.attributes & SPELL_ATTR_PASSIVE == 0 {
        spell.dispel_type
    } else {
        0
    };
    if spell.mechanic == 0 && dispel_type == 0 {
        return false;
    }
    let harmful = spell_is_harmful(spell, effects);
    auras_on(ctx, unit_guid).any(|aura| {
        mechanic_immunity_refuses(ctx, &aura, spell.mechanic, harmful)
            || dispel_immunity_refuses(ctx, &aura, dispel_type, harmful)
    })
}

fn template_names_mechanic(ctx: &ReducerContext, unit_guid: u64, mechanic: u8) -> bool {
    (1..=32).contains(&mechanic)
        && crate::pass::unit(ctx, unit_guid)
            .filter(|unit| !unit.is_player())
            .and_then(|unit| crate::combat::reads::creature(ctx, unit.entry))
            .is_some_and(|template| template.mechanic_immune_mask & (1 << (mechanic - 1)) != 0)
}

// vmangos `Creature::IsImmuneToSpell`: a creature's own cast skips its template mask.
fn template_is_immune_to_mechanic(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
    mechanic: u8,
) -> bool {
    caster_guid != unit_guid && template_names_mechanic(ctx, unit_guid, mechanic)
}

// vmangos `InitEntry` immunities refuse the creature's own casts too.
fn template_immunity_flags(ctx: &ReducerContext, unit: &crate::WorldEntity) -> u32 {
    if unit.is_player() {
        return 0;
    }
    crate::combat::reads::creature(ctx, unit.entry).map_or(0, |template| {
        template.immunity_flags | type_immunity_flags(template.creature_type)
    })
}

// Not a vmangos `immunity_flags` bit: what `InitEntry` makes a mechanical creature immune to.
const IMMUNITY_HEALING_AND_LEECH: u32 = 0x8000_0000;

/// The template immunity flags vmangos `Creature::InitEntry` adds for a creature type.
fn type_immunity_flags(creature_type: u8) -> u32 {
    use lyracore_shared::constants::creature_immunity::{DISEASE, POISON};
    match creature_type {
        MECHANICAL_TYPE => IMMUNITY_HEALING_AND_LEECH | DISEASE | POISON,
        ELEMENTAL_TYPE => DISEASE | POISON,
        _ => 0,
    }
}

// Spell.dbc Effect and EffectApplyAuraName values that an immunity names.
const EFFECT_HEAL: i32 = 10;
const EFFECT_THREAT: i32 = 63;
const EFFECT_HEAL_MAX_HEALTH: i32 = 67;
const EFFECT_INTERRUPT_CAST: i32 = 68;
const EFFECT_SUMMON_PLAYER: i32 = 85;
const EFFECT_THREAT_ALL: i32 = 91;
const EFFECT_ATTACK_ME: i32 = 114;
const AURA_PERIODIC_HEAL: i32 = 8;
const AURA_OBS_MOD_HEALTH: i32 = 20;
const AURA_MOD_TAUNT: i32 = 11;
const AURA_MOD_STEALTH: i32 = 16;
const AURA_MOD_INVISIBILITY: i32 = 18;
const MOD_INVISIBILITY_DETECTION: i32 = 19;
pub(super) const MOD_STALKED: i32 = 68;
const AURA_FEIGN_DEATH: i32 = 66;
const AURA_MOD_UNATTACKABLE: i32 = 93;
const AURA_PERIODIC_ENERGIZE: i32 = 24;
pub(super) const AURA_MOD_POWER_REGEN: i32 = 85;
const AURA_PERIODIC_LEECH: i32 = 53;
const AURA_TRANSFORM: i32 = 56;

/// A taunt Aura: Spell.dbc aura 11 (SPELL_AURA_MOD_TAUNT), which imports as an `A_FLAG` row.
pub(crate) fn is_taunt_aura(kind: u8, p1: i32) -> bool {
    kind == A_FLAG && p1 & SOURCE_AURA_MASK == AURA_MOD_TAUNT
}

/// The Spell.dbc effect identified by this row for effect immunity.
fn source_effect(kind: u8, p1: i32) -> Option<i32> {
    match kind {
        E_SCRIPTED if p1 == EFFECT_THREAT_ALL => Some(p1),
        E_HEAL => Some(EFFECT_HEAL),
        E_THREAT => Some(EFFECT_THREAT),
        E_HEAL_MAX_HEALTH => Some(EFFECT_HEAL_MAX_HEALTH),
        E_INTERRUPT => Some(EFFECT_INTERRUPT_CAST),
        E_SUMMON_PLAYER => Some(EFFECT_SUMMON_PLAYER),
        E_TAUNT => Some(EFFECT_ATTACK_ME),
        _ => None,
    }
}

/// The Spell.dbc aura type an Aura effect comes from, where its row keeps it:
/// docs/schema.md#effect-and-state-immunity.
pub(super) fn source_aura(kind: u8, p1: i32) -> Option<i32> {
    match kind {
        A_CONTROL | A_FLAG | A_IMMUNITY => Some(p1 & SOURCE_AURA_MASK),
        A_PERIODIC_ENERGIZE if matches!(p1, AURA_PERIODIC_ENERGIZE | AURA_MOD_POWER_REGEN) => {
            Some(p1)
        }
        A_PERIODIC_HEAL if p1 == lyracore_shared::spell::taxonomy::PERIODIC_PERCENT_OF_MAX => {
            Some(AURA_OBS_MOD_HEALTH)
        }
        A_PERIODIC_HEAL => Some(AURA_PERIODIC_HEAL),
        A_PERIODIC_DAMAGE if p1 > 0 => Some(AURA_PERIODIC_LEECH),
        A_STEALTH => Some(AURA_MOD_STEALTH),
        A_TRANSFORM => Some(AURA_TRANSFORM),
        _ => None,
    }
}

/// The template immunity flag that refuses a spell of Spell.dbc dispel type `dispel_type`.
fn immunity_flag_of_dispel_type(dispel_type: u8) -> u32 {
    use lyracore_shared::constants::creature_immunity;
    match dispel_type {
        2 => creature_immunity::CURSE,
        3 => creature_immunity::DISEASE,
        4 => creature_immunity::POISON,
        _ => 0,
    }
}

fn immunity_flag_of_effect(effect: &crate::SpellEffect) -> u32 {
    use lyracore_shared::constants::creature_immunity;
    match (
        source_effect(effect.kind, effect.p1),
        source_aura(effect.kind, effect.p1),
    ) {
        (Some(EFFECT_ATTACK_ME), _) | (_, Some(AURA_MOD_TAUNT)) => creature_immunity::TAUNT,
        (Some(EFFECT_HEAL | EFFECT_HEAL_MAX_HEALTH), _)
        | (_, Some(AURA_PERIODIC_HEAL | AURA_PERIODIC_LEECH)) => IMMUNITY_HEALING_AND_LEECH,
        _ => match effect.kind {
            A_MOD_STAT | A_MOD_STAT_PCT => creature_immunity::MOD_STAT,
            A_MOD_SPEED if effect.p0_kind == P_SPEED_KIND && effect.p0 == i32::from(SPEED_CAST) => {
                creature_immunity::MOD_CAST_SPEED
            }
            _ => 0,
        },
    }
}

fn template_immunity_refuses(ctx: &ReducerContext, unit: &crate::WorldEntity, flag: u32) -> bool {
    flag != 0 && template_immunity_flags(ctx, unit) & flag != 0
}

// vmangos `Creature::InitEntry` makes a sessile creature immune to being moved or sent running.
fn sessile_refuses(unit: &crate::WorldEntity, effect: &crate::SpellEffect) -> bool {
    let moves = effect.kind == E_DISTRACT
        || (effect.kind == A_CONTROL && effect.p0 == M_ROOT)
        || flees_or_confuses(effect.kind, effect.p0, effect.p1);
    moves && unit.has_trait(lyracore_shared::constants::creature_traits::SESSILE)
}

/// vmangos `IsImmuneToSpell`, by header mechanic, dispel type and carried flag:
/// docs/schema.md#mechanic-numbering.
pub(crate) fn is_immune_to_spell(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
    spell: &crate::Spell,
    effects: &[crate::SpellEffect],
) -> bool {
    spell.attributes & SPELL_ATTR_NO_IMMUNITIES == 0
        && spell.attributes_ex_3 & SPELL_ATTR_EX3_IGNORE_RESTRICTIONS == 0
        && (template_is_immune_to_mechanic(ctx, caster_guid, unit_guid, spell.mechanic)
            || (spell.attributes & SPELL_ATTR_PASSIVE == 0
                && template_refuses_dispel_type(ctx, unit_guid, spell.dispel_type))
            || held_immunity_refuses(ctx, unit_guid, spell, effects)
            || carried_flag_refuses(ctx, unit_guid, effects))
}

fn template_refuses_dispel_type(ctx: &ReducerContext, unit_guid: u64, dispel_type: u8) -> bool {
    let flag = immunity_flag_of_dispel_type(dispel_type);
    flag != 0
        && lyracore_shared::guid::is_unit(unit_guid)
        && crate::pass::unit(ctx, unit_guid)
            .is_some_and(|unit| template_immunity_refuses(ctx, &unit, flag))
}

/// vmangos `Spell::CheckCast` refuses a helpful spell on a target that `IsImmuneToSpell`.
pub(crate) fn refuses_helpful_spell(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit_guid: u64,
    spell: &crate::Spell,
    effects: &[crate::SpellEffect],
) -> bool {
    !spell_is_harmful(spell, effects)
        && is_immune_to_spell(ctx, caster_guid, unit_guid, spell, effects)
}

/// vmangos `IsImmuneToSpellEffect`, by effect mechanic, effect and aura type:
/// docs/schema.md#mechanic-numbering.
pub(crate) fn is_immune_to_effect(
    ctx: &ReducerContext,
    caster_guid: u64,
    unit: &crate::WorldEntity,
    spell: &crate::Spell,
    effect: &crate::SpellEffect,
) -> bool {
    if spell.attributes_ex_3 & SPELL_ATTR_EX3_IGNORE_RESTRICTIONS != 0 {
        return false;
    }
    let harmful = effect_is_harmful(spell, effect);
    let unit_guid = unit.guid;
    template_is_immune_to_mechanic(ctx, caster_guid, unit_guid, effect.effect_mechanic)
        || template_immunity_refuses(ctx, unit, immunity_flag_of_effect(effect))
        || sessile_refuses(unit, effect)
        || is_immune_to_mechanic(ctx, unit_guid, effect.effect_mechanic, harmful)
        || is_immune_to_effect_or_aura_type(ctx, unit_guid, effect, harmful)
}

const SOURCE_EFFECT_IMMUNITY: i32 = 37;
pub(super) const SOURCE_STATE_IMMUNITY: i32 = 38;

/// vmangos `m_spellImmune[IMMUNITY_EFFECT]` and `[IMMUNITY_STATE]`, which auras 37 and 38 fill.
fn is_immune_to_effect_or_aura_type(
    ctx: &ReducerContext,
    unit_guid: u64,
    effect: &crate::SpellEffect,
    harmful: bool,
) -> bool {
    let effect_type = source_effect(effect.kind, effect.p1);
    let aura_type = source_aura(effect.kind, effect.p1);
    (effect_type.is_some() || aura_type.is_some())
        && auras_on(ctx, unit_guid).any(|aura| {
            let named = match (
                aura.eff_kind,
                aura.eff_p0_kind,
                aura.eff_p1 & SOURCE_AURA_MASK,
            ) {
                (A_IMMUNITY, P_RAW, SOURCE_EFFECT_IMMUNITY) => effect_type == Some(aura.eff_p0),
                (A_IMMUNITY, P_RAW, SOURCE_STATE_IMMUNITY) => aura_type == Some(aura.eff_p0),
                _ => false,
            };
            named
                && (aura.eff_p1 & IMMUNE_TO_HOSTILE_AND_FRIENDLY != 0
                    || ctx
                        .db
                        .game_spell()
                        .spell_id()
                        .find(aura.spell_id)
                        .is_none_or(|source| source.negative() != harmful))
        })
}

// vmangos SpellModOp SPELLMOD_NOT_LOSE_CASTING_TIME.
const SPELLMOD_OP_NOT_LOSE_CASTING_TIME: i32 = 9;
// vmangos AuraType SPELL_AURA_RESIST_PUSHBACK, kept in an A_FLAG effect's p1.
const AURA_RESIST_PUSHBACK: i32 = 149;

/// vmangos `Unit::DealDamage`: a direct hit cancels or delays the victim's cast and channel.
pub(crate) fn pushback_on_damage(ctx: &ReducerContext, victim_guid: u64, attacker_guid: u64) {
    let Some(victim) = crate::pass::unit(ctx, victim_guid) else {
        return;
    };
    if victim.is_player() {
        pushback_cast(ctx, victim_guid);
    }
    // vmangos delays only a Character's channel, and not for damage it deals itself.
    let may_delay = victim.is_player() && attacker_guid != victim_guid;
    for spell_id in channel_spell_ids(ctx, victim_guid) {
        let Some(spell) = crate::combat::reads::spell(ctx, spell_id) else {
            continue;
        };
        match spell.channel_damage_response() {
            DamageResponse::Delayed if may_delay => delay_channel(ctx, victim_guid, &spell),
            DamageResponse::Cancelled => {
                end_channel(ctx, victim_guid, spell_id);
            }
            DamageResponse::Delayed | DamageResponse::Unaffected => {}
        }
    }
}

/// vmangos `Unit::DealDamage` for a non-DOT hit a shield absorbs whole: it cancels a Character's
/// cast and channel whose spell says damage cancels it, and delays nothing.
pub(crate) fn interrupt_on_absorbed_hit(ctx: &ReducerContext, victim_guid: u64) {
    if !crate::pass::unit(ctx, victim_guid).is_some_and(|victim| victim.is_player()) {
        return;
    }
    let cancels = |spell_id: u32| {
        ctx.db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .is_some_and(|spell| spell.cancelled_by_absorbed_damage())
    };
    if ctx
        .db
        .game_pending_cast()
        .by_caster()
        .filter(&victim_guid)
        .any(|cast| cancels(cast.spell_id))
    {
        interrupt_cast(ctx, victim_guid);
    }
    for spell_id in channel_spell_ids(ctx, victim_guid) {
        if cancels(spell_id) {
            end_channel(ctx, victim_guid, spell_id);
        }
    }
}

fn pushback_cast(ctx: &ReducerContext, caster_guid: u64) {
    let pending = ctx.db.game_pending_cast();
    let hits: Vec<PendingCast> = pending.by_caster().filter(&caster_guid).collect();
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    for mut p in hits {
        let Some(spell) = ctx.db.game_spell().spell_id().find(p.spell_id) else {
            continue;
        };
        match spell.cast_damage_response() {
            DamageResponse::Cancelled => {
                interrupt_cast(ctx, caster_guid);
                return;
            }
            DamageResponse::Unaffected => continue,
            DamageResponse::Delayed => {}
        }
        if resists_pushback(ctx, caster_guid, &spell) {
            continue;
        }
        let ScheduleAt::Time(fire_at) = p.scheduled_at else {
            continue;
        };
        let fire_at = crate::time::scheduled_time(ctx, fire_at);
        let delay = cast_pushback_micros(
            p.pushback_count,
            fire_at.to_micros_since_unix_epoch() - now_micros,
            i64::from(p.cast_time_ms) * 1000,
        );
        let Some(new_fire_at) = fire_at.checked_add(TimeDuration::from_micros(delay)) else {
            continue;
        };
        let spell_id = p.spell_id;
        p.pushback_count = p.pushback_count.saturating_add(1);
        let new_count = p.pushback_count;
        p.scheduled_at = crate::time::schedule_time(ctx, new_fire_at);
        pending.scheduled_id().update(p);
        let delay_ms = (delay / 1000) as u32;
        crate::SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                delay_ms,
                ..SpellCastEvent::signal(ctx, caster_guid, spell_id, SpellCastEventKind::Pushback)
            },
        );
        log::info!(
            "cast pushed back: caster {caster_guid}'s spell {spell_id} delayed {delay_ms}ms \
             (pushback {new_count})"
        );
    }
}

/// Sum the target's SPELL_AURA_MOD_MECHANIC_RESISTANCE for the spell header mechanic.
pub(crate) fn mechanic_resistance_bp(mechanic: u8, auras: impl IntoIterator<Item = Aura>) -> u32 {
    mechanic_resistance_percent(mechanic, auras).clamp(0, 100) as u32 * 100
}

pub(super) fn mechanic_resistance_percent(
    mechanic: u8,
    auras: impl IntoIterator<Item = Aura>,
) -> i64 {
    const MOD_MECHANIC_RESISTANCE: i32 = 117;
    auras
        .into_iter()
        .filter(|aura| {
            aura.eff_kind == A_FLAG
                && aura.eff_p1 == MOD_MECHANIC_RESISTANCE
                && aura.eff_p0 == i32::from(mechanic)
        })
        .map(|aura| i64::from(crate::modifiers::stacked_amount(aura.amount, aura.stacks)))
        .sum()
}

/// vmangos `Spell::Delayed` and `Spell::DelayedChannel` resist roll.
fn resists_pushback(ctx: &ReducerContext, caster_guid: u64, spell: &crate::Spell) -> bool {
    let (flat, pct) = spell_mod(ctx, caster_guid, SPELLMOD_OP_NOT_LOSE_CASTING_TIME, spell);
    let from_auras: i64 = auras_on(ctx, caster_guid)
        .filter(|aura| aura.eff_kind == A_FLAG && aura.eff_p1 == AURA_RESIST_PUSHBACK)
        .map(|aura| i64::from(crate::modifiers::stacked_amount(aura.amount, aura.stacks)))
        .sum();
    let chance = i64::from(apply_spell_mod(100, flat, pct)) - 100 + from_auras;
    chance >= 100
        || (chance > 0 && i64::from(super::rolls::integer_roll(ctx, caster_guid, 99)) < chance)
}

/// vmangos `Spell::GetNextDelayAtDamageMsTime`, in microseconds.
fn delay_at_damage_micros(delays: u8) -> i64 {
    1_000_000 - 200_000 * i64::from(delays.min(4))
}

/// vmangos `Spell::Delayed`: a cast's time left never grows past its full cast time. A cast time
/// of 0 is unknown, from a cast in flight at the publish that added it, and caps nothing.
fn cast_pushback_micros(delays: u8, remaining_micros: i64, cast_time_micros: i64) -> i64 {
    let delay = delay_at_damage_micros(delays);
    if cast_time_micros == 0 {
        delay
    } else {
        delay.min((cast_time_micros - remaining_micros).max(0))
    }
}

/// vmangos `Aura::UpdatePeriodicTimer`: the next tick falls so that the last one ends the channel.
pub(super) fn realigned_next_tick(
    now_micros: i64,
    remaining_micros: i64,
    period_micros: i64,
) -> i64 {
    let first = if remaining_micros > period_micros {
        remaining_micros % period_micros
    } else {
        remaining_micros
    };
    now_micros + if first == 0 { period_micros } else { first }
}

/// vmangos `Spell::DelayedChannel`: shortens the channel's Auras and Ground Areas, and ends the
/// channel when no time remains.
fn delay_channel(ctx: &ReducerContext, caster_guid: u64, spell: &crate::Spell) {
    let spell_id = spell.spell_id;
    let auras: Vec<Aura> = channel_auras(ctx, caster_guid)
        .filter(|aura| aura.spell_id == spell_id)
        .collect();
    let areas: Vec<GroundArea> = channelled_areas(ctx, caster_guid)
        .filter(|area| area.spell_id == spell_id)
        .collect();
    let Some(ends_at) = auras
        .iter()
        .map(|aura| aura.expires_at)
        .chain(areas.iter().map(|area| area.expires_at))
        .chain(crate::quest::channel::deadline(ctx, caster_guid, spell_id))
        .max()
    else {
        return;
    };
    let end_micros = ends_at.to_micros_since_unix_epoch();
    // i64::MAX marks a channel with no end.
    if end_micros == i64::MAX || resists_pushback(ctx, caster_guid, spell) {
        return;
    }
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    let remaining = end_micros.saturating_sub(now_micros).max(0);
    let delays = ctx
        .db
        .game_channel_delay()
        .caster_guid()
        .find(caster_guid)
        .filter(|row| row.spell_id == spell_id && row.ends_at == ends_at)
        .map_or(0, |row| row.delays);
    let delay = delay_at_damage_micros(delays).min(remaining);
    if delay == remaining {
        end_channel(ctx, caster_guid, spell_id);
        return;
    }
    let shortened = |expires_at: Timestamp| {
        let expires = expires_at.to_micros_since_unix_epoch();
        expires.saturating_sub(delay).max(now_micros)
    };
    crate::native::aura::relay_scope(ctx, || {
        for mut aura in auras {
            let expires = shortened(aura.expires_at);
            aura.expires_at = Timestamp::from_micros_since_unix_epoch(expires);
            if aura.period_ms > 0 && aura.next_tick_micros != 0 {
                let period = i64::from(aura.period_ms) * 1000;
                // Map::Update runs player channels before creature AI. If a swing
                // wins the scheduler tie, keep the pulse due now when it is still
                // on the shortened channel's grid. A pulse already dealt has a
                // future deadline and cannot be repeated.
                if aura.next_tick_micros != now_micros || (expires - now_micros) % period != 0 {
                    aura.next_tick_micros =
                        realigned_next_tick(now_micros, expires - now_micros, period);
                }
            }
            aura.update(ctx);
        }
    });
    for mut area in areas {
        area.expires_at = Timestamp::from_micros_since_unix_epoch(shortened(area.expires_at));
        ctx.db.game_ground_area().id().update(area);
    }
    crate::quest::channel::shorten(
        ctx,
        caster_guid,
        spell_id,
        Timestamp::from_micros_since_unix_epoch(end_micros - delay),
    );
    let channel_delays = ctx.db.game_channel_delay();
    channel_delays.caster_guid().delete(caster_guid);
    channel_delays.insert(ChannelDelay {
        caster_guid,
        spell_id,
        ends_at: Timestamp::from_micros_since_unix_epoch(end_micros - delay),
        delays: delays.saturating_add(1),
    });
    let remaining_ms = (remaining - delay) / 1000;
    crate::native::aura::channel_updated(
        ctx,
        caster_guid,
        remaining_ms.min(i64::from(u32::MAX)) as u32,
    );
    log::info!(
        "channel delayed: caster {caster_guid}'s spell {spell_id} shortened {}ms, {remaining_ms}ms left",
        delay / 1000
    );
}

pub(crate) fn interrupt_cast(ctx: &ReducerContext, caster_guid: u64) -> bool {
    interrupt_cast_with_outcome(ctx, caster_guid, CastFinish::Cancelled)
}

pub(super) fn report_interruption(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    requested_spell: Option<u32>,
) {
    crate::SpellCastEvent::insert_at(
        ctx,
        SpellCastEvent {
            is_interrupted: true,
            failure_reason: CAST_FAIL_INTERRUPTED,
            ..SpellCastEvent::signal(ctx, caster_guid, spell_id, SpellCastEventKind::Interrupt)
        },
        crate::native::spell::GoDelivery::Interrupted { requested_spell },
    );
}

// A scheduled completion has already left game_pending_cast. Its id still
// distinguishes a cancelled preparation from a newer same-category timer.
pub(super) fn cancel_preparation_global(ctx: &ReducerContext, caster: u64, scheduled_id: u64) {
    if scheduled_id == 0 {
        return;
    }
    let globals = ctx.db.game_global_cooldown();
    if let Some(row) = globals
        .by_caster_category()
        .filter(&caster)
        .find(|row| row.pending_cast_id == scheduled_id)
    {
        globals.id().delete(row.id);
    }
}

fn interrupt_cast_with_outcome(
    ctx: &ReducerContext,
    caster_guid: u64,
    outcome: CastFinish,
) -> bool {
    let pending = ctx.db.game_pending_cast();
    let hits: Vec<_> = pending.by_caster().filter(&caster_guid).collect();
    let interrupted = !hits.is_empty();
    // Spell::cancel resets the preparing cast's GCD before hooks run. A slow
    // or pushed-back cast can outlive its deadline and share the category
    // with a newer cast. Only the exact scheduled owner can release it.
    for cast in &hits {
        cancel_preparation_global(ctx, caster_guid, cast.scheduled_id);
    }
    for cast in hits {
        let (id, spell_id, target_guid) = (cast.scheduled_id, cast.spell_id, cast.target_guid);
        let requested_spell = cast.extras.and_then(|e| e.requested_spell);
        pending.scheduled_id().delete(id);
        clear_dead_callback_cast_admission(ctx, caster_guid, spell_id);
        crate::native::spell::refresh_cast_target(ctx, caster_guid, spell_id, target_guid);
        report_interruption(ctx, caster_guid, spell_id, requested_spell);
        crate::hooks::fire_on_cast_finished(
            ctx,
            &crate::hooks::CastFinishedPayload {
                caster_guid,
                target_guid,
                scheduled_id: id,
                outcome: outcome.clone(),
            },
        );
    }
    if interrupted {
        crate::creatures::pet_spell::cast_cut_short(ctx, caster_guid);
        log::info!("cast interrupted: caster {caster_guid}'s in-progress cast cancelled");
    }
    interrupted
}

impl PendingCast {
    /// Spell.cpp:4000–4009 checks on the next spell update. Our scheduler
    /// wakes only at completion, so recheck at pass end (immediately outside
    /// a pass). A departure spanning passes can therefore cancel earlier.
    /// Death alone leaves a unit in the partition and is not a departure.
    pub(crate) fn target_left(ctx: &ReducerContext, target: u64) {
        use lyracore_shared::guid;
        if target == 0 || (guid::high(target) != 0 && !guid::is_unit(target)) {
            return;
        }
        // Interruption hooks can move another unit or replace a preparation.
        // Drop the iterator first and recheck both units and the exact attempt.
        let mut attempts: Vec<_> = ctx
            .db
            .game_pending_cast()
            .by_target()
            .filter(&target)
            .filter(|cast| {
                guid::is_unit(cast.caster_guid)
                    && cast.caster_guid != target
                    && cast.item_target_guid == 0
            })
            .map(|cast| cast.scheduled_id)
            .collect();
        if !attempts.is_empty()
            && crate::pass::with_open(|pass| {
                pass.departed_cast_attempts.append(&mut attempts);
            })
            .is_none()
        {
            Self::check_departures(ctx, attempts);
        }
    }

    pub(crate) fn check_departures(ctx: &ReducerContext, attempts: Vec<u64>) {
        for id in attempts {
            let Some(cast) = ctx.db.game_pending_cast().scheduled_id().find(id) else {
                continue;
            };
            let (guid, target, spell) = (cast.caster_guid, cast.target_guid, cast.spell_id);
            let units = ctx.db.game_world_entity();
            let Some(caster) = units.guid().find(guid) else {
                continue;
            };
            if units.guid().find(target).is_some_and(|unit| {
                crate::helpers::in_same_partition(&unit, caster.map_id, caster.instance_id)
            }) || !ctx
                .db
                .game_spell()
                .spell_id()
                .find(spell)
                .is_some_and(|s| s.selects_unit())
            {
                continue;
            }
            cancel_cast_attempt(ctx, guid, id);
        }
    }
}

pub(crate) fn cancel_cast_attempt(
    ctx: &ReducerContext,
    caster_guid: u64,
    scheduled_id: u64,
) -> bool {
    if pending_cast(ctx, caster_guid).is_none_or(|cast| cast.scheduled_id != scheduled_id) {
        return false;
    }
    interrupt_cast(ctx, caster_guid)
}

#[cfg_attr(not(all(has_packages, feature = "debug_reducers")), allow(dead_code))]
pub(crate) fn expire_cast_attempt(
    ctx: &ReducerContext,
    caster_guid: u64,
    scheduled_id: u64,
    deadline_micros: i64,
) -> bool {
    if crate::time::now(ctx).to_micros_since_unix_epoch() < deadline_micros
        || pending_cast(ctx, caster_guid).is_none_or(|cast| cast.scheduled_id != scheduled_id)
    {
        return false;
    }
    interrupt_cast_with_outcome(ctx, caster_guid, CastFinish::Expired)
}

pub(crate) fn channel_auras(
    ctx: &ReducerContext,
    caster_guid: u64,
) -> impl Iterator<Item = Aura> + '_ {
    ctx.db
        .game_aura()
        .by_caster()
        .filter(caster_guid)
        .filter(move |aura| is_channel_aura(ctx, aura))
}

fn channelled_areas(
    ctx: &ReducerContext,
    caster_guid: u64,
) -> impl Iterator<Item = GroundArea> + '_ {
    ctx.db
        .game_ground_area()
        .by_caster()
        .filter(caster_guid)
        .filter(move |area| super::ground_area::is_channelled(ctx, area))
}

pub(crate) fn break_channel(ctx: &ReducerContext, caster_guid: u64) -> bool {
    let spell_ids: std::collections::BTreeSet<u32> = channel_auras(ctx, caster_guid)
        .map(|aura| aura.spell_id)
        .chain(channelled_areas(ctx, caster_guid).map(|area| area.spell_id))
        .chain(crate::quest::channel::active(ctx, caster_guid))
        .chain(crate::gameobject::fishing::channel(ctx, caster_guid).map(|cast| cast.spell_id))
        .collect();
    ctx.db
        .game_channel_delay()
        .caster_guid()
        .delete(caster_guid);
    ctx.db
        .game_triggered_channel()
        .caster_guid()
        .delete(caster_guid);
    let mut broke_channel = false;
    for spell_id in spell_ids {
        broke_channel |= end_channel(ctx, caster_guid, spell_id);
    }
    let broke_cast = interrupt_cast(ctx, caster_guid);
    let left_ritual = crate::summoning_ritual::leave(ctx, caster_guid);
    broke_channel || broke_cast || left_ritual
}

/// Cancels the caster's channel of one spell, leaving any cast; returns whether it had one.
pub(super) fn end_channel(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) -> bool {
    end_channel_reporting(ctx, caster_guid, spell_id, None)
}

/// As `end_channel`, also sending the caster `result` as its failed cast result.
pub(super) fn end_channel_reporting(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    result: Option<CastRefusalReason>,
) -> bool {
    let ended = close_channel(ctx, caster_guid, spell_id);
    let left_ritual = crate::summoning_ritual::channel_spell(ctx, caster_guid) == Some(spell_id)
        && crate::summoning_ritual::leave(ctx, caster_guid);
    if ended && !left_ritual {
        channel_cancelled(ctx, caster_guid, spell_id, result);
    }
    ended || left_ritual
}

/// Ends the caster's channel of one spell with no failure; returns whether it had one.
pub(super) fn close_channel(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) -> bool {
    let auras: Vec<Aura> = channel_auras(ctx, caster_guid)
        .filter(|aura| aura.spell_id == spell_id)
        .collect();
    let areas: Vec<GroundArea> = channelled_areas(ctx, caster_guid)
        .filter(|area| area.spell_id == spell_id)
        .collect();
    let fishing = crate::gameobject::fishing::cancel(ctx, caster_guid, spell_id);
    let ended = crate::quest::channel::cancel(ctx, caster_guid, spell_id)
        || fishing
        || !auras.is_empty()
        || !areas.is_empty();
    ctx.db
        .game_channel_delay()
        .caster_guid()
        .delete(caster_guid);
    if triggered_channel(ctx, caster_guid) == Some(spell_id) {
        ctx.db
            .game_triggered_channel()
            .caster_guid()
            .delete(caster_guid);
    }
    super::tables::shed_auras_of_ending_channel(ctx, auras);
    for area in &areas {
        super::ground_area::end(ctx, area);
    }
    if ended {
        log::info!("channel ended: caster {caster_guid}'s spell {spell_id} channel closed");
    }
    ended
}

/// vmangos `SendInterrupted` after MSG_CHANNEL_UPDATE 0; `result` adds the caster's cast result.
pub(crate) fn channel_cancelled(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    result: Option<CastRefusalReason>,
) {
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            is_interrupted: true,
            failure_reason: result.map_or(0, CastRefusalReason::failure_code),
            ..SpellCastEvent::signal(ctx, caster_guid, spell_id, SpellCastEventKind::Interrupt)
        },
    );
}

/// How a channel lost the Auras one shed took from it.
#[derive(Default)]
pub(super) struct ChannelAuraLoss {
    /// An Aura went before its own end: dispelled, cancelled, broken or its unit died.
    pub removed: bool,
    /// An Aura reached its own end before the channel's, as diminishing returns shorten one.
    cut_short: bool,
}

impl ChannelAuraLoss {
    /// Damage moves every Aura's end together. Otherwise an early expiry cuts the channel short.
    pub(super) fn record_expiry(&mut self, ctx: &ReducerContext, aura: &Aura) {
        let Some(spell) = crate::combat::reads::spell(ctx, aura.spell_id) else {
            return;
        };
        // DBC duration -1 imports as u32::MAX: a channel with no end.
        if !spell.channelled() || spell.duration_ms == u32::MAX {
            return;
        }
        let delayed = ctx
            .db
            .game_channel_delay()
            .caster_guid()
            .find(aura.caster_guid)
            .is_some_and(|row| row.spell_id == aura.spell_id);
        let channel_end =
            aura.applied_at.to_micros_since_unix_epoch() + i64::from(spell.duration_ms) * 1000;
        if !delayed && aura.expires_at.to_micros_since_unix_epoch() < channel_end {
            self.cut_short = true;
        }
    }
}

/// vmangos `RemoveSpellAuraHolder`: cancels a single-target channel that lost an Aura early. An
/// Aura that expires ends the channel only of a caster a Character controls; a creature's channel
/// drops that Aura and runs on.
pub(super) fn end_channel_that_lost_an_aura(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    loss: ChannelAuraLoss,
) {
    let Some(spell) = crate::combat::reads::spell(ctx, spell_id) else {
        return;
    };
    if !spell.channelled()
        || super::cast::is_area_spell(ctx, spell_id)
        || (!loss.removed && !controlled_by_a_character(ctx, caster_guid))
    {
        return;
    }
    if channel_auras(ctx, caster_guid).any(|aura| aura.spell_id == spell_id) {
        end_channel(ctx, caster_guid, spell_id);
    } else if loss.removed || loss.cut_short {
        crate::quest::channel::cancel(ctx, caster_guid, spell_id);
        channel_cancelled(ctx, caster_guid, spell_id, None);
    }
}

/// vmangos `IsCharmerOrOwnerPlayerOrPlayerItself`: a Character, or a unit a Character owns or
/// charms.
pub(crate) fn controlled_by_a_character(ctx: &ReducerContext, unit_guid: u64) -> bool {
    crate::pass::unit(ctx, unit_guid)
        .is_some_and(|unit| unit.is_player() || unit.has_character_owner())
}

// A_FLAG keeps the source Aura in the low byte. A fresh application or
// refresh replaces the previous roll with the effect's original p1.
const FEIGN_RESISTED: i32 = 0x100;

pub(super) fn preserve_feign_roll(aura: &Aura, kind: u8, p1: i32) -> i32 {
    if kind == A_FLAG
        && p1 == AURA_FEIGN_DEATH
        && aura.eff_kind == kind
        && aura.eff_p1 & SOURCE_AURA_MASK == p1
    {
        p1 | (aura.eff_p1 & FEIGN_RESISTED)
    } else {
        p1
    }
}

/// vmangos `UNIT_STATE_FEIGN_DEATH` is set only on success.
pub(crate) fn feigns_death(ctx: &ReducerContext, unit_guid: u64) -> bool {
    auras_on(ctx, unit_guid).any(|aura| successful_feign(&aura))
}

pub(crate) fn successful_feign(aura: &Aura) -> bool {
    source_aura(aura.eff_kind, aura.eff_p1) == Some(AURA_FEIGN_DEATH)
        && aura.eff_p1 & FEIGN_RESISTED == 0
}

// Player::GetMirrorTimerBuff compares maximum durations, not remaining times.
pub(crate) fn feign_timer(auras: &[Aura]) -> Option<&Aura> {
    auras
        .iter()
        .filter(|a| successful_feign(a))
        .max_by_key(|a| {
            (
                a.expires_at
                    .to_micros_since_unix_epoch()
                    .saturating_sub(a.applied_at.to_micros_since_unix_epoch()),
                std::cmp::Reverse(a.id),
            )
        })
}

/// Spell ids of a unit's channel Auras, channelled ground areas and Summoning Ritual channel.
pub(crate) fn channel_spell_ids(ctx: &ReducerContext, unit_guid: u64) -> Vec<u32> {
    let mut spell_ids: Vec<u32> = channel_auras(ctx, unit_guid)
        .map(|aura| aura.spell_id)
        .chain(channelled_areas(ctx, unit_guid).map(|area| area.spell_id))
        .chain(crate::quest::channel::active(ctx, unit_guid))
        .chain(crate::gameobject::fishing::channel(ctx, unit_guid).map(|cast| cast.spell_id))
        .chain(crate::summoning_ritual::channel_spell(ctx, unit_guid))
        .collect();
    spell_ids.sort_unstable();
    spell_ids.dedup();
    spell_ids
}

/// vmangos `Spell::EffectInterruptCast`: ends the target's cast and channel that yield to an
/// interrupt effect and locks the school of each.
pub(crate) fn interrupt_cast_and_lock(
    ctx: &ReducerContext,
    target_guid: u64,
    lockout_ms: u32,
) -> Vec<u32> {
    let mut interrupted = Vec::new();
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .is_none_or(|unit| unit.dead)
    {
        return interrupted;
    }

    // Lock before cancellation hooks can start another spell in the same school.
    let lock_if_interruptible = |spell_id: u32, preparing: bool| {
        let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
            return false;
        };
        let interruptible = if preparing {
            spell.interruptible_preparation()
        } else {
            spell.yields_to_interrupt_effect()
        };
        if !interruptible {
            return false;
        }
        if lockout_ms != 0 && !template_names_mechanic(ctx, target_guid, MECHANIC_SILENCE) {
            lock_schools(ctx, target_guid, spell.school_mask, lockout_ms);
        }
        true
    };
    if let Some(cast) = ctx
        .db
        .game_pending_cast()
        .by_caster()
        .filter(&target_guid)
        .find(|cast| lock_if_interruptible(cast.spell_id, true))
    {
        interrupted.push(cast.spell_id);
        interrupt_cast(ctx, target_guid);
    }
    for spell_id in channel_spell_ids(ctx, target_guid) {
        if lock_if_interruptible(spell_id, false) {
            interrupted.push(spell_id);
            end_channel(ctx, target_guid, spell_id);
        }
    }
    interrupted
}

// Player::LockOutSpells checks the spell's own expiry, independently of
// category recovery and of the prevention type used by IsSpellReady.
fn school_cooldown_ids(
    known: impl Iterator<Item = crate::Spell>,
    cooldowns: impl Iterator<Item = (u32, Timestamp)>,
    mask: u8,
    until: Timestamp,
) -> Vec<u32> {
    let longer: std::collections::HashSet<_> = cooldowns
        .filter_map(|(id, ready)| (ready >= until).then_some(id))
        .collect();
    let mut ids: Vec<_> = known
        .filter(|spell| {
            spell.school_mask & mask != 0
                && spell.attributes & super::cast::cooldown::COOLDOWN_ON_EVENT == 0
                && !longer.contains(&spell.spell_id)
        })
        .map(|spell| spell.spell_id)
        .collect();
    ids.sort_unstable();
    ids
}

// SpellCaster::LockOutSpells uses map::emplace per school. A second interrupt
// leaves each active deadline alone, even if the new duration is longer.
fn lock_schools(ctx: &ReducerContext, caster_guid: u64, mask: u8, duration_ms: u32) {
    let now = crate::time::now(ctx);
    let until = now
        .checked_add(TimeDuration::from_micros(i64::from(duration_ms) * 1000))
        .unwrap_or(now);
    if crate::native::has_world_session(ctx, caster_guid) {
        use crate::game_spell_cd;
        use crate::spell::spellbook::game_player_spell;

        let spells = ctx.db.game_spell();
        let known = ctx
            .db
            .game_player_spell()
            .by_character()
            .filter(caster_guid)
            .filter_map(|row| spells.spell_id().find(row.spell_id));
        let cooldowns = ctx
            .db
            .game_spell_cd()
            .by_caster()
            .filter(caster_guid)
            .map(|cd| (cd.spell_id, cd.ready_at));
        let ids = school_cooldown_ids(known, cooldowns, mask, until);
        crate::native::spell::school_cooldown(ctx, caster_guid, ids, duration_ms);
    }
    let locks = ctx.db.game_school_lockout();
    for school in (0..7).map(|i| 1u8 << i).filter(|bit| mask & bit != 0) {
        if let Some(mut row) = locks
            .by_caster()
            .filter(&caster_guid)
            .find(|r| r.school == school)
        {
            if row.until <= now {
                row.until = until;
                locks.id().update(row);
            }
        } else {
            locks.insert(SchoolLockout {
                id: 0,
                caster_guid,
                school,
                until,
            });
        }
    }
}

// vmangos IsDeathPersistentSpell reads SPELL_ATTR_EX3_ALLOW_AURA_WHILE_DEAD, 0x0010_0000.
pub(crate) fn aura_survives_death(spell: &crate::Spell) -> bool {
    spell.attributes & SPELL_ATTR_PASSIVE != 0 || spell.attributes_ex_3 & 0x0010_0000 != 0
}

pub(crate) fn remove_auras_on_death(ctx: &ReducerContext, unit_guid: u64) {
    let spells = ctx.db.game_spell();
    let shed: Vec<Aura> = auras_on(ctx, unit_guid)
        .filter(|a| {
            !spells
                .spell_id()
                .find(a.spell_id)
                .map(|s| aura_survives_death(&s) || (a.item_guid(ctx) != 0 && s.equip_passive()))
                .unwrap_or(false)
        })
        .collect();
    super::death_triggers::death_items(ctx, &shed);
    super::tables::shed(ctx, shed, super::tables::Shed::Death);
}

#[cfg(test)]
mod tests {
    use super::{
        aura_survives_death, cast_pushback_micros, cc_blocks, delay_at_damage_micros,
        immunity_flag_of_dispel_type, immunity_names_mechanic, realigned_next_tick,
        SPELL_ATTR_PASSIVE,
    };

    #[test]
    fn pacify_silence_and_combined_controls_share_bits() {
        use super::prevention_flags;
        assert_eq!(prevention_flags(25), 0x20000);
        assert_eq!(prevention_flags(27), 0x2000);
        assert_eq!(
            prevention_flags(60),
            prevention_flags(25) | prevention_flags(27)
        );
    }

    #[test]
    fn only_a_world_port_adds_movement_to_leave_world_interrupts() {
        assert!(super::breaks_on_departure(2, true));
        assert!(!super::breaks_on_departure(2, false));
        for port in [true, false] {
            assert!(super::breaks_on_departure(0x10, port));
            assert!(!super::breaks_on_departure(1, port));
        }
    }

    #[test]
    fn school_cooldowns_skip_other_schools_event_cooldowns_and_equal_or_later_deadlines() {
        use spacetimedb::Timestamp;
        let known = (1..=6).map(|id| crate::Spell {
            school_mask: match id {
                1 => 0x14,
                2 => 0x10,
                _ => 0x04,
            },
            attributes: if id == 3 { 0x0200_0000 } else { 0 },
            prevention_type: 0,
            ..crate::Spell::blank(id, "Lockout")
        });
        let at = Timestamp::from_micros_since_unix_epoch;
        let cooldowns = [(4, at(99)), (5, at(100)), (6, at(101))];
        assert_eq!(
            super::school_cooldown_ids(known, cooldowns.into_iter(), 0x04, at(100)),
            [1, 4]
        );
    }

    #[test]
    fn improved_sap_rolls_once_per_phase_for_the_first_active_rank() {
        use super::improved_sap_keeps_stealth;
        let no_talent = [1784].into_iter();
        assert!(!improved_sap_keeps_stealth(no_talent, || unreachable!()));
        for (rank, chance) in [(14076, 30), (14094, 60), (14095, 90)] {
            let held = [1784, rank, 14095].into_iter().rev();
            assert!(improved_sap_keeps_stealth(held.clone(), || chance - 1));
            assert!(!improved_sap_keeps_stealth(held, || chance));
        }
    }

    // Spell.dbc DispelType: 1 magic, 2 curse, 3 disease, 4 poison.
    #[test]
    fn a_template_immunity_flag_names_a_curse_disease_or_poison_and_no_other_dispel_type() {
        use lyracore_shared::constants::creature_immunity::{CURSE, DISEASE, POISON};
        assert_eq!(
            [0, 1, 2, 3, 4, 5].map(immunity_flag_of_dispel_type),
            [0, 0, CURSE, DISEASE, POISON, 0]
        );
    }

    #[test]
    fn a_template_immunity_flag_names_its_taunt_stat_and_cast_speed_effects() {
        use lyracore_shared::constants::creature_immunity::{MOD_CAST_SPEED, MOD_STAT, TAUNT};
        let flag = |kind, p0, p0_kind| {
            super::immunity_flag_of_effect(&crate::SpellEffect {
                kind,
                p0,
                p0_kind,
                ..crate::SpellEffect::blank(1, 0)
            })
        };
        assert_eq!(flag(super::E_TAUNT, 0, 0), TAUNT);
        assert_eq!(
            flag(super::E_THREAT, 0, 0),
            0,
            "vmangos refuses only ATTACK_ME and MOD_TAUNT"
        );
        assert_eq!(flag(super::A_MOD_STAT, 0, 0), MOD_STAT);
        assert_eq!(flag(super::A_MOD_STAT_PCT, 0, 0), MOD_STAT);
        let speed = |kind| flag(super::A_MOD_SPEED, i32::from(kind), super::P_SPEED_KIND);
        assert_eq!(speed(super::SPEED_CAST), MOD_CAST_SPEED);
        assert_eq!(speed(super::SPEED_MOVE), 0);
    }

    fn flag_of(kind: u8, p1: i32) -> u32 {
        super::immunity_flag_of_effect(&crate::SpellEffect {
            kind,
            p1,
            ..crate::SpellEffect::blank(1, 0)
        })
    }

    // Spell.dbc EffectApplyAuraName 11 SPELL_AURA_MOD_TAUNT, imported as an A_FLAG source aura.
    #[test]
    fn a_taunt_immunity_flag_names_the_taunt_aura() {
        use lyracore_shared::constants::creature_immunity::TAUNT;
        assert_eq!(flag_of(super::A_FLAG, 11), TAUNT);
        assert_eq!(flag_of(super::A_FLAG, 16), 0);
    }

    // A leech row keeps its multiple in hundredths in p1; other periodic damage keeps 0.
    #[test]
    fn a_mechanical_creature_refuses_heals_periodic_heals_and_leeches_only() {
        use super::IMMUNITY_HEALING_AND_LEECH as HEALING;
        assert_eq!(flag_of(super::E_HEAL, 0), HEALING);
        assert_eq!(flag_of(super::E_HEAL_MAX_HEALTH, 0), HEALING);
        assert_eq!(flag_of(super::A_PERIODIC_HEAL, 0), HEALING);
        assert_eq!(flag_of(super::A_PERIODIC_DAMAGE, 100), HEALING);
        assert_eq!(flag_of(super::A_PERIODIC_DAMAGE, 0), 0);
        assert_eq!(flag_of(super::E_DAMAGE, 0), 0);
    }

    // vmangos CreatureType: 4 elemental, 7 humanoid, 9 mechanical.
    #[test]
    fn mechanical_and_elemental_creatures_are_immune_to_poison_and_disease() {
        use super::{type_immunity_flags, IMMUNITY_HEALING_AND_LEECH as HEALING};
        use lyracore_shared::constants::creature_immunity::{DISEASE, POISON};
        assert_eq!(type_immunity_flags(9), HEALING | DISEASE | POISON);
        assert_eq!(type_immunity_flags(4), DISEASE | POISON);
        assert_eq!(type_immunity_flags(7), 0);
    }

    // Spell.dbc Effect 10 heal, 63 threat, 114 attack me; aura 12 stun, 53 leech, 56 transform.
    #[test]
    fn immunity_matches_only_the_source_identified_by_the_effect_row() {
        use super::{source_aura, source_effect};
        assert_eq!(source_effect(super::E_HEAL, 0), Some(10));
        assert_eq!(source_effect(super::E_THREAT, 0), Some(63));
        assert_eq!(source_effect(super::E_TAUNT, 0), Some(114));
        assert_eq!(source_effect(super::E_DAMAGE, 0), None);
        assert_eq!(source_aura(super::A_CONTROL, 12), Some(12));
        assert_eq!(source_aura(super::A_IMMUNITY, 38 | 0x100), Some(38));
        assert_eq!(source_aura(super::A_PERIODIC_DAMAGE, 100), Some(53));
        assert_eq!(source_aura(super::A_PERIODIC_DAMAGE, 0), None);
        assert_eq!(source_aura(super::A_PERIODIC_HEAL, 0), Some(8));
        assert_eq!(source_aura(super::A_PERIODIC_HEAL, 1), Some(20));
        assert_eq!(source_aura(super::A_TRANSFORM, 0), Some(56));
        assert_eq!(source_effect(super::E_SCRIPTED, 91), Some(91));
        assert_eq!(source_effect(super::E_SCRIPTED, 0), None);
        assert_eq!(source_aura(super::A_PERIODIC_ENERGIZE, 24), Some(24));
        assert_eq!(source_aura(super::A_PERIODIC_ENERGIZE, 1), None);
        assert_eq!(source_aura(super::A_PERIODIC_ENERGIZE, 0), None);
    }

    #[test]
    fn cc_blocks_baseline_uncontrolled_unit_blocks_nothing() {
        assert_eq!(cc_blocks(false, false, false, false), (false, false, false));
    }

    #[test]
    fn cc_blocks_stun_blocks_action_and_movement() {
        assert_eq!(cc_blocks(true, false, false, false), (true, true, true));
        assert_eq!(cc_blocks(true, true, true, true), (true, true, true));
    }

    #[test]
    fn cc_blocks_poly_blocks_action_and_movement_like_stun() {
        assert_eq!(cc_blocks(false, false, false, true), (true, true, true));
        assert_eq!(
            cc_blocks(false, false, false, true),
            cc_blocks(true, false, false, false)
        );
    }

    #[test]
    fn cc_blocks_root_blocks_movement_only() {
        assert_eq!(cc_blocks(false, true, false, false), (false, true, true));
    }

    #[test]
    fn cc_blocks_fear_blocks_action_and_self_movement_but_not_frozen_movement() {
        assert_eq!(cc_blocks(false, false, true, false), (true, false, true));
    }

    #[test]
    fn cc_blocks_root_and_fear_together_trip_every_axis() {
        assert_eq!(cc_blocks(false, true, true, false), (true, true, true));
    }

    #[test]
    fn each_hit_delays_a_cast_or_channel_two_hundred_ms_less_down_to_two_hundred() {
        let delays: Vec<i64> = (0..7).map(delay_at_damage_micros).collect();
        assert_eq!(
            delays,
            [1_000_000, 800_000, 600_000, 400_000, 200_000, 200_000, 200_000]
        );
    }

    #[test]
    fn each_hit_on_a_long_cast_pushes_it_back_by_the_next_delay_with_no_limit_on_hits() {
        const CAST_TIME: i64 = 10_000_000;
        let pushbacks: Vec<i64> = (0..7)
            .map(|hits| cast_pushback_micros(hits, 1_000_000, CAST_TIME))
            .collect();
        assert_eq!(
            pushbacks,
            [1_000_000, 800_000, 600_000, 400_000, 200_000, 200_000, 200_000]
        );
    }

    #[test]
    fn a_pushback_never_leaves_more_than_the_full_cast_time() {
        // Fireball: a 3500 ms cast hit at 2900 ms left can grow only 600 ms.
        assert_eq!(cast_pushback_micros(0, 2_900_000, 3_500_000), 600_000);
        assert_eq!(cast_pushback_micros(1, 3_500_000, 3_500_000), 0);
        assert_eq!(cast_pushback_micros(0, 2_000_000, 3_500_000), 1_000_000);
    }

    #[test]
    fn a_cast_without_a_known_cast_time_takes_the_full_pushback() {
        assert_eq!(cast_pushback_micros(0, 2_900_000, 0), 1_000_000);
        assert_eq!(cast_pushback_micros(2, 2_900_000, 0), 600_000);
    }

    #[test]
    fn a_delayed_channel_ticks_so_that_its_last_tick_falls_on_its_new_end() {
        const NOW: i64 = 5_000_000;
        const PERIOD: i64 = 1_000_000;
        assert_eq!(realigned_next_tick(NOW, 2_500_000, PERIOD), NOW + 500_000);
        assert_eq!(realigned_next_tick(NOW, 3_000_000, PERIOD), NOW + PERIOD);
        assert_eq!(realigned_next_tick(NOW, 400_000, PERIOD), NOW + 400_000);
    }

    #[test]
    fn death_sheds_every_aura_except_a_passive_or_death_persistent_one() {
        let spell = |attributes, attributes_ex_3| crate::Spell {
            attributes,
            attributes_ex_3,
            ..crate::Spell::blank(2457, "Battle Stance")
        };
        assert!(aura_survives_death(&spell(SPELL_ATTR_PASSIVE, 0)));
        assert!(aura_survives_death(&spell(
            SPELL_ATTR_PASSIVE | 0x4 | 0x10000,
            0
        )));
        assert!(aura_survives_death(&spell(0x0905_0010, 0x0010_0000)));

        assert!(!aura_survives_death(&spell(0, 0)));
        assert!(!aura_survives_death(&spell(0x4, 0x0008_0000)));
        assert!(!aura_survives_death(&spell(!SPELL_ATTR_PASSIVE, 0)));
    }

    #[test]
    fn a_mechanic_immunity_names_its_mechanic_and_a_mask_names_each_bit() {
        const MECHANIC_IMMUNITY: i32 = 77;
        const MECHANIC_IMMUNITY_MASK: i32 = 147;
        const CHARM: u8 = 1;
        const FEAR: u8 = 5;
        const SLEEP: u8 = 10;
        assert!(immunity_names_mechanic(MECHANIC_IMMUNITY, 5, FEAR));
        assert!(!immunity_names_mechanic(MECHANIC_IMMUNITY, 5, CHARM));
        let blue_dragon = 817;
        assert!(immunity_names_mechanic(
            MECHANIC_IMMUNITY_MASK,
            blue_dragon,
            CHARM
        ));
        assert!(immunity_names_mechanic(
            MECHANIC_IMMUNITY_MASK,
            blue_dragon,
            FEAR
        ));
        assert!(immunity_names_mechanic(
            MECHANIC_IMMUNITY_MASK,
            blue_dragon,
            SLEEP
        ));
        assert!(!immunity_names_mechanic(
            MECHANIC_IMMUNITY_MASK,
            blue_dragon,
            12
        ));
        assert!(!immunity_names_mechanic(MECHANIC_IMMUNITY_MASK, 1, 33));
    }

    #[test]
    fn stunned_or_invisible_helpers_ignore_a_call_but_stealth_does_not_block_it() {
        use super::{
            blocks_creature_assistance, AURA_MOD_INVISIBILITY, AURA_MOD_STUN, A_CONTROL, A_FLAG,
            A_STEALTH,
        };
        assert!(blocks_creature_assistance(&aura(
            A_CONTROL,
            0,
            AURA_MOD_STUN
        )));
        assert!(blocks_creature_assistance(&aura(
            A_FLAG,
            2,
            AURA_MOD_INVISIBILITY
        )));
        assert!(!blocks_creature_assistance(&aura(A_STEALTH, 0, 0)));
    }

    #[test]
    fn shared_invisibility_or_sufficient_detection_reveals_any_one_type() {
        use super::{
            detects_invisibility, AURA_MOD_INVISIBILITY, A_FLAG, MOD_INVISIBILITY_DETECTION,
        };
        let mut hidden = [None; 32];
        hidden[2] = Some(30);
        let mut detect = aura(A_FLAG, 2, MOD_INVISIBILITY_DETECTION);
        detect.amount = 29;
        assert!(!detects_invisibility(
            hidden,
            [detect.clone()].into_iter(),
            Some(0)
        ));
        detect.amount = 30;
        assert!(detects_invisibility(hidden, [detect].into_iter(), Some(0)));
        hidden[6] = Some(512);
        let shared = aura(A_FLAG, 6, AURA_MOD_INVISIBILITY);
        assert!(detects_invisibility(hidden, [shared].into_iter(), Some(0)));
        let mut magic = aura(A_FLAG, 6, MOD_INVISIBILITY_DETECTION);
        magic.amount = 999;
        assert!(detects_invisibility(hidden, std::iter::empty(), Some(512)));
        assert!(!detects_invisibility(
            hidden,
            [magic].into_iter(),
            Some(256)
        ));
    }

    #[test]
    fn every_aura_that_stops_or_hides_its_unit_answers_a_move() {
        let kinds = 0..=u8::MAX;
        let kinds = kinds.flat_map(|kind| (0..40).map(move |mechanic| (kind, mechanic)));
        for (kind, mechanic) in kinds {
            for source in 0..200 {
                let aura = aura(kind, mechanic, source);
                let amount = std::iter::once((&aura).into());
                let matters = kind == crate::spell::A_MOUNTED
                    || crate::spell::charm::roots(&aura)
                    || crate::spell::flees_or_confuses(kind, mechanic, source)
                    || crate::modifiers::concealment(amount).1.is_some();
                assert!(
                    !matters || aura.can_stop_or_hide_its_unit(),
                    "{kind} {mechanic} {source}"
                );
            }
        }
    }

    fn aura(eff_kind: u8, eff_p0: i32, eff_p1: i32) -> crate::Aura {
        crate::Aura {
            id: 0,
            target_guid: 1,
            caster_guid: 2,
            spell_id: 1,
            slot: 0,
            level: 60,
            flags: 0,
            applied_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind,
            amount: 0,
            eff_p0,
            eff_p0_kind: 0,
            eff_p1,
            period_ms: 0,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros: 0,
            channel_target: 0,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: 0,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn mechanic_resistance_sums_only_matching_stacks_before_clamping() {
        use super::{mechanic_resistance_bp, A_FLAG};
        let mut stun = aura(A_FLAG, 12, 117);
        stun.amount = 15;
        stun.stacks = 2;
        let mut penalty = stun.clone();
        penalty.amount = -5;
        let mut charm = stun.clone();
        charm.eff_p0 = 1;
        let mut pushback = stun.clone();
        pushback.eff_p1 = 149;
        assert_eq!(
            mechanic_resistance_bp(12, [stun.clone(), penalty, charm, pushback]),
            2000
        );
        stun.stacks = 7;
        assert_eq!(mechanic_resistance_bp(12, [stun]), 10_000);
    }

    // Source aura ids in p1: SPELL_AURA_MOD_CONFUSE 5, SPELL_AURA_MOD_FEAR 7 and
    // SPELL_AURA_PREVENTS_FLEEING 92.
    #[test]
    fn a_fear_moves_no_unit_that_prevents_fleeing_and_a_confusion_still_does() {
        use super::{fleeing_or_confused_by, A_CONTROL, A_FLAG, M_FEAR, M_POLY};
        let fear = aura(A_CONTROL, M_FEAR, 7);
        let confusion = aura(A_CONTROL, M_POLY, 5);
        let guard = aura(A_FLAG, 0, 92);

        assert!(fleeing_or_confused_by([&fear]));
        assert!(!fleeing_or_confused_by([&fear, &guard]));
        assert!(!fleeing_or_confused_by([&guard, &fear]));
        assert!(fleeing_or_confused_by([&guard, &confusion]));
        assert!(!fleeing_or_confused_by([&aura(A_CONTROL, M_POLY, 0)]));
    }
}
