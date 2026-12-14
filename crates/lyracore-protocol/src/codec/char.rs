use anyhow::{anyhow, Result};
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{
    Area, Character, CharacterFlags, CharacterGear, Class, CreatureFamily, Gender, Level,
    LogoutResult, LogoutSpeed, Map, Race, UnitStandState, Vector3d, WorldResult,
    SMSG_CHARACTER_LOGIN_FAILED, SMSG_CHAR_CREATE, SMSG_CHAR_DELETE, SMSG_CHAR_ENUM,
    SMSG_CHAR_RENAME, SMSG_INSPECT, SMSG_LOGOUT_RESPONSE, SMSG_NAME_QUERY_RESPONSE,
    SMSG_PLAYED_TIME, SMSG_STANDSTATE_UPDATE,
};
use wow_world_messages::Guid;

#[derive(Clone, Copy, Debug, Default)]
pub struct SelectionPet {
    pub display_id: u32,
    pub level: u8,
    pub family: u8,
}

#[derive(Clone, Debug, Default)]
pub struct CharacterView {
    pub guid: u64,
    pub name: String,
    pub rename_required: bool,
    pub race: u8,
    pub class: u8,
    pub gender: u8,
    pub skin: u8,
    pub face: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
    pub level: u8,
    pub map_id: u32,
    pub zone_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub current_pet: Option<SelectionPet>,
    pub equipment: [CharacterGear; 19],
    /// Whole seconds excluding the current World Session.
    pub played_total_secs: u32,
    /// Unix-epoch microseconds; zero means offline.
    pub session_start_micros: u64,
    pub guild_id: u32,
    /// CHARACTER_FLAG_HIDE_HELM and CHARACTER_FLAG_HIDE_CLOAK, the same bits as PLAYER_FLAGS.
    pub hide_equipment_flags: u32,
    /// Whether the Character has held an Honor Rank.
    pub has_honor_rank: bool,
    /// Saved at logout, as vmangos `Player::UpdateCharacterFlags` reads them.
    pub resting: bool,
    pub ghost: bool,
    pub pvp_flagged: bool,
    pub pvp_desired: bool,
}

// vmangos `CharacterFlags`; gtker's type does not name them all.
const CHARACTER_FLAG_RESTING: u32 = 0x2;
const CHARACTER_FLAG_PVP_ENABLED: u32 = 0x40;
const CHARACTER_FLAG_HAS_PVP_RANK: u32 = 0x200;
const CHARACTER_FLAG_RENAME: u32 = 0x4000;
const CHARACTER_FLAG_GHOST: u32 = 0x2000;
const CHARACTER_FLAG_PVP_DESIRED: u32 = 0x1_0000;

fn character_flags(c: &CharacterView) -> CharacterFlags {
    let marks = [
        (c.resting, CHARACTER_FLAG_RESTING),
        (c.pvp_flagged, CHARACTER_FLAG_PVP_ENABLED),
        (c.has_honor_rank, CHARACTER_FLAG_HAS_PVP_RANK),
        (c.rename_required, CHARACTER_FLAG_RENAME),
        (c.ghost, CHARACTER_FLAG_GHOST),
        (c.pvp_desired, CHARACTER_FLAG_PVP_DESIRED),
    ];
    let hidden = c.hide_equipment_flags & (CharacterFlags::HIDE_HELM | CharacterFlags::HIDE_CLOAK);
    CharacterFlags::new(
        marks
            .into_iter()
            .filter(|(set, _)| *set)
            .fold(hidden, |flags, (_, flag)| flags | flag),
    )
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Appearance {
    pub skin: u8,
    pub face: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharCreateOutcome {
    InvalidAppearance,
    NoName,
    TooShort,
    TooLong,
    MixedLanguages,
    Profane,
    Reserved,
    ThreeConsecutive,
    Success,
    NameInUse,
    ServerLimit,
    Disabled,
    PvpTeamsViolation,
    Failed,
}

pub fn build_char_create_response(outcome: CharCreateOutcome) -> SMSG_CHAR_CREATE {
    SMSG_CHAR_CREATE {
        result: match outcome {
            CharCreateOutcome::InvalidAppearance => WorldResult::CharCreateFailed,
            CharCreateOutcome::NoName => WorldResult::CharNameNoName,
            CharCreateOutcome::TooShort => WorldResult::CharNameTooShort,
            CharCreateOutcome::TooLong => WorldResult::CharNameTooLong,
            CharCreateOutcome::Profane => WorldResult::CharNameProfane,
            CharCreateOutcome::Reserved => WorldResult::CharNameReserved,
            CharCreateOutcome::MixedLanguages => WorldResult::CharNameMixedLanguages,
            CharCreateOutcome::ThreeConsecutive => WorldResult::CharNameThreeConsecutive,
            CharCreateOutcome::Success => WorldResult::CharCreateSuccess,
            CharCreateOutcome::NameInUse => WorldResult::CharCreateNameInUse,
            CharCreateOutcome::Disabled => WorldResult::CharCreateDisabled,
            CharCreateOutcome::PvpTeamsViolation => WorldResult::CharCreatePvpTeamsViolation,
            CharCreateOutcome::ServerLimit => WorldResult::CharCreateServerLimit,
            CharCreateOutcome::Failed => WorldResult::CharCreateError,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharDeleteOutcome {
    Success,
    Failed,
}

pub fn build_char_delete_response(outcome: CharDeleteOutcome) -> SMSG_CHAR_DELETE {
    SMSG_CHAR_DELETE {
        result: match outcome {
            CharDeleteOutcome::Success => WorldResult::CharDeleteSuccess,
            CharDeleteOutcome::Failed => WorldResult::CharDeleteFailed,
        },
    }
}

pub fn build_char_enum(chars: &[CharacterView]) -> Result<SMSG_CHAR_ENUM> {
    build_char_enum_by_creation(chars, |_| 0)
}

pub fn build_char_enum_by_creation(
    chars: &[CharacterView],
    created: impl Fn(u64) -> i64,
) -> Result<SMSG_CHAR_ENUM> {
    let mut ordered: Vec<&CharacterView> = chars.iter().collect();
    ordered.sort_by_cached_key(|c| (created(c.guid), c.guid));
    // HandleCharEnumOpcode limits the query to the ten slots the client accepts.
    ordered.truncate(10);
    let mut characters = Vec::with_capacity(ordered.len());
    for c in ordered {
        let class = Class::try_from(c.class).map_err(|_| anyhow!("invalid class {}", c.class))?;
        let pet = c
            .current_pet
            .filter(|_| !c.ghost && matches!(class, Class::Hunter | Class::Warlock))
            .unwrap_or_default();
        characters.push(Character {
            guid: Guid::new(c.guid),
            name: c.name.clone(),
            race: Race::try_from(c.race).map_err(|_| anyhow!("invalid race {}", c.race))?,
            class,
            gender: Gender::try_from(c.gender)
                .map_err(|_| anyhow!("invalid gender {}", c.gender))?,
            skin: c.skin,
            face: c.face,
            hair_style: c.hair_style,
            hair_color: c.hair_color,
            facial_hair: c.facial_hair,
            level: Level::new(c.level),
            area: Area::try_from(c.zone_id).unwrap_or_default(),
            map: Map::try_from(c.map_id).map_err(|_| anyhow!("invalid map {}", c.map_id))?,
            position: Vector3d {
                x: c.x,
                y: c.y,
                z: c.z,
            },
            guild_id: c.guild_id,
            flags: character_flags(c),
            first_login: c.played_total_secs == 0,
            pet_display_id: pet.display_id,
            pet_level: Level::new(pet.level),
            pet_family: CreatureFamily::try_from(pet.family).unwrap_or_default(),
            equipment: c.equipment,
        });
    }
    Ok(SMSG_CHAR_ENUM { characters })
}

pub fn build_name_query_response(
    guid: u64,
    name: String,
    race: u8,
    gender: u8,
    class: u8,
) -> Result<SMSG_NAME_QUERY_RESPONSE> {
    Ok(SMSG_NAME_QUERY_RESPONSE {
        guid: Guid::new(guid),
        character_name: name,
        realm_name: String::new(),
        race: Race::try_from(race).map_err(|_| anyhow!("invalid race {race}"))?,
        gender: Gender::try_from(gender).map_err(|_| anyhow!("invalid gender {gender}"))?,
        class: Class::try_from(class).map_err(|_| anyhow!("invalid class {class}"))?,
    })
}

/// The client renders inspection from the target's existing visible-item fields.
pub fn build_inspect_response(target_guid: u64) -> SMSG_INSPECT {
    SMSG_INSPECT {
        guid: Guid::new(target_guid),
    }
}

/// What vmangos `Player::CombatStop` and `LogoutPlayer` send as a Character leaves the world.
pub fn logout_sequence() -> Vec<ServerOpcodeMessage> {
    vec![
        ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
        ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
        ServerOpcodeMessage::SMSG_LOGOUT_COMPLETE,
    ]
}

/// A logout that starts: `instant` leaves at once, otherwise after the countdown.
pub fn logout_accepted(instant: bool) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_LOGOUT_RESPONSE(SMSG_LOGOUT_RESPONSE {
        result: LogoutResult::Success,
        speed: if instant {
            LogoutSpeed::Instant
        } else {
            LogoutSpeed::Delayed
        },
    })
}

pub fn logout_denied_airborne() -> SMSG_LOGOUT_RESPONSE {
    SMSG_LOGOUT_RESPONSE {
        result: LogoutResult::FailureJumpingOrFalling,
        speed: LogoutSpeed::Delayed,
    }
}

pub fn logout_denied_in_combat() -> SMSG_LOGOUT_RESPONSE {
    SMSG_LOGOUT_RESPONSE {
        result: LogoutResult::FailureInCombat,
        speed: LogoutSpeed::Delayed,
    }
}

pub fn build_char_rename_response(
    guid: u64,
    result: Result<String, CharCreateOutcome>,
) -> SMSG_CHAR_RENAME {
    use CharCreateOutcome as Outcome;
    use SMSG_CHAR_RENAME as Reply;
    match result {
        Ok(new_name) => Reply::ResponseSuccess {
            character: Guid::new(guid),
            new_name,
        },
        Err(Outcome::NoName) => Reply::CharNameNoName,
        Err(Outcome::TooShort) => Reply::CharNameTooShort,
        Err(Outcome::TooLong) => Reply::CharNameTooLong,
        Err(Outcome::Profane) => Reply::CharNameProfane,
        Err(Outcome::Reserved) => Reply::CharNameReserved,
        Err(Outcome::MixedLanguages) => Reply::CharNameMixedLanguages,
        Err(Outcome::ThreeConsecutive) => Reply::CharNameThreeConsecutive,
        // vmangos uses the same error for a taken name and a failed ownership or flag check.
        Err(_) => Reply::CharCreateError,
    }
}

pub fn build_character_login_failed() -> SMSG_CHARACTER_LOGIN_FAILED {
    SMSG_CHARACTER_LOGIN_FAILED {
        result: WorldResult::ResponseFailure,
    }
}

/// ChrRaces.dbc CinematicSequenceID (column 16), build 5875.
pub fn opening_cinematic(race: u8) -> Option<u32> {
    match race {
        1 => Some(81),  // Human
        2 => Some(21),  // Orc
        3 => Some(41),  // Dwarf
        4 => Some(61),  // Night Elf
        5 => Some(2),   // Undead
        6 => Some(141), // Tauren
        7 => Some(101), // Gnome
        8 => Some(121), // Troll
        _ => None,
    }
}

pub fn build_trigger_cinematic(sequence: u32) -> (u16, Vec<u8>) {
    (0x00fa, sequence.to_le_bytes().to_vec())
}

const DEFAULT_WORLD_STATES: &[(u32, i32)] = &[
    (0x07AE, 1),
    (0x0532, 1),
    (0x0531, 0),
    (0x052E, 0),
    (0x06F9, 0),
    (0x06F3, 0),
    (0x06F1, 0),
    (0x06EE, 0),
    (0x06ED, 0),
    (0x0571, 0),
    (0x0570, 0),
    (0x0567, 1),
    (0x0566, 1),
    (0x0550, 1),
    (0x0544, 0),
    (0x0536, 0),
    (0x0535, 1),
    (0x03C6, 0),
    (0x03C4, 0),
    (0x03C2, 0),
    (0x07A8, 0),
    (0x07A3, 9999),
    (0x0574, 0),
    (0x0573, 0),
    (0x0572, 0),
    (0x056F, 0),
    (0x056E, 0),
    (0x056D, 0),
    (0x056C, 0),
    (0x056B, 0),
    (0x056A, 1),
    (0x0569, 1),
    (0x0568, 1),
    (0x0565, 0),
    (0x0564, 0),
    (0x0563, 0),
    (0x0562, 0),
    (0x0561, 0),
    (0x0560, 0),
    (0x055F, 0),
    (0x055E, 0),
    (0x055D, 0),
    (0x055C, 0),
    (0x055B, 0),
    (0x055A, 0),
    (0x0559, 0),
    (0x0558, 0),
    (0x0557, 0),
    (0x0556, 0),
    (0x0555, 0),
    (0x0554, 1),
    (0x0553, 1),
    (0x0552, 1),
    (0x0551, 1),
    (0x054F, 0),
    (0x054E, 0),
    (0x054D, 1),
    (0x054C, 0),
    (0x054B, 0),
    (0x0545, 0),
    (0x0543, 1),
    (0x0542, 0),
    (0x0540, 0),
    (0x053F, 0),
    (0x053E, 0),
    (0x053D, 0),
    (0x053C, 0),
    (0x053B, 0),
    (0x053A, 1),
    (0x0539, 0),
    (0x0538, 0),
    (0x0537, 0),
    (0x0534, 0),
    (0x0533, 0),
    (0x0530, 0),
    (0x052F, 0),
    (0x052D, 1),
    (0x0516, 1),
    (0x0515, 0),
    (0x03B6, 0),
    (0x0745, 2),
    (0x0736, 1),
    (0x0735, 1),
    (0x0734, 1),
    (0x0733, 1),
    (0x0732, 1),
    (0x0702, 0),
    (0x0701, 0),
    (0x0700, 0),
    (0x06FE, 0),
    (0x06FD, 0),
    (0x06FC, 0),
    (0x06FB, 0),
    (0x06F8, 0),
    (0x06F7, 0),
    (0x06F6, 0),
    (0x06F4, 2000),
    (0x06F2, 0),
    (0x06F0, 0),
    (0x06EF, 0),
    (0x06EC, 0),
    (0x06EA, 0),
    (0x06E9, 0),
    (0x06E8, 0),
    (0x06E7, 0),
    (0x0518, 0),
    (0x0517, 0),
    (0x0703, 0),
    (0x0000, 0),
];

/// u32 map, u32 zone, u16 count, then id/value pairs.
pub fn build_init_world_states(map_id: u32, zone_id: u32) -> (u16, Vec<u8>) {
    build_init_world_states_with(map_id, zone_id, &[])
}

/// As `build_init_world_states`, with the zone's own states after the default ones.
pub fn build_init_world_states_with(
    map_id: u32,
    zone_id: u32,
    zone_states: &[(u32, i32)],
) -> (u16, Vec<u8>) {
    build_initial_world_states(map_id, zone_id, &[], zone_states)
}

/// Player::SendInitWorldStates puts invasion states before the defaults and zone and
/// War Effort states after them.
pub fn build_initial_world_states(
    map_id: u32,
    zone_id: u32,
    invasion: &[(u32, i32)],
    zone_states: &[(u32, i32)],
) -> (u16, Vec<u8>) {
    let count = invasion.len() + DEFAULT_WORLD_STATES.len() + zone_states.len();
    let mut body = Vec::with_capacity(10 + count * 8);
    body.extend_from_slice(&map_id.to_le_bytes());
    body.extend_from_slice(&zone_id.to_le_bytes());
    body.extend_from_slice(&(count as u16).to_le_bytes());
    for &(id, value) in invasion
        .iter()
        .chain(DEFAULT_WORLD_STATES)
        .chain(zone_states)
    {
        body.extend_from_slice(&id.to_le_bytes());
        body.extend_from_slice(&value.to_le_bytes());
    }
    (0x02c2, body)
}

pub fn build_stand_state_update(state: UnitStandState) -> SMSG_STANDSTATE_UPDATE {
    SMSG_STANDSTATE_UPDATE { state }
}

/// `Some` when byte 0 of UNIT_FIELD_BYTES_1, the stand state, changed.
pub fn stand_state_changed(
    old_unit_bytes_1: u32,
    new_unit_bytes_1: u32,
) -> Option<SMSG_STANDSTATE_UPDATE> {
    let state = (new_unit_bytes_1 & 0xFF) as u8;
    if state == (old_unit_bytes_1 & 0xFF) as u8 {
        return None;
    }
    UnitStandState::try_from(state)
        .ok()
        .map(build_stand_state_update)
}

/// An offshore bind can have area zero, outside the client's named areas.
pub fn build_bind_point_update(position: [f32; 3], map_id: u32, area_id: u32) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(20);
    for coordinate in position {
        body.extend_from_slice(&coordinate.to_le_bytes());
    }
    body.extend_from_slice(&map_id.to_le_bytes());
    body.extend_from_slice(&area_id.to_le_bytes());
    (0x0155, body)
}

pub fn build_player_bound(binder_guid: u64, area_id: u32) -> (u16, Vec<u8>) {
    let mut body = binder_guid.to_le_bytes().to_vec();
    body.extend_from_slice(&area_id.to_le_bytes());
    (0x0158, body)
}

pub fn build_played_time(total_secs: u32, level_start_secs: u32) -> SMSG_PLAYED_TIME {
    SMSG_PLAYED_TIME {
        total_played_time: total_secs,
        level_played_time: total_secs.saturating_sub(level_start_secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wow_world_messages::vanilla::{Class, Gender, Race, SMSG_CHAR_ENUM};

    use wow_world_messages::vanilla::ServerMessage;

    /// `[size:u16 BE][opcode:u16 LE][body]`, the plaintext frame the World Session writes.
    fn typed_frame(message: &impl ServerMessage) -> Vec<u8> {
        let mut framed = Vec::new();
        message.write_unencrypted_server(&mut framed).unwrap();
        framed
    }

    fn raw_frame((opcode, body): (u16, Vec<u8>)) -> Vec<u8> {
        let mut framed = u16::try_from(body.len() + 2)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        framed.extend_from_slice(&opcode.to_le_bytes());
        framed.extend(body);
        framed
    }

    #[test]
    fn rename_only_sends_the_guid_and_name_on_success() {
        use CharCreateOutcome as Reason;
        for (reason, code) in [
            (Reason::Failed, 0x2f),
            (Reason::NameInUse, 0x2f),
            (Reason::NoName, 0x45),
            (Reason::TooShort, 0x46),
            (Reason::TooLong, 0x47),
            (Reason::MixedLanguages, 0x49),
            (Reason::Profane, 0x4a),
            (Reason::Reserved, 0x4b),
            (Reason::ThreeConsecutive, 0x4e),
        ] {
            assert_eq!(
                typed_frame(&build_char_rename_response(42, Err(reason))),
                [0, 3, 0xc8, 2, code]
            );
        }
        assert_eq!(
            typed_frame(&build_char_rename_response(42, Ok("Ada".into()))),
            [0, 15, 0xc8, 2, 0, 42, 0, 0, 0, 0, 0, 0, 0, b'A', b'd', b'a', 0]
        );
    }

    #[test]
    fn login_failure_is_response_failure() {
        assert_eq!(
            typed_frame(&build_character_login_failed()),
            [0x00, 0x03, 0x41, 0x00, 0x01]
        );
    }

    #[test]
    fn empty_account_data_is_the_section_and_a_zero_size() {
        assert_eq!(
            raw_frame(crate::codec::build_account_data(7, &[]).unwrap()),
            [0x00, 0x0a, 0x0c, 0x02, 7, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(crate::codec::build_account_data(8, &[]), None);
    }

    #[test]
    fn each_playable_race_has_its_opening_cinematic() {
        let ids: Vec<_> = (1..=8).map(opening_cinematic).collect();
        assert_eq!(ids, [81, 21, 41, 61, 2, 141, 101, 121].map(Some).to_vec());
        assert_eq!(opening_cinematic(0), None);
        assert_eq!(opening_cinematic(9), None);
        assert_eq!(
            raw_frame(build_trigger_cinematic(141)),
            [0x00, 0x06, 0xfa, 0x00, 141, 0, 0, 0]
        );
    }

    #[test]
    fn init_world_states_sends_the_defaults_in_every_zone() {
        let (opcode, body) = build_init_world_states(0, 12);
        assert_eq!(opcode, 0x02c2);
        assert_eq!(body.len(), 10 + 109 * 8);
        assert_eq!(&body[..10], &[0, 0, 0, 0, 12, 0, 0, 0, 109, 0]);
        let states = body[10..]
            .chunks_exact(8)
            .map(|pair| {
                (
                    u32::from_le_bytes(pair[..4].try_into().unwrap()),
                    i32::from_le_bytes(pair[4..].try_into().unwrap()),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(&states[..3], &[(0x07AE, 1), (0x0532, 1), (0x0531, 0)]);
        assert_eq!(states.last(), Some(&(0, 0)));
        let (_, other_zone) = build_init_world_states(1, 14);
        assert_eq!(&other_zone[..8], &[1, 0, 0, 0, 14, 0, 0, 0]);
        assert_eq!(&other_zone[8..], &body[8..]);
    }

    #[test]
    fn invasion_precedes_defaults_and_transport_follows_zone_states() {
        let (_, plain) = build_init_world_states(489, 3277);
        let (_, body) =
            build_initial_world_states(489, 3277, &[(2260, 1)], &[(1581, 2), (2113, 5)]);
        assert_eq!(body[8..10], [112, 0]);
        assert_eq!(body[10..18], [0xd4, 8, 0, 0, 1, 0, 0, 0]);
        assert_eq!(body[18..plain.len() + 8], plain[10..]);
        assert_eq!(
            body[plain.len() + 8..],
            [0x2d, 6, 0, 0, 2, 0, 0, 0, 0x41, 8, 0, 0, 5, 0, 0, 0]
        );
    }

    #[test]
    fn a_zones_own_world_states_follow_the_default_ones() {
        let (_, plain) = build_init_world_states(489, 3277);
        let (_, body) = build_init_world_states_with(489, 3277, &[(1581, 2), (1545, -1)]);
        assert_eq!(body[8..10], [111, 0]);
        assert_eq!(body[10..plain.len()], plain[10..]);
        assert_eq!(
            body[plain.len()..],
            [0x2D, 0x06, 0, 0, 2, 0, 0, 0, 0x09, 0x06, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]
        );
    }

    #[test]
    fn stand_state_update_is_the_state_byte() {
        assert_eq!(
            typed_frame(&build_stand_state_update(UnitStandState::Sit)),
            [0x00, 0x03, 0x9d, 0x02, 0x01]
        );
    }

    #[test]
    fn only_a_changed_stand_byte_tells_the_character() {
        let ghost = 0x0100_0000;
        assert_eq!(
            stand_state_changed(ghost | 1, ghost),
            Some(build_stand_state_update(UnitStandState::Stand))
        );
        assert_eq!(
            stand_state_changed(0, 3),
            Some(build_stand_state_update(UnitStandState::Sleep))
        );
        assert_eq!(stand_state_changed(1, ghost | 1), None);
    }

    #[test]
    fn bind_point_update_keeps_the_position_map_and_zero_area() {
        assert_eq!(
            raw_frame(build_bind_point_update([1.0, -2.0, 0.5], 1, 0)),
            [
                0, 22, 0x55, 1, 0, 0, 0x80, 0x3f, 0, 0, 0, 0xc0, 0, 0, 0, 0x3f, 1, 0, 0, 0, 0, 0,
                0, 0,
            ]
        );
    }

    #[test]
    fn player_bound_is_the_innkeeper_guid_then_the_area() {
        assert_eq!(
            raw_frame(build_player_bound(0xF130_0000_0000_1234, 87)),
            [0x00, 0x0e, 0x58, 0x01, 0x34, 0x12, 0, 0, 0, 0, 0x30, 0xf1, 87, 0, 0, 0]
        );
    }

    #[test]
    fn char_create_response_maps_every_outcome() {
        assert_eq!(
            build_char_create_response(CharCreateOutcome::Success).result,
            WorldResult::CharCreateSuccess
        );
        assert_eq!(
            build_char_create_response(CharCreateOutcome::NameInUse).result,
            WorldResult::CharCreateNameInUse
        );
        assert_eq!(
            build_char_create_response(CharCreateOutcome::ServerLimit).result,
            WorldResult::CharCreateServerLimit
        );
        assert_eq!(
            build_char_create_response(CharCreateOutcome::Failed).result,
            WorldResult::CharCreateError
        );
    }

    #[test]
    fn char_delete_response_maps_both_outcomes() {
        assert_eq!(
            build_char_delete_response(CharDeleteOutcome::Success).result,
            WorldResult::CharDeleteSuccess
        );
        assert_eq!(
            build_char_delete_response(CharDeleteOutcome::Failed).result,
            WorldResult::CharDeleteFailed
        );
    }

    #[test]
    fn logout_sequence_stops_combat_then_completes() {
        assert!(matches!(
            logout_sequence()[..],
            [
                ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
                ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
                ServerOpcodeMessage::SMSG_LOGOUT_COMPLETE,
            ]
        ));
    }

    #[test]
    fn logout_denied_in_combat_carries_the_failure_result() {
        let msg = logout_denied_in_combat();
        assert_eq!(msg.result, LogoutResult::FailureInCombat);
    }

    #[test]
    fn level_played_time_counts_from_the_start_of_the_level() {
        let msg = build_played_time(3600, 3000);
        assert_eq!(msg.total_played_time, 3600);
        assert_eq!(msg.level_played_time, 600);
    }

    #[test]
    fn name_query_response_maps_seeded_warrior() {
        let c = CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            gender: 0,
            ..Default::default()
        };
        let r =
            build_name_query_response(c.guid, c.name.clone(), c.race, c.gender, c.class).unwrap();
        assert_eq!(r.guid.guid(), 1);
        assert_eq!(r.character_name, "Tester");
        assert!(r.realm_name.is_empty());
        assert_eq!(r.race, Race::Human);
        assert_eq!(r.class, Class::Warrior);
        assert_eq!(r.gender, Gender::Male);
    }

    #[test]
    fn char_enum_maps_seeded_warrior() {
        let view = CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            gender: 0,
            level: 1,
            map_id: 0,
            zone_id: 12,
            ..Default::default()
        };
        let msg = build_char_enum(&[view]).unwrap();
        assert_eq!(msg.characters.len(), 1);
        assert_eq!(msg.characters[0].name, "Tester");
        assert_eq!(msg.characters[0].guid.guid(), 1);
    }

    #[test]
    fn char_enum_sends_a_hidden_helm_and_cloak_in_the_character_flags() {
        let view = |hide_equipment_flags| CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            level: 1,
            hide_equipment_flags,
            ..Default::default()
        };
        let flags = |hide_equipment_flags| {
            build_char_enum(&[view(hide_equipment_flags)])
                .unwrap()
                .characters[0]
                .flags
        };
        assert!(flags(0).is_empty());
        assert!(flags(0x400).is_hide_helm() && !flags(0x400).is_hide_cloak());
        assert!(flags(0x800).is_hide_cloak() && !flags(0x800).is_hide_helm());
        assert!(
            flags(0xFFFF_FFFF) == CharacterFlags::new(0xC00),
            "no other PLAYER_FLAGS bit reaches the Character list"
        );
    }

    #[test]
    fn char_enum_marks_a_character_that_has_held_an_honor_rank() {
        let view = CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            level: 1,
            has_honor_rank: true,
            ..Default::default()
        };
        let flags = build_char_enum(&[view]).unwrap().characters[0].flags;
        assert_eq!(flags.as_int(), 0x200);
    }

    #[test]
    fn char_enum_preserves_rename_alongside_other_flags() {
        let view = CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            level: 1,
            rename_required: true,
            ghost: true,
            ..Default::default()
        };
        assert_eq!(
            build_char_enum(&[view]).unwrap().characters[0]
                .flags
                .as_int(),
            0x6000
        );
    }

    #[test]
    fn char_enum_marks_a_resting_ghost_with_its_pvp_state() {
        let view = CharacterView {
            guid: 1,
            name: "Tester".into(),
            race: 1,
            class: 1,
            level: 1,
            resting: true,
            ghost: true,
            pvp_flagged: true,
            pvp_desired: true,
            ..Default::default()
        };
        let flags = build_char_enum(&[view]).unwrap().characters[0].flags;
        assert_eq!(flags.as_int(), 0x1_2042);
    }

    #[test]
    fn char_enum_shows_current_pets_only_for_non_ghost_hunters_and_warlocks() {
        let pet = SelectionPet {
            display_id: 123,
            level: 17,
            family: 1,
        };
        let preview = |class, ghost, current_pet| {
            let view = CharacterView {
                race: 2,
                class,
                ghost,
                current_pet,
                ..Default::default()
            };
            let msg = build_char_enum(&[view]).unwrap();
            let c = &msg.characters[0];
            (
                c.pet_display_id,
                c.pet_level.as_int(),
                c.pet_family.as_int(),
            )
        };
        for class in [3, 9] {
            assert_eq!(preview(class, false, Some(pet)), (123, 17, 1));
            assert_eq!(preview(class, true, Some(pet)), (0, 0, 0));
            assert_eq!(preview(class, false, None), (0, 0, 0));
        }
        assert_eq!(preview(1, false, Some(pet)), (0, 0, 0));
    }

    #[test]
    fn char_enum_limits_rows_after_sorting_and_marks_zero_played_time() {
        let views = (1..=11)
            .rev()
            .map(|guid| CharacterView {
                guid,
                race: 1,
                class: 1,
                played_total_secs: guid as u32 - 1,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let rows = build_char_enum(&views).unwrap().characters;
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[9].guid.guid(), 10);
        assert!(rows[0].first_login);
        assert!(!rows[1].first_login);
    }

    #[test]
    fn character_selection_uses_creation_time_then_guid() {
        let views = [30, 20, 10].map(|guid| CharacterView {
            guid,
            race: 1,
            class: 1,
            ..Default::default()
        });
        let ordered =
            build_char_enum_by_creation(&views, |guid| if guid == 30 { 1 } else { 2 }).unwrap();
        assert_eq!(
            ordered
                .characters
                .iter()
                .map(|c| c.guid.guid())
                .collect::<Vec<_>>(),
            [30, 10, 20]
        );
    }

    #[test]
    fn char_enum_orders_the_characters_by_ascending_guid() {
        let view = |guid: u64| CharacterView {
            guid,
            name: format!("Tester{guid}"),
            race: 1,
            class: 1,
            level: 1,
            ..Default::default()
        };
        let guids = |msg: &SMSG_CHAR_ENUM| -> Vec<u64> {
            msg.characters.iter().map(|c| c.guid.guid()).collect()
        };

        assert_eq!(
            guids(&build_char_enum(&[view(30), view(10), view(20)]).unwrap()),
            vec![10, 20, 30]
        );
        assert_eq!(
            guids(&build_char_enum(&[view(10), view(20), view(30)]).unwrap()),
            vec![10, 20, 30]
        );
    }
}
