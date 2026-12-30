use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage;
use lyracore_protocol::world::Packet;
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::game_native_player;
use super::{game_native_packet, NativeAudience, NativePacket};
use crate::aoi::{AoiGrant, CORPSE, DYNAMIC_OBJECT, GAME_OBJECT, TRANSPORT, WORLD_ENTITY};
#[cfg(feature = "debug_reducers")]
use crate::open_scopes::OPEN;
use crate::{game_corpse, game_dynamic_object, game_gameobject, game_world_entity, WorldEntity};

thread_local! {
    static BATCH: Cell<Option<Batch>> = const { Cell::new(None) };
    static SHOWN: RefCell<Option<HashMap<(u8, u64), Shown>>> = const { RefCell::new(None) };
}

/// Re-grants the unit `guid` to its viewers in one fan-out where `refused_viewer`'s CREATE fails;
/// the call fails unless that fan-out read its subjects `reads` times.
#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_regrant_unit(
    ctx: &ReducerContext,
    guid: u64,
    newly_added: bool,
    refused_viewer: u64,
    reads: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::aoi::remove_subject(ctx, WORLD_ENTITY, guid);
    OPEN.with(|open| open.regrant.set((refused_viewer, 0)));
    crate::aoi::refresh_entity_with_freshness(ctx, guid, newly_added);
    let (_, read) = OPEN.with(|open| open.regrant.take());
    if read != reads {
        return Err(format!(
            "the fan-out read subjects {read} times, not {reads}"
        ));
    }
    Ok(())
}

/// TRIAL holds letters: c keeps finished CREATEs, r keeps recipients, w compares each written unit, m reports.
pub(crate) fn trial(letter: u8) -> bool {
    thread_local!(static LETTERS: Cell<u32> = const { Cell::new(1) });
    let mut letters = LETTERS.get();
    if letters == 1 {
        let text = std::env::var("TRIAL").unwrap_or_default();
        letters = text.bytes().fold(0, |all, b| all | 2 << (b - b'a'));
        LETTERS.set(letters);
    }
    letters & 2 << (letter - b'a') != 0
}

thread_local! {
    static KEPT: RefCell<rustc_hash::FxHashMap<(u8, u64), codec::HeldCreate>> = RefCell::default();
    /// CREATEs from the store, CREATEs built, and those of them that depend on the viewer.
    static SENT: Cell<[u64; 3]> = const { Cell::new([0; 3]) };
}

fn note(which: usize) {
    if trial(b'm') {
        let mut sent = SENT.get();
        sent[which] += 1;
        SENT.set(sent);
        if (sent[0] + sent[1]) % 4096 == 0 {
            KEPT.with_borrow(|kept| {
                let bytes: usize = kept.values().map(codec::HeldCreate::bytes).sum();
                eprintln!(
                    "TRIAL {} held, {} built, {} personal; {} units and objects, {bytes} bytes, capacity {}",
                    sent[0], sent[1], sent[2], kept.len(), kept.capacity()
                );
            });
        }
    }
}

/// TRIAL with the letter t: counts which tables each part of a CREATE asks.
fn asks<T>(layer: u8, guid: u64, part: &'static str, read: impl FnOnce() -> T) -> T {
    thread_local! {
        static ASKED: RefCell<std::collections::BTreeMap<(u8, bool, &'static str, &'static str), u32>> = RefCell::default();
        static PARTS: Cell<u32> = const { Cell::new(0) };
    }
    if !trial(b't') {
        return read();
    }
    let player = layer == WORLD_ENTITY && lyracore_shared::guid::high(guid) == 0;
    let (answer, tables) = spacetimedb::native::tables_read(read);
    ASKED.with_borrow_mut(|asked| {
        for table in tables {
            *asked.entry((layer, player, part, table)).or_default() += 1;
        }
        PARTS.set(PARTS.get() + 1);
        if PARTS.get() % 3000 == 0 {
            for ((layer, player, part, table), n) in asked.iter() {
                eprintln!(
                    "TABLES {} layer {layer} player {player} {part} {table} {n}",
                    PARTS.get()
                );
            }
        }
    });
    answer
}

fn place(ctx: &ReducerContext, guid: u64) -> Option<codec::HeldPlace> {
    use lyracore_shared::movement_flags::WALK_MODE;
    let unit = crate::pass::unit(ctx, guid)?;
    // A step sets this flag, so the CREATE does not notice.
    if unit.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
        return None;
    }
    let now = crate::time::now_micros(ctx);
    let leg = if unit.is_player() {
        None
    } else {
        crate::creatures::tick::CreatureSpline::find(ctx, guid)
    };
    let at = super::creature::create_pose(&unit, leg.as_deref(), now);
    let mut flags = unit.movement_flags;
    let spline = leg
        .filter(|row| crate::world::leg_in_flight(&unit, Some(row), now))
        .and_then(|row| {
            let spline = super::creature::create_spline(&row, now)?;
            flags &= !WALK_MODE;
            flags |= crate::combat::reach::leg_movement_flags(row.dur_ms, row.run);
            Some(spline)
        });
    Some(codec::HeldPlace {
        flags,
        timestamp: unit.last_move_ms,
        pose: at.pose(),
        spline,
    })
}

fn send_kept(
    ctx: &ReducerContext,
    connection: ConnectionId,
    grant: &AoiGrant,
    newly_added: bool,
) -> bool {
    let packet = KEPT.with_borrow(|kept| {
        let held = kept.get(&(grant.layer, grant.entity_guid))?;
        let freshness = if newly_added {
            codec::CreateFreshness::New
        } else {
            codec::CreateFreshness::Known
        };
        let at = if held.is_unit() {
            Some(place(ctx, grant.entity_guid)?)
        } else {
            None
        };
        held.packet(freshness, at)
    });
    let Some(packet) = packet else { return false };
    recipient_packet(ctx, connection, grant, Some(packet), true);
    note(0);
    true
}

/// The fields of the row that a CREATE shows to others, without the place.
fn same_create(a: &WorldEntity, b: &WorldEntity) -> bool {
    macro_rules! same {
        ($($field:ident)+) => { $(a.$field == b.$field)&&+ };
    }
    same!(health max_health power max_power target_guid unit_flags dynamic_flags dead aura_state
        unit_bytes_0 unit_bytes_1 unit_bytes_2 display_id native_display_id mount_display_id emote_state
        level faction_template scale_x npc_flags owner_guid entry type_mask map_id instance_id
        swing_time_ms off_hand_swing_time_ms base_attack_time_ms stance run_speed_mult_bp hidden_energy
        reserve_power_type reserve_power reserve_max_power player_flags player_bytes player_bytes_2
        player_bytes_3 charm_pet_number charm_name_timestamp zone_id traits main_hand_base_cleared)
}

/// A pose write keeps the CREATE.
pub(crate) fn unit_written(before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
    let guid = match (before, after) {
        (Some(before), Some(after)) => {
            if same_create(before, after) {
                return;
            }
            after.guid
        }
        (Some(row), None) | (None, Some(row)) => row.guid,
        (None, None) => return KEPT.with_borrow_mut(|kept| kept.clear()),
    };
    KEPT.with_borrow_mut(|kept| kept.remove(&(WORLD_ENTITY, guid)));
}

#[derive(Clone, Copy)]
struct Batch {
    rosters_empty: bool,
    has_duels: bool,
}

/// CREATE packets cannot change the rosters or duels. Check once per batch.
pub(super) fn with_rosters<T>(ctx: &ReducerContext, many: bool, send: impl FnOnce() -> T) -> T {
    use crate::battleground::tables::game_battleground_player;
    use crate::group::game_group_member;
    if !many {
        return send();
    }
    struct Restore(Option<Batch>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BATCH.set(self.0);
        }
    }
    let _restore = Restore(BATCH.replace(Some(Batch {
        rosters_empty: ctx.db.game_group_member().count() == 0
            && ctx.db.game_battleground_player().count() == 0,
        has_duels: crate::duel::has_duels(ctx),
    })));
    send()
}

pub(super) fn rosters_empty() -> bool {
    BATCH.get().is_some_and(|batch| batch.rosters_empty)
}

/// Each subject that fans out inside `fan_out` is read and encoded once for all its viewers.
pub(crate) fn with_shared_creates<T>(
    ctx: &ReducerContext,
    many: bool,
    fan_out: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<HashMap<(u8, u64), Shown>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SHOWN.with(|shown| *shown.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(SHOWN.with(|shown| shown.replace(Some(HashMap::new()))));
    let _reads = crate::pass::hold_reads();
    with_rosters(ctx, many, fan_out)
}

/// One subject's CREATE and replays as every viewer but itself receives them.
struct Shown {
    subject: Subject,
    creates: Vec<(Variant, Packet)>,
}

/// The CREATE words a viewer can change; freshness is the same for every viewer of one fan-out.
#[derive(Clone, Copy, PartialEq)]
struct Variant {
    aboard: bool,
    freshness: codec::CreateFreshness,
    dynamic_flags: u32,
    npc_flags: u32,
    player_flags: u32,
    health: (u32, u32),
    duel: Option<(u64, u32)>,
    empathy: bool,
    owner_pet_sheet: bool,
    owner_summon: bool,
    totem_level: u32,
}

enum Subject {
    Unit(Box<Unit>),
    Object {
        create: codec::ObjectCreate,
        always_known: bool,
        quest_object_entry: Option<u32>,
    },
}

struct Unit {
    summon: Option<crate::creatures::hunter_pet::LivePetKind>,
    creator: Option<crate::creatures::eventai::mobility::CreatureAiSummonOrigin>,
    entity: Rc<WorldEntity>,
    view: codec::EntityView,
    items: Vec<codec::ItemInstanceView>,
    passenger_movement: Option<super::transport::PassengerMovement>,
    health: super::health::VisibleHealth,
    flags: super::view::VisiblePlayerFlags,
    party_log: Option<super::quest::PartyLog>,
    check_duel: bool,
    pet: Option<super::pet::PetReplay>,
    attack: Option<super::combat::AttackReplay>,
    summoner: Option<u64>,
    auras: Vec<Packet>,
}

impl Unit {
    fn variant(&self, ctx: &ReducerContext, viewer: u64, fresh: codec::CreateFreshness) -> Variant {
        Variant {
            aboard: self
                .passenger_movement
                .as_ref()
                .is_some_and(|m| m.visible_to(ctx, viewer)),
            freshness: if self.entity.is_player() {
                codec::CreateFreshness::Known
            } else {
                fresh
            },
            dynamic_flags: super::loot::dynamic_flags(ctx, &self.entity, viewer),
            npc_flags: visible_services(ctx, &self.entity, viewer),
            health: self.health.to(viewer),
            player_flags: self.flags.to(viewer),
            duel: if self.check_duel {
                super::duel::player_fields(ctx, viewer, self.entity.guid)
            } else {
                None
            },
            empathy: crate::spell::auras_on(ctx, self.entity.guid)
                .any(|a| a.caster_guid == viewer && super::health::is_empathy(&a)),
            totem_level: self
                .creator
                .as_ref()
                .filter(|o| o.creator_guid == viewer)
                .map_or(0, |o| o.totem_level),
            owner_summon: self.entity.owner_guid == viewer && self.summon.is_some(),
            owner_pet_sheet: self.entity.owner_guid == viewer
                && crate::creatures::pet_power::is_character_pet(&self.entity),
        }
    }
}

/// Object.cpp:378–385 sends one CREATE. Regranting would also replay
/// attacks, auras and the pet bar. Keep the original leg and elapsed time.
pub(super) fn send_turn_creates(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    recipients: impl Iterator<Item = (u64, ConnectionId)>,
) -> Result<(), String> {
    let mut recipients = recipients.peekable();
    if recipients.peek().is_none() {
        return Ok(());
    }
    let mut subject = Shown::read(ctx, WORLD_ENTITY, pet.guid)?.subject;
    for (viewer, connection) in recipients {
        let Subject::Unit(unit) = &mut subject else {
            unreachable!("WORLD_ENTITY has a unit projection");
        };
        unit.view.orientation = crate::world::Position::stored(pet).orientation;
        let variant = unit.variant(ctx, viewer, codec::CreateFreshness::Known);
        let packet = subject.create(ctx, variant)?;
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    }
    Ok(())
}

fn replay_attack(newly_added: bool, summoner: Option<u64>, victim: u64) -> bool {
    !newly_added || summoner != Some(victim)
}

impl Shown {
    fn read(ctx: &ReducerContext, layer: u8, guid: u64) -> Result<Self, String> {
        #[cfg(feature = "debug_reducers")]
        OPEN.with(|open| {
            let (refused, reads) = open.regrant.get();
            open.regrant.set((refused, reads + 1));
        });
        let subject = match layer {
            WORLD_ENTITY => {
                let entity = crate::pass::unit(ctx, guid)
                    .ok_or("AOI Grant refers to missing WorldEntity")?;
                let mut view = super::view::entity(ctx, &entity);
                super::taxi::create_spline(ctx, entity.guid, &mut view);
                let flags = super::view::VisiblePlayerFlags::of(ctx, &entity, view.player_flags);
                let items = if entity.is_player() {
                    super::view::equipment(ctx, entity.guid)
                } else {
                    Vec::new()
                };
                use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
                let creator = if entity.is_player() {
                    None
                } else {
                    ctx.db
                        .game_creature_ai_summon_origin()
                        .creature_guid()
                        .find(guid)
                };
                let summoner = creator
                    .as_ref()
                    .filter(|o| {
                        o.creator_guid == 0
                            && o.created_by_spell == 0
                            && lyracore_shared::guid::is_creature(o.summoner_guid)
                    })
                    .map(|o| o.summoner_guid);
                let creator = creator.filter(|o| o.creator_guid != 0 || o.created_by_spell != 0);
                let summon = if entity.owner_guid != 0
                    && (crate::creatures::pet_power::is_character_pet(&entity)
                        || crate::creatures::mini_pet::is_mini_pet(guid, entity.owner_guid))
                {
                    use crate::creatures::hunter_pet::game_live_pet_kind;
                    ctx.db
                        .game_live_pet_kind()
                        .pet_guid()
                        .find(guid)
                        .filter(|row| row.hunter_pet_id == 0)
                } else {
                    None
                };
                Subject::Unit(Box::new(Unit {
                    summon,
                    creator,
                    view,
                    items,
                    passenger_movement: super::transport::create_movement(ctx, &entity),
                    health: super::health::VisibleHealth::of(ctx, &entity),
                    party_log: if rosters_empty() {
                        None
                    } else {
                        super::quest::PartyLog::of(ctx, &entity)
                    },
                    check_duel: entity.is_player()
                        && BATCH
                            .get()
                            .map_or_else(|| crate::duel::has_duels(ctx), |batch| batch.has_duels),
                    flags,
                    pet: super::pet::replay_of(ctx, &entity),
                    attack: super::combat::replay_of(ctx, guid),
                    summoner,
                    auras: super::aura::seen(ctx, guid),
                    entity,
                }))
            }
            GAME_OBJECT => {
                let object = ctx
                    .db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .ok_or("AOI Grant refers to missing GameObject")?;
                let view = super::object::view(ctx, &object)?;
                let create = codec::build_gameobject_create_with_progress(
                    &view,
                    (view.type_id == lyracore_shared::constants::go_type::ELEVATOR)
                        .then(|| crate::transport::elevator_age(ctx, &object) as u32),
                );
                Subject::Object {
                    quest_object_entry: super::object::quest_activation_entry(&view),
                    always_known: matches!(
                        view.type_id,
                        lyracore_shared::constants::go_type::ELEVATOR
                            | lyracore_shared::constants::go_type::MO_TRANSPORT
                    ),
                    create,
                }
            }
            CORPSE => {
                let corpse = ctx
                    .db
                    .game_corpse()
                    .guid()
                    .find(guid)
                    .ok_or("AOI Grant refers to missing Corpse")?;
                Subject::object(super::death::create(&corpse))
            }
            DYNAMIC_OBJECT => {
                let object = ctx
                    .db
                    .game_dynamic_object()
                    .guid()
                    .find(guid)
                    .ok_or("AOI Grant refers to missing DynamicObject")?;
                Subject::object(codec::build_dynamicobject_create_object(
                    object.guid,
                    object.caster_guid,
                    object.spell_id,
                    object.x,
                    object.y,
                    object.z,
                    object.radius_yd,
                ))
            }
            TRANSPORT => Subject::Object {
                create: super::transport::create(ctx, guid)?,
                always_known: true,
                quest_object_entry: None,
            },
            _ => return Err("unknown AOI layer".into()),
        };
        Ok(Self {
            subject,
            creates: Vec::new(),
        })
    }

    fn send(
        &mut self,
        ctx: &ReducerContext,
        connection: ConnectionId,
        grant: &AoiGrant,
        newly_added: bool,
    ) -> Result<(), String> {
        let viewer = grant.viewer_guid;
        #[cfg(feature = "debug_reducers")]
        if OPEN.with(|open| open.regrant.get().0) == viewer {
            return Err("debug_regrant_unit refused this CREATE".into());
        }
        let fresh = if newly_added {
            codec::CreateFreshness::New
        } else {
            codec::CreateFreshness::Known
        };
        let variant = match &self.subject {
            Subject::Unit(unit) => asks(grant.layer, grant.entity_guid, "viewer", || {
                unit.variant(ctx, viewer, fresh)
            }),
            Subject::Object {
                always_known,
                quest_object_entry,
                ..
            } => Variant {
                aboard: false,
                freshness: if *always_known {
                    codec::CreateFreshness::Known
                } else {
                    fresh
                },
                dynamic_flags: quest_object_entry.map_or(0, |entry| {
                    let active = super::object::quest_active(ctx, viewer, entry);
                    if grant.chest_active != Some(active) {
                        grant.set_chest_active(ctx, active);
                    }
                    u32::from(active)
                }),
                player_flags: 0,
                npc_flags: 0,
                health: (0, 0),
                duel: None,
                empathy: false,
                owner_pet_sheet: false,
                owner_summon: false,
                totem_level: 0,
            },
        };
        let packet = match self.creates.iter().find(|(seen, _)| *seen == variant) {
            Some((_, packet)) => copy(packet),
            None => {
                let packet = asks(grant.layer, grant.entity_guid, "encode", || {
                    self.subject.create(ctx, variant)
                })?;
                self.creates.push((variant, copy(&packet)));
                packet
            }
        };
        let packet_id = recipient_packet(ctx, connection, grant, Some(packet), true);
        #[cfg(feature = "conformance_test_fixture")]
        {
            let gameobject_type = if grant.layer == GAME_OBJECT {
                ctx.db
                    .game_gameobject()
                    .guid()
                    .find(grant.entity_guid)
                    .and_then(|object| super::object::view(ctx, &object).ok())
                    .map_or(0, |view| view.type_id)
            } else {
                0
            };
            super::debug::note_create(
                ctx,
                packet_id,
                grant.entity_guid,
                viewer,
                grant.layer,
                gameobject_type,
            );
        }
        #[cfg(not(feature = "conformance_test_fixture"))]
        let _ = packet_id;
        match &self.subject {
            Subject::Unit(unit) => {
                if let Some(pet) = &unit.pet {
                    pet.send(
                        ctx,
                        connection,
                        viewer,
                        newly_added && variant.owner_pet_sheet,
                    );
                }
                if let Some(attack) = &unit.attack {
                    // A counterattack during AddToWorld predates the first
                    // grant. Its target and combat flags are already in CREATE.
                    if replay_attack(newly_added, unit.summoner, attack.target_guid) {
                        attack.send(ctx, connection, viewer);
                    }
                }
                for packet in &unit.auras {
                    super::send_raw(ctx, connection, packet.opcode, packet.body.clone(), false);
                }
                if let Some(log) = &unit.party_log {
                    log.show(ctx, viewer);
                }
            }
            Subject::Object { .. } => {}
        }
        Ok(())
    }
}

impl Shown {
    /// Keeps the CREATE if every viewer but the unit itself gets the same one and nothing after it.
    fn keep(&mut self, ctx: &ReducerContext, grant: &AoiGrant) {
        use lyracore_shared::constants::{npc_flags, unit_flags};
        let same_for_all = match &self.subject {
            Subject::Object {
                always_known,
                quest_object_entry,
                ..
            } => !always_known && quest_object_entry.is_none(),
            Subject::Unit(unit) => {
                let row = &unit.entity;
                let personal = npc_flags::STABLEMASTER | npc_flags::TRAINER | npc_flags::TAXI;
                unit.summon.is_none()
                    && unit.creator.is_none()
                    && unit.passenger_movement.is_none()
                    && unit.party_log.is_none()
                    && !unit.check_duel
                    && unit.pet.is_none()
                    && unit.attack.is_none()
                    && unit.summoner.is_none()
                    && unit.auras.is_empty()
                    && unit.flags.raid_mates.is_empty()
                    && unit.health.hidden_from_all_but(row.guid)
                    && row.owner_guid == 0
                    && !row.dead
                    && (row.is_player() || row.npc_flags & personal == 0)
                    && row.unit_flags & unit_flags::TAXI_FLIGHT == 0
                    && !crate::spell::auras_on(ctx, row.guid)
                        .any(|aura| super::aura::fields::personal(&aura))
            }
        };
        note(1);
        let Some(&(variant, _)) = self.creates.last() else {
            return;
        };
        if !same_for_all {
            return note(2);
        }
        let player =
            grant.layer == WORLD_ENTITY && lyracore_shared::guid::high(grant.entity_guid) == 0;
        if let Ok(message) = self.subject.message(ctx, variant) {
            let subject = (grant.layer, grant.entity_guid);
            KEPT.with_borrow_mut(|kept| kept.insert(subject, message.held(player)));
        }
    }
}

impl Subject {
    fn object(create: codec::ObjectCreate) -> Self {
        Self::Object {
            create,
            always_known: false,
            quest_object_entry: None,
        }
    }

    fn create(&mut self, ctx: &ReducerContext, variant: Variant) -> Result<Packet, String> {
        Ok(self.message(ctx, variant)?.packet())
    }

    fn message(
        &mut self,
        ctx: &ReducerContext,
        variant: Variant,
    ) -> Result<codec::ObjectCreate, String> {
        let mut message = match self {
            Self::Unit(unit) => {
                unit.view.dynamic_flags = variant.dynamic_flags;
                unit.view.npc_flags = variant.npc_flags;
                unit.view.player_flags = variant.player_flags;
                (unit.view.health, unit.view.max_health) = variant.health;
                if variant.freshness == codec::CreateFreshness::New
                    && unit.pet.is_some()
                    && unit.entity.power_type() == lyracore_shared::packing::power_type::FOCUS
                {
                    unit.view.run_speed =
                        crate::creatures::pet::attack_run_speed(ctx, unit.entity.guid);
                }
                let mut message = codec::build_peer_create_object(&unit.view, &unit.items)
                    .map_err(|error| error.to_string())?;
                codec::set_create_charm_identity(
                    &mut message,
                    unit.entity.charm_pet_number,
                    unit.entity.charm_name_timestamp,
                );
                if let Some((flag, team)) = variant.duel {
                    codec::set_create_duel(&mut message, flag, team);
                }
                if variant.empathy {
                    codec::set_create_empathy(
                        &mut message,
                        &super::health::special_info(ctx, &unit.entity),
                    );
                }
                if variant.owner_pet_sheet {
                    if let Some(pet) = &unit.pet {
                        pet.apply_initial_fields(ctx, &mut message);
                    }
                }
                if variant.owner_pet_sheet && variant.freshness == codec::CreateFreshness::New {
                    codec::apply_pet_sheet(
                        &mut message,
                        &super::pet::sheet_view(ctx, &unit.entity),
                    );
                }
                if let Some(attack) = &unit.attack {
                    message.set_melee_victim(attack.target_guid);
                }
                if let Some(origin) = &unit.creator {
                    codec::set_summon_creator(
                        &mut message,
                        origin.creator_guid,
                        origin.created_by_spell,
                    );
                }
                if let Some(pet) = &unit.summon {
                    codec::set_summon_creator(&mut message, 0, pet.creating_spell);
                    if variant.owner_summon {
                        codec::set_create_pet_pools(
                            &mut message,
                            pet.create_health,
                            pet.create_mana,
                        );
                    }
                }
                if variant.totem_level != 0 {
                    use crate::creatures::catalogue::game_creature_level_stats;
                    let key = (u64::from(unit.entity.entry) << 8) | u64::from(variant.totem_level);
                    if let Some(row) = ctx.db.game_creature_level_stats().id().find(key) {
                        codec::set_create_totem_stats(
                            &mut message,
                            [
                                row.strength,
                                row.agility,
                                row.stamina,
                                row.intellect,
                                row.spirit,
                            ],
                            row.base_health,
                        );
                    }
                }
                if let Some(movement) = unit.passenger_movement.as_ref().filter(|_| variant.aboard)
                {
                    message
                        .set_passenger_movement(&movement.bytes)
                        .map_err(|error| error.to_string())?;
                }
                message
            }
            Self::Object {
                create,
                quest_object_entry,
                ..
            } => {
                let mut message = create.clone();
                if quest_object_entry.is_some() {
                    codec::set_create_gameobject_activation(
                        &mut message,
                        variant.dynamic_flags != 0,
                    );
                }
                message
            }
        };
        message.set_freshness(variant.freshness);
        Ok(message)
    }
}

fn copy(packet: &Packet) -> Packet {
    Packet {
        opcode: packet.opcode,
        body: packet.body.clone(),
    }
}

pub(crate) fn grant_added(ctx: &ReducerContext, grant: &AoiGrant, newly_added: bool) {
    if let Some(player) = super::recipient(ctx, grant.viewer_guid) {
        if !player.world_porting {
            create(ctx, player.connection_id, grant, newly_added, None);
        }
    }
}

/// Player::DestroyForPlayer sends worn items and equipped bags in slot order after the player.
fn peer_item_slots(grant: &AoiGrant) -> Option<std::ops::RangeInclusive<u8>> {
    use lyracore_shared::constants::starter_item::BACKPACK_SLOT_0;
    (grant.layer == WORLD_ENTITY
        && grant.viewer_guid != grant.entity_guid
        && lyracore_shared::guid::high(grant.entity_guid) == 0)
        .then_some(0..=BACKPACK_SLOT_0 - 1)
}

// A batched viewer pass revokes each subscription but sends one packed GUID
// list. Only a direct destroy also destroys the peer's equipment.
pub(crate) fn out_of_range(ctx: &ReducerContext, gone: &[AoiGrant]) {
    let Some(first) = gone.first() else {
        return;
    };
    let Some(player) = super::recipient(ctx, first.viewer_guid) else {
        return;
    };
    if player.world_porting {
        return;
    }
    // Even nine bytes per packed GUID keeps each update below the wire limit.
    for batch in gone.chunks(3000) {
        let guids: Vec<_> = batch
            .iter()
            .map(|grant| super::object::client_id(ctx, grant.entity_guid))
            .collect();
        let mut packet = Some(
            codec::UpdateObject::new()
                .out_of_range_guids(&guids)
                .packet(),
        );
        for grant in batch {
            recipient_packet(ctx, player.connection_id, grant, packet.take(), false);
            if grant.layer == WORLD_ENTITY {
                super::pet::removed(
                    ctx,
                    player.connection_id,
                    grant.viewer_guid,
                    grant.entity_guid,
                );
            }
        }
    }
}

pub(crate) fn grant_removed(ctx: &ReducerContext, grant: &AoiGrant) {
    if let Some(player) = super::recipient(ctx, grant.viewer_guid) {
        if player.world_porting {
            return;
        }
        let result = lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
            codec::build_destroy_object(super::object::client_id(ctx, grant.entity_guid)),
        ));
        match result {
            Ok(packet) => {
                recipient_packet(ctx, player.connection_id, grant, Some(packet), false);
                if let Some(slots) = peer_item_slots(grant) {
                    let mut items: Vec<_> =
                        crate::items::items_in_slots(ctx, grant.entity_guid, slots)
                            .map(|item| (item.slot, item.guid))
                            .collect();
                    items.sort_unstable();
                    for (_, guid) in items {
                        let packet = super::bounded(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
                            codec::build_destroy_object(guid),
                        ));
                        super::send_raw(
                            ctx,
                            player.connection_id,
                            packet.opcode,
                            packet.body,
                            false,
                        );
                    }
                }
                if grant.layer == WORLD_ENTITY {
                    super::pet::removed(
                        ctx,
                        player.connection_id,
                        grant.viewer_guid,
                        grant.entity_guid,
                    );
                }
            }
            Err(error) => {
                spacetimedb::log::error!(
                    "native DESTROY failed for entity {}: {error}",
                    grant.entity_guid
                );
                recipient_packet(ctx, player.connection_id, grant, None, false);
            }
        }
    }
}

fn recipient_packet(
    ctx: &ReducerContext,
    connection: ConnectionId,
    grant: &AoiGrant,
    packet: Option<Packet>,
    create: bool,
) -> u64 {
    let recipient = super::NativeRecipient {
        connection_id: connection,
        layer: grant.layer,
        entity_guid: grant.entity_guid,
    };
    ctx.db
        .game_native_packet()
        .insert_shared(NativePacket {
            id: 0,
            audience: if create {
                NativeAudience::Grant(recipient)
            } else {
                NativeAudience::Revoke(recipient)
            },
            opcode: packet.as_ref().map(|packet| packet.opcode),
            body: packet.map_or_else(Vec::new, |packet| packet.body),
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        })
        .id
}

/// The viewer's own CREATE is built separately by world entry. For every
/// other subject, publish a subscription only if its CREATE can be encoded.
pub(super) fn create(
    ctx: &ReducerContext,
    connection: ConnectionId,
    grant: &AoiGrant,
    newly_added: bool,
    entry: Option<crate::character::WorldEntry>,
) -> bool {
    if grant.layer == WORLD_ENTITY && grant.viewer_guid == grant.entity_guid {
        recipient_packet(ctx, connection, grant, None, true);
        super::aura::replay(ctx, connection, grant.entity_guid, entry);
        // World entry already included the points in the owner's CREATE.
        if entry.is_none() {
            if let Some(entity) = ctx.db.game_world_entity().guid().find(grant.entity_guid) {
                super::book::talent_points(ctx, entity.guid, entity.level);
            }
        }
        return true;
    }
    if let Err(error) = create_peer(ctx, connection, grant, newly_added) {
        if crate::aoi::discard_unsent(ctx, grant) {
            let guid = grant.entity_guid;
            let entry = match grant.layer {
                WORLD_ENTITY => ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .map(|e| e.entry),
                GAME_OBJECT => ctx
                    .db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .map(|o| o.template_entry),
                DYNAMIC_OBJECT => ctx
                    .db
                    .game_dynamic_object()
                    .guid()
                    .find(guid)
                    .map(|o| o.spell_id),
                TRANSPORT => crate::transport::find(ctx, guid).map(|t| t.entry),
                _ => None,
            };
            spacetimedb::log::warn!(
                "Skipping native CREATE for layer {} guid {guid} entry {}: {error}",
                grant.layer,
                entry.unwrap_or_default()
            );
        }
        return false;
    }
    true
}

fn create_peer(
    ctx: &ReducerContext,
    connection: ConnectionId,
    grant: &AoiGrant,
    newly_added: bool,
) -> Result<(), String> {
    if trial(b'c') && send_kept(ctx, connection, grant, newly_added) {
        return Ok(());
    }
    let subject = (grant.layer, grant.entity_guid);
    let held = SHOWN.with(|shown| shown.borrow_mut().as_mut()?.remove(&subject));
    let mut shown = match held {
        Some(shown) => shown,
        None => asks(grant.layer, grant.entity_guid, "unit", || {
            Shown::read(ctx, grant.layer, grant.entity_guid)
        })?,
    };
    let sent = shown.send(ctx, connection, grant, newly_added);
    if trial(b'c') && sent.is_ok() {
        shown.keep(ctx, grant);
    }
    SHOWN.with(|cache| {
        if let Some(cache) = cache.borrow_mut().as_mut() {
            cache.insert(subject, shown);
        }
    });
    sent
}

pub(crate) fn refresh_player_flags(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        send_player_flags(ctx, &unit, true, None);
    }
}

fn send_player_flags(ctx: &ReducerContext, unit: &WorldEntity, changed: bool, bytes: Option<u32>) {
    use crate::aoi::game_aoi_grant;
    let flags = changed.then(|| super::view::player_flags(ctx, unit));
    if let Some(value) = flags {
        let visible = super::view::VisiblePlayerFlags::of(ctx, unit, value);
        if !visible.raid_mates.is_empty() {
            for grant in ctx
                .db
                .game_aoi_grant()
                .by_subject()
                .filter((WORLD_ENTITY, unit.guid))
            {
                let viewer = grant.viewer_guid;
                if !super::is_world_porting(ctx, viewer) {
                    let (opcode, body) = codec::build_player_flags_values(
                        unit.guid,
                        Some(visible.to(viewer)),
                        bytes,
                    );
                    super::send_raw_to_character(ctx, viewer, opcode, body);
                }
            }
            return;
        }
    }
    let (opcode, body) = codec::build_player_flags_values(unit.guid, flags, bytes);
    broadcast(ctx, unit.guid, opcode, body, false);
}

pub(super) fn broadcast(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u16,
    body: Vec<u8>,
    exclude_self: bool,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let audience = super::NativeAoi {
        layer: WORLD_ENTITY,
        entity_guid: guid,
        exclude_connection: exclude_self
            .then(|| super::recipient(ctx, guid).map(|p| p.connection_id))
            .flatten(),
    };
    broadcast_aoi(ctx, audience, opcode, body);
}

pub(super) fn broadcast_aoi(
    ctx: &ReducerContext,
    audience: super::NativeAoi,
    opcode: u16,
    body: Vec<u8>,
) {
    super::combat::deliver(
        ctx,
        NativePacket {
            id: 0,
            audience: NativeAudience::Aoi(audience),
            opcode: Some(opcode),
            body,
            close_after: false,
            not_before_micros: 0,
            authentication_complete: false,
        },
    );
}

pub(crate) fn motion(
    ctx: &ReducerContext,
    mover_guid: u64,
    opcode: u16,
    relayed: &crate::world::RelayedMotion<'_>,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    if let Some((opcode, body)) =
        codec::build_movement_relay_raw(u32::from(opcode), mover_guid, relayed.body)
    {
        let audience = super::NativeAoi {
            layer: WORLD_ENTITY,
            entity_guid: mover_guid,
            exclude_connection: super::recipient(ctx, relayed.sender_guid)
                .map(|session| session.connection_id),
        };
        broadcast_aoi(ctx, audience, opcode, body);
    }
}

pub(crate) fn entity_changed(
    ctx: &ReducerContext,
    old: &WorldEntity,
    new: &WorldEntity,
    health: super::health::Change,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    if new.is_player() {
        super::aura::life_changed(ctx, old, new);
        if !old.dead && new.dead {
            super::death::died(ctx, new);
        }
        if let Some(update) = codec::stand_state_changed(old.unit_bytes_1, new.unit_bytes_1) {
            if !super::is_world_porting(ctx, new.guid) {
                super::send_to_character(
                    ctx,
                    new.guid,
                    ServerOpcodeMessage::SMSG_STANDSTATE_UPDATE(update),
                    super::EncodeFailure::Log,
                );
            }
        }
        if old.zone_id != new.zone_id {
            super::environment::zone_changed(ctx, new);
        }
        if old.zone_id != new.zone_id || old.level != new.level || old.chat_tag() != new.chat_tag()
        {
            super::realm_party::presence(ctx, new.guid, true);
        }
        if super::has_world_session(ctx, new.guid) {
            use codec::update_mask::{idx, UpdateMaskValues};
            let threshold = super::view::next_level_xp(new);
            let changed = super::view::next_level_xp(old) != threshold;
            if old.level != new.level || old.xp != new.xp || changed || old.money != new.money {
                let write = |fields: &mut UpdateMaskValues| {
                    if old.level != new.level {
                        base_pool_changes(ctx, old, new, fields);
                        let points = super::book::unspent_talent_points(ctx, new.guid, new.level);
                        if points != super::book::unspent_talent_points(ctx, old.guid, old.level) {
                            fields.set_u32(idx::PLAYER_CHARACTER_POINTS1, points);
                        }
                    }
                    if old.xp != new.xp {
                        fields.set_u32(idx::PLAYER_XP, new.xp);
                    }
                    if changed {
                        fields.set_u32(idx::PLAYER_NEXT_LEVEL_XP, threshold);
                    }
                    if old.money != new.money && old.bank_bag_slots == new.bank_bag_slots {
                        fields.set_u32(idx::PLAYER_FIELD_COINAGE, new.money);
                    }
                };
                if !super::owner::queue_fields(new.guid, write) {
                    let mut fields = UpdateMaskValues::new();
                    write(&mut fields);
                    if !fields.is_empty() {
                        let (opcode, body) = codec::build_values_update_raw(new.guid, &fields);
                        super::send_raw_to_character(ctx, new.guid, opcode, body);
                    }
                }
                if old.money != new.money && old.bank_bag_slots != new.bank_bag_slots {
                    let (opcode, body) =
                        codec::build_bank_purchase_values(new.guid, new.money, new.player_bytes_2);
                    super::send_raw_to_character(ctx, new.guid, opcode, body);
                }
            }
            if old.money != new.money {
                super::quest::money_changed(ctx, new.guid, old.money, new.money);
            }
        }
        let ammo = super::preferences::take_sheet_ammo(new.guid);
        let queued = super::owner::queue_sheet(old, ammo);
        if (old.agility != new.agility || old.intellect != new.intellect)
            && super::has_world_session(ctx, new.guid)
        {
            let current: Vec<_> = crate::spell::auras_on(ctx, new.guid).collect();
            if queued {
                let armor = |unit| {
                    codec::resistance_fields(&crate::modifiers::resistance_values(
                        ctx, unit, &current,
                    ))
                };
                let changed = armor(new).changed_from(&armor(old));
                super::owner::queue_fields(new.guid, |fields| {
                    for (index, value) in changed.iter() {
                        fields.set_u32(index, value);
                    }
                });
            } else if let Some(packet) = super::aura::armor(ctx, new.guid, &current) {
                super::send_raw_to_character(ctx, new.guid, packet.opcode, packet.body);
            }
        }
        if !queued {
            if let Some((opcode, body)) = codec::build_sheet_change_values(
                new.guid,
                &super::view::sheet_stats(old),
                &super::view::sheet_stats(new),
                ammo,
            ) {
                super::send_raw_to_character(ctx, new.guid, opcode, body);
            }
        }
    }
    if old.dynamic_flags != new.dynamic_flags || old.dead != new.dead {
        loot_flags(ctx, new);
    }
    // Base writes (e.g. mounting or entering combat) share words with aura flags.
    if old.unit_flags != new.unit_flags
        || old.unit_bytes_1 != new.unit_bytes_1
        || old.aura_state != new.aura_state
        || old.scale_x != new.scale_x
        || (!new.is_player()
            && (old.entry != new.entry
                || old.level != new.level
                || old.faction_template != new.faction_template
                || old.npc_flags != new.npc_flags))
    {
        let fields = super::aura::fields::held(ctx, new);
        let (mut previous, mut current) = (old.clone(), new.clone());
        fields.apply(&mut previous);
        fields.apply(&mut current);
        if previous.unit_flags != current.unit_flags {
            crate::pass::with_open(|pass| {
                previous.unit_flags = combat_baseline(
                    &mut pass.combat_entries,
                    new.guid,
                    new.is_player(),
                    previous.unit_flags,
                    current.unit_flags,
                );
            });
        }
        return send_updates(ctx, &previous, &current, health);
    }
    send_updates(ctx, old, new, health);
}

// Object::_SetUpdateBits compares against the last visible word. A creature
// can enter combat and die in one hit without ever showing IN_COMBAT.
fn combat_baseline(pending: &mut Vec<u64>, guid: u64, player: bool, old: u32, new: u32) -> u32 {
    use lyracore_shared::constants::unit_flags::IN_COMBAT;
    // Spell::DoSpellHitOnUnit enters the victim before the caster. Keep that
    // order when a player follows a pending creature, even for a lower GUID.
    if player && pending.is_empty() {
        return old;
    }
    if new == old | IN_COMBAT && old != new {
        pending.push(guid);
        new
    } else if let Some(index) = pending.iter().position(|&unit| unit == guid) {
        pending.remove(index);
        old & !IN_COMBAT
    } else {
        old
    }
}

pub(crate) fn send_combat_entry(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.in_combat())
    else {
        return;
    };
    let flags = unit.unit_flags | super::aura::fields::held(ctx, &unit).flags;
    let (opcode, body) = codec::build_unit_flags_values(guid, flags);
    broadcast(ctx, guid, opcode, body, false);
}

// GiveLevel sets the class pools before stamina, intellect and aura bonuses.
// Unlike UNIT_LEVEL, both base fields are private to the owner.
fn base_pool_changes(
    ctx: &ReducerContext,
    old: &WorldEntity,
    new: &WorldEntity,
    fields: &mut codec::update_mask::UpdateMaskValues,
) {
    use codec::update_mask::idx;
    let (old_health, old_mana) = super::view::base_pools(ctx, old);
    let (health, mana) = super::view::base_pools(ctx, new);
    if old_mana != mana {
        fields.set_u32(idx::UNIT_BASE_MANA, mana);
    }
    if old_health != health {
        fields.set_u32(idx::UNIT_BASE_HEALTH, health);
    }
}

fn send_updates(
    ctx: &ReducerContext,
    old: &WorldEntity,
    new: &WorldEntity,
    health: super::health::Change,
) {
    for update in updates(old, new) {
        send_update(ctx, old, new, update, health);
    }
}

fn send_update(
    ctx: &ReducerContext,
    old: &WorldEntity,
    new: &WorldEntity,
    update: Update,
    health: super::health::Change,
) {
    match update {
        Update::Services => {
            use crate::aoi::game_aoi_grant;
            for grant in ctx
                .db
                .game_aoi_grant()
                .by_subject()
                .filter((WORLD_ENTITY, new.guid))
            {
                let viewer = grant.viewer_guid;
                if !super::is_world_porting(ctx, viewer) {
                    let (opcode, body) = template_packet(new, visible_services(ctx, new, viewer));
                    super::send_raw_to_character(ctx, viewer, opcode, body);
                }
            }
        }
        Update::Target => {
            let (opcode, body) =
                codec::build_target_values(new.guid, super::spell::visible_target(ctx, new));
            broadcast(ctx, new.guid, opcode, body, false);
        }
        Update::RunSpeed(speed) => {
            let kind = codec::ObservedSpeed::Run;
            if new.is_player() {
                if !super::is_world_porting(ctx, new.guid) {
                    let message = super::movement_orders::force_speed(ctx, new.guid, kind, speed);
                    super::send_to_character(ctx, new.guid, message, super::EncodeFailure::Log);
                }
            } else {
                let packet = super::bounded(codec::build_spline_speed(new.guid, kind, speed));
                broadcast(ctx, new.guid, packet.opcode, packet.body, true);
            }
        }
        Update::Values {
            opcode,
            body,
            exclude_self,
        } => {
            broadcast(ctx, new.guid, opcode, body, exclude_self);
        }
        Update::PlayerFlags => {
            send_player_flags(
                ctx,
                new,
                old.player_flags != new.player_flags,
                (old.unit_bytes_1 != new.unit_bytes_1)
                    .then(|| codec::client_unit_bytes_1(new.unit_bytes_1, new.unit_bytes_0)),
            );
        }
        Update::Health => {
            if new.is_player()
                && matches!(health, super::health::Change::Ordinary)
                && crate::combat::regeneration::defer_health(ctx, old, new)
            {
                return;
            }
            // Spell logs, interruptions and animations precede the map's VALUES flush.
            let queued = crate::pass::with_open(|pass| {
                if let Some(index) = pass.pending_health.iter().position(|hit| hit.0 == new.guid) {
                    if new.dead {
                        pass.pending_health.remove(index);
                        return false;
                    }
                    return true;
                }
                if pass.health_defer_depth == 0 || new.dead {
                    return false;
                }
                pass.pending_health
                    .push((new.guid, old.health, old.max_health));
                true
            });
            if queued != Some(true) {
                super::health::send_change(ctx, new, health);
            }
        }
        Update::ModelExtents => {
            let extents = crate::creatures::presentation::model_extents(ctx, new);
            let (opcode, body) = codec::build_model_extents_values(new.guid, extents);
            broadcast(ctx, new.guid, opcode, body, false);
        }
    }
}

pub(crate) fn loot_flags(ctx: &ReducerContext, entity: &WorldEntity) {
    use crate::aoi::game_aoi_grant;
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let _recipients = super::hold_recipients();
    let _reads = crate::pass::hold_reads();
    let mut dynamic_flags = None;
    for grant in ctx
        .db
        .game_aoi_grant()
        .by_subject()
        .filter((WORLD_ENTITY, entity.guid))
    {
        if super::has_world_session(ctx, grant.viewer_guid) {
            let flags = dynamic_flags
                .get_or_insert_with(|| super::loot::DynamicFlags::of(ctx, entity))
                .to(ctx, grant.viewer_guid);
            let (opcode, body) = codec::build_dynamic_flags_values(entity.guid, flags);
            super::send_raw_to_character(ctx, grant.viewer_guid, opcode, body);
        }
    }
}

#[derive(Debug)]
enum Update {
    Target,
    Services,
    RunSpeed(f32),
    Values {
        opcode: u16,
        body: Vec<u8>,
        exclude_self: bool,
    },
    Health,
    PlayerFlags,
    ModelExtents,
}

fn public_fields(guid: u64, fields: codec::update_mask::UpdateMaskValues) -> Update {
    // The owner's pending action already carries these public fields.
    // Other observers still get the ordinary visibility broadcast.
    let exclude_self = super::owner::queue_fields(guid, |owner| {
        for (index, value) in fields.iter() {
            owner.set_u32(index, value);
        }
    });
    let (opcode, body) = codec::build_values_update_raw(guid, &fields);
    Update::Values {
        opcode,
        body,
        exclude_self,
    }
}

/// The power type and every pool, shown or reserved, that changed. A pool that appears sends its
/// current value, as vmangos `Unit::SetPowerType` sets it, and a pool that ended reads zero.
fn power_values(old: &WorldEntity, new: &WorldEntity) -> Option<Update> {
    use lyracore_shared::packing::power_type;
    let pools: Vec<_> = (power_type::MANA..=power_type::HAPPINESS)
        .filter_map(|power_type| {
            let (was, now) = (
                old.projected_pool(power_type),
                new.projected_pool(power_type),
            );
            let current = now.map_or(0, |pool| pool.current);
            let max = now.map(|pool| pool.max);
            let fields = codec::PowerFields {
                power_type,
                current: (was.is_none() && now.is_some()
                    || was.map_or(0, |pool| pool.current) != current)
                    .then_some(current),
                max: max.filter(|_| was.map(|pool| pool.max) != max),
            };
            (fields.current.is_some() || fields.max.is_some()).then_some(fields)
        })
        .collect();
    let unit_bytes_0 = (old.unit_bytes_0 != new.unit_bytes_0).then_some(new.unit_bytes_0);
    (unit_bytes_0.is_some() || !pools.is_empty())
        .then(|| public_fields(new.guid, codec::power_fields(unit_bytes_0, &pools)))
}

/// The main-hand and off-hand swing times that changed.
fn swing_time_values(old: &WorldEntity, new: &WorldEntity) -> Option<Update> {
    let main_hand = (old.swing_time_ms != new.swing_time_ms).then_some(new.swing_time_ms);
    let off_hand = (old.off_hand_swing_time_ms != new.off_hand_swing_time_ms)
        .then_some(new.off_hand_swing_time_ms);
    (main_hand.is_some() || off_hand.is_some())
        .then(|| public_fields(new.guid, codec::swing_time_fields(main_hand, off_hand)))
}

fn service_flags(mut flags: u32, hunter: bool, pupil: bool, has_quest: bool) -> u32 {
    use lyracore_shared::constants::npc_flags::*;
    if !hunter {
        flags &= !STABLEMASTER;
    }
    if !pupil {
        flags &= !TRAINER;
    }
    if has_quest {
        flags &= !TAXI;
    }
    flags
}

pub(super) fn visible_services(ctx: &ReducerContext, unit: &WorldEntity, viewer: u64) -> u32 {
    use lyracore_shared::constants::npc_flags::*;
    let flags = unit.npc_flags;
    if unit.is_player() || flags & (STABLEMASTER | TRAINER | TAXI) == 0 {
        return flags;
    }
    let Some(actor) = crate::pass::unit(ctx, viewer) else {
        return flags;
    };
    service_flags(
        flags,
        actor.class() == crate::creatures::hunter_pet::CLASS_HUNTER,
        flags & TRAINER == 0 || crate::trainer::serves_pupil(ctx, &actor, unit).is_ok(),
        flags & TAXI != 0 && super::quest::hides_flight_master(ctx, unit.guid, viewer),
    )
}

#[test]
fn service_flags_are_personal_and_preserve_unrelated_services() {
    use lyracore_shared::constants::npc_flags::*;
    let flags = STABLEMASTER | TRAINER | TAXI | VENDOR;
    assert_eq!(service_flags(flags, true, true, false), flags);
    assert_eq!(service_flags(flags, false, false, true), VENDOR);
    assert_eq!(
        service_flags(flags, true, false, true),
        STABLEMASTER | VENDOR
    );
    assert_eq!(
        service_flags(flags, false, true, false),
        TRAINER | TAXI | VENDOR
    );
}

/// A creature that takes another template in place sends its entry, scale, level, faction and NPC
/// flags in one mask.
fn creature_template_values(old: &WorldEntity, new: &WorldEntity) -> Option<(u16, Vec<u8>)> {
    let changed = old.entry != new.entry
        || old.scale_x != new.scale_x
        || old.level != new.level
        || old.faction_template != new.faction_template
        || old.npc_flags != new.npc_flags;
    if new.is_player() || !changed {
        return None;
    }
    Some(template_packet(new, new.npc_flags))
}

fn template_packet(new: &WorldEntity, flags: u32) -> (u16, Vec<u8>) {
    use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
    let mut mask = UpdateMaskValues::new();
    mask.set_u32(idx::OBJECT_ENTRY, new.entry)
        .set_f32(idx::OBJECT_SCALE_X, new.scale_x)
        .set_u32(idx::UNIT_LEVEL, new.level)
        .set_u32(idx::UNIT_FACTIONTEMPLATE, new.faction_template)
        .set_u32(idx::UNIT_NPC_FLAGS, flags);
    codec::build_values_update_raw(new.guid, &mask)
}

/// A Character's model: scale and display id in one mask. A creature's scale rides in
/// `creature_template_values`.
fn player_model_values(old: &WorldEntity, new: &WorldEntity) -> Option<(u16, Vec<u8>)> {
    use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
    let scale_changed = old.scale_x != new.scale_x;
    let display_changed = old.display_id != new.display_id;
    if !new.is_player() || !(scale_changed || display_changed) {
        return None;
    }
    let mut mask = UpdateMaskValues::new();
    if scale_changed {
        mask.set_f32(idx::OBJECT_SCALE_X, new.scale_x);
    }
    if display_changed {
        mask.set_u32(idx::UNIT_DISPLAYID, new.display_id);
    }
    Some(codec::build_values_update_raw(new.guid, &mask))
}

fn values((opcode, body): (u16, Vec<u8>)) -> Update {
    Update::Values {
        opcode,
        body,
        exclude_self: false,
    }
}

fn updates(old: &WorldEntity, new: &WorldEntity) -> Vec<Update> {
    let mut out = Vec::new();
    let is_player = new.type_mask & lyracore_shared::constants::type_mask::PLAYER_BIT != 0;
    if is_player && old.player_bytes_2 != new.player_bytes_2 {
        let (opcode, body) = codec::build_bank_bag_slots_values(new.guid, new.player_bytes_2);
        out.push(Update::Values {
            opcode,
            body,
            // The owner's bank purchase VALUES already carry PLAYER_BYTES_2 with the coinage.
            exclude_self: old.money != new.money && old.bank_bag_slots != new.bank_bag_slots,
        });
    }
    if is_player && old.player_bytes_3 != new.player_bytes_3 {
        let m = codec::build_player_bytes_3_values(new.guid, new.player_bytes_3);
        out.push(values(m));
    }
    if is_player && old.level != new.level {
        let mut fields = codec::update_mask::UpdateMaskValues::new();
        fields.set_u32(codec::update_mask::idx::UNIT_LEVEL, new.level);
        out.push(public_fields(new.guid, fields));
    }
    if old.health != new.health || old.max_health != new.max_health {
        out.push(Update::Health);
    }
    if old.target_guid != new.target_guid {
        out.push(Update::Target);
    }
    out.extend(power_values(old, new));
    out.extend(swing_time_values(old, new));
    out.extend(player_model_values(old, new).map(values));
    if old.charm_pet_number != new.charm_pet_number {
        out.push(values(codec::build_summoned_pet_identity(
            new.guid,
            new.charm_pet_number,
            new.charm_name_timestamp,
        )));
    }
    if old.aura_state != new.aura_state {
        out.push(values(codec::build_aura_state_values(
            new.guid,
            new.aura_state,
        )));
    }
    if let Some(packet) = creature_template_values(old, new) {
        use lyracore_shared::constants::npc_flags::*;
        out.push(if new.npc_flags & (TRAINER | STABLEMASTER | TAXI) != 0 {
            Update::Services
        } else {
            values(packet)
        });
    }
    // Mount display and TAXI_FLIGHT must reach the client in one mask.
    let taxi_flight_toggled = (old.unit_flags ^ new.unit_flags)
        & lyracore_shared::constants::unit_flags::TAXI_FLIGHT
        != 0;
    if old.mount_display_id != new.mount_display_id && taxi_flight_toggled {
        let m =
            codec::build_taxi_presentation_values(new.guid, new.mount_display_id, new.unit_flags);
        out.push(values(m));
    } else {
        if old.mount_display_id != new.mount_display_id {
            let m = codec::build_mount_display_values(new.guid, new.mount_display_id);
            out.push(values(m));
        }
        if old.unit_flags != new.unit_flags {
            let m = codec::build_unit_flags_values(new.guid, new.unit_flags);
            out.push(values(m));
        }
    }
    if old.unit_bytes_2 != new.unit_bytes_2 {
        let m = codec::build_sheath_values(new.guid, new.unit_bytes_2);
        out.push(values(m));
    }
    let creature_stance = !is_player && old.unit_bytes_1 != new.unit_bytes_1;
    if creature_stance || old.emote_state != new.emote_state {
        let m = codec::build_creature_pose_values(
            new.guid,
            creature_stance.then_some(new.unit_bytes_1),
            (old.emote_state != new.emote_state).then_some(new.emote_state),
        );
        out.push(values(m));
    }
    if is_player && (old.player_flags != new.player_flags || old.unit_bytes_1 != new.unit_bytes_1) {
        out.push(Update::PlayerFlags);
    }
    if old.run_speed_mult_bp != new.run_speed_mult_bp {
        const BASE_RUN_SPEED: f32 = 7.0;
        let speed = BASE_RUN_SPEED * (new.run_speed_mult_bp as f32 / 10_000.0);
        out.push(Update::RunSpeed(speed));
    }
    if !is_player && old.display_id != new.display_id {
        out.push(values(codec::build_display_values(
            new.guid,
            new.display_id,
        )));
    }
    if old.display_id != new.display_id || old.scale_x != new.scale_x {
        out.push(Update::ModelExtents);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_birth_grant_skips_a_summons_immediate_counterattack() {
        assert!(!replay_attack(true, Some(1), 1));
        assert!(replay_attack(false, Some(1), 1));
        assert!(replay_attack(true, Some(1), 2));
        assert!(replay_attack(true, None, 1));
    }

    #[test]
    fn departing_peers_share_one_out_of_range_block_with_packed_guids() {
        let packet = codec::UpdateObject::new()
            .out_of_range_guids(&[0x42, 0x0001_0003])
            .packet();
        assert_eq!(
            packet.opcode,
            codec::UpdateObject::new().out_of_range(1).packet().opcode
        );
        assert_eq!(
            packet.body,
            [1, 0, 0, 0, 0, 4, 2, 0, 0, 0, 1, 0x42, 5, 3, 1]
        );
    }

    #[test]
    fn departing_players_destroy_equipment_and_bags_but_no_backpack_items_for_peers() {
        let mut grant = AoiGrant {
            id: 1,
            chest_active: None,
            elevator: false,
            viewer_guid: 1,
            layer: WORLD_ENTITY,
            entity_guid: 2,
        };
        assert_eq!(peer_item_slots(&grant), Some(0..=22));
        grant.viewer_guid = 2;
        assert_eq!(peer_item_slots(&grant), None);
        grant.entity_guid = lyracore_shared::guid::creature(123, 4);
        assert_eq!(peer_item_slots(&grant), None);
        grant.layer = GAME_OBJECT;
        grant.entity_guid = 3;
        assert_eq!(peer_item_slots(&grant), None);
    }

    fn sent_fields(update: &Update) -> Vec<(u16, u32)> {
        let Update::Values { body, .. } = update else {
            panic!("expected VALUES, got {update:?}");
        };
        lyracore_protocol::codec::values_mask::parse_values_updates(body)
            .remove(0)
            .fields
    }

    fn power_fields(old: &WorldEntity, new: &WorldEntity) -> Vec<(u16, u32)> {
        power_values(old, new)
            .as_ref()
            .map(sent_fields)
            .unwrap_or_default()
    }

    fn druid() -> WorldEntity {
        let mut druid = crate::helpers::tests::entity(5, 0, 0, 0, 0);
        druid.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        druid.unit_bytes_0 = lyracore_shared::packing::unit_bytes_0(4, 11, 0, 0);
        druid.power = 700;
        druid.max_power = 900;
        druid
    }

    #[test]
    fn berserking_adds_state_three_to_the_public_aura_state_word() {
        let mut old = druid();
        old.aura_state = 1;
        let mut new = druid();
        new.aura_state = old.aura_state;
        assert!(new.enter_berserking());
        assert!(!new.enter_berserking());
        assert_eq!(sent_fields(&updates(&old, &new)[0]), [(125, 5)]);
    }

    #[test]
    fn a_character_starts_and_stops_dancing_in_the_public_emote_field() {
        let standing = druid();
        let mut dancing = druid();
        dancing.emote_state = 10;
        assert_eq!(sent_fields(&updates(&standing, &dancing)[0]), [(148, 10)]);
        assert!(!dancing.rise_on_move(lyracore_shared::movement_flags::TURN_LEFT));
        let mut moved = druid();
        moved.emote_state = dancing.emote_state;
        assert!(moved.rise_on_move(lyracore_shared::movement_flags::FORWARD));
        assert_eq!(sent_fields(&updates(&dancing, &moved)[0]), [(148, 0)]);
    }

    #[test]
    fn a_swing_time_change_sends_only_the_hand_that_changed() {
        let old = druid();
        let mut new = druid();
        assert!(swing_time_values(&old, &new).is_none());
        new.swing_time_ms = 2846;
        let main = swing_time_values(&old, &new).expect("a changed main hand is sent");
        assert_eq!(sent_fields(&main), [(126, 2846)]);
        assert!(matches!(
            main,
            Update::Values {
                exclude_self: false,
                ..
            }
        ));
        new.off_hand_swing_time_ms = 1538;
        let both = swing_time_values(&old, &new).expect("both hands are sent");
        assert_eq!(sent_fields(&both), [(126, 2846), (127, 1538)]);
    }

    #[test]
    fn equipping_batches_swing_times_for_the_owner_and_keeps_the_public_broadcast() {
        use crate::native::owner::{collect_packets, Action};
        let mut old = druid();
        old.swing_time_ms = 1900;
        let mut new = druid();
        new.swing_time_ms = 2000;
        let (broadcast, batch) = collect_packets(old.guid, Action::Equip, || {
            swing_time_values(&old, &new).unwrap()
        });
        assert_eq!(sent_fields(&broadcast), [(126, 2000)]);
        assert!(matches!(
            broadcast,
            Update::Values {
                exclude_self: true,
                ..
            }
        ));
        assert_eq!(batch.fields.iter().collect::<Vec<_>>(), [(126, 2000)]);
    }

    // Build 5875: POWER1 23, POWER2 24, MAXPOWER1 29, MAXPOWER2 30, UNIT_FIELD_BYTES_0 36.
    #[test]
    fn showing_a_form_pool_sends_the_power_type_and_the_new_pool() {
        let old = druid();
        let mut new = druid();
        new.show_pool(lyracore_shared::packing::power_type::RAGE);
        assert_eq!(
            power_fields(&old, &new),
            [(24, 0), (30, 1000), (36, new.unit_bytes_0)],
            "mana stays as the client has it; rage starts at zero"
        );
    }

    #[test]
    fn stoneclaw_preserves_the_template_stats_after_taking_its_owners_level() {
        use lyracore_protocol::codec;
        let view = codec::EntityView {
            guid: lyracore_shared::guid::creature(3911, 1),
            entry: 3911,
            type_mask: 9,
            // Warrior class, so the unit create passes its class check.
            unit_bytes_0: 0x0000_0100,
            scale_x: 1.,
            level: 60,
            health: 1,
            max_health: 1,
            run_speed: 7.,
            ..Default::default()
        };
        let mut create = codec::build_peer_create_object(&view, &[]).unwrap();
        codec::set_create_totem_stats(&mut create, [60, 50, 110, 31, 42], 348);
        let stats: std::collections::BTreeMap<_, _> = create.sent_fields().into_iter().collect();
        assert_eq!(
            [150, 151, 152, 153, 154, 163].map(|field| stats[&field]),
            [60, 50, 110, 31, 42, 348]
        );
    }

    #[test]
    fn wild_summons_report_the_spell_without_a_creator_guid() {
        use lyracore_protocol::codec;
        let view = codec::EntityView {
            guid: lyracore_shared::guid::creature(16119, 1),
            entry: 16119,
            type_mask: 9,
            // Warrior class, so the unit create passes its class check.
            unit_bytes_0: 0x0000_0100,
            scale_x: 1.,
            level: 1,
            health: 1,
            max_health: 1,
            run_speed: 7.,
            ..Default::default()
        };
        let mut create = codec::build_peer_create_object(&view, &[]).unwrap();
        codec::set_summon_creator(&mut create, 0, 27690);
        let words: std::collections::BTreeMap<_, _> = create.sent_fields().into_iter().collect();
        assert_eq!(words[&146], 27690);
        assert!(!words.contains_key(&14) && !words.contains_key(&15));
    }

    #[test]
    fn summoned_guardian_create_includes_both_creator_words_and_the_spell() {
        use lyracore_protocol::codec;
        let view = codec::EntityView {
            guid: lyracore_shared::guid::creature(15901, 1),
            entry: 15901,
            type_mask: 9,
            // Warrior class, so the unit create passes its class check.
            unit_bytes_0: 0x0000_0100,
            scale_x: 1.,
            level: 1,
            health: 1,
            max_health: 1,
            run_speed: 7.,
            ..Default::default()
        };
        let mut create = codec::build_peer_create_object(&view, &[]).unwrap();
        codec::set_summon_creator(&mut create, 0xf130_0001_0000_0007, 26391);
        let words: std::collections::BTreeMap<_, _> = create.sent_fields().into_iter().collect();
        assert_eq!(
            (words[&14], words[&15], words[&146]),
            (7, 0xf130_0001, 26391)
        );
    }

    #[test]
    fn after_a_create_entering_an_energy_form_shows_zero_energy() {
        use lyracore_protocol::codec;
        let mut caster = druid();
        caster.hidden_energy = 100;
        let mut cat = druid();
        cat.show_pool(lyracore_shared::packing::power_type::ENERGY);
        let view = codec::EntityView {
            guid: caster.guid,
            type_mask: caster.type_mask,
            scale_x: 1.0,
            health: 1,
            max_health: 1,
            level: 1,
            run_speed: 7.0,
            unit_bytes_0: caster.unit_bytes_0,
            power: caster.power,
            max_power: caster.max_power,
            hidden_energy: caster.hidden_energy,
            ..Default::default()
        };
        let mut client: std::collections::BTreeMap<u16, u32> =
            codec::build_peer_create_object(&view, &[])
                .unwrap()
                .sent_fields()
                .into_iter()
                .collect();
        assert_eq!(
            (client[&26], client[&32]),
            (100, 100),
            "CREATE: POWER4, MAXPOWER4"
        );
        client.extend(power_fields(&caster, &cat));
        assert_eq!(
            (client[&26], client[&32]),
            (0, 100),
            "Cat Form starts at zero energy"
        );
    }

    // Build 5875: OBJECT_ENTRY 3, OBJECT_SCALE_X 4, UNIT_LEVEL 34, UNIT_FACTIONTEMPLATE 35,
    // UNIT_NPC_FLAGS 147.
    #[test]
    fn a_creature_that_takes_another_template_sends_its_new_identity() {
        let villager = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        let mut worgen = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        worgen.entry = 1_892;
        worgen.scale_x = 1.5;
        worgen.level = 21;
        worgen.faction_template = 16;
        worgen.npc_flags = 0;
        let (_, body) = creature_template_values(&villager, &worgen).unwrap();
        let fields = lyracore_protocol::codec::values_mask::parse_values_updates(&body)
            .remove(0)
            .fields;
        assert_eq!(
            fields,
            [
                (3, 1_892),
                (4, 1.5f32.to_bits()),
                (34, 21),
                (35, 16),
                (147, 0)
            ]
        );
        assert!(
            creature_template_values(&villager, &crate::helpers::tests::entity(7, 0, 0, 0, 0))
                .is_none()
        );
        assert!(creature_template_values(&druid(), &{
            let mut leveled = druid();
            leveled.level += 1;
            leveled
        })
        .is_none());
    }

    #[test]
    fn a_character_whose_model_changes_sends_scale_and_display_id_in_one_mask() {
        let parse = |(_, body): (u16, Vec<u8>)| {
            lyracore_protocol::codec::values_mask::parse_values_updates(&body)
                .remove(0)
                .fields
        };
        let mut cat = druid();
        cat.scale_x = 0.8;
        cat.display_id = 892;
        let both = player_model_values(&druid(), &cat).unwrap();
        assert_eq!(parse(both), [(4, 0.8f32.to_bits()), (131, 892)]);
        let mut only_scale = druid();
        only_scale.scale_x = 0.8;
        let scale = player_model_values(&druid(), &only_scale).unwrap();
        assert_eq!(parse(scale), [(4, 0.8f32.to_bits())]);
        assert!(player_model_values(&druid(), &druid()).is_none());
        let masks = updates(&druid(), &cat)
            .into_iter()
            .filter(|update| !matches!(update, Update::ModelExtents))
            .count();
        assert_eq!(masks, 1, "one mask for the model");
    }

    #[test]
    fn a_creature_whose_display_or_scale_changes_sends_its_model_extents_again() {
        let creature = || crate::helpers::tests::entity(7, 0, 0, 0, 0);
        let extents_of = |new: &WorldEntity| {
            updates(&creature(), new)
                .iter()
                .filter(|update| matches!(update, Update::ModelExtents))
                .count()
        };
        let mut morphed = creature();
        morphed.display_id += 1;
        assert_eq!(extents_of(&morphed), 1);
        let mut grown = creature();
        grown.scale_x += 0.5;
        assert_eq!(extents_of(&grown), 1);
        let mut hurt = creature();
        hurt.health += 1;
        assert_eq!(extents_of(&hurt), 0);
    }

    #[test]
    fn hidden_energy_ticks_reach_viewers_without_changing_the_shown_pool() {
        let mut player = druid();
        player.hidden_energy = 60;
        assert_eq!(power_fields(&druid(), &player), [(26, 60)]);
        player.show_pool(lyracore_shared::packing::power_type::ENERGY);
        player.power = 40;
        player.show_pool(lyracore_shared::packing::power_type::MANA);
        assert_eq!(power_fields(&druid(), &player), [(26, 40)]);
    }

    #[test]
    fn reserved_mana_and_an_ended_form_pool_reach_the_client() {
        let in_bear_form = |reserved_mana| {
            let mut druid = druid();
            druid.show_pool(lyracore_shared::packing::power_type::RAGE);
            druid.power = 40;
            druid.reserve_power = reserved_mana;
            druid
        };
        assert_eq!(
            power_fields(&in_bear_form(700), &in_bear_form(720)),
            [(23, 720)]
        );

        let mut left = in_bear_form(720);
        left.show_pool(lyracore_shared::packing::power_type::MANA);
        assert_eq!(
            power_fields(&in_bear_form(720), &left),
            [(24, 0), (36, left.unit_bytes_0)],
            "rage ends at zero and mana is shown again"
        );
    }

    #[test]
    fn a_creature_whose_mana_changes_sends_its_current_mana() {
        let caster = || WorldEntity {
            power: 300,
            max_power: 300,
            ..crate::helpers::tests::entity(7, 0, 0, 0, 0)
        };
        let spent = WorldEntity {
            power: 250,
            ..caster()
        };
        assert_eq!(power_fields(&caster(), &spent), [(23, 250)]);
    }

    #[test]
    fn bank_slot_purchase_updates_public_fields_without_coinage() {
        let mut old = crate::helpers::tests::entity(5, 0, 0, 0, 0);
        old.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        old.money = 10_000;
        old.player_bytes_2 = 0x0200_0000;
        let mut new = crate::helpers::tests::entity(5, 0, 0, 0, 0);
        new.type_mask = old.type_mask;
        new.money = 9_000;
        new.bank_bag_slots = 1;
        new.player_bytes_2 = 0x0201_0000;

        let messages = updates(&old, &new);
        let [update @ Update::Values { exclude_self, .. }] = messages.as_slice() else {
            panic!("the purchase must update the public bank slot field: {messages:?}");
        };
        // Build 5875 PLAYER_BYTES_2 194; no PLAYER_FIELD_COINAGE 1176.
        assert_eq!(sent_fields(update), [(194, 0x0201_ee00)]);
        assert!(*exclude_self, "the owner has it from the purchase VALUES");
    }

    #[test]
    fn a_drunk_value_change_updates_player_bytes_3_alone() {
        let mut old = crate::helpers::tests::entity(5, 0, 0, 0, 0);
        old.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        old.player_bytes_3 = 1;
        let mut new = crate::helpers::tests::entity(5, 0, 0, 0, 0);
        new.type_mask = old.type_mask;
        new.player_bytes_3 = 0x3201;

        let messages = updates(&old, &new);
        let [update] = messages.as_slice() else {
            panic!("the drunk value must update PLAYER_BYTES_3: {messages:?}");
        };
        // Build 5875 PLAYER_BYTES_3 195.
        assert_eq!(sent_fields(update), [(195, 0x3201)]);
    }
}
