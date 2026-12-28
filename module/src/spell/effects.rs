use std::cell::Cell;

use spacetimedb::ReducerContext;

use crate::game_world_entity;

use crate::game_melee_attack;

use super::formulas::{drain_mana_shields, ManaShield};
use super::{
    add_flat_pool_bonus, bonuses, drain_shields, rederive_pool, shed_auras,
    should_arm_spell_retaliation, A_ABSORB, COMBAT_ATTACK_POWER,
};
use crate::{game_aura, game_spell, Aura};
use lyracore_shared::packing::power_type;
use lyracore_shared::spell::taxonomy::{
    A_REFLECT_SCHOOL, A_SPLIT_DAMAGE_FLAT, P_MANA_SHIELD_MASK, SPELLMOD_OP_MULTIPLE_VALUE,
};

pub(crate) fn arm_spell_retaliation(ctx: &ReducerContext, caster_guid: u64, target_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) else {
        return;
    };
    if caster.dead || target.dead || caster.health == 0 || target.health == 0 {
        return;
    }
    crate::combat::engage_passive_creature(ctx, target_guid, caster_guid);
    let melee = ctx.db.game_melee_attack();
    let already_engaged = melee.attacker_guid().find(target_guid).is_some();
    if should_arm_spell_retaliation(caster.is_player(), target.is_player(), already_engaged) {
        crate::combat::arm_creature_engagement(ctx, target_guid, caster_guid, false);
    }
}

pub(crate) fn recompute_vitals(ctx: &ReducerContext, unit_guid: u64) {
    pool_changed(ctx, unit_guid, super::AuraProjections::default());
}

pub(super) fn pool_changed(ctx: &ReducerContext, unit_guid: u64, changes: super::AuraProjections) {
    crate::pass::run(ctx, || write_vitals(ctx, unit_guid, changes));
}

// Aura::HandleAuraModIncreaseHealthPercent preserves the living unit's health percentage.
fn endurance_health(health: u32, old_max: u32, new_max: u32) -> u32 {
    if health == 0 || old_max == new_max {
        return health;
    }
    let percent = health as f32 * 100.0 / old_max.max(1) as f32;
    ((new_max as f32 * percent / 100.0) as u32).max(1)
}

fn write_vitals(ctx: &ReducerContext, unit_guid: u64, changes: super::AuraProjections) {
    let entities = ctx.db.game_world_entity();
    let Some(mut e) = entities.guid().find(unit_guid) else {
        return;
    };
    if !e.is_player() {
        let (health, max_health, power, max_power) = (e.health, e.max_health, e.power, e.max_power);
        if crate::creatures::refold_pet_pools(ctx, &mut e) {
            if changes.health_percent && !e.dead && health > 0 && max_health != e.max_health {
                e.health = scaled_pool(health, max_health, e.max_health).max(1);
            }
            if changes.power_percent && !e.dead && max_power != e.max_power {
                e.power = scaled_pool(power, max_power, e.max_power);
            } else if changes.power_flat {
                let delta = i64::from(e.max_power) - i64::from(max_power);
                e.power = (i64::from(power) + delta).clamp(0, i64::from(e.max_power)) as u32;
            }
            e.update(ctx);
        }
        return;
    }
    let (race, class, _gender, _pt) = lyracore_shared::packing::unpack4(e.unit_bytes_0);
    let [stamina, intellect, new_spirit] =
        crate::modifiers::VITALS_STATS.map(|stat| crate::modifiers::effective_stat(ctx, &e, stat));
    let gear = |which| crate::items::equipped_stat_bonus(ctx, unit_guid, which);

    let (hp, mp) = crate::stats::player_pools(ctx, &e);
    let new_max_health = crate::stats::effective_max_health(
        ctx,
        &e,
        crate::stats::max_health_for(ctx, race, class, e.level),
        stamina,
        &hp,
    );

    let is_mana = lyracore_shared::packing::power_type::for_class(class)
        == lyracore_shared::packing::power_type::MANA;
    let own = e.own_pool();
    let base_power = if is_mana {
        add_flat_pool_bonus(
            rederive_pool(
                crate::stats::max_power_for(ctx, race, class, e.level),
                e.intellect,
                intellect,
                crate::stats::mana_from_intellect,
            ),
            gear(crate::items::EquipStat::Mana),
        )
    } else {
        crate::world::power_pool::physical_pool_max(own.power_type)
    };
    let new_max_power = mp.maximum(base_power, 0.0);

    if new_max_health == e.max_health && new_max_power == own.max && new_spirit == e.spirit {
        return;
    }

    if changes.bear_health_delta != 0 && !e.dead {
        let fraction = e.health as f32 / e.max_health.max(1) as f32;
        e.health = (e
            .max_health
            .saturating_add_signed(changes.bear_health_delta) as f32
            * fraction)
            .ceil() as u32;
    } else if changes.health_percent {
        e.health = endurance_health(e.health, e.max_health, new_max_health);
    }
    e.max_health = new_max_health;
    e.health = e.health.min(new_max_health);
    let power = if changes.power_percent && !e.dead && own.max != new_max_power {
        scaled_pool(own.current, own.max, new_max_power)
    } else if changes.power_flat && own.max != new_max_power {
        own.current
            .min(new_max_power)
            .saturating_add_signed(changes.power_delta)
    } else {
        own.current
    };
    e.set_own_pool(power.min(new_max_power), new_max_power);
    e.spirit = new_spirit;
    e.update(ctx);
}

fn scaled_pool(current: u32, old: u32, new: u32) -> u32 {
    let percent = current as f32 * 100.0 / old.max(1) as f32;
    ((new as f32 * percent / 100.0) as u32).min(new)
}

thread_local! {
    /// The unit whose sheet `recompute_sheet_once` holds, and whether the sheet is out of date.
    static HELD_SHEET: Cell<Option<(u64, bool)>> = const { Cell::new(None) };
}

/// Computes the unit's sheet once, after `body`, if `body` changes it. Until then its sheet columns
/// are out of date.
pub(crate) fn recompute_sheet_once(ctx: &ReducerContext, unit_guid: u64, body: impl FnOnce()) {
    let outer = HELD_SHEET.replace(Some((unit_guid, false)));
    body();
    if let Some((_, true)) = HELD_SHEET.replace(outer) {
        recompute_sheet(ctx, unit_guid);
    }
}

pub(crate) fn recompute_sheet(ctx: &ReducerContext, unit_guid: u64) {
    match HELD_SHEET.get() {
        Some((held, _)) if held == unit_guid => HELD_SHEET.set(Some((held, true))),
        _ => crate::pass::run(ctx, || write_sheet(ctx, unit_guid)),
    }
}

fn write_sheet(ctx: &ReducerContext, unit_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(mut e) = entities.guid().find(unit_guid) else {
        return;
    };
    if !e.is_player() {
        let unit = recompute_creature_swing_times(ctx, e);
        // The pet tab's attack power, multiplier, stats and swing range are on no stored column.
        if crate::creatures::pet_power::is_character_pet(&unit) {
            crate::native::pet::sheet_changed(ctx, &unit);
        }
        return;
    }
    #[cfg(feature = "conformance_test_fixture")]
    fixture::COMPUTED.set(fixture::COMPUTED.get() + 1);
    let eff_str =
        crate::modifiers::effective_stat(ctx, &e, lyracore_shared::spell::taxonomy::STAT_STR);
    let eff_agi =
        crate::modifiers::effective_stat(ctx, &e, lyracore_shared::spell::taxonomy::STAT_AGI);
    let ([str_bonus, agi_bonus, sta_bonus, int_bonus, spi_bonus], penalties) =
        crate::modifiers::sheet_stat_bonuses(ctx, &e);
    let [strength_penalty, agility_penalty, stamina_penalty, intellect_penalty, spirit_penalty] =
        penalties;
    let [offhand_min, offhand_max] = crate::combat::equipped_offhand_weapon_damage(ctx, unit_guid)
        .map(|weapon| crate::combat::swing::offhand_damage(ctx, &e, weapon))
        .unwrap_or_default();
    let details = Some(crate::world::SheetDetails {
        strength_penalty,
        agility_penalty,
        stamina_penalty,
        intellect_penalty,
        spirit_penalty,
        offhand_min,
        offhand_max,
    });

    let ap_base = crate::combat::base_melee_attack_power(ctx, &e, eff_str, eff_agi) as u32;
    let ap_mods = crate::modifiers::combat_field_bonus(ctx, unit_guid, COMBAT_ATTACK_POWER);
    let [dmg_min, dmg_max] = crate::combat::main_hand_damage(ctx, &e, false);
    let min_fraction = dmg_min.fract();
    let max_fraction = dmg_max.fract();
    let (dmg_min, dmg_max) = (dmg_min as u32, dmg_max as u32);
    let ap_modifiers = crate::combat::attack_power_modifiers(ctx, unit_guid, COMBAT_ATTACK_POWER);
    // Priest, mage and warlock ignore ranged AP modifiers.
    let ranged_ap_modifiers = if crate::combat::is_wand_user(e.class()) {
        0
    } else {
        crate::combat::attack_power_modifiers(
            ctx,
            unit_guid,
            lyracore_shared::spell::taxonomy::COMBAT_RANGED_ATTACK_POWER,
        )
    };
    let (ranged_ap, ranged_dmg_min, ranged_dmg_max) = crate::combat::ranged_values(
        ctx,
        &e,
        crate::combat::equipped_ranged_weapon(ctx, unit_guid),
    );
    let ranged_ap = ranged_ap as u32;
    let ap_multiplier = crate::combat::melee_attack_power_multiplier(ctx, unit_guid);
    let ranged_ap_multiplier = crate::combat::ranged_attack_power_multiplier(ctx, &e);
    let ranged_dmg_min =
        bonuses::weapon_damage(ctx, &e, crate::items::equip_slot::RANGED, ranged_dmg_min);
    let ranged_dmg_max =
        bonuses::weapon_damage(ctx, &e, crate::items::equip_slot::RANGED, ranged_dmg_max);
    let ranged_min_fraction = ranged_dmg_min.fract();
    let ranged_max_fraction = ranged_dmg_max.fract();
    let (ranged_dmg_min, ranged_dmg_max) = (ranged_dmg_min as u32, ranged_dmg_max as u32);
    let (dodge_pct, parry_pct, block_pct) = crate::combat::sheet_avoidance(ctx, &e, eff_agi);
    let mut tracking = [0u32; 2];
    let mut scaled = false;
    for aura in super::auras_on(ctx, unit_guid) {
        scaled |= aura.eff_kind == lyracore_shared::spell::taxonomy::A_MOD_STAT_PCT;
        if aura.eff_kind == super::A_FLAG
            && matches!(aura.eff_p1, 44 | 45)
            && (1..=32).contains(&aura.eff_p0)
        {
            tracking[(aura.eff_p1 - 44) as usize] |= 1u32 << (aura.eff_p0 - 1);
        }
    }
    let scaled_stats = scaled.then(|| {
        use lyracore_shared::spell::taxonomy::{STAT_INT, STAT_STA};
        crate::world::ScaledStats {
            strength: eff_str,
            agility: eff_agi,
            stamina: crate::modifiers::effective_stat(ctx, &e, STAT_STA),
            intellect: crate::modifiers::effective_stat(ctx, &e, STAT_INT),
        }
    });
    let [track_creatures, track_resources] = tracking;
    let crit_pct = crate::combat::effective_crit_percent(ctx, &e);
    let crit_bp = (crit_pct * 100.0) as u32;
    let ranged_crit_pct = crate::combat::effective_ranged_crit_percent(ctx, &e);
    let ranged_crit_bp = (ranged_crit_pct * 100.0) as u32;
    let swing_times = crate::combat::visible_swing_times(ctx, &e);
    let ranged_swing_time = crate::combat::visible_ranged_swing_time(ctx, &e);

    if details == e.sheet_details
        && scaled_stats == e.sheet_scaled_stats
        && str_bonus == e.sheet_str_bonus
        && agi_bonus == e.sheet_agi_bonus
        && sta_bonus == e.sheet_sta_bonus
        && int_bonus == e.sheet_int_bonus
        && spi_bonus == e.sheet_spi_bonus
        && ap_base == e.sheet_ap_base
        && ap_mods == e.sheet_ap_mods
        && ap_modifiers == e.sheet_ap_modifiers
        && ranged_ap_modifiers == e.sheet_ranged_ap_modifiers
        && dmg_min == e.sheet_dmg_min
        && dmg_max == e.sheet_dmg_max
        && min_fraction == e.sheet_dmg_min_fraction
        && max_fraction == e.sheet_dmg_max_fraction
        && track_creatures == e.sheet_track_creatures
        && track_resources == e.sheet_track_resources
        && block_pct == e.sheet_block_pct
        && dodge_pct == e.sheet_dodge_pct
        && parry_pct == e.sheet_parry_pct
        && crit_pct == e.sheet_crit_pct
        && crit_bp == e.sheet_crit_bp
        && ranged_crit_pct == e.sheet_ranged_crit_pct
        && ranged_crit_bp == e.sheet_ranged_crit_bp
        && ranged_ap == e.sheet_ranged_ap
        && ap_multiplier == e.sheet_ap_multiplier
        && ranged_ap_multiplier == e.sheet_ranged_ap_multiplier
        && ranged_dmg_min == e.sheet_ranged_dmg_min
        && ranged_dmg_max == e.sheet_ranged_dmg_max
        && ranged_min_fraction == e.sheet_ranged_dmg_min_fraction
        && ranged_max_fraction == e.sheet_ranged_dmg_max_fraction
        && swing_times == (e.swing_time_ms, e.off_hand_swing_time_ms)
        && ranged_swing_time == e.ranged_swing_time_ms
    {
        return;
    }
    e.sheet_details = details;
    e.sheet_scaled_stats = scaled_stats;
    e.sheet_str_bonus = str_bonus;
    e.sheet_agi_bonus = agi_bonus;
    e.sheet_sta_bonus = sta_bonus;
    e.sheet_int_bonus = int_bonus;
    e.sheet_spi_bonus = spi_bonus;
    e.sheet_ap_base = ap_base;
    e.sheet_ap_mods = ap_mods;
    e.sheet_ap_modifiers = ap_modifiers;
    e.sheet_ranged_ap_modifiers = ranged_ap_modifiers;
    e.sheet_dmg_min = dmg_min;
    e.sheet_dmg_max = dmg_max;
    e.sheet_dmg_min_fraction = min_fraction;
    e.sheet_dmg_max_fraction = max_fraction;
    e.sheet_track_creatures = track_creatures;
    e.sheet_track_resources = track_resources;
    e.sheet_block_pct = block_pct;
    e.sheet_dodge_pct = dodge_pct;
    e.sheet_parry_pct = parry_pct;
    e.sheet_crit_pct = crit_pct;
    e.sheet_crit_bp = crit_bp;
    e.sheet_ranged_crit_pct = ranged_crit_pct;
    e.sheet_ranged_crit_bp = ranged_crit_bp;
    e.sheet_ranged_ap = ranged_ap;
    e.sheet_ap_multiplier = ap_multiplier;
    e.sheet_ranged_ap_multiplier = ranged_ap_multiplier;
    e.sheet_ranged_dmg_min = ranged_dmg_min;
    e.sheet_ranged_dmg_max = ranged_dmg_max;
    e.sheet_ranged_dmg_min_fraction = ranged_min_fraction;
    e.sheet_ranged_dmg_max_fraction = ranged_max_fraction;
    (e.swing_time_ms, e.off_hand_swing_time_ms) = swing_times;
    e.ranged_swing_time_ms = ranged_swing_time;
    e.update(ctx);
}

fn recompute_creature_swing_times(
    ctx: &ReducerContext,
    mut e: crate::WorldEntity,
) -> crate::WorldEntity {
    let swing_times = crate::combat::visible_swing_times(ctx, &e);
    if swing_times == (e.swing_time_ms, e.off_hand_swing_time_ms) {
        return e;
    }
    (e.swing_time_ms, e.off_hand_swing_time_ms) = swing_times;
    e.update(ctx)
}

/// Keep the modified multiplier as a float until each Mana Shield roll.
fn mana_shield_multiplier(ctx: &ReducerContext, shield: &Aura) -> f32 {
    if shield.eff_p1 <= 0 {
        return 0.0;
    }
    let base = shield.eff_p1 as f32 / 100.0;
    let Some(hdr) = ctx.db.game_spell().spell_id().find(shield.spell_id) else {
        return base;
    };
    let (flat, pct) = super::spell_mod(ctx, shield.target_guid, SPELLMOD_OP_MULTIPLE_VALUE, &hdr);
    let flat = flat as f32;
    base + ((base + flat) * pct as f32 / 100.0 + flat)
}

fn split_share(left: u32, amount: i32, percent: bool) -> u32 {
    if percent {
        (u64::from(left) * amount.clamp(0, 100) as u64 / 100) as u32
    } else {
        left.min(amount.max(0) as u32)
    }
}

/// vmangos Unit::CalculateDamageAbsorbAndResist applies school and mana shields before
/// splitting the remaining damage. The entire transfer counts as absorbed on the first victim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn absorb_incoming(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    incoming: u32,
    school_mask: u8,
    spell_id: u32,
    periodic: bool,
    mut split_caster: impl FnMut(u64) -> Option<crate::WorldEntity>,
) -> u32 {
    if incoming == 0 {
        return 0;
    }
    let mut shields = Vec::new();
    let mut splits = Vec::new();
    for aura in super::auras_on(ctx, target_guid) {
        if aura.eff_p0 & i32::from(school_mask) == 0 {
            continue;
        }
        match aura.eff_kind {
            A_ABSORB => shields.push(aura),
            A_SPLIT_DAMAGE_FLAT | super::A_FLAG
                if (aura.eff_kind == A_SPLIT_DAMAGE_FLAT || aura.eff_p1 == 81)
                    && aura.caster_guid != target_guid
                    && aura.expires_at > crate::time::now(ctx) =>
            {
                splits.push(aura)
            }
            _ => {}
        }
    }
    let mut left = absorb_with_shields(ctx, target_guid, incoming, shields);
    if splits.is_empty() {
        return left;
    }
    let entities = ctx.db.game_world_entity();
    let (Some(target), Some(attacker)) = (
        entities.guid().find(target_guid),
        entities.guid().find(attacker_guid),
    ) else {
        return left;
    };
    splits.sort_by_key(|a| (a.eff_kind != A_SPLIT_DAMAGE_FLAT, a.id));
    for aura in splits {
        let Some(caster) = split_caster(aura.caster_guid) else {
            continue;
        };
        if caster.dead || caster.map_id != target.map_id || caster.instance_id != target.instance_id
        {
            continue;
        }
        let percent = aura.eff_kind != A_SPLIT_DAMAGE_FLAT;
        let share = split_share(
            left,
            crate::modifiers::stacked_amount(aura.amount, aura.stacks),
            percent,
        );
        left -= share;
        // Only flat transfers run a second shield and resistance pass.
        let (damage, absorbed) = if percent {
            (share, 0)
        } else {
            mitigate_share(
                ctx,
                &caster,
                (attacker_guid, attacker.level),
                share,
                school_mask,
                spell_id,
            )
        };
        crate::combat::damage::land_split_damage(
            ctx,
            attacker_guid,
            &caster,
            aura.spell_id,
            school_mask,
            (damage, absorbed),
            periodic,
        );
    }
    left
}

fn mitigate_share(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    attacker: (u64, u32),
    share: u32,
    school_mask: u8,
    spell_id: u32,
) -> (u32, u32) {
    // Even a fully shielded original hit produces a zero damage split log.
    if share == 0 {
        return (0, 0);
    }
    // The reference skips the entire second mitigation pass if the caster has a flat
    // split, even one for another school. This also terminates mutual blessings.
    let mut shields = Vec::new();
    for aura in super::auras_on(ctx, caster.guid) {
        if aura.eff_kind == A_SPLIT_DAMAGE_FLAT && aura.expires_at > crate::time::now(ctx) {
            return (share, 0);
        }
        if aura.eff_kind == A_ABSORB && aura.eff_p0 & i32::from(school_mask) != 0 {
            shields.push(aura);
        }
    }
    if super::immune_to_school(ctx, caster, school_mask)
        && !ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .is_some_and(|spell| spell.attributes & super::control::SPELL_ATTR_NO_IMMUNITIES != 0)
    {
        return (0, share);
    }
    let after_resist = super::resist_magic_damage(
        ctx,
        caster.guid,
        school_mask,
        attacker,
        share as i32,
        spell_id,
        true,
    )
    .max(0) as u32;
    let damage = absorb_with_shields(ctx, caster.guid, after_resist, shields);
    (damage, after_resist - damage)
}

fn absorb_with_shields(
    ctx: &ReducerContext,
    target_guid: u64,
    incoming: u32,
    mut shields: Vec<Aura>,
) -> u32 {
    if shields.is_empty() {
        return incoming;
    }
    shields.sort_by_key(|a| a.id);
    let (mana_shields, school_shields): (Vec<Aura>, Vec<Aura>) = shields
        .into_iter()
        .partition(|a| a.eff_p0_kind == P_MANA_SHIELD_MASK);
    let (mut updated, mut deleted, remaining_damage) = drain_shields(school_shields, incoming);
    let mana_shields = mana_shields
        .into_iter()
        .map(|aura| ManaShield {
            multiplier: mana_shield_multiplier(ctx, &aura),
            aura,
        })
        .collect();
    let target = ctx.db.game_world_entity().guid().find(target_guid);
    let mana = target
        .as_ref()
        .map_or(0, |target| target.spendable_power(power_type::MANA));
    let drain = drain_mana_shields(mana_shields, remaining_damage, mana, |value| {
        bonuses::round_damage(ctx, target_guid, value) as u32
    });
    if let Some(mut target) = target.filter(|_| drain.mana_spent > 0) {
        target.spend_power(power_type::MANA, drain.mana_spent);
        target.update(ctx);
    }
    updated.extend(drain.updated);
    deleted.extend(drain.deleted);
    for shield in updated {
        shield.update(ctx);
    }
    let mut depleted: Vec<_> = deleted
        .into_iter()
        .filter_map(|id| ctx.db.game_aura().id().find(id))
        .collect();
    // Depleting a ward ends its whole holder, including its reflection effect.
    if !depleted.is_empty() {
        for aura in super::auras_on(ctx, target_guid).filter(|a| a.eff_kind == A_REFLECT_SCHOOL) {
            if depleted.iter().any(|shield| {
                shield.spell_id == aura.spell_id && shield.caster_guid == aura.caster_guid
            }) {
                depleted.push(aura);
            }
        }
    }
    shed_auras(ctx, depleted);
    drain.remaining_damage
}

#[cfg(feature = "conformance_test_fixture")]
mod fixture {
    use std::cell::Cell;

    use spacetimedb::{reducer, ReducerContext};

    use crate::character::{apply_player_login, WorldEntry};
    use crate::game_account;

    thread_local! {
        pub(super) static COMPUTED: Cell<u32> = const { Cell::new(0) };
    }

    /// Enters the world as after a World Port and logs how many Character sheets that computes.
    #[reducer]
    pub fn debug_count_entry_sheets(
        ctx: &ReducerContext,
        character_guid: u64,
    ) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        let character = crate::helpers::character_by_guid(ctx, character_guid)
            .ok_or("Character no longer exists")?;
        let account = ctx
            .db
            .game_account()
            .id()
            .find(character.account_id)
            .ok_or("Account no longer exists")?;
        COMPUTED.set(0);
        apply_player_login(ctx, &account, character_guid, WorldEntry::WorldPort)?;
        spacetimedb::log::info!("sheet computations: {}", COMPUTED.get());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::endurance_health;

    #[test]
    fn soul_link_splits_the_remainder_after_flat_transfers() {
        let remaining = 107 - super::split_share(107, 15, false);
        assert_eq!(super::split_share(remaining, 30, true), 27);
        assert_eq!(super::split_share(u32::MAX, 100, true), u32::MAX);
        assert_eq!(super::split_share(0, 30, true), 0);
    }

    #[test]
    fn endurance_preserves_full_and_injured_health_without_reviving() {
        assert_eq!(endurance_health(469, 469, 492), 492);
        assert_eq!(endurance_health(246, 492, 469), 234);
        assert_eq!(endurance_health(1, 492, 469), 1);
        assert_eq!(endurance_health(0, 469, 492), 0);
    }
}
