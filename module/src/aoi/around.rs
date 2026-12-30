//! The one place that chooses what a pass scans: docs/architecture.md#passes-of-a-walking-viewer.

use super::held::Footprint;
use super::objects::Spot;
use super::*;
use crate::compact::body::Body;
use crate::compact::lanes::Edges;
use crate::compact::scan::{self, Met, Own};

/// Everything around the eye that the step does not settle, except the viewer itself.
#[derive(Default)]
pub(super) struct Around {
    pub(super) units: Vec<Footprint>,
    pub(super) objects: Vec<Spot>,
    /// Certainly out of sight, although the viewer can hold their Grants.
    pub(super) gone: Vec<(u8, u64)>,
    pub(super) own: Own,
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
        let met = scan::around(place, edges, edges, crate::time::now_micros(ctx))
            .met
            .into_iter();
        let veiled = met.filter(|met| met.body.is(Body::VEILED));
        return veiled.map(|met| met.body.guid).collect();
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
    /// They can see the viewer as well.
    pub(super) fn characters(&self) -> impl Iterator<Item = u64> + '_ {
        let units = self.units.iter().map(|unit| unit.guid);
        let gone = self.gone.iter().filter(|(layer, _)| *layer == WORLD_ENTITY);
        let all = units.chain(gone.map(|(_, guid)| *guid));
        all.filter(|guid| lyracore_shared::guid::high(*guid) == 0)
    }

    fn add(&mut self, met: &Met, map: u32) {
        let body = &met.body;
        let open = !body.is(Body::HIDES | Body::VEILED);
        if body.is(Body::OBJECT) {
            return self.objects.push(Spot {
                guid: body.guid,
                entry: body.template,
                x: body.x,
                y: body.y,
                z: body.z,
                open,
                ..Spot::default()
            });
        }
        let far = body.far_milliyards != 0;
        self.units.push(Footprint {
            guid: body.guid,
            x: met.at.0,
            y: met.at.1,
            radius: if far {
                creature_range(map, body.far_milliyards, true)
            } else {
                body.radius
            },
            leg: met.leg.filter(|_| !far),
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
        let found = scan::around(self.place(), units, objects, now_micros);
        for met in found.met {
            if met.body.guid == self.viewer.guid {
                continue;
            }
            if self.view.reads_cell_of(&met.body) {
                around.add(&met, map);
            } else {
                around.gone.push((WORLD_ENTITY, met.body.guid));
            }
        }
        let gone = found.gone.into_iter();
        let gone = gone.filter(|(guid, _)| *guid != self.viewer.guid);
        around.gone.extend(gone.map(|(guid, object)| {
            let layer = if object { GAME_OBJECT } else { WORLD_ENTITY };
            (layer, guid)
        }));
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
        for (block, covered) in blocks::covering(cells(reach)) {
            let (read_at, objects) = objects::in_block(ctx, block, covered);
            let settled = |o: &Spot| self.step.is_some_and(|s| s.settles_object(o, read_at));
            around.objects.extend(objects.filter(|o| !settled(o)));
        }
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
        if body.is(Body::OBJECT) || body.far_milliyards != 0 {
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
        let (units, objects) = if self.viewer.is_flying() {
            (flight_range(true, true, 0.), object_range(0, 0., true))
        } else {
            (creature_range(map, 0, true), object_range(map, 0., true))
        };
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
