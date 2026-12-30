use std::collections::HashSet;
use std::rc::Rc;

use lyracore_shared::spatial;
use spacetimedb::{log, reducer, table, ReducerContext, ScheduleAt, Table};

use crate::{
    game_creature_ai_state, game_melee_attack, game_sessionless_action_consent, game_world_entity,
    WorldEntity,
};

use super::herd::{self, Awake, CellBox};
use super::*;
use crate::aoi::game_aoi_viewer;
use crate::encounter::dungeons::blackrock_spire;
use crate::game_creature_template;

pub(crate) mod cadence;
pub(crate) mod critter;
mod lifecycle;

pub(crate) use lifecycle::{
    cancel_corpse, game_creature_corpse_timer, load_creature, pass_decay, pass_respawn,
    respawn_corpse, respawn_on_evade, restore_actor,
};

pub(crate) use lifecycle::{
    arm_corpse, corpse_looted, corpse_remaining_ms, despawn_creature_entity, hide_spawn_for_events,
    place_all, remove_corpse, show_spawn_for_events, source_of,
};

#[table(
    accessor = game_creature_spline,
    name = "volatile_game_creature_spline",
    public,
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_grid, btree(columns = [map_id, instance_id, grid_x, grid_y])),
    // AOI subscriptions require three equality columns in SpacetimeDB 2.14.0.
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell]))
)]
#[derive(Clone)]
pub struct CreatureSpline {
    #[primary_key]
    pub guid: u64,
    pub start_micros: u64,
    pub dur_ms: u32,
    pub sx: f32,
    pub sy: f32,
    pub sz: f32,
    pub dx: f32,
    pub dy: f32,
    pub dz: f32,
    #[default(0u32)]
    pub map_id: u32,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i32)]
    pub grid_x: i32,
    #[default(0i32)]
    pub grid_y: i32,
    // The client keys interpolation by spline id; it must change for every replacement leg.
    #[default(0u32)]
    pub spline_id: u32,
    #[default(false)]
    pub run: bool,
    #[default(0i64)]
    pub cell: i64,
    #[default(false)]
    pub facing: bool,
    #[default(0.0f32)]
    pub facing_angle: f32,
    #[default(None::<CreaturePath>)]
    pub path: Option<CreaturePath>,
    // The victim a back-off steps away from; 0 on every other leg.
    #[default(0u64)]
    pub back_off_from: u64,
    /// Only a MovePoint leg reports its id (including zero) on successful landing.
    #[default(None::<u32>)]
    pub inform_point: Option<u32>,
    #[default(false)]
    pub flying: bool,
    /// Authored splines and forced destinations may cross unwalkable terrain.
    #[default(false)]
    pub ignore_ground: bool,
    /// A scripted point may have neither a route nor a movement inform ID.
    #[default(false)]
    pub scripted_point: bool,
    /// Hostile Charge may start melee only if this leg reaches its destination.
    #[default(0u64)]
    pub charge_victim: u64,
    /// Walk speed at launch, before any mid-leg display or formation changes.
    #[default(2.5f32)]
    pub walk_speed: f32,
}

impl CreatureSpline {
    pub(crate) fn find(ctx: &ReducerContext, guid: u64) -> Option<Rc<Self>> {
        ctx.db.game_creature_spline().guid().find_shared(guid)
    }

    pub(crate) fn remove(ctx: &ReducerContext, guid: u64) {
        ctx.db.game_creature_spline().guid().delete(guid);
        crate::aoi::held::touched(ctx, guid, None);
    }

    /// Transform the entire path before sampling it or packing its intermediate points.
    pub(crate) fn relative_to(&mut self, deck: crate::transport::timetable::Pose) {
        self.transform(|point| deck.relative(point));
    }

    fn transform(&mut self, transform: impl Fn([f32; 4]) -> [f32; 4]) {
        [self.sx, self.sy, self.sz, _] = transform([self.sx, self.sy, self.sz, 0.0]);
        [self.dx, self.dy, self.dz, self.facing_angle] =
            transform([self.dx, self.dy, self.dz, self.facing_angle]);
        if let Some(path) = &mut self.path {
            for point in &mut path.points {
                [point.x, point.y, point.z, _] = transform([point.x, point.y, point.z, 0.0]);
            }
        }
    }

    /// Keep the same id and timing. Clients already move this spline with the ship.
    pub(crate) fn carry(
        mut self,
        ctx: &ReducerContext,
        previous: crate::transport::timetable::Pose,
        now: crate::transport::timetable::Pose,
    ) {
        self.transform(|world| now.carry(previous.relative(world)));
        self.repair_cell(ctx);
    }

    fn stamp_cell(&mut self) {
        (self.grid_x, self.grid_y) = spatial::grid_cell(self.sx, self.sy);
        self.cell = spatial::grid_cell_id(self.grid_x, self.grid_y);
    }

    pub(crate) fn repair_cell(mut self, ctx: &ReducerContext) {
        self.stamp_cell();
        // Repairing an index must not restart the client's current spline.
        let leg = ctx.db.game_creature_spline().guid().update(self);
        crate::aoi::held::touched(ctx, leg.guid, None);
    }

    #[cfg(feature = "debug_reducers")]
    pub(crate) fn replace(self, ctx: &ReducerContext) {
        let replacing = ctx
            .db
            .game_creature_spline()
            .guid()
            .find(self.guid)
            .is_some();
        self.store(ctx, replacing);
    }

    pub(super) fn store(self, ctx: &ReducerContext, replacing: bool) {
        let _timer = super::cycle::profile::span("idle.spline_store");
        let table = ctx.db.game_creature_spline();
        let row = if replacing {
            table.guid().update(self)
        } else {
            table.insert(self)
        };
        crate::aoi::held::touched(ctx, row.guid, None);
        // The server retains the destination, inform and clock of the whole route.
        // Only the live movement packet stops at the wire boundary.
        let mut packet = row;
        packet.limit_packet();
        crate::native::creature::spline_changed(ctx, &packet);
    }

    pub(super) fn packet_end(
        &self,
        points: &[lyracore_shared::movement_path::Point],
    ) -> Option<usize> {
        if points.len() <= lyracore_shared::movement_path::MAX_POINTS && !self.scripted_point {
            return None;
        }
        let count = packet_vertices(points, self.flying);
        (count < points.len()).then_some(count)
    }

    fn limit_packet(&mut self) {
        use lyracore_shared::movement_path;
        let Some(path) = self.path.as_ref() else {
            return;
        };
        if path.points.len() <= movement_path::MAX_POINTS && !self.scripted_point {
            return;
        }
        let points: Vec<_> = path.points.iter().map(|p| (p.x, p.y, p.z)).collect();
        let Some(count) = self.packet_end(&points) else {
            return;
        };
        let from = (self.sx, self.sy, self.sz);
        let fraction =
            movement_path::length(from, &points[..count]) / movement_path::length(from, &points);
        self.dur_ms = ((self.dur_ms as f32 * fraction).round() as u32).max(1);
        self.facing = false;
        self.inform_point = None;
        (self.dx, self.dy, self.dz) = points[count - 1];
        self.path.as_mut().unwrap().points.truncate(count);
    }

    pub(super) fn continue_path(self, ctx: &ReducerContext, at: (f32, f32, f32), next: usize) {
        if let Some(row) = self.rebase(crate::time::now_micros(ctx), at, next) {
            row.store(ctx, true);
        }
    }

    fn rebase(mut self, now: u64, at: (f32, f32, f32), next: usize) -> Option<Self> {
        let path = self.path.as_mut()?;
        let elapsed = now.saturating_sub(self.start_micros) / 1000;
        if next >= path.points.len() || elapsed >= u64::from(self.dur_ms) {
            return None;
        }
        path.points.drain(..next);
        self.start_micros += elapsed * 1000;
        self.dur_ms -= elapsed as u32;
        self.spline_id = super::leg::next_spline_id((now / 1000) as u32, self.spline_id);
        (self.sx, self.sy, self.sz) = at;
        self.stamp_cell();
        Some(self)
    }
}

fn packet_vertices(points: &[lyracore_shared::movement_path::Point], flying: bool) -> usize {
    use lyracore_shared::movement_path::{packed_offset, MAX_PACKET_VERTICES};
    let mut count = points.len().min(MAX_PACKET_VERTICES);
    while !flying
        && count > 1
        && points[..count - 1]
            .iter()
            .any(|&p| packed_offset(points[count - 1], p).is_none())
    {
        count -= 1;
    }
    count
}

#[test]
fn noncompressible_paths_retain_the_tail_after_the_packet_boundary() {
    for count in [64u32, 65, 80, 81, 82, 99] {
        let path = CreaturePath {
            points: (1..=count)
                .map(|i| CreaturePathPoint {
                    x: i as f32,
                    y: (i % 2) as f32,
                    z: 0.0,
                })
                .collect(),
            navigation: crate::nav::NavigationInputs {
                imported_revision: None,
                navigation_enabled: false,
                collision_enabled: false,
                coverage_enabled: false,
                static_generation: None,
                coverage_generation: None,
            },
        };
        let row = CreatureSpline {
            dx: count as f32,
            dy: (count % 2) as f32,
            dur_ms: count * 100,
            path: Some(path),
            scripted_point: true,
            inform_point: Some(7),
            facing: true,
            guid: 1,
            start_micros: 0,
            sx: 0.,
            sy: 0.,
            sz: 0.,
            dz: 0.,
            map_id: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            spline_id: 1,
            run: false,
            cell: 0,
            facing_angle: 0.,
            back_off_from: 0,
            flying: false,
            ignore_ground: false,
            charge_victim: 0,
            walk_speed: 2.5,
        };
        let mut packet = row.clone();
        packet.limit_packet();
        assert_eq!(packet.dx, count.min(81) as f32);
        assert_eq!(packet.dur_ms, count.min(81) * 100);
        assert_eq!(packet.inform_point, (count <= 81).then_some(7));
        assert_eq!(packet.facing, count <= 81);
        if count > 81 {
            let mut tail = row.rebase(7_900_000, (79.0, 1.0, 0.0), 79).unwrap();
            let (gx, gy) = spatial::grid_cell(79.0, 1.0);
            assert_eq!((tail.grid_x, tail.grid_y), (gx, gy));
            assert_eq!(tail.cell, spatial::grid_cell_id(gx, gy));
            tail.limit_packet();
            assert_eq!(
                tail.start_micros + u64::from(tail.dur_ms) * 1000,
                u64::from(count) * 100_000
            );
            assert_eq!(tail.dx, count as f32);
            assert_eq!(tail.path.unwrap().points[0].x, 80.0);
            assert_eq!(tail.inform_point, Some(7));
            assert!(tail.facing);
        }
    }
    assert_eq!(
        packet_vertices(&[(0.0, 0.0, 0.0), (300.0, 0.0, 0.0)], false),
        1
    );
}

#[table(accessor = game_creature_move_schedule, scheduled(tick_creatures))]
pub struct CreatureMoveSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[default(18_446_744_073_709_551_615u64)]
    pub instance_id: u64,
}

/// Replaces the catch-all creature tick with one that fires every `interval`.
pub(crate) fn arm_creature_tick(ctx: &ReducerContext, interval: spacetimedb::TimeDuration) {
    let schedules = ctx.db.game_creature_move_schedule();
    let catch_all: Vec<u64> = schedules
        .iter()
        .filter(|row| row.instance_id == cadence::GLOBAL_TICK_INSTANCE)
        .map(|row| row.scheduled_id)
        .collect();
    for scheduled_id in catch_all {
        schedules.scheduled_id().delete(scheduled_id);
    }
    schedules.insert(CreatureMoveSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(ctx, interval),
        instance_id: cadence::GLOBAL_TICK_INSTANCE,
    });
}

#[reducer]
pub fn tick_creatures(ctx: &ReducerContext, schedule: CreatureMoveSchedule) -> Result<(), String> {
    if crate::time::scheduler_authorized(ctx) && crate::shard_start::pass_may_run(ctx)? {
        herd::watch(ctx);
        crate::pass::run(ctx, || {
            crate::compact::ready(ctx);
            creature_pass(ctx, &schedule);
            if crate::doze::dozing(&schedule) {
                crate::doze::advance_objects(ctx);
            }
        });
        crate::doze::settle(ctx, &schedule);
    }
    Ok(())
}

#[table(
    accessor = game_creature_tick_cursor,
    name = "volatile_game_creature_tick_cursor"
)]
pub struct CreatureTickCursor {
    #[primary_key]
    pub id: u8,
    pub tick: u64,
}

crate::outside_table_catalog!(game_creature_tick_cursor);

fn next_tick(ctx: &ReducerContext) -> u64 {
    let cursors = ctx.db.game_creature_tick_cursor();
    let mut cursor = cursors
        .id()
        .find(0)
        .expect("a started Shard has a tick cursor");
    let tick = cursor.tick;
    cursor.tick = tick.wrapping_add(1);
    cursors.id().update(cursor);
    tick
}

fn creature_pass(ctx: &ReducerContext, schedule: &CreatureMoveSchedule) {
    let interval_micros = match &schedule.scheduled_at {
        ScheduleAt::Interval(d) => d.to_micros(),
        ScheduleAt::Time(_) => MOVE_TICK_MICROS,
    };
    // A catch-all row armed at any other interval runs the whole world every firing.
    let sliced = schedule.instance_id == crate::creatures::GLOBAL_TICK_INSTANCE
        && interval_micros == crate::creatures::SLICED_TICK_MICROS;
    let tick_number = sliced.then(|| next_tick(ctx));
    let slice = tick_number.map_or(TickSlice::WHOLE, TickSlice::of_tick);
    let scope = TickScope::sliced(
        schedule.instance_id,
        ctx.db
            .game_creature_move_schedule()
            .iter()
            .map(|r| r.instance_id),
        slice,
    );
    crate::spell::charm::update_characters(ctx, |instance| scope.covers(instance));
    let period_micros = interval_micros * i64::from(slice.count);
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    let cadence = match tick_number {
        Some(tick) => TickCadence::of_cycle(tick / u64::from(slice.count), period_micros),
        None => TickCadence::for_interval(now_micros, interval_micros),
    };
    if slice.index == 0 {
        super::eventai::mobility::dismiss_lost_guardians(ctx, |instance| scope.covers(instance));
    }
    if slice.index == 0 && cadence.proximity() {
        if scope.covers(0) {
            super::riggle::reconcile(ctx);
        }
        crate::encounter::dungeons::dire_maul::ritual::update(ctx, &scope);
        crate::map_event::tick(ctx, |instance| scope.covers(instance));
    }
    let tick = crate::creatures::cycle::TickContext {
        now_micros: now_micros as u64,
        now_ms: (now_micros / 1000) as u32,
        tick_secs: tick_secs_for_interval(period_micros),
        cadence,
        sense_secs: sense_period_secs_for_interval(period_micros),
        beat: tick_number.map(|tick| IdleBeat {
            cycle: tick / u64::from(slice.count),
        }),
        dozing: crate::doze::dozing(schedule),
        scope,
    };
    let scope_label = scope_label(&tick.scope);

    crate::instance::molten_core::ragnaros::update(ctx, &tick.scope);
    super::demetria::update(ctx, &tick.scope);
    super::nightmare::update_fogs(ctx, &tick.scope);
    if cadence.proximity() {
        super::eventai::saurfang::update(ctx, &tick.scope);
        super::andorhal::update(ctx, &tick.scope);
        crate::quest::named::fallen_sky_lords(ctx, &tick.scope);
    }
    super::darkshore_follow::update(ctx, &tick.scope);
    super::darters::update(ctx, &tick.scope);
    super::kernobee::update(ctx, &tick.scope);
    super::obsidion::update(ctx, &tick.scope);
    super::piznik::update(ctx, &tick.scope);
    super::onyxia::update(ctx, &tick.scope);
    super::viscidus::update(ctx, &tick.scope);
    super::ruins::update(ctx, &tick.scope);
    super::ouro::update(ctx, &tick.scope);
    super::alterac_command::update(ctx, &tick.scope);
    super::alterac_troops::update(ctx, &tick.scope);
    super::death_talon::update(ctx, &tick.scope);
    super::naxx_hazards::update(ctx, &tick.scope);
    crate::encounter::dungeons::stratholme::check_ambush(ctx, &tick.scope);
    super::guardian_scripts::cannons(ctx, &tick.scope);
    super::blackwing::update(ctx, &tick.scope);
    super::brood_afflictions::update(ctx, &tick.scope);
    super::nefarian::update(ctx, &tick.scope);
    super::doan::update(ctx, &tick.scope);
    super::vekniss::update(ctx, &tick.scope);
    super::aq_actors::update(ctx, &tick.scope);
    super::u2_e::update(ctx, &tick.scope);
    super::scarlet_trainees::update(ctx, &tick.scope);
    super::willey::update(ctx, &tick.scope);
    crate::encounter::foulweald::update(ctx, &tick.scope);
    crate::creatures::silithus::update(ctx, &tick.scope);
    crate::encounter::krug::update(ctx, &tick.scope);
    crate::encounter::sylvanas::update(ctx, &tick.scope);
    super::maleki::update(ctx, &tick.scope);
    super::bat_rider::update(ctx, &tick.scope);
    super::smite::update(ctx, &tick.scope);
    super::dathrohan::update(ctx, &tick.scope);
    super::windsor::update(ctx, &tick.scope);
    super::simone::update(ctx, &tick.scope);
    super::affray::update(ctx, &tick.scope);
    super::artorius::update(ctx, &tick.scope);
    super::solenor::update(ctx, &tick.scope);
    super::cleaner::update(ctx, &tick.scope);
    super::spirit_shade::update(ctx, &tick.scope);
    super::battle_standards::update(ctx, &tick.scope);
    super::clockwork::update(ctx, &tick.scope);
    super::dark_touched::update(ctx, &tick.scope);
    super::maws::update(ctx, &tick.scope);
    super::minion_casts::update(ctx, &tick.scope);
    super::training_dummy::update(ctx, &tick.scope);
    super::plugger::update(ctx, &tick.scope);
    super::wyrmthalak::update(ctx, &tick.scope);
    super::magrami::update(ctx, &tick.scope);
    super::shahram::update(ctx, &tick.scope);
    super::triage::update(ctx, &tick.scope);
    super::havenfire::update(ctx, &tick.scope);
    super::wing_buffet::update(ctx, &tick.scope);
    super::regional_ai::update(ctx, &tick.scope);
    super::redpath::update(ctx, &tick.scope);
    super::renataki::update(ctx, &tick.scope);
    super::stratholme_named::anastari::update(ctx, &tick.scope);
    super::mandokir::update(ctx, &tick.scope);
    super::arlokk::update(ctx, &tick.scope);
    super::venoxis::update(ctx, &tick.scope);
    super::unbagwa::update(ctx, &tick.scope);
    super::quest_releases::update(ctx, &tick.scope);
    super::u2_d::update(ctx, &tick.scope);
    super::faulk::update(ctx, &tick.scope);
    super::vaelastrasz::update(ctx, &tick.scope);
    critter::update(ctx, &tick.scope);
    super::totem::update(ctx, &tick.scope);
    blackrock_spire::stadium::update(ctx, &tick.scope);
    crate::areatrigger::named::timed::update_murlocs(ctx, &tick.scope);
    crate::encounter::dungeons::temple::update(ctx, &tick.scope);
    crate::encounter::dungeons::zulgurub::creatures::update(ctx, &tick.scope);
    // A window shorter than the four-second Sense cycle can alias with
    // the minute period and sample the same movement cadence indefinitely.
    let profile =
        now_micros.rem_euclid(ACTIVE_CELL_LOG_PERIOD_MICROS) < interval_micros.max(5_000_000);
    let outcome = crate::creatures::cycle::run(ctx, tick, profile);
    if profile {
        log_pass_stats(&scope_label, cadence, outcome.awake, &outcome.rows_visited);
    }
}

const ACTIVE_CELL_LOG_PERIOD_MICROS: i64 = 60_000_000;

fn active_cell_radius(ctx: &ReducerContext) -> f32 {
    let visible = spatial::BOX_HALF_SPAN as f32 * spatial::GRID_CELL_SIZE;

    let templates = ctx.db.game_creature_template();
    let cutoff = crate::creatures::ai::aggro_override_cutoff(visible);
    let template_aggro_max = templates
        .by_aggro_range()
        .filter(cutoff..)
        .map(|t| t.aggro_range as f32)
        .fold(0.0_f32, f32::max);
    combat_active_radius(template_aggro_max).max(visible)
}

pub(super) fn is_proximity_companion(unit: &WorldEntity) -> bool {
    !unit.dead
        && (super::pet_power::is_character_pet(unit)
            || crate::spell::charm::is_character_charm(unit))
}

/// Mounting disables a real pet, but not a charmed creature.
pub(super) fn companion_enabled(unit: &WorldEntity, owner: &WorldEntity) -> bool {
    owner.is_player()
        && owner.guid == unit.owner_guid
        && crate::helpers::in_same_partition(owner, unit.map_id, unit.instance_id)
        && (owner.mount_display_id == 0 || !super::pet_power::is_character_pet(unit))
}

/// Map, Instance, position and radius of something that keeps the cells around it awake.
pub(super) type WakeCenter = (u32, u64, f32, f32, f32);
/// Map, Instance, and the first and last cell of a run.
type CellRange = (u32, u64, i64, i64);

fn characters(ctx: &ReducerContext) -> impl Iterator<Item = Rc<WorldEntity>> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(&0u32)
        .shared()
        .filter(|e| e.is_player())
}

fn character_centers<'a>(
    ctx: &'a ReducerContext,
    scope: &'a TickScope,
    radius: f32,
    characters: impl IntoIterator<Item = Rc<WorldEntity>> + 'a,
) -> impl Iterator<Item = WakeCenter> + 'a {
    let consents = ctx.db.game_sessionless_action_consent();
    let package_controlled = move |guid: u64| consents.character_guid().find(guid).is_some();
    let now_ms = crate::time::now_ms_u32(ctx);
    characters
        .into_iter()
        .filter(|e| scope.covers(e.instance_id))
        .filter(move |e| !is_idle_bot(e, now_ms, || package_controlled(e.guid)))
        .map(move |e| {
            let at = crate::world::Position::stored(&e);
            (e.map_id, e.instance_id, at.x, at.y, radius)
        })
}

/// What active placements and `others` keep awake.
fn awake_boxes(
    ctx: &ReducerContext,
    scope: &TickScope,
    others: impl IntoIterator<Item = WakeCenter>,
) -> Vec<CellBox> {
    let placements = crate::gameobject::active_placements(ctx, |instance| scope.covers(instance))
        .into_iter()
        .map(|go| {
            (
                go.map_id,
                go.instance_id,
                go.x,
                go.y,
                crate::combat::grid_activation_distance(go.map_id),
            )
        });
    others
        .into_iter()
        .chain(placements)
        .map(box_around)
        .collect()
}

fn box_around((map, instance, x, y, radius): WakeCenter) -> CellBox {
    (map, instance, spatial::covering_cell_box(x, y, radius))
}

/// The cells the creature tick runs, over every tick scope and slice, and those around what a
/// Character sees through a remote camera.
pub(crate) struct AwakeCells(Vec<CellRange>);

impl AwakeCells {
    /// Whether a Character is in this Shard, in any Instance and with or without a World Session.
    pub(crate) fn character_here(ctx: &ReducerContext) -> bool {
        characters(ctx).next().is_some()
    }

    pub(crate) fn read(ctx: &ReducerContext) -> Self {
        let scope = TickScope::CatchAll {
            dedicated: std::collections::HashSet::new(),
            slice: cadence::TickSlice::WHOLE,
        };
        let entities = ctx.db.game_world_entity();
        let radius = active_cell_radius(ctx);
        let characters: Vec<_> = characters(ctx).collect();
        let viewers = ctx.db.game_aoi_viewer();
        let mut others = Vec::new();
        for owner in &characters {
            let camera = viewers.guid().find(owner.guid);
            if let Some(camera) = camera.filter(|camera| camera.cell != owner.cell) {
                let (x, y) = spatial::cell_center(camera.cell);
                others.push((camera.map_id, camera.instance_id, x, y, radius));
            }
            for unit in entities.by_owner_guid().filter(owner.guid).shared() {
                if is_proximity_companion(&unit) && companion_enabled(&unit, owner) {
                    let at = crate::world::position(ctx, &unit);
                    others.push((unit.map_id, unit.instance_id, at.x, at.y, radius));
                }
            }
        }
        others.extend(
            ctx.db
                .game_creature_ai_state()
                .by_active_object()
                .filter(&true)
                .filter(|state| state.wakes_cells)
                .filter_map(|state| crate::pass::unit(ctx, state.creature_guid))
                .filter_map(|unit| {
                    active_object_center(&scope, &unit, || crate::world::position(ctx, &unit))
                }),
        );
        others.extend(character_centers(ctx, &scope, radius, characters));
        Self(cell_ranges(awake_boxes(ctx, &scope, others)))
    }

    pub(crate) fn contains(&self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        in_ranges(&self.0, (unit.map_id, unit.instance_id, unit.cell))
            || ctx
                .db
                .game_creature_ai_state()
                .creature_guid()
                .find(unit.guid)
                .is_some_and(|state| state.active_object)
    }

    /// Whether the creature stands in an awake cell. An active object in a sleeping cell does not:
    /// it runs, but nobody sees it.
    pub(crate) fn cover(&self, ctx: &ReducerContext, creature_guid: u64) -> bool {
        crate::pass::unit(ctx, creature_guid)
            .is_some_and(|unit| in_ranges(&self.0, (unit.map_id, unit.instance_id, unit.cell)))
    }
}

/// `ranges` are sorted and disjoint, as `cell_ranges` returns them.
fn in_ranges(ranges: &[CellRange], (map, instance, cell): (u32, u64, i64)) -> bool {
    let after = ranges.partition_point(|&(m, i, first, _)| (m, i, first) <= (map, instance, cell));
    ranges[..after]
        .last()
        .is_some_and(|&(m, i, _, last)| (m, i) == (map, instance) && cell <= last)
}

pub(crate) fn active_cell_creatures(
    ctx: &ReducerContext,
    scope: &TickScope,
    sense: bool,
) -> TickSweep {
    let entities = ctx.db.game_world_entity();
    let radius = active_cell_radius(ctx);
    let mut pets: Vec<u64> = Vec::new();
    let mut in_combat: Vec<u64> = Vec::new();

    // A pet sent ahead of its owner wakes the cells around itself, across tick slices.
    let mut companions = Vec::new();
    let mut lost = Vec::new();
    let mut following = Vec::new();
    let mut owned: Vec<_> = entities.by_owner_guid().filter(1u64..).shared().collect();
    owned.sort_unstable_by_key(|unit| (unit.owner_guid, unit.guid));
    for unit in owned {
        if unit.target_guid != 0
            && scope.covers(unit.instance_id)
            && super::pet::lost_target(ctx, &unit)
        {
            lost.push((unit.guid, unit.target_guid));
        }
        if sense && scope.owns(unit.guid, unit.instance_id) {
            pets.push(unit.guid);
        }
        if !scope.covers(unit.instance_id) || !is_proximity_companion(&unit) {
            continue;
        }
        let Some(owner) =
            crate::pass::unit(ctx, unit.owner_guid).filter(|owner| companion_enabled(&unit, owner))
        else {
            continue;
        };
        let at = crate::world::position(ctx, &unit);
        companions.push((unit.map_id, unit.instance_id, at.x, at.y, radius));
        // The sense pass already plans these pets. Between sense firings, skip settled pairs.
        if unit.target_guid == 0
            && !owner.dead
            && !(sense && scope.owns(unit.guid, unit.instance_id))
            && super::pet_power::is_character_pet(&unit)
            && (owner.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
                || (owner.movement_flags ^ unit.movement_flags)
                    & lyracore_shared::movement_flags::ON_TRANSPORT
                    != 0
                || at.dist_sq(&crate::world::position(ctx, &owner)) > 2.8 * 2.8)
        {
            following.push((unit.guid, unit.instance_id));
        }
    }
    for (pet, instance) in following {
        super::cycle::refresh_follow(ctx, pet, instance);
    }
    for (pet, target) in lost {
        crate::MeleeAttack::delete(ctx, pet);
        super::cycle::pet_lost_victim(ctx, pet, target);
    }
    if sense && scope.runs_global_passes() {
        in_combat.extend(
            entities
                .by_combat_active()
                .filter(true)
                .map(|entity| entity.guid),
        );
    }

    let mut watched = companions;
    watched.extend(character_centers(ctx, scope, radius, characters(ctx)));
    if scope.runs_global_passes() && scope.covers(0) {
        let eyes = crate::aoi::remote_eyes(ctx)
            .into_iter()
            .map(|(map, instance, eye)| (map, instance, eye.x, eye.y, radius));
        let seen: Vec<WakeCenter> = watched.iter().copied().chain(eyes).collect();
        super::patrol_sleep::pass(ctx, &seen, sense);
    }

    // A creature on another slice can wake this slice's neighbours, so only slice the cell contents.
    let mut objects = Vec::new();
    let mut lone = Vec::new();
    for state in ctx
        .db
        .game_creature_ai_state()
        .by_active_object()
        .filter(&true)
        .shared()
    {
        let guid = state.creature_guid;
        if state.wakes_cells {
            let place = herd::place_of(ctx, guid).filter(|place| scope.covers(place.1));
            objects.extend(place.map(|(map, instance, x, y)| {
                let radius = crate::combat::grid_activation_distance(map);
                (map, instance, x, y, radius)
            }));
        } else if scope.slice().owns(guid)
            && crate::pass::unit(ctx, guid).is_some_and(|e| scope.owns(guid, e.instance_id))
        {
            lone.push(guid);
        }
    }
    let boxes = awake_boxes(ctx, scope, watched.into_iter().chain(objects));
    if sense {
        maintain_immolate(ctx, scope.slice(), &boxes);
    }
    let sliced = scope.slice().count == cadence::TICK_SLICES;
    let active = if sliced && herd::holds() {
        let fresh = cfg!(feature = "conformance_test_fixture")
            .then(|| list_awake(ctx, scope.slice(), &boxes, &lone));
        let active = herd::gather(ctx, scope.slice(), boxes, lone);
        crate::pass::audit(
            "the awake creatures",
            || active.guids().into_iter().collect(),
            || fresh.unwrap_or_default(),
        );
        active
    } else {
        Awake::Listed(list_awake(ctx, scope.slice(), &boxes, &lone))
    };
    TickSweep {
        active,
        pets,
        in_combat,
    }
}

fn list_awake(
    ctx: &ReducerContext,
    slice: cadence::TickSlice,
    boxes: &[CellBox],
    lone: &[u64],
) -> HashSet<u64> {
    let units = ctx.db.game_world_entity();
    let mut awake: HashSet<u64> = lone.iter().copied().collect();
    // Map::UpdateCellsAroundObject visits the union once.
    for (map, instance, first, last) in cell_ranges(boxes.iter().copied()) {
        let there = units.by_cell().filter((map, instance, first..=last));
        let there = there.shared().filter(|unit| !unit.is_player());
        awake.extend(there.map(|unit| unit.guid).filter(|&guid| slice.owns(guid)));
    }
    awake
}

fn maintain_immolate(ctx: &ReducerContext, slice: cadence::TickSlice, boxes: &[CellBox]) {
    let here = boxes.iter().filter(|at| at.0 == blackrock_spire::MAP);
    let mut beasts = Vec::new();
    for (map, instance, first, last) in cell_ranges(here.copied()) {
        let there = (ctx.db.game_world_entity().by_cell()).filter((map, instance, first..=last));
        for unit in there.shared().filter(|unit| slice.owns(unit.guid)) {
            let has = |id| crate::spell::has_aura(ctx, unit.guid, id);
            if blackrock_spire::needs_immolate(&unit, has) {
                beasts.push((unit.guid, unit.level as u8));
            }
        }
    }
    // Finish reading the cell index before a triggered cast can change its rows.
    for (guid, level) in beasts {
        blackrock_spire::maintain_immolate(ctx, guid, level);
    }
}

const IDLE_BOT_AFTER_MS: u32 = 30_000;

fn is_idle_bot(
    character: &WorldEntity,
    now_ms: u32,
    package_controlled: impl FnOnce() -> bool,
) -> bool {
    character.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT == 0
        && now_ms.wrapping_sub(character.last_move_ms) >= IDLE_BOT_AFTER_MS
        && package_controlled()
}

#[derive(Default)]
pub(crate) struct TickSweep {
    /// The awake creatures this tick's slice runs.
    pub(crate) active: Awake,
    pub(crate) pets: Vec<u64>,
    pub(crate) in_combat: Vec<u64>,
}

fn scope_label(scope: &TickScope) -> String {
    match scope {
        TickScope::CatchAll { dedicated, slice } if slice.count > 1 => {
            format!(
                "global(slice {}/{}, skipping {} dedicated)",
                slice.index,
                slice.count,
                dedicated.len()
            )
        }
        TickScope::CatchAll { dedicated, .. } => {
            format!("global(skipping {} dedicated)", dedicated.len())
        }
        TickScope::Only(n) => format!("instance {n}"),
    }
}

fn log_pass_stats(
    scope_label: &str,
    cadence: TickCadence,
    awake: usize,
    rows_visited: &[(&'static str, u64)],
) {
    let body = rows_visited
        .iter()
        .map(|(pass, rows)| format!("{pass}={rows}"))
        .collect::<Vec<_>>()
        .join(" ");
    log::info!(
        "tick_creatures pass rows-visited: scope={scope_label} cadence={cadence:?} awake={awake} {body} (*=global pass)"
    );
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub struct CreaturePath {
    pub points: Vec<CreaturePathPoint>,
    pub navigation: crate::nav::NavigationInputs,
}

#[derive(spacetimedb::SpacetimeType, Clone)]
pub struct CreaturePathPoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// Whether the advance pass writes a leg's mover at `at`: when the leg lands there, when `at` is in
/// another cell than the stored one, and on every firing for a Character, whose saves read its
/// stored position. Otherwise the stored position keeps the leg's start or its last cell crossing.
pub(crate) fn leg_write_due(mover: &WorldEntity, at: (f32, f32), landed: bool) -> bool {
    landed || mover.is_player() || spatial::grid_cell(at.0, at.1) != (mover.grid_x, mover.grid_y)
}

pub(crate) fn movable_creature(
    ctx: &ReducerContext,
    guid: u64,
    scope: &TickScope,
) -> Option<WorldEntity> {
    // A possessed creature moves and casts by its possessor's client.
    living_mover(ctx, guid, scope).filter(|c| {
        !c.is_player() && c.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED == 0
    })
}

/// Fear also moves possessed Characters. Confusion walks Characters around their origin.
pub(crate) fn control_mover(
    ctx: &ReducerContext,
    guid: u64,
    scope: &TickScope,
    confused: bool,
) -> Option<WorldEntity> {
    let c = living_mover(ctx, guid, scope)?;
    if c.is_player()
        && ((!confused && c.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED == 0)
            || (!confused && c.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0)
            || crate::native::is_teleporting(ctx, guid)
            || crate::taxi::is_in_flight(ctx, guid))
    {
        return None;
    }
    Some(c)
}

fn living_mover(ctx: &ReducerContext, guid: u64, scope: &TickScope) -> Option<WorldEntity> {
    if !scope.slice().owns(guid) {
        return None;
    }
    let c = crate::pass::unit(ctx, guid)?;
    (!c.dead && scope.covers(c.instance_id)).then(|| (*c).clone())
}

// A delayed script can open a flee window on a healthy creature with no EventAI rule.
// Eligibility is checked when the window opens.
pub(crate) fn creature_is_routing(ctx: &ReducerContext, c: &WorldEntity) -> bool {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(c.guid)
        .is_some_and(|row| attack_is_routing(ctx, &row))
}

pub(crate) fn attack_is_routing(ctx: &ReducerContext, row: &crate::MeleeAttack) -> bool {
    row.rout_remaining_ms.unwrap_or(0) == 0
        && rout_window_open(crate::time::now_ms_u32(ctx), row.rout_ends_ms)
        && !crate::spell::is_self_movement_suppressed(ctx, row.attacker_guid)
        && !crate::spell::prevents_fleeing(ctx, row.attacker_guid)
}

/// vmangos `Aura::HandlePreventFleeing`: a flee in progress ends for good when the Aura lands.
pub(crate) fn end_rout_on_landing(ctx: &ReducerContext, effect: &crate::SpellEffect, guid: u64) {
    let prevent = crate::spell::prevents_fleeing_effect(effect.kind, effect.p1);
    if prevent {
        critter::cancel_flight(ctx, guid);
    } else if effect.kind != crate::spell::A_CONTROL || !lyracore_shared::guid::is_unit(guid) {
        return;
    }
    let fights = ctx.db.game_melee_attack();
    let Some(fight) = fights.attacker_guid().find(guid) else {
        return;
    };
    let now = crate::time::now_ms_u32(ctx);
    if !fight.routing(now) {
        return;
    }
    if prevent {
        crate::combat::engage::finish_rout(ctx, fight);
    } else {
        if fight.rout_remaining_ms.unwrap_or(0) == 0 {
            // Latch control even if the old deadline precedes the next melee pass.
            crate::combat::swing::update_rout(ctx, fight, now);
        }
        // Unit::SetRooted stops the current leg immediately. Waiting until
        // the next movement slice lets a fleeing creature slide past the root.
        if crate::spell::is_movement_blocked(ctx, guid) {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                super::leg::stop_interruptible(ctx, unit);
            }
        }
    }
}

fn active_object_center(
    scope: &TickScope,
    e: &WorldEntity,
    position: impl FnOnce() -> crate::world::Position,
) -> Option<WakeCenter> {
    if e.is_player() || !scope.covers(e.instance_id) {
        return None;
    }
    let at = position();
    Some((
        e.map_id,
        e.instance_id,
        at.x,
        at.y,
        crate::combat::grid_activation_distance(e.map_id),
    ))
}

/// Ranges in `by_cell` index order, each cell once.
pub(super) fn merged(ranges: impl IntoIterator<Item = CellRange>) -> Vec<CellRange> {
    let mut ranges: Vec<_> = ranges.into_iter().collect();
    ranges.sort_unstable();
    ranges.dedup_by(|next, prev| {
        if (next.0, next.1) != (prev.0, prev.1) || next.2 > prev.3.saturating_add(1) {
            return false;
        }
        prev.3 = prev.3.max(next.3);
        true
    });
    ranges
}

fn cell_ranges(boxes: impl IntoIterator<Item = CellBox>) -> Vec<CellRange> {
    merged(
        boxes
            .into_iter()
            .flat_map(|(map, instance, (gx0, gx1, gy0, gy1))| {
                (gx0..=gx1).flat_map(move |gx| {
                    spatial::column_ranges(gx, gy0, gy1)
                        .map(move |cells| (map, instance, *cells.start(), *cells.end()))
                })
            }),
    )
}

#[cfg(test)]
fn active_cells(
    positions: impl IntoIterator<Item = (u32, u64, f32, f32, f32)>,
) -> Vec<(u32, u64, i64)> {
    cell_ranges(positions.into_iter().map(box_around))
        .into_iter()
        .flat_map(|(map, instance, first, last)| {
            (first..=last).map(move |cell| (map, instance, cell))
        })
        .collect()
}

#[test]
fn active_ranges_cover_both_sides_of_the_packed_cell_seam_once() {
    let edge = spatial::MAP_COORD_MAX;
    let positions = [(0, 0, 0.0, edge, 100.0), (0, 0, 0.0, edge + 50.0, 100.0)];
    let mut expected = std::collections::BTreeSet::new();
    for (map, instance, x, y, radius) in positions {
        let (x0, x1, y0, y1) = spatial::covering_cell_box(x, y, radius);
        for gx in x0..=x1 {
            for gy in y0..=y1 {
                expected.insert((map, instance, spatial::grid_cell_id(gx, gy)));
            }
        }
    }
    assert_eq!(
        active_cells(positions),
        expected.into_iter().collect::<Vec<_>>()
    );
}

#[test]
fn a_unit_is_awake_only_inside_a_range_of_its_own_map_and_instance() {
    let ranges = [(0, 0, -9, -7), (0, 0, 4, 6), (0, 7, 5, 5), (1, 0, 5, 5)];
    for awake in [(0, 0, -9), (0, 0, -7), (0, 0, 6), (0, 7, 5), (1, 0, 5)] {
        assert!(in_ranges(&ranges, awake), "{awake:?}");
    }
    for asleep in [
        (0, 0, -10),
        (0, 0, -6),
        (0, 0, 7),
        (0, 7, 4),
        (0, 7, 6),
        (1, 7, 5),
        (2, 0, 5),
    ] {
        assert!(!in_ranges(&ranges, asleep), "{asleep:?}");
    }
    assert!(!in_ranges(&[], (0, 0, 0)));
}

#[cfg(test)]
mod relay_tripwire {
    use lyracore_shared::spatial;

    #[test]
    fn only_a_live_enabled_pet_in_its_owners_partition_draws_proximity_aggro() {
        let mut owner = crate::helpers::tests::entity(7, 36, 1, 0, 0);
        owner.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
        let mut pet = crate::helpers::tests::entity(super::pet_guid_for(7), 36, 1, 0, 0);
        pet.owner_guid = owner.guid;
        assert!(super::is_proximity_companion(&pet));
        assert!(super::companion_enabled(&pet, &owner));
        owner.mount_display_id = 1;
        assert!(!super::companion_enabled(&pet, &owner));
        owner.mount_display_id = 0;
        owner.instance_id = 2;
        assert!(!super::companion_enabled(&pet, &owner));
        pet.dead = true;
        assert!(!super::is_proximity_companion(&pet));
    }

    #[test]
    fn active_creatures_wake_neighbours_across_slices_only_in_their_instance() {
        use super::cadence::{TickScope, TickSlice};
        let scope = TickScope::CatchAll {
            dedicated: [7].into_iter().collect(),
            slice: TickSlice { index: 0, count: 2 },
        };
        let mut creature = crate::helpers::tests::entity(3, 36, 7, 341, 341);
        assert!(super::active_object_center(&scope, &creature, || unreachable!()).is_none());
        creature.instance_id = 8;
        assert!(!scope.owns(creature.guid, 8));
        // The active creature is on a leg. Its current position wakes cells.
        let cells = super::active_cells(super::active_object_center(&scope, &creature, || {
            crate::world::Position {
                x: 500.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            }
        }));
        assert!(cells.contains(&(36, 8, spatial::cell_id_at(650.0, 0.0))));
        assert!(!cells.contains(&(36, 8, spatial::cell_id_at(750.0, 0.0))));
        assert!(!cells.contains(&(36, 8, spatial::cell_id_at(0.0, 0.0))));
    }

    #[test]
    fn overlapping_characters_read_each_active_cell_once() {
        let cells = super::active_cells([(0, 0, 0.0, 0.0, 100.0); 1_000]);
        assert_eq!(cells.len(), 25);
        assert!(cells.contains(&(0, 0, spatial::grid_cell_id(339, 339))));
        assert!(cells.contains(&(0, 0, spatial::grid_cell_id(343, 343))));
        assert!(!cells.contains(&(0, 0, spatial::grid_cell_id(344, 343))));
    }

    #[test]
    fn active_cells_keep_maps_and_instances_separate() {
        let cells = super::active_cells([
            (0, 0, 0.0, 0.0, 100.0),
            (1, 0, 0.0, 0.0, 100.0),
            (0, 7, 0.0, 0.0, 100.0),
        ]);
        assert_eq!(cells.len(), 75);
        for partition in [(0, 0), (1, 0), (0, 7)] {
            assert!(cells.contains(&(partition.0, partition.1, spatial::grid_cell_id(339, 339))));
        }
        assert!(!cells.contains(&(1, 7, spatial::grid_cell_id(339, 339))));
    }

    #[test]
    fn adjacent_neighborhoods_preserve_their_outer_cells() {
        let cells = super::active_cells([(0, 0, 0.0, 0.0, 100.0), (0, 0, 50.0, 0.0, 100.0)]);
        assert_eq!(cells.len(), 30);
        assert!(cells.contains(&(0, 0, spatial::grid_cell_id(338, 339))));
        assert!(cells.contains(&(0, 0, spatial::grid_cell_id(343, 343))));
    }
}

#[cfg(test)]
mod leg_write_gate {
    use super::leg_write_due;
    use crate::WorldEntity;
    use lyracore_shared::constants::{type_mask, unit_flags};
    use lyracore_shared::spatial;

    // x = 16.67 is a cell edge.
    const LEG_START_X: f32 = 1.0;

    fn creature_stored_at_leg_start() -> WorldEntity {
        let (gx, gy) = spatial::grid_cell(LEG_START_X, 0.0);
        crate::helpers::tests::entity(7, 0, 0, gx, gy)
    }

    #[test]
    fn a_walk_within_its_cell_leaves_the_stored_row_at_the_leg_start() {
        let creature = creature_stored_at_leg_start();
        assert!(!leg_write_due(&creature, (15.0, 0.0), false));
    }

    #[test]
    fn a_creature_in_combat_is_written_only_as_any_other() {
        let mut creature = creature_stored_at_leg_start();
        creature.unit_flags = unit_flags::IN_COMBAT;
        assert!(!leg_write_due(&creature, (15.0, 0.0), false));
    }

    #[test]
    fn a_step_into_another_cell_is_written() {
        let creature = creature_stored_at_leg_start();
        assert_ne!(
            spatial::grid_cell(18.0, 0.0),
            (creature.grid_x, creature.grid_y)
        );
        assert!(leg_write_due(&creature, (18.0, 0.0), false));
    }

    #[test]
    fn a_landing_is_written() {
        let creature = creature_stored_at_leg_start();
        assert!(leg_write_due(&creature, (2.0, 0.0), true));
    }

    #[test]
    fn a_character_on_a_leg_is_written_every_firing() {
        let mut character = creature_stored_at_leg_start();
        character.type_mask = type_mask::PLAYER_BIT;
        assert!(leg_write_due(&character, (2.0, 0.0), false));
    }
}

#[cfg(test)]
mod idle_bot {
    use super::is_idle_bot;
    use crate::WorldEntity;
    use lyracore_shared::constants::{type_mask, unit_flags};

    const NOW_MS: u32 = 3_600_000;

    fn character_still_for(still_ms: u32) -> WorldEntity {
        let mut character = crate::helpers::tests::entity(42, 0, 0, 0, 0);
        character.type_mask = type_mask::PLAYER_BIT;
        character.last_move_ms = NOW_MS - still_ms;
        character
    }

    #[test]
    fn a_package_controlled_character_still_for_thirty_seconds_is_an_idle_bot() {
        assert!(is_idle_bot(&character_still_for(30_000), NOW_MS, || true));
        assert!(is_idle_bot(&character_still_for(600_000), NOW_MS, || true));
    }

    #[test]
    fn a_character_without_consent_is_never_an_idle_bot() {
        let human = character_still_for(600_000);
        assert!(!is_idle_bot(&human, NOW_MS, || false));
    }

    #[test]
    fn a_bot_in_combat_is_not_idle() {
        let mut bot = character_still_for(600_000);
        bot.unit_flags = unit_flags::IN_COMBAT;
        assert!(!is_idle_bot(&bot, NOW_MS, || true));
    }

    #[test]
    fn a_bot_that_moved_within_thirty_seconds_is_not_idle() {
        assert!(!is_idle_bot(&character_still_for(29_999), NOW_MS, || true));
        let mut across_the_wrap = character_still_for(0);
        across_the_wrap.last_move_ms = u32::MAX - 4_999;
        assert!(!is_idle_bot(&across_the_wrap, 5_000, || true));
    }
}
