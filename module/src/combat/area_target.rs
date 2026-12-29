//! The checks of vmangos `IsValidAttackTarget` and `IsImmuneToAoe` for an area spell.

use lyracore_shared::constants::unit_flags::{
    IMMUNE_TO_NPC, IMMUNE_TO_PLAYER, NOT_ATTACKABLE_1, NOT_SELECTABLE, SPAWNING, TAXI_FLIGHT,
};
use lyracore_shared::spell::taxonomy::TOTEM_TYPE;
use spacetimedb::ReducerContext;

use crate::pvp::Combatant;
use crate::{game_creature_template, game_faction_template, WorldEntity};

// vmangos ReputationRank.
const REP_HOSTILE: u8 = 1;
const REP_NEUTRAL: u8 = 3;
const REP_FRIENDLY: u8 = 4;

// vmangos UnitDefines.h flags that `Unit::IsTargetableBy` refuses a harmful spell on.
const UNIT_FLAG_NON_ATTACKABLE_2: u32 = 0x0001_0000;
const UNTARGETABLE: u32 =
    SPAWNING | NOT_ATTACKABLE_1 | UNIT_FLAG_NON_ATTACKABLE_2 | NOT_SELECTABLE | TAXI_FLIGHT;

/// Whether a harmful area spell of `caster`, instant or a Ground Area, harms `target`.
pub(crate) fn area_may_harm(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    AreaAttack::new(ctx, caster).may_harm(target, false)
}

/// vmangos IsValidAttackTarget without the area spell immunity check.
pub(crate) fn valid_attack_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    AreaAttack::new(ctx, caster).valid_target(target, false)
}

/// One read-only target selection. A hit can end a Duel or change the caster's controller.
pub(crate) struct AreaAttack<'a> {
    ctx: &'a ReducerContext,
    caster: &'a WorldEntity,
    by: Option<Combatant>,
    opponent: std::cell::OnceCell<Option<u64>>,
}

impl<'a> AreaAttack<'a> {
    pub(crate) fn new(ctx: &'a ReducerContext, caster: &'a WorldEntity) -> Self {
        Self {
            ctx,
            caster,
            by: crate::pvp::affecting_character(ctx, caster),
            opponent: Default::default(),
        }
    }

    pub(crate) fn may_harm(&self, target: &WorldEntity, hostile_only: bool) -> bool {
        self.valid_target(target, hostile_only)
            && !creature_template_blocks_area(self.ctx, target)
            && (!is_totem(self.ctx, target)
                || crate::duel::opposing_units(self.ctx, self.caster, target))
    }

    fn valid_target(&self, target: &WorldEntity, hostile_only: bool) -> bool {
        let (ctx, caster, by) = (self.ctx, self.caster, self.by);
        let of = crate::pvp::affecting_character(ctx, target);
        if !targetable_by(
            (caster.unit_flags, by.is_some()),
            (target.unit_flags, of.is_some()),
        ) {
            return false;
        }
        let rivals = match (by, of) {
            (Some(a), Some(b)) if a.guid != b.guid => {
                let opponent = self.opponent.get_or_init(|| {
                    crate::duel::active_duel_of(ctx, a.guid)
                        .map(|duel| crate::duel::opponent_in(&duel, a.guid))
                });
                *opponent == Some(b.guid) || crate::pvp::ffa_rivals(ctx, a, b)
            }
            _ => false,
        };
        attack_allowed(by, of, rivals, hostile_only, || {
            (
                reaction(ctx, (caster, by), (target, of), rivals),
                reaction(ctx, (target, of), (caster, by), rivals),
            )
        }) && (!target.is_player() || player_allows_harm(ctx, target, true))
    }
}

fn player_allows_harm(ctx: &ReducerContext, player: &WorldEntity, area: bool) -> bool {
    !player.gm_invisible
        && harmful_target(
            player.player_flags,
            crate::native::cinematic_active(ctx, player.guid),
            area,
            crate::time::now_micros(ctx),
            player.undetectable_until_ms.saturating_mul(1000),
        )
}

fn harmful_target(
    flags: u32,
    cinematic: bool,
    area: bool,
    now: u64,
    undetectable_until: u64,
) -> bool {
    flags & lyracore_shared::constants::player_flags::GM == 0
        && !cinematic
        && (area || now >= undetectable_until)
}

/// The unit flags and player state of vmangos `Unit::IsTargetableBy` for harmful spells.
pub(crate) fn spell_targetable(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    area: bool,
) -> bool {
    (!target.is_player() || player_allows_harm(ctx, target, area))
        && flags_allow_harm(ctx, caster, target)
}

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
    if !flags_allow_help(ctx, caster, target)
        || !super::engage::pvp_permits_help(ctx, caster, target)
    {
        return false;
    }
    let to_target = reaction_to(ctx, caster, target);
    help_allowed(
        same_master(
            (caster.guid, caster.owner_guid),
            (target.guid, target.owner_guid),
        ),
        to_target,
    )
}

pub(crate) fn object_may_help(target: &WorldEntity) -> bool {
    target.unit_flags & UNIT_FLAG_NON_ATTACKABLE_2 == 0
}

pub(crate) fn flags_allow_help(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    object_may_help(target)
        && (target.unit_flags & IMMUNE_TO_PLAYER == 0
            || crate::pvp::affecting_character(ctx, caster).is_none())
}

/// Directional unit reaction shared by assistance checks and condition 44.
pub(crate) fn reaction_to(ctx: &ReducerContext, from: &WorldEntity, to: &WorldEntity) -> u8 {
    let by = crate::pvp::affecting_character(ctx, from);
    let of = crate::pvp::affecting_character(ctx, to);
    reaction(ctx, (from, by), (to, of), rivals(ctx, by, of))
}

/// vmangos `WorldObject::IsFriendlyTo`.
pub(crate) fn is_friendly_to(ctx: &ReducerContext, from: &WorldEntity, to: &WorldEntity) -> bool {
    reaction_to(ctx, from, to) >= REP_FRIENDLY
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
            IMMUNE_TO_PLAYER
        } else {
            IMMUNE_TO_NPC
        }
    };
    target_flags & (UNTARGETABLE | immune_to(caster_player)) == 0
        && caster_flags & immune_to(target_player) == 0
}

/// vmangos `Creature::IsImmuneToAoe`: a totem, or a template with `CREATURE_IMMUNITY_AOE`.
pub(crate) fn immune_to_area(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    is_totem(ctx, unit) || creature_template_blocks_area(ctx, unit)
}

fn creature_template_blocks_area(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    use crate::creatures::catalogue::game_creature_defense;
    !unit.is_player()
        && ctx
            .db
            .game_creature_defense()
            .entry()
            .find(unit.entry)
            .is_some_and(|defense| defense.immune_to_area)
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
    if from.guid == to.guid || same_master((from.guid, from.owner_guid), (to.guid, to.owner_guid)) {
        return REP_FRIENDLY;
    }
    let active_gm = |guid| {
        crate::pass::unit(ctx, guid).is_some_and(|player| {
            player.player_flags & lyracore_shared::constants::player_flags::GM != 0
        })
    };
    if from_side
        .or(to_side)
        .is_some_and(|character| active_gm(character.guid))
    {
        return REP_NEUTRAL;
    }
    faction_reaction(
        ctx,
        (from.faction_template, from_side),
        (to.faction_template, to_side),
        rivals,
    )
}

/// GameObjects participate in the same directional faction and reputation checks as units.
pub(crate) fn faction_reaction(
    ctx: &ReducerContext,
    (from, from_side): (u32, Option<Combatant>),
    (to, to_side): (u32, Option<Combatant>),
    rivals: bool,
) -> u8 {
    match (from_side, to_side) {
        (Some(a), Some(b)) if a.guid == b.guid => return REP_FRIENDLY,
        (Some(_), Some(_)) if rivals => return REP_HOSTILE,
        (Some(a), Some(b)) if crate::group::same_group(ctx, a.guid, b.guid) => return REP_FRIENDLY,
        (Some(character), None) => {
            if let Some(rank) = character_reaction(ctx, character.guid, to) {
                return rank;
            }
        }
        (None, Some(character)) => {
            if let Some(template) = ctx.db.game_faction_template().id().find(from) {
                if contested(ctx, character.guid, template.flags) {
                    return REP_HOSTILE;
                }
                if let Some(rank) = crate::reputation::ashbringer::forced_rank(
                    ctx,
                    character.guid,
                    template.faction,
                ) {
                    return rank;
                }
                if let Some((rank, at_war)) =
                    crate::reputation::rank_and_war(ctx, character.guid, template.faction)
                {
                    return from_reputation_faction(rank, at_war);
                }
            }
        }
        _ => {}
    }
    template_reaction(
        crate::faction::is_hostile(ctx, from, to),
        crate::faction::is_friendly(ctx, from, to) || crate::faction::is_friendly(ctx, to, from),
    )
}

/// WorldObject::GetReactionTo (d9173eca Object.cpp:3671-3692). Only this
/// direction uses the controlling player's war flag instead of the faction masks.
pub(super) fn character_reaction(
    ctx: &ReducerContext,
    character: u64,
    other_template: u32,
) -> Option<u8> {
    let template = ctx.db.game_faction_template().id().find(other_template)?;
    if let Some(rank) = crate::reputation::ashbringer::forced_rank(ctx, character, template.faction)
    {
        return Some(rank);
    }
    let (_, at_war) = crate::reputation::rank_and_war(ctx, character, template.faction)?;
    Some(toward_reputation_faction(
        at_war || contested(ctx, character, template.flags),
    ))
}

fn contested(ctx: &ReducerContext, guid: u64, faction_flags: u32) -> bool {
    const ATTACK_PVP_ACTIVE_PLAYERS: u32 = 0x1000;
    faction_flags & ATTACK_PVP_ACTIVE_PLAYERS != 0
        && crate::pass::unit(ctx, guid).is_some_and(|player| {
            player.player_flags & lyracore_shared::constants::player_flags::CONTESTED_PVP != 0
        })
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
    rivals: bool,
    hostile_only: bool,
    reactions: impl FnOnce() -> (u8, u8),
) -> bool {
    if let (Some(by), Some(of)) = (by, of) {
        if !(rivals || by.flagged && of.flagged) {
            return false;
        }
    }
    let (to_target, to_caster) = reactions();
    if hostile_only && to_target > REP_HOSTILE {
        return false;
    }
    match (by, of) {
        (None, None) => to_target <= REP_HOSTILE || to_caster <= REP_HOSTILE,
        _ => to_target <= REP_NEUTRAL && to_caster <= REP_NEUTRAL,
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
    fn gm_and_cinematic_protection_cover_areas_but_vanish_only_prevents_direct_targeting() {
        for area in [false, true] {
            assert!(!harmful_target(
                lyracore_shared::constants::player_flags::GM,
                false,
                area,
                0,
                0
            ));
            assert!(!harmful_target(0, true, area, 0, 0));
            assert_eq!(harmful_target(0, false, area, 999_999, 1_000_000), area);
            assert!(harmful_target(0, false, area, 1_000_000, 1_000_000));
        }
    }

    #[test]
    fn a_characters_area_spares_a_neutral_town_guard_when_not_at_war() {
        // Booty Bay and Gadgetzan guards: a reputation faction at Neutral.
        let caster = character(CASTER, false);
        assert!(!attack_allowed(caster, None, false, false, || (
            toward_reputation_faction(false),
            from_reputation_faction(REP_NEUTRAL, false)
        )));
    }

    #[test]
    fn a_characters_area_harms_a_reputation_faction_it_is_at_war_with() {
        let caster = character(CASTER, false);
        assert!(attack_allowed(caster, None, false, false, || (
            toward_reputation_faction(true),
            from_reputation_faction(REP_HONORED, true)
        )));
    }

    #[test]
    fn a_characters_area_harms_a_neutral_creature_without_reputation() {
        assert!(attack_allowed(
            character(CASTER, false),
            None,
            false,
            false,
            || (neutral(), neutral())
        ));
    }

    #[test]
    fn a_creatures_area_spares_a_creature_neutral_to_it() {
        // A critter beside a hostile creature's Poison Cloud, or a unit without a faction template.
        assert!(!attack_allowed(None, None, false, false, || (
            neutral(),
            neutral()
        )));
    }

    #[test]
    fn a_creatures_area_harms_a_creature_hostile_in_either_direction() {
        assert!(attack_allowed(None, None, false, false, || (
            hostile(),
            neutral()
        )));
        assert!(attack_allowed(None, None, false, false, || (
            neutral(),
            hostile()
        )));
    }

    #[test]
    fn an_area_never_harms_a_friendly_unit() {
        let friendly = template_reaction(false, true);
        assert!(!attack_allowed(
            None,
            character(OTHER, true),
            false,
            false,
            || (neutral(), friendly)
        ));
    }

    #[test]
    fn an_unflagged_characters_area_spares_a_flagged_enemy_character() {
        assert!(!attack_allowed(
            character(CASTER, false),
            character(OTHER, true),
            false,
            false,
            || (hostile(), hostile())
        ));
    }

    #[test]
    fn a_hostile_only_area_checks_the_casters_reaction() {
        assert!(!attack_allowed(None, None, false, true, || (
            neutral(),
            hostile()
        )));
        assert!(attack_allowed(None, None, false, true, || (
            hostile(),
            neutral()
        )));
    }

    #[test]
    fn a_flagged_characters_area_harms_a_flagged_enemy_character() {
        assert!(attack_allowed(
            character(CASTER, true),
            character(OTHER, true),
            false,
            false,
            || (hostile(), hostile())
        ));
    }

    #[test]
    fn an_area_passes_over_a_unit_that_is_not_attackable_or_not_selectable() {
        for flags in [
            SPAWNING,
            NOT_ATTACKABLE_1,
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
        assert!(!targetable_by((0, true), (IMMUNE_TO_PLAYER, false)));
        assert!(targetable_by((0, false), (IMMUNE_TO_PLAYER, false)));
        assert!(!targetable_by((0, false), (IMMUNE_TO_NPC, false)));
        assert!(targetable_by((0, true), (IMMUNE_TO_NPC, false)));
    }

    #[test]
    fn a_caster_immune_to_players_or_creatures_cannot_harm_them() {
        assert!(!targetable_by((IMMUNE_TO_PLAYER, false), (0, true)));
        assert!(targetable_by((IMMUNE_TO_PLAYER, false), (0, false)));
        assert!(!targetable_by((IMMUNE_TO_NPC, false), (0, false)));
        assert!(targetable_by((IMMUNE_TO_NPC, false), (0, true)));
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
            true,
            false,
            || (REP_HOSTILE, REP_HOSTILE)
        ));
    }
}
