//! Arathi Basin: five nodes, 2000 resources. vmangos `BattleGroundAB` at d9173eca.

use lyracore_protocol::codec::BattlegroundChat;
use lyracore_shared::battleground::arathi::{
    self as ab, click, sound, text, world_state, Click, Gathering, NodeState,
};
use lyracore_shared::battleground::{event, status, Side};
use spacetimedb::{rand::Rng, ReducerContext, Table};

use super::battle;
use super::rewards::{self, Reward};
use super::rules::{Announcement, Rules};
use super::tables::{
    game_arathi_basin, game_arathi_node, game_battleground, game_battleground_object, ArathiBasin,
    ArathiNode, Battleground, BattlegroundObject, BattlegroundPlayer,
};
use super::Departure;
use crate::game_world_entity;
use crate::gameobject::{game_gameobject, GameObject};

pub(super) struct Arathi;

/// GameObject identities of the buffs the rules make: this bit, then `instance_id * 16 + slot`,
/// where a node's three buffs take slots `node * 3` to `node * 3 + 2`.
const BUFF_BAND: u64 = 1 << 42;
const TICK_MS: u32 = (super::tables::TICK_MICROS / 1000) as u32;

// vmangos `mangos_string` 650 to 660: the node lines are not broadcast texts.
const SIDE_NAMES: [&str; 2] = ["Alliance", "Horde"];

fn side_name(side: Side) -> &'static str {
    SIDE_NAMES[usize::from(side.index())]
}

fn side_chat(side: Side) -> BattlegroundChat {
    match side {
        Side::Alliance => BattlegroundChat::SystemAlliance,
        Side::Horde => BattlegroundChat::SystemHorde,
    }
}

fn key(instance_id: u64, node: u8) -> u64 {
    instance_id * 8 + u64::from(node)
}

fn buff_guid(instance_id: u64, slot: usize) -> u64 {
    crate::gameobject::gameobject_guid(BUFF_BAND | (instance_id * 16 + slot as u64))
}

fn in_progress(battleground: &Battleground) -> bool {
    u32::from(battleground.status) == status::IN_PROGRESS
}

fn player_side(player: &BattlegroundPlayer) -> Side {
    Side::from_index(player.side).unwrap_or(Side::Alliance)
}

fn node_row(ctx: &ReducerContext, instance_id: u64, node: u8) -> Option<ArathiNode> {
    ctx.db.game_arathi_node().key().find(key(instance_id, node))
}

/// Each node's state, in node order; a missing row reads neutral.
fn states(ctx: &ReducerContext, instance_id: u64) -> [NodeState; ab::NODES] {
    let mut states = [NodeState::Neutral; ab::NODES];
    for row in ctx.db.game_arathi_node().by_instance().filter(instance_id) {
        if let Some(state) = states.get_mut(usize::from(row.node)) {
            *state = NodeState::from_wire(row.state);
        }
    }
    states
}

fn occupied(states: &[NodeState; ab::NODES], side: Side) -> usize {
    states
        .iter()
        .filter(|state| **state == NodeState::Occupied(side))
        .count()
}

/// vmangos `_CreateBanner`: the node's old banner and creatures go, the new ones follow.
fn set_banner(ctx: &ReducerContext, instance_id: u64, node: u8, from: NodeState, to: NodeState) {
    let delay_secs = match to {
        NodeState::Neutral => 0,
        NodeState::Contested(_) => ab::CONTESTED_BANNER_DELAY_SECS,
        NodeState::Occupied(_) => ab::OCCUPIED_BANNER_DELAY_SECS,
    };
    battle::show_event(ctx, instance_id, node, from.wire(), false);
    battle::show_event_after(ctx, instance_id, node, to.wire(), delay_secs);
}

/// vmangos `_SendNodeUpdate`: the node's map icon and each side's count of occupied nodes.
fn send_node_update(ctx: &ReducerContext, instance_id: u64, node: u8, previous: NodeState) {
    let index = usize::from(node);
    let now = states(ctx, instance_id);
    if previous == NodeState::Neutral {
        battle::set_world_state(ctx, instance_id, world_state::NODE_ICONS[index], 0);
    } else {
        let state = world_state::NODE_STATES[index] + previous.state_offset();
        battle::set_world_state(ctx, instance_id, state, 0);
    }
    let state = world_state::NODE_STATES[index] + now[index].state_offset();
    battle::set_world_state(ctx, instance_id, state, 1);
    for (side, count_state) in [
        (Side::Alliance, world_state::OCCUPIED_BASES_ALLIANCE),
        (Side::Horde, world_state::OCCUPIED_BASES_HORDE),
    ] {
        battle::set_world_state(ctx, instance_id, count_state, occupied(&now, side) as i32);
    }
}

fn cast_on_side(ctx: &ReducerContext, instance_id: u64, side: Side, spell_id: u32) {
    for guid in battle::raid_members(ctx, instance_id, side.index()) {
        let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        let level = entity.level.min(255) as u8;
        if let Err(refusal) = crate::spell::cast_triggered(ctx, guid, spell_id, level, guid) {
            spacetimedb::log::warn!("Arathi Basin spell {spell_id} not cast on {guid}: {refusal}");
        }
    }
}

/// vmangos `_NodeOccupied`: a side that holds four or five nodes completes the Control quests.
fn node_occupied(ctx: &ReducerContext, instance_id: u64, side: Side) {
    let held = occupied(&states(ctx, instance_id), side);
    if held >= 5 {
        cast_on_side(ctx, instance_id, side, ab::FIVE_BASES_SPELL);
    }
    if held >= 4 {
        cast_on_side(ctx, instance_id, side, ab::FOUR_BASES_SPELL);
    }
}

fn announce_taken(ctx: &ReducerContext, instance_id: u64, node: u8, side: Side) {
    let line = format!(
        "The {} has taken the {}",
        side_name(side),
        ab::NODE_NAMES[usize::from(node)]
    );
    battle::say_line(ctx, instance_id, side_chat(side), 0, &line);
}

/// Writes the node's new state and shows it: banner, map icon and counts.
fn change_node(ctx: &ReducerContext, mut row: ArathiNode, to: NodeState, now_micros: i64) {
    let from = NodeState::from_wire(row.state);
    row.previous = row.state;
    row.state = to.wire();
    row.capture_due_micros = match to {
        NodeState::Contested(_) => now_micros + i64::from(ab::CAPTURE_MS) * 1000,
        NodeState::Neutral | NodeState::Occupied(_) => 0,
    };
    let (instance_id, node) = (row.instance_id, row.node);
    ctx.db.game_arathi_node().key().update(row);
    set_banner(ctx, instance_id, node, from, to);
    send_node_update(ctx, instance_id, node, from);
}

/// The minute after a claim or assault passed: the contested node is its side's.
fn capture(ctx: &ReducerContext, row: ArathiNode, now_micros: i64) {
    let NodeState::Contested(side) = NodeState::from_wire(row.state) else {
        return;
    };
    let (instance_id, node) = (row.instance_id, row.node);
    change_node(ctx, row, NodeState::Occupied(side), now_micros);
    node_occupied(ctx, instance_id, side);
    announce_taken(ctx, instance_id, node, side);
    battle::play_sound(
        ctx,
        instance_id,
        match side {
            Side::Alliance => sound::NODE_CAPTURED_ALLIANCE,
            Side::Horde => sound::NODE_CAPTURED_HORDE,
        },
    );
}

/// vmangos `EventPlayerClickedOnFlag`.
fn use_banner(
    ctx: &ReducerContext,
    battleground: &Battleground,
    player: &BattlegroundPlayer,
    node: u8,
) {
    let instance_id = battleground.instance_id;
    let Some(row) = node_row(ctx, instance_id, node) else {
        return;
    };
    let side = player_side(player);
    let state = NodeState::from_wire(row.state);
    let Some((done, to)) = click(state, NodeState::from_wire(row.previous), side) else {
        return;
    };
    let guid = player.character_guid;
    crate::quest::on_creature_killed(ctx, guid, ab::NODE_CREDITS[usize::from(node)]);
    battle::score(ctx, guid, |score| match done {
        Click::Claimed | Click::Assaulted => score.objective_1 += 1,
        Click::Defended => score.objective_2 += 1,
    });
    change_node(ctx, row, to, super::now_micros(ctx));
    let name = ab::NODE_NAMES[usize::from(node)];
    let line = match done {
        Click::Claimed => format!(
            "$n claims the {name}! If left unchallenged, the {} will control it in 1 minute!",
            side_name(side)
        ),
        Click::Assaulted => format!("$n has assaulted the {name}"),
        Click::Defended => format!("$n has defended the {name}"),
    };
    if done == Click::Defended {
        node_occupied(ctx, instance_id, side);
    }
    battle::say_line(ctx, instance_id, side_chat(side), guid, &line);
    if done == Click::Defended {
        announce_taken(ctx, instance_id, node, side);
    }
    let sound = match (done, side) {
        (Click::Claimed, _) => sound::NODE_CLAIMED,
        (_, Side::Alliance) => sound::NODE_ASSAULTED_ALLIANCE,
        (_, Side::Horde) => sound::NODE_ASSAULTED_HORDE,
    };
    battle::play_sound(ctx, instance_id, sound);
}

fn gathering(basin: &ArathiBasin, battleground: &Battleground, side: Side) -> Gathering {
    match side {
        Side::Alliance => Gathering {
            resources: battleground.alliance_score,
            elapsed_ms: basin.alliance_elapsed_ms,
            honor_resources: basin.alliance_honor_resources,
            reputation_resources: basin.alliance_reputation_resources,
        },
        Side::Horde => Gathering {
            resources: battleground.horde_score,
            elapsed_ms: basin.horde_elapsed_ms,
            honor_resources: basin.horde_honor_resources,
            reputation_resources: basin.horde_reputation_resources,
        },
    }
}

fn keep(basin: &mut ArathiBasin, battleground: &mut Battleground, side: Side, kept: Gathering) {
    match side {
        Side::Alliance => {
            battleground.alliance_score = kept.resources;
            basin.alliance_elapsed_ms = kept.elapsed_ms;
            basin.alliance_honor_resources = kept.honor_resources;
            basin.alliance_reputation_resources = kept.reputation_resources;
        }
        Side::Horde => {
            battleground.horde_score = kept.resources;
            basin.horde_elapsed_ms = kept.elapsed_ms;
            basin.horde_honor_resources = kept.honor_resources;
            basin.horde_reputation_resources = kept.reputation_resources;
        }
    }
}

/// Rewards and announcements of one side's resource tick, after the new total is stored.
fn ticked(
    ctx: &ReducerContext,
    battleground: &Battleground,
    basin: &mut ArathiBasin,
    side: Side,
    earned: ab::Earned,
) {
    let instance_id = battleground.instance_id;
    let members = battle::raid_members(ctx, instance_id, side.index());
    if earned.reputation_awards > 0 {
        let faction = match side {
            Side::Alliance => ab::LEAGUE_OF_ARATHOR,
            Side::Horde => ab::DEFILERS,
        };
        for guid in &members {
            rewards::reputation(ctx, *guid, faction, ab::TICK_REPUTATION);
        }
    }
    if earned.honor_awards > 0 {
        for guid in &members {
            rewards::grant(ctx, battleground, *guid, Reward::ResourcesGathered);
        }
    }
    let resources = match side {
        Side::Alliance => battleground.alliance_score,
        Side::Horde => battleground.horde_score,
    };
    if !basin.near_victory_announced && resources > ab::NEAR_VICTORY_RESOURCES {
        let (line, near) = match side {
            Side::Alliance => (text::ALLIANCE_NEAR_VICTORY, sound::NEAR_VICTORY_ALLIANCE),
            Side::Horde => (text::HORDE_NEAR_VICTORY, sound::NEAR_VICTORY_HORDE),
        };
        battle::say(ctx, instance_id, BattlegroundChat::SystemNeutral, 0, line);
        battle::play_sound(ctx, instance_id, near);
        basin.near_victory_announced = true;
    }
    let state = match side {
        Side::Alliance => world_state::RESOURCES_ALLIANCE,
        Side::Horde => world_state::RESOURCES_HORDE,
    };
    battle::set_world_state(ctx, instance_id, state, resources as i32);
}

/// vmangos `BattleGroundAB::Update`: each side gathers by the nodes it holds.
fn gather(ctx: &ReducerContext, instance_id: u64) {
    let Some(mut basin) = ctx.db.game_arathi_basin().instance_id().find(instance_id) else {
        return;
    };
    let Some(mut battleground) = ctx.db.game_battleground().instance_id().find(instance_id) else {
        return;
    };
    let held = states(ctx, instance_id);
    let before = basin.clone();
    for side in Side::BOTH {
        let mut gathered = gathering(&basin, &battleground, side);
        let earned = gathered.advance(occupied(&held, side), TICK_MS);
        keep(&mut basin, &mut battleground, side, gathered);
        if earned.ticked {
            battleground = ctx
                .db
                .game_battleground()
                .instance_id()
                .update(battleground);
            ticked(ctx, &battleground, &mut basin, side, earned);
        }
    }
    if basin != before {
        ctx.db.game_arathi_basin().instance_id().update(basin);
    }
    let winner = [Side::Alliance, Side::Horde].into_iter().find(|side| {
        let resources = match side {
            Side::Alliance => battleground.alliance_score,
            Side::Horde => battleground.horde_score,
        };
        resources >= ab::MAX_RESOURCES
    });
    if let Some(winner) = winner {
        battle::end(ctx, &battleground, Some(winner));
    }
}

/// vmangos `SetupBattleGround`: three buffs stand at each node, hidden until the gates open.
fn make_buffs(ctx: &ReducerContext, battleground: &Battleground) {
    let instance_id = battleground.instance_id;
    for (node, at) in ab::BUFF_POSITIONS.iter().enumerate() {
        for (kind, entry) in ab::BUFF_ENTRIES.iter().enumerate() {
            let slot = node * 3 + kind;
            let guid = buff_guid(instance_id, slot);
            GameObject::delete(ctx, guid);
            let facing = at[3];
            GameObject {
                guid,
                template_entry: *entry,
                map_id: battleground.map_id,
                x: at[0],
                y: at[1],
                z: at[2],
                orientation: facing,
                state: 0,
                created_at: crate::time::now(ctx),
                respawn_at_micros: 0,
                instance_id,
                grid_x: 0,
                grid_y: 0,
                cell: 0,
                rotation_0: 0.0,
                rotation_1: 0.0,
                rotation_2: (facing / 2.0).sin(),
                rotation_3: (facing / 2.0).cos(),
                respawn_min_secs: ab::BUFF_RESPAWN_SECS,
                respawn_max_secs: ab::BUFF_RESPAWN_SECS,
                despawned: true,
            }
            .insert(ctx);
            ctx.db
                .game_battleground_object()
                .insert(BattlegroundObject {
                    id: 0,
                    instance_id,
                    event: event::NONE,
                    variant: node as u8,
                    is_gameobject: true,
                    copy: guid,
                });
        }
    }
}

fn random_buff(ctx: &ReducerContext) -> usize {
    ctx.rng().gen_range(0..ab::BUFF_ENTRIES.len())
}

impl Rules for Arathi {
    fn created(&self, ctx: &ReducerContext, battleground: &Battleground) {
        let instance_id = battleground.instance_id;
        ctx.db.game_arathi_basin().insert(ArathiBasin {
            instance_id,
            alliance_elapsed_ms: 0,
            horde_elapsed_ms: 0,
            alliance_honor_resources: 0,
            horde_honor_resources: 0,
            alliance_reputation_resources: 0,
            horde_reputation_resources: 0,
            near_victory_announced: false,
        });
        for node in 0..ab::NODES as u8 {
            ctx.db.game_arathi_node().insert(ArathiNode {
                key: key(instance_id, node),
                instance_id,
                node,
                state: NodeState::Neutral.wire(),
                previous: NodeState::Neutral.wire(),
                capture_due_micros: 0,
            });
            for variant in 1..=4 {
                battle::show_event(ctx, instance_id, node, variant, false);
            }
        }
        make_buffs(ctx, battleground);
    }

    fn started(&self, ctx: &ReducerContext, battleground: &Battleground) {
        let instance_id = battleground.instance_id;
        for node in 0..ab::NODES {
            let slot = node * 3 + random_buff(ctx);
            crate::gameobject::show_for_events(ctx, buff_guid(instance_id, slot), true);
        }
        battle::open_gates(ctx, instance_id);
        battle::show_event(ctx, instance_id, event::GHOST_GATE, 0, false);
    }

    fn tick(&self, ctx: &ReducerContext, battleground: &Battleground, now_micros: i64) {
        let due: Vec<ArathiNode> = ctx
            .db
            .game_arathi_node()
            .by_instance()
            .filter(battleground.instance_id)
            .filter(|row| row.capture_due_micros != 0 && now_micros >= row.capture_due_micros)
            .collect();
        for row in due {
            capture(ctx, row, now_micros);
        }
        gather(ctx, battleground.instance_id);
    }

    fn destroyed(&self, ctx: &ReducerContext, battleground: &Battleground) {
        let instance_id = battleground.instance_id;
        ctx.db.game_arathi_basin().instance_id().delete(instance_id);
        for node in 0..ab::NODES as u8 {
            ctx.db
                .game_arathi_node()
                .key()
                .delete(key(instance_id, node));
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
        let node = battle::event_of(ctx, battleground.instance_id, object.guid)
            .filter(|event| usize::from(*event) < ab::NODES);
        if let Some(node) = node {
            crate::spell::break_stealth(ctx, player.character_guid);
            use_banner(ctx, battleground, player, node);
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
        let own_exit = match player_side(player) {
            Side::Alliance => ab::TRIGGER_ALLIANCE_EXIT,
            Side::Horde => ab::TRIGGER_HORDE_EXIT,
        };
        if trigger_id != own_exit {
            return false;
        }
        super::leave(ctx, player.character_guid, Departure::Deserts);
        true
    }

    fn player_killed(&self, _: &ReducerContext, _: &Battleground, _: &BattlegroundPlayer) {}

    fn player_left(&self, _: &ReducerContext, _: &Battleground, _: &BattlegroundPlayer) {}

    fn aura_removed(&self, _: &ReducerContext, _: &Battleground, _: &BattlegroundPlayer, _: u32) {}

    fn world_states(&self, ctx: &ReducerContext, battleground: &Battleground) -> Vec<(u32, i32)> {
        let held = states(ctx, battleground.instance_id);
        let mut states = Vec::with_capacity(36);
        for (node, state) in held.iter().enumerate() {
            states.push((
                world_state::NODE_ICONS[node],
                i32::from(*state == NodeState::Neutral),
            ));
        }
        for (node, state) in held.iter().enumerate() {
            for wire in 1..=4 {
                let shown = NodeState::from_wire(wire);
                states.push((
                    world_state::NODE_STATES[node] + shown.state_offset(),
                    i32::from(*state == shown),
                ));
            }
        }
        states.extend([
            (
                world_state::OCCUPIED_BASES_ALLIANCE,
                occupied(&held, Side::Alliance) as i32,
            ),
            (
                world_state::OCCUPIED_BASES_HORDE,
                occupied(&held, Side::Horde) as i32,
            ),
            (world_state::RESOURCES_MAX, ab::MAX_RESOURCES as i32),
            (
                world_state::RESOURCES_WARNING,
                ab::NEAR_VICTORY_RESOURCES as i32,
            ),
            (
                world_state::RESOURCES_ALLIANCE,
                battleground.alliance_score as i32,
            ),
            (
                world_state::RESOURCES_HORDE,
                battleground.horde_score as i32,
            ),
            (world_state::UNKNOWN, 2),
        ]);
        states
    }

    /// vmangos `GetClosestGraveYard`: the nearest node the side holds, else its start.
    fn graveyard(
        &self,
        ctx: &ReducerContext,
        battleground: &Battleground,
        side: Side,
        at: (f32, f32),
    ) -> u32 {
        if !in_progress(battleground) {
            return match side {
                Side::Alliance => ab::GRAVEYARD_PREPARATION_ALLIANCE,
                Side::Horde => ab::GRAVEYARD_PREPARATION_HORDE,
            };
        }
        let held = states(ctx, battleground.instance_id);
        let nearest = (0..ab::NODES)
            .filter(|node| held[*node] == NodeState::Occupied(side))
            .filter_map(|node| {
                let id = ab::NODE_GRAVEYARDS[node];
                let loc = battle::safe_loc(ctx, id, None)?;
                let distance = (loc.x - at.0).powi(2) + (loc.y - at.1).powi(2);
                Some((distance, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        nearest.map_or(
            match side {
                Side::Alliance => ab::GRAVEYARD_START_ALLIANCE,
                Side::Horde => ab::GRAVEYARD_START_HORDE,
            },
            |(_, id)| id,
        )
    }

    fn spirit_guide_side(&self, creature_entry: u32) -> Option<Side> {
        match creature_entry {
            ab::ALLIANCE_SPIRIT_GUIDE => Some(Side::Alliance),
            ab::HORDE_SPIRIT_GUIDE => Some(Side::Horde),
            _ => None,
        }
    }

    fn flag_carriers(&self, _: &ReducerContext, _: &Battleground, _: Side) -> Vec<u64> {
        Vec::new()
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
            Reward::MatchEnded { won: true } => ab::WIN_HONOR,
            Reward::ResourcesGathered => ab::TICK_HONOR,
            Reward::MatchEnded { won: false } | Reward::FlagCaptured => return 0,
        };
        by_bracket.get(usize::from(bracket)).copied().unwrap_or(0)
    }

    /// vmangos `HandleTriggerBuff` with `m_buffChange`: a random one of the node's three buffs
    /// comes back in the taken one's place.
    fn buff_taken(&self, ctx: &ReducerContext, battleground: &Battleground, buff: &GameObject) {
        let instance_id = battleground.instance_id;
        let Some(node) = ctx
            .db
            .game_battleground_object()
            .by_copy()
            .filter(buff.guid)
            .find(|object| object.instance_id == instance_id)
            .map(|object| usize::from(object.variant))
            .filter(|node| *node < ab::NODES)
        else {
            return;
        };
        let next = buff_guid(instance_id, node * 3 + random_buff(ctx));
        if next == buff.guid {
            return;
        }
        crate::gameobject::show_for_events(ctx, buff.guid, false);
        if let Some(mut next) = ctx.db.game_gameobject().guid().find(next) {
            next.despawned = true;
            next.respawn_at_micros = buff.respawn_at_micros;
            next.update(ctx);
        }
    }
}

/// Sets a node as if the battle had brought it there, for tests.
#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(super) fn set_node(
    ctx: &ReducerContext,
    instance_id: u64,
    node: u8,
    state: u8,
) -> Result<(), String> {
    let row = node_row(ctx, instance_id, node).ok_or("no Arathi Basin node with that number")?;
    let to = NodeState::from_wire(state);
    if to.wire() != state {
        return Err("a node state is 0 to 4".into());
    }
    change_node(ctx, row, to, super::now_micros(ctx));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_battleground_has_its_own_node_keys_and_buff_identities() {
        assert_eq!(key(7, 0), 56);
        assert_eq!(key(7, 4), 60);
        assert_ne!(buff_guid(7, 14), buff_guid(8, 0));
        assert_eq!(
            buff_guid(1, 0) & 0xFFFF_FFFF_FFFF,
            (1 << 42) | 16,
            "the buff band sits below the Warsong Gulch dropped flags"
        );
    }
}
