use super::EquipStat;
use crate::{game_item_template, game_spell_effect, ItemTemplate};
use lyracore_shared::item_property as kind;
use spacetimedb::{table, ReducerContext, Table};

#[table(accessor = game_item_random_property, public)]
pub struct ItemRandomProperty {
    #[primary_key]
    pub property_id: u32,
    pub enchant_id_1: u32,
    pub enchant_id_2: u32,
    pub enchant_id_3: u32,
    pub suffix: String,
}

#[table(accessor = game_item_enchantment, public, index(accessor = by_enchant, btree(columns = [enchant_id])))]
pub struct ItemEnchantment {
    #[primary_key]
    pub id: u64,
    pub enchant_id: u32,
    pub effect_index: u8,
    pub kind: u8,
    pub amount: i32,
    pub spell_id: u32,
    pub school_mask: u32,
}

#[table(accessor = game_item_property_weight, public, index(accessor = by_pool, btree(columns = [pool_id])))]
pub struct ItemPropertyWeight {
    #[primary_key]
    pub id: u64,
    pub pool_id: u32,
    pub property_id: u32,
    pub weight: u32,
}

fn property_pick(mut members: Vec<(u32, u32)>, roll: u32) -> Option<u32> {
    if roll >= 10_000 || members.is_empty() {
        return None;
    }
    members.sort_unstable_by_key(|member| member.0);
    if members.iter().any(|&(id, weight)| id == 0 || weight == 0)
        || members.windows(2).any(|pair| pair[0].0 == pair[1].0)
    {
        return None;
    }
    let total: u128 = members.iter().map(|member| u128::from(member.1)).sum();
    let point = u128::from(roll) * total;
    let mut cumulative = 0u128;
    for (id, weight) in members {
        cumulative += u128::from(weight);
        if point < cumulative * 10_000 {
            return Some(id);
        }
    }
    None
}

pub(crate) fn select_property(ctx: &ReducerContext, tmpl: &ItemTemplate) -> Result<u32, String> {
    if tmpl.random_property == 0 {
        return Ok(0);
    }
    let members: Vec<_> = ctx
        .db
        .game_item_property_weight()
        .by_pool()
        .filter(tmpl.random_property)
        .map(|row| (row.property_id, row.weight))
        .collect();
    let id = property_pick(members, ctx.random::<u32>() % 10_000).ok_or_else(|| {
        format!(
            "invalid property pool {} for item {}",
            tmpl.random_property, tmpl.entry
        )
    })?;
    if ctx
        .db
        .game_item_random_property()
        .property_id()
        .find(id)
        .is_none()
    {
        return Err(format!(
            "property pool {} has a missing Random Property {id}",
            tmpl.random_property
        ));
    }
    Ok(id)
}

pub(crate) fn select_loot_property(ctx: &ReducerContext, entry: u32) -> Result<u32, String> {
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(entry)
        .ok_or_else(|| format!("no template for loot item {entry}"))?;
    // LootItem keeps the drop even when GenerateItemRandomPropertyId
    // cannot resolve the enchantment pool or the selected DBC row.
    Ok(select_property(ctx, &tmpl).unwrap_or_else(|reason| {
        spacetimedb::log::error!("loot item {entry}: {reason}");
        0
    }))
}

pub(crate) fn enchant_stat(ctx: &ReducerContext, enchant_id: u32, stat_kind: u8) -> i32 {
    enchant_stat_for_school(ctx, enchant_id, stat_kind, u32::MAX)
}

// A zero school_mask applies to every school.
pub(crate) fn enchant_stat_for_school(
    ctx: &ReducerContext,
    enchant_id: u32,
    stat_kind: u8,
    school_mask: u32,
) -> i32 {
    if enchant_id == 0 {
        return 0;
    }
    kind::enchant_stat(
        stat_kind,
        school_mask,
        ctx.db
            .game_item_enchantment()
            .by_enchant()
            .filter(enchant_id)
            .map(|row| (row.kind, row.amount, row.school_mask)),
    )
}

pub(crate) fn property_stat(ctx: &ReducerContext, property_id: u32, stat_kind: u8) -> i32 {
    property_stat_for_school(ctx, property_id, stat_kind, u32::MAX)
}

pub(crate) fn property_stat_for_school(
    ctx: &ReducerContext,
    property_id: u32,
    stat_kind: u8,
    school_mask: u32,
) -> i32 {
    if property_id == 0 {
        return 0;
    }
    let Some(property) = ctx
        .db
        .game_item_random_property()
        .property_id()
        .find(property_id)
    else {
        return 0;
    };
    kind::property_stat(
        [
            property.enchant_id_1,
            property.enchant_id_2,
            property.enchant_id_3,
        ],
        |id| enchant_stat_for_school(ctx, id, stat_kind, school_mask),
    )
}

// Compare the affected Item alone after the write has invalidated the equipped summary.
pub(super) fn defense_changed(
    ctx: &ReducerContext,
    previous: Option<&crate::ItemInstance>,
    current: Option<&crate::ItemInstance>,
) {
    let contribution = |item: &crate::ItemInstance| {
        if !super::equip::equipped(item) || item.slot > super::equip_slot::END {
            return None;
        }
        let template = ctx.db.game_item_template().entry().find(item.entry)?;
        if super::item_is_broken(&template, item) {
            return None;
        }
        let points = super::ops::item_stat_bonus_for_school(
            ctx,
            item,
            &template,
            EquipStat::Defense,
            u32::MAX,
        );
        (points != 0).then_some((item.owner_guid, points))
    };
    if previous.zip(current).is_some_and(|(a, b)| {
        a.owner_guid == b.owner_guid
            && a.slot == b.slot
            && a.entry == b.entry
            && a.enchant_id == b.enchant_id
            && a.random_property_id == b.random_property_id
            && (a.durability == 0) == (b.durability == 0)
    }) {
        return;
    }
    let old = previous.and_then(contribution);
    let new = current.and_then(contribution);
    if old != new {
        let owners: std::collections::BTreeSet<_> =
            old.into_iter().chain(new).map(|(owner, _)| owner).collect();
        for owner in owners {
            crate::skill::bonus_changed(ctx, owner, crate::skill::skill_line::DEFENSE);
        }
    }
}

pub(super) fn temporary_defense_changed(
    ctx: &ReducerContext,
    item: &crate::ItemInstance,
    old: u32,
    new: u32,
) {
    if super::equip::equipped(item)
        && item.slot <= super::equip_slot::END
        && old != new
        && enchant_stat(ctx, old, kind::DEFENSE) != enchant_stat(ctx, new, kind::DEFENSE)
    {
        crate::skill::bonus_changed(ctx, item.owner_guid, crate::skill::skill_line::DEFENSE);
    }
}

// Player::ApplyEnchantment and CastItemCombatSpell see the same five enchantment slots.
// Only the temporary slot spends charges when a combat spell fires.
pub(crate) fn enchantments<'a>(
    ctx: &'a ReducerContext,
    item: &crate::ItemInstance,
) -> impl Iterator<Item = (ItemEnchantment, bool)> + 'a {
    let property = (item.random_property_id != 0)
        .then(|| {
            ctx.db
                .game_item_random_property()
                .property_id()
                .find(item.random_property_id)
        })
        .flatten();
    let temporary = super::temporary_enchant_id(ctx, item.guid);
    [(item.enchant_id, false), (temporary, true)]
        .into_iter()
        .chain(property.into_iter().flat_map(|p| {
            [
                (p.enchant_id_1, false),
                (p.enchant_id_2, false),
                (p.enchant_id_3, false),
            ]
        }))
        .filter(|&(id, _)| id != 0)
        .flat_map(move |(id, temporary)| {
            ctx.db
                .game_item_enchantment()
                .by_enchant()
                .filter(id)
                .map(move |effect| (effect, temporary))
        })
}

pub(crate) fn bound_by_enchantment(ctx: &ReducerContext, item: &crate::ItemInstance) -> bool {
    enchantments(ctx, item).any(|(effect, _)| effect.kind == kind::SOULBIND)
}

impl ItemEnchantment {
    // item_property::spell_effects packs the enchant slot, spell effect and stat expansion.
    // A type-3 effect without a flat stat retains its spell. Only that effect needs an aura.
    pub(super) fn equip_effect(&self) -> Option<u8> {
        (self.kind == kind::UNKNOWN && self.spell_id != 0).then_some((self.effect_index % 64) / 8)
    }
}

pub(crate) fn is_known_enchant(ctx: &ReducerContext, enchant_id: u32) -> bool {
    enchant_id != 0
        && ctx
            .db
            .game_item_enchantment()
            .by_enchant()
            .filter(enchant_id)
            .any(|row| {
                row.kind != kind::UNKNOWN
                    || row.equip_effect().is_some_and(|index| {
                        ctx.db
                            .game_spell_effect()
                            .id()
                            .find(lyracore_package_delta::packed_spell_effect_id(
                                row.spell_id,
                                index,
                            ))
                            .is_some_and(|effect| effect.equip_supported)
                    })
            })
}

impl EquipStat {
    pub(crate) fn kind(self) -> u8 {
        match self {
            Self::Strength => kind::STRENGTH,
            Self::Agility => kind::AGILITY,
            Self::Stamina => kind::STAMINA,
            Self::Intellect => kind::INTELLECT,
            Self::Spirit => kind::SPIRIT,
            Self::Health => kind::HEALTH,
            Self::Mana => kind::MANA,
            Self::HolyResistance => kind::HOLY_RESISTANCE,
            Self::FireResistance => kind::FIRE_RESISTANCE,
            Self::NatureResistance => kind::NATURE_RESISTANCE,
            Self::FrostResistance => kind::FROST_RESISTANCE,
            Self::ShadowResistance => kind::SHADOW_RESISTANCE,
            Self::ArcaneResistance => kind::ARCANE_RESISTANCE,
            Self::Crit => kind::CRIT,
            Self::Hit => kind::HIT,
            Self::Armor => kind::ARMOR,
            Self::WeaponDamage => kind::WEAPON_DAMAGE,
            Self::SpellPower => kind::SPELL_POWER,
            Self::HealingPower => kind::HEALING_POWER,
            Self::ManaPerFive => kind::MANA_PER_FIVE,
            Self::HealthPerFive => kind::HEALTH_PER_FIVE,
            Self::Defense => kind::DEFENSE,
            Self::Dodge => kind::DODGE,
            Self::Parry => kind::PARRY,
            Self::Block => kind::BLOCK,
        }
    }
}

pub(crate) fn seed_compatibility_enchantments(ctx: &ReducerContext) {
    for (enchant_id, _, kind, amount) in kind::COMPATIBILITY_ENCHANTMENTS {
        let id = u64::from(enchant_id) << 8;
        if ctx.db.game_item_enchantment().id().find(id).is_none() {
            ctx.db.game_item_enchantment().insert(ItemEnchantment {
                id,
                enchant_id,
                effect_index: 0,
                kind,
                amount,
                spell_id: 0,
                school_mask: 0,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::property_pick;

    #[test]
    fn every_input_follows_proportional_bands_in_property_order() {
        for roll in 0..10_000 {
            assert_eq!(
                property_pick(vec![(30, 30), (10, 10), (20, 20)], roll),
                Some(if roll < 1667 {
                    10
                } else if roll < 5000 {
                    20
                } else {
                    30
                })
            );
        }
    }

    #[test]
    fn underweight_and_overweight_pools_cover_every_input() {
        for roll in 0..10_000 {
            assert_eq!(
                property_pick(vec![(10, 4976), (20, 4976)], roll),
                Some(if roll < 5000 { 10 } else { 20 })
            );
            assert_eq!(
                property_pick(vec![(10, 4367), (20, 8734)], roll),
                Some(if roll < 3334 { 10 } else { 20 })
            );
        }
    }

    #[test]
    fn invalid_pool_or_input_has_no_selection() {
        for members in [vec![], vec![(0, 1)], vec![(1, 0)], vec![(1, 1), (1, 2)]] {
            assert_eq!(property_pick(members, 0), None);
        }
        assert_eq!(property_pick(vec![(1, 1)], 10_000), None);
        assert_eq!(
            property_pick(vec![(1, u32::MAX), (2, u32::MAX)], 9999),
            Some(2)
        );
    }
}
