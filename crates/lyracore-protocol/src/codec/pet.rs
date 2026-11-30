use std::time::Duration;

use super::update_mask::{idx, UpdateMaskValues};
use super::values::build_values_update_raw;
use wow_world_messages::vanilla::{
    PetCommandState, PetEnabled, PetReactState, PetSpellCooldown, SMSG_PET_SPELLS_action_bars,
    SMSG_CLEAR_COOLDOWN, SMSG_PET_NAME_QUERY_RESPONSE, SMSG_PET_SPELLS,
};
use wow_world_messages::Guid;

const MAX_HAPPINESS: u32 = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunterPetProtocolView {
    pub pet_id: u64,
    pub owner_guid: u64,
    pub live_pet_guid: u64,
    pub creature_entry: u32,
    pub name: String,
    pub name_timestamp: u32,
    pub level: u32,
    pub pet_xp: u32,
    pub next_level_xp: u32,
    pub happiness: u32,
    pub loyalty_level: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PetNameView {
    pub pet_number: u32,
    pub name: String,
    pub name_timestamp: u32,
}

/// Loyalty uses UNIT_FIELD_BYTES_1 byte 1; happiness uses the hidden POWER5 pair.
pub fn build_hunter_pet_values(pet: &HunterPetProtocolView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields
        .set_u32(idx::UNIT_LEVEL, pet.level)
        .set_u32(idx::UNIT_POWER1 + 4, pet.happiness)
        .set_u32(idx::UNIT_MAXPOWER1 + 4, MAX_HAPPINESS)
        .set_u32(idx::UNIT_BYTES_1, u32::from(pet.loyalty_level) << 8)
        .set_u32(idx::UNIT_PETEXPERIENCE, pet.pet_xp)
        .set_u32(idx::UNIT_PETNEXTLEVELEXP, pet.next_level_xp);
    set_pet_identity(&mut fields, pet);
    build_values_update_raw(pet.live_pet_guid, &fields)
}

pub fn build_hunter_pet_identity_values(pet: &HunterPetProtocolView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    set_pet_identity(&mut fields, pet);
    build_values_update_raw(pet.live_pet_guid, &fields)
}

fn set_pet_identity(fields: &mut UpdateMaskValues, pet: &HunterPetProtocolView) {
    fields
        .set_u32(idx::UNIT_PETNUMBER, pet.pet_id as u32)
        .set_u32(idx::UNIT_PET_NAME_TIMESTAMP, pet.name_timestamp);
}

/// What SMSG_PET_SPELLS shows of a pet. A button or known spell is `action | state << 24`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PetSpellsView {
    pub pet_guid: u64,
    pub react: u8,
    pub command: u8,
    pub buttons: [u32; 10],
    pub spells: Vec<u32>,
    /// `(spell, milliseconds left)` of each running cooldown; an id above 65,535 is not sent.
    pub cooldowns: Vec<(u32, u32)>,
}

pub fn build_pet_spells(view: &PetSpellsView) -> SMSG_PET_SPELLS {
    SMSG_PET_SPELLS {
        pet: Guid::new(view.pet_guid),
        action_bars: Some(SMSG_PET_SPELLS_action_bars {
            duration: 0,
            react: PetReactState::try_from(view.react).unwrap_or(PetReactState::Defensive),
            command: PetCommandState::try_from(view.command).unwrap_or(PetCommandState::Follow),
            unknown: 0,
            // vmangos sends 0 for an enabled bar and 8 for a disabled one; gtker swaps the names.
            pet_enabled: PetEnabled::Disabled,
            action_bars: view.buttons,
            spells: view.spells.clone(),
            // The 1.12 cooldown entry holds a u16 spell id; pet_commands.toml has the vmangos layout.
            cooldowns: view
                .cooldowns
                .iter()
                .filter_map(|&(spell, left_ms)| {
                    Some(PetSpellCooldown {
                        spell: u16::try_from(spell).ok()?,
                        spell_category: 0,
                        cooldown: Duration::from_millis(left_ms.into()),
                        category_cooldown: Duration::ZERO,
                    })
                })
                .collect(),
        }),
    }
}

pub fn build_pet_spells_clear() -> SMSG_PET_SPELLS {
    SMSG_PET_SPELLS {
        pet: Guid::new(0),
        action_bars: None,
    }
}

/// SMSG_PET_CAST_FAILED: the spell, status 2 (failed) and a 1.12.1 SpellCastResult.
pub fn build_pet_cast_failed(spell_id: u32, result: u8) -> Vec<u8> {
    let mut body = spell_id.to_le_bytes().to_vec();
    body.extend_from_slice(&[0x02, result]);
    body
}

pub fn build_clear_cooldown(spell_id: u32, caster_guid: u64) -> SMSG_CLEAR_COOLDOWN {
    SMSG_CLEAR_COOLDOWN {
        id: spell_id,
        target: Guid::new(caster_guid),
    }
}

pub fn build_pet_name_query_response(pet: &PetNameView) -> SMSG_PET_NAME_QUERY_RESPONSE {
    SMSG_PET_NAME_QUERY_RESPONSE {
        pet_number: pet.pet_number,
        name: pet.name.clone(),
        pet_name_timestamp: pet.name_timestamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_fixtures::sent_raw;
    use wow_world_messages::vanilla::ServerMessage;

    fn hunter_pet() -> HunterPetProtocolView {
        HunterPetProtocolView {
            pet_id: 0x1234,
            owner_guid: 7,
            live_pet_guid: 0xF130_0000_0000_0007,
            creature_entry: 3098,
            name: "Mottled Boar".into(),
            name_timestamp: 1_700_000_000,
            level: 8,
            pet_xp: 321,
            next_level_xp: 4_500,
            happiness: 166_500,
            loyalty_level: 2,
        }
    }

    #[test]
    fn hunter_identity_uses_the_vanilla_pet_descriptor_slots() {
        let values = build_hunter_pet_values(&hunter_pet());
        let update = sent_raw(&values);
        // Build 5875: LEVEL 34, POWER5 27, MAXPOWER5 33, BYTES_1 138, PETNUMBER 139 to 142.
        for (index, value) in [
            (34, 8),
            (27, 166_500),
            (33, 1_000_000),
            (138, 0x0000_0200),
            (139, 0x1234),
            (140, 1_700_000_000),
            (141, 321),
            (142, 4_500),
        ] {
            assert_eq!(update.field(index), Some(value), "field {index}");
        }
        let bytes = values.1;
        let mut tail = vec![
            5, 0x00, 0x00, 0x00, 0x08, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x7c, 0x00, 0x00,
        ];
        for value in [
            166_500u32,
            1_000_000,
            8,
            0x0000_0200,
            0x1234,
            1_700_000_000,
            321,
            4_500,
        ] {
            tail.extend_from_slice(&value.to_le_bytes());
        }
        assert!(bytes.ends_with(&tail), "unexpected Hunter pet VALUES tail");
    }

    #[test]
    fn pet_spells_carry_the_states_ten_buttons_known_spells_and_cooldowns() {
        let message = build_pet_spells(&PetSpellsView {
            pet_guid: 0xF130_0000_0000_0007,
            react: 0,
            command: 0,
            buttons: [
                0x0700_0002,
                0x0700_0001,
                0x0700_0000,
                0xC100_4365,
                0x8100_0000,
                0x8100_0000,
                0x8100_0000,
                0x0600_0002,
                0x0600_0001,
                0x0600_0000,
            ],
            spells: vec![0xC100_4365, 0x0100_5136],
            cooldowns: vec![(0x4365, 9_500)],
        });
        let mut bytes = Vec::new();
        message.write_unencrypted_server(&mut bytes).unwrap();
        // Size and opcode 0x0179, then the pet, a zero duration, passive, stay, 0 and enabled.
        let mut expected = vec![0x00, 0x50, 0x79, 0x01];
        expected.extend_from_slice(&0xF130_0000_0000_0007u64.to_le_bytes());
        expected.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        for button in [
            0x0700_0002u32,
            0x0700_0001,
            0x0700_0000,
            0xC100_4365,
            0x8100_0000,
            0x8100_0000,
            0x8100_0000,
            0x0600_0002,
            0x0600_0001,
            0x0600_0000,
        ] {
            expected.extend_from_slice(&button.to_le_bytes());
        }
        expected.push(2);
        expected.extend_from_slice(&0xC100_4365u32.to_le_bytes());
        expected.extend_from_slice(&0x0100_5136u32.to_le_bytes());
        expected.push(1);
        expected.extend_from_slice(&0x4365u16.to_le_bytes());
        expected.extend_from_slice(&0u16.to_le_bytes());
        expected.extend_from_slice(&9_500u32.to_le_bytes());
        expected.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(bytes, expected);
    }

    #[test]
    fn a_cooldown_whose_spell_id_does_not_fit_sixteen_bits_is_left_out() {
        let message = build_pet_spells(&PetSpellsView {
            pet_guid: 7,
            react: 1,
            command: 1,
            buttons: [0; 10],
            spells: Vec::new(),
            cooldowns: vec![(5_150_001, 4_000), (65_535, 2_000), (65_536, 1_000)],
        });
        let cooldowns = message.action_bars.unwrap().cooldowns;
        assert_eq!(cooldowns.len(), 1, "5,150,001 would read as spell 38,193");
        assert_eq!(cooldowns[0].spell, 65_535);
    }

    #[test]
    fn an_unknown_react_or_command_code_shows_defensive_and_follow() {
        let message = build_pet_spells(&PetSpellsView {
            pet_guid: 7,
            react: 9,
            command: 9,
            buttons: [0; 10],
            spells: Vec::new(),
            cooldowns: Vec::new(),
        });
        let bars = message.action_bars.unwrap();
        assert_eq!(bars.react, PetReactState::Defensive);
        assert_eq!(bars.command, PetCommandState::Follow);
    }

    #[test]
    fn a_failed_pet_cast_names_the_spell_status_two_and_the_cast_result() {
        assert_eq!(
            build_pet_cast_failed(0x4365, 0x38),
            vec![0x65, 0x43, 0, 0, 0x02, 0x38]
        );
    }

    #[test]
    fn public_pet_identity_has_only_number_and_name_timestamp() {
        let (_, bytes) = build_hunter_pet_identity_values(&hunter_pet());
        let mut tail = vec![
            5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x18, 0, 0,
        ];
        tail.extend_from_slice(&0x1234u32.to_le_bytes());
        tail.extend_from_slice(&1_700_000_000u32.to_le_bytes());
        assert!(bytes.ends_with(&tail));
    }

    #[test]
    fn pet_name_response_preserves_number_name_and_timestamp() {
        let msg = build_pet_name_query_response(&PetNameView {
            pet_number: 0x1234,
            name: "Mottled Boar".into(),
            name_timestamp: 99,
        });
        assert_eq!(msg.pet_number, 0x1234);
        assert_eq!(msg.name, "Mottled Boar");
        assert_eq!(msg.pet_name_timestamp, 99);

        let mut bytes = Vec::new();
        msg.write_unencrypted_server(&mut bytes).unwrap();
        assert_eq!(
            bytes,
            vec![
                0x00, 0x17, 0x53, 0x00, 0x34, 0x12, 0x00, 0x00, b'M', b'o', b't', b't', b'l', b'e',
                b'd', b' ', b'B', b'o', b'a', b'r', 0x00, 99, 0, 0, 0,
            ]
        );
    }
}
