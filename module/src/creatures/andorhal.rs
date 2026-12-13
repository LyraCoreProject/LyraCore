//! Western Plaguelands, npc_andorhal_tower.
use super::{cauldron, TickScope};
use crate::{combat, game_gameobject, game_world_entity, helpers, quest, world};
use lyracore_shared::terrain::CELL_SIZE;
use spacetimedb::ReducerContext;

const BEACON_TORCH: u32 = 176093;

// GetClosestGameObjectWithEntry is only an existence check here. IsWithinDistInMap
// measures in three dimensions and includes both objects' bounding radii.
fn marked(
    at: world::Position,
    tower_radius: f32,
    mut torches: impl Iterator<Item = [f32; 3]>,
) -> bool {
    let range = 20.0 + (tower_radius + 0.389);
    torches.any(|[x, y, z]| {
        let (dx, dy, dz) = (at.x - x, at.y - y, at.z - z);
        dx * dx + dy * dy + dz * dz < range * range
    })
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    // Spell 17016 summons the torch. Usually there are none in the world.
    let torches: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter(BEACON_TORCH)
        .filter(|go| !go.despawned && scope.covers(go.instance_id))
        .collect();
    if torches.is_empty() {
        return;
    }

    for tower in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(10902u32..=10905)
    {
        if tower.dead || !scope.owns(tower.guid, tower.instance_id) {
            continue;
        }
        let at = world::position(ctx, &tower);
        let local = torches
            .iter()
            .filter(|go| go.map_id == tower.map_id && go.instance_id == tower.instance_id)
            .map(|go| [go.x, go.y, go.z]);
        if !marked(at, combat::reach::bounding_radius(ctx, &tower), local) {
            continue;
        }

        // Like the cauldron, the tower receives player relocation notifications.
        // The 20-yard check applies to the torch alone, regardless of its owner.
        for player in helpers::entities_near(
            ctx,
            tower.map_id,
            tower.instance_id,
            at.x,
            at.y,
            cauldron::NOTIFY_RADIUS + CELL_SIZE + 5.0,
        ) {
            if player.is_player() && !player.dead && cauldron::visible(ctx, &tower, at, &player) {
                quest::credit_kill(ctx, player.guid, tower.entry, tower.guid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beacon_range_includes_both_radii_and_excludes_the_vertical_boundary() {
        let at = world::Position {
            x: 10.,
            y: -7.,
            z: 0.,
            orientation: 0.,
        };
        let lit = |z| marked(at, 0.611, [[10., -7., z]].into_iter());
        assert!(lit(20.99));
        assert!(!lit(21.));
        assert!(!lit(-21.));
    }

    #[test]
    fn a_beacon_marks_only_the_tower_it_is_near() {
        let one = world::Position {
            x: 1314.08,
            y: -1305.33,
            z: 63.7871,
            orientation: 0.,
        };
        let two = world::Position {
            x: 1467.73,
            y: -1403.47,
            z: 67.0566,
            orientation: 0.,
        };
        let beacon = [one.x, one.y, one.z];
        assert!(!marked(one, 0.389, std::iter::empty()));
        assert!(!marked(two, 0.389, [beacon].into_iter()));
        assert!(marked(
            two,
            0.389,
            [beacon, [two.x, two.y, two.z]].into_iter()
        ));
    }
}
