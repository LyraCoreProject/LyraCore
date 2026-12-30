//! Fixture builds compare the copy with the rows whenever a reader asks for it.

use super::*;

const CALLS_PER_FULL_CHECK: u32 = 200;

#[derive(Default)]
pub(super) struct Audit {
    touched: Vec<u64>,
    checks: u32,
}

impl Audit {
    pub(super) fn touch(&mut self, guid: u64) {
        self.touched.push(guid);
    }

    pub(super) fn start_over(&mut self) {
        *self = Self::default();
    }
}

/// All that the copy says of a body, without the numbers that it gives out itself.
#[derive(Debug)]
#[allow(dead_code, reason = "a check compares and prints the whole")]
struct Known {
    body: Body,
    place: Option<(u32, u64)>,
    leg: Option<Leg>,
    stand: Option<(u32, Stand)>,
}

impl World {
    fn known(&self, guid: u64) -> Option<Known> {
        let number = *self.numbers.get(&guid)?;
        let body = self.bodies[number as usize];
        assert!(!body.is(Body::STALE), "COMPACT AUDIT: {guid} is stale");
        let place = self.places.get(body.place as usize);
        let block = self.blocks.get(body.block as usize);
        let stand = block.map(|block| {
            assert_eq!(block.place, body.place, "COMPACT AUDIT: map of {guid}");
            let stand = self.lanes.get(*block.run(body.is(Body::OBJECT)), body.slot);
            assert_eq!(stand.word.number(), number, "COMPACT AUDIT: slot of {guid}");
            let word = Word::new(0, stand.word.reach_yd(), body.kinds());
            (block.at, Stand { word, ..stand })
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
            leg: self.legs.get(body.leg as usize).copied(),
            stand,
        })
    }

    fn assert_same(&self, rows: &Self, guid: u64) {
        let [now, wanted] = [self, rows].map(|world| format!("{:?}", world.known(guid)));
        assert_eq!(now, wanted, "COMPACT AUDIT: {guid} against its rows");
    }

    fn read_one(ctx: &ReducerContext, guid: u64) -> Self {
        let mut world = Self::default();
        if let Some(leg) = CreatureSpline::find(ctx, guid) {
            world.leg_written(None, Some(&leg));
        }
        if crate::spell::auras_on(ctx, guid).any(|aura| aura.veils()) {
            let number = world.number(guid);
            world.bodies[number as usize].state |= Body::VEILED;
        }
        if let Some(unit) = ctx.db.game_world_entity().guid().find_shared(guid) {
            world.add_unit(ctx, &unit);
        } else if let Some(object) = ctx.db.game_gameobject().guid().find(guid) {
            world.add_object(ctx, &object);
        } else if let Some(number) = world.numbers.get(&guid) {
            world.let_go(*number);
        }
        world
    }

    fn assert_whole(&self) {
        let mut bodies = vec![0; self.places.len()];
        for number in self.numbers.values() {
            let place = self.bodies[*number as usize].place;
            if let Some(bodies) = bodies.get_mut(place as usize) {
                *bodies += 1;
            }
        }
        for (key, place) in &self.place_at {
            let place = (*place) as usize;
            assert_eq!((self.places[place].map, self.places[place].instance), *key);
            assert_eq!(self.places[place].bodies, bodies[place]);
            assert_ne!(bodies[place], 0, "COMPACT AUDIT: an empty map {key:?}");
        }
        let standing = |block: &u32| {
            let block = &self.blocks[*block as usize];
            block.units.bodies + block.objects.bodies
        };
        let blocks: u32 = self.block_at.values().map(standing).sum();
        let stand = |number: &&u32| self.bodies[**number as usize].block != NONE;
        let bodies = self.numbers.values().filter(stand).count();
        assert_eq!(blocks as usize, bodies, "COMPACT AUDIT: bodies in lanes");
    }
}

pub(super) fn check(ctx: &ReducerContext) {
    let (all, touched) = with(|world| {
        let audit = &mut world.audit;
        audit.checks += 1;
        let all = audit.checks.is_multiple_of(CALLS_PER_FULL_CHECK);
        (all, std::mem::take(&mut audit.touched))
    })
    .unwrap_or_default();
    for guid in touched {
        let rows = World::read_one(ctx, guid);
        with(|world| world.assert_same(&rows, guid));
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
            rows.numbers
                .keys()
                .for_each(|guid| world.assert_same(&rows, *guid));
        });
    }
}
