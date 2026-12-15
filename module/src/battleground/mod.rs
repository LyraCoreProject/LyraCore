//! Battlegrounds. Before changing their lifecycle, read docs/instance-lifecycle.md#battlegrounds.

use lyracore_shared::battleground::{self as shared, Side};
use spacetimedb::{ReducerContext, Table};

use crate::game_world_entity;

mod alterac;
mod arathi;
mod battle;
mod debug;
mod opening;
pub(crate) mod queue;
pub(crate) mod raid;
pub(crate) mod rewards;
mod rules;
pub(crate) mod spells;
pub(crate) mod tables;
mod warsong;

pub(crate) use alterac::{armor_menu, blocks_respawn, creature_died, reward_quest, upgrade_armor};
pub(crate) use battle::{
    leave, prepare_transfer, resurrection_declined, reward_tamed_mount, Departure,
};
pub(crate) use opening::{complete as complete_opening, start as start_opening, start_insignia};
pub(crate) use queue::{JoinRefusal, JoinSource};
pub(crate) use tables::{
    sweep_delete_game_battleground_entry_point, sweep_delete_game_battleground_opening,
    sweep_delete_game_battleground_player, sweep_delete_game_battleground_port_pet,
    sweep_delete_game_battleground_queue_player, sweep_delete_game_battleground_score,
    sweep_transfer_game_battleground_entry_point, sweep_transfer_game_battleground_opening,
    sweep_transfer_game_battleground_player, sweep_transfer_game_battleground_port_pet,
    sweep_transfer_game_battleground_queue_player, sweep_transfer_game_battleground_score,
};

use tables::{
    game_battleground, game_battleground_player, game_battleground_queue_group,
    game_battleground_template, game_battlemaster, Battleground, BattlegroundPlayer,
    BattlegroundTemplate,
};

fn now_micros(ctx: &ReducerContext) -> i64 {
    crate::time::now(ctx).to_micros_since_unix_epoch()
}

fn elapsed_ms(since_micros: i64, now_micros: i64) -> u32 {
    (now_micros.saturating_sub(since_micros).max(0) / 1000).min(i64::from(u32::MAX)) as u32
}

/// Split Realms share a single queue and match host.
pub(crate) fn offered(ctx: &ReducerContext) -> bool {
    crate::native::battleground::route::host(ctx).is_some()
}

pub(crate) fn template(ctx: &ReducerContext, kind: u8) -> Option<BattlegroundTemplate> {
    ctx.db.game_battleground_template().kind().find(kind)
}

/// The template of a battleground type this Module can run, by its map.
pub(crate) fn playable_on(ctx: &ReducerContext, map_id: u32) -> Option<BattlegroundTemplate> {
    if !crate::native::battleground::route::serves(ctx, map_id) {
        return None;
    }
    let kind = shared::kind_of_map(map_id)?;
    rules::of(kind)?;
    template(ctx, kind)
}

pub(crate) fn battlemaster_kind(ctx: &ReducerContext, creature_entry: u32) -> Option<u8> {
    ctx.db
        .game_battlemaster()
        .creature_entry()
        .find(creature_entry)
        .map(|row| row.kind)
}

pub(crate) fn player(ctx: &ReducerContext, character_guid: u64) -> Option<BattlegroundPlayer> {
    ctx.db
        .game_battleground_player()
        .character_guid()
        .find(character_guid)
}

pub(crate) fn participation(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Option<(Battleground, BattlegroundPlayer)> {
    let player = player(ctx, character_guid)?;
    let battleground = ctx
        .db
        .game_battleground()
        .instance_id()
        .find(player.instance_id)?;
    Some((battleground, player))
}

pub(crate) fn participates(ctx: &ReducerContext, character_guid: u64) -> bool {
    player(ctx, character_guid).is_some()
}

/// vmangos `Player::TeleportTo`; a Character already standing in the partition moves within it.
pub(crate) fn entry_refused(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
) -> bool {
    if shared::kind_of_map(map_id).is_none() {
        return false;
    }
    let placed = participation(ctx, character_guid).is_some_and(|(battleground, _)| {
        battleground.map_id == map_id && battleground.instance_id == instance_id
    });
    let stands_there = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|entity| entity.map_id == map_id && entity.instance_id == instance_id);
    !placed && !stands_there
}

/// Whether a battleground shows and hides the GameObject, so that nobody else may operate it.
pub(crate) fn holds(ctx: &ReducerContext, object: &crate::gameobject::GameObject) -> bool {
    object.instance_id != 0 && battle::event_of(ctx, object.instance_id, object.guid).is_some()
}

/// A direct list request still gets BG_BRACKET_ID_NONE below the minimum level.
fn list_bracket(min_level: u8, level: u8) -> u8 {
    shared::bracket_of(min_level, level).unwrap_or(u8::MAX)
}

/// The Character's bracket and the client instance numbers in it.
pub(crate) fn listing(
    ctx: &ReducerContext,
    character_guid: u64,
    template: &BattlegroundTemplate,
) -> Option<(u8, Vec<u32>)> {
    let level = crate::helpers::character_by_guid(ctx, character_guid)?.level;
    Some(listing_for_level(ctx, level, template))
}

pub(crate) fn listing_for_level(
    ctx: &ReducerContext,
    level: u8,
    template: &BattlegroundTemplate,
) -> (u8, Vec<u32>) {
    let bracket = list_bracket(template.min_level, level);
    let mut instances: Vec<u32> = ctx
        .db
        .game_battleground()
        .by_kind()
        .filter(template.kind)
        .filter(|battleground| battleground.bracket == bracket)
        .map(|battleground| battleground.client_instance)
        .collect();
    instances.sort_unstable();
    (bracket, instances)
}

pub(crate) fn level_admits(template: &BattlegroundTemplate, level: u8) -> bool {
    (template.min_level..=template.max_level).contains(&level)
}

pub(crate) fn join(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    wanted_instance: u32,
    as_group: bool,
    source: JoinSource,
) -> Result<(), JoinRefusal> {
    queue::join(
        ctx,
        character_guid,
        map_id,
        wanted_instance,
        as_group,
        source,
    )
}

/// CMSG_BATTLEFIELD_PORT: enters the battleground the Character is invited to, or leaves the queue.
pub(crate) fn answer_invitation(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    enter: bool,
) -> Result<(), crate::actor::ActionRefusal> {
    let Some(kind) = shared::kind_of_map(map_id) else {
        return Ok(());
    };
    if enter {
        queue::accept(ctx, character_guid, kind)?;
    } else {
        queue::leave(ctx, character_guid, kind, true);
    }
    Ok(())
}

/// CMSG_LEAVE_BATTLEFIELD, as vmangos `HandleLeaveBattlefieldOpcode`.
pub(crate) fn request_leave(ctx: &ReducerContext, character_guid: u64, map_id: u32) {
    let Some((battleground, _)) = participation(ctx, character_guid) else {
        return;
    };
    let Some(entity) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    if entity.map_id != map_id || battleground.map_id != map_id {
        return;
    }
    if entity.in_combat() && u32::from(battleground.status) != shared::status::WAIT_LEAVE {
        return;
    }
    leave(ctx, character_guid, Departure::Deserts);
}

pub(crate) use queue::statuses;

/// The graveyard pose and Instance a ghost of a battleground goes to; `None` outside one.
pub(crate) fn release_graveyard(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Option<(crate::graveyard::Graveyard, u64)> {
    let (battleground, player) = participation(ctx, character_guid)?;
    let side = Side::from_index(player.side)?;
    let at = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .map_or((0.0, 0.0), |ghost| {
            let stands = crate::world::position(ctx, &ghost);
            (stands.x, stands.y)
        });
    let id = rules::of(battleground.kind)?.graveyard(ctx, &battleground, side, at);
    let graveyard = battle::safe_loc(ctx, id, None)?;
    Some((graveyard, battleground.instance_id))
}

pub(crate) fn spirit_released(ctx: &ReducerContext, character_guid: u64) {
    battle::await_resurrection(ctx, character_guid);
}

pub(crate) use battle::{
    arrived, blink_refused, character_killed, guide_channel, guide_spawned, initial_world_states,
    leads_raid, logged_out, match_ended, moved, port_pet, positions, raid_mates, raid_members,
    raid_of, remember_spirit_heal_pet, restore_at_login, restore_port_pet, scoreboard,
    spirit_guide_time, team_chat_audience, teleporting,
};

/// CMSG_AREA_SPIRIT_HEALER_QUEUE.
pub(crate) fn queue_for_resurrection(ctx: &ReducerContext, character_guid: u64, guide_guid: u64) {
    if battle::spirit_guide(ctx, character_guid, guide_guid).is_some() {
        battle::await_resurrection(ctx, character_guid);
    }
}

/// Returns whether a battleground took the use.
pub(crate) fn object_used(
    ctx: &ReducerContext,
    character_guid: u64,
    object: &crate::gameobject::GameObject,
) -> bool {
    let Some((battleground, player)) = participation(ctx, character_guid) else {
        return false;
    };
    if battleground.instance_id != object.instance_id {
        return false;
    }
    // vmangos `GameObject::Use` dismounts the user of an object that is not usable mounted.
    crate::mount::dismount(ctx, character_guid);
    if !battle::can_use_objects(ctx, &player) {
        return false;
    }
    // Snowfall’s neutral goober dispatches through its object spell after opening.
    if battleground.kind == shared::ALTERAC_VALLEY && object.template_entry == 180418 {
        return true;
    }
    if let Some(rules) = rules::of(battleground.kind) {
        rules.object_used(ctx, &battleground, &player, object);
    }
    true
}

/// Returns whether a battleground or its entrance took the trigger.
pub(crate) fn area_trigger_entered(
    ctx: &ReducerContext,
    character_guid: u64,
    trigger_id: u32,
) -> bool {
    if !offered(ctx) {
        return false;
    }
    if queue::entrance_entered(ctx, character_guid, trigger_id) {
        return true;
    }
    let Some((battleground, player)) = participation(ctx, character_guid) else {
        return false;
    };
    if !player.entered {
        return false;
    }
    rules::of(battleground.kind)
        .is_some_and(|rules| rules.area_trigger(ctx, &battleground, &player, trigger_id))
}

pub(crate) fn flag_removed(ctx: &ReducerContext, target_guid: u64) {
    let Some((battleground, player)) = participation(ctx, target_guid) else {
        return;
    };
    if let Some(rules) = rules::of(battleground.kind) {
        rules.flag_removed(ctx, &battleground, &player);
    }
}

/// Takes `level` from the caller: the stored Character holds its old level during a level-up.
pub(crate) fn level_changed(ctx: &ReducerContext, character_guid: u64, level: u32) {
    use crate::native::battleground::route;
    if !route::submit(
        ctx,
        character_guid,
        route::Action::Level(level.min(255) as u8),
    ) {
        queue::level_changed(ctx, character_guid, level.min(255) as u8);
    }
}

pub(crate) fn session_began(ctx: &ReducerContext, character_guid: u64) {
    queue::session_began(ctx, character_guid);
}

pub(crate) fn tick(ctx: &ReducerContext) {
    let now = now_micros(ctx);
    queue::tick(ctx, now);
    let battlegrounds: Vec<Battleground> = ctx.db.game_battleground().iter().collect();
    for battleground in battlegrounds {
        battle::tick(ctx, battleground, now);
    }
    if ctx.db.game_battleground().iter().next().is_none()
        && ctx
            .db
            .game_battleground_queue_group()
            .iter()
            .next()
            .is_none()
    {
        tables::stop_tick(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::{elapsed_ms, list_bracket};

    #[test]
    fn a_direct_list_request_below_the_minimum_has_no_bracket() {
        for minimum in [10, 20] {
            assert_eq!(list_bracket(minimum, minimum - 1), 255);
            assert_eq!(list_bracket(minimum, minimum), 0);
            assert_eq!(list_bracket(minimum, minimum + 10), 1);
        }
    }

    #[test]
    fn elapsed_time_is_whole_milliseconds_and_never_negative() {
        assert_eq!(elapsed_ms(1_000_000, 3_500_999), 2500);
        assert_eq!(elapsed_ms(5, 4), 0);
        assert_eq!(elapsed_ms(0, i64::MAX), u32::MAX);
    }
}
