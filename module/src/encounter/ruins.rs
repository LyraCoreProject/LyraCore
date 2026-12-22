//! vmangos d9173eca instance_ruins_of_ahnqiraj::SetData and OnCreatureDeath.
use super::{conditions, get_encounter_data, upsert_state_row, ENCOUNTER_NOT_STARTED};
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::constants::npc_flags;
use spacetimedb::ReducerContext;

const MAP: u32 = 509;
const RAJAXX: u32 = 15341;
const ANDOROV: u32 = 15471;
const ELITE: u32 = 15473;
const KURINNAXX: u32 = 15348;
pub(crate) const NEEDLER: u32 = 15344;
pub(crate) const WARRIOR: u32 = 15387;
const FOUR_DAYS: u32 = 4 * 86400;
const DONE: u32 = 3;
const IN_PROGRESS: u32 = 1;

fn squad_delay(kurinnaxx: u32, rajaxx: u32) -> u32 {
    if kurinnaxx != DONE || rajaxx == IN_PROGRESS {
        FOUR_DAYS
    } else {
        15 * 60
    }
}

pub(crate) fn respawn_seconds(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u32> {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return None;
    }
    let field = |index| get_encounter_data(ctx, unit.instance_id, conditions::key(MAP, index));
    match unit.entry {
        ANDOROV | ELITE => Some(squad_delay(field(0), field(2))),
        NEEDLER | WARRIOR => Some(FOUR_DAYS),
        _ => None,
    }
}

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !matches!(death.entry, KURINNAXX | ANDOROV | RAJAXX)
        || !crate::instance::run_is_live(ctx, death.instance_id, MAP)
    {
        return;
    }
    if death.entry == RAJAXX {
        if let Some(boss) = ctx.db.game_world_entity().guid().find(death.creature_guid) {
            reward_squad(ctx, &boss);
        }
    } else if death.entry == KURINNAXX {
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

/// GiveRepAfterRajaxxDeath counts Andorov anywhere in this instance.
fn reward_squad(ctx: &ReducerContext, boss: &WorldEntity) {
    let units = ctx.db.game_world_entity();
    let alive = |unit: &WorldEntity| {
        !unit.dead && unit.map_id == MAP && unit.instance_id == boss.instance_id
    };
    let andorov = units.by_entry().filter(ANDOROV).any(|u| alive(&u));
    let elites = units
        .by_entry()
        .filter(ELITE)
        .filter(alive)
        .filter(|u| crate::world::distance_sq(ctx, boss, u) <= 400.0 * 400.0)
        .count() as u32;
    let patch = crate::realm_chat::level_setting(ctx, "WowPatch", 10);
    let (base, helper) = if patch >= 8 {
        (50, 45)
    } else {
        (33 + (ctx.random::<u32>() & 1) as i32, 30)
    };
    use crate::native::pvp::remote_kill::{RajaxxReward, ReputationReward};
    let reward = ReputationReward::Rajaxx(RajaxxReward {
        base,
        helper,
        survivors: elites + u32::from(andorov),
    });
    for guid in crate::loot::tag::loot_recipient_party(ctx, boss.guid) {
        crate::reputation::award_group_member(ctx, guid, reward);
    }
}
