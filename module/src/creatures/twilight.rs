//! Duskwood's Twilight Corrupter. Disengage deletes the dead player's
//! threat row before the next AI poll, so retain the result of FillPlayerList.
use super::spell_list::game_creature_spell_list_state;
use crate::{game_threat, game_world_entity};
use spacetimedb::ReducerContext;

pub(crate) fn player_died(ctx: &ReducerContext, player: u64) {
    let units = ctx.db.game_world_entity();
    for row in ctx.db.game_threat().by_source().filter(&player) {
        let boss = row.creature_guid;
        if !units
            .guid()
            .find(boss)
            .is_some_and(|u| u.entry == 15625 && !u.dead)
        {
            continue;
        }
        let states = ctx.db.game_creature_spell_list_state();
        let Some(mut state) = states.creature_guid().find(boss) else {
            continue;
        };
        let [_, _, _, _, _, pending] = state.slot_ready_ms.as_mut_slice() else {
            continue;
        };
        if state.list_id != 0 || *pending != 0 {
            continue;
        }
        let first = crate::threat::ranked(ctx, boss)
            .into_iter()
            .map(|(guid, _)| guid)
            .find(|&guid| units.guid().find(guid).is_some_and(|u| u.is_player()));
        if first == Some(player) {
            *pending = player;
            states.creature_guid().update(state);
        }
    }
}

pub(super) fn swallow(ctx: &ReducerContext, boss: u64, player: u64) -> bool {
    let units = ctx.db.game_world_entity();
    let Some(sender) = units.guid().find(boss) else {
        return false;
    };
    if !units
        .guid()
        .find(player)
        .is_some_and(|u| u.dead && u.map_id == sender.map_id && u.instance_id == sender.instance_id)
    {
        return false;
    }
    let Some(character) = crate::helpers::character_by_guid(ctx, player) else {
        return false;
    };
    let _ = crate::chat::apply_send_chat_to(
        ctx,
        sender,
        0,
        crate::chat::CHAT_TEXT_EMOTE,
        0,
        format!(
            "Twilight Corrupter squeezes the last bit of life out of {} and swallows their soul.",
            character.name
        ),
    );
    true
}
