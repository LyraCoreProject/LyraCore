//! The macros, key bindings and settings clients save, as vmangos `WorldSession::m_accountData`
//! keeps them: the global sections for the Account, the others for one Character.

use lyracore_protocol::codec;
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

#[derive(SpacetimeType, Clone)]
pub struct AccountDataSection {
    pub data_type: u8,
    pub data: Vec<u8>,
}

/// One row per Account with a saved global section.
#[table(accessor = game_account_data)]
pub struct AccountData {
    #[primary_key]
    pub account_id: u64,
    pub sections: Vec<AccountDataSection>,
}

/// One row per Character with a saved section of its own.
#[table(accessor = game_character_account_data)]
pub struct CharacterAccountData {
    #[primary_key]
    pub character_guid: u64,
    pub sections: Vec<AccountDataSection>,
}

pub(crate) fn account_sections(ctx: &ReducerContext, account_id: u64) -> Vec<AccountDataSection> {
    ctx.db
        .game_account_data()
        .account_id()
        .find(account_id)
        .map_or_else(Vec::new, |row| row.sections)
}

fn character_sections(ctx: &ReducerContext, character_guid: u64) -> Vec<AccountDataSection> {
    ctx.db
        .game_character_account_data()
        .character_guid()
        .find(character_guid)
        .map_or_else(Vec::new, |row| row.sections)
}

fn account_of(ctx: &ReducerContext, character_guid: u64) -> Option<u64> {
    crate::helpers::character_by_guid(ctx, character_guid).map(|character| character.account_id)
}

fn sections_for(
    ctx: &ReducerContext,
    character_guid: u64,
    data_type: u8,
) -> Vec<AccountDataSection> {
    if codec::is_account_wide(data_type) {
        account_of(ctx, character_guid)
            .map_or_else(Vec::new, |account_id| account_sections(ctx, account_id))
    } else {
        character_sections(ctx, character_guid)
    }
}

fn text(sections: &[AccountDataSection], data_type: u8) -> Vec<u8> {
    sections
        .iter()
        .find(|section| section.data_type == data_type)
        .map_or_else(Vec::new, |section| section.data.clone())
}

/// The saved text of one section as `character_guid` sees it; empty for none.
pub(crate) fn read(ctx: &ReducerContext, character_guid: u64, data_type: u8) -> Vec<u8> {
    text(&sections_for(ctx, character_guid, data_type), data_type)
}

/// SMSG_ACCOUNT_DATA_TIMES for `character_guid`.
pub(crate) fn digests(ctx: &ReducerContext, character_guid: u64) -> [u32; 32] {
    let account = account_of(ctx, character_guid)
        .map_or_else(Vec::new, |account_id| account_sections(ctx, account_id));
    let character = character_sections(ctx, character_guid);
    codec::account_data_digests(|data_type| {
        let sections = if codec::is_account_wide(data_type) {
            &account
        } else {
            &character
        };
        text(sections, data_type)
    })
}

/// HandleAccountClearDataCommand clears both scopes for the signed-in account.
pub(crate) fn clear(ctx: &ReducerContext, account_id: u64) {
    use crate::game_character;
    ctx.db.game_account_data().account_id().delete(account_id);
    let rows = ctx.db.game_character_account_data();
    for character in ctx.db.game_character().by_account().filter(account_id) {
        rows.character_guid().delete(character.guid);
    }
}

pub(crate) fn replace_global(
    ctx: &ReducerContext,
    account_id: u64,
    sections: Vec<AccountDataSection>,
) {
    let rows = ctx.db.game_account_data();
    rows.account_id().delete(account_id);
    if !sections.is_empty() {
        rows.insert(AccountData {
            account_id,
            sections,
        });
    }
}

fn changed(
    mut sections: Vec<AccountDataSection>,
    data_type: u8,
    data: Vec<u8>,
) -> Vec<AccountDataSection> {
    sections.retain(|section| section.data_type != data_type);
    if !data.is_empty() {
        sections.push(AccountDataSection { data_type, data });
    }
    sections
}

pub(crate) fn save_global(ctx: &ReducerContext, account_id: u64, data_type: u8, data: Vec<u8>) {
    let sections = changed(account_sections(ctx, account_id), data_type, data);
    replace_global(ctx, account_id, sections);
}

/// vmangos `WorldSession::SetAccountData`; empty `data` erases the section.
pub(crate) fn save(ctx: &ReducerContext, character_guid: u64, data_type: u8, data: Vec<u8>) {
    if codec::is_account_wide(data_type) {
        if let Some(account_id) = account_of(ctx, character_guid) {
            save_global(ctx, account_id, data_type, data);
        }
    } else {
        let sections = changed(character_sections(ctx, character_guid), data_type, data);
        let rows = ctx.db.game_character_account_data();
        rows.character_guid().delete(character_guid);
        if !sections.is_empty() {
            rows.insert(CharacterAccountData {
                character_guid,
                sections,
            });
        }
    }
}

crate::character_owned!(delete, fn sweep_delete_game_character_account_data(ctx, character_guid) {
    ctx.db.game_character_account_data().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_account_data(ctx, character_guid, io) {
    table = game_character_account_data,
    primary_key = character_guid,
});
