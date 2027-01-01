use lyracore_shared::constants;
use lyracore_shared::guid;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::{
    game_creature_spawn, game_creature_spline, game_creature_template, game_melee_attack,
    game_world_entity, CreatureTemplate, WorldEntity,
};

use super::hunter_pet::PetKind;
use super::pet_spell::{ACT_COMMAND, ACT_REACTION};
use super::spawn::{build_creature_entity, CreatureSpawn};
use crate::spell::{CastGateRefusal, CastRefusalReason};

#[table(
    accessor = game_pet_follow_check,
    name = "volatile_game_pet_follow_check",
    scheduled(check_follow),
)]
pub struct PetFollowCheck {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub pet_guid: u64,
}

crate::outside_table_catalog!(game_pet_follow_check);

const FOLLOW_CHECK_MS: u32 = 100;

pub(super) fn follow_delay_ms(flags: u32, leg_ms: u32) -> u32 {
    use lyracore_shared::movement_flags as mv;
    if flags & (mv::MASK_MOVING_OR_TURN | mv::ON_TRANSPORT | mv::SWIMMING) != mv::FORWARD {
        return FOLLOW_CHECK_MS;
    }
    // Leave time to replace the leg before the client reaches its end.
    let limit = if leg_ms >= 2000 { 1000 } else { 500 };
    leg_ms
        .saturating_sub(FOLLOW_CHECK_MS)
        .clamp(FOLLOW_CHECK_MS, limit)
}

pub(crate) fn owner_moved(ctx: &ReducerContext, owner: u64, changed_course: bool) {
    let guid = last_pet_guid(ctx, owner);
    let checks = ctx.db.game_pet_follow_check();
    if let Some(mut pending) = checks.pet_guid().find(guid) {
        if changed_course {
            let due = crate::time::now(ctx)
                + TimeDuration::from_micros(i64::from(FOLLOW_CHECK_MS) * 1000);
            if matches!(pending.scheduled_at, ScheduleAt::Time(at) if crate::time::scheduled_time(ctx, at) > due)
            {
                pending.scheduled_at = crate::time::schedule_time(ctx, due);
                checks.scheduled_id().update(pending);
            }
        }
        return;
    }
    schedule_follow(ctx, owner, guid, FOLLOW_CHECK_MS);
}

fn schedule_follow(ctx: &ReducerContext, owner: u64, guid: u64, delay_ms: u32) {
    let Some(pet) = crate::pass::unit(ctx, guid) else {
        return;
    };
    if pet.owner_guid != owner
        || pet.dead
        || pet.target_guid != 0
        || current_orders(ctx, owner).command != CMD_FOLLOW
    {
        return;
    }
    let due = crate::time::now(ctx) + TimeDuration::from_micros(i64::from(delay_ms) * 1000);
    ctx.db.game_pet_follow_check().insert(PetFollowCheck {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        pet_guid: guid,
    });
}

#[reducer]
pub(crate) fn check_follow(ctx: &ReducerContext, row: PetFollowCheck) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let _recipients = crate::native::hold_recipients();
    let _reads = crate::pass::hold_reads();
    ctx.db
        .game_pet_follow_check()
        .scheduled_id()
        .delete(row.scheduled_id);
    if let Some(pet) = crate::pass::unit(ctx, row.pet_guid) {
        super::cycle::refresh_follow(ctx, pet.guid, pet.instance_id);
        if let Some(owner) = crate::pass::unit(ctx, pet.owner_guid).filter(|owner| {
            !owner.dead && owner.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
        }) {
            let leg_ms = ctx
                .db
                .game_creature_spline()
                .guid()
                .find(pet.guid)
                .filter(|leg| {
                    leg.start_micros == crate::time::now_micros(ctx) && leg.inform_point.is_none()
                })
                .map_or(0, |leg| leg.dur_ms);
            schedule_follow(
                ctx,
                owner.guid,
                pet.guid,
                follow_delay_ms(owner.movement_flags, leg_ms),
            );
        }
    }
}

/// The initial world key for a Character pet and the permanent key for a creature guardian.
pub(crate) fn pet_guid_for(owner_guid: u64) -> u64 {
    if guid::is_creature(owner_guid) {
        guid::compose(guid::PET, guid::low(owner_guid))
    } else {
        guid::character_pet(owner_guid)
    }
}

// The initial key remains compatible with live pets from before world GUIDs rotated.
// Bit 46 belongs to mini-pets. Bit 45 separates subsequent entries from initial keys.
const REBUILT: u64 = 1 << 45;

#[table(accessor = game_pet_world_guid)]
struct PetWorldGuid {
    #[primary_key]
    #[auto_inc]
    serial: u64,
    #[unique]
    owner_guid: u64,
    initial: bool,
    #[default(0u64)]
    hunter_pet_id: u64,
}

crate::outside_table_catalog!(game_pet_world_guid);
crate::character_owned!(delete, fn sweep_delete_game_pet_world_guid(ctx, character_guid) {
    ctx.db.game_pet_world_guid().owner_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_pet_world_guid());

impl PetWorldGuid {
    fn guid(&self) -> u64 {
        if self.hunter_pet_id != 0 {
            // Pet::Create passes the pet number in ObjectGuid's entry slot.
            let mask = u64::from(guid::CREATURE_COMPONENT_MASK);
            return guid::compose(
                guid::PET,
                ((self.hunter_pet_id & mask) << 24) | (self.serial & mask),
            );
        }
        if self.initial {
            return pet_guid_for(self.owner_guid);
        }
        assert!(self.serial < REBUILT, "pet world GUID space exhausted");
        guid::compose(guid::PET, guid::CHARACTER_PET_TAG | REBUILT | self.serial)
    }
}

pub(crate) fn last_pet_guid(ctx: &ReducerContext, owner: u64) -> u64 {
    ctx.db
        .game_pet_world_guid()
        .owner_guid()
        .find(owner)
        .map_or_else(|| pet_guid_for(owner), |row| row.guid())
}

fn enter_world(ctx: &ReducerContext, owner: &WorldEntity, hunter_pet_id: u64) -> u64 {
    if !owner.is_player() {
        return pet_guid_for(owner.guid);
    }
    retire_corpse(ctx, owner.guid);
    let keys = ctx.db.game_pet_world_guid();
    let previous = keys.owner_guid().find(owner.guid);
    let old = previous
        .as_ref()
        .map_or_else(|| pet_guid_for(owner.guid), PetWorldGuid::guid);
    let had_bar = super::pet_spell::retire_cooldowns(ctx, owner.guid, old);
    let initial = previous.is_none() && !had_bar && owner.guid < REBUILT;
    loop {
        keys.owner_guid().delete(owner.guid);
        let key = keys
            .insert(PetWorldGuid {
                serial: 0,
                owner_guid: owner.guid,
                initial,
                hunter_pet_id,
            })
            .guid();
        if hunter_pet_id == 0 {
            return key;
        }
        // A creature's summon inherits its spawn key. Skip that reservation,
        // occupied counters after wrap, and the owner's mini-pet slot.
        let creature = guid::compose(guid::UNIT, guid::low(key));
        if guid::creature_spawn_id(key) != 0
            && key != old
            && !super::mini_pet::is_mini_pet(key, owner.guid)
            && ctx.db.game_world_entity().guid().find(key).is_none()
            && ctx.db.game_creature_spawn().guid().find(creature).is_none()
        {
            return key;
        }
    }
}

/// For an entity whose owner link is already known. Incoming commands must match
/// the current world GUID exactly, even if an older GUID is in the same namespace.
pub(crate) fn is_pet_guid(unit: u64, owner: u64) -> bool {
    unit == pet_guid_for(owner)
        || (owner != 0
            && guid::high(owner) == 0
            && guid::high(unit) == guid::PET
            && !super::mini_pet::is_mini_pet(unit, owner))
}

// DoSummonGuardian creates a Pet(GUARDIAN_PET). A totem or a charmed creature
// also has an owner but lacks both the owner's pet guid and a guardian record.
pub(crate) fn is_pet(guid: u64, owner: u64, guardian: impl FnOnce() -> bool) -> bool {
    owner != 0
        && (is_pet_guid(guid, owner) || super::mini_pet::is_mini_pet(guid, owner) || guardian())
}

#[table(accessor = game_pet_command, name = "volatile_game_pet_command")]
pub struct PetCommand {
    #[primary_key]
    pub owner_guid: u64,
    pub command: u8,
    pub react: u8,

    pub command_target: u64,
    #[default(None::<PetStayPosition>)]
    pub stay: Option<PetStayPosition>,
    /// An explicit Follow suppresses retaliation until the pet reaches its owner.
    #[default(false)]
    pub command_follow: bool,
    /// A chase interrupted Follow. Keep this even if combat deletes the victim row.
    #[default(false)]
    pub resume_follow: bool,
    /// The owner can still address its pet after combat tears down the live unit.
    #[default(None::<PetCorpse>)]
    pub corpse: Option<PetCorpse>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct PetStayPosition {
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct PetCorpse {
    pub hunter_pet_id: u64,
    pub decay_ms: u64,
    pub at: PetStayPosition,
}

impl PetCorpse {
    fn present(&self, now_ms: u64, map: u32, instance: u64, pos: crate::world::Position) -> bool {
        now_ms < self.decay_ms
            && (map, instance) == (self.at.map_id, self.at.instance_id)
            && (pos.x - self.at.x)
                .hypot(pos.y - self.at.y)
                .hypot(pos.z - self.at.z)
                <= 120.0
    }
}

// Pet::SetDeathState keeps a Hunter pet for an hour and a summoned pet for 15 seconds.
pub(super) fn remember_corpse(ctx: &ReducerContext, live: &WorldEntity, hunter_pet_id: u64) {
    if !super::pet_power::is_character_pet(live) {
        return;
    }
    let pos = crate::world::position(ctx, live);
    let mut row = current_orders(ctx, live.owner_guid);
    row.command_target = 0;
    row.corpse = Some(PetCorpse {
        hunter_pet_id,
        decay_ms: crate::time::now_ms(ctx).saturating_add(if hunter_pet_id == 0 {
            15_000
        } else {
            3_600_000
        }),
        at: PetStayPosition {
            map_id: live.map_id,
            instance_id: live.instance_id,
            x: pos.x,
            y: pos.y,
            z: pos.z,
        },
    });
    set_pet_command(ctx, row);
}

/// Once a corpse decays or its owner leaves, coming back cannot recover it.
pub(super) fn expire_corpses(ctx: &ReducerContext) {
    let now = crate::time::now_ms(ctx);
    let commands = ctx.db.game_pet_command();
    for row in commands.iter() {
        let Some(corpse) = row.corpse else { continue };
        let owner = ctx.db.game_world_entity().guid().find(row.owner_guid);
        if !owner.is_some_and(|owner| {
            corpse.present(
                now,
                owner.map_id,
                owner.instance_id,
                crate::world::position(ctx, &owner),
            )
        }) {
            forget_orders(ctx, row.owner_guid);
        }
    }
}

pub(super) fn corpse(ctx: &ReducerContext, owner: &WorldEntity) -> Option<PetCorpse> {
    let corpse = current_orders(ctx, owner.guid).corpse?;
    corpse
        .present(
            crate::time::now_ms(ctx),
            owner.map_id,
            owner.instance_id,
            crate::world::position(ctx, owner),
        )
        .then_some(corpse)
}

crate::character_owned!(delete, fn sweep_delete_game_pet_command(ctx, character_guid) {
    forget_orders(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_pet_command());

// Match CMSG_PET_ACTION.data and SMSG_PET_SPELLS command numbering.
pub(crate) const CMD_STAY: u8 = 0;
pub(crate) const CMD_FOLLOW: u8 = 1;
pub(crate) const CMD_ATTACK: u8 = 2;
const CMD_DISMISS: u8 = 3;
pub(crate) const REACT_PASSIVE: u8 = 0;
pub(crate) const REACT_DEFENSIVE: u8 = 1;
pub(crate) const REACT_AGGRESSIVE: u8 = 2;
const GUARDIAN_AGGRO_SEEK_YD: f32 = 10.0;

pub(crate) fn pet_command_state(ctx: &ReducerContext, owner_guid: u64) -> (u8, u8, u64) {
    let (command, react, target) = orders(ctx, owner_guid);
    (
        if target == 0 { command } else { CMD_ATTACK },
        react,
        target,
    )
}

/// CharmInfo keeps Stay or Follow while a separate attack order overrides it for the AI.
pub(crate) fn orders(ctx: &ReducerContext, owner_guid: u64) -> (u8, u8, u64) {
    let row = current_orders(ctx, owner_guid);
    (row.command, row.react, row.command_target)
}

pub(crate) fn current_orders(ctx: &ReducerContext, owner_guid: u64) -> PetCommand {
    let mut row = ctx
        .db
        .game_pet_command()
        .owner_guid()
        .find(owner_guid)
        .unwrap_or(PetCommand {
            owner_guid,
            command: CMD_FOLLOW,
            react: REACT_DEFENSIVE,
            command_target: 0,
            stay: None,
            command_follow: false,
            resume_follow: false,
            corpse: None,
        });
    // Older rows stored Attack in place of the movement command.
    if row.command != CMD_STAY {
        row.command = CMD_FOLLOW;
    }
    row
}

fn set_pet_command(ctx: &ReducerContext, row: PetCommand) {
    let owner_guid = row.owner_guid;
    let t = ctx.db.game_pet_command();
    if t.owner_guid().find(owner_guid).is_some() {
        t.owner_guid().update(row);
    } else {
        t.insert(row);
    }
}

/// Gives the Character's pet or charm its command and reaction with no attack order.
pub(crate) fn give_orders(ctx: &ReducerContext, owner_guid: u64, command: u8, react: u8) {
    retire_corpse(ctx, owner_guid);
    set_pet_command(
        ctx,
        PetCommand {
            owner_guid,
            command,
            react,
            command_target: 0,
            stay: None,
            command_follow: false,
            resume_follow: false,
            corpse: None,
        },
    );
}

pub(crate) fn forget_orders(ctx: &ReducerContext, owner_guid: u64) {
    retire_corpse(ctx, owner_guid);
    ctx.db.game_pet_command().owner_guid().delete(owner_guid);
}

pub(super) fn clear_corpse_marker(ctx: &ReducerContext, owner: u64) {
    let mut orders = current_orders(ctx, owner);
    orders.corpse = None;
    set_pet_command(ctx, orders);
}

/// Retire only the corpse belonging to these orders, before allocating another pet GUID.
pub(super) fn retire_corpse(ctx: &ReducerContext, owner: u64) {
    if !ctx
        .db
        .game_pet_command()
        .owner_guid()
        .find(owner)
        .is_some_and(|row| row.corpse.is_some())
    {
        return;
    }
    ctx.db.game_pet_command().owner_guid().delete(owner);
    let guid = last_pet_guid(ctx, owner);
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|pet| pet.owner_guid == owner && pet.dead)
    {
        super::despawn_creature_entity(ctx, guid);
    }
}

pub(super) fn is_valid_pet_target(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet_guid: u64,
    target: &WorldEntity,
) -> bool {
    if super::guardian::is_guardian(ctx, pet_guid) {
        return target.guid != pet_guid
            && target.guid != owner.guid
            && !target.dead
            && target.map_id == owner.map_id
            && target.instance_id == owner.instance_id
            && target.unit_flags & 0x0000_0202 == 0
            && crate::combat::is_hostile_target(ctx, owner, target);
    }
    !disabled_by_mount(ctx, owner, pet_guid)
        && attack_refusal(ctx, owner, pet_guid, target, false).is_none()
}

#[derive(Clone, Copy)]
pub(crate) enum AttackRefusal {
    Missing,
    Invalid,
    NoPath,
}

fn attack_refusal(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet_guid: u64,
    target: &WorldEntity,
    explicit_order: bool,
) -> Option<AttackRefusal> {
    if target.map_id != owner.map_id || target.instance_id != owner.instance_id {
        return Some(AttackRefusal::Missing);
    }
    if target.dead
        || target.guid == owner.guid
        || target.guid == pet_guid
        || target.owner_guid == owner.guid
        || !crate::combat::flags_allow_harm(ctx, owner, target)
        || super::eventai::movement::returning_home(ctx, target.guid)
    {
        return Some(AttackRefusal::Invalid);
    }
    let allowed = if target.is_player() {
        !target.godmode && crate::combat::is_hostile_target(ctx, owner, target)
    } else {
        crate::combat::may_harm(ctx, owner, target)
    };
    if !allowed
        || (explicit_order
            && crate::spell::auras_on(ctx, owner.guid)
                .any(|aura| pacifies_owner(aura.eff_kind, aura.eff_p1)))
    {
        return Some(AttackRefusal::Invalid);
    }
    let transport = |guid| crate::transport::passenger(ctx, guid).map(|p| p.transport_entry);
    (transport(pet_guid) != transport(target.guid)).then_some(AttackRefusal::NoPath)
}

/// vmangos `Pet::IsEnabled`: a pet's bar takes no order while its owner is mounted.
pub(crate) fn bar_enabled(ctx: &ReducerContext, pet: &WorldEntity) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(pet.owner_guid)
        .is_none_or(|owner| !disabled_by_mount(ctx, &owner, pet.guid))
}

/// Whether `owner`'s mount disables `pet_guid`: only a real pet has vmangos `Pet::IsEnabled`, so
/// a creature `owner` charms stays enabled.
pub(crate) fn disabled_by_mount(ctx: &ReducerContext, owner: &WorldEntity, pet_guid: u64) -> bool {
    owner.mount_display_id != 0 && !crate::spell::charm::is_charmed(ctx, pet_guid)
}

/// vmangos `Pet::SetEnabled`: mounting calls the pet off and disables its bar, and dismounting
/// enables it again.
pub(crate) fn owner_mount_changed(ctx: &ReducerContext, owner: &WorldEntity) {
    let Some(pet) = pet_of(ctx, owner.guid) else {
        return;
    };
    if owner.mount_display_id != 0 {
        call_off(ctx, pet.guid);
        cancel_attack_order(ctx, owner.guid);
    }
    crate::native::pet::mode_changed(ctx, &pet);
}

/// PetAI::MoveInLineOfSight measures center distance but allows both model radii vertically.
fn in_sight_range(distance_sq: f32, height: f32, radii: f32, range: f32) -> bool {
    height.abs() <= 3.0 + radii && distance_sq < range * range
}

fn nearest_hostile_near(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet: &WorldEntity,
) -> Option<u64> {
    use super::ai::{aggro_radius, stealth_response, StealthResponse};
    use crate::combat::reach::bounding_radius;
    use crate::modifiers::{aura_amounts, concealment, detection};

    let guardian = super::guardian::is_guardian(ctx, pet.guid);
    if !guardian && disabled_by_mount(ctx, owner, pet.guid) {
        return None;
    }
    let at = crate::world::position(ctx, pet);
    let templates = ctx.db.game_creature_template();
    let (tuned, range_mod, detect, search) = if guardian {
        (0., 0.0, 0, GUARDIAN_AGGRO_SEEK_YD)
    } else {
        let tuned = templates
            .entry()
            .find(pet.entry)
            .map_or(0., |t| t.detection_range());
        let (range_mod, detect) = detection(aura_amounts(ctx, pet.guid), pet.level);
        // Creature::SelectNearestHostileUnitInAggroRange includes the full 25-yard level bonus.
        let search = aggro_radius(25, 0, tuned, 0.0);
        (tuned, range_mod, detect, search)
    };
    let mut best = None;
    for target in
        crate::helpers::area_candidates(ctx, pet.map_id, pet.instance_id, at.x, at.y, search)
    {
        if target.guid == pet.guid
            || target.guid == owner.guid
            || target.dead
            || !target.detectable_at(crate::time::now_ms(ctx))
        {
            continue;
        }
        if pet.has_trait(constants::creature_traits::PVP_PROXIMITY_ONLY)
            && target.unit_flags & constants::unit_flags::PVP == 0
            && (target.is_player() || target.has_character_owner())
        {
            continue;
        }
        let there = crate::world::position(ctx, &target);
        let distance_sq = there.dist_sq(&at);
        if distance_sq > search * search
            || best.is_some_and(|best| (distance_sq, target.guid) >= best)
        {
            continue;
        }
        if guardian {
            if !is_valid_pet_target(ctx, owner, pet.guid, &target) {
                continue;
            }
        } else {
            if !crate::combat::is_hostile_target(ctx, owner, &target)
                || (!target.is_player()
                    && templates
                        .entry()
                        .find(target.entry)
                        .is_some_and(|t| t.civilian))
            {
                continue;
            }
            let (detected, stealth) = concealment(aura_amounts(ctx, target.guid));
            let range = aggro_radius(pet.level, target.level, tuned, range_mod + detected);
            let dz = (at.z - there.z).abs();
            let radii = if dz > 3.0 {
                bounding_radius(ctx, pet) + bounding_radius(ctx, &target)
            } else {
                0.0
            };
            if !in_sight_range(distance_sq, dz, radii, range) {
                continue;
            }
            if let Some(skill) = stealth {
                let front =
                    crate::geometry::is_facing(at.x, at.y, at.orientation, there.x, there.y);
                if stealth_response(
                    pet.level,
                    target.level,
                    detect,
                    skill,
                    front,
                    distance_sq.sqrt(),
                ) != StealthResponse::Detect
                {
                    continue;
                }
            }
            if !super::pet_spell::can_attack(ctx, pet, owner, &target)
                || !crate::nav::unit_los(ctx, pet, at.point(), target.guid, there.point())
            {
                continue;
            }
        }
        best = Some((distance_sq, target.guid));
    }
    best.map(|(_, guid)| guid)
}

pub(crate) fn apply_pet_command(
    ctx: &ReducerContext,
    owner_guid: u64,
    data: u32,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    let pet = controlled(ctx, owner_guid)
        .or_else(|| crate::spell::charm::commanded_character(ctx, owner_guid))
        .ok_or_else(|| "no pet".to_string())?;
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .ok_or_else(|| "no owner".to_string())?;
    command(ctx, &owner, pet, data, target_guid);
    Ok(())
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScriptPetCommand {
    Stay,
    Follow,
    Attack,
    Dismiss,
}

impl ScriptPetCommand {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "stay" => Ok(Self::Stay),
            "follow" => Ok(Self::Follow),
            "attack" => Ok(Self::Attack),
            "dismiss" => Ok(Self::Dismiss),
            _ => Err(format!("invalid pet command: {value}")),
        }
    }
}

/// Map::ScriptCommand_SetCommandState fails only for a missing or non-creature source.
/// Unit::HandlePetCommand ignores creatures without CharmInfo or a present owner.
pub(crate) fn script_command(
    ctx: &ReducerContext,
    guid: u64,
    state: ScriptPetCommand,
    target: u64,
) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(pet) = entities.guid().find(guid).filter(|unit| !unit.is_player()) else {
        return false;
    };
    let Some(owner) = entities.guid().find(pet.owner_guid) else {
        return true;
    };
    if !crate::helpers::in_same_partition(&owner, pet.map_id, pet.instance_id) {
        return true;
    }
    let id = match state {
        ScriptPetCommand::Stay => CMD_STAY,
        ScriptPetCommand::Follow => CMD_FOLLOW,
        ScriptPetCommand::Attack => CMD_ATTACK,
        ScriptPetCommand::Dismiss => CMD_DISMISS,
    };
    let guardian = super::guardian::is_guardian(ctx, guid);
    if guardian || commanded(ctx, &owner, guid).is_some() {
        if id == CMD_ATTACK || id == CMD_DISMISS {
            if guardian {
                // Guardians share no command bar with the owner's primary pet.
                if id == CMD_DISMISS {
                    super::despawn_creature_entity(ctx, guid);
                } else if let Some(unit) = entities.guid().find(target) {
                    if let Some(reason) = attack_refusal(ctx, &owner, guid, &unit, true) {
                        crate::native::pet::attack_failed(ctx, owner.guid, reason);
                    } else {
                        take_victim(ctx, guid, target);
                        super::cycle::start_pet_chase(ctx, &pet, target);
                        crate::native::pet::attack_started(ctx, owner.guid, guid, false);
                    }
                } else {
                    crate::native::pet::attack_failed(ctx, owner.guid, AttackRefusal::Missing);
                }
            } else {
                command(
                    ctx,
                    &owner,
                    pet,
                    (u32::from(ACT_COMMAND) << 24) | u32::from(id),
                    target,
                );
            }
            return true;
        }
        let orders = (!guardian).then(|| current_orders(ctx, pet.owner_guid));
        movement_order(ctx, pet, id, orders);
    }
    true
}

/// Unit::UpdateSpeed normalizes a player pet's combat speed after patch 1.9.
const PET_RUN_RATE: f32 = 1.14286;

pub(crate) fn attack_run_speed(ctx: &ReducerContext, guid: u64) -> f32 {
    crate::modifiers::effective_move_speed(ctx, guid, constants::speeds::RUN) * PET_RUN_RATE
}

/// Unit::UpdateSpeed: a following pet out of combat takes its owner's run, walk and swim rates;
/// otherwise a Character's pet takes its own rates times `PET_RUN_RATE`. A Character's walk
/// rate is 1, and no Aura moves a walk rate.
fn change_speed(ctx: &ReducerContext, pet: &WorldEntity, following: bool) {
    use crate::modifiers::{aura_amounts, effective_move_speed, swim_speed};
    use constants::speeds::{RUN, SWIM};

    let (run, swim) = if following {
        (
            effective_move_speed(ctx, pet.owner_guid, RUN),
            crate::native::movement_orders::confirmed(
                ctx,
                pet.owner_guid,
                lyracore_protocol::codec::ObservedSpeed::Swim,
            )
            .unwrap_or_else(|| swim_speed(SWIM, aura_amounts(ctx, pet.owner_guid))),
        )
    } else {
        (
            attack_run_speed(ctx, pet.guid),
            swim_speed(SWIM, aura_amounts(ctx, pet.guid)) * PET_RUN_RATE,
        )
    };
    crate::native::pet::speed_changed(ctx, pet.guid, run, walk_speed(following), swim);
}

pub(crate) fn walk_speed(following: bool) -> f32 {
    if following {
        constants::speeds::WALK
    } else {
        constants::speeds::WALK * PET_RUN_RATE
    }
}

/// Stay movement aims at the saved horizontal point. Ground navigation supplies the height.
pub(super) fn away_from_stay(x: f32, y: f32, stay_x: f32, stay_y: f32) -> bool {
    (x - stay_x).hypot(y - stay_y) > 0.01
}

pub(super) fn reached_owner(ctx: &ReducerContext, owner_guid: u64) {
    let mut row = current_orders(ctx, owner_guid);
    if row.command_follow || row.resume_follow {
        row.command_follow = false;
        row.resume_follow = false;
        set_pet_command(ctx, row);
    }
}

fn movement_order(ctx: &ReducerContext, mut pet: WorldEntity, id: u8, orders: Option<PetCommand>) {
    let possessed = pet.unit_flags & constants::unit_flags::POSSESSED != 0;
    let player_pet = super::pet_power::is_character_pet(&pet);
    // Follow can already be within the hold radius. Stop the old chase even if no leg replaces it.
    if (id == CMD_STAY || player_pet)
        && !possessed
        && super::leg::place_where_rendered(ctx, &mut pet)
    {
        pet.leg_ends_ms = 0;
        super::leg::halt(ctx, &pet);
        pet = pet.update(ctx);
    }
    if let Some(mut row) = orders {
        if id == CMD_FOLLOW
            && player_pet
            && !possessed
            && (row.command_target != 0 || pet.target_guid != 0 || row.command != CMD_FOLLOW)
        {
            change_speed(ctx, &pet, true);
        }
        row.command_follow = id == CMD_FOLLOW && player_pet && !possessed;
        row.resume_follow = false;
        row.command = id;
        row.command_target = 0;
        row.stay = (id == CMD_STAY).then(|| {
            let pose = crate::world::position(ctx, &pet);
            PetStayPosition {
                map_id: pet.map_id,
                instance_id: pet.instance_id,
                x: pose.x,
                y: pose.y,
                z: pose.z,
            }
        });
        set_pet_command(ctx, row);
    } else {
        super::eventai::mobility::set_guardian_stay(ctx, pet.guid, id == CMD_STAY);
    }
    if id == CMD_FOLLOW && !possessed {
        call_off(ctx, pet.guid);
        crate::spell::interrupt_non_melee_spells(ctx, pet.guid, 0);
        if !pet.is_player() {
            super::cycle::start_follow(ctx, pet.guid, pet.instance_id);
        }
    }
}

// HandlePetCommand checks SPELL_AURA_MOD_PACIFY specifically. The importer keeps
// the source Aura in the low byte even though several controls share M_POLY.
fn pacifies_owner(kind: u8, source: i32) -> bool {
    const MOD_PACIFY: i32 = 25;
    kind == crate::spell::A_CONTROL && source & 0xff == MOD_PACIFY
}

pub(crate) fn command(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet: WorldEntity,
    data: u32,
    target_guid: u64,
) {
    let _recipients = crate::native::hold_recipients();
    let _reads = crate::pass::hold_reads();
    let owner_guid = owner.guid;
    if pet.dead
        || pet.map_id != owner.map_id
        || pet.instance_id != owner.instance_id
        || disabled_by_mount(ctx, owner, pet.guid)
    {
        return;
    }
    let possessed = pet.unit_flags & constants::unit_flags::POSSESSED != 0;
    let flag = (data >> 24) as u8;
    let Ok(id) = u8::try_from(data & 0x00FF_FFFF) else {
        return;
    };
    let mut row = current_orders(ctx, owner_guid);
    match flag {
        ACT_COMMAND => match id {
            CMD_STAY | CMD_FOLLOW => {
                movement_order(ctx, pet, id, Some(row));
            }
            CMD_ATTACK => {
                // Unit::HandlePetCommand validates before changing any existing order.
                let refusal = ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(target_guid)
                    .map_or(Some(AttackRefusal::Missing), |target| {
                        attack_refusal(ctx, owner, pet.guid, &target, true)
                    });
                if let Some(reason) = refusal {
                    crate::native::pet::attack_failed(ctx, owner_guid, reason);
                    return;
                }
                if !possessed
                    && row.command_target == target_guid
                    && ctx
                        .db
                        .game_melee_attack()
                        .attacker_guid()
                        .find(pet.guid)
                        .is_some_and(|row| row.target_guid == target_guid)
                {
                    return;
                }
                // Unit.cpp:8715–8730 restarts even an automatic attack on this
                // victim. Only an already commanded, unpossessed repeat is silent.
                if !pet.is_player()
                    && crate::MeleeAttack::delete(ctx, pet.guid)
                    && ctx
                        .db
                        .game_melee_attack()
                        .attacker_guid()
                        .find(pet.guid)
                        .is_some()
                {
                    // A callback has already supplied a replacement.
                    return;
                }
                row.command_follow = false;
                row.resume_follow =
                    super::pet_power::is_character_pet(&pet) && row.command == CMD_FOLLOW;
                row.command_target = target_guid;
                set_pet_command(ctx, row);
                if pet.is_player() {
                    crate::spell::charm::command_attack(ctx, &pet, target_guid);
                } else {
                    take_victim(ctx, pet.guid, target_guid);
                    super::cycle::start_pet_chase(ctx, &pet, target_guid);
                }
                let summoned = !pet.is_player()
                    && !crate::spell::charm::is_charmed(ctx, pet.guid)
                    && super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned;
                crate::native::pet::attack_started(ctx, owner_guid, pet.guid, summoned);
            }
            // vmangos `Unit::HandlePetCommand`: Dismiss frees a charm, as `Unit::Uncharm`.
            CMD_DISMISS => {
                if pet.is_player() || crate::spell::charm::is_character_charm(&pet) {
                    crate::spell::charm::release(ctx, pet.guid);
                } else if super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned {
                    despawn_pets(ctx, owner_guid);
                }
            }
            _ => {}
        },
        ACT_REACTION if id <= REACT_AGGRESSIVE => {
            // vmangos `HandlePetAction`: Passive calls the pet off, and its attack order ends.
            if id == REACT_PASSIVE {
                row.command_target = 0;
            }
            row.react = id;
            set_pet_command(ctx, row);
            if id == REACT_PASSIVE {
                call_off(ctx, pet.guid);
            }
            super::pet_training::remember_react(ctx, &pet, id);
        }
        _ => {}
    }
}

/// A built pet takes the react state it left the world with.
pub(super) fn restore_react(ctx: &ReducerContext, owner_guid: u64, react: u8) {
    let mut row = current_orders(ctx, owner_guid);
    if row.react != react {
        row.react = react;
        set_pet_command(ctx, row);
    }
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_pet_command(
    ctx: &ReducerContext,
    owner_guid: u64,
    data: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(apply_pet_command(ctx, owner_guid, data, target_guid)?)
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_dismiss_pet(ctx: &ReducerContext, owner_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    dismiss_live_pet(ctx, owner_guid);
    Ok(())
}

/// The summoner retains the pet slot even while another unit commands it.
pub(crate) fn summoned_pet(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    if owner_guid == 0 {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(last_pet_guid(ctx, owner_guid))
        .filter(|pet| !pet.dead || current_orders(ctx, owner_guid).corpse.is_none())
        .filter(|pet| {
            pet.owner_guid == owner_guid
                || crate::spell::charm::held(ctx, pet.guid)
                    .is_some_and(|charm| charm.summoner_guid == owner_guid)
        })
}

pub(crate) fn pet_of(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    summoned_pet(ctx, owner_guid).filter(|pet| pet.owner_guid == owner_guid)
}

/// The unit a Character commands: its pet, else the creature it charmed or possessed.
pub(crate) fn controlled(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    pet_of(ctx, owner_guid).or_else(|| {
        let charm = crate::spell::charm::charm_of(ctx, owner_guid)?;
        crate::spell::charm::charmed_creature(ctx, owner_guid, charm.charmed_guid)
    })
}

/// Pet handlers resolve the requested creature on the controller's map and Instance.
pub(crate) fn commanded(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    unit_guid: u64,
) -> Option<WorldEntity> {
    pet_of(ctx, owner.guid)
        .filter(|pet| pet.guid == unit_guid)
        .or_else(|| crate::spell::charm::charmed_creature(ctx, owner.guid, unit_guid))
        .filter(|unit| crate::helpers::in_same_partition(unit, owner.map_id, owner.instance_id))
}

/// The pet a spell aimed at the caster's pet reaches; vmangos `Unit::GetPet` looks on its map.
pub(crate) fn caster_pet(ctx: &ReducerContext, caster: &WorldEntity) -> Option<WorldEntity> {
    summoned_pet(ctx, caster.guid)
        .filter(|pet| (pet.map_id, pet.instance_id) == (caster.map_id, caster.instance_id))
}

/// vmangos `Spell::CheckCast` for a spell aimed at the caster's pet: it needs a live pet that
/// sees the caster, and a pet corpse reports a dead target.
pub(crate) fn check_caster_pet(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    ignores_line_of_sight: bool,
) -> Result<(), CastGateRefusal> {
    let pet = caster_pet(ctx, caster);
    if let Some(pet) = pet.as_ref().filter(|pet| !pet.dead) {
        let sees_caster = ignores_line_of_sight
            || crate::nav::unit_los(
                ctx,
                pet,
                crate::world::position(ctx, pet).point(),
                caster.guid,
                crate::world::position(ctx, caster).point(),
            );
        return if sees_caster {
            Ok(())
        } else {
            Err(CastGateRefusal::new(
                crate::spell::CastRefusalKind::NoLineOfSight,
                CastRefusalReason::NoLineOfSight,
                format!("the caster's pet {} is not in line of sight", pet.guid),
            ))
        };
    }
    let dead = pet.is_some() || corpse(ctx, caster).is_some();
    Err(if dead {
        CastGateRefusal::other(CastRefusalReason::TargetDead, "the caster's pet is dead")
    } else {
        CastGateRefusal::other(CastRefusalReason::NoPet, "the caster has no live pet")
    })
}

/// Removes the owner's live pet; a Hunter pet that was out stays dismissed until Call Pet.
pub(crate) fn despawn_pets(ctx: &ReducerContext, owner_guid: u64) {
    despawn_pets_on_departure(ctx, owner_guid);
    super::hunter_pet::dismiss_hunter_pet(ctx, owner_guid);
    super::current_summon::forget(ctx, owner_guid);
}

/// Saves the living pet as it is now. An owner without one keeps what the last save left.
pub(crate) fn save_pet(ctx: &ReducerContext, owner_guid: u64) {
    let Some(pet) = pet_of(ctx, owner_guid).filter(|pet| !pet.dead) else {
        return;
    };
    match super::live_pet_kind(ctx, pet.guid) {
        PetKind::Hunter { .. } => super::hunter_pet::save_hunter_pet(ctx, &pet),
        PetKind::Summoned => super::current_summon::save(ctx, &pet),
    }
}

/// Dismiss Pet (SPELL_EFFECT_DISMISS_PET): removes the caster's live pet, Hunter or summoned.
pub(crate) fn dismiss_live_pet(ctx: &ReducerContext, owner_guid: u64) {
    if summoned_pet(ctx, owner_guid).is_some() {
        despawn_pets(ctx, owner_guid);
    } else {
        retire_corpse(ctx, owner_guid);
    }
}

/// vmangos Pet::Unsummon(PET_SAVE_REAGENTS) tries each slot independently.
/// When bag space runs out, the order in Spell.dbc determines which items fit.
fn refund_reagents<E>(
    mut reagents: Vec<crate::SpellReagent>,
    mut store: impl FnMut(u32, u32) -> Result<(), E>,
) {
    reagents.sort_unstable_by_key(|row| row.id);
    for row in reagents {
        if row.item_entry != 0 && row.count != 0 {
            let _ = store(row.item_entry, row.count);
        }
    }
}

pub(crate) fn dismiss_with_reagent_refund(ctx: &ReducerContext, owner_guid: u64) {
    use crate::{game_live_pet_kind, game_spell_reagent, items};

    // Player::RemovePet includes the corpse while it still occupies the owner's slot.
    let Some(pet_guid) = pet_of(ctx, owner_guid).map(|pet| pet.guid).or_else(|| {
        let owner = ctx.db.game_world_entity().guid().find(owner_guid)?;
        corpse(ctx, &owner).map(|_| last_pet_guid(ctx, owner_guid))
    }) else {
        retire_corpse(ctx, owner_guid);
        return;
    };
    if let Some(kind) = ctx
        .db
        .game_live_pet_kind()
        .pet_guid()
        .find(pet_guid)
        .filter(|kind| kind.creating_spell != 0)
    {
        let reagents = ctx
            .db
            .game_spell_reagent()
            .by_spell()
            .filter(kind.creating_spell)
            .collect();
        refund_reagents(reagents, |entry, count| {
            items::grant_item_as(
                ctx,
                owner_guid,
                entry,
                count,
                None,
                items::ItemPush::FROM_NPC,
            )
        });
    }
    despawn_pets(ctx, owner_guid);
}

/// Whether the Character has a pet out that stands beyond sight of `place` on the same map. A
/// creature it charmed is no pet.
pub(crate) fn out_of_range(ctx: &ReducerContext, owner_guid: u64, place: [f32; 3]) -> bool {
    pet_of(ctx, owner_guid).is_some_and(|pet| {
        let at = crate::world::position(ctx, &pet);
        let range = lyracore_shared::spatial::DEFAULT_VISIBILITY_RADIUS
            + crate::combat::reach::bounding_radius(ctx, &pet);
        let [dx, dy, dz] = [at.x - place[0], at.y - place[1], at.z - place[2]];
        dx * dx + dy * dy + dz * dz > range * range
    })
}

/// Removes the live pet without dismissing it: it returns at world entry.
pub(crate) fn despawn_pets_on_departure(ctx: &ReducerContext, owner_guid: u64) {
    if let Some(pet) = summoned_pet(ctx, owner_guid).filter(|p| p.owner_guid != owner_guid) {
        crate::spell::charm::release(ctx, pet.guid);
    }
    if let Some(pet) = pet_of(ctx, owner_guid) {
        save_pet(ctx, owner_guid);
        super::despawn_creature_entity(ctx, pet.guid);
    }
    forget_orders(ctx, owner_guid);
}

/// A publish repair: each Character's pet still live under the unit guid it had before pets took
/// HIGHGUID_PET leaves as at logout, and a Hunter pet comes back at once under its new guid. A
/// summoned pet stays away until its owner summons it again. Returns how many pets left.
pub(crate) fn rekey_legacy_character_pets(ctx: &ReducerContext) -> u64 {
    let owners: Vec<u64> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(|entity| entity.is_player())
        .map(|entity| entity.guid)
        .collect();
    let mut rekeyed = 0;
    for owner_guid in owners {
        let Some(pet) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid::legacy_character_pet(owner_guid))
            .filter(|pet| pet.owner_guid == owner_guid)
        else {
            continue;
        };
        super::hunter_pet::save_hunter_pet(ctx, &pet);
        super::despawn_creature_entity(ctx, pet.guid);
        super::hunter_pet::restore_hunter_pet(ctx, owner_guid);
        rekeyed += 1;
    }
    rekeyed
}

pub(super) fn build_pet_entity(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    tmpl: &CreatureTemplate,
    pose: [f32; 4],
    hunter_pet_id: u64,
) -> WorldEntity {
    let mut pet = build_owned_pet(
        ctx,
        owner,
        tmpl,
        enter_world(ctx, owner, hunter_pet_id),
        pose,
    );
    // vmangos `Pet::InitStatsForLevel`: a Character's pet is player-controlled, as its owner is.
    pet.unit_flags = super::hunter_pet::inherit_control(pet.unit_flags, owner.unit_flags);
    crate::pvp::inherit_flag(owner, &mut pet);
    pet
}

pub(super) fn build_owned_pet(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    tmpl: &CreatureTemplate,
    pet_guid: u64,
    [x, y, z, orientation]: [f32; 4],
) -> WorldEntity {
    let spawn = CreatureSpawn {
        guid: pet_guid,
        entry: tmpl.entry,
        map_id: owner.map_id,
        x,
        y,
        z,
        orientation,
        respawn_at: crate::time::now(ctx),
        despawn_at: crate::time::now(ctx),
        instance_id: owner.instance_id,
        ..crate::world_rows::defaulted(pet_guid)
    };
    let mut pet = build_creature_entity(ctx, &spawn, tmpl, ctx.random(), owner.instance_id);
    pet.owner_guid = owner.guid;
    pet.forgo_rest();
    // vmangos `Pet::LoadPetFromDB` and `Unit::SummonPet`: every pet takes its owner's faction.
    pet.faction_template = owner.faction_template;
    pet
}

/// vmangos `PetAI::DoAttack`: the caster chase distance of a pet without melee.
const CASTER_CHASE_YD: f32 = 25.0;

/// vmangos `PetAI` holds entry 416 off; the Imp is the one NO_MELEE Character pet. 0 closes in.
pub(crate) fn pet_chase_distance(unit: &WorldEntity) -> f32 {
    if unit.has_trait(constants::creature_traits::NO_MELEE)
        && super::pet_power::is_character_pet(unit)
    {
        CASTER_CHASE_YD
    } else {
        0.0
    }
}

/// The faction a Character's pet takes from its owner; `None` for any other unit.
pub(super) fn owner_faction(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u32> {
    super::pet_power::is_character_pet(unit)
        .then(|| ctx.db.game_world_entity().guid().find(unit.owner_guid))
        .flatten()
        .map(|owner| owner.faction_template)
}

pub(crate) fn summon_pet(ctx: &ReducerContext, caster_guid: u64, entry: u32, spell_id: u32) {
    let entities = ctx.db.game_world_entity();
    let Some(caster) = entities.guid().find(caster_guid) else {
        return;
    };
    super::hunter_pet::delete_replaced_hunter_pet(ctx, caster_guid);
    despawn_pets(ctx, caster_guid);
    create_pet(ctx, &caster, entry, spell_id, None);
    save_pet(ctx, caster_guid);
}

// EffectSummon (28) cannot replace the caster's existing pet.
pub(crate) fn summon_if_empty(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    entry: u32,
    spell_id: u32,
    pose: [f32; 4],
) -> Option<u64> {
    if summoned_pet(ctx, caster.guid).is_some() {
        return None;
    }
    create_pet(ctx, caster, entry, spell_id, Some(pose));
    summoned_pet(ctx, caster.guid).map(|pet| pet.guid)
}

// FollowMovementGenerator inherits owner speed on its first update, after
// the summoning spell has sent its execution log.
pub(super) fn begin_follow(ctx: &ReducerContext, pet: WorldEntity) {
    if crate::pass::with_open(|pass| pass.following_pets.push(pet.guid)).is_none() {
        finish_follow(ctx, pet);
    }
}

pub(crate) fn finish_follow(ctx: &ReducerContext, pet: WorldEntity) {
    crate::native::pet::start_following(ctx, &pet);
    if super::mini_pet::is_mini_pet(pet.guid, pet.owner_guid) {
        super::mini_pet::initial_follow(ctx, pet);
    }
}

pub(super) fn place_beside(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet: &mut WorldEntity,
    angle: f32,
) {
    let home = super::totem::position(
        ctx,
        owner,
        pet,
        crate::world::position(ctx, owner).orientation + angle,
    );
    pet.place(home.x, home.y, home.z, crate::world::MoveClock::Unchanged)
        .unexplored();
}

pub(super) fn create_pet(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    entry: u32,
    spell_id: u32,
    at: Option<[f32; 4]>,
) {
    let caster_guid = caster.guid;
    let entities = ctx.db.game_world_entity();
    match ctx.db.game_creature_template().entry().find(entry) {
        Some(tmpl) => {
            let pose = at.unwrap_or_else(|| crate::world::position(ctx, caster).pose());
            let mut pet = build_pet_entity(ctx, caster, &tmpl, pose, 0);
            if at.is_none() {
                place_beside(ctx, caster, &mut pet, std::f32::consts::FRAC_PI_2);
            }
            pet.unit_bytes_2 |= 0x3800;
            let pools =
                super::pet_stats::init_level(ctx, &mut pet, PetKind::Summoned, caster.level)
                    .unwrap_or_else(|| super::pet_stats::template_pools(&pet));
            let pet_guid = pet.guid;
            super::mark_summoned_pet(ctx, &pet, spell_id, pools);
            super::spawn::insert_creature_entity(ctx, pet);
            if caster.is_player() {
                crate::spell::warlock::clear_sacrifice(ctx, caster_guid);
            }
            if let Some(pet) = entities.guid().find(pet_guid) {
                super::pet_spell::pet_built(ctx, &pet);
                if caster.is_player() {
                    begin_follow(ctx, pet);
                }
            }
            super::pet_stats::settle_vitals(ctx, pet_guid, std::convert::identity, true);
        }
        None => spacetimedb::log::info!(
            "E_SUMMON_PET: creature template {entry} not loaded — no pet summoned for {caster_guid}"
        ),
    }
}

pub(crate) fn owner_combat_target(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    guardian: bool,
) -> u64 {
    if let Some(row) = ctx.db.game_melee_attack().attacker_guid().find(owner.guid) {
        return row.target_guid;
    }
    if (guardian || !owner.is_player()) && owner.unit_flags & constants::unit_flags::IN_COMBAT != 0
    {
        return owner.target_guid;
    }
    0
}

pub(crate) fn may_attack(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet_guid: u64,
    target_guid: u64,
) -> bool {
    if target_guid == 0 {
        return false;
    }
    let entities = ctx.db.game_world_entity();
    let Some(owner) = entities.guid().find(owner_guid) else {
        return false;
    };
    entities
        .guid()
        .find(target_guid)
        .is_some_and(|target| is_valid_pet_target(ctx, &owner, pet_guid, &target))
}

/// Each hit sees the victim chosen by earlier hits in this update. A dead
/// victim may still have an attack row until combat cleanup runs.
fn retaliation_target(victim: Option<&WorldEntity>, attacker: u64) -> u64 {
    victim
        .filter(|unit| !unit.dead)
        .map_or(attacker, |unit| unit.guid)
}

/// PetAI::AttackedBy and OwnerAttackedBy are hit notifications. Attack timers can be
/// inherited from another target or armed during a ranged wind-up.
pub(crate) fn attacked_by(ctx: &ReducerContext, defended: u64, attacker: u64) {
    let entities = ctx.db.game_world_entity();
    let unit = match guid::high(defended) {
        0 => pet_of(ctx, defended),
        guid::PET => entities.guid().find(defended),
        _ => return,
    };
    let Some(unit) = unit.filter(super::pet_power::is_character_pet) else {
        return;
    };
    if unit.dead
        || unit.guid == attacker
        || unit.owner_guid == attacker
        || unit.unit_flags & constants::unit_flags::POSSESSED != 0
        || crate::spell::cannot_react(ctx, unit.guid)
    {
        return;
    }
    let previous = ctx.db.game_melee_attack().attacker_guid().find(unit.guid);
    let victim = previous
        .as_ref()
        .and_then(|row| entities.guid().find(row.target_guid));
    if retaliation_target(victim.as_ref(), attacker) != attacker
        || previous
            .as_ref()
            .is_some_and(|row| row.target_guid == attacker)
    {
        return;
    }
    let Some(owner) = entities
        .guid()
        .find(unit.owner_guid)
        .filter(|owner| !owner.dead)
    else {
        return;
    };
    let mut orders = current_orders(ctx, owner.guid);
    if let Some(previous) = previous {
        crate::MeleeAttack::delete(ctx, unit.guid);
        crate::spell::break_channel(ctx, unit.guid);
        if orders.command_target == previous.target_guid {
            orders.command_target = 0;
            set_pet_command(ctx, orders);
            orders = current_orders(ctx, owner.guid);
        }
    }
    if orders.react == REACT_PASSIVE || orders.command_target != 0 {
        return;
    }
    if orders.command_follow && !finish_return(ctx, &unit, &owner) {
        return;
    }
    let Some(enemy) = entities.guid().find(attacker) else {
        return;
    };
    if super::pet_spell::can_attack(ctx, &unit, &owner, &enemy) {
        take_victim(ctx, unit.guid, attacker);
        if orders.command != CMD_STAY {
            super::cycle::start_pet_chase(ctx, &unit, attacker);
        }
    }
}

pub(super) fn arrived(ctx: &ReducerContext, pet: &WorldEntity) {
    let orders = current_orders(ctx, pet.owner_guid);
    if orders.command_follow || orders.resume_follow {
        if let Some(owner) = ctx.db.game_world_entity().guid().find(pet.owner_guid) {
            finish_return(ctx, pet, &owner);
        }
    }
}

fn finish_return(ctx: &ReducerContext, pet: &WorldEntity, owner: &WorldEntity) -> bool {
    let radii = crate::combat::reach::bounding_radius(ctx, owner)
        + crate::combat::reach::bounding_radius(ctx, pet);
    if !crate::helpers::in_same_partition(pet, owner.map_id, owner.instance_id)
        || crate::world::distance_sq(ctx, pet, owner) >= super::cycle::follow_hold_sq(radii)
    {
        return false;
    }
    reached_owner(ctx, owner.guid);
    true
}

/// Check a current attack at every world update, including other movement slices.
pub(super) fn lost_target(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    super::pet_power::is_character_pet(unit)
        && !unit.dead
        && !crate::native::is_world_porting(ctx, unit.owner_guid)
        && !may_attack(ctx, unit.owner_guid, unit.guid, unit.target_guid)
        && ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(unit.guid)
            .is_some_and(|attack| attack.target_guid == unit.target_guid)
}

pub(crate) fn nearest_hostile_for(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet_guid: u64,
) -> Option<u64> {
    let entities = ctx.db.game_world_entity();
    let owner = entities.guid().find(owner_guid)?;
    let pet = entities.guid().find(pet_guid)?;
    nearest_hostile_near(ctx, &owner, &pet)
}

/// vmangos `AttackStop` and `InterruptNonMeleeSpells`: the pet drops its victim, cast and channel.
pub(crate) fn call_off(ctx: &ReducerContext, pet_guid: u64) {
    crate::combat::break_own_attacks(ctx, pet_guid);
    crate::spell::break_channel(ctx, pet_guid);
}

/// Gives a pet or a guardian its victim: a new melee row, or its row aimed at the new victim.
pub(crate) fn take_victim(ctx: &ReducerContext, guid: u64, victim: u64) {
    if super::eventai::movement::returning_home(ctx, victim) {
        return;
    }
    if super::guardian::is_guardian(ctx, guid)
        && crate::combat::arm_creature_engagement(ctx, guid, victim, true)
    {
        return;
    }
    let melee = ctx.db.game_melee_attack();
    let previous = melee.attacker_guid().find(guid);
    let starting = previous.is_none();
    match previous {
        Some(mut row) => {
            if row.target_guid != victim {
                row.target_guid = victim;
                crate::MeleeAttack::update(ctx, row);
            }
        }
        None => {
            crate::MeleeAttack::insert(
                ctx,
                crate::MeleeAttack {
                    attacker_guid: guid,
                    target_guid: victim,
                    last_swing_ms: 0,
                    ranged_spell_id: 0,
                    last_offhand_swing_ms: 0,
                    rout_ends_ms: 0,
                    rout_remaining_ms: None,
                    rout_resume_ms: 0,
                    pursuit_ends_ms: 0,
                    leash_x: 0.0,
                    leash_y: 0.0,
                    swing_error: 0,
                    swing_check_ms: 0,
                    swing_interval_ms: 0,
                    offhand_swing_interval_ms: 0,
                    unreachable_since_ms: 0,
                    chase_failed: false,
                    chase_sample: None,
                },
            );
        }
    }
    let entities = ctx.db.game_world_entity();
    if let Some(mut pet) = entities.guid().find(guid) {
        if starting && super::pet_power::is_character_pet(&pet) {
            let mut row = current_orders(ctx, pet.owner_guid);
            if row.command_target == 0 {
                if row.react == REACT_AGGRESSIVE {
                    crate::native::pet::attack_started(ctx, pet.owner_guid, guid, false);
                }
                if row.command == CMD_FOLLOW && !row.resume_follow {
                    row.resume_follow = true;
                    set_pet_command(ctx, row);
                }
            }
            change_speed(ctx, &pet, false);
        }
        if pet.target_guid != victim {
            pet.target_guid = victim;
            pet.update(ctx);
        }
    }
}

pub(crate) fn cancel_attack_order(ctx: &ReducerContext, owner_guid: u64) {
    let mut row = current_orders(ctx, owner_guid);
    if row.command_target != 0 {
        row.command_target = 0;
        set_pet_command(ctx, row);
    }
}

pub(crate) fn despawn_pet(ctx: &ReducerContext, pet_guid: u64) {
    ctx.db.game_pet_follow_check().pet_guid().delete(pet_guid);
    let Some(pet) = ctx.db.game_world_entity().guid().find(pet_guid) else {
        return;
    };
    if super::mini_pet::is_mini_pet(pet_guid, pet.owner_guid)
        || super::guardian::is_guardian(ctx, pet_guid)
    {
        super::despawn_creature_entity(ctx, pet_guid);
        return;
    }
    if pet.owner_guid == 0 || pet.guid != last_pet_guid(ctx, pet.owner_guid) {
        // A charmed creature whose charmer died or left is freed, not removed.
        if !crate::spell::charm::release(ctx, pet_guid) {
            spacetimedb::log::info!("despawn_pet: refusing malformed pet row guid={pet_guid}");
        }
        return;
    }
    // For a dead pet, or one whose owner died or left; vmangos saves a living pet out of slot.
    despawn_pets(ctx, pet.owner_guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pet_follow_waits_longer_only_on_long_straight_legs() {
        use lyracore_shared::movement_flags as mv;
        assert_eq!(follow_delay_ms(mv::FORWARD, 0), 100);
        assert_eq!(follow_delay_ms(mv::FORWARD, 350), 250);
        assert_eq!(follow_delay_ms(mv::FORWARD, 600), 500);
        assert_eq!(follow_delay_ms(mv::FORWARD, 4000), 1000);
        for flags in [mv::TURN_LEFT, mv::ON_TRANSPORT, mv::JUMPING, mv::SWIMMING] {
            assert_eq!(follow_delay_ms(mv::FORWARD | flags, 4000), 100);
        }
    }

    #[test]
    fn flight_refunds_try_each_summon_reagent_in_slot_order_even_after_a_full_bag() {
        let reagent = |slot: u64, item_entry, count| crate::SpellReagent {
            id: (697 << 3) | slot,
            spell_id: 697,
            item_entry,
            count,
        };
        let mut stored = Vec::new();
        refund_reagents(
            vec![reagent(5, 123, 2), reagent(0, 6265, 1), reagent(2, 456, 1)],
            |entry, count| {
                if entry == 456 {
                    return Err("bag full");
                }
                stored.push((entry, count));
                Ok(())
            },
        );
        assert_eq!(stored, [(6265, 1), (123, 2)]);
    }

    #[test]
    fn a_pet_corpse_expires_at_decay_or_outside_the_owners_leash() {
        let corpse = PetCorpse {
            hunter_pet_id: 0,
            decay_ms: 15_000,
            at: PetStayPosition {
                map_id: 1,
                instance_id: 7,
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        };
        let mut owner = crate::world::Position {
            x: 120.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        assert!(corpse.present(14_999, 1, 7, owner));
        assert!(!corpse.present(15_000, 1, 7, owner));
        assert!(!corpse.present(1, 1, 8, owner));
        owner.z = 1.0;
        assert!(!corpse.present(1, 1, 7, owner));
    }

    #[test]
    fn aggressive_sight_uses_strict_level_range_and_both_radii_for_height() {
        let range = super::super::ai::aggro_radius(15, 10, 0., 0.0);
        assert!(in_sight_range(624.99, -4.0, 1.0, range));
        assert!(!in_sight_range(625.0, 0.0, 1.0, range));
        assert!(!in_sight_range(100.0, 4.01, 1.0, range));
    }

    // The pet_commands Golden Trace: 2.5 following, and 2.85715 once the pet attacks.
    #[test]
    fn a_pet_walks_at_its_owners_rate_following_and_at_the_pet_rate_otherwise() {
        assert_eq!(walk_speed(true), 2.5);
        assert!((walk_speed(false) - 2.85715).abs() < 0.00001);
    }

    #[test]
    fn simultaneous_hits_keep_the_first_living_attacker_until_it_dies() {
        let mut first = crate::helpers::tests::entity(42, 0, 0, 0, 0);
        assert_eq!(retaliation_target(None, 42), 42);
        assert_eq!(retaliation_target(Some(&first), 7), 42);
        first.dead = true;
        assert_eq!(retaliation_target(Some(&first), 7), 7);
    }

    #[test]
    fn only_pacify_blocks_an_owners_attack_order() {
        use crate::spell::A_CONTROL;
        assert!(pacifies_owner(A_CONTROL, 25));
        assert!(pacifies_owner(A_CONTROL, 25 | 0x100));
        assert!(!pacifies_owner(A_CONTROL, 5)); // Confuse
        assert!(!pacifies_owner(A_CONTROL, 60)); // Pacify and Silence
        assert!(!pacifies_owner(0, 25));
    }

    #[test]
    fn hunter_guid_packs_the_pet_number_and_a_fresh_world_counter() {
        let mut key = PetWorldGuid {
            serial: 23,
            owner_guid: 7,
            initial: true,
            hunter_pet_id: 21,
        };
        assert_eq!(key.guid(), 0xf140_0000_1500_0017);
        assert!(is_pet_guid(key.guid(), 7));
        key.initial = false;
        key.serial += 1;
        assert_eq!(key.guid(), 0xf140_0000_1500_0018);
        key.hunter_pet_id = 0x1_0012_3456;
        assert_eq!(key.guid(), 0xf140_1234_5600_0018);
    }

    #[test]
    fn a_retrieved_pet_has_a_new_world_guid_separate_from_the_mini_pet() {
        let key = |serial, initial| {
            PetWorldGuid {
                serial,
                owner_guid: 7,
                initial,
                hunter_pet_id: 0,
            }
            .guid()
        };
        let original = key(1, true);
        let retrieved = key(2, false);
        assert_ne!(original, retrieved);
        assert_ne!(retrieved, key(3, false));
        assert_eq!(guid::high(retrieved), guid::PET);
        assert!(is_pet_guid(retrieved, 7));
        assert!(!is_pet_guid(original | (1 << 46), 7));
        assert!(!is_pet_guid(guid::creature(1, 2), 7));
    }

    #[test]
    fn a_player_owners_pet_uses_the_pet_namespace() {
        let owner = 7;
        assert_eq!(pet_guid_for(owner), guid::character_pet(owner));
        assert_eq!(guid::high(pet_guid_for(owner)), guid::PET);
        assert_eq!(pet_guid_for(owner) & 0xFFFF_FFFF, 7);
    }

    #[test]
    fn a_creature_owners_guardian_uses_the_pet_namespace() {
        let owner = guid::compose(guid::UNIT, 11);
        assert_eq!(guid::high(pet_guid_for(owner)), guid::PET);
    }
}
