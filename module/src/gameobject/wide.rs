//! Player-side inverse of GameObject::Update's radius search. Only traps
//! beyond the ordinary cell search need a second spatial index.
use super::*;
use lyracore_shared::spatial::{covering_cell_box, grid_cell_of_id, GRID_CELL_SIZE};

pub(super) const NEAR_RADIUS: i32 = 20;

#[table(
    accessor = game_wide_trap,
    index(accessor = by_scope_x, btree(columns = [scope, grid_x])),
    index(accessor = by_entry, btree(columns = [entry]))
)]
pub struct WideTrap {
    #[primary_key]
    pub go_guid: u64,
    pub entry: u32,
    pub scope: u128,
    pub grid_x: i32,
    pub grid_y: i32,
    pub radius: i32,
}

#[table(accessor = game_wide_trap_reach)]
pub struct WideTrapReach {
    #[primary_key]
    pub scope: u128,
    pub radius: i32,
}

crate::outside_table_catalog!(game_wide_trap, game_wide_trap_reach);

fn scope(map: u32, instance: u64) -> u128 {
    (u128::from(map) << 64) | u128::from(instance)
}

fn radius(ctx: &ReducerContext, entry: u32) -> Option<i32> {
    let query = ctx.db.game_gameobject_query().entry().find(entry)?;
    wide_radius(&query)
}

pub(crate) fn wide_radius(query: &GameObjectQuery) -> Option<i32> {
    let yards = *query.data.get(2)?;
    (yards > NEAR_RADIUS).then_some(yards)
}

fn index(ctx: &ReducerContext, object: &GameObject, radius: i32) {
    let scope = scope(object.map_id, object.instance_id);
    ctx.db.game_wide_trap().insert(WideTrap {
        go_guid: object.guid,
        entry: object.template_entry,
        scope,
        grid_x: object.grid_x,
        grid_y: object.grid_y,
        radius,
    });
    let reaches = ctx.db.game_wide_trap_reach();
    match reaches.scope().find(scope) {
        None => {
            reaches.insert(WideTrapReach { scope, radius });
        }
        Some(old) if old.radius < radius => {
            reaches.scope().update(WideTrapReach { scope, radius });
        }
        _ => {}
    }
}

pub(super) fn remove(ctx: &ReducerContext, guid: u64) {
    let traps = ctx.db.game_wide_trap();
    let Some(old) = traps.go_guid().find(guid) else {
        return;
    };
    let scope = old.scope;
    traps.go_guid().delete(guid);
    let reaches = ctx.db.game_wide_trap_reach();
    if reaches
        .scope()
        .find(scope)
        .is_some_and(|r| r.radius == old.radius)
    {
        // Recompute only on removal of a maximum, never during player movement.
        let mut radius = 0;
        for row in traps.by_scope_x().filter(scope) {
            if row.radius == old.radius {
                return;
            }
            radius = radius.max(row.radius);
        }
        if radius == 0 {
            reaches.scope().delete(scope);
        } else {
            reaches.scope().update(WideTrapReach { scope, radius });
        }
    }
}

pub(super) fn insert(ctx: &ReducerContext, object: &GameObject) {
    if let Some(yards) = radius(ctx, object.template_entry) {
        index(ctx, object, yards);
    }
}

pub(super) fn moved(ctx: &ReducerContext, object: &GameObject) {
    remove(ctx, object.guid);
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
        .is_some_and(|t| t.type_id == go_type::TRAP)
    {
        insert(ctx, object);
    }
}

pub(crate) fn refresh_wide_traps(ctx: &ReducerContext, entry: u32) {
    let yards = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .filter(|t| t.type_id == go_type::TRAP)
        .and_then(|_| radius(ctx, entry));
    for row in ctx.db.game_wide_trap().by_entry().filter(entry) {
        remove(ctx, row.go_guid);
    }
    if let Some(yards) = yards {
        for object in ctx.db.game_gameobject().by_template_scope().filter(entry) {
            index(ctx, &object, yards);
        }
    }
}

pub(crate) fn clear_wide_traps(ctx: &ReducerContext) {
    let traps = ctx.db.game_wide_trap();
    for row in traps.iter() {
        traps.delete(row);
    }
    let reaches = ctx.db.game_wide_trap_reach();
    for row in reaches.iter() {
        reaches.delete(row);
    }
}

pub(crate) fn rebuild_wide_traps(ctx: &ReducerContext) {
    clear_wide_traps(ctx);
    for template in ctx
        .db
        .game_gameobject_template()
        .by_type()
        .filter(go_type::TRAP)
    {
        if let Some(yards) = radius(ctx, template.entry) {
            for object in ctx
                .db
                .game_gameobject()
                .by_template_scope()
                .filter(template.entry)
            {
                index(ctx, &object, yards);
            }
        }
    }
}

/// Whether a wide trap could start in the cell for a body of the radius `padding`. As in the search,
/// the widest radius of the Instance counts for each: an outside edit of a query leaves its rows behind.
pub(super) fn reaches_cell(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    cell: i64,
    padding: f32,
) -> bool {
    let scope = scope(map, instance);
    let Some(reach) = ctx.db.game_wide_trap_reach().scope().find(scope) else {
        return false;
    };
    let (x, y) = grid_cell_of_id(cell);
    let most = ((reach.radius as f32 + padding) / GRID_CELL_SIZE).ceil() as i32;
    let traps = ctx.db.game_wide_trap();
    let mut near = traps.by_scope_x().filter((scope, x - most..=x + most));
    near.any(|trap| (trap.grid_y - y).abs() <= most)
}

pub(super) fn candidates<'a>(
    ctx: &'a ReducerContext,
    player: &crate::WorldEntity,
    x: f32,
    y: f32,
    padding: f32,
) -> impl Iterator<Item = GameObject> + 'a {
    let scope = scope(player.map_id, player.instance_id);
    ctx.db
        .game_wide_trap_reach()
        .scope()
        .find(scope)
        .into_iter()
        .flat_map(move |reach| {
            let (x0, x1, y0, y1) = covering_cell_box(x, y, reach.radius as f32 + padding);
            ctx.db
                .game_wide_trap()
                .by_scope_x()
                .filter((scope, x0..=x1))
                .filter(move |row| (y0..=y1).contains(&row.grid_y))
                .filter_map(move |row| ctx.db.game_gameobject().guid().find(row.go_guid))
        })
}
