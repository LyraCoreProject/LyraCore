//! Shared player cast checks from vmangos d9173eca Spell::prepare and CheckCast.
use crate::spell::{CastGateRefusal, CastRefusalReason as R, SPELL_ATTR_PASSIVE};
use crate::{Spell, WorldEntity};
use lyracore_shared::battleground::status;
use spacetimedb::ReducerContext;

fn preparation_error(spell: u32, pending: bool) -> Option<R> {
    if pending {
        Some(R::SpellInProgress)
    }
    // The sole spell_disabled entry in the patch 10 World.
    else if spell == 21563 {
        Some(R::SpellUnavailable)
    } else {
        None
    }
}

pub(crate) fn prepare(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) -> Result<(), CastGateRefusal> {
    use crate::game_pending_cast;
    if let Some(reason) = preparation_error(
        spell.spell_id,
        ctx.db
            .game_pending_cast()
            .by_caster()
            .filter(caster.guid)
            .next()
            .is_some(),
    ) {
        return Err(CastGateRefusal::other(reason, "cannot prepare this spell"));
    }
    super::resolve::check_standing(caster, spell)
}

pub(crate) fn needs_dismount(attributes: u32) -> bool {
    attributes & (SPELL_ATTR_PASSIVE | 0x0100_0000) == 0
}

fn requires_own_tap(attributes_ex_2: u32, player: bool, creature: bool) -> bool {
    player && creature && attributes_ex_2 & 0x40 != 0
}

pub(super) fn tap(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    spell: &Spell,
) -> Result<(), CastGateRefusal> {
    use crate::loot::tag::{live_loot_tag_eligibility, LiveLootTagEligibility};
    if requires_own_tap(
        spell.attributes_ex_2,
        caster.is_player(),
        !target.is_player(),
    ) && live_loot_tag_eligibility(ctx, target.guid, caster.guid)
        == LiveLootTagEligibility::Foreign
    {
        return Err(CastGateRefusal::other(
            R::CantCastOnTapped,
            "another player has tapped this creature",
        ));
    }
    Ok(())
}

// SpellMgr::ListMorePowerfulSpells compares only later entries in POWERFULL_CHAIN.
// Imported power_rank is group_spell_id + 1. Zero denotes a synthetic group.
fn stronger(rank: u32, other: u32) -> bool {
    rank != 0 && other > rank
}

pub(super) fn aura_strength(
    ctx: &ReducerContext,
    target: u64,
    spell: u32,
) -> Result<(), CastGateRefusal> {
    use crate::spell::stacking::{
        game_spell_group, game_spell_group_rule, RULE_EXCLUSIVE_STRONGER,
    };
    let groups = ctx.db.game_spell_group();
    for member in groups.by_spell().filter(spell) {
        if member.power_rank == 0
            || !ctx
                .db
                .game_spell_group_rule()
                .group_id()
                .find(member.group_id)
                .is_some_and(|r| r.rule == RULE_EXCLUSIVE_STRONGER)
        {
            continue;
        }
        if groups.by_group().filter(member.group_id).any(|other| {
            stronger(member.power_rank, other.power_rank)
                && crate::spell::has_aura(ctx, target, other.spell_id)
        }) {
            return Err(CastGateRefusal::other(
                R::AuraBounced,
                "a more powerful spell is already active",
            ));
        }
    }
    Ok(())
}

fn battleground(spell: u32, only_bg: bool, map: u32, phase: Option<u32>) -> Option<R> {
    if only_bg && phase.is_none() {
        return Some(R::OnlyBattlegrounds);
    }
    match spell {
        22563 | 22564 | 23538 | 23539
            if map != 30 || phase.is_none_or(|s| s == status::WAIT_JOIN) =>
        {
            Some(R::RequiresArea)
        }
        23333 | 23335 if map != 489 || phase.is_none() => Some(R::RequiresArea),
        2584 if phase.is_none() => Some(R::OnlyBattlegrounds),
        22011 | 22012 | 24171 if !matches!(map, 30 | 489 | 529) => Some(R::OnlyBattlegrounds),
        _ => None,
    }
}

fn aura_fits(aura: i32, player: Option<u64>, held: impl FnOnce(u64, u32) -> bool) -> bool {
    aura == 0 || player.is_some_and(|p| held(p, aura.unsigned_abs()) == (aura > 0))
}

pub(super) fn location(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) -> Result<(), CastGateRefusal> {
    use crate::game_area;
    use crate::spell::tables::game_spell_area;
    let player = if caster.is_player() {
        Some(caster.guid)
    } else {
        caster.has_character_owner().then_some(caster.owner_guid)
    };
    let id = spell.spell_id;
    let only_bg = spell.attributes_ex_3 & 0x800 != 0;
    let special = matches!(
        id,
        22563 | 22564 | 23538 | 23539 | 23333 | 23335 | 2584 | 22011 | 22012 | 24171
    );
    if only_bg || special {
        let phase = player
            .and_then(|p| crate::battleground::participation(ctx, p))
            .and_then(|(bg, p)| p.entered.then_some(u32::from(bg.status)));
        if let Some(reason) = battleground(id, only_bg, caster.map_id, phase) {
            return Err(CastGateRefusal::other(
                reason,
                "spell requires a battleground",
            ));
        }
        if special {
            return Ok(());
        }
    }
    let table = ctx.db.game_spell_area();
    let index = table.by_spell();
    let mut rows = index.filter(id).peekable();
    if rows.peek().is_none() {
        return Ok(());
    }
    let at = crate::world::position(ctx, caster);
    let area = crate::terrain::area_id_at(ctx, caster.map_id, at.x, at.y);
    let zone = area
        .and_then(|a| ctx.db.game_area().id().find(a))
        .map_or(caster.zone_id, |a| crate::terrain::zone_of(&a));
    if rows.any(|r| {
        (r.area_id == zone || Some(r.area_id) == area)
            && aura_fits(r.aura_spell, player, |p, a| {
                crate::spell::has_aura(ctx, p, a)
            })
    }) {
        Ok(())
    } else {
        Err(CastGateRefusal::other(
            R::RequiresArea,
            "spell requires another area or aura",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_preparing_spell_precedes_the_disabled_spell_check() {
        assert_eq!(preparation_error(21563, true), Some(R::SpellInProgress));
        assert_eq!(preparation_error(1, true), Some(R::SpellInProgress));
    }
    #[test]
    fn command_is_disabled_in_the_pinned_world() {
        assert_eq!(preparation_error(21563, false), Some(R::SpellUnavailable));
        assert_eq!(preparation_error(21564, false), None);
    }
    #[test]
    fn power_chains_bounce_only_strictly_weaker_members() {
        assert!(stronger(1, 2));
        assert!(!stronger(2, 2));
        assert!(!stronger(2, 1));
        assert!(!stronger(0, 2));
    }
    #[test]
    fn only_flagged_player_casts_on_creatures_check_the_tap() {
        assert!(requires_own_tap(64, true, true));
        assert!(!requires_own_tap(64, false, true));
        assert!(!requires_own_tap(64, true, false));
        assert!(!requires_own_tap(0, true, true));
    }
    #[test]
    fn area_requirements_allow_both_positive_and_negative_aura_conditions() {
        assert!(aura_fits(9, Some(1), |p, id| p == 1 && id == 9));
        assert!(aura_fits(-9, Some(1), |_, _| false));
        assert!(!aura_fits(-9, None, |_, _| false));
    }
    #[test]
    fn battleground_recall_requires_a_member_past_preparation() {
        assert_eq!(
            battleground(22563, false, 30, Some(status::WAIT_JOIN)),
            Some(R::RequiresArea)
        );
        assert_eq!(
            battleground(22563, false, 30, Some(status::IN_PROGRESS)),
            None
        );
        assert_eq!(battleground(23333, false, 489, None), Some(R::RequiresArea));
        assert_eq!(battleground(1, true, 30, None), Some(R::OnlyBattlegrounds));
        assert_eq!(battleground(22012, false, 529, None), None);
    }
    #[test]
    fn passive_and_mount_compatible_spells_leave_the_rider_mounted() {
        assert!(!needs_dismount(SPELL_ATTR_PASSIVE));
        assert!(!needs_dismount(0x0100_0000));
        assert!(needs_dismount(0));
    }
}
