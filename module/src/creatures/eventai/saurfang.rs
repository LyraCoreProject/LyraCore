//! world_event_wareffort.cpp, npc_orgrimmar_riflemanAI inherits npc_infantrymanAI::JustDied.
use crate::{encounter::dungeons::dialogue, game_world_entity, spell, WorldEntity};
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use spacetimedb::ReducerContext;

pub(super) const TAUREN_RIFLEMAN: u32 = 15855;
const SAURFANG: u32 = 14720;
const VENGEANCE: u32 = 26331;

pub(super) fn rifleman_died(ctx: &ReducerContext, guid: u64) {
    let units = ctx.db.game_world_entity();
    let Some(rifleman) = units.guid().find(guid) else {
        return;
    };
    // FindNearestCreature picks a living speaker before checking combat or aura state.
    let Some(saurfang) = super::scourge::nearby(ctx, &rifleman, SAURFANG, 30)
        .first()
        .and_then(|&id| units.guid().find(id))
    else {
        return;
    };
    let Some(cast) = vengeance(&saurfang, spell::has_aura(ctx, saurfang.guid, VENGEANCE)) else {
        return;
    };
    crate::creatures::ignatz::say_to(ctx, saurfang.guid, 11525, guid);
    dialogue::say_to(
        ctx,
        saurfang,
        if ctx.random::<bool>() { 11526 } else { 11529 },
        guid,
    );
    let _ = spell::start_creature_spell(ctx, cast);
}

fn vengeance(saurfang: &WorldEntity, has_vengeance: bool) -> Option<spell::CreatureSpellStart> {
    (saurfang.unit_flags & IN_COMBAT != 0 && !has_vengeance).then_some(spell::CreatureSpellStart {
        caster_guid: saurfang.guid,
        caster_level: saurfang.level as u8,
        spell_id: VENGEANCE,
        mode: spell::CreatureSpellStartMode::Direct,
        target: spell::CreatureSpellTarget::Unit(saurfang.guid),
        interrupt_previous: false,
        admission: spell::CreatureSpellCasterAdmission::Living,
    })
}

#[test]
fn only_fighting_saurfang_without_vengeance_attempts_a_direct_self_cast() {
    let mut speaker = WorldEntity::blank(42, 1, 0, [0.0; 4]);
    speaker.entry = SAURFANG;
    assert!(vengeance(&speaker, false).is_none());
    speaker.unit_flags |= IN_COMBAT;
    assert!(vengeance(&speaker, true).is_none());
    let cast = vengeance(&speaker, false).unwrap();
    assert_eq!(cast.spell_id, 26331);
    assert_eq!(cast.caster_guid, 42);
    assert_eq!(cast.target, spell::CreatureSpellTarget::Unit(42));
    assert_eq!(cast.mode, spell::CreatureSpellStartMode::Direct);
    assert_eq!(cast.admission, spell::CreatureSpellCasterAdmission::Living);
    assert!(!cast.interrupt_previous);
}
