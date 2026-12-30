//! A random world against a plain model of what the viewer has in sight.

use lyracore_shared::constants::creature_traits::FRIENDLY_ONLY;
use lyracore_shared::spatial::grid_cell;
use spacetimedb::rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};

use super::*;
use crate::aoi::{creature_range, OBJECT_RADIUS};
use crate::world::position_on_leg;

const OBJECT: u64 = 0xF110_0000_0000_0000;
const BEINGS: u64 = 60;
const VIEWER_RADIUS: f32 = 0.389;
const SURE_YD: f32 = 0.1;

enum Kind {
    Unit {
        row: Box<WorldEntity>,
        leg: Option<CreatureSpline>,
    },
    Thing {
        at: (f32, f32),
        own_sight_yd: f32,
        instance: u64,
    },
}

struct Being {
    guid: u64,
    radius: f32,
    kind: Option<Kind>,
    in_sight: bool,
}

impl Being {
    fn new(n: u64) -> Self {
        let (guid, radius) = if n % 3 == 2 {
            (OBJECT + n, OBJECT_RADIUS)
        } else {
            (GUID + n, 0.3 + (n % 7) as f32 * 1.1)
        };
        Self {
            guid,
            radius,
            kind: None,
            in_sight: false,
        }
    }

    fn is_thing(&self) -> bool {
        self.guid < GUID
    }

    /// Something other than range decides, too.
    fn hides(&self) -> bool {
        !self.is_thing() && self.guid.is_multiple_of(5)
    }

    fn in_range(&self, eye: (f32, f32), now_micros: u64) -> bool {
        let ((x, y), instance, range) = match &self.kind {
            None => return false,
            Some(Kind::Unit { row, leg }) => {
                let at = position_on_leg(row, leg.as_ref(), now_micros);
                let range = creature_range(0, row.visibility_milliyards, self.in_sight);
                ((at.x, at.y), row.instance_id, range)
            }
            Some(Kind::Thing {
                at,
                own_sight_yd,
                instance,
            }) => (
                *at,
                *instance,
                object_range(0, *own_sight_yd, self.in_sight),
            ),
        };
        let limit = range + self.radius + VIEWER_RADIUS;
        instance == 0 && (x - eye.0).powi(2) + (y - eye.1).powi(2) < limit * limit
    }
}

struct Game {
    dice: StdRng,
    beings: Vec<Being>,
    eye: (f32, f32),
    now_micros: u64,
    /// When the last pass of the viewer ended.
    clock: u32,
}

impl Game {
    fn new(seed: u64) -> Self {
        WORLD.set(Some(World::default()));
        Self {
            dice: StdRng::seed_from_u64(seed),
            beings: (0..BEINGS).map(Being::new).collect(),
            eye: (0., 0.),
            now_micros: 1_000_000,
            clock: passes::now(),
        }
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        *of.choose(&mut self.dice).unwrap()
    }

    fn away_from_the_eye(&mut self, yards: f32) -> (f32, f32) {
        let (sin, cos) = self.dice.gen_range(0. ..std::f32::consts::TAU).sin_cos();
        (self.eye.0 + yards * cos, self.eye.1 + yards * sin)
    }

    /// Near an edge of sight more often than not.
    fn spot(&mut self) -> (f32, f32) {
        let ranges = [0. ..95., 98. ..114., 98. ..114., 100. ..420.];
        let range = ranges.choose(&mut self.dice).unwrap().clone();
        let yards = self.dice.gen_range(range);
        self.away_from_the_eye(yards)
    }

    fn instance(&mut self) -> u64 {
        self.pick(&[0, 0, 0, 0, 0, 0, 0, 7])
    }

    fn change_one(&mut self) {
        let n = self.dice.gen_range(0..self.beings.len());
        if self.beings[n].is_thing() {
            self.change_thing(n);
        } else {
            self.change_unit(n);
        }
    }

    fn change_thing(&mut self, n: usize) {
        let guid = self.beings[n].guid;
        if self.beings[n].kind.is_some() && self.dice.gen_ratio(1, 3) {
            with(|world| world.put(world.numbers[&guid], None));
            self.beings[n].kind = None;
            return;
        }
        let (at, instance) = (self.spot(), self.instance());
        let state = [0, 0, Body::CORPSE, Body::DYNAMIC_OBJECT][n / 3 % 4];
        let own_sight_yd = match state {
            0 => self.pick(&[0., 0., 0., 0., 40., 105., 108., 180., 300.]),
            _ => 0.,
        };
        with(|world| {
            world.add_thing(guid, (0, instance), |body| Body {
                x: at.0,
                y: at.1,
                radius: OBJECT_RADIUS,
                own_sight_yd,
                state: Body::EXISTS | Body::OBJECT | state,
                ..body
            })
        });
        self.beings[n].kind = Some(Kind::Thing {
            at,
            own_sight_yd,
            instance,
        });
    }

    fn change_unit(&mut self, n: usize) {
        let began = passes::now();
        let (row, leg) = match self.beings[n].kind.take() {
            Some(Kind::Unit { row, leg }) => (Some(*row), leg),
            _ => (None, None),
        };
        let (after, next_leg) = match (&row, self.dice.gen_range(0..6)) {
            (Some(_), 0) => (None, None),
            (Some(row), 1 | 2) => {
                let at = position_on_leg(row, leg.as_ref(), self.now_micros);
                let next_leg = self.leg_from(row, (at.x, at.y));
                let stored = WorldEntity {
                    x: at.x,
                    y: at.y,
                    ..row.clone()
                };
                (Some(stored), next_leg)
            }
            _ => (Some(self.standing(n)), None),
        };
        let being = &mut self.beings[n];
        with(|world| {
            if leg.is_some() || next_leg.is_some() {
                world.leg_written(leg.as_ref(), next_leg.as_ref());
            }
            world.unit_written(row.as_ref(), after.as_ref());
            settled(world);
            if let Some(body) = world.body(being.guid).copied() {
                let radius = being.radius;
                world.put(world.numbers[&being.guid], Some(Body { radius, ..body }));
            }
        });
        being.kind = after.map(|row| Kind::Unit {
            row: Box::new(row),
            leg: next_leg,
        });
        // Half of the changes end with a pass of the unit, which can miss a change inside it.
        if self.dice.gen() {
            being.in_sight = being.in_range(self.eye, self.now_micros);
            let missed = self.dice.gen_ratio(1, 4);
            scan::tested(being.guid, if missed { began } else { passes::now() });
        }
    }

    fn leg_from(&mut self, row: &WorldEntity, (x, y): (f32, f32)) -> Option<CreatureSpline> {
        let far: f32 = self.pick(&[8., 30., 90., 260.]);
        let mut along = || self.dice.gen_range(-far..far);
        let to = (x + along(), y + along());
        self.dice.gen_ratio(3, 4).then(|| CreatureSpline {
            start_micros: self.now_micros,
            dur_ms: self.dice.gen_range(1..9_000),
            sx: x,
            sy: y,
            dx: to.0,
            dy: to.1,
            instance_id: row.instance_id,
            ..CreatureSpline::blank(row.guid)
        })
    }

    fn standing(&mut self, n: usize) -> WorldEntity {
        let ((x, y), instance) = (self.spot(), self.instance());
        let being = &self.beings[n];
        let own_sight = n.is_multiple_of(11);
        WorldEntity {
            y,
            visibility_milliyards: if own_sight {
                150_000 + n as u32 * 5_000
            } else {
                0
            },
            traits: if being.hides() { FRIENDLY_ONLY } else { 0 },
            ..unit(being.guid, instance, x)
        }
    }

    fn let_time_pass(&mut self) {
        self.now_micros += self.dice.gen_range(0..1_500_000);
        for being in &mut self.beings {
            let Some(Kind::Unit {
                row,
                leg: Some(leg),
            }) = &mut being.kind
            else {
                continue;
            };
            let at = position_on_leg(row, Some(leg), self.now_micros);
            // As `leg_write_due` has it, a walker stores its place in each new cell.
            if grid_cell(at.x, at.y) != grid_cell(row.x, row.y) {
                let stored = WorldEntity {
                    x: at.x,
                    y: at.y,
                    ..WorldEntity::clone(row)
                };
                with(|world| world.unit_written(Some(row), Some(&stored)));
                **row = stored;
            }
        }
    }

    /// Returns how many bodies the scan named, and how many came into sight or left it.
    fn step(&mut self) -> (usize, usize) {
        let yards = self.pick(&[0., 0.4, 3.5, 7., 19.9]);
        let to = self.away_from_the_eye(yards);
        // As `Step::edges` has them on a continent.
        let edges = |near: f32, far: f32| lanes::Edges {
            from: self.eye,
            to,
            near: near + VIEWER_RADIUS - SURE_YD,
            far: far + VIEWER_RADIUS + SURE_YD,
            since: self.clock,
        };
        let knows = scan::knows_since(self.clock);
        let mut named = BTreeSet::new();
        let gone = scan::around((0, 0), edges(100., 101.), edges(100., 110.), |body, _| {
            named.insert(body.guid);
        });
        named.extend(gone.into_iter().map(|(_, guid)| guid));
        let mut changed = 0;
        for being in &mut self.beings {
            let hidden = being.hides() && self.dice.gen();
            let sees = !hidden && being.in_range(to, self.now_micros);
            if sees != being.in_sight {
                changed += 1;
                assert!(
                    !knows || named.contains(&being.guid),
                    "{:x} is in sight: {sees}, and the scan did not name it",
                    being.guid
                );
            }
            being.in_sight = sees;
        }
        self.eye = to;
        self.clock = passes::now();
        (named.len(), changed)
    }
}

#[test]
fn a_scan_names_each_body_that_comes_into_sight_or_leaves_it() {
    let (mut empty, mut changed) = (0, 0);
    for seed in 0..40 {
        let mut game = Game::new(seed);
        for _ in 0..2_000 {
            for _ in 0..game.pick(&[0, 0, 0, 1, 1, 4]) {
                game.change_one();
            }
            game.let_time_pass();
            let (named, now) = game.step();
            empty += usize::from(named == 0);
            changed += now;
        }
    }
    assert!(empty > 0 && changed > 0, "{empty} empty, {changed} changed");
}
