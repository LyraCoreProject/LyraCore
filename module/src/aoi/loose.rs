//! What a pass asks about one by one, because no lane holds it. The tables stay the record.

use rustc_hash::FxHashMap;

use super::objects::Spot;
use super::*;
use crate::gameobject::{
    game_gameobject_copy, game_gameobject_pool_copy, game_gameobject_visibility,
};
use crate::outside_writes::Watched;
use crate::transport::{game_transport, game_transport_crossing};

/// With more Corpses and dynamic objects on a map, a pass reads those of the cells in sight.
const FEW: usize = 32;

#[derive(Debug, Default, PartialEq)]
pub(super) struct Loose {
    /// The objects with a sight range of their own, and that range.
    pub(super) far: Vec<(Spot, f32)>,
    /// Corpses and dynamic objects, while there are few.
    pub(super) bodies: Option<Vec<LooseBody>>,
    pub(super) transports: Rc<[u64]>,
}

type LooseBody = ((u8, u64), (f32, f32));

thread_local! {
    static HELD: RefCell<FxHashMap<(u32, u64), Rc<Loose>>> = RefCell::default();
    static WATCHED: Watched = Watched::default();
}

/// Each write drops all, also one that names no row, as after an undone call.
fn written<T>(_: Option<&T>, _: Option<&T>) {
    HELD.with_borrow_mut(FxHashMap::clear);
}

fn watch(ctx: &ReducerContext) -> bool {
    let db = &ctx.db;
    db.game_gameobject_sight().on_write(written)
        && db.game_gameobject().on_write(written)
        && db.game_gameobject_visibility().on_write(written)
        && db.game_gameobject_copy().on_write(written)
        && db.game_gameobject_pool_copy().on_write(written)
        && db.game_corpse().on_write(written)
        && db.game_dynamic_object().on_write(written)
        && db.game_transport().on_write(written)
        && db.game_transport_crossing().on_write(written)
}

impl Loose {
    pub(super) fn of(ctx: &ReducerContext, place: (u32, u64)) -> Rc<Self> {
        if WATCHED.with(|watched| watched.register(|| watch(ctx))) {
            HELD.take();
        }
        let read = || Rc::new(Self::read(ctx, place));
        if !WATCHED.with(Watched::holds) {
            return read();
        }
        let held = HELD.with_borrow(|held| held.get(&place).cloned());
        let loose = held.unwrap_or_else(|| {
            let loose = read();
            HELD.with_borrow_mut(|held| held.insert(place, loose.clone()));
            loose
        });
        crate::pass::audit("loose bodies", || loose.clone(), read);
        loose
    }

    fn read(ctx: &ReducerContext, (map, instance): (u32, u64)) -> Self {
        let far = map_sight(ctx, map).into_iter().filter_map(|row| {
            let object = row.object(ctx, instance)?;
            Some((Spot::of(ctx, &object), row.distance_yd))
        });
        let corpses = ctx.db.game_corpse().by_cell().filter((map, instance));
        let corpses = corpses.map(|corpse| ((CORPSE, corpse.guid), (corpse.x, corpse.y)));
        let objects = ctx.db.game_dynamic_object();
        let objects = objects.by_cell().filter((map, instance));
        let dynamic = objects.map(|object| ((DYNAMIC_OBJECT, object.guid), (object.x, object.y)));
        let bodies: Vec<_> = corpses.chain(dynamic).take(FEW + 1).collect();
        Self {
            far: far.collect(),
            bodies: (bodies.len() <= FEW).then_some(bodies),
            transports: crate::transport::visible_on(ctx, map, instance),
        }
    }

    pub(super) fn is_far(&self, object: u64) -> bool {
        self.far.iter().any(|(spot, _)| spot.guid == object)
    }
}
