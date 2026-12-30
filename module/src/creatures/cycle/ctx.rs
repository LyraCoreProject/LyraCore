pub(super) mod instance_target;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use lyracore_shared::constants;
use lyracore_shared::creature_spell_list::{cast_flag, SlotTarget};
use lyracore_shared::spell::taxonomy::E_SUMMON_GUARDIANS;
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use super::spell_list::SlotRefusal;
use super::{
    run_cycle, AggroTarget, CastSink, CastWhen, Caster, Combatant, CreatureWorld, CycleOutcome,
    EngageSink, Engagement, FearSink, Fighter, Gait, Home, IdleCreature, IdleSink, Leg,
    LegInFlight, ListCaster, ListSlot, ListTimers, ListUnit, MotionSink, Panicked, PatrolProgress,
    PatrolStep, Pet, PetAutocastSink, PetOrder, PetOwner, PetReact, PetSink, Point, Pull, Pursuit,
    PursuitSink, Recovering, RegenSink, RoutSink, Router, Sensor, SpellListSink, SpellOption,
    Stance, Stop, ThreatSink, TickContext, Waypoint,
};
use crate::combat::reach::{combat_reach, in_melee_reach, leg_movement_flags, MeleeBody};
use crate::creatures::cast_condition;
use crate::creatures::distraction::{self, game_creature_distraction};
use crate::creatures::eventai::edges::game_creature_ai_returning_home;
use crate::creatures::eventai::movement::{
    game_creature_ai_movement_intent, game_creature_script_follow, AuthoredIdleMovement,
    AuthoredWalkingMode,
};
use crate::creatures::eventai::{self, EventAiRequest};
use crate::creatures::herd::{self, Awake, Pass};
use crate::creatures::leg;
use crate::creatures::pet::{self, is_pet};
use crate::creatures::pet_spell::{self, AutocastState, Autocasts};
use crate::creatures::spell_list::{self, game_creature_spell_list_state, CreatureSpellListState};
use crate::creatures::tick::critter::game_critter_escape;
use crate::creatures::tick::{self, CreatureSpline, TickSweep};
use crate::creatures::TickScope;
use crate::threat::ThreatEntry;
use crate::world::{MoveClock, Position};
use crate::{
    game_aura, game_creature_ai_state, game_creature_cast, game_creature_spell,
    game_creature_spline, game_creature_template, game_creature_waypoint, game_melee_attack,
    game_spell, game_spell_effect, game_threat, game_world_entity, CreatureSpellListSlot,
    MeleeAttack, WorldEntity,
};

// Path-search nodes for one chase or follow search and for all of one tick's chase searches.
const CHASE_SEARCH_EXPANSIONS: u32 = 4_096;
const CHASE_TICK_EXPANSIONS: u32 = 32_768;

fn movement_age_ms(now: u64, received: u64) -> u32 {
    if received == 0 {
        return 0;
    }
    (now.saturating_sub(received) / 1000).min(u64::from(u32::MAX)) as u32
}

fn lead_seconds(age_ms: u32, delay_ms: u32, limit_ms: u32) -> f32 {
    age_ms.saturating_add(delay_ms).min(limit_ms) as f32 / 1000.0
}

#[test]
fn movement_age_uses_receipt_time_and_only_charge_caps_the_delay() {
    let age = movement_age_ms(3_100_000, 1_100_000);
    assert_eq!(lead_seconds(age, 500, u32::MAX), 2.5);
    assert_eq!(lead_seconds(age, 200, 1500), 1.5);
    assert_eq!(lead_seconds(movement_age_ms(50, 50), 500, u32::MAX), 0.5);
    assert_eq!(movement_age_ms(10_000_000, 0), 0);
}

pub(crate) fn charge_projection(
    ctx: &ReducerContext,
    victim: &WorldEntity,
    at: (f32, f32, f32),
    delay_ms: u32,
) -> (f32, f32, f32) {
    use lyracore_shared::movement_flags as mv;
    if !victim.is_player()
        || victim.movement_flags & mv::MASK_MOVING == 0
        || victim.movement_flags & mv::ON_TRANSPORT != 0
    {
        return at;
    }
    let age = movement_age_ms(
        crate::time::now_micros(ctx),
        victim.movement_received_micros,
    );
    let (x, y, z) = at;
    let (lead, _) = CtxWorld::between_ticks(ctx).project_movement(
        victim,
        Point { x, y, z },
        Position::stored(victim).orientation,
        lead_seconds(age, delay_ms, 1500),
    );
    (lead.x, lead.y, lead.z)
}

pub(crate) fn run(ctx: &ReducerContext, tick: TickContext, profile: bool) -> CycleOutcome {
    if !crate::world::backfill_simulation(ctx) {
        return CycleOutcome {
            awake: 0,
            rows_visited: Vec::new(),
        };
    }
    distraction::finish_assistance(ctx, &tick.scope);
    let regen_window = crate::combat::RegenWindow::new(
        tick.now_micros / 1_000,
        (f64::from(tick.sense_secs) * 1_000.0).round() as u64,
    );
    let mut world = CtxWorld {
        ctx,
        regen_window,
        defer_initial_turn: false,
        profile,
        chase_stats: RefCell::default(),
        search_nodes: Default::default(),
        chase_expansions: std::cell::Cell::new(CHASE_TICK_EXPANSIONS / tick.scope.slice().count),
        combat_rows: CombatRows::default(),
        legs: RefCell::new(None),
        caster_ranges: RefCell::default(),
    };
    let outcome = crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| run_cycle(&mut world, tick))
    });
    if profile {
        spacetimedb::log::info!(
            "tick_creatures chase (attacker entry, victim entry): {:?}",
            world.chase_stats.into_inner()
        );
    }
    outcome
}

#[derive(Clone, Copy)]
struct PursuitTarget {
    at: Position,
    predicted: Option<Point>,
    spline_until_ms: u32,
    movement_flags: u32,
    combat_reach: f32,
}

struct CtxWorld<'a> {
    ctx: &'a ReducerContext,
    regen_window: crate::combat::RegenWindow,
    profile: bool,
    chase_stats: RefCell<std::collections::BTreeMap<(u32, u32), super::profile::Chase>>,
    search_nodes: std::cell::Cell<u32>,
    defer_initial_turn: bool,
    chase_expansions: std::cell::Cell<u32>,
    combat_rows: CombatRows,
    legs: RefCell<Option<LegsInScope>>,
    // Only imported spell ranges are shared, for the lifetime of this pass.
    // The live creature's EventAI override and entry are checked each time.
    caster_ranges: RefCell<FxHashMap<u32, f32>>,
}

/// What the advance pass found.
struct LegsInScope {
    finished_distancing: HashSet<u64>,
    /// The rows of the movers the pass advances, read once by its scan.
    movers: FxHashMap<u64, Rc<WorldEntity>>,
}

/// This firing's melee and threat rows; each `&mut self` method that may write them calls `forget`.
#[derive(Default)]
struct CombatRows {
    melee: RefCell<Option<Rc<[MeleeAttack]>>>,
    threat: RefCell<Option<Rc<[ThreatEntry]>>>,
}

impl CombatRows {
    fn melee(&self, ctx: &ReducerContext) -> Rc<[MeleeAttack]> {
        self.melee
            .borrow_mut()
            .get_or_insert_with(|| ctx.db.game_melee_attack().iter().collect())
            .clone()
    }

    fn threat(&self, ctx: &ReducerContext) -> Rc<[ThreatEntry]> {
        self.threat
            .borrow_mut()
            .get_or_insert_with(|| ctx.db.game_threat().iter().collect())
            .clone()
    }

    fn forget(&self) {
        self.melee.take();
        self.threat.take();
    }
}

fn aggro_target(ctx: &ReducerContext, entity: &WorldEntity, at: Position) -> AggroTarget {
    let (detected_range_mod, stealth) =
        crate::modifiers::concealment(crate::modifiers::aura_amounts(ctx, entity.guid));
    AggroTarget {
        is_player: entity.is_player(),
        guid: entity.guid,
        at: Point {
            x: at.x,
            y: at.y,
            z: at.z,
        },
        level: entity.level,
        faction_template: entity.faction_template,
        map_id: entity.map_id,
        instance_id: entity.instance_id,
        dead: entity.dead,
        unit_flags: entity.unit_flags,
        godmode: entity.godmode,
        taxi_flying: entity.is_flying(),
        contested: entity.player_flags & constants::player_flags::CONTESTED_PVP != 0,
        stealth,
        detected_range_mod,
        bounding_radius: crate::combat::reach::bounding_radius(ctx, entity),
        moving: entity.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0,
    }
}

pub(in crate::creatures) fn temporary_arrived(ctx: &ReducerContext, summoner: u64, guid: u64) {
    let Some(unit) = crate::pass::unit(ctx, guid) else {
        return;
    };
    if unit.owner_guid != 0
        || unit.has_trait(constants::creature_traits::INVISIBLE)
        || eventai::movement::returning_home(ctx, guid)
    {
        return;
    }
    let mut world = CtxWorld::between_ticks(ctx);
    let target = aggro_target(ctx, &unit, world.position_of(&unit));
    // Creature::OnEnterCombat calls AttackedBy even before JustSummoned.
    // Passive AI and creatures with a victim reject the second AttackStart.
    if super::notice_summon(&mut world, summoner, target)
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| !unit.dead)
        && !crate::spell::is_fleeing_or_confused(ctx, guid)
    {
        crate::combat::arm_creature_engagement(ctx, guid, summoner, false);
    }
}

pub(crate) fn character_arrived(ctx: &ReducerContext, guid: u64) {
    let Some(character) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    notice_character(
        ctx,
        &character,
        crate::world::position(ctx, &character),
        None,
    );
}

pub(crate) fn stealth_relocated(ctx: &ReducerContext, mover: &WorldEntity, old_flags: u32) {
    if crate::modifiers::concealment(crate::modifiers::aura_amounts(ctx, mover.guid))
        .1
        .is_none()
    {
        return;
    }
    if let Some(character) = ctx.db.game_world_entity().guid().find(mover.guid) {
        // Small moves need not have crossed the position persistence threshold.
        notice_character(
            ctx,
            &character,
            crate::world::position(ctx, mover),
            Some(old_flags),
        );
    }
}

fn notice_character(
    ctx: &ReducerContext,
    character: &WorldEntity,
    at: Position,
    previous: Option<u32>,
) {
    if !character.detectable_at(crate::time::now_ms(ctx))
        || crate::native::cinematic_active(ctx, character.guid)
    {
        return;
    }
    let guid = character.guid;
    let target = aggro_target(ctx, character, at).relocated(previous.unwrap_or_default());
    if !super::is_aggro_candidate(target.dead, target.godmode, target.taxi_flying) {
        return;
    }
    let radius = if previous.is_some() {
        30.
    } else {
        lyracore_shared::spatial::DEFAULT_VISIBILITY_RADIUS
    };
    let active = crate::helpers::entities_near(
        ctx,
        character.map_id,
        character.instance_id,
        at.x,
        at.y,
        radius,
    )
    .into_iter()
    .filter(|entity| !entity.is_player())
    .filter(|entity| crate::world::position(ctx, entity).dist_sq(&at) <= radius * radius)
    .map(|entity| entity.guid)
    .collect();
    let mut world = CtxWorld::between_ticks(ctx);
    crate::vmap::with_query_cache(|| {
        super::aggro_with_targets(&mut world, &active, &[target]);
    });
    for attack in ctx.db.game_melee_attack().by_target().filter(&guid) {
        world.enter_combat(attack.attacker_guid);
        world.enter_combat(guid);
    }
}

// ChaseMovementGenerator::Initialize sets run mode during AttackStart.
// Path selection follows the hit in the same pass.
pub(crate) fn initialize_chase(
    ctx: &ReducerContext,
    creature: &mut WorldEntity,
    target: u64,
) -> (bool, bool) {
    let world = CtxWorld::between_ticks(ctx);
    let Some((actor, _, leg)) = world.pursuit_pair(
        &TickScope::Only(creature.instance_id),
        creature.guid,
        target,
    ) else {
        return (false, false);
    };
    let chase = world.chase_motion(&actor, leg.as_deref(), crate::time::now_micros(ctx), None);
    if !super::chase_allowed(&world, actor.guid, &chase)
        || super::must_stand(&world, actor.guid, &chase)
    {
        return (false, false);
    }
    // MotionMaster::MoveChase interrupts the previous generator before
    // ChaseMovementGenerator::Initialize switches gait.
    let stopped = chase.leg.is_some();
    if stopped {
        leg::stop(ctx, creature);
        creature.leg_ends_ms = 0;
    }
    (
        crate::spell::charm::set_walk(&mut creature.movement_flags, false),
        stopped,
    )
}

/// Picks a creature's victim now, as the threat pass of the next Sense tick would. vmangos
/// `Unit::TauntApply` starts the attack on the taunter at once, and after `Unit::TauntFadeOut` the
/// creature's next update picks its victim again.
pub(crate) fn reselect_victim(ctx: &ReducerContext, guid: u64) {
    let Some(creature) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let mut world = CtxWorld::between_ticks(ctx);
    if let Some(fighter) = world.fighter(guid, &TickScope::Only(creature.instance_id)) {
        super::retarget_one(&mut world, &fighter);
    }
}

/// A scripted AttackStart switches the current victim without restarting the swing timer.
pub(crate) fn direct_attack(ctx: &ReducerContext, guid: u64, victim: u64) {
    let attack = ctx.db.game_melee_attack().attacker_guid().find(guid);
    if attack.is_none() && crate::spell::is_action_blocked(ctx, guid) {
        return;
    }
    switch_victim(ctx, guid, victim, attack);
}

fn switch_victim(ctx: &ReducerContext, creature: u64, victim: u64, attack: Option<MeleeAttack>) {
    let Some(mut row) = attack else {
        crate::combat::resume_creature_engagement(ctx, creature, victim);
        return;
    };
    row.target_guid = victim;
    crate::MeleeAttack::update(ctx, row);
    let entities = ctx.db.game_world_entity();
    if let Some(mut c) = entities.guid().find(creature) {
        if c.target_guid != victim {
            c.target_guid = victim;
            c.update(ctx);
        }
    }
}

/// The victim's teardown already removed the attack row. Keep the old victim for
/// PetAI::KilledUnit so selection can consider attackers that have not swung yet.
pub(crate) fn pet_lost_victim(ctx: &ReducerContext, guid: u64, victim: u64) {
    finish_pet_attack(ctx, guid, victim, false);
}

pub(crate) fn pet_killed_unit(ctx: &ReducerContext, guid: u64, victim: u64) {
    finish_pet_attack(ctx, guid, victim, true);
}

fn finish_pet_attack(ctx: &ReducerContext, guid: u64, victim: u64, killed: bool) {
    use lyracore_shared::guid;
    if guid::high(guid) != guid::PET {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.dead || !crate::creatures::pet_power::is_character_pet(&unit) {
        return;
    }
    let has_victim = || {
        ctx.db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_some()
    };
    if has_victim() {
        return;
    }
    crate::combat::engage::clear_target(ctx, guid);
    if crate::spell::break_channel(ctx, guid) {
        // An interruption hook can take another victim or dismiss the pet.
        if has_victim()
            || crate::pass::unit(ctx, guid).is_none_or(|fresh| {
                fresh.dead
                    || fresh.owner_guid != unit.owner_guid
                    || !crate::helpers::in_same_partition(&fresh, unit.map_id, unit.instance_id)
            })
        {
            return;
        }
    }
    if killed {
        // PetAI.cpp:395–412 stops the flashing attack button separately
        // after interrupting casts, before choosing the next victim.
        crate::native::combat::attack_stopped(ctx, guid, victim);
    }
    if pet::current_orders(ctx, unit.owner_guid).command_target == victim {
        pet::cancel_attack_order(ctx, unit.owner_guid);
    }
    let mut world = CtxWorld::between_ticks(ctx);
    let Some(mut pet) = world
        .pets(&TickScope::Only(unit.instance_id), &[guid])
        .pop()
    else {
        return;
    };
    let Some(owner) = pet.owner else { return };
    if pet.suppressed || pet.dead {
        return;
    }
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(victim)
        .is_some_and(|unit| unit.dead)
    {
        pet.victim = Some(victim);
        if let Some(next) = super::pet_victim(&mut world, &pet, &owner) {
            world.take_victim(guid, next);
            return;
        }
    }
    start_follow(ctx, guid, unit.instance_id);
}

pub(crate) fn recheck_chases(ctx: &ReducerContext, now_ms: u32, mut chasers: Vec<(u64, u64)>) {
    let mut world = CtxWorld::between_ticks(ctx);
    world.chase_expansions.set(CHASE_TICK_EXPANSIONS / 5);
    chasers.sort_unstable();
    chasers.dedup();
    crate::nav::with_cell_cache(|| {
        for (instance, guid) in chasers {
            let Some(row) = ctx.db.game_melee_attack().attacker_guid().find(guid) else {
                continue;
            };
            if row.chase_sample.is_some_and(|s| !s.due(now_ms)) {
                continue;
            }
            let Some(mut c) = world.pursuit(
                &TickScope::Only(instance),
                guid,
                row.target_guid,
                Some(&row),
            ) else {
                continue;
            };
            // A later melee recheck follows an existing target before
            // resolving the ready swing, even between movement ticks.
            world.defer_initial_turn = row.chase_sample.is_none();
            c.chase_sample = row.chase_sample;
            c.chase_failed = row.chase_failed || row.unreachable_since_ms != 0;
            super::chase_one(&mut world, now_ms, c);
        }
    });
}

/// Unit::HandlePetCommand starts pursuit before the next movement tick.
pub(crate) fn start_pet_chase(ctx: &ReducerContext, pet: &WorldEntity, target: u64) {
    let mut world = CtxWorld::between_ticks(ctx);
    if let Some(chase) = world.pursuit(&TickScope::Only(pet.instance_id), pet.guid, target, None) {
        world.chase_expansions.set(CHASE_SEARCH_EXPANSIONS);
        super::chase_one(&mut world, crate::time::now_ms_u32(ctx), chase);
    }
}

/// Start Follow when the command arrives, without waiting for another sense tick.
pub(crate) fn start_follow(ctx: &ReducerContext, guid: u64, instance_id: u64) {
    update_follow(ctx, guid, instance_id, true);
}

pub(crate) fn refresh_follow(ctx: &ReducerContext, guid: u64, instance_id: u64) {
    update_follow(ctx, guid, instance_id, false);
}

fn update_follow(ctx: &ReducerContext, guid: u64, instance_id: u64, commanded: bool) {
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| follow_now(ctx, guid, instance_id, commanded))
    });
}

fn follow_now(ctx: &ReducerContext, guid: u64, instance_id: u64, commanded: bool) {
    let mut world = CtxWorld::between_ticks(ctx);
    let Some(pet) = world.pets(&TickScope::Only(instance_id), &[guid]).pop() else {
        return;
    };
    let Some(owner) = pet.owner else { return };
    if !commanded
        && (pet.command != PetOrder::Follow || pet.victim.is_some() || pet.attack_target != 0)
    {
        return;
    }
    if (pet.command_follow || pet.resume_follow) && super::at_owner(&pet, &owner) {
        world.reached_owner(owner.guid);
    }
    if pet.dead || pet.suppressed || pet.casting {
        return;
    }
    let mut walkable = None;
    // Avoid a new path search while the current leg still heads to this offset.
    if !commanded {
        if let Some(spline) = CreatureSpline::find(ctx, guid) {
            let spot = super::pet_follow_point(
                owner.follow_at.x,
                owner.follow_at.y,
                owner.orientation,
                owner.deck_radius.unwrap_or(owner.combined_radii),
            );
            let heads_to =
                |(x, y): (f32, f32)| (spline.dx - x).powi(2) + (spline.dy - y).powi(2) < 0.25;
            if spline.inform_point.is_some() || heads_to(spot) {
                return;
            }
            let beside = world.follow_spot(&owner, spot);
            if heads_to(beside) {
                return;
            }
            walkable = Some(beside);
        }
    }
    let seconds = super::MOVE_TICK_SECS * super::SENSE_EVERY_N_TICKS as f32;
    match super::follow(&world, seconds, &pet, &owner, walkable) {
        Some(super::PetAction::Follow(leg)) => world.commit_leg(guid, leg),
        Some(super::PetAction::Transfer(target)) => world.transfer_follower(guid, target),
        _ => {}
    }
}

impl<'a> CtxWorld<'a> {
    fn navigate_within(
        &self,
        guid: u64,
        to: (f32, f32),
        (max_step, stop_dist): (f32, f32),
        max_expansions: u32,
    ) -> (f32, f32) {
        crate::pass::unit(self.ctx, guid).map_or(to, |c| {
            let from = self.position_of(&c);
            if c.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
                return lyracore_shared::movement_path::chase_step(
                    from.x, from.y, to.0, to.1, max_step, stop_dist,
                );
            }
            let (step, _) = crate::nav::nav_step_within(
                self.ctx,
                c.map_id,
                c.instance_id,
                (from.x, from.y),
                to,
                (max_step, stop_dist),
                from.z,
                max_expansions,
            );
            let _timer = super::profile::span("idle.step_habitat");
            crate::creatures::habitat::step(self.ctx, &c, (from.x, from.y), step)
        })
    }

    fn spread_pending(&self, c: &Pursuit) -> bool {
        let spreads = self.ctx.db.game_creature_spread();
        spreads.creature_guid().find(c.guid).is_some_and(|s| {
            s.victim == c.victim && (s.attempts >= 3 || s.next_ms > crate::time::now_ms(self.ctx))
        })
    }

    // Keep spread cleanup on each snapshot, including before a help
    // call can recruit an idle attacker back onto its previous victim.
    fn pursuit_attacks(&self, scope: &TickScope) -> Rc<[MeleeAttack]> {
        if scope.runs_global_passes() {
            let attacks = self.ctx.db.game_melee_attack();
            let spreads = self.ctx.db.game_creature_spread();
            for state in spreads.iter() {
                if attacks
                    .attacker_guid()
                    .find(state.creature_guid)
                    .is_none_or(|row| row.target_guid != state.victim)
                    || CreatureSpline::find(self.ctx, state.creature_guid)
                        .is_some_and(|leg| leg.run)
                {
                    spreads.creature_guid().delete(state.creature_guid);
                }
            }
        }
        self.combat_rows.melee(self.ctx)
    }

    fn pursuit_pair(
        &self,
        scope: &TickScope,
        guid: u64,
        target: u64,
    ) -> Option<(WorldEntity, Rc<WorldEntity>, Option<Rc<CreatureSpline>>)> {
        let c = tick::movable_creature(self.ctx, guid, scope)?;
        if crate::instance::molten_core::core_hound::feigning(&c)
            || crate::creatures::smite::holds_attacks(self.ctx, &c)
            || crate::creatures::regional_ai::holds_attacks(self.ctx, &c)
            || crate::creatures::aq_actors::manages_target(self.ctx, &c)
            || crate::creatures::onyxia::holds_attacks(self.ctx, &c)
            || crate::encounter::dungeons::maraudon::hidden(&c)
            || crate::encounter::dungeons::scholomance::paused(&c)
            || crate::creatures::renataki::hidden(&c)
            || crate::creatures::stratholme_named::anastari::hidden(&c)
        {
            return None;
        }
        let victim = crate::pass::unit(self.ctx, target)?;
        if victim.dead {
            return None;
        }
        let leg = self.leg_of(&c);
        if distraction::active(self.ctx, c.guid)
            || leg.as_ref().is_some_and(|s| {
                s.inform_point == Some(crate::creatures::assistance::ASSISTANCE_POINT)
            })
        {
            return None;
        }
        if crate::creatures::u2_c::approaching_protectors(
            c.entry,
            leg.as_ref().and_then(|s| s.inform_point),
        ) {
            return None;
        }
        // ImpaleAssist owns the point move until MovementInform resumes the chase.
        if c.entry == 15233
            && c.map_id == 531
            && leg.as_ref().is_some_and(|s| s.inform_point == Some(1))
        {
            return None;
        }
        Some((c, victim, leg))
    }

    fn pursuit_target(&self, victim: &WorldEntity, now_micros: u64) -> PursuitTarget {
        let victim_leg = self.leg_of(victim);
        // Both samples use the same waypoint list. A completed leg can still
        // supply the current endpoint but must not predict further movement.
        let path =
            crate::world::moving_leg(victim, victim_leg.as_deref()).map(|s| as_leg(s, false));
        let victim_at = Position::projected(
            victim,
            path.as_ref().map(|leg| leg.position(victim, now_micros)),
        );
        let victim_leg =
            victim_leg.filter(|s| crate::world::leg_in_flight(victim, Some(s), now_micros));
        let predicted = if let Some(leg) = path.filter(|_| victim_leg.is_some()) {
            let p = Position::projected(
                victim,
                Some(leg.position(victim, now_micros.saturating_add(200_000))),
            );
            Some(Point {
                x: p.x,
                y: p.y,
                z: p.z,
            })
        } else if victim.is_player()
            && victim.last_move_ms != 0
            && crate::combat::is_translating(victim.movement_flags)
        {
            let pose = Position::stored(victim);
            let at = Point {
                x: pose.x,
                y: pose.y,
                z: pose.z,
            };
            let mut future = self.project_movement(victim, at, pose.orientation, 0.2).0;
            if future != at
                && victim.movement_flags
                    & (lyracore_shared::movement_flags::SWIMMING
                        | lyracore_shared::movement_flags::JUMPING)
                    == 0
            {
                future.z = crate::terrain::walking_z(
                    self.ctx,
                    victim.map_id,
                    victim.instance_id,
                    future.x,
                    future.y,
                    at.z,
                    at.z,
                );
            }
            (future != at && self.line_of_sight(victim.guid, Some(at), 0, future)).then_some(future)
        } else {
            None
        };
        PursuitTarget {
            at: victim_at,
            predicted,
            spline_until_ms: victim_leg.as_ref().map_or(0, |s| {
                ((s.start_micros / 1000) as u32).wrapping_add(s.dur_ms)
            }),
            movement_flags: translation_flags(victim, victim_leg.as_deref()),
            combat_reach: combat_reach(self.ctx, victim),
        }
    }

    fn pursuit(
        &self,
        scope: &TickScope,
        guid: u64,
        target: u64,
        attack: Option<&MeleeAttack>,
    ) -> Option<Pursuit> {
        let now = crate::time::now_micros(self.ctx);
        self.pursuit_at(scope, guid, target, now, attack, |victim| {
            self.pursuit_target(victim, now)
        })
    }

    fn chase_motion(
        &self,
        c: &WorldEntity,
        leg: Option<&CreatureSpline>,
        now_micros: u64,
        attack: Option<&MeleeAttack>,
    ) -> super::ChaseMotion {
        super::ChaseMotion {
            routing: attack.map_or_else(
                || tick::creature_is_routing(self.ctx, c),
                |row| tick::attack_is_routing(self.ctx, row),
            ),
            leg: leg
                .filter(|s| crate::world::leg_in_flight(c, Some(s), now_micros))
                .map(|s| super::ChaseLeg {
                    dest: Point {
                        x: s.dx,
                        y: s.dy,
                        z: s.dz,
                    },
                    run: s.run,
                    back_off_from: s.back_off_from,
                    protected: (s.run && s.back_off_from != 0)
                        || s.charge_victim != 0
                        || s.inform_point.is_some(),
                }),
            sessile: ((c.has_trait(constants::creature_traits::SESSILE)
                && !self
                    .ctx
                    .db
                    .game_creature_spell_list_state()
                    .creature_guid()
                    .find(c.guid)
                    .is_some_and(|state| state.movement_released))
                || crate::instance::molten_core::ragnaros::is_boss(c))
                && !crate::spell::charm::runs_pet_ai(self.ctx, c),
            stay: crate::creatures::pet_power::is_character_pet(c) && {
                let order = pet::current_orders(self.ctx, c.owner_guid);
                order.command == pet::CMD_STAY && order.command_target == 0
            },
        }
    }

    fn pursuit_at(
        &self,
        scope: &TickScope,
        guid: u64,
        target: u64,
        now_micros: u64,
        attack: Option<&MeleeAttack>,
        project: impl FnOnce(&WorldEntity) -> PursuitTarget,
    ) -> Option<Pursuit> {
        let (c, victim, leg) = self.pursuit_pair(scope, guid, target)?;
        let at = crate::world::position_on_leg(&c, leg.as_deref(), now_micros);
        let projected = project(&victim);
        let victim_at = projected.at;
        Some(Pursuit {
            different_transports: (c.movement_flags | victim.movement_flags)
                & lyracore_shared::movement_flags::ON_TRANSPORT
                != 0
                && self.different_transports(guid, target),
            predicted: projected.predicted,
            victim_spline_until_ms: projected.spline_until_ms,
            chase_failed: false,
            chase_sample: None,
            walking: c.movement_flags & lyracore_shared::movement_flags::WALK_MODE != 0,
            guid: c.guid,
            victim: target,
            at: Point {
                x: at.x,
                y: at.y,
                z: at.z,
            },
            orientation: at.orientation,
            victim_at: Point {
                x: victim_at.x,
                y: victim_at.y,
                z: victim_at.z,
            },
            victim_orientation: victim_at.orientation,
            victim_movement_flags: projected.movement_flags,
            victim_is_character: victim.is_player(),
            no_backing: c.has_trait(constants::creature_traits::NO_BACKING)
                || is_pet(c.guid, c.owner_guid, || {
                    crate::creatures::guardian::is_guardian(self.ctx, c.guid)
                }),
            combat_reach: combat_reach(self.ctx, &c),
            victim_combat_reach: projected.combat_reach,
            motion: self.chase_motion(&c, leg.as_deref(), now_micros, attack),
            chase_distance: if crate::creatures::alterac_troops::rider(&c) {
                25.0
            } else if c.entry == crate::creatures::daphne::ENTRY {
                30.0
            } else {
                crate::creatures::pet_chase_distance(&c)
            },
        })
    }

    fn between_ticks(ctx: &'a ReducerContext) -> Self {
        Self {
            ctx,
            regen_window: crate::combat::RegenWindow::new(crate::time::now_ms(ctx), 0),
            profile: false,
            chase_stats: RefCell::default(),
            search_nodes: Default::default(),
            defer_initial_turn: false,
            chase_expansions: std::cell::Cell::new(0),
            combat_rows: CombatRows::default(),
            legs: RefCell::new(None),
            caster_ranges: RefCell::default(),
        }
    }

    /// A creature the threat pass picks a victim for: one that moves by itself and is not passive.
    fn fighter(&self, guid: u64, scope: &TickScope) -> Option<Fighter> {
        let c = tick::movable_creature(self.ctx, guid, scope)?;
        if crate::encounter::dungeons::maraudon::hidden(&c)
            || crate::creatures::blackwing::shared_victim(self.ctx, &c).is_some()
            || crate::creatures::u2_e::orders::commanded(self.ctx, &c)
            || crate::creatures::regional_ai::holds_attacks(self.ctx, &c)
            || crate::creatures::aq_actors::manages_target(self.ctx, &c)
            || crate::encounter::dungeons::scholomance::paused(&c)
            || crate::creatures::renataki::hidden(&c)
            || crate::creatures::stratholme_named::anastari::hidden(&c)
        {
            return None;
        }
        if crate::creatures::react_state(self.ctx, guid)
            == crate::creatures::CreatureReactState::Passive
        {
            return None;
        }
        let attack = self.ctx.db.game_melee_attack().attacker_guid().find(guid);
        // Creature.cpp:1013–1043 suspends UpdateAI during an unreachable
        // chase. A lost victim must still permit eviction or a new target.
        if attack.as_ref().is_some_and(|row| {
            row.unreachable_evade(crate::time::now_ms(self.ctx))
                && crate::pass::unit(self.ctx, row.target_guid).is_some_and(|target| {
                    !target.dead
                        && target.health != 0
                        && crate::helpers::in_same_partition(&target, c.map_id, c.instance_id)
                        && crate::combat::valid_attack_target(self.ctx, &c, &target)
                })
        }) {
            return None;
        }
        Some(Fighter {
            guid,
            entry: c.entry,
            body: self.melee_body(&c),
            check_threat_area: attack.as_ref().is_some_and(|a| {
                crate::combat::pursuit_expired(crate::time::now_ms_u32(self.ctx), a.pursuit_ends_ms)
                    && !c.has_trait(constants::creature_traits::NO_LEASH_EVADE)
                    && !c.has_trait(constants::creature_traits::NO_THREAT_LIST)
                    && !c.has_character_owner()
            }),
            victim: attack.map_or(0, |a| a.target_guid),
            serves_character: c.owner_guid != 0
                && self
                    .ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(c.owner_guid)
                    .is_some_and(|owner| owner.is_player()),
        })
    }

    /// Where a route planned on other navigation data halts: a creature where the client draws
    /// it, a Character at its stored position, which its advance firings keep one firing old.
    fn stale_route_halt(&self, leg: &LegInFlight, rendered: Point) -> Point {
        let character = self
            .ctx
            .db
            .game_world_entity()
            .guid()
            .find(leg.guid)
            .filter(WorldEntity::is_player);
        match character {
            Some(character) => {
                let stored = Position::stored(&character);
                Point {
                    x: stored.x,
                    y: stored.y,
                    z: stored.z,
                }
            }
            None => rendered,
        }
    }

    /// `unit`'s leg row; `None`, unsought, for a unit that this round knows to be on no leg.
    fn leg_of(&self, unit: &WorldEntity) -> Option<Rc<CreatureSpline>> {
        CreatureSpline::find(self.ctx, unit.guid)
    }

    fn position_of(&self, unit: &WorldEntity) -> Position {
        crate::world::position_on_leg(
            unit,
            self.leg_of(unit).as_deref(),
            crate::time::now_micros(self.ctx),
        )
    }

    fn project_movement(
        &self,
        o: &WorldEntity,
        at: Point,
        orientation: f32,
        seconds: f32,
    ) -> (Point, f32) {
        use lyracore_shared::movement_flags as mv;
        let flags = o.movement_flags;
        let speed = if flags & mv::SWIMMING != 0 {
            if flags & mv::BACKWARD != 0 {
                constants::speeds::SWIM_BACK
            } else {
                constants::speeds::SWIM
            }
        } else if flags & mv::WALK_MODE != 0 {
            self.speed_of(o.guid, Gait::Walk)
        } else if flags & mv::BACKWARD != 0 {
            constants::speeds::RUN_BACK
        } else {
            self.speed_of(o.guid, Gait::Run)
        };
        let info = (flags & (mv::JUMPING | mv::SWIMMING) != 0)
            .then(|| crate::native::world_session(self.ctx, o.guid))
            .flatten()
            .and_then(|player| player.movement_tail)
            .and_then(|tail| tail.restore(o.guid, flags));
        let pitch = info
            .as_ref()
            .and_then(|i| i.flags.get_swimming())
            .map_or(0.0, |s| s.pitch);
        let jump = info
            .as_ref()
            .and_then(|i| i.flags.get_jumping())
            .map(|j| [j.cos_angle, j.sin_angle, j.xy_speed, j.z_speed]);
        let (lead, heading) =
            super::chase_math::projection(at, orientation, flags, speed, pitch, jump, seconds);
        if lead != at
            && crate::vmap::los_ray(
                self.ctx,
                o.map_id,
                o.instance_id,
                [at.x, at.y, at.z + 0.5],
                [lead.x, lead.y, lead.z + 0.5],
            )
            .is_some()
        {
            (at, orientation)
        } else {
            (lead, heading)
        }
    }

    fn follow_pose(&self, unit: &WorldEntity) -> (Point, f32, bool) {
        let leg = self.leg_of(unit);
        let now = crate::time::now_micros(self.ctx);
        let pos = crate::world::position_on_leg(unit, leg.as_deref(), now);
        let moving = unit.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
            || crate::world::leg_in_flight(unit, leg.as_deref(), now);
        (
            Point {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
            pos.orientation,
            moving,
        )
    }

    fn point_of(&self, unit: &WorldEntity) -> Point {
        let at = self.position_of(unit);
        Point {
            x: at.x,
            y: at.y,
            z: at.z,
        }
    }

    fn melee_body(&self, unit: &WorldEntity) -> MeleeBody {
        MeleeBody::on_leg(self.ctx, unit, self.leg_of(unit).as_deref())
    }

    // Map::CreatureCellRelocation and CreatureRespawnRelocation. Core models loaded
    // grids by the visibility margin around players and active objects.
    fn unloaded_grid_home(&self, mover: &WorldEntity, at: Point) -> Option<crate::CreatureSpawn> {
        use crate::combat::{grid_loaded_at, same_grid};
        use crate::game_creature_spawn;

        let origin = Position::stored(mover);
        if mover.is_player()
            || mover.owner_guid != 0
            || same_grid((origin.x, origin.y), (at.x, at.y))
            || !self.leg_of(mover).is_some_and(|s| s.scripted_point)
            || self
                .ctx
                .db
                .game_creature_ai_state()
                .creature_guid()
                .find(mover.guid)
                .is_some_and(|s| s.active_object)
            || grid_loaded_at(self.ctx, mover.map_id, mover.instance_id, at.x, at.y)
        {
            return None;
        }
        let home = self.ctx.db.game_creature_spawn().guid().find(mover.guid)?;
        (same_grid((origin.x, origin.y), (home.x, home.y))
            || grid_loaded_at(self.ctx, mover.map_id, mover.instance_id, home.x, home.y))
        .then_some(home)
    }

    // Position, grid address and packed cell must change in one entity write.
    fn place(
        &self,
        guid: u64,
        at: Point,
        moved_ms: Option<u32>,
        orientation: Option<f32>,
    ) -> Option<WorldEntity> {
        let mut e = (*crate::pass::unit(self.ctx, guid)?).clone();
        let clock = moved_ms.map_or(MoveClock::Unchanged, |ms| {
            MoveClock::realm(self.ctx, &e, ms)
        });
        // Creature legs explore nothing, including those that move a sessionless Character.
        e.place(at.x, at.y, at.z, clock).unexplored();
        if let Some(rad) = orientation {
            e.turn(rad);
        }
        Some(e.update(self.ctx))
    }
}

pub(crate) fn stop_on_stored_leg(ctx: &ReducerContext, leg: &CreatureSpline) -> Option<Stop> {
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch() as u64;
    let world = CtxWorld::between_ticks(ctx);
    super::stop_on_leg(&world, &as_leg(leg, false), now_micros)
}

/// Where the client draws the mover of `leg` at `now_micros`, and its heading when on a path.
pub(crate) fn leg_position(unit: &WorldEntity, leg: &CreatureSpline, now_micros: u64) -> Position {
    as_leg(leg, false).position(unit, now_micros)
}

impl LegInFlight {
    fn position(&self, unit: &WorldEntity, now_micros: u64) -> Position {
        let sample = self.rendered_segment(now_micros);
        let at = sample.at;
        Position {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: self
                .sample_heading(sample)
                .unwrap_or_else(|| Position::stored(unit).orientation),
        }
    }
}

fn as_leg(s: &CreatureSpline, mover_gone: bool) -> LegInFlight {
    let waypoints: Vec<_> = s
        .path
        .iter()
        .flat_map(|path| &path.points)
        .map(|p| (p.x, p.y, p.z))
        .collect();
    let packet_end = s.packet_end(&waypoints);
    LegInFlight {
        guid: s.guid,
        start: Point {
            x: s.sx,
            y: s.sy,
            z: s.sz,
        },
        dest: Point {
            x: s.dx,
            y: s.dy,
            z: s.dz,
        },
        started_micros: s.start_micros,
        dur_ms: s.dur_ms,
        map_id: s.map_id,
        instance_id: s.instance_id,
        run: s.run,
        mover_gone,
        back_off_from: s.back_off_from,
        charge_victim: s.charge_victim,
        walk_speed: s.walk_speed,
        inform_point: s.inform_point,
        final_facing: s.facing.then_some(s.facing_angle),
        ground_navigation: s
            .path
            .as_ref()
            .filter(|_| !s.flying && !s.ignore_ground)
            .map(|path| path.navigation),
        packet_end,
        waypoints,
    }
}

fn translation_flags(unit: &WorldEntity, leg: Option<&CreatureSpline>) -> u32 {
    unit.movement_flags | leg.map_or(0, |l| leg_movement_flags(l.dur_ms, l.run))
}

fn caster_hold_range_yd(ctx: &ReducerContext, entry: u32) -> f32 {
    let spells = ctx.db.game_spell();
    let mut max_r = 0u32;
    for r in ctx.db.game_creature_spell().by_entry().filter(&entry) {
        if matches!(
            r.condition,
            cast_condition::ALWAYS | cast_condition::TARGET_MISSING_AURA
        ) {
            if let Some(h) = spells.spell_id().find(r.spell_id) {
                max_r = max_r.max(h.range_yd);
            }
        }
    }
    if let Some(c) = ctx.db.game_creature_cast().creature_entry().find(entry) {
        if let Some(h) = spells.spell_id().find(c.spell_id) {
            max_r = max_r.max(h.range_yd);
        }
    }
    max_r as f32
}

impl MotionSink for CtxWorld<'_> {
    fn path_obstruction(
        &self,
        leg: &LegInFlight,
        now_micros: u64,
        sample: super::LegSample,
    ) -> Option<Point> {
        if leg.waypoints.is_empty() {
            return None;
        }
        let navigation = leg.ground_navigation?;
        // Only a leg held until landing can be an idle flight arc. Check
        // that deadline before looking up flight traits for running chasers.
        if leg.run
            && leg.back_off_from == 0
            && crate::pass::unit(self.ctx, leg.guid).is_some_and(|unit| {
                unit.leg_ends_ms == ((leg.started_micros / 1000) as u32).wrapping_add(leg.dur_ms)
            })
            && self.can_fly(leg.guid)
        {
            return None;
        }
        if navigation != crate::nav::inputs(self.ctx, leg.map_id) {
            return Some(self.stale_route_halt(leg, sample.at));
        }
        leg.first_blocked(now_micros, sample, |from, to| {
            crate::nav::route_segment_clear(self.ctx, leg.map_id, leg.instance_id, from, to)
        })
    }
    fn legs_in_flight(&self, scope: &TickScope) -> Vec<LegInFlight> {
        let splines = self.ctx.db.game_creature_spline();
        let rows = match scope {
            TickScope::Only(instance_id) => splines.by_instance().filter(instance_id),
            TickScope::CatchAll { .. } => splines.iter(),
        };
        let mut movers = FxHashMap::default();
        let mut legs = Vec::new();
        for s in rows.shared() {
            if scope.owns(s.guid, s.instance_id) {
                let mover = crate::pass::unit(self.ctx, s.guid);
                let gone = mover.is_none();
                movers.extend(mover.map(|mover| (mover.guid, mover)));
                legs.push(as_leg(&s, gone));
            }
        }
        legs.sort_unstable_by_key(|leg| leg.guid);
        *self.legs.borrow_mut() = Some(LegsInScope {
            finished_distancing: HashSet::new(),
            movers,
        });
        legs
    }
    fn movement_blocked(&self, guid: u64) -> bool {
        // Confusion blocks voluntary movement, but its own walks can advance.
        crate::spell::is_movement_blocked(self.ctx, guid)
            || eventai::movement::intent(self.ctx, guid).is_some_and(|intent| intent.immobilized)
            || crate::creatures::alterac_command::rooted(self.ctx, guid)
    }
    fn movement_suppressed(&self, guid: u64, chasing: bool) -> bool {
        crate::spell::is_self_movement_suppressed(self.ctx, guid)
            || eventai::movement::intent(self.ctx, guid).is_some_and(|intent| {
                intent.immobilized
                    || (chasing && intent.combat_movement_active && !intent.combat_movement_enabled)
            })
            || crate::creatures::alterac_command::rooted(self.ctx, guid)
    }
    fn follow_leg(&mut self, leg: &LegInFlight, sample: super::LegSample, moved_ms: u32) -> bool {
        let (at, landed) = (sample.at, sample.landed);
        self.combat_rows.forget();
        let mover = self.legs.borrow_mut().as_mut().and_then(|legs| {
            if landed && leg.distancing() {
                legs.finished_distancing.insert(leg.guid);
            }
            legs.movers.remove(&leg.guid)
        });
        let Some(mover) = mover else { return true };
        if tick::leg_write_due(&mover, (at.x, at.y), landed)
            || crate::aoi::leg_crosses_sight(self.ctx, &mover)
        {
            if let Some(home) = self.unloaded_grid_home(&mover, at) {
                let mut mover = (*mover).clone();
                self.drop_leg(mover.guid);
                eventai::movement::replace_motion(self.ctx, mover.guid);
                let clock = MoveClock::realm(self.ctx, &mover, moved_ms);
                mover.place(home.x, home.y, home.z, clock).unexplored();
                mover.turn(home.orientation);
                mover.leg_ends_ms = 0;
                mover.update(self.ctx);
                return false;
            }
            let heading = leg.sample_heading(sample);
            let placed = self.place(leg.guid, at, Some(moved_ms), heading);
            if landed {
                if let Some(mover) = &placed {
                    leg::charge_landed(self.ctx, mover, leg.charge_victim);
                }
                if let Some(pet) = placed.filter(crate::creatures::pet_power::is_character_pet) {
                    pet::arrived(self.ctx, &pet);
                }
            }
        }
        // Replace the packet near its last vertex. Rebase from the sampled pose
        // without landing, changing the deadline, or firing the point callback.
        if !landed && sample.next > 0 && leg.packet_end.is_some_and(|end| sample.next + 2 >= end) {
            if let Some(row) = CreatureSpline::find(self.ctx, leg.guid)
                .filter(|row| row.start_micros == leg.started_micros)
            {
                Rc::unwrap_or_clone(row).continue_path(self.ctx, (at.x, at.y, at.z), sample.next);
            }
        }
        true
    }
    fn halt(&mut self, leg: &LegInFlight, at: Point) {
        let heading = leg.drawn_heading(crate::time::now_micros(self.ctx));
        let stopped_ms = crate::time::now_ms_u32(self.ctx);
        if let Some(mut e) = self.place(leg.guid, at, Some(stopped_ms), heading) {
            leg::halt(self.ctx, &e);
            // A patrol goes on when nothing holds it any more, not when its leg would have ended.
            if e.wp_target != 0 {
                e.leg_ends_ms = 0;
                e.update(self.ctx);
            }
        }
    }
    fn movement_inform(&mut self, guid: u64, arrival: eventai::MovementInform) -> bool {
        if matches!(arrival, eventai::MovementInform::Point(_)) {
            // DirectExpire removes targeted motion underneath a finished point.
            eventai::movement::replace_motion(self.ctx, guid);
        }
        self.combat_rows.forget();
        eventai::edges::movement_inform(self.ctx, guid, arrival)
    }
    fn drop_leg(&mut self, guid: u64) {
        CreatureSpline::remove(self.ctx, guid);
        crate::aoi::held::touched(self.ctx, guid, None);
        if let Some(owner) = crate::spell::charm::possessor_of(self.ctx, guid) {
            crate::native::motion_permit::refresh_character(self.ctx, owner);
        }
    }
}

pub(crate) fn home_of(ctx: &ReducerContext, guid: u64) -> Option<Home> {
    use crate::game_creature_spawn;
    home_at(ctx, guid, || {
        ctx.db.game_creature_spawn().guid().find_shared(guid)
    })
}

fn home_at(
    ctx: &ReducerContext,
    guid: u64,
    read: impl FnOnce() -> Option<Rc<crate::CreatureSpawn>>,
) -> Option<Home> {
    let intent = eventai::movement::intent(ctx, guid);
    let spawn = || crate::creatures::patrol::spawn_home(read().as_deref(), intent.as_ref());
    if let Some(intent) = intent.as_ref().filter(|i| i.idle_active) {
        match intent.idle {
            AuthoredIdleMovement::RandomAroundCurrentPosition => {
                return Some(Home {
                    at: Point {
                        x: intent.anchor_x,
                        y: intent.anchor_y,
                        z: intent.anchor_z,
                    },
                    wanders: true,
                    wander_yd: intent.random_radius_yd,
                });
            }
            AuthoredIdleMovement::RandomAroundHomePosition => {
                let home = spawn().or_else(|| crate::creatures::patrol::summon_home(ctx, guid))?;
                return Some(home.scripted_wander(intent.random_radius_yd));
            }
            _ => {}
        }
    }
    spawn().map(Home::spawn_idle)
}

// MoveSplineInit replaces vertex zero with the current position. Continue at the
// first unsent vertex when the wire format requires more than one spline.
fn cyclic_segment(
    route: &[Waypoint],
    cursor: Option<usize>,
) -> Option<(u64, Vec<lyracore_shared::movement_path::Point>)> {
    use lyracore_shared::movement_path;
    let first = route.first()?;
    let second = route.get(1)?;
    let closing = (route.last()?.at != first.at).then_some(first);
    let start = cursor.unwrap_or(1);
    let waypoints: Vec<_> = route
        .iter()
        .chain(closing)
        .skip(start)
        .take(movement_path::MAX_POINTS + 1)
        .collect();
    let vertices: Vec<_> = waypoints
        .iter()
        .take(movement_path::MAX_POINTS)
        .map(|wp| (wp.at.x, wp.at.y, wp.at.z))
        .collect();
    (1..=vertices.len()).rev().find_map(|n| {
        movement_path::wire_points(&vertices[..n]).map(|points| {
            let next = waypoints.get(n).copied().unwrap_or(second);
            (next.id, points)
        })
    })
}

#[test]
fn cyclic_splines_resume_at_the_first_unsent_vertex_and_wrap_to_the_start() {
    let route: Vec<_> = (0..=65)
        .map(|i| {
            Waypoint::passing(
                i + 100,
                Point {
                    x: i as f32,
                    y: 0.,
                    z: 0.,
                },
            )
        })
        .collect();
    let (next, first) = cyclic_segment(&route, None).unwrap();
    assert_eq!((next, first.len()), (165, 64));
    assert_eq!(first[0], (1., 0., 0.));
    assert_eq!(first[63], (64., 0., 0.));
    let cursor = route.iter().position(|p| p.id == next);
    let (next, last) = cyclic_segment(&route, cursor).unwrap();
    assert_eq!(last, [(65., 0., 0.), (0., 0., 0.)]);
    assert_eq!(next, route[1].id);
    assert_eq!(
        cyclic_segment(&route, route.iter().position(|p| p.id == next))
            .unwrap()
            .1,
        first
    );
}

#[test]
fn a_cyclic_route_with_an_authored_closing_point_does_not_repeat_it() {
    let a = Point {
        x: 0.,
        y: 0.,
        z: 0.,
    };
    let b = Point {
        x: 5.,
        y: 0.,
        z: 0.,
    };
    let route = [
        Waypoint::passing(1, a),
        Waypoint::passing(2, b),
        Waypoint::passing(3, a),
    ];
    let (next, points) = cyclic_segment(&route, None).unwrap();
    assert_eq!(points, [(5., 0., 0.), (0., 0., 0.)]);
    assert_eq!(next, 2);
}

impl IdleSink for CtxWorld<'_> {
    fn ground_slot(&self, leader: &LegInFlight, slot: Point) -> Point {
        crate::creatures::patrol::ground_slot(
            self.ctx,
            leader.map_id,
            leader.instance_id,
            leader.dest,
            slot,
        )
    }
    type Spawn = (u64, Option<Rc<crate::CreatureSpawn>>);
    fn idle_spawn(&self, guid: u64) -> Self::Spawn {
        use crate::game_creature_spawn;
        (
            guid,
            self.ctx.db.game_creature_spawn().guid().find_shared(guid),
        )
    }
    fn formation(&self, (guid, spawn): &Self::Spawn) -> Option<super::Formation> {
        let member = crate::pass::unit(self.ctx, *guid)?;
        let (slot, leader) =
            crate::creatures::patrol::formation_at(self.ctx, &member, spawn.as_deref())?;
        if eventai::movement::intent_of(self.ctx, &member).is_some_and(|intent| intent.idle_active)
        {
            return None;
        }
        // The patrol pass can launch a leader after the advance pass cached still movers.
        let leg = leader.and_then(|id| CreatureSpline::find(self.ctx, id));
        Some(super::Formation::new(
            slot.distance,
            slot.angle,
            leg.as_ref().map(|leg| as_leg(leg, false)),
            member.map_id,
            member.instance_id,
        ))
    }
    fn sleeping_returns(&self, active: &Awake, scope: &TickScope) -> Vec<u64> {
        let entities = self.ctx.db.game_world_entity();
        self.ctx
            .db
            .game_creature_ai_returning_home()
            .iter()
            .map(|row| row.creature_guid)
            .filter(|guid| !active.contains(*guid) && scope.slice().owns(*guid))
            .filter(|guid| {
                entities
                    .guid()
                    .find(*guid)
                    .is_some_and(|unit| scope.covers(unit.instance_id))
            })
            .collect()
    }
    fn idle_creatures(&self, tick: &TickContext, active: &Awake, pass: Pass) -> Vec<IdleCreature> {
        let now = crate::time::now_ms(self.ctx);
        if pass == Pass::Idle {
            for (guid, for_viewers) in active.wanderers(now) {
                if tick.idle_beat(guid) || for_viewers && self.wander_between_senses(guid) {
                    herd::end_wait(guid);
                }
            }
        }
        self.read_idle(active.due(pass, now), pass)
    }
    fn idle_woken(&self, active: &Awake, visited: u64) -> Vec<IdleCreature> {
        let now = crate::time::now_ms(self.ctx);
        let woken = active.woken(Pass::Idle, now, visited);
        if woken.is_empty() {
            return Vec::new();
        }
        self.read_idle(woken, Pass::Idle)
    }
    fn rests(&self, tick: &TickContext, c: &IdleCreature, under_way: bool) -> bool {
        let now = crate::time::now_ms(self.ctx);
        if herd::has_nothing_to_do(c.guid, Pass::Idle, now) {
            crate::pass::audit(
                "an idle creature that rests",
                || true,
                || self.rest(tick, c, under_way).is_some(),
            );
            return true;
        }
        let rest = self.rest(tick, c, under_way);
        match rest {
            None | Some(Rest::Once) => {}
            Some(Rest::OnItsWay) => {
                herd::note(
                    c.guid,
                    Pass::Idle,
                    now..herd::end_of_leg(now, c.leg_ends_ms),
                );
            }
            Some(Rest::Stands) => herd::note(c.guid, Pass::Idle, now..herd::UNTIL_CHANGED),
            Some(Rest::Behind(leader)) => herd::note_behind(c.guid, leader, now),
            Some(Rest::ForItsBeat) => herd::note_wait(c.guid, c.leg_ends_ms != 0, now),
        }
        rest.is_some()
    }
    fn route_of(&self, guid: u64) -> Vec<Waypoint> {
        if let Some(intent) = eventai::movement::intent(self.ctx, guid) {
            if intent.script_origin != 0 {
                return crate::creatures::patrol::script_route(
                    self.ctx,
                    intent.script_origin,
                    intent.path_id,
                );
            }
            if intent.idle_active
                && intent.idle == AuthoredIdleMovement::Patrol
                && intent.path_id != 0
            {
                return eventai::movement::explicit_route(self.ctx, &intent)
                    .into_iter()
                    .map(|waypoint| {
                        Waypoint::passing(
                            u64::from(waypoint.point),
                            Point {
                                x: waypoint.x,
                                y: waypoint.y,
                                z: waypoint.z,
                            },
                        )
                    })
                    .collect();
            }
        }
        self.ctx
            .db
            .game_creature_waypoint()
            .by_creature()
            .filter(&guid)
            .map(|w| crate::creatures::patrol::waypoint(&w))
            .collect()
    }
    fn script_repeat(&self, guid: u64) -> Option<bool> {
        eventai::movement::intent(self.ctx, guid)
            .filter(|intent| intent.script_origin != 0)
            .map(|intent| intent.script_repeat)
    }
    fn script_leg_active(&self, guid: u64) -> bool {
        CreatureSpline::find(self.ctx, guid)
            .is_some_and(|s| s.scripted_point || s.inform_point.is_some() || s.back_off_from != 0)
    }
    fn finish_script_path(&mut self, guid: u64) {
        self.combat_rows.forget();
        eventai::movement::finish_script_path(self.ctx, guid);
    }
    fn launch_cyclic_path(&mut self, guid: u64, route: &[Waypoint]) -> bool {
        use crate::game_creature_spawn;
        use lyracore_shared::movement_path;
        if !self
            .ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(guid)
            .is_some_and(|spawn| spawn.movement_type == 3)
        {
            return false;
        }
        let Some(mut actor) = self.ctx.db.game_world_entity().guid().find(guid) else {
            return false;
        };
        self.combat_rows.forget();
        let from = self.point_of(&actor);
        let origin = (from.x, from.y, from.z);
        let point = |wp: &Waypoint| (wp.at.x, wp.at.y, wp.at.z);
        let first = point(&route[0]);
        let gait = self.idle_gait(guid, Gait::Walk);
        let run = gait == Gait::Run;
        let flying = self.can_fly(guid);
        let cursor = route.iter().position(|wp| wp.id == actor.wp_target);
        if cursor.is_none() && movement_path::distance(origin, first) > 10.0 {
            return leg::ScriptedMove {
                to: first,
                run,
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            }
            .start_with_options(self.ctx, guid, None, if flying { 0x48 } else { 0x40 })
            .is_ok();
        }
        let Some((next, points)) = cyclic_segment(route, cursor) else {
            return false;
        };
        actor.wp_target = next;
        let duration =
            (movement_path::length(origin, &points) / self.speed_of(guid, gait) * 1000.) as u32;
        let course = leg::path_course(self.ctx, actor.map_id, &points, duration.max(1), run)
            .authored_path()
            .flying(flying)
            .held_until_landed(true);
        leg::start(self.ctx, actor, course);
        true
    }
    fn launch_script_waypoint(&mut self, guid: u64, to: Point) -> bool {
        use crate::creatures::patrol::game_creature_script_waypoint;
        use lyracore_shared::movement_path;
        self.combat_rows.forget();
        let Some(actor) = self.ctx.db.game_world_entity().guid().find(guid) else {
            return false;
        };
        let Some(row) = self
            .ctx
            .db
            .game_creature_script_waypoint()
            .id()
            .find(actor.wp_target)
        else {
            return false;
        };
        if (row.x, row.y, row.z) != (to.x, to.y, to.z) {
            return false;
        }
        let run = self.idle_gait(guid, Gait::Walk) == Gait::Run;
        let facing = (row.wait_ms != 0 && row.orientation != 100.0).then_some(row.orientation);
        if row.special_path != 0 {
            let mut path = crate::creatures::patrol::script_route(self.ctx, 3, row.special_path);
            path.sort_unstable_by_key(|wp| wp.source_point);
            // Launch replaces the first vertex with the actor's rendered position.
            let points: Vec<_> = path
                .iter()
                .skip(1)
                .map(|wp| (wp.at.x, wp.at.y, wp.at.z))
                .collect();
            if let Some(points) = movement_path::wire_points(&points).filter(|p| !p.is_empty()) {
                let from = self.point_of(&actor);
                let start = (from.x, from.y, from.z);
                let speed = self.speed_of(guid, if run { Gait::Run } else { Gait::Walk });
                let course = leg::path_course(
                    self.ctx,
                    actor.map_id,
                    &points,
                    leg::scripted_duration_ms(0, speed, 0.0, start, &points),
                    run,
                )
                .authored_path()
                .held_until_landed(true)
                .final_facing(facing);
                leg::start(self.ctx, actor, course);
                return true;
            }
        }
        leg::ScriptedMove {
            to: (to.x, to.y, to.z),
            run,
            travel_ms: 0,
            pathfinding: row.origin != 3,
            inform_point: None,
        }
        .start_facing(self.ctx, guid, facing)
        .is_ok()
    }
    fn patrol_paused(&self, guid: u64) -> bool {
        eventai::movement::intent(self.ctx, guid).is_some_and(|intent| intent.patrol_paused)
            || distraction::active(self.ctx, guid)
    }
    fn idle_stationary(&self, guid: u64) -> bool {
        eventai::movement::intent(self.ctx, guid).is_some_and(|intent| {
            intent.idle_active && intent.idle == AuthoredIdleMovement::Stationary
        }) || distraction::active(self.ctx, guid)
    }
    fn returning_home(&self, guid: u64) -> bool {
        eventai::movement::returning_home(self.ctx, guid)
    }
    fn different_transports(&self, follower: u64, target: u64) -> bool {
        crate::transport::different_transports(self.ctx, follower, target)
    }
    fn transfer_follower(&mut self, follower: u64, target: u64) {
        self.combat_rows.forget();
        crate::transport::transfer_follower(self.ctx, follower, target);
    }
    fn follow_target_at(&self, guid: u64) -> Option<super::FollowTarget> {
        if distraction::active(self.ctx, guid) {
            return None;
        }
        let creature = crate::pass::unit(self.ctx, guid)?;
        let scripted = follows_by_script(self.ctx, &creature);
        if scripted && creature.entry == crate::creatures::spirit_shade::ENTRY {
            return crate::creatures::spirit_shade::following(self.ctx, &creature);
        }
        if let Some((target, offset, angle)) = eventai::movement::script_follow(self.ctx, &creature)
        {
            use crate::combat::reach::bounding_radius;
            if self.different_transports(guid, target.guid) {
                return Some(super::FollowTarget::Transfer(target.guid));
            }
            let from = self.point_of(&creature);
            let (at, orientation, moving) = self.follow_pose(&target);
            let radii = bounding_radius(self.ctx, &creature) + bounding_radius(self.ctx, &target);
            let aim = eventai::movement::follow_point(
                from,
                at,
                orientation,
                radii,
                moving,
                offset,
                angle,
            )
            .map(|(x, y)| Point { x, y, z: at.z });
            return Some(super::FollowTarget::Escort(aim.unwrap_or(from)));
        }
        let followed = || {
            crate::creatures::kernobee::following(self.ctx, &creature)
                .or_else(|| crate::creatures::darkshore_follow::following(self.ctx, &creature))
                .or_else(|| crate::creatures::quest_releases::following(self.ctx, &creature))
        };
        if let Some(target) = scripted.then(followed).flatten() {
            use crate::combat::reach::bounding_radius;
            if self.different_transports(guid, target) {
                return Some(super::FollowTarget::Transfer(target));
            }
            let from = self.point_of(&creature);
            let aim =
                crate::pass::unit(self.ctx, target)
                    .filter(|u| {
                        u.guid != guid
                            && crate::helpers::in_same_partition(
                                u,
                                creature.map_id,
                                creature.instance_id,
                            )
                    })
                    .and_then(|u| {
                        let (at, orientation, moving) = self.follow_pose(&u);
                        let radii =
                            bounding_radius(self.ctx, &creature) + bounding_radius(self.ctx, &u);
                        super::follow_aim(from, at, orientation, radii, moving)
                            .map(|(x, y)| Point { x, y, z: at.z })
                    });
            return Some(super::FollowTarget::Escort(aim.unwrap_or(from)));
        }
        let called = || super::angerforge::leader(self.ctx, &creature);
        if let Some(leader) = scripted.then(called).flatten() {
            if self.different_transports(guid, leader.guid) {
                return Some(super::FollowTarget::Transfer(leader.guid));
            }
            return Some(super::FollowTarget::Escort(self.point_of(&leader)));
        }
        let mound =
            scripted && creature.map_id == 531 && creature.entry == crate::creatures::ouro::MOUND;
        let target_guid = if mound {
            crate::creatures::ouro::following(self.ctx, guid)?
        } else {
            eventai::movement::follow_target(self.ctx, &creature)?
        };
        crate::pass::unit(self.ctx, target_guid)
            .filter(|target| {
                target.map_id == creature.map_id && target.instance_id == creature.instance_id
            })
            .map(|target| {
                if self.different_transports(guid, target.guid) {
                    super::FollowTarget::Transfer(target.guid)
                } else if mound {
                    super::FollowTarget::MoundPlayer(self.point_of(&target))
                } else {
                    super::FollowTarget::Summoner(self.point_of(&target))
                }
            })
    }
    fn pending_facing(&self, guid: u64) -> Option<f32> {
        eventai::movement::facing(self.ctx, guid)
            .or_else(|| distraction::expired_facing(self.ctx, guid))
    }
    fn clear_pending_facing(&mut self, guid: u64) {
        self.combat_rows.forget();
        if eventai::movement::facing(self.ctx, guid).is_some() {
            eventai::movement::clear_facing(self.ctx, guid);
        } else {
            distraction::end_expired(self.ctx, guid);
        }
    }
    fn flies_home(&self, guid: u64) -> bool {
        crate::pass::unit(self.ctx, guid)
            .is_some_and(|unit| crate::creatures::alterac_troops::rider(&unit))
    }
    fn can_fly(&self, guid: u64) -> bool {
        crate::pass::unit(self.ctx, guid)
            .filter(|unit| {
                !is_pet(unit.guid, unit.owner_guid, || {
                    crate::creatures::guardian::is_guardian(self.ctx, unit.guid)
                })
            })
            .and_then(|unit| {
                self.ctx
                    .db
                    .game_creature_template()
                    .entry()
                    .find_shared(unit.entry)
            })
            .is_some_and(|template| template.traits & constants::creature_traits::CAN_FLY != 0)
    }
    fn idle_gait(&self, guid: u64, default: Gait) -> Gait {
        idle_gait_for(
            eventai::movement::intent(self.ctx, guid).map(|intent| intent.walking),
            crate::pass::unit(self.ctx, guid)
                .is_some_and(|unit| unit.has_trait(constants::creature_traits::ALWAYS_RUN)),
            default,
        )
    }
    fn home_of(&self, (guid, spawn): Self::Spawn) -> Option<Home> {
        home_at(self.ctx, guid, || spawn)
    }
    fn home_facing(&self, guid: u64) -> Option<f32> {
        if self.formation_reset(guid).is_some()
            || crate::creatures::patrol::left_its_path(self.ctx, guid)
        {
            return None;
        }
        Some(f32::from_bits(
            eventai::movement::intent(self.ctx, guid)?.home?.facing,
        ))
    }
    fn respawn_point(&self, guid: u64) -> Option<Point> {
        let intent = eventai::movement::intent(self.ctx, guid);
        crate::creatures::patrol::base_home(self.ctx, guid, intent.as_ref())
            .or_else(|| crate::creatures::patrol::summon_home(self.ctx, guid))
            .map(|home| home.at)
    }
    fn return_home_of(&self, guid: u64) -> Option<Home> {
        crate::creatures::patrol::return_point(self.ctx, guid)
    }
    fn engaged(&self, guid: u64) -> bool {
        crate::combat::is_engaged(self.ctx, guid)
    }
    fn speed_of(&self, guid: u64, gait: Gait) -> f32 {
        use lyracore_shared::guid;
        if gait == Gait::Run
            && guid::high(guid) == guid::PET
            && crate::pass::unit(self.ctx, guid)
                .is_some_and(|unit| crate::creatures::pet_power::is_character_pet(&unit))
        {
            return pet::attack_run_speed(self.ctx, guid);
        }
        match gait {
            Gait::Walk => crate::pass::unit(self.ctx, guid)
                .map_or(constants::speeds::WALK, |unit| {
                    crate::modifiers::creature_walk_speed(self.ctx, &unit)
                }),
            Gait::Run => crate::modifiers::effective_move_speed(
                self.ctx,
                guid,
                crate::modifiers::base_run_speed(self.ctx, guid),
            ),
        }
    }
    fn chase_path(
        &self,
        guid: u64,
        from: Point,
        to: Point,
        victim: Option<Point>,
    ) -> Option<Vec<(f32, f32, f32)>> {
        let left = self.chase_expansions.get();
        if left == 0 {
            return None;
        }
        let c = crate::pass::unit(self.ctx, guid)?;
        if c.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
            return Some(vec![(to.x, to.y, to.z)]);
        }
        let mut path = crate::nav::pursuit_path(
            self.ctx,
            c.map_id,
            c.instance_id,
            (from.x, from.y, from.z),
            (to.x, to.y, to.z),
            crate::nav::Pursuit::Chase(victim.map(|p| (p.x, p.y, p.z))),
            left.min(CHASE_SEARCH_EXPANSIONS),
        );
        self.chase_expansions
            .set(left.saturating_sub(path.step.expansions));
        if self.profile {
            self.search_nodes
                .set(self.search_nodes.get() + path.step.expansions);
        }
        let mask = crate::creatures::habitat::of(self.ctx, &c);
        if let Some(blocked) = path.points.iter().position(|&(x, y, _)| {
            !crate::creatures::habitat::accessible(self.ctx, c.map_id, mask, x, y, None)
        }) {
            path.points.truncate(blocked);
        }
        let start = (from.x, from.y, from.z);
        if path.points.len() > 1 && super::chase_math::straight(start, &path.points) {
            let end = path.points[path.points.len() - 1];
            if crate::nav::route_segment_clear(self.ctx, c.map_id, c.instance_id, start, end) {
                path.points.clear();
                path.points.push(end);
            }
        }
        Some(path.points)
    }
    fn follow_spot(&self, owner: &PetOwner, spot: (f32, f32)) -> (f32, f32) {
        use lyracore_shared::movement_flags::{ON_TRANSPORT, SWIMMING};
        // vmangos skips a wading unit too, but this grid counts a shallow bed as walkable ground.
        if crate::pass::unit(self.ctx, owner.guid)
            .is_some_and(|unit| unit.movement_flags & (SWIMMING | ON_TRANSPORT) != 0)
        {
            return spot;
        }
        crate::nav::walkable_spot(
            self.ctx,
            owner.map_id,
            owner.instance_id,
            (owner.at.x, owner.at.y, owner.at.z),
            spot,
            super::follow_hold_sq(owner.combined_radii).sqrt(),
        )
    }
    fn follow_step(&self, guid: u64, to: (f32, f32), max_step: f32) -> (f32, f32) {
        self.navigate_within(guid, to, (max_step, 0.0), CHASE_SEARCH_EXPANSIONS)
    }
    fn navigate(&self, guid: u64, to: (f32, f32), max_step: f32, stop_dist: f32) -> (f32, f32) {
        let budget = crate::nav::LEG_MAX_EXPANSIONS;
        self.navigate_within(guid, to, (max_step, stop_dist), budget)
    }
    fn patrol_walk(&self, guid: u64, to: Point) -> Option<Vec<(f32, f32, f32)>> {
        let unit = crate::pass::unit(self.ctx, guid)?;
        let from = self.position_of(&unit).point();
        leg::patrol_walk(self.ctx, &unit, from, (to.x, to.y, to.z))
    }
    fn commit_patrol_walk(&mut self, guid: u64, points: &[(f32, f32, f32)], ms: u32, gait: Gait) {
        if let Some(unit) = crate::pass::unit(self.ctx, guid) {
            let course = leg::path_course(self.ctx, unit.map_id, points, ms, gait == Gait::Run);
            let course = course.authored_path().held_until_landed(true);
            leg::start(self.ctx, (*unit).clone(), course);
        }
    }
    fn roll(&self) -> u32 {
        self.ctx.random()
    }
    fn aim_at_waypoint(&mut self, guid: u64, waypoint_id: u64) {
        let entities = self.ctx.db.game_world_entity();
        if let Some(mut e) = entities.guid().find(guid) {
            e.wp_target = waypoint_id;
            e.update(self.ctx);
        }
    }
    fn hold_idle(&mut self, guid: u64, hold_ms: u32) {
        if let Some(mut e) = self.ctx.db.game_world_entity().guid().find(guid) {
            e.leg_ends_ms = crate::time::now_ms_u32(self.ctx).wrapping_add(hold_ms);
            e.update(self.ctx);
        }
    }
    fn ground_wander_path(&self, c: &IdleCreature, home: Home) -> Option<Vec<(f32, f32, f32)>> {
        use crate::creatures::habitat;
        if !crate::nav::nav_enabled(self.ctx) {
            return None;
        }
        let unit = crate::pass::unit(self.ctx, c.guid)?;
        const USE_SWIM_ANIMATION: u32 = 0x8000;
        if unit.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
            return None;
        }
        // WorldObject::GetRandomPoint takes the swimming branch only in water.
        if unit.unit_flags & USE_SWIM_ANIMATION != 0
            && crate::terrain::swimmable_at(
                self.ctx,
                unit.map_id,
                home.at.x,
                home.at.y,
                Some(home.at.z),
            ) == Some(true)
        {
            return None;
        }
        let mut points = crate::nav::mapped_wander(
            self.ctx,
            unit.map_id,
            unit.instance_id,
            [c.at.x, c.at.y, c.at.z],
            [home.at.x, home.at.y, home.at.z],
            home.wander_yd,
        )?;
        if !points.is_empty() {
            let mask = habitat::of(self.ctx, &unit);
            if !points
                .iter()
                .all(|&(x, y, z)| habitat::accessible(self.ctx, unit.map_id, mask, x, y, Some(z)))
            {
                points.clear();
            }
        }
        Some(points)
    }
    fn try_wander_step(&mut self, c: &IdleCreature, planned: Leg, radius: f32) -> bool {
        let Some(unit) = crate::pass::unit(self.ctx, c.guid) else {
            return false;
        };
        // Replans can suppress a pose write. Transports and shades have their own launch rules.
        if unit.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
            || unit.entry == crate::creatures::spirit_shade::ENTRY
            || CreatureSpline::find(self.ctx, c.guid).is_some()
        {
            return false;
        }
        let _timer = super::profile::span("idle.wander_write");
        let floor = super::profile::span("idle.wander_floor");
        let course = leg::Course::on_ground(
            self.ctx,
            &unit,
            planned.to,
            planned.z_fallback,
            planned.dur_ms,
            planned.gait == Gait::Run,
        )
        .held_until_landed(true);
        super::profile::end(floor);
        let spline = super::profile::span("idle.wander_spline");
        let mut mover = (*unit).clone();
        // A refused launch still consumes its pause, just as a separate patrol step does.
        leg::begin(self.ctx, &mut mover, course);
        super::profile::end(spline);
        let _rows = super::profile::span("idle.wander_rows");
        let step = super::wander_hold(self, c, planned.dur_ms, radius);
        crate::creatures::patrol::apply_step(self.ctx, mover, step);
        true
    }
    fn wander_between_senses(&self, guid: u64) -> bool {
        use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
        use crate::creatures::patrol::game_creature_patrol;
        // Keep the initial spawn delay even before the first viewer arrives.
        // Only observed walks need the short pause between successive steps.
        self.ctx
            .db
            .game_creature_patrol()
            .creature_guid()
            .find(guid)
            .is_none()
            || self
                .ctx
                .db
                .game_aoi_grant()
                .by_subject()
                .filter((WORLD_ENTITY, guid))
                .next()
                .is_some()
    }
    fn patrol_progress(&self, guid: u64) -> PatrolProgress {
        crate::creatures::patrol::progress(self.ctx, guid)
    }
    fn patrol_step(&mut self, guid: u64, step: PatrolStep) {
        if step.script_id != 0 {
            self.combat_rows.forget();
        }
        let _timer = super::profile::span("idle.patrol_write");
        crate::creatures::patrol::take_step(self.ctx, guid, step);
    }
    fn teleport_facing(&mut self, guid: u64, at: Point, facing: Option<f32>) {
        if let Some(e) = self.place(guid, at, None, facing) {
            if let Some(angle) = facing {
                leg::park_facing(self.ctx, &e, angle);
            } else {
                leg::park(self.ctx, &e);
            }
        }
    }
    // `advance_legs` drops a zero-length leg next firing, so one here was written this firing.
    fn leg_parked(&self, guid: u64) -> bool {
        CreatureSpline::find(self.ctx, guid).is_some_and(|leg| leg.dur_ms == 0)
    }
    fn reached_home(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::creatures::eventai_on_reached_home(self.ctx, guid);
    }
    fn formation_reset(&self, guid: u64) -> Option<Point> {
        let at = self
            .ctx
            .db
            .game_creature_ai_returning_home()
            .creature_guid()
            .find(guid)?
            .formation_reset?;
        Some(Point {
            x: at.x,
            y: at.y,
            z: at.z,
        })
    }
    fn commit_path(
        &mut self,
        guid: u64,
        points: &[(f32, f32, f32)],
        dur_ms: u32,
        gait: Gait,
        held: bool,
    ) {
        let _timer = super::profile::span("idle.path_write");
        if let Some(e) = crate::pass::unit(self.ctx, guid) {
            let course = if e.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
                && points.len() == 1
            {
                leg::Course::straight(points[0], dur_ms, gait == Gait::Run)
            } else {
                leg::path_course(self.ctx, e.map_id, points, dur_ms, gait == Gait::Run)
            }
            .held_until_landed(held);
            leg::start(self.ctx, (*e).clone(), course);
        }
    }
    fn commit_oriented_leg(&mut self, guid: u64, planned: Leg, final_facing: Option<f32>) {
        let _timer = super::profile::span("idle.leg_write");
        if let Some(e) = self.ctx.db.game_world_entity().guid().find(guid) {
            let run = planned.gait == Gait::Run;
            let course = if crate::creatures::pet_power::is_character_pet(&e)
                && e.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
            {
                let to = (planned.to.0, planned.to.1, planned.z_fallback);
                if let Some((frame, mesh)) = crate::transport::creature_deck(
                    self.ctx, guid, e.map_id,
                )
                .and_then(|(ship, frame)| {
                    Some((frame, crate::transport::find(self.ctx, ship)?.deck_mesh?))
                }) {
                    let from = self.position_of(&e);
                    let local = |x, y, z| {
                        let [a, b, c, _] = frame.relative([x, y, z, 0.0]);
                        [a, b, c]
                    };
                    let Some(route) = crate::nav::deck_path(
                        &mesh,
                        local(from.x, from.y, from.z),
                        local(to.0, to.1, to.2),
                    ) else {
                        return;
                    };
                    let points: Vec<_> = route
                        .into_iter()
                        .map(|[x, y, z]| {
                            let [x, y, z, _] = frame.carry([x, y, z, 0.0]);
                            (x, y, z)
                        })
                        .collect();
                    let distance =
                        lyracore_shared::movement_path::length((from.x, from.y, from.z), &points);
                    let speed = self.speed_of(e.owner_guid, planned.gait);
                    if distance <= 0.0 || speed <= 0.0 {
                        return;
                    }
                    leg::path_course(
                        self.ctx,
                        e.map_id,
                        &points,
                        (distance / speed * 1000.0).ceil() as u32,
                        run,
                    )
                    .authored_path()
                } else {
                    leg::Course::straight(to, planned.dur_ms, run)
                }
            } else {
                leg::Course::on_ground(
                    self.ctx,
                    &e,
                    planned.to,
                    planned.z_fallback,
                    planned.dur_ms,
                    run,
                )
            }
            .held_until_landed(planned.hold_until_landed)
            .final_facing(final_facing);
            let course =
                if crate::creatures::spirit_shade::completes_follow(self.ctx, &e, planned.to) {
                    course
                        .inform_on_landing(crate::creatures::spirit_shade::FOLLOW_END)
                        .held_until_landed(true)
                } else {
                    course
                };
            leg::start(self.ctx, e, course);
        }
    }
}

fn cannot_initiate(flags: u32, feigning: bool) -> bool {
    use constants::unit_flags::{NOT_SELECTABLE, SPAWNING};
    flags & (NOT_SELECTABLE | SPAWNING) != 0 || feigning
}

#[test]
fn spawning_unselectable_and_feigning_creatures_cannot_initiate_an_attack() {
    use constants::unit_flags::{NOT_SELECTABLE, SPAWNING};
    assert!(cannot_initiate(SPAWNING, false));
    assert!(cannot_initiate(NOT_SELECTABLE, false));
    assert!(cannot_initiate(0, true));
    assert!(!cannot_initiate(0, false));
}

impl CtxWorld<'_> {
    fn npc_candidates(&self, sensor: &Sensor, units: &[Rc<WorldEntity>]) -> Vec<AggroTarget> {
        let mut hostile = FxHashMap::default();
        units
            .iter()
            .filter(|u| {
                !u.is_player()
                    && u.owner_guid == 0
                    && u.guid != sensor.guid
                    && super::is_aggro_candidate(u.dead, u.godmode, u.is_flying())
                    && !u.has_trait(constants::creature_traits::INVISIBLE)
                    && *hostile.entry(u.faction_template).or_insert_with(|| {
                        crate::faction::is_hostile(
                            self.ctx,
                            sensor.faction_template,
                            u.faction_template,
                        ) || sensor.guard
                            && crate::faction::hostile_to_players(self.ctx, u.faction_template)
                    })
                    && !eventai::movement::returning_home(self.ctx, u.guid)
            })
            .map(|unit| aggro_target(self.ctx, unit, self.position_of(unit)))
            .collect()
    }
}

/// Why the idle pass leaves a creature alone.
#[derive(Clone, Copy)]
enum Rest {
    /// Ask again next time.
    Once,
    /// Until its leg or its stay ends, or a row of [`herd::watch`] changes.
    OnItsWay,
    /// Until such a row changes.
    Stands,
    /// Until such a row changes, or this leader of its group sets off.
    Behind(u64),
    /// Until such a row changes, its beat comes, or a viewer sees a creature that walked before.
    ForItsBeat,
}

/// Whether its script can make the creature follow a unit without an order in its movement rows.
/// `follow_target_at` asks the scripts for these only, and none of them gets a note while it stands.
fn follows_by_script(ctx: &ReducerContext, creature: &WorldEntity) -> bool {
    use crate::creatures::{darkshore_follow, kernobee, ouro, quest_releases, spirit_shade};
    matches!(
        creature.entry,
        spirit_shade::ENTRY
            | kernobee::ENTRY
            | kernobee::BOMB
            | darkshore_follow::KERLONIAN
            | darkshore_follow::THRESHWACKONATOR
            | darkshore_follow::RINGO
            | darkshore_follow::KINDAL
            | quest_releases::CAPTURED_BEAR
            | ouro::MOUND
    ) || super::angerforge::summoned(ctx, creature)
}

impl CtxWorld<'_> {
    fn read_idle(&self, guids: Vec<u64>, pass: Pass) -> Vec<IdleCreature> {
        // A no-threat spell can start flight without creating a combat reference.
        let fleeing: HashSet<_> = self
            .ctx
            .db
            .game_critter_escape()
            .by_flight()
            .filter((crate::time::now_ms(self.ctx) + 1)..)
            .map(|row| row.creature_guid)
            .collect();
        let now = crate::time::now_ms(self.ctx);
        let patrols = |c: &WorldEntity| match eventai::movement::intent_of(self.ctx, c) {
            Some(intent) if intent.idle_active => intent.idle == AuthoredIdleMovement::Patrol,
            _ => crate::creatures::patrol::has_route(self.ctx, c.guid),
        };
        let read = |guid: u64| {
            let c = crate::pass::unit(self.ctx, guid)?;
            if c.dead {
                herd::note(guid, pass, now..herd::UNTIL_CHANGED);
                return None;
            }
            if fleeing.contains(&guid)
                || c.is_player()
                || (c.entry == 11492 && crate::creatures::u2_d::channeling(self.ctx, c.guid))
            {
                return None;
            }
            let patrols = patrols(&c);
            let under_way = super::leg_in_flight(now as u32, c.leg_ends_ms);
            if pass == Pass::Patrol && (!patrols || under_way) {
                // `patrol` leaves a leg alone. A guardian's owner decides who writes its intent.
                if c.owner_guid == 0 {
                    let until = if patrols {
                        herd::end_of_leg(now, c.leg_ends_ms)
                    } else {
                        herd::UNTIL_CHANGED
                    };
                    herd::note(c.guid, Pass::Patrol, now..until);
                }
                return None;
            }
            Some(IdleCreature {
                guid: c.guid,
                at: self.point_of(&c),
                leg_ends_ms: c.leg_ends_ms,
                wp_target: c.wp_target,
                patrols,
            })
        };
        let waits = |guid: u64| {
            let waits = pass == Pass::Patrol && herd::has_nothing_to_do(guid, Pass::Patrol, now);
            waits.then(|| crate::pass::audit("a patrol that waits", || None, || read(guid)))
        };
        (guids.into_iter().filter(|&guid| waits(guid).is_none()))
            .filter_map(read)
            .collect()
    }

    /// `None` if the idle pass has work for the creature.
    fn rest(&self, tick: &TickContext, c: &IdleCreature, under_way: bool) -> Option<Rest> {
        let db = &self.ctx.db;
        let guid = c.guid;
        let scripted = db
            .game_creature_ai_movement_intent()
            .creature_guid()
            .find_shared(guid)
            .is_some()
            || db
                .game_creature_ai_returning_home()
                .creature_guid()
                .find_shared(guid)
                .is_some()
            || db
                .game_creature_script_follow()
                .creature_guid()
                .find_shared(guid)
                .is_some()
            || db
                .game_creature_distraction()
                .creature_guid()
                .find_shared(guid)
                .is_some();
        if scripted || (!under_way && self.follow_target_at(guid).is_some()) {
            return None;
        }
        let noted = |noted: bool| match noted {
            false => Rest::Once,
            true if under_way => Rest::OnItsWay,
            true => Rest::Stands,
        };
        if under_way && c.patrols {
            return Some(noted(true));
        }
        let spawn = self.idle_spawn(guid);
        let unit = crate::pass::unit(self.ctx, guid)?;
        // A deck moves its passenger without a write.
        let aboard = unit.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0;
        let plain = !aboard
            && !follows_by_script(self.ctx, &unit)
            && !crate::creatures::patrol::has_scripted_group(unit.entry, spawn.1.as_deref());
        if let Some((_, leader)) =
            crate::creatures::patrol::formation_at(self.ctx, &unit, spawn.1.as_deref())
        {
            // Only a leg of its leader gives it work, and only once its own is over.
            let now_micros = crate::time::now_ms(self.ctx) * 1000;
            let walks = |leader| {
                CreatureSpline::find(self.ctx, leader)
                    .is_some_and(|leg| leg.start_micros + u64::from(leg.dur_ms) * 1000 > now_micros)
            };
            return match leader {
                _ if under_way => Some(noted(plain)),
                Some(leader) if walks(leader) => None,
                Some(leader) if plain => Some(Rest::Behind(leader)),
                _ => Some(Rest::Once),
            };
        }
        let alone = under_way || plain && CreatureSpline::find(self.ctx, guid).is_none();
        let Some(home) = (!c.patrols).then(|| self.home_of(spawn)).flatten() else {
            return Some(noted(alone));
        };
        let from_home = |x: f32, y: f32| (home.at.x - x).powi(2) + (home.at.y - y).powi(2);
        let leash = crate::creatures::rest::home_leash_sq(home.wander_yd);
        let rests = from_home(c.at.x, c.at.y) <= leash;
        let stays = || {
            // A point between two points inside the circle can round to one just outside.
            let inside = |x: f32, y: f32| from_home(x, y) < leash * 0.98;
            !aboard
                && inside(c.at.x, c.at.y)
                && CreatureSpline::find(self.ctx, guid).is_none_or(|leg| {
                    let mut turns = leg.path.iter().flat_map(|path| path.points.iter());
                    inside(leg.dx, leg.dy) && turns.all(|point| inside(point.x, point.y))
                })
        };
        if rests && home.wanders && !under_way {
            if tick.idle_beat(guid) || c.leg_ends_ms != 0 && self.wander_between_senses(guid) {
                return None;
            }
            return Some(match alone && stays() {
                true => Rest::ForItsBeat,
                false => Rest::Once,
            });
        }
        rests.then(|| noted(alone && stays()))
    }
}

impl EngageSink for CtxWorld<'_> {
    fn npc_targets(&self, sensor: &Sensor) -> Vec<AggroTarget> {
        let radius =
            crate::creatures::ai::combat_active_radius(sensor.aggro_range.unwrap_or_default())
                + sensor.detect_range_mod.max(0.);
        let units = crate::helpers::area_candidates(
            self.ctx,
            sensor.map_id,
            sensor.instance_id,
            sensor.at.x,
            sensor.at.y,
            radius,
        );
        self.npc_candidates(sensor, &units)
    }

    fn escort_assists(&self, active: &Awake) -> Vec<(u64, Vec<u64>)> {
        use crate::creatures::assistance::{escort_enemies, escort_ranges};
        let escorts = escort_ranges(self.ctx, active);
        if escorts.is_empty() {
            return Vec::new();
        }
        let attacks = self.combat_rows.melee(self.ctx);
        escorts
            .into_iter()
            .map(|(guid, range)| (guid, escort_enemies(self.ctx, guid, range, &attacks)))
            .collect()
    }
    fn proximity_targets(&self, scope: &TickScope) -> Vec<AggroTarget> {
        let entities = self.ctx.db.game_world_entity();
        let now = crate::time::now_ms(self.ctx);
        let mut targets: Vec<_> = entities
            .by_entry()
            .filter(0u32)
            .shared()
            .filter(|e| {
                e.is_player()
                    && scope.covers(e.instance_id)
                    && e.detectable_at(now)
                    && !crate::native::cinematic_active(self.ctx, e.guid)
            })
            .map(|entity| aggro_target(self.ctx, &entity, self.position_of(&entity)))
            .collect();
        for controlled in entities
            .by_owner_guid()
            .filter(1u64..)
            .shared()
            .filter(|unit| scope.covers(unit.instance_id) && tick::is_proximity_companion(unit))
        {
            let Some(owner) = crate::pass::unit(self.ctx, controlled.owner_guid) else {
                continue;
            };
            if !tick::companion_enabled(&controlled, &owner) {
                continue;
            }
            let mut target = aggro_target(self.ctx, &controlled, self.position_of(&controlled));
            // Creature::GetAttackDistance uses the owner's level, but the pet's concealment and body.
            target.level = owner.level;
            targets.push(target);
        }
        targets
    }
    fn engage_additional(&mut self, creature: u64, targets: &[u64]) {
        // Opening aggro callbacks may already have ended the fight or switched the victim.
        let Some(attack) = self
            .ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(creature)
        else {
            return;
        };
        let Some(actor) = crate::pass::unit(self.ctx, creature).filter(|c| !c.dead) else {
            return;
        };
        let listed: HashSet<_> = self
            .ctx
            .db
            .game_threat()
            .by_creature()
            .filter(&creature)
            .map(|row| row.source_guid)
            .collect();
        // The first pull may have only a melee row. Preserve the victim in a zero-threat tie.
        for guid in std::iter::once(attack.target_guid).chain(targets.iter().copied()) {
            if listed.contains(&guid)
                || !crate::pass::unit(self.ctx, guid).is_some_and(|unit| {
                    !unit.dead
                        && crate::helpers::in_same_partition(&unit, actor.map_id, actor.instance_id)
                })
            {
                continue;
            }
            self.combat_rows.forget();
            crate::threat::engage_without_threat(self.ctx, creature, guid);
        }
    }
    fn sight_guard(&mut self, caller: u64, target: u64) {
        self.combat_rows.forget();
        crate::creatures::guard_posts::sight(self.ctx, caller, target);
    }
    fn sensing_creatures(&self, active: &Awake) -> Vec<Sensor> {
        self.sensing_for_targets(active, false)
    }
    fn sensing_for_targets(&self, active: &Awake, npc_only: bool) -> Vec<Sensor> {
        let melee = self.ctx.db.game_melee_attack();
        let templates = self.ctx.db.game_creature_template();
        let mut by_entry = FxHashMap::default();
        let mut dungeons = FxHashMap::default();
        let mut faction_flags = FxHashMap::default();
        (active.guids().into_iter())
            .filter_map(|guid| crate::pass::unit(self.ctx, guid))
            .filter(|c| !c.is_player() && !c.dead && c.owner_guid == 0)
            .filter(|c| c.entry != crate::creatures::spirit_shade::ENTRY)
            .filter(|c| !crate::creatures::blackwing::ignores_sight(self.ctx, c))
            .filter(|c| !crate::creatures::aq_actors::manages_target(self.ctx, c))
            .filter_map(|c| {
                let template = by_entry
                    .entry(c.entry)
                    .or_insert_with(|| templates.entry().find_shared(c.entry))
                    .as_ref();
                let guard_range = template
                    .filter(|t| t.calls_guards)
                    .map(|t| t.detection_range());
                let guard =
                    template.is_some_and(|t| t.traits & constants::creature_traits::GUARD_AI != 0);
                let flags = *faction_flags.entry(c.faction_template).or_insert_with(|| {
                    use crate::game_faction_template;
                    self.ctx
                        .db
                        .game_faction_template()
                        .id()
                        .find(c.faction_template)
                        .map_or(0, |f| f.flags)
                });
                let can_assist = crate::creatures::assistance::can_assist_players(
                    template.map_or(0, |t| t.extra_flags),
                    flags,
                );
                let aggro_range = template
                    .filter(|t| {
                        t.attacks_on_sight()
                            && t.traits & constants::creature_traits::NO_PROXIMITY == 0
                    })
                    .map(|t| t.detection_range());
                if npc_only && !super::notices_npcs(guard, can_assist, aggro_range) {
                    return None;
                }
                let victim = melee
                    .attacker_guid()
                    .find(c.guid)
                    .map(|row| row.target_guid);
                let dungeon = *dungeons
                    .entry(c.map_id)
                    .or_insert_with(|| crate::instance::dungeon_row(self.ctx, c.map_id).is_some());
                if template.is_some_and(|t| t.creature_type == crate::spell::CRITTER_TYPE)
                    && eventai::mobility::ordinary_critter(self.ctx, c.guid)
                {
                    return None;
                }
                let notices_additional = super::notices_additional(
                    dungeon,
                    guard,
                    c.has_trait(constants::creature_traits::NO_LEASH_EVADE),
                );
                if victim.is_some() && (guard || (!notices_additional && guard_range.is_none())) {
                    return None;
                }
                let at = self.position_of(&c);
                let (detect_range_mod, detect_bonus) = crate::modifiers::detection(
                    crate::modifiers::aura_amounts(self.ctx, c.guid),
                    c.level,
                );
                Some(Sensor {
                    guard_range,
                    can_assist,
                    entry: c.entry,
                    victim,
                    notices_additional,
                    guid: c.guid,
                    at: Point {
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                    orientation: at.orientation,
                    level: c.level,
                    faction_template: c.faction_template,
                    map_id: c.map_id,
                    instance_id: c.instance_id,
                    unit_flags: c.unit_flags,
                    guard,
                    inhabit_type: template.map_or(3, |t| t.inhabit_type),
                    can_alert: template.is_some_and(|t| !t.civilian && t.attacks_on_sight()),
                    flying: template
                        .is_some_and(|t| t.traits & constants::creature_traits::CAN_FLY != 0),
                    pvp_only: c.has_trait(constants::creature_traits::PVP_PROXIMITY_ONLY),
                    aggro_range,
                    detect_range_mod,
                    detect_bonus,
                    cannot_act: cannot_initiate(
                        c.unit_flags,
                        crate::spell::feigns_death(self.ctx, c.guid),
                    ) || crate::spell::is_action_blocked(self.ctx, c.guid),
                    react_state: eventai::mobility::scripted_react_state(self.ctx, c.guid),
                })
            })
            .collect()
    }
    fn valid_guard_target(&self, sensor: &Sensor, target: &AggroTarget) -> bool {
        crate::pass::unit(self.ctx, sensor.guid)
            .zip(crate::pass::unit(self.ctx, target.guid))
            .is_some_and(|(guard, enemy)| {
                crate::combat::valid_attack_target(self.ctx, &guard, &enemy)
            })
    }
    fn hostile_to_players(&self, target: &AggroTarget) -> bool {
        crate::faction::hostile_to_players(self.ctx, target.faction_template)
    }
    fn sight_reaction(&self, sensor: &Sensor, guid: u64, _faction: u32) -> crate::combat::Relation {
        crate::pass::unit(self.ctx, sensor.guid)
            .zip(crate::pass::unit(self.ctx, guid))
            .map_or(crate::combat::Relation::Neutral, |(actor, target)| {
                crate::faction::creature_reaction(self.ctx, &actor, &target)
            })
    }
    fn attack_victim(&self, attacker: u64) -> Option<(u64, u32, u32)> {
        let attack = self
            .ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(attacker)?;
        let victim = crate::pass::unit(self.ctx, attack.target_guid)?;
        (!victim.dead).then_some((victim.guid, victim.faction_template, victim.npc_flags))
    }
    fn accessible(&self, sensor: &Sensor, at: Point) -> bool {
        crate::creatures::habitat::accessible(
            self.ctx,
            sensor.map_id,
            sensor.inhabit_type,
            at.x,
            at.y,
            Some(at.z),
        )
    }
    fn forced_friendly(&self, creature: u64, target: u64) -> bool {
        crate::pass::unit(self.ctx, creature)
            .zip(crate::pass::unit(self.ctx, target))
            .is_some_and(|(actor, victim)| {
                crate::reputation::ashbringer::reaction(self.ctx, &actor, &victim)
                    .is_some_and(|rank| rank >= 4)
            })
    }
    fn line_of_sight(&self, looker: u64, eye: Option<Point>, target: u64, at: Point) -> bool {
        crate::pass::unit(self.ctx, looker).is_none_or(|c| {
            let eye = eye.unwrap_or_else(|| self.point_of(&c));
            crate::nav::unit_los(
                self.ctx,
                &c,
                (eye.x, eye.y, eye.z),
                target,
                (at.x, at.y, at.z),
            )
        })
    }
    fn in_stoneform(&self, creature: u64) -> bool {
        super::gargoyle::in_stoneform(self.ctx, creature)
    }
    fn feigns_death(&self, player: u64) -> bool {
        crate::spell::feigns_death(self.ctx, player)
    }
    fn can_wake_gargoyle(&self, player: u64) -> bool {
        super::gargoyle::can_wake(self.ctx, player)
    }
    fn can_spawn_ouro(&self, player: u64) -> bool {
        !crate::auth::is_game_master(self.ctx, player)
    }
    fn queue_mound_player(&mut self, mound: u64, player: u64) {
        crate::creatures::ouro::queue_player(self.ctx, mound, player);
    }
    fn spawn_ouro(&mut self, spawner: u64) {
        self.combat_rows.forget();
        crate::creatures::ouro::spawn(self.ctx, spawner);
    }
    fn sensor_radius(&self, creature: u64) -> f32 {
        crate::pass::unit(self.ctx, creature).map_or(0.0, |unit| {
            crate::combat::reach::bounding_radius(self.ctx, &unit)
        })
    }
    fn alert(&mut self, creature: u64, invoker: u64, target: Point) {
        if !self.movement_blocked(creature) {
            // The stealth alert can run EventAI actions that change combat.
            self.combat_rows.forget();
            distraction::alert(self.ctx, creature, invoker, (target.x, target.y, target.z));
        }
    }
    fn engage(&mut self, creature: u64, victim: u64, pull: Pull) {
        self.combat_rows.forget();
        if crate::combat::arm_creature_engagement(
            self.ctx,
            creature,
            victim,
            pull == Pull::Assisted,
        ) && pull == Pull::Noticed
        {
            crate::creatures::alterac_command::noticed(self.ctx, creature, victim);
        }
    }
    fn engagements(&self) -> Vec<Engagement> {
        let mut engagements: Vec<Engagement> = self
            .combat_rows
            .melee(self.ctx)
            .iter()
            .filter_map(|a| {
                let attacker = crate::pass::unit(self.ctx, a.attacker_guid);
                let instance_id = attacker.as_ref().map(|e| e.instance_id).or_else(|| {
                    crate::pass::unit(self.ctx, a.target_guid).map(|e| e.instance_id)
                })?;
                Some(Engagement {
                    attacker: a.attacker_guid,
                    victim: a.target_guid,
                    instance_id,
                    player_never_swung: a.last_swing_ms == 0
                        && a.last_offhand_swing_ms == 0
                        && attacker.is_some_and(|e| e.is_player()),
                })
            })
            .collect();
        let members = self
            .combat_rows
            .threat(self.ctx)
            .iter()
            .filter_map(|threat| {
                let creature = crate::pass::unit(self.ctx, threat.creature_guid)?;
                let source = crate::pass::unit(self.ctx, threat.source_guid)?;
                (!creature.is_player()
                    && !creature.dead
                    && !source.dead
                    && creature.map_id == source.map_id
                    && creature.instance_id == source.instance_id)
                    .then_some(Engagement {
                        attacker: creature.guid,
                        victim: source.guid,
                        instance_id: creature.instance_id,
                        player_never_swung: false,
                    })
            })
            .collect::<Vec<_>>();
        engagements.extend(members);
        engagements
    }
    fn enter_combat(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::combat::enter_combat(self.ctx, guid);
    }
    fn flagged_in_combat(&self, candidates: &[u64]) -> Vec<Combatant> {
        let now = crate::time::now_ms(self.ctx);
        let entities = self.ctx.db.game_world_entity();
        let escapes = self.ctx.db.game_critter_escape();
        candidates
            .iter()
            .filter_map(|guid| entities.guid().find(guid))
            .filter(|e| e.unit_flags & constants::unit_flags::IN_COMBAT != 0)
            .filter(|e| e.is_player() || escapes.creature_guid().find(e.guid).is_none())
            .filter(|e| {
                e.combat_until_ms > now || !crate::combat::regeneration::holds_combat(self.ctx, e)
            })
            .map(|e| Combatant {
                guid: e.guid,
                combat_until_ms: e.combat_until_ms,
            })
            .collect()
    }
    fn leave_combat(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::creatures::eventai::reset_engagement(self.ctx, guid);
        let entities = self.ctx.db.game_world_entity();
        if let Some(mut e) = entities.guid().find(guid) {
            e.unit_flags &= !constants::unit_flags::IN_COMBAT;
            let e = e.update(self.ctx);
            crate::creatures::eventai_on_left_combat(self.ctx, &e);
        }
    }
}

impl RegenSink for CtxWorld<'_> {
    fn recovering(&self, flagged: &[u64]) -> Vec<Recovering> {
        let flagged: HashSet<_> = flagged.iter().copied().collect();
        let melee = self.ctx.db.game_melee_attack();
        self.ctx
            .db
            .game_world_entity()
            .by_regeneration_pending()
            .filter(true)
            .filter(|e| !e.is_player())
            .map(|e| Recovering {
                guid: e.guid,
                health: e.health,
                max_health: e.max_health,
                power: e.power,
                max_power: e.max_power,
                in_combat: melee.attacker_guid().find(e.guid).map_or_else(
                    || {
                        flagged.contains(&e.guid)
                            || melee.by_target().filter(e.guid).next().is_some()
                    },
                    |attack| !attack.unreachable_evade(crate::time::now_ms(self.ctx)),
                ),
            })
            .collect()
    }
    fn healed_to(&self, u: &Recovering) -> u32 {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(u.guid)
            .map_or(u.health, |e| {
                let health_per_five = crate::items::equipped_stat_bonus(
                    self.ctx,
                    e.guid,
                    crate::items::EquipStat::HealthPerFive,
                );
                crate::combat::regen_entity_health(&e, health_per_five, self.regen_window)
            })
    }
    fn combat_healed_to(&self, u: &Recovering) -> Option<u32> {
        let e = self.ctx.db.game_world_entity().guid().find(u.guid)?;
        let pct =
            u32::try_from(crate::modifiers::combat_health_regen_pct(self.ctx, u.guid)).unwrap_or(0);
        let health_per_five = crate::items::equipped_stat_bonus(
            self.ctx,
            e.guid,
            crate::items::EquipStat::HealthPerFive,
        );
        (pct > 0 || health_per_five != 0).then(|| {
            crate::combat::regen_entity_health_in_combat(
                &e,
                pct,
                health_per_five,
                self.regen_window,
            )
        })
    }
    fn powered_to(&self, u: &Recovering) -> u32 {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(u.guid)
            .map_or(u.power, |e| {
                if e.entry == 14862 && !u.in_combat {
                    return 0;
                }
                if e.power_type() != lyracore_shared::packing::power_type::MANA {
                    let regen_rate =
                        crate::modifiers::power_regen_rate(self.ctx, e.guid, e.power_type());
                    return crate::combat::regen_entity_power(&e, u.in_combat, regen_rate);
                }
                if e.power >= e.max_power || self.regen_window.creature_regenerations() == 0 {
                    return e.power;
                }
                let regen = if u.in_combat || e.has_character_owner() {
                    crate::combat::CreatureManaRegen::Fighting {
                        per_regeneration: crate::combat::creature_mana_per_regeneration(
                            self.ctx, &e,
                        ),
                        roll: self.ctx.random(),
                    }
                } else {
                    crate::combat::CreatureManaRegen::Resting
                };
                crate::combat::regen_creature_mana(&e, regen, self.regen_window)
            })
    }
    fn restore(&mut self, guid: u64, health: Option<u32>, power: Option<u32>) {
        let entities = self.ctx.db.game_world_entity();
        // Re-read the live row so regeneration cannot restore a stale position.
        let Some(mut live) = entities.guid().find(guid) else {
            return;
        };
        let (next_health, next_power) =
            (health.unwrap_or(live.health), power.unwrap_or(live.power));
        if (next_health, next_power) == (live.health, live.power) {
            return;
        }
        live.health = next_health;
        live.power = next_power;
        live.update(self.ctx);
    }
}

impl CtxWorld<'_> {
    fn entry_of(&self, guid: u64) -> Option<u32> {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .map(|c| c.entry)
    }
}

impl CastSink for CtxWorld<'_> {
    fn casters(&self, scope: &TickScope) -> Vec<Caster> {
        let entities = self.ctx.db.game_world_entity();
        self.combat_rows
            .melee(self.ctx)
            .iter()
            .filter(|row| !row.unreachable_evade(crate::time::now_ms(self.ctx)))
            .filter_map(|row| {
                let c = tick::movable_creature(self.ctx, row.attacker_guid, scope)?;
                // A Character's pet or charm casts from its bar and its autocast spells instead.
                if crate::creatures::pet_power::is_character_pet(&c)
                    || crate::creatures::regional_ai::holds_attacks(self.ctx, &c)
                    || crate::creatures::aq_actors::holds(self.ctx, &c)
                    || crate::spell::charm::is_character_charm(&c)
                {
                    return None;
                }
                let guid = c.guid;
                let casting = crate::spell::is_non_melee_spell_casting(self.ctx, guid);
                Some(Caster {
                    guid,
                    victim: row.target_guid,
                    victim_at: entities
                        .guid()
                        .find(row.target_guid)
                        .map(|t| self.point_of(&t)),
                    level: c.level as u8,
                    health: c.health,
                    max_health: c.max_health,
                    cannot_act: crate::spell::is_action_blocked(self.ctx, guid),
                    casting,
                })
            })
            .collect()
    }
    fn rotation_of(&self, guid: u64) -> Vec<SpellOption> {
        if eventai::authored_combat(self.ctx, guid).casting {
            return Vec::new();
        }
        self.entry_of(guid).map_or(Vec::new(), |entry| {
            self.ctx
                .db
                .game_creature_spell()
                .by_entry()
                .filter(&entry)
                .map(|r| SpellOption {
                    spell_id: r.spell_id,
                    when: CastWhen::of(r.condition, r.condition_value),
                    priority: r.priority,
                    authored: r.id,
                })
                .collect()
        })
    }
    fn lone_spell(&self, guid: u64) -> Option<u32> {
        if eventai::authored_combat(self.ctx, guid).casting {
            return None;
        }
        self.ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(self.entry_of(guid)?)
            .map(|c| c.spell_id)
    }
    fn carries(&self, guid: u64, spell_id: u32) -> bool {
        crate::spell::has_aura(self.ctx, guid, spell_id)
    }
    fn begin_cast(&mut self, caster: &Caster, spell_id: u32, target: u64) -> bool {
        self.combat_rows.forget();
        crate::spell::begin_cast(
            self.ctx,
            &crate::spell::CastRequest::new(caster.guid, spell_id, caster.level, target),
            crate::spell::CreatureSpellCasterAdmission::Living,
        )
        .is_ok()
    }
}

/// An authored run or walk default wins; otherwise vmangos `SetWalk(!ALWAYS_RUN)` at spawn and in
/// the random and cyclic movement generators runs a CREATURE_FLAG_EXTRA_ALWAYS_RUN creature.
fn idle_gait_for(walking: Option<AuthoredWalkingMode>, always_run: bool, default: Gait) -> Gait {
    match walking {
        Some(AuthoredWalkingMode::RunByDefault) => Gait::Run,
        Some(AuthoredWalkingMode::WalkByDefault) => Gait::Walk,
        _ if always_run => Gait::Run,
        _ => default,
    }
}

pub(in crate::creatures) fn runs_when_idle(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    idle_gait_for(
        eventai::movement::intent_of(ctx, unit).map(|row| row.walking),
        unit.has_trait(constants::creature_traits::ALWAYS_RUN),
        Gait::Walk,
    ) == Gait::Run
}

// Unit::SetWalk changes the default gait independently of an individual spline.
pub(in crate::creatures) fn set_chase_mode(ctx: &ReducerContext, guid: u64, chasing: bool) {
    use lyracore_shared::movement_flags::WALK_MODE;
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let walking = !chasing && unit.owner_guid == 0 && !runs_when_idle(ctx, &unit);
    if (unit.movement_flags & WALK_MODE != 0) != walking {
        unit.movement_flags ^= WALK_MODE;
        unit.update(ctx);
        crate::native::charm::walk_mode(ctx, guid, walking);
    }
}

fn list_slot(row: &CreatureSpellListSlot) -> ListSlot {
    ListSlot {
        spell_id: row.spell_id,
        script_id: row.script_id,
        range_index: row.range_index,
        probability: row.probability,
        target: SlotTarget::of(row.cast_target, row.target_param_1, row.target_param_2),
        cast_flags: row.cast_flags,
        initial_ms: (row.initial_min_ms, row.initial_max_ms),
        repeat_ms: (row.repeat_min_ms, row.repeat_max_ms),
    }
}

/// vmangos `SpellEntry::IsTargetInRange`. A self-only spell can reach through a trigger.
enum SpellReach {
    Anywhere,
    Radius(f32),
    Melee,
    Yards(std::ops::Range<f32>),
    Triggers(Vec<SpellReach>),
}

impl SpellReach {
    fn of(index: u32, max_yd: u32) -> Self {
        // Build 5875 SpellRange.dbc. Index 0 denotes a legacy slot or a triggered spell
        // for which the spell catalogue supplies only the maximum.
        match (index, max_yd) {
            (2, _) | (0, 5) => Self::Melee,
            (13, _) | (0, 50_000) => Self::Anywhere,
            _ => {
                let min_yd = match index {
                    54 => 5.0,
                    74 | 94 | 95 | 114 => 8.0,
                    8..=10 | 38 => 10.0,
                    136 => 30.0,
                    _ => 0.0,
                };
                Self::Yards(min_yd..max_yd as f32)
            }
        }
    }

    // Walk each trigger once, including in cycles. An effect radius takes precedence
    // over all triggers on the same spell, regardless of effect order.
    fn self_only(
        spell_id: u32,
        max_range: impl Fn(u32) -> Option<u32>,
        effects: impl Fn(u32) -> Vec<(u8, f32, u32)>,
    ) -> Self {
        let mut pending = vec![spell_id];
        let mut seen = HashSet::new();
        let mut reaches = Vec::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if id != spell_id {
                match max_range(id) {
                    None => continue,
                    Some(0) => {}
                    Some(max) => {
                        reaches.push(Self::of(0, max));
                        continue;
                    }
                }
            }
            let effects = effects(id);
            if let Some(&(_, radius, _)) = effects
                .iter()
                .filter(|(_, radius, _)| *radius > 0.0)
                .min_by_key(|(index, _, _)| *index)
            {
                reaches.push(Self::Radius(radius));
            } else {
                pending.extend(
                    effects
                        .into_iter()
                        .map(|(_, _, id)| id)
                        .filter(|&id| id != 0),
                );
            }
        }
        Self::Triggers(reaches)
    }

    fn includes(&self, distance_yd: f32, caster: &MeleeBody, target: &MeleeBody) -> bool {
        match self {
            Self::Anywhere => true,
            Self::Radius(radius) => distance_yd <= *radius,
            Self::Melee => {
                // CanReachWithMeleeSpellAttack ignores the auto-attack height limit.
                let reach = crate::combat::reach::melee_reach_yd(caster, target);
                let (dx, dy) = (caster.x - target.x, caster.y - target.y);
                dx * dx + dy * dy < reach * reach
            }
            Self::Yards(range) => range.contains(&distance_yd),
            Self::Triggers(spells) => spells
                .iter()
                .any(|spell| spell.includes(distance_yd, caster, target)),
        }
    }
}

// SpellAuras.cpp sets AURA_STATE_FROZEN for Frost stuns and roots. Stuns already
// satisfy cannot_react, so only the Frost root adds a candidate.
fn frozen_root(kind: u8, mechanic: i32, school: impl FnOnce() -> u8) -> bool {
    const FROST: u8 = 1 << 4;
    kind == crate::spell::A_CONTROL && mechanic == crate::spell::M_ROOT && school() & FROST != 0
}

pub(in crate::creatures) fn selectable_for_attack(flags: u32) -> bool {
    use constants::unit_flags::{NOT_ATTACKABLE_1, NOT_SELECTABLE, SPAWNING, TAXI_FLIGHT};
    const NON_ATTACKABLE_2: u32 = 0x0001_0000;
    flags & (SPAWNING | NOT_ATTACKABLE_1 | NON_ATTACKABLE_2 | TAXI_FLIGHT | NOT_SELECTABLE) == 0
}

impl CtxWorld<'_> {
    fn spell_reach(&self, slot: &ListSlot) -> SpellReach {
        let max_yd = self.list_spell_range_yd(slot.spell_id);
        if max_yd != 0 {
            return SpellReach::of(slot.range_index, max_yd);
        }

        SpellReach::self_only(
            slot.spell_id,
            |id| {
                self.ctx
                    .db
                    .game_spell()
                    .spell_id()
                    .find(id)
                    .map(|spell| spell.range_yd)
            },
            |id| {
                self.ctx
                    .db
                    .game_spell_effect()
                    .by_spell()
                    .filter(&id)
                    .map(|effect| (effect.effect_index, effect.radius_yd, effect.trigger_spell))
                    .collect()
            },
        )
    }

    /// `unit` as `caster` sees it.
    fn list_unit(
        &self,
        caster: &WorldEntity,
        victim: u64,
        unit: &WorldEntity,
        distance_yd: f32,
        reach: Option<&SpellReach>,
    ) -> ListUnit {
        let ctx = self.ctx;
        let (caster_body, unit_body) = (self.melee_body(caster), self.melee_body(unit));
        let in_melee_reach = in_melee_reach(&caster_body, &unit_body);
        // vmangos `WorldObject::GetCombatDistance`.
        let combat_distance_yd =
            (distance_yd - caster_body.combat_reach - unit_body.combat_reach).max(0.0);
        let selectable = unit.unit_flags & constants::unit_flags::NOT_SELECTABLE == 0;
        // A creature that took its victim by aggro has a melee row and, until hurt, no threat row.
        let fights_victim = victim != 0
            && (ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(unit.guid)
                .is_some_and(|attack| attack.target_guid == victim)
                || ctx
                    .db
                    .game_threat()
                    .by_creature()
                    .filter(&unit.guid)
                    .any(|threat| threat.source_guid == victim));
        let stance = match crate::combat::relation(ctx, caster, unit) {
            crate::combat::Relation::Hostile => Stance::Hostile,
            crate::combat::Relation::Neutral => Stance::Neutral,
            crate::combat::Relation::Friendly | crate::combat::Relation::SelfUnit => {
                Stance::Friendly
            }
        };
        ListUnit {
            guid: unit.guid,
            entry: unit.entry,
            dead: unit.dead,
            combat_distance_yd,
            stance,
            is_character: unit.is_player(),
            is_game_master: unit.godmode,
            is_totem: !unit.is_player() && crate::combat::is_totem(ctx, unit),
            is_pet: !unit.is_player()
                && is_pet(unit.guid, unit.owner_guid, || {
                    crate::creatures::guardian::is_guardian(ctx, unit.guid)
                }),
            power_type: unit.power_type(),
            distance_yd,
            in_melee_reach,
            in_spell_range: unit.guid == caster.guid
                || reach.is_none_or(|spell| {
                    spell.includes(combat_distance_yd, &caster_body, &unit_body)
                }),
            in_combat: unit.unit_flags & constants::unit_flags::IN_COMBAT != 0
                || crate::combat::is_engaged(ctx, unit.guid),
            selectable,
            attackable: !unit.dead
                && selectable_for_attack(unit.unit_flags)
                && stance != Stance::Friendly,
            missing_health_pct: missing_health_pct(unit.health, unit.max_health),
            controlled: reach.is_none()
                && (crate::spell::cannot_react(ctx, unit.guid)
                    || crate::spell::charm::runs_pet_ai(ctx, unit)
                    || crate::spell::auras_on(ctx, unit.guid).any(|aura| {
                        frozen_root(aura.eff_kind, aura.eff_p0, || {
                            crate::spell::spell_school_mask(ctx, aura.spell_id)
                        })
                    })),
            fights_victim,
        }
    }

    /// vmangos `CF_TARGET_UNREACHABLE`: chasing a victim it is rooted from or has no path to.
    fn chase_cannot_reach(&self, creature_guid: u64) -> bool {
        let state = self
            .ctx
            .db
            .game_creature_spell_list_state()
            .creature_guid()
            .find(creature_guid);
        if state.as_ref().is_some_and(|state| state.holds_position) {
            return false;
        }
        let found_no_path =
            state.is_some_and(|state| state.failed_path(crate::time::now_ms(self.ctx)));
        found_no_path || crate::spell::is_rooted(self.ctx, creature_guid)
    }
}

// SpellMgr::IsDismountSpell checks the original aura type, not a generic
// dispel-mechanic effect. The importer stores the polarity flag above the low byte.
fn dismounts(effect: &crate::SpellEffect) -> bool {
    const MECHANIC_IMMUNITY: i32 = 77;
    const MOUNT: i32 = 21;
    effect.kind == lyracore_shared::spell::taxonomy::A_IMMUNITY
        && effect.p1 & 0xff == MECHANIC_IMMUNITY
        && effect.p0 == MOUNT
}

/// vmangos `SpellEntry::IsTargetPowerTypeValid`: a spell whose every effect burns, drains or leeches
/// a power the target lacks has nothing to do.
fn target_power_type_valid(effects: &[crate::SpellEffect], target_power: u8) -> bool {
    use lyracore_shared::packing::power_type::{HAPPINESS, MANA};
    use lyracore_shared::spell::taxonomy::{
        A_PERIODIC_ENERGIZE, E_DRAIN_HAPPINESS, E_DRAIN_MANA, E_POWER_BURN, E_SCRIPTED,
        P_POWER_TYPE,
    };
    const POWER_BURN_MANA: i32 = 162;
    effects.is_empty()
        || effects.iter().any(|effect| {
            let needs = match effect.kind {
                E_DRAIN_MANA => i32::from(MANA),
                E_DRAIN_HAPPINESS => i32::from(HAPPINESS),
                E_POWER_BURN => effect.p0,
                E_SCRIPTED if effect.p0_kind == P_POWER_TYPE => effect.p0,
                // Negative p1 denotes periodic leech. Burn retains the source aura id.
                A_PERIODIC_ENERGIZE if effect.p1 < 0 || effect.p1 == POWER_BURN_MANA => effect.p0,
                _ => return true,
            };
            needs == i32::from(target_power)
        })
}

/// The checks vmangos `Creature::TryToCast` makes unless the cast carries `CF_FORCE_CAST`.
pub(crate) fn unforced_cast_refused(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    spell_id: u32,
) -> bool {
    check_unforced_cast(ctx, caster, target, spell_id).is_err()
}

fn check_unforced_cast(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    spell_id: u32,
) -> Result<(), SlotRefusal> {
    if CreatureSpline::find(ctx, caster.guid).is_some_and(|leg| leg.run && leg.back_off_from != 0)
        && !crate::spell::is_movement_blocked(ctx, caster.guid)
    {
        return Err(SlotRefusal::Distancing);
    }
    let Ok(spell) = crate::spell::LoadedSpell::load(ctx, spell_id) else {
        return Ok(());
    };
    let (hdr, effects) = (&spell.header, spell.effects.as_slice());
    let immune = target.guid != caster.guid
        && crate::spell::spell_is_harmful(hdr, effects)
        && crate::spell::school_refuses_spell(ctx, caster.guid, target, hdr, true);
    // A charm would take the only unit the caster fights.
    let charms_its_only_enemy = effects.iter().any(crate::spell::charm::is_charm_effect)
        && crate::threat::threat_list_len(ctx, caster.guid) == 1;
    if immune
        || (!crate::spell::cast::is_area_effect(effects)
            && !target_power_type_valid(effects, target.power_type()))
        || (target.mount_display_id == 0 && effects.iter().any(dismounts))
        || charms_its_only_enemy
        || effects.iter().any(|effect| {
            effect.kind == E_SUMMON_GUARDIANS
                && u32::try_from(effect.p0).is_ok_and(|entry| {
                    crate::creatures::guardian::has_guardian(ctx, caster.guid, entry)
                })
        })
    {
        Err(SlotRefusal::Refused)
    } else {
        Ok(())
    }
}

fn missing_health_pct(health: u32, max_health: u32) -> u32 {
    if max_health == 0 {
        return 0;
    }
    100u64.saturating_sub(u64::from(health) * 100 / u64::from(max_health)) as u32
}

pub(in crate::creatures) fn wake_list(ctx: &ReducerContext, actor: u64) {
    let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(actor) else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(actor) else {
        return;
    };
    let now = crate::time::now_ms(ctx);
    let mut world = CtxWorld::between_ticks(ctx);
    let mut casters = world.list_casters(&TickScope::Only(unit.instance_id), now, &[attack]);
    // Named encounter AI has its own UpdateAI cadence.
    casters.retain(|caster| caster.named.is_none());
    super::spell_list::run_casters(&mut world, casters, now);
}

impl CtxWorld<'_> {
    fn list_casters(
        &self,
        scope: &TickScope,
        now_ms: u64,
        attacks: &[MeleeAttack],
    ) -> Vec<ListCaster> {
        let states = self.ctx.db.game_creature_spell_list_state();
        attacks
            .iter()
            .filter(|row| !row.unreachable_evade(now_ms))
            .filter_map(|row| {
                let c = tick::movable_creature(self.ctx, row.attacker_guid, scope)?;
                if crate::instance::molten_core::core_hound::feigning(&c)
                    || crate::creatures::obsidion::holds_attacks(self.ctx, &c)
                    || crate::creatures::regional_ai::holds_attacks(self.ctx, &c)
                    || crate::creatures::aq_actors::holds(self.ctx, &c)
                    || crate::encounter::dungeons::maraudon::hidden(&c)
                    || crate::encounter::dungeons::scholomance::paused(&c)
                    || crate::creatures::renataki::hidden(&c)
                    || crate::creatures::stratholme_named::anastari::hidden(&c)
                {
                    return None;
                }
                if crate::creatures::bat_rider::rider(&c) {
                    return None;
                }
                let state = states.creature_guid().find(c.guid);
                if state.as_ref().is_some_and(|s| s.next_pass_ms > now_ms)
                    && !self
                        .legs
                        .borrow()
                        .as_ref()
                        .is_some_and(|legs| legs.finished_distancing.contains(&c.guid))
                {
                    return None;
                }
                let mut named = super::spell_list::named::Named::for_entry(
                    c.entry,
                    c.health,
                    c.max_health,
                    || {
                        let Some(victim) =
                            self.ctx.db.game_world_entity().guid().find(row.target_guid)
                        else {
                            return f32::INFINITY;
                        };
                        let from = self.position_of(&c);
                        let to = self.position_of(&victim);
                        let squared = if matches!(c.entry, 11487 | 14324) {
                            from.dist_2d_sq(&to)
                        } else {
                            from.dist_sq(&to)
                        };
                        squared.sqrt()
                            - crate::combat::reach::bounding_radius(self.ctx, &c)
                            - crate::combat::reach::bounding_radius(self.ctx, &victim)
                    },
                );
                if (c.entry == 14720 && !crate::creatures::silithus::war_leader(self.ctx, &c))
                    || (matches!(c.entry, 15324 | 15335) && !super::aq_trash::scripted(&c))
                    || (c.entry == 9502 && (c.map_id != 230 || c.instance_id == 0))
                    || (c.entry == super::angerforge::ENTRY && !super::angerforge::boss(&c))
                    || (c.entry == 13282 && (c.map_id != 349 || c.instance_id == 0))
                    || (matches!(c.entry, 10503 | 11439) && (c.map_id != 289 || c.instance_id == 0))
                    || (matches!(c.entry, 11489 | 11492 | 14324 | 14502 | 14506)
                        && (c.map_id != 429 || c.instance_id == 0))
                {
                    named = None;
                }
                if c.entry == crate::creatures::ahnqiraj::MOAM {
                    named = named.filter(|_| crate::creatures::ahnqiraj::moam(&c));
                }
                if matches!(
                    c.entry,
                    crate::creatures::ahnqiraj::MOAM | 11487 | 14324 | 14862 | super::lorik::ENTRY
                ) {
                    if let Some(moam) = &mut named {
                        moam.mana = c.power;
                        moam.max_mana = c.max_power;
                    }
                }
                if let Some(surger) = named.as_mut().filter(|_| c.entry == 12101) {
                    surger.stunned = crate::spell::holds_stun_aura(self.ctx, c.guid);
                }
                let list_id = spell_list::list_of(self.ctx, &c, state.as_ref(), named.is_some())?;
                let (slots, named) = if list_id == 0 {
                    if row.target_guid == 0 {
                        return None;
                    }
                    (Vec::new(), named)
                } else {
                    let slots: Vec<_> = spell_list::slots_of(self.ctx, list_id)
                        .iter()
                        .map(list_slot)
                        .collect();
                    if slots.is_empty() {
                        return None;
                    }
                    (slots, None)
                };
                Some(ListCaster {
                    guid: c.guid,
                    list_id,
                    named,
                    victim: row.target_guid,
                    fleeing: row.routing(now_ms as u32)
                        || crate::spell::fear_source(self.ctx, c.guid).is_some(),
                    timers: state.map(|state| ListTimers {
                        next_pass_ms: state.next_pass_ms,
                        ready_ms: state.slot_ready_ms,
                        main_attempted: false,
                        holds_position: state.holds_position,
                        cast_spell_id: state.cast_spell_id,
                        cast_ends_ms: state.cast_ends_ms,
                    }),
                    slots,
                })
            })
            .collect()
    }
}

impl SpellListSink for CtxWorld<'_> {
    fn arcing_remaining(&self, guid: u64) -> u32 {
        use crate::game_creature_ai_state;
        self.ctx
            .db
            .game_creature_ai_state()
            .creature_guid()
            .find(guid)
            .map_or(0, |s| s.arcing_remaining_ms)
    }
    fn alterac_special(&mut self, guid: u64, now: u64, initial_whirlwind: Option<u64>) -> u64 {
        self.combat_rows.forget();
        crate::creatures::alterac_command::special(self.ctx, guid, now, initial_whirlwind)
    }
    fn arena_invoke(&mut self, guid: u64, target: u64) -> bool {
        self.combat_rows.forget();
        crate::creatures::dire_maul_reactions::arena_invoke(self.ctx, guid, target)
    }
    fn due_list_casters(&self, scope: &TickScope, now_ms: u64) -> Vec<ListCaster> {
        self.list_casters(scope, now_ms, &self.combat_rows.melee(self.ctx))
    }
    fn list_caster_is_casting(&self, guid: u64) -> bool {
        crate::spell::is_non_melee_spell_casting(self.ctx, guid)
    }
    fn list_threat(&self, caster: u64, slot: &ListSlot) -> Vec<ListUnit> {
        let entities = self.ctx.db.game_world_entity();
        let Some(caster) = entities.guid().find(caster) else {
            return Vec::new();
        };
        let reach = self.spell_reach(slot);
        let at = self.position_of(&caster);
        crate::threat::ranked(self.ctx, caster.guid)
            .into_iter()
            .filter_map(|(source, _)| entities.guid().find(source))
            .map(|source| {
                let distance = at.dist_sq(&self.position_of(&source)).sqrt();
                let mut candidate = self.list_unit(&caster, 0, &source, distance, Some(&reach));
                // Hunter-Killer uses IsInRange with bounding radii for Charge.
                if caster.entry == 15620 && slot.spell_id == 25821 {
                    candidate.distance_yd = (distance
                        - crate::combat::reach::bounding_radius(self.ctx, &caster)
                        - crate::combat::reach::bounding_radius(self.ctx, &source))
                    .max(0.0);
                }
                candidate
            })
            .collect()
    }
    fn list_units_near(&self, caster: &ListCaster, radius_yd: u32) -> Vec<ListUnit> {
        let Some(unit) = self.ctx.db.game_world_entity().guid().find(caster.guid) else {
            return Vec::new();
        };
        let at = self.position_of(&unit);
        let caster_radius = crate::combat::reach::bounding_radius(self.ctx, &unit);
        crate::helpers::area_candidates(
            self.ctx,
            unit.map_id,
            unit.instance_id,
            at.x,
            at.y,
            radius_yd as f32 + caster_radius,
        )
        .iter()
        .filter_map(|other| {
            let center = at.dist_sq(&self.position_of(other)).sqrt();
            let distance =
                center - caster_radius - crate::combat::reach::bounding_radius(self.ctx, other);
            if distance >= radius_yd as f32 {
                return None;
            }
            let mut candidate = self.list_unit(&unit, caster.victim, other, center, None);
            candidate.distance_yd = distance.max(0.0);
            if candidate.is_character && candidate.stance == Stance::Hostile {
                candidate.attackable &= crate::combat::valid_attack_target(self.ctx, &unit, other);
            }
            Some(candidate)
        })
        .collect()
    }
    fn theldren_charge_target(&self, caster: u64) -> Option<u64> {
        let unit = self.ctx.db.game_world_entity().guid().find(caster)?;
        let at = self.position_of(&unit);
        let radius = crate::combat::reach::bounding_radius(self.ctx, &unit);
        let players = crate::helpers::area_candidates(
            self.ctx,
            unit.map_id,
            unit.instance_id,
            at.x,
            at.y,
            8.0 + radius,
        );
        super::spell_list::named::arena::charge_target(
            at,
            radius,
            players
                .iter()
                .filter(|p| p.is_player() && !p.dead && !p.godmode)
                .map(|p| {
                    (
                        p.guid,
                        self.position_of(p),
                        crate::combat::reach::bounding_radius(self.ctx, p),
                    )
                }),
        )
    }
    fn list_missing_health(&self, guid: u64) -> u32 {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .map_or(0, |unit| unit.max_health.saturating_sub(unit.health))
    }
    fn list_spawn(&self, caster: u64, source: u64) -> Option<u64> {
        use crate::game_creature_spawn;
        let entities = self.ctx.db.game_world_entity();
        let caster = entities.guid().find(caster)?;
        let spawns = self.ctx.db.game_creature_spawn();
        let same_map = |unit: &WorldEntity| {
            crate::helpers::in_same_partition(unit, caster.map_id, caster.instance_id)
        };
        spawns
            .guid()
            .find(source)
            .into_iter()
            .chain(spawns.by_source_guid().filter(source))
            .filter(|spawn| {
                spawn.instance_id == caster.instance_id && spawn.map_id == caster.map_id
            })
            .find_map(|spawn| entities.guid().find(spawn.guid).filter(same_map))
            .map(|unit| unit.guid)
    }
    fn list_instance_creature(&self, caster: u64, key: u32) -> Option<u64> {
        let entities = self.ctx.db.game_world_entity();
        let caster = entities.guid().find(caster)?;
        instance_target::lookup(self.ctx, &caster, key)
    }
    fn list_event_unit(
        &self,
        caster: u64,
        event: u32,
        role: crate::map_event::Participant,
    ) -> Option<u64> {
        let unit = self.ctx.db.game_world_entity().guid().find(caster)?;
        crate::map_event::participant(self.ctx, unit.map_id, unit.instance_id, event, role)
            .filter(|&guid| !crate::gameobject::is_gameobject_guid(guid))
    }
    fn list_line_of_sight(&self, caster: u64, target: u64) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .is_some_and(|target| {
                self.line_of_sight(caster, None, target.guid, self.point_of(&target))
            })
    }
    fn list_unit_has_aura(&self, guid: u64, spell_id: u32) -> bool {
        crate::spell::has_aura(self.ctx, guid, spell_id)
    }
    fn list_aura_stacks(&self, guid: u64, spell: u32) -> u8 {
        self.ctx
            .db
            .game_aura()
            .by_target()
            .filter(&guid)
            .filter(|aura| aura.spell_id == spell)
            .map(|aura| aura.stacks)
            .max()
            .unwrap_or(0)
    }
    fn list_attack_start(&mut self, caster: u64, target: u64) {
        self.combat_rows.forget();
        let _ = crate::combat::apply_start_attack(self.ctx, caster, target);
    }
    fn scale_victim_threat(&mut self, caster: &ListCaster, percent: i32) {
        self.combat_rows.forget();
        crate::threat::scale_selected_threat(
            self.ctx,
            crate::threat::ScaleSelectedThreat {
                creature_guid: caster.guid,
                source_guid: caster.victim,
                percent,
            },
        );
    }
    fn assign_random_threat(&mut self, caster: &ListCaster) {
        self.combat_rows.forget();
        crate::creatures::ahnqiraj::assign_random_threat(self.ctx, caster.guid);
    }
    fn flee_with_emote(&mut self, guid: u64) {
        self.combat_rows.forget();
        eventai::flee_with_emote(self.ctx, guid);
    }
    fn handle_twins_bug(&mut self, guid: u64, spell: u32) -> bool {
        self.combat_rows.forget();
        crate::creatures::twins::handle_bug(self.ctx, guid, spell)
    }
    fn consume_health(&mut self, hunter: u64, victim: u64) {
        self.combat_rows.forget();
        super::aq_trash::consume_health(self.ctx, hunter, victim);
    }
    fn clear_romankhan_hits(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::creatures::silithus::clear_hits(self.ctx, guid);
    }
    fn resume_moam(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        crate::creatures::ahnqiraj::resume_moam(self.ctx, guid, victim);
    }
    fn list_text(&mut self, guid: u64, text: u32) {
        if text == 9478 {
            self.combat_rows.forget();
            crate::creatures::dire_maul_reactions::call_reavers(self.ctx, guid);
        }
        if matches!(text, 11473 | 11474) {
            crate::encounter::dungeons::dialogue::zone_emote(self.ctx, guid, text, 0);
            return;
        }
        if let Some(unit) = self.ctx.db.game_world_entity().guid().find(guid) {
            crate::encounter::dungeons::dialogue::say(self.ctx, unit, text);
        }
    }
    fn evade_outside_alzzin_room(&mut self, guid: u64) -> bool {
        let Some(unit) = crate::pass::unit(self.ctx, guid) else {
            return true;
        };
        let at = self.position_of(&unit);
        if crate::creatures::u2_d::inside_room(at.x, at.y, at.z) {
            return false;
        }
        self.combat_rows.forget();
        crate::combat::swing::evade(self.ctx, guid);
        true
    }
    fn alzzin_wave(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        crate::creatures::u2_d::alzzin_wave(self.ctx, guid, victim);
    }
    fn alzzin_remove_form(&mut self, guid: u64, spell: u32) {
        self.combat_rows.forget();
        crate::creatures::u2_d::remove_aura(self.ctx, guid, spell);
    }
    fn angerforge_alarm(&mut self, guid: u64) {
        self.combat_rows.forget();
        super::angerforge::summon(self.ctx, guid);
    }
    fn summon_druid(&mut self, guid: u64, target: Option<u64>) {
        self.combat_rows.forget();
        crate::creatures::nightmare::druid(self.ctx, guid, target);
    }
    fn taerar_banish(&mut self, guid: u64, active: bool) {
        self.combat_rows.forget();
        crate::creatures::nightmare::banish(self.ctx, guid, active);
    }
    fn evade_outside_plague_wing(&mut self, guid: u64) -> bool {
        let Some(unit) = crate::pass::unit(self.ctx, guid) else {
            return true;
        };
        let at = self.position_of(&unit);
        if super::gargoyle::inside_wing(at.x, at.y) {
            return false;
        }
        self.combat_rows.forget();
        crate::combat::swing::evade(self.ctx, guid);
        true
    }
    fn evade_outside_home_area(&mut self, guid: u64) -> bool {
        use crate::game_creature_spawn;
        let Some(spawn) = self.ctx.db.game_creature_spawn().guid().find(guid) else {
            return false;
        };
        if spawn.spawn_flags & constants::creature_spawn_flags::EVADE_OUT_HOME_AREA == 0 {
            return false;
        }
        let Some(unit) = crate::pass::unit(self.ctx, guid) else {
            return true;
        };
        let at = self.position_of(&unit);
        let area = |x, y, z| crate::terrain::area_id_at_height(self.ctx, spawn.map_id, x, y, z);
        if !matches!((area(spawn.x, spawn.y, spawn.z), area(at.x, at.y, at.z)), (Some(home), Some(current)) if home != current)
        {
            return false;
        }
        self.combat_rows.forget();
        crate::combat::swing::evade(self.ctx, guid);
        true
    }
    fn taerar_leash(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::combat::engage::refresh_leash(self.ctx, guid);
    }
    fn paralyzed(&mut self, guid: u64) {
        self.combat_rows.forget();
        if let Some(unit) = self.ctx.db.game_world_entity().guid().find(guid) {
            crate::creatures::ahnqiraj::paralyzed(self.ctx, &unit);
        }
    }
    fn summon_attacker(
        &mut self,
        caster: u64,
        entry: u32,
        at: crate::creatures::SummonLocation,
        target: u64,
    ) {
        let Some(boss) = self.ctx.db.game_world_entity().guid().find(caster) else {
            return;
        };
        self.combat_rows.forget();
        match crate::creatures::place_temporary_summon(self.ctx, &boss, entry, at) {
            Ok(guid) => {
                crate::threat::add_threat(self.ctx, guid, target, 0);
                crate::combat::answer_creature_help(self.ctx, guid, target);
            }
            Err(error) => {
                spacetimedb::log::warn!("Creature {caster} could not summon {entry}: {error}")
            }
        }
    }
    fn gordok_brute_enrage(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::creatures::dire_maul_brute::enrage(self.ctx, guid);
    }
    fn list_unit_hurt(&self, guid: u64) -> bool {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| !unit.dead && unit.health < unit.max_health)
    }
    fn victim_threat(&self, caster: &ListCaster) -> i64 {
        crate::threat::threat_of(self.ctx, caster.guid, caster.victim)
    }
    fn swallow_soul(&mut self, caster: u64, target: u64) -> bool {
        self.combat_rows.forget();
        crate::creatures::twilight::swallow(self.ctx, caster, target)
    }
    fn restore_threat(&mut self, caster: u64, target: u64, amount: i64) {
        self.combat_rows.forget();
        crate::creatures::stratholme_named::restore_threat(self.ctx, caster, target, amount);
    }
    fn raise_scarabs(&mut self, caster: u64, entry: u32, count: u32, target: u64) {
        self.combat_rows.forget();
        crate::creatures::stratholme_named::raise_scarabs(self.ctx, caster, entry, count, target);
    }
    fn tendris_invoke(&mut self, caster: &ListCaster) -> bool {
        let entities = self.ctx.db.game_world_entity();
        let (Some(boss), Some(victim)) = (
            entities.guid().find(caster.guid),
            entities.guid().find(caster.victim),
        ) else {
            return false;
        };
        if boss.entry != 11489
            || boss.map_id != 429
            || boss.instance_id == 0
            || victim.map_id != boss.map_id
            || victim.instance_id != boss.instance_id
            || boss.dead
            || victim.dead
        {
            return false;
        }
        let radii = crate::combat::reach::bounding_radius(self.ctx, &boss)
            + crate::combat::reach::bounding_radius(self.ctx, &victim);
        let Some(at) = crate::encounter::dungeons::dire_maul::invocation(
            self.position_of(&boss),
            self.position_of(&victim),
            radii,
        ) else {
            return false;
        };
        self.combat_rows.forget();
        // Casting 25681 would summon a Mana Fiend. Tendris sends only its GO.
        crate::native::spell::send_spell_go(self.ctx, boss.guid, 25681, victim.guid);
        if victim.is_player() {
            let _ = crate::world::leap(
                self.ctx,
                victim.guid,
                boss.map_id,
                boss.instance_id,
                at.pose(),
            );
        } else {
            self.teleport_facing(
                victim.guid,
                Point {
                    x: at.x,
                    y: at.y,
                    z: at.z,
                },
                Some(at.orientation),
            );
        }
        true
    }
    fn guard_enraged(&mut self, caster: &ListCaster) {
        self.combat_rows.forget();
        crate::encounter::dungeons::dire_maul::enrage(self.ctx, caster.guid, caster.victim);
    }
    fn stop_ice_locked_guard(&mut self, guid: u64) {
        self.combat_rows.forget();
        if let Some(guard) = self.ctx.db.game_world_entity().guid().find(guid) {
            crate::combat::engage::script_combat_stop(self.ctx, &guard);
        }
    }
    fn jandice_split(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        crate::encounter::dungeons::scholomance::split(self.ctx, guid, victim);
    }
    fn noxxion_split(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        crate::encounter::dungeons::maraudon::split(self.ctx, guid, victim);
    }
    fn thermaplugg_update(&mut self, guid: u64, phase_change: bool, announce: bool) {
        self.combat_rows.forget();
        crate::encounter::dungeons::thermaplugg::update(self.ctx, guid, phase_change, announce);
    }
    fn observer_class(&self, guid: u64) -> u32 {
        self.ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .and_then(|u| crate::encounter::conditions::data(self.ctx, 429, u.instance_id, 9))
            .unwrap_or(1)
    }
    fn nearby_attacker(&self, guid: u64, range: f32) -> bool {
        let Some(unit) = self.ctx.db.game_world_entity().guid().find(guid) else {
            return false;
        };
        let at = self.position_of(&unit);
        let radius = crate::combat::reach::bounding_radius(self.ctx, &unit);
        self.ctx
            .db
            .game_melee_attack()
            .by_target()
            .filter(guid)
            .any(|attack| {
                self.ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(attack.attacker_guid)
                    .is_some_and(|other| {
                        !other.dead
                            && at.dist_2d_sq(&self.position_of(&other))
                                < (range
                                    + radius
                                    + crate::combat::reach::bounding_radius(self.ctx, &other))
                                .powi(2)
                    })
            })
    }
    fn check_observer(&mut self, caster: &ListCaster) {
        self.combat_rows.forget();
        crate::encounter::dungeons::dire_maul::check_observer(self.ctx, caster.guid, caster.victim);
    }
    fn list_owner(&self, guid: u64) -> Option<u64> {
        let entities = self.ctx.db.game_world_entity();
        let owner = entities.guid().find(guid)?.owner_guid;
        entities.guid().find(owner).map(|owner| owner.guid)
    }
    fn list_spell_range_yd(&self, spell_id: u32) -> u32 {
        self.ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .map_or(0, |spell| spell.range_yd)
    }
    fn list_roll(&self) -> u32 {
        self.ctx.random()
    }
    fn check_list_slot(
        &self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
    ) -> Result<(), SlotRefusal> {
        let ctx = self.ctx;
        let entities = ctx.db.game_world_entity();
        let (Some(unit), Some(aimed_at)) = (
            entities.guid().find(caster.guid),
            entities.guid().find(target),
        ) else {
            return Err(SlotRefusal::Refused);
        };
        if caster.named.is_some()
            && matches!(unit.entry, 11380 | 14834)
            && !crate::encounter::dungeons::zulgurub::creatures::cast_enabled(
                ctx,
                &unit,
                slot.spell_id,
            )
        {
            return Err(SlotRefusal::Refused);
        }
        // Lava Surger measures horizontal surface distance only after picking the farthest player.
        if unit.entry == 12101 && slot.spell_id == 19196 && caster.named.is_some() {
            let minimum = 7.0
                + crate::combat::reach::bounding_radius(ctx, &unit)
                + crate::combat::reach::bounding_radius(ctx, &aimed_at);
            if self
                .position_of(&unit)
                .dist_2d_sq(&self.position_of(&aimed_at))
                <= minimum * minimum
            {
                return Err(SlotRefusal::Refused);
            }
        }
        let has = |flag: u16| slot.cast_flags & flag != 0;
        if (has(cast_flag::AURA_NOT_PRESENT) && crate::spell::has_aura(ctx, target, slot.spell_id))
            || (has(cast_flag::TARGET_CASTING)
                && !crate::spell::is_non_melee_spell_casting(ctx, target))
        {
            return Err(SlotRefusal::Refused);
        }
        if has(cast_flag::ONLY_IN_MELEE | cast_flag::NOT_IN_MELEE | cast_flag::TARGET_UNREACHABLE) {
            let in_reach = in_melee_reach(&self.melee_body(&unit), &self.melee_body(&aimed_at));
            if (has(cast_flag::ONLY_IN_MELEE) && !in_reach)
                || (has(cast_flag::NOT_IN_MELEE) && in_reach)
                || (has(cast_flag::TARGET_UNREACHABLE)
                    && (in_reach || !self.chase_cannot_reach(unit.guid)))
            {
                return Err(SlotRefusal::Refused);
            }
        }
        if has(cast_flag::FORCE_CAST) {
            Ok(())
        } else {
            check_unforced_cast(ctx, &unit, &aimed_at, slot.spell_id)
        }
    }
    fn interrupt_list_caster(&mut self, guid: u64) {
        self.combat_rows.forget();
        crate::spell::break_channel(self.ctx, guid);
    }
    fn list_gates_pass(
        &self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
        pass_ms: u64,
    ) -> bool {
        if slot.cast_flags & cast_flag::TRIGGERED != 0 {
            return true;
        }
        let ctx = self.ctx;
        let (Some(unit), Ok(spell)) = (
            ctx.db.game_world_entity().guid().find(caster.guid),
            crate::spell::LoadedSpell::load(ctx, slot.spell_id),
        ) else {
            return false;
        };
        crate::spell::check_list_cast_gates(ctx, &unit, &spell, target, pass_ms).is_ok()
    }
    fn start_list_cast(
        &mut self,
        caster: &ListCaster,
        slot: &ListSlot,
        target: u64,
        pass_ms: u64,
    ) -> Option<u32> {
        self.combat_rows.forget();
        let unit = self.ctx.db.game_world_entity().guid().find(caster.guid)?;
        let triggered = slot.cast_flags & cast_flag::TRIGGERED != 0;
        if triggered
            && ((unit.entry == 14890
                && crate::creatures::nightmare::SHADE_SPELLS.contains(&slot.spell_id))
                || (matches!(unit.entry, 14887..=14890) && matches!(slot.spell_id, 24813 | 24814)))
            && caster.named.is_some()
        {
            crate::creatures::nightmare::summon_guardian(self.ctx, &unit, slot.spell_id);
            return Some(0);
        }
        let dragon_pull = triggered
            && matches!(unit.entry, 14887..=14890)
            && slot.spell_id == 24776
            && caster.named.is_some();
        if dragon_pull && !crate::creatures::nightmare::summon_player(self.ctx, &unit, target) {
            return None;
        }
        let started = crate::spell::start_list_spell(
            self.ctx,
            crate::spell::CreatureSpellStart {
                caster_guid: unit.guid,
                caster_level: unit.level as u8,
                spell_id: slot.spell_id,
                mode: if triggered {
                    crate::spell::CreatureSpellStartMode::Triggered
                } else {
                    crate::spell::CreatureSpellStartMode::Direct
                },
                target: crate::spell::CreatureSpellTarget::Unit(target),
                interrupt_previous: false,
                admission: crate::spell::CreatureSpellCasterAdmission::Living,
            },
            pass_ms,
        );
        // Effect 43 has already landed. Only the secondary immunity aura
        // goes through the ordinary spell importer.
        if dragon_pull {
            return Some(0);
        }
        started.ok()?;
        if slot.cast_flags & cast_flag::MAIN_RANGED_SPELL != 0 {
            // A scheduled cast can begin between movement ticks.
            if let Some(mut mover) = self
                .ctx
                .db
                .game_world_entity()
                .guid()
                .find(caster.guid)
                .filter(|u| !u.dead && self.leg_of(u).is_some())
            {
                leg::stop(self.ctx, &mut mover);
                mover.leg_ends_ms = 0;
                mover.update(self.ctx);
            }
        }
        if slot.spell_id == 13736 && caster.named.is_some() {
            crate::creatures::alterac_command::whirlwind(self.ctx, &unit, pass_ms);
        }
        if unit.map_id == 533 && caster.named.is_some() {
            crate::creatures::naxx_hazards::cast_started(self.ctx, &unit, slot.spell_id);
        }
        if unit.map_id == 509 && caster.named.is_some() {
            crate::creatures::ruins::cast_started(self.ctx, &unit, slot.spell_id);
        }
        if slot.spell_id == 26381
            && slot.script_id == 26381
            && caster.list_id == 153230
            && unit.entry == 15323
        {
            // The native Burrow callback also schedules the delayed attack.
            super::aq_trash::burrowed(self.ctx, &unit, caster.list_id, target);
        } else if slot.script_id != 0 {
            crate::creatures::eventai::relay::start_script(
                self.ctx,
                lyracore_shared::eventai::ScriptTable::CreatureSpell,
                slot.script_id,
                unit.guid,
                target,
            );
        }
        if unit.map_id == 309 && caster.named.is_some() {
            crate::encounter::dungeons::zulgurub::creatures::cast_started(
                self.ctx,
                &unit,
                slot.spell_id,
            );
        }
        if unit.map_id == 409
            && unit.entry == 12264
            && slot.spell_id == 23138
            && caster.named.is_some()
        {
            crate::instance::molten_core::reactions::gate(self.ctx, unit.guid);
        }
        Some(if triggered {
            0
        } else {
            crate::spell::casting_ms(self.ctx, unit.guid)
        })
    }
    // A cast that ended the creature's Engagement also ended its state row.
    fn store_list_timers(&mut self, caster: &ListCaster, timers: ListTimers) {
        if !crate::combat::is_engaged(self.ctx, caster.guid) {
            return;
        }
        let states = self.ctx.db.game_creature_spell_list_state();
        let stored = states.creature_guid().find(caster.guid);
        // A spell hook may have replaced the list while this pass was running.
        if stored.as_ref().map(|row| (row.list_id, row.next_pass_ms))
            != caster
                .timers
                .as_ref()
                .map(|old| (caster.list_id, old.next_pass_ms))
        {
            return;
        }
        let held_before = stored.as_ref().is_some_and(|row| row.holds_melee);
        let script_melee = eventai::melee_enabled(self.ctx, caster.guid);
        let holds_melee = if timers.main_attempted || caster.named.is_some() {
            timers.holds_position
        } else {
            held_before
        };
        let released = timers.main_attempted && !timers.holds_position;
        if released {
            eventai::movement::resume_combat_movement(self.ctx, caster.guid);
            if !script_melee {
                eventai::mobility::set_auto_attack(self.ctx, caster.guid, true);
            }
        }
        let state = CreatureSpellListState {
            creature_guid: caster.guid,
            list_id: caster.list_id,
            next_pass_ms: timers.next_pass_ms,
            slot_ready_ms: timers.ready_ms,
            holds_position: timers.holds_position,
            holds_melee,
            movement_released: released || stored.as_ref().is_some_and(|row| row.movement_released),
            victim_unreachable_ms: stored
                .as_ref()
                .map_or(0, |stored| stored.victim_unreachable_ms),
            cast_spell_id: timers.cast_spell_id,
            cast_ends_ms: timers.cast_ends_ms,
        };
        if stored.is_some() {
            states.creature_guid().update(state);
        } else {
            states.insert(state);
        }
        if caster.named.is_none() {
            spell_list::arm(self.ctx, caster.guid, timers.next_pass_ms);
        }
        if let Some(enabled) = spell_list::melee_toggled(held_before, holds_melee, script_melee) {
            crate::native::combat::melee_toggled(self.ctx, caster.guid, enabled);
        }
    }
}

impl ThreatSink for CtxWorld<'_> {
    fn fighters(&self, scope: &TickScope) -> Vec<Fighter> {
        let mut candidates = self
            .combat_rows
            .melee(self.ctx)
            .iter()
            .map(|a| a.attacker_guid)
            .collect::<Vec<_>>();
        candidates.extend(
            self.combat_rows
                .threat(self.ctx)
                .iter()
                .map(|t| t.creature_guid),
        );
        candidates.sort_unstable();
        candidates.dedup();
        candidates
            .into_iter()
            .filter_map(|guid| self.fighter(guid, scope))
            .collect()
    }
    fn taunted_onto(&self, guid: u64) -> Option<u64> {
        crate::threat::forced_target(self.ctx, guid, crate::time::now_ms(self.ctx))
    }
    fn select_threat_victim(
        &self,
        fighter: &Fighter,
        contenders: &[crate::threat::Contender],
    ) -> Option<u64> {
        let actor = (fighter.check_threat_area && !contenders.is_empty())
            .then(|| crate::pass::unit(self.ctx, fighter.guid))
            .flatten();
        let outside = actor
            .as_deref()
            .map(|unit| crate::combat::outside_threat_area(self.ctx, unit));
        crate::threat::select_current_victim(
            self.ctx,
            fighter.guid,
            fighter.victim,
            contenders,
            |target| {
                outside.as_ref().is_some_and(|check| {
                    crate::pass::unit(self.ctx, target).is_some_and(|victim| check(&victim))
                })
            },
        )
    }
    fn threat_sources(&self, guid: u64) -> Vec<super::ThreatSource> {
        let entities = self.ctx.db.game_world_entity();
        let Some(creature) = entities.guid().find(guid) else {
            return Vec::new();
        };
        crate::threat::ranked(self.ctx, guid)
            .into_iter()
            .filter_map(|(source_guid, threat)| {
                let source = entities.guid().find(source_guid)?;
                Some(super::ThreatSource {
                    guid: source_guid,
                    body: self.melee_body(&source),
                    threat,
                    standing: crate::threat::source_standing(self.ctx, &creature, &source),
                })
            })
            .collect()
    }
    // vmangos UNIT_STATE_CAN_NOT_MOVE is root or stun; counting EventAI immobilization is ours.
    fn held_in_place(&self, guid: u64) -> bool {
        crate::spell::is_rooted(self.ctx, guid)
            || crate::spell::is_stunned(self.ctx, guid)
            || eventai::movement::intent(self.ctx, guid).is_some_and(|intent| intent.immobilized)
            || crate::creatures::alterac_command::rooted(self.ctx, guid)
    }
    fn retarget(&mut self, creature: u64, victim: u64) {
        // Unit::SelectHostileTarget ranks threat before checking whether
        // AttackStart is allowed. Roots alone do not prevent a switch.
        let melee = self.ctx.db.game_melee_attack();
        let attack = melee.attacker_guid().find(creature);
        if attack.as_ref().is_some_and(|row| {
            row.target_guid == victim || row.routing(crate::time::now_ms_u32(self.ctx))
        }) || crate::spell::is_action_blocked(self.ctx, creature)
            || crate::spell::feigns_death(self.ctx, creature)
        {
            return;
        }
        self.combat_rows.forget();
        switch_victim(self.ctx, creature, victim, attack);
    }
    fn can_attack(&self, creature: u64, target: u64) -> bool {
        let entities = self.ctx.db.game_world_entity();
        match (entities.guid().find(creature), entities.guid().find(target)) {
            (Some(attacker), Some(target)) if !attacker.is_player() && attacker.owner_guid == 0 => {
                crate::combat::spell_targetable(self.ctx, &attacker, &target, false)
                    && crate::faction::creature_reaction(self.ctx, &attacker, &target)
                        != crate::combat::Relation::Friendly
            }
            (Some(attacker), Some(target)) => crate::combat::may_harm(self.ctx, &attacker, &target),
            _ => false,
        }
    }
    fn evade(&mut self, creature: u64) {
        // Unit::SelectHostileTarget suppresses only the no-target evade.
        // A taunt aura can outlive its valid caster. Never apply this gate
        // to a hard template leash or a prolonged chase failure.
        if crate::spell::charm::held(self.ctx, creature).is_some()
            || crate::spell::auras_on(self.ctx, creature)
                .any(|a| crate::spell::is_taunt_aura(a.eff_kind, a.eff_p1))
        {
            return;
        }
        self.combat_rows.forget();
        crate::combat::swing::evade(self.ctx, creature);
    }
}

// A finalized chase can spread up to three times and renews pursuit every five seconds.
// Each clock is independent of the other.
#[spacetimedb::table(accessor = game_creature_spread, name = "volatile_game_creature_spread")]
pub struct CreatureSpread {
    #[primary_key]
    pub creature_guid: u64,
    pub victim: u64,
    pub attempts: u8,
    pub next_ms: u64,
    #[default(0u64)]
    pub next_leash_ms: u64,
}

impl CreatureSpread {
    fn new(c: &Pursuit) -> Self {
        Self {
            creature_guid: c.guid,
            victim: c.victim,
            attempts: 0,
            next_ms: 0,
            next_leash_ms: 0,
        }
    }

    fn stopped(&mut self, now: u64) -> bool {
        let due = self.next_leash_ms != 0 && now >= self.next_leash_ms;
        if due || self.next_leash_ms == 0 {
            self.next_leash_ms = now + 5_000;
        }
        due
    }
}

#[test]
fn a_finalized_chase_refreshes_pursuit_every_five_seconds() {
    let mut state = CreatureSpread {
        creature_guid: 1,
        victim: 2,
        attempts: 0,
        next_ms: 0,
        next_leash_ms: 0,
    };
    assert!(!state.stopped(10_000));
    assert!(!state.stopped(14_999));
    assert!(state.stopped(15_000));
    assert!(!state.stopped(19_999));
    assert!(state.stopped(20_000));
}

crate::outside_table_catalog!(game_creature_spread);

// Creature::Update resets the timer on a reachable chase and evades strictly after 24s.
fn unreachable_timer(since: u64, now: u64, failed: bool, flags: u32) -> Option<u64> {
    if !failed || flags & constants::creature_extra::NO_UNREACHABLE_EVADE != 0 {
        Some(0)
    } else if since == 0 {
        Some(now)
    } else {
        (now.saturating_sub(since) <= 24_000).then_some(since)
    }
}

#[test]
fn unreachable_evade_requires_continuous_failure_and_is_independent_of_leash() {
    assert_eq!(unreachable_timer(0, 100, true, 0), Some(100));
    assert_eq!(unreachable_timer(100, 24100, true, 0), Some(100));
    assert_eq!(unreachable_timer(100, 24101, true, 1), None);
    assert_eq!(unreachable_timer(100, 24101, true, 8), Some(0));
    assert_eq!(unreachable_timer(100, 24101, false, 0), Some(0));
}

impl PursuitSink for CtxWorld<'_> {
    fn attack_point(&self, c: &Pursuit, origin: Point, contact: Point) -> Option<Point> {
        use crate::creatures::habitat;
        let actor = crate::pass::unit(self.ctx, c.guid)?;
        if actor.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
            return Some(contact);
        }
        let victim = c.victim_at;
        let [x, y, z] = crate::nav::attack_point(
            self.ctx,
            actor.map_id,
            actor.instance_id,
            [origin.x, origin.y, origin.z],
            [contact.x, contact.y, contact.z],
            || {
                self.can_fly(c.guid)
                    || (habitat::swims(habitat::of(self.ctx, &actor))
                        && crate::terrain::swimmable_at(
                            self.ctx,
                            actor.map_id,
                            victim.x,
                            victim.y,
                            Some(victim.z),
                        ) == Some(true))
            },
        )?;
        Some(Point { x, y, z })
    }

    fn start_running(&mut self, guid: u64) {
        set_chase_mode(self.ctx, guid, true);
    }
    fn spread_count(&self, c: &Pursuit) -> usize {
        // Choosing a chase angle uses every attacker, even moving players.
        // Only a stationary back-off needs the nearby peer positions.
        if self.spread_pending(c) {
            return 0;
        }
        self.ctx
            .db
            .game_melee_attack()
            .by_target()
            .filter(c.victim)
            .count()
    }
    fn spread_peers(&self, c: &Pursuit) -> (Vec<(u64, Point)>, usize) {
        if self.spread_pending(c) {
            return (Vec::new(), 0);
        }
        let mut count = 0;
        let mut peers = Vec::new();
        for attack in self.ctx.db.game_melee_attack().by_target().filter(c.victim) {
            count += 1;
            if attack.attacker_guid == c.guid {
                continue;
            }
            let Some(peer) = crate::pass::unit(self.ctx, attack.attacker_guid) else {
                continue;
            };
            if peer.is_player() || peer.dead || crate::combat::is_translating(peer.movement_flags) {
                continue;
            }
            // Only stationary peers can overlap. Reject distant stored poses
            // before seeking a spline, since a moving peer never qualifies.
            let pose = Position::stored(&peer);
            let at = Point {
                x: pose.x,
                y: pose.y,
                z: pose.z,
            };
            if super::dist_sq(c.at, at) < 0.25
                && CreatureSpline::find(self.ctx, peer.guid).is_none_or(|leg| leg.dur_ms == 0)
            {
                peers.push((peer.guid, at));
            }
        }
        peers.sort_unstable_by_key(|&(guid, _)| guid);
        (peers, count)
    }
    fn remember_chase(&mut self, c: &Pursuit, sample: Option<crate::combat::engage::ChaseSample>) {
        if MeleeAttack::remember_chase(self.ctx, c.guid, c.victim, sample) {
            self.combat_rows.forget();
        }
    }
    fn chase_pause(&mut self, c: &Pursuit, running: bool) {
        let spreads = self.ctx.db.game_creature_spread();
        if running {
            // A short run can land before the next snapshot sees its spline.
            spreads.creature_guid().delete(c.guid);
            return;
        }
        let now = crate::time::now_ms(self.ctx);
        let previous = spreads.creature_guid().find(c.guid);
        let existed = previous.is_some();
        let mut state = previous
            .filter(|s| s.victim == c.victim)
            .unwrap_or_else(|| CreatureSpread::new(c));
        if c.chase_sample.is_none() {
            state.next_leash_ms = 0;
        }
        if state.next_leash_ms > now {
            return;
        }
        if state.stopped(now) {
            self.combat_rows.forget();
            crate::combat::refresh_leash(self.ctx, c.guid);
        }
        if existed {
            spreads.creature_guid().update(state);
        } else {
            spreads.insert(state);
        }
    }
    fn note_spread(&mut self, c: &Pursuit) {
        let spreads = self.ctx.db.game_creature_spread();
        let previous = spreads.creature_guid().find(c.guid);
        let existed = previous.is_some();
        let mut state = previous
            .filter(|s| s.victim == c.victim)
            .unwrap_or_else(|| CreatureSpread::new(c));
        state.attempts += 1;
        state.next_ms = crate::time::now_ms(self.ctx) + 2500 + u64::from(self.roll() % 1001);
        if existed {
            spreads.creature_guid().update(state);
        } else {
            spreads.insert(state);
        }
    }
    fn help_callers(&self, scope: &TickScope) -> Vec<(u64, u64, Point)> {
        // Help can recruit new attackers. Snapshot only the callers and
        // their positions here, then plan chases after recruitment.
        let now = crate::time::now_micros(self.ctx);
        self.pursuit_attacks(scope)
            .iter()
            .filter_map(|row| {
                let (caller, _, leg) =
                    self.pursuit_pair(scope, row.attacker_guid, row.target_guid)?;
                let at = crate::world::position_on_leg(&caller, leg.as_deref(), now);
                Some((
                    caller.guid,
                    row.target_guid,
                    Point {
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                ))
            })
            .collect()
    }
    fn pursuits(&self, scope: &TickScope) -> Vec<Pursuit> {
        // Only this read-only snapshot shares projection, terrain and LOS.
        // Between-tick rechecks commit movement between attackers.
        let now = crate::time::now_micros(self.ctx);
        let mut targets = FxHashMap::default();
        self.pursuit_attacks(scope)
            .iter()
            .filter_map(|row| {
                let mut pursuit = self.pursuit_at(
                    scope,
                    row.attacker_guid,
                    row.target_guid,
                    now,
                    Some(row),
                    |victim| {
                        *targets
                            .entry(victim.guid)
                            .or_insert_with(|| self.pursuit_target(victim, now))
                    },
                )?;
                pursuit.chase_sample = row.chase_sample;
                pursuit.chase_failed = row.chase_failed || row.unreachable_since_ms != 0;
                Some(pursuit)
            })
            .collect()
    }
    fn scripted_chase(&self, guid: u64) -> Option<(u64, f32, f32, f32)> {
        let chase = eventai::movement::chase(self.ctx, guid)?;
        let radius = |guid| {
            crate::pass::unit(self.ctx, guid)
                .map(|u| crate::combat::reach::bounding_radius(self.ctx, &u))
        };
        Some((
            chase.target_guid,
            chase.offset_yd,
            chase.angle,
            radius(guid)? + radius(chase.target_guid)?,
        ))
    }
    fn authored_ranged_posture(&self, guid: u64) -> Option<(f32, f32)> {
        eventai::ranged_posture(self.ctx, guid)
    }
    fn chase_gait(&self, guid: u64) -> Gait {
        match eventai::movement::intent(self.ctx, guid).map(|intent| intent.walking) {
            Some(AuthoredWalkingMode::WalkWhileChasing) => Gait::Walk,
            _ => Gait::Run,
        }
    }
    fn holds_position(&self, guid: u64) -> bool {
        spell_list::holds_position(self.ctx, guid)
    }
    fn movement_ends_cast(&self, guid: u64) -> bool {
        crate::spell::is_casting_a_spell_movement_ends(self.ctx, guid)
    }
    fn chase_entries(&self, c: &Pursuit) -> Option<(u32, u32)> {
        self.profile.then(|| {
            let entry = |guid| crate::pass::unit(self.ctx, guid).map_or(0, |row| row.entry);
            (entry(c.guid), entry(c.victim))
        })
    }
    fn record_chase(&self, entries: Option<(u32, u32)>, failed: bool) {
        if let Some(entries) = entries {
            let mut stats = self.chase_stats.borrow_mut();
            let pair = stats.entry(entries).or_default();
            pair.attempts += 1;
            pair.failures += u32::from(failed);
            pair.expansions += self.search_nodes.take();
        }
    }
    fn chase_reachability(&mut self, c: &Pursuit, failed: bool) {
        self.combat_rows.forget();
        let Some(mut attack) = self
            .ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(c.guid)
            .filter(|row| row.target_guid == c.victim)
        else {
            return;
        };
        let Some(actor) = crate::pass::unit(self.ctx, c.guid) else {
            return;
        };
        let flags = self
            .ctx
            .db
            .game_creature_template()
            .entry()
            .find(actor.entry)
            .map_or(0, |t| t.extra_flags);
        let now = crate::time::now_ms(self.ctx);
        let Some(since) = unreachable_timer(
            attack.unreachable_since_ms,
            now,
            failed
                && !actor.has_character_owner()
                && super::counts_toward_evade(
                    c,
                    || crate::spell::knock_back::in_flight(self.ctx, c.victim),
                    || self.line_of_sight(c.guid, Some(c.at), c.victim, c.victim_at),
                ),
            flags,
        ) else {
            crate::combat::swing::evade(self.ctx, c.guid);
            return;
        };
        // Alterac Valley drops the unreachable victim's threat reference early.
        if actor.map_id == 30
            && since != 0
            && now.saturating_sub(since) > 1000
            && !actor.has_trait(constants::creature_traits::NO_THREAT_LIST)
        {
            crate::threat::scale_selected_threat(
                self.ctx,
                crate::threat::ScaleSelectedThreat {
                    creature_guid: c.guid,
                    source_guid: c.victim,
                    percent: -101,
                },
            );
        }
        if since != attack.unreachable_since_ms || failed != attack.chase_failed {
            attack.chase_failed = failed;
            attack.unreachable_since_ms = since;
            MeleeAttack::update(self.ctx, attack);
        }
    }
    fn target_not_reachable(&mut self, guid: u64) {
        self.combat_rows.forget();
        spell_list::note_victim_unreachable(self.ctx, guid);
        eventai::eventai_on_target_not_reachable(self.ctx, guid);
    }
    fn caster_hold_range(&self, guid: u64) -> f32 {
        if eventai::authored_combat(self.ctx, guid).casting {
            return 0.0;
        }
        crate::pass::unit(self.ctx, guid).map_or(0.0, |c| {
            *self
                .caster_ranges
                .borrow_mut()
                .entry(c.entry)
                .or_insert_with(|| caster_hold_range_yd(self.ctx, c.entry))
        })
    }
    fn casting(&self, guid: u64) -> bool {
        crate::spell::is_non_melee_spell_casting(self.ctx, guid)
    }
    fn commit_back_off(&mut self, guid: u64, victim: u64, to: (f32, f32), dur_ms: u32) {
        if let Some(e) = self.ctx.db.game_world_entity().guid().find(guid) {
            let z_fallback = self.position_of(&e).z;
            let course = leg::Course::on_ground(self.ctx, &e, to, z_fallback, dur_ms, false)
                .backing_off_from(victim);
            leg::start(self.ctx, e, course);
        }
    }
    fn turn(&mut self, guid: u64, at: Point, orientation: f32) {
        // TargetedMovementGenerator.cpp:115–133,349–351. A path request
        // already in reach returns without turning. SetInFront belongs to
        // the movement update, after the initial visibility snapshot.
        if !self.defer_initial_turn {
            self.place(guid, at, None, Some(orientation));
        }
    }
    fn face(&mut self, guid: u64, at: Point, orientation: f32) {
        if let Some(mut e) = self.place(guid, at, None, Some(orientation)) {
            leg::face(self.ctx, &mut e, orientation);
        }
    }
    fn call_for_help(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        crate::creatures::call_for_help(self.ctx, guid, victim, None);
    }
}

impl RoutSink for CtxWorld<'_> {
    fn resume_rout_at(&mut self, router: &Router, millis: u64) {
        if router.victim.is_some() {
            let attacks = self.ctx.db.game_melee_attack();
            if let Some(mut attack) = attacks.attacker_guid().find(router.guid) {
                attack.rout_resume_ms = millis;
                crate::MeleeAttack::update(self.ctx, attack);
                self.combat_rows.forget();
            }
        } else {
            let escapes = self.ctx.db.game_critter_escape();
            if let Some(mut escape) = escapes.creature_guid().find(router.guid) {
                escape.rout_resume_ms = millis;
                escapes.creature_guid().update(escape);
            }
        }
    }

    fn routers(&self, scope: &TickScope) -> Vec<Router> {
        let now = crate::time::now_ms(self.ctx);
        let splines = self.ctx.db.game_creature_spline();
        self.combat_rows
            .melee(self.ctx)
            .iter()
            .filter_map(|row| {
                // Most fights never flee. They need neither a mover and victim
                // projection nor a spline read in this pass.
                if row.rout_ends_ms <= crate::creatures::ROUT_SPENT_MS {
                    return None;
                }
                let c = tick::movable_creature(self.ctx, row.attacker_guid, scope)?;
                if !tick::attack_is_routing(self.ctx, row) {
                    return None;
                }
                let leg = splines.guid().find(c.guid);
                let at = crate::world::position_on_leg(
                    &c,
                    leg.as_ref(),
                    crate::time::now_micros(self.ctx),
                );
                Some(Router {
                    guid: c.guid,
                    at: Point {
                        x: at.x,
                        y: at.y,
                        z: at.z,
                    },
                    victim: Some(row.target_guid),
                    victim_at: crate::pass::unit(self.ctx, row.target_guid)
                        .map(|t| self.point_of(&t)),
                    rout_ends_ms: row.rout_ends_ms,
                    routing: true,
                    committed: now < row.rout_resume_ms || leg.is_some(),
                })
            })
            .chain(
                self.ctx
                    .db
                    .game_critter_escape()
                    .by_flight()
                    .filter((now + 1)..)
                    .filter_map(|row| {
                        let c = tick::movable_creature(self.ctx, row.creature_guid, scope)?;
                        let source = crate::pass::unit(self.ctx, row.source)?;
                        if !crate::helpers::in_same_partition(&source, c.map_id, c.instance_id) {
                            return None;
                        }
                        Some(Router {
                            guid: c.guid,
                            at: self.point_of(&c),
                            victim: None,
                            victim_at: Some(self.point_of(&source)),
                            rout_ends_ms: row.flee_until_ms as u32,
                            routing: !crate::spell::prevents_fleeing(self.ctx, c.guid),
                            committed: now < row.rout_resume_ms
                                || splines.guid().find(c.guid).is_some(),
                        })
                    }),
            )
            .collect()
    }
}

// One movement generator per control aura. Its anchor survives completed walks.
#[spacetimedb::table(
    accessor = game_creature_control_motion,
    name = "volatile_game_creature_control_motion",
)]
pub struct CreatureControlMotion {
    #[primary_key]
    pub aura_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub retry_micros: u64,
    #[default(0u64)]
    pub fear_started_micros: u64,
    pub carrier: u64,
}

crate::outside_table_catalog!(game_creature_control_motion);

impl FearSink for CtxWorld<'_> {
    fn panicked(&self, scope: &TickScope) -> Vec<Panicked> {
        use crate::spell::{A_CONTROL, M_FEAR, M_POLY};

        let entities = self.ctx.db.game_world_entity();
        let legs = self.ctx.db.game_creature_spline();
        let auras = self.ctx.db.game_aura();
        let motions = self.ctx.db.game_creature_control_motion();
        if scope.runs_global_passes() {
            for state in motions.iter() {
                if auras.id().find(state.aura_id).is_none() {
                    motions.aura_id().delete(state.aura_id);
                }
            }
        }
        let now = crate::time::now_micros(self.ctx);
        auras
            .by_kind_param()
            .filter((A_CONTROL, M_FEAR))
            .chain(auras.by_kind_param().filter((A_CONTROL, M_POLY)))
            .filter(|a| crate::spell::flees_or_confuses(a.eff_kind, a.eff_p0, a.eff_p1))
            .filter_map(|a| {
                let confused = a.eff_p0 == M_POLY;
                let c = tick::control_mover(self.ctx, a.target_guid, scope, confused)?;
                if !confused && crate::spell::prevents_fleeing(self.ctx, c.guid) {
                    // HandlePreventFleeing ends this generator. Releasing the held
                    // aura starts another initial flight, even after a failed path.
                    motions.aura_id().delete(a.id);
                    return None;
                }
                let at = self.point_of(&c);
                let (carrier, deck) = if confused
                    && c.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
                {
                    let (carrier, pose) = crate::transport::control_deck(self.ctx, &c)?;
                    (carrier, Some(pose))
                } else {
                    (0, None)
                };
                let state = motions
                    .aura_id()
                    .find(a.id)
                    .filter(|state| state.carrier == carrier)
                    .unwrap_or_else(|| {
                        let world = [at.x, at.y, at.z, 0.0];
                        let [x, y, z, _] = deck.map_or(world, |pose| pose.relative(world));
                        motions.aura_id().delete(a.id);
                        motions.insert(CreatureControlMotion {
                            aura_id: a.id,
                            carrier,
                            x,
                            y,
                            z,
                            retry_micros: 0,
                            fear_started_micros: if confused { 0 } else { now },
                        })
                    });
                Some(Panicked {
                    aura_id: a.id,
                    guid: c.guid,
                    at,
                    source_at: entities
                        .guid()
                        .find(a.caster_guid)
                        .map(|s| self.point_of(&s)),
                    deck,
                    confusion_origin: confused.then_some(Point {
                        x: state.x,
                        y: state.y,
                        z: state.z,
                    }),
                    applied_micros: a.applied_at.to_micros_since_unix_epoch().max(0) as u64,
                    fear_started_micros: state.fear_started_micros,
                    leg_started_micros: legs.guid().find(c.guid).map(|leg| leg.start_micros),
                    frozen: now < state.retry_micros || self.movement_blocked(c.guid),
                })
            })
            .collect()
    }

    fn escape_path(&self, c: &Panicked, target: (f32, f32)) -> Vec<(f32, f32, f32)> {
        let Some(unit) = self.ctx.db.game_world_entity().guid().find(c.guid) else {
            return Vec::new();
        };
        crate::nav::route_path(
            self.ctx,
            unit.map_id,
            unit.instance_id,
            (c.at.x, c.at.y, c.at.z),
            (target.0, target.1, c.confusion_origin.unwrap_or(c.at).z),
            0.0,
        )
        .points
    }

    fn retry_escape_at(&mut self, aura_id: u64, micros: u64) {
        let motions = self.ctx.db.game_creature_control_motion();
        if let Some(mut state) = motions.aura_id().find(aura_id) {
            state.retry_micros = micros;
            motions.aura_id().update(state);
        }
    }
}

impl PetSink for CtxWorld<'_> {
    fn pets(&self, scope: &TickScope, candidates: &[u64]) -> Vec<Pet> {
        let melee = self.ctx.db.game_melee_attack();
        candidates
            .iter()
            .filter_map(|guid| crate::pass::unit(self.ctx, *guid))
            .filter(|p| scope.owns(p.guid, p.instance_id))
            // npc_target_dummyAI never follows the owner or starts an attack.
            .filter(|p| !crate::creatures::target_dummy::is_dummy(p.entry))
            // Cannonball Runner has no AttackStart, follow or sight attack.
            .filter(|p| !matches!(p.entry, 11199 | 15224))
            // Totem::Update keeps an elemental totem idle even while its owner moves.
            .filter(|p| {
                crate::creatures::eventai::mobility::totem_slot(self.ctx, p.guid).is_none()
                    || crate::spell::charm::is_charmed(self.ctx, p.guid)
            })
            // Pet corpse decay belongs to pet care. A dead pet neither follows nor attacks.
            .filter(|p| {
                !p.dead
                    || !(crate::creatures::pet_power::is_character_pet(p)
                        || crate::creatures::guardian::is_guardian(self.ctx, p.guid))
            })
            // An owner between maps has no entity, so its pet waits rather than being dismissed.
            .filter(|p| {
                !(crate::creatures::pet_power::is_character_pet(p)
                    && crate::native::is_world_porting(self.ctx, p.owner_guid))
            })
            .map(|p| {
                let (pet_at, _, pet_moving) = self.follow_pose(&p);
                let mini = crate::creatures::mini_pet::is_mini_pet(p.guid, p.owner_guid);
                let guardian = crate::creatures::guardian::is_guardian(self.ctx, p.guid)
                    && !crate::spell::charm::is_charmed(self.ctx, p.guid);
                let victim = melee
                    .attacker_guid()
                    .find(p.guid)
                    .map(|row| row.target_guid);
                let (command, react, attack_target, command_follow, resume_follow) = if mini {
                    (PetOrder::Follow, PetReact::Passive, 0, false, false)
                } else if guardian {
                    let own_victim = crate::threat::top_threat_target(self.ctx, p.guid)
                        .or(victim)
                        .filter(|target| pet::may_attack(self.ctx, p.owner_guid, p.guid, *target));
                    let state = self
                        .ctx
                        .db
                        .game_creature_ai_state()
                        .creature_guid()
                        .find(p.guid);
                    let react = state
                        .as_ref()
                        .map_or(pet::REACT_AGGRESSIVE, |row| row.react_state);
                    let movement = if state.is_some_and(|row| row.guardian_stay) {
                        let stay = if p.entry == 15901 {
                            crate::creatures::patrol::summon_home(self.ctx, p.guid)
                                .map_or(pet_at, |home| home.at)
                        } else {
                            pet_at
                        };
                        PetOrder::Stay(stay)
                    } else {
                        PetOrder::Follow
                    };
                    (
                        movement,
                        PetReact::of(react),
                        own_victim.unwrap_or(0),
                        false,
                        false,
                    )
                } else {
                    let row = pet::current_orders(self.ctx, p.owner_guid);
                    let movement = if row.command == pet::CMD_STAY {
                        let stay = row
                            .stay
                            .filter(|at| at.map_id == p.map_id && at.instance_id == p.instance_id);
                        PetOrder::Stay(stay.map_or(pet_at, |at| Point {
                            x: at.x,
                            y: at.y,
                            z: at.z,
                        }))
                    } else {
                        PetOrder::Follow
                    };
                    (
                        movement,
                        PetReact::of(row.react),
                        row.command_target,
                        row.command_follow,
                        row.resume_follow,
                    )
                };
                Pet {
                    guid: p.guid,
                    at: pet_at,
                    map_id: p.map_id,
                    instance_id: p.instance_id,
                    owner: crate::pass::unit(self.ctx, p.owner_guid)
                        .filter(|o| !o.dead || (guardian && attack_target != 0))
                        .and_then(|o| {
                            let (at, mut orientation, moving) = self.follow_pose(&o);
                            let combined_radii =
                                crate::combat::reach::bounding_radius(self.ctx, &o)
                                    + crate::combat::reach::bounding_radius(self.ctx, &p);
                            if mini {
                                // Pet::Update measures the leash from the edges of both models.
                                if !crate::helpers::in_same_partition(&p, o.map_id, o.instance_id)
                                    || super::dist_sq(at, pet_at)
                                        >= (120.0 + combined_radii).powi(2)
                                {
                                    return None;
                                }
                                // MINI_PET_FOLLOW_ANGLE is π, a quarter turn past PET_FOLLOW_ANGLE.
                                orientation += std::f32::consts::FRAC_PI_2;
                            }
                            if guardian && (o.map_id != p.map_id || o.instance_id != p.instance_id)
                            {
                                return None;
                            }
                            // Pet::Update unsummons a pet more than 120 yd from its owner on the
                            // same map; a possessed pet is suppressed before this matters. A
                            // following pet gets that far only when its owner teleports, which
                            // vmangos answers by summoning it again; here it follows instead.
                            let leashed = guardian
                                || command != PetOrder::Follow
                                || victim.is_some()
                                || attack_target != 0;
                            if leashed
                                && crate::helpers::in_same_partition(&p, o.map_id, o.instance_id)
                                && super::dist_sq(at, pet_at) > 120.0 * 120.0
                            {
                                return None;
                            }
                            use lyracore_shared::movement_flags as mv;
                            let player_pet = crate::creatures::pet_power::is_character_pet(&p);
                            let deck_radius = (player_pet
                                && p.movement_flags & o.movement_flags & mv::ON_TRANSPORT != 0)
                                .then(|| crate::combat::reach::bounding_radius(self.ctx, &o));
                            let (follow_at, orientation) = if player_pet
                                && moving
                                && o.last_move_ms != 0
                                && o.movement_flags & mv::ON_TRANSPORT == 0
                            {
                                let age = movement_age_ms(
                                    crate::time::now_micros(self.ctx),
                                    o.movement_received_micros,
                                );
                                self.project_movement(
                                    &o,
                                    at,
                                    orientation,
                                    lead_seconds(age, 500, u32::MAX),
                                )
                            } else {
                                (at, orientation)
                            };
                            Some(PetOwner {
                                follow_at,
                                deck_radius,
                                guid: o.guid,
                                at,
                                orientation,
                                combined_radii,
                                either_moving: moving || pet_moving,
                                map_id: o.map_id,
                                instance_id: o.instance_id,
                                combat_target: pet::owner_combat_target(self.ctx, &o, guardian),
                            })
                        }),
                    dead: p.dead,
                    suppressed: p.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED
                        != 0
                        || (guardian && crate::creatures::guardian_scripts::stationary(p.entry))
                        || (mini && crate::creatures::minion_casts::drinking(self.ctx, &p))
                        || (guardian && eventai::movement::script_follow(self.ctx, &p).is_some())
                        || crate::spell::is_self_movement_suppressed(self.ctx, p.guid),
                    casting: pet_spell::has_bar(&p)
                        && crate::spell::is_non_melee_spell_casting(self.ctx, p.guid),
                    command,
                    attack_target,
                    command_follow,
                    resume_follow,
                    player_pet: crate::creatures::pet_power::is_character_pet(&p),
                    in_combat: p.unit_flags & constants::unit_flags::IN_COMBAT != 0,
                    react,
                    victim,
                }
            })
            .collect()
    }
    fn pet_may_attack(&self, pet: &Pet, target: u64) -> bool {
        let Some(owner) = pet.owner else { return false };
        if target == 0 {
            return false;
        }
        // PetAI::_needToStop checks validity, without the acquisition rules of CanAttack.
        if target == pet.attack_target
            || (pet.player_pet && pet.victim == Some(target))
            || crate::creatures::guardian::is_guardian(self.ctx, pet.guid)
        {
            return pet::may_attack(self.ctx, owner.guid, pet.guid, target);
        }
        let entities = self.ctx.db.game_world_entity();
        let (Some(unit), Some(owner), Some(victim)) = (
            entities.guid().find(pet.guid),
            entities.guid().find(owner.guid),
            entities.guid().find(target),
        ) else {
            return false;
        };
        pet_spell::can_attack(self.ctx, &unit, &owner, &victim)
    }
    fn attacker_of(&self, pet: &Pet, defended: u64) -> Option<u64> {
        if !super::incoming_attack(pet, false) {
            return None;
        }
        let attacks = self.ctx.db.game_melee_attack();
        let mut incoming = attacks.by_target().filter(&defended).peekable();
        incoming.peek()?;
        let entities = self.ctx.db.game_world_entity();
        let owner = entities.guid().find(pet.owner?.guid)?;
        if !owner.is_player()
            || crate::creatures::guardian::is_guardian(self.ctx, pet.guid)
            || (defended == owner.guid && owner.unit_flags & constants::unit_flags::IN_COMBAT == 0)
        {
            return None;
        }
        let unit = entities.guid().find(pet.guid)?;
        let mut attackers: Vec<_> = incoming.map(|attack| attack.attacker_guid).collect();
        attackers.sort_unstable();
        attackers
            .into_iter()
            .filter_map(|attacker| entities.guid().find(attacker))
            .find(|attacker| {
                attacker.unit_flags & constants::unit_flags::IN_COMBAT != 0
                    && pet_spell::can_attack(self.ctx, &unit, &owner, attacker)
            })
            .map(|attacker| attacker.guid)
    }
    fn nearest_hostile_to(&self, pet: &Pet) -> Option<u64> {
        pet.owner
            .and_then(|o| crate::creatures::pet::nearest_hostile_for(self.ctx, o.guid, pet.guid))
    }
    fn reached_owner(&mut self, owner: u64) {
        pet::reached_owner(self.ctx, owner);
    }
    fn cancel_attack_order(&mut self, owner: u64) {
        self.combat_rows.forget();
        pet::cancel_attack_order(self.ctx, owner);
    }
    fn take_victim(&mut self, guid: u64, victim: u64) {
        self.combat_rows.forget();
        pet::take_victim(self.ctx, guid, victim);
    }
    fn stand_down(&mut self, guid: u64) {
        self.combat_rows.forget();
        pet::call_off(self.ctx, guid);
    }
    fn dismiss(&mut self, guid: u64) {
        self.combat_rows.forget();
        pet::despawn_pet(self.ctx, guid);
    }
    fn restage(&mut self, guid: u64, at: Point, map_id: u32, instance_id: u64, now_ms: u32) {
        self.combat_rows.forget();
        crate::spell::break_channel(self.ctx, guid);
        let entities = self.ctx.db.game_world_entity();
        let Some(mut p) = entities.guid().find(guid) else {
            return;
        };
        p.map_id = map_id;
        p.instance_id = instance_id;
        p.place(at.x, at.y, at.z, MoveClock::At(now_ms))
            .unexplored();
        p.update(self.ctx);
        // A leg from before the restage would carry the pet back along it.
        leg::halt_at(self.ctx, guid, map_id, instance_id, (at.x, at.y, at.z));
    }
    fn watch_autocast(&mut self, guid: u64) {
        pet_spell::watch_autocast(self.ctx, guid);
    }
}

pub(crate) fn visit_autocaster(ctx: &ReducerContext, pet: u64, now: u64) {
    super::pet_autocast::visit(&mut CtxWorld::between_ticks(ctx), pet, now);
}

impl PetAutocastSink for CtxWorld<'_> {
    fn due_autocasters(&self, scope: &TickScope, now_micros: u64) -> Vec<u64> {
        let entities = self.ctx.db.game_world_entity();
        pet_spell::refresh_allies(self.ctx, scope, now_micros);
        pet_spell::due_autocasts(self.ctx, now_micros)
            .into_iter()
            .filter(|guid| {
                entities
                    .guid()
                    .find(guid)
                    .is_none_or(|pet| scope.covers(pet.instance_id))
            })
            .collect()
    }
    fn autocast_state(&self, pet: u64) -> AutocastState {
        pet_spell::autocast_state(self.ctx, pet)
    }
    fn autocasts(&self, pet: u64) -> Autocasts {
        pet_spell::autocasts(self.ctx, pet)
    }
    fn autocast_roll(&self, pet: u64) -> u32 {
        crate::conformance_rolls::draw(self.ctx, crate::conformance_rolls::RollStream::Caster(pet))
    }
    fn start_autocast(&mut self, pet: u64, spell_id: u32, target: u64) -> Option<u64> {
        self.combat_rows.forget();
        pet_spell::start_autocast(self.ctx, pet, spell_id, target)
    }
    fn set_autocast_due(&mut self, pet: u64, due_micros: u64) {
        pet_spell::set_autocast_due(self.ctx, pet, due_micros);
    }
    fn drop_autocaster(&mut self, pet: u64) {
        pet_spell::stop_autocast(self.ctx, pet);
    }
}

impl CreatureWorld for CtxWorld<'_> {
    fn awake_creatures(&self, scope: &TickScope, sense: bool) -> TickSweep {
        tick::active_cell_creatures(self.ctx, scope, sense)
    }
    fn run_relocation_scripts(&mut self, awake: &Awake) {
        self.combat_rows.forget();
        crate::creatures::cauldron::update(self.ctx, awake);
    }
    fn run_due_world_maintenance(&mut self) -> Vec<(&'static str, u64)> {
        self.combat_rows.forget();
        vec![
            ("energy*", crate::combat::regenerate_energy(self.ctx) as u64),
            ("play_time*", crate::native::play_time::due(self.ctx) as u64),
            (
                "focus*",
                crate::creatures::pet_power::regenerate_due(self.ctx) as u64,
            ),
            (
                "core_hound*",
                crate::instance::molten_core::core_hound::due(self.ctx) as u64,
            ),
            (
                "scholomance*",
                crate::encounter::dungeons::scholomance::due(self.ctx) as u64,
            ),
            ("decay*", tick::pass_decay(self.ctx) as u64),
            ("respawn*", tick::pass_respawn(self.ctx) as u64),
            (
                "go_ai*",
                crate::gameobject::lifecycle::advance(self.ctx) as u64,
            ),
        ]
    }
    fn evaluate_eventai(&mut self, request: EventAiRequest<'_>) -> u64 {
        let melee = self.combat_rows.melee(self.ctx);
        self.combat_rows.forget();
        eventai::evaluate_with_melee_rows(self.ctx, request, melee)
    }
    fn run_package_passes(&mut self) {
        self.combat_rows.forget();
        crate::hooks::run_package_tick_passes(self.ctx);
    }
    fn pass_timer(&self, pass: &'static str) -> Option<super::PassTimer> {
        self.profile.then(|| super::PassTimer::start(pass))
    }
}

#[cfg(test)]
mod spell_target_tests {
    use super::*;

    #[test]
    fn an_always_run_creature_runs_its_idle_movement_unless_a_script_says_walk() {
        use AuthoredWalkingMode::{Inherit, RunByDefault, WalkByDefault};
        assert_eq!(idle_gait_for(None, true, Gait::Walk), Gait::Run);
        assert_eq!(idle_gait_for(Some(Inherit), true, Gait::Walk), Gait::Run);
        assert_eq!(idle_gait_for(None, false, Gait::Walk), Gait::Walk);
        assert_eq!(idle_gait_for(None, false, Gait::Run), Gait::Run);
        assert_eq!(
            idle_gait_for(Some(WalkByDefault), true, Gait::Run),
            Gait::Walk
        );
        assert_eq!(
            idle_gait_for(Some(RunByDefault), false, Gait::Walk),
            Gait::Run
        );
    }

    fn body(x: f32, z: f32) -> MeleeBody {
        MeleeBody {
            x,
            y: 0.0,
            z,
            combat_reach: 1.5,
            is_character: false,
            moving: false,
        }
    }

    #[test]
    fn creature_casts_require_the_imported_resource_for_burn_and_scripted_drain() {
        use lyracore_shared::packing::power_type::{ENERGY, MANA};
        use lyracore_shared::spell::taxonomy::{
            A_PERIODIC_ENERGIZE, E_POWER_BURN, E_SCRIPTED, P_POWER_TYPE,
        };
        for (kind, p1) in [
            (E_SCRIPTED, 0),
            (E_POWER_BURN, 50),
            (A_PERIODIC_ENERGIZE, 162),
        ] {
            let mut effect = crate::SpellEffect::blank(1, 0);
            effect.kind = kind;
            effect.p0_kind = P_POWER_TYPE;
            effect.p0 = i32::from(ENERGY);
            effect.p1 = p1;
            let effects = [effect];
            assert!(!target_power_type_valid(&effects, MANA));
            assert!(target_power_type_valid(&effects, ENERGY));
        }
    }

    #[test]
    fn a_spell_that_only_drains_or_burns_mana_has_nothing_to_do_on_a_target_without_mana() {
        use lyracore_shared::packing::power_type::{ENERGY, HAPPINESS, MANA, RAGE};
        use lyracore_shared::spell::taxonomy::{
            A_PERIODIC_ENERGIZE, E_DAMAGE, E_DRAIN_HAPPINESS, E_DRAIN_MANA, E_POWER_BURN,
        };
        let effect = |kind: u8, p0: i32, p1: i32| crate::SpellEffect {
            kind,
            p0,
            p1,
            ..crate::SpellEffect::blank(1, 0)
        };
        let mana_burn = [effect(E_POWER_BURN, 0, 50)];
        assert!(target_power_type_valid(&mana_burn, MANA));
        assert!(!target_power_type_valid(&mana_burn, RAGE));
        let drain_mana = [effect(E_DRAIN_MANA, 0, 100)];
        assert!(!target_power_type_valid(&drain_mana, ENERGY));
        assert!(target_power_type_valid(
            &[effect(E_DRAIN_HAPPINESS, 0, 0)],
            HAPPINESS
        ));
        let mana_leech = [effect(A_PERIODIC_ENERGIZE, i32::from(MANA), -1)];
        assert!(target_power_type_valid(&mana_leech, MANA));
        assert!(!target_power_type_valid(&mana_leech, RAGE));
        // A periodic energize restores power and asks nothing of the target.
        assert!(target_power_type_valid(
            &[effect(A_PERIODIC_ENERGIZE, i32::from(MANA), 0)],
            RAGE
        ));
        // Any other effect gives the spell something to do.
        assert!(target_power_type_valid(
            &[effect(E_POWER_BURN, 0, 50), effect(E_DAMAGE, 0, 0)],
            RAGE
        ));
        assert!(target_power_type_valid(&[], RAGE));
    }

    #[test]
    fn dismount_requires_mount_mechanic_immunity_even_with_both_polarities() {
        let mut effect = crate::SpellEffect::blank(1, 0);
        effect.kind = lyracore_shared::spell::taxonomy::A_IMMUNITY;
        effect.p0 = 21;
        effect.p1 = 77 | 0x100;
        assert!(dismounts(&effect));
        effect.p1 = 147;
        assert!(!dismounts(&effect));
        effect.p1 = 77;
        effect.p0 = 5;
        assert!(!dismounts(&effect));
    }

    #[test]
    fn a_threat_spell_includes_its_minimum_but_excludes_its_maximum() {
        for (index, min, max) in [(54, 5.0, 30), (95, 8.0, 25), (9, 10.0, 30), (136, 30.0, 80)] {
            let reach = SpellReach::of(index, max);
            let within =
                |distance| reach.includes(distance, &body(0.0, 0.0), &body(distance + 3.0, 0.0));
            assert!(!within(min - 0.01));
            assert!(within(min));
            assert!(within(max as f32 - 0.01));
            assert!(!within(max as f32));
        }
    }

    #[test]
    fn combat_range_ignores_height_but_an_ordinary_five_yard_spell_does_not() {
        let (caster, target) = (body(0.0, 0.0), body(1.0, 10.0));
        assert!(!in_melee_reach(&caster, &target));
        assert!(SpellReach::of(2, 5).includes(7.05, &caster, &target));
        assert!(!SpellReach::of(12, 5).includes(7.05, &caster, &target));
        assert!(SpellReach::of(13, 50_000).includes(60_000.0, &caster, &target));
    }

    #[test]
    fn a_self_only_spell_uses_the_first_radius_before_following_triggers() {
        let reach = SpellReach::self_only(
            21909,
            |id| match id {
                21868 => Some(0),
                42 => Some(30),
                _ => None,
            },
            |id| match id {
                21909 => vec![(0, 0.0, 21868), (1, 0.0, 21909), (2, 0.0, 404)],
                21868 => vec![(2, 20.0, 0), (0, 0.0, 42), (1, 10.0, 0)],
                _ => unreachable!(),
            },
        );
        let within =
            |distance| reach.includes(distance, &body(0.0, 0.0), &body(distance + 3.0, 0.0));
        assert!(within(10.0));
        assert!(!within(10.01));

        let ranged = SpellReach::self_only(
            1,
            |id| match id {
                2 => Some(15),
                3 => Some(30),
                _ => None,
            },
            |_| vec![(0, 0.0, 2), (1, 0.0, 3)],
        );
        assert!(ranged.includes(29.0, &body(0.0, 0.0), &body(32.0, 0.0)));
        assert!(!ranged.includes(30.0, &body(0.0, 0.0), &body(33.0, 0.0)));
    }

    #[test]
    fn pets_and_guardians_pass_the_pet_flag_but_ownership_alone_does_not() {
        let owner = 7;
        assert!(is_pet(pet::pet_guid_for(owner), owner, || false));
        assert!(is_pet(88, owner, || true));
        assert!(!is_pet(88, owner, || false));
        assert!(!is_pet(88, 0, || false));
    }

    #[test]
    fn only_frost_roots_add_controlled_friends() {
        use crate::spell::{A_CONTROL, M_ROOT};
        assert!(frozen_root(A_CONTROL, M_ROOT, || 0x10));
        assert!(!frozen_root(A_CONTROL, M_ROOT, || 0x08));
        assert!(!frozen_root(0, M_ROOT, || 0x10));
    }

    #[test]
    fn threat_selection_rejects_spawn_unattackable_taxi_and_unselectable_flags() {
        assert!(selectable_for_attack(constants::unit_flags::IN_COMBAT));
        for flag in [0x2, 0x80, 0x10000, 0x100000, 0x2000000] {
            assert!(!selectable_for_attack(flag));
        }
    }
}
