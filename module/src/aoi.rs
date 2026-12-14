#![expect(clippy::disallowed_fields, reason = "AOI grants from the stored cell")]

use std::collections::{BTreeMap, BTreeSet};

use lyracore_shared::constants::player_flags::GHOST;
use lyracore_shared::spatial::{
    grid_cell_id, grid_cell_of_id, near_cell, AOI_HYSTERESIS_YD, BOX_HALF_SPAN, GRID_CELL_SIZE,
};
use spacetimedb::{table, ReducerContext, Table};

use crate::corpse::{game_corpse, Corpse};
use crate::gameobject::{game_gameobject, game_gameobject_sight, sight, GameObject};
use crate::world::{game_world_entity, WorldEntity};
use crate::{game_dynamic_object, DynamicObject};

pub(crate) const WORLD_ENTITY: u8 = 0;
pub(crate) const GAME_OBJECT: u8 = 1;
pub(crate) const CORPSE: u8 = 2;
pub(crate) const DYNAMIC_OBJECT: u8 = 3;
pub(crate) const TRANSPORT: u8 = 4;
// A cell move removes Grants only beyond one more cell, so a crowd at an AOI edge keeps its objects.
const KEEP_HALF_SPAN: i32 = BOX_HALF_SPAN + 1;

#[table(
    accessor = game_aoi_grant,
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
}

#[derive(Clone, PartialEq, Eq)]
#[table(
    accessor = game_aoi_viewer,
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

crate::outside_table_catalog!(game_aoi_grant, game_aoi_viewer);

crate::character_owned!(delete, fn sweep_delete_game_aoi_grant(ctx, character_guid) {
    remove_viewer_grants(ctx, character_guid);
    remove_subject(ctx, WORLD_ENTITY, character_guid);
});

crate::character_owned!(delete, fn sweep_delete_game_aoi_viewer(ctx, character_guid) {
    ctx.db.game_aoi_viewer().guid().delete(character_guid);
});

// AOI Grants are derived from the live entities in their Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_aoi_grant());
crate::character_owned!(not_transported, fn sweep_transfer_game_aoi_viewer());

/// What keeps a unit out of a viewer's sight.
#[derive(Clone, Copy, Default)]
pub(crate) struct Concealment {
    stealthed: bool,
    from_living: bool,
}

impl Concealment {
    pub(crate) fn of(ctx: &ReducerContext, entity: &WorldEntity) -> Self {
        Self {
            stealthed: hidden_from_viewers(ctx, entity)
                || crate::spell::is_stealthed(ctx, entity.guid),
            // vmangos `Unit::IsVisibleForOrDetect`: a dead unit is hidden from nobody this way.
            from_living: !entity.dead && crate::npc_interaction::invisible_to_living(ctx, entity),
        }
    }
}

/// Script and GM visibility overrides apply independently of aura detection.
pub(crate) fn hidden_from_viewers(ctx: &ReducerContext, entity: &WorldEntity) -> bool {
    crate::encounter::blackrock_depths::arena::hidden(ctx, entity)
        || crate::creatures::regional_ai::hidden(entity)
        || crate::creatures::aq_actors::hidden(ctx, entity)
        || crate::encounter::dungeons::scholomance::hidden(entity)
        || crate::gameobject::endurance::hidden(entity)
        || crate::creatures::malfurion::hidden(ctx, entity)
        || crate::creatures::renataki::hidden(entity)
        || crate::creatures::stratholme_named::anastari::hidden(entity)
        || crate::creatures::spirit_shade::hidden(ctx, entity)
        || crate::creatures::blackwing::victor::hidden(ctx, entity)
        || crate::creatures::viscidus::hidden(ctx, entity)
        || crate::creatures::ouro::hidden(ctx, entity)
        || crate::areatrigger::named::timed::hidden_murkdeep(entity)
        || invisible_trigger(entity)
}

/// vmangos `Creature::IsVisibleInGridForPlayer`: a CREATURE_FLAG_EXTRA_INVISIBLE creature is
/// shown to no Character.
fn invisible_trigger(entity: &WorldEntity) -> bool {
    !entity.is_player() && entity.has_trait(lyracore_shared::constants::creature_traits::INVISIBLE)
}

impl AoiViewer {
    pub(crate) fn of(ctx: &ReducerContext, entity: &WorldEntity) -> Self {
        Self {
            guid: entity.guid,
            map_id: entity.map_id,
            instance_id: entity.instance_id,
            cell: crate::native::charm::possession_cell(ctx, entity)
                .or_else(|| crate::spell::ground_area::focus_cell(ctx, entity))
                .unwrap_or(entity.cell),
            focus: 0,
            remote: false,
            is_ghost: entity.player_flags & GHOST != 0,
        }
    }

    pub(crate) fn sees_entity(
        &self,
        ctx: &ReducerContext,
        entity: &WorldEntity,
        concealment: Concealment,
    ) -> bool {
        if entity.visibility_milliyards != 0
            || entity.has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
        {
            let Some(viewer) = ctx.db.game_world_entity().guid().find(self.guid) else {
                return false;
            };
            return sees_special_creature(ctx, &viewer, entity, concealment);
        }
        if !self.in_sight(entity, concealment) {
            return false;
        }
        if self.guid == entity.guid || !entity.is_player() {
            return true;
        }
        let Some(viewer) = ctx.db.game_world_entity().guid().find(self.guid) else {
            return false;
        };
        if viewer.is_flying() || entity.is_flying() {
            let held = player_grant(ctx, self.guid, entity.guid).is_some();
            let limit = flight_range(viewer.is_flying(), held, player_radii(ctx, &viewer, entity));
            if !within_flight_range(viewer.x - entity.x, viewer.y - entity.y, limit) {
                return false;
            }
        }
        self.detects(ctx, entity)
    }

    fn detects(&self, ctx: &ReducerContext, entity: &WorldEntity) -> bool {
        if entity.gm_invisible && self.guid != entity.guid {
            let Some(viewer) = crate::helpers::character_by_guid(ctx, self.guid) else {
                return false;
            };
            let rank = crate::auth::gm_level(ctx, viewer.account_id);
            return rank > 0 && rank >= crate::auth::gm_level(ctx, entity.account_id);
        }
        let released = entity.player_flags & GHOST != 0;
        if !self.is_ghost && !released {
            return true;
        }
        if crate::group::same_group(ctx, self.guid, entity.guid) {
            return true;
        }
        let rank = |guid| {
            crate::helpers::character_by_guid(ctx, guid).map_or(0, |character| {
                crate::auth::gm_level(ctx, character.account_id)
            })
        };
        let viewer_rank = rank(self.guid);
        if viewer_rank > 0 && viewer_rank >= rank(entity.guid) {
            return true;
        }
        if !self.is_ghost {
            return false;
        }
        if released {
            return ctx
                .db
                .game_world_entity()
                .guid()
                .find(self.guid)
                .is_some_and(|viewer| {
                    matches!(
                        crate::combat::relation(ctx, entity, &viewer),
                        crate::combat::Relation::Friendly
                    )
                });
        }
        !entity.dead
            && ctx
                .db
                .game_corpse()
                .guid()
                .find(crate::corpse::corpse_guid_for(self.guid))
                .is_some_and(|corpse| {
                    !corpse.is_bones
                        && corpse.map_id == entity.map_id
                        && corpse.instance_id == entity.instance_id
                        && near_ghost_corpse(
                            [corpse.x, corpse.y, corpse.z],
                            [entity.x, entity.y, entity.z],
                        )
                })
    }

    fn in_sight(&self, entity: &WorldEntity, concealment: Concealment) -> bool {
        self.contains(entity.map_id, entity.instance_id, entity.cell)
            && (self.guid == entity.guid || self.can_see(concealment))
    }

    fn can_see(&self, concealment: Concealment) -> bool {
        !concealment.stealthed && (self.is_ghost || !concealment.from_living)
    }

    fn contains(&self, map_id: u32, instance_id: u64, cell: i64) -> bool {
        self.within(map_id, instance_id, cell, BOX_HALF_SPAN)
    }

    fn keeps(&self, map_id: u32, instance_id: u64, cell: i64) -> bool {
        self.within(map_id, instance_id, cell, KEEP_HALF_SPAN)
    }

    fn within(&self, map_id: u32, instance_id: u64, cell: i64, span: i32) -> bool {
        let (x, y) = grid_cell_of_id(self.cell);
        let (other_x, other_y) = grid_cell_of_id(cell);
        self.map_id == map_id
            && self.instance_id == instance_id
            && x.abs_diff(other_x) <= span as u32
            && y.abs_diff(other_y) <= span as u32
    }
}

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

fn within_flight_range(dx: f32, dy: f32, limit: f32) -> bool {
    dx * dx + dy * dy < limit * limit
}

fn player_radii(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    use crate::combat::reach::bounding_radius;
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
        within_flight_range(x - self.x, y - self.y, self.limit) != self.held
    }
}

/// The sight boundary can fall inside a cell. Reconcile both directions and give
/// the route clock the next boundaries, so it can skip ticks between crossings.
pub(crate) fn flight_sight(
    ctx: &ReducerContext,
    flyer: &WorldEntity,
    passenger: Option<&AoiViewer>,
) -> Option<Vec<FlightSight>> {
    let viewers = ctx.db.game_aoi_viewer();
    let mut boundaries = Vec::new();
    if viewers.count() <= u64::from(passenger.is_some()) {
        return Some(boundaries);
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
                let inside = within_flight_range(dx, dy, range);
                match (existing, inside) {
                    (Some(row), false) => revoke(ctx, &row),
                    (None, true) => {
                        if !viewer.can_see(Concealment::of(ctx, subject))
                            || !viewer.detects(ctx, subject)
                        {
                            return true;
                        }
                        if !grant(ctx, viewer.guid, WORLD_ENTITY, subject.guid, false) {
                            return false;
                        }
                    }
                    _ => {}
                }
                boundaries.push(FlightSight::new(peer.x, peer.y, radii, flying, inside));
                true
            };
            // A failed CREATE disconnects its viewer.
            if !reconcile(&observer, flyer, peer.is_flying()) {
                continue;
            }
            if passenger.is_some_and(|viewer| !reconcile(viewer, &peer, true)) {
                return None;
            }
        }
    }
    Some(boundaries)
}

fn near_ghost_corpse(corpse: [f32; 3], subject: [f32; 3]) -> bool {
    corpse
        .into_iter()
        .zip(subject)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f32>()
        < 100.0 * 100.0
}

// A living player can cross the corpse radius without changing cells. Avoid
// scanning unrelated viewers in the usual case where nobody has released.
fn refresh_ghost_audience(ctx: &ReducerContext, entity: &WorldEntity) {
    let viewers = ctx.db.game_aoi_viewer();
    let ghosts = viewers.by_ghost();
    let key = (entity.map_id, entity.instance_id, true);
    let mut concealment = None;
    for viewer in ghosts.filter(key) {
        if !viewer.contains(entity.map_id, entity.instance_id, entity.cell) {
            continue;
        }
        let existing = ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter((viewer.guid, WORLD_ENTITY, entity.guid))
            .next();
        let hidden = *concealment.get_or_insert_with(|| Concealment::of(ctx, entity));
        match (existing, viewer.sees_entity(ctx, entity, hidden)) {
            (Some(row), false) => revoke(ctx, &row),
            (None, true) => {
                grant(ctx, viewer.guid, WORLD_ENTITY, entity.guid, false);
            }
            _ => {}
        }
    }
}

pub(crate) fn party_visibility_changed(ctx: &ReducerContext, guid: u64) {
    crate::native::object::refresh_quest_chests(ctx, guid);
    if let Some(viewer) = ctx
        .db
        .game_aoi_viewer()
        .guid()
        .find(guid)
        .filter(|v| v.is_ghost)
    {
        refresh_viewer(ctx, &viewer);
        refresh_entity(ctx, guid);
    }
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

fn viewpoint(ctx: &ReducerContext, body: &WorldEntity, focus: u64) -> Option<i64> {
    if focus == 0 {
        return Some(body.cell);
    }
    if focus == focus_guid(body.guid) {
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
    ctx.db.game_aoi_viewer().guid().update(viewer.clone());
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
        ctx.db.game_aoi_viewer().guid().update(next.clone());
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
        if viewer.remote && viewer.cell != unit.cell {
            viewer.switch_view(target, true, unit.cell, unit.cell);
            viewers.guid().update(viewer.clone());
            refresh_viewer(ctx, &viewer);
        }
    }
}

pub(crate) fn entity_changed(
    ctx: &ReducerContext,
    old: Option<&WorldEntity>,
    entity: &WorldEntity,
) {
    if entity.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED != 0
        && old.is_none_or(|before| {
            (before.map_id, before.instance_id, before.cell)
                != (entity.map_id, entity.instance_id, entity.cell)
        })
    {
        if let Some(charm) =
            crate::spell::charm::held(ctx, entity.guid).filter(|charm| !charm.camera_reset)
        {
            refresh_camera(ctx, charm.charmer_guid);
        }
    }
    let viewers = ctx.db.game_aoi_viewer();
    if let Some(previous) = viewers.guid().find(entity.guid) {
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
            let moved = AoiViewer {
                cell: viewer.cell,
                ..previous.clone()
            };
            let jitter = !viewer.remote
                && moved == viewer
                && near_cell(previous.cell, entity.x, entity.y, AOI_HYSTERESIS_YD);
            if old.is_some_and(|old| old.is_flying() && !entity.is_flying()) {
                viewers.guid().update(viewer.clone());
                refresh_viewer(ctx, &viewer);
            } else if previous != viewer && !jitter {
                viewers.guid().update(viewer.clone());
                if moved == viewer && !viewer.remote {
                    shift_viewer(ctx, &previous, &viewer);
                } else {
                    refresh_viewer(ctx, &viewer);
                }
            }
            if moved == viewer && old.is_none_or(|o| (o.x, o.y) != (entity.x, entity.y)) {
                refresh_distant_objects(ctx, entity);
                refresh_distant_creatures(ctx, entity, old);
            }
        } else {
            viewers.guid().delete(entity.guid);
            remove_viewer_grants(ctx, entity.guid);
        }
    }
    if old.is_some_and(|old| {
        (old.cell, old.map_id, old.instance_id) != (entity.cell, entity.map_id, entity.instance_id)
    }) {
        follow_cameras(ctx, entity.guid, Some(entity));
    }
    match old {
        Some(old)
            if old.map_id == entity.map_id
                && old.instance_id == entity.instance_id
                && (!old.is_flying() || entity.is_flying())
                && old.npc_flags == entity.npc_flags
                && old.visibility_milliyards == entity.visibility_milliyards
                && (entity.visibility_milliyards == 0
                    || (old.x, old.y) == (entity.x, entity.y))
                && (old.traits ^ entity.traits)
                    & (lyracore_shared::constants::creature_traits::FRIENDLY_ONLY
                        | lyracore_shared::constants::creature_traits::INVISIBLE)
                    == 0
                && (!entity
                    .has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
                    || old.faction_template == entity.faction_template)
                && (old.player_flags ^ entity.player_flags) & GHOST == 0
                && (!entity.is_player() || old.dead == entity.dead) =>
        {
            if old.cell != entity.cell {
                shift_subject(ctx, old.cell, entity);
            }
            if entity.is_player()
                && !entity.dead
                && (old.x, old.y, old.z) != (entity.x, entity.y, entity.z)
            {
                refresh_ghost_audience(ctx, entity);
            }
        }
        _ => refresh_entity_with_freshness(ctx, entity.guid, old.is_none() && !entity.is_player()),
    }
}

/// A cell move adds the Grants of viewers that enter the entity's reach and removes those beyond
/// its keep.
fn shift_subject(ctx: &ReducerContext, from: i64, entity: &WorldEntity) {
    if ctx.db.game_aoi_viewer().count() == 0 {
        return;
    }
    let reach = |cell| AoiViewer {
        guid: entity.guid,
        map_id: entity.map_id,
        instance_id: entity.instance_id,
        cell,
        is_ghost: false,
        focus: 0,
        remote: false,
    };
    let (before, after) = (reach(from), reach(entity.cell));
    let (map_id, instance_id) = (entity.map_id, entity.instance_id);
    let grants = ctx.db.game_aoi_grant();
    let find = |viewer: u64| {
        grants
            .by_viewer()
            .filter((viewer, WORLD_ENTITY, entity.guid))
            .next()
    };
    for cell in
        cells_within(from, KEEP_HALF_SPAN).filter(|&cell| !after.keeps(map_id, instance_id, cell))
    {
        for viewer in ctx
            .db
            .game_aoi_viewer()
            .by_cell()
            .filter((map_id, instance_id, cell))
        {
            if viewer.guid == entity.guid {
                continue;
            }
            if let Some(grant) = find(viewer.guid) {
                revoke(ctx, &grant);
            }
        }
    }
    let concealment = Concealment::of(ctx, entity);
    crate::native::visibility::with_shared_creates(|| {
        for cell in cells(entity.cell).filter(|&cell| !before.contains(map_id, instance_id, cell)) {
            for viewer in ctx
                .db
                .game_aoi_viewer()
                .by_cell()
                .filter((map_id, instance_id, cell))
            {
                if viewer.sees_entity(ctx, entity, concealment)
                    && find(viewer.guid).is_none()
                    && !grant(ctx, viewer.guid, WORLD_ENTITY, entity.guid, false)
                    && !subject_exists(ctx, WORLD_ENTITY, entity.guid)
                {
                    return;
                }
            }
        }
    });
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
    let viewers = ctx.db.game_aoi_viewer();
    if viewers.guid().find(guid).is_some() {
        viewers.guid().update(viewer.clone());
    } else {
        viewers.insert(viewer.clone());
    }
    refresh_viewer(ctx, &viewer);
    Ok(())
}

pub(crate) fn refresh_entity(ctx: &ReducerContext, guid: u64) {
    refresh_entity_with_freshness(ctx, guid, false);
}

pub(crate) fn refresh_entity_with_freshness(ctx: &ReducerContext, guid: u64, newly_added: bool) {
    if ctx.db.game_aoi_viewer().count() == 0 {
        return;
    }
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        remove_subject(ctx, WORLD_ENTITY, guid);
        return;
    };
    let concealment = Concealment::of(ctx, &entity);
    if entity.visibility_milliyards != 0 {
        let wanted = [false, true]
            .into_iter()
            .flat_map(|ghost| {
                ctx.db.game_aoi_viewer().by_ghost().filter((
                    entity.map_id,
                    entity.instance_id,
                    ghost,
                ))
            })
            .filter(|viewer| viewer.sees_entity(ctx, &entity, concealment))
            .map(|viewer| viewer.guid)
            .collect();
        replace_subject(ctx, WORLD_ENTITY, guid, wanted, newly_added);
        return;
    }
    let mut wanted: BTreeSet<_> =
        nearby_viewers(ctx, entity.map_id, entity.instance_id, entity.cell)
            .filter(|viewer| viewer.sees_entity(ctx, &entity, concealment))
            .map(|viewer| viewer.guid)
            .collect();
    if entity.is_player() && ctx.db.game_aoi_viewer().guid().find(entity.guid).is_some() {
        wanted.insert(entity.guid);
    }
    replace_subject(ctx, WORLD_ENTITY, guid, wanted, newly_added);
}

// WorldObject::IsVisibleForInState uses the larger of the modifier and
// the map range. Only the latter gets the held unit's one-yard margin.
fn creature_range(map: u32, milliyards: u32, held: bool) -> f32 {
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

fn sees_special_creature(
    ctx: &ReducerContext,
    viewer: &WorldEntity,
    creature: &WorldEntity,
    concealment: Concealment,
) -> bool {
    if viewer.map_id != creature.map_id
        || viewer.instance_id != creature.instance_id
        || concealment.stealthed
        || (concealment.from_living && viewer.player_flags & GHOST == 0)
    {
        return false;
    }
    if creature.has_trait(lyracore_shared::constants::creature_traits::FRIENDLY_ONLY)
        && crate::combat::relation(ctx, creature, viewer) != crate::combat::Relation::Friendly
    {
        return false;
    }
    if creature.visibility_milliyards == 0 {
        return AoiViewer::of(ctx, viewer).contains(
            creature.map_id,
            creature.instance_id,
            creature.cell,
        );
    }
    let held = ctx
        .db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer.guid, WORLD_ENTITY, creature.guid))
        .next()
        .is_some();
    let distance = creature_range(creature.map_id, creature.visibility_milliyards, held);
    let range = distance
        + crate::combat::reach::bounding_radius(ctx, viewer)
        + crate::combat::reach::bounding_radius(ctx, creature);
    (viewer.x - creature.x).powi(2) + (viewer.y - creature.y).powi(2) < range * range
}

fn distant_creatures<'a>(
    ctx: &'a ReducerContext,
    viewer: &'a WorldEntity,
    previous: Option<&'a WorldEntity>,
) -> impl Iterator<Item = (u64, bool)> + 'a {
    ctx.db
        .game_world_entity()
        .by_visibility()
        .filter((viewer.map_id, viewer.instance_id, 1u32..))
        .filter_map(move |creature| {
            let limit = creature_range(creature.map_id, creature.visibility_milliyards, true)
                + GRID_CELL_SIZE;
            // A move can change only grants near one of its two endpoints.
            let near =
                |at: &WorldEntity| (at.x - creature.x).abs().max((at.y - creature.y).abs()) < limit;
            if !near(viewer) {
                return previous.is_some_and(near).then_some((creature.guid, false));
            }
            Some((
                creature.guid,
                sees_special_creature(ctx, viewer, &creature, Concealment::of(ctx, &creature)),
            ))
        })
}

fn refresh_distant_creatures(
    ctx: &ReducerContext,
    viewer: &WorldEntity,
    previous: Option<&WorldEntity>,
) {
    for (guid, visible) in distant_creatures(ctx, viewer, previous) {
        let existing = ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter((viewer.guid, WORLD_ENTITY, guid))
            .next();
        match (existing, visible) {
            (Some(row), false) => revoke(ctx, &row),
            (None, true) => {
                if !grant(ctx, viewer.guid, WORLD_ENTITY, guid, false) {
                    return;
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn gameobject_changed(ctx: &ReducerContext, object: &GameObject, newly_added: bool) {
    if ctx.db.game_aoi_viewer().count() == 0 {
        return;
    }
    let distance = sight(ctx, object).map(|s| s.distance_yd);
    let span = distance.map_or(BOX_HALF_SPAN, |yd| {
        // Include the grey distance, both radii and cell hysteresis.
        ((object_range(object.map_id, yd, true) + AOI_HYSTERESIS_YD) / GRID_CELL_SIZE).ceil() as i32
            + 1
    });
    let wanted = cells_within(object.cell, span)
        .flat_map(|cell| {
            ctx.db
                .game_aoi_viewer()
                .by_cell()
                .filter((object.map_id, object.instance_id, cell))
        })
        .filter(|viewer| {
            if let Some(yd) = distance {
                return ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(viewer.guid)
                    .is_some_and(|unit| sees_distant(ctx, &unit, object, yd));
            }
            sees_object(ctx, viewer.guid, object)
        })
        .map(|viewer| viewer.guid)
        .collect();
    replace_subject(ctx, GAME_OBJECT, object.guid, wanted, newly_added);
}

fn sees_object(ctx: &ReducerContext, viewer: u64, object: &GameObject) -> bool {
    !object.despawned
        && crate::gameobject::script::visible_in_world(ctx, viewer, object.guid)
        && crate::hunter_trap::shows_to(ctx, object, viewer)
}

// GameObject::IsVisibleForInState takes the larger of the map distance (including
// the 10-yard grey distance for a held grant) and the spawn's visibility_mod.
fn object_range(map_id: u32, modifier: f32, held: bool) -> f32 {
    let base = map_visibility(map_id);
    modifier.max(if held { base + 10.0 } else { base })
}

fn in_object_range(dx: f32, dy: f32, distance: f32, radius: f32) -> bool {
    let limit = distance + (0.389 + radius);
    dx * dx + dy * dy < limit * limit
}

fn sees_distant(ctx: &ReducerContext, viewer: &WorldEntity, object: &GameObject, yd: f32) -> bool {
    let held = yd < object_range(object.map_id, yd, true)
        && object_grant(ctx, viewer.guid, object.guid).is_some();
    let range = object_range(object.map_id, yd, held);
    let (dx, dy) = (viewer.x - object.x, viewer.y - object.y);
    // Skip display lookups for distant viewers, allowing a full extra cell for both radii.
    dx.abs().max(dy.abs()) < range + GRID_CELL_SIZE
        && in_object_range(
            dx,
            dy,
            range,
            crate::combat::reach::bounding_radius(ctx, viewer),
        )
        && sees_object(ctx, viewer.guid, object)
}

fn object_grant(ctx: &ReducerContext, viewer: u64, guid: u64) -> Option<AoiGrant> {
    ctx.db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, GAME_OBJECT, guid))
        .next()
}

fn reconcile_object(ctx: &ReducerContext, viewer: u64, guid: u64, visible: bool) -> bool {
    match (object_grant(ctx, viewer, guid), visible) {
        (Some(held), false) => revoke(ctx, &held),
        (None, true) => return grant(ctx, viewer, GAME_OBJECT, guid, false),
        _ => {}
    }
    true
}

// Only placements with a distance override take this path, including when a
// viewer crosses the radius without changing cells.
fn distant_objects<'a>(
    ctx: &'a ReducerContext,
    viewer: &'a WorldEntity,
) -> impl Iterator<Item = (u64, bool)> + 'a {
    ctx.db
        .game_gameobject_sight()
        .by_map()
        .filter(viewer.map_id)
        .filter_map(move |row| {
            let object = row.object(ctx, viewer.instance_id)?;
            Some((
                object.guid,
                sees_distant(ctx, viewer, &object, row.distance_yd),
            ))
        })
}

fn refresh_distant_objects(ctx: &ReducerContext, viewer: &WorldEntity) {
    for (guid, visible) in distant_objects(ctx, viewer) {
        if !reconcile_object(ctx, viewer.guid, guid, visible) {
            return;
        }
    }
}

pub(crate) fn object_reaction_changed(ctx: &ReducerContext, guid: u64) {
    let Some(viewer) = ctx.db.game_aoi_viewer().guid().find(guid) else {
        return;
    };
    for cell in cells_within(viewer.cell, KEEP_HALF_SPAN) {
        let key = (viewer.map_id, viewer.instance_id, cell);
        for object in ctx.db.game_gameobject().by_cell().filter(key) {
            if sight(ctx, &object).is_none()
                && (viewer.contains(object.map_id, object.instance_id, cell)
                    || object_grant(ctx, guid, object.guid).is_some())
                && !reconcile_object(ctx, guid, object.guid, sees_object(ctx, guid, &object))
            {
                return;
            }
        }
    }
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        refresh_distant_objects(ctx, &unit);
    }
}

pub(crate) fn corpse_changed(ctx: &ReducerContext, corpse: &Corpse, newly_added: bool) {
    let wanted = nearby_viewers(ctx, corpse.map_id, corpse.instance_id, corpse.cell)
        .map(|viewer| viewer.guid)
        .collect();
    replace_subject(ctx, CORPSE, corpse.guid, wanted, newly_added);
}

pub(crate) fn dynamic_object_changed(
    ctx: &ReducerContext,
    object: &DynamicObject,
    newly_added: bool,
) {
    let wanted = nearby_viewers(ctx, object.map_id, object.instance_id, object.cell)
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

/// The Grant subjects in one cell of `viewer`'s map; `all` skips the visibility test.
fn subjects_in(ctx: &ReducerContext, viewer: &AoiViewer, cell: i64, all: bool) -> Vec<(u8, u64)> {
    let key = (viewer.map_id, viewer.instance_id, cell);
    let entities = ctx.db.game_world_entity().by_cell().filter(key);
    let entities = entities
        .filter(|entity| entity.visibility_milliyards == 0)
        .filter(|entity| all || viewer.sees_entity(ctx, entity, Concealment::of(ctx, entity)))
        .map(|entity| (WORLD_ENTITY, entity.guid));
    let objects = ctx
        .db
        .game_gameobject()
        .by_cell()
        .filter(key)
        .filter(|object| {
            sight(ctx, object).is_none() && (all || sees_object(ctx, viewer.guid, object))
        });
    let corpses = ctx.db.game_corpse().by_cell().filter(key);
    let dynamic = ctx.db.game_dynamic_object().by_cell().filter(key);
    entities
        .chain(objects.map(|object| (GAME_OBJECT, object.guid)))
        .chain(corpses.map(|corpse| (CORPSE, corpse.guid)))
        .chain(dynamic.map(|object| (DYNAMIC_OBJECT, object.guid)))
        .collect()
}

/// A cell move adds the subjects that enter the AOI and removes those beyond its keep.
fn shift_viewer(ctx: &ReducerContext, from: &AoiViewer, to: &AoiViewer) {
    let grants = ctx.db.game_aoi_grant();
    let find = |layer: u8, guid: u64| grants.by_viewer().filter((to.guid, layer, guid)).next();
    let gone = |&cell: &i64| !to.keeps(to.map_id, to.instance_id, cell);
    for cell in cells_within(from.cell, KEEP_HALF_SPAN).filter(gone) {
        for (layer, guid) in subjects_in(ctx, from, cell, true) {
            if let Some(grant) = find(layer, guid) {
                revoke(ctx, &grant);
            }
        }
    }
    for cell in cells(to.cell).filter(|&cell| !from.contains(from.map_id, from.instance_id, cell)) {
        for (layer, entity_guid) in subjects_in(ctx, to, cell, false) {
            if find(layer, entity_guid).is_none() {
                grant(ctx, to.guid, layer, entity_guid, false);
            }
        }
    }
}

fn refresh_viewer(ctx: &ReducerContext, viewer: &AoiViewer) {
    let mut wanted: BTreeSet<_> = cells(viewer.cell)
        .flat_map(|cell| subjects_in(ctx, viewer, cell, false))
        .collect();
    if let Some(unit) = ctx.db.game_world_entity().guid().find(viewer.guid) {
        for (guid, visible) in distant_creatures(ctx, &unit, None) {
            if visible {
                wanted.insert((WORLD_ENTITY, guid));
            }
        }
        wanted.insert((WORLD_ENTITY, viewer.guid));
        for (guid, visible) in distant_objects(ctx, &unit) {
            if visible {
                wanted.insert((GAME_OBJECT, guid));
            }
        }
    }
    for transport in crate::transport::visible_on(ctx, viewer.map_id, viewer.instance_id) {
        wanted.insert((TRANSPORT, transport));
    }
    let grants = ctx.db.game_aoi_grant();
    let existing: BTreeMap<_, _> = grants
        .by_viewer()
        .filter(viewer.guid)
        .map(|grant| ((grant.layer, grant.entity_guid), grant))
        .collect();
    for (subject, grant) in existing {
        if !wanted.remove(&subject) {
            revoke(ctx, &grant);
        }
    }
    // A Passenger's CREATE names its Transport, so the client must already have that Transport.
    let (transports, others): (Vec<_>, Vec<_>) = wanted
        .into_iter()
        .partition(|(layer, _)| *layer == TRANSPORT);
    for (layer, entity_guid) in transports.into_iter().chain(others) {
        grant(ctx, viewer.guid, layer, entity_guid, false);
    }
}

fn replace_subject(
    ctx: &ReducerContext,
    layer: u8,
    entity_guid: u64,
    mut wanted: BTreeSet<u64>,
    newly_added: bool,
) {
    let grants = ctx.db.game_aoi_grant();
    let existing: Vec<_> = grants.by_subject().filter((layer, entity_guid)).collect();
    for grant in existing {
        if !wanted.remove(&grant.viewer_guid) {
            revoke(ctx, &grant);
        }
    }
    crate::native::visibility::with_shared_creates(|| {
        for viewer_guid in wanted {
            if !grant(ctx, viewer_guid, layer, entity_guid, newly_added)
                && !subject_exists(ctx, layer, entity_guid)
            {
                break;
            }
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
    ctx.db.game_aoi_viewer().guid().delete(guid);
    remove_viewer_grants(ctx, guid);
    remove_subject(ctx, WORLD_ENTITY, guid);
}

pub(crate) fn remove_subject(ctx: &ReducerContext, layer: u8, guid: u64) {
    let grants = ctx.db.game_aoi_grant();
    let rows: Vec<_> = grants.by_subject().filter((layer, guid)).collect();
    for grant in rows {
        revoke(ctx, &grant);
    }
}

fn remove_viewer_grants(ctx: &ReducerContext, guid: u64) {
    let grants = ctx.db.game_aoi_grant();
    let rows: Vec<_> = grants.by_viewer().filter(guid).collect();
    for grant in rows {
        revoke(ctx, &grant);
    }
}

/// Grants `viewer_guid` the subject and relays its CREATE; false when that CREATE failed.
fn grant(
    ctx: &ReducerContext,
    viewer_guid: u64,
    layer: u8,
    entity_guid: u64,
    newly_added: bool,
) -> bool {
    let grant = ctx.db.game_aoi_grant().insert(AoiGrant {
        id: 0,
        viewer_guid,
        layer,
        entity_guid,
        chest_active: None,
    });
    crate::native::visibility::grant_added(ctx, &grant, newly_added)
}

/// A failed CREATE logs its viewer out, and that Logout can remove the subject, such as its pet.
fn subject_exists(ctx: &ReducerContext, layer: u8, guid: u64) -> bool {
    match layer {
        WORLD_ENTITY => ctx.db.game_world_entity().guid().find(guid).is_some(),
        GAME_OBJECT => ctx.db.game_gameobject().guid().find(guid).is_some(),
        CORPSE => ctx.db.game_corpse().guid().find(guid).is_some(),
        DYNAMIC_OBJECT => ctx.db.game_dynamic_object().guid().find(guid).is_some(),
        _ => crate::transport::find(ctx, guid).is_some(),
    }
}

/// Revokes a Grant and relays its DESTROY.
fn revoke(ctx: &ReducerContext, grant: &AoiGrant) {
    ctx.db.game_aoi_grant().id().delete(grant.id);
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
            assert!(within_flight_range(60.0, 80.0, limit));
            assert!(!within_flight_range(80.0, 80.0, limit));
            assert!(!within_flight_range(100.0 + radii, 0.0, limit));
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
        assert!(viewer.contains(0, 7, remote));
        assert!(!viewer.contains(0, 7, body));
        viewer.switch_view(42, false, body, remote);
        assert_eq!(viewer.focus, 42);
        assert!(viewer.contains(0, 7, body));
        assert!(!viewer.contains(0, 7, remote));
        viewer.switch_view(viewer.focus, true, body, remote);
        assert!(viewer.contains(0, 7, remote));
        viewer.switch_view(0, true, body, remote);
        assert!(!viewer.remote);
        assert_eq!(viewer.cell, body);
    }

    #[test]
    fn aoi_includes_the_boundary_and_excludes_other_maps_and_instances() {
        let viewer = viewer();
        assert!(viewer.contains(0, 7, grid_cell_id(-2, 2)));
        assert!(!viewer.contains(0, 7, grid_cell_id(3, 0)));
        assert!(!viewer.contains(1, 7, grid_cell_id(0, 0)));
        assert!(!viewer.contains(0, 8, grid_cell_id(0, 0)));
    }

    #[test]
    fn ghosts_see_living_players_within_a_hundred_yards_of_the_corpse_in_three_dimensions() {
        let corpse = [20.0, 30.0, 40.0];
        assert!(near_ghost_corpse(corpse, [20.0, 90.0, 119.9]));
        assert!(!near_ghost_corpse(corpse, [20.0, 90.0, 120.0]));
        assert!(!near_ghost_corpse(corpse, [121.0, 30.0, 40.0]));
    }

    #[test]
    fn a_unit_hidden_from_the_living_requires_a_ghost_and_stealth_hides_peers() {
        let mut viewer = viewer();
        let mut entity = crate::helpers::tests::entity(2, 0, 0, 0, 0);
        entity.instance_id = 7;
        let hidden = Concealment {
            from_living: true,
            ..Default::default()
        };
        let stealthed = Concealment {
            stealthed: true,
            ..Default::default()
        };
        assert!(!viewer.in_sight(&entity, hidden));
        viewer.is_ghost = true;
        assert!(viewer.in_sight(&entity, hidden));
        assert!(!viewer.in_sight(&entity, stealthed));
        entity.guid = viewer.guid;
        assert!(viewer.in_sight(&entity, stealthed));
    }

    #[test]
    fn an_invisible_trigger_creature_is_concealed_like_a_stealthed_unit() {
        use lyracore_shared::constants::creature_traits::INVISIBLE;
        let mut trigger = crate::helpers::tests::entity(2, 0, 7, 0, 0);
        assert!(!invisible_trigger(&trigger));
        trigger.traits = INVISIBLE;
        assert!(invisible_trigger(&trigger));
        let concealment = Concealment {
            stealthed: invisible_trigger(&trigger),
            ..Default::default()
        };
        assert!(!viewer().in_sight(&trigger, concealment));
    }

    #[test]
    fn a_cell_move_keeps_grants_one_cell_beyond_the_aoi() {
        let viewer = viewer();
        assert!(!viewer.contains(0, 7, grid_cell_id(3, -3)));
        assert!(viewer.keeps(0, 7, grid_cell_id(3, -3)));
        assert!(!viewer.keeps(0, 7, grid_cell_id(4, 0)));
        assert!(!viewer.keeps(1, 7, grid_cell_id(0, 0)));
        assert_eq!(cells_within(viewer.cell, KEEP_HALF_SPAN).count(), 49);
    }

    #[test]
    fn extreme_cells_do_not_wrap_into_the_aoi() {
        let mut viewer = viewer();
        viewer.cell = grid_cell_id(i32::MIN, i32::MIN);
        assert!(!viewer.contains(0, 7, grid_cell_id(i32::MAX, i32::MAX)));
        assert_eq!(cells(viewer.cell).count(), 9);
    }
}
