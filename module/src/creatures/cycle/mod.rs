use std::collections::HashSet;

use spacetimedb::log;

use super::ai::{
    aggro_radius, feared_flee_step, finite_point, flee_step, hp_pct_below, is_aggro_candidate,
    leg_in_flight, leg_toward, nearest_waypoint_idx, next_waypoint_idx, spline_t, stealth_response,
    wait_ends_ms, wander_point, StealthResponse, CHASE_LEASH_SQ, FLEE_LEG_YD, WANDER_RADIUS,
};
use super::cast_condition;
use super::eventai::{EventAiRequest, MovementInform};
use super::herd::{take_turns, Awake, Pass};
use super::pet;
use super::tick::cadence::{
    IdleBeat, TickCadence, TickScope, MOVE_TICK_MICROS, MOVE_TICK_SECS, SENSE_EVERY_N_TICKS,
};
use super::tick::TickSweep;
use crate::combat::reach::{in_melee_reach, standing_reach_yd, MeleeBody, DEFAULT_COMBAT_REACH_YD};
use crate::threat::{select_victim, Contender, SourceStanding};
use targets::Targets;

mod chase_math;
mod ctx;
#[cfg(test)]
mod harness;
mod pet_autocast;
pub(crate) mod profile;
pub(crate) mod spell_list;
mod targets;
pub(in crate::creatures) use spell_list::named::{angerforge, aq_trash, gargoyle, lorik};

pub(crate) use ctx::instance_target::created as instance_creature_created;
#[cfg(test)]
pub(in crate::creatures) use ctx::instance_target::resolve as instance_creature;
pub(in crate::creatures) use ctx::instance_target::{lookup as instance_target, shield_member};
pub(crate) use ctx::sensing::start_over;
pub(in crate::creatures) use ctx::wake_list;
pub(in crate::creatures) use ctx::{
    can_fly, runs_when_idle, selectable_for_attack, set_chase_mode, temporary_arrived,
};
pub(crate) use ctx::{
    character_arrived, charge_projection, direct_attack, home_of, initialize_chase, leg_position,
    pet_killed_unit, pet_lost_victim, recheck_chases, refresh_follow, reselect_victim, run,
    start_follow, start_pet_chase, stealth_relocated, stop_on_stored_leg, unforced_cast_refused,
    visit_autocaster,
};
pub(crate) use pet_autocast::PetAutocastSink;
pub(crate) use spell_list::{ListCaster, ListSlot, ListTimers, ListUnit, SpellListSink, Stance};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct LegInFlight {
    pub guid: u64,
    pub start: Point,
    pub dest: Point,
    pub started_micros: u64,
    pub dur_ms: u32,
    pub run: bool,
    pub map_id: u32,
    pub instance_id: u64,
    pub mover_gone: bool,
    pub back_off_from: u64,
    pub charge_victim: u64,
    pub walk_speed: f32,
    pub inform_point: Option<u32>,
    pub final_facing: Option<f32>,
    pub waypoints: Vec<(f32, f32, f32)>,
    packet_end: Option<usize>,
    // Capture the ground guard with the vertices it governs. Flight and
    // forced paths do not check terrain or navigation revisions.
    ground_navigation: Option<crate::nav::NavigationInputs>,
}

#[derive(Clone, Copy)]
pub(crate) struct LegSample {
    at: Point,
    landed: bool,
    next: usize,
}

impl LegInFlight {
    // Ordinary overlap correction walks. Scripted MoveDistance runs.
    fn distancing(&self) -> bool {
        self.run && self.back_off_from != 0
    }

    fn sample_path(&self, now: u64) -> (lyracore_shared::movement_path::Point, usize) {
        use lyracore_shared::movement_path;
        let start = (self.start.x, self.start.y, self.start.z);
        let fraction = spline_t(now, self.started_micros, self.dur_ms);
        if fraction >= 1.0 {
            return (
                self.waypoints.last().copied().unwrap_or(start),
                self.waypoints.len(),
            );
        }
        // MoveSpline::ComputePosition interpolates within the current integer
        // time interval. Only use walk deadlines when they reproduce the leg's
        // duration. A scripted travel time can override the normal walk speed.
        if !self.run && self.walk_speed > 0. && self.waypoints.len() > 1 {
            let elapsed = (now.saturating_sub(self.started_micros) / 1000) as u32;
            let mut previous = 0;
            let mut active = None;
            for (i, end) in
                chase_math::deadlines(self.start, &self.waypoints, self.walk_speed).enumerate()
            {
                if previous <= elapsed && elapsed < end {
                    active = Some((i, (elapsed - previous) as f32 / (end - previous) as f32));
                }
                previous = end;
            }
            if let Some((i, t)) = active.filter(|_| previous == self.dur_ms) {
                let a = self.segment_start(i);
                let b = self.waypoints[i];
                return (
                    (
                        a.0 + (b.0 - a.0) * t,
                        a.1 + (b.1 - a.1) * t,
                        a.2 + (b.2 - a.2) * t,
                    ),
                    i,
                );
            }
        }
        movement_path::sample(start, &self.waypoints, fraction)
    }

    fn segment_start(&self, i: usize) -> (f32, f32, f32) {
        if i == 0 {
            (self.start.x, self.start.y, self.start.z)
        } else {
            self.waypoints[i - 1]
        }
    }

    fn rendered_at(&self, now_micros: u64) -> (Point, bool) {
        let sample = self.rendered_segment(now_micros);
        (sample.at, sample.landed)
    }

    fn rendered_segment(&self, now_micros: u64) -> LegSample {
        let t = spline_t(now_micros, self.started_micros, self.dur_ms);
        if !self.waypoints.is_empty() {
            let (at, next) = self.sample_path(now_micros);
            return LegSample {
                at: Point {
                    x: at.0,
                    y: at.1,
                    z: at.2,
                },
                landed: t >= 1.0,
                next,
            };
        }
        // Interpolation can round past the authored endpoint even at t == 1.
        if t >= 1.0 {
            return LegSample {
                at: self.dest,
                landed: true,
                next: 0,
            };
        }
        let at = Point {
            x: self.start.x + (self.dest.x - self.start.x) * t,
            y: self.start.y + (self.dest.y - self.start.y) * t,
            z: self.start.z + (self.dest.z - self.start.z) * t,
        };
        LegSample {
            at,
            landed: false,
            next: 0,
        }
    }

    fn sample_heading(&self, sample: LegSample) -> Option<f32> {
        self.final_facing
            .filter(|_| sample.landed)
            .or_else(|| self.segment_heading(sample.next))
    }

    /// The client follows the direction of travel until a final facing takes effect at landing.
    fn drawn_heading(&self, now_micros: u64) -> Option<f32> {
        if let Some(angle) = self
            .final_facing
            .filter(|_| spline_t(now_micros, self.started_micros, self.dur_ms) >= 1.0)
        {
            return Some(angle);
        }
        self.travel_heading(now_micros)
    }

    fn travel_heading(&self, now_micros: u64) -> Option<f32> {
        let next = if self.waypoints.is_empty() {
            0
        } else {
            self.sample_path(now_micros).1
        };
        self.segment_heading(next)
    }

    fn segment_heading(&self, next: usize) -> Option<f32> {
        // SplineBase::EvaluateDerivativeLinear uses the two vertices. Subtracting
        // the rounded world position instead loses precision near the next node.
        let (dx, dy) = if self.waypoints.is_empty() {
            (self.dest.x - self.start.x, self.dest.y - self.start.y)
        } else {
            let i = next.min(self.waypoints.len() - 1);
            let a = self.segment_start(i);
            let b = self.waypoints[i];
            (b.0 - a.0, b.1 - a.1)
        };
        (dx != 0.0 || dy != 0.0).then(|| dy.atan2(dx))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Stop {
    pub at: Point,
    pub heading: Option<f32>,
}

// The previous advance firing checked the path up to one firing ago. A stretch passed before that
// is behind the mover, and a halt there would move it back across the obstruction.
const OBSTRUCTION_LOOKBACK_MICROS: u64 = MOVE_TICK_MICROS as u64;

impl LegInFlight {
    /// The start of the first segment `clear` refuses on the path this leg covered in the last
    /// firing, which begins at the point it drew one firing ago.
    fn first_blocked(
        &self,
        now_micros: u64,
        sample: LegSample,
        clear: impl Fn((f32, f32, f32), (f32, f32, f32)) -> bool,
    ) -> Option<Point> {
        let since_micros = now_micros.saturating_sub(OBSTRUCTION_LOOKBACK_MICROS);
        let (mut from, first) = self.sample_path(since_micros);
        let last = sample.next;
        let at = (sample.at.x, sample.at.y, sample.at.z);
        for to in self.waypoints[first.min(last)..last]
            .iter()
            .copied()
            .chain([at])
        {
            if !clear(from, to) {
                return Some(Point {
                    x: from.0,
                    y: from.1,
                    z: from.2,
                });
            }
            from = to;
        }
        None
    }
}

pub(crate) fn stop_on_leg(w: &impl MotionSink, leg: &LegInFlight, now_micros: u64) -> Option<Stop> {
    let sample = leg.rendered_segment(now_micros);
    let at = sample.at;
    if let Some(halted) = w.path_obstruction(leg, now_micros, sample) {
        return Some(Stop {
            at: halted,
            heading: None,
        });
    }
    finite_point(at.x, at.y, at.z).then(|| Stop {
        at,
        heading: leg.sample_heading(sample),
    })
}

pub(crate) struct TickContext {
    pub now_micros: u64,
    pub now_ms: u32,
    pub tick_secs: f32,
    pub cadence: TickCadence,
    pub sense_secs: f32,
    /// `None` on a pass that is not sliced. Its idle creatures set off in the Sense firing.
    pub beat: Option<IdleBeat>,
    /// Only due work runs: nobody is in the Shard to see a creature act.
    pub dozing: bool,
    pub scope: TickScope,
}

impl TickContext {
    pub(crate) fn idle_beat(&self, guid: u64) -> bool {
        self.beat
            .map_or(self.cadence.sense(), |beat| beat.is_due(guid))
    }
}

pub(crate) struct CycleOutcome {
    pub awake: usize,
    pub rows_visited: Vec<(&'static str, u64)>,
}

pub(crate) trait MotionSink {
    fn legs_in_flight(&self, scope: &TickScope) -> Vec<LegInFlight>;
    /// Where `leg`'s mover halts when its path is blocked at `now_micros`.
    fn path_obstruction(
        &self,
        leg: &LegInFlight,
        now_micros: u64,
        sample: LegSample,
    ) -> Option<Point>;
    /// Roots and stuns halt even forced movement. Fear suppresses only voluntary movement.
    fn movement_blocked(&self, guid: u64) -> bool;
    fn movement_suppressed(&self, guid: u64, chasing: bool) -> bool;
    /// `leg` has carried its mover to `at`, where it ends when `landed`.
    /// Returns false if relocation cancelled the leg without reaching its destination.
    fn follow_leg(&mut self, leg: &LegInFlight, sample: LegSample, moved_ms: u32) -> bool;
    fn halt(&mut self, leg: &LegInFlight, at: Point);
    fn drop_leg(&mut self, guid: u64);
    fn movement_inform(&mut self, guid: u64, arrival: MovementInform) -> bool;
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct IdleCreature {
    pub guid: u64,
    pub at: Point,
    pub leg_ends_ms: u32,
    pub wp_target: u64,
    pub patrols: bool,
}

/// A point of a patrol route, as a vmangos `WaypointNode`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Waypoint {
    pub source_point: u32,
    pub id: u64,
    pub at: Point,
    pub wait_ms: u32,
    /// The facing it takes on arriving; `None` keeps the one it walked in with.
    pub facing: Option<f32>,
    pub wander_yd: f32,
    /// The `creature_movement_scripts` script an arrival starts; 0 for none.
    pub script_id: u32,
}

impl Waypoint {
    /// A point the patrol walks through.
    pub(crate) fn passing(id: u64, at: Point) -> Self {
        Waypoint {
            source_point: u32::try_from(id).unwrap_or_default(),
            id,
            at,
            wait_ms: 0,
            facing: None,
            wander_yd: 0.0,
            script_id: 0,
        }
    }
}

/// What a patrol remembers between firings beyond its cursor.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct PatrolProgress {
    /// The last waypoint it arrived at, where it goes back to after combat; 0 for none yet.
    pub reached: u64,
    /// While it wanders at `reached`: when the wander ends, on the clock `leg_ends_ms` counts.
    pub wander_ends_ms: Option<u32>,
    /// Steps followed by a short pause before the next step earns a long rest.
    pub wander_steps: u8,
}

/// One change a patrol makes to its creature: its cursor, a hold, a facing, its progress and the
/// script an arrival starts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PatrolStep {
    pub cursor: u64,
    /// How long the patrol leaves the creature where it stands; 0 holds nothing.
    pub hold_ms: u32,
    pub facing: Option<f32>,
    pub progress: PatrolProgress,
    pub script_id: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Home {
    pub at: Point,
    pub wanders: bool,
    /// The effective wander distance in yards. A scripted zero targets the center itself.
    pub wander_yd: f32,
}

impl Home {
    pub(crate) fn fixed(at: Point) -> Self {
        Self {
            at,
            wanders: false,
            wander_yd: 0.0,
        }
    }

    fn scripted_wander(self, radius: f32) -> Self {
        Self {
            at: self.at,
            wanders: true,
            wander_yd: if radius > 0.0 { radius } else { self.wander_yd },
        }
    }

    fn spawn_idle(mut self) -> Self {
        if self.wanders && self.wander_yd == 0.0 {
            self.wander_yd = WANDER_RADIUS;
        }
        self
    }

    /// Whether a creature here is at home. The rim is left out: a point between two points inside can
    /// round to one just outside.
    pub(crate) fn keeps(&self, x: f32, y: f32) -> bool {
        let far = (self.at.x - x).powi(2) + (self.at.y - y).powi(2);
        far < super::rest::home_leash_sq(self.wander_yd) * 0.98
    }

    pub(crate) fn keeps_all(&self, turns: impl IntoIterator<Item = (f32, f32)>) -> bool {
        turns.into_iter().all(|(x, y)| self.keeps(x, y))
    }

    /// RandomMovementGenerator::GetResetPosition uses IsWithinDist2d with the model radius.
    pub(crate) fn accepts(self, at: Point, bounding_radius: f32) -> bool {
        self.at == at
            || (self.wanders
                && (self.at.x - at.x).powi(2) + (self.at.y - at.y).powi(2)
                    < (self.wander_yd + bounding_radius).powi(2))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Gait {
    Walk,
    Run,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Leg {
    pub to: (f32, f32),
    pub z_fallback: f32,
    pub dur_ms: u32,
    pub gait: Gait,
    pub hold_until_landed: bool,
}

pub(crate) struct Formation {
    pub distance: f32,
    pub angle: f32,
    pub leader: Option<LegInFlight>,
}

pub(crate) fn formation_slot(leader: Point, heading: f32, distance: f32, angle: f32) -> Point {
    let (sin, cos) = (heading + angle).sin_cos();
    Point {
        x: leader.x + cos * distance,
        y: leader.y + sin * distance,
        z: leader.z,
    }
}

impl Formation {
    fn new(
        distance: f32,
        angle: f32,
        leader: Option<LegInFlight>,
        map_id: u32,
        instance_id: u64,
    ) -> Self {
        Self {
            distance,
            angle,
            leader: leader.filter(|leg| leg.map_id == map_id && leg.instance_id == instance_id),
        }
    }
}

pub(crate) trait IdleSink {
    type Spawn;
    fn idle_spawn(&self, guid: u64) -> Self::Spawn;
    fn formation(&self, spawn: &Self::Spawn) -> Option<Formation>;
    fn ground_slot(&self, _leader: &LegInFlight, slot: Point) -> Point {
        slot
    }
    fn idle_creatures(&self, tick: &TickContext, active: &Awake, pass: Pass) -> Vec<IdleCreature>;
    /// Those of [`Pass::Idle`] after `visited` that rested until an earlier creature of the
    /// pass changed one of their rows.
    fn idle_woken(&self, _active: &Awake, _visited: u64) -> Vec<IdleCreature> {
        Vec::new()
    }
    /// `idle_movement` would do nothing for this creature now. Most creatures of a round stand at home.
    fn rests(&self, _tick: &TickContext, _c: &IdleCreature, _under_way: bool) -> bool {
        false
    }
    /// The home of a creature with no other idle work than to stay or wander there.
    fn haunt(&self, _guid: u64) -> Option<Home> {
        None
    }
    /// After a step around its home.
    fn strolls(&self, _tick: &TickContext, _c: &IdleCreature) {}
    fn sleeping_returns(&self, active: &Awake, scope: &TickScope) -> Vec<u64>;
    fn route_of(&self, guid: u64) -> Vec<Waypoint>;
    fn script_repeat(&self, guid: u64) -> Option<bool>;
    fn finish_script_path(&mut self, guid: u64);
    fn script_leg_active(&self, guid: u64) -> bool;
    fn launch_cyclic_path(&mut self, _guid: u64, _route: &[Waypoint]) -> bool {
        false
    }
    fn launch_script_waypoint(&mut self, _guid: u64, _to: Point) -> bool {
        false
    }
    fn patrol_paused(&self, _guid: u64) -> bool {
        false
    }
    fn idle_stationary(&self, _guid: u64) -> bool {
        false
    }
    fn returning_home(&self, _guid: u64) -> bool {
        false
    }
    fn different_transports(&self, _follower: u64, _target: u64) -> bool {
        false
    }
    fn transfer_follower(&mut self, _follower: u64, _target: u64) {}
    fn follow_target_at(&self, _guid: u64) -> Option<FollowTarget> {
        None
    }
    fn pending_facing(&self, _guid: u64) -> Option<f32> {
        None
    }
    fn clear_pending_facing(&mut self, _guid: u64) {}
    fn can_fly(&self, guid: u64) -> bool;
    fn flies_home(&self, _guid: u64) -> bool {
        false
    }
    fn idle_gait(&self, _guid: u64, default: Gait) -> Gait {
        default
    }
    fn home_of(&self, spawn: Self::Spawn) -> Option<Home>;
    fn home_facing(&self, guid: u64) -> Option<f32>;
    fn respawn_point(&self, guid: u64) -> Option<Point>;
    fn return_home_of(&self, guid: u64) -> Option<Home>;
    fn engaged(&self, guid: u64) -> bool;
    fn speed_of(&self, guid: u64, gait: Gait) -> f32;
    fn navigate(&self, guid: u64, to: (f32, f32), max_step: f32, stop_dist: f32) -> (f32, f32);
    /// The points of the next walk to a waypoint out of reach. None goes there as to a near one.
    fn patrol_walk(&self, guid: u64, to: Point) -> Option<Vec<(f32, f32, f32)>>;
    /// Nothing on the way stops such a walk, as nothing stops a leg to a near waypoint.
    fn commit_patrol_walk(&mut self, guid: u64, points: &[(f32, f32, f32)], ms: u32, gait: Gait);
    /// `spot`, or walkable ground nearer the owner when the way between them is blocked.
    fn follow_spot(&self, _owner: &PetOwner, spot: (f32, f32)) -> (f32, f32) {
        spot
    }
    /// `navigate` to the spot itself, with a smaller search budget because Follow repeats so often.
    fn follow_step(&self, guid: u64, to: (f32, f32), max_step: f32) -> (f32, f32) {
        self.navigate(guid, to, max_step, 0.0)
    }
    /// Only melee may substitute ground near its victim. None defers the chase to a later tick.
    fn chase_path(
        &self,
        guid: u64,
        from: Point,
        to: Point,
        _victim: Option<Point>,
    ) -> Option<Vec<(f32, f32, f32)>> {
        // A detour can be longer than the straight line to contact.
        let (x, y) = self.navigate(guid, (to.x, to.y), f32::MAX, 0.0);
        Some(if (x, y) == (from.x, from.y) {
            Vec::new()
        } else {
            vec![(x, y, to.z)]
        })
    }
    fn roll(&self) -> u32;
    // FleeingMovementGenerator::_setTargetLocation measures the pause from
    // the spline's arrival, not from the tick that observes it.
    fn flee_pause_ms(&self) -> u64 {
        800 + u64::from(self.roll() % 701)
    }
    fn aim_at_waypoint(&mut self, guid: u64, waypoint_id: u64);
    /// Makes the idle passes leave a still creature alone for `hold_ms`, as a waypoint stay does.
    fn hold_idle(&mut self, guid: u64, hold_ms: u32);
    fn patrol_progress(&self, guid: u64) -> PatrolProgress;
    fn ground_wander_path(&self, _c: &IdleCreature, _home: Home) -> Option<Vec<(f32, f32, f32)>> {
        None
    }
    /// True when the sink handled the launch and pause together.
    fn try_wander_step(&mut self, _c: &IdleCreature, _leg: Leg, _radius: f32) -> bool {
        false
    }
    fn wander_between_senses(&self, _guid: u64) -> bool {
        true
    }
    fn patrol_step(&mut self, guid: u64, step: PatrolStep);
    fn reached_home(&mut self, guid: u64);
    fn teleport(&mut self, guid: u64, at: Point) {
        self.teleport_facing(guid, at, None);
    }
    fn teleport_facing(&mut self, guid: u64, at: Point, facing: Option<f32>);
    fn leg_parked(&self, guid: u64) -> bool;
    fn commit_path(
        &mut self,
        guid: u64,
        points: &[(f32, f32, f32)],
        dur_ms: u32,
        gait: Gait,
        held: bool,
    );
    fn commit_flight(&mut self, guid: u64, leg: Leg, facing: Option<f32>);
    fn commit_leg(&mut self, guid: u64, leg: Leg) {
        self.commit_oriented_leg(guid, leg, None);
    }
    fn commit_oriented_leg(&mut self, guid: u64, leg: Leg, final_facing: Option<f32>);
    fn formation_reset(&self, guid: u64) -> Option<Point>;
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct AggroTarget {
    pub is_player: bool,
    pub guid: u64,
    pub at: Point,
    pub level: u32,
    pub faction_template: u32,
    pub map_id: u32,
    pub instance_id: u64,
    pub dead: bool,
    pub godmode: bool,
    pub taxi_flying: bool,
    pub contested: bool,
    pub unit_flags: u32,
    pub stealth: Option<i32>,
    pub moving: bool,
    pub detected_range_mod: f32,
    pub bounding_radius: f32,
}

impl AggroTarget {
    // A stop can carry the last displacement before the next proximity pass.
    fn relocated(mut self, previous_flags: u32) -> Self {
        self.moving |= previous_flags & lyracore_shared::movement_flags::MASK_MOVING != 0;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Sensor {
    pub can_assist: bool,
    pub entry: u32,
    pub victim: Option<u64>,
    pub notices_additional: bool,
    pub guid: u64,
    pub at: Point,
    pub level: u32,
    pub faction_template: u32,
    pub map_id: u32,
    pub instance_id: u64,
    pub pvp_only: bool,
    pub guard_range: Option<f32>,
    pub aggro_range: Option<f32>,
    pub detect_range_mod: f32,
    pub unit_flags: u32,
    pub detect_bonus: i32,
    pub orientation: f32,
    pub flying: bool,
    pub inhabit_type: u8,
    pub can_alert: bool,
    pub guard: bool,
    pub cannot_act: bool,
    pub react_state: crate::creatures::CreatureReactState,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Pull {
    Noticed,
    Assisted,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Engagement {
    pub attacker: u64,
    pub victim: u64,
    pub instance_id: u64,
    pub player_never_swung: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Combatant {
    pub guid: u64,
    pub combat_until_ms: u64,
}

// BasicAI::IsProximityAggroAllowedFor keeps scanning during combat. GuardAI never does.
fn notices_additional(dungeon: bool, guard: bool, no_leash: bool) -> bool {
    !guard && (dungeon || no_leash)
}

pub(crate) trait EngageSink {
    fn npc_targets(&self, sensor: &Sensor) -> Vec<AggroTarget>;
    fn escort_assists(&self, _active: &Awake) -> Vec<(u64, Vec<u64>)> {
        Vec::new()
    }
    fn proximity_targets(&self, scope: &TickScope) -> Vec<AggroTarget>;
    fn engage_additional(&mut self, creature: u64, targets: &[u64]);
    fn sight_guard(&mut self, _caller: u64, _target: u64) {}
    fn sensing_creatures(&self, active: &Awake) -> Vec<Sensor>;
    /// Can leave out creatures that notice none of the targets and no NPC.
    fn sensing_for_targets(&self, active: &Awake, _targets: &Targets) -> Vec<Sensor> {
        self.sensing_creatures(active)
    }
    fn accessible(&self, _sensor: &Sensor, _at: Point) -> bool {
        true
    }
    fn forced_friendly(&self, creature: u64, target: u64) -> bool;
    fn valid_guard_target(&self, sensor: &Sensor, target: &AggroTarget) -> bool;
    fn hostile_to_players(&self, target: &AggroTarget) -> bool;
    fn sight_reaction(&self, sensor: &Sensor, guid: u64, faction: u32) -> crate::combat::Relation;
    /// Identity, faction and NPC flags of the unit under attack.
    fn attack_victim(&self, attacker: u64) -> Option<(u64, u32, u32)>;
    /// `eye` is where the looker is, when the caller already knows it.
    fn line_of_sight(&self, looker: u64, eye: Option<Point>, target: u64, at: Point) -> bool;
    fn sensor_radius(&self, creature: u64) -> f32;
    fn in_stoneform(&self, creature: u64) -> bool;
    fn feigns_death(&self, _player: u64) -> bool {
        false
    }
    fn can_wake_gargoyle(&self, player: u64) -> bool;
    fn can_spawn_ouro(&self, player: u64) -> bool;
    fn spawn_ouro(&mut self, spawner: u64);
    fn queue_mound_player(&mut self, mound: u64, player: u64);
    fn alert(&mut self, creature: u64, invoker: u64, target: Point);
    fn engage(&mut self, creature: u64, victim: u64, pull: Pull);
    fn engagements(&self) -> Vec<Engagement>;
    fn enter_combat(&mut self, guid: u64);
    fn flagged_in_combat(&self, candidates: &[u64]) -> Vec<Combatant>;
    fn leave_combat(&mut self, guid: u64);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Recovering {
    pub guid: u64,
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub in_combat: bool,
}

pub(crate) trait RegenSink {
    fn recovering(&self, flagged: &[u64]) -> Vec<Recovering>;
    fn healed_to(&self, u: &Recovering) -> u32;
    fn combat_healed_to(&self, u: &Recovering) -> Option<u32>;
    fn powered_to(&self, u: &Recovering) -> u32;
    fn restore(&mut self, guid: u64, health: Option<u32>, power: Option<u32>);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Caster {
    pub guid: u64,
    pub victim: u64,
    pub victim_at: Option<Point>,
    pub level: u8,
    pub health: u32,
    pub max_health: u32,
    pub cannot_act: bool,
    pub casting: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum CastWhen {
    Always,
    Hurt(u32),
    VictimLacksIt,
    SelfLacksIt,
    Never,
}

impl CastWhen {
    fn of(condition: u8, condition_value: u8) -> CastWhen {
        match condition {
            cast_condition::ALWAYS => CastWhen::Always,
            cast_condition::SELF_HP_BELOW_PCT => CastWhen::Hurt(condition_value as u32),
            cast_condition::TARGET_MISSING_AURA => CastWhen::VictimLacksIt,
            cast_condition::SELF_MISSING_AURA => CastWhen::SelfLacksIt,
            _ => CastWhen::Never,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct SpellOption {
    pub spell_id: u32,
    pub when: CastWhen,
    pub priority: u8,
    pub authored: u64,
}

pub(crate) trait CastSink {
    fn casters(&self, scope: &TickScope) -> Vec<Caster>;
    fn rotation_of(&self, guid: u64) -> Vec<SpellOption>;
    fn lone_spell(&self, guid: u64) -> Option<u32>;
    fn carries(&self, guid: u64, spell_id: u32) -> bool;
    fn begin_cast(&mut self, caster: &Caster, spell_id: u32, target: u64) -> bool;
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Fighter {
    pub guid: u64,
    pub entry: u32,
    pub body: MeleeBody,
    pub victim: u64,
    pub check_threat_area: bool,
    pub serves_character: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ThreatSource {
    pub guid: u64,
    pub body: MeleeBody,
    pub threat: i64,
    pub standing: SourceStanding,
}

pub(crate) trait ThreatSink {
    fn fighters(&self, scope: &TickScope) -> Vec<Fighter>;
    fn taunted_onto(&self, guid: u64) -> Option<u64>;
    fn threat_sources(&self, guid: u64) -> Vec<ThreatSource>;
    fn select_threat_victim(&self, fighter: &Fighter, contenders: &[Contender]) -> Option<u64> {
        select_victim(fighter.victim, contenders)
    }
    fn held_in_place(&self, guid: u64) -> bool;
    fn retarget(&mut self, creature: u64, victim: u64);
    fn can_attack(&self, creature: u64, target: u64) -> bool;
    fn evade(&mut self, creature: u64);
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Pursuit {
    pub different_transports: bool,
    pub chase_failed: bool,
    pub chase_sample: Option<crate::combat::engage::ChaseSample>,
    pub victim_spline_until_ms: u32,
    pub predicted: Option<Point>,
    pub walking: bool,
    pub guid: u64,
    pub victim: u64,
    pub at: Point,
    pub orientation: f32,
    pub victim_at: Point,
    pub victim_orientation: f32,
    pub victim_movement_flags: u32,
    pub victim_is_character: bool,
    pub no_backing: bool,
    pub combat_reach: f32,
    pub victim_combat_reach: f32,
    motion: ChaseMotion,
    /// How far from its victim a pet without melee holds; 0 closes to contact.
    pub chase_distance: f32,
}

// AttackStart needs only the mover's restrictions, not the victim's predicted path.
#[derive(Clone, PartialEq, Debug)]
struct ChaseMotion {
    pub routing: bool,
    leg: Option<ChaseLeg>,
    /// The template's SESSILE static flag: it neither turns to its victim nor moves to it.
    pub sessile: bool,
    /// PetAI::DoAttack leaves a Stay pet idle unless the owner ordered the chase.
    pub stay: bool,
}

// Chase decisions use the destination and generator, never the remaining vertices.
#[derive(Clone, PartialEq, Debug)]
struct ChaseLeg {
    dest: Point,
    run: bool,
    back_off_from: u64,
    protected: bool,
}

#[cfg(test)]
impl From<&LegInFlight> for ChaseLeg {
    fn from(leg: &LegInFlight) -> Self {
        Self {
            dest: leg.dest,
            run: leg.run,
            back_off_from: leg.back_off_from,
            protected: leg.distancing() || leg.charge_victim != 0 || leg.inform_point.is_some(),
        }
    }
}

pub(crate) trait PursuitSink {
    fn attack_point(&self, _c: &Pursuit, _origin: Point, contact: Point) -> Option<Point> {
        Some(contact)
    }
    fn remember_chase(&mut self, c: &Pursuit, sample: Option<crate::combat::engage::ChaseSample>);
    /// Other stationary creatures attacking this victim, and the total number of attackers.
    fn spread_peers(&self, c: &Pursuit) -> (Vec<(u64, Point)>, usize);
    fn spread_count(&self, c: &Pursuit) -> usize {
        self.spread_peers(c).1
    }
    fn note_spread(&mut self, c: &Pursuit);
    fn chase_pause(&mut self, _c: &Pursuit, _running: bool) {}
    fn help_callers(&self, scope: &TickScope) -> Vec<(u64, u64, Point)> {
        self.pursuits(scope)
            .into_iter()
            .map(|c| (c.guid, c.victim, c.at))
            .collect()
    }
    fn pursuits(&self, scope: &TickScope) -> Vec<Pursuit>;
    fn start_running(&mut self, guid: u64);
    fn authored_ranged_posture(&self, guid: u64) -> Option<(f32, f32)>;
    fn scripted_chase(&self, guid: u64) -> Option<(u64, f32, f32, f32)>;
    fn holds_position(&self, guid: u64) -> bool;
    fn movement_ends_cast(&self, guid: u64) -> bool;
    fn chase_gait(&self, _guid: u64) -> Gait {
        Gait::Run
    }
    fn target_not_reachable(&mut self, _guid: u64) {}
    fn chase_entries(&self, _c: &Pursuit) -> Option<(u32, u32)> {
        None
    }
    fn record_chase(&self, _entries: Option<(u32, u32)>, _failed: bool) {}
    fn chase_reachability(&mut self, _c: &Pursuit, _failed: bool) {}
    fn caster_hold_range(&self, guid: u64) -> f32;
    fn casting(&self, guid: u64) -> bool;
    fn commit_back_off(&mut self, guid: u64, victim: u64, to: (f32, f32), dur_ms: u32);
    fn turn(&mut self, guid: u64, at: Point, orientation: f32);
    fn face(&mut self, guid: u64, at: Point, orientation: f32);
    fn call_for_help(&mut self, _guid: u64, _victim: u64) {}
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Router {
    pub guid: u64,
    pub at: Point,
    // A critter runs from a source without acquiring a victim.
    pub victim: Option<u64>,
    pub victim_at: Option<Point>,
    pub rout_ends_ms: u32,
    pub routing: bool,
    pub committed: bool,
}

pub(crate) trait RoutSink {
    fn routers(&self, scope: &TickScope) -> Vec<Router>;
    fn resume_rout_at(&mut self, router: &Router, millis: u64);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Panicked {
    pub aura_id: u64,
    pub guid: u64,
    pub at: Point,
    pub source_at: Option<Point>,
    pub confusion_origin: Option<Point>,
    pub deck: Option<crate::transport::timetable::Pose>,
    pub applied_micros: u64,
    pub fear_started_micros: u64,
    pub leg_started_micros: Option<u64>,
    pub frozen: bool,
}

pub(crate) trait FearSink {
    fn panicked(&self, scope: &TickScope) -> Vec<Panicked>;
    fn escape_path(&self, c: &Panicked, target: (f32, f32)) -> Vec<(f32, f32, f32)>;
    fn retry_escape_at(&mut self, aura_id: u64, micros: u64);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Pet {
    pub guid: u64,
    pub at: Point,
    pub map_id: u32,
    pub instance_id: u64,
    pub owner: Option<PetOwner>,
    pub dead: bool,
    /// Under crowd control: the pet neither decides nor moves.
    pub suppressed: bool,
    /// In a cast or channel: the pet decides and does not start a follow leg.
    pub casting: bool,
    pub command: PetOrder,
    pub attack_target: u64,
    pub player_pet: bool,
    pub in_combat: bool,
    pub command_follow: bool,
    pub resume_follow: bool,
    pub react: PetReact,
    pub victim: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PetOwner {
    pub follow_at: Point,
    pub deck_radius: Option<f32>,
    pub orientation: f32,
    pub combined_radii: f32,
    pub either_moving: bool,
    pub guid: u64,
    pub at: Point,
    pub map_id: u32,
    pub instance_id: u64,
    pub combat_target: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum PetOrder {
    Stay(Point),
    Follow,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum PetReact {
    Passive,
    Defensive,
    Aggressive,
}

impl PetReact {
    fn of(react: u8) -> PetReact {
        match react {
            pet::REACT_PASSIVE => PetReact::Passive,
            pet::REACT_AGGRESSIVE => PetReact::Aggressive,
            _ => PetReact::Defensive,
        }
    }
}

pub(crate) trait PetSink {
    fn pets(&self, scope: &TickScope, candidates: &[u64]) -> Vec<Pet>;
    fn pet_may_attack(&self, pet: &Pet, target: u64) -> bool;
    fn attacker_of(&self, pet: &Pet, defended: u64) -> Option<u64>;
    fn nearest_hostile_to(&self, pet: &Pet) -> Option<u64>;
    fn reached_owner(&mut self, owner: u64);
    fn cancel_attack_order(&mut self, owner: u64);
    fn take_victim(&mut self, pet: u64, victim: u64);
    fn stand_down(&mut self, pet: u64);
    fn dismiss(&mut self, pet: u64);
    fn restage(&mut self, pet: u64, at: Point, map_id: u32, instance_id: u64, now_ms: u32);
    /// Gives a Character's pet the autocast due time it lacks.
    fn watch_autocast(&mut self, _pet: u64) {}
}

pub(crate) trait CreatureWorld:
    MotionSink
    + IdleSink
    + EngageSink
    + CastSink
    + ThreatSink
    + PursuitSink
    + RoutSink
    + FearSink
    + PetSink
    + PetAutocastSink
    + RegenSink
    + SpellListSink
{
    fn awake_creatures(&self, scope: &TickScope, sense: bool) -> TickSweep;
    /// Creatures whose script answers a player coming near.
    fn run_relocation_scripts(&mut self, _awake: &Awake) {}
    fn run_due_world_maintenance(&mut self) -> Vec<(&'static str, u64)>;
    fn evaluate_eventai(&mut self, request: EventAiRequest<'_>) -> u64;
    fn run_package_passes(&mut self);
    /// Times one pass when this tick is sampled for profiling.
    fn pass_timer(&self, _pass: &'static str) -> Option<PassTimer> {
        None
    }
}

/// Logs a pass's elapsed time when dropped.
pub(crate) struct PassTimer {
    _stopwatch: spacetimedb::log_stopwatch::LogStopwatch,
}

impl PassTimer {
    pub(crate) fn start(pass: &'static str) -> Self {
        Self {
            _stopwatch: spacetimedb::log_stopwatch::LogStopwatch::new(pass),
        }
    }
}

fn timed<W: CreatureWorld, T>(w: &mut W, pass: &'static str, f: impl FnOnce(&mut W) -> T) -> T {
    let _timer = w.pass_timer(pass);
    f(w)
}

pub(crate) fn run_cycle<W: CreatureWorld>(w: &mut W, tick: TickContext) -> CycleOutcome {
    if tick.dozing {
        return run_due_work(w, &tick);
    }
    let TickSweep {
        active,
        pets,
        in_combat,
    } = timed(w, "sweep", |w| {
        w.awake_creatures(&tick.scope, tick.cadence.sense())
    });
    let global = tick.scope.runs_global_passes();
    let mut rows: Vec<(&'static str, u64)> = Vec::new();

    rows.push((
        "advance",
        timed(w, "advance", |w| advance_legs(w, &tick)) as u64,
    ));
    rows.push((
        "patrol",
        timed(w, "patrol", |w| patrol(w, &tick, &active)) as u64,
    ));
    if global {
        let maintenance = timed(w, "maintenance", |w| w.run_due_world_maintenance());
        rows.extend(maintenance);
    }
    let pulled = if tick.cadence.proximity() {
        w.run_relocation_scripts(&active);
        let (seen, pulled) = timed(w, "aggro", |w| aggro(w, &tick.scope, &active));
        rows.push(("aggro", seen as u64));
        pulled
    } else {
        Vec::new()
    };
    // A creature pulled between sense ticks opens its Flat Cast in the firing that pulls it.
    if !tick.cadence.sense() && !pulled.is_empty() {
        let opened = timed(w, "cast", |w| {
            cast(w, &tick.scope, |guid| pulled.contains(&guid))
        });
        rows.push(("cast", opened as u64));
    }
    if tick.cadence.sense() {
        rows.push((
            "pet",
            timed(w, "pet", |w| pet_behavior(w, &tick, &pets)) as u64,
        ));
        rows.push((
            "eventai",
            timed(w, "eventai", |w| {
                w.evaluate_eventai(EventAiRequest::Cycle {
                    scope: &tick.scope,
                    active: &active,
                })
            }),
        ));
        rows.push((
            "cast",
            timed(w, "cast", |w| cast(w, &tick.scope, |_| true)) as u64,
        ));
        rows.push((
            "threat_retarget",
            timed(w, "threat_retarget", |w| threat_retarget(w, &tick.scope)) as u64,
        ));
    }
    rows.push((
        "pet_autocast",
        timed(w, "pet_autocast", |w| {
            pet_autocast::pet_autocasts(w, &tick.scope, tick.now_micros)
        }) as u64,
    ));
    rows.push((
        "spell_list",
        timed(w, "spell_list", |w| {
            spell_list::spell_lists(w, &tick.scope, tick.now_micros / 1_000)
        }) as u64,
    ));
    rows.push((
        "call_for_help",
        timed(w, "call_for_help", |w| call_for_help(w, &tick)) as u64,
    ));
    rows.push(("chase", timed(w, "chase", |w| chase(w, &tick)) as u64));
    rows.push((
        "combat_enter",
        timed(w, "combat_enter", |w| combat_entry(w, &tick.scope)) as u64,
    ));
    rows.push(("idle", {
        let timer = w.pass_timer("idle");
        profile::idle(timer.is_some(), || idle_movement(w, &tick, &active)) as u64
    }));
    if tick.cadence.sense() && global {
        rows.push((
            "regen*",
            timed(w, "regen", |w| regenerate(w, &in_combat)) as u64,
        ));
        rows.push((
            "combat_drop*",
            timed(w, "combat_drop", |w| combat_exit(w, &tick, &in_combat)) as u64,
        ));
    }
    rows.push(("rout", timed(w, "rout", |w| rout(w, &tick)) as u64));
    rows.push(("fear", timed(w, "fear", |w| fear(w, &tick)) as u64));
    if !tick.cadence.sense() {
        rows.push((
            "eventai",
            timed(w, "eventai", |w| {
                w.evaluate_eventai(EventAiRequest::Cycle {
                    scope: &tick.scope,
                    active: &active,
                })
            }),
        ));
    }
    if global {
        timed(w, "packages", |w| w.run_package_passes());
    }

    CycleOutcome {
        awake: active.len(),
        rows_visited: rows,
    }
}

/// Creatures end the leg they are on and then stand still.
fn run_due_work<W: CreatureWorld>(w: &mut W, tick: &TickContext) -> CycleOutcome {
    let mut rows = vec![("advance", advance_legs(w, tick) as u64)];
    rows.extend(w.run_due_world_maintenance());
    rows.push(("regen*", regenerate(w, &[]) as u64));
    w.run_package_passes();
    CycleOutcome {
        awake: 0,
        rows_visited: rows,
    }
}

fn advance_legs<W: MotionSink>(w: &mut W, tick: &TickContext) -> usize {
    let mut visited = 0usize;
    let mut arrivals = Vec::new();
    for leg in w.legs_in_flight(&tick.scope) {
        if leg.mover_gone {
            w.drop_leg(leg.guid);
            continue;
        }
        if leg.start == leg.dest
            && leg.waypoints.is_empty()
            && leg.inform_point.is_none()
            && leg.dur_ms == 0
        {
            w.drop_leg(leg.guid);
            visited += 1;
            continue;
        }
        let sample = leg.rendered_segment(tick.now_micros);
        let at = sample.at;
        if let Some(stopped) = w.path_obstruction(&leg, tick.now_micros, sample) {
            w.halt(&leg, stopped);
            continue;
        }
        if !finite_point(at.x, at.y, at.z) {
            log::error!(
                "refused a non-finite spline advance for guid {} — dropping the leg",
                leg.guid
            );
            w.drop_leg(leg.guid);
            continue;
        }
        if w.movement_blocked(leg.guid) {
            w.halt(&leg, at);
            continue;
        }
        if !w.follow_leg(&leg, sample, tick.now_ms) {
            continue;
        }
        if sample.landed {
            w.drop_leg(leg.guid);
            if let Some(point) = leg.inform_point {
                arrivals.push((leg.guid, point));
            }
        }
        visited += 1;
    }
    // A callback can move another creature. Finish the snapshot before starting new legs.
    for (guid, point) in arrivals {
        w.movement_inform(guid, MovementInform::Point(point));
    }
    visited
}

// The client refuses zero-length legs below the waypoint arrival threshold.
const WAYPOINT_ARRIVE_YD: f32 = 0.5;

/// A patrol goes straight to a point this near and looks for a way to a further one.
pub(super) const PATROL_REACH_YD: f32 = 40.0;

// Wander legs span the sense cadence, rather than one movement firing.
const WANDER_HOP_SECS: f32 = MOVE_TICK_SECS * SENSE_EVERY_N_TICKS as f32;

fn idle_order(
    w: &impl IdleSink,
    tick: &TickContext,
    active: &Awake,
    returns: Option<&TickScope>,
) -> Vec<IdleCreature> {
    let pass = if returns.is_some() {
        Pass::Idle
    } else {
        Pass::Patrol
    };
    let mut candidates = w.idle_creatures(tick, active, pass);
    // Losing the last nearby player can itself trigger an evade. Finish those trips without
    // waking the rest of the cell or admitting the returners to other passes.
    if let Some(scope) = returns {
        let returning = w.sleeping_returns(active, scope);
        if !returning.is_empty() {
            candidates.extend(w.idle_creatures(tick, &returning.into_iter().collect(), pass));
        }
    }
    candidates.sort_unstable_by_key(|c| c.guid);
    candidates
}

fn moves_itself<W: IdleSink + MotionSink>(w: &W, guid: u64) -> bool {
    !w.engaged(guid) && !w.movement_suppressed(guid, false)
}

fn patrol<W: IdleSink + MotionSink>(w: &mut W, tick: &TickContext, active: &Awake) -> usize {
    let mut visited = 0usize;
    for c in idle_order(w, tick, active, None) {
        visited += 1;
        // A leg and a stay at a waypoint both end at `leg_ends_ms`, which costs no read.
        if leg_in_flight(tick.now_ms, c.leg_ends_ms)
            || !moves_itself(w, c.guid)
            || w.patrol_paused(c.guid)
            || w.returning_home(c.guid)
            || w.pending_facing(c.guid).is_some()
            || w.follow_target_at(c.guid).is_some()
            || w.formation(&w.idle_spawn(c.guid)).is_some()
        {
            continue;
        }
        // Keep the last point live through its wait, scripts and movement inform.
        if c.wp_target == 0 && w.script_repeat(c.guid) == Some(false) {
            w.finish_script_path(c.guid);
            continue;
        }
        let mut route = w.route_of(c.guid);
        if route.is_empty() || (route.len() == 1 && w.script_repeat(c.guid).is_none()) {
            continue;
        }
        route.sort_unstable_by_key(|wp| wp.id);
        if w.script_repeat(c.guid).is_none() && w.launch_cyclic_path(c.guid, &route) {
            continue;
        }
        if let Some(to) = patrol_destination(w, tick, &c, &route) {
            if w.script_repeat(c.guid).is_none() || !w.launch_script_waypoint(c.guid, to) {
                walk_toward_waypoint(w, &c, to);
            }
        }
    }
    visited
}

const WANDER_START_MS: u32 = 1000;
const WANDER_ENDS_MS: u32 = 1000;

// Walkers can land on a floor far below the route point.
fn at_waypoint(w: &impl IdleSink, c: &IdleCreature, waypoint: Point, yards: f32) -> bool {
    (waypoint.x - c.at.x).hypot(waypoint.y - c.at.y) < yards
        && (dist_sq(waypoint, c.at) < yards * yards || !w.can_fly(c.guid))
}

/// Where the patroller walks this firing; `None` while it stays where it stands. Arriving at its
/// cursor runs what the point asks, as vmangos `OnArrived`, and moves the cursor on.
fn patrol_destination<W: IdleSink + MotionSink>(
    w: &mut W,
    tick: &TickContext,
    c: &IdleCreature,
    route: &[Waypoint],
) -> Option<Point> {
    let Some(at) = route.iter().position(|wp| wp.id == c.wp_target) else {
        // vmangos starts a path at its first point; a cursor the route lost takes the nearest.
        let first = if c.wp_target == 0 {
            route[0]
        } else {
            let points: Vec<(f32, f32)> = route.iter().map(|wp| (wp.at.x, wp.at.y)).collect();
            route[nearest_waypoint_idx(c.at.x, c.at.y, &points)]
        };
        w.aim_at_waypoint(c.guid, first.id);
        return Some(first.at);
    };
    let here = route[at];
    // A zero cursor ends a one-shot route after the last arrival (including its wander).
    let terminal = at + 1 == route.len() && w.script_repeat(c.guid) == Some(false);
    let next = route[next_waypoint_idx(at, route.len())];
    let cursor = if terminal { 0 } else { next.id };
    let reached = at_waypoint(w, c, here.at, WAYPOINT_ARRIVE_YD);
    // Only a point with a wander keeps state between firings, so only it reads the progress row.
    if here.wander_yd > 0.0 {
        let progress = w.patrol_progress(c.guid);
        if let (true, Some(ends_ms)) = (progress.reached == here.id, progress.wander_ends_ms) {
            return wander_at_waypoint(w, tick, c, here, cursor, progress, ends_ms);
        }
    }
    if !reached {
        return Some(here.at);
    }
    let wanders = here.wait_ms != 0 && here.wander_yd > 0.0;
    w.patrol_step(
        c.guid,
        PatrolStep {
            cursor: if wanders { here.id } else { cursor },
            hold_ms: if wanders {
                WANDER_START_MS.min(here.wait_ms)
            } else {
                here.wait_ms
            },
            facing: here.facing,
            progress: PatrolProgress {
                reached: here.id,
                wander_ends_ms: wanders.then(|| wait_ends_ms(tick.now_ms, here.wait_ms)),
                wander_steps: 0,
            },
            script_id: here.script_id,
        },
    );
    if (here.source_point != 0 || w.script_repeat(c.guid).is_some())
        && w.movement_inform(c.guid, MovementInform::Waypoint(here.source_point))
    {
        return None;
    }
    (!terminal && here.wait_ms == 0).then_some(next.at)
}

fn wander_pause_ms(w: &impl IdleSink, progress: &mut PatrolProgress, radius: f32) -> u32 {
    // RandomMovementGenerator starts with zero steps. Its first move earns a full rest.
    if progress.wander_steps == 0 {
        let pause = (4 + w.roll() % 7) * 1000;
        progress.wander_steps = (w.roll() % if radius <= 1.0 { 3 } else { 9 }) as u8;
        pause
    } else {
        progress.wander_steps -= 1;
        50
    }
}

/// vmangos `MoveRandom` around a waypoint for its wait, then back to the point and a second there.
fn wander_at_waypoint<W: IdleSink>(
    w: &mut W,
    tick: &TickContext,
    c: &IdleCreature,
    here: Waypoint,
    next: u64,
    mut progress: PatrolProgress,
    ends_ms: u32,
) -> Option<Point> {
    let flying = w.can_fly(c.guid);
    if !leg_in_flight(tick.now_ms, ends_ms) {
        if flying && !at_waypoint(w, c, here.at, WAYPOINT_ARRIVE_YD) {
            return Some(here.at);
        }
        if !flying && (here.at.x, here.at.y) != (c.at.x, c.at.y) {
            w.commit_leg(
                c.guid,
                Leg {
                    to: (here.at.x, here.at.y),
                    z_fallback: here.at.z,
                    dur_ms: 1000,
                    gait: w.idle_gait(c.guid, Gait::Walk),
                    hold_until_landed: true,
                },
            );
            return None;
        }
        w.patrol_step(
            c.guid,
            PatrolStep {
                cursor: next,
                hold_ms: WANDER_ENDS_MS,
                facing: None,
                progress: PatrolProgress {
                    reached: here.id,
                    ..PatrolProgress::default()
                },
                script_id: 0,
            },
        );
        return None;
    }
    if !at_waypoint(w, c, here.at, here.wander_yd + WAYPOINT_ARRIVE_YD) {
        return Some(here.at);
    }
    let to = wander_point(here.at.x, here.at.y, w.roll(), w.roll(), here.wander_yd);
    let gait = w.idle_gait(c.guid, Gait::Walk);
    let speed = w.speed_of(c.guid, gait);
    let dur_ms = if flying {
        let at = Point {
            x: to.0,
            y: to.1,
            z: here.at.z,
        };
        let mut leg = flight_leg(c.at, at, speed, gait);
        if leg.dur_ms == 0 {
            return None;
        }
        leg.hold_until_landed = false;
        w.commit_flight(c.guid, leg, None);
        leg.dur_ms
    } else {
        let step = w.navigate(c.guid, to, 2.0 * here.wander_yd, 0.0);
        let (x, y, dur_ms) = leg_toward((c.at.x, c.at.y), step, speed)?;
        w.commit_leg(
            c.guid,
            Leg {
                to: (x, y),
                z_fallback: here.at.z,
                dur_ms,
                gait,
                hold_until_landed: false,
            },
        );
        dur_ms
    };
    let pause_ms = wander_pause_ms(w, &mut progress, here.wander_yd);
    // Expiry can interrupt a step as well as its pause.
    w.patrol_step(
        c.guid,
        PatrolStep {
            cursor: here.id,
            hold_ms: dur_ms
                .saturating_add(pause_ms)
                .min(ends_ms.wrapping_sub(tick.now_ms)),
            facing: None,
            progress,
            script_id: 0,
        },
    );
    None
}

/// One held leg to a waypoint in reach, else one held walk toward it. A patrol that finds no way
/// goes straight on, so it never stops for good.
fn walk_toward_waypoint<W: IdleSink>(w: &mut W, c: &IdleCreature, to: Point) {
    if at_waypoint(w, c, to, WAYPOINT_ARRIVE_YD) {
        return;
    }
    let gait = w.idle_gait(c.guid, Gait::Walk);
    let speed = w.speed_of(c.guid, gait);
    if w.can_fly(c.guid) {
        w.commit_flight(c.guid, flight_leg(c.at, to, speed, gait), None);
        return;
    }
    let dist_sq = dist_sq(to, c.at);
    if dist_sq > PATROL_REACH_YD * PATROL_REACH_YD {
        if let Some(points) = w.patrol_walk(c.guid, to) {
            let ms = chase_math::duration(c.at, &points, speed);
            w.commit_patrol_walk(c.guid, &points, ms, gait);
            return;
        }
    }
    w.commit_leg(
        c.guid,
        Leg {
            to: (to.x, to.y),
            z_fallback: to.z,
            dur_ms: (dist_sq.sqrt() / speed * 1000.0) as u32,
            gait,
            hold_until_landed: true,
        },
    );
}

fn flight_leg(from: Point, to: Point, speed: f32, gait: Gait) -> Leg {
    use lyracore_shared::movement_path::{distance, sample, MAX_DISTANCE};

    let from = (from.x, from.y, from.z);
    let to = (to.x, to.y, to.z);
    let length = distance(from, to);
    let (x, y, z) = if length > MAX_DISTANCE {
        // Leave enough of the climb for a final leg outside the arrival radius.
        let step = MAX_DISTANCE.min(length - 2.0 * WAYPOINT_ARRIVE_YD);
        sample(from, &[to], step / length).0
    } else {
        to
    };
    Leg {
        to: (x, y),
        z_fallback: z,
        dur_ms: (distance(from, (x, y, z)) / speed * 1000.0).ceil() as u32,
        gait,
        hold_until_landed: true,
    }
}

/// Returns the sensors visited and the creatures pulled.
// Decide every pull before hooks run Package code that can change the candidates.
fn aggro<W: EngageSink + IdleSink>(
    w: &mut W,
    scope: &TickScope,
    active: &Awake,
) -> (usize, Vec<u64>) {
    let targets: Vec<AggroTarget> = w
        .proximity_targets(scope)
        .into_iter()
        .filter(|p| is_aggro_candidate(p.dead, p.godmode, p.taxi_flying))
        .collect();
    aggro_with_targets(w, active, &targets)
}

fn aggro_with_targets<W: EngageSink + IdleSink>(
    w: &mut W,
    active: &Awake,
    targets: &[AggroTarget],
) -> (usize, Vec<u64>) {
    let targets = Targets::new(targets);
    let mut sensors = w.sensing_for_targets(active, &targets);
    sensors.sort_unstable_by_key(|c| c.guid);
    let mut pulls = Vec::new();
    let mut additional = Vec::new();
    let mut spawners = Vec::new();
    let mut calls = Vec::new();
    let mut assisting = HashSet::new();
    for (escort, enemies) in w.escort_assists(active) {
        let Some((&first, others)) = enemies.split_first() else {
            continue;
        };
        assisting.insert(escort);
        if w.attack_victim(escort).is_some() {
            additional.push((escort, enemies));
        } else {
            pulls.push((escort, first));
            if !others.is_empty() {
                additional.push((escort, others.to_vec()));
            }
        }
    }
    for s in &sensors {
        if assisting.contains(&s.guid) {
            continue;
        }
        let targets = &targets.of(s);
        if let Some(range) = s.guard_range {
            if let Some(enemy) = guard_enemy(w, s, targets, range) {
                calls.push((s.guid, enemy));
            }
            if s.victim.is_some() && !s.notices_additional {
                continue;
            }
        }
        if s.map_id == 531
            && s.instance_id != 0
            && matches!(
                s.entry,
                super::ouro::SPAWNER | super::ouro::SCARAB | super::ouro::MOUND
            )
        {
            if let Some(player) = super::ouro::notice(w, s, targets) {
                match s.entry {
                    super::ouro::SPAWNER => spawners.push(s.guid),
                    super::ouro::MOUND => w.queue_mound_player(s.guid, player),
                    _ => pulls.push((s.guid, player)),
                }
            }
            continue;
        }
        if w.returning_home(s.guid)
            || s.cannot_act
            || s.react_state == crate::creatures::CreatureReactState::Passive
        {
            continue;
        }
        let mut noticed = Vec::new();
        match nearest_noticed(w, s, targets, &mut noticed) {
            Some(Notice::Attack(victim)) if s.victim.is_none() => {
                pulls.push((s.guid, victim));
                noticed.retain(|&guid| guid != victim);
            }
            Some(Notice::Alert(invoker, at)) if s.victim.is_none() => w.alert(s.guid, invoker, at),
            _ => {}
        }
        if !noticed.is_empty() {
            // Enter the chosen victim first, then allocate threat IDs in source order.
            noticed.sort_unstable();
            additional.push((s.guid, noticed));
        }
    }
    for (caller, enemy) in calls {
        w.sight_guard(caller, enemy);
    }
    for guid in spawners {
        w.spawn_ouro(guid);
    }
    for &(creature, victim) in &pulls {
        w.engage(creature, victim, Pull::Noticed);
    }
    // Creature::EnterCombatWithTarget adds later enemies without replaying AttackStart.
    for (creature, targets) in additional {
        w.engage_additional(creature, &targets);
    }
    (
        sensors.len(),
        pulls.into_iter().map(|(creature, _)| creature).collect(),
    )
}

enum Notice {
    Attack(u64),
    Alert(u64, Point),
}

// BasicAI calls a guard when it cannot initiate a fresh attack, including against its victim.
fn guard_enemy<W: EngageSink>(
    w: &W,
    s: &Sensor,
    targets: &[&AggroTarget],
    range: f32,
) -> Option<u64> {
    let can_attack = s.aggro_range.is_some()
        && !s.cannot_act
        && s.react_state == crate::creatures::CreatureReactState::Aggressive;
    lowest_guid(targets, |p| {
        if !p.is_player
            || p.dead
            || p.godmode
            || p.taxi_flying
            || p.map_id != s.map_id
            || p.instance_id != s.instance_id
            || !guard_candidate(s.victim, s.notices_additional, can_attack, p.guid)
            || s.pvp_only && p.unit_flags & lyracore_shared::constants::unit_flags::PVP == 0
        {
            return false;
        }
        let d2 = dist_sq(s.at, p.at);
        if d2 >= range * range
            || !s.flying
                && (s.at.z - p.at.z).abs() > 3.0 + p.bounding_radius + w.sensor_radius(s.guid)
        {
            return false;
        }
        if let Some(skill) = p.stealth {
            let (sin, cos) = s.orientation.sin_cos();
            let front = (p.at.x - s.at.x) * cos + (p.at.y - s.at.y) * sin >= 0.;
            if !matches!(
                stealth_response(s.level, p.level, s.detect_bonus, skill, front, d2.sqrt()),
                StealthResponse::Detect
            ) {
                return false;
            }
        }
        crate::combat::targetable_by((s.unit_flags, false), (p.unit_flags, true))
            && w.sight_reaction(s, p.guid, p.faction_template) == crate::combat::Relation::Hostile
            && w.accessible(s, p.at)
            && w.line_of_sight(s.guid, Some(s.at), p.guid, p.at)
    })
}

/// The lowest GUID that `accepts`. A unit above the best so far is not tested.
pub(super) fn lowest_guid(
    targets: &[&AggroTarget],
    accepts: impl Fn(&AggroTarget) -> bool,
) -> Option<u64> {
    targets.iter().fold(None, |best, p| match best {
        Some(guid) if guid <= p.guid => best,
        _ if accepts(p) => Some(p.guid),
        _ => best,
    })
}

fn guard_candidate(
    victim: Option<u64>,
    notices_additional: bool,
    can_attack: bool,
    player: u64,
) -> bool {
    victim == Some(player) || (!can_attack && (victim.is_none() || notices_additional))
}

#[test]
fn civilians_call_guards_for_their_victim_or_when_unable_to_attack() {
    assert!(guard_candidate(Some(1), false, true, 1));
    assert!(!guard_candidate(Some(1), false, false, 2));
    assert!(guard_candidate(None, false, false, 2));
    assert!(!guard_candidate(None, false, true, 2));
    assert!(guard_candidate(Some(1), true, false, 2));
}

fn notices_npcs(guard: bool, can_assist: bool, aggro_range: Option<f32>) -> bool {
    (guard || can_assist) && aggro_range.is_some()
}

#[test]
fn without_controlled_targets_only_guards_and_assistants_with_a_range_notice_npcs() {
    assert!(notices_npcs(true, false, Some(0.0)));
    assert!(notices_npcs(false, true, Some(20.0)));
    assert!(!notices_npcs(true, true, None));
    assert!(!notices_npcs(false, false, Some(20.0)));
}

fn nearest_noticed<W: EngageSink>(
    w: &W,
    s: &Sensor,
    targets: &[&AggroTarget],
    noticed: &mut Vec<u64>,
) -> Option<Notice> {
    if s.map_id == 469 && s.entry == super::death_talon::CAPTAIN {
        return super::death_talon::notice(w, s, targets).map(Notice::Attack);
    }
    if s.entry == gargoyle::STONESKIN && w.in_stoneform(s.guid) {
        return gargoyle::notice(w, s, targets).map(Notice::Attack);
    }
    // Creature::EnableMoveInLosEvent also lets BasicAI notice hostile NPCs
    // before they have a victim, including the waves approaching Aynasha.
    let npcs = if notices_npcs(s.guard, s.can_assist, s.aggro_range) {
        w.npc_targets(s)
    } else {
        Vec::new()
    };
    nearest_in_sight(w, s, targets, &npcs, noticed)
}

// Unit::AddToWorld calls ScheduleAINotify(0). CreatureCreatureRelocationWorker
// notifies the resident first, before WorldObject::SummonCreature calls
// JustSummoned. Only consider this arrival, not another nearby enemy.
fn notice_summon<W: EngageSink + IdleSink>(w: &mut W, owner: u64, npc: AggroTarget) -> bool {
    let Some(s) = w.sensing_creatures(&Awake::from_iter([owner])).pop() else {
        return false;
    };
    if !(s.guard || s.can_assist)
        || s.victim.is_some()
        || s.cannot_act
        || w.returning_home(owner)
        || !is_aggro_candidate(npc.dead, npc.godmode, npc.taxi_flying)
    {
        return false;
    }
    if let Some(Notice::Attack(victim)) = nearest_in_sight(w, &s, &[], &[npc], &mut Vec::new()) {
        w.engage(owner, victim, Pull::Noticed);
        if w.attack_victim(owner).is_some_and(|v| v.0 == victim) {
            w.enter_combat(owner);
            w.enter_combat(victim);
            return true;
        }
    }
    false
}

/// How far the relocation notifier reaches for a creature without a scripted range.
const NOTICE_MAX_YD: f32 = 40.0;

/// How far its script lets the creature notice, from edge to edge.
fn scripted_range(map_id: u32, entry: u32) -> Option<f32> {
    match (map_id, entry) {
        (_, 15634) => Some(90.0),
        (429, 11460) => Some(30.0),
        (531, 15233) => Some(50.0),
        (30, _) => {
            super::alterac_troops::sight(entry).or_else(|| super::alterac_command::sight(entry))
        }
        (533, 16236) => Some(19.0),
        (533, _) => super::u2_e::maggot_sight(entry),
        _ => None,
    }
}

/// How far a creature looks for targets, or `None` for one that asks about each of them.
fn looks_yd(map_id: u32, entry: u32, guard_range: Option<f32>) -> Option<f32> {
    let named = map_id == 531
        && matches!(
            entry,
            super::ouro::SPAWNER | super::ouro::SCARAB | super::ouro::MOUND
        )
        || map_id == 469 && entry == super::death_talon::CAPTAIN
        || entry == gargoyle::STONESKIN;
    let reach = NOTICE_MAX_YD.max(guard_range.unwrap_or_default());
    (!named && reach <= targets::NEAR_YD && scripted_range(map_id, entry).is_none())
        .then_some(reach)
}

fn nearest_in_sight<W: EngageSink>(
    w: &W,
    s: &Sensor,
    targets: &[&AggroTarget],
    npcs: &[AggroTarget],
    noticed: &mut Vec<u64>,
) -> Option<Notice> {
    // Read the creature model only for a candidate that needs it.
    let model = std::cell::OnceCell::new();
    let sensor_radius = || *model.get_or_init(|| w.sensor_radius(s.guid));
    let minion = s.map_id == 429 && s.entry == 11460;
    let temple = s.map_id == 531 && s.entry == 15233 && s.victim.is_none();
    let scripted_range =
        scripted_range(s.map_id, s.entry).filter(|_| temple || (s.map_id, s.entry) != (531, 15233));
    targets
        .iter()
        .map(|p| (*p, true))
        .chain(npcs.iter().map(|p| (p, false)))
        .filter(|(p, _)| {
            p.map_id == s.map_id && p.instance_id == s.instance_id && Some(p.guid) != s.victim
        })
        .filter_map(|(p, controlled)| {
            let d2 = dist_sq(s.at, p.at);
            // The limit holds for stealth too, which hides a unit beyond 30 yards.
            let widest = scripted_range.map_or(NOTICE_MAX_YD, |range| {
                NOTICE_MAX_YD.max(range + p.bounding_radius + sensor_radius())
            });
            let beyond = d2 >= widest * widest;
            // Fixture builds go on, to check that nothing is noticed out there.
            if beyond && !cfg!(feature = "conformance_test_fixture") {
                return None;
            }
            if minion && (!p.is_player || s.victim.is_some()) {
                return None;
            }
            // boss_heiganAI::MoveInLineOfSight ignores units beyond the room entrance.
            if s.entry == crate::encounter::dungeons::naxxramas::HEIGAN_ENTRY && p.at.x > 2825.0 {
                return None;
            }
            let response = p.stealth.map_or(StealthResponse::Detect, |skill| {
                let (sin, cos) = s.orientation.sin_cos();
                let front = (p.at.x - s.at.x) * cos + (p.at.y - s.at.y) * sin >= 0.0;
                stealth_response(s.level, p.level, s.detect_bonus, skill, front, d2.sqrt())
            });
            let mut defending = false;
            let notice = match response {
                StealthResponse::Detect => {
                    if controlled
                        && s.pvp_only
                        && p.unit_flags & lyracore_shared::constants::unit_flags::PVP == 0
                    {
                        return None;
                    }
                    let tuned = s.aggro_range?;
                    let mut radius = aggro_radius(
                        s.level,
                        p.level,
                        tuned,
                        s.detect_range_mod + p.detected_range_mod,
                    );
                    let guardian = temple && p.is_player;
                    if guardian && w.feigns_death(p.guid) {
                        return None;
                    }
                    if let Some(range) = scripted_range.filter(|_| guardian || !temple) {
                        radius = range + p.bounding_radius + sensor_radius();
                    } else {
                        // The relocation notifier bounds normal aggro, independently of
                        // GetAttackDistance (also used for the threat area).
                        radius = radius.min(NOTICE_MAX_YD);
                    }
                    // GuardAI and GuardEventAI extend the radius only for a non-friendly
                    // aggressor. Their vertical check applies only to creature targets.
                    if s.guard
                        && p.is_player
                        && d2 < radius.max(30.0).powi(2)
                        && w.sight_reaction(s, p.guid, p.faction_template)
                            != crate::combat::Relation::Friendly
                    {
                        defending = p.contested
                            || w.attack_victim(p.guid).is_some_and(
                                |(victim, faction, npc_flags)| {
                                    // Unit::IsTaxi checks UNIT_NPC_FLAG_FLIGHTMASTER.
                                    npc_flags & lyracore_shared::constants::npc_flags::TAXI != 0
                                        || w.sight_reaction(s, victim, faction)
                                            == crate::combat::Relation::Friendly
                                },
                            );
                        if defending {
                            radius = radius.max(30.0);
                        }
                    }
                    let excess_z = (s.at.z - p.at.z).abs() - 3.0 - p.bounding_radius;
                    if s.react_state != crate::creatures::CreatureReactState::Aggressive
                        || d2 >= radius * radius
                        || (!(minion
                            || guardian
                            || s.flying
                            || s.guard && p.is_player
                            || s.map_id == 30 && super::alterac_troops::sight(s.entry).is_some())
                            && excess_z > 0.0
                            && excess_z > sensor_radius())
                    {
                        return None;
                    }
                    Notice::Attack(p.guid)
                }
                StealthResponse::Alert if p.is_player && p.moving && s.can_alert => {
                    Notice::Alert(p.guid, p.at)
                }
                _ => return None,
            };
            if !crate::combat::targetable_by((s.unit_flags, false), (p.unit_flags, controlled))
                || (s.guard && !w.valid_guard_target(s, p))
                || !(defending
                    || w.sight_reaction(s, p.guid, p.faction_template)
                        == crate::combat::Relation::Hostile
                    || s.guard && w.hostile_to_players(p))
                || !w.accessible(s, p.at)
                || !w.line_of_sight(s.guid, Some(s.at), p.guid, p.at)
            {
                return None;
            }
            crate::pass::audit("the widest notice range", || beyond, || false);
            if s.notices_additional && matches!(notice, Notice::Attack(_)) {
                noticed.push(p.guid);
            }
            // A visible attacker takes precedence over a warning, even if farther away.
            Some((matches!(notice, Notice::Alert(..)), d2, p.guid, notice))
        })
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then(a.2.cmp(&b.2))
        })
        .map(|(_, _, _, notice)| notice)
}

pub(super) fn dist_sq(a: Point, b: Point) -> f32 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

enum PetAction {
    Despawn,
    Engage(u64),
    StandDown,
    Restage {
        at: Point,
        map_id: u32,
        instance_id: u64,
    },
    Follow(Leg),
    Transfer(u64),
}

fn pet_behavior<W: PetSink + IdleSink>(w: &mut W, tick: &TickContext, candidates: &[u64]) -> usize {
    let pets = w.pets(&tick.scope, candidates);
    let visited = pets.len();
    let mut actions: Vec<(u64, PetAction)> = Vec::new();
    for pet in &pets {
        if pet.dead {
            actions.push((pet.guid, PetAction::Despawn));
            continue;
        }
        if pet.suppressed {
            continue;
        }
        let Some(owner) = pet.owner else {
            actions.push((pet.guid, PetAction::Despawn));
            continue;
        };
        let next = pet_victim(w, pet, &owner);
        // KilledUnit interrupts the old cast even when another victim is available.
        // An explicit switch to a valid target leaves the current cast alone.
        let replacing = pet.player_pet && pet.victim != next && next != Some(pet.attack_target);
        if pet.victim.is_some() && (next.is_none() || replacing) {
            actions.push((pet.guid, PetAction::StandDown));
        }
        if let Some(victim) = next {
            actions.push((pet.guid, PetAction::Engage(victim)));
            continue;
        }
        if let Some(action) = follow(w, tick.sense_secs, pet, &owner, None) {
            actions.push((pet.guid, action));
        }
    }
    for (guid, action) in actions {
        match action {
            PetAction::Despawn => w.dismiss(guid),
            PetAction::Engage(victim) => w.take_victim(guid, victim),
            PetAction::StandDown => w.stand_down(guid),
            PetAction::Restage {
                at,
                map_id,
                instance_id,
            } => w.restage(guid, at, map_id, instance_id, tick.now_ms),
            PetAction::Transfer(target) => w.transfer_follower(guid, target),
            PetAction::Follow(leg) => w.commit_leg(guid, leg),
        }
    }
    for pet in pets.iter().filter(|pet| !pet.dead && pet.owner.is_some()) {
        w.watch_autocast(pet.guid);
    }
    visited
}

fn pet_victim<W: PetSink>(w: &mut W, pet: &Pet, owner: &PetOwner) -> Option<u64> {
    let target = pet.attack_target;
    if target != 0 {
        if w.pet_may_attack(pet, target) {
            return Some(target);
        }
        w.cancel_attack_order(owner.guid);
    }
    // PetAI::OwnerAttacked and OwnerAttackedBy leave a living victim alone.
    if !pet.command_follow && pet.react != PetReact::Passive {
        if let Some(victim) = pet.victim.filter(|&guid| w.pet_may_attack(pet, guid)) {
            return Some(victim);
        }
    }
    // MoveInLineOfSight skips both kinds of return. Only a clicked Follow
    // also blocks AttackedBy and OwnerAttackedBy.
    let returning = match pet.command {
        PetOrder::Follow if pet.command_follow || pet.resume_follow => {
            if at_owner(pet, owner) {
                w.reached_owner(owner.guid);
                false
            } else if pet.command_follow {
                return None;
            } else {
                true
            }
        }
        PetOrder::Stay(at) if pet.player_pet => pet::away_from_stay(pet.at.x, pet.at.y, at.x, at.y),
        _ => false,
    };
    if pet.react == PetReact::Passive {
        return None;
    }
    // PetAI::SelectNextTarget checks the pet's attackers before assisting its owner.
    if let Some(attacker) = w.attacker_of(pet, pet.guid) {
        return Some(attacker);
    }
    // OwnerAttacked skips an idle player pet. KilledUnit may still select a replacement.
    if (!pet.player_pet || pet.in_combat || pet.victim.is_some() || target != 0)
        && w.pet_may_attack(pet, owner.combat_target)
    {
        return Some(owner.combat_target);
    }
    if let Some(attacker) = w.attacker_of(pet, owner.guid) {
        return Some(attacker);
    }
    match pet.react {
        PetReact::Aggressive if !returning => w.nearest_hostile_to(pet),
        _ => None,
    }
}

/// KilledUnit can select an attacker before its first swing. Ordinary retaliation
/// comes from AttackedBy, never from a timestamp stored on an attack row.
fn incoming_attack(pet: &Pet, attacked: bool) -> bool {
    pet.victim.is_some() || pet.attack_target != 0 || attacked
}

pub(super) const PET_FOLLOW_DIST: f32 = 2.0;

fn at_owner(pet: &Pet, owner: &PetOwner) -> bool {
    pet.map_id == owner.map_id
        && pet.instance_id == owner.instance_id
        && dist_sq(pet.at, owner.at) < follow_hold_sq(owner.combined_radii)
}

pub(super) fn follow_hold_sq(combined_radii: f32) -> f32 {
    (1.4 * PET_FOLLOW_DIST + combined_radii).powi(2)
}

/// vmangos FollowMovementGenerator measures the offset from the edges of both models.
/// PET_FOLLOW_ANGLE is a quarter turn to the owner's left.
pub(crate) fn follow_aim(
    pet_at: Point,
    owner_at: Point,
    orientation: f32,
    combined_radii: f32,
    moving: bool,
) -> Option<(f32, f32)> {
    if !moving && dist_sq(pet_at, owner_at) < follow_hold_sq(combined_radii) {
        return None;
    }
    Some(pet_follow_point(
        owner_at.x,
        owner_at.y,
        orientation,
        combined_radii,
    ))
}

pub(super) fn pet_follow_point(
    x: f32,
    y: f32,
    orientation: f32,
    combined_radii: f32,
) -> (f32, f32) {
    let distance = PET_FOLLOW_DIST + combined_radii;
    let (sin, cos) = orientation.sin_cos();
    (x - distance * sin, y + distance * cos)
}

/// `walkable` is the owner's `follow_spot` when the caller already knows it.
fn follow<W: IdleSink>(
    w: &W,
    sense_secs: f32,
    pet: &Pet,
    owner: &PetOwner,
    walkable: Option<(f32, f32)>,
) -> Option<PetAction> {
    if pet.map_id != owner.map_id || pet.instance_id != owner.instance_id {
        return Some(PetAction::Restage {
            at: owner.at,
            map_id: owner.map_id,
            instance_id: owner.instance_id,
        });
    }
    // Standing down interrupts the cast before the leg starts.
    if pet.casting && pet.victim.is_none() {
        return None;
    }
    if pet.command == PetOrder::Follow && w.different_transports(pet.guid, owner.guid) {
        return Some(PetAction::Transfer(owner.guid));
    }
    let (aim, z_fallback) = match pet.command {
        PetOrder::Stay(at) => ((at.x, at.y), at.z),
        PetOrder::Follow => {
            let spot = follow_aim(
                pet.at,
                owner.follow_at,
                owner.orientation,
                owner.deck_radius.unwrap_or(owner.combined_radii),
                owner.either_moving,
            )?;
            let aim = walkable.unwrap_or_else(|| w.follow_spot(owner, spot));
            (aim, owner.follow_at.z)
        }
    };
    if aim == (pet.at.x, pet.at.y) {
        return None;
    }
    let runner = if pet.player_pet && pet.command == PetOrder::Follow {
        owner.guid
    } else {
        pet.guid
    };
    let run = w.speed_of(runner, Gait::Run);
    let max_step = run * sense_secs;
    let step = if owner.deck_radius.is_some() {
        aim
    } else if pet.command == PetOrder::Follow {
        w.follow_step(pet.guid, aim, max_step)
    } else {
        w.navigate(pet.guid, aim, max_step, 0.0)
    };
    let (x, y, dur_ms) = leg_toward((pet.at.x, pet.at.y), step, run)?;
    Some(PetAction::Follow(Leg {
        to: (x, y),
        z_fallback,
        dur_ms,
        gait: Gait::Run,
        hold_until_landed: false,
    }))
}

fn cast<W: CastSink + EngageSink>(
    w: &mut W,
    scope: &TickScope,
    chosen: impl Fn(u64) -> bool,
) -> usize {
    let mut casters = w.casters(scope);
    casters.retain(|c| chosen(c.guid));
    casters.sort_unstable_by_key(|c| c.guid);
    let visited = casters.len();
    // Choose every cast before applying one so earlier effects cannot change later choices.
    let mut ready: Vec<(Caster, Vec<(u32, u64)>)> = Vec::new();
    for c in casters {
        if c.cannot_act || c.casting {
            continue;
        }
        let mut rotation = w.rotation_of(c.guid);
        let mut candidates: Vec<(u32, u64)> = if rotation.is_empty() {
            match w.lone_spell(c.guid) {
                Some(spell_id) => vec![(spell_id, c.victim)],
                None => continue,
            }
        } else {
            rotation.sort_unstable_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then(a.authored.cmp(&b.authored))
            });
            rotation
                .iter()
                .filter_map(|o| eligible_cast(w, &c, o))
                .collect()
        };
        if candidates.iter().any(|&(_, t)| t != c.guid) {
            let blocked = c
                .victim_at
                .is_some_and(|at| !w.line_of_sight(c.guid, None, c.victim, at));
            if blocked {
                candidates.retain(|&(_, t)| t == c.guid);
            }
        }
        if !candidates.is_empty() {
            ready.push((c, candidates));
        }
    }
    for (c, candidates) in ready {
        for (spell_id, target) in candidates {
            if w.begin_cast(&c, spell_id, target) {
                break;
            }
        }
    }
    visited
}

fn eligible_cast<W: CastSink>(w: &W, c: &Caster, option: &SpellOption) -> Option<(u32, u64)> {
    let target = match option.when {
        CastWhen::Always => c.victim,
        CastWhen::Hurt(pct) => hp_pct_below(c.health, c.max_health, pct).then_some(c.guid)?,
        CastWhen::VictimLacksIt => (!w.carries(c.victim, option.spell_id)).then_some(c.victim)?,
        CastWhen::SelfLacksIt => (!w.carries(c.guid, option.spell_id)).then_some(c.guid)?,
        CastWhen::Never => return None,
    };
    Some((option.spell_id, target))
}

// vmangos SelectHostileTarget: a creature that has no threat list, or still has an attackable
// melee victim that holds no threat row, does not evade.
fn evades_without_source<W: ThreatSink>(w: &W, f: &Fighter, contenders: &[Contender]) -> bool {
    let victim_outside_list =
        f.victim != 0 && !contenders.iter().any(|c| c.source_guid == f.victim);
    !contenders.is_empty()
        && !f.serves_character
        && !(victim_outside_list && w.can_attack(f.guid, f.victim))
}

enum VictimChoice {
    Switch(u64),
    Evade,
}

/// A taunt holds the creature on its taunter; otherwise threat picks the victim.
fn choose_victim<W: ThreatSink>(w: &W, f: &Fighter) -> Option<VictimChoice> {
    if let Some(pinned) = w.taunted_onto(f.guid) {
        return (pinned != f.victim).then_some(VictimChoice::Switch(pinned));
    }
    let held_in_place = w.held_in_place(f.guid);
    let sources = w.threat_sources(f.guid);
    let contenders: Vec<Contender> = sources
        .iter()
        .map(|source| {
            let in_melee_reach = in_melee_reach(&f.body, &source.body);
            // vmangos: a creature that cannot move ranks a source out of its melee reach low.
            let standing = match source.standing {
                SourceStanding::Free if held_in_place && !in_melee_reach => {
                    SourceStanding::LowPriority
                }
                standing => standing,
            };
            Contender {
                source_guid: source.guid,
                threat: source.threat,
                in_melee_reach,
                standing,
            }
        })
        .collect();
    let selected = w
        .select_threat_victim(f, &contenders)
        .map(|victim| crate::encounter::dungeons::naxxramas::melee_victim(f, &sources, victim));
    match selected {
        Some(victim) if victim != f.victim => Some(VictimChoice::Switch(victim)),
        None if evades_without_source(w, f, &contenders) => Some(VictimChoice::Evade),
        _ => None,
    }
}

fn threat_retarget<W: ThreatSink>(w: &mut W, scope: &TickScope) -> usize {
    let fighters = w.fighters(scope);
    let choices: Vec<(u64, VictimChoice)> = fighters
        .iter()
        .filter_map(|f| choose_victim(w, f).map(|choice| (f.guid, choice)))
        .collect();
    // Every switch lands before any creature evades.
    for (creature, choice) in &choices {
        if let VictimChoice::Switch(victim) = choice {
            w.retarget(*creature, *victim);
        }
    }
    for (creature, choice) in &choices {
        if let VictimChoice::Evade = choice {
            w.evade(*creature);
        }
    }
    fighters.len()
}

/// One creature's `threat_retarget` choice, taken now rather than at the next Sense tick.
fn retarget_one<W: ThreatSink>(w: &mut W, f: &Fighter) {
    match choose_victim(w, f) {
        Some(VictimChoice::Switch(victim)) => w.retarget(f.guid, victim),
        Some(VictimChoice::Evade) => w.evade(f.guid),
        None => {}
    }
}

const BOUNDING_RADIUS_YD: f32 = 0.389;

// Two default bounding radii plus the 0.5 yd vanilla contact distance.
const CHASE_CONTACT_YD: f32 = 2.0 * BOUNDING_RADIUS_YD + 0.5;

const CASTER_HOLD_MARGIN: f32 = 0.9;

const RANGED_HOLD_ARRIVED_SQ: f32 = 0.25;

const FACING_EPSILON_RAD: f32 = 0.005;

fn angle_diff(from: f32, to: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    let mut d = (to - from) % two_pi;
    if d > std::f32::consts::PI {
        d -= two_pi;
    } else if d < -std::f32::consts::PI {
        d += two_pi;
    }
    d
}

const CALL_FOR_HELP_PERIOD_MICROS: u64 = 1_000_000;
const CALL_FOR_HELP_FROM_RESPAWN_YD: f32 = 10.0;

// A creature runs every tick period, so its first tick of each second is vmangos's 1000 ms timer.
fn call_for_help<W: PursuitSink + IdleSink + EngageSink>(w: &mut W, tick: &TickContext) -> usize {
    let tick_micros = (f64::from(tick.tick_secs) * 1_000_000.0) as u64;
    if tick.now_micros % CALL_FOR_HELP_PERIOD_MICROS >= tick_micros {
        return 0;
    }
    let mut calls = 0;
    for (guid, victim, at) in w.help_callers(&tick.scope) {
        let away = w.respawn_point(guid).is_some_and(|home| {
            dist_sq(at, home) > (CALL_FOR_HELP_FROM_RESPAWN_YD + w.sensor_radius(guid)).powi(2)
        });
        if away {
            w.call_for_help(guid, victim);
            calls += 1;
        }
    }
    calls
}

fn chase<W: PursuitSink + MotionSink + IdleSink + EngageSink>(
    w: &mut W,
    tick: &TickContext,
) -> usize {
    let mut pursuits = w.pursuits(&tick.scope);
    // A creature without a leg stands still, so it searches before one that is still moving.
    pursuits.sort_unstable_by_key(|c| (c.motion.leg.is_some(), c.guid));
    let visited = pursuits.len();
    for c in pursuits {
        chase_one(w, tick.now_ms, c);
    }
    visited
}

fn chase_one<W: PursuitSink + MotionSink + IdleSink + EngageSink>(
    w: &mut W,
    now_ms: u32,
    c: Pursuit,
) {
    // TargetedMovementGenerator.cpp:103–110 marks the generator
    // unreachable without a path search or a path-failure callback.
    // Do not retain a projected destination across coordinate frames.
    if c.different_transports {
        if c.chase_sample.is_some() {
            w.remember_chase(&c, None);
        }
        let failed = chase_allowed(w, c.guid, &c.motion) && !must_stand(w, c.guid, &c.motion);
        w.record_chase(w.chase_entries(&c), failed);
        if failed || c.chase_failed {
            w.chase_reachability(&c, failed);
        }
        return;
    }
    let moving = crate::combat::is_translating(c.victim_movement_flags);
    let at = c.victim_at;
    let changed = c
        .chase_sample
        .is_none_or(|s| s.changed((at.x, at.y, at.z), moving));
    let delayed = changed && c.chase_sample.is_some_and(|s| !s.due(now_ms));
    if delayed && !must_stand(w, c.guid, &c.motion) {
        return;
    }
    if !chase_allowed(w, c.guid, &c.motion) {
        if c.chase_sample.is_some() {
            w.remember_chase(&c, None);
        }
        if c.chase_failed {
            w.chase_reachability(&c, false);
        }
        return;
    }
    // A delayed mover reaching this point was already checked above.
    let result = if delayed || must_stand(w, c.guid, &c.motion) {
        stand_and_face(w, &c);
        ChaseResult::Clear
    } else {
        // TargetNotReachable can despawn the attacker inside chase_result.
        let entries = w.chase_entries(&c);
        let result = chase_result(w, now_ms, &c);
        match result {
            ChaseResult::Launched => w.chase_pause(&c, true),
            ChaseResult::Clear if c.motion.leg.is_none() => w.chase_pause(&c, false),
            _ => {}
        }
        w.record_chase(entries, matches!(result, ChaseResult::Unreachable));
        result
    };
    if !matches!(result, ChaseResult::Deferred)
        && (changed
            || matches!(result, ChaseResult::Launched)
            || c.chase_sample
                .is_some_and(|s| s.spline_until_ms != c.victim_spline_until_ms))
    {
        w.remember_chase(
            &c,
            Some(crate::combat::engage::ChaseSample {
                x: at.x,
                y: at.y,
                z: at.z,
                moving,
                spline_until_ms: c.victim_spline_until_ms,
                recheck_ms: now_ms.wrapping_add(if matches!(result, ChaseResult::Launched) {
                    500
                } else {
                    100
                }),
            }),
        );
    }
    let failed = result.unreachable(&c);
    if failed || c.chase_failed {
        w.chase_reachability(&c, failed);
    }
}

enum ChaseResult {
    Launched,
    Clear,
    Unreachable,
    Deferred,
}

impl ChaseResult {
    fn unreachable(self, c: &Pursuit) -> bool {
        match self {
            Self::Unreachable => true,
            // Keep evaluating the last failed path while waiting for navigation
            // budget. Separation across transports leaves no path to carry over.
            Self::Deferred => c.chase_failed && c.chase_sample.is_some(),
            Self::Launched | Self::Clear => false,
        }
    }
}

fn chase_allowed(w: &impl MotionSink, guid: u64, motion: &ChaseMotion) -> bool {
    !motion.routing
        && !motion.sessile
        && !motion.leg.as_ref().is_some_and(|leg| leg.protected)
        && !w.movement_suppressed(guid, true)
}

fn must_stand(w: &impl PursuitSink, guid: u64, motion: &ChaseMotion) -> bool {
    motion.stay || w.holds_position(guid) || w.movement_ends_cast(guid)
}

fn chase_result<W: PursuitSink + MotionSink + IdleSink + EngageSink>(
    w: &mut W,
    now_ms: u32,
    c: &Pursuit,
) -> ChaseResult {
    // ChaseMovementGenerator::Initialize changes mode even for a victim already in reach.
    if c.walking {
        w.start_running(c.guid);
    }
    let back_off_from = c.motion.leg.as_ref().map_or(0, |leg| leg.back_off_from);
    if back_off_from != 0 && (back_off_from != c.victim || w.casting(c.guid)) {
        stand_and_face(w, c);
        return ChaseResult::Clear;
    }
    let gap_sq = dist_sq(c.at, c.victim_at);
    if gap_sq > CHASE_LEASH_SQ {
        return ChaseResult::Unreachable;
    }
    if let Some((target, offset, angle, radii)) = w.scripted_chase(c.guid) {
        // ChaseMovementGenerator::_lostTarget never changes the attack victim.
        if target != c.victim {
            return ChaseResult::Clear;
        }
        if offset > 0.0 {
            if let Some((x, y)) = super::eventai::movement::follow_point(
                c.at,
                c.victim_at,
                c.victim_orientation,
                radii,
                crate::combat::is_translating(c.victim_movement_flags) || c.motion.leg.is_some(),
                offset,
                angle,
            ) {
                return commit_chase_leg(
                    w,
                    c,
                    Point {
                        x,
                        y,
                        z: c.victim_at.z,
                    },
                    None,
                );
            }
            return ChaseResult::Clear;
        }
    }
    if c.chase_distance > 0.0 {
        return hold_at_chase_distance(w, c, gap_sq);
    }
    // A blocked ray can be needed again by the melee and caster checks.
    // Share only before committing movement or running unreachable callbacks.
    let sight =
        std::cell::LazyCell::new(|| w.line_of_sight(c.guid, Some(c.at), c.victim, c.victim_at));
    let size_sum = std::cell::LazyCell::new(|| w.sensor_radius(c.guid) + w.sensor_radius(c.victim));
    let posture = w.authored_ranged_posture(c.guid);
    if let Some(aim) = posture.and_then(|(distance, angle)| {
        (distance > 0.0 && *sight).then(|| ranged_hold_point(c, distance, angle))
    }) {
        if dist_sq(c.at, aim) <= RANGED_HOLD_ARRIVED_SQ {
            stand_and_face(w, c);
        } else {
            return commit_chase_leg(w, c, aim, None);
        }
        return ChaseResult::Clear;
    }
    let victim_moving = crate::combat::is_translating(c.victim_movement_flags);
    if c.motion.leg.is_some() && posture.is_none() {
        let hold = w.caster_hold_range(c.guid) * CASTER_HOLD_MARGIN;
        if hold > 0.0 && gap_sq <= hold * hold && *sight {
            stand_and_face(w, c);
            return ChaseResult::Clear;
        }
    }
    let future = c.predicted.unwrap_or(c.victim_at);
    if c.motion.leg.is_some() {
        if back_off_from != 0 {
            if !in_chase_reach(c) {
                stand_and_face(w, c);
            }
            return ChaseResult::Clear;
        }
        if c.chase_sample.is_some_and(|s| !s.due(now_ms)) {
            return ChaseResult::Clear;
        }
        if gap_sq < size_sum.powi(2) {
            stand_and_face(w, c);
            return ChaseResult::Clear;
        }
        if c.chase_sample.is_some_and(|s| {
            !s.changed((c.victim_at.x, c.victim_at.y, c.victim_at.z), victim_moving)
        }) {
            return ChaseResult::Clear;
        }
    }
    // _setTargetLocation skips the launch in reach. Only an actual
    // overlap above interrupts a running melee spline.
    if in_chase_reach(c)
        && (c.predicted.is_none() || can_reach(c, c.at, future))
        && ((!c.chase_failed
            && c.chase_sample.is_some_and(|s| {
                !s.changed((c.victim_at.x, c.victim_at.y, c.victim_at.z), victim_moving)
            }))
            || *sight)
    {
        if c.motion.leg.is_none() && !back_off(w, now_ms, c, gap_sq) {
            stand_and_face(w, c);
        }
        return ChaseResult::Clear;
    }
    if c.motion.leg.is_none() && posture.is_none() {
        let hold = w.caster_hold_range(c.guid) * CASTER_HOLD_MARGIN;
        if hold > 0.0 && gap_sq <= hold * hold && *sight {
            return ChaseResult::Clear;
        }
    }
    let stop = if victim_moving {
        DEFAULT_COMBAT_REACH_YD
    } else {
        standing_reach_yd(c.combat_reach, c.victim_combat_reach) - 0.5
    };
    let others = if victim_moving && c.victim_is_character {
        0
    } else {
        w.spread_count(c).saturating_sub(1)
    };
    let turn = if others == 0 {
        0.0
    } else {
        let size = *size_sum;
        let size = if size < 0.1 { BOUNDING_RADIUS_YD } else { size };
        std::f32::consts::PI * (0.5 - w.roll() as f32 / u32::MAX as f32) * others as f32 / size
            * 0.3
    };
    let aim = chase_math::contact(c.at, c.victim_at, future, stop, turn);
    if aim == c.at {
        return ChaseResult::Clear;
    }
    let Some(aim) = w.attack_point(c, future, aim) else {
        return ChaseResult::Unreachable;
    };
    match commit_chase_leg(w, c, aim, Some(c.victim_at)) {
        ChaseResult::Unreachable
            if posture.is_some()
                || (in_chase_reach(c)
                    && w.line_of_sight(c.guid, Some(c.at), c.victim, c.victim_at)) =>
        {
            ChaseResult::Clear
        }
        result => result,
    }
}

// vmangos `UpdateForCaster` stops a chaser in range; `GetMaxChaseDistance` adds both reaches.
fn hold_at_chase_distance<W: PursuitSink + MotionSink + IdleSink + EngageSink>(
    w: &mut W,
    c: &Pursuit,
    gap_sq: f32,
) -> ChaseResult {
    let hold = c.chase_distance;
    let stand_within = if c.motion.leg.is_some() {
        hold
    } else {
        hold + c.combat_reach + c.victim_combat_reach
    };
    if gap_sq <= stand_within * stand_within
        && w.line_of_sight(c.guid, Some(c.at), c.victim, c.victim_at)
    {
        stand_and_face(w, c);
        return ChaseResult::Clear;
    }
    // Without sight of its victim, it closes until it has it.
    let stop = if gap_sq > hold * hold {
        hold
    } else {
        CHASE_CONTACT_YD
    };
    let aim = chase_math::contact(c.at, c.victim_at, c.victim_at, stop, 0.0);
    commit_chase_leg(w, c, aim, None)
}

// Creature::Update keeps the generator's failed route distinct from
// whether that failure counts towards evade this update.
fn counts_toward_evade(
    c: &Pursuit,
    knocked_back: impl FnOnce() -> bool,
    visible: impl FnOnce() -> bool,
) -> bool {
    c.chase_distance == 0.0
        && !(c.victim_is_character && knocked_back())
        && (!in_chase_reach(c) || !visible())
}

fn in_chase_reach(c: &Pursuit) -> bool {
    can_reach(c, c.at, c.victim_at)
}

fn in_reach_from(c: &Pursuit, at: Point) -> bool {
    can_reach(c, at, c.victim_at)
}

fn can_reach(c: &Pursuit, at: Point, target: Point) -> bool {
    let owner = MeleeBody {
        x: at.x,
        y: at.y,
        z: at.z,
        combat_reach: c.combat_reach,
        is_character: false,
        moving: c.motion.leg.as_ref().is_some_and(|l| l.run),
    };
    let victim = MeleeBody {
        x: target.x,
        y: target.y,
        z: target.z,
        combat_reach: c.victim_combat_reach,
        is_character: c.victim_is_character,
        moving: crate::combat::reach::moving_without_walking(c.victim_movement_flags),
    };
    in_melee_reach(&owner, &victim)
}

fn commit_chase_leg<W: MotionSink + IdleSink + PursuitSink>(
    w: &mut W,
    c: &Pursuit,
    to: Point,
    victim: Option<Point>,
) -> ChaseResult {
    if c.at == to {
        return ChaseResult::Clear;
    }
    if c.motion
        .leg
        .as_ref()
        .is_some_and(|l| dist_sq(l.dest, to) < 0.0001)
    {
        return ChaseResult::Clear;
    }
    if w.flies_home(c.guid) {
        let gait = w.chase_gait(c.guid);
        let speed = w.speed_of(c.guid, gait);
        let dur_ms = chase_math::duration(c.at, &[(to.x, to.y, to.z)], speed);
        w.commit_leg(
            c.guid,
            Leg {
                to: (to.x, to.y),
                z_fallback: to.z,
                dur_ms,
                gait,
                hold_until_landed: false,
            },
        );
    } else {
        let Some(points) = w.chase_path(c.guid, c.at, to, victim) else {
            return ChaseResult::Deferred;
        };
        if points.is_empty() {
            w.target_not_reachable(c.guid);
            return ChaseResult::Unreachable;
        }
        let gait = w.chase_gait(c.guid);
        let speed = w.speed_of(c.guid, gait);
        let dur_ms = chase_math::duration(c.at, &points, speed);
        w.commit_path(c.guid, &points, dur_ms, gait, false);
    }
    ChaseResult::Launched
}

// ChaseMovementGenerator::DoSpreadIfNeeded. Compare squared separation with
// the capped radius just as the reference does.
fn spread_point<W: IdleSink + PursuitSink + EngageSink>(
    w: &W,
    c: &Pursuit,
    radius: f32,
    target_radius: f32,
) -> Option<(f32, f32)> {
    use std::f32::consts::TAU;

    let (peers, count) = w.spread_peers(c);
    if peers.is_empty() {
        return None;
    }
    let (_, other) = peers.into_iter().find(|&(guid, at)| {
        let other_radius = w.sensor_radius(guid);
        radius - 2.0 < other_radius && dist_sq(c.at, at) < radius.max(other_radius).min(0.25)
    })?;
    let angle = |at: Point| {
        (at.y - c.victim_at.y)
            .atan2(at.x - c.victim_at.x)
            .rem_euclid(TAU)
    };
    let roll = || w.roll() as f32 / u32::MAX as f32;
    let turn = 0.4 + 0.6 * roll();
    let bearing = angle(c.at)
        + if angle(other) > angle(c.at) {
            -turn
        } else {
            turn
        };
    let max = if count > 5 { 4.0 } else { 2.0 };
    let distance = radius + target_radius + 0.8 + (max - 0.8) * roll();
    Some((
        c.victim_at.x + distance * bearing.cos(),
        c.victim_at.y + distance * bearing.sin(),
    ))
}

fn back_off<W: IdleSink + PursuitSink + EngageSink>(
    w: &mut W,
    now_ms: u32,
    c: &Pursuit,
    gap_sq: f32,
) -> bool {
    if c.no_backing
        || crate::combat::is_translating(c.victim_movement_flags)
        || c.motion.leg.is_some()
        || c.chase_sample.is_some_and(|s| !s.due(now_ms))
        || w.casting(c.guid)
    {
        return false;
    }
    // TargetDeepInBounds compares squared distance with half the smaller
    // radius. GetNearPoint then adds the target's own radius once more.
    let owner = w.sensor_radius(c.guid);
    let target = w.sensor_radius(c.victim);
    let backing = gap_sq < owner.min(target) * 0.5
        && c.chase_sample
            .is_none_or(|s| s.changed((c.victim_at.x, c.victim_at.y, c.victim_at.z), false));
    let to = if backing {
        let distance = 1.0 + owner + 2.0 * target;
        (
            c.victim_at.x + distance * c.victim_orientation.cos(),
            c.victim_at.y + distance * c.victim_orientation.sin(),
        )
    } else if let Some(to) = spread_point(w, c, owner, target) {
        to
    } else {
        return false;
    };
    let gap = ((to.0 - c.at.x).powi(2) + (to.1 - c.at.y).powi(2)).sqrt();
    let step = w.navigate(c.guid, to, gap, 0.0);
    if !in_reach_from(
        c,
        Point {
            x: step.0,
            y: step.1,
            z: c.at.z,
        },
    ) {
        return false;
    }
    let speed = w.speed_of(c.guid, Gait::Walk);
    let (x, y) = step;
    if step == (c.at.x, c.at.y) {
        return false;
    }
    let dur_ms = chase_math::duration(c.at, &[(x, y, c.at.z)], speed);
    w.note_spread(c);
    w.commit_back_off(c.guid, c.victim, (x, y), dur_ms);
    true
}

fn ranged_hold_point(pursuit: &Pursuit, distance: f32, angle: f32) -> Point {
    let radial = if angle == 0.0 {
        (pursuit.at.y - pursuit.victim_at.y).atan2(pursuit.at.x - pursuit.victim_at.x)
    } else {
        pursuit.victim_orientation + angle
    };
    Point {
        x: pursuit.victim_at.x + distance * radial.cos(),
        y: pursuit.victim_at.y + distance * radial.sin(),
        z: pursuit.victim_at.z,
    }
}

fn stand_and_face<W: PursuitSink>(w: &mut W, c: &Pursuit) {
    if let Some(bearing) = stand_and_face_bearing(c) {
        if c.motion.leg.is_some() {
            w.face(c.guid, c.at, bearing);
        } else {
            w.turn(c.guid, c.at, bearing);
        }
    }
}

fn stand_and_face_bearing(c: &Pursuit) -> Option<f32> {
    let bearing = (c.victim_at.y - c.at.y).atan2(c.victim_at.x - c.at.x);
    let turning = angle_diff(c.orientation, bearing).abs() > FACING_EPSILON_RAD;
    (c.motion.leg.is_some() || turning).then_some(bearing)
}

fn combat_entry<W: EngageSink>(w: &mut W, scope: &TickScope) -> usize {
    let mut visited = 0usize;
    let mut units: Vec<u64> = Vec::new();
    for e in w.engagements() {
        if !scope.owns(e.attacker, e.instance_id) || e.player_never_swung {
            continue;
        }
        visited += 1;
        units.push(e.attacker);
        units.push(e.victim);
    }
    // vmangos updates a struck creature's combat flag before its Character's. A creature GUID
    // carries a high type word, so it sorts above every Character GUID.
    units.sort_unstable_by(|a, b| b.cmp(a));
    units.dedup();
    for guid in units {
        w.enter_combat(guid);
    }
    visited
}

fn idle_movement<W: IdleSink + MotionSink + PursuitSink>(
    w: &mut W,
    tick: &TickContext,
    active: &Awake,
) -> usize {
    let mut visited = 0usize;
    let mut candidates = {
        let _timer = profile::span("idle.candidates");
        idle_order(w, tick, active, Some(&tick.scope))
    };
    candidates.reverse();
    while let Some(c) = candidates.pop() {
        let guid = c.guid;
        visited += 1;
        visit_idle(w, tick, c);
        take_turns(&mut candidates, w.idle_woken(active, guid), |c| c.guid);
    }
    visited
}

fn visit_idle<W: IdleSink + MotionSink + PursuitSink>(
    w: &mut W,
    tick: &TickContext,
    c: IdleCreature,
) {
    let held = leg_in_flight(tick.now_ms, c.leg_ends_ms);
    if w.rests(tick, &c, held) {
        return;
    }
    let home = match w.haunt(c.guid) {
        None => home_after_other_work(w, tick, &c, held),
        haunt => haunt
            .filter(|_| moves_itself(w, c.guid))
            .filter(|_| !held || !w.script_leg_active(c.guid)),
    };
    let Some(home) = home else {
        return;
    };
    let home_timer = profile::span("idle.home");
    let (hdx, hdy) = (home.at.x - c.at.x, home.at.y - c.at.y);
    if hdx * hdx + hdy * hdy > crate::creatures::rest::home_leash_sq(home.wander_yd) {
        walk_home(w, tick, &c, home);
        return;
    }
    // A wanderer has its own first delay and pauses. The four-second beat alone could skip its first walk.
    if tick.idle_beat(c.guid)
        || (home.wanders && !held && c.leg_ends_ms != 0 && w.wander_between_senses(c.guid))
    {
        profile::end(home_timer);
        let _timer = profile::span("idle.loiter");
        loiter(w, tick, &c, home);
        w.strolls(tick, &c);
    }
}

/// Does what comes before staying at home. Returns the home if there was nothing.
fn home_after_other_work<W: IdleSink + MotionSink + PursuitSink>(
    w: &mut W,
    tick: &TickContext,
    c: &IdleCreature,
    held: bool,
) -> Option<Home> {
    let eligibility = profile::span("idle.eligibility");
    if w.returning_home(c.guid) {
        profile::end(eligibility);
        let _timer = profile::span("idle.return");
        return_home(w, tick, c);
        return None;
    }
    if !moves_itself(w, c.guid) {
        return None;
    }
    if let Some(orientation) = w.pending_facing(c.guid) {
        w.face(c.guid, c.at, orientation);
        w.clear_pending_facing(c.guid);
        return None;
    }
    if held && w.script_leg_active(c.guid) {
        return None;
    }
    if let Some(target) = w.follow_target_at(c.guid) {
        follow_authored(w, tick, c, target);
        return None;
    }
    if c.patrols && held {
        return None;
    }
    profile::end(eligibility);
    let formation = profile::span("idle.formation");
    // No callback runs between looking up a formation and choosing the spawn's home.
    let spawn = w.idle_spawn(c.guid);
    if let Some(slot) = w.formation(&spawn) {
        if !held && !w.patrol_paused(c.guid) {
            follow_formation(w, tick, c, slot);
        }
        return None;
    }
    profile::end(formation);
    let _timer = profile::span("idle.home");
    if c.patrols || w.idle_stationary(c.guid) {
        return None;
    }
    w.home_of(spawn)
}

/// How long a formation member without a route waits before it searches the same leader leg again.
const FORMATION_RETRY_MS: u64 = 3_000;

/// PatrolMovementGenerator::StartMove rotates the slot by the final segment
/// of the leader's spline and caps a late follower at 130% of its run speed.
fn follow_formation<W: IdleSink + MotionSink>(
    w: &mut W,
    tick: &TickContext,
    c: &IdleCreature,
    slot: Formation,
) {
    let Some(leader) = slot.leader else { return };
    if w.leg_parked(c.guid) {
        return;
    }
    let end = leader.started_micros + u64::from(leader.dur_ms) * 1000;
    if end <= tick.now_micros || !moves_itself(w, leader.guid) || leader.back_off_from != 0 {
        return;
    }
    // DEFAULT_VISIBILITY_DISTANCE measures center to center, including height.
    let (at, _) = leader.rendered_at(tick.now_micros);
    if dist_sq(c.at, at) >= 100.0 * 100.0 {
        w.teleport_facing(c.guid, at, leader.drawn_heading(tick.now_micros));
        return;
    }
    let flying = w.can_fly(c.guid);
    let heading = match leader.travel_heading(end) {
        Some(heading) => heading,
        None if flying && leader.start.z != leader.dest.z => 0.0,
        None => return,
    };
    let dest = formation_slot(leader.dest, heading, slot.distance, slot.angle);
    let (dest, distance) = if flying {
        (dest, dist_sq(c.at, dest).sqrt())
    } else {
        let dest = w.ground_slot(&leader, dest);
        (dest, (dest.x - c.at.x).hypot(dest.y - c.at.y))
    };
    if distance < 0.2 {
        return;
    }
    let remaining = (end - tick.now_micros) as f32 / 1_000_000.0;
    let speed = (distance / remaining).min(1.3 * w.speed_of(c.guid, Gait::Run));
    let gait = w.idle_gait(c.guid, if leader.run { Gait::Run } else { Gait::Walk });
    if flying {
        w.commit_flight(c.guid, flight_leg(c.at, dest, speed, gait), Some(heading));
        return;
    }
    let target = (dest.x, dest.y);
    let step = w.navigate(c.guid, target, distance, 0.0);
    let Some((x, y, dur_ms)) = leg_toward((c.at.x, c.at.y), step, speed) else {
        // The next leg moves the slot, so wait no longer than this leg was planned to last.
        let leg_left_ms = (end - tick.now_micros) / 1000;
        w.hold_idle(c.guid, leg_left_ms.min(FORMATION_RETRY_MS) as u32);
        return;
    };
    w.commit_oriented_leg(
        c.guid,
        Leg {
            to: (x, y),
            z_fallback: dest.z,
            dur_ms,
            gait,
            hold_until_landed: true,
        },
        Some(heading),
    );
}

pub(crate) enum FollowTarget {
    Transfer(u64),
    Summoner(Point),
    MoundPlayer(Point),
    Escort(Point),
}

fn follow_authored<W: IdleSink>(
    w: &mut W,
    tick: &TickContext,
    c: &IdleCreature,
    target: FollowTarget,
) {
    if leg_in_flight(tick.now_ms, c.leg_ends_ms) {
        return;
    }
    let (target, gap, gait) = match target {
        FollowTarget::Transfer(target) => {
            w.transfer_follower(c.guid, target);
            return;
        }
        FollowTarget::Summoner(at) => (at, 3.0, w.idle_gait(c.guid, Gait::Walk)),
        FollowTarget::MoundPlayer(at) => (at, 0.0, Gait::Run),
        // FollowMovementGenerator walks only the final short adjustment to the offset.
        FollowTarget::Escort(at) => {
            let gait = if dist_sq(c.at, at) < 4.0 {
                Gait::Walk
            } else {
                Gait::Run
            };
            (at, 0.0, gait)
        }
    };
    let distance_sq = dist_sq(c.at, target);
    if distance_sq <= gap * gap {
        return;
    }
    let distance = distance_sq.sqrt();
    let speed = w.speed_of(c.guid, gait);
    let max_step = (distance - gap).min(speed * tick.tick_secs);
    let step = w.navigate(c.guid, (target.x, target.y), max_step, 0.0);
    let Some((x, y, dur_ms)) = leg_toward((c.at.x, c.at.y), step, speed) else {
        return;
    };
    w.commit_leg(
        c.guid,
        Leg {
            to: (x, y),
            z_fallback: target.z,
            dur_ms,
            gait,
            hold_until_landed: false,
        },
    );
}

// As vmangos `HomeMovementGenerator`: arrive when unable to move, teleport home with no path.
fn return_home<W: IdleSink + MotionSink>(w: &mut W, tick: &TickContext, c: &IdleCreature) {
    let home = w
        .formation_reset(c.guid)
        .map(Home::fixed)
        .or_else(|| w.return_home_of(c.guid));
    let Some(home) = home else {
        w.reached_home(c.guid);
        return;
    };
    if c.at == home.at || w.movement_suppressed(c.guid, false) {
        w.reached_home(c.guid);
    } else if w.leg_parked(c.guid) {
        // A stop written earlier this firing is the creature's one movement row.
    } else if w.flies_home(c.guid) {
        if !leg_in_flight(tick.now_ms, c.leg_ends_ms) {
            let distance = dist_sq(c.at, home.at).sqrt();
            let duration = (1000.0 * distance / w.speed_of(c.guid, Gait::Run)).ceil() as u32;
            w.commit_path(
                c.guid,
                &[(home.at.x, home.at.y, home.at.z)],
                duration,
                Gait::Run,
                true,
            );
        }
    } else if !walk_home(w, tick, c, home) {
        w.teleport_facing(c.guid, home.at, w.home_facing(c.guid));
    }
}

fn walk_home<W: IdleSink>(w: &mut W, tick: &TickContext, c: &IdleCreature, home: Home) -> bool {
    let run = w.speed_of(c.guid, Gait::Run);
    let step = w.navigate(c.guid, (home.at.x, home.at.y), run * tick.tick_secs, 0.0);
    let Some((x, y, dur_ms)) = leg_toward((c.at.x, c.at.y), step, run) else {
        return false;
    };
    let leg = Leg {
        to: (x, y),
        z_fallback: home.at.z,
        dur_ms,
        gait: Gait::Run,
        hold_until_landed: false,
    };
    let facing = if leg.to == (home.at.x, home.at.y) {
        w.home_facing(c.guid)
    } else {
        None
    };
    w.commit_oriented_leg(c.guid, leg, facing);
    true
}

// RandomMovementGenerator samples twice per yard of radius. Split large circles
// at a vertex so the next packet can resume there without a stored cursor.
fn flight_arc(at: Point, home: Home) -> Vec<(f32, f32, f32)> {
    use lyracore_shared::movement_path::{self, MAX_DISTANCE, MAX_POINTS};

    let radius = home.wander_yd;
    let count = (radius * 2.0).ceil().max(3.0);
    let turn = std::f32::consts::TAU / count;
    let (dx, dy) = (at.x - home.at.x, at.y - home.at.y);
    let start = if (dx.hypot(dy) - radius).abs() < 0.01 {
        (dy.atan2(dx) / turn).round() + 1.0
    } else {
        0.0
    };
    let mut points = Vec::new();
    let mut from = (at.x, at.y, at.z);
    let mut remaining = MAX_DISTANCE;
    for i in 0..MAX_POINTS.min(count as usize) {
        let (sin, cos) = ((start + i as f32) * turn).sin_cos();
        let to = (
            home.at.x + radius * cos,
            home.at.y + radius * sin,
            home.at.z,
        );
        let length = movement_path::distance(from, to);
        if !points.is_empty() && length > remaining {
            break;
        }
        points.push(to);
        remaining -= length;
        from = to;
    }
    movement_path::wire_points(&points).unwrap_or_default()
}

// MOVE_EXCLUDE_STEEP_SLOPES. Reject an unsafe route rather than shortcutting
// across a blocked segment. A packed leg must also clear the client's last vertex.
fn wander_duration(from: Point, points: &[(f32, f32, f32)], speed: f32) -> Option<u32> {
    let (&end, interior) = points.split_last()?;
    let mut previous = (from.x, from.y, from.z);
    for &(x, y, z) in points {
        if (z - previous.2).abs() > (x - previous.0).hypot(y - previous.1) {
            return None;
        }
        previous = (x, y, z);
    }
    if speed <= 0.0
        || interior
            .iter()
            .any(|&p| lyracore_shared::movement_path::distance(end, p).powi(2) < 0.5)
    {
        return None;
    }
    let ms = chase_math::duration(from, points, speed);
    (ms > 1).then_some(ms)
}

#[test]
fn ground_wander_times_the_unpacked_route_and_rejects_unusable_paths() {
    let start = Point {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    let route = [(2.969, -0.035, 1.034), (3.0, 4.0, 0.0)];
    assert_eq!(wander_duration(start, &route, 2.5), Some(2924));
    assert_eq!(wander_duration(start, &[], 2.5), None);
    assert_eq!(wander_duration(start, &[(0., 0., 0.)], 2.5), None);
    assert_eq!(wander_duration(start, &[(1., 0., 2.)], 2.5), None);
    assert_eq!(
        wander_duration(start, &[(2.9, 4., 0.), route[1]], 2.5),
        None
    );
}

fn loiter<W: IdleSink>(w: &mut W, tick: &TickContext, c: &IdleCreature, home: Home) {
    if !home.wanders || leg_in_flight(tick.now_ms, c.leg_ends_ms) {
        return;
    }
    if home.wander_yd > 0.0 && w.can_fly(c.guid) {
        let points = flight_arc(c.at, home);
        let length = lyracore_shared::movement_path::length((c.at.x, c.at.y, c.at.z), &points);
        if length > 0.0 {
            let dur_ms = (length / w.speed_of(c.guid, Gait::Run) * 1000.0).ceil() as u32;
            w.commit_path(c.guid, &points, dur_ms, Gait::Run, true);
        }
        return;
    }
    let gait = w.idle_gait(c.guid, Gait::Walk);
    let speed = w.speed_of(c.guid, gait);
    let dur_ms = if let Some(points) = w.ground_wander_path(c, home) {
        let Some(duration) = wander_duration(c.at, &points, speed) else {
            return;
        };
        w.commit_path(c.guid, &points, duration, gait, true);
        duration
    } else {
        let to = wander_point(home.at.x, home.at.y, w.roll(), w.roll(), home.wander_yd);
        let (x, y) = w.navigate(c.guid, to, speed * WANDER_HOP_SECS, 0.0);
        if (x - c.at.x).hypot(y - c.at.y) < 0.01 {
            return;
        }
        let dur_ms = chase_math::duration(c.at, &[(x, y, c.at.z)], speed);
        let leg = Leg {
            to: (x, y),
            z_fallback: home.at.z,
            dur_ms,
            gait,
            hold_until_landed: true,
        };
        if w.try_wander_step(c, leg, home.wander_yd) {
            return;
        }
        w.commit_leg(c.guid, leg);
        dur_ms
    };
    let step = wander_hold(w, c, dur_ms, home.wander_yd);
    w.patrol_step(c.guid, step);
}

fn wander_hold(w: &impl IdleSink, c: &IdleCreature, dur_ms: u32, radius: f32) -> PatrolStep {
    let mut progress = w.patrol_progress(c.guid);
    let pause = wander_pause_ms(w, &mut progress, radius);
    PatrolStep {
        cursor: c.wp_target,
        hold_ms: dur_ms.saturating_add(pause),
        progress,
        facing: None,
        script_id: 0,
    }
}

fn regenerate<W: RegenSink>(w: &mut W, flagged: &[u64]) -> usize {
    // The regeneration index groups every pending unit under the same key.
    // restore publishes each unit's update in this order.
    let mut units = w.recovering(flagged);
    units.sort_unstable_by_key(|unit| unit.guid);
    let visited = units.len();
    for u in &units {
        let health = match (u.health < u.max_health, u.in_combat) {
            (false, _) => None,
            (true, true) => w.combat_healed_to(u),
            (true, false) => Some(w.healed_to(u)),
        }
        .filter(|next| *next != u.health);
        let power = (u.max_power > 0)
            .then(|| w.powered_to(u))
            .filter(|next| *next != u.power);
        if health.is_some() || power.is_some() {
            w.restore(u.guid, health, power);
        }
    }
    visited
}

fn combat_exit<W: EngageSink>(w: &mut W, tick: &TickContext, flagged: &[u64]) -> usize {
    let now_ms = tick.now_micros / 1000;
    let mut expired: Vec<u64> = w
        .flagged_in_combat(flagged)
        .into_iter()
        .filter(|c| now_ms >= c.combat_until_ms)
        .map(|c| c.guid)
        .collect();
    expired.sort_unstable();
    for guid in expired {
        w.leave_combat(guid);
    }
    flagged.len()
}

fn rout<W: RoutSink + MotionSink + IdleSink + EngageSink>(w: &mut W, tick: &TickContext) -> usize {
    let mut routers = w.routers(&tick.scope);
    routers.sort_unstable_by_key(|c| c.guid);
    let visited = routers.len();
    for c in routers {
        if !c.routing || w.movement_suppressed(c.guid, false) {
            continue;
        }
        let Some(victim_at) = c.victim_at else {
            continue;
        };
        // Refresh both combat deadlines mid-leg so a long rout cannot end the engagement.
        if let Some(victim) = c.victim {
            w.enter_combat(c.guid);
            w.enter_combat(victim);
        }
        if c.committed {
            continue;
        }
        let run = w.speed_of(c.guid, Gait::Run);
        let away = flee_step(c.at.x, c.at.y, victim_at.x, victim_at.y, FLEE_LEG_YD);
        let step = w.navigate(c.guid, away, FLEE_LEG_YD, 0.0);
        let Some((x, y, dur_ms)) = leg_toward((c.at.x, c.at.y), step, run) else {
            continue;
        };
        // End the last spline at the deadline without accelerating the creature.
        let remaining = c.rout_ends_ms.wrapping_sub(tick.now_ms);
        let to = if dur_ms > remaining {
            let fraction = remaining as f32 / dur_ms as f32;
            (
                c.at.x + (x - c.at.x) * fraction,
                c.at.y + (y - c.at.y) * fraction,
            )
        } else {
            (x, y)
        };
        let leg = Leg {
            to,
            z_fallback: c.at.z,
            dur_ms: dur_ms.min(remaining),
            gait: Gait::Run,
            hold_until_landed: false,
        };
        w.commit_leg(c.guid, leg);
        if dur_ms < remaining {
            let resume = tick.now_micros / 1000 + u64::from(dur_ms) + w.flee_pause_ms();
            w.resume_rout_at(&c, resume);
        }
    }
    visited
}

fn deck_walk(
    deck: crate::transport::timetable::Pose,
    origin: Point,
    x: u32,
    y: u32,
) -> (f32, f32, f32) {
    let offset = |draw: u32| 4.0 * (draw as f32 / u32::MAX as f32) - 2.0;
    let [x, y, z, _] = deck.carry([origin.x + offset(x), origin.y + offset(y), origin.z, 0.0]);
    (x, y, z)
}

#[test]
fn confusion_draws_each_deck_axis_from_the_original_passenger_offset() {
    let deck = crate::transport::timetable::Pose {
        map_id: 1,
        position: [100.0, 20.0, 5.0],
        orientation: std::f32::consts::FRAC_PI_2,
    };
    let origin = Point {
        x: 4.0,
        y: 1.0,
        z: 2.0,
    };
    let (x, y, z) = deck_walk(deck, origin, u32::MAX, 0);
    assert!((x - 101.0).abs() < 0.001 && (y - 26.0).abs() < 0.001);
    assert_eq!(z, 7.0);
}

fn fear<W: FearSink + IdleSink>(w: &mut W, tick: &TickContext) -> usize {
    let mut panicked = w.panicked(&tick.scope);
    // Collapse multiple fear auras to one movement leg per creature per firing.
    panicked.sort_by_key(|c| (c.guid, c.applied_micros));
    panicked.dedup_by_key(|c| c.guid);
    let visited = panicked.len();
    for c in panicked {
        // Aura age decides which caster wins. Only time free to flee counts
        // toward the initial flight, and a leg begun under Judgement is voluntary.
        let started = c.fear_started_micros.max(c.applied_micros);
        if c.frozen || c.leg_started_micros.is_some_and(|start| start >= started) {
            continue;
        }
        let (points, gait) = match (c.confusion_origin, c.deck) {
            (Some(origin), Some(deck)) => (
                vec![deck_walk(deck, origin, w.roll(), w.roll())],
                Gait::Walk,
            ),
            (Some(origin), None) => (
                w.escape_path(
                    &c,
                    wander_point(origin.x, origin.y, w.roll(), w.roll(), 4.0),
                ),
                Gait::Walk,
            ),
            (None, _) => (
                w.escape_path(
                    &c,
                    feared_flee_step(
                        (c.at.x, c.at.y),
                        c.source_at.map(|s| (s.x, s.y)),
                        tick.now_micros.saturating_sub(started),
                        w.roll(),
                        w.roll(),
                    ),
                ),
                Gait::Run,
            ),
        };
        let length = lyracore_shared::movement_path::length((c.at.x, c.at.y, c.at.z), &points);
        let limit = if gait == Gait::Walk { 4.0 } else { 45.0 };
        if !length.is_finite() || length <= 0.0 || length > limit {
            if c.leg_started_micros.is_some() {
                // Park at the drawn position so a blocked escape still interrupts the old leg.
                w.teleport(c.guid, c.at);
            }
            if gait == Gait::Run {
                let delay_ms = 1000 + w.roll() % 501;
                w.retry_escape_at(c.aura_id, tick.now_micros + u64::from(delay_ms) * 1000);
            }
            continue;
        }
        let dur_ms = (length / w.speed_of(c.guid, gait) * 1000.0) as u32;
        w.commit_path(c.guid, &points, dur_ms, gait, false);
        if gait == Gait::Run {
            let resume = tick.now_micros + (u64::from(dur_ms) + w.flee_pause_ms()) * 1000;
            w.retry_escape_at(c.aura_id, resume);
        }
    }
    visited
}

#[cfg(test)]
mod drawn_heading_tests {
    use super::*;

    fn path_leg(waypoints: Vec<(f32, f32, f32)>) -> LegInFlight {
        LegInFlight {
            guid: 1,
            start: Point {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            dest: Point {
                x: 10.0,
                y: 10.0,
                z: 0.0,
            },
            started_micros: 0,
            dur_ms: 1_000,
            run: false,
            map_id: 0,
            instance_id: 0,
            mover_gone: false,
            back_off_from: 0,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
            inform_point: None,
            final_facing: None,
            packet_end: None,
            ground_navigation: None,
            waypoints,
        }
    }

    #[test]
    fn a_leg_with_a_corner_outside_the_home_radius_does_not_stay_at_home() {
        let mut home = Home::fixed(Point {
            x: 100.0,
            y: 0.0,
            z: 0.0,
        });
        assert!(home.keeps_all([(110.0, 0.0), (100.0, -14.0)]));
        assert!(!home.keeps_all([(110.0, 0.0), (100.0, 16.0), (100.0, -14.0)]));
        home.wander_yd = 30.0;
        assert!(home.keeps_all([(110.0, 0.0), (100.0, 16.0), (100.0, -14.0)]));
    }

    #[test]
    fn walk_pose_uses_segment_deadlines_and_the_unrounded_tangent() {
        let z = 480.62598;
        let mut leg = path_leg(vec![(-4825.371, 1485.2987, z), (-4825.7563, 1487.3391, z)]);
        leg.start = Point {
            x: -4825.0,
            y: 1483.3334,
            z,
        };
        leg.dur_ms = 1631;
        leg.dest = Point {
            x: -4825.7563,
            y: 1487.3391,
            z,
        };
        let (at, landed) = leg.rendered_at(301_000);
        assert!(!landed);
        assert_eq!((at.x, at.y, at.z), (-4825.1396, 1484.0719, z));
        assert!((leg.drawn_heading(301_000).unwrap() - 1.757419).abs() < 0.000001);
    }

    #[test]
    fn walk_deadlines_follow_the_rate_at_launch() {
        let z = 480.62598;
        let mut leg = path_leg(vec![(-4815.5273, 1481.4042, z), (-4815.9614, 1479.8164, z)]);
        leg.start = Point {
            x: -4815.,
            y: 1483.3334,
            z,
        };
        leg.walk_speed = 4.;
        leg.dur_ms = 911;
        let (at, _) = leg.rendered_at(302_000);
        assert_eq!((at.x, at.y), (-4815.3184, 1482.1681));
        leg.start = Point {
            x: -4827.438,
            y: 1486.2249,
            z,
        };
        leg.waypoints = vec![(-4828.8945, 1484.8542, z), (-4830.4307, 1483.4088, z)];
        leg.walk_speed = 2.5 * 0.666668;
        leg.dur_ms = 2466;
        let (at, _) = leg.rendered_at(1_003_000);
        assert_eq!((at.x, at.y), (-4828.6543, 1485.0802));
    }

    #[test]
    fn a_landed_path_faces_along_its_last_segment() {
        // East to (10, 0), then north to (10, 10): the client ends facing north.
        let leg = path_leg(vec![(10.0, 0.0, 0.0), (10.0, 10.0, 0.0)]);
        let heading = leg
            .drawn_heading(2_000_000)
            .expect("a landed path has a heading");
        assert!(
            (heading - std::f32::consts::FRAC_PI_2).abs() < 1e-5,
            "{heading}"
        );
    }

    #[test]
    fn a_path_in_flight_faces_its_next_point() {
        let leg = path_leg(vec![(10.0, 0.0, 0.0), (10.0, 10.0, 0.0)]);
        let heading = leg
            .drawn_heading(250_000)
            .expect("a path in flight has a heading");
        assert!(heading.abs() < 1e-5, "east toward (10, 0): {heading}");
    }
}

#[cfg(test)]
mod facing_tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI, TAU};

    #[test]
    fn zero_drift_is_zero() {
        assert_eq!(angle_diff(1.0, 1.0), 0.0);
    }

    #[test]
    fn a_quarter_turn_reads_as_a_quarter_turn_either_direction() {
        assert!((angle_diff(0.0, FRAC_PI_2) - FRAC_PI_2).abs() < 1e-6);
        assert!((angle_diff(0.0, -FRAC_PI_2) - (-FRAC_PI_2)).abs() < 1e-6);
    }

    #[test]
    fn the_pi_seam_takes_the_short_way_round() {
        let from = PI - 0.1;
        let to = -PI + 0.1;
        let d = angle_diff(from, to);
        assert!(
            d.abs() < 0.3,
            "expected a short turn across the seam, got {d}"
        );
    }

    #[test]
    fn a_full_turn_collapses_to_no_turn() {
        assert!(angle_diff(0.5, 0.5 + TAU).abs() < 1e-4);
    }

    fn standing(orientation: f32, leg: Option<LegInFlight>) -> Pursuit {
        Pursuit {
            different_transports: false,
            chase_failed: false,
            chase_sample: None,
            victim_spline_until_ms: 0,
            predicted: None,
            walking: false,
            guid: 1,
            victim: 2,
            at: Point {
                x: 0.0,
                y: 0.0,
                z: 10.0,
            },
            orientation,
            victim_at: Point {
                x: 10.0,
                y: 0.0,
                z: 10.0,
            },
            victim_orientation: 0.0,
            victim_movement_flags: 0,
            victim_is_character: true,
            no_backing: false,
            combat_reach: 1.5,
            victim_combat_reach: 1.5,
            motion: super::ChaseMotion {
                routing: false,
                leg: leg.as_ref().map(Into::into),
                sessile: false,
                stay: false,
            },
            chase_distance: 0.0,
        }
    }

    #[test]
    fn only_a_failed_chase_out_of_reach_or_sight_counts_toward_evade() {
        let mut c = standing(0.0, None);
        use super::ChaseResult;
        c.chase_sample = Some(crate::combat::engage::ChaseSample {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            moving: false,
            spline_until_ms: 0,
            recheck_ms: 100,
        });
        assert!(!ChaseResult::Deferred.unreachable(&c));
        c.chase_failed = true;
        assert!(ChaseResult::Deferred.unreachable(&c));
        c.chase_sample = None;
        assert!(!ChaseResult::Deferred.unreachable(&c));
        assert!(super::counts_toward_evade(&c, || false, || true));
        assert!(!super::counts_toward_evade(&c, || true, || false));
        c.chase_distance = 25.0;
        assert!(!super::counts_toward_evade(&c, || false, || false));
        c.chase_distance = 0.0;
        c.victim_at.x = 2.0;
        assert!(!super::counts_toward_evade(&c, || false, || true));
        assert!(super::counts_toward_evade(&c, || false, || false));
        c.victim_is_character = false;
        assert!(super::counts_toward_evade(&c, || panic!(), || false));
    }

    #[test]
    fn a_standing_creature_turns_only_past_the_epsilon_or_to_stop_a_leg() {
        assert_eq!(stand_and_face_bearing(&standing(0.004, None)), None);
        assert_eq!(stand_and_face_bearing(&standing(-0.004, None)), None);
        assert_eq!(stand_and_face_bearing(&standing(0.31, None)), Some(0.0));
        assert_eq!(stand_and_face_bearing(&standing(-0.31, None)), Some(0.0));
        let leg = super::chase_leg_tests::leg_to(10.0);
        assert_eq!(stand_and_face_bearing(&standing(0.0, Some(leg))), Some(0.0));
    }
}

#[cfg(test)]
mod chase_leg_tests {
    use super::*;

    pub(super) fn leg_to(dest_x: f32) -> LegInFlight {
        LegInFlight {
            guid: 1,
            start: Point {
                x: 0.0,
                y: 0.0,
                z: 10.0,
            },
            dest: Point {
                x: dest_x,
                y: 0.0,
                z: 10.0,
            },
            started_micros: 0,
            dur_ms: 4_000,
            run: true,
            map_id: 0,
            instance_id: 0,
            back_off_from: 0,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
            inform_point: None,
            final_facing: None,
            mover_gone: false,
            packet_end: None,
            ground_navigation: None,
            waypoints: Vec::new(),
        }
    }
}
