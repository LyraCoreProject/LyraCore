//! world_event_wareffort.cpp: the riflemen, both infantries and the Priestesses of the Moon
//! inherit npc_infantrymanAI::JustDied.
use crate::{encounter::dungeons::dialogue, game_world_entity, spell, WorldEntity};
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use spacetimedb::ReducerContext;

pub(super) const TAUREN_RIFLEMAN: u32 = 15855;
const ORGRIMMAR_INFANTRY: u32 = 15853;
const IRONFORGE_INFANTRY: u32 = 15861;
const PRIESTESS: u32 = 15634;
const SAURFANG: u32 = 14720;
const VENGEANCE: u32 = 26331;

/// The entries whose script derives from npc_infantrymanAI.
pub(super) fn infantry(entry: u32) -> bool {
    matches!(
        entry,
        TAUREN_RIFLEMAN | ORGRIMMAR_INFANTRY | IRONFORGE_INFANTRY | PRIESTESS
    )
}

pub(super) fn infantry_died(ctx: &ReducerContext, guid: u64) {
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
fn every_infantryman_script_calls_on_saurfang() {
    for entry in [15855, 15853, 15861, 15634] {
        assert!(infantry(entry));
    }
    assert!(!infantry(SAURFANG));
    assert!(!infantry(15854));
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
