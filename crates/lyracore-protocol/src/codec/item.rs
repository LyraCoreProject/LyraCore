use super::update_mask::{idx, ObjectKind, UpdateMaskValues};
use super::update_object::{CreateFreshness, CreateMovement, ObjectCreate};
use super::values::build_values_update_raw;
use lyracore_shared::item::{ItemRefusal, Proficiency};
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
pub use wow_world_messages::vanilla::SellItemResult;
use wow_world_messages::vanilla::{
    AllowedClass, AllowedRace, BagFamily, Bonding, BuyBankSlotResult, BuyResult, Faction, Gold,
    InventoryType, ItemClass, ItemClassAndSubClass, ItemDamageType, ItemFlag, ItemQuality, ItemSet,
    ItemSpells, ItemStat, ItemStatType, Level, SMSG_ITEM_QUERY_SINGLE_RESPONSE_found, SheatheType,
    Skill, SpellSchool, SpellTriggerType, SMSG_BUY_BANK_SLOT_RESULT, SMSG_BUY_FAILED,
    SMSG_INVENTORY_CHANGE_FAILURE, SMSG_ITEM_ENCHANT_TIME_UPDATE, SMSG_ITEM_NAME_QUERY_RESPONSE,
    SMSG_ITEM_QUERY_SINGLE_RESPONSE, SMSG_SELL_ITEM, SMSG_SET_PROFICIENCY, SMSG_SHOW_BANK,
};
use wow_world_messages::Guid;

pub use lyracore_shared::item::bag_content_parts;

pub fn inventory_address(bag: u8, slot: u8) -> Option<lyracore_shared::item::ItemSlot> {
    use lyracore_shared::item::{ItemSlot, BANK_BAGS};
    match bag {
        255 if BANK_BAGS.contains(&slot) => Some(slot.into()),
        255 => inventory_slot(bag, slot).map(ItemSlot::from),
        _ => ItemSlot::in_bag(bag, slot),
    }
}

pub fn inventory_slot(bag: u8, slot: u8) -> Option<u8> {
    match (bag, slot) {
        (255, 0..=62 | 81..=112) => Some(slot),
        _ => lyracore_shared::item::bag_content_slot(bag, slot),
    }
}

#[derive(Clone, Debug, Default)]
pub struct ItemTemplateView {
    pub entry: u32,
    pub class: u8,
    pub subclass: u8,
    pub name: String,
    pub display_id: u32,
    pub quality: u8,
    pub inventory_type: u8,
    pub item_level: u8,
    pub required_level: u8,
    pub max_durability: u32,
    pub buy_price: u32,
    pub sell_price: u32,
    pub max_stack: u32,
    pub damage_min: f32,
    pub damage_max: f32,
    pub damage_school: u8,
    pub delay_ms: u32,
    pub stat_strength: i32,
    pub stat_agility: i32,
    pub stat_stamina: i32,
    pub stat_intellect: i32,
    pub stat_spirit: i32,
    pub stat_armor: i32,
    pub block_value: i32,
    pub spellid_1: u32,
    pub spelltrigger_1: u8,
    pub spellid_2: u32,
    pub spelltrigger_2: u8,
    pub bonding: u8,
    /// Preserve raw sheath values; gtker's SheatheType names differ from cmangos.
    pub sheath: u8,
    pub holy_res: i32,
    pub fire_res: i32,
    pub nature_res: i32,
    pub frost_res: i32,
    pub shadow_res: i32,
    pub arcane_res: i32,
    pub spellid_3: u32,
    pub spelltrigger_3: u8,
    pub spellid_4: u32,
    pub spelltrigger_4: u8,
    pub spellid_5: u32,
    pub spelltrigger_5: u8,
    pub spell_categories: [u32; 5],
    /// vmangos SpellCharges per spell slot: negative is expendable, zero is unlimited.
    pub spell_charges: [i32; 5],
    pub required_skill: u32,
    pub required_skill_rank: u32,
    pub required_spell: u32,
    pub required_honor_rank: u32,
    pub container_slots: u8,
    pub lock_id: u32,
    pub required_reputation_faction: u32,
    pub required_reputation_rank: u32,
    pub max_count: u32,
    pub item_flags: u32,
    pub page_text: u32,
    pub start_quest: u32,
    pub bag_family: u32,
    pub allowed_class: u32,
    pub allowed_race: u32,
    pub random_property: u32,
    /// ItemSet.dbc id; one the client does not know is sent as no set.
    pub item_set: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ItemInstanceView {
    pub guid: u64,
    pub entry: u32,
    pub owner_guid: u64,
    pub contained_guid: Option<u64>,
    pub soulbound: bool,
    pub unlocked: bool,
    pub wrapped: bool,
    pub creator_guid: u64,
    /// Who wrapped the item; zero when it is no gift or the wrapper is unknown.
    pub gift_creator_guid: u64,
    pub slot: u8,
    pub bank_position: u8,
    pub stack_count: u32,
    pub duration_secs: u32,
    pub durability: u32,
    pub max_durability: u32,
    pub container_slots: u8,
    pub random_property_id: u32,
    pub random_property_enchant_ids: [u32; 3],
    pub item_text_id: u32,
    pub enchantment: u32,
    pub temporary_enchantment: TemporaryEnchantmentView,
    /// The charges left per spell slot, signed as the template's.
    pub spell_charges: [i32; 5],
}

/// A zero `enchantment` is an empty slot. `duration_ms` is the duration word stored on the item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TemporaryEnchantmentView {
    pub enchantment: u32,
    pub duration_ms: u32,
    pub charges: u32,
}

// vmangos TEMP_ENCHANTMENT_SLOT; each slot holds id, duration and charges words.
pub const TEMPORARY_ENCHANTMENT_SLOT: u16 = 1;
const TEMPORARY_ENCHANTMENT_FIELD: u16 = idx::ITEM_ENCHANTMENT + TEMPORARY_ENCHANTMENT_SLOT * 3;

pub fn build_charter_petition_values(charter_item_guid: u64, petition_id: u32) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    mask.set_u32(idx::ITEM_ENCHANTMENT, petition_id);
    build_values_update_raw(charter_item_guid, &mask)
}

const RANDOM_PROPERTY_ENCHANT_ID_FIELDS: [u16; 3] = [
    idx::ITEM_ENCHANTMENT + 3 * 3,
    idx::ITEM_ENCHANTMENT + 4 * 3,
    idx::ITEM_ENCHANTMENT + 5 * 3,
];

/// The later spell charges words and the temporary and random property enchantments, which follow
/// the CREATE in VALUES.
pub fn build_item_followup_values(inst: &ItemInstanceView) -> Option<(u16, Vec<u8>)> {
    let mut mask = UpdateMaskValues::new();
    set_item_followup_fields(&mut mask, inst);
    (!mask.is_empty()).then(|| build_values_update_raw(inst.guid, &mask))
}

/// Fresh projections combine the same fields with container links and charter data.
pub fn set_item_followup_fields(mask: &mut UpdateMaskValues, inst: &ItemInstanceView) {
    let later_charges = &inst.spell_charges[1..];
    for (field, charge) in (idx::ITEM_SPELL_CHARGES + 1..)
        .zip(later_charges)
        .filter(|&(_, &charge)| charge != 0)
    {
        mask.set_u32(field, *charge as u32);
    }
    if inst.temporary_enchantment.enchantment != 0 {
        set_temporary_enchantment(mask, inst.temporary_enchantment);
    }
    for (field, enchant_id) in RANDOM_PROPERTY_ENCHANT_ID_FIELDS
        .into_iter()
        .zip(inst.random_property_enchant_ids)
        .filter(|&(_, enchant_id)| enchant_id != 0)
    {
        mask.set_u32(field, enchant_id);
    }
}

/// Marks only the `Some` words, as vmangos `Item::SetSpellCharges` marks one; none is `None`.
pub fn build_spell_charge_values(
    item_guid: u64,
    changed: [Option<i32>; 5],
) -> Option<(u16, Vec<u8>)> {
    let mut mask = UpdateMaskValues::new();
    for (field, charge) in (idx::ITEM_SPELL_CHARGES..).zip(changed) {
        if let Some(charge) = charge {
            mask.set_u32(field, charge as u32);
        }
    }
    changed
        .iter()
        .any(Option::is_some)
        .then(|| build_values_update_raw(item_guid, &mask))
}

/// Writes all three words, so an empty view clears the slot.
pub fn build_temporary_enchantment_values(
    item_guid: u64,
    temporary: TemporaryEnchantmentView,
) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    set_temporary_enchantment(&mut mask, temporary);
    build_values_update_raw(item_guid, &mask)
}

fn set_temporary_enchantment(mask: &mut UpdateMaskValues, temporary: TemporaryEnchantmentView) {
    mask.set_u32(TEMPORARY_ENCHANTMENT_FIELD, temporary.enchantment);
    mask.set_u32(TEMPORARY_ENCHANTMENT_FIELD + 1, temporary.duration_ms);
    mask.set_u32(TEMPORARY_ENCHANTMENT_FIELD + 2, temporary.charges);
}

/// The client counts the tooltip's time left down from `duration_s`.
pub fn build_item_enchant_time_update(
    item_guid: u64,
    owner_guid: u64,
    duration_s: u32,
) -> SMSG_ITEM_ENCHANT_TIME_UPDATE {
    SMSG_ITEM_ENCHANT_TIME_UPDATE {
        item: Guid::new(item_guid),
        slot: u32::from(TEMPORARY_ENCHANTMENT_SLOT),
        duration: duration_s,
        player: Guid::new(owner_guid),
    }
}

// Fallback for templates without imported query fields.
fn range_modifier(class: u8, subclass: u8) -> f32 {
    use lyracore_shared::item::{item_class::WEAPON, weapon_subclass::*};
    match (class, subclass) {
        (WEAPON, BOW | CROSSBOW | GUN | THROWN | WAND) => 100.0,
        (WEAPON, FISHING_POLE) => 3.0,
        _ => 0.0,
    }
}

pub fn build_item_query_response(
    item: u32,
    t: Option<&ItemTemplateView>,
) -> SMSG_ITEM_QUERY_SINGLE_RESPONSE {
    let Some(t) = t else {
        return SMSG_ITEM_QUERY_SINGLE_RESPONSE {
            item: item | 0x8000_0000,
            found: None,
        };
    };
    // ItemClassAndSubClass packs subclass in the high u32 and class in the low u32.
    let class_and_sub_class = if t.class == 0 {
        // ItemHandler.cpp suppresses obsolete food and drink subclasses.
        ItemClassAndSubClass::Consumable
    } else {
        ItemClassAndSubClass::try_from((u64::from(t.subclass) << 32) | u64::from(t.class))
            .unwrap_or_default()
    };
    let stats: [ItemStat; 10] = {
        let pairs: [(ItemStatType, i32); 5] = [
            (ItemStatType::Strength, t.stat_strength),
            (ItemStatType::Agility, t.stat_agility),
            (ItemStatType::Stamina, t.stat_stamina),
            (ItemStatType::Intellect, t.stat_intellect),
            (ItemStatType::Spirit, t.stat_spirit),
        ];
        let mut out = [ItemStat {
            stat_type: ItemStatType::Mana,
            value: 0,
        }; 10];
        let mut slot = 0usize;
        for (ty, val) in pairs {
            if val != 0 && slot < 10 {
                out[slot] = ItemStat {
                    stat_type: ty,
                    value: val,
                };
                slot += 1;
            }
        }
        out
    };
    let spell_slot = |id: u32, trig: u8| ItemSpells {
        spell: id,
        spell_trigger: SpellTriggerType::try_from(u32::from(trig)).unwrap_or_default(),
        ..Default::default()
    };
    let mut spells = [ItemSpells::default(); 5];
    spells[0] = spell_slot(t.spellid_1, t.spelltrigger_1);
    spells[1] = spell_slot(t.spellid_2, t.spelltrigger_2);
    spells[2] = spell_slot(t.spellid_3, t.spelltrigger_3);
    spells[3] = spell_slot(t.spellid_4, t.spelltrigger_4);
    spells[4] = spell_slot(t.spellid_5, t.spelltrigger_5);
    for ((spell, category), charges) in spells
        .iter_mut()
        .zip(t.spell_categories)
        .zip(t.spell_charges)
    {
        if spell.spell == 0 {
            // vmangos ItemHandler sends -1 cooldowns for a slot without a spell.
            *spell = ItemSpells {
                spell_cooldown: -1,
                spell_category_cooldown: -1,
                ..Default::default()
            };
        } else {
            spell.spell_category = category;
            spell.spell_charges = charges;
        }
    }
    SMSG_ITEM_QUERY_SINGLE_RESPONSE {
        item: t.entry,
        found: Some(SMSG_ITEM_QUERY_SINGLE_RESPONSE_found {
            class_and_sub_class,
            name1: t.name.clone(),
            display_id: t.display_id,
            quality: ItemQuality::try_from(u32::from(t.quality)).unwrap_or_default(),
            flags: ItemFlag::new(t.item_flags),
            buy_price: Gold::new(t.buy_price),
            sell_price: Gold::new(t.sell_price),
            inventory_type: InventoryType::try_from(u32::from(t.inventory_type))
                .unwrap_or_default(),
            item_level: Level::new(t.item_level),
            required_level: Level::new(t.required_level),
            allowed_class: AllowedClass::new(t.allowed_class),
            allowed_race: AllowedRace::new(t.allowed_race),
            required_skill: Skill::try_from(t.required_skill).unwrap_or_default(),
            required_skill_rank: t.required_skill_rank,
            required_spell: t.required_spell,
            required_honor_rank: t.required_honor_rank,
            required_faction: Faction::try_from(t.required_reputation_faction).unwrap_or_default(),
            required_faction_rank: if t.required_reputation_faction == 0 {
                0
            } else {
                t.required_reputation_rank
            },
            container_slots: u32::from(t.container_slots),
            stackable: t.max_stack.max(1),
            max_count: t.max_count,
            stats,
            armor: t.stat_armor,
            block: t.block_value.max(0) as u32,
            damages: {
                let mut d = [ItemDamageType::default(); 5];
                d[0] = ItemDamageType {
                    damage_minimum: t.damage_min,
                    damage_maximum: t.damage_max,
                    school: SpellSchool::try_from(t.damage_school).unwrap_or(SpellSchool::Normal),
                };
                d
            },
            holy_resistance: t.holy_res,
            fire_resistance: t.fire_res,
            nature_resistance: t.nature_res,
            frost_resistance: t.frost_res,
            shadow_resistance: t.shadow_res,
            arcane_resistance: t.arcane_res,
            delay: t.delay_ms,
            sheathe_type: SheatheType::try_from(t.sheath).unwrap_or_default(),
            spells,
            bonding: Bonding::try_from(u32::from(t.bonding)).unwrap_or_default(),
            page_text: t.page_text,
            start_quest: t.start_quest,
            lock_id: t.lock_id,
            max_durability: t.max_durability,
            bag_family: BagFamily::try_from(t.bag_family).unwrap_or_default(),
            ranged_range_modification: range_modifier(t.class, t.subclass),
            random_property: t.random_property,
            item_set: ItemSet::try_from(t.item_set).unwrap_or_default(),
            ..Default::default()
        }),
    }
}

pub fn build_inventory_change_failure() -> SMSG_INVENTORY_CHANGE_FAILURE {
    SMSG_INVENTORY_CHANGE_FAILURE::ItemCantBeEquipped {
        item1: Guid::new(0),
        item2: Guid::new(0),
        bag_type_subclass: 0,
    }
}

// The client unlocks item1 and item2; a zero guid leaves a locked item grey until relog.
pub fn build_inventory_refusal(
    refusal: ItemRefusal,
    item1: u64,
    item2: u64,
) -> SMSG_INVENTORY_CHANGE_FAILURE {
    inventory_refusal(refusal, item1, item2, 0)
}

/// HandleAutoStoreBagItemOpcode omits both GUIDs for an invalid destination and
/// identifies the bag when _CanStoreItem_InBag rejects the item.
pub fn build_autostore_refusal(
    refusal: ItemRefusal,
    item: u64,
    bag: u8,
) -> SMSG_INVENTORY_CHANGE_FAILURE {
    match refusal {
        ItemRefusal::WrongSlot => build_inventory_refusal(refusal, 0, 0),
        ItemRefusal::WrongBag | ItemRefusal::Internal => inventory_refusal(refusal, item, 0, bag),
        _ => build_inventory_refusal(refusal, item, 0),
    }
}

fn inventory_refusal(
    refusal: ItemRefusal,
    item1: u64,
    item2: u64,
    bag_type_subclass: u8,
) -> SMSG_INVENTORY_CHANGE_FAILURE {
    let (item1, item2) = (Guid::new(item1), Guid::new(item2));
    match refusal {
        ItemRefusal::Indestructible => SMSG_INVENTORY_CHANGE_FAILURE::CantDropSoulbound {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::BagInBag => SMSG_INVENTORY_CHANGE_FAILURE::NonemptyBagOverOtherBag {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CantSwap => SMSG_INVENTORY_CHANGE_FAILURE::ItemsCantBeSwapped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::BagNotEmpty => SMSG_INVENTORY_CHANGE_FAILURE::CanOnlyDoWithEmptyBags {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::ItemNotFound => SMSG_INVENTORY_CHANGE_FAILURE::ItemNotFound {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::InventoryFull => SMSG_INVENTORY_CHANGE_FAILURE::InventoryFull {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CantCarryMore => SMSG_INVENTORY_CHANGE_FAILURE::CantCarryMoreOfThis {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::WrongSlot => SMSG_INVENTORY_CHANGE_FAILURE::ItemDoesntGoToSlot {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CannotEquip => SMSG_INVENTORY_CHANGE_FAILURE::ItemCantBeEquipped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::TwoHandedWeaponEquipped => {
            SMSG_INVENTORY_CHANGE_FAILURE::CantEquipWithTwohanded {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::NoProficiency => SMSG_INVENTORY_CHANGE_FAILURE::NoRequiredProficiency {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::RequiredSkill => SMSG_INVENTORY_CHANGE_FAILURE::CantEquipSkill {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::RequiredReputation => SMSG_INVENTORY_CHANGE_FAILURE::CantEquipReputation {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CantEquipRank => SMSG_INVENTORY_CHANGE_FAILURE::CantEquipRank {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CantEquipLevel(required_level) => {
            SMSG_INVENTORY_CHANGE_FAILURE::CantEquipLevelI {
                item1,
                item2,
                bag_type_subclass,
                required_level: Level::new(required_level),
            }
        }
        ItemRefusal::PlayerDead => SMSG_INVENTORY_CHANGE_FAILURE::YouAreDead {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::MustPurchaseThatBagSlot => {
            SMSG_INVENTORY_CHANGE_FAILURE::MustPurchaseThatBagSlot {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::BankFull => SMSG_INVENTORY_CHANGE_FAILURE::BankFull {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::BankUnavailable => SMSG_INVENTORY_CHANGE_FAILURE::TooFarAwayFromBank {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::ItemNotUsable => SMSG_INVENTORY_CHANGE_FAILURE::YouCanNeverUseThatItem {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::NotInCombat => SMSG_INVENTORY_CHANGE_FAILURE::NotInCombat {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::NotRightNow
        | ItemRefusal::SpellCooldown(_)
        | ItemRefusal::NoChargesRemain(_)
        | ItemRefusal::CastRefused { .. } => SMSG_INVENTORY_CHANGE_FAILURE::CantDoRightNow {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::NotWhileDisarmed => SMSG_INVENTORY_CHANGE_FAILURE::NotWhileDisarmed {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::ItemCantStack => SMSG_INVENTORY_CHANGE_FAILURE::ItemCantStack {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::TriedToSplitMoreThanCount => {
            SMSG_INVENTORY_CHANGE_FAILURE::TriedToSplitMoreThanCount {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::CouldntSplitItems => SMSG_INVENTORY_CHANGE_FAILURE::CouldntSplitItems {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::AlreadyLooted => SMSG_INVENTORY_CHANGE_FAILURE::AlreadyLooted {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::WrongBag => SMSG_INVENTORY_CHANGE_FAILURE::ItemDoesntGoIntoBag2 {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::OnlyAmmoGoesHere => SMSG_INVENTORY_CHANGE_FAILURE::OnlyAmmoCanGoHere {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::EquippedCantBeWrapped => {
            SMSG_INVENTORY_CHANGE_FAILURE::EquippedCantBeWrapped {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::WrappedCantBeWrapped => SMSG_INVENTORY_CHANGE_FAILURE::WrappedCantBeWrapped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::BagsCantBeWrapped => SMSG_INVENTORY_CHANGE_FAILURE::BagsCantBeWrapped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::BoundCantBeWrapped => SMSG_INVENTORY_CHANGE_FAILURE::BoundCantBeWrapped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::StackableCantBeWrapped => {
            SMSG_INVENTORY_CHANGE_FAILURE::StackableCantBeWrapped {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::UniqueCantBeWrapped => SMSG_INVENTORY_CHANGE_FAILURE::UniqueCantBeWrapped {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::Internal => SMSG_INVENTORY_CHANGE_FAILURE::IntBagError {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CanEquipOnlyOneQuiver => SMSG_INVENTORY_CHANGE_FAILURE::CanEquipOnly1Quiver {
            item1,
            item2,
            bag_type_subclass,
        },
        ItemRefusal::CanEquipOnlyOneAmmoPouch => {
            SMSG_INVENTORY_CHANGE_FAILURE::CanEquipOnly1Ammopouch {
                item1,
                item2,
                bag_type_subclass,
            }
        }
        ItemRefusal::YouAreStunned => SMSG_INVENTORY_CHANGE_FAILURE::YouAreStunned {
            item1,
            item2,
            bag_type_subclass,
        },
    }
}

/// EQUIP_ERR_NONE: vmangos sends it when a store leaves the item where it was, to unlock it.
pub fn build_inventory_unchanged(item: u64) -> SMSG_INVENTORY_CHANGE_FAILURE {
    SMSG_INVENTORY_CHANGE_FAILURE::None {
        item1: Guid::new(item),
        item2: Guid::new(0),
        bag_type_subclass: 0,
    }
}

pub fn build_already_looted() -> SMSG_INVENTORY_CHANGE_FAILURE {
    SMSG_INVENTORY_CHANGE_FAILURE::AlreadyLooted {
        item1: Guid::new(0),
        item2: Guid::new(0),
        bag_type_subclass: 0,
    }
}

pub fn build_item_locked(item: u64) -> SMSG_INVENTORY_CHANGE_FAILURE {
    SMSG_INVENTORY_CHANGE_FAILURE::ItemLocked {
        item1: Guid::new(item),
        item2: Guid::new(0),
        bag_type_subclass: 0,
    }
}

pub fn build_cant_carry_more_of_this() -> SMSG_INVENTORY_CHANGE_FAILURE {
    SMSG_INVENTORY_CHANGE_FAILURE::CantCarryMoreOfThis {
        item1: Guid::new(0),
        item2: Guid::new(0),
        bag_type_subclass: 0,
    }
}

pub fn build_buy_failed(vendor_guid: u64, item_entry: u32, result: BuyResult) -> SMSG_BUY_FAILED {
    SMSG_BUY_FAILED {
        guid: Guid::new(vendor_guid),
        item: item_entry,
        result,
    }
}

pub fn build_sell_item_refusal(
    vendor_guid: u64,
    item_guid: u64,
    result: SellItemResult,
) -> SMSG_SELL_ITEM {
    SMSG_SELL_ITEM {
        guid: Guid::new(vendor_guid),
        item: Guid::new(item_guid),
        result,
    }
}

pub fn build_item_name_query_response(
    item: u32,
    item_name: String,
) -> SMSG_ITEM_NAME_QUERY_RESPONSE {
    SMSG_ITEM_NAME_QUERY_RESPONSE { item, item_name }
}

pub const SMSG_READ_ITEM_OK_OPCODE: u16 = 0x00AE;

pub fn build_read_item_ok_raw(item_guid: u64) -> (u16, Vec<u8>) {
    (SMSG_READ_ITEM_OK_OPCODE, item_guid.to_le_bytes().repeat(2))
}

pub const SMSG_READ_ITEM_FAILED_OPCODE: u16 = 0x00AF;

/// vmangos ReadItemFailed repeats the item GUID after its zero reason byte.
pub fn build_read_item_failed_raw(item_guid: u64) -> (u16, Vec<u8>) {
    let guid = item_guid.to_le_bytes();
    let mut body = Vec::with_capacity(17);
    body.extend(guid);
    body.push(0);
    body.extend(guid);
    (SMSG_READ_ITEM_FAILED_OPCODE, body)
}

/// SMSG_PAGE_TEXT_QUERY_RESPONSE: the page id, its text as a C string, and the next page id.
pub fn build_page_text_query_response(page_id: u32, text: &str, next_page: u32) -> (u16, Vec<u8>) {
    let text = text.split('\0').next().unwrap_or_default();
    let mut body = page_id.to_le_bytes().to_vec();
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    body.extend_from_slice(&next_page.to_le_bytes());
    (super::opcodes::SMSG_PAGE_TEXT_QUERY_RESPONSE_OPCODE, body)
}

pub fn build_show_bank(banker_guid: u64) -> SMSG_SHOW_BANK {
    SMSG_SHOW_BANK {
        guid: Guid::new(banker_guid),
    }
}

pub fn build_buy_bank_slot_result(result: BuyBankSlotResult) -> SMSG_BUY_BANK_SLOT_RESULT {
    SMSG_BUY_BANK_SLOT_RESULT { result }
}

pub fn item_dynamic_flags(inst: &ItemInstanceView) -> u32 {
    // vmangos ITEM_DYNFLAG_BINDED, _UNLOCKED and _WRAPPED.
    u32::from(inst.soulbound) | u32::from(inst.unlocked) << 2 | u32::from(inst.wrapped) << 3
}

pub fn build_item_flags_values(inst: &ItemInstanceView) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    mask.set_u32(idx::ITEM_FLAGS, item_dynamic_flags(inst));
    build_values_update_raw(inst.guid, &mask)
}

pub fn build_item_create_object(inst: &ItemInstanceView) -> ObjectCreate {
    build_inventory_item_create(inst, &[])
}

/// Bag::StoreItem sets the occupied slot GUIDs before the owner sees the bag.
pub fn build_inventory_item_create(
    inst: &ItemInstanceView,
    inventory: &[ItemInstanceView],
) -> ObjectCreate {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::OBJECT_ENTRY, inst.entry)
        .set_f32(idx::OBJECT_SCALE_X, 1.0)
        .set_u32(idx::ITEM_RANDOM_PROPERTIES_ID, inst.random_property_id)
        .set_u64(idx::ITEM_OWNER, inst.owner_guid)
        .set_u32(idx::ITEM_FLAGS, item_dynamic_flags(inst))
        .set_u32(idx::ITEM_STACK_COUNT, inst.stack_count.max(1))
        .set_u32(idx::ITEM_DURABILITY, inst.durability)
        .set_u32(idx::ITEM_MAXDURABILITY, inst.max_durability)
        .set_u32(idx::ITEM_SPELL_CHARGES, inst.spell_charges[0] as u32)
        .set_u32(idx::ITEM_TEXT_ID, inst.item_text_id)
        .set_u32(idx::ITEM_ENCHANTMENT, inst.enchantment);
    if inst.duration_secs != 0 {
        fields.set_u32(idx::ITEM_DURATION, inst.duration_secs);
    }
    let contained = inst.contained_guid.unwrap_or(inst.owner_guid);
    if contained != 0 {
        fields.set_u64(idx::ITEM_CONTAINED, contained);
    }
    if inst.creator_guid != 0 {
        fields.set_u64(idx::ITEM_CREATOR, inst.creator_guid);
    }
    if inst.gift_creator_guid != 0 {
        fields.set_u64(idx::ITEM_GIFTCREATOR, inst.gift_creator_guid);
    }
    let kind = if inst.container_slots > 0 {
        fields.set_u32(idx::CONTAINER_NUM_SLOTS, u32::from(inst.container_slots));
        for child in inventory.iter().filter(|item| {
            item.contained_guid == Some(inst.guid) && item.owner_guid == inst.owner_guid
        }) {
            let address = lyracore_shared::item::ItemSlot {
                slot: child.slot,
                bank_position: child.bank_position,
            };
            if let Some((bag, position)) = address.container() {
                let pos = u16::from(position);
                if bag == inst.slot && position < inst.container_slots && pos < idx::CONTAINER_SLOTS
                {
                    fields.set_u64(idx::CONTAINER_FIELD_SLOT_1 + 2 * pos, child.guid);
                }
            }
        }
        ObjectKind::Container
    } else {
        ObjectKind::Item
    };
    ObjectCreate::new(
        inst.guid,
        kind,
        CreateFreshness::Known,
        CreateMovement::None,
        fields,
    )
}

use wow_world_messages::vanilla::{
    NewItemChatAlert, NewItemCreationType, NewItemSource, SMSG_ITEM_PUSH_RESULT,
};

pub fn build_item_push_result(
    player_guid: u64,
    bag_slot: u8,
    item_slot: u32,
    entry: u32,
    count: u32,
    stack_add: bool,
    random_property_id: u32,
) -> SMSG_ITEM_PUSH_RESULT {
    SMSG_ITEM_PUSH_RESULT {
        guid: Guid::new(player_guid),
        source: NewItemSource::Looted,
        creation_type: NewItemCreationType::Received,
        alert_chat: NewItemChatAlert::Show,
        bag_slot,
        item_slot: if stack_add { 0xFFFF_FFFF } else { item_slot },
        item: entry,
        item_suffix_factor: 0,
        item_random_property_id: random_property_id,
        item_count: count,
    }
}

pub fn learned_proficiency(player_class: u8, learned: &[u32]) -> Proficiency {
    Proficiency::from_spellbook(player_class, |spell_id| learned.contains(&spell_id))
}

/// Loading passive grants starts with two empty masks (Player.cpp:208-209).
pub(super) fn login_proficiencies(learned: &[u32]) -> Vec<ServerOpcodeMessage> {
    let (mut weapons, mut armor) = (0u32, 0u32);
    let mut messages = Vec::new();
    for &spell in learned {
        let Some((kind, grant)) = lyracore_shared::item::proficiency_grant(spell) else {
            continue;
        };
        let (class, mask) = if kind == lyracore_shared::item::item_class::WEAPON {
            (ItemClass::Weapon, &mut weapons)
        } else {
            (ItemClass::Armor, &mut armor)
        };
        if *mask & grant == 0 {
            *mask |= grant;
            messages.push(ServerOpcodeMessage::SMSG_SET_PROFICIENCY(
                SMSG_SET_PROFICIENCY {
                    class,
                    item_sub_class_mask: *mask,
                },
            ));
        }
    }
    messages
}

pub fn build_set_proficiency_msgs(player_class: u8, learned: &[u32]) -> [ServerOpcodeMessage; 2] {
    [
        build_weapon_proficiency_msg(player_class, learned),
        build_armor_proficiency_msg(player_class, learned),
    ]
}

pub fn build_weapon_proficiency_msg(player_class: u8, learned: &[u32]) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_SET_PROFICIENCY(SMSG_SET_PROFICIENCY {
        class: ItemClass::Weapon,
        item_sub_class_mask: learned_proficiency(player_class, learned).weapon_subclass_mask(),
    })
}

pub fn build_armor_proficiency_msg(player_class: u8, learned: &[u32]) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_SET_PROFICIENCY(SMSG_SET_PROFICIENCY {
        class: ItemClass::Armor,
        item_sub_class_mask: learned_proficiency(player_class, learned).armor_subclass_mask(),
    })
}

#[cfg(test)]
mod tests;
