//! npc_oozeling_jubjub and the Dark Iron Ale trap.
use super::{game_minion_casts, MinionCasts};
use crate::{
    creatures::leg, game_gameobject, game_world_entity, gameobject, spell, time, world, WorldEntity,
};
use spacetimedb::ReducerContext;

const MUG: u32 = 165578;
const DRINK: u32 = 14813;

fn likes_ale(entry: u32) -> bool {
    matches!(entry, 14878 | 15429)
}

fn mug(ctx: &ReducerContext, unit: &WorldEntity, range: f32) -> Option<gameobject::GameObject> {
    let at = world::position(ctx, unit);
    gameobject::nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((MUG, unit.map_id, unit.instance_id)),
        [at.x, at.y, at.z],
        range,
    )
}

pub(in crate::creatures) fn drinking(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    likes_ale(unit.entry)
        && ctx
            .db
            .game_minion_casts()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| r.return_ms != 0)
}

fn delay(spell: u32, point: Option<u32>) -> Option<u64> {
    match (spell, point) {
        (DRINK, None) => Some(10_000),
        (_, Some(1)) => Some(3000),
        _ => None,
    }
}

fn pause(ctx: &ReducerContext, unit: &WorldEntity, spell: u32, point: Option<u32>) -> bool {
    if !likes_ale(unit.entry) {
        return false;
    }
    let Some(ms) = delay(spell, point) else {
        return false;
    };
    let rows = ctx.db.game_minion_casts();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return false;
    };
    row.return_ms = time::now_ms(ctx) + ms;
    rows.creature_guid().update(row);
    true
}

pub(in crate::creatures) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, spell: u32) {
    pause(ctx, unit, spell, None);
}

pub(in crate::creatures) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if pause(ctx, unit, 0, Some(point)) {
        if let Some(actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
            crate::encounter::dungeons::dialogue::speak(
                ctx,
                actor,
                10167,
                0,
                Some(lyracore_shared::chat::broadcast_chat::CREATURE_TEXT_EMOTE),
            );
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, unit: &WorldEntity, row: &mut MinionCasts, now: u64) {
    if row.return_ms != 0 {
        if now >= row.return_ms {
            row.return_ms = 0;
            if let Some(object) = mug(ctx, unit, 1.) {
                gameobject::script::queue_removal(ctx, &object);
            }
        }
        return;
    }
    let Some(object) = mug(ctx, unit, 20.) else {
        return;
    };
    gameobject::cast_object_spell(
        ctx,
        unit,
        object.guid,
        [object.x, object.y, object.z],
        DRINK,
    );
    // SpellHit runs synchronously and writes the timeout before we start the walk.
    let Some(changed) = ctx.db.game_minion_casts().creature_guid().find(unit.guid) else {
        return;
    };
    row.return_ms = changed.return_ms;
    if row.return_ms == 0 || spell::has_aura(ctx, unit.guid, 14823) {
        return;
    }
    let at = world::position(ctx, unit);
    let angle = (at.y - object.y).atan2(at.x - object.x);
    let gap = 0.389 + crate::combat::reach::bounding_radius(ctx, unit);
    let _ = leg::ScriptedMove {
        to: (
            object.x + gap * angle.cos(),
            object.y + gap * angle.sin(),
            object.z,
        ),
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    }
    .start(ctx, unit.guid);
    let _ = gameobject::script::ObjectSummon {
        entry: 165738,
        seconds: 30,
        x_bits: object.x.to_bits(),
        y_bits: object.y.to_bits(),
        z_bits: object.z.to_bits(),
        orientation_bits: 0,
    }
    .place(ctx, unit.guid);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oozeling_pauses_for_the_mug_then_guzzles_for_three_seconds() {
        assert!(likes_ale(15429));
        assert!(likes_ale(14878));
        assert!(!likes_ale(6557));
        assert_eq!(delay(14813, None), Some(10_000));
        assert_eq!(delay(14814, None), None);
        assert_eq!(delay(0, Some(1)), Some(3000));
        assert_eq!(delay(0, Some(2)), None);
    }
}
