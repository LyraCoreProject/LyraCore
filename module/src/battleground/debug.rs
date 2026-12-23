#![cfg(feature = "debug_reducers")]

use lyracore_shared::battleground::Side;
use spacetimedb::{reducer, ReducerContext, Table};

use super::tables::game_battleground;
use super::JoinSource;
use crate::game_character;

/// Operator equivalent of BattleGroundMgr::ToggleTesting, effective on the next queue update.
#[reducer]
pub fn debug_set_battleground_testing(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut announcement = None;
    super::tables::configure_queue(ctx, |settings| {
        announcement = testing_announcement(settings.testing, enabled);
        settings.testing = enabled;
    })?;
    if let Some(line) = announcement {
        crate::native::battleground::announce(ctx, None, line);
    }
    Ok(())
}

// mangos_string 739 and 740. The reducer sets an explicit value, unlike ToggleTesting.
fn testing_announcement(previous: bool, enabled: bool) -> Option<&'static str> {
    match (previous, enabled) {
        (false, true) => Some("Battlegrounds are set to 1v0 for debugging."),
        (true, false) => Some("Battlegrounds are set to normal playercount."),
        _ => None,
    }
}

/// Test Characters of `debug_fill_battleground_queue` take guids from here upward.
const FILL_GUID_FLOOR: u64 = 489_000_000;
const HUMAN: u8 = 1;
const ORC: u8 = 2;

fn stage(ctx: &ReducerContext, guid: u64, name: String, race: u8, level: u8) -> Result<(), String> {
    let mut character = crate::helpers::character_by_guid(ctx, 1)
        .ok_or("the seeded Tester is the fixture template")?;
    character.guid = guid;
    character.name = name;
    crate::character::index_character_name(ctx, guid, &character.name);
    character.account_id = guid;
    character.race = race;
    character.level = level;
    character.online = false;
    character.first_login = false;
    character.pending_instance_id = 0;
    crate::auth::ensure_shadow_account(ctx, guid);
    ctx.db.game_character().insert(character);
    crate::debug::debug_spawn_player_entity(ctx, guid)
}

/// Queues new sessionless Characters of `level`, each alone, for the battleground on `map_id`.
#[reducer]
pub fn debug_fill_battleground_queue(
    ctx: &ReducerContext,
    map_id: u32,
    alliance: u32,
    horde: u32,
    level: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::playable_on(ctx, map_id).ok_or("no playable battleground uses that map")?;
    if alliance.saturating_add(horde) > 1024 {
        return Err("cannot stage more than 1024 units".into());
    }
    let mut guid = FILL_GUID_FLOOR;
    for (count, race, tag) in [(alliance, HUMAN, "Bga"), (horde, ORC, "Bgh")] {
        for _ in 0..count {
            while crate::helpers::character_by_guid(ctx, guid).is_some() {
                guid += 1;
            }
            stage(ctx, guid, format!("{tag}{guid}"), race, level)?;
            super::join(ctx, guid, map_id, 0, false, JoinSource::Unchecked)
                .map_err(|refusal| format!("test Character {guid} did not queue: {refusal:?}"))?;
        }
    }
    Ok(())
}

/// Queues the Character without a battlemaster, alone or with its Group.
#[reducer]
pub fn debug_queue_for_battleground(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    as_group: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::join(
        ctx,
        character_guid,
        map_id,
        0,
        as_group,
        JoinSource::Unchecked,
    )
    .map_err(|refusal| format!("{character_guid} did not queue: {refusal:?}"))
}

/// Every invited Character without a World Session accepts its invitation.
#[reducer]
pub fn debug_accept_battleground_invitations(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::queue::accept_sessionless(ctx).map_err(String::from)
}

#[reducer]
pub fn debug_skip_battleground_preparation(
    ctx: &ReducerContext,
    instance_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::battle::start_now(ctx, instance_id)
}

/// `winner`: 0 the Alliance, 1 the Horde, anything else nobody.
#[reducer]
pub fn debug_end_battleground(
    ctx: &ReducerContext,
    instance_id: u64,
    winner: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::battle::end_now(ctx, instance_id, Side::from_index(winner))
}

#[reducer]
pub fn debug_tick_battlegrounds(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::tick(ctx);
    Ok(())
}

/// Sets Arathi Basin node `node`, 0 to 4, to `state`, a `NodeState` wire byte, with its banner,
/// map icon and capture minute.
#[reducer]
pub fn debug_set_arathi_node(
    ctx: &ReducerContext,
    instance_id: u64,
    node: u8,
    state: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    super::arathi::set_node(ctx, instance_id, node, state)
}

/// Sets each side's score: captures in Warsong Gulch, resources in Arathi Basin.
#[reducer]
pub fn debug_set_battleground_score(
    ctx: &ReducerContext,
    instance_id: u64,
    alliance: u32,
    horde: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let table = ctx.db.game_battleground();
    let mut battleground = table
        .instance_id()
        .find(instance_id)
        .ok_or("no battleground runs in that Instance")?;
    battleground.alliance_score = alliance;
    battleground.horde_score = horde;
    table.instance_id().update(battleground);
    Ok(())
}

/// The Character begins open-lock `spell_id` at the GameObject, as CMSG_CAST_SPELL would.
#[reducer]
pub fn debug_open_battleground_object(
    ctx: &ReducerContext,
    character_guid: u64,
    go_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let level = crate::helpers::character_by_guid(ctx, character_guid)
        .ok_or("no such Character")?
        .level;
    super::start_opening(ctx, character_guid, spell_id, level, go_guid)
        .ok_or("no battleground holds that locked GameObject")?
        .map_err(|refusal| refusal.to_string())
}

#[cfg(test)]
mod tests {
    use super::testing_announcement;

    #[test]
    fn only_changes_to_testing_announce_the_new_player_count() {
        assert_eq!(testing_announcement(false, false), None);
        assert_eq!(testing_announcement(true, true), None);
        assert_eq!(
            testing_announcement(false, true),
            Some("Battlegrounds are set to 1v0 for debugging.")
        );
        assert_eq!(
            testing_announcement(true, false),
            Some("Battlegrounds are set to normal playercount.")
        );
    }
}
