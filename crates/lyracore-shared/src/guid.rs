// The 1.12.1 client classifies an object guid by its high part, bits 48..63.
pub const ITEM: u64 = 0x4000;
pub const MO_TRANSPORT: u64 = 0x1FC0;
pub const DYNAMIC_OBJECT: u64 = 0xF100;
pub const CORPSE: u64 = 0xF101;
pub const GAMEOBJECT: u64 = 0xF110;
pub const ELEVATOR: u64 = 0xF120;
pub const UNIT: u64 = 0xF130;
pub const PET: u64 = 0xF140;

/// Long sight focuses and ordinary ground areas use the same dynamic object namespace.
pub const SIGHT_FOCUS_TAG: u64 = 1 << 47;

pub const LOW_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

// Bit 47 keeps pool-point guids disjoint from imported and standalone GameObjects.
pub const GAMEOBJECT_POOL_TAG: u64 = 1 << 47;

// A creature guid's low part gives 24 bits each to the template entry and the spawn identifier.
pub const CREATURE_COMPONENT_MASK: u32 = 0x00FF_FFFF;

#[must_use]
pub const fn high(guid: u64) -> u64 {
    guid >> 48
}

#[must_use]
pub const fn low(guid: u64) -> u64 {
    guid & LOW_MASK
}

/// `low` must fit in 48 bits; it is not masked.
#[must_use]
pub const fn compose(high: u64, low: u64) -> u64 {
    (high << 48) | low
}

#[must_use]
pub const fn creature(entry: u32, spawn_id: u32) -> u64 {
    compose(
        UNIT,
        (((entry & CREATURE_COMPONENT_MASK) as u64) << 24)
            | (spawn_id & CREATURE_COMPONENT_MASK) as u64,
    )
}

#[must_use]
pub const fn creature_spawn_id(guid: u64) -> u32 {
    (guid & CREATURE_COMPONENT_MASK as u64) as u32
}

#[must_use]
pub const fn creature_entry(guid: u64) -> u32 {
    ((guid >> 24) & CREATURE_COMPONENT_MASK as u64) as u32
}

// Bit 47 keeps a Character's pet disjoint from a creature's pet, whose low part is a creature guid
// with an entry below 2^23.
pub const CHARACTER_PET_TAG: u64 = 1 << 47;

/// Initial Character pet key. Later world entries use a fresh Shard serial.
#[must_use]
pub const fn character_pet(owner_guid: u64) -> u64 {
    compose(PET, CHARACTER_PET_TAG | low(owner_guid))
}

/// The guid a Character's live pet had before it took HIGHGUID_PET.
#[must_use]
pub const fn legacy_character_pet(owner_guid: u64) -> u64 {
    compose(UNIT, low(owner_guid))
}

#[must_use]
pub const fn is_creature(guid: u64) -> bool {
    high(guid) == UNIT
}

/// A creature or a pet.
#[must_use]
pub const fn is_unit(guid: u64) -> bool {
    matches!(high(guid), UNIT | PET)
}

#[must_use]
pub const fn is_gameobject(guid: u64) -> bool {
    high(guid) == GAMEOBJECT
}

const IMPORTED_POINT_BAND: u64 = 1 << 40;

/// Imported pool points reserve bit 40 above the database spawn ID.
/// Locally allocated pool members have no database spawn ID.
#[must_use]
pub const fn imported_gameobject_point_id(db_guid: u32) -> u64 {
    IMPORTED_POINT_BAND | db_guid as u64
}

#[must_use]
pub fn imported_gameobject_spawn_id(point: u64) -> Option<u32> {
    u32::try_from(point ^ IMPORTED_POINT_BAND)
        .ok()
        .filter(|id| *id != 0)
}

/// The guid of an open-world GameObject pool point's object; bit 46 marks Instance copies.
#[must_use]
pub const fn gameobject_pool_point(point_id: u64) -> u64 {
    let point = point_id & ((GAMEOBJECT_POOL_TAG >> 1) - 1);
    compose(GAMEOBJECT, GAMEOBJECT_POOL_TAG | point)
}

#[must_use]
pub const fn is_item(guid: u64) -> bool {
    high(guid) == ITEM
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_creature_guid_packs_entry_and_spawn_under_the_unit_high_part() {
        assert_eq!(creature(620, 1), 0xF130_0002_6C00_0001);
        assert_eq!(creature_spawn_id(creature(620, 1)), 1);
        assert_eq!(creature_entry(creature(620, 1)), 620);
        assert!(is_creature(creature(620, 1)));
    }

    #[test]
    fn a_characters_pet_is_a_pet_apart_from_every_creatures_pet() {
        let pet = character_pet(u64::from(u32::MAX));
        assert_eq!(high(pet), PET);
        assert!(is_unit(pet) && !is_creature(pet));
        assert_eq!(pet & u64::from(u32::MAX), u64::from(u32::MAX));
        // The highest entry below the tag, at the highest spawn identifier.
        assert_ne!(pet, compose(PET, low(creature(0x7F_FFFF, u32::MAX))));
        assert_eq!(legacy_character_pet(7), compose(UNIT, 7));
    }
}
