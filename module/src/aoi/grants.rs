//! The Grants and the viewers, held in Module memory between calls. The tables stay the record. Each
//! write here drops the lists that it changes. [`held`] says why the writing call keeps nothing.

use std::hash::Hash;
use std::rc::Rc;

use rustc_hash::FxHashMap;
use spacetimedb::Timestamp;

use super::passes::Settled;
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
    kept: Vec<bool>,
    pub(super) new: BTreeSet<T::Key>,
}

impl<'a, T: Keyed> Seen<'a, T> {
    pub(super) fn nothing(began: &'a List<T>) -> Self {
        Self {
            began,
            kept: vec![false; began.len()],
            new: BTreeSet::new(),
        }
    }

    /// Everything stays that the pass does not take back.
    pub(super) fn everything(began: &'a List<T>) -> Self {
        Self {
            kept: vec![true; began.len()],
            ..Self::nothing(began)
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
        match at {
            Some(at) => self.kept[at] = sees,
            None if sees => {
                self.new.insert(key);
            }
            None => {}
        }
    }

    pub(super) fn gone(&self) -> impl Iterator<Item = &'a T> + use<'_, 'a, T> {
        let items = self.began.iter().zip(&self.kept);
        items.filter(|(_, kept)| !**kept).map(|(item, _)| item)
    }

    #[cfg(any(test, feature = "conformance_test_fixture"))]
    pub(super) fn all(&self) -> BTreeSet<T::Key> {
        let items = self.began.iter().zip(&self.kept);
        let kept = items.filter(|(_, kept)| **kept).map(|(item, _)| item.key());
        kept.chain(self.new.iter().copied()).collect()
    }
}

impl<'a> Seen<'a, u64> {
    /// The Grants of some viewers stay whatever the pass finds.
    pub(super) fn keeping(began: &'a List<u64>, stays: impl Fn(u64) -> bool) -> Self {
        Self {
            kept: began.iter().map(|viewer| stays(*viewer)).collect(),
            ..Self::nothing(began)
        }
    }
}

impl<'a> Seen<'a, Held> {
    /// Every Grant of a unit or a GameObject stays that the pass does not take back.
    pub(super) fn units_and_objects_of(began: &'a List<Held>) -> Self {
        let stay = began.partition_point(|held| held.layer <= GAME_OBJECT);
        let mut seen = Self::nothing(began);
        seen.kept[..stay].fill(true);
        seen
    }

    /// The Grants to end and the keys to grant.
    pub(super) fn ends(self, viewer: u64) -> (Vec<AoiGrant>, BTreeSet<(u8, u64)>) {
        let gone = self.gone().map(|held| held.row(viewer)).collect();
        (gone, self.new)
    }

    pub(super) fn keep_elevators(&mut self) {
        for (held, kept) in self.began.iter().zip(&mut self.kept) {
            *kept = *kept || held.elevator;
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

/// How the last pass of each viewer ended. Any write to the table that is not one of [`AoiGrant`],
/// and the undo of a write, moves its revision past the one known here.
#[derive(Default)]
struct Passes {
    settled: FxHashMap<u64, Settled>,
    revision: Option<u64>,
}

impl Passes {
    /// Whether this may hold anything at all.
    fn sync(&mut self, revision: Option<u64>) -> bool {
        if self.revision != revision {
            *self = Self {
                revision,
                ..Self::default()
            };
        }
        revision.is_some()
    }

    fn written(&mut self, [before, after]: [Option<u64>; 2]) {
        if self.sync(before) {
            self.revision = after;
        }
    }

    fn take(&mut self, revision: Option<u64>, viewer: u64) -> Option<Settled> {
        self.sync(revision).then(|| self.settled.remove(&viewer))?
    }

    fn settle(&mut self, revision: Option<u64>, viewer: u64, settled: Settled) {
        if self.sync(revision) {
            self.settled.insert(viewer, settled);
        }
    }
}

#[derive(Default)]
struct Grants {
    passes: Passes,
    viewers: Index<Subject, List<u64>>,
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
        rows.viewers.clear(now);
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
    let revision = ctx.db.game_aoi_grant().revision();
    GRANTS.with_borrow_mut(|rows| rows.passes.take(revision, viewer))
}

pub(super) fn settle(ctx: &ReducerContext, viewer: u64, settled: Settled) {
    let revision = ctx.db.game_aoi_grant().revision();
    GRANTS.with_borrow_mut(|rows| rows.passes.settle(revision, viewer, settled));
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
    fn changed(&self, now: Timestamp) {
        let subject = (self.layer, self.entity_guid);
        GRANTS.with_borrow_mut(|rows| rows.viewers.changed(now, subject));
    }

    /// Every write to a Grant goes through here.
    fn write<T>(&self, ctx: &ReducerContext, write: impl FnOnce() -> T) -> T {
        let table = ctx.db.game_aoi_grant();
        let before = table.revision();
        let written = write();
        self.changed(ctx.timestamp);
        let revisions = [before, table.revision()];
        GRANTS.with_borrow_mut(|rows| rows.passes.written(revisions));
        written
    }

    pub(super) fn insert(self, ctx: &ReducerContext) -> Self {
        let row = self.clone();
        self.write(ctx, || ctx.db.game_aoi_grant().insert(row))
    }

    pub(super) fn delete(&self, ctx: &ReducerContext) {
        self.write(ctx, || {
            let grants = ctx.db.game_aoi_grant();
            grants.by_viewer().delete(self.pair())
        });
    }

    pub(crate) fn set_chest_active(&self, ctx: &ReducerContext, active: bool) {
        self.write(ctx, || {
            let grants = ctx.db.game_aoi_grant();
            for row in grants.by_viewer().filter(self.pair()) {
                grants.id().update(Self {
                    chest_active: Some(active),
                    ..row
                });
            }
        });
    }

    fn pair(&self) -> (u64, u8, u64) {
        (self.viewer_guid, self.layer, self.entity_guid)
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
    // A Character asks for its own Grant with each change of its health.
    if viewer == subject {
        return viewers(ctx, WORLD_ENTITY, subject).holds(viewer);
    }
    holds_grant(ctx, viewer, WORLD_ENTITY, subject)
}

pub(super) fn held_by(ctx: &ReducerContext, viewer: u64) -> Rc<List<Held>> {
    let grants = ctx.db.game_aoi_grant().by_viewer().filter(viewer);
    Rc::new(grants.map(|grant| Held::new(&grant)).collect())
}

/// In GUID order. A later write does not change a list that a caller holds.
pub(crate) fn viewers(ctx: &ReducerContext, layer: u8, guid: u64) -> Rc<List<u64>> {
    let key = (layer, guid);
    let grants = ctx.db.game_aoi_grant();
    let load = || {
        let grants = grants.by_subject().filter(key);
        grants.map(|grant| grant.viewer_guid).collect()
    };
    GRANTS.with_borrow_mut(|rows| {
        let len = |viewers: &List<u64>| viewers.len();
        rows.viewers.read(ctx.timestamp, key, load, len)
    })
}

pub(crate) fn is_seen(ctx: &ReducerContext, layer: u8, guid: u64) -> bool {
    let grants = ctx.db.game_aoi_grant();
    let seen = grants.by_subject().filter((layer, guid)).next().is_some();
    seen
}

pub(crate) fn grant_of(
    ctx: &ReducerContext,
    viewer: u64,
    layer: u8,
    guid: u64,
) -> Option<AoiGrant> {
    let grants = ctx.db.game_aoi_grant();
    let grant = grants.by_viewer().filter((viewer, layer, guid)).next();
    grant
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
