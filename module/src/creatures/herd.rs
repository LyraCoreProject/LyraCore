//! The creatures that the tick runs, held between its firings, and until when a pass has nothing to do
//! for each of them.
//!
//! A creature is awake while a [`CellBox`] covers its cell, or as an active object wherever it stands.
//! [`gather`] looks only at the creatures of cells that fell awake or asleep, and at those that
//! changed their cell.
//!
//! A pass that finds nothing to do for an awake creature may note it, with the time when that ends. The
//! note must follow from that time and the rows that [`watch`] lists; [`note_wait`] names the one
//! exception. A creature that looks for units near it, or that a script can make follow one, gets none.
//!
//! What wakes a creature early is always a write to one of those rows, also by a script, an operator
//! or a rollback, and [`watch`] is the one place that ends its notes. A write from outside the Module
//! ends everything held here ([`start_over`]). Only the Native Host names the rows that change.
//! Elsewhere each firing lists its creatures anew. The conformance build runs the skipped work and
//! fails if there was any.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::HashSet;
use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};
use spacetimedb::{ReducerContext, Table};

use super::cycle::Home;
use super::tick::cadence::{TickSlice, MOVE_TICK_MICROS, TICK_SLICES};
use super::tick::{game_creature_spline, merged, CreatureSpline};
use crate::outside_writes::Watched;
use crate::{game_world_entity, WorldEntity};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    Patrol,
    Idle,
    EventAi,
}

/// For [`note`]: only a changed row ends it.
pub(crate) const UNTIL_CHANGED: u64 = u64::MAX;

/// Map, Instance, and the first and last column and row of what keeps cells awake.
pub(crate) type CellBox = (u32, u64, (i32, i32, i32, i32));
/// Map, Instance and cell.
pub(crate) type Cell = (u32, u64, i64);
/// Map, Instance, x and y.
type Place = (u32, u64, f32, f32);

/// What a pass can ask of a creature before it reads its row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Kind {
    pub(crate) entry: u32,
    pub(crate) faction_template: u32,
    pub(crate) cell: Cell,
}

impl From<&WorldEntity> for Kind {
    fn from(unit: &WorldEntity) -> Self {
        Self {
            entry: unit.entry,
            faction_template: unit.faction_template,
            cell: (unit.map_id, unit.instance_id, unit.cell),
        }
    }
}

fn cells_in((map, instance, (gx0, gx1, gy0, gy1)): CellBox) -> impl Iterator<Item = Cell> {
    use lyracore_shared::spatial::grid_cell_id;
    (gx0..=gx1).flat_map(move |gx| (gy0..=gy1).map(move |gy| (map, instance, grid_cell_id(gx, gy))))
}

#[derive(Default)]
struct Beast {
    guid: u64,
    kind: Kind,
    /// For each [`Pass`]. The clock can step back, and a note says nothing about then.
    quiet_ms: [Range<u64>; 3],
    /// Its note for [`Pass::Idle`] is one of [`note_wait`]. True also if a viewer ends the wait.
    waits: Option<bool>,
    /// The answer of [`haunt`], if it is known.
    haunt: Option<Option<Home>>,
}

#[derive(Default)]
struct Herd {
    watched: Watched,
    /// In order, with one box for each Character and the rest that wakes cells.
    boxes: Vec<CellBox>,
    /// How many of the boxes cover each awake cell.
    cells: FxHashMap<Cell, u32>,
    /// When the last firing gave the boxes.
    gathered_ms: Option<u64>,
    /// The awake creatures of each slice.
    slices: [Vec<Beast>; TICK_SLICES as usize],
    /// The index of each of them in its slice.
    places: FxHashMap<u64, u32>,
    /// The active objects of each slice that wake no cells, in order.
    lone: [Vec<u64>; TICK_SLICES as usize],
    /// The creatures that came, left or changed their cell since the last firing.
    moved: FxHashSet<u64>,
    /// The notes that ended since the last call of [`Awake::due`].
    woken: Vec<Beast>,
    /// By leader, the members of its group with a note of [`note_behind`]. Some may have lost it.
    behind: FxHashMap<u64, Vec<u64>>,
    /// The places that [`place_of`] gave of creatures on no leg.
    standing: FxHashMap<u64, Place>,
    /// The creatures of each slice with a leg, also those asleep. `None` until [`walkers`] reads them.
    walkers: Option<Walkers>,
}

type Walkers = [FxHashSet<u64>; TICK_SLICES as usize];

thread_local! {
    static HERD: RefCell<Herd> = RefCell::default();
}

fn slice_of(guid: u64) -> usize {
    TickSlice::index_for(guid) as usize
}

/// What only the first and what only the second of two lists in order has. Both can repeat a value.
fn differences<T: Ord + Copy>(old: &[T], new: &[T]) -> (Vec<T>, Vec<T>) {
    let (mut old, mut new) = (
        old.iter().copied().peekable(),
        new.iter().copied().peekable(),
    );
    let (mut gone, mut come) = (Vec::new(), Vec::new());
    loop {
        match (old.peek(), new.peek()) {
            (Some(a), Some(b)) if a == b => {
                old.next();
                new.next();
            }
            (Some(a), Some(b)) if a > b => come.extend(new.next()),
            (Some(_), _) => gone.extend(old.next()),
            (None, Some(_)) => come.extend(new.next()),
            (None, None) => return (gone, come),
        }
    }
}

impl Herd {
    /// Returns the cells that fell awake or asleep.
    fn take_boxes(&mut self, mut boxes: Vec<CellBox>) -> Vec<Cell> {
        boxes.sort_unstable();
        let (gone, come) = differences(&self.boxes, &boxes);
        self.boxes = boxes;
        let mut changed = Vec::new();
        // The new ones first: a cell that both cover stays awake.
        for cell in come.into_iter().flat_map(cells_in) {
            let covers = self.cells.entry(cell).or_default();
            *covers += 1;
            if *covers == 1 {
                changed.push(cell);
            }
        }
        for cell in gone.into_iter().flat_map(cells_in) {
            if let Entry::Occupied(mut covers) = self.cells.entry(cell) {
                *covers.get_mut() -= 1;
                if *covers.get() == 0 {
                    covers.remove();
                    changed.push(cell);
                }
            }
        }
        changed
    }

    /// Whether the creature is awake follows from its cell. `kind` is `None` for one that is not there.
    fn settle(&mut self, guid: u64, kind: Option<Kind>) {
        let slice = slice_of(guid);
        let kind = kind.filter(|kind| {
            self.cells.contains_key(&kind.cell) || self.lone[slice].binary_search(&guid).is_ok()
        });
        let beasts = &mut self.slices[slice];
        match (self.places.entry(guid), kind) {
            (Entry::Vacant(place), Some(kind)) => {
                place.insert(beasts.len() as u32);
                beasts.push(Beast {
                    guid,
                    kind,
                    ..Beast::default()
                });
            }
            (Entry::Occupied(place), Some(kind)) => beasts[*place.get() as usize].kind = kind,
            (Entry::Occupied(place), None) => {
                let place = place.remove();
                beasts.swap_remove(place as usize);
                if let Some(last) = beasts.get(place as usize) {
                    self.places.insert(last.guid, place);
                }
            }
            (Entry::Vacant(_), None) => {}
        }
    }

    fn beast(&self, guid: u64) -> Option<&Beast> {
        let &place = self.places.get(&guid)?;
        Some(&self.slices[slice_of(guid)][place as usize])
    }

    fn beast_mut(&mut self, guid: u64) -> Option<&mut Beast> {
        let &place = self.places.get(&guid)?;
        Some(&mut self.slices[slice_of(guid)][place as usize])
    }

    fn end_notes(&mut self, guid: u64) {
        if let Some(beast) = self.beast_mut(guid) {
            beast.haunt = None;
        }
        self.end_notes_if(guid, |_, _| true);
    }

    /// Whether a creature at this place is where its notes expect it.
    fn is_at_home(&self, guid: u64, x: f32, y: f32) -> bool {
        let haunt = self.beast(guid).and_then(|beast| beast.haunt?);
        haunt.is_some_and(|home| home.keeps(x, y))
    }

    fn end_notes_if(&mut self, guid: u64, ends: impl Fn(Pass, &Range<u64>) -> bool) {
        let Some(beast) = self.beast_mut(guid) else {
            return;
        };
        let notes = &mut beast.quiet_ms;
        let quiet_ms = [Pass::Patrol, Pass::Idle, Pass::EventAi].map(|pass| {
            let note = &mut notes[pass as usize];
            if ends(pass, note) {
                std::mem::take(note)
            } else {
                Range::default()
            }
        });
        if quiet_ms.iter().any(|quiet_ms| !quiet_ms.is_empty()) {
            self.woken.push(Beast {
                guid,
                quiet_ms,
                ..Beast::default()
            });
        }
    }

    fn sets_off(&mut self, leader: u64) {
        for guid in self.behind.remove(&leader).unwrap_or_default() {
            self.end_notes_if(guid, |pass, _| pass == Pass::Idle);
        }
    }

    fn end_all_notes(&mut self) {
        let all: Vec<u64> = self.places.keys().copied().collect();
        all.into_iter().for_each(|guid| self.end_notes(guid));
    }

    /// Leaves an empty herd that the tables still tell of their writes.
    fn start_over(&mut self) -> Self {
        let empty = Self {
            watched: std::mem::take(&mut self.watched),
            ..Self::default()
        };
        std::mem::replace(self, empty)
    }
}

/// The creatures that one firing of the tick runs.
pub(crate) enum Awake {
    /// This slice of the herd. Nobody joins or leaves it during a firing.
    Slice(usize),
    Listed(HashSet<u64>),
}

impl Default for Awake {
    fn default() -> Self {
        Self::Listed(HashSet::new())
    }
}

impl FromIterator<u64> for Awake {
    fn from_iter<T: IntoIterator<Item = u64>>(guids: T) -> Self {
        Self::Listed(guids.into_iter().collect())
    }
}

impl Awake {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Slice(slice) => HERD.with_borrow(|herd| herd.slices[*slice].len()),
            Self::Listed(guids) => guids.len(),
        }
    }

    pub(crate) fn contains(&self, guid: u64) -> bool {
        match self {
            Self::Slice(slice) => {
                *slice == slice_of(guid) && HERD.with_borrow(|herd| herd.places.contains_key(&guid))
            }
            Self::Listed(guids) => guids.contains(&guid),
        }
    }

    /// In no order.
    pub(crate) fn guids(&self) -> Vec<u64> {
        match self {
            Self::Slice(slice) => HERD
                .with_borrow(|herd| herd.slices[*slice].iter().map(|beast| beast.guid).collect()),
            Self::Listed(guids) => guids.iter().copied().collect(),
        }
    }

    /// What each of them is and in which cell it stands, in no order.
    pub(crate) fn kinds(&self, ctx: &ReducerContext) -> Vec<(u64, Kind)> {
        let Self::Slice(slice) = self else {
            let read = |guid| {
                let unit = crate::pass::unit(ctx, guid)?;
                let mut kind = Kind::from(&*unit);
                // Its row can name the cell that it left since the last firing of its slice.
                let at = crate::world::position(ctx, &unit);
                kind.cell.2 = lyracore_shared::spatial::cell_id_at(at.x, at.y);
                Some((guid, kind))
            };
            return self.guids().into_iter().filter_map(read).collect();
        };
        let held: Vec<_> = HERD.with_borrow(|herd| {
            let beasts = herd.slices[*slice].iter();
            beasts.map(|beast| (beast.guid, beast.kind)).collect()
        });
        for &(guid, kind) in &held {
            // One can be gone since the start of the firing.
            let read = || crate::pass::unit(ctx, guid).map_or(kind, |unit| Kind::from(&*unit));
            crate::pass::audit("the kind of an awake creature", || kind, read);
        }
        held
    }

    /// Those with a note of [`note_wait`], and whether a viewer ends it.
    pub(crate) fn wanderers(&self, now_ms: u64) -> Vec<(u64, bool)> {
        let waits = |beast: &Beast| {
            let waits = beast.quiet_ms[Pass::Idle as usize].contains(&now_ms);
            Some((beast.guid, beast.waits.filter(|_| waits)?))
        };
        // A firing that lists its creatures still finds the notes of the last one that did not.
        HERD.with_borrow(|herd| match self {
            Self::Slice(slice) => herd.slices[*slice].iter().filter_map(waits).collect(),
            Self::Listed(guids) => {
                let beasts = guids.iter();
                beasts
                    .filter_map(|&guid| waits(herd.beast(guid)?))
                    .collect()
            }
        })
    }

    /// Those without a note for `pass`, in no order. The conformance build gets all of them, and the
    /// pass checks that a note is right.
    pub(crate) fn due(&self, pass: Pass, now_ms: u64) -> Vec<u64> {
        HERD.with_borrow_mut(|herd| herd.woken.clear());
        let Self::Slice(slice) = self else {
            return self.guids();
        };
        HERD.with_borrow(|herd| {
            herd.slices[*slice]
                .iter()
                .filter(|beast| {
                    cfg!(feature = "conformance_test_fixture")
                        || !beast.quiet_ms[pass as usize].contains(&now_ms)
                })
                .map(|beast| beast.guid)
                .collect()
        })
    }

    /// Those whose turn in `pass` is still to come and whose note for it ended since [`Self::due`] or
    /// the last call of this. A pass visits by GUID, and `visited` had its turn last.
    pub(crate) fn woken(&self, pass: Pass, now_ms: u64, visited: u64) -> Vec<u64> {
        let Self::Slice(slice) = self else {
            return Vec::new();
        };
        HERD.with_borrow_mut(|herd| {
            herd.woken
                .drain(..)
                .filter(|was| was.guid > visited && slice_of(was.guid) == *slice)
                .filter(|was| was.quiet_ms[pass as usize].contains(&now_ms))
                .map(|was| was.guid)
                .collect()
        })
    }
}

/// Puts `woken` among those whose turn is `left`. The next one is the last of them.
pub(crate) fn take_turns<T>(left: &mut Vec<T>, woken: Vec<T>, guid: impl Fn(&T) -> u64) {
    for woken in woken {
        let at = left.partition_point(|other| guid(other) > guid(&woken));
        if left.get(at).is_none_or(|other| guid(other) != guid(&woken)) {
            left.insert(at, woken);
        }
    }
}

/// Whether [`gather`] can hold the awake creatures.
pub(crate) fn holds() -> bool {
    HERD.with_borrow(|herd| herd.watched.holds())
}

/// The awake creatures of a slice. `boxes` are those of every slice, `lone` the active objects of this
/// one that wake no cells.
pub(crate) fn gather(
    ctx: &ReducerContext,
    slice: TickSlice,
    boxes: Vec<CellBox>,
    mut lone: Vec<u64>,
) -> Awake {
    let slice = slice.index as usize;
    lone.sort_unstable();
    // A patched rule can panic before the end. Then the next firing starts with an empty herd.
    let mut herd = HERD.with_borrow_mut(Herd::start_over);
    let cells = herd.take_boxes(boxes);
    herd.gathered_ms = Some(crate::time::now_ms(ctx));
    let before = std::mem::replace(&mut herd.lone[slice], lone);
    let (gone, come) = differences(&before, &herd.lone[slice]);
    let guids: Vec<u64> = herd.moved.drain().chain(gone).chain(come).collect();
    let units = ctx.db.game_world_entity();
    let cells = merged(
        cells
            .into_iter()
            .map(|(map, at, cell)| (map, at, cell, cell)),
    );
    let mut creatures: Vec<(u64, Option<Kind>)> = Vec::new();
    for (map, instance, first, last) in cells {
        let there = units.by_cell().filter((map, instance, first..=last));
        let there = there.shared().filter(|unit| !unit.is_player());
        creatures.extend(there.map(|unit| (unit.guid, Some(Kind::from(&*unit)))));
    }
    creatures.extend(guids.into_iter().map(|guid| {
        let unit = crate::pass::unit(ctx, guid).filter(|unit| !unit.is_player());
        (guid, unit.map(|unit| Kind::from(&*unit)))
    }));
    for (guid, kind) in creatures {
        herd.settle(guid, kind);
    }
    HERD.with_borrow_mut(|held| {
        herd.watched = std::mem::take(&mut held.watched);
        *held = herd;
    });
    Awake::Slice(slice)
}

/// Whether [`covers`] can answer: a firing named the awake cells within the last cycle of slices. It
/// cannot in a doze, whose firings run the whole world at once.
pub(crate) fn knows_cells(now_ms: u64) -> bool {
    const CYCLE_MS: u64 = MOVE_TICK_MICROS as u64 / 1000;
    HERD.with_borrow(|herd| {
        let fresh = |at| (at..=at + CYCLE_MS).contains(&now_ms);
        herd.watched.holds() && herd.gathered_ms.is_some_and(fresh)
    })
}

/// Whether the cell was awake at the last firing.
pub(crate) fn covers(cell: Cell) -> bool {
    HERD.with_borrow(|herd| herd.cells.contains_key(&cell))
}

/// In order, for the audit of [`covers`].
pub(crate) fn awake_cells() -> Vec<Cell> {
    let mut cells: Vec<Cell> = HERD.with_borrow(|herd| herd.cells.keys().copied().collect());
    cells.sort_unstable();
    cells
}

fn with_beast(guid: u64, change: impl FnOnce(&mut Beast)) {
    HERD.with_borrow_mut(|herd| {
        if let Some(beast) = herd.beast_mut(guid) {
            change(beast);
        }
    });
}

/// The home of a creature that only stays or wanders there: no route, leader, script or deck moves it.
/// No write of its own legs ends this answer. The note of a wait outlasts a landing at home, but no
/// new leg.
pub(crate) fn haunt(guid: u64, read: impl Fn() -> Option<Home>) -> Option<Home> {
    if let Some(haunt) = HERD.with_borrow(|herd| herd.beast(guid).and_then(|b| b.haunt)) {
        crate::pass::audit("the haunt of a creature", || haunt, read);
        return haunt;
    }
    let haunt = read();
    with_beast(guid, |beast| beast.haunt = Some(haunt));
    haunt
}

/// A deck moves its passenger without a write.
pub(crate) fn is_aboard(unit: &WorldEntity) -> bool {
    unit.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
}

pub(crate) fn note(guid: u64, pass: Pass, quiet_ms: Range<u64>) {
    with_beast(guid, |beast| {
        beast.quiet_ms[pass as usize] = quiet_ms;
        if pass == Pass::Idle {
            beast.waits = None;
        }
    });
}

/// A note for [`Pass::Idle`] of a creature that sets off on its beat, or with `for_viewers` as soon as
/// one sees it. No row of [`watch`] tells either: ask for [`Awake::wanderers`] and call [`end_wait`].
pub(crate) fn note_wait(guid: u64, for_viewers: bool, now_ms: u64) {
    with_beast(guid, |beast| {
        beast.quiet_ms[Pass::Idle as usize] = now_ms..UNTIL_CHANGED;
        beast.waits = Some(for_viewers);
    });
}

pub(crate) fn end_wait(guid: u64) {
    note(guid, Pass::Idle, 0..0);
}

/// A note for [`Pass::Idle`] of a creature that stands in a group. The next leg of its `leader` ends
/// it, and so does all that can give the group another leader.
pub(crate) fn note_behind(guid: u64, leader: u64, now_ms: u64) {
    note(guid, Pass::Idle, now_ms..UNTIL_CHANGED);
    HERD.with_borrow_mut(|herd| {
        let members = herd.behind.entry(leader).or_default();
        if !members.contains(&guid) {
            members.push(guid);
        }
    });
}

pub(crate) fn has_nothing_to_do(guid: u64, pass: Pass, now_ms: u64) -> bool {
    HERD.with_borrow(|herd| {
        herd.beast(guid)
            .is_some_and(|beast| beast.quiet_ms[pass as usize].contains(&now_ms))
    })
}

/// Runs work that a note skips, in the conformance build only, and fails if it writes a row.
#[cfg_attr(
    not(all(feature = "conformance_test_fixture", not(target_arch = "wasm32"))),
    allow(unused_variables, clippy::extra_unused_type_parameters)
)]
pub(crate) fn check_skipped<T>(what: &str, work: impl FnOnce() -> T) {
    #[cfg(all(feature = "conformance_test_fixture", not(target_arch = "wasm32")))]
    {
        let before = spacetimedb::native::writes();
        work();
        let writes = spacetimedb::native::writes() - before;
        if writes != 0 {
            spacetimedb::trap(&format!(
                "{what}: work that was skipped had {writes} rows to write"
            ));
        }
    }
}

/// The end of a leg or a stay that lasts at `now_ms`, on the clock of [`note`].
pub(crate) fn end_of_leg(now_ms: u64, leg_ends_ms: u32) -> u64 {
    now_ms + u64::from(leg_ends_ms.wrapping_sub(now_ms as u32))
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    drop(HERD.with_borrow_mut(Herd::start_over));
}

/// Where a creature is. While it is on no leg, only a write to its rows makes this read them again.
pub(crate) fn place_of(ctx: &ReducerContext, guid: u64) -> Option<Place> {
    let read = || {
        let unit = crate::pass::unit(ctx, guid).filter(|unit| !unit.is_player())?;
        let leg = CreatureSpline::find(ctx, guid);
        let stands = leg.is_none() && !unit.sleeps();
        let at = if unit.sleeps() {
            crate::world::position(ctx, &unit)
        } else {
            let now = crate::time::now_micros(ctx);
            crate::world::position_on_leg(&unit, leg.as_deref(), now)
        };
        Some(((unit.map_id, unit.instance_id, at.x, at.y), stands))
    };
    if let Some(held) = HERD.with_borrow(|herd| herd.standing.get(&guid).copied()) {
        let fresh = || read().map(|(place, _)| place);
        crate::pass::audit("where a creature stands", || Some(held), fresh);
        return Some(held);
    }
    let (place, stands) = read()?;
    HERD.with_borrow_mut(|herd| {
        if stands && herd.watched.holds() {
            herd.standing.insert(guid, place);
        }
    });
    Some(place)
}

/// The creatures of `slice` with a leg, in no order. `None` if the tables do not tell of each write.
pub(crate) fn walkers(ctx: &ReducerContext, slice: TickSlice) -> Option<Vec<u64>> {
    if slice.count != TICK_SLICES || !holds() {
        return None;
    }
    let read = || {
        let mut walkers = Walkers::default();
        for leg in ctx.db.game_creature_spline().iter().shared() {
            walkers[slice_of(leg.guid)].insert(leg.guid);
        }
        walkers
    };
    HERD.with_borrow_mut(|herd| {
        let held = herd.walkers.get_or_insert_with(read);
        crate::pass::audit("the creatures on a leg", || held.clone(), read);
        Some(held[slice.index as usize].iter().copied().collect())
    })
}

/// A write to a unit. It alone moves a creature to another cell or makes it another [`Kind`].
fn unit_written(before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
    let Some(unit) = after.or(before) else {
        return start_over();
    };
    if unit.is_player() {
        return;
    }
    let is = |unit: &WorldEntity| {
        let at = (unit.map_id, unit.instance_id, is_aboard(unit));
        (unit.entry, at, unit.owner_guid, unit.dead, unit.health > 0)
    };
    let same = before.map(is) == after.map(is);
    let same_leg = before.map(|unit| unit.leg_ends_ms) == after.map(|unit| unit.leg_ends_ms);
    let (was, kind) = (before.map(Kind::from), after.map(Kind::from));
    HERD.with_borrow_mut(|herd| {
        herd.standing.remove(&unit.guid);
        if !same {
            herd.end_notes(unit.guid);
        }
        // The rest of its leg stays at home too, or it had no note.
        let at = crate::world::Position::stored(unit);
        let strolls = same_leg && herd.is_at_home(unit.guid, at.x, at.y);
        herd.end_notes_if(unit.guid, |pass, quiet_ms| match pass {
            Pass::Idle => !strolls,
            // Without a route, a leg does not matter to it.
            Pass::Patrol => !same_leg && quiet_ms.end != UNTIL_CHANGED,
            Pass::EventAi => false,
        });
        if !same {
            herd.sets_off(unit.guid);
        }
        if was == kind {
            return;
        }
        if was.map(|was| was.cell) != kind.map(|kind| kind.cell) {
            herd.moved.insert(unit.guid);
        }
        if let (Some(&place), Some(kind)) = (herd.places.get(&unit.guid), kind) {
            herd.slices[slice_of(unit.guid)][place as usize].kind = kind;
        }
    });
}

fn leg_written(before: Option<&CreatureSpline>, after: Option<&CreatureSpline>) {
    let Some(leg) = after.or(before) else {
        return start_over();
    };
    HERD.with_borrow_mut(|herd| {
        if let Some(walkers) = &mut herd.walkers {
            let walkers = &mut walkers[slice_of(leg.guid)];
            if after.is_some() {
                walkers.insert(leg.guid);
            } else {
                walkers.remove(&leg.guid);
            }
        }
        herd.standing.remove(&leg.guid);
        // The other passes follow from `leg_ends_ms` of the unit. A note at home knew where this ends.
        let landed = after.is_none() && herd.is_at_home(leg.guid, leg.dx, leg.dy);
        herd.end_notes_if(leg.guid, |pass, _| pass == Pass::Idle && !landed);
        if after.is_some() {
            herd.sets_off(leg.guid);
        }
    });
}

/// Names the rows that the herd and its notes follow from. Run it before the first pass of a call.
pub(crate) fn watch(ctx: &ReducerContext) {
    if HERD.with_borrow(|herd| herd.watched.register(|| watch_rows(ctx))) {
        start_over();
    }
}

fn watch_rows(ctx: &ReducerContext) -> bool {
    use super::distraction::game_creature_distraction;
    use super::eventai::edges::game_creature_ai_returning_home;
    use super::eventai::movement::{game_creature_ai_movement_intent, game_creature_script_follow};
    use super::eventai::stored::game_creature_ai_script_policy;
    use super::eventai::tables::*;
    use super::patrol::game_creature_formation;
    use super::u2_b::game_patrol_member;
    use crate::*;

    fn changed(guid: Option<u64>) {
        HERD.with_borrow_mut(|herd| match guid {
            Some(guid) => herd.end_notes(guid),
            None => herd.end_all_notes(),
        });
    }
    let db = &ctx.db;
    [
        db.game_world_entity().on_write(unit_written),
        db.game_creature_spline().on_write(leg_written),
        db.game_creature_ai_state()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_rule_state()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_movement_intent()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_returning_home()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_script_follow()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_distraction()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_patrol_member()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_spawn()
            .on_change(|row| changed(row.map(|row| row.guid))),
        db.game_creature_waypoint()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        // Many creatures share a row of these.
        db.game_creature_formation().on_change(|_| changed(None)),
        db.game_creature_ai_definition()
            .on_change(|_| changed(None)),
        db.game_creature_ai_script_policy()
            .on_change(|_| changed(None)),
    ]
    .into_iter()
    .all(|named| named)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Cell = (1, 0, 0);
    const AROUND: CellBox = (1, 0, (-1, 1, -1, 1));

    fn at(cell: Cell) -> Option<Kind> {
        Some(Kind {
            cell,
            ..Kind::default()
        })
    }

    fn awake(herd: &Herd) -> Vec<u64> {
        let mut guids: Vec<u64> = herd.slices.iter().flatten().map(|b| b.guid).collect();
        guids.sort_unstable();
        for (guid, &place) in &herd.places {
            assert_eq!(herd.slices[slice_of(*guid)][place as usize].guid, *guid);
        }
        assert_eq!(guids.len(), herd.places.len());
        guids
    }

    #[test]
    fn a_note_holds_for_its_time_and_its_pass_until_a_row_changes() {
        let quiet = |pass, now| has_nothing_to_do(7, pass, now);
        note(7, Pass::Patrol, 100..200);
        assert!(!quiet(Pass::Patrol, 150), "it sleeps");
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            for guid in [3, 7, 8] {
                herd.settle(guid, at(AT));
            }
        });
        note(7, Pass::Patrol, 100..200);
        assert!(quiet(Pass::Patrol, 100) && quiet(Pass::Patrol, 199));
        assert!(!quiet(Pass::Patrol, 99) && !quiet(Pass::Patrol, 200) && !quiet(Pass::Idle, 150));
        let slice = Awake::Slice(3);
        assert_eq!(slice.due(Pass::Idle, 150), [3, 7], "8 is of another slice");
        if !cfg!(feature = "conformance_test_fixture") {
            assert_eq!(slice.due(Pass::Patrol, 150), [3]);
        }

        HERD.with_borrow_mut(|herd| herd.end_notes(7));
        assert!(!quiet(Pass::Patrol, 150));
        for (pass, now, visited, woken) in [
            (Pass::Patrol, 150, 3, vec![7]),
            (Pass::Patrol, 150, 7, vec![]),
            (Pass::Patrol, 250, 3, vec![]),
            (Pass::Idle, 150, 3, vec![]),
        ] {
            slice.due(Pass::Patrol, 150);
            note(7, Pass::Patrol, 100..200);
            HERD.with_borrow_mut(Herd::end_all_notes);
            assert_eq!(slice.woken(pass, now, visited), woken);
            assert!(slice.woken(Pass::Patrol, 150, 0).is_empty(), "told once");
        }
        start_over();
        assert_eq!(slice.len(), 0);
    }

    #[test]
    fn the_walkers_follow_each_write_of_a_leg_until_one_names_no_row() {
        let walkers = || HERD.with_borrow(|herd| herd.walkers.clone());
        let leg = |guid| CreatureSpline::blank(guid);
        leg_written(None, Some(&leg(7)));
        assert_eq!(walkers(), None, "nobody asked yet");
        HERD.with_borrow_mut(|herd| herd.walkers = Some(Walkers::default()));
        leg_written(None, Some(&leg(7)));
        leg_written(Some(&leg(7)), Some(&leg(7)));
        leg_written(None, Some(&leg(8)));
        let of = |guids: [&[u64]; 4]| Some(guids.map(|of| of.iter().copied().collect()));
        assert_eq!(walkers(), of([&[8], &[], &[], &[7]]));
        leg_written(Some(&leg(7)), None);
        assert_eq!(walkers(), of([&[8], &[], &[], &[]]));
        leg_written(None, None);
        assert_eq!(walkers(), None);
    }

    #[test]
    fn a_leg_ends_only_the_notes_that_follow_from_it() {
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            herd.settle(7, at(AT));
        });
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.health = 1;
        let ended = |change: fn(&mut WorldEntity), patrol_until| {
            let mut after = unit.clone();
            change(&mut after);
            for (pass, until) in [
                (Pass::Patrol, patrol_until),
                (Pass::Idle, UNTIL_CHANGED),
                (Pass::EventAi, UNTIL_CHANGED),
            ] {
                note(7, pass, 100..until);
            }
            unit_written(Some(&unit), Some(&after));
            [Pass::Patrol, Pass::Idle, Pass::EventAi].map(|pass| !has_nothing_to_do(7, pass, 150))
        };
        let leg: fn(&mut WorldEntity) = |unit| unit.leg_ends_ms = 900;
        assert_eq!(ended(leg, UNTIL_CHANGED), [false, true, false]);
        assert_eq!(ended(leg, 200), [true, true, false], "a patrol");
        assert_eq!(ended(|unit| unit.health += 1, 200), [false, true, false]);
        for change in [
            (|unit| unit.dead = true) as fn(&mut WorldEntity),
            |unit| unit.health = 0,
            |unit| unit.owner_guid = 5,
            |unit| unit.entry += 1,
            |unit| unit.map_id += 1,
            |unit| unit.instance_id += 1,
        ] {
            assert_eq!(ended(change, UNTIL_CHANGED), [true; 3]);
        }
    }

    #[test]
    fn a_creature_that_wanders_at_home_is_not_asked_again_when_it_lands() {
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            herd.settle(7, at(AT));
        });
        let home = Home::fixed(crate::creatures::cycle::Point {
            x: 0.,
            y: 0.,
            z: 0.,
        });
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.health = 1;
        let writes = |home: Option<Home>, change: fn(&mut WorldEntity)| {
            let mut after = unit.clone();
            change(&mut after);
            HERD.with_borrow_mut(|herd| herd.end_notes(7));
            assert_eq!(haunt(7, || home), home);
            note(7, Pass::Idle, 100..200);
            unit_written(Some(&unit), Some(&after));
            assert!(!has_nothing_to_do(7, Pass::Idle, 200), "its stay is over");
            let known = HERD.with_borrow(|herd| herd.beast(7).unwrap().haunt);
            let known = known.flatten().is_some();
            (has_nothing_to_do(7, Pass::Idle, 199), known)
        };
        let lands: fn(&mut WorldEntity) = |unit| (unit.x, unit.cell) = (3., 1);
        assert_eq!(writes(Some(home), lands), (true, true));
        assert_eq!(writes(None, lands), (false, false));
        assert_eq!(writes(Some(home), |unit| unit.x = 5_000.), (false, true));
        assert_eq!(
            writes(Some(home), |unit| unit.leg_ends_ms = 9),
            (false, true)
        );
        for ends in [
            (|unit| unit.dead = true) as fn(&mut WorldEntity),
            |unit| unit.owner_guid = 5,
            |unit| unit.movement_flags = lyracore_shared::movement_flags::ON_TRANSPORT,
        ] {
            assert_eq!(writes(Some(home), ends), (false, false));
        }
    }

    #[test]
    fn a_standing_member_waits_for_the_next_leg_or_the_end_of_its_leader() {
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            for guid in [7, 8] {
                herd.settle(guid, at(AT));
            }
        });
        let waits = || has_nothing_to_do(8, Pass::Idle, 150);
        let leader = WorldEntity::blank(7, 0, 0, [0.; 4]);
        let writes = |change: fn(&mut WorldEntity)| {
            let mut after = leader.clone();
            change(&mut after);
            note_behind(8, 7, 100);
            assert!(waits());
            unit_written(Some(&leader), Some(&after));
        };
        writes(|unit| unit.leg_ends_ms = 900);
        assert!(waits(), "its stay");
        writes(|unit| unit.dead = true);
        assert!(!waits());
        writes(|unit| unit.instance_id = 1);
        assert!(!waits());
        for _ in 0..2 {
            note_behind(8, 7, 100);
            note(8, Pass::Patrol, 100..UNTIL_CHANGED);
            HERD.with_borrow_mut(|herd| herd.sets_off(7));
            assert!(!waits());
            assert!(has_nothing_to_do(8, Pass::Patrol, 150));
        }
        assert!(HERD.with_borrow(|herd| herd.behind.is_empty()));
    }

    #[test]
    fn a_wait_ends_on_its_beat_also_after_the_tick_changed_its_period() {
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            for guid in [3, 7] {
                herd.settle(guid, at(AT));
            }
        });
        note(3, Pass::Idle, 100..UNTIL_CHANGED);
        for awake in [Awake::Slice(slice_of(7)), Awake::from_iter([3, 5, 7])] {
            note_wait(7, true, 100);
            assert!(awake.wanderers(99).is_empty());
            assert_eq!(awake.wanderers(150), [(7, true)]);
            end_wait(7);
            assert!(awake.wanderers(150).is_empty());
            assert!(!has_nothing_to_do(7, Pass::Idle, 150));

            note_wait(7, true, 100);
            HERD.with_borrow_mut(|herd| herd.end_notes(7));
            awake.due(Pass::Idle, 150);
            assert!(HERD.with_borrow(|herd| herd.woken.is_empty()));
        }
    }

    #[test]
    fn a_leader_that_sets_off_gives_each_later_member_one_turn_in_the_same_pass() {
        HERD.with_borrow_mut(|herd| {
            herd.take_boxes(vec![AROUND]);
            for guid in [3, 7, 11] {
                herd.settle(guid, at(AT));
            }
        });
        let slice = Awake::Slice(slice_of(7));
        let rests = || [3, 11].map(|guid| has_nothing_to_do(guid, Pass::Idle, 150));
        for guid in [3, 11] {
            note_behind(guid, 7, 100);
        }
        slice.due(Pass::Idle, 150);
        HERD.with_borrow_mut(|herd| herd.sets_off(7));
        assert_eq!(slice.woken(Pass::Idle, 150, 7), [11]);
        assert!(slice.woken(Pass::Idle, 150, 11).is_empty());
        assert_eq!(rests(), [false; 2], "3 has its turn in the next pass");

        for guid in [3, 11] {
            note_behind(guid, 7, 100);
        }
        unit_written(None, None);
        assert_eq!(rests(), [false; 2], "the call was undone");
    }

    #[test]
    fn a_creature_is_awake_while_a_box_covers_its_cell_or_as_an_active_object() {
        let mut herd = Herd::default();
        assert_eq!(herd.take_boxes(vec![AROUND, AROUND]).len(), 9);
        herd.settle(4, at(AT));
        herd.settle(5, at((1, 9, 0)));
        herd.settle(6, None);
        herd.lone[1] = vec![9];
        herd.settle(9, at((2, 0, 77)));
        assert_eq!(awake(&herd), [4, 9]);

        assert!(herd.take_boxes(vec![AROUND]).is_empty(), "one box remains");
        let changed = herd.take_boxes(vec![(1, 0, (0, 2, -1, 1))]);
        assert_eq!(changed.len(), 6, "a column woke and one fell asleep");
        assert!(!changed.contains(&AT));
        assert!(herd.take_boxes(Vec::new()).contains(&AT));
        assert!(herd.cells.is_empty());
        herd.settle(4, at(AT));
        assert_eq!(awake(&herd), [9]);
        herd.settle(9, None);
        assert!(awake(&herd).is_empty(), "an active object that is gone");
    }

    #[test]
    fn the_awake_cells_are_known_for_one_cycle_after_a_firing_and_until_a_write_is_missed() {
        let gathered = || {
            HERD.with_borrow_mut(|herd| {
                herd.take_boxes(vec![AROUND]);
                herd.watched.hold();
                herd.gathered_ms = Some(1_000);
            });
        };
        assert!(!knows_cells(1_000), "no firing yet");
        gathered();
        assert!(knows_cells(1_000) && knows_cells(1_500));
        assert!(!knows_cells(1_501) && !knows_cells(999));
        assert!(covers(AT) && !covers((1, 9, 0)));
        for forgets in [start_over as fn(), || unit_written(None, None)] {
            gathered();
            forgets();
            assert!(!knows_cells(1_000));
        }
        gathered();
        HERD.with_borrow_mut(|herd| herd.watched = Watched::default());
        assert!(!knows_cells(1_000), "a patch dropped the watchers");
    }

    #[test]
    fn the_last_of_a_slice_takes_the_place_of_one_that_leaves() {
        let mut herd = Herd::default();
        herd.take_boxes(vec![AROUND]);
        for guid in [0, 4, 8, 12] {
            herd.settle(guid, at(AT));
        }
        herd.settle(4, at((1, 0, 500)));
        assert_eq!(awake(&herd), [0, 8, 12]);
        herd.settle(12, None);
        herd.settle(8, at(AT));
        assert_eq!(awake(&herd), [0, 8]);
    }

    #[test]
    fn a_woken_creature_gets_its_turn_once() {
        let mut left = vec![9, 7, 4];
        take_turns(&mut left, vec![8, 7, 3, 12], |guid| *guid);
        assert_eq!(left, [12, 9, 8, 7, 4, 3]);
    }

    #[test]
    fn differences_count_what_repeats() {
        assert_eq!(
            differences(&[1, 2, 2, 5], &[0, 2, 3, 5, 5]),
            (vec![1, 2], vec![0, 3, 5])
        );
        assert_eq!(differences(&[], &[4]), (vec![], vec![4]));
    }
}
