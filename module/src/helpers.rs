use crate::{game_character, game_operator, game_world_entity, Character, WorldEntity};
use spacetimedb::{ReducerContext, Table};
use std::rc::Rc;

pub(crate) fn require_operator(ctx: &ReducerContext) -> Result<(), String> {
    match ctx.db.game_operator().id().find(0) {
        Some(op) if op.identity == ctx.sender() => Ok(()),
        Some(_) => Err("operator only".to_string()),
        None => Err("operator not claimed".to_string()),
    }
}

/// Whether the Host calls as this database, which it does for a schedule and to start the Shard. A
/// publisher can create a database under its own identity, but calls over a connection.
pub(crate) fn called_by_host(ctx: &ReducerContext) -> bool {
    ctx.sender() == ctx.database_identity() && ctx.connection_id().is_none()
}

pub(crate) fn acting_entity_by_guid(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    gate_by_guid(ctx, ctx.db.game_world_entity().guid().find(guid), |e| {
        e.guid
    })
}

pub(crate) fn character_by_guid(ctx: &ReducerContext, guid: u64) -> Option<Character> {
    read_character(ctx, guid, true)
}

/// For a list built without changing either Transfer fence.
pub(crate) fn characters_by_guid(ctx: &ReducerContext) -> impl Fn(u64) -> Option<Character> + '_ {
    use crate::transfer::{game_transfer_in, game_transfer_out};
    let transfers =
        ctx.db.game_transfer_out().count() != 0 || ctx.db.game_transfer_in().count() != 0;
    move |guid| read_character(ctx, guid, transfers)
}

fn read_character(ctx: &ReducerContext, guid: u64, transfers: bool) -> Option<Character> {
    let character = ctx.db.game_character().guid().find(guid)?;
    gate_in_transit(
        Some(character),
        transfers && crate::transfer::is_in_transit(ctx, guid),
    )
}

pub(crate) fn character_account(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    account_of(ctx, guid, character_by_guid(ctx, guid))
}

pub(crate) fn character_accounts(ctx: &ReducerContext) -> impl Fn(u64) -> Option<u64> + '_ {
    let local = characters_by_guid(ctx);
    move |guid| account_of(ctx, guid, local(guid))
}

fn account_of(ctx: &ReducerContext, guid: u64, local: Option<Character>) -> Option<u64> {
    use crate::native::directory::game_character_profile;
    local.map(|character| character.account_id).or_else(|| {
        ctx.db
            .game_character_profile()
            .guid()
            .find(guid)
            .map(|profile| profile.account_id)
    })
}

pub(crate) fn account_rank(ctx: &ReducerContext, guid: u64) -> u8 {
    character_account(ctx, guid).map_or(0, |account| crate::auth::gm_level(ctx, account))
}

pub(crate) fn same_account(ctx: &ReducerContext, first: u64, second: u64) -> bool {
    matches!((character_account(ctx, first), character_account(ctx, second)), (Some(a), Some(b)) if a != 0 && a == b)
}

/// Credits the live purse, or the stored Character's, and returns the copper that did not fit.
pub(crate) fn credit_purse(ctx: &ReducerContext, guid: u64, copper: u32) -> u32 {
    if let Some(mut entity) = acting_entity_by_guid(ctx, guid) {
        let (money, unpaid) = purse_credit(entity.money, copper);
        entity.money = money;
        entity.update(ctx);
        unpaid
    } else if let Some(mut character) = character_by_guid(ctx, guid) {
        let (money, unpaid) = purse_credit(character.money, copper);
        character.money = money;
        ctx.db.game_character().guid().update(character);
        unpaid
    } else {
        copper
    }
}

fn purse_credit(money: u32, copper: u32) -> (u32, u32) {
    let credited = copper.min(u32::MAX - money);
    (money + credited, copper - credited)
}

pub(crate) fn character_by_name(ctx: &ReducerContext, name: &str) -> Option<Character> {
    characters_by_name(ctx, name).next()
}

pub(crate) fn characters_by_name<'a>(
    ctx: &'a ReducerContext,
    name: &'a str,
) -> impl Iterator<Item = Character> + 'a {
    crate::character::guids_by_folded_name(ctx, name)
        .into_iter()
        .filter_map(|guid| character_by_guid(ctx, guid))
        .filter(move |character| character.name.eq_ignore_ascii_case(name))
}

fn gate_by_guid<T>(
    ctx: &ReducerContext,
    candidate: Option<T>,
    guid_of: impl Fn(&T) -> u64,
) -> Option<T> {
    let in_transit = candidate
        .as_ref()
        .is_some_and(|row| crate::transfer::is_in_transit(ctx, guid_of(row)));
    gate_in_transit(candidate, in_transit)
}

// Transfer-fenced Characters are absent from ordinary gameplay reads.
pub(crate) fn gate_in_transit<T>(candidate: Option<T>, in_transit: bool) -> Option<T> {
    if in_transit {
        None
    } else {
        candidate
    }
}

pub(crate) fn entities_near(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    radius: f32,
) -> Vec<Rc<WorldEntity>> {
    let (gx0, gx1, gy0, gy1) = lyracore_shared::spatial::covering_cell_box(x, y, radius);
    let entities = ctx.db.game_world_entity();
    let mut out = Vec::new();
    for gx in gx0..=gx1 {
        for gy in gy0..=gy1 {
            let cell = lyracore_shared::spatial::grid_cell_id(gx, gy);
            out.extend(
                entities
                    .by_cell()
                    .filter((map_id, instance_id, cell))
                    .shared(),
            );
        }
    }
    out
}

// Past this many cells, one partition read beats a lookup per cell; radii reach 50,000 yd.
const AREA_CELL_LIMIT: i64 = 100;

pub(crate) fn within_area_cell_limit(x: f32, y: f32, radius: f32) -> bool {
    let (gx0, gx1, gy0, gy1) = lyracore_shared::spatial::covering_cell_box(x, y, radius);
    let span = |low: i32, high: i32| i64::from(high) - i64::from(low) + 1;
    span(gx0, gx1).saturating_mul(span(gy0, gy1)) <= AREA_CELL_LIMIT
}

/// The partition's entities that may lie within `radius` of (x, y); callers check the distance.
pub(crate) fn area_candidates(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    radius: f32,
) -> Vec<Rc<WorldEntity>> {
    if within_area_cell_limit(x, y, radius) {
        return entities_near(ctx, map_id, instance_id, x, y, radius);
    }
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((map_id, instance_id))
        .shared()
        .collect()
}

pub(crate) fn in_same_partition(e: &WorldEntity, map_id: u32, instance_id: u64) -> bool {
    e.map_id == map_id && e.instance_id == instance_id
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn nearest_entity(
    ctx: &ReducerContext,
    origin: &WorldEntity,
    mut pred: impl FnMut(&WorldEntity) -> bool,
) -> Option<WorldEntity> {
    let mut best: Option<(WorldEntity, f32)> = None;
    let partition = (origin.map_id, origin.instance_id);
    for e in ctx.db.game_world_entity().by_cell().filter(partition) {
        if !pred(&e) {
            continue;
        }
        let d =
            crate::world::Position::stored(&e).dist_2d_sq(&crate::world::Position::stored(origin));
        if best
            .as_ref()
            .is_none_or(|(b, bd)| (d, e.guid) < (*bd, b.guid))
        {
            best = Some((e, d));
        }
    }
    best.map(|(e, _)| e)
}

pub(crate) fn live_entity(ctx: &ReducerContext, guid: u64) -> Result<WorldEntity, String> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("no live entity for guid {guid}"))
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn require_character(ctx: &ReducerContext, guid: u64) -> Result<Character, String> {
    character_by_guid(ctx, guid).ok_or_else(|| format!("no character {guid}"))
}

pub(crate) fn grid_of(ctx: &ReducerContext, guid: u64) -> (u32, u64, i32, i32) {
    crate::pass::unit(ctx, guid)
        .map(|e| entity_addr(&e))
        .unwrap_or((0, 0, 0, 0))
}

pub(crate) fn entity_addr(e: &WorldEntity) -> (u32, u64, i32, i32) {
    (e.map_id, e.instance_id, e.grid_x, e.grid_y)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_200_yard_area_reads_cells_and_a_zone_wide_area_reads_its_map() {
        assert!(within_area_cell_limit(-8920.0, -180.0, 200.0));
        assert!(!within_area_cell_limit(-8920.0, -180.0, 50_000.0));
        assert!(!within_area_cell_limit(0.0, 0.0, f32::INFINITY));
    }

    #[test]
    fn purse_credit_pays_copper_that_fits() {
        assert_eq!(purse_credit(100, 50), (150, 0));
    }

    #[test]
    fn purse_credit_returns_copper_beyond_a_full_purse() {
        assert_eq!(purse_credit(u32::MAX - 10, 25), (u32::MAX, 15));
    }

    #[test]
    fn purse_credit_pays_nothing_into_a_full_purse() {
        assert_eq!(purse_credit(u32::MAX, 25), (u32::MAX, 25));
    }

    pub(crate) fn entity(
        guid: u64,
        map_id: u32,
        instance_id: u64,
        grid_x: i32,
        grid_y: i32,
    ) -> WorldEntity {
        WorldEntity {
            grid_x,
            grid_y,
            cell: lyracore_shared::spatial::grid_cell_id(grid_x, grid_y),
            health: 1,
            max_health: 1,
            level: 1,
            ..WorldEntity::blank(guid, map_id, instance_id, [0.0; 4])
        }
    }
}
