//! The Grants and the viewers, held in Module memory between calls. The tables stay the record. Each
//! write here drops the lists that it changes. [`held`] says why the writing call keeps nothing.

use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use spacetimedb::Timestamp;

use super::*;

type SubjectKey = (u8, u64);
/// The map, the Instance and one grid column.
type ColumnKey = (u32, u64, i32);

const MAX_KEYS: usize = 8_192;
const MAX_ROWS: usize = 262_144;

/// Grants in the order in which a pass revokes them.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct List<K: Eq + Hash> {
    pub(super) rows: Vec<AoiGrant>,
    places: HashMap<K, usize>,
}

impl<K: Copy + Ord + Hash> List<K> {
    fn new(rows: Vec<AoiGrant>, key: impl Fn(&AoiGrant) -> K) -> Self {
        let places = rows.iter().enumerate().map(|(at, g)| (key(g), at));
        Self {
            places: places.collect(),
            rows,
        }
    }

    pub(super) fn find(&self, key: K) -> Option<usize> {
        self.places.get(&key).copied()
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

impl<'a, K: Copy + Ord + Hash> Seen<'a, K> {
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

    /// `at` is what `find` returns for the key.
    pub(super) fn add_at(&mut self, key: K, at: Option<usize>) {
        match at {
            Some(at) => self.kept[at] = true,
            None => {
                self.new.insert(key);
            }
        }
    }

    pub(super) fn gone(&self) -> impl Iterator<Item = &'a AoiGrant> + use<'_, 'a, K> {
        let rows = self.began.rows.iter().zip(&self.kept);
        rows.filter(|(_, kept)| !**kept).map(|(grant, _)| grant)
    }

    #[cfg(any(test, feature = "conformance_test_fixture"))]
    pub(super) fn all(&self) -> BTreeSet<K> {
        let places = self.began.places.iter();
        let kept = places
            .filter(|(_, at)| self.kept[**at])
            .map(|(&key, _)| key);
        kept.chain(self.new.iter().copied()).collect()
    }
}

impl Seen<'_, SubjectKey> {
    pub(super) fn keep_elevators(&mut self) {
        for grant in self.began.rows.iter().filter(|grant| grant.elevator) {
            self.add((GAME_OBJECT, grant.entity_guid));
        }
    }
}

fn of_viewer(rows: impl Iterator<Item = AoiGrant>) -> List<SubjectKey> {
    let key = |grant: &AoiGrant| (grant.layer, grant.entity_guid);
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_key(key);
    List::new(rows, key)
}

/// Keeps the order of the index, in which the viewers' DESTROY packets go out.
fn of_subject(rows: impl Iterator<Item = AoiGrant>) -> List<u64> {
    List::new(rows.collect(), |grant| grant.viewer_guid)
}

enum Entry<T> {
    Written(Timestamp),
    Held(Rc<T>, usize),
}

/// What was read of each key, held between calls until a write names the key.
#[derive(Default)]
pub(crate) struct Index<K, T> {
    entries: HashMap<K, Entry<T>>,
    rows: usize,
    cleared: Option<Timestamp>,
}

impl<K: Copy + Eq + Hash, T: std::fmt::Debug + Eq> Index<K, T> {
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

#[derive(Default)]
struct Grants {
    by_viewer: Index<u64, List<SubjectKey>>,
    by_subject: Index<SubjectKey, List<u64>>,
    columns: Index<ColumnKey, Vec<AoiViewer>>,
    cameras: Index<u64, Option<AoiViewer>>,
    self_grants: Index<u64, bool>,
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
        rows.by_viewer.clear(now);
        rows.by_subject.clear(now);
        rows.columns.clear(now);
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
            rows.by_viewer.changed(now, self.viewer_guid);
            rows.by_subject.changed(now, (self.layer, self.entity_guid));
        });
    }

    pub(super) fn insert(self, ctx: &ReducerContext) -> Self {
        let grant = ctx.db.game_aoi_grant().insert(self);
        grant.changed(ctx.timestamp);
        grant
    }

    pub(super) fn delete(&self, ctx: &ReducerContext) {
        ctx.db.game_aoi_grant().id().delete(self.id);
        self.changed(ctx.timestamp);
    }

    pub(crate) fn set_chest_active(&self, ctx: &ReducerContext, active: bool) {
        ctx.db.game_aoi_grant().id().update(Self {
            chest_active: Some(active),
            ..*self
        });
        self.changed(ctx.timestamp);
    }
}

impl AoiViewer {
    fn column(&self) -> ColumnKey {
        (self.map_id, self.instance_id, grid_cell_of_id(self.cell).0)
    }

    fn changed(&self, now: Timestamp, previous: Option<&Self>) {
        GRANTS.with_borrow_mut(|rows| {
            rows.cameras.changed(now, self.guid);
            if rows.unwatched == Some((self.map_id, self.instance_id)) {
                rows.unwatched = None;
            }
            for viewer in previous.into_iter().chain([self]) {
                rows.columns.changed(now, viewer.column());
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
    let load = || of_viewer(ctx.db.game_aoi_grant().by_viewer().filter(guid));
    GRANTS.with_borrow_mut(|rows| {
        rows.by_viewer
            .read(ctx.timestamp, guid, load, |list| list.rows.len())
    })
}

pub(super) fn by_subject(ctx: &ReducerContext, layer: u8, guid: u64) -> Rc<List<u64>> {
    let key = (layer, guid);
    let load = || of_subject(ctx.db.game_aoi_grant().by_subject().filter(key));
    GRANTS.with_borrow_mut(|rows| {
        rows.by_subject
            .read(ctx.timestamp, key, load, |list| list.rows.len())
    })
}

pub(super) fn viewers_in_column(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: i32,
) -> Rc<Vec<AoiViewer>> {
    let load = || {
        // Row -1 has the highest id of a column.
        let cells = grid_cell_id(x, 0)..=grid_cell_id(x, -1);
        let viewers = ctx.db.game_aoi_viewer();
        let column = viewers.by_cell().filter((map_id, instance_id, cells));
        column.collect()
    };
    let key = (map_id, instance_id, x);
    GRANTS.with_borrow_mut(|rows| rows.columns.read(ctx.timestamp, key, load, Vec::len))
}

#[cfg(test)]
#[path = "grant_tests.rs"]
mod tests;
