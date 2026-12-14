//! npc_sarilus_foulborneAI::JustSummoned (the_barrens.cpp): every creature Sarilus summons casts
//! Sarilus's Elementals Passive and Feed Sarilus Passive on itself, triggered.
use crate::{game_world_entity, spell};
use spacetimedb::ReducerContext;

const SARILUS: u32 = 3986;

fn passives(summoner_entry: u32) -> &'static [u32] {
    if summoner_entry == SARILUS {
        &[6488, 6498]
    } else {
        &[]
    }
}

pub(crate) fn summoned(ctx: &ReducerContext, summoner_guid: u64, summon_guid: u64) {
    let units = ctx.db.game_world_entity();
    let Some(summoner) = units.guid().find(summoner_guid) else {
        return;
    };
    let spells = passives(summoner.entry);
    if spells.is_empty() || summoner.is_player() {
        return;
    }
    let Some(summon) = units.guid().find(summon_guid).filter(|u| !u.dead) else {
        return;
    };
    for &spell_id in spells {
        let _ = spell::cast_triggered(ctx, summon.guid, spell_id, summon.level as u8, summon.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sarilus_summons_take_both_passives_in_script_order() {
        assert_eq!(passives(3986), [6488, 6498]);
        assert!(passives(3950).is_empty());
    }
}
