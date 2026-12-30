//! The pass of a Character that walks: what it comes to see, and who comes to see it, in one scan.
//! [`super::entity_changed`] gives the same Grants in every other case.

use super::*;
use crate::compact::scan;

/// With more eyes away from their bodies, a step costs more than the other rules.
const MOST_OTHER_EYES: usize = 16;

/// All Grants that a step changes, known before the first write.
pub(crate) struct Walk {
    /// Its row has to change.
    viewer: Option<AoiViewer>,
    settled: Settled,
    gone: Vec<AoiGrant>,
    new: BTreeSet<(u8, u64)>,
    lost_by: Vec<AoiGrant>,
    seen_by: Vec<u64>,
    relocated: bool,
}

impl Walk {
    /// Whether a write of the row starts a pass. A viewer row that still names the cell beside the unit,
    /// or a far eye, needs one without a new pose.
    pub(crate) fn is_due(ctx: &ReducerContext, old: &WorldEntity, new: &WorldEntity) -> bool {
        let pose = |unit: &WorldEntity| (unit.x, unit.y, unit.z, unit.orientation);
        pose(old) != pose(new)
            || grants::camera_of(ctx, old)
                .is_some_and(|camera| camera.cell != new.cell || !camera.local_camera())
    }

    /// `None` when more than range and one scan can decide. Changes nothing.
    pub(crate) fn plan(
        ctx: &ReducerContext,
        old: &WorldEntity,
        new: &Rc<WorldEntity>,
        at: Position,
    ) -> Option<Self> {
        let guid = new.guid;
        let place = (new.map_id, new.instance_id);
        let camera = grants::camera_of(ctx, old)?;
        let own_eyes = camera.local_camera() && !camera.is_ghost;
        if !own_eyes || (camera.map_id, camera.instance_id) != place {
            return None;
        }
        let from = (old.x, old.y);
        let (radius, tested) = scan::walker(guid, place)?;
        let view = Sight::of_body(new.clone(), at, radius);
        let settled = view.settled(ctx, &camera)?;
        let last = grants::settled(ctx, guid).filter(|_| tested);
        // Without a step, the walk asks about all pairs again.
        let step = last
            .filter(|last| last.eye == from && around::may_step(place, last.clock))
            .and_then(|last| Step::new(last, settled, new.map_id));
        if crate::creatures::patrol_sleep::sleeps_in_sight(ctx, new.map_id, view.eye) {
            return None;
        }
        let pass = around::Pass {
            viewer: &camera,
            view: &view,
            step: step.as_ref(),
            from: Some(from),
        };
        let around = around::scan(ctx, &pass);
        let existing = grants::by_viewer(ctx, guid);
        let look = Look {
            viewer: &camera,
            view: &view,
            existing: &existing,
            stepped: step.is_some(),
            entering: false,
        };
        let seen = look.at(ctx, &around, None);
        #[cfg(feature = "conformance_test_fixture")]
        audit::viewer(ctx, &camera, &view, &existing, &seen.all());
        let relocated = (old.x, old.y, old.z) != (new.x, new.y, new.z);
        let mut walk = Self {
            viewer: None,
            settled,
            gone: seen.gone().cloned().collect(),
            new: seen.new,
            lost_by: Vec::new(),
            seen_by: Vec::new(),
            relocated,
        };
        if relocated {
            walk.ask_the_others(ctx, &view, &around, step.is_none())?;
        }
        let stays = near_cell(camera.cell, new.x, new.y, AOI_HYSTERESIS_YD);
        if camera.cell != new.cell && !stays {
            walk.viewer = Some(AoiViewer {
                cell: new.cell,
                ..camera
            });
        }
        Some(walk)
    }

    /// Who sees the walker where it stands now. Everybody else sees what it saw, unless `all`.
    fn ask_the_others(
        &mut self,
        ctx: &ReducerContext,
        view: &Sight,
        around: &Around,
        all: bool,
    ) -> Option<()> {
        let is_character = |guid: u64| lyracore_shared::guid::high(guid) == 0;
        let walker = view.viewer.guid;
        let held = OnceCell::new();
        let held = || held.get_or_init(|| grants::by_subject(ctx, WORLD_ENTITY, walker));
        let mut lost_by = BTreeSet::new();
        let mut seen_by = BTreeSet::new();
        let mut kept_by = BTreeSet::new();
        let mut tell = |viewer: u64, at: Option<usize>, sees: bool| match at {
            Some(at) if !sees => drop(lost_by.insert(at)),
            None if sees => drop(seen_by.insert(viewer)),
            Some(at) if all => drop(kept_by.insert(at)),
            _ => {}
        };
        let mut unsure = Vec::new();
        for unit in around.units.iter().filter(|unit| is_character(unit.guid)) {
            let Some(theirs) = grants::settled(ctx, unit.guid) else {
                continue;
            };
            if unit.leg.is_some() || theirs.eye != (unit.x, unit.y) {
                unsure.push(unit.guid);
                continue;
            }
            let at = held().find(unit.guid);
            let near = creature_range(view.viewer.map_id, 0, at.is_some()) + theirs.radius;
            let (dx, dy) = (unit.x - view.eye.x, unit.y - view.eye.y);
            tell(unit.guid, at, within_range(dx, dy, near + view.radius));
        }
        let gone = around.gone.iter();
        let gone = gone.filter(|(layer, guid)| *layer == WORLD_ENTITY && is_character(*guid));
        unsure.extend(gone.map(|(_, guid)| *guid));

        let subject = Subject::of(&view.viewer);
        let place = (view.viewer.map_id, view.viewer.instance_id);
        let span = unit_span(place.0, 0);
        let near = |viewer: &AoiViewer| {
            (viewer.map_id, viewer.instance_id) == place && viewer.in_span(view.viewer.cell, span)
        };
        let rows = ctx.db.game_aoi_viewer().guid();
        let mut ask = |guid: u64, viewer: Option<&AoiViewer>| {
            let at = held().find(guid);
            let viewer = viewer.filter(|viewer| near(viewer));
            let sees = viewer.is_some_and(|viewer| viewer.sees(ctx, &subject, || at.is_some()));
            tell(guid, at, sees);
        };
        let few = |eyes: &BTreeSet<u64>| (eyes.len() <= MOST_OTHER_EYES).then(|| eyes.clone());
        for guid in eyes_away(ctx, few)?? {
            let viewer = rows.find(guid);
            // Asking such an eye can wake a patrol.
            if guid == walker || viewer.as_ref().is_some_and(near) {
                return None;
            }
            ask(guid, viewer.as_ref());
        }
        for guid in unsure {
            ask(guid, rows.find(guid).as_ref());
        }
        let unsettled = grants::unsettled(ctx)?;
        for viewer in unsettled.iter().filter(|viewer| viewer.guid != walker) {
            ask(viewer.guid, Some(viewer));
        }
        if all {
            let row = |at: &usize| held().rows[*at].viewer_guid != walker;
            let held = (0..held().rows.len()).filter(row);
            // The scan found every viewer that is near enough.
            lost_by.extend(held.filter(|at| !kept_by.contains(at)));
        }
        self.seen_by = seen_by.into_iter().collect();
        let lost_by = lost_by.into_iter();
        self.lost_by = lost_by.map(|at| held().rows[at].clone()).collect();
        Some(())
    }

    /// After the write of the walker's row.
    pub(crate) fn finish(self, ctx: &ReducerContext, walker: &WorldEntity) {
        let guid = walker.guid;
        if let Some(viewer) = &self.viewer {
            viewer.store(ctx);
        }
        let clock = passes::now();
        write_grants(ctx, guid, &self.gone, self.new);
        if clock == passes::now() {
            let settled = Settled {
                clock,
                ..self.settled
            };
            grants::settle(ctx, guid, settled);
        }
        if self.relocated {
            let at = passes::now();
            for grant in &self.lost_by {
                revoke(ctx, grant);
            }
            show_to(ctx, WORLD_ENTITY, guid, self.seen_by, false);
            around::tested(ctx, guid, at);
        }
        #[cfg(feature = "conformance_test_fixture")]
        {
            audit::stored_cell(ctx, walker);
            let rows = &grants::by_subject(ctx, WORLD_ENTITY, guid).rows;
            let viewers = rows.iter().map(|grant| grant.viewer_guid).collect();
            audit::subject(ctx, walker, &viewers);
        }
    }
}

/// Whom the Character sees, and who sees it.
#[cfg(feature = "conformance_test_fixture")]
type GrantsAround = (BTreeSet<(u8, u64)>, BTreeSet<u64>);

#[cfg(feature = "conformance_test_fixture")]
pub(crate) fn grants_around(ctx: &ReducerContext, guid: u64) -> GrantsAround {
    let seen = grants::by_viewer(ctx, guid);
    let seen = seen
        .rows
        .iter()
        .map(|grant| (grant.layer, grant.entity_guid));
    let viewers = grants::by_subject(ctx, WORLD_ENTITY, guid);
    let viewers = viewers.rows.iter().map(|grant| grant.viewer_guid);
    (seen.collect(), viewers.collect())
}

#[cfg(feature = "conformance_test_fixture")]
impl Walk {
    pub(crate) fn change(&self, guid: u64, (seen, viewers): &mut GrantsAround) {
        for grant in &self.gone {
            seen.remove(&(grant.layer, grant.entity_guid));
        }
        seen.extend(&self.new);
        for grant in &self.lost_by {
            viewers.remove(&grant.viewer_guid);
        }
        viewers.extend(&self.seen_by);
        if self.new.contains(&(WORLD_ENTITY, guid)) {
            viewers.insert(guid);
        }
    }
}
