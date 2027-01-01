use std::cell::RefCell;

use rustc_hash::FxHashMap;
use spacetimedb::ReducerContext;

use super::tables::SPELL_ATTR_ONLY_OUTDOORS;
use crate::outside_writes::Remembered;
use crate::{game_spell, Spell};

/// What a move asks of a spell, held in Module memory between calls.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct MovementSpell {
    pub outdoors_only: bool,
    pub outdoor_passive: bool,
    pub breaks_on_move: bool,
    pub custom_flags: u32,
    pub cast_flags: u32,
}

impl MovementSpell {
    pub(crate) fn of(spell: &Spell) -> Self {
        Self {
            outdoors_only: spell.attributes & SPELL_ATTR_ONLY_OUTDOORS != 0,
            outdoor_passive: spell.outdoor_passive(),
            breaks_on_move: super::control::breaks_on_move(spell.aura_interrupt),
            custom_flags: spell.custom_flags,
            cast_flags: spell.cast_flags,
        }
    }

    /// Whether an Aura of the Spell can end on a move, by where the Character is after it.
    pub(super) fn answers_moves(&self) -> bool {
        use lyracore_shared::spell_custom::{BREAK_IN_WATER, BREAK_ON_LAND};
        self.outdoors_only
            || self.breaks_on_move
            || self.custom_flags & (BREAK_IN_WATER | BREAK_ON_LAND) != 0
    }

    pub(crate) fn get(ctx: &ReducerContext, id: u32) -> Self {
        let read = || ctx.db.game_spell().spell_id().find(id);
        let flags = HELD.with_borrow_mut(|held| {
            let spells = held.read(ctx.timestamp, FxHashMap::default);
            if let Some(&flags) = spells.get(&id) {
                return flags;
            }
            // An unknown id is not kept, so that a new spell needs no `forget`.
            let Some(spell) = read() else {
                return Self::default();
            };
            *spells.entry(id).or_insert(Self::of(&spell))
        });
        #[cfg(feature = "conformance_test_fixture")]
        assert_eq!(flags, read().as_ref().map(Self::of).unwrap_or_default());
        flags
    }
}

thread_local! {
    static HELD: RefCell<Remembered<FxHashMap<u32, MovementSpell>>> = RefCell::default();
}

/// Drop both memories whenever a spell edit can change a movement decision.
pub(crate) fn forget(ctx: &ReducerContext) {
    HELD.with_borrow_mut(|held| held.forget(ctx.timestamp));
    crate::compact::special::start_over();
}

pub(crate) fn start_over() {
    HELD.take();
}
