//! During one creature round, rule out missing rows in small tables before crossing into the Host.

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

// New randomized hash tables would change iteration order in later packet sends.
type Candidates = BTreeMap<TypeId, Option<BTreeSet<u64>>>;

thread_local! {
    static ROUND: RefCell<Option<Candidates>> = const { RefCell::new(None) };
}

pub(super) fn begin() -> impl Drop {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            ROUND.take();
        }
    }
    ROUND.set(Some(BTreeMap::new()));
    End
}

// A non-unique index can have several rows for each creature.
pub(in crate::creatures) fn index<Row: 'static>(load: impl FnOnce() -> Option<BTreeSet<u64>>) {
    ROUND.with_borrow_mut(|round| {
        if let Some(tables) = round {
            tables.entry(TypeId::of::<Row>()).or_insert_with(load);
        }
    });
}

pub(in crate::creatures) fn possible<Row: 'static>(guid: u64) -> bool {
    ROUND.with_borrow(|round| {
        round
            .as_ref()
            .and_then(|tables| tables.get(&TypeId::of::<Row>()))
            .and_then(Option::as_ref)
            .is_none_or(|guids| guids.contains(&guid))
    })
}

// Only misses skip the lookup. Updates and deletes always reach the live row.
pub(in crate::creatures) fn lookup<Row: 'static>(
    guid: u64,
    load: impl FnOnce() -> Option<BTreeSet<u64>>,
    read: impl FnOnce() -> Option<Row>,
) -> Option<Row> {
    index::<Row>(load);
    if possible::<Row>(guid) {
        read()
    } else {
        crate::pass::audit(std::any::type_name::<Row>(), || false, || read().is_some());
        None
    }
}

pub(in crate::creatures) fn inserted<Row: 'static>(_: &Row, guid: u64) {
    ROUND.with_borrow_mut(|round| {
        if let Some(Some(guids)) = round
            .as_mut()
            .and_then(|tables| tables.get_mut(&TypeId::of::<Row>()))
        {
            guids.insert(guid);
        }
    });
}

// Above the limit a small slice can cost less than a Shard-wide scan.
macro_rules! find {
    ($table:expr, $guid:expr) => {{
        let table = $table;
        let guid = $guid;
        $crate::creatures::cycle::sparse::lookup(
            guid,
            || match table.count() {
                0 => Some(Default::default()),
                1..=512 => Some(table.iter().map(|row| row.creature_guid).collect()),
                _ => None,
            },
            || table.creature_guid().find(guid),
        )
    }};
}

/// Use for every insert into a table read by `find!`.
macro_rules! insert {
    ($table:expr, $value:expr) => {{
        let row = $table.insert($value);
        $crate::creatures::cycle::sparse::inserted(&row, row.creature_guid);
    }};
}

pub(in crate::creatures) use {find, insert};

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Wait {
        creature_guid: u64,
        ends_ms: u64,
    }

    #[derive(Default)]
    struct Waits(RefCell<BTreeMap<u64, Wait>>);

    impl Waits {
        fn count(&self) -> u64 {
            self.0.borrow().len() as u64
        }

        fn iter(&self) -> impl Iterator<Item = Wait> {
            self.0.borrow().clone().into_values()
        }

        fn creature_guid(&self) -> &Self {
            self
        }

        fn find(&self, guid: u64) -> Option<Wait> {
            self.0.borrow().get(&guid).copied()
        }

        fn insert(&self, row: Wait) -> Wait {
            self.0.borrow_mut().insert(row.creature_guid, row);
            row
        }

        fn deadline(&self, guid: u64) -> Option<u64> {
            find!(self, guid).map(|wait| wait.ends_ms)
        }
    }

    #[test]
    fn a_round_sees_waits_started_changed_and_cleared_by_earlier_creatures() {
        let waits = Waits::default();
        let _round = begin();
        waits.insert(Wait {
            creature_guid: 1,
            ends_ms: 9,
        });
        assert_eq!(waits.deadline(1), Some(9));
        assert_eq!(waits.deadline(2), None);
        insert!(
            waits,
            Wait {
                creature_guid: 2,
                ends_ms: 20
            }
        );
        assert_eq!(waits.deadline(2), Some(20));
        waits.0.borrow_mut().get_mut(&2).unwrap().ends_ms = 30;
        assert_eq!(waits.deadline(2), Some(30));
        waits.0.borrow_mut().remove(&2);
        assert_eq!(waits.deadline(2), None);
    }

    #[test]
    fn a_large_table_still_reads_existing_and_new_rows_directly() {
        let waits = Waits::default();
        for guid in 0..513 {
            waits.insert(Wait {
                creature_guid: guid,
                ends_ms: 2,
            });
        }
        let _round = begin();
        assert_eq!(waits.deadline(512), Some(2));
        waits.insert(Wait {
            creature_guid: 513,
            ends_ms: 5,
        });
        assert_eq!(waits.deadline(513), Some(5));
    }

    #[test]
    fn a_later_round_sees_a_wait_added_between_rounds() {
        let waits = Waits::default();
        let round = begin();
        assert_eq!(waits.deadline(3), None);
        drop(round);
        waits.insert(Wait {
            creature_guid: 3,
            ends_ms: 7,
        });
        let _next = begin();
        assert_eq!(waits.deadline(3), Some(7));
    }
}
