//! QuestRewarded_npc_archmage_tervosh (dustwallow_marsh.cpp).
use crate::{encounter::dungeons::dialogue, game_world_entity, spell};
use spacetimedb::ReducerContext;

const ENTRY: u32 = 4967;
const MISSING_DIPLOMAT_PT14: u32 = 1265;
const SAY_ON_QUEST: u32 = 1751;
const PROUDMOORES_DEFENSE: u32 = 7120;

/// What Tervosh does for a rewarded quest: a line and a triggered spell on the Character.
fn reaction(quest: u32) -> Option<(u32, u32)> {
    (quest == MISSING_DIPLOMAT_PT14).then_some((SAY_ON_QUEST, PROUDMOORES_DEFENSE))
}

/// The script returns true for every quest Tervosh ends, so no quest end script runs.
pub(crate) fn reward(
    ctx: &ReducerContext,
    entry: u32,
    giver: u64,
    player: u64,
    quest: u32,
) -> bool {
    if entry != ENTRY {
        return false;
    }
    let Some((text, spell_id)) = reaction(quest) else {
        return true;
    };
    let Some(npc) = ctx.db.game_world_entity().guid().find(giver) else {
        return true;
    };
    let level = npc.level as u8;
    dialogue::say(ctx, npc, text);
    // Triggered, so a second Character completing at once takes the buff too.
    if let Err(error) = spell::cast_triggered(ctx, giver, spell_id, level, player) {
        spacetimedb::log::warn!("Proudmoore's Defense from Tervosh: {error}");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tervosh_speaks_and_buffs_only_for_the_missing_diplomat_part_fourteen() {
        assert_eq!(reaction(1265), Some((1751, 7120)));
        assert_eq!(reaction(1324), None);
        assert_eq!(reaction(7070), None);
    }
}
