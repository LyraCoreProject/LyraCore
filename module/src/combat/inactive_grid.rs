use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::{table, ReducerContext, Table};

use crate::{game_creature_ai_state, game_threat, game_world_entity};

// vmangos GridStates checks active grids every GridCleanUpDelay / 10 (300 seconds / 10).
const CHECK_INTERVAL_MS: u64 = 30_000;
const GRID_SIZE: f32 = lyracore_shared::terrain::ADT_SIZE;
const CELLS_PER_GRID: i32 = 16;
const CELL_SIZE: f32 = GRID_SIZE / CELLS_PER_GRID as f32;

type Grid = (u32, u64, i32, i32);

#[table(
    accessor = game_creature_combat_grid,
    name = "volatile_game_creature_combat_grid",
    index(accessor = by_grid, btree(columns = [map_id, instance_id, grid_x, grid_y]))
)]
pub struct CreatureCombatGrid {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub grid_x: i32,
    pub grid_y: i32,
    pub check_at_ms: u64,
}

crate::outside_table_catalog!(game_creature_combat_grid);

/// An evade can change the attack rows and their iteration order.
pub(super) fn evade_inactive_grids(ctx: &ReducerContext) -> bool {
    let mut evaded = false;
    let now_ms = crate::time::now_ms(ctx);
    let entities = ctx.db.game_world_entity();
    let candidates: BTreeSet<_> = ctx
        .db
        .game_threat()
        .iter()
        .map(|t| t.creature_guid)
        .collect();
    let mut grids: BTreeMap<Grid, Vec<u64>> = BTreeMap::new();
    for guid in candidates {
        if crate::MeleeAttack::get(ctx, guid).is_some() {
            continue;
        }
        let Some(c) = entities.guid().find(guid) else {
            continue;
        };
        if c.is_player() || c.dead || c.owner_guid != 0 {
            continue;
        }
        if crate::threat::top_threat_target(ctx, guid).is_none() {
            evaded = true;
            super::swing::evade(ctx, guid);
            continue;
        }
        let at = crate::world::position(ctx, &c);
        grids
            .entry((
                c.map_id,
                c.instance_id,
                coordinate(at.x, GRID_SIZE, 32),
                coordinate(at.y, GRID_SIZE, 32),
            ))
            .or_default()
            .push(guid);
    }
    let timers = ctx.db.game_creature_combat_grid();
    for row in timers.iter() {
        if !grids.contains_key(&(row.map_id, row.instance_id, row.grid_x, row.grid_y)) {
            timers.id().delete(row.id);
        }
    }
    for (grid, creatures) in grids {
        let (map_id, instance_id, grid_x, grid_y) = grid;
        let Some(mut timer) = timers.by_grid().filter(grid).next() else {
            timers.insert(CreatureCombatGrid {
                id: 0,
                map_id,
                instance_id,
                grid_x,
                grid_y,
                check_at_ms: now_ms.saturating_add(CHECK_INTERVAL_MS),
            });
            continue;
        };
        if now_ms < timer.check_at_ms {
            continue;
        }
        if active_objects_near_grid(ctx, grid) {
            timer.check_at_ms = now_ms.saturating_add(CHECK_INTERVAL_MS);
            timers.id().update(timer);
        } else {
            timers.id().delete(timer.id);
            for creature in creatures {
                evaded = true;
                super::swing::evade(ctx, creature);
            }
        }
    }
    evaded
}

// GridDefines::Compute uses double intermediates and a half-cell offset.
fn coordinate(position: f32, size: f32, center: i32) -> i32 {
    ((f64::from(position) - f64::from(size / 2.0)) / f64::from(size) + f64::from(center) + 0.5)
        as i32
}

/// vmangos `Map::GetGridActivationDistance` at its code's default visibility distances, in yards.
/// 533 is `DEFAULT_VISIBILITY_BG`; the shipped `mangosd.conf` sets battlegrounds to 180.
pub(crate) fn grid_activation_distance(map_id: u32) -> f32 {
    if lyracore_shared::instance::BATTLEGROUND_MAPS.contains(&map_id) {
        533.0
    } else if lyracore_shared::instance::is_dungeon_map(map_id) {
        170.0
    } else {
        100.0
    }
}

pub(crate) fn same_grid(a: (f32, f32), b: (f32, f32)) -> bool {
    let grid = |v| coordinate(v, GRID_SIZE, 32);
    grid(a.0) == grid(b.0) && grid(a.1) == grid(b.1)
}

pub(crate) fn grid_active_at(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    x: f32,
    y: f32,
) -> bool {
    active_objects_near_grid(
        ctx,
        (
            map,
            instance,
            coordinate(x, GRID_SIZE, 32),
            coordinate(y, GRID_SIZE, 32),
        ),
    )
}

fn active_objects_near_grid(ctx: &ReducerContext, grid: Grid) -> bool {
    objects_cover_grid(ctx, grid, false)
}

// Map::Add loads the cells visible to each player. The wider ActiveObjectsNearGrid
// margin keeps an existing grid alive but does not load a neighboring grid.
pub(crate) fn grid_loaded_at(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    x: f32,
    y: f32,
) -> bool {
    objects_cover_grid(
        ctx,
        (
            map,
            instance,
            coordinate(x, GRID_SIZE, 32),
            coordinate(y, GRID_SIZE, 32),
        ),
        true,
    )
}

fn loads_axis(at: f32, visibility: f32, grid: i32) -> bool {
    (coordinate(at - visibility, GRID_SIZE, 32)..=coordinate(at + visibility, GRID_SIZE, 32))
        .contains(&grid)
}

fn objects_cover_grid(ctx: &ReducerContext, grid: Grid, loading: bool) -> bool {
    let (map_id, instance_id, grid_x, grid_y) = grid;
    let visibility = grid_activation_distance(map_id);
    let margin = (visibility / CELL_SIZE).ceil() as i32 + 1;
    let center_x = (grid_x as f32 - 32.0 + 0.5) * GRID_SIZE;
    let center_y = (grid_y as f32 - 32.0 + 0.5) * GRID_SIZE;
    let radius = GRID_SIZE / 2.0 + (margin + 1) as f32 * CELL_SIZE;
    let covers = |x: f32, y: f32| {
        if loading {
            return loads_axis(x, visibility, grid_x) && loads_axis(y, visibility, grid_y);
        }
        let inside = |at, grid| {
            let first = grid * CELLS_PER_GRID;
            (first - margin..=first + CELLS_PER_GRID + margin)
                .contains(&coordinate(at, CELL_SIZE, 512))
        };
        inside(x, grid_x) && inside(y, grid_y)
    };
    crate::helpers::entities_near(ctx, map_id, instance_id, center_x, center_y, radius)
        .into_iter()
        .any(|e| {
            let active = e.is_player()
                || ctx
                    .db
                    .game_creature_ai_state()
                    .creature_guid()
                    .find(e.guid)
                    .is_some_and(|state| state.active_object);
            if !active {
                return false;
            }
            let at = crate::world::position(ctx, &e);
            covers(at.x, at.y)
        })
        || crate::gameobject::active_placement_in(
            ctx,
            map_id,
            instance_id,
            (center_x, center_y),
            radius,
            covers,
        )
}

#[test]
fn keeping_a_grid_active_does_not_load_it_across_the_extra_cell_margin() {
    let adjacent = coordinate(10500.0, GRID_SIZE, 32);
    assert!(!loads_axis(10800.0, 100.0, adjacent));
    assert!(loads_axis(10750.0, 100.0, adjacent));
}
