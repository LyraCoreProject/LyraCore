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

fn modifiers(a: &crate::Aura) -> impl Iterator<Item = (u32, u8)> + use<> {
    let primary =
        (a.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG && a.eff_p1 == 139 && a.eff_p0 > 0)
            .then_some((a.eff_p0 as u32, a.amount.clamp(0, 7) as u8));
    primary
        .into_iter()
        .chain(grants_reaction(a.spell_id, a.effect_id).then_some((SCARLET_CRUSADE, RANK)))
}

pub(crate) fn ranks(ctx: &ReducerContext, guid: u64) -> std::collections::BTreeMap<u32, u8> {
    crate::spell::tables::auras_on(ctx, guid)
        .flat_map(|a| modifiers(&a))
        .collect()
}

pub(crate) fn forced_rank(ctx: &ReducerContext, guid: u64, faction: u32) -> Option<u8> {
    crate::spell::tables::auras_on(ctx, guid)
        .filter_map(|a| modifiers(&a).find_map(|(id, rank)| (id == faction).then_some(rank)))
        .last()
}

fn faction_of(ctx: &ReducerContext, template: u32) -> Option<u32> {
    ctx.db
        .game_faction_template()
        .id()
        .find(template)
        .map(|t| t.faction)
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
    let faction = faction_of(ctx, npc.faction_template)?;
    forced_rank(
        ctx,
        crate::pvp::affecting_character(ctx, character)?.guid,
        faction,
    )
}

fn stop_required(forced: Option<u8>, standing: Option<i32>) -> bool {
    forced
        .or_else(|| standing.map(super::reputation_rank))
        .is_some_and(|rank| rank >= 4)
}

pub(crate) fn changed(ctx: &ReducerContext, aura: &crate::Aura) {
    let guid = aura.target_guid;
    if modifiers(aura).next().is_none()
        || !crate::pass::unit(ctx, guid).is_some_and(|u| u.is_player())
    {
        return;
    }
    crate::aoi::object_reaction_changed(ctx, guid);
    let forced = ranks(ctx, guid);
    let stopped: Vec<_> = modifiers(aura)
        .filter_map(|(id, _)| {
            stop_required(forced.get(&id).copied(), super::reputation(ctx, guid, id)).then_some(id)
        })
        .collect();
    crate::native::reputation::forced_reactions(ctx, guid, forced);
    if stopped.is_empty() {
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
        stop_attacks(ctx, unit, &stopped);
    }
}

// Unit::StopAttackFaction preserves other victims and other sources on each threat list.
fn stop_attacks(ctx: &ReducerContext, guid: u64, stopped: &[u32]) {
    let matches = |id| {
        crate::pass::unit(ctx, id).is_some_and(|u| {
            faction_of(ctx, u.faction_template).is_some_and(|id| stopped.contains(&id))
        })
    };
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
