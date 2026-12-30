//! The world as a move and a creature round read it: docs/architecture.md#the-compact-world.
//!
//! The rows stay the record. Only the functions that the tables call on a write change this copy.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use crate::aoi::{creature_range, passes};
use crate::creatures::tick::{game_creature_spline, CreatureSpline};
use crate::gameobject::{game_gameobject, GameObject};
use crate::spell::tables::game_aura;
use crate::{game_world_entity, WorldEntity};

#[cfg(feature = "conformance_test_fixture")]
mod audit;
pub(crate) mod body;
pub(crate) mod lanes;
pub(crate) mod leg;
pub(crate) mod scan;
pub(crate) mod special;
#[cfg(test)]
mod tests;

use body::{Body, NONE};
use lanes::{Lanes, Run, Stand, Word};
use leg::Leg;

const MAP_EDGE_YD: f32 = 32. * 533.333_3;
const BLOCK_YD: f32 = 100.;
const BLOCKS_PER_SIDE: u32 = 342;
/// A body that reaches farther from its place in the lane stands in the wide block of its map.
const SPREAD_YD: f32 = 24.;
const WIDE: u32 = u32::MAX - 1;
/// The block of the units with a sight range of their own.
const FAR: u32 = u32::MAX;
/// A viewer that has not moved for longer asks about all around it.
const MOST_LEFT: usize = 1024;

struct Place {
    map: u32,
    instance: u64,
    bodies: u32,
}

#[derive(Clone, Copy)]
struct Block {
    place: u32,
    at: u32,
    units: Run,
    objects: Run,
}

/// A body went out of a block, perhaps without a pass that asked its viewers.
#[derive(Clone, Copy)]
struct Left {
    /// As [`passes::tick`] counts.
    at: u32,
    place: u32,
    block: u32,
    guid: u64,
    object: bool,
}

/// Bounding radii by kind of unit, display and scale.
type Radii = FxHashMap<(bool, u32, u32), f32>;

#[derive(Default)]
struct World {
    bodies: Vec<Body>,
    free_bodies: Vec<u32>,
    numbers: FxHashMap<u64, u32>,
    legs: Vec<Leg>,
    free_legs: Vec<u32>,
    lanes: Lanes,
    blocks: Vec<Block>,
    free_blocks: Vec<u32>,
    block_at: FxHashMap<(u32, u32), u32>,
    places: Vec<Place>,
    free_places: Vec<u32>,
    place_at: FxHashMap<(u32, u64), u32>,
    radii: Radii,
    /// Bodies with [`Body::STALE`].
    stale: Vec<u32>,
    /// The latest, the oldest first.
    left: VecDeque<Left>,
    /// When a body left a block that `left` no longer names.
    left_unnamed: u32,
    /// A body found no number, so the copy lacks it.
    full: bool,
    #[cfg(feature = "conformance_test_fixture")]
    audit: audit::Audit,
}

/// What a row was about that this call wrote in a table that cannot tell what an undo restores.
#[derive(Clone, Copy)]
enum Subject {
    Object(u64),
    AuraOn(u64),
    AuraBy(u64),
    ItemsOf(u64),
}

#[derive(Default)]
struct Named {
    subjects: Vec<Subject>,
    /// As [`ended_calls`] counts.
    call: u64,
}

thread_local! {
    static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    static NAMED: RefCell<Named> = RefCell::default();
    static WATCHES: Cell<bool> = const { Cell::new(false) };
    /// The Shard has more bodies than numbers. Every reader reads the rows.
    static TOO_MANY: Cell<bool> = const { Cell::new(false) };
}

fn ended_calls() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    return spacetimedb::native::ended_calls();
    #[cfg(target_arch = "wasm32")]
    0
}

/// Whether the tables tell of each write, so that every reader can use the copy.
pub(crate) fn follows() -> bool {
    WATCHES.get() && !TOO_MANY.get()
}

/// Makes the copy agree with every row. `false` where the tables cannot tell of a write.
pub(crate) fn ready(ctx: &ReducerContext) -> bool {
    if passes::start_over_at_the_end() {
        start_over();
    }
    if TOO_MANY.get() {
        return false;
    }
    if WORLD.with_borrow(Option::is_none) {
        if !watch(ctx) {
            return false;
        }
        let world = World::read(ctx);
        WORLD.set(Some(world));
    }
    follow_calls();
    read_stale(|number| read_again(ctx, number));
    if with(|world| world.full) == Some(true) {
        crate::aoi::held::forget(ctx);
        TOO_MANY.set(true);
        return false;
    }
    #[cfg(feature = "conformance_test_fixture")]
    audit::check(ctx);
    true
}

/// For [`crate::outside_writes::lyracore_forget`] and imports: the next reader reads the rows.
pub(crate) fn start_over() {
    WORLD.take();
    TOO_MANY.set(false);
    special::start_over();
}

/// A body stays in the list until it is read, because a patched rule can panic in `read`.
fn read_stale(read: impl Fn(u32)) {
    while let Some(number) = with(|world| world.stale.last().copied()).flatten() {
        read(number);
        with(|world| world.stale.pop());
    }
}

fn with<T>(change: impl FnOnce(&mut World) -> T) -> Option<T> {
    WORLD.with_borrow_mut(|world| world.as_mut().map(change))
}

fn watch(ctx: &ReducerContext) -> bool {
    WATCHES.get() || {
        let units = ctx.db.game_world_entity().on_write(unit_written);
        let legs = ctx.db.game_creature_spline().on_write(leg_written);
        WATCHES.set(units && legs && special::watch(ctx));
        WATCHES.get()
    }
}

fn unit_written(before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
    with(|world| world.unit_written(before, after));
}

fn leg_written(before: Option<&CreatureSpline>, after: Option<&CreatureSpline>) {
    with(|world| world.leg_written(before, after));
}

/// Every write to a GameObject names it here, after the write.
pub(crate) fn object_written(guid: u64) {
    name(Subject::Object(guid));
}

/// Every write to an Aura names it here, after the write.
pub(crate) fn aura_written(aura: &crate::Aura) {
    name(Subject::AuraOn(aura.target_guid));
    if aura.caster_guid != aura.target_guid {
        name(Subject::AuraBy(aura.caster_guid));
    }
}

/// Every write to an Item names its owner here, after the write.
pub(crate) fn items_written(owner: u64) {
    name(Subject::ItemsOf(owner));
}

fn name(subject: Subject) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    follow_calls();
    subject.mark();
    NAMED.with_borrow_mut(|named| named.subjects.push(subject));
}

impl Subject {
    fn mark(self) {
        match self {
            Self::Object(guid) => {
                with(|world| world.mark(guid, Body::OBJECT));
            }
            Self::AuraOn(guid) => {
                with(|world| world.mark(guid, 0));
                special::aura_written(guid);
            }
            Self::AuraBy(guid) => special::aura_written(guid),
            Self::ItemsOf(guid) => special::items_written(guid),
        }
    }
}

/// What earlier calls named can be undone, so it is read again.
fn follow_calls() {
    let ended = ended_calls();
    let subjects = NAMED.with_borrow_mut(|named| {
        let old = std::mem::replace(&mut named.call, ended) != ended;
        old.then(|| std::mem::take(&mut named.subjects))
    });
    subjects
        .into_iter()
        .flatten()
        .for_each(|subject| subject.mark());
}

fn read_again(ctx: &ReducerContext, number: u32) {
    let Some(body) = with(|world| world.bodies[number as usize]) else {
        return;
    };
    if body.is(Body::OBJECT) {
        let object = ctx.db.game_gameobject().guid().find(body.guid);
        let object = object.map(|object| (body.with_object(ctx, &object), object));
        with(|world| {
            let now = object.map(|(body, object)| Body {
                place: world.place(object.map_id, object.instance_id),
                ..body
            });
            world.put(number, now);
        });
        return;
    }
    let unit = ctx.db.game_world_entity().guid().find_shared(body.guid);
    let now = unit.map(|unit| {
        let veiled = crate::spell::auras_on(ctx, body.guid).any(|aura| aura.veils());
        let radius = crate::combat::reach::bounding_radius(ctx, &unit);
        let model = model(&unit);
        with(|world| world.radii.insert(model, radius));
        Body {
            radius,
            state: body.state & !(Body::STALE | Body::VEILED)
                | if veiled { Body::VEILED } else { 0 },
            ..body
        }
    });
    with(|world| world.put(number, now));
}

fn model(unit: &WorldEntity) -> (bool, u32, u32) {
    (unit.is_player(), unit.display_id, unit.scale_x.to_bits())
}

fn block_at(x: f32, y: f32) -> u32 {
    side(x) * BLOCKS_PER_SIDE + side(y)
}

fn side(v: f32) -> u32 {
    // A cast keeps a place beyond the map in the outermost block.
    (((MAP_EDGE_YD - v) / BLOCK_YD) as u32).min(BLOCKS_PER_SIDE - 1)
}

impl World {
    fn read(ctx: &ReducerContext) -> Self {
        let mut world = Self::default();
        for leg in ctx.db.game_creature_spline().iter().shared() {
            world.leg_written(None, Some(&leg));
        }
        for aura in ctx.db.game_aura().iter().shared() {
            if !aura.veils() {
                continue;
            }
            if let Some(number) = world.number(aura.target_guid) {
                world.bodies[number as usize].state |= Body::VEILED;
            }
        }
        for unit in ctx.db.game_world_entity().iter().shared() {
            world.add_unit(ctx, &unit);
        }
        for object in ctx.db.game_gameobject().iter().shared() {
            world.add_object(ctx, &object);
        }
        // Auras and legs whose unit is gone.
        for number in 0..world.bodies.len() as u32 {
            world.let_go(number);
        }
        #[cfg(feature = "conformance_test_fixture")]
        world.audit.start_over();
        world
    }

    fn add_unit(&mut self, ctx: &ReducerContext, unit: &WorldEntity) {
        let radius = self.radii.entry(model(unit));
        let radius = *radius.or_insert_with(|| crate::combat::reach::bounding_radius(ctx, unit));
        let Some(number) = self.number(unit.guid) else {
            return;
        };
        let place = self.place(unit.map_id, unit.instance_id);
        let body = self.bodies[number as usize].with_unit(unit, place);
        self.put(number, Some(Body { radius, ..body }));
    }

    fn add_object(&mut self, ctx: &ReducerContext, object: &GameObject) {
        let Some(number) = self.number(object.guid) else {
            return;
        };
        let place = self.place(object.map_id, object.instance_id);
        let body = self.bodies[number as usize].with_object(ctx, object);
        self.put(number, Some(Body { place, ..body }));
    }

    /// `None` when every number is in use. The next reader then gives up the copy.
    fn number(&mut self, guid: u64) -> Option<u32> {
        if let Some(number) = self.numbers.get(&guid) {
            return Some(*number);
        }
        let body = Body::new(guid);
        let number = match self.free_bodies.pop() {
            Some(free) => {
                self.bodies[free as usize] = body;
                free
            }
            None if self.bodies.len() == lanes::MOST_BODIES => {
                self.full = true;
                return None;
            }
            None => {
                self.bodies.push(body);
                self.bodies.len() as u32 - 1
            }
        };
        self.numbers.insert(guid, number);
        Some(number)
    }

    /// Frees the number of a body of which nothing is left.
    fn let_go(&mut self, number: u32) {
        let body = self.bodies[number as usize];
        if !body.is(Body::EXISTS | Body::STALE)
            && body.leg == NONE
            && self.numbers.get(&body.guid) == Some(&number)
        {
            self.numbers.remove(&body.guid);
            self.free_bodies.push(number);
        }
    }

    fn place(&mut self, map: u32, instance: u64) -> u32 {
        *self.place_at.entry((map, instance)).or_insert_with(|| {
            let place = Place {
                map,
                instance,
                bodies: 0,
            };
            match self.free_places.pop() {
                Some(free) => {
                    self.places[free as usize] = place;
                    free
                }
                None => {
                    self.places.push(place);
                    self.places.len() as u32 - 1
                }
            }
        })
    }

    fn mark(&mut self, guid: u64, kind: u32) {
        let Some(number) = self.number(guid) else {
            return;
        };
        let body = &mut self.bodies[number as usize];
        body.state |= kind;
        if !body.is(Body::STALE) {
            body.state |= Body::STALE;
            self.stale.push(number);
        }
    }

    fn unit_written(&mut self, before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
        let Some(row) = after.or(before) else {
            return;
        };
        if after.is_none() {
            special::forget(row.guid);
        }
        let Some(number) = self.number(row.guid) else {
            return;
        };
        let Some(after) = after else {
            return self.put(number, None);
        };
        let place = self.place(after.map_id, after.instance_id);
        let mut body = self.bodies[number as usize].with_unit(after, place);
        match before {
            Some(before) if model(before) == model(after) => {}
            Some(_) if self.radii.contains_key(&model(after)) => {
                body.radius = self.radii[&model(after)];
            }
            // Its Auras can be older than its row.
            _ => self.mark(row.guid, 0),
        }
        body.state |= self.bodies[number as usize].state & Body::STALE;
        self.put(number, Some(body));
    }

    fn leg_written(&mut self, before: Option<&CreatureSpline>, after: Option<&CreatureSpline>) {
        let Some(row) = after.or(before) else {
            return;
        };
        let Some(number) = self.number(row.guid) else {
            return;
        };
        let mut body = self.bodies[number as usize];
        match (after.and_then(Leg::of), body.leg) {
            (None, NONE) => return self.let_go(number),
            (None, leg) => {
                self.free_legs.push(leg);
                body.leg = NONE;
            }
            (Some(leg), NONE) => {
                body.leg = self.free_legs.pop().unwrap_or(self.legs.len() as u32);
                match self.legs.get_mut(body.leg as usize) {
                    Some(free) => *free = leg,
                    None => self.legs.push(leg),
                }
            }
            (Some(leg), at) => self.legs[at as usize] = leg,
        }
        if body.is(Body::EXISTS) {
            self.put(number, Some(body));
        } else {
            self.bodies[number as usize].leg = body.leg;
            self.let_go(number);
        }
    }

    /// Stores a body and moves it to where it stands now. `None` when its row is gone.
    fn put(&mut self, number: u32, now: Option<Body>) {
        #[cfg(feature = "conformance_test_fixture")]
        self.audit.touch(self.bodies[number as usize].guid);
        let old = self.bodies[number as usize];
        let body = now.unwrap_or(Body {
            state: old.state & Body::OBJECT,
            block: old.block,
            slot: old.slot,
            leg: old.leg,
            ..Body::new(old.guid)
        });
        if body == old && old.is(Body::EXISTS) && old.leg == NONE {
            return;
        }
        if body.place != old.place {
            if let Some(place) = self.places.get_mut(body.place as usize) {
                place.bodies += 1;
            }
        }
        self.bodies[number as usize] = body;
        let stand = self.stand_of(number, &body);
        self.stand(number, stand);
        if body.place != old.place {
            self.leave_place(old.place);
        }
        self.let_go(number);
    }

    fn leave_place(&mut self, place: u32) {
        let Some(left) = self.places.get_mut(place as usize) else {
            return;
        };
        left.bodies -= 1;
        if left.bodies == 0 {
            let key = (left.map, left.instance);
            self.place_at.remove(&key);
            self.free_places.push(place);
        }
    }

    /// The block of a body and its place in a lane there.
    fn stand_of(&self, number: u32, body: &Body) -> Option<(u32, Stand)> {
        if !body.is(Body::EXISTS) || body.is(Body::ABSENT) {
            return None;
        }
        let stand = |x, y, radius, reach| Stand {
            x,
            y,
            radius,
            word: Word::new(number, reach, body.kinds()),
        };
        if body.far_milliyards != 0 {
            let map = self.places[body.place as usize].map;
            let range = creature_range(map, body.far_milliyards, true);
            return Some((FAR, stand(body.x, body.y, range, 0.)));
        }
        let Some(leg) = self.legs.get(body.leg as usize) else {
            let at = if body.radius > SPREAD_YD {
                WIDE
            } else {
                block_at(body.x, body.y)
            };
            return Some((at, stand(body.x, body.y, body.radius, 0.)));
        };
        // The unit is on its leg, or where its row says when the leg does not move it.
        let (x, y) = leg.middle;
        let reach = leg.reach.max((body.x - x).hypot(body.y - y));
        Some(if body.radius + reach <= SPREAD_YD {
            (block_at(x, y), stand(x, y, body.radius, reach))
        } else if reach <= lanes::LONGEST_REACH_YD {
            (WIDE, stand(x, y, body.radius, reach))
        } else {
            // A scan can call this neither near nor far, so it always asks about the unit.
            (WIDE, stand(f32::NAN, f32::NAN, body.radius, 0.))
        })
    }

    fn stand(&mut self, number: u32, stand: Option<(u32, Stand)>) {
        let body = self.bodies[number as usize];
        let objects = body.is(Body::OBJECT);
        let mut walked = 0;
        if let (Some(block), Some((at, now))) = (self.blocks.get(body.block as usize), stand) {
            let run = *block.run(objects);
            let before = self.lanes.get(run, body.slot);
            let stays = (block.place, block.at) == (body.place, at);
            if stays && before == now {
                return;
            }
            let there = Stand {
                x: now.x,
                y: now.y,
                ..before
            };
            let tested = self.lanes.changed(run, body.slot) == passes::TESTED;
            if tested && block.place == body.place && there == now {
                walked = Body::WALKED;
            }
            #[cfg(feature = "conformance_test_fixture")]
            self.audit.moved(body.guid);
            if stays {
                self.bodies[number as usize].state = body.state & !Body::WALKED | walked;
                self.lanes.set(run, body.slot, now);
                self.lanes.set_changed(run, body.slot, passes::tick());
                return;
            }
        }
        self.bodies[number as usize].state = body.state & !Body::WALKED | walked;
        if body.block != NONE {
            let block = self.blocks[body.block as usize];
            self.leave(Left {
                at: passes::tick(),
                place: block.place,
                block: block.at,
                guid: body.guid,
                object: objects,
            });
            let block = &mut self.blocks[body.block as usize];
            let moved = self.lanes.take(block.run_mut(objects), body.slot);
            if block.units.bodies + block.objects.bodies == 0 {
                self.block_at.remove(&(block.place, block.at));
                self.free_blocks.push(body.block);
            }
            if let Some(word) = moved {
                self.bodies[word.number() as usize].slot = body.slot;
            }
            self.bodies[number as usize].block = NONE;
        }
        if let Some((at, stand)) = stand {
            let block = self.block(body.place, at);
            let run = self.blocks[block as usize].run_mut(objects);
            let slot = self.lanes.push(run, stand);
            let body = &mut self.bodies[number as usize];
            (body.block, body.slot) = (block, slot);
        }
    }

    fn leave(&mut self, left: Left) {
        if self.left.len() == MOST_LEFT {
            let unnamed = self.left.pop_front().map(|left| left.at);
            self.left_unnamed = unnamed.unwrap_or_default();
        }
        self.left.push_back(left);
    }

    fn block(&mut self, place: u32, at: u32) -> u32 {
        *self.block_at.entry((place, at)).or_insert_with(|| {
            let block = Block {
                place,
                at,
                units: Run::default(),
                objects: Run::default(),
            };
            match self.free_blocks.pop() {
                Some(free) => {
                    self.blocks[free as usize] = block;
                    free
                }
                None => {
                    self.blocks.push(block);
                    self.blocks.len() as u32 - 1
                }
            }
        })
    }
}

impl Block {
    fn run(&self, objects: bool) -> &Run {
        if objects {
            &self.objects
        } else {
            &self.units
        }
    }

    fn run_mut(&mut self, objects: bool) -> &mut Run {
        if objects {
            &mut self.objects
        } else {
            &mut self.units
        }
    }
}
