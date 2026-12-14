//! The 1.12.1 GM ticket packets, laid out as vmangos `Server/Packets/GmTicket.cpp`.

use anyhow::{ensure, Context, Result};

use super::{
    push_cstr, SMSG_GMTICKET_CREATE_OPCODE, SMSG_GMTICKET_DELETETICKET_OPCODE,
    SMSG_GMTICKET_GETTICKET_OPCODE, SMSG_GMTICKET_SYSTEMSTATUS_OPCODE,
    SMSG_GMTICKET_UPDATETEXT_OPCODE,
};

/// The longest request body vmangos `WorldSocket` reads, and so the bound on ticket text.
pub const MAX_GMTICKET_BODY: usize = 0x2800 - 4;

const STATUS_HAS_TEXT: u32 = 6;
const STATUS_NO_TICKET: u32 = 10;

#[derive(Debug, PartialEq)]
pub struct GmTicketCreate {
    pub category: u8,
    pub map_id: u32,
    pub position: [f32; 3],
    pub message: String,
}

#[derive(Debug, PartialEq)]
pub struct GmTicketText {
    pub category: u8,
    pub message: String,
}

#[derive(Debug, PartialEq)]
pub struct GmSurvey {
    pub main_survey: u32,
    pub answers: Vec<GmSurveyAnswer>,
    pub comment: String,
}

#[derive(Debug, PartialEq)]
pub struct GmSurveyAnswer {
    pub question_id: u32,
    pub rank: u8,
    pub comment: String,
}

// vmangos reads at most this many answers before the overall comment.
const MAX_SURVEY_ANSWERS: usize = 10;

/// The result of a create, text update or delete request.
#[derive(Clone, Copy, Debug)]
pub enum GmTicketResult {
    Created,
    CreateRefused,
    Updated,
    UpdateRefused,
    Deleted,
}

/// What the ticket window shows of an open or completed ticket. Ages are in days.
#[derive(Debug)]
pub struct GmTicketView<'a> {
    pub message: &'a str,
    pub category: u8,
    pub modified_age: f32,
    pub oldest_ticket_age: f32,
    pub last_change_age: f32,
    pub escalation: u8,
    pub viewed: bool,
}

fn word(body: &mut &[u8]) -> Result<[u8; 4]> {
    let (word, rest) = body
        .split_first_chunk::<4>()
        .context("short GM ticket body")?;
    *body = rest;
    Ok(*word)
}

fn byte(body: &mut &[u8]) -> Result<u8> {
    let (byte, rest) = body.split_first().context("short GM ticket body")?;
    *body = rest;
    Ok(*byte)
}

fn text(body: &mut &[u8]) -> Result<String> {
    let end = body
        .iter()
        .position(|byte| *byte == 0)
        .context("unterminated GM ticket text")?;
    let value = std::str::from_utf8(&body[..end])?.to_owned();
    *body = &body[end + 1..];
    Ok(value)
}

fn bounded(body: &[u8]) -> Result<()> {
    ensure!(body.len() <= MAX_GMTICKET_BODY, "GM ticket body too long");
    Ok(())
}

/// CMSG_GMTICKET_CREATE. A harassment report appends a chat transcript, which vmangos never reads.
pub fn parse_gm_ticket_create(mut body: &[u8]) -> Result<GmTicketCreate> {
    bounded(body)?;
    let category = byte(&mut body)?;
    let map_id = u32::from_le_bytes(word(&mut body)?);
    let mut position = [0.0; 3];
    for axis in &mut position {
        *axis = f32::from_le_bytes(word(&mut body)?);
    }
    let message = text(&mut body)?;
    text(&mut body)?;
    Ok(GmTicketCreate {
        category,
        map_id,
        position,
        message,
    })
}

/// CMSG_GMTICKET_UPDATETEXT.
pub fn parse_gm_ticket_text(mut body: &[u8]) -> Result<GmTicketText> {
    bounded(body)?;
    let category = byte(&mut body)?;
    let message = text(&mut body)?;
    Ok(GmTicketText { category, message })
}

/// CMSG_GMSURVEY_SUBMIT. A zero question id ends the answers.
pub fn parse_gm_survey(mut body: &[u8]) -> Result<GmSurvey> {
    bounded(body)?;
    let main_survey = u32::from_le_bytes(word(&mut body)?);
    let mut answers = Vec::new();
    for _ in 0..MAX_SURVEY_ANSWERS {
        let question_id = u32::from_le_bytes(word(&mut body)?);
        if question_id == 0 {
            break;
        }
        answers.push(GmSurveyAnswer {
            question_id,
            rank: byte(&mut body)?,
            comment: text(&mut body)?,
        });
    }
    let comment = text(&mut body)?;
    Ok(GmSurvey {
        main_survey,
        answers,
        comment,
    })
}

pub fn build_gm_ticket_result(result: GmTicketResult) -> (u16, Vec<u8>) {
    let (opcode, code) = match result {
        GmTicketResult::Created => (SMSG_GMTICKET_CREATE_OPCODE, 2u32),
        GmTicketResult::CreateRefused => (SMSG_GMTICKET_CREATE_OPCODE, 3),
        GmTicketResult::Updated => (SMSG_GMTICKET_UPDATETEXT_OPCODE, 4),
        GmTicketResult::UpdateRefused => (SMSG_GMTICKET_UPDATETEXT_OPCODE, 5),
        GmTicketResult::Deleted => (SMSG_GMTICKET_DELETETICKET_OPCODE, 9),
    };
    (opcode, code.to_le_bytes().to_vec())
}

pub fn build_gm_ticket_system_status(enabled: bool) -> (u16, Vec<u8>) {
    (
        SMSG_GMTICKET_SYSTEMSTATUS_OPCODE,
        u32::from(enabled).to_le_bytes().to_vec(),
    )
}

/// SMSG_GMTICKET_GETTICKET. A message holds no NUL byte.
pub fn build_gm_ticket(ticket: Option<GmTicketView<'_>>) -> (u16, Vec<u8>) {
    let Some(ticket) = ticket else {
        return (
            SMSG_GMTICKET_GETTICKET_OPCODE,
            STATUS_NO_TICKET.to_le_bytes().to_vec(),
        );
    };
    let mut body = STATUS_HAS_TEXT.to_le_bytes().to_vec();
    push_cstr(&mut body, ticket.message);
    body.push(ticket.category);
    for age in [
        ticket.modified_age,
        ticket.oldest_ticket_age,
        ticket.last_change_age,
    ] {
        body.extend_from_slice(&age.to_le_bytes());
    }
    body.extend_from_slice(&[ticket.escalation.min(2), u8::from(ticket.viewed)]);
    (SMSG_GMTICKET_GETTICKET_OPCODE, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_create_request_carries_the_category_place_and_text() {
        let mut body = vec![4, 1, 0, 0, 0];
        for axis in [1.5f32, -2.0, 3.25] {
            body.extend_from_slice(&axis.to_le_bytes());
        }
        body.extend_from_slice(b"My sword is gone\0\0");
        let expected = GmTicketCreate {
            category: 4,
            map_id: 1,
            position: [1.5, -2.0, 3.25],
            message: "My sword is gone".into(),
        };
        assert_eq!(parse_gm_ticket_create(&body).unwrap(), expected);

        body.extend_from_slice(&[0xff; 12]);
        assert_eq!(parse_gm_ticket_create(&body).unwrap(), expected);
    }

    #[test]
    fn a_survey_carries_its_answers_up_to_the_zero_question() {
        let mut body = 7u32.to_le_bytes().to_vec();
        body.extend_from_slice(&3u32.to_le_bytes());
        body.extend_from_slice(b"\x04quick\0");
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(b"thanks\0");
        let survey = parse_gm_survey(&body).unwrap();
        assert_eq!(
            survey,
            GmSurvey {
                main_survey: 7,
                answers: vec![GmSurveyAnswer {
                    question_id: 3,
                    rank: 4,
                    comment: "quick".into(),
                }],
                comment: "thanks".into(),
            }
        );
        for length in 0..body.len() {
            assert!(parse_gm_survey(&body[..length]).is_err(), "{length}");
        }
    }

    #[test]
    fn a_short_or_unterminated_request_is_refused() {
        let mut body = vec![0; 17];
        body.extend_from_slice(b"text\0\0");
        for length in 0..body.len() {
            assert!(parse_gm_ticket_create(&body[..length]).is_err(), "{length}");
        }
        assert!(parse_gm_ticket_text(&[]).is_err());
        assert!(parse_gm_ticket_text(b"\x01open").is_err());
        assert!(parse_gm_ticket_text(b"\x01\xff\0").is_err());
    }

    #[test]
    fn ticket_text_stops_at_the_longest_request_vmangos_reads() {
        let mut body = vec![b'a'; 10_236];
        body[0] = 1;
        body[10_235] = 0;
        assert_eq!(parse_gm_ticket_text(&body).unwrap().message.len(), 10_234);
        body[10_235] = b'a';
        body.push(0);
        assert!(parse_gm_ticket_text(&body).is_err());
    }

    #[test]
    fn each_result_is_one_little_endian_word_under_its_opcode() {
        for (result, opcode, code) in [
            (GmTicketResult::Created, 0x0206, 2),
            (GmTicketResult::CreateRefused, 0x0206, 3),
            (GmTicketResult::Updated, 0x0208, 4),
            (GmTicketResult::UpdateRefused, 0x0208, 5),
            (GmTicketResult::Deleted, 0x0218, 9),
        ] {
            assert_eq!(
                build_gm_ticket_result(result),
                (opcode, vec![code, 0, 0, 0]),
                "{result:?}"
            );
        }
    }

    #[test]
    fn the_system_status_says_whether_tickets_are_taken() {
        assert_eq!(
            build_gm_ticket_system_status(true),
            (0x021B, vec![1, 0, 0, 0])
        );
        assert_eq!(
            build_gm_ticket_system_status(false),
            (0x021B, vec![0, 0, 0, 0])
        );
    }

    #[test]
    fn no_ticket_is_the_status_word_alone() {
        assert_eq!(build_gm_ticket(None), (0x0212, vec![10, 0, 0, 0]));
    }

    #[test]
    fn a_ticket_carries_its_text_category_ages_and_flags() {
        let (opcode, body) = build_gm_ticket(Some(GmTicketView {
            message: "Hi",
            category: 7,
            modified_age: 1.0,
            oldest_ticket_age: 2.0,
            last_change_age: 0.5,
            escalation: 3,
            viewed: true,
        }));
        assert_eq!(opcode, 0x0212);
        assert_eq!(
            body,
            [
                &[6, 0, 0, 0][..],
                b"Hi\0",
                &[7],
                &[0x00, 0x00, 0x80, 0x3f],
                &[0x00, 0x00, 0x00, 0x40],
                &[0x00, 0x00, 0x00, 0x3f],
                &[2, 1],
            ]
            .concat()
        );
    }
}
