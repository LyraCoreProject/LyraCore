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

// Spell.cpp 5889-5896. Creature AI's "any usable effect" test is different.
// Every direct player drain against another unit must match its displayed pool.
fn drain_pool(effect: &crate::SpellEffect) -> Option<i32> {
    use lyracore_shared::{packing::power_type, spell::taxonomy::*};
    match effect.kind {
        E_DRAIN_MANA => Some(i32::from(power_type::MANA)),
        E_DRAIN_HAPPINESS => Some(i32::from(power_type::HAPPINESS)),
        E_POWER_BURN => Some(effect.p0),
        E_SCRIPTED if effect.p0_kind == P_POWER_TYPE => Some(effect.p0),
        _ => None,
    }
}

fn charge_path_refused(height: f32, incomplete: bool, length: f32, range: u32) -> bool {
    (height.abs() < 1.6 && incomplete) || length > (range as f32 + 1.0) * 1.5
}

fn check_charge(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: Option<&WorldEntity>,
    strict: bool,
    range: u32,
) -> Result<(), CastGateRefusal> {
    if crate::spell::is_rooted(ctx, caster.guid)
        || (caster.is_player() && crate::native::is_teleporting(ctx, caster.guid))
    {
        return Err(CastGateRefusal::other(
            R::Rooted,
            "cannot charge while rooted or teleporting",
        ));
    }
    let Some(target) = target.filter(|_| strict && range > 0) else {
        return Ok(());
    };
    let at = crate::world::position(ctx, caster);
    if crate::terrain::liquid_at(ctx, caster.map_id, at).is_some_and(|liquid| at.z < liquid.level)
        || crate::transport::passenger_frame(ctx, caster).is_some()
    {
        return Ok(());
    }
    let route = crate::nav::route_path(
        ctx,
        caster.map_id,
        caster.instance_id,
        at.point(),
        crate::world::position(ctx, target).point(),
        0.0,
    );
    let incomplete = matches!(
        route.step.status,
        crate::nav::RouteStatus::Partial | crate::nav::RouteStatus::Blocked
    );
    let ground = crate::terrain::snap_z(ctx, caster.map_id, caster.instance_id, at.x, at.y, at.z);
    let mut last = at.point();
    let mut length = 0.0;
    for (x, y, z) in route.points {
        length += ((x - last.0).powi(2) + (y - last.1).powi(2) + (z - last.2).powi(2)).sqrt();
        last = (x, y, z);
    }
    if charge_path_refused(ground - at.z, incomplete, length, range) {
        return Err(CastGateRefusal::other(
            R::NoPath,
            "charge path incomplete or too long",
        ));
    }
    Ok(())
}

fn restricted_form(kind: u8, has_call: impl FnOnce() -> bool) -> bool {
    kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT && has_call()
}

fn possessed_enrage(category: u32, possessed: impl FnOnce() -> bool) -> bool {
    category == 21 && possessed()
}

pub(super) fn effect_checks(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    effects: &[crate::SpellEffect],
    other: Option<&WorldEntity>,
    strict: bool,
    triggered: bool,
) -> Result<(), CastGateRefusal> {
    check_disarm(ctx, effects, other)?;
    use lyracore_shared::spell::taxonomy::E_CHARGE;
    if !triggered
        && possessed_enrage(spell.category, || {
            crate::spell::charm::possessor_of(ctx, caster.guid).is_some()
        })
    {
        return Err(CastGateRefusal::other(
            R::NotReady,
            "possessed units cannot enrage",
        ));
    }
    for effect in effects {
        if caster.is_player()
            && other.is_some_and(|target| {
                drain_pool(effect).is_some_and(|pool| pool != i32::from(target.power_type()))
            })
        {
            return Err(CastGateRefusal::other(
                R::BadTargets,
                "drain requires the target's active power type",
            ));
        }
        if effect.kind == E_CHARGE {
            check_charge(ctx, caster, other, strict, spell.range_yd)?;
        }
        if restricted_form(effect.kind, || {
            crate::spell::has_aura(ctx, caster.guid, 23397)
        }) {
            return Err(CastGateRefusal::other(
                R::NotShapeshift,
                "Warrior Class Call prevents shapeshifting",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::*;
    #[test]
    fn power_burn_and_drain_read_the_source_pool_not_the_spell_cost() {
        let mut e = crate::SpellEffect::blank(1, 0);
        e.p0 = 3;
        for (kind, pool) in [
            (E_POWER_BURN, Some(3)),
            (E_DRAIN_MANA, Some(0)),
            (E_DRAIN_HAPPINESS, Some(4)),
            (E_SCRIPTED, None),
        ] {
            e.kind = kind;
            assert_eq!(drain_pool(&e), pool);
        }
        e.p0_kind = P_POWER_TYPE;
        assert_eq!(drain_pool(&e), Some(3));
    }
    #[test]
    fn a_ground_charge_requires_a_path_and_airborne_charge_still_has_a_length_limit() {
        assert!(charge_path_refused(-1.59, true, 10.0, 25));
        assert!(!charge_path_refused(1.6, true, 39.0, 25));
        assert!(charge_path_refused(2.0, false, 39.01, 25));
    }
    #[test]
    fn only_possessed_enrage_is_blocked() {
        assert!(possessed_enrage(21, || true));
        assert!(!possessed_enrage(21, || false));
        assert!(!possessed_enrage(20, || true));
    }
    #[test]
    fn warrior_class_call_blocks_only_form_changes() {
        assert!(restricted_form(A_SHAPESHIFT, || true));
        assert!(!restricted_form(A_SHAPESHIFT, || false));
        assert!(!restricted_form(A_FLAG, || true));
    }
}

// Spell.cpp 6685-6764. Expected flags are requirements, whereas implicit
// targets merely permit the corresponding fields in the client packet.
pub(crate) fn valid_mask(spell: &Spell, actual: u32) -> bool {
    let allowed = spell.allowed_targets;
    if allowed == 0 {
        return true;
    }
    if allowed == u32::MAX {
        return actual == 0;
    }
    const CHECKED: u32 = 0x9a72;
    let required = spell.required_targets;
    actual & CHECKED & !allowed == 0
        && (required & 0x1058e == 0 || actual & 2 != 0)
        && (required & 0x10 == 0 || actual & 0x1010 != 0)
        && required & 0x860 & !actual == 0
        && (required & 0x4000 == 0 || actual & 0x810 != 0)
        && (required & 0x8200 == 0 || actual & 0x8202 != 0)
}

#[test]
fn explicit_mask_accepts_unreleased_corpses_and_trade_items_but_not_trade_locks() {
    let mut spell = Spell::blank(1, "Test");
    for (required, allowed, actual, valid) in [
        (0, 0, 2, true),
        (0, u32::MAX, 1, false),
        (0, u32::MAX, 0, true),
        (0x200, 0x202, 2, true),
        (0x200, 0x202, 0, false),
        (0x200, 0x202, 0x8000, false),
        (0x10, 0x1010, 0x1000, true),
        (0x4000, 0x5810, 0x1000, false),
        (0x4000, 0x5810, 0x800, true),
        (0x80, 0x82, 0, false),
        (0x80, 0x82, 2, true),
        (0x40, 0x42, 2, false),
        (0x40, 0x42, 0x42, true),
    ] {
        spell.required_targets = required;
        spell.allowed_targets = allowed;
        assert_eq!(
            valid_mask(&spell, actual),
            valid,
            "{required:x} {allowed:x} {actual:x}"
        );
    }
}

fn below_twenty(health: u32, max: u32) -> bool {
    (health as f32) < max as f32 * 0.20
}

pub(super) fn low_health_target(target: Option<&WorldEntity>) -> Result<(), CastGateRefusal> {
    let Some(unit) = target else {
        return Err(CastGateRefusal::other(
            R::BadImplicitTargets,
            "a low-health target is required",
        ));
    };
    if below_twenty(unit.health, unit.max_health) {
        Ok(())
    } else {
        Err(CastGateRefusal::other(
            R::BadTargets,
            "target must be below 20 percent health",
        ))
    }
}

pub(super) fn caster_state(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    state: u32,
) -> Result<(), CastGateRefusal> {
    use crate::game_spell;
    let ready = match state {
        0 => true,
        1 => crate::combat::react_window_active(caster.revenge_until_ms, crate::time::now_ms(ctx)),
        2 => below_twenty(caster.health, caster.max_health),
        5 => crate::spell::auras_on(ctx, caster.guid).any(|a| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .as_ref()
                .is_some_and(super::judgement::is_seal)
        }),
        7 => crate::combat::react_window_active(
            caster.hunter_parry_until_ms,
            crate::time::now_ms(ctx),
        ),
        _ => caster.aura_state & 1u32.checked_shl(state - 1).unwrap_or(0) != 0,
    };
    if ready {
        Ok(())
    } else {
        Err(CastGateRefusal::other(
            R::CasterAuraState,
            "caster lacks the required aura state",
        ))
    }
}

fn mask_matches(mask: u32, kind: u8) -> bool {
    mask == 0
        || kind == 0
        || 1u32
            .checked_shl(u32::from(kind - 1))
            .is_some_and(|bit| mask & bit != 0)
}

pub(super) fn creature_allowed(ctx: &ReducerContext, spell: &Spell, target: &WorldEntity) -> bool {
    use crate::game_creature_template;
    if matches!(spell.spell_id, 2641 | 23356)
        || (spell.target_creature_type == 0 && spell.spell_id != 603)
        || crate::spell::has_aura(ctx, target.guid, 8179)
    {
        return true;
    }
    let mask = if spell.spell_id == 603 {
        if target.is_player() || crate::pvp::affecting_character(ctx, target).is_some() {
            return false;
        }
        0x7ff
    } else {
        spell.target_creature_type
    };
    let kind = if target.is_player() {
        crate::form::active_form(ctx, target.guid)
            .map(|form| form.creature_type)
            .filter(|kind| *kind != 0)
            .unwrap_or(7)
    } else {
        ctx.db
            .game_creature_template()
            .entry()
            .find(target.entry)
            .map_or(0, |template| template.creature_type)
    };
    mask_matches(mask, kind)
}

#[test]
fn creature_type_masks_use_one_based_types_and_spare_unknown_creatures() {
    assert!(mask_matches(1, 1));
    assert!(!mask_matches(1, 7));
    assert!(mask_matches(64, 7));
    assert!(mask_matches(64, 0));
    assert!(!mask_matches(64, 33));
}
#[test]
fn low_health_is_strict_even_when_the_pool_does_not_divide_evenly() {
    assert!(!below_twenty(20, 100));
    assert!(below_twenty(20, 101));
    assert!(below_twenty(19, 100));
}
#[test]
fn a_missing_low_health_target_is_not_an_unhealthy_unit() {
    assert_eq!(
        low_health_target(None).unwrap_err().reason,
        R::BadImplicitTargets
    );
}

pub(super) fn death_only(
    spell: &Spell,
    alive: bool,
    triggered: bool,
) -> Result<(), CastGateRefusal> {
    let only_dead = spell.attributes_ex_3 & 0x1000 != 0
        || spell.required_targets & 0x8600 != 0
        || spell.spell_id == 2584;
    if !triggered
        && only_dead
        && alive
        && matches!(
            spell.first_unit_target,
            6 | 21 | 25 | 35 | 45 | 53 | 57 | 61
        )
    {
        return Err(CastGateRefusal::other(
            R::TargetNotDead,
            "explicit target is alive",
        ));
    }
    Ok(())
}
pub(super) fn maximum_level(max: u32, level: u32) -> Result<(), CastGateRefusal> {
    if max != 0 && level > max {
        return Err(CastGateRefusal::other(
            R::TargetLevelTooHigh,
            "target exceeds maximum level",
        ));
    }
    Ok(())
}
pub(super) fn check_disarm(
    ctx: &ReducerContext,
    effects: &[crate::SpellEffect],
    target: Option<&WorldEntity>,
) -> Result<(), CastGateRefusal> {
    use crate::game_item_template;
    let Some(unit) = target.filter(|_| disarm_alone(effects)) else {
        return Ok(());
    };
    let armed = if unit.is_player() {
        crate::items::item_in_slot(ctx, unit.guid, crate::items::equip_slot::MAINHAND).is_some_and(
            |item| {
                ctx.db
                    .game_item_template()
                    .entry()
                    .find(item.entry)
                    .is_some_and(|template| {
                        template.class == lyracore_shared::constants::starter_item::CLASS_WEAPON
                            && !crate::items::item_is_broken(&template, &item)
                    })
            },
        )
    } else {
        crate::creatures::presentation::has_weapon(ctx, unit.guid, false)
    };
    if !armed
        || crate::spell::is_disarmed(ctx, unit.guid)
        || crate::form::combat_profile(ctx, unit.guid).is_natural()
    {
        return Err(CastGateRefusal::other(
            R::TargetNoWeapons,
            "target has no usable weapon",
        ));
    }
    Ok(())
}
fn disarm_alone(effects: &[crate::SpellEffect]) -> bool {
    matches!(effects,[e] if e.kind==lyracore_shared::spell::taxonomy::A_DISARM)
}
#[test]
fn a_disarming_strike_can_still_hit_an_unarmed_target() {
    let mut e = crate::SpellEffect::blank(1, 0);
    e.kind = lyracore_shared::spell::taxonomy::A_DISARM;
    assert!(disarm_alone(std::slice::from_ref(&e)));
    assert!(!disarm_alone(&[e, crate::SpellEffect::blank(1, 1)]));
}
#[test]
fn maximum_target_level_is_inclusive_and_zero_removes_the_cap() {
    assert!(maximum_level(0, 63).is_ok());
    assert!(maximum_level(60, 60).is_ok());
    assert_eq!(
        maximum_level(60, 61).unwrap_err().reason,
        R::TargetLevelTooHigh
    );
}
#[test]
fn explicit_death_only_spells_reject_a_living_target_before_level_checks() {
    let mut spell = Spell::blank(1, "Death only");
    spell.first_unit_target = 25;
    spell.required_targets = 0x400;
    assert_eq!(
        death_only(&spell, true, false).unwrap_err().reason,
        R::TargetNotDead
    );
    assert!(death_only(&spell, false, false).is_ok());
    assert!(death_only(&spell, true, true).is_ok());
}

// Spell.cpp:6394-6447. Read raw aura requirements even when the runtime effect
// was combined with another effect or had its target rewritten.
pub(super) fn aura_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    flags: u32,
    unit: Option<&WorldEntity>,
    item: bool,
) -> Result<(), CastGateRefusal> {
    use lyracore_shared::spell::taxonomy::admission::*;
    let Some(unit) = unit else {
        return if flags & NEEDS_UNIT != 0 {
            Err(CastGateRefusal::other(
                R::BadImplicitTargets,
                "aura requires a unit",
            ))
        } else {
            Ok(())
        };
    };
    if flags & RANGED_BONUS != 0
        && crate::combat::relation(ctx, caster, unit) == crate::combat::Relation::Friendly
    {
        return Err(CastGateRefusal::other(
            R::TargetFriendly,
            "ranged attack bonus requires a non-friendly target",
        ));
    }
    if flags & STALK_ENEMY != 0 && !crate::combat::valid_attack_target(ctx, caster, unit) {
        return Err(CastGateRefusal::other(
            R::BadTargets,
            "cannot mark this unit",
        ));
    }
    if flags & MANA_LEECH != 0
        && caster.is_player()
        && !item
        && unit.power_type() != lyracore_shared::packing::power_type::MANA
    {
        return Err(CastGateRefusal::other(
            R::BadTargets,
            "mana leech requires a mana user",
        ));
    }
    Ok(())
}
