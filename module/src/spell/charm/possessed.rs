//! npc_summon_possessed uses the creating spell as the possession's identity.
use super::{charm_of, Hold, AURA_MOD_POSSESS};
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::{game_spell, game_world_entity, SpellEffect};
use lyracore_shared::spell::taxonomy::{A_CONTROL, M_CHARM, P_MECHANIC};
use spacetimedb::ReducerContext;

pub(super) fn creator(hold: Hold, spell: u32, player: bool) -> Option<u32> {
    (player && hold == Hold::Possession && matches!(spell, 126 | 6272 | 11403)).then_some(spell)
}

pub(in crate::spell) fn create(
    ctx: &ReducerContext,
    caster: u64,
    effect: &SpellEffect,
    dest: Option<(f32, f32, f32)>,
) {
    let units = ctx.db.game_world_entity();
    let Some(player) = units
        .guid()
        .find(caster)
        .filter(|u| u.is_player() && !u.dead)
    else {
        return;
    };
    if charm_of(ctx, caster).is_some() {
        return;
    }
    let Some(spell) = ctx.db.game_spell().spell_id().find(effect.spell_id) else {
        return;
    };
    let at = crate::world::position(ctx, &player);
    let (x, y, z) = dest
        .filter(|p| *p != (0., 0., 0.))
        .unwrap_or((at.x, at.y, at.z));
    let Ok(guid) = place_temporary_summon(
        ctx,
        &player,
        effect.p0 as u32,
        SummonLocation {
            x,
            y,
            z,
            orientation: at.orientation,
            lifetime_ms: spell.duration_ms,
            despawn: SummonDespawn::TimedDeath,
        },
    ) else {
        return;
    };
    use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
    let origins = ctx.db.game_creature_ai_summon_origin();
    if let Some(mut origin) = origins.creature_guid().find(guid) {
        origin.creator_guid = caster;
        origin.created_by_spell = effect.spell_id;
        origins.creature_guid().update(origin);
    }
    if let Some(mut eye) = units.guid().find(guid) {
        eye.level = player.level;
        eye.update(ctx);
    }
    if crate::creatures::pet_of(ctx, caster).is_some() {
        crate::creatures::despawn_pets_on_departure(ctx, caster);
    }
    let control = SpellEffect {
        kind: A_CONTROL,
        p0: M_CHARM,
        p0_kind: P_MECHANIC,
        p1: i32::from(AURA_MOD_POSSESS),
        ..SpellEffect::blank(effect.spell_id, effect.effect_index)
    };
    crate::spell::aura_apply(
        ctx,
        &control,
        &spell,
        caster,
        guid,
        guid,
        player.level as u8,
        0,
        0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dying_eyes_remove_only_the_players_creating_spell() {
        for spell in [126, 6272, 11403] {
            assert_eq!(creator(Hold::Possession, spell, true), Some(spell));
            assert_eq!(creator(Hold::Charm, spell, true), None);
            assert_eq!(creator(Hold::Possession, spell, false), None);
        }
        assert_eq!(creator(Hold::Possession, 605, true), None);
    }
}
