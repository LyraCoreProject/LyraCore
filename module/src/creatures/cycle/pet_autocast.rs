//! The pet autocast pass. Before changing it, read docs/schema.md#pet-autocast.

use crate::creatures::pet_spell::{AutocastState, Autocasts, NEVER_DUE};
use crate::creatures::TickScope;

pub(crate) trait PetAutocastSink {
    /// The pets due at `now_micros` in `scope`, of every guid slice, and those with no entity.
    fn due_autocasters(&self, scope: &TickScope, now_micros: u64) -> Vec<u64>;
    fn autocast_state(&self, pet: u64) -> AutocastState;
    /// What the switched-on spells of a free pet allow now.
    fn autocasts(&self, pet: u64) -> Autocasts;
    fn autocast_roll(&self, pet: u64) -> u32;
    /// Starts the cast; returns the Unix microsecond its cast time ends, the present for none.
    fn start_autocast(&mut self, pet: u64, spell_id: u32, target: u64) -> Option<u64>;
    fn set_autocast_due(&mut self, pet: u64, due_micros: u64);
    fn drop_autocaster(&mut self, pet: u64);
}

/// vmangos `PetAI::UpdateAI`: each due pet casts at most one ready spell, chosen by a roll.
pub(super) fn pet_autocasts<W: PetAutocastSink>(
    w: &mut W,
    scope: &TickScope,
    now_micros: u64,
) -> usize {
    let mut pets = w.due_autocasters(scope, now_micros);
    pets.sort_unstable();
    let visited = pets.len();
    for pet in pets {
        // Read at the visit: a pet visited earlier in this firing may have cut this one's cast.
        let due = match w.autocast_state(pet) {
            AutocastState::Gone => {
                w.drop_autocaster(pet);
                continue;
            }
            // A cast whose end has come completes before the next firing.
            AutocastState::Casting(ends_micros) => {
                (ends_micros > now_micros).then_some(ends_micros)
            }
            // Leave the row due for the next firing when no deadline is known.
            AutocastState::Held => None,
            AutocastState::Free => match w.autocasts(pet) {
                Autocasts::Ready(casts) => {
                    let chosen = w.autocast_roll(pet) as usize % casts.len().max(1);
                    casts
                        .get(chosen)
                        .and_then(|&(spell_id, target)| w.start_autocast(pet, spell_id, target))
                }
                Autocasts::Nothing {
                    first_cooldown_end,
                    spell_waits,
                } => (!spell_waits).then_some(first_cooldown_end.unwrap_or(NEVER_DUE)),
            },
        };
        if let Some(due_micros) = due {
            w.set_autocast_due(pet, due_micros);
        }
    }
    visited
}
