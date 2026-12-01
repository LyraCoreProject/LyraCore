#![cfg(feature = "debug_reducers")]

use lyracore_shared::battleground::Side;
use spacetimedb::{reducer, ReducerContext, Table};

use super::JoinSource;
use crate::game_character;

/// Test Characters of `debug_fill_battleground_queue` take guids from here upward.
const FILL_GUID_FLOOR: u64 = 489_000_000;
const HUMAN: u8 = 1;
const ORC: u8 = 2;

fn stage(ctx: &ReducerContext, guid: u64, name: String, race: u8, level: u8) -> Result<(), String> {
    let mut character = crate::helpers::character_by_guid(ctx, 1)
        .ok_or("the seeded Tester is the fixture template")?;
    character.guid = guid;
    character.name = name;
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
    super::queue::accept_sessionless(ctx);
    Ok(())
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
