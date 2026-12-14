use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{opcodes::ServerOpcodeMessage, CMSG_CHAR_CREATE};
use lyracore_shared::guild::Script;
use spacetimedb::ReducerContext;

use super::{name_policy, Rollback};
use crate::character::{Appearance, CreateCharacterRefusal};
use crate::game_character;

// ObjectMgr.cpp normalizePlayerName, before lookup or reporting a missing player.
pub(super) fn player_name(name: &str) -> Option<String> {
    if name.is_empty() || name.chars().count() > 15 {
        return None;
    }
    let mut normalized = String::with_capacity(name.len());
    for (index, letter) in name.chars().enumerate() {
        if !Script::Latin.holds(letter) && !Script::Cyrillic.holds(letter) {
            normalized.push(letter);
        } else if index != 0 {
            normalized.extend(letter.to_lowercase());
        } else if letter == 'ß' {
            normalized.push('ẞ');
        } else {
            normalized.extend(letter.to_uppercase());
        }
    }
    Some(normalized)
}

// In build 5875 each available face covers every skin, and each hairstyle covers
// every hair color. After Player::ValidateAppearance's facial hair exceptions,
// every style in CharacterFacialHairStyles covers every allowed hair color too.
// Counts below exclude CharSections rows with SECTION_FLAG_UNAVAILABLE.
fn valid_appearance(race: u8, a: Appearance) -> bool {
    let (skins, faces, styles, colors, facial_styles) = match (race, a.gender) {
        (1, 0) => (10, 12, 12, 10, 9),
        (1, 1) => (10, 15, 19, 10, 7),
        (2, 0) => (9, 9, 7, 8, 11),
        (2, 1) => (9, 9, 8, 8, 7),
        (3, 0) => (9, 10, 11, 10, 11),
        (3, 1) => (9, 10, 14, 10, 6),
        (4, 0) => (9, 9, 7, 8, 6),
        (4, 1) => (9, 9, 7, 8, 10),
        (5, 0) => (6, 10, 10, 10, 17),
        (5, 1) => (6, 10, 10, 10, 8),
        (6, 0) => (19, 5, 8, 3, 7),
        (6, 1) => (11, 4, 7, 3, 5),
        (7, 0) => (5, 7, 7, 9, 8),
        (7, 1) => (5, 7, 7, 9, 7),
        (8, 0) => (6, 5, 6, 10, 11),
        (8, 1) => (6, 6, 5, 10, 6),
        _ => return false,
    };
    a.skin < skins
        && a.face < faces
        && a.hair_style < styles
        && a.hair_color < colors
        && a.facial_hair < facial_styles
}

pub(super) fn validate_creation(
    ctx: &ReducerContext,
    account_id: u64,
    request: &CMSG_CHAR_CREATE,
) -> Result<(String, Appearance), Rollback> {
    validate_request(request, |name| check_new_name(ctx, account_id, name))
}

fn check_new_name(
    ctx: &ReducerContext,
    account_id: u64,
    name: &str,
) -> Result<(), codec::CharCreateOutcome> {
    name_policy::check(
        ctx,
        name,
        name_policy::Usage::Create,
        crate::auth::gm_level(ctx, account_id),
    )
}

fn checked_name(
    raw: &str,
    check: impl FnOnce(&str) -> Result<(), codec::CharCreateOutcome>,
) -> Result<String, codec::CharCreateOutcome> {
    let name = player_name(raw).ok_or(codec::CharCreateOutcome::NoName)?;
    check(&name)?;
    Ok(name)
}

fn validate_request(
    request: &CMSG_CHAR_CREATE,
    check: impl FnOnce(&str) -> Result<(), codec::CharCreateOutcome>,
) -> Result<(String, Appearance), Rollback> {
    let appearance = Appearance {
        gender: request.gender.as_int(),
        skin: request.skin_color,
        face: request.face,
        hair_style: request.hair_style,
        hair_color: request.hair_color,
        facial_hair: request.facial_hair,
    };
    let result = if valid_appearance(request.race.as_int(), appearance) {
        checked_name(&request.name, check)
    } else {
        Err(codec::CharCreateOutcome::InvalidAppearance)
    };
    result.map(|name| (name, appearance)).map_err(|reason| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_CREATE(codec::build_char_create_response(reason)),
            format!("Character creation refused: {reason:?}"),
        )
    })
}

pub(super) fn create(
    ctx: &ReducerContext,
    account_id: u64,
    request: CMSG_CHAR_CREATE,
) -> Result<ServerOpcodeMessage, Rollback> {
    let (name, appearance) = validate_creation(ctx, account_id, &request)?;
    crate::character::insert_new_character(
        ctx,
        account_id,
        name,
        request.race.as_int(),
        request.class.as_int(),
        appearance,
    )
    .map_err(|refusal| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_CREATE(codec::build_char_create_response(
                create_outcome(&refusal),
            )),
            refusal,
        )
    })?;
    Ok(ServerOpcodeMessage::SMSG_CHAR_CREATE(
        codec::build_char_create_response(codec::CharCreateOutcome::Success),
    ))
}

pub(super) fn create_outcome(refusal: &CreateCharacterRefusal) -> codec::CharCreateOutcome {
    match refusal {
        CreateCharacterRefusal::NameInUse => codec::CharCreateOutcome::NameInUse,
        CreateCharacterRefusal::FactionDisabled => codec::CharCreateOutcome::Disabled,
        CreateCharacterRefusal::OppositeTeam => codec::CharCreateOutcome::PvpTeamsViolation,
        CreateCharacterRefusal::AccountFull => codec::CharCreateOutcome::ServerLimit,
        CreateCharacterRefusal::InvalidRaceClass | CreateCharacterRefusal::Refused(_) => {
            codec::CharCreateOutcome::Failed
        }
    }
}

pub(super) fn validate_rename(
    ctx: &ReducerContext,
    account_id: u64,
    raw: &str,
) -> Result<String, codec::CharCreateOutcome> {
    checked_name(raw, |name| check_new_name(ctx, account_id, name))
}

pub(super) fn rename(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
    raw: &str,
) -> ServerOpcodeMessage {
    let result = validate_rename(ctx, account_id, raw).and_then(|name| {
        // Only a request relayed by the Realm has a replacement reservation.
        if (crate::peer::role(ctx).is_some() && crate::peer::realm_shard(ctx) != Some(ctx.sender()))
            || crate::transfer::is_in_transit(ctx, guid)
        {
            return Err(codec::CharCreateOutcome::Failed);
        }
        let mut character = crate::helpers::character_by_guid(ctx, guid)
            .filter(|c| c.account_id == account_id && c.rename_required && !c.online)
            .ok_or(codec::CharCreateOutcome::Failed)?;
        if crate::character::name_in_use(ctx, &name) {
            return Err(codec::CharCreateOutcome::NameInUse);
        }
        character.name.clone_from(&name);
        character.rename_required = false;
        ctx.db.game_character().guid().update(character);
        use crate::character::game_local_character_name;
        use spacetimedb::Table;
        let names = ctx.db.game_local_character_name();
        let mut row =
            names
                .character_guid()
                .find(guid)
                .unwrap_or(crate::character::LocalCharacterName {
                    character_guid: guid,
                    folded: String::new(),
                    created_micros: 0,
                    needs_gm_review: false,
                });
        row.renamed(&name);
        names.character_guid().delete(guid);
        names.insert(row);
        if let Some(mut member) = crate::guild::member(ctx, guid) {
            member.name.clone_from(&name);
            member.update(ctx);
        }
        Ok(name)
    });
    ServerOpcodeMessage::SMSG_CHAR_RENAME(Box::new(codec::build_char_rename_response(guid, result)))
}

pub(super) fn delete(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
) -> Result<ServerOpcodeMessage, Rollback> {
    crate::character::apply_delete_character(ctx, account_id, guid).map_err(deletion_refusal)?;
    Ok(ServerOpcodeMessage::SMSG_CHAR_DELETE(
        codec::build_char_delete_response(codec::CharDeleteOutcome::Success),
    ))
}

fn deletion_refusal(cause: String) -> Rollback {
    match cause.as_str() {
        crate::character::NO_SUCH_CHAR | crate::character::NOT_OWNER => Rollback::silent(cause),
        _ => Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_DELETE(codec::build_char_delete_response(
                codec::CharDeleteOutcome::Failed,
            )),
            cause,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletion_is_silent_for_missing_and_unowned_characters_but_refuses_leaders() {
        for cause in ["NO_SUCH_CHAR", "NOT_OWNER"] {
            assert!(matches!(
                deletion_refusal(cause.into()),
                Rollback::Refusal { replies, .. } if replies.is_empty()
            ));
        }
        assert!(matches!(
            deletion_refusal("Guild Leader cannot delete their Character".into()),
            Rollback::Refusal { replies, .. }
                if replies.len() == 1
                    && replies[0].opcode == codec::SMSG_CHAR_DELETE_OPCODE
                    && replies[0].body == [0x3a]
        ));
    }

    fn creation_name(raw: &str) -> Result<String, codec::CharCreateOutcome> {
        checked_name(raw, |name| {
            name_policy::PlayerNamePolicy::default().check(
                name,
                name_policy::Usage::Create,
                0,
                |_| false,
            )
        })
    }

    #[test]
    fn creation_reports_pattern_failures_after_normalizing() {
        use lyracore_protocol::messages::vanilla::Race;
        let request = CMSG_CHAR_CREATE {
            name: "kEEper".into(),
            race: Race::Human,
            ..Default::default()
        };
        for (reason, code) in [
            (codec::CharCreateOutcome::Profane, 0x4a),
            (codec::CharCreateOutcome::Reserved, 0x4b),
        ] {
            let Err(Rollback::Refusal { replies, .. }) = validate_request(&request, |name| {
                assert_eq!(name, "Keeper");
                Err(reason)
            }) else {
                panic!("expected a name refusal")
            };
            assert_eq!(replies[0].body, [code]);
        }
    }

    #[test]
    fn creation_normalizes_before_checking_for_repeated_letters() {
        assert_eq!(creation_name("nAtIvE").unwrap(), "Native");
        assert_eq!(creation_name("éLOÏSE").unwrap(), "Éloïse");
        assert_eq!(creation_name("ёЖИК").unwrap(), "Ёжик");
        assert_eq!(creation_name("ßAẞ").unwrap(), "ẞaß");
        assert_eq!(creation_name("aAA").unwrap(), "Aaa");
        assert_eq!(
            creation_name("BaAa"),
            Err(codec::CharCreateOutcome::ThreeConsecutive)
        );
    }

    #[test]
    fn creation_checks_length_before_repetition_and_script() {
        for (raw, code) in [
            ("", 0x45),
            ("界", 0x46),
            ("Abcdefghijklm", 0x47),
            ("Abcdefghijklmno", 0x47),
            ("Abcdefghijklmnop", 0x45),
            ("Baaa123456789", 0x47),
            ("Baaa1", 0x4e),
            ("Aя", 0x49),
            ("A1", 0x49),
            ("A B", 0x49),
        ] {
            let reason = creation_name(raw).unwrap_err();
            assert_eq!(
                codec::build_char_create_response(reason).result.as_int(),
                code,
                "{raw}"
            );
        }
        for name in ["東京", "Éléonore", "Ёж", "Александрина"] {
            assert_eq!(creation_name(name).unwrap(), name);
        }
    }

    #[test]
    fn appearance_checks_all_sections_and_facial_style_exceptions() {
        let human = Appearance {
            gender: 1,
            skin: 9,
            face: 14,
            hair_style: 18,
            hair_color: 9,
            facial_hair: 6,
        };
        assert!(valid_appearance(1, human));
        for invalid in [
            Appearance { gender: 0, ..human },
            Appearance { skin: 10, ..human },
            Appearance { face: 15, ..human },
            Appearance {
                hair_style: 19,
                ..human
            },
            Appearance {
                hair_color: 10,
                ..human
            },
            Appearance {
                facial_hair: 7,
                ..human
            },
        ] {
            assert!(!valid_appearance(1, invalid));
        }
        // Female Tauren skip the facial hair color lookup but still need a style.
        let tauren = Appearance {
            gender: 1,
            hair_color: 2,
            facial_hair: 4,
            ..Appearance::default()
        };
        assert!(valid_appearance(6, tauren));
        assert!(!valid_appearance(
            6,
            Appearance {
                facial_hair: 5,
                ..tauren
            }
        ));
        assert!(!valid_appearance(
            1,
            Appearance {
                gender: 2,
                ..Appearance::default()
            }
        ));
    }

    #[test]
    fn invalid_appearance_precedes_name_checks_and_returns_create_failed() {
        use lyracore_protocol::messages::vanilla::{Gender, Race};
        let request = CMSG_CHAR_CREATE {
            name: String::new(),
            race: Race::Human,
            gender: Gender::Male,
            face: 12,
            ..Default::default()
        };
        let Err(Rollback::Refusal { replies, .. }) = validate_request(&request, |_| panic!())
        else {
            panic!("expected an appearance refusal");
        };
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].opcode, codec::SMSG_CHAR_CREATE_OPCODE);
        assert_eq!(replies[0].body, [0x30]);
    }

    #[test]
    fn every_create_character_refusal_reports_its_smsg_char_create_result() {
        use CreateCharacterRefusal as R;
        for (refusal, code) in [
            (R::NameInUse, 0x31),
            (R::FactionDisabled, 0x32),
            (R::OppositeTeam, 0x33),
            (R::AccountFull, 0x34),
            (R::InvalidRaceClass, 0x2F),
            (R::Refused("GUID_RANGE_EXHAUSTED".into()), 0x2F),
        ] {
            let reply = codec::build_char_create_response(create_outcome(&refusal));
            assert_eq!(reply.result.as_int(), code, "{refusal}");
        }
    }
}
