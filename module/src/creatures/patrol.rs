//! A spawn patrol's state between its waypoints, as vmangos `WaypointMovementGenerator<Creature>`.

use crate::encounter::blackrock_depths::thunderbrew;
use crate::outside_writes::Remembered;
use spacetimedb::{table, ReducerContext, Table, Timestamp};
use std::cell::RefCell;
use std::collections::BTreeMap;

use super::cycle::{Home, PatrolProgress, PatrolStep, Point, Waypoint};
use super::tick::game_creature_spline;
use crate::{game_creature_spawn, game_creature_waypoint, game_world_entity, CreatureWaypoint};

// vmangos `WaypointMovementGenerator::StartMove` faces a point only when its patrol stays there.
const KEEPS_FACING: f32 = 100.0;

pub(crate) fn waypoint(row: &CreatureWaypoint) -> Waypoint {
    Waypoint {
        id: row.id,
        source_point: row.source_point,
        at: Point {
            x: row.x,
            y: row.y,
            z: row.z,
        },
        wait_ms: row.wait_ms,
        facing: (row.wait_ms != 0 && row.orientation != KEEPS_FACING).then_some(row.orientation),
        wander_yd: row.wander_yd,
        script_id: row.script_id,
    }
}

/// Routes available to script command 60, independent of the creature's spawn movement.
#[table(
    accessor = game_creature_script_waypoint,
    index(accessor = by_path, btree(columns = [origin, owner]))
)]
pub struct CreatureScriptWaypoint {
    #[primary_key]
    pub id: u64,
    pub origin: u8,
    pub owner: u32,
    pub point: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub wait_ms: u32,
    pub orientation: f32,
    pub wander_yd: f32,
    pub script_id: u32,
    #[default(0u32)]
    pub special_path: u32,
}

crate::outside_table_catalog!(game_creature_script_waypoint);

pub(crate) fn script_route(ctx: &ReducerContext, origin: u8, owner: u32) -> Vec<Waypoint> {
    ctx.db
        .game_creature_script_waypoint()
        .by_path()
        .filter((origin, owner))
        .map(|row| Waypoint {
            source_point: row.point,
            id: row.id,
            at: Point {
                x: row.x,
                y: row.y,
                z: row.z,
            },
            wait_ms: row.wait_ms,
            facing: (row.wait_ms != 0 && row.orientation != KEEPS_FACING)
                .then_some(row.orientation),
            wander_yd: row.wander_yd,
            script_id: row.script_id,
        })
        .collect()
}

/// Authored spawn identities survive population changes and instance copies.
#[table(
    accessor = game_creature_formation,
    index(accessor = by_leader, btree(columns = [leader_guid]))
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreatureFormation {
    #[primary_key]
    pub source_guid: u64,
    pub leader_guid: u64,
    pub distance: f32,
    pub angle: f32,
    /// Older imports retained only groups with formation movement.
    #[default(1)]
    pub options: u32,
    /// CreatureGroup::Respawn checks the member's own movement flag.
    #[default(false)]
    pub respawn_in_formation: bool,
}

crate::outside_table_catalog!(game_creature_formation);

#[derive(Default)]
struct Imported {
    routes: BTreeMap<u64, bool>,
    formations: BTreeMap<u64, Option<CreatureFormation>>,
}

thread_local! {
    static IMPORTED: RefCell<Remembered<Imported>> = RefCell::default();
}

pub(crate) fn start_over() {
    IMPORTED.take();
}

// Call before changing a route or an imported formation, including on instance copies.
pub(crate) fn forget_imported(call: Timestamp) {
    IMPORTED.with_borrow_mut(|held| held.forget(call));
}

fn imported<T: Copy + PartialEq + std::fmt::Debug>(
    call: Timestamp,
    guid: u64,
    select: impl FnOnce(&mut Imported) -> &mut BTreeMap<u64, T>,
    load: impl Fn() -> T,
) -> T {
    if !crate::aoi::held::host_reports() {
        return load();
    }
    let answer = IMPORTED.with_borrow_mut(|held| {
        let rows = select(held.read(call, Imported::default));
        // Bound negative answers for temporary summons.
        if rows.len() >= 65_536 {
            rows.clear();
        }
        *rows.entry(guid).or_insert_with(&load)
    });
    crate::pass::audit("imported patrol", || answer, load);
    answer
}

pub(super) fn has_route(ctx: &ReducerContext, guid: u64) -> bool {
    imported(
        ctx.timestamp,
        guid,
        |held| &mut held.routes,
        || {
            ctx.db
                .game_creature_waypoint()
                .by_creature()
                .filter(guid)
                .next()
                .is_some()
        },
    )
}

pub(super) fn imported_slot(ctx: &ReducerContext, source: u64) -> Option<CreatureFormation> {
    imported(
        ctx.timestamp,
        source,
        |held| &mut held.formations,
        || ctx.db.game_creature_formation().source_guid().find(source),
    )
}

#[test]
fn a_route_added_to_an_idle_spawn_is_visible_even_if_the_edit_rolls_back() {
    let call = Timestamp::from_micros_since_unix_epoch;
    let route = |n, present| imported(call(n), 7, |held| &mut held.routes, || present);
    crate::outside_writes::lyracore_forget();
    assert!(!route(1, false));
    forget_imported(call(2));
    assert!(route(2, true));
    assert!(!route(3, false));
    crate::outside_writes::lyracore_forget();
    assert!(route(4, true));
}

pub(crate) use super::u2_b::{clear as clear_groups, members, slot};

pub(crate) const FORMATION_MOVE: u32 = 1;
pub(crate) const AGGRO_TOGETHER: u32 = 2;
pub(crate) const EVADE_TOGETHER: u32 = 4;

pub(crate) const RESPAWN_TOGETHER: u32 = 0x08;
const RESPAWN_ON_LEADER_EVADE: u32 = 0x10;
const RESPAWN_ON_ANY_EVADE: u32 = 0x20;

impl CreatureFormation {
    pub(crate) fn respawn_on_evade(&self, leader_alive: impl FnOnce() -> bool) -> bool {
        self.options & RESPAWN_ON_ANY_EVADE != 0
            || (self.options & RESPAWN_ON_LEADER_EVADE != 0
                && (self.source_guid == self.leader_guid
                    || (self.options & EVADE_TOGETHER != 0 && leader_alive())))
    }

    pub(crate) fn moves_in_formation(&self) -> bool {
        self.options & FORMATION_MOVE != 0
    }

    // OnMemberAttackStart and OnLeaveCombat visit members in guid order, then the original leader.
    fn recipients(&self, option: u32, members: impl Iterator<Item = u64>) -> Vec<u64> {
        if self.options & option == 0 {
            return Vec::new();
        }
        self.ordered_peers(members)
    }

    pub(crate) fn ordered_peers(&self, members: impl Iterator<Item = u64>) -> Vec<u64> {
        let mut recipients: Vec<_> = members
            .filter(|&guid| guid != self.source_guid && guid != self.leader_guid)
            .collect();
        recipients.sort_unstable();
        if self.source_guid != self.leader_guid {
            recipients.push(self.leader_guid);
        }
        recipients
    }
}

#[test]
fn group_aggro_and_evade_are_independent_and_send_to_the_original_leader_last() {
    let mut slot = CreatureFormation {
        source_guid: 2,
        leader_guid: 1,
        distance: 0.0,
        angle: 0.0,
        options: 1,
        respawn_in_formation: false,
    };
    let peers =
        |slot: &CreatureFormation, option| slot.recipients(option, [4, 2, 1, 3].into_iter());
    assert!(slot.moves_in_formation());
    assert!(peers(&slot, EVADE_TOGETHER).is_empty());
    slot.options = 2;
    assert_eq!(peers(&slot, AGGRO_TOGETHER), [3, 4, 1]);
    assert!(peers(&slot, EVADE_TOGETHER).is_empty());
    slot.options = 4;
    assert!(peers(&slot, AGGRO_TOGETHER).is_empty());
    assert!(!slot.moves_in_formation());
    assert_eq!(peers(&slot, EVADE_TOGETHER), [3, 4, 1]);
    slot.source_guid = 1;
    slot.options = 7;
    assert_eq!(peers(&slot, AGGRO_TOGETHER), [2, 3, 4]);
    assert!(slot.moves_in_formation());
    assert_eq!(peers(&slot, EVADE_TOGETHER), [2, 3, 4]);
}

#[test]
fn a_shared_evade_counts_as_the_leaders_only_when_the_leader_can_evade() {
    let mut slot = CreatureFormation {
        source_guid: 2,
        leader_guid: 1,
        distance: 0.0,
        angle: 0.0,
        options: RESPAWN_TOGETHER,
        respawn_in_formation: false,
    };
    assert!(!slot.respawn_on_evade(|| true));
    slot.options = RESPAWN_ON_LEADER_EVADE;
    assert!(!slot.respawn_on_evade(|| true));
    slot.options |= EVADE_TOGETHER;
    assert!(!slot.respawn_on_evade(|| false));
    assert!(slot.respawn_on_evade(|| true));
    slot.options = RESPAWN_ON_ANY_EVADE;
    assert!(slot.respawn_on_evade(|| false));
    slot.source_guid = 1;
    slot.options = RESPAWN_ON_LEADER_EVADE;
    assert!(slot.respawn_on_evade(|| false));
}

fn summoned_squad(ctx: &ReducerContext, guid: u64) -> Option<(CreatureFormation, Vec<u64>)> {
    let unit = crate::pass::unit(ctx, guid)?;
    summoned_squad_of(ctx, &unit)
}

fn summoned_squad_of(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
) -> Option<(CreatureFormation, Vec<u64>)> {
    let (guid, entry) = (unit.guid, unit.entry);
    match entry {
        thunderbrew::HURLEY | thunderbrew::CRONY => thunderbrew::squad(ctx, guid, unit.instance_id),
        super::demetria::DEMETRIA | super::demetria::TROOPER => {
            super::demetria::squad(ctx, guid, entry)
        }
        11564 | 11625 | 11626 => super::gizelton::squad(ctx, guid, entry),
        7361 | 6215 => crate::encounter::dungeons::grubbis::squad(ctx, guid),
        1098..=1101 => super::stitches::selkin::squad(ctx, guid, entry),
        17635 | 17647 | 17995 | 17996 => crate::pvp::plaguelands::eastwall_squad(ctx, guid),
        _ => None,
    }
}

/// Area Auras use membership even when the group shares no movement or combat options.
pub(crate) fn group_leader(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    slot(ctx, guid)
        .or_else(|| summoned_squad(ctx, guid).map(|(member, _)| member))
        .map(|member| member.leader_guid)
}

/// `group_leader` for a unit whose row the caller holds.
pub(crate) fn group_leader_of(ctx: &ReducerContext, unit: &crate::WorldEntity) -> Option<u64> {
    slot(ctx, unit.guid)
        .or_else(|| summoned_squad_of(ctx, unit).map(|(member, _)| member))
        .map(|member| member.leader_guid)
}

/// Candidates only. A scripted leave or a different formation can override a slot.
pub(crate) fn group_candidates(
    ctx: &ReducerContext,
    leader: u64,
) -> impl Fn(&crate::WorldEntity) -> bool + '_ {
    use super::u2_b::game_patrol_member;
    let mut guids: std::collections::BTreeSet<u64> = ctx
        .db
        .game_patrol_member()
        .by_leader()
        .filter(leader)
        .map(|row| row.creature_guid)
        .collect();
    let spawns = ctx.db.game_creature_spawn();
    for row in ctx.db.game_creature_formation().by_leader().filter(leader) {
        guids.insert(row.source_guid);
        if row.source_guid != 0 {
            guids.extend(
                spawns
                    .by_source_guid()
                    .filter(row.source_guid)
                    .map(|spawn| spawn.guid),
            );
        }
    }
    move |unit| {
        guids.contains(&unit.guid)
            || unit.owner_guid != 0
            || summoned_squad_of(ctx, unit).is_some_and(|(slot, _)| slot.leader_guid == leader)
    }
}

pub(crate) fn group_peers(ctx: &ReducerContext, guid: u64, option: u32) -> Vec<u64> {
    let Some(unit) = crate::pass::unit(ctx, guid) else {
        return Vec::new();
    };
    if unit.entry == super::gizelton::CORK {
        if let Some((slot, members)) = super::gizelton::squad(ctx, guid, super::gizelton::CORK) {
            return slot.recipients(option, members.into_iter());
        }
    }
    let Some(slot) = slot(ctx, guid) else {
        return summoned_squad(ctx, guid)
            .map(|(slot, members)| {
                slot.recipients(option, members.into_iter().filter(|&id| id != 0))
            })
            .unwrap_or_default();
    };
    let members = members(ctx, unit.instance_id, slot.leader_guid)
        .into_iter()
        .map(|row| row.source_guid);
    slot.recipients(option, members)
}

/// An absent or stationary leader leaves the member waiting in its formation.
pub(crate) fn formation(
    ctx: &ReducerContext,
    member: &crate::WorldEntity,
) -> Option<(CreatureFormation, Option<u64>)> {
    let spawn = ctx.db.game_creature_spawn().guid().find_shared(member.guid);
    formation_at(ctx, member, spawn.as_deref())
}

pub(super) fn formation_at(
    ctx: &ReducerContext,
    member: &crate::WorldEntity,
    spawn: Option<&crate::CreatureSpawn>,
) -> Option<(CreatureFormation, Option<u64>)> {
    if let Some(slot) = super::u2_b::slot_at(ctx, member.guid, spawn) {
        if slot.source_guid == slot.leader_guid || !slot.moves_in_formation() {
            return None;
        }
        let leader = living_peer(ctx, member, slot.leader_guid);
        return Some((slot, leader));
    }
    if !has_scripted_formation(member.entry) {
        return None;
    }
    if member.entry == SCOURGE_CITY_GUARD {
        let slot = crate::game_events::scourge::cities::formation(ctx, member.guid)?;
        let leader = slot.leader_guid;
        return Some((slot, Some(leader)));
    }
    let (slot, _) = summoned_squad(ctx, member.guid)?;
    let leader = living_peer(ctx, member, slot.leader_guid);
    Some((slot, leader))
}

/// Whether a script can take the creature out of a group or put it into one without a write to a row
/// of the creature.
pub(super) fn has_scripted_group(entry: u32, spawn: Option<&crate::CreatureSpawn>) -> bool {
    has_scripted_formation(entry) || spawn.is_some_and(super::students::can_unlink)
}

const SCOURGE_CITY_GUARD: u32 = 16383;

/// Entries that a script can put in a formation. Any other member has a row or an import for it.
fn has_scripted_formation(entry: u32) -> bool {
    matches!(
        entry,
        1098 | 1099
            | 1101
            | 6215
            | thunderbrew::CRONY
            | 11564
            | 11626
            | SCOURGE_CITY_GUARD
            | 17647
            | 17996
            | super::demetria::TROOPER
    )
}

/// A living copy of this authored spawn in the member's world, excluding the member itself.
pub(crate) fn living_peer(
    ctx: &ReducerContext,
    member: &crate::WorldEntity,
    source: u64,
) -> Option<u64> {
    // A formation can name an authored spawn whose only live rows are
    // instance copies. Scripted summons may have no spawn row at all.
    let copies = ctx
        .db
        .game_creature_spawn()
        .by_source_guid()
        .filter(source)
        .shared()
        .filter(|spawn| spawn.instance_id == member.instance_id && spawn.map_id == member.map_id)
        .map(|spawn| spawn.guid);
    std::iter::once(source)
        .chain(copies)
        .filter(|&guid| guid != member.guid)
        .find(|&guid| {
            crate::pass::unit(ctx, guid).is_some_and(|peer| {
                !peer.is_player()
                    && !peer.dead
                    && peer.health > 0
                    && peer.instance_id == member.instance_id
                    && peer.map_id == member.map_id
            })
        })
}

/// The unit that an authored spawn of the open world is now. A population can bring it up as a copy
/// with another entry.
pub(super) fn unit_of(ctx: &ReducerContext, source: u64) -> Option<u64> {
    let copies = ctx.db.game_creature_spawn().by_source_guid().filter(source);
    std::iter::once(source)
        .chain(
            copies
                .filter(|spawn| spawn.instance_id == 0)
                .map(|spawn| spawn.guid),
        )
        .find(|&guid| crate::pass::unit(ctx, guid).is_some())
}

pub(crate) fn group_dead(ctx: &ReducerContext, member: &crate::WorldEntity, leader: u64) -> bool {
    !members(ctx, member.instance_id, leader)
        .into_iter()
        .any(|row| living_peer(ctx, member, row.source_guid).is_some())
}

/// What a patrolling creature remembers beyond its cursor. A creature that never arrived at a
/// waypoint has no row.
#[table(accessor = game_creature_patrol, name = "volatile_game_creature_patrol")]
pub struct CreaturePatrol {
    #[primary_key]
    pub creature_guid: u64,
    /// The last waypoint id in the active spawn or script route.
    pub reached_waypoint: u64,
    /// While it wanders at that waypoint: when the wander ends, on the clock `leg_ends_ms` counts.
    pub wander_ends_ms: Option<u32>,
    #[default(0)]
    pub wander_steps: u8,
}

crate::outside_table_catalog!(game_creature_patrol);

pub(crate) fn progress(ctx: &ReducerContext, creature_guid: u64) -> PatrolProgress {
    ctx.db
        .game_creature_patrol()
        .creature_guid()
        .find(creature_guid)
        .map(|row| PatrolProgress {
            reached: row.reached_waypoint,
            wander_ends_ms: row.wander_ends_ms,
            wander_steps: row.wander_steps,
        })
        .unwrap_or_default()
}

/// Writes `step` on the creature: its cursor, hold and facing, its progress, and the waypoint's
/// script, which vmangos starts with the creature as both source and target.
pub(crate) fn take_step(ctx: &ReducerContext, creature_guid: u64, step: PatrolStep) {
    if let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) {
        apply_step(ctx, creature, step);
    }
}

pub(super) fn apply_step(ctx: &ReducerContext, mut creature: crate::WorldEntity, step: PatrolStep) {
    let creature_guid = creature.guid;
    creature.wp_target = step.cursor;
    if step.hold_ms != 0 {
        creature.leg_ends_ms = super::ai::wait_ends_ms(crate::time::now_ms_u32(ctx), step.hold_ms);
    }
    if let Some(facing) = step.facing {
        super::leg::face(ctx, &mut creature, facing);
    }
    let entity_write = super::cycle::profile::span("idle.entity_write");
    creature.update(ctx);
    super::cycle::profile::end(entity_write);
    let row = CreaturePatrol {
        creature_guid,
        reached_waypoint: step.progress.reached,
        wander_ends_ms: step.progress.wander_ends_ms,
        wander_steps: step.progress.wander_steps,
    };
    ctx.db
        .game_creature_patrol()
        .creature_guid()
        .insert_or_update(row);
    if step.script_id != 0 {
        super::start_script(
            ctx,
            lyracore_shared::eventai::ScriptTable::CreatureMovement,
            step.script_id,
            creature_guid,
            creature_guid,
        );
    }
}

/// Where a patroller goes back to after combat: the waypoint it last arrived at, as vmangos
/// `WaypointMovementGenerator::GetResetPosition`. `None` sends it to its spawn point.
pub(crate) fn last_waypoint(ctx: &ReducerContext, creature_guid: u64) -> Option<(u32, Point)> {
    let reached = ctx
        .db
        .game_creature_patrol()
        .creature_guid()
        .find(creature_guid)?
        .reached_waypoint;
    if let Some(intent) = super::eventai::movement::intent(ctx, creature_guid)
        .filter(|intent| intent.script_origin != 0)
    {
        return ctx
            .db
            .game_creature_script_waypoint()
            .id()
            .find(reached)
            .filter(|row| row.origin == intent.script_origin && row.owner == intent.path_id)
            .map(|row| {
                (
                    row.point,
                    Point {
                        x: row.x,
                        y: row.y,
                        z: row.z,
                    },
                )
            });
    }
    ctx.db
        .game_creature_waypoint()
        .id()
        .find(reached)
        .filter(|waypoint| waypoint.creature_guid == creature_guid)
        .map(|waypoint| {
            (
                waypoint.source_point,
                Point {
                    x: waypoint.x,
                    y: waypoint.y,
                    z: waypoint.z,
                },
            )
        })
}

pub(crate) fn ground_slot(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    origin: Point,
    slot: Point,
) -> Point {
    let z = crate::terrain::snap_z(ctx, map, instance, slot.x, slot.y, slot.z);
    let Some([x, y, z]) = crate::nav::walk_hit(
        ctx,
        map,
        instance,
        [origin.x, origin.y, origin.z],
        [slot.x, slot.y, z],
    ) else {
        return Point { z, ..slot };
    };
    Point {
        x,
        y,
        z: crate::terrain::snap_z(ctx, map, instance, x, y, z),
    }
}

/// Whether the creature patrols and arrived at a waypoint before its fight.
pub(crate) fn left_its_path(ctx: &ReducerContext, creature_guid: u64) -> bool {
    last_waypoint(ctx, creature_guid).is_some()
}

/// A reached waypoint takes precedence over the creature's home after combat.
pub(crate) fn return_point(ctx: &ReducerContext, creature_guid: u64) -> Option<Home> {
    if let Some((_, at)) = last_waypoint(ctx, creature_guid) {
        return Some(Home {
            at,
            wanders: false,
            wander_yd: 0.0,
        });
    }
    let intent = super::eventai::movement::intent(ctx, creature_guid);
    base_home(ctx, creature_guid, intent.as_ref()).or_else(|| {
        // MotionMaster::MoveTargetedHome resumes a follower instead of sending it
        // back to the point where it was summoned.
        let creature = crate::pass::unit(ctx, creature_guid)?;
        if !creature.has_trait(lyracore_shared::constants::creature_traits::SESSILE)
            && (creature.owner_guid != 0
                || intent.is_some_and(|i| i.follow_movement_active && i.follow_movement_enabled))
        {
            return None;
        }
        summon_home(ctx, creature_guid)
    })
}

pub(super) fn summon_home(ctx: &ReducerContext, guid: u64) -> Option<Home> {
    use super::eventai::mobility::game_creature_ai_summon_origin;
    let home = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)?
        .home?;
    Some(Home {
        at: Point {
            x: home.x,
            y: home.y,
            z: home.z,
        },
        wanders: false,
        // Creature::Creature initializes a summon without spawn data to five yards.
        wander_yd: 5.0,
    })
}

pub(crate) fn base_home(
    ctx: &ReducerContext,
    creature_guid: u64,
    intent: Option<&super::eventai::movement::CreatureAiMovementIntent>,
) -> Option<Home> {
    let spawn = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find_shared(creature_guid);
    spawn_home(spawn.as_deref(), intent)
}

pub(super) fn spawn_home(
    spawn: Option<&crate::CreatureSpawn>,
    intent: Option<&super::eventai::movement::CreatureAiMovementIntent>,
) -> Option<Home> {
    let at = intent
        .and_then(|i| i.home)
        .map(|home| home.point())
        .or_else(|| {
            let spawn = spawn?;
            Some(Point {
                x: spawn.x,
                y: spawn.y,
                z: spawn.z,
            })
        })?;
    let radius = intent.and_then(|i| i.default_wander_yd);
    Some(Home {
        at,
        wanders: intent.and_then(|i| i.default_idle).map_or_else(
            || spawn.is_some_and(|s| s.movement_type == super::MOVEMENT_RANDOM),
            |idle| {
                matches!(
                    idle,
                    super::eventai::IdleMovementIntent::RandomAroundHomePosition(_)
                )
            },
        ),
        wander_yd: radius.map_or_else(|| spawn.map_or(5.0, |s| s.wander_distance), |r| r as f32),
    })
}

/// Select the reset point once. A wanderer starting outside its radius must finish the trip
/// to spawn even after it crosses the boundary.
pub(crate) fn can_stay(ctx: &ReducerContext, creature: &crate::WorldEntity, home: Home) -> bool {
    if creature.has_trait(lyracore_shared::constants::creature_traits::SESSILE) {
        return true;
    }
    let at = crate::world::position(ctx, creature);
    let radius = if home.wanders {
        super::presentation::model_extents(ctx, creature).bounding_radius
    } else {
        0.0
    };
    home.accepts(
        Point {
            x: at.x,
            y: at.y,
            z: at.z,
        },
        radius,
    )
}

/// Stop any chase still in flight at the chosen reset point and end the pre-combat hold.
pub(crate) fn resume(ctx: &ReducerContext, creature_guid: u64) {
    let Some(mut creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return;
    };
    if super::leg::place_where_rendered(ctx, &mut creature) {
        super::leg::halt(ctx, &creature);
    } else if creature.leg_ends_ms == 0 {
        return;
    }
    creature.leg_ends_ms = 0;
    creature.update(ctx);
}

/// Ends each walk to a waypoint. Call this before an import replaces them.
pub(crate) fn end_walks(ctx: &ReducerContext) {
    let now_micros = crate::time::now_micros(ctx);
    let splines = ctx.db.game_creature_spline();
    let walkers: Vec<u64> = splines
        .iter()
        .filter(|leg| !leg.scripted_point && leg.inform_point.is_none())
        .filter(|leg| {
            crate::pass::unit(ctx, leg.guid).is_some_and(|unit| {
                unit.wp_target != 0
                    && !unit.in_combat()
                    && crate::world::leg_in_flight(&unit, Some(leg), now_micros)
            })
        })
        .map(|leg| leg.guid)
        .collect();
    for guid in walkers {
        resume(ctx, guid);
    }
}

/// Drops the patrol state of a creature whose life ends, as a vmangos respawn reloads its path.
pub(crate) fn forget(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_patrol()
        .creature_guid()
        .delete(creature_guid);
}
