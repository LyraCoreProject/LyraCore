/// Equipment, bags, backpack, keyring and bag contents: the slots a Character carries.
pub const CARRIED_SLOTS: [std::ops::RangeInclusive<u8>; 5] =
    [0..=38, 81..=112, 120..=247, 69..=80, 113..=116];

/// vmangos `MAX_BAG_SIZE`, two update fields per position. See docs/schema.md#bag-content-slots.
pub const MAX_BAG_POSITIONS: u8 = 36;
const FIRST_BAG_SLOT: u8 = 19;

pub const BANK_BAGS: std::ops::RangeInclusive<u8> = 63..=68;

/// Existing flat addresses have position zero. A bank bag shares its indexed
/// slot with its contents, whose positions are one-based in storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemSlot {
    pub slot: u8,
    pub bank_position: u8,
}

impl From<u8> for ItemSlot {
    fn from(slot: u8) -> Self {
        Self {
            slot,
            bank_position: 0,
        }
    }
}

impl ItemSlot {
    pub fn in_bag(bag: u8, position: u8) -> Option<Self> {
        if BANK_BAGS.contains(&bag) && position < MAX_BAG_POSITIONS {
            Some(Self {
                slot: bag,
                bank_position: position + 1,
            })
        } else {
            bag_content_slot(bag, position).map(Self::from)
        }
    }

    pub fn container(self) -> Option<(u8, u8)> {
        match self.bank_position {
            0 => bag_content_parts(self.slot),
            n => Some((self.slot, n - 1)),
        }
    }

    pub fn bank_socket(self) -> bool {
        self.bank_position == 0 && BANK_BAGS.contains(&self.slot)
    }
}

pub fn is_carried_slot(slot: u8) -> bool {
    CARRIED_SLOTS.iter().any(|slots| slots.contains(&slot))
}

pub fn carried_quantity(entry: u32, items: impl IntoIterator<Item = (u8, u32, u32)>) -> u32 {
    items
        .into_iter()
        .filter(|&(slot, item_entry, _)| is_carried_slot(slot) && item_entry == entry)
        .map(|(_, _, count)| count)
        .sum()
}

/// The flat slot of `position` in the bag equipped at `bag_slot` (19 to 22).
pub fn bag_content_slot(bag_slot: u8, position: u8) -> Option<u8> {
    let bag = bag_slot
        .checked_sub(FIRST_BAG_SLOT)
        .filter(|bag| *bag < 4)?;
    // Preserve both historical runs. Buyback uses its own table and wire fields.
    match position {
        0..=17 => Some(120 + bag * 18 + position),
        18..=31 => Some(192 + bag * 14 + (position - 18)),
        32..MAX_BAG_POSITIONS => {
            let start = if bag == 3 { 113 } else { 69 + bag * 4 };
            Some(start + (position - 32))
        }
        _ => None,
    }
}

/// The flat slots of the bag equipped at `bag_slot`, in position order; none for another slot.
pub fn bag_content_runs(bag_slot: u8) -> impl Iterator<Item = std::ops::RangeInclusive<u8>> {
    [(0, 17), (18, 31), (32, MAX_BAG_POSITIONS - 1)]
        .into_iter()
        .filter_map(move |(first, last)| {
            Some(bag_content_slot(bag_slot, first)?..=bag_content_slot(bag_slot, last)?)
        })
}

/// The equipped bag slot and the position in it of a flat bag-content slot.
pub fn bag_content_parts(slot: u8) -> Option<(u8, u8)> {
    let (offset, width, first) = match slot {
        120..=191 => (slot - 120, 18, 0),
        192..=247 => (slot - 192, 14, 18),
        69..=80 => (slot - 69, 4, 32),
        113..=116 => return Some((22, 32 + (slot - 113))),
        _ => return None,
    };
    Some((FIRST_BAG_SLOT + offset / width, first + offset % width))
}

/// vmangos `Player::CheckAmmoCompatibility`: bows and crossbows fire arrows, guns fire bullets.
pub const fn launcher_fires(launcher_subclass: u8, class: u8, ammo_subclass: u8) -> bool {
    class == item_class::PROJECTILE
        && match launcher_subclass {
            weapon_subclass::BOW | weapon_subclass::CROSSBOW => {
                ammo_subclass == projectile_subclass::ARROW
            }
            weapon_subclass::GUN => ammo_subclass == projectile_subclass::BULLET,
            _ => false,
        }
}

pub const fn is_equipment_slot(slot: u8) -> bool {
    slot <= 18
}

pub const fn grants_equipped_stats(slot: u8, max_durability: u32, durability: u32) -> bool {
    is_equipment_slot(slot) && !(max_durability > 0 && durability == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemRefusal {
    ItemNotFound,
    InventoryFull,
    CantCarryMore,
    WrongSlot,
    CannotEquip,
    TwoHandedWeaponEquipped,
    NoProficiency,
    RequiredSkill,
    RequiredReputation,
    CantEquipRank,
    /// The level the item requires.
    CantEquipLevel(u8),
    PlayerDead,
    BankUnavailable,
    BankFull,
    MustPurchaseThatBagSlot,
    ItemNotUsable,
    NotRightNow,
    NotInCombat,
    SpellCooldown(u32),
    NoChargesRemain(u32),
    Indestructible,
    BagNotEmpty,
    BagInBag,
    CantSwap,
    NotWhileDisarmed,
    ItemCantStack,
    TriedToSplitMoreThanCount,
    CouldntSplitItems,
    AlreadyLooted,
    OnlyAmmoGoesHere,
    EquippedCantBeWrapped,
    WrappedCantBeWrapped,
    BagsCantBeWrapped,
    BoundCantBeWrapped,
    StackableCantBeWrapped,
    UniqueCantBeWrapped,
    /// An item cast refused with SMSG_CAST_RESULT; `reason` is the Module's cast Refusal code.
    CastRefused {
        spell: u32,
        reason: u8,
    },
    /// The keyring or a specialised bag does not take the item.
    WrongBag,
    Internal,
    CanEquipOnlyOneQuiver,
    CanEquipOnlyOneAmmoPouch,
    YouAreStunned,
}

impl ItemRefusal {
    pub fn as_tag(self) -> &'static str {
        match self {
            Self::ItemNotFound => "item:item_not_found",
            Self::InventoryFull => "item:inventory_full",
            Self::CantCarryMore => "item:cant_carry_more",
            Self::WrongSlot => "item:wrong_slot",
            Self::CannotEquip => "item:cannot_equip",
            Self::TwoHandedWeaponEquipped => "item:two_handed_weapon_equipped",
            Self::NoProficiency => "item:no_proficiency",
            Self::RequiredSkill => "item:required_skill",
            Self::RequiredReputation => "item:required_reputation",
            Self::CantEquipRank => "item:cant_equip_rank",
            Self::CantEquipLevel(_) => "item:cant_equip_level",
            Self::PlayerDead => "item:player_dead",
            Self::MustPurchaseThatBagSlot => "item:must_purchase_that_bag_slot",
            Self::BankFull => "item:bank_full",
            Self::BankUnavailable => "item:bank_unavailable",
            Self::ItemNotUsable => "item:item_not_usable",
            Self::NotRightNow => "item:not_right_now",
            Self::NotInCombat => "item:not_in_combat",
            Self::SpellCooldown(_) => "item:spell_cooldown",
            Self::NoChargesRemain(_) => "item:no_charges_remain",
            Self::Indestructible => "item:indestructible",
            Self::BagInBag => "item:bag_in_bag",
            Self::CantSwap => "item:cant_swap",
            Self::BagNotEmpty => "item:bag_not_empty",
            Self::NotWhileDisarmed => "item:not_while_disarmed",
            Self::ItemCantStack => "item:item_cant_stack",
            Self::TriedToSplitMoreThanCount => "item:tried_to_split_more_than_count",
            Self::CouldntSplitItems => "item:couldnt_split_items",
            Self::AlreadyLooted => "item:already_looted",
            Self::OnlyAmmoGoesHere => "item:only_ammo_goes_here",
            Self::EquippedCantBeWrapped => "item:equipped_cant_be_wrapped",
            Self::WrappedCantBeWrapped => "item:wrapped_cant_be_wrapped",
            Self::BagsCantBeWrapped => "item:bags_cant_be_wrapped",
            Self::BoundCantBeWrapped => "item:bound_cant_be_wrapped",
            Self::StackableCantBeWrapped => "item:stackable_cant_be_wrapped",
            Self::UniqueCantBeWrapped => "item:unique_cant_be_wrapped",
            Self::CastRefused { .. } => "item:cast_refused",
            Self::WrongBag => "item:wrong_bag",
            Self::Internal => "item:internal",
            Self::CanEquipOnlyOneQuiver => "item:can_equip_only_one_quiver",
            Self::CanEquipOnlyOneAmmoPouch => "item:can_equip_only_one_ammo_pouch",
            Self::YouAreStunned => "item:you_are_stunned",
        }
    }
}

pub mod armor_subclass {
    pub const MISC: u8 = 0;
    pub const CLOTH: u8 = 1;
    pub const LEATHER: u8 = 2;
    pub const MAIL: u8 = 3;
    pub const PLATE: u8 = 4;
    pub const SHIELD: u8 = 6;
}

pub mod item_class {
    pub const WEAPON: u8 = 2;
    pub const ARMOR: u8 = 4;
    pub const PROJECTILE: u8 = 6;
}

pub mod projectile_subclass {
    pub const ARROW: u8 = 2;
    pub const BULLET: u8 = 3;
}

pub mod weapon_subclass {
    pub const AXE_1H: u8 = 0;
    pub const AXE_2H: u8 = 1;
    pub const BOW: u8 = 2;
    pub const GUN: u8 = 3;
    pub const MACE_1H: u8 = 4;
    pub const MACE_2H: u8 = 5;
    pub const POLEARM: u8 = 6;
    pub const SWORD_1H: u8 = 7;
    pub const SWORD_2H: u8 = 8;
    pub const STAFF: u8 = 10;
    pub const FIST: u8 = 13;
    pub const MISC: u8 = 14;
    pub const DAGGER: u8 = 15;
    pub const THROWN: u8 = 16;
    pub const CROSSBOW: u8 = 18;
    pub const WAND: u8 = 19;
    pub const FISHING_POLE: u8 = 20;
}

// Spell.dbc: each spell's Proficiency effect sets one weapon subclass bit.
const WEAPON_PROFICIENCY_SPELLS: [(u8, u32); 15] = {
    use weapon_subclass::*;
    [
        (AXE_1H, 196),
        (AXE_2H, 197),
        (BOW, 264),
        (GUN, 266),
        (MACE_1H, 198),
        (MACE_2H, 199),
        (POLEARM, 200),
        (SWORD_1H, 201),
        (SWORD_2H, 202),
        (STAFF, 227),
        (FIST, 15590),
        (DAGGER, 1180),
        (THROWN, 2567),
        (CROSSBOW, 5011),
        (WAND, 5009),
    ]
};

/// Spell.dbc effect 60 including generic, fishing and relic proficiencies.
pub fn proficiency_grant(spell: u32) -> Option<(u8, u32)> {
    use item_class::{ARMOR, WEAPON};
    Some(match spell {
        2382 => (WEAPON, bit(weapon_subclass::MISC)),
        3386 => (WEAPON, bit(17)),
        7738 => (WEAPON, bit(weapon_subclass::FISHING_POLE)),
        750 => (ARMOR, bit(armor_subclass::PLATE)),
        8737 => (ARMOR, bit(armor_subclass::MAIL)),
        9077 => (ARMOR, bit(armor_subclass::LEATHER)),
        9078 => (ARMOR, bit(armor_subclass::CLOTH)),
        9116 => (ARMOR, bit(armor_subclass::SHIELD)),
        9124 => (ARMOR, bit(5)),
        9125 => (ARMOR, bit(armor_subclass::MISC)),
        27762 => (ARMOR, bit(7)),
        27763 => (ARMOR, bit(9)),
        27764 => (ARMOR, bit(8)),
        _ => {
            return WEAPON_PROFICIENCY_SPELLS
                .iter()
                .find(|(_, id)| *id == spell)
                .map(|(subclass, _)| (WEAPON, bit(*subclass)))
        }
    })
}

pub fn is_weapon_proficiency_spell(spell_id: u32) -> bool {
    WEAPON_PROFICIENCY_SPELLS
        .iter()
        .any(|&(_, proficiency_spell)| proficiency_spell == spell_id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proficiency {
    armor_subclass_mask: u32,
    weapon_subclass_mask: u32,
}

impl Proficiency {
    pub const fn derive(player_class: u8, knows_plate: bool, knows_mail_upgrade: bool) -> Self {
        use armor_subclass::*;

        let cloth = bit(MISC) | bit(CLOTH);
        let mut mask = match player_class {
            1 | 2 => cloth | bit(LEATHER) | bit(MAIL) | bit(SHIELD),
            3 | 4 | 11 => cloth | bit(LEATHER),
            7 => cloth | bit(LEATHER) | bit(SHIELD),
            5 | 8 | 9 => cloth,
            _ => bit(MISC),
        };
        if knows_plate && matches!(player_class, 1 | 2) {
            mask |= bit(PLATE);
        }
        if knows_mail_upgrade && matches!(player_class, 3 | 7) {
            mask |= bit(MAIL);
        }
        Self {
            armor_subclass_mask: mask,
            // Misc weapons need no proficiency. Vanilla also requires Fishing for poles; this does not.
            weapon_subclass_mask: bit(weapon_subclass::MISC) | bit(weapon_subclass::FISHING_POLE),
        }
    }

    pub fn from_spellbook(player_class: u8, knows: impl Fn(u32) -> bool) -> Self {
        use crate::constants::armor_proficiency::{MAIL_PASSIVE_SPELL_ID, PLATE_PASSIVE_SPELL_ID};

        let mut proficiency = Self::derive(
            player_class,
            knows(PLATE_PASSIVE_SPELL_ID),
            knows(MAIL_PASSIVE_SPELL_ID),
        );
        for (subclass, spell_id) in WEAPON_PROFICIENCY_SPELLS {
            if knows(spell_id) {
                proficiency.weapon_subclass_mask |= bit(subclass);
            }
        }
        proficiency
    }

    // SMSG_SET_PROFICIENCY encodes subclasses as 1 << subclass.
    pub const fn armor_subclass_mask(self) -> u32 {
        self.armor_subclass_mask
    }

    pub const fn weapon_subclass_mask(self) -> u32 {
        self.weapon_subclass_mask
    }

    pub const fn can_equip(self, item_class: u8, item_subclass: u8) -> bool {
        match item_class {
            item_class::ARMOR => has_subclass(self.armor_subclass_mask, item_subclass),
            item_class::WEAPON => has_subclass(self.weapon_subclass_mask, item_subclass),
            _ => true,
        }
    }
}

const fn bit(subclass: u8) -> u32 {
    1 << subclass
}

const fn has_subclass(mask: u32, subclass: u8) -> bool {
    subclass < u32::BITS as u8 && mask & bit(subclass) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    use armor_subclass::*;

    #[test]
    fn carried_quantity_excludes_bank_and_unknown_slots() {
        assert_eq!(
            carried_quantity(
                7,
                [
                    (0, 7, 1),
                    (38, 7, 2),
                    (39, 7, 40),
                    (119, 7, 40),
                    (120, 7, 3),
                    (191, 7, 4),
                    (247, 7, 5),
                    (248, 7, 40),
                    (23, 8, 50)
                ]
            ),
            15
        );
    }

    #[test]
    fn every_bag_position_has_one_flat_slot_in_position_order() {
        let mut seen = std::collections::HashSet::new();
        for bag_slot in 19..=22 {
            let mut runs = bag_content_runs(bag_slot).flatten();
            for position in 0..MAX_BAG_POSITIONS {
                let slot = bag_content_slot(bag_slot, position).unwrap();
                assert!(is_carried_slot(slot), "slot {slot}");
                assert_eq!(runs.next(), Some(slot));
                assert!(seen.insert(slot), "slot {slot} is taken twice");
                assert_eq!(bag_content_parts(slot), Some((bag_slot, position)));
            }
            assert_eq!(runs.next(), None);
        }
        assert_eq!(seen.len(), 144);
        for slot in 0..=u8::MAX {
            assert_eq!(seen.contains(&slot), bag_content_parts(slot).is_some());
            assert_eq!(
                is_carried_slot(slot),
                matches!(slot, 0..=38 | 81..=112) || seen.contains(&slot)
            );
        }
        assert_eq!(bag_content_slot(20, 5), Some(143));
        assert_eq!(bag_content_slot(19, 18), Some(192));
        assert_eq!(bag_content_slot(22, 31), Some(247));
        assert_eq!(bag_content_slot(19, MAX_BAG_POSITIONS), None);
        assert_eq!(bag_content_slot(23, 0), None);
        assert_eq!(bag_content_parts(119), None);
        assert_eq!(bag_content_parts(248), None);
        assert_eq!(bag_content_runs(23).count(), 0);
    }

    #[test]
    fn a_bow_or_crossbow_fires_arrows_and_a_gun_fires_bullets() {
        use item_class::{ARMOR, PROJECTILE};
        use projectile_subclass::{ARROW, BULLET};
        use weapon_subclass::{BOW, CROSSBOW, GUN, THROWN, WAND};
        for launcher in [BOW, CROSSBOW] {
            assert!(launcher_fires(launcher, PROJECTILE, ARROW));
            assert!(!launcher_fires(launcher, PROJECTILE, BULLET));
        }
        assert!(launcher_fires(GUN, PROJECTILE, BULLET));
        assert!(!launcher_fires(GUN, PROJECTILE, ARROW));
        for other in [THROWN, WAND] {
            assert!(!launcher_fires(other, PROJECTILE, ARROW));
            assert!(!launcher_fires(other, PROJECTILE, BULLET));
        }
        assert!(!launcher_fires(BOW, ARMOR, ARROW));
    }

    const PLAYABLE: [u8; 9] = [1, 2, 3, 4, 5, 7, 8, 9, 11];

    fn armor_set(proficiency: Proficiency) -> Vec<u8> {
        (0..=SHIELD)
            .filter(|&subclass| proficiency.can_equip(item_class::ARMOR, subclass))
            .collect()
    }

    #[test]
    fn untrained_classes_wear_their_vanilla_base_set() {
        let base = |class| armor_set(Proficiency::derive(class, false, false));
        assert_eq!(base(1), vec![MISC, CLOTH, LEATHER, MAIL, SHIELD]);
        assert_eq!(base(2), vec![MISC, CLOTH, LEATHER, MAIL, SHIELD]);
        assert_eq!(base(3), vec![MISC, CLOTH, LEATHER]);
        assert_eq!(base(4), vec![MISC, CLOTH, LEATHER]);
        assert_eq!(base(11), vec![MISC, CLOTH, LEATHER]);
        assert_eq!(base(7), vec![MISC, CLOTH, LEATHER, SHIELD]);
        for caster in [5u8, 8, 9] {
            assert_eq!(
                base(caster),
                vec![MISC, CLOTH],
                "class {caster} wears cloth"
            );
        }
    }

    #[test]
    fn the_plate_upgrade_only_moves_warriors_and_paladins() {
        for class in PLAYABLE {
            let untrained = Proficiency::derive(class, false, false);
            let trained = Proficiency::derive(class, true, false);
            if matches!(class, 1 | 2) {
                assert!(
                    !untrained.can_equip(item_class::ARMOR, PLATE),
                    "class {class} starts unplated"
                );
                assert!(
                    trained.can_equip(item_class::ARMOR, PLATE),
                    "class {class} trains plate at 40"
                );
            } else {
                assert_eq!(
                    armor_set(trained),
                    armor_set(untrained),
                    "class {class} cannot train plate, so the flag must change nothing"
                );
            }
        }
    }

    #[test]
    fn the_mail_upgrade_only_moves_hunters_and_shamans() {
        for class in PLAYABLE {
            let untrained = Proficiency::derive(class, false, false);
            let trained = Proficiency::derive(class, false, true);
            if matches!(class, 3 | 7) {
                assert!(
                    !untrained.can_equip(item_class::ARMOR, MAIL),
                    "class {class} starts in leather"
                );
                assert!(
                    trained.can_equip(item_class::ARMOR, MAIL),
                    "class {class} trains mail at 40"
                );
            } else {
                assert_eq!(
                    armor_set(trained),
                    armor_set(untrained),
                    "class {class} cannot train the mail upgrade"
                );
            }
        }
    }

    #[test]
    fn a_caster_holding_both_passives_still_wears_cloth() {
        let mage = Proficiency::derive(8, true, true);
        assert_eq!(armor_set(mage), vec![MISC, CLOTH]);
        assert!(!mage.can_equip(item_class::ARMOR, PLATE));
        assert!(!mage.can_equip(item_class::ARMOR, MAIL));
    }

    #[test]
    fn unknown_classes_and_subclasses_fail_closed() {
        for unknown in [0u8, 6, 10, 12, 255] {
            let proficiency = Proficiency::derive(unknown, true, true);
            assert_eq!(
                armor_set(proficiency),
                vec![MISC],
                "class {unknown} is not playable and must not wear armor"
            );
        }
        let warrior = Proficiency::derive(1, true, true);
        for subclass in [5u8, 7, 31, 32, 200, 255] {
            assert!(
                !warrior.can_equip(item_class::ARMOR, subclass),
                "armor subclass {subclass} is not a tier and must be refused"
            );
        }
    }

    fn spellbook(player_class: u8, book: &[u32]) -> Proficiency {
        Proficiency::from_spellbook(player_class, |spell| book.contains(&spell))
    }

    fn weapon_set(proficiency: Proficiency) -> Vec<u8> {
        (0..u32::BITS as u8)
            .filter(|&subclass| proficiency.can_equip(item_class::WEAPON, subclass))
            .collect()
    }

    #[test]
    fn the_spellbook_reader_maps_the_two_passives_to_armor() {
        let armor = |class, book: &[u32]| armor_set(spellbook(class, book));
        let warrior = vec![MISC, CLOTH, LEATHER, MAIL, SHIELD];
        let plate_warrior = vec![MISC, CLOTH, LEATHER, MAIL, PLATE, SHIELD];
        assert_eq!(armor(1, &[]), warrior);
        assert_eq!(armor(1, &[750]), plate_warrior);
        assert_eq!(armor(1, &[8737]), warrior, "mail is already a warrior's");
        assert_eq!(armor(1, &[750, 8737]), plate_warrior);
        assert_eq!(armor(2, &[750]), plate_warrior);
        assert_eq!(armor(3, &[]), [MISC, CLOTH, LEATHER]);
        assert_eq!(
            armor(3, &[750]),
            [MISC, CLOTH, LEATHER],
            "no plate for a hunter"
        );
        assert_eq!(armor(3, &[8737]), [MISC, CLOTH, LEATHER, MAIL]);
        assert_eq!(armor(7, &[8737]), [MISC, CLOTH, LEATHER, MAIL, SHIELD]);
        assert_eq!(armor(8, &[750, 8737]), [MISC, CLOTH]);
        assert_eq!(
            armor(1, &[7109, 8738, 674, 201, 202]),
            warrior,
            "only the passives move armor"
        );
    }

    #[test]
    fn a_warrior_needs_two_handed_swords_before_equipping_one() {
        use weapon_subclass::*;

        let human_warrior_kit = [196, 198, 201];
        let new_warrior = spellbook(1, &human_warrior_kit);
        assert!(new_warrior.can_equip(item_class::WEAPON, SWORD_1H));
        assert!(!new_warrior.can_equip(item_class::WEAPON, SWORD_2H));

        let trained = spellbook(1, &[196, 198, 201, 202]);
        assert!(trained.can_equip(item_class::WEAPON, SWORD_2H));
    }

    #[test]
    fn each_weapon_proficiency_spell_opens_only_its_own_subclass() {
        use weapon_subclass::*;

        for (subclass, spell) in [
            (AXE_1H, 196),
            (AXE_2H, 197),
            (BOW, 264),
            (GUN, 266),
            (MACE_1H, 198),
            (MACE_2H, 199),
            (POLEARM, 200),
            (SWORD_1H, 201),
            (SWORD_2H, 202),
            (STAFF, 227),
            (FIST, 15590),
            (DAGGER, 1180),
            (THROWN, 2567),
            (CROSSBOW, 5011),
            (WAND, 5009),
        ] {
            assert!(is_weapon_proficiency_spell(spell));
            let mut expected = vec![subclass, MISC, FISHING_POLE];
            expected.sort_unstable();
            assert_eq!(
                weapon_set(spellbook(1, &[spell])),
                expected,
                "spell {spell}"
            );
        }
        assert!(
            !is_weapon_proficiency_spell(203),
            "Unarmed has no Proficiency effect"
        );
        assert!(!is_weapon_proficiency_spell(750));
    }

    #[test]
    fn an_empty_spellbook_wields_only_misc_weapons_and_fishing_poles() {
        for class in PLAYABLE {
            assert_eq!(
                weapon_set(spellbook(class, &[])),
                vec![weapon_subclass::MISC, weapon_subclass::FISHING_POLE],
                "class {class}"
            );
        }
    }

    #[test]
    fn weapon_proficiency_follows_the_spellbook_not_the_class() {
        assert!(spellbook(8, &[202]).can_equip(item_class::WEAPON, weapon_subclass::SWORD_2H));
        assert!(!spellbook(1, &[]).can_equip(item_class::WEAPON, weapon_subclass::WAND));
    }

    #[test]
    fn weapon_subclasses_without_a_proficiency_spell_fail_closed() {
        let every_spell: Vec<u32> = WEAPON_PROFICIENCY_SPELLS
            .iter()
            .map(|&(_, spell)| spell)
            .collect();
        let master = spellbook(1, &every_spell);
        for subclass in [9u8, 11, 12, 17, 21, 31, 32, 255] {
            assert!(
                !master.can_equip(item_class::WEAPON, subclass),
                "weapon subclass {subclass} has no proficiency spell"
            );
        }
    }

    #[test]
    fn armor_training_never_teaches_a_weapon() {
        for class in PLAYABLE {
            assert_eq!(
                Proficiency::derive(class, true, true).weapon_subclass_mask(),
                Proficiency::derive(class, false, false).weapon_subclass_mask(),
                "class {class}"
            );
        }
    }

    #[test]
    fn the_weapon_wire_mask_agrees_with_the_gate() {
        let warrior = spellbook(1, &[196, 202, 5011]);
        for subclass in 0..u32::BITS as u8 {
            assert_eq!(
                warrior.weapon_subclass_mask() & (1 << subclass) != 0,
                warrior.can_equip(item_class::WEAPON, subclass),
                "weapon subclass {subclass}"
            );
        }
    }
}
