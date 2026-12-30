//! What a pass of sight asks of the copy.

use super::lanes::Edges;
use super::*;

/// A body near the edge of sight, or one that can hide or has changed.
pub(crate) struct Met {
    pub(crate) body: Body,
    /// A circle around its whole leg.
    pub(crate) leg: Option<(f32, f32, f32)>,
}

/// What the pass of a walking viewer has to know of the viewer's own body.
#[derive(Clone, Copy, Default)]
pub(crate) struct Own {
    pub(crate) stands: bool,
    /// Only its place changed since every viewer was asked about it, and range alone decides.
    pub(crate) only_walked: bool,
}

#[derive(Default)]
pub(crate) struct Around {
    /// The bodies that a step of an eye does not settle.
    pub(crate) met: Vec<Met>,
    /// What stood here at the last pass and stands nowhere on this map now. `true` for an object.
    pub(crate) gone: Vec<(u64, bool)>,
}

pub(crate) fn around(place: (u32, u64), units: Edges, objects: Edges) -> Around {
    with(|world| world.around(place, units, objects)).unwrap_or_default()
}

/// Whether the copy can name all that left a block after a pass that ended at `clock`.
pub(crate) fn knows_since(clock: u32) -> bool {
    with(|world| world.left_unnamed <= clock).unwrap_or_default()
}

pub(crate) fn own(guid: u64) -> Option<Own> {
    with(|world| {
        let body = world.body(guid)?;
        let stands = body.leg == NONE;
        let changes = Body::STALE | Body::HIDES | Body::VEILED;
        Some(Own {
            stands,
            only_walked: stands
                && body.is(Body::WALKED)
                && !body.is(changes)
                && body.far_milliyards == 0,
        })
    })?
}

/// A pass that began at `at` asked every viewer about the body.
pub(crate) fn tested(guid: u64, at: u32) {
    with(|world| {
        let fresh = world.body(guid).is_some_and(|body| !body.is(Body::STALE));
        let changed = if fresh && at == passes::now() {
            passes::TESTED
        } else {
            passes::tick()
        };
        world.set_changed(guid, changed);
        if changed == passes::TESTED {
            world.forget_left(guid);
            #[cfg(feature = "conformance_test_fixture")]
            world.audit_tested(guid);
        }
    });
}

/// The Grants of the body went without a pass, so every pair with it is open again.
pub(crate) fn untested(guid: u64) {
    with(|world| world.set_changed(guid, passes::tick()));
}

/// The place and the radius of a body that stands and does not hide.
pub(crate) fn standing(guid: u64, place: (u32, u64)) -> Option<(f32, f32, f32)> {
    with(|world| {
        let body = world.body(guid)?;
        let plain = body.leg == NONE && !body.is(Body::STALE | Body::HIDES | Body::VEILED);
        let there = world.place_at.get(&place) == Some(&body.place);
        (plain && there).then_some((body.x, body.y, body.radius))
    })?
}

impl World {
    pub(super) fn body(&self, guid: u64) -> Option<&Body> {
        let body = &self.bodies[*self.numbers.get(&guid)? as usize];
        body.is(Body::EXISTS).then_some(body)
    }

    fn set_changed(&mut self, guid: u64, changed: u32) {
        let Some(number) = self.numbers.get(&guid) else {
            return;
        };
        let body = &mut self.bodies[*number as usize];
        body.state &= !Body::WALKED;
        if let Some(block) = self.blocks.get(body.block as usize) {
            let run = *block.run(body.is(Body::OBJECT));
            self.lanes.set_changed(run, body.slot, changed);
        }
    }

    /// When a body in a block changed, or [`passes::TESTED`].
    fn changed(&self, body: &Body) -> u32 {
        let block = &self.blocks[body.block as usize];
        let run = *block.run(body.is(Body::OBJECT));
        self.lanes.changed(run, body.slot)
    }

    /// The pass of the body itself asked every viewer about it, wherever it stood before.
    fn forget_left(&mut self, guid: u64) {
        while self.left.back().is_some_and(|left| left.guid == guid) {
            self.left.pop_back();
        }
    }

    fn around(&self, place: (u32, u64), units: Edges, objects: Edges) -> Around {
        let mut around = Around::default();
        let Some(&place) = self.place_at.get(&place) else {
            return around;
        };
        let mut visit = |at: u32, units: Edges| {
            let Some(block) = self.block_at.get(&(place, at)) else {
                return;
            };
            let block = &self.blocks[*block as usize];
            let units = self.lanes.unsettled(block.units, units);
            let objects = self.lanes.unsettled(block.objects, objects);
            let bodies = units.chain(objects).map(|word| word.number() as usize);
            around.met.extend(bodies.map(|n| self.met(self.bodies[n])));
        };
        let reach = units.far.max(objects.far) + SPREAD_YD;
        let [xs, ys] = [(units.from.0, units.to.0), (units.from.1, units.to.1)]
            .map(|(a, b)| side(a.max(b) + reach)..=side(a.min(b) - reach));
        for x in xs.clone() {
            for y in ys.clone() {
                visit(x * BLOCKS_PER_SIDE + y, units);
            }
        }
        // A large body can be in range and still stand outside the cells that a pass reads.
        visit(WIDE, units.never_near());
        visit(FAR, units.never_near());
        let here = |block: u32| {
            block >= WIDE
                || xs.contains(&(block / BLOCKS_PER_SIDE))
                    && ys.contains(&(block % BLOCKS_PER_SIDE))
        };
        let since = self.left.iter().rev();
        let since = since.take_while(|left| left.at > units.since);
        for left in since.filter(|left| left.place == place && here(left.block)) {
            match self.body(left.guid) {
                Some(body) if body.place == place && body.block != NONE => {
                    if self.changed(body) > units.since {
                        around.met.push(self.met(*body));
                    }
                }
                _ => around.gone.push((left.guid, left.object)),
            }
        }
        around
    }

    fn met(&self, body: Body) -> Met {
        let leg = self.legs.get(body.leg as usize);
        let leg = leg.map(|leg| (leg.middle.0, leg.middle.1, leg.reach));
        Met { body, leg }
    }
}
