//! The Grants in WASM, where the table is their only home. `lists.rs` has the same functions.

use std::rc::Rc;

use super::sight::{Held, List, Subject};
use super::*;

/// The tables of WASM name no undo, so nothing may be kept between calls.
pub(super) fn foreign(_ctx: &ReducerContext) -> Option<u64> {
    None
}

pub(super) fn held_by(ctx: &ReducerContext, viewer: u64) -> Rc<List<Held>> {
    let grants = ctx.db.game_aoi_grant().by_viewer().filter(viewer);
    Rc::new(grants.map(|grant| Held::new(&grant)).collect())
}

pub(super) fn viewers_of(ctx: &ReducerContext, subject: Subject) -> Rc<List<u64>> {
    let grants = ctx.db.game_aoi_grant().by_subject().filter(subject);
    Rc::new(grants.map(|grant| grant.viewer_guid).collect())
}

pub(super) fn is_seen(ctx: &ReducerContext, subject: Subject) -> bool {
    let grants = ctx.db.game_aoi_grant();
    let seen = grants.by_subject().filter(subject).next().is_some();
    seen
}

pub(super) fn find(ctx: &ReducerContext, viewer: u64, (layer, guid): Subject) -> Option<AoiGrant> {
    let grants = ctx.db.game_aoi_grant();
    let grant = grants.by_viewer().filter((viewer, layer, guid)).next();
    grant
}

/// A new Grant has the id 0.
pub(super) fn store(ctx: &ReducerContext, grant: AoiGrant) -> AoiGrant {
    let grants = ctx.db.game_aoi_grant();
    if grant.id == 0 {
        grants.insert(grant)
    } else {
        grants.id().update(grant)
    }
}

pub(super) fn remove(ctx: &ReducerContext, viewer: u64, (layer, guid): Subject) {
    let grants = ctx.db.game_aoi_grant();
    grants.by_viewer().delete((viewer, layer, guid));
}
