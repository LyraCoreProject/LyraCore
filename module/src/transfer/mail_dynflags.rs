use std::collections::BTreeMap;

use spacetimedb::ReducerContext;

use super::transport::{decode_rows, encode_rows, TableRows};
use crate::mail::{game_mail_dynflags, Mail, MailDynFlags};

const TABLE: &str = "game_mail_dynflags";

/// Adds an entry only when a departing Mail has dynflags, as `mail_text` does for Item Text.
pub(super) fn export(ctx: &ReducerContext, payload: &mut Vec<TableRows>) -> Result<(), String> {
    let Some(mail) = payload.iter().find(|entry| entry.table == "game_mail") else {
        return Ok(());
    };
    let mut outcome = Ok(());
    let rows: Vec<MailDynFlags> = decode_rows::<Mail>(&mail.rows, &mut outcome)
        .into_iter()
        .filter_map(|mail| ctx.db.game_mail_dynflags().mail_id().find(mail.id))
        .collect();
    outcome?;
    if !rows.is_empty() {
        payload.push(TableRows {
            table: TABLE.into(),
            rows: encode_rows(rows)?,
        });
    }
    Ok(())
}

/// Mail ids change on arrival, so flagged rows arrive here and not through the `game_mail` arm.
pub(super) fn import(ctx: &ReducerContext, payload: &mut Vec<TableRows>) -> Result<(), String> {
    let Some(index) = payload.iter().position(|entry| entry.table == TABLE) else {
        return Ok(());
    };
    let entry = payload.remove(index);
    let mail = payload
        .iter_mut()
        .find(|entry| entry.table == "game_mail")
        .ok_or("Transfer carries Mail dynflags without Mail")?;
    let mut outcome = Ok(());
    let mut dynflags: BTreeMap<u64, _> = decode_rows::<MailDynFlags>(&entry.rows, &mut outcome)
        .into_iter()
        .map(|row| (row.mail_id, row.dynflags))
        .collect();
    let letters = decode_rows::<Mail>(&mail.rows, &mut outcome);
    outcome?;
    mail.rows.clear();
    for letter in letters {
        let attached = dynflags.remove(&letter.id);
        crate::mail::receive_letter(ctx, letter, attached);
    }
    Ok(())
}
