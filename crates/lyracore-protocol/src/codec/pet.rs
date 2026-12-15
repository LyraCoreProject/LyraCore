use super::update_mask::{idx, UpdateMaskValues};
use super::values::build_values_update_raw;
use wow_world_messages::vanilla::{
    PetCommandState, PetEnabled, PetReactState, SMSG_CLEAR_COOLDOWN, SMSG_PET_MODE,
    SMSG_PET_NAME_QUERY_RESPONSE, SMSG_PET_SPELLS, SMSG_PET_UNLEARN_CONFIRM,
};
use wow_world_messages::Guid;

use lyracore_shared::constants::MAX_HUNTER_PET_HAPPINESS;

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
    build_values_update_raw(pet.live_pet_guid, &mask(&owner_fields(pet), None))
}

pub fn build_hunter_pet_identity_values(pet: &HunterPetProtocolView) -> (u16, Vec<u8>) {
    build_values_update_raw(pet.live_pet_guid, &mask(&identity_fields(pet), None))
}

pub fn set_create_charm_identity(
    create: &mut super::update_object::ObjectCreate,
    number: u32,
    timestamp: u32,
) {
    if number != 0 {
        create.fields_mut().set_u32(idx::UNIT_PETNUMBER, number);
    }
    if timestamp != 0 {
        create
            .fields_mut()
            .set_u32(idx::UNIT_PET_NAME_TIMESTAMP, timestamp);
    }
}

pub fn build_summoned_pet_identity(guid: u64, number: u32, timestamp: u32) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields.set_u32(idx::UNIT_PETNUMBER, number);
    fields.set_u32(idx::UNIT_PET_NAME_TIMESTAMP, timestamp);
    build_values_update_raw(guid, &fields)
}

pub fn build_pet_name_timestamp(guid: u64, timestamp: u32) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    fields.set_u32(idx::UNIT_PET_NAME_TIMESTAMP, timestamp);
    build_values_update_raw(guid, &fields)
}

/// The VALUES update of what changed since `before` in the same live pet, as vmangos sends only
/// the fields it changed: the owner's fields, or what every other viewer sees. `None` when no
/// field changed.
pub fn build_hunter_pet_changed_values(
    before: &HunterPetProtocolView,
    pet: &HunterPetProtocolView,
    owner: bool,
) -> Option<(u16, Vec<u8>)> {
    let fields = if owner { owner_fields } else { identity_fields };
    let changed = mask(&fields(pet), Some(&fields(before)));
    (!changed.is_empty()).then(|| build_values_update_raw(pet.live_pet_guid, &changed))
}

/// Each field present in `fields` and, given `before`, holding another value there.
fn mask(fields: &[(u16, u32)], before: Option<&[(u16, u32)]>) -> UpdateMaskValues {
    let mut mask = UpdateMaskValues::new();
    for &(index, value) in fields {
        if before.is_none_or(|before| !before.contains(&(index, value))) {
            mask.set_u32(index, value);
        }
    }
    mask
}

fn owner_fields(pet: &HunterPetProtocolView) -> Vec<(u16, u32)> {
    let mut fields = vec![
        (idx::UNIT_LEVEL, pet.level),
        (idx::UNIT_POWER1 + 4, pet.happiness),
        (idx::UNIT_MAXPOWER1 + 4, MAX_HUNTER_PET_HAPPINESS),
        (idx::UNIT_BYTES_1, u32::from(pet.loyalty_level) << 8),
        (idx::UNIT_PETEXPERIENCE, pet.pet_xp),
        (idx::UNIT_PETNEXTLEVELEXP, pet.next_level_xp),
    ];
    fields.extend(identity_fields(pet));
    fields
}

fn identity_fields(pet: &HunterPetProtocolView) -> Vec<(u16, u32)> {
    vec![
        (idx::UNIT_PETNUMBER, pet.pet_id as u32),
        (idx::UNIT_PET_NAME_TIMESTAMP, pet.name_timestamp),
    ]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PetCooldown {
    pub spell: u32,
    pub category: u16,
    pub spell_ms: u32,
    pub category_ms: u32,
}

/// What SMSG_PET_SPELLS shows of a pet. A button or known spell is `action | state << 24`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PetSpellsView {
    pub pet_guid: u64,
    /// What is left of the charm or possession that gives the bar; zero for a pet.
    pub duration_ms: u32,
    pub react: u8,
    pub command: u8,
    pub buttons: [u32; 10],
    pub spells: Vec<u32>,
    pub cooldowns: Vec<PetCooldown>,
}

pub const SMSG_PET_SPELLS_OPCODE: u16 = 0x0179;

/// The 1.12.1 client reads a byte count and 12-byte cooldowns (benilla-re 1a97971,
/// handler 0x4bd990, systems/ui/petbar.md). Known spells remain packed u32 words.
pub fn build_pet_spells(view: &PetSpellsView) -> (u16, Vec<u8>) {
    build_pet_spells_with_mode(view, true)
}

/// A disabled pet carries the same flags in its initial bar and subsequent mode changes.
pub fn build_pet_spells_with_mode(view: &PetSpellsView, enabled: bool) -> (u16, Vec<u8>) {
    let mode = build_pet_mode(view.pet_guid, view.react, view.command, enabled);
    let mut body = view.pet_guid.to_le_bytes().to_vec();
    body.extend_from_slice(&view.duration_ms.to_le_bytes());
    body.extend_from_slice(&[
        mode.react_state.as_int(),
        mode.command_state.as_int(),
        mode.unknown1,
        mode.pet_enabled.as_int(),
    ]);
    for button in view.buttons {
        body.extend_from_slice(&button.to_le_bytes());
    }
    let spells = &view.spells[..view.spells.len().min(usize::from(u8::MAX))];
    body.push(spells.len() as u8);
    for spell in spells {
        body.extend_from_slice(&spell.to_le_bytes());
    }
    let count = body.len();
    body.push(0);
    for (spell, cd) in view
        .cooldowns
        .iter()
        // Truncating a server-only id would put a different spell on cooldown.
        .filter_map(|cd| Some((u16::try_from(cd.spell).ok()?, cd)))
        .take(usize::from(u8::MAX))
    {
        body[count] += 1;
        body.extend_from_slice(&spell.to_le_bytes());
        body.extend_from_slice(&cd.category.to_le_bytes());
        body.extend_from_slice(&cd.spell_ms.to_le_bytes());
        body.extend_from_slice(&cd.category_ms.to_le_bytes());
    }
    (SMSG_PET_SPELLS_OPCODE, body)
}

/// SMSG_PET_MODE: the pet's react and command states and whether its bar takes orders.
pub fn build_pet_mode(pet_guid: u64, react: u8, command: u8, bar_enabled: bool) -> SMSG_PET_MODE {
    SMSG_PET_MODE {
        guid: Guid::new(pet_guid),
        react_state: PetReactState::try_from(react).unwrap_or(PetReactState::Defensive),
        command_state: PetCommandState::try_from(command).unwrap_or(PetCommandState::Follow),
        unknown1: 0,
        // vmangos sends 0 for an enabled bar and 8 for a disabled one; gtker swaps the names.
        pet_enabled: if bar_enabled {
            PetEnabled::Disabled
        } else {
            PetEnabled::Enabled
        },
    }
}

/// SMSG_PET_UNLEARN_CONFIRM: the pet a pet trainer offers to untrain and the cost in copper.
pub fn build_pet_unlearn_confirm(pet_guid: u64, cost: u32) -> SMSG_PET_UNLEARN_CONFIRM {
    SMSG_PET_UNLEARN_CONFIRM {
        pet: Guid::new(pet_guid),
        talent_reset_cost: cost,
    }
}

/// Pet tab fields visible only to the owner.
#[derive(Clone, Debug, PartialEq)]
pub struct PetSheetView {
    pub pet_guid: u64,
    /// UNIT_TRAINING_POINTS as vmangos `Pet::GetDispTP` writes it.
    pub training_points: u32,
    /// Strength, Agility, Stamina, Intellect and Spirit.
    pub stats: [u32; 5],
    pub armor: u32,
    pub attack_power: i32,
    /// Positive mods in the low half, negative mods in the high half, as vmangos writes them.
    pub attack_power_mods: u32,
    pub attack_power_multiplier: f32,
    /// `None` leaves the swing range the CREATE gave.
    pub damage: Option<(f32, f32)>,
}

pub fn build_pet_sheet_values(pet: &PetSheetView) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    set_pet_sheet(&mut fields, pet);
    build_values_update_raw(pet.pet_guid, &fields)
}

/// The initial owner CREATE includes the saved pet fields alongside its active focus pool.
pub fn apply_hunter_pet_fields(
    create: &mut super::ObjectCreate,
    pet: &HunterPetProtocolView,
    base_health: u32,
    tame_spell: u32,
) {
    let fields = create.fields_mut();
    for (index, value) in owner_fields(pet) {
        fields.set_u32(index, value);
    }
    fields
        .set_u32(idx::UNIT_BASE_HEALTH, base_health)
        .set_u32(idx::UNIT_CREATED_BY_SPELL, tame_spell)
        .set_u32(idx::UNIT_MAXPOWER1 + 1, 1000)
        .set_u32(idx::UNIT_MAXPOWER1 + 3, 100);
}

pub fn apply_pet_sheet(create: &mut super::ObjectCreate, pet: &PetSheetView) {
    set_pet_sheet(create.fields_mut(), pet);
}

fn set_pet_sheet(fields: &mut UpdateMaskValues, pet: &PetSheetView) {
    fields
        .set_u32(idx::UNIT_TRAINING_POINTS, pet.training_points)
        .set_u32(idx::UNIT_RESISTANCES, pet.armor)
        .set_u32(idx::UNIT_ATTACK_POWER, pet.attack_power as u32)
        .set_u32(idx::UNIT_ATTACK_POWER_MODS, pet.attack_power_mods)
        .set_f32(
            idx::UNIT_ATTACK_POWER_MULTIPLIER,
            pet.attack_power_multiplier,
        );
    for (stat, offset) in pet.stats.into_iter().zip(0u16..) {
        fields.set_u32(idx::UNIT_STAT0 + offset, stat);
    }
    if let Some((min, max)) = pet.damage {
        fields
            .set_f32(idx::UNIT_MINDAMAGE, min)
            .set_f32(idx::UNIT_MAXDAMAGE, max);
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
    fn hunter_create_preserves_the_renamed_identity_and_the_taming_spell() {
        let pet = hunter_pet();
        let view = crate::codec::EntityView {
            guid: pet.live_pet_guid,
            entry: pet.creature_entry,
            type_mask: 9,
            health: 40,
            max_health: 50,
            unit_bytes_0: 0x0202_0100,
            power: 76,
            max_power: 100,
            scale_x: 0.7,
            run_speed: 8.,
            ..Default::default()
        };
        let mut create = crate::codec::build_peer_create_object(&view, &[]).unwrap();
        apply_hunter_pet_fields(&mut create, &pet, 42, 13481);
        for (index, value) in [
            (25, 76),
            (27, 166500),
            (30, 1000),
            (32, 100),
            (33, 1050000),
            (139, 0x1234),
            (140, 1700000000),
            (146, 13481),
            (163, 42),
        ] {
            assert_eq!(create.field_value(index), value, "field {index}");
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
            (33, 1_050_000),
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
            1_050_000,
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
    fn a_changed_pet_sends_only_the_fields_it_changed() {
        let before = hunter_pet();
        let renamed = HunterPetProtocolView {
            name: "Bramblefang".into(),
            name_timestamp: 1_700_000_100,
            ..hunter_pet()
        };
        for owner in [true, false] {
            let update =
                sent_raw(&build_hunter_pet_changed_values(&before, &renamed, owner).unwrap());
            assert_eq!(update.guid, renamed.live_pet_guid);
            assert_eq!(
                update.fields.into_iter().collect::<Vec<_>>(),
                [(140, 1_700_000_100)],
                "owner {owner}"
            );
        }
        let fed = HunterPetProtocolView {
            happiness: 200_000,
            ..hunter_pet()
        };
        let update = sent_raw(&build_hunter_pet_changed_values(&before, &fed, true).unwrap());
        assert_eq!(
            update.fields.into_iter().collect::<Vec<_>>(),
            [(27, 200_000)]
        );
        assert!(build_hunter_pet_changed_values(&before, &fed, false).is_none());
        assert!(build_hunter_pet_changed_values(&before, &before, true).is_none());
    }

    #[test]
    fn pet_mode_sends_8_for_a_disabled_bar_and_0_for_an_enabled_one() {
        let disabled = build_pet_mode(0xF130_0000_0000_0007, 1, 0, false);
        assert_eq!(disabled.pet_enabled.as_int(), 8);
        assert_eq!(
            (
                disabled.react_state.as_int(),
                disabled.command_state.as_int()
            ),
            (1, 0)
        );
        assert_eq!(build_pet_mode(7, 1, 1, true).pet_enabled.as_int(), 0);
    }

    #[test]
    fn the_untrain_confirmation_names_the_pet_and_the_cost_in_copper() {
        let confirm = build_pet_unlearn_confirm(0xF130_0000_0000_0007, 5_000);
        assert_eq!(confirm.pet.guid(), 0xF130_0000_0000_0007);
        assert_eq!(confirm.talent_reset_cost, 5_000);
    }

    #[test]
    fn the_pet_sheet_uses_the_unit_stat_armor_attack_power_and_training_point_fields() {
        let sheet = PetSheetView {
            pet_guid: 0xF130_0000_0000_0007,
            training_points: 0xFFFF_FFF5,
            stats: [60, 50, 90, 30, 40],
            armor: 1_000,
            attack_power: 100,
            attack_power_mods: 0xFFE2_0028,
            attack_power_multiplier: 0.25,
            damage: Some((12.5, 15.0)),
        };
        let update = sent_raw(&build_pet_sheet_values(&sheet));
        // Build 5875: TRAINING_POINTS 149, STAT0 150 to 154, armor 155, ATTACK_POWER 165 to 167.
        for (index, value) in [
            (149, 0xFFFF_FFF5),
            (150, 60),
            (151, 50),
            (152, 90),
            (153, 30),
            (154, 40),
            (155, 1_000),
            (165, 100),
            (166, 0xFFE2_0028),
        ] {
            assert_eq!(update.field(index), Some(value), "field {index}");
        }
        assert_eq!(update.float(167), Some(0.25));
        assert_eq!(
            (update.float(134), update.float(135)),
            (Some(12.5), Some(15.0))
        );
        let unchanged = sent_raw(&build_pet_sheet_values(&PetSheetView {
            damage: None,
            ..sheet
        }));
        assert_eq!(unchanged.field(134), None);
    }

    #[test]
    fn pet_spells_carry_the_states_ten_buttons_known_spells_and_cooldowns() {
        let buttons = [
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
        ];
        let (opcode, body) = build_pet_spells(&PetSpellsView {
            pet_guid: 0xF130_0000_0000_0007,
            duration_ms: 0,
            react: 0,
            command: 0,
            buttons,
            spells: vec![0xC100_4365, 0x0100_5136],
            cooldowns: vec![PetCooldown {
                spell: 0x4365,
                spell_ms: 9_500,
                ..Default::default()
            }],
        });
        assert_eq!(opcode, 0x0179);
        // The pet, a zero duration, passive, stay, 0 and enabled.
        let mut expected = 0xF130_0000_0000_0007u64.to_le_bytes().to_vec();
        expected.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        for button in buttons {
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
        assert_eq!(body, expected);
    }

    #[test]
    fn a_pet_bar_carries_a_category_after_the_spell_itself_is_ready() {
        let (_, body) = build_pet_spells(&PetSpellsView {
            pet_guid: 7,
            duration_ms: 0,
            react: 2,
            command: 1,
            buttons: [0; 10],
            spells: Vec::new(),
            cooldowns: vec![PetCooldown {
                spell: 17253,
                category: 17,
                spell_ms: 0,
                category_ms: 1500,
            }],
        });
        assert_eq!(&body[60..62], &17u16.to_le_bytes());
        assert_eq!(&body[62..66], &0u32.to_le_bytes());
        assert_eq!(&body[66..], &1500u32.to_le_bytes());
    }

    #[test]
    fn a_disabled_bar_sets_only_the_mode_byte() {
        let view = PetSpellsView {
            pet_guid: 7,
            duration_ms: 0,
            react: 2,
            command: 1,
            buttons: [0; 10],
            spells: vec![0xC100_4365],
            cooldowns: vec![PetCooldown {
                spell: 0x4365,
                spell_ms: 9_500,
                ..Default::default()
            }],
        };
        let mut expected = build_pet_spells(&view);
        assert_eq!(expected.1[15], 0);
        expected.1[15] = 8;
        assert_eq!(build_pet_spells_with_mode(&view, false), expected);
    }

    fn bar(react: u8, command: u8, duration_ms: u32, cooldowns: Vec<(u32, u32)>) -> Vec<u8> {
        build_pet_spells(&PetSpellsView {
            pet_guid: 7,
            duration_ms,
            react,
            command,
            buttons: [0; 10],
            spells: Vec::new(),
            cooldowns: cooldowns
                .into_iter()
                .map(|(spell, spell_ms)| PetCooldown {
                    spell,
                    spell_ms,
                    ..Default::default()
                })
                .collect(),
        })
        .1
    }

    #[test]
    fn a_charm_bar_carries_what_is_left_of_the_charm() {
        assert_eq!(
            bar(1, 1, 290_000, Vec::new())[8..12],
            290_000u32.to_le_bytes()
        );
    }

    #[test]
    fn an_empty_cooldown_list_ends_the_bar_with_one_zero_byte() {
        let body = bar(1, 1, 0, Vec::new());
        assert_eq!(&body[57..], &[0]);
    }

    #[test]
    fn pet_cooldowns_skip_unrepresentable_ids_without_aliasing_or_misaligning_the_next_spell() {
        let body = bar(1, 1, 0, vec![(0x10001, 4000), (1, 1000), (65535, 2000)]);
        assert_eq!(
            &body[57..],
            &[
                2, 1, 0, 0, 0, 0xe8, 3, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0xd0, 7, 0, 0, 0, 0, 0,
                0,
            ]
        );
    }

    #[test]
    fn the_pet_cooldown_count_caps_the_records_at_255_encodable_spells() {
        let body = bar(1, 1, 0, (1..=256).map(|id| (id, 1000)).collect());
        assert_eq!(body[57], 255);
        assert_eq!(body.len(), 58 + 255 * 12);
        assert_eq!(&body[58 + 254 * 12..][..2], &255u16.to_le_bytes());
    }

    #[test]
    fn an_unknown_react_or_command_code_shows_defensive_and_follow() {
        let body = bar(9, 9, 0, Vec::new());
        assert_eq!(
            body[12..14],
            [
                PetReactState::Defensive.as_int(),
                PetCommandState::Follow.as_int()
            ]
        );
    }

    #[test]
    fn a_failed_pet_cast_names_the_spell_status_two_and_the_cast_result() {
        assert_eq!(
            build_pet_cast_failed(0x4365, 0x38),
            vec![0x65, 0x43, 0, 0, 0x02, 0x38]
        );
    }

    #[test]
    fn a_rename_updates_only_the_name_timestamp_in_the_identity_block() {
        let (_, bytes) = build_pet_name_timestamp(42, 123);
        let updates = crate::codec::values_mask::parse_values_updates(&bytes);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].guid, 42);
        assert_eq!(updates[0].fields, [(140, 123)]);
    }

    #[test]
    fn a_demon_advertises_its_number_and_name_timestamp_without_hunter_stats() {
        let (_, bytes) = build_summoned_pet_identity(42, 0x8000_0007, 123);
        let updates = crate::codec::values_mask::parse_values_updates(&bytes);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].guid, 42);
        assert_eq!(updates[0].fields, [(139, 0x8000_0007), (140, 123)]);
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
