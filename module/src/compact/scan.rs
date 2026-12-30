//! What a pass of sight asks of the copy.

use super::lanes::Edges;
use super::*;

/// What the pass of a walking viewer has to know of the viewer's own body.
#[derive(Clone, Copy, Default)]
pub(crate) struct Own {
    pub(crate) stands: bool,
    /// Only its place changed since every viewer was asked about it, and range alone decides.
    pub(crate) only_walked: bool,
}

/// Names the bodies that a step of an eye does not settle, each with its leg. Returns the layer and
/// the GUID of what stood here at the last pass and stands nowhere on this map now.
pub(crate) fn around(
    place: (u32, u64),
    units: Edges,
    objects: Edges,
    meet: impl FnMut(&Body, Option<&Leg>),
) -> Vec<(u8, u64)> {
    with(|world| world.around(place, units, objects, meet)).unwrap_or_default()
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
                && body.own_sight_yd == 0.,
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
        let body = *body;
        if let Some(run) = self.run(body.place, &body) {
            self.lanes.set_changed(run, body.slot, changed);
        }
    }

    /// The pass of the body itself asked every viewer about it, wherever it stood before.
    fn forget_left(&mut self, guid: u64) {
        while self.left.back().is_some_and(|left| left.guid == guid) {
            self.left.pop_back();
        }
    }

    fn around(
        &self,
        place: (u32, u64),
        units: Edges,
        objects: Edges,
        mut meet: impl FnMut(&Body, Option<&Leg>),
    ) -> Vec<(u8, u64)> {
        let mut gone = Vec::new();
        let Some(&number) = self.place_at.get(&place) else {
            return gone;
        };
        let place = &self.places[number as usize];
        let mut visit = |at: u32, units: Edges| {
            let Some(block) = place.block(at) else {
                return;
            };
            let units = self.lanes.unsettled(block.units, units);
            let objects = self.lanes.unsettled(block.objects, objects);
            for word in units.chain(objects) {
                let body = &self.bodies[word.number() as usize];
                meet(body, self.legs.get(body.leg as usize));
            }
        };
        let reach = units.far.max(objects.far) + SPREAD_YD;
        let [xs, ys] = [(units.from.0, units.to.0), (units.from.1, units.to.1)]
            .map(|(a, b)| side(a.max(b) + reach)..=side(a.min(b) - reach));
        for x in xs.clone() {
            for y in ys.clone() {
                visit(block_of(x, y), units);
            }
        }
        // A large body can be in range and still stand outside the cells that a pass reads.
        visit(WIDE, units.never_near());
        visit(FAR, units.never_near());
        let here = |block: u32| {
            let (x, y) = sides_of(block);
            block == WIDE || block == FAR || xs.contains(&x) && ys.contains(&y)
        };
        let since = self.left.iter().rev();
        let since = since.take_while(|left| left.at > units.since);
        for left in since.filter(|left| left.place == number && here(left.block)) {
            let body = self.body(left.guid);
            match body.and_then(|body| Some((body, self.run(number, body)?))) {
                Some((body, run)) if body.place == number => {
                    if self.lanes.changed(run, body.slot) > units.since {
                        meet(body, self.legs.get(body.leg as usize));
                    }
                }
                _ => gone.push((left.layer, left.guid)),
            }
        }
        gone
    }
}
