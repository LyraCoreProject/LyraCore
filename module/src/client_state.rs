//! What a client chose for its Character and the Character keeps across logins: the ammunition
//! ranged attacks take, the extra action bars it shows and the reputation factions it marked
//! inactive.

use lyracore_shared::item::ItemRefusal;
use spacetimedb::{table, ReducerContext, Table};

use crate::{game_character, game_item_template};

/// One row per Character with a choice to keep; no row means no ammunition and no extra bars.
#[table(accessor = game_character_client_state)]
pub struct CharacterClientState {
    #[primary_key]
    pub character_guid: u64,
    /// vmangos `PLAYER_AMMO_ID`: the projectile entry ranged attacks spend, 0 for none.
    pub ammo_id: u32,
    /// vmangos `PLAYER_FIELD_BYTES` byte 2: which extra action bars the client shows.
    pub action_bars: u8,
    /// Faction ids whose vmangos `FACTION_FLAG_INACTIVE` is set, in ascending order.
    pub inactive_factions: Vec<u32>,
}

impl CharacterClientState {
    fn is_blank(&self) -> bool {
        self.ammo_id == 0 && self.action_bars == 0 && self.inactive_factions.is_empty()
    }
}

fn state(ctx: &ReducerContext, character_guid: u64) -> CharacterClientState {
    ctx.db
        .game_character_client_state()
        .character_guid()
        .find(character_guid)
        .unwrap_or(CharacterClientState {
            character_guid,
            ammo_id: 0,
            action_bars: 0,
            inactive_factions: Vec::new(),
        })
}

pub(crate) fn ammo(ctx: &ReducerContext, character_guid: u64) -> u32 {
    state(ctx, character_guid).ammo_id
}

pub(crate) fn action_bars(ctx: &ReducerContext, character_guid: u64) -> u8 {
    state(ctx, character_guid).action_bars
}

pub(crate) fn inactive_factions(ctx: &ReducerContext, character_guid: u64) -> Vec<u32> {
    state(ctx, character_guid).inactive_factions
}

/// Keeps a row only while it holds a choice.
fn store(ctx: &ReducerContext, row: CharacterClientState) {
    let rows = ctx.db.game_character_client_state();
    let held = rows.character_guid().find(row.character_guid).is_some();
    match (row.is_blank(), held) {
        (true, true) => {
            rows.character_guid().delete(row.character_guid);
        }
        (true, false) => {}
        (false, true) => {
            rows.character_guid().update(row);
        }
        (false, false) => {
            rows.insert(row);
        }
    }
}

pub(crate) fn set_action_bars(ctx: &ReducerContext, character_guid: u64, action_bars: u8) {
    store(
        ctx,
        CharacterClientState {
            action_bars,
            ..state(ctx, character_guid)
        },
    );
}

/// vmangos `ReputationMgr::SetInactive` once the faction passed its checks; false when the faction
/// already was as asked.
pub(crate) fn set_inactive(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    inactive: bool,
) -> bool {
    let mut row = state(ctx, character_guid);
    let at = row.inactive_factions.binary_search(&faction_id);
    match (at, inactive) {
        (Err(at), true) => row.inactive_factions.insert(at, faction_id),
        (Ok(at), false) => {
            row.inactive_factions.remove(at);
        }
        _ => return false,
    }
    store(ctx, row);
    true
}

/// Records the chosen ammunition without the checks of `choose_ammo` and refreshes the sheet.
pub(crate) fn set_ammo(ctx: &ReducerContext, character_guid: u64, ammo_id: u32) {
    store(
        ctx,
        CharacterClientState {
            ammo_id,
            ..state(ctx, character_guid)
        },
    );
    crate::spell::recompute_sheet(ctx, character_guid);
}

/// vmangos `HandleSetAmmoOpcode` and `Player::SetAmmo`: 0 puts the ammunition away, otherwise the
/// Character must carry the item and be allowed to use it as ammunition. Returns whether the choice
/// changed, so the owner's PLAYER_AMMO_ID is resent only then.
pub(crate) fn choose_ammo(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    item: u32,
) -> Result<bool, ItemRefusal> {
    if user.dead {
        return Err(ItemRefusal::PlayerDead);
    }
    let held = ammo(ctx, user.guid);
    if item == 0 {
        set_ammo(ctx, user.guid, 0);
        return Ok(held != 0);
    }
    if crate::items::item_count(ctx, user.guid, item) == 0 {
        return Err(ItemRefusal::ItemNotFound);
    }
    if held == item {
        return Ok(false);
    }
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(item)
        .ok_or(ItemRefusal::ItemNotFound)?;
    if template.inventory_type != crate::items::invtype::AMMO {
        return Err(ItemRefusal::OnlyAmmoGoesHere);
    }
    crate::items::check_can_use_ammo(ctx, user, &template)?;
    set_ammo(ctx, user.guid, item);
    Ok(true)
}

pub(crate) const BACKFILL_FAMILY: &str = "client_state_backfill";

/// Marks the backfill done, for a Realm created on a release that has the choices from the start.
pub(crate) fn stamp_backfilled(ctx: &ReducerContext) {
    crate::import_meta::stamp(ctx, BACKFILL_FAMILY, "", "", 0);
}

/// The one-time part of `debug_repair_after_publish` for what a Character and its Account had
/// before the choices existed: each Character without chosen ammunition chooses the ammunition it
/// would have shot, and each Account that owns a Character has every tutorial hint marked seen, as the client
/// was always sent. The `import_meta` stamp makes it run once: `store` drops an empty row, so a
/// second run would undo a Character that put its ammunition away. Returns the rows written.
pub(crate) fn backfill(ctx: &ReducerContext) -> u64 {
    if crate::import_meta::is_imported(ctx, BACKFILL_FAMILY) {
        return 0;
    }
    let mut written = 0;
    let mut accounts = std::collections::BTreeSet::new();
    let characters: Vec<_> = ctx
        .db
        .game_character()
        .iter()
        .map(|character| (character.guid, character.account_id))
        .collect();
    let standalone = crate::peer::role(ctx).is_none();
    for (guid, account_id) in characters {
        if standalone {
            accounts.insert(account_id);
        }
        if ammo(ctx, guid) != 0 {
            continue;
        }
        if let Some(entry) = crate::combat::default_ammo(ctx, guid) {
            set_ammo(ctx, guid, entry);
            written += 1;
        }
    }
    if crate::peer::world_shard(ctx).is_some() {
        use crate::native::directory::game_character_directory;
        accounts.extend(
            ctx.db
                .game_character_directory()
                .iter()
                .map(|row| row.account_id),
        );
    }
    for account_id in accounts {
        if !crate::tutorial::has_row(ctx, account_id) {
            crate::tutorial::dismiss_all(ctx, account_id);
            written += 1;
        }
    }
    crate::import_meta::stamp(ctx, BACKFILL_FAMILY, "", "", written);
    written
}

crate::character_owned!(delete, fn sweep_delete_game_character_client_state(ctx, character_guid) {
    ctx.db.game_character_client_state().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_client_state(ctx, character_guid, io) {
    table = game_character_client_state,
    primary_key = character_guid,
});
