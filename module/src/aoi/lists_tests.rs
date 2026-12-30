use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use super::*;

type Rows = BTreeMap<(u64, Subject), AoiGrant>;

fn grant(viewer: u64, layer: u8, guid: u64) -> AoiGrant {
    AoiGrant {
        id: 0,
        viewer_guid: viewer,
        layer,
        entity_guid: guid,
        chest_active: None,
        elevator: false,
    }
}

/// As `store` does it, with numbers of its own.
fn add(lists: &mut Lists, grant: &AoiGrant) -> AoiGrant {
    thread_local!(static LAST: Cell<u64> = const { Cell::new(0) });
    let mut grant = grant.clone();
    if grant.id == 0 {
        LAST.set(LAST.get() + 1);
        grant.id = LAST.get();
    }
    lists.insert(&grant);
    grant
}

thread_local!(static STOP: Cell<bool> = const { Cell::new(false) });

/// Runs in each write, when the viewer has its new list and the subject still has its old one.
pub(super) fn between_the_sides() {
    assert!(!STOP.take(), "stopped between the two sides");
}

fn rows_of(lists: &Lists) -> Vec<AoiGrant> {
    let mut rows = Vec::new();
    lists.all(&mut |row| rows.push(row.clone()));
    rows
}

/// Numbers that differ from each other, and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % end
    }
}

/// Both sides of the lists say what the rows say, in order, and no empty list is left.
fn assert_shows(lists: &Lists, rows: &Rows) {
    assert!(rows_of(lists).iter().eq(rows.values()), "the Grants differ");
    let mut viewers = BTreeMap::<Subject, Vec<u64>>::new();
    for (viewer, subject) in rows.keys() {
        viewers.entry(*subject).or_default().push(*viewer);
    }
    assert_eq!(
        lists.viewers.len(),
        viewers.len(),
        "a subject too many or too few"
    );
    for (subject, viewers) in viewers {
        assert!(lists.is_seen(subject));
        assert_eq!(
            **lists.viewers_of(subject),
            *viewers,
            "the viewers of {subject:?}"
        );
    }
    assert!(lists.grants.values().all(|grants| !grants.is_empty()));
}

/// A reader of the table hears of each row once, and only of one that the call left as another.
fn assert_tells(lists: &Lists, before: &Rows, after: &Rows) {
    let mut told = BTreeMap::new();
    lists.changes(&mut |before, after| {
        let row = before.or(after).unwrap();
        let pair = (row.viewer_guid, (row.layer, row.entity_guid));
        let twice = told.insert(pair, (before.cloned(), after.cloned()));
        assert!(twice.is_none(), "{pair:?} came twice");
    });
    let pairs: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    let ends = pairs.into_iter().map(|pair| {
        (
            pair,
            (before.get(&pair).cloned(), after.get(&pair).cloned()),
        )
    });
    assert!(told
        .into_iter()
        .eq(ends.filter(|(_, (before, after))| before != after)));
}

/// Writes to a few pairs again and again, so that one call meets the same pair more than once.
fn write_at_random(lists: &mut Lists, rows: &mut Rows, numbers: &mut Numbers) {
    let (viewer, layer, guid) = (numbers.below(4), numbers.below(3) as u8, numbers.below(5));
    let key = (viewer, (layer, guid));
    if numbers.below(3) == 0 {
        lists.remove(viewer, (layer, guid));
        rows.remove(&key);
        return;
    }
    let old = rows.get(&key).cloned();
    let new = AoiGrant {
        chest_active: [None, Some(false), Some(true)][numbers.below(3) as usize],
        elevator: numbers.below(2) == 0,
        ..old.unwrap_or(grant(viewer, layer, guid))
    };
    rows.insert(key, add(lists, &new));
}

#[test]
fn an_undo_brings_back_the_lists_of_the_last_commit_and_a_commit_keeps_the_new_ones() {
    let mut numbers = Numbers(1);
    let (mut lists, mut saved) = (Lists::default(), Rows::new());
    for _ in 0..2_000 {
        let mut rows = saved.clone();
        for _ in 0..numbers.below(12) {
            write_at_random(&mut lists, &mut rows, &mut numbers);
        }
        assert_shows(&lists, &rows);
        assert_tells(&lists, &saved, &rows);
        let commit = numbers.below(2) == 0;
        lists.end(commit);
        if commit {
            saved = rows;
        }
        assert_shows(&lists, &saved);
    }
    assert!(!saved.is_empty(), "the test wrote nothing");
}

#[test]
fn an_undo_repairs_a_write_that_stopped_between_the_two_sides() {
    let mut lists = Lists::default();
    let kept = add(&mut lists, &grant(1, 0, 7));
    lists.end(true);
    let rows = Rows::from([((1, (0, 7)), kept)]);
    let revoke: fn(&mut Lists) = |lists| lists.remove(1, (0, 7));
    let new: fn(&mut Lists) = |lists| {
        lists.insert(&AoiGrant {
            id: 9,
            ..grant(2, 0, 7)
        })
    };
    for (viewer, write) in [(1, revoke), (2, new)] {
        STOP.set(true);
        assert!(catch_unwind(AssertUnwindSafe(|| write(&mut lists))).is_err());
        let sees = lists.find(viewer, (0, 7)).is_some();
        assert_ne!(sees, lists.viewers_of((0, 7)).holds(viewer));
        lists.end(false);
        assert_shows(&lists, &rows);
    }
}

#[test]
fn a_pass_that_revokes_while_it_walks_meets_each_grant_once() {
    let mut lists = Lists::default();
    for guid in [9, 3, 5, 7] {
        add(&mut lists, &grant(1, 0, guid));
        add(&mut lists, &grant(guid, 0, 1));
    }
    lists.end(true);
    let before = rows_of(&lists);
    let mut met = Vec::new();
    for grant in lists.grants_of(1).iter() {
        lists.remove(1, grant.key());
        met.push(grant.guid);
    }
    assert_eq!(met, [3, 5, 7, 9]);
    met.clear();
    for viewer in lists.viewers_of((0, 1)).iter() {
        lists.remove(*viewer, (0, 1));
        met.push(*viewer);
    }
    assert_eq!(met, [3, 5, 7, 9]);
    assert_shows(&lists, &Rows::new());
    lists.end(false);
    assert_eq!(rows_of(&lists), before);
}

#[test]
fn a_reader_keeps_the_list_that_it_began_with_through_a_write_and_an_undo() {
    let mut lists = Lists::default();
    add(&mut lists, &grant(1, 0, 3));
    lists.end(true);
    let (grants, viewers) = (lists.grants_of(1), lists.viewers_of((0, 3)));
    add(&mut lists, &grant(1, 0, 2));
    add(&mut lists, &grant(2, 0, 3));
    assert_eq!((grants.len(), viewers.len()), (1, 1));
    assert_eq!(**lists.viewers_of((0, 3)), [1, 2]);
    let during = lists.grants_of(1);
    lists.end(false);
    assert_eq!((during.len(), lists.grants_of(1).len()), (2, 1));
}

#[test]
fn a_grant_keeps_its_id_until_it_ends() {
    let mut lists = Lists::default();
    let first = add(&mut lists, &grant(1, 1, 4));
    let opened = AoiGrant {
        chest_active: Some(true),
        ..first
    };
    lists.insert(&opened);
    lists.end(true);
    lists.remove(1, (1, 4));
    let lost = add(&mut lists, &grant(1, 1, 4));
    assert_ne!(lost.id, opened.id);
    lists.end(false);
    assert_eq!(rows_of(&lists), [opened]);
}

#[test]
fn a_row_with_an_id_that_a_list_cannot_keep_is_refused() {
    let mut lists = Lists::default();
    let row = |id| AoiGrant {
        id,
        ..grant(1, 0, 2)
    };
    for id in [0, 1 << 40, u64::MAX] {
        let refused = lists.write(None, Some(&row(id)));
        assert!(matches!(refused, Err(Errno::AUTO_INC_OVERFLOW)));
    }
    let longest = row((1 << 40) - 1);
    assert!(lists.write(None, Some(&longest)).is_ok());
    assert_eq!(rows_of(&lists), [longest]);
}

#[test]
fn the_rows_of_a_reload_give_the_same_lists_in_any_order() {
    let (mut old, mut rows, mut numbers) = (Lists::default(), Rows::new(), Numbers(7));
    for _ in 0..200 {
        write_at_random(&mut old, &mut rows, &mut numbers);
    }
    old.end(true);
    let mut new = Lists::default();
    let mut carried = rows_of(&old);
    carried.sort_by_key(|grant| grant.id % 7);
    for grant in carried {
        assert!(new.write(None, Some(&grant)).is_ok());
        new.end(true);
    }
    assert_shows(&new, &rows);
    assert!(rows
        .values()
        .all(|grant| new.foreign_ids.contains(&grant.id)));
}

#[test]
fn only_an_undo_that_changed_a_list_is_a_foreign_change() {
    let mut lists = Lists::default();
    lists.end(false);
    add(&mut lists, &grant(1, 0, 2));
    lists.end(true);
    assert_eq!(lists.foreign, 0);
    lists.remove(1, (0, 2));
    lists.end(false);
    assert_eq!(lists.foreign, 1);
}

#[test]
fn a_foreign_row_can_move_but_cannot_take_the_place_of_another() {
    let mut lists = Lists::default();
    let [first, second] = [2, 3].map(|guid| add(&mut lists, &grant(1, 0, guid)));
    lists.end(true);
    let before = rows_of(&lists);
    let taken = AoiGrant {
        entity_guid: 3,
        ..first.clone()
    };
    assert!(lists.write(Some(&first), Some(&taken)).is_err());
    lists.end(false);
    assert_eq!(rows_of(&lists), before);

    let moved = AoiGrant {
        viewer_guid: 9,
        ..first.clone()
    };
    let foreign = lists.foreign;
    assert!(lists.write(Some(&first), Some(&moved)).is_ok());
    assert!(lists.write(Some(&second), None).is_ok());
    assert!(lists.foreign > foreign);
    assert_eq!(rows_of(&lists), [moved]);
    assert!(!lists.is_seen((0, 3)) && **lists.viewers_of((0, 2)) == [9]);
}
