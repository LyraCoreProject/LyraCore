//! vmangos d9173eca instance_ruins_of_ahnqiraj::SetData and OnCreatureDeath.
use super::{conditions, get_encounter_data, upsert_state_row, ENCOUNTER_NOT_STARTED};
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::constants::npc_flags;
use spacetimedb::ReducerContext;

const MAP: u32 = 509;
const ANDOROV: u32 = 15471;
const ELITE: u32 = 15473;
const KURINNAXX: u32 = 15348;
const DONE: u32 = 3;
const IN_PROGRESS: u32 = 1;

fn squad_delay(kurinnaxx: u32, rajaxx: u32) -> u32 {
    if kurinnaxx != DONE || rajaxx == IN_PROGRESS {
        4 * 86400
    } else {
        15 * 60
    }
}

pub(crate) fn respawn_seconds(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u32> {
    if unit.map_id != MAP || unit.instance_id == 0 || !matches!(unit.entry, ANDOROV | ELITE) {
        return None;
    }
    let field = |index| get_encounter_data(ctx, unit.instance_id, conditions::key(MAP, index));
    Some(squad_delay(field(0), field(2)))
}

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !matches!(death.entry, KURINNAXX | ANDOROV)
        || !crate::instance::run_is_live(ctx, death.instance_id, MAP)
    {
        return;
    }
    if death.entry == KURINNAXX {
        upsert_state_row(
            ctx,
            death.instance_id,
            conditions::key(MAP, 0),
            ENCOUNTER_NOT_STARTED,
            DONE,
        );
    } else if let Some(mut general) = ctx.db.game_world_entity().guid().find(death.creature_guid) {
        general.npc_flags &= !npc_flags::GOSSIP;
        general.update(ctx);
    }
}

#[test]
fn the_squad_respawns_quickly_only_between_kurinnaxx_and_an_active_battle() {
    assert_eq!(squad_delay(0, 0), 345600);
    assert_eq!(squad_delay(DONE, IN_PROGRESS), 345600);
    for state in [0, 2, DONE] {
        assert_eq!(squad_delay(DONE, state), 900);
    }
}
