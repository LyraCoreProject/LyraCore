//! The one place that chooses what a pass scans: docs/architecture.md#passes-of-a-walking-viewer.

use super::held::Footprint;
use super::objects::Spot;
use super::*;
use crate::compact::body::Body;
use crate::compact::lanes::Edges;
use crate::compact::leg::Leg;
use crate::compact::scan::{self, Own};

/// Everything around the eye that the step does not settle, except the viewer itself.
#[derive(Default)]
pub(super) struct Around {
    pub(super) units: Vec<Footprint>,
    pub(super) things: Vec<Thing>,
    /// Certainly out of sight, although the viewer can hold their Grants.
    pub(super) gone: Vec<(u8, u64)>,
    pub(super) own: Own,
}

/// A GameObject, a Corpse or a DynamicObject.
pub(super) struct Thing {
    pub(super) layer: u8,
    pub(super) spot: Spot,
    /// Its own sight range, 0 for the range of the map.
    pub(super) own_sight_yd: f32,
}

/// The pass of a viewer whose body stood at `from` when the last one ended.
pub(super) struct Pass<'a> {
    pub(super) viewer: &'a AoiViewer,
    pub(super) view: &'a Sight,
    pub(super) step: Option<&'a Step>,
    pub(super) from: Option<(f32, f32)>,
}

pub(super) fn scan(ctx: &ReducerContext, pass: &Pass) -> Around {
    if crate::compact::ready(ctx) {
        pass.scan_lanes(crate::time::now_micros(ctx))
    } else {
        pass.scan_blocks(ctx)
    }
}

/// Every unit with a veil within `reach` of the eye, and maybe more units.
pub(super) fn maybe_veiled(
    ctx: &ReducerContext,
    viewer: &AoiViewer,
    view: &Sight,
    reach: f32,
) -> Vec<u64> {
    let place = (viewer.map_id, viewer.instance_id);
    let eye = (view.eye.x, view.eye.y);
    if crate::compact::ready(ctx) {
        // The scan leaves out all in reach that range alone decides.
        let edges = Edges {
            from: eye,
            to: eye,
            near: f32::INFINITY,
            far: reach,
            since: u32::MAX,
        };
        let mut veiled = Vec::new();
        scan::around(place, edges, edges, |body, _| {
            if body.is(Body::VEILED) {
                veiled.push(body.guid);
            }
        });
        return veiled;
    }
    let cells = covering_cell_disc(eye.0, eye.1, reach + GRID_CELL_SIZE)
        .flat_map(|(x, low, high)| column_ranges(x, low, high))
        .map(|cells| (place.0, place.1, cells));
    let mut found = Vec::new();
    held::units_in(ctx, cells, place, |unit, _| {
        if !unit.open {
            found.push(unit.guid);
        }
    });
    found
}

/// Whether a scan can leave out what a step settles since a pass that ended at `clock`.
pub(super) fn may_step(place: (u32, u64), clock: u32) -> bool {
    if crate::compact::follows() {
        scan::knows_since(clock)
    } else {
        !held::has_wide_units(place)
    }
}

/// See [`scan::tested`].
pub(super) fn tested(ctx: &ReducerContext, guid: u64, at: u32) {
    if crate::compact::follows() {
        scan::tested(guid, at);
    } else {
        held::tested(ctx, guid, at);
    }
}

/// See [`scan::untested`].
pub(super) fn untested(guid: u64) {
    if crate::compact::follows() {
        scan::untested(guid);
    } else {
        held::untested(guid);
    }
}

/// The way from a point to the body of a viewer, and the radius of the body, if both are known.
pub(super) fn body_offset(
    ctx: &ReducerContext,
    viewer: &AoiViewer,
    at: Position,
) -> Option<(f32, f32, f32)> {
    if !crate::compact::follows() {
        return held::body_offset(ctx.timestamp, viewer, at);
    }
    let (x, y, radius) = scan::standing(viewer.guid, (viewer.map_id, viewer.instance_id))?;
    Some((x - at.x, y - at.y, radius))
}

impl Around {
    pub(super) fn is_empty(&self) -> bool {
        self.units.is_empty() && self.things.is_empty() && self.gone.is_empty()
    }

    fn add(&mut self, body: &Body, leg: Option<&Leg>, map: u32, now_micros: u64) {
        let open = !body.is(Body::HIDES | Body::VEILED);
        if body.is(Body::OBJECT) {
            return self.things.push(Thing {
                layer: body.layer(),
                spot: Spot {
                    guid: body.guid,
                    entry: body.template,
                    x: body.x,
                    y: body.y,
                    z: body.z,
                    open,
                    ..Spot::default()
                },
                own_sight_yd: body.own_sight_yd,
            });
        }
        let far = body.own_sight_yd != 0.;
        let walks = leg.and_then(|leg| leg.at(body, now_micros));
        let (x, y) = walks.unwrap_or((body.x, body.y));
        self.units.push(Footprint {
            guid: body.guid,
            x,
            y,
            radius: if far {
                unit_range(map, body.own_sight_yd, true)
            } else {
                body.radius
            },
            leg: leg
                .filter(|_| !far && walks.is_none())
                .map(|leg| (leg.middle.0, leg.middle.1, leg.reach)),
            open: open && !far,
            cell: 0,
            far,
        });
    }
}

impl Pass<'_> {
    fn place(&self) -> (u32, u64) {
        (self.viewer.map_id, self.viewer.instance_id)
    }

    fn scan_lanes(&self, now_micros: u64) -> Around {
        let (map, _) = self.place();
        let [units, objects] = match self.step {
            Some(step) => step.edges(),
            None => self.view.edges(),
        };
        let mut around = Around {
            own: scan::own(self.viewer.guid).unwrap_or_default(),
            ..Around::default()
        };
        let viewer = self.viewer.guid;
        let gone = scan::around(self.place(), units, objects, |body, leg| {
            if body.guid == viewer {
                return;
            }
            if self.view.reads_cell_of(body) {
                around.add(body, leg, map, now_micros);
            } else {
                around.gone.push((body.layer(), body.guid));
            }
        });
        let gone = gone.into_iter().filter(|(_, guid)| *guid != viewer);
        around.gone.extend(gone);
        around
    }

    fn scan_blocks(&self, ctx: &ReducerContext) -> Around {
        let (viewer, view) = (self.viewer, self.view);
        let mut around = Around::default();
        let cells = |padding: f32| {
            view.cells(padding)
                .map(|cells| (viewer.map_id, viewer.instance_id, cells))
        };
        let before = held::unit(viewer.guid);
        let mut standing = None;
        // Unit display radii vary. Objects use the fixed world-object radius.
        held::units_in(ctx, cells(GRID_CELL_SIZE), self.place(), |unit, changed| {
            if unit.guid == viewer.guid {
                standing = Some(*unit).filter(|unit| unit.leg.is_none());
            } else if !self.step.is_some_and(|s| s.settles_unit(unit, changed)) {
                around.units.push(*unit);
            }
        });
        // What was in sight at the start of a step can stand that much farther away now.
        let reach = OBJECT_RADIUS + self.step.map_or(0., Step::length);
        let blocks = blocks::covering(cells(reach)).into_iter();
        self.objects(ctx, blocks, &mut around.things);
        self.corpses_and_effects(ctx, || cells(reach), &mut around.things);
        let only_walked = before
            .zip(standing)
            .is_some_and(|((before, changed), now)| {
                changed == passes::TESTED
                    && Some((before.x, before.y)) == self.from
                    && now.only_walked_from(before)
            });
        around.own = Own {
            stands: standing.is_some(),
            only_walked,
        };
        around
    }
}

/// What the tables hold around the eye, for WASM.
impl Pass<'_> {
    fn objects(
        &self,
        ctx: &ReducerContext,
        blocks: impl Iterator<Item = (blocks::BlockKey, blocks::Cells)>,
        things: &mut Vec<Thing>,
    ) {
        let (map, instance) = self.place();
        let sights: Vec<GameObjectSight> = ctx
            .db
            .game_gameobject_sight()
            .by_map()
            .filter(map)
            .collect();
        let game_object = |spot, own_sight_yd| Thing {
            layer: GAME_OBJECT,
            spot,
            own_sight_yd,
        };
        for (block, covered) in blocks {
            let (read_at, objects) = objects::in_block(ctx, block, covered);
            let settled = |o: &Spot| self.step.is_some_and(|s| s.settles_object(o, read_at));
            let ordinary = objects
                .filter(|o| !settled(o))
                .filter(|o| !has_own_sight(ctx, &sights, o.guid, self.place()));
            things.extend(ordinary.map(|spot| game_object(spot, 0.)));
        }
        things.extend(sights.iter().filter_map(|row| {
            let object = row.object(ctx, instance)?;
            Some(game_object(Spot::of(ctx, &object), row.distance_yd))
        }));
    }

    fn corpses_and_effects<C: Iterator<Item = (u32, u64, RangeInclusive<i64>)>>(
        &self,
        ctx: &ReducerContext,
        cells: impl Fn() -> C,
        things: &mut Vec<Thing>,
    ) {
        let thing = |layer, guid, x, y| Thing {
            layer,
            spot: Spot {
                guid,
                x,
                y,
                ..Spot::default()
            },
            own_sight_yd: 0.,
        };
        let corpses = ctx.db.game_corpse();
        if corpses.count() != 0 {
            let near = cells().flat_map(|cells| corpses.by_cell().filter(cells));
            things.extend(near.map(|row| thing(CORPSE, row.guid, row.x, row.y)));
        }
        let effects = ctx.db.game_dynamic_object();
        if effects.count() != 0 {
            let near = cells().flat_map(|cells| effects.by_cell().filter(cells));
            things.extend(near.map(|row| thing(DYNAMIC_OBJECT, row.guid, row.x, row.y)));
        }
    }
}

impl Sight {
    /// The ranges of a grid that cover all that a new or a held Grant can reach, and `padding`.
    pub(super) fn cells(&self, padding: f32) -> impl Iterator<Item = RangeInclusive<i64>> {
        let radius = object_range(self.viewer.map_id, 0., true) + self.radius + padding;
        covering_cell_disc(self.eye.x, self.eye.y, radius)
            .flat_map(|(x, low, high)| column_ranges(x, low, high))
    }

    /// Whether the unit stands in the cells that a full pass reads. A large model can be in range
    /// beyond them, and only a pass of the unit itself shows it there.
    fn reads_cell_of(&self, body: &Body) -> bool {
        if body.is(Body::OBJECT) || body.own_sight_yd != 0. {
            return true;
        }
        let sure = object_range(self.viewer.map_id, 0., true) + GRID_CELL_SIZE;
        within_range(self.eye.x - body.x, self.eye.y - body.y, sure) || {
            let cell = lyracore_shared::spatial::cell_id_at(body.x, body.y);
            self.cells(GRID_CELL_SIZE)
                .any(|cells| cells.contains(&cell))
        }
    }

    /// For a full pass: nothing in range is settled, and nothing out of range has to be asked.
    fn edges(&self) -> [Edges; 2] {
        /// Keeps rounding from deciding a pair.
        const MARGIN_YD: f32 = 0.1;
        let map = self.viewer.map_id;
        let units = if self.viewer.is_flying() {
            flight_range(true, true, 0.)
        } else {
            creature_range(map, 0, true)
        };
        // A flyer has the range of the open world. A lane adds what an object has over its own map.
        let objects = object_range(map, 0., true).max(object_range(0, 0., true));
        let eye = (self.eye.x, self.eye.y);
        [units, objects].map(|range| Edges {
            from: eye,
            to: eye,
            near: f32::NEG_INFINITY,
            far: range + self.radius + MARGIN_YD,
            since: u32::MAX,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_leaves_out_a_unit_beyond_the_cells_that_it_reads() {
        let viewer = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        let sight = Sight {
            gm: OnceCell::new(),
            world: ViewerWorld::new(viewer.guid),
            eye: Position::stored(&viewer),
            viewer: viewer.into(),
            from_body: true,
            radius: OBJECT_RADIUS,
        };
        let reads = |x| {
            let mut body = Body::new(2);
            body.x = x;
            sight.reads_cell_of(&body)
        };
        assert!(reads(120.) && !reads(200.));
    }
}
