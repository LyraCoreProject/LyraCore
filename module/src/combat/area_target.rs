//! The checks of vmangos `IsValidAttackTarget` and `IsImmuneToAoe` for an area spell.

use lyracore_shared::constants::unit_flags::{NOT_SELECTABLE, TAXI_FLIGHT};
use lyracore_shared::spell::taxonomy::TOTEM_TYPE;
use spacetimedb::ReducerContext;

use crate::pvp::Combatant;
use crate::{game_creature_template, game_faction_template, WorldEntity};

// vmangos ReputationRank.
const REP_HOSTILE: u8 = 1;
const REP_NEUTRAL: u8 = 3;
const REP_FRIENDLY: u8 = 4;

// vmangos UnitDefines.h flags that `Unit::IsTargetableBy` refuses a harmful spell on.
const UNIT_FLAG_SPAWNING: u32 = 0x0000_0002;
const UNIT_FLAG_NOT_ATTACKABLE_1: u32 = 0x0000_0080;
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
const UNIT_FLAG_NON_ATTACKABLE_2: u32 = 0x0001_0000;
const UNTARGETABLE: u32 = UNIT_FLAG_SPAWNING
    | UNIT_FLAG_NOT_ATTACKABLE_1
    | UNIT_FLAG_NON_ATTACKABLE_2
    | NOT_SELECTABLE
    | TAXI_FLIGHT;

/// Whether a harmful area spell of `caster`, instant or a Ground Area, harms `target`.
pub(crate) fn area_may_harm(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    valid_attack_target(ctx, caster, target) && !immune_to_area(ctx, target)
}

/// vmangos IsValidAttackTarget without the area spell immunity check.
pub(crate) fn valid_attack_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    let by = crate::pvp::affecting_character(ctx, caster);
    let of = crate::pvp::affecting_character(ctx, target);
    if !targetable_by(
        (caster.unit_flags, by.is_some()),
        (target.unit_flags, of.is_some()),
    ) || (target.is_player() && target.godmode)
    {
        return false;
    }
    let pvp_rivals = rivals(ctx, by, of);
    let to_target = reaction(ctx, (caster, by), (target, of), pvp_rivals);
    let to_caster = reaction(ctx, (target, of), (caster, by), pvp_rivals);
    attack_allowed(by, of, to_target, to_caster, pvp_rivals)
}

/// The unit flags of vmangos `Unit::IsTargetableBy` that refuse a harmful spell, single or area.
pub(crate) fn flags_allow_harm(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    targetable_by(
        (
            caster.unit_flags,
            crate::pvp::affecting_character(ctx, caster).is_some(),
        ),
        (
            target.unit_flags,
            crate::pvp::affecting_character(ctx, target).is_some(),
        ),
    )
}

/// vmangos `SPELL_TARGETS_FRIENDLY`: whether a friendly area spell of `caster` helps `target`.
pub(crate) fn area_may_help(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    let to_target = reaction_to(ctx, caster, target);
    help_allowed(
        same_master(
            (caster.guid, caster.owner_guid),
            (target.guid, target.owner_guid),
        ),
        to_target,
    )
}

/// Directional unit reaction shared by assistance checks and condition 44.
pub(crate) fn reaction_to(ctx: &ReducerContext, from: &WorldEntity, to: &WorldEntity) -> u8 {
    let by = crate::pvp::affecting_character(ctx, from);
    let of = crate::pvp::affecting_character(ctx, to);
    reaction(ctx, (from, by), (to, of), rivals(ctx, by, of))
}

/// Two Characters a started Duel or an arena area makes hostile.
fn rivals(ctx: &ReducerContext, by: Option<Combatant>, of: Option<Combatant>) -> bool {
    matches!(
        (by, of),
        (Some(by), Some(of)) if crate::duel::active_opponents(ctx, by.guid, of.guid)
            || crate::pvp::ffa_rivals(ctx, by, of)
    )
}

/// vmangos `GetReactionTo` is friendly to the unit's owner and to the owner's other units.
fn same_master((guid, owner): (u64, u64), (other, other_owner): (u64, u64)) -> bool {
    let master = |guid: u64, owner: u64| if owner != 0 { owner } else { guid };
    master(guid, owner) == master(other, other_owner)
}

fn help_allowed(same_master: bool, to_target: u8) -> bool {
    same_master || to_target >= REP_FRIENDLY
}

/// vmangos `Unit::IsTargetableBy` for harm; each side is (unit flags, controlled by a Character).
pub(crate) fn targetable_by(
    (caster_flags, caster_player): (u32, bool),
    (target_flags, target_player): (u32, bool),
) -> bool {
    let immune_to = |player: bool| {
        if player {
            UNIT_FLAG_IMMUNE_TO_PLAYER
        } else {
            UNIT_FLAG_IMMUNE_TO_NPC
        }
    };
    target_flags & (UNTARGETABLE | immune_to(caster_player)) == 0
        && caster_flags & immune_to(target_player) == 0
}

/// vmangos `Creature::IsImmuneToAoe`: a totem, or a template with `CREATURE_IMMUNITY_AOE`.
pub(crate) fn immune_to_area(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    use crate::creatures::catalogue::game_creature_defense;
    !unit.is_player()
        && (is_totem(ctx, unit)
            || ctx
                .db
                .game_creature_defense()
                .entry()
                .find(unit.entry)
                .is_some_and(|defense| defense.immune_to_area))
}

pub(crate) fn is_totem(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    // EffectSummonTotem creates the totem subtype even for a type-10 template (e.g. 14987).
    !unit.is_player()
        && ((unit.owner_guid != 0
            && crate::creatures::eventai::mobility::totem_slot(ctx, unit.guid).is_some())
            || ctx
                .db
                .game_creature_template()
                .entry()
                .find(unit.entry)
                .is_some_and(|template| template.creature_type == TOTEM_TYPE))
}

fn reaction(
    ctx: &ReducerContext,
    (from, from_side): (&WorldEntity, Option<Combatant>),
    (to, to_side): (&WorldEntity, Option<Combatant>),
    rivals: bool,
) -> u8 {
    if let Some(rank) = crate::reputation::ashbringer::reaction(ctx, from, to) {
        return rank;
    }
    match (from_side, to_side) {
        (Some(a), Some(b)) if a.guid == b.guid => return REP_FRIENDLY,
        (Some(_), Some(_)) if rivals => return REP_HOSTILE,
        (Some(character), None) => {
            if let Some((_, at_war)) = reputation_with(ctx, character.guid, to) {
                return toward_reputation_faction(at_war);
            }
        }
        (None, Some(character)) => {
            if let Some((rank, at_war)) = reputation_with(ctx, character.guid, from) {
                return from_reputation_faction(rank, at_war);
            }
        }
        _ => {}
    }
    template_reaction(
        crate::faction::is_hostile(ctx, from.faction_template, to.faction_template),
        crate::faction::is_friendly(ctx, from.faction_template, to.faction_template)
            || crate::faction::is_friendly(ctx, to.faction_template, from.faction_template),
    )
}

/// The Character's rank with the unit's faction and whether it is at war, for a reputation faction.
fn reputation_with(
    ctx: &ReducerContext,
    character_guid: u64,
    unit: &WorldEntity,
) -> Option<(u8, bool)> {
    let faction = ctx
        .db
        .game_faction_template()
        .id()
        .find(unit.faction_template)?
        .faction;
    crate::reputation::rank_and_war(ctx, character_guid, faction)
}

/// A Character sees a reputation faction as hostile only at war.
fn toward_reputation_faction(at_war: bool) -> u8 {
    if at_war {
        REP_HOSTILE
    } else {
        REP_FRIENDLY
    }
}

/// A reputation faction sees a Character by rank, at most neutral when the Character is at war.
fn from_reputation_faction(rank: u8, at_war: bool) -> u8 {
    if at_war {
        rank.min(REP_NEUTRAL)
    } else {
        rank
    }
}

fn template_reaction(hostile: bool, friendly: bool) -> u8 {
    if hostile {
        REP_HOSTILE
    } else if friendly {
        REP_FRIENDLY
    } else {
        REP_NEUTRAL
    }
}

/// vmangos `IsValidAttackTarget` on both reactions, plus the patch 1.7 rule for Characters, which
/// `CanAttackWithoutEnablingPvP` waives for Duel and FFA PvP `rivals`.
fn attack_allowed(
    by: Option<Combatant>,
    of: Option<Combatant>,
    to_target: u8,
    to_caster: u8,
    rivals: bool,
) -> bool {
    match (by, of) {
        (None, None) => to_target <= REP_HOSTILE || to_caster <= REP_HOSTILE,
        _ if to_target > REP_NEUTRAL || to_caster > REP_NEUTRAL => false,
        (Some(by), Some(of)) => rivals || (by.flagged && of.flagged),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASTER: u64 = 1;
    const OTHER: u64 = 2;
    const REP_HONORED: u8 = 5;

    fn character(guid: u64, flagged: bool) -> Option<Combatant> {
        Some(Combatant {
            guid,
            flagged,
            ffa: false,
        })
    }

    fn neutral() -> u8 {
        template_reaction(false, false)
    }

    fn hostile() -> u8 {
        template_reaction(true, false)
    }

    #[test]
    fn a_characters_area_spares_a_neutral_town_guard_when_not_at_war() {
        // Booty Bay and Gadgetzan guards: a reputation faction at Neutral.
        let caster = character(CASTER, false);
        assert!(!attack_allowed(
            caster,
            None,
            toward_reputation_faction(false),
            from_reputation_faction(REP_NEUTRAL, false),
            false
        ));
    }

    #[test]
    fn a_characters_area_harms_a_reputation_faction_it_is_at_war_with() {
        let caster = character(CASTER, false);
        assert!(attack_allowed(
            caster,
            None,
            toward_reputation_faction(true),
            from_reputation_faction(REP_HONORED, true),
            false
        ));
    }

    #[test]
    fn a_characters_area_harms_a_neutral_creature_without_reputation() {
        assert!(attack_allowed(
            character(CASTER, false),
            None,
            neutral(),
            neutral(),
            false
        ));
    }

    #[test]
    fn a_creatures_area_spares_a_creature_neutral_to_it() {
        // A critter beside a hostile creature's Poison Cloud, or a unit without a faction template.
        assert!(!attack_allowed(None, None, neutral(), neutral(), false));
    }

    #[test]
    fn a_creatures_area_harms_a_creature_hostile_in_either_direction() {
        assert!(attack_allowed(None, None, hostile(), neutral(), false));
        assert!(attack_allowed(None, None, neutral(), hostile(), false));
    }

    #[test]
    fn an_area_never_harms_a_friendly_unit() {
        let friendly = template_reaction(false, true);
        assert!(!attack_allowed(
            None,
            character(OTHER, true),
            neutral(),
            friendly,
            false
        ));
    }

    #[test]
    fn an_unflagged_characters_area_spares_a_flagged_enemy_character() {
        assert!(!attack_allowed(
            character(CASTER, false),
            character(OTHER, true),
            hostile(),
            hostile(),
            false
        ));
    }

    #[test]
    fn a_flagged_characters_area_harms_a_flagged_enemy_character() {
        assert!(attack_allowed(
            character(CASTER, true),
            character(OTHER, true),
            hostile(),
            hostile(),
            false
        ));
    }

    #[test]
    fn an_area_passes_over_a_unit_that_is_not_attackable_or_not_selectable() {
        for flags in [
            UNIT_FLAG_SPAWNING,
            UNIT_FLAG_NOT_ATTACKABLE_1,
            UNIT_FLAG_NON_ATTACKABLE_2,
            NOT_SELECTABLE,
            TAXI_FLIGHT,
        ] {
            assert!(!targetable_by((0, true), (flags, false)), "{flags:#x}");
            assert!(!targetable_by((0, false), (flags, false)), "{flags:#x}");
        }
        assert!(targetable_by((0, true), (0, false)));
    }

    #[test]
    fn a_unit_immune_to_players_is_spared_only_by_a_player_controlled_caster() {
        assert!(!targetable_by(
            (0, true),
            (UNIT_FLAG_IMMUNE_TO_PLAYER, false)
        ));
        assert!(targetable_by(
            (0, false),
            (UNIT_FLAG_IMMUNE_TO_PLAYER, false)
        ));
        assert!(!targetable_by((0, false), (UNIT_FLAG_IMMUNE_TO_NPC, false)));
        assert!(targetable_by((0, true), (UNIT_FLAG_IMMUNE_TO_NPC, false)));
    }

    #[test]
    fn a_caster_immune_to_players_or_creatures_cannot_harm_them() {
        assert!(!targetable_by(
            (UNIT_FLAG_IMMUNE_TO_PLAYER, false),
            (0, true)
        ));
        assert!(targetable_by(
            (UNIT_FLAG_IMMUNE_TO_PLAYER, false),
            (0, false)
        ));
        assert!(!targetable_by((UNIT_FLAG_IMMUNE_TO_NPC, false), (0, false)));
        assert!(targetable_by((UNIT_FLAG_IMMUNE_TO_NPC, false), (0, true)));
    }

    #[test]
    fn a_friendly_area_helps_a_reputation_faction_only_while_not_at_war() {
        assert!(help_allowed(false, toward_reputation_faction(false)));
        assert!(!help_allowed(false, toward_reputation_faction(true)));
        assert!(help_allowed(
            false,
            from_reputation_faction(REP_HONORED, false)
        ));
        assert!(!help_allowed(
            false,
            from_reputation_faction(REP_HONORED, true)
        ));
    }

    #[test]
    fn a_friendly_area_helps_a_friendly_unit_but_not_a_neutral_one() {
        assert!(help_allowed(false, template_reaction(false, true)));
        assert!(!help_allowed(false, neutral()));
        assert!(!help_allowed(false, hostile()));
    }

    #[test]
    fn a_creatures_friendly_area_helps_its_owner_and_its_owners_other_units() {
        const OWNER: u64 = 9;
        assert!(same_master((5, OWNER), (OWNER, 0)));
        assert!(same_master((OWNER, 0), (5, OWNER)));
        assert!(same_master((5, OWNER), (6, OWNER)));
        assert!(!same_master((5, 0), (6, 0)));
        assert!(help_allowed(true, neutral()));
    }

    #[test]
    fn an_unflagged_characters_area_harms_its_duel_opponent() {
        assert!(attack_allowed(
            character(CASTER, false),
            character(OTHER, false),
            REP_HOSTILE,
            REP_HOSTILE,
            true
        ));
    }
}
