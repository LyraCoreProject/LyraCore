//! Warsong Gulch: two flags, three captures. vmangos `BattleGroundWS` at d9173eca.

use lyracore_protocol::codec::BattlegroundChat;
use lyracore_shared::battleground::warsong::{self as ws, sound, text, world_state, FlagState};
use lyracore_shared::battleground::{event, status, Side};
use spacetimedb::{ReducerContext, Table};

use super::battle;
use super::rewards::{self, Reward};
use super::rules::{Announcement, Rules};
use super::tables::{
    game_battleground, game_warsong_flag, Battleground, BattlegroundPlayer, WarsongFlag,
};
use super::Departure;
use crate::gameobject::GameObject;
use crate::{game_area_trigger, game_world_entity};

pub(super) struct Warsong;

const ALLIANCE_SPIRIT_GUIDE: u32 = 13116;
const HORDE_SPIRIT_GUIDE: u32 = 13117;
/// GameObject identities of dropped flags: this bit, then `instance_id * 2 + side`.
const DROPPED_FLAG_BAND: u64 = 1 << 43;

/// What differs between the Alliance flag and the Horde flag.
struct FlagData {
    /// The Aura its carrier holds.
    carrier_spell: u32,
    base_event: u8,
    ground_entry: u32,
    taken_state: u32,
    /// The world state the other side's carrier icon reads.
    carried_state: u32,
    picked_up_text: u32,
    picked_up_sound: u32,
    dropped_text: u32,
    returned_text: u32,
    respawned_text: u32,
    captured_text: u32,
    spawn_trigger: u32,
}

const fn data(owner: Side) -> FlagData {
    match owner {
        Side::Alliance => FlagData {
            carrier_spell: ws::SILVERWING_FLAG_SPELL,
            base_event: ws::EVENT_FLAG_ALLIANCE,
            ground_entry: ws::SILVERWING_FLAG_GROUND,
            taken_state: world_state::FLAG_TAKEN_ALLIANCE,
            carried_state: world_state::FLAG_STATE_HORDE,
            picked_up_text: text::PICKED_UP_ALLIANCE_FLAG,
            picked_up_sound: sound::ALLIANCE_FLAG_PICKED_UP,
            dropped_text: text::DROPPED_ALLIANCE_FLAG,
            returned_text: text::RETURNED_ALLIANCE_FLAG,
            respawned_text: text::ALLIANCE_FLAG_RESPAWNED,
            captured_text: text::CAPTURED_ALLIANCE_FLAG,
            spawn_trigger: ws::TRIGGER_ALLIANCE_FLAG,
        },
        Side::Horde => FlagData {
            carrier_spell: ws::WARSONG_FLAG_SPELL,
            base_event: ws::EVENT_FLAG_HORDE,
            ground_entry: ws::WARSONG_FLAG_GROUND,
            taken_state: world_state::FLAG_TAKEN_HORDE,
            carried_state: world_state::FLAG_STATE_ALLIANCE,
            picked_up_text: text::PICKED_UP_HORDE_FLAG,
            picked_up_sound: sound::HORDE_FLAG_PICKED_UP,
            dropped_text: text::DROPPED_HORDE_FLAG,
            returned_text: text::RETURNED_HORDE_FLAG,
            respawned_text: text::HORDE_FLAG_RESPAWNED,
            captured_text: text::CAPTURED_HORDE_FLAG,
            spawn_trigger: ws::TRIGGER_HORDE_FLAG,
        },
    }
}

fn side_chat(side: Side) -> BattlegroundChat {
    match side {
        Side::Alliance => BattlegroundChat::SystemAlliance,
        Side::Horde => BattlegroundChat::SystemHorde,
    }
}

fn key(instance_id: u64, owner: Side) -> u64 {
    instance_id * 2 + u64::from(owner.index())
}

fn flag(ctx: &ReducerContext, instance_id: u64, owner: Side) -> Option<WarsongFlag> {
    ctx.db
        .game_warsong_flag()
        .key()
        .find(key(instance_id, owner))
}

fn save(ctx: &ReducerContext, flag: WarsongFlag) -> WarsongFlag {
    ctx.db.game_warsong_flag().key().update(flag)
}

fn in_progress(battleground: &Battleground) -> bool {
    u32::from(battleground.status) == status::IN_PROGRESS
}

fn player_side(player: &BattlegroundPlayer) -> Side {
    Side::from_index(player.side).unwrap_or(Side::Alliance)
}

fn score_of(battleground: &Battleground, side: Side) -> u32 {
    match side {
        Side::Alliance => battleground.alliance_score,
        Side::Horde => battleground.horde_score,
    }
}

/// vmangos `RespawnFlag`: the flag stands at its base again.
fn respawn(ctx: &ReducerContext, instance_id: u64, owner: Side, after_capture: bool) {
    let Some(mut flag) = flag(ctx, instance_id, owner) else {
        return;
    };
    flag.dropped = 0;
    flag.state = FlagState::OnBase.wire();
    flag.due_micros = 0;
    save(ctx, flag);
    battle::show_event(ctx, instance_id, data(owner).base_event, 0, true);
    if after_capture {
        for side in Side::BOTH {
            battle::show_event(ctx, instance_id, data(side).base_event, 0, true);
        }
        battle::say(
            ctx,
            instance_id,
            BattlegroundChat::SystemNeutral,
            0,
            text::FLAGS_PLACED,
        );
        battle::play_sound(ctx, instance_id, sound::FLAGS_RESPAWNED);
    }
}

fn on_returned_flag_base(
    trigger: &crate::config::GameAreaTrigger,
    map: u32,
    position: [f32; 3],
) -> bool {
    // ForceFlagAreaTrigger uses two yards, even though client reports allow five.
    map == trigger.map_id
        && crate::areatrigger::AreaTriggerVolume::of(trigger).contains_with_tolerance(
            [trigger.x, trigger.y, trigger.z],
            position,
            2.0,
        )
}

/// vmangos `ForceFlagAreaTrigger`: a carrier already standing on its base captures at once.
fn capture_if_standing(ctx: &ReducerContext, battleground: &Battleground, returned: Side) {
    let enemy_flag = flag(ctx, battleground.instance_id, returned.other());
    let Some(carrier_guid) = enemy_flag
        .map(|flag| flag.carrier)
        .filter(|guid| *guid != 0)
    else {
        return;
    };
    let trigger = ctx
        .db
        .game_area_trigger()
        .id()
        .find(data(returned).spawn_trigger);
    let carrier = ctx.db.game_world_entity().guid().find(carrier_guid);
    let (Some(trigger), Some(carrier)) = (trigger, carrier) else {
        return;
    };
    let stands = crate::world::position(ctx, &carrier);
    if carrier.instance_id == battleground.instance_id
        && on_returned_flag_base(&trigger, carrier.map_id, [stands.x, stands.y, stands.z])
    {
        if let Some(player) = super::player(ctx, carrier_guid) {
            capture(ctx, battleground, &player);
        }
    }
}

/// vmangos `RespawnFlagAfterDrop`: nobody touched the dropped flag for `FLAG_DROP_MS`.
fn return_after_drop(ctx: &ReducerContext, battleground: &Battleground, owner: Side, dropped: u64) {
    let instance_id = battleground.instance_id;
    respawn(ctx, instance_id, owner, false);
    battle::set_world_state(ctx, instance_id, data(owner).taken_state, 0);
    battle::say(
        ctx,
        instance_id,
        BattlegroundChat::SystemNeutral,
        0,
        data(owner).respawned_text,
    );
    battle::play_sound(ctx, instance_id, sound::FLAGS_RESPAWNED);
    if dropped != 0 {
        GameObject::delete(ctx, dropped);
    }
    capture_if_standing(ctx, battleground, owner);
}

// EventPlayerClickedOnFlag casts before broadcasting the states only on a ground pickup.
fn pickup_effects(
    from_ground: bool,
    cast_flag: impl FnOnce(),
    update_states: impl FnOnce(),
    announce: impl FnOnce(),
    hide_base: impl FnOnce(),
) {
    if from_ground {
        cast_flag();
        update_states();
    } else {
        update_states();
        cast_flag();
    }
    announce();
    // SpawnBGObject queues the static stand on the map remove list. The
    // dropped object's caller deletes it after EventPlayerClickedOnFlag.
    if !from_ground {
        hide_base();
    }
}

/// A Character of the other side takes `owner`'s flag from its base or from the ground.
fn pick_up(
    ctx: &ReducerContext,
    battleground: &Battleground,
    owner: Side,
    taker: &BattlegroundPlayer,
) {
    let instance_id = battleground.instance_id;
    let Some(mut taken) = flag(ctx, instance_id, owner) else {
        return;
    };
    let facts = data(owner);
    battle::play_sound(ctx, instance_id, facts.picked_up_sound);
    let from_ground = taken.state == FlagState::OnGround.wire();
    taken.dropped = 0;
    taken.carrier = taker.character_guid;
    taken.state = FlagState::OnPlayer.wire();
    taken.due_micros = 0;
    save(ctx, taken);
    pickup_effects(
        from_ground,
        || {
            let level = ctx
                .db
                .game_world_entity()
                .guid()
                .find(taker.character_guid)
                .map_or(1, |entity| entity.level.min(255) as u8);
            if let Err(reason) = crate::spell::cast_triggered(
                ctx,
                taker.character_guid,
                facts.carrier_spell,
                level,
                taker.character_guid,
            ) {
                spacetimedb::log::warn!(
                    "Warsong flag spell {} failed for {}: {reason}",
                    facts.carrier_spell,
                    taker.character_guid
                );
            }
        },
        || {
            battle::set_world_state(
                ctx,
                instance_id,
                facts.carried_state,
                FlagState::OnPlayer.carrier_state(),
            );
            battle::set_world_state(
                ctx,
                instance_id,
                facts.taken_state,
                FlagState::OnPlayer.taken_state(),
            );
        },
        || {
            battle::say(
                ctx,
                instance_id,
                side_chat(owner.other()),
                taker.character_guid,
                facts.picked_up_text,
            )
        },
        || battle::show_event(ctx, instance_id, facts.base_event, 0, false),
    );
}

/// A Character returns its own side's dropped flag to the base.
fn return_flag(
    ctx: &ReducerContext,
    battleground: &Battleground,
    owner: Side,
    by: &BattlegroundPlayer,
) {
    let instance_id = battleground.instance_id;
    let facts = data(owner);
    battle::set_world_state(
        ctx,
        instance_id,
        facts.carried_state,
        FlagState::WaitRespawn.carrier_state(),
    );
    respawn(ctx, instance_id, owner, false);
    battle::play_sound(ctx, instance_id, sound::RETURNED);
    battle::score(ctx, by.character_guid, |row| row.objective_2 += 1);
    capture_if_standing(ctx, battleground, owner);
    battle::say(
        ctx,
        instance_id,
        side_chat(owner),
        by.character_guid,
        facts.returned_text,
    );
}

fn place_dropped(
    ctx: &ReducerContext,
    battleground: &Battleground,
    owner: Side,
    carrier_guid: u64,
) -> Option<u64> {
    let carrier = ctx.db.game_world_entity().guid().find(carrier_guid)?;
    let at = crate::world::position(ctx, &carrier);
    let guid = crate::gameobject::gameobject_guid(
        DROPPED_FLAG_BAND | key(battleground.instance_id, owner),
    );
    GameObject::delete(ctx, guid);
    GameObject {
        guid,
        template_entry: data(owner).ground_entry,
        map_id: battleground.map_id,
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: battleground.instance_id,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .spawn(ctx)?;
    Some(guid)
}

/// vmangos `EventPlayerDroppedFlag`: the carrier lost the flag's Aura, died or left.
fn drop_carried(ctx: &ReducerContext, battleground: &Battleground, carrier: &BattlegroundPlayer) {
    let instance_id = battleground.instance_id;
    let owner = player_side(carrier).other();
    let Some(mut dropped) =
        flag(ctx, instance_id, owner).filter(|flag| flag.carrier == carrier.character_guid)
    else {
        return;
    };
    let facts = data(owner);
    // The carrier goes first: shedding the Aura below must not drop the flag a second time.
    dropped.carrier = 0;
    let place = in_progress(battleground)
        .then(|| place_dropped(ctx, battleground, owner, carrier.character_guid))
        .flatten();
    if let Some(object) = place {
        dropped.state = FlagState::OnGround.wire();
        dropped.dropped = object;
        dropped.due_micros = super::now_micros(ctx) + i64::from(ws::FLAG_DROP_MS) * 1000;
    }
    save(ctx, dropped);
    let auras: Vec<_> = crate::spell::auras_on(ctx, carrier.character_guid)
        .filter(|aura| aura.spell_id == facts.carrier_spell)
        .collect();
    if !auras.is_empty() {
        crate::spell::shed_auras(ctx, auras);
    }
    if !in_progress(battleground) {
        return;
    }
    if place.is_none() {
        // vmangos puts the flag of a carrier that is not in the world back on its base.
        respawn(ctx, instance_id, owner, false);
        return;
    }
    battle::set_world_state(
        ctx,
        instance_id,
        facts.carried_state,
        FlagState::OnGround.carrier_state(),
    );
    battle::say(
        ctx,
        instance_id,
        side_chat(owner),
        carrier.character_guid,
        facts.dropped_text,
    );
    battle::set_world_state(
        ctx,
        instance_id,
        facts.taken_state,
        FlagState::OnGround.taken_state(),
    );
}

fn add_point(ctx: &ReducerContext, instance_id: u64, side: Side) -> Option<Battleground> {
    let table = ctx.db.game_battleground();
    let mut battleground = table.instance_id().find(instance_id)?;
    let points = match side {
        Side::Alliance => &mut battleground.alliance_score,
        Side::Horde => &mut battleground.horde_score,
    };
    if *points < ws::MAX_SCORE {
        *points += 1;
    }
    Some(table.instance_id().update(battleground))
}

/// vmangos `EventPlayerCapturedFlag`: the carrier brought the enemy flag to its own base.
fn capture(ctx: &ReducerContext, battleground: &Battleground, by: &BattlegroundPlayer) {
    let instance_id = battleground.instance_id;
    let side = player_side(by);
    let enemy = side.other();
    let own_at_base =
        flag(ctx, instance_id, side).is_some_and(|own| own.state == FlagState::OnBase.wire());
    let Some(mut captured) = flag(ctx, instance_id, enemy)
        .filter(|flag| flag.carrier == by.character_guid && own_at_base)
    else {
        return;
    };
    if !in_progress(battleground) {
        return;
    }
    let facts = data(enemy);
    captured.carrier = 0;
    captured.state = FlagState::WaitRespawn.wire();
    captured.due_micros = 0;
    save(ctx, captured);
    let auras: Vec<_> = crate::spell::auras_on(ctx, by.character_guid)
        .filter(|aura| aura.spell_id == facts.carrier_spell)
        .collect();
    crate::spell::shed_auras(ctx, auras);
    let Some(battleground) = add_point(ctx, instance_id, side) else {
        return;
    };
    battle::play_sound(
        ctx,
        instance_id,
        match side {
            Side::Alliance => sound::CAPTURED_ALLIANCE,
            Side::Horde => sound::CAPTURED_HORDE,
        },
    );
    let faction = match side {
        Side::Alliance => ws::SILVERWING_SENTINELS,
        Side::Horde => ws::WARSONG_OUTRIDERS,
    };
    let reputation = if battleground.holiday_at_creation {
        ws::HOLIDAY_FLAG_CAPTURED_REPUTATION
    } else {
        ws::FLAG_CAPTURED_REPUTATION
    };
    let team = battle::raid_members(ctx, instance_id, by.side);
    for &mate in &team {
        rewards::reputation(ctx, mate, faction, reputation);
    }
    battle::set_world_state(ctx, instance_id, facts.taken_state, 0);
    for mate in team {
        rewards::grant(ctx, &battleground, mate, Reward::FlagCaptured);
    }
    for owner in Side::BOTH {
        battle::show_event(ctx, instance_id, data(owner).base_event, 0, false);
    }
    battle::say(
        ctx,
        instance_id,
        side_chat(side),
        by.character_guid,
        facts.captured_text,
    );
    battle::set_world_state(
        ctx,
        instance_id,
        facts.carried_state,
        FlagState::WaitRespawn.carrier_state(),
    );
    let points = score_of(&battleground, side);
    battle::set_world_state(
        ctx,
        instance_id,
        match side {
            Side::Alliance => world_state::CAPTURES_ALLIANCE,
            Side::Horde => world_state::CAPTURES_HORDE,
        },
        points as i32,
    );
    battle::score(ctx, by.character_guid, |row| row.objective_1 += 1);
    if points >= ws::MAX_SCORE {
        for state in [
            world_state::FLAG_STATE_ALLIANCE,
            world_state::FLAG_STATE_HORDE,
        ] {
            battle::set_world_state(ctx, instance_id, state, 1);
        }
        battle::end(ctx, &battleground, Some(side));
    } else if let Some(mut captured) = flag(ctx, instance_id, enemy) {
        captured.due_micros = super::now_micros(ctx) + i64::from(ws::FLAG_RESPAWN_MS) * 1000;
        save(ctx, captured);
    }
}

fn trigger_warning(trigger: u32) -> Option<String> {
    (!ws::TRIGGER_BUFFS.contains(&trigger))
        .then(|| format!("Warning: Unhandled AreaTrigger in Battleground: {trigger}"))
}

impl Rules for Warsong {
    fn created(&self, ctx: &ReducerContext, battleground: &Battleground) {
        let instance_id = battleground.instance_id;
        for owner in Side::BOTH {
            ctx.db.game_warsong_flag().insert(WarsongFlag {
                key: key(instance_id, owner),
                instance_id,
                side: owner.index(),
                state: FlagState::OnBase.wire(),
                carrier: 0,
                dropped: 0,
                due_micros: 0,
            });
            battle::show_event(ctx, instance_id, data(owner).base_event, 0, false);
        }
        battle::show_event(ctx, instance_id, ws::EVENT_SPIRIT_GUIDES, 0, false);
    }

    fn started(&self, ctx: &ReducerContext, battleground: &Battleground) {
        let instance_id = battleground.instance_id;
        battle::open_gates(ctx, instance_id);
        battle::show_event(ctx, instance_id, ws::EVENT_SPIRIT_GUIDES, 0, true);
        for owner in Side::BOTH {
            battle::show_event(ctx, instance_id, data(owner).base_event, 0, true);
        }
        battle::show_event(ctx, instance_id, event::GHOST_GATE, 0, false);
    }

    fn tick(&self, ctx: &ReducerContext, battleground: &Battleground, now_micros: i64) {
        for owner in Side::BOTH {
            let Some(flag) = flag(ctx, battleground.instance_id, owner)
                .filter(|flag| flag.due_micros != 0 && now_micros > flag.due_micros)
            else {
                continue;
            };
            match FlagState::from_wire(flag.state) {
                FlagState::WaitRespawn => respawn(ctx, battleground.instance_id, owner, true),
                FlagState::OnGround => return_after_drop(ctx, battleground, owner, flag.dropped),
                FlagState::OnBase | FlagState::OnPlayer => {}
            }
        }
    }

    fn destroyed(&self, ctx: &ReducerContext, battleground: &Battleground) {
        for owner in Side::BOTH {
            ctx.db
                .game_warsong_flag()
                .key()
                .delete(key(battleground.instance_id, owner));
        }
    }

    fn object_used(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
        object: &GameObject,
    ) {
        if !in_progress(battleground) {
            return;
        }
        let side = player_side(player);
        let used_event = battle::event_of(ctx, battleground.instance_id, object.guid);
        if used_event.is_some() {
            crate::spell::reveal_flag_user(ctx, player.character_guid);
        }
        for owner in Side::BOTH {
            let Some(flag) = flag(ctx, battleground.instance_id, owner) else {
                continue;
            };
            match FlagState::from_wire(flag.state) {
                FlagState::OnBase
                    if side != owner && used_event == Some(data(owner).base_event) =>
                {
                    // The map sends the new aura fields after removing the stand.
                    crate::native::aura::relay_scope(ctx, || {
                        pick_up(ctx, battleground, owner, player)
                    });
                }
                FlagState::OnGround if flag.dropped == object.guid => {
                    crate::native::aura::relay_scope(ctx, || {
                        if side == owner {
                            return_flag(ctx, battleground, owner, player);
                        } else {
                            pick_up(ctx, battleground, owner, player);
                        }
                        // Spell::EffectDummy reveals the user and deletes the object after the click.
                        crate::spell::reveal_flag_user(ctx, player.character_guid);
                        GameObject::delete(ctx, object.guid);
                    })
                }
                _ => {}
            }
        }
    }

    fn area_trigger(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
        trigger_id: u32,
    ) -> bool {
        if !in_progress(battleground) {
            return false;
        }
        let side = player_side(player);
        match trigger_id {
            ws::TRIGGER_ALLIANCE_FLAG | ws::TRIGGER_HORDE_FLAG => {
                if trigger_id == data(side).spawn_trigger {
                    capture(ctx, battleground, player);
                }
                true
            }
            ws::TRIGGER_ALLIANCE_EXIT | ws::TRIGGER_HORDE_EXIT => {
                let own_exit = match side {
                    Side::Alliance => ws::TRIGGER_ALLIANCE_EXIT,
                    Side::Horde => ws::TRIGGER_HORDE_EXIT,
                };
                if trigger_id != own_exit {
                    return false;
                }
                super::leave(ctx, player.character_guid, Departure::Deserts);
                true
            }
            trigger => {
                if let Some(line) = trigger_warning(trigger) {
                    crate::native::battleground::area_trigger_message(
                        ctx,
                        player.character_guid,
                        &line,
                    );
                    return false;
                }
                true
            }
        }
    }

    fn player_killed(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        victim: &BattlegroundPlayer,
    ) {
        drop_carried(ctx, battleground, victim);
    }

    fn player_left(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
    ) {
        drop_carried(ctx, battleground, player);
    }

    fn flag_removed(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        player: &BattlegroundPlayer,
    ) {
        drop_carried(ctx, battleground, player);
    }

    fn world_states(&self, ctx: &ReducerContext, battleground: &Battleground) -> Vec<(u32, i32)> {
        let state = |owner: Side| {
            flag(ctx, battleground.instance_id, owner)
                .map_or(FlagState::OnBase, |flag| FlagState::from_wire(flag.state))
        };
        let (alliance, horde) = (state(Side::Alliance), state(Side::Horde));
        vec![
            (
                world_state::CAPTURES_ALLIANCE,
                battleground.alliance_score as i32,
            ),
            (world_state::CAPTURES_HORDE, battleground.horde_score as i32),
            (world_state::FLAG_TAKEN_ALLIANCE, alliance.taken_state()),
            (world_state::FLAG_TAKEN_HORDE, horde.taken_state()),
            (world_state::CAPTURES_MAX, ws::MAX_SCORE as i32),
            (world_state::FLAG_STATE_ALLIANCE, horde.carrier_state()),
            (world_state::FLAG_STATE_HORDE, alliance.carrier_state()),
        ]
    }

    fn graveyard(
        &self,
        _ctx: &ReducerContext,
        battleground: &Battleground,
        side: Side,
        _at: (f32, f32),
    ) -> u32 {
        match (side, in_progress(battleground)) {
            (Side::Alliance, true) => ws::GRAVEYARD_MAIN_ALLIANCE,
            (Side::Alliance, false) => ws::GRAVEYARD_FLAG_ROOM_ALLIANCE,
            (Side::Horde, true) => ws::GRAVEYARD_MAIN_HORDE,
            (Side::Horde, false) => ws::GRAVEYARD_FLAG_ROOM_HORDE,
        }
    }

    fn spirit_guide_side(&self, creature_entry: u32) -> Option<Side> {
        match creature_entry {
            ALLIANCE_SPIRIT_GUIDE => Some(Side::Alliance),
            HORDE_SPIRIT_GUIDE => Some(Side::Horde),
            _ => None,
        }
    }

    fn flag_carriers(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        viewer: Side,
    ) -> Vec<u64> {
        flag(ctx, battleground.instance_id, viewer.other())
            .map(|flag| flag.carrier)
            .filter(|carrier| *carrier != 0)
            .into_iter()
            .collect()
    }

    fn text(&self, announcement: Announcement) -> u32 {
        match announcement {
            Announcement::OneMinute => text::ONE_MINUTE,
            Announcement::HalfMinute => text::HALF_MINUTE,
            Announcement::Begun => text::HAS_BEGUN,
            Announcement::Wins(Side::Alliance) => text::ALLIANCE_WINS,
            Announcement::Wins(Side::Horde) => text::HORDE_WINS,
        }
    }

    fn bonus_honor(&self, reward: Reward, bracket: u8) -> u32 {
        let by_bracket = match reward {
            Reward::FlagCaptured => ws::FLAG_CAPTURED_HONOR,
            Reward::MatchWon => ws::WIN_HONOR,
            Reward::HolidayCompleted => ws::HOLIDAY_COMPLETION_HONOR,
            Reward::HolidayWon => ws::HOLIDAY_WIN_HONOR,
            Reward::ResourcesGathered => return 0,
        };
        by_bracket.get(usize::from(bracket)).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickup_casts_before_the_states_only_on_the_ground_and_announces_before_removal() {
        for (from_ground, expected) in [
            (false, &["states", "cast", "announce", "hide"][..]),
            (true, &["cast", "states", "announce"][..]),
        ] {
            let events = std::cell::RefCell::new(Vec::new());
            pickup_effects(
                from_ground,
                || events.borrow_mut().push("cast"),
                || events.borrow_mut().push("states"),
                || events.borrow_mut().push("announce"),
                || events.borrow_mut().push("hide"),
            );
            assert_eq!(events.into_inner(), expected);
        }
    }

    #[test]
    fn warsong_warns_about_unknown_triggers_and_silently_handles_buffs() {
        for trigger in [3686, 3687, 3706, 3707, 3708, 3709] {
            assert_eq!(trigger_warning(trigger), None);
        }
        assert_eq!(
            trigger_warning(3649).as_deref(),
            Some("Warning: Unhandled AreaTrigger in Battleground: 3649")
        );
    }

    #[test]
    fn returning_a_flag_allows_two_extra_yards_for_a_waiting_carrier() {
        let mut trigger = crate::config::GameAreaTrigger {
            id: 3646,
            map_id: 489,
            x: 10.0,
            y: 20.0,
            z: 30.0,
            radius: 4.0,
            box_length: 8.0,
            box_width: 4.0,
            box_height: 2.0,
            box_yaw: 0.0,
            cooldown: 0,
            condition_id: 0,
            script_id: 0,
            script_name: String::new(),
        };
        assert!(on_returned_flag_base(&trigger, 489, [16.0, 20.0, 30.0]));
        assert!(!on_returned_flag_base(&trigger, 489, [16.1, 20.0, 30.0]));
        assert!(!on_returned_flag_base(&trigger, 529, [10.0, 20.0, 30.0]));
        trigger.radius = 0.0;
        assert!(on_returned_flag_base(&trigger, 489, [16.0, 24.0, 33.0]));
        assert!(!on_returned_flag_base(&trigger, 489, [16.0, 24.0, 33.1]));
    }

    #[test]
    fn each_flag_names_the_aura_object_and_states_of_its_own_side() {
        let alliance = data(Side::Alliance);
        assert_eq!(alliance.carrier_spell, 23335, "the Silverwing Flag Aura");
        assert_eq!(alliance.ground_entry, 179_785);
        assert_eq!(alliance.taken_state, 1545);
        assert_eq!(
            alliance.carried_state, 2338,
            "the Horde shows who carries it"
        );
        let horde = data(Side::Horde);
        assert_eq!(horde.carrier_spell, 23333, "the Warsong Flag Aura");
        assert_eq!(horde.ground_entry, 179_786);
        assert_eq!(horde.taken_state, 1546);
        assert_eq!(horde.carried_state, 2339);
    }

    #[test]
    fn a_side_captures_at_its_own_flag_and_leaves_by_its_own_tunnel() {
        assert_eq!(data(Side::Alliance).spawn_trigger, 3646);
        assert_eq!(data(Side::Horde).spawn_trigger, 3647);
    }

    #[test]
    fn dropped_flags_of_one_battleground_have_two_identities() {
        assert_eq!(key(7, Side::Alliance), 14);
        assert_eq!(key(7, Side::Horde), 15);
    }
}
