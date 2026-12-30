//! The Grants and the viewers, held in Module memory between calls. The tables stay the record. Each
//! write here drops the lists that it changes. [`held`] says why the writing call keeps nothing.

use std::collections::BTreeMap;
use std::hash::Hash;
use std::rc::Rc;

use rustc_hash::FxHashMap;
use spacetimedb::Timestamp;

use super::passes::Settled;
use super::*;

type SubjectKey = (u8, u64);
/// The map, the Instance and a strip of four grid columns.
pub(super) type StripKey = (u32, u64, i32);

pub(super) fn strip_of(column: i32) -> i32 {
    column >> 2
}

const MAX_KEYS: usize = 8_192;
const MAX_ROWS: usize = 262_144;

pub(super) trait Key: Copy + Ord + Hash {
    /// Whether the rows of a list are in the order of their keys.
    const SORTED: bool;
    fn of(grant: &AoiGrant) -> Self;
}

impl Key for SubjectKey {
    const SORTED: bool = true;
    fn of(grant: &AoiGrant) -> Self {
        (grant.layer, grant.entity_guid)
    }
}

/// The index gives the viewers of a subject in the order in which their DESTROY packets go out.
impl Key for u64 {
    const SORTED: bool = false;
    fn of(grant: &AoiGrant) -> Self {
        grant.viewer_guid
    }
}

/// Grants in the order in which a pass revokes them.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct List<K: Eq + Hash> {
    pub(super) rows: Vec<AoiGrant>,
    places: FxHashMap<K, usize>,
}

impl<K: Key> List<K> {
    pub(super) fn new(rows: impl Iterator<Item = AoiGrant>) -> Self {
        let mut rows: Vec<_> = rows.collect();
        let mut places = FxHashMap::default();
        if K::SORTED {
            rows.sort_by_key(K::of);
        } else {
            places = rows
                .iter()
                .enumerate()
                .map(|(at, g)| (K::of(g), at))
                .collect();
        }
        Self { rows, places }
    }

    pub(super) fn find(&self, key: K) -> Option<usize> {
        if K::SORTED {
            self.rows.binary_search_by_key(&key, K::of).ok()
        } else {
            self.places.get(&key).copied()
        }
    }

    pub(super) fn holds(&self, key: K) -> bool {
        self.find(key).is_some()
    }
}

/// What one pass sees, against the Grants that it began with.
pub(super) struct Seen<'a, K: Eq + Hash> {
    began: &'a List<K>,
    kept: Vec<bool>,
    pub(super) new: BTreeSet<K>,
}

impl<'a, K: Key> Seen<'a, K> {
    pub(super) fn nothing(began: &'a List<K>) -> Self {
        Self {
            began,
            kept: vec![false; began.rows.len()],
            new: BTreeSet::new(),
        }
    }

    /// Keeps every Grant that [`Self::drop_at`] does not name.
    pub(super) fn everything(began: &'a List<K>) -> Self {
        Self {
            kept: vec![true; began.rows.len()],
            ..Self::nothing(began)
        }
    }

    pub(super) fn drop_at(&mut self, at: usize) {
        self.kept[at] = false;
    }

    pub(super) fn add(&mut self, key: K) {
        self.add_at(key, self.began.find(key));
    }

    pub(super) fn add_at(&mut self, key: K, at: Option<usize>) {
        self.set_at(key, at, true);
    }

    /// `at` is what `find` returns for the key.
    pub(super) fn set_at(&mut self, key: K, at: Option<usize>, sees: bool) {
        match at {
            Some(at) => self.kept[at] = sees,
            None if sees => {
                self.new.insert(key);
            }
            None => {}
        }
    }

    pub(super) fn set(&mut self, key: K, sees: bool) {
        self.set_at(key, self.began.find(key), sees);
    }

    pub(super) fn gone(&self) -> impl Iterator<Item = &'a AoiGrant> + use<'_, 'a, K> {
        let rows = self.began.rows.iter().zip(&self.kept);
        rows.filter(|(_, kept)| !**kept).map(|(grant, _)| grant)
    }

    /// The Grants to end and the keys to grant.
    pub(super) fn ends(self) -> (Vec<AoiGrant>, BTreeSet<K>) {
        (self.gone().cloned().collect(), self.new)
    }

    #[cfg(any(test, feature = "conformance_test_fixture"))]
    pub(super) fn all(&self) -> BTreeSet<K> {
        let rows = self.began.rows.iter().zip(&self.kept);
        let kept = rows
            .filter(|(_, kept)| **kept)
            .map(|(grant, _)| K::of(grant));
        kept.chain(self.new.iter().copied()).collect()
    }
}

impl<'a> Seen<'a, u64> {
    /// The Grants of some viewers stay whatever the pass finds.
    pub(super) fn keeping(began: &'a List<u64>, stays: impl Fn(u64) -> bool) -> Self {
        let mut seen = Self::nothing(began);
        for (grant, kept) in began.rows.iter().zip(&mut seen.kept) {
            *kept = stays(grant.viewer_guid);
        }
        seen
    }
}

impl<'a> Seen<'a, SubjectKey> {
    /// Every Grant of a unit or a GameObject stays that the pass does not take back.
    pub(super) fn units_and_objects_of(began: &'a List<SubjectKey>) -> Self {
        let stay = began.rows.partition_point(|row| row.layer <= GAME_OBJECT);
        let mut seen = Self::nothing(began);
        seen.kept[..stay].fill(true);
        seen
    }

    pub(super) fn keep_elevators(&mut self) {
        for (grant, kept) in self.began.rows.iter().zip(&mut self.kept) {
            *kept = *kept || grant.elevator;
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

/// The Grants of each viewer, kept through the writes of [`AoiGrant`]. Any other write to the table,
/// and the undo of a write, moves its revision past the one known here.
#[derive(Default)]
struct ViewerLists {
    lists: FxHashMap<u64, Rc<List<SubjectKey>>>,
    rows: usize,
    revision: Option<u64>,
    settled: FxHashMap<u64, Settled>,
}

impl ViewerLists {
    /// Whether this may hold lists at all.
    fn sync(&mut self, revision: Option<u64>) -> bool {
        if self.revision != revision || self.rows > MAX_ROWS {
            *self = Self {
                revision,
                ..Self::default()
            };
        }
        revision.is_some()
    }

    fn read(
        &mut self,
        revision: Option<u64>,
        viewer: u64,
        load: impl FnOnce() -> List<SubjectKey>,
    ) -> Rc<List<SubjectKey>> {
        if !self.sync(revision) {
            return Rc::new(load());
        }
        let list = self.lists.entry(viewer).or_insert_with(|| {
            let list = Rc::new(load());
            self.rows += list.rows.len();
            list
        });
        list.clone()
    }

    fn written(&mut self, [before, after]: [Option<u64>; 2], grant: &AoiGrant, stays: bool) {
        if !self.sync(before) {
            return;
        }
        self.revision = after;
        let Some(list) = self.lists.get_mut(&grant.viewer_guid) else {
            return;
        };
        let rows = &mut Rc::make_mut(list).rows;
        self.rows -= rows.len();
        match (
            rows.binary_search_by_key(&Key::of(grant), SubjectKey::of),
            stays,
        ) {
            (Ok(at), true) => rows[at] = grant.clone(),
            (Ok(at), false) => drop(rows.remove(at)),
            (Err(at), true) => rows.insert(at, grant.clone()),
            (Err(_), false) => {}
        }
        self.rows += rows.len();
    }

    fn take_settled(&mut self, revision: Option<u64>, viewer: u64) -> Option<Settled> {
        self.sync(revision).then(|| self.settled.remove(&viewer))?
    }

    fn settle(&mut self, revision: Option<u64>, viewer: u64, settled: Settled) {
        if self.sync(revision) {
            self.settled.insert(viewer, settled);
        }
    }
}

/// The viewers that no pass has settled: ghosts, flyers, far cameras. A walker asks each one near.
#[derive(Default)]
struct Unsettled {
    /// Of the viewers, when this last held all of them.
    revision: Option<u64>,
    /// `None` where the row has to be read.
    viewers: BTreeMap<u64, Option<AoiViewer>>,
}

impl Unsettled {
    /// Also reads the viewers again after a write, or an undo, that went past [`AoiViewer::store`].
    fn sync(&mut self, ctx: &ReducerContext, settled: &FxHashMap<u64, Settled>) -> bool {
        let table = ctx.db.game_aoi_viewer();
        let revision = table.revision();
        let all = (settled.len() + self.viewers.len()) as u64 == table.count();
        if self.revision != revision || !all {
            let open = table.iter().filter(|v| !settled.contains_key(&v.guid));
            self.viewers = open.map(|viewer| (viewer.guid, Some(viewer))).collect();
            self.revision = revision;
        }
        revision.is_some()
    }

    /// A write by a function of [`AoiViewer`], with the revisions before and after it.
    fn written(&mut self, [before, after]: [Option<u64>; 2]) {
        if self.revision == before {
            self.revision = after;
        }
    }
}

#[derive(Default)]
struct Grants {
    of_viewers: ViewerLists,
    unsettled: Unsettled,
    by_subject: Index<SubjectKey, List<u64>>,
    strips: Index<StripKey, Vec<AoiViewer>>,
    cameras: Index<u64, Option<AoiViewer>>,
    self_grants: Index<u64, bool>,
    unwatched: Option<(u32, u64)>,
}

impl Grants {
    fn unsettle(&mut self, viewer: u64) {
        if self.of_viewers.settled.remove(&viewer).is_some() {
            self.unsettled.viewers.insert(viewer, None);
        }
    }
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
        rows.of_viewers.settled.clear();
        rows.by_subject.clear(now);
        rows.strips.clear(now);
        rows.cameras.clear(now);
        rows.self_grants.clear(now);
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
    GRANTS.with_borrow_mut(|rows| {
        let settled = rows.of_viewers.take_settled(revision, viewer);
        if settled.is_some() {
            rows.unsettled.viewers.insert(viewer, None);
        }
        settled
    })
}

pub(super) fn settle(ctx: &ReducerContext, viewer: u64, settled: Settled) {
    let revision = ctx.db.game_aoi_grant().revision();
    GRANTS.with_borrow_mut(|rows| {
        rows.of_viewers.settle(revision, viewer, settled);
        rows.unsettled.viewers.remove(&viewer);
    });
}

/// The viewers that no pass has settled. `None` when the tables cannot tell.
pub(super) fn unsettled(ctx: &ReducerContext) -> Option<Vec<AoiViewer>> {
    let grants = ctx.db.game_aoi_grant().revision();
    GRANTS.with_borrow_mut(|rows| {
        let known = rows.of_viewers.sync(grants);
        if !known || !rows.unsettled.sync(ctx, &rows.of_viewers.settled) {
            return None;
        }
        let viewers = rows.unsettled.viewers.iter_mut();
        let table = ctx.db.game_aoi_viewer().guid();
        let row = |(guid, viewer): (&u64, &mut Option<AoiViewer>)| {
            if viewer.is_none() {
                *viewer = table.find(*guid);
            }
            viewer.clone()
        };
        Some(viewers.filter_map(row).collect())
    })
}

/// How the last pass of a viewer ended, as [`take_settled`] would tell.
pub(super) fn settled(ctx: &ReducerContext, viewer: u64) -> Option<Settled> {
    let revision = ctx.db.game_aoi_grant().revision();
    GRANTS.with_borrow_mut(|rows| {
        let held = &mut rows.of_viewers;
        held.sync(revision)
            .then(|| held.settled.get(&viewer).copied())?
    })
}

/// No viewer knows when its last pass ended.
pub(super) fn forget_passes() {
    GRANTS.with_borrow_mut(|rows| rows.of_viewers.settled.clear());
}

/// Something other than a pass decided about a Grant of the viewer. Its next pass asks about all.
pub(super) fn unsettle(viewer: u64) {
    passes::tick();
    GRANTS.with_borrow_mut(|rows| rows.unsettle(viewer));
}

/// A pass of a subject used this eye of the viewer, or one away from its body.
pub(super) fn looked(viewer: u64, eye: Option<(f32, f32)>) {
    GRANTS.with_borrow_mut(|rows| {
        let last = rows.of_viewers.settled.get(&viewer);
        if last.is_some_and(|last| Some(last.eye) != eye) {
            rows.unsettle(viewer);
        }
    });
}

pub(super) fn is_settled(viewer: u64) -> bool {
    GRANTS.with_borrow(|rows| rows.of_viewers.settled.contains_key(&viewer))
}

pub(super) fn settled_viewers() -> u64 {
    GRANTS.with_borrow(|rows| rows.of_viewers.settled.len() as u64)
}

fn can_skip_subject(partition: (u32, u64), has_grant: impl FnOnce() -> bool) -> bool {
    GRANTS.with_borrow(|rows| rows.unwatched == Some(partition)) && !has_grant()
}

pub(super) fn unwatched(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    subject: SubjectKey,
) -> bool {
    // An outside write can leave a Grant for the next copy's GUID. Its viewer still needs DESTROY.
    let empty = can_skip_subject((map, instance), || {
        ctx.db
            .game_aoi_grant()
            .by_subject()
            .filter(subject)
            .next()
            .is_some()
    });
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
        GRANTS.with_borrow_mut(|rows| {
            if self.layer == WORLD_ENTITY && self.viewer_guid == self.entity_guid {
                rows.self_grants.changed(now, self.viewer_guid);
            }
            rows.by_subject.changed(now, (self.layer, self.entity_guid));
        });
    }

    /// Every write to a Grant goes through here. `write` returns the row that stays.
    fn write(&self, ctx: &ReducerContext, write: impl FnOnce() -> Option<Self>) -> Option<Self> {
        let table = ctx.db.game_aoi_grant();
        let before = table.revision();
        let stays = write();
        let grant = stays.as_ref().unwrap_or(self);
        grant.changed(ctx.timestamp);
        let revisions = [before, table.revision()];
        GRANTS.with_borrow_mut(|rows| rows.of_viewers.written(revisions, grant, stays.is_some()));
        stays
    }

    pub(super) fn insert(self, ctx: &ReducerContext) -> Self {
        let row = self.clone();
        self.write(ctx, || Some(ctx.db.game_aoi_grant().insert(row)))
            .expect("the inserted row stays")
    }

    pub(super) fn delete(&self, ctx: &ReducerContext) {
        self.write(ctx, || {
            ctx.db.game_aoi_grant().id().delete(self.id);
            None
        });
    }

    pub(crate) fn set_chest_active(&self, ctx: &ReducerContext, active: bool) {
        let row = Self {
            chest_active: Some(active),
            ..*self
        };
        self.write(ctx, || Some(ctx.db.game_aoi_grant().id().update(row)));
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
        let before = table.revision();
        let previous = table.guid().find(self.guid);
        if previous.is_some() {
            table.guid().update(self.clone());
        } else {
            table.insert(self.clone());
        }
        self.changed(ctx.timestamp, previous.as_ref());
        GRANTS.with_borrow_mut(|rows| {
            rows.unsettled.written([before, table.revision()]);
            if !rows.of_viewers.settled.contains_key(&self.guid) {
                let viewer = Some(self.clone());
                rows.unsettled.viewers.insert(self.guid, viewer);
            }
        });
    }

    pub(super) fn delete(ctx: &ReducerContext, guid: u64) {
        let table = ctx.db.game_aoi_viewer();
        let before = table.revision();
        if let Some(old) = table.guid().find(guid) {
            table.guid().delete(guid);
            unsettle(guid);
            old.changed(ctx.timestamp, None);
            GRANTS.with_borrow_mut(|rows| {
                rows.unsettled.written([before, table.revision()]);
                rows.unsettled.viewers.remove(&guid);
            });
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
    let load = || player_grant(ctx, viewer, subject).is_some();
    if viewer != subject {
        return load();
    }
    GRANTS.with_borrow_mut(|rows| {
        *rows
            .self_grants
            .read(ctx.timestamp, viewer, load, |v| usize::from(*v))
    })
}

pub(super) fn by_viewer(ctx: &ReducerContext, guid: u64) -> Rc<List<SubjectKey>> {
    let table = ctx.db.game_aoi_grant();
    let load = || List::new(table.by_viewer().filter(guid));
    let revision = table.revision();
    let list = GRANTS.with_borrow_mut(|rows| rows.of_viewers.read(revision, guid, load));
    crate::pass::audit("Grants of a viewer", || (*list).clone(), load);
    list
}

pub(super) fn by_subject(ctx: &ReducerContext, layer: u8, guid: u64) -> Rc<List<u64>> {
    let key = (layer, guid);
    let load = || List::new(ctx.db.game_aoi_grant().by_subject().filter(key));
    GRANTS.with_borrow_mut(|rows| {
        rows.by_subject
            .read(ctx.timestamp, key, load, |list| list.rows.len())
    })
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
