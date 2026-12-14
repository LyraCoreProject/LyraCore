//! vmangos d9173eca AVCreateShredderScript::OnSummon.
use spacetimedb::ReducerContext;

use crate::creatures::eventai::mobility::{game_creature_ai_summon_origin, CreatureAiSummonOrigin};

// The possess effect selects targets before the shredder exists. Its trigger
// identifies the creation spell without making the wild summon a guardian.
fn mark(origin: &mut CreatureAiSummonOrigin, spell: u32, caster: u64) {
    origin.created_by_spell = match spell {
        21544 => 21556,
        21565 => 21566,
        _ => return,
    };
    origin.creator_guid = caster;
}

pub(super) fn on_summon(ctx: &ReducerContext, spell: u32, caster: u64, guid: u64) {
    if !matches!(spell, 21544 | 21565) {
        return;
    }
    let origins = ctx.db.game_creature_ai_summon_origin();
    if let Some(mut origin) = origins.creature_guid().find(guid) {
        mark(&mut origin, spell, caster);
        origins.creature_guid().update(origin);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{child, Summon};
    use super::*;

    #[test]
    fn each_shredder_keeps_the_caster_and_its_possession_spell() {
        for (spell, entry, possession) in [(21544, 13378, 21556), (21565, 13416, 21566)] {
            assert_eq!(child(spell), Some(Summon::Wild(entry, Some(0))));
            let mut origin = CreatureAiSummonOrigin {
                creature_guid: 10,
                summoner_guid: 11,
                home: None,
                creator_guid: 0,
                created_by_spell: 0,
            };
            mark(&mut origin, spell, 1 << 40);
            assert_eq!(origin.creator_guid, 1 << 40);
            assert_eq!(origin.created_by_spell, possession);
            assert_eq!(origin.summoner_guid, 11);
        }
    }
}
