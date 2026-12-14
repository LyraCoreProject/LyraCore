//! npc_golem_lord_argelmachAI::Aggro (blackrock_depths.cpp) sets DATA_ARGELMACH_AGGRO, and
//! instance_blackrock_depths sends every living protector within 80 yards at his victim.
use crate::{combat, game_world_entity, world, WorldEntity};
use spacetimedb::ReducerContext;

const MAP: u32 = 230;
pub(crate) const ENTRY: u32 = 8983;
// NPC_GOLEM_RAVAGE and NPC_WRATH_HAMMER_CONSTRUCT fill m_lArgelmachProtectorsMobGUIDList.
const PROTECTORS: [u32; 2] = [8906, 8907];

/// WorldObject::IsWithinDist measures between the two bounding spheres.
fn within_call(distance_sq: f32, radii: f32) -> bool {
    distance_sq.sqrt() - radii <= 80.0
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, victim: u64) {
    if unit.entry != ENTRY || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    let _ = super::u2_c::ARGELMACH_MOVE.start(ctx, unit.guid);
    let units = ctx.db.game_world_entity();
    let reach = combat::reach::bounding_radius(ctx, unit);
    let protectors: Vec<u64> = PROTECTORS
        .iter()
        .flat_map(|&entry| units.by_entry().filter(entry))
        .filter(|golem| {
            !golem.dead
                && golem.map_id == MAP
                && golem.instance_id == unit.instance_id
                && within_call(
                    world::distance_sq(ctx, golem, unit),
                    reach + combat::reach::bounding_radius(ctx, golem),
                )
        })
        .map(|golem| golem.guid)
        .collect();
    for guid in protectors {
        combat::arm_creature_engagement(ctx, guid, victim, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argelmach_calls_protectors_whose_bounding_spheres_are_within_eighty_yards() {
        assert!(within_call(81.0 * 81.0, 1.0));
        assert!(!within_call(81.5 * 81.5, 1.0));
        assert!(within_call(0.0, 0.0));
        assert_eq!(PROTECTORS, [8906, 8907]);
    }
}
