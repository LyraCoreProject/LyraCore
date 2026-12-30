//! Creature::CanWalk, CanSwim and CanFly use the template's inhabit_type.
//! The client AQUATIC and AMPHIBIOUS labels can disagree with that mask.
use crate::{game_creature_template, WorldEntity};
use spacetimedb::ReducerContext;

const GROUND: u8 = 1;
const WATER: u8 = 2;
const AIR: u8 = 4;

pub(super) fn of(ctx: &ReducerContext, unit: &WorldEntity) -> u8 {
    let mask = ctx
        .db
        .game_creature_template()
        .entry()
        .find_shared(unit.entry)
        .map_or(GROUND | WATER, |t| t.inhabit_type);
    if super::pet::is_pet(unit.guid, unit.owner_guid, || {
        super::guardian::is_guardian(ctx, unit.guid)
    }) {
        mask | WATER
    } else {
        mask
    }
}

pub(super) fn swims(mask: u8) -> bool {
    mask & WATER != 0
}

fn allows(mask: u8, water: bool) -> bool {
    if water {
        swims(mask)
    } else {
        mask & (GROUND | AIR) != 0
    }
}

/// Keep navigation's existing fallback when the map has no terrain sample.
pub(super) fn accessible(
    ctx: &ReducerContext,
    map: u32,
    mask: u8,
    x: f32,
    y: f32,
    z: Option<f32>,
) -> bool {
    if swims(mask) && mask & (GROUND | AIR) != 0 {
        return true;
    }
    crate::terrain::swimmable_at(ctx, map, x, y, z).is_none_or(|water| allows(mask, water))
}

pub(super) fn step(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    from: (f32, f32),
    to: (f32, f32),
) -> (f32, f32) {
    if accessible(ctx, unit.map_id, of(ctx, unit), to.0, to.1, None) {
        to
    } else {
        from
    }
}

#[test]
fn aquatic_movement_stops_at_shore_and_amphibious_movement_crosses_it() {
    assert!(allows(WATER, true));
    assert!(!allows(WATER, false));
    assert!(allows(GROUND | WATER, true));
    assert!(allows(GROUND | WATER, false));
    assert!(!allows(GROUND, true));
    assert!(allows(GROUND, false));
    assert!(allows(AIR, false));
    assert!(!allows(AIR, true));
}
