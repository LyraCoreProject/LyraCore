use spacetimedb::ReducerContext;

use crate::{
    game_creature_template, game_item_template, game_spell, game_spell_effect, game_world_entity,
    ItemInstance, ItemTemplate, WorldEntity,
};

use super::queued_strike::{QueuedStrike, QueuedStrikeDamage};
use super::tables::{
    after_armor, ammunition_damage, armor_reduction, creature_attack_power_range,
    creature_stat_attack_power, glancing_multiplier,
};
use super::*;
use crate::form::CombatProfile;
use crate::spell::SCHOOL_MASK_PHYSICAL;

pub(crate) fn attack_power_modifiers(ctx: &ReducerContext, guid: u64, field: u8) -> u32 {
    let (positive, negative) = crate::modifiers::combat_amounts(ctx, guid, field).fold(
        (0i32, 0i32),
        |(positive, negative), amount| {
            (
                positive.saturating_add(amount.max(0)),
                negative.saturating_add(amount.min(0)),
            )
        },
    );
    u32::from(positive as u16) | (u32::from(negative as u16) << 16)
}

pub(crate) fn seal_holy_on_swing(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: u64,
) -> (u32, u32) {
    let (amount, spell) = crate::spell::seal_amount_and_spell(ctx, attacker.guid);
    if let Some(header) = ctx.db.game_spell().spell_id().find(spell).filter(|header| {
        header.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RIGHTEOUSNESS != 0
    }) {
        let Some(effect) = ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(spell)
            .find(|effect| effect.kind == crate::spell::A_SEAL && effect.effect_index == 0)
        else {
            return (0, 0);
        };
        let speed =
            crate::items::item_in_slot(ctx, attacker.guid, crate::items::equip_slot::MAINHAND)
                .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
                .map_or(2000, |weapon| weapon.delay_ms) as f32
                / 1000.0;
        let min = amount as f32 / 87.0;
        let max = amount as f32 / 25.0;
        let mut base = (max - min) * ((speed - 1.5) / 2.5) + min;
        for aura in crate::spell::auras_on(ctx, attacker.guid)
            .filter(|aura| [20224, 20225, 20330, 20331, 20332].contains(&aura.spell_id))
        {
            if aura.eff_kind == lyracore_shared::spell::taxonomy::A_SPELLMOD_PCT
                && aura.eff_p0 == 8
                && aura.amount > 0
            {
                base *= (100 + crate::modifiers::stacked_amount(aura.amount, aura.stacks)) as f32
                    / 100.0;
            }
        }
        let done = crate::spell::bonuses::spell_damage_done_float(
            ctx,
            &header,
            &effect,
            attacker.guid,
            target,
            base,
            false,
        );
        let taken = crate::spell::bonuses::spell_damage_taken(
            ctx,
            &header,
            &effect,
            attacker.guid,
            target,
            done,
            1,
        );
        let damage = crate::spell::bonuses::round_damage(ctx, target, taken).max(0) as u32;
        let triggered = match spell {
            20154 | 21084 => 25742,
            20287 => 25740,
            20288 => 25739,
            20289 => 25738,
            20290 => 25737,
            20291 => 25736,
            20292 => 25735,
            20293 => 25713,
            _ => return (0, 0),
        };
        return (damage, triggered);
    }
    (
        seal_swing_holy(amount, main_hand_attack_time(ctx, attacker)),
        spell,
    )
}

fn seal_swing_holy(seal: i32, attack_time_ms: u32) -> u32 {
    if seal <= 0 {
        return 0;
    }
    ((seal as u64 * attack_time_ms as u64) / 100_000) as u32
}

pub(crate) const REACT_WINDOW_MS: u64 = 5000;

#[derive(Clone, Copy)]
pub(crate) enum ReactKind {
    Overpower,
    Defense {
        attacker: u64,
        outcome: AttackOutcome,
    },
}

pub(crate) fn react_window_active(until_ms: u64, now_ms: u64) -> bool {
    until_ms > now_ms
}

pub(crate) fn arm_react(ctx: &ReducerContext, guid: u64, kind: ReactKind) {
    let entities = ctx.db.game_world_entity();
    let now_ms = crate::time::now_ms(ctx);
    if let Some(mut e) = entities.guid().find(guid) {
        kind.arm(&mut e, now_ms);
        e.update(ctx);
    }
}

impl ReactKind {
    pub(crate) fn arm(self, unit: &mut WorldEntity, now_ms: u64) {
        // Unit::ProcDamageAndSpellFor and UnitDefines.h REACTIVE_TIMER_START.
        const HUNTER_WINDOW_MS: u64 = 4000;
        match self {
            Self::Overpower => unit.overpower_until_ms = now_ms + REACT_WINDOW_MS,
            Self::Defense { attacker, outcome }
                if unit.class() == crate::creatures::hunter_pet::CLASS_HUNTER =>
            {
                if outcome == AttackOutcome::Parry {
                    unit.hunter_parry_target = attacker;
                    unit.hunter_parry_until_ms = now_ms + HUNTER_WINDOW_MS;
                } else {
                    unit.defense_target = attacker;
                    unit.revenge_until_ms = now_ms + HUNTER_WINDOW_MS;
                }
            }
            Self::Defense { .. } => unit.revenge_until_ms = now_ms + REACT_WINDOW_MS,
        }
    }
}

pub(super) fn equipped_shield_block(ctx: &ReducerContext, defender: &WorldEntity) -> u32 {
    let Some(equipped) =
        crate::items::equipped_in_slot(ctx, defender.guid, crate::items::equip_slot::OFFHAND)
    else {
        return 0;
    };
    let (inst, tmpl) = (equipped.item(), equipped.template());
    if tmpl.inventory_type != crate::items::invtype::SHIELD
        || crate::items::item_is_broken(tmpl, inst)
    {
        return 0;
    }
    tmpl.block_value.max(0) as u32
}

pub(crate) fn effective_crit_percent(ctx: &ReducerContext, attacker: &WorldEntity) -> f32 {
    crit_for_weapon_skill(
        ctx,
        attacker,
        crate::skill::effective_weapon_skill(ctx, attacker),
        false,
    )
}

pub(crate) fn effective_ranged_crit_percent(ctx: &ReducerContext, attacker: &WorldEntity) -> f32 {
    crit_for_weapon_skill(
        ctx,
        attacker,
        crate::skill::effective_ranged_weapon_skill(ctx, attacker),
        true,
    )
}

fn crit_for_weapon_skill(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    weapon_skill: u32,
    ranged: bool,
) -> f32 {
    let bonus = crate::spell::bonuses::weapon_crit_bonus(ctx, attacker.guid, ranged)
        + crate::items::equipped_stat_bonus(ctx, attacker.guid, crate::items::EquipStat::Crit);
    if !attacker.is_player() {
        return (500 + bonus).clamp(0, 10_000) as f32 / 100.0;
    }
    let rate = crate::stats::crit_per_agility_for(ctx, attacker.class(), attacker.level);
    super::tables::sheet_crit_percent(
        crate::modifiers::effective_stat(ctx, attacker, crate::spell::STAT_AGI),
        attacker.class(),
        attacker.level,
        rate,
        weapon_skill as i32,
        crate::skill::skill_cap_for_level(attacker.level) as i32,
        bonus,
    )
}

pub(crate) fn effective_swing_time(ctx: &ReducerContext, attacker: &WorldEntity) -> u32 {
    melee_swing_interval(ctx, attacker.guid, main_hand_attack_time(ctx, attacker))
}

/// A melee hand's interval: its attack time with melee haste applied.
pub(crate) fn melee_swing_interval(ctx: &ReducerContext, unit_guid: u64, attack_ms: u32) -> u32 {
    let percents = crate::modifiers::swing_speed_percents(ctx, unit_guid);
    swing_time_with_auras(attack_ms, &percents)
}

pub(crate) fn ranged_swing_interval(ctx: &ReducerContext, unit_guid: u64, attack_ms: u32) -> u32 {
    let percents = crate::modifiers::ranged_swing_speed_percents(ctx, unit_guid, false);
    swing_time_with_auras(attack_ms, &percents)
}

/// The login CREATE precedes the triggered equip spells, including quiver haste.
pub(crate) fn login_ranged_time(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    let percents = crate::modifiers::ranged_swing_speed_percents(ctx, unit.guid, true);
    swing_time_with_auras(ranged_attack_time(ctx, unit), &percents)
}

/// UNIT_FIELD_RANGEDATTACKTIME, which only the owner reads.
pub(crate) fn visible_ranged_swing_time(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    ranged_swing_interval(ctx, unit.guid, ranged_attack_time(ctx, unit))
}

/// The interval a Character's `hand` begins when it restarts now, haste applied.
pub(super) fn hand_interval(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    hand: super::swing_clock::Hand,
) -> u32 {
    use super::swing_clock::Hand;
    match hand {
        Hand::Main => effective_swing_time(ctx, unit),
        Hand::Off => melee_swing_interval(ctx, unit.guid, off_hand_attack_time(ctx, unit)),
        Hand::Ranged => visible_ranged_swing_time(ctx, unit),
    }
}

/// The main-hand and off-hand swing times a viewer reads, swing speed Auras applied.
pub(crate) fn visible_swing_times(ctx: &ReducerContext, unit: &WorldEntity) -> (u32, u32) {
    let main_hand = effective_swing_time(ctx, unit);
    let off_hand = if unit.is_player() {
        melee_swing_interval(ctx, unit.guid, off_hand_attack_time(ctx, unit))
    } else {
        main_hand
    };
    (main_hand, off_hand)
}

/// The unhasted attack time of the hand or weapon that made `source`; vmangos Unit::GetAttackTime.
pub(crate) fn attack_time(ctx: &ReducerContext, unit: &WorldEntity, source: HitSource) -> u32 {
    match source {
        HitSource::OffHand => off_hand_attack_time(ctx, unit),
        HitSource::Ranged => ranged_attack_time(ctx, unit),
        _ => main_hand_attack_time(ctx, unit),
    }
}

/// A Character's main hand swings at its usable weapon's delay; `base_attack_time_ms` is unarmed.
pub(crate) fn main_hand_attack_time(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    let profile = player_profile(ctx, unit);
    if let Some(form) = natural_attack_time(profile) {
        return form;
    }
    let holds_weapon = unit.is_player()
        && crate::spell::chance_on_hit::holds_weapon(
            profile,
            lyracore_shared::constants::starter_item::MAINHAND_SLOT,
            || crate::spell::is_disarmed(ctx, unit.guid),
        );
    holds_weapon
        .then(|| equipped_weapon_damage(ctx, unit.guid))
        .flatten()
        .map(|(_, _, delay)| delay)
        .filter(|delay| *delay != 0)
        .unwrap_or(unit.base_attack_time_ms)
}

pub(crate) fn off_hand_attack_time(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    if let Some(form) = natural_attack_time(player_profile(ctx, unit)) {
        return form;
    }
    if !unit.is_player() {
        return unit.base_attack_time_ms;
    }
    equipped_offhand_weapon_damage(ctx, unit.guid)
        .map(|(_, _, delay)| delay)
        .filter(|delay| *delay != 0)
        .unwrap_or(DEFAULT_ATTACK_TIME_MS)
}

fn ranged_attack_time(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    if !unit.is_player() {
        return unit.base_attack_time_ms;
    }
    equipped_ranged_weapon(ctx, unit.guid)
        .map(|(_, _, delay, _)| delay)
        .filter(|delay| *delay != 0)
        .unwrap_or(DEFAULT_ATTACK_TIME_MS)
}

/// A Character's Combat Profile; a creature keeps the weapon profile and its template's swing.
fn player_profile(ctx: &ReducerContext, unit: &WorldEntity) -> CombatProfile {
    if unit.is_player() {
        crate::form::combat_profile(ctx, unit.guid)
    } else {
        CombatProfile::Weapon
    }
}

/// vmangos Player::InitDataForForm swings both hands of a Character's natural attacks at the
/// Form's speed.
fn natural_attack_time(profile: CombatProfile) -> Option<u32> {
    match profile {
        CombatProfile::Natural { attack_ms, .. } => Some(attack_ms),
        CombatProfile::Weapon => None,
    }
}

pub(super) fn weapon_profile_in_slot(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: u8,
) -> Option<(u32, u32, u32, u8)> {
    let equipped = crate::items::equipped_in_slot(ctx, player_guid, slot)?;
    let (inst, tmpl) = (equipped.item(), equipped.template());
    if tmpl.class != lyracore_shared::constants::starter_item::CLASS_WEAPON {
        return None;
    }
    if crate::items::item_is_broken(tmpl, inst) {
        return None;
    }
    let bonus = equipped.stat(ctx, crate::items::EquipStat::WeaponDamage, u32::MAX);
    Some((
        add_weapon_damage(tmpl.damage_min, bonus),
        add_weapon_damage(tmpl.damage_max, bonus),
        tmpl.delay_ms,
        tmpl.subclass,
    ))
}

fn add_weapon_damage(base: f32, bonus: i32) -> u32 {
    (base.round() as i64 + i64::from(bonus)).clamp(0, i64::from(u32::MAX)) as u32
}

fn equipped_weapon_damage(ctx: &ReducerContext, player_guid: u64) -> Option<(u32, u32, u32)> {
    weapon_profile_in_slot(
        ctx,
        player_guid,
        lyracore_shared::constants::starter_item::MAINHAND_SLOT,
    )
    .map(|(dmin, dmax, delay, _)| (dmin, dmax, delay))
}

pub(crate) fn equipped_offhand_weapon_damage(
    ctx: &ReducerContext,
    player_guid: u64,
) -> Option<(u32, u32, u32)> {
    weapon_profile_in_slot(ctx, player_guid, crate::items::equip_slot::OFFHAND)
        .map(|(dmin, dmax, delay, _)| (dmin, dmax, delay))
}

pub(crate) fn equipped_ranged_weapon(
    ctx: &ReducerContext,
    player_guid: u64,
) -> Option<(u32, u32, u32, u8)> {
    weapon_profile_in_slot(ctx, player_guid, crate::items::equip_slot::RANGED)
}

// The backpack, then each bag in position order; equipment and the keyring hold no projectile.
fn ammo_slots() -> impl Iterator<Item = std::ops::RangeInclusive<u8>> {
    std::iter::once(23..=38).chain((19..=22).flat_map(lyracore_shared::item::bag_content_runs))
}

fn chosen_ammo_template(
    ctx: &ReducerContext,
    player_guid: u64,
    launcher_subclass: u8,
) -> Option<ItemTemplate> {
    let chosen = crate::client_state::ammo(ctx, player_guid);
    if chosen == 0 {
        return None;
    }
    ctx.db
        .game_item_template()
        .entry()
        .find(chosen)
        .filter(|ammo| {
            lyracore_shared::item::launcher_fires(launcher_subclass, ammo.class, ammo.subclass)
        })
}

// vmangos spends the stack of the ammunition the Character chose (PLAYER_AMMO_ID) when it fits the
// launcher, Player::CheckAmmoCompatibility. Skips an offered stack; see the
// offered_item_stays_in_the_trade Deliberate Deviation.
pub(crate) fn find_ammo(
    ctx: &ReducerContext,
    player_guid: u64,
    launcher_subclass: u8,
) -> Option<ItemInstance> {
    let chosen = chosen_ammo_template(ctx, player_guid, launcher_subclass)?.entry;
    let offered = crate::trade::offered_items(ctx, player_guid);
    ammo_slots()
        .flat_map(|slots| crate::items::items_in_slots(ctx, player_guid, slots))
        .find(|item| item.entry == chosen && item.stack_count > 0 && !offered.contains(&item.guid))
}

/// The one-time backfill's projectile: the first carried one, a launcher-fitting one first.
pub(crate) fn default_ammo(ctx: &ReducerContext, player_guid: u64) -> Option<u32> {
    let launcher = equipped_ranged_weapon(ctx, player_guid).map(|(_, _, _, subclass)| subclass);
    let templates = ctx.db.game_item_template();
    let mut first = None;
    for item in ammo_slots()
        .flat_map(|slots| crate::items::items_in_slots(ctx, player_guid, slots))
        .filter(|item| item.stack_count > 0)
    {
        let Some(template) = templates.entry().find(item.entry) else {
            continue;
        };
        if template.class != lyracore_shared::item::item_class::PROJECTILE {
            continue;
        }
        if launcher.is_some_and(|launcher| {
            lyracore_shared::item::launcher_fires(launcher, template.class, template.subclass)
        }) {
            return Some(item.entry);
        }
        first.get_or_insert(item.entry);
    }
    first
}

fn main_hand_range(
    unit: &WorldEntity,
    disarmed: bool,
    weapon: impl FnOnce() -> Option<(u32, u32, u32)>,
) -> Option<(u32, u32, u32)> {
    // StatSystem.cpp:434 uses the default range while disarmed, even
    // when the base range was cleared earlier in this session.
    if disarmed {
        return None;
    }
    weapon().or_else(|| {
        unit.main_hand_base_cleared
            .then_some((0, 0, unit.base_attack_time_ms))
    })
}

#[test]
fn removing_a_weapon_clears_base_damage_but_disarm_uses_the_default() {
    let mut unit = WorldEntity::blank(1, 0, 0, [0.0; 4]);
    unit.base_attack_time_ms = 2000;
    let sheet = |unit: &WorldEntity, disarmed, weapon| {
        super::tables::weapon_sheet_range(
            400.0,
            main_hand_range(unit, disarmed, || weapon),
            unit.base_attack_time_ms,
        )
    };
    let bonus = 400.0_f32 / 14.0 * 2.0;
    assert_eq!(sheet(&unit, false, None), [bonus + 1.0, bonus + 2.0]);
    unit.main_hand_base_cleared = true;
    assert_eq!(sheet(&unit, false, None), [bonus, bonus]);
    assert_eq!(sheet(&unit, true, None), [bonus + 1.0, bonus + 2.0]);
    assert_eq!(
        sheet(&unit, false, Some((5, 9, 2000))),
        [bonus + 5.0, bonus + 9.0]
    );
}

/// Main hand damage; `normalized` adds a Character's attack power at its weapon type's fixed speed.
pub(crate) fn main_hand_damage(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    normalized: bool,
) -> [f32; 2] {
    if !unit.is_player() {
        return with_creature_weapon_bonuses(ctx, unit, creature_range(ctx, unit, false));
    }
    let profile = crate::form::combat_profile(ctx, unit.guid);
    let ap = melee_attack_power_in(ctx, unit, profile);
    let mainhand = crate::items::equip_slot::MAINHAND;
    let range = if let Some(form_ms) = natural_attack_time(profile) {
        // vmangos normalizes by the equipped weapon; no 1.12 druid form ability normalizes.
        let speed_ms = if normalized {
            NORMALIZED_ONE_HAND_MS
        } else {
            form_ms
        };
        super::tables::natural_sheet_range(ap, unit.level, speed_ms)
    } else {
        let speed = |delay| {
            if normalized {
                normalized_speed_ms(ctx, unit.guid, mainhand)
            } else {
                delay
            }
        };
        let weapon = main_hand_range(unit, crate::spell::is_disarmed(ctx, unit.guid), || {
            equipped_weapon_damage(ctx, unit.guid)
        })
        .map(|(min, max, delay)| (min, max, speed(delay)));
        super::tables::weapon_sheet_range(ap, weapon, speed(unit.base_attack_time_ms))
    };
    range.map(|base| crate::spell::bonuses::weapon_damage(ctx, unit, mainhand, base))
}

/// `main_hand_damage` in whole points, for a creature's rolls and the debug readout.
pub(crate) fn swing_range_ctx(ctx: &ReducerContext, attacker: &WorldEntity) -> (u32, u32) {
    super::tables::whole_points(main_hand_damage(ctx, attacker, false))
}

fn with_creature_weapon_bonuses(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    range: [f32; 2],
) -> [f32; 2] {
    range.map(|base| {
        crate::spell::bonuses::weapon_damage(
            ctx,
            attacker,
            crate::items::equip_slot::MAINHAND,
            base,
        )
    })
}

fn creature_range(ctx: &ReducerContext, attacker: &WorldEntity, ranged: bool) -> [f32; 2] {
    let retained = if crate::spell::is_disarmed(ctx, attacker.guid) {
        crate::spell::DISARM_SWING_RETAINED_PCT as f32 / 100.0
    } else {
        1.0
    };
    if let Some((min, max)) = crate::creatures::pet_swing_range(ctx, attacker) {
        return [min as f32 * retained, max as f32 * retained];
    }
    let tmpl = ctx.db.game_creature_template().entry().find(attacker.entry);
    let (base_min, base_max) = match &tmpl {
        Some(t) if t.damage_max > 0 => (t.damage_min, t.damage_max),
        _ => (CREATURE_MELEE_MIN, CREATURE_MELEE_MAX),
    };
    let stats = tmpl
        .as_ref()
        .and_then(|t| crate::creatures::catalogue::level_stats(ctx, t, attacker.level));
    let derived = stats.is_some()
        || tmpl
            .as_ref()
            .is_some_and(|t| crate::creatures::catalogue::level_stats(ctx, t, t.level).is_some());
    let (base_min, base_max) = stats.as_ref().map_or((base_min, base_max), |stats| {
        (stats.damage_min, stats.damage_max)
    });
    let rank = tmpl
        .as_ref()
        .filter(|_| !derived)
        .map(|t| t.rank)
        .unwrap_or(0);
    let range = scale_swing_for_rank(base_min, base_max, rank);
    use lyracore_shared::spell::taxonomy::{
        COMBAT_ATTACK_POWER, COMBAT_ATTACK_POWER_PCT, COMBAT_RANGED_ATTACK_POWER,
        COMBAT_RANGED_ATTACK_POWER_PCT, STAT_AGI, STAT_STR,
    };
    let (flat, pct) = if ranged {
        (COMBAT_RANGED_ATTACK_POWER, COMBAT_RANGED_ATTACK_POWER_PCT)
    } else {
        (COMBAT_ATTACK_POWER, COMBAT_ATTACK_POWER_PCT)
    };
    let multiplier = crate::modifiers::attack_power_multiplier(ctx, attacker.guid, pct);
    let (database, bonus) = stats.as_ref().map_or((0, 0), |stats| {
        let database = if ranged {
            stats.ranged_attack_power
        } else {
            stats.attack_power
        };
        if database == 0 {
            return (0, 0);
        }
        let class = tmpl.as_ref().map_or(0, |t| t.unit_class);
        let from_stats =
            |strength, agility| creature_stat_attack_power(class, ranged, strength, agility);
        let create = from_stats(stats.strength, stats.agility);
        let now = from_stats(
            crate::modifiers::stat_from_base(ctx, attacker.guid, stats.strength, STAT_STR),
            crate::modifiers::stat_from_base(ctx, attacker.guid, stats.agility, STAT_AGI),
        );
        let bonus = crate::modifiers::combat_field_bonus(ctx, attacker.guid, flat);
        (database, bonus.saturating_add(now - create))
    });
    creature_attack_power_range(range, database, bonus, multiplier).map(|damage| damage * retained)
}

const NORMALIZED_ONE_HAND_MS: u32 = 2400;
const NORMALIZED_TWO_HAND_MS: u32 = 3300;
const NORMALIZED_DAGGER_MS: u32 = 1700;
const NORMALIZED_RANGED_MS: u32 = 2800;

// vmangos GetAPMultiplier: normalized damage adds attack power at a fixed speed per weapon type.
fn normalized_speed_ms(ctx: &ReducerContext, player_guid: u64, slot: u8) -> u32 {
    normalized_speed_for(
        crate::items::item_in_slot(ctx, player_guid, slot)
            .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
            .map(|tmpl| (tmpl.inventory_type, tmpl.subclass)),
    )
}

fn normalized_speed_for(weapon: Option<(u8, u8)>) -> u32 {
    use crate::items::invtype as t;
    match weapon {
        Some((t::TWO_HAND_WEAPON, _)) => NORMALIZED_TWO_HAND_MS,
        Some((t::RANGED | t::RANGED_RIGHT | t::THROWN, _)) => NORMALIZED_RANGED_MS,
        Some((_, crate::items::weapon_subclass::DAGGER)) => NORMALIZED_DAGGER_MS,
        _ => NORMALIZED_ONE_HAND_MS,
    }
}

// vmangos AuraType SPELL_AURA_RANGED_ATTACK_POWER_ATTACKER_BONUS, kept in an A_FLAG effect's p1.
const AURA_RANGED_ATTACKER_BONUS: i32 = 127;

/// vmangos `SpellCaster::MeleeDamageBonusDone`: the ranged attack power that Auras on `victim`,
/// such as Hunter's Mark, give each ranged attack against it.
pub(crate) fn ranged_attacker_ap_bonus(ctx: &ReducerContext, victim_guid: u64) -> i32 {
    crate::spell::auras_on(ctx, victim_guid)
        .filter(|aura| {
            aura.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG
                && aura.eff_p1 == AURA_RANGED_ATTACKER_BONUS
        })
        .map(|aura| aura.amount)
        .sum()
}

/// The weapon damage `attack_power` adds at `speed_ms`: vmangos `APbonus / 14 * GetAPMultiplier`.
pub(crate) fn attack_power_damage(attack_power: i32, speed_ms: u32) -> f32 {
    attack_power as f32 / 14.0 * speed_ms as f32 / 1000.0
}

fn creature_bonus(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: u64,
    slot: u8,
    normalized: bool,
) -> crate::spell::bonuses::CreatureBonus {
    crate::spell::bonuses::CreatureBonus::weapon(ctx, attacker, target, slot, |power| {
        let speed = if normalized && attacker.is_player() {
            normalized_speed_ms(ctx, attacker.guid, slot)
        } else {
            match slot {
                crate::items::equip_slot::RANGED => ranged_attack_time(ctx, attacker),
                crate::items::equip_slot::OFFHAND => off_hand_attack_time(ctx, attacker),
                _ => main_hand_attack_time(ctx, attacker),
            }
        };
        attack_power_damage(power, speed)
    })
}

/// One weapon spell's damage terms; `percent` scales the weapon roll and `bonus` together.
#[derive(Clone, Copy)]
pub(crate) struct WeaponStrike {
    pub(crate) bonus: i32,
    pub(crate) percent: u32,
    pub(crate) normalized: bool,
    pub(crate) flat_percent: bool,
    pub(crate) ranged: bool,
}

pub(crate) fn weapon_strike_spell_damage(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    strike: WeaponStrike,
    spell: &crate::Spell,
    crit: bool,
) -> u32 {
    let (weapon, bonus, percent) = if strike.flat_percent {
        (
            0.0,
            strike.bonus.saturating_add_unsigned(strike.percent),
            100,
        )
    } else {
        let range = strike_weapon_range(ctx, attacker, strike);
        let weapon_draw = ctx.random();
        let weapon = range.map_or(0.0, |range| sample_damage(range, weapon_draw));
        (weapon, strike.bonus, strike.percent)
    };
    let mods = crate::spell::spell_mod(ctx, attacker.guid, crate::spell::SPELLMOD_OP_DAMAGE, spell);
    let takes_armor = spell.school_mask & SCHOOL_MASK_PHYSICAL != 0
        && spell.custom_flags & lyracore_shared::spell_custom::IGNORE_ARMOR == 0;
    let armor = takes_armor.then(|| {
        let armor = crate::spell::armor_against(ctx, attacker.guid, target);
        armor_reduction(armor, attacker.level)
    });
    let slot = if strike.ranged {
        crate::items::equip_slot::RANGED
    } else {
        crate::items::equip_slot::MAINHAND
    };
    let bonus = crate::spell::bonuses::weapon_strike_bonus(ctx, attacker, slot, bonus as f32);
    let base = strike_amount(weapon, bonus, percent);
    let marked = if base > 0.0 {
        strike_marked_damage(ctx, attacker, target, strike)
    } else {
        0.0
    };
    let versus = creature_bonus(ctx, attacker, target.guid, slot, strike.normalized);
    let base = crate::spell::bonuses::weapon_spell_damage_mod(
        versus.apply_fractional(base + marked),
        mods,
    );
    let base = crate::spell::bonuses::weapon_spell_damage_taken(ctx, spell, target.guid, base);
    let critical = |damage| {
        (crate::spell::critical_damage(ctx, attacker.guid, spell, damage) as f32
            * versus.crit_multiplier) as u32
    };
    finish_weapon_strike(base, armor, crit.then_some(critical), || ctx.random())
}

fn finish_weapon_strike(
    damage: f32,
    armor: Option<f32>,
    crit: Option<impl FnOnce(u32) -> u32>,
    draw: impl FnOnce() -> u32,
) -> u32 {
    if let Some(crit) = crit {
        return after_armor(crit(damage as u32), armor.unwrap_or(0.0));
    }
    if let Some(reduction) = armor {
        // CalcArmorReducedDamage floors a positive hit at one, even when its input cuts to zero.
        let damage = (damage as u32).max(u32::from(damage > 0.0));
        return after_armor(damage, reduction);
    }
    round_weapon_damage(damage, draw)
}

fn predatory_strikes_pct(ctx: &ReducerContext, unit: &WorldEntity, profile: CombatProfile) -> u32 {
    if unit.class() != CLASS_DRUID || !profile.is_natural() {
        return 0;
    }
    crate::spell::auras_on(ctx, unit.guid)
        .find(|aura| crate::modifiers::is_predatory_strikes(aura.spell_id, aura.eff_kind))
        .map_or(0, |aura| aura.amount.max(0) as u32)
}

/// Base AP before modifiers from the given effective Strength and Agility; may be negative.
pub(crate) fn base_melee_attack_power(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    strength: u32,
    agility: u32,
) -> i32 {
    base_melee_attack_power_in(
        ctx,
        unit,
        crate::form::combat_profile(ctx, unit.guid),
        strength,
        agility,
    )
}

fn base_melee_attack_power_in(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    profile: CombatProfile,
    strength: u32,
    agility: u32,
) -> i32 {
    if !unit.is_player() && unit.sheet_ap_base != 0 {
        return unit.sheet_ap_base as i32;
    }
    base_melee_attack_power_for(
        unit.class(),
        profile,
        strength,
        agility,
        unit.level,
        predatory_strikes_pct(ctx, unit, profile),
    )
}

pub(crate) fn melee_attack_power(ctx: &ReducerContext, unit: &WorldEntity) -> f32 {
    melee_attack_power_in(ctx, unit, crate::form::combat_profile(ctx, unit.guid))
}

fn melee_attack_power_in(ctx: &ReducerContext, unit: &WorldEntity, profile: CombatProfile) -> f32 {
    total_attack_power(
        base_melee_attack_power_in(
            ctx,
            unit,
            profile,
            crate::modifiers::effective_stat(ctx, unit, crate::spell::STAT_STR),
            crate::modifiers::effective_stat(ctx, unit, crate::spell::STAT_AGI),
        ),
        crate::modifiers::combat_field_bonus(ctx, unit.guid, crate::spell::COMBAT_ATTACK_POWER),
        melee_attack_power_multiplier(ctx, unit.guid),
    )
}

/// The wire value of UNIT_FIELD_ATTACK_POWER_MULTIPLIER: the percent Auras' product minus 1.
pub(crate) fn melee_attack_power_multiplier(ctx: &ReducerContext, unit_guid: u64) -> f32 {
    crate::modifiers::attack_power_multiplier(
        ctx,
        unit_guid,
        lyracore_shared::spell::taxonomy::COMBAT_ATTACK_POWER_PCT,
    )
}

/// The wire value of UNIT_FIELD_RANGED_ATTACK_POWER_MULTIPLIER; wand users ignore it.
pub(crate) fn ranged_attack_power_multiplier(ctx: &ReducerContext, unit: &WorldEntity) -> f32 {
    if is_wand_user(unit.class()) {
        return 0.0;
    }
    crate::modifiers::attack_power_multiplier(
        ctx,
        unit.guid,
        lyracore_shared::spell::taxonomy::COMBAT_RANGED_ATTACK_POWER_PCT,
    )
}

/// The flat ranged attack power Auras add; wand users ignore them.
fn ranged_attack_power_bonus(ctx: &ReducerContext, unit: &WorldEntity) -> i32 {
    if is_wand_user(unit.class()) {
        return 0;
    }
    crate::modifiers::combat_field_bonus(
        ctx,
        unit.guid,
        lyracore_shared::spell::taxonomy::COMBAT_RANGED_ATTACK_POWER,
    )
}

/// The ranged sheet values with the chosen ammunition; `weapon` may carry a normalized delay.
pub(crate) fn ranged_values(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    weapon: Option<(u32, u32, u32, u8)>,
) -> (i32, f32, f32) {
    ranged_sheet_values(
        unit.class(),
        crate::form::combat_profile(ctx, unit.guid),
        crate::modifiers::effective_stat(ctx, unit, crate::spell::STAT_AGI),
        unit.level,
        weapon,
        ranged_attack_power_bonus(ctx, unit),
        ranged_attack_power_multiplier(ctx, unit),
        chosen_ammunition_damage(ctx, unit.guid, weapon),
    )
}

// vmangos _ApplyAmmoBonuses reads the choice, not a stack, so a stack's last shot keeps it.
fn chosen_ammunition_damage(
    ctx: &ReducerContext,
    player_guid: u64,
    weapon: Option<(u32, u32, u32, u8)>,
) -> f32 {
    use crate::items::weapon_subclass as ws;
    let Some((_, _, delay_ms, launcher @ (ws::BOW | ws::GUN | ws::CROSSBOW))) = weapon else {
        return 0.0;
    };
    chosen_ammo_template(ctx, player_guid, launcher).map_or(0.0, |ammo| {
        ammunition_damage(ammo.damage_min, ammo.damage_max, delay_ms)
    })
}

fn strike_marked_damage(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    strike: WeaponStrike,
) -> f32 {
    if !strike.ranged {
        return 0.0;
    }
    let bonus = ranged_attacker_ap_bonus(ctx, target.guid);
    if bonus == 0 {
        return 0.0;
    }
    let speed_ms = if strike.normalized && attacker.is_player() {
        normalized_speed_ms(ctx, attacker.guid, crate::items::equip_slot::RANGED)
    } else {
        ranged_attack_time(ctx, attacker)
    };
    crate::spell::bonuses::weapon_strike_bonus(
        ctx,
        attacker,
        crate::items::equip_slot::RANGED,
        attack_power_damage(bonus, speed_ms),
    )
}

fn strike_weapon_range(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    strike: WeaponStrike,
) -> Option<[f32; 2]> {
    if !attacker.is_player() {
        let range = if strike.ranged {
            with_creature_weapon_bonuses(ctx, attacker, creature_range(ctx, attacker, true))
        } else {
            main_hand_damage(ctx, attacker, false)
        };
        let happiness = crate::creatures::pet_care::swing_happiness_scale(ctx, attacker.guid);
        return Some(range.map(|damage| damage * happiness));
    }
    if !strike.ranged {
        return Some(main_hand_damage(ctx, attacker, strike.normalized));
    }
    let (dmin, dmax, delay, subclass) = equipped_ranged_weapon(ctx, attacker.guid)?;
    let delay = if strike.normalized {
        normalized_speed_ms(ctx, attacker.guid, crate::items::equip_slot::RANGED)
    } else {
        delay
    };
    let (_, min, max) = ranged_values(ctx, attacker, Some((dmin, dmax, delay, subclass)));
    Some([min, max].map(|damage| {
        crate::spell::bonuses::weapon_damage(
            ctx,
            attacker,
            crate::items::equip_slot::RANGED,
            damage,
        )
    }))
}

fn strike_amount(weapon: f32, bonus: f32, percent: u32) -> f32 {
    (weapon + bonus).max(0.0) * (percent as f32 / 100.0)
}

// Spell::TakeAmmo runs before the launch packet. Keep only the last
// thrown copy until the effects have read its weapon damage.
pub(crate) fn spend_ranged_ammo(ctx: &ReducerContext, player_guid: u64) -> Option<u64> {
    let mut weapon =
        crate::items::item_in_slot(ctx, player_guid, crate::items::equip_slot::RANGED)?;
    let tmpl = ctx.db.game_item_template().entry().find(weapon.entry)?;
    if tmpl.class != lyracore_shared::item::item_class::WEAPON
        || crate::items::item_is_broken(&tmpl, &weapon)
        || tmpl.subclass == crate::items::weapon_subclass::WAND
    {
        return None;
    }
    if tmpl.inventory_type == crate::items::invtype::THROWN {
        if tmpl.max_stack > 1 {
            if weapon.stack_count == 1 {
                return Some(weapon.guid);
            }
            spend_one(ctx, weapon);
        } else if weapon.durability > 0 {
            weapon.durability -= 1;
            weapon.update(ctx);
        }
    } else if let Some(ammo) = find_ammo(ctx, player_guid, tmpl.subclass) {
        spend_one(ctx, ammo);
    }
    None
}

pub(crate) fn spend_one(ctx: &ReducerContext, mut item: ItemInstance) {
    item.stack_count = item.stack_count.saturating_sub(1);
    if item.stack_count == 0 {
        crate::ItemInstance::delete(ctx, item.guid);
    } else {
        item.update(ctx);
    }
}

// vmangos WriteAmmoToPacket: a thrown weapon flies as itself; a launcher shows its loaded ammo.
pub(crate) fn ranged_projectile(ctx: &ReducerContext, player_guid: u64) -> Option<(u32, u32)> {
    let templates = ctx.db.game_item_template();
    let weapon = crate::items::item_in_slot(ctx, player_guid, crate::items::equip_slot::RANGED)?;
    let tmpl = templates.entry().find(weapon.entry)?;
    if tmpl.inventory_type == crate::items::invtype::THROWN {
        return Some((tmpl.display_id, u32::from(tmpl.inventory_type)));
    }
    // WriteAmmoToPacket reads PLAYER_AMMO_ID even when the last stack was spent.
    let selected = crate::client_state::ammo(ctx, player_guid);
    let ammo = (selected != 0)
        .then(|| templates.entry().find(selected))
        .flatten();
    Some(ammo.map_or((0, u32::from(tmpl.inventory_type)), |ammo| {
        (ammo.display_id, u32::from(ammo.inventory_type))
    }))
}

pub(crate) struct SwingRoll {
    pub can_dodge: bool,
    pub can_parry: bool,
    pub rolled: u32,
    pub hit_info: AttackOutcome,
    pub blocked: u32,
    /// Damage prevented by a white dodge or parry, including what armor would have stopped.
    pub avoided: u32,
}

impl SwingRoll {
    fn zero(hit_info: AttackOutcome) -> Self {
        Self {
            can_dodge: false,
            can_parry: false,
            rolled: 0,
            hit_info,
            blocked: 0,
            avoided: 0,
        }
    }
}

// `strike` is a firing queued strike; `None` rolls a white swing.
pub(crate) fn roll_swing(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    strike: Option<QueuedStrike>,
    target_faces_attacker: bool,
) -> SwingRoll {
    let range = if attacker.is_player() {
        MeleeRange::MainFractional(main_hand_damage(ctx, attacker, false))
    } else {
        MeleeRange::Main(crate::creatures::scale_hunter_pet_swing(
            ctx,
            attacker.guid,
            swing_range_ctx(ctx, attacker),
        ))
    };
    roll_swing_with_range(ctx, attacker, target, range, strike, target_faces_attacker)
}

#[derive(Clone, Copy)]
pub(super) enum MeleeRange {
    /// A creature's main hand, in whole points.
    Main((u32, u32)),
    /// A Character's main hand.
    MainFractional([f32; 2]),
    Off([f32; 2]),
}

impl MeleeRange {
    fn sample(self, weapon: u32, dither: u32) -> u32 {
        match self {
            Self::Main((min, max)) => min + weapon % (max - min + 1),
            Self::MainFractional(range) | Self::Off(range) => {
                round_weapon_damage(sample_damage(range, weapon), || dither)
            }
        }
    }
}

fn sample_damage([a, b]: [f32; 2], weapon: u32) -> f32 {
    let min = a.min(b).max(0.0);
    let max = if a.max(b) <= 0.0 { 5.0 } else { a.max(b) };
    min + (max - min) * (weapon as f32 / u32::MAX as f32)
}

fn round_weapon_damage(damage: f32, draw: impl FnOnce() -> u32) -> u32 {
    if damage.fract() > 0.0 {
        (f64::from(damage) + f64::from(draw() % 10_000) / 10_000.0) as u32
    } else {
        damage as u32
    }
}

#[test]
fn a_main_hand_hit_averages_the_sheet_damage() {
    // (attack power, weapon, average): 33 over 2 s adds 4.714, and over 1.9 s adds 4.479.
    for (ap, weapon, expected) in [
        (33.0, None, 6.214),
        (33.0, Some((1, 3, 1900)), 6.479),
        (0.0, Some((8, 12, 2600)), 10.0),
    ] {
        let sheet = super::tables::weapon_sheet_range(ap, weapon, 2000);
        let range = MeleeRange::MainFractional(sheet);
        let draws = 100_000u32;
        let total: u64 = (0..draws)
            .map(|i| u64::from(range.sample(i * (u32::MAX / draws), i % 10_000)))
            .sum();
        let average = total as f64 / f64::from(draws);
        assert!((average - expected).abs() < 0.01, "{ap} AP: {average}");
    }
}

#[test]
fn a_queued_strikes_block_roll_leaves_its_damage_rounding_alone() {
    let strike = |weapon| {
        resolve_swing(
            AttackOutcome::Normal,
            500,
            SwingRolls {
                weapon,
                glancing: 1.0,
                block: 0,
            },
            MeleeRange::MainFractional([5.5, 5.5]),
            Some(QueuedStrikeDamage {
                bonus: 11,
                ..Default::default()
            }),
            Defender {
                versus: crate::spell::bonuses::CreatureBonus::NONE,
                taken: crate::spell::bonuses::WeaponDamageTaken::NONE,
                reduction: 0.0,
                block_value: 3,
            },
        )
    };
    // Block roll 0 blocks 3 points of either 5 + 11 or 6 + 11.
    assert_eq!((strike(0).rolled, strike(0).blocked), (13, 3));
    assert_eq!((strike(9_999).rolled, strike(9_999).blocked), (14, 3));
}

#[test]
fn offhand_rolls_keep_fractional_damage_until_the_hit() {
    let range = MeleeRange::Off([3.25, 4.75]);
    assert_eq!(range.sample(0, 0), 3);
    assert_eq!(range.sample(u32::MAX, 9999), 5);
    assert_eq!(range.sample(u32::MAX / 2, 0), 4);
    for (draw, expected) in [(0, 32_500), (u32::MAX, 47_500)] {
        assert_eq!(
            (0..10_000)
                .map(|round| range.sample(draw, round))
                .sum::<u32>(),
            expected
        );
    }
}

pub(super) fn roll_swing_with_range(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    range: MeleeRange,
    strike: Option<QueuedStrike>,
    target_faces_attacker: bool,
) -> SwingRoll {
    let attack_type = match range {
        MeleeRange::Main(_) | MeleeRange::MainFractional(_) => AttackType::Melee,
        MeleeRange::Off(_) => AttackType::OffHand,
    };
    // vmangos RollMeleeOutcomeAgainst and SpellHitResult answer evade before any other outcome.
    if crate::creatures::eventai::movement::evading(ctx, target.guid) {
        return SwingRoll::zero(AttackOutcome::Evade);
    }
    let school_mask = attacker.melee_school_mask();
    // vmangos refuses a white swing in CalculateMeleeDamage and a queued strike in SpellHitResult.
    if crate::spell::immune_to_school(ctx, target, school_mask) {
        return SwingRoll::zero(AttackOutcome::Immune);
    }
    let (outcome, table) = roll_attack(
        ctx,
        attacker,
        target,
        attack_type,
        strike.map(|strike| strike.spell),
        target_faces_attacker,
    );
    let stream = crate::conformance_rolls::RollStream::Swing(attacker.guid);
    let rolls = SwingRolls {
        weapon: crate::conformance_rolls::draw(ctx, stream),
        block: crate::conformance_rolls::draw(ctx, stream) % 10_000,
        glancing: if outcome == AttackOutcome::Glancing {
            glancing_multiplier(
                table.glancing_difference,
                is_wand_user(attacker.class()),
                crate::conformance_rolls::draw(ctx, stream),
            )
        } else {
            1.0
        },
    };
    let reduction = if school_mask == SCHOOL_MASK_PHYSICAL {
        armor_reduction(
            crate::spell::armor_against(ctx, attacker.guid, target),
            attacker.level,
        )
    } else {
        0.0
    };
    let slot = match attack_type {
        AttackType::Melee => crate::items::equip_slot::MAINHAND,
        AttackType::OffHand => crate::items::equip_slot::OFFHAND,
        AttackType::Ranged => crate::items::equip_slot::RANGED,
    };
    let defender = Defender {
        versus: creature_bonus(ctx, attacker, target.guid, slot, false),
        taken: crate::spell::bonuses::WeaponDamageTaken::of(
            ctx,
            target.guid,
            school_mask,
            attack_type == AttackType::Ranged,
        ),
        reduction,
        block_value: defender_block_value(ctx, target),
    };
    let mut swing = resolve_swing(
        outcome,
        table.partial_block,
        rolls,
        range,
        strike.map(|strike| strike.damage),
        defender,
    );
    swing.can_dodge = table.dodge > 0;
    swing.can_parry = table.parry > 0;
    swing
}

fn effective_block_value(shield: u32, strength: u32, bonus: i32) -> u32 {
    if shield == 0 {
        return 0;
    }
    (i64::from(shield) + i64::from(strength / 20) + i64::from(bonus) - 1)
        .clamp(0, i64::from(u32::MAX)) as u32
}

pub(crate) fn defender_block_value(ctx: &ReducerContext, target: &WorldEntity) -> u32 {
    if target.is_player() {
        let value = effective_block_value(
            equipped_shield_block(ctx, target),
            crate::modifiers::effective_stat(ctx, target, crate::spell::STAT_STR),
            crate::modifiers::aura_total(ctx, target.guid, |a| {
                a.eff_kind == crate::spell::A_FLAG && a.eff_p1 == 158
            }),
        );
        (value as f32 * crate::spell::bonuses::flag_multiplier(ctx, target.guid, 150)) as u32
    } else {
        target.level / 2
            + crate::modifiers::effective_stat(ctx, target, crate::spell::STAT_STR) / 20
    }
}

struct SwingRolls {
    weapon: u32,
    glancing: f32,
    block: u32,
}

struct Defender {
    versus: crate::spell::bonuses::CreatureBonus,
    taken: crate::spell::bonuses::WeaponDamageTaken,
    reduction: f32,
    block_value: u32,
}

fn resolve_swing(
    outcome: AttackOutcome,
    partial_block_bp: u32,
    rolls: SwingRolls,
    range: MeleeRange,
    strike: Option<QueuedStrikeDamage>,
    defender: Defender,
) -> SwingRoll {
    // The block draw decides a queued strike's partial block, so its weapon draw also rounds.
    let dither = if strike.is_some() {
        rolls.weapon % 10_000
    } else {
        rolls.block
    };
    let weapon = range.sample(rolls.weapon, dither);
    let base = strike.map_or_else(
        || defender.versus.apply(weapon),
        |strike| {
            crate::spell::apply_spell_mod(
                defender.versus.apply(weapon.saturating_add(strike.bonus)),
                strike.mod_flat,
                strike.mod_pct,
            )
        },
    );
    let base = defender.taken.apply(base);
    let dmg = match outcome {
        AttackOutcome::Dodge | AttackOutcome::Parry => {
            return SwingRoll {
                avoided: if strike.is_none() { base } else { 0 },
                ..SwingRoll::zero(outcome)
            };
        }
        AttackOutcome::Miss
        | AttackOutcome::Immune
        | AttackOutcome::Resist
        | AttackOutcome::Evade => {
            return SwingRoll::zero(outcome);
        }
        // Queued spell crits apply the modified bonus before armor. White swings
        // double the truncated armored hit and never read spell modifiers.
        AttackOutcome::Crit => match strike {
            Some(strike) => after_armor(
                (crate::spell::critical_damage_under(base, 2, strike.crit_mods) as f32
                    * defender.versus.crit_multiplier) as u32,
                defender.reduction,
            ),
            None => defender
                .versus
                .white_crit(after_armor(base, defender.reduction)),
        },
        AttackOutcome::Glancing => {
            let damage = after_armor(base, defender.reduction);
            let glanced = (damage as f32 * rolls.glancing) as u32;
            glanced.max(u32::from(strike.is_some() && damage > 0))
        }
        AttackOutcome::Crushing => {
            let damage = after_armor(base, defender.reduction);
            damage.saturating_add(damage / 2)
        }
        AttackOutcome::Normal | AttackOutcome::Block => after_armor(base, defender.reduction),
    };
    // vmangos rolls a queued strike's partial block after the table; it keeps its table outcome.
    let blocks = match strike {
        Some(_) => rolls.block < partial_block_bp,
        None => outcome == AttackOutcome::Block,
    };
    let blocked = if blocks {
        defender.block_value.min(dmg)
    } else {
        0
    };
    SwingRoll {
        rolled: dmg - blocked,
        blocked,
        ..SwingRoll::zero(outcome)
    }
}

pub(crate) fn ranged_school(ctx: &ReducerContext, guid: u64) -> u8 {
    crate::items::item_in_slot(ctx, guid, crate::items::equip_slot::RANGED)
        .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
        .map_or(0, |weapon| weapon.damage_school.min(6))
}

pub(crate) struct RangedRoll {
    pub(crate) damage: u32,
    pub(crate) outcome: AttackOutcome,
    pub(crate) resisted: u32,
    pub(crate) blocked: u32,
}

impl RangedRoll {
    fn avoided(outcome: AttackOutcome) -> Self {
        Self {
            damage: 0,
            outcome,
            resisted: 0,
            blocked: 0,
        }
    }
}

pub(super) const SPELL_ATTR_NO_ACTIVE_DEFENSE: u32 = 0x0020_0000;
pub(super) const SPELL_ATTR_EX3_COMPLETELY_BLOCKED: u32 = 0x0000_0008;

// Only a melee or ranged damage-class spell blocks, not a wand's Shoot, nor one
// `IsSpellPartiallyBlocked` excludes by attribute.
fn rolls_spell_block(
    ctx: &ReducerContext,
    stream: crate::conformance_rolls::RollStream,
    spell_id: u32,
    partial_block_bp: u32,
) -> bool {
    partial_block_bp > 0
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .is_some_and(|spell| {
                matches!(
                    spell.damage_class,
                    crate::spell::proc::DAMAGE_CLASS_MELEE
                        | crate::spell::proc::DAMAGE_CLASS_RANGED
                ) && spell.attributes & SPELL_ATTR_NO_ACTIVE_DEFENSE == 0
                    && spell.attributes_ex_3 & SPELL_ATTR_EX3_COMPLETELY_BLOCKED == 0
            })
        && crate::conformance_rolls::draw(ctx, stream) % 10_000 < partial_block_bp
}

/// A cast Spell's partial block: its damage after the block and the amount blocked.
/// The draw comes from the Caster stream, after the cast's hit roll and the effect's other draws.
pub(crate) fn block_cast_spell(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    spell: &crate::Spell,
    attack_type: AttackType,
    rolled: u32,
) -> (u32, u32) {
    if !matches!(
        spell.damage_class,
        crate::spell::proc::DAMAGE_CLASS_MELEE | crate::spell::proc::DAMAGE_CLASS_RANGED
    ) {
        return (rolled, 0);
    }
    let table = attack_table_for(
        ctx,
        attacker,
        target,
        attack_type,
        Some(DeliveredSpell::cast(spell)),
        super::attack_table::target_faces(ctx, attacker, target),
    );
    let stream = crate::conformance_rolls::RollStream::Caster(attacker.guid);
    if !rolls_spell_block(ctx, stream, spell.spell_id, table.partial_block) {
        return (rolled, 0);
    }
    let blocked = defender_block_value(ctx, target).min(rolled);
    (rolled - blocked, blocked)
}

/// Deals a cast Spell's damage after its partial block; returns the damage dealt and absorbed.
/// A block arms the target's Revenge, and a full block still fires an untriggered hit's procs.
pub(crate) fn deal_blocked_spell_damage(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    damage: i32,
    blocked: u32,
    school_mask: u8,
    hit: Hit,
) -> (u32, u32) {
    let hit = hit.with_block(blocked);
    let dealt = deal_damage(ctx, caster_guid, target_guid, damage, school_mask, hit);
    if blocked == 0 {
        return dealt;
    }
    arm_react(
        ctx,
        target_guid,
        ReactKind::Defense {
            attacker: caster_guid,
            outcome: AttackOutcome::Block,
        },
    );
    if damage <= 0 && hit.source != HitSource::Triggered {
        crate::spell::proc::run_unlanded_proc_pass(
            ctx,
            caster_guid,
            target_guid,
            &hit,
            AttackOutcome::Normal,
            (0, 0),
        );
    }
    dealt
}

pub(crate) fn roll_ranged_swing(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
    ranged_spell_id: u32,
    (dmin, dmax): (u32, u32),
) -> RangedRoll {
    let school = ranged_school(ctx, attacker.guid);
    let spell_school_mask = ctx
        .db
        .game_spell()
        .spell_id()
        .find(ranged_spell_id)
        .map_or(SCHOOL_MASK_PHYSICAL, |spell| spell.school_mask);
    if crate::creatures::eventai::movement::evading(ctx, target.guid) {
        return RangedRoll::avoided(AttackOutcome::Evade);
    }
    // vmangos SpellHitResult: IsImmuneToSpell takes Shoot's school, IsImmuneToDamage the wand's.
    if crate::spell::immune_to_school(ctx, target, spell_school_mask | (1 << school)) {
        return RangedRoll::avoided(AttackOutcome::Immune);
    }
    let (outcome, table) = roll_attack(
        ctx,
        attacker,
        target,
        AttackType::Ranged,
        None,
        super::attack_table::target_faces(ctx, attacker, target),
    );
    let weapon = crate::conformance_rolls::draw(
        ctx,
        crate::conformance_rolls::RollStream::Swing(attacker.guid),
    );
    let base = dmin + weapon % (dmax.saturating_sub(dmin) + 1);
    let versus = creature_bonus(
        ctx,
        attacker,
        target.guid,
        crate::items::equip_slot::RANGED,
        false,
    );
    let base = versus.apply(base);
    let base = if school == 0 {
        crate::spell::bonuses::weapon_damage_taken(ctx, target.guid, base, true)
    } else {
        crate::spell::bonuses::AttackDamageTaken::of(ctx, target.guid, true).scale(
            base as f32,
            crate::spell::bonuses::damage_taken_multiplier(ctx, target.guid, 1 << school),
        ) as u32
    };
    let pre_mit = match outcome {
        AttackOutcome::Miss
        | AttackOutcome::Dodge
        | AttackOutcome::Parry
        | AttackOutcome::Immune
        | AttackOutcome::Resist
        | AttackOutcome::Evade => return RangedRoll::avoided(outcome),
        AttackOutcome::Crit if school == 0 => versus.white_crit(base),
        AttackOutcome::Crit => ((base + base / 2) as f32 * versus.crit_multiplier) as u32,
        AttackOutcome::Normal
        | AttackOutcome::Glancing
        | AttackOutcome::Crushing
        | AttackOutcome::Block => base,
    };
    // The block draw follows the weapon draw.
    let blocks = rolls_spell_block(
        ctx,
        crate::conformance_rolls::RollStream::Swing(attacker.guid),
        ranged_spell_id,
        table.partial_block,
    );
    let block_value = || defender_block_value(ctx, target);
    if school != 0 {
        let blocked = if blocks {
            block_value().min(pre_mit)
        } else {
            0
        };
        let unblocked = pre_mit - blocked;
        let after_resist = crate::spell::apply_resistance(
            ctx,
            target.guid,
            attacker.guid,
            1 << school,
            unblocked as i32,
            0,
        )
        .max(0) as u32;
        return RangedRoll {
            damage: after_resist,
            outcome,
            resisted: unblocked.saturating_sub(after_resist),
            blocked,
        };
    }
    let mitigated = armor_mitigated(
        pre_mit,
        crate::spell::armor_against(ctx, attacker.guid, target),
        attacker.level,
    );
    let blocked = if blocks {
        block_value().min(mitigated)
    } else {
        0
    };
    RangedRoll {
        damage: mitigated - blocked,
        outcome,
        resisted: 0,
        blocked,
    }
}

#[cfg(test)]
mod weapon_strike_tests {
    use super::{finish_weapon_strike, normalized_speed_for, sample_damage, strike_amount};

    #[test]
    fn a_weapon_spell_that_skips_armor_preserves_average_damage() {
        let damage = 40.0 + super::attack_power_damage(33, 2000);
        for (percent, expected) in [(150, 67.0714), (70, 31.3)] {
            let weapon = sample_damage([damage; 2], 0);
            let total: u32 = (0..10_000)
                .map(|draw| {
                    finish_weapon_strike(
                        strike_amount(weapon, 0.0, percent),
                        None,
                        None::<fn(u32) -> u32>,
                        || draw,
                    )
                })
                .sum();
            let average = f64::from(total) / 10_000.0;
            assert!((average - expected).abs() < 0.001, "{percent}%: {average}");
        }
    }

    #[test]
    fn a_physical_weapon_spell_cuts_at_crit_and_armor() {
        let weapon = 40.0 + super::attack_power_damage(33, 2000);
        let crit = |damage| {
            let damage = crate::spell::critical_damage_under(damage, 2, (0, 25));
            (damage as f32 * 1.01) as u32
        };
        for (percent, reduction, critical, expected) in [
            (150, 0.0, false, 67),
            (70, 0.0, false, 31),
            (150, 0.25, false, 50),
            (150, 0.0, true, 151),
            (150, 0.25, true, 113),
        ] {
            let drew = std::cell::Cell::new(false);
            let damage = finish_weapon_strike(
                strike_amount(weapon, 0.0, percent),
                Some(reduction),
                critical.then_some(crit),
                || {
                    drew.set(true);
                    9_999
                },
            );
            assert_eq!(
                damage, expected,
                "{percent}% at {reduction}, crit={critical}"
            );
            assert!(!drew.get());
        }
    }

    #[test]
    fn a_weapon_percent_scales_the_weapon_roll_and_the_flat_bonus_together() {
        assert_eq!(strike_amount(40.25, 10.25, 150), 75.75);
    }

    #[test]
    fn a_damage_spell_mod_applies_after_the_weapon_percent() {
        let base = strike_amount(40.25, 10.25, 150);
        assert_eq!(
            crate::spell::bonuses::weapon_spell_damage_mod(base, (5, 25)),
            100.9375
        );
    }

    #[test]
    fn normalized_speed_follows_the_weapon_type() {
        use crate::items::{invtype as t, weapon_subclass as ws};
        assert_eq!(normalized_speed_for(None), 2400);
        assert_eq!(normalized_speed_for(Some((t::WEAPON, ws::DAGGER))), 1700);
        assert_eq!(normalized_speed_for(Some((t::WEAPON, ws::SWORD_1H))), 2400);
        assert_eq!(
            normalized_speed_for(Some((t::TWO_HAND_WEAPON, ws::STAFF))),
            3300
        );
        assert_eq!(normalized_speed_for(Some((t::THROWN, ws::THROWN))), 2800);
    }
}

#[cfg(test)]
mod attacker_bonus_tests {
    // Hunter's Mark rank 4 gives 110 ranged attack power: 22 damage on a 2.8 s bow, as vmangos
    // MeleeDamageBonusDone adds APbonus / 14 times the speed in seconds.
    #[test]
    fn attacker_attack_power_adds_its_fourteenth_per_second_of_weapon_speed() {
        assert_eq!(super::attack_power_damage(110, 2800), 22.0);
        assert_eq!(super::attack_power_damage(20, 3500), 5.0);
        assert_eq!(super::attack_power_damage(0, 2800), 0.0);
    }
}

#[cfg(test)]
mod weapon_damage_tests {
    use super::add_weapon_damage;

    #[test]
    fn flat_weapon_damage_applies_after_template_rounding_and_clamps() {
        assert_eq!(add_weapon_damage(10.6, 20), 31);
        assert_eq!(add_weapon_damage(10.4, -20), 0);
        assert_eq!(add_weapon_damage(u32::MAX as f32, i32::MAX), u32::MAX);
    }
}

#[cfg(test)]
mod seal_tests {
    use super::seal_swing_holy;

    #[test]
    fn seal_swing_holy_scales_with_coeff_and_speed() {
        assert_eq!(seal_swing_holy(0, 2000), 0);
        assert_eq!(seal_swing_holy(108, 2000), 2);
        assert_eq!(seal_swing_holy(216, 2000), 4);
        assert_eq!(seal_swing_holy(216, 3600), 7);
    }
}

#[cfg(test)]
mod queued_strike_tests {
    use super::{QueuedStrikeDamage, SwingRolls};
    use crate::combat::AttackOutcome;

    fn resolve_swing(
        outcome: AttackOutcome,
        partial_block_bp: u32,
        rolls: SwingRolls,
        range: (u32, u32),
        strike: Option<QueuedStrikeDamage>,
        armor_pct: u32,
        block_value: u32,
    ) -> (u32, AttackOutcome, u32) {
        let roll = super::resolve_swing(
            outcome,
            partial_block_bp,
            rolls,
            super::MeleeRange::Main(range),
            strike,
            super::Defender {
                versus: crate::spell::bonuses::CreatureBonus::NONE,
                taken: crate::spell::bonuses::WeaponDamageTaken::NONE,
                reduction: armor_pct as f32 / 100.0,
                block_value,
            },
        );
        (roll.rolled, roll.hit_info, roll.blocked)
    }

    fn rolls(block: u32) -> SwingRolls {
        SwingRolls {
            weapon: 0,
            glancing: 0.91,
            block,
        }
    }

    fn heroic_strike(bonus: u32) -> Option<QueuedStrikeDamage> {
        Some(QueuedStrikeDamage {
            bonus,
            ..Default::default()
        })
    }

    #[test]
    fn only_white_dodges_and_parries_preserve_pre_armor_damage_for_rage() {
        let roll = |outcome, strike| {
            super::resolve_swing(
                outcome,
                0,
                SwingRolls {
                    weapon: 7,
                    glancing: 1.0,
                    block: 0,
                },
                super::MeleeRange::Main((100, 110)),
                strike,
                super::Defender {
                    versus: crate::spell::bonuses::CreatureBonus::NONE,
                    taken: crate::spell::bonuses::WeaponDamageTaken::NONE,
                    reduction: 0.5,
                    block_value: 200,
                },
            )
        };
        let resisted = roll(AttackOutcome::Resist, heroic_strike(11));
        assert_eq!(
            (resisted.rolled, resisted.blocked, resisted.avoided),
            (0, 0, 0)
        );
        for outcome in [AttackOutcome::Dodge, AttackOutcome::Parry] {
            let white = roll(outcome, None);
            assert_eq!((white.rolled, white.blocked, white.avoided), (0, 0, 107));
            assert_eq!(roll(outcome, heroic_strike(11)).avoided, 0);
        }
        for outcome in [
            AttackOutcome::Miss,
            AttackOutcome::Immune,
            AttackOutcome::Evade,
            AttackOutcome::Block,
        ] {
            let white = roll(outcome, None);
            assert_eq!((white.rolled, white.avoided), (0, 0));
        }
    }

    #[test]
    fn a_shield_adds_one_block_value_per_twenty_strength_after_the_first_twenty() {
        assert_eq!(super::effective_block_value(0, 100, 23), 0);
        assert_eq!(super::effective_block_value(20, 40, 23), 44);
        assert_eq!(super::effective_block_value(20, 19, 0), 19);
        assert_eq!(super::effective_block_value(20, 20, 0), 20);
        assert_eq!(super::effective_block_value(20, 40, 0), 21);
    }

    #[test]
    fn white_outcomes_multiply_the_truncated_armor_result() {
        let hit = |outcome, base, strike| {
            super::resolve_swing(
                outcome,
                0,
                rolls(0),
                super::MeleeRange::Main((base, base)),
                strike,
                super::Defender {
                    versus: crate::spell::bonuses::CreatureBonus::NONE,
                    taken: crate::spell::bonuses::WeaponDamageTaken::NONE,
                    reduction: super::armor_reduction(100, 10),
                    block_value: 0,
                },
            )
            .rolled
        };
        assert_eq!(hit(AttackOutcome::Normal, 100, None), 92);
        assert_eq!(hit(AttackOutcome::Crit, 100, None), 184);
        assert_eq!(hit(AttackOutcome::Crit, 100, heroic_strike(0)), 185);
        assert_eq!(hit(AttackOutcome::Crushing, 100, None), 138);
        assert_eq!(hit(AttackOutcome::Glancing, 100, None), 83);
        assert_eq!(hit(AttackOutcome::Glancing, 1, None), 0);
        assert_eq!(hit(AttackOutcome::Glancing, 1, heroic_strike(0)), 1);
    }

    #[test]
    fn a_queued_strike_can_crit_and_be_blocked() {
        // (100 + 11) doubled by the crit, halved by armor, then 30 blocked.
        assert_eq!(
            resolve_swing(
                AttackOutcome::Crit,
                10_000,
                rolls(0),
                (100, 100),
                heroic_strike(11),
                50,
                30
            ),
            (81, AttackOutcome::Crit, 30)
        );
    }

    #[test]
    fn a_blocked_queued_strike_keeps_its_glancing_outcome() {
        // (100 + 11) glances to 101, then 30 of it is blocked.
        assert_eq!(
            resolve_swing(
                AttackOutcome::Glancing,
                10_000,
                rolls(0),
                (100, 100),
                heroic_strike(11),
                0,
                30
            ),
            (71, AttackOutcome::Glancing, 30)
        );
    }

    #[test]
    fn a_white_swing_blocks_from_its_table_band() {
        assert_eq!(
            resolve_swing(AttackOutcome::Block, 0, rolls(0), (100, 100), None, 50, 30),
            (20, AttackOutcome::Block, 30)
        );
    }

    #[test]
    fn a_queued_strike_misses_its_block_roll_above_the_block_chance() {
        assert_eq!(
            resolve_swing(
                AttackOutcome::Normal,
                5_000,
                rolls(5_000),
                (100, 100),
                heroic_strike(11),
                0,
                30
            ),
            (111, AttackOutcome::Normal, 0)
        );
    }

    #[test]
    fn damage_modifiers_scale_the_weapon_and_the_bonus_together() {
        let maul = Some(QueuedStrikeDamage {
            bonus: 1000,
            mod_flat: 0,
            mod_pct: 100,
            crit_mods: (0, 50),
        });
        assert_eq!(
            resolve_swing(AttackOutcome::Crit, 0, rolls(9_999), (1, 1), maul, 0, 0),
            (5005, AttackOutcome::Crit, 0)
        );
        assert_eq!(
            resolve_swing(AttackOutcome::Normal, 0, rolls(9_999), (1, 1), maul, 0, 0),
            (2002, AttackOutcome::Normal, 0)
        );
    }

    #[test]
    fn zero_damage_stays_zero_on_a_glancing_hit() {
        assert_eq!(
            resolve_swing(AttackOutcome::Glancing, 0, rolls(9_999), (0, 0), None, 0, 0),
            (0, AttackOutcome::Glancing, 0)
        );
    }

    #[test]
    fn a_glancing_strike_reduces_the_whole_hit() {
        assert_eq!(
            resolve_swing(
                AttackOutcome::Glancing,
                0,
                rolls(9_999),
                (100, 100),
                heroic_strike(100),
                0,
                0
            ),
            (182, AttackOutcome::Glancing, 0)
        );
    }
}
