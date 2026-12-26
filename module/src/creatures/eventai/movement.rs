use spacetimedb::{table, ReducerContext, Table};

use super::edges::game_creature_ai_returning_home;
use super::mobility::game_creature_ai_summon_origin;
use super::{DefinitionRevision, HomePose, IdleMovementIntent, MovementOperation, WalkingMode};
use super::{RelayForcedMovement, RelayMovement};
use crate::creatures::ai::{leg_in_flight, wait_ends_ms};
use crate::creatures::patrol::game_creature_script_waypoint;
use crate::creatures::tick::game_creature_spline;
use crate::{game_creature_spawn, game_creature_waypoint, game_world_entity};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthoredIdleMovement {
    InheritSpawn,
    Stationary,
    RandomAroundHomePosition,
    RandomAroundCurrentPosition,
    Patrol,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthoredWalkingMode {
    Inherit,
    RunByDefault,
    WalkByDefault,
    RunWhileChasing,
    WalkWhileChasing,
}

#[table(
    accessor = game_creature_ai_movement_intent,
    name = "volatile_game_creature_ai_movement_intent",
)]
#[derive(Clone)]
pub struct CreatureAiMovementIntent {
    #[primary_key]
    #[unique]
    pub creature_guid: u64,
    pub definition_revision: u64,
    pub creature_entry: u32,
    pub map_id: u32,
    pub instance_id: u64,
    pub idle: AuthoredIdleMovement,
    pub idle_active: bool,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub anchor_z: f32,
    pub random_radius_yd: f32,
    pub path_id: u32,
    pub patrol_paused: bool,
    pub combat_movement_active: bool,
    pub combat_movement_enabled: bool,
    pub follow_movement_active: bool,
    pub follow_movement_enabled: bool,
    pub walking: AuthoredWalkingMode,
    pub immobilized: bool,
    pub immobilized_combat_only: bool,
    pub facing_pending: bool,
    pub facing_reset: bool,
    pub facing_target_guid: u64,
    /// For command 60, path_id names the owner in this waypoint store.
    #[default(0u8)]
    pub script_origin: u8,
    #[default(false)]
    pub script_repeat: bool,
    #[default(None::<HomePose>)]
    pub home: Option<HomePose>,
    #[default(None::<u32>)]
    pub default_wander_yd: Option<u32>,
    #[default(None::<IdleMovementIntent>)]
    pub default_idle: Option<IdleMovementIntent>,
    #[default(None::<SuspendedIdle>)]
    pub bottom: Option<SuspendedIdle>,
}

/// Idle, random and waypoint generators do not pop individually. Clear(false)
/// drops everything above the bottom, whereas a one-shot completion initializes
/// a fresh default. Only the bottom and current generators can resume.
#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct SuspendedIdle {
    idle: AuthoredIdleMovement,
    anchor_x: f32,
    anchor_y: f32,
    anchor_z: f32,
    radius: f32,
    path_id: u32,
    origin: u8,
    repeat: bool,
    paused: bool,
    cursor: u64,
    reached: u64,
}

impl CreatureAiMovementIntent {
    /// Whether the creature moves as its spawn says, with no order left to carry out.
    pub(in crate::creatures) fn follows_its_spawn(&self) -> bool {
        !self.idle_active
            && self.script_origin == 0
            && !self.patrol_paused
            && !self.follow_movement_active
            && !self.immobilized
            && !self.facing_pending
    }

    fn restore(&mut self, base: SuspendedIdle) {
        self.idle = base.idle;
        self.idle_active = base.idle != AuthoredIdleMovement::InheritSpawn;
        self.anchor_x = base.anchor_x;
        self.anchor_y = base.anchor_y;
        self.anchor_z = base.anchor_z;
        self.random_radius_yd = base.radius;
        self.path_id = base.path_id;
        self.script_origin = base.origin;
        self.script_repeat = base.repeat;
        self.patrol_paused = base.paused;
    }

    fn suspend(&mut self, ctx: &ReducerContext, cursor: u64) {
        if self.bottom.is_some() {
            return;
        }
        self.bottom = Some(SuspendedIdle {
            idle: self.idle,
            anchor_x: self.anchor_x,
            anchor_y: self.anchor_y,
            anchor_z: self.anchor_z,
            radius: self.random_radius_yd,
            path_id: self.path_id,
            origin: self.script_origin,
            repeat: self.script_repeat,
            paused: self.patrol_paused,
            cursor,
            reached: crate::creatures::patrol::progress(ctx, self.creature_guid).reached,
        });
    }
}

pub(crate) fn restore_bottom(ctx: &ReducerContext, guid: u64) {
    let table = ctx.db.game_creature_ai_movement_intent();
    let Some(mut intent) = table.creature_guid().find(guid) else {
        return;
    };
    let Some(base) = intent.bottom.take() else {
        return;
    };
    intent.restore(base);
    table.creature_guid().update(intent);
    crate::creatures::patrol::forget(ctx, guid);
    crate::creatures::patrol::take_step(
        ctx,
        guid,
        crate::creatures::cycle::PatrolStep {
            cursor: base.cursor,
            hold_ms: 0,
            facing: None,
            script_id: 0,
            progress: crate::creatures::cycle::PatrolProgress {
                reached: base.reached,
                ..Default::default()
            },
        },
    );
    if base.reached == 0 {
        crate::creatures::patrol::forget(ctx, guid);
    }
}

/// vmangos `MotionMaster::MoveFollow` from script command 20 motion type 15. The follow sits
/// above the creature's own movement until another motion replaces it, combat ends, the creature
/// returns home or the target leaves its map.
#[table(accessor = game_creature_script_follow, name = "volatile_game_creature_script_follow")]
pub struct CreatureScriptFollow {
    #[primary_key]
    pub creature_guid: u64,
    pub target_guid: u64,
    /// The gap between both model edges.
    pub offset_yd: f32,
    /// Radians from the target's facing.
    pub angle: f32,
    /// Command 93 remembers the escort independently of the current motion.
    #[default(0u64)]
    pub escort_guid: u64,
    #[default(false)]
    pub chase: bool,
}

impl CreatureScriptFollow {
    fn resume_escort(&mut self) -> bool {
        if self.escort_guid == 0 {
            return false;
        }
        self.chase = false;
        self.target_guid = self.escort_guid;
        self.offset_yd = 2.0;
        self.angle = std::f32::consts::PI;
        true
    }
}

crate::outside_table_catalog!(game_creature_script_follow);

#[table(
    accessor = game_creature_ai_movement_path_waypoint,
    index(accessor = by_subject, btree(columns = [creature_entry, map_id, path_id]))
)]
pub struct CreatureAiMovementPathWaypoint {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub map_id: u32,
    pub path_id: u32,
    pub point: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl super::HomePosition {
    pub(crate) fn resolve(self, current: [f32; 4]) -> Option<HomePose> {
        let pose = match self {
            Self::Provided(pose) => pose,
            Self::Current => {
                let [x, y, z, facing] = current.map(f32::to_bits);
                HomePose { x, y, z, facing }
            }
            Self::Reset => return None,
        };
        // Creature::GetRespawnCoord falls back to spawn or summon near the X origin.
        (f32::from_bits(pose.x).abs() > 0.1).then_some(pose)
    }
}

impl HomePose {
    pub(crate) fn point(self) -> crate::creatures::cycle::Point {
        crate::creatures::cycle::Point {
            x: f32::from_bits(self.x),
            y: f32::from_bits(self.y),
            z: f32::from_bits(self.z),
        }
    }
}

fn interaction_deadline(now: u32, waiting_until: u32, flags: u32) -> Option<u32> {
    (flags & lyracore_shared::constants::creature_extra::NO_MOVEMENT_PAUSE == 0).then(|| {
        let left_ms = if leg_in_flight(now, waiting_until) {
            waiting_until.wrapping_sub(now)
        } else {
            0
        };
        wait_ends_ms(now, left_ms.max(180_000))
    })
}

/// Creature::PauseOutOfCombatMovement pauses the current random or waypoint generator.
pub(crate) fn pause_for_interaction(ctx: &ReducerContext, creature: &crate::WorldEntity) {
    use crate::game_creature_template;
    let guid = creature.guid;
    if creature.in_combat()
        || crate::combat::is_engaged(ctx, guid)
        || returning_home(ctx, guid)
        || follow_target(ctx, creature).is_some()
        || ctx
            .db
            .game_creature_script_follow()
            .creature_guid()
            .find(guid)
            .is_some_and(|row| row.target_guid != 0)
        || ctx
            .db
            .game_creature_spline()
            .guid()
            .find(guid)
            .is_some_and(|s| s.inform_point.is_some() || s.back_off_from != 0)
    {
        return;
    }
    let moving = intent_of(ctx, creature)
        .filter(|i| i.idle_active)
        .map_or_else(
            || {
                ctx.db
                    .game_creature_spawn()
                    .guid()
                    .find(guid)
                    .is_some_and(|s| {
                        matches!(
                            s.movement_type,
                            crate::creatures::MOVEMENT_RANDOM | crate::creatures::MOVEMENT_WAYPOINT
                        )
                    })
            },
            |i| {
                matches!(
                    i.idle,
                    AuthoredIdleMovement::Patrol
                        | AuthoredIdleMovement::RandomAroundHomePosition
                        | AuthoredIdleMovement::RandomAroundCurrentPosition
                )
            },
        );
    if !moving {
        return;
    }
    let flags = ctx
        .db
        .game_creature_template()
        .entry()
        .find(creature.entry)
        .map_or(0, |t| t.extra_flags);
    let Some(end) = interaction_deadline(crate::time::now_ms_u32(ctx), creature.leg_ends_ms, flags)
    else {
        return;
    };
    let Some(mut mover) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    crate::creatures::leg::stop(ctx, &mut mover);
    mover.leg_ends_ms = end;
    mover.update(ctx);
}

#[test]
fn interaction_extends_short_waits_and_respects_no_movement_pause() {
    assert_eq!(interaction_deadline(200, 500, 0), Some(180200));
    assert_eq!(interaction_deadline(200, 200000, 0), Some(200000));
    assert_eq!(interaction_deadline(200, 500, 32), None);
}

#[test]
fn an_interaction_pauses_a_creature_across_the_clock_wrap() {
    let before = u32::MAX - 999;
    assert_eq!(interaction_deadline(before, 0, 0), Some(179_000));
    assert_eq!(interaction_deadline(before, 500, 0), Some(179_000));
    assert_eq!(interaction_deadline(before, 200_000, 0), Some(200_000));
    assert_eq!(interaction_deadline(1_000, before, 0), Some(181_000));
}

fn same_idle(
    ctx: &ReducerContext,
    intent: &CreatureAiMovementIntent,
    idle: IdleMovementIntent,
) -> bool {
    let current = if intent.idle_active {
        intent.idle
    } else if path_exists(ctx, intent.creature_guid, 0) {
        AuthoredIdleMovement::Patrol
    } else if ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(intent.creature_guid)
        .is_some_and(|spawn| spawn.movement_type == crate::creatures::MOVEMENT_RANDOM)
    {
        AuthoredIdleMovement::RandomAroundHomePosition
    } else {
        AuthoredIdleMovement::Stationary
    };
    matches!(
        (current, idle),
        (
            AuthoredIdleMovement::Stationary,
            IdleMovementIntent::Stationary
        ) | (AuthoredIdleMovement::Patrol, IdleMovementIntent::Patrol(_))
            | (
                AuthoredIdleMovement::RandomAroundHomePosition
                    | AuthoredIdleMovement::RandomAroundCurrentPosition,
                IdleMovementIntent::RandomAroundHomePosition(_)
            )
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep movement operation dispatch together with its motion state transitions"
)]
pub(crate) fn apply(
    ctx: &ReducerContext,
    creature_guid: u64,
    revision: DefinitionRevision,
    operation: MovementOperation,
) -> bool {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    if matches!(
        operation,
        MovementOperation::SetHome(_) | MovementOperation::SetDefault(_)
    ) && !super::runs_eventai(ctx, &creature)
    {
        return false;
    }
    let at = crate::world::position(ctx, &creature);
    let table = ctx.db.game_creature_ai_movement_intent();
    let mut intent = table
        .creature_guid()
        .find(creature_guid)
        .filter(|intent| {
            intent.definition_revision == revision.value && same_subject(intent, &creature)
        })
        .unwrap_or_else(|| empty_intent(creature_guid, revision, &creature, at));

    match operation {
        MovementOperation::SetHome(home) => intent.home = home.resolve(at.pose()),
        MovementOperation::ReplaceIdle(idle)
        | MovementOperation::PushIdle(idle)
        | MovementOperation::SetDefault(super::DefaultMovement { idle, .. }) => {
            if creature.dead && !matches!(operation, MovementOperation::SetDefault(_)) {
                return false;
            }
            let path_id = match idle {
                IdleMovementIntent::Patrol(patrol) => patrol.path_id,
                _ => 0,
            };
            if matches!(operation, MovementOperation::ReplaceIdle(_))
                && matches!(idle, IdleMovementIntent::Patrol(_))
                && !path_exists(ctx, creature_guid, path_id)
            {
                return false;
            }
            if let MovementOperation::SetDefault(default) = operation {
                intent.default_idle = Some(idle);
                if let IdleMovementIntent::RandomAroundHomePosition(random) = idle {
                    intent.default_wander_yd = Some(random.radius_yd);
                }
                if !creature.dead {
                    // InitializeNewDefault reinstalls the current generator above
                    // the new default when their types differ.
                    let busy = crate::combat::is_engaged(ctx, creature_guid)
                        || returning_home(ctx, creature_guid)
                        || ctx
                            .db
                            .game_creature_script_follow()
                            .creature_guid()
                            .find(creature_guid)
                            .is_some_and(|f| f.target_guid != 0)
                        || ctx
                            .db
                            .game_creature_spline()
                            .guid()
                            .find(creature_guid)
                            .is_some_and(|s| s.inform_point.is_some() || s.back_off_from != 0);
                    let base = default_generator(ctx, &creature, idle);
                    if !busy && !same_idle(ctx, &intent, idle) {
                        intent.bottom = Some(base);
                    } else if busy || default.always_replace || intent.bottom.is_some() {
                        intent.bottom = None;
                        intent.restore(base);
                        crate::creatures::patrol::forget(ctx, creature_guid);
                        let mut creature = creature;
                        creature.wp_target = base.cursor;
                        if !busy {
                            creature.leg_ends_ms = 0;
                            if crate::creatures::leg::place_where_rendered(ctx, &mut creature) {
                                crate::creatures::leg::halt(ctx, &creature);
                            }
                        }
                        creature.update(ctx);
                    }
                }
            } else {
                if matches!(operation, MovementOperation::PushIdle(_)) {
                    intent.suspend(ctx, creature.wp_target);
                } else {
                    intent.bottom = None;
                }
                // MoveIdle, MoveRandom and MoveWaypoint replace a scripted follow.
                replace_motion(ctx, creature_guid);
                // A waypoint script can run after the patrol launched its next leg.
                if !matches!(idle, IdleMovementIntent::Patrol(_)) {
                    crate::creatures::patrol::resume(ctx, creature_guid);
                }
                if intent.script_origin != 0 {
                    crate::creatures::patrol::forget(ctx, creature_guid);
                }
                intent.idle_active = true;
                intent.patrol_paused = false;
                intent.script_origin = 0;
                intent.script_repeat = false;
                intent.path_id = path_id;
                intent.idle = match idle {
                    IdleMovementIntent::Stationary => AuthoredIdleMovement::Stationary,
                    IdleMovementIntent::RandomAroundHomePosition(random) => {
                        intent.random_radius_yd = random.radius_yd as f32;
                        AuthoredIdleMovement::RandomAroundHomePosition
                    }
                    IdleMovementIntent::RandomAroundCurrentPosition(random) => {
                        intent.anchor_x = at.x;
                        intent.anchor_y = at.y;
                        intent.anchor_z = at.z;
                        intent.random_radius_yd = random.radius_yd as f32;
                        AuthoredIdleMovement::RandomAroundCurrentPosition
                    }
                    IdleMovementIntent::Patrol(_) => AuthoredIdleMovement::Patrol,
                };
            }
        }
        MovementOperation::StartWaypoints(start) | MovementOperation::PushWaypoints(start) => {
            if matches!(operation, MovementOperation::PushWaypoints(_)) {
                if intent.script_origin != 0
                    || (!intent.idle_active && path_exists(ctx, creature_guid, 0))
                {
                    return false;
                }
                intent.suspend(ctx, creature.wp_target);
            } else {
                intent.bottom = None;
            }
            if creature.dead || !super::runs_eventai(ctx, &creature) {
                return false;
            }
            let route = resolve_path(ctx, &creature, start);
            // A generator with no path stays stopped.
            let (origin, owner, cursor) = route.unwrap_or_default();
            let mut creature = creature;
            if crate::creatures::leg::place_where_rendered(ctx, &mut creature) {
                crate::creatures::leg::halt(ctx, &creature);
            }
            crate::creatures::patrol::forget(ctx, creature_guid);
            end_return(ctx, creature_guid);
            replace_motion(ctx, creature_guid);
            creature.wp_target = cursor;
            creature.leg_ends_ms = wait_ends_ms(crate::time::now_ms_u32(ctx), start.delay_ms);
            creature.update(ctx);
            intent.idle_active = true;
            intent.idle = if route.is_some() {
                AuthoredIdleMovement::Patrol
            } else {
                AuthoredIdleMovement::Stationary
            };
            intent.path_id = owner;
            intent.script_origin = origin;
            intent.script_repeat = start.repeat;
            intent.patrol_paused = false;
            intent.follow_movement_active = false;
            intent.facing_pending = false;
        }
        MovementOperation::SetPatrolPaused(pause) => {
            let authored_patrol = intent.idle_active && intent.idle == AuthoredIdleMovement::Patrol;
            let inherited_spawn_patrol = !intent.idle_active && path_exists(ctx, creature_guid, 0);
            if !authored_patrol && !inherited_spawn_patrol {
                return false;
            }
            intent.patrol_paused = pause.paused;
        }
        MovementOperation::SetCombatMovement(switch) => {
            let enabled = if intent.combat_movement_active {
                intent.combat_movement_enabled
            } else {
                true
            };
            let released = switch.enabled
                && crate::creatures::spell_list::release_movement(ctx, creature_guid);
            if enabled == switch.enabled && !released {
                return false;
            }
            intent.combat_movement_active = true;
            intent.combat_movement_enabled = switch.enabled;
        }
        MovementOperation::SetWalking(mode) => {
            if matches!(mode, WalkingMode::WalkByDefault | WalkingMode::RunByDefault) {
                let walking = matches!(mode, WalkingMode::WalkByDefault);
                let mut creature = creature;
                if crate::spell::charm::set_walk(&mut creature.movement_flags, walking) {
                    creature.update(ctx);
                    crate::native::charm::walk_mode(ctx, creature_guid, walking);
                }
            }
            intent.walking = match mode {
                WalkingMode::RunByDefault => AuthoredWalkingMode::RunByDefault,
                WalkingMode::WalkByDefault => AuthoredWalkingMode::WalkByDefault,
                WalkingMode::RunWhileChasing => AuthoredWalkingMode::RunWhileChasing,
                WalkingMode::WalkWhileChasing => AuthoredWalkingMode::WalkWhileChasing,
            };
        }
        MovementOperation::SetImmobilized(immobilized) => {
            intent.immobilized = immobilized.enabled;
            intent.immobilized_combat_only = immobilized.enabled && immobilized.combat_only;
        }
        MovementOperation::SetFollowMovement(switch) => {
            intent.follow_movement_active = true;
            intent.follow_movement_enabled = switch.enabled;
        }
        MovementOperation::Face(target_guid) => {
            let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
                return false;
            };
            if target.map_id != creature.map_id || target.instance_id != creature.instance_id {
                return false;
            }
            intent.facing_pending = true;
            intent.facing_reset = false;
            intent.facing_target_guid = target_guid;
        }
        MovementOperation::ResetFacing => {
            intent.facing_pending = true;
            intent.facing_reset = true;
            intent.facing_target_guid = 0;
        }
        MovementOperation::SetRangedMode(_) | MovementOperation::Evade(_) => return false,
    }

    match table.creature_guid().find(creature_guid) {
        Some(_) => {
            table.creature_guid().update(intent);
        }
        None => {
            table.insert(intent);
        }
    }
    true
}

fn resolve_path(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    start: super::StartWaypoints,
) -> Option<(u8, u32, u64)> {
    let creature_guid = creature.guid;
    let guid = if start.guid != 0 {
        start.guid
    } else {
        let source = ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(creature_guid)
            .map_or(creature_guid, |spawn| crate::creatures::source_of(&spawn));
        lyracore_shared::guid::creature_spawn_id(source)
    };
    let entry = if start.entry == 0 {
        creature.entry
    } else {
        start.entry
    };
    let points = ctx.db.game_creature_script_waypoint();
    script_start(start.origin, guid, entry, start.point, |origin, owner| {
        points
            .by_path()
            .filter((origin, owner))
            .map(|row| (row.point, row.id))
    })
}

fn default_path(ctx: &ReducerContext, creature: &crate::WorldEntity) -> Option<(u8, u32, u64)> {
    resolve_path(
        ctx,
        creature,
        super::StartWaypoints {
            origin: 0,
            guid: 0,
            entry: 0,
            point: 0,
            delay_ms: 0,
            repeat: true,
        },
    )
}

fn default_generator(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    idle: IdleMovementIntent,
) -> SuspendedIdle {
    let mut base = SuspendedIdle {
        idle: AuthoredIdleMovement::Stationary,
        anchor_x: 0.0,
        anchor_y: 0.0,
        anchor_z: 0.0,
        radius: 0.0,
        path_id: 0,
        origin: 0,
        repeat: false,
        paused: false,
        cursor: 0,
        reached: 0,
    };
    match idle {
        IdleMovementIntent::Stationary => {}
        IdleMovementIntent::Patrol(_) => {
            base.idle = AuthoredIdleMovement::Patrol;
            if let Some((origin, owner, cursor)) = default_path(ctx, creature) {
                base.origin = origin;
                base.path_id = owner;
                base.cursor = cursor;
                base.repeat = true;
            }
        }
        IdleMovementIntent::RandomAroundHomePosition(random)
        | IdleMovementIntent::RandomAroundCurrentPosition(random) => {
            base.idle = AuthoredIdleMovement::RandomAroundHomePosition;
            base.radius = random.radius_yd as f32;
        }
    }
    base
}

/// Default lookup tries the spawn before its template. A missing start point falls
/// back to the first authored point, as in InitializeWaypointPath.
pub(crate) fn script_start<I: Iterator<Item = (u32, u64)>>(
    origin: u8,
    guid: u32,
    entry: u32,
    point: u32,
    mut path: impl FnMut(u8, u32) -> I,
) -> Option<(u8, u32, u64)> {
    [(1, guid), (2, entry), (3, entry)]
        .into_iter()
        .filter(|&(kind, _)| origin == kind || (origin == 0 && kind != 3))
        .find_map(|(kind, owner)| {
            path(kind, owner)
                .min_by_key(|&(number, _)| (point == 0 || number != point, number))
                .map(|(_, id)| (kind, owner, id))
        })
}

#[test]
fn waypoint_stores_are_distinct_and_default_uses_guid_then_entry() {
    let path = |origin, owner| {
        match (origin, owner) {
            (1, 8) => vec![(5, 12), (2, 11)],
            (2, 8) => vec![(1, 13)],
            (3, 8) => vec![(0, 14), (1, 15)],
            _ => vec![],
        }
        .into_iter()
    };
    assert_eq!(script_start(0, 8, 8, 0, path), Some((1, 8, 11)));
    assert_eq!(script_start(0, 7, 8, 0, path), Some((2, 8, 13)));
    assert_eq!(script_start(1, 7, 8, 0, path), None);
    assert_eq!(script_start(1, 8, 7, 5, path), Some((1, 8, 12)));
    assert_eq!(script_start(2, 8, 8, 5, path), Some((2, 8, 13)));
    assert_eq!(script_start(3, 7, 8, 0, path), Some((3, 8, 14)));
    assert_eq!(script_start(3, 7, 8, 1, path), Some((3, 8, 15)));
}

/// MotionMaster::Initialize replaces the current generator while preserving combat settings.
pub(crate) fn initialize_group_motion(ctx: &ReducerContext, guid: u64) {
    replace_motion(ctx, guid);
    let table = ctx.db.game_creature_ai_movement_intent();
    if let Some(mut intent) = table.creature_guid().find(guid) {
        if intent.script_origin != 0 {
            crate::creatures::patrol::forget(ctx, guid);
        }
        intent.idle = AuthoredIdleMovement::InheritSpawn;
        intent.idle_active = false;
        intent.patrol_paused = false;
        intent.path_id = 0;
        intent.script_origin = 0;
        intent.script_repeat = false;
        table.creature_guid().update(intent);
    }
}

pub(crate) fn finish_script_path(ctx: &ReducerContext, guid: u64) {
    let table = ctx.db.game_creature_ai_movement_intent();
    if let Some(mut intent) = table
        .creature_guid()
        .find(guid)
        .filter(|i| i.script_origin != 0 && !i.script_repeat)
    {
        let reached = crate::creatures::patrol::progress(ctx, guid).reached;
        if let Some(row) = ctx.db.game_creature_script_waypoint().id().find(reached) {
            intent.home =
                super::HomePosition::Current.resolve([row.x, row.y, row.z, row.orientation]);
        }
        crate::creatures::patrol::forget(ctx, guid);
        intent.bottom = None;
        if let Some(idle) = intent.default_idle {
            let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) else {
                return;
            };
            let base = default_generator(ctx, &actor, idle);
            intent.restore(base);
            actor.wp_target = base.cursor;
            actor.update(ctx);
        } else {
            intent.script_origin = 0;
            intent.path_id = 0;
            intent.idle_active = false;
            intent.idle = AuthoredIdleMovement::InheritSpawn;
        }
        table.creature_guid().update(intent);
    }
}

pub(crate) fn apply_relay_idle(
    ctx: &ReducerContext,
    creature_guid: u64,
    idle: RelayMovement,
    forced: RelayForcedMovement,
) -> Result<(), String> {
    let revision = super::current_definition_revision(ctx, creature_guid);
    let operation = match idle {
        RelayMovement::Stationary => MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
        RelayMovement::RandomAroundHome(super::relay::RelayRandomMovement { radius_yd }) => {
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
                super::RandomMovementIntent { radius_yd },
            ))
        }
        RelayMovement::RandomAroundCurrent(super::relay::RelayRandomMovement { radius_yd }) => {
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundCurrentPosition(
                super::RandomMovementIntent { radius_yd },
            ))
        }
        RelayMovement::Patrol(super::relay::RelayPatrolMovement { path_id }) => {
            if !path_exists(ctx, creature_guid, path_id) {
                return Err(format!("relay patrol path {path_id} is missing"));
            }
            MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(super::PatrolIntent {
                path_id,
            }))
        }
    };
    if !apply(ctx, creature_guid, revision, operation) {
        return Err(format!(
            "relay movement subject {creature_guid} refused idle movement"
        ));
    }
    if forced != RelayForcedMovement::Inherit {
        apply_relay_walking(ctx, creature_guid, forced)?;
    }
    Ok(())
}

pub(crate) fn apply_relay_walking(
    ctx: &ReducerContext,
    creature_guid: u64,
    movement: RelayForcedMovement,
) -> Result<(), String> {
    let mode = match movement {
        RelayForcedMovement::Inherit => return Ok(()),
        RelayForcedMovement::Walk => WalkingMode::WalkByDefault,
        RelayForcedMovement::Run => WalkingMode::RunByDefault,
    };
    apply(
        ctx,
        creature_guid,
        super::current_definition_revision(ctx, creature_guid),
        MovementOperation::SetWalking(mode),
    )
    .then_some(())
    .ok_or_else(|| format!("relay movement subject {creature_guid} refused walking mode"))
}

pub(in crate::creatures) fn set_idle_gait(ctx: &ReducerContext, creature_guid: u64, runs: bool) {
    let mode = if runs {
        WalkingMode::RunByDefault
    } else {
        WalkingMode::WalkByDefault
    };
    apply(
        ctx,
        creature_guid,
        super::current_definition_revision(ctx, creature_guid),
        MovementOperation::SetWalking(mode),
    );
}

pub(crate) fn apply_relay_patrol_pause(
    ctx: &ReducerContext,
    creature_guid: u64,
    paused: bool,
) -> Result<(), String> {
    apply(
        ctx,
        creature_guid,
        super::current_definition_revision(ctx, creature_guid),
        MovementOperation::SetPatrolPaused(super::PatrolPause { paused }),
    )
    .then_some(())
    .ok_or_else(|| format!("relay movement subject {creature_guid} has no patrol to pause"))
}

pub(crate) fn apply_relay_facing(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: Option<u64>,
) -> Result<(), String> {
    let operation = target_guid.map_or(MovementOperation::ResetFacing, MovementOperation::Face);
    apply(
        ctx,
        creature_guid,
        super::current_definition_revision(ctx, creature_guid),
        operation,
    )
    .then_some(())
    .ok_or_else(|| format!("relay movement subject {creature_guid} refused facing"))
}

pub(crate) fn nearest_player(ctx: &ReducerContext, guid: u64, radius: u32) -> Option<u64> {
    let actor = ctx.db.game_world_entity().guid().find(guid)?;
    let at = crate::world::position(ctx, &actor);
    let range = radius as f32 + crate::combat::reach::bounding_radius(ctx, &actor);
    // Include the adjacent cell for a player whose bounding radius overlaps the search.
    let candidates = crate::helpers::area_candidates(
        ctx,
        actor.map_id,
        actor.instance_id,
        at.x,
        at.y,
        range + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|unit| unit.is_player() && unit.guid != guid && !unit.dead && !unit.godmode)
    .map(|unit| {
        let distance = at.dist_sq(&crate::world::position(ctx, &unit)).sqrt()
            - crate::combat::reach::bounding_radius(ctx, &unit);
        (distance, unit.guid)
    });
    closest_player(range, candidates)
}

pub(crate) fn closest_player(
    range: f32,
    candidates: impl Iterator<Item = (f32, u64)>,
) -> Option<u64> {
    candidates
        .filter(|(distance, _)| *distance < range)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, guid)| guid)
}

pub(super) fn bearing(dx: f32, dy: f32) -> f32 {
    dy.atan2(dx).rem_euclid(std::f32::consts::TAU)
}

/// Unit::SetFacingToObject leaves an active leg alone. SetFacingTo replaces it.
pub(super) fn turn(
    ctx: &ReducerContext,
    guid: u64,
    angle: f32,
    only_stopped: bool,
) -> Result<(), String> {
    use crate::creatures::tick::game_creature_spline;
    let mut actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| !unit.dead && angle.is_finite())
        .ok_or_else(|| format!("invalid turn for {guid}"))?;
    if only_stopped {
        let leg = ctx.db.game_creature_spline().guid().find(guid);
        if crate::world::leg_in_flight(&actor, leg.as_ref(), crate::time::now_micros(ctx)) {
            return Ok(());
        }
    }
    crate::creatures::leg::face(ctx, &mut actor, angle);
    actor.update(ctx);
    Ok(())
}

pub(crate) fn apply_relay_orientation(
    ctx: &ReducerContext,
    creature_guid: u64,
    orientation: f32,
) -> Result<(), String> {
    if !orientation.is_finite() {
        return Err("relay orientation must be finite".to_string());
    }
    let entities = ctx.db.game_world_entity();
    let mut creature = entities
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
        .ok_or_else(|| format!("relay facing subject {creature_guid} is unavailable"))?;
    creature.turn(orientation);
    creature.update(ctx);
    Ok(())
}

pub(crate) fn relay_runs_by_default(ctx: &ReducerContext, creature_guid: u64) -> bool {
    // MoveSplineInit inherits the current WALK_MODE, including the spawn
    // default. A chase-only override is not a script movement order.
    ctx.db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .is_some_and(|unit| unit.movement_flags & lyracore_shared::movement_flags::WALK_MODE == 0)
}

fn empty_intent(
    creature_guid: u64,
    revision: DefinitionRevision,
    creature: &crate::WorldEntity,
    at: crate::world::Position,
) -> CreatureAiMovementIntent {
    CreatureAiMovementIntent {
        creature_guid,
        definition_revision: revision.value,
        creature_entry: creature.entry,
        map_id: creature.map_id,
        instance_id: creature.instance_id,
        idle: AuthoredIdleMovement::InheritSpawn,
        idle_active: false,
        anchor_x: at.x,
        anchor_y: at.y,
        anchor_z: at.z,
        random_radius_yd: 0.0,
        path_id: 0,
        patrol_paused: false,
        combat_movement_active: false,
        combat_movement_enabled: true,
        follow_movement_active: false,
        follow_movement_enabled: true,
        walking: AuthoredWalkingMode::Inherit,
        immobilized: false,
        immobilized_combat_only: false,
        facing_pending: false,
        facing_reset: false,
        facing_target_guid: 0,
        script_origin: 0,
        script_repeat: false,
        home: None,
        default_wander_yd: None,
        default_idle: None,
        bottom: None,
    }
}

fn path_exists(ctx: &ReducerContext, creature_guid: u64, path_id: u32) -> bool {
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    if path_id == 0 {
        return ctx
            .db
            .game_creature_waypoint()
            .by_creature()
            .filter(&creature_guid)
            .next()
            .is_some();
    }
    ctx.db
        .game_creature_ai_movement_path_waypoint()
        .by_subject()
        .filter((creature.entry, creature.map_id, path_id))
        .next()
        .is_some()
}

pub(in crate::creatures) fn resume_combat_movement(ctx: &ReducerContext, guid: u64) {
    let table = ctx.db.game_creature_ai_movement_intent();
    if let Some(mut intent) = table
        .creature_guid()
        .find(guid)
        .filter(|i| i.combat_movement_active && !i.combat_movement_enabled)
    {
        intent.combat_movement_enabled = true;
        table.creature_guid().update(intent);
    }
}

pub(crate) fn intent(ctx: &ReducerContext, creature_guid: u64) -> Option<CreatureAiMovementIntent> {
    let creature = crate::pass::unit(ctx, creature_guid)?;
    intent_of(ctx, &creature)
}

pub(crate) fn intent_of(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
) -> Option<CreatureAiMovementIntent> {
    if !super::runs_eventai(ctx, creature) {
        return None;
    }
    ctx.db
        .game_creature_ai_movement_intent()
        .creature_guid()
        .find(creature.guid)
        .filter(|intent| same_subject(intent, creature))
}

pub(crate) fn explicit_route(
    ctx: &ReducerContext,
    intent: &CreatureAiMovementIntent,
) -> Vec<CreatureAiMovementPathWaypoint> {
    ctx.db
        .game_creature_ai_movement_path_waypoint()
        .by_subject()
        .filter((intent.creature_entry, intent.map_id, intent.path_id))
        .collect()
}

fn same_subject(intent: &CreatureAiMovementIntent, creature: &crate::WorldEntity) -> bool {
    intent.creature_entry == creature.entry
        && intent.map_id == creature.map_id
        && intent.instance_id == creature.instance_id
}

pub(crate) fn follow_target(ctx: &ReducerContext, creature: &crate::WorldEntity) -> Option<u64> {
    let intent = intent_of(ctx, creature)?;
    if !intent.follow_movement_active || !intent.follow_movement_enabled {
        return None;
    }
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(creature.guid)
        .map(|origin| origin.summoner_guid)
}

pub(crate) fn facing(ctx: &ReducerContext, creature_guid: u64) -> Option<f32> {
    let creature = crate::pass::unit(ctx, creature_guid)?;
    let intent = intent_of(ctx, &creature)?;
    if !intent.facing_pending {
        return None;
    }
    if intent.facing_reset {
        if let Some(home) = intent.home {
            return Some(f32::from_bits(home.facing));
        }
        return ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(creature_guid)
            .map(|spawn| spawn.orientation);
    }
    let target = ctx
        .db
        .game_world_entity()
        .guid()
        .find(intent.facing_target_guid)?;
    (target.map_id == creature.map_id && target.instance_id == creature.instance_id).then(|| {
        let (from, to) = (
            crate::world::position(ctx, &creature),
            crate::world::position(ctx, &target),
        );
        (to.y - from.y).atan2(to.x - from.x)
    })
}

pub(crate) fn clear_facing(ctx: &ReducerContext, creature_guid: u64) {
    let table = ctx.db.game_creature_ai_movement_intent();
    if let Some(mut intent) = table.creature_guid().find(creature_guid) {
        intent.facing_pending = false;
        intent.facing_reset = false;
        intent.facing_target_guid = 0;
        table.creature_guid().update(intent);
    }
}

pub(crate) fn reset_engagement(ctx: &ReducerContext, creature_guid: u64) {
    let table = ctx.db.game_creature_ai_movement_intent();
    if let Some(mut intent) = table.creature_guid().find(creature_guid) {
        if intent.immobilized_combat_only {
            intent.immobilized = false;
            intent.immobilized_combat_only = false;
            table.creature_guid().update(intent);
        }
    }
}

pub(crate) fn reset_revision(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_ai_movement_intent()
        .creature_guid()
        .delete(creature_guid);
}

pub(crate) fn drop_lifecycle(ctx: &ReducerContext, creature_guid: u64) {
    reset_revision(ctx, creature_guid);
    stop_follow(ctx, creature_guid);
}

/// Starts a scripted follow. vmangos `ScriptCommand_SetMovementType` needs a living creature;
/// `MoveFollow` ignores a missing target and draws a random angle for a negative one.
pub(crate) fn follow(
    ctx: &ReducerContext,
    creature_guid: u64,
    target: &crate::WorldEntity,
    follow: super::FollowInstruction,
) -> bool {
    targeted(ctx, creature_guid, target, follow, false)
}

pub(super) fn targeted(
    ctx: &ReducerContext,
    creature_guid: u64,
    target: &crate::WorldEntity,
    follow: super::FollowInstruction,
    chase: bool,
) -> bool {
    use spacetimedb::rand::Rng;

    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    if creature.dead
        || creature.is_player()
        || target.guid == creature_guid
        || !crate::helpers::in_same_partition(target, creature.map_id, creature.instance_id)
    {
        return false;
    }
    let angle = if follow.random_angle {
        ctx.rng().gen_range(0.0..std::f32::consts::TAU)
    } else {
        f32::from_bits(follow.angle_bits)
    };
    if chase {
        crate::creatures::patrol::resume(ctx, creature_guid);
    } else {
        restore_bottom(ctx, creature_guid);
    }
    // MotionMaster::Clear drops a return home without its reached-home event.
    end_return(ctx, creature_guid);
    let follows = ctx.db.game_creature_script_follow();
    let escort_guid = follows
        .creature_guid()
        .find(creature_guid)
        .map_or(0, |row| row.escort_guid);
    follows.creature_guid().delete(creature_guid);
    follows.insert(CreatureScriptFollow {
        creature_guid,
        target_guid: target.guid,
        offset_yd: f32::from_bits(follow.offset_bits),
        angle,
        chase,
        escort_guid,
    });
    true
}

/// Map::ScriptCommand_FollowEscort. Clearing the leader leaves the current motion
/// alone. Mist and Raze explicitly switch to idle as a separate step.
pub(super) fn escort(ctx: &ReducerContext, guid: u64, leader: Option<u64>) -> bool {
    let units = ctx.db.game_world_entity();
    let Some(unit) = units.guid().find(guid) else {
        return false;
    };
    if unit.is_player() || unit.owner_guid != 0 || crate::spell::charm::held(ctx, guid).is_some() {
        return false;
    }
    let follows = ctx.db.game_creature_script_follow();
    let existing = follows.creature_guid().find(guid);
    let Some(leader) = leader else {
        if let Some(mut row) = existing {
            row.escort_guid = 0;
            if row.target_guid == 0 {
                stop_follow(ctx, guid);
            } else {
                follows.creature_guid().update(row);
            }
        }
        return true;
    };
    let Some(target) = units.guid().find(leader) else {
        return false;
    };
    if unit.dead
        || target.dead
        || guid == leader
        || !crate::helpers::in_same_partition(&target, unit.map_id, unit.instance_id)
        || crate::combat::relation(ctx, &unit, &target) == crate::combat::Relation::Hostile
    {
        return false;
    }
    let mut row = existing.unwrap_or(CreatureScriptFollow {
        creature_guid: guid,
        target_guid: 0,
        offset_yd: 0.,
        angle: 0.,
        escort_guid: 0,
        chase: false,
    });
    row.escort_guid = leader;
    if unit.target_guid == 0 {
        end_return(ctx, guid);
        row.resume_escort();
    }
    follows.creature_guid().delete(guid);
    follows.insert(row);
    true
}

/// Replacing a movement generator does not erase the escort's remembered leader.
pub(crate) fn replace_motion(ctx: &ReducerContext, guid: u64) {
    let follows = ctx.db.game_creature_script_follow();
    if let Some(mut row) = follows.creature_guid().find(guid) {
        if row.escort_guid == 0 {
            stop_follow(ctx, guid);
        } else {
            row.target_guid = 0;
            follows.creature_guid().update(row);
        }
    }
}

pub(super) fn resume_escort(ctx: &ReducerContext, guid: u64) -> bool {
    restore_bottom(ctx, guid);
    let follows = ctx.db.game_creature_script_follow();
    let Some(mut row) = follows.creature_guid().find(guid) else {
        return false;
    };
    if !row.resume_escort() {
        stop_follow(ctx, guid);
        return false;
    }
    end_return(ctx, guid);
    follows.creature_guid().update(row);
    true
}

pub(crate) fn stop_follow(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_script_follow()
        .creature_guid()
        .delete(creature_guid);
}

pub(crate) fn chase(ctx: &ReducerContext, guid: u64) -> Option<CreatureScriptFollow> {
    ctx.db
        .game_creature_script_follow()
        .creature_guid()
        .find(guid)
        .filter(|row| row.chase && row.target_guid != 0)
}

/// The unit a creature follows by script with the offset and angle, while it shares the map.
/// A target that left ends the follow, as `FollowMovementGenerator::Update` does.
pub(crate) fn script_follow(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
) -> Option<(crate::WorldEntity, f32, f32)> {
    let follow = ctx
        .db
        .game_creature_script_follow()
        .creature_guid()
        .find(creature.guid)?;
    if follow.target_guid == 0 || follow.chase {
        return None;
    }
    let target = ctx
        .db
        .game_world_entity()
        .guid()
        .find(follow.target_guid)
        .filter(|target| {
            crate::helpers::in_same_partition(target, creature.map_id, creature.instance_id)
        });
    if target.is_none() {
        stop_follow(ctx, creature.guid);
    }
    Some((target?, follow.offset_yd, follow.angle))
}

/// `FollowMovementGenerator::_setTargetLocation`: the point `offset` beyond both model edges at
/// `angle` from the target's facing. A stationary target within 1.4 offsets plus both radii
/// keeps the follower in place.
pub(crate) fn follow_point(
    from: crate::creatures::cycle::Point,
    at: crate::creatures::cycle::Point,
    orientation: f32,
    combined_radii: f32,
    moving: bool,
    offset: f32,
    angle: f32,
) -> Option<(f32, f32)> {
    let hold = 1.4 * offset + combined_radii;
    let (dx, dy) = (at.x - from.x, at.y - from.y);
    if !moving && dx * dx + dy * dy < hold * hold {
        return None;
    }
    let distance = offset + combined_radii;
    let (sin, cos) = (orientation + angle).sin_cos();
    Some((at.x + distance * cos, at.y + distance * sin))
}

/// Ends a return home without its reached-home event, as a new vmangos movement generator does.
pub(crate) fn end_return(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_ai_returning_home()
        .creature_guid()
        .delete(creature_guid);
}

/// Creature::IsInEvadeMode also covers a temporarily unreachable victim.
/// The chase still runs during that interval so it can recover.
pub(crate) fn evading(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_melee_attack;
    returning_home(ctx, guid)
        || ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_some_and(|row| row.unreachable_evade(crate::time::now_ms(ctx)))
}

pub(crate) fn returning_home(ctx: &ReducerContext, creature_guid: u64) -> bool {
    ctx.db
        .game_creature_ai_returning_home()
        .creature_guid()
        .find(creature_guid)
        .is_some()
}

#[cfg(test)]
mod follow_tests {
    use super::follow_point;
    use crate::creatures::cycle::Point;

    fn p(x: f32, y: f32) -> Point {
        Point { x, y, z: 0.0 }
    }

    #[test]
    fn only_an_escort_restores_its_leader_and_trailing_position_on_evade() {
        let mut row = super::CreatureScriptFollow {
            creature_guid: 1,
            target_guid: 2,
            offset_yd: 5.,
            angle: 0.,
            escort_guid: 0,
            chase: false,
        };
        assert!(!row.resume_escort());
        row.escort_guid = 3;
        assert!(row.resume_escort());
        assert_eq!(row.target_guid, 3);
        assert_eq!(row.offset_yd, 2.);
        assert_eq!(row.angle, std::f32::consts::PI);
        row.escort_guid = 0;
        assert!(!row.resume_escort());
    }

    #[test]
    fn the_follow_point_sits_beyond_both_models_at_the_angle_from_the_target_facing() {
        // Niby keeps three yards plus both radii straight ahead of Impsy's facing.
        let (x, y) = follow_point(p(20.0, 0.0), p(0.0, 0.0), 0.0, 1.0, false, 3.0, 0.0).unwrap();
        assert!((x - 4.0).abs() < 1e-5 && y.abs() < 1e-5);
        // A quarter turn to the left of a target facing +X matches PET_FOLLOW_ANGLE.
        let (x, y) = follow_point(
            p(20.0, 0.0),
            p(0.0, 0.0),
            0.0,
            1.0,
            false,
            2.0,
            std::f32::consts::FRAC_PI_2,
        )
        .unwrap();
        assert!(x.abs() < 1e-5 && (y - 3.0).abs() < 1e-5);
    }

    #[test]
    fn a_follower_within_one_and_four_tenths_offsets_waits_for_a_stationary_target() {
        // IsFarEnoughToMoveStationaryFollower: 1.4 * 3 + 1 = 5.2 yards.
        assert!(follow_point(p(5.1, 0.0), p(0.0, 0.0), 0.0, 1.0, false, 3.0, 0.0).is_none());
        assert!(follow_point(p(5.3, 0.0), p(0.0, 0.0), 0.0, 1.0, false, 3.0, 0.0).is_some());
        // A moving target always draws its follower along.
        assert!(follow_point(p(1.0, 0.0), p(0.0, 0.0), 0.0, 1.0, true, 3.0, 0.0).is_some());
    }
}
