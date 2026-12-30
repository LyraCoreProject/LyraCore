//! Unit and leg data for viewer scans and active objects, held in Module memory between calls.
//!
//! The tables stay the record. [`Held`] never computes a value: it copies rows, and it copies them
//! again when they can have changed. A write only names its unit ([`touched`]). The next scan reads
//! that unit's rows, and so does the first scan of a later call, because the call that wrote them
//! can have failed since: the database rolls back, and this memory does not. A new instance (after
//! a trap, a publish or a reload) starts with nothing.
//!
//! An edit by SQL and a queued call of the old instance after a publish name nothing here. The Native
//! Host reports them ([`crate::outside_writes`]). On a Host that does not, nothing is held between
//! scans.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use spacetimedb::Timestamp;

use super::*;
use crate::creatures::tick::CreatureSpline;

type CellKey = (u32, u64, i64);

/// A held cell is read again after this long, so that cells without players leave the memory.
const HOLD_MICROS: u64 = 10_000_000;
const SWEEP_MICROS: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Footprint {
    pub(super) guid: u64,
    pub(super) x: f32,
    pub(super) y: f32,
    radius: f32,
    /// A circle around the whole leg.
    leg: Option<(f32, f32, f32)>,
    /// Range alone decides who sees the unit, apart from ghosts.
    pub(super) open: bool,
}

struct HeldCell {
    read_at: Timestamp,
    units: Vec<Footprint>,
}

type ActiveObject = (WorldEntity, Option<CreatureSpline>);

/// Calls are told apart by their timestamps. Two calls can share one, and a queued call can carry
/// an older one than the call before it. Calls that share one count as one call, which only reads
/// more: the units they wrote stay in `touched`, and what `forget` dropped stays dropped.
#[derive(Default)]
struct Held {
    cells: HashMap<CellKey, HeldCell>,
    active: BTreeMap<u64, (Timestamp, Rc<ActiveObject>)>,
    /// The cell and slot of each held unit.
    at: HashMap<u64, (CellKey, usize)>,
    /// The last call that wrote, and every unit it wrote: whether a held cell had the unit before
    /// the write, or can have it now.
    call: Option<Timestamp>,
    touched: HashMap<u64, bool>,
    /// The units of held cells that earlier calls wrote since the last scan. At most one entry for
    /// each unit, and none once the last held cell expires.
    /// Read in GUID order, so that a hash seed never picks the first one.
    unsettled: BTreeSet<u64>,
    forgotten: Option<Timestamp>,
    swept: Option<Timestamp>,
    /// The Host reports the writes that this instance misses.
    host_reports: bool,
}

thread_local! {
    static HELD: RefCell<Held> = RefCell::default();
}

impl Footprint {
    fn of(ctx: &ReducerContext, unit: &WorldEntity, radius: f32) -> Self {
        Self {
            guid: unit.guid,
            x: unit.x,
            y: unit.y,
            radius,
            leg: CreatureSpline::find(ctx, unit.guid)
                .filter(|leg| leg.dur_ms > 0)
                .map(|leg| circle(&leg)),
            open: !may_hide(unit)
                && !crate::spell::auras_on(ctx, unit.guid).any(|aura| aura.veils()),
        }
    }
}

/// Whether anything but range and Auras can decide who sees the unit. Reads its row only.
fn may_hide(unit: &WorldEntity) -> bool {
    unit.has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
        || may_hide_from_viewers(unit)
        || if unit.is_player() {
            unit.gm_invisible || unit.player_flags & GHOST != 0
        } else {
            crate::npc_interaction::serves_spirits(unit)
        }
}

/// The unit moves on straight lines between the points of its leg.
fn circle(leg: &CreatureSpline) -> (f32, f32, f32) {
    let points = || {
        [(leg.sx, leg.sy), (leg.dx, leg.dy)].into_iter().chain(
            leg.path
                .iter()
                .flat_map(|path| path.points.iter().map(|point| (point.x, point.y))),
        )
    };
    let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for (x, y) in points() {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    let (x, y) = (low.0.midpoint(high.0), low.1.midpoint(high.1));
    let reach = points().fold(0f32, |reach, point| {
        reach.max((point.0 - x).hypot(point.1 - y))
    });
    (x, y, reach)
}

fn cell_of(unit: &WorldEntity) -> CellKey {
    (unit.map_id, unit.instance_id, unit.cell)
}

/// Without a direction, because a queued call or a clock step can put `now` before `then`.
fn within(now: Timestamp, then: Timestamp, micros: u64) -> bool {
    let [now, then] = [now, then].map(Timestamp::to_micros_since_unix_epoch);
    now.abs_diff(then) < micros
}

impl Held {
    fn touch(&mut self, call: Timestamp, guid: u64, cell: Option<CellKey>) {
        self.sweep(call);
        self.active.remove(&guid);
        if self.call != Some(call) {
            // `drain` would keep the capacity of the largest call.
            let earlier = std::mem::take(&mut self.touched).into_iter();
            self.unsettled
                .extend(earlier.filter(|unit| unit.1).map(|unit| unit.0));
            self.call = Some(call);
        }
        *self.touched.entry(guid).or_default() |=
            self.at.contains_key(&guid) || cell.is_some_and(|cell| self.cells.contains_key(&cell));
    }

    /// The units to read again before a scan. Those the running call wrote stay in the list.
    fn unsettled(&mut self, call: Timestamp) -> BTreeSet<u64> {
        if !self.host_reports {
            self.drop_cells();
        }
        if let Some(forgetting) = self.forgotten {
            // The call that forgets can fail too, so nothing that it reads outlives one scan.
            self.drop_cells();
            self.forgotten = Some(forgetting).filter(|&forgetting| forgetting == call);
        }
        let mut guids = std::mem::take(&mut self.unsettled);
        guids.extend(
            self.touched
                .iter()
                .filter(|unit| *unit.1)
                .map(|unit| unit.0),
        );
        if self.call != Some(call) {
            self.touched.clear();
        }
        guids
    }

    /// The units of a cell, unless it must be read.
    fn cell(&self, now: Timestamp, key: &CellKey) -> Option<&[Footprint]> {
        self.cells
            .get(key)
            .filter(|cell| within(now, cell.read_at, HOLD_MICROS))
            .map(|cell| &cell.units[..])
    }

    fn forget(&mut self, call: Timestamp) {
        self.drop_cells();
        self.forgotten = Some(call);
    }

    fn drop_cells(&mut self) {
        self.cells.clear();
        self.active.clear();
        self.at.clear();
        self.unsettled.clear();
    }

    fn drop_cell(&mut self, key: &CellKey) {
        for unit in self
            .cells
            .remove(key)
            .into_iter()
            .flat_map(|cell| cell.units)
        {
            self.at.remove(&unit.guid);
        }
    }

    fn sweep(&mut self, now: Timestamp) {
        if self
            .swept
            .is_some_and(|then| within(now, then, SWEEP_MICROS))
        {
            return;
        }
        self.swept = Some(now);
        self.active
            .retain(|_, (at, _)| within(now, *at, HOLD_MICROS));
        let expired: Vec<_> = self
            .cells
            .iter()
            .filter(|(_, cell)| !within(now, cell.read_at, HOLD_MICROS))
            .map(|(&key, _)| key)
            .collect();
        expired.iter().for_each(|key| self.drop_cell(key));
        if self.cells.is_empty() {
            self.unsettled.clear();
        }
    }

    fn remove(&mut self, guid: u64) {
        if let Some((key, slot)) = self.at.remove(&guid) {
            let cell = self.cells.get_mut(&key).expect("a held unit has a cell");
            cell.units.swap_remove(slot);
            if let Some(moved) = cell.units.get(slot) {
                self.at.insert(moved.guid, (key, slot));
            }
        }
    }

    fn settle(&mut self, guid: u64, now: Option<(CellKey, Footprint)>) {
        self.remove(guid);
        if let Some((key, unit)) = now {
            if let Some(cell) = self.cells.get_mut(&key) {
                self.at.insert(guid, (key, cell.units.len()));
                cell.units.push(unit);
            }
        }
    }

    fn load(&mut self, key: CellKey, read_at: Timestamp, units: Vec<Footprint>) {
        self.drop_cell(&key);
        for (slot, unit) in units.iter().enumerate() {
            // A unit is in one held cell only.
            self.remove(unit.guid);
            self.at.insert(unit.guid, (key, slot));
        }
        self.cells.insert(key, HeldCell { read_at, units });
        // These rows can be the writes of a call that fails.
        self.touched.values_mut().for_each(|near| *near = true);
    }

    fn body(&self, now: Timestamp, viewer: &AoiViewer) -> Option<&Footprint> {
        if !self.host_reports
            || self.forgotten.is_some()
            || self.touched.contains_key(&viewer.guid)
            || self.unsettled.contains(&viewer.guid)
        {
            return None;
        }
        let &(key, slot) = self.at.get(&viewer.guid)?;
        if (key.0, key.1) != (viewer.map_id, viewer.instance_id) {
            return None;
        }
        self.cell(now, &key)?
            .get(slot)
            .filter(|body| body.leg.is_none() && body.open)
    }

    fn active_object(
        &mut self,
        now: Timestamp,
        guid: u64,
        load: impl FnOnce() -> Option<ActiveObject>,
    ) -> Option<Rc<ActiveObject>> {
        if !self.host_reports
            || self.forgotten == Some(now)
            || (self.call == Some(now) && self.touched.contains_key(&guid))
        {
            return load().map(Rc::new);
        }
        if let Some((last, rows)) = self.active.get_mut(&guid) {
            *last = now;
            return Some(rows.clone());
        }
        let rows = Rc::new(load()?);
        self.active.insert(guid, (now, rows.clone()));
        Some(rows)
    }
}

/// Keep the leg between writes, sampling it again at the time of each pass.
pub(crate) fn active_object(ctx: &ReducerContext, guid: u64) -> Option<Rc<ActiveObject>> {
    let load = || {
        let unit = ctx.db.game_world_entity().guid().find(guid)?;
        let leg = CreatureSpline::find(ctx, guid);
        Some((unit, leg))
    };
    let held = HELD.with_borrow_mut(|rows| rows.active_object(ctx.timestamp, guid, load));
    #[cfg(feature = "conformance_test_fixture")]
    {
        let encode = |rows: &ActiveObject| spacetimedb::sats::bsatn::to_vec(rows).unwrap();
        assert_eq!(held.as_deref().map(encode), load().as_ref().map(encode));
    }
    held
}

/// The shortest sight radius applies even to a flyer with no Grant.
pub(super) fn body_in_range(now: Timestamp, viewer: &AoiViewer, at: Position) -> bool {
    HELD.with_borrow(|held| {
        held.body(now, viewer).is_some_and(|body| {
            within_range(body.x - at.x, body.y - at.y, DEFAULT_VISIBILITY_RADIUS)
        })
    })
}

/// Every write to the row, the leg or the Auras of a unit names it here.
pub(crate) fn touched(ctx: &ReducerContext, guid: u64, unit: Option<&WorldEntity>) {
    HELD.with_borrow_mut(|held| held.touch(ctx.timestamp, guid, unit.map(cell_of)));
}

/// For a change that names no unit, such as an import.
pub(crate) fn forget(ctx: &ReducerContext) {
    grants::forget(ctx.timestamp);
    crate::combat::reach::forget_displays(ctx.timestamp);
    crate::hunter_trap::forget_visibility(ctx.timestamp);
    HELD.with_borrow_mut(|held| held.forget(ctx.timestamp));
}

/// For [`crate::outside_writes::lyracore_forget`] only: a scan holds cells once this has run.
pub(crate) fn start_over() {
    grants::start_over();
    HELD.set(Held {
        host_reports: true,
        ..Held::default()
    });
}

/// Whether the Native Host reports the writes that this instance misses.
pub(crate) fn host_reports() -> bool {
    HELD.with_borrow(|held| held.host_reports)
}

fn read(ctx: &ReducerContext, guid: u64) -> Option<(CellKey, Footprint)> {
    let unit = ctx.db.game_world_entity().guid().find(guid)?;
    // The scan reads the rows of the few units with a sight range of their own.
    (unit.visibility_milliyards == 0).then(|| {
        (
            cell_of(&unit),
            Footprint::of(ctx, &unit, bounding_radius(ctx, &unit)),
        )
    })
}

/// Every unit in the cells, without those that have a sight range of their own.
pub(super) fn units_in(
    ctx: &ReducerContext,
    ranges: impl Iterator<Item = (u32, u64, RangeInclusive<i64>)>,
) -> Vec<Footprint> {
    let now = ctx.timestamp;
    for guid in HELD.with_borrow_mut(|held| held.unsettled(now)) {
        let unit = read(ctx, guid);
        HELD.with_borrow_mut(|held| held.settle(guid, unit));
    }
    let mut found = Vec::new();
    let mut radii = HashMap::new();
    for (map, instance, cells) in ranges {
        let mut missing: BTreeMap<i64, Vec<Footprint>> = BTreeMap::new();
        HELD.with_borrow(|held| {
            for cell in cells {
                match held.cell(now, &(map, instance, cell)) {
                    Some(units) => found.extend_from_slice(units),
                    None => {
                        missing.insert(cell, Vec::new());
                    }
                }
            }
        });
        let (Some(&first), Some(&last)) = (missing.keys().min(), missing.keys().max()) else {
            continue;
        };
        for unit in ctx
            .db
            .game_world_entity()
            .by_cell()
            .filter((map, instance, first..=last))
            .filter(|unit| unit.visibility_milliyards == 0)
        {
            if let Some(units) = missing.get_mut(&unit.cell) {
                // model_extents uses separate display tables for Characters and creatures.
                let model = (unit.is_player(), unit.display_id, unit.scale_x.to_bits());
                let radius = radii
                    .entry(model)
                    .or_insert_with(|| bounding_radius(ctx, &unit));
                units.push(Footprint::of(ctx, &unit, *radius));
            }
        }
        HELD.with_borrow_mut(|held| {
            held.sweep(now);
            for (cell, units) in missing {
                found.extend_from_slice(&units);
                held.load((map, instance, cell), now, units);
            }
        });
    }
    found
}

impl Sight {
    /// The answer of [`Self::sees`]; `None` when it needs the rows of the unit.
    pub(super) fn of_footprint(&self, unit: &Footprint, held: bool) -> Option<bool> {
        if self.viewer.player_flags & GHOST != 0 {
            return None;
        }
        let distance = if self.viewer.is_flying() {
            flight_range(true, held, 0.)
        } else {
            creature_range(self.viewer.map_id, 0, held)
        };
        let near = distance + self.radius;
        let (dx, dy) = (self.eye.x - unit.x, self.eye.y - unit.y);
        let inside = within_range(dx, dy, near) || within_range(dx, dy, near + unit.radius);
        if let Some((x, y, reach)) = unit.leg {
            // The live position is on the leg, or the stored one when the leg does not move it.
            let distance = (self.eye.x - x).hypot(self.eye.y - y);
            let limit = near + unit.radius;
            let same = if inside {
                distance + reach < limit - 0.1
            } else {
                distance - reach > limit + 0.1
            };
            if !same {
                return None;
            }
        }
        match (inside, unit.open) {
            (false, _) => Some(false),
            (true, true) => Some(true),
            (true, false) => None,
        }
    }
}

/// For tests that edit unit rows by SQL on a Host that does not report it.
#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_forget_sight(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::rest::forget_taverns(ctx);
    crate::spell::movement::forget(ctx);
    forget(ctx);
    Ok(())
}

/// Writes a unit between two scans of a viewer in one call, which then fails if `fail`. The audit
/// checks both scans, and the first scan of a later call.
#[cfg(feature = "conformance_test_fixture")]
#[spacetimedb::reducer]
pub fn debug_write_between_scans(
    ctx: &ReducerContext,
    viewer_guid: u64,
    unit_guid: u64,
    write: String,
    hold_first: bool,
    fail: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let viewer = ctx.db.game_aoi_viewer().guid().find(viewer_guid);
    let viewer = viewer.ok_or("no such viewer")?;
    let unit = ctx.db.game_world_entity().guid().find(unit_guid);
    let mut unit = unit.ok_or("no such unit")?;
    if hold_first {
        refresh_viewer(ctx, &viewer);
    }
    const FAR_YD: f32 = 90.;
    match write.as_str() {
        "move" => {
            let (x, y, z) = (unit.x + FAR_YD, unit.y, unit.z);
            unit.place(x, y, z, crate::world::MoveClock::Unchanged)
                .unexplored();
            unit.update(ctx);
        }
        "delete" => {
            WorldEntity::delete(ctx, unit_guid);
        }
        "leg" => {
            let leg = ctx.db.game_creature_spline().guid().find(unit_guid);
            let mut leg = leg.ok_or("the unit has no leg")?;
            leg.sx += FAR_YD;
            leg.dx += FAR_YD;
            leg.replace(ctx);
        }
        "veil" => {
            use crate::spell::tables::game_aura;
            let aura = ctx.db.game_aura().iter().find(|aura| aura.veils());
            // Stealth also writes the unit row; the ghost Aura writes only its own.
            crate::Aura {
                id: 0,
                target_guid: unit_guid,
                spell_id: crate::npc_interaction::CREATURE_GHOST_AURA,
                eff_kind: lyracore_shared::spell::taxonomy::A_FLAG,
                eff_p1: 0,
                ..aura.ok_or("no Aura veils a unit")?
            }
            .insert(ctx);
        }
        "unveil" => {
            let auras: Vec<_> = crate::spell::auras_on(ctx, unit_guid).collect();
            for aura in auras.into_iter().filter(|aura| aura.veils()) {
                crate::Aura::delete(ctx, aura.id);
            }
        }
        _ => return Err(format!("unknown write {write}")),
    }
    refresh_viewer(ctx, &viewer);
    if fail {
        return Err("failed as asked".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: CellKey = (0, 0, 1);
    const AWAY: CellKey = (0, 0, 2);

    fn at(x: f32) -> Footprint {
        Footprint {
            guid: 7,
            x,
            y: 0.,
            radius: 0.4,
            leg: None,
            open: true,
        }
    }

    fn call(number: i64) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(number)
    }

    fn holding() -> Held {
        let mut held = Held {
            host_reports: true,
            ..Held::default()
        };
        held.load(HOME, call(0), vec![at(0.)]);
        held.load(AWAY, call(0), Vec::new());
        held
    }

    #[test]
    fn an_active_objects_wake_cells_follow_a_write_and_its_rollback() {
        let mut held = holding();
        let read = |held: &mut Held, time, instance| {
            let load = || Some((WorldEntity::blank(7, 0, instance, [0.; 4]), None));
            held.active_object(call(time), 7, load)
                .unwrap()
                .0
                .instance_id
        };
        let mut unreported = Held::default();
        assert_eq!(read(&mut unreported, 1, 1), 1);
        assert_eq!(read(&mut unreported, 2, 2), 2);
        assert_eq!(read(&mut held, 1, 1), 1);
        assert!(held.active.contains_key(&7));
        held.touch(call(2), 7, None);
        assert_eq!(read(&mut held, 2, 2), 2);
        assert_eq!(read(&mut held, 3, 1), 1);
        held.touch(call(4), 7, Some(AWAY));
        assert_eq!(read(&mut held, 5, 3), 3);
        held.forget(call(6));
        assert_eq!(read(&mut held, 6, 4), 4);
        assert_eq!(read(&mut held, 7, 3), 3);
    }

    fn camera(guid: u64) -> AoiViewer {
        AoiViewer {
            guid,
            map_id: 0,
            instance_id: 0,
            cell: HOME.2,
            is_ghost: false,
            remote: false,
            focus: 0,
        }
    }

    #[test]
    fn a_viewers_body_proves_sight_only_inside_the_circle_and_until_it_moves() {
        let viewer = camera(7);
        let sees = |x, y| {
            body_in_range(
                call(1),
                &viewer,
                Position {
                    x,
                    y,
                    z: 0.,
                    orientation: 0.,
                },
            )
        };
        let previous = HELD.replace(holding());
        assert!(sees(99.99, 0.));
        assert!(!sees(60., 80.));
        assert!(!sees(80., 80.));
        HELD.with_borrow_mut(|held| held.touch(call(1), 7, Some(AWAY)));
        assert!(!sees(0., 0.));
        HELD.set(previous);
    }

    #[test]
    fn a_viewer_keeps_its_own_position_when_a_neighbour_leaves() {
        let mut held = holding();
        let viewer = camera(8);
        let mut body = Footprint { guid: 8, ..at(42.) };
        held.settle(8, Some((HOME, body)));
        held.remove(7);
        assert_eq!(held.body(call(1), &viewer), Some(&body));
        body.leg = Some((0., 0., 80.));
        held.settle(8, Some((HOME, body)));
        assert_eq!(held.body(call(1), &viewer), None);
    }

    #[test]
    fn a_later_call_reads_what_an_earlier_one_wrote_and_scanned() {
        let mut held = holding();
        held.touch(call(1), 7, Some(AWAY));
        assert_eq!(held.unsettled(call(1)), [7].into());
        held.settle(7, Some((AWAY, at(90.))));
        assert_eq!(held.unsettled(call(2)), [7].into());
        held.settle(7, Some((HOME, at(0.))));
        assert_eq!(held.cell(call(2), &HOME), Some(&[at(0.)][..]));
        assert_eq!(held.cell(call(2), &AWAY), Some(&[][..]));
        assert!(held.unsettled(call(3)).is_empty());
    }

    #[test]
    fn writes_of_many_calls_wait_for_the_next_scan() {
        let mut held = holding();
        held.touch(call(1), 7, None);
        held.touch(call(2), 8, Some(AWAY));
        held.touch(call(3), 9, Some((0, 0, 3)));
        assert_eq!(held.unsettled(call(4)), [7, 8].into());
    }

    #[test]
    fn a_unit_that_left_every_held_cell_can_come_back() {
        let mut held = holding();
        held.touch(call(1), 7, Some((0, 0, 3)));
        assert_eq!(held.unsettled(call(1)), [7].into());
        held.settle(7, Some(((0, 0, 3), at(500.))));
        assert!(held.at.is_empty());
        assert_eq!(held.unsettled(call(2)), [7].into());
    }

    #[test]
    fn half_an_hour_of_writes_without_a_scan_keeps_one_entry_per_unit_and_then_none() {
        const TICK_MICROS: i64 = 500_000;
        let mut held = holding();
        for tick in 1..3_600 {
            for guid in 7..57 {
                held.touch(call(tick * TICK_MICROS), guid, Some(HOME));
            }
            assert!(held.unsettled.len() <= 50 && held.touched.len() <= 50);
        }
        assert!(held.cells.is_empty() && held.at.is_empty() && held.unsettled.is_empty());
    }

    #[test]
    fn calls_that_share_a_timestamp_trust_nothing_of_each_other() {
        let mut held = holding();
        // The first call writes, scans and fails.
        held.touch(call(1), 7, Some(AWAY));
        held.settle(7, Some((AWAY, at(90.))));
        assert_eq!(held.unsettled(call(1)), [7].into());

        // The first call forgets, reads its own rows and fails.
        held.forget(call(2));
        held.unsettled(call(2));
        held.load(HOME, call(2), vec![at(90.)]);
        held.unsettled(call(2));
        assert_eq!(held.cell(call(2), &HOME), None);
        held.load(HOME, call(2), vec![at(0.)]);
        // So can the second. The next call, with an older timestamp, still starts with nothing.
        held.unsettled(call(1));
        assert_eq!(held.cell(call(1), &HOME), None);
        held.load(HOME, call(1), vec![at(0.)]);
        held.unsettled(call(3));
        assert!(held.cell(call(3), &HOME).is_some());
    }

    #[test]
    fn holds_nothing_until_the_host_calls_and_nothing_from_before_a_later_call() {
        let held_after_a_scan = |scan: i64| {
            HELD.with_borrow_mut(|held| {
                held.unsettled(call(scan));
                let before = held.cell(call(scan), &HOME).is_some();
                held.load(HOME, call(scan), vec![at(0.)]);
                before
            })
        };
        HELD.take();
        assert!(!host_reports());
        assert!(!held_after_a_scan(1));
        assert!(!held_after_a_scan(2));
        for scan in [3, 5] {
            crate::outside_writes::lyracore_forget();
            assert!(host_reports());
            assert!(!held_after_a_scan(scan));
            assert!(held_after_a_scan(scan + 1));
        }
    }

    #[test]
    fn a_cell_expires_after_a_clock_step_in_either_direction() {
        let held = holding();
        let hold = HOLD_MICROS as i64;
        assert!(held.cell(call(hold - 1), &HOME).is_some());
        assert!(held.cell(call(1 - hold), &HOME).is_some());
        assert_eq!(held.cell(call(hold), &HOME), None);
        assert_eq!(held.cell(call(-hold), &HOME), None);
    }
}
