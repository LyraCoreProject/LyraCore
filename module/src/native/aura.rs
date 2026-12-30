pub(super) mod fields;

use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, MSG_CHANNEL_START_Server, MSG_CHANNEL_UPDATE_Server,
    },
    world::Packet,
};
use lyracore_shared::spell::taxonomy::*;
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::{bounded as packet, game_native_player};
use crate::open_scopes::OPEN;
use crate::{game_aura, game_world_entity, Aura};

pub(crate) fn creature_run_speed(ctx: &ReducerContext, guid: u64, speed: f32) {
    let change = packet(codec::build_spline_speed(
        guid,
        codec::ObservedSpeed::Run,
        speed,
    ));
    super::visibility::broadcast(ctx, guid, change.opcode, change.body, false);
}

pub(crate) fn play_visual(ctx: &ReducerContext, guid: u64, kit: u32) {
    use lyracore_protocol::messages::vanilla::{Guid, SMSG_PLAY_SPELL_VISUAL};
    let visual = packet(ServerOpcodeMessage::SMSG_PLAY_SPELL_VISUAL(Box::new(
        SMSG_PLAY_SPELL_VISUAL {
            guid: Guid::new(guid),
            spell_art_kit: kit,
        },
    )));
    super::visibility::broadcast(ctx, guid, visual.opcode, visual.body, false);
}

fn dispel_packet(caster: u64, target: u64, spells: Vec<u32>, success: bool) -> Option<Packet> {
    use lyracore_protocol::messages::vanilla::{Guid, SMSG_DISPEL_FAILED, SMSG_SPELLDISPELLOG};
    if spells.is_empty() {
        return None;
    }
    let caster = Guid::new(caster);
    let target = Guid::new(target);
    Some(packet(if success {
        ServerOpcodeMessage::SMSG_SPELLDISPELLOG(Box::new(SMSG_SPELLDISPELLOG {
            victim: target,
            caster,
            spells,
        }))
    } else {
        ServerOpcodeMessage::SMSG_DISPEL_FAILED(Box::new(SMSG_DISPEL_FAILED {
            caster,
            target,
            spells,
        }))
    }))
}

pub(crate) fn dispel_log(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    spells: Vec<u32>,
    success: bool,
) {
    if let Some(log) = dispel_packet(caster, target, spells, success) {
        super::visibility::broadcast(ctx, caster, log.opcode, log.body, false);
    }
}

fn modifiers(current: &[Aura], previous: &[&Aura]) -> Vec<Packet> {
    let rows = current
        .iter()
        .map(|row| (row, row.amount))
        .chain(previous.iter().map(|row| (*row, 0)))
        .filter(|(row, _)| matches!(row.eff_kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT))
        .map(|(row, amount)| {
            (
                row.modifier_mask(),
                row.eff_p0 as u8,
                amount,
                row.eff_kind == A_SPELLMOD_PCT,
            )
        })
        .collect::<Vec<_>>();
    codec::build_spell_modifier_msgs(&rows)
        .into_iter()
        .map(packet)
        .collect()
}

fn is_visible(aura: &Aura) -> bool {
    u16::from(aura.slot) < codec::update_mask::idx::AURA_SLOTS
}

/// Merges the effect rows of each visible Aura into its one client slot.
pub(super) fn client_slots<'a>(
    auras: impl IntoIterator<Item = &'a Aura>,
) -> Vec<codec::update_mask::AuraSlot> {
    let mut slots = std::collections::BTreeMap::new();
    for aura in auras.into_iter().filter(|aura| is_visible(aura)) {
        slots
            .entry(aura.slot)
            .and_modify(|slot: &mut codec::update_mask::AuraSlot| {
                slot.flags |= aura.flags;
                slot.stacks = slot.stacks.max(aura.stacks);
                slot.charges = slot.charges.max(aura.proc_charges);
            })
            .or_insert(codec::update_mask::AuraSlot {
                slot: aura.slot,
                spell_id: aura.spell_id,
                flags: aura.flags,
                level: aura.level,
                stacks: aura.stacks,
                charges: aura.proc_charges,
            });
    }
    slots.into_values().collect()
}

/// The Aura fields that changed from `before` to `now`, or `None` when none did.
fn sync(guid: u64, before: &[Aura], now: &[Aura]) -> Option<Packet> {
    let mask = |auras: &[Aura]| codec::update_mask::full_aura_mask(&client_slots(auras));
    let changed = mask(now).changed_from(&mask(before));
    (!changed.is_empty()).then(|| {
        let (opcode, body) = codec::build_values_update_raw(guid, &changed);
        Packet { opcode, body }
    })
}

fn feign_mirror(ctx: &ReducerContext, timer: Option<&Aura>) -> Packet {
    use lyracore_protocol::messages::vanilla::{
        TimerType, SMSG_START_MIRROR_TIMER, SMSG_STOP_MIRROR_TIMER,
    };
    let Some(aura) = timer else {
        return packet(ServerOpcodeMessage::SMSG_STOP_MIRROR_TIMER(
            SMSG_STOP_MIRROR_TIMER {
                timer: TimerType::FeignDeath,
            },
        ));
    };
    let millis_from = |start: spacetimedb::Timestamp| {
        let micros = aura
            .expires_at
            .to_micros_since_unix_epoch()
            .saturating_sub(start.to_micros_since_unix_epoch());
        (micros / 1000).clamp(0, i64::from(u32::MAX)) as u32
    };
    packet(ServerOpcodeMessage::SMSG_START_MIRROR_TIMER(Box::new(
        SMSG_START_MIRROR_TIMER {
            timer: TimerType::FeignDeath,
            time_remaining: millis_from(crate::time::now(ctx)),
            duration: millis_from(aura.applied_at),
            scale: (-1i32) as u32,
            is_frozen: false,
            id: aura.spell_id,
        },
    )))
}

fn duration(ctx: &ReducerContext, aura: &Aura) -> Option<Packet> {
    let expiry = aura.expires_at.to_micros_since_unix_epoch();
    // i64::MAX marks a permanent Aura.
    if expiry == i64::MAX || !is_visible(aura) {
        return None;
    }
    let remaining =
        expiry.saturating_sub(crate::time::now(ctx).to_micros_since_unix_epoch()) / 1_000;
    (remaining > 0).then(|| {
        packet(ServerOpcodeMessage::SMSG_UPDATE_AURA_DURATION(
            codec::build_aura_duration(aura.slot, remaining.min(u32::MAX as i64) as u32),
        ))
    })
}

// Spell.cpp:4804-4824 and ChannelResetEvent::Abort. Retain the visible
// channel during the last second of animation, independently of the Aura.
#[table(
    accessor = game_native_channel_reset,
    name = "volatile_game_native_channel_reset",
    index(accessor = by_due, btree(columns = [due_micros])),
)]
pub struct NativeChannelReset {
    #[primary_key]
    pub character_guid: u64,
    pub spell_id: u32,
    pub object: u64,
    pub due_micros: i64,
}
crate::outside_table_catalog!(game_native_channel_reset);
crate::character_owned!(delete, fn sweep_delete_game_native_channel_reset(ctx, character_guid) {
    cancel_reset(ctx,character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_native_channel_reset());

pub(super) fn cancel_reset(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_native_channel_reset()
        .character_guid()
        .delete(guid);
}

fn reset_deadline(now: i64, expiry: i64) -> Option<i64> {
    (expiry > 0 && expiry <= now).then(|| now.saturating_add(1_000_000))
}

pub(crate) fn finish_channel(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
    object: Option<u64>,
    expiry: spacetimedb::Timestamp,
) {
    if !super::has_world_session(ctx, guid) {
        return;
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    if let Some(due_micros) = reset_deadline(now, expiry.to_micros_since_unix_epoch()) {
        cancel_reset(ctx, guid);
        ctx.db
            .game_native_channel_reset()
            .insert(NativeChannelReset {
                character_guid: guid,
                spell_id,
                object: object.unwrap_or(0),
                due_micros,
            });
        crate::spell::periodic_tick::arm(ctx, due_micros);
    } else {
        channel_ended(ctx, guid);
        if spell_id != 0 {
            channel_values(ctx, guid, object.map(|_| 0), 0);
        }
    }
}

pub(crate) fn finish_resets(ctx: &ReducerContext, now: i64) {
    let pending = ctx.db.game_native_channel_reset();
    for row in pending.by_due().filter(..=now).collect::<Vec<_>>() {
        let guid = row.character_guid;
        cancel_reset(ctx, guid);
        if super::has_world_session(ctx, guid) && first_channel_aura(ctx, guid).is_none() {
            channel_ended(ctx, guid);
            if row.spell_id != 0 {
                channel_values(ctx, guid, (row.object != 0).then_some(0), 0);
            }
        }
    }
    if let Some(next) = pending.by_due().filter((now + 1)..).next() {
        crate::spell::periodic_tick::arm(ctx, next.due_micros);
    }
}

#[test]
fn natural_channel_end_delays_only_the_visual_reset() {
    assert_eq!(reset_deadline(25, 26), None);
    assert_eq!(reset_deadline(25, 0), None);
    assert_eq!(reset_deadline(25, 25), Some(1_000_025));
    assert_eq!(reset_deadline(50, 25), Some(1_000_050));
}

fn first_channel_aura(ctx: &ReducerContext, caster_guid: u64) -> Option<Aura> {
    crate::spell::channel_auras(ctx, caster_guid).min_by_key(|row| row.id)
}

fn channel_object(aura: &Aura) -> Option<u64> {
    Some(aura.channel_target).filter(|&target| target != 0 && target != aura.caster_guid)
}

pub(super) fn channel_view(ctx: &ReducerContext, caster_guid: u64) -> Option<codec::ChannelView> {
    if !super::has_world_session(ctx, caster_guid) {
        return None;
    }
    if let Some(cast) = crate::gameobject::fishing::channel(ctx, caster_guid) {
        return Some(codec::ChannelView {
            object: Some(super::object::client_id(ctx, cast.bobber)),
            spell_id: cast.spell_id,
        });
    }
    if let Some(row) = ctx
        .db
        .game_native_channel_reset()
        .character_guid()
        .find(caster_guid)
    {
        return (row.spell_id != 0).then_some(codec::ChannelView {
            spell_id: row.spell_id,
            object: (row.object != 0).then(|| super::object::client_id(ctx, row.object)),
        });
    }
    let aura = first_channel_aura(ctx, caster_guid)?;
    if crate::spell::ground_area::holds_channelled_area(ctx, caster_guid, aura.spell_id) {
        return None;
    }
    Some(codec::ChannelView {
        object: channel_object(&aura).map(|guid| super::object::client_id(ctx, guid)),
        spell_id: aura.spell_id,
    })
}

fn channel(ctx: &ReducerContext, aura: &Aura, removed: bool) {
    let Some(header) = crate::combat::reads::spell(ctx, aura.spell_id) else {
        return;
    };
    if !lyracore_shared::spell::is_channel_aura(aura.eff_kind, header.cast_flags) {
        return;
    }
    if !super::has_world_session(ctx, aura.caster_guid) {
        super::spell::refresh_cast_target(
            ctx,
            aura.caster_guid,
            aura.spell_id,
            aura.channel_target,
        );
        return;
    }
    let active = first_channel_aura(ctx, aura.caster_guid);
    let holds_area =
        crate::spell::ground_area::holds_channelled_area(ctx, aura.caster_guid, aura.spell_id);
    let change = channel_bar_change(removed, active.map(|row| row.id), aura.id, holds_area);
    let object = channel_object(aura);
    if change == Some(ChannelBar::End) {
        finish_channel(
            ctx,
            aura.caster_guid,
            aura.spell_id,
            object,
            aura.expires_at,
        );
    } else if change == Some(ChannelBar::Start) {
        if !header.announces_chain_at_launch() {
            let duration = aura
                .expires_at
                .to_micros_since_unix_epoch()
                .saturating_sub(crate::time::now(ctx).to_micros_since_unix_epoch())
                / 1_000;
            channel_started(
                ctx,
                aura.caster_guid,
                aura.spell_id,
                duration.clamp(0, u32::MAX as i64) as u32,
            );
        }
        channel_values(ctx, aura.caster_guid, object, aura.spell_id);
    }
}

pub(crate) fn channel_values(
    ctx: &ReducerContext,
    caster_guid: u64,
    object: Option<u64>,
    spell_id: u32,
) {
    let object = object.map(|guid| super::object::client_id(ctx, guid));
    let (opcode, body) = codec::build_channel_values(caster_guid, object, spell_id);
    super::visibility::broadcast(ctx, caster_guid, opcode, body, false);
}

#[derive(Debug, PartialEq, Eq)]
enum ChannelBar {
    Start,
    End,
}

/// Channel Auras start and end the channel bar unless a channelled ground area holds it.
fn channel_bar_change(
    removed: bool,
    first_channel_aura: Option<u64>,
    aura_id: u64,
    holds_area: bool,
) -> Option<ChannelBar> {
    if holds_area {
        None
    } else if removed {
        first_channel_aura.is_none().then_some(ChannelBar::End)
    } else {
        (first_channel_aura == Some(aura_id)).then_some(ChannelBar::Start)
    }
}

pub(crate) fn channel_started(ctx: &ReducerContext, guid: u64, spell_id: u32, duration_ms: u32) {
    if let Some(old) = ctx
        .db
        .game_native_channel_reset()
        .character_guid()
        .find(guid)
    {
        cancel_reset(ctx, guid);
        if old.spell_id != 0 {
            channel_values(ctx, guid, (old.object != 0).then_some(0), 0);
        }
    }
    if !super::has_world_session(ctx, guid) {
        return;
    }
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::MSG_CHANNEL_START(MSG_CHANNEL_START_Server {
            spell: spell_id,
            duration: duration_ms,
        }),
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn channel_ended(ctx: &ReducerContext, guid: u64) {
    cancel_reset(ctx, guid);
    channel_updated(ctx, guid, 0);
}

pub(crate) fn channel_updated(ctx: &ReducerContext, guid: u64, remaining_ms: u32) {
    if !super::has_world_session(ctx, guid) {
        return;
    }
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::MSG_CHANNEL_UPDATE(MSG_CHANNEL_UPDATE_Server { time: remaining_ms }),
        super::EncodeFailure::Panic,
    );
}

fn water_walk(ctx: &ReducerContext, guid: u64, enabled: bool) -> ServerOpcodeMessage {
    let counter = super::movement_orders::issue(
        ctx,
        guid,
        guid,
        super::movement_orders::MovementChange::WaterWalk(enabled),
    );
    codec::build_move_water_walk(guid, enabled, counter)
}

fn fall_flags(
    ctx: &ReducerContext,
    guid: u64,
    current: &[Aura],
    changed: &[&Aura],
    out: &mut Vec<Packet>,
) {
    use super::movement_orders::{issue, MovementChange};
    use crate::world::{AURA_FEATHER_FALL, AURA_HOVER};
    use lyracore_protocol::messages::{
        vanilla::{
            SMSG_MOVE_FEATHER_FALL, SMSG_MOVE_NORMAL_FALL, SMSG_MOVE_SET_HOVER,
            SMSG_MOVE_UNSET_HOVER,
        },
        Guid,
    };
    for kind in [AURA_FEATHER_FALL, AURA_HOVER] {
        let matches = |aura: &Aura| aura.eff_kind == A_FLAG && aura.eff_p1 == kind;
        if !changed.iter().any(|aura| matches(aura)) {
            continue;
        }
        let enabled = current.iter().any(matches);
        let hover = kind == AURA_HOVER;
        let change = if hover {
            MovementChange::Hover(enabled)
        } else {
            MovementChange::FeatherFall(enabled)
        };
        let counter = issue(ctx, guid, guid, change);
        let guid = Guid::new(guid);
        out.push(packet(match (hover, enabled) {
            (true, true) => {
                ServerOpcodeMessage::SMSG_MOVE_SET_HOVER(Box::new(SMSG_MOVE_SET_HOVER {
                    guid,
                    counter,
                }))
            }
            (true, false) => {
                ServerOpcodeMessage::SMSG_MOVE_UNSET_HOVER(Box::new(SMSG_MOVE_UNSET_HOVER {
                    guid,
                    counter,
                }))
            }
            (false, true) => {
                ServerOpcodeMessage::SMSG_MOVE_FEATHER_FALL(Box::new(SMSG_MOVE_FEATHER_FALL {
                    guid,
                    counter,
                }))
            }
            (false, false) => {
                ServerOpcodeMessage::SMSG_MOVE_NORMAL_FALL(Box::new(SMSG_MOVE_NORMAL_FALL {
                    guid,
                    counter,
                }))
            }
        }));
    }
}

fn movement(
    ctx: &ReducerContext,
    guid: u64,
    current: &[Aura],
    changed: &[&Aura],
    own: bool,
) -> Vec<Packet> {
    let mut out = Vec::new();
    let touched = |rule: fn(&Aura) -> bool| changed.iter().any(|aura| rule(aura));
    let holds = crate::spell::charm::roots;
    if touched(holds) && own {
        super::motion_permit::refresh_character(ctx, guid);
    }
    // A possessed unit's root reaches observers as MSG_MOVE_ROOT once its possessor's client
    // acknowledges it (vmangos `HandleMoveRootAck`).
    if touched(holds)
        && (own
            || (lyracore_shared::guid::is_unit(guid)
                && crate::spell::charm::possessor_of(ctx, guid).is_none()))
    {
        let corpse = own
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|e| {
                    e.dead && e.player_flags & lyracore_shared::constants::player_flags::GHOST == 0
                });
        let rooted = corpse || current.iter().any(holds);
        let (opcode, body) = if own {
            super::movement_orders::force_root(ctx, guid, guid, rooted)
        } else {
            codec::build_spline_move_root_raw(guid, rooted)
        };
        out.push(Packet { opcode, body });
    }
    if own {
        fall_flags(ctx, guid, current, changed, &mut out);
    } else if lyracore_shared::guid::is_unit(guid)
        && crate::spell::charm::possessor_of(ctx, guid).is_none()
    {
        for kind in [
            104,
            crate::world::AURA_FEATHER_FALL,
            crate::world::AURA_HOVER,
        ] {
            let matches = |a: &Aura| a.eff_kind == A_FLAG && a.eff_p1 == kind;
            if changed.iter().any(|a| matches(a)) {
                if let Some((opcode, body)) =
                    codec::build_spline_aura_flag(guid, kind, current.iter().any(matches))
                {
                    out.push(Packet { opcode, body });
                }
            }
        }
    }
    if !own && !lyracore_shared::guid::is_unit(guid) {
        if let Some(rates) =
            super::world_session(ctx, guid).and_then(|player| player.confirmed_speeds)
        {
            for kind in codec::ObservedSpeed::ALL {
                let speed = rates.speed(kind);
                if speed != kind.base() {
                    out.push(packet(codec::build_spline_speed(guid, kind, speed)));
                }
            }
            return out;
        }
    }
    let speed_packet = |kind, speed| {
        packet(if own {
            super::movement_orders::force_speed(ctx, guid, kind, speed)
        } else {
            codec::build_spline_speed(guid, kind, speed)
        })
    };
    if touched(|aura| crate::modifiers::moves_run_speed(aura.eff_kind, aura.eff_p0)) {
        let speed = crate::modifiers::run_speed(
            crate::modifiers::base_run_speed(ctx, guid),
            current.iter().map(crate::modifiers::AuraAmount::from),
        );
        out.push(speed_packet(codec::ObservedSpeed::Run, speed));
    }
    let slows = |aura: &Aura| {
        aura.eff_kind == A_MOD_SPEED
            && aura.eff_p0 == i32::from(SPEED_MOVE)
            && crate::modifiers::stacked_amount(aura.amount, aura.stacks) < 0
    };
    if touched(slows) {
        let slow = current
            .iter()
            .filter(|aura| slows(aura))
            .map(|aura| crate::modifiers::stacked_amount(aura.amount, aura.stacks))
            .min()
            .unwrap_or(0);
        let speed = crate::modifiers::move_speed_with_pct(
            lyracore_shared::constants::speeds::RUN_BACK,
            slow,
        );
        out.push(speed_packet(codec::ObservedSpeed::RunBack, speed));
    }
    if touched(slows)
        || touched(|aura| aura.eff_kind == A_MOD_SPEED && aura.eff_p0 == i32::from(SPEED_SWIM))
    {
        let speed = crate::modifiers::swim_speed(
            lyracore_shared::constants::speeds::SWIM,
            current.iter().map(crate::modifiers::AuraAmount::from),
        );
        out.push(speed_packet(codec::ObservedSpeed::Swim, speed));
    }
    out
}

pub(super) fn life_changed(
    ctx: &ReducerContext,
    old: &crate::WorldEntity,
    new: &crate::WorldEntity,
) {
    const GHOST: u32 = lyracore_shared::constants::player_flags::GHOST;
    let was_ghost = old.player_flags & GHOST != 0;
    let ghost = new.player_flags & GHOST != 0;
    if old.dead == new.dead && was_ghost == ghost {
        return;
    }
    super::motion_permit::refresh_character(ctx, new.guid);
    if !super::has_world_session(ctx, new.guid) || super::is_world_porting(ctx, new.guid) {
        return;
    }
    let held = crate::spell::is_movement_blocked(ctx, new.guid);
    let rooted = (new.dead && !ghost) || held;
    if was_ghost != ghost {
        super::send_to_character(
            ctx,
            new.guid,
            water_walk(ctx, new.guid, ghost),
            super::EncodeFailure::Panic,
        );
    }
    if ((old.dead && !was_ghost) || held) != rooted {
        let (opcode, body) = super::movement_orders::force_root(ctx, new.guid, new.guid, rooted);
        super::send_raw_to_character(ctx, new.guid, opcode, body);
    }
}

pub(super) fn armor(ctx: &ReducerContext, guid: u64, current: &[Aura]) -> Option<Packet> {
    let entity = ctx.db.game_world_entity().guid().find(guid)?;
    let values = crate::modifiers::resistance_values(ctx, &entity, current);
    let (opcode, body) = codec::build_player_resistance_values(guid, &values);
    Some(Packet { opcode, body })
}

/// The resistance fields that changed from `before` to `now`, or `None` when none did.
fn armor_change(ctx: &ReducerContext, guid: u64, before: &[Aura], now: &[Aura]) -> Option<Packet> {
    let entity = ctx.db.game_world_entity().guid().find(guid)?;
    let fields = |auras: &[Aura]| {
        codec::resistance_fields(&crate::modifiers::resistance_values(ctx, &entity, auras))
    };
    let changed = fields(now).changed_from(&fields(before));
    (!changed.is_empty()).then(|| {
        let (opcode, body) = codec::build_values_update_raw(guid, &changed);
        Packet { opcode, body }
    })
}

/// What one unit's Aura changes leave for the Aura Relay to send.
#[derive(Default)]
struct UnitChange {
    rows: Vec<Aura>,
    visible: bool,
    timed: Vec<u64>,
    /// Each changed Aura's id and its row before its first change, `None` when it was new.
    first: Vec<(u64, Option<Aura>)>,
}

impl UnitChange {
    fn record(&mut self, previous: Option<&Aura>, current: Option<&Aura>) {
        if let Some(id) = previous.or(current).map(|aura| aura.id) {
            if !self.first.iter().any(|(first, _)| *first == id) {
                self.first.push((id, previous.cloned()));
            }
        }
        self.visible |= previous.into_iter().chain(current).any(is_visible);
        if previous
            .zip(current)
            .is_none_or(|(old, new)| old.expires_at != new.expires_at || old.slot != new.slot)
        {
            self.timed.extend(current.map(|aura| aura.id));
        }
        self.rows
            .extend(previous.into_iter().chain(current).cloned());
    }

    /// The unit's Auras before this change, from `now`.
    fn before(&self, now: &[Aura]) -> Vec<Aura> {
        let untouched = now
            .iter()
            .filter(|aura| !self.first.iter().any(|(id, _)| *id == aura.id));
        untouched
            .chain(self.first.iter().filter_map(|(_, aura)| aura.as_ref()))
            .cloned()
            .collect()
    }
}

/// The open Aura Relay Scopes of the running reducer and the units they have changed, in order.
#[derive(Default)]
pub(crate) struct RelayScopes {
    depth: u32,
    units: Vec<(u64, UnitChange)>,
}

impl RelayScopes {
    fn queue_duration(&mut self, aura: &Aura) -> bool {
        if self.depth == 0 {
            return false;
        }
        self.unit(aura.target_guid).timed.push(aura.id);
        true
    }

    fn unit(&mut self, unit_guid: u64) -> &mut UnitChange {
        let at = match self.units.iter().position(|(guid, _)| *guid == unit_guid) {
            Some(at) => at,
            None => {
                self.units.push((unit_guid, UnitChange::default()));
                self.units.len() - 1
            }
        };
        &mut self.units[at].1
    }
}

/// Runs `body` as one Aura Relay Scope: the Relay sends each changed unit's Aura packets once,
/// when the outermost open scope returns. docs/architecture.md#aura-relay gives the rule.
pub(crate) fn relay_scope<T>(ctx: &ReducerContext, body: impl FnOnce() -> T) -> T {
    OPEN.with(|open| open.aura_relay.borrow_mut().depth += 1);
    let out = body();
    let units = OPEN.with(|open| {
        let mut scopes = open.aura_relay.borrow_mut();
        scopes.depth -= 1;
        if scopes.depth == 0 {
            std::mem::take(&mut scopes.units)
        } else {
            Vec::new()
        }
    });
    for (unit_guid, change) in units {
        relay(ctx, unit_guid, &change);
    }
    out
}

/// A second application within one clock tick has the same expiry. The normal
/// row comparison cannot distinguish this from an internal timer write.
pub(crate) fn recast_duration(ctx: &ReducerContext, aura: &Aura) {
    if !is_visible(aura) || aura.expires_at.to_micros_since_unix_epoch() == i64::MAX {
        return;
    }
    if !OPEN.with(|open| open.aura_relay.borrow_mut().queue_duration(aura))
        && !super::is_world_porting(ctx, aura.target_guid)
    {
        super::send_packets_to_character(ctx, aura.target_guid, duration(ctx, aura));
    }
}

/// Takes one `game_aura` write: the Relay sends at once outside an Aura Relay Scope.
pub(crate) fn changed(ctx: &ReducerContext, previous: Option<&Aura>, current: Option<&Aura>) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Some(row) = current.or(previous) else {
        return;
    };
    // Tick deadlines and proc cooldowns have no client-visible representation.
    if previous.zip(current).is_some_and(|(old, new)| {
        old.slot == new.slot
            && old.spell_id == new.spell_id
            && old.flags == new.flags
            && old.level == new.level
            && old.expires_at == new.expires_at
            && old.amount == new.amount
            && old.stacks == new.stacks
            && old.proc_charges == new.proc_charges
            && old.eff_kind == new.eff_kind
            && old.eff_p0 == new.eff_p0
            && old.eff_p1 == new.eff_p1
            && old.modifier_mask_high == new.modifier_mask_high
    }) {
        return;
    }
    if previous.is_none() || current.is_none() {
        channel(ctx, row, current.is_none());
    }
    let unit_guid = row.target_guid;
    let mut unscoped = UnitChange::default();
    let scoped = OPEN.with(|open| {
        let mut scopes = open.aura_relay.borrow_mut();
        let scoped = scopes.depth > 0;
        let change = if scoped {
            scopes.unit(unit_guid)
        } else {
            &mut unscoped
        };
        change.record(previous, current);
        scoped
    });
    if !scoped {
        relay(ctx, unit_guid, &unscoped);
    }
}

pub(super) fn tracks_hidden(aura: &Aura) -> bool {
    aura.eff_kind == crate::spell::A_FLAG && aura.eff_p1 == 151
}

fn relay(ctx: &ReducerContext, unit_guid: u64, change: &UnitChange) {
    let auras: Vec<_> = ctx.db.game_aura().by_target().filter(unit_guid).collect();
    let before = change.before(&auras);
    fields::relay(ctx, unit_guid, &before, &auras, &change.rows);
    if change.visible {
        if let Some(packet) = sync(unit_guid, &before, &auras) {
            super::visibility::broadcast(ctx, unit_guid, packet.opcode, packet.body, false);
        }
    }
    let changed: Vec<&Aura> = change.rows.iter().collect();
    crate::spell::charm::control_auras_changed(ctx, unit_guid, &auras, &changed, || before.clone());
    // A player's observers learn changes from the acknowledgement. A fresh CREATE
    // still replays current speeds through seen().
    if lyracore_shared::guid::is_unit(unit_guid) {
        for packet in movement(ctx, unit_guid, &auras, &changed, false) {
            super::visibility::broadcast(ctx, unit_guid, packet.opcode, packet.body, true);
        }
    }
    if changed.iter().any(|aura| super::health::is_empathy(aura)) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(unit_guid) {
            super::health::send(ctx, &unit);
        }
    }
    // A pet has no World Session: its owner's pet tab shows its armor.
    if changed
        .iter()
        .any(|aura| crate::modifiers::moves_armor(aura, &auras))
    {
        let pet = ctx.db.game_world_entity().guid().find(unit_guid);
        if let Some(pet) = pet.filter(crate::creatures::pet_power::is_character_pet) {
            super::pet::sheet_changed(ctx, &pet);
        }
    }
    // The self CREATE after a world port replays these; sent now, they would precede it.
    if !super::has_world_session(ctx, unit_guid) || super::is_world_porting(ctx, unit_guid) {
        return;
    }
    if changed.iter().any(|a| tracks_hidden(a))
        && before.iter().any(tracks_hidden) != auras.iter().any(tracks_hidden)
    {
        super::logout::show_player_field_bytes(ctx, unit_guid);
    }
    let mut packets = movement(ctx, unit_guid, &auras, &changed, true);
    if changed
        .iter()
        .any(|aura| crate::spell::successful_feign(aura))
    {
        packets.push(feign_mirror(ctx, crate::spell::feign_timer(&auras)));
    }
    if changed.iter().any(|aura| {
        matches!(
            aura.eff_kind,
            A_MOD_DAMAGE_DONE_FLAT | A_MOD_DAMAGE_DONE_PCT
        )
    }) {
        let values = crate::spell::bonuses::damage_fields(ctx, unit_guid);
        let (opcode, body) = codec::build_damage_bonus_values(unit_guid, &values);
        packets.push(Packet { opcode, body });
    }
    if changed
        .iter()
        .any(|aura| matches!(aura.eff_kind, A_MOD_POWER_COST_FLAT | A_MOD_POWER_COST_PCT))
    {
        let values = crate::spell::power_cost_fields(ctx, unit_guid);
        let (opcode, body) = codec::build_power_cost_values(unit_guid, &values);
        packets.push(Packet { opcode, body });
    }
    if changed
        .iter()
        .any(|row| matches!(row.eff_kind, A_SPELLMOD_FLAT | A_SPELLMOD_PCT))
    {
        packets.extend(modifiers(&auras, &changed));
    }
    packets.extend(durations(ctx, &auras, &change.timed));
    if changed
        .iter()
        .any(|aura| crate::modifiers::moves_armor(aura, &auras))
    {
        packets.extend(armor_change(ctx, unit_guid, &before, &auras));
    }
    super::send_packets_to_character(ctx, unit_guid, packets);
}

/// One duration a slot, from the last timed change to reach it.
fn durations(ctx: &ReducerContext, auras: &[Aura], timed: &[u64]) -> Vec<Packet> {
    let mut slots: Vec<(u8, Option<Packet>)> = Vec::new();
    for aura in timed
        .iter()
        .filter_map(|id| auras.iter().find(|aura| aura.id == *id))
    {
        slots.retain(|(slot, _)| *slot != aura.slot);
        slots.push((aura.slot, duration(ctx, aura)));
    }
    slots.into_iter().filter_map(|(_, packet)| packet).collect()
}

/// The Aura packets a Character receives with its own CREATE.
pub(super) fn replay(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    entry: Option<crate::character::WorldEntry>,
) {
    let auras: Vec<_> = crate::spell::auras_on(ctx, guid).collect();
    let mut packets = movement(ctx, guid, &auras, &auras.iter().collect::<Vec<_>>(), true);
    if let Some(timer) = crate::spell::feign_timer(&auras) {
        packets.push(feign_mirror(ctx, Some(timer)));
    }
    packets.extend(modifiers(&auras, &[]));
    // SendInitialPacketsAfterAddToMap reapplies movement effects on a far
    // teleport. Existing aura timers are still ticking on this client.
    if entry != Some(crate::character::WorldEntry::WorldPort) {
        packets.extend(auras.iter().filter_map(|aura| duration(ctx, aura)));
    }
    if entry.is_none() {
        packets.extend(armor(ctx, guid, &auras));
    }
    if let Some(entity) = ctx.db.game_world_entity().guid().find(guid) {
        let ghost = entity.player_flags & lyracore_shared::constants::player_flags::GHOST != 0;
        if entity.dead && !ghost {
            let (opcode, body) = super::movement_orders::force_root(ctx, guid, guid, true);
            packets.push(Packet { opcode, body });
        }
        if ghost {
            packets.push(packet(water_walk(ctx, guid, true)));
        }
    }
    for packet in packets {
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    }
}

/// The Aura packets every other viewer receives after a unit's CREATE.
pub(super) fn seen(ctx: &ReducerContext, guid: u64) -> Vec<Packet> {
    let auras: Vec<_> = crate::spell::auras_on(ctx, guid).collect();
    movement(ctx, guid, &auras, &auras.iter().collect::<Vec<_>>(), false)
}

#[cfg(test)]
mod tests {
    use spacetimedb::Timestamp;

    use super::*;

    #[test]
    fn dispel_success_packs_victim_first_and_failure_keeps_full_caster_first() {
        let success = dispel_packet(5, 7, vec![42], true).unwrap();
        assert_eq!(success.opcode, 0x27b);
        assert_eq!(success.body, [1, 7, 1, 5, 1, 0, 0, 0, 42, 0, 0, 0]);
        let failed = dispel_packet(5, 7, vec![42, 42], false).unwrap();
        assert_eq!(failed.opcode, 0x262);
        assert_eq!(
            failed.body,
            [5, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 42, 0, 0, 0]
        );
        for success in [true, false] {
            assert!(dispel_packet(5, 7, vec![], success).is_none());
        }
    }

    /// `dev watch` keeps the thread after a panic in a function that it replaced.
    #[test]
    fn the_relay_sends_again_after_a_call_that_stopped_inside_a_scope() {
        let ctx = ReducerContext::__dummy();
        let queued =
            || OPEN.with(|open| open.aura_relay.borrow_mut().queue_duration(&row(1, 1, 0)));
        let call = std::panic::AssertUnwindSafe(|| relay_scope(&ctx, || panic!("stopped")));
        assert!(std::panic::catch_unwind(call).is_err());
        assert!(queued());
        crate::outside_writes::lyracore_forget();
        assert!(!queued());
    }

    pub(super) fn row(effect_id: u64, stacks: u8, proc_charges: u8) -> Aura {
        Aura {
            id: effect_id,
            target_guid: 42,
            caster_guid: 42,
            spell_id: 7386,
            slot: 3,
            level: 60,
            flags: 0x09,
            applied_at: Timestamp::UNIX_EPOCH,
            expires_at: Timestamp::UNIX_EPOCH,
            effect_id,
            eff_kind: 0,
            amount: 0,
            eff_p0: 0,
            eff_p0_kind: 0,
            eff_p1: 0,
            period_ms: 0,
            amount_remaining: 0,
            stacks,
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
            proc_charges,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn a_same_tick_recast_queues_duration_without_changing_fields() {
        let aura = row(1, 1, 0);
        let mut scopes = RelayScopes::default();
        assert!(!scopes.queue_duration(&aura));
        scopes.depth = 1;
        scopes
            .unit(aura.target_guid)
            .record(Some(&aura), Some(&aura));
        assert!(scopes.unit(aura.target_guid).timed.is_empty());
        assert!(scopes.queue_duration(&aura));
        assert_eq!(scopes.unit(aura.target_guid).timed, [aura.id]);
    }

    #[test]
    fn refreshing_an_unchanged_visible_aura_sends_no_field_update() {
        let aura = row(1, 1, 0);
        let mut refreshed = aura.clone();
        refreshed.expires_at = Timestamp::from_micros_since_unix_epoch(30_000_000);
        let mut change = UnitChange::default();
        change.record(Some(&aura), Some(&refreshed));
        assert_eq!(change.timed, [refreshed.id]);
        assert!(sync(42, &[aura], &[refreshed]).is_none());
    }

    #[test]
    fn the_effect_rows_of_one_aura_share_one_slot_with_the_largest_counts() {
        let slots = client_slots(&[row(1, 2, 0), row(2, 1, 3)]);
        let slots: Vec<_> = slots
            .iter()
            .map(|slot| (slot.slot, slot.spell_id, slot.stacks, slot.charges))
            .collect();
        assert_eq!(slots, [(3, 7386, 2, 3)]);
    }

    #[test]
    fn a_slot_flags_each_effect_index_its_rows_hold() {
        // Demon Skin: a cancelable armor row at index 0 and a regeneration row at index 1.
        let second = Aura {
            flags: 0x05,
            ..row(2, 1, 0)
        };
        assert_eq!(client_slots(&[row(1, 1, 0), second])[0].flags, 0x0D);
    }

    #[test]
    fn a_channelled_ground_area_keeps_the_channel_bar_when_its_last_channel_aura_ends() {
        // Hurricane's slow leaves the last enemy while its area keeps ticking.
        assert_eq!(channel_bar_change(true, None, 7, true), None);
        assert_eq!(
            channel_bar_change(true, None, 7, false),
            Some(ChannelBar::End)
        );
    }

    #[test]
    fn a_channelled_ground_area_has_already_started_the_channel_bar_for_its_auras() {
        assert_eq!(channel_bar_change(false, Some(7), 7, true), None);
        assert_eq!(
            channel_bar_change(false, Some(7), 7, false),
            Some(ChannelBar::Start)
        );
        assert_eq!(channel_bar_change(false, Some(5), 7, false), None);
    }
}
