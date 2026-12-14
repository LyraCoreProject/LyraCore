//! Auto-repeat bypasses ordinary cast resolution. Check the chosen projectile again
//! at release because the shooter can change ammunition between shots.
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{game_item_template, game_spell, ItemInstance};
use spacetimedb::ReducerContext;

pub(crate) fn repeat_ammo(
    ctx: &ReducerContext,
    shooter: u64,
    spell: u32,
    launcher: u8,
) -> Result<ItemInstance, CastGateRefusal> {
    const NEED_EXOTIC_AMMO: u32 = 0x08;
    const ITEM_FLAG_EXOTIC: u32 = 0x08;
    if ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell)
        .is_some_and(|row| row.attributes & NEED_EXOTIC_AMMO != 0)
    {
        let chosen = crate::client_state::ammo(ctx, shooter);
        if chosen != 0
            && ctx
                .db
                .game_item_template()
                .entry()
                .find(chosen)
                .is_some_and(|ammo| ammo.item_flags & ITEM_FLAG_EXOTIC == 0)
        {
            return Err(CastGateRefusal::other(
                CastRefusalReason::NeedExoticAmmo,
                "ranged attack needs exotic ammo",
            ));
        }
    }
    crate::combat::find_ammo(ctx, shooter, launcher).ok_or_else(|| {
        CastGateRefusal::other(CastRefusalReason::NoAmmo, "no ammo for ranged weapon")
    })
}
