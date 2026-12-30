#![expect(clippy::disallowed_fields, reason = "AOI grants from the stored cell")]

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::rc::Rc;

use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::spatial::{
    column_ranges, covering_cell_disc, farthest_in_cell, grid_cell_id, grid_cell_of_id, near_cell,
    AOI_HYSTERESIS_YD, BOX_HALF_SPAN, DEFAULT_VISIBILITY_RADIUS, GRID_CELL_SIZE,
};
use spacetimedb::{table, ReducerContext, Table};

use crate::combat::reach::bounding_radius;
use crate::compact::special;
use crate::corpse::{game_corpse, Corpse};
#[cfg(feature = "conformance_test_fixture")]
use crate::creatures::tick::game_creature_spline;
use crate::gameobject::script::ViewerWorld;
use crate::gameobject::{
    game_gameobject, game_gameobject_sight, has_own_sight, sight, GameObject, GameObjectSight,
};
use crate::outside_writes::Derived;
use crate::spell::charm::game_charm;
use crate::world::{game_world_entity, position, Position, WorldEntity};
use crate::{game_dynamic_object, game_ground_area, DynamicObject};

#[cfg(feature = "conformance_test_fixture")]
#[path = "aoi/audit.rs"]
mod audit;
#[path = "aoi/grants.rs"]
mod grants;
use grants::Seen;
pub(crate) use grants::{populating, sees_unit, Index};
mod around;
use around::Around;
mod blocks;
#[path = "aoi/held.rs"]
pub(crate) mod held;
pub(crate) mod objects;
pub(crate) mod passes;
use passes::{Settled, Step};

pub(crate) const WORLD_ENTITY: u8 = 0;
pub(crate) const GAME_OBJECT: u8 = 1;
pub(crate) const CORPSE: u8 = 2;
pub(crate) const DYNAMIC_OBJECT: u8 = 3;
pub(crate) const TRANSPORT: u8 = 4;
// Include the flight grey distance and viewer cell jitter.
const KEEP_HALF_SPAN: i32 = BOX_HALF_SPAN + 1;

#[derive(Clone, Debug, PartialEq, Eq)]
#[table(
    accessor = game_aoi_grant,
    name = "volatile_game_aoi_grant",
    index(accessor = by_viewer, btree(columns = [viewer_guid, layer, entity_guid])),
    index(accessor = by_subject, btree(columns = [layer, entity_guid]))
)]
pub struct AoiGrant {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub viewer_guid: u64,
    pub layer: u8,
    pub entity_guid: u64,
    /// The last GO_DYNFLAG_LO_ACTIVATE sent for a chest in this viewer's sight.
    #[default(None::<bool>)]
    pub chest_active: Option<bool>,
    #[default(false)]
    pub elevator: bool,
}

/// Sparse diagnostic state, one warning per subject until it leaves the world.
/// Never use this as a visibility decision: the next viewer may succeed.
#[table(accessor = game_aoi_create_failure, name = "volatile_game_aoi_create_failure")]
pub struct AoiCreateFailure {
    #[primary_key]
    pub guid: u64,
}

/// No Grant reached the Host. In particular, a revoke here would destroy an
/// object the client never saw.
pub(crate) fn discard_unsent(ctx: &ReducerContext, grant: &AoiGrant) -> bool {
    grant.delete(ctx);
    grants::unsettle(grant.viewer_guid);
    let failures = ctx.db.game_aoi_create_failure();
    if failures.guid().find(grant.entity_guid).is_some() {
        return false;
    }
    failures.insert(AoiCreateFailure {
        guid: grant.entity_guid,
    });
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[table(
    accessor = game_aoi_viewer,
    name = "volatile_game_aoi_viewer",
    index(accessor = by_focus, btree(columns = [focus])),
    index(accessor = by_ghost, btree(columns = [map_id, instance_id, is_ghost])),
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell]))
)]
pub struct AoiViewer {
    #[primary_key]
    pub guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub cell: i64,
    pub is_ghost: bool,
    #[default(0u64)]
    pub focus: u64,
    #[default(false)]
    pub remote: bool,
}

crate::outside_table_catalog!(game_aoi_grant, game_aoi_viewer, game_aoi_create_failure);

crate::character_owned!(delete, fn sweep_delete_game_aoi_create_failure(ctx, character_guid) {
    ctx.db.game_aoi_create_failure().guid().delete(character_guid);
});

crate::character_owned!(not_transported, fn sweep_transfer_game_aoi_create_failure());

crate::character_owned!(delete, fn sweep_delete_game_aoi_grant(ctx, character_guid) {
    remove_viewer_grants(ctx, character_guid);
    remove_subject(ctx, WORLD_ENTITY, character_guid);
});

crate::character_owned!(delete, fn sweep_delete_game_aoi_viewer(ctx, character_guid) {
    AoiViewer::delete(ctx, character_guid);
});

// AOI Grants are derived from the live entities in their Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_aoi_grant());
crate::character_owned!(not_transported, fn sweep_transfer_game_aoi_viewer());

pub(crate) struct Subject<'a> {
    unit: &'a WorldEntity,
    at: OnceCell<Position>,
    radius: OnceCell<f32>,
    hidden: OnceCell<bool>,
    veiled: OnceCell<bool>,
}

impl<'a> Subject<'a> {
    pub(crate) fn of(unit: &'a WorldEntity) -> Self {
        Self {
            unit,
            at: OnceCell::new(),
            radius: OnceCell::new(),
            hidden: OnceCell::new(),
            veiled: OnceCell::new(),
        }
    }

    fn at(&self, ctx: &ReducerContext) -> Position {
        *self.at.get_or_init(|| position(ctx, self.unit))
    }

    fn radius(&self, ctx: &ReducerContext) -> f32 {
        *self.radius.get_or_init(|| bounding_radius(ctx, self.unit))
    }

    fn hidden(&self, ctx: &ReducerContext) -> bool {
        *self
            .hidden
            .get_or_init(|| hidden_from_viewers(ctx, self.unit))
    }

    fn veiled(&self, ctx: &ReducerContext) -> bool {
        *self
            .veiled
            .get_or_init(|| crate::spell::auras_on(ctx, self.unit.guid).any(|aura| aura.veils()))
    }

    // vmangos `Unit::IsVisibleForOrDetect`: a dead unit is hidden from nobody this way.
    fn hidden_from_living(&self, ctx: &ReducerContext) -> bool {
        !self.unit.dead
            && !self.unit.is_player()
            && (crate::npc_interaction::serves_spirits(self.unit)
                || (self.veiled(ctx)
                    && crate::npc_interaction::invisible_to_living(ctx, self.unit)))
    }

    /// Whether range alone decides the sight of every viewer that is no ghost.
    fn open(&self, ctx: &ReducerContext) -> bool {
        let unit = self.unit;
        !unit.has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
            && !(unit.is_player() && (unit.gm_invisible || unit.player_flags & GHOST != 0))
            && !self.hidden(ctx)
            && !self.veiled(ctx)
            && !self.hidden_from_living(ctx)
    }
}

type RowTest = fn(&WorldEntity) -> bool;
type WorldTest = fn(&ReducerContext, &WorldEntity) -> bool;

/// Scripts that hide a unit by more than its row: which units one can hide, and whether it does.
const SCRIPTED: [(RowTest, WorldTest); 7] = {
    use crate::creatures::{aq_actors, blackwing::victor, malfurion, ouro, spirit_shade, viscidus};
    use crate::encounter::blackrock_depths::arena;
    [
        (arena::may_hide, arena::hidden),
        (aq_actors::may_hide, aq_actors::hidden),
        (malfurion::may_hide, malfurion::hidden),
        (spirit_shade::may_hide, spirit_shade::hidden),
        (victor::may_hide, victor::hidden),
        (viscidus::boss, viscidus::hidden),
        (ouro::submerged, ouro::hidden),
    ]
};

/// Overrides that the row of the unit decides alone.
const OF_ROW: [RowTest; 7] = [
    crate::creatures::regional_ai::hidden,
    crate::encounter::dungeons::scholomance::hidden,
    crate::gameobject::endurance::hidden,
    crate::creatures::renataki::hidden,
    crate::creatures::stratholme_named::anastari::hidden,
    crate::areatrigger::named::timed::hidden_murkdeep,
    invisible_trigger,
];

/// Script and GM visibility overrides apply independently of aura detection.
pub(crate) fn hidden_from_viewers(ctx: &ReducerContext, entity: &WorldEntity) -> bool {
    OF_ROW.iter().any(|hidden| hidden(entity))
        || SCRIPTED
            .iter()
            .any(|(may, hidden)| may(entity) && hidden(ctx, entity))
}

/// Whether [`hidden_from_viewers`] can be true while the row of the unit stays as it is.
pub(crate) fn may_hide_from_viewers(entity: &WorldEntity) -> bool {
    OF_ROW.iter().any(|hidden| hidden(entity)) || SCRIPTED.iter().any(|(may, _)| may(entity))
}

/// vmangos `Creature::IsVisibleInGridForPlayer`: a CREATURE_FLAG_EXTRA_INVISIBLE creature is
/// shown to no Character.
fn invisible_trigger(entity: &WorldEntity) -> bool {
    !entity.is_player() && entity.has_trait(lyracore_shared::constants::creature_traits::INVISIBLE)
}

impl AoiViewer {
    pub(crate) fn of(ctx: &ReducerContext, entity: &WorldEntity) -> Self {
        let elsewhere = || {
            let possessed = crate::native::charm::possession_focus(ctx, entity);
            possessed.map(|target| target.cell).or_else(|| {
                crate::spell::ground_area::focus_position(ctx, entity)
                    .map(|(x, y, _)| lyracore_shared::spatial::cell_id_at(x, y))
            })
        };
        let eye = may_look_away(ctx, entity.guid).then(elsewhere).flatten();
        Self {
            guid: entity.guid,
            map_id: entity.map_id,
            instance_id: entity.instance_id,
            cell: eye.unwrap_or(entity.cell),
            focus: 0,
            remote: false,
            is_ghost: entity.player_flags & GHOST != 0,
        }
    }

    pub(crate) fn sees_entity(&self, ctx: &ReducerContext, subject: &Subject) -> bool {
        self.sees(ctx, subject, || {
            player_grant(ctx, self.guid, subject.unit.guid).is_some()
        })
    }

    fn sees(&self, ctx: &ReducerContext, subject: &Subject, held: impl FnOnce() -> bool) -> bool {
        self.surely_sees(ctx, subject)
            || Sight::on_subject(ctx, self)
                .is_some_and(|sight| sight.sees(ctx, subject, held(), None))
    }

    /// Whether the viewer sees the subject from anywhere its cell allows. Reads no unit row.
    fn surely_sees(&self, ctx: &ReducerContext, subject: &Subject) -> bool {
        let at = subject.at(ctx);
        let range =
            DEFAULT_VISIBILITY_RADIUS.max(subject.unit.visibility_milliyards as f32 / 1000.);
        (self.map_id, self.instance_id) == (subject.unit.map_id, subject.unit.instance_id)
            && !self.is_ghost
            // The stored cell of a viewer trails its position by up to the hysteresis.
            && farthest_in_cell(self.cell, at.x, at.y, AOI_HYSTERESIS_YD) < range - 1.
            && subject.open(ctx)
            && self.looks_from_body(ctx)
            // A leg can carry the viewer farther before its next stored position.
            && crate::creatures::tick::CreatureSpline::find(ctx, self.guid).is_none()
    }

    /// Whether the stored cell follows the viewer's own body, and no other eye.
    fn looks_from_body(&self, ctx: &ReducerContext) -> bool {
        self.local_camera() && !may_look_away(ctx, self.guid)
    }

    /// As far as the viewer row and this call can tell.
    fn local_camera(&self) -> bool {
        !self.remote
            && self.focus == 0
            && !LEAVING_CELL.with_borrow(|stack| stack.contains(&self.guid))
    }
}

// Use one camera position throughout a viewer pass.
struct Sight {
    viewer: Rc<WorldEntity>,
    eye: Position,
    from_body: bool,
    radius: f32,
    gm: OnceCell<bool>,
    world: ViewerWorld,
}

impl Sight {
    fn new(ctx: &ReducerContext, camera: &AoiViewer) -> Option<Self> {
        let viewer = crate::pass::unit(ctx, camera.guid)?;
        let stand = |unit: &WorldEntity| (position(ctx, unit), bounding_radius(ctx, unit));
        let body = stand(&viewer);
        let point = |(x, y, z)| (Position { x, y, z, ..body.0 }, OBJECT_RADIUS);
        let elsewhere = if camera.remote && dynamic_focus(camera.focus) {
            let focus = ctx.db.game_dynamic_object().guid().find(camera.focus)?;
            Some(point((focus.x, focus.y, focus.z)))
        } else if camera.remote && camera.focus != 0 {
            Some(stand(&*crate::pass::unit(ctx, camera.focus)?))
        } else if camera.remote {
            // Cinematic waypoints store only their cell.
            let (x, y) = lyracore_shared::spatial::cell_center(camera.cell);
            Some((Position { x, y, ..body.0 }, body.1))
        } else if may_look_away(ctx, viewer.guid) {
            let possessed = crate::native::charm::possession_focus(ctx, &viewer);
            possessed
                .map(|target| stand(&target))
                .or_else(|| crate::spell::ground_area::focus_position(ctx, &viewer).map(point))
        } else {
            None
        };
        let (eye, radius) = elsewhere.unwrap_or(body);
        Some(Self {
            gm: OnceCell::new(),
            world: ViewerWorld::new(viewer.guid),
            viewer,
            eye,
            from_body: elsewhere.is_none(),
            radius,
        })
    }

    /// For the pass of a subject. The Grants that it settles must fit the last pass of the viewer.
    fn on_subject(ctx: &ReducerContext, camera: &AoiViewer) -> Option<Self> {
        let sight = Self::new(ctx, camera);
        let own = sight.as_ref().filter(|sight| sight.from_body);
        grants::looked(camera.guid, own.map(|sight| (sight.eye.x, sight.eye.y)));
        sight
    }

    fn gm(&self, ctx: &ReducerContext) -> bool {
        *self
            .gm
            .get_or_init(|| crate::gm::in_mode(ctx, self.viewer.guid))
    }

    fn sees(
        &self,
        ctx: &ReducerContext,
        subject: &Subject,
        held: bool,
        ghosts: Option<&mut GhostSight>,
    ) -> bool {
        let entity = subject.unit;
        let viewer = &self.viewer;
        if viewer.map_id != entity.map_id || viewer.instance_id != entity.instance_id {
            return false;
        }
        if viewer.guid == entity.guid {
            return true;
        }
        let at = subject.at(ctx);
        let distance = if viewer.is_flying() {
            flight_range(true, held, 0.).max(entity.visibility_milliyards as f32 / 1000.)
        } else {
            creature_range(entity.map_id, entity.visibility_milliyards, held)
        };
        let (dx, dy) = (self.eye.x - at.x, self.eye.y - at.y);
        let near = distance + self.radius;
        if !within_range(dx, dy, near) && !within_range(dx, dy, near + subject.radius(ctx)) {
            return false;
        }
        if subject.hidden(ctx)
            || (!viewer.dead
                && viewer.player_flags & GHOST == 0
                && subject.hidden_from_living(ctx)
                && !self.gm(ctx))
        {
            return false;
        }
        if entity.has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
            && crate::combat::relation(ctx, entity, viewer) != crate::combat::Relation::Friendly
        {
            return false;
        }
        if entity.is_player() {
            if entity.gm_invisible {
                let rank = crate::auth::gm_level(ctx, viewer.account_id);
                return rank > 0 && rank >= crate::auth::gm_level(ctx, entity.account_id);
            }
            if !self.grid_visible(ctx, entity, at, ghosts) {
                return false;
            }
        }
        viewer.guid == entity.owner_guid
            || !subject.veiled(ctx)
            || self.gm(ctx)
            || !crate::spell::hidden_by_auras(ctx, viewer, entity, || {
                self.detects_stealth(ctx, entity, at, held)
            })
    }

    fn detects_stealth(
        &self,
        ctx: &ReducerContext,
        entity: &WorldEntity,
        at: Position,
        held: bool,
    ) -> bool {
        let viewer = &self.viewer;
        if viewer.dead || viewer.player_flags & GHOST != 0 {
            return held;
        }
        if !viewer.is_player()
            || self.eye.dist_sq(&at) > DETECTION_YD * DETECTION_YD
            || crate::spell::is_stunned(ctx, viewer.guid)
        {
            return false;
        }
        let amounts = crate::modifiers::aura_amounts(ctx, entity.guid);
        let skill = if entity.is_player() {
            crate::modifiers::concealment(amounts).1.unwrap_or_default()
        } else {
            // A creature's level replaces the amount on ModStealth.
            entity.level as i32 * 5
                + amounts
                    .filter(|a| a.kind == lyracore_shared::spell::taxonomy::A_FLAG && a.p1 == 154)
                    .map(|a| a.total())
                    .sum::<i32>()
        };
        let (_, bonus) = crate::modifiers::detection(
            crate::modifiers::aura_amounts(ctx, viewer.guid),
            entity.level,
        );
        let facing = crate::geometry::in_arc(
            viewer.orientation,
            (at.x - viewer.x, at.y - viewer.y),
            std::f32::consts::PI,
        );
        detects_stealth(
            self.eye.dist_sq(&at).sqrt(),
            facing,
            viewer.level,
            entity.level,
            bonus,
            skill,
            entity.is_player(),
        ) && crate::nav::has_los(
            ctx,
            entity.map_id,
            entity.instance_id,
            self.eye.point(),
            at.point(),
        )
    }

    fn grid_visible(
        &self,
        ctx: &ReducerContext,
        entity: &WorldEntity,
        at: Position,
        mut ghosts: Option<&mut GhostSight>,
    ) -> bool {
        let viewer = &self.viewer;
        let ghost = viewer.player_flags & GHOST != 0;
        let released = entity.player_flags & GHOST != 0;
        if !ghost && !released {
            return true;
        }
        let together = match &mut ghosts {
            Some(batch) => {
                use crate::battleground::tables::game_battleground_player;
                let membership = if *batch
                    .battles
                    .get_or_init(|| ctx.db.game_battleground_player().count() != 0)
                {
                    crate::group::active_group_of
                } else {
                    crate::group::group_of
                };
                batch.together(viewer.guid, entity.guid, |guid| {
                    membership(ctx, guid).map(|member| member.group_id)
                })
            }
            None => crate::group::same_group(ctx, viewer.guid, entity.guid),
        };
        if together
            || self.gm(ctx)
                && crate::auth::gm_level(ctx, viewer.account_id)
                    >= crate::auth::gm_level(ctx, entity.account_id)
        {
            return true;
        }
        if !ghost {
            return false;
        }
        if released {
            return crate::combat::relation(ctx, entity, viewer)
                == crate::combat::Relation::Friendly;
        }
        if entity.dead {
            return false;
        }
        let read = || {
            ctx.db
                .game_corpse()
                .guid()
                .find(crate::corpse::corpse_guid_for(viewer.guid))
                .filter(|corpse| {
                    !corpse.is_bones
                        && corpse.map_id == entity.map_id
                        && corpse.instance_id == entity.instance_id
                })
                .map(|corpse| [corpse.x, corpse.y, corpse.z])
        };
        let corpse = match ghosts {
            Some(batch) => *batch.corpses.entry(viewer.guid).or_insert_with(read),
            None => read(),
        };
        corpse.is_some_and(|point| {
            near_ghost_corpse(point, [at.x, at.y, at.z], bounding_radius(ctx, entity))
        })
    }
}

/// Nobody detects stealth from farther away.
const DETECTION_YD: f32 = 30.;

// Unit::CanDetectStealthOf caps the front distance before the rear penalty.
fn detects_stealth(
    distance: f32,
    facing: bool,
    level: u32,
    target_level: u32,
    bonus: i32,
    stealth: i32,
    player: bool,
) -> bool {
    if distance < 1.5 {
        return true;
    }
    let per_level = if level.saturating_sub(target_level) > 3 {
        3.
    } else {
        1.5
    };
    let base = if player { 9. } else { 21. };
    let skill = level as f32 * 5. + bonus as f32 - stealth as f32;
    let range = (base + skill * per_level / 5.).clamp(0., DETECTION_YD);
    distance <= if facing { range } else { range - 9. }
}

pub(crate) const OBJECT_RADIUS: f32 = 0.389;

// WorldObject::IsWithinVisibilityDistanceOf uses horizontal distance. A passenger
// keeps all subjects for the object grey distance, a ground viewer for the unit one.
fn flight_range(flying_viewer: bool, held: bool, radii: f32) -> f32 {
    let grey = match (held, flying_viewer) {
        (false, _) => 0.0,
        (true, true) => 10.0,
        (true, false) => 1.0,
    };
    lyracore_shared::spatial::DEFAULT_VISIBILITY_RADIUS + grey + radii
}

fn within_range(dx: f32, dy: f32, limit: f32) -> bool {
    dx * dx + dy * dy < limit * limit
}

fn player_radii(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    bounding_radius(ctx, a) + bounding_radius(ctx, b)
}

fn player_grant(ctx: &ReducerContext, viewer: u64, subject: u64) -> Option<AoiGrant> {
    ctx.db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, WORLD_ENTITY, subject))
        .next()
}

pub(crate) struct FlightSight {
    x: f32,
    y: f32,
    limit: f32,
    held: bool,
}

impl FlightSight {
    pub(crate) fn new(x: f32, y: f32, radii: f32, flying_viewer: bool, held: bool) -> Self {
        Self {
            x,
            y,
            limit: flight_range(flying_viewer, held, radii),
            held,
        }
    }

    pub(crate) fn crosses(&self, x: f32, y: f32) -> bool {
        within_range(x - self.x, y - self.y, self.limit) != self.held
    }
}

/// The sight boundary can fall inside a cell. Reconcile both directions and give
/// the route clock the next boundaries, so it can skip ticks between crossings.
pub(crate) fn flight_sight(
    ctx: &ReducerContext,
    flyer: &WorldEntity,
    passenger: Option<&AoiViewer>,
) -> Vec<FlightSight> {
    let viewers = ctx.db.game_aoi_viewer();
    let mut boundaries = Vec::new();
    if viewers.count() <= u64::from(passenger.is_some()) {
        return boundaries;
    }
    // Include the grey distance, both bounding radii and viewer cell jitter.
    for cell in cells_within(flyer.cell, KEEP_HALF_SPAN) {
        let key = (flyer.map_id, flyer.instance_id, cell);
        for observer in viewers
            .by_cell()
            .filter(key)
            .filter(|v| v.guid != flyer.guid)
        {
            let Some(peer) = ctx.db.game_world_entity().guid().find(observer.guid) else {
                continue;
            };
            let radii = player_radii(ctx, flyer, &peer);
            let dx = flyer.x - peer.x;
            let dy = flyer.y - peer.y;
            let mut reconcile = |viewer: &AoiViewer, subject: &WorldEntity, flying: bool| {
                let existing = player_grant(ctx, viewer.guid, subject.guid);
                let range = flight_range(flying, existing.is_some(), radii);
                let inside = within_range(dx, dy, range);
                match (existing, inside) {
                    (Some(row), false) => {
                        grants::unsettle(viewer.guid);
                        revoke(ctx, &row);
                    }
                    (None, true) => {
                        if !viewer.sees_entity(ctx, &Subject::of(subject)) {
                            return;
                        }
                        grants::unsettle(viewer.guid);
                        grant(ctx, viewer.guid, WORLD_ENTITY, subject.guid, false);
                    }
                    _ => {}
                }
                boundaries.push(FlightSight::new(peer.x, peer.y, radii, flying, inside));
            };
            reconcile(&observer, flyer, peer.is_flying());
            if let Some(viewer) = passenger {
                reconcile(viewer, &peer, true);
            }
        }
    }
    boundaries
}

fn near_ghost_corpse(corpse: [f32; 3], subject: [f32; 3], radius: f32) -> bool {
    corpse
        .into_iter()
        .zip(subject)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f32>()
        < (100.0 + OBJECT_RADIUS + radius).powi(2)
}

pub(crate) fn refresh_detection(ctx: &ReducerContext, guid: u64) {
    if let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(guid) {
        refresh_viewer(ctx, &viewer);
    }
}

// A roster refresh changes Grants. Keep reading them in order, sharing only their inputs.
#[derive(Default)]
pub(crate) struct PartySight {
    eyes: HashMap<u64, Option<Sight>>,
    ghosts: GhostSight,
    overrides: HashMap<u32, Vec<GameObjectSight>>,
    partitions: HashMap<(u32, u64), PartitionSight>,
}

#[derive(Default)]
struct GhostSight {
    battles: OnceCell<bool>,
    groups: HashMap<u64, Option<u64>>,
    corpses: HashMap<u64, Option<[f32; 3]>>,
}

impl GhostSight {
    fn together(
        &mut self,
        viewer: u64,
        subject: u64,
        mut group: impl FnMut(u64) -> Option<u64>,
    ) -> bool {
        let mut membership = |guid| *self.groups.entry(guid).or_insert_with(|| group(guid));
        membership(viewer).is_some_and(|id| membership(subject) == Some(id))
    }
}

struct PartitionSight {
    distant: Vec<(GameObject, f32)>,
    transports: Rc<[u64]>,
}

impl PartySight {
    pub(crate) fn refresh(&mut self, ctx: &ReducerContext, guid: u64) {
        crate::native::object::refresh_quest_chests(ctx, guid);
        if let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(guid) {
            refresh_from(ctx, &viewer, false, None, Some(self));
        }
        refresh_subject(ctx, guid, false, None, Some(self));
    }

    fn sees(
        &mut self,
        ctx: &ReducerContext,
        viewer: &AoiViewer,
        subject: &Subject,
        held: bool,
    ) -> bool {
        // A remote eye may follow a patrol that a previous viewer woke.
        if !viewer.looks_from_body(ctx) {
            return viewer.sees(ctx, subject, || held);
        }
        viewer.surely_sees(ctx, subject)
            || self
                .eyes
                .entry(viewer.guid)
                .or_insert_with(|| Sight::on_subject(ctx, viewer))
                .as_ref()
                .is_some_and(|eye| eye.sees(ctx, subject, held, Some(&mut self.ghosts)))
    }

    fn partition(
        &mut self,
        ctx: &ReducerContext,
        viewer: &AoiViewer,
    ) -> (&[GameObjectSight], &mut PartitionSight) {
        let (map, instance) = (viewer.map_id, viewer.instance_id);
        let overrides = self
            .overrides
            .entry(map)
            .or_insert_with(|| map_sight(ctx, map));
        let partition = self
            .partitions
            .entry((map, instance))
            .or_insert_with(|| PartitionSight {
                distant: overrides
                    .iter()
                    .filter_map(|row| Some((row.object(ctx, instance)?, row.distance_yd)))
                    .collect(),
                transports: crate::transport::visible_on(ctx, map, instance),
            });
        (overrides, partition)
    }
}

fn map_sight(ctx: &ReducerContext, map: u32) -> Vec<GameObjectSight> {
    ctx.db
        .game_gameobject_sight()
        .by_map()
        .filter(map)
        .collect()
}

/// The same index order used for Grant removals and direct health packets.
pub(crate) fn unit_viewers_in_order(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = u64> {
    let viewers = grants::by_subject(ctx, WORLD_ENTITY, guid);
    (0..viewers.rows.len()).map(move |i| viewers.rows[i].viewer_guid)
}

fn sight_span(map: u32) -> i32 {
    // The grid only finds candidates. Leave room for model radii and jitter.
    ((map_visibility(map) + 10. + AOI_HYSTERESIS_YD) / GRID_CELL_SIZE).ceil() as i32 + 1
}

fn cells(cell: i64) -> impl Iterator<Item = i64> {
    cells_within(cell, BOX_HALF_SPAN)
}

fn cells_within(cell: i64, span: i32) -> impl Iterator<Item = i64> {
    let (x, y) = grid_cell_of_id(cell);
    (x.saturating_sub(span)..=x.saturating_add(span)).flat_map(move |x| {
        (y.saturating_sub(span)..=y.saturating_add(span)).map(move |y| grid_cell_id(x, y))
    })
}

// Camera::SetView changes the AOI immediately. The separately batched PLAYER_FARSIGHT
// field remains set when the client temporarily returns to its own viewpoint.
fn focus_guid(caster: u64) -> u64 {
    use lyracore_shared::guid::{compose, DYNAMIC_OBJECT, SIGHT_FOCUS_TAG};
    compose(DYNAMIC_OBJECT, caster | SIGHT_FOCUS_TAG)
}

// Both long sight and Spell::EffectAddFarsight create DynamicObjects. Only long
// sight uses the caster-derived tag and moves with the body.
fn dynamic_focus(guid: u64) -> bool {
    lyracore_shared::guid::high(guid) == lyracore_shared::guid::DYNAMIC_OBJECT
}

fn viewpoint(ctx: &ReducerContext, body: &WorldEntity, focus: u64) -> Option<i64> {
    if focus == 0 {
        return Some(body.cell);
    }
    if dynamic_focus(focus) {
        return ctx
            .db
            .game_dynamic_object()
            .guid()
            .find(focus)
            .filter(|object| object.map_id == body.map_id && object.instance_id == body.instance_id)
            .map(|object| object.cell);
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(focus)
        .filter(|unit| unit.map_id == body.map_id && unit.instance_id == body.instance_id)
        .map(|unit| unit.cell)
}

impl AoiViewer {
    fn switch_view(&mut self, focus: u64, active: bool, body: i64, remote: i64) {
        self.focus = focus;
        self.remote = active && focus != 0;
        *self = Self {
            cell: if self.remote { remote } else { body },
            ..self.clone()
        };
    }
}

fn switch(ctx: &ReducerContext, mut viewer: AoiViewer, focus: u64, active: bool) -> bool {
    let Some(body) = ctx.db.game_world_entity().guid().find(viewer.guid) else {
        return false;
    };
    let Some(cell) = viewpoint(ctx, &body, focus) else {
        return false;
    };
    let old = viewer.focus;
    viewer.switch_view(focus, active, body.cell, cell);
    viewer.store(ctx);
    if old != focus && old == focus_guid(viewer.guid) {
        DynamicObject::delete(ctx, old);
    }
    refresh_viewer(ctx, &viewer);
    true
}

pub(crate) fn set_camera(ctx: &ReducerContext, guid: u64, focus: u64) -> bool {
    ctx.db
        .game_aoi_viewer()
        .guid()
        .find(guid)
        .is_some_and(|viewer| switch(ctx, viewer, focus, true))
}

pub(crate) fn cinematic_view(ctx: &ReducerContext, guid: u64, remote_cell: Option<i64>) {
    let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(guid) else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let next = AoiViewer {
        remote: remote_cell.is_some(),
        cell: remote_cell.unwrap_or(unit.cell),
        ..AoiViewer::of(ctx, &unit)
    };
    if viewer != next {
        if viewer.focus != 0 {
            crate::native::charm::far_sight(ctx, guid, 0);
        }
        next.store(ctx);
        refresh_viewer(ctx, &next);
    }
}

pub(crate) fn use_camera(ctx: &ReducerContext, guid: u64, active: bool) {
    if let Some(viewer) = ctx
        .db
        .game_aoi_viewer()
        .guid()
        .find(guid)
        .filter(|v| v.focus != 0)
    {
        let focus = viewer.focus;
        switch(ctx, viewer, focus, active);
    }
}

pub(crate) fn bind_sight(ctx: &ReducerContext, caster: u64, target: u64, applied: bool) {
    if applied {
        crate::native::charm::far_sight(ctx, caster, target);
    } else if ctx
        .db
        .game_aoi_viewer()
        .guid()
        .find(caster)
        .is_some_and(|v| v.focus == target)
    {
        crate::native::charm::far_sight(ctx, caster, 0);
    }
}

fn ahead(body: &WorldEntity) -> (f32, f32) {
    let range = object_range(body.map_id, 0.0, false);
    (
        body.x + range * body.orientation.cos(),
        body.y + range * body.orientation.sin(),
    )
}

pub(crate) fn long_sight(ctx: &ReducerContext, caster: u64, spell_id: u32, applied: bool) {
    let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(caster) else {
        return;
    };
    let guid = focus_guid(caster);
    if !applied {
        if viewer.focus == guid
            && ctx
                .db
                .game_dynamic_object()
                .guid()
                .find(guid)
                .is_some_and(|o| o.spell_id == spell_id)
        {
            switch(ctx, viewer, 0, false);
        }
        return;
    }
    if viewer.focus == guid {
        return;
    }
    let Some(body) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let (x, y) = ahead(&body);
    DynamicObject {
        guid,
        caster_guid: caster,
        spell_id,
        map_id: body.map_id,
        instance_id: body.instance_id,
        x,
        y,
        z: body.z,
        radius_yd: 0.,
        cell: 0,
    }
    .insert(ctx);
    switch(ctx, viewer, guid, true);
}

fn update_focus(ctx: &ReducerContext, body: &WorldEntity) -> Option<i64> {
    let mut object = ctx
        .db
        .game_dynamic_object()
        .guid()
        .find(focus_guid(body.guid))?;
    if object.map_id != body.map_id || object.instance_id != body.instance_id {
        return None;
    }
    (object.x, object.y) = ahead(body);
    object.z = body.z;
    let cell = object.position_cell();
    object.repair_cell(ctx);
    Some(cell)
}

fn follow_cameras(ctx: &ReducerContext, target: u64, subject: Option<&WorldEntity>) {
    let viewers = ctx.db.game_aoi_viewer();
    for mut viewer in viewers.by_focus().filter(target).collect::<Vec<_>>() {
        let Some(unit) = subject
            .filter(|unit| unit.map_id == viewer.map_id && unit.instance_id == viewer.instance_id)
        else {
            crate::native::charm::far_sight(ctx, viewer.guid, 0);
            continue;
        };
        if viewer.remote {
            viewer.switch_view(target, true, unit.cell, unit.cell);
            viewer.store(ctx);
            refresh_viewer(ctx, &viewer);
        }
    }
}

pub(crate) fn entity_changed(
    ctx: &ReducerContext,
    old: Option<&WorldEntity>,
    entity: &WorldEntity,
) {
    // Compare the two writes. Live positions for both would sample the same
    // spline and miss an update. Visibility below uses the current pose.
    let moved = old.is_some_and(|old| {
        old.map_id != entity.map_id
            || old.instance_id != entity.instance_id
            || (old.x, old.y, old.z) != (entity.x, entity.y, entity.z)
    });
    if entity.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED != 0
        && (old.is_none() || moved)
    {
        if let Some(charm) =
            crate::spell::charm::held(ctx, entity.guid).filter(|charm| !charm.camera_reset)
        {
            refresh_camera(ctx, charm.charmer_guid);
        }
    }
    let mut edge = None;
    if let Some(previous) = grants::camera_of(ctx, entity) {
        if entity.is_player() {
            let mut viewer = AoiViewer::of(ctx, entity);
            if previous.remote
                && previous.focus == 0
                && (previous.map_id, previous.instance_id) == (entity.map_id, entity.instance_id)
            {
                viewer = AoiViewer {
                    cell: previous.cell,
                    remote: true,
                    ..viewer
                };
            } else if previous.focus != 0 {
                let target = if previous.focus == focus_guid(entity.guid) {
                    update_focus(ctx, entity)
                } else {
                    viewpoint(ctx, entity, previous.focus)
                };
                if let Some(cell) = target {
                    viewer.switch_view(previous.focus, previous.remote, entity.cell, cell);
                } else if previous.focus == focus_guid(entity.guid) {
                    DynamicObject::delete(ctx, previous.focus);
                }
            }
            let moved_viewer = AoiViewer {
                cell: viewer.cell,
                ..previous.clone()
            };
            let jitter = !viewer.remote
                && moved_viewer == viewer
                && near_cell(previous.cell, entity.x, entity.y, AOI_HYSTERESIS_YD);
            let relocated = previous != viewer && !jitter;
            if relocated {
                viewer.store(ctx);
            }
            if relocated
                || old.is_none_or(|o| {
                    moved
                        || o.level != entity.level
                        || o.dead != entity.dead
                        || o.player_bytes_3 != entity.player_bytes_3
                        || o.display_id != entity.display_id
                        || o.scale_x != entity.scale_x
                        || o.is_flying() != entity.is_flying()
                })
            {
                let entering =
                    (previous.map_id, previous.instance_id) != (viewer.map_id, viewer.instance_id);
                let from = old.filter(|_| !entering).map(|old| (old.x, old.y));
                edge = refresh_from(ctx, &viewer, entering, from, None);
            } else if old.is_some_and(|o| o.orientation != entity.orientation) {
                refresh_facing(ctx, &viewer);
                #[cfg(feature = "conformance_test_fixture")]
                audit::facing(ctx, &viewer, old.expect("a turn has a row before it"));
            }
        } else {
            AoiViewer::delete(ctx, entity.guid);
            remove_viewer_grants(ctx, entity.guid);
        }
    }
    #[cfg(feature = "conformance_test_fixture")]
    audit::stored_cell(ctx, entity);
    if moved {
        special::ask(ctx, entity.guid, special::CAMERA, || {
            follow_cameras(ctx, entity.guid, Some(entity));
        });
    }
    match old {
        None if !entity.is_player()
            && grants::unwatched(
                ctx,
                entity.map_id,
                entity.instance_id,
                (WORLD_ENTITY, entity.guid),
            ) => {}
        Some(old)
            if !moved
                && old.npc_flags == entity.npc_flags
                && old.visibility_milliyards == entity.visibility_milliyards
                && old.level == entity.level
                && old.display_id == entity.display_id
                && old.scale_x == entity.scale_x
                && (old.traits ^ entity.traits)
                    & (lyracore_shared::constants::creature_traits::FRIENDLY_ONLY
                        | lyracore_shared::constants::creature_traits::INVISIBLE)
                    == 0
                && (!entity
                    .has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
                    || old.faction_template == entity.faction_template)
                && (old.player_flags ^ entity.player_flags) & GHOST == 0
                && old.dead == entity.dead => {}
        _ => {
            let newly_added = old.is_none() && !entity.is_player();
            refresh_subject(ctx, entity.guid, newly_added, edge, None);
        }
    }
}

pub(crate) fn refresh_camera(ctx: &ReducerContext, guid: u64) {
    if ctx.db.game_aoi_viewer().guid().find(guid).is_some() {
        let _ = enter_viewer(ctx, guid);
    }
}

pub(crate) fn enter_viewer(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(WorldEntity::is_player)
        .ok_or("AOI viewer requires a live Character")?;
    let viewer = AoiViewer::of(ctx, &entity);
    viewer.store(ctx);
    refresh_viewer_scope(ctx, &viewer, true);
    Ok(())
}

pub(crate) fn refresh_entity(ctx: &ReducerContext, guid: u64) {
    refresh_entity_with_freshness(ctx, guid, false);
}

type GuidStack = std::thread::LocalKey<RefCell<Vec<u64>>>;

thread_local! {
    static DISAPPEARING: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static LEAVING_CELL: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

fn stacked(stack: &'static GuidStack, guid: u64, during: impl FnOnce()) {
    struct Entry(&'static GuidStack);
    impl Drop for Entry {
        fn drop(&mut self) {
            self.0.with_borrow_mut(|stack| stack.pop());
        }
    }
    stack.with_borrow_mut(|stack| stack.push(guid));
    let _entry = Entry(stack);
    during();
}

/// DisappearAndDie revokes visibility before aura cleanup. A model change
/// during cleanup must not grant the unit again, including nested removals.
pub(crate) fn disappear(ctx: &ReducerContext, guid: u64, cleanup: impl FnOnce()) {
    stacked(&DISAPPEARING, guid, || {
        remove_subject(ctx, WORLD_ENTITY, guid);
        cleanup();
    });
}

/// Runs `cleanup` while the viewer row of `guid` can still name the cell its eye has left.
pub(crate) fn leave_cell(guid: u64, cleanup: impl FnOnce()) {
    stacked(&LEAVING_CELL, guid, cleanup);
}

pub(crate) fn refresh_entity_with_freshness(ctx: &ReducerContext, guid: u64, newly_added: bool) {
    refresh_subject(ctx, guid, newly_added, None, None);
}

/// `edge` names the viewers near the edge of sight, when [`refresh_from`] knows them.
fn refresh_subject(
    ctx: &ReducerContext,
    guid: u64,
    newly_added: bool,
    edge: Option<Vec<u64>>,
    mut party: Option<&mut PartySight>,
) {
    if DISAPPEARING.with_borrow(|stack| stack.contains(&guid)) {
        return;
    }
    if ctx.db.game_aoi_viewer().count() == 0 {
        return;
    }
    let Some(entity) = crate::pass::unit(ctx, guid) else {
        remove_subject(ctx, WORLD_ENTITY, guid);
        return;
    };
    let unsettled = edge.map(|edge| Unsettled::new(ctx, edge));
    let at = passes::now();
    if unsettled.as_ref().is_some_and(Unsettled::none)
        && !cfg!(feature = "conformance_test_fixture")
    {
        return around::tested(ctx, guid, at);
    }
    let subject = Subject::of(&entity);
    let existing = grants::by_subject(ctx, WORLD_ENTITY, guid);
    let clear = ClearSight::of(&subject);
    let mut seen = match &unsettled {
        None => Seen::nothing(&existing),
        Some(some) => Seen::keeping(&existing, |viewer| !some.holds(ctx, viewer)),
    };
    let ask = |viewer: AoiViewer| {
        let at = existing.find(viewer.guid);
        let sees = clear
            .sees(ctx, &viewer)
            .unwrap_or_else(|| match &mut party {
                Some(batch) => batch.sees(ctx, &viewer, &subject, at.is_some()),
                None => viewer.sees(ctx, &subject, || at.is_some()),
            });
        seen.set_at(viewer.guid, at, sees);
    };
    match unsettled {
        None => unit_viewers(ctx, &entity).for_each(ask),
        Some(some) => some.viewers(ctx, &entity).for_each(ask),
    }
    if entity.is_player() && ctx.db.game_aoi_viewer().guid().find(entity.guid).is_some() {
        seen.add(entity.guid);
    }
    #[cfg(feature = "conformance_test_fixture")]
    audit::subject(ctx, &entity, &seen.all());
    settle_subject(ctx, WORLD_ENTITY, guid, seen, newly_added);
    around::tested(ctx, guid, at);
}

/// The viewers of a walking Character that its own pass did not settle.
struct Unsettled {
    /// In order.
    edge: Vec<u64>,
    /// Not every viewer looks from where its last pass left it.
    elsewhere: bool,
}

impl Unsettled {
    fn new(ctx: &ReducerContext, mut edge: Vec<u64>) -> Self {
        edge.sort_unstable();
        edge.dedup();
        let settled = grants::settled_viewers() == ctx.db.game_aoi_viewer().count();
        Self {
            edge,
            elsewhere: !settled || eyes_away(ctx, BTreeSet::is_empty) != Some(true),
        }
    }

    fn none(&self) -> bool {
        self.edge.is_empty() && !self.elsewhere
    }

    fn holds(&self, ctx: &ReducerContext, viewer: u64) -> bool {
        self.edge.binary_search(&viewer).is_ok()
            || self.elsewhere && (!grants::is_settled(viewer) || may_look_away(ctx, viewer))
    }

    fn viewers<'a>(
        self,
        ctx: &'a ReducerContext,
        entity: &WorldEntity,
    ) -> Box<dyn Iterator<Item = AoiViewer> + 'a> {
        if self.elsewhere {
            return Box::new(unit_viewers(ctx, entity).filter(move |v| self.holds(ctx, v.guid)));
        }
        let viewers = ctx.db.game_aoi_viewer();
        let (place, cell) = ((entity.map_id, entity.instance_id), entity.cell);
        let span = unit_span(entity.map_id, entity.visibility_milliyards);
        let viewers = self
            .edge
            .into_iter()
            .filter_map(move |v| viewers.guid().find(v));
        Box::new(
            viewers.filter(move |v| (v.map_id, v.instance_id) == place && v.in_span(cell, span)),
        )
    }
}

/// Most viewers stand well inside the range or well outside, and their rows need no read.
struct ClearSight<'a> {
    subject: &'a Subject<'a>,
    widest: f32,
}

impl<'a> ClearSight<'a> {
    fn of(subject: &'a Subject<'a>) -> Self {
        let unit = subject.unit;
        Self {
            subject,
            widest: creature_range(unit.map_id, unit.visibility_milliyards, true)
                .max(flight_range(true, true, 0.)),
        }
    }

    /// `None` when the answer needs the rows of the viewer.
    fn sees(&self, ctx: &ReducerContext, viewer: &AoiViewer) -> Option<bool> {
        if viewer.is_ghost || !viewer.local_camera() {
            return None;
        }
        let subject = self.subject;
        let (dx, dy, radius) = around::body_offset(ctx, viewer, subject.at(ctx))?;
        // The shortest sight radius applies even to a flyer with no Grant.
        let sees = within_range(dx, dy, DEFAULT_VISIBILITY_RADIUS);
        let near = within_range(dx, dy, self.widest + radius + subject.radius(ctx) + 1.);
        if near && !(sees && subject.open(ctx)) {
            return None;
        }
        (!may_look_away(ctx, viewer.guid)).then_some(sees)
    }
}

/// Whether the eye of a unit can be away from its body: it charms a unit or watches an area.
fn may_look_away(ctx: &ReducerContext, guid: u64) -> bool {
    eyes_away(ctx, |eyes| eyes.contains(&guid)).unwrap_or_else(|| {
        crate::spell::charm::charm_of(ctx, guid).is_some()
            || crate::spell::ground_area::focus(ctx, guid).is_some()
    })
}

/// Asks about all units whose eye can be away from their body. `None` where the tables count no writes.
fn eyes_away<T>(ctx: &ReducerContext, ask: impl FnOnce(&BTreeSet<u64>) -> T) -> Option<T> {
    thread_local! {
        static HELD: RefCell<Derived<Option<BTreeSet<u64>>>> = RefCell::default();
    }
    let (charms, areas) = (ctx.db.game_charm(), ctx.db.game_ground_area());
    let revision = charms.revision()? + areas.revision()?;
    let read = || {
        let charmers = charms.iter().map(|charm| charm.charmer_guid);
        let watched = areas.iter().filter(|area| area.farsight);
        charmers
            .chain(watched.map(|area| area.caster_guid))
            .collect()
    };
    HELD.with_borrow_mut(|held| {
        let eyes = held.at(Some(revision)).get_or_insert_with(read);
        crate::pass::audit("the eyes away from their body", || eyes.clone(), read);
        Some(ask(eyes))
    })
}

// WorldObject::IsVisibleForInState uses the larger of the modifier and
// the map range. Only the latter gets the held unit's one-yard margin.
pub(crate) fn creature_range(map: u32, milliyards: u32, held: bool) -> f32 {
    let base = map_visibility(map);
    (milliyards as f32 / 1000.).max(base + if held { 1. } else { 0. })
}

fn map_visibility(map: u32) -> f32 {
    match map {
        0 | 1 => 100.,
        30 | 489 | 529 => 180.,
        _ => 170.,
    }
}

pub(crate) fn gameobject_changed(ctx: &ReducerContext, object: &GameObject, newly_added: bool) {
    if newly_added
        && grants::unwatched(
            ctx,
            object.map_id,
            object.instance_id,
            (GAME_OBJECT, object.guid),
        )
    {
        return;
    }
    if ctx.db.game_aoi_viewer().count() == 0 {
        return;
    }
    if crate::gameobject::script::is_elevator(ctx, object.template_entry) {
        let spot = objects::Spot::of(ctx, object);
        let wanted = map_viewers(ctx, object.map_id, object.instance_id)
            .filter(|v| ViewerWorld::new(v.guid).sees(ctx, &spot))
            .map(|v| v.guid)
            .collect();
        return replace_subject(ctx, GAME_OBJECT, object.guid, wanted, newly_added);
    }
    let distance = sight(ctx, object).map_or(0., |s| s.distance_yd);
    let span = sight_span(object.map_id).max((distance / GRID_CELL_SIZE).ceil() as i32 + 1);
    let wanted = cells_within(object.cell, span)
        .flat_map(|cell| {
            ctx.db
                .game_aoi_viewer()
                .by_cell()
                .filter((object.map_id, object.instance_id, cell))
        })
        .filter(|viewer| {
            Sight::on_subject(ctx, viewer).is_some_and(|eye| {
                eye.object(ctx, object, distance, || {
                    eye.holds(ctx, GAME_OBJECT, object.guid)
                })
            })
        })
        .map(|viewer| viewer.guid)
        .collect();
    replace_subject(ctx, GAME_OBJECT, object.guid, wanted, newly_added);
}

// GameObject::IsVisibleForInState takes the larger of the map distance (including
// the 10-yard grey distance for a held grant) and the spawn's visibility_mod.
fn object_range(map_id: u32, modifier: f32, held: bool) -> f32 {
    let base = map_visibility(map_id);
    modifier.max(if held { base + 10.0 } else { base })
}

fn in_object_range(dx: f32, dy: f32, distance: f32, radius: f32) -> bool {
    let limit = distance + (OBJECT_RADIUS + radius);
    dx * dx + dy * dy < limit * limit
}

impl Sight {
    fn object(
        &self,
        ctx: &ReducerContext,
        object: &GameObject,
        modifier: f32,
        held: impl FnOnce() -> bool,
    ) -> bool {
        self.in_object_range(object.x, object.y, modifier, held)
            && self.world.sees(ctx, &objects::Spot::of(ctx, object))
    }

    fn in_object_range(&self, x: f32, y: f32, modifier: f32, held: impl FnOnce() -> bool) -> bool {
        let map = if self.viewer.is_flying() {
            0
        } else {
            self.viewer.map_id
        };
        let (dx, dy) = (self.eye.x - x, self.eye.y - y);
        in_object_range(dx, dy, object_range(map, modifier, false), self.radius)
            || (in_object_range(dx, dy, object_range(map, modifier, true), self.radius) && held())
    }

    fn holds(&self, ctx: &ReducerContext, layer: u8, guid: u64) -> bool {
        ctx.db
            .game_aoi_grant()
            .by_viewer()
            .filter((self.viewer.guid, layer, guid))
            .next()
            .is_some()
    }
}

pub(crate) fn object_reaction_changed(ctx: &ReducerContext, guid: u64) {
    refresh_detection(ctx, guid);
}

pub(crate) fn corpse_changed(ctx: &ReducerContext, corpse: &Corpse, newly_added: bool) {
    let wanted = sight_viewers(ctx, corpse.map_id, corpse.instance_id, corpse.cell)
        .filter(|v| {
            Sight::on_subject(ctx, v).is_some_and(|eye| {
                eye.in_object_range(corpse.x, corpse.y, 0., || {
                    eye.holds(ctx, CORPSE, corpse.guid)
                })
            })
        })
        .map(|viewer| viewer.guid)
        .collect();
    replace_subject(ctx, CORPSE, corpse.guid, wanted, newly_added);
}

pub(crate) fn dynamic_object_changed(
    ctx: &ReducerContext,
    object: &DynamicObject,
    newly_added: bool,
) {
    let wanted = sight_viewers(ctx, object.map_id, object.instance_id, object.cell)
        .filter(|v| {
            Sight::on_subject(ctx, v).is_some_and(|eye| {
                eye.in_object_range(object.x, object.y, 0., || {
                    eye.holds(ctx, DYNAMIC_OBJECT, object.guid)
                })
            })
        })
        .map(|viewer| viewer.guid)
        .collect();
    replace_subject(ctx, DYNAMIC_OBJECT, object.guid, wanted, newly_added);
}

pub(crate) fn nearby_viewers(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cell: i64,
) -> impl Iterator<Item = AoiViewer> + '_ {
    cells(cell).flat_map(move |cell| {
        ctx.db
            .game_aoi_viewer()
            .by_cell()
            .filter((map_id, instance_id, cell))
    })
}

fn map_viewers(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
) -> impl Iterator<Item = AoiViewer> + '_ {
    [false, true].into_iter().flat_map(move |ghost| {
        ctx.db
            .game_aoi_viewer()
            .by_ghost()
            .filter((map_id, instance_id, ghost))
    })
}

fn unit_viewers<'a>(
    ctx: &'a ReducerContext,
    entity: &WorldEntity,
) -> Box<dyn Iterator<Item = AoiViewer> + 'a> {
    let span = unit_span(entity.map_id, entity.visibility_milliyards);
    viewers_in_span(ctx, entity.map_id, entity.instance_id, entity.cell, span)
}

fn unit_span(map: u32, milliyards: u32) -> i32 {
    let distance = creature_range(map, milliyards, true).max(flight_range(true, true, 0.));
    sight_span(map).max(((distance + AOI_HYSTERESIS_YD) / GRID_CELL_SIZE).ceil() as i32 + 1)
}

impl Sight {
    /// What a pass from here settles, if the eye stays where the body stands.
    fn settled(&self, ctx: &ReducerContext, camera: &AoiViewer) -> Option<Settled> {
        let body = &self.viewer;
        let ordinary = self.from_body
            && camera.local_camera()
            && !body.is_flying()
            && body.player_flags & GHOST == 0
            && body.visibility_milliyards == 0;
        ordinary.then(|| Settled {
            eye: (self.eye.x, self.eye.y),
            radius: self.radius,
            clock: passes::now(),
            unmasked: crate::gameobject::script::unmasked(ctx),
        })
    }
}

impl AoiViewer {
    fn in_span(&self, cell: i64, span: i32) -> bool {
        let (x, y) = grid_cell_of_id(cell);
        let (vx, vy) = grid_cell_of_id(self.cell);
        x.abs_diff(vx) <= span as u32 && y.abs_diff(vy) <= span as u32
    }
}

pub(crate) fn sight_viewers(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cell: i64,
) -> Box<dyn Iterator<Item = AoiViewer> + '_> {
    viewers_in_span(ctx, map_id, instance_id, cell, sight_span(map_id))
}

fn viewers_in_span(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cell: i64,
    span: i32,
) -> Box<dyn Iterator<Item = AoiViewer> + '_> {
    // Without held strips, one scan of a few viewers costs less than a seek for each column.
    let width = 2 * span as u64 + 1;
    if !held::host_reports() && ctx.db.game_aoi_viewer().count() < 4 * width {
        return Box::new(
            map_viewers(ctx, map_id, instance_id).filter(move |v| v.in_span(cell, span)),
        );
    }
    let (x, _) = grid_cell_of_id(cell);
    let [first, last] = [x.saturating_sub(span), x.saturating_add(span)].map(grants::strip_of);
    Box::new((first..=last).flat_map(move |strip| {
        let strip = grants::viewers_in_strip(ctx, (map_id, instance_id, strip));
        (0..strip.len()).filter_map(move |at| {
            let viewer = &strip[at];
            viewer.in_span(cell, span).then(|| viewer.clone())
        })
    }))
}

// Spline positions can cross the sight boundary between stored cell changes.
// Only write an extra pose when the crossing changes a grant.
pub(crate) fn leg_crosses_sight(ctx: &ReducerContext, entity: &WorldEntity) -> bool {
    if ctx.db.game_aoi_viewer().count() == 0 {
        return false;
    }
    let mut viewers = unit_viewers(ctx, entity).peekable();
    if viewers.peek().is_none() {
        return false;
    }
    let subject = Subject::of(entity);
    let holders = grants::by_subject(ctx, WORLD_ENTITY, entity.guid);
    let clear = ClearSight::of(&subject);
    let crosses = viewers.any(|viewer| {
        let held = holders.holds(viewer.guid);
        let sees = clear.sees(ctx, &viewer);
        sees.unwrap_or_else(|| viewer.sees(ctx, &subject, || held)) != held
    });
    #[cfg(feature = "conformance_test_fixture")]
    audit::leg(ctx, entity, crosses);
    crosses
}

fn refresh_viewer(ctx: &ReducerContext, viewer: &AoiViewer) {
    refresh_viewer_scope(ctx, viewer, false);
}

/// Where each viewer looks from that does not look from its own body.
pub(crate) fn remote_eyes(ctx: &ReducerContext) -> Vec<(u32, u64, Position)> {
    let viewers = ctx.db.game_aoi_viewer();
    let remote = viewers.iter().filter(|viewer| viewer.remote);
    remote
        .filter_map(|viewer| {
            let eye = Sight::new(ctx, &viewer)?.eye;
            Some((viewer.map_id, viewer.instance_id, eye))
        })
        .collect()
}

fn refresh_viewer_scope(ctx: &ReducerContext, viewer: &AoiViewer, entering: bool) {
    refresh_from(ctx, viewer, entering, None, None);
}

/// Returns the viewers whose sight of the body can have changed. `None`: ask every viewer.
fn refresh_from(
    ctx: &ReducerContext,
    viewer: &AoiViewer,
    entering: bool,
    from: Option<(f32, f32)>,
    mut party: Option<&mut PartySight>,
) -> Option<Vec<u64>> {
    let view = Sight::new(ctx, viewer)?;
    // The clock of the passes can start again here, so not between the two ends of a step.
    crate::compact::ready(ctx);
    let last = grants::take_settled(ctx, viewer.guid);
    let place = (viewer.map_id, viewer.instance_id);
    let settled = view.settled(ctx, viewer);
    let step = last
        .zip(settled)
        .filter(|(last, _)| Some(last.eye) == from && around::may_step(place, last.clock))
        .and_then(|(last, now)| Step::new(last, now, viewer.map_id));
    let mut edge = Vec::new();
    crate::creatures::patrol_sleep::wake_in_sight(ctx, viewer.map_id, viewer.instance_id, view.eye);
    let existing = grants::by_viewer(ctx, viewer.guid);
    let mut seen = if step.is_some() {
        Seen::units_and_objects_of(&existing)
    } else {
        Seen::nothing(&existing)
    };
    seen.add((WORLD_ENTITY, viewer.guid));
    // A spline may be anywhere in its stored cell. Skip expensive model
    // and aura reads for cells outside the circle even at their near edge.
    let mut sees = |entity: &WorldEntity| {
        let limit =
            creature_range(viewer.map_id, entity.visibility_milliyards, true) + 2. * GRID_CELL_SIZE;
        let (dx, dy) = (view.eye.x - entity.x, view.eye.y - entity.y);
        dx.abs().max(dy.abs()) <= limit
            && view.sees(
                ctx,
                &Subject::of(entity),
                existing.holds((WORLD_ENTITY, entity.guid)),
                party.as_deref_mut().map(|batch| &mut batch.ghosts),
            )
    };
    let pass = around::Pass {
        viewer,
        view: &view,
        step: step.as_ref(),
        from,
    };
    let here = place == (view.viewer.map_id, view.viewer.instance_id);
    let around = if here {
        around::scan(ctx, &pass)
    } else {
        Around::default()
    };
    for unit in &around.units {
        if step.is_some() && lyracore_shared::guid::high(unit.guid) == 0 {
            edge.push(unit.guid);
        }
        // A Grant widens the range. Most units stand outside the wider one.
        if step.is_none() && view.of_footprint(unit, true) == Some(false) {
            continue;
        }
        let key = (WORLD_ENTITY, unit.guid);
        let at = existing.find(key);
        let sees = view
            .of_footprint(unit, at.is_some())
            .unwrap_or_else(|| crate::pass::unit(ctx, unit.guid).is_some_and(|unit| sees(&unit)));
        seen.set_at(key, at, sees);
    }
    for &(layer, guid) in &around.gone {
        if step.is_some() && layer == WORLD_ENTITY && lyracore_shared::guid::high(guid) == 0 {
            edge.push(guid);
        }
        seen.set((layer, guid), false);
    }
    let corpses = ctx.db.game_corpse();
    let dynamic = ctx.db.game_dynamic_object();
    let have_corpses = corpses.count() != 0;
    let have_dynamic = dynamic.count() != 0;
    let local;
    let (overrides, partition) = if let Some(batch) = party {
        let (rows, partition) = batch.partition(ctx, viewer);
        (rows, Some(partition))
    } else {
        local = map_sight(ctx, viewer.map_id);
        (local.as_slice(), None)
    };
    for object in &around.objects {
        let near = |held| view.in_object_range(object.x, object.y, 0., || held);
        if step.is_none() && !near(true) {
            continue;
        }
        let key = (GAME_OBJECT, object.guid);
        let at = existing.find(key);
        let in_range = near(at.is_some());
        if !in_range && at.is_none() {
            continue;
        }
        let own_sight = has_own_sight(ctx, overrides, object.guid, place);
        crate::pass::audit(
            "GameObject sight",
            || own_sight,
            || {
                let row = ctx.db.game_gameobject().guid().find(object.guid);
                row.is_some_and(|row| sight(ctx, &row).is_some())
            },
        );
        if !own_sight {
            seen.set_at(key, at, in_range && view.world.sees(ctx, object));
        }
    }
    let cells = || {
        let cells = view.cells(OBJECT_RADIUS);
        cells.map(|cells| (viewer.map_id, viewer.instance_id, cells))
    };
    for cells in cells().filter(|_| have_corpses || have_dynamic) {
        if have_corpses {
            for corpse in corpses.by_cell().filter(cells.clone()) {
                let key = (CORPSE, corpse.guid);
                if view.in_object_range(corpse.x, corpse.y, 0., || existing.holds(key)) {
                    seen.add(key);
                }
            }
        }
        if have_dynamic {
            for object in dynamic.by_cell().filter(cells) {
                let key = (DYNAMIC_OBJECT, object.guid);
                if view.in_object_range(object.x, object.y, 0., || existing.holds(key)) {
                    seen.add(key);
                }
            }
        }
    }
    let mut distant = |object: &GameObject, distance| {
        let key = (GAME_OBJECT, object.guid);
        let sees = view.object(ctx, object, distance, || existing.holds(key));
        seen.set(key, sees);
    };
    if let Some(partition) = &partition {
        for (object, distance) in &partition.distant {
            distant(object, *distance);
        }
    } else {
        for row in overrides {
            if let Some(object) = row.object(ctx, viewer.instance_id) {
                distant(&object, row.distance_yd);
            }
        }
    }
    // Map::SendInitTransports includes elevators across the entire map copy.
    // Only enumerate templates on entry. Spawn/despawn updates maintain the grants.
    if entering {
        use crate::gameobject::game_gameobject_template;
        for template in ctx
            .db
            .game_gameobject_template()
            .by_type()
            .filter(lyracore_shared::constants::go_type::ELEVATOR)
        {
            for object in ctx.db.game_gameobject().by_template_scope().filter((
                template.entry,
                viewer.map_id,
                viewer.instance_id,
            )) {
                if view.world.sees(ctx, &objects::Spot::of(ctx, &object)) {
                    seen.add((GAME_OBJECT, object.guid));
                }
            }
        }
    } else {
        seen.keep_elevators();
    }
    let transports = match partition {
        Some(partition) => partition.transports.clone(),
        None => crate::transport::visible_on(ctx, viewer.map_id, viewer.instance_id),
    };
    for &transport in &*transports {
        seen.add((TRANSPORT, transport));
    }
    #[cfg(feature = "conformance_test_fixture")]
    audit::viewer(ctx, viewer, &view, &existing, &seen.all());
    let clock = passes::now();
    let (gone, new) = seen.ends();
    // The writes then change the held list in place.
    drop(existing);
    write_grants(ctx, viewer.guid, &gone, new);
    // Another pass inside this one can have changed what this one decided.
    if let Some(settled) = settled.filter(|_| around.own.stands && clock == passes::now()) {
        grants::settle(ctx, viewer.guid, Settled { clock, ..settled });
    }
    (step.is_some() && around.own.only_walked).then_some(edge)
}

/// A turn on the spot changes only which veiled units near the viewer it detects. The next step starts
/// from the last whole pass, because this one asks about no other pair.
fn refresh_facing(ctx: &ReducerContext, viewer: &AoiViewer) {
    let Some(view) = Sight::new(ctx, viewer) else {
        return;
    };
    let (eye, body) = (view.eye, &view.viewer);
    // An eye that is not at the stored body can have moved since its last whole pass.
    if (eye.x, eye.y, eye.z) != (body.x, body.y, body.z) {
        return refresh_viewer(ctx, viewer);
    }
    let existing = grants::by_viewer(ctx, viewer.guid);
    let mut seen = Seen::everything(&existing);
    let units = ctx.db.game_world_entity();
    for guid in around::maybe_veiled(ctx, viewer, &view, DETECTION_YD) {
        let Some(unit) = units.guid().find(guid) else {
            continue;
        };
        let subject = Subject::of(&unit);
        if !subject.veiled(ctx) {
            continue;
        }
        let key = (WORLD_ENTITY, guid);
        let at = existing.find(key);
        if view.sees(ctx, &subject, at.is_some(), None) {
            seen.add_at(key, at);
        } else if let Some(at) = at {
            seen.drop_at(at);
        }
    }
    let (gone, new) = seen.ends();
    // The writes then change the held list in place.
    drop(existing);
    write_grants(ctx, viewer.guid, &gone, new);
}

/// Ends the Grants that a pass did not keep, then grants what it found.
fn write_grants(
    ctx: &ReducerContext,
    viewer_guid: u64,
    gone: &[AoiGrant],
    new: BTreeSet<(u8, u64)>,
) {
    for grant in gone {
        grant.delete(ctx);
    }
    crate::native::visibility::out_of_range(ctx, gone);
    // A Passenger's CREATE names its Transport, so the client must already have that Transport.
    let (transports, others): (Vec<_>, Vec<_>) = new
        .into_iter()
        .map(|(layer, id)| new_grant(ctx, viewer_guid, layer, id))
        .partition(|g| g.layer == TRANSPORT || g.elevator);
    for row in transports.into_iter().chain(others) {
        publish_grant(ctx, row, false);
    }
}

fn replace_subject(
    ctx: &ReducerContext,
    layer: u8,
    entity_guid: u64,
    wanted: BTreeSet<u64>,
    newly_added: bool,
) {
    let existing = grants::by_subject(ctx, layer, entity_guid);
    let mut seen = Seen::nothing(&existing);
    wanted.into_iter().for_each(|viewer| seen.add(viewer));
    settle_subject(ctx, layer, entity_guid, seen, newly_added);
}

fn settle_subject(
    ctx: &ReducerContext,
    layer: u8,
    entity_guid: u64,
    seen: Seen<u64>,
    newly_added: bool,
) {
    for grant in seen.gone() {
        revoke(ctx, grant);
    }
    if seen.new.is_empty() {
        return;
    }
    let player = layer == WORLD_ENTITY && lyracore_shared::guid::high(entity_guid) == 0;
    crate::native::visibility::with_shared_creates(ctx, player && seen.new.len() > 1, || {
        for viewer_guid in seen.new {
            grant(ctx, viewer_guid, layer, entity_guid, newly_added);
        }
    });
}

/// Every viewer in the open world of `map_id`, and each of `aboard`, holds the Transport's Grant.
pub(crate) fn transport_moved(
    ctx: &ReducerContext,
    transport_guid: u64,
    map_id: u32,
    aboard: impl IntoIterator<Item = u64>,
) {
    let viewers = ctx.db.game_aoi_viewer();
    let wanted = viewers
        .iter()
        .filter(|viewer| viewer.map_id == map_id && viewer.instance_id == 0)
        .map(|viewer| viewer.guid)
        .chain(
            aboard
                .into_iter()
                .filter(|guid| viewers.guid().find(guid).is_some()),
        )
        .collect();
    replace_subject(ctx, TRANSPORT, transport_guid, wanted, false);
}

pub(crate) fn entity_removed(ctx: &ReducerContext, guid: u64) {
    follow_cameras(ctx, guid, None);
    if ctx
        .db
        .game_aoi_viewer()
        .guid()
        .find(guid)
        .is_some_and(|v| v.focus == focus_guid(guid))
    {
        DynamicObject::delete(ctx, focus_guid(guid));
    }
    AoiViewer::delete(ctx, guid);
    remove_viewer_grants(ctx, guid);
    remove_subject(ctx, WORLD_ENTITY, guid);
}

pub(crate) fn remove_subject(ctx: &ReducerContext, layer: u8, guid: u64) {
    if ctx.db.game_aoi_create_failure().count() != 0 {
        ctx.db.game_aoi_create_failure().guid().delete(guid);
    }
    if layer == WORLD_ENTITY {
        around::untested(guid);
    }
    for grant in &grants::by_subject(ctx, layer, guid).rows {
        if layer == GAME_OBJECT {
            grants::unsettle(grant.viewer_guid);
        }
        revoke(ctx, grant);
    }
}

fn remove_viewer_grants(ctx: &ReducerContext, guid: u64) {
    grants::unsettle(guid);
    let grants = ctx.db.game_aoi_grant();
    let mut rows: Vec<_> = grants.by_viewer().filter(guid).collect();
    // In WASM, a range starts with the rows of this call. In native rules it does not.
    rows.sort_unstable_by_key(|grant| (grant.layer, grant.entity_guid));
    for grant in rows {
        revoke(ctx, &grant);
    }
}

/// Grants `viewer_guid` the subject and relays its CREATE.
fn grant(ctx: &ReducerContext, viewer_guid: u64, layer: u8, entity_guid: u64, newly_added: bool) {
    publish_grant(
        ctx,
        new_grant(ctx, viewer_guid, layer, entity_guid),
        newly_added,
    );
}

fn new_grant(ctx: &ReducerContext, viewer_guid: u64, layer: u8, entity_guid: u64) -> AoiGrant {
    AoiGrant {
        id: 0,
        viewer_guid,
        layer,
        entity_guid,
        chest_active: None,
        elevator: layer == GAME_OBJECT
            && ctx
                .db
                .game_gameobject()
                .guid()
                .find(entity_guid)
                .is_some_and(|go| crate::gameobject::script::is_elevator(ctx, go.template_entry)),
    }
}

fn publish_grant(ctx: &ReducerContext, row: AoiGrant, newly_added: bool) {
    let grant = row.insert(ctx);
    crate::native::visibility::grant_added(ctx, &grant, newly_added)
}

/// Revokes a Grant and relays its DESTROY.
fn revoke(ctx: &ReducerContext, grant: &AoiGrant) {
    grant.delete(ctx);
    crate::native::visibility::grant_removed(ctx, grant);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taxi_sight_checks_the_circle_in_both_directions_and_keeps_distinct_grey_distances() {
        let radii = 0.389 + 0.389;
        for flying in [false, true] {
            let limit = flight_range(flying, false, radii);
            assert!(within_range(60.0, 80.0, limit));
            assert!(!within_range(80.0, 80.0, limit));
            assert!(!within_range(100.0 + radii, 0.0, limit));
        }
        let sight = FlightSight::new(200.0, 0.0, radii, false, false);
        assert!(!sight.crosses(98.0, 0.0));
        assert!(sight.crosses(100.0, 0.0));
        let sight = FlightSight::new(200.0, 0.0, radii, false, true);
        assert!(sight.crosses(98.0, 0.0));
        let sight = FlightSight::new(200.0, 0.0, radii, true, true);
        assert!(!sight.crosses(98.0, 0.0));
        assert!(sight.crosses(89.0, 0.0));
    }
    #[test]
    fn creature_distance_uses_the_map_floor_and_only_extends_that_floor_for_held_grants() {
        assert_eq!(creature_range(509, 100_000, false), 170.);
        assert_eq!(creature_range(509, 100_000, true), 171.);
        assert_eq!(creature_range(1, 200_000, true), 200.);
        assert_eq!(creature_range(0, 400_000, false), 400.);
    }

    #[test]
    fn object_distance_extends_the_map_range_without_extending_its_grey_distance() {
        assert_eq!(object_range(1, 50.0, false), 100.0);
        assert_eq!(object_range(1, 105.0, true), 110.0);
        assert_eq!(object_range(1, 350.0, true), 350.0);
        assert_eq!(object_range(33, 150.0, false), 170.0);
        assert!(in_object_range(150.7, 0.0, 150.0, 0.389));
        assert!(!in_object_range(150.0 + (0.389 + 0.389), 0.0, 150.0, 0.389));
        assert!(!in_object_range(120.0, 100.0, 150.0, 0.389));
    }

    fn viewer() -> AoiViewer {
        AoiViewer {
            guid: 1,
            map_id: 0,
            instance_id: 7,
            cell: grid_cell_id(0, 0),
            is_ghost: false,
            focus: 0,
            remote: false,
        }
    }

    #[test]
    fn far_sight_switches_grids_without_forgetting_the_bound_target() {
        let mut viewer = viewer();
        let body = viewer.cell;
        let remote = grid_cell_id(9, 7);
        viewer.switch_view(42, true, body, remote);
        assert_eq!(viewer.cell, remote);
        viewer.switch_view(42, false, body, remote);
        assert_eq!(viewer.focus, 42);
        assert_eq!(viewer.cell, body);
        viewer.switch_view(viewer.focus, true, body, remote);
        assert_eq!(viewer.cell, remote);
        viewer.switch_view(0, true, body, remote);
        assert!(!viewer.remote);
        assert_eq!(viewer.cell, body);
    }

    #[test]
    fn custom_visibility_keeps_the_map_floor_and_covers_distant_held_targets() {
        for map in [0, 33, 489] {
            assert_eq!(unit_span(map, 1000), sight_span(map));
            let span = unit_span(map, 550_000);
            assert!(span > sight_span(map));
            assert!(span as f32 * GRID_CELL_SIZE >= 550. + AOI_HYSTERESIS_YD + GRID_CELL_SIZE);
        }
    }

    #[test]
    fn candidate_cells_cover_the_map_radius_plus_viewer_jitter() {
        for map in [0, 1, 33, 489] {
            let edge = object_range(map, 0., true) + AOI_HYSTERESIS_YD + 2.;
            assert!((sight_span(map) as f32) * GRID_CELL_SIZE >= edge);
        }
    }

    #[test]
    fn ghost_corpse_range_includes_both_radii_in_three_dimensions() {
        let corpse = [0., 0., 0.];
        assert!(near_ghost_corpse(corpse, [0., 60., 80.], 0.4));
        assert!(near_ghost_corpse(corpse, [100.7, 0., 0.], 0.4));
        assert!(!near_ghost_corpse(corpse, [100.7, 0., 0.], 0.2));
        assert!(!near_ghost_corpse(corpse, [0., 60., 82.], 0.4));
    }

    #[test]
    fn stealth_uses_collision_facing_skill_and_the_level_gap_before_the_cap() {
        let sees = |d, f, l, b| detects_stealth(d, f, l, 30, b, 150, true);
        assert!(sees(1.49, false, 1, 0));
        assert!(!sees(1.5, false, 30, 0));
        assert!(sees(9., true, 30, 0));
        assert!(!sees(9.1, true, 30, 0));
        assert!(sees(10.5, true, 30, 5));
        assert!(!sees(14., true, 33, 0));
        assert!(sees(21., true, 34, 0));
        assert!(sees(21., false, 60, 0));
        assert!(!sees(21.1, false, 60, 0));
        assert!(!sees(30.1, true, 60, 0));
    }

    #[test]
    fn map_circles_reject_square_corners_and_keep_only_the_grey_margin() {
        let sees = |map, held, x, y| within_range(x, y, creature_range(map, 0, held) + 0.8);
        assert!(!sees(0, false, 80., 80.));
        assert!(sees(33, false, 160., 0.));
        assert!(!sees(33, false, 175., 0.));
        assert!(sees(489, false, 175., 0.));
        assert!(!sees(1, false, 101., 0.));
        assert!(sees(1, true, 101., 0.));
        assert!(!sees(1, true, 102., 0.));
        assert!(in_object_range(109., 0., object_range(1, 0., true), 0.4));
    }

    #[test]
    fn a_ghosts_party_check_reuses_active_slots_in_both_directions() {
        let mut sight = GhostSight::default();
        let mut reads = Vec::new();
        let mut group = |guid| {
            reads.push(guid);
            match guid {
                2 | 5 => Some(14),
                7 => Some(9),
                _ => None,
            }
        };
        assert!(sight.together(2, 5, &mut group));
        assert!(sight.together(5, 2, &mut group));
        assert!(!sight.together(2, 7, &mut group));
        assert!(!sight.together(2, 8, &mut group));
        assert!(!sight.together(8, 9, &mut group));
        assert_eq!(reads, [2, 5, 7, 8]);
    }

    #[test]
    fn a_living_game_master_can_see_a_spirit_healer() {
        let ctx = ReducerContext::__dummy();
        let mut healer = crate::helpers::tests::entity(2, 0, 7, 0, 0);
        healer.npc_flags = lyracore_shared::constants::npc_flags::SPIRITHEALER;
        let subject = Subject::of(&healer);
        subject.at.set(Position::stored(&healer)).unwrap();
        subject.veiled.set(false).unwrap();
        let sees = |gm| {
            let mut viewer = crate::helpers::tests::entity(1, 0, 7, 0, 0);
            viewer.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
            Sight {
                gm: OnceCell::from(gm),
                world: ViewerWorld::new(viewer.guid),
                eye: Position::stored(&viewer),
                viewer: viewer.into(),
                from_body: true,
                radius: OBJECT_RADIUS,
            }
            .sees(&ctx, &subject, false, None)
        };
        assert!(!sees(false));
        assert!(sees(true));
    }

    #[test]
    fn an_invisible_trigger_creature_is_concealed_like_a_stealthed_unit() {
        use lyracore_shared::constants::creature_traits::INVISIBLE;
        let mut trigger = crate::helpers::tests::entity(2, 0, 7, 0, 0);
        assert!(!invisible_trigger(&trigger));
        trigger.traits = INVISIBLE;
        assert!(invisible_trigger(&trigger));
    }

    #[test]
    fn column_ranges_hold_exactly_the_cells_of_the_box() {
        for (x, y) in [
            (0, 0),
            (-3, 2),
            (340, 341),
            (i32::MIN, i32::MAX),
            (5, i32::MIN),
        ] {
            let cell = grid_cell_id(x, y);
            let columns: Vec<_> = (x.saturating_sub(4)..=x.saturating_add(4))
                .flat_map(|x| column_ranges(x, y.saturating_sub(4), y.saturating_add(4)))
                .collect();
            let sizes: i64 = columns.iter().map(|c| c.end() - c.start() + 1).sum();
            let held = cells_within(cell, 4)
                .filter(|cell| columns.iter().any(|column| column.contains(cell)))
                .count();
            assert_eq!(held, cells_within(cell, 4).count());
            assert_eq!(held as i64, sizes);
            for near in cells_within(cell, 5) {
                let viewer = AoiViewer {
                    cell: near,
                    ..viewer()
                };
                let inside = columns.iter().any(|column| column.contains(&near));
                assert_eq!(viewer.in_span(cell, 4), inside);
                let (column, _) = grid_cell_of_id(near);
                assert!((grid_cell_id(column, 0)..=grid_cell_id(column, -1)).contains(&near));
            }
        }
    }

    #[test]
    fn extreme_cells_do_not_wrap_into_the_aoi() {
        let mut viewer = viewer();
        viewer.cell = grid_cell_id(i32::MIN, i32::MIN);
        assert!(!cells(viewer.cell).any(|cell| cell == grid_cell_id(i32::MAX, i32::MAX)));
        assert_eq!(cells(viewer.cell).count(), 9);
    }
}
