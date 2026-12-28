use spacetimedb::ReducerContext;

use lyracore_shared::spell::taxonomy::{
    A_MOD_ATTACK_DAMAGE_TAKEN, A_MOD_DAMAGE_DONE_FLAT, A_MOD_DAMAGE_DONE_PCT, A_MOD_DAMAGE_TAKEN,
    A_MOD_DAMAGE_TAKEN_FLAT, A_MOD_HEALING_TAKEN, A_MOD_SCHOOL_CRIT,
    CAST_FLAG_JUDGEMENT_OF_COMMAND,
};

use super::{auras_on, spell_mod, spell_power, SPELLMOD_OP_DAMAGE};
use crate::{
    game_creature_template, game_item_template, game_spell, game_world_entity, Aura, Spell,
    SpellEffect,
};

fn amount(aura: &Aura) -> i32 {
    crate::modifiers::stacked_amount(aura.amount, aura.stacks)
}

fn unrestricted(header: &Spell) -> bool {
    header.equipped_item_class == -1 && header.equipped_item_inventory_mask == 0
}

fn fits_weapon(ctx: &ReducerContext, guid: u64, slot: u8, header: &Spell) -> bool {
    if header.equipped_item_class == -1 {
        return true;
    }
    if crate::form::combat_profile(ctx, guid).is_natural()
        || (slot != crate::items::equip_slot::RANGED && super::is_disarmed(ctx, guid))
    {
        return false;
    }
    let Some(item) = crate::items::item_in_slot(ctx, guid, slot) else {
        return false;
    };
    let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
        return false;
    };
    !crate::items::item_is_broken(&template, &item)
        && i32::from(template.class) == header.equipped_item_class
        && (header.equipped_item_subclass_mask == 0
            || header.equipped_item_subclass_mask
                & 1u32.checked_shl(u32::from(template.subclass)).unwrap_or(0)
                != 0)
        && (header.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_ITEM_TARGET == 0
            || header.equipped_item_inventory_mask == 0
            || header.equipped_item_inventory_mask
                & 1u32
                    .checked_shl(u32::from(template.inventory_type))
                    .unwrap_or(0)
                != 0)
}

// Player::_ApplyWeaponDependentAuraCritMod shares the melee field between
// hands. Only the weapon that supplied an item aura may activate it.
fn crit_source_matches(source: u64, slot: u8, equipped: impl FnOnce() -> Option<u64>) -> bool {
    if source == 0 {
        slot != crate::items::equip_slot::OFFHAND
    } else {
        equipped() == Some(source)
    }
}

pub(crate) fn weapon_crit_bonus(ctx: &ReducerContext, guid: u64, ranged: bool) -> i32 {
    use crate::items::equip_slot::{MAINHAND, OFFHAND, RANGED};
    let slots: &[u8] = if ranged {
        &[RANGED]
    } else {
        &[MAINHAND, OFFHAND]
    };
    crate::modifiers::aura_total(ctx, guid, |aura| {
        if aura.eff_kind != super::A_MOD_COMBAT || aura.eff_p0 != i32::from(super::COMBAT_CRIT) {
            return false;
        }
        let Some(header) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
            return true;
        };
        if header.equipped_item_class == -1 {
            return true;
        }
        let source = aura.item_guid(ctx);
        slots.iter().any(|&slot| {
            crit_source_matches(source, slot, || {
                crate::items::item_in_slot(ctx, guid, slot).map(|item| item.guid)
            }) && fits_weapon(ctx, guid, slot, &header)
        })
    })
}

#[test]
fn restricted_crit_matches_its_cast_weapon_and_never_counts_a_talent_twice() {
    use crate::items::equip_slot::{MAINHAND, OFFHAND, RANGED};
    assert!(crit_source_matches(0, MAINHAND, || None));
    assert!(!crit_source_matches(0, OFFHAND, || Some(3)));
    assert!(crit_source_matches(3, OFFHAND, || Some(3)));
    assert!(!crit_source_matches(3, RANGED, || Some(4)));
    assert!(crit_source_matches(4, RANGED, || Some(4)));
}

pub(crate) fn flag_multiplier(ctx: &ReducerContext, guid: u64, source: i32) -> f32 {
    flag_product(auras_on(ctx, guid), source)
}

fn flag_product(auras: impl Iterator<Item = Aura>, source: i32) -> f32 {
    auras
        .filter(|a| a.eff_kind == super::A_FLAG && a.eff_p1 == source)
        .map(|a| (100.0 + amount(&a) as f32) / 100.0)
        .product()
}

pub(crate) fn spirit_power(ctx: &ReducerContext, guid: u64, school: u8, healing: bool) -> i32 {
    let mut spirit = None;
    auras_on(ctx, guid)
        .filter(|a| {
            a.eff_kind == super::A_FLAG
                && if healing {
                    a.eff_p1 == 175
                } else {
                    a.eff_p1 == 174 && a.eff_p0 & i32::from(school) != 0
                }
        })
        .map(|a| {
            let stat = *spirit.get_or_insert_with(|| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .filter(|u| u.is_player())
                    .map_or(0, |u| u.spirit)
            });
            (stat as f32 * amount(&a) as f32 / 100.0) as i32
        })
        .sum()
}

fn shatter_bonus(script: i32) -> i32 {
    match script {
        849 => 10,
        910..=913 => 20 + (script - 910) * 10,
        _ => 0,
    }
}

fn incoming_crit(a: &Aura, school: u8) -> i32 {
    if a.eff_kind == super::A_FLAG && a.eff_p1 == 179 && a.eff_p0 & i32::from(school) != 0 {
        amount(a)
    } else {
        0
    }
}

pub(crate) fn target_crit_bonus(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster: u64,
    target: u64,
) -> f32 {
    if !hdr.is_negative {
        return 0.0;
    }
    let mut chance = 0;
    let mut frozen = false;
    for a in auras_on(ctx, target) {
        chance += incoming_crit(&a, hdr.school_mask);
        if hdr.family_name == 3
            && a.eff_kind == super::A_CONTROL
            && matches!(a.eff_p1 & super::control::SOURCE_AURA_MASK, 12 | 26)
        {
            frozen |= ctx
                .db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|s| s.school_mask & 16 != 0);
        }
    }
    if frozen {
        chance += auras_on(ctx, caster)
            .filter(|a| a.eff_kind == super::A_FLAG && a.eff_p1 == 112)
            .map(|a| shatter_bonus(a.eff_p0))
            .sum::<i32>();
    }
    chance as f32
}

pub(crate) fn damage_power(ctx: &ReducerContext, guid: u64, school: u8) -> i32 {
    auras_on(ctx, guid)
        .filter(|aura| {
            aura.eff_kind == A_MOD_DAMAGE_DONE_FLAT && aura.eff_p0 & i32::from(school) != 0
        })
        .filter(|aura| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .is_some_and(|header| unrestricted(&header))
        })
        .map(|aura| amount(&aura))
        .sum()
}

/// SpellCaster::MagicSpellHitChance uses the caster's spell-only hit percentage before binary resistance.
pub(crate) fn spell_hit_percent(ctx: &ReducerContext, caster: u64) -> i64 {
    i64::from(crate::modifiers::aura_total(ctx, caster, |a| {
        a.eff_kind == super::A_FLAG && a.eff_p1 == 55
    }))
}

pub(crate) fn school_crit(ctx: &ReducerContext, guid: u64, school: u8) -> f32 {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_none_or(|unit| !unit.crits_with_spells())
    {
        return 0.0;
    }
    auras_on(ctx, guid)
        .filter(|aura| aura.eff_kind == A_MOD_SCHOOL_CRIT && aura.eff_p0 & i32::from(school) != 0)
        .map(|aura| amount(&aura) as f32)
        .sum()
}

pub(crate) fn weapon_damage(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    slot: u8,
    base: f32,
) -> f32 {
    let (flat, multiplier) = weapon_damage_mods(ctx, unit, slot);
    ((base + flat as f32) * multiplier).max(0.0)
}

/// vmangos `EffectWeaponDmg` scales a weapon Spell's flat bonus by the weapon's percent done only.
pub(crate) fn weapon_strike_bonus(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    slot: u8,
    bonus: f32,
) -> f32 {
    bonus * weapon_damage_mods(ctx, unit, slot).1
}

// HandleModDamageDone updates the weapon and client fields only on apply.
// SpellCaster::SpellBaseDamageBonusDone reads the full list of holders instead.
fn weapon_modifiers(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = Aura> {
    let auras = auras_on(ctx, guid).filter(|a| {
        matches!(a.eff_kind, A_MOD_DAMAGE_DONE_FLAT | A_MOD_DAMAGE_DONE_PCT)
            || (a.eff_kind == super::A_FLAG && a.eff_p1 == 122)
    });
    crate::modifiers::applied_modifiers(auras, |a| crate::modifiers::AuraAmount::from(a))
}

fn weapon_damage_mods(ctx: &ReducerContext, unit: &crate::WorldEntity, slot: u8) -> (i32, f32) {
    let mut flat = 0;
    let mut multiplier = 1.0;
    for aura in weapon_modifiers(ctx, unit.guid) {
        if aura.eff_kind == super::A_FLAG {
            if slot == crate::items::equip_slot::OFFHAND {
                multiplier *= (100.0 + amount(&aura) as f32) / 100.0;
            }
            continue;
        }
        let Some(header) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
            continue;
        };
        let applies = if !unit.is_player() {
            aura.eff_p0 & i32::from(unit.melee_school_mask()) != 0
        } else if header.equipped_item_class == -1 {
            aura.eff_p0 & 1 != 0
        } else {
            (aura.eff_p0 & 1 != 0 || matches!(unit.class(), 5 | 8 | 9))
                && fits_weapon(ctx, unit.guid, slot, &header)
        };
        if applies {
            if aura.eff_kind == A_MOD_DAMAGE_DONE_FLAT {
                flat += amount(&aura);
            } else {
                multiplier *= (100 + amount(&aura)) as f32 / 100.0;
            }
        }
    }
    (flat, multiplier)
}

pub(crate) fn target_mask(ctx: &ReducerContext, guid: u64) -> u32 {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return 0;
    };
    if unit.is_player() {
        // Cat, travel, aquatic, bear, dire bear and Ghost Wolf count as beasts.
        return match crate::form::active_form(ctx, guid).map(|f| f.client_form) {
            Some(1 | 3 | 4 | 5 | 8 | 16) => 1,
            _ => 1 << (lyracore_shared::spell::taxonomy::HUMANOID_TYPE - 1),
        };
    }
    ctx.db
        .game_creature_template()
        .entry()
        .find(unit.entry)
        .and_then(|t| t.creature_type.checked_sub(1))
        .and_then(|bit| 1u32.checked_shl(u32::from(bit)))
        .unwrap_or(0)
}

// SpellCaster::MeleeDamageBonusDone selects one attack type before applying the creature mask.
pub(crate) fn slaying_power(ctx: &ReducerContext, caster: u64, target: u64, ranged: bool) -> i32 {
    CreatureBonus::of(ctx, caster, target).power(ranged)
}

// SpellCaster::MeleeDamageBonusDone and SpellDamageBonusDone select the same Auras.
pub(crate) struct CreatureBonus {
    crit_percent: i32,
    pub(crate) crit_multiplier: f32,
    flat: f32,
    spell_power: f32,
    melee_power: i32,
    ranged_power: i32,
    multiplier: f32,
}

impl CreatureBonus {
    pub(crate) const NONE: Self = Self {
        crit_percent: 0,
        crit_multiplier: 1.0,
        flat: 0.0,
        spell_power: 0.0,
        melee_power: 0,
        ranged_power: 0,
        multiplier: 1.0,
    };

    pub(crate) fn white_crit(&self, base: u32) -> u32 {
        (base as f32 * ((200.0 + self.crit_percent as f32) / 100.0)) as u32
    }

    pub(crate) fn of(ctx: &ReducerContext, caster: u64, target: u64) -> Self {
        let mask = std::cell::OnceCell::new();
        Self::from_auras(auras_on(ctx, caster), || {
            *mask.get_or_init(|| target_mask(ctx, target))
        })
    }

    fn from_auras(auras: impl Iterator<Item = Aura>, mask: impl Fn() -> u32) -> Self {
        let mut bonus = Self::NONE;
        for aura in auras.filter(|aura| {
            aura.eff_kind == super::A_FLAG
                && matches!(aura.eff_p1, 59 | 102 | 131 | 168 | 169 | 180)
        }) {
            if aura.eff_p0 as u32 & mask() == 0 {
                continue;
            }
            match aura.eff_p1 {
                59 => bonus.flat += amount(&aura) as f32,
                102 => bonus.melee_power += amount(&aura),
                131 => bonus.ranged_power += amount(&aura),
                168 => bonus.multiplier *= (100 + amount(&aura)) as f32 / 100.0,
                169 => {
                    bonus.crit_percent += amount(&aura);
                    bonus.crit_multiplier *= (100.0 + amount(&aura) as f32) / 100.0;
                }
                180 => bonus.spell_power += amount(&aura) as f32,
                _ => unreachable!(),
            }
        }
        bonus
    }

    fn power(&self, ranged: bool) -> i32 {
        if ranged {
            self.ranged_power
        } else {
            self.melee_power
        }
    }

    pub(crate) fn weapon(
        ctx: &ReducerContext,
        attacker: &crate::WorldEntity,
        target: u64,
        slot: u8,
        power_damage: impl FnOnce(i32) -> f32,
    ) -> Self {
        let mut bonus = Self::of(ctx, attacker.guid, target);
        let power = bonus.power(slot == crate::items::equip_slot::RANGED);
        if power != 0 {
            bonus.flat += power_damage(power);
        }
        if bonus.flat != 0.0 {
            bonus.flat = weapon_strike_bonus(ctx, attacker, slot, bonus.flat);
            if slot == crate::items::equip_slot::OFFHAND {
                bonus.flat *= 0.5;
            }
        }
        bonus
    }

    pub(crate) fn apply(&self, damage: u32) -> u32 {
        self.apply_fractional(damage as f32) as u32
    }

    pub(crate) fn apply_fractional(&self, damage: f32) -> f32 {
        ((damage + self.flat) * self.multiplier).max(0.0)
    }

    fn spell_flat(&self, melee: bool, coefficient: f32) -> f32 {
        if melee {
            self.flat * coefficient
        } else {
            self.flat + self.spell_power * coefficient
        }
    }
}

pub(crate) fn hammer_of_wrath(id: u32) -> bool {
    matches!(id, 24239 | 24274 | 24275)
}

// Hammer of Wrath and Judgement of Command run SpellDamageBonusDone/Taken
// in OnEffectExecute before the ordinary weapon-class bonus pass.
fn scripted_spell_bonus(hdr: &Spell) -> bool {
    hammer_of_wrath(hdr.spell_id) || hdr.cast_flags & CAST_FLAG_JUDGEMENT_OF_COMMAND != 0
}

// SpellCaster delegates spell bonuses to a totem's owner. The casting GUID
// still identifies the totem for aura ownership, combat logs and threat.
fn bonus_source(ctx: &ReducerContext, caster: u64) -> u64 {
    let units = ctx.db.game_world_entity();
    units
        .guid()
        .find(caster)
        .filter(|u| u.owner_guid != 0 && crate::combat::is_totem(ctx, u))
        .and_then(|u| units.guid().find(u.owner_guid))
        .map_or(caster, |owner| owner.guid)
}

pub(crate) fn spell_damage_done_float(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
    points: f32,
    periodic: bool,
) -> f32 {
    let points = if effect.kind == super::E_DAMAGE && !periodic {
        super::spell_modifier::scaled_effect(ctx, caster, hdr, effect, points)
    } else {
        points
    };
    // Both Paladin scripts apply spell bonuses first.
    let melee_bonuses = matches!(hdr.damage_class, 2 | 3) && !scripted_spell_bonus(hdr);
    damage_done(
        ctx,
        hdr,
        effect,
        caster,
        target,
        points,
        periodic,
        melee_bonuses,
    )
}

/// vmangos `CalculateSpellDamage` then gives the attack its melee bonuses as well.
pub(crate) fn scripted_melee_bonuses(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
    damage: f32,
) -> f32 {
    if !scripted_spell_bonus(hdr) {
        return damage;
    }
    let done = damage_done(ctx, hdr, effect, caster, target, damage, false, true);
    let bonus = taken_flat_bonus(ctx, hdr, effect, caster, target, 1);
    ((done + bonus) * damage_taken_multiplier(ctx, target, hdr.school_mask)).max(0.0)
}

// SpellCaster::SpellDamageBonusDone uses the original damage, including
// the vanilla Idol of the Moon divisors, before adding spell power.
fn relic_damage(
    family: u8,
    flags: u64,
    script: i32,
    bonus: i32,
    points: f32,
    ticks: Option<u32>,
) -> f32 {
    match (family, script) {
        (11, 4418) if flags & 2_416_967_680 != 0 => bonus as f32,
        (11, 4554) if flags & 3 != 0 => bonus as f32,
        (7, 4555) if flags & 2 != 0 => {
            (bonus as f32 * points / (100.0 * ticks.unwrap_or(8).max(1) as f32)).trunc()
        }
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn damage_done(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
    points: f32,
    periodic: bool,
    melee_bonuses: bool,
) -> f32 {
    if hdr.custom_flags & lyracore_shared::spell_custom::FIXED_DAMAGE != 0
        || hdr.attributes_ex_3 & 0x2000_0000 != 0
        || (hdr.family_name == 3 && hdr.family_flags & 0x0800_0000 != 0)
    {
        return points;
    }
    let caster = if melee_bonuses {
        caster
    } else {
        bonus_source(ctx, caster)
    };
    let seal = hdr.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RIGHTEOUSNESS != 0;
    let power = if melee_bonuses && !seal {
        // vmangos MeleeDamageBonusDone: melee Spells need physical bonuses, ranged any school.
        let gear = crate::items::equipped_school_stat_bonus(
            ctx,
            caster,
            crate::items::EquipStat::SpellPower,
            if hdr.damage_class == 3 {
                hdr.school_mask
            } else {
                hdr.school_mask & 1
            },
        );
        let auras: i32 = auras_on(ctx, caster)
            .filter(|aura| {
                aura.eff_kind == A_MOD_DAMAGE_DONE_FLAT
                    && aura.eff_p0 & i32::from(hdr.school_mask) != 0
                    && (aura.eff_p0 & 1 != 0 || hdr.damage_class == 3)
            })
            .filter(|aura| {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(aura.spell_id)
                    .is_some_and(|source| {
                        fits_weapon(
                            ctx,
                            caster,
                            if hdr.damage_class == 3 {
                                crate::items::equip_slot::RANGED
                            } else {
                                crate::items::equip_slot::MAINHAND
                            },
                            &source,
                        )
                    })
            })
            .map(|aura| amount(&aura))
            .sum();
        auras.saturating_add(gear)
    } else {
        spell_power(ctx, caster, hdr.school_mask)
    };
    let coefficient = spell_coefficient(ctx, hdr, effect, caster, caster, true);
    let versus = CreatureBonus::of(ctx, caster, target);
    let mut damage =
        points + power as f32 * coefficient + versus.spell_flat(melee_bonuses, coefficient);
    if !melee_bonuses && matches!(hdr.family_name, 7 | 11) {
        let owner = ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .map_or(0, |unit| unit.owner_guid);
        let ticks = periodic.then(|| hdr.duration_ms / effect.period_ms.max(1));
        for aura in auras_on(ctx, if owner == 0 { caster } else { owner })
            .filter(|a| a.eff_kind == super::A_FLAG && a.eff_p1 == 112)
        {
            damage += relic_damage(
                hdr.family_name,
                hdr.family_flags,
                aura.eff_p0,
                amount(&aura),
                points,
                ticks,
            );
        }
    }
    for aura in auras_on(ctx, caster).filter(|aura| {
        aura.eff_kind == A_MOD_DAMAGE_DONE_PCT
            && (aura.eff_p0 & i32::from(hdr.school_mask) != 0 || (seal && aura.eff_p0 & 1 != 0))
    }) {
        if ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .is_some_and(|source| {
                if melee_bonuses {
                    aura.eff_p0 & 1 != 0
                        && fits_weapon(
                            ctx,
                            caster,
                            if hdr.damage_class == 3 {
                                crate::items::equip_slot::RANGED
                            } else {
                                crate::items::equip_slot::MAINHAND
                            },
                            &source,
                        )
                } else {
                    (aura.eff_p0 & i32::from(hdr.school_mask) != 0
                        && unrestricted(&source)
                        && hdr.equipped_item_class == -1)
                        || (seal
                            && aura.eff_p0 & 1 != 0
                            && fits_weapon(
                                ctx,
                                caster,
                                crate::items::equip_slot::MAINHAND,
                                &source,
                            ))
                }
            })
        {
            damage *= (100 + amount(&aura)) as f32 / 100.0;
        }
    }
    damage *= versus.multiplier;
    let (flat, percent) = spell_mod(
        ctx,
        caster,
        if periodic { 22 } else { SPELLMOD_OP_DAMAGE },
        hdr,
    );
    ((damage + flat as f32) * (100 + percent) as f32 / 100.0).max(0.0)
}

pub(crate) fn spell_damage_taken(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
    damage: f32,
    stacks: u8,
) -> f32 {
    if hdr.attributes_ex_4 & 0x100 != 0
        || (hdr.family_name == 10 && hdr.damage_class == 2)
        || hdr.spell_id == 20424
    {
        return damage;
    }
    let mut bonus = taken_flat_bonus(ctx, hdr, effect, caster, target, stacks);
    if !matches!(hdr.damage_class, 2 | 3) || scripted_spell_bonus(hdr) {
        bonus = bonus.max(-(damage / 2.0));
    }
    let multiplier = damage_taken_multiplier(ctx, target, hdr.school_mask);
    if !matches!(hdr.damage_class, 2 | 3) {
        return ((damage + bonus) * multiplier).max(0.0);
    }
    // MeleeDamageBonusTaken also reads the melee or ranged Auras, the flat one scaled as the
    // school's.
    let attack = AttackDamageTaken::of(ctx, target, hdr.damage_class == DAMAGE_CLASS_RANGED);
    let coefficient = spell_coefficient(ctx, hdr, effect, caster, target, false);
    bonus += attack.flat as f32 * coefficient * f32::from(stacks.max(1));
    ((damage + bonus) * multiplier * attack.multiplier).max(0.0)
}

const DAMAGE_CLASS_RANGED: u8 = 3;

/// vmangos `Unit::MeleeDamageBonusTaken` by attack type: SPELL_AURA_MOD_MELEE_DAMAGE_TAKEN and
/// its percent for melee, SPELL_AURA_MOD_RANGED_DAMAGE_TAKEN and its percent for ranged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AttackDamageTaken {
    flat: i32,
    multiplier: f32,
}

impl AttackDamageTaken {
    const NONE: Self = Self {
        flat: 0,
        multiplier: 1.0,
    };

    pub(crate) fn of(ctx: &ReducerContext, target: u64, ranged: bool) -> Self {
        Self::from_auras(
            auras_on(ctx, target).filter(|aura| aura.eff_kind == A_MOD_ATTACK_DAMAGE_TAKEN),
            ranged,
        )
    }

    fn from_auras(auras: impl Iterator<Item = Aura>, ranged: bool) -> Self {
        auras
            .filter(|aura| aura.eff_p0 == i32::from(ranged))
            .fold(Self::NONE, |taken, aura| {
                if aura.eff_p1 == 0 {
                    Self {
                        flat: taken.flat + amount(&aura),
                        ..taken
                    }
                } else {
                    Self {
                        multiplier: taken.multiplier * (100 + amount(&aura)) as f32 / 100.0,
                        ..taken
                    }
                }
            })
    }

    /// The damage after a weapon hit's flat points and multipliers, the school's given; never
    /// below 0.
    pub(crate) fn scale(self, damage: f32, school_multiplier: f32) -> f32 {
        ((damage + self.flat as f32) * school_multiplier * self.multiplier).max(0.0)
    }
}

fn taken_flat_bonus(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    target: u64,
    stacks: u8,
) -> f32 {
    let flat: i32 = auras_on(ctx, target)
        .filter(|aura| {
            aura.eff_kind == A_MOD_DAMAGE_TAKEN_FLAT
                && aura.eff_p0 & i32::from(hdr.school_mask) != 0
        })
        .map(|aura| amount(&aura))
        .sum();
    let coefficient = spell_coefficient(ctx, hdr, effect, caster, target, false);
    flat as f32 * coefficient * f32::from(stacks.max(1))
}

pub(crate) fn damage_taken_multiplier(ctx: &ReducerContext, target: u64, school: u8) -> f32 {
    auras_on(ctx, target)
        .filter(|aura| aura.eff_kind == A_MOD_DAMAGE_TAKEN && aura.eff_p0 & i32::from(school) != 0)
        .fold(1.0, |multiplier, aura| {
            multiplier * (100 + amount(&aura)) as f32 / 100.0
        })
}

#[derive(Clone, Copy)]
pub(crate) struct WeaponDamageTaken {
    flat: i32,
    multiplier: f32,
    physical: bool,
    attack: AttackDamageTaken,
}

impl WeaponDamageTaken {
    #[cfg(test)]
    pub(crate) const NONE: Self = Self {
        flat: 0,
        multiplier: 1.0,
        physical: true,
        attack: AttackDamageTaken::NONE,
    };

    pub(crate) fn of(ctx: &ReducerContext, target: u64, school_mask: u8, ranged: bool) -> Self {
        Self {
            flat: auras_on(ctx, target)
                .filter(|aura| {
                    aura.eff_kind == A_MOD_DAMAGE_TAKEN_FLAT
                        && aura.eff_p0 & i32::from(school_mask) != 0
                })
                .map(|aura| amount(&aura))
                .sum(),
            multiplier: damage_taken_multiplier(ctx, target, school_mask),
            physical: school_mask == crate::spell::SCHOOL_MASK_PHYSICAL,
            attack: AttackDamageTaken::of(ctx, target, ranged),
        }
    }

    pub(crate) fn apply(self, damage: u32) -> u32 {
        if damage == 0 {
            return 0;
        }
        // vmangos: a flat school reduction takes at most half of a magic melee hit.
        let flat = if self.physical {
            self.flat
        } else {
            self.flat.max(-(damage as i32 / 2))
        };
        self.attack
            .scale(damage as f32 + flat as f32, self.multiplier) as u32
    }
}

pub(crate) fn weapon_damage_taken(
    ctx: &ReducerContext,
    target: u64,
    damage: u32,
    ranged: bool,
) -> u32 {
    WeaponDamageTaken::of(ctx, target, crate::spell::SCHOOL_MASK_PHYSICAL, ranged).apply(damage)
}

// SpellCaster::SpellHealingBonusDone adds these before spell power scaling.
fn healing_script(family: u8, flags: u64, script: i32, points: i32) -> i32 {
    match (family, script) {
        (7, 4415) if flags & 16 != 0 => points / 4,
        (11, 3736) if flags & 128 != 0 => points,
        _ => 0,
    }
}

// The importer folds Flash of Light's coefficient and modifier mask into
// the rank. EffectScriptEffect still casts the child for the visible heal.
pub(crate) fn scripted_heal_child(hdr: &Spell) -> Option<u32> {
    (hdr.family_name == 10 && hdr.family_flags & 0x4000_0000 != 0).then_some(19993)
}

fn scripted_healing(ctx: &ReducerContext, hdr: &Spell, caster: u64) -> i32 {
    if scripted_heal_child(hdr).is_some() {
        let mut light = false;
        let mut divinity = false;
        for aura in auras_on(ctx, caster) {
            light |= aura.spell_id == 28851;
            divinity |= aura.spell_id == 28853;
        }
        return i32::from(light) * 83 + i32::from(divinity) * 53;
    }
    if !matches!(hdr.family_name, 7 | 11) {
        return 0;
    }
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .map_or(0, |unit| unit.owner_guid);
    auras_on(ctx, if owner == 0 { caster } else { owner })
        .filter(|a| a.eff_kind == super::A_FLAG && a.eff_p1 == 112)
        .map(|a| healing_script(hdr.family_name, hdr.family_flags, a.eff_p0, amount(&a)))
        .sum()
}

pub(crate) fn healing_done(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    points: i32,
) -> f32 {
    if (hdr.damage_class == 0 && hdr.attributes & super::SPELL_ATTR_PASSIVE != 0)
        || hdr.custom_flags & lyracore_shared::spell_custom::FIXED_DAMAGE != 0
        || hdr.attributes_ex_3 & super::tables::SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0
    {
        return points.max(0) as f32;
    }
    let source = bonus_source(ctx, caster);
    let power = super::healing_power(ctx, source, hdr.school_mask);
    let scaled = (points.saturating_add(scripted_healing(ctx, hdr, source)) as f32
        + power as f32 * spell_coefficient(ctx, hdr, effect, source, source, true))
        * flag_multiplier(ctx, source, 136);
    let operation = if effect.kind == super::A_PERIODIC_HEAL {
        22
    } else {
        SPELLMOD_OP_DAMAGE
    };
    super::spell_modifier::modified_float(scaled, spell_mod(ctx, source, operation, hdr)).max(0.)
}

// SpellHealingBonusTaken multiplies the strongest reduction and increase,
// including for spells with no damage class.
fn healing_percent(values: impl Iterator<Item = i32>) -> f32 {
    let (low, high) = values.fold((0, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
    (100. + low as f32) / 100. * ((100. + high as f32) / 100.)
}

pub(crate) fn healing_taken(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    target: u64,
    healing: f32,
    stacks: u8,
) -> f32 {
    // SpellHealingBonusTaken applies one of the two dummy effects before coefficients.
    let blessing_slot = match hdr.family_name {
        10 if hdr.family_flags & 0x8000_0000 != 0 => Some(0), // Holy Light
        10 if hdr.family_flags & 0x2000 != 0 => Some(1),      // Flash of Light child
        _ => None,
    };
    let mut flat = 0i32;
    let percent = healing_percent(auras_on(ctx, target).filter_map(|aura| {
        let school_bonus =
            aura.eff_kind == A_MOD_HEALING_TAKEN && aura.eff_p0 & i32::from(hdr.school_mask) != 0;
        let blessing = blessing_slot == Some(aura.effect_id & 3)
            && aura.eff_kind == super::A_FLAG
            && aura.eff_p1 == 4
            && ctx
                .db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .is_some_and(|s| s.family_flags & 0x1000_0000 != 0 && s.visual_id == 300);
        if school_bonus || blessing {
            flat = flat.saturating_add(amount(&aura));
        }
        (aura.eff_kind == super::A_FLAG && aura.eff_p1 == 118).then(|| amount(&aura))
    }));
    if hdr.damage_class == 0 || effect.kind == super::E_HEAL_MAX_HEALTH {
        return (healing * percent).max(0.);
    }

    let bonus = (flat as f32
        * spell_coefficient(ctx, hdr, effect, target, target, false)
        * f32::from(stacks.max(1)))
    .max(-(healing / 2.0));
    ((healing + bonus) * percent * super::shaman::healing_way(ctx, hdr, target)).max(0.0)
}

pub(crate) fn damage_fields(
    ctx: &ReducerContext,
    guid: u64,
) -> lyracore_protocol::codec::DamageBonusValues {
    let mut fields = lyracore_protocol::codec::DamageBonusValues::default();
    for aura in weapon_modifiers(ctx, guid).filter(|a| a.eff_kind != super::A_FLAG) {
        let Some(header) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
            continue;
        };
        for school in 0..7 {
            if aura.eff_p0 & (1 << school) == 0 || (school != 0 && !unrestricted(&header)) {
                continue;
            }
            let amount = amount(&aura);
            if aura.eff_kind == A_MOD_DAMAGE_DONE_PCT {
                if unrestricted(&header) {
                    fields.percent[school] *= (100 + amount) as f32 / 100.0;
                }
            } else if header.negative() {
                fields.negative[school] += amount;
            } else {
                fields.positive[school] += amount;
            }
        }
    }
    fields
}

pub(crate) fn weapon_spell_damage_taken(
    ctx: &ReducerContext,
    spell: &Spell,
    target: u64,
    damage: f32,
) -> f32 {
    if damage == 0.0 || spell.attributes_ex_4 & 0x100 != 0 {
        return damage;
    }
    let flat: i32 = auras_on(ctx, target)
        .filter(|aura| {
            aura.eff_kind == A_MOD_DAMAGE_TAKEN_FLAT
                && aura.eff_p0 & i32::from(spell.school_mask) != 0
        })
        .map(|aura| amount(&aura))
        .sum();
    AttackDamageTaken::of(ctx, target, spell.damage_class == DAMAGE_CLASS_RANGED)
        .scale(
            damage + flat as f32,
            damage_taken_multiplier(ctx, target, spell.school_mask),
        )
        .max(0.0)
}

pub(crate) fn weapon_spell_damage_mod(damage: f32, (flat, pct): (i32, i32)) -> f32 {
    ((damage + flat as f32) * (1.0 + pct as f32 / 100.0)).max(0.0)
}

pub(crate) fn round_damage(ctx: &ReducerContext, target: u64, damage: f32) -> i32 {
    let whole = damage.max(0.0) as i32;
    let fraction = damage - whole as f32;
    if fraction > 0.0
        && f64::from(crate::conformance_rolls::draw(
            ctx,
            crate::conformance_rolls::RollStream::Target(target),
        )) / 4_294_967_296.0
            < f64::from(fraction)
    {
        whole + 1
    } else {
        whole
    }
}

pub(crate) fn spell_coefficient(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster: u64,
    modifier: u64,
    done: bool,
) -> f32 {
    let coefficient =
        if hdr.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_RIGHTEOUSNESS != 0 {
            crate::items::item_in_slot(ctx, caster, crate::items::equip_slot::MAINHAND)
                .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
                .map_or(0.10, |weapon| {
                    if weapon.inventory_type == crate::items::invtype::TWO_HAND_WEAPON {
                        0.125
                    } else {
                        0.10
                    }
                })
        } else if hdr.family_name == 10 && hdr.spell_id == 20424 {
            if done {
                0.20
            } else {
                0.29
            }
        } else {
            effect.bonus_coefficient.max(0.0)
        };
    let (flat, percent) = spell_mod(ctx, modifier, 24, hdr);
    (coefficient * 100.0 + flat as f32) * (100 + percent) as f32 / 10000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relics_distinguish_shocks_lightning_and_the_two_moonfire_divisors() {
        assert_eq!(relic_damage(11, 3, 4554, 33, 100., None), 33.);
        assert_eq!(relic_damage(11, 0x100000, 4418, 30, 100., None), 30.);
        assert_eq!(relic_damage(11, 3, 4418, 30, 100., None), 0.);
        assert_eq!(relic_damage(7, 2, 4555, 17, 100., None), 2.);
        assert_eq!(relic_damage(7, 2, 4555, 17, 100., Some(4)), 4.);
    }

    #[test]
    fn rejuvenation_divides_the_relic_bonus_over_four_ticks_and_lesser_wave_gets_it_once() {
        assert_eq!(healing_script(7, 16, 4415, 50), 12);
        assert_eq!(healing_script(11, 128, 3736, 80), 80);
        assert_eq!(healing_script(11, 64, 3736, 80), 0);
        assert_eq!(healing_script(7, 128, 3736, 80), 0);
        assert_eq!(healing_script(7, 32, 4415, 50), 0);
    }

    #[test]
    fn healing_taken_multiplies_only_the_extreme_modifiers_of_each_sign() {
        assert_eq!(healing_percent([].into_iter()), 1.);
        assert_eq!(healing_percent([-20, -50, 10, 25].into_iter()), 0.625);
        assert_eq!(healing_percent([-100, 50].into_iter()), 0.);
    }
    #[test]
    fn combat_flags_distinguish_slots_schools_stacks_and_shatter_ranks() {
        let flag = |source, points| Aura {
            eff_kind: super::super::A_FLAG,
            ..attack_aura(16, source, points)
        };
        assert_eq!(
            flag_product([flag(150, 25), flag(136, 20)].into_iter(), 150),
            1.25
        );
        assert_eq!(flag_product([flag(122, 50)].into_iter(), 136), 1.0);
        let mut chill = flag(179, 2);
        chill.stacks = 5;
        assert_eq!(incoming_crit(&chill, 16), 10);
        assert_eq!(incoming_crit(&chill, 4), 0);
        assert_eq!(
            [849, 910, 911, 912, 913, 914].map(shatter_bonus),
            [10, 20, 30, 40, 50, 0]
        );
    }

    fn attack_aura(eff_p0: i32, eff_p1: i32, amount: i32) -> Aura {
        Aura {
            id: 0,
            target_guid: 1,
            caster_guid: 2,
            spell_id: 1,
            slot: 0,
            level: 60,
            flags: 0,
            applied_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind: A_MOD_ATTACK_DAMAGE_TAKEN,
            amount,
            eff_p0,
            eff_p0_kind: 0,
            eff_p1,
            period_ms: 0,
            amount_remaining: 0,
            stacks: 1,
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
    fn slaying_power_selects_the_weapon_and_target_without_counting_both_effects() {
        let auras = || {
            [(32, 102, 15), (32, 131, 25), (4, 102, 100), (36, 102, 5)]
                .into_iter()
                .map(|(mask, source, value)| Aura {
                    eff_kind: super::super::A_FLAG,
                    ..attack_aura(mask, source, value)
                })
        };
        assert_eq!(CreatureBonus::from_auras(auras(), || 32).power(false), 20);
        assert_eq!(CreatureBonus::from_auras(auras(), || 32).power(true), 25);
        assert_eq!(CreatureBonus::from_auras(auras(), || 4).power(false), 105);
        assert_eq!(CreatureBonus::from_auras(auras(), || 1).power(true), 0);
    }

    #[test]
    fn creature_damage_masks_stack_flat_and_multiply_percent_for_matching_targets() {
        let aura = |mask, source, value| Aura {
            eff_kind: super::super::A_FLAG,
            ..attack_aura(mask, source, value)
        };
        let bonus = CreatureBonus::from_auras(
            [
                aura(0x201, 59, 6),
                aura(0x200, 59, 2),
                aura(0x200, 180, 10),
                aura(1, 59, 100),
                aura(0x200, 168, 25),
                aura(0x200, 168, 20),
                aura(1, 168, 100),
            ]
            .into_iter(),
            || 0x200,
        );
        assert_eq!(bonus.spell_flat(false, 0.5), 13.0);
        assert_eq!(bonus.spell_flat(true, 0.5), 4.0);
        assert_eq!(bonus.apply(92), 150);
    }

    #[test]
    fn attack_damage_taken_auras_apply_only_to_their_attack_type() {
        // Stoneskin 10405 (melee flat -28), Elune's Grace 19293 (ranged flat -30) and
        // Shadowform 15473 (melee percent -16).
        let auras = || {
            [
                attack_aura(0, 0, -28),
                attack_aura(1, 0, -30),
                attack_aura(0, 1, -16),
            ]
            .into_iter()
        };
        let melee = AttackDamageTaken::from_auras(auras(), false);
        let ranged = AttackDamageTaken::from_auras(auras(), true);
        assert_eq!(melee.flat, -28);
        assert!((melee.multiplier - 0.84).abs() < 1e-6);
        assert_eq!(
            ranged,
            AttackDamageTaken {
                flat: -30,
                multiplier: 1.0
            }
        );
        assert!((melee.scale(128.0, 1.0) - 84.0).abs() < 1e-3);
        assert_eq!(ranged.scale(100.0, 0.5), 35.0);
        assert_eq!(ranged.scale(20.0, 1.0), 0.0);
        assert_eq!(AttackDamageTaken::NONE.scale(100.0, 1.0), 100.0);
    }

    #[test]
    fn hammer_of_wrath_ranks_take_spell_bonuses_before_weapon_bonuses() {
        for id in [24239, 24274, 24275] {
            assert!(scripted_spell_bonus(&Spell::blank(id, "Hammer of Wrath")));
        }
        assert!(!scripted_spell_bonus(&Spell::blank(24276, "other")));
    }
}
