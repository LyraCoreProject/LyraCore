//! vmangos d9173eca OpeningBattlegroundBannerScript and BattlegroundBannerTriggerScript.
use lyracore_shared::battleground::{status, Side, ALTERAC_VALLEY};
use spacetimedb::ReducerContext;

use super::{battle, tables::game_battleground_object};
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

const SNOWFALL: u8 = 3;
const NEUTRAL_CONTROLLED: u8 = 5;

// BattleGroundAV::InitNode and EventPlayerClickedOnFlag encode the owner
// times two plus the state. The neutral banner always starts an assault.
fn snowfall_assault(status: u32, node: u8, variant: u8, side: Side) -> Option<(u8, u32, u32)> {
    if status != status::IN_PROGRESS || node != SNOWFALL || variant != NEUTRAL_CONTROLLED {
        return None;
    }
    Some(match side {
        Side::Alliance => (0, 1343, 8212),
        Side::Horde => (2, 1344, 8174),
    })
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
        return;
    }
    if bg.kind != ALTERAC_VALLEY {
        return;
    }
    let Some(side) = Side::from_index(player.side) else {
        return;
    };
    let Some(event) = ctx
        .db
        .game_battleground_object()
        .by_copy()
        .filter(guid)
        .find(|row| row.is_gameobject && row.instance_id == instance)
    else {
        return;
    };
    let Some((variant, state, sound)) =
        snowfall_assault(u32::from(bg.status), event.event, event.variant, side)
    else {
        return;
    };
    battle::set_world_state(ctx, instance, 1966, 0);
    battle::set_world_state(ctx, instance, state, 1);
    battle::show_event(ctx, instance, SNOWFALL, event.variant, false);
    battle::show_event_after(ctx, instance, SNOWFALL, variant, 1);
    battle::score(ctx, user, |score| score.objective_1 += 1);
    battle::play_sound(ctx, instance, sound);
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

    #[test]
    fn snowfall_click_assaults_the_neutral_graveyard_only_during_play() {
        assert_eq!(
            snowfall_assault(status::IN_PROGRESS, 3, 5, Side::Alliance),
            Some((0, 1343, 8212))
        );
        assert_eq!(
            snowfall_assault(status::IN_PROGRESS, 3, 5, Side::Horde),
            Some((2, 1344, 8174))
        );
        assert_eq!(snowfall_assault(0, 3, 5, Side::Alliance), None);
        assert_eq!(
            snowfall_assault(status::IN_PROGRESS, 15, 5, Side::Alliance),
            None
        );
        assert_eq!(
            snowfall_assault(status::IN_PROGRESS, 3, 0, Side::Alliance),
            None
        );
    }
}
