//! One battleground from creation to its last Character's return, as vmangos `BattleGround`.

use lyracore_protocol::codec::{
    BattlefieldStatus, BattlegroundChat, BattlegroundScore as ScoreRow,
};
use lyracore_shared::battleground::{self as shared, event, sound, status, Side};
use lyracore_shared::constants::npc_flags;
use lyracore_shared::group::{GroupKind, RaidSlot, RosterMember, RosterPayload};
use spacetimedb::{ReducerContext, Table};

use super::rewards::{self, Reward};
use super::rules::{self, Announcement};
use super::tables::{
    ensure_tick, game_battleground, game_battleground_object, game_battleground_opening,
    game_battleground_player, game_battleground_score, game_battleground_spawn,
    game_battleground_text, Battleground, BattlegroundObject, BattlegroundPlayer,
    BattlegroundQueueGroup, BattlegroundQueuePlayer, BattlegroundScore, BattlegroundTemplate,
};
use super::tables::{game_battleground_port_pet, PortPet};
use super::{elapsed_ms, now_micros, queue};
use crate::corpse::{corpse_guid_for, game_corpse};
use crate::creatures::hunter_pet::PetPresence;
use crate::gameobject::{game_gameobject, game_gameobject_trap};
use crate::native::battleground as notify;
use crate::{
    game_character, game_creature_spawn, game_creature_template, game_graveyard, game_group,
    game_live_pet_kind, game_spell, game_world_entity, WorldEntity,
};

/// Bits of `Battleground.progress`.
pub(super) mod progress {
    pub const SECOND_WARNING: u8 = 1;
    pub const THIRD_WARNING: u8 = 2;
    pub const GATES_GONE: u8 = 4;
}

/// vmangos `BUFF_RESPAWN_TIME`, for a buff spawn that names no respawn time.
const BUFF_RESPAWN_SECS: u32 = 180;
const DEFAULT_WORLD_OBJECT_SIZE: f32 = 0.389;
const SPIRIT_OF_REDEMPTION_SPELL: u32 = 27827;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Departure {
    /// It left by its own choice; a battleground still in play marks it a Deserter.
    Deserts,
    Removed,
}

pub(super) fn players(ctx: &ReducerContext, instance_id: u64) -> Vec<BattlegroundPlayer> {
    ctx.db
        .game_battleground_player()
        .by_instance()
        .filter(instance_id)
        .collect()
}

pub(super) fn entered(ctx: &ReducerContext, instance_id: u64) -> Vec<BattlegroundPlayer> {
    players(ctx, instance_id)
        .into_iter()
        .filter(|player| player.entered)
        .collect()
}

/// The Characters of each side that stand in the battleground.
pub(super) fn entered_counts(ctx: &ReducerContext, instance_id: u64) -> [u32; 2] {
    let mut counts = [0u32; 2];
    for player in entered(ctx, instance_id) {
        counts[usize::from(player.side.min(1))] += 1;
    }
    counts
}

/// The places of each side that a Character holds: inside, on its way in, or invited.
pub(super) fn held_places(ctx: &ReducerContext, battleground: &Battleground) -> [u32; 2] {
    let mut held = queue::invited(ctx, battleground);
    for player in players(ctx, battleground.instance_id) {
        held[usize::from(player.side.min(1))] += 1;
    }
    held
}

pub(super) fn objects(ctx: &ReducerContext, instance_id: u64) -> Vec<BattlegroundObject> {
    ctx.db
        .game_battleground_object()
        .by_instance()
        .filter(instance_id)
        .collect()
}

pub(super) fn event_objects(
    ctx: &ReducerContext,
    instance_id: u64,
    event: u8,
) -> Vec<BattlegroundObject> {
    ctx.db
        .game_battleground_object()
        .by_event()
        .filter((instance_id, event))
        .collect()
}

/// A `game_graveyard` row as a pose, facing `facing` when the caller knows better than the row.
pub(super) fn safe_loc(
    ctx: &ReducerContext,
    id: u32,
    facing: Option<f32>,
) -> Option<crate::graveyard::Graveyard> {
    ctx.db
        .game_graveyard()
        .id()
        .find(id)
        .map(|loc| crate::graveyard::Graveyard {
            map: loc.map_id,
            x: loc.x,
            y: loc.y,
            z: loc.z,
            o: facing.unwrap_or(loc.o),
        })
}

pub(super) fn start_position(
    ctx: &ReducerContext,
    template: &BattlegroundTemplate,
    side: Side,
) -> Option<crate::graveyard::Graveyard> {
    match side {
        Side::Alliance => safe_loc(
            ctx,
            template.alliance_start_loc,
            Some(template.alliance_start_o),
        ),
        Side::Horde => safe_loc(ctx, template.horde_start_loc, Some(template.horde_start_o)),
    }
}

/// A shown copy respawns on the next creature pass.
fn show_creature(ctx: &ReducerContext, mut object: BattlegroundObject, shows: bool) {
    let guid = object.copy;
    let spawns = ctx.db.game_creature_spawn();
    let Some(mut spawn) = spawns.guid().find(guid) else {
        return;
    };
    if shows {
        if ctx.db.game_world_entity().guid().find(guid).is_some() {
            return;
        }
        spawn.respawn_at = crate::time::now(ctx);
    } else {
        if let Some(guide) = ctx.db.game_world_entity().guid().find(guid) {
            crate::creatures::despawn_creature_entity(ctx, guid);
            if guide.npc_flags & npc_flags::SPIRITGUIDE != 0 {
                guide_gone(ctx, &guide);
            }
        }
        spawn.respawn_at = crate::time::timer_never(ctx);
        spawn.despawn_at = crate::time::timer_never(ctx);
    }
    if !shows && object.heal_due_micros != 0 {
        object.heal_due_micros = 0;
        ctx.db.game_battleground_object().id().update(object);
    }
    spawns.guid().update(spawn);
}

/// vmangos `npc_spirit_guideAI::CorpseRemoved`: ghosts waiting at a guide that goes repop.
fn guide_gone(ctx: &ReducerContext, guide: &WorldEntity) {
    // IsWithinDistInMap measures the gap between both bounding radii.
    let reach = shared::SPIRIT_HEAL_RANGE_YD + crate::combat::reach::bounding_radius(ctx, guide);
    for player in entered(ctx, guide.instance_id) {
        if !player.awaits_resurrection {
            continue;
        }
        let near = ctx
            .db
            .game_world_entity()
            .guid()
            .find(player.character_guid)
            .is_some_and(|ghost| {
                let range = reach + crate::combat::reach::bounding_radius(ctx, &ghost);
                ghost.dead
                    && crate::helpers::in_same_partition(&ghost, guide.map_id, guide.instance_id)
                    && crate::world::distance_sq(ctx, &ghost, guide) < range * range
            });
        if !near {
            continue;
        }
        repop(ctx, player.character_guid);
    }
}

fn repop(ctx: &ReducerContext, guid: u64) {
    let Some((graveyard, instance_id)) = super::release_graveyard(ctx, guid) else {
        return;
    };
    if let Err(refusal) = crate::world::teleport(
        ctx,
        guid,
        graveyard.map,
        instance_id,
        [graveyard.x, graveyard.y, graveyard.z, graveyard.o],
    ) {
        spacetimedb::log::warn!("could not return {guid} to its battleground graveyard: {refusal}");
    }
}

pub(super) fn show_event(
    ctx: &ReducerContext,
    instance_id: u64,
    event: u8,
    variant: u8,
    shows: bool,
) {
    if shows {
        show_event_after(ctx, instance_id, event, variant, 0);
        return;
    }
    for object in event_objects(ctx, instance_id, event) {
        if object.variant != variant {
            continue;
        }
        if object.is_gameobject {
            crate::gameobject::show_for_events(ctx, object.copy, false);
        } else {
            show_creature(ctx, object, false);
        }
    }
}

/// vmangos `SpawnEvent` with a delay: creatures show at once, GameObjects `delay_secs` later.
pub(super) fn show_event_after(
    ctx: &ReducerContext,
    instance_id: u64,
    event: u8,
    variant: u8,
    delay_secs: u32,
) {
    let shows_at = crate::time::now_micros(ctx) + u64::from(delay_secs) * 1_000_000;
    for object in event_objects(ctx, instance_id, event) {
        if object.variant != variant {
            continue;
        }
        if !object.is_gameobject {
            show_creature(ctx, object, true);
        } else if delay_secs == 0 {
            crate::gameobject::show_for_events(ctx, object.copy, true);
        } else if let Some(mut hidden) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(object.copy)
            .filter(|object| object.despawned && object.respawn_at_micros == 0)
        {
            // The respawn pass shows it when the time comes.
            hidden.respawn_at_micros = shows_at;
            hidden.update(ctx);
        }
    }
}

pub(super) fn open_gates(ctx: &ReducerContext, instance_id: u64) {
    for object in event_objects(ctx, instance_id, event::DOOR) {
        if !object.is_gameobject {
            continue;
        }
        if let Some(mut gate) = ctx.db.game_gameobject().guid().find(object.copy) {
            gate.state = 1;
            gate.update(ctx);
        }
    }
}

pub(super) fn event_of(ctx: &ReducerContext, instance_id: u64, object_guid: u64) -> Option<u8> {
    ctx.db
        .game_battleground_object()
        .by_copy()
        .filter(object_guid)
        .find(|object| object.is_gameobject && object.instance_id == instance_id)
        .map(|object| object.event)
}

fn bind_objects(ctx: &ReducerContext, map_id: u32, instance_id: u64) {
    let copies: Vec<crate::gameobject::GameObject> = ctx
        .db
        .game_gameobject()
        .by_map()
        .filter(map_id)
        .filter(|object| object.instance_id == instance_id)
        .collect();
    let bound = ctx.db.game_battleground_object();
    let bind = |event: u8, variant: u8, is_gameobject: bool, copy: u64| {
        bound.insert(BattlegroundObject {
            id: 0,
            instance_id,
            event,
            variant,
            is_gameobject,
            copy,
            heal_due_micros: 0,
        });
    };
    for spawn in ctx.db.game_battleground_spawn().by_map().filter(map_id) {
        let copy = if spawn.is_gameobject {
            ctx.db
                .game_gameobject()
                .guid()
                .find(spawn.spawn)
                .and_then(|source| {
                    copies.iter().find(|copy| {
                        copy.template_entry == source.template_entry
                            && (copy.x, copy.y, copy.z) == (source.x, source.y, source.z)
                    })
                })
                .map(|copy| copy.guid)
        } else {
            ctx.db
                .game_creature_spawn()
                .by_source_guid()
                .filter(spawn.spawn)
                .find(|copy| copy.instance_id == instance_id)
                .map(|copy| copy.guid)
        };
        match copy {
            Some(copy) => bind(spawn.event, spawn.variant, spawn.is_gameobject, copy),
            None => spacetimedb::log::warn!(
                "battleground instance {instance_id}: event spawn {} has no copy",
                spawn.spawn
            ),
        }
    }
}

/// vmangos `CreateNewBattleGround`.
pub(super) fn create(
    ctx: &ReducerContext,
    template: &BattlegroundTemplate,
    bracket: u8,
) -> Result<Battleground, String> {
    let rules = rules::of(template.kind).ok_or("battleground type has no rules")?;
    if !crate::instance::hosts_instance_populations(ctx) {
        return Err("this Shard hosts no Instance populations".into());
    }
    let instance_id = crate::instance::create_instance(ctx, 0, template.map_id, 0)?;
    let table = ctx.db.game_battleground();
    let mut listed: Vec<u32> = table
        .by_kind()
        .filter(template.kind)
        .filter(|running| running.bracket == bracket)
        .map(|running| running.client_instance)
        .collect();
    listed.sort_unstable();
    let mut client_instance = 1;
    for number in listed {
        if number == client_instance {
            client_instance += 1;
        }
    }
    let initial = if template.kind == shared::ALTERAC_VALLEY {
        super::alterac::INITIAL_SCORE
    } else {
        0
    };
    let battleground = table.insert(Battleground {
        instance_id,
        kind: template.kind,
        map_id: template.map_id,
        bracket,
        client_instance,
        status: status::WAIT_JOIN as u8,
        created_micros: now_micros(ctx),
        prepared_micros: 0,
        started_micros: 0,
        ended_micros: 0,
        winner: shared::WINNER_NONE,
        progress: 0,
        short_handed_micros: 0,
        short_handed_left_ms: 0,
        next_resurrection_micros: 0,
        alliance_score: initial,
        horde_score: initial,
        holiday_at_creation: rewards::holiday(ctx, template.kind),
        alliance_tamed_mounts: 0,
        horde_tamed_mounts: 0,
    });
    bind_objects(ctx, template.map_id, instance_id);
    rules.created(ctx, &battleground);
    // Instance creation can materialize the starting guides before the battle exists.
    for unit in ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((template.map_id, instance_id))
    {
        guide_spawned(ctx, &unit);
    }
    ensure_tick(ctx);
    Ok(battleground)
}

/// Whether a living pet still stands in the Instance, waiting to be brought to its owner.
fn holds_a_pet(ctx: &ReducerContext, battleground: &Battleground) -> bool {
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((battleground.map_id, battleground.instance_id))
        .any(|entity| !entity.dead && crate::creatures::pet_power::is_character_pet(&entity))
}

fn destroy(ctx: &ReducerContext, battleground: &Battleground) {
    if let Some(rules) = rules::of(battleground.kind) {
        rules.destroyed(ctx, battleground);
    }
    let bound = ctx.db.game_battleground_object();
    for object in objects(ctx, battleground.instance_id) {
        bound.id().delete(object.id);
    }
    let scores = ctx.db.game_battleground_score();
    for score in scores
        .by_instance()
        .filter(battleground.instance_id)
        .collect::<Vec<_>>()
    {
        scores.id().delete(score.id);
    }
    let openings = ctx.db.game_battleground_opening();
    for opening in openings
        .by_instance()
        .filter(battleground.instance_id)
        .collect::<Vec<_>>()
    {
        openings.caster_guid().delete(opening.caster_guid);
    }
    crate::instance::teardown_instance(ctx, battleground.instance_id);
    ctx.db
        .game_battleground()
        .instance_id()
        .delete(battleground.instance_id);
}

/// SMSG_BATTLEFIELD_STATUS of a Character admitted to `battleground`.
pub(super) fn inside_status(
    battleground: &Battleground,
    player: &BattlegroundPlayer,
    now: i64,
) -> BattlefieldStatus {
    let ending = u32::from(battleground.status) == status::WAIT_LEAVE;
    BattlefieldStatus {
        queue_slot: u32::from(player.queue_slot),
        map_id: battleground.map_id,
        bracket: battleground.bracket,
        client_instance: battleground.client_instance,
        status: status::IN_PROGRESS,
        time_1: if ending {
            shared::AUTOREMOVE_MS.saturating_sub(elapsed_ms(battleground.ended_micros, now))
        } else {
            0
        },
        time_2: if battleground.prepared_micros == 0 {
            0
        } else {
            elapsed_ms(battleground.prepared_micros, now)
        },
    }
}

fn shed_spell(ctx: &ReducerContext, unit_guid: u64, spell_id: u32) {
    let auras: Vec<_> = crate::spell::auras_on(ctx, unit_guid)
        .filter(|aura| aura.spell_id == spell_id)
        .collect();
    if !auras.is_empty() {
        crate::spell::shed_auras(ctx, auras);
    }
}

/// Resurrects a dead Character with full health, as vmangos `ResurrectPlayer(1.0f)`.
fn revive(ctx: &ReducerContext, character_guid: u64) {
    if let Some(entity) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .filter(|entity| entity.dead)
    {
        crate::corpse::revive_at(ctx, entity, 100);
    }
}

pub(super) fn entrant(
    battleground: &Battleground,
    side: Side,
    row: &BattlegroundQueuePlayer,
) -> BattlegroundPlayer {
    BattlegroundPlayer {
        character_guid: row.character_guid,
        instance_id: battleground.instance_id,
        side: side.index(),
        raid_slot: RaidSlot::default().wire(),
        raid_id: 0,
        queue_slot: row.queue_slot,
        entered: false,
        entered_micros: 0,
        awaits_resurrection: false,
        killing_blows: 0,
        honorable_kills: 0,
        deaths: 0,
        bonus_honor: 0,
        objective_1: 0,
        objective_2: 0,
        towers_assaulted: 0,
        towers_defended: 0,
        return_map: row.return_map,
        return_x: row.return_x,
        return_y: row.return_y,
        return_z: row.return_z,
        return_o: row.return_o,
        spirit_heal_pet_id: 0,
        raid_leader: false,
        spirit_heal_entry: 0,
        spirit_heal_spell: 0,
    }
}

pub(crate) fn prepare_transfer(ctx: &ReducerContext, guid: u64) {
    revive(ctx, guid);
    crate::taxi::end_flight(ctx, guid);
    crate::away::end_afk(ctx, guid);
}

/// A refused teleport must roll back the whole answer, including any departure or taxi stop.
pub(super) fn admit(
    ctx: &ReducerContext,
    battleground: &Battleground,
    template: &BattlegroundTemplate,
    group: &BattlegroundQueueGroup,
    row: &BattlegroundQueuePlayer,
) -> Result<bool, crate::actor::ActionRefusal> {
    let guid = row.character_guid;
    let Some(side) = Side::from_index(group.side) else {
        return Ok(false);
    };
    let Some(start) = start_position(ctx, template, side) else {
        spacetimedb::log::error!(
            "battleground type {} has no start position for its {side:?} side",
            template.kind
        );
        return Ok(false);
    };
    let player = entrant(battleground, side, row);
    revive(ctx, guid);
    crate::taxi::end_flight(ctx, guid);
    notify::status(
        ctx,
        guid,
        &inside_status(battleground, &player, now_micros(ctx)),
    );
    // HandleBattleFieldPortOpcode clears the old slot after announcing the new one.
    // RemovePlayerAtLeave(false, true) neither returns the Character nor marks it Deserter.
    depart(ctx, guid, Departure::Removed, false);
    ctx.db.game_battleground_player().insert(player);
    crate::away::end_afk(ctx, guid);
    let pose = [start.x, start.y, start.z, start.o];
    crate::world::teleport(
        ctx,
        guid,
        battleground.map_id,
        battleground.instance_id,
        pose,
    )?;
    // A Character with a World Session arrives when its client has loaded the map.
    arrived(ctx, guid);
    Ok(true)
}

fn roster(ctx: &ReducerContext, instance_id: u64, side: u8) -> RosterPayload {
    let mut members: Vec<BattlegroundPlayer> = entered(ctx, instance_id)
        .into_iter()
        .filter(|player| player.side == side)
        .collect();
    members.sort_unstable_by_key(|player| (player.entered_micros, player.character_guid));
    let leader = members.iter().find(|m| m.raid_leader).or(members.first());
    let raid = members
        .first()
        .and_then(|member| ctx.db.game_group().group_id().find(member.raid_id));
    RosterPayload {
        leader: raid.as_ref().map_or_else(
            || leader.map_or(0, |p| p.character_guid),
            |group| group.leader_guid,
        ),
        loot_method: crate::group::loot_method::GROUP,
        loot_threshold: 2,
        master_looter_guid: 0,
        kind: GroupKind::Raid,
        members: members
            .iter()
            .map(|member| RosterMember {
                guid: member.character_guid,
                name: crate::native::realm_party::name(ctx, member.character_guid)
                    .unwrap_or_default(),
                slot: RaidSlot::from_wire_or_default(member.raid_slot),
            })
            .collect(),
        target_icons: raid.map_or_else(Vec::new, |group| {
            crate::group::target_icons_of(ctx, group.group_id)
        }),
    }
}

pub(super) fn send_rosters(ctx: &ReducerContext, instance_id: u64, side: u8) {
    let roster = roster(ctx, instance_id, side);
    for member in &roster.members {
        notify::roster(ctx, member.guid, &roster);
    }
}

/// vmangos `BattleGround::AddPlayer`; does nothing until the Character stands inside.
pub(crate) fn arrived(ctx: &ReducerContext, character_guid: u64) {
    let Some((battleground, player)) = super::participation(ctx, character_guid) else {
        return;
    };
    let stands_inside = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_some_and(|entity| {
            entity.map_id == battleground.map_id && entity.instance_id == battleground.instance_id
        });
    if stands_inside && !player.entered {
        join_raid(ctx, battleground, player);
    }
}

// Only an arriving party leader can displace an incumbent. If the incumbent
// left, retain the first remaining arrival even when the next player joins.
fn appoint_on_entry(
    team: &mut [BattlegroundPlayer],
    arrival: &mut BattlegroundPlayer,
    leads_party: bool,
) -> Option<usize> {
    let incumbent = team.iter().position(|p| p.raid_leader);
    arrival.raid_leader = leads_party || team.is_empty();
    if leads_party {
        let i = incumbent?;
        team[i].raid_leader = false;
        return Some(i);
    }
    if incumbent.is_some() {
        return None;
    }
    let (i, member) = team
        .iter_mut()
        .enumerate()
        .min_by_key(|(_, p)| (p.entered_micros, p.character_guid))?;
    member.raid_leader = true;
    Some(i)
}

fn join_raid(ctx: &ReducerContext, mut battleground: Battleground, mut player: BattlegroundPlayer) {
    let character_guid = player.character_guid;
    let now = now_micros(ctx);
    let side = player.side;
    let mut team: Vec<_> = entered(ctx, battleground.instance_id)
        .into_iter()
        .filter(|other| other.side == side)
        .collect();
    let leads_party = crate::group::group_of(ctx, character_guid)
        .and_then(|own| ctx.db.game_group().group_id().find(own.group_id))
        .is_some_and(|own| own.leader_guid == character_guid);
    if let Some(i) = appoint_on_entry(&mut team, &mut player, leads_party) {
        ctx.db
            .game_battleground_player()
            .character_guid()
            .update(team[i].clone());
    }
    super::raid::join(ctx, &mut player);
    player.entered = true;
    player.entered_micros = now;
    ctx.db
        .game_battleground_player()
        .character_guid()
        .update(player);
    crate::native::member_stats::battle_raid_changed(ctx, character_guid);
    if battleground.prepared_micros == 0 {
        battleground.prepared_micros = now;
        battleground = ctx
            .db
            .game_battleground()
            .instance_id()
            .update(battleground);
    }
    for other in entered(ctx, battleground.instance_id) {
        if other.side == side && other.character_guid != character_guid {
            notify::player_joined(ctx, other.character_guid, character_guid);
        }
    }
    send_rosters(ctx, battleground.instance_id, side);
    if u32::from(battleground.status) == status::WAIT_LEAVE {
        notify::client_control(ctx, character_guid, false);
        notify::scoreboard(ctx, character_guid);
        if let Some(player) = super::player(ctx, character_guid) {
            notify::status(
                ctx,
                character_guid,
                &inside_status(&battleground, &player, now),
            );
        }
    }
}

/// A Character that is not in the world rests where it queued instead of in the battleground.
fn rest_at_return_point(ctx: &ReducerContext, player: &BattlegroundPlayer) {
    let Some(mut character) = crate::helpers::character_by_guid(ctx, player.character_guid)
        .filter(|character| character.pending_instance_id == player.instance_id)
    else {
        return;
    };
    character.map_id = player.return_map;
    character.x = player.return_x;
    character.y = player.return_y;
    character.z = player.return_z;
    character.orientation = player.return_o;
    character.pending_instance_id = 0;
    ctx.db.game_character().guid().update(character);
}

// QuestComplete_npc_AVBlood_collector counts one mount, even with no delivery item.
pub(crate) fn reward_tamed_mount(
    ctx: &ReducerContext,
    giver: u32,
    character: u64,
    quest: u32,
) -> bool {
    if !matches!(giver, 13616 | 13617) || !matches!(quest, 7001 | 7027) {
        return false;
    }
    let Some((mut battle, player)) = super::participation(ctx, character) else {
        return true;
    };
    let Some(side) = Side::from_index(player.side) else {
        return true;
    };
    if count_mount(&mut battle, side) {
        ctx.db.game_battleground().instance_id().update(battle);
    }
    true
}

fn count_mount(battle: &mut Battleground, side: Side) -> bool {
    if battle.kind != shared::ALTERAC_VALLEY {
        return false;
    }
    let mounts = match side {
        Side::Alliance => &mut battle.alliance_tamed_mounts,
        Side::Horde => &mut battle.horde_tamed_mounts,
    };
    *mounts = mounts.wrapping_add(1);
    true
}

fn deserts(ctx: &ReducerContext, battleground: &Battleground, character_guid: u64) -> bool {
    let in_play = matches!(
        u32::from(battleground.status),
        status::WAIT_JOIN | status::IN_PROGRESS
    );
    in_play
        && !crate::gm::in_mode(ctx, character_guid)
        && queue::setting(ctx, "Battleground.CastDeserter", 1) != 0
}

pub(crate) fn leave(ctx: &ReducerContext, character_guid: u64, departure: Departure) {
    depart(ctx, character_guid, departure, true);
}

/// A participant that teleports to another partition deserts, as vmangos `Player::TeleportTo`.
pub(crate) fn teleporting(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
) {
    let stays = super::participation(ctx, character_guid).is_none_or(|(battleground, _)| {
        battleground.map_id == map_id && battleground.instance_id == instance_id
    });
    if !stays {
        depart(ctx, character_guid, Departure::Deserts, false);
    }
}

fn save_for_port(pet: &WorldEntity, creating_spell: u32, duration_ms: u32) -> Option<PortPet> {
    // SpellDuration.dbc uses -1 (imported as u32::MAX) for permanent demon summons.
    let permanent = matches!(duration_ms, 0 | u32::MAX);
    (!pet.dead && pet.health > 0 && permanent).then_some(PortPet {
        character_guid: pet.owner_guid,
        entry: pet.entry,
        creating_spell,
        health: pet.health,
        power: pet.shown_pool().current,
    })
}

pub(crate) fn port_pet(ctx: &ReducerContext, guid: u64) {
    if let Some(pet) = crate::creatures::pet_of(ctx, guid).filter(|pet| !pet.dead) {
        save_current_summon(ctx, &pet);
    }
    crate::creatures::despawn_pets_on_departure(ctx, guid);
}

fn save_current_summon(ctx: &ReducerContext, pet: &WorldEntity) {
    let kind = ctx.db.game_live_pet_kind().pet_guid().find(pet.guid);
    if kind.as_ref().is_none_or(|kind| kind.hunter_pet_id == 0) {
        let spell = kind.map_or(0, |kind| kind.creating_spell);
        let duration = ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell)
            .map_or(0, |row| row.duration_ms);
        if let Some(saved) = save_for_port(pet, spell, duration) {
            let table = ctx.db.game_battleground_port_pet();
            table.character_guid().delete(pet.owner_guid);
            table.insert(saved);
            crate::creatures::hunter_pet_aura::save(ctx, 0, pet, false);
        }
    }
}

/// The pending summon belongs to the Character and survives Instance teardown or transfer.
pub(crate) fn restore_port_pet(ctx: &ReducerContext, guid: u64) {
    let table = ctx.db.game_battleground_port_pet();
    let Some(saved) = table.character_guid().find(guid) else {
        return;
    };
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_none_or(|owner| owner.dead)
        || crate::taxi::is_in_flight(ctx, guid)
    {
        return;
    }
    table.character_guid().delete(guid);
    if crate::creatures::pet_of(ctx, guid).is_some() {
        return;
    }
    crate::creatures::summon_pet(ctx, guid, saved.entry, saved.creating_spell);
    if let Some(pet) = crate::creatures::pet_of(ctx, guid) {
        crate::creatures::hunter_pet_aura::restore(ctx, guid, 0, pet.guid);
    }
    if let Some(mut pet) = crate::creatures::pet_of(ctx, guid) {
        pet.health = saved.health.min(pet.max_health);
        pet.set_each_pool(|pool| saved.power.min(pool.max));
        pet.update(ctx);
    }
}

/// vmangos `Player::LeaveBattleground`; `returns` sends the Character back to where it queued.
fn depart(ctx: &ReducerContext, character_guid: u64, departure: Departure, returns: bool) {
    let Some(player) = super::player(ctx, character_guid) else {
        return;
    };
    ctx.db
        .game_battleground_player()
        .character_guid()
        .delete(character_guid);
    super::raid::left(ctx, &player);
    if player.entered {
        crate::native::member_stats::battle_raid_changed(ctx, character_guid);
    }
    let battleground = ctx
        .db
        .game_battleground()
        .instance_id()
        .find(player.instance_id);
    let in_world = ctx.db.game_world_entity().guid().find(character_guid);
    if let Some(battleground) = &battleground {
        if let Some(rules) = rules::of(battleground.kind) {
            rules.player_left(ctx, battleground, &player);
        }
    }
    if in_world.is_some() {
        shed_spell(ctx, character_guid, shared::WAITING_TO_RESURRECT_SPELL);
        revive(ctx, character_guid);
    }
    let marked = departure == Departure::Deserts
        && battleground
            .as_ref()
            .is_some_and(|battleground| deserts(ctx, battleground, character_guid));
    // A client that disconnects while it loads has no entity, and its Character still deserts.
    if marked {
        if let Some(character) = crate::helpers::character_by_guid(ctx, character_guid) {
            crate::spell::apply_spell_auras(
                ctx,
                shared::DESERTER_SPELL,
                character_guid,
                character.level,
                1,
            );
        }
    }
    notify::status_none(ctx, character_guid, player.queue_slot);
    if player.entered {
        notify::roster_left(ctx, character_guid);
    }
    if let Some(battleground) = battleground.as_ref().filter(|_| player.entered) {
        if u32::from(battleground.status) != status::WAIT_LEAVE {
            for other in entered(ctx, battleground.instance_id) {
                if other.side == player.side {
                    notify::player_left(ctx, other.character_guid, character_guid);
                }
            }
        }
        send_rosters(ctx, battleground.instance_id, player.side);
    }
    let stands_inside = in_world
        .as_ref()
        .is_some_and(|entity| entity.instance_id == player.instance_id);
    if returns && stands_inside {
        let pose = [
            player.return_x,
            player.return_y,
            player.return_z,
            player.return_o,
        ];
        if let Err(refusal) =
            crate::world::teleport(ctx, character_guid, player.return_map, 0, pose)
        {
            spacetimedb::log::warn!(
                "{character_guid} could not return to where it queued: {refusal}"
            );
            // It must still leave the battleground, so it goes home.
            if let Err(refusal) = crate::character::recall_to_home(ctx, character_guid) {
                spacetimedb::log::error!(
                    "{character_guid} could not leave its battleground: {refusal}"
                );
            }
        }
    } else if returns && in_world.is_none() {
        rest_at_return_point(ctx, &player);
    }
    if let Some(battleground) = battleground {
        if u32::from(battleground.status) != status::WAIT_LEAVE {
            if let Some(template) = super::template(ctx, battleground.kind) {
                queue::update(ctx, &template, battleground.bracket);
            }
        }
    }
}

/// Must run before the live entity is stored, so the Character is stored where it queued.
pub(crate) fn logged_out(ctx: &ReducerContext, character_guid: u64) {
    queue::session_ended(ctx, character_guid);
    // WorldSession::LogoutPlayer completes a pending port before leaving.
    // The raid sees both transitions even when the client never acknowledged.
    if let Some((battleground, player)) =
        super::participation(ctx, character_guid).filter(|(_, player)| !player.entered)
    {
        join_raid(ctx, battleground, player);
    }
    leave(ctx, character_guid, Departure::Deserts);
}

pub(super) fn forget_character(ctx: &ReducerContext, character_guid: u64) {
    leave(ctx, character_guid, Departure::Removed);
}

fn login_exit(
    player: Option<&BattlegroundPlayer>,
    saved: Option<super::tables::BattlegroundEntryPoint>,
    valid_map: impl Fn(u32) -> bool,
) -> Option<(u32, [f32; 4])> {
    let from_queue = saved.map(|p| (p.map_id, [p.x, p.y, p.z, p.orientation]));
    let from_battle = player.map(|p| {
        (
            p.return_map,
            [p.return_x, p.return_y, p.return_z, p.return_o],
        )
    });
    [from_battle, from_queue]
        .into_iter()
        .flatten()
        .find(|&(map, [x, y, z, o])| {
            shared::kind_of_map(map).is_none()
                && valid_map(map)
                && lyracore_shared::movement_flags::valid_position(x, y, z, o)
        })
}

/// Player::_LoadBGData and LoadFromDB restore the join point even when the old
/// battleground is still present. World ports never take this login path.
pub(crate) fn restore_at_login(
    ctx: &ReducerContext,
    character: &mut crate::character::Character,
) -> bool {
    use super::tables::game_battleground_entry_point;
    use crate::game_map;
    if shared::kind_of_map(character.map_id).is_none() {
        return false;
    }
    let guid = character.guid;
    let player = super::player(ctx, guid);
    let points = ctx.db.game_battleground_entry_point();
    let exit = login_exit(player.as_ref(), points.character_guid().find(guid), |map| {
        ctx.db
            .game_map()
            .id()
            .find(map)
            .is_some_and(|row| row.map_type != 3)
    });
    if player.is_some() {
        depart(ctx, guid, Departure::Removed, false);
    }
    points.character_guid().delete(guid);
    if let Some((map, [x, y, z, o])) = exit {
        character.map_id = map;
        character.x = x;
        character.y = y;
        character.z = z;
        character.orientation = o;
        character.zone_id = crate::terrain::zone_id_at(ctx, map, x, y).unwrap_or_default();
    } else {
        character.map_id = character.home_map;
        character.x = character.home_x;
        character.y = character.home_y;
        character.z = character.home_z;
        character.zone_id = character.home_zone;
    }
    character.pending_instance_id = 0;
    true
}

/// Sends every Character in the battleground one line of `game_battleground_text`.
pub(super) fn say(
    ctx: &ReducerContext,
    instance_id: u64,
    kind: BattlegroundChat,
    source_guid: u64,
    text_id: u32,
) {
    let Some(text) = ctx.db.game_battleground_text().id().find(text_id) else {
        spacetimedb::log::warn!("battleground text {text_id} is not imported");
        return;
    };
    say_line(ctx, instance_id, kind, source_guid, &text.text);
}

/// Sends every Character in the battleground one line; `$n` names `source_guid`.
pub(super) fn say_line(
    ctx: &ReducerContext,
    instance_id: u64,
    kind: BattlegroundChat,
    source_guid: u64,
    line: &str,
) {
    for player in entered(ctx, instance_id) {
        notify::chat(ctx, player.character_guid, kind, source_guid, line);
    }
}

pub(super) fn play_sound(ctx: &ReducerContext, instance_id: u64, sound_id: u32) {
    for player in entered(ctx, instance_id) {
        notify::sound(ctx, player.character_guid, sound_id);
    }
}

pub(super) fn set_world_state(ctx: &ReducerContext, instance_id: u64, state: u32, value: i32) {
    for player in entered(ctx, instance_id) {
        notify::world_state(ctx, player.character_guid, state, value);
    }
}

/// The zone states a Character entering the partition sees after the default ones.
pub(crate) fn initial_world_states(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
) -> Vec<(u32, i32)> {
    if instance_id == 0 || shared::kind_of_map(map_id).is_none() {
        return Vec::new();
    }
    ctx.db
        .game_battleground()
        .instance_id()
        .find(instance_id)
        .filter(|battleground| battleground.map_id == map_id)
        .and_then(|battleground| {
            rules::of(battleground.kind).map(|rules| rules.world_states(ctx, &battleground))
        })
        .unwrap_or_default()
}

/// vmangos `BattleGround::EndBattleGround`.
pub(super) fn end(ctx: &ReducerContext, battleground: &Battleground, winner: Option<Side>) {
    let Some(mut battleground) = ctx
        .db
        .game_battleground()
        .instance_id()
        .find(battleground.instance_id)
        .filter(|current| u32::from(current.status) != status::WAIT_LEAVE)
    else {
        return;
    };
    let now = now_micros(ctx);
    if battleground.kind == shared::ALTERAC_VALLEY {
        super::alterac::end_rewards(ctx, &battleground, now);
    }
    battleground.status = status::WAIT_LEAVE as u8;
    battleground.ended_micros = now;
    battleground.winner = winner.map_or(shared::WINNER_NONE, Side::winner_byte);
    let battleground = ctx
        .db
        .game_battleground()
        .instance_id()
        .update(battleground);
    match winner {
        Some(Side::Alliance) => play_sound(ctx, battleground.instance_id, sound::ALLIANCE_WINS),
        Some(Side::Horde) => play_sound(ctx, battleground.instance_id, sound::HORDE_WINS),
        None => {}
    }
    let inside = entered(ctx, battleground.instance_id);
    let won = |player: &BattlegroundPlayer| winner.is_some_and(|side| side.index() == player.side);
    let holiday = rewards::holiday(ctx, battleground.kind);
    for player in &inside {
        // Each award sends its own PvP credit.
        let grant = |reward| rewards::grant(ctx, &battleground, player.character_guid, reward);
        if holiday {
            grant(Reward::HolidayCompleted);
        }
        if won(player) {
            grant(Reward::MatchWon);
            if holiday {
                grant(Reward::HolidayWon);
            }
        }
    }
    freeze_scoreboard(ctx, battleground.instance_id);
    // Patch 1.8.4: the losing side earns a Mark only after ten minutes, preparation included.
    let losers_marked = elapsed_ms(battleground.prepared_micros, now) > shared::LOSER_MARK_MIN_MS;
    for player in inside {
        let guid = player.character_guid;
        let won = won(&player);
        revive(ctx, guid);
        crate::combat::disengage(ctx, guid);
        if won || losers_marked {
            rewards::mark(ctx, &battleground, guid, won);
        }
        let charm = crate::spell::charm::charm_of(ctx, guid);
        crate::combat::stop_combat_with_pets(ctx, guid);
        if let Some(charm) = charm {
            crate::combat::stop_combat_with_pets(ctx, charm.charmed_guid);
        }
        ctx.db
            .game_battleground_opening()
            .caster_guid()
            .delete(guid);
        notify::client_control(ctx, guid, false);
        notify::result(ctx, guid, won);
        notify::scoreboard(ctx, guid);
        notify::status(ctx, guid, &inside_status(&battleground, &player, now));
    }
    if let (Some(winner), Some(rules)) = (winner, rules::of(battleground.kind)) {
        say(
            ctx,
            battleground.instance_id,
            BattlegroundChat::SystemNeutral,
            0,
            rules.text(Announcement::Wins(winner)),
        );
    }
}

/// The scoreboard rows of the Characters standing in the battleground now.
fn live_scores(ctx: &ReducerContext, instance_id: u64) -> Vec<BattlegroundScore> {
    entered(ctx, instance_id)
        .into_iter()
        .map(|row| BattlegroundScore {
            id: 0,
            instance_id,
            character_guid: row.character_guid,
            rank: crate::honor::current_rank(ctx, row.character_guid),
            killing_blows: row.killing_blows,
            honorable_kills: row.honorable_kills,
            deaths: row.deaths,
            bonus_honor: row.bonus_honor,
            objective_1: row.objective_1,
            objective_2: row.objective_2,
            towers_assaulted: row.towers_assaulted,
            towers_defended: row.towers_defended,
        })
        .collect()
}

/// vmangos keeps the scoreboard of the end as `m_finalScore`.
fn freeze_scoreboard(ctx: &ReducerContext, instance_id: u64) {
    let scores = ctx.db.game_battleground_score();
    for row in live_scores(ctx, instance_id) {
        scores.insert(row);
    }
}

fn entered_status(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    let (battle, player) = super::participation(ctx, guid)?;
    player.entered.then_some(u32::from(battle.status))
}

pub(crate) fn match_ended(ctx: &ReducerContext, guid: u64) -> bool {
    entered_status(ctx, guid) == Some(status::WAIT_LEAVE)
}

/// vmangos Spell::CheckCast checks leap effects even on triggered spells.
pub(crate) fn blink_refused(ctx: &ReducerContext, guid: u64) -> bool {
    entered_status(ctx, guid).is_some_and(|phase| phase != status::IN_PROGRESS)
}

pub(super) fn score(
    ctx: &ReducerContext,
    character_guid: u64,
    add: impl FnOnce(&mut BattlegroundPlayer),
) {
    if let Some(mut player) = super::player(ctx, character_guid) {
        add(&mut player);
        ctx.db
            .game_battleground_player()
            .character_guid()
            .update(player);
    }
}

fn credited_killer(
    ctx: &ReducerContext,
    guid: u64,
    victim: &BattlegroundPlayer,
) -> Option<(BattlegroundPlayer, RewardPosition)> {
    let entities = ctx.db.game_world_entity();
    let mut killer = entities.guid().find(guid)?;
    if !killer.is_player() {
        killer = entities.guid().find(killer.owner_guid)?;
    }
    let player = super::player(ctx, killer.guid)?;
    let fallen = entities.guid().find(victim.character_guid)?;
    (player.entered && player.instance_id == victim.instance_id && credits_kill(&killer, &fallen))
        .then(|| (player, RewardPosition::of(ctx, &fallen)))
}

/// HandleKillPlayer compares the current faction templates before sharing the kill with the raid.
fn credits_kill(killer: &WorldEntity, victim: &WorldEntity) -> bool {
    killer.instance_id == victim.instance_id && killer.faction_template != victim.faction_template
}

/// IsWithinLootXPDist compares horizontal distance with both bounding radii.
#[derive(Clone, Copy)]
struct RewardPosition {
    map: u32,
    instance: u64,
    x: f32,
    y: f32,
    radius: f32,
}

impl RewardPosition {
    fn of(ctx: &ReducerContext, unit: &WorldEntity) -> Self {
        let at = crate::world::position(ctx, unit);
        Self {
            map: unit.map_id,
            instance: unit.instance_id,
            x: at.x,
            y: at.y,
            radius: crate::combat::reach::bounding_radius(ctx, unit),
        }
    }

    fn corpse(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        let corpse = ctx.db.game_corpse().guid().find(corpse_guid_for(guid))?;
        (!corpse.is_bones && corpse.owner_guid == guid).then_some(Self {
            map: corpse.map_id,
            instance: corpse.instance_id,
            x: corpse.x,
            y: corpse.y,
            // Corpses inherit DEFAULT_WORLD_OBJECT_SIZE.
            radius: DEFAULT_WORLD_OBJECT_SIZE,
        })
    }

    fn near(self, other: Self) -> bool {
        let limit = crate::group::GROUP_XP_RANGE + (self.radius + other.radius);
        self.map == other.map
            && self.instance == other.instance
            && (self.x - other.x).powi(2) + (self.y - other.y).powi(2) < limit * limit
    }

    fn credits(self, mate: Self, dead: bool, corpse: impl FnOnce() -> Option<Self>) -> bool {
        self.near(mate) || (dead && corpse().is_some_and(|body| self.near(body)))
    }
}

/// vmangos `BattleGround::HandleKillPlayer`.
pub(crate) fn character_killed(ctx: &ReducerContext, victim_guid: u64, killer_guid: Option<u64>) {
    let Some((battleground, victim)) = super::participation(ctx, victim_guid) else {
        return;
    };
    if u32::from(battleground.status) != status::IN_PROGRESS {
        return;
    }
    if let Some(rules) = rules::of(battleground.kind) {
        rules.player_killed(ctx, &battleground, &victim);
    }
    if let Some((killer, fell)) = killer_guid.and_then(|guid| credited_killer(ctx, guid, &victim)) {
        score(ctx, killer.character_guid, |row| {
            row.honorable_kills += 1;
            row.killing_blows += 1;
        });
        for mate in entered(ctx, battleground.instance_id) {
            if mate.side != killer.side || mate.character_guid == killer.character_guid {
                continue;
            }
            let near = ctx
                .db
                .game_world_entity()
                .guid()
                .find(mate.character_guid)
                .is_some_and(|mate| {
                    fell.credits(RewardPosition::of(ctx, &mate), mate.dead, || {
                        RewardPosition::corpse(ctx, mate.guid)
                    })
                });
            if near {
                score(ctx, mate.character_guid, |row| row.honorable_kills += 1);
            }
        }
    }
    let redemption = crate::spell::has_aura(ctx, victim_guid, SPIRIT_OF_REDEMPTION_SPELL);
    if !redemption {
        if let Some(mut body) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(victim_guid)
            .filter(|body| body.dead)
        {
            body.unit_flags |= lyracore_shared::constants::unit_flags::SKINNABLE;
            body.update(ctx);
        }
    }
    if !redemption {
        score(ctx, victim_guid, |row| row.deaths += 1);
    }
}

/// Player::AutoReSummonPet needs the identity from before RemovePet(PET_SAVE_REAGENTS).
/// An earlier manual dismissal must not be mistaken for dismissal on death.
pub(crate) fn remember_spirit_heal_pet(ctx: &ReducerContext, victim_guid: u64) {
    score(ctx, victim_guid, |row| {
        let pet_id = crate::creatures::hunter_pet_for_owner(ctx, victim_guid)
            .filter(|pet| {
                pet.presence == PetPresence::Out.code() || pet.presence == PetPresence::Dead.code()
            })
            .map_or(0, |pet| pet.pet_id);
        let (entry, spell) = crate::creatures::pet_of(ctx, victim_guid)
            .and_then(|pet| {
                let kind = ctx.db.game_live_pet_kind().pet_guid().find(pet.guid)?;
                (kind.hunter_pet_id == 0 && kind.creating_spell != 0)
                    .then_some((pet.entry, kind.creating_spell))
            })
            .unwrap_or_default();
        row.spirit_heal_pet_id = pet_id;
        row.spirit_heal_entry = entry;
        row.spirit_heal_spell = spell;
    });
}

/// vmangos `Player::CanUseBattleGroundObject`.
pub(super) fn can_use_objects(ctx: &ReducerContext, player: &BattlegroundPlayer) -> bool {
    const PRIEST: u8 = 5;
    let guid = player.character_guid;
    player.entered
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|entity| {
                !entity.dead
                    && entity.mount_display_id == 0
                    && !(entity.class() == PRIEST
                        && crate::spell::has_aura(ctx, guid, SPIRIT_OF_REDEMPTION_SPELL))
            })
        && !crate::gm::in_mode(ctx, guid)
        && !crate::spell::totally_immune(ctx, guid)
        && !crate::spell::cannot_react_or_lost_control(ctx, guid)
}

/// The spirit guide `guide_guid`, when the Character's battleground holds it beside the Character.
pub(super) fn spirit_guide(
    ctx: &ReducerContext,
    character_guid: u64,
    guide_guid: u64,
) -> Option<WorldEntity> {
    super::player(ctx, character_guid)?;
    let entities = ctx.db.game_world_entity();
    let ghost = entities.guid().find(character_guid)?;
    entities.guid().find(guide_guid).filter(|guide| {
        !guide.is_player()
            && guide.npc_flags & (npc_flags::SPIRITGUIDE | npc_flags::SPIRITHEALER) != 0
            && crate::helpers::in_same_partition(guide, ghost.map_id, ghost.instance_id)
    })
}

fn next_heal(now: i64) -> i64 {
    now + i64::from(shared::RESURRECTION_INTERVAL_MS) * 1000
}

const SPIRIT_HEAL_CHANNEL: u32 = 22011;
const SPIRIT_HEAL: u32 = 22012;

fn guide_side(guide: &WorldEntity) -> Option<Side> {
    if guide.dead || guide.instance_id == 0 || !matches!(guide.entry, 13116 | 13117) {
        return None;
    }
    rules::of(shared::kind_of_map(guide.map_id)?)?.spirit_guide_side(guide.entry)
}

fn guide_binding(ctx: &ReducerContext, guide: &WorldEntity) -> Option<BattlegroundObject> {
    ctx.db
        .game_battleground_object()
        .by_copy()
        .filter(guide.guid)
        .find(|object| !object.is_gameobject && object.instance_id == guide.instance_id)
}

pub(crate) fn guide_channel(
    ctx: &ReducerContext,
    guide: &WorldEntity,
) -> Option<lyracore_protocol::codec::ChannelView> {
    guide_side(guide)?;
    (guide_binding(ctx, guide)?.heal_due_micros != 0).then_some(
        lyracore_protocol::codec::ChannelView {
            object: None,
            spell_id: SPIRIT_HEAL_CHANNEL,
        },
    )
}

fn start_channel(ctx: &ReducerContext, guid: u64) {
    crate::native::spell::instant_cast(ctx, guid, SPIRIT_HEAL_CHANNEL, guid);
    crate::native::aura::channel_values(ctx, guid, None, SPIRIT_HEAL_CHANNEL);
}

pub(crate) fn guide_spawned(ctx: &ReducerContext, guide: &WorldEntity) {
    if guide_side(guide).is_none()
        || ctx
            .db
            .game_battleground()
            .instance_id()
            .find(guide.instance_id)
            .is_none()
    {
        return;
    }
    let table = ctx.db.game_battleground_object();
    let due = next_heal(now_micros(ctx));
    if let Some(mut binding) = guide_binding(ctx, guide) {
        binding.heal_due_micros = due;
        table.id().update(binding);
    } else {
        table.insert(BattlegroundObject {
            id: 0,
            instance_id: guide.instance_id,
            event: event::NONE,
            variant: 0,
            is_gameobject: false,
            copy: guide.guid,
            heal_due_micros: due,
        });
    }
    start_channel(ctx, guide.guid);
}

/// CMSG_AREA_SPIRIT_HEALER_QUERY: ms until the guide's next resurrection.
pub(crate) fn spirit_guide_time(
    ctx: &ReducerContext,
    character_guid: u64,
    guide_guid: u64,
) -> Option<u32> {
    let guide = spirit_guide(ctx, character_guid, guide_guid)?;
    let due = guide_binding(ctx, &guide)?.heal_due_micros;
    Some(elapsed_ms(now_micros(ctx), due))
}

/// The ghost waits for its side's next resurrection, under the Waiting to Resurrect Aura.
pub(super) fn await_resurrection(ctx: &ReducerContext, character_guid: u64) {
    let Some(entity) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .filter(|entity| entity.dead)
    else {
        return;
    };
    if super::player(ctx, character_guid).is_none() {
        return;
    }
    crate::spell::apply_spell_auras(
        ctx,
        shared::WAITING_TO_RESURRECT_SPELL,
        character_guid,
        entity.level.min(255) as u8,
        1,
    );
    score(ctx, character_guid, |row| row.awaits_resurrection = true);
}

/// The Waiting to Resurrect Aura left the Character, so it waits for no resurrection.
pub(crate) fn resurrection_declined(ctx: &ReducerContext, character_guid: u64) {
    if super::player(ctx, character_guid).is_some_and(|player| player.awaits_resurrection) {
        score(ctx, character_guid, |row| row.awaits_resurrection = false);
    }
}

/// vmangos `Player::AutoReSummonPet` runs only after Spirit Heal, never on corpse reclaim.
fn return_pet(ctx: &ReducerContext, player: &BattlegroundPlayer) {
    let guid = player.character_guid;
    if crate::creatures::pet_of(ctx, guid).is_some() {
        return;
    }
    let spell = player.spirit_heal_spell;
    if spell != 0 && player.spirit_heal_entry != 0 {
        if ctx
            .db
            .game_creature_template()
            .entry()
            .find(player.spirit_heal_entry)
            .is_none()
        {
            return;
        }
        let mut plan = crate::items::ItemStoragePlan::read(ctx, guid);
        for (entry, count) in crate::spell::recipe_reagents(ctx, spell) {
            if plan.consume(entry, count).is_err() {
                return;
            }
        }
        if plan.commit(ctx).is_ok() {
            crate::creatures::summon_pet(ctx, guid, player.spirit_heal_entry, spell);
        }
        return;
    }
    if player.spirit_heal_pet_id == 0 {
        return;
    }
    let Some(pet) = crate::creatures::hunter_pet_for_owner(ctx, guid)
        .filter(|pet| pet.pet_id == player.spirit_heal_pet_id)
    else {
        return;
    };
    if pet.presence == PetPresence::Dead.code() {
        crate::creatures::revive_hunter_pet(ctx, guid, 100);
    } else {
        crate::creatures::call_hunter_pet(ctx, guid);
    }
}

fn resurrect_waiting(ctx: &ReducerContext, battleground: &Battleground, now: i64) {
    let objects = ctx.db.game_battleground_object();
    let due: Vec<_> = objects
        .by_heal()
        .filter((battleground.instance_id, 1i64..=now))
        .collect();
    let entities = ctx.db.game_world_entity();
    let mut guides = Vec::new();
    for mut object in due {
        let live = entities
            .guid()
            .find(object.copy)
            .filter(|unit| {
                crate::helpers::in_same_partition(
                    unit,
                    battleground.map_id,
                    battleground.instance_id,
                )
            })
            .and_then(|unit| Some((guide_side(&unit)?, unit)));
        object.heal_due_micros = if live.is_some() { next_heal(now) } else { 0 };
        objects.id().update(object);
        if let Some((side, guide)) = live {
            crate::native::aura::channel_values(ctx, guide.guid, None, 0);
            crate::native::spell::send_spell_go(ctx, guide.guid, SPIRIT_HEAL, guide.guid);
            start_channel(ctx, guide.guid);
            guides.push((side, guide));
        }
    }
    if guides.is_empty() {
        return;
    }
    let waiting = entered(ctx, battleground.instance_id)
        .into_iter()
        .filter(|player| player.awaits_resurrection);
    let reach_sq = shared::SPIRIT_HEAL_RANGE_YD * shared::SPIRIT_HEAL_RANGE_YD;
    for player in waiting {
        let Some(ghost) = entities.guid().find(player.character_guid).filter(|ghost| {
            ghost.dead
                && crate::helpers::in_same_partition(
                    ghost,
                    battleground.map_id,
                    battleground.instance_id,
                )
        }) else {
            continue;
        };
        let in_reach = guides.iter().any(|(side, guide)| {
            side.index() == player.side && crate::world::distance_sq(ctx, &ghost, guide) <= reach_sq
        });
        if in_reach {
            if u32::from(battleground.status) != status::IN_PROGRESS
                && !crate::gm::in_mode(ctx, player.character_guid)
            {
                repop(ctx, player.character_guid);
            }
            shed_spell(
                ctx,
                player.character_guid,
                shared::WAITING_TO_RESURRECT_SPELL,
            );
            score(ctx, player.character_guid, |row| {
                row.awaits_resurrection = false;
                row.spirit_heal_pet_id = 0;
                row.spirit_heal_entry = 0;
                row.spirit_heal_spell = 0;
            });
            revive(ctx, player.character_guid);
            return_pet(ctx, &player);
        }
    }
}

// Check the closest point on the reported movement segment. A stationary tick
// has just one point. IsWithinDistInMap excludes contact exactly at the limit.
fn crosses_buff(from: [f32; 3], to: [f32; 3], center: [f32; 3], reach: f32) -> bool {
    let [dx, dy, dz] = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let [x, y, z] = [
        center[0] - from[0],
        center[1] - from[1],
        center[2] - from[2],
    ];
    let length_sq = dx * dx + dy * dy + dz * dz;
    let t = if length_sq == 0.0 {
        0.0
    } else {
        ((x * dx + y * dy + z * dz) / length_sq).clamp(0.0, 1.0)
    };
    (x - t * dx).powi(2) + (y - t * dy).powi(2) + (z - t * dz).powi(2) < reach * reach
}

/// vmangos runs this from the trap GameObject's update; a taken buff hides until its respawn.
fn take_buffs(ctx: &ReducerContext, instance_id: u64, unit: &WorldEntity, from: Option<[f32; 3]>) {
    if unit.dead || !unit.is_player() {
        return;
    }
    let stands = crate::world::position(ctx, unit);
    let to = [stands.x, stands.y, stands.z];
    for object in event_objects(ctx, instance_id, event::NONE) {
        if !object.is_gameobject {
            continue;
        }
        let Some(mut buff) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(object.copy)
            .filter(|buff| !buff.despawned)
        else {
            continue;
        };
        let Some(trap) = ctx
            .db
            .game_gameobject_trap()
            .entry()
            .find(buff.template_entry)
        else {
            continue;
        };
        // A battleground trap has no radius of its own; vmangos reads its cooldown as one.
        if trap.cooldown_secs != 3 {
            continue;
        }
        // AnyPlayerInObjectRangeCheck uses IsWithinDistInMap with both bounding radii.
        let reach =
            3.0 + (DEFAULT_WORLD_OBJECT_SIZE + crate::combat::reach::bounding_radius(ctx, unit));
        if !crosses_buff(from.unwrap_or(to), to, [buff.x, buff.y, buff.z], reach) {
            continue;
        }
        let level = unit.level.min(255) as u8;
        if let Err(refusal) =
            crate::spell::cast_triggered(ctx, unit.guid, trap.spell_id, level, unit.guid)
        {
            spacetimedb::log::warn!("battleground buff {} not applied: {refusal}", trap.spell_id);
        }
        let respawn_secs = match buff.respawn_min_secs {
            0 => BUFF_RESPAWN_SECS,
            secs => secs,
        };
        buff.despawned = true;
        buff.respawn_at_micros = crate::time::now_micros(ctx) + u64::from(respawn_secs) * 1_000_000;
        let buff = buff.update(ctx);
        let rules = ctx
            .db
            .game_battleground()
            .instance_id()
            .find(instance_id)
            .and_then(|battleground| Some((rules::of(battleground.kind)?, battleground)));
        if let Some((rules, battleground)) = rules {
            rules.buff_taken(ctx, &battleground, &buff);
        }
    }
}

pub(crate) fn moved(ctx: &ReducerContext, unit: &WorldEntity, from: [f32; 3]) {
    if unit.instance_id == 0 || shared::kind_of_map(unit.map_id).is_none() {
        return;
    }
    take_buffs(ctx, unit.instance_id, unit, Some(from));
}

/// The Instance and side of the Battleground Raid the Character is in.
pub(crate) fn raid_of(ctx: &ReducerContext, character_guid: u64) -> Option<(u64, u8)> {
    super::player(ctx, character_guid)
        .filter(|player| player.entered)
        .map(|player| (player.instance_id, player.side))
}

pub(crate) fn raid_members(ctx: &ReducerContext, instance_id: u64, side: u8) -> Vec<u64> {
    entered(ctx, instance_id)
        .into_iter()
        .filter(|member| member.side == side)
        .map(|member| member.character_guid)
        .collect()
}

/// The Character's side in its battleground; `None` outside one.
pub(crate) fn raid_mates(ctx: &ReducerContext, character_guid: u64) -> Option<Vec<u64>> {
    let player = super::player(ctx, character_guid).filter(|player| player.entered)?;
    Some(
        entered(ctx, player.instance_id)
            .into_iter()
            .filter(|mate| mate.side == player.side && mate.character_guid != character_guid)
            .map(|mate| mate.character_guid)
            .collect(),
    )
}

pub(crate) fn leads_raid(ctx: &ReducerContext, character_guid: u64) -> bool {
    super::player(ctx, character_guid)
        .filter(|player| player.entered)
        .is_some_and(|player| roster(ctx, player.instance_id, player.side).leader == character_guid)
}

/// Who hears the Character's battleground chat; `None` when it may not speak there.
pub(crate) fn team_chat_audience(
    ctx: &ReducerContext,
    character_guid: u64,
    as_leader: bool,
) -> Option<Vec<u64>> {
    let player = super::player(ctx, character_guid).filter(|player| player.entered)?;
    let roster = roster(ctx, player.instance_id, player.side);
    if as_leader && roster.leader != character_guid {
        return None;
    }
    Some(roster.members.iter().map(|member| member.guid).collect())
}

/// MSG_PVP_LOG_DATA: the winner byte once the battleground has ended, and every scoreboard row.
pub(crate) fn scoreboard(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Option<(Option<u8>, Vec<ScoreRow>)> {
    let (battleground, _) = super::participation(ctx, character_guid)?;
    let ended = u32::from(battleground.status) == status::WAIT_LEAVE;
    let mut rows: Vec<BattlegroundScore> = if ended {
        ctx.db
            .game_battleground_score()
            .by_instance()
            .filter(battleground.instance_id)
            .collect()
    } else {
        live_scores(ctx, battleground.instance_id)
    };
    rows.sort_unstable_by_key(|row| row.character_guid);
    let scores = rows
        .into_iter()
        .map(|row| ScoreRow {
            guid: row.character_guid,
            rank: u32::from(row.rank),
            killing_blows: row.killing_blows,
            honorable_kills: row.honorable_kills,
            deaths: row.deaths,
            bonus_honor: row.bonus_honor,
            extra: if battleground.kind == shared::ALTERAC_VALLEY {
                vec![
                    row.objective_1,
                    row.objective_2,
                    row.towers_assaulted,
                    row.towers_defended,
                    0,
                    0,
                    0,
                ]
            } else {
                vec![row.objective_1, row.objective_2]
            },
        })
        .collect();
    Some((ended.then_some(battleground.winner), scores))
}

/// MSG_BATTLEGROUND_PLAYER_POSITIONS: flag carriers only, since a side is one raid.
pub(crate) fn positions(ctx: &ReducerContext, character_guid: u64) -> Option<Vec<(u64, f32, f32)>> {
    let (battleground, player) = super::participation(ctx, character_guid)?;
    let side = Side::from_index(player.side)?;
    let carriers = rules::of(battleground.kind)
        .map(|rules| rules.flag_carriers(ctx, &battleground, side))
        .unwrap_or_default();
    Some(
        carriers
            .into_iter()
            .filter_map(|guid| ctx.db.game_world_entity().guid().find(guid))
            .map(|carrier| {
                let at = crate::world::position(ctx, &carrier);
                (carrier.guid, at.x, at.y)
            })
            .collect(),
    )
}

fn short_handed_warning(before: u32, left_ms: u32) -> Option<String> {
    if before <= left_ms {
        return None;
    }
    if left_ms > 60_000 {
        (left_ms / 60_000 != before / 60_000).then(|| {
            format!(
                "Not enough players. This game will close in {} mins.",
                before / 60_000
            )
        })
    } else {
        (left_ms / 15_000 != before / 15_000).then(|| {
            format!(
                "Not enough players. This game will close in {} seconds.",
                before / 1000
            )
        })
    }
}

fn announce_short_handed(ctx: &ReducerContext, instance_id: u64, before: u32, left_ms: u32) {
    let Some(line) = short_handed_warning(before, left_ms) else {
        return;
    };
    for player in entered(ctx, instance_id) {
        if let Err(reason) =
            crate::chat::emit_system_message(ctx, player.character_guid, line.clone())
        {
            spacetimedb::log::debug!("battleground notice not sent: {reason}");
        }
    }
}

/// Returns whether it ended the battleground: the default grace period is five minutes.
fn check_short_handed(
    ctx: &ReducerContext,
    battleground: &mut Battleground,
    template: &BattlegroundTemplate,
    now: i64,
) -> bool {
    let counts = entered_counts(ctx, battleground.instance_id);
    let holds = |side: Side| counts[usize::from(side.index())] >= template.min_players_per_team;
    let limit = queue::setting(
        ctx,
        "BattleGround.PrematureFinishTimer",
        shared::PREMATURE_FINISH_MS,
    );
    if limit == 0 || (holds(Side::Alliance) && holds(Side::Horde)) {
        battleground.short_handed_micros = 0;
        battleground.short_handed_left_ms = 0;
        return false;
    }
    if battleground.short_handed_micros == 0 {
        battleground.short_handed_micros = now;
        battleground.short_handed_left_ms = limit;
        return false;
    }
    if cfg!(feature = "debug_reducers") && super::tables::queue_settings(ctx).testing {
        // BattleGround::Update freezes the remaining time, even for a match already in play.
        let spent = limit.saturating_sub(battleground.short_handed_left_ms);
        battleground.short_handed_micros = now - i64::from(spent) * 1000;
        return false;
    }
    let waited = elapsed_ms(battleground.short_handed_micros, now);
    if waited > limit {
        let winner = Side::BOTH.into_iter().find(|side| holds(*side));
        end(ctx, battleground, winner);
        return true;
    }
    let left_ms = limit - waited;
    announce_short_handed(
        ctx,
        battleground.instance_id,
        battleground.short_handed_left_ms,
        left_ms,
    );
    battleground.short_handed_left_ms = left_ms;
    false
}

/// vmangos ReturnPlayersToHomeGY uses the preparation graveyard until the gates open.
fn return_to_graveyard(ctx: &ReducerContext, battleground: &Battleground) {
    let Some(template) = super::template(ctx, battleground.kind) else {
        return;
    };
    for player in entered(ctx, battleground.instance_id) {
        let guid = player.character_guid;
        let Some(side) = Side::from_index(player.side) else {
            continue;
        };
        let Some(start) = start_position(ctx, &template, side) else {
            continue;
        };
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        let at = crate::world::position(ctx, &unit);
        let (dx, dy, dz) = (at.x - start.x, at.y - start.y, at.z - start.z);
        let limit = 100.0 + crate::combat::reach::bounding_radius(ctx, &unit);
        if dx * dx + dy * dy + dz * dz >= limit * limit && !crate::gm::in_mode(ctx, guid) {
            repop(ctx, guid);
        }
    }
}

/// The gates open: vmangos `BG_STARTING_EVENT_4`.
fn start(ctx: &ReducerContext, battleground: &mut Battleground, now: i64) {
    let Some(rules) = rules::of(battleground.kind) else {
        return;
    };
    rules.started(ctx, battleground);
    return_to_graveyard(ctx, battleground);
    battleground.status = status::IN_PROGRESS as u8;
    battleground.started_micros = now;
    let instance_id = battleground.instance_id;
    say(
        ctx,
        instance_id,
        BattlegroundChat::SystemNeutral,
        0,
        rules.text(Announcement::Begun),
    );
    play_sound(ctx, instance_id, sound::START);
    if queue::setting(ctx, "Battleground.QueueAnnouncer.Start", 0) != 0 {
        if let Some(template) = super::template(ctx, battleground.kind) {
            let (low, high) = shared::bracket_levels(
                template.min_level,
                template.max_level,
                battleground.bracket,
            );
            let name = shared::name_of(battleground.kind);
            notify::announce(
                ctx,
                None,
                &format!("|cffff0000[BG Queue Announcer]:|r {name} -- [{low}-{high}] Started!|r"),
            );
        }
    }
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(super) fn start_now(ctx: &ReducerContext, instance_id: u64) -> Result<(), String> {
    let table = ctx.db.game_battleground();
    let mut battleground = table
        .instance_id()
        .find(instance_id)
        .filter(|battleground| u32::from(battleground.status) == status::WAIT_JOIN)
        .ok_or("no battleground is preparing in that Instance")?;
    start(ctx, &mut battleground, now_micros(ctx));
    table.instance_id().update(battleground);
    Ok(())
}

fn prepare(ctx: &ReducerContext, battleground: &mut Battleground, now: i64) {
    let Some(rules) = rules::of(battleground.kind) else {
        return;
    };
    let waited = elapsed_ms(battleground.prepared_micros, now);
    let left = shared::PREPARATION_MS.saturating_sub(waited);
    let sent = battleground.progress;
    let warned = |bit: u8| sent & bit != 0;
    let (announcement, bit) =
        if left <= shared::PREPARATION_SECOND_WARNING_MS && !warned(progress::SECOND_WARNING) {
            (Announcement::OneMinute, progress::SECOND_WARNING)
        } else if left <= shared::PREPARATION_THIRD_WARNING_MS && !warned(progress::THIRD_WARNING) {
            (Announcement::HalfMinute, progress::THIRD_WARNING)
        } else {
            if left == 0 {
                start(ctx, battleground, now);
            }
            return;
        };
    battleground.progress |= bit;
    say(
        ctx,
        battleground.instance_id,
        BattlegroundChat::SystemNeutral,
        0,
        rules.text(announcement),
    );
}

fn gates_due(battleground: &Battleground, now: i64) -> bool {
    battleground.progress & progress::GATES_GONE == 0
        && elapsed_ms(battleground.prepared_micros, now)
            > shared::PREPARATION_MS + shared::GATE_DESPAWN_MS
}

/// vmangos `BattleGround::Update`, once a second.
pub(super) fn tick(ctx: &ReducerContext, mut battleground: Battleground, now: i64) {
    let instance_id = battleground.instance_id;
    let inside = players(ctx, instance_id);
    if inside.is_empty() {
        if queue::invited(ctx, &battleground) == [0, 0] && !holds_a_pet(ctx, &battleground) {
            destroy(ctx, &battleground);
        }
        return;
    }
    let Some(template) = super::template(ctx, battleground.kind) else {
        return;
    };
    // Update objectives before BattleGround::Update checks for too few players.
    // A flag return or a resource tick can change the score or end the match.
    if u32::from(battleground.status) == status::IN_PROGRESS {
        if let Some(rules) = rules::of(battleground.kind) {
            rules.tick(ctx, &battleground, now);
            let Some(current) = ctx.db.game_battleground().instance_id().find(instance_id) else {
                return;
            };
            battleground = current;
        }
    }
    if battleground.kind == shared::ALTERAC_VALLEY
        && u32::from(battleground.status) == status::WAIT_JOIN
    {
        super::alterac::preparing(ctx, &battleground, now);
    }
    let before = battleground.clone();
    if u32::from(battleground.status) == status::WAIT_JOIN {
        resurrect_waiting(ctx, &battleground, now);
    }
    match u32::from(battleground.status) {
        status::WAIT_JOIN if battleground.prepared_micros != 0 => {
            prepare(ctx, &mut battleground, now);
        }
        status::IN_PROGRESS => {
            if battleground.kind != shared::ALTERAC_VALLEY
                && check_short_handed(ctx, &mut battleground, &template, now)
            {
                return;
            }
            if gates_due(&battleground, now) {
                show_event(ctx, instance_id, event::DOOR, 0, false);
                battleground.progress |= progress::GATES_GONE;
            }
            resurrect_waiting(ctx, &battleground, now);
        }
        status::WAIT_LEAVE => {
            if elapsed_ms(battleground.ended_micros, now) >= shared::AUTOREMOVE_MS {
                for player in inside {
                    // A Character still loading the map leaves once it stands inside.
                    if !player.entered
                        && crate::native::is_world_porting(ctx, player.character_guid)
                    {
                        continue;
                    }
                    leave(ctx, player.character_guid, Departure::Removed);
                }
            }
            return;
        }
        _ => {}
    }
    if (
        battleground.status,
        battleground.progress,
        battleground.short_handed_micros,
        battleground.short_handed_left_ms,
    ) != (
        before.status,
        before.progress,
        before.short_handed_micros,
        before.short_handed_left_ms,
    ) {
        ctx.db
            .game_battleground()
            .instance_id()
            .update(battleground);
    }
    for player in entered(ctx, instance_id) {
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(player.character_guid)
        {
            take_buffs(ctx, instance_id, &unit, None);
        }
    }
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(super) fn end_now(
    ctx: &ReducerContext,
    instance_id: u64,
    winner: Option<Side>,
) -> Result<(), String> {
    let battleground = ctx
        .db
        .game_battleground()
        .instance_id()
        .find(instance_id)
        .ok_or("no battleground runs in that Instance")?;
    end(ctx, &battleground, winner);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spirit_heal_cycles_begin_at_each_live_guides_spawn() {
        let mut guide = WorldEntity::blank(2, 489, 7, [0.0; 4]);
        guide.entry = 13116;
        assert_eq!(guide_side(&guide), Some(Side::Alliance));
        let spawn = 2_500_000;
        assert_eq!(elapsed_ms(3_000_000, next_heal(spawn)), 29_500);
        guide.entry = 13117;
        assert_eq!(guide_side(&guide), Some(Side::Horde));
        guide.dead = true;
        assert_eq!(guide_side(&guide), None);
        guide.dead = false;
        guide.instance_id = 0;
        assert_eq!(guide_side(&guide), None);
    }

    #[test]
    fn logout_keeps_an_infinite_duration_imps_health_and_mana() {
        let mut imp = WorldEntity::blank(2, 0, 0, [0.0; 4]);
        imp.owner_guid = 1;
        imp.entry = 416;
        imp.health = 17;
        imp.set_own_pool(23, 100);
        let saved = save_for_port(&imp, 688, u32::MAX).unwrap();
        assert_eq!((saved.health, saved.power), (17, 23));
        imp.health = 0;
        assert!(save_for_port(&imp, 688, u32::MAX).is_none());
    }

    #[test]
    fn only_a_living_permanent_summon_carries_its_spell_and_health_through_a_port() {
        let mut pet = WorldEntity::blank(2, 489, 7, [0.0; 4]);
        pet.owner_guid = 1;
        pet.entry = 416;
        pet.health = 17;
        let saved = save_for_port(&pet, 688, 0).unwrap();
        assert_eq!(
            (
                saved.character_guid,
                saved.entry,
                saved.creating_spell,
                saved.health
            ),
            (1, 416, 688, 17)
        );
        assert!(save_for_port(&pet, 688, 30_000).is_none());
        pet.dead = true;
        assert!(save_for_port(&pet, 688, 0).is_none());
    }

    #[test]
    fn buff_crossings_include_the_path_between_reports_but_exclude_tangents_and_extensions() {
        let from = [-5.0, 0.0, 0.0];
        let to = [5.0, 0.0, 0.0];
        assert!(crosses_buff(from, to, [0.0, 0.0, 2.9], 3.0));
        assert!(!crosses_buff(from, to, [0.0, 0.0, 3.0], 3.0));
        assert!(!crosses_buff(from, to, [9.0, 0.0, 0.0], 3.0));
        assert!(crosses_buff(to, to, to, 3.0));
        assert!(!crosses_buff(to, to, from, 3.0));
    }

    #[test]
    fn kill_credit_requires_different_faction_templates_in_the_same_instance() {
        let mut killer = WorldEntity::blank(1, 489, 7, [0.0; 4]);
        let mut victim = WorldEntity::blank(2, 489, 7, [0.0; 4]);
        killer.faction_template = 1;
        victim.faction_template = 1;
        assert!(!credits_kill(&killer, &victim));
        victim.faction_template = 2;
        assert!(credits_kill(&killer, &victim));
        victim.instance_id = 8;
        assert!(!credits_kill(&killer, &victim));
    }

    #[test]
    fn honorable_kills_reach_a_dead_teammates_body_only_in_the_same_battle() {
        let victim = RewardPosition {
            map: 489,
            instance: 2,
            x: 0.0,
            y: 0.0,
            radius: 0.5,
        };
        let ghost = RewardPosition { x: 100.0, ..victim };
        let body = RewardPosition {
            y: 74.8,
            radius: DEFAULT_WORLD_OBJECT_SIZE,
            ..victim
        };
        assert!(victim.credits(ghost, true, || Some(body)));
        assert!(!victim.credits(ghost, true, || None));
        assert!(!victim.credits(ghost, true, || Some(RewardPosition {
            instance: 1,
            ..body
        })));
        assert!(!victim.credits(ghost, true, || Some(RewardPosition { map: 529, ..body })));
        assert!(!victim.credits(ghost, false, || panic!("living teammate")));
        assert!(victim.credits(victim, true, || panic!("already in range")));
        assert!(!victim.near(RewardPosition { y: 75.0, ..victim }));
    }

    #[test]
    fn delayed_warnings_use_the_previous_countdown_and_the_new_interval() {
        assert_eq!(
            short_handed_warning(181_000, 118_000).as_deref(),
            Some("Not enough players. This game will close in 3 mins.")
        );
        assert_eq!(short_handed_warning(61_000, 60_000), None);
        assert_eq!(
            short_handed_warning(61_000, 58_000).as_deref(),
            Some("Not enough players. This game will close in 61 seconds.")
        );
        assert_eq!(short_handed_warning(58_000, 45_000), None);
        assert_eq!(
            short_handed_warning(45_000, 44_999).as_deref(),
            Some("Not enough players. This game will close in 45 seconds.")
        );
        assert_eq!(short_handed_warning(44_999, 44_999), None);
    }

    fn battleground(status: u32) -> Battleground {
        Battleground {
            instance_id: 7,
            kind: shared::WARSONG_GULCH,
            map_id: shared::WARSONG_GULCH_MAP,
            bracket: 5,
            client_instance: 2,
            status: status as u8,
            created_micros: 0,
            prepared_micros: 10_000_000,
            started_micros: 0,
            ended_micros: 100_000_000,
            winner: shared::WINNER_NONE,
            progress: 0,
            short_handed_micros: 0,
            short_handed_left_ms: 0,
            next_resurrection_micros: 0,
            alliance_score: 0,
            horde_score: 0,
            holiday_at_creation: false,
            alliance_tamed_mounts: 0,
            horde_tamed_mounts: 0,
        }
    }

    #[test]
    fn stable_masters_count_one_mount_for_the_turning_in_side_only_in_alterac() {
        let mut battle = battleground(status::IN_PROGRESS);
        assert!(!count_mount(&mut battle, Side::Alliance));
        battle.kind = shared::ALTERAC_VALLEY;
        for _ in 0..26 {
            assert!(count_mount(&mut battle, Side::Alliance));
        }
        assert!(count_mount(&mut battle, Side::Horde));
        assert_eq!(
            (battle.alliance_tamed_mounts, battle.horde_tamed_mounts),
            (26, 1)
        );
    }

    #[test]
    fn a_battleground_raid_starts_with_group_loot_and_keeps_the_original_party_slot_separate() {
        let raid = super::super::raid::new_raid(11);
        assert_eq!(crate::group::group_kind_of(&raid), GroupKind::Raid);
        assert_eq!(raid.leader_guid, 11);
        assert_eq!(raid.loot_method, crate::group::loot_method::GROUP);
        assert_eq!(raid.loot_threshold, 2);
        let mut seat = seat();
        seat.raid_id = 42;
        seat.raid_slot = RaidSlot::new(3, true).unwrap().wire();
        let active = super::super::raid::membership(seat);
        assert_eq!(active.group_id, 42);
        assert_eq!(crate::group::raid_slot_of(&active).subgroup(), 3);
        assert!(crate::group::manages_raid(&raid, &active));
    }

    fn seat() -> BattlegroundPlayer {
        BattlegroundPlayer {
            character_guid: 1,
            instance_id: 7,
            side: 0,
            raid_slot: 0,
            raid_id: 0,
            queue_slot: 2,
            entered: true,
            entered_micros: 0,
            awaits_resurrection: false,
            killing_blows: 0,
            honorable_kills: 0,
            deaths: 0,
            bonus_honor: 0,
            objective_1: 0,
            objective_2: 0,
            towers_assaulted: 0,
            towers_defended: 0,
            return_map: 0,
            return_x: 0.0,
            return_y: 0.0,
            return_z: 0.0,
            return_o: 0.0,
            spirit_heal_pet_id: 0,
            raid_leader: false,
            spirit_heal_entry: 0,
            spirit_heal_spell: 0,
        }
    }

    #[test]
    fn battleground_login_recovers_a_valid_entry_with_or_without_a_seat() {
        let mut player = seat();
        player.return_x = 12.;
        let saved = || super::super::tables::BattlegroundEntryPoint {
            character_guid: 1,
            map_id: 1,
            x: 42.,
            y: 9.,
            z: 3.,
            orientation: 2.,
        };
        assert_eq!(
            login_exit(Some(&player), Some(saved()), |_| true),
            Some((0, [12., 0., 0., 0.]))
        );
        assert_eq!(
            login_exit(None, Some(saved()), |_| true),
            Some((1, [42., 9., 3., 2.]))
        );
        player.return_map = shared::WARSONG_GULCH_MAP;
        assert_eq!(login_exit(Some(&player), None, |_| true), None);
        player.return_map = 0;
        player.return_x = f32::NAN;
        assert_eq!(login_exit(Some(&player), Some(saved()), |_| false), None);
        assert_eq!(login_exit(Some(&player), None, |_| true), None);
    }

    #[test]
    fn the_last_party_leader_to_arrive_keeps_the_raid_until_displaced_or_gone() {
        let mut first = seat();
        assert_eq!(appoint_on_entry(&mut [], &mut first, false), None);
        assert!(first.raid_leader);
        let mut second = seat();
        second.character_guid = 2;
        assert_eq!(
            appoint_on_entry(std::slice::from_mut(&mut first), &mut second, true),
            Some(0)
        );
        assert!(!first.raid_leader);
        assert!(second.raid_leader);
        let mut team = [first, second];
        let mut third = seat();
        third.character_guid = 3;
        assert_eq!(appoint_on_entry(&mut team, &mut third, false), None);
        assert!(team[1].raid_leader);
        assert!(!third.raid_leader);
        assert_eq!(appoint_on_entry(&mut team[..1], &mut third, false), Some(0));
        assert!(team[0].raid_leader);
    }

    #[test]
    fn gates_despawn_once_after_three_minutes_from_preparation() {
        let mut battle = battleground(status::IN_PROGRESS);
        battle.started_micros = battle.prepared_micros + 128_000_000;
        let threshold = battle.prepared_micros + 180_000_000;
        assert!(!gates_due(&battle, threshold));
        assert!(gates_due(&battle, threshold + 1000));
        battle.progress |= progress::GATES_GONE;
        assert!(!gates_due(&battle, threshold + 2000));
    }

    #[test]
    fn a_running_battleground_shows_its_age_and_no_removal_time() {
        let slot = inside_status(&battleground(status::IN_PROGRESS), &seat(), 40_000_000);
        assert_eq!(
            (slot.queue_slot, slot.status, slot.time_1, slot.time_2),
            (2, status::IN_PROGRESS, 0, 30_000)
        );
        assert_eq!(
            (slot.bracket, slot.client_instance, slot.map_id),
            (5, 2, 489)
        );
    }

    #[test]
    fn an_ended_battleground_counts_down_two_minutes_to_removal() {
        let ended = battleground(status::WAIT_LEAVE);
        assert_eq!(inside_status(&ended, &seat(), 100_000_000).time_1, 120_000);
        assert_eq!(inside_status(&ended, &seat(), 190_000_000).time_1, 30_000);
        assert_eq!(inside_status(&ended, &seat(), 300_000_000).time_1, 0);
    }
}
