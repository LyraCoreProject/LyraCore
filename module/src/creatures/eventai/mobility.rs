use crate::creatures::cycle::sparse;
use crate::creatures::tick::{game_creature_corpse_timer, CreaturePathPoint};
use crate::CreatureAiState;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::engine::EventAiWorld;
use super::{
    ActionResult, CreatureInstruction, CreatureReactState, EventAiUnit, EventContext,
    InstructionTarget, RuledSpawnAtActorInstruction, RuledSummonInstruction, SummonLocation,
};
use crate::{game_creature_ai_state, game_creature_template, game_gameobject, game_world_entity};

const SUMMON_CHECK_MS: u32 = 500;
// World::SetInitialWorldSettings MapUpdateInterval, used by Totem::Update.
const TOTEM_CHECK_MS: u32 = 100;
use crate::creatures::population::SUMMON_LOW_BAND;
const SUMMON_SEQUENCE_MASK: u64 = SUMMON_LOW_BAND - 1;

#[table(
    accessor = game_creature_ai_summon_expiry,
    name = "volatile_game_creature_ai_summon_expiry",
    scheduled(expire_eventai_summon)
)]
pub struct CreatureAiSummonExpiry {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    pub lifetime_ms: u32,
    pub remaining_ms: u32,
    pub last_checked_ms: u64,
    // Summon guids repeat when the sequence wraps; this id distinguishes their lives.
    #[default(0u64)]
    pub life_seq: u64,
    #[default(None::<u32>)]
    pub guardian_faction: Option<u32>,
    #[default(SummonDespawn::TimedOrCorpse)]
    pub despawn: SummonDespawn,
    /// Elemental slot or NO_TOTEM_SLOT for an unslotted totem. Other summons store None.
    #[default(None::<u8>)]
    pub totem_slot: Option<u8>,
    #[default(false)]
    pub paused: bool,
    #[default(0.0f32)]
    pub home_orientation: f32,
    /// Only while DEAD between RemoveCorpse and Creature::Update.
    #[default(None::<crate::CreatureSpawn>)]
    pub waiting: Option<crate::CreatureSpawn>,
    #[index(btree)]
    #[default(0u32)]
    pub waiting_entry: u32,
}

/// What ends a temporary summon: a vmangos `TempSummonType`, ruled by `TemporarySummon::Update`.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummonDespawn {
    TimedOrCorpse,
    TimedOrDead,
    Timed,
    TimedOutOfCombat,
    TimedCombatOrDead,
    TimedCombatOrCorpse,
    /// Compatibility with a corpse already counting down at upgrade.
    Corpse,
    /// vmangos CORPSE_DESPAWN: no time and no corpse.
    AtDeath,
    /// vmangos CORPSE_TIMED_DESPAWN: its time starts at death.
    CorpseTimed,
    /// vmangos DEAD_DESPAWN: no time; it goes with its corpse.
    WithCorpse,
    /// vmangos MANUAL_DESPAWN: no time; a despawn command removes it while it lives.
    Manual,
    /// vmangos TIMED_DEATH_AND_DEAD_DESPAWN: it dies at its time, once out of combat.
    TimedDeath,
}

/// One lifetime check of a summon that is still in the world.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SummonCheck {
    pub dead: bool,
    pub engaged: bool,
    pub paused: bool,
    /// How long this creature's corpse lies.
    pub corpse_ms: u32,
    pub lifetime_ms: u32,
    pub remaining_ms: u32,
    pub elapsed_ms: u32,
}

impl SummonDespawn {
    /// The rule a Relay step or an EventAI summon instruction names.
    pub(crate) fn from_name(name: &str) -> Result<Self, String> {
        Ok(match name {
            "timed-or-dead" => Self::TimedOrDead,
            "timed-or-corpse" => Self::TimedOrCorpse,
            "timed" => Self::Timed,
            "timed-out-of-combat" => Self::TimedOutOfCombat,
            "at-death" => Self::AtDeath,
            "corpse-timed" => Self::CorpseTimed,
            "with-corpse" => Self::WithCorpse,
            "manual" => Self::Manual,
            "timed-combat-or-dead" => Self::TimedCombatOrDead,
            "timed-combat-or-corpse" => Self::TimedCombatOrCorpse,
            "timed-death" => Self::TimedDeath,
            other => return Err(format!("unknown summon despawn rule: {other}")),
        })
    }

    /// The rule and the time left after the check, or `None` when the summon goes.
    pub(crate) fn after(self, check: SummonCheck) -> Option<(Self, u32)> {
        let SummonCheck {
            dead,
            engaged,
            paused,
            corpse_ms,
            lifetime_ms,
            remaining_ms,
            elapsed_ms,
        } = check;
        if paused {
            return Some((self, remaining_ms));
        }
        let counted = remaining_ms.saturating_sub(elapsed_ms);
        let stays = |ms| (ms != 0).then_some((self, ms));
        if dead {
            return match self {
                Self::AtDeath | Self::TimedOrCorpse | Self::TimedCombatOrCorpse => None,
                Self::Corpse => stays(counted.min(corpse_ms)),
                Self::Timed
                | Self::TimedOutOfCombat
                | Self::CorpseTimed
                | Self::TimedCombatOrDead => stays(counted),
                Self::TimedOrDead | Self::WithCorpse => Some((self, corpse_ms)),
                Self::Manual | Self::TimedDeath => Some((self, remaining_ms)),
            };
        }
        match self {
            Self::Corpse | Self::Timed => stays(counted),
            Self::AtDeath | Self::CorpseTimed | Self::WithCorpse | Self::Manual => {
                Some((self, remaining_ms))
            }
            Self::TimedDeath => Some((self, counted)),
            Self::TimedOrCorpse | Self::TimedOrDead | Self::TimedOutOfCombat => {
                summon_lifetime_after(engaged, lifetime_ms, remaining_ms, elapsed_ms)
                    .map(|ms| (self, ms))
            }
            Self::TimedCombatOrDead | Self::TimedCombatOrCorpse if engaged => Some((self, counted)),
            Self::TimedCombatOrDead | Self::TimedCombatOrCorpse => stays(counted),
        }
    }

    // TemporarySummon::Update runs before Creature::Update. The other types
    // unconditionally unsummon in DEAD, even when command 71 made respawn due.
    fn survives_removal(self) -> bool {
        matches!(
            self,
            Self::Manual | Self::CorpseTimed | Self::Timed | Self::TimedOutOfCombat
        )
    }

    fn respawn_secs(self, lifetime_ms: u32) -> u32 {
        if lifetime_ms != 0 && matches!(self, Self::Manual | Self::Timed | Self::TimedOutOfCombat) {
            lifetime_ms / 1000
        } else {
            25
        }
    }
}

#[table(
    accessor = game_creature_ai_summon_origin,
    name = "volatile_game_creature_ai_summon_origin",
)]
pub struct CreatureAiSummonOrigin {
    #[primary_key]
    #[unique]
    pub creature_guid: u64,
    pub summoner_guid: u64,
    /// Temporary summons have no spawn row for home-centered random movement.
    #[default(None::<CreaturePathPoint>)]
    pub home: Option<CreaturePathPoint>,
    #[default(0u64)]
    pub creator_guid: u64,
    #[default(0u32)]
    pub created_by_spell: u32,
    /// Totem::Create selects the creature stats before taking the owner's level.
    #[default(0u32)]
    pub totem_level: u32,
}

#[table(
    accessor = game_creature_ai_forced_despawn,
    name = "volatile_game_creature_ai_forced_despawn",
    scheduled(fire_eventai_forced_despawn)
)]
pub struct CreatureAiForcedDespawn {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    #[default(0)]
    pub respawn_secs: u32,
}

pub(super) fn execute<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    choice: u64,
) -> ActionResult {
    match instruction {
        CreatureInstruction::Summon(instruction) => summon(
            world,
            context,
            RuledSummonInstruction {
                creature_entry: instruction.creature_entry,
                summon_location_id: instruction.summon_location_id,
                target: instruction.target,
                despawn: SummonDespawn::TimedOrCorpse,
            },
            choice,
            None,
        ),
        CreatureInstruction::LimitedSummon(rule) => {
            let Some(actor) = world.eventai_unit(context.creature_guid) else {
                return ActionResult::Refused;
            };
            let radius = rule.radius as f32;
            let count = world
                .eventai_units_near(&actor, radius)
                .into_iter()
                .filter(|other| {
                    !other.is_player
                        && !other.dead
                        && other.entry == rule.summon.creature_entry
                        && (other.x - actor.x).powi(2)
                            + (other.y - actor.y).powi(2)
                            + (other.z - actor.z).powi(2)
                            <= radius * radius
                        && world.eventai_spawner_guid(other.guid).is_some()
                })
                .take(rule.count as usize)
                .count();
            if count >= rule.count as usize {
                return ActionResult::Refused;
            }
            summon(world, context, rule.summon, choice, None)
        }
        CreatureInstruction::RunningSummon(rule) => {
            summon(world, context, rule.summon, choice, Some((rule, true)))
        }
        CreatureInstruction::ScriptedSummon(rule) => {
            summon(world, context, rule.summon, choice, Some((rule, false)))
        }
        CreatureInstruction::RuledSummon(instruction) => {
            summon(world, context, *instruction, choice, None)
        }
        CreatureInstruction::SpawnAtActor(spawn) => spawn_at_actor(
            world,
            context,
            RuledSpawnAtActorInstruction {
                creature_entry: spawn.creature_entry,
                target: spawn.target,
                lifetime_ms: spawn.lifetime_ms,
                despawn: SummonDespawn::TimedOrCorpse,
            },
            choice,
        ),
        CreatureInstruction::RuledSpawnAtActor(spawn) => {
            spawn_at_actor(world, context, *spawn, choice)
        }
        CreatureInstruction::SetRangedPosture(posture) => {
            let distance = posture.distance_yd as f32;
            let angle_rad = if posture.distance_yd == 0 {
                0.0
            } else {
                (posture.angle_degrees as f32).to_radians()
            };
            world.set_eventai_ranged_posture(context.creature_guid, distance, angle_rad);
            ActionResult::Applied
        }
        CreatureInstruction::TurnTo(turn) => {
            let guid = context.creature_guid;
            let Some(actor) = world.eventai_unit(guid).filter(|unit| !unit.dead) else {
                return ActionResult::Refused;
            };
            let target = match *turn {
                super::TurnTo::OrientationBits(bits) => {
                    return applied(world.eventai_turn(guid, f32::from_bits(bits), false));
                }
                super::TurnTo::ProvidedTarget => super::combat::unit_target(
                    world,
                    context,
                    InstructionTarget::ProvidedTarget,
                    None,
                    choice,
                ),
                super::TurnTo::NearestPlayer(radius) => world.eventai_nearest_player(guid, radius),
            };
            let Some(target) = target.and_then(|guid| world.eventai_unit(guid)) else {
                return ActionResult::Refused;
            };
            let angle = super::movement::bearing(target.x - actor.x, target.y - actor.y);
            applied(world.eventai_turn(guid, angle, true))
        }
        CreatureInstruction::MoveHome => applied(world.eventai_move_home(context.creature_guid)),
        CreatureInstruction::DistanceFromTarget(_) | CreatureInstruction::Chase(_) => {
            let target = super::combat::unit_target(
                world,
                context,
                InstructionTarget::ProvidedTarget,
                None,
                choice,
            );
            applied(targeted_motion(
                world,
                context.creature_guid,
                target,
                instruction,
            ))
        }
        CreatureInstruction::Movement(operation) => {
            applied(world.apply_eventai_movement(context.creature_guid, *operation))
        }
        CreatureInstruction::Follow(follow) => {
            let Some(target) = super::combat::unit_target(
                world,
                context,
                InstructionTarget::ProvidedTarget,
                None,
                choice,
            ) else {
                return ActionResult::Refused;
            };
            applied(world.eventai_follow(context.creature_guid, target, *follow))
        }
        CreatureInstruction::SetFacing(facing) => {
            let operation = if facing.reset {
                super::MovementOperation::ResetFacing
            } else {
                let Some(target_guid) =
                    super::combat::unit_target(world, context, facing.target, None, choice)
                else {
                    return ActionResult::Refused;
                };
                super::MovementOperation::Face(target_guid)
            };
            applied(world.apply_eventai_movement(context.creature_guid, operation))
        }
        _ => ActionResult::Unsupported,
    }
}

pub(super) fn targeted_motion<W: EventAiWorld>(
    world: &mut W,
    guid: u64,
    target: Option<u64>,
    instruction: &CreatureInstruction,
) -> bool {
    match instruction {
        CreatureInstruction::DistanceFromTarget(distance) => {
            let Some(actor) = world.eventai_unit(guid) else {
                return false;
            };
            if actor.power_type == lyracore_shared::packing::power_type::MANA
                && u64::from(actor.power) * 100
                    < u64::from(actor.max_power) * u64::from(distance.min_mana_pct)
            {
                return false;
            }
            target.is_some_and(|target| {
                world.eventai_distance_from(guid, target, distance.distance_yd as f32)
            })
        }
        CreatureInstruction::Chase(chase) => {
            let victim = world.eventai_victim(guid);
            let Some(target) = (if chase.victim { victim } else { target }) else {
                return false;
            };
            world.eventai_chase(guid, target, chase.motion)
        }
        _ => false,
    }
}

fn spawn_at_actor<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    spawn: RuledSpawnAtActorInstruction,
    choice: u64,
) -> ActionResult {
    let RuledSpawnAtActorInstruction {
        creature_entry,
        target,
        lifetime_ms,
        despawn,
    } = spawn;
    let Some(summoner) = world.eventai_unit(context.creature_guid) else {
        return ActionResult::Refused;
    };
    if !world.eventai_summon_template_exists(creature_entry) {
        return ActionResult::Refused;
    }
    let selected_target = super::combat::unit_target(world, context, target, None, choice);
    // A failed script target lookup cancels the step. An empty attack list alone does not.
    if matches!(target, InstructionTarget::CreatureTarget(_)) && selected_target.is_none() {
        return ActionResult::Refused;
    }
    let sequence = world.eventai_claim_summon_sequence(lifetime_ms);
    let Some(guid) = summon_guid(creature_entry, sequence) else {
        world.eventai_release_summon_sequence(sequence);
        return ActionResult::Refused;
    };
    if world.eventai_spawner_guid(guid).is_some() || world.eventai_unit(guid).is_some() {
        world.eventai_release_summon_sequence(sequence);
        return ActionResult::Refused;
    }
    let location = SummonLocation {
        x: summoner.x,
        y: summoner.y,
        z: summoner.z,
        orientation: summoner.orientation,
        lifetime_ms,
        despawn,
    };
    if !world.eventai_place_summon(sequence, guid, creature_entry, &location, &summoner, true) {
        return ActionResult::Refused;
    }
    if target != InstructionTarget::SelfActor {
        if let Some(target_guid) = selected_target {
            world.eventai_engage_summon(guid, target_guid);
        }
    }
    ActionResult::Applied
}

pub(super) fn default_state(ctx: &ReducerContext, creature_guid: u64) -> CreatureAiState {
    CreatureAiState {
        react_state: initial_react_state(ctx, creature_guid),
        ..initial_state(
            creature_guid,
            crate::creatures::current_life_seq(ctx, creature_guid),
        )
    }
}

/// vmangos `Creature::InitializeReactState`: a life starts passive under the PASSIVE trait
/// (NO_TARGET, IGNORE_COMBAT or INVISIBLE), else aggressive.
pub(super) fn initial_react_state(ctx: &ReducerContext, creature_guid: u64) -> u8 {
    if crate::pass::unit(ctx, creature_guid)
        .is_some_and(|u| crate::creatures::didier::caravan(u.entry))
    {
        return 0;
    }
    react_state_of_traits(crate::pass::unit(ctx, creature_guid).map_or(0, |unit| unit.traits))
}

fn react_state_of_traits(traits: u32) -> u8 {
    if traits & lyracore_shared::constants::creature_traits::PASSIVE != 0 {
        0
    } else {
        2
    }
}

pub(super) fn initial_state(creature_guid: u64, lifecycle_id: u64) -> CreatureAiState {
    CreatureAiState {
        creature_guid,
        phase: 0,
        lifecycle_id,
        engagement_id: 1,
        ranged_distance: 0.0,
        ranged_angle: 0.0,
        ranged_posture_active: false,
        definition_revision: 0,
        active_object: false,
        wakes_cells: false,
        react_state: 2,
        melee_enabled: true,
        melee_explicit: None,
        original_ai_entry: 0,
        guardian_stay: false,
        camp_finders: 0,
        mule_died: false,
        channel_shard: None,
        fog_retarget_ms: 0,
        called_guard: None,
        combat_start: None,
        interrupted_route: false,
        arcing_remaining_ms: 0,
    }
}

pub(crate) fn change_state(
    ctx: &ReducerContext,
    guid: u64,
    change: impl FnOnce(&mut CreatureAiState),
) {
    let table = ctx.db.game_creature_ai_state();
    if let Some(mut state) = table.creature_guid().find(guid) {
        change(&mut state);
        table.creature_guid().update(state);
    } else {
        let mut state = default_state(ctx, guid);
        change(&mut state);
        table.insert(state);
    }
}

/// Command 27 keeps the original AI, including when a delayed script changes the entry.
/// Record it before the template reload can dispatch another event through an aura.
pub(crate) fn script_update_entry(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> Result<(), String> {
    let actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|actor| !actor.is_player() && !actor.dead)
        .ok_or_else(|| format!("template subject {guid} is unavailable"))?;
    if actor.entry == entry {
        return Ok(());
    }
    if ctx
        .db
        .game_creature_template()
        .entry()
        .find(entry)
        .is_none()
    {
        return Err(format!("creature template {entry} is missing"));
    }
    change_state(ctx, guid, |state| {
        if state.original_ai_entry == 0 {
            state.original_ai_entry = actor.entry;
        }
    });
    crate::creatures::presentation::update_entry(ctx, guid, entry)
}

pub(crate) fn set_guardian_stay(ctx: &ReducerContext, guid: u64, stay: bool) {
    change_state(ctx, guid, |state| state.guardian_stay = stay);
}

pub(crate) fn set_active_object(
    ctx: &ReducerContext,
    creature_guid: u64,
    active: bool,
) -> Result<(), String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
        .ok_or_else(|| format!("active-object creature {creature_guid} is unavailable"))?;
    // A script can count on the creatures around its actor.
    change_state(ctx, creature_guid, |state| {
        state.active_object = active;
        state.wakes_cells = active;
    });
    Ok(())
}

pub(crate) fn set_react_state(
    ctx: &ReducerContext,
    creature_guid: u64,
    react: CreatureReactState,
) -> Result<(), String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
        .ok_or_else(|| format!("react-state creature {creature_guid} is unavailable"))?;
    change_state(ctx, creature_guid, |state| {
        state.react_state = match react {
            CreatureReactState::Passive => 0,
            CreatureReactState::Defensive => 1,
            CreatureReactState::Aggressive => 2,
        }
    });
    Ok(())
}

/// CreatureAISelector gives explicit AI and guards precedence over CritterAI.
pub(crate) fn ordinary_critter(ctx: &ReducerContext, guid: u64) -> bool {
    crate::pass::unit(ctx, guid).is_some_and(|unit| {
        !unit.is_player()
            && unit.owner_guid == 0
            && crate::combat::reads::creature(ctx, unit.entry).is_some_and(|t| {
                t.creature_type == crate::spell::CRITTER_TYPE
                    && t.traits & lyracore_shared::constants::creature_traits::GUARD_AI == 0
            })
            && super::combat::definition_for(ctx, guid).rules.is_empty()
    })
}

pub(crate) fn react_state(ctx: &ReducerContext, creature_guid: u64) -> CreatureReactState {
    if ordinary_critter(ctx, creature_guid) {
        return CreatureReactState::Passive;
    }
    scripted_react_state(ctx, creature_guid)
}

pub(crate) fn scripted_react_state(ctx: &ReducerContext, creature_guid: u64) -> CreatureReactState {
    match ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .map(|state| state.react_state)
        .unwrap_or_else(|| initial_react_state(ctx, creature_guid))
    {
        0 => CreatureReactState::Passive,
        1 => CreatureReactState::Defensive,
        _ => CreatureReactState::Aggressive,
    }
}

/// Map::ScriptCommand_RespawnCreature calls SetDeathState(JUST_DIED) directly.
/// This clears combat and auras without awarding a kill or running Unit::Kill.
fn just_died(ctx: &ReducerContext, mut unit: crate::WorldEntity) -> Option<crate::WorldEntity> {
    if unit.dead {
        return Some(unit);
    }
    let guid = unit.guid;
    crate::creatures::leg::stop(ctx, &mut unit);
    unit.dead = true;
    unit.health = 0;
    unit.target_guid = 0;
    unit.npc_flags = 0;
    unit.update(ctx);
    crate::combat::disengage(ctx, guid);
    crate::combo::forget(ctx, guid);
    crate::spell::break_channel(ctx, guid);
    crate::spell::remove_auras_on_death(ctx, guid);
    ctx.db.game_world_entity().guid().find(guid)
}

fn respawn_dynamic(
    ctx: &ReducerContext,
    guid: u64,
    scope: (u32, u64),
    even_alive: bool,
) -> Result<(), String> {
    let table = ctx.db.game_creature_ai_summon_expiry();
    if let Some(mut timer) = table.creature_guid().find(guid) {
        if let Some(spawn) = timer
            .waiting
            .as_mut()
            .filter(|s| (s.map_id, s.instance_id) == scope)
        {
            spawn.respawn_at = crate::time::now(ctx);
            rearm(ctx, timer, 1);
            return Ok(());
        }
    }
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.is_player() && (u.map_id, u.instance_id) == scope && (u.dead || even_alive))
        .ok_or_else(|| format!("cannot respawn creature {guid}"))?;
    // Pet::SetDeathState keeps the owner's active pet and applies the happiness cost once.
    if !entity.dead
        && entity.owner_guid != 0
        && !lyracore_shared::instance::BATTLEGROUND_MAPS.contains(&entity.map_id)
    {
        use crate::creatures::pet_care::{modify_happiness, HAPPINESS_BAND};
        modify_happiness(ctx, guid, -(HAPPINESS_BAND as i32));
    }
    let flags = entity.npc_flags;
    let Some(mut unit) = just_died(ctx, entity) else {
        return Ok(());
    };
    if let Some(timer) = temporary_timer(ctx, guid) {
        if timer.despawn.survives_removal() {
            wait_for_respawn(ctx, timer, &unit, crate::time::now(ctx));
        } else {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
        return Ok(());
    }
    crate::creatures::reset_creature_lifecycle(ctx, guid);
    crate::loot::reap_corpse_loot_family(ctx, guid);
    crate::creatures::tick::cancel_corpse(ctx, guid);
    unit.npc_flags = flags;
    unit.dynamic_flags = 0;
    unit.unit_flags &= !lyracore_shared::constants::unit_flags::STUNNED;
    unit.health = unit.max_health;
    unit.power = unit.max_power;
    unit.dead = false;
    let unit = unit.update(ctx);
    let pose = crate::world::position(ctx, &unit);
    crate::hooks::fire_on_creature_spawn(
        ctx,
        &crate::hooks::CreatureSpawnPayload {
            guid,
            entry: unit.entry,
            x: pose.x,
            y: pose.y,
            z: pose.z,
        },
    );
    Ok(())
}

/// Creature::Respawn removes the old life and makes the normal spawn tick due now.
/// A GUID can still address its spawn after the corpse has decayed.
pub(crate) fn respawn(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    guid: u64,
    even_alive: bool,
) -> Result<(), String> {
    use crate::game_creature_spawn;
    let spawns = ctx.db.game_creature_spawn();
    let local = |s: &crate::CreatureSpawn| s.map_id == map_id && s.instance_id == instance_id;
    let Some(mut spawn) = spawns
        .guid()
        .find(guid)
        .filter(local)
        .or_else(|| spawns.by_source_guid().filter(guid).find(local))
    else {
        return respawn_dynamic(ctx, guid, (map_id, instance_id), even_alive);
    };
    if let Some(entity) = ctx.db.game_world_entity().guid().find(spawn.guid) {
        if entity.is_player() || entity.map_id != map_id || entity.instance_id != instance_id {
            return Err(format!("invalid creature for respawn {}", spawn.guid));
        }
        if !entity.dead && !even_alive {
            return Err(format!("cannot respawn living creature {}", spawn.guid));
        }
        let _ = just_died(ctx, entity);
        crate::creatures::despawn_creature_entity(ctx, spawn.guid);
    }
    spawn.despawn_at = crate::time::timer_never(ctx);
    spawn.respawn_at = crate::time::now(ctx);
    spawns.guid().update(spawn);
    Ok(())
}

pub(crate) fn force_despawn(
    ctx: &ReducerContext,
    creature_guid: u64,
    delay_ms: u32,
) -> Result<(), String> {
    schedule_despawn(ctx, creature_guid, delay_ms, 0)
}

/// `respawn_secs` and the roll that replaces zero belong to the death that this gives a living
/// creature.
fn despawn_now(ctx: &ReducerContext, unit: &crate::WorldEntity, respawn_secs: u32) {
    use crate::game_creature_spawn;
    if unit.dead {
        crate::creatures::remove_corpse(ctx, unit.guid);
        return;
    }
    let guid = unit.guid;
    crate::creatures::despawn_creature_entity(ctx, guid);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(guid) {
        let respawn_secs = if respawn_secs == 0 {
            let (_, delay) = spawn.respawn_delays(ctx.random(), ctx.random());
            spawn.population_delay(delay, || crate::native::vendor_session_population(ctx))
        } else {
            respawn_secs
        };
        spawn.despawn_at = crate::time::timer_never(ctx);
        spawn.respawn_at = crate::time::now(ctx)
            .checked_add(TimeDuration::from_micros(
                i64::from(respawn_secs) * 1_000_000,
            ))
            .unwrap_or_else(|| crate::time::timer_never(ctx));
        spawns.guid().update(spawn);
    }
}

pub(crate) fn schedule_despawn(
    ctx: &ReducerContext,
    creature_guid: u64,
    delay_ms: u32,
    respawn_secs: u32,
) -> Result<(), String> {
    let unit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player())
        .ok_or_else(|| format!("forced-despawn creature {creature_guid} is unavailable"))?;
    // TemporarySummon::UnSummon(delay) replaces the countdown and still pauses under charm.
    if delay_ms > 0 {
        if let Some(mut timer) = temporary_timer(ctx, creature_guid) {
            timer.despawn = SummonDespawn::Timed;
            timer.remaining_ms = delay_ms;
            timer.last_checked_ms = crate::time::now_ms(ctx);
            rearm(ctx, timer, next_check_ms(delay_ms));
            return Ok(());
        }
    }
    // Allow the death event to finish removing auras before teardown.
    let delay_ms = delay_ms.max(u32::from(unit.dead));
    if delay_ms == 0 {
        despawn_now(ctx, &unit, respawn_secs);
        return Ok(());
    }
    ctx.db
        .game_creature_ai_forced_despawn()
        .creature_guid()
        .delete(creature_guid);
    ctx.db
        .game_creature_ai_forced_despawn()
        .insert(CreatureAiForcedDespawn {
            scheduled_id: 0,
            scheduled_at: schedule_after(ctx, delay_ms),
            creature_guid,
            respawn_secs,
        });
    Ok(())
}

pub(crate) fn drop_forced_despawn(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_ai_forced_despawn()
        .creature_guid()
        .delete(creature_guid);
}

#[reducer]
pub fn fire_eventai_forced_despawn(ctx: &ReducerContext, row: CreatureAiForcedDespawn) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if let Some(unit) = ctx.db.game_world_entity().guid().find(row.creature_guid) {
        despawn_now(ctx, &unit, row.respawn_secs);
    }
}

pub(crate) fn remove_guardians(
    ctx: &ReducerContext,
    summoner_guid: u64,
    creature_entry: u32,
) -> Result<(), String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(summoner_guid)
        .filter(|entity| !entity.is_player())
        .ok_or_else(|| format!("guardian owner {summoner_guid} is unavailable"))?;
    if let Some(pet) = crate::creatures::pet_of(ctx, summoner_guid) {
        if creature_entry == 0 || pet.entry == creature_entry {
            crate::creatures::despawn_pets(ctx, summoner_guid);
        }
    }
    let guardians: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_owner_guid()
        .filter(summoner_guid)
        .filter(|entity| creature_entry == 0 || entity.entry == creature_entry)
        .filter(|entity| crate::creatures::guardian::is_guardian(ctx, entity.guid))
        .map(|entity| entity.guid)
        .collect();
    for guid in guardians {
        crate::creatures::despawn_creature_entity(ctx, guid);
    }
    Ok(())
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn mark_summon_origin_for_debug(
    ctx: &ReducerContext,
    creature_guid: u64,
    summoner_guid: u64,
) {
    let origins = ctx.db.game_creature_ai_summon_origin();
    sparse::insert!(
        origins,
        CreatureAiSummonOrigin {
            creature_guid,
            summoner_guid,
            home: None,
            creator_guid: 0,
            created_by_spell: 0,
            totem_level: 0,
        }
    );
}

fn applied(applied: bool) -> ActionResult {
    if applied {
        ActionResult::Applied
    } else {
        ActionResult::Refused
    }
}

pub(crate) fn ranged_posture(ctx: &ReducerContext, creature_guid: u64) -> Option<(f32, f32)> {
    let creature = ctx.db.game_world_entity().guid().find(creature_guid)?;
    if !super::runs_eventai(ctx, &creature) {
        return None;
    }
    ctx.db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .filter(|state| state.ranged_posture_active)
        .map(|state| (state.ranged_distance, state.ranged_angle))
}

pub(crate) fn drop_summon_expiry(ctx: &ReducerContext, creature_guid: u64) {
    if waiting_summon(ctx, creature_guid).is_some()
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(creature_guid)
            .is_some()
    {
        return;
    }
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .delete(creature_guid);
    let origins = ctx.db.game_creature_ai_summon_origin();
    if let Some(origin) = origins.creature_guid().find(creature_guid) {
        // Claim the notification before a script can recursively remove this summon.
        origins.creature_guid().delete(creature_guid);
        if origin.summoner_guid == 0 {
            crate::game_events::scourge::cities::removed(ctx, creature_guid);
        }
        super::edges::notify_summoner(
            ctx,
            super::EventKind::OnSummonedDespawn,
            origin.summoner_guid,
            creature_guid,
        );
    }
}

fn summon<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: RuledSummonInstruction,
    choice: u64,
    script: Option<(&super::model::RunningSummon, bool)>,
) -> ActionResult {
    let RuledSummonInstruction {
        creature_entry,
        summon_location_id,
        target,
        despawn,
    } = instruction;
    let Some(summoner) = world.eventai_unit(context.creature_guid) else {
        return ActionResult::Refused;
    };
    let Some(mut location) = world.eventai_summon_location(summon_location_id) else {
        return ActionResult::Refused;
    };
    location.despawn = despawn;
    if !world.eventai_summon_template_exists(creature_entry) {
        return ActionResult::Refused;
    }
    if ![location.x, location.y, location.z, location.orientation]
        .into_iter()
        .all(f32::is_finite)
    {
        return ActionResult::Refused;
    }

    let selected_target = super::combat::unit_target(world, context, target, None, choice);
    let sequence = world.eventai_claim_summon_sequence(location.lifetime_ms);
    let Some(guid) = summon_guid(creature_entry, sequence) else {
        world.eventai_release_summon_sequence(sequence);
        return ActionResult::Refused;
    };
    if world.eventai_spawner_guid(guid).is_some() || world.eventai_unit(guid).is_some() {
        world.eventai_release_summon_sequence(sequence);
        return ActionResult::Refused;
    }
    if !world.eventai_place_summon(sequence, guid, creature_entry, &location, &summoner, false) {
        return ActionResult::Refused;
    }
    if let Some((script, run_by_default)) = script {
        if run_by_default {
            world.apply_eventai_movement(
                guid,
                super::MovementOperation::SetWalking(super::model::WalkingMode::RunByDefault),
            );
        }
        let provided = super::combat::unit_target(
            world,
            context,
            InstructionTarget::ProvidedTarget,
            None,
            choice,
        )
        .unwrap_or(0);
        return applied(world.eventai_start_relay(
            script.relay_id,
            guid,
            provided,
            choice,
            script.catalogue_version,
        ));
    }

    if target != InstructionTarget::SelfActor {
        if let Some(target_guid) = selected_target {
            world.eventai_engage_summon(guid, target_guid);
        }
    }
    ActionResult::Applied
}

pub(crate) fn summon_life_seq(ctx: &ReducerContext, creature_guid: u64) -> u64 {
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(creature_guid)
        .map_or(0, |expiry| expiry.life_seq)
}

pub(super) fn claim_summon_sequence(ctx: &ReducerContext, lifetime_ms: u32) -> u64 {
    claim_sequence(ctx, lifetime_ms, next_check_ms(lifetime_ms))
}

fn claim_sequence(ctx: &ReducerContext, lifetime_ms: u32, delay_ms: u32) -> u64 {
    ctx.db
        .game_creature_ai_summon_expiry()
        .insert(CreatureAiSummonExpiry {
            scheduled_id: 0,
            scheduled_at: schedule_after(ctx, delay_ms),
            creature_guid: 0,
            lifetime_ms,
            remaining_ms: lifetime_ms,
            last_checked_ms: crate::time::now_ms(ctx),
            life_seq: 0,
            paused: false,
            home_orientation: 0.0,
            waiting: None,
            waiting_entry: 0,
            guardian_faction: None,
            totem_slot: None,
            despawn: SummonDespawn::TimedOrCorpse,
        })
        .scheduled_id
}

pub(super) fn release_summon_sequence(ctx: &ReducerContext, sequence: u64) {
    ctx.db
        .game_creature_ai_summon_expiry()
        .scheduled_id()
        .delete(sequence);
}

pub(super) fn place_summon(
    ctx: &ReducerContext,
    sequence: u64,
    guid: u64,
    entry: u32,
    location: &SummonLocation,
    summoner: &EventAiUnit,
    at_contact: bool,
) -> bool {
    // CreatureCreatePos measures CONTACT_DISTANCE between the two models.
    let contact = at_contact.then(|| {
        let radius = crate::pass::unit(ctx, summoner.guid).map_or(0.389, |unit| {
            crate::combat::reach::bounding_radius(ctx, &unit)
        });
        Contact {
            angle: summoner.orientation,
            radius,
        }
    });
    if !place_summon_entity(
        ctx,
        sequence,
        guid,
        entry,
        location,
        Summoner {
            guid: summoner.guid,
            map_id: summoner.map_id,
            instance_id: summoner.instance_id,
            faction_template: summoner.faction_template,
            contact,
        },
        SummonKind::Temporary,
    ) {
        return false;
    }
    notify_summoner(ctx, summoner.guid, guid, entry).is_ok()
}

fn notify_summoner(ctx: &ReducerContext, owner: u64, guid: u64, entry: u32) -> Result<u64, String> {
    super::edges::eventai_on_summoned(ctx, owner, guid, entry);
    // JustSummoned itself can run a script which removes the new creature.
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .map(|_| guid)
        .ok_or_else(|| format!("summon {guid} removed by its summoner"))
}

struct Summoner {
    guid: u64,
    map_id: u32,
    instance_id: u64,
    faction_template: u32,
    contact: Option<Contact>,
}

struct Contact {
    angle: f32,
    radius: f32,
}

// vMaNGOS d9173eca WorldObject::SummonCreature and CreatureCreatePos::SelectFinalPoint.
// Zero XYZ means contact distance. The authored angle offsets the point, not the facing.
fn summon_contact(
    location: &mut SummonLocation,
    at: crate::world::Position,
    radius: f32,
) -> Option<Contact> {
    if (location.x, location.y, location.z) != (0.0, 0.0, 0.0) {
        return None;
    }
    let angle = at.orientation + location.orientation;
    (location.x, location.y, location.z, location.orientation) = (at.x, at.y, at.z, at.orientation);
    Some(Contact { angle, radius })
}

enum SummonKind {
    Temporary,
    Wild(u32),
    Guardian {
        seed: u32,
        spell: u32,
        cast_item: Option<u64>,
    },
    Scripted(u32),
    Totem {
        slot: u8,
        health: u32,
        spell: u32,
    },
}

fn place_at_contact(
    ctx: &ReducerContext,
    entity: &mut crate::WorldEntity,
    home: &mut CreaturePathPoint,
    location: &SummonLocation,
    contact: Contact,
) {
    // CreatureCreatePos::SelectFinalPoint uses the created model's bounding radius.
    let radius = contact.radius + 0.5 + crate::combat::reach::bounding_radius(ctx, entity);
    for step in 0..8 {
        let direction = contact.angle + step as f32 * std::f32::consts::FRAC_PI_4;
        let x = location.x + radius * direction.cos();
        let y = location.y + radius * direction.sin();
        let z = crate::terrain::snap_z(ctx, entity.map_id, entity.instance_id, x, y, location.z);
        if crate::vmap::static_los_clear(
            ctx,
            entity.map_id,
            [location.x, location.y, location.z + 1.0],
            [x, y, z + 1.0],
        ) {
            *home = CreaturePathPoint { x, y, z };
            entity
                .place(x, y, z, crate::world::MoveClock::Unchanged)
                .unexplored();
            break;
        }
    }
}

// JustSummoned in arathi_highlands.cpp and boss_herod.cpp. Herod's trainees
// return before SetNoXP, unlike his myrmidons.
fn no_xp_summoner(entry: u32) -> Option<u32> {
    match entry {
        2595 | 2596 => Some(crate::creatures::breen::ENTRY),
        4295 => Some(3975),
        _ => None,
    }
}

// EffectSummonGuardian scales only guardians cast by Engineering trinkets.
fn engineering_guardian_level(
    ctx: &ReducerContext,
    owner: &crate::WorldEntity,
    item: u64,
) -> Option<u32> {
    use crate::{game_item_instance, game_item_template, skill::skill_line::ENGINEERING};
    if !owner.is_player() {
        return None;
    }
    let source = ctx.db.game_item_instance().guid().find(item)?;
    let template = ctx.db.game_item_template().entry().find(source.entry)?;
    if template.required_skill != ENGINEERING
        || template.inventory_type != crate::items::invtype::TRINKET
    {
        return None;
    }
    let skill = crate::skill::skill_value(ctx, owner.guid, ENGINEERING, false);
    (skill != 0).then_some(skill / crate::skill::SKILL_PER_LEVEL)
}

fn place_summon_entity(
    ctx: &ReducerContext,
    sequence: u64,
    guid: u64,
    entry: u32,
    location: &SummonLocation,
    summoner: Summoner,
    kind: SummonKind,
) -> bool {
    let guardian_seed = match kind {
        SummonKind::Guardian { seed, .. } => Some(seed),
        _ => None,
    };
    let expiry_table = ctx.db.game_creature_ai_summon_expiry();
    if let Some(mut expiry) = expiry_table.scheduled_id().find(sequence) {
        expiry.creature_guid = guid;
        expiry.guardian_faction = guardian_seed.map(|_| summoner.faction_template);
        if let SummonKind::Totem { slot, .. } = kind {
            expiry.totem_slot = Some(slot);
        }
        // Capture the claim id before re-insertion can assign a different lifetime-check id.
        expiry.life_seq = sequence;
        expiry.home_orientation = location.orientation;
        expiry.despawn = location.despawn;
        expiry_table.scheduled_id().update(expiry);
    } else {
        return false;
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(entry) else {
        release_summon_sequence(ctx, sequence);
        return false;
    };

    let spawn = crate::CreatureSpawn {
        respawn_secs: u32::MAX,
        ..crate::CreatureSpawn::temporary(
            ctx,
            guid,
            entry,
            summoner.map_id,
            summoner.instance_id,
            [location.x, location.y, location.z, location.orientation],
        )
    };
    let mut entity = crate::creatures::build_creature_entity(
        ctx,
        &spawn,
        &template,
        guardian_seed.unwrap_or_else(|| ctx.random()),
        summoner.instance_id,
    );
    let template_level = entity.level;
    if no_xp_summoner(entry).is_some_and(|expected| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(summoner.guid)
            .is_some_and(|owner| owner.entry == expected)
    }) {
        entity.no_kill_reward = true;
    }
    let mut home = CreaturePathPoint {
        x: location.x,
        y: location.y,
        z: location.z,
    };
    if let Some(contact) = summoner.contact {
        place_at_contact(ctx, &mut entity, &mut home, location, contact);
    }
    if !matches!(
        kind,
        SummonKind::Temporary | SummonKind::Scripted(_) | SummonKind::Wild(_)
    ) {
        entity.owner_guid = summoner.guid;
        entity.faction_template = summoner.faction_template;
        if let Some(owner) = ctx.db.game_world_entity().guid().find(summoner.guid) {
            crate::pvp::inherit_flag(&owner, &mut entity);
            // A nonpositive EffectMultipleValue uses the NPC summoner’s level.
            if guardian_seed.is_some()
                && matches!(entry, 8996 | 6066 | 7527 | 8836 | 10697)
                && !owner.is_player()
            {
                entity.level = owner.level;
            }
            if guardian_seed.is_some() && entry == 11197 && owner.entry == 10440 {
                entity.level = owner.level.saturating_sub(2).max(1);
            }
            if guardian_seed.is_some() && entry == 11199 {
                use lyracore_shared::constants::creature_traits;
                entity.traits |= creature_traits::SESSILE | creature_traits::NO_MELEE;
            }
            if let SummonKind::Guardian {
                cast_item: Some(item),
                ..
            } = kind
            {
                if let Some(level) = engineering_guardian_level(ctx, &owner, item) {
                    entity.level = level;
                }
            }
            // Corrupt Forces of Nature uses the caster level minus five.
            if guardian_seed.is_some() && entry == 13743 && !owner.is_player() && owner.level > 5 {
                entity.level = owner.level - 5;
            }
            if let SummonKind::Totem { slot, health, .. } = kind {
                entity.level = owner.level;
                use lyracore_shared::constants::creature_traits;
                entity.traits |= creature_traits::SESSILE | creature_traits::NO_MELEE;
                if health != 0 {
                    entity.health = health;
                    entity.max_health = health;
                }
                if owner.is_player() {
                    entity.unit_flags |= lyracore_shared::constants::unit_flags::PLAYER_CONTROLLED;
                }
                let angle = totem_angle(location.orientation, slot);
                home = crate::creatures::totem::position(ctx, &owner, &entity, angle);
                entity
                    .place(home.x, home.y, home.z, crate::world::MoveClock::Unchanged)
                    .unexplored();
            }
        }
    }
    let (creator_guid, created_by_spell) = match kind {
        SummonKind::Wild(spell) => (0, spell),
        SummonKind::Guardian { spell, .. }
        | SummonKind::Scripted(spell)
        | SummonKind::Totem { spell, .. } => (summoner.guid, spell),
        _ => (0, 0),
    };
    let origins = ctx.db.game_creature_ai_summon_origin();
    sparse::insert!(
        origins,
        CreatureAiSummonOrigin {
            creature_guid: guid,
            summoner_guid: summoner.guid,
            home: Some(home),
            creator_guid,
            created_by_spell,
            totem_level: if matches!(kind, SummonKind::Totem { .. }) {
                template_level
            } else {
                0
            },
        }
    );
    crate::gameobject::endurance::prepare(&mut entity);
    let placed = if matches!(kind, SummonKind::Totem { .. }) {
        crate::creatures::spawn::insert_at_chosen_height(ctx, entity)
    } else if matches!(kind, SummonKind::Temporary)
        && lyracore_shared::guid::is_creature(summoner.guid)
    {
        crate::creatures::spawn::insert_temporary(ctx, entity, summoner.guid)
    } else {
        crate::creatures::spawn::try_insert_creature_entity(ctx, entity)
    };
    // Notice and OnSpawn can synchronously despawn the actor. Normal despawn
    // already claimed its expiry. Only unwind an unplaced life we still own,
    // never a queued respawn or another life reusing the same GUID.
    if !placed || ctx.db.game_world_entity().guid().find(guid).is_none() {
        if let Some(expiry) = expiry_table
            .creature_guid()
            .find(guid)
            .filter(|row| row.life_seq == sequence && row.waiting.is_none())
        {
            ctx.db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .delete(guid);
            release_summon_sequence(ctx, expiry.scheduled_id);
        }
        return false;
    }
    if template.creator_loot && created_by_spell != 0 && creator_guid != 0 {
        crate::loot::tag::tag_for_creator(ctx, guid, creator_guid);
    }
    true
}

pub(super) fn engage_summon(ctx: &ReducerContext, creature_guid: u64, target_guid: u64) {
    crate::combat::arm_creature_engagement(ctx, creature_guid, target_guid, true);
}

pub(in crate::creatures) fn is_temporary_summon(ctx: &ReducerContext, creature_guid: u64) -> bool {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(creature_guid)
        .is_some()
}

pub(super) fn place_relay_summon(
    ctx: &ReducerContext,
    summoner_guid: u64,
    entry: u32,
    mut location: SummonLocation,
    active: bool,
    run_by_default: bool,
) -> Result<u64, String> {
    let guid = if let Some(summoner) =
        super::relay::script_unit(ctx, summoner_guid).filter(|unit| !unit.dead || !unit.is_player())
    {
        let contact = summon_contact(
            &mut location,
            crate::world::position(ctx, &summoner),
            crate::combat::reach::bounding_radius(ctx, &summoner),
        );
        place_owned_summon(
            ctx,
            &summoner,
            entry,
            location,
            SummonKind::Temporary,
            contact,
        )?
    } else {
        let object = ctx
            .db
            .game_gameobject()
            .guid()
            .find(summoner_guid)
            .filter(|object| !object.despawned)
            .ok_or_else(|| format!("relay summoner {summoner_guid} is unavailable"))?;
        place_object_summon(ctx, &object, entry, location)?
    };
    if active {
        set_active_object(ctx, guid, true)?;
    }
    if run_by_default {
        super::movement::apply_relay_walking(ctx, guid, super::RelayForcedMovement::Run)?;
    }
    Ok(guid)
}

/// A scheduled world event retains its original location even if its player has left.
pub(crate) fn place_delayed_summon(
    ctx: &ReducerContext,
    summoner_guid: u64,
    map_id: u32,
    instance_id: u64,
    entry: u32,
    location: SummonLocation,
) -> Result<u64, String> {
    let summoner = Summoner {
        guid: summoner_guid,
        map_id,
        instance_id,
        faction_template: 0,
        contact: None,
    };
    let guid = create_summon(ctx, summoner, entry, location, SummonKind::Temporary)?;
    notify_summoner(ctx, summoner_guid, guid, entry)
}

pub(crate) fn place_temporary_summon(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
) -> Result<u64, String> {
    place_owned_summon(ctx, caster, entry, location, SummonKind::Temporary, None)
}

pub(crate) fn place_guardian(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
    level_roll: u32,
) -> Result<u64, String> {
    place_spell_guardian(ctx, caster, entry, location, level_roll, 0, None)
}

pub(crate) fn place_spell_guardian(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
    level_roll: u32,
    spell: u32,
    cast_item: Option<u64>,
) -> Result<u64, String> {
    place_owned_summon(
        ctx,
        caster,
        entry,
        location,
        SummonKind::Guardian {
            seed: level_roll,
            spell,
            cast_item,
        },
        None,
    )
}

pub(crate) fn place_wild_summon(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
    spell: u32,
) -> Result<u64, String> {
    place_owned_summon(ctx, caster, entry, location, SummonKind::Wild(spell), None)
}

pub(crate) fn place_scripted_summon(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
    spell: u32,
) -> Result<u64, String> {
    place_owned_summon(
        ctx,
        caster,
        entry,
        location,
        SummonKind::Scripted(spell),
        None,
    )
}

// SPELL_EFFECT_SUMMON_TOTEM (74) has no elemental slot and replaces no other totem.
const NO_TOTEM_SLOT: u8 = 4;

pub(crate) fn place_totem(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    health: u32,
    lifetime_ms: u32,
    slot: Option<u8>,
    spell: u32,
) -> Result<u64, String> {
    let at = crate::world::position(ctx, caster);
    place_owned_summon(
        ctx,
        caster,
        entry,
        SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: at.orientation,
            lifetime_ms,
            despawn: SummonDespawn::Timed,
        },
        SummonKind::Totem {
            slot: slot.unwrap_or(NO_TOTEM_SLOT),
            health,
            spell,
        },
        None,
    )
}

fn totem_angle(orientation: f32, slot: u8) -> f32 {
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
    if slot == NO_TOTEM_SLOT {
        return orientation;
    }
    orientation + FRAC_PI_4 - f32::from(slot) * FRAC_PI_2
}

pub(crate) fn totem_slot(ctx: &ReducerContext, guid: u64) -> Option<u8> {
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(guid)?
        .totem_slot
}

/// vmangos Spell::EffectSummonTotem removes the previous occupant before template lookup.
pub(crate) fn summon_totem(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &crate::Spell,
    effect: &crate::SpellEffect,
    points: i32,
) -> Result<u64, String> {
    let unslotted = effect.p1 == i32::from(NO_TOTEM_SLOT)
        && lyracore_shared::spell::unslotted_totem(spell.spell_id) == Some(effect.p0 as u32);
    if effect.p0_kind != crate::spell::P_ENTRY || (!unslotted && !(0..4).contains(&effect.p1)) {
        return Err("invalid totem definition".to_string());
    }
    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    let slot = effect.p1 as u8;
    if !unslotted {
        let old = ctx
            .db
            .game_world_entity()
            .by_owner_guid()
            .filter(caster_guid)
            .find(|unit| totem_slot(ctx, unit.guid) == Some(slot));
        if let Some(old) = old {
            despawn_temporary_summon(ctx, old.guid);
        }
    }
    place_totem(
        ctx,
        &caster,
        effect.p0.max(0) as u32,
        points.max(0) as u32,
        spell.duration_ms,
        (!unslotted).then_some(slot),
        spell.spell_id,
    )
}

fn place_owned_summon(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
    location: SummonLocation,
    kind: SummonKind,
    contact: Option<Contact>,
) -> Result<u64, String> {
    let summoner = Summoner {
        guid: caster.guid,
        map_id: caster.map_id,
        instance_id: caster.instance_id,
        faction_template: caster.faction_template,
        contact,
    };
    let guid = create_summon(ctx, summoner, entry, location, kind)?;
    notify_summoner(ctx, caster.guid, guid, entry)
}

/// GameObjects have no Unit AI or pet ownership. Origin and expiry belong to
/// the summon and are removed by drop_summon_expiry even if its object is gone.
pub(crate) fn place_object_summon(
    ctx: &ReducerContext,
    go: &crate::GameObject,
    entry: u32,
    location: SummonLocation,
) -> Result<u64, String> {
    place_object_spell_summon(ctx, go, entry, location, 0)
}

pub(crate) fn place_object_spell_summon(
    ctx: &ReducerContext,
    go: &crate::GameObject,
    entry: u32,
    mut location: SummonLocation,
    spell: u32,
) -> Result<u64, String> {
    let contact = summon_contact(
        &mut location,
        crate::world::Position {
            x: go.x,
            y: go.y,
            z: go.z,
            orientation: go.orientation,
        },
        0.389,
    );
    let summoner = Summoner {
        guid: go.guid,
        map_id: go.map_id,
        instance_id: go.instance_id,
        faction_template: 0,
        contact,
    };
    create_summon(ctx, summoner, entry, location, SummonKind::Wild(spell))
}

fn create_summon(
    ctx: &ReducerContext,
    summoner: Summoner,
    entry: u32,
    location: SummonLocation,
    kind: SummonKind,
) -> Result<u64, String> {
    if ctx
        .db
        .game_creature_template()
        .entry()
        .find(entry)
        .is_none()
    {
        return Err(format!("summon template {entry} is missing"));
    }
    if ![location.x, location.y, location.z, location.orientation]
        .into_iter()
        .all(f32::is_finite)
    {
        return Err("summon location must be finite".to_string());
    }
    let sequence = if matches!(kind, SummonKind::Totem { .. }) {
        claim_sequence(
            ctx,
            location.lifetime_ms,
            location.lifetime_ms.clamp(1, TOTEM_CHECK_MS),
        )
    } else {
        claim_summon_sequence(ctx, location.lifetime_ms)
    };
    let Some(guid) = summon_guid(entry, sequence) else {
        release_summon_sequence(ctx, sequence);
        return Err("summon sequence is unavailable".to_string());
    };
    if ctx.db.game_world_entity().guid().find(guid).is_some() || waiting_summon(ctx, guid).is_some()
    {
        release_summon_sequence(ctx, sequence);
        return Err(format!("summon guid {guid} is already live"));
    }
    place_summon_entity(ctx, sequence, guid, entry, &location, summoner, kind)
        .then_some(guid)
        .ok_or_else(|| format!("summon {guid} did not survive placement"))
}

fn summon_guid(entry: u32, scheduled_id: u64) -> Option<u64> {
    let sequence = scheduled_id.checked_sub(1)? % SUMMON_SEQUENCE_MASK + 1;
    Some(lyracore_package_delta::packed_creature_spawn_guid(
        entry,
        (SUMMON_LOW_BAND | sequence) as u32,
    ))
}

fn next_check_ms(remaining_ms: u32) -> u32 {
    remaining_ms.clamp(1, SUMMON_CHECK_MS)
}

pub(crate) fn summon_lifetime_after(
    engaged: bool,
    lifetime_ms: u32,
    remaining_ms: u32,
    elapsed_ms: u32,
) -> Option<u32> {
    if engaged {
        return Some(lifetime_ms);
    }
    let remaining = remaining_ms.saturating_sub(elapsed_ms);
    (remaining != 0).then_some(remaining)
}

// Zero is a guardian without a lifetime.
fn guardian_delay_ms(remaining_ms: u32) -> u32 {
    if remaining_ms == 0 {
        u32::MAX
    } else {
        remaining_ms
    }
}

fn schedule_after(ctx: &ReducerContext, delay_ms: u32) -> ScheduleAt {
    let fire_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(i64::from(delay_ms) * 1_000))
        .unwrap_or(crate::time::now(ctx));
    crate::time::schedule_time(ctx, fire_at)
}

fn rearm(ctx: &ReducerContext, mut expiry: CreatureAiSummonExpiry, delay_ms: u32) {
    let table = ctx.db.game_creature_ai_summon_expiry();
    table.scheduled_id().delete(expiry.scheduled_id);
    expiry.scheduled_id = 0;
    expiry.scheduled_at = schedule_after(ctx, delay_ms.max(1));
    table.insert(expiry);
}

pub(crate) fn restart_guardian_timer(
    ctx: &ReducerContext,
    mut expiry: CreatureAiSummonExpiry,
    remaining_ms: u32,
) {
    expiry.remaining_ms = remaining_ms;
    expiry.last_checked_ms = crate::time::now_ms(ctx);
    rearm(ctx, expiry, guardian_delay_ms(remaining_ms));
}

/// Removes each guardian whose owner is gone or more than 120 yd away.
pub(crate) fn dismiss_lost_guardians(ctx: &ReducerContext, covers: impl Fn(u64) -> bool) {
    let units = ctx.db.game_world_entity();
    let lost: Vec<_> = ctx
        .db
        .game_creature_ai_summon_expiry()
        .iter()
        .filter(|row| row.guardian_faction.is_some() && row.waiting.is_none())
        .filter_map(|row| units.guid().find(row.creature_guid))
        .filter(|guardian| {
            covers(guardian.instance_id)
                && units.guid().find(guardian.owner_guid).is_none_or(|owner| {
                    owner.map_id != guardian.map_id
                        || owner.instance_id != guardian.instance_id
                        || crate::world::distance_sq(ctx, &owner, guardian) > 120.0 * 120.0
                })
        })
        .map(|guardian| guardian.guid)
        .collect();
    for guid in lost {
        despawn_temporary_summon(ctx, guid);
    }
}

fn temporary_timer(ctx: &ReducerContext, guid: u64) -> Option<CreatureAiSummonExpiry> {
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(guid)
        .filter(|row| {
            row.guardian_faction.is_none() && row.totem_slot.is_none() && row.waiting.is_none()
        })
}

pub(super) fn waiting_summon(ctx: &ReducerContext, guid: u64) -> Option<crate::CreatureSpawn> {
    ctx.db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(guid)?
        .waiting
}

fn wait_for_respawn(
    ctx: &ReducerContext,
    mut expiry: CreatureAiSummonExpiry,
    unit: &crate::WorldEntity,
    due: spacetimedb::Timestamp,
) {
    let home = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .and_then(|origin| origin.home);
    let (x, y, z) = home.map_or_else(
        || crate::world::position(ctx, unit).point(),
        |p| (p.x, p.y, p.z),
    );
    let mut spawn = crate::CreatureSpawn::temporary(
        ctx,
        unit.guid,
        unit.entry,
        unit.map_id,
        unit.instance_id,
        [x, y, z, expiry.home_orientation],
    );
    spawn.respawn_at = due;
    expiry.waiting_entry = unit.entry;
    expiry.waiting = Some(spawn);
    expiry.paused = false;
    // The same summon still occupies its guid and counts towards UNIQUE_TEMP.
    rearm(ctx, expiry, 1);
    crate::creatures::despawn_creature_entity(ctx, unit.guid);
}

fn resume_summon(
    ctx: &ReducerContext,
    mut expiry: CreatureAiSummonExpiry,
    spawn: crate::CreatureSpawn,
) {
    let now = crate::time::now_ms(ctx);
    let ticking = matches!(
        expiry.despawn,
        SummonDespawn::Timed | SummonDespawn::TimedOutOfCombat
    );
    if ticking {
        expiry.remaining_ms = expiry.remaining_ms.saturating_sub(
            now.saturating_sub(expiry.last_checked_ms)
                .min(u64::from(u32::MAX)) as u32,
        );
        if expiry.remaining_ms == 0 {
            drop_summon_expiry(ctx, spawn.guid);
            return;
        }
    }
    expiry.last_checked_ms = now;
    let wait = spawn.respawn_at.to_micros_since_unix_epoch()
        - crate::time::now(ctx).to_micros_since_unix_epoch();
    if wait > 0 {
        let delay = ((wait + 999) / 1000).min(i64::from(u32::MAX)) as u32;
        let delay = if ticking {
            delay.min(expiry.remaining_ms)
        } else {
            delay
        };
        expiry.waiting = Some(spawn);
        rearm(ctx, expiry, delay);
        return;
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(spawn.entry) else {
        drop_summon_expiry(ctx, spawn.guid);
        return;
    };
    expiry.waiting_entry = 0;
    let delay = next_check_ms(expiry.remaining_ms);
    rearm(ctx, expiry, delay);
    let unit = crate::creatures::build_creature_entity(
        ctx,
        &spawn,
        &template,
        ctx.random(),
        spawn.instance_id,
    );
    crate::creatures::insert_creature_entity(ctx, unit);
}

/// Pause exactly at Aura application and resume at removal, including charms shorter than a check.
pub(crate) fn charm_changed(ctx: &ReducerContext, guid: u64, paused: bool) {
    let Some(mut timer) = temporary_timer(ctx, guid) else {
        return;
    };
    if timer.paused == paused {
        return;
    }
    let now = crate::time::now_ms(ctx);
    if paused
        && !matches!(
            timer.despawn,
            SummonDespawn::CorpseTimed
                | SummonDespawn::Manual
                | SummonDespawn::WithCorpse
                | SummonDespawn::AtDeath
        )
    {
        timer.remaining_ms = timer.remaining_ms.saturating_sub(
            now.saturating_sub(timer.last_checked_ms)
                .min(u64::from(u32::MAX)) as u32,
        );
    }
    timer.last_checked_ms = now;
    timer.paused = paused;
    let delay = if paused { u32::MAX } else { 1 };
    rearm(ctx, timer, delay);
}

pub(super) fn combat_changed(ctx: &ReducerContext, guid: u64) {
    let Some(mut timer) = temporary_timer(ctx, guid) else {
        return;
    };
    if timer.paused {
        return;
    }
    if matches!(
        timer.despawn,
        SummonDespawn::TimedOutOfCombat | SummonDespawn::TimedOrDead | SummonDespawn::TimedOrCorpse
    ) {
        timer.remaining_ms = timer.lifetime_ms;
        timer.last_checked_ms = crate::time::now_ms(ctx);
    }
    rearm(ctx, timer, 1);
}

pub(crate) fn begin_corpse(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    let mut timer = temporary_timer(ctx, guid)?;
    let secs = timer.despawn.respawn_secs(timer.lifetime_ms);
    if timer.despawn == SummonDespawn::TimedCombatOrDead {
        timer.remaining_ms = timer.lifetime_ms;
    }
    if matches!(
        timer.despawn,
        SummonDespawn::TimedCombatOrDead | SummonDespawn::CorpseTimed
    ) {
        timer.last_checked_ms = crate::time::now_ms(ctx);
    }
    rearm(ctx, timer, 1);
    Some(secs)
}

pub(crate) fn corpse_changed(ctx: &ReducerContext, guid: u64) {
    if let Some(timer) = temporary_timer(ctx, guid) {
        rearm(ctx, timer, 1);
    }
}

#[reducer]
pub fn expire_eventai_summon(ctx: &ReducerContext, expiry: CreatureAiSummonExpiry) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    apply_summon_expiry(ctx, expiry);
}

fn apply_summon_expiry(ctx: &ReducerContext, expiry: CreatureAiSummonExpiry) {
    let expiries = ctx.db.game_creature_ai_summon_expiry();
    let Some(current) = expiries.scheduled_id().find(expiry.scheduled_id) else {
        return;
    };
    if current.creature_guid != expiry.creature_guid || current.life_seq != expiry.life_seq {
        return;
    }
    let mut expiry = current;
    // Remove only this check before rearming; an obsolete callback must not remove its successor.
    expiries.scheduled_id().delete(expiry.scheduled_id);
    if let Some(spawn) = expiry.waiting.take() {
        resume_summon(ctx, expiry, spawn);
        return;
    }
    let Some(creature) = ctx.db.game_world_entity().guid().find(expiry.creature_guid) else {
        crate::creatures::reset_creature_lifecycle(ctx, expiry.creature_guid);
        return;
    };
    let totem = expiry.totem_slot.is_some();
    if totem
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(creature.owner_guid)
            .is_none_or(|owner| !crate::creatures::totem::owner_in_view(ctx, &creature, &owner))
    {
        crate::native::object::totem_despawn_anim(ctx, expiry.creature_guid);
        despawn_temporary_summon(ctx, expiry.creature_guid);
        return;
    }

    let now_ms = crate::time::now_ms(ctx);
    let elapsed_ms = now_ms
        .saturating_sub(expiry.last_checked_ms)
        .min(u64::from(u32::MAX)) as u32;
    let engaged = !totem
        && expiry.guardian_faction.is_none()
        && crate::combat::is_engaged(ctx, expiry.creature_guid);
    // A live target dummy uses TimedDeath even in combat. Guardian death
    // replaces this timer with the independent pet corpse clock below.
    let corpse_ms = if creature.dead && expiry.guardian_faction.is_none() {
        crate::creatures::corpse_remaining_ms(ctx, creature.guid)
    } else {
        0
    };
    let fate = if expiry.guardian_faction.is_none()
        || (!creature.dead && expiry.despawn == SummonDespawn::TimedDeath)
    {
        expiry.despawn.after(SummonCheck {
            dead: creature.dead,
            engaged,
            paused: expiry.paused,
            corpse_ms,
            lifetime_ms: expiry.lifetime_ms,
            remaining_ms: expiry.remaining_ms,
            elapsed_ms,
        })
    } else if !creature.dead && expiry.lifetime_ms == 0 {
        Some((expiry.despawn, 0))
    } else {
        summon_lifetime_after(false, expiry.lifetime_ms, expiry.remaining_ms, elapsed_ms)
            .map(|remaining_ms| (expiry.despawn, remaining_ms))
    };
    let Some((despawn, remaining_ms)) = fate else {
        if totem {
            crate::spell::scheduler::finish_totem_pulses(ctx, creature.guid);
            crate::native::object::totem_despawn_anim(ctx, expiry.creature_guid);
        }
        despawn_temporary_summon(ctx, expiry.creature_guid);
        return;
    };
    expiry.despawn = despawn;
    expiry.remaining_ms = remaining_ms;
    expiry.last_checked_ms = now_ms;
    let guid = creature.guid;
    if creature.dead && expiry.guardian_faction.is_none() && !totem && corpse_ms == 0 {
        if despawn.survives_removal() {
            let due = ctx
                .db
                .game_creature_corpse_timer()
                .creature_guid()
                .find(guid)
                .map_or(crate::time::now(ctx), |row| row.summon_respawn_at());
            wait_for_respawn(ctx, expiry, &creature, due);
        } else {
            despawn_temporary_summon(ctx, guid);
        }
        return;
    }
    // Death, looting, combat and charm transitions rearm the next deadline.
    // Only totems poll here; the creature pass looks for guardians that lost their owner.
    let mut delay_ms = if totem {
        remaining_ms.clamp(1, TOTEM_CHECK_MS)
    } else if expiry.guardian_faction.is_some() {
        guardian_delay_ms(remaining_ms)
    } else if expiry.paused
        || remaining_ms == 0
        || (!creature.dead
            && matches!(
                despawn,
                SummonDespawn::Manual
                    | SummonDespawn::AtDeath
                    | SummonDespawn::CorpseTimed
                    | SummonDespawn::WithCorpse
            ))
        || (engaged
            && matches!(
                despawn,
                SummonDespawn::TimedOrDead
                    | SummonDespawn::TimedOrCorpse
                    | SummonDespawn::TimedOutOfCombat
            ))
    {
        u32::MAX
    } else {
        remaining_ms
    };
    if creature.dead && expiry.guardian_faction.is_none() {
        delay_ms = delay_ms.min(corpse_ms.max(1));
    }
    let kill = !expiry.paused
        && despawn == SummonDespawn::TimedDeath
        && remaining_ms == 0
        && !engaged
        && !creature.dead;
    rearm(ctx, expiry, delay_ms);
    if totem {
        crate::creatures::totem::update_summoned(ctx, guid);
    }
    // After the next check is stored: a death command can despawn the summon and drop it.
    if kill {
        crate::combat::force_creature_death(ctx, guid);
    }
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn verify_summon_expiry_boundaries_for_debug(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    entry: u32,
) -> Result<(), String> {
    let at = crate::world::position(ctx, caster);
    let location = |lifetime_ms| SummonLocation {
        x: at.x + 2.0,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms,
        despawn: SummonDespawn::TimedOrCorpse,
    };

    let replaced_guid = place_temporary_summon(ctx, caster, entry, location(60_000))?;
    let stale = ctx
        .db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(replaced_guid)
        .ok_or_else(|| "fixture summon has no expiry callback".to_string())?;
    despawn_temporary_summon(ctx, replaced_guid);

    let replacement_sequence = claim_summon_sequence(ctx, 60_000);
    let replacement_location = location(60_000);
    let summoner = super::engine::unit_of(ctx, caster);
    if !place_summon(
        ctx,
        replacement_sequence,
        replaced_guid,
        entry,
        &replacement_location,
        &summoner,
        false,
    ) {
        return Err("replacement summon was removed during placement".to_string());
    }
    let replacement = ctx
        .db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(replaced_guid)
        .ok_or_else(|| "replacement summon has no expiry callback".to_string())?;
    if replacement.life_seq == stale.life_seq {
        return Err("replacement summon reused the obsolete life number".to_string());
    }

    apply_summon_expiry(ctx, stale);
    let retained = ctx
        .db
        .game_creature_ai_summon_expiry()
        .creature_guid()
        .find(replaced_guid)
        .ok_or_else(|| "obsolete callback removed the replacement expiry".to_string())?;
    if retained.scheduled_id != replacement.scheduled_id
        || retained.life_seq != replacement.life_seq
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(replaced_guid)
            .is_none()
    {
        return Err("obsolete callback changed the replacement summon".to_string());
    }

    place_temporary_summon(ctx, caster, entry, location(5_000))?;
    Ok(())
}

fn despawn_temporary_summon(ctx: &ReducerContext, creature_guid: u64) {
    crate::creatures::despawn_creature_entity(ctx, creature_guid);
}

pub(crate) fn melee_enabled(ctx: &ReducerContext, creature_guid: u64) -> bool {
    crate::pass::unit(ctx, creature_guid).is_some_and(|unit| melee_enabled_for(ctx, &unit))
}

pub(crate) fn melee_enabled_for(ctx: &ReducerContext, unit: &crate::WorldEntity) -> bool {
    // CreatureAI.cpp:40,250–268,320. NO_MELEE initializes the switch,
    // whereas a passive encounter role can block attacks throughout a phase.
    let state = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(unit.guid);
    if state.as_ref().is_some_and(|s| !s.melee_enabled) {
        return false;
    }
    state.and_then(|s| s.melee_explicit).unwrap_or_else(|| {
        if crate::creatures::pet_power::is_character_pet(unit)
            || crate::spell::charm::runs_pet_ai(ctx, unit)
        {
            // PetAI.cpp:48 sets the switch independently of the template.
            unit.entry != 416
        } else {
            !unit.has_trait(lyracore_shared::constants::creature_traits::NO_MELEE)
        }
    })
}

pub(in crate::creatures) fn set_auto_attack(
    ctx: &ReducerContext,
    creature_guid: u64,
    enabled: bool,
) -> bool {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
    else {
        return false;
    };
    let table = ctx.db.game_creature_ai_state();
    let existing = table.creature_guid().find(creature_guid);
    let update = existing.is_some();
    let mut state = existing.unwrap_or_else(|| default_state(ctx, creature_guid));
    if !state.melee_enabled {
        return true;
    }
    let was_enabled = crate::creatures::spell_list::melee_enabled(ctx, &unit);
    if enabled {
        crate::creatures::spell_list::release_melee(ctx, creature_guid);
    }
    state.melee_explicit = Some(enabled);
    if update {
        table.creature_guid().update(state);
    } else {
        table.insert(state);
    }
    if enabled != was_enabled {
        crate::native::combat::melee_toggled(ctx, creature_guid, enabled);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breens_waves_and_herods_myrmidons_have_no_kill_reward() {
        assert_eq!(no_xp_summoner(2595), Some(2610));
        assert_eq!(no_xp_summoner(2596), Some(2610));
        assert_eq!(no_xp_summoner(4295), Some(3975));
        assert_eq!(no_xp_summoner(6575), None);
    }

    #[test]
    fn contact_summons_offset_the_point_and_inherit_facing_only_for_zero_xyz() {
        let at = crate::world::Position {
            x: 4.0,
            y: 5.0,
            z: 6.0,
            orientation: 1.0,
        };
        let mut location = SummonLocation {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.25,
            lifetime_ms: 60000,
            despawn: SummonDespawn::Timed,
        };
        let contact = summon_contact(&mut location, at, 0.75).unwrap();
        assert_eq!((contact.angle, contact.radius), (1.25, 0.75));
        assert_eq!(
            (location.x, location.y, location.z, location.orientation),
            (4.0, 5.0, 6.0, 1.0)
        );
        location.x = 0.0;
        location.y = 0.0;
        location.orientation = 2.0;
        assert!(summon_contact(&mut location, at, 1.0).is_none());
        assert_eq!(
            (location.x, location.y, location.z, location.orientation),
            (0.0, 0.0, 6.0, 2.0)
        );
    }

    #[test]
    fn a_passive_template_starts_each_life_passive_and_others_aggressive() {
        use lyracore_shared::constants::creature_traits::{NO_PROXIMITY, PASSIVE};
        assert_eq!(react_state_of_traits(PASSIVE), 0);
        assert_eq!(react_state_of_traits(PASSIVE | NO_PROXIMITY), 0);
        assert_eq!(react_state_of_traits(NO_PROXIMITY), 2);
        assert_eq!(react_state_of_traits(0), 2);
    }

    #[test]
    fn totem_slots_run_clockwise_from_the_casters_front_left() {
        use std::f32::consts::FRAC_PI_2;
        assert_eq!(totem_angle(FRAC_PI_2, NO_TOTEM_SLOT), FRAC_PI_2);
        for (slot, x, y) in [
            (0, -1.0, 1.0),
            (1, 1.0, 1.0),
            (2, 1.0, -1.0),
            (3, -1.0, -1.0),
        ] {
            let angle = totem_angle(FRAC_PI_2, slot);
            assert!(angle.cos() * x > 0.7 && angle.sin() * y > 0.7);
        }
    }

    #[test]
    fn summon_guids_reuse_the_eventai_band_without_corrupting_entry_bits() {
        let guid = summon_guid(123, 7).unwrap();
        assert_eq!(guid & 0xFF_FFFF, SUMMON_LOW_BAND | 7);
        assert_eq!((guid >> 24) & 0xFF_FFFF, 123);
        assert_eq!(
            summon_guid(123, SUMMON_SEQUENCE_MASK + 1).unwrap() & 0xFF_FFFF,
            SUMMON_LOW_BAND | 1
        );
        assert!(summon_guid(123, 0).is_none());
    }

    const LIFETIME_MS: u32 = 300_000;
    const CORPSE_MS: u32 = 60_000;

    fn check(dead: bool, engaged: bool, remaining_ms: u32) -> SummonCheck {
        SummonCheck {
            dead,
            engaged,
            paused: false,
            corpse_ms: CORPSE_MS,
            lifetime_ms: LIFETIME_MS,
            remaining_ms,
            elapsed_ms: 500,
        }
    }

    #[test]
    fn corpse_decay_and_the_summon_clock_are_independent() {
        use SummonDespawn::*;
        let dead = check(true, false, 4_000);
        for rule in [WithCorpse, TimedOrDead] {
            assert_eq!(rule.after(dead), Some((rule, CORPSE_MS)));
        }
        for rule in [Manual, TimedDeath] {
            assert_eq!(rule.after(dead), Some((rule, 4000)));
        }
        for rule in [CorpseTimed, TimedCombatOrDead, Timed, TimedOutOfCombat] {
            assert_eq!(rule.after(dead), Some((rule, 3500)));
            assert_eq!(rule.after(check(true, false, 500)), None);
        }
        assert!(Manual.survives_removal());
        assert!(CorpseTimed.survives_removal());
        assert!(!WithCorpse.survives_removal());
        assert_eq!(Manual.respawn_secs(32001), 32);
        assert_eq!(Manual.respawn_secs(0), 25);
        assert_eq!(CorpseTimed.respawn_secs(32001), 25);
    }

    #[test]
    fn charm_freezes_both_time_and_combat_resets() {
        use SummonDespawn::*;
        for rule in [
            Timed,
            TimedDeath,
            TimedOrDead,
            TimedOrCorpse,
            TimedCombatOrDead,
        ] {
            let held = SummonCheck {
                paused: true,
                ..check(false, true, 250)
            };
            assert_eq!(rule.after(held), Some((rule, 250)));
        }
    }

    #[test]
    fn a_summon_that_ends_at_death_leaves_no_corpse() {
        use SummonDespawn::{TimedCombatOrCorpse, TimedOrCorpse};
        for rule in [TimedOrCorpse, TimedCombatOrCorpse] {
            assert_eq!(
                rule.after(check(true, false, LIFETIME_MS)),
                None,
                "{rule:?}"
            );
        }
    }

    #[test]
    fn a_corpse_timer_carries_unused_time_across_lives() {
        use SummonDespawn::CorpseTimed;
        assert_eq!(
            CorpseTimed.after(check(false, false, 3000)),
            Some((CorpseTimed, 3000))
        );
        assert_eq!(
            CorpseTimed.after(check(true, false, 3000)),
            Some((CorpseTimed, 2500))
        );
        assert_eq!(
            CorpseTimed.after(check(false, false, 2500)),
            Some((CorpseTimed, 2500))
        );
    }

    #[test]
    fn a_target_dummy_survives_the_exact_fifteen_second_boundary() {
        use SummonDespawn::TimedDeath;
        let dummy = SummonCheck {
            elapsed_ms: 15_000,
            ..check(false, false, crate::creatures::target_dummy::DEATH_MS)
        };
        assert_eq!(TimedDeath.after(dummy), Some((TimedDeath, 1)));
        assert_eq!(
            TimedDeath.after(SummonCheck {
                elapsed_ms: 15_001,
                ..dummy
            }),
            Some((TimedDeath, 0))
        );
    }

    #[test]
    fn a_summon_that_dies_at_its_time_counts_it_in_and_out_of_combat() {
        use SummonDespawn::TimedDeath;
        for engaged in [false, true] {
            assert_eq!(
                TimedDeath.after(check(false, engaged, 4_000)),
                Some((TimedDeath, 3_500))
            );
            assert_eq!(
                TimedDeath.after(check(false, engaged, 500)),
                Some((TimedDeath, 0))
            );
        }
        assert_eq!(
            TimedDeath.after(check(true, false, 0)),
            Some((TimedDeath, 0))
        );
    }

    #[test]
    fn combat_holds_a_summon_as_its_rule_says() {
        use SummonDespawn::{
            TimedCombatOrCorpse, TimedCombatOrDead, TimedOrCorpse, TimedOrDead, TimedOutOfCombat,
        };
        for rule in [TimedOrCorpse, TimedOrDead, TimedOutOfCombat] {
            // Combat starts the time again; out of combat it runs down.
            assert_eq!(
                rule.after(check(false, true, 4_000)),
                Some((rule, LIFETIME_MS)),
                "{rule:?}"
            );
            assert_eq!(
                rule.after(check(false, false, 4_000)),
                Some((rule, 3_500)),
                "{rule:?}"
            );
            assert_eq!(rule.after(check(false, false, 500)), None, "{rule:?}");
        }
        for rule in [TimedCombatOrDead, TimedCombatOrCorpse] {
            // The time runs down in combat too, and the summon goes once combat ends.
            assert_eq!(
                rule.after(check(false, true, 4_000)),
                Some((rule, 3_500)),
                "{rule:?}"
            );
            assert_eq!(
                rule.after(check(false, true, 500)),
                Some((rule, 0)),
                "{rule:?}"
            );
            assert_eq!(rule.after(check(false, false, 0)), None, "{rule:?}");
        }
    }
}
