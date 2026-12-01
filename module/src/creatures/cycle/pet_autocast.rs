//! The pet autocast pass. Before changing it, read docs/schema.md#pet-autocast.

use crate::creatures::pet_spell::{AutocastState, Autocasts, NEVER_DUE};
use crate::creatures::{TickScope, MOVE_TICK_MICROS};

/// How long a due pet that starts no cast waits before the pass looks at it again.
const RETRY_MICROS: u64 = MOVE_TICK_MICROS as u64;

/// A Character's pet whose autocast is due.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Autocaster {
    pub guid: u64,
    pub state: AutocastState,
}

pub(crate) trait PetAutocastSink {
    /// The pets in `scope`, of every guid slice, whose autocast is due at `now_micros`.
    fn due_autocasters(&self, scope: &TickScope, now_micros: u64) -> Vec<Autocaster>;
    /// What the switched-on spells of a free pet allow now.
    fn autocasts(&self, pet: u64) -> Autocasts;
    fn autocast_roll(&self, pet: u64) -> u32;
    /// Starts the cast; returns the Unix microsecond its cast time ends, the present for none.
    fn start_autocast(&mut self, pet: u64, spell_id: u32, target: u64) -> Option<u64>;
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
    let retry = now_micros + RETRY_MICROS;
    for pet in pets {
        let due = match pet.state {
            // A cast whose end has come completes before the next firing.
            AutocastState::Casting(ends_micros) => {
                (ends_micros > now_micros).then_some(ends_micros)
            }
            AutocastState::Held => Some(retry),
            AutocastState::Free => Some(match w.autocasts(pet.guid) {
                Autocasts::Ready(casts) => {
                    let chosen = w.autocast_roll(pet.guid) as usize % casts.len().max(1);
                    casts
                        .get(chosen)
                        .and_then(|&(spell_id, target)| {
                            w.start_autocast(pet.guid, spell_id, target)
                        })
                        .unwrap_or(retry)
                }
                Autocasts::Nothing {
                    first_cooldown_end,
                    spell_waits,
                } => [first_cooldown_end, spell_waits.then_some(retry)]
                    .into_iter()
                    .flatten()
                    .min()
                    .unwrap_or(NEVER_DUE),
            }),
        };
        if let Some(due_micros) = due {
            w.set_autocast_due(pet.guid, due_micros);
        }
    }
    visited
}
