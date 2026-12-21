use spacetimedb::{log, Timestamp};

/// The most spells resolving inside each other's effects at once (CONTEXT.md "Trigger Depth").
pub(super) const TRIGGER_DEPTH_LIMIT: usize = 8;
/// The most spells one reducer resolves inside other spells' effects (CONTEXT.md "Trigger Depth").
pub(super) const NESTED_RESOLUTION_BUDGET: u32 = 1024;

struct ResolvingSpell {
    spell_id: u32,
    raised_by_proc: bool,
    raising_spell: u32,
    opening: Option<(u64, Option<u32>)>,
    reserved_modifiers: Vec<(u64, Timestamp)>,
}

#[derive(Default)]
struct ResolvingSpells {
    reducer: Option<Timestamp>,
    stack: Vec<ResolvingSpell>,
    nested_resolutions: u32,
    active_holders: Vec<(u64, u64, u32)>,
    depth_warned: bool,
    budget_warned: bool,
}

impl ResolvingSpells {
    fn in_reducer(&mut self, reducer: Timestamp) -> &mut Self {
        if self.reducer != Some(reducer) {
            *self = Self {
                reducer: Some(reducer),
                ..Self::default()
            };
        }
        self
    }

    fn spell_ids(&self) -> Vec<u32> {
        self.stack.iter().map(|spell| spell.spell_id).collect()
    }

    fn admit(&mut self, spell_id: u32) -> Result<(), String> {
        if self.stack.len() >= TRIGGER_DEPTH_LIMIT {
            if !self.depth_warned {
                self.depth_warned = true;
                log::warn!(
                    "spell {spell_id} refused past Trigger Depth {TRIGGER_DEPTH_LIMIT}: \
                     spells {:?} resolve inside each other's effects",
                    self.spell_ids()
                );
            }
            return Err(format!(
                "spell {spell_id} is past Trigger Depth {TRIGGER_DEPTH_LIMIT}"
            ));
        }
        if !self.stack.is_empty() && self.nested_resolutions >= NESTED_RESOLUTION_BUDGET {
            if !self.budget_warned {
                self.budget_warned = true;
                log::warn!(
                    "spell {spell_id} refused past {NESTED_RESOLUTION_BUDGET} nested resolutions \
                     in one reducer: spells {:?} resolve inside each other's effects",
                    self.spell_ids()
                );
            }
            return Err(format!(
                "spell {spell_id} is past {NESTED_RESOLUTION_BUDGET} nested resolutions"
            ));
        }
        Ok(())
    }
}

thread_local! {
    // Keyed by reducer timestamp, so a trapped reducer's leftover links never count.
    static RESOLVING: std::cell::RefCell<ResolvingSpells> =
        std::cell::RefCell::new(ResolvingSpells::default());
}

/// A callback can trigger another cast before it finishes using a multi-effect holder.
pub(in crate::spell) struct ActiveHolder;

impl ActiveHolder {
    pub(in crate::spell) fn enter(
        reducer: Timestamp,
        target: u64,
        caster: u64,
        spell: u32,
    ) -> Self {
        RESOLVING.with_borrow_mut(|state| {
            state
                .in_reducer(reducer)
                .active_holders
                .push((target, caster, spell));
        });
        Self
    }

    pub(in crate::spell) fn contains(
        reducer: Timestamp,
        target: u64,
        caster: u64,
        spell: u32,
    ) -> bool {
        RESOLVING.with_borrow_mut(|state| {
            state
                .in_reducer(reducer)
                .active_holders
                .contains(&(target, caster, spell))
        })
    }
}

impl Drop for ActiveHolder {
    fn drop(&mut self) {
        RESOLVING.with_borrow_mut(|state| {
            state.active_holders.pop();
        });
    }
}

/// One spell resolving on the call stack; dropping it ends the link.
pub(in crate::spell) struct TriggerLink;

impl TriggerLink {
    /// Refuses the spell when it would resolve past the Trigger Depth or the nested budget.
    /// `raising_spell` is the Spell whose hit raised the Proc Trigger casting it, zero for none.
    pub(super) fn enter(
        reducer: Timestamp,
        spell_id: u32,
        raised_by_proc: bool,
        raising_spell: u32,
    ) -> Result<Self, String> {
        RESOLVING.with_borrow_mut(|resolving| {
            let resolving = resolving.in_reducer(reducer);
            resolving.admit(spell_id)?;
            if !resolving.stack.is_empty() {
                resolving.nested_resolutions += 1;
            }
            resolving.stack.push(ResolvingSpell {
                spell_id,
                raised_by_proc,
                raising_spell,
                opening: None,
                reserved_modifiers: Vec::new(),
            });
            Ok(Self)
        })
    }

    // The scheduler has released the pending row. The spell is still preparing
    // while Open Lock or Activate Object synchronously fires a trap.
    pub(super) fn set_opening(opening: Option<(u64, Option<u32>)>) {
        RESOLVING.with_borrow_mut(|state| {
            state.stack.last_mut().expect("active cast").opening = opening;
        });
    }

    pub(super) fn interrupt_opening(reducer: Timestamp, victim: u64) -> Option<(u32, Option<u32>)> {
        RESOLVING.with_borrow_mut(|state| {
            let cast = state
                .in_reducer(reducer)
                .stack
                .iter_mut()
                .rev()
                .find(|cast| cast.opening.is_some_and(|(caster, _)| caster == victim))?;
            let (_, requested) = cast.opening.take()?;
            Some((cast.spell_id, requested))
        })
    }

    /// Keep the cast's modifiers visible to its own effects while its children resolve.
    pub(in crate::spell) fn reserve_modifiers(&self, rows: Vec<(u64, Timestamp)>) {
        RESOLVING.with_borrow_mut(|resolving| {
            let current = resolving.stack.last_mut().expect("active cast");
            current.reserved_modifiers = rows;
        });
    }

    // Player::IsAffectedBySpellmod excludes a modifier once other casts took all its charges.
    pub(in crate::spell) fn modifier_available(
        reducer: Timestamp,
        id: u64,
        applied_at: Timestamp,
        charges: u8,
    ) -> bool {
        RESOLVING.with_borrow_mut(|resolving| {
            let stack = &resolving.in_reducer(reducer).stack;
            let reserved = stack
                .iter()
                .rev()
                .skip(1)
                .filter(|cast| cast.reserved_modifiers.contains(&(id, applied_at)))
                .count();
            reserved < usize::from(charges)
        })
    }

    /// Whether the innermost cast resolving in this reducer was raised by a proc.
    pub(super) fn innermost_raised_by_proc(reducer: Timestamp) -> bool {
        RESOLVING.with_borrow_mut(|resolving| {
            resolving
                .in_reducer(reducer)
                .stack
                .last()
                .is_some_and(|spell| spell.raised_by_proc)
        })
    }

    /// The Spell whose hit raised the Proc Trigger casting the innermost cast, zero for none.
    pub(super) fn innermost_raising_spell(reducer: Timestamp) -> u32 {
        RESOLVING.with_borrow_mut(|resolving| {
            resolving
                .in_reducer(reducer)
                .stack
                .last()
                .map_or(0, |spell| spell.raising_spell)
        })
    }

    /// The refusal [`Self::enter`] would give now, without entering.
    pub(super) fn check(reducer: Timestamp, spell_id: u32) -> Result<(), String> {
        RESOLVING.with_borrow_mut(|resolving| resolving.in_reducer(reducer).admit(spell_id))
    }
}

impl Drop for TriggerLink {
    fn drop(&mut self) {
        RESOLVING.with_borrow_mut(|resolving| {
            resolving.stack.pop();
            if resolving.stack.is_empty() {
                resolving.depth_warned = false;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REDUCER_MICROS: i64 = 1_800_000_000_000_000;

    fn reducer(offset_micros: i64) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(REDUCER_MICROS + offset_micros)
    }

    #[test]
    fn nested_casts_can_only_use_unreserved_modifier_charges() {
        let at = reducer(30);
        let parent = TriggerLink::enter(at, 1, false, 0).unwrap();
        parent.reserve_modifiers(vec![(7, at)]);
        assert!(TriggerLink::modifier_available(at, 7, at, 1));
        let child = TriggerLink::enter(at, 2, false, 0).unwrap();
        assert!(!TriggerLink::modifier_available(at, 7, at, 1));
        assert!(TriggerLink::modifier_available(at, 7, reducer(31), 1));
        assert!(TriggerLink::modifier_available(at, 7, at, 2));
        child.reserve_modifiers(vec![(7, at)]);
        let grandchild = TriggerLink::enter(at, 3, false, 0).unwrap();
        assert!(!TriggerLink::modifier_available(at, 7, at, 2));
        drop(grandchild);
        drop(child);
        assert!(TriggerLink::modifier_available(at, 7, at, 1));
    }

    #[test]
    fn the_spell_past_the_limit_is_refused_and_a_returned_link_frees_its_place() {
        let at = reducer(0);
        let mut links: Vec<TriggerLink> = (0..TRIGGER_DEPTH_LIMIT as u32)
            .map(|spell_id| TriggerLink::enter(at, spell_id, false, 0).unwrap())
            .collect();
        assert!(TriggerLink::check(at, 99).is_err());
        assert!(TriggerLink::enter(at, 99, false, 0).is_err());

        links.pop();
        assert!(TriggerLink::enter(at, 99, false, 0).is_ok());
    }

    #[test]
    fn a_later_reducer_ignores_links_a_trapped_reducer_left_behind() {
        let trapped: Vec<TriggerLink> = (0..TRIGGER_DEPTH_LIMIT as u32)
            .map(|spell_id| TriggerLink::enter(reducer(10), spell_id, false, 0).unwrap())
            .collect();
        std::mem::forget(trapped);

        assert!(TriggerLink::enter(reducer(11), 1, false, 0).is_ok());
    }

    #[test]
    fn nested_resolutions_past_the_budget_are_refused_and_top_level_casts_stay_free() {
        let at = reducer(20);
        let root = TriggerLink::enter(at, 1, false, 0).unwrap();
        for _ in 0..NESTED_RESOLUTION_BUDGET {
            drop(TriggerLink::enter(at, 2, false, 0).unwrap());
        }
        assert!(TriggerLink::check(at, 2).is_err());
        assert!(TriggerLink::enter(at, 2, false, 0).is_err());

        drop(root);
        assert!(TriggerLink::enter(at, 3, false, 0).is_ok());
    }
}
