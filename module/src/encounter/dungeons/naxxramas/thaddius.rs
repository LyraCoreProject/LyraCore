//! vmangos d9173eca boss_thaddius.cpp:1090–1202, positive and negative charge auras.
use crate::combat::reach::bounding_radius;
use crate::world::{position, Position};
use crate::{game_world_entity, spell, WorldEntity};
use spacetimedb::ReducerContext;

pub(crate) fn amplification(charge: u32) -> Option<u32> {
    match charge {
        28059 => Some(29659),
        28084 => Some(29660),
        _ => None,
    }
}

fn stacks(at: Position, radius: f32, others: impl Iterator<Item = (Position, f32)>) -> u8 {
    // WorldObject::GetDistance2d subtracts both bounding radii.
    others
        .filter(|(other, size)| (at.x - other.x).hypot(at.y - other.y) - (radius + size) < 13.0)
        .count() as u8
}

pub(crate) fn periodic(ctx: &ReducerContext, target: &WorldEntity, charge: u32) {
    let Some(amp) = amplification(charge) else {
        return;
    };
    if target.map_id != super::MAP {
        return;
    }
    let others = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((super::MAP, target.instance_id))
        .filter(|p| p.is_player() && !p.dead && p.guid != target.guid)
        .filter(|p| spell::has_aura(ctx, p.guid, charge))
        .map(|p| (position(ctx, &p), bounding_radius(ctx, &p)));
    let count = stacks(position(ctx, target), bounding_radius(ctx, target), others);
    let rows = || spell::auras_on(ctx, target.guid).filter(move |a| a.spell_id == amp);
    if count == 0 {
        spell::shed_auras(ctx, rows().collect());
        return;
    }
    if rows().next().is_none() {
        spell::cast::resolve::apply_script_auras(ctx, amp, target.guid, target, false);
    }
    for mut row in rows().filter(|a| a.stacks != count).collect::<Vec<_>>() {
        row.stacks = count;
        let projections = spell::AuraProjections::of(amp, row.eff_kind, row.eff_p0);
        row.update(ctx);
        projections.refresh(ctx, target.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thaddius_amplification_counts_matching_neighbors_strictly_inside_13_yards() {
        assert_eq!(amplification(28059), Some(29659));
        assert_eq!(amplification(28084), Some(29660));
        assert_eq!(amplification(28062), None);
        let at = Position {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let neighbor = |x| (Position { x, z: 50.0, ..at }, 0.5);
        let nearby = [neighbor(13.9), neighbor(-4.0), neighbor(14.0)];
        assert_eq!(stacks(at, 0.5, nearby.into_iter()), 2);
        assert_eq!(stacks(at, 0.5, [neighbor(14.0)].into_iter()), 0);
    }
}
