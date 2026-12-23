use spacetimedb::{table, ReducerContext, Table};

use crate::xp::XpEvent;
use crate::WorldEntity;

#[table(accessor = game_character_explored, public,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(accessor = by_area_bit, btree(columns = [character_guid, area_bit]))
)]
pub struct CharacterExplored {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub area_bit: i32,
    #[default(0)]
    pub area_id: u32,
    #[default(0)]
    pub experience: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_character_explored(ctx, character_guid) {
    let ex = ctx.db.game_character_explored();
    for r in ex.by_character().filter(&character_guid).collect::<Vec<_>>() {
        ex.id().delete(r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_explored(ctx, character_guid, io) {
    table = game_character_explored,
    by = by_character,
    remint = id,
});

pub(crate) fn check_area_exploration(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    area: &crate::GameArea,
) {
    if !crate::native::progression::valid_area_bit(area.area_bit)
        || crate::native::cinematic_active(ctx, mover.guid)
    {
        return;
    }
    let already = ctx
        .db
        .game_character_explored()
        .by_area_bit()
        .filter((mover.guid, area.area_bit))
        .next()
        .is_some();
    if already {
        return;
    }
    let xp = if area.exploration_level > 0 {
        crate::xp::exploration_award(ctx, area.exploration_level as u32, mover.level)
    } else {
        0
    };
    let explored = ctx.db.game_character_explored().insert(CharacterExplored {
        id: 0,
        character_guid: mover.guid,
        area_bit: area.area_bit,
        area_id: area.id,
        experience: xp,
    });
    if xp > 0 {
        XpEvent::send(
            ctx,
            mover.guid,
            XpEvent {
                killed_guid: 0,
                total_exp: xp,
                is_kill: false,
                rested_bonus: 0,
            },
        );
        crate::xp::grant_xp(ctx, mover, xp);
    }
    crate::native::progression::explored(ctx, &explored);
}

/// vmangos `Player::CinematicEnd`: a finished cinematic explores the area under its viewer.
pub(crate) fn explore_here(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let mut entity = crate::helpers::live_entity(ctx, guid)?;
    if entity.dead || entity.is_flying() {
        return Ok(());
    }
    let at = crate::world::position(ctx, &entity);
    let map_id = entity.map_id;
    if let Some(area) = crate::terrain::area_at_height(ctx, map_id, at.x, at.y, at.z) {
        check_area_exploration(ctx, &mut entity, &area);
        entity.update(ctx);
    }
    crate::mount::check_area_auras(ctx, guid, map_id, [at.x, at.y, at.z], false);
    Ok(())
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
#[expect(
    clippy::disallowed_fields,
    reason = "a debug reducer stands the unit at a point"
)]
pub fn debug_explore_at(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    x: f32,
    y: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut e = crate::helpers::live_entity(ctx, guid)?;
    e.map_id = map_id;
    e.x = x;
    e.y = y;
    if let Some(area) = crate::terrain::area_at(ctx, map_id, x, y) {
        check_area_exploration(ctx, &mut e, &area);
    }
    e.update(ctx);
    Ok(())
}
