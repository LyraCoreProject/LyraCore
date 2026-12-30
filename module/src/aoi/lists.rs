//! The Grants on the Native Host: docs/architecture.md#the-sight-lists. `rows.rs` has the same functions.
//!
//! These lists are the only home of the Grants, and `game_aoi_grant` shows them as rows. A Grant says what
//! the client was told, so no other table can bring a lost one back.

use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};
use spacetimedb::native::live::{Home, HomeTable};
use spacetimedb::Errno;

use super::sight::{Held, Keyed, List, Subject};
use super::*;

/// Grows with each change that no function here made: an undo, SQL or a reload.
pub(super) fn foreign(ctx: &ReducerContext) -> Option<u64> {
    Some(ctx.db.game_aoi_grant().home(|lists| lists.foreign))
}

pub(super) fn held_by(ctx: &ReducerContext, viewer: u64) -> Rc<List<Held>> {
    ctx.db
        .game_aoi_grant()
        .home(|lists| lists.grants_of(viewer))
}

pub(super) fn viewers_of(ctx: &ReducerContext, subject: Subject) -> Rc<List<u64>> {
    ctx.db
        .game_aoi_grant()
        .home(|lists| lists.viewers_of(subject))
}

pub(super) fn is_seen(ctx: &ReducerContext, subject: Subject) -> bool {
    ctx.db.game_aoi_grant().home(|lists| lists.is_seen(subject))
}

pub(super) fn find(ctx: &ReducerContext, viewer: u64, subject: Subject) -> Option<AoiGrant> {
    let held = ctx
        .db
        .game_aoi_grant()
        .home(|lists| lists.find(viewer, subject));
    held.map(|held| held.row(viewer))
}

/// A new Grant has the id 0 and gets one from the sequence that SQL uses too.
pub(super) fn store(ctx: &ReducerContext, mut grant: AoiGrant) -> AoiGrant {
    let table = ctx.db.game_aoi_grant();
    while grant.id == 0 {
        let new = table.numbered(grant.clone());
        if table.home(|lists| !lists.foreign_ids.contains(&new.id)) {
            grant = new;
        }
    }
    table.home_mut(|lists| lists.insert(&grant));
    grant
}

pub(super) fn remove(ctx: &ReducerContext, viewer: u64, subject: Subject) {
    ctx.db
        .game_aoi_grant()
        .home_mut(|lists| lists.remove(viewer, subject));
}

/// `None` if a list cannot give this row back, because its id is zero or needs more than five bytes.
fn held(grant: &AoiGrant) -> Option<Held> {
    let held = Held::new(grant);
    (grant.id != 0 && held.row(grant.viewer_guid) == *grant).then_some(held)
}

/// The Grant of one pair before a write.
struct Change {
    viewer: u64,
    subject: Subject,
    before: Option<Held>,
}

/// A reader shares a list, and a write then changes a copy. So a pass can revoke while it walks.
#[derive(Default)]
pub struct Lists {
    /// What each viewer sees, in the order of the subjects.
    grants: FxHashMap<u64, Rc<List<Held>>>,
    /// The viewers of each subject, in the order of their GUIDs.
    viewers: FxHashMap<Subject, Rc<List<u64>>>,
    /// What this call wrote, the latest last.
    journal: Vec<Change>,
    /// The ids of the rows from SQL and from a reload. No new Grant gets one of them.
    foreign_ids: FxHashSet<u64>,
    foreign: u64,
}

impl Lists {
    pub(super) fn grants_of(&self, viewer: u64) -> Rc<List<Held>> {
        self.grants.get(&viewer).cloned().unwrap_or_default()
    }

    pub(super) fn viewers_of(&self, subject: Subject) -> Rc<List<u64>> {
        self.viewers.get(&subject).cloned().unwrap_or_default()
    }

    pub(super) fn is_seen(&self, subject: Subject) -> bool {
        self.viewers.contains_key(&subject)
    }

    pub(super) fn find(&self, viewer: u64, subject: Subject) -> Option<Held> {
        let grants = self.grants.get(&viewer)?;
        grants.place(subject).map(|at| grants[at])
    }

    pub(super) fn insert(&mut self, grant: &AoiGrant) {
        let held = held(grant).expect("a Grant with an id of five bytes");
        self.record(grant.viewer_guid, held.key(), Some(held));
    }

    pub(super) fn remove(&mut self, viewer: u64, subject: Subject) {
        self.record(viewer, subject, None);
    }

    fn record(&mut self, viewer: u64, subject: Subject, after: Option<Held>) {
        let before = self.find(viewer, subject);
        // First, so that an undo also repairs a write that stopped half way.
        self.journal.push(Change {
            viewer,
            subject,
            before,
        });
        self.put(viewer, subject, after);
    }

    /// Sets both sides of a pair, whatever each side held.
    fn put(&mut self, viewer: u64, subject: Subject, grant: Option<Held>) {
        let grants = Rc::make_mut(self.grants.entry(viewer).or_default());
        grants.set(subject, grant);
        if grants.is_empty() {
            self.grants.remove(&viewer);
        }
        #[cfg(test)]
        tests::between_the_sides();
        let viewers = Rc::make_mut(self.viewers.entry(subject).or_default());
        viewers.set(viewer, grant.map(|_| viewer));
        if viewers.is_empty() {
            self.viewers.remove(&subject);
        }
    }
}

impl Home for Lists {
    type Row = AoiGrant;

    /// By viewer and subject.
    fn all(&self, each: &mut dyn FnMut(&AoiGrant)) {
        let mut viewers: Vec<_> = self.grants.iter().collect();
        viewers.sort_unstable_by_key(|(viewer, _)| **viewer);
        for (viewer, grants) in viewers {
            grants.iter().for_each(|held| each(&held.row(*viewer)));
        }
    }

    /// The store has checked that no other row has the id.
    fn write(&mut self, before: Option<&AoiGrant>, after: Option<&AoiGrant>) -> Result<(), Errno> {
        self.foreign += 1;
        if let Some(old) = before {
            self.remove(old.viewer_guid, (old.layer, old.entity_guid));
        }
        let Some(new) = after else { return Ok(()) };
        let held = held(new).ok_or(Errno::AUTO_INC_OVERFLOW)?;
        if self.find(new.viewer_guid, held.key()).is_some() {
            return Err(Errno::UNIQUE_ALREADY_EXISTS);
        }
        self.foreign_ids.insert(new.id);
        self.record(new.viewer_guid, held.key(), Some(held));
        Ok(())
    }

    fn changes(&self, each: &mut dyn FnMut(Option<&AoiGrant>, Option<&AoiGrant>)) {
        let mut told = FxHashSet::default();
        for change in &self.journal {
            let after = self.find(change.viewer, change.subject);
            // The first change of a pair has the Grant from before the call.
            if told.insert((change.viewer, change.subject)) && change.before != after {
                let row = |held: Option<Held>| held.map(|held| held.row(change.viewer));
                each(row(change.before).as_ref(), row(after).as_ref());
            }
        }
    }

    fn end(&mut self, commit: bool) {
        if commit {
            return self.journal.clear();
        }
        self.foreign += u64::from(!self.journal.is_empty());
        while let Some(change) = self.journal.pop() {
            self.put(change.viewer, change.subject, change.before);
        }
    }
}

#[cfg(test)]
#[path = "lists_tests.rs"]
mod tests;
