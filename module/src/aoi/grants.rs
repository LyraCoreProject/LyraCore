//! Who sees whom. `lists.rs` or `rows.rs` keeps the Grants. The viewers have a table, and this file holds
//! rows of it in Module memory between calls. A write to it drops the rows that it changes. [`held`] says
//! why the writing call keeps nothing.

use std::hash::Hash;
use std::rc::Rc;

use rustc_hash::FxHashMap;
use spacetimedb::Timestamp;

#[cfg(not(target_arch = "wasm32"))]
use super::lists as home;
use super::passes::Settled;
#[cfg(target_arch = "wasm32")]
use super::rows as home;
use super::sight::{Held, Keyed, List, Subject};
use super::*;

/// The map, the Instance and a strip of four grid columns.
pub(super) type StripKey = (u32, u64, i32);

pub(super) fn strip_of(column: i32) -> i32 {
    column >> 2
}

const MAX_KEYS: usize = 8_192;
const MAX_ROWS: usize = 262_144;

/// What one pass sees, against the list that it began with.
pub(super) struct Seen<'a, T: Keyed> {
    began: &'a List<T>,
    stays: Stays,
    pub(super) new: BTreeSet<T::Key>,
}

/// By their places in the list.
enum Stays {
    /// One entry for each item.
    Named(Vec<bool>),
    AllBut(BTreeSet<usize>),
}

impl<'a, T: Keyed> Seen<'a, T> {
    /// Only what the pass names stays.
    pub(super) fn nothing(began: &'a List<T>) -> Self {
        Self {
            began,
            stays: Stays::Named(vec![false; began.len()]),
            new: BTreeSet::new(),
        }
    }

    /// Everything stays that the pass does not take back.
    pub(super) fn everything(began: &'a List<T>) -> Self {
        Self {
            began,
            stays: Stays::AllBut(BTreeSet::new()),
            new: BTreeSet::new(),
        }
    }

    pub(super) fn add(&mut self, key: T::Key) {
        self.set(key, true);
    }

    pub(super) fn set(&mut self, key: T::Key, sees: bool) {
        self.set_at(key, self.began.place(key), sees);
    }

    /// `at` is what `place` returns for the key.
    pub(super) fn set_at(&mut self, key: T::Key, at: Option<usize>, sees: bool) {
        match (at, &mut self.stays) {
            (Some(at), Stays::Named(kept)) => kept[at] = sees,
            (Some(at), Stays::AllBut(lost)) if sees => drop(lost.remove(&at)),
            (Some(at), Stays::AllBut(lost)) => drop(lost.insert(at)),
            (None, _) if sees => drop(self.new.insert(key)),
            (None, _) => {}
        }
    }

    pub(super) fn gone(&self) -> Vec<&'a T> {
        let items: &'a [T] = self.began;
        match &self.stays {
            Stays::Named(kept) => {
                let items = items.iter().zip(kept).filter(|(_, kept)| !**kept);
                items.map(|(item, _)| item).collect()
            }
            Stays::AllBut(lost) => lost.iter().map(|at| &items[*at]).collect(),
        }
    }

    #[cfg(any(test, feature = "conformance_test_fixture"))]
    pub(super) fn all(&self) -> BTreeSet<T::Key> {
        let mut all: BTreeSet<_> = self.began.iter().map(T::key).collect();
        self.gone().into_iter().for_each(|item| {
            all.remove(&item.key());
        });
        all.extend(&self.new);
        all
    }
}

impl Seen<'_, Held> {
    /// Of this layer, only the Grants stay that the pass names from here on.
    pub(super) fn lose_layer(&mut self, layer: u8) {
        let of = |to| self.began.partition_point(|held| held.layer < to);
        let [first, end] = [layer, layer + 1].map(of);
        match &mut self.stays {
            Stays::Named(kept) => kept[first..end].fill(false),
            Stays::AllBut(lost) => lost.extend(first..end),
        }
    }

    /// The Grants to end and the keys to grant.
    pub(super) fn ends(self, viewer: u64) -> (Vec<AoiGrant>, BTreeSet<Subject>) {
        let gone = self.gone().iter().map(|held| held.row(viewer)).collect();
        (gone, self.new)
    }

    pub(super) fn keep_elevators(&mut self) {
        let items = self.began.iter();
        match &mut self.stays {
            Stays::Named(kept) => {
                for (held, kept) in items.zip(kept) {
                    *kept = *kept || held.elevator;
                }
            }
            Stays::AllBut(lost) => lost.retain(|at| !self.began[*at].elevator),
        }
    }
}

enum Entry<T> {
    Written(Timestamp),
    Held(Rc<T>, usize),
}

/// What was read of each key, held between calls until a write names the key.
pub(crate) struct Index<K, T> {
    entries: FxHashMap<K, Entry<T>>,
    rows: usize,
    cleared: Option<Timestamp>,
}

impl<K, T> Default for Index<K, T> {
    fn default() -> Self {
        Self {
            entries: FxHashMap::default(),
            rows: 0,
            cleared: None,
        }
    }
}

impl<K: Copy + Eq + Hash, T: std::fmt::Debug + PartialEq> Index<K, T> {
    pub(crate) fn clear(&mut self, now: Timestamp) {
        self.entries.clear();
        self.rows = 0;
        self.cleared = Some(now);
    }

    pub(crate) fn changed(&mut self, now: Timestamp, key: K) {
        if !held::host_reports() || self.cleared == Some(now) {
            return;
        }
        if self.entries.len() == MAX_KEYS {
            self.clear(now);
        } else if let Some(Entry::Held(_, len)) = self.entries.insert(key, Entry::Written(now)) {
            self.rows -= len;
        }
    }

    pub(crate) fn read(
        &mut self,
        now: Timestamp,
        key: K,
        load: impl Fn() -> T,
        len: fn(&T) -> usize,
    ) -> Rc<T> {
        if !held::host_reports() || self.cleared == Some(now) {
            return Rc::new(load());
        }
        self.cleared = None;
        match self.entries.get(&key) {
            Some(Entry::Held(rows, _)) => {
                #[cfg(feature = "conformance_test_fixture")]
                assert_eq!(
                    **rows,
                    load(),
                    "AOI AUDIT: held index differs from the table"
                );
                return rows.clone();
            }
            // The writing call can still roll back. Even a second read at its timestamp must reload.
            Some(Entry::Written(call)) if *call == now => return Rc::new(load()),
            _ => {}
        }
        let rows = Rc::new(load());
        let count = len(&rows);
        if self.entries.len() == MAX_KEYS || self.rows + count > MAX_ROWS {
            // Eviction also drops the record of this call's writes.
            self.clear(now);
        } else {
            self.entries.insert(key, Entry::Held(rows.clone(), count));
            self.rows += count;
        }
        rows
    }
}

/// How the last pass of each viewer ended. A Grant that no function here changed, and the undo of a
/// change, ends them all.
#[derive(Default)]
struct Passes {
    settled: FxHashMap<u64, Settled>,
    foreign: Option<u64>,
}

impl Passes {
    /// Whether this may hold anything at all.
    fn sync(&mut self, foreign: Option<u64>) -> bool {
        if self.foreign != foreign {
            *self = Self {
                foreign,
                ..Self::default()
            };
        }
        foreign.is_some()
    }

    fn take(&mut self, foreign: Option<u64>, viewer: u64) -> Option<Settled> {
        self.sync(foreign).then(|| self.settled.remove(&viewer))?
    }

    fn settle(&mut self, foreign: Option<u64>, viewer: u64, settled: Settled) {
        if self.sync(foreign) {
            self.settled.insert(viewer, settled);
        }
    }
}

#[derive(Default)]
struct Grants {
    passes: Passes,
    strips: Index<StripKey, Vec<AoiViewer>>,
    cameras: Index<u64, Option<AoiViewer>>,
    unwatched: Option<(u32, u64)>,
}

thread_local! {
    static GRANTS: RefCell<Grants> = RefCell::default();
}

pub(super) fn start_over() {
    GRANTS.take();
}

pub(super) fn forget(now: Timestamp) {
    GRANTS.with_borrow_mut(|rows| {
        rows.unwatched = None;
        rows.passes.settled.clear();
        rows.strips.clear(now);
        rows.cameras.clear(now);
    });
}

/// A spawn hook can bring a viewer into the Instance. Its write ends the shortcut.
pub(crate) fn populating(ctx: &ReducerContext, map: u32, instance: u64) -> impl Drop {
    struct Population;
    impl Drop for Population {
        fn drop(&mut self) {
            GRANTS.with_borrow_mut(|rows| rows.unwatched = None);
        }
    }
    let partition = (map, instance);
    let empty = ctx
        .db
        .game_aoi_viewer()
        .by_cell()
        .filter(partition)
        .next()
        .is_none();
    GRANTS.with_borrow_mut(|rows| rows.unwatched = empty.then_some(partition));
    Population
}

/// `None` when something other than a pass has changed a Grant of the viewer since its last pass.
pub(super) fn take_settled(ctx: &ReducerContext, viewer: u64) -> Option<Settled> {
    let foreign = home::foreign(ctx);
    GRANTS.with_borrow_mut(|rows| rows.passes.take(foreign, viewer))
}

pub(super) fn settle(ctx: &ReducerContext, viewer: u64, settled: Settled) {
    let foreign = home::foreign(ctx);
    GRANTS.with_borrow_mut(|rows| rows.passes.settle(foreign, viewer, settled));
}

/// No viewer knows when its last pass ended.
pub(super) fn forget_passes() {
    GRANTS.with_borrow_mut(|rows| rows.passes.settled.clear());
}

/// Something other than a pass decided about a Grant of the viewer. Its next pass asks about all.
pub(super) fn unsettle(viewer: u64) {
    passes::tick();
    GRANTS.with_borrow_mut(|rows| rows.passes.settled.remove(&viewer));
}

/// A pass of a subject used this eye of the viewer, or one away from its body.
pub(super) fn looked(viewer: u64, eye: Option<(f32, f32)>) {
    GRANTS.with_borrow_mut(|rows| {
        let settled = &mut rows.passes.settled;
        if settled
            .get(&viewer)
            .is_some_and(|last| Some(last.eye) != eye)
        {
            settled.remove(&viewer);
        }
    });
}

pub(super) fn is_settled(viewer: u64) -> bool {
    GRANTS.with_borrow(|rows| rows.passes.settled.contains_key(&viewer))
}

pub(super) fn settled_viewers() -> u64 {
    GRANTS.with_borrow(|rows| rows.passes.settled.len() as u64)
}

fn can_skip_subject(partition: (u32, u64), has_grant: impl FnOnce() -> bool) -> bool {
    GRANTS.with_borrow(|rows| rows.unwatched == Some(partition)) && !has_grant()
}

pub(super) fn unwatched(ctx: &ReducerContext, map: u32, instance: u64, subject: Subject) -> bool {
    // An outside write can leave a Grant for the next copy's GUID. Its viewer still needs DESTROY.
    let empty = can_skip_subject((map, instance), || is_seen(ctx, subject.0, subject.1));
    if empty {
        crate::pass::audit(
            "empty Instance",
            || true,
            || map_viewers(ctx, map, instance).next().is_none(),
        );
    }
    empty
}

impl AoiGrant {
    /// Only for a pair without a Grant. Native rules would replace the old one, WASM would add a row.
    pub(super) fn insert(self, ctx: &ReducerContext) -> Self {
        crate::pass::audit(
            "a pair without a Grant",
            || None,
            || grant_of(ctx, self.viewer_guid, self.layer, self.entity_guid),
        );
        home::store(ctx, self)
    }

    pub(super) fn delete(&self, ctx: &ReducerContext) {
        home::remove(ctx, self.viewer_guid, (self.layer, self.entity_guid));
    }

    pub(crate) fn set_chest_active(&self, ctx: &ReducerContext, active: bool) {
        let held = grant_of(ctx, self.viewer_guid, self.layer, self.entity_guid);
        if let Some(grant) = held {
            let chest_active = Some(active);
            home::store(
                ctx,
                Self {
                    chest_active,
                    ..grant
                },
            );
        }
    }
}

impl AoiViewer {
    fn strip(&self) -> StripKey {
        let (x, _) = grid_cell_of_id(self.cell);
        (self.map_id, self.instance_id, strip_of(x))
    }

    fn changed(&self, now: Timestamp, previous: Option<&Self>) {
        GRANTS.with_borrow_mut(|rows| {
            rows.cameras.changed(now, self.guid);
            if rows.unwatched == Some((self.map_id, self.instance_id)) {
                rows.unwatched = None;
            }
            for viewer in previous.into_iter().chain([self]) {
                rows.strips.changed(now, viewer.strip());
            }
        });
    }

    pub(super) fn store(&self, ctx: &ReducerContext) {
        let table = ctx.db.game_aoi_viewer();
        let previous = table.guid().find(self.guid);
        if previous.is_some() {
            table.guid().update(self.clone());
        } else {
            table.insert(self.clone());
        }
        self.changed(ctx.timestamp, previous.as_ref());
    }

    pub(super) fn delete(ctx: &ReducerContext, guid: u64) {
        let table = ctx.db.game_aoi_viewer();
        if let Some(old) = table.guid().find(guid) {
            table.guid().delete(guid);
            unsettle(guid);
            old.changed(ctx.timestamp, None);
        }
    }
}

// A stationary Character can still have a remote camera or lose its own Grant.
pub(super) fn camera_of(ctx: &ReducerContext, unit: &WorldEntity) -> Option<AoiViewer> {
    let load = || ctx.db.game_aoi_viewer().guid().find(unit.guid);
    if !unit.is_player() {
        return load();
    }
    GRANTS.with_borrow_mut(|rows| {
        rows.cameras
            .read(ctx.timestamp, unit.guid, load, |v| usize::from(v.is_some()))
            .as_ref()
            .clone()
    })
}

pub(crate) fn sees_unit(ctx: &ReducerContext, viewer: u64, subject: u64) -> bool {
    holds_grant(ctx, viewer, WORLD_ENTITY, subject)
}

pub(super) fn held_by(ctx: &ReducerContext, viewer: u64) -> Rc<List<Held>> {
    home::held_by(ctx, viewer)
}

/// In GUID order. A later write does not change a list that a caller holds.
pub(crate) fn viewers(ctx: &ReducerContext, layer: u8, guid: u64) -> Rc<List<u64>> {
    home::viewers_of(ctx, (layer, guid))
}

pub(crate) fn is_seen(ctx: &ReducerContext, layer: u8, guid: u64) -> bool {
    home::is_seen(ctx, (layer, guid))
}

pub(crate) fn grant_of(
    ctx: &ReducerContext,
    viewer: u64,
    layer: u8,
    guid: u64,
) -> Option<AoiGrant> {
    home::find(ctx, viewer, (layer, guid))
}

pub(crate) fn holds_grant(ctx: &ReducerContext, viewer: u64, layer: u8, guid: u64) -> bool {
    grant_of(ctx, viewer, layer, guid).is_some()
}

/// In the order (layer, GUID).
pub(crate) fn grants_of(ctx: &ReducerContext, viewer: u64) -> Vec<AoiGrant> {
    let grants = held_by(ctx, viewer);
    grants.iter().map(|held| held.row(viewer)).collect()
}

/// In the order of the viewers.
pub(crate) fn grants_on(ctx: &ReducerContext, layer: u8, guid: u64) -> Vec<AoiGrant> {
    let viewers = viewers(ctx, layer, guid);
    let grants = viewers.iter();
    grants
        .filter_map(|viewer| grant_of(ctx, *viewer, layer, guid))
        .collect()
}

/// The viewers of a strip, column by column.
pub(super) fn viewers_in_strip(ctx: &ReducerContext, key: StripKey) -> Rc<Vec<AoiViewer>> {
    let (map_id, instance_id, strip) = key;
    let load = || {
        let viewers = ctx.db.game_aoi_viewer();
        let columns = strip * 4..strip * 4 + 4;
        columns
            .flat_map(|x| {
                // Row -1 has the highest id of a column.
                let cells = grid_cell_id(x, 0)..=grid_cell_id(x, -1);
                viewers.by_cell().filter((map_id, instance_id, cells))
            })
            .collect()
    };
    GRANTS.with_borrow_mut(|rows| rows.strips.read(ctx.timestamp, key, load, Vec::len))
}

#[cfg(test)]
#[path = "grant_tests.rs"]
mod tests;
