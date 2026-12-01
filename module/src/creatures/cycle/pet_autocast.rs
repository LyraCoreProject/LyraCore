//! The pet autocast pass. Before changing it, read docs/schema.md#pet-autocast.

use crate::creatures::pet_spell::Autocasts;
use crate::creatures::TickScope;

/// A Character's pet whose autocast is due.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Autocaster {
    pub guid: u64,
    /// Alive, able to act, not casting, and its owner alive and in the world.
    pub free: bool,
}

pub(crate) trait PetAutocastSink {
    /// The pets this firing runs whose autocast is due at `now_micros`.
    fn due_autocasters(&self, scope: &TickScope, now_micros: u64) -> Vec<Autocaster>;
    /// What the switched-on spells of a free pet allow now.
    fn autocasts(&self, pet: u64) -> Autocasts;
    fn autocast_roll(&self, pet: u64) -> u32;
    /// Starts the cast; returns how long the pet then casts or channels, 0 for an instant spell.
    fn start_autocast(&mut self, pet: u64, spell_id: u32, target: u64) -> Option<u32>;
    fn set_autocast_due(&mut self, pet: u64, due_micros: u64);
}

/// vmangos `PetAI::UpdateAI`: each due pet casts at most one ready spell, chosen by a roll.
pub(super) fn pet_autocasts<W: PetAutocastSink>(
    w: &mut W,
    scope: &TickScope,
    now_micros: u64,
) -> usize {
    let mut pets = w.due_autocasters(scope, now_micros);
    pets.sort_unstable_by_key(|pet| pet.guid);
    let visited = pets.len();
    for pet in pets.into_iter().filter(|pet| pet.free) {
        match w.autocasts(pet.guid) {
            Autocasts::Ready(casts) => {
                let chosen = w.autocast_roll(pet.guid) as usize % casts.len().max(1);
                let Some(&(spell_id, target)) = casts.get(chosen) else {
                    continue;
                };
                if let Some(busy_ms) = w.start_autocast(pet.guid, spell_id, target) {
                    w.set_autocast_due(pet.guid, now_micros + u64::from(busy_ms) * 1_000);
                }
            }
            Autocasts::CoolingUntil(first_end_micros) => {
                w.set_autocast_due(pet.guid, first_end_micros);
            }
            Autocasts::Waiting => {}
        }
    }
    visited
}
