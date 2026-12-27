//! The quests with a `reward_spell_cast`, held between reducer calls. docs/schema.md says when the
//! Module reads them again.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use lyracore_package_delta::QUEST_FAMILY;
use spacetimedb::{ReducerContext, Table, Timestamp};

use super::game_quest_template;
use crate::import_meta::game_import_meta;
use crate::package_import::game_package_import;

/// Differs after every quest import and every Package apply that changes quests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuestContent {
    imported_at: Option<Timestamp>,
    packages_applied_at: Option<Timestamp>,
    quests: u64,
}

impl QuestContent {
    fn read(ctx: &ReducerContext) -> Self {
        Self {
            imported_at: ctx
                .db
                .game_import_meta()
                .family()
                .find(QUEST_FAMILY.to_string())
                .map(|import| import.imported_at),
            // An apply stamps every Package of the family with one time.
            packages_applied_at: ctx
                .db
                .game_package_import()
                .iter()
                .find(|import| import.family == QUEST_FAMILY)
                .map(|import| import.applied_at),
            quests: ctx.db.game_quest_template().count(),
        }
    }
}

struct Held {
    content: QuestContent,
    quests: Rc<HashSet<u32>>,
}

thread_local! {
    static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Drops the set. Each loader write calls it, because a load that stops early changes no stamp.
pub(crate) fn forget() {
    HELD.set(None);
}

/// The entries of the quests whose `reward_spell_cast` is not 0.
pub(super) fn quests(ctx: &ReducerContext) -> Rc<HashSet<u32>> {
    held_or_read(QuestContent::read(ctx), || {
        ctx.db
            .game_quest_template()
            .iter()
            .filter(|quest| quest.reward_spell_cast != 0)
            .map(|quest| quest.entry)
            .collect()
    })
}

fn held_or_read(content: QuestContent, read: impl FnOnce() -> HashSet<u32>) -> Rc<HashSet<u32>> {
    let held = HELD.with_borrow(|held| {
        held.as_ref()
            .filter(|held| held.content == content)
            .map(|held| Rc::clone(&held.quests))
    });
    held.unwrap_or_else(|| {
        let quests = Rc::new(read());
        HELD.set(Some(Held {
            content,
            quests: Rc::clone(&quests),
        }));
        quests
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quests_are_read_once_and_again_after_an_import_a_package_apply_or_a_new_quest() {
        let at = |micros| Some(Timestamp::from_micros_since_unix_epoch(micros));
        let first = QuestContent {
            imported_at: None,
            packages_applied_at: None,
            quests: 2,
        };
        let imported = QuestContent {
            imported_at: at(10),
            ..first
        };
        let reimported = QuestContent {
            imported_at: at(20),
            ..first
        };
        let package_applied = QuestContent {
            packages_applied_at: at(30),
            ..reimported
        };
        let packages_removed = reimported;
        let quest_added = QuestContent {
            quests: 3,
            ..packages_removed
        };
        for (entry, content) in [
            first,
            imported,
            reimported,
            package_applied,
            packages_removed,
            quest_added,
        ]
        .into_iter()
        .enumerate()
        {
            let stored = HashSet::from([entry as u32]);
            assert_eq!(*held_or_read(content, || stored.clone()), stored);
            let held = held_or_read(content, || panic!("{content:?} was read twice"));
            assert_eq!(*held, stored);
        }
    }

    #[test]
    fn the_quests_are_read_again_after_a_write_that_no_stamp_follows() {
        let content = QuestContent {
            imported_at: None,
            packages_applied_at: None,
            quests: 2,
        };
        held_or_read(content, || HashSet::from([1]));
        forget();
        let read = held_or_read(content, || HashSet::from([2]));
        assert_eq!(*read, HashSet::from([2]));
    }
}
