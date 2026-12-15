use lyracore_shared::item_property as stat;
use lyracore_shared::spell::taxonomy::{
    A_MOD_RESISTANCE, RESISTANCE_BASE_PCT, RESISTANCE_BASE_VALUE, RESISTANCE_EXCLUSIVE,
    RESISTANCE_INTELLECT_PCT, RESISTANCE_TOTAL_PCT, RESISTANCE_TOTAL_VALUE, RESIST_ARMOR, STAT_AGI,
    STAT_INT,
};
use spacetimedb::ReducerContext;

use super::{aura_amounts, AuraAmount};
use crate::creatures::catalogue::{game_creature_defense, CreatureDefense};
use crate::{Aura, WorldEntity};

// vmangos UpdateResistances sets the Holy resistance field to 0 whatever Auras name it.
const RESIST_HOLY: u8 = 2;
const AGILITY_ARMOR: u32 = 2;
const SCHOOL_BITS: [u8; 7] = [1, 2, 4, 8, 16, 32, 64];
const STAT_KINDS: [u8; 7] = [
    stat::ARMOR,
    stat::HOLY_RESISTANCE,
    stat::FIRE_RESISTANCE,
    stat::NATURE_RESISTANCE,
    stat::FROST_RESISTANCE,
    stat::SHADOW_RESISTANCE,
    stat::ARCANE_RESISTANCE,
];

/// An equipped Item's armor and resistances, each array in `STAT_KINDS` order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResistanceItem {
    pub(crate) slot: u8,
    pub(crate) max_durability: u32,
    pub(crate) durability: u32,
    pub(crate) template: [i32; 7],
    pub(crate) enchant: [i32; 7],
    pub(crate) property: [i32; 7],
}

impl ResistanceItem {
    /// `enchant_stat` answers one enchantment's amount of one Stat Kind.
    pub(crate) fn new(
        (slot, max_durability, durability): (u8, u32, u32),
        template: [i32; 7],
        enchant_id: u32,
        property_enchants: [u32; 3],
        mut enchant_stat: impl FnMut(u32, u8) -> i32,
    ) -> Self {
        let mut of = |id: u32, kind: u8| if id == 0 { 0 } else { enchant_stat(id, kind) };
        let enchant = STAT_KINDS.map(|kind| of(enchant_id, kind));
        let property =
            STAT_KINDS.map(|kind| stat::property_stat(property_enchants, |id| of(id, kind)));
        Self {
            slot,
            max_durability,
            durability,
            template,
            enchant,
            property,
        }
    }
}

/// vmangos GetTotalResistanceValue: (((create + base) * base_pct) + total) * total_pct, in f32.
/// Exclusive and Intellect terms: docs/schema.md#resistance-auras.
#[derive(Clone, Copy, Debug)]
struct ResistanceTerms {
    base: i32,
    base_pct: f32,
    total: i32,
    total_pct: f32,
    exclusive_bonus: i32,
    exclusive_malus: i32,
    intellect_pct: i32,
    intellect: u32,
}

/// What a unit's own stats add to armor: a Character gets 2 per point of effective Agility, a flat
/// term the percents of the base value never multiply, and a creature its template armor, which
/// is part of the base value. Creatures add one per Agility and Hunter pets two.
/// Magic schools take nothing from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntityArmor {
    AgilityArmor(u32),
    CreatureArmor { create: u32, agility: u32 },
    None,
}

impl EntityArmor {
    fn of(ctx: &ReducerContext, unit: &WorldEntity, school_mask: u8) -> Self {
        match (school_mask == RESIST_ARMOR, unit.is_player()) {
            (false, _) => Self::None,
            (true, true) => Self::AgilityArmor(
                super::effective_stat(ctx, unit, STAT_AGI).saturating_mul(AGILITY_ARMOR),
            ),
            (true, false) => {
                let factor = if crate::creatures::pet_power::is_character_pet(unit) {
                    crate::creatures::pet_agility_armor(unit)
                } else {
                    1
                };
                Self::CreatureArmor {
                    create: unit.armor,
                    agility: super::effective_stat(ctx, unit, STAT_AGI).saturating_mul(factor),
                }
            }
        }
    }
}

impl ResistanceTerms {
    fn with_auras(mut self, school_mask: u8, auras: impl IntoIterator<Item = AuraAmount>) -> Self {
        for aura in auras {
            if aura.kind != A_MOD_RESISTANCE || aura.parameter as u32 & u32::from(school_mask) == 0
            {
                continue;
            }
            match aura.p1 {
                RESISTANCE_BASE_VALUE => self.base = self.base.saturating_add(aura.total()),
                RESISTANCE_BASE_PCT => self.base_pct *= percent_factor(aura.total()),
                RESISTANCE_TOTAL_PCT => self.total_pct *= percent_factor(aura.total()),
                RESISTANCE_EXCLUSIVE => {
                    self.exclusive_bonus = self.exclusive_bonus.max(aura.total());
                    self.exclusive_malus = self.exclusive_malus.min(aura.total());
                }
                RESISTANCE_INTELLECT_PCT => {
                    self.intellect_pct = self.intellect_pct.saturating_add(aura.total());
                }
                _ => self.total = self.total.saturating_add(aura.total()),
            }
        }
        self
    }

    fn resolve_school(self, school_mask: u8, entity_armor: EntityArmor) -> i32 {
        if school_mask == RESIST_HOLY {
            return 0;
        }
        self.resolve(entity_armor)
    }

    fn resolve(self, entity_armor: EntityArmor) -> i32 {
        self.value(entity_armor) as i32
    }

    fn value(self, entity_armor: EntityArmor) -> f32 {
        let (create, agility) = match entity_armor {
            EntityArmor::AgilityArmor(armor) => (0, armor),
            EntityArmor::CreatureArmor { create, agility } => (create, agility),
            EntityArmor::None => (0, 0),
        };
        let base = create as f32 + self.base as f32;
        let total = i64::from(self.total)
            + i64::from(agility)
            + i64::from(self.exclusive_bonus)
            + i64::from(self.exclusive_malus);
        let intellect_armor = self.intellect as f32 * (self.intellect_pct as f32 * 0.01);
        (base * self.base_pct + total as f32 + intellect_armor) * self.total_pct
    }
}

fn percent_factor(percent: i32) -> f32 {
    // vmangos ApplyPercentModFloatVar keeps a -100 percent modifier from zeroing the unit modifier.
    let percent = if percent == -100 {
        -99.99
    } else {
        percent as f32
    };
    (100.0 + percent) / 100.0
}

fn gear_terms(school_mask: u8, items: impl IntoIterator<Item = ResistanceItem>) -> ResistanceTerms {
    let mut terms = ResistanceTerms {
        base: 0,
        base_pct: 1.0,
        total: 0,
        total_pct: 1.0,
        exclusive_bonus: 0,
        exclusive_malus: 0,
        intellect_pct: 0,
        intellect: 0,
    };
    let Some(index) = school_index(school_mask) else {
        return terms;
    };
    for item in items.into_iter().filter(|item| {
        lyracore_shared::item::grants_equipped_stats(
            item.slot,
            item.max_durability,
            item.durability,
        )
    }) {
        terms.base = terms.base.saturating_add(item.template[index]);
        terms.total = terms.total.saturating_add(stat::item_stat(
            0,
            item.enchant[index],
            item.property[index],
        ));
    }
    terms
}

fn unit_gear_terms(ctx: &ReducerContext, unit_guid: u64, school_mask: u8) -> ResistanceTerms {
    gear_terms(school_mask, crate::items::resistance_items(ctx, unit_guid))
}

// d9173eca ScriptCommand_FieldSet writes the final UNIT_FIELD_RESISTANCES value,
// including explicit zero. Both spell rolls and field reads must see the same replacement.
fn scripted_resistance(ctx: &ReducerContext, guid: u64, school_mask: u8) -> Option<i32> {
    use crate::creatures::presentation::game_creature_presentation;
    let index = school_index(school_mask)?;
    if index < 2 {
        return None;
    }
    ctx.db
        .game_creature_presentation()
        .creature_guid()
        .find(guid)?
        .resistance(index)
}

// Unit::GetTotalResistanceValue only permits vulnerability from a negative create value.
fn creature_resistance(
    defense: Option<&CreatureDefense>,
    school_mask: u8,
    auras: impl IntoIterator<Item = AuraAmount>,
) -> i32 {
    let Some(index @ 2..=6) = school_index(school_mask) else {
        return 0;
    };
    let school_mask = SCHOOL_BITS[index];
    let create = defense.map_or(0, |row| match index {
        2 => row.fire_res,
        3 => row.nature_res,
        4 => row.frost_res,
        5 => row.shadow_res,
        6 => row.arcane_res,
        _ => 0,
    });
    let mut terms = gear_terms(school_mask, []);
    terms.base = create;
    let terms = terms.with_auras(school_mask, auras);
    if terms.total_pct <= 0.0 {
        return 0;
    }
    let value = terms.resolve(EntityArmor::None);
    if create < 0 {
        value
    } else {
        value.max(0)
    }
}

/// The signed school value used before spell penetration.
pub(crate) fn resistance_bonus(ctx: &ReducerContext, unit: &WorldEntity, school_mask: u8) -> i32 {
    resistance_with(ctx, unit, school_mask, aura_amounts(ctx, unit.guid))
}

/// Whether a change to `changed` moves the resistance a Character shows: a resistance Aura, an
/// Agility Aura, or an Intellect Aura while an Intellect-armor Aura is held.
pub(crate) fn moves_armor(changed: &Aura, held: &[Aura]) -> bool {
    (changed.eff_kind == A_MOD_RESISTANCE && changed.eff_p0 & 0x7f != 0)
        || super::stats::moves_agility(changed.eff_kind, changed.eff_p0)
        || (super::stats::moves_intellect(changed.eff_kind, changed.eff_p0)
            && held.iter().any(|aura| {
                aura.eff_kind == A_MOD_RESISTANCE && aura.eff_p1 == RESISTANCE_INTELLECT_PCT
            }))
}

pub(crate) fn effective_armor(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    effective_resistance(ctx, unit, RESIST_ARMOR)
}

/// The UNIT_FIELD_RESISTANCES value of a school, floored at zero.
pub(crate) fn effective_resistance(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    school_mask: u8,
) -> u32 {
    resistance_bonus(ctx, unit, school_mask).max(0) as u32
}

/// The school's UNIT_FIELD_RESISTANCES value while the unit holds `auras`.
fn resistance_with(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    school_mask: u8,
    auras: impl IntoIterator<Item = AuraAmount>,
) -> i32 {
    if !unit.is_player() && school_mask != RESIST_ARMOR {
        if let Some(value) = scripted_resistance(ctx, unit.guid, school_mask) {
            return value;
        }
        let defense = ctx.db.game_creature_defense().entry().find(unit.entry);
        return creature_resistance(defense.as_ref(), school_mask, auras);
    }
    let mut terms = unit_gear_terms(ctx, unit.guid, school_mask).with_auras(school_mask, auras);
    if terms.intellect_pct != 0 && school_mask == RESIST_ARMOR && unit.is_player() {
        terms.intellect = super::effective_stat(ctx, unit, STAT_INT);
    }
    terms.resolve_school(school_mask, EntityArmor::of(ctx, unit, school_mask))
}

/// The resistance fields of a Character holding `auras`: each school's total, and the green buff
/// and red malus that vmangos `ApplyResistanceBuffModsMod` records from the Auras. An intellect
/// share of armor reads the unit's current intellect.
pub(crate) fn resistance_values(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    auras: &[Aura],
) -> lyracore_protocol::codec::ResistanceValues {
    let mut in_order: Vec<&Aura> = auras.iter().collect();
    in_order.sort_by_key(|aura| (aura.applied_at.to_micros_since_unix_epoch(), aura.id));
    let in_order: Vec<AuraAmount> = in_order.into_iter().map(AuraAmount::from).collect();
    let mut values = lyracore_protocol::codec::ResistanceValues::default();
    for (index, school_mask) in SCHOOL_BITS.into_iter().enumerate() {
        values.total[index] =
            resistance_with(ctx, unit, school_mask, in_order.iter().copied()).max(0) as u32;
        let gear = unit_gear_terms(ctx, unit.guid, school_mask);
        (values.buff[index], values.malus[index]) =
            recorded_changes(&in_order, school_mask, |held| {
                gear.with_auras(school_mask, held.iter().copied())
                    .value(EntityArmor::None)
            });
    }
    values
}

// Replays `auras`, oldest first, as vmangos records them: docs/schema.md#resistance-auras.
fn recorded_changes(
    auras: &[AuraAmount],
    school_mask: u8,
    resistance_with: impl Fn(&[AuraAmount]) -> f32,
) -> (f32, f32) {
    let (mut buff, mut malus) = (0.0f32, 0.0f32);
    let mut held = Vec::new();
    let mut total = resistance_with(&held).max(0.0);
    for aura in auras.iter().filter(|aura| {
        aura.kind == A_MOD_RESISTANCE && aura.parameter as u32 & u32::from(school_mask) != 0
    }) {
        held.push(*aura);
        let next = resistance_with(&held).max(0.0);
        let recorded = matches!(
            aura.p1,
            RESISTANCE_TOTAL_VALUE | RESISTANCE_TOTAL_PCT | RESISTANCE_EXCLUSIVE
        ) && aura.total() != 0;
        if recorded && aura.total() > 0 {
            buff += next - total;
        } else if recorded {
            malus += next - total;
        }
        total = next;
    }
    (buff, malus)
}

fn school_index(school_mask: u8) -> Option<usize> {
    let index = school_mask.trailing_zeros() as usize;
    (index < SCHOOL_BITS.len()).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chest() -> ResistanceItem {
        ResistanceItem::new(
            (4, 100, 100),
            [120, 1, 2, 3, 4, 5, 6],
            1,
            [2, 3, 0],
            enchants,
        )
    }

    fn aura(parameter: i32, amount: i32, stacks: u8, p1: i32) -> AuraAmount {
        AuraAmount {
            kind: A_MOD_RESISTANCE,
            parameter,
            amount,
            stacks,
            p1,
        }
    }

    fn recorded_with(item: ResistanceItem, school_mask: u8, auras: &[AuraAmount]) -> (f32, f32) {
        let gear = gear_terms(school_mask, [item]);
        recorded_changes(auras, school_mask, |held| {
            gear.with_auras(school_mask, held.iter().copied())
                .value(EntityArmor::None)
        })
    }

    fn recorded(school_mask: u8, auras: &[AuraAmount]) -> (f32, f32) {
        recorded_with(chest(), school_mask, auras)
    }

    fn positive(auras: &[AuraAmount]) -> f32 {
        recorded(1, auras).0
    }

    fn enchants(id: u32, kind: u8) -> i32 {
        match (id, kind) {
            (1, stat::ARMOR) => 11,
            (2, stat::ARMOR) => 7,
            (3, stat::ARMOR) => -2,
            (2, stat::FIRE_RESISTANCE) => 9,
            _ => 0,
        }
    }

    fn resistance(
        school_mask: u8,
        auras: impl IntoIterator<Item = AuraAmount>,
        items: impl IntoIterator<Item = ResistanceItem>,
    ) -> ResistanceTerms {
        gear_terms(school_mask, items).with_auras(school_mask, auras)
    }

    #[test]
    fn creature_resistance_uses_the_first_school_and_only_innate_vulnerabilities() {
        let defense = CreatureDefense {
            entry: 6517,
            no_parry: false,
            no_block: false,
            no_defense: false,
            immune_to_area: false,
            no_spell_defense: false,
            fire_res: -51,
            nature_res: 51,
            frost_res: 40,
            shadow_res: 17,
            arcane_res: 1000,
        };
        for (school, expected) in [
            (2, 0),
            (4, -51),
            (8, 51),
            (16, 40),
            (32, 17),
            (64, 1000),
            (12, -51),
        ] {
            assert_eq!(creature_resistance(Some(&defense), school, []), expected);
        }
        let curse = || aura(124, -70, 1, RESISTANCE_TOTAL_VALUE);
        assert_eq!(creature_resistance(Some(&defense), 4, [curse()]), -121);
        assert_eq!(creature_resistance(Some(&defense), 8, [curse()]), 0);
        assert_eq!(creature_resistance(None, 8, [curse()]), 0);
        let bonus = aura(16, 50, 1, RESISTANCE_BASE_PCT);
        assert_eq!(creature_resistance(Some(&defense), 16, [bonus]), 60);
    }

    #[test]
    fn resistance_combines_stack_masks_equipment_and_property_effects() {
        let auras = [
            aura(5, 20, 0, RESISTANCE_TOTAL_VALUE),
            aura(1, -10, 3, RESISTANCE_TOTAL_VALUE),
            AuraAmount {
                kind: 0,
                ..aura(1, 500, 1, RESISTANCE_TOTAL_VALUE)
            },
        ];
        let items = [
            chest(),
            ResistanceItem {
                slot: 23,
                ..chest()
            },
            ResistanceItem {
                durability: 0,
                ..chest()
            },
            ResistanceItem {
                slot: 18,
                max_durability: 0,
                durability: 0,
                enchant: [0; 7],
                property: [0; 7],
                template: [5; 7],
            },
        ];
        assert_eq!(
            resistance(1, auras, items).resolve(EntityArmor::AgilityArmor(40)),
            171
        );
        assert_eq!(resistance(4, auras, items).resolve(EntityArmor::None), 36);
        assert_eq!(resistance(5, auras, items).resolve(EntityArmor::None), 131);
        assert_eq!(recorded(1, &auras), (20.0, -30.0));
        assert_eq!(recorded(4, &auras), (20.0, 0.0));
    }

    #[test]
    fn a_malus_records_only_what_it_takes_from_a_resistance_above_zero() {
        let auras = [aura(8, -50, 1, RESISTANCE_TOTAL_VALUE)];
        assert_eq!(recorded(8, &auras), (0.0, -3.0));
    }

    #[test]
    fn exclusive_auras_record_only_the_change_of_the_strongest_bonus_and_malus() {
        let auras = [
            aura(1, 30, 1, RESISTANCE_EXCLUSIVE),
            aura(1, 50, 1, RESISTANCE_EXCLUSIVE),
            aura(1, -10, 1, RESISTANCE_EXCLUSIVE),
            aura(1, -20, 1, RESISTANCE_EXCLUSIVE),
        ];
        assert_eq!(recorded(1, &auras), (50.0, -20.0));
    }

    #[test]
    fn a_percent_multiplies_the_flat_aura_held_before_it_and_the_changes_add_to_the_total() {
        let item = ResistanceItem {
            template: [2000, 0, 0, 0, 0, 0, 0],
            enchant: [0; 7],
            property: [0; 7],
            ..chest()
        };
        let flat = aura(1, 735, 1, RESISTANCE_TOTAL_VALUE);
        let percent = aura(1, 25, 1, RESISTANCE_TOTAL_PCT);
        assert_eq!(
            recorded_with(item, 1, &[flat, percent]),
            (735.0 + 683.75, 0.0)
        );
        assert_eq!(
            recorded_with(item, 1, &[percent, flat]),
            (500.0 + 918.75, 0.0)
        );
    }

    #[test]
    fn a_change_is_floored_at_zero_where_the_order_of_the_auras_puts_it() {
        let malus = aura(8, -50, 1, RESISTANCE_TOTAL_VALUE);
        let buff = aura(8, 20, 1, RESISTANCE_TOTAL_VALUE);
        assert_eq!(recorded(8, &[malus, buff]), (0.0, -3.0));
        assert_eq!(recorded(8, &[buff, malus]), (20.0, -23.0));
    }

    #[test]
    fn a_base_value_records_no_buff() {
        let auras = [aura(1, 40, 1, RESISTANCE_BASE_VALUE)];
        assert_eq!(recorded(1, &auras), (0.0, 0.0));
    }

    #[test]
    fn enrage_overrides_only_slot_zero_and_keeps_agility_out_of_the_armor_penalty() {
        let armor = |dire, slot| {
            let points = crate::spell::cast::enrage_points(dire, slot, -27);
            let terms = resistance(
                1,
                [
                    aura(1, 1000, 1, RESISTANCE_BASE_VALUE),
                    aura(1, points, 1, RESISTANCE_BASE_PCT),
                ],
                [],
            );
            terms.resolve(EntityArmor::AgilityArmor(40))
        };
        assert_eq!(armor(false, 0), 730 + 40);
        assert_eq!(armor(true, 0), 840 + 40);
        assert_eq!(armor(true, 1), 730 + 40);
    }

    #[test]
    fn a_base_percent_multiplies_only_the_template_and_base_value_armor() {
        let auras = [
            aura(1, 180, 1, RESISTANCE_BASE_PCT),
            aura(1, 10, 1, RESISTANCE_BASE_VALUE),
            aura(1, 30, 1, RESISTANCE_TOTAL_VALUE),
        ];
        let item = ResistanceItem {
            template: [100, 0, 0, 0, 0, 0, 0],
            ..chest()
        };
        let terms = resistance(1, auras, [item]);
        assert_eq!(
            terms.resolve(EntityArmor::AgilityArmor(40)),
            308 + 30 + 11 + 7 - 2 + 40
        );
        assert_eq!(
            terms.resolve(EntityArmor::CreatureArmor {
                create: 40,
                agility: 0
            }),
            420 + 30 + 11 + 7 - 2
        );
        // A pet's level armor is base value; its Agility's armor is flat, as a Character's is.
        assert_eq!(
            terms.resolve(EntityArmor::CreatureArmor {
                create: 40,
                agility: 25
            }),
            420 + 30 + 11 + 7 - 2 + 25
        );
        assert_eq!(positive(&auras), 30.0);
    }

    #[test]
    fn base_percents_compound_and_a_negative_hundred_percent_leaves_the_total_value() {
        let item = ResistanceItem {
            enchant: [0; 7],
            property: [0; 7],
            ..chest()
        };
        let compounded = [
            aura(1, 100, 1, RESISTANCE_BASE_PCT),
            aura(1, 100, 1, RESISTANCE_BASE_PCT),
        ];
        assert_eq!(
            resistance(1, compounded, [item]).resolve(EntityArmor::None),
            480
        );
        let weakened = [
            aura(1, -100, 1, RESISTANCE_BASE_PCT),
            aura(1, 30, 1, RESISTANCE_TOTAL_VALUE),
        ];
        assert_eq!(
            resistance(1, weakened, [item]).resolve(EntityArmor::AgilityArmor(5)),
            35
        );
        let other_school = [aura(4, 180, 1, RESISTANCE_BASE_PCT)];
        assert_eq!(
            resistance(1, other_school, [item]).resolve(EntityArmor::None),
            120
        );
    }

    #[test]
    fn a_base_percent_multiplies_a_school_resistance_from_items() {
        let auras = [aura(4, 100, 1, RESISTANCE_BASE_PCT)];
        assert_eq!(
            resistance(4, auras, [chest()]).resolve(EntityArmor::None),
            4 + 9
        );
    }

    #[test]
    fn resistance_saturates_and_ignores_masks_without_a_school() {
        let item = ResistanceItem {
            template: [i32::MAX; 7],
            ..chest()
        };
        let auras = [aura(1, 10, 1, RESISTANCE_TOTAL_VALUE)];
        assert_eq!(
            resistance(1, auras, [item]).resolve(EntityArmor::AgilityArmor(40)),
            i32::MAX
        );
        assert_eq!(resistance(0, auras, [item]).resolve(EntityArmor::None), 0);
        assert_eq!(resistance(128, auras, [item]).resolve(EntityArmor::None), 0);
    }

    #[test]
    fn a_total_percent_multiplies_the_whole_value_including_flat_terms() {
        let item = ResistanceItem {
            enchant: [0; 7],
            property: [0; 7],
            ..chest()
        };
        let inspiration = [
            aura(1, 25, 1, RESISTANCE_TOTAL_PCT),
            aura(1, 100, 1, RESISTANCE_BASE_PCT),
            aura(1, 30, 1, RESISTANCE_TOTAL_VALUE),
        ];
        let terms = resistance(1, inspiration, [item]);
        assert_eq!(terms.resolve(EntityArmor::AgilityArmor(10)), 350);
        let recklessness = [aura(1, -35, 1, RESISTANCE_TOTAL_PCT)];
        assert_eq!(
            resistance(1, recklessness, [item]).resolve(EntityArmor::AgilityArmor(40)),
            104
        );
        let sickness = [aura(126, -75, 1, RESISTANCE_TOTAL_PCT)];
        assert_eq!(
            resistance(4, sickness, [chest()]).resolve(EntityArmor::None),
            2
        );
        let erased = [aura(1, -100, 1, RESISTANCE_TOTAL_PCT)];
        assert_eq!(resistance(1, erased, [item]).resolve(EntityArmor::None), 0);
    }

    #[test]
    fn exclusive_auras_count_only_the_strongest_bonus_and_malus_of_each_school() {
        let fire_resistance = [
            aura(4, 30, 1, RESISTANCE_EXCLUSIVE),
            aura(4, 50, 1, RESISTANCE_EXCLUSIVE),
            aura(4, -10, 1, RESISTANCE_EXCLUSIVE),
            aura(4, -20, 1, RESISTANCE_EXCLUSIVE),
            aura(4, 10, 1, RESISTANCE_TOTAL_VALUE),
            aura(8, 70, 1, RESISTANCE_EXCLUSIVE),
        ];
        let fire = resistance(4, fire_resistance, [chest()]);
        assert_eq!(fire.resolve(EntityArmor::None), 2 + 9 + 50 - 20 + 10);
        let nature = resistance(8, fire_resistance, [chest()]);
        assert_eq!(nature.resolve(EntityArmor::None), 3 + 70);
        let all_schools = [aura(126, 25, 1, RESISTANCE_EXCLUSIVE)];
        assert_eq!(
            resistance(4, all_schools, [chest()]).resolve(EntityArmor::None),
            2 + 9 + 25
        );
        assert_eq!(positive(&fire_resistance), 0.0);
    }

    #[test]
    fn holy_resistance_is_zero_whatever_auras_and_items_name_it() {
        let auras = [
            aura(126, 25, 1, RESISTANCE_EXCLUSIVE),
            aura(2, 10, 1, RESISTANCE_TOTAL_VALUE),
        ];
        let holy = resistance(2, auras, [chest()]);
        assert_eq!(holy.resolve(EntityArmor::None), 36);
        assert_eq!(holy.resolve_school(2, EntityArmor::None), 0);
        let fire = resistance(4, auras, [chest()]);
        assert_eq!(fire.resolve_school(4, EntityArmor::None), 2 + 9 + 25);
    }

    #[test]
    fn an_exclusive_aura_is_a_total_value_that_a_total_percent_multiplies() {
        let auras = [
            aura(4, 40, 1, RESISTANCE_EXCLUSIVE),
            aura(4, 100, 1, RESISTANCE_BASE_PCT),
            aura(4, 50, 1, RESISTANCE_TOTAL_PCT),
        ];
        assert_eq!(
            resistance(4, auras, [chest()]).resolve(EntityArmor::None),
            79
        );
    }

    #[test]
    fn intellect_armor_is_a_flat_term_of_a_character_that_no_base_percent_multiplies() {
        let arcane_resilience = [aura(1, 50, 1, RESISTANCE_INTELLECT_PCT)];
        let mut terms = resistance(1, arcane_resilience, [chest()]);
        assert_eq!(terms.resolve(EntityArmor::AgilityArmor(40)), 120 + 16 + 40);
        terms.intellect = 90;
        assert_eq!(
            terms.resolve(EntityArmor::AgilityArmor(40)),
            120 + 16 + 40 + 45
        );
        let doubled = [
            aura(1, 50, 1, RESISTANCE_INTELLECT_PCT),
            aura(1, 100, 1, RESISTANCE_BASE_PCT),
            aura(1, 10, 1, RESISTANCE_TOTAL_PCT),
        ];
        let mut terms = resistance(1, doubled, [chest()]);
        terms.intellect = 90;
        assert_eq!(terms.resolve(EntityArmor::AgilityArmor(40)), 375);
        assert_eq!(positive(&arcane_resilience), 0.0);
    }

    #[test]
    fn the_buff_field_counts_flat_and_total_percent_auras_outside_the_agility_armor() {
        let held = [
            aura(1, 20, 1, RESISTANCE_TOTAL_VALUE),
            aura(1, 25, 1, RESISTANCE_TOTAL_PCT),
            aura(1, 180, 1, RESISTANCE_BASE_PCT),
            aura(1, 10, 1, RESISTANCE_BASE_VALUE),
            aura(4, 50, 1, RESISTANCE_TOTAL_VALUE),
        ];
        assert_eq!(positive(&[held[0]]), 20.0);
        assert_eq!(positive(&[held[1]]), 34.0);
        assert_eq!(recorded(1, &held[2..]), (0.0, 0.0));
    }
}
