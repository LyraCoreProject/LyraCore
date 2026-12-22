//! What the client keeps for its Account and Character between logins: its saved account data,
//! dismissed tutorial hints, the extra action bars it shows, and the ammunition it chose.

use std::cell::Cell;

use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::{sats::bsatn, table, ConnectionId, ReducerContext, SpacetimeType, Table};

use super::preference_sync::{self, Change};
use super::Rollback;
use crate::account_data::AccountDataSection;

/// The client can finish writing preferences after its Character has left the world.
#[table(accessor = game_native_recent_logout, name = "volatile_game_native_recent_logout")]
pub struct RecentLogout {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub last_guid: u64,
}

crate::outside_table_catalog!(game_native_recent_logout);

pub(super) fn remember_logout(ctx: &ReducerContext, connection_id: ConnectionId, last_guid: u64) {
    forget_logout(ctx, connection_id);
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
            let Some((data_type, data)) = codec::parse_update_account_data(body) else {
                return;
            };
            let guid = last.last_guid;
            if crate::peer::world_shard(ctx).is_some() {
                let Some(world) = super::directory::character_world(ctx, account_id, guid) else {
                    return;
                };
                if codec::is_account_wide(data_type) {
                    crate::account_data::save_global(ctx, account_id, data_type, data);
                    return;
                }
                // Use the selection stream so the next enumeration cannot pass this write.
                let late = LateSection {
                    guid,
                    section: AccountDataSection { data_type, data },
                };
                if let Err(error) = super::realm_shard::relay_selection(
                    ctx,
                    connection_id,
                    world,
                    account_id,
                    opcode,
                    bsatn::to_vec(&late).expect("a section encodes"),
                    0,
                ) {
                    spacetimedb::log::warn!("Cannot forward a late account data update: {error}");
                }
            } else if crate::helpers::character_by_guid(ctx, guid)
                .is_some_and(|character| character.account_id == account_id)
            {
                if codec::is_account_wide(data_type) && crate::peer::realm_shard(ctx).is_some() {
                    preference_sync::publish_returning(
                        ctx,
                        connection_id,
                        account_id,
                        guid,
                        AccountDataSection {
                            data_type,
                            data: data.clone(),
                        },
                    );
                }
                crate::account_data::save(ctx, guid, data_type, data);
            }
        }
        codec::CMSG_CHAR_CREATE_OPCODE
        | codec::CMSG_CHAR_ENUM_OPCODE
        | codec::CMSG_CHAR_DELETE_OPCODE
        | codec::CMSG_CHAR_RENAME_OPCODE
        | codec::CMSG_PLAYER_LOGIN_OPCODE
        | codec::CMSG_SET_ACTIONBAR_TOGGLES_OPCODE
        | codec::CMSG_GUILD_QUERY_OPCODE
        | codec::CMSG_WARDEN_DATA_OPCODE => forget_logout(ctx, connection_id),
        _ => {}
    }
}

#[derive(SpacetimeType)]
struct LateSection {
    guid: u64,
    section: AccountDataSection,
}

impl LateSection {
    fn belongs_to(&self, account_id: u64, owner: Option<u64>) -> bool {
        owner == Some(account_id)
            && self.section.data_type < codec::ACCOUNT_DATA_TYPES
            && !codec::is_account_wide(self.section.data_type)
            && self.section.data.len() <= u16::MAX as usize
    }
}

pub(super) fn apply_late(ctx: &ReducerContext, account_id: u64, body: &[u8]) -> Result<(), String> {
    let late: LateSection = super::peer_call::decode(body)?;
    let owner =
        crate::helpers::character_by_guid(ctx, late.guid).map(|character| character.account_id);
    if !late.belongs_to(account_id, owner) {
        return Err("invalid late Character preference".into());
    }
    crate::account_data::save(ctx, late.guid, late.section.data_type, late.section.data);
    Ok(())
}

pub(super) fn clear_account_data(ctx: &ReducerContext, account_id: u64, guid: u64) {
    crate::account_data::clear(ctx, account_id);
    preference_sync::publish(ctx, guid, Change::Clear);
}

fn update_account_data(ctx: &ReducerContext, guid: u64, body: &[u8]) {
    // vmangos drops a section it cannot read and keeps the World Session.
    if let Some((data_type, data)) = codec::parse_update_account_data(body) {
        if codec::is_account_wide(data_type) && crate::peer::realm_shard(ctx).is_some() {
            preference_sync::publish(
                ctx,
                guid,
                Change::Global(AccountDataSection {
                    data_type,
                    data: data.clone(),
                }),
            );
        }
        crate::account_data::save(ctx, guid, data_type, data);
    }
}

fn publish_tutorials(ctx: &ReducerContext, guid: u64, account: u64) {
    if crate::peer::realm_shard(ctx).is_some() {
        preference_sync::publish(
            ctx,
            guid,
            Change::Tutorials(crate::tutorial::flags(ctx, account).to_vec()),
        );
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
            publish_tutorials(ctx, guid, account);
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
            publish_tutorials(ctx, guid, account);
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

#[test]
fn a_forwarded_logout_update_only_writes_the_last_characters_own_sections() {
    let mut late = LateSection {
        guid: 42,
        section: AccountDataSection {
            data_type: 5,
            data: Vec::new(),
        },
    };
    let bytes = bsatn::to_vec(&late).unwrap();
    let decoded: LateSection = super::peer_call::decode(&bytes).unwrap();
    assert_eq!(decoded.guid, 42);
    assert!(decoded.belongs_to(7, Some(7)));
    assert!(decoded.section.data.is_empty());
    assert!(!decoded.belongs_to(7, Some(8)));
    assert!(!decoded.belongs_to(7, None));
    for kind in [0, 2, 4, 8] {
        late.section.data_type = kind;
        assert!(!late.belongs_to(7, Some(7)));
    }
}
