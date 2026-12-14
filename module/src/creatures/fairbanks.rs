//! boss_high_inquisitor_fairbanksAI::SpellHit (scarlet_monastery): Ashbringer's 28441 hit in
//! sight turns Fairbanks into a ghost who faces the bearer and offers gossip. The script's
//! `bAshbringer` flag is read from the transform aura he keeps once hit.
use super::{eventai::RelayFlagOperation, presentation::apply_relay_npc_flags};
use crate::{game_world_entity, nav, spell, world, WorldEntity};
use lyracore_shared::constants::{npc_flags::GOSSIP, sheath_state::UNARMED};
use spacetimedb::ReducerContext;

const ENTRY: u32 = 4542;
const ASHBRINGER: u32 = 28441;
const TRANSFORM: u32 = 28443;

fn transforms(entry: u32, spell_id: u32, transformed: bool) -> bool {
    entry == ENTRY && spell_id == ASHBRINGER && !transformed
}

pub(crate) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, spell_id: u32) {
    if unit.dead
        || unit.is_player()
        || !transforms(
            unit.entry,
            spell_id,
            spell::has_aura(ctx, unit.guid, TRANSFORM),
        )
    {
        return;
    }
    let Some(bearer) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    if bearer.map_id != unit.map_id
        || bearer.instance_id != unit.instance_id
        || !nav::has_los(
            ctx,
            unit.map_id,
            unit.instance_id,
            world::position(ctx, unit).point(),
            world::position(ctx, &bearer).point(),
        )
    {
        return;
    }
    if let Some(current) = ctx.db.game_world_entity().guid().find(unit.guid) {
        let _ = world::apply_set_sheathed(ctx, current, UNARMED);
    }
    let _ = spell::cast_triggered(ctx, unit.guid, TRANSFORM, unit.level as u8, unit.guid);
    let _ = super::eventai::movement::apply_relay_facing(ctx, unit.guid, Some(caster));
    let _ = apply_relay_npc_flags(ctx, unit.guid, GOSSIP, RelayFlagOperation::Add);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_untransformed_fairbanks_answers_ashbringer() {
        assert!(transforms(4542, 28441, false));
        assert!(!transforms(4542, 28441, true));
        assert!(!transforms(4542, 28442, false));
        assert!(!transforms(3976, 28441, false));
    }
}
