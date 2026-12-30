//! Fixture builds repeat each AOI pass with one full read per pair and compare the outcomes.

use std::collections::BTreeSet;

use lyracore_shared::constants::creature_traits::FRIENDLY_ONLY;
use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id, GRID_CELL_SIZE};
use spacetimedb::ReducerContext;

use super::*;

fn full_sight(ctx: &ReducerContext, sight: &Sight, entity: &WorldEntity, held: bool) -> bool {
    let viewer = &sight.viewer;
    if (viewer.map_id, viewer.instance_id) != (entity.map_id, entity.instance_id) {
        return false;
    }
    if viewer.guid == entity.guid {
        return true;
    }
    let gm = crate::gm::in_mode(ctx, viewer.guid);
    let living = !viewer.dead && viewer.player_flags & GHOST == 0 && !gm;
    if hidden_from_viewers(ctx, entity)
        || (living && !entity.dead && crate::npc_interaction::invisible_to_living(ctx, entity))
    {
        return false;
    }
    let at = position(ctx, entity);
    let distance = if viewer.is_flying() {
        flight_range(true, held, 0.).max(entity.visibility_milliyards as f32 / 1000.)
    } else {
        creature_range(entity.map_id, entity.visibility_milliyards, held)
    };
    let limit = distance + sight.radius + bounding_radius(ctx, entity);
    if !within_range(sight.eye.x - at.x, sight.eye.y - at.y, limit)
        || (entity.has_trait(FRIENDLY_ONLY)
            && crate::combat::relation(ctx, entity, viewer) != crate::combat::Relation::Friendly)
    {
        return false;
    }
    if entity.is_player() {
        if entity.gm_invisible {
            let rank = crate::auth::gm_level(ctx, viewer.account_id);
            return rank > 0 && rank >= crate::auth::gm_level(ctx, entity.account_id);
        }
        if !sight.grid_visible(ctx, entity, at, None) {
            return false;
        }
    }
    gm || viewer.guid == entity.owner_guid
        || !crate::spell::hidden_by_auras(ctx, viewer, entity, || {
            sight.detects_stealth(ctx, entity, at, held)
        })
}

fn viewers(ctx: &ReducerContext, entity: &WorldEntity) -> Vec<(u64, bool, bool)> {
    let span = unit_span(entity.map_id, entity.visibility_milliyards);
    cells_within(entity.cell, span)
        .flat_map(|cell| {
            let key = (entity.map_id, entity.instance_id, cell);
            ctx.db.game_aoi_viewer().by_cell().filter(key)
        })
        .map(|viewer| {
            let held = player_grant(ctx, viewer.guid, entity.guid).is_some();
            let sees =
                Sight::new(ctx, &viewer).is_some_and(|sight| full_sight(ctx, &sight, entity, held));
            (viewer.guid, held, sees)
        })
        .collect()
}

pub(super) fn subject(ctx: &ReducerContext, entity: &WorldEntity, wanted: &BTreeSet<u64>) {
    let mut full: BTreeSet<_> = viewers(ctx, entity)
        .into_iter()
        .filter_map(|(guid, _, sees)| sees.then_some(guid))
        .collect();
    if entity.is_player() && ctx.db.game_aoi_viewer().guid().find(entity.guid).is_some() {
        full.insert(entity.guid);
    }
    assert_eq!(*wanted, full, "AOI AUDIT: viewers of unit {}", entity.guid);
}

/// Every write of a viewer's unit leaves its stored cell within the hysteresis of the body.
pub(super) fn stored_cell(ctx: &ReducerContext, entity: &WorldEntity) {
    let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(entity.guid) else {
        return;
    };
    assert!(
        !viewer.looks_from_body(ctx)
            || (viewer.map_id, viewer.instance_id) == (entity.map_id, entity.instance_id)
                // Tests move units by SQL without their cell.
                && (viewer.cell == entity.cell
                    || near_cell(viewer.cell, entity.x, entity.y, AOI_HYSTERESIS_YD)),
        "AOI AUDIT: stored cell of viewer {}",
        entity.guid
    );
}

pub(super) fn leg(ctx: &ReducerContext, entity: &WorldEntity, crosses: bool) {
    let full = viewers(ctx, entity)
        .into_iter()
        .any(|(_, held, sees)| held != sees);
    assert_eq!(crosses, full, "AOI AUDIT: leg of unit {}", entity.guid);
}

/// Every cell that the pass of a viewer can ask about.
fn cells_of(viewer: &AoiViewer, view: &Sight, padding: f32) -> Vec<(u32, u64, i64)> {
    let radius = object_range(viewer.map_id, 0., true) + view.radius + padding;
    let (x0, x1, y0, y1) = covering_cell_box(view.eye.x, view.eye.y, radius);
    (x0..=x1)
        .flat_map(|x| (y0..=y1).map(move |y| grid_cell_id(x, y)))
        .map(|cell| (viewer.map_id, viewer.instance_id, cell))
        .collect()
}

fn units_of(ctx: &ReducerContext, viewer: &AoiViewer, view: &Sight) -> Vec<WorldEntity> {
    let entities = ctx.db.game_world_entity();
    let near = cells_of(viewer, view, GRID_CELL_SIZE)
        .into_iter()
        .flat_map(|key| entities.by_cell().filter(key))
        .filter(|unit| unit.visibility_milliyards == 0);
    let far = entities
        .by_visibility()
        .filter((viewer.map_id, viewer.instance_id, 1u32..));
    near.chain(far)
        .filter(|unit| {
            let reach = creature_range(viewer.map_id, unit.visibility_milliyards, true)
                + 2. * GRID_CELL_SIZE;
            let (dx, dy) = (view.eye.x - unit.x, view.eye.y - unit.y);
            dx.abs().max(dy.abs()) <= reach
        })
        .collect()
}

/// After a turn, the Grants follow every unit whose sight the turn changes.
pub(super) fn facing(ctx: &ReducerContext, viewer: &AoiViewer, before: &WorldEntity) {
    let look = || Sight::new(ctx, viewer).expect("the viewer has a body");
    let (mut old, new) = (look(), look());
    old.viewer.orientation = before.orientation;
    for unit in units_of(ctx, viewer, &new) {
        let held = new.holds(ctx, WORLD_ENTITY, unit.guid);
        let [saw, sees] = [&old, &new].map(|sight| full_sight(ctx, sight, &unit, held));
        assert!(
            saw == sees || held == sees,
            "AOI AUDIT: unit {} after a turn of viewer {}",
            unit.guid,
            viewer.guid
        );
    }
}

pub(super) fn viewer(
    ctx: &ReducerContext,
    viewer: &AoiViewer,
    view: &Sight,
    existing: &grants::List<(u8, u64)>,
    wanted: &BTreeSet<(u8, u64)>,
) {
    let mut full: BTreeSet<_> = units_of(ctx, viewer, view)
        .into_iter()
        .filter(|unit| full_sight(ctx, view, unit, existing.holds((WORLD_ENTITY, unit.guid))))
        .map(|unit| (WORLD_ENTITY, unit.guid))
        .collect();
    full.insert((WORLD_ENTITY, viewer.guid));
    for key in cells_of(viewer, view, OBJECT_RADIUS) {
        for object in ctx.db.game_gameobject().by_cell().filter(key) {
            if sight(ctx, &object).is_none()
                && view.in_object_range(object.x, object.y, 0., || {
                    view.holds(ctx, GAME_OBJECT, object.guid)
                })
                && ViewerWorld::new(viewer.guid).sees(ctx, &object)
            {
                full.insert((GAME_OBJECT, object.guid));
            }
        }
        for corpse in ctx.db.game_corpse().by_cell().filter(key) {
            if view.in_object_range(corpse.x, corpse.y, 0., || {
                view.holds(ctx, CORPSE, corpse.guid)
            }) {
                full.insert((CORPSE, corpse.guid));
            }
        }
        for object in ctx.db.game_dynamic_object().by_cell().filter(key) {
            if view.in_object_range(object.x, object.y, 0., || {
                view.holds(ctx, DYNAMIC_OBJECT, object.guid)
            }) {
                full.insert((DYNAMIC_OBJECT, object.guid));
            }
        }
    }
    // Long-sighted objects, elevators and Transports keep their one derivation.
    let compared = |&&(layer, guid): &&(u8, u64)| match layer {
        TRANSPORT => false,
        GAME_OBJECT => ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .is_some_and(|go| {
                sight(ctx, &go).is_none()
                    && !crate::gameobject::script::is_elevator(ctx, go.template_entry)
            }),
        _ => true,
    };
    let wanted: BTreeSet<_> = wanted.iter().filter(compared).copied().collect();
    let full: BTreeSet<_> = full.iter().filter(compared).copied().collect();
    assert_eq!(wanted, full, "AOI AUDIT: grants of viewer {}", viewer.guid);
}
