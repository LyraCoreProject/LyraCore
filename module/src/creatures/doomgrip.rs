//! vmangos blackrock_depths.cpp npc_watchman_doomgripAI::Aggro: the relic vault's Warbringer
//! Constructs wake and attack whoever Doomgrip engaged.
use super::{eventai::RelayFlagOperation, presentation::apply_relay_unit_flags};
use crate::{world, WorldEntity};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, NOT_SELECTABLE, SPAWNING};
use spacetimedb::ReducerContext;

const MAP: u32 = 230;
const DOOMGRIP: u32 = 9476;
const CONSTRUCT: u32 = 8905;
// The dormant constructs' creature_addon aura.
const DORMANT: u32 = 10255;
const RADIUS: f32 = 20.0;
const WAKE_FLAGS: u32 = NOT_SELECTABLE | SPAWNING | IMMUNE_TO_NPC;

fn wakes(golem: &WorldEntity, distance_sq: f32) -> bool {
    golem.entry == CONSTRUCT && !golem.dead && !golem.is_player() && distance_sq <= RADIUS * RADIUS
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if unit.entry != DOOMGRIP || unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    let at = world::position(ctx, unit);
    // GetCreatureListWithEntryInGrid measures from the centers.
    for golem in crate::helpers::entities_near(ctx, MAP, unit.instance_id, at.x, at.y, RADIUS) {
        if !wakes(&golem, at.dist_sq(&world::position(ctx, &golem))) {
            continue;
        }
        let dormant = crate::spell::auras_on(ctx, golem.guid)
            .filter(|aura| aura.spell_id == DORMANT)
            .collect();
        crate::spell::shed_auras(ctx, dormant);
        if let Err(error) =
            apply_relay_unit_flags(ctx, golem.guid, WAKE_FLAGS, RelayFlagOperation::Remove)
        {
            spacetimedb::log::warn!("Doomgrip could not wake construct {}: {error}", golem.guid);
        }
        crate::threat::add_threat(ctx, golem.guid, target, 0);
        crate::combat::answer_creature_help(ctx, golem.guid, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doomgrip_wakes_only_living_constructs_within_twenty_yards() {
        let golem = |entry, dead| WorldEntity {
            entry,
            dead,
            ..WorldEntity::blank(1, MAP, 1, [0.0; 4])
        };
        assert!(wakes(&golem(CONSTRUCT, false), 400.0));
        assert!(!wakes(&golem(CONSTRUCT, false), 400.1));
        assert!(!wakes(&golem(CONSTRUCT, true), 1.0));
        assert!(!wakes(&golem(9476, false), 1.0));
    }
}
