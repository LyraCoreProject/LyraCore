//! What the client keeps for its Account and Character between logins: its saved account data,
//! dismissed tutorial hints, the extra action bars it shows, and the ammunition it chose.

use std::cell::Cell;

use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::{table, ConnectionId, ReducerContext, Table};

use super::Rollback;

/// The client can finish writing preferences after its Character has left the world.
#[table(accessor = game_native_recent_logout)]
pub struct RecentLogout {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub last_guid: u64,
}

crate::outside_table_catalog!(game_native_recent_logout);

pub(super) fn remember_logout(ctx: &ReducerContext, connection_id: ConnectionId, last_guid: u64) {
    ctx.db.game_native_recent_logout().insert(RecentLogout {
        connection_id,
        last_guid,
    });
}

pub(super) fn forget_logout(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_recent_logout()
        .connection_id()
        .delete(connection_id);
}

/// vmangos WorldSession::Update clears recent logout on a STATUS_AUTHED request.
/// Pings and other in-flight world requests leave it intact.
pub(super) fn at_selection(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    account_id: u64,
    opcode: u32,
    body: &[u8],
) {
    const CMSG_GUILD_QUERY: u32 = 0x0054;
    const CMSG_WARDEN_DATA: u32 = 0x02E7;
    match opcode {
        codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE => {
            let Some(last) = ctx
                .db
                .game_native_recent_logout()
                .connection_id()
                .find(connection_id)
            else {
                return;
            };
            if crate::helpers::character_by_guid(ctx, last.last_guid)
                .is_some_and(|character| character.account_id == account_id)
            {
                update_account_data(ctx, last.last_guid, body);
            }
        }
        codec::CMSG_CHAR_CREATE_OPCODE
        | codec::CMSG_CHAR_ENUM_OPCODE
        | codec::CMSG_CHAR_DELETE_OPCODE
        | codec::CMSG_CHAR_RENAME_OPCODE
        | codec::CMSG_PLAYER_LOGIN_OPCODE
        | codec::CMSG_SET_ACTIONBAR_TOGGLES_OPCODE
        | CMSG_GUILD_QUERY
        | CMSG_WARDEN_DATA => forget_logout(ctx, connection_id),
        _ => {}
    }
}

fn update_account_data(ctx: &ReducerContext, guid: u64, body: &[u8]) {
    // vmangos drops a section it cannot read and keeps the World Session.
    if let Some((data_type, data)) = codec::parse_update_account_data(body) {
        crate::account_data::save(ctx, guid, data_type, data);
    }
}

thread_local! {
    /// An ammunition choice waiting for the sheet update it causes: vmangos sends PLAYER_AMMO_ID
    /// and the ranged damage it changes in one update.
    static SHEET_AMMO: Cell<Option<(u64, u32)>> = const { Cell::new(None) };
}

pub(super) fn take_sheet_ammo(guid: u64) -> Option<u32> {
    let (owner, ammo) = SHEET_AMMO.get()?;
    (owner == guid).then(|| {
        SHEET_AMMO.set(None);
        ammo
    })
}

/// The opcodes `receive` answers.
pub(super) fn handles(opcode: u32) -> bool {
    matches!(
        opcode,
        codec::CMSG_TUTORIAL_FLAG_OPCODE
            | codec::CMSG_TUTORIAL_CLEAR_OPCODE
            | codec::CMSG_TUTORIAL_RESET_OPCODE
            | codec::CMSG_SET_ACTIONBAR_TOGGLES_OPCODE
            | codec::CMSG_SET_AMMO_OPCODE
            | codec::CMSG_REQUEST_ACCOUNT_DATA_OPCODE
            | codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE
    )
}

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u32,
    body: &[u8],
) -> Result<(), Rollback> {
    match opcode {
        codec::CMSG_TUTORIAL_FLAG_OPCODE => {
            let flag = u32::from_le_bytes(body.try_into().map_err(|_| "invalid tutorial flag")?);
            let account = super::available_character(ctx, guid)?.account_id;
            crate::tutorial::dismiss(ctx, account, flag);
        }
        codec::CMSG_TUTORIAL_CLEAR_OPCODE | codec::CMSG_TUTORIAL_RESET_OPCODE => {
            if !body.is_empty() {
                return Err("invalid tutorial request".into());
            }
            let account = super::available_character(ctx, guid)?.account_id;
            if opcode == codec::CMSG_TUTORIAL_CLEAR_OPCODE {
                crate::tutorial::dismiss_all(ctx, account);
            } else {
                crate::tutorial::reset(ctx, account);
            }
        }
        codec::CMSG_SET_ACTIONBAR_TOGGLES_OPCODE => {
            let [action_bars] = body else {
                return Err("invalid action bar toggles".into());
            };
            super::available_character(ctx, guid)?;
            if crate::client_state::action_bars(ctx, guid) != *action_bars {
                crate::client_state::set_action_bars(ctx, guid, *action_bars);
                super::logout::show_player_field_bytes(ctx, guid);
            }
        }
        codec::CMSG_SET_AMMO_OPCODE => {
            let item = u32::from_le_bytes(body.try_into().map_err(|_| "invalid ammo choice")?);
            let user = super::available_entity(ctx, guid)?;
            SHEET_AMMO.set(Some((guid, item)));
            let choice = crate::client_state::choose_ammo(ctx, &user, item);
            let unsent = take_sheet_ammo(guid).is_some();
            match choice {
                Ok(true) if unsent => {
                    let (opcode, body) = codec::build_player_ammo_id_values(guid, item);
                    super::send_raw_to_character(ctx, guid, opcode, body);
                }
                Ok(_) => {}
                Err(refusal) => {
                    return Err(Rollback::reply(
                        ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
                            codec::build_inventory_refusal(refusal, 0, 0),
                        )),
                        refusal.as_tag(),
                    ));
                }
            }
        }
        codec::CMSG_REQUEST_ACCOUNT_DATA_OPCODE => {
            let data_type = u32::from_le_bytes(
                body.try_into()
                    .map_err(|_| "invalid account data request")?,
            );
            let data = u8::try_from(data_type)
                .ok()
                .map_or_else(Vec::new, |data_type| {
                    crate::account_data::read(ctx, guid, data_type)
                });
            if let Some((opcode, body)) = codec::build_account_data(data_type, &data) {
                super::send_raw_to_character(ctx, guid, opcode, body);
            }
        }
        codec::CMSG_UPDATE_ACCOUNT_DATA_OPCODE => update_account_data(ctx, guid, body),
        _ => return Err("invalid preference opcode".into()),
    }
    Ok(())
}
