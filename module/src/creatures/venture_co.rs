//! npc_mission_possible_but_not_probable (the_barrens.cpp): Venture Co. targets of Mission:
//! Possible But Not Probable react to the rogue attack the quest asks for with a self cast.
use crate::spell::{
    start_creature_spell, CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
    CreatureSpellTarget,
};
use crate::{game_spell, WorldEntity};
use lyracore_shared::spell::taxonomy::{
    FAMILY_FLAG_ROGUE_EVISCERATE, FAMILY_FLAG_ROGUE_RUPTURE, SPELL_FAMILY_ROGUE,
};
use spacetimedb::ReducerContext;

// SpellClassMask.h CF_ROGUE_GARROTE and CF_ROGUE_AMBUSH.
const GARROTE: u64 = 1 << 8;
const AMBUSH: u64 = 1 << 9;

/// The spell the creature casts on itself when a spell of this family hits it.
fn reaction(entry: u32, family_name: u8, family_flags: u64) -> Option<u32> {
    if family_name != SPELL_FAMILY_ROGUE {
        return None;
    }
    let (mask, spell) = match entry {
        7310 => (GARROTE | AMBUSH, 10265),          // Juggler Vein Rupture
        7308 => (FAMILY_FLAG_ROGUE_RUPTURE, 10266), // Lung Puncture
        7307 => (FAMILY_FLAG_ROGUE_EVISCERATE, 10267), // Slush
        7288 => (AMBUSH, 10268),                    // Decimate
        _ => return None,
    };
    (family_flags & mask != 0).then_some(spell)
}

pub(crate) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, spell_id: u32) {
    if target.is_player() || target.dead || !matches!(target.entry, 7288 | 7307 | 7308 | 7310) {
        return;
    }
    let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return;
    };
    let Some(reply) = reaction(target.entry, spell.family_name, spell.family_flags) else {
        return;
    };
    // DoCastSpellIfCan: an ordinary cast, refused while another is in progress.
    let _ = start_creature_spell(
        ctx,
        CreatureSpellStart {
            caster_guid: target.guid,
            caster_level: target.level as u8,
            spell_id: reply,
            mode: CreatureSpellStartMode::Direct,
            target: CreatureSpellTarget::Unit(target.guid),
            interrupt_previous: false,
            admission: CreatureSpellCasterAdmission::Living,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_venture_target_answers_only_its_rogue_attack() {
        const ROGUE: u8 = SPELL_FAMILY_ROGUE;
        // Garrote 703 (0x100), Ambush 8676 (0x0080_0200), Rupture 1943, Eviscerate 2098.
        let (garrote, ambush, rupture, eviscerate) = (0x100, 0x0080_0200, 0x0010_0000, 0x0082_0000);
        assert_eq!(reaction(7310, ROGUE, garrote), Some(10265));
        assert_eq!(reaction(7310, ROGUE, ambush), Some(10265));
        assert_eq!(reaction(7310, ROGUE, rupture), None);
        assert_eq!(reaction(7308, ROGUE, rupture), Some(10266));
        assert_eq!(reaction(7308, ROGUE, garrote), None);
        assert_eq!(reaction(7307, ROGUE, eviscerate), Some(10267));
        assert_eq!(reaction(7307, ROGUE, rupture), None);
        assert_eq!(reaction(7288, ROGUE, ambush), Some(10268));
        assert_eq!(reaction(7288, ROGUE, garrote), None);
        // Another family with the same bits does nothing.
        assert_eq!(reaction(7308, 0, rupture), None);
        assert_eq!(reaction(3, ROGUE, rupture), None);
    }
}
