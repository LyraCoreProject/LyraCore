//! AshbringerAuraScript adds a reaction independent of effect zero's Argent Dawn modifier.
use crate::{
    game_faction_template, game_melee_attack, game_threat, game_world_entity, WorldEntity,
};
use spacetimedb::ReducerContext;

const SCARLET_CRUSADE: u32 = 56;
const RANK: u8 = 7;

fn grants_reaction(spell: u32, effect: u64) -> bool {
    spell == 28282 && effect & 3 == 0
}

// Faction 56 has no reputation slot. The aura itself owns the temporary rank.
pub(crate) fn rank(ctx: &ReducerContext, guid: u64) -> Option<u8> {
    crate::spell::tables::auras_on(ctx, guid)
        .any(|a| grants_reaction(a.spell_id, a.effect_id))
        .then_some(RANK)
}

pub(crate) fn forced_rank(ctx: &ReducerContext, guid: u64, faction: u32) -> Option<u8> {
    if faction == SCARLET_CRUSADE {
        rank(ctx, guid)
    } else {
        None
    }
}

fn scarlet(ctx: &ReducerContext, template: u32) -> bool {
    ctx.db
        .game_faction_template()
        .id()
        .find(template)
        .is_some_and(|t| t.faction == SCARLET_CRUSADE)
}

pub(crate) fn reaction(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    other: &WorldEntity,
) -> Option<u8> {
    let controlled = |u: &WorldEntity| u.is_player() || u.has_character_owner();
    let (character, npc) = match (controlled(unit), controlled(other)) {
        (true, false) => (unit, other),
        (false, true) => (other, unit),
        _ => return None,
    };
    if !scarlet(ctx, npc.faction_template) {
        return None;
    }
    rank(ctx, crate::pvp::affecting_character(ctx, character)?.guid)
}

fn stop_required(forced: Option<u8>, standing: Option<i32>) -> bool {
    forced
        .or_else(|| standing.map(super::reputation_rank))
        .is_some_and(|rank| rank >= 4)
}

pub(crate) fn changed(ctx: &ReducerContext, aura: &crate::Aura) {
    let guid = aura.target_guid;
    if !grants_reaction(aura.spell_id, aura.effect_id)
        || !crate::pass::unit(ctx, guid).is_some_and(|u| u.is_player())
    {
        return;
    }
    crate::aoi::object_reaction_changed(ctx, guid);
    let forced = rank(ctx, guid);
    crate::native::reputation::forced_reactions(ctx, guid, forced);
    if !stop_required(forced, super::reputation(ctx, guid, SCARLET_CRUSADE)) {
        return;
    }
    let pet = crate::creatures::pet_of(ctx, guid).map(|p| p.guid);
    let charm = crate::spell::charm::charm_of(ctx, guid).map(|c| c.charmed_guid);
    let guardians: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_owner_guid()
        .filter(guid)
        .filter(|u| crate::creatures::guardian::is_guardian(ctx, u.guid))
        .map(|u| u.guid)
        .collect();
    for unit in std::iter::once(guid)
        .chain(pet)
        .chain(charm)
        .chain(guardians)
    {
        stop_attacks(ctx, unit);
    }
}

// Unit::StopAttackFaction preserves other victims and other sources on each threat list.
fn stop_attacks(ctx: &ReducerContext, guid: u64) {
    let matches = |id| crate::pass::unit(ctx, id).is_some_and(|u| scarlet(ctx, u.faction_template));
    let melee = ctx.db.game_melee_attack();
    if melee
        .attacker_guid()
        .find(guid)
        .is_some_and(|a| matches(a.target_guid))
    {
        crate::combat::stop_attack_for(ctx, guid);
        crate::combat::engage::clear_target(ctx, guid);
        crate::spell::interrupt_non_melee_spells(ctx, guid, 0);
        if crate::pass::unit(ctx, guid).is_some_and(|u| u.is_player()) {
            crate::native::combat::cancel_combat(ctx, guid);
        }
    }
    let attackers: Vec<_> = melee
        .by_target()
        .filter(guid)
        .map(|a| a.attacker_guid)
        .filter(|&id| matches(id))
        .collect();
    for attacker in attackers {
        crate::combat::stop_attack_for(ctx, attacker);
        crate::combat::engage::clear_target(ctx, attacker);
    }
    let threats = ctx.db.game_threat();
    let refs: Vec<_> = threats
        .by_source()
        .filter(guid)
        .filter(|r| matches(r.creature_guid))
        .collect();
    for row in refs {
        threats.id().delete(row.id);
    }
}

#[test]
fn only_ashbringers_first_effect_forces_the_scarlet_reaction() {
    assert!(grants_reaction(28282, 28282 << 2));
    assert!(!grants_reaction(28282, (28282 << 2) | 1));
    assert!(!grants_reaction(28441, 28441 << 2));
}

#[test]
fn ashbringer_stops_on_apply_and_checks_real_standing_on_removal() {
    assert!(stop_required(Some(RANK), Some(-42000)));
    assert!(!stop_required(None, None));
    assert!(!stop_required(None, Some(2999)));
    assert!(stop_required(None, Some(3000)));
}
