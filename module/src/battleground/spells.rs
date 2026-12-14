//! vmangos d9173eca OpeningBattlegroundBannerScript and BattlegroundBannerTriggerScript.
use spacetimedb::ReducerContext;

use crate::game_world_entity;
use crate::gameobject::{
    cast_object_spell, game_gameobject, game_gameobject_script_start, game_gameobject_template,
    has_slow_open_lock, GameObject,
};

fn visual(spell: u32, slow_open: impl FnOnce() -> bool) -> Option<u32> {
    (spell == 21651 && slow_open()).then_some(24390)
}

pub(super) fn opening_visual(
    ctx: &ReducerContext,
    caster: u64,
    level: u8,
    spell: u32,
    object: &GameObject,
) {
    if let Some(id) = visual(spell, || {
        ctx.db
            .game_gameobject_template()
            .entry()
            .find(object.template_entry)
            .is_some_and(|template| has_slow_open_lock(ctx, template.lock_id))
    }) {
        let _ = crate::spell::cast_triggered(ctx, caster, id, level, caster);
    }
}

// Battleground openings bypass the generic goober use path. Preserve the
// casting object for Snowfall's data10 spell after the timed open completes.
pub(super) fn opened_banner(ctx: &ReducerContext, caster: u64, object: &GameObject) {
    if object.template_entry != 180418
        || ctx
            .db
            .game_gameobject_script_start()
            .entry()
            .find(object.template_entry)
            .is_none_or(|row| row.goober_spell != 24677)
    {
        return;
    }
    if let Some(user) = ctx.db.game_world_entity().guid().find(caster) {
        cast_object_spell(
            ctx,
            &user,
            object.guid,
            [object.x, object.y, object.z],
            24677,
        );
    }
}

/// The object cast succeeds once for the whole spell, so dispatch effect zero once.
pub(crate) fn banner_trigger(ctx: &ReducerContext, guid: u64, user: u64, spell: u32) {
    if spell != 24677 {
        return;
    }
    let Some((bg, player)) = super::participation(ctx, user) else {
        return;
    };
    let Some(object) = ctx.db.game_gameobject().guid().find(guid) else {
        return;
    };
    let instance = bg.instance_id;
    if object.instance_id != instance || object.despawned {
        return;
    }
    if let Some(rules) = super::rules::of(bg.kind) {
        rules.object_used(ctx, &bg, &player, &object);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_opening_a_slow_banner_starts_the_visual() {
        assert_eq!(visual(21651, || true), Some(24390));
        assert_eq!(visual(21651, || false), None);
        assert_eq!(visual(24677, || panic!()), None);
    }
}
