use lyracore_shared::constants::unit_flags::PLAYER_CONTROLLED;
use lyracore_shared::spell::taxonomy::{E_REVIVE_PET, E_SUMMON_PET, E_TAME_CREATURE};
use spacetimedb::{reducer, table, ReducerContext, Table, TimeDuration, Timestamp};

use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{
    game_aura, game_creature_family, game_creature_spawn, game_creature_template, game_spell,
    game_spell_effect, game_world_entity, CreatureTemplate, Spell, SpellEffect, WorldEntity,
};

pub(crate) const CLASS_HUNTER: u8 = 3;
const INITIAL_HAPPINESS: u32 = 166_500;
const REVIVE_PET_SPELL: u32 = 982;
// In 1.12, Rename Pet eligibility uses UNIT_FIELD_FLAGS rather than UNIT_FIELD_BYTES_2.
const UNIT_FLAG_PET_RENAME: u32 = 0x0000_0010;
const UNIT_FLAG_PET_ABANDON: u32 = 0x0000_0020;

pub(super) fn inherit_control(flags: u32, owner_flags: u32) -> u32 {
    (flags & !PLAYER_CONTROLLED) | (owner_flags & PLAYER_CONTROLLED)
}

fn hunter_pet_flags(flags: u32, rename_allowed: bool) -> u32 {
    let flags = flags | UNIT_FLAG_PET_ABANDON;
    if rename_allowed {
        flags | UNIT_FLAG_PET_RENAME
    } else {
        flags & !UNIT_FLAG_PET_RENAME
    }
}

// Unicode scalar limits: CMaNGOS defaults to 2; the 1.12 client caps names at 12.
const MIN_PET_NAME: usize = 2;
const MAX_PET_NAME: usize = 12;

pub(crate) const PET_NAME_INVALID: &str = "PET_NAME_INVALID";

/// Uses one allowed script; ASCII digits and spaces are refused.
fn is_valid_pet_name(name: &str) -> bool {
    let length = name.chars().count();
    (MIN_PET_NAME..=MAX_PET_NAME).contains(&length)
        && lyracore_shared::guild::Script::ALL
            .into_iter()
            .any(|script| name.chars().all(|c| script.holds(c)))
}

#[derive(Clone)]
#[table(
    accessor = game_hunter_pet,
    index(accessor = by_owner, btree(columns = [owner_guid]))
)]
pub struct HunterPet {
    #[primary_key]
    pub pet_id: u64,
    pub owner_guid: u64,
    pub creature_entry: u32,
    pub creature_family: u32,
    pub name: String,
    pub rename_allowed: bool,
    pub level: u32,
    pub pet_xp: u32,
    pub loyalty_level: u8,
    pub loyalty_progress: u32,
    pub happiness: u32,
    pub created_at: Timestamp,
    pub care_updated_at: Timestamp,
    pub loyalty_updated_at: Timestamp,
    /// Name-cache stamp in Unix seconds; zero falls back to `created_at` for existing rows.
    #[default(0u32)]
    pub name_timestamp: u32,
    /// A `PetPresence` code; rows written before it read as dismissed.
    #[default(0u8)]
    pub presence: u8,
    /// The pet's model; zero until the first build stores the model it chose.
    #[default(0u32)]
    pub display_id: u32,
    /// Health when the living pet last left the world; zero builds it at full health.
    #[default(0u32)]
    pub saved_health: u32,
    /// Retired: a Hunter pet returns with full focus, so nothing writes or reads it.
    #[default(0u32)]
    pub saved_power: u32,
    /// `CURRENT_PET` for the owner's Current Pet, otherwise the stable slot that holds it.
    #[default(0u8)]
    pub stable_slot: u8,
    /// Spell::EffectTameCreature records the actual casting spell. Older saves lack it.
    #[default(0u32)]
    pub tame_spell: u32,
}

/// vmangos `PET_SAVE_AS_CURRENT`; stable slots are 1 and 2.
pub(crate) const CURRENT_PET: u8 = 0;

/// Current Pet state; vmangos keeps an out pet in the current slot and a dead one at 0 health.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PetPresence {
    Dismissed,
    Out,
    Dead,
}

impl PetPresence {
    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::Dismissed => 0,
            Self::Out => 1,
            Self::Dead => 2,
        }
    }

    pub(super) fn of(code: u8) -> Self {
        match code {
            1 => Self::Out,
            2 => Self::Dead,
            _ => Self::Dismissed,
        }
    }
}

#[derive(PartialEq, Eq)]
#[table(
    accessor = game_hunter_pet_protocol,
    public,
    index(accessor = by_owner, btree(columns = [owner_guid]))
)]
pub struct HunterPetProtocol {
    #[primary_key]
    pub pet_id: u64,
    pub owner_guid: u64,
    pub live_pet_guid: u64,
    pub creature_entry: u32,
    pub name: String,
    pub name_timestamp: u32,
    pub level: u32,
    pub pet_xp: u32,
    pub next_level_xp: u32,
    pub happiness: u32,
    pub loyalty_level: u8,
}

crate::character_owned!(delete, fn sweep_delete_game_hunter_pet(ctx, character_guid) {
    let pets: Vec<u64> = ctx
        .db
        .game_hunter_pet()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.pet_id)
        .collect();
    for pet_id in pets {
        ctx.db.game_hunter_pet().pet_id().delete(pet_id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_hunter_pet(ctx, character_guid, io) {
    table = game_hunter_pet,
    by = by_owner,
    keep_key,
});
crate::character_owned!(delete, fn sweep_delete_game_hunter_pet_protocol(ctx, character_guid) {
    let pets: Vec<u64> = ctx
        .db
        .game_hunter_pet_protocol()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.pet_id)
        .collect();
    for pet_id in pets {
        ctx.db.game_hunter_pet_protocol().pet_id().delete(pet_id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_hunter_pet_protocol(ctx, character_guid, io) {
    table = game_hunter_pet_protocol,
    by = by_owner,
    keep_key,
});

#[table(
    accessor = game_live_pet_kind,
    index(accessor = by_focus_due, btree(columns = [focus_due_ms]))
)]
pub struct LivePetKind {
    #[primary_key]
    pub pet_guid: u64,
    pub hunter_pet_id: u64,
    // Zero arms a pre-upgrade pet on the next world update.
    #[default(0u64)]
    pub focus_due_ms: u64,
    /// UNIT_CREATED_BY_SPELL. Hunter pets and older live rows have no known summon.
    #[default(0u32)]
    pub creating_spell: u32,
    // Template rolls can vary between summons. Keep the unmodified pools for Aura refolds.
    #[default(0u32)]
    pub create_health: u32,
    #[default(0u32)]
    pub create_mana: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetKind {
    Summoned,
    Hunter { pet_id: u64 },
}

fn classify_pet_kind(hunter_pet_id: Option<u64>) -> PetKind {
    match hunter_pet_id {
        Some(id) if id != 0 => PetKind::Hunter { pet_id: id },
        _ => PetKind::Summoned,
    }
}

/// The owner's Current Pet: out, dismissed or dead, but not in a stable slot.
pub(crate) fn hunter_pet_for_owner(ctx: &ReducerContext, owner_guid: u64) -> Option<HunterPet> {
    ctx.db
        .game_hunter_pet()
        .by_owner()
        .filter(&owner_guid)
        .find(|pet| pet.stable_slot == CURRENT_PET)
}

pub(crate) fn publish_hunter_pet_protocol(
    ctx: &ReducerContext,
    pet: &HunterPet,
    live_pet_guid: u64,
) {
    if let Some(mut live) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(live_pet_guid)
        .filter(|live| {
            live.owner_guid == pet.owner_guid
                && live_pet_kind(ctx, live.guid) == (PetKind::Hunter { pet_id: pet.pet_id })
        })
    {
        let mut flags = hunter_pet_flags(live.unit_flags, pet.rename_allowed);
        // Pets created before the abandon flag also lack the owner's control bit.
        if live.unit_flags & UNIT_FLAG_PET_ABANDON == 0 {
            if let Some(owner) = ctx.db.game_world_entity().guid().find(pet.owner_guid) {
                flags = inherit_control(flags, owner.unit_flags);
            }
        }
        if flags != live.unit_flags {
            live.unit_flags = flags;
            live.update(ctx);
        }
    }
    let row = HunterPetProtocol {
        pet_id: pet.pet_id,
        owner_guid: pet.owner_guid,
        live_pet_guid,
        creature_entry: pet.creature_entry,
        name: pet.name.clone(),
        name_timestamp: effective_name_timestamp(pet),
        level: pet.level,
        pet_xp: pet.pet_xp,
        next_level_xp: super::pet_xp_to_next_level(pet.level),
        happiness: pet.happiness,
        loyalty_level: pet.loyalty_level,
    };
    let table = ctx.db.game_hunter_pet_protocol();
    let previous = table.pet_id().find(row.pet_id);
    if previous.as_ref() == Some(&row) {
        return;
    }
    let row = if previous.is_some() {
        table.pet_id().update(row)
    } else {
        table.insert(row)
    };
    crate::native::pet::changed(ctx, previous.as_ref(), &row);
}

pub(crate) fn forget_hunter_pet_protocol(ctx: &ReducerContext, pet_id: u64) {
    ctx.db.game_hunter_pet_protocol().pet_id().delete(pet_id);
}

pub(crate) fn live_pet_kind(ctx: &ReducerContext, pet_guid: u64) -> PetKind {
    classify_pet_kind(
        ctx.db
            .game_live_pet_kind()
            .pet_guid()
            .find(pet_guid)
            .map(|row| row.hunter_pet_id),
    )
}

pub(crate) fn mark_summoned_pet(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    spell: u32,
    pools: (u32, u32),
) {
    mark_live_pet_kind(ctx, pet, 0, spell, pools);
}

fn mark_live_pet_kind(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    hunter_pet_id: u64,
    creating_spell: u32,
    (create_health, create_mana): (u32, u32),
) {
    let pet_guid = pet.guid;
    let table = ctx.db.game_live_pet_kind();
    table.pet_guid().delete(pet_guid);
    table.insert(LivePetKind {
        pet_guid,
        hunter_pet_id,
        creating_spell,
        create_health,
        create_mana,
        focus_due_ms: super::pet_power::next_focus(hunter_pet_id, crate::time::now_ms(ctx)),
    });
}

pub(crate) fn clear_live_pet_kind(ctx: &ReducerContext, pet_guid: u64) {
    ctx.db.game_live_pet_kind().pet_guid().delete(pet_guid);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TameEligibility {
    caster_is_player: bool,
    caster_owned: bool,
    caster_class: u8,
    caster_dead: bool,
    target_exists: bool,
    target_is_player: bool,
    target_dead: bool,
    target_owned: bool,
    target_level: u32,
    owner_level: u32,
    has_pet: bool,
    tameable: bool,
}

impl TameEligibility {
    /// The first failing check of vmangos `Spell::CheckCast` and `CheckTamingSpell`; a
    /// `CheckTamingSpell` reason carries its tame failure and the other refusals carry none.
    fn validate(&self) -> Result<(), CastGateRefusal> {
        if !self.caster_is_player {
            return Err(CastGateRefusal::other(
                CastRefusalReason::BadTargets,
                "only a Character can tame a creature",
            ));
        }
        if !self.caster_owned {
            return Err("the Hunter has no Character row on this Shard"
                .to_string()
                .into());
        }
        if self.caster_dead {
            return Err("a dead Hunter cannot tame a creature".to_string().into());
        }
        if self.target_exists && self.target_dead {
            return Err(CastGateRefusal::other(
                CastRefusalReason::TargetDead,
                "a dead creature cannot be tamed",
            ));
        }
        let reason = if self.caster_class != CLASS_HUNTER {
            PetSummonRefusal::UnitsCantTame
        } else if self.has_pet {
            PetSummonRefusal::AnotherPetOut
        } else if !self.target_exists || self.target_is_player {
            PetSummonRefusal::InvalidCreature
        } else if self.target_owned {
            PetSummonRefusal::CreatureAlreadyOwned
        } else if self.target_level > self.owner_level {
            PetSummonRefusal::TooHighLevel
        } else if !self.tameable {
            PetSummonRefusal::NotTameable
        } else {
            return Ok(());
        };
        Err(reason.into())
    }
}

fn eligibility(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: Option<&WorldEntity>,
) -> TameEligibility {
    let template = target.and_then(|row| ctx.db.game_creature_template().entry().find(row.entry));
    TameEligibility {
        caster_is_player: caster.is_player(),
        caster_owned: crate::helpers::character_by_guid(ctx, caster.guid).is_some(),
        caster_class: caster.class(),
        caster_dead: caster.dead,
        target_exists: target.is_some(),
        target_is_player: target.is_some_and(WorldEntity::is_player),
        target_dead: target.is_some_and(|row| row.dead),
        target_owned: target.is_some_and(|row| row.owner_guid != 0),
        target_level: target.map_or(0, |row| row.level),
        owner_level: caster.level,
        has_pet: super::pet_of(ctx, caster.guid).is_some()
            || hunter_pet_for_owner(ctx, caster.guid).is_some_and(|pet| !tame_replaces(ctx, &pet)),
        tameable: template.as_ref().is_some_and(tameable),
    }
}

pub(super) fn creature_family(
    ctx: &ReducerContext,
    family_id: u32,
) -> Option<super::spawn::CreatureFamily> {
    (family_id != 0)
        .then(|| ctx.db.game_creature_family().family_id().find(family_id))
        .flatten()
}

pub(crate) fn family_scale(ctx: &ReducerContext, family_id: u32, level: u32) -> Option<f32> {
    let family = creature_family(ctx, family_id)?;
    scale_at_level(
        level,
        family.min_scale,
        family.min_scale_level,
        family.max_scale,
        family.max_scale_level,
    )
}

fn scale_at_level(level: u32, min: f32, first: u32, max: f32, last: u32) -> Option<f32> {
    if min <= 0.0 {
        return None;
    }
    // Pet::InitStatsForLevel divides by the last level, even when the first is nonzero.
    Some(if level >= last {
        max
    } else if level <= first {
        min
    } else {
        min + (level - first) as f32 / last as f32 * (max - min)
    })
}

const CREATURE_TYPE_BEAST: u8 = 1;
/// The client's CREATURE_TYPEFLAGS_TAMEABLE, imported from vmangos CREATURE_STATIC_FLAG_TAMEABLE.
const TYPE_FLAG_TAMEABLE: u32 = 0x1;

/// vmangos `CreatureInfo::isTameable`: a beast with a pet family and the tameable flag.
fn tameable(template: &CreatureTemplate) -> bool {
    template.creature_type == CREATURE_TYPE_BEAST
        && template.creature_family != 0
        && template.type_flags & TYPE_FLAG_TAMEABLE != 0
}

/// Whether a creature of the entry can be a Hunter pet, as the tame Gate decides.
pub(crate) fn is_tameable(ctx: &ReducerContext, creature_entry: u32) -> bool {
    ctx.db
        .game_creature_template()
        .entry()
        .find(creature_entry)
        .is_some_and(|template| tameable(&template))
}

// Until a `spell` reimport writes Revive Pet as E_REVIVE_PET, a tame replaces a dead pet.
fn tame_replaces(ctx: &ReducerContext, pet: &HunterPet) -> bool {
    PetPresence::of(pet.presence) == PetPresence::Dead && !revive_pet_imported(ctx)
}

// One primary-key read: effect 0 of Revive Pet has id `982 << 2`.
fn revive_pet_imported(ctx: &ReducerContext) -> bool {
    ctx.db
        .game_spell_effect()
        .id()
        .find(u64::from(REVIVE_PET_SPELL) << 2)
        .is_some_and(|effect| effect.kind == E_REVIVE_PET)
}

/// Deletes the owner's Current Pet and every row keyed to it; the live pet must be gone.
fn forget_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    if let Some(pet) = hunter_pet_for_owner(ctx, owner_guid) {
        ctx.db.game_hunter_pet().pet_id().delete(pet.pet_id);
        forget_hunter_pet_protocol(ctx, pet.pet_id);
        super::hunter_pet_aura::forget(ctx, pet.pet_id);
        super::pet_spell::forget_hunter_pet(ctx, owner_guid, pet.pet_id);
    }
    super::pet::forget_orders(ctx, owner_guid);
}

/// The tame Gate; vmangos `Spell::CheckTamingSpell` reports its reason before the cast result.
fn validate_tame(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    let target = ctx.db.game_world_entity().guid().find(target_guid);
    eligibility(ctx, caster, target.as_ref()).validate()
}

/// The tame effect: tames the creature, or sends the Hunter the tame failure of a refused tame.
pub(crate) fn tame_effect(ctx: &ReducerContext, caster_guid: u64, target_guid: u64, spell: u32) {
    if let Err(refusal) = tame_creature(ctx, caster_guid, target_guid, spell) {
        spacetimedb::log::info!("tame of {target_guid} by {caster_guid} failed: {refusal}");
        if let Some(reason) = refusal.pet_refusal {
            crate::native::pet::pet_refused(ctx, caster_guid, reason);
        }
    }
}

/// vmangos `Pet::CreateBaseAtCreature`: `m_loyaltyPoints = 1000` under loyalty level 1.
const INITIAL_LOYALTY_POINTS: u32 = 1_000;

pub(crate) fn tame_creature(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    tame_spell: u32,
) -> Result<(), CastGateRefusal> {
    let entities = ctx.db.game_world_entity();
    let caster = entities
        .guid()
        .find(caster_guid)
        .ok_or_else(|| "tame caster is not in world".to_string())?;
    validate_tame(ctx, &caster, target_guid)?;
    let target = entities
        .guid()
        .find(target_guid)
        .ok_or_else(|| "tame target is not in world".to_string())?;
    // Stabled pets keep their numbers, so a new pet takes one the GUID Range has not issued.
    let pet_id = *crate::auth::reserve_guids(ctx, 1, u64::MAX)?.start();

    let template = ctx
        .db
        .game_creature_template()
        .entry()
        .find(target.entry)
        .ok_or_else(|| "tame target has no creature template".to_string())?;

    // Taming retires this wild life; preserve its authored spawn and arm its future appearance.
    super::despawn_creature_entity(ctx, target.guid);
    if let Some(mut spawn) = ctx.db.game_creature_spawn().guid().find(target.guid) {
        let delay_micros = if spawn.respawn_secs == 0 {
            crate::combat::RESPAWN_MICROS
        } else {
            i64::from(spawn.respawn_secs).saturating_mul(1_000_000)
        };
        spawn.respawn_at = crate::time::now(ctx)
            .checked_add(TimeDuration::from_micros(delay_micros))
            .unwrap_or_else(|| crate::time::timer_never(ctx));
        spawn.despawn_at = crate::time::timer_never(ctx);
        crate::creatures::population::reroll_dead_members_place(ctx, &mut spawn);
        ctx.db.game_creature_spawn().guid().update(spawn);
    }

    // Validation leaves a durable pet only when the tame replaces it.
    forget_hunter_pet(ctx, caster.guid);
    let now = crate::time::now(ctx);
    let hunter_pet = ctx.db.game_hunter_pet().insert(HunterPet {
        pet_id,
        owner_guid: caster.guid,
        creature_entry: target.entry,
        creature_family: template.creature_family as u32,
        // vmangos `Pet::CreateBaseAtCreature` names a new pet after its family.
        name: creature_family(ctx, u32::from(template.creature_family))
            .map_or_else(|| template.name.clone(), |family| family.name),
        rename_allowed: true,
        level: target.level,
        pet_xp: 0,
        loyalty_level: 1,
        loyalty_progress: INITIAL_LOYALTY_POINTS,
        happiness: INITIAL_HAPPINESS,
        created_at: now,
        care_updated_at: now,
        loyalty_updated_at: now,
        name_timestamp: unix_seconds(now),
        presence: PetPresence::Out.code(),
        display_id: target.display_id,
        saved_health: 0,
        saved_power: 0,
        stable_slot: CURRENT_PET,
        tame_spell,
    });
    let at = crate::world::position(ctx, &target).pose();
    let live = super::pet::build_pet_entity(ctx, &caster, &template, at, hunter_pet.pet_id);
    materialize(ctx, &template, hunter_pet, live, None);
    if let Some(live) = super::pet_of(ctx, caster.guid) {
        super::pet_training::tamed(ctx, &live);
    }
    Ok(())
}

/// Why a tame, Call Pet or Revive Pet brings no pet; the reason vmangos sends as a tame failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PetSummonRefusal {
    AnotherPetOut,
    NoPet,
    Dead,
    NotDead,
    UnitsCantTame,
    InvalidCreature,
    CreatureAlreadyOwned,
    TooHighLevel,
    NotTameable,
}

impl std::fmt::Display for PetSummonRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AnotherPetOut => "the Hunter already has a pet",
            Self::NoPet => "the Hunter has no pet",
            Self::Dead => "the Hunter's pet is dead",
            Self::NotDead => "the Hunter's pet is not dead",
            Self::UnitsCantTame => "only a Hunter can tame a creature",
            Self::InvalidCreature => "the tame target is not a creature in the world",
            Self::CreatureAlreadyOwned => "an owned or charmed creature cannot be tamed",
            Self::TooHighLevel => "the creature is higher level than the Hunter",
            Self::NotTameable => "the creature has no tameable pet family",
        })
    }
}

fn check_call(live_pet_out: bool, durable: Option<PetPresence>) -> Result<(), PetSummonRefusal> {
    if live_pet_out {
        return Err(PetSummonRefusal::AnotherPetOut);
    }
    match durable {
        None => Err(PetSummonRefusal::NoPet),
        Some(PetPresence::Dead) => Err(PetSummonRefusal::Dead),
        Some(PetPresence::Dismissed | PetPresence::Out) => Ok(()),
    }
}

// A retained corpse is not a living pet competing for this slot.
fn check_revive(live_pet_out: bool, durable: Option<PetPresence>) -> Result<(), PetSummonRefusal> {
    if live_pet_out {
        return Err(PetSummonRefusal::AnotherPetOut);
    }
    match durable {
        None => Err(PetSummonRefusal::NoPet),
        Some(PetPresence::Dead) => Ok(()),
        Some(PetPresence::Dismissed | PetPresence::Out) => Err(PetSummonRefusal::NotDead),
    }
}

fn owner_pets(ctx: &ReducerContext, owner_guid: u64) -> (bool, Option<HunterPet>) {
    (
        super::pet_of(ctx, owner_guid).is_some(),
        hunter_pet_for_owner(ctx, owner_guid),
    )
}

// vmangos `SPELL_ATTR_EX2_NO_ACTIVE_PETS`, 0x10000, which Tame Beast (1515) carries.
const SPELL_ATTR_EX2_NO_ACTIVE_PETS: u32 = 0x0001_0000;
// vmangos `SPELL_ATTR_EX2_SPECIAL_TAMING_FLAG`: Tame Beast, the 12 taming rod spells and Taming
// Lesson (23356).
const SPELL_ATTR_EX2_SPECIAL_TAMING: u32 = 0x0000_0400;

/// Whether `target_guid` holds the Aura of a taming channel, its caster's included.
fn being_tamed(ctx: &ReducerContext, target_guid: u64) -> bool {
    let mut checked = Vec::new();
    ctx.db
        .game_aura()
        .by_target()
        .filter(&target_guid)
        .any(|aura| {
            if checked.contains(&aura.spell_id) {
                return false;
            }
            checked.push(aura.spell_id);
            ctx.db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .is_some_and(|spell| spell.attributes_ex_2 & SPELL_ATTR_EX2_SPECIAL_TAMING != 0)
        })
}

/// The Gate of a taming channel: vmangos `Spell::CheckCast` runs `CheckTamingSpell` when the
/// channel starts, then refuses a beast another channel is taming.
fn validate_taming_channel(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    validate_tame(ctx, caster, target_guid)?;
    if being_tamed(ctx, target_guid) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::AlreadyBeingTamed,
            "the creature is already being tamed",
        ));
    }
    Ok(())
}

/// The pet Gates of a cast, in vmangos `Spell::CheckCast` order: a spell that forbids an active
/// pet, then each pet effect it holds.
pub(crate) fn check_pet_gates(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effects: &[SpellEffect],
    target_guid: u64,
) -> Result<(), CastGateRefusal> {
    let attributes_ex_2 = spell.attributes_ex_2;
    let has_effect = |kind| effects.iter().any(|effect| effect.kind == kind);
    if attributes_ex_2 & SPELL_ATTR_EX2_SPECIAL_TAMING != 0 {
        validate_taming_channel(ctx, caster, target_guid)?;
    }
    if has_effect(E_TAME_CREATURE) {
        validate_tame(ctx, caster, target_guid)?;
    }
    if has_effect(E_REVIVE_PET) {
        validate_revive_pet(ctx, caster)?;
        // Spell::CheckCast dismisses the corpse even if Revive Pet is interrupted.
        super::pet::retire_corpse(ctx, caster.guid);
    }
    if effects.iter().any(is_call_pet) {
        validate_call_pet(ctx, caster)?;
    }
    if let Some(taught) = super::pet_training::taught_spell(effects) {
        super::pet_training::check_learn(ctx, caster, spell, taught)?;
    }
    Ok(())
}

/// Call Pet is SPELL_EFFECT_SUMMON_PET with no creature entry.
fn is_call_pet(effect: &SpellEffect) -> bool {
    effect.kind == E_SUMMON_PET && effect.p0 <= 0
}

/// The Call Pet Gate; vmangos `Unit::UnsummonOldPetBeforeNewSummon` refuses while any pet is out.
fn validate_call_pet(ctx: &ReducerContext, caster: &WorldEntity) -> Result<(), CastGateRefusal> {
    if super::pet_of(ctx, caster.guid).is_some() || super::pet::corpse(ctx, caster).is_some() {
        return Err(CastGateRefusal::other(
            CastRefusalReason::AlreadyHaveSummon,
            PetSummonRefusal::AnotherPetOut.to_string(),
        ));
    }
    Ok(())
}

/// Call Pet: builds the owner's durable Hunter pet beside it; a dead or missing pet is reported.
pub(crate) fn call_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    let Some(owner) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .filter(WorldEntity::is_player)
    else {
        return;
    };
    let (live_pet_out, durable) = owner_pets(ctx, owner_guid);
    let checked = check_call(
        live_pet_out,
        durable.as_ref().map(|pet| PetPresence::of(pet.presence)),
    );
    match (checked, durable) {
        (Ok(()), Some(pet)) => materialize_beside(ctx, &owner, pet, None),
        // The Call Pet Gate refuses this cast before its effect runs.
        (Err(PetSummonRefusal::AnotherPetOut), _) => {}
        (Err(refusal), _) => crate::native::pet::pet_refused(ctx, owner_guid, refusal),
        (Ok(()), None) => {}
    }
}

/// The Revive Pet Gate: the caster's durable Hunter pet must exist, be dead and not be out.
fn validate_revive_pet(ctx: &ReducerContext, caster: &WorldEntity) -> Result<(), PetSummonRefusal> {
    if !caster.is_player() {
        return Err(PetSummonRefusal::NoPet);
    }
    let (live_pet_out, durable) = owner_pets(ctx, caster.guid);
    check_revive(
        live_pet_out,
        durable.map(|pet| PetPresence::of(pet.presence)),
    )
}

/// EffectResurrectNew revives the corpse in place with its original GUID.
/// EffectSummonDeadPet instead loads the saved Hunter pet beside the owner.
pub(crate) fn resurrect_pet(
    ctx: &ReducerContext,
    mut pet: WorldEntity,
    caster_guid: u64,
    health: u32,
) {
    use lyracore_shared::constants::unit_flags;
    if !pet.dead
        || !super::pet_power::is_character_pet(&pet)
        || super::pet::last_pet_guid(ctx, pet.owner_guid) != pet.guid
    {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(owner) = entities.guid().find(pet.owner_guid) else {
        return;
    };
    let Some(corpse) = super::pet::corpse(ctx, &owner) else {
        return;
    };
    let Some(caster) = entities
        .guid()
        .find(caster_guid)
        .filter(|caster| crate::helpers::in_same_partition(caster, pet.map_id, pet.instance_id))
    else {
        return;
    };
    if corpse.hunter_pet_id != 0 {
        let Some(mut saved) = hunter_pet_for_owner(ctx, owner.guid).filter(|saved| {
            saved.pet_id == corpse.hunter_pet_id
                && PetPresence::of(saved.presence) == PetPresence::Dead
        }) else {
            return;
        };
        saved.care_updated_at = crate::time::now(ctx);
        saved.loyalty_updated_at = saved.care_updated_at;
        saved.presence = PetPresence::Out.code();
        saved.saved_health = 0;
        let saved = ctx.db.game_hunter_pet().pet_id().update(saved);
        publish_hunter_pet_protocol(ctx, &saved, pet.guid);
        // Death-persistent buffs still belong to this unit. Discard the saved
        // copy that would otherwise be restored by the next Call Pet.
        super::hunter_pet_aura::forget(ctx, saved.pet_id);
    }
    let at = crate::world::position(ctx, &caster);
    pet.place(
        at.x,
        at.y,
        at.z,
        crate::world::MoveClock::At(crate::time::now_ms_u32(ctx)),
    )
    .unexplored();
    pet.turn(at.orientation);
    pet.dynamic_flags = 0;
    pet.unit_flags &= !(unit_flags::STUNNED | unit_flags::SKINNABLE);
    pet.dead = false;
    pet.health = health.max(1).min(pet.max_health);
    let pet = pet.update(ctx);
    super::pet::clear_corpse_marker(ctx, owner.guid);
    crate::spell::warlock::clear_sacrifice(ctx, owner.guid);
    super::pet_spell::pet_built(ctx, &pet);
    crate::native::pet::start_following(ctx, &pet);
}

/// Revive Pet: builds the dead pet beside its owner with `health_percent` of its maximum health.
pub(crate) fn revive_hunter_pet(ctx: &ReducerContext, owner_guid: u64, health_percent: i32) {
    let Some(owner) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .filter(WorldEntity::is_player)
    else {
        return;
    };
    if validate_revive_pet(ctx, &owner).is_err() {
        return;
    }
    if let Some(pet) = hunter_pet_for_owner(ctx, owner_guid) {
        let percent = health_percent.max(0) as u32;
        materialize_beside(ctx, &owner, pet, Some(percent));
    }
}

/// World entry: a living owner whose Hunter pet was out at departure gets it back.
pub(crate) fn restore_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    let Some(owner) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .filter(|owner| owner.is_player() && !owner.dead)
    else {
        return;
    };
    if super::pet_of(ctx, owner_guid).is_some() {
        return;
    }
    if let Some(pet) = hunter_pet_for_owner(ctx, owner_guid)
        .filter(|pet| PetPresence::of(pet.presence) == PetPresence::Out)
    {
        materialize_beside(ctx, &owner, pet, None);
    }
}

pub(super) fn dismiss_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    if let Some(mut pet) = hunter_pet_for_owner(ctx, owner_guid)
        .filter(|pet| PetPresence::of(pet.presence) == PetPresence::Out)
    {
        pet.presence = PetPresence::Dismissed.code();
        ctx.db.game_hunter_pet().pet_id().update(pet);
    }
}

/// Saves a living Hunter pet's health and Auras before its live entity is removed.
pub(super) fn save_hunter_pet(ctx: &ReducerContext, live: &WorldEntity) {
    if live.dead {
        return;
    }
    let PetKind::Hunter { pet_id } = live_pet_kind(ctx, live.guid) else {
        return;
    };
    if let Some(mut pet) = ctx.db.game_hunter_pet().pet_id().find(pet_id) {
        pet.saved_health = live.health;
        ctx.db.game_hunter_pet().pet_id().update(pet);
        super::hunter_pet_aura::save(ctx, pet_id, live, false);
    }
}

/// CMSG_PET_ABANDON: a Hunter pet is removed for good; a summoned pet is only dismissed.
pub(crate) fn abandon_pet(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet_guid: u64,
) -> Result<(), crate::Refusal> {
    let Some(live) = super::pet_of(ctx, owner_guid).filter(|pet| pet.guid == pet_guid) else {
        let corpse = ctx
            .db
            .game_world_entity()
            .guid()
            .find(owner_guid)
            .filter(|owner| super::pet::last_pet_guid(ctx, owner.guid) == pet_guid)
            .and_then(|owner| super::pet::corpse(ctx, &owner));
        if let Some(corpse) = corpse {
            if corpse.hunter_pet_id == 0 {
                super::pet::forget_orders(ctx, owner_guid);
                return Ok(());
            }
            if hunter_pet_for_owner(ctx, owner_guid).is_some_and(|pet| {
                pet.pet_id == corpse.hunter_pet_id
                    && PetPresence::of(pet.presence) == PetPresence::Dead
            }) {
                forget_hunter_pet(ctx, owner_guid);
                return Ok(());
            }
        }
        return Err(format!("pet abandon: {owner_guid} has no live pet {pet_guid}").into());
    };
    match live_pet_kind(ctx, live.guid) {
        PetKind::Hunter { .. } => delete_live_hunter_pet(ctx, owner_guid),
        PetKind::Summoned => super::despawn_pets(ctx, owner_guid),
    }
    Ok(())
}

/// A summon with a creature entry deletes the live Hunter pet it replaces (PET_SAVE_AS_DELETED).
pub(super) fn delete_replaced_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    if super::pet_of(ctx, owner_guid)
        .is_some_and(|live| matches!(live_pet_kind(ctx, live.guid), PetKind::Hunter { .. }))
    {
        delete_live_hunter_pet(ctx, owner_guid);
    }
}

pub(super) fn delete_live_hunter_pet(ctx: &ReducerContext, owner_guid: u64) {
    super::despawn_pets_on_departure(ctx, owner_guid);
    forget_hunter_pet(ctx, owner_guid);
}

/// One side of ObjectPosSelector. A failed step consumes the current obstacle.
/// The next obstacle starts with its gap boundary before trying regular steps.
#[derive(Default)]
struct ArrivalSide {
    obstacles: Vec<(f32, f32)>,
    cursor: usize,
    angle: f32,
    stepping: bool,
    limit: Option<(f32, f32)>,
}

impl ArrivalSide {
    fn reset(&mut self) {
        self.cursor = 0;
        self.angle = 0.0;
        self.stepping = true;
    }

    fn current(&self) -> Option<(f32, f32)> {
        self.obstacles.get(self.cursor).copied()
    }

    fn boundary(&mut self, angle: f32, opposite: &Self) -> bool {
        // The last obstacle on the other side can close the gap across ±π.
        let limit = self
            .obstacles
            .get(self.cursor + 1)
            .map(|&(at, width)| (at, at - width))
            .or_else(|| {
                opposite
                    .obstacles
                    .last()
                    .map(|&(at, width)| (at, std::f32::consts::TAU - at - width))
            });
        self.stepping = limit.is_none_or(|(_, end)| angle.abs() <= end);
        if self.stepping {
            self.limit = limit;
            self.angle = angle;
        }
        self.stepping
    }

    fn step(&mut self, step: f32) -> (f32, bool) {
        let candidate = self.angle + step;
        self.stepping = candidate > self.angle
            && candidate <= std::f32::consts::PI
            && self
                .limit
                .is_none_or(|(at, end)| candidate < at && candidate <= end);
        if self.stepping {
            self.angle = candidate;
        }
        (candidate, self.stepping)
    }
}

/// WorldObject::GetNearPointAroundPosition tests the original point first. Its
/// alternate points omit the searcher's radius and its final fallback is the original.
fn arrival_point(
    at: crate::world::Position,
    owner_radius: f32,
    pet_radius: f32,
    occupied: &[(f32, f32)],
    visible: impl Fn(f32, f32) -> bool,
) -> (f32, f32) {
    let point =
        |offset, radii| super::cycle::pet_follow_point(at.x, at.y, at.orientation + offset, radii);
    let original = point(0.0, owner_radius + pet_radius);
    let mut sides = [ArrivalSide::default(), ArrivalSide::default()];
    for &(angle, width) in occupied {
        sides[usize::from(angle < 0.0)]
            .obstacles
            .push((angle.abs(), width));
    }
    for side in &mut sides {
        side.obstacles.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let original_free = sides
        .iter()
        .all(|s| s.current().is_none_or(|(a, w)| a >= w));
    if original_free && visible(original.0, original.1) {
        return original;
    }
    let try_angle = |offset| {
        let candidate = point(offset, owner_radius);
        visible(candidate.0, candidate.1).then_some(candidate)
    };
    let distance = super::cycle::PET_FOLLOW_DIST + pet_radius;
    let size = if owner_radius > 0.0 {
        owner_radius
    } else {
        0.389
    };
    let step = (distance / (distance + 2.0 * size)).acos();
    // NextUsedAngle repeats the scan taking only the rejected candidates, and only
    // when the original point was free but out of sight.
    for free in [true, false] {
        if !free && !original_free {
            break;
        }
        let [plus, minus] = &mut sides;
        if plus.obstacles.is_empty() != minus.obstacles.is_empty() {
            let (empty, other, sign) = if plus.obstacles.is_empty() {
                (plus, minus, 1.0)
            } else {
                (minus, plus, -1.0)
            };
            let (angle, width) = other.obstacles[0];
            let offset = width - angle;
            if empty.boundary(offset, other) == free {
                if let Some(candidate) = try_angle(offset * sign) {
                    return candidate;
                }
            }
        }
        for side in &mut sides {
            side.reset();
        }
        loop {
            let [plus, minus] = &mut sides;
            let positive = match (plus.current(), minus.current()) {
                (Some((a, _)), Some((b, _))) => a <= b,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) if !free || !(plus.stepping || minus.stepping) => break,
                (None, None) => plus.stepping && (!minus.stepping || plus.angle <= -minus.angle),
            };
            let (side, other, sign) = if positive {
                (plus, minus, 1.0)
            } else {
                (minus, plus, -1.0)
            };
            let (angle, ok) = if side.stepping {
                side.step(step)
            } else {
                let Some((at, width)) = side.current() else {
                    break;
                };
                (at + width, side.boundary(at + width, other))
            };
            if !ok && side.current().is_some() {
                side.cursor += 1;
            }
            if ok == free {
                if let Some(candidate) = try_angle(angle * sign) {
                    return candidate;
                }
            }
        }
    }
    original
}

pub(super) fn materialize_beside(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet: HunterPet,
    revive_percent: Option<u32>,
) {
    let Some(template) = ctx
        .db
        .game_creature_template()
        .entry()
        .find(pet.creature_entry)
    else {
        spacetimedb::log::warn!(
            "Hunter pet {} of {} has no creature template {}",
            pet.pet_id,
            owner.guid,
            pet.creature_entry
        );
        return;
    };
    let at = crate::world::position(ctx, owner);
    let mut live = super::pet::build_pet_entity(ctx, owner, &template, at.pose(), pet.pet_id);
    // Pet::Create selects the close point after InitEntry, before applying family scale.
    let radius = crate::combat::reach::bounding_radius(ctx, owner);
    let pet_radius = crate::combat::reach::bounding_radius(ctx, &live);
    let distance = super::cycle::PET_FOLLOW_DIST + pet_radius;
    let outer = distance + 2.0 * radius;
    let mut occupied = Vec::new();
    let mut reserve = |x: f32, y: f32, other: f32| {
        let range = (x - at.x).hypot(y - at.y);
        if (distance..=outer).contains(&range) {
            let angle = (y - at.y).atan2(x - at.x) - at.orientation - std::f32::consts::FRAC_PI_2;
            let width = (distance / (range + radius + other)).acos();
            occupied.push((angle.sin().atan2(angle.cos()), width));
        }
    };
    use crate::gameobject::game_gameobject;
    use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};
    let (x0, x1, y0, y1) = covering_cell_box(at.x, at.y, outer);
    for x in x0..=x1 {
        for y in y0..=y1 {
            let key = (owner.map_id, owner.instance_id, grid_cell_id(x, y));
            for object in ctx.db.game_gameobject().by_cell().filter(key) {
                if !object.despawned {
                    // GameObject::GetObjectBoundingRadius uses DEFAULT_WORLD_OBJECT_SIZE in 1.12.
                    reserve(object.x, object.y, 0.389);
                }
            }
        }
    }
    for unit in
        crate::helpers::entities_near(ctx, owner.map_id, owner.instance_id, at.x, at.y, outer)
    {
        use super::tick::game_creature_spline;
        if unit.guid == owner.guid || unit.guid == live.guid {
            continue;
        }
        let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        if !unit.is_player()
            && !unit.dead
            && crate::world::moving_leg(&unit, leg.as_ref()).is_some()
        {
            continue;
        }
        let pos = crate::world::position_on_leg(&unit, leg.as_ref(), crate::time::now_micros(ctx));
        reserve(
            pos.x,
            pos.y,
            crate::combat::reach::bounding_radius(ctx, &unit),
        );
    }
    let height = |x, y| crate::terrain::snap_z(ctx, owner.map_id, owner.instance_id, x, y, at.z);
    let (x, y) = arrival_point(at, radius, pet_radius, &occupied, |x, y| {
        crate::nav::has_los(
            ctx,
            owner.map_id,
            owner.instance_id,
            at.point(),
            (x, y, height(x, y)),
        )
    });
    live.place(x, y, height(x, y), crate::world::MoveClock::Unchanged)
        .unexplored();
    materialize(ctx, &template, pet, live, revive_percent);
}

/// Builds every live Hunter pet; Revive Pet passes `revive_percent`, others restore saved vitals.
fn materialize(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    mut pet: HunterPet,
    mut live: WorldEntity,
    revive_percent: Option<u32>,
) {
    live.level = pet.level;
    live.unit_flags = hunter_pet_flags(live.unit_flags, pet.rename_allowed);
    let kind = PetKind::Hunter { pet_id: pet.pet_id };
    // Only levels outside the warrior table can still need the template fallback.
    if !super::pet_stats::take_level(ctx, &mut live, kind, pet.level) {
        if let Some(max_health) =
            super::pet_progression::hunter_pet_max_health(ctx, template, pet.level)
        {
            live.max_health = max_health;
        }
    }
    live.health = restored_health(live.max_health, pet.saved_health, revive_percent);
    // vmangos `Pet::LoadPetFromDB`: `SetPowerType(POWER_FOCUS)` fills focus at every load.
    super::pet_power::give_focus(&mut live);
    if pet.display_id == 0 {
        pet.display_id = live.display_id;
    } else {
        live.display_id = pet.display_id;
        live.native_display_id = pet.display_id;
        live.scale_x = super::catalogue::native_scale(ctx, template, pet.display_id);
    }
    if let Some(scale) = family_scale(ctx, pet.creature_family, pet.level) {
        live.scale_x = scale;
    }
    let pet_guid = live.guid;
    // The owner's initial CREATE reads the saved bar, happiness and Hunter swing range.
    super::pet::forget_orders(ctx, pet.owner_guid);
    // Pet::Create sets melee sheath and the three pet misc flags before AddToMap.
    live.unit_bytes_2 = (live.unit_bytes_2 & !0xffff) | 0x3801;
    mark_live_pet_kind(ctx, &live, pet.pet_id, 0, (live.max_health, live.max_power));
    // Make identity available to the first visibility grant, before any VALUES relay.
    publish_hunter_pet_protocol(ctx, &pet, pet_guid);
    super::spawn::insert_creature_entity(ctx, live);
    if revive_percent.is_some() {
        crate::spell::warlock::clear_sacrifice(ctx, pet.owner_guid);
    }
    super::hunter_pet_aura::restore(ctx, pet.owner_guid, pet.pet_id, pet_guid);
    if let Some(live) = ctx.db.game_world_entity().guid().find(pet_guid) {
        super::pet_spell::pet_built(ctx, &live);
        crate::native::pet::start_following(ctx, &live);
    }
    let saved_health = pet.saved_health;
    super::pet_stats::settle_vitals(
        ctx,
        pet_guid,
        |max_health| restored_health(max_health, saved_health, revive_percent),
        false,
    );

    // Care pauses while the pet is away; vmangos saves no happiness loss for a dismissed pet.
    pet.care_updated_at = crate::time::now(ctx);
    pet.loyalty_updated_at = pet.care_updated_at;
    pet.presence = PetPresence::Out.code();
    pet.saved_health = 0;
    let pet = ctx.db.game_hunter_pet().pet_id().update(pet);
    publish_hunter_pet_protocol(ctx, &pet, pet_guid);
}

/// A built pet's health: Revive Pet's percent, else its saved health, else full health.
fn restored_health(max_health: u32, saved_health: u32, revive_percent: Option<u32>) -> u32 {
    match revive_percent {
        Some(percent) => health_at_percent(max_health, percent),
        None if saved_health == 0 => max_health.max(1),
        None => saved_health.clamp(1, max_health.max(1)),
    }
}

fn health_at_percent(max_health: u32, percent: u32) -> u32 {
    ((u64::from(max_health) * u64::from(percent.min(100))) / 100)
        .clamp(1, u64::from(max_health.max(1))) as u32
}

fn unix_seconds(at: Timestamp) -> u32 {
    (at.to_micros_since_unix_epoch() / 1_000_000).clamp(0, i64::from(u32::MAX)) as u32
}

fn effective_name_timestamp(pet: &HunterPet) -> u32 {
    if pet.name_timestamp == 0 {
        unix_seconds(pet.created_at)
    } else {
        pet.name_timestamp
    }
}

pub(crate) enum PetRenameRefusal {
    InvalidName,
    Refused(crate::Refusal),
}

impl From<String> for PetRenameRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

impl std::fmt::Display for PetRenameRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName => PET_NAME_INVALID.fmt(f),
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

pub(crate) fn rename_hunter_pet(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet_guid: u64,
    name: &str,
) -> Result<(), PetRenameRefusal> {
    let live = super::pet_of(ctx, owner_guid)
        .filter(|pet| pet.guid == pet_guid)
        .ok_or_else(|| format!("pet rename: {owner_guid} has no live pet {pet_guid}"))?;
    let PetKind::Hunter { pet_id } = live_pet_kind(ctx, live.guid) else {
        return Err(format!("pet rename: {pet_guid} is not a Hunter pet").into());
    };
    let mut pet = ctx
        .db
        .game_hunter_pet()
        .pet_id()
        .find(pet_id)
        .filter(|pet| pet.owner_guid == owner_guid)
        .ok_or_else(|| format!("pet rename: {owner_guid} does not own Hunter pet {pet_id}"))?;
    if !pet.rename_allowed {
        return Err(format!("pet rename: Hunter pet {pet_id} was already renamed").into());
    }
    if !is_valid_pet_name(name) || !crate::native::pet_name_allowed(ctx, name) {
        return Err(PetRenameRefusal::InvalidName);
    }

    pet.name = name.to_string();
    pet.rename_allowed = false;
    pet.name_timestamp = unix_seconds(crate::time::now(ctx));
    let pet = ctx.db.game_hunter_pet().pet_id().update(pet);
    publish_hunter_pet_protocol(ctx, &pet, pet_guid);
    Ok(())
}

#[reducer]
pub fn gw_pet_rename(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    pet_guid: u64,
    name: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let owner_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    crate::helpers::acting_entity_by_guid(ctx, owner_guid)
        .ok_or_else(|| "mover not in world".to_string())?;
    rename_hunter_pet(ctx, owner_guid, pet_guid, &name).map_err(|refusal| refusal.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retrieved_pet_tries_free_angles_and_falls_back_to_the_original_point() {
        let at = crate::world::Position {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let open = arrival_point(at, 0.5, 0.25, &[], |_, _| true);
        assert_eq!(open, (0.0, 2.75));
        let blocked = arrival_point(at, 0.5, 0.25, &[], |x, _| x > 0.0);
        assert!(blocked.0 > 0.0);
        assert!((blocked.0.hypot(blocked.1) - 2.5).abs() < 0.001);
        let occupied = arrival_point(at, 0.5, 0.25, &[(0.0, 0.75)], |_, _| true);
        assert!((occupied.0 - 2.5 * 0.75f32.sin()).abs() < 0.001);
        assert_eq!(arrival_point(at, 0.5, 0.25, &[], |_, _| false), open);
    }

    #[test]
    fn retrieval_checks_gap_edges_then_occupied_angles_after_a_los_failure() {
        let at = crate::world::Position {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let obstacles = [(1.9, 0.2), (0.1, 0.4), (-0.2, 0.5)];
        let edge = arrival_point(at, 0.5, 0.25, &obstacles, |x, y| {
            (x + 2.5 * 2.1f32.sin()).abs() < 0.001 && y < 0.0
        });
        assert!((edge.0 + 2.5 * 2.1f32.sin()).abs() < 0.001);
        let step = (2.25f32 / 3.25).acos();
        let blocked = [(step, 0.4), (-step, 0.4)];
        let rejected = 4.0 * step;
        let used = arrival_point(at, 0.5, 0.25, &blocked, |x, y| {
            (x + 2.5 * rejected.sin()).abs() < 0.001 && y < 0.0
        });
        assert!((used.0 + 2.5 * rejected.sin()).abs() < 0.001);
    }

    #[test]
    fn family_scale_uses_the_maximum_level_as_divisor_and_clamps_both_ends() {
        let wolf = |level| scale_at_level(level, 0.7, 1, 1.0, 60);
        assert_eq!(wolf(1), Some(0.7));
        assert!((wolf(31).unwrap() - 0.85).abs() < 0.00001);
        assert_eq!(wolf(60), Some(1.0));
        assert_eq!(wolf(61), Some(1.0));
        assert_eq!(scale_at_level(10, 0.0, 0, 0.0, 0), None);
    }

    #[test]
    fn a_pet_name_is_two_to_twelve_letters_of_one_script() {
        for name in ["Wo", "Wolf", "Fenrisúlfrxx", "Волк", "ウルフ"] {
            assert!(is_valid_pet_name(name), "{name} should be valid");
        }
        for name in [
            "",
            "W",
            "Wolfwolfwolfw",
            "Wolf 2",
            "Wolf2",
            " Wolf",
            "Wo-lf",
            "WКlf", // Cyrillic U+041A amid Latin letters.
        ] {
            assert!(!is_valid_pet_name(name), "{name:?} should be refused");
        }
    }

    #[test]
    fn rename_clears_only_the_rename_bit_and_the_query_uses_the_published_second() {
        use lyracore_protocol::codec;
        let stamp = unix_seconds(Timestamp::from_micros_since_unix_epoch(
            1_796_935_650_900_000,
        ));
        assert!(!is_valid_pet_name("X1"));
        assert!(is_valid_pet_name("Bramblefang"));
        assert_eq!(hunter_pet_flags(0x38, false), 40);
        let (_, body) = codec::build_pet_name_timestamp(73, stamp);
        let updates = codec::values_mask::parse_values_updates(&body);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].guid, 73);
        assert_eq!(updates[0].fields, [(140, 1_796_935_650)]);
        let query = codec::build_pet_name_query_response(&codec::PetNameView {
            pet_number: 15,
            name: "Bramblefang".into(),
            name_timestamp: stamp,
        });
        assert_eq!(query.pet_number, 15);
        assert_eq!(query.name, "Bramblefang");
        assert_eq!(query.pet_name_timestamp, updates[0].fields[0].1);
    }

    #[test]
    fn renaming_preserves_control_abandon_and_other_flags() {
        let mut pet = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        pet.owner_guid = 1;
        pet.guid = crate::creatures::pet_guid_for(pet.owner_guid);
        pet.unit_flags = hunter_pet_flags(inherit_control(0x200, PLAYER_CONTROLLED), true);
        assert_eq!(pet.unit_flags, 0x238);
        assert!(!crate::spell::charm::is_character_charm(&pet));
        pet.unit_flags = hunter_pet_flags(pet.unit_flags, false);
        assert_eq!(pet.unit_flags, 0x228);
        let uncontrolled = inherit_control(0x238, 0);
        assert_eq!(hunter_pet_flags(uncontrolled, false), 0x220);
        assert!(!crate::spell::charm::is_character_charm(&pet));
    }

    fn eligible() -> TameEligibility {
        TameEligibility {
            caster_is_player: true,
            caster_owned: true,
            caster_class: CLASS_HUNTER,
            caster_dead: false,
            target_exists: true,
            target_is_player: false,
            target_dead: false,
            target_owned: false,
            target_level: 9,
            owner_level: 10,
            has_pet: false,
            tameable: true,
        }
    }

    #[test]
    fn valid_tame_passes_every_gate() {
        assert_eq!(eligible().validate(), Ok(()));
    }

    type BreakGate = Box<dyn Fn(&mut TameEligibility)>;

    #[test]
    fn every_tame_gate_rejects_independently() {
        let cases: Vec<BreakGate> = vec![
            Box::new(|v| v.caster_is_player = false),
            Box::new(|v| v.caster_owned = false),
            Box::new(|v| v.caster_dead = true),
            Box::new(|v| v.target_dead = true),
            Box::new(|v| v.caster_class = 9),
            Box::new(|v| v.has_pet = true),
            Box::new(|v| v.target_exists = false),
            Box::new(|v| v.target_is_player = true),
            Box::new(|v| v.target_owned = true),
            Box::new(|v| v.target_level = v.owner_level + 1),
            Box::new(|v| v.tameable = false),
        ];
        for mutate in cases {
            let mut value = eligible();
            mutate(&mut value);
            assert!(
                value.validate().is_err(),
                "invalid tame unexpectedly passed: {value:?}"
            );
        }
    }

    #[test]
    fn a_refused_tame_reports_the_check_taming_spell_reason_and_the_first_failing_check_wins() {
        use PetSummonRefusal::*;
        let cases: Vec<(BreakGate, PetSummonRefusal)> = vec![
            (Box::new(|v| v.caster_class = 9), UnitsCantTame),
            (Box::new(|v| v.has_pet = true), AnotherPetOut),
            (Box::new(|v| v.target_exists = false), InvalidCreature),
            (Box::new(|v| v.target_is_player = true), InvalidCreature),
            (Box::new(|v| v.target_owned = true), CreatureAlreadyOwned),
            (
                Box::new(|v| v.target_level = v.owner_level + 1),
                TooHighLevel,
            ),
            (Box::new(|v| v.tameable = false), NotTameable),
            (
                Box::new(|v| {
                    v.caster_class = 9;
                    v.has_pet = true;
                    v.target_owned = true;
                    v.tameable = false;
                }),
                UnitsCantTame,
            ),
            (
                Box::new(|v| {
                    v.has_pet = true;
                    v.target_owned = true;
                }),
                AnotherPetOut,
            ),
            (
                Box::new(|v| {
                    v.target_owned = true;
                    v.target_level = v.owner_level + 1;
                }),
                CreatureAlreadyOwned,
            ),
            (
                Box::new(|v| {
                    v.target_level = v.owner_level + 1;
                    v.tameable = false;
                }),
                TooHighLevel,
            ),
        ];
        for (mutate, reason) in cases {
            let mut value = eligible();
            mutate(&mut value);
            let refusal = value.validate().expect_err("the tame must be refused");
            assert_eq!(refusal.pet_refusal, Some(reason), "{value:?}");
            assert_eq!(refusal.reason, CastRefusalReason::Unreported);
        }
    }

    #[test]
    fn a_tame_refused_before_the_taming_check_reports_no_tame_failure() {
        let cases: Vec<(BreakGate, CastRefusalReason)> = vec![
            (
                Box::new(|v| v.caster_is_player = false),
                CastRefusalReason::BadTargets,
            ),
            (
                Box::new(|v| v.target_dead = true),
                CastRefusalReason::TargetDead,
            ),
            (
                Box::new(|v| v.caster_dead = true),
                CastRefusalReason::Unreported,
            ),
        ];
        for (mutate, reason) in cases {
            let mut value = eligible();
            mutate(&mut value);
            let refusal = value.validate().expect_err("the tame must be refused");
            assert_eq!(refusal.pet_refusal, None, "{value:?}");
            assert_eq!(refusal.reason, reason);
        }
    }

    #[test]
    fn call_pet_refuses_an_out_pet_no_pet_and_a_dead_pet() {
        use PetPresence::*;
        assert_eq!(check_call(false, Some(Dismissed)), Ok(()));
        assert_eq!(check_call(false, Some(Out)), Ok(()));
        assert_eq!(check_call(false, None), Err(PetSummonRefusal::NoPet));
        assert_eq!(check_call(false, Some(Dead)), Err(PetSummonRefusal::Dead));
        assert_eq!(
            check_call(true, Some(Dismissed)),
            Err(PetSummonRefusal::AnotherPetOut)
        );
        assert_eq!(check_call(true, None), Err(PetSummonRefusal::AnotherPetOut));
    }

    #[test]
    fn revive_pet_refuses_an_out_pet_no_pet_and_a_living_pet() {
        use PetPresence::*;
        assert_eq!(check_revive(false, Some(Dead)), Ok(()));
        assert_eq!(check_revive(false, None), Err(PetSummonRefusal::NoPet));
        assert_eq!(
            check_revive(false, Some(Dismissed)),
            Err(PetSummonRefusal::NotDead)
        );
        assert_eq!(
            check_revive(false, Some(Out)),
            Err(PetSummonRefusal::NotDead)
        );
        assert_eq!(
            check_revive(true, Some(Dead)),
            Err(PetSummonRefusal::AnotherPetOut)
        );
    }

    #[test]
    fn a_revived_pet_gets_the_effect_percent_of_its_maximum_health_and_at_least_one() {
        assert_eq!(health_at_percent(1_000, 15), 150);
        assert_eq!(health_at_percent(1_000, 100), 1_000);
        assert_eq!(health_at_percent(1_000, 250), 1_000);
        assert_eq!(health_at_percent(5, 15), 1);
        assert_eq!(health_at_percent(1_000, 0), 1);
    }

    #[test]
    fn a_built_pet_gets_its_saved_health_clamped_or_full_health_when_none_was_saved() {
        assert_eq!(restored_health(1_000, 0, None), 1_000);
        assert_eq!(restored_health(1_000, 420, None), 420);
        assert_eq!(restored_health(1_000, 5_000, None), 1_000);
        assert_eq!(restored_health(1_000, 420, Some(15)), 150);
        assert_eq!(restored_health(0, 0, None), 1);
    }

    #[test]
    fn presence_codes_round_trip_and_unknown_codes_read_as_dismissed() {
        for presence in [PetPresence::Dismissed, PetPresence::Out, PetPresence::Dead] {
            assert_eq!(PetPresence::of(presence.code()), presence);
        }
        assert_eq!(PetPresence::of(0), PetPresence::Dismissed);
        assert_eq!(PetPresence::of(9), PetPresence::Dismissed);
    }

    #[test]
    fn missing_and_explicit_zero_live_kind_are_summoned_not_hunter() {
        assert_eq!(classify_pet_kind(None), PetKind::Summoned);
        assert_eq!(classify_pet_kind(Some(0)), PetKind::Summoned);
        assert_eq!(classify_pet_kind(Some(42)), PetKind::Hunter { pet_id: 42 });
    }
}

fn active_pet_blocks(attributes: u32, pet: bool, charm: impl FnOnce() -> bool) -> bool {
    attributes & SPELL_ATTR_EX2_NO_ACTIVE_PETS != 0 && (pet || charm())
}
pub(crate) fn check_active_pet(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) -> Result<(), CastGateRefusal> {
    if caster.is_player()
        && spell.attributes_ex_2 & SPELL_ATTR_EX2_NO_ACTIVE_PETS != 0
        && active_pet_blocks(
            spell.attributes_ex_2,
            super::pet_of(ctx, caster.guid).is_some(),
            || crate::spell::charm::charm_of(ctx, caster.guid).is_some(),
        )
    {
        return Err(PetSummonRefusal::AnotherPetOut.into());
    }
    Ok(())
}
#[test]
fn a_charm_alone_blocks_no_active_pet_spells() {
    assert!(active_pet_blocks(0x10000, false, || true));
    assert!(!active_pet_blocks(0, false, || true));
    assert!(active_pet_blocks(0x10000, true, || false));
}
