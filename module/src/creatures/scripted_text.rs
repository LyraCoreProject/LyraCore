//! DoScriptText calls in the Aggro, KilledUnit and JustDied callbacks of vmangos ScriptedAI
//! scripts whose combat casts live in the named Spell List.
use crate::{encounter::dungeons::dialogue, game_world_entity, WorldEntity};
use spacetimedb::ReducerContext;

const VISHAS: u32 = 3983;
const VORREL: u32 = 3981;
const SCARLET_MONASTERY: u32 = 189;

/// Aggro lines in call order.
fn aggro_lines(entry: u32) -> &'static [u32] {
    match entry {
        3974 => &[2655],       // boss_houndmaster_loksey SAY_AGGRO
        VISHAS => &[6204],     // boss_interrogator_vishas SAY_AGGRO
        7168 => &[3167, 3165], // npc_polly SAY_CRACKER, SAY_SQUAWK
        _ => &[],
    }
}

/// ScriptedAI::KilledUnit runs for every victim, Character or creature.
fn kill_line(entry: u32) -> Option<u32> {
    (entry == VISHAS).then_some(6205)
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.is_player() || unit.dead {
        return;
    }
    for &text in aggro_lines(unit.entry) {
        dialogue::say_by_guid(ctx, unit.guid, text);
    }
}

pub(crate) fn slay(ctx: &ReducerContext, killer_guid: u64) {
    let Some(killer) = ctx.db.game_world_entity().guid().find(killer_guid) else {
        return;
    };
    if killer.is_player() || killer.dead {
        return;
    }
    if killer.entry == 15263 {
        crate::encounter::dungeons::temple::skeram_slay(ctx, killer);
        return;
    }
    if let Some(text) = kill_line(killer.entry) {
        dialogue::say(ctx, killer, text);
    }
}

/// boss_interrogator_vishas JustDied: with instance data, Vorrel speaks.
pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != VISHAS || death.instance_id == 0 {
        return;
    }
    if let Some(vorrel) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(VORREL)
        .find(|unit| unit.map_id == SCARLET_MONASTERY && unit.instance_id == death.instance_id)
    {
        dialogue::say(ctx, vorrel, 1376);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_ai_aggro_lines_keep_their_script_order() {
        assert_eq!(aggro_lines(3974), [2655]);
        assert_eq!(aggro_lines(3983), [6204]);
        assert_eq!(aggro_lines(7168), [3167, 3165]);
        assert!(aggro_lines(3981).is_empty());
    }

    #[test]
    fn only_vishas_speaks_when_killing() {
        assert_eq!(kill_line(3983), Some(6205));
        assert_eq!(kill_line(3974), None);
        assert_eq!(kill_line(7168), None);
    }
}
