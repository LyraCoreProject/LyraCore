use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use spacetimedb::Timestamp;

use super::*;

type SubjectKey = (u8, u64);
type Partition = (u32, u64);
type ByViewer = BTreeMap<SubjectKey, AoiGrant>;

const MAX_KEYS: usize = 8_192;
const MAX_ROWS: usize = 262_144;

enum Entry<T> {
    Written(Timestamp),
    Held(Rc<T>, usize),
}

#[derive(Default)]
struct Index<K, T> {
    entries: HashMap<K, Entry<T>>,
    rows: usize,
    cleared: Option<Timestamp>,
}

impl<K: Copy + Eq + Hash, T: std::fmt::Debug + Eq> Index<K, T> {
    fn clear(&mut self, now: Timestamp) {
        self.entries.clear();
        self.rows = 0;
        self.cleared = Some(now);
    }

    fn changed(&mut self, now: Timestamp, key: K) {
        if !held::host_reports() || self.cleared == Some(now) {
            return;
        }
        if self.entries.len() == MAX_KEYS {
            self.clear(now);
        } else if let Some(Entry::Held(_, len)) = self.entries.insert(key, Entry::Written(now)) {
            self.rows -= len;
        }
    }

    fn read(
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
    by_viewer: Index<u64, ByViewer>,
    by_subject: Index<SubjectKey, Vec<AoiGrant>>,
    cameras: Index<Partition, Vec<AoiViewer>>,
}

thread_local! {
    static GRANTS: RefCell<Grants> = RefCell::default();
}

pub(super) fn start_over() {
    GRANTS.take();
}

pub(super) fn forget(now: Timestamp) {
    GRANTS.with_borrow_mut(|rows| {
        rows.by_viewer.clear(now);
        rows.by_subject.clear(now);
        rows.cameras.clear(now);
    });
}

impl AoiGrant {
    fn changed(&self, now: Timestamp) {
        GRANTS.with_borrow_mut(|rows| {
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
    fn changed(&self, now: Timestamp, previous: Option<&Self>) {
        GRANTS.with_borrow_mut(|rows| {
            for viewer in previous.into_iter().chain([self]) {
                rows.cameras
                    .changed(now, (viewer.map_id, viewer.instance_id));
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

pub(super) fn by_viewer(ctx: &ReducerContext, guid: u64) -> Rc<ByViewer> {
    let load = || {
        ctx.db
            .game_aoi_grant()
            .by_viewer()
            .filter(guid)
            .map(|g| ((g.layer, g.entity_guid), g))
            .collect()
    };
    GRANTS.with_borrow_mut(|rows| {
        rows.by_viewer
            .read(ctx.timestamp, guid, load, BTreeMap::len)
    })
}

pub(super) fn by_subject(ctx: &ReducerContext, layer: u8, guid: u64) -> Rc<Vec<AoiGrant>> {
    let key = (layer, guid);
    // Revoke in index order, even when the viewer guids are out of order.
    let load = || ctx.db.game_aoi_grant().by_subject().filter(key).collect();
    GRANTS.with_borrow_mut(|rows| rows.by_subject.read(ctx.timestamp, key, load, Vec::len))
}

pub(super) fn cameras(ctx: &ReducerContext, map: u32, instance: u64) -> Rc<Vec<AoiViewer>> {
    let load = || map_viewers(ctx, map, instance).collect();
    GRANTS.with_borrow_mut(|rows| {
        rows.cameras
            .read(ctx.timestamp, (map, instance), load, Vec::len)
    })
}

#[cfg(test)]
#[path = "grant_tests.rs"]
mod tests;
