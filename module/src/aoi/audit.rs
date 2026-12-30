//! Fixture builds repeat each AOI pass with one full read per pair and compare the outcomes.

use std::collections::BTreeSet;

use lyracore_shared::constants::creature_traits::FRIENDLY_ONLY;
use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::spatial::GRID_CELL_SIZE;
use spacetimedb::ReducerContext;

use super::*;
use crate::gameobject::game_gameobject_template;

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

/// A build without this audit ends the pass before it looks at the Grants.
pub(super) fn early_end<T: sight::Keyed>(ends_here: bool, seen: &Seen<T>) {
    assert!(
        !ends_here || seen.gone().is_empty() && seen.new.is_empty(),
        "AOI AUDIT: a pass that ends early leaves out a change of a Grant"
    );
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
fn cells_of(
    viewer: &AoiViewer,
    view: &Sight,
    padding: f32,
) -> impl Iterator<Item = (u32, u64, RangeInclusive<i64>)> {
    let (map, instance) = (viewer.map_id, viewer.instance_id);
    let cells = view.cells(padding);
    cells.map(move |cells| (map, instance, cells))
}

fn units_of(ctx: &ReducerContext, viewer: &AoiViewer, view: &Sight) -> Vec<WorldEntity> {
    let entities = ctx.db.game_world_entity();
    let near = cells_of(viewer, view, GRID_CELL_SIZE)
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
    Rc::make_mut(&mut old.viewer).orientation = before.orientation;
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
    existing: &sight::List<sight::Held>,
    wanted: &BTreeSet<(u8, u64)>,
) {
    let (map, instance) = (viewer.map_id, viewer.instance_id);
    let mut full: BTreeSet<_> = units_of(ctx, viewer, view)
        .into_iter()
        .filter(|unit| full_sight(ctx, view, unit, existing.holds((WORLD_ENTITY, unit.guid))))
        .map(|unit| (WORLD_ENTITY, unit.guid))
        .collect();
    full.insert((WORLD_ENTITY, viewer.guid));
    for key in cells_of(viewer, view, OBJECT_RADIUS) {
        for object in ctx.db.game_gameobject().by_cell().filter(key.clone()) {
            if sight(ctx, &object).is_none()
                && view.in_object_range(object.x, object.y, 0., || {
                    view.holds(ctx, GAME_OBJECT, object.guid)
                })
                && ViewerWorld::new(viewer.guid).sees(ctx, &objects::Spot::of(ctx, &object))
            {
                full.insert((GAME_OBJECT, object.guid));
            }
        }
        for corpse in ctx.db.game_corpse().by_cell().filter(key.clone()) {
            if view.in_object_range(corpse.x, corpse.y, 0., || {
                view.holds(ctx, CORPSE, corpse.guid)
            }) {
                full.insert((CORPSE, corpse.guid));
            }
        }
        for object in ctx.db.game_dynamic_object().by_cell().filter(key.clone()) {
            if view.in_object_range(object.x, object.y, 0., || {
                view.holds(ctx, DYNAMIC_OBJECT, object.guid)
            }) {
                full.insert((DYNAMIC_OBJECT, object.guid));
            }
        }
    }
    for row in ctx.db.game_gameobject_sight().by_map().filter(map) {
        let Some(object) = row.object(ctx, instance) else {
            continue;
        };
        let key = (GAME_OBJECT, object.guid);
        if view.object(ctx, &object, row.distance_yd, || existing.holds(key)) {
            full.insert(key);
        }
    }
    for template in ctx
        .db
        .game_gameobject_template()
        .by_type()
        .filter(lyracore_shared::constants::go_type::ELEVATOR)
    {
        let copies = ctx.db.game_gameobject().by_template_scope();
        for object in copies.filter((template.entry, map, instance)) {
            if view.world.sees(ctx, &objects::Spot::of(ctx, &object)) {
                full.insert((GAME_OBJECT, object.guid));
            }
        }
    }
    let transports = crate::transport::visible_on(ctx, map, instance);
    full.extend(transports.iter().map(|guid| (TRANSPORT, *guid)));
    assert_eq!(*wanted, full, "AOI AUDIT: grants of viewer {}", viewer.guid);
}
