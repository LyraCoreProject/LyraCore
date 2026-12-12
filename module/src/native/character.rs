use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{opcodes::ServerOpcodeMessage, CMSG_CHAR_CREATE};
use lyracore_shared::guild::Script;
use spacetimedb::ReducerContext;

use super::Rollback;
use crate::character::CreateCharacterRefusal;

// vmangos normalizes the game alphabet before comparing consecutive letters.
fn creation_name(raw: &str) -> Result<String, codec::CharCreateOutcome> {
    let mut name = String::with_capacity(raw.len());
    let mut previous = None;
    let mut run = 0;
    for (index, c) in raw.chars().enumerate() {
        let letter = if !Script::Latin.holds(c) && !Script::Cyrillic.holds(c) {
            c
        } else if index != 0 {
            c.to_lowercase().next().unwrap_or(c)
        } else if c == 'ß' {
            'ẞ'
        } else {
            c.to_uppercase().next().unwrap_or(c)
        };
        run = if previous == Some(letter) { run + 1 } else { 1 };
        if run == 3 {
            return Err(codec::CharCreateOutcome::ThreeConsecutive);
        }
        previous = Some(letter);
        name.push(letter);
    }
    Ok(name)
}

pub(super) fn checked_name(raw: &str) -> Result<String, Rollback> {
    creation_name(raw).map_err(|reason| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_CREATE(codec::build_char_create_response(reason)),
            "three consecutive letters in Character name",
        )
    })
}

pub(super) fn create(
    ctx: &ReducerContext,
    account_id: u64,
    request: CMSG_CHAR_CREATE,
) -> Result<ServerOpcodeMessage, Rollback> {
    let name = checked_name(&request.name)?;
    let appearance = crate::character::Appearance {
        gender: request.gender.as_int(),
        skin: request.skin_color,
        face: request.face,
        hair_style: request.hair_style,
        hair_color: request.hair_color,
        facial_hair: request.facial_hair,
    };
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
        CreateCharacterRefusal::AccountFull => codec::CharCreateOutcome::ServerLimit,
        CreateCharacterRefusal::InvalidRaceClass | CreateCharacterRefusal::Refused(_) => {
            codec::CharCreateOutcome::Failed
        }
    }
}

pub(super) fn delete(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
) -> Result<ServerOpcodeMessage, Rollback> {
    crate::character::apply_delete_character(ctx, account_id, guid).map_err(|cause| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_CHAR_DELETE(codec::build_char_delete_response(
                codec::CharDeleteOutcome::Failed,
            )),
            cause,
        )
    })?;
    Ok(ServerOpcodeMessage::SMSG_CHAR_DELETE(
        codec::build_char_delete_response(codec::CharDeleteOutcome::Success),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn every_create_character_refusal_reports_its_smsg_char_create_result() {
        use CreateCharacterRefusal as R;
        for (refusal, code) in [
            (R::NameInUse, 0x31),
            (R::AccountFull, 0x34),
            (R::InvalidRaceClass, 0x2F),
            (R::Refused("GUID_RANGE_EXHAUSTED".into()), 0x2F),
        ] {
            let reply = codec::build_char_create_response(create_outcome(&refusal));
            assert_eq!(reply.result.as_int(), code, "{refusal}");
        }
    }
}
