//! Rank-specific casts from vmangos spell_priest.cpp.

use spacetimedb::{log, ReducerContext};

use super::cast::resolve::{cast_triggered_with_origin, CastOrigin, CastRequest};
use super::LoadedSpell;
use crate::SpellEffect;

// The World Source gives every rank the same invisible dummy trigger.
pub(super) const TOUCH_OF_WEAKNESS: u32 = 28598;

pub(super) fn touch_dummy(effect: &SpellEffect) -> bool {
    effect.spell_id == TOUCH_OF_WEAKNESS && effect.effect_index == 0
}

fn retaliation(origin: CastOrigin) -> Option<u32> {
    let CastOrigin::AuraTriggered { source_spell, .. } = origin else {
        return None;
    };
    Some(match source_spell {
        2652 => 2943,
        19261 => 19249,
        19262 => 19251,
        19264 => 19252,
        19265 => 19253,
        19266 => 19254,
        _ => return None,
    })
}

pub(super) fn touch_of_weakness(
    ctx: &ReducerContext,
    request: &CastRequest,
    origin: CastOrigin,
    target: u64,
) {
    if let Some(spell) = retaliation(origin) {
        if let Err(err) =
            super::cast_triggered(ctx, request.caster_guid, spell, request.level, target)
        {
            log::info!("Touch of Weakness could not cast {spell} on {target}: {err}");
        }
    }
}

const HOLY_NOVA: [(u32, u32); 6] = [
    (15237, 23455),
    (15430, 23458),
    (15431, 23459),
    (27799, 27803),
    (27800, 27804),
    (27801, 27805),
];

fn holy_nova_heal(spell: u32) -> Option<u32> {
    HOLY_NOVA
        .iter()
        .find_map(|&(damage, heal)| (spell == damage).then_some(heal))
}

// The inherited selection can be an enemy. Target 20 selects the caster's party independently.
pub(super) fn holy_nova_party_effect(effect: &SpellEffect) -> bool {
    effect.target == lyracore_shared::spell::taxonomy::T_PARTY_AREA
        && HOLY_NOVA.iter().any(|&(_, heal)| effect.spell_id == heal)
}

// OnSuccessfulFinish reuses the original targets once, even if the damage hit nobody.
pub(super) fn finish_holy_nova(ctx: &ReducerContext, request: &CastRequest) {
    let Some(heal) = holy_nova_heal(request.spell_id) else {
        return;
    };
    let Ok(spell) = LoadedSpell::load(ctx, heal) else {
        return;
    };
    let mut cast = CastRequest::new(
        request.caster_guid,
        heal,
        request.level,
        request.target_guid,
    );
    cast.dest = request.dest;
    cast.item_target = request.item_target;
    if let Err(err) = cast_triggered_with_origin(ctx, &cast, &spell, CastOrigin::Triggered) {
        log::info!("Holy Nova could not cast {heal}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_uses_the_triggering_aura_and_skips_unknown_ranks() {
        let proc = |source_spell| CastOrigin::AuraTriggered {
            source_spell,
            periodic: false,
            raising_spell: 2652,
            added_points: 0,
        };
        assert_eq!(
            [2652, 19261, 19262, 19264, 19265, 19266].map(|id| retaliation(proc(id)).unwrap()),
            [2943, 19249, 19251, 19252, 19253, 19254]
        );
        assert_eq!(retaliation(proc(19263)), None);
        assert_eq!(retaliation(CastOrigin::Triggered), None);
    }

    #[test]
    fn holy_nova_pairs_every_damage_rank_with_a_terminal_heal() {
        let heals =
            [15237, 15430, 15431, 27799, 27800, 27801].map(|id| holy_nova_heal(id).unwrap());
        assert_eq!(heals, [23455, 23458, 23459, 27803, 27804, 27805]);
        assert!(heals.into_iter().all(|heal| holy_nova_heal(heal).is_none()));
    }
}
