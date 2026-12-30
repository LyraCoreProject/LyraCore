//! Unit and leg data for viewer scans, held in Module memory between calls.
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
use std::collections::{BTreeSet, HashMap};

use rustc_hash::{FxHashMap, FxHashSet};
use spacetimedb::Timestamp;

use super::blocks::{block_of, covering, BlockKey, Cells};
use super::*;
use crate::creatures::tick::CreatureSpline;

/// A held block is read again after this long, so that blocks without players leave the memory.
const HOLD_MICROS: u64 = 60_000_000;
const SWEEP_MICROS: u64 = 1_000_000;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Footprint {
    pub(super) guid: u64,
    pub(super) x: f32,
    pub(super) y: f32,
    /// Of the body. For a `far` unit, how far it is seen.
    pub(super) radius: f32,
    /// A circle around the whole leg.
    pub(super) leg: Option<(f32, f32, f32)>,
    /// Range alone decides who sees the unit, apart from ghosts.
    pub(super) open: bool,
    /// The cell in its block, as [`block_of`] numbers it.
    pub(super) cell: u8,
    /// The unit has a sight range of its own.
    pub(super) far: bool,
}

impl Footprint {
    /// Whether the viewers around `before` can tell from its new place alone who sees the unit.
    pub(super) fn only_walked_from(self, before: Self) -> bool {
        let there = Self {
            x: self.x,
            y: self.y,
            cell: self.cell,
            ..before
        };
        self == there && self.open && !self.far
    }
}

/// The id of the block that holds the `far` units of an Instance, wherever they stand.
const FAR: i64 = i64::MIN;

/// The units of neighbouring cells lie next to each other, because every move scans them.
struct Block {
    read_at: Timestamp,
    /// The cells that were read. The first scan of a new area reads no more than it covers.
    cells: Cells,
    units: Vec<Footprint>,
    /// The cell of each unit. A scan reads these first, and then the units of its cells only.
    cell_of: Vec<u8>,
    /// The scan that found each unit changed, or [`passes::TESTED`].
    changed: Vec<u32>,
}

impl Block {
    fn push(&mut self, unit: Footprint) -> usize {
        self.units.push(unit);
        self.cell_of.push(unit.cell);
        self.changed.push(passes::now());
        self.units.len() - 1
    }

    fn units_in(&self, cells: Cells) -> impl Iterator<Item = (&Footprint, u32)> {
        let units = self.units.iter().zip(&self.changed);
        let units = self.cell_of.iter().zip(units);
        units
            .filter(move |(cell, _)| cells.hold(**cell))
            .map(|(_, (unit, changed))| (unit, *changed))
    }
}

#[derive(Default)]
struct Touch {
    /// A held block had the unit before the write, or can have it now.
    near: bool,
    /// A scan has read the unit since the write.
    read: bool,
}

/// Calls are told apart by their timestamps. Two calls can share one, and a queued call can carry
/// an older one than the call before it. Calls that share one count as one call, which only reads
/// more: the units they wrote stay in `touched`, and what `forget` dropped stays dropped.
#[derive(Default)]
struct Held {
    blocks: FxHashMap<BlockKey, Block>,
    /// The block and slot of each held unit.
    at: FxHashMap<u64, (BlockKey, usize)>,
    /// The last call that wrote, and every unit it wrote.
    call: Option<Timestamp>,
    touched: FxHashMap<u64, Touch>,
    /// The Instances where a unit wider than [`passes::WIDE_YD`] was held.
    wide: FxHashSet<(u32, u64)>,
    /// The units of held blocks that earlier calls wrote since the last scan. At most one entry for
    /// each unit, and none once the last held block expires.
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
            open: !crate::compact::body::hides(unit)
                && !crate::spell::auras_on(ctx, unit.guid).any(|aura| aura.veils()),
            cell: block_of(unit.map_id, unit.instance_id, unit.cell).1,
            far: false,
        }
    }

    fn far(unit: &WorldEntity) -> Self {
        Self {
            guid: unit.guid,
            x: unit.x,
            y: unit.y,
            radius: creature_range(unit.map_id, unit.visibility_milliyards, true),
            leg: None,
            open: false,
            cell: 0,
            far: true,
        }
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

fn block_of_unit(unit: &WorldEntity) -> BlockKey {
    if unit.visibility_milliyards != 0 {
        return (unit.map_id, unit.instance_id, FAR);
    }
    block_of(unit.map_id, unit.instance_id, unit.cell).0
}

/// Without a direction, because a queued call or a clock step can put `now` before `then`.
fn within(now: Timestamp, then: Timestamp, micros: u64) -> bool {
    let [now, then] = [now, then].map(Timestamp::to_micros_since_unix_epoch);
    now.abs_diff(then) < micros
}

impl Held {
    fn touch(&mut self, call: Timestamp, guid: u64, block: Option<BlockKey>) {
        self.sweep(call);
        if self.call != Some(call) {
            // `drain` would keep the capacity of the largest call.
            let earlier = std::mem::take(&mut self.touched).into_iter();
            self.unsettled
                .extend(earlier.filter(|unit| unit.1.near).map(|unit| unit.0));
            self.call = Some(call);
        }
        let near = self.at.contains_key(&guid)
            || block.is_some_and(|block| self.blocks.contains_key(&block));
        let touch = self.touched.entry(guid).or_default();
        touch.near |= near;
        touch.read = false;
    }

    /// The units to read again before a scan. Those the running call wrote stay in the list.
    fn unsettled(&mut self, call: Timestamp) -> BTreeSet<u64> {
        if !self.host_reports {
            self.drop_blocks();
        }
        if let Some(forgetting) = self.forgotten {
            // The call that forgets can fail too, so nothing that it reads outlives one scan.
            self.drop_blocks();
            self.forgotten = Some(forgetting).filter(|&forgetting| forgetting == call);
        }
        let mut guids = std::mem::take(&mut self.unsettled);
        guids.extend(
            self.touched
                .iter()
                .filter(|unit| unit.1.near)
                .map(|unit| unit.0),
        );
        if self.call != Some(call) {
            self.touched.clear();
        }
        guids
    }

    /// A block, unless it must be read again.
    fn block(&self, now: Timestamp, key: &BlockKey) -> Option<&Block> {
        let block = self.blocks.get(key)?;
        within(now, block.read_at, HOLD_MICROS).then_some(block)
    }

    fn forget(&mut self, call: Timestamp) {
        self.drop_blocks();
        self.forgotten = Some(call);
    }

    fn drop_blocks(&mut self) {
        self.blocks.clear();
        self.at.clear();
        self.unsettled.clear();
        self.wide.clear();
    }

    fn drop_block(&mut self, key: &BlockKey) {
        for unit in self
            .blocks
            .remove(key)
            .into_iter()
            .flat_map(|block| block.units)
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
        let expired: Vec<_> = self
            .blocks
            .iter()
            .filter(|(_, block)| !within(now, block.read_at, HOLD_MICROS))
            .map(|(&key, _)| key)
            .collect();
        expired.iter().for_each(|key| self.drop_block(key));
        if self.blocks.is_empty() {
            self.unsettled.clear();
        }
    }

    fn remove(&mut self, guid: u64) {
        if let Some((key, slot)) = self.at.remove(&guid) {
            let block = self.blocks.get_mut(&key).expect("a held unit has a block");
            block.units.swap_remove(slot);
            block.cell_of.swap_remove(slot);
            block.changed.swap_remove(slot);
            if let Some(moved) = block.units.get(slot) {
                self.at.insert(moved.guid, (key, slot));
            }
        }
    }

    fn note_width(&mut self, key: BlockKey, unit: &Footprint) {
        if unit.radius > passes::WIDE_YD && !unit.far {
            self.wide.insert((key.0, key.1));
        }
    }

    fn settle(&mut self, guid: u64, now: Option<(BlockKey, Footprint)>) {
        if let Some(touch) = self.touched.get_mut(&guid) {
            touch.read = true;
        }
        if let Some((key, unit)) = &now {
            self.note_width(*key, unit);
        }
        let at = self.at.get(&guid).copied();
        if let (Some((held, slot)), Some((key, unit))) = (at, now) {
            let block = self.blocks.get_mut(&held).expect("a held unit has a block");
            if held == key && block.cells.hold(unit.cell) {
                if block.units[slot] != unit {
                    block.units[slot] = unit;
                    block.cell_of[slot] = unit.cell;
                    block.changed[slot] = passes::now();
                }
                return;
            }
        }
        self.remove(guid);
        if let Some((key, unit)) = now {
            let block = self.blocks.get_mut(&key);
            if let Some(block) = block.filter(|block| block.cells.hold(unit.cell)) {
                self.at.insert(guid, (key, block.push(unit)));
            }
        }
    }

    fn load(&mut self, key: BlockKey, now: Timestamp, cells: Cells, units: Vec<Footprint>) {
        if self.block(now, &key).is_none() {
            self.drop_block(&key);
        }
        // A unit is in one held block only.
        for unit in &units {
            self.remove(unit.guid);
            self.note_width(key, unit);
            if let Some(touch) = self.touched.get_mut(&unit.guid) {
                touch.read = true;
            }
        }
        let block = self.blocks.entry(key).or_insert_with(|| Block {
            read_at: now,
            cells: Cells::default(),
            units: Vec::new(),
            cell_of: Vec::new(),
            changed: Vec::new(),
        });
        block.cells = block.cells.with(cells);
        for unit in units {
            self.at.insert(unit.guid, (key, block.push(unit)));
        }
        // These rows can be the writes of a call that fails.
        self.touched
            .values_mut()
            .for_each(|touch| touch.near = true);
    }

    fn set_changed(&mut self, guid: u64, changed: u32) {
        if let Some((key, slot)) = self.at.get(&guid) {
            let block = self.blocks.get_mut(key).expect("a held unit has a block");
            block.changed[*slot] = changed;
        }
    }

    /// A pass of this call tested the unit, as it was at the scan `at`, against every viewer.
    fn tested(&mut self, call: Timestamp, guid: u64, at: u32) {
        let as_held = !self.unsettled.contains(&guid)
            && self
                .touched
                .get(&guid)
                .is_none_or(|touch| touch.read && self.call == Some(call));
        let changed = if as_held && at == passes::now() {
            passes::TESTED
        } else {
            passes::tick()
        };
        self.set_changed(guid, changed);
    }

    fn unit(&self, guid: u64) -> Option<(Footprint, u32)> {
        let (key, slot) = self.at.get(&guid)?;
        let block = self.blocks.get(key)?;
        Some((block.units[*slot], block.changed[*slot]))
    }

    fn body(&self, now: Timestamp, viewer: &AoiViewer) -> Option<&Footprint> {
        if !self.host_reports
            || self.forgotten.is_some()
            || self.touched.contains_key(&viewer.guid)
            || self.unsettled.contains(&viewer.guid)
        {
            return None;
        }
        // The camera is mostly at the body. A scan has read its block before, so a search there
        // is cheaper than the way through `at`, except in a crowd.
        let key = block_of(viewer.map_id, viewer.instance_id, viewer.cell).0;
        let units = &self.block(now, &key)?.units;
        let body = if units.len() <= 32 {
            units.iter().find(|body| body.guid == viewer.guid)
        } else {
            let at = self.at.get(&viewer.guid).filter(|at| at.0 == key);
            at.map(|at| &units[at.1])
        };
        body.filter(|body| body.leg.is_none() && body.open)
    }
}

/// The way from a point to the body of a viewer, and the radius of the body, if both are known.
pub(super) fn body_offset(
    now: Timestamp,
    viewer: &AoiViewer,
    at: Position,
) -> Option<(f32, f32, f32)> {
    HELD.with_borrow(|held| {
        let body = held.body(now, viewer)?;
        Some((body.x - at.x, body.y - at.y, body.radius))
    })
}

/// See [`Held::tested`].
pub(super) fn tested(ctx: &ReducerContext, guid: u64, at: u32) {
    HELD.with_borrow_mut(|held| held.tested(ctx.timestamp, guid, at));
}

/// The Grants of the unit went without a pass, so every pair with it is open again.
pub(super) fn untested(guid: u64) {
    HELD.with_borrow_mut(|held| held.set_changed(guid, passes::tick()));
}

/// A unit as the last scan left it, and the scan that found it changed.
pub(super) fn unit(guid: u64) -> Option<(Footprint, u32)> {
    HELD.with_borrow(|held| held.unit(guid))
}

pub(super) fn has_wide_units(place: (u32, u64)) -> bool {
    HELD.with_borrow(|held| held.wide.contains(&place))
}

/// Every write to the row, the leg or the Auras of a unit names it here.
pub(crate) fn touched(ctx: &ReducerContext, guid: u64, unit: Option<&WorldEntity>) {
    if crate::compact::follows() {
        return;
    }
    HELD.with_borrow_mut(|held| held.touch(ctx.timestamp, guid, unit.map(block_of_unit)));
}

/// For a change that names no unit, such as an import.
pub(crate) fn forget(ctx: &ReducerContext) {
    crate::compact::start_over();
    grants::forget(ctx.timestamp);
    objects::forget(ctx.timestamp);
    crate::combat::reach::forget_displays(ctx.timestamp);
    crate::hunter_trap::forget_visibility(ctx.timestamp);
    HELD.with_borrow_mut(|held| held.forget(ctx.timestamp));
}

/// For [`crate::outside_writes::lyracore_forget`] only: a scan holds blocks once this has run.
pub(crate) fn start_over() {
    grants::start_over();
    objects::start_over();
    HELD.set(Held {
        host_reports: true,
        ..Held::default()
    });
}

/// Whether the Native Host reports the writes that this instance misses.
pub(crate) fn host_reports() -> bool {
    HELD.with_borrow(|held| held.host_reports)
}

fn read(ctx: &ReducerContext, guid: u64) -> Option<(BlockKey, Footprint)> {
    let unit = crate::pass::unit(ctx, guid)?;
    let footprint = if unit.visibility_milliyards != 0 {
        Footprint::far(&unit)
    } else {
        Footprint::of(ctx, &unit, bounding_radius(ctx, &unit))
    };
    Some((block_of_unit(&unit), footprint))
}

/// Visits the units in the cells and the `far` units, each with the scan that found it changed.
pub(super) fn units_in(
    ctx: &ReducerContext,
    ranges: impl Iterator<Item = (u32, u64, RangeInclusive<i64>)>,
    (map, instance): (u32, u64),
    mut visit: impl FnMut(&Footprint, u32),
) {
    let now = ctx.timestamp;
    let scan = passes::tick();
    for guid in HELD.with_borrow_mut(|held| held.unsettled(now)) {
        let unit = read(ctx, guid);
        HELD.with_borrow_mut(|held| held.settle(guid, unit));
    }
    let mut blocks = covering(ranges);
    blocks.push(((map, instance, FAR), Cells::one(0)));
    let mut unknown = Vec::new();
    HELD.with_borrow(|held| {
        // Every block first, so that the processor waits for all of them at the same time.
        let known = blocks.iter().map(|(key, _)| held.block(now, key));
        for (block, &(key, covered)) in known.collect::<Vec<_>>().into_iter().zip(&blocks) {
            let mut missing = covered;
            if let Some(block) = block {
                block
                    .units_in(covered)
                    .for_each(|(unit, changed)| visit(unit, changed));
                missing = covered.without(block.cells);
            }
            if missing != Cells::default() {
                unknown.push((key, missing));
            }
        }
    });
    let mut radii = HashMap::new();
    for (key, cells) in unknown {
        let units = read_block(ctx, key, cells, &mut radii);
        units.iter().for_each(|unit| visit(unit, scan));
        HELD.with_borrow_mut(|held| {
            held.sweep(now);
            held.load(key, now, cells, units);
        });
    }
}

type Radii = HashMap<(bool, u32, u32), f32>;

fn read_block(
    ctx: &ReducerContext,
    (map, instance, block): BlockKey,
    cells: Cells,
    radii: &mut Radii,
) -> Vec<Footprint> {
    let units = ctx.db.game_world_entity();
    if block == FAR {
        let far = units.by_visibility().filter((map, instance, 1u32..));
        return far.shared().map(|unit| Footprint::far(&unit)).collect();
    }
    let number = |unit: &WorldEntity| block_of(map, instance, unit.cell).1;
    cells
        .ranges(block)
        .flat_map(|cells| units.by_cell().filter((map, instance, cells)).shared())
        .filter(|unit| unit.visibility_milliyards == 0 && cells.hold(number(unit)))
        .map(|unit| {
            // model_extents uses separate display tables for Characters and creatures.
            let model = (unit.is_player(), unit.display_id, unit.scale_x.to_bits());
            let radius = radii.entry(model);
            let radius = radius.or_insert_with(|| bounding_radius(ctx, &unit));
            Footprint::of(ctx, &unit, *radius)
        })
        .collect()
}

impl Sight {
    /// The answer of [`Self::sees`]; `None` when it needs the rows of the unit.
    pub(super) fn of_footprint(&self, unit: &Footprint, held: bool) -> Option<bool> {
        if self.viewer.player_flags & GHOST != 0 {
            return None;
        }
        let (dx, dy) = (self.eye.x - unit.x, self.eye.y - unit.y);
        if unit.far {
            let away = dx.abs().max(dy.abs()) > unit.radius + 2. * GRID_CELL_SIZE;
            return away.then_some(false);
        }
        let distance = if self.viewer.is_flying() {
            flight_range(true, held, 0.)
        } else {
            creature_range(self.viewer.map_id, 0, held)
        };
        let near = distance + self.radius;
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

    const HOME: BlockKey = (0, 0, 1);
    const AWAY: BlockKey = (0, 0, 2);

    fn at(x: f32) -> Footprint {
        Footprint {
            guid: 7,
            x,
            y: 0.,
            radius: 0.4,
            leg: None,
            open: true,
            cell: 0,
            far: false,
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
        held.load(HOME, call(0), Cells::ALL, vec![at(0.)]);
        held.load(AWAY, call(0), Cells::ALL, Vec::new());
        held
    }

    fn camera(guid: u64) -> AoiViewer {
        AoiViewer {
            guid,
            map_id: 0,
            instance_id: 0,
            // The first cell of `HOME`.
            cell: grid_cell_id(0, 4),
            is_ghost: false,
            remote: false,
            focus: 0,
        }
    }

    #[test]
    fn the_way_to_a_viewers_body_is_known_until_it_moves() {
        let viewer = camera(7);
        let point = Position {
            x: 60.,
            y: 80.,
            z: 0.,
            orientation: 0.,
        };
        let previous = HELD.replace(holding());
        let radius = at(0.).radius;
        let offset = body_offset(call(1), &viewer, point);
        assert_eq!(offset, Some((-60., -80., radius)));
        HELD.with_borrow_mut(|held| held.touch(call(1), 7, Some(AWAY)));
        assert_eq!(body_offset(call(1), &viewer, point), None);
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
        assert_eq!(held.block(call(2), &HOME).unwrap().units, [at(0.)]);
        assert!(held.block(call(2), &AWAY).unwrap().units.is_empty());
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
    fn a_unit_that_left_every_held_block_can_come_back() {
        let mut held = holding();
        held.touch(call(1), 7, Some((0, 0, 3)));
        assert_eq!(held.unsettled(call(1)), [7].into());
        held.settle(7, Some(((0, 0, 3), at(500.))));
        assert!(held.at.is_empty());
        assert_eq!(held.unsettled(call(2)), [7].into());
    }

    #[test]
    fn a_unit_that_walks_into_an_unread_cell_is_read_with_that_cell() {
        let mut held = Held::default();
        let [home, next] = [0, 1].map(Cells::one);
        held.load(HOME, call(0), home, vec![at(0.)]);
        let walked = Footprint { cell: 1, ..at(50.) };
        held.settle(7, Some((HOME, walked)));
        let block = held.block(call(1), &HOME).unwrap();
        assert!(block.units.is_empty() && block.cells == home);
        held.load(HOME, call(1), next, vec![walked]);
        let block = held.block(call(1), &HOME).unwrap();
        assert!(block.units == [walked] && block.cells == home.with(next));
    }

    #[test]
    fn a_unit_counts_as_tested_until_its_rows_change() {
        let mut held = holding();
        let changed = |held: &Held| held.unit(7).unwrap().1;
        held.tested(call(1), 7, passes::now());
        assert_eq!(changed(&held), passes::TESTED);
        // The same rows once more, as after a write that a scan does not ask about.
        held.touch(call(1), 7, Some(HOME));
        held.settle(7, Some((HOME, at(0.))));
        assert_eq!(changed(&held), passes::TESTED);
        let scan = passes::tick();
        held.settle(7, Some((HOME, at(5.))));
        assert_eq!(changed(&held), scan);
    }

    #[test]
    fn a_pass_of_a_unit_that_no_scan_read_again_settles_nothing() {
        let mut held = holding();
        held.touch(call(1), 7, Some(HOME));
        let before = passes::now();
        held.tested(call(1), 7, before);
        assert!(held.unit(7).unwrap().1 > before);
        // Neither does one in which another pass ran, nor one after a call that can have failed.
        held.settle(7, Some((HOME, at(0.))));
        let before = passes::now();
        passes::tick();
        held.tested(call(1), 7, before);
        assert!(held.unit(7).unwrap().1 > before);
        let before = passes::now();
        held.tested(call(2), 7, before);
        assert!(held.unit(7).unwrap().1 > before);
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
        assert!(held.blocks.is_empty() && held.at.is_empty() && held.unsettled.is_empty());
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
        held.load(HOME, call(2), Cells::ALL, vec![at(90.)]);
        held.unsettled(call(2));
        assert!(held.block(call(2), &HOME).is_none());
        held.load(HOME, call(2), Cells::ALL, vec![at(0.)]);
        // So can the second. The next call, with an older timestamp, still starts with nothing.
        held.unsettled(call(1));
        assert!(held.block(call(1), &HOME).is_none());
        held.load(HOME, call(1), Cells::ALL, vec![at(0.)]);
        held.unsettled(call(3));
        assert!(held.block(call(3), &HOME).is_some());
    }

    #[test]
    fn holds_nothing_until_the_host_calls_and_nothing_from_before_a_later_call() {
        let held_after_a_scan = |scan: i64| {
            HELD.with_borrow_mut(|held| {
                held.unsettled(call(scan));
                let before = held.block(call(scan), &HOME).is_some();
                held.load(HOME, call(scan), Cells::ALL, vec![at(0.)]);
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
    fn a_block_expires_after_a_clock_step_in_either_direction() {
        let held = holding();
        let hold = HOLD_MICROS as i64;
        assert!(held.block(call(hold - 1), &HOME).is_some());
        assert!(held.block(call(1 - hold), &HOME).is_some());
        assert!(held.block(call(hold), &HOME).is_none());
        assert!(held.block(call(-hold), &HOME).is_none());
    }
}
