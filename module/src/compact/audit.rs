//! Fixture builds compare the copy with the rows whenever a reader asks for it.

use std::collections::BTreeSet;

use super::*;

/// A Shard with fewer bodies is compared as a whole after each call.
const BODIES_PER_CALL: usize = 256;

#[derive(Default)]
pub(super) struct Audit {
    touched: BTreeSet<u64>,
    /// Checked since the call began. Nobody tells the rules that a call failed, so the next call
    /// checks all of these again.
    in_call: BTreeSet<u64>,
    call: u64,
    calls_since_all: usize,
    /// Where each body stood at the last check, or when a later pass of its own asked every viewer, and
    /// the time then.
    stood: FxHashMap<u64, (Stood, u32)>,
    /// Where each body stood when a pass had asked every viewer about it, and its moves since.
    tested: FxHashMap<u64, (Stood, u32)>,
}

/// The place, the block, and the stand under the number 0, or nothing.
type Stood = Option<(u32, u32, [u32; 3], Word)>;

impl Audit {
    pub(super) fn touch(&mut self, guid: u64) {
        self.touched.insert(guid);
    }

    pub(super) fn moved(&mut self, guid: u64) {
        if let Some((_, moves)) = self.tested.get_mut(&guid) {
            *moves += 1;
        }
    }

    pub(super) fn start_over(&mut self) {
        *self = Self::default();
    }

    /// The bodies to check, and whether to check all.
    fn due(&mut self, bodies: usize) -> (BTreeSet<u64>, bool) {
        let touched = std::mem::take(&mut self.touched);
        let mut due = touched.clone();
        let begins = std::mem::replace(&mut self.call, ended_calls()) != ended_calls();
        if begins {
            due.append(&mut self.in_call);
            self.calls_since_all += 1;
        }
        self.in_call.extend(touched);
        let all = begins && self.calls_since_all > bodies / BODIES_PER_CALL;
        if all {
            self.calls_since_all = 0;
        }
        (due, all)
    }
}

/// All that the copy says of a body, without the numbers that it gives out itself.
#[derive(Debug)]
#[allow(dead_code, reason = "a check compares and prints the whole")]
struct Known {
    body: Body,
    place: Option<(u32, u64)>,
    leg: Option<(Leg, (u32, u64))>,
    stand: Option<(u32, Stand)>,
}

impl World {
    fn known(&self, guid: u64) -> Option<Known> {
        let number = *self.numbers.get(&guid)?;
        let body = self.bodies[number as usize];
        assert!(!body.is(Body::STALE), "COMPACT AUDIT: {guid} is stale");
        let place = self.places.get(body.place as usize);
        let stand = self.run(body.place, &body).map(|run| {
            let stand = self.lanes.get(run, body.slot);
            assert_eq!(stand.word.number(), number, "COMPACT AUDIT: slot of {guid}");
            let word = stand.word.unnumbered();
            (body.block, Stand { word, ..stand })
        });
        Some(Known {
            body: Body {
                place: 0,
                block: 0,
                slot: 0,
                leg: 0,
                state: body.state & !Body::WALKED,
                ..body
            },
            place: place.map(|place| (place.map, place.instance)),
            leg: self.legs.get(body.leg as usize).map(|leg| {
                let place = &self.places[leg.place as usize];
                (Leg { place: 0, ..*leg }, (place.map, place.instance))
            }),
            stand,
        })
    }

    fn assert_same(&self, rows: &Self, guid: u64) {
        let [now, wanted] = [self, rows].map(|world| format!("{:?}", world.known(guid)));
        assert_eq!(now, wanted, "COMPACT AUDIT: {guid} against its rows");
    }

    /// Where a body stands, and when that changed.
    fn stood(&self, guid: u64) -> (Stood, u32) {
        let body = self.numbers.get(&guid).map(|n| self.bodies[*n as usize]);
        let stands = body.and_then(|body| Some((body, self.run(body.place, &body)?)));
        let Some((body, run)) = stands else {
            return (None, passes::TESTED);
        };
        let stand = self.lanes.get(run, body.slot);
        let place = [stand.x, stand.y, stand.radius].map(f32::to_bits);
        let stood = (body.place, body.block, place, stand.word.unnumbered());
        (Some(stood), self.lanes.changed(run, body.slot))
    }

    pub(super) fn audit_tested(&mut self, guid: u64) {
        let (stood, _) = self.stood(guid);
        self.audit.tested.insert(guid, (stood, 0));
        self.audit.stood.insert(guid, (stood, passes::now()));
    }

    /// Whether a pass can learn from the lanes that the body changed since the last check.
    fn assert_clock(&mut self, guid: u64) {
        let (now, changed) = self.stood(guid);
        let walked = self.body(guid).is_some_and(|body| body.is(Body::WALKED));
        let tested = self.audit.tested.get(&guid);
        if now.is_some() && changed == passes::TESTED {
            assert_eq!(tested, Some(&(now, 0)), "COMPACT AUDIT: {guid} is untested");
        }
        if walked {
            let sizes = |(_, _, [_, _, radius], word): (u32, u32, [u32; 3], Word)| (radius, word);
            let (then, moves) = tested.expect("COMPACT AUDIT: a walked body was tested");
            let same = now.map(sizes) == then.map(sizes) && now.map(|n| n.0) == then.map(|t| t.0);
            assert!(
                same && *moves == 1,
                "COMPACT AUDIT: {guid} did not only walk"
            );
        }
        let before = self.audit.stood.insert(guid, (now, passes::now()));
        let Some((then, at)) = before.filter(|(then, _)| *then != now) else {
            return;
        };
        let told = changed == passes::TESTED || changed > at;
        assert!(
            told || now.is_none(),
            "COMPACT AUDIT: {guid} hides a change"
        );
        let block = |stood: Stood| stood.map(|(place, block, ..)| (place, block));
        let Some((place, block)) = block(then).filter(|_| block(then) != block(now)) else {
            return;
        };
        let mut left = self.left.iter().rev().take_while(|left| left.at > at);
        assert!(
            now.is_some() && changed == passes::TESTED
                || at < self.left_unnamed
                || left.any(|left| (left.guid, left.place, left.block) == (guid, place, block)),
            "COMPACT AUDIT: {guid} left block {block} of place {place} in silence"
        );
    }

    fn read_one(ctx: &ReducerContext, guid: u64) -> Self {
        let mut world = Self::default();
        if let Some(leg) = CreatureSpline::find(ctx, guid) {
            world.leg_written(None, Some(&leg));
        }
        if crate::spell::auras_on(ctx, guid).any(|aura| aura.veils()) {
            let number = world.number(guid).expect("the first number is free");
            world.bodies[number as usize].state |= Body::VEILED;
        }
        if let Some(unit) = ctx.db.game_world_entity().guid().find_shared(guid) {
            world.add_unit(ctx, &unit);
        } else if let Some((body, place)) = Body::new(guid).thing(ctx) {
            world.add_thing(guid, place, |_| body);
        } else if let Some(number) = world.numbers.get(&guid) {
            world.let_go(*number);
        }
        world
    }

    fn assert_whole(&self) {
        let mut bodies = vec![0; self.places.len()];
        for number in self.numbers.values() {
            let place = self.bodies[*number as usize].place;
            let leg = self.legs.get(self.bodies[*number as usize].leg as usize);
            for place in [Some(place), leg.map(|leg| leg.place)]
                .into_iter()
                .flatten()
            {
                if let Some(bodies) = bodies.get_mut(place as usize) {
                    *bodies += 1;
                }
            }
        }
        for (key, place) in &self.place_at {
            let place = (*place) as usize;
            assert_eq!((self.places[place].map, self.places[place].instance), *key);
            assert_eq!(self.places[place].bodies, bodies[place]);
            assert_ne!(bodies[place], 0, "COMPACT AUDIT: an empty map {key:?}");
        }
        let blocks = self.place_at.values().flat_map(|place| {
            let place = &self.places[*place as usize];
            let tiles = place.tiles.iter().flatten().flat_map(|tile| tile.iter());
            tiles.chain([&place.wide, &place.far])
        });
        let blocks: u32 = blocks
            .map(|block| block.units.bodies + block.objects.bodies)
            .sum();
        let stand = |number: &&u32| self.bodies[**number as usize].block != NONE;
        let bodies = self.numbers.values().filter(stand).count();
        assert_eq!(blocks as usize, bodies, "COMPACT AUDIT: bodies in lanes");
    }
}

pub(super) fn check(ctx: &ReducerContext) {
    let due = with(|world| world.audit.due(world.numbers.len()));
    let (due, all) = due.unwrap_or_default();
    for guid in due {
        let rows = World::read_one(ctx, guid);
        with(|world| {
            world.assert_same(&rows, guid);
            world.assert_clock(guid);
        });
    }
    if all {
        let rows = World::read(ctx);
        rows.assert_whole();
        with(|world| {
            world.assert_whole();
            assert_eq!(
                world.numbers.len(),
                rows.numbers.len(),
                "COMPACT AUDIT: bodies"
            );
            for guid in rows.numbers.keys() {
                world.assert_same(&rows, *guid);
                world.assert_clock(*guid);
            }
        });
    }
}
