use lyracore_shared::constants::{self, speeds};
use lyracore_shared::guid;
#[cfg(feature = "debug_reducers")]
use spacetimedb::reducer;
use spacetimedb::{table, ReducerContext, Table};

use crate::{
    game_creature_template, game_melee_attack, game_world_entity, CreatureTemplate, WorldEntity,
};

use super::hunter_pet::{PetKind, PetPresence};
use super::pet_spell::{ACT_COMMAND, ACT_REACTION};
use super::spawn::{build_creature_entity, CreatureSpawn};
use crate::spell::{CastGateRefusal, CastRefusalReason};

/// Every pet takes HIGHGUID_PET, as in vmangos. A creature's guardian keeps its owner's low part,
/// and a Character's pet its owner's guid under `guid::CHARACTER_PET_TAG`.
pub(crate) fn pet_guid_for(owner_guid: u64) -> u64 {
    if guid::is_creature(owner_guid) {
        guid::compose(guid::PET, guid::low(owner_guid))
    } else {
        guid::character_pet(owner_guid)
    }
}

#[table(accessor = game_pet_command)]
pub struct PetCommand {
    #[primary_key]
    pub owner_guid: u64,
    pub command: u8,
    pub react: u8,

    pub command_target: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_pet_command(ctx, character_guid) {
    ctx.db.game_pet_command().owner_guid().delete(character_guid);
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
const PET_AGGRO_SEEK_YD: f32 = 10.0;

pub(crate) fn pet_command_state(ctx: &ReducerContext, owner_guid: u64) -> (u8, u8, u64) {
    ctx.db
        .game_pet_command()
        .owner_guid()
        .find(owner_guid)
        .map(|r| (r.command, r.react, r.command_target))
        .unwrap_or((CMD_FOLLOW, REACT_DEFENSIVE, 0))
}

/// vmangos `Unit::UpdateSpeed` uses DEFAULT_NPC_RUN_SPEED_RATE for all three
/// movement types when a Character's pet leaves Follow.
pub(crate) const PET_RATE: f32 = 1.14286;

#[derive(Clone, Copy)]
pub(crate) struct PetSpeeds {
    pub run: f32,
    pub walk: f32,
    pub swim: f32,
}

impl PetSpeeds {
    pub const INITIAL: Self = Self {
        run: speeds::RUN * PET_RATE,
        walk: speeds::WALK,
        swim: speeds::SWIM,
    };

    pub fn current(ctx: &ReducerContext, pet: &WorldEntity) -> Self {
        let following = pet.target_guid == 0
            && pet_command_state(ctx, pet.owner_guid).0 == CMD_FOLLOW
            && !crate::combat::is_engaged(ctx, pet.guid);
        let (source, rate) = if following {
            (pet.owner_guid, 1.0)
        } else {
            (pet.guid, PET_RATE)
        };
        Self {
            run: crate::modifiers::effective_move_speed(ctx, source, speeds::RUN) * rate,
            walk: speeds::WALK * rate,
            swim: crate::modifiers::swim_speed(
                speeds::SWIM,
                crate::modifiers::aura_amounts(ctx, source),
            ) * rate,
        }
    }
}

fn set_pet_command(
    ctx: &ReducerContext,
    owner_guid: u64,
    command: u8,
    react: u8,
    command_target: u64,
) {
    let t = ctx.db.game_pet_command();
    let row = PetCommand {
        owner_guid,
        command,
        react,
        command_target,
    };
    if t.owner_guid().find(owner_guid).is_some() {
        t.owner_guid().update(row);
    } else {
        t.insert(row);
    }
}

/// Gives the Character's pet or charm its command and reaction with no attack order.
pub(crate) fn give_orders(ctx: &ReducerContext, owner_guid: u64, command: u8, react: u8) {
    set_pet_command(ctx, owner_guid, command, react, 0);
}

pub(crate) fn forget_orders(ctx: &ReducerContext, owner_guid: u64) {
    ctx.db.game_pet_command().owner_guid().delete(owner_guid);
}

fn is_valid_pet_target(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet_guid: u64,
    target_guid: u64,
) -> bool {
    if target_guid == 0 || target_guid == pet_guid || target_guid == owner.guid {
        return false;
    }
    match ctx.db.game_world_entity().guid().find(target_guid) {
        Some(t) => {
            if super::guardian::is_guardian(ctx, pet_guid) {
                return !t.dead
                    && t.map_id == owner.map_id
                    && t.instance_id == owner.instance_id
                    // UNIT_FLAG_NON_ATTACKABLE and UNIT_FLAG_IMMUNE_TO_NPC block guardians.
                    && t.unit_flags & 0x0000_0202 == 0
                    && crate::combat::is_hostile_target(ctx, owner, &t);
            }
            // vmangos `PetAI`: a pet whose owner is mounted attacks nothing.
            !disabled_by_mount(ctx, owner, pet_guid)
                && !t.dead
                && !t.is_player()
                && !crate::faction::is_friendly(ctx, owner.faction_template, t.faction_template)
        }
        None => false,
    }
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

fn nearest_hostile_near(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet: &WorldEntity,
) -> Option<u64> {
    let mut best: Option<(u64, f32)> = None;
    let guardian = super::guardian::is_guardian(ctx, pet.guid);
    if !guardian && disabled_by_mount(ctx, owner, pet.guid) {
        return None;
    }
    let pet_at = crate::world::position(ctx, pet);
    for e in crate::helpers::entities_near(
        ctx,
        pet.map_id,
        pet.instance_id,
        pet_at.x,
        pet_at.y,
        PET_AGGRO_SEEK_YD,
    ) {
        if e.guid == pet.guid || (!guardian && (e.owner_guid != 0 || e.is_player())) || e.dead {
            continue;
        }
        if (guardian && !is_valid_pet_target(ctx, owner, pet.guid, e.guid))
            || crate::faction::is_friendly(ctx, owner.faction_template, e.faction_template)
        {
            continue;
        }
        let d2 = crate::world::position(ctx, &e).dist_sq(&pet_at);
        if d2 <= PET_AGGRO_SEEK_YD * PET_AGGRO_SEEK_YD
            && best.map(|(_, bd)| d2 < bd).unwrap_or(true)
        {
            best = Some((e.guid, d2));
        }
    }
    best.map(|(g, _)| g)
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
    let flag = ((data >> 24) & 0xFF) as u8;
    let id = (data & 0x00FF_FFFF) as u8;
    let (cmd, react, cmd_target) = pet_command_state(ctx, owner_guid);
    let speeds = super::pet_power::is_character_pet(&pet).then(|| PetSpeeds::current(ctx, &pet));
    match flag {
        // vmangos `Unit::HandlePetCommand`: Follow calls off, Attack engages at once, Stay neither.
        ACT_COMMAND => match id {
            CMD_STAY => set_pet_command(ctx, owner_guid, CMD_STAY, react, 0),
            CMD_FOLLOW => {
                set_pet_command(ctx, owner_guid, CMD_FOLLOW, react, 0);
                call_off(ctx, pet.guid);
            }
            CMD_ATTACK => {
                if cmd == CMD_ATTACK && cmd_target == target_guid && pet.target_guid == target_guid
                {
                    return Ok(());
                }
                if !pet.is_player() && !may_attack(ctx, owner_guid, pet.guid, target_guid) {
                    return Ok(());
                }
                set_pet_command(ctx, owner_guid, CMD_ATTACK, react, target_guid);
                if pet.is_player() {
                    crate::spell::charm::command_attack(ctx, &pet, target_guid);
                } else {
                    take_victim(ctx, pet.guid, target_guid);
                    crate::native::pet::reaction(ctx, &pet, true);
                }
            }
            // vmangos `Unit::HandlePetCommand`: Dismiss frees a charm, as `Unit::Uncharm`.
            CMD_DISMISS => {
                if pet.is_player() || crate::spell::charm::is_character_charm(&pet) {
                    crate::spell::charm::release(ctx, pet.guid);
                } else if super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned {
                    despawn_pets(ctx, owner_guid);
                }
            }
            other => return Err(format!("unknown pet command id {other}").into()),
        },
        ACT_REACTION => {
            if id > REACT_AGGRESSIVE {
                return Err(format!("unknown pet react id {id}").into());
            }
            // vmangos `HandlePetAction`: Passive calls the pet off, and its attack order ends.
            if id == REACT_PASSIVE {
                let command = if cmd == CMD_ATTACK { CMD_FOLLOW } else { cmd };
                set_pet_command(ctx, owner_guid, command, id, 0);
                call_off(ctx, pet.guid);
            } else {
                set_pet_command(ctx, owner_guid, cmd, id, cmd_target);
            }
            super::pet_training::remember_react(ctx, &pet, id);
        }
        _ => {}
    }
    if let Some(old) = speeds {
        if let Some(mut current) = pet_of(ctx, owner_guid) {
            crate::native::pet::speeds_changed(ctx, &current, old);
            if flag == ACT_COMMAND && id == CMD_ATTACK && current.target_guid == target_guid {
                start_chase(ctx, current);
            } else if flag == ACT_COMMAND && matches!(id, CMD_FOLLOW | CMD_STAY) {
                super::leg::stop(ctx, &mut current);
                current.update(ctx);
            }
        }
    }
    Ok(())
}

/// A command starts pursuit immediately, between creature cycle firings.
fn start_chase(ctx: &ReducerContext, pet: WorldEntity) {
    use crate::combat::reach::{combat_reach, standing_reach_yd};
    if crate::spell::is_self_movement_suppressed(ctx, pet.guid)
        || crate::spell::is_non_melee_spell_casting(ctx, pet.guid)
        || pet.unit_flags & constants::unit_flags::POSSESSED != 0
    {
        return;
    }
    let Some(victim) = ctx.db.game_world_entity().guid().find(pet.target_guid) else {
        return;
    };
    let from = crate::world::position(ctx, &pet);
    let to = crate::world::position(ctx, &victim);
    let reach = standing_reach_yd(combat_reach(ctx, &pet), combat_reach(ctx, &victim));
    let gap = from.dist_sq(&to).sqrt();
    let stop = (reach - 0.5).max(pet_chase_distance(&pet));
    if gap <= reach.max(stop) {
        return;
    }
    let start = (from.x, from.y);
    let step = crate::nav::nav_step(
        ctx,
        pet.map_id,
        pet.instance_id,
        start,
        (to.x, to.y),
        gap,
        stop,
        from.z,
    );
    if let Some((x, y, duration)) =
        super::ai::leg_toward(start, step, PetSpeeds::current(ctx, &pet).run)
    {
        let course = super::leg::Course::on_ground(ctx, &pet, (x, y), to.z, duration, true);
        super::leg::start(ctx, pet, course);
    }
}

/// A built pet takes the react state it left the world with.
pub(super) fn restore_react(ctx: &ReducerContext, owner_guid: u64, react: u8) {
    let (command, held, target) = pet_command_state(ctx, owner_guid);
    if held != react {
        set_pet_command(ctx, owner_guid, command, react, target);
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
    Ok(apply_pet_command(ctx, owner_guid, data, target_guid)?)
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_dismiss_pet(ctx: &ReducerContext, owner_guid: u64) {
    dismiss_live_pet(ctx, owner_guid);
}

pub(crate) fn pet_of(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    if owner_guid == 0 {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(pet_guid_for(owner_guid))
        .filter(|pet| pet.owner_guid == owner_guid)
}

/// The unit a Character commands: its pet, else the creature it charmed or possessed.
pub(crate) fn controlled(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    pet_of(ctx, owner_guid).or_else(|| {
        let charm = crate::spell::charm::charm_of(ctx, owner_guid)?;
        crate::spell::charm::charmed_creature(ctx, owner_guid, charm.charmed_guid)
    })
}

/// `unit_guid` when it is the Character's pet or the creature it charmed or possessed.
pub(crate) fn commanded(
    ctx: &ReducerContext,
    owner_guid: u64,
    unit_guid: u64,
) -> Option<WorldEntity> {
    pet_of(ctx, owner_guid)
        .filter(|pet| pet.guid == unit_guid)
        .or_else(|| crate::spell::charm::charmed_creature(ctx, owner_guid, unit_guid))
}

/// The pet a spell aimed at the caster's pet reaches; vmangos `Unit::GetPet` looks on its map.
pub(crate) fn caster_pet(ctx: &ReducerContext, caster: &WorldEntity) -> Option<WorldEntity> {
    pet_of(ctx, caster.guid)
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
            || crate::nav::has_los(
                ctx,
                caster.map_id,
                caster.instance_id,
                crate::world::position(ctx, pet).point(),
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
    let dead = pet.is_some()
        || super::hunter_pet_for_owner(ctx, caster.guid)
            .is_some_and(|pet| PetPresence::of(pet.presence) == PetPresence::Dead);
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
}

/// Dismiss Pet (SPELL_EFFECT_DISMISS_PET): removes the caster's live pet, Hunter or summoned.
pub(crate) fn dismiss_live_pet(ctx: &ReducerContext, owner_guid: u64) {
    if pet_of(ctx, owner_guid).is_some() {
        despawn_pets(ctx, owner_guid);
    }
}

/// Removes the live pet without dismissing it: a Hunter pet left marked out returns at world entry.
pub(crate) fn despawn_pets_on_departure(ctx: &ReducerContext, owner_guid: u64) {
    if let Some(pet) = pet_of(ctx, owner_guid) {
        super::hunter_pet::save_hunter_pet(ctx, &pet);
        super::despawn_creature_entity(ctx, pet.guid);
    }
    ctx.db.game_pet_command().owner_guid().delete(owner_guid);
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
    [x, y, z, orientation]: [f32; 4],
) -> WorldEntity {
    let pet_guid = pet_guid_for(owner.guid);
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
    // vmangos `Pet::InitStatsForLevel`: a Character's pet is player-controlled, as its owner is.
    pet.unit_flags |= owner.unit_flags & constants::unit_flags::PLAYER_CONTROLLED;
    crate::pvp::inherit_flag(owner, &mut pet);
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

pub(crate) fn summon_pet(ctx: &ReducerContext, caster_guid: u64, entry: u32) {
    let entities = ctx.db.game_world_entity();
    let Some(caster) = entities.guid().find(caster_guid) else {
        return;
    };
    super::hunter_pet::delete_replaced_hunter_pet(ctx, caster_guid);
    despawn_pets(ctx, caster_guid);
    match ctx.db.game_creature_template().entry().find(entry) {
        Some(tmpl) => {
            let at = crate::world::position(ctx, &caster).pose();
            let mut pet = build_pet_entity(ctx, &caster, &tmpl, at);
            super::pet_stats::take_level(ctx, &mut pet, PetKind::Summoned, caster.level);
            let pet_guid = pet.guid;
            super::spawn::insert_creature_entity(ctx, pet);
            super::mark_summoned_pet(ctx, pet_guid);
            if let Some(pet) = entities.guid().find(pet_guid) {
                super::pet_spell::pet_built(ctx, &pet);
            }
            super::pet_stats::settle_vitals(ctx, pet_guid, std::convert::identity, true);
        }
        None => spacetimedb::log::info!(
            "E_SUMMON_PET: creature template {entry} not loaded — no pet summoned for {caster_guid}"
        ),
    }
}

pub(crate) fn owner_combat_target(ctx: &ReducerContext, owner: &WorldEntity) -> u64 {
    if let Some(row) = ctx.db.game_melee_attack().attacker_guid().find(owner.guid) {
        return row.target_guid;
    }
    if owner.unit_flags & constants::unit_flags::IN_COMBAT != 0 {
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
    ctx.db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .is_some_and(|owner| is_valid_pet_target(ctx, &owner, pet_guid, target_guid))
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
    match melee.attacker_guid().find(guid) {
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
                    pursuit_ends_ms: 0,
                    leash_x: 0.0,
                    leash_y: 0.0,
                    swing_error: 0,
                    swing_check_ms: 0,
                    swing_interval_ms: 0,
                    offhand_swing_interval_ms: 0,
                },
            );
        }
    }
    let entities = ctx.db.game_world_entity();
    if let Some(mut pet) = entities.guid().find(guid) {
        if pet.target_guid != victim {
            pet.target_guid = victim;
            pet.update(ctx);
        }
    }
}

pub(crate) fn cancel_attack_order(ctx: &ReducerContext, owner_guid: u64) {
    let (_, react, _) = pet_command_state(ctx, owner_guid);
    set_pet_command(ctx, owner_guid, CMD_FOLLOW, react, 0);
}

pub(crate) fn despawn_pet(ctx: &ReducerContext, pet_guid: u64) {
    let Some(pet) = ctx.db.game_world_entity().guid().find(pet_guid) else {
        return;
    };
    if super::guardian::is_guardian(ctx, pet_guid) {
        super::despawn_creature_entity(ctx, pet_guid);
        return;
    }
    if pet.owner_guid == 0 || pet.guid != pet_guid_for(pet.owner_guid) {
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
