use super::CastRefusalReason;
use crate::Aura;

pub(crate) fn cost_gate_blocks(refuses_short_cost: bool, power: u32, cost: u32) -> bool {
    refuses_short_cost && power < cost
}

pub(crate) fn cost_refusal_reason(power_type: u8) -> CastRefusalReason {
    if power_type == lyracore_shared::packing::power_type::HEALTH {
        CastRefusalReason::CasterAuraState
    } else {
        CastRefusalReason::NoPower
    }
}

pub(crate) fn level_gate_blocks(is_player: bool, spell_level: u8, caster_level: u8) -> bool {
    is_player && spell_level > 0 && (caster_level as u32) < spell_level as u32
}

pub(crate) fn healed_value(health: u32, max_health: u32, basis: i32) -> u32 {
    let gain = basis.max(0) as u32;
    health.saturating_add(gain).min(max_health)
}

pub(crate) fn damaged_value(health: u32, basis: i32) -> u32 {
    health.saturating_sub(basis.max(0) as u32)
}

pub(crate) fn energized_value(power: u32, max_power: u32, basis: i32) -> u32 {
    let gain = basis.max(0) as u32;
    power.saturating_add(gain).min(max_power)
}

impl crate::Spell {
    /// SpellCaster::CalculateSpellEffectValue caps the caster first, then subtracts
    /// the rank's level. A spell's base level need not be its rank level.
    pub(crate) fn effect_level_delta(&self, level: u32) -> i32 {
        let level = if self.max_level != 0 && level > u32::from(self.max_level) {
            u32::from(self.max_level)
        } else {
            level.max(self.base_level)
        };
        level.min(i32::MAX as u32) as i32 - i32::from(self.spell_level)
    }
}

pub(crate) fn effect_amount(
    base_points: i32,
    die_sides: i32,
    per_level: f32,
    level_delta: i32,
    roll: u32,
) -> i32 {
    let die = if die_sides > 1 {
        (roll % die_sides as u32) as i32
    } else {
        0
    };
    base_points
        .saturating_add((per_level * level_delta as f32) as i32)
        .saturating_add(die)
}

pub(crate) fn apply_spell_crit(dmg: i32, is_crit: bool) -> i32 {
    if is_crit {
        dmg * 3 / 2
    } else {
        dmg
    }
}

pub(crate) fn should_arm_spell_retaliation(
    caster_is_player: bool,
    target_is_player: bool,
    target_already_engaged: bool,
) -> bool {
    caster_is_player && !target_is_player && !target_already_engaged
}

// Damage logs carry one school index, so a multi-school mask uses its lowest bit.
pub(crate) fn school_index(school_mask: u8) -> u8 {
    if school_mask == 0 {
        0
    } else {
        school_mask.trailing_zeros() as u8
    }
}

/// Spell.dbc `DispelType` values.
pub(crate) const DISPEL_MAGIC: u8 = 1;
pub(crate) const DISPEL_POISON: u8 = 4;

const DISPEL_ALL: i32 = 7;
// vmangos DISPEL_ALL_MASK: Magic, Curse, Disease and Poison.
const DISPEL_ALL_MASK: u32 = 0b1_1110;

/// vmangos `GetDispellMask`: the dispel types bit by bit.
pub(super) fn dispel_mask(dispel_type: i32) -> Option<u32> {
    match dispel_type {
        DISPEL_ALL => Some(DISPEL_ALL_MASK),
        1..=31 => Some(1 << dispel_type),
        _ => None,
    }
}

pub(super) fn dispel_category_matches(category: i32, aura: u8) -> bool {
    // EffectDispel treats a negative misc value as DISPEL_ALL. Zero selects bit zero.
    let category = if category < 0 { DISPEL_ALL } else { category };
    let mask = if category == 0 {
        1
    } else {
        dispel_mask(category).unwrap_or(0)
    };
    mask & 1u32.checked_shl(u32::from(aura)).unwrap_or(0) != 0
}

pub(crate) fn apply_spell_mod(base: u32, flat: i32, pct: i32) -> u32 {
    apply_signed_spell_mod(i64::from(base), flat, pct).max(0) as u32
}

/// vmangos Player::ApplySpellMod on a signed base, which a school flat cost can make negative.
pub(crate) fn apply_signed_spell_mod(base: i64, flat: i32, pct: i32) -> i64 {
    (base + i64::from(flat)) * (100 + i64::from(pct)) / 100
}

pub(crate) fn apply_damage_pct(dmg: u32, pct: i32) -> u32 {
    ((dmg as i64 * (100 + pct).max(0) as i64) / 100) as u32
}

pub(crate) fn rederive_pool(
    login_max: u32,
    base_attr: u32,
    effective_attr: u32,
    per_point: fn(u32) -> u32,
) -> u32 {
    let from_base = per_point(base_attr);
    let from_eff = per_point(effective_attr);
    // Signed arithmetic keeps an unchanged attribute a no-op even when login_max is below from_base.
    (i128::from(login_max) - i128::from(from_base) + i128::from(from_eff))
        .clamp(0, i128::from(u32::MAX)) as u32
}

pub(crate) fn add_flat_pool_bonus(pool: u32, bonus: i32) -> u32 {
    (i128::from(pool) + i128::from(bonus)).clamp(0, i128::from(u32::MAX)) as u32
}

pub(crate) fn absorb_draw(remaining: i32, incoming: u32) -> (u32, i32, u32) {
    let pool = remaining.max(0) as u32;
    let absorbed = pool.min(incoming);
    let pool_left = (pool - absorbed) as i32;
    let leftover = incoming - absorbed;
    (absorbed, pool_left, leftover)
}

// shields must be sorted by aura id, oldest first.
pub(crate) fn drain_shields(shields: Vec<Aura>, incoming: u32) -> (Vec<Aura>, Vec<u64>, u32) {
    let mut remaining_damage = incoming;
    let mut updated = Vec::new();
    let mut deleted = Vec::new();
    for mut shield in shields {
        if remaining_damage == 0 {
            break;
        }
        let (_absorbed, pool_left, leftover) =
            absorb_draw(shield.amount_remaining, remaining_damage);
        remaining_damage = leftover;
        if pool_left <= 0 {
            deleted.push(shield.id);
        } else {
            shield.amount_remaining = pool_left;
            updated.push(shield);
        }
    }
    (updated, deleted, remaining_damage)
}

pub(crate) struct ManaShield {
    pub aura: Aura,
    /// Mana per point absorbed after spell modifiers.
    pub multiplier: f32,
}

pub(crate) struct ManaShieldDrain {
    pub updated: Vec<Aura>,
    pub deleted: Vec<u64>,
    pub remaining_damage: u32,
    pub mana_spent: u32,
}

/// vmangos HandleManaShield rolls the affordable damage and its mana cost independently.
/// A rounded-up last point can cost more than the mana left. Process oldest shields first.
pub(crate) fn drain_mana_shields(
    shields: Vec<ManaShield>,
    incoming: u32,
    mana: u32,
    mut round: impl FnMut(f32) -> u32,
) -> ManaShieldDrain {
    let mut drain = ManaShieldDrain {
        updated: Vec::new(),
        deleted: Vec::new(),
        remaining_damage: incoming,
        mana_spent: 0,
    };
    for ManaShield {
        mut aura,
        multiplier,
    } in shields
    {
        if drain.remaining_damage == 0 {
            break;
        }
        let pool = aura.amount_remaining.max(0) as u32;
        let mut absorbed = pool.min(drain.remaining_damage);
        if multiplier > 0.0 {
            let mana_left = mana - drain.mana_spent;
            absorbed = absorbed.min(round(mana_left as f32 / multiplier));
            drain.mana_spent += round(absorbed as f32 * multiplier).min(mana_left);
        }
        drain.remaining_damage -= absorbed;
        aura.amount_remaining = (pool - absorbed) as i32;
        if aura.amount_remaining == 0 {
            drain.deleted.push(aura.id);
        } else if absorbed > 0 {
            drain.updated.push(aura);
        }
    }
    drain
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::{
        A_ABSORB, A_MOD_RESISTANCE, P_NONE, P_SCHOOL_MASK, RESIST_ARMOR,
    };
    use spacetimedb::Timestamp;

    #[test]
    fn dispel_all_removes_magic_curse_disease_and_poison_only() {
        const STEALTH: u8 = 5;
        for aura in [DISPEL_MAGIC, 2, 3, DISPEL_POISON] {
            assert!(dispel_category_matches(7, aura), "type {aura}");
        }
        assert!(!dispel_category_matches(7, STEALTH));
        assert!(dispel_category_matches(-1, DISPEL_MAGIC));
        assert!(!dispel_category_matches(-1, STEALTH));
        assert!(dispel_category_matches(0, 0));
        assert!(!dispel_category_matches(0, DISPEL_MAGIC));
        assert!(!dispel_category_matches(
            i32::from(DISPEL_MAGIC),
            DISPEL_POISON
        ));
        assert!(dispel_category_matches(
            i32::from(DISPEL_POISON),
            DISPEL_POISON
        ));
        assert!(!dispel_category_matches(i32::from(DISPEL_POISON), 40));
    }

    #[test]
    fn a_health_shortfall_reports_the_caster_aura_state_and_any_other_cost_no_power() {
        use lyracore_shared::packing::power_type::{HEALTH, MANA, RAGE};
        assert_eq!(
            cost_refusal_reason(HEALTH),
            CastRefusalReason::CasterAuraState
        );
        assert_eq!(cost_refusal_reason(MANA), CastRefusalReason::NoPower);
        assert_eq!(cost_refusal_reason(RAGE), CastRefusalReason::NoPower);
    }

    fn aura(amount: i32, stacks: u8) -> Aura {
        Aura {
            id: 0,
            target_guid: 0,
            caster_guid: 0,
            spell_id: 0,
            slot: 0,
            level: 0,
            flags: 0,
            applied_at: Timestamp::UNIX_EPOCH,
            expires_at: Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind: A_MOD_RESISTANCE,
            amount,
            eff_p0: RESIST_ARMOR as i32,
            eff_p0_kind: P_SCHOOL_MASK,
            eff_p1: 0,
            period_ms: 0,
            amount_remaining: 0,
            stacks,
            next_tick_micros: 0,
            channel_target: 0,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: 0,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn school_index_names_the_lowest_school_in_the_mask() {
        use super::school_index;
        assert_eq!(school_index(0), 0);
        assert_eq!(school_index(0x01), 0);
        assert_eq!(school_index(0x02), 1);
        assert_eq!(school_index(0x04), 2);
        assert_eq!(school_index(0x08), 3);
        assert_eq!(school_index(0x10), 4);
        assert_eq!(school_index(0x20), 5);
        assert_eq!(school_index(0x40), 6);
        assert_eq!(school_index(0x14), 2);
    }

    #[test]
    fn apply_spell_mod_folds_flat_then_pct_and_floors_at_zero() {
        use super::apply_spell_mod;
        assert_eq!(apply_spell_mod(3000, 0, 0), 3000);
        assert_eq!(apply_spell_mod(3000, -200, 0), 2800);
        assert_eq!(apply_spell_mod(3000, -500, 0), 2500);
        assert_eq!(apply_spell_mod(100, -200, 0), 0);
        assert_eq!(apply_spell_mod(1000, 0, -10), 900);
        assert_eq!(apply_spell_mod(1000, -100, -10), 810);
    }

    fn shield(id: u64, amount_remaining: i32) -> Aura {
        Aura {
            id,
            amount_remaining,
            eff_kind: A_ABSORB,
            eff_p0: 0,
            eff_p0_kind: P_NONE,
            ..aura(0, 1)
        }
    }

    fn ids_and_pools(shields: &[Aura]) -> Vec<(u64, i32)> {
        shields.iter().map(|a| (a.id, a.amount_remaining)).collect()
    }

    #[test]
    fn drain_shields_single_shield_partial_and_exact_deplete() {
        let (updated, deleted, remaining) = drain_shields(vec![shield(5, 100)], 20);
        assert_eq!(ids_and_pools(&updated), vec![(5, 80)]);
        assert!(deleted.is_empty());
        assert_eq!(remaining, 0);
        let (updated, deleted, remaining) = drain_shields(vec![shield(7, 20)], 20);
        assert!(updated.is_empty());
        assert_eq!(deleted, vec![7]);
        assert_eq!(remaining, 0);
        let (updated, deleted, remaining) = drain_shields(vec![shield(9, 5)], 20);
        assert!(updated.is_empty());
        assert_eq!(deleted, vec![9]);
        assert_eq!(remaining, 15);
    }

    #[test]
    fn drain_shields_oldest_first_with_early_stop() {
        let (updated, deleted, remaining) = drain_shields(vec![shield(1, 30), shield(2, 50)], 60);
        assert_eq!(ids_and_pools(&updated), vec![(2, 20)]);
        assert_eq!(deleted, vec![1]);
        assert_eq!(remaining, 0);
        let (updated, deleted, remaining) =
            drain_shields(vec![shield(1, 50), shield(2, 50), shield(3, 50)], 40);
        assert_eq!(ids_and_pools(&updated), vec![(1, 10)]);
        assert!(deleted.is_empty());
        assert_eq!(remaining, 0);
    }

    fn mana_shield(id: u64, amount_remaining: i32, multiplier: f32) -> ManaShield {
        ManaShield {
            aura: shield(id, amount_remaining),
            multiplier,
        }
    }

    fn exact(value: f32) -> u32 {
        assert_eq!(value.fract(), 0.0);
        value as u32
    }

    #[test]
    fn a_mana_shield_costs_its_multiple_of_mana_per_point_absorbed() {
        let drain = drain_mana_shields(vec![mana_shield(3, 500, 2.0)], 100, 1000, exact);
        assert_eq!(ids_and_pools(&drain.updated), vec![(3, 400)]);
        assert!(drain.deleted.is_empty());
        assert_eq!((drain.remaining_damage, drain.mana_spent), (0, 200));
    }

    #[test]
    fn a_mana_shield_rounds_the_last_point_without_overspending() {
        for (round_up, expected) in [(false, (85, 30)), (true, (84, 31))] {
            let shields = vec![mana_shield(3, 500, 2.0), mana_shield(4, 500, 2.0)];
            let drain = drain_mana_shields(shields, 100, 31, |value| {
                if round_up {
                    value.ceil() as u32
                } else {
                    value.floor() as u32
                }
            });
            assert_eq!((drain.remaining_damage, drain.mana_spent), expected);
            assert_eq!(
                ids_and_pools(&drain.updated),
                vec![(3, 400 + expected.0 as i32)]
            );
        }
    }

    #[test]
    fn a_mana_shield_rounds_the_cost_after_limiting_the_absorb() {
        for cost in [4, 5] {
            let mut rolls = [(10.0 / 1.5, 7), (4.5, cost)].into_iter();
            let drain = drain_mana_shields(vec![mana_shield(3, 3, 1.5)], 100, 10, |value| {
                let (expected, result) = rolls.next().unwrap();
                assert_eq!(value, expected);
                result
            });
            assert_eq!(drain.deleted, vec![3]);
            assert_eq!((drain.remaining_damage, drain.mana_spent), (97, cost));
        }
    }

    #[test]
    fn a_mana_shield_with_no_mana_absorbs_nothing_and_stays() {
        let drain = drain_mana_shields(vec![mana_shield(3, 500, 2.0)], 100, 0, exact);
        assert!(drain.updated.is_empty() && drain.deleted.is_empty());
        assert_eq!((drain.remaining_damage, drain.mana_spent), (100, 0));
    }

    #[test]
    fn a_spent_mana_shield_is_removed_and_the_next_one_takes_the_rest() {
        let shields = vec![mana_shield(3, 40, 2.0), mana_shield(4, 500, 1.0)];
        let drain = drain_mana_shields(shields, 100, 1000, exact);
        assert_eq!(drain.deleted, vec![3]);
        assert_eq!(ids_and_pools(&drain.updated), vec![(4, 440)]);
        assert_eq!((drain.remaining_damage, drain.mana_spent), (0, 140));
    }

    #[test]
    fn a_mana_shield_without_a_multiple_absorbs_for_free() {
        let drain = drain_mana_shields(vec![mana_shield(3, 500, 0.0)], 100, 0, exact);
        assert_eq!(ids_and_pools(&drain.updated), vec![(3, 400)]);
        assert_eq!((drain.remaining_damage, drain.mana_spent), (0, 0));
    }

    #[test]
    fn drain_shields_empty_list_passes_incoming_through() {
        let (updated, deleted, remaining) = drain_shields(vec![], 42);
        assert!(updated.is_empty());
        assert!(deleted.is_empty());
        assert_eq!(remaining, 42);
    }
}
