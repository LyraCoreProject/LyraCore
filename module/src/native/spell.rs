use super::{bounded as message, game_native_player};
use crate::spell::{CastRefusalReason, SpellCastEventKind, StrikeSwingReport};
use crate::{game_spell, game_world_entity, SpellCastEvent, SpellImpactEvent};
use lyracore_protocol::{codec, messages as wow_world_messages, world::Packet};
use spacetimedb::{ReducerContext, Table};
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{
    SpellLog, SMSG_SPELLLOGEXECUTE, SMSG_SPELL_UPDATE_CHAIN_TARGETS,
};
use wow_world_messages::Guid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventAudience {
    Everyone,
    Around(u64),
    Source,
    Peers,
}

fn deliver(ctx: &ReducerContext, caster: u64, audience: EventAudience, packet: Packet) {
    match audience {
        EventAudience::Around(unit) => {
            super::visibility::broadcast(ctx, unit, packet.opcode, packet.body, false)
        }
        EventAudience::Source => {
            super::send_raw_to_character(ctx, caster, packet.opcode, packet.body);
        }
        EventAudience::Everyone | EventAudience::Peers => {
            super::visibility::broadcast(
                ctx,
                caster,
                packet.opcode,
                packet.body,
                audience == EventAudience::Peers,
            );
        }
    }
}

/// Who sends a GO row's START, CAST_RESULT and SMSG_SPELL_GO.
/// Additional SpellCastTargetsInfo fields. The resolved unit, item and
/// object still come from authoritative cast state, including redirection.
#[derive(Clone, Debug, Default, PartialEq, spacetimedb::SpacetimeType)]
pub struct CastExtras {
    pub source: Option<CastPoint>,
    pub destination: Option<CastPoint>,
    pub corpse: u64,
    pub pvp_corpse: bool,
    pub text: Option<String>,
    /// Book rank before SelectAuraRankForLevel, used only by SMSG_CAST_RESULT.
    pub requested_spell: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, spacetimedb::SpacetimeType)]
pub struct CastPoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub(super) fn set_source(
    targets: &mut lyracore_protocol::messages::vanilla::SpellCastTargets,
    (x, y, z): (f32, f32, f32),
) {
    CastExtras {
        source: Some(CastPoint { x, y, z }),
        ..Default::default()
    }
    .apply(targets);
}

impl CastExtras {
    pub(crate) fn read(
        targets: &lyracore_protocol::messages::vanilla::SpellCastTargets,
    ) -> Option<Self> {
        use lyracore_protocol::messages::vanilla::{
            SpellCastTargets_SpellCastTargetFlags_Corpse as Body, Vector3d,
        };
        let flags = &targets.target_flags;
        let point = |p: &Vector3d| {
            (p.x.is_finite() && p.y.is_finite() && p.z.is_finite()).then_some(CastPoint {
                x: p.x,
                y: p.y,
                z: p.z,
            })
        };
        let (corpse, pvp_corpse) = match flags.get_corpse() {
            Some(Body::Corpse { corpse }) => (corpse.guid(), false),
            Some(Body::PvpCorpse { pvp_corpse }) => (pvp_corpse.guid(), true),
            None => (0, false),
        };
        let value = Self {
            source: flags.get_source_location().and_then(|p| point(&p.source)),
            destination: flags
                .get_dest_location()
                .and_then(|p| point(&p.destination)),
            corpse,
            pvp_corpse,
            text: flags.get_string().map(|s| s.target_string.clone()),
            requested_spell: None,
        };
        (value != Self::default()).then_some(value)
    }

    fn apply(&self, targets: &mut lyracore_protocol::messages::vanilla::SpellCastTargets) {
        use lyracore_protocol::messages::vanilla::{
            SpellCastTargets_SpellCastTargetFlags_Corpse as Body,
            SpellCastTargets_SpellCastTargetFlags_SourceLocation as Source,
            SpellCastTargets_SpellCastTargetFlags_String as Text, Vector3d,
        };
        let mut flags = std::mem::take(&mut targets.target_flags);
        if self.corpse != 0 && flags.get_gameobject().is_none() && flags.get_unit().is_none() {
            let guid = Guid::new(self.corpse);
            flags = flags.set_corpse(if self.pvp_corpse {
                Body::PvpCorpse { pvp_corpse: guid }
            } else {
                Body::Corpse { corpse: guid }
            });
        }
        if let Some(p) = &self.source {
            flags = flags.set_source_location(Source {
                source: Vector3d {
                    x: p.x,
                    y: p.y,
                    z: p.z,
                },
            });
        }
        if let Some(text) = &self.text {
            flags = flags.set_string(Text {
                target_string: text.clone(),
            });
        }
        targets.target_flags = flags;
        if targets.target_flags.get_dest_location().is_none() {
            if let Some(p) = &self.destination {
                *targets = codec::with_destination(std::mem::take(targets), (p.x, p.y, p.z));
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum GoDelivery {
    /// The event itself.
    Pending,
    /// Timed casts need the item and destination before the launch.
    Start {
        extras: Option<CastExtras>,
        explicit_self: bool,
        item: Option<u64>,
        destination: Option<(f32, f32, f32)>,
    },
    /// An interrupted buff reports the book rank privately but broadcasts the cast rank.
    Interrupted { requested_spell: Option<u32> },
    /// The launch path delivered it separately.
    Sent,
    /// A landed heal or periodic heal tick, even when the roll rounded to zero.
    Heal,
    Strike {
        context: codec::SwingContext,
        launched: bool,
    },
}

/// vmangos `Spell::SendSpellStart` and `SendSpellGo` of an instant cast at one unit, for a cast the
/// spell engine does not run.
pub(crate) fn instant_cast(ctx: &ReducerContext, caster: u64, spell: u32, target: u64) {
    let start = ServerOpcodeMessage::SMSG_SPELL_START(Box::new(codec::build_spell_start(
        caster,
        spell,
        0,
        target,
        cast_projectile(ctx, caster, spell),
    )));
    deliver(ctx, caster, EventAudience::Everyone, message(start));
    send_spell_go(ctx, caster, spell, target);
}

/// Scripted SendSpellGo can show an effect without starting a cast.
pub(crate) fn send_spell_go(ctx: &ReducerContext, caster: u64, spell: u32, target: u64) {
    let go = ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(codec::build_spell_go(
        caster,
        spell,
        target,
        cast_projectile(ctx, caster, spell),
    )));
    deliver(ctx, caster, EventAudience::Everyone, message(go));
}

/// vmangos `MovementPacketSender::SendKnockBackToController`: the controller receives the order for its mover.
pub(crate) fn knock_back(
    ctx: &ReducerContext,
    controller: u64,
    guid: u64,
    direction: (f32, f32),
    horizontal_speed: f32,
    vertical_speed: f32,
) {
    let counter = super::movement_orders::issue(
        ctx,
        controller,
        guid,
        super::movement_orders::MovementChange::KnockBack(
            super::movement_orders::KnockBackMotion {
                cos: direction.0,
                sin: direction.1,
                horizontal: horizontal_speed,
                vertical: vertical_speed,
            },
        ),
    );
    let (opcode, body) = codec::build_move_knock_back_raw(
        guid,
        counter,
        direction,
        horizontal_speed,
        vertical_speed,
    );
    super::send_raw_to_character(ctx, controller, opcode, body);
}

fn casting_selection(victim: u64, target: u64, spell: &crate::Spell, flags: u32) -> Option<u64> {
    (target != 0
        && target != victim
        && spell.selects_unit()
        && flags & lyracore_shared::constants::creature_extra::NO_TARGET == 0)
        .then_some(target)
}

fn cast_override(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    spell: u32,
    target: u64,
) -> Option<u64> {
    use crate::game_creature_template;
    if target == 0 || target == unit.target_guid {
        return None;
    }
    let header = ctx.db.game_spell().spell_id().find(spell)?;
    let flags = ctx
        .db
        .game_creature_template()
        .entry()
        .find(unit.entry)
        .map_or(0, |t| t.extra_flags);
    casting_selection(unit.target_guid, target, &header, flags)
}

/// Spell::prepare temporarily overrides UNIT_FIELD_TARGET for explicitly aimed
/// casts. Keep the AI victim and spell recipients independent of this display.
pub(super) fn visible_target(ctx: &ReducerContext, unit: &crate::WorldEntity) -> u64 {
    if unit.unit_flags & lyracore_shared::constants::unit_flags::TAXI_FLIGHT == 0
        && crate::spell::holds_stun_aura(ctx, unit.guid)
    {
        return 0;
    }
    if unit.is_player() {
        use crate::game_melee_attack;
        let attack = ctx.db.game_melee_attack().attacker_guid().find(unit.guid);
        return super::combat::player_target(unit.target_guid, attack.as_ref());
    }
    let current = crate::spell::pending_cast(ctx, unit.guid)
        .map(|cast| (cast.spell_id, cast.target_guid))
        .or_else(|| {
            crate::spell::channel_auras(ctx, unit.guid)
                .min_by_key(|aura| aura.id)
                .map(|aura| (aura.spell_id, aura.channel_target))
        });
    let Some((spell, target)) = current else {
        return unit.target_guid;
    };
    cast_override(ctx, unit, spell, target).unwrap_or(unit.target_guid)
}

// Creature::SetCastingTarget and ClearCastingTarget dirty both halves only
// for an explicit cast that overrides the current victim.
pub(crate) fn refresh_cast_target(ctx: &ReducerContext, caster: u64, spell: u32, target: u64) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    if let Some(unit) = crate::pass::unit(ctx, caster).filter(|u| !u.is_player()) {
        if cast_override(ctx, &unit, spell, target).is_none() {
            return;
        }
        let (opcode, body) = codec::build_target_values(caster, visible_target(ctx, &unit));
        super::visibility::broadcast(ctx, caster, opcode, body, false);
    }
}

#[test]
fn timed_cast_faces_the_explicit_target_then_returns_to_the_current_victim() {
    let mut spell = crate::Spell::blank(1, "Enemy");
    spell.first_unit_target = 6;
    assert_eq!(casting_selection(17, 42, &spell, 0), Some(42));
    assert_eq!(casting_selection(19, 0, &spell, 0), None);
    assert_eq!(casting_selection(17, 17, &spell, 0), None);
}

#[test]
fn no_target_suppresses_the_casting_override_without_changing_the_victim() {
    let mut spell = crate::Spell::blank(1, "Friendly");
    spell.first_unit_target = 21;
    assert_eq!(casting_selection(1, 2, &spell, 0), Some(2));
    assert_eq!(casting_selection(1, 2, &spell, 0x20000), None);
    assert_eq!(casting_selection(0, 2, &spell, 0x20000), None);
    spell.first_unit_target = 1;
    assert_eq!(casting_selection(0, 2, &spell, 0), None);
}

pub(crate) fn cast_event(ctx: &ReducerContext, event: &SpellCastEvent, delivery: GoDelivery) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    if event.kind == SpellCastEventKind::Start as u8 && event.cast_time_ms != 0 {
        refresh_cast_target(ctx, event.caster_guid, event.spell_id, event.target_guid);
    }
    // Spell.cpp:1340-1359 keeps the parent for procs but DealHeal names
    // the child. Only project the child here, without applying a second heal.
    let child_id =
        if matches!(delivery, GoDelivery::Heal) && event.kind == SpellCastEventKind::Go as u8 {
            ctx.db
                .game_spell()
                .spell_id()
                .find(event.spell_id)
                .as_ref()
                .and_then(crate::spell::bonuses::scripted_heal_child)
        } else {
            None
        };
    let child;
    let event = if let Some(id) = child_id {
        child = SpellCastEvent {
            target_guid: event.target_guid,
            healed: event.healed,
            is_crit: event.is_crit,
            ..SpellCastEvent::signal(ctx, event.caster_guid, id, SpellCastEventKind::Go)
        };
        &child
    } else {
        event
    };
    let healer = if matches!(delivery, GoDelivery::Heal) {
        heal_source(ctx, event)
    } else {
        None
    };
    // Proc logs use the casting object's audience and its client-visible GUID.
    if event.kind == SpellCastEventKind::ProcLog as u8
        && crate::gameobject::is_gameobject_guid(event.caster_guid)
    {
        let source = super::object::client_id(ctx, event.caster_guid);
        for packet in damage_log(event, source)
            .into_iter()
            .chain(healer.map(|_| heal_log(event, source)))
        {
            super::object::broadcast(ctx, event.caster_guid, (packet.opcode, packet.body));
        }
        return;
    }
    let mut requested_spell = None;
    let (launched, context) = match delivery {
        GoDelivery::Interrupted {
            requested_spell: original,
        } => {
            requested_spell = original;
            (false, Default::default())
        }
        GoDelivery::Start {
            extras,
            item,
            destination,
            explicit_self,
        } => {
            let packet = spell_start(
                event,
                projectile(ctx, event),
                item,
                destination,
                explicit_self,
                extras.as_ref(),
            );
            return deliver(ctx, event.caster_guid, EventAudience::Everyone, packet);
        }
        GoDelivery::Pending => (false, Default::default()),
        GoDelivery::Sent | GoDelivery::Heal => (true, Default::default()),
        GoDelivery::Strike { context, launched } => (launched, context),
    };
    let launch = (!launched).then(|| go_targets(ctx, event));
    for (audience, packet) in cast_event_messages(
        event,
        healer,
        projectile(ctx, event),
        launch,
        context,
        |spell, code| {
            super::cast::failure_body(
                ctx,
                event.caster_guid,
                requested_spell.unwrap_or(spell),
                code,
            )
        },
    ) {
        deliver(ctx, event.caster_guid, audience, packet);
    }
}

/// Sends a resolving cast's START, CAST_RESULT and GO, which name `ground_point` when it has one.
/// A GO at a unit lists `units`, each with its `CAST_MISS_*` code.
/// vmangos `Spell::prepare` skips START for triggered casts.
pub(crate) fn cast_launch(
    ctx: &ReducerContext,
    launch: &SpellCastEvent,
    ground_point: Option<(f32, f32, f32)>,
    units: &[(u64, u8)],
    triggered: bool,
    reflect_result: u8,
) {
    if let Some(go) = prepare_launch(
        ctx,
        launch,
        ground_point,
        units,
        triggered,
        reflect_result,
        LaunchSelection::default(),
    ) {
        go.send(ctx);
    }
}

/// Keep the original target list and projectile even if an effect removes the victim or ammo.
pub(crate) struct PreparedGo {
    caster: u64,
    result: Option<Packet>,
    go: Packet,
}

impl PreparedGo {
    pub(crate) fn acknowledge(&mut self, ctx: &ReducerContext) {
        if let Some(result) = self.result.take() {
            deliver(ctx, self.caster, EventAudience::Source, result);
        }
    }

    pub(crate) fn send(mut self, ctx: &ReducerContext) {
        self.acknowledge(ctx);
        deliver(ctx, self.caster, EventAudience::Everyone, self.go);
    }
}

#[derive(Default, Clone)]
pub(crate) struct LaunchSelection {
    pub extras: Option<CastExtras>,
    pub item: Option<u64>,
    pub clear_item_on_go: bool,
    pub explicit_self: bool,
    pub source: Option<(f32, f32, f32)>,
    pub minion: Option<(f32, f32, f32)>,
}

// Spell::SendAllTargetsMiss replaces an invisible GO only for a nonempty all-miss list.
pub(crate) fn prepare_miss(caster: u64, spell: u32, units: &[(u64, u8)]) -> Option<PreparedGo> {
    if units.is_empty()
        || units
            .iter()
            .any(|&(_, reason)| reason == crate::spell::CAST_MISS_NONE)
    {
        return None;
    }
    Some(PreparedGo {
        caster,
        result: None,
        go: Packet {
            opcode: codec::SMSG_SPELLLOGMISS_OPCODE,
            body: codec::build_spell_log_misses(caster, spell, units),
        },
    })
}

pub(crate) fn prepare_launch(
    ctx: &ReducerContext,
    launch: &SpellCastEvent,
    ground_point: Option<(f32, f32, f32)>,
    units: &[(u64, u8)],
    triggered: bool,
    reflect_result: u8,
    selection: LaunchSelection,
) -> Option<PreparedGo> {
    if ctx.db.game_native_player().count() == 0 {
        return None;
    }
    // A spell_scripts self-cast can place a persistent area at its unit target.
    // Spell::SetTargetMap adds the destination without dropping TARGET_FLAG_UNIT.
    let anchor = (triggered && launch.spell_id == 31725 && launch.target_guid != 0)
        .then(|| ctx.db.game_world_entity().guid().find(launch.target_guid))
        .flatten();
    let go_targets = if let Some(unit) = anchor {
        GoTargets::UnitArea(crate::world::position(ctx, &unit).point())
    } else if ground_point.is_none()
        && units.is_empty()
        && matches!(go_targets(ctx, launch), GoTargets::Area)
    {
        GoTargets::Area
    } else {
        GoTargets::Units {
            results: units
                .iter()
                .map(|&(unit, miss)| (unit, cast_miss_info(miss)))
                .collect(),
            reflect_result,
            ground_point,
        }
    };
    let ammo = projectile(ctx, launch);
    let mut packets = selected_launch(launch, ammo, go_targets, triggered, selection);
    // START is independent of payment. Keep success with GO until the inventory plan commits.
    let (_, go) = packets.pop()?;
    let mut result = None;
    for (audience, packet) in packets {
        if packet.opcode == codec::SMSG_CAST_RESULT_OPCODE {
            result = Some(packet);
        } else {
            deliver(ctx, launch.caster_guid, audience, packet);
        }
    }
    Some(PreparedGo {
        caster: launch.caster_guid,
        result,
        go,
    })
}

/// Spell::SendChannelStart uses the same ordered unit list as GO, including misses.
pub(crate) fn channel_targets(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    units: &[u64],
    include_caster: bool,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let targets = units
        .iter()
        .copied()
        .filter(|&guid| ctx.db.game_world_entity().guid().find(guid).is_some());
    if let Some(packet) = chain_packet(caster, spell, targets, include_caster) {
        deliver(ctx, caster, EventAudience::Everyone, packet);
    }
}

fn chain_packet(
    caster: u64,
    spell: u32,
    units: impl Iterator<Item = u64>,
    include_caster: bool,
) -> Option<Packet> {
    let targets: Vec<_> = units
        .filter(|&guid| include_caster || guid != caster)
        .map(Guid::new)
        .collect();
    (!targets.is_empty()).then(|| {
        message(ServerOpcodeMessage::SMSG_SPELL_UPDATE_CHAIN_TARGETS(
            Box::new(SMSG_SPELL_UPDATE_CHAIN_TARGETS {
                caster: Guid::new(caster),
                spell,
                targets,
            }),
        ))
    })
}

/// A GO's target block and its hit and miss lists, as vmangos `Spell::SendSpellGo` writes them.
#[derive(Clone)]
enum GoTargets {
    /// The row's target, hit or missed by the row's own result.
    Unit,
    /// A destination and the units hit immediately are independent parts of the GO.
    Units {
        results: Vec<(u64, Option<wow_world_messages::vanilla::SpellMissInfo>)>,
        reflect_result: u8,
        ground_point: Option<(f32, f32, f32)>,
    },
    UnitArea((f32, f32, f32)),
    /// A Ground Area with no immediate unit targets.
    Area,
}

fn go_targets(ctx: &ReducerContext, event: &SpellCastEvent) -> GoTargets {
    use crate::game_spell_effect;
    let area = event.kind == SpellCastEventKind::Go as u8
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(event.spell_id)
            .any(|effect| crate::spell::ground_area::places_area(&effect));
    if area {
        GoTargets::Area
    } else {
        GoTargets::Unit
    }
}

pub(super) const HEARTHSTONE: u32 = 6948;

pub(super) fn bind_packets(innkeeper: u64, player: u64) -> [Packet; 2] {
    const BIND: u32 = 3286;
    let go = codec::build_spell_go(innkeeper, BIND, player, None);
    [
        message(ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(go))),
        item_creation_log_message(innkeeper, BIND, &[(0, HEARTHSTONE)]),
    ]
}

fn item_creation_log_message(caster: u64, spell: u32, items: &[(u8, u32)]) -> Packet {
    Packet {
        opcode: codec::SMSG_SPELLLOGEXECUTE_OPCODE,
        body: codec::build_item_creation_log(caster, spell, items),
    }
}

fn feed_pet_log_message(caster: u64, spell: u32, feed_pet_item: u32) -> Packet {
    execute_log_message(caster, spell, vec![SpellLog::FeedPet { feed_pet_item }])
}

fn execute_log_message(caster: u64, spell: u32, logs: Vec<SpellLog>) -> Packet {
    let log = SMSG_SPELLLOGEXECUTE {
        caster: Guid::new(caster),
        spell,
        logs,
    };
    message(ServerOpcodeMessage::SMSG_SPELLLOGEXECUTE(Box::new(log)))
}

pub(crate) fn feed_pet_log(ctx: &ReducerContext, caster: u64, spell: u32, item: u32) {
    if ctx.db.game_native_player().count() != 0 {
        deliver(
            ctx,
            caster,
            EventAudience::Everyone,
            feed_pet_log_message(caster, spell, item),
        );
    }
}

pub(crate) fn execute_log(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    entries: &[(u8, codec::ExecuteLog)],
) {
    if entries.is_empty() || ctx.db.game_native_player().count() == 0 {
        return;
    }
    deliver(
        ctx,
        caster,
        EventAudience::Everyone,
        Packet {
            opcode: codec::SMSG_SPELLLOGEXECUTE_OPCODE,
            body: codec::build_execute_log(caster, spell, entries),
        },
    );
}

pub(crate) fn cooldown_event(ctx: &ReducerContext, caster: u64, spell: u32) {
    let packet = message(ServerOpcodeMessage::SMSG_COOLDOWN_EVENT(Box::new(
        wow_world_messages::vanilla::SMSG_COOLDOWN_EVENT {
            id: spell,
            guid: Guid::new(caster),
        },
    )));
    deliver(ctx, caster, EventAudience::Source, packet);
}

pub(crate) fn clear_cooldown(ctx: &ReducerContext, caster: u64, spell: u32) {
    let packet = message(ServerOpcodeMessage::SMSG_CLEAR_COOLDOWN(Box::new(
        codec::build_clear_cooldown(spell, caster),
    )));
    deliver(ctx, caster, EventAudience::Source, packet);
}

pub(crate) fn spell_cooldown(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    cooldown_ms: u32,
) {
    if let Some(packet) = cooldown_message(caster_guid, spell_id, cooldown_ms) {
        deliver(ctx, caster_guid, EventAudience::Source, packet);
    }
}

pub(crate) fn school_cooldown(ctx: &ReducerContext, caster: u64, ids: Vec<u32>, duration_ms: u32) {
    deliver(
        ctx,
        caster,
        EventAudience::Source,
        school_cooldown_packet(caster, ids, duration_ms),
    );
}

fn school_cooldown_packet(caster: u64, ids: Vec<u32>, duration_ms: u32) -> Packet {
    use wow_world_messages::vanilla::{SpellCooldownStatus, SMSG_SPELL_COOLDOWN};

    let cooldown_time = std::time::Duration::from_millis(u64::from(duration_ms));
    let cooldowns = ids
        .into_iter()
        .map(|id| SpellCooldownStatus { id, cooldown_time })
        .collect();
    message(ServerOpcodeMessage::SMSG_SPELL_COOLDOWN(Box::new(
        SMSG_SPELL_COOLDOWN {
            guid: Guid::new(caster),
            cooldowns,
        },
    )))
}

fn cooldown_message(caster_guid: u64, spell_id: u32, cooldown_ms: u32) -> Option<Packet> {
    // SMSG_SPELL_GO releases pending casts. A zero-duration cooldown can leave the button stuck.
    (cooldown_ms > 0).then(|| {
        message(ServerOpcodeMessage::SMSG_SPELL_COOLDOWN(Box::new(
            codec::build_spell_cooldown(caster_guid, spell_id, cooldown_ms),
        )))
    })
}

// vmangos sets CAST_FLAG_AMMO on START and GO for every ranged-slot spell.
fn projectile(ctx: &ReducerContext, event: &SpellCastEvent) -> Option<(u32, u32)> {
    if event.kind != SpellCastEventKind::Start as u8 && event.kind != SpellCastEventKind::Go as u8 {
        return None;
    }
    cast_projectile(ctx, event.caster_guid, event.spell_id)
}

pub(super) fn cast_projectile(ctx: &ReducerContext, caster: u64, spell: u32) -> Option<(u32, u32)> {
    let attributes = ctx.db.game_spell().spell_id().find(spell)?.attributes;
    ranged_visual(attributes, || {
        crate::creatures::presentation::projectile(ctx, caster)
            .or_else(|| crate::combat::ranged_projectile(ctx, caster))
    })
}

fn ranged_visual(
    attributes: u32,
    lookup: impl FnOnce() -> Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    (attributes & crate::spell::SPELL_ATTR_USES_RANGED_SLOT != 0)
        .then(|| lookup().unwrap_or_default())
}

pub(crate) fn spell_impact(
    ctx: &ReducerContext,
    event: &SpellImpactEvent,
    split_periodic: Option<bool>,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    deliver(
        ctx,
        event.caster_guid,
        EventAudience::Everyone,
        impact_packet(event, split_periodic),
    );
}

fn impact_packet(event: &SpellImpactEvent, split_periodic: Option<bool>) -> Packet {
    let mut log = codec::build_spell_non_melee_damage_log(
        event.target_guid,
        event.caster_guid,
        event.spell_id,
        event.damage,
        event.school,
        event.is_crit,
        event.resisted,
        event.absorbed,
        event.blocked,
    );
    if let Some(periodic) = split_periodic {
        // The binding names bit 0x08 for melee. SpellDefines.h calls it SPELL_HIT_TYPE_SPLIT.
        log.hit_info = wow_world_messages::vanilla::HitInfo::EarlyCriticalHit;
        log.periodic_log = periodic;
    }
    message(ServerOpcodeMessage::SMSG_SPELLNONMELEEDAMAGELOG(Box::new(
        log,
    )))
}

fn damage_log(row: &SpellCastEvent, source: u64) -> Option<Packet> {
    (row.damage > 0 || row.absorbed > 0 || row.resisted > 0 || row.blocked_amount > 0).then(|| {
        let log = codec::build_spell_non_melee_damage_log(
            row.target_guid,
            source,
            row.spell_id,
            row.damage,
            row.school,
            row.is_crit,
            row.resisted,
            row.absorbed,
            row.blocked_amount,
        );
        message(ServerOpcodeMessage::SMSG_SPELLNONMELEEDAMAGELOG(Box::new(
            log,
        )))
    })
}

fn leech_damage_log(row: &SpellCastEvent) -> Packet {
    message(ServerOpcodeMessage::SMSG_SPELLNONMELEEDAMAGELOG(Box::new(
        codec::build_periodic_spell_non_melee_damage_log(
            row.target_guid,
            row.caster_guid,
            row.spell_id,
            row.damage,
            row.school,
            row.resisted,
            row.absorbed,
        ),
    )))
}

// SpellCaster::DealHeal logs player-involved heals. A totem's owner
// sends the heal log, but the totem still casts the spell.
fn heal_source(ctx: &ReducerContext, row: &SpellCastEvent) -> Option<u64> {
    if row.kind == SpellCastEventKind::PeriodicLog as u8
        || row.kind == SpellCastEventKind::PercentPeriodicLog as u8
    {
        return Some(row.caster_guid);
    }
    let units = ctx.db.game_world_entity();
    let caster = units.guid().find(row.caster_guid);
    if caster.as_ref().is_some_and(|unit| unit.is_player()) {
        return Some(row.caster_guid);
    }
    let target = units.guid().find(row.target_guid)?;
    if !target.is_player() {
        return None;
    }
    Some(
        caster
            .filter(|unit| unit.owner_guid != 0 && crate::combat::is_totem(ctx, unit))
            .map_or(row.caster_guid, |totem| totem.owner_guid),
    )
}

fn heal_log(row: &SpellCastEvent, source: u64) -> Packet {
    use wow_world_messages::vanilla::SMSG_SPELLHEALLOG;
    message(ServerOpcodeMessage::SMSG_SPELLHEALLOG(Box::new(
        SMSG_SPELLHEALLOG {
            victim: Guid::new(row.target_guid),
            caster: Guid::new(source),
            id: row.spell_id,
            damage: row.healed,
            critical: row.is_crit,
        },
    )))
}

fn strike_swing(row: &SpellCastEvent, context: codec::SwingContext) -> Option<Packet> {
    let reports_damage = match StrikeSwingReport::from_code(row.strike_swing_report) {
        StrikeSwingReport::None => return None,
        StrikeSwingReport::WithDamage => true,
        StrikeSwingReport::WithoutDamage => false,
    };
    Some(codec::build_queued_strike_swing(codec::QueuedStrikeSwing {
        context,
        attacker_guid: row.caster_guid,
        target_guid: row.target_guid,
        spell_id: row.spell_id,
        outcome: row.swing_hit_info,
        damage: row.damage,
        school: row.school,
        absorbed: row.absorbed,
        resisted: row.resisted,
        blocked: row.blocked_amount,
        reports_damage,
    }))
}

pub(super) fn position_interruption(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    requested: u32,
    reason: CastRefusalReason,
) {
    for (audience, packet) in interruption_messages(caster, spell, Some(reason), |_, code| {
        super::cast::failure_body(ctx, caster, requested, code)
    }) {
        deliver(ctx, caster, audience, packet);
    }
}

fn interruption_messages(
    caster: u64,
    spell: u32,
    failure: Option<CastRefusalReason>,
    report: impl FnOnce(u32, u8) -> Vec<u8>,
) -> Vec<(EventAudience, Packet)> {
    let mut out = Vec::new();
    // vmangos Spell::cancel and Spell::cast: teardown for everyone, then the caster's result.
    out.push((
        EventAudience::Everyone,
        message(ServerOpcodeMessage::SMSG_SPELL_FAILED_OTHER(Box::new(
            codec::build_spell_failed_other(caster, spell),
        ))),
    ));
    // Only a failed SMSG_CAST_RESULT releases the client's in-flight cast and its cast bar.
    if let Some(reason) = failure {
        out.push((
            EventAudience::Source,
            Packet {
                opcode: codec::SMSG_CAST_RESULT_OPCODE,
                body: report(spell, super::cast::cast_result(reason)),
            },
        ));
    }
    out
}

/// A GO row's packets; `launch` is `None` when [`cast_launch`] already sent its launch packets.
fn cast_event_messages(
    row: &SpellCastEvent,
    healer: Option<u64>,
    ammo: Option<(u32, u32)>,
    launch: Option<GoTargets>,
    context: codec::SwingContext,
    report: impl FnOnce(u32, u8) -> Vec<u8>,
) -> Vec<(EventAudience, Packet)> {
    let mut out = Vec::new();
    let kind = match row.kind {
        1 => SpellCastEventKind::Start,
        2 => SpellCastEventKind::Go,
        3 => SpellCastEventKind::Interrupt,
        4 => SpellCastEventKind::Pushback,
        5 => SpellCastEventKind::ProcLog,
        6 => SpellCastEventKind::PeriodicLog,
        7 => SpellCastEventKind::LeechLog,
        8 => SpellCastEventKind::LeechHealLog,
        9 => SpellCastEventKind::PercentPeriodicLog,
        _ => return out,
    };
    if kind == SpellCastEventKind::Interrupt {
        return interruption_messages(
            row.caster_guid,
            row.spell_id,
            CastRefusalReason::from_failure_code(row.failure_reason),
            report,
        );
    }
    if kind == SpellCastEventKind::Pushback {
        let m = codec::build_spell_delayed(row.caster_guid, row.delay_ms);
        out.push((
            EventAudience::Source,
            message(ServerOpcodeMessage::SMSG_SPELL_DELAYED(Box::new(m))),
        ));
        return out;
    }
    if kind == SpellCastEventKind::ProcLog {
        out.extend(
            damage_log(row, row.caster_guid).map(|packet| (EventAudience::Everyone, packet)),
        );
        out.extend(healer.map(|source| (EventAudience::Around(source), heal_log(row, source))));
        return out;
    }
    if matches!(
        kind,
        SpellCastEventKind::PeriodicLog | SpellCastEventKind::PercentPeriodicLog
    ) {
        let percent_of_max = kind == SpellCastEventKind::PercentPeriodicLog;
        out.extend(
            periodic_log_outbound(row, percent_of_max, healer.is_some())
                .map(|out| (EventAudience::Around(row.target_guid), out)),
        );
        return out;
    }
    if kind == SpellCastEventKind::LeechLog {
        out.push((EventAudience::Everyone, leech_damage_log(row)));
        return out;
    }
    if kind == SpellCastEventKind::LeechHealLog {
        out.push((EventAudience::Everyone, heal_log(row, row.caster_guid)));
        return out;
    }
    if kind == SpellCastEventKind::Start {
        out.push((
            EventAudience::Everyone,
            spell_start(row, ammo, None, None, false, None),
        ));
        return out;
    }
    if let Some(go_targets) = launch {
        out.extend(launch_messages(row, ammo, go_targets, false, None));
    }
    // vmangos sends a queued strike's swing after its GO and before its damage log.
    out.extend(strike_swing(row, context).map(|packet| (EventAudience::Everyone, packet)));
    out.extend(damage_log(row, row.caster_guid).map(|packet| (EventAudience::Everyone, packet)));
    out.extend(healer.map(|source| (EventAudience::Around(source), heal_log(row, source))));

    if row.energized > 0 {
        out.push((
            EventAudience::Everyone,
            energize_packet(
                row.caster_guid,
                row.target_guid,
                row.spell_id,
                row.power_type,
                row.energized,
            ),
        ));
    }

    // Player::AddCooldown records ordinary recovery server-side. The client starts
    // its timer from SPELL_GO. Explicit cooldowns and cooldown events have separate senders.
    out
}

pub(crate) fn play_visual(ctx: &ReducerContext, caster: u64, kit: u32) {
    let visual = wow_world_messages::vanilla::SMSG_PLAY_SPELL_VISUAL {
        guid: Guid::new(caster),
        spell_art_kit: kit,
    };
    deliver(
        ctx,
        caster,
        EventAudience::Everyone,
        message(ServerOpcodeMessage::SMSG_PLAY_SPELL_VISUAL(Box::new(
            visual,
        ))),
    );
}

fn instant_kill_packet(target: u64, spell: u32) -> Packet {
    let mut body = target.to_le_bytes().to_vec();
    body.extend_from_slice(&spell.to_le_bytes());
    Packet {
        opcode: 0x032f,
        body,
    }
}

pub(crate) fn instant_kill(ctx: &ReducerContext, caster: u64, target: u64, spell: u32) {
    deliver(
        ctx,
        caster,
        EventAudience::Everyone,
        instant_kill_packet(target, spell),
    );
}

pub(crate) fn fizzle(ctx: &ReducerContext, caster: u64, spell: u32) {
    deliver(
        ctx,
        caster,
        EventAudience::Source,
        Packet {
            opcode: codec::SMSG_CAST_RESULT_OPCODE,
            body: super::cast::failure_body(ctx, caster, spell, codec::cast_failure::FIZZLE),
        },
    );
}

fn energize_packet(caster: u64, target: u64, spell: u32, power: u8, amount: u32) -> Packet {
    Packet {
        opcode: codec::SMSG_SPELLENERGIZELOG_OPCODE,
        body: codec::build_spell_energize_log(target, caster, spell, power, amount),
    }
}

pub(crate) fn energize_at_impact(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    spell: u32,
    power: u8,
    amount: u32,
) {
    deliver(
        ctx,
        caster,
        EventAudience::Everyone,
        energize_packet(caster, target, spell, power, amount),
    );
}

// Spell::SendSpellStart and SendSpellGo put the casting item before the unit GUID.
// The generated vanilla encoder writes a corpse last. SpellCastTargetsInfo.cpp
// writes it before the optional item, coordinates and string, after the mask.
fn corpse_order(
    targets: &wow_world_messages::vanilla::SpellCastTargets,
    ammo: bool,
) -> Option<(usize, usize)> {
    use wow_world_messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Corpse as Body;
    let f = &targets.target_flags;
    let id = match f.get_corpse()? {
        Body::Corpse { corpse } => corpse.guid(),
        Body::PvpCorpse { pvp_corpse } => pvp_corpse.guid(),
    };
    let length = 1 + id.to_le_bytes().iter().filter(|&&b| b != 0).count();
    Some((length, if ammo { 8 } else { 0 }))
}
fn order_target(mut packet: Packet, order: Option<(usize, usize)>, after_guids: usize) -> Packet {
    if let Some((length, ammo)) = order {
        let b = &mut packet.body;
        let second = 1 + b[0].count_ones() as usize;
        let first = second + 1 + b[second].count_ones() as usize + after_guids + 2;
        let end = b.len() - ammo;
        b[first..end].rotate_right(length);
    }
    packet
}

fn spell_start(
    row: &SpellCastEvent,
    ammo: Option<(u32, u32)>,
    cast_item: Option<u64>,
    destination: Option<(f32, f32, f32)>,
    explicit_self: bool,
    extras: Option<&CastExtras>,
) -> Packet {
    let mut start = codec::build_spell_start(
        row.caster_guid,
        row.spell_id,
        row.cast_time_ms,
        row.target_guid,
        ammo,
    );
    if explicit_self && row.target_guid == row.caster_guid {
        start.targets = codec::explicit_unit_targets(row.caster_guid);
    }
    if let Some(point) = destination {
        start.targets = codec::with_destination(start.targets, point);
    }
    if let Some(extra) = extras {
        extra.apply(&mut start.targets);
    }
    if let Some(item) = cast_item {
        start.cast_item = Guid::new(item);
    }
    let order = corpse_order(&start.targets, ammo.is_some());
    order_target(
        message(ServerOpcodeMessage::SMSG_SPELL_START(Box::new(start))),
        order,
        10,
    )
}

fn launch_messages(
    row: &SpellCastEvent,
    ammo: Option<(u32, u32)>,
    go_targets: GoTargets,
    triggered: bool,
    cast_item: Option<u64>,
) -> Vec<(EventAudience, Packet)> {
    selected_launch(
        row,
        ammo,
        go_targets,
        triggered,
        LaunchSelection {
            item: cast_item,
            ..Default::default()
        },
    )
}

fn selected_launch(
    row: &SpellCastEvent,
    ammo: Option<(u32, u32)>,
    go_targets: GoTargets,
    triggered: bool,
    selection: LaunchSelection,
) -> Vec<(EventAudience, Packet)> {
    let cast_item = selection.item;
    let mut out = Vec::new();
    // A client-initiated cast's own handler already sent its caster START.
    let start_audience = if row.client_initiated {
        EventAudience::Peers
    } else {
        EventAudience::Everyone
    };
    if !row.is_completion && !triggered {
        let destination = match &go_targets {
            GoTargets::Units { ground_point, .. } => *ground_point,
            _ => None,
        };
        out.push((
            start_audience,
            spell_start(
                row,
                ammo,
                cast_item,
                destination,
                selection.explicit_self,
                selection.extras.as_ref(),
            ),
        ));
    }
    if !triggered {
        out.push((
            EventAudience::Source,
            Packet {
                opcode: codec::SMSG_CAST_RESULT_OPCODE,
                body: codec::build_cast_result_ok(
                    selection
                        .extras
                        .as_ref()
                        .and_then(|e| e.requested_spell)
                        .unwrap_or(row.spell_id),
                ),
            },
        ));
    }
    // vmangos Spell::SendSpellGo: one GO, with its hit and miss lists, to the caster and observers.
    let reflect_result = match &go_targets {
        GoTargets::Units { reflect_result, .. } => *reflect_result,
        _ => crate::spell::CAST_MISS_NONE,
    };
    // SpellCaster::CastSpell(Unit*) selects even the caster explicitly. A client
    // self-cast uses TARGET_FLAG_SELF. The settled hit list is independent.
    let selected_self = triggered
        && row.target_guid != 0
        && row.target_guid == row.caster_guid
        && matches!(
            go_targets,
            GoTargets::Unit
                | GoTargets::Units {
                    ground_point: None,
                    ..
                }
        );
    let dest = match &go_targets {
        GoTargets::Units { ground_point, .. } => *ground_point,
        _ => None,
    };
    let mut go = spell_go(row, ammo, go_targets);
    if selected_self || (selection.explicit_self && row.target_guid == row.caster_guid) {
        go.targets = codec::explicit_unit_targets(row.caster_guid);
        if let Some(point) = dest {
            go.targets = codec::with_destination(go.targets, point);
        }
    }
    if let Some(extra) = selection.extras {
        extra.apply(&mut go.targets);
    }
    if let Some(point) = selection.source {
        set_source(&mut go.targets, point);
    }
    if let Some(point) = selection.minion {
        go.targets = codec::with_destination(go.targets, point);
    }
    // Spell.cpp:4511,4545,5117 reads the item independently for START and GO.
    if let Some(item) = cast_item.filter(|_| !selection.clear_item_on_go) {
        go.cast_item = Guid::new(item);
    }
    out.push((EventAudience::Everyone, go_packet(go, reflect_result)));
    out
}

// The generated vanilla SpellMiss omits the result byte that SpellGo::Write
// appends to each REFLECT. Insert from the back to preserve all earlier offsets.
pub(super) fn go_packet(
    go: wow_world_messages::vanilla::SMSG_SPELL_GO,
    reflect_result: u8,
) -> Packet {
    let reflected: Vec<_> = go
        .misses
        .iter()
        .enumerate()
        .filter(|(_, miss)| miss.miss_info == wow_world_messages::vanilla::SpellMissInfo::Reflect)
        .map(|(index, _)| index)
        .collect();
    let hits = go.hits.len();
    let order = corpse_order(&go.targets, go.flags.get_ammo().is_some());
    let fields = 8 + 8 * hits + 9 * go.misses.len() + reflected.len();
    let mut packet = message(ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(go)));
    if !reflected.is_empty() {
        let body = &mut packet.body;
        // Two packed GUIDs, spell, flags, hit count, hits, miss count.
        let caster = 1 + body[0].count_ones() as usize;
        let misses = caster + 1 + body[caster].count_ones() as usize + 4 + 2 + 1 + hits * 8 + 1;
        for index in reflected.into_iter().rev() {
            body.insert(misses + (index + 1) * 9, reflect_result);
        }
    }
    order_target(packet, order, fields)
}

fn spell_go(
    row: &SpellCastEvent,
    ammo: Option<(u32, u32)>,
    go_targets: GoTargets,
) -> wow_world_messages::vanilla::SMSG_SPELL_GO {
    let (caster, spell) = (row.caster_guid, row.spell_id);
    match go_targets {
        GoTargets::Area => codec::build_spell_go_units(caster, spell, 0, ammo, &[]),
        GoTargets::UnitArea(point) => {
            use wow_world_messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Unit;
            let mut go = codec::build_spell_go_dest(caster, spell, point);
            go.targets.target_flags =
                go.targets
                    .target_flags
                    .set_unit(SpellCastTargets_SpellCastTargetFlags_Unit {
                        unit_target: Guid::new(row.target_guid),
                    });
            go
        }
        GoTargets::Unit => {
            let swing_miss = (row.is_completion && row.damage == 0)
                .then(|| swing_miss_info(row.swing_hit_info))
                .flatten();
            let miss = cast_miss_info(row.miss_info).or(swing_miss);
            codec::build_spell_go_outcome(caster, spell, row.target_guid, ammo, miss)
        }
        GoTargets::Units {
            results,
            ground_point,
            ..
        } => {
            let mut go =
                codec::build_spell_go_units(caster, spell, row.target_guid, ammo, &results);
            // WriteSpellGoTargets appends the selected GameObject after unit hits.
            if lyracore_shared::guid::is_gameobject(row.target_guid)
                && go.hits.len() < u8::MAX as usize
                && !go.hits.contains(&Guid::new(row.target_guid))
            {
                go.hits.push(Guid::new(row.target_guid));
            }
            if let Some(point) = ground_point {
                go.targets = codec::with_destination(go.targets, point);
            }
            go
        }
    }
}

/// The SMSG_SPELL_GO miss for an `AttackOutcome::wire` code that deals no damage.
pub(super) fn swing_miss_info(hit_info: u8) -> Option<wow_world_messages::vanilla::SpellMissInfo> {
    use wow_world_messages::vanilla::SpellMissInfo;
    match hit_info {
        2 => Some(SpellMissInfo::Miss),
        3 => Some(SpellMissInfo::Dodge),
        4 => Some(SpellMissInfo::Parry),
        8 => Some(SpellMissInfo::Immune),
        9 => Some(SpellMissInfo::Evade),
        10 => Some(SpellMissInfo::Resist),
        _ => None,
    }
}

pub(super) fn cast_miss_info(code: u8) -> Option<wow_world_messages::vanilla::SpellMissInfo> {
    use crate::spell::{
        CAST_MISS_BLOCK, CAST_MISS_DODGE, CAST_MISS_EVADE, CAST_MISS_IMMUNE, CAST_MISS_IMMUNE2,
        CAST_MISS_MISS, CAST_MISS_PARRY, CAST_MISS_REFLECT, CAST_MISS_RESIST,
    };
    use wow_world_messages::vanilla::SpellMissInfo;
    match code {
        CAST_MISS_MISS => Some(SpellMissInfo::Miss),
        CAST_MISS_RESIST => Some(SpellMissInfo::Resist),
        CAST_MISS_DODGE => Some(SpellMissInfo::Dodge),
        CAST_MISS_EVADE => Some(SpellMissInfo::Evade),
        CAST_MISS_PARRY => Some(SpellMissInfo::Parry),
        CAST_MISS_BLOCK => Some(SpellMissInfo::Block),
        CAST_MISS_IMMUNE => Some(SpellMissInfo::Immune),
        CAST_MISS_IMMUNE2 => Some(SpellMissInfo::Immune2),
        CAST_MISS_REFLECT => Some(SpellMissInfo::Reflect),
        _ => None,
    }
}

/// vmangos Unit::SendPeriodicAuraLog sends the amount drained even on an empty pool.
pub(crate) fn mana_leech(
    ctx: &ReducerContext,
    aura: &crate::Aura,
    power_type: u8,
    drained: u32,
    multiplier: f32,
) {
    let tick = codec::PeriodicTick::ManaLeech {
        power_type,
        drained,
        multiplier_bits: multiplier.to_bits(),
    };
    super::visibility::broadcast(
        ctx,
        aura.target_guid,
        codec::SMSG_PERIODICAURALOG_OPCODE,
        codec::build_periodic_aura_log(aura.target_guid, aura.caster_guid, aura.spell_id, tick),
        false,
    );
}

fn periodic_log_outbound(row: &SpellCastEvent, percent_of_max: bool, heal: bool) -> Option<Packet> {
    let tick = if heal {
        codec::PeriodicTick::Heal {
            amount: row.healed,
            percent_of_max,
        }
    } else if row.energized > 0 {
        codec::PeriodicTick::Energize {
            power_type: row.power_type,
            amount: row.energized,
            percent_of_max,
        }
    } else if row.damage > 0 || row.absorbed > 0 || row.resisted > 0 {
        codec::PeriodicTick::Damage {
            damage: row.damage,
            school: row.school,
            absorbed: row.absorbed,
            resisted: row.resisted,
        }
    } else {
        return None;
    };
    Some(Packet {
        opcode: codec::SMSG_PERIODICAURALOG_OPCODE,
        body: codec::build_periodic_aura_log(row.target_guid, row.caster_guid, row.spell_id, tick),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event_packets(
        row: &SpellCastEvent,
        ammo: Option<(u32, u32)>,
        launch: Option<GoTargets>,
        context: codec::SwingContext,
    ) -> Vec<(EventAudience, Packet)> {
        cast_event_messages(
            row,
            (row.healed > 0).then_some(row.caster_guid),
            ammo,
            launch,
            context,
            codec::build_cast_result_failed,
        )
    }

    #[test]
    fn ranged_slot_always_writes_both_projectile_words() {
        let ranged = crate::spell::SPELL_ATTR_USES_RANGED_SLOT;
        assert_eq!(ranged_visual(0, || panic!()), None);
        assert_eq!(ranged_visual(ranged, || None), Some((0, 0)));
        assert_eq!(ranged_visual(ranged, || Some((0, 26))), Some((0, 26)));
        let packets = launch_messages(&event(), Some((0, 0)), GoTargets::Area, false, None);
        for (index, flags) in [(0, 0x22u16), (2, 0x120)] {
            let body = &packets[index].1.body;
            assert_eq!(&body[8..10], &flags.to_le_bytes());
            assert_eq!(&body[body.len() - 8..], &[0; 8]);
        }
    }

    #[test]
    fn pushback_reports_the_full_guid_and_delay_only_to_the_caster() {
        let mut row = event();
        row.kind = SpellCastEventKind::Pushback as u8;
        for delay in [0u32, 800] {
            row.delay_ms = delay;
            let packets = event_packets(&row, None, None, Default::default());
            let [(EventAudience::Source, packet)] = packets.as_slice() else {
                panic!("expected one private delay")
            };
            assert_eq!(packet.opcode, 0x01e2);
            assert_eq!(
                packet.body,
                [&row.caster_guid.to_le_bytes()[..], &delay.to_le_bytes()].concat()
            );
        }
    }

    #[test]
    fn observers_see_the_same_destination_on_start_and_go() {
        let mut row = event();
        row.client_initiated = true;
        row.target_guid = 2;
        let targets = GoTargets::Units {
            results: vec![],
            reflect_result: 0,
            ground_point: Some((1., 2., 3.)),
        };
        let packets = launch_messages(&row, None, targets, false, None);
        let [(EventAudience::Peers, start), (EventAudience::Source, result), (EventAudience::Everyone, go)] =
            packets.as_slice()
        else {
            panic!("missing launch")
        };
        assert_eq!(result.opcode, codec::SMSG_CAST_RESULT_OPCODE);
        assert_eq!(&start.body[14..18], &[0x42, 0, 1, 2]);
        assert_eq!(&start.body[14..], &go.body[12..]);
        assert_eq!(start.body.len(), 30);
    }

    #[test]
    fn channel_targets_use_full_guids_in_cast_order_and_skip_an_empty_list() {
        let caster = 0x1234_5678_9abc_def0u64;
        let targets = [0xf130_0017_f000_0001u64, 7];
        let packet = chain_packet(
            caster,
            15407,
            [targets[0], caster, targets[1]].into_iter(),
            false,
        )
        .unwrap();
        assert_eq!(packet.opcode, 0x0330);
        let mut body = caster.to_le_bytes().to_vec();
        body.extend(15407u32.to_le_bytes());
        body.extend(2u32.to_le_bytes());
        for target in targets {
            body.extend(target.to_le_bytes());
        }
        assert_eq!(packet.body, body);
        assert!(chain_packet(caster, 15407, [caster].into_iter(), false).is_none());
        let item = chain_packet(caster, 15407, [caster].into_iter(), true).unwrap();
        assert_eq!(&item.body[16..], &caster.to_le_bytes());
    }

    #[test]
    fn school_lockout_sends_one_duration_per_spell_after_the_full_guid() {
        let caster = 0x1234_5678_9abc_def0u64;
        let mut body = caster.to_le_bytes().to_vec();
        assert_eq!(school_cooldown_packet(caster, vec![], 5000).body, body);
        let ids = vec![133, 143, 145];
        for id in &ids {
            body.extend(u32::to_le_bytes(*id));
            body.extend(5000u32.to_le_bytes());
        }
        let packet = school_cooldown_packet(caster, ids, 5000);
        assert_eq!(packet.opcode, 0x0134);
        assert_eq!(packet.body, body);
    }

    #[test]
    fn demonic_sacrifice_logs_the_full_victim_guid_then_the_spell() {
        let packet = instant_kill_packet(0xf140000012345678, 18788);
        assert_eq!(packet.opcode, 815);
        assert_eq!(
            packet.body,
            [0x78, 0x56, 0x34, 0x12, 0, 0, 0x40, 0xf1, 0x64, 0x49, 0, 0]
        );
    }

    fn event() -> SpellCastEvent {
        SpellCastEvent {
            id: 0,
            caster_guid: 1,
            spell_id: 12544,
            created_at: spacetimedb::Timestamp::UNIX_EPOCH,
            target_guid: 1,
            cast_time_ms: 0,
            is_completion: false,
            damage: 0,
            school: 0,
            is_crit: false,
            resisted: 0,
            absorbed: 0,
            is_interrupted: false,
            cooldown_ms: 10000,
            delay_ms: 0,
            healed: 0,
            is_proc_log: false,
            swing_hit_info: 0,
            client_initiated: false,
            map_id: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            failure_reason: 0,
            kind: SpellCastEventKind::Go as u8,
            miss_info: 0,
            energized: 0,
            power_type: 0,
            blocked_amount: 0,
            strike_swing_report: 0,
        }
    }

    #[test]
    fn zero_damage_still_logs_absorption_and_resistance() {
        let mut row = event();
        row.kind = SpellCastEventKind::ProcLog as u8;
        assert!(event_packets(&row, None, Some(GoTargets::Unit), Default::default()).is_empty());
        for (damage, absorbed, resisted) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
            row.damage = damage;
            row.absorbed = absorbed;
            row.resisted = resisted;
            let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0].1.opcode, 0x0250);
            assert!(matches!(packets[0].0, EventAudience::Everyone));
        }
    }

    #[test]
    fn sacrifice_transfers_set_split_and_inherit_the_original_tick_marker() {
        let hit = SpellImpactEvent {
            id: 0,
            caster_guid: 1,
            target_guid: 2,
            spell_id: 6940,
            created_at: spacetimedb::Timestamp::UNIX_EPOCH,
            damage: 17,
            school: 0,
            is_crit: false,
            resisted: 0,
            absorbed: 0,
            map_id: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            blocked: 0,
        };
        for (origin, periodic, flags) in [(None, 0, 0u32), (Some(false), 0, 8), (Some(true), 1, 8)]
        {
            let packet = impact_packet(&hit, origin);
            assert_eq!(packet.opcode, 0x0250);
            assert_eq!(packet.body[21], periodic);
            assert_eq!(&packet.body[27..31], &flags.to_le_bytes());
        }
    }

    #[test]
    fn a_leech_tick_logs_its_damage_on_the_target_and_its_heal_on_the_caster() {
        const DRAINED: u64 = 9;
        const CASTER: u64 = 1;
        let mut damage = event();
        damage.kind = SpellCastEventKind::LeechLog as u8;
        damage.caster_guid = CASTER;
        damage.target_guid = DRAINED;
        damage.damage = 30;
        let packets = event_packets(&damage, None, None, Default::default());
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].1.opcode, 0x0250, "SMSG_SPELLNONMELEEDAMAGELOG");
        // Packed target and attacker guids, spell, damage, school, absorbed, resisted, periodic.
        assert_eq!(
            &packets[0].1.body[..4],
            &[1, DRAINED as u8, 1, CASTER as u8]
        );
        assert_eq!(packets[0].1.body[21], 1, "the periodic flag");

        let mut heal = event();
        heal.kind = SpellCastEventKind::LeechHealLog as u8;
        heal.caster_guid = CASTER;
        heal.target_guid = CASTER;
        heal.healed = 0;
        let packets = event_packets(&heal, None, None, Default::default());
        assert_eq!(packets.len(), 1, "a heal of 0 is logged too");
        assert_eq!(packets[0].1.opcode, 0x0150, "SMSG_SPELLHEALLOG");
        assert_eq!(&packets[0].1.body[..4], &[1, CASTER as u8, 1, CASTER as u8]);
    }

    #[test]
    fn periodic_logs_follow_the_aura_target_for_observers() {
        let mut row = event();
        row.kind = SpellCastEventKind::PeriodicLog as u8;
        row.target_guid = 9;
        for (damage, healed, energized) in [(5, 0, 0), (0, 4, 0), (0, 0, 6)] {
            row.damage = damage;
            row.healed = healed;
            row.energized = energized;
            let packets = event_packets(&row, None, None, Default::default());
            assert_eq!(packets.len(), 1);
            assert!(matches!(packets[0].0, EventAudience::Around(9)));
            assert_eq!(packets[0].1.opcode, codec::SMSG_PERIODICAURALOG_OPCODE);
        }
    }

    #[test]
    fn zero_rolls_keep_their_direct_and_periodic_heal_packets() {
        let mut row = event();
        for (kind, opcode) in [
            (SpellCastEventKind::Go, 336),
            (
                SpellCastEventKind::PeriodicLog,
                codec::SMSG_PERIODICAURALOG_OPCODE,
            ),
        ] {
            row.kind = kind as u8;
            let packets = cast_event_messages(
                &row,
                Some(row.caster_guid),
                None,
                None,
                Default::default(),
                codec::build_cast_result_failed,
            );
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0].1.opcode, opcode);
            assert!(packets[0].1.body.ends_with(&[0; 4]));
            assert!(event_packets(&row, None, None, Default::default()).is_empty());
        }
    }

    #[test]
    fn a_totem_heal_names_its_owner_without_changing_the_cast() {
        let mut row = event();
        row.caster_guid = lyracore_shared::guid::creature(1, 2);
        row.target_guid = 7;
        row.healed = 193;
        row.is_crit = true;
        let packets = cast_event_messages(
            &row,
            Some(9),
            None,
            None,
            Default::default(),
            codec::build_cast_result_failed,
        );
        let logs: Vec<_> = packets.iter().filter(|(_, p)| p.opcode == 336).collect();
        assert_eq!(logs.len(), 1);
        assert!(matches!(logs[0].0, EventAudience::Around(9)));
        assert_eq!(&logs[0].1.body[..4], &[1, 7, 1, 9]);
        assert_eq!(&logs[0].1.body[8..], &[193, 0, 0, 0, 1]);
        assert!(cast_event_messages(
            &row,
            None,
            None,
            None,
            Default::default(),
            codec::build_cast_result_failed
        )
        .iter()
        .all(|(_, p)| p.opcode != 336));
    }

    #[test]
    fn a_log_for_a_further_unit_a_cast_healed_sends_its_heal_log() {
        let mut row = event();
        row.kind = SpellCastEventKind::ProcLog as u8;
        row.target_guid = 9;
        row.healed = 120;
        let opcodes: Vec<_> = event_packets(&row, None, None, Default::default())
            .iter()
            .map(|(_, packet)| packet.opcode)
            .collect();
        assert_eq!(opcodes, [0x0150], "SMSG_SPELLHEALLOG");
    }

    #[test]
    fn a_fully_blocked_queued_strike_sends_go_then_its_swing_then_its_damage_log() {
        let mut row = event();
        row.spell_id = 78;
        row.target_guid = 2;
        row.is_completion = true;
        row.cooldown_ms = 0;
        row.blocked_amount = 14;
        row.strike_swing_report = StrikeSwingReport::WithoutDamage as u8;
        let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
        let opcodes: Vec<_> = packets.iter().map(|(_, packet)| packet.opcode).collect();
        assert_eq!(
            opcodes,
            [codec::SMSG_CAST_RESULT_OPCODE, 0x0132, 0x014a, 0x0250]
        );
        assert!(packets[1..]
            .iter()
            .all(|(audience, _)| matches!(audience, EventAudience::Everyone)));
    }

    #[test]
    fn an_immune_queued_strike_reports_the_victim_state_even_without_damage() {
        let mut row = event();
        row.spell_id = 78;
        row.target_guid = 2;
        row.is_completion = true;
        row.cooldown_ms = 0;
        row.swing_hit_info = 8;
        for report in [
            StrikeSwingReport::WithDamage,
            StrikeSwingReport::WithoutDamage,
        ] {
            row.strike_swing_report = report as u8;
            let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
            let opcodes: Vec<_> = packets.iter().map(|(_, packet)| packet.opcode).collect();
            assert_eq!(opcodes, [codec::SMSG_CAST_RESULT_OPCODE, 0x0132, 0x014a]);
            // The four trailing words are victim state, attacker state, spell and block.
            let body = &packets[2].1.body;
            assert_eq!(&body[body.len() - 16..body.len() - 12], &7u32.to_le_bytes());
        }
    }

    #[test]
    fn a_dodged_queued_strike_sends_its_swing_without_a_damage_log() {
        let mut row = event();
        row.spell_id = 78;
        row.target_guid = 2;
        row.is_completion = true;
        row.cooldown_ms = 0;
        row.swing_hit_info = 3;
        row.strike_swing_report = StrikeSwingReport::WithoutDamage as u8;
        let opcodes: Vec<_> = event_packets(&row, None, Some(GoTargets::Unit), Default::default())
            .iter()
            .map(|(_, packet)| packet.opcode)
            .collect();
        assert_eq!(opcodes, [codec::SMSG_CAST_RESULT_OPCODE, 0x0132, 0x014a]);
    }

    #[test]
    fn sprint_starts_recovery_from_spell_go_without_a_cooldown_packet() {
        let mut row = event();
        row.spell_id = 2983;
        row.cooldown_ms = 300_000;
        row.client_initiated = true;
        let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
        assert!(packets.iter().any(|(audience, packet)| matches!(
            audience,
            EventAudience::Everyone
        ) && packet.opcode == 0x0132));
        assert!(packets.iter().all(|(_, packet)| packet.opcode != 0x0134));
    }

    #[test]
    fn object_openers_keep_only_independent_unit_hits_before_the_object() {
        let mut row = event();
        // World effect 59 targets the object alone. Profession spells also
        // have effect 118, which selects the player independently.
        for spell in [12304, 13484, 17432, 2366, 10248] {
            row.spell_id = spell;
            row.target_guid = 0xf110_0000_0000_0001;
            let gathers = matches!(spell, 2366 | 10248);
            let packets = launch_messages(
                &row,
                None,
                GoTargets::Units {
                    results: if gathers {
                        vec![(row.caster_guid, None)]
                    } else {
                        vec![]
                    },
                    reflect_result: 0,
                    ground_point: None,
                },
                false,
                (!gathers).then_some(0x4000_0000_0000_0021),
            );
            let (_, go) = packets.last().unwrap();
            let target = [0, 8, 0xc1, 1, 0x10, 0xf1];
            let mut hit = vec![if gathers { 2 } else { 1 }];
            if gathers {
                hit.extend(row.caster_guid.to_le_bytes());
            }
            hit.extend(row.target_guid.to_le_bytes());
            hit.push(0);
            hit.extend(target);
            assert!(go.body.ends_with(&hit));
            assert!(packets[0].1.body.ends_with(&target));
        }
    }

    #[test]
    fn corpse_source_destination_and_text_survive_both_launch_packets() {
        let row = event();
        let extra = CastExtras {
            corpse: 9,
            pvp_corpse: true,
            source: Some(CastPoint {
                x: 1.,
                y: 2.,
                z: 3.,
            }),
            destination: Some(CastPoint {
                x: 4.,
                y: 5.,
                z: 6.,
            }),
            text: Some("test".into()),
            requested_spell: None,
        };
        let mut targets = wow_world_messages::vanilla::SpellCastTargets::default();
        extra.apply(&mut targets);
        assert_eq!(CastExtras::read(&targets), Some(extra.clone()));
        let packets = selected_launch(
            &row,
            None,
            GoTargets::Unit,
            false,
            LaunchSelection {
                extras: Some(extra),
                ..Default::default()
            },
        );
        let mut suffix = vec![0x60, 0x22, 1, 9];
        for n in 1..=6 {
            suffix.extend((n as f32).to_le_bytes());
        }
        suffix.extend(b"test\0");
        for i in [0, 2] {
            assert!(
                packets[i].1.body.ends_with(&suffix),
                "{:?}",
                packets[i].1.body
            );
        }
    }

    #[test]
    fn roar_generates_its_source_only_on_launch() {
        let mut row = event();
        row.spell_id = 18431;
        let packets = selected_launch(
            &row,
            None,
            GoTargets::Unit,
            false,
            LaunchSelection {
                source: Some((1., 2., 3.)),
                ..Default::default()
            },
        );
        let mut suffix = 32u16.to_le_bytes().to_vec();
        for v in [1f32, 2., 3.] {
            suffix.extend(v.to_le_bytes());
        }
        assert!(packets[0].1.body.ends_with(&[0, 0]));
        assert!(packets.last().unwrap().1.body.ends_with(&suffix));
    }

    #[test]
    fn explicit_self_keeps_the_unit_bit_on_both_packets() {
        let row = event();
        for explicit_self in [true, false] {
            let packets = selected_launch(
                &row,
                None,
                GoTargets::Unit,
                false,
                LaunchSelection {
                    explicit_self,
                    ..Default::default()
                },
            );
            let suffix: &[u8] = if explicit_self {
                &[2, 0, 1, 1]
            } else {
                &[0, 0]
            };
            assert!(packets.first().unwrap().1.body.ends_with(suffix));
            assert!(packets.last().unwrap().1.body.ends_with(suffix));
        }
    }

    #[test]
    fn automatic_rank_selection_changes_only_the_private_result_id() {
        let row = event();
        let selected = launch_messages(&row, None, GoTargets::Unit, false, None);
        let requested = selected_launch(
            &row,
            None,
            GoTargets::Unit,
            false,
            LaunchSelection {
                extras: Some(CastExtras {
                    requested_spell: Some(9999),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert_eq!(requested[0].1.body, selected[0].1.body);
        assert_eq!(requested[1].1.body, codec::build_cast_result_ok(9999));
        assert_eq!(requested[2].1.body, selected[2].1.body);
    }

    #[test]
    fn an_instant_player_launch_without_a_prelude_acknowledges_before_go() {
        let row = event();
        let packets = launch_messages(&row, None, GoTargets::Unit, false, None);
        let [(EventAudience::Everyone, start), (EventAudience::Source, result), (EventAudience::Everyone, go)] =
            packets.as_slice()
        else {
            panic!("expected one private result")
        };
        assert_eq!(
            [start.opcode, result.opcode, go.opcode],
            [0x131, 0x130, 0x132]
        );
        assert_eq!(result.body, codec::build_cast_result_ok(row.spell_id));
    }

    #[test]
    fn hearthstone_and_minor_healing_potion_name_the_item_at_start_and_go() {
        let item = Some(0x4000_0000_0000_0021);
        for (spell, cast_ms, cooldown_ms) in [(8690, 10_000, 3_600_000), (439, 0, 120_000)] {
            let mut row = event();
            row.spell_id = spell;
            row.cast_time_ms = cast_ms;
            row.cooldown_ms = cooldown_ms;
            let mut packets = Vec::new();
            // The Hearthstone announces START separately, before the completion tick.
            if cast_ms != 0 {
                packets.push((
                    EventAudience::Everyone,
                    spell_start(&row, None, item, None, false, None),
                ));
                row.is_completion = true;
            }
            let targets = GoTargets::Units {
                results: vec![(1, None)],
                ground_point: None,
                reflect_result: 0,
            };
            packets.extend(launch_messages(&row, None, targets, false, item));
            let [(EventAudience::Everyone, start), (EventAudience::Source, result), (EventAudience::Everyone, go)] =
                packets.as_slice()
            else {
                panic!("expected START, private result and GO for {spell}");
            };
            assert_eq!(
                [start.opcode, result.opcode, go.opcode],
                [0x131, 0x130, 0x132]
            );
            // Packed item and caster, then the spell. Both casts use TARGET_FLAG_SELF.
            let prefix = [&[0x81, 0x21, 0x40, 1, 1][..], &spell.to_le_bytes()].concat();
            assert_eq!(
                start.body,
                [prefix.as_slice(), &[2, 0], &cast_ms.to_le_bytes(), &[0, 0]].concat()
            );
            assert_eq!(result.body, [&spell.to_le_bytes()[..], &[0]].concat());
            assert_eq!(
                go.body,
                [
                    prefix.as_slice(),
                    &[0, 1, 1],
                    &1u64.to_le_bytes(),
                    &[0, 0, 0]
                ]
                .concat()
            );
        }
    }

    #[test]
    fn felsteed_nightmare_reaches_rider_and_observers_with_unit_and_destination() {
        let mut row = event();
        row.caster_guid = 22;
        row.target_guid = 22;
        row.spell_id = 31725;
        row.is_completion = false;
        let packets = launch_messages(
            &row,
            None,
            GoTargets::UnitArea((14900.0, 14500.0, 500.0)),
            true,
            None,
        );
        let [(EventAudience::Everyone, packet)] = packets.as_slice() else {
            panic!("expected one broadcast")
        };
        assert_eq!(packet.opcode, 0x0132);
        assert_eq!(&packet.body[4..8], &31725u32.to_le_bytes());
        assert_eq!(&packet.body[10..16], &[0, 0, 66, 0, 1, 22]);
        assert_eq!(
            &packet.body[16..],
            [14900f32, 14500.0, 500.0].map(f32::to_le_bytes).concat()
        );
    }

    #[test]
    fn a_duel_loser_begs_without_start_and_names_itself_in_go() {
        let mut row = event();
        row.spell_id = crate::duel::BEG_SPELL;
        let targets = GoTargets::Units {
            results: vec![(row.caster_guid, None)],
            reflect_result: crate::spell::CAST_MISS_NONE,
            ground_point: None,
        };
        let packets = launch_messages(&row, None, targets, true, None);
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].1.opcode, 0x0132);
        assert!(matches!(packets[0].0, EventAudience::Everyone));
        assert_eq!(&packets[0].1.body[20..], &[2, 0, 1, 1]);
    }

    #[test]
    fn explicit_triggered_self_targets_keep_the_unit_mask_and_hit() {
        let row = event();
        for triggered in [true, false] {
            let targets = GoTargets::Units {
                results: vec![(row.caster_guid, None)],
                reflect_result: crate::spell::CAST_MISS_NONE,
                ground_point: None,
            };
            let packets = launch_messages(&row, None, targets, triggered, None);
            let go = &packets.last().unwrap().1.body;
            assert_eq!(go[10], 1);
            assert_eq!(&go[11..19], &row.caster_guid.to_le_bytes());
            assert_eq!(
                &go[20..],
                if triggered {
                    &[2, 0, 1, 1][..]
                } else {
                    &[0, 0][..]
                }
            );
        }
    }

    #[test]
    fn an_invisible_cast_reports_only_a_nonempty_list_of_pure_misses() {
        assert!(prepare_miss(1, 42, &[]).is_none());
        assert!(prepare_miss(1, 42, &[(2, 7), (3, 0)]).is_none());
        assert!(prepare_miss(1, 42, &[(2, 0), (3, 7)]).is_none());
        let report = prepare_miss(1, 42, &[(2, 7), (3, 8)]).unwrap();
        assert_eq!(report.caster, 1);
        assert!(report.result.is_none());
        assert_eq!(report.go.opcode, 0x24b);
        assert_eq!(&report.go.body[13..17], &2u32.to_le_bytes());
    }

    #[test]
    fn a_visible_triggered_cast_sends_go_without_start() {
        let packets = launch_messages(&event(), None, GoTargets::Unit, true, None);
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].1.opcode, 0x0132, "SMSG_SPELL_GO");
        assert!(matches!(packets[0].0, EventAudience::Everyone));
    }

    #[test]
    fn a_launched_cast_sends_only_its_outcome_after_its_effects() {
        let mut row = event();
        row.target_guid = 9;
        row.damage = 40;
        let opcodes: Vec<_> = event_packets(&row, None, None, Default::default())
            .iter()
            .map(|(_, packet)| packet.opcode)
            .collect();
        assert_eq!(opcodes, [0x0250], "only the damage log");
    }

    #[test]
    fn an_avoided_client_cast_reaches_its_caster_as_one_go_with_the_target_missed() {
        let mut row = event();
        row.target_guid = 9;
        row.client_initiated = true;
        row.cooldown_ms = 0;
        for (miss_info, reason) in [
            (crate::spell::CAST_MISS_MISS, 1),
            (crate::spell::CAST_MISS_DODGE, 3),
            (crate::spell::CAST_MISS_PARRY, 4),
            (crate::spell::CAST_MISS_BLOCK, 5),
            (crate::spell::CAST_MISS_EVADE, 6),
            (crate::spell::CAST_MISS_IMMUNE, 7),
        ] {
            row.miss_info = miss_info;
            let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
            let opcodes: Vec<_> = packets.iter().map(|(_, packet)| packet.opcode).collect();
            assert_eq!(opcodes, [0x0131, 0x0130, 0x0132]);
            assert!(matches!(packets[0].0, EventAudience::Peers));
            assert!(matches!(packets[1].0, EventAudience::Source));
            assert!(matches!(packets[2].0, EventAudience::Everyone));
            let go = &packets[2].1.body;
            // Two 2-byte packed guids, spell u32, flags u16, hit count, miss count, then misses.
            assert_eq!(&go[10..12], &[0, 1], "no hit and one miss: {go:?}");
            assert_eq!(&go[12..20], &9u64.to_le_bytes(), "{go:?}");
            assert_eq!(go[20], reason, "{go:?}");
        }
    }

    #[test]
    fn a_ground_cast_reports_immediate_hits_and_misses_before_its_destination() {
        let row = event();
        let point = (1.5, -2.0, 30.25);
        let targets = GoTargets::Units {
            results: vec![
                (8, None),
                (9, cast_miss_info(crate::spell::CAST_MISS_REFLECT)),
            ],
            reflect_result: crate::spell::CAST_MISS_IMMUNE,
            ground_point: Some(point),
        };
        let packets = launch_messages(&row, None, targets, true, None);
        let go = &packets[0].1.body;
        assert_eq!(go[10], 1);
        assert_eq!(&go[11..19], &8u64.to_le_bytes());
        assert_eq!(go[19], 1);
        assert_eq!(&go[20..28], &9u64.to_le_bytes());
        assert_eq!(&go[28..30], &[11, crate::spell::CAST_MISS_IMMUNE]);
        assert_eq!(&go[30..32], &0x40u16.to_le_bytes());
        assert_eq!(&go[32..36], &point.0.to_le_bytes());
        assert_eq!(&go[36..40], &point.1.to_le_bytes());
        assert_eq!(&go[40..], &point.2.to_le_bytes());
    }

    #[test]
    fn reflected_misses_carry_the_return_result_before_the_next_guid_and_target_block() {
        let mut row = event();
        row.target_guid = 9;
        let reflect = cast_miss_info(crate::spell::CAST_MISS_REFLECT);
        let units = vec![
            (8, None),
            (9, reflect),
            (10, cast_miss_info(2)),
            (11, reflect),
        ];
        for result in [crate::spell::CAST_MISS_NONE, crate::spell::CAST_MISS_IMMUNE] {
            let targets = GoTargets::Units {
                results: units.clone(),
                reflect_result: result,
                ground_point: None,
            };
            let packets = launch_messages(&row, None, targets, true, None);
            let go = &packets.last().unwrap().1.body;
            assert_eq!(go[19], 3);
            assert_eq!(&go[28..30], &[11, result]);
            assert_eq!(&go[30..38], &10u64.to_le_bytes());
            assert_eq!(go[38], 2);
            assert_eq!(&go[47..49], &[11, result]);
            assert_eq!(&go[49..51], &2u16.to_le_bytes());
        }
    }

    #[test]
    fn feed_pet_logs_one_food_entry_under_the_original_cast() {
        let packet = feed_pet_log_message(51, 6991, 117);
        assert_eq!(packet.opcode, 0x024C);
        assert_eq!(
            packet.body,
            [
                &[0x01, 0x33][..],
                &6991u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &101u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &117u32.to_le_bytes(),
            ]
            .concat()
        );
    }

    #[test]
    fn innkeeper_casts_bind_and_logs_the_hearthstone_effect() {
        let [go, log] = bind_packets(51, 3);
        assert_eq!(go.opcode, 0x0132);
        assert_eq!(&go.body[..10], &[1, 51, 1, 51, 0xd6, 0x0c, 0, 0, 0, 1]);
        assert_eq!(&go.body[11..19], &3u64.to_le_bytes());
        assert_eq!(log.opcode, 0x024c);
        assert_eq!(
            log.body,
            [
                &[1, 51][..],
                &3286u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &24u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &6948u32.to_le_bytes(),
            ]
            .concat()
        );
    }

    #[test]
    fn a_created_item_is_logged_as_an_execute_log() {
        let packet = item_creation_log_message(51, 5504, &[(0, 5350)]);
        assert_eq!(packet.opcode, 0x024C);
        assert_eq!(
            packet.body,
            [
                &[0x01, 0x33][..],
                &5504u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &24u32.to_le_bytes(),
                &1u32.to_le_bytes(),
                &5350u32.to_le_bytes(),
            ]
            .concat()
        );
    }

    #[test]
    fn a_positional_refusal_broadcasts_only_the_interruption_before_the_private_result() {
        for reason in [
            CastRefusalReason::NotBehind,
            CastRefusalReason::CasterNotInFront,
        ] {
            let packets =
                interruption_messages(7, 1776, Some(reason), codec::build_cast_result_failed);
            assert_eq!(packets.len(), 2);
            assert!(matches!(packets[0].0, EventAudience::Everyone));
            assert_eq!(packets[0].1.opcode, 0x02A6);
            assert!(matches!(packets[1].0, EventAudience::Source));
            assert_eq!(packets[1].1.opcode, codec::SMSG_CAST_RESULT_OPCODE);
        }
    }

    #[test]
    fn a_refused_completion_reports_its_own_gate_result_to_the_caster_only() {
        let mut row = event();
        row.kind = SpellCastEventKind::Interrupt as u8;
        row.is_interrupted = true;
        row.failure_reason = CastRefusalReason::OutOfRange.failure_code();
        let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
        assert_eq!(packets.len(), 2);
        assert!(matches!(packets[0].0, EventAudience::Everyone));
        assert_ne!(packets[0].1.opcode, codec::SMSG_CAST_RESULT_OPCODE);
        assert!(matches!(packets[1].0, EventAudience::Source));
        assert_eq!(packets[1].1.opcode, codec::SMSG_CAST_RESULT_OPCODE);
        assert_eq!(
            packets[1].1.body,
            codec::build_cast_result_failed(row.spell_id, 0x59)
        );
    }

    #[test]
    fn an_interrupt_without_a_failure_code_sends_no_cast_result() {
        let mut row = event();
        row.kind = SpellCastEventKind::Interrupt as u8;
        row.is_interrupted = true;
        let packets = event_packets(&row, None, Some(GoTargets::Unit), Default::default());
        assert_eq!(packets.len(), 1);
        assert!(matches!(packets[0].0, EventAudience::Everyone));
    }
}
