//! The Principal Source, event 5246 (the_barrens.cpp).
use super::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::WorldEntity;
use spacetimedb::ReducerContext;

pub(crate) fn draw_water_sample(ctx: &ReducerContext, caster: &WorldEntity) {
    ambush(caster.is_player(), caster.guid, |entry, location, target| {
        if let Ok(guid) = place_temporary_summon(ctx, caster, entry, location) {
            crate::combat::arm_creature_engagement(ctx, guid, target, true);
        }
    });
}

fn ambush(player: bool, caster: u64, mut attack: impl FnMut(u32, SummonLocation, u64)) {
    if !player {
        return;
    }
    for (x, y, z, orientation) in [
        (331.52, -2270.94, 242.21, 5.15),
        (332.09, -2291.26, 241.86, 1.05),
        (345.97, -2282.66, 241.77, 3.16),
    ] {
        attack(
            12319,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 120_000,
                despawn: SummonDespawn::TimedOrDead,
            },
            caster,
        );
    }
}

#[test]
fn only_a_player_drawing_water_draws_three_toxicologists() {
    ambush(false, 7, |_, _, _| panic!("non-player started the event"));
    let mut positions = Vec::new();
    ambush(true, 42, |entry, at, victim| {
        assert_eq!((entry, victim), (12319, 42));
        assert_eq!(at.lifetime_ms, 120_000);
        assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
        positions.push((at.x, at.y, at.z, at.orientation));
    });
    assert_eq!(
        positions,
        [
            (331.52, -2270.94, 242.21, 5.15),
            (332.09, -2291.26, 241.86, 1.05),
            (345.97, -2282.66, 241.77, 3.16),
        ]
    );
}
