pub mod taxonomy;

pub use taxonomy::CAST_FLAG_CHANNELED;

/// Creature templates for single guardian spells.
pub const fn companion_entry(spell: u32) -> Option<u32> {
    Some(match spell {
        4052 | 4074 | 8209 => 2675,
        4100 | 10837 | 11802 | 21688 => 7527,
        6918 => 4781,
        8176 => 10656,
        8376 => 6066,
        13049 => 8776,
        13166 => 8836,
        13258 => 8937,
        14642 => 9556,
        15647 | 16502 => 9937,
        16602 => 10718,
        19802 | 19804 | 27602 => 12473,
        _ => return None,
    })
}

/// Effect 74 leaves all four elemental slots intact.
pub const fn unslotted_totem(spell: u32) -> Option<u32> {
    Some(match spell {
        8832 => 6386,
        11086 => 7785,
        12506 => 8510,
        15869 => 10218,
        23034 => 14465,
        23035 => 14466,
        23538 => 14751,
        23539 => 14752,
        _ => return None,
    })
}

// Periodic triggers preserve legacy channel behavior when the header has no flag.
pub fn is_channel_aura(effect_kind: u8, cast_flags: u32) -> bool {
    effect_kind == taxonomy::A_PERIODIC_TRIGGER || cast_flags & CAST_FLAG_CHANNELED != 0
}
