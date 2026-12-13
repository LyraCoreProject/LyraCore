//! npc_target_dummyAI uses the guardian's existing lifetime check. Unlike a timed
//! unsummon, the first update strictly past fifteen seconds must leave a corpse.
use crate::spell::{
    CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode, CreatureSpellTarget,
};
use crate::WorldEntity;
use lyracore_shared::constants::{creature_traits, unit_flags};
use spacetimedb::ReducerContext;

pub(super) const DEATH_MS: u32 = 15_000 + 1;

pub(crate) fn summon_entry(spell: u32) -> Option<u32> {
    Some(match spell {
        4071 => 2673,
        4072 => 2674,
        19805 => 12426,
        27661 => 16111,
        _ => return None,
    })
}

fn spells(entry: u32) -> Option<(u32, u32)> {
    Some(match entry {
        // Love Fool takes the default case of npc_target_dummyAI.
        2673 | 16111 => (4044, 4507),
        2674 => (4048, 4092),
        12426 => (19809, 4092),
        _ => return None,
    })
}

pub(super) fn is_dummy(entry: u32) -> bool {
    spells(entry).is_some()
}

pub(super) fn prepare(entity: &mut WorldEntity) {
    if is_dummy(entity.entry) {
        entity.traits |= creature_traits::SESSILE | creature_traits::NO_MELEE;
        // Only the engineering items have TargetDummyScript::OnSummon.
        // The guardian already inherited its owner's faction.
        if entity.owner_guid != 0 && entity.entry != 16111 {
            entity.unit_flags = unit_flags::PLAYER_CONTROLLED;
        }
    }
}

pub(super) fn on_spawn(ctx: &ReducerContext, entity: &WorldEntity) {
    let Some((passive, effect)) = spells(entity.entry) else {
        return;
    };
    crate::spell::cast::resolve::apply_script_auras(ctx, passive, entity.guid, entity, true);
    let request = CreatureSpellStart {
        caster_guid: entity.guid,
        caster_level: entity.level as u8,
        spell_id: effect,
        mode: CreatureSpellStartMode::Direct,
        target: CreatureSpellTarget::Unit(entity.guid),
        interrupt_previous: false,
        admission: CreatureSpellCasterAdmission::Living,
    };
    if let Err(reason) = crate::spell::start_creature_spell(ctx, request) {
        spacetimedb::log::warn!(
            "target dummy {} spawn spell {effect}: {reason}",
            entity.guid
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_love_fool_gets_the_basic_dummys_spells_but_keeps_its_flags() {
        for (spell, entry, passive, effect) in [
            (4071, 2673, 4044, 4507),
            (4072, 2674, 4048, 4092),
            (19805, 12426, 19809, 4092),
            (27661, 16111, 4044, 4507),
        ] {
            assert_eq!(summon_entry(spell), Some(entry));
            assert_eq!(spells(entry), Some((passive, effect)));
            let mut unit = WorldEntity {
                entry,
                owner_guid: 99,
                unit_flags: 1,
                ..WorldEntity::blank(1, 0, 0, [0.; 4])
            };
            prepare(&mut unit);
            assert_eq!(
                unit.unit_flags,
                if entry == 16111 {
                    1
                } else {
                    unit_flags::PLAYER_CONTROLLED
                }
            );
            assert_ne!(unit.traits & creature_traits::SESSILE, 0);
            assert_ne!(unit.traits & creature_traits::NO_MELEE, 0);
        }
        assert_eq!(summon_entry(5200), None);
        assert!(!is_dummy(636));
    }
}
