use std::collections::BTreeMap;

use spacetimedb::ReducerContext;

use super::transport::{decode_rows, encode_rows, TableRows};
use crate::mail::{
    attach_guid, game_mail_dynflags, game_mail_item_guid, Mail, MailDynFlags, MailItemGuid,
};
use crate::mail_timer::{game_mail_read_deadline, MailReadDeadline};

const GUIDS: &str = "game_mail_item_guid";
const DEADLINES: &str = "game_mail_read_deadline";
const TABLE: &str = "game_mail_dynflags";

/// Optional Mail state follows the letter across a change of Mail ID.
pub(super) fn export(ctx: &ReducerContext, payload: &mut Vec<TableRows>) -> Result<(), String> {
    let Some(mail) = payload.iter().find(|entry| entry.table == "game_mail") else {
        return Ok(());
    };
    let mut outcome = Ok(());
    let letters = decode_rows::<Mail>(&mail.rows, &mut outcome);
    outcome?;
    let guids: Vec<_> = letters
        .iter()
        .filter_map(|mail| ctx.db.game_mail_item_guid().mail_id().find(mail.id))
        .collect();
    if !guids.is_empty() {
        payload.push(TableRows {
            table: GUIDS.into(),
            rows: encode_rows(guids)?,
        });
    }
    let deadlines: Vec<_> = letters
        .iter()
        .filter_map(|mail| ctx.db.game_mail_read_deadline().mail_id().find(mail.id))
        .collect();
    if !deadlines.is_empty() {
        payload.push(TableRows {
            table: DEADLINES.into(),
            rows: encode_rows(deadlines)?,
        });
    }
    let rows: Vec<MailDynFlags> = letters
        .iter()
        .filter_map(|mail| ctx.db.game_mail_dynflags().mail_id().find(mail.id))
        .collect();
    if !rows.is_empty() {
        payload.push(TableRows {
            table: TABLE.into(),
            rows: encode_rows(rows)?,
        });
    }
    Ok(())
}

/// Restore optional state under each new Mail ID before the regular transfer loop.
pub(super) fn import(ctx: &ReducerContext, payload: &mut Vec<TableRows>) -> Result<(), String> {
    let mut take = |table: &str| {
        payload
            .iter()
            .position(|entry| entry.table == table)
            .map(|index| payload.remove(index).rows)
            .unwrap_or_default()
    };
    let ids = take(GUIDS);
    let flags = take(TABLE);
    let limits = take(DEADLINES);
    if ids.is_empty() && flags.is_empty() && limits.is_empty() {
        return Ok(());
    }
    let mail = payload
        .iter_mut()
        .find(|entry| entry.table == "game_mail")
        .ok_or("Transfer carries Mail state without Mail")?;
    let mut outcome = Ok(());
    let mut guids: BTreeMap<_, _> = decode_rows::<MailItemGuid>(&ids, &mut outcome)
        .into_iter()
        .map(|row| (row.mail_id, row.item_guid))
        .collect();
    let mut dynflags: BTreeMap<u64, _> = decode_rows::<MailDynFlags>(&flags, &mut outcome)
        .into_iter()
        .map(|row| (row.mail_id, row.dynflags.with_crafter(row.crafter_guid)))
        .collect();
    let mut deadlines: BTreeMap<_, _> = decode_rows::<MailReadDeadline>(&limits, &mut outcome)
        .into_iter()
        .map(|row| (row.mail_id, row.expires))
        .collect();
    let letters = decode_rows::<Mail>(&mail.rows, &mut outcome);
    outcome?;
    mail.rows.clear();
    for letter in letters {
        let item_guid = guids.remove(&letter.id).unwrap_or_default();
        let attached = dynflags.remove(&letter.id);
        let deadline = deadlines.remove(&letter.id);
        let received = crate::mail::receive_letter(ctx, letter, attached);
        attach_guid(ctx, received.id, item_guid)?;
        if let Some(expires) = deadline {
            crate::mail_timer::set_deadline(ctx, &received, expires);
        }
    }
    Ok(())
}
