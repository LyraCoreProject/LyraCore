//! Spell::EffectScriptEffect dismisses the matching mini-pet before the summon costs a Snowball.
use super::E_SCRIPTED;
use crate::{creatures::mini_pet, game_world_entity, SpellEffect};
use spacetimedb::ReducerContext;

// Spell::EffectScriptEffect handles dismissal. The four spell_scripts rows
// otherwise start a normal self-cast, which checks and spends one Snowball.
fn summon(spell: u32, kind: u8, index: u8) -> Option<(u32, u32)> {
    match (spell, kind, index) {
        (26532, E_SCRIPTED, 0) => Some((15698, 26533)),
        (26541, E_SCRIPTED, 0) => Some((15705, 26536)),
        (26469, E_SCRIPTED, 0) => Some((15710, 26045)),
        (26528, E_SCRIPTED, 0) => Some((15706, 26529)),
        _ => None,
    }
}

pub(super) fn apply(ctx: &ReducerContext, effect: &SpellEffect, caster: u64) -> bool {
    let Some((entry, child)) = summon(effect.spell_id, effect.kind, effect.effect_index) else {
        return false;
    };
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .filter(|u| u.is_player())
    else {
        return false;
    };
    if mini_pet::current(ctx, &player).is_some_and(|pet| pet.entry == entry) {
        mini_pet::remove(ctx, caster);
    } else {
        super::cast::start_self(ctx, &player, child);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winter_veil_pairs_each_dismissal_with_its_snowball_spell() {
        for (spell, entry, child) in [
            (26532, 15698, 26533),
            (26541, 15705, 26536),
            (26469, 15710, 26045),
            (26528, 15706, 26529),
        ] {
            assert_eq!(summon(spell, E_SCRIPTED, 0), Some((entry, child)));
        }
    }

    #[test]
    fn unrelated_effects_skip_the_mini_pet_lookup() {
        assert_eq!(summon(26533, E_SCRIPTED, 0), None);
        assert_eq!(summon(26532, crate::spell::E_TRIGGER, 0), None);
        assert_eq!(summon(26532, E_SCRIPTED, 1), None);
    }
}
